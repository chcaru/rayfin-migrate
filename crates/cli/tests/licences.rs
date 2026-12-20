//! End-to-end tests of `rayfin-migrate licences`: the credits it prints are the licence files'
//! own text, so the command line, the files beside the data and the kit's map cannot drift.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn licences(flags: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .arg("licences")
        .args(flags)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn read(relative: &str) -> String {
    std::fs::read_to_string(repository().join(relative))
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn the_geonames_credit_is_the_licence_files_line_and_the_kits_constant() {
    let out = licences(&[]);
    let data = out["data"].as_array().unwrap();
    assert_eq!(data[0]["id"], "geonames");
    assert_eq!(data[0]["attributionRequired"], true);
    let credit = data[0]["credit"].as_str().unwrap();
    let file = read("crates/geo/data/LICENSE-geonames.md");
    assert!(
        file.lines().any(|l| l == format!("    {credit}")),
        "{credit:?} is not the indented line of LICENSE-geonames.md"
    );
    let kit = read("packages/kit/src/map/credit.ts");
    assert!(
        kit.contains(&format!("'{credit}'")),
        "the kit's GEONAMES_CREDIT is not {credit:?}"
    );
    let notices = read("THIRD-PARTY-NOTICES.md");
    assert!(
        notices.contains(&format!("\"{credit}\"")),
        "THIRD-PARTY-NOTICES.md does not quote {credit:?}"
    );
    assert!(data[0].get("notice").is_none());
}

#[test]
fn every_entry_names_files_that_exist_and_full_prints_the_licence_files() {
    let out = licences(&["--full"]);
    let data = out["data"].as_array().unwrap();
    let ids: Vec<&str> = data.iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["geonames", "naturalEarth", "usCensus", "usgsGnis"]);
    let notices = [
        "crates/geo/data/LICENSE-geonames.md",
        "crates/geo/data/LICENSE-natural-earth.md",
        "crates/geo/data/LICENSE-us-census.md",
        "crates/geo/data/LICENSE-usgs-gnis.md",
    ];
    for (entry, notice) in data.iter().zip(notices) {
        for file in entry["files"].as_array().unwrap() {
            let file = file.as_str().unwrap();
            assert!(repository().join(file).exists(), "{file} does not exist");
        }
        assert_eq!(
            entry["notice"].as_str().unwrap().replace("\r\n", "\n"),
            read(notice)
        );
    }
    let required = data
        .iter()
        .filter(|d| d["attributionRequired"] == true)
        .count();
    assert_eq!(required, 1);
}
