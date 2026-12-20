//! End-to-end tests of `rayfin-migrate visual`: the JSON on stdout and the exit codes.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::path::Path;
use std::process::{Command, Output};

use rfm_testkit::Fixture;
use serde_json::{Value, json};

const WORKBOOK: &[u8] = b"<workbook version='18.1'>\
<datasources><datasource name='ds' caption='Synthetic'>\
<column name='[Amount]' datatype='real' role='measure' type='quantitative'/>\
<column name='[Region]' datatype='string' role='dimension' type='nominal'/>\
</datasource></datasources>\
<worksheets><worksheet name='Sheet 1'><table><view>\
<datasources><datasource name='ds'/></datasources>\
<datasource-dependencies datasource='ds'>\
<column name='[Amount]' datatype='real' role='measure' type='quantitative'/>\
<column name='[Region]' datatype='string' role='dimension' type='nominal'/>\
<column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal'/>\
<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative'/>\
</datasource-dependencies></view>\
<panes><pane><mark class='Automatic'/><encodings><color column='[ds].[none:Region:nk]'/></encodings></pane></panes>\
<rows>[ds].[none:Region:nk]</rows><cols>[ds].[sum:Amount:qk]</cols></table></worksheet></worksheets>\
<dashboards><dashboard name='Dashboard 1'><zones><zone id='1' type-v2='layout-basic'>\
<zone id='2' name='Sheet 1'/></zone></zones></dashboard></dashboards>\
</workbook>";

/// A capture in which Tableau reports circles for the worksheet, with the same fields.
fn capture() -> Vec<u8> {
    let field = |reference: &str, column_type: &str| json!({ "name": reference, "fieldId": reference, "columnType": column_type });
    let value = json!({
        "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
        "source": {
            "viewUrl": "https://example.invalid/views/Book/Sheet1",
            "workbook": "Book",
            "initialSheet": "Sheet 1",
            "publishedSheets": [],
            "viewport": { "width": 800, "height": 600 }
        },
        "provenance": {
            "capturedAt": "2000-01-01T00:00:00Z",
            "browser": { "name": "synthetic", "version": "0", "userAgent": "synthetic" },
            "harnessVersion": "0",
            "embeddingApi": "0"
        },
        "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
        "parameters": [],
        "scenarios": [{
            "id": "default",
            "steps": [],
            "state": { "activeSheet": "Sheet 1", "parameters": [], "selections": [], "filters": [] },
            "sheets": [{
                "name": "Sheet 1",
                "sheetType": "worksheet",
                "worksheets": [{
                    "name": "Sheet 1",
                    "data": { "status": "failed", "reason": "apiError", "message": "not read" },
                    "visualSpecification": {
                        "status": "captured",
                        "rowFields": [field("[ds].[none:Region:nk]", "discrete")],
                        "columnFields": [field("[ds].[sum:Amount:qk]", "continuous")],
                        "activeMarksIndex": 0,
                        "marks": [{
                            "primitiveType": "circle",
                            "encodings": [
                                { "channel": "color", "field": field("[ds].[none:Region:nk]", "discrete") }
                            ]
                        }]
                    },
                    "timings": { "readMs": 0 }
                }],
                "timings": {}
            }],
            "timings": { "stepsMs": [], "totalMs": 0 }
        }]
    });
    serde_json::to_vec(&value).unwrap()
}

fn visual(path: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .arg("visual")
        .args(flags)
        .arg(path)
        .output()
        .expect("cannot run rayfin-migrate")
}

fn stdout_json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "exit {:?}, stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("stdout must be JSON")
}

/// Diagnostic codes of the plans; an empty list is left out of the JSON.
fn codes(output: &Value) -> Vec<&str> {
    output["plans"]["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|diagnostic| diagnostic["code"].as_str())
        .collect()
}

#[test]
fn visual_prints_the_plans_and_their_diagnostics() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&visual(fixture.path(), &[]));
    assert!(output.get("comparison").is_none());
    let sheets = output["plans"]["worksheets"].as_array().unwrap();
    assert_eq!(sheets.len(), 1);
    let layer = &sheets[0]["layers"][0];
    assert_eq!(layer["mark"], "bar");
    assert_eq!(layer["markSource"], "inferred");
    assert_eq!(layer["channels"][0]["channel"], "color");
    assert_eq!(layer["stacking"]["stacked"], true);
    assert_eq!(sheets[0]["support"], "approximate");
    assert!(codes(&output).contains(&"VIS0201"));
}

#[test]
fn capture_resolves_automatic_marks_and_adds_the_comparison() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let report = Fixture::new("capture.json", &capture());
    let flag = report.path().to_str().unwrap();
    let output = stdout_json(&visual(fixture.path(), &["--capture", flag]));
    let layer = &output["plans"]["worksheets"][0]["layers"][0];
    assert_eq!(layer["mark"], "circle");
    assert_eq!(layer["markSource"], "report");
    assert_eq!(layer["inferredMark"], "bar");
    assert!(!codes(&output).contains(&"VIS0201"));
    let summary = &output["comparison"]["summary"];
    assert_eq!(summary["withReport"], 1);
    assert_eq!(summary["agreeing"], 1);
    assert_eq!(summary["inference"]["cards"], 1);
    assert_eq!(summary["inference"]["agreeing"], 0);
    assert_eq!(output["comparison"]["worksheets"][0]["report"], "available");

    let counts = stdout_json(&visual(fixture.path(), &["--summary", "--capture", flag]));
    assert_eq!(counts["comparison"]["agreeing"], 1);
    assert_eq!(counts["summary"]["markSources"]["report"], 1);
}

#[test]
fn summary_flag_prints_counts_only() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&visual(fixture.path(), &["--summary"]));
    assert!(output.get("plans").is_none());
    assert!(output.get("comparison").is_none());
    let summary = &output["summary"];
    assert_eq!(summary["worksheets"], 1);
    assert_eq!(summary["notPlanned"], 0);
    assert_eq!(summary["support"]["approximate"], 1);
    assert_eq!(summary["layers"], 1);
    assert_eq!(summary["marks"]["bar"], 1);
    assert_eq!(summary["markSources"]["inferred"], 1);
    assert_eq!(summary["diagnostics"]["VIS0201"], 1);
}

#[test]
fn visual_is_deterministic() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let first = visual(fixture.path(), &[]);
    let second = visual(fixture.path(), &[]);
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn visual_fails_with_an_error_on_stderr_only() {
    let broken = Fixture::new("broken.twb", b"<workbook>");
    let output = visual(broken.path(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("error: "));

    let fixture = Fixture::new("book.twb", WORKBOOK);
    let bad = Fixture::new("capture.json", b"{}");
    let output = visual(fixture.path(), &["--capture", bad.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot parse capture"));
}
