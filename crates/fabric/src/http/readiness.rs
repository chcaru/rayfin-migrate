use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::{
    Clock, Idempotency, Method, Request, Response, RetryPolicy, RetryWait, SystemClock, USER_AGENT,
    http, millis,
};
use crate::auth::readiness::{Grant, Lookup, ReadTokens};
use crate::quota::Lease;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A checked read's disposition. The pending-marker cause includes a local path,
/// but no cause includes a service body, service address or credential.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReadFailure {
    /// Only the first send was prevented by the shared quota.
    #[error("quota prevented the first send")]
    NotRun,
    /// Another bounded attempt has left a pending marker for this identity and endpoint.
    #[error("quota pause pending at {path}")]
    PendingQuota {
        /// Local marker path containing tenant and user IDs; never include it in shared evidence,
        /// reports or issues.
        path: std::path::PathBuf,
        /// True if this read had already made a send before its retry was refused.
        already_sent: bool,
    },
    /// The comparison or query budget was exhausted.
    #[error("time limit")]
    Deadline,
    /// No contained Azure CLI can be used.
    #[error("Azure CLI not available")]
    NoCli,
    /// This session is already looking up a token.
    #[error("token lookup already running")]
    TokenBusy,
    /// A contained lookup did not yield a usable token.
    #[error("Azure CLI sign-in unavailable")]
    Token,
    /// No HTTP status arrived, or the follow-up limit stopped the send.
    #[error("service evidence unavailable")]
    Transport,
    /// A reply did not supply complete usable evidence.
    #[error("no complete readable result")]
    Incomplete,
    /// The HTTP status survived even if no complete body arrived.
    #[error("HTTP {status}")]
    Status {
        /// Received HTTP status.
        status: u16,
        /// Unambiguous wait in the response, if supplied.
        retry_after: Option<Duration>,
    },
    /// The callback or read-only request check refused the serialized request.
    #[error("request not admitted")]
    Binding,
}

use ReadFailure::{Binding, Deadline, Incomplete, NotRun, Status, Transport};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Metadata,
    Definition,
    Follow,
    Query,
}

/// Redaction-safe activity recorded independently of the verdict.
pub struct ReadCounts {
    /// Actual requests other than definition follow-ups, including the DAX subset.
    pub base: u64,
    /// Actual DAX sends.
    pub dax: u64,
    /// Actual operation-state and result sends.
    pub follows: u64,
    /// Actual definition POST attempts.
    pub definitions: u64,
    /// Definition attempts that received a response.
    pub replies: u64,
    /// Definition submissions accepted with HTTP 202.
    pub accepted: u64,
    /// Accepted operations that reported a verified, timely terminal state.
    pub finished: u64,
    /// Actual sends beyond the first attempt of their read.
    pub retries: u64,
    /// Actual metadata retry sends.
    pub metadata_retries: u64,
    /// Actual query retry sends.
    pub query_retries: u64,
    /// Total time reserving query quota, in milliseconds.
    pub quota_ms: u64,
    /// Slowest bounded query, including auth, quota and decoding, in milliseconds.
    pub slowest_ms: u64,
    /// Time since the start of the comparison budget, in milliseconds.
    pub elapsed_ms: u64,
}

impl ReadCounts {
    /// Whether every attempted definition got a reply and no known operation is outstanding.
    #[must_use]
    pub fn definitions_settled(&self) -> bool {
        self.definitions == self.replies && self.accepted == self.finished
    }
}

/// One Power BI comparison budget and token cache, shared by both read clients.
/// This transport is opt-in; it does not change `HttpClient` or its token provider.
pub struct ReadSession {
    clock: Arc<dyn Clock>,
    started: Instant,
    deadline: Instant,
    tokens: ReadTokens,
    agent: ureq::Agent,
    sends: AtomicU64,
    bytes: AtomicU64,
    dax: AtomicU64,
    follows: AtomicU64,
    definitions: AtomicU64,
    replies: AtomicU64,
    accepted: AtomicU64,
    finished: AtomicU64,
    metadata_retry_slots: AtomicU64,
    query_retry_slots: AtomicU64,
    metadata_retries: AtomicU64,
    query_retries: AtomicU64,
    quota_ms: AtomicU64,
    slowest_ms: AtomicU64,
}

impl ReadSession {
    /// Constructs a session with an invented bearer and a controlled clock for loopback tests.
    #[cfg(feature = "test-read-session")]
    pub fn stand_in(
        clock: Arc<dyn Clock>,
        lookup: impl Fn(crate::Audience) -> crate::AccessToken + Send + Sync + 'static,
    ) -> Self {
        Self::new(
            clock,
            ReadTokens::stand_in(move |audience, clock, _| {
                Ok(Grant {
                    token: lookup(audience),
                    expires: clock.wall() + Duration::from_secs(3_600),
                })
            }),
        )
    }

    /// Starts the provisional 240-second comparison budget before any token lookup.
    #[must_use]
    pub fn start() -> Self {
        Self::new(Arc::new(SystemClock), ReadTokens::default())
    }

    fn new(clock: Arc<dyn Clock>, tokens: ReadTokens) -> Self {
        let started = clock.now();
        let deadline = started + Duration::from_secs(240);
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .max_redirects(0)
            // Reconnect each time: no retry for stale connections that fail without a status; cost unmeasured.
            .max_idle_connections(0)
            .timeout_connect(Some(Duration::from_secs(30)))
            .build()
            .into();
        Self {
            clock,
            started,
            deadline,
            tokens,
            agent,
            sends: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            dax: AtomicU64::default(),
            follows: AtomicU64::default(),
            definitions: AtomicU64::default(),
            replies: AtomicU64::default(),
            accepted: AtomicU64::default(),
            finished: AtomicU64::default(),
            metadata_retry_slots: AtomicU64::default(),
            query_retry_slots: AtomicU64::default(),
            metadata_retries: AtomicU64::default(),
            query_retries: AtomicU64::default(),
            quota_ms: AtomicU64::default(),
            slowest_ms: AtomicU64::default(),
        }
    }

    /// The single comparison deadline, including auth, metadata and local settlement.
    #[must_use]
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Use the same monotonic clock when accepting a projected result or settling a verdict.
    #[must_use]
    pub fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    /// Attempts made and body bytes received, including unsuccessful attempts.
    #[must_use]
    pub fn traffic(&self) -> (u64, u64) {
        (self.sends.load(Relaxed), self.bytes.load(Relaxed))
    }

    /// Activity for a single comparison; take the snapshot after its reads settle.
    #[must_use]
    pub fn counts(&self) -> ReadCounts {
        let dax = self.dax.load(Relaxed);
        let follows = self.follows.load(Relaxed);
        let metadata_retries = self.metadata_retries.load(Relaxed);
        let query_retries = self.query_retries.load(Relaxed);
        ReadCounts {
            base: self.sends.load(Relaxed).saturating_sub(follows),
            dax,
            follows,
            definitions: self.definitions.load(Relaxed),
            replies: self.replies.load(Relaxed),
            accepted: self.accepted.load(Relaxed),
            finished: self.finished.load(Relaxed),
            retries: metadata_retries + query_retries,
            metadata_retries,
            query_retries,
            quota_ms: self.quota_ms.load(Relaxed),
            slowest_ms: self.slowest_ms.load(Relaxed),
            elapsed_ms: millis(self.clock.now().saturating_duration_since(self.started)),
        }
    }

    pub(crate) fn finished_definition(&self) {
        self.finished.fetch_add(1, Relaxed);
    }

    pub(crate) fn record_query(&self, started: Instant) {
        self.slowest_ms.fetch_max(
            millis(self.clock.now().saturating_duration_since(started)),
            Relaxed,
        );
    }

    /// Sends an opted-in metadata read. A Core definition POST never replays.
    /// A close can look like completion without length or chunking; Arrow end markers
    /// and JSON decoding can detect truncation that HTTP cannot.
    ///
    /// # Errors
    /// A request is inadmissible or failed to yield a complete successful HTTP reply.
    pub fn read(&self, request: &Request) -> Result<Response, ReadFailure> {
        let definition = request.method == Method::Post
            && request.audience == crate::Audience::Fabric
            && request.body.as_deref().is_none_or(<[u8]>::is_empty)
            && matches!(
                request.url.rsplit('/').next(),
                Some("getDefinition?format=PBIR" | "getDefinition?format=TMDL")
            );
        if !definition && !matches!(request.method, Method::Get | Method::Head) {
            return Err(Binding);
        }
        let (deadline, bytes) =
            request
                .bound
                .map_or((self.deadline, crate::arrow::BODY), |(end, cap)| {
                    (
                        end,
                        crate::arrow::BODY.min(usize::try_from(cap).unwrap_or(usize::MAX)),
                    )
                });
        let deadline = request
            .time_limit
            .and_then(|limit| self.clock().now().checked_add(limit))
            .map_or(deadline, |end| end.min(deadline));
        let kind = if definition {
            Kind::Definition
        } else {
            Kind::Metadata
        };
        self.send_read(
            request,
            deadline,
            bytes,
            request.method == Method::Get,
            kind,
        )
    }

    pub(crate) fn follow(&self, request: &Request) -> Result<Response, ReadFailure> {
        self.send_read(
            request,
            self.deadline,
            crate::arrow::BODY,
            false,
            Kind::Follow,
        )
    }

    pub(crate) fn can_follow(&self) -> bool {
        self.follows.load(Relaxed) < FOLLOWUP_LIMIT
    }

    pub(crate) fn send(
        &self,
        request: &Request,
        deadline: Instant,
        left: usize,
        retry: bool,
    ) -> Result<Response, ReadFailure> {
        self.send_read(request, deadline, left, retry, Kind::Query)
    }

    fn send_read(
        &self,
        request: &Request,
        deadline: Instant,
        mut left: usize,
        retry: bool,
        kind: Kind,
    ) -> Result<Response, ReadFailure> {
        let deadline = deadline.min(self.deadline);
        let clock = self.clock();
        let grant =
            self.tokens
                .get(request.audience, clock, deadline)
                .map_err(|why| match why {
                    Lookup::Busy => ReadFailure::TokenBusy,
                    Lookup::Deadline => Deadline,
                    Lookup::Unavailable => ReadFailure::NoCli,
                    Lookup::Failed => ReadFailure::Token,
                })?;
        let policy = RetryPolicy::default();
        let mut retries = Vec::new();
        let mut quota_wait_ms = 0u64;
        for attempt in 0..=policy.max_retries {
            if clock.now() >= deadline {
                return Err(Deadline);
            }
            if clock.wall() >= grant.expires {
                return Err(ReadFailure::Token);
            }
            let lease = match &request.quota {
                Some(quota) => {
                    let before = clock.now();
                    let lease = quota.reserve_read(grant.token.secret(), clock, deadline);
                    let waited = millis(clock.now().saturating_duration_since(before));
                    self.quota_ms.fetch_add(waited, Relaxed);
                    let lease = lease.map_err(|why| match why {
                        NotRun if attempt != 0 => Incomplete,
                        ReadFailure::PendingQuota { path, .. } => ReadFailure::PendingQuota {
                            path,
                            already_sent: attempt != 0,
                        },
                        other => other,
                    })?;
                    quota_wait_ms = quota_wait_ms.saturating_add(waited);
                    Some(lease)
                }
                None => None,
            };
            let started = clock.now();
            let (answer, complete) =
                self.attempt(request, &grant, deadline, &mut left, lease, (kind, attempt));
            let (status, retry_after) = match answer {
                Ok(mut response) => {
                    response.retries = retries;
                    response.quota_wait_ms = quota_wait_ms;
                    return Ok(response);
                }
                Err(Status {
                    status,
                    retry_after,
                }) if if kind == Kind::Metadata {
                    matches!(status, 429 | 502..=504)
                } else {
                    status == 429
                        || ((500..600).contains(&status)
                            && request.idempotency == Idempotency::Idempotent)
                } =>
                {
                    (status, retry_after)
                }
                _ => return answer,
            };
            let wait = retry_after.map_or_else(
                || policy.backoff(attempt),
                |d| {
                    if kind == Kind::Metadata {
                        d
                    } else {
                        d.min(policy.max_retry_after)
                    }
                },
            );
            if !retry
                || !complete
                || left == 0
                || attempt == policy.max_retries
                || wait >= deadline.saturating_duration_since(clock.now())
            {
                return answer;
            }
            let slots = if kind == Kind::Metadata {
                &self.metadata_retry_slots
            } else {
                &self.query_retry_slots
            };
            if !take_slot(slots, 2) {
                return answer;
            }
            retries.push(RetryWait {
                status: Some(status),
                reason: format!("HTTP {status}"),
                attempt_ms: millis(clock.now().saturating_duration_since(started)),
                wait_ms: millis(wait),
                retry_after_s: retry_after.map(|duration| duration.as_secs()),
            });
            clock.sleep(wait);
        }
        Err(Incomplete)
    }

    fn attempt(
        &self,
        request: &Request,
        grant: &Grant,
        deadline: Instant,
        left: &mut usize,
        mut lease: Option<Lease<'_>>,
        (kind, attempt): (Kind, u32),
    ) -> (Result<Response, ReadFailure>, bool) {
        let clock = self.clock();
        let mut pause = None;
        let result = (|| {
            let mut builder = http::Request::builder()
                .method(request.method.as_str())
                .uri(&request.url)
                .header("authorization", format!("Bearer {}", grant.token.secret()));
            for (name, value) in &request.headers {
                if name.eq_ignore_ascii_case("authorization") {
                    return (Err(Binding), false);
                }
                builder = builder.header(name.as_str(), value.as_str());
            }
            let Ok(wire) = builder.body(request.body.as_deref().unwrap_or_default()) else {
                return (Err(Binding), false);
            };
            let started = clock.now();
            let remaining = deadline.saturating_duration_since(started);
            if remaining.is_zero() {
                return (Err(Deadline), false);
            }
            if clock.wall() >= grant.expires {
                return (Err(ReadFailure::Token), false);
            }
            let wire = self
                .agent
                .configure_request(wire)
                .timeout_global(Some(remaining))
                .build();
            match kind {
                Kind::Follow if !take_slot(&self.follows, FOLLOWUP_LIMIT) => {
                    return (Err(Transport), false);
                }
                Kind::Definition => {
                    self.definitions.fetch_add(1, Relaxed);
                }
                Kind::Query => {
                    self.dax.fetch_add(1, Relaxed);
                }
                _ => {}
            }
            if attempt != 0 {
                if kind == Kind::Metadata {
                    &self.metadata_retries
                } else {
                    &self.query_retries
                }
                .fetch_add(1, Relaxed);
            }
            self.sends.fetch_add(1, Relaxed);
            let mut reply = match self.agent.run(wire) {
                Ok(reply) => reply,
                Err(error) => return (Err(send_failure(&error, clock.now() >= deadline)), false),
            };
            let status = reply.status().as_u16();
            if kind == Kind::Definition {
                self.replies.fetch_add(1, Relaxed);
                if status == 202 {
                    self.accepted.fetch_add(1, Relaxed);
                }
            }
            let mut waits = reply.headers().get_all("retry-after").iter();
            let header = waits.next();
            let retry_after = header
                .and_then(|v| v.to_str().ok())
                .and_then(|v| {
                    let v = v.trim();
                    if kind == Kind::Metadata {
                        metadata_wait(v, clock.wall())
                    } else {
                        v.parse::<u64>().ok().map(Duration::from_secs)
                    }
                })
                .filter(|_| waits.next().is_none());
            let invalid_metadata_wait =
                kind == Kind::Metadata && header.is_some() && retry_after.is_none();
            if status == 429 {
                let delay = retry_after
                    .unwrap_or_else(|| RetryPolicy::default().backoff(attempt))
                    .min(RetryPolicy::default().max_retry_after);
                let until = clock.wall() + delay;
                if lease
                    .as_ref()
                    .is_some_and(|lease| lease.record_pause(clock, deadline, until))
                {
                    if let Some(lease) = lease.take() {
                        lease.finish(clock, deadline, None);
                    }
                } else {
                    pause = Some(until);
                }
            }
            let usable = (200..300).contains(&status) && status != 206;
            let headers = if usable {
                reply
                    .headers()
                    .iter()
                    .filter(|(k, _)| {
                        matches!(
                            k.as_str(),
                            "retry-after" | "location" | "x-ms-operation-id" | "date"
                        )
                    })
                    .map(|(k, v)| {
                        (
                            k.as_str().to_owned(),
                            String::from_utf8_lossy(v.as_bytes()).into_owned(),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let mut reader = reply.body_mut().with_config().limit(*left as u64).reader();
            let mut body = Vec::new();
            let mut buffer = [0; 8192];
            let (complete, body_deadline) = loop {
                if clock.now() >= deadline {
                    break (false, false);
                }
                match reader.read(&mut buffer) {
                    Ok(0) => break (clock.now() < deadline, false),
                    Ok(n) => {
                        *left -= n;
                        self.bytes.fetch_add(n as u64, Relaxed);
                        if usable {
                            body.extend_from_slice(&buffer[..n]);
                        }
                    }
                    Err(error) => {
                        break (
                            false,
                            matches!(
                                ureq::Error::from(error),
                                ureq::Error::Timeout(ureq::Timeout::Global)
                            ),
                        );
                    }
                }
            };
            let outcome = if !usable {
                Err(Status {
                    status,
                    retry_after,
                })
            } else if body_deadline || clock.now() >= deadline {
                Err(Deadline)
            } else if !complete {
                Err(Incomplete)
            } else {
                Ok(Response {
                    status,
                    headers,
                    body,
                    retries: Vec::new(),
                    attempt_ms: millis(clock.now().duration_since(started)),
                    quota_wait_ms: 0,
                })
            };
            (outcome, complete && !invalid_metadata_wait)
        })();
        if let Some(lease) = lease {
            lease.finish(clock, deadline, pause);
        }
        result
    }
}

const FOLLOWUP_LIMIT: u64 = 16;

fn take_slot(counter: &AtomicU64, limit: u64) -> bool {
    counter
        .fetch_update(Relaxed, Relaxed, |count| {
            (count < limit).then_some(count + 1)
        })
        .is_ok()
}

fn metadata_wait(value: &str, wall: std::time::SystemTime) -> Option<Duration> {
    if value.bytes().all(|c| c.is_ascii_digit()) {
        return value.parse().ok().map(Duration::from_secs);
    }
    let seconds = jiff::fmt::rfc2822::parse(value)
        .ok()?
        .timestamp()
        .as_second();
    let date = std::time::UNIX_EPOCH + Duration::from_secs(seconds.max(0).cast_unsigned());
    Some(date.duration_since(wall).unwrap_or_default())
}

fn send_failure(error: &ureq::Error, expired: bool) -> ReadFailure {
    if expired || matches!(error, ureq::Error::Timeout(ureq::Timeout::Global)) {
        Deadline
    } else {
        Transport
    }
}

#[cfg(test)]
mod tests;
