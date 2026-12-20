//! The oracle capture format is a contract with the gates and with TypeScript consumers: any
//! change to its JSON Schema must be deliberate and reviewed as a snapshot diff (and, when
//! incompatible, come with a new `ORACLE_SCHEMA_VERSION`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_ir::json_schema;
use rfm_ir::oracle::{EvidenceCapture, OracleCapture, Scenario};

#[test]
fn oracle_capture_schema_is_stable() {
    insta::assert_json_snapshot!("oracle_capture", json_schema::<OracleCapture>());
}

#[test]
fn evidence_capture_schema_is_stable() {
    insta::assert_json_snapshot!("oracle_evidence", json_schema::<EvidenceCapture>());
}

#[test]
fn scenario_schema_is_stable() {
    insta::assert_json_snapshot!("oracle_scenario", json_schema::<Scenario>());
}
