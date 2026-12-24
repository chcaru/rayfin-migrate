use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;
use ureq::http::Uri;

use super::{FabricClient, Item};
use crate::attestation::{
    Cause, Guid, ItemKind, RevisionMismatch, Target, decode, definition_request, evidence, request,
};
use crate::http::{Method, Response};
use crate::{Audience, ItemDefinition, PowerBiClient, fabric::OperationState};

impl FabricClient {
    /// Reads scoped metadata, then passes both definitions and the checked workspace and model names to
    /// the caller's matcher under the same deadline, clock and account.
    ///
    /// # Errors
    /// The clients do not share an account and clock, or any required read fails or expires.
    pub fn read_definition_pair<T>(
        &self,
        pbi: &PowerBiClient,
        target: &Target,
        deadline: Instant,
        compare: impl FnOnce(ItemDefinition, ItemDefinition, &str, &str) -> Result<T, RevisionMismatch>,
    ) -> Result<T, RevisionMismatch> {
        evidence(self.http.shares_read_context(pbi.http()))?;
        let workspace = RevisionMismatch::during("definition workspace", || {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Workspace {
                id: String,
                display_name: String,
            }
            let id = target.workspace();
            let url = self.url(&format!("workspaces/{}", id.as_str()));
            let reply = request(&self.http, Audience::Fabric, url, deadline)?;
            let value: Workspace = decode(&self.http, &reply, deadline)?;
            evidence(&Guid::parse(&value.id)? == id && !value.display_name.trim().is_empty())?;
            Ok(value.display_name)
        })?;
        self.check_item(target, ItemKind::Report, deadline)?;
        let name = self.definition_model_name(target, deadline)?;
        pbi.check_report(target, deadline)?;
        let report = self.read_definition(target, ItemKind::Report, deadline)?;
        let model = self.read_definition(target, ItemKind::SemanticModel, deadline)?;
        crate::attestation::before_deadline(&self.http, deadline)?;
        let matched = compare(report, model, &workspace, &name)?;
        crate::attestation::before_deadline(&self.http, deadline)?;
        Ok(matched)
    }

    fn definition_model_name(
        &self,
        target: &Target,
        deadline: Instant,
    ) -> Result<String, RevisionMismatch> {
        RevisionMismatch::during("definition model item", || {
            let (workspace, id) = (target.workspace(), target.item(ItemKind::SemanticModel));
            let url = self.workspace_url(workspace.as_str(), &format!("items/{}", id.as_str()));
            let reply = request(&self.http, Audience::Fabric, url, deadline)?;
            let item: Item = decode(&self.http, &reply, deadline)?;
            evidence(
                &Guid::parse(item.workspace_id.as_deref().unwrap_or_default())? == workspace
                    && &Guid::parse(&item.id)? == id
                    && item.item_type == "SemanticModel"
                    && !item.display_name.trim().is_empty(),
            )?;
            Ok(item.display_name)
        })
    }

    pub(crate) fn read_definition(
        &self,
        target: &Target,
        kind: ItemKind,
        deadline: Instant,
    ) -> Result<ItemDefinition, RevisionMismatch> {
        #[rustfmt::skip]
        let (format, post, envelope, operation) = match kind {
            ItemKind::Report => (
                "PBIR", "report definition POST", "report definition envelope or format",
                ["report accepted operation address", "report operation poll", "report operation state", "report follow-up address", "report operation result"],
            ),
            ItemKind::SemanticModel => (
                "TMDL", "model definition POST", "model definition envelope or format",
                ["model accepted operation address", "model operation poll", "model operation state", "model follow-up address", "model operation result"],
            ),
        };
        let route = format!(
            "items/{}/getDefinition?format={format}",
            target.item(kind).as_str()
        );
        let url = self.workspace_url(target.workspace().as_str(), &route);
        let reply = RevisionMismatch::during(post, || {
            let reply = definition_request(&self.http, Method::Post, url, deadline)?;
            if !matches!(reply.status, 200 | 202) {
                return Err(RevisionMismatch::new(Cause::Status(reply.status)));
            }
            Ok(reply)
        })?;
        let reply = if reply.status == 202 {
            self.definition_result(reply, deadline, operation)?
        } else {
            reply
        };
        RevisionMismatch::during(envelope, || {
            #[derive(Deserialize)]
            struct Envelope {
                definition: ItemDefinition,
            }
            let Envelope { definition } = decode(&self.http, &reply, deadline)?;
            // Typed decoding rejects repeated proof fields; the shape check rejects positional arrays.
            let shape: Value = decode(&self.http, &reply, deadline)?;
            evidence(
                shape
                    .pointer("/definition/parts")
                    .and_then(Value::as_array)
                    .is_some_and(|p| p.iter().all(Value::is_object))
                    && shape
                        .pointer("/definition/format")
                        .is_none_or(|f| f.as_str() == Some(format))
                    && definition_shape(&definition, kind),
            )?;
            crate::attestation::before_deadline(&self.http, deadline)?;
            Ok(definition)
        })
    }

    fn definition_result(
        &self,
        mut reply: Response,
        deadline: Instant,
        [accepted, poll, state, address, result]: [&'static str; 5],
    ) -> Result<Response, RevisionMismatch> {
        let operation =
            RevisionMismatch::during(accepted, || operation_at(&self.base, &reply, None, false))?;
        let state_url = self.url(&format!("operations/{}", operation.as_str()));
        let clock = self.http.clock();
        loop {
            reply = RevisionMismatch::during(poll, || {
                let delay = match header(&reply, "retry-after")? {
                    None => self.poll.interval,
                    Some(value) => retry_delay(value, clock.wall())?.max(Duration::from_secs(1)),
                };
                if delay >= deadline.saturating_duration_since(clock.now()) {
                    return Err(RevisionMismatch::new(Cause::Deadline));
                }
                clock.sleep(delay);
                definition_request(&self.http, Method::Get, state_url.clone(), deadline)
            })?;
            let succeeded = RevisionMismatch::during(state, || {
                let state: OperationState = decode(&self.http, &reply, deadline)?;
                evidence(
                    reply.body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
                        && matches!(
                            state.status.as_str(),
                            "Succeeded" | "Running" | "NotStarted"
                        ),
                )?;
                Ok(state.status == "Succeeded")
            })?;
            RevisionMismatch::during(address, || {
                operation_at(&self.base, &reply, Some(&operation), succeeded)
            })?;
            if succeeded {
                return RevisionMismatch::during(result, || {
                    definition_request(
                        &self.http,
                        Method::Get,
                        format!("{state_url}/result"),
                        deadline,
                    )
                });
            }
        }
    }
}

pub(super) fn definition_shape(definition: &ItemDefinition, kind: ItemKind) -> bool {
    #[rustfmt::skip]
    let (required, suffix) = match kind {
        ItemKind::Report => (["definition.pbir", "definition/report.json", "definition/version.json"], ".json"),
        ItemKind::SemanticModel => (["definition.pbism", "definition/database.tmdl", "definition/model.tmdl"], ".tmdl"),
    };
    required
        .iter()
        .all(|path| definition.parts.iter().any(|p| p.path == *path))
        && (suffix == ".json"
            || definition
                .parts
                .iter()
                .any(|p| p.path.starts_with("definition/tables/")))
        && definition.parts.iter().all(|p| {
            p.payload_type == "InlineBase64"
                && (p.path == required[0]
                    || p.path == ".platform"
                    || (p.path.starts_with("definition/") && p.path.ends_with(suffix))
                    || (suffix == ".json"
                        && p.path.starts_with("StaticResources/")
                        && p.path.ends_with(suffix)))
        })
}

pub(super) fn retry_delay(
    value: &str,
    wall: std::time::SystemTime,
) -> Result<Duration, RevisionMismatch> {
    let bad = RevisionMismatch::new(Cause::InvalidReply);
    if value.bytes().all(|b| b.is_ascii_digit()) {
        return value.parse().map(Duration::from_secs).map_err(|_| bad);
    }
    let date = jiff::fmt::rfc2822::parse(value).map_err(|_| bad)?;
    let when =
        std::time::UNIX_EPOCH + Duration::from_secs(date.timestamp().as_second().max(0) as u64);
    Ok(when.duration_since(wall).unwrap_or_default())
}

pub(super) fn header<'a>(
    reply: &'a Response,
    name: &'static str,
) -> Result<Option<&'a str>, RevisionMismatch> {
    let mut values = reply.header_values(name);
    let value = values.next();
    evidence(values.next().is_none())?;
    Ok(value)
}

pub(super) fn operation_at(
    base: &str,
    reply: &Response,
    known: Option<&Guid>,
    result: bool,
) -> Result<Guid, RevisionMismatch> {
    let bad = RevisionMismatch::new(Cause::Evidence);
    let header_id = header(reply, "x-ms-operation-id")?
        .map(Guid::parse)
        .transpose()?;
    let url_id = header(reply, "location")?
        .map(|location| {
            evidence(!location.contains(['#', '\\']))?;
            let base: Uri = base.parse().map_err(|_| bad)?;
            let url: Uri = location.parse().map_err(|_| bad)?;
            evidence(
                origin(&base).zip(origin(&url)).is_some_and(|(a, b)| {
                    a.0 == b.0
                        && (known.is_some()
                            || header_id.is_some()
                            || (a.1.eq_ignore_ascii_case(b.1) && a.2 == b.2))
                }) && url.query().is_none(),
            )?;
            let path = url
                .path()
                .strip_prefix("/v1")
                .unwrap_or(url.path())
                .strip_prefix("/operations/")
                .ok_or(bad)?;
            Guid::parse(if result {
                path.strip_suffix("/result").ok_or(bad)?
            } else {
                path
            })
        })
        .transpose()?;
    let id = known
        .or(header_id.as_ref())
        .or(url_id.as_ref())
        .ok_or(bad)?;
    evidence(
        [header_id.as_ref(), url_id.as_ref()]
            .into_iter()
            .flatten()
            .all(|other| other == id),
    )?;
    Ok(id.clone())
}

fn origin(url: &Uri) -> Option<(&str, &str, u16)> {
    let (scheme, host, authority) = (url.scheme_str()?, url.host()?, url.authority()?);
    if authority.as_str().contains('@') {
        return None;
    }
    let port = match (authority.port_u16(), scheme) {
        (None, "https") if authority.as_str() == host => 443,
        (None, "http") if authority.as_str() == host => 80,
        (Some(port), "http" | "https") => port,
        _ => return None,
    };
    Some((scheme, host, port))
}
