//! `cargo xtask corpus list|fetch`: which corpus the commands are for. Without `--source`, and
//! with `--source tableau`, they are the Tableau corpus's own commands, as they were before
//! another source could have samples; with another source's name they are that source's.
//!
//! Nothing here uses the network: a listing reads what is on disk, each fetch of one sample
//! asks for an id that no manifest holds, which is refused before anything is downloaded, and
//! the fetch of every other source's samples is run only while no source lists a sample.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::process::{Command, Output};

use rfm_testkit::workspace_root;

/// An id that no manifest lists.
const ABSENT: &str = "no-such-sample";

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .output()
        .expect("cannot run xtask")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn the_listing_with_source_tableau_is_the_tableau_corpus() {
    let plain = xtask(&["corpus", "list"]);
    let named = xtask(&["corpus", "list", "--source", "tableau"]);
    assert!(plain.status.success(), "{}", text(&plain.stderr));
    assert_eq!(named.status, plain.status);
    assert_eq!(text(&named.stdout), text(&plain.stdout));
    assert_eq!(text(&named.stderr), text(&plain.stderr));

    // It is the Tableau corpus's listing: its heading, and one line for each workbook of
    // `corpus/manifest.toml`.
    let listing = text(&plain.stdout);
    let mut lines = listing.lines();
    let heading: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
    assert_eq!(heading, ["id", "status", "title", "(author)"]);
    let manifest = std::fs::read_to_string(workspace_root().join("corpus/manifest.toml")).unwrap();
    let workbooks = manifest
        .lines()
        .filter(|line| line.trim() == "[[workbook]]")
        .count();
    assert!(workbooks > 0);
    assert_eq!(lines.count(), workbooks);
}

#[test]
fn the_listing_of_another_source_is_not_the_tableau_corpus() {
    for source in rfm_ir::source::sources() {
        if source.id == "tableau" {
            continue;
        }
        let output = xtask(&["corpus", "list", "--source", &source.id]);
        assert!(output.status.success(), "{}", text(&output.stderr));
        let listing = text(&output.stdout);
        let first = listing.lines().next().unwrap();
        // No sample yet, or a listing with the samples' heading.
        assert!(
            first.starts_with(&format!("no samples of `{}`: ", source.id))
                || first.ends_with("kind    title (publisher)"),
            "{}: {first}",
            source.id
        );
    }

    // A name that is no source's, whatever the list holds: longer than any declared id.
    let longest = rfm_ir::source::sources()
        .iter()
        .map(|source| source.id.len());
    let undeclared = "x".repeat(longest.max().unwrap_or(0) + 1);
    let unknown = xtask(&["corpus", "list", "--source", &undeclared]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(unknown.stdout.is_empty());
    assert!(
        text(&unknown.stderr).starts_with(&format!(
            "error: no source `{undeclared}`: the sources are tableau"
        )),
        "{}",
        text(&unknown.stderr)
    );
}

#[test]
fn a_fetch_with_source_tableau_is_the_tableau_corpus() {
    // The Tableau corpus's own refusal of an id it does not list, with and without the name.
    let expected = format!("error: no workbook `{ABSENT}` in the corpus manifest\n");
    for line in [
        &["corpus", "fetch", "--id", ABSENT][..],
        &["corpus", "fetch", "--source", "tableau", "--id", ABSENT],
        &[
            "corpus", "fetch", "--id", ABSENT, "--source", "tableau", "--force",
        ],
    ] {
        let output = xtask(line);
        assert_eq!(output.status.code(), Some(1), "{line:?}");
        assert!(output.stdout.is_empty(), "{line:?}");
        assert_eq!(text(&output.stderr), expected, "{line:?}");
    }

    // Another source's refusal names its own manifest.
    for source in rfm_ir::source::sources() {
        if source.id == "tableau" {
            continue;
        }
        let output = xtask(&["corpus", "fetch", "--source", &source.id, "--id", ABSENT]);
        assert_eq!(output.status.code(), Some(1), "{}", source.id);
        assert_eq!(
            text(&output.stderr),
            format!(
                "error: no sample `{ABSENT}` in corpus/{}/manifest.toml\n",
                source.id
            ),
            "{}",
            source.id
        );
    }
}

/// The sources other than the Tableau corpus's, each with whether its manifest lists a sample.
fn other_sources() -> Vec<(&'static str, bool)> {
    rfm_ir::source::sources()
        .iter()
        .filter(|source| source.id != "tableau")
        .map(|source| {
            let store = rfm_testkit::samples::Store::of(&source.id).unwrap();
            let lists_a_sample = !store.manifest().unwrap().samples.is_empty();
            (source.id.as_str(), lists_a_sample)
        })
        .collect()
}

#[test]
fn the_fetch_of_every_other_source_says_which_has_nothing_and_succeeds() {
    let sources = other_sources();
    // With a sample listed the command downloads it, which a test must not do: the fetch of a
    // source that lists samples is tested on made-up sources, in the command's own tests.
    if sources.iter().any(|(_, lists_a_sample)| *lists_a_sample) {
        return;
    }
    let output = xtask(&["corpus", "fetch", "--other-sources"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(output.stdout.is_empty());
    let said = text(&output.stderr);
    let expected: Vec<String> = sources
        .iter()
        .map(|(id, _)| {
            format!("nothing to fetch: corpus/{id}/manifest.toml lists no sample of `{id}`")
        })
        .collect();
    assert_eq!(said.lines().collect::<Vec<_>>(), expected);
    // Nothing is made for a source with nothing to fetch.
    for (id, _) in &sources {
        let store = rfm_testkit::samples::Store::of(id).unwrap();
        assert!(!store.files_dir().exists(), "{id}");
        assert!(!store.lock_path().exists(), "{id}");
    }
}

#[test]
fn the_fetch_of_every_other_source_takes_no_source_and_no_id() {
    for line in [
        &["corpus", "fetch", "--other-sources", "--source", "tableau"][..],
        &["corpus", "fetch", "--other-sources", "--id", ABSENT],
        &["corpus", "list", "--other-sources"],
    ] {
        let output = xtask(line);
        assert_eq!(output.status.code(), Some(2), "{line:?}");
        assert!(output.stdout.is_empty(), "{line:?}");
    }
}
