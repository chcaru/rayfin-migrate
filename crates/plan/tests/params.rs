#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/params_variants.twb`) that varies how a
//! parameter is used: as a literal inside an aggregate, selecting a field, inside a row-level
//! dimension and a row-level value aggregated (list, open and large domains), in a filter's
//! condition (decided by the state, constant true, constant false), as a date part, as a top N
//! count, inside a FIXED expression, two parameters in one expression, a measure folded to one
//! branch, a string parameter whose caption and value are hostile text, and conditions on a
//! parameter inside a measure's aggregate (equal, offset, open, real, hostile, two parameters,
//! and the arguments that are not of that form), and dimensions computed in the query over an
//! open or large domain (one, two, with a filter, with a level-of-detail value), and
//! parameters shown on the view (on a shelf, and on the marks card with a hostile value), a
//! condition compared with `TRUE` (in an aggregate and in a filter), filter conditions over an
//! open domain computed in the query (two columns, and a hostile value), member filters on a
//! value over an open domain computed in the query (excluded members, a context filter, a
//! condition kept where it is false), an
//! aggregate of a level-of-detail value a parameter picks (at the value's grain), and
//! the query modules over every state: one text, values of a list merged, an open domain cut
//! by two dependent comparisons, a column per value, and the three ways a module blocks.
//!
//! The rules are those of `docs/spikes/parameters.md` (P1 to P9, and the modules); each
//! assertion names the rule. The plans, the derive SQL and each DAX query are snapshot-tested.

use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    CompareOutcome, DataPlan, FilterPredicate, InputTest, InputValue, Literal, LodRealization,
    ModuleStatus, ParameterDomain, ParameterEffect, ParameterEffectKind, ParameterSite, PlanInput,
    QueryModule, QueryPlan, QueryVariant, ResultSource, TemplateSegment, WorksheetPlan,
};
use rfm_ir::semantic::SemanticModel;
use rfm_plan::template::{self, Rendering, State};
use rfm_plan::{Deviation, Experiments, NameMap, PlanOptions, Planning, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/params_variants.twb");

/// The fixture's semantic model and staged names.
fn fixture() -> &'static (SemanticModel, NameMap) {
    static FIXTURE_MODEL: OnceLock<(SemanticModel, NameMap)> = OnceLock::new();
    FIXTURE_MODEL.get_or_init(|| {
        let xml = FIXTURE.replace("\r\n", "\n");
        let raw = read(
            Cursor::new(xml.as_bytes()),
            "Params.twb",
            &Limits::default(),
        )
        .unwrap();
        let workbook = extract(&raw).unwrap().workbook;
        let resolution = rfm_resolve::resolve(&workbook);
        (resolution.model, NameMap::synthetic(&workbook))
    })
}

fn plan_with(deviation: Option<Deviation>) -> Planning {
    let (model, names) = fixture();
    plan(
        model,
        names,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
    )
}

fn data_plan() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING.get_or_init(|| plan_with(None)).plan
}

fn sheet_in<'a>(plan: &'a DataPlan, name: &str) -> &'a WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn sheet(name: &str) -> &'static WorksheetPlan {
    sheet_in(data_plan(), name)
}

fn query_in<'a>(plan: &'a DataPlan, name: &str) -> &'a QueryPlan {
    let w = sheet_in(plan, name);
    w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
}

fn query(name: &str) -> &'static QueryPlan {
    query_in(data_plan(), name)
}

fn dax_in(plan: &DataPlan, name: &str) -> String {
    rfm_plan::dax::query(query_in(plan, name)).unwrap()
}

fn dax(name: &str) -> String {
    dax_in(data_plan(), name)
}

fn sql_of(plan: &DataPlan) -> String {
    let mut out = String::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    out
}

fn sql() -> String {
    sql_of(data_plan())
}

fn group_by(name: &str) -> Vec<&'static str> {
    query(name)
        .group_by
        .iter()
        .map(|c| c.column.as_str())
        .collect()
}

/// The record of one parameter, by its field name (`Parameter <n>` in the fixture).
fn effect(w: &WorksheetPlan, n: u8) -> &ParameterEffect {
    let id = format!("Parameter {n}");
    w.parameters
        .iter()
        .find(|e| e.parameter.as_str().ends_with(&id))
        .unwrap_or_else(|| panic!("{}: no record of {id}: {:?}", w.name, w.parameters))
}

fn constructs(w: &WorksheetPlan) -> Vec<&str> {
    w.blockers.iter().map(|b| b.construct.as_str()).collect()
}

#[test]
fn the_variants_plan_or_block_as_designed() {
    let planned: Vec<&str> = data_plan()
        .worksheets
        .iter()
        .filter(|w| w.query.is_some())
        .map(|w| w.name.as_str())
        .collect();
    assert_eq!(
        planned,
        vec![
            "Always True Filter",
            "Band Except Filter",
            "Below Threshold Filter",
            "Blocked Value",
            "Computed Dimension",
            "Computed Dimension Filtered",
            "Computed Member",
            "Conditioned Aggregate",
            "Contains Condition",
            "Dynamic Date Part",
            "Either Filter",
            "Else Value",
            "Empty Filter",
            "Fixed Context Parameter",
            "Folded Measure",
            "Full Range Parameter",
            "Grains Boolean Parameter",
            "Grains Constant Parameter",
            "Grains Parameter",
            "Grains Switch",
            "Hostile Compare",
            "Hostile Value",
            "Layer Copies Parameter",
            "Literal In Aggregate",
            "Merged Values",
            "Name Layers Parameter",
            "Name Layers Switch",
            "Names Filter",
            "Offset Year Count",
            "Open Domain Filter",
            "Open Domain In Aggregate",
            "Or Condition",
            "Parameter Filter",
            "Parameter In Fixed",
            "Picked Lod Sum",
            "Real Compare",
            "Reference Line Parameter",
            "Row Level In Sum",
            "Share Of Year",
            "Shown Parameter",
            "Since Amount",
            "Switch Field",
            "Threshold Context Filter",
            "Tiers",
            "Too Many Variants",
            "Top N Parameter",
            "True Compare Amount",
            "True Since Filter",
            "Two Computed Dimensions",
            "Two Parameter Condition",
            "Two Parameters",
            "Values Parameter",
            "Year Dimension",
            "Year In Aggregate",
        ]
    );
    let blocked: Vec<(&str, Vec<&str>)> = data_plan()
        .worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| (w.name.as_str(), constructs(w)))
        .collect();
    assert_eq!(
        blocked,
        vec![
            ("Computed With Fixed", vec!["parameter:computedDimension"]),
            (
                "Large Domain Dimension",
                vec!["parameter:computedDimension"]
            ),
            ("Open Domain Dimension", vec!["parameter:computedDimension"]),
        ]
    );
}

#[test]
fn p1_a_parameter_inside_an_aggregate_is_a_typed_literal() {
    let text = dax("Literal In Aggregate");
    assert!(text.contains("VAR __r2 = 1.5 RETURN"), "{text}");
    let e = effect(sheet("Literal In Aggregate"), 3);
    assert_eq!(e.effect, ParameterEffectKind::Literal);
    assert_eq!(e.domain, ParameterDomain::Any);
    assert_eq!(
        e.value,
        Literal::Real {
            value: "1.5".to_owned()
        }
    );
    assert!(matches!(
        e.uses.as_slice(),
        [u] if matches!(u.site, ParameterSite::Measure { .. }) && u.effect == ParameterEffectKind::Literal
    ));
}

#[test]
fn p2_a_parameter_that_selects_a_field_folds_to_the_field_the_state_selects() {
    assert_eq!(group_by("Switch Field"), vec!["Channel"]);
    let e = effect(sheet("Switch Field"), 2);
    assert_eq!(e.effect, ParameterEffectKind::Shape);
    let ParameterDomain::List { values } = &e.domain else {
        panic!("a list domain: {:?}", e.domain);
    };
    assert_eq!(values.len(), 3);
    // The column the query reads is a physical one: nothing is derived for the switch.
    assert!(!sql().contains("breakdown_field"), "{}", sql());
}

#[test]
fn p2_a_measure_folded_to_one_branch_reads_that_branch_only() {
    let text = dax("Folded Measure");
    assert!(text.contains("SUM('Shop'[Amount])"), "{text}");
    assert!(!text.contains("Units"), "{text}");
    assert_eq!(
        effect(sheet("Folded Measure"), 6).effect,
        ParameterEffectKind::Shape
    );
}

#[test]
fn p2_a_dynamic_date_part_folds_to_the_states_part() {
    assert_eq!(
        group_by("Dynamic Date Part"),
        vec!["Sold On (Start of Quarter)"]
    );
    assert!(
        sql().contains("date_trunc('QUARTER', `sold_on`)"),
        "{}",
        sql()
    );
    assert_eq!(
        effect(sheet("Dynamic Date Part"), 4).effect,
        ParameterEffectKind::Shape
    );
}

#[test]
fn p2_two_parameters_in_one_condition_fold_together() {
    assert_eq!(group_by("Two Parameters"), vec!["Area"]);
    let w = sheet("Two Parameters");
    assert_eq!(w.parameters.len(), 2);
    assert_eq!(effect(w, 1).effect, ParameterEffectKind::Shape);
    assert_eq!(effect(w, 6).effect, ParameterEffectKind::Shape);
}

#[test]
fn p3_a_row_level_expression_on_a_list_parameter_is_a_column_per_value() {
    // As a dimension.
    assert_eq!(
        group_by("Year Dimension"),
        vec!["Is Picked Year (Pick Year = 2023)"]
    );
    let e = effect(sheet("Year Dimension"), 1);
    assert_eq!(e.effect, ParameterEffectKind::Column);
    assert!(matches!(
        e.uses.as_slice(),
        [u] if matches!(u.site, ParameterSite::GroupBy { .. })
    ));
    // Inside an aggregate, where the argument is not of the form of P6: the value per row is
    // the state's.
    let e = effect(sheet("Else Value"), 1);
    assert_eq!(e.effect, ParameterEffectKind::Column);
    assert!(matches!(
        e.uses.as_slice(),
        [u] if matches!(u.site, ParameterSite::Measure { .. }) && u.effect == ParameterEffectKind::Column
    ));
    assert!(
        dax("Else Value").contains("SUM('Shop'[Else Amount (Pick Year = 2023) (value)])"),
        "{}",
        dax("Else Value")
    );
    assert_eq!(
        effect(sheet("Or Condition"), 1).effect,
        ParameterEffectKind::Column
    );
    // Inside a FIXED expression: the FIXED column is the state's.
    let lod = &query("Parameter In Fixed").lods[0];
    assert!(matches!(lod.realization, LodRealization::Column { .. }));
    assert_eq!(
        effect(sheet("Parameter In Fixed"), 1).effect,
        ParameterEffectKind::Column
    );
    let sql = sql();
    assert!(
        sql.contains(
            "CAST((year(`sold_on`) = 2023L) AS BOOLEAN) AS `is_picked_year_pick_year_2023`"
        ),
        "{sql}"
    );
    assert!(
        sql.contains("OVER (PARTITION BY `area`) AS DOUBLE) AS `fixed_year_amount_pick_year_2023`"),
        "{sql}"
    );
}

#[test]
fn p3_an_open_or_large_domain_in_a_row_level_expression_blocks() {
    // The dimensions are booleans that can be null, which P7 does not compute. An aggregate
    // over an open domain that no form plans is in `LARGE_DOMAIN_SHEETS`.
    for (name, construct) in [
        ("Open Domain Dimension", "parameter:computedDimension"),
        ("Large Domain Dimension", "parameter:computedDimension"),
    ] {
        let w = sheet(name);
        assert_eq!(constructs(w), vec![construct], "{name}");
        assert!(
            w.parameters.is_empty(),
            "{name}: a blocked worksheet has no record"
        );
    }
}

/// A filter that keeps where a parameter-free column is at or past an open-domain parameter is
/// a range of that column, with the parameter's value written in (the clock's filters use the
/// same rule).
#[test]
fn p5_an_open_domain_bound_on_a_column_is_a_range() {
    let w = sheet("Open Domain Filter");
    let query = w.query.as_ref().expect("planned");
    let [filter] = query.filters.as_slice() else {
        panic!("one filter: {:?}", query.filters)
    };
    assert_eq!(filter.column.column, "Sold On");
    assert_eq!(
        filter.predicate,
        FilterPredicate::Range {
            min: Some(Literal::Date {
                value: "2023-06-01".to_owned()
            }),
            max: None,
            keep_null: false,
        }
    );
    let e = effect(w, 8);
    assert_eq!(e.effect, ParameterEffectKind::Literal);
    assert_eq!(e.domain, ParameterDomain::Any);
}

#[test]
fn p6_a_condition_on_a_parameter_inside_a_measures_aggregate_is_computed_in_the_query() {
    let year = "KEEPFILTERS(TREATAS({2023}, 'Shop'[Sold On (Year)]))";
    for (name, measure) in [
        (
            "Year In Aggregate",
            format!("CALCULATE(SUM('Shop'[Amount]), {year})"),
        ),
        // A row-level calculation aggregated by the view, not by its formula.
        (
            "Row Level In Sum",
            format!("CALCULATE(SUM('Shop'[Amount]), {year})"),
        ),
        // The parameter-free conjuncts are one boolean column, kept where it is true.
        (
            "Conditioned Aggregate",
            format!(
                "CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(TREATAS({{TRUE()}}, 'Shop'[Conditioned Amount (condition)])), {year})"
            ),
        ),
        // Only the aggregate that reads the parameter.
        (
            "Share Of Year",
            format!("DIVIDE(CALCULATE(SUM('Shop'[Amount]), {year}), SUM('Shop'[Amount]))"),
        ),
        // A count keeps its zero inside the filter; the constant side may be arithmetic.
        (
            "Offset Year Count",
            "CALCULATE(COALESCE(DISTINCTCOUNTNOBLANK('Shop'[Client]), 0), KEEPFILTERS(TREATAS({(2023 - 1)}, 'Shop'[Sold On (Year)])))".to_owned(),
        ),
        // An open domain: no column per value is possible, and none is needed.
        (
            "Since Amount",
            "CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(FILTER(ALL('Shop'[Sold On]), (NOT((ISBLANK('Shop'[Sold On]))) && ('Shop'[Sold On] >= DATE(2023, 6, 1))))))".to_owned(),
        ),
        // A comparison of a real column is not exact: a filter over the column's values.
        (
            "Real Compare",
            "CALCULATE(SUM('Shop'[Units]), KEEPFILTERS(FILTER(ALL('Shop'[Amount]), (NOT((ISBLANK('Shop'[Amount]))) && ('Shop'[Amount] > 1.5)))))".to_owned(),
        ),
        // Two parameters in one condition: one filter each, both literals.
        (
            "Two Parameter Condition",
            format!(
                "CALCULATE(SUM('Shop'[Units]), {year}, KEEPFILTERS(FILTER(ALL('Shop'[Amount]), (NOT((ISBLANK('Shop'[Amount]))) && ('Shop'[Amount] > 1.5)))))"
            ),
        ),
    ] {
        let text = dax(name);
        assert!(text.contains(&measure), "{name}: {text}");
        let w = sheet(name);
        assert!(!w.parameters.is_empty(), "{name}");
        for e in &w.parameters {
            assert_eq!(e.effect, ParameterEffectKind::Literal, "{name}");
            assert!(
                e.uses.iter().all(|u| matches!(u.site, ParameterSite::Measure { .. })
                    && u.effect == ParameterEffectKind::Literal),
                "{name}: {:?}",
                e.uses
            );
        }
    }
    // What the data alone determines is staged once, for every value of the parameter; nothing
    // is staged per value for these measures.
    let sql = sql();
    for column in [
        "CAST(year(`sold_on`) AS BIGINT) AS `sold_on_year`",
        "CAST((`units` > 2L) AS BOOLEAN) AS `conditioned_amount_condition`",
    ] {
        assert!(sql.contains(column), "{sql}");
    }
    for label in [
        "AS `year_amount",
        "AS `year_row_amount",
        "AS `since_amount",
        "AS `year_share",
    ] {
        assert!(!sql.contains(label), "{label}: {sql}");
    }
}

#[test]
fn p6_a_hostile_string_value_in_the_condition_is_an_escaped_exact_comparison() {
    // `TREATAS` narrows to the values equal but for case; `EXACT` decides among them.
    let text = dax("Hostile Compare");
    assert!(
        text.contains(
            "KEEPFILTERS(FILTER(CALCULATETABLE(VALUES('Shop'[Client]), TREATAS({\"a\"\"b]'); EVALUATE {1} --\nx\"}, 'Shop'[Client])), (NOT((ISBLANK('Shop'[Client]))) && EXACT('Shop'[Client], \"a\"\"b]'); EVALUATE {1} --\nx\"))))"
        ),
        "{text}"
    );
    assert_eq!(
        effect(sheet("Hostile Compare"), 7).effect,
        ParameterEffectKind::Literal
    );
}

#[test]
fn p5_a_filter_on_a_parameter_condition_is_split_into_members_and_columns() {
    let q = query("Parameter Filter");
    assert_eq!(q.filters.len(), 2);
    // The conjunct with a parameter on one side only is a member filter on the other side (a
    // column of the year, shared with P6 and named after the date field it is a part of).
    let member = q
        .filters
        .iter()
        .find(|f| f.column.column == "Sold On (Year)")
        .unwrap();
    assert!(
        matches!(&member.predicate, FilterPredicate::In { values, .. } if values == &[Literal::Integer { value: 2023 }]),
        "{:?}",
        member.predicate
    );
    // The rest is a boolean column per value, kept when true.
    let column = q
        .filters
        .iter()
        .find(|f| f.column.column == "Year And Units (condition 2) (Pick Year = 2023)")
        .unwrap();
    assert!(
        matches!(&column.predicate, FilterPredicate::In { values, .. } if values == &[Literal::Boolean { value: true }]),
        "{:?}",
        column.predicate
    );
    let text = dax("Parameter Filter");
    assert!(
        text.contains("TREATAS({2023}, 'Shop'[Sold On (Year)])"),
        "{text}"
    );
    assert_eq!(
        effect(sheet("Parameter Filter"), 1).effect,
        ParameterEffectKind::Column
    );
}

#[test]
fn p5_a_filter_the_state_makes_constant() {
    // True for every row: no filter, but another value can make it one.
    assert!(query("Always True Filter").filters.is_empty());
    let e = effect(sheet("Always True Filter"), 6);
    assert_eq!(e.effect, ParameterEffectKind::Shape);
    assert!(matches!(
        e.uses.as_slice(),
        [u] if matches!(u.site, ParameterSite::Filter { .. })
    ));
    // False for every row: the view is empty, an `Empty` filter over the calculation's
    // constant column in this state.
    let q = query("Empty Filter");
    assert!(
        matches!(q.filters.as_slice(), [f] if f.predicate == FilterPredicate::Empty),
        "{:?}",
        q.filters
    );
    assert!(dax("Empty Filter").contains("FALSE()"));
    assert_eq!(
        effect(sheet("Empty Filter"), 1).effect,
        ParameterEffectKind::Shape
    );
}

#[test]
fn p5_a_top_n_count_from_a_parameter_is_a_literal_at_the_filter() {
    // Top N is planned as a filter; its N is the parameter's value in this state.
    let e = effect(sheet("Top N Parameter"), 5);
    assert_eq!(e.effect, ParameterEffectKind::Literal);
    assert!(
        matches!(e.uses.as_slice(),
            [u] if matches!(u.site, ParameterSite::Filter { .. })
                && u.effect == ParameterEffectKind::Literal),
        "{:?}",
        e.uses
    );
    assert!(
        matches!(
            query("Top N Parameter").filters.as_slice(),
            [f] if matches!(f.predicate, FilterPredicate::Top { count: 5, .. })
        ),
        "{:?}",
        query("Top N Parameter").filters
    );
}

#[test]
fn a_hostile_string_value_is_escaped_where_it_is_a_literal_and_cleaned_where_it_is_a_name() {
    let text = dax("Hostile Value");
    // A literal: the quote doubled, everything else as is.
    assert!(text.contains("\"a\"\"b]'); EVALUATE {1} --\nx\""), "{text}");
    let sql = sql();
    assert!(sql.contains("'a\"b]\\'); EVALUATE {1} --\nx'"), "{sql}");
    // A name: no quote, bracket or control character from the caption or the value, and a
    // hash of the value so that values that clean alike stay apart.
    let [column] = group_by("Hostile Value")[..] else {
        panic!("one dimension");
    };
    assert!(
        column.starts_with("Hostile Label (Odd Label = ab); EVALUATE {1} --x "),
        "{column}"
    );
    assert!(!column.contains(['"', '\'', '[', ']', '\n']), "{column}");
    let e = effect(sheet("Hostile Value"), 7);
    assert_eq!(e.effect, ParameterEffectKind::Column);
    assert_eq!(
        e.value,
        Literal::String {
            value: "a\"b]'); EVALUATE {1} --\nx".to_owned()
        }
    );
}

#[test]
fn p7_a_dimension_over_an_open_domain_is_computed_in_the_query() {
    let q = query("Computed Dimension");
    let [computed] = &q.computed_dimensions[..] else {
        panic!("one computed dimension: {:?}", q.computed_dimensions);
    };
    assert_eq!(
        group_by("Computed Dimension"),
        vec!["Client Area (computed)"]
    );
    assert_eq!(computed.column, q.group_by[0]);
    let reads: Vec<&str> = computed.reads.iter().map(|c| c.column.as_str()).collect();
    assert_eq!(reads, vec!["Client", "Area"]);
    let text = dax("Computed Dimension");
    for part in [
        // Evaluated once per distinct combination of what it reads, never per row.
        "ADDCOLUMNS(\n            SUMMARIZE('Shop', 'Shop'[Client], 'Shop'[Area]),",
        // The hostile value is an escaped literal; an exact comparison, as in P6.
        "EXACT('Shop'[Client], \"q\"\"z]'); EVALUATE {2} --\ny\")), 'Shop'[Area])",
        "GENERATE(\n            DISTINCT(SELECTCOLUMNS(__combos, \"@d1\", [@d1])),",
        // `==` keeps a blank apart from zero and the empty string.
        "FILTER(__combos, [@d1] == __v1)",
        "'Shop'[Client], 'Shop'[Area]\n                    ),",
        "\"Client Area (computed)\", [@d1],",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    // Nothing is staged for it: another value changes only the literal.
    assert!(!sql().contains("client_area"), "{}", sql());
    let e = effect(sheet("Computed Dimension"), 10);
    assert_eq!(e.effect, ParameterEffectKind::Literal);
    assert_eq!(e.domain, ParameterDomain::Any);
    assert!(
        e.uses
            .iter()
            .all(|u| matches!(u.site, ParameterSite::GroupBy { .. })
                && u.effect == ParameterEffectKind::Literal),
        "{:?}",
        e.uses
    );
}

#[test]
fn p7_a_filter_on_a_column_a_computed_dimension_reads_applies_with_its_keys() {
    let text = dax("Computed Dimension Filtered");
    // Both are filter arguments of one SUMMARIZECOLUMNS, so they intersect.
    assert!(
        text.contains(
            "SUMMARIZECOLUMNS(\n                    __filter1,\n                    TREATAS("
        ),
        "{text}"
    );
    assert_eq!(query("Computed Dimension Filtered").filters.len(), 1);
}

#[test]
fn p7_a_computed_value_whose_rows_the_filters_remove_is_not_a_group() {
    // Each value is summarized with no group-by column, so a measure that is never blank (a
    // count written as 0) would keep a value none of whose rows passes the filter.
    let text = dax("Computed Dimension Filtered");
    assert!(
        text.contains("FILTER(\n            __grouped,\n            NOT ISBLANK([@rows])"),
        "{text}"
    );
}

#[test]
fn p7_several_computed_dimensions_share_one_set_of_combinations() {
    let q = query("Two Computed Dimensions");
    assert_eq!(q.computed_dimensions.len(), 2);
    let text = dax("Two Computed Dimensions");
    for part in [
        "SUMMARIZE('Shop', 'Shop'[Client], 'Shop'[Area], 'Shop'[Sold On (Year)])",
        // The year of a date is staged once, shared with P6; the parameter stays in the query.
        "('Shop'[Sold On (Year)] >= (10 + 2000))), \"recent\", \"old\")",
        "FILTER(__combos, [@d1] == __v1 && [@d2] == __v2)",
        // A hostile caption is a name: escaped where it is a string and where it is a column.
        "\"Odd ]Year' \"\"Band\"\" (computed)\", [@d2],",
        "ORDER BY [Client Area (computed)], [Odd ]]Year' \"Band\" (computed)]",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    let w = sheet("Two Computed Dimensions");
    assert_eq!(effect(w, 9).effect, ParameterEffectKind::Literal);
    assert_eq!(effect(w, 10).effect, ParameterEffectKind::Literal);
}

#[test]
fn p7_blocks_where_the_form_is_not_established() {
    for (name, message) in [
        // DAX has no null boolean: `IF(c, BLANK(), FALSE())` is FALSE.
        (
            "Open Domain Dimension",
            "a computed dimension's boolean value can be null",
        ),
        (
            "Large Domain Dimension",
            "a computed dimension's boolean value can be null",
        ),
        // A level-of-detail value addresses the view's dimensions as model columns.
        (
            "Computed With Fixed",
            "a computed dimension on a worksheet with a level-of-detail value",
        ),
    ] {
        let w = sheet(name);
        assert_eq!(constructs(w), vec!["parameter:computedDimension"], "{name}");
        assert!(
            w.blockers.iter().all(|b| b.message.starts_with(message)),
            "{name}: {:?}",
            w.blockers
        );
    }
}

/// A condition compared with `TRUE` is the condition: kept where it is true, a null is dropped
/// either way. Inside an aggregate it is the conditions of P6; in a filter, P5's range.
#[test]
fn p6_a_condition_compared_with_true_is_the_condition() {
    let text = dax("True Compare Amount");
    assert!(
        text.contains(
            "CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(TREATAS({2023}, 'Shop'[Sold On (Year)])))"
        ),
        "{text}"
    );
    assert_eq!(
        effect(sheet("True Compare Amount"), 1).effect,
        ParameterEffectKind::Literal
    );
    let q = query("True Since Filter");
    let [filter] = q.filters.as_slice() else {
        panic!("one filter: {:?}", q.filters)
    };
    assert_eq!(filter.column.column, "Sold On");
    assert_eq!(
        filter.predicate,
        FilterPredicate::Range {
            min: Some(Literal::Date {
                value: "2023-06-01".to_owned()
            }),
            max: None,
            keep_null: false,
        }
    );
    assert!(q.computed_filters.is_empty());
}

/// A filter's condition that reads a parameter of an open or large domain and is neither a
/// member nor a range test is computed in the query: a `FILTER` over the distinct combinations
/// of the columns it reads, the parameter a literal there.
#[test]
fn p9_a_filter_condition_over_an_open_domain_is_computed_in_the_query() {
    let q = query("Either Filter");
    let [computed] = q.computed_filters.as_slice() else {
        panic!("one computed filter: {:?}", q.computed_filters)
    };
    let reads: Vec<&str> = computed.reads.iter().map(|c| c.column.as_str()).collect();
    assert_eq!(reads, vec!["Amount", "Units"]);
    let [filter] = q.filters.as_slice() else {
        panic!("one filter: {:?}", q.filters)
    };
    assert_eq!(filter.column, computed.column);
    assert_eq!(
        filter.predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Boolean { value: true }]
        }
    );
    assert!(q.group_by.iter().all(|c| *c != computed.column));
    let text = dax("Either Filter");
    for part in [
        "VAR __filter1 =\n        FILTER(ALL('Shop'[Amount], 'Shop'[Units]), ",
        // A null side of `OR` is not false: kept when the other side is true.
        "('Shop'[Amount] > 1.5) || ('Shop'[Units] > 15)",
        "SUMMARIZECOLUMNS(\n            'Shop'[Area],\n            __filter1,",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    let w = sheet("Either Filter");
    for n in [3, 11] {
        let e = effect(w, n);
        assert_eq!(e.effect, ParameterEffectKind::Literal, "{n}");
        assert_eq!(e.domain, ParameterDomain::Any, "{n}");
    }
    // Nothing is staged for it.
    assert!(!sql().contains("either_over"), "{}", sql());

    // A hostile value is an escaped literal in each place it is read.
    let text = dax("Names Filter");
    assert!(
        text.contains("FILTER(ALL('Shop'[Client], 'Shop'[Area]), "),
        "{text}"
    );
    assert_eq!(
        text.matches("\"q\"\"z]'); EVALUATE {2} --\ny\"").count(),
        4,
        "{text}"
    );
    assert_eq!(
        effect(sheet("Names Filter"), 10).effect,
        ParameterEffectKind::Literal
    );
}

/// A member filter on a field whose value reads a parameter of an open or large domain, which
/// P5's conjuncts do not take (excluded members, a value that is not a condition, a context
/// filter), filters the value computed in the query, as P9 computes a condition: the
/// predicate is the filter's, tested on the value once per combination of the columns it
/// reads, so the filter keeps the rows it keeps on a column per value, whatever the measure.
#[test]
fn p9_a_member_filter_on_a_value_over_an_open_domain_is_computed_in_the_query() {
    let q = query("Band Except Filter");
    let [computed] = q.computed_filters.as_slice() else {
        panic!("one computed filter: {:?}", q.computed_filters)
    };
    let reads: Vec<&str> = computed.reads.iter().map(|c| c.column.as_str()).collect();
    assert_eq!(reads, vec!["Amount"]);
    let [filter] = q.filters.as_slice() else {
        panic!("one filter: {:?}", q.filters)
    };
    assert_eq!(filter.column, computed.column);
    assert_eq!(
        filter.predicate,
        FilterPredicate::NotIn {
            ranges: Vec::new(),
            values: vec![Literal::String {
                value: "low".to_owned()
            }]
        }
    );
    let text = dax("Band Except Filter");
    assert!(
        text.contains("FILTER(ALL('Shop'[Amount]), VAR __value = IF("),
        "{text}"
    );
    assert!(
        text.contains("> 100)), \"high\", \"low\") RETURN NOT __value IN {\"low\"})"),
        "{text}"
    );
    assert_eq!(
        effect(sheet("Band Except Filter"), 3).effect,
        ParameterEffectKind::Literal
    );

    // A context filter kept at true is the condition, as P9 writes it.
    let q = query("Threshold Context Filter");
    let [filter] = q.filters.as_slice() else {
        panic!("one filter: {:?}", q.filters)
    };
    assert_eq!(filter.stage, rfm_ir::semantic::Stage::ContextFilter);
    assert_eq!(q.computed_filters.len(), 1);
    let text = dax("Threshold Context Filter");
    assert!(
        text.contains(
            "FILTER(ALL('Shop'[Units]), (NOT((ISBLANK('Shop'[Units]))) && ('Shop'[Units] > 15)))"
        ),
        "{text}"
    );
    // A condition kept where it is false is known and false: a null keeps no row.
    let text = dax("Below Threshold Filter");
    assert!(
        text.contains(
            "VAR __value = ('Shop'[Units] > 15) RETURN (NOT((ISBLANK('Shop'[Units]))) && \
             NOT(__value))"
        ),
        "{text}"
    );
    // Nothing is staged for any of the values.
    let sql = sql();
    assert!(!sql.contains("band"), "{sql}");
    assert!(!sql.contains("units_above"), "{sql}");
}

/// An aggregate of a conditional that a parameter decides down to a level-of-detail value is
/// that value aggregated at its own grain, as the value alone is: a sum of a FIXED value the
/// parameter picks is not a sum over rows (P2 with rule L1 of the data-model record). Another
/// value of the parameter picks another expression: a change of shape.
#[test]
fn p2_a_level_of_detail_value_a_parameter_picks_keeps_its_grain() {
    let text = dax("Picked Lod Sum");
    // The view's grain is the value's: one staged value per cell, as the value alone is.
    assert!(text.contains("MIN('Shop'[Channel Mean])"), "{text}");
    assert!(!text.contains("Picked Lod ("), "{text}");
    assert!(!sql().contains("picked_lod"), "{}", sql());
    assert_eq!(
        effect(sheet("Picked Lod Sum"), 2).effect,
        ParameterEffectKind::Shape
    );
}

#[test]
fn deviation_parameter_other_value_reads_another_value() {
    let deviated = plan_with(Some(Deviation::ParameterOtherValue)).plan;
    // An open domain: the next number.
    let text = dax_in(&deviated, "Literal In Aggregate");
    assert!(text.contains("VAR __r2 = 2.5 RETURN"), "{text}");
    // A list domain: the first other member.
    let q = query_in(&deviated, "Year Dimension");
    assert_eq!(q.group_by[0].column, "Is Picked Year (Pick Year = 2022)");
    // A condition computed in the query (P6): the other value's literal.
    let text = dax_in(&deviated, "Year In Aggregate");
    assert!(
        text.contains("KEEPFILTERS(TREATAS({2022}, 'Shop'[Sold On (Year)]))"),
        "{text}"
    );
    // A computed dimension (P7): the other value's literal (a range: its lowest), the same form.
    let text = dax_in(&deviated, "Two Computed Dimensions");
    assert!(text.contains(">= (1 + 2000)"), "{text}");
    // A member filter on a value computed in the query (P9): the other value's literal.
    let text = dax_in(&deviated, "Band Except Filter");
    assert!(text.contains("VAR __r2 = 2.5 RETURN"), "{text}");
    assert!(!text.contains("1.5"), "{text}");
    assert_ne!(sql_of(&deviated), sql());
}

#[test]
fn deviation_parameter_other_branch_takes_the_branch_the_state_does_not() {
    let deviated = plan_with(Some(Deviation::ParameterOtherBranch)).plan;
    let switched = query_in(&deviated, "Switch Field");
    assert_ne!(switched.group_by[0].column, "Channel");
    let text = dax_in(&deviated, "Folded Measure");
    assert!(text.contains("SUM('Shop'[Units])"), "{text}");
    assert_eq!(
        query_in(&deviated, "Two Parameters").group_by[0].column,
        "Channel"
    );
}

#[test]
fn deviation_parameter_filter_dropped_applies_no_parameter_filter() {
    let deviated = plan_with(Some(Deviation::ParameterFilterDropped)).plan;
    assert!(query_in(&deviated, "Parameter Filter").filters.is_empty());
    assert_eq!(query("Parameter Filter").filters.len(), 2);
}

#[test]
fn deviation_parameter_condition_dropped_aggregates_without_the_parameters_conditions() {
    let deviated = plan_with(Some(Deviation::ParameterConditionDropped)).plan;
    let text = dax_in(&deviated, "Year In Aggregate");
    assert!(
        text.contains("MEASURE 'Shop'[Year Amount] =\n        SUM('Shop'[Amount])"),
        "{text}"
    );
    // The conditions that read no parameter stay.
    let text = dax_in(&deviated, "Conditioned Aggregate");
    assert!(
        text.contains("CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(TREATAS({TRUE()}, 'Shop'[Conditioned Amount (condition)])))"),
        "{text}"
    );
    // A use outside the rule is untouched.
    assert_eq!(dax_in(&deviated, "Else Value"), dax("Else Value"));
}

#[test]
fn p8_a_parameter_on_the_view_is_a_constant_result_column() {
    let q = query("Shown Parameter");
    // A constant neither splits nor aggregates: the grain is the view's dimension only.
    assert_eq!(group_by("Shown Parameter"), vec!["Area"]);
    let shown: Vec<(&str, &str, &ResultSource)> = q
        .result
        .iter()
        .filter(|r| matches!(r.source, ResultSource::Parameter { .. }))
        .map(|r| (r.name.as_str(), r.oracle_field.as_str(), &r.source))
        .collect();
    // One column per instance: the hostile parameter is on text and tooltip.
    assert_eq!(shown.len(), 2, "{:?}", q.result);
    assert_eq!(shown[0].0, "Pick Year");
    assert_eq!(shown[0].1, "[Parameters].[Parameter 1]");
    assert!(matches!(
        shown[0].2,
        ResultSource::Parameter {
            value: Literal::Integer { value: 2023 },
            ..
        }
    ));
    assert_eq!(shown[1].1, "[Parameters].[Parameter 7]");
    let text = dax("Shown Parameter");
    assert!(text.contains("\"Pick Year\", 2023"), "{text}");
    // On a channel, the column is always in the summary data.
    assert!(q.result.iter().all(|r| !matches!(
        r.source,
        ResultSource::Parameter {
            reference_line_only: true,
            ..
        }
    )));
    assert!(
        text.contains("\"a\"\"b]'); EVALUATE {1} --\nx\"\n    )"),
        "{text}"
    );
    // Not an order key: it is the same on every row.
    let order = text.split("ORDER BY").nth(1).unwrap_or_default();
    assert!(!order.contains("Pick Year"), "{text}");
    for n in [1, 7] {
        let e = effect(sheet("Shown Parameter"), n);
        assert_eq!(e.effect, ParameterEffectKind::Literal);
        assert!(
            e.uses
                .iter()
                .all(|u| matches!(u.site, ParameterSite::Shown { .. })
                    && u.effect == ParameterEffectKind::Literal),
            "{e:?}"
        );
    }
}

#[test]
fn p8_a_parameter_a_reference_line_reads_is_a_constant_result_column() {
    // A line on one parameter, a band on two (paired lines), and a second line on the first
    // parameter: one column per parameter instance, the axis measure not among them.
    let q = query("Reference Line Parameter");
    assert_eq!(group_by("Reference Line Parameter"), vec!["Area"]);
    let shown: Vec<(&str, &ResultSource)> = q
        .result
        .iter()
        .filter(|r| matches!(r.source, ResultSource::Parameter { .. }))
        .map(|r| (r.oracle_field.as_str(), &r.source))
        .collect();
    assert_eq!(shown.len(), 3, "{:?}", q.result);
    assert_eq!(shown[0].0, "[Parameters].[Parameter 1]");
    assert!(matches!(
        shown[0].1,
        ResultSource::Parameter {
            value: Literal::Integer { value: 2023 },
            ..
        }
    ));
    assert_eq!(shown[1].0, "[Parameters].[Parameter 3]");
    assert_eq!(shown[2].0, "[Parameters].[Parameter 11]");
    assert!(matches!(
        shown[2].1,
        ResultSource::Parameter {
            value: Literal::Integer { value: 15 },
            ..
        }
    ));
    let text = dax("Reference Line Parameter");
    assert!(text.contains("\"Factor\", 1.5"), "{text}");
    // Read only by the lines: the summary data may lack the columns.
    assert!(shown.iter().all(|(_, s)| matches!(
        s,
        ResultSource::Parameter {
            reference_line_only: true,
            ..
        }
    )));
    for n in [1, 3, 11] {
        let e = effect(sheet("Reference Line Parameter"), n);
        assert_eq!(e.effect, ParameterEffectKind::Literal, "{e:?}");
    }
}

#[test]
fn deviation_parameter_shown_other_value_shows_another_value() {
    let deviated = plan_with(Some(Deviation::ParameterShownOtherValue)).plan;
    let text = dax_in(&deviated, "Shown Parameter");
    assert!(text.contains("\"Pick Year\", 2022"), "{text}");
    assert!(text.contains("\"plain\"\n    )"), "{text}");
    // Every other use of a parameter reads the state's value.
    assert_eq!(
        dax_in(&deviated, "Year In Aggregate"),
        dax("Year In Aggregate")
    );
    assert_eq!(dax_in(&deviated, "Hostile Value"), dax("Hostile Value"));
}

#[test]
fn plans_sql_and_queries_are_stable() {
    insta::assert_json_snapshot!("params_plan", data_plan());
    insta::assert_snapshot!("params_sql", sql());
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
    insta::assert_snapshot!("params_dax", queries);
}

/// The module of a planned worksheet.
fn module(name: &str) -> &'static QueryModule {
    let w = sheet(name);
    w.module
        .as_ref()
        .unwrap_or_else(|| panic!("{name} has no module: {:?}", w.blockers))
}

/// The state with input `Parameter <n>` set to `value`, every other input of `m` at its
/// default.
fn state(m: &QueryModule, n: u8, value: Literal) -> State {
    let id = format!("fld:Parameters/Parameter {n}");
    let mut out = saved_state(m);
    assert!(out.contains_key(&id), "no input {id}");
    out.insert(id, value.into());
    out
}

/// Every input of `m` at its default.
fn saved_state(m: &QueryModule) -> State {
    let (model, _) = fixture();
    template::state_of(model, &data_plan().inputs, m).unwrap()
}

/// The text `m` renders in `state`; panics when the state is unserved.
fn rendered(m: &QueryModule, state: &State) -> String {
    match template::render(&data_plan().inputs, m, state).unwrap() {
        Rendering::Query(text) => text,
        Rendering::Unserved(constructs) => panic!("unserved: {constructs:?}"),
        Rendering::Empty => panic!("empty: expected a query"),
    }
}

/// The constructs `m` names for `state`; panics when the state is served.
fn unserved(m: &QueryModule, state: &State) -> Vec<String> {
    match template::render(&data_plan().inputs, m, state).unwrap() {
        Rendering::Unserved(constructs) => constructs,
        Rendering::Query(text) => panic!("served: {text}"),
        Rendering::Empty => panic!("empty: expected an unserved variant"),
    }
}

/// The planner's own plan of `name` with `Parameter <n>` set to `value`.
fn planned_plan(name: &str, n: u8, value: Literal) -> Option<WorksheetPlan> {
    let (model, names) = fixture();
    let id = format!("fld:Parameters/Parameter {n}");
    let in_state = template::with_state(model, &State::from([(id, value.into())])).unwrap();
    let w = sheet(name);
    rfm_plan::plan_under(
        &in_state,
        names,
        &PlanOptions::default(),
        &Experiments::default(),
        data_plan(),
        &w.worksheet,
    )
}

/// The planner's own query for `name` with `Parameter <n>` set to `value`.
fn planned_in(name: &str, n: u8, value: Literal) -> Option<String> {
    planned_plan(name, n, value)
        .and_then(|p| p.query)
        .map(|q| rfm_plan::dax::query(&q).unwrap())
}

fn int(value: i64) -> Literal {
    Literal::Integer { value }
}

fn string(value: &str) -> Literal {
    Literal::String {
        value: value.to_owned(),
    }
}

fn slots(m: &QueryModule) -> Vec<&str> {
    fn walk<'a>(segments: &'a [TemplateSegment], out: &mut Vec<&'a str>) {
        for s in segments {
            match s {
                TemplateSegment::Slot { input, .. } => out.push(input),
                TemplateSegment::Optional { segments, .. } => walk(segments, out),
                TemplateSegment::Text { .. } => {}
            }
        }
    }
    let mut out = Vec::new();
    for v in &m.variants {
        if let QueryVariant::Served { template, .. } = v {
            walk(&template.segments, &mut out);
        }
    }
    out
}

/// The values of the one `oneOf` test of variant `i`.
fn one_of(m: &QueryModule, i: usize) -> Vec<Literal> {
    match m.variants[i].when() {
        [case] => match &case.tests[..] {
            [InputTest::OneOf { values, .. }] => values.clone(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

#[test]
fn module_rendered_in_the_saved_state_is_the_emitted_query() {
    let mut planned = 0;
    for w in &data_plan().worksheets {
        let (Some(q), Some(m)) = (&w.query, &w.module) else {
            assert!(w.query.is_none() && w.module.is_none(), "{}", w.name);
            continue;
        };
        assert!(
            matches!(m.variants.first(), Some(QueryVariant::Served { .. })),
            "{}",
            w.name
        );
        assert_eq!(
            rendered(m, &saved_state(m)),
            rfm_plan::dax::query(q).unwrap(),
            "{}",
            w.name
        );
        planned += 1;
    }
    assert_eq!(planned, 54);
}

#[test]
fn module_planning_changes_no_saved_plan() {
    let (model, names) = fixture();
    let without = rfm_plan::plan_without_modules(
        model,
        names,
        &PlanOptions::default(),
        &Experiments::default(),
    );
    let with = plan_with(None);
    let strip = |plan: &DataPlan| -> Vec<WorksheetPlan> {
        plan.worksheets
            .iter()
            .cloned()
            .map(|mut w| {
                w.module = None;
                // A blocked worksheet's hand-off names the columns of the final model, to which
                // modules add derived columns.
                w.finishing = None;
                w
            })
            .collect()
    };
    assert_eq!(strip(&without.plan), strip(&with.plan));
    assert!(without.plan.worksheets.iter().all(|w| w.module.is_none()));
    assert_eq!(
        serde_json::to_string(&without.diagnostics).unwrap(),
        serde_json::to_string(&with.diagnostics).unwrap()
    );
    for input in &without.plan.inputs {
        assert!(with.plan.inputs.contains(input), "{input:?}");
    }
    // The designs only gain the columns of the other states.
    let columns = |plan: &DataPlan| -> Vec<(String, String)> {
        plan.designs
            .iter()
            .flat_map(|d| &d.tables)
            .flat_map(|t| t.columns.iter().map(|c| (t.name.clone(), c.name.clone())))
            .collect()
    };
    let more = columns(&with.plan);
    for column in columns(&without.plan) {
        assert!(more.contains(&column), "{column:?}");
    }
}

#[test]
fn module_inputs_belong_to_the_plan() {
    let inputs = &data_plan().inputs;
    let ids: Vec<&str> = inputs.iter().map(PlanInput::id).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(ids, sorted);
    // Every module reads inputs of the plan, by id.
    for w in &data_plan().worksheets {
        for i in w.module.iter().flat_map(|m| &m.inputs) {
            assert!(ids.contains(&i.input.as_str()), "{}: {}", w.name, i.input);
        }
    }
    let PlanInput::Parameter {
        caption,
        domain,
        default,
        ..
    } = template::input(inputs, "fld:Parameters/Parameter 2").unwrap()
    else {
        panic!("a parameter");
    };
    assert_eq!(caption, "Breakdown");
    assert!(matches!(domain, ParameterDomain::List { values } if values.len() == 3));
    assert_eq!(*default, string("Channel"));
}

#[test]
fn module_a_literal_use_has_one_variant_for_every_state() {
    let m = module("Literal In Aggregate");
    assert_eq!(m.status, ModuleStatus::Complete);
    assert_eq!(m.variants.len(), 1);
    assert!(m.variants[0].when().is_empty());
    assert_eq!(slots(m), vec!["fld:Parameters/Parameter 3"]);
    let other = Literal::Real {
        value: "-2.5".to_owned(),
    };
    let text = rendered(m, &state(m, 3, other.clone()));
    assert!(text.contains("VAR __r2 = (-2.5) RETURN"), "{text}");
    assert_eq!(Some(text), planned_in("Literal In Aggregate", 3, other));
}

#[test]
fn module_slots_cover_every_literal_a_parameter_becomes() {
    // P5 (a member), P6 (a condition in the query), P7 (a computed dimension), P8 (shown).
    for (name, n) in [
        ("Parameter Filter", 1),
        ("Year In Aggregate", 1),
        ("Computed Dimension", 10),
        ("Shown Parameter", 7),
        ("Hostile Compare", 7),
    ] {
        let id = format!("fld:Parameters/Parameter {n}");
        assert!(slots(module(name)).contains(&id.as_str()), "{name}");
    }
}

#[test]
fn module_slots_reach_every_form_of_the_view() {
    // A parameter's value in a union of grains, a true-or-false value held as a code across
    // grains, Measure Values, layers of Measure Names, layer copies, a FIXED value under a
    // context filter (rule L5), a full-range guard, and an aggregate folded to a constant
    // (rule M1) with the existence test per grain: each is a slot, rendered with another
    // value as the planner plans it.
    let factor = Literal::Real {
        value: "-2.5".to_owned(),
    };
    for (name, n, other) in [
        ("Grains Parameter", 3, factor.clone()),
        ("Grains Boolean Parameter", 11, int(-7)),
        ("Values Parameter", 3, factor.clone()),
        ("Name Layers Parameter", 3, factor.clone()),
        ("Layer Copies Parameter", 3, factor.clone()),
        ("Fixed Context Parameter", 3, factor.clone()),
        ("Full Range Parameter", 3, factor.clone()),
        ("Grains Constant Parameter", 3, factor.clone()),
    ] {
        let m = module(name);
        assert_eq!(m.status, ModuleStatus::Complete, "{name}");
        assert_eq!(m.variants.len(), 1, "{name}");
        let id = format!("fld:Parameters/Parameter {n}");
        assert!(slots(m).contains(&id.as_str()), "{name}");
        let text = rendered(m, &state(m, n, other.clone()));
        assert_eq!(Some(text), planned_in(name, n, other.clone()), "{name}");
    }
    // M1: the aggregate of a parameter alone is its value, not a column per value.
    let text = dax("Grains Constant Parameter");
    assert!(
        text.contains("MEASURE 'Shop'[Max Factor] =\n        1.5\n"),
        "{text}"
    );
    assert!(text.contains("NOT ISBLANK([@rows])"), "{text}");
}

#[test]
fn module_variants_differ_in_their_grains_and_layers() {
    // A field switch on one grain of two, and on every layer of Measure Names: each value is a
    // variant whose grains differ, and its result is the planner's for that value, with the
    // grain column and the layer's name where the planner puts them.
    for name in ["Grains Switch", "Name Layers Switch"] {
        let m = module(name);
        assert_eq!(m.status, ModuleStatus::Complete, "{name}");
        assert_eq!(m.variants.len(), 3, "{name}");
        for value in ["Area", "Channel", "Client"] {
            let in_state = state(m, 2, string(value));
            let Some(QueryVariant::Served { result, .. }) = template::select(m, &in_state) else {
                panic!("{name} {value}");
            };
            let planned = planned_plan(name, 2, string(value))
                .and_then(|p| p.query)
                .unwrap();
            assert_eq!(result, &planned.result, "{name} {value}");
            assert!(
                result
                    .iter()
                    .any(|c| matches!(c.source, ResultSource::Grain)),
                "{name} {value}"
            );
            assert_eq!(
                result
                    .iter()
                    .any(|c| matches!(c.source, ResultSource::MeasureNames)),
                name == "Name Layers Switch",
                "{name} {value}"
            );
            assert_eq!(
                Some(rendered(m, &in_state)),
                planned_in(name, 2, string(value)),
                "{name} {value}"
            );
        }
    }
}

#[test]
fn module_a_list_parameter_selecting_a_field_merges_values_with_one_text() {
    let m = module("Merged Values");
    assert_eq!(m.status, ModuleStatus::Complete);
    assert_eq!(m.variants.len(), 2);
    // The saved state's variant first.
    assert_eq!(one_of(m, 0), vec![string("Channel"), string("Client")]);
    assert_eq!(one_of(m, 1), vec![string("Area")]);
    let text = rendered(m, &state(m, 2, string("Area")));
    assert!(text.contains("'Shop'[Area]"), "{text}");
    assert_eq!(Some(text), planned_in("Merged Values", 2, string("Area")));
    // A value outside the list is served by no variant.
    assert!(template::render(&data_plan().inputs, m, &state(m, 2, string("Other"))).is_err());
}

#[test]
fn module_an_open_domain_is_cut_by_the_comparisons_that_can_hold_together() {
    let m = module("Tiers");
    // `p > 20` and `p > 10`: three outcomes can occur, not four.
    assert_eq!(m.variants.len(), 3);
    for case in m.variants.iter().flat_map(QueryVariant::when) {
        let outcomes: Vec<CompareOutcome> = case
            .tests
            .iter()
            .map(|t| match t {
                InputTest::Compare { outcome, .. } => *outcome,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_ne!(outcomes, vec![CompareOutcome::True, CompareOutcome::False]);
    }
    for (value, field) in [
        (-7, "Client"),
        (10, "Client"),
        (11, "Channel"),
        (20, "Channel"),
        (21, "Area"),
    ] {
        let text = rendered(m, &state(m, 11, int(value)));
        assert!(
            text.contains(&format!("'Shop'[{field}]")),
            "{value}: {text}"
        );
        assert_eq!(Some(text), planned_in("Tiers", 11, int(value)), "{value}");
    }
}

#[test]
fn module_a_dimension_with_a_column_per_value_has_a_variant_per_value() {
    let m = module("Year Dimension");
    assert_eq!(m.variants.len(), 3);
    assert_eq!(m.inputs[0].effect, ParameterEffectKind::Column);
    for year in [2022, 2024] {
        let text = rendered(m, &state(m, 1, int(year)));
        assert!(text.contains(&format!("(Pick Year = {year})")), "{text}");
        assert_eq!(Some(text), planned_in("Year Dimension", 1, int(year)));
    }
    // Every value's column is staged.
    let sql = sql();
    for year in [2022, 2023, 2024] {
        assert!(
            sql.contains(&format!("is_picked_year_pick_year_{year}")),
            "{year}"
        );
    }
}

#[test]
fn module_a_value_the_planner_blocks_is_unserved_and_the_worksheet_is_planned() {
    // Blocked under one value of the list: the worksheet plans in its saved state, and the
    // module names the value and what blocks it there.
    let w = sheet("Blocked Value");
    assert!(
        w.query.is_some() && w.blockers.is_empty(),
        "{:?}",
        w.blockers
    );
    let m = module("Blocked Value");
    assert_eq!(m.status, ModuleStatus::Partial);
    let QueryVariant::Unserved { when, constructs } = m.variants.last().unwrap() else {
        panic!("{:?}", m.variants);
    };
    assert_eq!(constructs, &vec!["function:RAWSQL_STR".to_owned()]);
    assert!(matches!(
        &when[..],
        [case] if matches!(&case.tests[..], [InputTest::OneOf { values, .. }] if *values == vec![string("Client")])
    ));
    // A run names the unserved case by the input's id and the values, never by position.
    let [case] = &when[..] else { unreachable!() };
    let [InputTest::OneOf { input, .. }] = &case.tests[..] else {
        unreachable!()
    };
    assert_eq!(
        rfm_plan::template::unserved_checks(m),
        vec![rfm_plan::template::UnservedCheck {
            check: format!("module:{input} in {{\"Client\"}}"),
            constructs: vec!["function:RAWSQL_STR".to_owned()],
        }]
    );
    assert_eq!(
        unserved(m, &state(m, 2, string("Client"))),
        vec!["function:RAWSQL_STR".to_owned()]
    );
    let blocked = planned_plan("Blocked Value", 2, string("Client")).unwrap();
    assert!(blocked.query.is_none());
    // The others are served, and nothing of the unserved state is staged.
    assert_eq!(
        Some(rendered(m, &state(m, 2, string("Area")))),
        planned_in("Blocked Value", 2, string("Area"))
    );
    assert!(!sql().contains("raw_else"));
}

#[test]
fn module_above_the_bound_serves_the_saved_state_only() {
    let w = sheet("Too Many Variants");
    assert!(
        w.query.is_some() && w.blockers.is_empty(),
        "{:?}",
        w.blockers
    );
    let m = module("Too Many Variants");
    assert_eq!(m.status, ModuleStatus::Partial);
    let served = m
        .variants
        .iter()
        .filter(|v| matches!(v, QueryVariant::Served { .. }))
        .count();
    assert_eq!(served, 1);
    for v in &m.variants[1..] {
        let QueryVariant::Unserved { constructs, .. } = v else {
            panic!("{v:?}");
        };
        assert_eq!(constructs, &vec!["parameter:variants".to_owned()]);
    }
    // One check per unserved case, each named once.
    let checks = rfm_plan::template::unserved_checks(m);
    let cases: usize = m.variants[1..].iter().map(|v| v.when().len().max(1)).sum();
    assert_eq!(checks.len(), cases);
    let names: std::collections::BTreeSet<&str> = checks.iter().map(|c| c.check.as_str()).collect();
    assert_eq!(names.len(), checks.len());
    assert_eq!(
        rendered(m, &saved_state(m)),
        rfm_plan::dax::query(w.query.as_ref().unwrap()).unwrap()
    );
}

const BOUNDED_SHEET: &str = "Too Many Variants";

fn bounded_plan(model: &SemanticModel, names: &NameMap, partial_bound: bool) -> DataPlan {
    rfm_plan::plan_with(
        model,
        names,
        &PlanOptions::default(),
        &Experiments {
            partial_bound,
            ..Experiments::default()
        },
    )
    .plan
}

fn bounded_states(plan: &DataPlan, m: &QueryModule) -> impl Iterator<Item = State> {
    let saved = template::state_of(&fixture().0, &plan.inputs, m).unwrap();
    // The full 3 x 3 x 2 product in priority order, including both states past the cut.
    [
        ("Channel", "quarter", true),
        ("Area", "quarter", true),
        ("Client", "quarter", true),
        ("Channel", "year", true),
        ("Channel", "month", true),
        ("Channel", "quarter", false),
        ("Area", "year", true),
        ("Area", "month", true),
        ("Area", "quarter", false),
        ("Client", "year", true),
        ("Client", "month", true),
        ("Client", "quarter", false),
        ("Channel", "year", false),
        ("Channel", "month", false),
        ("Area", "year", false),
        ("Area", "month", false),
        ("Client", "year", false),
        ("Client", "month", false),
    ]
    .into_iter()
    .map(move |(field, grain, value)| {
        let mut state = saved.clone();
        state.extend([
            (
                "fld:Parameters/Parameter 2".to_owned(),
                string(field).into(),
            ),
            (
                "fld:Parameters/Parameter 4".to_owned(),
                string(grain).into(),
            ),
            (
                "fld:Parameters/Parameter 6".to_owned(),
                Literal::Boolean { value }.into(),
            ),
        ]);
        state
    })
}

#[test]
fn module_partial_bound_keeps_the_nearest_sixteen_texts() {
    let (model, names) = fixture();
    let plan = bounded_plan(model, names, true);
    let w = sheet_in(&plan, BOUNDED_SHEET);
    let m = w.module.as_ref().unwrap();
    let off = bounded_plan(model, names, false);
    let saved = &sheet_in(&off, BOUNDED_SHEET)
        .module
        .as_ref()
        .unwrap()
        .variants[0];
    assert_eq!(m.status, ModuleStatus::Partial);
    assert_eq!(
        m.variants
            .iter()
            .filter(|v| matches!(v, QueryVariant::Served { .. }))
            .count(),
        16
    );
    assert_eq!(&m.variants[0], saved);

    let mut texts = std::collections::BTreeSet::new();
    for (i, state) in bounded_states(&plan, m).enumerate() {
        let model = template::with_state(model, &state).unwrap();
        let own = rfm_plan::plan_under(
            &model,
            names,
            &PlanOptions::default(),
            &Experiments::default(),
            &plan,
            &w.worksheet,
        )
        .unwrap()
        .query
        .unwrap();
        let text = rfm_plan::dax::query(&own).unwrap();
        assert!(texts.insert(text.clone()), "{state:?} shares a query text");
        let rendering = template::render(&plan.inputs, m, &state).unwrap();
        if i < 16 {
            let QueryVariant::Served { template, .. } = &m.variants[i] else {
                panic!("variant {i} is not served");
            };
            assert_eq!(
                rfm_plan::dax::render(template, &state).unwrap(),
                text,
                "{state:?}"
            );
            assert_eq!(rendering, Rendering::Query(text), "{state:?}");
        } else {
            assert_eq!(
                rendering,
                Rendering::Unserved(vec!["parameter:variants".to_owned()]),
                "{state:?}"
            );
        }
    }
}

#[test]
fn module_partial_bound_first_guard_matches_its_own_state() {
    let (model, names) = fixture();
    let plan = bounded_plan(model, names, true);
    let m = sheet_in(&plan, BOUNDED_SHEET).module.as_ref().unwrap();
    for (i, state) in bounded_states(&plan, m).enumerate() {
        let first = template::select(m, &state)
            .and_then(|selected| m.variants.iter().position(|v| std::ptr::eq(v, selected)));
        assert_eq!(first, Some(i.min(16)), "{state:?}");
    }
}

#[test]
fn module_partial_bound_can_keep_a_selecting_filter_state() {
    let filter = "[federated.shop].[none:Area:nk]";
    // This FIXED reads a staged column without context and a query value with context.
    let xml = FIXTURE
        .replace(
            "IF [Parameters].[Parameter 6] THEN SUM([Amount]) ELSE SUM([Units]) END",
            "MIN({FIXED [Area] : MAX([Amount])}) + IF [Parameters].[Parameter 6] THEN SUM([Amount]) ELSE SUM([Units]) END",
        )
        .replace(
            "<column-instance column='[Calc_Folded]'",
            "<column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />\
             <column-instance column='[Calc_Folded]'",
        )
        .replace(
            "<worksheet name='Too Many Variants'>\n      <table>\n        <view>",
            &format!(
                "<worksheet name='Too Many Variants'>\n      <table>\n        <view>\
                 <filter class='categorical' column='{filter}' context='true' filter-group='90'>\
                 <groupfilter function='member' level='[none:Area:nk]' member='&quot;North&quot;' />\
                 </filter><slices><column>{filter}</column></slices>"
            ),
        )
        .replace(
            "<zone h='3703' id='38' name='Too Many Variants' w='100000' x='0' y='133308' />",
            &format!(
                "<zone h='3703' id='38' name='Too Many Variants' w='100000' x='0' y='133308' />\
                 <zone h='3703' id='90' mode='checkdropdown' name='Too Many Variants' param='{filter}' type-v2='filter' w='100000' x='0' y='133308' />"
            ),
        );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Filter.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let names = NameMap::synthetic(&workbook);
    let plan = bounded_plan(&model, &names, true);
    let w = sheet_in(&plan, BOUNDED_SHEET);
    let m = w
        .module
        .as_ref()
        .unwrap_or_else(|| panic!("{:?}", w.blockers));
    let QueryVariant::Served { when, .. } = &m.variants[1] else {
        panic!("no second served variant");
    };
    let id = when
        .iter()
        .flat_map(|case| &case.tests)
        .find_map(|test| match test {
            InputTest::KeepsAll {
                input,
                outcome: true,
            } => Some(input.clone()),
            _ => None,
        })
        .expect("the filter (which keeps fewer rows when saved) comes before the parameters");
    let mut state = template::state_of(&model, &plan.inputs, m).unwrap();
    state.insert(id, FilterPredicate::All.into());
    let (model, options) = template::in_state(&model, &PlanOptions::default(), &state).unwrap();
    let own = rfm_plan::plan_under(
        &model,
        &names,
        &options,
        &Experiments::default(),
        &plan,
        &w.worksheet,
    )
    .unwrap()
    .query
    .unwrap();
    assert_eq!(
        template::render(&plan.inputs, m, &state).unwrap(),
        Rendering::Query(rfm_plan::dax::query(&own).unwrap())
    );
    assert_eq!(m.status, ModuleStatus::Partial);
    assert!(matches!(m.variants[16], QueryVariant::Unserved { .. }));
}

#[test]
fn module_states_that_cannot_be_enumerated_serve_the_saved_value_only() {
    // A member computed from an open parameter.
    let w = sheet("Computed Member");
    assert!(
        w.query.is_some() && w.blockers.is_empty(),
        "{:?}",
        w.blockers
    );
    let m = module("Computed Member");
    assert_eq!(m.status, ModuleStatus::Partial);
    let [
        QueryVariant::Served { when, .. },
        QueryVariant::Unserved {
            when: rest,
            constructs,
        },
    ] = &m.variants[..]
    else {
        panic!("{:?}", m.variants);
    };
    assert!(rest.is_empty());
    assert_eq!(constructs, &vec!["parameter:variants".to_owned()]);
    let saved = saved_state(m);
    assert!(
        when.iter()
            .all(|c| c.tests.iter().all(|t| template::holds(t, &saved)))
    );
    let id = m.inputs[0].input.clone();
    let mut other = saved.clone();
    let value = match saved.get(&id).and_then(InputValue::literal).unwrap() {
        Literal::Integer { value } => int(value + 1),
        Literal::Real { .. } => Literal::Real {
            value: "123.5".to_owned(),
        },
        v => panic!("{v:?}"),
    };
    other.insert(id, value.into());
    assert_eq!(unserved(m, &other), vec!["parameter:variants".to_owned()]);
}

#[test]
fn module_conformance_every_state_renders_the_planners_query() {
    let (model, names) = fixture();
    let cases = template::conformance(
        model,
        names,
        (&PlanOptions::default(), &Experiments::default()),
        data_plan(),
        &[],
    )
    .cases;
    let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
    assert!(disagree.is_empty(), "{disagree:#?}");
    // Edge values reach the planner: a hostile string, a negative number, a year boundary.
    let labels: Vec<&str> = cases.iter().map(|c| c.label.as_str()).collect();
    assert!(
        labels.iter().any(|l| l.contains("Parameter 10")),
        "{labels:?}"
    );
    assert!(
        cases.len() > data_plan().worksheets.len() * 2,
        "{}",
        cases.len()
    );
    // Unserved states are checked too: the planner blocks there, with the same constructs.
    assert!(
        cases.iter().any(|c| c
            .unserved
            .as_ref()
            .is_some_and(|u| { u.iter().any(|c| c == "function:RAWSQL_STR") })
            && c.query.is_none()),
        "{cases:#?}"
    );
}

#[test]
fn module_literal_forms_are_one_per_value() {
    let forms = template::literal_forms();
    let dax_of = |value: Literal| {
        forms
            .iter()
            .find(|f| f.value == value)
            .unwrap_or_else(|| panic!("{value:?}"))
            .dax
            .clone()
    };
    let real = |v: &str| Literal::Real {
        value: v.to_owned(),
    };
    assert_eq!(dax_of(Literal::Null).as_deref(), Some("BLANK()"));
    assert_eq!(dax_of(int(-7)).as_deref(), Some("(-7)"));
    assert_eq!(dax_of(real("0.0")).as_deref(), Some("0.0"));
    assert_eq!(dax_of(real("0")), None);
    assert_eq!(
        dax_of(string("it's \"quoted\"")).as_deref(),
        Some("\"it's \"\"quoted\"\"\"")
    );
    assert_eq!(
        dax_of(Literal::Date {
            value: "1999-12-31".to_owned()
        })
        .as_deref(),
        Some("DATE(1999, 12, 31)")
    );
}

#[test]
fn module_render_refuses_a_state_it_cannot_write() {
    let m = module("Literal In Aggregate");
    let inputs = &data_plan().inputs;
    // Not the plan's form of a real.
    let loose = state(
        m,
        3,
        Literal::Real {
            value: "0".to_owned(),
        },
    );
    assert!(template::render(inputs, m, &loose).is_err());
    // Another type.
    assert!(template::render(inputs, m, &state(m, 3, int(1))).is_err());
    // No value.
    assert!(template::render(inputs, m, &State::new()).is_err());
}

#[test]
fn module_an_optional_group_is_written_only_where_its_tests_hold() {
    // No parameter writes one; the rule is fixed now so a later input's group needs none.
    let text = |t: &str| TemplateSegment::Text { text: t.to_owned() };
    let template = rfm_ir::plan::QueryTemplate {
        segments: vec![
            text("A"),
            TemplateSegment::Optional {
                when: vec![InputTest::OneOf {
                    input: "p".to_owned(),
                    values: vec![int(1)],
                }],
                segments: vec![
                    text("["),
                    TemplateSegment::Slot {
                        input: "p".to_owned(),
                        form: rfm_ir::plan::SlotForm::Literal,
                    },
                    text("]"),
                ],
            },
            text("B"),
        ],
    };
    let at = |v| State::from([("p".to_owned(), int(v).into())]);
    assert_eq!(rfm_plan::dax::render(&template, &at(1)).unwrap(), "A[1]B");
    assert_eq!(rfm_plan::dax::render(&template, &at(2)).unwrap(), "AB");
}

#[test]
fn module_under_a_deviation_is_the_saved_plan_only() {
    let deviated = plan_with(Some(Deviation::ParameterOtherBranch)).plan;
    let w = sheet_in(&deviated, "Switch Field");
    assert_eq!(w.module.as_ref().unwrap().variants.len(), 1);
}

#[test]
fn a_fused_group_serves_in_each_state_the_members_whose_own_modules_serve_it() {
    use rfm_ir::plan::{FusedStatus, FusedVariant};
    let plan = data_plan();
    let blocked = &sheet("Blocked Value").worksheet;
    let group = plan
        .fused
        .iter()
        .find(|f| f.members.iter().any(|m| &m.worksheet == blocked))
        .expect("Blocked Value is fused in the saved state");
    let module = group.module.as_ref().unwrap();
    assert_eq!(module.status, FusedStatus::Partial);
    let served: Vec<Vec<&str>> = module
        .variants
        .iter()
        .filter_map(|v| match v {
            FusedVariant::Fused { members, .. } => Some(
                members
                    .iter()
                    .map(|m| {
                        plan.worksheets
                            .iter()
                            .find(|w| w.worksheet == m.worksheet)
                            .unwrap()
                            .name
                            .as_str()
                    })
                    .collect(),
            ),
            FusedVariant::Unfused { .. } => None,
        })
        .collect();
    // Saved state first, with every member; a state where Blocked Value's own module is unserved
    // fuses the others.
    let all = group.members.len();
    assert!(all >= 3, "{served:?}");
    assert_eq!(served[0].len(), all, "{served:?}");
    assert!(
        served
            .iter()
            .any(|s| s.len() == all - 1 && !s.contains(&"Blocked Value")),
        "{served:?}"
    );
    // A group that fuses only in some states ends with an unfused variant for the others.
    assert!(
        plan.fused
            .iter()
            .filter_map(|f| f.module.as_ref())
            .any(|m| {
                matches!(m.variants.last(), Some(FusedVariant::Unfused { .. }))
                    && m.status == FusedStatus::Partial
            })
    );
}

/// The fixture with a worksheet per `(name, parameters, formula)` on the dashboard beside Else
/// Value: its view (Area by a measure), the measure's formula given, reading the parameters.
fn with_measures(sheets: &[(&str, &[u8], &str)]) -> String {
    let mut xml = FIXTURE.replace("\r\n", "\n");
    let anchor = "<column caption='Else Amount' datatype='real' name='[Calc_ElseAmount]'";
    let at = xml.find(anchor).unwrap();
    let mut columns = String::new();
    let mut worksheets = String::new();
    let mut windows = String::new();
    let mut zones = String::new();
    for (k, (name, parameters, formula)) in sheets.iter().enumerate() {
        let calc = format!("Calc_Fuse{k}");
        let column = format!(
            "<column caption='{name}' datatype='real' name='[{calc}]' role='measure' \
             type='quantitative'>\n          <calculation class='tableau' formula='{formula}' />\n        \
             </column>\n      "
        );
        columns.push_str(&column);
        let mut declared = String::new();
        for parameter in *parameters {
            let open = format!("name='[Parameter {parameter}]' param-domain-type");
            let start = xml[..xml.find(&open).unwrap()].rfind("<column ").unwrap();
            let end = start + xml[start..].find("</column>").unwrap() + "</column>".len();
            declared.push_str(&xml[start..end]);
            declared.push_str("\n            ");
        }
        write!(
            worksheets,
            "<worksheet name='{name}'>\n      <table>\n        <view>\n          <datasources>\n            \
             <datasource caption='Shop' name='federated.shop' />\n            <datasource name='Parameters' />\n          \
             </datasources>\n          <datasource-dependencies datasource='Parameters'>\n            {declared}\
             </datasource-dependencies>\n          <datasource-dependencies datasource='federated.shop'>\n            \
             <column datatype='string' name='[Area]' role='dimension' type='nominal' />\n            \
             <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />\n            \
             <column aggregation='Sum' datatype='integer' name='[Units]' role='measure' type='quantitative' />\n            \
             {column}<column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />\n            \
             <column-instance column='[{calc}]' derivation='User' name='[usr:{calc}:qk]' pivot='key' type='quantitative' />\n          \
             </datasource-dependencies>\n          <aggregation value='true' />\n        </view>\n        <style />\n        \
             <panes>\n          <pane>\n            <view>\n              <breakdown value='auto' />\n            </view>\n            \
             <mark class='Bar' />\n          </pane>\n        </panes>\n        <rows>[federated.shop].[none:Area:nk]</rows>\n        \
             <cols>[federated.shop].[usr:{calc}:qk]</cols>\n      </table>\n    </worksheet>\n    "
        )
        .unwrap();
        write!(
            windows,
            "\n    <window class='worksheet' hidden='true' name='{name}' />"
        )
        .unwrap();
        write!(
            zones,
            "\n          <zone h='3703' id='{}' name='{name}' w='100000' x='0' y='92575' />",
            900 + k
        )
        .unwrap();
    }
    xml.insert_str(at, &columns);
    let sheet = "<worksheet name='Else Value'>";
    let at = xml.find(sheet).unwrap();
    xml.insert_str(at, &worksheets);
    let window = "<window class='worksheet' hidden='true' name='Else Value' />";
    let zone = "<zone h='3703' id='27' name='Else Value' w='100000' x='0' y='92575' />";
    assert!(xml.contains(window) && xml.contains(zone));
    xml.replacen(window, &format!("{window}{windows}"), 1)
        .replacen(zone, &format!("{zone}{zones}"), 1)
}

/// The plan of `xml`, its model and names.
fn planned_xml(xml: &str) -> (SemanticModel, NameMap, DataPlan) {
    planned_xml_with(xml, &PlanOptions::default())
}

/// [`planned_xml`] under `options`.
fn planned_xml_with(xml: &str, options: &PlanOptions) -> (SemanticModel, NameMap, DataPlan) {
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Params.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let names = NameMap::synthetic(&workbook);
    let plan = plan(&model, &names, options).plan;
    (model, names, plan)
}

/// Fusion over modules, bounded (`docs/spikes/fusion.md`): a group with more fused variants than
/// a module keeps (16) leaves the states of the rest unfused, though its members' plans still
/// share a query there. The bound is the planner's decision ([`rfm_plan::fused_under`]): the
/// module that renders it conforms in every state checked, and the run's check reads the same.
/// Two members over the same four parameters, each with 16 texts (four measures folded to one
/// branch), fuse in 24 ways: Breakdown splits them three ways, each member's test two.
#[test]
fn a_fused_group_past_its_bounds_is_unfused_by_the_planner_as_by_its_module() {
    use rfm_ir::plan::FusedVariant;
    let folded = |p: u8, test: &str| {
        format!("(IF [Parameters].[Parameter {p}]{test} THEN SUM([Amount]) ELSE SUM([Units]) END)")
    };
    let rest = [
        folded(6, ""),
        folded(7, " = &quot;plain&quot;"),
        folded(3, " &gt; 2"),
    ]
    .join(" + ");
    let a = format!("{} + {rest}", folded(2, " = &quot;Area&quot;"));
    let b = format!("{} + {rest}", folded(2, " = &quot;Channel&quot;"));
    let params: &[u8] = &[2, 3, 6, 7];
    let sheets = [
        ("Fuse A", params, a.as_str()),
        ("Fuse B", params, b.as_str()),
    ];
    let (model, names, plan) = planned_xml(&with_measures(&sheets));
    let name_of = |m: &rfm_ir::plan::FusedMember| {
        plan.worksheets
            .iter()
            .find(|w| w.worksheet == m.worksheet)
            .map(|w| w.name.as_str())
    };
    for name in ["Fuse A", "Fuse B"] {
        let w = sheet_in(&plan, name);
        let module = w.module.as_ref().unwrap();
        assert_eq!(module.status, ModuleStatus::Complete, "{name}");
        assert_eq!(module.variants.len(), 16, "{name}");
    }
    let group = plan
        .fused
        .iter()
        .find(|f| f.members.iter().any(|m| name_of(m) == Some("Fuse A")))
        .expect("Fuse A is fused");
    let mut members: Vec<&str> = group.members.iter().filter_map(name_of).collect();
    members.sort_unstable();
    assert_eq!(members, ["Fuse A", "Fuse B"]);
    let module = group.module.as_ref().unwrap();
    let fused = module
        .variants
        .iter()
        .filter(|v| matches!(v, FusedVariant::Fused { .. }))
        .count();
    assert_eq!(fused, 16);
    assert!(matches!(
        module.variants.last(),
        Some(FusedVariant::Unfused { .. })
    ));
    let rules = (&PlanOptions::default(), &Experiments::default());
    let (cases, _) = template::fused_conformance(&model, &names, rules, &plan, &[]);
    let ours: Vec<_> = cases.iter().filter(|c| c.fused == group.name).collect();
    let disagree: Vec<_> = ours.iter().filter(|c| !c.agrees()).collect();
    assert!(disagree.is_empty(), "{disagree:#?}");
    // Unfused states are checked, and in them both members still serve the state: the bound
    // leaves them unfused, not the members.
    let unfused: Vec<&State> = ours
        .iter()
        .filter(|c| c.query.is_none() && c.rendered.is_none())
        .map(|c| &c.state)
        .collect();
    assert!(!unfused.is_empty());
    for state in &unfused {
        for name in ["Fuse A", "Fuse B"] {
            let module = sheet_in(&plan, name).module.as_ref().unwrap();
            assert!(
                matches!(
                    template::select(module, state),
                    Some(QueryVariant::Served { .. })
                ),
                "{name}: {state:?}"
            );
        }
    }
}

fn check_partial_bound_fusion(action: bool) {
    let tail = " + (IF [Parameters].[Parameter 3] &gt; 2 THEN SUM([Amount]) ELSE SUM([Units]) END)\
        + (IF [Parameters].[Parameter 6] THEN SUM([Amount]) ELSE SUM([Units]) END)\
        + (IF [Parameters].[Parameter 7] = &quot;plain&quot; THEN SUM([Amount]) ELSE SUM([Units]) END)";
    let a = format!(
        "(IF [Parameters].[Parameter 2] = &quot;Area&quot; THEN SUM([Amount])\
         ELSEIF [Parameters].[Parameter 2] = &quot;Channel&quot; THEN SUM([Units])\
         ELSE MAX([Amount]) END){tail}"
    );
    let peer = |value| {
        format!(
            "(IF [Parameters].[Parameter 2] = &quot;{value}&quot; THEN MIN([Amount]) ELSE MIN([Units]) END){tail}"
        )
    };
    let params = &[2, 3, 6, 7];
    let mut xml = with_measures(&[
        ("Fuse A", params, &a),
        ("Fuse B", params, &peer("Area")),
        ("Fuse C", params, &peer("Channel")),
    ]);
    if action {
        xml = xml.replace(
            "<worksheets>",
            "<actions><action caption='Action1_PICK' name='[Action1_PICK]'>\
             <activation auto-clear='true' type='on-select' />\
             <source dashboard='Board' type='sheet' worksheet='Fuse B' />\
             <command command='tsc:tsl-filter'><param name='special-fields' value='all' />\
             <param name='target' value='Fuse A' /></command></action></actions><worksheets>",
        );
    }
    let (model, names, off) = planned_xml(&xml);
    let on = bounded_plan(&model, &names, true);
    let a = &sheet_in(&off, "Fuse A").worksheet;
    let group = |plan: &DataPlan| {
        plan.fused
            .iter()
            .position(|f| f.members.iter().any(|m| &m.worksheet == a))
            .expect("Fuse A is fused in the saved state")
    };
    let old = &off.fused[group(&off)];
    let new = &on.fused[group(&on)];
    assert_eq!(old.members.len(), 3);
    let own = sheet_in(&on, "Fuse A").module.as_ref().unwrap();
    assert_eq!(
        own.variants
            .iter()
            .filter(|v| matches!(v, QueryVariant::Served { .. }))
            .count(),
        16
    );
    let saved_only = sheet_in(&off, "Fuse A").module.as_ref().unwrap();
    let options = PlanOptions::default();
    let (cases, _) = template::fused_conformance(
        &model,
        &names,
        (&options, &Experiments::default()),
        &off,
        &[],
    );
    let action_id = action.then(|| {
        &own.inputs
            .iter()
            .find(|i| i.input.starts_with("action:"))
            .expect("action on Fuse A")
            .input
    });
    let state = cases
        .iter()
        .filter(|c| c.fused == old.name)
        .map(|c| {
            let mut s = c.state.clone();
            if let Some(id) = action_id {
                s.insert(id.clone(), FilterPredicate::Empty.into());
            }
            s
        })
        .find(|s| {
            matches!(
                template::render_fused(&off.inputs, old.module.as_ref().unwrap(), s),
                Ok(template::FusedRendering::Query { members, .. }) if members.len() == 2
            ) && matches!(
                template::render(&on.inputs, own, s),
                Ok(Rendering::Query(_))
            ) && matches!(
                template::render(&off.inputs, saved_only, s),
                Ok(Rendering::Unserved(_))
            )
        })
        .expect("a newly served state where main still fuses the two peers");
    let after = template::render_fused(&on.inputs, new.module.as_ref().unwrap(), &state);
    let variants = |plan: &DataPlan, state: &State| {
        old.members
            .iter()
            .map(|member| {
                let module = plan
                    .worksheets
                    .iter()
                    .find(|w| w.worksheet == member.worksheet)
                    .unwrap()
                    .module
                    .as_ref()
                    .unwrap();
                template::select(module, state).and_then(|v| {
                    module
                        .variants
                        .iter()
                        .position(|candidate| std::ptr::eq(v, candidate))
                        .map(|index| {
                            (
                                index,
                                match v {
                                    QueryVariant::Served { .. } => "served",
                                    QueryVariant::Unserved { .. } => "unserved",
                                    QueryVariant::Empty { .. } => "empty",
                                },
                            )
                        })
                })
            })
            .collect::<Vec<_>>()
    };
    assert!(
        old.module == new.module,
        "fusion changed: {} → {} variants\nstate {state:?}\noff variants {:?}, fused {:?}\non variants {:?}, fused {after:?}",
        old.module.as_ref().unwrap().variants.len(),
        new.module.as_ref().unwrap().variants.len(),
        variants(&off, &state),
        template::render_fused(&off.inputs, old.module.as_ref().unwrap(), &state),
        variants(&on, &state)
    );
    let experiments = Experiments {
        partial_bound: true,
        ..Experiments::default()
    };
    let (on_cases, _) =
        template::fused_conformance(&model, &names, (&options, &experiments), &on, &[]);
    let off_cases: Vec<_> = cases.iter().filter(|c| c.fused == old.name).collect();
    let on_cases: Vec<_> = on_cases.iter().filter(|c| c.fused == new.name).collect();
    assert_eq!(off_cases.len(), on_cases.len());
    for (off_case, on_case) in off_cases.into_iter().zip(on_cases) {
        assert_eq!(off_case.state, on_case.state);
        assert!(
            off_case.query == on_case.query
                && off_case.members == on_case.members
                && off_case.problem == on_case.problem,
            "fused reference changed in state {}\noff variants {:?}, members {:?}, result {:?}\non variants {:?}, members {:?}, result {:?}",
            off_case.label,
            variants(&off, &off_case.state),
            off_case.members,
            off_case.query,
            variants(&on, &on_case.state),
            on_case.members,
            on_case.query,
        );
    }
}

#[test]
fn partial_bound_fusion_keeps_peers_with_a_filter_on_the_bounded_member() {
    check_partial_bound_fusion(true);
}

#[test]
fn partial_bound_fusion_keeps_peers_when_new_outcomes_would_fill_the_bound() {
    // The 16 served states of A each give a fused outcome; the other states give more from B/C.
    check_partial_bound_fusion(false);
}

/// Plans the fixture with each `(from, to)` replacement applied to the whole document (every
/// copy of a parameter's column, in the parameters' data source and in each worksheet's
/// dependencies).
fn edited(edits: &[(&str, &str)]) -> (SemanticModel, NameMap) {
    let mut xml = FIXTURE.replace("\r\n", "\n");
    for (from, to) in edits {
        assert!(xml.contains(from), "the fixture has no {from}");
        xml = xml.replace(from, to);
    }
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Params.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    (
        rfm_resolve::resolve(&workbook).model,
        NameMap::synthetic(&workbook),
    )
}

fn plan_edited(edits: &[(&str, &str)]) -> Planning {
    let (model, names) = edited(edits);
    plan(&model, &names, &PlanOptions::default())
}

/// The plan's input for parameter `n`, with its domain and its unread notes.
fn parameter_input(plan: &DataPlan, n: u8) -> (&ParameterDomain, &Literal, Vec<&str>) {
    let id = format!("Parameter {n}");
    plan.inputs
        .iter()
        .find_map(|i| match i {
            PlanInput::Parameter {
                id: input,
                domain,
                default,
                unread,
                ..
            } if input.ends_with(&format!("/{id}")) => Some((
                domain,
                default,
                unread.iter().map(|u| u.construct.as_str()).collect(),
            )),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no input for {id}"))
}

fn pln0113(planning: &Planning) -> Vec<&str> {
    planning
        .diagnostics
        .iter()
        .filter(|d| d.code == rfm_plan::codes::UNREAD_PARAMETER)
        .map(|d| d.message.as_str())
        .collect()
}

const BREAKDOWN_MEMBERS: &str = "<members>
          <member value='&quot;Area&quot;' />
          <member value='&quot;Channel&quot;' />
          <member value='&quot;Client&quot;' />
        </members>";

/// Domains the document does not hold: a list saved with aliases and no members is the saved
/// value alone (Tableau offers nothing else), never an empty list a viewer's own default falls
/// outside of; the plan says so as a note and a warning, and the worksheets still plan.
#[test]
fn domain_a_list_with_aliases_and_no_members_is_its_saved_value() {
    let planning = plan_edited(&[(
        BREAKDOWN_MEMBERS,
        "<aliases>
          <alias key='&quot;Area&quot;' value='By area' />
          <alias key='&quot;Channel&quot;' value='By channel' />
          <alias key='&quot;Client&quot;' value='By client' />
        </aliases>",
    )]);
    let (domain, default, unread) = parameter_input(&planning.plan, 2);
    assert_eq!(
        domain,
        &ParameterDomain::List {
            values: vec![Literal::String {
                value: "Channel".to_owned()
            }]
        }
    );
    assert_eq!(
        default,
        &Literal::String {
            value: "Channel".to_owned()
        }
    );
    assert_eq!(unread, ["parameter:emptyList"]);
    assert_eq!(pln0113(&planning).len(), 1);
    // Nothing that planned with the members is lost to the missing list.
    let planned = |p: &DataPlan| p.worksheets.iter().filter(|w| w.query.is_some()).count();
    assert_eq!(planned(&planning.plan), planned(data_plan()));
    // The saved fixture reads every member and writes no note.
    let (_, _, unread) = parameter_input(data_plan(), 2);
    assert!(unread.is_empty());
}

/// A list or range read from a field when the workbook opens, with nothing of it saved, is any
/// value of the type, and a column per its value is the saved value's alone.
#[test]
fn domain_and_value_read_from_a_field_are_noted() {
    let planning = plan_edited(&[
        (BREAKDOWN_MEMBERS, ""),
        (
            "name='[Parameter 2]' param-domain-type='list'",
            "name='[Parameter 2]' param-domain-type='list' source-field='[federated.shop].[Channel]'",
        ),
        (
            "name='[Parameter 5]' param-domain-type='range'",
            "name='[Parameter 5]' param-domain-type='range' source-field='[federated.shop].[Amount]'",
        ),
    ]);
    let (domain, _, unread) = parameter_input(&planning.plan, 2);
    assert_eq!(domain, &ParameterDomain::Any);
    assert_eq!(unread, ["parameter:fieldDomain"]);
    let (domain, _, unread) = parameter_input(&planning.plan, 5);
    assert!(
        matches!(domain, ParameterDomain::Range { max: Some(_), .. }),
        "the bounds the document saved from the field are kept: {domain:?}"
    );
    assert_eq!(unread, ["parameter:fieldDomain"]);
    let messages = pln0113(&planning);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[federated.shop].[Channel]")),
        "{messages:?}"
    );
}

/// A value Tableau reads from a field when the workbook opens need not be the one saved, and the
/// document does not hold it: every worksheet that reads the parameter is blocked by name
/// (`parameter:fieldDefault`), each of them planned with the value saved, and every other
/// worksheet plans with the same text.
#[test]
fn a_value_read_from_a_field_blocks_the_worksheets_that_read_it() {
    let saved = data_plan();
    let edits = [(
        "name='[Parameter 5]' param-domain-type='range'",
        "name='[Parameter 5]' param-domain-type='range' default-value-field='[federated.shop].[Amount]'",
    )];
    let planning = plan_edited(&edits);
    let blocked: Vec<&WorksheetPlan> = planning
        .plan
        .worksheets
        .iter()
        .filter(|w| {
            w.blockers
                .iter()
                .any(|b| b.construct == "parameter:fieldDefault")
        })
        .collect();
    assert!(!blocked.is_empty(), "nothing blocked");
    for w in &blocked {
        assert!(sheet_in(saved, &w.name).query.is_some(), "{}", w.name);
        assert!(w.query.is_none(), "{}", w.name);
        let message = &w
            .blockers
            .iter()
            .find(|b| b.construct == "parameter:fieldDefault")
            .unwrap()
            .message;
        assert!(message.contains("[federated.shop].[Amount]"), "{message}");
    }
    for w in &saved.worksheets {
        let mine = sheet_in(&planning.plan, &w.name);
        if blocked.iter().all(|b| b.name != w.name) {
            assert_eq!(mine.query, w.query, "{}", w.name);
        }
    }
    let (model, _) = edited(&edits);
    let field = NodeId::parse("fld:Parameters/Parameter 5").unwrap();
    let Some(PlanInput::Parameter { unread, .. }) = rfm_plan::parameter_input(&model, &field)
    else {
        panic!("Parameter 5 has no input");
    };
    let notes: Vec<&str> = unread.iter().map(|u| u.construct.as_str()).collect();
    assert_eq!(notes, ["parameter:fieldDefault"]);
    assert!(
        planning
            .plan
            .worksheets
            .iter()
            .filter_map(|w| w.module.as_ref())
            .flat_map(|m| &m.inputs)
            .all(|i| !i.input.ends_with("/Parameter 5")),
        "a module reads Parameter 5"
    );
}

/// The fixture with a calculation `formula` of type `datatype` added to its data source, as the
/// field Parameter 5 (an integer range) opens on, planned under `deviation`.
fn plan_opening_on(formula: &str, datatype: &str, deviation: Option<Deviation>) -> DataPlan {
    let units = "<column aggregation='Sum' datatype='integer' name='[Units]' role='measure' \
                 type='quantitative' />";
    let calc = format!(
        "{units}<column caption='Opening Field' datatype='{datatype}' name='[Calc_Opening]' \
         role='dimension' type='nominal'><calculation class='tableau' formula='{formula}' \
         /></column>"
    );
    let xml = FIXTURE
        .replace("\r\n", "\n")
        .replacen(units, &calc, 1)
        .replace(
            "name='[Parameter 5]' param-domain-type='range'",
            "name='[Parameter 5]' param-domain-type='range' \
             default-value-field='[federated.shop].[Calc_Opening]'",
        );
    planned_xml_with(
        &xml,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
    )
    .2
}

/// The worksheets of `plan` blocked by `parameter:fieldDefault`, by name, with the message.
fn field_default_blocked(plan: &DataPlan) -> Vec<(&str, &str)> {
    plan.worksheets
        .iter()
        .flat_map(|w| {
            w.blockers
                .iter()
                .filter(|b| b.construct == "parameter:fieldDefault")
                .map(|b| (w.name.as_str(), b.message.as_str()))
        })
        .collect()
}

/// The input of Parameter 5 in `plan`, with its opening query.
fn opening_of(plan: &DataPlan) -> Option<&rfm_ir::plan::OpeningQuery> {
    plan.inputs.iter().find_map(|i| match i {
        PlanInput::Parameter { id, opening, .. } if id.ends_with("/Parameter 5") => {
            opening.as_deref()
        }
        _ => None,
    })
}

/// A value read when the workbook opens from a field that is one value over its whole data
/// source (a FIXED with no dimension) is read by an opening query: the field alone as one
/// group-by column of its table, and nothing else. The worksheets that read the parameter plan
/// under the value given, with the text they have with the value saved, and the note says the
/// app opens on the query's value.
#[test]
fn a_value_read_from_a_whole_table_field_is_read_by_an_opening_query() {
    let saved = data_plan();
    let plan = plan_opening_on("{FIXED : MAX([Units])}", "integer", None);
    assert!(
        field_default_blocked(&plan).is_empty(),
        "{:?}",
        field_default_blocked(&plan)
    );
    let opening = opening_of(&plan).expect("Parameter 5 has an opening query");
    assert_eq!(opening.plan.group_by.len(), 1);
    assert!(opening.plan.measures.is_empty() && opening.plan.filters.is_empty());
    let column = opening
        .plan
        .result
        .iter()
        .find(|r| r.name == opening.column)
        .expect("the column is a result column");
    assert_eq!(column.value_type, rfm_ir::plan::ScalarType::Integer);
    let dax = rfm_plan::dax::query(&opening.plan).unwrap();
    assert!(dax.contains("SUMMARIZECOLUMNS"), "{dax}");
    let readers: Vec<&WorksheetPlan> = plan
        .worksheets
        .iter()
        .filter(|w| {
            w.parameters
                .iter()
                .any(|p| p.parameter.as_str().ends_with("/Parameter 5"))
        })
        .collect();
    assert!(!readers.is_empty(), "nothing reads Parameter 5");
    for w in readers {
        assert_eq!(w.query, sheet_in(saved, &w.name).query, "{}", w.name);
    }
    let unread = plan
        .inputs
        .iter()
        .find_map(|i| match i {
            PlanInput::Parameter { id, unread, .. } if id.ends_with("/Parameter 5") => Some(unread),
            _ => None,
        })
        .unwrap();
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].construct, "parameter:fieldDefault");
    assert!(
        unread[0].message.contains("opening query"),
        "{}",
        unread[0].message
    );
}

/// A field that nests FIXED expressions with no dimension, `MAX` of a function of one inside
/// another, is one value over its whole data source: the extreme of one value over the rows is
/// that value, so the opening query reads the function of the inner value, a window over the
/// whole table, as one group-by column; the readers plan under the value given, as for one
/// FIXED expression.
#[test]
fn a_nested_fixed_field_with_no_dimension_is_read_by_an_opening_query() {
    let saved = data_plan();
    let plan = plan_opening_on(
        "{FIXED : MAX(YEAR({FIXED : MAX([Sold On])}))}",
        "integer",
        None,
    );
    assert!(
        field_default_blocked(&plan).is_empty(),
        "{:?}",
        field_default_blocked(&plan)
    );
    let opening = opening_of(&plan).expect("Parameter 5 has an opening query");
    assert_eq!(opening.plan.group_by.len(), 1);
    assert!(opening.plan.measures.is_empty() && opening.plan.filters.is_empty());
    let grouped = &opening.plan.group_by[0].column;
    let derived = plan
        .designs
        .iter()
        .flat_map(|d| &d.tables)
        .flat_map(|t| &t.columns)
        .find(|c| &c.name == grouped)
        .expect("the grouped column is derived");
    let text = serde_json::to_string(&derived.definition).unwrap();
    assert!(
        text.contains(r#""part":"year""#) && text.contains(r#""kind":"window""#),
        "{text}"
    );
    assert!(!text.contains("partitionBy"), "{text}");
    assert_eq!(
        text.matches(r#""kind":"window""#).count(),
        1,
        "the outer MAX is not a window: {text}"
    );
    for w in plan.worksheets.iter().filter(|w| {
        w.parameters
            .iter()
            .any(|p| p.parameter.as_str().ends_with("/Parameter 5"))
    }) {
        assert_eq!(w.query, sheet_in(saved, &w.name).query, "{}", w.name);
    }
}

/// A field that is not one value over its whole data source, or whose value is not the model's
/// when the workbook opens, or not of the parameter's type, has no opening query: every
/// worksheet that reads the parameter stays blocked (`parameter:fieldDefault`), and the message
/// says why.
#[test]
fn a_field_of_another_shape_has_no_opening_and_blocks_its_readers() {
    let cases = [
        ("MAX([Units])", "integer", "not a FIXED with no dimension"),
        (
            "{FIXED [Area] : MAX([Units])}",
            "integer",
            "not a FIXED with no dimension",
        ),
        (
            "{FIXED : MAX(IF [Parameters].[Parameter 1] &gt; 0 THEN [Units] END)}",
            "integer",
            "reads a parameter, the clock or the viewer",
        ),
        (
            "{FIXED : MAX(IF TODAY() &gt; [Sold On] THEN [Units] END)}",
            "integer",
            "reads a parameter, the clock or the viewer",
        ),
        (
            "{FIXED : MAX(YEAR({FIXED [Area] : MAX([Sold On])}))}",
            "integer",
            "nests a level-of-detail expression",
        ),
        (
            "{FIXED : SUM(YEAR({FIXED : MAX([Sold On])}))}",
            "integer",
            "nests a level-of-detail expression",
        ),
        (
            "{FIXED : MAX(YEAR([Sold On]) - YEAR({FIXED : MAX([Sold On])}))}",
            "integer",
            "not one value over the whole table",
        ),
        ("{FIXED : MAX([Client])}", "string", "not the parameter's"),
    ];
    for (formula, datatype, why) in cases {
        let plan = plan_opening_on(formula, datatype, None);
        assert!(opening_of(&plan).is_none(), "{formula}");
        let blocked = field_default_blocked(&plan);
        assert!(!blocked.is_empty(), "{formula}: nothing blocked");
        for (name, message) in blocked {
            assert!(message.contains(why), "{formula}: {name}: {message}");
        }
    }
}

/// The deliberate violation `open-on-saved-value` emits no opening query: the worksheets that
/// read the parameter plan under the value given, and the app opens on the value saved.
#[test]
fn opening_on_the_saved_value_is_a_deliberate_violation() {
    let plan = plan_opening_on(
        "{FIXED : MAX([Units])}",
        "integer",
        Some(Deviation::OpenOnSavedValue),
    );
    assert!(opening_of(&plan).is_none());
    assert!(field_default_blocked(&plan).is_empty());
    let honest = plan_opening_on("{FIXED : MAX([Units])}", "integer", None);
    for w in &honest.worksheets {
        assert_eq!(sheet_in(&plan, &w.name).query, w.query, "{}", w.name);
    }
}

/// A list read from a field with nothing of it saved, in a column per value (P3): the saved
/// value's column is planned, so every worksheet that planned with the members still plans with
/// the same text, and a module whose column the parameter decides serves the saved state and
/// leaves the others unserved, since the values the field holds are not in the document.
#[test]
fn a_column_per_value_of_a_field_domain_is_the_saved_values_alone() {
    let planning = plan_edited(&[
        ("<member value='2022' />", ""),
        ("<member value='2023' />", ""),
        ("<member value='2024' />", ""),
        (
            "name='[Parameter 1]' param-domain-type='list'",
            "name='[Parameter 1]' param-domain-type='list' source-field='[federated.shop].[Amount]'",
        ),
    ]);
    let (domain, _, unread) = parameter_input(&planning.plan, 1);
    assert_eq!(domain, &ParameterDomain::Any);
    assert_eq!(unread, ["parameter:fieldDomain"]);
    let saved = data_plan();
    let mut columns = 0;
    for w in &saved.worksheets {
        let mine = sheet_in(&planning.plan, &w.name);
        assert_eq!(mine.query, w.query, "{}", w.name);
        let saved_template =
            |p: &WorksheetPlan| match p.module.as_ref().and_then(|m| m.variants.first()) {
                Some(QueryVariant::Served { template, .. }) => Some(template.clone()),
                _ => None,
            };
        assert_eq!(saved_template(mine), saved_template(w), "{}", w.name);
        let Some(module) = &mine.module else { continue };
        let column = module
            .inputs
            .iter()
            .any(|i| i.input.ends_with("/Parameter 1") && i.effect == ParameterEffectKind::Column);
        if column {
            columns += 1;
            assert!(
                matches!(module.variants.first(), Some(QueryVariant::Served { .. }))
                    && matches!(module.variants.last(), Some(QueryVariant::Unserved { .. })),
                "{}: {module:?}",
                w.name
            );
        }
    }
    assert!(columns > 0, "no module's column is decided by Parameter 1");
}

/// A range read from a field with no bound saved stays open, as a range with no bound does: the
/// forms computed per query, which serve each value, are taken where they apply, and every
/// worksheet plans (or blocks) exactly as for the same range without the field.
#[test]
fn a_range_read_from_a_field_with_no_bound_is_open() {
    let range = |field: &str| {
        plan_edited(&[
            ("<member value='2022' />", ""),
            ("<member value='2023' />", ""),
            ("<member value='2024' />", ""),
            (
                "name='[Parameter 1]' param-domain-type='list'",
                &format!("name='[Parameter 1]' param-domain-type='range'{field}"),
            ),
        ])
    };
    let read = range(" source-field='[federated.shop].[Amount]'");
    let open = range("");
    let (_, _, unread) = parameter_input(&read.plan, 1);
    assert_eq!(unread, ["parameter:fieldDomain"]);
    let shown = |w: &WorksheetPlan| {
        let blockers: Vec<_> = w.blockers.iter().map(|b| &b.construct).collect();
        format!("{:?}\n{:?}\n{blockers:?}", w.query, w.module)
    };
    for w in &open.plan.worksheets {
        assert_eq!(shown(sheet_in(&read.plan, &w.name)), shown(w), "{}", w.name);
    }
    assert!(
        open.plan.worksheets.iter().any(|w| w
            .parameters
            .iter()
            .any(|p| p.parameter.as_str().ends_with("/Parameter 1"))),
        "no worksheet reads Parameter 1"
    );
}

/// A list read from a field keeps the members the document saved from it, as main read them, and
/// a saved value those members lack is added (the control holds it): not refused, since
/// Tableau's own list is refreshed from the field when the workbook opens.
#[test]
fn a_list_read_from_a_field_keeps_its_saved_members_and_value() {
    let planning = plan_edited(&[(
        "name='[Parameter 1]' param-domain-type='list' role='measure' type='quantitative' value='2023'>\n        <calculation class='tableau' formula='2023' />",
        "name='[Parameter 1]' param-domain-type='list' role='measure' type='quantitative' value='2030' source-field='[federated.shop].[Amount]'>\n        <calculation class='tableau' formula='2030' />",
    )]);
    let (domain, _, unread) = parameter_input(&planning.plan, 1);
    let ParameterDomain::List { values } = domain else {
        panic!("a list: {domain:?}");
    };
    let values: Vec<String> = values
        .iter()
        .map(|v| match v {
            Literal::Integer { value } => value.to_string(),
            other => panic!("an integer: {other:?}"),
        })
        .collect();
    assert_eq!(values, ["2022", "2023", "2024", "2030"]);
    assert_eq!(unread, ["parameter:fieldDomain"]);
    assert!(
        planning.plan.worksheets.iter().all(|w| w
            .blockers
            .iter()
            .all(|b| b.construct != "parameter:default")),
        "a field's list is not refused"
    );
}

/// A saved value outside its own domain is refused by name at plan time: the worksheets that
/// read it block on `parameter:default`, so no module is written that the app would reject on
/// load.
#[test]
fn a_default_outside_its_domain_blocks_the_worksheets_that_read_it() {
    let saved = data_plan();
    for (edits, n) in [
        (
            vec![(
                "value='5'>\n        <calculation class='tableau' formula='5' />\n        <range granularity='1' max='20'",
                "value='50'>\n        <calculation class='tableau' formula='50' />\n        <range granularity='1' max='20'",
            )],
            5,
        ),
        (
            vec![(
                "param-domain-type='list' role='measure' type='quantitative' value='2023'",
                "param-domain-type='list' role='measure' type='quantitative' value='2030'",
            )],
            1,
        ),
    ] {
        let planning = plan_edited(&edits);
        let blocked: Vec<&str> = planning
            .plan
            .worksheets
            .iter()
            .filter(|w| {
                w.blockers
                    .iter()
                    .any(|b| b.construct == "parameter:default")
            })
            .map(|w| w.name.as_str())
            .collect();
        assert!(!blocked.is_empty(), "Parameter {n}: nothing blocked");
        // Each of them planned with the saved value inside the domain.
        for name in &blocked {
            assert!(sheet_in(saved, name).query.is_some(), "{name}");
        }
        // No planned worksheet reads it, so it is no input of the plan; the app's control for it
        // takes the input with a note that says why the value is refused.
        let (model, _) = edited(&edits);
        let field = NodeId::parse(&format!("fld:Parameters/Parameter {n}")).unwrap();
        let Some(PlanInput::Parameter { unread, .. }) = rfm_plan::parameter_input(&model, &field)
        else {
            panic!("Parameter {n} has no input");
        };
        let notes: Vec<&str> = unread.iter().map(|u| u.construct.as_str()).collect();
        assert_eq!(notes, ["parameter:default"], "Parameter {n}");
        assert!(
            planning
                .plan
                .worksheets
                .iter()
                .filter_map(|w| w.module.as_ref())
                .flat_map(|m| &m.inputs)
                .all(|i| !i.input.ends_with(&format!("/Parameter {n}"))),
            "a module reads Parameter {n}"
        );
    }
}

/// Planning lowers a field for the names of derived columns once per values of the parameters
/// it is built from, whether or not it blocks, so more values of one parameter lower again
/// only the fields built from it. A field that blocked was lowered again in every state: a
/// workbook with 420 fields reading parameters, most of them blocking, lowered them 44,100
/// times over its 105 states, two thirds of its plan's time.
#[test]
fn more_values_of_a_parameter_lower_again_only_the_fields_built_from_it() {
    let (model, names) = fixture();
    let members = "          <member value='2024' />\n        </members>";
    let more: String = (2025..2031)
        .map(|y| format!("          <member value='{y}' />\n"))
        .collect();
    let xml = FIXTURE
        .replace("\r\n", "\n")
        .replacen(members, &format!("{more}{members}"), 1);
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Params.twb",
        &Limits::default(),
    )
    .unwrap();
    let wider = rfm_resolve::resolve(&extract(&raw).unwrap().workbook).model;
    let year = |m: &SemanticModel| {
        m.parameters
            .iter()
            .find(|p| p.name.ends_with("Parameter 1]"))
            .unwrap()
            .clone()
    };
    assert_eq!(year(&wider).members.len(), year(model).members.len() + 6);
    let built_from_year = model
        .fields
        .iter()
        .filter(|f| {
            f.calc.as_ref().is_some_and(|c| {
                c.dependencies
                    .transitive
                    .parameters
                    .contains(&year(model).field)
            })
        })
        .count() as u64;
    let lowered = |m: &SemanticModel| {
        rfm_plan::work::reset();
        let _ = rfm_plan::plan_with(m, names, &PlanOptions::default(), &Experiments::default());
        rfm_plan::work::get().namings
    };
    let (before, after) = (lowered(model), lowered(&wider));
    assert!(
        after <= before + 6 * built_from_year,
        "{before} lowerings for names, {after} with 6 more values of a parameter {built_from_year} \
         fields are built from"
    );
}

/// Measures whose parameter takes more values than P3 stages columns for (Factor: any real;
/// Since: any date), each beside a near miss, and one over a small domain that keeps P3.
const LARGE_DOMAIN_SHEETS: &[(&str, &[u8], &str)] = &[
    (
        "Nested Over Factor",
        &[3],
        "SUM(IF [Units] &gt; 2 THEN IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END END)",
    ),
    (
        "Nested Small",
        &[1],
        "SUM(IF [Units] &gt; 2 THEN IF YEAR([Sold On]) = [Parameters].[Parameter 1] THEN [Units] END END)",
    ),
    (
        "Merged Over Factor",
        &[3],
        "SUM((IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END) / (IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Amount] END))",
    ),
    (
        "Unmerged Over Factor",
        &[3],
        "SUM((IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END) / (IF [Amount] &gt; 2 THEN [Amount] END))",
    ),
    (
        "Zero Else Count",
        &[3],
        "SUM(IF [Amount] &gt; [Parameters].[Parameter 3] THEN 1 ELSE 0 END)",
    ),
    (
        "Zero Else Nullable",
        &[3],
        "SUM(IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] ELSE 0 END)",
    ),
    (
        "Zero Else Average",
        &[3],
        "AVG(IF [Amount] &gt; [Parameters].[Parameter 3] THEN 1 ELSE 0 END)",
    ),
    (
        "True Since Amount",
        &[8],
        "SUM(IF ([Sold On] &gt;= [Parameters].[Parameter 8]) = TRUE THEN [Amount] END)",
    ),
    (
        "Conditioned Times Factor",
        &[3],
        "SUM((IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END) * (1 + [Parameters].[Parameter 3]))",
    ),
    (
        "Negated Nested",
        &[3],
        "SUM(-(IF [Units] &gt; 2 THEN IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END END))",
    ),
    (
        "Twice Factored",
        &[3, 11],
        "SUM(([Amount] * (1 - [Parameters].[Parameter 3])) * [Parameters].[Parameter 11])",
    ),
    (
        "Average Over Threshold",
        &[11],
        "AVG([Amount] / [Parameters].[Parameter 11])",
    ),
    (
        "Least Times Factor",
        &[3],
        "MIN([Amount] * [Parameters].[Parameter 3])",
    ),
    (
        "Over Shifted Factor",
        &[3],
        "SUM([Amount] / ([Parameters].[Parameter 3] - 1))",
    ),
    (
        "Times Row Sum",
        &[3],
        "SUM([Amount] * ([Units] + [Parameters].[Parameter 3]))",
    ),
];

fn large_domain_plan() -> &'static DataPlan {
    static PLAN: OnceLock<DataPlan> = OnceLock::new();
    PLAN.get_or_init(|| planned_xml(&with_measures(LARGE_DOMAIN_SHEETS)).2)
}

fn large_domain_dax(name: &str) -> String {
    dax_in(large_domain_plan(), name)
}

fn large_domain_blocked(name: &str) -> Vec<&'static str> {
    let w = sheet_in(large_domain_plan(), name);
    assert!(w.query.is_none(), "{name} is planned");
    constructs(w)
}

/// `Amount > 1.5`, the condition on Factor as P6 writes it: a row whose `Amount` is null is not
/// kept, as Tableau's `IF` takes no branch for a null condition.
const OVER_FACTOR: &str = "KEEPFILTERS(FILTER(ALL('Shop'[Amount]), (NOT((ISBLANK('Shop'[Amount]))) && ('Shop'[Amount] > 1.5))))";

/// Over a large domain, `IF a THEN IF b THEN v END END` is `IF a AND b THEN v END`. Where `a`
/// or `b` is null neither form takes a branch: `a` is a staged boolean kept where it is true,
/// `b` a filter that drops a null `Amount`. Over a small domain the argument keeps P3, as
/// before.
#[test]
fn p6_over_a_large_domain_a_nested_if_is_one_condition() {
    let text = large_domain_dax("Nested Over Factor");
    assert!(
        text.contains(&format!(
            "CALCULATE(SUM('Shop'[Units]), KEEPFILTERS(TREATAS({{TRUE()}}, 'Shop'[Conditioned Amount (condition)])), {OVER_FACTOR})"
        )),
        "{text}"
    );
    let sql = sql_of(large_domain_plan());
    assert!(
        sql.contains("CAST((`units` > 2L) AS BOOLEAN) AS `conditioned_amount_condition`"),
        "{sql}"
    );
    let w = sheet_in(large_domain_plan(), "Nested Over Factor");
    assert_eq!(effect(w, 3).effect, ParameterEffectKind::Literal);
    let small = sheet_in(large_domain_plan(), "Nested Small");
    assert_eq!(effect(small, 1).effect, ParameterEffectKind::Column);
    assert!(
        large_domain_dax("Nested Small")
            .contains("SUM('Shop'[Nested Small (Pick Year = 2023) (value)])")
    );
}

/// Over a large domain, `IF c THEN x END / IF c THEN y END` is `IF c THEN x / y END`: the
/// quotient is staged once and summed where `c` holds. Where `c` is null both operands are null
/// and so is their quotient; the condition drops that row. Two different conditions are not
/// merged.
#[test]
fn p6_over_a_large_domain_two_ifs_on_one_condition_are_one_if() {
    let text = large_domain_dax("Merged Over Factor");
    assert!(
        text.contains(&format!(
            "CALCULATE(SUM('Shop'[Merged Over Factor (value)]), {OVER_FACTOR})"
        )),
        "{text}"
    );
    let sql = sql_of(large_domain_plan());
    assert!(
        sql.contains("CAST(try_divide(`units`, `amount`) AS DOUBLE) AS `merged_over_factor_value`"),
        "{sql}"
    );
    assert_eq!(
        large_domain_blocked("Unmerged Over Factor"),
        vec!["parameter:rowIterator"]
    );
}

/// Over a large domain, `SUM(IF c THEN v ELSE 0 END)` with a `v` that is never null is the sum
/// of `v` where `c` holds, or 0. A row where `c` is null takes the `ELSE` in Tableau and adds 0;
/// here it is not kept by the condition and adds nothing. A `v` that can be null, or another
/// aggregate, is not rewritten.
#[test]
fn p6_over_a_large_domain_a_sum_with_else_zero_is_the_conditioned_sum_or_zero() {
    let text = large_domain_dax("Zero Else Count");
    assert!(
        text.contains(&format!(
            "COALESCE(CALCULATE(SUM('Shop'[1 (constant)]), {OVER_FACTOR}), 0)"
        )),
        "{text}"
    );
    for name in ["Zero Else Nullable", "Zero Else Average"] {
        assert_eq!(
            large_domain_blocked(name),
            vec!["parameter:rowIterator"],
            "{name}"
        );
    }
}

/// `c = TRUE` is `c` over any domain; where `c` is null both are null and the row is not kept.
#[test]
fn p6_a_null_condition_compared_with_true_is_not_kept() {
    let text = large_domain_dax("True Since Amount");
    assert!(
        text.contains(
            "CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(FILTER(ALL('Shop'[Sold On]), (NOT((ISBLANK('Shop'[Sold On]))) && ('Shop'[Sold On] >= DATE(2023, 6, 1))))))"
        ),
        "{text}"
    );
}

/// Over a large domain, `SUM` or `AVG` of `x * k`, `k * x`, `x / k` or `-x`, `k` the same on
/// every row, is the aggregate of `x` times, over or negated by `k`. A row where `x` is null
/// (`Amount` can be null; so can the conditioned `Units`, wherever the condition is false or
/// null) is null on both sides and left out of both aggregates; a cell with no other row is
/// null on both sides. `x` is a plain column, P6, a rewrite into P6, or another factor.
#[test]
fn p6_over_a_large_domain_a_factor_is_taken_out_of_sum_and_avg() {
    let product = |aggregate: &str, k: &str| {
        format!(
            "(VAR __l1 = {aggregate} VAR __r2 = {k} RETURN IF(ISBLANK(__l1) || ISBLANK(__r2), BLANK(), __l1 * __r2))"
        )
    };
    let cases = [
        (
            "Conditioned Times Factor",
            3,
            product(
                &format!("CALCULATE(SUM('Shop'[Units]), {OVER_FACTOR})"),
                "(1 + 1.5)",
            ),
        ),
        (
            "Negated Nested",
            3,
            format!(
                "(VAR __v1 = CALCULATE(SUM('Shop'[Units]), KEEPFILTERS(TREATAS({{TRUE()}}, 'Shop'[Conditioned Amount (condition)])), {OVER_FACTOR}) RETURN IF(ISBLANK(__v1), BLANK(), -__v1))"
            ),
        ),
        (
            "Twice Factored",
            11,
            format!(
                "(VAR __l3 = {} VAR __r4 = 15 RETURN IF(ISBLANK(__l3) || ISBLANK(__r4), BLANK(), __l3 * __r4))",
                product("SUM('Shop'[Amount])", "(1 - 1.5)")
            ),
        ),
        (
            "Average Over Threshold",
            11,
            "DIVIDE(AVERAGE('Shop'[Amount]), 15)".to_owned(),
        ),
    ];
    let text = dax("Open Domain In Aggregate");
    assert!(
        text.contains(&format!(
            "MEASURE 'Shop'[Factored Sum] =\n        {}\n",
            product("SUM('Shop'[Amount])", "1.5")
        )),
        "{text}"
    );
    assert_eq!(
        effect(sheet("Open Domain In Aggregate"), 3).effect,
        ParameterEffectKind::Literal
    );
    for (name, parameter, measure) in cases {
        let text = large_domain_dax(name);
        assert!(
            text.contains(&format!("MEASURE 'Shop'[{name}] =\n        {measure}\n")),
            "{name}: {text}"
        );
        assert_eq!(
            effect(sheet_in(large_domain_plan(), name), parameter).effect,
            ParameterEffectKind::Literal,
            "{name}"
        );
    }
}

/// Taken out only of `SUM` and `AVG`, only where `k` is the same on every row, and dividing only
/// by a literal or a parameter's value: `MIN` of `x * k` depends on the sign of `k`, a divisor
/// computed from a parameter is not evaluated by the planner, and a factor that varies by row is
/// not one.
#[test]
fn p6_over_a_large_domain_no_factor_is_taken_where_it_is_not_exact() {
    for name in ["Least Times Factor", "Over Shifted Factor", "Times Row Sum"] {
        assert_eq!(
            large_domain_blocked(name),
            vec!["parameter:rowIterator"],
            "{name}"
        );
    }
}

/// `factor-dropped` leaves the factor out: the negation, the product and the quotient are each
/// the aggregate of `x` alone, so G1 fails wherever `k` is not 1 on a value that is not 0.
#[test]
fn deviation_factor_dropped_aggregates_without_the_factor() {
    let options = PlanOptions {
        deviation: Some(Deviation::FactorDropped),
        ..PlanOptions::default()
    };
    let deviated = planned_xml_with(&with_measures(LARGE_DOMAIN_SHEETS), &options).2;
    for (name, measure) in [
        (
            "Negated Nested",
            format!(
                "CALCULATE(SUM('Shop'[Units]), KEEPFILTERS(TREATAS({{TRUE()}}, 'Shop'[Conditioned Amount (condition)])), {OVER_FACTOR})"
            ),
        ),
        (
            "Conditioned Times Factor",
            format!("CALCULATE(SUM('Shop'[Units]), {OVER_FACTOR})"),
        ),
        (
            "Average Over Threshold",
            "AVERAGE('Shop'[Amount])".to_owned(),
        ),
    ] {
        let text = dax_in(&deviated, name);
        assert!(
            text.contains(&format!("MEASURE 'Shop'[{name}] =\n        {measure}\n")),
            "{name}: {text}"
        );
    }
}

/// The zero state of a factor and of a divisor, rendered by the module and planned by the
/// planner alike. Not verified against Tableau: no capture holds either state.
///
/// `SUM([Amount] * Factor)` at Factor = 0: in Tableau each row whose `Amount` is not null is 0
/// and a null row is left out, so a cell is 0 where at least one `Amount` is not null and null
/// where every one is. The query's `SUM('Shop'[Amount]) * 0` is blank exactly where the sum is,
/// where every `Amount` is blank, and 0 elsewhere.
///
/// `AVG([Amount] / Threshold)` at Threshold = 0: in Tableau `x / 0` is null in every row, so the
/// average is null. The query divides with `DIVIDE`, never `/`, and `DIVIDE(…, 0)` is blank. The
/// modules gate checks the module in that state: Threshold's domain is open, and 0 is among the
/// values it takes for an integer.
#[test]
fn p6_over_a_large_domain_a_zero_factor_or_divisor_is_what_tableau_gives() {
    let m = module("Open Domain In Aggregate");
    let zero = Literal::Real {
        value: "0.0".to_owned(),
    };
    let text = rendered(m, &state(m, 3, zero.clone()));
    assert!(
        text.contains(
            "MEASURE 'Shop'[Factored Sum] =\n        (VAR __l1 = SUM('Shop'[Amount]) VAR __r2 = 0.0 RETURN IF(ISBLANK(__l1) || ISBLANK(__r2), BLANK(), __l1 * __r2))\n"
        ),
        "{text}"
    );
    assert_eq!(Some(text), planned_in("Open Domain In Aggregate", 3, zero));

    let name = "Average Over Threshold";
    let sheets: Vec<_> = LARGE_DOMAIN_SHEETS
        .iter()
        .filter(|(n, ..)| *n == name)
        .copied()
        .collect();
    let (model, names, plan) = planned_xml(&with_measures(&sheets));
    let w = sheet_in(&plan, name);
    let m = w.module.as_ref().expect("a module");
    let mut at_zero = template::state_of(&model, &plan.inputs, m).unwrap();
    at_zero.insert("fld:Parameters/Parameter 11".to_owned(), int(0).into());
    let Rendering::Query(text) = template::render(&plan.inputs, m, &at_zero).unwrap() else {
        panic!("unserved at 0");
    };
    assert!(
        text.contains(&format!(
            "MEASURE 'Shop'[{name}] =\n        DIVIDE(AVERAGE('Shop'[Amount]), 0)\n"
        )),
        "{text}"
    );
    assert!(!text.contains(" / "), "{text}");
    let checked = template::conformance(
        &model,
        &names,
        (&PlanOptions::default(), &Experiments::default()),
        &plan,
        &[],
    );
    let case = checked
        .cases
        .iter()
        .find(|c| c.worksheet == w.worksheet && c.state == at_zero)
        .expect("the modules gate checks Threshold = 0");
    assert_eq!(case.query.as_ref(), Some(&text));
    assert!(case.agrees(), "{case:?}");
    assert!(checked.cases.iter().all(|c| c.agrees()));
}

const LOD_BODY_SHEETS: &[(&str, &[u8], &str)] = &[
    (
        "Excluded Over Factor",
        &[3],
        "SUM({EXCLUDE [Area] : SUM(IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END)})",
    ),
    (
        "Fixed Total Over Factor",
        &[3],
        "SUM({FIXED : SUM(IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END)})",
    ),
    (
        "Fixed Area Over Factor",
        &[3],
        "SUM({FIXED [Area] : SUM(IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END)})",
    ),
    (
        "Included Over Factor",
        &[3],
        "SUM({INCLUDE [Channel] : SUM(IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END)})",
    ),
    (
        "Fixed Small",
        &[1],
        "SUM({FIXED : SUM(IF YEAR([Sold On]) = [Parameters].[Parameter 1] THEN [Units] END)})",
    ),
    (
        "Fixed Days Since",
        &[8],
        "SUM({FIXED : AVG(DATEDIFF(&apos;day&apos;, [Sold On], [Parameters].[Parameter 8]))})",
    ),
];

fn lod_body_plan() -> &'static DataPlan {
    static PLAN: OnceLock<DataPlan> = OnceLock::new();
    PLAN.get_or_init(|| planned_xml(&with_measures(LOD_BODY_SHEETS)).2)
}

fn lod_body_measure(plan: &DataPlan, name: &str) -> String {
    let text = dax_in(plan, name);
    let open = format!("MEASURE 'Shop'[{name} (lod)] =\n        ");
    let start = text.find(&open).unwrap_or_else(|| panic!("{name}: {text}")) + open.len();
    let end = start + text[start..].find("\n    MEASURE ").unwrap();
    text[start..end].to_owned()
}

/// Over a large domain, the body of a level-of-detail value takes the forms of P6 and is
/// computed in the query, where the condition is a filter inside the value's own context: EXCLUDE
/// removes its dimension around it, INCLUDE iterates its dimension over it, and FIXED removes
/// the dimensions of the view that are not its own. Each value is Tableau's: the body's rows are
/// those of the cell's context that its dimensions select, kept where the condition holds; a row
/// whose `Amount` is null takes no branch in Tableau and is not kept by the filter. The measure is
/// named without the parameter's value, so the parameter is a literal in the text. Not verified
/// against Tableau: no capture holds a worksheet of this form.
#[test]
fn p6_over_a_large_domain_a_level_of_detail_body_is_computed_in_the_query() {
    let plan = lod_body_plan();
    let inner = format!("CALCULATE(SUM('Shop'[Units]), {OVER_FACTOR})");
    let without_area = format!(
        "CALCULATE(\n            {inner},\n            REMOVEFILTERS('Shop'[Area])\n        )"
    );
    for (name, measure) in [
        ("Excluded Over Factor", without_area.as_str()),
        ("Fixed Total Over Factor", without_area.as_str()),
        ("Fixed Area Over Factor", inner.as_str()),
        ("Included Over Factor", inner.as_str()),
    ] {
        assert_eq!(lod_body_measure(plan, name), measure, "{name}");
        let w = sheet_in(plan, name);
        assert_eq!(effect(w, 3).effect, ParameterEffectKind::Literal, "{name}");
    }
    assert!(
        dax_in(plan, "Included Over Factor").contains(
            "MEASURE 'Shop'[Included Over Factor] =\n        SUMX(SUMMARIZE('Shop', 'Shop'[Channel]), [Included Over Factor (lod)])\n"
        )
    );
    assert!(!sql_of(plan).contains("over_factor"), "{}", sql_of(plan));
}

/// Over a small domain the body keeps P3, a column per value, and its text is the one it had;
/// a body that P6 does not cover stays blocked.
#[test]
fn p6_a_level_of_detail_body_over_a_small_domain_keeps_its_column() {
    let plan = lod_body_plan();
    let small = sheet_in(plan, "Fixed Small");
    assert_eq!(effect(small, 1).effect, ParameterEffectKind::Column);
    assert!(dax_in(plan, "Fixed Small").contains(
        "MEASURE 'Shop'[Fixed Small] =\n        MIN('Shop'[Fixed Small (Pick Year = 2023)])\n"
    ));
    assert!(sql_of(plan).contains(
        "CAST(sum(CASE WHEN (year(`sold_on`) = 2023L) THEN `units` END) OVER () AS BIGINT) AS `fixed_small_pick_year_2023`"
    ));
    let w = sheet_in(plan, "Fixed Days Since");
    assert!(w.query.is_none());
    assert_eq!(constructs(w), vec!["parameter:rowIterator"]);
}

/// A level-of-detail value computed in the query removes a filter condition computed in the
/// query (P9) through the columns the condition reads: the condition's own name is no model
/// column, so `REMOVEFILTERS` of it fails at query time. FIXED is computed before the dimension
/// filters, so the value is the whole table's whatever the condition keeps.
#[test]
fn p6_a_fixed_value_computed_in_the_query_removes_a_computed_filter_by_its_columns() {
    let name = "Fixed Under Either";
    let xml = with_measures(&[(
        name,
        &[3, 11],
        "SUM({FIXED : SUM(IF [Amount] &gt; [Parameters].[Parameter 3] THEN [Units] END)})",
    )]);
    let open = format!("<worksheet name='{name}'>");
    let start = xml.find(&open).unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let sheet_xml = xml[start..end]
        .replacen(
            "<column-instance column='[Area]'",
            "<column caption='Either Over' datatype='boolean' name='[Calc_Either]' \
             role='dimension' type='nominal'>\n              <calculation class='tableau' \
             formula='[Amount] &gt; [Parameters].[Parameter 3] OR [Units] &gt; \
             [Parameters].[Parameter 11]' />\n            </column>\n            \
             <column-instance column='[Calc_Either]' derivation='None' \
             name='[none:Calc_Either:nk]' pivot='key' type='nominal' />\n            \
             <column-instance column='[Area]'",
            1,
        )
        .replacen(
            "<aggregation value='true' />",
            "<filter class='categorical' column='[federated.shop].[none:Calc_Either:nk]'>\n            \
             <groupfilter function='member' level='[none:Calc_Either:nk]' member='true' \
             user:ui-domain='database' user:ui-enumeration='inclusive' \
             user:ui-marker='enumerate' />\n          </filter>\n          <slices>\n            \
             <column>[federated.shop].[none:Calc_Either:nk]</column>\n          </slices>\n          \
             <aggregation value='true' />",
            1,
        );
    let xml = format!("{}{sheet_xml}{}", &xml[..start], &xml[end..]);
    let plan = planned_xml(&xml).2;
    let q = sheet_in(&plan, name)
        .query
        .as_ref()
        .unwrap_or_else(|| panic!("{name}: {:?}", sheet_in(&plan, name).blockers));
    let [computed] = q.computed_filters.as_slice() else {
        panic!("one computed filter: {:?}", q.computed_filters)
    };
    let text = dax_in(&plan, name);
    assert!(
        text.contains("REMOVEFILTERS('Shop'[Area], 'Shop'[Amount], 'Shop'[Units])"),
        "{text}"
    );
    assert!(
        !text.contains(&format!("'Shop'[{}]", computed.column.column)),
        "{text}"
    );
}

#[test]
fn deviation_parameter_condition_dropped_reaches_a_level_of_detail_body() {
    let options = PlanOptions {
        deviation: Some(Deviation::ParameterConditionDropped),
        ..PlanOptions::default()
    };
    let deviated = planned_xml_with(&with_measures(LOD_BODY_SHEETS), &options).2;
    assert_eq!(
        lod_body_measure(&deviated, "Excluded Over Factor"),
        "CALCULATE(\n            SUM('Shop'[Units]),\n            REMOVEFILTERS('Shop'[Area])\n        )"
    );
}

const ONE_COLUMN_SHEETS: &[(&str, &[u8], &str)] = &[
    (
        "Shifted Year Amount",
        &[11],
        "SUM(IF YEAR(DATEADD(&apos;day&apos;, [Parameters].[Parameter 11], [Sold On])) = 2023 THEN [Amount] END)",
    ),
    (
        "Shifted Year Small",
        &[1],
        "SUM(IF YEAR(DATEADD(&apos;year&apos;, [Parameters].[Parameter 1] - 2023, [Sold On])) = 2023 THEN [Amount] END)",
    ),
    (
        "Not Client Units",
        &[10],
        "SUM(IF ([Area] = [Parameters].[Parameter 10]) = FALSE THEN [Units] END)",
    ),
    (
        "Units Twice Over Threshold",
        &[11],
        "SUM(IF [Units] &gt; 2 AND [Units] + [Parameters].[Parameter 11] * [Units] &gt; 40 THEN [Amount] END)",
    ),
    (
        "Spread Over Factor",
        &[3],
        "SUM(IF ABS([Amount] - [Units]) * [Parameters].[Parameter 3] &gt; 2 THEN [Units] END)",
    ),
    (
        "Two Columns Over Factor",
        &[3],
        "SUM(IF [Amount] * [Parameters].[Parameter 3] &gt; [Units] THEN [Amount] END)",
    ),
];

fn one_column_plan() -> &'static DataPlan {
    static PLAN: OnceLock<DataPlan> = OnceLock::new();
    PLAN.get_or_init(|| planned_xml(&with_measures(ONE_COLUMN_SHEETS)).2)
}

fn one_column_measure(name: &str) -> String {
    let text = dax_in(one_column_plan(), name);
    let open = format!("MEASURE 'Shop'[{name}] =\n        ");
    let start = text.find(&open).unwrap_or_else(|| panic!("{name}: {text}")) + open.len();
    let end = start + text[start..].find("\n    VAR ").unwrap();
    text[start..end].to_owned()
}

/// Over a large domain, a condition that reads the parameter and one model column, and nothing
/// else that varies by row, filters that column's distinct values: every row with the same
/// value of the column has the same condition, so the rows kept are Tableau's. The condition is
/// written with Tableau's nulls: where the date is null, the shifted date, its year and the
/// comparison are null, and the row is not kept, as Tableau's `IF` takes no branch; where `Area`
/// is null, `(Area = p) = FALSE` is null and the row is not kept either. A column read twice is
/// one column; a row expression that reads no parameter is staged as a model column first.
#[test]
fn p6_over_a_large_domain_a_condition_over_one_column_filters_that_column() {
    let shifted = "(VAR __d6 = (VAR __a4 = 15 VAR __a5 = 'Shop'[Sold On] RETURN IF(ISBLANK(__a5), BLANK(), (__a5 + __a4))) RETURN IF(ISBLANK(__d6), BLANK(), YEAR(__d6)))";
    let shifted_again = "(VAR __d3 = (VAR __a1 = 15 VAR __a2 = 'Shop'[Sold On] RETURN IF(ISBLANK(__a2), BLANK(), (__a2 + __a1))) RETURN IF(ISBLANK(__d3), BLANK(), YEAR(__d3)))";
    assert_eq!(
        one_column_measure("Shifted Year Amount"),
        format!(
            "CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(FILTER(ALL('Shop'[Sold On]), (NOT((ISBLANK({shifted}))) && ({shifted_again} = 2023)))))"
        )
    );
    let w = sheet_in(one_column_plan(), "Shifted Year Amount");
    assert_eq!(effect(w, 11).effect, ParameterEffectKind::Literal);
    assert!(
        one_column_measure("Not Client Units").starts_with(
            "CALCULATE(SUM('Shop'[Units]), KEEPFILTERS(FILTER(ALL('Shop'[Area]), (NOT(((ISBLANK('Shop'[Area])))) && (EXACT('Shop'[Area], "
        )
    );
    let twice = one_column_measure("Units Twice Over Threshold");
    assert!(
        twice.starts_with(
            "CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(TREATAS({TRUE()}, 'Shop'[Conditioned Amount (condition)])), KEEPFILTERS(FILTER(ALL('Shop'[Units]), "
        ),
        "{twice}"
    );
    assert!(
        one_column_measure("Spread Over Factor").starts_with(
            "CALCULATE(SUM('Shop'[Units]), KEEPFILTERS(FILTER(ALL('Shop'[Spread Over Factor (operand 1)]), "
        )
    );
    let sql = sql_of(one_column_plan());
    assert!(
        sql.contains("CAST(abs((`amount` - `units`)) AS DOUBLE) AS `spread_over_factor_operand_1`"),
        "{sql}"
    );
}

/// The one-column form is taken over a large domain only: over a small one the argument keeps
/// P3, a column per value, and its text is the one it had. A condition whose row values are two
/// columns stays blocked.
#[test]
fn p6_a_condition_over_one_column_needs_a_large_domain_and_one_column() {
    let small = sheet_in(one_column_plan(), "Shifted Year Small");
    assert_eq!(effect(small, 1).effect, ParameterEffectKind::Column);
    assert_eq!(
        one_column_measure("Shifted Year Small"),
        "SUM('Shop'[Shifted Year Small (Pick Year = 2023) (value)])"
    );
    let w = sheet_in(one_column_plan(), "Two Columns Over Factor");
    assert!(w.query.is_none());
    assert_eq!(constructs(w), vec!["parameter:rowIterator"]);
}

#[test]
fn deviation_parameter_condition_dropped_reaches_a_condition_over_one_column() {
    let options = PlanOptions {
        deviation: Some(Deviation::ParameterConditionDropped),
        ..PlanOptions::default()
    };
    let deviated = planned_xml_with(&with_measures(ONE_COLUMN_SHEETS), &options).2;
    let text = dax_in(&deviated, "Shifted Year Amount");
    assert!(
        text.contains("MEASURE 'Shop'[Shifted Year Amount] =\n        SUM('Shop'[Amount])\n"),
        "{text}"
    );
}

const EXTREME_SHEETS: &[(&str, &[u8], &str)] = &[
    (
        "Client Amount",
        &[10],
        "IF MAX([Parameters].[Parameter 10] = [Area]) THEN SUM([Amount]) END",
    ),
    (
        "Not Client Amount",
        &[10],
        "IF NOT MIN([Area] = [Parameters].[Parameter 10]) THEN SUM([Amount]) END",
    ),
    (
        "Since Month Amount",
        &[8],
        "IF MAX(DATETRUNC(&apos;month&apos;, [Sold On]) = DATETRUNC(&apos;month&apos;, [Parameters].[Parameter 8])) THEN SUM([Amount]) END",
    ),
    (
        "Units Over Threshold",
        &[11],
        "IF ATTR([Units] &gt; [Parameters].[Parameter 11]) THEN SUM([Amount]) END",
    ),
    (
        "Largest Shifted Units",
        &[11],
        "MAX([Units] + [Parameters].[Parameter 11])",
    ),
    (
        "Small Year Amount",
        &[1],
        "IF MAX(YEAR([Sold On]) = [Parameters].[Parameter 1]) THEN SUM([Amount]) END",
    ),
    (
        "Matches Counted",
        &[10],
        "SUM(INT([Area] = [Parameters].[Parameter 10]))",
    ),
    (
        "Two Columns Max",
        &[11],
        "MAX([Units] + [Parameters].[Parameter 11] * [Amount])",
    ),
    (
        "Largest Client Text",
        &[10],
        "IF MAX([Area] + [Parameters].[Parameter 10]) = &quot;x&quot; THEN SUM([Amount]) END",
    ),
];

fn extremes_plan() -> &'static DataPlan {
    static PLAN: OnceLock<DataPlan> = OnceLock::new();
    PLAN.get_or_init(|| planned_xml(&with_measures(EXTREME_SHEETS)).2)
}

fn extreme_measure(name: &str) -> String {
    let text = dax_in(extremes_plan(), name);
    let open = format!("MEASURE 'Shop'[{name}] =\n        ");
    let start = text.find(&open).unwrap_or_else(|| panic!("{name}: {text}")) + open.len();
    let end = start + text[start..].find("\n    VAR ").unwrap();
    text[start..end].to_owned()
}

/// Over a large domain, `MIN`, `MAX` or `ATTR` of a row expression that reads the parameter and
/// one model column, and nothing else that varies by row, is taken over that column's distinct
/// values: these aggregates do not depend on how many rows hold a value. A comparison is ranked
/// by its code, which is blank where the column is null, so that row is ignored as Tableau's
/// `MAX` ignores a null comparison; a row expression that reads no parameter is staged first.
#[test]
fn p6_over_a_large_domain_an_extreme_over_one_column_iterates_its_values() {
    let client = extreme_measure("Client Amount");
    assert!(
        client.contains(
            "MAXX(VALUES('Shop'[Area]), IF((ISBLANK('Shop'[Area])), BLANK(), IF(EXACT(\"q\"\"z]'); EVALUATE {2} --\ny\", 'Shop'[Area]), 1, 0)))"
        ),
        "{client}"
    );
    assert!(extreme_measure("Not Client Amount").contains(
        "MINX(VALUES('Shop'[Area]), IF((ISBLANK('Shop'[Area])), BLANK(), IF(EXACT('Shop'[Area], "
    ));
    let month = extreme_measure("Since Month Amount");
    assert!(
        month.contains(
            "MAXX(VALUES('Shop'[Sold On (Start of Month)]), IF((ISBLANK('Shop'[Sold On (Start of Month)])), BLANK(), IF(('Shop'[Sold On (Start of Month)] = (VAR __d3 = DATE(2023, 6, 1)"
        ),
        "{month}"
    );
    let threshold = extreme_measure("Units Over Threshold");
    assert!(
        threshold.starts_with(
            "IF((NOT(ISBLANK((VAR __lo3 = MINX(VALUES('Shop'[Units]), IF((ISBLANK('Shop'[Units])), BLANK(), IF(('Shop'[Units] > 15), 1, 0))) VAR __hi4 = MAXX(VALUES('Shop'[Units]), "
        ),
        "{threshold}"
    );
    for (name, parameter) in [
        ("Client Amount", 10),
        ("Since Month Amount", 8),
        ("Units Over Threshold", 11),
    ] {
        let w = sheet_in(extremes_plan(), name);
        assert_eq!(effect(w, parameter).effect, ParameterEffectKind::Literal);
    }
}

/// The extreme over one column is taken over a large domain only (over a small one the
/// argument keeps P3, a column per value), for `MIN`, `MAX` and `ATTR` only (a `SUM` depends on
/// how many rows hold a value), over one column only, and for a true-or-false argument only:
/// an extreme of a number or of text that reads the parameter stays refused.
#[test]
fn p6_an_extreme_over_one_column_needs_a_large_domain_an_extreme_one_column_and_no_text() {
    let small = sheet_in(extremes_plan(), "Small Year Amount");
    assert_eq!(effect(small, 1).effect, ParameterEffectKind::Column);
    assert!(
        extreme_measure("Small Year Amount")
            .contains("MAXX(VALUES('Shop'[Is Picked Year (Pick Year = 2023)]), ")
    );
    for name in [
        "Matches Counted",
        "Two Columns Max",
        "Largest Client Text",
        "Largest Shifted Units",
    ] {
        let w = sheet_in(extremes_plan(), name);
        assert!(w.query.is_none(), "{name}");
        assert_eq!(constructs(w), vec!["parameter:rowIterator"], "{name}");
    }
}

#[test]
fn deviation_boolean_order_reversed_reaches_an_extreme_over_one_column() {
    let options = PlanOptions {
        deviation: Some(Deviation::BooleanOrderReversed),
        ..PlanOptions::default()
    };
    let deviated = planned_xml_with(&with_measures(EXTREME_SHEETS), &options).2;
    let text = dax_in(&deviated, "Client Amount");
    assert!(
        text.contains("MINX(VALUES('Shop'[Area]), ") && !text.contains("MAXX("),
        "{text}"
    );
}

const REASON_SHEETS: &[(&str, &[u8], &str)] = &[
    (
        "Rounded Over Factor",
        &[3],
        "SUM(ROUND([Amount] * [Parameters].[Parameter 3], 0))",
    ),
    (
        "Shifted Since Last Sale",
        &[8],
        "COUNTD(IF DATETRUNC(&apos;week&apos;, DATEADD(&apos;day&apos;, DATEDIFF(&apos;day&apos;, {MAX([Sold On])}, TODAY()), [Sold On])) = DATE(DATETRUNC(&apos;week&apos;, [Parameters].[Parameter 8])) THEN [Area] END)",
    ),
];

fn reason_of(name: &str) -> (Vec<&'static str>, String) {
    static PLAN: OnceLock<DataPlan> = OnceLock::new();
    let plan = PLAN.get_or_init(|| {
        let options = PlanOptions {
            clock: Some(rfm_plan::Clock::parse_rfc3339("2025-01-01T00:00:00Z").unwrap()),
            ..PlanOptions::default()
        };
        planned_xml_with(&with_measures(REASON_SHEETS), &options).2
    });
    let w = sheet_in(plan, name);
    assert!(w.query.is_none(), "{name} is planned");
    (constructs(w), w.blockers[0].message.clone())
}

/// An aggregate's argument over a large domain that no query-time form covers is named by what
/// it waits for: one that reads a level-of-detail value waits for level-of-detail placement
/// (`parameter:lodPlacement`); any other needs an iterator over the table's rows, not built by
/// decision on its cost (`parameter:rowIterator`; `ROUND` per row costs about twice its
/// reference).
#[test]
fn p6_what_no_large_domain_form_covers_is_named_by_what_it_waits_for() {
    let (iterator, message) = reason_of("Rounded Over Factor");
    assert_eq!(iterator, vec!["parameter:rowIterator"]);
    assert!(
        message.ends_with(
            "no query-time form covers it, and an iterator over the table's rows is not built, \
             by decision on its cost"
        ),
        "{message}"
    );
    let (lod, message) = reason_of("Shifted Since Last Sale");
    assert_eq!(lod, vec!["parameter:lodPlacement"]);
    assert!(
        message.ends_with("which waits for level-of-detail placement"),
        "{message}"
    );
}
