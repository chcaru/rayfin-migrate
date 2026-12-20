//! The JSON Schema of the calculation syntax tree is a contract with later stages and
//! TypeScript consumers: any change to it must be deliberate and reviewed as a snapshot diff.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_ir::calc::Expr;
use rfm_ir::json_schema;

#[test]
fn calc_expr_schema_is_stable() {
    insta::assert_json_snapshot!("calc_expr", json_schema::<Expr>());
}
