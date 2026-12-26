use std::{sync::Arc, time::Duration};

use rfm_fabric::{
    AccessToken, Audience, FabricClient, HttpClient, PowerBiClient, TokenProvider,
    attestation::Target,
    encoding::base64_encode,
    http::{Clock, ReadSession},
    quota::{Endpoint, RequestQuota},
};
use rfm_powerbi::{comparison::State, revision::Revision as Digest};

use super::transport::ipc::{self, Batch, Buffer, Kind, batch, dictionary_schema, raw, schema};
use super::*;
use crate::power_bi::bracket::stand_in::{FakeClock, FakeServer, Reply as HttpReply};
use crate::power_bi::{
    at_entry,
    bracket::Service,
    report::readiness::{
        CheckedInput, compare_for_live, compare_model_fixture, compare_ready, dispatch_live,
    },
};

const W: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
const R: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
const M: &str = "cccccccc-cccc-cccc-cccc-cccccccccccc";
const ID: &str = "12345678-9ABC-4DEF-8123-456789ABCDEF";
const EPOCH: &str = "12345678-9abc-4def-8123-456789abcdef/2031-02-03T04:05:06.000/2031-02-03T03:04:05.007/2031-02-03T03:04:05.125/-";
const STATEMENT: &str = r#"EVALUATE ROW("r", MAXX(INFO.PARTITIONS(), [RefreshedTime]), "m", MAXX(INFO.MODEL(), [ModifiedTime]), "s", MAXX(INFO.MODEL(), [StructureModifiedTime]), "v", MAXX(INFO.MODEL(), [VersionMarker]))"#;
const BAR_VALUES: [f64; 3] = [1730.991, 1732., 1734.69];
const LINE_VALUES: [f64; 3] = [1730.991, 1732., 100.];
const VALUES: [[f64; 3]; 2] = [BAR_VALUES, LINE_VALUES];
type Verdict = (Outcome, Option<Reason>);
const MATCH: Verdict = (Outcome::ProducedValuesMatched, None);
const HOLD: Verdict = (Outcome::ProducedNotCompared, Some(Reason::RevisionMismatch));
const UNDECIDED: Verdict = (
    Outcome::ProducedNotCompared,
    Some(Reason::CompletenessUndecided),
);
const FAIL: Verdict = (
    Outcome::ProducedValuesFailed,
    Some(Reason::Mismatch(G1Class::MeasureValues)),
);

fn stream(fields: &[(&str, Kind)], n: usize, columns: &[ipc::Column]) -> HttpReply {
    let fields = fields
        .iter()
        .map(|&(name, k)| (name, k, false))
        .collect::<Vec<_>>();
    HttpReply::status(200).bytes(
        &[
            schema(&fields),
            batch(n, columns, Batch::Record),
            ipc::EOS.to_vec(),
        ]
        .concat(),
    )
}

#[rustfmt::skip]
fn change(delta: [i64; 3], marker: Option<&str>) -> HttpReply {
    let fields = [("[r]", Kind::Date64), ("[m]", Kind::Date64), ("[s]", Kind::Date64), ("[v]", Kind::Text)];
    let mut bytes = dictionary_schema(&fields.map(|(name, kind)| (name, kind, Some((match name {
        "[r]" => 0, "[m]" => 1, "[s]" => 2, _ => 3
    }, 8)))));
    for (id, (s, d)) in ["2031-02-03T04:05:06Z", "2031-02-03T03:04:05.007Z", "2031-02-03T03:04:05.125Z"]
        .into_iter().zip(delta).enumerate() {
        let ms = s.parse::<jiff::Timestamp>().unwrap().as_millisecond() + d;
        bytes.extend(batch(1, &[raw([vec![], ms.to_le_bytes().to_vec()])], Batch::DictionaryId { id: id as i64, delta: false }));
    }
    let text = marker.unwrap_or_default();
    bytes.extend(batch(1, &[raw([vec![], [0i32, text.len() as i32].map(i32::to_le_bytes).concat(), text.as_bytes().to_vec()])],
        Batch::DictionaryId { id: 3, delta: false }));
    let mut indexes = vec![raw([vec![], vec![0]]); 4];
    if marker.is_none() {
        indexes[3] = (1, vec![Buffer::Raw(vec![0]), Buffer::Raw(vec![0])]);
    }
    bytes.extend(batch(1, &indexes, Batch::Record));
    bytes.extend(ipc::EOS);
    HttpReply::status(200).bytes(&bytes)
}

fn groups(values: [f64; 3]) -> HttpReply {
    stream(
        &[("[group0]", Kind::Int), ("[value0]", Kind::Float)],
        3,
        &[
            raw([vec![], [0i64, 1, 2].map(i64::to_le_bytes).concat()]),
            raw([vec![], values.map(f64::to_le_bytes).concat()]),
        ],
    )
}

fn history(end: &str) -> HttpReply {
    json_reply(json!({"value":[
        {"requestId":"dddddddd-dddd-dddd-dddd-dddddddddddd","status":"Failed",
         "startTime":"2030-01-01T00:00:00Z","endTime":"2030-01-01T00:00:01Z"},
        {"requestId":ID, "status":"Completed","startTime":"2031-02-03T04:05:05Z","endTime":end}
    ]}))
}

#[derive(Clone)]
struct Step(String, &'static str, HttpReply);

fn json_reply(value: Value) -> HttpReply {
    HttpReply::status(200).json(&value.to_string())
}

fn dataset() -> Value {
    json!({
        "id":M,"queryScaleOutSettings":{"maxReadOnlyReplicas":0},
        "isEffectiveIdentityRequired":false,"isEffectiveIdentityRolesRequired":false
    })
}

#[rustfmt::skip]
fn script(project: &ComparisonProject, marker: Option<&str>, responses: [[f64; 3]; 2]) -> Vec<Step> {
    let workspace = format!("/v1/workspaces/{W}");
    let pbi = format!("/v1.0/myorg/groups/{W}");
    let get = |path, value| Step(path, "GET", json_reply(value));
    let report = || get(format!("{pbi}/reports/{R}"), json!({"id":R, "datasetId":M, "format":"PBIR"}));
    let history = || Step(format!("{pbi}/datasets/{M}/refreshes"), "GET", history("2031-02-03T04:05:07Z"));
    let item = |id, kind| get(format!("{workspace}/items/{id}"), json!({"id":id, "type":kind, "workspaceId":W, "displayName":"Toy"}));
    let arrow = |reply| Step(format!("{pbi}/datasets/{M}/executeDaxQueries"), "POST", reply);
    let cheap = || [history(), report(), arrow(change([0; 3], marker))];
    let definition = |(prefix, id, format, kind), name| {
        let part = |path, payload| json!({"path":path,"payloadType":"InlineBase64","payload":payload});
        let mut parts = project.definition_parts().filter_map(|(path, bytes)| {
            let path = path.strip_prefix(prefix)?;
            let payload = if path == "definition.pbir" {
                let mut value: Value = serde_json::from_slice(bytes).unwrap();
                value["datasetReference"] = json!({"byConnection":{"connectionString":format!("Data Source=powerbi://api.powerbi.com/v1.0/myorg/Workspace Toy;initial catalog=Toy;integrated security=ClaimsToken;semanticmodelid={M}")}});
                base64_encode(&serde_json::to_vec(&value).unwrap())
            } else { base64_encode(bytes) };
            Some(part(path, payload))
        }).collect::<Vec<_>>();
        let platform = json!({"metadata":{"type":kind, "displayName":name}});
        parts.push(part(".platform", base64_encode(platform.to_string().as_bytes())));
        Step(format!("{workspace}/items/{id}/getDefinition?format={format}"), "POST",
            json_reply(json!({"definition":{"format":format,"parts":parts}})))
    };
    let pbir = ("Invented.Report/", R, "PBIR", "Report");
    let tmdl = ("Invented.SemanticModel/", M, "TMDL", "SemanticModel");
    let pair = || [
        get(workspace.clone(), json!({"id":W, "displayName":"Workspace Toy"})),
        item(R, "Report"), item(M, "SemanticModel"), report(), definition(pbir, "Toy"), definition(tmdl, "Toy"),
    ];
    let count = || stream(&[("[GroupCount]", Kind::Int8)], 1, &[raw([vec![], vec![3]])]);
    let dataset = || get(format!("{pbi}/datasets/{M}"), dataset());
    let mut steps = vec![item(R, "Report"), item(M, "SemanticModel"), report(), dataset(), history()];
    steps.extend(pair());
    steps.extend(cheap());
    for reply in [HttpReply::status(401), groups(responses[0]), count(), groups(responses[1]), count()] {
        steps.push(arrow(reply));
        steps.extend(cheap());
    }
    steps.extend(pair());
    steps.extend(cheap());
    steps.extend([dataset(), definition(pbir, "Drift"), definition(tmdl, "Drift")]);
    steps
}

fn operation(index: usize) -> String {
    format!("/v1/operations/12345678-9abc-4def-8123-456789abcde{index}")
}

fn expand_operations(steps: &mut Vec<Step>, n: usize, repeated: bool) {
    let mut script = std::mem::take(steps).into_iter().take(n);
    while let Some(step) = script.next() {
        if !step.0.contains("getDefinition") {
            steps.push(step);
            continue;
        }
        let pair = [step, script.next().unwrap()];
        for (i, step) in pair.iter().enumerate() {
            let op = operation(i);
            let id = op.rsplit('/').next().unwrap();
            let accepted = HttpReply::status(202)
                .header("Retry-After", "20")
                .header("x-ms-operation-id", id)
                .header("Location", &format!("http://127.0.0.2:1{op}"));
            steps.push(Step(step.0.clone(), "POST", accepted));
        }
        if repeated {
            for i in 0..2 {
                steps.push(Step(
                    operation(i),
                    "GET",
                    json_reply(json!({"status":"Running"})).header("Retry-After", "20"),
                ));
            }
        }
        for (i, Step(_, _, result)) in pair.into_iter().enumerate() {
            let op = operation(i);
            steps.push(Step(
                op.clone(),
                "GET",
                json_reply(json!({"status":"Succeeded"})),
            ));
            steps.push(Step(format!("{op}/result"), "GET", result));
        }
    }
}

#[derive(Default)]
struct Tokens(std::sync::Mutex<Vec<Audience>>);

impl TokenProvider for Tokens {
    fn token(&self, _: Audience) -> Result<AccessToken, rfm_fabric::Error> {
        panic!("the legacy provider must not be used")
    }
}

fn bearer(audience: Audience) -> String {
    let tail = match audience {
        Audience::Fabric => "fabric-test",
        Audience::PowerBi => "powerbi-test",
        _ => panic!("unexpected audience"),
    };
    let claims = base64_encode(br#"{"tid":"toy","oid":"test"}"#).replace('=', "");
    ["test", &claims, tail].join(".")
}

fn transcript(
    server: &FakeServer,
    tokens: &Tokens,
    steps: &[Step],
    n: usize,
    repeated_change: &[usize],
) -> Vec<String> {
    let requests = server.requests();
    assert_eq!(requests.len(), n);
    let tokens = tokens.0.lock().unwrap();
    let mut expected = Vec::new();
    let mut dax = vec![];
    for (i, (actual, Step(path, method, _))) in requests.iter().zip(steps).enumerate() {
        assert_eq!(
            (&actual.target, actual.method.as_str()),
            (path, *method),
            "step {i}"
        );
        let audience = if path.starts_with("/v1/") {
            Audience::Fabric
        } else {
            Audience::PowerBi
        };
        if !expected.contains(&audience) {
            expected.push(audience);
        }
        assert_eq!(
            actual.header("authorization").unwrap(),
            format!("Bearer {}", bearer(audience))
        );
        if path.ends_with("executeDaxQueries") {
            assert_eq!(
                actual.header("accept"),
                Some("application/vnd.apache.arrow.stream")
            );
            let body = actual.body_json();
            let text = body["query"].as_str().unwrap();
            assert_eq!(body, json!({"query":text}));
            let change_row =
                repeated_change.contains(&i) || (i > 0 && steps[i - 1].0.contains("/reports/"));
            if change_row {
                assert_eq!(text, STATEMENT, "change row at step {i}");
            } else {
                assert_ne!(text, STATEMENT, "app/count at step {i}");
                dax.push(rfm_run::util::sha256(text.as_bytes()));
            }
            println!("{i} {method} {path} {audience:?}: {text}");
        } else {
            assert!(actual.body.is_empty());
            if *method == "POST" {
                assert_eq!(actual.header("content-length"), Some("0"));
            }
            println!("{i} {method} {path} {audience:?}");
        }
    }
    assert_eq!(*tokens, expected);
    dax
}

fn exercise(
    root: &Path,
    record: Value,
    marker: Option<&str>,
    responses: [[f64; 3]; 2],
    alter: impl FnOnce(&mut Vec<Step>) -> usize,
    expected: [Verdict; 2],
) -> Vec<String> {
    exercise_leg(
        root,
        (Some(record), marker, responses),
        alter,
        expected,
        TestClock::Plain,
    )
}

fn toy(root: &Path, i: usize, reply: HttpReply, sends: usize, expected: [Verdict; 2]) {
    let replace = |s: &mut Vec<Step>| {
        s[i].2 = reply;
        sends
    };
    exercise(root, capture(None), None, VALUES, replace, expected);
}

#[derive(Clone, Copy)]
enum TestClock {
    Plain,
    Budget(bool),
    LateResult,
    LateState,
    LateSend(usize),
    Advance(&'static str, usize, u64),
    Pending,
    LatePending(usize, &'static [u64], [u64; 12]),
    RecordedPause,
    ExtraReply,
    RefusedCount,
    Diagnostic(&'static str, [u64; 12]),
    DiagnosticClosing(&'static str, [u64; 12]),
    GuardedStale,
    ModelFixture,
    Settled,
    DispatchProbe(DispatchProbe),
    Dispatch {
        target: [&'static str; 3],
        closes: bool,
        cause: Option<&'static str>,
        accounting: Option<[u64; 5]>,
    },
}

#[derive(Clone, Copy)]
enum DispatchProbe {
    Model,
    Paused,
    Deadline,
}

fn exercise_leg(
    root: &Path,
    data: (Option<Value>, Option<&str>, [[f64; 3]; 2]),
    alter: impl FnOnce(&mut Vec<Step>) -> usize,
    expected: [Verdict; 2],
    timing: TestClock,
) -> Vec<String> {
    let scalar = if data.0.is_none() {
        (Outcome::ProducedNotCompared, Some(Reason::NoRecord))
    } else if expected == [HOLD; 2] {
        HOLD
    } else {
        UNDECIDED
    };
    let verdicts = [scalar, expected[0], expected[1]];
    exercise_card(root, data, alter, verdicts, timing)
}

fn exercise_card(
    root: &Path,
    (record, marker, responses): (Option<Value>, Option<&str>, [[f64; 3]; 2]),
    alter: impl FnOnce(&mut Vec<Step>) -> usize,
    verdicts: [Verdict; 3],
    timing: TestClock,
) -> Vec<String> {
    let (timing, dispatch) = match timing {
        TestClock::DispatchProbe(probe) => {
            let (time, cause, accounting) = match probe {
                DispatchProbe::Model => (TestClock::ModelFixture, "project not supported", None),
                DispatchProbe::Paused => (TestClock::RecordedPause, "query quota is paused", None),
                DispatchProbe::Deadline => {
                    (TestClock::LateState, "time limit", Some([2, 2, 2, 0, 0]))
                }
            };
            (time, Some((false, Some(cause), accounting)))
        }
        TestClock::Dispatch {
            closes,
            cause,
            accounting,
            ..
        } => (timing, Some((closes, cause, accounting))),
        _ => (timing, None),
    };
    let budget = matches!(timing, TestClock::Budget(_));
    let repeated = matches!(timing, TestClock::Budget(true));
    let operations = budget || matches!(timing, TestClock::LateResult | TestClock::LateState);
    let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let entry = root.join("invented_comparison.pbip");
    let local = at_entry(&entry, ComparisonProject::open).unwrap().unwrap();
    let record = record.map(|mut record| {
        for (prefix, path) in [
            ("Invented.Report/", "/report/revision"),
            ("Invented.SemanticModel/", "/model/revision"),
        ] {
            let revision = record.pointer_mut(path).unwrap();
            if revision.is_null() {
                let parts = local
                    .definition_parts()
                    .filter_map(|(p, b)| Some((p.strip_prefix(prefix)?, b)));
                *revision = json!(Digest::from_parts(parts).unwrap().digest().unwrap());
            }
        }
        record
    });
    let capture_path = out.path().join("capture.json");
    let capture_bytes = record.as_ref().map(|r| serde_json::to_vec(r).unwrap());
    let capture = capture_bytes
        .as_ref()
        .map_or(ReportCapture::Missing, |bytes| {
            fs::write(&capture_path, bytes).unwrap();
            ReportCapture::File(&capture_path)
        });
    let dest = out.path().join("card");
    let mut proof = Vec::new();
    let mut steps = script(&local, marker, responses);
    // Let an erroneous extra count get a valid reply rather than fail on the script.
    let extra = match timing {
        TestClock::Advance("app", 19, 28_500) => &steps[22..26],
        TestClock::RefusedCount => &steps[22..23],
        _ => &[],
    };
    let extra: Vec<_> = extra.iter().map(|s| s.2.clone()).collect();
    let mut extra = extra.into_iter();
    let n = alter(&mut steps);
    let tokens = Arc::new(Tokens::default());
    let clock = Arc::new(FakeClock::new());
    let start = clock.now();
    let server_clock = clock.clone();
    if operations {
        expand_operations(&mut steps, n, repeated);
    }
    let sent = match timing {
        TestClock::LateResult => n + 2,
        TestClock::LateState => n + 1,
        TestClock::Budget(_) => steps.len(),
        _ => n,
    };
    let replies: Vec<_> = steps.iter().map(|s| s.2.clone()).collect();
    let mut replies = replies.into_iter();
    let mut sends = 0;
    let mut added_count = false;
    let mut eligible = [start; 2];
    let quota_marker = out
        .path()
        .join("toy_test.endpoints.executeDaxQueries.pending");
    let late_marker = quota_marker.clone();
    let server = FakeServer::handle(move |request| {
        sends += 1;
        if matches!(timing, TestClock::LatePending(at, ..) if sends == at) {
            fs::write(&late_marker, "1800000000000 test").unwrap();
        }
        let now = server_clock.now();
        let op = (0..2).find(|i| request.target == operation(*i));
        if operations {
            println!("#{sends} +{:?} {}", now - start, request.target);
        }
        if let Some(i) = op {
            assert!(now >= eligible[i], "early definition poll");
        }
        server_clock.sleep(Duration::from_millis(1500));
        if operations && request.target.contains("getDefinition") {
            eligible[usize::from(request.target.ends_with("TMDL"))] =
                server_clock.now() + Duration::from_secs(20);
        }
        if (matches!(timing, TestClock::LateResult) && request.target.ends_with("/result"))
            || (matches!(timing, TestClock::LateState) && op.is_some())
            || matches!(timing, TestClock::LateSend(n) if sends == n)
        {
            server_clock.sleep(Duration::from_secs(240));
        }
        if sends == 23 && request.method == "POST" {
            added_count = request.body_json()["query"]
                .as_str()
                .is_some_and(|q| q.starts_with("EVALUATE ROW(\"GroupCount\","));
        }
        let reply = added_count
            .then(|| extra.next())
            .flatten()
            .or_else(|| replies.next())
            .unwrap_or_else(|| HttpReply::status(599));
        if let Some(i) = op
            && repeated
            && reply.json_body()["status"] == "Running"
        {
            eligible[i] = server_clock.now() + Duration::from_secs(20);
        }
        reply
    });
    let seen = tokens.clone();
    let lookup_clock = clock.clone();
    let session = ReadSession::stand_in(clock.clone(), move |audience| {
        lookup_clock.sleep(Duration::from_millis(1900));
        seen.0.lock().unwrap().push(audience);
        AccessToken::new(bearer(audience))
    });
    let http = HttpClient::new(tokens.clone());
    if matches!(timing, TestClock::Pending) {
        fs::write(quota_marker, "1800000000000 test").unwrap();
    }
    if matches!(timing, TestClock::RecordedPause | TestClock::Settled) {
        let delay = if matches!(timing, TestClock::RecordedPause) {
            60
        } else {
            29
        };
        let until = (clock.wall().duration_since(std::time::UNIX_EPOCH).unwrap()
            + Duration::from_secs(delay))
        .as_millis() as u64;
        fs::write(
            out.path().join("toy_test.endpoints.json"),
            json!({"executeDaxQueries":{"pausedUntil":until}}).to_string(),
        )
        .unwrap();
    }
    let quota = RequestQuota::shared_in(100, out.path()).for_endpoint(Endpoint::ExecuteDaxQueries);
    let pbi = PowerBiClient::with_base_url(http.clone(), &server.url("/v1.0/myorg"))
        .with_quota(Arc::new(quota));
    let fabric = FabricClient::with_base_url(http, server.base());
    let [workspace, report, model] = match timing {
        TestClock::Dispatch { target, .. } => target,
        _ => [W, R, M],
    };
    let target = Target::parse(workspace, report, model).unwrap();
    let checkpoint = |phase: &str| {
        if let TestClock::Advance(at, send, millis) = timing
            && phase == at
            && session.traffic().0 == send as u64
        {
            clock.sleep(Duration::from_millis(millis));
        }
    };
    let service = Service {
        fabric: &fabric,
        pbi: &pbi,
        target: &target,
        session: &session,
        checkpoint: &checkpoint,
        extra_reply: matches!(timing, TestClock::ExtraReply),
    };
    let mut lines = vec![];
    if let Some((closes, cause, accounting)) = dispatch {
        let expected_failed = verdicts
            .iter()
            .any(|(outcome, _)| matches!(outcome, Outcome::ProducedValuesFailed));
        let result = dispatch_live(
            &super::super::Args {
                project: entry.clone(),
                out: dest.clone(),
                capture: record.as_ref().map(|_| capture_path.clone()),
            },
            |input, bytes| {
                let emit = |line: &str| lines.push(line.to_owned());
                if matches!(timing, TestClock::ModelFixture) {
                    compare_model_fixture(local, bytes, |ready| {
                        service.compare_logged(ready, emit).0
                    })
                } else {
                    compare_for_live(input, bytes, &service, emit)
                }
            },
        );
        let verdict = if expected_failed {
            let err = result.unwrap_err().to_string();
            assert!(err.starts_with("The report did not pass:"));
            err
        } else {
            assert_eq!(result.unwrap(), std::process::ExitCode::from(5));
            String::new()
        };
        let texts = [
            fs::read_to_string(dest.join("scorecard.json")).unwrap(),
            fs::read_to_string(dest.join("scorecard.html")).unwrap(),
            lines.join("\n"),
            verdict,
        ]
        .map(|text| text.to_ascii_lowercase());
        for private in [
            workspace,
            report,
            model,
            ID,
            &bearer(Audience::Fabric),
            &bearer(Audience::PowerBi),
            server.base(),
            STATEMENT,
            "INFO.PARTITIONS",
            "rfm guard",
            "private-sentinel",
        ] {
            assert!(
                texts
                    .iter()
                    .all(|text| !text.contains(&private.to_ascii_lowercase())),
                "private comparison payload"
            );
        }
        let mut phases = vec!["Power BI comparison: checking published evidence"];
        if closes {
            phases.push("Power BI comparison: checking closing evidence");
        }
        phases.extend(cause);
        assert_eq!(&lines[..lines.len() - 1], phases);
        let counts = session.counts();
        let summary = lines.last().unwrap();
        assert!(
            summary.starts_with(&format!(
                "Power BI comparison: base requests {} (DAX {}), definition follow-ups {}, \
             definition requests sent {}, definition replies {}, operations accepted {}, \
             operations finished {}, metadata retries {}, query retries {},",
                counts.base,
                counts.dax,
                counts.follows,
                counts.definitions,
                counts.replies,
                counts.accepted,
                counts.finished,
                counts.metadata_retries,
                counts.query_retries,
            )),
            "{summary}"
        );
        assert_eq!(counts.base + counts.follows, sent as u64, "observed sends");
        let dax = server
            .requests()
            .iter()
            .filter(|request| request.target.ends_with("/executeDaxQueries"))
            .count();
        assert_eq!(counts.dax, dax as u64, "observed DAX requests");
        assert_eq!(counts.metadata_retries, 0, "metadata was not retried");
        let definitions = if closes {
            4
        } else if sent >= 11 {
            2
        } else {
            0
        };
        assert_eq!(
            [
                counts.definitions,
                counts.replies,
                counts.accepted,
                counts.finished,
                counts.query_retries
            ],
            accounting.unwrap_or([definitions, definitions, 0, 0, 0]),
            "definition and retry accounting at dispatch"
        );
        assert!(!dest.join("run.unfinished").exists());
    } else {
        run_report(input(&entry, &dest, capture), |input, bytes| {
            if let Some(record) = &record {
                let mut stale = record.clone();
                let path = "/pages/0/visuals/0/provenance/observedAt";
                if let Some(time) = stale.pointer_mut(path) {
                    *time = json!("2031-02-03T04:05:07Z");
                }
                fs::write(&capture_path, serde_json::to_vec(&stale).unwrap()).unwrap();
            }
            if matches!(timing, TestClock::GuardedStale) {
                return compare_for_live(input, bytes, &service, |line| {
                    lines.push(line.to_owned())
                });
            }
            let judge = |opened: CheckedInput<'_>| {
                let (comparison, records) =
                    service.compare_logged(opened, |line| lines.push(line.to_owned()));
                if let TestClock::LatePending(_, expected, _) = timing {
                    let blocked: Vec<_> = records
                        .pending
                        .iter()
                        .map(|&(sent, (base, _))| (sent, base))
                        .collect();
                    let expected: Vec<_> = expected.iter().map(|&base| (false, base)).collect();
                    assert_eq!(blocked, expected, "late quota stopped before the send");
                } else {
                    let pending =
                        matches!(timing, TestClock::Pending).then_some((false, session.traffic()));
                    assert_eq!(
                        records.pending,
                        pending.as_slice(),
                        "opening change row pending before send"
                    );
                }
                proof = records.bindings;
                comparison
            };
            if matches!(timing, TestClock::ModelFixture) {
                compare_model_fixture(local, bytes, judge)
            } else {
                compare_ready(input, bytes, judge)
            }
        })
        .unwrap();
    }
    let diagnostic = match timing {
        TestClock::Diagnostic(cause, numbers) => Some((false, Some(cause), numbers)),
        TestClock::DiagnosticClosing(cause, numbers) => Some((true, Some(cause), numbers)),
        TestClock::LatePending(at, _, numbers) => {
            Some((at == 45, Some("query quota is paused"), numbers))
        }
        TestClock::GuardedStale => Some((
            false,
            Some("capture is older than the published data"),
            [14, 1, 0, 2, 2, 0, 0, 0, 0, 0, 1500, 24_800],
        )),
        TestClock::LateState => Some((
            false,
            Some("time limit"),
            [11, 0, 1, 2, 2, 2, 0, 0, 0, 0, 0, 281_800],
        )),
        TestClock::RecordedPause => Some((
            false,
            Some("query quota is paused"),
            [13, 0, 0, 2, 2, 0, 0, 0, 0, 0, 0, 23_300],
        )),
        TestClock::ModelFixture => Some((
            false,
            Some("project not supported"),
            [11, 0, 0, 2, 2, 0, 0, 0, 0, 0, 0, 20_300],
        )),
        TestClock::Settled => Some((
            true,
            None,
            [48, 13, 0, 4, 4, 0, 0, 1, 0, 3200, 4700, 80_000],
        )),
        _ => None,
    };
    if let Some((
        closing,
        cause,
        [
            base,
            dax,
            follow,
            defs,
            replies,
            accepted,
            finished,
            meta,
            queries,
            quota,
            slow,
            elapsed,
        ],
    )) = diagnostic
    {
        let mut phases = vec!["Power BI comparison: checking published evidence"];
        if closing {
            phases.push("Power BI comparison: checking closing evidence");
        }
        phases.extend(cause);
        assert_eq!(
            &lines[..lines.len() - 1],
            phases,
            "comparison phases and first cause"
        );
        assert_eq!(
            lines.last().unwrap(),
            &format!(
                "Power BI comparison: base requests {base} (DAX {dax}), definition follow-ups {follow}, \
                     definition requests sent {defs}, definition replies {replies}, operations accepted {accepted}, \
                     operations finished {finished}, metadata retries {meta}, query retries {queries}, \
                     quota wait {quota} ms, slowest query {slow} ms, elapsed {elapsed} ms"
            ),
            "actual comparison summary",
        );
        for private in [W, R, M, "private-sentinel", server.base()] {
            assert!(
                lines.iter().all(|line| !line.contains(private)),
                "private comparison text"
            );
        }
    }
    if budget {
        let elapsed = clock.now() - start;
        let waits = if repeated { 4 } else { 2 };
        let sends = n + 4 + 2 * waits;
        assert_eq!(session.traffic().0, sends as u64);
        let shared_sleeps = clock.sleeps().iter().filter(|d| d.as_secs() == 20).count();
        assert_eq!(shared_sleeps, waits);
        let modeled = 3_800 + 20_000 * waits as u64 + 1500 * sends as u64;
        assert_eq!(elapsed, Duration::from_millis(modeled));
        assert!(elapsed < session.deadline() - start);
        let dax = server
            .requests()
            .iter()
            .filter(|r| r.target.ends_with("/executeDaxQueries"))
            .count();
        assert_eq!(dax, if n == 47 { 13 } else { 8 });
        println!("budget {n} base / {dax} DAX / {sends} total; {elapsed:?} of 240s; {waits}x20s");
    }
    let card: RunScorecard =
        serde_json::from_slice(&fs::read(dest.join("scorecard.json")).unwrap()).unwrap();
    let ScorecardSource::Report { report } = card.source else {
        panic!("report card")
    };
    if dispatch.is_some() {
        assert_eq!(
            card.result,
            if verdicts
                .iter()
                .any(|v| v.0 == Outcome::ProducedValuesFailed)
            {
                RunResult::Failed
            } else {
                RunResult::NotFullyCompared
            }
        );
        assert_eq!(
            report.rules_print,
            crate::power_bi::bracket::rule::live_print()
        );
    }
    assert_eq!(
        report.capture_digest,
        capture_bytes.as_deref().map(rfm_run::util::sha256)
    );
    for (id, verdict) in
        [BAR, LINE, SCALAR]
            .into_iter()
            .zip([verdicts[1], verdicts[2], verdicts[0]])
    {
        let key = format!("{PAGE}/{id}");
        let v = report.visuals.iter().find(|v| v.id == key).unwrap();
        assert_eq!(
            (v.outcome, v.reasons.first().copied()),
            verdict,
            "card verdict for {id}"
        );
        if verdict == HOLD {
            assert_eq!(v.reasons, [Reason::RevisionMismatch]);
            assert_eq!((v.candidate_rows, v.independent_count), (None, None));
        }
    }
    let repeated_change = match timing {
        TestClock::Dispatch {
            accounting: Some([_, _, _, _, 2]),
            ..
        } => &[14, 15][..],
        _ => &[],
    };
    let wire = transcript(&server, &tokens, &steps, sent, repeated_change);
    if matches!(timing, TestClock::RefusedCount) {
        return proof;
    }
    let selected: &[usize] = match n {
        47 => &[0, 1, 2, 1, 2],
        44 => &[0, 1, 2, 3, 4],
        43 if dispatch.is_some() => &[0, 1, 1, 2],
        43 if matches!(timing, TestClock::DiagnosticClosing(..)) => &[0, 1, 2, 1, 2],
        43 if verdicts[1..] == [HOLD; 2] => &[0, 1, 2, 3, 4],
        43 => &[0, 1, 3, 4],
        36 if budget => &[0, 1, 1],
        40 if matches!(timing, TestClock::Advance("app", ..)) => &[0, 1, 3, 4],
        _ => &[],
    };
    if !selected.is_empty() {
        let unique: std::collections::BTreeSet<_> = proof.iter().collect();
        assert_eq!(unique.len(), proof.len());
        #[rustfmt::skip]
        let expected = [
                "c8b396e2dac2639d7ffe4c71d8b7472fb7f759f6c31d2c77610765ad50ffadee",
                "8a2312fe967c2e2d459bd8b52d1a5ecbd2345b72a425e7a0577fb86330093543",
                "8c3146d70b1fd22206268abf682422a0d872946ddefda7334e9c200d06be80ca",
                "0f662e8482b8fcb416177cb325c22622f24a3938086bfb95339590ac94440078",
                "87927d494477f9eff4eb1940dce01c17bcaf1b6ba229575d89fe0c5785fd6ad2",
        ];
        let hashes: Vec<_> = selected.iter().map(|&i| expected[i]).collect();
        assert_eq!(wire, hashes);
        if dispatch.is_none() && n == 44 && verdicts[1..] == [MATCH; 2] {
            let requests = server.requests();
            #[rustfmt::skip]
            let expected = [
                (14, SCALAR, "pbi-p0-v0", "app"), (18, BAR, "pbi-p0-v1", "app"),
                (22, BAR, "pbi-p0-v1", "count"), (26, LINE, "pbi-p0-v2", "app"),
                (30, LINE, "pbi-p0-v2", "count"),
            ].map(|(index, id, module, kind)| {
                let record = record.as_ref().unwrap();
                let body = requests[index].body_json();
                let witness = json!([
                    [PAGE, id], module, kind, "POST", format!("{}{}", server.base(), steps[index].0),
                    "PowerBi", [W, R, M], record["report"]["revision"], record["model"]["revision"],
                    record["model"]["dataEpoch"], body["query"], [], ""
                ]);
                rfm_run::util::sha256(witness.to_string().as_bytes())
            });
            assert_eq!(proof, expected, "owner/module/wire witness");
        }
        println!("bindings: {proof:?}; wire: {wire:?}");
    }
    proof
}

#[rustfmt::skip]
fn capture(marker: Option<&str>) -> Value {
    let mut record: Value = serde_json::from_slice(CAPTURE).unwrap();
    record["idForm"] = json!("live");
    record["capturedAt"] = json!("2031-02-03T04:07:00Z");
    record["report"]["id"] = json!(R.to_ascii_uppercase());
    record["model"]["id"] = json!(M.to_ascii_uppercase());
    record["report"]["revision"] = Value::Null;
    record["model"]["revision"] = Value::Null;
    record["model"]["dataEpoch"] = json!(match marker { None => EPOCH.into(), Some(v) => format!("{}{v}", EPOCH.strip_suffix('-').unwrap()) });
    let page = &mut record["pages"][0];
    page["state"]["securityContext"]["value"] = json!("no-model-roles-v1");
    page["stateKey"] = json!(serde_json::from_value::<State>(page["state"].clone()).unwrap().key().unwrap());
    for visual in page["visuals"].as_array_mut().unwrap() {
        visual["provenance"]["observedAt"] = json!("2031-02-03T04:06:00Z");
    }
    let key = json!(r#"["group","Invented","RowKey",null]"#);
    page["visuals"][2]["columns"][0]["id"] = key.clone();
    page["visuals"][2]["grainKeys"][0] = key;
    page["visuals"][2]["rows"][2]["cells"][1] = json!("100");
    record
}

#[rustfmt::skip]
fn distinct() -> tempfile::TempDir {
    let tree = project::copy_fixture();
    let file = format!("Invented.Report/definition/pages/{PAGE}/visuals/{LINE}/visual.json");
    let path = tree.path().join(file);
    fs::write(&path, fs::read_to_string(&path).unwrap().replace("Bucket", "RowKey")).unwrap();
    tree
}

#[test]
#[rustfmt::skip]
fn brackets_certified_apps_counts_and_clears_earlier_verdicts_on_drift() {
    let tree = distinct();
    let root = tree.path();
    let values = VALUES;
    for marker in [None, Some("marker")] {
        assert_eq!(exercise(root, capture(marker), marker, values, |_| 44, [MATCH; 2]).len(), 5);
    }
    exercise(root, capture(None), None, [LINE_VALUES, BAR_VALUES], |_| 44, [FAIL; 2]);
    exercise(root, capture(None), None, [BAR_VALUES; 2], |_| 44, [MATCH, FAIL]);
    let mut changed = capture(None);
    changed["pages"][0]["visuals"][2]["rows"][2]["cells"][1] = json!("200");
    exercise(root, changed, None, VALUES, |_| 44, [MATCH, FAIL]);
    for i in [38, 39] {
        assert!(exercise(root, capture(None), None, [BAR_VALUES; 2], |s| { s.swap(i, i + 6); 40 }, [HOLD; 2]).is_empty());
    }
    for (position, delta, marker) in [
        (21, [1,0,0], None), (21, [0,1,0], None), (21, [0,0,1], None),
        (21, [0;3], Some("filled")), (25, [1,0,0], None), (42, [1,0,0], None),
    ] {
        assert!(exercise(root, capture(None), None, values, |s| {
            s[position].2 = change(delta, marker);
            position + 1
        }, [HOLD; 2]).is_empty());
    }
    for (position, reply) in [
        (19, history("2031-02-03T04:05:08Z")),
        (40, history("2031-02-03T04:05:08Z")),
        (20, json_reply(json!({"id":R,"datasetId":W,"format":"PBIR"}))),
        (41, json_reply(json!({"id":R,"datasetId":W,"format":"PBIR"}))),
        (13, change([0; 3], Some("-"))),
        (13, HttpReply::status(200).bytes(&rfm_fabric::encoding::base64_decode(
            include_str!("../../../../../../packages/kit/testdata/refusal.arrow.b64")).unwrap())),
    ] {
        assert!(exercise(root, capture(None), None, values, |s| {
            s[position].2 = reply;
            position + 1
        }, [HOLD; 2]).is_empty());
    }
    assert!(exercise(root, capture(None), None, values, |s| {
        s[22].2 = HttpReply::status(401);
        s[25].2 = change([1, 0, 0], None);
        26
    }, [HOLD; 2]).is_empty());
    assert!(exercise(root, capture(Some("marker")), Some("marker"), values, |s| {
        s[21].2 = change([0; 3], Some("different"));
        22
    }, [HOLD; 2]).is_empty());
}

#[test]
fn answered_scalar_and_no_capture_share_definition_waits() {
    let root = fixture();
    let mut record = capture(None);
    let bar = record["pages"][0]["visuals"][1].clone();
    let line = &mut record["pages"][0]["visuals"][2];
    for field in ["columns", "grainKeys", "rows"] {
        line[field] = bar[field].clone();
    }
    let answered = |s: &mut Vec<Step>| {
        let value = raw([vec![], 5197.681_f64.to_le_bytes().to_vec()]);
        s[14].2 = stream(&[("[value0]", Kind::Float)], 1, &[value]);
        let cheap = s[15..18].to_vec();
        s.splice(18..18, cheap);
        47
    };
    for repeated in [false, true] {
        let timing = TestClock::Budget(repeated);
        let data = (Some(record.clone()), None, [BAR_VALUES; 2]);
        assert_eq!(
            exercise_leg(&root, data, answered, [MATCH; 2], timing).len(),
            6
        );
        let data = (None, None, [BAR_VALUES; 2]);
        let verdict = (Outcome::ProducedNotCompared, Some(Reason::NoRecord));
        assert_eq!(
            exercise_leg(&root, data, |s| without_counts(s), [verdict; 2], timing).len(),
            3
        );
    }
}

fn without_counts(s: &mut [Step]) -> usize {
    s[22..34].rotate_left(4);
    s[26..44].rotate_left(8);
    36
}

#[test]
fn late_definition_result_and_late_metadata_cannot_attest() {
    let data = (Some(capture(None)), None, VALUES);
    let proof = exercise_leg(&fixture(), data, |_| 11, [HOLD; 2], TestClock::LateResult);
    assert!(proof.is_empty());
    let tree = distinct();
    for (send, values) in [(4, [BAR_VALUES, LINE_VALUES]), (44, [BAR_VALUES; 2])] {
        let data = (Some(capture(None)), None, values);
        let timing = TestClock::LateSend(send);
        assert!(exercise_leg(tree.path(), data, |_| send, [HOLD; 2], timing).is_empty());
    }
}

#[test]
fn comparison_keeps_the_first_cause_and_prints_its_own_counts() {
    let tree = distinct();
    let data = || (Some(capture(None)), None, VALUES);
    for (reply_index, reply, diagnostic) in [
        (
            14,
            HttpReply::status(403).bytes(b"private-sentinel"),
            TestClock::Diagnostic(
                "not permitted",
                [16, 2, 0, 2, 2, 0, 0, 0, 0, 0, 1500, 27_800],
            ),
        ),
        (
            9,
            HttpReply::status(0),
            TestClock::Diagnostic(
                "service evidence unavailable",
                [10, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 18_800],
            ),
        ),
        (
            11,
            history("2031-02-03T04:05:08Z"),
            TestClock::Diagnostic(
                "changed during the run",
                [12, 0, 0, 2, 2, 0, 0, 0, 0, 0, 0, 21_800],
            ),
        ),
    ] {
        exercise_leg(
            tree.path(),
            data(),
            |steps| {
                steps[reply_index].2 = reply;
                if reply_index == 14 {
                    steps[15].2 = history("2031-02-03T04:05:08Z");
                }
                if reply_index == 14 {
                    16
                } else {
                    reply_index + 1
                }
            },
            [HOLD; 2],
            diagnostic,
        );
    }
    exercise_leg(tree.path(), data(), |_| 11, [HOLD; 2], TestClock::LateState);
}

fn pilot_record() -> Value {
    let mut record = capture(None);
    let bar = record["pages"][0]["visuals"][1].clone();
    for field in ["columns", "grainKeys", "rows"] {
        record["pages"][0]["visuals"][2][field] = bar[field].clone();
    }
    record
}

fn answer_scalar(steps: &mut Vec<Step>) {
    let cell = raw([vec![], 5197.681_f64.to_le_bytes().to_vec()]);
    steps[14].2 = stream(&[("[value0]", Kind::Float)], 1, &[cell]);
    let cheap = steps[15..18].to_vec();
    steps.splice(18..18, cheap);
}

#[test]
fn live_dispatch_writes_the_three_legs_and_discards_provisional_verdicts_on_drift() {
    let root = fixture();
    let values = [BAR_VALUES; 2];
    let original = pilot_record();
    let mut changed = original.clone();
    changed["pages"][0]["visuals"][2]["rows"][2]["cells"][1] = json!("200");
    let run = |record, alter: fn(&mut Vec<Step>) -> usize, verdicts, closes, cause| {
        exercise_card(
            &root,
            (record, None, values),
            alter,
            verdicts,
            TestClock::Dispatch {
                target: ["AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA", R, M],
                closes,
                cause,
                accounting: None,
            },
        );
    };
    let scalar = |steps: &mut Vec<Step>| {
        answer_scalar(steps);
        47
    };
    let missing = (Outcome::ProducedNotCompared, Some(Reason::NoRecord));
    run(
        Some(original.clone()),
        |steps| {
            let mut item = steps[0].2.json_body();
            item["displayName"] = json!("private-sentinel");
            steps[0].2 = json_reply(item);
            answer_scalar(steps);
            47
        },
        [UNDECIDED, MATCH, MATCH],
        true,
        None,
    );
    run(
        None,
        |steps| {
            let cell = raw([vec![], 5197.681_f64.to_le_bytes().to_vec()]);
            steps[14].2 = stream(&[("[value0]", Kind::Float)], 1, &[cell]);
            without_counts(steps)
        },
        [missing; 3],
        true,
        None,
    );
    run(
        Some(changed.clone()),
        scalar,
        [UNDECIDED, MATCH, FAIL],
        true,
        None,
    );
    run(
        Some(changed),
        |steps| {
            answer_scalar(steps);
            steps[45].2 = change([1, 0, 0], None);
            46
        },
        [HOLD; 3],
        true,
        Some("changed during the run"),
    );
    run(
        None,
        |steps| {
            steps[14].2 = HttpReply::status(200).bytes(
                &rfm_fabric::encoding::base64_decode(include_str!(
                    "../../../../../../packages/kit/testdata/refusal.arrow.b64"
                ))
                .unwrap(),
            );
            without_counts(steps)
        },
        [
            (Outcome::ProducedValuesFailed, Some(Reason::AppQueryRefused)),
            missing,
            missing,
        ],
        true,
        None,
    );
    for (index, id, request, mut target) in [
        (0, W, 0, [W, R, M]),
        (1, R, 0, [W, R, M]),
        (2, M, 1, [W, R, M]),
    ] {
        target[index] = ID;
        exercise_card(
            &root,
            (Some(original.clone()), None, values),
            |steps| {
                steps[request].0 = steps[request].0.replace(id, &ID.to_ascii_lowercase());
                request + 1
            },
            [HOLD; 3],
            TestClock::Dispatch {
                target,
                closes: false,
                cause: Some("service evidence unavailable"),
                accounting: None,
            },
        );
    }
}

#[test]
fn live_dispatch_settles_without_a_cause_for_a_capture_of_another_report() {
    let mut record = pilot_record();
    record["report"]["id"] = json!(ID);
    exercise_card(
        &fixture(),
        (Some(record), None, [BAR_VALUES; 2]),
        |steps| {
            let cell = raw([vec![], 5197.681_f64.to_le_bytes().to_vec()]);
            steps[14].2 = stream(&[("[value0]", Kind::Float)], 1, &[cell]);
            without_counts(steps)
        },
        [HOLD; 3],
        TestClock::Dispatch {
            target: [W, R, M],
            closes: true,
            cause: None,
            accounting: None,
        },
    );
}

#[test]
fn live_dispatch_settles_with_a_chart_error_and_prints_its_cause() {
    settled_chart_hold(Some("service evidence unavailable"), |steps| {
        steps[21].2 = HttpReply::status(500);
        steps.drain(25..29);
        43
    });
}

#[test]
fn live_dispatch_settles_with_an_unusable_group_count_and_no_cause() {
    settled_chart_hold(None, |steps| {
        steps[25].2 = stream(
            &[("[GroupCount]", Kind::Float)],
            1,
            &[raw([vec![], 3f64.to_le_bytes().to_vec()])],
        );
        47
    });
}

fn settled_chart_hold(cause: Option<&'static str>, alter: impl FnOnce(&mut Vec<Step>) -> usize) {
    exercise_card(
        &fixture(),
        (Some(pilot_record()), None, [BAR_VALUES; 2]),
        |steps| {
            answer_scalar(steps);
            alter(steps)
        },
        [UNDECIDED, UNDECIDED, MATCH],
        TestClock::Dispatch {
            target: [W, R, M],
            closes: true,
            cause,
            accounting: None,
        },
    );
}

#[test]
fn live_dispatch_reports_copy_age_and_sign_in_holds() {
    for (cause, sent) in [
        ("local project differs from the published copy", 11),
        ("capture is older than the published data", 14),
        ("not signed in", 1),
    ] {
        let mut record = pilot_record();
        if sent == 14 {
            record["pages"][0]["visuals"][1]["provenance"]["observedAt"] =
                json!("2031-02-03T04:05:17Z");
        }
        exercise_card(
            &fixture(),
            (Some(record), None, [BAR_VALUES; 2]),
            |steps| {
                if sent == 11 {
                    steps[9].2 = change_part(
                        &steps[9].2,
                        "definition/version.json",
                        &json!({"version":"9.9.9"}),
                    );
                } else if sent == 1 {
                    steps[0].2 = HttpReply::status(401);
                }
                sent
            },
            [HOLD; 3],
            TestClock::Dispatch {
                target: [W, R, M],
                closes: false,
                cause: Some(cause),
                accounting: None,
            },
        );
    }
}

#[test]
fn live_dispatch_reports_model_quota_and_deadline_holds() {
    let tree = project::copy_fixture();
    let file = tree
        .path()
        .join("Invented.SemanticModel/definition/model.tmdl");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(file, format!("{text}\nrole SyntheticReader\n")).unwrap();
    for (probe, root, stop) in [
        (DispatchProbe::Model, tree.path().to_path_buf(), 11),
        (DispatchProbe::Paused, fixture(), 13),
        (DispatchProbe::Deadline, fixture(), 11),
    ] {
        exercise_card(
            &root,
            (Some(pilot_record()), None, [BAR_VALUES; 2]),
            |_| stop,
            [HOLD; 3],
            TestClock::DispatchProbe(probe),
        );
    }
}

#[test]
fn live_dispatch_reports_missing_definition_evidence_and_the_shared_query_retry_cap() {
    let root = fixture();
    let prove = |alter: fn(&mut Vec<Step>) -> usize, counts| {
        exercise_card(
            &root,
            (Some(pilot_record()), None, [BAR_VALUES; 2]),
            alter,
            [HOLD; 3],
            TestClock::Dispatch {
                target: [W, R, M],
                closes: false,
                cause: Some("service evidence unavailable"),
                accounting: Some(counts),
            },
        );
    };
    prove(
        |steps| {
            steps[10].2 = HttpReply::status(0);
            11
        },
        [2, 1, 0, 0, 0],
    );
    prove(
        |steps| {
            let op = operation(0);
            steps[9].2 = HttpReply::status(202)
                .header("Retry-After", "1")
                .header("x-ms-operation-id", op.rsplit('/').next().unwrap());
            steps[11] = Step(op, "GET", HttpReply::status(0));
            12
        },
        [2, 2, 1, 0, 0],
    );
    prove(
        |steps| {
            answer_scalar(steps);
            let failure = || {
                HttpReply::status(502)
                    .header("Retry-After", "1")
                    .bytes(b"private-sentinel")
            };
            steps[17].2 = failure();
            let (path, method) = (steps[13].0.clone(), steps[13].1);
            steps.splice(
                13..13,
                [
                    Step(path.clone(), method, failure()),
                    Step(path, method, failure()),
                ],
            );
            20
        },
        [2, 2, 0, 0, 2],
    );
}

#[test]
fn guarded_capture_holds_preserve_evidence_without_lookup_or_send() {
    let mut native = capture(None);
    for kind in ["report", "model"] {
        native[kind]["revision"] = json!("0".repeat(64));
    }
    let time = "/pages/0/visuals/1/provenance/observedAt";
    let with_time = |time_value| {
        let mut record = native.clone();
        *record.pointer_mut(time).unwrap() = time_value;
        serde_json::to_vec(&record).unwrap()
    };
    let mut unowned = native.clone();
    for (visual, reason) in unowned["pages"][0]["visuals"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([
            "captureFailed",
            "unbound",
            "ambiguousResult",
            "captureFailed",
        ])
    {
        visual["status"] = json!("failed");
        visual["reason"] = json!(reason);
        visual["rows"] = json!([]);
        visual["window"] = Value::Null;
        visual["provenance"] = json!({"channel":"pageResult","binding":"none","observedAt":null});
    }
    let mut partial = native.clone();
    partial["pages"][0]["visuals"][2] = unowned["pages"][0]["visuals"][2].clone();
    let mut absent = unowned.clone();
    absent["pages"][0]["visuals"]
        .as_array_mut()
        .unwrap()
        .remove(2);
    absent["pages"][0]["sdkVisualCount"] = json!(3);
    use Reason::{AmbiguousResult, CaptureFailed, NoRecord, RevisionMismatch, Unbound};
    use ReportEvidenceStatus::{Available, Invalid, Missing};
    for (case, bytes, status, reasons, sends) in [
        (
            "bad JSON",
            Some(b"{".to_vec()),
            Invalid,
            [CaptureFailed; 3],
            0,
        ),
        (
            "bad time",
            Some(with_time(json!("bad time"))),
            Invalid,
            [CaptureFailed; 3],
            0,
        ),
        (
            "missing time",
            Some(with_time(Value::Null)),
            Invalid,
            [CaptureFailed; 3],
            0,
        ),
        (
            "no owners",
            Some(serde_json::to_vec(&unowned).unwrap()),
            Available,
            [CaptureFailed, Unbound, AmbiguousResult],
            0,
        ),
        (
            "absent visual",
            Some(serde_json::to_vec(&absent).unwrap()),
            Available,
            [CaptureFailed, Unbound, NoRecord],
            0,
        ),
        (
            "some owners",
            Some(serde_json::to_vec(&partial).unwrap()),
            Available,
            [RevisionMismatch; 3],
            1,
        ),
        (
            "fixture alias",
            Some(CAPTURE.to_vec()),
            Available,
            [RevisionMismatch; 3],
            0,
        ),
        ("no file", None, Missing, [RevisionMismatch; 3], 1),
    ] {
        let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let path = out.path().join("observed.json");
        let evidence = bytes.as_ref().map(|data| {
            fs::write(&path, data).unwrap();
            path
        });
        let server = FakeServer::handle(|_| HttpReply::status(403));
        let calls = Arc::new(Tokens::default());
        let looked_up = calls.clone();
        let clock = Arc::new(FakeClock::new());
        let session = ReadSession::stand_in(clock.clone(), move |audience| {
            looked_up.0.lock().unwrap().push(audience);
            AccessToken::new(bearer(audience))
        });
        let http = HttpClient::new(calls.clone());
        let service = Service {
            fabric: &FabricClient::with_base_url(http.clone(), server.base()),
            pbi: &PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg")),
            target: &Target::parse(W, R, M).unwrap(),
            session: &session,
            checkpoint: &|_| {},
            extra_reply: false,
        };
        let dest = out.path().join("card");
        let entry = fixture().join("invented_comparison.pbip");
        let mut lines = vec![];
        let exit = dispatch_live(
            &super::super::Args {
                project: entry,
                out: dest.clone(),
                capture: evidence,
            },
            |input, capture| {
                clock.sleep(Duration::from_millis(7));
                compare_for_live(input, capture, &service, |line| lines.push(line.to_owned()))
            },
        )
        .unwrap();
        assert_eq!(
            calls.0.lock().unwrap().len(),
            sends,
            "lookup count for {case}"
        );
        assert_eq!(server.requests().len(), sends, "wire count for {case}");
        if sends == 0 {
            assert_eq!(lines.len(), 2, "{case}");
            assert_eq!(lines[0], "capture cannot be used", "{case}");
            let (summary, elapsed) = lines[1].rsplit_once(", elapsed ").unwrap();
            assert_eq!(
                summary,
                "Power BI comparison: base requests 0 (DAX 0), definition follow-ups 0, \
                 definition requests sent 0, definition replies 0, operations accepted 0, \
                 operations finished 0, metadata retries 0, query retries 0, quota wait 0 ms, \
                 slowest query 0 ms",
                "{case}"
            );
            assert!(elapsed.strip_suffix(" ms").unwrap().parse::<u64>().unwrap() >= 7);
        } else {
            assert_eq!(
                lines[0], "Power BI comparison: checking published evidence",
                "{case}"
            );
            assert_eq!(lines[1], "not permitted", "{case}");
        }
        assert_eq!(exit, std::process::ExitCode::from(5), "{case}");
        assert!(dest.join("scorecard.json").is_file() && dest.join("scorecard.html").is_file());
        assert!(!dest.join("run.unfinished").exists());
        let finished: RunScorecard =
            serde_json::from_slice(&fs::read(dest.join("scorecard.json")).unwrap()).unwrap();
        assert_eq!(finished.result, RunResult::NotFullyCompared, "{case}");
        let ScorecardSource::Report { report } = finished.source else {
            panic!("report card");
        };
        assert_eq!(report.evidence_status, status, "{case}");
        assert_eq!(
            report.capture_digest,
            bytes.as_deref().map(rfm_run::util::sha256),
            "{case}"
        );
        let visual = |id| {
            let key = format!("{PAGE}/{id}");
            report
                .visuals
                .iter()
                .find(|visual| visual.id == key)
                .unwrap()
        };
        for (id, reason) in [SCALAR, BAR, LINE].into_iter().zip(reasons) {
            assert_eq!(
                (visual(id).outcome, visual(id).reasons.as_slice()),
                (Outcome::ProducedNotCompared, &[reason][..]),
                "held visual reason for {case}"
            );
        }
        assert_eq!(visual(REFUSED).outcome, Outcome::NotProduced);
        assert_eq!(
            visual(REFUSED).refusal_code.as_deref(),
            Some("typeNotMapped")
        );
        assert_eq!(
            report
                .page_scope
                .iter()
                .map(|p| (p.id.as_str(), p.in_scope))
                .collect::<Vec<_>>(),
            [(PAGE, true)]
        );
        assert_eq!(report.visuals.len(), 4);
    }
}

#[test]
fn guarded_comparison_checks_a_real_stale_owner_time_against_history() {
    let mut record = pilot_record();
    record["pages"][0]["visuals"][1]["provenance"]["observedAt"] = json!("2031-02-03T04:05:17Z");
    exercise_leg(
        &fixture(),
        (Some(record), None, [BAR_VALUES; 2]),
        |_| 14,
        [HOLD; 2],
        TestClock::GuardedStale,
    );
}

#[test]
fn late_query_quota_stops_the_app_send() {
    late_query_quota(21, &[21, 23], [23, 4, 0, 2, 2, 0, 0, 0, 0, 0, 1500, 38_300]);
}

#[test]
fn late_query_quota_stops_the_post_app_change_send() {
    late_query_quota(22, &[24], [24, 5, 0, 2, 2, 0, 0, 0, 0, 0, 1500, 39_800]);
}

#[test]
fn late_query_quota_stops_the_close_send() {
    late_query_quota(45, &[45], [45, 12, 0, 4, 4, 0, 0, 0, 0, 0, 1500, 71_300]);
}

fn late_query_quota(arm: usize, blocked: &'static [u64], numbers: [u64; 12]) {
    exercise_leg(
        &fixture(),
        (Some(pilot_record()), None, [BAR_VALUES; 2]),
        |steps| {
            answer_scalar(steps);
            if arm == 21 {
                steps.remove(arm);
            }
            numbers[0] as usize
        },
        [HOLD; 2],
        TestClock::LatePending(arm, blocked, numbers),
    );
}

#[test]
fn settled_comparison_labels_the_retry_and_quota_wait_and_has_no_cause() {
    let records = exercise_leg(
        &fixture(),
        (Some(pilot_record()), None, [BAR_VALUES; 2]),
        |steps| {
            answer_scalar(steps);
            let Step(path, method, _) = &steps[0];
            steps.insert(
                0,
                Step(
                    path.clone(),
                    method,
                    HttpReply::status(502).header("Retry-After", "1"),
                ),
            );
            48
        },
        [MATCH; 2],
        TestClock::Settled,
    );
    assert_eq!(records.len(), 6);
}

#[test]
fn a_recorded_pause_prevents_the_opening_query_and_keeps_its_cause() {
    assert!(
        exercise_leg(
            &fixture(),
            (Some(pilot_record()), None, [BAR_VALUES; 2]),
            |_| 13,
            [HOLD; 2],
            TestClock::RecordedPause,
        )
        .is_empty()
    );
}

fn change_part(reply: &HttpReply, path: &str, value: &Value) -> HttpReply {
    let mut envelope = reply.json_body();
    let part = envelope["definition"]["parts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["path"] == path)
        .unwrap();
    part["payload"] = json!(base64_encode(&serde_json::to_vec(value).unwrap()));
    json_reply(envelope)
}

#[test]
fn comparison_distinguishes_opening_definition_mismatch_from_observed_drift() {
    let local = "local project differs from the published copy";
    let drift = "changed during the run";
    for (index, stop, change, diagnostic) in [
        (
            9,
            11,
            "normalized",
            TestClock::Diagnostic(local, [11, 0, 0, 2, 2, 0, 0, 0, 0, 0, 0, 20_300]),
        ),
        (
            41,
            43,
            "normalized",
            TestClock::DiagnosticClosing(drift, [43, 12, 0, 4, 4, 0, 0, 0, 0, 0, 1500, 68_300]),
        ),
        (
            41,
            43,
            "raw",
            TestClock::DiagnosticClosing(drift, [43, 12, 0, 4, 4, 0, 0, 0, 0, 0, 1500, 68_300]),
        ),
        (
            17,
            18,
            "epoch",
            TestClock::Diagnostic(drift, [18, 3, 0, 2, 2, 0, 0, 0, 0, 0, 1500, 30_800]),
        ),
        (
            45,
            46,
            "epoch",
            TestClock::DiagnosticClosing(drift, [46, 13, 0, 4, 4, 0, 0, 0, 0, 0, 1500, 72_800]),
        ),
    ] {
        assert!(exercise_leg(
            &fixture(), (Some(pilot_record()), None, [BAR_VALUES; 2]),
            |steps| {
                answer_scalar(steps);
                steps[index].2 = match change {
                    "normalized" => change_part(&steps[index].2, "definition/version.json", &json!({"version":"9.9.9"})),
                    "raw" => change_part(&steps[index].2, ".platform", &json!({"metadata":{"type":"Report","displayName":"Synthetic changed label"}})),
                    _ => self::change([0, 1, 0], None),
                };
                stop
            },
            [HOLD; 2], diagnostic,
        ).is_empty(), "{change} at {index}");
    }
}

#[test]
fn comparison_reports_stale_or_unobserved_capture_before_app_reads() {
    for observed in [true, false] {
        let mut record = pilot_record();
        if observed {
            record["pages"][0]["visuals"][1]["provenance"]["observedAt"] =
                json!("2031-02-03T04:05:17Z");
        } else {
            for visual in record["pages"][0]["visuals"].as_array_mut().unwrap() {
                visual["status"] = json!("failed");
                visual["reason"] = json!("captureFailed");
                visual["rows"] = json!([]);
                visual["window"] = Value::Null;
                visual["provenance"] =
                    json!({"channel":"pageResult","binding":"none","observedAt":null});
            }
        }
        let timing = TestClock::Diagnostic(
            "capture is older than the published data",
            [14, 1, 0, 2, 2, 0, 0, 0, 0, 0, 1500, 24_800],
        );
        assert!(
            exercise_leg(
                &fixture(),
                (Some(record), None, [BAR_VALUES; 2]),
                |_| 14,
                [HOLD; 2],
                timing
            )
            .is_empty()
        );
    }
}

#[test]
fn comparison_reports_matched_model_with_roles_or_nonimport_storage_as_unsupported() {
    for role in [true, false] {
        let tree = project::copy_fixture();
        let root = tree.path();
        let definition = root.join("Invented.SemanticModel/definition");
        let file = definition.join(if role {
            "model.tmdl"
        } else {
            "tables/Invented.tmdl"
        });
        let text = fs::read_to_string(&file).unwrap();
        let changed = if role {
            format!("{text}\nrole SyntheticReader\n")
        } else {
            text.replace("mode: import", "mode: directQuery")
        };
        fs::write(file, changed).unwrap();
        assert!(
            exercise_leg(
                root,
                (Some(pilot_record()), None, [BAR_VALUES; 2]),
                |_| 11,
                [HOLD; 2],
                TestClock::ModelFixture
            )
            .is_empty()
        );
    }
}

#[test]
fn returned_model_connection_parts_and_change_status_must_agree() {
    let tree = distinct();
    let root = tree.path();
    toy(root, 2, json_reply(json!([R, M, "PBIR"])), 3, [HOLD; 2]);
    let mut ds = dataset();
    ds["queryScaleOutSettings"] = json!([0]);
    toy(root, 3, json_reply(ds), 4, [HOLD; 2]);
    for how in [
        "wrong connection",
        "missing report part",
        "extra report part",
    ] {
        assert!(exercise(root, capture(None), None, [BAR_VALUES, LINE_VALUES], |s| {
            let mut def = s[9].2.json_body();
            let parts = def["definition"]["parts"].as_array_mut().unwrap();
            match how {
                "wrong connection" => {
                    let part = parts.iter_mut().find(|p| p["path"] == "definition.pbir").unwrap();
                    let decoded = rfm_fabric::encoding::base64_decode(part["payload"].as_str().unwrap()).unwrap();
                    let mut pbir: Value = serde_json::from_slice(&decoded).unwrap();
                    pbir["datasetReference"]["byConnection"]["connectionString"] = json!(format!("semanticModelId={R}"));
                    part["payload"] = json!(base64_encode(&serde_json::to_vec(&pbir).unwrap()));
                }
                "missing report part" => parts.retain(|p| p["path"] != "definition/pages/e2000000000000000000/visuals/e2000000000000000004/visual.json"),
                _ => parts.push(json!({"path":"definition/extra.json","payloadType":"InlineBase64","payload":base64_encode(b"{}")})),
            }
            s[9].2 = json_reply(def);
            11
        }, [HOLD; 2]).is_empty(), "{how}");
    }
    toy(
        root,
        13,
        change([0; 3], None).with_status(206),
        14,
        [HOLD; 2],
    );
}

#[test]
fn moved_model_with_the_same_part_count_is_not_admitted() {
    let tree = project::copy_fixture();
    let root = tree.path();
    let entry = root.join("invented_comparison.pbip");
    fs::rename(
        root.join("Invented.SemanticModel"),
        root.join("Renamed.SemanticModel"),
    )
    .unwrap();
    let binding = root.join("Invented.Report/definition.pbir");
    let original = fs::read_to_string(&binding).unwrap();
    fs::write(
        binding,
        original.replace("../Invented.SemanticModel", "../Renamed.SemanticModel"),
    )
    .unwrap();

    let opened = at_entry(&entry, ComparisonProject::open).unwrap().unwrap();
    assert_eq!(opened.definition_parts().count(), 13);
    let out = root.join("card");
    let report = input(&entry, &out, ReportCapture::Missing);
    let result = compare_ready(&report, None, |_| {
        panic!("renamed model reached the comparison")
    });
    assert!(matches!(result, Err(Error::Step(cause)) if cause == "project not supported"));
}

#[test]
fn matching_modified_definitions_and_unreadable_capture_never_reach_lookup() {
    let tree = project::copy_fixture();
    let root = tree.path();
    let entry = root.join("invented_comparison.pbip");
    for modified in [false, true] {
        let absent = entry.with_extension("missing");
        let capture = if modified {
            let path = root.join("Invented.Report/definition/version.json");
            let old = fs::read_to_string(&path).unwrap();
            fs::write(path, format!("{old} ")).unwrap();
            None
        } else {
            Some(absent)
        };
        let dest = root.join(if modified { "modified" } else { "unreadable" });
        let run = dispatch_live(
            &super::super::Args {
                project: entry.clone(),
                out: dest.clone(),
                capture,
            },
            |input, bytes| {
                compare_ready(input, bytes, |_| {
                    panic!("unadmitted input reached service callback")
                })
            },
        );
        let cause = run.unwrap_err().to_string();
        if modified {
            assert_eq!(cause, "project not supported");
        } else {
            assert!(cause.starts_with("cannot read report capture"));
        }
        assert!(dest.join("run.unfinished").is_file());
        assert!(!dest.join("scorecard.json").exists() && !dest.join("scorecard.html").exists());
    }
}

#[test]
fn clock_expires_after_real_app_projection_count_projection_and_replay() {
    let tree = distinct();
    for (phase, send, millis, verdict) in [
        ("app", 19, 28_499, MATCH),
        ("app", 19, 28_500, UNDECIDED),
        ("count", 23, 28_499, MATCH),
        ("count", 23, 28_500, UNDECIDED),
        ("count", 23, 28_501, UNDECIDED),
        ("settle", 44, 170_200, HOLD),
    ] {
        let proof = exercise_leg(
            tree.path(),
            (Some(capture(None)), None, VALUES),
            |s| {
                if phase == "app" && verdict == UNDECIDED {
                    s.drain(22..26);
                    40
                } else {
                    44
                }
            },
            [verdict, if verdict == HOLD { HOLD } else { MATCH }],
            TestClock::Advance(phase, send, millis),
        );
        assert_eq!(proof.is_empty(), verdict == HOLD);
    }
}

#[test]
fn date64_midnight_is_not_capture_date_through_the_join() {
    let tree = distinct();
    let mut record = capture(None);
    let bar = &mut record["pages"][0]["visuals"][1];
    bar["columns"][0]["type"] = json!("date");
    for (i, row) in bar["rows"].as_array_mut().unwrap().iter_mut().enumerate() {
        row["cells"][0] = json!(format!("1970-01-0{}", i + 2));
    }
    for kind in [Kind::Date32, Kind::Date64] {
        let date = matches!(kind, Kind::Date32);
        let bytes = if date {
            [1i32, 2, 3].map(i32::to_le_bytes).concat()
        } else {
            [1i64, 2, 3]
                .map(|day| (day * 86_400_000).to_le_bytes())
                .concat()
        };
        let outcome = if date { MATCH } else { UNDECIDED };
        exercise(
            tree.path(),
            record.clone(),
            None,
            VALUES,
            |s| {
                s[18].2 = stream(
                    &[("[group0]", kind), ("[value0]", Kind::Float)],
                    3,
                    &[
                        raw([vec![], bytes]),
                        raw([vec![], BAR_VALUES.map(f64::to_le_bytes).concat()]),
                    ],
                );
                if date {
                    44
                } else {
                    s.remove(22);
                    43
                }
            },
            [outcome, MATCH],
        );
    }
}

#[test]
fn grouped_match_needs_a_complete_nonnegative_integer_count() {
    let tree = distinct();
    let single =
        |kind, bytes: Vec<u8>| stream(&[("[GroupCount]", kind)], 1, &[raw([vec![], bytes])]);
    let extra = [("[GroupCount]", Kind::Int8), ("extra", Kind::Int8)];
    for reply in [
        HttpReply::status(403),
        single(Kind::Float, 3f64.to_le_bytes().to_vec()),
        single(Kind::Int8, vec![255]),
        stream(
            &[("[GroupCount]", Kind::Int8)],
            1,
            &[(1, vec![Buffer::Raw(vec![0]), Buffer::Raw(vec![0])])],
        ),
        stream(
            &[("[GroupCount]", Kind::Int8)],
            10_001,
            &[raw([vec![], vec![3; 10_001]])],
        ),
        stream(&extra, 1, &[raw([vec![], vec![3]]), raw([vec![], vec![0]])]),
    ] {
        toy(tree.path(), 22, reply, 44, [UNDECIDED, MATCH]);
    }
}

#[test]
#[rustfmt::skip]
fn comparison_uses_the_earliest_observation_and_refuses_fixture_ids() {
    let tree = distinct();
    let root = tree.path();
    let values = [BAR_VALUES, LINE_VALUES];
    let mut record = capture(None);
    record["pages"][0]["visuals"][1]["provenance"]["observedAt"] = json!("2031-02-03T04:05:17Z");
    assert!(exercise(root, record.clone(), None, values, |_| 14, [HOLD; 2]).is_empty());
    exercise(root, record, None, values, |s| {
        for i in [4, 11, 15, 19, 23, 27, 31, 40] { s[i].2 = history("2031-02-03T04:05:06.999Z"); }
        44
    }, [MATCH; 2]);
    let mut alias = capture(None);
    alias["idForm"] = json!("fixtureAlias");
    assert!(exercise(root, alias, None, values, |_| 14, [HOLD; 2]).is_empty());
}

#[test]
#[rustfmt::skip]
fn disagreement_with_attested_capture_scope_never_counts() {
    let tree = distinct();
    for (path, value) in [
        ("/report/id", W.into()), ("/model/id", W.into()),
        ("/report/revision", "0".repeat(64)), ("/model/revision", "0".repeat(64)),
        ("/model/dataEpoch", EPOCH.replacen("12345678", "22345678", 1)),
    ] {
        let mut record = capture(None);
        *record.pointer_mut(path).unwrap() = json!(value);
        assert_eq!(exercise(tree.path(), record, None, VALUES, |s| without_counts(s), [HOLD; 2]).len(), 3, "{path}");
    }
}

#[test]
fn closing_replicas_must_still_be_zero() {
    let tree = distinct();
    let mut reply = dataset();
    reply["queryScaleOutSettings"]["maxReadOnlyReplicas"] = json!(1);
    toy(tree.path(), 43, json_reply(reply), 44, [HOLD; 2]);
}

const fn held(reason: Reason) -> Verdict {
    (Outcome::ProducedNotCompared, Some(reason))
}

#[test]
fn opening_pending_quota_and_extra_replay_cannot_attest() {
    let tree = distinct();
    for (timing, sends) in [(TestClock::Pending, 13), (TestClock::ExtraReply, 44)] {
        let data = (Some(capture(None)), None, VALUES);
        assert!(exercise_leg(tree.path(), data, |_| sends, [HOLD; 2], timing).is_empty());
    }
}

#[test]
#[rustfmt::skip]
fn missing_invalid_and_stale_observations_keep_their_card_precedence() {
    let tree = distinct();
    let root = tree.path();
    let cases = [
        ("bad time", "/pages/0/visuals/1/provenance/observedAt", json!("invalid"), Reason::CaptureFailed),
        ("missing time", "/pages/0/visuals/1/provenance/observedAt", Value::Null, Reason::CaptureFailed),
        ("bad owner", "/pages/0/visuals/1/provenance/binding", json!("none"), Reason::CaptureFailed),
        ("fixture with bad state", "/idForm", json!("fixtureAlias"), Reason::RevisionMismatch),
        ("old epoch", "/model/dataEpoch", json!(EPOCH.replacen("12345678", "22345678", 1)), Reason::RevisionMismatch),
        ("wrong id and missing page", "/report/id", json!(W), Reason::RevisionMismatch),
        ("missing page", "/pages/0/pageId", json!("other"), Reason::NoRecord),
        ("bad state", "/pages/0/state/viewport/value", json!([640, 480]), Reason::UnsupportedState),
    ];
    for (case, field, value, reason) in cases {
        let mut record = capture(None);
        *record.pointer_mut(field).unwrap() = value;
        if matches!(case, "wrong id and missing page" | "missing page") {
            record["pages"][0]["pageId"] = json!("other");
            record["pages"][0]["state"]["filters"]["value"][0]["ownerId"] = json!("other");
        }
        if matches!(case, "bad state" | "fixture with bad state" | "bad time") {
            record["pages"][0]["state"]["viewport"]["value"] = json!([640, 480]);
        }
        let state: State = serde_json::from_value(record["pages"][0]["state"].clone()).unwrap();
        record["pages"][0]["stateKey"] = json!(state.key().unwrap());
        let n = if case == "fixture with bad state" { 14 } else { 36 };
        assert_eq!(exercise_card(
            root, (Some(record), None, VALUES), |s| if n == 14 { n } else { without_counts(s) },
            [held(reason); 3], TestClock::Plain,
        ).len(), if n == 14 { 0 } else { 3 }, "{case}");
    }
}

#[test]
fn every_bad_app_reply_still_checks_history_link_and_change_row() {
    let tree = distinct();
    let refusal = || {
        HttpReply::status(200).bytes(
            &rfm_fabric::encoding::base64_decode(include_str!(
                "../../../../../../packages/kit/testdata/refusal.arrow.b64"
            ))
            .unwrap(),
        )
    };
    for failed_app in [
        HttpReply::status(401),
        HttpReply::status(200).bytes(b"cut"),
        refusal(),
    ] {
        for (i, drift) in [
            (19, history("2031-02-03T04:05:08Z")),
            (
                20,
                json_reply(json!({"id":R,"datasetId":W,"format":"PBIR"})),
            ),
            (21, change([1, 0, 0], None)),
            (21, change([0; 3], Some("-"))),
        ] {
            exercise(
                tree.path(),
                capture(None),
                None,
                VALUES,
                |s| {
                    s[18].2 = failed_app.clone();
                    s[i].2 = drift;
                    s.drain(22..26);
                    i + 1
                },
                [HOLD; 2],
            );
        }
    }
    let refused = (Outcome::ProducedValuesFailed, Some(Reason::AppQueryRefused));
    for (record, fallback) in [
        (None, held(Reason::NoRecord)),
        (Some(capture(None)), MATCH),
        (
            {
                let mut record = capture(None);
                record["pages"][0]["visuals"][1]["provenance"]["observedAt"] = Value::Null;
                Some(record)
            },
            held(Reason::CaptureFailed),
        ),
    ] {
        let scalar = if fallback == MATCH {
            UNDECIDED
        } else {
            fallback
        };
        exercise_card(
            tree.path(),
            (record, None, VALUES),
            |s| {
                s[18].2 = refusal();
                if fallback == MATCH {
                    s.drain(22..26);
                    40
                } else {
                    without_counts(s)
                }
            },
            [scalar, refused, fallback],
            TestClock::Plain,
        );
    }
}

#[test]
#[rustfmt::skip]
fn pilot_count_render_refusal_does_not_send_or_certify_a_group() {
    let tree = distinct();
    for path in [
        format!("{}/{BAR}/visual.json", project::VISUALS),
        "Invented.SemanticModel/definition/tables/Invented.tmdl".into(),
    ] {
        let path = tree.path().join(path);
        fs::write(&path, fs::read_to_string(&path).unwrap().replace("Bucket", "GroupCount")).unwrap();
    }
    let mut record: Value = serde_json::from_str(&capture(None).to_string().replace("Bucket", "GroupCount")).unwrap();
    record["pages"][0]["visuals"][1]["window"] = json!({
        "mode":"complete","offset":0,"shownDetailRows":3,"totalDetailRows":3,"sort":[],
        "requested":null,"basis":"noReduction"
    });
    assert_eq!(exercise_card(
        tree.path(), (Some(record), None, VALUES), |s| { s.remove(22); 43 },
        [UNDECIDED, UNDECIDED, MATCH], TestClock::RefusedCount,
    ).len(), 5);
}

#[test]
#[rustfmt::skip]
fn a_window_or_empty_pair_cannot_borrow_the_siblings_count() {
    let tree = distinct();
    for (case, outcome) in [
        ("window", held(Reason::Windowed)),
        ("empty", held(Reason::BothTablesEmpty)),
        ("reduced", held(Reason::ReductionPossible)),
    ] {
        let mut record = capture(None);
        let bar = &mut record["pages"][0]["visuals"][1];
        if case == "window" {
            bar["window"]["totalDetailRows"] = json!(4);
        } else {
            let shown = if case == "empty" { 0 } else { 2 };
            bar["rows"].as_array_mut().unwrap().truncate(shown);
            bar["window"]["shownDetailRows"] = json!(shown);
        }
        exercise_card(
            tree.path(), (Some(record), None, VALUES),
            |s| if case == "empty" {
                s[18].2 = stream(&[("[group0]", Kind::Int), ("[value0]", Kind::Float)], 0,
                    &[raw([vec![], vec![]]), raw([vec![], vec![]])]);
                s[22].2 = stream(&[("[GroupCount]", Kind::Int8)], 1, &[raw([vec![], vec![0]])]);
                44
            } else if case == "window" { s.drain(22..26); 40 } else { 44 },
            [UNDECIDED, outcome, MATCH], TestClock::Plain,
        );
    }
}

#[test]
fn strict_entry_dispatches_public_project_and_refuses_returned_changes() {
    let Some(sample) = rfm_testkit::samples::sample("power-bi", "ripbi") else {
        return;
    };
    let entry = sample.join("Revenue Opportunities.pbip");
    let local = at_entry(&entry, ComparisonProject::open).unwrap().unwrap();
    use rfm_powerbi::revision::DefinitionEntry;
    let [report, model] = DefinitionEntry::REVENUE_OPPORTUNITIES.prefixes();
    let definition = |prefix| {
        local
            .definition_parts()
            .filter_map(|(path, body)| {
                let path = path.strip_prefix(prefix)?;
                let payload = if path == "definition.pbir" {
                    let mut value: Value = serde_json::from_slice(body).unwrap();
                    value["datasetReference"] =
                        json!({"byConnection":{"connectionString":format!("semanticModelId={M}")}});
                    base64_encode(&serde_json::to_vec(&value).unwrap())
                } else {
                    base64_encode(body)
                };
                Some(json!({"path":path, "payloadType":"InlineBase64", "payload":payload}))
            })
            .collect::<Vec<_>>()
    };
    let pin_paths =
        include_str!("../../../../../powerbi/src/revision/definitions/first-sample.tsv");
    for (layout, cause) in [
        (false, "local project differs from the published copy"),
        (true, "service evidence unavailable"),
    ] {
        let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut steps = script(&local, None, VALUES);
        let mut report_parts = definition(report);
        for row in pin_paths.lines() {
            let (path, _) = row.split_once('\t').unwrap();
            let bytes = if path.contains("/BaseThemes/") {
                b"{\"name\":\"Stand-in\"}".to_vec()
            } else {
                fs::read(sample.join(report).join(path)).unwrap()
            };
            report_parts.push(
                json!({"path":path, "payloadType":"InlineBase64", "payload":base64_encode(&bytes)}),
            );
        }
        let mut model_parts = definition(model);
        if layout {
            model_parts.push(json!({"path":"diagramLayout.json", "payloadType":"InlineBase64", "payload":"e30="}));
        }
        steps[9].2 = json_reply(json!({"definition":{"format":"PBIR","parts":report_parts}}));
        steps[10].2 = json_reply(json!({"definition":{"format":"TMDL","parts":model_parts}}));
        let mut steps = steps.into_iter().take(11);
        let server = FakeServer::handle(move |request| {
            let step = steps.next().expect("sent past the opening refusals");
            assert_eq!(request.target, step.0);
            assert_eq!(request.method, step.1);
            step.2
        });
        let http = HttpClient::new(Arc::new(Tokens::default()));
        let target = Target::parse(W, R, M).unwrap();
        let service = Service {
            fabric: &FabricClient::with_base_url(http.clone(), server.base()),
            pbi: &PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg")),
            target: &target,
            session: &ReadSession::stand_in(Arc::new(FakeClock::new()), |a| {
                AccessToken::new(bearer(a))
            }),
            checkpoint: &|_| {},
            extra_reply: false,
        };
        let mut lines = vec![];
        let args = super::super::Args {
            project: entry.clone(),
            out: out.path().join("card"),
            capture: None,
        };
        let result = dispatch_live(&args, |input, bytes| {
            compare_for_live(input, bytes, &service, |line| lines.push(line.to_owned()))
        });
        assert_eq!(result.unwrap(), std::process::ExitCode::from(5));
        assert!(lines.iter().any(|line| line == cause), "{lines:?}");
        assert_eq!(server.requests().len(), 11);
        assert_eq!(service.session.counts().dax, 0);
        let score: Value =
            serde_json::from_slice(&fs::read(args.out.join("scorecard.json")).unwrap()).unwrap();
        assert_eq!(score["result"], "notFullyCompared");
        assert_eq!(score["report"]["rollup"]["expectedVisuals"], 7);
        assert_eq!(score["report"]["rollup"]["substantiveMatches"], 0);
        assert!(args.out.join("scorecard.html").is_file());
        println!("admitted new entry; {cause}; 11 reads; no DAX; finalized exit 5");
    }
}
