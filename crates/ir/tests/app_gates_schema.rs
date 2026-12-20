//! The reports of the gates on a generated app (G4a, G4b, G4c, G6) are read by the scorecard and by
//! other tools: any change to their JSON Schema must be deliberate and reviewed as a snapshot diff.

use rfm_ir::gates::{
    G3Report, G4aReport, G4bReport, G4cReport, G5Report, G6Report, LiveDataReport,
    ModuleConformanceReport, RunScorecard,
};
use rfm_ir::json_schema;

#[test]
fn g4a_report_schema_is_stable() {
    insta::assert_json_snapshot!("g4a_report", json_schema::<G4aReport>());
}

#[test]
fn g4b_report_schema_is_stable() {
    insta::assert_json_snapshot!("g4b_report", json_schema::<G4bReport>());
}

#[test]
fn g4c_report_schema_is_stable() {
    insta::assert_json_snapshot!("g4c_report", json_schema::<G4cReport>());
}

#[test]
fn g6_report_schema_is_stable() {
    insta::assert_json_snapshot!("g6_report", json_schema::<G6Report>());
}

#[test]
fn g5_report_schema_is_stable() {
    insta::assert_json_snapshot!("g5_report", json_schema::<G5Report>());
}

#[test]
fn live_data_report_schema_is_stable() {
    insta::assert_json_snapshot!("live_data_report", json_schema::<LiveDataReport>());
}

#[test]
fn run_scorecard_schema_is_stable() {
    insta::assert_json_snapshot!("run_scorecard", json_schema::<RunScorecard>());
}

#[test]
fn module_conformance_report_schema_is_stable() {
    insta::assert_json_snapshot!(
        "module_conformance_report",
        json_schema::<ModuleConformanceReport>()
    );
}

#[test]
fn g3_report_schema_is_stable() {
    insta::assert_json_snapshot!("g3_report", json_schema::<G3Report>());
}
