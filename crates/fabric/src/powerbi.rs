//! The Power BI REST API for semantic models: enhanced refresh (which reframes a Direct Lake
//! model) and the `executeQueries` endpoint.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::Audience;
use crate::encoding::{encode_component, parse_utc_micros};
use crate::error::{Error, ServiceError, ServiceErrorDetail};
use crate::fabric::PollPolicy;
use crate::http::{HttpClient, Method, Request, Response};
use crate::quota::{RequestQuota, execute_dax_queries_quota, execute_queries_quota};

/// The public Power BI REST endpoint, including the `myorg` scope.
pub const POWERBI_API: &str = "https://api.powerbi.com/v1.0/myorg";

mod attestation;
pub use attestation::RefreshEntry;

/// The longest wait between two polls of a refresh that gives no `Retry-After`: the wait
/// doubles from the poll policy's interval up to this. A Direct Lake refresh takes from a few
/// seconds to minutes; polling a long one every two seconds adds requests under the user's
/// allowance and nothing else.
const MAX_REFRESH_POLL: Duration = Duration::from_secs(10);

/// Refresh states after which the service does no more work.
const TERMINAL: [&str; 4] = ["Completed", "Failed", "Cancelled", "Disabled"];

/// The outcome of a completed refresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RefreshOutcome {
    /// `Completed`.
    pub status: String,
    /// The extended status, when given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extended_status: Option<String>,
    /// How many times the refresh was polled.
    pub polls: u32,
    /// Wall-clock time from the request to the terminal state, as measured by the client.
    pub elapsed_ms: u64,
    /// The service's own duration (end time minus start time), when both are given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_ms: Option<u64>,
}

/// The state of an enhanced refresh (`GET .../refreshes/{requestId}`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshState {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    extended_status: Option<String>,
    #[serde(default)]
    start_time: Option<String>,
    #[serde(default)]
    end_time: Option<String>,
    #[serde(default)]
    messages: Vec<Value>,
    #[serde(default)]
    service_exception_json: Option<String>,
}

/// A semantic model as the Power BI datasets list gives it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Dataset {
    /// The id (the semantic model's item id).
    pub id: String,
    /// The name.
    #[serde(default)]
    pub name: String,
    /// When it was created (RFC 3339).
    #[serde(default)]
    pub created_date: Option<String>,
}

/// A client for the Power BI REST API, sharing the blocking [`HttpClient`].
#[derive(Debug, Clone)]
pub struct PowerBiClient {
    http: HttpClient,
    base: String,
    poll: PollPolicy,
    quota: Option<Arc<RequestQuota>>,
    dax_quota: Option<Arc<RequestQuota>>,
}

impl PowerBiClient {
    /// A client for the public endpoint. Its `executeQueries` and `executeDaxQueries` requests
    /// are sent within the process's quotas for each ([`execute_queries_quota`],
    /// [`execute_dax_queries_quota`]).
    #[must_use]
    pub fn new(http: HttpClient) -> Self {
        Self::with_base_url(http, POWERBI_API)
            .with_quotas(execute_queries_quota(), execute_dax_queries_quota())
    }

    /// A client for another endpoint (tests), with no quota. `base` includes `/v1.0/myorg`.
    #[must_use]
    pub fn with_base_url(http: HttpClient, base: &str) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            poll: PollPolicy {
                interval: Duration::from_secs(2),
                ..PollPolicy::default()
            },
            quota: None,
            dax_quota: None,
        }
    }

    /// Sends every `executeQueries` and `executeDaxQueries` request within the one `quota`.
    #[must_use]
    pub fn with_quota(self, quota: Arc<RequestQuota>) -> Self {
        self.with_quotas(quota.clone(), quota)
    }

    /// Sends the `executeQueries` requests within `queries` and the `executeDaxQueries` requests
    /// within `dax_queries`.
    #[must_use]
    pub fn with_quotas(
        mut self,
        queries: Arc<RequestQuota>,
        dax_queries: Arc<RequestQuota>,
    ) -> Self {
        self.quota = Some(queries);
        self.dax_quota = Some(dax_queries);
        self
    }

    /// The quota of the `executeQueries` requests, if any.
    #[must_use]
    pub fn quota(&self) -> Option<&Arc<RequestQuota>> {
        self.quota.as_ref()
    }

    /// The quota of the `executeDaxQueries` requests, if any.
    #[must_use]
    pub fn dax_queries_quota(&self) -> Option<&Arc<RequestQuota>> {
        self.dax_quota.as_ref()
    }

    /// Replaces the polling policy for refreshes.
    #[must_use]
    pub fn with_poll_policy(mut self, poll: PollPolicy) -> Self {
        self.poll = poll;
        self
    }

    /// The HTTP client.
    #[must_use]
    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    /// Lists the semantic models (datasets) of a workspace, with when each was created.
    ///
    /// # Errors
    ///
    /// Any [`Error`] from the service or the transport.
    pub fn list_datasets(&self, workspace_id: &str) -> Result<Vec<Dataset>, Error> {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            value: Vec<Dataset>,
        }
        let url = format!(
            "{}/groups/{}/datasets",
            self.base,
            encode_component(workspace_id)
        );
        let page: Page = self
            .http
            .send(&Request::new(Method::Get, &url, Audience::PowerBi))?
            .json("GET /groups/{id}/datasets")?;
        Ok(page.value)
    }

    /// The URL of a dataset (semantic model) resource.
    #[must_use]
    pub fn dataset_url(&self, workspace_id: &str, dataset_id: &str, rest: &str) -> String {
        format!(
            "{}/groups/{}/datasets/{}/{rest}",
            self.base,
            encode_component(workspace_id),
            encode_component(dataset_id)
        )
    }

    /// Runs a full enhanced refresh of a semantic model and waits for it. For a Direct Lake
    /// model this reframes it: the model takes the current version of every Delta table, which
    /// a new model needs before its tables can be queried.
    ///
    /// The request is not retried on server errors (a refresh is not idempotent); a refresh
    /// already in progress is [`Error::Api`] with status 409.
    ///
    /// # Errors
    ///
    /// [`Error::JobFailed`] when the refresh ends in another state than `Completed` (the
    /// service's messages are in the failure), [`Error::Timeout`] when it does not end within
    /// the poll policy's timeout, and any [`Error`] from the requests.
    pub fn refresh(&self, workspace_id: &str, dataset_id: &str) -> Result<RefreshOutcome, Error> {
        self.refresh_of(workspace_id, dataset_id, RefreshType::Full)
    }

    /// Runs an enhanced refresh of the given type and waits for it, like [`Self::refresh`].
    ///
    /// # Errors
    ///
    /// As [`Self::refresh`].
    pub fn refresh_of(
        &self,
        workspace_id: &str,
        dataset_id: &str,
        kind: RefreshType,
    ) -> Result<RefreshOutcome, Error> {
        let clock = self.http.clock();
        let start = clock.now();
        let body = serde_json::json!({
            "type": kind.as_str(),
            "commitMode": "transactional",
            "retryCount": 0,
        });
        // A refresh of the same model with the same body can be repeated: a server error is
        // retried like a read's. A first attempt that did start leaves the repeat a 409
        // (another refresh is executing), which is not retried and fails as before.
        let request = Request::new(
            Method::Post,
            self.dataset_url(workspace_id, dataset_id, "refreshes"),
            Audience::PowerBi,
        )
        .json(&body)?
        .idempotent();
        let accepted = self.http.send(&request)?;
        let state_url = refresh_state_url(&accepted).map_or_else(
            || {
                accepted
                    .request_id()
                    .map(|id| {
                        self.dataset_url(
                            workspace_id,
                            dataset_id,
                            &format!("refreshes/{}", encode_component(id)),
                        )
                    })
                    .ok_or_else(|| Error::UnexpectedResponse {
                        context: "POST .../refreshes".to_owned(),
                        message: "neither Location nor a request id is present".to_owned(),
                    })
            },
            Ok,
        )?;
        let refresh_id = state_url.rsplit('/').next().unwrap_or_default().to_owned();
        let mut polls = 0;
        let mut wait = accepted.retry_after();
        loop {
            let backoff = self
                .poll
                .interval
                .saturating_mul(1_u32 << polls.min(8))
                .min(MAX_REFRESH_POLL.max(self.poll.interval));
            let delay = wait.map_or(backoff, |d| d.min(self.poll.max_interval));
            if clock.now().duration_since(start) + delay > self.poll.timeout {
                return Err(Error::Timeout {
                    what: format!("refresh {refresh_id}"),
                    waited: clock.now().duration_since(start),
                });
            }
            clock.sleep(delay);
            polls += 1;
            let response =
                self.http
                    .send(&Request::new(Method::Get, &state_url, Audience::PowerBi))?;
            let state: RefreshState = response.json("GET .../refreshes/{id}")?;
            let status = state.status.clone().unwrap_or_default();
            if !TERMINAL.contains(&status.as_str()) {
                wait = response.retry_after();
                continue;
            }
            if status != "Completed" {
                return Err(Error::JobFailed {
                    job_instance_id: refresh_id,
                    status,
                    failure: Some(Box::new(refresh_failure(&state))),
                });
            }
            let elapsed = clock.now().duration_since(start);
            return Ok(RefreshOutcome {
                status,
                extended_status: state.extended_status.clone(),
                polls,
                elapsed_ms: millis(elapsed),
                service_ms: service_duration(&state),
            });
        }
    }

    /// Sends an `executeQueries` request body and returns the response whatever its status,
    /// so that the caller can decode the DAX error of a `400` answer. A query only reads, so
    /// the request is retried like a `GET`, within `time_limit` for every attempt together; a
    /// query still running when the limit passes is abandoned, not repeated.
    ///
    /// # Errors
    ///
    /// [`Error::TimedOut`], [`Error::Transport`] or [`Error::Token`].
    pub fn execute_queries(
        &self,
        workspace_id: &str,
        dataset_id: &str,
        body: &Value,
        time_limit: Duration,
    ) -> Result<(Request, Response), Error> {
        let request = Request::new(
            Method::Post,
            self.dataset_url(workspace_id, dataset_id, "executeQueries"),
            Audience::PowerBi,
        )
        .json(body)?
        .idempotent()
        .time_limit(time_limit);
        let request = match &self.quota {
            Some(quota) => request.quota(quota.clone()),
            None => request,
        };
        let response = self.http.send_any_status(&request)?;
        Ok((request, response))
    }

    /// Sends a query text to `executeDaxQueries`, the endpoint that answers in Arrow IPC
    /// streams, one per `EVALUATE` statement ([`crate::arrow`]), and returns the response
    /// whatever its status. Retried and limited as [`Self::execute_queries`], and sent within
    /// its own quota.
    ///
    /// # Errors
    ///
    /// [`Error::TimedOut`], [`Error::Transport`] or [`Error::Token`].
    pub fn execute_dax_queries(
        &self,
        workspace_id: &str,
        dataset_id: &str,
        text: &str,
        time_limit: Duration,
    ) -> Result<(Request, Response), Error> {
        self.dax_request(workspace_id, dataset_id, text, |r| r.time_limit(time_limit))
    }

    pub(crate) fn clock(&self) -> &dyn crate::http::Clock {
        self.http.clock()
    }

    pub(crate) fn dax_request(
        &self,
        workspace_id: &str,
        dataset_id: &str,
        text: &str,
        configure: impl FnOnce(Request) -> Request,
    ) -> Result<(Request, Response), Error> {
        let request = Request::new(
            Method::Post,
            self.dataset_url(workspace_id, dataset_id, "executeDaxQueries"),
            Audience::PowerBi,
        )
        .json(&serde_json::json!({ "query": text }))?
        .header("Accept", "application/vnd.apache.arrow.stream")
        .idempotent();
        let request = configure(request);
        let request = match &self.dax_quota {
            Some(quota) => request.quota(quota.clone()),
            None => request,
        };
        let response = self.http.send_any_status(&request)?;
        Ok((request, response))
    }
}

/// The type of an enhanced refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshType {
    /// `full`: for Direct Lake, reframe to the current version of every Delta table.
    Full,
    /// `clearValues`: drop the data the model holds in memory. For Direct Lake this evicts
    /// every transcoded column; the next query after a `full` refresh pages in what it reads.
    ClearValues,
}

impl RefreshType {
    /// The value of the request's `type` field.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::ClearValues => "clearValues",
        }
    }
}

/// The refresh state URL from a `202 Accepted` answer. Its host may differ from the request's
/// (the answer names the cluster that holds the model).
fn refresh_state_url(accepted: &Response) -> Option<String> {
    accepted
        .header("location")
        .filter(|l| l.starts_with("https://") || l.starts_with("http://"))
        .map(str::to_owned)
}

fn refresh_failure(state: &RefreshState) -> ServiceError {
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut error = ServiceError {
        error_code: state.extended_status.clone(),
        ..ServiceError::default()
    };
    for message in &state.messages {
        error.more_details.push(ServiceErrorDetail {
            error_code: text(message, "code"),
            message: text(message, "message"),
        });
    }
    if let Some(exception) = &state.service_exception_json {
        error.message = Some(exception.clone());
    } else if let Some(first) = error.more_details.first() {
        error.message.clone_from(&first.message);
    }
    error
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Milliseconds between the service's start and end times, when both can be read.
fn service_duration(state: &RefreshState) -> Option<u64> {
    let start = parse_utc_micros(state.start_time.as_deref()?)?;
    let end = parse_utc_micros(state.end_time.as_deref()?)?;
    u64::try_from((end - start) / 1000).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    fn client(server: &FakeServer) -> (PowerBiClient, Arc<FakeClock>) {
        let clock = Arc::new(FakeClock::new());
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone());
        (
            PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg")),
            clock,
        )
    }

    #[test]
    fn refresh_polls_the_location_until_completed() {
        let server = FakeServer::start(vec![
            Reply::status(202)
                .header("Location", "{base}/elsewhere/refreshes/r-1")
                .header("RequestId", "r-1"),
            Reply::status(202).json(r#"{"status":"Unknown","extendedStatus":"NotStarted"}"#),
            Reply::status(200).json(
                r#"{"status":"Completed","extendedStatus":"Completed",
                    "startTime":"2026-01-01T23:59:59.5","endTime":"2026-01-02T00:00:08.25"}"#,
            ),
        ]);
        let (pbi, clock) = client(&server);
        let outcome = pbi.refresh("ws-0001", "ds-0001").unwrap();
        assert_eq!(outcome.status, "Completed");
        assert_eq!(outcome.polls, 2);
        assert_eq!(outcome.service_ms, Some(8750));
        // Without Retry-After the wait doubles from the interval.
        assert_eq!(
            clock.sleeps(),
            vec![Duration::from_secs(2), Duration::from_secs(4)]
        );
        let requests = server.requests();
        assert_eq!(requests[0].method, "POST");
        assert_eq!(
            requests[0].target,
            "/v1.0/myorg/groups/ws-0001/datasets/ds-0001/refreshes"
        );
        assert_eq!(requests[0].body_json()["type"], "full");
        assert_eq!(requests[1].target, "/elsewhere/refreshes/r-1");
        assert_eq!(
            requests[1].header("authorization"),
            Some("Bearer test-token")
        );
    }

    #[test]
    fn clear_values_refresh_sends_its_type() {
        let server = FakeServer::start(vec![
            Reply::status(202).header("Location", "{base}/elsewhere/refreshes/r-2"),
            Reply::status(200).json(r#"{"status":"Completed"}"#),
        ]);
        let (pbi, _clock) = client(&server);
        pbi.refresh_of("ws-0001", "ds-0001", RefreshType::ClearValues)
            .unwrap();
        assert_eq!(server.requests()[0].body_json()["type"], "clearValues");
    }

    #[test]
    fn refresh_without_location_uses_the_request_id() {
        let server = FakeServer::start(vec![
            Reply::status(202).header("RequestId", "r-2"),
            Reply::status(200).json(r#"{"status":"Completed"}"#),
        ]);
        let (pbi, _) = client(&server);
        pbi.refresh("ws-0001", "ds-0001").unwrap();
        assert_eq!(
            server.requests()[1].target,
            "/v1.0/myorg/groups/ws-0001/datasets/ds-0001/refreshes/r-2"
        );
    }

    #[test]
    fn failed_refresh_surfaces_the_service_messages() {
        let server = FakeServer::start(vec![
            Reply::status(202).header("Location", "{base}/refreshes/r-3"),
            Reply::status(200).json(
                r#"{"status":"Failed","extendedStatus":"Failed","messages":[
                    {"code":"DMTS_DatasourceHasNoCredentialError","message":"no credentials","type":"Error"}]}"#,
            ),
        ]);
        let (pbi, _) = client(&server);
        let error = pbi.refresh("ws-0001", "ds-0001").unwrap_err();
        let Error::JobFailed {
            job_instance_id,
            status,
            failure,
        } = &error
        else {
            panic!("{error:?}");
        };
        assert_eq!(job_instance_id, "r-3");
        assert_eq!(status, "Failed");
        let failure = failure.as_deref().unwrap();
        assert_eq!(failure.message.as_deref(), Some("no credentials"));
        assert!(
            error
                .to_string()
                .contains("DMTS_DatasourceHasNoCredentialError")
        );
    }

    #[test]
    fn a_refresh_the_service_answers_with_a_server_error_is_sent_again() {
        let server = FakeServer::start(vec![
            Reply::status(500).json(r#"{"Message":"An error has occurred."}"#),
            Reply::status(202).header("Location", "{base}/refreshes/r-5"),
            Reply::status(200).json(r#"{"status":"Completed"}"#),
        ]);
        let (pbi, _) = client(&server);
        let outcome = pbi.refresh("ws-0001", "ds-0001").unwrap();
        assert_eq!(outcome.status, "Completed");
        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            (requests[0].method.as_str(), requests[1].method.as_str()),
            ("POST", "POST")
        );
    }

    #[test]
    fn refresh_in_progress_is_a_conflict_and_not_retried() {
        let server = FakeServer::start(vec![Reply::status(409).json(
            r#"{"error":{"code":"InvalidRequest","message":"Another refresh request is already executing"}}"#,
        )]);
        let (pbi, _) = client(&server);
        let error = pbi.refresh("ws-0001", "ds-0001").unwrap_err();
        assert_eq!(error.status(), Some(409));
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn refresh_times_out() {
        let server = FakeServer::start(vec![
            Reply::status(202).header("Location", "{base}/refreshes/r-4"),
            Reply::status(202).json(r#"{"status":"Unknown"}"#),
            Reply::status(202).json(r#"{"status":"Unknown"}"#),
        ]);
        let (pbi, _) = client(&server);
        let pbi = pbi.with_poll_policy(PollPolicy {
            interval: Duration::from_secs(10),
            max_interval: Duration::from_secs(10),
            timeout: Duration::from_secs(25),
        });
        let error = pbi.refresh("ws-0001", "ds-0001").unwrap_err();
        assert!(matches!(error, Error::Timeout { .. }), "{error:?}");
    }
}
