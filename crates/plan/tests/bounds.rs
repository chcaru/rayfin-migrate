#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The rule that blocks a computed dimension (rule P7) whose read columns can have more distinct
//! combinations than its form is measured within the per-query memory limit at
//! (`computedDimensionCombinations`), on `fixtures/params_variants.twb`: its `Computed
//! Dimension` worksheet computes a dimension from `Client` and `Area` in the query. The same bound
//! holds a filter condition computed in the query (rule P9): its `Names Filter` worksheet reads
//! the same two columns.
//!
//! The bound on a query's groups (`groupingMembers`) on the same fixture: `Folded Measure`
//! groups by `Area` alone, unfiltered; `Top N Parameter` keeps the top N areas; `Parameter
//! Filter` groups by `Area` under a filter on another column.

use std::io::Cursor;

use rfm_ir::plan::WorksheetPlan;
use rfm_plan::{GroupingLimits, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/params_variants.twb");
const SHEET: &str = "Computed Dimension";

/// `SHEET` (or `sheet`) planned with staging's counts: `rows` rows in the table, `clients` distinct clients
/// (none when `None`), 5 areas, and nulls in `Area` when `area_nulls`.
fn planned(rows: Option<u64>, clients: Option<u64>, area_nulls: bool) -> WorksheetPlan {
    planned_sheet(SHEET, rows, clients, area_nulls)
}

fn planned_sheet(
    sheet: &str,
    rows: Option<u64>,
    clients: Option<u64>,
    area_nulls: bool,
) -> WorksheetPlan {
    planned_with(
        sheet,
        rows,
        clients,
        Some(5),
        area_nulls,
        &PlanOptions::default(),
    )
}

/// `sheet` planned with `rows` rows, `clients` clients and `areas` areas (10 values in every
/// other column), under `options`.
fn planned_with(
    sheet: &str,
    rows: Option<u64>,
    clients: Option<u64>,
    areas: Option<u64>,
    area_nulls: bool,
    options: &PlanOptions,
) -> WorksheetPlan {
    planned_from(FIXTURE, sheet, rows, clients, areas, area_nulls, options)
}

fn planned_from(
    fixture: &str,
    sheet: &str,
    rows: Option<u64>,
    clients: Option<u64>,
    areas: Option<u64>,
    area_nulls: bool,
    options: &PlanOptions,
) -> WorksheetPlan {
    let xml = fixture.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Params.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    for source in names.sources.values_mut() {
        for table in &mut source.tables {
            table.row_count = rows;
        }
        for field in source.fields.values_mut() {
            field.nullable = field.column == "Area" && area_nulls;
            field.distinct_count = match field.column.as_str() {
                "Client" => clients,
                "Area" => areas,
                _ => Some(10),
            };
        }
    }
    plan(&resolution.model, &names, options)
        .plan
        .worksheets
        .into_iter()
        .find(|w| w.name == sheet)
        .unwrap()
}

fn blockers(w: &WorksheetPlan) -> Vec<&str> {
    w.blockers.iter().map(|b| b.construct.as_str()).collect()
}

#[test]
fn a_computed_dimension_blocks_when_its_reads_can_have_more_combinations_than_measured() {
    // 200,000 clients by 5 areas: 1,000,000 combinations, the limit.
    let fits = planned(Some(100_000_000), Some(200_000), false);
    assert!(fits.query.is_some(), "{:?}", fits.blockers);
    let over = planned(Some(100_000_000), Some(200_001), false);
    assert_eq!(blockers(&over), vec!["computedDimensionCombinations"]);
    let message = &over.blockers[0].message;
    assert!(
        message.contains("up to 1000005") && message.contains("up to 1000000"),
        "{message}"
    );
    // A null is a value of its own.
    assert_eq!(
        blockers(&planned(Some(100_000_000), Some(200_000), true)),
        vec!["computedDimensionCombinations"]
    );
}

#[test]
fn the_tables_rows_bound_the_combinations() {
    assert!(
        planned(Some(1_000_000), Some(10_000_000), false)
            .query
            .is_some()
    );
    assert_eq!(
        blockers(&planned(Some(1_000_001), Some(10_000_000), false)),
        vec!["computedDimensionCombinations"]
    );
}

#[test]
fn without_staging_counts_nothing_is_known_and_nothing_is_blocked() {
    assert!(planned(Some(100_000_000), None, false).query.is_some());
    assert!(planned(None, None, false).query.is_some());
}

#[test]
fn a_computed_filter_condition_blocks_past_the_same_bound() {
    let sheet = "Names Filter";
    let fits = planned_sheet(sheet, Some(100_000_000), Some(200_000), false);
    assert!(fits.query.is_some(), "{:?}", fits.blockers);
    let over = planned_sheet(sheet, Some(100_000_000), Some(200_001), false);
    assert_eq!(blockers(&over), vec!["computedDimensionCombinations"]);
    assert!(
        over.blockers[0]
            .message
            .starts_with("a computed filter condition is evaluated over"),
        "{:?}",
        over.blockers
    );
    assert!(
        planned_sheet(sheet, Some(1_000_000), Some(10_000_000), false)
            .query
            .is_some()
    );
}

fn warnings(w: &WorksheetPlan) -> Vec<&str> {
    w.warnings.iter().map(|b| b.construct.as_str()).collect()
}

/// `sheet` planned with 100M rows and `areas` areas, under the measured limits.
fn by_areas(sheet: &str, areas: Option<u64>) -> WorksheetPlan {
    planned_with(
        sheet,
        Some(100_000_000),
        Some(10),
        areas,
        false,
        &PlanOptions::default(),
    )
}

#[test]
fn a_grouping_over_the_budget_warns_and_stays_planned() {
    let within = by_areas("Folded Measure", Some(100_000));
    assert!(within.query.is_some() && within.warnings.is_empty());
    let over = by_areas("Folded Measure", Some(100_001));
    assert!(over.query.is_some(), "{:?}", over.blockers);
    assert_eq!(warnings(&over), vec!["groupingMembers"]);
    assert_eq!(over.warnings[0].code.as_str(), "PLN0505");
    let message = &over.warnings[0].message;
    assert!(
        message.starts_with("the view groups by Area: up to 100001 groups")
            && message.contains("the 100000 the capacity"),
        "{message}"
    );
}

#[test]
fn a_grouping_by_as_many_members_as_measured_to_fail_is_refused() {
    let answers = by_areas("Folded Measure", Some(9_999_999));
    assert!(answers.query.is_some(), "{:?}", answers.blockers);
    assert_eq!(warnings(&answers), vec!["groupingMembers"]);
    let refused = by_areas("Folded Measure", Some(10_000_000));
    assert!(refused.query.is_none() && refused.warnings.is_empty());
    assert_eq!(blockers(&refused), vec!["groupingMembers"]);
    let message = &refused.blockers[0].message;
    assert!(
        message.contains("at least 10000000 groups") && message.contains("10000000 or more"),
        "{message}"
    );
}

#[test]
fn the_rows_bound_the_groups_and_without_counts_nothing_is_known() {
    let few_rows = planned_with(
        "Folded Measure",
        Some(100_000),
        Some(10),
        Some(10_000_000),
        false,
        &PlanOptions::default(),
    );
    assert!(few_rows.query.is_some() && few_rows.warnings.is_empty());
    let uncounted = by_areas("Folded Measure", None);
    assert!(uncounted.query.is_some() && uncounted.warnings.is_empty());
}

#[test]
fn a_filter_on_the_rows_keeps_the_refusal_off_but_not_the_warning() {
    // Under a filter, how many areas are left is not known: at most every one.
    let filtered = by_areas("Parameter Filter", Some(10_000_000));
    assert!(filtered.query.is_some(), "{:?}", filtered.blockers);
    assert_eq!(warnings(&filtered), vec!["groupingMembers"]);
}

#[test]
fn a_top_n_filter_ranks_every_member_of_its_column() {
    // The view keeps N areas, but the ranking groups by all of them.
    let ranked = by_areas("Top N Parameter", Some(200_000));
    assert!(ranked.query.is_some(), "{:?}", ranked.blockers);
    assert_eq!(warnings(&ranked), vec!["groupingMembers"]);
    assert!(
        ranked.warnings[0]
            .message
            .starts_with("a top-N filter's ranking groups by Area: up to 200000"),
        "{:?}",
        ranked.warnings
    );
    assert!(ranked.warnings[0].node.is_some());
    assert_eq!(
        blockers(&by_areas("Top N Parameter", Some(10_000_000))),
        vec!["groupingMembers"]
    );
}

#[test]
fn the_limits_are_the_capacitys() {
    let small = PlanOptions {
        grouping: GroupingLimits { warn: 4, refuse: 6 },
        ..PlanOptions::default()
    };
    let at = |areas| {
        planned_with(
            "Folded Measure",
            Some(1_000),
            Some(10),
            Some(areas),
            false,
            &small,
        )
    };
    assert!(at(4).warnings.is_empty());
    assert_eq!(warnings(&at(5)), vec!["groupingMembers"]);
    assert_eq!(blockers(&at(6)), vec!["groupingMembers"]);
}

#[test]
fn a_grouping_with_an_uncounted_column_warns_from_its_counted_one() {
    // `Overlapping Grain` (`fixtures/lod_variants.twb`) groups by Area and Line; with no count
    // for Line, at most is unknown and at least is Area's members.
    let xml = include_str!("fixtures/lod_variants.twb").replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Lod.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    for source in names.sources.values_mut() {
        for table in &mut source.tables {
            table.row_count = Some(100_000_000);
        }
        for field in source.fields.values_mut() {
            field.nullable = false;
            field.distinct_count = match field.column.as_str() {
                "Area" => Some(200_000),
                "Line" => None,
                _ => Some(10),
            };
        }
    }
    let sheet = plan(&resolution.model, &names, &PlanOptions::default())
        .plan
        .worksheets
        .into_iter()
        .find(|w| w.name == "Overlapping Grain")
        .unwrap();
    assert!(sheet.query.is_some(), "{:?}", sheet.blockers);
    assert_eq!(warnings(&sheet), vec!["groupingMembers"]);
    let message = &sheet.warnings[0].message;
    assert!(
        message.starts_with("the view groups by Area, Line: at least 200000 groups here"),
        "{message}"
    );
}

/// The fixture with a constant dimension, `"All " + [Breakdown]`, on `sheet`'s rows before Area.
fn with_constant_dimension(sheet: &str) -> String {
    let xml = FIXTURE.replace("\r\n", "\n");
    let start = xml.find(&format!("<worksheet name='{sheet}'>")).unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let worksheet = xml[start..end]
        .replacen(
            "<column-instance column='[Area]'",
            "<column caption='Label' datatype='string' name='[Calc_Label]' role='dimension' \
             type='nominal'>\n<calculation class='tableau' formula='&quot;All &quot; + \
             [Parameters].[Parameter 2]' />\n</column>\n<column-instance column='[Calc_Label]' \
             derivation='None' name='[none:Calc_Label:nk]' pivot='key' type='nominal' />\n\
             <column-instance column='[Area]'",
            1,
        )
        .replacen(
            "<rows>[federated.shop].[none:Area:nk]</rows>",
            "<rows>([federated.shop].[none:Calc_Label:nk] / [federated.shop].[none:Area:nk])</rows>",
            1,
        )
        .replacen(
            "<datasource-dependencies datasource='Parameters'>",
            "<datasource-dependencies datasource='Parameters'>\n<column caption='Breakdown' \
             datatype='string' name='[Parameter 2]' param-domain-type='list' role='measure' \
             type='nominal' value='&quot;Channel&quot;'>\n<calculation class='tableau' \
             formula='&quot;Channel&quot;' />\n</column>",
            1,
        );
    format!("{}{worksheet}{}", &xml[..start], &xml[end..])
}

#[test]
fn a_constant_dimension_has_one_member() {
    // Under a filter only "at most" bounds the grouping, and it needs a count for every column:
    // the constant's is one, whatever it reads of the parameters.
    let xml = with_constant_dimension("Parameter Filter");
    let at = |areas| {
        planned_from(
            &xml,
            "Parameter Filter",
            Some(100_000_000),
            Some(10),
            Some(areas),
            false,
            &PlanOptions::default(),
        )
    };
    let over = at(10_000_000);
    assert!(over.query.is_some(), "{:?}", over.blockers);
    assert_eq!(over.query.as_ref().unwrap().group_by.len(), 2);
    assert_eq!(warnings(&over), vec!["groupingMembers"]);
    let message = &over.warnings[0].message;
    assert!(
        message.starts_with("the view groups by ") && message.contains(": up to 10000000 groups"),
        "{message}"
    );
    assert!(at(100_000).warnings.is_empty());
}
