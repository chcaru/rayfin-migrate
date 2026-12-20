//! The list of sources is printed by `rayfin-migrate sources` and read by other programs: any
//! change to its JSON Schema must be deliberate and reviewed as a snapshot diff.

use rfm_ir::json_schema;
use rfm_ir::source::SourceList;

#[test]
fn source_list_schema_is_stable() {
    insta::assert_json_snapshot!("source_list", json_schema::<SourceList>());
}
