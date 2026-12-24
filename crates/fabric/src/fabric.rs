//! The Fabric REST API: items, lakehouses, item definitions, long-running operations and jobs.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use std::time::SystemTime;

use crate::auth::Audience;
use crate::capacity::{CapacityPolicy, CapacityWait, Waiter};
use crate::encoding::{encode_component, encode_path};
use crate::error::{Error, JobSettlement, JobWaitFailure, ServiceError};
use crate::http::{HttpClient, Method, Request, Response};
use crate::marker::{JobMarkers, Kind};

/// The public Fabric REST endpoint.
pub const FABRIC_API: &str = "https://api.fabric.microsoft.com";

mod attestation;

/// How long to poll cancelled Spark work for its status to read final.
pub const SETTLE_TIMEOUT: Duration = Duration::from_secs(300);

/// How long-running operations and jobs are polled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollPolicy {
    /// Wait between polls when the service gives no `Retry-After`.
    pub interval: Duration,
    /// Largest wait honoured from a `Retry-After` header while polling.
    pub max_interval: Duration,
    /// Give up after this long.
    pub timeout: Duration,
}

impl Default for PollPolicy {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(3),
            max_interval: Duration::from_secs(30),
            timeout: Duration::from_secs(600),
        }
    }
}

/// A Livy session of a workspace (`GET .../spark/livySessions`): only what deciding whether an
/// item has Spark work in progress needs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct LivySession {
    /// `NotStarted`, `InProgress`, `Succeeded`, `Failed`, `Cancelled`, ... (more may be added).
    #[serde(default)]
    pub state: Option<String>,
    /// The item the session runs for.
    #[serde(default)]
    pub item: Option<ItemReference>,
    /// When it was submitted (RFC 3339).
    #[serde(default)]
    pub submitted_date_time: Option<String>,
    /// When it ended, once it has.
    #[serde(default)]
    pub end_date_time: Option<String>,
}

impl LivySession {
    /// The states in which a session has ended.
    pub const ENDED: [&'static str; 6] = [
        "Succeeded",
        "Failed",
        "Cancelled",
        "Dead",
        "Killed",
        "Error",
    ];

    /// Whether the session may still be running: neither an ended state nor an end time. An
    /// unknown state without an end time counts as running, so that nothing is deleted under a
    /// session that has not ended.
    #[must_use]
    pub fn in_progress(&self) -> bool {
        let ended_state = self
            .state
            .as_deref()
            .is_some_and(|s| Self::ENDED.contains(&s));
        !ended_state && self.end_date_time.as_deref().is_none_or(str::is_empty)
    }

    /// The id of the item it runs for.
    #[must_use]
    pub fn item_id(&self) -> Option<&str> {
        self.item.as_ref()?.item_id.as_deref()
    }
}

/// An item referred to by id.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ItemReference {
    /// The item id.
    #[serde(default)]
    pub item_id: Option<String>,
}

/// A workspace item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Item {
    /// The item id.
    pub id: String,
    /// The display name, unique per type within a workspace.
    pub display_name: String,
    /// The item type, for example `Lakehouse` or `Notebook`.
    #[serde(rename = "type")]
    pub item_type: String,
    /// The description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The workspace id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
}

/// An item deleted softly that the service can still recover: it counts toward the workspace's
/// 1,000 items until its retention ends or it is deleted for good.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RecoverableItem {
    /// The item id.
    pub id: String,
    /// The display name it had.
    pub display_name: String,
    /// The item type.
    #[serde(rename = "type")]
    pub item_type: String,
    /// When the service deletes it for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_expiration_date_time: Option<String>,
}

/// How [`FabricClient::delete_item_permanently`] removed an item; either way it holds no slot.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Removal {
    /// Deleted with `hardDelete=true`.
    HardDeleted,
    /// The service has no soft delete for it, with the code that said so
    /// (`UnsupportedItemType` or `FeatureNotAvailable`), and a plain delete removed it.
    NoSoftDelete(String),
}

/// The error code of a call the identity's workspace role does not allow.
const INSUFFICIENT_ROLE: &str = "InsufficientWorkspaceRole";

/// A table of a lakehouse, as listed by the Lakehouse tables API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct LakehouseTable {
    /// The table name.
    pub name: String,
    /// `Managed` or `External`.
    #[serde(rename = "type", default)]
    pub table_type: Option<String>,
    /// The storage location (an `abfss://` URL).
    #[serde(default)]
    pub location: Option<String>,
    /// The format, for example `delta`.
    #[serde(default)]
    pub format: Option<String>,
}

/// A lakehouse with its properties, as the Lakehouse API returns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Lakehouse {
    /// The item id.
    pub id: String,
    /// The display name.
    pub display_name: String,
    /// Its properties; absent when the service did not return them.
    #[serde(default)]
    pub properties: Option<LakehouseProperties>,
}

/// The properties of a lakehouse that decide where its tables are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct LakehouseProperties {
    /// The schema an unqualified table name reads from; returned only for a lakehouse created
    /// with schemas enabled.
    #[serde(default)]
    pub default_schema: Option<String>,
}

/// Where a lakehouse keeps its Delta tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TableLayout {
    /// A lakehouse without schemas: each table is `Tables/<table>`.
    Flat,
    /// A lakehouse with schemas: each table is `Tables/<schema>/<table>`, and an unqualified
    /// name is in `default_schema`.
    Schemas {
        /// The lakehouse's default schema.
        default_schema: String,
    },
}

impl TableLayout {
    /// The layout of a lakehouse, from its properties: with schemas when they name a default
    /// schema, without otherwise.
    ///
    /// # Errors
    ///
    /// A description when the properties are absent: the layout cannot be told, and a table
    /// path would be a guess.
    pub fn of(lakehouse: &Lakehouse) -> Result<Self, String> {
        let Some(properties) = &lakehouse.properties else {
            return Err(format!(
                "the service returned no properties of lakehouse `{}`, so whether it has schemas \
                 cannot be told",
                lakehouse.display_name
            ));
        };
        Ok(match properties.default_schema.as_deref().map(str::trim) {
            Some(schema) if !schema.is_empty() => Self::Schemas {
                default_schema: schema.to_owned(),
            },
            _ => Self::Flat,
        })
    }

    /// The schema the tool writes its model tables in: the default schema of a lakehouse with
    /// schemas, none otherwise.
    #[must_use]
    pub fn model_schema(&self) -> Option<&str> {
        match self {
            Self::Flat => None,
            Self::Schemas { default_schema } => Some(default_schema),
        }
    }

    /// The path under `Tables/` of `table` in `schema` (the default schema when none):
    /// `<table>` or `<schema>/<table>`. `None` when a schema is named in a lakehouse without
    /// schemas.
    #[must_use]
    pub fn table_path(&self, schema: Option<&str>, table: &str) -> Option<String> {
        match (self, schema) {
            (Self::Flat, None) => Some(table.to_owned()),
            (Self::Flat, Some(_)) => None,
            (Self::Schemas { default_schema }, schema) => {
                Some(format!("{}/{table}", schema.unwrap_or(default_schema)))
            }
        }
    }
}

/// An item definition: a format and base64 parts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ItemDefinition {
    /// The definition format, for example `ipynb` for notebooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// The parts.
    pub parts: Vec<DefinitionPart>,
}

impl ItemDefinition {
    /// A definition with the given format and parts.
    #[must_use]
    pub fn new(format: Option<String>, parts: Vec<DefinitionPart>) -> Self {
        Self { format, parts }
    }
}

/// One file of an item definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DefinitionPart {
    /// The part path, for example `notebook-content.ipynb`.
    pub path: String,
    /// The content, base64-encoded.
    pub payload: String,
    /// Always `InlineBase64`.
    pub payload_type: String,
}

impl DefinitionPart {
    /// A part with the given content.
    #[must_use]
    pub fn inline(path: impl Into<String>, content: &[u8]) -> Self {
        Self {
            path: path.into(),
            payload: crate::encoding::base64_encode(content),
            payload_type: "InlineBase64".to_owned(),
        }
    }
}

/// The state of a long-running operation (`GET /v1/operations/{id}`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct OperationState {
    /// `NotStarted`, `Running`, `Succeeded`, `Failed` or `Undefined`.
    pub status: String,
    /// Progress, when reported.
    #[serde(default)]
    pub percent_complete: Option<i64>,
    /// The error, when the operation failed.
    #[serde(default)]
    pub error: Option<ServiceError>,
}

/// A job instance (`GET .../jobs/instances/{id}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct JobInstance {
    /// The job instance id.
    pub id: String,
    /// `NotStarted`, `InProgress`, `Completed`, `Failed`, `Cancelled` or `Deduped`.
    pub status: String,
    /// The job type, for example `RunNotebook`.
    #[serde(default)]
    pub job_type: Option<String>,
    /// How the job was started, for example `Manual`.
    #[serde(default)]
    pub invoke_type: Option<String>,
    /// The failure, when the job failed.
    #[serde(default)]
    pub failure_reason: Option<ServiceError>,
    /// The root activity id, useful when asking for support.
    #[serde(default)]
    pub root_activity_id: Option<String>,
    /// When the job started (UTC, as written by the service).
    #[serde(default)]
    pub start_time_utc: Option<String>,
    /// When the job ended (UTC, as written by the service).
    #[serde(default)]
    pub end_time_utc: Option<String>,
}

impl JobInstance {
    /// Whether the job reached a final state.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status.as_str(),
            "Completed" | "Failed" | "Cancelled" | "Deduped"
        )
    }
}

/// A submitted job.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SubmittedJob {
    /// The job instance id, taken from the `Location` header.
    pub job_instance_id: String,
    /// The `Retry-After` the service suggested before the first status poll.
    pub retry_after: Option<Duration>,
}

/// A blocking client for the Fabric REST API.
#[derive(Debug, Clone)]
pub struct FabricClient {
    http: HttpClient,
    base: String,
    poll: PollPolicy,
    capacity: CapacityPolicy,
    markers: Option<JobMarkers>,
}

/// A notebook job run to its end through refusals for lack of capacity
/// ([`FabricClient::run_notebook_to_end`]).
#[derive(Debug)]
#[non_exhaustive]
pub struct JobRun {
    /// The job instance that ran, or why it did not complete: [`Error::JobFailed`],
    /// [`Error::CapacityRefused`] when the job was accepted but refused, or
    /// [`Error::JobWaitFailed`] when its status could not be read or it did not finish in time,
    /// with what became of it after (ended, cancelled, or may still be running).
    pub outcome: Result<JobInstance, Error>,
    /// When the attempt that ran was submitted.
    pub submitted: SystemTime,
    /// What waiting for capacity cost.
    pub capacity: CapacityWait,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    #[serde(default)]
    continuation_token: Option<String>,
    #[serde(default)]
    continuation_uri: Option<String>,
}

impl FabricClient {
    /// A client for the public endpoint.
    #[must_use]
    pub fn new(http: HttpClient) -> Self {
        Self::with_base_url(http, FABRIC_API)
    }

    /// A client for another endpoint (tests).
    #[must_use]
    pub fn with_base_url(http: HttpClient, base: &str) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            poll: PollPolicy::default(),
            capacity: CapacityPolicy::default(),
            markers: None,
        }
    }

    /// Writes markers for Spark work started in the caller's lane.
    #[must_use]
    pub fn with_job_markers(mut self, markers: JobMarkers) -> Self {
        self.markers = Some(markers);
        self
    }

    /// The lane's marker directory, when the caller configured one.
    #[must_use]
    pub fn job_markers(&self) -> Option<&JobMarkers> {
        self.markers.as_ref()
    }

    /// Replaces how long a job waits through refusals for lack of capacity.
    #[must_use]
    pub fn with_capacity_policy(mut self, capacity: CapacityPolicy) -> Self {
        self.capacity = capacity;
        self
    }

    /// Replaces the polling policy.
    #[must_use]
    pub fn with_poll_policy(mut self, poll: PollPolicy) -> Self {
        self.poll = poll;
        self
    }

    /// The polling policy.
    #[must_use]
    pub fn poll_policy(&self) -> PollPolicy {
        self.poll
    }

    fn url(&self, path: &str) -> String {
        format!("{}/v1/{path}", self.base)
    }

    pub(crate) fn workspace_url(&self, workspace_id: &str, rest: &str) -> String {
        self.url(&format!(
            "workspaces/{}/{rest}",
            encode_component(workspace_id)
        ))
    }

    pub(crate) fn send(&self, request: &Request) -> Result<Response, Error> {
        self.http.send(request)
    }

    pub(crate) fn clock(&self) -> &dyn crate::http::Clock {
        self.http.clock()
    }

    pub(crate) fn capacity_policy(&self) -> CapacityPolicy {
        self.capacity
    }

    /// Follows `continuationToken` / `continuationUri` and concatenates the array in `field`
    /// (`value` for most lists, `data` for lakehouse tables).
    fn paged<T: serde::de::DeserializeOwned>(
        &self,
        first: &str,
        field: &str,
        context: &str,
    ) -> Result<Vec<T>, Error> {
        let mut all = Vec::new();
        let mut url = first.to_owned();
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let response = self.send(&Request::new(Method::Get, &url, Audience::Fabric))?;
            let body: Value = response.json(context)?;
            let items = match body.get(field) {
                Some(Value::Array(items)) => items.clone(),
                None | Some(Value::Null) => Vec::new(),
                Some(_) => {
                    return Err(Error::UnexpectedResponse {
                        context: context.to_owned(),
                        message: format!("`{field}` is not an array"),
                    });
                }
            };
            for item in items {
                all.push(
                    serde_json::from_value(item).map_err(|e| Error::UnexpectedResponse {
                        context: context.to_owned(),
                        message: format!("cannot decode an entry of `{field}`: {e}"),
                    })?,
                );
            }
            let page: Page = response.json(context)?;
            let next = match (page.continuation_token, page.continuation_uri) {
                (Some(token), _) if !token.is_empty() => {
                    let separator = if first.contains('?') { '&' } else { '?' };
                    format!(
                        "{first}{separator}continuationToken={}",
                        encode_component(&token)
                    )
                }
                (_, Some(uri)) if !uri.is_empty() => uri,
                _ => return Ok(all),
            };
            if !seen.insert(next.clone()) {
                return Err(Error::UnexpectedResponse {
                    context: context.to_owned(),
                    message: "the service repeated a continuation token".to_owned(),
                });
            }
            url = next;
        }
    }

    /// Lists the items of a workspace, optionally of one type.
    ///
    /// # Errors
    ///
    /// Any [`Error`] from the service or the transport.
    pub fn list_items(
        &self,
        workspace_id: &str,
        item_type: Option<&str>,
    ) -> Result<Vec<Item>, Error> {
        let mut url = self.workspace_url(workspace_id, "items");
        if let Some(item_type) = item_type {
            url.push_str(&format!("?type={}", encode_component(item_type)));
        }
        self.paged(&url, "value", "GET /v1/workspaces/{id}/items")
    }

    /// Lists the workspace's Livy sessions: every Spark session and batch job, running or
    /// ended, with the item that started it.
    ///
    /// # Errors
    ///
    /// Any [`Error`] from the service or the transport.
    pub fn list_livy_sessions(&self, workspace_id: &str) -> Result<Vec<LivySession>, Error> {
        let url = self.workspace_url(workspace_id, "spark/livySessions");
        self.paged(&url, "value", "GET /v1/workspaces/{id}/spark/livySessions")
    }

    /// Gets one item.
    ///
    /// # Errors
    ///
    /// Any [`Error`]; a missing item is [`Error::Api`] with status 404.
    pub fn get_item(&self, workspace_id: &str, item_id: &str) -> Result<Item, Error> {
        let url = self.workspace_url(workspace_id, &format!("items/{}", encode_path(item_id)));
        self.send(&Request::new(Method::Get, url, Audience::Fabric))?
            .json("GET /v1/workspaces/{id}/items/{id}")
    }

    /// Finds an item by type and display name.
    ///
    /// # Errors
    ///
    /// Any [`Error`] from listing the items.
    pub fn find_item(
        &self,
        workspace_id: &str,
        item_type: &str,
        display_name: &str,
    ) -> Result<Option<Item>, Error> {
        Ok(self
            .list_items(workspace_id, Some(item_type))?
            .into_iter()
            .find(|i| i.item_type == item_type && i.display_name == display_name))
    }

    /// Returns a lakehouse with its properties.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn get_lakehouse(
        &self,
        workspace_id: &str,
        lakehouse_id: &str,
    ) -> Result<Lakehouse, Error> {
        let url = self.workspace_url(
            workspace_id,
            &format!("lakehouses/{}", encode_path(lakehouse_id)),
        );
        self.send(&Request::new(Method::Get, url, Audience::Fabric))?
            .json("GET /v1/workspaces/{id}/lakehouses/{id}")
    }

    /// Creates a lakehouse without schemas (the tables API does not support schema-enabled
    /// lakehouses). Not retried on server errors; use [`FabricClient::ensure_lakehouse`].
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn create_lakehouse(
        &self,
        workspace_id: &str,
        display_name: &str,
        description: Option<&str>,
    ) -> Result<Item, Error> {
        let mut body = serde_json::json!({ "displayName": display_name });
        if let Some(description) = description {
            body["description"] = Value::from(description);
        }
        let request = Request::new(
            Method::Post,
            self.workspace_url(workspace_id, "lakehouses"),
            Audience::Fabric,
        )
        .json(&body)?;
        self.create(workspace_id, "Lakehouse", display_name, &request)
    }

    /// Returns the lakehouse with this name, creating it if there is none. The boolean is true
    /// when it was created.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn ensure_lakehouse(
        &self,
        workspace_id: &str,
        display_name: &str,
        description: Option<&str>,
    ) -> Result<(Item, bool), Error> {
        if let Some(item) = self.find_item(workspace_id, "Lakehouse", display_name)? {
            return Ok((item, false));
        }
        self.create_once(workspace_id, "Lakehouse", display_name, || {
            self.create_lakehouse(workspace_id, display_name, description)
        })
    }

    /// Creates an item, optionally with a definition. Not retried on server errors; use
    /// [`FabricClient::ensure_item`].
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn create_item(
        &self,
        workspace_id: &str,
        item_type: &str,
        display_name: &str,
        description: Option<&str>,
        definition: Option<&ItemDefinition>,
    ) -> Result<Item, Error> {
        let mut body = serde_json::json!({ "displayName": display_name, "type": item_type });
        if let Some(description) = description {
            body["description"] = Value::from(description);
        }
        if let Some(definition) = definition {
            body["definition"] = serde_json::to_value(definition).map_err(|e| {
                Error::InvalidArgument(format!("cannot serialize a definition: {e}"))
            })?;
        }
        let request = Request::new(
            Method::Post,
            self.workspace_url(workspace_id, "items"),
            Audience::Fabric,
        )
        .json(&body)?;
        self.create(workspace_id, item_type, display_name, &request)
    }

    /// Creates the item with the definition, or replaces the definition of the existing item
    /// with this type and name. The boolean is true when it was created.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn ensure_item(
        &self,
        workspace_id: &str,
        item_type: &str,
        display_name: &str,
        description: Option<&str>,
        definition: &ItemDefinition,
    ) -> Result<(Item, bool), Error> {
        if let Some(item) = self.find_item(workspace_id, item_type, display_name)? {
            self.update_definition(workspace_id, &item.id, definition, false)?;
            return Ok((item, false));
        }
        let (item, created) = self.create_once(workspace_id, item_type, display_name, || {
            self.create_item(
                workspace_id,
                item_type,
                display_name,
                description,
                Some(definition),
            )
        })?;
        if !created {
            // An earlier attempt with an unknown outcome created it; make sure the definition is
            // the one asked for.
            self.update_definition(workspace_id, &item.id, definition, false)?;
        }
        Ok((item, created))
    }

    /// Runs `create`; if it fails with an unknown outcome (server error, transport failure,
    /// timeout), looks the item up by name instead of creating it twice.
    fn create_once(
        &self,
        workspace_id: &str,
        item_type: &str,
        display_name: &str,
        create: impl Fn() -> Result<Item, Error>,
    ) -> Result<(Item, bool), Error> {
        let retries = 3;
        let mut attempt = 0;
        loop {
            match create() {
                Ok(item) => return Ok((item, true)),
                Err(error) if error.outcome_unknown() && attempt < retries => {
                    attempt += 1;
                    self.http.clock().sleep(self.poll.interval);
                    if let Some(item) = self.find_item(workspace_id, item_type, display_name)? {
                        return Ok((item, false));
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Sends a create request and returns the item, waiting for the operation when the service
    /// answers `202 Accepted`.
    fn create(
        &self,
        workspace_id: &str,
        item_type: &str,
        display_name: &str,
        request: &Request,
    ) -> Result<Item, Error> {
        let context = format!("POST create {item_type}");
        let response = self.send(request)?;
        if response.status == 202 {
            if let Some(result) = self.wait_operation(&response, true)? {
                return result.json(&context);
            }
            return self
                .find_item(workspace_id, item_type, display_name)?
                .ok_or_else(|| Error::UnexpectedResponse {
                    context,
                    message: "the create operation succeeded but the item is not listed".to_owned(),
                });
        }
        response.json(&context)
    }

    /// Replaces an item's definition, waiting for the operation if the service runs it in the
    /// background. With `update_metadata`, a `.platform` part also updates the name and
    /// description.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn update_definition(
        &self,
        workspace_id: &str,
        item_id: &str,
        definition: &ItemDefinition,
        update_metadata: bool,
    ) -> Result<(), Error> {
        let mut url = self.workspace_url(
            workspace_id,
            &format!("items/{}/updateDefinition", encode_path(item_id)),
        );
        if update_metadata {
            url.push_str("?updateMetadata=true");
        }
        // Replacing a definition with the same content is idempotent.
        let request = Request::new(Method::Post, url, Audience::Fabric)
            .json(&serde_json::json!({ "definition": definition }))?
            .idempotent();
        let response = self.send(&request)?;
        if response.status == 202 {
            self.wait_operation(&response, false)?;
        }
        Ok(())
    }

    /// Gets an item's definition.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn get_definition(
        &self,
        workspace_id: &str,
        item_id: &str,
        format: Option<&str>,
    ) -> Result<ItemDefinition, Error> {
        #[derive(Deserialize)]
        struct Envelope {
            definition: ItemDefinition,
        }
        let mut url = self.workspace_url(
            workspace_id,
            &format!("items/{}/getDefinition", encode_path(item_id)),
        );
        if let Some(format) = format {
            url.push_str(&format!("?format={}", encode_component(format)));
        }
        let context = "POST /v1/workspaces/{id}/items/{id}/getDefinition";
        let response =
            self.send(&Request::new(Method::Post, url, Audience::Fabric).idempotent())?;
        let envelope: Envelope = if response.status == 202 {
            self.wait_operation(&response, true)?
                .ok_or_else(|| Error::UnexpectedResponse {
                    context: context.to_owned(),
                    message: "the operation has no result".to_owned(),
                })?
                .json(context)?
        } else {
            response.json(context)?
        };
        Ok(envelope.definition)
    }

    /// Deletes an item the service's default way: for an item type with item recovery (a
    /// notebook, an app's items) that is a *soft* delete, and the item stays recoverable, and
    /// counted toward the workspace's 1,000 items, for the tenant's retention period. Use
    /// [`Self::delete_item_permanently`] for anything the tool creates and removes.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn delete_item(&self, workspace_id: &str, item_id: &str) -> Result<(), Error> {
        let url = self.workspace_url(workspace_id, &format!("items/{}", encode_path(item_id)));
        self.send(&Request::new(Method::Delete, url, Audience::Fabric))?;
        Ok(())
    }

    /// Deletes an item so that it holds no slot afterwards: `DELETE …?hardDelete=true`, which
    /// needs the workspace Admin role whatever the item's type. When the service says the item
    /// has no soft delete (`UnsupportedItemType`: its type has none; `FeatureNotAvailable` or
    /// `TenantSwitchDisabled`: item recovery is off), a plain delete is already permanent and is
    /// sent instead. A type that never soft-deletes (a semantic model) needs no hard delete:
    /// [`Self::delete_item`] removes it for good with write permission alone.
    ///
    /// # Errors
    ///
    /// [`Error::RoleRequired`] when the identity is not a workspace Admin
    /// (`InsufficientWorkspaceRole`): the item is left as it was, never deleted softly in its
    /// place. Any other [`Error`].
    pub fn delete_item_permanently(
        &self,
        workspace_id: &str,
        item_id: &str,
    ) -> Result<Removal, Error> {
        let url = format!(
            "{}?hardDelete=true",
            self.workspace_url(workspace_id, &format!("items/{}", encode_path(item_id)))
        );
        match self.send(&Request::new(Method::Delete, url, Audience::Fabric)) {
            Ok(_) => Ok(Removal::HardDeleted),
            Err(Error::Api(api)) => match api.error_code.as_deref() {
                Some(INSUFFICIENT_ROLE) => Err(Error::RoleRequired {
                    action: "deleting an item for good (hardDelete)".to_owned(),
                    role: "Admin",
                    last: Box::new(Error::Api(api)),
                }),
                Some(
                    code @ ("UnsupportedItemType" | "FeatureNotAvailable" | "TenantSwitchDisabled"),
                ) => {
                    let code = code.to_owned();
                    self.delete_item(workspace_id, item_id)?;
                    Ok(Removal::NoSoftDelete(code))
                }
                _ => Err(Error::Api(api)),
            },
            Err(error) => Err(error),
        }
    }

    /// Lists the workspace's recoverable items: those deleted softly whose retention has not
    /// ended. Each counts toward the workspace's 1,000 items.
    ///
    /// # Errors
    ///
    /// Any [`Error`] from the service or the transport.
    pub fn list_recoverable_items(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<RecoverableItem>, Error> {
        let url = self.workspace_url(workspace_id, "recoverableItems");
        self.paged(&url, "value", "GET /v1/workspaces/{id}/recoverableItems")
    }

    /// Deletes a recoverable item for good, freeing its slot. Microsoft documents this as
    /// needing write permission on the workspace (Contributor or higher).
    ///
    /// # Errors
    ///
    /// [`Error::RoleRequired`] when the identity lacks it (`InsufficientWorkspaceRole`); any
    /// other [`Error`].
    pub fn purge_recoverable_item(&self, workspace_id: &str, item_id: &str) -> Result<(), Error> {
        let url = self.workspace_url(
            workspace_id,
            &format!("recoverableItems/{}", encode_path(item_id)),
        );
        match self.send(&Request::new(Method::Delete, url, Audience::Fabric)) {
            Ok(_) => Ok(()),
            Err(Error::Api(api)) if api.error_code.as_deref() == Some(INSUFFICIENT_ROLE) => {
                Err(Error::RoleRequired {
                    action: "deleting a recoverable item for good".to_owned(),
                    role: "Contributor, Member or Admin",
                    last: Box::new(Error::Api(api)),
                })
            }
            Err(error) => Err(error),
        }
    }

    /// Lists the tables of a lakehouse.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn list_lakehouse_tables(
        &self,
        workspace_id: &str,
        lakehouse_id: &str,
    ) -> Result<Vec<LakehouseTable>, Error> {
        let url = self.workspace_url(
            workspace_id,
            &format!("lakehouses/{}/tables", encode_path(lakehouse_id)),
        );
        self.paged(
            &url,
            "data",
            "GET /v1/workspaces/{id}/lakehouses/{id}/tables",
        )
    }

    /// Waits for the long-running operation that `accepted` (a `202 Accepted` response) started.
    /// Returns the operation's result when `want_result` and the operation has one.
    ///
    /// The operation is polled at its `Location` (or `/v1/operations/{x-ms-operation-id}`),
    /// honouring `Retry-After` up to the poll policy's cap. On success, the result is read from
    /// the `Location` the final state names, or from `/v1/operations/{id}/result`.
    ///
    /// # Errors
    ///
    /// [`Error::OperationFailed`] when the operation fails, [`Error::Timeout`] when it does not
    /// finish within the poll policy's timeout, and any [`Error`] from the polls.
    pub fn wait_operation(
        &self,
        accepted: &Response,
        want_result: bool,
    ) -> Result<Option<Response>, Error> {
        let operation_id = accepted.header("x-ms-operation-id").map(str::to_owned);
        let state_url = match (accepted.header("location"), &operation_id) {
            (Some(location), _) => location.to_owned(),
            (None, Some(id)) => self.url(&format!("operations/{}", encode_component(id))),
            (None, None) => {
                return Err(Error::UnexpectedResponse {
                    context: "202 Accepted".to_owned(),
                    message: "neither Location nor x-ms-operation-id is present".to_owned(),
                });
            }
        };
        let operation_id = operation_id
            .or_else(|| last_segment(&state_url))
            .unwrap_or_default();
        let clock = self.http.clock();
        let start = clock.now();
        let mut wait = accepted.retry_after();
        loop {
            let delay = wait.map_or(self.poll.interval, |d| d.min(self.poll.max_interval));
            if clock.now().duration_since(start) + delay > self.poll.timeout {
                return Err(Error::Timeout {
                    what: format!("long-running operation {operation_id}"),
                    waited: clock.now().duration_since(start),
                });
            }
            clock.sleep(delay);
            let response = self.send(&Request::new(Method::Get, &state_url, Audience::Fabric))?;
            let state: OperationState = response.json("GET /v1/operations/{id}")?;
            match state.status.as_str() {
                "Succeeded" => {
                    if !want_result {
                        return Ok(None);
                    }
                    let result_url = response.header("location").map_or_else(
                        || {
                            self.url(&format!(
                                "operations/{}/result",
                                encode_component(&operation_id)
                            ))
                        },
                        str::to_owned,
                    );
                    return match self.send(&Request::new(Method::Get, result_url, Audience::Fabric))
                    {
                        Ok(result) => Ok(Some(result)),
                        // The operation defines no result.
                        Err(error) if error.status() == Some(404) => Ok(None),
                        Err(error) => Err(error),
                    };
                }
                "Failed" => {
                    return Err(Error::OperationFailed {
                        operation_id,
                        error: state.error.map(Box::new),
                    });
                }
                _ => wait = response.retry_after(),
            }
        }
    }

    /// Runs an item job on demand (`POST .../items/{id}/jobs/instances?jobType=...`). Job
    /// submission is not idempotent: it is retried only when throttled.
    ///
    /// # Errors
    ///
    /// Any [`Error`]; [`Error::UnexpectedResponse`] when the answer has no job instance
    /// `Location`.
    pub fn run_job(
        &self,
        workspace_id: &str,
        item_id: &str,
        job_type: &str,
        execution_data: Option<&Value>,
    ) -> Result<SubmittedJob, Error> {
        let url = self.workspace_url(
            workspace_id,
            &format!(
                "items/{}/jobs/instances?jobType={}",
                encode_path(item_id),
                encode_component(job_type)
            ),
        );
        let mut request = Request::new(Method::Post, url, Audience::Fabric);
        request = match execution_data {
            Some(data) => request.json(&serde_json::json!({ "executionData": data }))?,
            None => request.bytes(Vec::new()),
        };
        let response = self.send(&request)?;
        let job_instance_id = response
            .header("location")
            .and_then(last_segment)
            .ok_or_else(|| Error::UnexpectedResponse {
                context: "POST /v1/workspaces/{id}/items/{id}/jobs/instances".to_owned(),
                message: format!(
                    "HTTP {} without a job instance Location header",
                    response.status
                ),
            })?;
        Ok(SubmittedJob {
            job_instance_id,
            retry_after: response.retry_after(),
        })
    }

    /// Gets a job instance.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn get_job_instance(
        &self,
        workspace_id: &str,
        item_id: &str,
        job_instance_id: &str,
    ) -> Result<JobInstance, Error> {
        let url = self.workspace_url(
            workspace_id,
            &format!(
                "items/{}/jobs/instances/{}",
                encode_path(item_id),
                encode_path(job_instance_id)
            ),
        );
        self.send(&Request::new(Method::Get, url, Audience::Fabric))?
            .json("GET /v1/workspaces/{id}/items/{id}/jobs/instances/{id}")
    }

    /// Cancels a job instance.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn cancel_job_instance(
        &self,
        workspace_id: &str,
        item_id: &str,
        job_instance_id: &str,
    ) -> Result<(), Error> {
        let url = self.workspace_url(
            workspace_id,
            &format!(
                "items/{}/jobs/instances/{}/cancel",
                encode_path(item_id),
                encode_path(job_instance_id)
            ),
        );
        self.send(&Request::new(Method::Post, url, Audience::Fabric).idempotent())?;
        Ok(())
    }

    /// Polls a job instance until it reaches a final state or `timeout` passes. A job that is
    /// not yet visible (404) right after submission counts as not started.
    ///
    /// # Errors
    ///
    /// [`Error::JobFailed`] when it ends in a state other than `Completed`, [`Error::Timeout`]
    /// when it does not finish in time (the job is left running), and any [`Error`] from the
    /// polls.
    pub fn wait_job(
        &self,
        workspace_id: &str,
        item_id: &str,
        job: &SubmittedJob,
        timeout: Duration,
    ) -> Result<JobInstance, Error> {
        let clock = self.http.clock();
        let start = clock.now();
        let mut delay = job
            .retry_after
            .map_or(self.poll.interval, |d| d.min(self.poll.max_interval));
        loop {
            if clock.now().duration_since(start) + delay > timeout {
                return Err(Error::Timeout {
                    what: format!("job instance {}", job.job_instance_id),
                    waited: clock.now().duration_since(start),
                });
            }
            clock.sleep(delay);
            delay = self.poll.interval;
            let instance = match self.get_job_instance(workspace_id, item_id, &job.job_instance_id)
            {
                Ok(instance) => instance,
                Err(error)
                    if error.status() == Some(404)
                        && clock.now().duration_since(start) < Duration::from_secs(120) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            if !instance.is_terminal() {
                continue;
            }
            if instance.status == "Completed" {
                return Ok(instance);
            }
            return Err(Error::JobFailed {
                job_instance_id: instance.id,
                status: instance.status,
                failure: instance.failure_reason.map(Box::new),
            });
        }
    }
}

impl FabricClient {
    /// Runs a notebook (a `RunNotebook` job without parameters) and waits for it, like
    /// [`FabricClient::run_job`] then [`FabricClient::wait_job`], submitting it again while the
    /// capacity refuses it, whether at
    /// submission or as the job's failure (see [`crate::capacity`]); `what` names the job in
    /// messages and `note` is told about each wait. `timeout` applies to each attempt.
    ///
    /// It never returns while a job it submitted may still be running and could be stopped:
    /// when a job's status cannot be read or it does not finish within `timeout`, its status is
    /// read again and, unless it reads final, the job is cancelled and polled until its status
    /// reads final, for at most [`SETTLE_TIMEOUT`]. A job found ended gives the outcome a normal
    /// wait gives (the instance when `Completed`, [`Error::JobFailed`] with the service's
    /// reason otherwise; `note` is told why the wait was not normal); a job cancelled, or not
    /// seen to end, gives [`Error::JobWaitFailed`]. A caller holding a Spark lane over this
    /// call therefore releases it only when the job is over, or when a person has been told,
    /// through `note` and the error, to stop it.
    ///
    /// # Errors
    ///
    /// Any [`Error`] of the submission, and [`Error::CapacityRefused`] when the capacity refused
    /// every submission until the wait was over. What happened to a submitted job is in
    /// [`JobRun::outcome`].
    pub fn run_notebook_to_end(
        &self,
        workspace_id: &str,
        item_id: &str,
        timeout: Duration,
        what: &str,
        note: &mut dyn FnMut(&str),
    ) -> Result<JobRun, Error> {
        let mut waiter = Waiter::new(self.capacity, self.http.clock(), what);
        loop {
            let submitted = SystemTime::now();
            let job = match self.run_job(workspace_id, item_id, "RunNotebook", None) {
                Ok(job) => job,
                Err(error) => {
                    waiter.absorb(error, note)?;
                    continue;
                }
            };
            let marker = self.job_markers().and_then(|markers| {
                let id = &job.job_instance_id;
                match markers.write(Kind::NotebookJob, workspace_id, item_id, id, what) {
                    Ok(marker) => Some(marker),
                    Err(error) => {
                        note(&format!(
                            "warning: no marker for job instance {id}: {error}"
                        ));
                        None
                    }
                }
            });
            let waited = match self.wait_job(workspace_id, item_id, &job, timeout) {
                Err(error @ Error::JobFailed { .. }) => Err(error),
                Err(cause) => self.settle_job(workspace_id, item_id, &job, what, cause, note),
                ok => ok,
            };
            if let Some(marker) = marker {
                if matches!(&waited, Ok(_) | Err(Error::JobFailed { .. }))
                    || matches!(&waited, Err(Error::JobWaitFailed(f)) if f.settled == JobSettlement::Cancelled)
                {
                    if let Err(error) = marker.finish() {
                        note(&format!(
                            "warning: the marker of job instance {} could not be removed: {error}",
                            job.job_instance_id
                        ));
                    }
                } else {
                    marker.abandon();
                }
            }
            let outcome = match waited {
                Err(error @ Error::JobFailed { .. }) => match waiter.absorb(error, note) {
                    Ok(()) => continue,
                    Err(error) => Err(error),
                },
                other => other,
            };
            return Ok(JobRun {
                outcome,
                submitted,
                capacity: waiter.wait().clone(),
            });
        }
    }

    /// Settles an earlier run's job whose status was just read as non-final.
    ///
    /// # Errors
    ///
    /// [`Error::JobFailed`] if the job ended in failure, or [`Error::JobWaitFailed`] if it
    /// was cancelled or might still be running.
    pub fn settle_orphaned_job(
        &self,
        workspace_id: &str,
        item_id: &str,
        job_instance_id: &str,
        what: &str,
        pid: u32,
        note: &mut dyn FnMut(&str),
    ) -> Result<JobInstance, Error> {
        self.settle_job(
            workspace_id,
            item_id,
            &SubmittedJob {
                job_instance_id: job_instance_id.to_owned(),
                retry_after: None,
            },
            what,
            Error::OrphanedJob { pid },
            note,
        )
    }

    /// Settles a job whose wait failed with `cause`: checks its status unless the caller just
    /// read it, and if necessary cancels it and polls until it ends or [`SETTLE_TIMEOUT`] passes.
    /// The caller holds its Spark lane all the while, so that no job outlives the lane
    /// unwatched. A refused cancel is still followed by the whole wait: the job may end on its
    /// own, and until it does the lane must stay held, so do not cut the wait short.
    ///
    /// A job found ended gives what [`FabricClient::wait_job`] gives for it.
    fn settle_job(
        &self,
        workspace_id: &str,
        item_id: &str,
        job: &SubmittedJob,
        what: &str,
        cause: Error,
        note: &mut dyn FnMut(&str),
    ) -> Result<JobInstance, Error> {
        let id = &job.job_instance_id;
        let read = || self.get_job_instance(workspace_id, item_id, id);
        let orphan = match &cause {
            Error::OrphanedJob { pid } => Some(*pid),
            _ => None,
        };
        let ended = |instance: JobInstance, note: &mut dyn FnMut(&str), how: &str| {
            if let Some(pid) = orphan {
                note(&format!(
                    "{what} (job instance {id}) of process {pid} {how} as {}",
                    instance.status
                ));
            } else {
                note(&format!(
                    "waiting for {what} failed ({cause}); job instance {id} {how} as {}",
                    instance.status
                ));
            }
            if instance.status == "Completed" {
                Ok(instance)
            } else {
                Err(Error::JobFailed {
                    job_instance_id: instance.id,
                    status: instance.status,
                    failure: instance.failure_reason.map(Box::new),
                })
            }
        };
        // An orphan comes here only after the marker check has read its non-final status.
        if !matches!(&cause, Error::OrphanedJob { .. })
            && let Ok(instance) = read()
            && instance.is_terminal()
        {
            return ended(instance, note, "had ended on its own");
        }
        if let Some(pid) = orphan {
            note(&format!(
                "{what} (job instance {id}) of process {pid} is still running and nothing waits \
                 for it; cancelling it before going on"
            ));
        } else {
            note(&format!(
                "waiting for {what} failed ({cause}); cancelling job instance {id} before going on"
            ));
        }
        let cancel_error = self
            .cancel_job_instance(workspace_id, item_id, id)
            .err()
            .map(|e| e.to_string());
        let clock = self.http.clock();
        let start = clock.now();
        let mut last_status = None;
        let mut last_error: Option<String>;
        let settled = loop {
            match read() {
                Ok(instance) if instance.is_terminal() => {
                    if instance.status != "Cancelled" {
                        return ended(instance, note, "ended before the cancel took effect");
                    }
                    break JobSettlement::Cancelled;
                }
                Ok(instance) => {
                    last_status = Some(instance.status);
                    last_error = None;
                }
                Err(error) => last_error = Some(error.to_string()),
            }
            let waited = clock.now().duration_since(start);
            if waited + self.poll.interval > SETTLE_TIMEOUT {
                break JobSettlement::MayBeRunning {
                    cancel_error,
                    last_status,
                    last_error,
                    waited,
                };
            }
            clock.sleep(self.poll.interval);
        };
        let failure = JobWaitFailure {
            what: what.to_owned(),
            workspace_id: workspace_id.to_owned(),
            item_id: item_id.to_owned(),
            job_instance_id: id.clone(),
            cause,
            settled,
        };
        if matches!(failure.settled, JobSettlement::MayBeRunning { .. }) {
            note(&failure.to_string());
        }
        Err(Error::JobWaitFailed(Box::new(failure)))
    }
}

fn last_segment(url: &str) -> Option<String> {
    let path = url.split_once('?').map_or(url, |(path, _)| path);
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File, OpenOptions, TryLockError};
    use std::io::Seek;
    use std::sync::Arc;

    use super::*;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    fn client(server: &FakeServer, clock: &Arc<FakeClock>) -> FabricClient {
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone());
        FabricClient::with_base_url(http, server.base())
    }

    const ITEM: &str =
        r#"{"id":"i-1","displayName":"rfm_spike_x","type":"Notebook","workspaceId":"w"}"#;

    #[test]
    fn a_delete_for_good_is_refused_by_name_and_falls_back_only_where_nothing_is_soft() {
        let clock = Arc::new(FakeClock::new());
        let server = FakeServer::start(vec![
            Reply::status(403).json(r#"{"errorCode":"InsufficientWorkspaceRole","message":"no"}"#),
        ]);
        let error = client(&server, &clock)
            .delete_item_permanently("w", "i")
            .unwrap_err();
        assert!(
            matches!(error, Error::RoleRequired { role: "Admin", .. }),
            "{error}"
        );
        assert_eq!(server.requests().len(), 1);

        for code in [
            "UnsupportedItemType",
            "FeatureNotAvailable",
            "TenantSwitchDisabled",
        ] {
            let server = FakeServer::start(vec![
                Reply::status(400).json(&format!(r#"{{"errorCode":"{code}"}}"#)),
                Reply::status(200),
            ]);
            let removal = client(&server, &clock)
                .delete_item_permanently("w", "i")
                .unwrap();
            assert_eq!(removal, Removal::NoSoftDelete(code.to_owned()));
            let targets: Vec<String> = server.requests().into_iter().map(|r| r.target).collect();
            assert_eq!(
                targets,
                [
                    "/v1/workspaces/w/items/i?hardDelete=true",
                    "/v1/workspaces/w/items/i"
                ]
            );
        }

        let server = FakeServer::start(vec![
            Reply::status(400).json(r#"{"errorCode":"InvalidTargetItemStateForSoftDeletion"}"#),
        ]);
        let error = client(&server, &clock)
            .delete_item_permanently("w", "i")
            .unwrap_err();
        assert_eq!(error.status(), Some(400));
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn lists_items_across_pages() {
        let server = FakeServer::start(vec![
            Reply::status(200).json(
                r#"{"value":[{"id":"a","displayName":"A","type":"Lakehouse"}],"continuationToken":"t+1","continuationUri":"ignored"}"#,
            ),
            Reply::status(200).json(r#"{"value":[{"id":"b","displayName":"B","type":"Lakehouse"}]}"#),
        ]);
        let clock = Arc::new(FakeClock::new());
        let items = client(&server, &clock)
            .list_items("w s", Some("Lakehouse"))
            .unwrap();
        assert_eq!(
            items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        let requests = server.requests();
        assert_eq!(
            requests[0].target,
            "/v1/workspaces/w%20s/items?type=Lakehouse"
        );
        assert_eq!(
            requests[1].target,
            "/v1/workspaces/w%20s/items?type=Lakehouse&continuationToken=t%2B1"
        );
    }

    #[test]
    fn a_lakehouse_has_schemas_when_its_properties_name_a_default_schema() {
        let server = FakeServer::start(vec![
            Reply::status(200).json(
                r#"{"id":"l","displayName":"lh","type":"Lakehouse","properties":{"oneLakeTablesPath":"x","defaultSchema":"dbo"}}"#,
            ),
            Reply::status(200).json(
                r#"{"id":"l","displayName":"lh","type":"Lakehouse","properties":{"oneLakeTablesPath":"x"}}"#,
            ),
            Reply::status(200).json(r#"{"id":"l","displayName":"lh","type":"Lakehouse"}"#),
        ]);
        let clock = Arc::new(FakeClock::new());
        let fabric = client(&server, &clock);
        let schemas = TableLayout::of(&fabric.get_lakehouse("w", "l").unwrap()).unwrap();
        assert_eq!(schemas.model_schema(), Some("dbo"));
        assert_eq!(schemas.table_path(None, "t").as_deref(), Some("dbo/t"));
        assert_eq!(schemas.table_path(Some("s"), "t").as_deref(), Some("s/t"));
        let flat = TableLayout::of(&fabric.get_lakehouse("w", "l").unwrap()).unwrap();
        assert_eq!(flat, TableLayout::Flat);
        assert_eq!(flat.table_path(None, "t").as_deref(), Some("t"));
        assert_eq!(flat.table_path(Some("s"), "t"), None);
        let unknown = TableLayout::of(&fabric.get_lakehouse("w", "l").unwrap()).unwrap_err();
        assert!(unknown.contains("cannot be told"), "{unknown}");
        assert_eq!(server.requests()[0].target, "/v1/workspaces/w/lakehouses/l");
    }

    #[test]
    fn lists_lakehouse_tables_from_the_data_field_and_follows_continuation_uris() {
        let server = FakeServer::start(vec![
            Reply::status(200).json(
                r#"{"data":[{"type":"Managed","name":"t1","location":"abfss://x","format":"delta"}],"continuationUri":"{base}/v1/next-page?x=1"}"#,
            ),
            Reply::status(200).json(r#"{"data":[{"name":"t2"}]}"#),
        ]);
        let clock = Arc::new(FakeClock::new());
        let tables = client(&server, &clock)
            .list_lakehouse_tables("w", "l")
            .unwrap();
        assert_eq!(
            tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["t1", "t2"]
        );
        assert_eq!(tables[0].format.as_deref(), Some("delta"));
        let requests = server.requests();
        assert_eq!(requests[0].target, "/v1/workspaces/w/lakehouses/l/tables");
        assert_eq!(requests[1].target, "/v1/next-page?x=1");
    }
    #[test]
    fn a_repeated_continuation_token_is_an_error() {
        let server = FakeServer::start(vec![
            Reply::status(200).json(r#"{"value":[],"continuationToken":"same"}"#),
            Reply::status(200).json(r#"{"value":[],"continuationToken":"same"}"#),
        ]);
        let clock = Arc::new(FakeClock::new());
        let error = client(&server, &clock).list_items("w", None).unwrap_err();
        assert!(error.to_string().contains("repeated"), "{error}");
    }

    #[test]
    fn creates_with_a_long_running_operation_and_reads_its_result() {
        let server = FakeServer::start(vec![
            Reply::status(202)
                .header("Location", "{base}/v1/operations/op-1")
                .header("x-ms-operation-id", "op-1")
                .header("Retry-After", "5"),
            Reply::status(200)
                .header("Retry-After", "2")
                .json(r#"{"status":"Running","percentComplete":50}"#),
            Reply::status(200)
                .header("Location", "{base}/v1/operations/op-1/result")
                .json(r#"{"status":"Succeeded","percentComplete":100}"#),
            Reply::status(200).json(ITEM),
        ]);
        let clock = Arc::new(FakeClock::new());
        let definition = ItemDefinition::new(
            Some("ipynb".to_owned()),
            vec![DefinitionPart::inline("notebook-content.ipynb", b"{}")],
        );
        let item = client(&server, &clock)
            .create_item("w", "Notebook", "rfm_spike_x", None, Some(&definition))
            .unwrap();
        assert_eq!(item.id, "i-1");
        assert_eq!(
            clock.sleeps(),
            vec![Duration::from_secs(5), Duration::from_secs(2)]
        );
        let requests = server.requests();
        let targets: Vec<_> = requests.iter().map(|r| r.target.as_str()).collect();
        assert_eq!(
            targets,
            [
                "/v1/workspaces/w/items",
                "/v1/operations/op-1",
                "/v1/operations/op-1",
                "/v1/operations/op-1/result"
            ]
        );
        let body = requests[0].body_json();
        assert_eq!(body["type"], "Notebook");
        assert_eq!(body["definition"]["format"], "ipynb");
        assert_eq!(body["definition"]["parts"][0]["payload"], "e30=");
        assert_eq!(
            body["definition"]["parts"][0]["payloadType"],
            "InlineBase64"
        );
    }

    #[test]
    fn a_failed_operation_reports_the_service_error() {
        let server = FakeServer::start(vec![
            Reply::status(202).header("x-ms-operation-id", "op-2"),
            Reply::status(200).json(
                r#"{"status":"Failed","error":{"errorCode":"InvalidDefinition","message":"bad part"}}"#,
            ),
        ]);
        let clock = Arc::new(FakeClock::new());
        let definition = ItemDefinition::new(None, vec![]);
        let error = client(&server, &clock)
            .update_definition("w", "i", &definition, true)
            .unwrap_err();
        let Error::OperationFailed {
            operation_id,
            error: Some(service),
        } = &error
        else {
            panic!("unexpected {error:?}");
        };
        assert_eq!(operation_id, "op-2");
        assert_eq!(service.error_code.as_deref(), Some("InvalidDefinition"));
        let requests = server.requests();
        assert_eq!(
            requests[0].target,
            "/v1/workspaces/w/items/i/updateDefinition?updateMetadata=true"
        );
        assert_eq!(requests[1].target, "/v1/operations/op-2");
    }

    #[test]
    fn an_operation_that_does_not_finish_times_out() {
        let replies = (0..10)
            .map(|_| {
                Reply::status(200)
                    .header("Retry-After", "20")
                    .json(r#"{"status":"Running"}"#)
            })
            .collect::<Vec<_>>();
        let mut script = vec![Reply::status(202).header("Location", "{base}/v1/operations/op-3")];
        script.extend(replies);
        let server = FakeServer::start(script);
        let clock = Arc::new(FakeClock::new());
        let policy = PollPolicy {
            interval: Duration::from_secs(1),
            max_interval: Duration::from_secs(15),
            timeout: Duration::from_secs(40),
        };
        let error = client(&server, &clock)
            .with_poll_policy(policy)
            .update_definition("w", "i", &ItemDefinition::new(None, vec![]), false)
            .unwrap_err();
        assert!(matches!(error, Error::Timeout { .. }), "{error}");
        // 1 s (no Retry-After on the 202), then 15 s twice (Retry-After 20 capped); the next
        // wait would pass 40 s.
        assert_eq!(
            clock.sleeps(),
            vec![
                Duration::from_secs(1),
                Duration::from_secs(15),
                Duration::from_secs(15)
            ]
        );
    }

    #[test]
    fn a_create_with_an_unknown_outcome_is_looked_up_instead_of_repeated() {
        let server = FakeServer::start(vec![
            Reply::status(200).json(r#"{"value":[]}"#),
            Reply::status(500).json(r#"{"errorCode":"InternalServerError","message":"x"}"#),
            Reply::status(200).json(
                r#"{"value":[{"id":"l-1","displayName":"rfm_spike_lh","type":"Lakehouse"}]}"#,
            ),
        ]);
        let clock = Arc::new(FakeClock::new());
        let (item, created) = client(&server, &clock)
            .ensure_lakehouse("w", "rfm_spike_lh", None)
            .unwrap();
        assert_eq!(item.id, "l-1");
        assert!(!created);
        let requests = server.requests();
        let methods: Vec<_> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["GET", "POST", "GET"]);
        assert_eq!(requests[1].body_json()["displayName"], "rfm_spike_lh");
    }

    #[test]
    fn runs_a_job_and_waits_for_it() {
        let server = FakeServer::start(vec![
            Reply::status(202)
                .header(
                    "Location",
                    "{base}/v1/workspaces/w/items/n/jobs/instances/job-1",
                )
                .header("Retry-After", "4"),
            Reply::status(404).json(r#"{"errorCode":"ItemNotFound","message":"not yet"}"#),
            Reply::status(200).json(r#"{"id":"job-1","status":"NotStarted"}"#),
            Reply::status(200).json(
                r#"{"id":"job-1","status":"Completed","startTimeUtc":"2024-01-01T00:00:00.1234567","endTimeUtc":"2024-01-01T00:01:00"}"#,
            ),
        ]);
        let clock = Arc::new(FakeClock::new());
        let fabric = client(&server, &clock);
        let data = serde_json::json!({ "parameters": {} });
        let job = fabric
            .run_job("w", "n", "RunNotebook", Some(&data))
            .unwrap();
        assert_eq!(job.job_instance_id, "job-1");
        let instance = fabric
            .wait_job("w", "n", &job, Duration::from_secs(600))
            .unwrap();
        assert_eq!(instance.status, "Completed");
        assert_eq!(
            clock.sleeps(),
            vec![
                Duration::from_secs(4),
                Duration::from_secs(3),
                Duration::from_secs(3)
            ]
        );
        let requests = server.requests();
        assert_eq!(
            requests[0].target,
            "/v1/workspaces/w/items/n/jobs/instances?jobType=RunNotebook"
        );
        assert_eq!(requests[0].body_json()["executionData"], data);
        assert_eq!(
            requests[1].target,
            "/v1/workspaces/w/items/n/jobs/instances/job-1"
        );
    }

    #[test]
    fn a_job_that_does_not_finish_times_out_and_is_left_running() {
        let running = || Reply::status(200).json(r#"{"id":"job-9","status":"InProgress"}"#);
        let server = FakeServer::start((0..30).map(|_| running()).collect());
        let clock = Arc::new(FakeClock::new());
        let job = SubmittedJob {
            job_instance_id: "job-9".to_owned(),
            retry_after: None,
        };
        let error = client(&server, &clock)
            .wait_job("w", "n", &job, Duration::from_secs(10))
            .unwrap_err();
        assert!(matches!(error, Error::Timeout { .. }), "{error}");
        // Polls every 3 s until the next would pass 10 s; no cancel is sent.
        assert_eq!(clock.sleeps(), vec![Duration::from_secs(3); 3]);
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }

    #[test]
    fn a_failed_job_carries_its_failure_reason() {
        let server = FakeServer::start(vec![Reply::status(200).json(
            r#"{"id":"job-2","status":"Failed","failureReason":{"errorCode":"JobInstanceStatusFailed","message":"cell 3 raised"}}"#,
        )]);
        let clock = Arc::new(FakeClock::new());
        let job = SubmittedJob {
            job_instance_id: "job-2".to_owned(),
            retry_after: None,
        };
        let error = client(&server, &clock)
            .wait_job("w", "n", &job, Duration::from_secs(60))
            .unwrap_err();
        assert!(error.to_string().contains("cell 3 raised"), "{error}");
        assert!(matches!(error, Error::JobFailed { .. }));
    }

    #[test]
    fn a_job_the_capacity_refuses_is_submitted_again_until_it_runs() {
        let accepted = |id: &str| {
            Reply::status(202).header(
                "Location",
                &format!("{{base}}/v1/workspaces/w/items/n/jobs/instances/{id}"),
            )
        };
        let server = FakeServer::start(vec![
            // Refused at submission.
            Reply::status(430).json(
                r#"{"errorCode":"TooManyRequestsForCapacity","message":"This spark job can't be run because you have hit a spark compute or API rate limit."}"#,
            ),
            // Accepted, then refused as the job's failure.
            accepted("job-1"),
            Reply::status(200).json(
                r#"{"id":"job-1","status":"Failed","failureReason":{"errorCode":"JobInstanceStatusFailed","message":"[TooManyRequestsForCapacity] HTTP Response code 430: This Spark job can't be run"}}"#,
            ),
            accepted("job-2"),
            Reply::status(200).json(r#"{"id":"job-2","status":"Completed"}"#),
        ]);
        let clock = Arc::new(FakeClock::new());
        let mut notes = Vec::new();
        let run = client(&server, &clock)
            .run_notebook_to_end(
                "w",
                "n",
                Duration::from_secs(600),
                "the notebook job",
                &mut |line| notes.push(line.to_owned()),
            )
            .unwrap();
        assert_eq!(run.outcome.unwrap().id, "job-2");
        assert_eq!(run.capacity.refusals, 2);
        assert_eq!(notes.len(), 2);
        let s = Duration::from_secs;
        // Pause 30 s, poll after 3 s, pause 60 s, poll after 3 s.
        assert_eq!(clock.sleeps(), vec![s(30), s(3), s(60), s(3)]);
        let methods: Vec<_> = server.requests().iter().map(|r| r.method.clone()).collect();
        assert_eq!(methods, ["POST", "POST", "GET", "POST", "GET"]);
    }

    #[test]
    fn a_job_that_fails_for_another_reason_is_not_submitted_again() {
        let server = FakeServer::start(vec![
            Reply::status(202).header(
                "Location",
                "{base}/v1/workspaces/w/items/n/jobs/instances/job-1",
            ),
            Reply::status(200).json(
                r#"{"id":"job-1","status":"Failed","failureReason":{"errorCode":"System_Cancelled_Session_Statements_Failed","message":"statement execution failures"}}"#,
            ),
        ]);
        let clock = Arc::new(FakeClock::new());
        let run = client(&server, &clock)
            .run_notebook_to_end(
                "w",
                "n",
                Duration::from_secs(600),
                "the notebook job",
                &mut |_| {},
            )
            .unwrap();
        assert!(matches!(run.outcome, Err(Error::JobFailed { .. })));
        assert!(run.capacity.is_none());
        assert_eq!(server.requests().len(), 2);
    }

    /// A fake job service for `w`/`n`: submission answers `job-1`; each status poll answers what
    /// `status` says for the polls so far and whether a cancel was accepted; a cancel is
    /// accepted (202) when `cancel_accepted`, refused (403) otherwise.
    fn job_service(
        status: impl Fn(usize, bool) -> Reply + Send + 'static,
        cancel_accepted: bool,
    ) -> FakeServer {
        let mut polls = 0;
        let mut cancelled = false;
        FakeServer::handle(move |request| {
            let path = request.target.split('?').next().unwrap_or_default();
            match (request.method.as_str(), path) {
                ("POST", "/v1/workspaces/w/items/n/jobs/instances") => Reply::status(202).header(
                    "Location",
                    "{base}/v1/workspaces/w/items/n/jobs/instances/job-1",
                ),
                ("GET", "/v1/workspaces/w/items/n/jobs/instances/job-1") => {
                    polls += 1;
                    status(polls, cancelled)
                }
                ("POST", "/v1/workspaces/w/items/n/jobs/instances/job-1/cancel") => {
                    if cancel_accepted {
                        cancelled = true;
                        Reply::status(202)
                    } else {
                        forbidden()
                    }
                }
                _ => Reply::status(599),
            }
        })
    }

    fn job(status: &str) -> Reply {
        Reply::status(200).json(&format!(r#"{{"id":"job-1","status":"{status}"}}"#))
    }

    fn forbidden() -> Reply {
        Reply::status(403).json(r#"{"errorCode":"InsufficientPermissions","message":"no"}"#)
    }

    fn cancels(server: &FakeServer) -> usize {
        server
            .requests()
            .iter()
            .filter(|r| r.method == "POST" && r.target.ends_with("/cancel"))
            .count()
    }

    fn assert_notebook_marker(marker: Value) {
        let started = marker["startedUnix"].as_u64().unwrap();
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!((1..=now).contains(&started));
        assert_eq!(
            marker,
            serde_json::json!({
                "version": 1, "kind": "notebookJob", "workspaceId": "w", "itemId": "n",
                "id": "job-1", "what": "the job", "pid": std::process::id(), "startedUnix": started,
            })
        );
    }

    #[test]
    fn a_completed_notebook_holds_a_complete_marker_until_it_ends() {
        fn inspect(file: &mut File) {
            // On Windows a separate handle cannot read the locked bytes.
            file.rewind().unwrap();
            assert_notebook_marker(serde_json::from_reader(file).unwrap());
        }

        let dir = tempfile::tempdir().unwrap();
        let jobs = dir.path().join("spark.lock.jobs");
        let path = jobs.join("notebookJob-job-1.json");
        let server = job_service(
            move |_, _| {
                let lock = OpenOptions::new().read(true).write(true).open(&path);
                if matches!(
                    lock.map(|file| file.try_lock()),
                    Ok(Err(TryLockError::WouldBlock))
                ) {
                    job("Completed")
                } else {
                    job("Failed")
                }
            },
            true,
        );
        let markers = JobMarkers::beside(&dir.path().join("spark.lock")).with_inspector(inspect);
        let fabric = client(&server, &Arc::new(FakeClock::new())).with_job_markers(markers);
        let run = fabric
            .run_notebook_to_end("w", "n", Duration::from_secs(10), "the job", &mut |_| {})
            .unwrap();
        assert_eq!(run.outcome.unwrap().status, "Completed");
        assert_eq!(fs::read_dir(jobs).unwrap().count(), 0);
    }

    #[test]
    fn a_marker_removal_failure_warns_without_changing_the_notebook_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("spark.lock.jobs")
            .join("notebookJob-job-1.json");
        let blocked = path.clone();
        let server = job_service(
            move |_, _| {
                fs::rename(&blocked, blocked.with_extension("held")).unwrap();
                fs::create_dir(&blocked).unwrap();
                job("Completed")
            },
            true,
        );
        let fabric = client(&server, &Arc::new(FakeClock::new()))
            .with_job_markers(JobMarkers::beside(&dir.path().join("spark.lock")));
        let mut notes = Vec::new();
        let run = fabric
            .run_notebook_to_end("w", "n", Duration::from_secs(10), "the job", &mut |line| {
                notes.push(line.to_owned());
            })
            .unwrap();
        assert_eq!(run.outcome.unwrap().status, "Completed");
        let error = fs::remove_file(path).unwrap_err();
        assert_eq!(
            notes,
            [format!(
                "warning: the marker of job instance job-1 could not be removed: {error}"
            )],
        );
    }

    #[test]
    fn a_failed_notebook_removes_its_marker() {
        let dir = tempfile::tempdir().unwrap();
        let server = job_service(|_, _| job("Failed"), true);
        let fabric = client(&server, &Arc::new(FakeClock::new()))
            .with_job_markers(JobMarkers::beside(&dir.path().join("spark.lock")));
        let run = fabric
            .run_notebook_to_end("w", "n", Duration::from_secs(10), "the job", &mut |_| {})
            .unwrap();
        assert!(matches!(run.outcome, Err(Error::JobFailed { .. })));
        assert_eq!(
            fs::read_dir(dir.path().join("spark.lock.jobs"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn a_timed_out_notebook_removes_its_marker_when_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let server = job_service(
            |_, cancelled| job(if cancelled { "Cancelled" } else { "Running" }),
            true,
        );
        let fabric = client(&server, &Arc::new(FakeClock::new()))
            .with_job_markers(JobMarkers::beside(&dir.path().join("spark.lock")));
        let run = fabric
            .run_notebook_to_end("w", "n", Duration::from_secs(10), "the job", &mut |_| {})
            .unwrap();
        assert!(matches!(run.outcome, Err(Error::JobWaitFailed(f))
            if matches!(f.cause, Error::Timeout { .. }) && f.settled == JobSettlement::Cancelled));
        assert_eq!(cancels(&server), 1);
        assert_eq!(
            fs::read_dir(dir.path().join("spark.lock.jobs"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn a_notebook_that_may_still_run_keeps_its_marker_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let server = job_service(|_, _| job("Running"), true);
        let fabric = client(&server, &Arc::new(FakeClock::new()))
            .with_poll_policy(PollPolicy {
                interval: SETTLE_TIMEOUT / 3,
                ..PollPolicy::default()
            })
            .with_job_markers(JobMarkers::beside(&dir.path().join("spark.lock")));
        let run = fabric
            .run_notebook_to_end("w", "n", Duration::ZERO, "the job", &mut |_| {})
            .unwrap();
        assert!(matches!(run.outcome, Err(Error::JobWaitFailed(f))
            if matches!(f.settled, JobSettlement::MayBeRunning { .. })));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(
                dir.path()
                    .join("spark.lock.jobs")
                    .join("notebookJob-job-1.json"),
            )
            .unwrap();
        file.try_lock().unwrap();
        assert_notebook_marker(serde_json::from_reader(&file).unwrap());
    }

    #[test]
    fn a_job_whose_status_cannot_be_read_and_then_reads_completed_is_a_normal_outcome() {
        // The first poll is refused; the next read finds the job over, so nothing is cancelled,
        // and the run is what a normal wait would have given: the job's tables are written.
        let server = job_service(
            |poll, _| {
                if poll == 1 {
                    forbidden()
                } else {
                    job("Completed")
                }
            },
            true,
        );
        let clock = Arc::new(FakeClock::new());
        let mut notes = Vec::new();
        let run = client(&server, &clock)
            .run_notebook_to_end("w", "n", Duration::from_secs(600), "the job", &mut |line| {
                notes.push(line.to_owned());
            })
            .unwrap();
        let instance = run.outcome.unwrap();
        assert_eq!(instance.status, "Completed");
        assert_eq!(cancels(&server), 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("403"), "{notes:?}");
        assert!(
            notes[0].contains("job instance job-1 had ended on its own as Completed"),
            "{notes:?}"
        );
    }

    #[test]
    fn a_job_whose_status_cannot_be_read_and_then_reads_failed_keeps_the_service_s_reason() {
        let server = job_service(
            |poll, _| {
                if poll == 1 {
                    forbidden()
                } else {
                    Reply::status(200).json(
                        r#"{"id":"job-1","status":"Failed","failureReason":{"errorCode":"NotebookFailed","message":"a cell raised"}}"#,
                    )
                }
            },
            true,
        );
        let clock = Arc::new(FakeClock::new());
        let run = client(&server, &clock)
            .run_notebook_to_end("w", "n", Duration::from_secs(600), "the job", &mut |_| {})
            .unwrap();
        let Err(Error::JobFailed {
            status, failure, ..
        }) = run.outcome
        else {
            panic!("{:?}", run.outcome);
        };
        assert_eq!(status, "Failed");
        let failure = failure.unwrap();
        assert_eq!(failure.error_code.as_deref(), Some("NotebookFailed"));
        assert_eq!(failure.message.as_deref(), Some("a cell raised"));
        assert_eq!(cancels(&server), 0);
    }

    #[test]
    fn a_job_that_completes_before_its_cancel_takes_effect_is_a_normal_outcome() {
        // Still running when the wait times out; the cancel is accepted, but the job completes.
        let server = job_service(
            |_, cancelled| job(if cancelled { "Completed" } else { "InProgress" }),
            true,
        );
        let clock = Arc::new(FakeClock::new());
        let run = client(&server, &clock)
            .run_notebook_to_end("w", "n", Duration::from_secs(10), "the job", &mut |_| {})
            .unwrap();
        assert_eq!(run.outcome.unwrap().status, "Completed");
        assert_eq!(cancels(&server), 1);
    }

    #[test]
    fn a_job_that_does_not_finish_in_time_is_cancelled_and_the_cancel_confirmed() {
        let server = job_service(
            |_, cancelled| job(if cancelled { "Cancelled" } else { "InProgress" }),
            true,
        );
        let clock = Arc::new(FakeClock::new());
        let mut notes = Vec::new();
        let run = client(&server, &clock)
            .run_notebook_to_end("w", "n", Duration::from_secs(10), "the job", &mut |line| {
                notes.push(line.to_owned());
            })
            .unwrap();
        let error = run.outcome.unwrap_err();
        let Error::JobWaitFailed(failure) = &error else {
            panic!("{error}");
        };
        let (cause, settled) = (&failure.cause, &failure.settled);
        assert!(matches!(cause, Error::Timeout { .. }), "{cause}");
        assert_eq!(settled, &JobSettlement::Cancelled);
        assert_eq!(cancels(&server), 1);
        // The status was read after the cancel, before returning.
        let last = server.requests().last().map(|r| r.method.clone());
        assert_eq!(last.as_deref(), Some("GET"));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].contains("cancelling job instance job-1"),
            "{notes:?}"
        );
    }

    #[test]
    fn a_job_whose_cancel_fails_is_named_so_that_a_person_can_stop_it() {
        // Running throughout; the cancel is refused, and the last polls cannot be read.
        let server = job_service(
            |poll, _| {
                if poll < 20 {
                    job("InProgress")
                } else {
                    Reply::status(404).json(r#"{"errorCode":"EntityNotFound","message":"gone"}"#)
                }
            },
            false,
        );
        let clock = Arc::new(FakeClock::new());
        let mut notes = Vec::new();
        let run = client(&server, &clock)
            .run_notebook_to_end("w", "n", Duration::from_secs(10), "the job", &mut |line| {
                notes.push(line.to_owned());
            })
            .unwrap();
        let error = run.outcome.unwrap_err();
        let Error::JobWaitFailed(failure) = &error else {
            panic!("{error}");
        };
        let settled = &failure.settled;
        let JobSettlement::MayBeRunning {
            cancel_error,
            last_status,
            last_error,
            waited,
        } = settled
        else {
            panic!("{error}");
        };
        assert!(
            cancel_error.as_deref().is_some_and(|e| e.contains("403")),
            "{error}"
        );
        assert_eq!(last_status.as_deref(), Some("InProgress"));
        assert!(
            last_error.as_deref().is_some_and(|e| e.contains("404")),
            "{error}"
        );
        // It kept polling for the whole settling window before giving up.
        assert!(
            *waited + Duration::from_secs(3) > SETTLE_TIMEOUT,
            "{waited:?}"
        );
        let text = error.to_string();
        for part in [
            "the job (job instance job-1) may still be running",
            "its status last read InProgress, then could not be read (",
            "Stop it by hand",
            "/v1/workspaces/w/items/n/jobs/instances/job-1/cancel",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert_eq!(notes.last(), Some(&text));
    }

    #[test]
    fn job_submission_is_not_retried_on_server_errors() {
        let server = FakeServer::start(vec![Reply::status(503)]);
        let clock = Arc::new(FakeClock::new());
        let error = client(&server, &clock)
            .run_job("w", "n", "RunNotebook", None)
            .unwrap_err();
        assert_eq!(error.status(), Some(503));
        assert_eq!(server.requests().len(), 1);
    }
}
