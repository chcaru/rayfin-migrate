//! The list of sources against the repository it is declared in: every source's page exists and
//! states the source's status, the two tables that show the sources agree with the list, and
//! every diagnostic area the code uses is declared by one source.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rfm_ir::source::sources;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(relative: &str) -> String {
    let path = root().join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// The cells of each row of the first table under `heading` in a Markdown document, without the
/// header row and the rule under it.
fn first_table(document: &str, heading: &str) -> Vec<Vec<String>> {
    document
        .lines()
        .skip_while(|line| line.trim_end() != heading)
        .skip(1)
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .map(|line| {
            let cells = line.trim().trim_matches('|').split('|');
            cells.map(|cell| cell.trim().to_owned()).collect()
        })
        .collect()
}

#[test]
fn every_source_has_its_page_and_a_page_of_its_own_states_its_status() {
    for source in sources() {
        let path = root().join(&source.page);
        assert!(path.is_file(), "{}: no page {}", source.id, source.page);
        // A source without a page of its own yet points at another page, which says nothing of
        // its status.
        if source.page == format!("docs/sources/{}.md", source.id) {
            let status = format!("**Status: {}", source.status);
            assert!(
                read(&source.page)
                    .lines()
                    .any(|line| line.starts_with(&status)),
                "{} has no line starting with {status:?}",
                source.page
            );
        }
    }
}

#[test]
fn the_tables_of_sources_show_every_source_with_its_status() {
    for file in ["README.md", "docs/roadmap.md"] {
        let rows = first_table(&read(file), "## Sources");
        let shown: Vec<&str> = rows.iter().map(|row| row[0].as_str()).collect();
        assert_eq!(rows.len(), sources().len(), "{file} shows {shown:?}");
        for (row, source) in rows.iter().zip(sources()) {
            assert!(
                row[0].starts_with(&source.name),
                "{file}: the row {:?} is not {:?}, the next source of the list",
                row[0],
                source.name
            );
            assert!(
                row[1].to_lowercase().starts_with(source.status.as_str()),
                "{file}: {} is {}, and its row begins {:?}",
                source.name,
                source.status,
                row[1].chars().take(40).collect::<String>()
            );
        }
    }
}

#[test]
fn a_table_is_read_from_its_heading_to_its_last_row() {
    let document = "## Other\n\n| a | b |\n|---|---|\n| x | y |\n\n## Sources\n\ntext\n\n\
                    | Source | State |\n|---|---|\n| One (`.o`) | Supported: yes |\n| Two | Planned |\n\n\
                    | later | table |\n|---|---|\n| z | z |\n";
    assert_eq!(
        first_table(document, "## Sources"),
        [["One (`.o`)", "Supported: yes"], ["Two", "Planned"]]
    );
    assert!(first_table(document, "## Missing").is_empty());
}

/// The area of every diagnostic code declared in `text` as a literal (`from_static("TWB0001")`).
fn areas_in(text: &str) -> BTreeSet<String> {
    let needle = concat!("from_static(", "\"");
    text.match_indices(needle)
        .filter_map(|(at, _)| {
            let literal = text[at + needle.len()..].split('"').next()?;
            let letters = literal.len().checked_sub(4)?;
            let (area, number) = (literal.get(..letters)?, literal.get(letters..)?);
            let is_code = matches!(letters, 3 | 4)
                && area.bytes().all(|b| b.is_ascii_uppercase())
                && number.bytes().all(|b| b.is_ascii_digit());
            is_code.then(|| area.to_owned())
        })
        .collect()
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if name != "target" && name != "node_modules" {
                rust_files(&path, found);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn every_diagnostic_area_in_the_code_is_declared_by_one_source() {
    let mut declared = BTreeMap::new();
    for source in sources() {
        for area in &source.diagnostic_areas {
            let earlier = declared.insert(area.clone(), source.id.clone());
            assert_eq!(earlier, None, "{area} is declared by two sources");
        }
    }

    let mut files = Vec::new();
    rust_files(&root().join("crates"), &mut files);
    rust_files(&root().join("xtask"), &mut files);
    assert!(files.len() > 100, "the workspace's sources were not found");
    let mut used: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for area in areas_in(&text) {
            let relative = file.strip_prefix(root()).unwrap_or(file);
            used.entry(area)
                .or_default()
                .insert(relative.display().to_string().replace('\\', "/"));
        }
    }

    let undeclared: Vec<_> = used
        .iter()
        .filter(|(area, _)| !declared.contains_key(*area))
        .collect();
    assert!(
        undeclared.is_empty(),
        "diagnostic areas that no source declares (add each to its source's `diagnostic_areas` \
         in crates/ir/src/source.rs): {undeclared:?}"
    );
    let unused: Vec<_> = declared
        .keys()
        .filter(|area| !used.contains_key(*area))
        .collect();
    assert!(
        unused.is_empty(),
        "declared diagnostic areas that no code uses: {unused:?}"
    );
}

#[test]
fn the_area_of_a_code_is_read_from_its_literal() {
    // The needle is written in two parts so that this file declares no code.
    let call = |literal: &str| {
        format!(
            "DiagnosticCode::{}{literal}\")",
            concat!("from_static(", "\"")
        )
    };
    let text = [
        call("TWB0001"),
        call("CALC0042"),
        call("TWB0002"),
        // Not codes: too few or too many letters, lowercase, too few digits, not a literal.
        call("AB0001"),
        call("ABCDE0001"),
        call("twb0001"),
        call("TWB001"),
        call(""),
        "from_static(CODE)".to_owned(),
    ]
    .join("\n");
    let areas: Vec<String> = areas_in(&text).into_iter().collect();
    assert_eq!(areas, ["CALC", "TWB"]);
}
