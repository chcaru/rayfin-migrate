//! Compare Power BI fixture inventories with independent, typed expectations.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::unwrap_used,
    reason = "projection and assertions over bounded synthetic fixtures"
)]

#[path = "support/b4.rs"]
mod b4;
#[path = "support/reference_files.rs"]
mod reference_files;
mod reference_projection;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use reference_projection::{FORMAT, MODEL_KINDS, project};
use rfm_powerbi::{Entry, codes, open_inventory};
use rfm_testkit::powerbi::{FIXTURES, MODEL_FIXTURES, leaf_refusals};
use serde_json::{Number, Value, json};

type Key<'a> = (&'a str, usize);

fn pointer_child(parent: &str, key: &str) -> String {
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn display(value: Option<&Value>) -> String {
    value.map_or_else(|| "<missing>".to_owned(), Value::to_string)
}

fn report(
    differences: &mut Vec<String>,
    path: &str,
    expected: Option<&Value>,
    actual: Option<&Value>,
) {
    differences.push(format!(
        "{path}: expected {}; actual {}",
        display(expected),
        display(actual)
    ));
}

fn number_eq(expected: &Number, actual: &Number) -> bool {
    if expected == actual {
        return true;
    }
    let (integer, float) = if expected.is_f64() {
        (actual, expected)
    } else {
        (expected, actual)
    };
    let Some(float) = float.as_f64().filter(|_| float.is_f64()) else {
        return false;
    };
    if float.fract() != 0.0 {
        return false;
    }
    // The exclusive upper bounds prevent the saturating cast from aliasing a maximum integer.
    if let Some(value) = integer.as_u64() {
        (0.0..18_446_744_073_709_551_616.0).contains(&float) && value == float as u64
    } else {
        (-9_223_372_036_854_775_808.0..0.0).contains(&float)
            && integer.as_i64() == Some(float as i64)
    }
}

fn compare(
    differences: &mut Vec<String>,
    path: &str,
    expected: Option<&Value>,
    actual: Option<&Value>,
) {
    match (expected, actual) {
        (Some(Value::Object(e)), Some(Value::Object(a))) => {
            for key in e.keys().chain(a.keys()).collect::<BTreeSet<_>>() {
                compare(
                    differences,
                    &pointer_child(path, key),
                    e.get(key),
                    a.get(key),
                );
            }
        }
        (Some(Value::Array(e)), Some(Value::Array(a))) => {
            for i in 0..e.len().max(a.len()) {
                compare(differences, &format!("{path}/{i}"), e.get(i), a.get(i));
            }
        }
        (Some(Value::Number(e)), Some(Value::Number(a))) if number_eq(e, a) => {}
        _ if expected == actual => {}
        _ => report(differences, path, expected, actual),
    }
}

fn object_key(object: &Value) -> String {
    let id = object["id"].as_array().unwrap();
    if id.iter().any(Value::is_null) {
        format!("location={}", object["location"])
    } else {
        format!("parent={},id={}", object["parent"], object["id"])
    }
}

fn indexed_objects(objects: &Value) -> BTreeMap<String, Vec<(usize, &Value)>> {
    let mut indexed = BTreeMap::<_, Vec<_>>::new();
    for (index, object) in objects.as_array().unwrap().iter().enumerate() {
        indexed
            .entry(object_key(object))
            .or_default()
            .push((index, object));
    }
    indexed
}

fn compare_objects(differences: &mut Vec<String>, label: &str, expected: &Value, actual: &Value) {
    let expected = indexed_objects(expected);
    let actual = indexed_objects(actual);
    for key in expected
        .keys()
        .chain(actual.keys())
        .collect::<BTreeSet<_>>()
    {
        let e = expected.get(key).map_or(&[][..], Vec::as_slice);
        let a = actual.get(key).map_or(&[][..], Vec::as_slice);
        for i in 0..e.len().max(a.len()) {
            let path = format!("{label}/objects/{key}/{i}");
            if let (Some((expected, _)), Some((actual, _))) = (e.get(i), a.get(i))
                && expected != actual
            {
                differences.push(format!(
                    "{path}/index: expected {expected}; actual {actual}"
                ));
            }
            compare(
                differences,
                &path,
                e.get(i).map(|(_, object)| *object),
                a.get(i).map(|(_, object)| *object),
            );
        }
    }
}

fn expected_inventory(bytes: &[u8]) -> Value {
    let mut expected: Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(expected["format"], FORMAT, "independent inventory format");
    let mut model_directory = None;
    let mut read_levels = 0;
    let mut refused_levels = 0;
    for object in expected["objects"].as_array_mut().unwrap() {
        match object["kind"].as_str().unwrap() {
            "report" => {
                let pages = object["pages"].as_object_mut().unwrap();
                pages.remove("active");
                pages.remove("landing");
            }
            "modelBinding" | "bookmarkGroup" | "measure" => {
                for key in ["location", "read", "refusedBy", "codes"] {
                    object.as_object_mut().unwrap().remove(key);
                }
            }
            "model" => {
                model_directory = Some(object["location"].as_str().unwrap().to_owned());
            }
            "hierarchy" => {
                // A reference level without a resolved column was not read.
                for level in object["levels"].as_array().unwrap() {
                    if level["column"].is_string() {
                        read_levels += 1;
                    } else {
                        refused_levels += 1;
                    }
                }
            }
            "resource" => {
                object.as_object_mut().unwrap().remove("location");
                object.as_object_mut().unwrap().remove("codes");
            }
            "filter" => {
                object.as_object_mut().unwrap().remove("codes");
            }
            _ => {}
        }
    }
    let mut model_parts = BTreeMap::<String, Value>::new();
    let in_model = |path: &str| {
        model_directory.as_deref().is_some_and(|model| {
            path.strip_prefix(model)
                .is_some_and(|suffix| suffix.starts_with('/'))
        })
    };
    let query_visuals: BTreeSet<_> = expected["objects"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|object| {
            matches!(
                object["visualType"].as_str(),
                Some(
                    "barChart"
                        | "card"
                        | "cardVisual"
                        | "clusteredBarChart"
                        | "clusteredColumnChart"
                        | "lineChart"
                        | "pivotTable"
                        | "tableEx"
                )
            )
        })
        .map(|object| object["location"].as_str().unwrap().to_owned())
        .collect();
    let diagnostics = expected["diagnostics"].as_array_mut().unwrap();
    for d in &mut *diagnostics {
        let part = d["part"].as_str().unwrap();
        if part.ends_with(".tmdl") {
            // TMDL uses declaration paths, not JSON instance indices. Preserve
            // the independent pointer, including keywords such as `cultureInfo`
            // and any declaration names.
            if in_model(part) && d["code"] == "PBI0001" {
                // The reference represents a missing file only as a finding.
                model_parts.insert(
                    part.to_owned(),
                    json!({"disposition":"unavailable","rule":null}),
                );
            }
            continue;
        }
        let pointer = d["pointer"].as_str().unwrap();
        // Projection binding failures keep the authored role and array index.
        if d["code"] == "PBI0401" && pointer.starts_with("/visual/query/queryState/") {
            continue;
        }
        let query_object = query_visuals.contains(part)
            && pointer
                .strip_prefix("/visual/objects/")
                .is_some_and(|name| !name.contains('/'));
        // Other unknown JSON members use the containing object's schema path.
        let pointer = if d["code"] == "PBI0101" && !query_object {
            pointer.rsplit_once('/').map_or("", |(parent, _)| parent)
        } else {
            pointer
        };
        d["pointer"] = json!(
            pointer
                .split('/')
                .filter(|segment| segment.parse::<usize>().is_err())
                .collect::<Vec<_>>()
                .join("/")
        );
    }
    diagnostics.sort_by(|a, b| {
        ["part", "pointer", "code"]
            .into_iter()
            .map(|key| a[key].as_str().cmp(&b[key].as_str()))
            .find(|order| order.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // The test-only reader ledger compares per-part units in read::reference_units.
    let parts = expected.as_object_mut().unwrap().remove("parts").unwrap();
    let mut parsed_roots = 0;
    let mut ignored_by_rule = json!({
        "authoringMetadata":0, "mobileLayout":0, "editorState":0,
        "unusedPayload":0, "editorOrPanePresentation":0
    });
    let ignored = ignored_by_rule.as_object_mut().unwrap();
    for part in parts.as_array().unwrap() {
        let path = part["path"].as_str().unwrap();
        let tmdl = path.ends_with(".tmdl");
        // The Power BI reader counts a JSON root; TMDL has no root value unit.
        parsed_roots += u64::from(!tmdl && !part["units"].is_null());
        if in_model(path) && (tmdl || part["rule"] == "editorState") {
            model_parts.insert(
                path.to_owned(),
                json!({"disposition":part["disposition"],"rule":part["rule"]}),
            );
        }
        if let Some(rule) = part["rule"].as_str() {
            let count = ignored.entry(rule).or_insert(json!(0));
            *count = json!(count.as_u64().unwrap() + 1);
        }
        for member in part["ignored"].as_array().unwrap() {
            let rule = member["rule"].as_str().unwrap();
            let count = ignored.entry(rule).or_insert(json!(0));
            *count = json!(count.as_u64().unwrap() + member["units"].as_u64().unwrap());
        }
    }
    expected["modelParts"] = json!(model_parts);
    let summary = &mut expected["summary"];
    summary["parts"] = json!({"ignored":summary["parts"]["ignored"]});
    summary["ignoredByRule"] = ignored_by_rule;
    for key in ["total", "consumed"] {
        let count = &mut summary["jsonUnits"][key];
        *count = json!(count.as_u64().unwrap() + parsed_roots);
    }
    let summary = summary.as_object_mut().unwrap();
    let mut kinds = summary.remove("counts").unwrap();
    let unpublished = kinds
        .as_object_mut()
        .unwrap()
        .remove("unpublishedRevisionFiles");
    let model_counts: serde_json::Map<_, _> = MODEL_KINDS
        .iter()
        .map(|&kind| (kind.to_owned(), kinds[kind].clone()))
        .collect();
    summary.insert("modelCounts".to_owned(), json!(model_counts));
    let not_read = kinds
        .as_object()
        .unwrap()
        .values()
        .map(|kind| kind["notRead"].as_u64().unwrap())
        .sum::<u64>()
        + refused_levels;
    let external = summary.remove("external").unwrap();
    let undecided = summary.remove("undecided").unwrap();
    let mut counts = json!({
        "pages":kinds["page"]["read"], "visuals":kinds["visual"]["read"],
        "groups":kinds["group"]["read"], "bookmarks":kinds["bookmark"]["read"],
        "measures":kinds["measure"]["total"], "notRead":not_read,
        "external":external, "undecided":undecided
    });
    if let Some(count) = unpublished {
        counts["unpublishedRevisionFiles"] = count;
    }
    let read = |kind: &str| kinds[kind]["read"].as_u64().unwrap();
    let read_context: u64 = [
        "role",
        "culture",
        "perspective",
        "namedExpression",
        "dataSource",
    ]
    .into_iter()
    .map(read)
    .sum();
    // InventoryCounts omits zero model counters and combines the five context
    // kinds. The reference represents resolved hierarchy levels inside their owners.
    for (key, value) in [
        ("modelTables", read("table")),
        ("modelColumns", read("column")),
        ("modelMeasures", read("modelMeasure")),
        ("modelHierarchies", read("hierarchy")),
        ("modelLevels", read_levels),
        ("modelRelationships", read("relationship")),
        ("modelPartitions", read("partition")),
        ("modelContext", read_context),
    ] {
        if value != 0 {
            counts[key] = json!(value);
        }
    }
    summary.insert("counts".to_owned(), counts);
    expected
}

fn indexed_rows<'a>(rows: &'a Value, member: &str) -> BTreeMap<Key<'a>, &'a Value> {
    let mut next_index = BTreeMap::new();
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let key = row[member].as_str().unwrap();
            let next = next_index.entry(key).or_default();
            let occurrence = *next;
            *next += 1;
            ((key, occurrence), row)
        })
        .collect()
}

fn compare_rows(
    differences: &mut Vec<String>,
    label: &str,
    expected: &Value,
    actual: &Value,
    key: &str,
) {
    let e = indexed_rows(expected, key);
    let a = indexed_rows(actual, key);
    for &(key, occurrence) in e.keys().chain(a.keys()).collect::<BTreeSet<_>>() {
        compare(
            differences,
            &format!("{label}/{key}/{occurrence}"),
            e.get(&(key, occurrence)).copied(),
            a.get(&(key, occurrence)).copied(),
        );
    }
}

/// Checks the unchanged fixture projections and rejects stray expected files.
/// The saved-condition and selector fixtures are checked separately below.
#[test]
fn unchanged_projections_match_and_no_expected_files_are_stray() {
    compare_fixtures(false);
}

#[test]
fn b4_fixtures_match_the_independent_inventory() {
    compare_fixtures(true);
}

fn b4_projection_changes(id: &str) -> bool {
    matches!(id, "filter_scopes" | "selector_sync") || b4::CASES.iter().any(|(name, _)| *name == id)
}

fn compare_fixtures(b4_projection: bool) {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let expectations = tests.join("expected");
    let json_files: BTreeSet<_> = std::fs::read_dir(&expectations)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    let builders = FIXTURES
        .iter()
        .chain(MODEL_FIXTURES)
        .chain(b4::CASES)
        .map(|&(id, build)| (id, Some(build)))
        .chain(reference_files::FILE_FIXTURES.iter().map(|&id| (id, None)));
    let named: BTreeSet<_> = builders
        .clone()
        .map(|(id, _)| expectations.join(format!("{id}.json")))
        .collect();
    let mut differences = Vec::new();
    for path in named.difference(&json_files) {
        let id = path.file_stem().unwrap().to_str().unwrap();
        if b4_projection_changes(id) == b4_projection {
            differences.push(format!(
                "{id}/expected: expected fixture inventory; actual <missing>"
            ));
        }
    }
    if !b4_projection {
        for path in json_files.difference(&named) {
            let id = path.file_stem().unwrap().to_str().unwrap();
            differences.push(format!(
                "{id}/expected: expected <missing>; actual fixture inventory"
            ));
        }
    }
    for (id, build) in builders {
        let path = expectations.join(format!("{id}.json"));
        if b4_projection_changes(id) != b4_projection || !json_files.contains(&path) {
            continue;
        }
        let expected = expected_inventory(&std::fs::read(path).unwrap());
        let result = if let Some(build) = build {
            open_inventory(build().root(), Entry::Project)
        } else {
            open_inventory(&tests.join("fixtures").join(id), Entry::Project)
        };
        match result {
            Ok(inventory) => {
                let actual = project(id, &inventory);
                compare_objects(
                    &mut differences,
                    id,
                    &expected["objects"],
                    &actual["objects"],
                );
                compare_rows(
                    &mut differences,
                    &format!("{id}/diagnostics"),
                    &expected["diagnostics"],
                    &actual["diagnostics"],
                    "code",
                );
                let other_sections = expected
                    .as_object()
                    .unwrap()
                    .keys()
                    .chain(actual.as_object().unwrap().keys())
                    .filter(|key| !matches!(key.as_str(), "objects" | "diagnostics"))
                    .collect::<BTreeSet<_>>();
                for section in other_sections {
                    compare(
                        &mut differences,
                        &format!("{id}/{section}"),
                        expected.get(section),
                        actual.get(section),
                    );
                }
            }
            Err(error) => differences.push(format!("{id}: project refused with {}", error.code())),
        }
    }
    assert!(
        differences.is_empty(),
        "{} reference differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[test]
#[ignore = "exports synthetic inputs and reader projections on request"]
fn export_b4_inputs_and_reader_projections() {
    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    let output = std::path::PathBuf::from(std::env::var_os("RFM_PBI_B4_ARTIFACTS").unwrap());
    std::fs::create_dir(&output).unwrap();
    let inputs = output.join("fixture-inputs");
    std::fs::create_dir(&inputs).unwrap();
    if let Ok(name) = std::env::var("RFM_PBI_INPUT_FIXTURE") {
        let (_, build) = FIXTURES
            .iter()
            .chain(MODEL_FIXTURES)
            .chain(b4::CASES)
            .find(|(id, _)| *id == name)
            .unwrap();
        copy_tree(build().root(), &inputs.join(name));
        return;
    }
    let actuals = output.join("builder-expected");
    std::fs::create_dir(&actuals).unwrap();
    for &(id, build) in FIXTURES.iter().chain(b4::CASES) {
        if !b4_projection_changes(id) {
            continue;
        }
        let fixture = build();
        copy_tree(fixture.root(), &inputs.join(id));
        let inventory = open_inventory(fixture.root(), Entry::Project).unwrap();
        let bytes = serde_json::to_string_pretty(&project(id, &inventory)).unwrap();
        std::fs::write(actuals.join(format!("{id}.json")), format!("{bytes}\n")).unwrap();
    }
}

#[test]
fn a_wrong_reported_path_differs_even_when_the_span_is_right() {
    let fixture = leaf_refusals();
    let mut out = open_inventory(fixture.root(), Entry::Project).unwrap();
    let mut diagnostics = rfm_ir::Diagnostics::new();
    for diagnostic in out.diagnostics.iter() {
        let mut diagnostic = diagnostic.clone();
        if diagnostic.code == codes::INVALID_VALUE {
            diagnostic.location.as_mut().unwrap().path = "/position/height".to_owned();
        }
        diagnostics.push(diagnostic);
    }
    out.diagnostics = diagnostics;
    let actual = project("leaf_refusals", &out);
    let expected = expected_inventory(include_bytes!("expected/leaf_refusals.json"));
    let mut differences = Vec::new();
    compare_rows(
        &mut differences,
        "diagnostics",
        &expected["diagnostics"],
        &actual["diagnostics"],
        "code",
    );
    assert_eq!(
        differences,
        [r#"diagnostics/PBI0201/0/pointer: expected "/position/width"; actual "/position/height""#]
    );
}
