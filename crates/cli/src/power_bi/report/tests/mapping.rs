use rfm_powerbi::comparison::{Direction, SortKey, State};

use super::{project::copy_fixture, *};

const CARD: &str = "e2000000000000000001";
const TABLE: &str = "e2000000000000000004";
const COLUMNS: &[(&str, NativeType)] =
    &[("[group0]", NativeType::I64), ("[value0]", NativeType::F64)];

struct Bar {
    rows: Vec<(i64, Option<f64>)>,
    count: i64,
    failure: Option<join::QueryFailure>,
    order: Vec<SortKey>,
}

impl Bar {
    fn new(rows: &[(i64, Option<f64>)], count: i64) -> Self {
        Self {
            rows: rows.to_vec(),
            count,
            failure: None,
            order: vec![],
        }
    }
}

impl QueryBoundary for Bar {
    fn app(&mut self, r: AppRequest<'_>) -> Reply {
        if r.visual() != BAR {
            return Typed(vec![], false).app(r);
        }
        if let Some(failure) = self.failure {
            return Reply {
                revision: Revision::Verified,
                result: Err(failure),
            };
        }
        reply(
            COLUMNS,
            self.rows
                .iter()
                .map(|&(key, n)| vec![Atom::Integer(key), n.map_or(Atom::Blank, Atom::Real)]),
        )
    }

    fn count(&mut self, r: CountPlan<'_>) -> Reply {
        if r.visual() == BAR {
            assert!(
                self.failure.is_none(),
                "must not count after an engine failure"
            );
            reply(
                &[("[GroupCount]", NativeType::I64)],
                [vec![Atom::Integer(self.count)]],
            )
        } else {
            Typed(vec![], false).count(r)
        }
    }

    fn engine_order(&self, _: &str, visual: &str) -> Option<&[SortKey]> {
        (visual == BAR).then_some(&self.order)
    }
}

fn capture() -> Value {
    serde_json::from_slice(CAPTURE).unwrap()
}

fn with_capture(
    project: &Path,
    doc: &Value,
    judge: impl FnOnce(&ComparisonProject, Evidence<'_>) -> join::ReportComparison,
) -> RunScorecard {
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let record = temp.path().join("capture.json");
    let bytes = serde_json::to_vec(doc).unwrap();
    Capture::parse(&bytes).unwrap();
    fs::write(&record, bytes).unwrap();
    run_fixture(
        input(project, temp.path(), ReportCapture::File(&record)),
        || {},
        judge,
    )
}

fn visual(card: &RunScorecard, id: &str) -> ReportVisual {
    let ScorecardSource::Report { report } = &card.source else {
        panic!("report card")
    };
    report
        .visuals
        .iter()
        .find(|v| v.id == format!("{PAGE}/{id}"))
        .unwrap()
        .clone()
}

fn bar_rows(doc: &mut Value, rows: &[(i64, Option<f64>)]) {
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["window"]["shownDetailRows"] = json!(rows.len());
    bar["rows"] = json!(
        rows.iter()
            .map(|(key, value)| json!({
                "role": "detail", "level": null,
                "cells": [key.to_string(), value.map(|n| n.to_string())],
            }))
            .collect::<Vec<_>>()
    );
}

#[test]
fn match_keeps_detail_rows_when_independent_count_counts_groups() {
    for (rows, groups, non_null) in [
        ([(0, None), (1, None), (2, None)], 0, 0),
        ([(0, Some(1.)), (1, None), (2, Some(2.))], 2, 2),
        ([(0, Some(1.)), (0, Some(2.)), (1, Some(3.))], 2, 3),
    ] {
        let mut doc = capture();
        bar_rows(&mut doc, &rows);
        let card = with_capture(&fixture(), &doc, |p, e| {
            let result = p.compare(e, settings(), &mut Bar::new(&rows, groups));
            let bar = result.pages[0]
                .visuals
                .iter()
                .find(|v| v.id == BAR)
                .unwrap();
            assert_eq!(bar.values.outcome, Outcome::ProducedValuesMatched);
            assert_eq!(bar.full_count, Some(groups as usize));
            result
        });
        let bar = visual(&card, BAR);
        assert_eq!(
            bar.outcome,
            Outcome::ProducedValuesMatched,
            "group count {groups}, non-null {non_null}"
        );
        assert_eq!(
            bar.evidence,
            Some(if non_null == 0 {
                ReportMatchEvidence::AllNull
            } else {
                ReportMatchEvidence::Substantive
            })
        );
        assert_eq!(
            (bar.capture_rows, bar.candidate_rows, bar.independent_count),
            (Some(3), Some(3), None)
        );
        let [measure] = bar.measures.as_slice() else {
            panic!("one declared measure")
        };
        assert_eq!(
            (measure.compared_detail_cells, measure.non_null_cells),
            (3, non_null)
        );
    }
}

#[test]
fn zero_detail_rows_are_not_a_match() {
    let mut doc = capture();
    bar_rows(&mut doc, &[]);
    for (claimed, reason) in [
        (false, Reason::BothTablesEmpty),
        (true, Reason::NoCellCompared),
    ] {
        let card = with_capture(&fixture(), &doc, |p, e| {
            let mut answer = p.compare(e, settings(), &mut Bar::new(&[], 0));
            if claimed {
                // The join holds two empty tables. Only the wire-boundary fallback is synthetic.
                let bar = answer.pages[0]
                    .visuals
                    .iter_mut()
                    .find(|v| v.id == BAR)
                    .unwrap();
                bar.values.outcome = Outcome::ProducedValuesMatched;
                bar.values.reasons.clear();
            }
            answer
        });
        let bar = visual(&card, BAR);
        assert_eq!(bar.outcome, Outcome::ProducedNotCompared);
        assert_eq!(bar.reasons, [reason]);
        assert_eq!(
            (bar.capture_rows, bar.candidate_rows, bar.independent_count),
            (Some(0), Some(0), Some(0))
        );
    }
}

fn rekey(doc: &mut Value) {
    let page = &mut doc["pages"][0];
    let state: State = serde_json::from_value(page["state"].clone()).unwrap();
    page["stateKey"] = json!(state.key().unwrap());
}

#[test]
fn all_window_arms_map_to_card_diagnostics_only() {
    let tree = copy_fixture();
    project::sort_bar_by_bucket(tree.path());
    let mut doc = capture();
    let column_id = "[\"group\",\"Invented\",\"Bucket\",null]".to_owned();
    let sort = json!([{"columnId":column_id,"direction":"asc"}]);
    doc["pages"][0]["state"]["sort"]["value"]
        .as_array_mut()
        .unwrap()
        .push(json!({"visualId":BAR,"keys":sort}));
    rekey(&mut doc);
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["status"] = json!("windowed");
    bar["reason"] = json!("windowed");
    bar["rows"].as_array_mut().unwrap().truncate(2);
    bar["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":2,
        "totalDetailRows":3,"sort":sort,"requested":null,"basis":null});
    for (window, expected) in [
        (WindowCheck::Matched, ReportWindowCheck::Matched),
        (WindowCheck::Mismatched, ReportWindowCheck::Mismatched),
        (WindowCheck::NotCompared, ReportWindowCheck::NotCompared),
        (
            WindowCheck::NotComparedFor(Reason::MatchingUndecided),
            ReportWindowCheck::NotCompared,
        ),
    ] {
        let mut doc = doc.clone();
        let first = if window == WindowCheck::Mismatched {
            100.
        } else {
            1730.991
        };
        let mut boundary = Bar::new(&[(0, Some(first)), (1, Some(1732.)), (2, Some(1734.69))], 3);
        if window != WindowCheck::NotCompared {
            boundary.order.push(SortKey {
                column_id: column_id.clone(),
                direction: Direction::Asc,
            });
        }
        if matches!(window, WindowCheck::NotComparedFor(_)) {
            // The first bucket's 401² mixed decimal/real pairs exceed the matching budget.
            let bar = &mut doc["pages"][0]["visuals"][1];
            bar["columns"][1]["type"] = json!("decimal4");
            let template = bar["rows"][0].clone();
            bar["rows"] = json!(
                (0..401)
                    .map(|i| {
                        let mut row = template.clone();
                        row["cells"] = json!(["0", (i * 10_000).to_string()]);
                        row
                    })
                    .collect::<Vec<_>>()
            );
            bar["window"]["shownDetailRows"] = json!(401);
            bar["window"]["totalDetailRows"] = json!(402);
            boundary.rows = (0..401).rev().map(|i| (0, Some(f64::from(i)))).collect();
            boundary.rows[0] = (0, Some(900.));
            boundary.rows.push((1, Some(0.)));
            boundary.count = 2;
        }
        let card = with_capture(tree.path(), &doc, |p, e| {
            let answer = p.compare(e, settings(), &mut boundary);
            let v = answer.pages[0]
                .visuals
                .iter()
                .find(|v| v.id == BAR)
                .unwrap();
            assert_eq!(v.values.reasons, [Reason::Windowed]);
            assert_eq!(v.window, window);
            answer
        });
        let bar = visual(&card, BAR);
        assert_eq!(bar.window_check, Some(expected), "{window:?}");
        assert_eq!(bar.outcome, Outcome::ProducedNotCompared);
        assert_eq!(bar.reasons, [Reason::Windowed]);
        assert_eq!(card.result, RunResult::NotFullyCompared);
    }
}

#[test]
fn matcher_disagreement_is_not_carried_and_decides_nothing() {
    let cards = [false, true].map(|disagreed| {
        let card = with_capture(&fixture(), &capture(), |p, e| {
            let mut answer = p.compare(e, settings(), &mut Typed(vec![], false));
            answer.pages[0]
                .visuals
                .iter_mut()
                .find(|v| v.id == BAR)
                .unwrap()
                .values
                .matcher_disagrees = disagreed;
            answer
        });
        assert_eq!(visual(&card, BAR).outcome, Outcome::ProducedValuesMatched);
        serde_json::to_value(card).unwrap()
    });
    assert!(!cards[1].to_string().contains("matcherDisagrees"));
    assert_eq!(cards[0]["report"], cards[1]["report"]);
    assert_eq!(cards[0]["result"], cards[1]["result"]);
}

#[test]
fn engine_failures_keep_their_reason_without_record() {
    for (failure, reason) in [
        (join::QueryFailure::Refused, Reason::AppQueryRefused),
        (join::QueryFailure::TimedOut, Reason::QueryTimedOut),
        (join::QueryFailure::MemoryLimit, Reason::QueryMemoryLimit),
    ] {
        let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let card = run_fixture(
            input(&fixture(), out.path(), ReportCapture::Missing),
            || {},
            |p, e| {
                p.compare(
                    e,
                    settings(),
                    &mut Bar {
                        failure: Some(failure),
                        ..Bar::new(&[], 0)
                    },
                )
            },
        );
        let bar = visual(&card, BAR);
        assert_eq!(card.result, RunResult::Failed);
        assert_eq!(bar.outcome, Outcome::ProducedValuesFailed);
        assert_eq!(bar.reasons, [reason]);
        assert_eq!((bar.capture_rows, bar.candidate_rows), (None, None));
    }
}

#[test]
fn failed_comparison_keeps_both_row_counts_and_omits_nonfinite_maximum() {
    use G1Class::{ExtraGroups, MeasureValues, RowCount};

    let mut doc = capture();
    let rows = [(0, Some(1e308)), (1, Some(1.)), (2, Some(2.))];
    bar_rows(&mut doc, &rows);
    let card = with_capture(&fixture(), &doc, |p, e| {
        let rows = [
            (0, Some(-1e308)),
            (1, Some(1.)),
            (2, Some(2.)),
            (3, Some(4.)),
        ];
        let answer = p.compare(e, settings(), &mut Bar::new(&rows, 3));
        let v = answer.pages[0]
            .visuals
            .iter()
            .find(|v| v.id == BAR)
            .unwrap();
        let [stats] = v.values.measures.values().collect::<Vec<_>>()[..] else {
            panic!("one measure from the join")
        };
        assert_eq!(stats.established.largest_difference, Some(f64::INFINITY));
        answer
    });
    let bar = visual(&card, BAR);
    assert_eq!(card.result, RunResult::Failed);
    assert_eq!(bar.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(
        bar.reasons,
        [RowCount, ExtraGroups, MeasureValues].map(Reason::Mismatch)
    );
    assert_eq!((bar.capture_rows, bar.candidate_rows), (Some(3), Some(4)));
    let [measure] = bar.measures.as_slice() else {
        panic!("one declared measure")
    };
    assert_eq!(measure.compared_detail_cells, 3);
    assert!(
        serde_json::to_value(measure)
            .unwrap()
            .get("maxAbsoluteDifference")
            .is_none()
    );
}

#[test]
fn rollups_derive_from_exact_in_scope_visuals() {
    for (keep, all_null, expected, outcomes) in [
        (
            &[BAR, LINE][..],
            false,
            RunResult::PassedNotFullyEvaluated,
            &[
                Outcome::ProducedValuesMatched,
                Outcome::ProducedValuesMatched,
            ][..],
        ),
        (
            &[BAR][..],
            true,
            RunResult::NotFullyCompared,
            &[Outcome::ProducedValuesMatched][..],
        ),
        (&[][..], false, RunResult::NotFullyCompared, &[][..]),
        (
            &[BAR, TABLE][..],
            false,
            RunResult::NotFullyCompared,
            &[Outcome::ProducedValuesMatched, Outcome::NotProduced][..],
        ),
    ] {
        let tree = copy_fixture();
        let mut doc = capture();
        for id in [CARD, BAR, LINE, TABLE] {
            if !keep.contains(&id) {
                fs::remove_dir_all(tree.path().join(project::VISUALS).join(id)).unwrap();
            }
        }
        if all_null {
            bar_rows(&mut doc, &[(0, None), (1, None), (2, None)]);
        }
        let page = &mut doc["pages"][0];
        page["visuals"]
            .as_array_mut()
            .unwrap()
            .retain(|v| keep.iter().any(|id| v["sdkVisualId"] == *id));
        page["sdkVisualCount"] = json!(keep.len());
        if !keep.contains(&TABLE) {
            page["state"]["sort"]["value"] = json!([]);
        }
        rekey(&mut doc);
        let record = tree.path().join("capture.json");
        let bytes = serde_json::to_vec(&doc).unwrap();
        Capture::parse(&bytes).unwrap();
        fs::write(&record, bytes).unwrap();
        let out = tree.path().join("card");
        let args = input(tree.path(), &out, ReportCapture::File(&record));
        let code = crate::run::dispatch(
            SourceRun::Report(args),
            |input, bytes| {
                compare(input, bytes, |p, e| {
                    if all_null {
                        p.compare(
                            e,
                            settings(),
                            &mut Bar::new(&[(0, None), (1, None), (2, None)], 0),
                        )
                    } else {
                        p.compare(e, settings(), &mut Typed(vec![], false))
                    }
                })
            },
            RULES,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(5));
        let card: RunScorecard =
            serde_json::from_slice(&fs::read(out.join("scorecard.json")).unwrap()).unwrap();
        assert_eq!(card.result, expected);
        assert!(!card.passed);
        let ScorecardSource::Report { report } = card.source else {
            panic!("report card")
        };
        assert_eq!(
            report.visuals.iter().map(|v| v.outcome).collect::<Vec<_>>(),
            outcomes
        );
    }
}
