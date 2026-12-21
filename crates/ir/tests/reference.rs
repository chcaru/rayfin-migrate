//! Checks the reference contract against independently recorded observations.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::json_schema;
use rfm_ir::reference::{REFERENCE_VERSION, Reference};
use serde::Deserialize;
use serde_json::{Value, json};

const REFERENCE: &str = include_str!("../../testkit/fixtures/access/forms/access.json");
const MEASURED: &str = include_str!("../../testkit/fixtures/access/forms/measured.json");

#[derive(Deserialize)]
struct Measured<'a> {
    #[serde(borrow)]
    readers: Vec<Reader<'a>>,
}

#[derive(Deserialize)]
struct Reader<'a> {
    form: &'a str,
    control: &'a str,
    kind: &'a str,
}

fn remove_null_fields(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|_, value| !value.is_null());
            fields.values_mut().for_each(remove_null_fields);
        }
        Value::Array(values) => values.iter_mut().for_each(remove_null_fields),
        _ => {}
    }
}

fn matches_recorded_json(reference: &Reference, mut recorded: Value) -> bool {
    remove_null_fields(&mut recorded);
    matches!(serde_json::to_value(reference), Ok(value) if value == recorded)
}

#[test]
fn reference_schema_is_stable() {
    insta::assert_json_snapshot!("reference", json_schema::<Reference>());
}

#[test]
fn a_reference_distinguishes_an_unread_value_from_an_observed_null() {
    let expected = json!({
        "version": REFERENCE_VERSION, "source": "example", "capturedWith": "Example",
        "pages": [{"page": "Example", "scenarios": [{
            "id": "open", "steps": [], "state": {}, "tables": [], "items": [
                {"item": "unread", "properties": {}},
                {"item": "read", "value": {"kind": "null"}, "properties": {}}
            ]
        }]}],
        "complete": true
    });
    let reference: Reference = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(reference).unwrap(),
        expected,
        "unavailable settings, windows and item fields must not be written as null"
    );
}

#[test]
fn independent_reference_is_complete_with_all_nine_control_kinds_judged() {
    let recorded: Value = serde_json::from_str(REFERENCE).unwrap();
    let reference: Reference = serde_json::from_value(recorded.clone()).unwrap();
    assert_eq!(reference.version, REFERENCE_VERSION);
    assert!(reference.complete);
    let measured: Measured<'_> = serde_json::from_str(MEASURED).unwrap();
    let kinds: BTreeMap<_, _> = measured
        .readers
        .into_iter()
        .map(|reader| ((reader.form, reader.control), reader.kind))
        .collect();
    let mut judged = BTreeSet::new();
    for page in &reference.pages {
        for scenario in &page.scenarios {
            for item in &scenario.items {
                if item.not_judged.is_none()
                    && (item.rect.is_some()
                        || item.text.is_some()
                        || item.value.is_some()
                        || item.rows.is_some()
                        || item.state.is_some())
                {
                    judged.insert(kinds[&(page.page.as_str(), item.item.as_str())]);
                }
            }
        }
    }
    assert_eq!(
        judged,
        BTreeSet::from([
            "ComboBox",
            "CommandButton",
            "Image",
            "Label",
            "OptionButton",
            "OptionGroup",
            "Rectangle",
            "Subform",
            "TextBox",
        ])
    );
    assert!(
        matches_recorded_json(&reference, recorded),
        "the typed reference must preserve every non-null field of access.json"
    );
}

#[test]
fn fixture_comparison_rejects_a_misspelled_field() {
    let mut recorded: Value = serde_json::from_str(REFERENCE).unwrap();
    let scenario = recorded["pages"][0]["scenarios"][0]
        .as_object_mut()
        .unwrap();
    let window = scenario.remove("window").unwrap();
    assert!(window.is_object());
    assert!(scenario.insert("widnow".into(), window).is_none());
    let reference: Reference = serde_json::from_value(recorded.clone()).unwrap();
    assert!(
        !matches_recorded_json(&reference, recorded),
        "the comparison must detect the misspelled field dropped by the typed reference"
    );
}
