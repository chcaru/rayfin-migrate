//! Waiting until Direct Lake can read newly written tables.
//!
//! A Direct Lake refresh of a model that reads a Delta table just written under `Tables/` can
//! fail with [`NOT_READY_CODE`] ("one or multiple source tables either do not exist or access
//! was denied") for a while after the write, and there is no readiness signal to wait on: the
//! refresh itself is the test. So when a refresh of a model this run has just created fails
//! with exactly that code, and nothing else, the model is deleted and created again under the
//! same name, up to [`MAX_RECREATES`] times. After that, and always for an existing model, which
//! is never deleted, such a refresh is retried on a schedule of growing pauses up to
//! [`MAX_WAIT`]. Any other failure is returned at once. The decisions are [`after_not_ready`];
//! the calls to the service are a [`Refresher`].

use std::time::{Duration, Instant};

use rfm_fabric::Error;

/// The refresh error code of a source table Direct Lake cannot read (yet).
pub const NOT_READY_CODE: &str = "0xC14700DF";

/// The pauses between attempts, in seconds; the last one repeats.
const PAUSES: [u64; 4] = [15, 30, 45, 60];

/// The longest time spent waiting for the tables, counting the failed attempts, the
/// recreations and the pauses between them, after which the run fails.
pub const MAX_WAIT: Duration = Duration::from_secs(10 * 60);

/// The most times a just-deployed model is deleted and created again because its refresh cannot
/// read its tables yet, before its refresh is retried on a timer instead.
pub const MAX_RECREATES: usize = 3;

/// Whether a failed refresh failed only because a source table is not readable (yet): the
/// refresh ended with at least one message coded [`NOT_READY_CODE`] and no message with another
/// code. Messages without a code (warnings such as "retry attempts … exceeded the retry
/// limit") do not count either way.
#[must_use]
pub fn source_not_ready(error: &Error) -> bool {
    let Error::JobFailed {
        failure: Some(failure),
        ..
    } = error
    else {
        return false;
    };
    let mut codes = failure
        .more_details
        .iter()
        .filter_map(|d| d.error_code.as_deref())
        .peekable();
    codes.peek().is_some() && codes.all(|c| c.eq_ignore_ascii_case(NOT_READY_CODE))
}

/// The pause before the next attempt after `failures` failed attempts (at least one) and
/// `waited` since the first attempt started, or `None` when the next attempt would start past
/// [`MAX_WAIT`].
#[must_use]
pub fn next_pause(failures: usize, waited: Duration) -> Option<Duration> {
    let index = failures.saturating_sub(1).min(PAUSES.len() - 1);
    let pause = Duration::from_secs(PAUSES[index]);
    (waited + pause <= MAX_WAIT).then_some(pause)
}

/// What to do after a refresh failed only because a source table is not readable yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Delete the model and create it again, then refresh at once.
    Recreate,
    /// Pause this long, then refresh the same model again.
    Retry(Duration),
    /// Stop: the next attempt would start past [`MAX_WAIT`].
    GiveUp,
}

/// The decision after a not-ready refresh: a model this run has just deployed
/// (`just_deployed`) that has been recreated fewer than [`MAX_RECREATES`] times is recreated;
/// otherwise the refresh is retried on the [`next_pause`] schedule, where `timer_failures`
/// counts the not-ready failures not answered by a recreation, this one included, and `waited`
/// is the time since the first attempt started. An existing model is never recreated: an app or
/// a later step may read it by its item id.
#[must_use]
pub fn after_not_ready(
    just_deployed: bool,
    recreated: usize,
    timer_failures: usize,
    waited: Duration,
) -> Next {
    if just_deployed && recreated < MAX_RECREATES {
        return Next::Recreate;
    }
    next_pause(timer_failures, waited).map_or(Next::GiveUp, Next::Retry)
}

/// How a refresh got through.
#[derive(Debug, Clone, PartialEq)]
pub struct Waited {
    /// The failed attempts before the one that passed.
    pub not_ready: usize,
    /// How many of them were answered by recreating the model.
    pub recreated: usize,
    /// Seconds from the first attempt to the start of the one that passed (0 when the first
    /// passed), recreations included.
    pub seconds: f64,
}

impl Waited {
    /// The failed attempts, as a phrase: "the model was recreated 2 times after a refresh failed
    /// with …, then 1 refresh failed the same way", or "3 refreshes failed with …".
    #[must_use]
    pub fn tally(&self) -> String {
        let count =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let timer = self.not_ready.saturating_sub(self.recreated);
        if self.recreated == 0 {
            return format!(
                "{} with {NOT_READY_CODE} (source tables not readable yet)",
                count(timer, "refresh failed", "refreshes failed")
            );
        }
        let mut tally = format!(
            "the model was recreated {} after a refresh failed with {NOT_READY_CODE} (source \
             tables not readable yet)",
            count(self.recreated, "time", "times")
        );
        if timer > 0 {
            tally.push_str(", then ");
            tally.push_str(&count(timer, "refresh failed", "refreshes failed"));
            tally.push_str(" the same way");
        }
        tally
    }

    /// The line for the scorecard's step record of a refresh that passed.
    #[must_use]
    pub fn reason(&self) -> String {
        if self.not_ready == 0 {
            "the first refresh read every table".to_owned()
        } else {
            format!("{} before one passed", self.tally())
        }
    }
}

/// Why a refresh did not get through.
#[derive(Debug)]
pub enum RefreshFailure<F> {
    /// A refresh failure other than [`NOT_READY_CODE`], on the attempt after `waited`.
    Failed {
        /// The error.
        error: Error,
        /// The wait before the failing attempt, as [`Waited`].
        waited: Waited,
    },
    /// Every attempt failed with [`NOT_READY_CODE`] until [`MAX_WAIT`].
    NotReady {
        /// The last error.
        error: Error,
        /// The attempts and the time spent.
        waited: Waited,
    },
    /// Deleting or creating the model again failed.
    Recreate {
        /// The error.
        error: F,
        /// The attempts and the time spent before this recreation.
        waited: Waited,
    },
}

/// The calls a refresh loop makes, apart from its decisions: the service in a run, a script in
/// a test.
pub trait Refresher {
    /// What a passing refresh returns.
    type Outcome;
    /// Why a recreation failed.
    type Fault;
    /// Refreshes the current model once.
    ///
    /// # Errors
    ///
    /// The refresh's failure.
    fn refresh(&mut self) -> Result<Self::Outcome, Error>;
    /// Deletes the current model and creates it again under the same name, which becomes the
    /// current model. `recreation` counts from 1; `error` is the not-ready failure it answers.
    ///
    /// # Errors
    ///
    /// The delete's or the deployment's failure.
    fn recreate(&mut self, recreation: usize, error: &Error) -> Result<(), Self::Fault>;
    /// Waits `pause` before refreshing again after `error`, the `failures`-th failure answered
    /// by waiting.
    fn wait(&mut self, error: &Error, failures: usize, pause: Duration);
    /// The current instant.
    fn now(&self) -> Instant;
}

/// Refreshes until a refresh passes, answering each [`source_not_ready`] failure as
/// [`after_not_ready`] decides; `just_deployed` says whether this run has just created the
/// model.
///
/// # Errors
///
/// [`RefreshFailure`] as described there.
pub fn until_ready<R: Refresher>(
    refresher: &mut R,
    just_deployed: bool,
) -> Result<(R::Outcome, Waited), RefreshFailure<R::Fault>> {
    let started = refresher.now();
    let (mut failures, mut recreated) = (0, 0);
    loop {
        let waited = Waited {
            not_ready: failures,
            recreated,
            seconds: refresher.now().duration_since(started).as_secs_f64(),
        };
        let error = match refresher.refresh() {
            Ok(value) => return Ok((value, waited)),
            Err(error) if source_not_ready(&error) => error,
            Err(error) => return Err(RefreshFailure::Failed { error, waited }),
        };
        failures += 1;
        let elapsed = refresher.now().duration_since(started);
        let waited = Waited {
            not_ready: failures,
            recreated,
            seconds: elapsed.as_secs_f64(),
        };
        match after_not_ready(just_deployed, recreated, failures - recreated, elapsed) {
            Next::Recreate => {
                if let Err(error) = refresher.recreate(recreated + 1, &error) {
                    return Err(RefreshFailure::Recreate { error, waited });
                }
                recreated += 1;
            }
            Next::Retry(pause) => refresher.wait(&error, failures - recreated, pause),
            Next::GiveUp => return Err(RefreshFailure::NotReady { error, waited }),
        }
    }
}

#[cfg(test)]
mod tests {
    use rfm_fabric::{ServiceError, ServiceErrorDetail};

    use super::*;

    fn failed(codes: &[Option<&str>]) -> Error {
        let mut failure = ServiceError::default();
        failure.error_code = Some("ModelRefresh_ShortMessage_ProcessingError".to_owned());
        for code in codes {
            let mut detail = ServiceErrorDetail::default();
            detail.error_code = code.map(str::to_owned);
            detail.message = Some("message".to_owned());
            failure.more_details.push(detail);
        }
        Error::JobFailed {
            job_instance_id: "refresh".to_owned(),
            status: "Failed".to_owned(),
            failure: Some(Box::new(failure)),
        }
    }

    #[test]
    fn only_the_not_ready_code_alone_is_not_ready() {
        // As the service reports it: a warning without a code, then the error.
        assert!(source_not_ready(&failed(&[None, Some("0xC14700DF")])));
        assert!(source_not_ready(&failed(&[Some("0xc14700df")])));
        assert!(!source_not_ready(&failed(&[None])));
        assert!(!source_not_ready(&failed(&[])));
        assert!(!source_not_ready(&failed(&[
            Some("0xC14700DF"),
            Some("0xC1120004")
        ])));
        assert!(!source_not_ready(&failed(&[Some("0xC1120004")])));
        let no_failure = Error::JobFailed {
            job_instance_id: "refresh".to_owned(),
            status: "Failed".to_owned(),
            failure: None,
        };
        assert!(!source_not_ready(&no_failure));
        assert!(!source_not_ready(&Error::InvalidArgument(
            "0xC14700DF".to_owned()
        )));
    }

    #[test]
    fn the_pauses_grow_then_repeat_up_to_the_bound() {
        let s = Duration::from_secs;
        assert_eq!(next_pause(1, s(10)), Some(s(15)));
        assert_eq!(next_pause(2, s(40)), Some(s(30)));
        assert_eq!(next_pause(3, s(80)), Some(s(45)));
        assert_eq!(next_pause(4, s(130)), Some(s(60)));
        assert_eq!(next_pause(9, s(400)), Some(s(60)));
        assert_eq!(next_pause(9, MAX_WAIT - s(60)), Some(s(60)));
        assert_eq!(next_pause(9, MAX_WAIT - s(59)), None);
    }

    #[test]
    fn a_just_deployed_model_is_recreated_up_to_the_limit_and_an_existing_one_never() {
        let s = Duration::from_secs;
        assert_eq!(after_not_ready(true, 0, 1, s(10)), Next::Recreate);
        assert_eq!(after_not_ready(true, 2, 1, s(100)), Next::Recreate);
        assert_eq!(after_not_ready(true, 3, 1, s(100)), Next::Retry(s(15)));
        assert_eq!(after_not_ready(true, 3, 2, s(130)), Next::Retry(s(30)));
        assert_eq!(after_not_ready(false, 0, 1, s(10)), Next::Retry(s(15)));
        assert_eq!(after_not_ready(false, 0, 9, MAX_WAIT - s(59)), Next::GiveUp);
        assert_eq!(after_not_ready(true, 3, 9, MAX_WAIT), Next::GiveUp);
    }

    fn not_ready() -> Error {
        failed(&[None, Some(NOT_READY_CODE)])
    }

    /// A scripted service on a simulated clock: each refresh takes 8 s and returns the next
    /// outcome (not ready once they run out), and each recreation takes 25 s, or fails.
    struct Script {
        start: Instant,
        offset: Duration,
        outcomes: std::vec::IntoIter<Result<u32, Error>>,
        refreshes: usize,
        recreations: Vec<usize>,
        waits: Vec<(usize, Duration)>,
        recreate_fails: bool,
    }

    impl Script {
        fn new(outcomes: Vec<Result<u32, Error>>) -> Self {
            Self {
                start: Instant::now(),
                offset: Duration::ZERO,
                outcomes: outcomes.into_iter(),
                refreshes: 0,
                recreations: Vec::new(),
                waits: Vec::new(),
                recreate_fails: false,
            }
        }
    }

    impl Refresher for Script {
        type Outcome = u32;
        type Fault = &'static str;
        fn refresh(&mut self) -> Result<u32, Error> {
            self.refreshes += 1;
            self.offset += Duration::from_secs(8);
            self.outcomes.next().unwrap_or_else(|| Err(not_ready()))
        }
        fn recreate(&mut self, recreation: usize, _: &Error) -> Result<(), &'static str> {
            if self.recreate_fails {
                return Err("the deployment failed");
            }
            self.recreations.push(recreation);
            self.offset += Duration::from_secs(25);
            Ok(())
        }
        fn wait(&mut self, _: &Error, failures: usize, pause: Duration) {
            self.waits.push((failures, pause));
            self.offset += pause;
        }
        fn now(&self) -> Instant {
            self.start + self.offset
        }
    }

    #[test]
    fn a_first_pass_waits_for_nothing() {
        for just_deployed in [false, true] {
            let mut script = Script::new(vec![Ok(7)]);
            let (value, waited) = until_ready(&mut script, just_deployed).expect("passes");
            assert_eq!((value, script.refreshes), (7, 1));
            assert_eq!(
                waited,
                Waited {
                    not_ready: 0,
                    recreated: 0,
                    seconds: 0.0
                }
            );
            assert_eq!(waited.reason(), "the first refresh read every table");
        }
    }

    #[test]
    fn an_existing_model_is_retried_on_the_timer_and_never_recreated() {
        let mut script = Script::new(vec![Err(not_ready()), Err(not_ready()), Ok(1)]);
        let (_, waited) = until_ready(&mut script, false).expect("passes");
        assert_eq!(script.refreshes, 3);
        assert!(script.recreations.is_empty());
        let s = Duration::from_secs;
        assert_eq!(script.waits, [(1, s(15)), (2, s(30))]);
        // Two attempts of 8 s, pauses of 15 s and 30 s.
        assert_eq!(
            waited,
            Waited {
                not_ready: 2,
                recreated: 0,
                seconds: 61.0
            }
        );
        assert_eq!(
            waited.reason(),
            "2 refreshes failed with 0xC14700DF (source tables not readable yet) before one passed"
        );
    }

    #[test]
    fn the_first_failure_of_a_just_deployed_model_recreates_it() {
        let mut script = Script::new(vec![Err(not_ready()), Ok(1)]);
        let (_, waited) = until_ready(&mut script, true).expect("passes");
        assert_eq!(
            (script.refreshes, script.recreations.as_slice()),
            (2, &[1][..])
        );
        assert!(script.waits.is_empty());
        // One attempt of 8 s and one recreation of 25 s.
        assert_eq!(
            waited,
            Waited {
                not_ready: 1,
                recreated: 1,
                seconds: 33.0
            }
        );
        assert_eq!(
            waited.reason(),
            "the model was recreated 1 time after a refresh failed with 0xC14700DF (source \
             tables not readable yet) before one passed"
        );
    }

    #[test]
    fn the_fourth_failure_of_a_just_deployed_model_falls_to_the_timer() {
        let mut script = Script::new(vec![
            Err(not_ready()),
            Err(not_ready()),
            Err(not_ready()),
            Err(not_ready()),
            Ok(1),
        ]);
        let (_, waited) = until_ready(&mut script, true).expect("passes");
        assert_eq!(script.recreations, [1, 2, 3]);
        assert_eq!(script.waits, [(1, Duration::from_secs(15))]);
        // Four attempts of 8 s, three recreations of 25 s and a pause of 15 s.
        assert_eq!(
            waited,
            Waited {
                not_ready: 4,
                recreated: 3,
                seconds: 122.0
            }
        );
        assert_eq!(
            waited.reason(),
            "the model was recreated 3 times after a refresh failed with 0xC14700DF (source \
             tables not readable yet), then 1 refresh failed the same way before one passed"
        );
    }

    #[test]
    fn any_other_failure_is_returned_at_once() {
        for just_deployed in [false, true] {
            let mut script = Script::new(vec![
                Err(not_ready()),
                Err(failed(&[Some("0xC1120004")])),
                Ok(1),
            ]);
            let result = until_ready(&mut script, just_deployed);
            assert_eq!(script.refreshes, 2);
            let Err(RefreshFailure::Failed { waited, .. }) = result else {
                panic!("expected Failed, got {result:?}");
            };
            assert_eq!(
                (waited.not_ready, waited.recreated),
                (1, usize::from(just_deployed))
            );
        }
    }

    #[test]
    fn a_failed_recreation_is_returned() {
        let mut script = Script::new(vec![Err(not_ready()), Ok(1)]);
        script.recreate_fails = true;
        let result = until_ready(&mut script, true);
        assert_eq!(script.refreshes, 1);
        let Err(RefreshFailure::Recreate { error, waited }) = result else {
            panic!("expected Recreate, got {result:?}");
        };
        assert_eq!(error, "the deployment failed");
        assert_eq!((waited.not_ready, waited.recreated), (1, 0));
    }

    #[test]
    fn waiting_stops_at_the_bound() {
        for just_deployed in [false, true] {
            let mut script = Script::new(Vec::new());
            let result = until_ready(&mut script, just_deployed);
            let Err(RefreshFailure::NotReady { waited, .. }) = result else {
                panic!("expected NotReady, got {result:?}");
            };
            let recreated = if just_deployed { MAX_RECREATES } else { 0 };
            assert_eq!(script.recreations.len(), recreated);
            assert_eq!(
                (waited.not_ready, waited.recreated),
                (script.refreshes, recreated)
            );
            assert!(waited.seconds <= MAX_WAIT.as_secs_f64() + 8.0);
            assert!(waited.seconds > MAX_WAIT.as_secs_f64() - 68.0);
            assert!(waited.tally().contains("refreshes failed"));
        }
    }
}
