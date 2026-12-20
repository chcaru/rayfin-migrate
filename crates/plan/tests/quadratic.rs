#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The rule that blocks a table calculation whose direct form grows with the square of its
//! partition's rows (`tableCalcQuadraticWindow`), on a variant of `fixtures/view_table_calcs.twb`:
//! its `Moving Sum Down` worksheet runs along the exact sale date, a copied column that staging
//! counts, with the window's formula replaced.

use std::io::Cursor;

use rfm_ir::plan::WorksheetPlan;
use rfm_plan::{NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const TABLE_CALCS: &str = include_str!("fixtures/view_table_calcs.twb");
const SHEET: &str = "Moving Sum Down";

/// `SHEET` with the window `formula`, along the exact date, planned with staging's counts:
/// `rows` rows in the table and `dates` distinct dates.
fn planned(formula: &str, rows: Option<u64>, dates: Option<u64>) -> WorksheetPlan {
    let xml = TABLE_CALCS.replace("\r\n", "\n");
    let start = xml.find("<worksheet name='Moving Sum Down'>").unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let sheet = xml[start..end]
        .replace(
            "derivation='Year' name='[yr:Sold On:ok]'",
            "derivation='None' name='[none:Sold On:ok]'",
        )
        .replace(
            "[federated.shop].[yr:Sold On:ok]",
            "[federated.shop].[none:Sold On:ok]",
        );
    let xml = format!("{}{sheet}{}", &xml[..start], &xml[end..])
        .replace("WINDOW_SUM(SUM([Amount]), -2, 0)", formula);
    let raw = read(Cursor::new(xml.as_bytes()), "Calcs.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    for source in names.sources.values_mut() {
        for table in &mut source.tables {
            table.row_count = rows;
        }
        for field in source.fields.values_mut() {
            field.nullable = false;
            field.distinct_count = if field.column == "Sold On" {
                dates
            } else {
                Some(5)
            };
        }
    }
    let planning = plan(&resolution.model, &names, &PlanOptions::default());
    planning
        .plan
        .worksheets
        .into_iter()
        .find(|w| w.name == SHEET)
        .unwrap()
}

fn blockers(w: &WorksheetPlan) -> Vec<&str> {
    w.blockers.iter().map(|b| b.construct.as_str()).collect()
}

#[test]
fn a_running_median_blocks_when_a_partition_can_hold_more_rows_than_it_is_measured_at() {
    let median = "WINDOW_MEDIAN(SUM([Amount]), FIRST(), 0)";
    let fits = planned(median, Some(1_000_000), Some(2_000));
    assert!(fits.query.is_some(), "{:?}", fits.blockers);
    let over = planned(median, Some(1_000_000), Some(2_001));
    assert_eq!(blockers(&over), vec!["tableCalcQuadraticWindow"]);
    let message = &over.blockers[0].message;
    assert!(message.contains("up to 2001 rows") && message.contains("up to 2000"));
    // The table's rows bound a partition too.
    assert!(planned(median, Some(2_000), Some(50_000)).query.is_some());
}

#[test]
fn a_window_to_an_offset_end_has_the_aggregate_limit() {
    let lagged = "WINDOW_SUM(SUM([Amount]), FIRST(), -1)";
    assert!(
        planned(lagged, Some(1_000_000), Some(5_000))
            .query
            .is_some()
    );
    assert_eq!(
        blockers(&planned(lagged, Some(1_000_000), Some(5_001))),
        vec!["tableCalcQuadraticWindow"]
    );
    let deviation = "WINDOW_STDEV(SUM([Amount]), FIRST(), 0)";
    assert!(
        planned(deviation, Some(1_000_000), Some(1_000))
            .query
            .is_some()
    );
    assert_eq!(
        blockers(&planned(deviation, Some(1_000_000), Some(1_001))),
        vec!["tableCalcQuadraticWindow"]
    );
}

#[test]
fn the_blocked_form_a_moving_window_and_an_unknown_count_never_block() {
    // Far past every window's limit, and under the grouping bound's refusal (`groupingMembers`).
    let many = Some(5_000_000);
    // A running sum over a grain its order covers is written in blocks.
    let running = planned("WINDOW_SUM(SUM([Amount]), FIRST(), 0)", many, many);
    assert!(running.query.is_some(), "{:?}", running.blockers);
    // A moving window's frame does not grow with the partition.
    assert!(
        planned("WINDOW_SUM(SUM([Amount]), -2, 0)", many, many)
            .query
            .is_some()
    );
    // Without staging's counts there is no bound, and nothing is guessed.
    let median = "WINDOW_MEDIAN(SUM([Amount]), FIRST(), 0)";
    assert!(planned(median, None, None).query.is_some());
}
