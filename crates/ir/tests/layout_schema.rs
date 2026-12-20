//! The layout plan is a contract with the assembler and with TypeScript consumers: any change to
//! its JSON Schema must be deliberate and reviewed as a snapshot diff.

use rfm_ir::json_schema;
use rfm_ir::layout::LayoutPlan;

#[test]
fn layout_plan_schema_is_stable() {
    insta::assert_json_snapshot!("layout_plan", json_schema::<LayoutPlan>());
}
