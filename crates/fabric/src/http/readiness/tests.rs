use super::*;
use crate::Audience;
use crate::auth::AccessToken;
use crate::quota::{Endpoint, RequestQuota};
use crate::testing::{FakeClock, FakeServer, Reply};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener};
use std::sync::atomic::AtomicUsize;

const TOKEN: &str = "e30.eyJ0aWQiOiJ0Iiwib2lkIjoibyJ9.sig";

fn grant(clock: &dyn Clock, lifetime: u64) -> Grant {
    Grant {
        token: AccessToken::new(TOKEN),
        expires: clock.wall() + Duration::from_secs(lifetime),
    }
}

fn session(clock: Arc<dyn Clock>) -> ReadSession {
    ReadSession::new(
        clock,
        ReadTokens::stand_in(|_, clock, _| Ok(grant(clock, 300))),
    )
}

#[test]
fn read_auth_cache_and_expiry() {
    let server = FakeServer::start(vec![Reply::status(200); 3]);
    let clock = Arc::new(FakeClock::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let observe = calls.clone();
    let session = ReadSession::new(
        clock.clone(),
        ReadTokens::stand_in(move |_, clock, _| {
            observe.fetch_add(1, Relaxed);
            Ok(grant(clock, 30))
        }),
    );
    let request = |audience| Request::new(Method::Get, server.url("/read"), audience);
    for audience in [Audience::Fabric, Audience::Fabric, Audience::PowerBi] {
        session.read(&request(audience)).unwrap();
    }
    clock.sleep(Duration::from_secs(30));
    assert_eq!(
        session.read(&request(Audience::Fabric)).unwrap_err(),
        ReadFailure::Token
    );
    assert_eq!(calls.load(Relaxed), 2);
    assert_eq!(session.traffic(), (3, 0));
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn read_deadline_includes_lookup_and_connection() {
    let server = FakeServer::handle(|_| Reply::status(200));
    let request = Request::new(Method::Get, server.url("/read"), Audience::Fabric);
    for (delta, cause, sent) in [
        (-10_000, None, 1),
        (0, Some(Deadline), 0),
        (1, Some(Deadline), 0),
    ] {
        let clock = Arc::new(FakeClock::new());
        let session = ReadSession::new(
            clock,
            ReadTokens::stand_in(move |_, clock, _| {
                clock.sleep(Duration::from_millis((240_000i64 + delta).cast_unsigned()));
                Ok(grant(clock, 300))
            }),
        );
        let answer = session.read(&request);
        assert_eq!(answer.err(), cause, "expiry delta {delta}");
        assert_eq!(session.traffic().0, sent, "expiry delta {delta}");
    }
    for (lookup, cause) in [
        (Lookup::Failed, ReadFailure::Token),
        (Lookup::Unavailable, ReadFailure::NoCli),
    ] {
        let session = ReadSession::new(
            Arc::new(FakeClock::new()),
            ReadTokens::stand_in(move |_, _, _| Err(lookup)),
        );
        assert_eq!(session.read(&request).unwrap_err(), cause);
        assert_eq!(session.traffic().0, 0);
    }
    let server = FakeServer::start(vec![Reply::never()]);
    let session = session(Arc::new(SystemClock));
    let request = Request::new(Method::Get, server.url("/silent"), Audience::Fabric);
    let deadline = session.clock().now() + Duration::from_secs(9);
    assert_eq!(
        session.send(&request, deadline, 8, true).unwrap_err(),
        Deadline
    );
    assert_eq!(session.traffic(), (1, 0));
}

#[test]
fn unread_status_survives_cut_stalled_and_oversized_bodies() {
    std::thread::scope(|scope| {
        for status in [401, 429, 503] {
            scope.spawn(move || {
                for kind in 0..3 {
                    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                    let address = listener.local_addr().unwrap();
                    let peer = std::thread::spawn(move || {
                        let (mut socket, _) = listener.accept().unwrap();
                        let mut input = BufReader::new(&socket);
                        let mut request = String::new();
                        input.read_line(&mut request).unwrap();
                        assert_eq!(request, "GET /status HTTP/1.1\r\n");
                        loop {
                            let mut line = String::new();
                            assert_ne!(input.read_line(&mut line).unwrap(), 0);
                            if line == "\r\n" {
                                break;
                            }
                        }
                        write!(socket, "HTTP/1.1 {status} Scripted\r\nRetry-After: 2\r\nContent-Length: 9\r\n\r\n").unwrap();
                        socket.write_all(if kind == 2 { b"123456789" } else { b"123" }).unwrap();
                        if kind == 1 {
                            socket.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                            assert_eq!(socket.read(&mut [0]).unwrap(), 0);
                        } else {
                            socket.shutdown(Shutdown::Write).unwrap();
                        }
                    });
                    let session = session(Arc::new(SystemClock));
                    let request = Request::new(Method::Get, format!("http://{address}/status"), Audience::Fabric);
                    let deadline = session.clock().now() + Duration::from_secs(9);
                    assert_eq!(session.send(&request, deadline, 8, true).unwrap_err(),
                        Status { status, retry_after: Some(Duration::from_secs(2)) });
                    assert_eq!(session.traffic(), (1, if kind == 2 { 8 } else { 3 }));
                    peer.join().unwrap();
                }
            });
        }
    });
}

#[test]
fn read_shared_quota_pauses_or_refuses_and_only_first_prevention_is_not_run() {
    for contention in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let second =
            || RequestQuota::shared_in(0, dir.path()).for_endpoint(Endpoint::ExecuteDaxQueries);
        let quota = Arc::new(second());
        let locked = Arc::new(std::sync::Mutex::new(None));
        let hold = locked.clone();
        let path = dir.path().join("t_o.endpoints.json");
        let server = FakeServer::handle(move |_| {
            if contention {
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&path)
                    .unwrap();
                file.try_lock().unwrap();
                *hold.lock().unwrap() = Some(file);
            }
            Reply::status(429).header("Retry-After", "10")
        });
        let clock = Arc::new(FakeClock::new());
        let tx = session(clock.clone());
        let request = Request::new(Method::Get, server.url("/quota"), Audience::PowerBi);
        let deadline = clock.now() + Duration::from_secs(9);
        assert!(matches!(
            tx.send(&request.clone().quota(quota), deadline, 8, false),
            Err(Status { status: 429, .. })
        ));
        drop(locked.lock().unwrap().take());
        let other = session(clock.clone());
        assert_eq!(
            other
                .send(
                    &request.quota(Arc::new(second())),
                    clock.now() + Duration::from_secs(9),
                    8,
                    false
                )
                .unwrap_err(),
            NotRun
        );
        assert_eq!(other.traffic().0, 0);
        assert_eq!(server.requests().len(), 1);
        if !contention {
            let legacy = second();
            legacy.bind_identity(TOKEN);
            assert!(legacy.acquire(&*clock) > Duration::ZERO);
        }
    }
}

#[test]
fn read_quota_wait_fits_but_leaves_no_eligible_retry() {
    let dir = tempfile::tempdir().unwrap();
    let quota = Arc::new(RequestQuota::shared_in(1, dir.path()));
    let clock = Arc::new(FakeClock::new());
    quota.bind_identity(TOKEN);
    quota.acquire(&*clock);
    let server =
        FakeServer::handle(|_| Reply::status(503).header("Retry-After", "1").bytes(b"abc"));
    let tx = session(clock.clone());
    let request = Request::new(Method::Get, server.url("/retry"), Audience::Fabric).quota(quota);
    let deadline = clock.now() + Duration::from_secs(70);
    assert_eq!(
        tx.send(&request, deadline, 8, true).unwrap_err(),
        Incomplete
    );
    assert_eq!(tx.traffic(), (1, 3));
    assert_eq!(
        clock.sleeps(),
        [Duration::from_secs(60), Duration::from_secs(1)]
    );

    let expiring = ReadSession::new(
        clock.clone(),
        ReadTokens::stand_in(|_, clock, _| Ok(grant(clock, 5))),
    );
    assert_eq!(
        expiring
            .send(&request, clock.now() + Duration::from_secs(70), 8, true)
            .unwrap_err(),
        ReadFailure::Token
    );
    assert_eq!(expiring.traffic(), (0, 0));
}

#[test]
fn read_receive_cap_is_shared_across_attempts() {
    for cap in [7, 8, 9] {
        let server = FakeServer::start(vec![
            Reply::status(503).bytes(b"abc"),
            Reply::status(200).bytes(b"12345"),
        ]);
        let tx = session(Arc::new(FakeClock::new()));
        let request = Request::new(Method::Get, server.url("/bytes"), Audience::Fabric);
        let result = tx.send(&request, tx.deadline(), cap, true);
        assert_eq!(
            result.map(|reply| reply.body),
            if cap < 8 {
                Err(Incomplete)
            } else {
                Ok(b"12345".to_vec())
            }
        );
        assert_eq!(tx.traffic(), (2, cap.min(8) as u64));
    }
    let server = FakeServer::start(vec![Reply::status(503), Reply::status(200)]);
    let tx = session(Arc::new(FakeClock::new()));
    let request = Request::new(Method::Get, server.url("/checked"), Audience::Fabric);
    assert!(matches!(
        tx.send(&request, tx.deadline(), 8, false),
        Err(Status { status: 503, .. })
    ));
    assert_eq!(tx.traffic(), (1, 0));
}
