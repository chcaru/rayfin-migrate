use super::*;
use crate::Audience;
use crate::auth::AccessToken;
use crate::quota::{Endpoint, RequestQuota};
use crate::testing::{FakeClock, FakeServer, Reply};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener};
use std::sync::atomic::AtomicUsize;

mod quota_process;

const TOKEN: &str = "e30.eyJ0aWQiOiJ0Iiwib2lkIjoibyJ9.sig";

impl ReadSession {
    pub(crate) fn with_test_tokens(clock: Arc<dyn Clock>, tokens: ReadTokens) -> Self {
        Self::new(clock, tokens)
    }

    pub(crate) fn test_scratch() -> tempfile::TempDir {
        let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).unwrap();
        tempfile::tempdir_in(target).unwrap()
    }
}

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
        let marker = dir.path().join("t_o.endpoints.executeDaxQueries.pending");
        let locked = Arc::new(std::sync::Mutex::new(None));
        let hold = locked.clone();
        let path = dir.path().join("t_o.endpoints.json");
        let server = FakeServer::handle(move |_| {
            if contention {
                *hold.lock().unwrap() = Some(quota_process::lock(&path));
            }
            Reply::status(429).header("Retry-After", "10")
        });
        let clock = Arc::new(FakeClock::new());
        let tx = session(clock.clone());
        let request = Request::new(Method::Get, server.url("/quota"), Audience::PowerBi);
        let deadline = clock.now() + Duration::from_secs(if contention { 40 } else { 9 });
        let answer = tx.send(&request.clone().quota(quota), deadline, 8, false);
        if let Some(child) = locked.lock().unwrap().take() {
            quota_process::release(child);
        }
        assert!(matches!(answer, Err(Status { status: 429, .. })));
        quota_process::verify_pause(dir.path(), contention);
        assert_eq!(server.requests().len(), 1);
        assert_eq!(marker.exists(), contention);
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

#[test]
fn metadata_admits_only_reads_and_never_replays_a_definition() {
    let server = FakeServer::start(vec![
        Reply::status(429),
        Reply::status(429),
        Reply::status(200),
    ]);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let tx = ReadSession::new(
        Arc::new(FakeClock::new()),
        ReadTokens::stand_in(move |_, clock, _| {
            observed.fetch_add(1, Relaxed);
            Ok(grant(clock, 300))
        }),
    );
    let url = server.url("/v1/workspaces/w/items/i/getDefinition?format=PBIR");
    let definition = Request::new(Method::Post, &url, Audience::Fabric).bytes(vec![]);
    for rejected in [
        Request::new(Method::Put, &url, Audience::Fabric),
        Request::new(Method::Post, server.url("/other"), Audience::Fabric),
        definition.clone().bytes(vec![0]),
        Request::new(Method::Post, &url, Audience::PowerBi),
    ] {
        assert_eq!(tx.read(&rejected).unwrap_err(), Binding);
    }
    assert_eq!(calls.load(Relaxed), 0);
    assert!(server.requests().is_empty());
    let tmdl = server.url("/v1/workspaces/w/items/i/getDefinition?format=TMDL");
    for request in [
        definition,
        Request::new(Method::Post, &tmdl, Audience::Fabric),
    ] {
        assert_eq!(
            tx.read(&request).unwrap_err(),
            Status {
                status: 429,
                retry_after: None
            }
        );
    }
    tx.read(&Request::new(Method::Head, server.base(), Audience::Fabric))
        .unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, "POST");
    assert!(requests[0].body.is_empty());
    assert_eq!(requests[1].method, "POST");
    assert!(requests[1].target.ends_with("getDefinition?format=TMDL"));
    assert_eq!(requests[2].method, "HEAD");
}

#[test]
fn metadata_retries_only_with_time_and_reports_the_waits() {
    for status in [429, 503] {
        for wait in [20, 21] {
            let server = FakeServer::start(vec![
                Reply::status(status).header("Retry-After", &wait.to_string()),
                Reply::status(200),
            ]);
            let clock = Arc::new(FakeClock::new());
            let tx = session(clock.clone());
            let request = Request::new(Method::Get, server.base(), Audience::Fabric);
            let limit = Duration::from_secs(20);
            let request = if wait == 20 {
                request.bounded(clock.now() + limit, 8)
            } else {
                request.time_limit(limit)
            };
            assert_eq!(
                tx.read(&request).unwrap_err(),
                Status {
                    status,
                    retry_after: Some(Duration::from_secs(wait)),
                }
            );
            assert_eq!(server.requests().len(), 1);
            assert!(clock.sleeps().is_empty());
        }
    }

    let server = FakeServer::start(vec![
        Reply::status(429).header("Retry-After", "7"),
        Reply::status(503)
            .header("Retry-After", "121")
            .bytes(b"not reported"),
        Reply::status(200),
        Reply::status(503),
    ]);
    let clock = Arc::new(FakeClock::new());
    let tx = session(clock.clone());
    let get = Request::new(Method::Get, server.base(), Audience::Fabric);
    let response = tx.read(&get).unwrap();
    assert_eq!(
        clock.sleeps(),
        [Duration::from_secs(7), Duration::from_secs(121)]
    );
    assert_eq!(
        response
            .retries
            .iter()
            .map(|r| (r.status, r.wait_ms, r.retry_after_s))
            .collect::<Vec<_>>(),
        [(Some(429), 7_000, Some(7)), (Some(503), 121_000, Some(121))]
    );
    assert_eq!(response.retries[1].reason, "HTTP 503");
    let nonidempotent = Request::new(Method::Post, server.base(), Audience::Fabric);
    assert_eq!(
        tx.send(&nonidempotent, tx.deadline(), 8, true).unwrap_err(),
        Status {
            status: 503,
            retry_after: None
        }
    );
    assert_eq!(tx.traffic().0, 4);
}

#[test]
fn metadata_retry_budget_is_shared_across_reads_and_statuses() {
    let server = FakeServer::start(
        [500, 501, 505, 502, 200, 504, 200, 503, 200]
            .map(Reply::status)
            .into(),
    );
    let clock = Arc::new(FakeClock::new());
    let tx = session(clock.clone());
    let get = |path| Request::new(Method::Get, server.url(path), Audience::Fabric);
    for (path, status) in [("/one", 500), ("/two", 501), ("/three", 505)] {
        assert!(matches!(tx.read(&get(path)), Err(Status { status: s, .. }) if s == status));
    }
    tx.read(&get("/four")).unwrap();
    tx.read(&get("/five")).unwrap();
    assert!(matches!(
        tx.read(&get("/six")),
        Err(Status { status: 503, .. })
    ));
    assert_eq!(clock.sleeps(), [Duration::from_secs(1); 2]);
    assert_eq!((tx.counts().retries, tx.counts().base), (2, 8));
    assert!(server.requests().iter().map(|r| r.target.as_str()).eq([
        "/one", "/two", "/three", "/four", "/four", "/five", "/five", "/six",
    ]));
}

#[test]
fn metadata_retry_uses_the_default_only_for_absent_headers() {
    for (headers, waits) in [
        (vec![None, None], vec![1, 2]),
        (vec![Some("Fri, 15 Jan 2027 08:00:07 GMT")], vec![7]),
        (vec![Some("8 seconds")], vec![]),
        (vec![Some("+8")], vec![]),
        (vec![Some("8"), Some("8")], vec![]),
    ] {
        let error = Reply::status(503);
        let mut replies = if headers == [None, None] {
            vec![error.clone(), error]
        } else {
            vec![
                headers
                    .iter()
                    .flatten()
                    .fold(error, |reply, value| reply.header("Retry-After", value)),
            ]
        };
        replies.push(Reply::status(200));
        let server = FakeServer::start(replies);
        let clock = Arc::new(FakeClock::new());
        let tx = session(clock.clone());
        let result = tx.read(&Request::new(Method::Get, server.base(), Audience::Fabric));
        assert_eq!(result.is_ok(), !waits.is_empty(), "{headers:?}: {result:?}");
        assert_eq!(
            clock.sleeps(),
            waits
                .iter()
                .copied()
                .map(Duration::from_secs)
                .collect::<Vec<_>>(),
            "{headers:?}",
        );
        assert_eq!(server.requests().len(), 1 + waits.len(), "{headers:?}");
    }
}

#[test]
fn a_direct_connection_refusal_is_a_single_failed_attempt() {
    use ureq::unversioned::{
        resolver::DefaultResolver,
        transport::{ConnectionDetails, Connector},
    };

    #[derive(Debug)]
    struct Reject;
    impl Connector for Reject {
        type Out = ();
        fn connect(
            &self,
            _: &ConnectionDetails,
            _: Option<()>,
        ) -> Result<Option<Self::Out>, ureq::Error> {
            Err(ureq::Error::ConnectionFailed)
        }
    }
    let clock = Arc::new(FakeClock::new());
    let mut tx = session(clock.clone());
    tx.agent = ureq::Agent::with_parts(
        tx.agent.config().clone(),
        Reject,
        DefaultResolver::default(),
    );
    let get = Request::new(Method::Get, "http://127.0.0.1/read", Audience::Fabric);
    assert_eq!(tx.read(&get).unwrap_err(), Transport);
    assert_eq!((tx.counts().base, tx.counts().retries), (1, 0));
    assert!(clock.sleeps().is_empty());
}

#[test]
fn metadata_preserves_only_checked_headers_and_never_follows_a_redirect() {
    let server = FakeServer::start(vec![
        Reply::status(200)
            .header("Retry-After", "7")
            .header("Location", "/checked")
            .header("X-MS-Operation-Id", "operation")
            .header("X-Unused", "discarded"),
        Reply::status(302).header("Location", "{base}/elsewhere"),
        Reply::status(206).bytes(b"[]"),
        Reply::status(200),
    ]);
    let tx = session(Arc::new(FakeClock::new()));
    let request = Request::new(Method::Get, server.base(), Audience::Fabric);
    assert_eq!(
        tx.read(&request.clone().header("Authorization", "caller"))
            .unwrap_err(),
        Binding
    );
    assert!(server.requests().is_empty());
    let answer = tx.read(&request).unwrap();
    for (name, value) in [
        ("retry-after", Some("7")),
        ("location", Some("/checked")),
        ("x-ms-operation-id", Some("operation")),
        ("x-unused", None),
    ] {
        assert_eq!(answer.header(name), value, "{name}");
    }
    for status in [302, 206] {
        assert_eq!(
            tx.read(&request).unwrap_err(),
            Status {
                status,
                retry_after: None
            }
        );
    }
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|sent| sent.target == "/"));
    assert_eq!(
        requests[0].header("authorization"),
        Some(format!("Bearer {TOKEN}").as_str())
    );
}

#[test]
fn metadata_limits_and_timeout_classification() {
    assert_eq!(
        send_failure(&ureq::Error::Timeout(ureq::Timeout::Connect), false),
        Transport
    );
    assert_eq!(
        send_failure(&ureq::Error::Timeout(ureq::Timeout::Global), false),
        Deadline
    );
    assert_eq!(
        send_failure(&ureq::Error::Timeout(ureq::Timeout::Connect), true),
        Deadline
    );
    let server = FakeServer::start(vec![
        Reply::status(200).bytes(b"abc"),
        Reply::stalled_body(b"a"),
    ]);
    let tx = session(Arc::new(FakeClock::new()));
    let request = Request::new(Method::Get, server.base(), Audience::Fabric);
    assert_eq!(
        tx.read(&request.clone().bounded(tx.deadline(), 2))
            .unwrap_err(),
        Incomplete
    );
    assert_eq!(tx.traffic(), (1, 2));
    assert_eq!(
        tx.read(&request.time_limit(Duration::from_secs(9)))
            .unwrap_err(),
        Deadline
    );
    assert_eq!(tx.traffic(), (2, 3));
}

#[cfg(not(windows))]
#[test]
fn metadata_without_a_platform_lookup_never_sends() {
    let server = FakeServer::start(vec![Reply::status(200)]);
    let tx = ReadSession::start();
    let request = Request::new(Method::Get, server.base(), Audience::Fabric);
    assert_eq!(tx.read(&request).unwrap_err(), ReadFailure::NoCli);
    assert_eq!(tx.traffic().0, 0);
    assert!(server.requests().is_empty());
}
