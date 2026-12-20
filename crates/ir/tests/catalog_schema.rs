//! The fleet catalog is read by tools and people outside this repository: any change to the JSON
//! Schema of its entry or of a pattern decision must be deliberate and reviewed as a snapshot diff.

use rfm_ir::catalog::{CatalogEntry, PatternDecision};
use rfm_ir::json_schema;
use rfm_ir::organize::Inventory;

#[test]
fn catalog_entry_schema_is_stable() {
    insta::assert_json_snapshot!("catalog_entry", json_schema::<CatalogEntry>());
}

/// The inventory is written by a site's crawl and by people, and read by `fleet organize`.
#[test]
fn inventory_schema_is_stable() {
    insta::assert_json_snapshot!("inventory", json_schema::<Inventory>());
}

#[test]
fn pattern_decision_schema_is_stable() {
    insta::assert_json_snapshot!("pattern_decision", json_schema::<PatternDecision>());
}
