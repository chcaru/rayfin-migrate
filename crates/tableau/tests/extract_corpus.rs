//! Extraction of the sample corpus. Asserts counts and invariants only: nothing derived from a
//! corpus workbook is ever written to a snapshot or any other committed file.
//!
//! The expected counts are the reference census of `docs/evidence.md` (produced independently
//! by `research/twb_profile.py`). Where the two models differ, the test documents how.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::workbook::{VirtualField, Workbook};
use rfm_tableau::{Extraction, extract_with, open};
use serde_json::Value;

/// Reference census per workbook.
struct Expected {
    id: &'static str,
    worksheets: usize,
    /// Dashboards and stories: the census counts a story as a dashboard (Tableau stores both as
    /// `<dashboard>`).
    sheets: usize,
    /// Zones in the dashboard and story trees plus zones captured in story-point deltas. Zones
    /// of device layouts are not counted.
    zones: usize,
    /// Calculated fields (`class='tableau'` with a non-empty formula) on data sources other
    /// than `Parameters`.
    calcs: usize,
    parameters: usize,
}

const EXPECTED: &[Expected] = &[
    Expected {
        id: "lod",
        worksheets: 3,
        sheets: 1,
        zones: 38,
        calcs: 4,
        parameters: 0,
    },
    Expected {
        id: "window",
        worksheets: 4,
        sheets: 1,
        zones: 37,
        calcs: 4,
        parameters: 1,
    },
    Expected {
        id: "hr",
        worksheets: 35,
        sheets: 4,
        zones: 117,
        calcs: 32,
        parameters: 5,
    },
    Expected {
        id: "kpi",
        worksheets: 27,
        sheets: 5,
        zones: 125,
        calcs: 90,
        parameters: 3,
    },
    Expected {
        id: "drill",
        worksheets: 23,
        sheets: 1,
        zones: 102,
        calcs: 152,
        parameters: 16,
    },
    Expected {
        id: "crunch",
        worksheets: 5,
        sheets: 5,
        zones: 30,
        calcs: 1,
        parameters: 0,
    },
    Expected {
        id: "seattle",
        worksheets: 11,
        sheets: 2,
        zones: 42,
        calcs: 1,
        parameters: 0,
    },
    Expected {
        id: "twoeras",
        worksheets: 8,
        sheets: 5,
        zones: 28,
        calcs: 13,
        parameters: 2,
    },
];

/// Diagnostics each workbook is expected to produce. The seattle dashboards show an image that
/// is not packaged in the archive (a genuine defect of the sample).
fn expected_diagnostics(id: &str) -> Vec<&'static str> {
    match id {
        "seattle" => vec!["TWB0406"; 4],
        _ => Vec::new(),
    }
}

fn extract_corpus(path: &std::path::Path) -> Extraction {
    let raw = open(path).unwrap();
    let file = std::fs::File::open(path).unwrap();
    let digest = rfm_tableau::content_sha256(
        std::io::BufReader::new(file),
        &raw.source.file_name,
        &rfm_tableau::Limits::default(),
    )
    .unwrap();
    let options = rfm_tableau::ExtractOptions {
        content_sha256: Some(digest),
        ..rfm_tableau::ExtractOptions::default()
    };
    extract_with(&raw, &options).unwrap()
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Visits every zone of a zone forest.
fn walk_zones<'a>(zones: &'a [Value], visit: &mut impl FnMut(&'a Value)) {
    for zone in zones {
        visit(zone);
        walk_zones(array(zone, "children"), visit);
    }
}

/// Counts `<zone>` elements inside a generic element.
fn generic_zones(element: &Value) -> usize {
    usize::from(str_of(element, "tag") == Some("zone"))
        + array(element, "children")
            .iter()
            .map(generic_zones)
            .sum::<usize>()
}

/// Every field referenced from shelf expressions (recursively).
fn shelf_fields<'a>(expr: &'a Value, out: &mut Vec<&'a Value>) {
    if let Some(field) = expr.get("field") {
        out.push(field);
    }
    for operand in array(expr, "operands") {
        shelf_fields(operand, out);
    }
}

#[derive(Default)]
struct Totals {
    worksheets: usize,
    sheets: usize,
    zones: usize,
    calcs: usize,
    parameters: usize,
    actions: BTreeMap<String, usize>,
    link_filters: usize,
    marks: BTreeMap<String, usize>,
    workbooks: usize,
}

#[test]
fn corpus_extracts_with_expected_counts_and_invariants() {
    let mut totals = Totals::default();
    for (id, path) in rfm_testkit::corpus::all() {
        let expected = EXPECTED
            .iter()
            .find(|expected| expected.id == id)
            .unwrap_or_else(|| panic!("no expected counts for {id}"));
        let extraction = extract_corpus(&path);
        let workbook = &extraction.workbook;
        let value = serde_json::to_value(workbook).unwrap();

        // The IR round-trips through its own JSON form.
        let back: Workbook = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(&back, workbook, "{id}: JSON round trip");

        // Nothing is dropped silently, and the only diagnostics are the known ones.
        let coverage = &extraction.coverage;
        assert_eq!(coverage.elements.unhandled, 0, "{id}: unhandled elements");
        assert_eq!(
            coverage.attributes.unhandled, 0,
            "{id}: unhandled attributes"
        );
        assert_eq!(
            coverage.elements.total,
            coverage.elements.consumed + coverage.elements.ignored,
            "{id}: element accounting"
        );
        let codes: Vec<&str> = extraction
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect();
        assert_eq!(codes, expected_diagnostics(&id), "{id}: diagnostics");

        // Counts against the reference census.
        let worksheets = workbook.worksheets.len();
        let sheets = workbook.dashboards.len() + workbook.stories.len();
        let mut tree_zones = 0;
        for sheet in array(&value, "dashboards")
            .iter()
            .chain(array(&value, "stories"))
        {
            walk_zones(array(sheet, "zones"), &mut |_| tree_zones += 1);
        }
        let delta_zones: usize = array(&value, "stories")
            .iter()
            .flat_map(|story| array(story, "points"))
            .filter_map(|point| point.get("capturedDeltas"))
            .map(generic_zones)
            .sum();
        let calcs = workbook
            .datasources
            .iter()
            .filter(|datasource| !datasource.is_parameters)
            .flat_map(|datasource| &datasource.columns)
            .filter_map(|column| column.calculation.as_ref())
            .filter(|calculation| {
                calculation.class.as_xml() == "tableau"
                    && calculation
                        .formula
                        .as_deref()
                        .is_some_and(|formula| !formula.trim().is_empty())
            })
            .count();
        let parameters = workbook.parameters.len();
        assert_eq!(worksheets, expected.worksheets, "{id}: worksheets");
        assert_eq!(sheets, expected.sheets, "{id}: dashboards and stories");
        assert_eq!(
            tree_zones + delta_zones,
            expected.zones,
            "{id}: zones ({tree_zones} in trees, {delta_zones} in story deltas)"
        );
        assert_eq!(calcs, expected.calcs, "{id}: calculated fields");
        assert_eq!(parameters, expected.parameters, "{id}: parameters");

        check_shelves_and_encodings(&id, &value);
        check_sheet_references(&id, &value);

        // Node ids are unique.
        let mut ids = Vec::new();
        node_ids(&value, &mut ids);
        let unique: BTreeSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "{id}: duplicate node ids");

        totals.workbooks += 1;
        totals.worksheets += worksheets;
        totals.sheets += sheets;
        totals.zones += tree_zones + delta_zones;
        totals.calcs += calcs;
        totals.parameters += parameters;
        for action in array(&value, "actions") {
            let kind = action["kind"]["kind"].as_str().unwrap().to_owned();
            if kind == "filter" && action["kind"].get("link").is_some() {
                totals.link_filters += 1;
            }
            *totals.actions.entry(kind).or_default() += 1;
        }
        for worksheet in array(&value, "worksheets") {
            for pane in array(worksheet, "panes") {
                let mark = match &pane["mark"] {
                    Value::String(mark) => mark.clone(),
                    other => format!("{other}"),
                };
                *totals.marks.entry(mark).or_default() += 1;
            }
        }
    }

    if totals.workbooks < EXPECTED.len() {
        assert!(
            !rfm_testkit::corpus::is_required(),
            "only {} of {} corpus workbooks were extracted",
            totals.workbooks,
            EXPECTED.len()
        );
        eprintln!("corpus incomplete: corpus totals not checked");
        return;
    }
    assert_eq!(totals.worksheets, 116);
    // The census states 28 dashboards, but its own per-workbook counts sum to 24.
    assert_eq!(totals.sheets, 24);
    assert_eq!(totals.zones, 519);
    assert_eq!(totals.calcs, 297);
    assert_eq!(totals.parameters, 27);
    // The census counts the 5 filter actions that carry a `tsl:` link as URL actions; they are
    // filter actions (`command='tsc:tsl-filter'`) whose field mapping is written as a link.
    let actions: Vec<(&str, usize)> = totals
        .actions
        .iter()
        .map(|(kind, count)| (kind.as_str(), *count))
        .collect();
    assert_eq!(actions, [("filter", 25), ("parameter", 16), ("set", 3)]);
    assert_eq!(totals.link_filters, 5);
    let marks: Vec<(&str, usize)> = totals
        .marks
        .iter()
        .map(|(mark, count)| (mark.as_str(), *count))
        .collect();
    assert_eq!(
        marks,
        [
            ("automatic", 63),
            ("bar", 25),
            ("circle", 19),
            ("ganttBar", 7),
            ("line", 29),
            ("multipolygon", 3),
            ("pie", 13),
            ("shape", 10),
            ("square", 9),
            ("text", 18),
        ]
    );
}

/// Every shelf parses, and every field on a shelf or an encoding is declared in the worksheet's
/// dependencies (a column or a column instance of the referenced data source), except fields
/// Tableau generates.
fn check_shelves_and_encodings(id: &str, workbook: &Value) {
    for worksheet in array(workbook, "worksheets") {
        let name = str_of(worksheet, "name").unwrap();
        let mut declared: BTreeSet<(&str, &str)> = BTreeSet::new();
        for dependency in array(worksheet, "dependencies") {
            let datasource = str_of(dependency, "datasource").unwrap();
            for item in array(dependency, "columns")
                .iter()
                .chain(array(dependency, "columnInstances"))
            {
                declared.insert((datasource, str_of(item, "name").unwrap()));
            }
        }
        let mut fields = Vec::new();
        for shelf in ["rows", "cols"] {
            let Some(shelf) = worksheet.get(shelf) else {
                continue;
            };
            let text = str_of(shelf, "text").unwrap_or_default();
            let expr = shelf.get("expr");
            assert!(
                text.trim().is_empty() || expr.is_some(),
                "{id}/{name}: shelf {text:?} did not parse"
            );
            if let Some(expr) = expr {
                shelf_fields(expr, &mut fields);
            }
        }
        for pane in array(worksheet, "panes") {
            for encoding in array(pane, "encodings") {
                fields.extend(encoding.get("field"));
            }
        }
        for field in fields {
            let field_name = str_of(field, "name").unwrap();
            if VirtualField::from_name(field_name).is_some() {
                continue;
            }
            let datasource = str_of(field, "datasource").unwrap_or_default();
            assert!(
                declared.contains(&(datasource, field_name)),
                "{id}/{name}: [{datasource}].{field_name} is not declared"
            );
        }
    }
}

/// Worksheet zones show existing worksheets; actions name existing sheets.
fn check_sheet_references(id: &str, workbook: &Value) {
    let names = |key: &str| -> BTreeSet<&str> {
        array(workbook, key)
            .iter()
            .filter_map(|sheet| str_of(sheet, "name"))
            .collect()
    };
    let worksheets = names("worksheets");
    let mut sheets = worksheets.clone();
    sheets.extend(names("dashboards"));
    sheets.extend(names("stories"));

    for dashboard in array(workbook, "dashboards") {
        let mut forests = vec![array(dashboard, "zones")];
        forests.extend(
            array(dashboard, "deviceLayouts")
                .iter()
                .map(|layout| array(layout, "zones")),
        );
        for zones in forests {
            walk_zones(zones, &mut |zone| {
                if let Some(worksheet) = str_of(zone, "worksheet") {
                    assert!(
                        worksheets.contains(worksheet),
                        "{id}: zone shows missing worksheet {worksheet:?}"
                    );
                }
            });
        }
    }
    for story in array(workbook, "stories") {
        for point in array(story, "points") {
            if let Some(sheet) = str_of(point, "sheet") {
                assert!(sheets.contains(sheet), "{id}: story point shows {sheet:?}");
            }
        }
    }
    for action in array(workbook, "actions") {
        let action_name = str_of(action, "name").unwrap_or_default();
        let source = &action["source"];
        let mut referenced: Vec<&str> = Vec::new();
        referenced.extend(str_of(source, "dashboard"));
        referenced.extend(str_of(source, "worksheet"));
        referenced.extend(
            array(source, "excludeSheets")
                .iter()
                .filter_map(Value::as_str),
        );
        referenced.extend(str_of(&action["kind"], "target"));
        referenced.extend(
            array(&action["kind"], "exclude")
                .iter()
                .filter_map(Value::as_str),
        );
        for sheet in referenced {
            assert!(
                sheets.contains(sheet),
                "{id}: action {action_name} names missing sheet {sheet:?}"
            );
        }
    }
}

fn node_ids(value: &Value, ids: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let (Some(Value::String(id)), true) = (map.get("id"), map.contains_key("location")) {
                ids.push(id.clone());
            }
            map.values().for_each(|child| node_ids(child, ids));
        }
        Value::Array(items) => items.iter().for_each(|child| node_ids(child, ids)),
        _ => {}
    }
}
