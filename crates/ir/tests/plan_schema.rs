//! The JSON Schema of the data plan is a contract between the planner, the emitters and the
//! pipeline: any change to it must be deliberate and reviewed as a snapshot diff.

use rfm_ir::json_schema;
use rfm_ir::plan::DataPlan;

#[test]
fn plan_schema_is_stable() {
    insta::assert_json_snapshot!("plan", json_schema::<DataPlan>());
}
