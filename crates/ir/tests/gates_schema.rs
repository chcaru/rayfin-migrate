//! The gate contracts are shared with the CLI, the scorecard and other tools: any change to their
//! JSON Schemas must be deliberate and reviewed as a snapshot diff.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_ir::gates::{CandidateTable, ColumnMapping, G1CaptureReport, G1Report};
use rfm_ir::json_schema;

#[test]
fn candidate_table_schema_is_stable() {
    insta::assert_json_snapshot!("gates_candidate_table", json_schema::<CandidateTable>());
}

#[test]
fn column_mapping_schema_is_stable() {
    insta::assert_json_snapshot!("gates_column_mapping", json_schema::<ColumnMapping>());
}

#[test]
fn g1_report_schema_is_stable() {
    insta::assert_json_snapshot!("gates_g1_report", json_schema::<G1Report>());
}

#[test]
fn g1_capture_report_schema_is_stable() {
    insta::assert_json_snapshot!("gates_g1_capture_report", json_schema::<G1CaptureReport>());
}
