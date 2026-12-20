//! Workspace-wide checks for bounded readers and their fixtures.

use std::collections::BTreeSet;
use std::path::Path;

use rfm_testkit::{bounded::visit_sources, workspace_root};
use toml::{Table, Value};

const BUDGETED: &[&str] = &["access"];

#[test]
fn archives_are_built_only_by_the_test_kit() {
    let root = workspace_root();
    let builder = root
        .join("crates")
        .join("testkit")
        .join("src")
        .join("fixture.rs");
    let tokens = [concat!("Zip", "Writer"), concat!("zip::", "write")];
    let mut direct_writers = Vec::new();
    for dir in ["crates", "xtask"] {
        visit_sources(&root.join(dir), |path, source| {
            if path != builder && tokens.into_iter().any(|token| source.contains(token)) {
                direct_writers.push(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        });
    }
    assert!(
        direct_writers.is_empty(),
        "test archive writers outside TwbxBuilder: {}",
        direct_writers.join(", ")
    );
}

#[test]
fn every_budgeted_source_holds_the_lint_template() {
    let root = workspace_root();
    let crates = root.join("crates");
    assert_eq!(
        budgeted_sources(&crates),
        BUDGETED.iter().map(|&source| source.to_owned()).collect(),
        "BUDGETED must match the crates with a normal rfm-bounded dependency"
    );
    let template = read_toml(
        &root
            .join("docs")
            .join("sources")
            .join("clippy.toml.template"),
    );
    for &source in BUDGETED {
        let dir = crates.join(source);
        assert!(
            !dir.join(".clippy.toml").exists(),
            "source {source} has a .clippy.toml that shadows clippy.toml"
        );
        let config = read_toml(&dir.join("clippy.toml"));
        for (key, required) in &template {
            let present = config
                .get(key)
                .unwrap_or_else(|| panic!("source {source} is missing lint template key {key}"));
            if let Value::Array(required) = required {
                let present = present.as_array().unwrap_or_else(|| {
                    panic!("source {source} lint template key {key} must be an array")
                });
                for entry in required {
                    assert!(
                        present.contains(entry),
                        "source {source} is missing lint template entry in {key}: {entry}"
                    );
                }
            } else {
                assert_eq!(
                    present, required,
                    "source {source} lint template value differs for {key}"
                );
            }
        }
    }
}

fn budgeted_sources(crates: &Path) -> BTreeSet<String> {
    let mut sources = BTreeSet::new();
    for entry in
        std::fs::read_dir(crates).unwrap_or_else(|e| panic!("cannot read directory crates: {e}"))
    {
        let entry = entry.unwrap_or_else(|e| panic!("cannot read directory entry in crates: {e}"));
        if !entry
            .file_type()
            .unwrap_or_else(|e| panic!("cannot read type of crates/{:?}: {e}", entry.file_name()))
            .is_dir()
        {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .unwrap_or_else(|e| panic!("cannot decode crate entry crates/{e:?} as UTF-8"));
        let manifest = entry.path().join("Cargo.toml");
        if matches!(name.as_str(), "bounded" | "testkit") || !manifest.is_file() {
            continue;
        }
        if read_toml(&manifest)
            .get("dependencies")
            .and_then(Value::as_table)
            .is_some_and(|dependencies| {
                dependencies.iter().any(|(key, value)| {
                    value.get("package").and_then(Value::as_str).unwrap_or(key) == "rfm-bounded"
                })
            })
        {
            sources.insert(name);
        }
    }
    sources
}

fn read_toml(path: &Path) -> Table {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    text.parse()
        .unwrap_or_else(|error| panic!("cannot parse {}: {error}", path.display()))
}
