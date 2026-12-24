use super::*;
use crate::testing::FakeClock;
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
use std::time::Duration;

#[test]
fn lookup_contention_and_failure_are_distinct_and_cached_by_audience() {
    let sync = Arc::new((Barrier::new(2), Barrier::new(2), AtomicUsize::new(0)));
    let observed = sync.clone();
    let tokens = ReadTokens::stand_in(move |audience, _, _| {
        if observed.2.fetch_add(1, Relaxed) == 0 && audience == Audience::Fabric {
            observed.0.wait();
            observed.1.wait();
        }
        Err(Lookup::Failed)
    });
    let clock = FakeClock::new();
    let deadline = clock.now() + Duration::from_secs(30);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| tokens.get(Audience::Fabric, &clock, deadline));
        sync.0.wait();
        let busy = tokens.get(Audience::Fabric, &clock, deadline);
        sync.1.wait();
        assert_eq!(busy.err(), Some(Lookup::Busy));
        assert_eq!(worker.join().unwrap().err(), Some(Lookup::Failed));
    });
    for audience in [Audience::Fabric, Audience::PowerBi, Audience::PowerBi] {
        let answer = tokens.get(audience, &clock, deadline);
        assert_eq!(answer.err(), Some(Lookup::Failed));
    }
    assert_eq!(sync.2.load(Relaxed), 2);
}

#[test]
fn an_expired_caller_does_not_replace_a_resident_token() {
    struct Cutoff(Instant, AtomicUsize);
    impl Clock for Cutoff {
        fn now(&self) -> Instant {
            self.0 + Duration::from_secs(u64::from(self.1.fetch_add(1, Relaxed) > 0) * 10)
        }
        fn sleep(&self, _: Duration) {
            unreachable!();
        }
    }
    let clock = FakeClock::new();
    let now = clock.now();
    let end = now + Duration::from_secs(30);
    let tokens = ReadTokens::stand_in(|_, clock, _| {
        Ok(Grant {
            token: AccessToken::new("resident"),
            expires: clock.wall() + Duration::from_secs(30),
        })
    });
    assert!(tokens.get(Audience::Fabric, &clock, end).is_ok());
    let cutoff = Cutoff(now, AtomicUsize::new(0));
    assert_eq!(
        tokens
            .get(Audience::Fabric, &cutoff, now + Duration::from_secs(10))
            .err(),
        Some(Lookup::Deadline)
    );
    assert!(tokens.get(Audience::Fabric, &clock, end).is_ok());
}
