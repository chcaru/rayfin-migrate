//! The total time limit of a capture.
//!
//! Every DevTools call and every Embedding API call has its own timeout, but a view can keep a
//! capture busy far longer than any one of them (a load retried, many sheets each slow, many
//! tooltips each waited for). [`within_limit`] bounds the whole: a watchdog thread waits for the
//! work to end and, when the limit passes first, stops the browser's process tree. Every call
//! still pending then fails at once on the closed connection, the work unwinds to its caller
//! and the result is [`OracleError::TimedOut`], whatever the work returned.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{CaptureOptions, OracleError, Progress};

/// Remembers the last progress line, so a time-out can say what the capture was doing.
#[derive(Clone, Default)]
pub(super) struct LastStep(Arc<Mutex<String>>);

impl LastStep {
    /// Options whose progress callback also records each line here.
    pub(super) fn wrap(&self, options: &CaptureOptions) -> CaptureOptions {
        let mut options = options.clone();
        let inner = options.progress.take();
        let last = Arc::clone(&self.0);
        let progress: Progress = Arc::new(move |line: &str| {
            line.clone_into(&mut last.lock().unwrap_or_else(PoisonError::into_inner));
            if let Some(inner) = &inner {
                inner(line);
            }
        });
        options.progress = Some(progress);
        options
    }

    fn get(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Runs `work` on the calling thread; when it has not returned by `started + limit`, calls
/// `stop` once from a watchdog thread (which must make `work` return soon, for example by
/// stopping the browser it talks to) and reports [`OracleError::TimedOut`]. Without a limit,
/// runs `work` alone. A panic in `work` propagates after the watchdog has ended.
pub(super) fn within_limit<T>(
    limit: Option<Duration>,
    started: Instant,
    last_step: &LastStep,
    stop: impl Fn() + Sync,
    work: impl FnOnce() -> Result<T, OracleError>,
) -> Result<T, OracleError> {
    let Some(limit) = limit else {
        return work();
    };
    let remaining = limit.saturating_sub(started.elapsed());
    let fired = AtomicBool::new(false);
    let (fired_ref, stop) = (&fired, &stop);
    let result = std::thread::scope(|scope| {
        let (done, wait) = mpsc::channel::<()>();
        scope.spawn(move || {
            if let Err(RecvTimeoutError::Timeout) = wait.recv_timeout(remaining) {
                fired_ref.store(true, Ordering::SeqCst);
                stop();
            }
        });
        let result = work();
        // Wakes the watchdog (also when `work` panics: the sender is dropped while unwinding).
        drop(done);
        result
    });
    if fired.load(Ordering::SeqCst) {
        // What the work returned after its browser was stopped is not a capture of the view.
        return Err(OracleError::TimedOut {
            limit,
            during: last_step.get(),
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn work_that_outlives_the_limit_is_stopped_and_timed_out() {
        let stops = AtomicUsize::new(0);
        let stopped = AtomicBool::new(false);
        let last = LastStep::default();
        let options = last.wrap(&CaptureOptions::default());
        let began = Instant::now();
        let result: Result<(), _> = within_limit(
            Some(Duration::from_millis(200)),
            Instant::now(),
            &last,
            || {
                stops.fetch_add(1, Ordering::SeqCst);
                stopped.store(true, Ordering::SeqCst);
            },
            || {
                if let Some(progress) = &options.progress {
                    progress("loading the view");
                }
                // Stands for a capture blocked on a browser that never answers: it returns only
                // once the browser is stopped, and then with whatever error that causes.
                while !stopped.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(OracleError::PageScript("the connection closed".into()))
            },
        );
        match result {
            Err(OracleError::TimedOut { limit, during }) => {
                assert_eq!(limit, Duration::from_millis(200));
                assert_eq!(during, "loading the view");
            }
            other => panic!("expected a time-out, got {other:?}"),
        }
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn the_limit_counts_from_the_start_not_from_the_call() {
        let stopped = AtomicBool::new(false);
        let result: Result<(), _> = within_limit(
            Some(Duration::from_millis(100)),
            Instant::now().checked_sub(Duration::from_secs(1)).unwrap(),
            &LastStep::default(),
            || stopped.store(true, Ordering::SeqCst),
            || {
                while !stopped.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(())
            },
        );
        // Even work that returns normally once stopped is a time-out.
        assert!(matches!(result, Err(OracleError::TimedOut { .. })));
    }

    #[test]
    fn work_within_the_limit_is_left_alone() {
        let stops = AtomicUsize::new(0);
        let result = within_limit(
            Some(Duration::from_secs(30)),
            Instant::now(),
            &LastStep::default(),
            || {
                stops.fetch_add(1, Ordering::SeqCst);
            },
            || Ok(7),
        );
        assert_eq!(result.unwrap(), 7);
        assert_eq!(stops.load(Ordering::SeqCst), 0);
        let unlimited = within_limit(None, Instant::now(), &LastStep::default(), || (), || Ok(1));
        assert_eq!(unlimited.unwrap(), 1);
    }

    #[test]
    fn a_panic_in_the_work_propagates_and_ends_the_watchdog() {
        let began = Instant::now();
        let result = std::panic::catch_unwind(|| {
            within_limit::<()>(
                Some(Duration::from_secs(60)),
                Instant::now(),
                &LastStep::default(),
                || (),
                || panic!("the caller's callback panics"),
            )
        });
        assert!(result.is_err());
        // The watchdog did not hold the panic for the whole limit.
        assert!(began.elapsed() < Duration::from_secs(30));
    }
}
