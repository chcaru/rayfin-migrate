use std::{fs, path::Path};

use rfm_ir::gates::{G1Class, RunResult, RunScorecard, ScorecardSource};
use rfm_powerbi::{
    Entry,
    comparison::{
        NativeType,
        join::{Atom, Band, ResultColumn, ResultRow, Revision, Settings, TypedResult},
    },
};
use serde_json::{Value, json};

use super::*;

// CI checks the transcript fixture explicitly.
#[rustfmt::skip]
#[path = "tests/bracket.rs"]
mod bracket;
#[path = "tests/mapping.rs"]
mod mapping;
#[path = "tests/project.rs"]
mod project;
#[path = "tests/revision.rs"]
mod revision;
#[path = "tests/transport.rs"]
mod transport;

const CAPTURE: &[u8] =
    include_bytes!("../../../../powerbi/tests/fixtures/invented_comparison/capture.json");
const PAGE: &str = "e2000000000000000000";
const SCALAR: &str = "e2000000000000000001";
const BAR: &str = "e2000000000000000002";
const LINE: &str = "e2000000000000000003";
const REFUSED: &str = "e2000000000000000004";
const AMOUNT: &str = r#"["measure","Invented","Amount Total",null]"#;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../powerbi/tests/fixtures/invented_comparison")
}

fn input<'a>(project: &'a Path, out: &'a Path, capture: ReportCapture<'a>) -> ReportInput<'a> {
    ReportInput {
        file: project,
        out,
        capture,
        tool: ToolIdentity {
            version: "0".into(),
            commit: "test".into(),
        },
    }
}

fn run_fixture(
    input: ReportInput<'_>,
    before_compare: impl FnOnce(),
    judge: impl FnOnce(&ComparisonProject, Evidence<'_>) -> join::ReportComparison,
) -> RunScorecard {
    let path = input.out.to_path_buf();
    run_report(input, |input, bytes| {
        before_compare();
        compare(input, bytes, judge)
    })
    .unwrap();
    serde_json::from_slice(&fs::read(path.join("scorecard.json")).unwrap()).unwrap()
}

fn run_report(
    input: ReportInput<'_>,
    compare: impl FnOnce(&ReportInput<'_>, Option<&[u8]>) -> Result<ReportComparison, Error>,
) -> Result<rfm_run::Finished, Error> {
    rfm_run::run_source(
        SourceRun::<&rfm_run::RunOptions>::Report(input),
        compare,
        RULES,
        &mut |_| {},
    )
}

fn settings() -> Settings<'static> {
    Settings {
        report_id: "Invented.Report",
        model_id: "Invented.SemanticModel",
        report_revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        model_revision: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        data_epoch: "invented-fixture-no-live-refresh",
        locale: "en-US",
        viewport: [1280, 720],
        security_context: "invented-fixture-owner",
        revision: Revision::Verified,
        no_reduction: &[],
    }
}

struct Typed(Vec<String>, bool);

fn reply(columns: &[(&str, NativeType)], rows: impl IntoIterator<Item = Vec<Atom>>) -> Reply {
    Reply {
        revision: Revision::Verified,
        result: Ok(TypedResult {
            columns: columns
                .iter()
                .map(|(name, ty)| ResultColumn {
                    name: (*name).into(),
                    ty: *ty,
                })
                .collect(),
            rows: rows
                .into_iter()
                .map(|cells| ResultRow {
                    band: Band::Detail,
                    cells,
                })
                .collect(),
        }),
    }
}

impl QueryBoundary for Typed {
    fn app(&mut self, r: AppRequest<'_>) -> Reply {
        assert_eq!(r.page(), PAGE);
        assert!(r.arguments().is_empty());
        assert!(!r.dax().is_empty());
        self.0.push(format!(
            "app:{}:{}:{}:{}:{:?}",
            r.page(),
            r.visual(),
            r.module(),
            rfm_run::util::sha256(r.dax().as_bytes()),
            r.arguments()
        ));
        if !matches!(r.visual(), BAR | LINE) {
            return Reply {
                revision: Revision::Verified,
                result: Err(join::QueryFailure::NotRun),
            };
        }
        let last = if self.1 && r.visual() == LINE {
            100.
        } else {
            1734.69
        };
        reply(
            &[("[group0]", NativeType::I64), ("[value0]", NativeType::F64)],
            [1730.991, 1732., last]
                .into_iter()
                .enumerate()
                .map(|(i, n)| vec![Atom::Integer(i as i64), Atom::Real(n)]),
        )
    }

    fn count(&mut self, r: CountPlan<'_>) -> Reply {
        self.0.push(format!("count:{}:{}", r.page(), r.visual()));
        reply(
            &[("[GroupCount]", NativeType::I64)],
            [vec![Atom::Integer(3)]],
        )
    }
}

#[test]
fn typed_boundary_writes_real_matches_and_failures_with_paired_counts() {
    let project = fixture();
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let record = temp.path().join("capture.json");
    for different in [false, true] {
        fs::write(&record, CAPTURE).unwrap();
        let mut boundary = Typed(vec![], different);
        let card = run_fixture(
            input(&project, temp.path(), ReportCapture::File(&record)),
            // A path read inside the comparator would now see invalid bytes.
            || fs::write(&record, b"not the capture read by the runner").unwrap(),
            |p, e| p.compare(e, settings(), &mut boundary),
        );
        assert_eq!(
            card.result,
            if different {
                RunResult::Failed
            } else {
                RunResult::NotFullyCompared
            }
        );
        let ScorecardSource::Report { report } = card.source else {
            panic!("report card")
        };
        assert_eq!(report.kind, "powerBi");
        assert_eq!(report.capture_digest, Some(rfm_run::util::sha256(CAPTURE)));
        for id in [BAR, LINE] {
            let visual = report
                .visuals
                .iter()
                .find(|v| v.id == format!("{PAGE}/{id}"))
                .unwrap();
            let failed = different && id == LINE;
            assert_eq!(
                visual.outcome,
                if failed {
                    Outcome::ProducedValuesFailed
                } else {
                    Outcome::ProducedValuesMatched
                }
            );
            assert_eq!(
                visual.reasons,
                if failed {
                    vec![Reason::Mismatch(G1Class::MeasureValues)]
                } else {
                    vec![]
                }
            );
            assert_eq!(
                (
                    visual.capture_rows,
                    visual.candidate_rows,
                    visual.independent_count
                ),
                (Some(3), Some(3), Some(3))
            );
            let [measure] = visual.measures.as_slice() else {
                panic!("one declared measure")
            };
            assert_eq!(
                (
                    measure.compared_cells,
                    measure.compared_detail_cells,
                    measure.non_null_cells
                ),
                (3, 3, 3)
            );
            assert_eq!(measure.identical_cells, if failed { 2 } else { 3 });
        }
        assert_eq!(
            boundary.0,
            [
                // The scalar uses ROW; the bar and line share the same grouped DAX but not a module.
                "app:e2000000000000000000:e2000000000000000001:pbi-p0-v0:c8b396e2dac2639d7ffe4c71d8b7472fb7f759f6c31d2c77610765ad50ffadee:[]",
                "app:e2000000000000000000:e2000000000000000002:pbi-p0-v1:8a2312fe967c2e2d459bd8b52d1a5ecbd2345b72a425e7a0577fb86330093543:[]",
                "count:e2000000000000000000:e2000000000000000002",
                "app:e2000000000000000000:e2000000000000000003:pbi-p0-v2:8a2312fe967c2e2d459bd8b52d1a5ecbd2345b72a425e7a0577fb86330093543:[]",
                "count:e2000000000000000000:e2000000000000000003",
            ]
        );
        let unjudged: Vec<_> = report
            .visuals
            .iter()
            .filter(|v| ![BAR, LINE].iter().any(|id| v.id == format!("{PAGE}/{id}")))
            .map(|v| (v.id.as_str(), v.outcome, v.reasons.as_slice()))
            .collect();
        assert_eq!(
            unjudged,
            [
                (
                    "e2000000000000000000/e2000000000000000001",
                    Outcome::ProducedNotCompared,
                    &[Reason::QueryNotRun][..],
                ),
                (
                    "e2000000000000000000/e2000000000000000004",
                    Outcome::NotProduced,
                    &[Reason::Refused][..],
                ),
            ]
        );
    }
}

#[test]
fn extra_capture_identities_never_extend_scope_or_leave_measured_counts() {
    use rfm_testkit::powerbi::page;

    let tree = project::copy_fixture();
    let project = tree.path();
    let second = project.join("Invented.Report/definition/pages/second");
    fs::create_dir(&second).unwrap();
    fs::write(
        second.join("page.json"),
        page("second", "Second").to_string(),
    )
    .unwrap();
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let record = temp.path().join("capture.json");
    for anomaly in ["control", "extra page", "extra visual", "wrong kind"] {
        let mut capture: Value = serde_json::from_slice(CAPTURE).unwrap();
        let mut other = capture["pages"][0].clone();
        other["pageId"] = json!("second");
        other["visuals"] = json!([]);
        other["sdkVisualCount"] = json!(0);
        capture["pages"].as_array_mut().unwrap().push(other);
        if anomaly == "extra page" {
            let mut page = capture["pages"][0].clone();
            page["pageId"] = json!("ExtraPage");
            capture["pages"].as_array_mut().unwrap().push(page);
        } else if anomaly == "extra visual" {
            let page = &mut capture["pages"][0];
            let mut visual = page["visuals"][0].clone();
            visual["sdkVisualId"] = json!("ExtraVisual");
            page["visuals"].as_array_mut().unwrap().push(visual);
            page["sdkVisualCount"] = json!(5);
        } else if anomaly == "wrong kind" {
            capture["pages"][0]["visuals"][1]["kind"] = json!("lineChart");
        }
        let bytes = serde_json::to_vec(&capture).unwrap();
        assert!(
            Capture::parse(&bytes).is_ok(),
            "anomaly must reach the scope checks"
        );
        fs::write(&record, bytes).unwrap();
        let card = run_fixture(
            input(project, temp.path(), ReportCapture::File(&record)),
            || {},
            |p, e| p.compare(e, settings(), &mut Typed(vec![], anomaly != "control")),
        );
        assert_eq!(card.result, RunResult::NotFullyCompared);
        let ScorecardSource::Report { report } = card.source else {
            panic!("report card")
        };
        let coverage = |unbound| {
            if unbound {
                (ReportCoverage::Missing, Some(ReportMissingReason::Unbound))
            } else {
                (ReportCoverage::Present, None)
            }
        };
        let page_states: Vec<_> = report
            .pages
            .iter()
            .map(|p| {
                (
                    p.input.id.as_str(),
                    (p.input.coverage, p.input.missing_reason),
                )
            })
            .collect();
        assert_eq!(
            page_states,
            [
                (PAGE, coverage(anomaly != "control")),
                ("second", coverage(anomaly == "extra page"))
            ],
            "{anomaly}"
        );
        let compared = |reason| {
            if anomaly == "control" {
                (Outcome::ProducedValuesMatched, vec![])
            } else {
                (Outcome::ProducedNotCompared, vec![reason])
            }
        };
        let why = if anomaly == "wrong kind" {
            Reason::Unbound
        } else {
            Reason::NoUsableEvidence
        };
        let expected = [
            (
                SCALAR,
                (Outcome::ProducedNotCompared, vec![Reason::QueryNotRun]),
            ),
            (BAR, compared(why)),
            (LINE, compared(Reason::NoUsableEvidence)),
            (REFUSED, (Outcome::NotProduced, vec![Reason::Refused])),
        ];
        assert_eq!(report.visuals.len(), expected.len());
        for (v, (id, (outcome, reasons))) in report.visuals.iter().zip(expected) {
            assert_eq!(v.id, format!("{PAGE}/{id}"));
            assert_eq!(
                (v.outcome, &v.reasons),
                (outcome, &reasons),
                "{anomaly}: {id}"
            );
            if anomaly != "control" {
                assert_eq!(
                    (v.capture_rows, v.candidate_rows, v.independent_count),
                    (None, None, None)
                );
                if matches!(id, BAR | LINE) {
                    assert_eq!(v.measures, [amount_stub()]);
                }
            }
        }
        assert_eq!(
            report.visuals[3].refusal_code.as_deref(),
            Some("typeNotMapped")
        );
    }
}

fn amount_stub() -> ReportMeasure {
    ReportMeasure {
        column: AMOUNT.to_owned(),
        ..ReportMeasure::default()
    }
}

#[test]
fn invalid_and_offline_capture_do_not_use_answering_boundary_values() {
    for bytes in [b"invalid evidence".as_slice(), CAPTURE] {
        let valid = bytes == CAPTURE;
        let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let record = out.path().join("record");
        fs::write(&record, bytes).unwrap();
        let mut boundary = Typed(vec![], false);
        let card = run_fixture(
            input(&fixture(), out.path(), ReportCapture::File(&record)),
            || {},
            |p, e| {
                if valid {
                    p.compare_offline(e, &mut boundary)
                } else {
                    p.compare(e, settings(), &mut boundary)
                }
            },
        );
        assert_eq!(card.result, RunResult::NotFullyCompared);
        let ScorecardSource::Report { report } = card.source else {
            panic!("report card")
        };
        assert_eq!(report.capture_digest, Some(rfm_run::util::sha256(bytes)));
        assert_eq!(
            report.evidence_status,
            if valid {
                ReportEvidenceStatus::Available
            } else {
                ReportEvidenceStatus::Invalid
            }
        );
        if !valid {
            assert!(card.captured_at.is_none());
            assert_eq!(report.pages[0].input.coverage, ReportCoverage::Missing);
            assert_eq!(
                report.pages[0].input.missing_reason,
                Some(ReportMissingReason::NoUsableEvidence)
            );
        }
        assert!(
            boundary
                .0
                .iter()
                .any(|r| r.starts_with(&format!("app:{PAGE}:{BAR}:")))
        );
        assert!(!boundary.0.iter().any(|r| r.starts_with("count:")));
        for id in [BAR, LINE] {
            let v = report
                .visuals
                .iter()
                .find(|v| v.id == format!("{PAGE}/{id}"))
                .unwrap();
            assert_eq!(v.outcome, Outcome::ProducedNotCompared);
            assert_eq!(
                v.reasons,
                [if valid {
                    Reason::QueryNotRun
                } else {
                    Reason::CaptureFailed
                }]
            );
            assert_eq!(
                (v.capture_rows, v.candidate_rows, v.independent_count),
                (None, None, None)
            );
            assert_eq!(v.measures, [amount_stub()]);
        }
    }
}

#[test]
fn declared_scope_keeps_native_names_refusals_and_empty_pages() {
    use rfm_powerbi::comparison::{CaptureIssue, Error as CaptureError};
    use rfm_testkit::powerbi::{card, cli_page, group, page, put_page, put_visual, visual};

    let tree = cli_page();
    let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    for id in ["first", "First", "empty", "tooltip", "hidden", "drill"] {
        let mut saved = page(id, "Unrelated display title");
        if id == "tooltip" {
            saved["pageBinding"] = json!({"name":"binding","type":"Tooltip","parameters":[]});
        } else if matches!(id, "hidden" | "drill") {
            saved["visibility"] = json!("HiddenInViewMode");
            if id == "drill" {
                saved["type"] = json!("Drillthrough");
            }
        }
        put_page(
            &tree,
            &format!("folder-{id}{}", usize::from(id == "First")),
            &saved,
        );
    }
    for id in [
        "folder-first0",
        "folder-First1",
        "folder-tooltip0",
        "folder-hidden0",
    ] {
        put_visual(&tree, id, "unrelated-folder", &card());
    }
    let mut child = card();
    let first = "folder-first0";
    for (name, container, hidden) in [
        ("child", "container", false),
        ("hidden-child", "hidden-group", true),
    ] {
        let mut group = group(container, None);
        group["isHidden"] = json!(hidden);
        put_visual(&tree, first, container, &group);
        child["name"] = json!(name);
        child["parentGroupName"] = json!(container);
        put_visual(&tree, first, name, &child);
    }
    put_visual(
        &tree,
        first,
        "label",
        &visual("label", json!({"visualType":"textbox"})),
    );
    let mut hidden = card();
    hidden["name"] = json!("Card");
    hidden["isHidden"] = json!(true);
    hidden["visual"]["visualType"] = json!("lineChart");
    put_visual(&tree, first, "concealed", &hidden);
    let mut capture: Value = serde_json::from_slice(CAPTURE).unwrap();
    let captured_page = |id, visuals: &[(&str, &str)]| {
        let mut page = capture["pages"][0].clone();
        page["pageId"] = json!(id);
        page["sdkVisualCount"] = json!(visuals.len());
        page["visuals"] = Value::Array(
            visuals
                .iter()
                .map(|(id, kind)| {
                    let mut v = page["visuals"][0].clone();
                    v["sdkVisualId"] = json!(id);
                    v["kind"] = json!(kind);
                    v
                })
                .collect(),
        );
        page
    };
    capture["pages"] = json!([
        captured_page("First", &[("card", "card")]),
        captured_page(
            "first",
            &[
                ("Card", "lineChart"),
                ("card", "card"),
                ("container", "group"),
                ("label", "textbox")
            ]
        ),
        captured_page("hidden", &[("card", "card")]),
    ]);
    let record = out.path().join("capture.json");
    let bytes = serde_json::to_vec(&capture).unwrap();
    Capture::parse(&bytes).unwrap();
    fs::write(&record, bytes).unwrap();
    let card = run_fixture(
        input(tree.root(), out.path(), ReportCapture::File(&record)),
        || {},
        |p, e| p.compare_offline(e, &mut Offline),
    );
    let ScorecardSource::Report { report } = card.source else {
        panic!("report card")
    };
    assert_eq!(
        report
            .excluded_pages
            .iter()
            .map(|p| (p.id.as_str(), p.kind.as_str(), p.reason))
            .collect::<Vec<_>>(),
        [
            ("drill", "Drillthrough", Excluded::Hidden),
            ("hidden", "page", Excluded::Hidden),
            ("tooltip", "Tooltip", Excluded::Hidden)
        ]
    );
    assert_eq!(
        report
            .pages
            .iter()
            .map(|p| (p.input.id.as_str(), p.input.coverage))
            .collect::<Vec<_>>(),
        [
            ("First", ReportCoverage::Present),
            ("SummaryPageName", ReportCoverage::Missing),
            ("empty", ReportCoverage::Missing),
            ("first", ReportCoverage::Present),
        ]
    );
    assert_eq!(
        report
            .visuals
            .iter()
            .map(|v| (v.id.as_str(), v.refusal_code.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("First/card", Some("queryBlocked")),
            ("first/card", Some("queryBlocked")),
            ("first/child", Some("visualGroup")),
        ]
    );
    assert_eq!(
        report
            .pages
            .iter()
            .find(|p| p.input.id == "first")
            .unwrap()
            .input
            .exclusions
            .iter()
            .map(|v| (v.id.as_str(), v.kind.as_str(), v.reason))
            .collect::<Vec<_>>(),
        [
            ("first/Card", "lineChart", Excluded::Hidden),
            ("first/container", "visualGroup", Excluded::Container),
            ("first/hidden-child", "card", Excluded::Hidden),
            ("first/hidden-group", "visualGroup", Excluded::Container),
            ("first/label", "textbox", Excluded::NonData)
        ]
    );

    let mut duplicate = capture.clone();
    duplicate["pages"][1]["pageId"] = json!("First");
    let error = Capture::parse(&serde_json::to_vec(&duplicate).unwrap()).unwrap_err();
    assert!(matches!(
        error,
        CaptureError::Capture(CaptureIssue::Inventory)
    ));
    capture["pages"][1]["visuals"][0]["sdkVisualId"] = json!("card");
    let error = Capture::parse(&serde_json::to_vec(&capture).unwrap()).unwrap_err();
    assert!(matches!(
        error,
        CaptureError::Located {
            issue: CaptureIssue::Inventory,
            page: 1,
            visual: None
        }
    ));
}
