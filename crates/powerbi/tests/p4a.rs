//! Whole-file checks against expected records written from the fixtures and the documented rules,
//! not from the producer's output.

use std::path::Path;

use rfm_powerbi::{Entry, codes, open_inventory, produce};
use rfm_testkit::powerbi::{base_card_model, card, put_visual, schema};
use serde_json::json;

fn assert_record(fixture: &str, expected: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    let result = produce::open(&path, Entry::Project);
    let result = result.unwrap_or_else(|error| panic!("{fixture}: {error}"));
    let json = serde_json::to_string_pretty(&result.record);
    let mut actual = json.unwrap_or_else(|error| panic!("{fixture}: {error}"));
    actual.push('\n');
    if actual != expected {
        let line = actual
            .split_inclusive('\n')
            .zip(expected.split_inclusive('\n'))
            .position(|(actual, expected)| actual != expected)
            .unwrap_or_else(|| actual.lines().count().min(expected.lines().count()));
        panic!(
            "{fixture}: record differs at line {}: expected {:?}, actual {:?}",
            line + 1,
            expected.split_inclusive('\n').nth(line),
            actual.split_inclusive('\n').nth(line)
        );
    }
}

#[test]
fn translated_shapes_match_the_expected_record() {
    assert_record("p4a_page", include_str!("expected/p4a/p4a_page.json"));
}

#[test]
fn refusals_match_the_expected_record() {
    assert_record(
        "p4a_refusals",
        include_str!("expected/p4a/p4a_refusals.json"),
    );
}

#[test]
fn page_selection_and_layout_match_the_expected_record() {
    assert_record("p4a_pages", include_str!("expected/p4a/p4a_pages.json"));
}

#[test]
fn invented_comparison_project_produces_both_charts() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/invented_comparison");
    let inventory = open_inventory(&path, Entry::Project).unwrap();
    assert!(inventory.model.unwrap().status.read);
    assert_eq!(
        inventory.pages[0].display_name.as_deref(),
        Some("Invented page")
    );
    assert_eq!(inventory.pages[0].visuals.len(), 4);
    let production = produce::open(&path, Entry::Project).unwrap();
    for chart in ["e2000000000000000002", "e2000000000000000003"] {
        assert!(
            production
                .app_input
                .sheets
                .iter()
                .any(|sheet| sheet.name == chart),
            "{chart} not produced: {:?}",
            production.record
        );
    }
}

#[test]
fn element_formats_and_log_scales_match_the_expected_record() {
    assert_record("p4a_formats", include_str!("expected/p4a/p4a_formats.json"));
}

#[test]
fn saved_axes_and_scaled_column_count_match_the_expected_record() {
    assert_record("p4a_axes", include_str!("expected/p4a/p4a_axes.json"));
}

#[test]
fn unknown_container_and_position_members_are_named_instead_of_drawn() {
    let tree = base_card_model();
    let cases = [
        ("extra-at-root", "", "futureVisibility"),
        (
            "extra-in-position",
            "/position",
            "position.futureVisibility",
        ),
    ];
    for (name, owner, _) in cases {
        let mut visual = card();
        visual["name"] = json!(name);
        visual["$schema"] = json!(schema("visualContainer", "2.14.0"));
        let node = if owner == "/position" {
            &mut visual["position"]
        } else {
            &mut visual
        };
        node["futureVisibility"] = json!(false);
        put_visual(&tree, "first", name, &visual);
    }

    let inventory = open_inventory(tree.root(), Entry::Project)
        .unwrap_or_else(|error| panic!("inventory: {error}"));
    let production =
        produce::open(tree.root(), Entry::Project).unwrap_or_else(|error| panic!("app: {error}"));
    let record =
        serde_json::to_value(production.record).unwrap_or_else(|error| panic!("record: {error}"));
    let zones = record["pages"][0]["zones"]
        .as_array()
        .unwrap_or_else(|| panic!("missing zones"));
    let actual = cases.map(|(name, owner, _)| {
        let file = format!("/{name}/visual.json");
        assert!(inventory.diagnostics.iter().any(|d| {
            d.code == codes::UNHANDLED_ELEMENT
                && d.location.as_ref().is_some_and(|at| {
                    at.path == owner
                        && at
                            .document
                            .as_ref()
                            .is_some_and(|doc| doc.as_str().ends_with(file.as_str()))
                })
        }));
        let zone = zones
            .iter()
            .find(|zone| zone["visual"] == name)
            .unwrap_or_else(|| panic!("missing zone: {name}"));
        let content = &zone["content"];
        [
            content["kind"].as_str(),
            content["reason"].as_str(),
            content["detail"].as_str(),
        ]
    });
    assert_eq!(
        actual,
        cases.map(|(_, _, detail)| [Some("placeholder"), Some("member"), Some(detail)])
    );
}

#[test]
fn a_chart_without_a_category_names_the_missing_well() {
    let tree = base_card_model();
    let mut chart = card();
    chart["name"] = json!("categoryless");
    chart["visual"]["visualType"] = json!("clusteredBarChart");
    let query = &mut chart["visual"]["query"]["queryState"];
    *query = json!({"Y":query["Values"]});
    put_visual(&tree, "first", "categoryless", &chart);
    let production = produce::open(tree.root(), Entry::Project).unwrap();
    let record = serde_json::to_value(production.record).unwrap();
    let zone = record["pages"][0]["zones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|zone| zone["visual"] == "categoryless")
        .unwrap();
    assert_eq!(zone["content"]["reason"], "member");
    assert_eq!(zone["content"]["detail"], "query.queryState.Category");
}
