//! Wire compatibility between legacy Tableau and tagged report scorecards.
#![allow(clippy::unwrap_used, reason = "synthetic wire fixtures")]

use rfm_ir::gates::{ReportVisualReason, RunScorecard, report_source_digest};
use serde_json::{Value, json};

const RULES_PRINT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn common() -> Value {
    json!({
        "version": 8, "tool": {"version": "0", "commit": "test"},
        "passed": false, "result": "failed", "tokens": 0, "gates": [],
        "dashboards": [], "worksheets": [], "steps": [], "placeholders": {},
        "diagnostics": {}, "artifacts": {}
    })
}

fn complete() -> Value {
    let mut card = common();
    card["version"] = 9.into();
    card["result"] = "passedNotFullyEvaluated".into();
    card["capturedAt"] = "2026-01-15T12:00:00Z".into();
    card["unevaluated"] = json!([{"gate":"g0","cause":"notRun","supply":"a gate run"}]);
    let rollup = json!({
        "outcome": "producedValuesMatched", "expectedVisuals": 1, "comparedVisuals": 1,
        "substantiveMatches": 1, "allNullMatches": 0, "failedVisuals": 0,
        "notProducedVisuals": 0, "excludedVisuals": 1
    });
    let mut report_rollup = rollup.clone();
    report_rollup["expectedPages"] = 1.into();
    report_rollup["comparedPages"] = 1.into();
    report_rollup["missingPages"] = 0.into();
    report_rollup["excludedPages"] = 1.into();
    card["report"] = json!({
        "file": "toy.report", "kind": "toy", "evidenceStatus": "available",
        "rulesPrint": RULES_PRINT, "sourceDigest": RULES_PRINT, "captureDigest": RULES_PRINT,
        "pageScope": [{"id":"hidden","inScope":false}, {"id":"p","inScope":true}],
        "pages": [{
            "id": "p", "coverage": "present", "rollup": rollup,
            "visualScope": [{"id":"label","inScope":false}, {"id":"v","inScope":true}],
            "exclusions": [{"id":"label","kind":"textBox","reason":"nonData"}]
        }],
        "excludedPages": [{"id":"hidden","kind":"page","reason":"hidden"}],
        "visuals": [{
            "id": "v", "pageId": "p", "outcome": "producedValuesMatched", "reasons": [],
            "evidence": "substantive", "captureRows": 1, "candidateRows": 1,
            "independentCount": 1, "measureIds": ["m"],
            "measures": [{
                "column":"m","comparedCells":1,"comparedDetailCells":1,
                "identicalCells":1,"nonNullCells":1,"mixedTypeCells":0
            }]
        }],
        "rollup": report_rollup
    });
    card
}

#[test]
fn complete_report_preserves_the_full_wire() {
    let card = complete();
    let read: RunScorecard = serde_json::from_value(card.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(read).unwrap()["report"],
        card["report"],
        "the report round trip lost contract fields"
    );
}

fn assert_report_refusal(card: Value, reason: &str) {
    let Err(error) = serde_json::from_value::<RunScorecard>(card) else {
        panic!("the reader accepted an otherwise consistent forged report");
    };
    let expected = format!("invalid report card: {reason}");
    let actual = error.to_string();
    assert!(
        actual == expected
            || actual
                .strip_prefix(&expected)
                .is_some_and(|s| s.starts_with(" (")),
        "expected {expected:?}, got {actual:?}"
    );
}

fn missing_page(card: &mut Value) {
    let page = &mut card["report"]["pages"][0];
    page["coverage"] = "missing".into();
    page["missingReason"] = "noRecord".into();
    card["report"]["rollup"]["missingPages"] = 1.into();
}

fn hold(card: &mut Value) {
    let visual = &mut card["report"]["visuals"][0];
    visual["outcome"] = "producedNotCompared".into();
    visual["reasons"] = json!(["noUsableEvidence"]);
    visual.as_object_mut().unwrap().remove("evidence");
    visual["measures"][0] = json!({
        "column":"m","comparedCells":0,"comparedDetailCells":0,
        "identicalCells":0,"nonNullCells":0,"mixedTypeCells":0
    });
    card["result"] = "notFullyCompared".into();
    let report = &mut card["report"];
    for tally in ["/pages/0/rollup", "/rollup"] {
        let tally = report.pointer_mut(tally).unwrap();
        tally["outcome"] = "producedNotCompared".into();
        tally["comparedVisuals"] = 0.into();
        tally["substantiveMatches"] = 0.into();
    }
    report["rollup"]["comparedPages"] = 0.into();
}

const OUTCOME_ERROR: &str = "visual outcome, reasons or measured evidence are inconsistent";
const PAIRING_ERROR: &str = "inconsistent window check, refusal code or match evidence";
const MEASURES_ERROR: &str = "measures do not match the ordered declaration";
const COVERAGE_ERROR: &str = "page coverage and missing reason disagree with evidence";
const PAGES_ERROR: &str = "page or visual inventory does not match the ordered declaration";
const VISUALS_ERROR: &str = "visual inventory does not match the ordered, report-wide declaration";
const ROLLUP_ERROR: &str = "roll-up, result or failures disagree with evidence";
const TIMESTAMP_ERROR: &str = "capturedAt must be RFC 3339 and agree with evidence status";
const CAPTURE_ERROR: &str = "capture digest disagrees with evidence status or is not SHA-256";
const DIFFERENCE_ERROR: &str =
    "maximum absolute difference must be measured, finite and nonnegative";
const COUNTS_ERROR: &str = "measure counts exceed their denominators";
const GATE_ERROR: &str = "report claims a pass or has inconsistent gate coverage";
const UNUSABLE_MEASUREMENTS_ERROR: &str =
    "unusable evidence cannot carry row counts or a window check";

fn clear_row_counts(visual: &mut Value) {
    let visual = visual.as_object_mut().unwrap();
    for field in ["captureRows", "candidateRows", "independentCount"] {
        visual.remove(field);
    }
}

#[test]
fn report_reader_refuses_capture_rows_on_an_unusable_page() {
    let mut card = complete();
    hold(&mut card);
    missing_page(&mut card);
    let visual = &mut card["report"]["visuals"][0];
    clear_row_counts(visual);
    visual["captureRows"] = 1.into();
    assert_report_refusal(
        card,
        &format!("{UNUSABLE_MEASUREMENTS_ERROR} (visual \"v\")"),
    );
}

#[test]
fn report_reader_refuses_candidate_rows_or_independent_counts_on_an_unusable_page() {
    for field in ["candidateRows", "independentCount"] {
        let mut card = complete();
        hold(&mut card);
        missing_page(&mut card);
        let visual = &mut card["report"]["visuals"][0];
        clear_row_counts(visual);
        visual[field] = 1.into();
        assert_report_refusal(
            card,
            &format!("{UNUSABLE_MEASUREMENTS_ERROR} (visual \"v\")"),
        );
    }
}

#[test]
fn report_reader_refuses_a_window_check_on_an_unusable_page() {
    let mut card = complete();
    hold(&mut card);
    missing_page(&mut card);
    let visual = &mut card["report"]["visuals"][0];
    clear_row_counts(visual);
    visual["reasons"] = json!(["windowed"]);
    visual["windowCheck"] = "notCompared".into();
    assert_report_refusal(
        card,
        &format!("{UNUSABLE_MEASUREMENTS_ERROR} (visual \"v\")"),
    );
}

#[test]
fn report_reader_refuses_more_differences_than_non_null_cells() {
    let mut card = complete();
    let visual = &mut card["report"]["visuals"][0];
    visual["evidence"] = "allNull".into();
    visual["measures"][0]["comparedCells"] = 5.into();
    visual["measures"][0]["identicalCells"] = 0.into();
    visual["measures"][0]["nonNullCells"] = 0.into();
    card["result"] = "notFullyCompared".into();
    for path in ["/report/rollup", "/report/pages/0/rollup"] {
        let rollup = card.pointer_mut(path).unwrap();
        rollup["substantiveMatches"] = 0.into();
        rollup["allNullMatches"] = 1.into();
        rollup["outcome"] = "producedValuesPartiallyCompared".into();
    }
    assert_report_refusal(
        card,
        "non-identical cells exceed non-null cells (measure \"m\", visual \"v\")",
    );
}

#[test]
fn report_reader_refuses_a_positive_difference_with_identical_cells() {
    let mut card = complete();
    card["report"]["visuals"][0]["measures"][0]["maxAbsoluteDifference"] = json!(1.0);
    assert_report_refusal(
        card,
        "maximum absolute difference is positive but all cells are identical (measure \"m\", visual \"v\")",
    );
}

#[test]
fn report_reader_refuses_a_forged_failed_check() {
    let mut card = complete();
    card["failedChecks"] = json!([{
        "gate":"g1", "subject":"v", "check":"values", "message":"invented failure"
    }]);
    assert_report_refusal(card, "failed checks disagree with report evidence");
}

#[test]
fn report_reader_refuses_an_accepted_deviation() {
    let mut card = complete();
    card["acceptedDeviations"] = json!({
        "file":"deviations.yaml", "source":"main", "entries":1, "matched":1
    });
    assert_report_refusal(card, "a report cannot carry accepted deviations");
}

#[test]
fn report_reader_names_the_page_in_a_coverage_refusal() {
    let mut card = complete();
    card["report"]["pages"][0]["missingReason"] = "noRecord".into();
    assert_report_refusal(
        card,
        "page coverage and missing reason disagree with evidence (page \"p\")",
    );
}

#[test]
fn report_reader_checks_page_and_report_totals_for_mixed_outcomes() {
    for (mode, outcome, result, compared, substantive, all_null, failed) in [
        (
            "held",
            "producedValuesPartiallyCompared",
            "notFullyCompared",
            1,
            1,
            0,
            0,
        ),
        ("failed", "producedValuesFailed", "failed", 2, 1, 0, 1),
        (
            "substantive",
            "producedValuesMatched",
            "passedNotFullyEvaluated",
            2,
            2,
            0,
            0,
        ),
        (
            "all-null",
            "producedValuesPartiallyCompared",
            "notFullyCompared",
            2,
            1,
            1,
            0,
        ),
    ] {
        let mut card = complete();
        card["result"] = result.into();
        if failed != 0 {
            card["failures"] = json!(["\"w\": cellType"]);
        }
        let report = &mut card["report"];
        let original = report["visuals"][0].clone();
        let mut second = original.clone();
        second["id"] = "w".into();
        match mode {
            "held" => {
                second["outcome"] = "producedNotCompared".into();
                second["reasons"] = json!(["windowed"]);
                second["windowCheck"] = "matched".into();
                second.as_object_mut().unwrap().remove("evidence");
                second["measures"][0] = json!({
                    "column":"m","comparedCells":0,"comparedDetailCells":0,
                    "identicalCells":0,"nonNullCells":0,"mixedTypeCells":0
                });
            }
            "failed" => {
                second["outcome"] = "producedValuesFailed".into();
                second["reasons"] = json!(["cellType"]);
                second.as_object_mut().unwrap().remove("evidence");
            }
            "all-null" => {
                second["evidence"] = "allNull".into();
                second["measures"][0]["nonNullCells"] = 0.into();
            }
            _ => {}
        }
        let mut third = original;
        third["id"] = "x".into();
        third["pageId"] = "q".into();
        report["visuals"] = json!([report["visuals"][0], second, third]);
        let mut other_page = report["pages"][0].clone();
        other_page["id"] = "q".into();
        other_page["visualScope"] = json!([{"id":"x","inScope":true}]);
        other_page["exclusions"] = json!([]);
        other_page["rollup"]["excludedVisuals"] = 0.into();
        report["pages"].as_array_mut().unwrap().push(other_page);
        report["pageScope"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"q","inScope":true}));
        report["pages"][0]["visualScope"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"w","inScope":true}));
        let tally = |plus| {
            json!({
                "outcome": outcome, "expectedVisuals": 2 + plus, "comparedVisuals": compared + plus,
                "substantiveMatches": substantive + plus, "allNullMatches": all_null,
                "failedVisuals": failed, "notProducedVisuals": 0, "excludedVisuals": 1
            })
        };
        report["pages"][0]["rollup"] = tally(0);
        report["rollup"] = tally(1);
        for (field, value) in [
            ("expectedPages", 2),
            ("comparedPages", 2),
            ("missingPages", 0),
            ("excludedPages", 1),
        ] {
            report["rollup"][field] = value.into();
        }
        let read: RunScorecard =
            serde_json::from_value(card.clone()).unwrap_or_else(|e| panic!("{mode}: {e}"));
        assert_eq!(
            serde_json::to_value(read).unwrap()["report"],
            card["report"],
            "{mode}"
        );

        let forged = if mode == "held" {
            "producedValuesMatched"
        } else {
            "producedValuesPartiallyCompared"
        };
        if mode == "held" || mode == "failed" {
            let mut page_forgery = card.clone();
            page_forgery["report"]["pages"][0]["rollup"]["outcome"] = forged.into();
            assert_report_refusal(page_forgery, ROLLUP_ERROR);
            card["report"]["rollup"]["outcome"] = forged.into();
            assert_report_refusal(card, ROLLUP_ERROR);
        }
    }
}

#[test]
fn report_reader_does_not_count_a_hold_with_match_evidence() {
    let mut card = complete();
    card["report"]["visuals"][0]["outcome"] = "producedNotCompared".into();
    card["report"]["visuals"][0]["reasons"] = json!(["noRecord"]);
    assert_report_refusal(card, PAIRING_ERROR);
}

#[test]
fn report_reader_does_not_count_an_all_null_match_as_substantive() {
    let mut card = complete();
    card["report"]["visuals"][0]["measures"][0]["nonNullCells"] = 0.into();
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_does_not_count_a_match_on_totals_alone() {
    let mut card = complete();
    let visual = &mut card["report"]["visuals"][0];
    for field in ["captureRows", "candidateRows", "independentCount"] {
        visual[field] = 0.into();
    }
    visual["measures"][0]["comparedDetailCells"] = 0.into();
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_requires_all_measures_to_cover_the_detail_rows() {
    let mut card = complete();
    let visual = &mut card["report"]["visuals"][0];
    visual["measureIds"] = json!(["m", "n"]);
    visual["measures"].as_array_mut().unwrap().push(json!({
        "column":"n","comparedCells":0,"comparedDetailCells":0,
        "identicalCells":0,"nonNullCells":0,"mixedTypeCells":0
    }));
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_refuses_more_detail_cells_than_compared_cells() {
    let mut card = complete();
    let visual = &mut card["report"]["visuals"][0];
    for field in ["captureRows", "candidateRows", "independentCount"] {
        visual[field] = 2.into();
    }
    visual["measures"][0]["comparedDetailCells"] = 2.into();
    assert_report_refusal(
        card,
        &format!("{COUNTS_ERROR} (measure \"m\", visual \"v\")"),
    );
}

#[test]
fn report_reader_refuses_a_failure_linked_only_to_an_excluded_page() {
    let mut card = complete();
    let mut failed = failure(&["cellType"])["report"]["visuals"][0].clone();
    failed["id"] = "w".into();
    failed["pageId"] = "hidden".into();
    card["report"]["visuals"]
        .as_array_mut()
        .unwrap()
        .push(failed);
    assert_report_refusal(card, "visual is linked to a page outside the declaration");
}

#[test]
fn report_reader_requires_a_reason_for_a_hold() {
    let mut card = complete();
    hold(&mut card);
    card["report"]["visuals"][0]["reasons"] = json!([]);
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_requires_the_refused_reason_for_not_produced() {
    let mut card = complete();
    hold(&mut card);
    let visual = &mut card["report"]["visuals"][0];
    visual["outcome"] = "notProduced".into();
    visual["reasons"] = json!(["noRecord"]);
    visual["refusalCode"] = "toy:UnsupportedVisible".into();
    card["report"]["rollup"]["notProducedVisuals"] = 1.into();
    card["report"]["pages"][0]["rollup"]["notProducedVisuals"] = 1.into();
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_does_not_allow_a_key_only_match() {
    let mut card = complete();
    card["result"] = "notFullyCompared".into();
    let report = &mut card["report"];
    let visual = &mut report["visuals"][0];
    visual["evidence"] = "allNull".into();
    visual["measureIds"] = json!([]);
    visual["measures"] = json!([]);
    for path in ["/pages/0/rollup", "/rollup"] {
        let rollup = report.pointer_mut(path).unwrap();
        rollup["outcome"] = "producedValuesPartiallyCompared".into();
        rollup["substantiveMatches"] = 0.into();
        rollup["allNullMatches"] = 1.into();
    }
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_does_not_allow_a_timestamp_for_missing_evidence() {
    let mut card = complete();
    hold(&mut card);
    missing_page(&mut card);
    let report = &mut card["report"];
    report["evidenceStatus"] = "missing".into();
    report.as_object_mut().unwrap().remove("captureDigest");
    clear_row_counts(&mut report["visuals"][0]);
    assert_report_refusal(card, TIMESTAMP_ERROR);
}

#[test]
fn report_reader_requires_ordered_unique_page_scope_and_measure_ids() {
    for repeat in [false, true] {
        let mut card = complete();
        let report = &mut card["report"];
        if repeat {
            let excluded = report["excludedPages"][0].clone();
            report["excludedPages"]
                .as_array_mut()
                .unwrap()
                .push(excluded);
            let scope = report["pageScope"][0].clone();
            report["pageScope"].as_array_mut().unwrap().insert(0, scope);
            report["rollup"]["excludedPages"] = 2.into();
        } else {
            report["pageScope"].as_array_mut().unwrap().reverse();
        }
        assert_report_refusal(card, PAGES_ERROR);

        let mut card = complete();
        let visual = &mut card["report"]["visuals"][0];
        let second_id = if repeat { "m" } else { "a" };
        let mut second = visual["measures"][0].clone();
        second["column"] = second_id.into();
        visual["measureIds"] = json!(["m", second_id]);
        visual["measures"].as_array_mut().unwrap().push(second);
        assert_report_refusal(card, MEASURES_ERROR);
    }
}

#[test]
fn report_reader_requires_compared_cells_for_a_maximum_difference() {
    let mut card = complete();
    hold(&mut card);
    card["report"]["visuals"][0]["measures"][0]["maxAbsoluteDifference"] = json!(0.0);
    assert_report_refusal(card, DIFFERENCE_ERROR);
}

#[test]
fn report_reader_requires_a_file_and_exclusion_kind() {
    let mut card = complete();
    card["report"]["file"] = "".into();
    assert_report_refusal(card, "empty report file or kind");
    let mut card = complete();
    card["report"]["pages"][0]["exclusions"][0]["kind"] = "".into();
    assert_report_refusal(card, VISUALS_ERROR);
}

#[test]
fn report_reader_checks_timestamp_ranges() {
    for stamp in [
        "2026-02-29T12:00:00Z",
        "2026-01-15T24:00:00Z",
        "2026-01-15T12:60:00Z",
        "2026-01-15T12:00:61Z",
        "2026-01-15T12:00:00+24:00",
        "2026-01-15T12:00:00+03:60",
    ] {
        let mut card = complete();
        card["capturedAt"] = stamp.into();
        assert_report_refusal(card, TIMESTAMP_ERROR);
    }
}

#[test]
fn report_reader_refuses_a_match_on_a_missing_page() {
    let mut card = complete();
    missing_page(&mut card);
    card["result"] = "notFullyCompared".into();
    card["report"]["pages"][0]["rollup"]["outcome"] = "producedValuesPartiallyCompared".into();
    card["report"]["rollup"]["outcome"] = "producedValuesPartiallyCompared".into();
    assert_report_refusal(card, UNUSABLE_MEASUREMENTS_ERROR);
}

#[test]
fn report_reader_refuses_a_matcher_failure_on_a_missing_page() {
    let mut card = complete();
    missing_page(&mut card);
    card["result"] = "failed".into();
    card["failures"] = json!(["\"v\": missingGroups"]);
    let report = &mut card["report"];
    let visual = &mut report["visuals"][0];
    clear_row_counts(visual);
    visual["outcome"] = "producedValuesFailed".into();
    visual["reasons"] = json!(["missingGroups"]);
    visual.as_object_mut().unwrap().remove("evidence");
    for tally in ["/pages/0/rollup", "/rollup"] {
        let tally = report.pointer_mut(tally).unwrap();
        tally["outcome"] = "producedValuesFailed".into();
        tally["substantiveMatches"] = 0.into();
        tally["failedVisuals"] = 1.into();
    }
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_refuses_a_present_page_with_invalid_evidence() {
    let mut card = complete();
    hold(&mut card);
    card["report"]["evidenceStatus"] = "invalid".into();
    assert_report_refusal(
        card,
        "page coverage and missing reason disagree with evidence",
    );
}

#[test]
fn report_reader_refuses_a_matcher_class_on_a_hold() {
    let mut card = complete();
    hold(&mut card);
    card["report"]["visuals"][0]["reasons"] = json!(["missingGroups"]);
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_refuses_a_refusal_reason_on_a_hold() {
    let mut card = complete();
    hold(&mut card);
    card["report"]["visuals"][0]["reasons"] = json!(["refused"]);
    assert_report_refusal(card, OUTCOME_ERROR);
}

#[test]
fn report_reader_refuses_a_query_failure_on_a_hold() {
    for reason in ["appQueryRefused", "queryMemoryLimit", "queryTimedOut"] {
        let mut card = complete();
        hold(&mut card);
        card["report"]["visuals"][0]["reasons"] = json!([reason]);
        assert_report_refusal(card, OUTCOME_ERROR);
    }
}

#[test]
fn report_reader_refuses_measured_counts_on_a_hold() {
    let mut card = complete();
    hold(&mut card);
    let measure = &mut card["report"]["visuals"][0]["measures"][0];
    measure["comparedCells"] = 1.into();
    measure["identicalCells"] = 1.into();
    assert_report_refusal(card, "unjudged measures must be zero-count stubs");
}

#[test]
fn report_reader_requires_a_timestamp_for_available_evidence() {
    let mut card = complete();
    card.as_object_mut().unwrap().remove("capturedAt");
    assert_report_refusal(
        card,
        "capturedAt must be RFC 3339 and agree with evidence status",
    );
}

#[test]
fn report_reader_requires_a_digest_for_available_evidence() {
    let mut absent = complete();
    absent["report"]
        .as_object_mut()
        .unwrap()
        .remove("captureDigest");
    let mut malformed = complete();
    malformed["report"]["captureDigest"] = "bad-digest".into();
    for card in [absent, malformed] {
        assert_report_refusal(
            card,
            "capture digest disagrees with evidence status or is not SHA-256",
        );
    }
}

#[test]
fn report_rejects_mutated_contract_fields() {
    let mutations = [
        ("version", json!(10), "unsupported report scorecard version"),
        ("report/kind", json!(""), "empty report file or kind"),
        (
            "report/sourceDigest",
            json!("BAD"),
            "`sourceDigest` must be 64 lowercase hexadecimal digits",
        ),
        ("report/captureDigest", Value::Null, "expected a string"),
        ("report/evidenceStatus", json!("missing"), CAPTURE_ERROR),
        ("capturedAt", json!("2026-01-15 12:00 UTC"), TIMESTAMP_ERROR),
        (
            "report/pageScope",
            json!([{"id":"p","inScope":true}]),
            PAGES_ERROR,
        ),
        ("report/pages", json!([]), PAGES_ERROR),
        ("report/pages/0/id", json!(""), PAGES_ERROR),
        ("report/pages/0/coverage", json!("missing"), COVERAGE_ERROR),
        (
            "report/pages/0/missingReason",
            json!("noRecord"),
            COVERAGE_ERROR,
        ),
        ("report/pages/0/visualScope/0/id", json!("v"), VISUALS_ERROR),
        (
            "report/pages/0/visualScope/1/id",
            json!("aaa"),
            VISUALS_ERROR,
        ),
        (
            "report/pages/0/exclusions/0/id",
            json!("extra"),
            VISUALS_ERROR,
        ),
        (
            "report/excludedPages/0/reason",
            json!("container"),
            PAGES_ERROR,
        ),
        ("report/visuals", json!([]), VISUALS_ERROR),
        ("report/visuals/0/pageId", json!("hidden"), VISUALS_ERROR),
        (
            "report/visuals/0/outcome",
            json!("producedNotCompared"),
            PAIRING_ERROR,
        ),
        (
            "report/visuals/0/refusalCode",
            json!("refusal"),
            PAIRING_ERROR,
        ),
        (
            "report/visuals/0/reasons",
            json!(["noRecord"]),
            OUTCOME_ERROR,
        ),
        (
            "report/visuals/0/windowCheck",
            json!("matched"),
            PAIRING_ERROR,
        ),
        (
            "report/visuals/0/measureIds",
            json!(["m", "m"]),
            MEASURES_ERROR,
        ),
        ("report/visuals/0/measures", json!([]), MEASURES_ERROR),
        (
            "report/visuals/0/measures/0/maxAbsoluteDifference",
            Value::Null,
            "expected f64",
        ),
        (
            "report/visuals/0/measures/0/column",
            json!("extra"),
            MEASURES_ERROR,
        ),
        (
            "report/visuals/0/measures/0/comparedDetailCells",
            json!(0),
            OUTCOME_ERROR,
        ),
        (
            "report/visuals/0/measures/0/identicalCells",
            json!(2),
            COUNTS_ERROR,
        ),
        (
            "report/visuals/0/measures/0/nonNullCells",
            json!(2),
            COUNTS_ERROR,
        ),
        (
            "report/visuals/0/measures/0/mixedTypeCells",
            json!(2),
            COUNTS_ERROR,
        ),
        (
            "report/visuals/0/measures/0/maxAbsoluteDifference",
            json!(-1),
            DIFFERENCE_ERROR,
        ),
        (
            "report/visuals/0/measures/0/maxAbsoluteDifference",
            json!("NaN"),
            "expected f64",
        ),
        ("report/visuals/0/captureRows", json!(0), COUNTS_ERROR),
        ("report/visuals/0/candidateRows", json!(2), OUTCOME_ERROR),
        ("report/visuals/0/independentCount", json!(2), OUTCOME_ERROR),
        ("report/visuals/0/evidence", json!("allNull"), OUTCOME_ERROR),
        (
            "report/pages/0/rollup/comparedVisuals",
            json!(0),
            ROLLUP_ERROR,
        ),
        ("report/rollup/missingPages", json!(1), ROLLUP_ERROR),
        ("failures", json!(["invented"]), ROLLUP_ERROR),
        ("result", json!("failed"), ROLLUP_ERROR),
        ("passed", json!(true), GATE_ERROR),
        ("unevaluated", json!([]), GATE_ERROR),
        ("gates", json!([{"gate":"g0","outcome":"pass"}]), GATE_ERROR),
        (
            "worksheets",
            json!([{"worksheet":"extra","planned":false,"dax":false}]),
            GATE_ERROR,
        ),
        (
            "dashboards",
            json!([{"dashboard":"extra","zones":0}]),
            GATE_ERROR,
        ),
    ];
    for (path, value, reason) in mutations {
        let mut card = complete();
        let path_pointer = format!("/{path}");
        if let Some(target) = card.pointer_mut(&path_pointer) {
            *target = value;
        } else {
            let (parent, key) = path_pointer.rsplit_once('/').unwrap();
            card.pointer_mut(parent).unwrap()[key] = value;
        }
        let Err(error) = serde_json::from_value::<RunScorecard>(card) else {
            panic!("{path} was accepted");
        };
        let error = error.to_string();
        let expected = format!("invalid report card: {reason}");
        if reason.starts_with("expected ") {
            assert!(error.ends_with(reason), "{path}: {error}");
        } else {
            assert!(
                error == expected
                    || error
                        .strip_prefix(&expected)
                        .is_some_and(|s| s.starts_with(" (")),
                "{path}: expected {expected:?}, got {error:?}"
            );
        }
    }
}

#[test]
fn skeletal_v9_report_is_not_a_finished_card() {
    let mut card = common();
    card["version"] = 9.into();
    card["report"] = json!({
        "file": "toy.report", "rulesPrint": RULES_PRINT, "evidenceStatus": "missing", "visuals": []
    });
    assert!(
        serde_json::from_value::<RunScorecard>(card).is_err(),
        "a skeletal v9 report was accepted"
    );
}

#[test]
fn report_has_a_tagged_identity_and_no_workbook() {
    let json = complete();
    let card: RunScorecard = serde_json::from_value(json.clone())
        .expect("a report needs neither a workbook nor a Tableau view URL");
    let output = serde_json::to_value(card).unwrap();
    assert_eq!(output["report"], json["report"]);
    assert_eq!(output["result"], "passedNotFullyEvaluated");
    assert_eq!(output["passed"], false);
    assert!(output.get("workbook").is_none());
}

#[test]
fn report_rejects_an_unknown_reason() {
    let error = serde_json::from_value::<ReportVisualReason>(json!("unknownReason"))
        .expect_err("an unknown visual reason must not be readable");
    assert!(
        error.to_string().contains("unknownReason"),
        "the unknown reason must be named: {error}"
    );
    let mut card = complete();
    card["report"]["visuals"][0]["reasons"] = json!(["unknownReason"]);
    let error = serde_json::from_value::<RunScorecard>(card).unwrap_err();
    assert!(error.to_string().contains("unknownReason"), "{error}");
}

#[test]
fn report_keeps_every_visual_reason_in_the_wire_list() {
    let card = failure(&["rowCount", "measureValues", "nullHandling"]);
    let read: RunScorecard = serde_json::from_value(card.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(read).unwrap()["report"]["visuals"],
        card["report"]["visuals"],
        "every matcher class must survive the wire round trip"
    );
}

fn failure(reasons: &[&str]) -> Value {
    let mut card = complete();
    card["result"] = "failed".into();
    card["failures"] = json!([format!("\"v\": {}", reasons.join(", "))]);
    let report = &mut card["report"];
    let v = report["visuals"][0].as_object_mut().unwrap();
    v.remove("evidence");
    v.insert("outcome".into(), "producedValuesFailed".into());
    v.insert("reasons".into(), json!(reasons));
    let set_failure = |r: &mut Value| {
        r["outcome"] = "producedValuesFailed".into();
        r["substantiveMatches"] = 0.into();
        r["failedVisuals"] = 1.into();
    };
    set_failure(&mut report["rollup"]);
    set_failure(&mut report["pages"][0]["rollup"]);
    card
}

#[test]
fn report_failures_refuse_indecisive_classes_and_mixed_reasons() {
    for valid in [
        &["cellType"][..],
        &["rowCount", "cellType", "unresolvedMatching"],
    ] {
        let read = serde_json::from_value::<RunScorecard>(failure(valid));
        assert!(read.is_ok(), "{valid:?}: {read:?}");
    }
    for invalid in [
        &["unresolvedMatching"][..],
        &["cellType", "unresolvedMatching"],
        &["appQueryRefused", "measureValues"],
        &["appQueryRefused", "queryMemoryLimit"],
        &["queryNotRun"],
        &[],
    ] {
        assert!(
            serde_json::from_value::<RunScorecard>(failure(invalid)).is_err(),
            "{invalid:?}"
        );
    }
}

#[test]
fn report_reader_rejects_repeated_excluded_visual_across_pages() {
    let mut card = complete();
    let report = &mut card["report"];
    report["pageScope"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"q", "inScope":true}));
    report["pages"].as_array_mut().unwrap().push(json!({
        "id":"q", "coverage":"present", "visualScope":[{"id":"label","inScope":false}],
        "exclusions":[{"id":"label","kind":"label","reason":"nonData"}],
        "rollup":{"outcome":"producedNotCompared","expectedVisuals":0,"comparedVisuals":0,
            "substantiveMatches":0,"allNullMatches":0,"failedVisuals":0,
            "notProducedVisuals":0,"excludedVisuals":1}
    }));
    report["rollup"]["expectedPages"] = 2.into();
    report["rollup"]["excludedVisuals"] = 2.into();
    let error = serde_json::from_value::<RunScorecard>(card).unwrap_err();
    assert!(
        error.to_string().contains("report-wide declaration"),
        "{error}"
    );
}

#[test]
fn report_reader_enforces_hold_and_refusal_pairings() {
    let mut card = complete();
    let report = &mut card["report"];
    let v = report["visuals"][0].as_object_mut().unwrap();
    v.remove("evidence");
    v.insert("outcome".into(), "producedNotCompared".into());
    v.insert("reasons".into(), json!(["windowed"]));
    v.insert(
        "measures".into(),
        json!([{
            "column":"m","comparedCells":0,"comparedDetailCells":0,
            "identicalCells":0,"nonNullCells":0,"mixedTypeCells":0
        }]),
    );
    let set_hold = |r: &mut Value| {
        r["outcome"] = "producedNotCompared".into();
        r["substantiveMatches"] = 0.into();
        r["comparedVisuals"] = 0.into();
    };
    set_hold(&mut report["rollup"]);
    set_hold(&mut report["pages"][0]["rollup"]);
    report["rollup"]["comparedPages"] = 0.into();
    card["result"] = "notFullyCompared".into();
    assert!(serde_json::from_value::<RunScorecard>(card.clone()).is_err());
    card["report"]["visuals"][0]["windowCheck"] = "matched".into();
    assert!(serde_json::from_value::<RunScorecard>(card.clone()).is_ok());

    let report = &mut card["report"];
    report["rollup"]["notProducedVisuals"] = 1.into();
    report["pages"][0]["rollup"]["notProducedVisuals"] = 1.into();
    let v = report["visuals"][0].as_object_mut().unwrap();
    v.remove("windowCheck");
    v.insert("outcome".into(), "notProduced".into());
    v.insert("reasons".into(), json!(["refused"]));
    assert!(serde_json::from_value::<RunScorecard>(card.clone()).is_err());
    card["report"]["visuals"][0]["refusalCode"] = "bad code".into();
    assert!(serde_json::from_value::<RunScorecard>(card.clone()).is_err());
    card["report"]["visuals"][0]["refusalCode"] = "toy:UnsupportedVisible".into();
    assert!(serde_json::from_value::<RunScorecard>(card).is_ok());
}

#[test]
fn source_digest_uses_exact_bytes_and_sorted_framed_relative_paths() {
    let a = ("a.txt", b"tree\r\n".as_slice());
    let z = ("z/part", b"\0body".as_slice());
    assert_eq!(
        report_source_digest(&[a]).unwrap(),
        "afa91e8dce27c0140f858e301fc1c0b96fc9754ddbc4c049d60690ba08b1bcda"
    );
    let expected = "3192dea085aec58c2c3519e0cb88f54d518f4ea330c6d18ed9caeabce1ac7a7a";
    assert_eq!(report_source_digest(&[a, z]).unwrap(), expected);
    assert_eq!(report_source_digest(&[z, a]).unwrap(), expected);
    assert_eq!(
        report_source_digest(&[]).unwrap_err().to_string(),
        "invalid report card: source definition has no files"
    );
    for path in [
        "a.txt",
        "/absolute",
        "C:/absolute",
        "sub/../relative",
        "sub/./relative",
        "sub//relative",
        r"sub\relative",
    ] {
        assert!(report_source_digest(&[a, (path, b"")]).is_err(), "{path}");
    }
}

#[test]
fn report_refuses_missing_or_null_visual_reasons() {
    let mut card = complete();
    card["report"]["visuals"][0]
        .as_object_mut()
        .unwrap()
        .remove("reasons");
    let error = serde_json::from_value::<RunScorecard>(card.clone()).unwrap_err();
    assert!(
        error.to_string().contains("missing field `reasons`"),
        "{error}"
    );

    card["report"]["visuals"][0]["reasons"] = Value::Null;
    let error = serde_json::from_value::<RunScorecard>(card).unwrap_err();
    assert!(error.to_string().contains("null"), "{error}");
}

#[test]
fn report_refuses_repeated_or_misordered_visual_reasons() {
    for reasons in [
        json!(["noRecord", "noRecord"]),
        json!(["measureValues", "rowCount"]),
        json!(["rowCount", "noRecord"]),
    ] {
        let mut card = complete();
        card["report"]["visuals"][0]["reasons"] = reasons;
        let error = serde_json::from_value::<RunScorecard>(card)
            .expect_err("a repeated or misordered reason list must not be readable");
        assert!(
            error
                .to_string()
                .contains("unique and in declaration order"),
            "{error}"
        );
    }
}

#[test]
fn report_reason_codes_agree_with_the_serialized_names() {
    let schema = rfm_ir::json_schema::<ReportVisualReason>();
    let codes = schema["anyOf"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|variant| variant.get("const"))
        .chain(
            schema["$defs"]["G1Class"]["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .map(|variant| &variant["const"]),
        );
    for code in codes {
        let reason: ReportVisualReason = serde_json::from_value(code.clone()).unwrap();
        assert_eq!(json!(reason.as_str()), *code);
        assert_eq!(serde_json::to_value(reason).unwrap(), *code);
    }
}

#[test]
fn report_requires_a_lowercase_sha256_rules_print() {
    let mut card = complete();
    card["report"].as_object_mut().unwrap().remove("rulesPrint");
    let missing = serde_json::from_value::<RunScorecard>(card.clone()).unwrap_err();
    assert!(
        missing.to_string().contains("missing field `rulesPrint`"),
        "{missing}"
    );
    for invalid in [
        RULES_PRINT[..63].to_owned(),
        format!("{RULES_PRINT}\n"),
        RULES_PRINT.to_ascii_uppercase(),
        "g".repeat(64),
    ] {
        card["report"]["rulesPrint"] = json!(invalid);
        let error = serde_json::from_value::<RunScorecard>(card.clone()).unwrap_err();
        assert!(
            error.to_string().contains("64 lowercase hexadecimal"),
            "{error}"
        );
    }
}

#[test]
fn report_has_an_invalid_reference_reason() {
    let code = json!("invalidReference");
    let reason: ReportVisualReason =
        serde_json::from_value(code.clone()).expect("invalid reference is its own reason");
    assert_eq!(serde_json::to_value(reason).unwrap(), code);
}

#[test]
fn schema_excludes_the_presence_of_both_source_keys() {
    let schema = rfm_ir::json_schema::<RunScorecard>();
    assert_eq!(
        schema["not"],
        json!({"required": ["workbook", "report"]}),
        "the schema must refuse both keys regardless of their payloads"
    );
}

#[test]
fn legacy_tableau_round_trip_does_not_add_report_fields() {
    let mut json = common();
    json["workbook"] = json!({"file": "toy.twbx", "sha256": "abc", "viewUrl": "view"});
    let round_trip = |value| {
        let card: RunScorecard = serde_json::from_value(value).unwrap();
        serde_json::to_value(card).unwrap()
    };
    let mut v8 = round_trip(json.clone());
    assert_eq!(v8["workbook"], json["workbook"]);
    assert!(v8.get("report").is_none());
    assert!(v8.get("evidenceStatus").is_none());
    json["version"] = 9.into();
    v8["version"] = 9.into();
    assert_eq!(v8, round_trip(json.clone()));
    json["version"] = 99.into();
    assert_eq!(round_trip(json.clone())["version"], 99);
    json["version"] = 9.into();
    let card: RunScorecard = serde_json::from_value(json).unwrap();
    assert_eq!(
        serde_json::to_string(&card).unwrap(),
        concat!(
            r#"{"version":9,"tool":{"version":"0","commit":"test"},"#,
            r#""workbook":{"file":"toy.twbx","sha256":"abc","viewUrl":"view"},"#,
            r#""passed":false,"result":"failed","tokens":0,"gates":[],"dashboards":[],"#,
            r#""worksheets":[],"items":{},"steps":[],"placeholders":{},"diagnostics":{},"artifacts":{}}"#
        )
    );
}

#[test]
fn both_source_fields_are_named_even_if_one_is_malformed() {
    let workbook = json!({"file": "toy.twbx", "sha256": "abc", "viewUrl": "view"});
    let report = json!({"file": "toy.report", "rulesPrint": RULES_PRINT, "visuals": []});
    for (workbook, report) in [
        (workbook.clone(), report.clone()),
        (json!({"file": "toy.twbx"}), report.clone()),
        (Value::Null, report),
        (workbook.clone(), json!({"file": "toy.report"})),
        (workbook, Value::Null),
    ] {
        let mut card = common();
        card["report"] = report;
        card["workbook"] = workbook;
        let error = serde_json::from_value::<RunScorecard>(card)
            .expect_err("both workbook and report fields must be refused");
        assert!(
            error.to_string().contains("both `workbook` and `report`"),
            "{error}"
        );
    }
}

#[test]
fn neither_source_field_is_named() {
    let error = serde_json::from_value::<RunScorecard>(common()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("neither `workbook` nor `report`"),
        "{error}"
    );
}

#[test]
fn malformed_source_keeps_its_specific_error() {
    let mut workbook = common();
    workbook["workbook"] = json!({"file": "toy.twbx", "sha256": "abc"});
    let error = serde_json::from_value::<RunScorecard>(workbook).unwrap_err();
    assert!(
        error.to_string().contains("missing field `viewUrl`"),
        "{error}"
    );

    let mut report = complete();
    report["report"]["visuals"][0]["outcome"] = "unknownOutcome".into();
    let error = serde_json::from_value::<RunScorecard>(report).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown variant `unknownOutcome`"),
        "{error}"
    );
}
