//! Refusals for lack of capacity, and a bounded wait through them.
//!
//! The workspace's capacity is shared. When its Spark cores are all in use, Fabric does not
//! queue a notebook job submitted through the public API: it refuses it, with
//! `TooManyRequestsForCapacity` ("HTTP Response code 430: This Spark job can't be run because
//! you have hit a Spark compute or API rate limit"), either when the job is submitted or as the
//! job's failure reason. A capacity in a throttled state rejects new jobs the same way, and a
//! paused capacity runs nothing at all. Nothing ran in any of these cases, so the job can be
//! submitted again; how long to wait is not knowable (another run's job may take a minute or
//! an hour), so the wait grows and is bounded by [`CapacityPolicy::max_wait`], after which the
//! call fails with [`Error::CapacityRefused`], which says what happened and what to do. A paused
//! capacity is not waited for.
//!
//! The codes recognized are the documented ones (`docs/spikes/data-path.md`, "Capacity
//! refusals"); a refusal in another shape is reported as the error it is.

use std::fmt;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::error::{Error, ServiceError};
use crate::http::Clock;

/// Why the capacity refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Refusal {
    /// Every Spark core of the capacity is in use (`TooManyRequestsForCapacity`, HTTP 430).
    SparkCores,
    /// Too many job submissions (`TooManyRequestsForJobs`).
    Jobs,
    /// The capacity is throttled for overuse (`CapacityLimitExceeded`).
    Throttled,
    /// The capacity is paused or not active (`CapacityNotActive`); not waited for.
    Inactive,
}

impl Refusal {
    /// The service's code for it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::SparkCores => "TooManyRequestsForCapacity",
            Self::Jobs => "TooManyRequestsForJobs",
            Self::Throttled => "CapacityLimitExceeded",
            Self::Inactive => "CapacityNotActive",
        }
    }

    /// What it means, in words.
    #[must_use]
    pub const fn meaning(self) -> &'static str {
        match self {
            Self::SparkCores => {
                "every Spark core of the workspace's capacity is in use by other jobs"
            }
            Self::Jobs => "the workspace has submitted too many jobs in a short time",
            Self::Throttled => "the workspace's capacity is throttled because it has been overused",
            Self::Inactive => "the workspace's capacity is paused or not active",
        }
    }

    /// Whether waiting can help.
    #[must_use]
    pub const fn transient(self) -> bool {
        !matches!(self, Self::Inactive)
    }

    /// What the person running the tool can do about it.
    #[must_use]
    pub const fn advice(self) -> &'static str {
        match self {
            Self::SparkCores | Self::Jobs => {
                "try again later, or cancel a Spark job you no longer need in the Monitoring hub"
            }
            Self::Throttled => {
                "try again later; a throttled capacity recovers as its overuse is paid back"
            }
            Self::Inactive => "ask the capacity's administrator to resume it",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.code(), self.meaning())
    }
}

/// The refusal for lack of capacity that `error` reports, if it is one: an HTTP 430, or one of
/// the codes of [`Refusal`] as the error code, in the message or in a detail.
#[must_use]
pub fn refusal(error: &Error) -> Option<Refusal> {
    let mut texts: Vec<&str> = Vec::new();
    let mut status_430 = false;
    fn service<'e>(e: &'e ServiceError, texts: &mut Vec<&'e str>) {
        texts.extend(e.error_code.as_deref());
        texts.extend(e.message.as_deref());
        for d in &e.more_details {
            texts.extend(d.error_code.as_deref());
            texts.extend(d.message.as_deref());
        }
    }
    match error {
        Error::Api(api) => {
            status_430 = api.status == 430;
            texts.extend(api.error_code.as_deref());
            texts.extend(api.message.as_deref());
            texts.extend(api.details.iter().map(String::as_str));
        }
        Error::JobFailed {
            failure: Some(failure),
            ..
        } => service(failure, &mut texts),
        Error::OperationFailed {
            error: Some(failure),
            ..
        } => service(failure, &mut texts),
        _ => return None,
    }
    let says = |needle: &str| texts.iter().any(|t| contains_ignore_case(t, needle));
    if says("CapacityNotActive") {
        Some(Refusal::Inactive)
    } else if status_430 || says("TooManyRequestsForCapacity") || says("HTTP Response code 430") {
        Some(Refusal::SparkCores)
    } else if says("TooManyRequestsForJobs") {
        Some(Refusal::Jobs)
    } else if says("CapacityLimitExceeded") {
        Some(Refusal::Throttled)
    } else {
        None
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

/// How long to wait through refusals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityPolicy {
    /// The longest time spent waiting, counting the refused attempts and the pauses between
    /// them, after which the call fails.
    pub max_wait: Duration,
}

impl Default for CapacityPolicy {
    fn default() -> Self {
        Self {
            max_wait: Duration::from_secs(20 * 60),
        }
    }
}

/// The pauses between attempts, in seconds; the last one repeats. A staging or derive job holds
/// its cores for one to five minutes.
const PAUSES: [u64; 4] = [30, 60, 90, 120];

impl CapacityPolicy {
    /// The pause after `refusals` refusals (at least one) with `waited` spent so far, or `None`
    /// when the next attempt would start past [`CapacityPolicy::max_wait`].
    #[must_use]
    pub fn next_pause(&self, refusals: usize, waited: Duration) -> Option<Duration> {
        let index = refusals.saturating_sub(1).min(PAUSES.len() - 1);
        let pause = Duration::from_secs(PAUSES[index]);
        (waited + pause <= self.max_wait).then_some(pause)
    }
}

/// What waiting for capacity cost, for reports.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct CapacityWait {
    /// The refused attempts.
    pub refusals: usize,
    /// Seconds from the first refused attempt to the start of the last attempt.
    pub seconds: f64,
    /// The last refusal's code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
}

impl CapacityWait {
    /// Whether nothing was refused.
    #[must_use]
    pub fn is_none(&self) -> bool {
        self.refusals == 0
    }

    /// One line for a scorecard.
    #[must_use]
    pub fn reason(&self, what: &str) -> String {
        format!(
            "the capacity refused {what} {} time{} ({}) before it ran",
            self.refusals,
            if self.refusals == 1 { "" } else { "s" },
            self.code.unwrap_or("-"),
        )
    }
}

/// Counts refusals of one call and decides, for each, whether to wait and try again.
pub struct Waiter<'a> {
    policy: CapacityPolicy,
    clock: &'a dyn Clock,
    what: String,
    started: Option<Instant>,
    wait: CapacityWait,
}

impl fmt::Debug for Waiter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Waiter")
            .field("policy", &self.policy)
            .field("what", &self.what)
            .field("wait", &self.wait)
            .finish_non_exhaustive()
    }
}

impl<'a> Waiter<'a> {
    /// A waiter for `what` (for example "the staging notebook job"), used in messages.
    #[must_use]
    pub fn new(policy: CapacityPolicy, clock: &'a dyn Clock, what: impl Into<String>) -> Self {
        Self {
            policy,
            clock,
            what: what.into(),
            started: None,
            wait: CapacityWait::default(),
        }
    }

    /// Takes the error of an attempt. When it is a transient refusal and the bound allows,
    /// tells `note` and sleeps the pause, and returns `Ok(())`: the caller tries again.
    ///
    /// # Errors
    ///
    /// `error` itself when it is not a refusal for lack of capacity; [`Error::CapacityRefused`]
    /// when it is one and waiting is over (the bound is reached, or waiting cannot help).
    pub fn absorb(&mut self, error: Error, note: &mut dyn FnMut(&str)) -> Result<(), Error> {
        let Some(refusal) = refusal(&error) else {
            return Err(error);
        };
        let now = self.clock.now();
        let started = *self.started.get_or_insert(now);
        let waited = now.duration_since(started);
        self.wait.refusals += 1;
        self.wait.code = Some(refusal.code());
        self.wait.seconds = round_ms(waited);
        let pause = if refusal.transient() {
            self.policy.next_pause(self.wait.refusals, waited)
        } else {
            None
        };
        let Some(pause) = pause else {
            return Err(Error::CapacityRefused {
                what: self.what.clone(),
                refusal,
                refusals: self.wait.refusals,
                waited,
                max_wait: refusal.transient().then_some(self.policy.max_wait),
                last: Box::new(error),
            });
        };
        note(&format!(
            "the capacity refused {} ({refusal}); trying again in {} s ({} s of at most {} s \
             spent waiting)",
            self.what,
            pause.as_secs(),
            waited.as_secs(),
            self.policy.max_wait.as_secs()
        ));
        self.clock.sleep(pause);
        self.wait.seconds = round_ms(self.clock.now().duration_since(started));
        Ok(())
    }

    /// What waiting cost so far.
    #[must_use]
    pub fn wait(&self) -> &CapacityWait {
        &self.wait
    }
}

fn round_ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use crate::error::{ApiError, ServiceErrorDetail};
    use crate::testing::FakeClock;

    use super::*;

    fn api(status: u16, code: Option<&str>, message: Option<&str>) -> Error {
        Error::Api(Box::new(ApiError {
            method: "POST".to_owned(),
            url: "u".to_owned(),
            status,
            error_code: code.map(str::to_owned),
            message: message.map(str::to_owned),
            request_id: None,
            details: Vec::new(),
            retry_after: None,
        }))
    }

    fn job_failed(code: Option<&str>, message: &str, detail: Option<&str>) -> Error {
        let failure = ServiceError {
            error_code: code.map(str::to_owned),
            message: Some(message.to_owned()),
            more_details: detail
                .map(|detail| ServiceErrorDetail {
                    message: Some(detail.to_owned()),
                    ..ServiceErrorDetail::default()
                })
                .into_iter()
                .collect(),
            ..ServiceError::default()
        };
        Error::JobFailed {
            job_instance_id: "j".to_owned(),
            status: "Failed".to_owned(),
            failure: Some(Box::new(failure)),
        }
    }

    #[test]
    fn recognizes_the_documented_refusals_wherever_they_are_reported() {
        assert_eq!(refusal(&api(430, None, None)), Some(Refusal::SparkCores));
        assert_eq!(
            refusal(&api(429, Some("TooManyRequestsForCapacity"), None)),
            Some(Refusal::SparkCores)
        );
        assert_eq!(
            refusal(&job_failed(
                Some("JobInstanceStatusFailed"),
                "[TooManyRequestsForCapacity] HTTP Response code 430: This Spark job can't be \
                 run because you have hit a Spark compute or API rate limit.",
                None
            )),
            Some(Refusal::SparkCores)
        );
        assert_eq!(
            refusal(&job_failed(
                None,
                "failed",
                Some("HTTP Response code 430: ...")
            )),
            Some(Refusal::SparkCores)
        );
        assert_eq!(
            refusal(&api(429, Some("TooManyRequestsForJobs"), None)),
            Some(Refusal::Jobs)
        );
        assert_eq!(
            refusal(&job_failed(
                Some("CapacityLimitExceeded"),
                "throttled",
                None
            )),
            Some(Refusal::Throttled)
        );
        assert_eq!(
            refusal(&api(400, Some("CapacityNotActive"), Some("paused"))),
            Some(Refusal::Inactive)
        );
    }

    #[test]
    fn other_failures_are_not_refusals() {
        assert_eq!(refusal(&api(429, Some("RequestBlocked"), None)), None);
        assert_eq!(refusal(&api(503, None, Some("unavailable"))), None);
        assert_eq!(
            refusal(&job_failed(
                Some("System_Cancelled_Session_Statements_Failed"),
                "System cancelled the Spark session due to statement execution failures",
                None
            )),
            None
        );
        let no_reason = Error::JobFailed {
            job_instance_id: "j".to_owned(),
            status: "Failed".to_owned(),
            failure: None,
        };
        assert_eq!(refusal(&no_reason), None);
        // A refusal already given up on is not absorbed again.
        let refused = Error::CapacityRefused {
            what: "x".to_owned(),
            refusal: Refusal::SparkCores,
            refusals: 1,
            waited: Duration::ZERO,
            max_wait: None,
            last: Box::new(api(430, None, None)),
        };
        assert_eq!(refusal(&refused), None);
        assert_eq!(
            refusal(&Error::InvalidArgument(
                "TooManyRequestsForCapacity".to_owned()
            )),
            None
        );
    }

    #[test]
    fn the_pauses_grow_then_repeat_up_to_the_bound() {
        let policy = CapacityPolicy::default();
        let s = Duration::from_secs;
        assert_eq!(policy.next_pause(1, s(0)), Some(s(30)));
        assert_eq!(policy.next_pause(2, s(31)), Some(s(60)));
        assert_eq!(policy.next_pause(3, s(92)), Some(s(90)));
        assert_eq!(policy.next_pause(4, s(183)), Some(s(120)));
        assert_eq!(policy.next_pause(12, s(1000)), Some(s(120)));
        assert_eq!(
            policy.next_pause(12, policy.max_wait - s(120)),
            Some(s(120))
        );
        assert_eq!(policy.next_pause(12, policy.max_wait - s(119)), None);
    }

    #[test]
    fn waits_through_refusals_until_the_bound_then_says_what_to_do() {
        let clock = FakeClock::new();
        let policy = CapacityPolicy {
            max_wait: Duration::from_secs(200),
        };
        let mut waiter = Waiter::new(policy, &clock, "the derive notebook job");
        let mut notes = Vec::new();
        let mut note = |line: &str| notes.push(line.to_owned());
        waiter.absorb(api(430, None, None), &mut note).unwrap();
        waiter.absorb(api(430, None, None), &mut note).unwrap();
        waiter.absorb(api(430, None, None), &mut note).unwrap();
        let error = waiter.absorb(api(430, None, None), &mut note).unwrap_err();
        let s = Duration::from_secs;
        assert_eq!(clock.sleeps(), vec![s(30), s(60), s(90)]);
        assert_eq!(notes.len(), 3);
        assert!(
            notes[0].starts_with(
                "the capacity refused the derive notebook job (TooManyRequestsForCapacity"
            ),
            "{}",
            notes[0]
        );
        let Error::CapacityRefused {
            refusals, waited, ..
        } = &error
        else {
            panic!("expected a refusal, got {error}");
        };
        assert_eq!((*refusals, *waited), (4, s(180)));
        let text = error.to_string();
        assert!(text.contains("4 times over 180 s"), "{text}");
        assert!(text.contains("Monitoring hub"), "{text}");
        assert_eq!(
            waiter.wait().reason("the derive notebook job"),
            "the capacity refused the derive notebook job 4 times (TooManyRequestsForCapacity) \
             before it ran"
        );
    }

    #[test]
    fn an_inactive_capacity_is_not_waited_for_and_other_errors_pass_through() {
        let clock = FakeClock::new();
        let mut waiter = Waiter::new(CapacityPolicy::default(), &clock, "the job");
        let error = waiter
            .absorb(api(503, None, Some("unavailable")), &mut |_| {})
            .unwrap_err();
        assert_eq!(error.status(), Some(503));
        assert!(waiter.wait().is_none());
        let error = waiter
            .absorb(api(400, Some("CapacityNotActive"), None), &mut |_| {})
            .unwrap_err();
        assert!(clock.sleeps().is_empty());
        let text = error.to_string();
        assert!(text.contains("paused or not active"), "{text}");
        assert!(text.contains("resume"), "{text}");
    }
}
