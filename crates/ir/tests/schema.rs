//! The published JSON Schemas are a contract with TypeScript consumers: any change to them must
//! be deliberate and reviewed as a snapshot diff.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_ir::{Diagnostic, json_schema};

#[test]
fn diagnostic_schema_is_stable() {
    insta::assert_json_snapshot!("diagnostic", json_schema::<Diagnostic>());
}
