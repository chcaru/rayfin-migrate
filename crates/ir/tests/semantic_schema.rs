//! The JSON Schema of the semantic IR is a contract with the query planner and TypeScript
//! consumers: any change to it must be deliberate and reviewed as a snapshot diff.

use rfm_ir::json_schema;
use rfm_ir::semantic::SemanticModel;

#[test]
fn semantic_schema_is_stable() {
    insta::assert_json_snapshot!("semantic", json_schema::<SemanticModel>());
}
