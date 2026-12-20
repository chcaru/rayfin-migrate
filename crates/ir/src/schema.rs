//! JSON Schema export.

use schemars::JsonSchema;

/// Returns the JSON Schema (draft 2020-12) of `T` as a JSON value.
///
/// Types referenced by `T` appear under `$defs`. Object keys are sorted, so the output is stable
/// for a given version of the types.
///
/// ```
/// let schema = rfm_ir::json_schema::<rfm_ir::Diagnostic>();
/// assert_eq!(schema["title"], "Diagnostic");
/// ```
#[must_use]
pub fn json_schema<T: JsonSchema>() -> serde_json::Value {
    schemars::schema_for!(T).to_value()
}
