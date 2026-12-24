use std::{sync::Arc, time::Duration};

use rfm_fabric::{
    AccessToken, Audience, FabricClient, HttpClient, PowerBiClient, TokenProvider,
    attestation::Target, encoding::base64_encode, http::Clock,
};
use rfm_powerbi::{comparison::State, revision::Revision as Digest};

use super::transport::ipc::{self, Batch, Buffer, Kind, batch, raw, schema};
use super::*;
use crate::power_bi::bracket::stand_in::{FakeClock, FakeServer, Reply as HttpReply};
use crate::power_bi::{at_entry, bracket::Service};

const W: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
const R: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
const M: &str = "cccccccc-cccc-cccc-cccc-cccccccccccc";
const ID: &str = "12345678-9ABC-4DEF-8123-456789ABCDEF";
const EPOCH: &str = "12345678-9abc-4def-8123-456789abcdef/2031-02-03T04:05:06.000/2031-02-03T03:04:05.007/2031-02-03T03:04:05.125/-";
const STATEMENT: &str = r#"EVALUATE ROW("r", MAXX(INFO.PARTITIONS(), [RefreshedTime]), "m", MAXX(INFO.MODEL(), [ModifiedTime]), "s", MAXX(INFO.MODEL(), [StructureModifiedTime]), "v", MAXX(INFO.MODEL(), [VersionMarker]))"#;
const BAR_VALUES: [f64; 3] = [1730.991, 1732., 1734.69];
const LINE_VALUES: [f64; 3] = [1730.991, 1732., 100.];
type Verdict = (Outcome, Option<Reason>);
const MATCH: Verdict = (Outcome::ProducedValuesMatched, None);
const HOLD: Verdict = (Outcome::ProducedNotCompared, Some(Reason::RevisionMismatch));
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
    let mut fields = [("[r]", Kind::Date64), ("[m]", Kind::Date64), ("[s]", Kind::Date64), ("[v]", Kind::Int)];
    let mut columns = ["2031-02-03T04:05:06Z", "2031-02-03T03:04:05.007Z", "2031-02-03T03:04:05.125Z"]
        .into_iter().zip(delta).map(|(s, d)| {
            let ms = s.parse::<jiff::Timestamp>().unwrap().as_millisecond() + d;
            raw([vec![], ms.to_le_bytes().to_vec()])
        }).collect::<Vec<_>>();
    columns.push(match marker {
        None => (1, vec![Buffer::Raw(vec![0]), Buffer::Raw(vec![0; 8])]),
        Some(text) => {
            fields[3].1 = Kind::Text;
            raw([vec![], [0i32, text.len() as i32].map(i32::to_le_bytes).concat(), text.as_bytes().to_vec()])
        }
    });
    stream(&fields, 1, &columns)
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
                value["datasetReference"] = json!({"byConnection":{"connectionString":format!("semanticModelId={M}")}});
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
        get(workspace.clone(), json!({"id":W, "displayName":"Toy"})),
        item(R, "Report"), item(M, "SemanticModel"), report(), definition(pbir, "Toy"), definition(tmdl, "Toy"),
    ];
    let count = || stream(&[("[GroupCount]", Kind::Int)], 1, &[raw([vec![], 3i64.to_le_bytes().to_vec()])]);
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

#[derive(Default)]
struct Tokens(std::sync::Mutex<Vec<Audience>>);

impl TokenProvider for Tokens {
    fn token(&self, audience: Audience) -> Result<AccessToken, rfm_fabric::Error> {
        self.0.lock().unwrap().push(audience);
        Ok(AccessToken::new(bearer(audience)))
    }
}

fn bearer(audience: Audience) -> &'static str {
    match audience {
        Audience::Fabric => "fabric-test",
        Audience::PowerBi => "powerbi-test",
        _ => panic!("unexpected audience"),
    }
}

fn transcript(server: &FakeServer, tokens: &Tokens, steps: &[Step], n: usize) -> Vec<String> {
    let requests = server.requests();
    assert_eq!(requests.len(), n);
    let tokens = tokens.0.lock().unwrap();
    assert_eq!(tokens.len(), n);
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
        assert_eq!(tokens[i], audience);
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
            if matches!(i, 14 | 18 | 22 | 26 | 30) {
                dax.push(rfm_run::util::sha256(text.as_bytes()));
            } else {
                assert_eq!(text, STATEMENT);
            }
            println!("{i} {method} {path} {audience:?}: {text}");
        } else {
            assert!(actual.body.is_empty());
            println!("{i} {method} {path} {audience:?}");
        }
    }
    dax
}

fn exercise(
    root: &Path,
    mut record: Value,
    marker: Option<&str>,
    responses: [[f64; 3]; 2],
    alter: impl FnOnce(&mut [Step]) -> usize,
    expected: [Verdict; 2],
) -> Vec<String> {
    let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let entry = root.join("invented_comparison.pbip");
    let local = at_entry(&entry, ComparisonProject::open).unwrap().unwrap();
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
    let capture = out.path().join("capture.json");
    fs::write(&capture, serde_json::to_vec(&record).unwrap()).unwrap();
    let dest = out.path().join("card");
    let mut proof = Vec::new();
    let mut steps = script(&local, marker, responses);
    let n = alter(&mut steps);
    let server = FakeServer::start(steps.iter().map(|s| s.2.clone()).collect());
    let tokens = Arc::new(Tokens::default());
    let clock = Arc::new(FakeClock::new());
    let deadline = clock.now() + Duration::from_secs(60);
    let http = HttpClient::new(tokens.clone()).with_clock(clock);
    let pbi = PowerBiClient::with_base_url(http.clone(), &server.url("/v1.0/myorg"));
    let fabric = FabricClient::with_base_url(http, server.base());
    let target = Target::parse(W, R, M).unwrap();
    let service = Service {
        fabric: &fabric,
        pbi: &pbi,
        target: &target,
        deadline,
    };
    run_report(
        input(&entry, &dest, ReportCapture::File(&capture)),
        |input, bytes| {
            compare(input, bytes, |opened, evidence| {
                let (comparison, records) =
                    service.compare(opened, evidence, bytes, ("en-US", [1280, 720]));
                proof = records;
                comparison
            })
        },
    )
    .unwrap();
    let wire = transcript(&server, &tokens, &steps, n);
    let card: RunScorecard =
        serde_json::from_slice(&fs::read(dest.join("scorecard.json")).unwrap()).unwrap();
    let ScorecardSource::Report { report } = card.source else {
        panic!("report card")
    };
    let scalar = if expected == [HOLD; 2] {
        HOLD
    } else {
        (Outcome::ProducedNotCompared, Some(Reason::QueryNotRun))
    };
    for (id, (outcome, reason)) in
        [SCALAR, BAR, LINE]
            .into_iter()
            .zip([scalar, expected[0], expected[1]])
    {
        let v = report
            .visuals
            .iter()
            .find(|v| v.id == format!("{PAGE}/{id}"))
            .unwrap();
        assert_eq!((v.outcome, v.reasons.first().copied()), (outcome, reason));
        if (outcome, reason) == HOLD {
            assert_eq!((v.candidate_rows, v.independent_count), (None, None));
        }
    }
    if proof.len() == 5 {
        let unique: std::collections::BTreeSet<_> = proof.iter().collect();
        assert_eq!(unique.len(), 5);
        #[rustfmt::skip]
        let expected = [
                "c8b396e2dac2639d7ffe4c71d8b7472fb7f759f6c31d2c77610765ad50ffadee",
                "8a2312fe967c2e2d459bd8b52d1a5ecbd2345b72a425e7a0577fb86330093543",
                "8c3146d70b1fd22206268abf682422a0d872946ddefda7334e9c200d06be80ca",
                "0f662e8482b8fcb416177cb325c22622f24a3938086bfb95339590ac94440078",
                "87927d494477f9eff4eb1940dce01c17bcaf1b6ba229575d89fe0c5785fd6ad2",
        ];
        assert_eq!(wire, expected);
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
    let values = [BAR_VALUES, LINE_VALUES];
    for marker in [None, Some("marker")] {
        assert_eq!(exercise(root, capture(marker), marker, values, |_| 44, [MATCH; 2]).len(), 5);
    }
    exercise(root, capture(None), None, [LINE_VALUES, BAR_VALUES], |_| 44, [FAIL; 2]);
    exercise(root, capture(None), None, [BAR_VALUES; 2], |_| 44, [MATCH, FAIL]);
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
#[rustfmt::skip]
fn role_and_actual_wire_mismatch_cannot_send_a_query() {
    use rfm_fabric::{dax_requests::ExecuteDaxQueriesTransport, http::{Method, Request}};
    let tree = distinct();
    let path = tree.path().join("Invented.SemanticModel/definition/model.tmdl");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{original}\nrole Readers\n\tmodelPermission: read\n")).unwrap();
    assert!(exercise(tree.path(), capture(None), None, [BAR_VALUES, LINE_VALUES], |_| 11, [HOLD; 2]).is_empty());

    let server = FakeServer::start(vec![groups(BAR_VALUES)]);
    let tokens = Arc::new(Tokens::default());
    let clock = Arc::new(FakeClock::new());
    let deadline = clock.now() + Duration::from_secs(60);
    let http = HttpClient::new(tokens.clone()).with_clock(clock);
    let pbi = PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg"));
    let url = pbi.dataset_url(W, M, "executeDaxQueries");
    for (target, text) in [(M, "wrong dax"), (R, "expected dax")] {
        let transport = ExecuteDaxQueriesTransport::new(pbi.clone(), W, target);
        let answer = transport.bounded_table_checked(text, deadline, |r| {
            r.matches_arrow_query(&url, "expected dax")
        });
        assert!(answer.is_err());
    }
    assert!(tokens.0.lock().unwrap().is_empty());
    assert!(server.requests().is_empty());
    for (audience, body) in [
        (Audience::PowerBi, br#"{"query":"expected dax","args":[]}"#.as_slice()),
        (Audience::PowerBi, br#"{"query":"x","query":"expected dax"}"#),
        (Audience::Fabric, br#"{"query":"expected dax"}"#),
    ] {
        let request = Request::new(Method::Post, &url, audience)
            .bytes(body.to_vec())
            .header("Accept", "application/vnd.apache.arrow.stream")
            .header("content-type", "application/json");
        assert!(!request.matches_arrow_query(&url, "expected dax"));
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
        assert_eq!(exercise(tree.path(), record, None, [BAR_VALUES, LINE_VALUES], |s| {
            s[22..34].rotate_left(4);
            s[26..44].rotate_left(8);
            36
        }, [HOLD; 2]).len(), 3, "{path}");
    }
}

#[rustfmt::skip]
fn dataset_holds(i: usize, reply: HttpReply) {
    let tree = distinct();
    assert!(exercise(tree.path(), capture(None), None, [BAR_VALUES, LINE_VALUES], |s| {
        s[i].2 = reply;
        i + 1
    }, [HOLD; 2]).is_empty());
}

macro_rules! dataset_check {
    ($name:ident, $idx:literal, $field:literal, $value:expr) => {
        #[test]
        fn $name() {
            let mut reply = dataset();
            *reply.pointer_mut($field).unwrap() = json!($value);
            dataset_holds($idx, json_reply(reply));
        }
    };
}

#[rustfmt::skip]
mod dataset_facts {
    use super::*;
    dataset_check!(replica, 3, "/queryScaleOutSettings/maxReadOnlyReplicas", 1);
    dataset_check!(effective_identity, 3, "/isEffectiveIdentityRequired", true);
    dataset_check!(roles_identity, 3, "/isEffectiveIdentityRolesRequired", true);
    dataset_check!(closing_replica, 43, "/queryScaleOutSettings/maxReadOnlyReplicas", 1);

    #[test]
    fn refused() { dataset_holds(3, HttpReply::status(403)); }
}
