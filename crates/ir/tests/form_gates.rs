//! Keep form gate reports separate from the dashboard report contract.

use rfm_ir::form_gates::{FormCheck, FormCheckAt, FormCounts, FormGateReports};
use rfm_ir::gates::GateOutcome;
use rfm_ir::json_schema;
use serde_json::json;

#[test]
fn form_gate_reports_schema_is_stable() {
    insta::assert_json_snapshot!("form-gates", json_schema::<FormGateReports>());
}

#[test]
fn a_form_report_omits_absent_measurements() {
    let empty_counts = json!({"pass": 0, "fail": 0, "notJudged": 0, "reasons": {}});
    let expected = json!({
        "g2": {
            "counts": {"pass": 0, "fail": 1, "notJudged": 0, "reasons": {}},
            "checks": [{"at": {"page": "Example", "scenario": "open"},
                "property": "text", "outcome": "fail"}]
        },
        "g4a": {"counts": empty_counts, "checks": [], "findings": [], "reads": []},
        "g4b": {"counts": empty_counts, "checks": [], "tolerancePx": 1.0}
    });
    let report: FormGateReports = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(report).unwrap(),
        expected,
        "an absent location, comparison value, reason or edge error must not be written as null"
    );
}

#[test]
fn a_not_evaluable_check_without_a_named_reason_counts_as_a_failure() {
    let counts = FormCounts::of(&[FormCheck {
        at: FormCheckAt {
            page: "Example".into(),
            scenario: "open".into(),
            item: None,
            record: None,
        },
        property: "text".into(),
        expected: None,
        observed: None,
        outcome: GateOutcome::NotEvaluable,
        not_judged: None,
    }]);
    assert_eq!((counts.pass, counts.fail, counts.not_judged), (0, 1, 0));
}
