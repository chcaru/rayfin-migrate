//! Exact technical identity and query projection for produced visual bindings.

use std::path::Path;

use rfm_powerbi::{
    Entry,
    produce::{self, BindingRefusal},
};
use rfm_testkit::powerbi::{base_card, base_card_model, card, literal, page, put_page, put_visual};
use serde_json::json;

const PAGE: &str = "e2000000000000000000";
const CARD: &str = "e2000000000000000001";
const COLUMN: &str = "e2000000000000000002";
const LINE: &str = "e2000000000000000003";

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/invented_comparison"
);

#[test]
fn invented_charts_bind_to_the_exact_emitted_query() {
    let production = produce::open(Path::new(FIXTURE), Entry::Project).unwrap();
    assert_eq!(production.bindings.iter().count(), 3);
    assert!(production.bindings.lookup(PAGE, CARD).is_ok());
    let column = production.bindings.lookup(PAGE, COLUMN).unwrap();
    let line = production.bindings.lookup(PAGE, LINE).unwrap();
    assert_ne!(column.sheet, line.sheet);
    for (name, binding) in [(COLUMN, column), (LINE, line)] {
        assert_eq!(binding.visual.as_str(), name);
        assert_eq!(binding.page.as_str(), PAGE);
        let sheet = production
            .app_input
            .sheets
            .iter()
            .find(|sheet| sheet.id == binding.sheet)
            .unwrap();
        assert_eq!(sheet.name, name);
        assert_eq!(sheet.query, binding.query);
        let query = production
            .app_input
            .queries
            .iter()
            .find(|query| query.name == binding.query)
            .unwrap();
        assert_eq!(query.fields.len(), binding.columns.len());
        for (field, column) in query.fields.iter().zip(&binding.columns) {
            assert_eq!(field.column, column.result_column);
            assert_eq!(column.table, "Invented");
        }
        assert_eq!(binding.columns[0].field, "Bucket");
        assert_eq!(binding.columns[1].field, "Amount Total");
        assert!(query.dax.as_deref().unwrap().contains("\"Keep\""));
    }
}

#[test]
fn does_not_guess_names_or_bind_placeholders() {
    let production = produce::open(Path::new(FIXTURE), Entry::Project).unwrap();
    for (page, visual) in [
        ("Invented page", COLUMN),
        ("0", COLUMN),
        (PAGE, "1"),
        (PAGE, "PbiSheet0V1"),
        (PAGE, "E2000000000000000002"),
        (PAGE, "e2000000000000000004"),
    ] {
        assert_eq!(
            production.bindings.lookup(page, visual).unwrap_err(),
            BindingRefusal::Unbound,
            "{page}/{visual}"
        );
    }
    let no_model = base_card();
    let output = produce::open(no_model.root(), Entry::Project).unwrap();
    assert_eq!(output.bindings.iter().count(), 0);
    assert!(output.app_input.sheets.is_empty());
}

#[test]
fn refuses_duplicate_technical_names() {
    let tree = base_card_model();
    put_page(&tree, "binding", &page("binding", "Display title"));
    let mut ready = card();
    ready["name"] = "same".into();
    put_visual(&tree, "binding", "one", &ready);
    put_visual(&tree, "binding", "two", &ready);
    put_visual(&tree, "binding", "unique", &card());
    let output = produce::open(tree.root(), Entry::Project).unwrap();
    assert!(output.bindings.lookup("binding", "card").is_ok());
    assert_eq!(
        output.bindings.lookup("binding", "same").unwrap_err(),
        BindingRefusal::Ambiguous
    );

    put_page(&tree, "other-folder", &page("binding", "Another title"));
    let output = produce::open(tree.root(), Entry::Project).unwrap();
    assert_eq!(
        output.bindings.lookup("binding", "card").unwrap_err(),
        BindingRefusal::Ambiguous
    );
}

#[test]
fn a_visual_title_and_folder_are_not_aliases() {
    let tree = base_card_model();
    put_page(&tree, "binding", &page("binding", "Display title"));
    let mut visual = card();
    let title = json!({"properties": {"text": literal("'Display card'")}});
    visual["visual"]["visualContainerObjects"]["title"] =
        serde_json::Value::Array(std::iter::once(title).collect());
    put_visual(&tree, "binding", "one", &visual);
    let output = produce::open(tree.root(), Entry::Project).unwrap();
    assert!(output.bindings.lookup("binding", "card").is_ok());
    assert_eq!(
        ["Display card", "one"].map(|alias| output.bindings.lookup("binding", alias).err()),
        [Some(BindingRefusal::Unbound); 2]
    );
}

#[test]
fn binding_columns_preserve_series_aggregate_and_technical_sort() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/p4a_page");
    let output = produce::open(&path, Entry::Project).unwrap();
    let cases: [(_, &[_]); 2] = [
        (
            "line-series-sort-column",
            &[
                ("[group0]", "Ring Stage", "group", None),
                ("[group1]", "Glaze Finish", "group", None),
                ("[value0]", "Glaze Yield", "measure", None),
                ("[sort0]", "Ring Step", "sort", None),
            ],
        ),
        (
            "average-bars",
            &[
                ("[group0]", "Firing Tray", "group", None),
                ("[value0]", "Density Gauge", "aggregate", Some("AVERAGE")),
            ],
        ),
    ];
    for (visual, expected) in cases {
        let binding = output.bindings.lookup("workshop", visual).unwrap();
        let query = output
            .app_input
            .queries
            .iter()
            .find(|query| query.name == binding.query)
            .unwrap();
        assert_eq!(binding.columns.len(), expected.len(), "{visual}");
        assert_eq!(query.fields.len(), expected.len(), "{visual}");
        for ((column, query_field), &(result, field, role, aggregate)) in
            binding.columns.iter().zip(&query.fields).zip(expected)
        {
            assert_eq!(query_field.column, result, "{visual}");
            assert_eq!(column.result_column, result, "{visual}");
            assert_eq!(column.table, "Stilton's Porcelain", "{visual}/{result}");
            assert_eq!(column.field, field, "{visual}/{result}");
            assert_eq!(column.role, role, "{visual}/{result}");
            assert_eq!(column.aggregate, aggregate, "{visual}/{result}");
        }
    }
}
