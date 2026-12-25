use std::cell::Cell;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use super::*;
use crate::http::{Clock, Method};
use crate::testing::{FakeClock, FakeServer, Reply};
use crate::{AccessToken, Error, FabricClient, PowerBiClient, TokenProvider};

mod definitions;

#[test]
fn readiness_preserves_known_failure_kind_past_deadline() {
    let clock = Arc::new(FakeClock::new());
    let session = Test::session(clock.clone());
    clock.sleep(Duration::from_secs(240));
    for (failure, cause) in [
        (
            ReadFailure::Status {
                status: 503,
                retry_after: None,
            },
            Cause::Status(503),
        ),
        (
            ReadFailure::Status {
                status: 403,
                retry_after: None,
            },
            Cause::Status(403),
        ),
        (ReadFailure::NoCli, Cause::NoCli),
        (ReadFailure::TokenBusy, Cause::Evidence),
    ] {
        assert_eq!(
            ready_response(&session, Err(failure)).unwrap_err().cause,
            cause,
            "known failure precedes the final clock check"
        );
    }
}

const W: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
const R: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
const M: &str = "cccccccc-cccc-cccc-cccc-cccccccccccc";
const E: &str = "dddddddd-dddd-dddd-dddd-dddddddddddd";
const START: &str = "2026-01-02T03:04:05.123Z";
const END: &str = "2026-01-02T03:04:06Z";

#[derive(Default)]
struct Tokens(Mutex<Vec<Audience>>);

impl TokenProvider for Tokens {
    fn token(&self, audience: Audience) -> Result<AccessToken, Error> {
        self.0.lock().unwrap().push(audience);
        Ok(AccessToken::new(match audience {
            Audience::Fabric => "fabric-test",
            Audience::PowerBi => "powerbi-test",
            _ => panic!("unexpected audience"),
        }))
    }
}

struct TestToken<F>(F);

impl<F: Fn() -> Result<AccessToken, Error> + Send + Sync> TokenProvider for TestToken<F> {
    fn token(&self, _: Audience) -> Result<AccessToken, Error> {
        (self.0)()
    }
}

struct Test {
    server: FakeServer,
    tokens: Arc<Tokens>,
    http: HttpClient,
    fabric: FabricClient,
    pbi: PowerBiClient,
    deadline: Instant,
}

impl Test {
    fn session(clock: Arc<dyn Clock>) -> ReadSession {
        use crate::auth::readiness::{Grant, ReadTokens};
        let tokens = ReadTokens::stand_in(|audience, clock, _| {
            let token = Tokens::default().token(audience).unwrap();
            Ok(Grant {
                token,
                expires: clock.wall() + Duration::from_secs(300),
            })
        });
        ReadSession::with_test_tokens(clock, tokens)
    }

    fn new(replies: Vec<Reply>) -> Self {
        Self::with_clock(replies, Arc::new(FakeClock::new()))
    }

    fn with_clock(replies: Vec<Reply>, clock: Arc<dyn Clock>) -> Self {
        let server = FakeServer::start(replies);
        let tokens = Arc::new(Tokens::default());
        let deadline = clock.now() + Duration::from_secs(8);
        let http = HttpClient::new(tokens.clone()).with_clock(clock);
        let fabric = FabricClient::with_base_url(http.clone(), server.base());
        let pbi = PowerBiClient::with_base_url(http.clone(), &server.url("/v1.0/myorg"));
        Self {
            server,
            tokens,
            http,
            fabric,
            pbi,
            deadline,
        }
    }

    fn transcript(&self, expected: &[(&str, Audience)]) {
        let requests = self.server.requests_at_least(expected.len());
        assert_eq!(requests.len(), expected.len());
        assert_eq!(
            *self.tokens.0.lock().unwrap(),
            expected.iter().map(|e| e.1).collect::<Vec<_>>()
        );
        for (request, (path, audience)) in requests.iter().zip(expected) {
            let token = if *audience == Audience::Fabric {
                "Bearer fabric-test"
            } else {
                "Bearer powerbi-test"
            };
            assert_eq!(request.method, "GET");
            assert_eq!(request.target, *path);
            assert_eq!(request.header("authorization"), Some(token));
            assert!(request.body.is_empty());
            println!("GET {path} {audience:?}, no body");
        }
    }
}

fn target() -> Target {
    Target::parse(
        &W.to_ascii_uppercase(),
        &R.to_ascii_uppercase(),
        &M.to_ascii_uppercase(),
    )
    .unwrap()
}

fn report_item(id: &str, kind: &str) -> Value {
    json!({"workspaceId": W.to_ascii_uppercase(), "id": id, "type": kind,
           "displayName": "Toy", "description": "Invented item"})
}

fn report() -> Value {
    json!({"id":R, "datasetId":M.to_ascii_uppercase(), "format":"PBIR", "name":"Toy",
           "webUrl":"https://example.invalid/report", "embedUrl":"https://example.invalid/embed"})
}

fn dataset() -> Value {
    json!({"id":M, "queryScaleOutSettings":{"maxReadOnlyReplicas":0},
            "isEffectiveIdentityRequired":false, "isEffectiveIdentityRolesRequired":false,
            "name":"Toy", "webUrl":"https://example.invalid/model", "isRefreshable":true,
            "isOnPremGatewayRequired":false, "configuredBy":"invented@example.invalid"})
}

fn history() -> Value {
    json!({"value":[{"requestId":E.to_ascii_uppercase(), "status":"Completed", "refreshType":"ViaApi",
                     "startTime":START, "endTime":END}]})
}

fn ok(value: Value) -> Reply {
    Reply::status(200).json(&value.to_string())
}

#[rustfmt::skip]
const READS: [(&str, Audience); 5] = [
    ("/v1/workspaces/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/items/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", Audience::Fabric),
    ("/v1/workspaces/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/items/cccccccc-cccc-cccc-cccc-cccccccccccc", Audience::Fabric),
    ("/v1.0/myorg/groups/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/reports/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", Audience::PowerBi),
    ("/v1.0/myorg/groups/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/datasets/cccccccc-cccc-cccc-cccc-cccccccccccc", Audience::PowerBi),
    ("/v1.0/myorg/groups/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/datasets/cccccccc-cccc-cccc-cccc-cccccccccccc/refreshes", Audience::PowerBi),
];

#[test]
fn malformed_selectors_do_not_acquire_tokens_or_send() {
    for bad in [
        "not-a-guid",
        "00000000-0000-0000-0000-000000000000",
        &format!("{{{W}}}"),
        &format!(" {W}"),
        &format!("{W}/.."),
        &W.replace('-', ""),
        "%2e%2e",
        "\\",
        "..",
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaé",
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaa/../",
        "aaaaaaaa/aaaa/aaaa/aaaa/aaaaaaaaaaaa",
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaag",
        "aaaaaaa-aaaaa-aaaa-aaaa-aaaaaaaaaaaa",
        &format!("{W}0"),
    ] {
        for i in 0..3 {
            let t = Test::new(vec![Reply::status(403)]);
            let mut ids = [W, R, M];
            ids[i] = bad;
            let selected = Target::parse(ids[0], ids[1], ids[2]);
            if let Ok(ref selected) = selected {
                let _ = t.fabric.check_item(selected, ItemKind::Report, t.deadline);
            }
            t.transcript(&[]);
            assert!(
                matches!(selected, Err(error) if error == RevisionMismatch::new(Cause::Evidence)),
                "selector {i}: {bad}"
            );
        }
    }
}

#[test]
fn expired_metadata_read_does_not_acquire_a_token() {
    let t = Test::new(vec![ok(report())]);
    let expired = t.deadline - Duration::from_secs(8);
    assert_eq!(
        t.pbi.check_report(&target(), expired),
        Err(mismatch(2, Cause::Deadline))
    );
    t.transcript(&[]);
}

struct ExpiringClock {
    start: Instant,
    ticks: AtomicUsize,
    expires_at: usize,
}

impl Clock for ExpiringClock {
    fn now(&self) -> Instant {
        self.start
            + if self.ticks.fetch_add(1, Ordering::Relaxed) < self.expires_at {
                Duration::ZERO
            } else {
                Duration::from_secs(8)
            }
    }

    fn sleep(&self, _: Duration) {
        panic!("no retry expected")
    }

    fn wall(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }
}

struct SessionCutoff {
    start: Instant,
    ticks: AtomicUsize,
    cutoff: usize,
    final_bytes: OnceLock<(Weak<ReadSession>, u64)>,
}

thread_local! { static DECODED: Cell<bool> = const { Cell::new(false) }; }

impl SessionCutoff {
    fn new(cutoff: usize) -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            ticks: AtomicUsize::new(0),
            cutoff,
            final_bytes: OnceLock::new(),
        })
    }
}

impl Clock for SessionCutoff {
    fn now(&self) -> Instant {
        let count = self.final_bytes.get().is_none_or(|(session, bytes)| {
            session.upgrade().is_some_and(|s| s.traffic().1 == *bytes)
        });
        if DECODED.get() || (count && self.ticks.fetch_add(1, Ordering::Relaxed) >= self.cutoff) {
            return self.start + Duration::from_secs(240);
        }
        self.start
    }

    fn sleep(&self, _: Duration) {
        panic!("no retry expected")
    }
}

#[test]
fn session_rejects_a_complete_reply_at_the_acceptance_boundary() {
    for (follow, path, body) in [
        (false, READS[2].0, report()),
        (
            true,
            "/v1/operations/dddddddd-dddd-dddd-dddd-dddddddddddd/result",
            definitions::envelope(ItemKind::Report),
        ),
    ] {
        let server = FakeServer::start(vec![ok(body.clone()), ok(body.clone())]);
        let timely = Test::session(SessionCutoff::new(usize::MAX));
        // After the final bytes: next read, EOF, transport acceptance, telemetry, then
        // the reader's own acceptance. Tick zero was spent constructing the session.
        let clock = SessionCutoff::new(5);
        let late = Arc::new(Test::session(clock.clone()));
        let bound = (Arc::downgrade(&late), body.to_string().len() as u64);
        assert!(clock.final_bytes.set(bound).is_ok());
        let response = |session| {
            if follow {
                ready_follow(session, server.url(path))
            } else {
                ready_read(session, Method::Get, Audience::PowerBi, server.url(path))
            }
        };
        assert_eq!(
            response(&timely).unwrap().json::<Value>("test").unwrap(),
            body
        );
        assert_eq!(
            response(&late).map(|reply| reply.json::<Value>("test").unwrap()),
            Err(RevisionMismatch::new(Cause::Deadline)),
            "complete reply for {path}"
        );
        assert_eq!(clock.ticks.load(Ordering::Relaxed), 6);
    }
}

#[test]
fn session_rejects_a_successful_decode_after_its_deadline() {
    #[derive(Debug, PartialEq)]
    struct Probe;
    impl<'de> serde::Deserialize<'de> for Probe {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            <Value as serde::Deserialize>::deserialize(d)?;
            DECODED.set(true);
            Ok(Self)
        }
    }
    let server = FakeServer::start(vec![ok(report())]);
    let session = Test::session(SessionCutoff::new(usize::MAX));
    let url = server.url(READS[2].0);
    let reply = ready_read(&session, Method::Get, Audience::PowerBi, url).unwrap();
    let result = ready_decode::<Probe>(&session, &reply);
    assert!(DECODED.replace(false));
    assert_eq!(result, Err(RevisionMismatch::new(Cause::Deadline)));
}

#[test]
fn session_report_requires_an_object_even_if_the_array_deserializes() {
    let positional = ok(json!([R, M, "PBIR"]));
    let t = Test::new(vec![positional.clone(), positional]);
    assert_eq!(t.pbi.check_report(&target(), t.deadline), Ok(()));
    let session = Test::session(Arc::new(FakeClock::new()));
    assert_eq!(
        t.pbi.readiness_report(&session, &target()),
        Err(mismatch(2, Cause::InvalidReply))
    );
}

#[test]
fn metadata_deadline_is_rechecked_after_receive_decode_and_history_validation() {
    // Tick 0 sets the deadline; receive, decode and history completion observe ticks 7–9.
    for (tick, read) in [(7, 2), (8, 2), (9, 4)] {
        let clock = Arc::new(ExpiringClock {
            start: Instant::now(),
            ticks: AtomicUsize::new(0),
            expires_at: tick,
        });
        let t = Test::with_clock(
            vec![ok(if read == 4 { history() } else { report() })],
            clock.clone(),
        );
        let result = if tick == 7 {
            request(
                &t.http,
                Audience::PowerBi,
                t.server.url(READS[read].0),
                t.deadline,
            )
            .map(|_| ())
        } else {
            check(&t, read, t.deadline)
        };
        let expected = if tick == 7 {
            RevisionMismatch::new(Cause::Deadline)
        } else {
            mismatch(read, Cause::Deadline)
        };
        assert_eq!(result, Err(expected), "deadline at tick {tick}");
        assert_eq!(clock.ticks.load(Ordering::Relaxed), tick + 1);
        t.transcript(&READS[read..=read]);
    }
}

#[test]
fn bounded_metadata_holds_for_timeout_cut_body_and_size() {
    let budget = Duration::from_secs(60);
    let clock = Arc::new(FakeClock::new());
    let deadline = clock.now() + budget;
    let token_clock = clock.clone();
    let unused = FakeServer::start(vec![ok(report())]);
    let http = HttpClient::new(Arc::new(TestToken(move || {
        token_clock.sleep(budget);
        Ok(AccessToken::new("unused"))
    })))
    .with_clock(clock.clone());
    let pbi = PowerBiClient::with_base_url(http, unused.base());
    assert_eq!(
        pbi.check_report(&target(), deadline),
        Err(mismatch(2, Cause::Deadline))
    );
    assert!(unused.requests().is_empty());

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let http = HttpClient::new(Arc::new(Tokens::default())).with_clock(clock.clone());
    let pbi =
        PowerBiClient::with_base_url(http, &format!("http://{}", listener.local_addr().unwrap()));
    let cut = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
        let body = report().to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len() + 1
        )
        .unwrap();
    });
    assert_eq!(
        pbi.check_report(&target(), clock.now() + budget),
        Err(mismatch(2, Cause::IncompleteBody))
    );
    cut.join().unwrap();

    let mut body = report().to_string().into_bytes();
    body.resize(16 * 1024 * 1024 + 1, b' ');
    hold(
        2,
        Reply::status(200).bytes(&body),
        "over 16 MiB",
        Cause::IncompleteBody,
    );
}

#[test]
fn metadata_token_and_transport_failures_keep_distinct_causes() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let clock = Arc::new(FakeClock::new());
    let denied = Arc::new(TestToken(|| {
        Err(Error::Token {
            audience: "invented audience".to_owned(),
            message: "invented credential failure".to_owned(),
        })
    }));
    for (tokens, cause) in [
        (denied as Arc<dyn TokenProvider>, Cause::Token),
        (Arc::new(Tokens::default()), Cause::Transport),
    ] {
        let http = HttpClient::new(tokens).with_clock(clock.clone());
        let http = http.with_retry(crate::http::RetryPolicy {
            max_retries: 0,
            ..Default::default()
        });
        let pbi = PowerBiClient::with_base_url(http, &base);
        assert_eq!(
            pbi.check_report(&target(), clock.now() + Duration::from_secs(60)),
            Err(mismatch(2, cause)),
        );
    }
}

#[test]
fn reads_pin_wire_and_retain_unfinished_history_without_order_assumptions() {
    let mut refresh = history();
    refresh["value"].as_array_mut().unwrap().insert(
        0,
        json!({"requestId":R, "status":"Unknown", "startTime":"2026-01-02T03:04:07+00:00", "endTime":""}),
    );
    let rows = refresh["value"].as_array_mut().unwrap();
    for i in 1..=9 {
        let mut row = rows[1].clone();
        row["requestId"] = json!(format!("00000000-0000-0000-0000-{i:012x}"));
        if i == 1 {
            row["status"] = json!("Cancelled");
            row.as_object_mut().unwrap().remove("endTime");
        }
        rows.push(row);
    }
    let t = Test::new(vec![
        ok(report_item(&R.to_ascii_uppercase(), "Report")),
        ok(report_item(&M.to_ascii_uppercase(), "SemanticModel")),
        ok(report()),
        ok(dataset()),
        ok(refresh),
    ]);
    let ids = target();
    t.fabric
        .check_item(&ids, ItemKind::Report, t.deadline)
        .unwrap();
    t.fabric
        .check_item(&ids, ItemKind::SemanticModel, t.deadline)
        .unwrap();
    t.pbi.check_report(&ids, t.deadline).unwrap();
    t.pbi.check_dataset(&ids, t.deadline).unwrap();
    let history = t.pbi.refresh_history(&ids, t.deadline).unwrap();
    assert_eq!(history.len(), 11);
    assert_eq!(history[0].status, "Unknown");
    assert!(history[0].end.is_none());
    assert_eq!(history[1].request_id.as_str(), E);
    assert_eq!(history[1].start.to_string(), START);
    assert_eq!(history[1].end.unwrap().to_string(), END);
    assert_eq!(history[2].status, "Cancelled");
    assert!(history[2].end.is_none());
    t.transcript(&READS);
}

fn check(t: &Test, read: usize, deadline: Instant) -> Result<(), RevisionMismatch> {
    let ids = target();
    match read {
        0 => t.fabric.check_item(&ids, ItemKind::Report, deadline),
        1 => t.fabric.check_item(&ids, ItemKind::SemanticModel, deadline),
        2 => t.pbi.check_report(&ids, deadline),
        3 => t.pbi.check_dataset(&ids, deadline),
        _ => t.pbi.refresh_history(&ids, deadline).map(|_| ()),
    }
}

fn mismatch(read: usize, cause: Cause) -> RevisionMismatch {
    RevisionMismatch {
        read: Some(
            [
                "Fabric report item",
                "Fabric semantic model item",
                "report metadata",
                "dataset metadata",
                "refresh history",
            ][read],
        ),
        cause,
    }
}

fn hold(read: usize, reply: Reply, case: &str, cause: Cause) {
    let t = Test::new(vec![reply.clone()]);
    let error = check(&t, read, t.deadline).expect_err(case);
    assert_eq!(error, mismatch(read, cause), "{case}");
    assert_eq!(error.to_string(), "revisionMismatch", "{case}");
    t.transcript(&READS[read..=read]);
    let attempts = 1 + crate::http::RetryPolicy::default().max_retries as usize;
    let t = Test::new(vec![reply; attempts]);
    let session = Test::session(Arc::new(FakeClock::new()));
    let ids = target();
    let result = match read {
        0 => t.fabric.readiness_item(&session, &ids, ItemKind::Report),
        1 => t
            .fabric
            .readiness_item(&session, &ids, ItemKind::SemanticModel),
        2 => t.pbi.readiness_report(&session, &ids),
        3 => t.pbi.readiness_dataset(&session, &ids),
        _ => t.pbi.readiness_history(&session, &ids).map(|_| ()),
    };
    assert_eq!(result, Err(mismatch(read, cause)), "session: {case}");
}

#[test]
fn absent_wrong_or_refused_metadata_is_revision_mismatch() {
    use Cause::{Evidence, InvalidReply};

    type FieldCase = (&'static str, Value, Cause);
    #[rustfmt::skip]
    let cases: [(Value, &[FieldCase]); 5] = [
        (report_item(R, "Report"), &[
            ("/workspaceId", json!(null), Evidence), ("/workspaceId", json!("bad"), Evidence),
            ("/workspaceId", json!(M), Evidence), ("/id", json!("bad"), Evidence),
            ("/id", json!(M), Evidence), ("/type", json!("SemanticModel"), Evidence),
        ]),
        (report_item(M, "SemanticModel"), &[
            ("/workspaceId", json!(null), Evidence), ("/id", json!("bad"), Evidence),
            ("/id", json!(R), Evidence), ("/type", json!("Report"), Evidence),
        ]),
        (report(), &[
            ("/id", json!("bad"), Evidence), ("/id", json!(W), Evidence),
            ("/datasetId", json!("bad"), Evidence), ("/datasetId", json!(R), Evidence),
            ("/datasetId", json!(null), InvalidReply), ("/format", json!("PBIRLegacy"), Evidence),
            ("/format", json!("Unknown"), Evidence), ("/format", json!(null), InvalidReply),
        ]),
        (dataset(), &[
            ("/id", json!("bad"), Evidence), ("/id", json!(W), Evidence),
            ("/queryScaleOutSettings", json!(null), InvalidReply),
            ("/queryScaleOutSettings/maxReadOnlyReplicas", json!(null), InvalidReply),
            ("/queryScaleOutSettings/maxReadOnlyReplicas", json!(-1), Evidence),
            ("/queryScaleOutSettings/maxReadOnlyReplicas", json!(1), Evidence),
            ("/queryScaleOutSettings/maxReadOnlyReplicas", json!(0.0), InvalidReply),
            ("/isEffectiveIdentityRequired", json!(true), Evidence),
            ("/isEffectiveIdentityRequired", json!(null), InvalidReply),
            ("/isEffectiveIdentityRolesRequired", json!(true), Evidence),
            ("/isEffectiveIdentityRolesRequired", json!(null), InvalidReply),
        ]),
        (history(), &[
            ("/value", json!([]), Evidence), ("/value", json!({}), InvalidReply),
            ("/value/0/requestId", json!("bad"), Evidence), ("/value/0/status", json!(null), InvalidReply),
            ("/value/0/startTime", json!(null), InvalidReply), ("/value/0/status", json!("  "), Evidence),
            ("/value/0/startTime", json!("2026-02-31T03:04:05Z"), Evidence),
            ("/value/0/startTime", json!("2026-01-02T03:04:05+01:00"), Evidence),
            ("/value/0/endTime", json!(null), Evidence),
            ("/value/0/endTime", json!("2026-01-01T00:00:00Z"), Evidence),
        ]),
    ];
    for (read, (valid, changes)) in cases.into_iter().enumerate() {
        for status in [206, 401, 403, 404, 429, 503] {
            hold(
                read,
                Reply::status(status)
                    .header("Retry-After", "30")
                    .json(&valid.to_string()),
                &format!("HTTP {status} with complete fields"),
                Cause::Status(status),
            );
        }
        hold(
            read,
            Reply::status(200).json("{"),
            "malformed JSON",
            InvalidReply,
        );
        hold(read, ok(json!({})), "limited", InvalidReply);
        for &(field, ref changed, cause) in changes {
            let mut bad = valid.clone();
            if changed.is_null() {
                *bad.pointer_mut(field).unwrap() = Value::Null;
                hold(read, ok(bad.clone()), &format!("{field} = null"), cause);
                let (parent, key) = field.rsplit_once('/').unwrap();
                bad.pointer_mut(parent)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(key);
                hold(read, ok(bad), &format!("{field} missing"), cause);
            } else {
                *bad.pointer_mut(field).unwrap() = changed.clone();
                hold(read, ok(bad), &format!("{field} = {changed}"), cause);
            }
        }
    }
    for status in ["Failed", "Disabled"] {
        let mut reply = history();
        reply["value"][0]["status"] = json!(status);
        reply["value"][0]["endTime"] = json!("");
        hold(
            4,
            ok(reply),
            &format!("{status} without a usable end time"),
            Evidence,
        );
    }
}
