#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::unwrap_used,
    reason = "comparison of unit counts from bounded synthetic fixtures"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_testkit::powerbi::{FIXTURES, MODEL_FIXTURES};
use serde_json::Value;

use super::{Entry, Inspection, Limits, Reader, Scan};

#[test]
fn every_fixture_part_matches_independent_unit_counts() {
    let expectations = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/expected");
    let mut differences = Vec::new();
    for &(id, build) in FIXTURES.iter().chain(MODEL_FIXTURES) {
        let bytes = std::fs::read(expectations.join(format!("{id}.json"))).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let mut expected = BTreeMap::new();
        for part in value["parts"].as_array().unwrap() {
            let path = part["path"].as_str().unwrap();
            let units = part.get("units").unwrap();
            if !units.is_null() {
                assert!(expected.insert(path, units.as_u64().unwrap()).is_none());
            }
        }
        let fixture = build();
        let mut inspection = Inspection {
            collect_facts: false,
            reader: Reader::new(fixture.root(), Limits::default()).unwrap(),
            scan: Scan {
                part_units: Some(BTreeMap::new()),
                ..Scan::default()
            },
        };
        inspection.read(Entry::Project).unwrap();
        let actual = inspection.scan.part_units.unwrap();
        for path in expected
            .keys()
            .copied()
            .chain(actual.keys().map(String::as_str))
            .collect::<BTreeSet<_>>()
        {
            let (expected, actual) = (expected.get(path), actual.get(path));
            if expected != actual {
                differences.push(format!(
                    "{id}/{path}/units: expected {expected:?}; actual {actual:?}"
                ));
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} per-part unit differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
}
