//! The JSON Schema of the source IR is a contract with later stages and TypeScript consumers:
//! any change to it must be deliberate and reviewed as a snapshot diff.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_ir::json_schema;
use rfm_ir::workbook::{Coverage, Workbook};

#[test]
fn workbook_schema_is_stable() {
    insta::assert_json_snapshot!("workbook", json_schema::<Workbook>());
}

#[test]
fn coverage_schema_is_stable() {
    insta::assert_json_snapshot!("coverage", json_schema::<Coverage>());
}
