//! The assembly input is a contract with the TypeScript assembler: any change to its JSON Schema
//! must be deliberate and reviewed as a snapshot diff.

use rfm_ir::app::AppInput;
use rfm_ir::json_schema;

#[test]
fn app_input_schema_is_stable() {
    insta::assert_json_snapshot!("app_input", json_schema::<AppInput>());
}
