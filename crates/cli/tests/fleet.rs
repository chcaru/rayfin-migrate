//! The pattern index over the sample corpus (architecture section 11, experiment E12). Asserts
//! counts only: nothing derived from a corpus workbook is written to any committed file.
//!
//! The counts are those of fingerprint scheme 2, reported in `docs/spikes/reuse-loop.md` next to
//! scheme 1's and E12's; a change in them is a change of the fingerprint scheme or of what the
//! planner sees, and should be deliberate.

#![allow(clippy::unwrap_used, reason = "test helpers may panic")]

use std::collections::BTreeMap;

use rfm_ir::catalog::PatternKind;
use rfm_ir::gates::ToolIdentity;
use rfm_run::index::{self, Contribution, PatternIndex};

#[test]
fn the_corpus_index_counts_and_does_not_depend_on_order() {
    let workbooks = rfm_testkit::corpus::all();
    if workbooks.len() < rfm_testkit::corpus::manifest().workbooks.len() {
        // `all` has written the skip line naming the missing workbooks.
        return;
    }
    let tool = ToolIdentity {
        version: "0".to_owned(),
        commit: "0".to_owned(),
    };
    let mut contributions: Vec<(String, Contribution)> = workbooks
        .iter()
        .map(|(id, path)| {
            let entry = index::profile(path, tool.clone()).unwrap();
            let text = entry.to_yaml().unwrap();
            (id.clone(), Contribution::of(&text))
        })
        .collect();
    assert!(contributions.iter().all(|(_, c)| c.skipped.is_none()));

    let together = PatternIndex::of(contributions.iter().map(|(_, c)| c));
    contributions.reverse();
    let mut one_by_one = PatternIndex::default();
    for (_, contribution) in &contributions {
        one_by_one.add(contribution);
    }
    assert_eq!(one_by_one, together);

    let backlog = index::backlog(&together, &BTreeMap::new());
    let count = |kind| {
        let s = &backlog.summary[&kind];
        (s.items, s.distinct, s.shared, s.cross_app)
    };
    // Four worksheets published only as tabs of their own are shown, and so profiled, since the app
    // draws such tabs (116 and 108 over the seven; 112 and 104 before).
    assert_eq!(count(PatternKind::Structural), (116, 80, 57, 0));
    assert_eq!(count(PatternKind::Coarse), (116, 47, 94, 8));
    assert_eq!(count(PatternKind::Calc), (231, 123, 142, 5));
    assert_eq!(backlog.candidates.len(), 112);

    // E12's set: the seven samples that had a capture then.
    let seven = PatternIndex::of(
        contributions
            .iter()
            .filter(|(id, _)| id != "twoeras")
            .map(|(_, c)| c),
    );
    let backlog = index::backlog(&seven, &BTreeMap::new());
    let distinct = |kind| {
        let s = &backlog.summary[&kind];
        (s.items, s.distinct)
    };
    assert_eq!(distinct(PatternKind::Structural), (108, 73));
    assert_eq!(distinct(PatternKind::Coarse), (108, 44));
    assert_eq!(distinct(PatternKind::Calc), (218, 112));
}
