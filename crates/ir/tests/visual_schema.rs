//! The JSON Schema of the visual plan is a contract with the TypeScript assembler: any change
//! to it must be deliberate and reviewed as a snapshot diff.

use rfm_ir::json_schema;
use rfm_ir::visual::{Comparison, VisualPlans};

#[test]
fn visual_plan_schema_is_stable() {
    insta::assert_json_snapshot!("visual_plans", json_schema::<VisualPlans>());
}

#[test]
fn visual_comparison_schema_is_stable() {
    insta::assert_json_snapshot!("visual_comparison", json_schema::<Comparison>());
}
