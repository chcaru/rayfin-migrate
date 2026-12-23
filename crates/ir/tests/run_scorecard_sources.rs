//! Wire compatibility between legacy Tableau and tagged report scorecards.

use rfm_ir::gates::RunScorecard;
use serde_json::{Value, json};

fn common() -> Value {
    json!({
        "version": 8, "tool": {"version": "0", "commit": "test"},
        "passed": false, "result": "failed", "tokens": 0, "gates": [],
        "dashboards": [], "worksheets": [], "steps": [], "placeholders": {},
        "diagnostics": {}, "artifacts": {}
    })
}

#[test]
fn report_has_a_tagged_identity_and_no_workbook() {
    let mut json = common();
    json["version"] = 9.into();
    json["result"] = "notFullyCompared".into();
    json["report"] = json!({
        "file": "toy.report", "evidenceStatus": "missing", "visuals": []
    });
    let card: RunScorecard = serde_json::from_value(json.clone())
        .expect("a report needs neither a workbook nor a Tableau view URL");
    let output = serde_json::to_value(card).unwrap();
    assert_eq!(output["report"], json["report"]);
    assert_eq!(output["result"], "notFullyCompared");
    assert_eq!(output["passed"], false);
    assert!(output.get("workbook").is_none());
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
    assert_eq!(v8, round_trip(json));
}

#[test]
fn both_source_fields_are_named_even_if_one_is_malformed() {
    for workbook in [
        json!({"file": "toy.twbx", "sha256": "abc", "viewUrl": "view"}),
        json!({"file": "toy.twbx"}),
        Value::Null,
    ] {
        let mut card = common();
        card["report"] = json!({"file": "toy.report", "visuals": []});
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

    let mut report = common();
    report["report"] = json!({
        "file": "toy.report", "visuals": [{"id": "test", "outcome": "unknownOutcome"}]
    });
    let error = serde_json::from_value::<RunScorecard>(report).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown variant `unknownOutcome`"),
        "{error}"
    );
}
