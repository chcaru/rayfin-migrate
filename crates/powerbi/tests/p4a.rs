//! Whole-file checks against expected records written from the fixtures and the documented rules,
//! not from the producer's output.

use std::path::Path;

use rfm_powerbi::{Entry, produce};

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
fn element_formats_and_log_scales_match_the_expected_record() {
    assert_record("p4a_formats", include_str!("expected/p4a/p4a_formats.json"));
}

#[test]
fn saved_axes_and_scaled_column_count_match_the_expected_record() {
    assert_record("p4a_axes", include_str!("expected/p4a/p4a_axes.json"));
}
