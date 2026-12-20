//! Offline checks for the fetched Power BI corpus.

#![allow(
    clippy::expect_used,
    reason = "a corpus setup error fails the test with no sample paths or content"
)]

use std::{fs, path::Path};

use rfm_ir::{DiagnosticCode, coverage::Counts};
use rfm_powerbi::{Entry, codes, open_inventory};
use rfm_testkit::samples;

const REFUSALS: &[DiagnosticCode] = &[
    codes::PART_UNAVAILABLE,
    codes::UNSUPPORTED_VERSION,
    codes::READ_LIMIT,
    codes::LEGACY_LAYOUT,
    codes::UNSUPPORTED_LAYOUT,
    codes::UNSAFE_PATH,
    codes::DUPLICATE_IDENTITY,
    codes::INVALID_VALUE,
    codes::MALFORMED_JSON,
    codes::DANGLING_REFERENCE,
    codes::CYCLIC_GROUP,
];

// Opened and read reports, pages (read, not read), visuals read, bookmarks (read, not read),
// and projects refused overall and by revision.
type SampleCounts = (usize, usize, (u64, u64), u64, (u64, u64), usize, usize);
const EXPECTED: &[(&str, SampleCounts)] = &[
    ("agentic-mcp", (3, 3, (4, 0), 6, (0, 0), 0, 0)),
    ("deneb", (15, 15, (44, 0), 59, (0, 0), 8, 7)),
    ("fabric-cli-gha", (1, 1, (2, 0), 6, (0, 0), 0, 0)),
    ("oeai", (1, 1, (6, 1), 74, (0, 5), 0, 0)),
    ("pbinextstep", (1, 1, (3, 2), 36, (0, 2), 0, 0)),
    ("ripbi", (9, 9, (19, 15), 362, (0, 19), 0, 0)),
];

#[derive(Default)]
struct Totals {
    opened: usize,
    reports_read: usize,
    pages_read: u64,
    pages_not_read: u64,
    visuals_read: u64,
    bookmarks_read: u64,
    bookmarks_not_read: u64,
    refused: usize,
    by_version: usize,
}

fn check_counts(kind: &str, counts: Counts) {
    // Generic coverage is already included in the consumed count.
    assert!(counts.generic <= counts.consumed, "{kind}: {counts:?}");
    let typed = counts.consumed - counts.generic;
    assert_eq!(
        counts.total,
        typed + counts.generic + counts.ignored + counts.unhandled,
        "{kind}: {counts:?}"
    );
}

fn inspect_projects(dir: &Path, totals: &mut Totals) {
    for item in fs::read_dir(dir).expect("cannot read a sample directory") {
        let item = item.expect("cannot read a sample directory entry");
        let kind = item.file_type().expect("cannot read a sample entry type");
        let path = item.path();
        if kind.is_dir() {
            inspect_projects(&path, totals);
        } else if kind.is_file() {
            let shortcut = item.file_name();
            if !shortcut.as_encoded_bytes().ends_with(b".pbip") {
                continue;
            }
            let shortcut = shortcut
                .to_str()
                .expect("a sample shortcut name is not UTF-8");
            match open_inventory(dir, Entry::Shortcut(shortcut)) {
                Ok(inventory) => {
                    check_counts("parts", inventory.coverage.parts);
                    check_counts("JSON", inventory.coverage.json);
                    totals.opened += 1;
                    totals.reports_read += usize::from(inventory.report_status.read);
                    totals.pages_read += inventory.counts.pages;
                    totals.pages_not_read += inventory.pages.len() as u64 - inventory.counts.pages;
                    totals.visuals_read += inventory.counts.visuals;
                    totals.bookmarks_read += inventory.counts.bookmarks;
                    totals.bookmarks_not_read +=
                        inventory.bookmarks.len() as u64 - inventory.counts.bookmarks;
                }
                Err(error) => {
                    let code = error.code();
                    assert!(REFUSALS.contains(&code), "unexpected refusal code: {code}");
                    totals.refused += 1;
                    totals.by_version += usize::from(code == codes::UNSUPPORTED_VERSION);
                }
            }
        }
    }
}

#[test]
fn every_public_project_opens_or_has_a_named_refusal() {
    let samples = samples::all("power-bi");
    if samples.is_empty() {
        return;
    }
    let mut totals = Totals::default();
    for (id, dir) in &samples {
        let expected = EXPECTED
            .iter()
            .find_map(|&(name, counts)| (id == name).then_some(counts))
            .expect("a sample has no pinned inventory counts");
        let mut sample = Totals::default();
        inspect_projects(dir, &mut sample);
        assert_eq!(
            (
                sample.opened,
                sample.reports_read,
                (sample.pages_read, sample.pages_not_read),
                sample.visuals_read,
                (sample.bookmarks_read, sample.bookmarks_not_read),
                sample.refused,
                sample.by_version
            ),
            expected,
            "{id}: opened, reports read, pages (read, not read), visuals read, bookmarks (read, not read), refused, refused by revision"
        );
        totals.opened += sample.opened;
        totals.reports_read += sample.reports_read;
        totals.pages_read += sample.pages_read;
        totals.pages_not_read += sample.pages_not_read;
        totals.visuals_read += sample.visuals_read;
        totals.bookmarks_read += sample.bookmarks_read;
        totals.bookmarks_not_read += sample.bookmarks_not_read;
        totals.refused += sample.refused;
        totals.by_version += sample.by_version;
    }
    eprintln!(
        "Power BI samples: {} projects; {} opened; {} reports read; {} of {} pages read; {} visuals read; {} of {} bookmarks read; {} refused ({} by revision)",
        totals.opened + totals.refused,
        totals.opened,
        totals.reports_read,
        totals.pages_read,
        totals.pages_read + totals.pages_not_read,
        totals.visuals_read,
        totals.bookmarks_read,
        totals.bookmarks_read + totals.bookmarks_not_read,
        totals.refused,
        totals.by_version,
    );
}
