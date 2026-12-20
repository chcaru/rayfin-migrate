//! The data application's assembly input is a contract with the assembler: any change to its
//! JSON Schema must be deliberate and reviewed as a snapshot diff.

use rfm_ir::data_app::DataAppInput;
use rfm_ir::json_schema;

#[test]
fn data_app_input_schema_is_stable() {
    insta::assert_json_snapshot!("data_app_input", json_schema::<DataAppInput>());
}
