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

fn envelope(kind: ItemKind) -> Value {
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
            assert_eq!(read(&t, kind, 0).unwrap_err().cause, cause);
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
            .unwrap_err()
            .cause,
        cause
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
