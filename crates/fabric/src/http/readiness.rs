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
    /// No HTTP status arrived.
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
        /// Unambiguous numeric wait in the response, if supplied.
        retry_after: Option<Duration>,
    },
    /// The callback or read-only request check refused the serialized request.
    #[error("request not admitted")]
    Binding,
}

use ReadFailure::{Binding, Deadline, Incomplete, NotRun, Status, Transport};

/// One Power BI comparison budget and token cache, shared by both read clients.
/// This transport is opt-in; it does not change `HttpClient` or its token provider.
pub struct ReadSession {
    clock: Arc<dyn Clock>,
    deadline: Instant,
    tokens: ReadTokens,
    agent: ureq::Agent,
    sends: AtomicU64,
    bytes: AtomicU64,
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
        let deadline = clock.now() + Duration::from_secs(240);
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
            deadline,
            tokens,
            agent,
            sends: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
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
        self.send(request, deadline, bytes, !definition)
    }

    pub(crate) fn send(
        &self,
        request: &Request,
        deadline: Instant,
        mut left: usize,
        retry: bool,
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
                    let lease = quota
                        .reserve_read(grant.token.secret(), clock, deadline)
                        .map_err(|why| match why {
                            NotRun if attempt != 0 => Incomplete,
                            ReadFailure::PendingQuota { path, .. } => ReadFailure::PendingQuota {
                                path,
                                already_sent: attempt != 0,
                            },
                            other => other,
                        })?;
                    quota_wait_ms = quota_wait_ms
                        .saturating_add(millis(clock.now().saturating_duration_since(before)));
                    Some(lease)
                }
                None => None,
            };
            let started = clock.now();
            let (answer, complete) = self.attempt(
                request,
                &grant,
                deadline,
                &mut left,
                lease,
                policy.backoff(attempt),
            );
            let (status, retry_after) = match answer {
                Ok(mut response) => {
                    response.retries = retries;
                    response.quota_wait_ms = quota_wait_ms;
                    return Ok(response);
                }
                Err(Status {
                    status,
                    retry_after,
                }) if status == 429
                    || ((500..600).contains(&status)
                        && request.idempotency == Idempotency::Idempotent) =>
                {
                    (status, retry_after)
                }
                _ => return answer,
            };
            let wait = retry_after.map_or_else(
                || policy.backoff(attempt),
                |d| d.min(policy.max_retry_after),
            );
            if !retry
                || !complete
                || left == 0
                || attempt == policy.max_retries
                || wait >= deadline.saturating_duration_since(clock.now())
            {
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
        backoff: Duration,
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
            self.sends.fetch_add(1, Relaxed);
            let mut reply = match self.agent.run(wire) {
                Ok(reply) => reply,
                Err(error) => return (Err(send_failure(&error, clock.now() >= deadline)), false),
            };
            let status = reply.status().as_u16();
            let mut waits = reply.headers().get_all("retry-after").iter();
            let retry_after = waits
                .next()
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs)
                .filter(|_| waits.next().is_none());
            if status == 429 {
                let delay = retry_after
                    .unwrap_or(backoff)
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
            (outcome, complete)
        })();
        if let Some(lease) = lease {
            lease.finish(clock, deadline, pause);
        }
        result
    }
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
