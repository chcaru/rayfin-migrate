//! End-to-end tests of `rayfin-migrate extract`: the JSON on stdout and the exit codes.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::path::Path;
use std::process::{Command, Output};

use rfm_testkit::Fixture;
use serde_json::Value;

const WORKBOOK: &[u8] = b"<workbook version='18.1'>\
<datasources><datasource name='ds' caption='Synthetic'>\
<column name='[Amount]' datatype='real' role='measure' type='quantitative'/>\
</datasource></datasources>\
<worksheets><worksheet name='Sheet 1'><table><view/><panes><pane><mark class='Bar'/></pane></panes>\
<rows/><cols/></table></worksheet></worksheets>\
</workbook>";

fn extract(path: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .arg("extract")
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

#[test]
fn extract_prints_the_workbook_and_its_diagnostics() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&extract(fixture.path(), &[]));
    let workbook = &output["workbook"];
    assert_eq!(workbook["id"], "wb:workbook");
    assert_eq!(workbook["source"]["fileName"], "book.twb");
    assert!(workbook["source"]["contentSha256"].is_string());
    assert_eq!(workbook["worksheets"][0]["name"], "Sheet 1");
    assert_eq!(workbook["worksheets"][0]["panes"][0]["mark"], "bar");
    assert_eq!(workbook["datasources"][0]["columns"][0]["name"], "[Amount]");
    assert!(output["diagnostics"].is_array());
}

#[test]
fn extract_is_deterministic() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let first = extract(fixture.path(), &[]);
    let second = extract(fixture.path(), &[]);
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn coverage_flag_prints_the_report_without_the_workbook() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&extract(fixture.path(), &["--coverage"]));
    assert_eq!(output["fileName"], "book.twb");
    assert!(output.get("workbook").is_none());
    let elements = &output["coverage"]["elements"];
    assert_eq!(
        elements["total"].as_u64().unwrap(),
        elements["consumed"].as_u64().unwrap()
            + elements["ignored"].as_u64().unwrap()
            + elements["unhandled"].as_u64().unwrap()
    );
    assert!(output["diagnostics"]["total"].is_u64());
}

#[test]
fn extract_fails_with_an_error_on_stderr_only() {
    let fixture = Fixture::new("broken.twb", b"<workbook>");
    let output = extract(fixture.path(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("error: "));
}
