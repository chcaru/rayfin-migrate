//! The visual planner over the sample corpus. Asserts counts and invariants only: nothing
//! derived from a corpus workbook is written to any committed file; details go to stderr.
//!
//! Without captures, every sample is planned offline ("Automatic" mark types inferred). When a
//! sample's oracle capture is present (`rfm_testkit::corpus::capture`: `RFM_CAPTURE_DIR` or
//! `corpus/captures/`, made with `cargo xtask corpus capture`), its plans are also made with the
//! capture and compared with Tableau's report; a missing capture skips that sample's comparison,
//! or fails the test when `RFM_REQUIRE_CAPTURES=1`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::NodeId;
use rfm_ir::SupportLevel;
use rfm_ir::oracle::OracleCapture;
use rfm_ir::semantic::{FieldKind, SemanticModel};
use rfm_ir::visual::{ComparisonSummary, MarkSource, VisualPlans};
use rfm_ir::workbook::Workbook;
use rfm_tableau::{ExtractOptions, Limits, content_sha256, extract_with, open};
use serde_json::Value;

/// Stack size for resolving and serializing: formulas nest deeply in some workbooks.
const STACK_BYTES: usize = 16 << 20;

/// Expected offline counts per sample: worksheets planned at each support level (exact,
/// approximate, unsupported), worksheets not planned, and diagnostics by code.
///
/// - hr: two "Automatic" marks cards are inferred in worksheets the capture has no report for,
///   so they stay inferred even with a capture;
/// - kpi: three views fold measures through Measure Names whose members the filter does not
///   list (`VIS0103`); drop lines (`VIS0603`); a tooltip names an instance of a calculation that
///   no longer exists and is left out (`VIS0701`, the resolver's `RES0201`); one worksheet labels
///   the range of each multi-mark in three panes, which is not planned (`VIS0703`);
/// - drill, crunch, twoeras: geographic maps (`VIS0204`);
/// - crunch: annotations and forecasts.
///
/// Worksheets published as tabs of their own are visible and planned, like those on a
/// dashboard (crunch has one, seattle two).
struct Expected {
    exact: usize,
    approximate: usize,
    unsupported: usize,
    not_planned: usize,
    diagnostics: &'static [(&'static str, usize)],
}

fn expected(id: &str) -> Option<Expected> {
    let e = |exact, approximate, unsupported, not_planned, diagnostics| Expected {
        exact,
        approximate,
        unsupported,
        not_planned,
        diagnostics,
    };
    Some(match id {
        "lod" => e(2, 1, 0, 0, &[("VIS0201", 3)]),
        "window" => e(0, 4, 0, 0, &[("VIS0201", 8)]),
        "hr" => e(20, 15, 0, 0, &[("VIS0201", 17)]),
        "kpi" => e(
            18,
            9,
            0,
            0,
            &[
                ("VIS0201", 6),
                ("VIS0603", 2),
                ("VIS0701", 1),
                ("VIS0703", 3),
            ],
        ),
        "drill" => e(14, 7, 2, 0, &[("VIS0201", 13), ("VIS0204", 2)]),
        "crunch" => e(
            0,
            4,
            1,
            0,
            &[
                ("VIS0201", 4),
                ("VIS0204", 1),
                ("VIS0601", 1),
                ("VIS0604", 2),
            ],
        ),
        "seattle" => e(4, 7, 0, 0, &[("VIS0201", 9)]),
        "twoeras" => e(5, 2, 1, 0, &[("VIS0201", 3), ("VIS0204", 1)]),
        _ => return None,
    })
}

/// Expected agreement with Tableau's report per sample: worksheets planned, with a report,
/// agreeing fully; automatic marks cards with a reported type, and those the rule predicts;
/// worksheets agreeing fully when planned offline (every automatic mark inferred).
///
/// - hr: two worksheets have no report (the capture's views do not show them);
/// - crunch: its worksheet tab has no report (the capture shows its dashboards only);
/// - drill: one worksheet's report failed to capture; the rule gives bars for four automatic
///   cards (two worksheets of one design) where Tableau draws circles.
fn expected_agreement(id: &str) -> Option<[u32; 6]> {
    Some(match id {
        "lod" => [3, 3, 3, 3, 3, 3],
        "window" => [4, 4, 4, 8, 8, 4],
        "hr" => [35, 33, 33, 15, 15, 33],
        "kpi" => [27, 27, 27, 6, 6, 27],
        "drill" => [23, 22, 22, 13, 9, 20],
        "crunch" => [5, 4, 4, 3, 3, 4],
        "seattle" => [11, 11, 11, 9, 9, 11],
        "twoeras" => [8, 8, 8, 3, 3, 8],
        _ => return None,
    })
}

fn extract(path: &Path) -> Workbook {
    let raw = open(path).unwrap();
    let file = std::fs::File::open(path).unwrap();
    let digest = content_sha256(
        std::io::BufReader::new(file),
        &raw.source.file_name,
        &Limits::default(),
    )
    .unwrap();
    let options = ExtractOptions {
        content_sha256: Some(digest),
        ..ExtractOptions::default()
    };
    extract_with(&raw, &options).unwrap().workbook
}

fn capture(id: &str) -> Option<OracleCapture> {
    let path = rfm_testkit::corpus::capture(id)?;
    let bytes = std::fs::read(&path).expect("a capture must be readable");
    Some(serde_json::from_slice(&bytes).expect("a capture must parse"))
}

/// Failures of the invariants, collected so that one run reports all of them.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn check(&mut self, ok: bool, id: &str, what: impl FnOnce() -> String) {
        if !ok {
            self.0.push(format!("{id}: {}", what()));
        }
    }
}

/// Every field use in a plan: objects with an instance, a field, a continuity and a role.
fn field_uses(value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            if let (Some(Value::String(instance)), Some(Value::String(field)), Some(_), Some(_)) = (
                map.get("instance"),
                map.get("field"),
                map.get("continuous"),
                map.get("role"),
            ) {
                out.push((instance.clone(), field.clone()));
            }
            for child in map.values() {
                field_uses(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                field_uses(item, out);
            }
        }
        _ => {}
    }
}

fn is_measure_names(model: &SemanticModel, instance: &NodeId) -> bool {
    model
        .instance(instance)
        .and_then(|i| i.field.as_ref())
        .and_then(|f| model.field(f))
        .is_some_and(|f| f.kind == FieldKind::MeasureNames)
}

fn check_invariants(
    id: &str,
    workbook: &Workbook,
    model: &SemanticModel,
    plans: &VisualPlans,
    failures: &mut Failures,
) {
    let planned: BTreeSet<&str> = plans.worksheets.iter().map(|w| w.id.as_str()).collect();
    let unsupported: BTreeSet<&str> = plans
        .diagnostics
        .iter()
        .filter(|d| d.support == Some(SupportLevel::Unsupported))
        .filter_map(|d| d.node.as_ref().map(|n| n.as_str()))
        .collect();
    for ws in &workbook.worksheets {
        let visible = model
            .worksheet(&ws.id)
            .is_none_or(|sem| sem.visibility.visible);
        if visible {
            failures.check(
                planned.contains(ws.id.as_str()) || unsupported.contains(ws.id.as_str()),
                id,
                || {
                    format!(
                        "visible worksheet {} has neither a plan nor a diagnostic",
                        ws.id
                    )
                },
            );
        }
    }
    let json = serde_json::to_value(plans).unwrap();
    let mut uses = Vec::new();
    field_uses(&json, &mut uses);
    for (instance, field) in &uses {
        let found = model.instance(&instance.parse().unwrap());
        failures.check(
            found.is_some_and(|i| i.field.as_ref().is_some_and(|f| f.as_str() == field)),
            id,
            || format!("instance {instance} is unknown or not of {field}"),
        );
        failures.check(model.field(&field.parse().unwrap()).is_some(), id, || {
            format!("field {field} is unknown")
        });
    }
    for plan in &plans.worksheets {
        let sem = model.worksheet(&plan.id).unwrap();
        for layer in &plan.layers {
            let automatic = layer.inferred_mark.is_some();
            failures.check(
                automatic == (layer.mark_source != MarkSource::Workbook),
                id,
                || {
                    format!(
                        "{} layer {}: source and inference disagree",
                        plan.id, layer.index
                    )
                },
            );
            if layer.mark_source == MarkSource::Inferred {
                failures.check(layer.inferred_mark == Some(layer.mark), id, || {
                    format!("{} layer {}: inferred mark not used", plan.id, layer.index)
                });
            }
            for detail in &layer.detail {
                failures.check(model.instance(detail).is_some(), id, || {
                    format!(
                        "{} layer {}: detail {detail} is unknown",
                        plan.id, layer.index
                    )
                });
            }
            if sem.grain.complete
                && let Some(grain) = sem.grain.panes.get(layer.index as usize)
            {
                // The plan counts Measure Names as a dimension; the resolver's grain does not.
                let planned: BTreeSet<&str> = layer
                    .detail
                    .iter()
                    .filter(|d| !is_measure_names(model, d))
                    .map(|d| d.as_str())
                    .collect();
                let resolved: BTreeSet<&str> =
                    grain.dimensions.iter().map(|d| d.as_str()).collect();
                failures.check(planned == resolved, id, || {
                    format!(
                        "{} layer {}: detail {planned:?} differs from the grain {resolved:?}",
                        plan.id, layer.index
                    )
                });
            }
        }
        let rows = plan.table.grid.rows as usize;
        let columns = plan.table.grid.columns as usize;
        failures.check(plan.table.grid.cells.len() == rows * columns, id, || {
            format!(
                "{}: the grid has {} cells",
                plan.id,
                plan.table.grid.cells.len()
            )
        });
    }
}

fn counts(plans: &VisualPlans) -> (usize, usize, usize, BTreeMap<String, usize>) {
    let mut by_level = [0; 3];
    for plan in &plans.worksheets {
        by_level[match plan.support {
            SupportLevel::Exact => 0,
            SupportLevel::Approximate => 1,
            SupportLevel::Unsupported => 2,
        }] += 1;
    }
    let mut codes = BTreeMap::new();
    for d in plans.diagnostics.iter() {
        *codes.entry(d.code.as_str().to_owned()).or_default() += 1;
    }
    (by_level[0], by_level[1], by_level[2], codes)
}

fn agreement(summary: &ComparisonSummary, offline: &ComparisonSummary) -> [u32; 6] {
    [
        summary.planned,
        summary.with_report,
        summary.agreeing,
        summary.inference.cards,
        summary.inference.agreeing,
        offline.agreeing,
    ]
}

fn run_corpus() {
    let samples = rfm_testkit::corpus::all();
    if samples.is_empty() {
        assert!(
            !rfm_testkit::corpus::is_required(),
            "RFM_REQUIRE_CORPUS is set but no sample is available"
        );
        eprintln!("skipped: no corpus sample is available");
        return;
    }
    let mut failures = Failures::default();
    let mut totals = [0usize; 5];
    let mut compared = 0usize;
    for (id, path) in &samples {
        let workbook = extract(path);
        let model = rfm_resolve::resolve(&workbook).model;

        let plans = rfm_visual::plan(&workbook, &model, None);
        let again = rfm_visual::plan(&workbook, &model, None);
        let bytes = serde_json::to_vec(&plans).unwrap();
        failures.check(bytes == serde_json::to_vec(&again).unwrap(), id, || {
            "plans differ between runs".to_owned()
        });
        let back: VisualPlans = serde_json::from_slice(&bytes).unwrap();
        failures.check(back == plans, id, || {
            "plans do not survive a round trip".to_owned()
        });
        check_invariants(id, &workbook, &model, &plans, &mut failures);

        let (exact, approximate, unsupported, codes) = counts(&plans);
        let not_planned = rfm_visual::summarize(&plans).not_planned;
        eprintln!(
            "{id}: {exact} exact, {approximate} approximate, {unsupported} unsupported, \
             {not_planned} not planned; {codes:?}"
        );
        for d in plans.diagnostics.iter() {
            eprintln!("  {} {}", d.code.as_str(), d.message);
        }
        totals[0] += exact;
        totals[1] += approximate;
        totals[2] += unsupported;
        totals[3] += not_planned;
        totals[4] += plans.worksheets.len();
        if let Some(e) = expected(id) {
            let want: BTreeMap<String, usize> = e
                .diagnostics
                .iter()
                .map(|(code, n)| ((*code).to_owned(), *n))
                .collect();
            failures.check(
                (exact, approximate, unsupported, not_planned)
                    == (e.exact, e.approximate, e.unsupported, e.not_planned),
                id,
                || {
                    format!(
                        "support counts {:?}, expected {:?}",
                        (exact, approximate, unsupported, not_planned),
                        (e.exact, e.approximate, e.unsupported, e.not_planned)
                    )
                },
            );
            failures.check(codes == want, id, || {
                format!("diagnostics {codes:?}, expected {want:?}")
            });
        }

        if let Some(capture) = capture(id) {
            compared += 1;
            let with = rfm_visual::plan(&workbook, &model, Some(&capture));
            check_invariants(id, &workbook, &model, &with, &mut failures);
            let comparison = rfm_visual::compare(&with, &model, &capture);
            let offline = rfm_visual::compare(&plans, &model, &capture);
            let numbers = agreement(&comparison.summary, &offline.summary);
            eprintln!(
                "{id}: {numbers:?} {:?}; offline {:?}; inference misses {:?}",
                comparison.summary.disagreements,
                offline.summary.disagreements,
                comparison.summary.inference.misses
            );
            for w in comparison.worksheets.iter().chain(&offline.worksheets) {
                for d in &w.disagreements {
                    eprintln!("  {} {d:?}", w.worksheet);
                }
            }
            if let Some(want) = expected_agreement(id) {
                failures.check(numbers == want, id, || {
                    format!("agreement {numbers:?}, expected {want:?}")
                });
                failures.check(comparison.summary.disagreements.is_empty(), id, || {
                    format!("disagreements {:?}", comparison.summary.disagreements)
                });
            }
        }
    }
    eprintln!(
        "corpus: {} planned ({} exact, {} approximate, {} unsupported), {} not planned; \
         {compared} compared",
        totals[4], totals[0], totals[1], totals[2], totals[3]
    );
    if rfm_testkit::corpus::is_required() && samples.len() == 8 {
        failures.check(totals[4] == 116, "corpus", || {
            format!("{} visible worksheets planned, expected 116", totals[4])
        });
    }
    assert!(failures.0.is_empty(), "{}", failures.0.join("\n"));
}

#[test]
fn corpus_plans_are_complete_and_agree_with_tableau() {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(run_corpus)
        .unwrap()
        .join()
        .unwrap();
}
