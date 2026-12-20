#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/lod_variants.twb`) that varies what a real
//! level-of-detail sample holds fixed: the expression's grain against the view's (equal,
//! finer, coarser, overlapping), FIXED with and without a dimension filter on a fixed
//! dimension and under a context filter, INCLUDE and EXCLUDE under filters on included,
//! excluded and unrelated dimensions, a FIXED value used as a dimension, and a view whose
//! only measure is null for some groups.
//!
//! The plans, the derive SQL and each DAX query are snapshot-tested; the assertions name the
//! rule each worksheet exercises.

use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::calc::LodKind;
use rfm_ir::plan::{
    DataPlan, ExistenceRule, LodRealization, QueryPlan, ResultSource, WorksheetPlan,
};
use rfm_plan::{NameMap, PlanOptions, Planning, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/lod_variants.twb");

fn planning() -> &'static Planning {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    PLANNING.get_or_init(|| {
        let xml = FIXTURE.replace("\r\n", "\n");
        let raw = read(
            Cursor::new(xml.as_bytes()),
            "Variants.twb",
            &Limits::default(),
        )
        .unwrap();
        let workbook = extract(&raw).unwrap().workbook;
        let resolution = rfm_resolve::resolve(&workbook);
        let names = NameMap::synthetic(&workbook);
        plan(&resolution.model, &names, &PlanOptions::default())
    })
}

fn data_plan() -> &'static DataPlan {
    &planning().plan
}

fn sheet(name: &str) -> &'static WorksheetPlan {
    data_plan()
        .worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn query(name: &str) -> &'static QueryPlan {
    sheet(name)
        .query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", sheet(name).blockers))
}

fn dax(name: &str) -> String {
    rfm_plan::dax::query(query(name)).unwrap()
}

fn sql() -> String {
    let mut out = String::new();
    for design in &data_plan().designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    out
}

#[test]
fn every_variant_is_planned() {
    let blocked: Vec<(&str, Vec<&str>)> = data_plan()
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
    assert!(blocked.is_empty(), "{blocked:?}");
    assert_eq!(data_plan().worksheets.len(), 14);
}

#[test]
fn a_source_with_several_tables_reports_what_else_blocks_each_worksheet() {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Variants.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    for binding in names.sources.values_mut() {
        let mut second = binding.tables[0].clone();
        second.relation.push_str(" 2");
        second.delta_table.push_str("_2");
        binding.tables.push(second);
    }
    let planning = plan(&resolution.model, &names, &PlanOptions::default());
    // Nothing is planned: the model holds only the columns kept for finishing the worksheets.
    assert!(
        planning
            .plan
            .designs
            .iter()
            .flat_map(|d| &d.tables)
            .flat_map(|t| &t.columns)
            .all(|c| c.finishing)
    );
    for w in &planning.plan.worksheets {
        let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
        assert!(w.query.is_none(), "{}", w.name);
        assert_eq!(constructs, ["multipleTables"], "{}", w.name);
    }
}

#[test]
fn a_dimension_that_shows_missing_values_blocks() {
    // Tableau adds a row for every value in the range of such a dimension, data or not.
    let rows = "<rows>[federated.shop].[none:Area:nk]</rows>";
    let xml = FIXTURE.replace("\r\n", "\n").replace(
        rows,
        &format!(
            "<show-full-range><column>[federated.shop].[Area]</column></show-full-range>{rows}"
        ),
    );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Variants.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let planning = plan(&resolution.model, &names, &PlanOptions::default());
    let full_range = |w: &WorksheetPlan| w.blockers.iter().any(|b| b.construct == "showFullRange");
    let blocked: Vec<&str> = planning
        .plan
        .worksheets
        .iter()
        .filter(|w| full_range(w))
        .map(|w| w.name.as_str())
        .collect();
    assert_eq!(blocked.len(), 6, "{blocked:?}");
    for w in &planning.plan.worksheets {
        assert_eq!(
            w.query.is_some(),
            !full_range(w) && sheet(&w.name).query.is_some(),
            "{}",
            w.name
        );
    }
}
#[test]
fn fixed_values_are_columns_partitioned_by_their_dimensions_whatever_the_view() {
    for name in [
        "Equal Grain",
        "Finer Grain",
        "Coarser Grain",
        "Overlapping Grain",
        "Fixed Without Filter",
        "Fixed Filter On Fixed Dimension",
    ] {
        let q = query(name);
        assert_eq!(q.lods.len(), 1, "{name}");
        let lod = &q.lods[0];
        assert_eq!(lod.kind, LodKind::Fixed, "{name}");
        assert!(
            matches!(lod.realization, LodRealization::Column { .. }),
            "{name}: a static FIXED value is a physical column"
        );
    }
    let sql = sql();
    assert!(sql.contains("OVER (PARTITION BY `area`)"), "{sql}");
    assert!(sql.contains("OVER (PARTITION BY `client`)"), "{sql}");
    assert!(
        sql.contains("OVER (PARTITION BY `area`, `channel`)"),
        "{sql}"
    );
}

#[test]
fn a_fixed_value_is_combined_with_the_view_at_the_combined_grain() {
    // Equal or coarser: one value per view cell, read directly.
    assert!(query("Equal Grain").lods[0].iterate.is_empty());
    assert!(query("Coarser Grain").lods[0].iterate.is_empty());
    // Finer: one value per client within the cell, then the view's aggregate.
    let finer = &query("Finer Grain").lods[0];
    assert_eq!(finer.iterate.len(), 1);
    assert!(dax("Finer Grain").contains("AVERAGEX(SUMMARIZE("));
    // Overlapping: the expression's dimensions not in the view are iterated.
    let overlap = &query("Overlapping Grain").lods[0];
    assert_eq!(overlap.iterate.len(), 1);
    assert_eq!(overlap.dimensions.len(), 2);
}

#[test]
fn a_dimension_filter_does_not_change_a_fixed_value_but_still_filters_the_view() {
    let without = query("Fixed Without Filter");
    let with = query("Fixed Filter On Fixed Dimension");
    assert_eq!(without.lods, with.lods);
    assert!(without.filters.is_empty());
    assert_eq!(with.filters.len(), 1);
}

#[test]
fn a_fixed_value_under_a_context_filter_is_computed_by_the_query() {
    // A context filter is applied before a FIXED value, so the value is not a column: the
    // query computes it per value of its dimension, under the context filter, without the
    // view's other dimensions (rule L5), then sums it over the cell's values of that dimension.
    let lod = &query("Fixed Context Filter").lods[0];
    assert!(
        matches!(lod.realization, LodRealization::Query { .. }),
        "{lod:?}"
    );
    let dax = dax("Fixed Context Filter");
    assert!(dax.contains("REMOVEFILTERS('Shop'[Channel])"), "{dax}");
    assert!(
        dax.contains("SUMX(SUMMARIZE('Shop', 'Shop'[Area]), [Fixed Area (lod)])"),
        "{dax}"
    );
}

#[test]
fn include_is_evaluated_per_included_member_under_every_dimension_filter() {
    for name in ["Include Filter On Included", "Include Filter On Unrelated"] {
        let q = query(name);
        let lod = &q.lods[0];
        assert_eq!(lod.kind, LodKind::Include);
        let LodRealization::Query {
            remove, reapply, ..
        } = &lod.realization
        else {
            panic!("{name}: INCLUDE is computed in the query");
        };
        assert!(remove.is_empty() && reapply.is_empty(), "{name}");
        assert_eq!(lod.iterate.len(), 1, "{name}");
        assert_eq!(
            q.filters.len(),
            1,
            "{name}: the filter applies to the INCLUDE too"
        );
    }
}

#[test]
fn exclude_removes_grouping_but_keeps_filtering() {
    // The excluded dimension is in the view and filtered: its grouping is removed and its
    // filter applied again.
    let q = query("Exclude Filter On Excluded");
    let LodRealization::Query {
        remove, reapply, ..
    } = &q.lods[0].realization
    else {
        panic!("EXCLUDE is computed in the query");
    };
    assert_eq!(remove.len(), 1);
    assert_eq!(reapply, &vec![q.filters[0].filter.clone()]);
    let text = dax("Exclude Filter On Excluded");
    assert!(text.contains("REMOVEFILTERS("), "{text}");
    assert!(
        text.contains("TREATAS({\"Retail\", \"Wholesale\"}"),
        "{text}"
    );

    // A filter on an unrelated dimension stays in the context: nothing to apply again.
    let q = query("Exclude Filter On Unrelated");
    let LodRealization::Query {
        remove, reapply, ..
    } = &q.lods[0].realization
    else {
        panic!("EXCLUDE is computed in the query");
    };
    assert_eq!(remove.len(), 1);
    assert!(reapply.is_empty());

    // An excluded dimension absent from the view removes nothing.
    let q = query("Exclude Absent Dimension");
    let LodRealization::Query { remove, .. } = &q.lods[0].realization else {
        panic!("EXCLUDE is computed in the query");
    };
    assert!(remove.is_empty());
}

#[test]
fn a_fixed_value_used_as_a_dimension_is_a_derived_column_that_can_be_filtered() {
    let q = query("Fixed Date Dimension");
    assert_eq!(q.group_by.len(), 1);
    assert_eq!(q.filters.len(), 1);
    assert_eq!(q.filters[0].column, q.group_by[0]);
    assert!(sql().contains("year(min(`sold_on`) OVER (PARTITION BY `client`))"));
}

#[test]
fn groups_exist_by_rows_not_by_measures() {
    for w in &data_plan().worksheets {
        if let Some(q) = &w.query {
            assert_eq!(q.row_existence.rule, ExistenceRule::Rows, "{}", w.name);
        }
    }
    let q = query("Null Only Measure");
    assert!(
        q.result
            .iter()
            .any(|c| matches!(c.source, ResultSource::Measure { .. }))
    );
    let text = dax("Null Only Measure");
    assert!(text.contains("\"@rows\", COUNTROWS("), "{text}");
    assert!(
        !text.contains("\"@rows\", [@rows]"),
        "the helper is dropped at the end"
    );
}

#[test]
fn plans_sql_and_queries_are_stable() {
    insta::assert_json_snapshot!("variants_plan", data_plan());
    insta::assert_snapshot!("variants_sql", sql());
    let mut queries = String::new();
    for w in &data_plan().worksheets {
        let _ = writeln!(queries, "-- {}", w.name);
        match &w.query {
            Some(q) => queries.push_str(&rfm_plan::dax::query(q).unwrap()),
            None => {
                for b in &w.blockers {
                    let _ = writeln!(queries, "-- blocked: {} {}", b.code.as_str(), b.construct);
                }
            }
        }
        queries.push('\n');
    }
    insta::assert_snapshot!("variants_dax", queries);
}
