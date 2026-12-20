//! Tests of `rayfin-migrate gate g1` on hand-written files.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::process::{Command, Output};

use rfm_testkit::Fixture;
use serde_json::{Value, json};

fn capture() -> Value {
    let value = |value: Value| json!({"value": value, "formatted": "shown"});
    json!({
        "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
        "source": {
            "viewUrl": "https://example.test/views/Book/Dash",
            "workbook": "Book",
            "initialSheet": "Dash",
            "publishedSheets": [],
            "viewport": {"width": 1, "height": 1}
        },
        "provenance": {
            "capturedAt": "2030-01-01T00:00:00Z",
            "browser": {"name": "b", "version": "1", "userAgent": "u"},
            "harnessVersion": "0",
            "embeddingApi": "https://example.test/api.js"
        },
        "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
        "parameters": [],
        "scenarios": [{
            "id": "default",
            "steps": [],
            "state": {"activeSheet": "Dash", "parameters": [], "selections": [], "filters": []},
            "sheets": [{
                "name": "Dash",
                "sheetType": "dashboard",
                "timings": {},
                "worksheets": [{
                    "name": "W",
                    "timings": {"readMs": 1},
                    "data": {
                        "status": "captured",
                        "columns": [
                            {"fieldName": "region", "fieldId": "[region]", "dataType": "string"},
                            {"fieldName": "day", "fieldId": "[day]", "dataType": "date"},
                            {"fieldName": "sales", "fieldId": "[sales]", "dataType": "float"}
                        ],
                        "rowCount": 2,
                        "rows": [
                            [value(json!("east")), value(json!({"date": "2024-03-01"})), value(json!(10.25))],
                            [value(Value::Null), value(json!({"date": "2024-03-02"})), value(json!(3))]
                        ]
                    }
                }]
            }],
            "timings": {"totalMs": 1, "stepsMs": []}
        }],
        "diagnostics": []
    })
}

fn mapping() -> Value {
    json!({
        "columns": [
            {"oracle": "[region]", "candidate": "Region"},
            {"oracle": "[day]", "candidate": "Day"},
            {"oracle": "[sales]", "candidate": "Sales"}
        ]
    })
}

fn candidate(sales: f64) -> Value {
    json!({
        "columns": [
            {"name": "Region", "type": "text"},
            {"name": "Day", "type": "dateTime"},
            {"name": "Sales"}
        ],
        "rows": [
            [null, "2024-03-02T00:00:00", 3.0],
            ["east", "2024-03-01T00:00:00", sales]
        ]
    })
}

struct Files {
    oracle: Fixture,
    candidate: Fixture,
    mapping: Fixture,
}

fn files(oracle: &Value, candidate: &Value, mapping: &Value) -> Files {
    let write = |name: &str, value: &Value| Fixture::new(name, &serde_json::to_vec(value).unwrap());
    Files {
        oracle: write("capture.json", oracle),
        candidate: write("candidate.json", candidate),
        mapping: write("mapping.json", mapping),
    }
}

fn gate_g1(files: &Files, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["gate", "g1", "--oracle"])
        .arg(files.oracle.path())
        .args(["--worksheet", "W", "--candidate"])
        .arg(files.candidate.path())
        .arg("--map")
        .arg(files.mapping.path())
        .args(extra)
        .output()
        .expect("cannot run rayfin-migrate")
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}); stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn a_matching_candidate_passes() {
    let files = files(&capture(), &candidate(10.25), &mapping());
    let output = gate_g1(&files, &[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let report = report(&output);
    assert_eq!(report["outcome"], "pass");
    assert_eq!(report["scenario"], "default");
    assert_eq!(report["rows"]["matched"], 2);
}

#[test]
fn a_differing_candidate_fails_with_its_classification() {
    let files = files(&capture(), &candidate(10.5), &mapping());
    let output = gate_g1(&files, &["--examples", "1"]);
    assert_eq!(output.status.code(), Some(1));
    let report = report(&output);
    assert_eq!(report["outcome"], "fail");
    assert_eq!(report["classes"], json!(["measureValues"]));
    assert_eq!(report["rows"]["oracleOnly"], 1);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("G1 failed: measureValues"), "{stderr}");
}

#[test]
fn an_unknown_worksheet_is_not_evaluable() {
    let files = files(&capture(), &candidate(10.25), &mapping());
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["gate", "g1", "--scenario", "other", "--oracle"])
        .arg(files.oracle.path())
        .args(["--worksheet", "W", "--candidate"])
        .arg(files.candidate.path())
        .arg("--map")
        .arg(files.mapping.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report = report(&output);
    assert_eq!(report["outcome"], "notEvaluable");
    assert_eq!(report["notEvaluable"]["reason"], "scenarioNotFound");
}

#[test]
fn an_unmapped_column_fails_as_column_mapping() {
    let mut mapping = mapping();
    mapping["columns"].as_array_mut().unwrap().pop();
    let files = files(&capture(), &candidate(10.25), &mapping);
    let output = gate_g1(&files, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(report(&output)["classes"], json!(["columnMapping"]));
}

#[test]
fn an_invalid_input_file_is_an_error_without_a_report() {
    let files = files(&capture(), &json!({"columns": "no"}), &mapping());
    let output = gate_g1(&files, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("candidate table"), "{stderr}");
}

#[test]
fn a_missing_argument_is_a_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["gate", "g1", "--worksheet", "W"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}
