//! Wire compatibility between legacy Tableau and tagged report scorecards.

use rfm_ir::gates::{ReportVisualReason, RunScorecard};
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

#[test]
fn report_has_a_tagged_identity_and_no_workbook() {
    let mut json = common();
    json["version"] = 9.into();
    json["result"] = "notFullyCompared".into();
    json["report"] = json!({
        "file": "toy.report", "evidenceStatus": "missing", "rulesPrint": RULES_PRINT,
        "visuals": [
            {"id": "test", "outcome": "producedNotCompared", "reasons": ["noRecord"]},
            {"id": "test-2", "outcome": "producedValuesFailed", "reasons": ["measureValues"]},
            {"id": "test-3", "outcome": "notProduced", "reasons": []}
        ]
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
fn report_rejects_an_unknown_reason() {
    let error = serde_json::from_value::<ReportVisualReason>(json!("unknownReason"))
        .expect_err("an unknown visual reason must not be readable");
    assert!(
        error.to_string().contains("unknownReason"),
        "the unknown reason must be named: {error}"
    );
    let mut card = common();
    card["version"] = 9.into();
    card["report"] = json!({
        "file": "toy.report", "rulesPrint": RULES_PRINT,
        "visuals": [{"id": "test", "outcome": "producedNotCompared", "reasons": ["unknownReason"]}]
    });
    let error = serde_json::from_value::<RunScorecard>(card).unwrap_err();
    assert!(error.to_string().contains("unknownReason"), "{error}");
}

#[test]
fn report_keeps_every_visual_reason_in_the_wire_list() {
    let mut card = common();
    card["version"] = 9.into();
    card["report"] = json!({
        "file": "toy.report",
        "rulesPrint": RULES_PRINT,
        "visuals": [{
            "id": "test", "outcome": "producedValuesFailed",
            "reasons": ["appQueryRefused", "rowCount", "measureValues", "nullHandling"]
        }]
    });
    let read: RunScorecard = serde_json::from_value(card.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(read).unwrap()["report"]["visuals"],
        card["report"]["visuals"],
        "every matcher class must survive the wire round trip"
    );
}

#[test]
fn report_refuses_missing_or_null_visual_reasons() {
    let mut card = common();
    card["version"] = 9.into();
    card["report"] = json!({
        "file": "toy.report", "rulesPrint": RULES_PRINT,
        "visuals": [{"id": "test", "outcome": "notProduced"}]
    });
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
        let mut card = common();
        card["version"] = 9.into();
        card["report"] = json!({
            "file": "toy.report", "rulesPrint": RULES_PRINT,
            "visuals": [{"id": "test", "outcome": "producedValuesFailed", "reasons": reasons}]
        });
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
    let mut card = common();
    card["version"] = 9.into();
    card["report"] = json!({"file": "toy.report", "visuals": []});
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

    let mut report = common();
    report["report"] = json!({
        "file": "toy.report", "rulesPrint": RULES_PRINT,
        "visuals": [{"id": "test", "outcome": "unknownOutcome", "reasons": []}]
    });
    let error = serde_json::from_value::<RunScorecard>(report).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown variant `unknownOutcome`"),
        "{error}"
    );
}
