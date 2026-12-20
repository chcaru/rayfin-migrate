//! End-to-end tests of `rayfin-migrate layout`: the JSON on stdout and the exit codes.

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
<column name='[Region]' datatype='string' role='dimension' type='nominal'/>\
</datasource></datasources>\
<worksheets><worksheet name='Sheet 1'><table><view>\
<datasources><datasource name='ds'/></datasources>\
<datasource-dependencies datasource='ds'>\
<column name='[Region]' datatype='string' role='dimension' type='nominal'/>\
<column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal'/>\
</datasource-dependencies></view>\
<panes><pane><mark class='Bar'/></pane></panes>\
<rows>[ds].[none:Region:nk]</rows><cols/></table></worksheet></worksheets>\
<dashboards><dashboard name='Dashboard 1'>\
<size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000'/><zones>\
<zone id='1' type-v2='layout-basic' x='0' y='0' w='100000' h='100000'>\
<zone id='2' name='Sheet 1' x='0' y='0' w='50000' h='100000'/>\
<zone id='3' type-v2='text' x='50000' y='0' w='50000' h='100000'/></zone>\
<zone id='4' type-v2='mystery' x='0' y='0' w='10000' h='10000'/>\
</zones></dashboard></dashboards>\
</workbook>";

fn capture() -> Value {
    let object = |id: i64, object_type: &str, x: i64, width: i64, floating: bool| {
        json!({
            "id": id,
            "objectType": object_type,
            "name": "",
            "position": { "x": x, "y": 0 },
            "size": { "width": width, "height": if id == 4 { 80 } else { 800 } },
            "floating": floating,
            "visible": true,
        })
    };
    json!({
        "schemaVersion": 1,
        "source": {
            "viewUrl": "https://example.com/views/synthetic",
            "workbook": "synthetic",
            "initialSheet": "Dashboard 1",
            "publishedSheets": [],
            "viewport": { "width": 1200, "height": 900 },
        },
        "provenance": {
            "capturedAt": "2000-01-01T00:00:00Z",
            "browser": { "name": "test", "version": "0", "userAgent": "test" },
            "harnessVersion": "0",
            "embeddingApi": "test",
        },
        "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
        "parameters": [],
        "scenarios": [{
            "id": "initial",
            "state": { "activeSheet": "Dashboard 1", "parameters": [] },
            "sheets": [{
                "name": "Dashboard 1",
                "sheetType": "dashboard",
                "objects": [
                    object(1, "blank", 0, 1000, false),
                    object(2, "worksheet", 0, 500, false),
                    // One pixel off on its left edge.
                    object(3, "text", 501, 499, false),
                    object(4, "blank", 0, 100, true),
                    object(9, "legend", 0, 10, true),
                ],
                "worksheets": [],
                "timings": {},
            }],
            "timings": { "totalMs": 0 },
        }],
    })
}

fn layout(path: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .arg("layout")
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

fn capture_fixture() -> Fixture {
    Fixture::new("capture.json", &serde_json::to_vec(&capture()).unwrap())
}

#[test]
fn layout_prints_the_plan_and_its_diagnostics() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&layout(fixture.path(), &[]));
    let dashboard = &output["plan"]["dashboards"][0];
    assert_eq!(dashboard["size"], json!({ "width": 1000, "height": 800 }));
    let zones = dashboard["zones"].as_array().unwrap();
    assert_eq!(zones.len(), 4);
    assert_eq!(zones[1]["kind"], "worksheet");
    assert_eq!(
        zones[2]["outer"],
        json!({ "x": 500, "y": 0, "width": 500, "height": 800 })
    );
    let codes: Vec<&str> = output["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|diagnostic| diagnostic["code"].as_str())
        .collect();
    assert!(codes.contains(&"LAY0201"), "{codes:?}");
    assert!(output.get("comparison").is_none());
}

#[test]
fn summary_flag_prints_counts_only() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&layout(fixture.path(), &["--summary"]));
    assert!(output.get("plan").is_none());
    assert_eq!(output["dashboards"], 1);
    assert_eq!(output["zones"], 4);
    assert_eq!(output["kinds"]["worksheet"], 1);
    assert_eq!(output["geometry"]["stored"], 4);
    assert_eq!(output["diagnostics"]["LAY0201"], 1);
}

#[test]
fn capture_flag_adds_the_comparison_with_tableau() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let capture = capture_fixture();
    let path = capture.path().to_str().unwrap();
    let output = stdout_json(&layout(fixture.path(), &["--capture", path]));
    assert!(output["plan"].is_object());
    let totals = &output["comparison"]["totals"];
    assert_eq!(totals["planned"], 4);
    assert_eq!(totals["objects"], 5);
    assert_eq!(totals["matched"], 4);
    assert_eq!(totals["within0px"], 3);
    assert_eq!(totals["within1px"], 1);
    assert_eq!(totals["worse"], 0);
    assert_eq!(totals["captureOnly"], json!({ "legend": 1 }));
    let dashboard = &output["comparison"]["dashboards"][0];
    assert_eq!(dashboard["edgeDifferences"], json!({ "0": 3, "1": 1 }));

    let summary = stdout_json(&layout(fixture.path(), &["--capture", path, "--summary"]));
    assert!(summary.get("plan").is_none());
    assert_eq!(summary["comparison"]["totals"]["matched"], 4);
    assert_eq!(
        summary["comparison"]["edgeDifferences"],
        json!({ "0": 3, "1": 1 })
    );
}

#[test]
fn layout_is_deterministic() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let first = layout(fixture.path(), &[]);
    let second = layout(fixture.path(), &[]);
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn layout_fails_with_an_error_on_stderr_only() {
    let broken = Fixture::new("broken.twb", b"<workbook>");
    let output = layout(broken.path(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("error: "));

    let workbook = Fixture::new("book.twb", WORKBOOK);
    let capture = Fixture::new("capture.json", b"{}");
    let output = layout(
        workbook.path(),
        &["--capture", capture.path().to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not an oracle capture"));
}
