//! The HTTP layer shared by the Fabric and OneLake clients: authentication, retries with
//! backoff, `Retry-After`, and error decoding.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde::de::DeserializeOwned;
use ureq::http;

use crate::auth::{Audience, TokenProvider};
use crate::error::{ApiError, Error, ServiceError};
use crate::quota::RequestQuota;

mod readiness;
pub use readiness::{ReadCounts, ReadFailure, ReadSession};

/// Time source and sleeper, so that tests can run polling and backoff without waiting.
pub trait Clock: Send + Sync {
    /// The current instant.
    fn now(&self) -> Instant;
    /// Blocks the calling thread for `duration`.
    fn sleep(&self, duration: Duration);
    /// The wall-clock time, which other processes on the machine read the same way: the
    /// shared request quota ([`crate::quota`]) counts in it.
    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// The real clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// When and how often failed requests are retried.
///
/// Throttling (429) is retried for every request, because a throttled request was not
/// processed. Server errors (5xx) and transport failures are retried only for idempotent
/// requests: a create that failed that way may have taken effect, so the caller looks the item
/// up before trying again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Retries after the first attempt.
    pub max_retries: u32,
    /// Backoff before the first retry when the service gives no `Retry-After`; doubles on each
    /// retry.
    pub initial_backoff: Duration,
    /// Largest backoff without `Retry-After`.
    pub max_backoff: Duration,
    /// Largest wait honoured from a `Retry-After` header.
    pub max_retry_after: Duration,
    /// The time limit of a request that does not set its own ([`Request::time_limit`]): every
    /// attempt and every pause between attempts together.
    pub default_time_limit: Duration,
}

/// The time limit of a request that sets none: long enough for the largest upload or download
/// the clients make, short enough that no request can hold a run for more than half an hour.
pub const DEFAULT_TIME_LIMIT: Duration = Duration::from_secs(30 * 60);

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 6,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            max_retry_after: Duration::from_secs(120),
            default_time_limit: DEFAULT_TIME_LIMIT,
        }
    }
}

impl RetryPolicy {
    fn backoff(&self, retry: u32) -> Duration {
        let factor = 1_u32.checked_shl(retry.min(16)).unwrap_or(u32::MAX);
        self.initial_backoff
            .saturating_mul(factor)
            .min(self.max_backoff)
    }
}

/// Whether a request may be repeated without changing the outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Idempotency {
    /// Reads, deletes, overwrites and positioned appends.
    Idempotent,
    /// Creates and job submissions.
    NotIdempotent,
}

/// HTTP methods used by the clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `GET`
    Get,
    /// `POST`
    Post,
    /// `PUT`
    Put,
    /// `PATCH`
    Patch,
    /// `DELETE`
    Delete,
    /// `HEAD`
    Head,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A request to send.
#[derive(Clone)]
pub struct Request {
    method: Method,
    url: String,
    audience: Audience,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    idempotency: Idempotency,
    time_limit: Option<Duration>,
    quota: Option<Arc<RequestQuota>>,
    bound: Option<(Instant, u64)>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("Request");
        debug
            .field("method", &self.method)
            .field("url", &self.url)
            .field("audience", &self.audience)
            .field("headers", &self.headers)
            .field("body", &self.body)
            .field("idempotency", &self.idempotency)
            .field("time_limit", &self.time_limit)
            .field("quota", &self.quota);
        if let Some(bound) = self.bound {
            debug.field("bound", &bound);
        }
        debug.finish()
    }
}

impl Request {
    /// Checks the serialized Arrow query before any token lookup or send.
    #[must_use]
    pub fn matches_arrow_query(&self, url: &str, text: &str) -> bool {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Body {
            query: String,
        }
        self.method == Method::Post
            && self.url == url
            && self.audience == Audience::PowerBi
            && self.headers.len() == 2
            && self.headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("accept")
                    && value == "application/vnd.apache.arrow.stream"
            })
            && self.headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("content-type") && value == "application/json"
            })
            && self.body.as_deref().is_some_and(|body| {
                body.first() == Some(&b'{')
                    && serde_json::from_slice::<Body>(body).is_ok_and(|body| body.query == text)
            })
    }

    /// A request without a body. `GET`, `HEAD` and `DELETE` are idempotent; other methods are
    /// not unless [`Request::idempotent`] says so.
    #[must_use]
    pub fn new(method: Method, url: impl Into<String>, audience: Audience) -> Self {
        let idempotency = match method {
            Method::Get | Method::Head | Method::Delete | Method::Put => Idempotency::Idempotent,
            Method::Post | Method::Patch => Idempotency::NotIdempotent,
        };
        Self {
            method,
            url: url.into(),
            audience,
            headers: Vec::new(),
            body: None,
            idempotency,
            time_limit: None,
            quota: None,
            bound: None,
        }
    }

    pub(crate) fn bounded(mut self, deadline: Instant, bytes: u64) -> Self {
        self.bound = Some((deadline, bytes));
        self
    }

    /// Sends every attempt within `quota`: each waits for it ([`RequestQuota::acquire`]), and a
    /// 429 pauses it for every request that shares it. The wait is in
    /// [`Response::quota_wait_ms`], not in the time limit.
    #[must_use]
    pub fn quota(mut self, quota: Arc<RequestQuota>) -> Self {
        self.quota = Some(quota);
        self
    }

    /// Adds a header.
    #[must_use]
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    /// Sets a JSON body.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] if the value cannot be serialized.
    pub fn json(self, value: &impl serde::Serialize) -> Result<Self, Error> {
        let bytes = serde_json::to_vec(value)
            .map_err(|e| Error::InvalidArgument(format!("cannot serialize a request: {e}")))?;
        Ok(self.header("content-type", "application/json").bytes(bytes))
    }

    /// Sets a raw body. An empty body is still sent, with `Content-Length: 0`.
    #[must_use]
    pub fn bytes(mut self, body: Vec<u8>) -> Self {
        self.body = Some(body);
        self
    }

    /// Marks the request as safe to repeat after a server error.
    #[must_use]
    pub fn idempotent(mut self) -> Self {
        self.idempotency = Idempotency::Idempotent;
        self
    }

    /// Sets the time limit: the request has its final answer within `limit`, counting every
    /// attempt and every pause between attempts, or fails with [`Error::TimedOut`]. The attempt
    /// in flight when the limit passes is abandoned (its connection closed) and not repeated. A
    /// refusal whose pause would pass the limit (a 429's `Retry-After`) is not retried and is
    /// returned as the refusal, not as a time-out.
    /// Without a limit, the client's default applies ([`RetryPolicy::default_time_limit`]).
    #[must_use]
    pub fn time_limit(mut self, limit: Duration) -> Self {
        self.time_limit = Some(limit);
        self
    }

    /// The method.
    #[must_use]
    pub fn method(&self) -> Method {
        self.method
    }

    /// The URL without its query string, for messages.
    #[must_use]
    pub fn display_url(&self) -> &str {
        strip_query(&self.url)
    }
}

fn strip_query(url: &str) -> &str {
    url.split_once('?').map_or(url, |(path, _)| path)
}

/// A response with a success (1xx-3xx) status, read whole.
#[derive(Debug, Clone)]
pub struct Response {
    /// The HTTP status.
    pub status: u16,
    headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
    /// The attempts before this one that were refused and retried, in order: each with its
    /// reason and how long the client slept before the next. Empty when the first attempt
    /// answered. A caller that times the request subtracts nothing on its own: the wall time is
    /// what a viewer waits, and these say how much of it was not the service working.
    pub retries: Vec<RetryWait>,
    /// How long the attempt that gave this response took, in milliseconds (from sending the
    /// request to reading the whole body).
    pub attempt_ms: u64,
    /// How long the attempts waited for the request's quota ([`Request::quota`]) before they
    /// were sent, in milliseconds: time no request was in flight.
    pub quota_wait_ms: u64,
}

/// One refused attempt of a request, and the wait before the next.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryWait {
    /// The status of the refused attempt; none for a transport failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Why it was refused: the service's message (for a 429, its explanation of the limit), or
    /// the transport error; at most 300 characters.
    pub reason: String,
    /// How long the refused attempt took, in milliseconds.
    pub attempt_ms: u64,
    /// How long the client slept before the next attempt, in milliseconds.
    pub wait_ms: u64,
    /// The refusal's `Retry-After`, in seconds, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_s: Option<u64>,
}

impl RetryWait {
    /// Whether the attempt was refused because the service is throttling (HTTP 429).
    #[must_use]
    pub fn throttled(&self) -> bool {
        self.status == Some(429)
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

impl Response {
    pub(crate) fn header_values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers.iter().filter_map(move |(key, value)| {
            key.eq_ignore_ascii_case(name).then_some(value.as_str())
        })
    }

    /// The first value of a header, matched case-insensitively.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The `Retry-After` header, when it is a number of seconds.
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        self.header("retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs)
    }

    /// The request id the service assigned (`requestid` or `x-ms-request-id`).
    #[must_use]
    pub fn request_id(&self) -> Option<&str> {
        self.header("requestid")
            .or_else(|| self.header("x-ms-request-id"))
    }

    /// Decodes the body as JSON.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedResponse`] when the body is not the expected JSON.
    pub fn json<T: DeserializeOwned>(&self, context: &str) -> Result<T, Error> {
        serde_json::from_slice(&self.body).map_err(|e| Error::UnexpectedResponse {
            context: context.to_owned(),
            message: format!("cannot decode the JSON body: {e}"),
        })
    }
}

/// Sends requests with a token, retrying as the [`RetryPolicy`] allows.
#[derive(Clone)]
pub struct HttpClient {
    agent: ureq::Agent,
    tokens: Arc<dyn TokenProvider>,
    retry: RetryPolicy,
    clock: Arc<dyn Clock>,
    max_response_bytes: u64,
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient")
            .field("retry", &self.retry)
            .field("max_response_bytes", &self.max_response_bytes)
            .finish_non_exhaustive()
    }
}

const USER_AGENT: &str = concat!("rayfin-migrate/", env!("CARGO_PKG_VERSION"));

impl HttpClient {
    pub(crate) fn shares_read_context(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.clock, &other.clock) && Arc::ptr_eq(&self.tokens, &other.tokens)
    }

    pub(crate) fn without_retries(&self) -> Self {
        let mut client = self.clone();
        client.retry.max_retries = 0;
        client
    }

    /// A client with the default retry policy and the system clock.
    #[must_use]
    pub fn new(tokens: Arc<dyn TokenProvider>) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            // Redirects would drop the Authorization header; none are expected.
            .max_redirects(0)
            // ureq drops a connection idle for 15 s by default; a paced caller (a quota, the
            // scale fixture's pace) then pays a new TLS connection, about 1 s, on every query.
            .max_idle_age(Duration::from_secs(60))
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(300)))
            .timeout_recv_body(Some(Duration::from_secs(600)))
            .timeout_send_body(Some(Duration::from_secs(600)))
            .build();
        Self {
            agent: config.into(),
            tokens,
            retry: RetryPolicy::default(),
            clock: Arc::new(SystemClock),
            max_response_bytes: 256 * 1024 * 1024,
        }
    }

    /// Replaces the retry policy.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Replaces the clock.
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// The clock, for callers that poll.
    #[must_use]
    pub fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    /// Sends `request`, retrying throttled and transient failures.
    ///
    /// # Errors
    ///
    /// [`Error::Api`] for an error status after the retries, [`Error::Transport`] when the
    /// service cannot be reached, [`Error::Token`] when no token is available.
    pub fn send(&self, request: &Request) -> Result<Response, Error> {
        let response = self.send_any_status(request)?;
        if response.status < 400 {
            Ok(response)
        } else {
            Err(Error::Api(Box::new(decode_error(request, &response))))
        }
    }

    /// Like [`HttpClient::send`], with the same retries, but returns the final response whatever
    /// its status, for callers that decode a service-specific error body.
    ///
    /// # Errors
    ///
    /// [`Error::Transport`] when the service cannot be reached, [`Error::Token`] when no token
    /// is available.
    pub fn send_any_status(&self, request: &Request) -> Result<Response, Error> {
        let default_limit = request.time_limit.unwrap_or(self.retry.default_time_limit);
        let started = self.clock.now();
        let limit = request.bound.map_or(default_limit, |(deadline, _)| {
            deadline.saturating_duration_since(started)
        });
        let mut bytes = request.bound.map(|(_, bytes)| bytes);
        let timed_out = |attempts: u32| Error::TimedOut {
            method: request.method.to_string(),
            url: request.display_url().to_owned(),
            limit,
            attempts,
        };
        let mut retry = 0;
        let mut retries = Vec::new();
        let mut quota_wait = Duration::ZERO;
        // Quota waits count against the time limit only for a bounded request.
        let elapsed = |quota_wait: Duration| {
            self.clock
                .now()
                .duration_since(started)
                .saturating_sub(if request.bound.is_some() {
                    Duration::ZERO
                } else {
                    quota_wait
                })
        };
        if limit.is_zero() && request.bound.is_some() {
            return Err(timed_out(0));
        }
        if let Some(quota) = &request.quota
            && let Ok(token) = self.tokens.token(request.audience)
        {
            // The service counts requests per signed-in identity, so the quota is shared with
            // every process signed in as the same one.
            quota.bind_identity(token.secret());
        }
        loop {
            if let Some(quota) = &request.quota {
                quota_wait += match request.bound {
                    Some((deadline, _)) => quota
                        .acquire_before(self.clock.as_ref(), deadline)
                        .ok_or_else(|| timed_out(retry))?,
                    None => quota.acquire(self.clock.as_ref()),
                };
            }
            let remaining = limit.saturating_sub(elapsed(quota_wait));
            if remaining.is_zero() {
                return Err(timed_out(retry));
            }
            let attempt_started = self.clock.now();
            let outcome = match self.send_once(request, remaining, bytes) {
                Err(Attempt::OutOfTime) => return Err(timed_out(retry + 1)),
                Err(Attempt::Failed(error)) => Err(error),
                Ok(response) => Ok(response),
            };
            if let (Some(left), Ok(response)) = (&mut bytes, &outcome) {
                *left -= response.body.len() as u64;
            }
            let retryable = match &outcome {
                Ok(response) if response.status == 429 => Some(response.retry_after()),
                Ok(response)
                    if response.status >= 500 && request.idempotency == Idempotency::Idempotent =>
                {
                    Some(response.retry_after())
                }
                Err(Error::Transport { .. }) if request.idempotency == Idempotency::Idempotent => {
                    Some(None)
                }
                _ => None,
            };
            if let Some(retry_after) = retryable
                && retry < self.retry.max_retries
            {
                let delay = retry_after.map_or_else(
                    || self.retry.backoff(retry),
                    |d| d.min(self.retry.max_retry_after),
                );
                let status = outcome.as_ref().ok().map(|r| r.status);
                if status == Some(429)
                    && let Some(quota) = &request.quota
                {
                    // The allowance is the user's: every request sharing the quota waits too.
                    quota.pause(self.clock.as_ref(), delay, request.bound.is_some());
                }
                // A pause that leaves no time for the next attempt ends the request with the
                // answer it had: a refusal is reported as one, never as a time-out.
                if elapsed(quota_wait) + delay < limit {
                    retries.push(RetryWait {
                        status,
                        reason: refusal(request, &outcome),
                        attempt_ms: millis(self.clock.now().duration_since(attempt_started)),
                        wait_ms: millis(delay),
                        retry_after_s: retry_after.map(|d| d.as_secs()),
                    });
                    self.clock.sleep(delay);
                    retry += 1;
                    continue;
                }
            }
            return outcome.map(|mut response| {
                response.attempt_ms = millis(self.clock.now().duration_since(attempt_started));
                response.retries = retries;
                response.quota_wait_ms = millis(quota_wait);
                response
            });
        }
    }

    /// One attempt, cut off after `remaining`.
    fn send_once(
        &self,
        request: &Request,
        remaining: Duration,
        bytes: Option<u64>,
    ) -> Result<Response, Attempt> {
        let token = self.tokens.token(request.audience)?;
        let transport = |message: String| Error::Transport {
            method: request.method.to_string(),
            url: request.display_url().to_owned(),
            message,
        };
        let failed = |context: &str, e: ureq::Error| match e {
            ureq::Error::Timeout(ureq::Timeout::Global) => Attempt::OutOfTime,
            other => Attempt::Failed(transport(format!("{context}{other}"))),
        };
        let limit = Some(if let Some((deadline, _)) = request.bound {
            let remaining = deadline.saturating_duration_since(self.clock.now());
            if remaining.is_zero() {
                return Err(Attempt::OutOfTime);
            }
            remaining
        } else {
            remaining
        });
        let mut builder = http::Request::builder()
            .method(request.method.as_str())
            .uri(&request.url)
            .header("authorization", format!("Bearer {}", token.secret()));
        for (name, value) in &request.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let invalid = |e: http::Error| Attempt::Failed(transport(format!("invalid request: {e}")));
        let result = match &request.body {
            Some(body) => builder
                .body(body.as_slice())
                .map_err(invalid)
                .and_then(|r| {
                    let r = self
                        .agent
                        .configure_request(r)
                        .timeout_global(limit)
                        .build();
                    self.agent.run(r).map_err(|e| failed("", e))
                }),
            None => builder.body(()).map_err(invalid).and_then(|r| {
                let r = self
                    .agent
                    .configure_request(r)
                    .timeout_global(limit)
                    .build();
                self.agent.run(r).map_err(|e| failed("", e))
            }),
        };
        let mut response = result?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let body = if request.method == Method::Head {
            Vec::new()
        } else {
            response
                .body_mut()
                .with_config()
                .limit(bytes.unwrap_or(self.max_response_bytes))
                .read_to_vec()
                .map_err(|e| {
                    if bytes.is_some() {
                        Attempt::Failed(Error::IncompleteBody)
                    } else {
                        failed("cannot read the response body: ", e)
                    }
                })?
        };
        Ok(Response {
            status,
            headers,
            body,
            retries: Vec::new(),
            attempt_ms: 0,
            quota_wait_ms: 0,
        })
    }
}

/// Why an attempt was refused, for [`RetryWait::reason`].
fn refusal(request: &Request, outcome: &Result<Response, Error>) -> String {
    let text = match outcome {
        Ok(response) => {
            let error = decode_error(request, response);
            error
                .message
                .or(error.error_code)
                .unwrap_or_else(|| format!("HTTP {}", response.status))
        }
        Err(error) => error.to_string(),
    };
    text.chars().take(300).collect()
}

/// How one attempt failed.
enum Attempt {
    /// The request's time limit passed during the attempt.
    OutOfTime,
    /// Any other failure.
    Failed(Error),
}

impl From<Error> for Attempt {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

/// Builds an [`ApiError`] from an error response of either service.
pub(crate) fn decode_error(request: &Request, response: &Response) -> ApiError {
    #[derive(serde::Deserialize)]
    struct StorageEnvelope {
        error: StorageError,
    }
    #[derive(serde::Deserialize)]
    struct StorageError {
        code: Option<String>,
        message: Option<String>,
    }

    let mut error = ApiError {
        method: request.method.to_string(),
        url: request.display_url().to_owned(),
        status: response.status,
        error_code: None,
        message: None,
        request_id: response.request_id().map(str::to_owned),
        details: Vec::new(),
        retry_after: response.retry_after().map(|d| d.as_secs()),
    };
    if let Ok(fabric) = serde_json::from_slice::<ServiceError>(&response.body)
        && (fabric.error_code.is_some() || fabric.message.is_some())
    {
        error.error_code = fabric.error_code;
        error.message = fabric.message;
        if error.request_id.is_none() {
            error.request_id = fabric.request_id;
        }
        error.details = fabric
            .more_details
            .into_iter()
            .map(|d| {
                format!(
                    "{}: {}",
                    d.error_code.unwrap_or_default(),
                    d.message.unwrap_or_default()
                )
            })
            .collect();
    } else if let Ok(storage) = serde_json::from_slice::<StorageEnvelope>(&response.body) {
        error.error_code = storage.error.code;
        error.message = storage.error.message;
    } else if !response.body.is_empty() {
        let text = String::from_utf8_lossy(&response.body);
        error.message = Some(text.chars().take(500).collect());
    }
    if error.error_code.is_none() {
        error.error_code = response.header("x-ms-error-code").map(str::to_owned);
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    fn client(clock: &Arc<FakeClock>) -> HttpClient {
        HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone())
    }

    #[test]
    fn retries_throttled_requests_honouring_retry_after() {
        let server = FakeServer::start(vec![
            Reply::status(429)
                .header("Retry-After", "7")
                .json(r#"{"errorCode":"RequestBlocked","message":"slow down","isRetriable":true}"#),
            Reply::status(200).json(r#"{"ok":true}"#),
        ]);
        let clock = Arc::new(FakeClock::new());
        let request = Request::new(Method::Post, server.url("/v1/create"), Audience::Fabric);
        let response = client(&clock).send(&request).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(clock.sleeps(), vec![Duration::from_secs(7)]);
        // The wait is recorded with its reason, so that a caller timing the request can tell it
        // from the service's work.
        assert_eq!(response.retries.len(), 1);
        assert_eq!(response.retries[0].status, Some(429));
        assert_eq!(response.retries[0].reason, "slow down");
        assert_eq!(response.retries[0].wait_ms, 7000);
        assert_eq!(response.retries[0].retry_after_s, Some(7));
        assert!(response.retries[0].throttled());
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].header("authorization"),
            Some("Bearer test-token")
        );
    }

    #[test]
    fn a_throttled_request_pauses_its_quota_and_quota_waits_are_not_its_time() {
        let server = FakeServer::start(vec![
            Reply::status(429)
                .header("Retry-After", "7")
                .json(r#"{"message":"You have exceeded the amount of requests allowed"}"#),
            Reply::status(200).json(r#"{"ok":true}"#),
            Reply::status(200).json(r#"{"ok":true}"#),
        ]);
        let clock = Arc::new(FakeClock::new());
        let quota = Arc::new(RequestQuota::new(0));
        let request = Request::new(Method::Get, server.url("/q"), Audience::PowerBi)
            .quota(quota.clone())
            .time_limit(Duration::from_secs(10));
        let http = client(&clock);
        let started = clock.now();
        let first = http.send(&request).unwrap();
        // The refused request waited out its own Retry-After as a retry, not for the quota, and
        // paused the quota for every request that shares it: the allowance is the user's.
        assert_eq!(first.quota_wait_ms, 0);
        assert_eq!(first.retries[0].wait_ms, 7000);
        assert_eq!(quota.paused_until(), Some(started + Duration::from_secs(7)));
        // A request that waits for the quota longer than its own time limit still runs: the
        // wait is reported apart and not counted against the limit.
        quota.pause_for(clock.as_ref(), Duration::from_secs(9));
        let second = http
            .send(&request.clone().time_limit(Duration::from_secs(8)))
            .unwrap();
        assert_eq!(second.status, 200);
        assert_eq!(second.quota_wait_ms, 9000);
        assert!(second.retries.is_empty());
        assert_eq!(quota.waited(), (Duration::from_secs(9), 1));
    }

    #[test]
    fn server_errors_are_retried_with_backoff_only_when_idempotent() {
        let server = FakeServer::start(vec![
            Reply::status(503),
            Reply::status(500),
            Reply::status(200).json("{}"),
        ]);
        let clock = Arc::new(FakeClock::new());
        let request = Request::new(Method::Get, server.url("/v1/items"), Audience::Fabric);
        client(&clock).send(&request).unwrap();
        assert_eq!(
            clock.sleeps(),
            vec![Duration::from_secs(1), Duration::from_secs(2)]
        );

        let server =
            FakeServer::start(vec![Reply::status(502).json(
                r#"{"errorCode":"InternalError","message":"boom","requestId":"r-1"}"#,
            )]);
        let clock = Arc::new(FakeClock::new());
        let request = Request::new(Method::Post, server.url("/v1/items"), Audience::Fabric);
        let error = client(&clock).send(&request).unwrap_err();
        assert!(error.outcome_unknown());
        assert_eq!(error.status(), Some(502));
        assert!(clock.sleeps().is_empty());
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn retries_are_capped() {
        let server = FakeServer::start(vec![
            Reply::status(429).header("Retry-After", "1000"),
            Reply::status(429),
            Reply::status(429),
        ]);
        let clock = Arc::new(FakeClock::new());
        let policy = RetryPolicy {
            max_retries: 2,
            ..RetryPolicy::default()
        };
        let request = Request::new(Method::Get, server.url("/x"), Audience::Fabric);
        let error = client(&clock)
            .with_retry(policy)
            .send(&request)
            .unwrap_err();
        assert_eq!(error.status(), Some(429));
        assert_eq!(
            clock.sleeps(),
            vec![Duration::from_secs(120), Duration::from_secs(2)]
        );
    }

    #[test]
    fn decodes_fabric_errors() {
        let server = FakeServer::start(vec![
            Reply::status(400)
                .header("RequestId", "req-42")
                .json(
                    r#"{"errorCode":"InvalidInput","message":"bad name","moreDetails":[{"errorCode":"X","message":"y"}]}"#,
                ),
        ]);
        let clock = Arc::new(FakeClock::new());
        let request = Request::new(
            Method::Get,
            server.url("/v1/workspaces/w/items?continuationToken=abc"),
            Audience::Fabric,
        );
        let Error::Api(error) = client(&clock).send(&request).unwrap_err() else {
            panic!("expected an API error");
        };
        assert_eq!(error.status, 400);
        assert_eq!(error.error_code.as_deref(), Some("InvalidInput"));
        assert_eq!(error.message.as_deref(), Some("bad name"));
        assert_eq!(error.request_id.as_deref(), Some("req-42"));
        assert_eq!(error.details, vec!["X: y".to_owned()]);
        assert!(
            error.url.ends_with("/v1/workspaces/w/items"),
            "{}",
            error.url
        );
        let text = error.to_string();
        assert!(text.contains("HTTP 400 InvalidInput: bad name"), "{text}");
        assert!(!text.contains("continuationToken"), "{text}");
    }

    #[test]
    fn decodes_storage_errors() {
        let server = FakeServer::start(vec![
            Reply::status(404)
                .header("x-ms-request-id", "s-1")
                .header("x-ms-error-code", "PathNotFound")
                .json(r#"{"error":{"code":"PathNotFound","message":"The specified path does not exist."}}"#),
            Reply::status(409).header("x-ms-error-code", "PathAlreadyExists"),
        ]);
        let clock = Arc::new(FakeClock::new());
        let http = client(&clock);
        let Error::Api(error) = http
            .send(&Request::new(
                Method::Get,
                server.url("/f"),
                Audience::Storage,
            ))
            .unwrap_err()
        else {
            panic!("expected an API error");
        };
        assert_eq!(error.error_code.as_deref(), Some("PathNotFound"));
        assert_eq!(error.request_id.as_deref(), Some("s-1"));
        let Error::Api(error) = http
            .send(&Request::new(
                Method::Put,
                server.url("/f"),
                Audience::Storage,
            ))
            .unwrap_err()
        else {
            panic!("expected an API error");
        };
        assert_eq!(error.error_code.as_deref(), Some("PathAlreadyExists"));
    }

    #[test]
    fn transport_failures_are_typed() {
        let clock = Arc::new(FakeClock::new());
        let policy = RetryPolicy {
            max_retries: 1,
            ..RetryPolicy::default()
        };
        // Port 9 on localhost (discard) is closed on test machines.
        let request = Request::new(Method::Get, "http://127.0.0.1:9/x", Audience::Fabric);
        let error = client(&clock)
            .with_retry(policy)
            .send(&request)
            .unwrap_err();
        assert!(matches!(error, Error::Transport { .. }), "{error}");
        assert_eq!(clock.sleeps().len(), 1);
    }

    #[test]
    fn a_request_that_never_answers_ends_at_its_time_limit_and_is_not_repeated() {
        let server = FakeServer::start(vec![Reply::never(), Reply::status(200).json("{}")]);
        let clock = Arc::new(FakeClock::new());
        // Idempotent, so a transport failure would be retried; running out of time is not.
        let request = Request::new(Method::Get, server.url("/slow"), Audience::PowerBi)
            .time_limit(Duration::from_millis(500));
        let started = Instant::now();
        let error = client(&clock).send(&request).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        let Error::TimedOut {
            limit, attempts, ..
        } = &error
        else {
            panic!("expected TimedOut, got {error}");
        };
        assert_eq!((*limit, *attempts), (Duration::from_millis(500), 1));
        assert!(error.to_string().contains("no answer within"), "{error}");
        assert_eq!(server.requests_at_least(1).len(), 1);
        assert!(clock.sleeps().is_empty());
        // The connection is closed, not left open on the service.
        let waited = Instant::now();
        while server.abandoned() == 0 && waited.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(server.abandoned(), 1);
    }

    #[test]
    fn the_default_time_limit_bounds_a_request_without_one() {
        let server = FakeServer::start(vec![Reply::never()]);
        let clock = Arc::new(FakeClock::new());
        let policy = RetryPolicy {
            default_time_limit: Duration::from_millis(300),
            ..RetryPolicy::default()
        };
        let request = Request::new(Method::Get, server.url("/slow"), Audience::Fabric);
        let error = client(&clock)
            .with_retry(policy)
            .send(&request)
            .unwrap_err();
        assert!(matches!(error, Error::TimedOut { .. }), "{error}");
        assert!(error.outcome_unknown());
    }

    #[test]
    fn a_refusal_whose_pause_would_pass_the_time_limit_is_reported_as_the_refusal() {
        let server = FakeServer::start(vec![
            Reply::status(429)
                .header("Retry-After", "50")
                .json(r#"{"message":"You have exceeded the amount of requests allowed"}"#),
            Reply::status(200).json("{}"),
        ]);
        let clock = Arc::new(FakeClock::new());
        let quota = Arc::new(RequestQuota::new(0));
        let request = Request::new(Method::Get, server.url("/x"), Audience::PowerBi)
            .quota(quota.clone())
            .time_limit(Duration::from_secs(30));
        let started = clock.now();
        let error = client(&clock).send(&request).unwrap_err();
        // A 429, not "no answer within": the service answered, and refused.
        assert!(!matches!(error, Error::TimedOut { .. }), "{error}");
        assert_eq!(error.status(), Some(429));
        assert!(error.to_string().contains("exceeded"), "{error}");
        assert!(clock.sleeps().is_empty());
        assert_eq!(server.requests().len(), 1);
        // The allowance is the user's: the quota is paused even though this request gives up.
        assert_eq!(
            quota.paused_until(),
            Some(started + Duration::from_secs(50))
        );
    }
}
