use rfm_powerbi::comparison::{Direction, SortKey, State};

use super::{project::copy_fixture, *};

#[path = "mapping/precedence.rs"]
mod precedence;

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
    let bytes = written_card(project, doc, judge);
    serde_json::from_slice(&bytes).unwrap()
}

fn written_card(
    project: &Path,
    doc: &Value,
    judge: impl FnOnce(&ComparisonProject, Evidence<'_>) -> join::ReportComparison,
) -> Vec<u8> {
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let record = temp.path().join("capture.json");
    let bytes = serde_json::to_vec(doc).unwrap();
    Capture::parse(&bytes).unwrap();
    fs::write(&record, bytes).unwrap();
    run_report(
        input(project, temp.path(), ReportCapture::File(&record)),
        |input, bytes| compare(input, bytes, judge),
    )
    .unwrap();
    fs::read(temp.path().join("scorecard.json")).unwrap()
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

fn complete_bar(doc: &mut Value, rows: usize) {
    doc["pages"][0]["visuals"][1]["window"] = json!({
        "mode":"complete", "offset":0, "shownDetailRows":rows, "totalDetailRows":rows,
        "sort":[], "requested":null, "basis":"noReduction"
    });
}

fn held_measure(id: &str) -> ReportMeasure {
    ReportMeasure {
        column: id.into(),
        ..ReportMeasure::default()
    }
}

#[test]
fn finite_mixed_failure_counts_only_captured_detail_rows() {
    use G1Class::{MeasureValues, MissingGroups, RowCount};

    let mut doc = capture();
    bar_rows(&mut doc, &[(0, Some(1.)), (0, Some(2.)), (1, Some(5.))]);
    complete_bar(&mut doc, 3);
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["columns"][1]["type"] = json!("decimal4");
    for (row, units) in bar["rows"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(["10000", "20000", "50000"])
    {
        row["cells"][1] = json!(units);
    }
    bar["rows"].as_array_mut().unwrap().push(json!({
        "role":"grandTotal", "level":null, "cells":[null,"80000"]
    }));
    let compare = |last| {
        let card = with_capture(&fixture(), &doc, |p, e| {
            p.compare(
                e,
                settings(),
                &mut Bar::new(&[(0, Some(1.)), (0, Some(2.)), (1, Some(last))], 2),
            )
        });
        visual(&card, BAR)
    };
    let total_only = compare(5.);
    assert_eq!(total_only.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(
        total_only.reasons,
        [RowCount, MissingGroups].map(Reason::Mismatch)
    );

    let bar = compare(7.);
    assert_eq!(bar.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(
        bar.reasons,
        [RowCount, MissingGroups, MeasureValues].map(Reason::Mismatch)
    );
    assert_eq!(
        (bar.capture_rows, bar.candidate_rows, bar.independent_count),
        (Some(3), Some(3), Some(2))
    );
    assert_eq!(
        bar.measures,
        [ReportMeasure {
            column: AMOUNT.into(),
            compared_cells: 3,
            compared_detail_cells: 3,
            identical_cells: 2,
            non_null_cells: 3,
            mixed_type_cells: 3,
            max_absolute_difference: Some(2.),
        }]
    );
}

#[test]
fn statistical_holds_write_only_zero_stubs() {
    for reason in [
        Reason::ReductionPossible,
        Reason::DiffersUnderReduction,
        Reason::MatchingUndecided,
    ] {
        let mut doc = capture();
        let mut rows = vec![(0, Some(1.)), (1, Some(2.)), (2, Some(3.))];
        if reason == Reason::MatchingUndecided {
            rows.extend((1..401).map(|i| (0, Some(f64::from(i) + 1.))));
        }
        bar_rows(&mut doc, &rows);
        let capture_len = rows.len() as u64;
        if reason == Reason::MatchingUndecided {
            let bar = &mut doc["pages"][0]["visuals"][1];
            bar["columns"][1]["type"] = json!("decimal4");
            for row in bar["rows"].as_array_mut().unwrap() {
                let i: i64 = row["cells"][1].as_str().unwrap().parse().unwrap();
                row["cells"][1] = json!((i * 10_000).to_string());
            }
        }
        if reason != Reason::ReductionPossible {
            rows[0].1 = Some(900.);
        }
        rows.push((3, Some(4.)));
        let card = with_capture(&fixture(), &doc, |p, e| {
            let result = p.compare(e, settings(), &mut Bar::new(&rows, 4));
            let values = &result.pages[0]
                .visuals
                .iter()
                .find(|v| v.id == BAR)
                .unwrap()
                .values;
            assert!(
                values.measures[AMOUNT].established.compared > 0,
                "{reason:?}"
            );
            result
        });
        let bar = visual(&card, BAR);
        assert_eq!(
            (bar.outcome, bar.reasons),
            (Outcome::ProducedNotCompared, vec![reason])
        );
        assert_eq!(
            (bar.capture_rows, bar.candidate_rows, bar.independent_count),
            (Some(capture_len), Some(capture_len + 1), Some(4))
        );
        assert_eq!(bar.measures, [amount_stub()]);
    }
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
        if !matches!(window, WindowCheck::NotComparedFor(_)) {
            assert_eq!(
                (bar.capture_rows, bar.candidate_rows, bar.independent_count),
                (
                    Some(2),
                    Some(3),
                    (window != WindowCheck::NotCompared).then_some(3)
                )
            );
        }
        assert_eq!(card.result, RunResult::NotFullyCompared);
    }
}

#[test]
fn matcher_disagreement_is_not_carried_and_decides_nothing() {
    let cards = [false, true].map(|disagreed| {
        let bytes = written_card(&fixture(), &capture(), |p, e| {
            let mut answer = p.compare(e, settings(), &mut Typed(vec![], true));
            for item in &mut answer.pages[0].visuals {
                item.values.matcher_disagrees = disagreed;
            }
            answer
        });
        let card: RunScorecard = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(card.result, RunResult::Failed);
        for (id, verdict, reasons) in [
            (BAR, Outcome::ProducedValuesMatched, &[][..]),
            (
                CARD,
                Outcome::ProducedNotCompared,
                &[Reason::QueryNotRun][..],
            ),
            (
                LINE,
                Outcome::ProducedValuesFailed,
                &[Reason::Mismatch(G1Class::MeasureValues)][..],
            ),
        ] {
            let v = visual(&card, id);
            assert_eq!((v.outcome, v.reasons.as_slice()), (verdict, reasons));
        }
        assert!(
            !std::str::from_utf8(&bytes)
                .unwrap()
                .contains("\"matcherDisagrees\"")
        );
        bytes
    });
    assert!(
        cards[0] == cards[1],
        "the private diagnostic changed the written card"
    );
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

#[test]
fn dispatch_rolls_up_a_failure_or_two_matches_beside_exclusions_and_an_empty_page() {
    use rfm_ir::gates::{ReportOutcome, ReportRollup, ReportVisualRollup};
    use rfm_testkit::powerbi::{page, visual as saved_visual};

    let tree = copy_fixture();
    let mut doc = capture();
    let visuals = tree.path().join(project::VISUALS);
    for id in [CARD, TABLE] {
        fs::remove_dir_all(visuals.join(id)).unwrap();
    }
    let label = visuals.join("label");
    fs::create_dir(&label).unwrap();
    fs::write(
        label.join("visual.json"),
        saved_visual("label", json!({"visualType":"textbox"})).to_string(),
    )
    .unwrap();
    let mut label = doc["pages"][0]["visuals"][0].clone();
    label["sdkVisualId"] = json!("label");
    label["kind"] = json!("textbox");
    let page_doc = &mut doc["pages"][0];
    page_doc["visuals"]
        .as_array_mut()
        .unwrap()
        .retain(|v| v["sdkVisualId"] == BAR || v["sdkVisualId"] == LINE);
    page_doc["visuals"].as_array_mut().unwrap().push(label);
    page_doc["sdkVisualCount"] = json!(3);
    page_doc["state"]["sort"]["value"] = json!([]);
    rekey(&mut doc);
    for id in ["empty", "hidden"] {
        let folder = tree
            .path()
            .join("Invented.Report/definition/pages")
            .join(id);
        fs::create_dir(&folder).unwrap();
        let mut saved = page(id, id);
        if id == "hidden" {
            saved["visibility"] = json!("HiddenInViewMode");
        }
        fs::write(folder.join("page.json"), saved.to_string()).unwrap();
    }
    let mut empty = doc["pages"][0].clone();
    empty["pageId"] = json!("empty");
    empty["visuals"] = json!([]);
    empty["sdkVisualCount"] = json!(0);
    doc["pages"].as_array_mut().unwrap().push(empty);
    let record = tree.path().join("capture.json");
    fs::write(&record, serde_json::to_vec(&doc).unwrap()).unwrap();

    for different in [true, false] {
        let out = tree
            .path()
            .join(if different { "failed" } else { "matched" });
        let code = crate::run::dispatch(
            SourceRun::Report(input(tree.path(), &out, ReportCapture::File(&record))),
            |input, bytes| {
                compare(input, bytes, |p, e| {
                    p.compare(e, settings(), &mut Typed(vec![], different))
                })
            },
            RULES,
        );
        let expected = if different {
            assert!(code.unwrap_err().to_string().starts_with(&format!(
                "The report did not pass: \"{PAGE}/{LINE}\": measureValues;"
            )));
            RunResult::Failed
        } else {
            assert_eq!(code.unwrap(), ExitCode::from(5));
            RunResult::PassedNotFullyEvaluated
        };
        let card: RunScorecard =
            serde_json::from_slice(&fs::read(out.join("scorecard.json")).unwrap()).unwrap();
        assert_eq!((card.result, card.passed), (expected, false));
        assert_eq!(visual(&card, BAR).outcome, Outcome::ProducedValuesMatched);
        assert_eq!(
            visual(&card, LINE).outcome,
            if different {
                Outcome::ProducedValuesFailed
            } else {
                Outcome::ProducedValuesMatched
            }
        );
        let ScorecardSource::Report { report } = card.source else {
            panic!("report card")
        };
        let visuals = ReportVisualRollup {
            outcome: if different {
                ReportOutcome::ProducedValuesFailed
            } else {
                ReportOutcome::ProducedValuesMatched
            },
            expected_visuals: 2,
            compared_visuals: 2,
            substantive_matches: 2 - u64::from(different),
            all_null_matches: 0,
            failed_visuals: u64::from(different),
            not_produced_visuals: 0,
            excluded_visuals: 1,
        };
        assert_eq!(
            report.rollup,
            ReportRollup {
                visuals: visuals.clone(),
                expected_pages: 2,
                compared_pages: 1,
                missing_pages: 0,
                excluded_pages: 1,
            }
        );
        assert_eq!(report.pages.len(), 2);
        assert_eq!(
            (&*report.pages[0].input.id, &report.pages[0].rollup),
            (PAGE, &visuals)
        );
        assert_eq!(
            (
                &*report.pages[1].input.id,
                report.pages[1].input.coverage,
                &report.pages[1].rollup
            ),
            (
                "empty",
                ReportCoverage::Present,
                &ReportVisualRollup::default()
            )
        );
    }
}
