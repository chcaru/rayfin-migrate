//! End-to-end tests of `rayfin-migrate resolve`: the JSON on stdout and the exit codes.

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
<column name='[Region]' datatype='string' role='dimension' type='nominal'/>\
<column caption='Total' name='[Calculation_1]' datatype='real' role='measure' type='quantitative'>\
<calculation class='tableau' formula='SUM([Amount])'/></column>\
<column caption='Broken' name='[Calculation_2]' datatype='real' role='measure' type='quantitative'>\
<calculation class='tableau' formula='[Missing] + 1'/></column>\
</datasource></datasources>\
<worksheets><worksheet name='Sheet 1'><table><view>\
<datasources><datasource name='ds'/></datasources>\
<datasource-dependencies datasource='ds'>\
<column name='[Region]' datatype='string' role='dimension' type='nominal'/>\
<column caption='Total' name='[Calculation_1]' datatype='real' role='measure' type='quantitative'>\
<calculation class='tableau' formula='SUM([Amount])'/></column>\
<column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal'/>\
<column-instance column='[Calculation_1]' derivation='User' name='[usr:Calculation_1:qk]' pivot='key' type='quantitative'/>\
</datasource-dependencies></view>\
<panes><pane><mark class='Bar'/></pane></panes>\
<rows>[ds].[none:Region:nk]</rows><cols>[ds].[usr:Calculation_1:qk]</cols></table></worksheet></worksheets>\
<dashboards><dashboard name='Dashboard 1'><zones><zone id='1' type-v2='layout-basic'>\
<zone id='2' name='Sheet 1'/></zone></zones></dashboard></dashboards>\
</workbook>";

fn resolve(path: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .arg("resolve")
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
fn resolve_prints_the_semantic_model_and_its_diagnostics() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&resolve(fixture.path(), &[]));
    assert!(output["model"]["fields"].is_array());
    assert!(output["model"]["worksheets"].is_array());
    let codes: Vec<&str> = output["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|diagnostic| diagnostic["code"].as_str())
        .collect();
    assert!(codes.contains(&"RES0003"), "{codes:?}");
}

#[test]
fn summary_flag_prints_counts_only() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let output = stdout_json(&resolve(fixture.path(), &["--summary"]));
    assert!(output.get("model").is_none());
    assert_eq!(output["calcs"]["total"], 2);
    assert_eq!(output["calcs"]["reachable"], 1);
    assert_eq!(output["calcs"]["reachableLevel"]["aggregate"], 1);
    assert_eq!(output["calcs"]["status"]["unresolved"], 1);
    assert_eq!(output["worksheets"]["visible"], 1);
    assert_eq!(output["worksheets"]["visibleWithCompleteGrain"], 1);
    assert_eq!(output["diagnostics"]["RES0003"], 1);
}

#[test]
fn resolve_is_deterministic() {
    let fixture = Fixture::new("book.twb", WORKBOOK);
    let first = resolve(fixture.path(), &[]);
    let second = resolve(fixture.path(), &[]);
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn resolve_fails_with_an_error_on_stderr_only() {
    let fixture = Fixture::new("broken.twb", b"<workbook>");
    let output = resolve(fixture.path(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("error: "));
}
