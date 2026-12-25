use super::*;
use join::{CountDisposition as Disp, QueryFailure as Failure};
use rfm_powerbi::comparison::{CountPlanError, State};

const SCALAR_APP: &str = "c8b396e2dac2639d7ffe4c71d8b7472fb7f759f6c31d2c77610765ad50ffadee";
const CHART_APP: &str = "8a2312fe967c2e2d459bd8b52d1a5ecbd2345b72a425e7a0577fb86330093543";

struct CountBridge {
    transport: ExecuteDaxQueriesTransport,
    deadline: Instant,
    count_revision: Revision,
    rejection: Option<CountPlanError>,
}

impl QueryBoundary for CountBridge {
    fn app(&mut self, r: AppRequest<'_>) -> Reply {
        Reply {
            revision: Revision::Verified,
            result: bounded::app(&self.transport, self.deadline, r),
        }
    }

    fn count(&mut self, r: CountPlan<'_>) -> Reply {
        let (result, reason) = bounded::count(&self.transport, self.deadline, r);
        self.rejection = self.rejection.or(reason);
        Reply {
            revision: self.count_revision,
            result,
        }
    }
}

fn chart(values: &[f64]) -> Vec<u8> {
    let fields = [
        ("[group0]", ipc::Kind::Int, false),
        ("[value0]", ipc::Kind::Float, false),
    ];
    let keys = (0..values.len() as i64)
        .flat_map(i64::to_le_bytes)
        .collect();
    let nums = values.iter().copied().flat_map(f64::to_le_bytes).collect();
    let cols = [ipc::raw([vec![], keys]), ipc::raw([vec![], nums])];
    table(&fields, values.len(), &cols)
}

fn scalar() -> Vec<u8> {
    let fields = [("[value0]", ipc::Kind::Float, false)];
    wire(&fields, 1, &[5197.681_f64.to_bits()], 0)
}

fn wire(fields: &[(&str, ipc::Kind, bool)], rows: usize, bits: &[u64], nulls: i64) -> Vec<u8> {
    let column = (
        nulls,
        vec![
            ipc::Buffer::Raw(if nulls == 0 { vec![] } else { vec![0] }),
            ipc::Buffer::Raw(bits.iter().flat_map(|v| v.to_le_bytes()).collect()),
        ],
    );
    table(fields, rows, &vec![column; fields.len()])
}

fn table(fields: &[(&str, ipc::Kind, bool)], rows: usize, cols: &[ipc::Column]) -> Vec<u8> {
    [
        ipc::schema(fields),
        ipc::batch(rows, cols, ipc::Batch::Record),
        ipc::EOS.to_vec(),
    ]
    .concat()
}

const I64: (&str, ipc::Kind, bool) = ("[GroupCount]", ipc::Kind::Int, false);

fn integer(n: i64) -> Vec<u8> {
    wire(&[I64], 1, &[n as u64], 0)
}

fn grouped_dax(predicate: &str) -> String {
    format!(
        r#"EVALUATE ROW("GroupCount", CONVERT(COALESCE(COUNTROWS(FILTER(SUMMARIZECOLUMNS('Invented'[Bucket],
FILTER(ALL('Invented'[Cohort]), ('Invented'[Cohort] IN {{ "Keep" }}){predicate}), "@rfmCount0", 'Invented'[Amount Total]),
NOT ISBLANK([@rfmCount0]))), 0), INTEGER))
"#
    )
}

fn compare_count(
    root: &Path,
    record: &[u8],
    no_reduction: &[(&str, &str)],
    replies: Vec<(u16, Vec<u8>, Option<&str>)>,
    revision: Revision,
) -> (join::ReportComparison, Option<CountPlanError>) {
    let (transport, daemon) = server(replies);
    let mut bridge = CountBridge {
        transport,
        deadline: Instant::now() + Duration::from_secs(15),
        count_revision: revision,
        rejection: None,
    };
    let capture = Capture::parse(record).unwrap();
    let settings = Settings {
        no_reduction,
        ..settings()
    };
    let result = crate::power_bi::at_entry(root, ComparisonProject::open)
        .unwrap()
        .unwrap()
        .compare(Evidence::Capture(&capture), settings, &mut bridge);
    daemon();
    (result, bridge.rejection)
}

fn outcome<'a>(result: &'a join::ReportComparison, id: &str) -> &'a join::VisualResult {
    result.pages[0].visuals.iter().find(|v| v.id == id).unwrap()
}

#[test]
fn count_wire_shapes_and_revision_precedence() {
    let mut cut = integer(3);
    cut.truncate(cut.len() - ipc::EOS.len());
    let mut trailing = integer(3);
    trailing.push(0);
    let refusal = rfm_fabric::encoding::base64_decode(include_str!(
        "../../../../../../../packages/kit/testdata/refusal.arrow.b64"
    ))
    .unwrap();
    let mut lookalike = refusal.clone();
    assert_eq!(&lookalike[2139..2149], b"3241804130");
    lookalike[2139] = b'4';
    let hash = rfm_run::util::sha256(grouped_dax("").as_bytes());
    let shape = |wire| (200, wire, Disp::InvalidShape);
    let failed = |wire| (200, wire, Disp::QueryFailed(Failure::Incomplete));
    let lost = |wire| (200, wire, Disp::Unverified(Revision::Mismatch));
    let wrong_alias = ("GroupCount", ipc::Kind::Int, false);
    let float = ("[GroupCount]", ipc::Kind::Float, false);
    let spare = ("spare", ipc::Kind::Int, false);
    #[rustfmt::skip]
    let cases = [
        ("positive", (200, integer(3), Disp::Read)),
        ("zero", (200, integer(0), Disp::Read)),
        ("negative", shape(integer(-1))),
        ("blank", shape(wire(&[I64], 1, &[0], 1))),
        ("alias", shape(wire(&[wrong_alias], 1, &[3], 0))),
        ("float", shape(wire(&[float], 1, &[3.0_f64.to_bits()], 0))),
        ("nan", shape(wire(&[float], 1, &[f64::NAN.to_bits()], 0))),
        ("no rows", shape(wire(&[I64], 0, &[], 0))),
        ("two rows", shape(wire(&[I64], 2, &[3, 3], 0))),
        ("over budget", failed(wire(&[I64], 10_001, &[3; 10_001], 0))),
        ("two columns", shape(wire(&[I64, spare], 1, &[3], 0))),
        ("two streams", failed([integer(3), integer(3)].concat())),
        ("trailing", failed(trailing)),
        ("missing EOS", failed(cut)),
        ("no result", (403, vec![], Disp::QueryFailed(Failure::NotRun))),
        ("refusal", (200, refusal.clone(), Disp::QueryFailed(Failure::Refused))),
        ("lookalike", failed(lookalike)),
        ("lost revision after data", lost(integer(3))),
        ("unpublished count", (200, integer(3), Disp::Unverified(Revision::Unpublished))),
        ("lost revision after refusal", lost(refusal)),
    ];
    for (name, (status, bytes, expected)) in cases {
        let revision = match expected {
            Disp::Unverified(revision) => revision,
            _ => Revision::Verified,
        };
        let replies = vec![
            (200, scalar(), Some(SCALAR_APP)),
            (200, chart(&[1730.991, 1732., 1734.69]), Some(CHART_APP)),
            (status, bytes, Some(&hash)),
            (403, vec![], Some(CHART_APP)),
        ];
        let (result, rejection) = compare_count(&fixture(), CAPTURE, &[], replies, revision);
        assert_eq!(rejection, None);
        let bar = outcome(&result, BAR);
        let count = match name {
            "positive" => Some(3),
            "zero" => Some(0),
            _ => None,
        };
        assert_eq!(
            (bar.count_disposition, bar.full_count),
            (Some(expected), count),
            "{name}"
        );
        let expected = match (revision, count) {
            (Revision::Mismatch, _) => Some(Reason::RevisionMismatch),
            (Revision::Unpublished, _) => Some(Reason::UnpublishedRevision),
            (_, Some(3)) => None,
            _ => Some(Reason::CompletenessUndecided),
        };
        assert_eq!(bar.values.reasons.as_slice(), expected.as_slice(), "{name}");
        assert_eq!(outcome(&result, LINE).values.reasons, [Reason::QueryNotRun]);
    }
}

#[test]
fn zero_count_request_omits_the_charts_technical_sort_column() {
    let tree = project::copy_fixture();
    let path = tree
        .path()
        .join("Invented.SemanticModel/definition/tables/Invented.tmdl");
    let model = fs::read_to_string(&path).unwrap();
    assert!(model.contains("\tcolumn Bucket\n"));
    fs::write(
        path,
        model.replace(
            "\tcolumn Bucket\n",
            "\tcolumn Bucket\n\t\tsortByColumn: RowKey\n",
        ),
    )
    .unwrap();

    let mut capture: Value = serde_json::from_slice(CAPTURE).unwrap();
    let bar = &mut capture["pages"][0]["visuals"][1];
    bar["status"] = json!("noData");
    bar["reason"] = json!("bothTablesEmpty");
    bar["columns"] = json!([]);
    bar["rows"] = json!([]);
    bar["grainKeys"] = json!([]);
    bar["window"] = json!({
        "mode":"complete", "offset":0, "shownDetailRows":0, "totalDetailRows":0,
        "sort":[], "requested":null, "basis":"noReduction"
    });
    let count_hash = rfm_run::util::sha256(grouped_dax("").as_bytes());
    let fields = [
        ("[group0]", ipc::Kind::Int, false),
        ("[value0]", ipc::Kind::Float, false),
        ("[sort0]", ipc::Kind::Int, false),
    ];
    let empty = wire(&fields, 0, &[], 0);
    let replies = vec![
        (200, scalar(), Some(SCALAR_APP)),
        (200, empty, None),
        (200, integer(0), Some(count_hash.as_str())),
        (403, vec![], None),
    ];
    let (result, rejected) = compare_count(
        tree.path(),
        &serde_json::to_vec(&capture).unwrap(),
        &[],
        replies,
        Revision::Verified,
    );
    let bar = outcome(&result, BAR);
    assert_eq!(rejected, None);
    assert_eq!(
        (bar.count_disposition, bar.full_count),
        (Some(Disp::Read), Some(0))
    );
    assert_eq!(bar.values.reasons, [Reason::BothTablesEmpty]);
}

fn scoped_fixture(refuse: bool) -> (tempfile::TempDir, Vec<u8>) {
    let tree = project::copy_fixture();
    let visuals = tree.path().join(project::VISUALS);
    let page: Value =
        serde_json::from_slice(&fs::read(visuals.parent().unwrap().join("page.json")).unwrap())
            .unwrap();
    let mut capture: Value = serde_json::from_slice(CAPTURE).unwrap();
    let observed = &mut capture["pages"][0];
    observed["visuals"][1]["window"] = json!({
        "mode":"complete", "offset":0, "shownDetailRows":3, "totalDetailRows":3,
        "sort":[], "requested":null, "basis":"noReduction"
    });
    for (id, member, mixed) in [(BAR, "Keep", refuse), (LINE, "Omit", false)] {
        let path = visuals.join(id).join("visual.json");
        let mut visual: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut config = page["filterConfig"].clone();
        let text = json!({"Literal":{"Value": format!("'{member}'")}});
        let mut members = vec![vec![text]];
        if mixed {
            members.push(vec![json!({"Literal":{"Value":"null"}})]);
        }
        config["filters"][0]["filter"]["Where"][0]["Condition"]["In"]["Values"] = json!(members);
        visual["filterConfig"] = config;
        fs::write(path, visual.to_string()).unwrap();
        let mut filter = observed["state"]["filters"]["value"][0].clone();
        filter["scope"] = json!("visual");
        filter["ownerId"] = json!(id);
        filter["values"] = if mixed {
            json!([member, null])
        } else {
            json!([member])
        };
        observed["state"]["filters"]["value"]
            .as_array_mut()
            .unwrap()
            .push(filter);
    }
    let state: State = serde_json::from_value(observed["state"].clone()).unwrap();
    observed["stateKey"] = json!(state.key().unwrap());
    (tree, serde_json::to_vec(&capture).unwrap())
}

#[test]
fn count_requests_stay_between_their_apps_and_refused_plan_sends_nothing() {
    let hash = |member| {
        rfm_run::util::sha256(
            grouped_dax(&format!(r#" && ('Invented'[Cohort] IN {{ "{member}" }})"#)).as_bytes(),
        )
    };
    let (bar, line) = (hash("Keep"), hash("Omit"));
    let proof = [(PAGE, SCALAR), (PAGE, BAR)];
    for (refused, unavailable) in [(false, false), (true, false), (false, true)] {
        let (root, capture) = scoped_fixture(refused);
        let app = chart(&[1730.991, 1732., 1734.69]);
        let bar_app = if refused {
            "deb2a0d179092bc23f0dbfe4d8d09b6ad446d41f8d474de297c495045f615f19"
        } else {
            "d4c5c21f72fa857dfdce3a1b5925816229b23c14be324a32e89d814a13ddfeb5"
        };
        let line_app = "b3a4f34ac6a59cd281b391fd6adf705d9e7e4c367db8f55411c02083202fe87f";
        let mut replies = vec![(200, scalar(), Some(SCALAR_APP)), (200, app, Some(bar_app))];
        if !refused {
            replies.push(if unavailable {
                (403, vec![], Some(&bar))
            } else {
                (200, integer(3), Some(&bar))
            });
        }
        let first = if refused { 10. } else { 1730.991 };
        replies.extend([
            (200, chart(&[first, 1732., 1734.69, 7.]), Some(line_app)),
            (200, integer(4), Some(line.as_str())),
        ]);
        let proof = if unavailable { &proof[..] } else { &proof[..1] };
        let (result, rejection) =
            compare_count(root.path(), &capture, proof, replies, Revision::Verified);
        assert_eq!(
            rejection,
            refused.then_some(CountPlanError::NotRepresentable)
        );
        let bar = outcome(&result, BAR);
        assert_eq!(bar.full_count, (!refused && !unavailable).then_some(3));
        if refused {
            assert_eq!(
                bar.count_disposition,
                Some(Disp::QueryFailed(Failure::NotRun))
            );
            assert_eq!(bar.values.reasons, [Reason::CompletenessUndecided]);
        } else {
            assert_eq!(bar.values.outcome, Outcome::ProducedValuesMatched);
        }
        let reduction = if refused {
            Reason::DiffersUnderReduction
        } else {
            Reason::ReductionPossible
        };
        assert_eq!(outcome(&result, LINE).values.reasons, [reduction]);
        assert!(outcome(&result, REFUSED).refusal.is_some());
        assert_eq!(
            (
                outcome(&result, SCALAR).full_count,
                outcome(&result, SCALAR).count_disposition
            ),
            (None, Some(Disp::QueryFailed(Failure::NotRun)))
        );
        assert_eq!(
            outcome(&result, SCALAR).values.outcome,
            Outcome::ProducedValuesMatched
        );
    }
}
