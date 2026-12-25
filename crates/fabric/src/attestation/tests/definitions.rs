use super::*;

const REPORT: &str = "/v1/workspaces/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/items/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb/getDefinition?format=PBIR";
const MODEL: &str = "/v1/workspaces/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/items/cccccccc-cccc-cccc-cccc-cccccccccccc/getDefinition?format=TMDL";
const STATE: &str = "/v1/operations/dddddddd-dddd-dddd-dddd-dddddddddddd";
const RESULT: &str = "/v1/operations/dddddddd-dddd-dddd-dddd-dddddddddddd/result";
const WORKSPACE: &str = "/v1/workspaces/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";

#[test]
fn paired_reads_check_every_input_before_using_the_definitions() {
    let replies = || {
        [
            ok(json!({"id":W,"displayName":"Workspace Toy"})),
            ok(report_item(R, "Report")),
            ok(report_item(M, "SemanticModel")),
            ok(report()),
            ok(envelope(ItemKind::Report)),
            ok(envelope(ItemKind::SemanticModel)),
        ]
    };
    let clock = |expires_at| {
        Arc::new(ExpiringClock {
            start: Instant::now(),
            ticks: AtomicUsize::new(0),
            expires_at,
        })
    };
    let t = Test::new(replies().into());
    let pair = |t: &Test, pbi: &PowerBiClient| {
        t.fabric
            .read_definition_pair(pbi, &target(), t.deadline, |r, m, w, n| {
                assert_eq!(
                    (r.parts[0].path.as_str(), m.parts[0].path.as_str(), w, n),
                    (
                        "definition.pbir",
                        "definition.pbism",
                        "Workspace Toy",
                        "Toy"
                    )
                );
                Ok(())
            })
    };
    pair(&t, &t.pbi).unwrap();
    let expected = [
        (WORKSPACE, Audience::Fabric),
        READS[0],
        READS[1],
        READS[2],
        (REPORT, Audience::Fabric),
        (MODEL, Audience::Fabric),
    ];
    assert_eq!(*t.tokens.0.lock().unwrap(), expected.map(|(_, a)| a));
    let sent = t.server.requests_at_least(6);
    assert_eq!(sent.len(), expected.len());
    for (i, (wire, (path, a))) in sent.iter().zip(expected).enumerate() {
        let method = if i < 4 { "GET" } else { "POST" };
        assert_eq!((wire.method.as_str(), wire.target.as_str()), (method, path));
        assert_eq!(
            wire.header("authorization"),
            Some(if a == Audience::Fabric {
                "Bearer fabric-test"
            } else {
                "Bearer powerbi-test"
            })
        );
        assert!(wire.body.is_empty());
        println!("{method} {path} {a:?}, no body");
    }
    let shared = Arc::new(FakeClock::new());
    let t = Test::with_clock(replies().into(), shared.clone());
    for http in [
        HttpClient::new(Arc::new(Tokens::default())).with_clock(shared),
        t.http.clone().with_clock(Arc::new(FakeClock::new())),
    ] {
        let foreign = PowerBiClient::with_base_url(http, &t.server.url("/v1.0/myorg"));
        assert_eq!(pair(&t, &foreign).unwrap_err().cause, Cause::Evidence);
        t.transcript(&[]);
    }
    #[rustfmt::skip]
    let bad = [
        (0, ok(json!({"id":M,"displayName":"Workspace Toy"}))), (0, ok(json!({"id":W,"displayName":" "}))),
        (0, Reply::status(403)), (1, ok(report_item(M, "Report"))),
        (2, ok(report_item(R, "SemanticModel"))), (2, ok(report_item(M, "Report"))),
        (2, ok(json!({"workspaceId":M,"id":M,"type":"SemanticModel","displayName":"Toy"}))),
        (2, ok(json!({"workspaceId":W,"id":M,"type":"SemanticModel","displayName":" "}))),
        (3, ok(json!({"id":R,"datasetId":R,"format":"PBIR"}))),
        (4, Reply::status(403)), (5, Reply::status(403)),
    ];
    for (i, response) in bad {
        let mut wire = replies();
        wire[i] = response;
        let t = Test::new(wire.clone().into());
        assert!(pair(&t, &t.pbi).is_err());
        assert_eq!(t.tokens.0.lock().unwrap().len(), i + 1);
        let t = Test::new(wire.into());
        let session = Test::session(Arc::new(FakeClock::new()));
        assert!(
            t.fabric
                .readiness_definition_pair(&t.pbi, &session, &target(), |_, _, _, _| Ok(()))
                .is_err()
        );
        assert_eq!(t.server.requests_at_least(i + 1).len(), i + 1);
    }
    // One setup read, eight ticks per metadata read, nine per definition.
    let t = Test::with_clock(replies().into(), clock(51));
    assert_eq!(
        t.fabric
            .read_definition_pair::<()>(&t.pbi, &target(), t.deadline, |_, _, _, _| panic!(
                "late matcher"
            ))
            .unwrap_err()
            .cause,
        Cause::Deadline
    );
    let clock = Arc::new(FakeClock::new());
    let t = Test::with_clock(replies().into(), clock.clone());
    assert_eq!(
        t.fabric
            .read_definition_pair(&t.pbi, &target(), t.deadline, |_, _, _, _| {
                clock.sleep(Duration::from_secs(8));
                Ok(())
            })
            .unwrap_err()
            .cause,
        Cause::Deadline
    );
}

pub(super) fn envelope(kind: ItemKind) -> Value {
    #[rustfmt::skip]
    let paths = match kind {
        ItemKind::Report => ["definition.pbir", "definition/report.json", "definition/version.json", "definition/pages/pages.json"],
        ItemKind::SemanticModel => ["definition.pbism", "definition/model.tmdl", "definition/database.tmdl", "definition/tables/Toy.tmdl"],
    };
    json!({"definition":{"parts":paths.map(|path|json!({"path":path,"payloadType":"InlineBase64","payload":"e30="}))}})
}

fn trace(t: &Test, post: &str, paths: &[&str]) {
    let tokens = t.tokens.0.lock().unwrap();
    assert_eq!(tokens.as_slice(), vec![Audience::Fabric; 1 + paths.len()]);
    let sent = t.server.requests_at_least(tokens.len());
    assert_eq!(sent.len(), tokens.len());
    for (i, (wire, path)) in sent
        .iter()
        .zip(std::iter::once(post).chain(paths.iter().copied()))
        .enumerate()
    {
        let method = if i == 0 { "POST" } else { "GET" };
        assert_eq!(wire.method, method);
        assert_eq!(wire.target, path);
        assert_eq!(wire.header("authorization"), Some("Bearer fabric-test"));
        assert!(wire.body.is_empty());
        if i == 0 {
            assert_eq!(wire.header("content-length"), Some("0"));
        }
        println!("{method} {path} Fabric, no body");
    }
}

fn accept() -> Reply {
    Reply::status(202).header("x-ms-operation-id", E)
}

fn state(status: &str) -> Reply {
    ok(json!({"status":status}))
}

const OTHER_OP: &str = "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee";
const OTHER_STATE: &str = "/v1/operations/eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee";
const OTHER_RESULT: &str = "/v1/operations/eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee/result";

struct PairRun {
    result: Result<(String, String), RevisionMismatch>,
    definitions: Vec<(String, u64)>,
    waits: Vec<Duration>,
}

fn readiness_pair<const N: usize>(posts: [Reply; 2], followups: [Reply; N]) -> PairRun {
    let clock = Arc::new(FakeClock::new());
    let start = clock.now();
    let trace = Arc::new(Mutex::new(Vec::new()));
    let mut replies = [
        ok(json!({"id":W,"displayName":"Workspace Toy"})),
        ok(report_item(R, "Report")),
        ok(json!({"workspaceId":W,"id":M,"type":"SemanticModel","displayName":"Toy Model"})),
        ok(report()),
    ]
    .into_iter()
    .chain(posts)
    .chain(followups);
    let server = FakeServer::handle({
        let clock = clock.clone();
        let trace = trace.clone();
        move |request| {
            if request.method == "POST" || request.target.starts_with("/v1/operations/") {
                trace
                    .lock()
                    .unwrap()
                    .push((request.target.clone(), (clock.now() - start).as_secs()));
            }
            replies.next().unwrap_or_else(|| Reply::status(599))
        }
    });
    let http = HttpClient::new(Arc::new(Tokens::default()));
    let fabric = FabricClient::with_base_url(http.clone(), server.base());
    let pbi = PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg"));
    let session = Test::session(clock.clone());
    let result =
        fabric.readiness_definition_pair(&pbi, &session, &target(), |_, _, workspace, model| {
            Ok((workspace.to_owned(), model.to_owned()))
        });
    PairRun {
        result,
        definitions: std::mem::take(&mut *trace.lock().unwrap()),
        waits: clock.sleeps(),
    }
}

#[test]
fn readiness_pair_passes_expanded_names_and_accepts_a_date_only_state() {
    let post = |id, path| {
        Reply::status(202)
            .header("x-ms-operation-id", id)
            .header("location", &format!("http://regional.invalid:81{path}"))
            .header("retry-after", "20")
    };
    let done = || {
        ok(json!({"status":"Succeeded", "percentComplete":100,
            "createdTimeUtc":START, "lastUpdatedTimeUtc":END}))
        .header("date", "Fri, 15 Jan 2027 08:00:20 GMT")
    };
    let run = readiness_pair(
        [post(E, STATE).bytes(b"null"), post(OTHER_OP, OTHER_STATE)],
        [
            done(),
            ok(envelope(ItemKind::Report)),
            done(),
            ok(envelope(ItemKind::SemanticModel)),
        ],
    );
    assert_eq!(
        run.result,
        Ok(("Workspace Toy".into(), "Toy Model".into())),
        "the matcher must receive the checked display names after both state replies"
    );
    let paths = [REPORT, MODEL, STATE, RESULT, OTHER_STATE, OTHER_RESULT];
    let times = [0, 0, 20, 20, 20, 20];
    let expected: Vec<_> = std::iter::zip(paths.map(str::to_owned), times).collect();
    assert_eq!(run.definitions, expected);
}

#[test]
fn readiness_operation_retry_after_defaults_floors_and_rejects() {
    for (headers, delay, cause) in [
        (&[][..], 3, None),
        (&["0"][..], 1, None),
        (&["Fri, 15 Jan 2027 08:00:04 GMT"][..], 4, None),
        (&["Fri, 15 Jan 2027 07:59:59 GMT"][..], 1, None),
        (&["invalid"][..], 0, Some(Cause::InvalidReply)),
        (&["5", "7"][..], 0, Some(Cause::Evidence)),
    ] {
        let accepted = headers
            .iter()
            .fold(accept(), |reply, value| reply.header("Retry-After", value));
        let run = readiness_pair(
            [accepted, ok(envelope(ItemKind::SemanticModel))],
            [state("Succeeded"), ok(envelope(ItemKind::Report))],
        );
        assert_eq!(
            run.result.err().map(|error| error.cause),
            cause,
            "{headers:?}"
        );
        let mut expected = vec![(REPORT.to_owned(), 0)];
        if cause.is_none() {
            expected.extend(
                [(MODEL, 0), (STATE, delay), (RESULT, delay)].map(|(p, t)| (p.to_owned(), t)),
            );
        }
        assert_eq!(run.definitions, expected, "{headers:?}");
        assert_eq!(
            run.waits,
            (delay > 0).then(|| Duration::from_secs(delay)).as_slice(),
            "{headers:?}"
        );
    }
}

#[test]
fn readiness_pair_waits_for_both_and_then_only_the_pending_operation() {
    let run = readiness_pair(
        [
            accept().header("retry-after", "30"),
            Reply::status(202)
                .header("x-ms-operation-id", OTHER_OP)
                .header("retry-after", "10"),
        ],
        [
            state("Succeeded"),
            ok(envelope(ItemKind::Report)),
            state("Running").header("retry-after", "7"),
            state("Succeeded"),
            ok(envelope(ItemKind::SemanticModel)),
        ],
    );
    run.result.unwrap();
    assert_eq!(
        run.definitions,
        [
            (REPORT, 0),
            (MODEL, 0),
            (STATE, 30),
            (RESULT, 30),
            (OTHER_STATE, 30),
            (OTHER_STATE, 37),
            (OTHER_RESULT, 37),
        ]
        .map(|(path, at)| (path.to_owned(), at)),
        "definition request times on the session clock"
    );
    assert_eq!(run.waits, [30, 7].map(Duration::from_secs));
}

#[test]
fn readiness_pair_polls_only_the_accepted_side_when_other_is_synchronous() {
    let pending = || accept().header("retry-after", "5");
    let report = || ok(envelope(ItemKind::Report));
    let model = || ok(envelope(ItemKind::SemanticModel));
    for (immediate, posts, reply) in [
        ("report", [report(), pending()], model()),
        ("model", [pending(), model()], report()),
    ] {
        let run = readiness_pair(posts, [state("Succeeded"), reply]);
        run.result
            .unwrap_or_else(|error| panic!("{immediate} synchronous: {error:?}"));
        assert_eq!(
            run.definitions,
            [(REPORT, 0), (MODEL, 0), (STATE, 5), (RESULT, 5)]
                .map(|(path, at)| (path.to_owned(), at)),
            "{immediate} synchronous"
        );
        assert_eq!(
            run.waits,
            [Duration::from_secs(5)],
            "{immediate} synchronous"
        );
    }
}

#[test]
fn readiness_pair_refuses_duplicate_operations_before_wait_or_followup() {
    let run = readiness_pair(
        [accept(), accept()],
        [
            state("Succeeded"),
            ok(envelope(ItemKind::Report)),
            state("Succeeded"),
            ok(envelope(ItemKind::SemanticModel)),
        ],
    );
    assert_eq!(
        run.result
            .expect_err("the duplicate operation was accepted")
            .cause,
        Cause::Evidence
    );
    assert_eq!(
        run.definitions,
        [(REPORT.to_owned(), 0), (MODEL.to_owned(), 0)]
    );
    assert!(run.waits.is_empty());
}

#[test]
fn a_definition_pair_refuses_a_session_with_an_unanswered_request() {
    let t = Test::new(vec![
        Reply::status(0),
        ok(json!({"id":W,"displayName":"Workspace Toy"})),
        ok(report_item(R, "Report")),
        ok(report_item(M, "SemanticModel")),
        ok(report()),
        ok(envelope(ItemKind::Report)),
        ok(envelope(ItemKind::SemanticModel)),
    ]);
    let session = Test::session(Arc::new(FakeClock::new()));
    t.fabric
        .readiness_definition(&session, &target(), ItemKind::Report)
        .unwrap_err();
    let failure = t
        .fabric
        .readiness_definition_pair(&t.pbi, &session, &target(), |_, _, _, _| Ok(()))
        .expect_err("a successful pair cannot clear an unanswered request");
    assert_eq!(t.server.requests_at_least(7).len(), 7);
    assert_eq!(failure.cause, Cause::Evidence);
}

#[test]
fn both_definition_pairs_share_the_sixteen_followup_sends() {
    let pair = || {
        [
            ok(json!({"id":W,"displayName":"Workspace Toy"})),
            ok(report_item(R, "Report")),
            ok(report_item(M, "SemanticModel")),
            ok(report()),
            accept().header("retry-after", "1"),
            ok(envelope(ItemKind::SemanticModel)),
        ]
    };
    let mut script = pair().to_vec();
    script.extend([(); 6].map(|()| state("Running").header("retry-after", "1")));
    script.extend([state("Succeeded"), ok(envelope(ItemKind::Report))]);
    script.extend(pair());
    script.extend([(); 8].map(|()| state("Running").header("retry-after", "1")));
    script.extend([state("Succeeded"), ok(envelope(ItemKind::Report))]);
    let t = Test::new(script);
    let clock = Arc::new(FakeClock::new());
    let session = Test::session(clock.clone());
    t.fabric
        .readiness_definition_pair(&t.pbi, &session, &target(), |_, _, _, _| Ok(()))
        .unwrap();
    assert_eq!(session.counts().follows, 8);
    let failure = t
        .fabric
        .readiness_definition_pair::<()>(&t.pbi, &session, &target(), |_, _, _, _| Ok(()))
        .unwrap_err();
    assert_eq!(failure.cause, Cause::Transport, "follow-up limit cause");
    assert_eq!(
        clock.sleeps(),
        [Duration::from_secs(1); 15],
        "no wait for follow-up 17"
    );
    let failure = ready_follow(&session, t.server.url(STATE)).unwrap_err();
    assert_eq!(failure.cause, Cause::Transport, "follow-up send boundary");
    let seen = t.server.requests_at_least(28);
    assert_eq!(seen.len(), 28, "follow-up 17 must not reach the server");
    assert_eq!(
        seen.last().unwrap().target,
        STATE,
        "follow-up 16 must reach the server"
    );
    let counts = session.counts();
    assert_eq!(
        (
            counts.follows,
            counts.definitions,
            counts.replies,
            counts.accepted,
            counts.finished
        ),
        (16, 4, 4, 2, 1)
    );
}

#[test]
fn definition_without_any_reply_is_not_settled() {
    let t = Test::new(vec![Reply::status(0)]);
    let session = Test::session(Arc::new(FakeClock::new()));
    let error = t
        .fabric
        .readiness_definition(&session, &target(), ItemKind::Report)
        .unwrap_err();
    assert_eq!(error.cause, Cause::Transport);
    assert_eq!(t.server.requests_at_least(1).len(), 1);
    let counts = session.counts();
    assert_eq!(
        (
            counts.definitions,
            counts.replies,
            counts.accepted,
            counts.finished
        ),
        (1, 0, 0, 0)
    );
    assert!(!counts.definitions_settled());
}

#[test]
fn late_state_reply_does_not_finish_an_accepted_definition() {
    let clock = Arc::new(FakeClock::new());
    let wire_clock = clock.clone();
    let server = FakeServer::handle(move |request| {
        if request.target == REPORT {
            return accept();
        }
        assert_eq!(request.target, STATE);
        wire_clock.sleep(Duration::from_secs(240));
        state("Succeeded")
    });
    let fabric =
        FabricClient::with_base_url(HttpClient::new(Arc::new(Tokens::default())), server.base());
    let session = Test::session(clock);
    let error = fabric
        .readiness_definition(&session, &target(), ItemKind::Report)
        .unwrap_err();
    assert_eq!(error.cause, Cause::Deadline);
    assert_eq!(server.requests().len(), 2);
    let counts = session.counts();
    assert_eq!(
        (
            counts.definitions,
            counts.replies,
            counts.accepted,
            counts.finished
        ),
        (1, 1, 1, 0)
    );
    assert!(!counts.definitions_settled());
}

#[test]
fn accepted_definitions_count_failed_states_but_do_not_invent_an_operation_id() {
    for (script, finished) in [
        (vec![Reply::status(202)], 0),
        (vec![accept(), state("Failed")], 1),
    ] {
        let t = Test::new(script);
        let session = Test::session(Arc::new(FakeClock::new()));
        assert_eq!(
            t.fabric
                .readiness_definition(&session, &target(), ItemKind::Report)
                .unwrap_err()
                .cause,
            Cause::Evidence
        );
        let counts = session.counts();
        assert_eq!(
            (
                counts.definitions,
                counts.replies,
                counts.accepted,
                counts.finished
            ),
            (1, 1, 1, finished),
            "a 202 is accepted even without an operation ID; only a terminal state finishes it"
        );
    }
}

fn read(t: &Test, kind: ItemKind, extra: u64) -> Result<usize, RevisionMismatch> {
    t.fabric
        .read_definition(&target(), kind, t.deadline + Duration::from_secs(extra))
        .map(|d| d.parts.len())
}

#[test]
fn definition_reads_pin_formats_and_waits() {
    for (kind, path, format) in [
        (ItemKind::Report, REPORT, "PBIR"),
        (ItemKind::SemanticModel, MODEL, "TMDL"),
    ] {
        let mut body = envelope(kind);
        body["definition"]["format"] = json!(format);
        let parts = body["definition"]["parts"].as_array_mut().unwrap();
        parts.push(json!({"path":".platform","payloadType":"InlineBase64","payload":"e30="}));
        if matches!(kind, ItemKind::Report) {
            parts.push(json!({"path":"StaticResources/SharedResources/BaseThemes/CY24SU02.json","payloadType":"InlineBase64","payload":"e30="}));
        }
        let count = parts.len();
        let t = Test::new(vec![ok(body)]);
        assert_eq!(read(&t, kind, 0), Ok(count));
        trace(&t, path, &[]);
    }
    for loc in [false, true] {
        let mut initial = accept().header("retry-after", "5");
        let mut done = state("Succeeded");
        if loc {
            initial = initial.header("location", &format!("http://regional.invalid:81{STATE}"));
            done = done.header(
                "location",
                &format!("http://regional.invalid{}", &RESULT[3..]),
            );
        }
        let clock = Arc::new(FakeClock::new());
        let t = Test::with_clock(
            vec![
                initial,
                state("Running"),
                done,
                ok(envelope(ItemKind::Report)),
            ],
            clock.clone(),
        );
        assert_eq!(read(&t, ItemKind::Report, 60), Ok(4));
        assert_eq!(
            clock.sleeps(),
            [Duration::from_secs(5), Duration::from_secs(3)]
        );
        trace(&t, REPORT, &[STATE, STATE, RESULT]);
    }
    for delay in ["0", "Wed, 21 Oct 2015 07:28:00 GMT"] {
        let clock = Arc::new(FakeClock::new());
        let initial = Reply::status(202)
            .header("location", &format!("{{base}}{STATE}"))
            .header("retry-after", delay);
        let t = Test::with_clock(
            vec![initial, state("Succeeded"), ok(envelope(ItemKind::Report))],
            clock.clone(),
        );
        assert_eq!(read(&t, ItemKind::Report, 0), Ok(4));
        assert_eq!(clock.sleeps(), [Duration::from_secs(1)]);
        trace(&t, REPORT, &[STATE, RESULT]);
    }
}

#[test]
fn definition_rejects_bad_addresses_and_completion_without_following_them() {
    use Cause::{Deadline, Evidence, InvalidReply, Status};
    #[rustfmt::skip]
    let mut cases: Vec<(_, &[_], _, &[_])> = vec![
        (vec![accept().header("retry-after", "300")], &[], Deadline, &[]),
        (vec![Reply::status(202)], &[], Evidence, &[]),
        (vec![Reply::status(202).header("location", &format!("http://127.0.0.1:1{STATE}"))], &[], Evidence, &[]),
        (vec![Reply::status(202).header("location", &format!("http://example.invalid{STATE}"))], &[], Evidence, &[]),
        (vec![accept(), state("Failed")], &[STATE], Evidence, &[3]),
        (vec![accept(), state("Undefined")], &[STATE], Evidence, &[3]),
        (vec![accept(), ok(json!({}))], &[STATE], InvalidReply, &[3]),
        (vec![accept(), state("Running").header("retry-after", "300")], &[STATE], Deadline, &[3]),
        (vec![accept(), Reply::status(302).header("location", &format!("{{base}}{RESULT}"))], &[STATE], Status(302), &[3]),
        (vec![accept(), state("Succeeded").header("x-ms-operation-id", M)], &[STATE], Evidence, &[3]),
        (vec![accept(), state("Succeeded"), Reply::status(404)], &[STATE, RESULT], Status(404), &[3]),
    ];
    for result in [false, true] {
        let path = if result { RESULT } else { STATE };
        #[rustfmt::skip]
        let bad = [
            format!("https://example.invalid{path}"), format!("http://user@example.invalid:81{path}"),
            format!("{{base}}{path}?bad"), format!("{{base}}{path}#ignored"),
            format!("{{base}}{path}/extra"), format!("{{base}}{}", path.replace(E, M)),
        ];
        for location in bad {
            cases.push(if result {
                (
                    vec![accept(), state("Succeeded").header("location", &location)],
                    &[STATE],
                    Evidence,
                    &[3],
                )
            } else {
                (
                    vec![accept().header("location", &location)],
                    &[],
                    Evidence,
                    &[],
                )
            });
        }
    }
    for (replies, paths, cause, sleeps) in cases {
        let clock = Arc::new(FakeClock::new());
        let t = Test::with_clock(replies.clone(), clock.clone());
        let error = read(&t, ItemKind::Report, 12).unwrap_err();
        assert_eq!(error.cause, cause);
        assert_eq!(error.to_string(), "revisionMismatch");
        assert!(
            clock
                .sleeps()
                .into_iter()
                .map(|d| d.as_secs())
                .eq(sleeps.iter().copied())
        );
        trace(&t, REPORT, paths);
        session_definition(replies, ItemKind::Report, cause, 1 + paths.len());
    }
}

#[test]
fn definition_refusals_and_limited_successes_are_unverifiable() {
    for (kind, path, wrong) in [
        (ItemKind::Report, REPORT, "model.bim"),
        (ItemKind::SemanticModel, MODEL, "report.json"),
    ] {
        let usable = envelope(kind);
        let mut mixed = usable.clone();
        mixed["definition"]["parts"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":wrong,"payloadType":"InlineBase64","payload":"e30="}));
        let mut label = usable.clone();
        label["definition"]["format"] = json!("legacy");
        use Cause::{Evidence, IncompleteBody, InvalidReply, Status};
        #[rustfmt::skip]
        let cases = [
            (Reply::status(403).json(&usable.to_string()), Status(403)), (Reply::status(404), Status(404)),
            (ok(json!({})), InvalidReply), (ok(json!({"definition":{"parts":[]}})), Evidence),
            (ok(mixed), Evidence), (ok(label), Evidence),
            (Reply::status(200).bytes(&vec![b' '; (16 << 20) + 1]), IncompleteBody),
        ];
        for (reply, cause) in cases {
            let t = Test::new(vec![reply.clone()]);
            assert_eq!(read(&t, kind, 0).unwrap_err().cause, cause, "legacy {path}");
            trace(&t, path, &[]);
            session_definition(vec![reply], kind, cause, 1);
        }
    }
}

fn session_definition(replies: Vec<Reply>, kind: ItemKind, cause: Cause, sends: usize) {
    let t = Test::new(replies);
    let session = Test::session(Arc::new(FakeClock::new()));
    assert_eq!(
        t.fabric
            .readiness_definition(&session, &target(), kind)
            .map(|_| ())
            .map_err(|e| e.cause),
        Err(cause),
        "session {}",
        kind.item_type()
    );
    assert_eq!(t.server.requests_at_least(sends).len(), sends);
}

#[test]
fn definition_deadline_is_checked_before_tokens_and_after_receive_and_decode() {
    for (tick, at) in [
        (1, "report definition POST"),
        (6, "report definition POST"),
        (7, "report definition envelope or format"),
        (9, "report definition envelope or format"),
    ] {
        let clock = Arc::new(ExpiringClock {
            start: Instant::now(),
            ticks: AtomicUsize::new(0),
            expires_at: tick,
        });
        let t = Test::with_clock(vec![ok(envelope(ItemKind::Report))], clock.clone());
        let error = read(&t, ItemKind::Report, 0).unwrap_err();
        assert_eq!((error.cause, error.read), (Cause::Deadline, Some(at)));
        assert_eq!(clock.ticks.load(Ordering::Relaxed), tick + 1);
        if tick == 1 {
            assert!(t.tokens.0.lock().unwrap().is_empty());
            assert!(t.server.requests_at_least(0).is_empty());
        } else {
            trace(&t, REPORT, &[]);
        }
    }
}
