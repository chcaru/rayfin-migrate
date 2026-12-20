#![allow(clippy::unwrap_used, reason = "test helpers may panic")]
//! Groups and numeric bins (`expr/groups.rs`): row-level values the derive step writes as
//! columns.
//!
//! `fixtures/groups_bins.twb` holds a group with "Other", a null member and a value two groups
//! list; a group without "Other" (an unlisted value keeps its own); a text group of an integer
//! field without "Other" (its own value as `STR`'s text); a text group of a real field without
//! "Other" (which blocks); a bin of a written size, one of a parameter's size, and a pegged bin
//! (which blocks).

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{DataPlan, QueryPlan};
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/groups_bins.twb");

fn plan_with(deviation: Option<Deviation>) -> DataPlan {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Groups.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(
        &resolution.model,
        &names,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
    )
    .plan
}

fn query<'a>(plan: &'a DataPlan, name: &str) -> &'a QueryPlan {
    let ws = plan
        .worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"));
    ws.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", ws.blockers))
}

/// The derive step's SQL, one line per column.
fn sql(plan: &DataPlan) -> String {
    plan.designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .map(|t| t.sql)
        .collect()
}

fn column<'a>(sql: &'a str, name: &str) -> &'a str {
    sql.lines()
        .find(|l| {
            l.trim_end()
                .trim_end_matches(',')
                .ends_with(&format!("AS `{name}`"))
        })
        .unwrap_or_else(|| panic!("no column {name} in\n{sql}"))
        .trim()
        .trim_end_matches(',')
}

#[test]
fn what_cannot_be_stated_blocks_by_its_construct() {
    let plan = plan_with(None);
    let blocked: Vec<(&str, Vec<&str>)> = plan
        .worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            (
                w.name.as_str(),
                w.blockers.iter().map(|b| b.construct.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        blocked,
        vec![
            // A real's text is Tableau's formatting, which is not stated.
            ("Amount Band Sales", vec!["group"]),
            ("Pegged Bin Sales", vec!["bin"]),
        ]
    );
    assert_eq!(plan.worksheets.len(), 7);
}

#[test]
fn a_group_is_the_first_group_listing_the_value_else_other_else_the_value() {
    let sql = sql(&plan_with(None));
    // N2 is listed by North and by Twice: the first wins. Null is listed by South. The rest
    // is "Other".
    assert_eq!(
        column(&sql, "region"),
        "CAST(CASE WHEN (`area` IN ('N1', 'N2')) THEN 'North' WHEN ((`area` IS NULL) OR (`area` \
         IN ('S1'))) THEN 'South' WHEN (`area` IN ('N2', 'W1')) THEN 'Twice' ELSE 'Other' END AS \
         STRING) AS `region`"
    );
    // Without "Other", an unlisted value keeps its own; an alias renames for display only.
    assert_eq!(
        column(&sql, "area_group"),
        "CAST(CASE WHEN (`area` IN ('E1', 'E2')) THEN 'East' ELSE `area` END AS STRING) AS \
         `area_group`"
    );
    // A text group of integers keeps an unlisted value as its decimal digits.
    assert_eq!(
        column(&sql, "age_band"),
        "CAST(CASE WHEN (`age` IN (18L, 19L, 20L)) THEN 'Young' ELSE CAST(`age` AS STRING) END \
         AS STRING) AS `age_band`"
    );
}

#[test]
fn a_bin_is_its_index_at_the_size_of_the_state_planned() {
    let plan = plan_with(None);
    let sql = sql(&plan);
    assert_eq!(
        column(&sql, "age_bin"),
        "CAST(floor(try_divide(`age`, 5L)) AS BIGINT) AS `age_bin`"
    );
    // A parameter's size gives a column per value of its domain; the query reads the one of
    // the state planned (the parameter's current value, 10).
    assert!(sql.contains("floor(try_divide(`amount`, 5L))"));
    assert!(sql.contains("floor(try_divide(`amount`, 10L))"));
    let dax = rfm_plan::dax::query(query(&plan, "Amount Bin Count")).unwrap();
    assert!(
        dax.contains("'Shop'[Amount (bin) (Bin Size = 10)]"),
        "{dax}"
    );
}

/// The deliberate violations change exactly the columns of their construct.
#[test]
fn the_violations_change_their_columns_only() {
    let right = sql(&plan_with(None));
    let ignored = sql(&plan_with(Some(Deviation::GroupIgnored)));
    // A group read as the value it groups is that column itself: nothing is derived for it.
    assert!(!ignored.contains("`region`"));
    let dax = rfm_plan::dax::query(query(
        &plan_with(Some(Deviation::GroupIgnored)),
        "Region Sales",
    ))
    .unwrap();
    assert!(
        dax.contains("'Shop'[Area]") && !dax.contains("Region"),
        "{dax}"
    );
    assert_eq!(
        column(&ignored, "age_band"),
        "CAST(`age` AS STRING) AS `age_band`"
    );
    assert_eq!(column(&ignored, "age_bin"), column(&right, "age_bin"));

    let up = sql(&plan_with(Some(Deviation::BinRoundsUp)));
    assert_eq!(
        column(&up, "age_bin"),
        "CAST(ceil(try_divide(`age`, 5L)) AS BIGINT) AS `age_bin`"
    );
    assert_eq!(column(&up, "region"), column(&right, "region"));
}

#[test]
fn the_emitted_forms_are_stable() {
    let plan = plan_with(None);
    let mut out = String::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    for w in &plan.worksheets {
        if let Some(query) = &w.query {
            let _ = writeln!(
                out,
                "-- {}\n{}",
                w.name,
                rfm_plan::dax::query(query).unwrap()
            );
        }
    }
    insta::assert_snapshot!("groups_bins", out);
}
