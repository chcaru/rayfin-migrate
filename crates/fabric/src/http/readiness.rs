use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::{
    Clock, Idempotency, Method, Request, Response, RetryPolicy, SystemClock, USER_AGENT, http,
};
use crate::auth::readiness::{Grant, Lookup, ReadTokens};
use crate::quota::Lease;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A checked read's disposition. No service body, address or credential is included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReadFailure {
    /// Only the first send was prevented by the shared quota.
    #[error("quota prevented the first send")]
    NotRun,
    /// The comparison or query budget was exhausted.
    #[error("time limit")]
    Deadline,
    /// No contained Azure CLI can be used.
    #[error("Azure CLI not available")]
    NoCli,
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
        self.send(request, self.deadline, crate::arrow::BODY, !definition)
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
                    Lookup::Deadline => Deadline,
                    Lookup::Unavailable => ReadFailure::NoCli,
                    Lookup::Failed => ReadFailure::Token,
                })?;
        let policy = RetryPolicy::default();
        for attempt in 0..=policy.max_retries {
            if clock.now() >= deadline {
                return Err(Deadline);
            }
            if clock.wall() >= grant.expires {
                return Err(ReadFailure::Token);
            }
            let lease = match &request.quota {
                Some(quota) => Some(
                    quota
                        .reserve_read(grant.token.secret(), clock, deadline)
                        .ok_or(if attempt == 0 { NotRun } else { Incomplete })?,
                ),
                None => None,
            };
            let (answer, complete) = self.attempt(
                request,
                &grant,
                deadline,
                &mut left,
                lease,
                policy.backoff(attempt),
            );
            let wait = match answer {
                Err(Status {
                    status,
                    retry_after,
                }) if status == 429
                    || ((500..600).contains(&status)
                        && request.idempotency == Idempotency::Idempotent) =>
                {
                    retry_after.map_or_else(
                        || policy.backoff(attempt),
                        |d| d.min(policy.max_retry_after),
                    )
                }
                _ => return answer,
            };
            if !retry
                || !complete
                || left == 0
                || attempt == policy.max_retries
                || wait >= deadline.saturating_duration_since(clock.now())
            {
                return answer;
            }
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
                Err(ureq::Error::Timeout(_)) => return (Err(Deadline), false),
                Err(_) if clock.now() >= deadline => return (Err(Deadline), false),
                Err(_) => return (Err(Transport), false),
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
                        lease.finish(None);
                    }
                } else {
                    pause = Some((clock, deadline, until));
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
            let complete = loop {
                if clock.now() >= deadline {
                    break false;
                }
                match reader.read(&mut buffer) {
                    Ok(0) => break clock.now() < deadline,
                    Ok(n) => {
                        *left -= n;
                        self.bytes.fetch_add(n as u64, Relaxed);
                        if usable {
                            body.extend_from_slice(&buffer[..n]);
                        }
                    }
                    Err(_) => break false,
                }
            };
            let outcome = if !usable {
                Err(Status {
                    status,
                    retry_after,
                })
            } else if clock.now() >= deadline {
                Err(Deadline)
            } else if !complete {
                Err(Incomplete)
            } else {
                Ok(Response {
                    status,
                    headers,
                    body,
                    retries: Vec::new(),
                    attempt_ms: super::millis(clock.now().duration_since(started)),
                    quota_wait_ms: 0,
                })
            };
            (outcome, complete)
        })();
        if let Some(lease) = lease {
            lease.finish(pause);
        }
        result
    }
}

#[cfg(test)]
mod tests;
