#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/placement_variants.twb`) that places a
//! level-of-detail expression inside a larger expression: a table-scoped value compared with a
//! row value under an aggregate, inside a user aggregate, a FIXED value inside a row condition,
//! FIXED on an expression dimension alone and inside a ratio, a table-scoped value as the
//! denominator of an aggregate ratio, the same under a dimension filter and under a context
//! filter, a FIXED expression nested in another, and the form that must stay blocked (INCLUDE
//! on an expression dimension). The data source has a data source filter, so every value is
//! computed over the rows it keeps.
//!
//! The plans, the derive SQL and each DAX query are snapshot-tested; the assertions name the
//! rule each worksheet exercises.

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{DataPlan, QueryPlan, WorksheetPlan};
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/placement_variants.twb");

fn default_plan() -> DataPlan {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Placement.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(&resolution.model, &names, &PlanOptions::default()).plan
}

fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn query<'p>(plan: &'p DataPlan, name: &str) -> &'p QueryPlan {
    let w = sheet(plan, name);
    w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
}

fn sql(plan: &DataPlan) -> String {
    sql_with(plan, None)
}

fn sql_with(plan: &DataPlan, deviation: Option<Deviation>) -> String {
    let mut out = String::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql_with(design, deviation).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    out
}

fn blocked(plan: &DataPlan) -> Vec<(String, Vec<String>)> {
    plan.worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            (
                w.name.clone(),
                w.blockers.iter().map(|b| b.construct.clone()).collect(),
            )
        })
        .collect()
}

/// The serialized definition of a derived column.
fn derived(plan: &DataPlan, column: &str) -> String {
    let c = plan
        .designs
        .iter()
        .flat_map(|d| d.tables.iter())
        .flat_map(|t| t.columns.iter())
        .find(|c| c.delta_name == column)
        .unwrap_or_else(|| panic!("no column {column}"));
    serde_json::to_string(&c.definition).unwrap()
}

#[test]
fn every_variant_plans_but_those_that_must_block() {
    let plan = default_plan();
    let expected: Vec<(String, Vec<String>)> = [("Include Year", "lodDimensionExpression")]
        .into_iter()
        .map(|(w, c)| (w.to_owned(), vec![c.to_owned()]))
        .collect();
    let mut actual = blocked(&plan);
    actual.sort();
    assert_eq!(actual, expected);
}

#[test]
fn a_table_scoped_value_inside_a_row_expression_is_a_window_over_the_kept_rows() {
    let plan = default_plan();
    let sql = sql(&plan);
    // Under SUM (an aggregate of a row calculation) and inside a user aggregate (COUNT of an
    // IF), the value is the same window over every row the data source filter keeps: the
    // derive step's WHERE runs before its windows, as Tableau applies a data source filter
    // before any level-of-detail expression.
    assert!(sql.contains(
        "CASE WHEN (`sold_on` = max(`sold_on`) OVER ()) THEN `amount` END AS DOUBLE) AS `latest_amount`"
    ));
    assert!(sql.contains(
        "CASE WHEN (`sold_on` = max(`sold_on`) OVER ()) THEN `client` END AS STRING) AS `clients_on_latest_value`"
    ));
    assert!(sql.contains("WHERE (CAST(`client` AS STRING) IS NULL OR NOT"));
    assert!(
        rfm_plan::dax::query(query(&plan, "Latest"))
            .unwrap()
            .contains("SUM('Place'[Latest Amount])")
    );
    assert!(
        rfm_plan::dax::query(query(&plan, "Clients On Latest"))
            .unwrap()
            .contains("COUNTA('Place'[Clients On Latest (value)])")
    );
    // As the denominator of an aggregate ratio, the window is the argument of MIN.
    assert!(sql.contains("sum(`amount`) OVER ()"));
    assert!(
        rfm_plan::dax::query(query(&plan, "Ratio To Total"))
            .unwrap()
            .contains("DIVIDE(SUM('Place'[Amount]), MIN('Place'[Ratio To Total]))")
    );
    // A FIXED value inside a row condition partitions by its dimension.
    assert!(sql.contains("(`amount` > avg(`amount`) OVER (PARTITION BY `area`))"));
}

#[test]
fn a_fixed_expression_dimension_is_a_physical_column_and_partitions_the_window() {
    let plan = default_plan();
    let sql = sql(&plan);
    let year = "CAST(date_trunc('YEAR', `sold_on`) AS DATE)";
    assert!(sql.contains(&format!(
        "CASE WHEN {year} BETWEEN DATE'1899-12-30' AND DATE'9999-12-31' THEN {year} END AS `sold_on_start_of_year`"
    )));
    assert!(sql.contains(&format!(
        "sum(`amount`) OVER (PARTITION BY {year}) AS DOUBLE) AS `year_amount`"
    )));
    // Aggregated on a coarser sheet, the value is counted once per value of its dimension,
    // which the expression dimension's column names.
    assert!(rfm_plan::dax::query(query(&plan, "Year Amount")).unwrap().contains(
        "SUMX(SUMMARIZE('Place', 'Place'[Sold On (Start of Year)], 'Place'[Year Amount]), 'Place'[Year Amount])"
    ));
    // Inside a row expression the same partition is used, without a dimension column.
    assert!(sql.contains(&format!(
        "try_divide(`amount`, sum(`amount`) OVER (PARTITION BY {year}))"
    )));
}

#[test]
fn a_dimension_filter_leaves_the_value_physical_and_a_context_filter_does_not() {
    let plan = default_plan();
    // A dimension filter is applied after the value is computed: the sheet reads the same
    // column as the unfiltered sheet and filters the query.
    let filtered = rfm_plan::dax::query(query(&plan, "Latest Dimension Filter")).unwrap();
    assert!(filtered.contains("SUM('Place'[Latest Amount])"));
    assert!(filtered.contains("TREATAS({\"North\"}, 'Place'[Area])"));
    assert!(derived(&plan, "latest_amount").contains("\"kind\":\"window\""));
    // A context filter is applied before it, so the value is the query's (rule L5): computed
    // once without the sheet's dimensions and filters but with the context filter, and the
    // conditional SUM counts the cell's rows whose date equals it, by filtering the distinct
    // dates (never the table). The derive step keeps the date as a plain column.
    let context = rfm_plan::dax::query(query(&plan, "Latest Context Filter")).unwrap();
    assert!(context.contains(
        "CALCULATE(\n            MAX('Place'[Sold On]),\n            REMOVEFILTERS('Place'[Client], 'Place'[Area]),\n            TREATAS({\"North\"}, 'Place'[Area])\n        )"
    ));
    assert!(context.contains("VAR __f1 = [Latest Amount (lod)] RETURN CALCULATE(SUM('Place'[Amount]), KEEPFILTERS(FILTER(ALL('Place'[Sold On]), (NOT((ISBLANK('Place'[Sold On]) || ISBLANK(__f1))) && ('Place'[Sold On] = __f1)))))"));
    assert!(sql(&plan).contains(
        "CASE WHEN CAST(`sold_on` AS DATE) BETWEEN DATE'1899-12-30' AND DATE'9999-12-31' THEN CAST(`sold_on` AS DATE) END AS `sold_on`"
    ));
}

#[test]
fn a_fixed_value_that_ignores_the_context_filter_is_a_deliberate_violation() {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Placement.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let options = PlanOptions {
        deviation: Some(rfm_plan::Deviation::FixedIgnoresContextFilters),
        ..PlanOptions::default()
    };
    let plan = plan(&resolution.model, &names, &options).plan;
    let dax = rfm_plan::dax::query(query(&plan, "Latest Context Filter")).unwrap();
    // The value is computed over every row: the latest date of all areas, which the North
    // rows need not have, so G1 fails where the filter matters.
    assert!(dax.contains(
        "CALCULATE(\n            MAX('Place'[Sold On]),\n            REMOVEFILTERS('Place'[Client], 'Place'[Area])\n        )"
    ));
}

fn deviated(deviation: rfm_plan::Deviation) -> DataPlan {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Placement.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let options = PlanOptions {
        deviation: Some(deviation),
        ..PlanOptions::default()
    };
    plan(&resolution.model, &names, &options).plan
}

#[test]
fn a_nested_fixed_value_is_aggregated_once_per_combination_of_both_grains() {
    let plan = default_plan();
    let sql = sql(&plan);
    // The inner value is computed below the SELECT (Spark does not nest windows), with a rank
    // marking one row per (area, client): the outer AVG averages the clients' sums, not the
    // rows. The data source filter applies before both.
    assert!(sql.contains(
        "        sum(`amount`) OVER (PARTITION BY `client`) AS `__rfm_nested_1`,\n        row_number() OVER (PARTITION BY `area`, `client` ORDER BY `area`) AS `__rfm_nested_1_rank`,\n"
    ));
    assert!(sql.contains(
        "AS `__rfm_nested_2_rank`\n    FROM `extract`\n    WHERE (CAST(`client` AS STRING) IS NULL OR NOT"
    ));
    assert!(sql.contains(
        "CAST(avg(CASE WHEN `__rfm_nested_1_rank` = 1 THEN `__rfm_nested_1` END) OVER (PARTITION BY `area`) AS DOUBLE) AS `nested_average`"
    ));
    assert!(
        rfm_plan::dax::query(query(&plan, "Nested Average"))
            .unwrap()
            .contains("MIN('Place'[Nested Average])")
    );
}

#[test]
fn a_nested_fixed_value_averaged_over_rows_is_a_deliberate_violation() {
    let deviation = Deviation::NestedFixedPerRow;
    let plan = deviated(deviation);
    let sql = sql_with(&plan, Some(deviation));
    // Each client's sum is weighted by its number of rows.
    assert!(sql.contains(
        "CAST(avg(`__rfm_nested_1`) OVER (PARTITION BY `area`) AS DOUBLE) AS `nested_average`"
    ));
    assert!(!sql.contains("_rank"));
}

fn nested_argument_plan(formula: &str, parameters: &str, deviation: Option<Deviation>) -> DataPlan {
    let formula = formula
        .replace('&', "&amp;")
        .replace('\'', "&apos;")
        .replace('<', "&lt;");
    let xml = FIXTURE
        .replace(
            "{FIXED [Area] : AVG({FIXED [Client] : SUM([Amount])})}",
            &formula,
        )
        .replacen("<datasources>", &format!("<datasources>{parameters}"), 1);
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Placement.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let mut resolution = rfm_resolve::resolve(&workbook);
    resolution
        .model
        .worksheets
        .retain(|w| w.name == "Nested Average");
    let names = NameMap::synthetic(&workbook);
    let options = PlanOptions {
        deviation,
        ..PlanOptions::default()
    };
    plan(&resolution.model, &names, &options).plan
}

fn assert_combination_rank(formula: &str, partition: &str, outer: &str, inner: &[&str]) {
    let plain = nested_argument_plan(formula, "", None);
    query(&plain, "Nested Average");
    let text = sql(&plain);
    assert!(
        text.contains(&format!(
            "{outer}(CASE WHEN `__rfm_nested_1_rank` = 1 THEN `__rfm_nested_1` END"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "row_number() OVER (PARTITION BY {partition} ORDER BY "
        )),
        "{text}"
    );
    let layer = text
        .lines()
        .find(|line| line.ends_with(" AS `__rfm_nested_1`,"))
        .unwrap_or_else(|| panic!("{text}"));
    for expr in inner {
        assert!(layer.contains(expr), "{layer}");
    }

    let deviation = Some(Deviation::NestedFixedPerRow);
    let per_row = nested_argument_plan(formula, "", deviation);
    query(&per_row, "Nested Average");
    let text = sql_with(&per_row, deviation);
    assert!(!text.contains("_rank"), "{text}");
    assert!(
        text.lines()
            .any(|line| line.contains(" AS `nested_average`")
                && line.contains(&format!("{outer}("))
                && line.contains("`__rfm_nested_1`")),
        "{text}"
    );
}

#[test]
fn l6w_ranks_the_whole_ratio_over_one_partition() {
    assert_combination_rank(
        "{FIXED [Area] : PERCENTILE({FIXED [Client], [Area] : SUM([Amount]) / COUNT([Amount])}, 0.25)}",
        "`area`, `client`",
        "percentile",
        &["try_divide(", "sum(`amount`)", "count(`amount`)"],
    );
}

#[test]
fn l6w_ranks_a_date_difference_over_the_largest_nested_partition() {
    assert_combination_rank(
        "{FIXED [Area] : SUM(DATEDIFF('day', {FIXED [Client], [Area] : MAX([Sold On])}, {FIXED [Area] : MAX([Sold On])}) + 1)}",
        "`area`, `client`",
        "sum",
        &[
            "OVER (PARTITION BY `client`, `area`)",
            "OVER (PARTITION BY `area`)",
            " + 1",
        ],
    );
}

#[test]
fn l6w_ranks_a_scalar_function_for_a_table_scoped_average() {
    assert_combination_rank(
        "{AVG(DAY(MAKEDATE(2000, 1, {FIXED [Client] : COUNTD([Amount])})))}",
        "`client`",
        "avg",
        &[
            "make_date(",
            "collect_set(`amount`) OVER (PARTITION BY `client`)",
        ],
    );
}

#[test]
fn l6w_ranks_a_user_written_true_conditional() {
    assert_combination_rank(
        "{FIXED [Area] : SUM(IF TRUE THEN {FIXED [Client] : SUM([Amount])} END)}",
        "`area`, `client`",
        "sum",
        &["CASE WHEN TRUE THEN sum(`amount`)"],
    );
}

fn assert_nested_refusal(formula: &str, parameters: &str, message: &str) {
    let plan = nested_argument_plan(formula, parameters, None);
    let sheet = sheet(&plan, "Nested Average");
    assert!(sheet.query.is_none());
    assert_eq!(sheet.blockers.len(), 1, "{:?}", sheet.blockers);
    let blocker = &sheet.blockers[0];
    assert_eq!(blocker.construct, "fixedGrainAggregate", "{blocker:?}");
    assert!(blocker.message.ends_with(message), "{blocker:?}");
}

#[test]
fn l6w_requires_a_chain_even_when_one_partition_contains_all_the_others() {
    assert_nested_refusal(
        "{FIXED [Area] : SUM({FIXED [Area], [Client] : SUM([Amount])} + {FIXED [Area] : SUM([Amount])} + {FIXED [Client] : SUM([Amount])})}",
        "",
        "whose FIXED values' dimensions are not nested (rule L6w)",
    );
}

#[test]
fn l6_refuses_three_fixed_levels_before_spark_emission() {
    assert_nested_refusal(
        "{FIXED [Area] : MIN({FIXED [Area], MONTH([Sold On]) : SUM(IF YEAR([Sold On]) = {MAX(YEAR([Sold On]))} THEN [Amount] END)})}",
        "",
        "that reads a FIXED value nested three levels deep (rule L6/L6w)",
    );
}

#[test]
fn l6w_refuses_a_rank_over_no_dimensions() {
    assert_nested_refusal(
        "{AVG(DAY(MAKEDATE(2000, 1, {COUNTD([Amount])})))}",
        "",
        "whose FIXED values have no dimension (rule L6w)",
    );
}

#[test]
fn l6w_refuses_a_parameter_beside_a_window() {
    let parameters = "<datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>\
        <column caption='Factor' datatype='real' name='[Parameter 1]' param-domain-type='list' \
        role='measure' type='quantitative' value='1.5'>\
        <calculation class='tableau' formula='1.5' />\
        <members><member value='1.5' /><member value='2' /></members></column></datasource>";
    assert_nested_refusal(
        "{FIXED [Area] : SUM({FIXED [Client] : SUM([Amount])} + [Parameters].[Parameter 1])}",
        parameters,
        "that reads a parameter beside FIXED values (rule L6w)",
    );
}

#[test]
fn an_extreme_of_a_fixed_ratio_needs_no_rank_or_wrapper() {
    let formula = "{FIXED [Area] : MIN({FIXED [Client] : SUM([Amount]) / COUNT([Amount])})}";
    let plain = nested_argument_plan(formula, "", None);
    query(&plain, "Nested Average");
    let text = sql(&plain);
    assert!(!text.contains("_rank"), "{text}");
    assert!(text.contains("min(try_divide("), "{text}");
    let deviation = Some(Deviation::NestedFixedPerRow);
    let per_row = nested_argument_plan(formula, "", deviation);
    query(&per_row, "Nested Average");
    assert_eq!(sql_with(&per_row, deviation), text);
}

#[test]
fn a_nested_fixed_value_compared_with_its_own_member_reads_one_computed_sum() {
    let plan = default_plan();
    let sql = sql(&plan);
    // The maximum of the (area, client) sums compared with the row's own (area, client) sum:
    // both sides read the layer's one computation, so the maximal client always equals itself.
    // Two computations of a floating-point sum need not agree in the last bit.
    assert!(sql.contains(
        "CAST(CASE WHEN (max(CASE WHEN `__rfm_nested_2_rank` = 1 THEN `__rfm_nested_2` END) OVER (PARTITION BY `area`) = `__rfm_nested_2`) THEN `client` END AS STRING) AS `top_client`"
    ));
    assert_eq!(
        sql.matches("sum(`amount`) OVER (PARTITION BY `area`, `client`)")
            .count(),
        1,
        "{sql}"
    );
    query(&plan, "Top Client");
}

#[test]
fn a_nested_value_summed_again_beside_its_layer_is_a_deliberate_violation() {
    let plan = deviated(rfm_plan::Deviation::NestedValueRecomputed);
    let sql = sql(&plan);
    // The layer sums behind an always-true condition, and the comparison sums again.
    assert!(sql.contains(
        "sum(CASE WHEN TRUE THEN `amount` END) OVER (PARTITION BY `area`, `client`) AS `__rfm_nested_2`"
    ));
    assert!(sql.contains(
        "= sum(`amount`) OVER (PARTITION BY `area`, `client`)) THEN `client` END AS STRING) AS `top_client`"
    ));
}

#[test]
fn a_fixed_dimension_under_a_context_filter_fixed_in_the_workbook_is_a_window_over_its_rows() {
    // Rule L7: Tableau computes a FIXED value after the context filters. When every context
    // filter that removes rows is fixed in the workbook and keeps members of a column of the
    // model table, the value is a model column: the window is partitioned by that condition as
    // well, and is null on the rows the filter removes (which the query removes anyway). Over
    // every row, a client's total would include the other areas' amounts.
    let worksheet = "    <worksheet name='Client Total Context'>
      <table>
        <view>
          <datasources>
            <datasource caption='Place' name='federated.place' />
          </datasources>
          <datasource-dependencies datasource='federated.place'>
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column caption='Client Total' datatype='real' name='[Calc_ClientTotal]' role='dimension' type='ordinal'>
              <calculation class='tableau' formula='{FIXED [Client] : SUM([Amount])}' />
            </column>
            <column-instance column='[Calc_ClientTotal]' derivation='None' name='[none:Calc_ClientTotal:ok]' pivot='key' type='ordinal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <filter class='categorical' column='[federated.place].[none:Area:nk]' context='true'>
            <groupfilter function='member' level='[none:Area:nk]' member='&quot;North&quot;' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate' />
          </filter>
          <slices>
            <column>[federated.place].[none:Area:nk]</column>
          </slices>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>[federated.place].[none:Calc_ClientTotal:ok]</rows>
        <cols>[federated.place].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
  </worksheets>";
    let zone = "          <zone h='5000' id='12' name='Client Total Context' w='100000' x='0' y='50000' />\n        </zone>";
    let base = FIXTURE
        .replace("\r\n", "\n")
        .replace("  </worksheets>", worksheet)
        .replacen("        </zone>", zone, 1);
    let control = base.replacen(
        "        </zone>",
        "          <zone h='3125' id='13' mode='checkdropdown' name='Client Total Context' param='[federated.place].[none:Area:nk]' type-v2='filter' w='100000' x='0' y='55000' />\n        </zone>",
        1,
    );
    let plan_of = |xml: &str, deviation: Option<rfm_plan::Deviation>| {
        let raw = read(
            Cursor::new(xml.as_bytes()),
            "Placement.twb",
            &Limits::default(),
        )
        .unwrap();
        let workbook = extract(&raw).unwrap().workbook;
        let resolution = rfm_resolve::resolve(&workbook);
        let names = NameMap::synthetic(&workbook);
        let options = PlanOptions {
            deviation,
            ..PlanOptions::default()
        };
        plan(&resolution.model, &names, &options).plan
    };

    let planned = plan_of(&base, None);
    let q = query(&planned, "Client Total Context");
    let text = rfm_plan::dax::query(q).unwrap();
    assert!(text.contains("'Place'[Client Total]"), "{text}");
    assert!(
        text.contains("TREATAS({\"North\"}, 'Place'[Area])"),
        "{text}"
    );
    let sql = sql(&planned);
    let column = sql
        .lines()
        .find(|l| l.contains("AS `client_total`"))
        .unwrap_or_else(|| panic!("{sql}"));
    assert!(
        column.contains("CASE WHEN ") && column.contains("PARTITION BY `client`, "),
        "{column}"
    );
    assert!(column.contains("'North'"), "{column}");
    // The other worksheets are planned as before: the column is the new worksheet's own.
    let before = default_plan();
    for w in &before.worksheets {
        assert_eq!(sheet(&planned, &w.name).query, w.query, "{}", w.name);
    }

    // A context filter a viewer can change through a control is not fixed: still blocked.
    let shown = plan_of(&control, None);
    let w = sheet(&shown, "Client Total Context");
    assert!(w.query.is_none());
    assert!(
        w.blockers.iter().any(|b| b.construct == "dynamicFixed"
            && b.message
                .contains("is set by a control a viewer can change")),
        "{:?}",
        w.blockers
    );

    // The deliberate violation: the window over every row, with no condition.
    let deviated = plan_of(&base, Some(rfm_plan::Deviation::FixedIgnoresContextFilters));
    let sql = self::sql(&deviated);
    let column = sql
        .lines()
        .find(|l| l.contains("AS `client_total`"))
        .unwrap_or_else(|| panic!("{sql}"));
    // The window over every row is the one the nested layer already computes, so the column
    // reads it; with no condition, the rows the filter removes are summed too.
    assert_eq!(
        column.trim(),
        "CAST(`__rfm_nested_1` AS DOUBLE) AS `client_total`,",
        "{sql}"
    );
    assert!(sql.contains("sum(`amount`) OVER (PARTITION BY `client`) AS `__rfm_nested_1`"));
    assert!(!column.contains("'North'"), "{column}");
}

const L10_LATEST: &str =
    "{FIXED [Area] : MAX(IF [Sold On] = {FIXED : MAX([Sold On])} THEN [Amount] END)}";

fn nested_value_plan(
    formula: &str,
    extra_columns: &str,
    deviation: Option<rfm_plan::Deviation>,
) -> DataPlan {
    let worksheet = format!(
        "    <worksheet name='Nested Value'>
      <table>
        <view>
          <datasources>
            <datasource caption='Place' name='federated.place' />
          </datasources>
          <datasource-dependencies datasource='federated.place'>
            {extra_columns}
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column caption='Nested Value' datatype='real' name='[Calc_NestedValue]' role='dimension' type='ordinal'>
              <calculation class='tableau' formula='{formula}' />
            </column>
            <column-instance column='[Calc_NestedValue]' derivation='None' name='[none:Calc_NestedValue:ok]' pivot='key' type='ordinal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>[federated.place].[none:Calc_NestedValue:ok]</rows>
        <cols>[federated.place].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
  </worksheets>"
    );
    let zone = "          <zone h='5000' id='12' name='Nested Value' w='100000' x='0' y='50000' />\n        </zone>";
    let xml = FIXTURE
        .replace("\r\n", "\n")
        .replace("  </worksheets>", &worksheet)
        .replacen("        </zone>", zone, 1);
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Placement.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let options = PlanOptions {
        deviation,
        ..PlanOptions::default()
    };
    let plan = plan(&resolution.model, &names, &options).plan;
    for w in default_plan().worksheets {
        assert_eq!(sheet(&plan, &w.name).query, w.query, "{}", w.name);
    }
    plan
}

fn nested_value_blockers(plan: &DataPlan) -> Vec<&str> {
    sheet(plan, "Nested Value")
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect()
}

fn nested_value_line(sql: &str) -> &str {
    sql.lines()
        .find(|l| l.contains(" AS `nested_value`"))
        .unwrap_or_else(|| panic!("{sql}"))
}

fn assert_nested_date_window(sql: &str, window: &str) {
    let outer = nested_value_line(sql);
    // The derive select reads the alias of the inner window, which Spark computes below it.
    let inner = sql
        .lines()
        .find(|l| l.contains(window) && l.contains(" AS `__rfm_nested_"))
        .unwrap_or_else(|| panic!("{sql}"));
    let (_, alias) = inner.rsplit_once(" AS ").unwrap();
    let alias = alias.trim_end_matches(',');
    assert!(
        outer.contains(&format!("CASE WHEN (`sold_on` = {alias})")),
        "{outer}"
    );
    assert!(outer.contains("OVER (PARTITION BY `area`)"), "{outer}");
}

#[test]
fn rule_l10_a_nested_fixed_row_value_keeps_its_own_grain() {
    let plan = nested_value_plan(L10_LATEST, "", None);
    query(&plan, "Nested Value");
    assert!(nested_value_blockers(&plan).is_empty());
    assert_nested_date_window(&sql(&plan), "max(`sold_on`) OVER ()");
}

#[test]
fn rule_l10_a_value_that_also_reads_a_row_field_can_be_summed() {
    let plan = nested_value_plan(
        "{FIXED [Area] : SUM([Amount] - {FIXED [Client] : AVG([Amount])})}",
        "",
        None,
    );
    query(&plan, "Nested Value");
    assert!(nested_value_blockers(&plan).is_empty());
    let text = sql(&plan);
    let column = nested_value_line(&text);
    assert!(
        text.contains("avg(`amount`) OVER (PARTITION BY `client`)"),
        "{text}"
    );
    assert!(
        column.contains("sum((`amount` - ") && column.contains("OVER (PARTITION BY `area`)"),
        "{column}"
    );
}

#[test]
fn rule_l10_a_fixed_only_ratio_cannot_be_summed_but_can_take_its_maximum() {
    let formula =
        "{FIXED [Area] : SUM({FIXED [Client] : SUM([Amount])} / {FIXED [Area] : SUM([Amount])})}";
    let sum = nested_value_plan(formula, "", None);
    let max = nested_value_plan(&formula.replacen("SUM(", "MAX(", 1), "", None);
    assert_eq!(
        (nested_value_blockers(&sum), nested_value_blockers(&max)),
        (vec!["fixedGrainAggregate"], vec![]),
    );
    assert!(sheet(&sum, "Nested Value").query.is_none());
    assert!(
        sheet(&sum, "Nested Value").blockers[0]
            .message
            .ends_with("whose FIXED values' dimensions are not nested (rule L6w)"),
    );
    query(&max, "Nested Value");
}

#[test]
fn rule_l10_a_refused_percentile_is_named_percentile_not_median() {
    let ratio = "{FIXED [Client] : SUM([Amount])} / {FIXED [Area] : SUM([Amount])}";
    let message = |aggregate: &str| {
        let plan = nested_value_plan(&format!("{{FIXED [Area] : {aggregate}}}"), "", None);
        sheet(&plan, "Nested Value")
            .blockers
            .iter()
            .find(|b| b.construct == "fixedGrainAggregate")
            .map(|b| b.message.clone())
            .unwrap_or_else(|| panic!("{aggregate}"))
    };
    assert!(
        message(&format!("MEDIAN({ratio})")).starts_with("MEDIAN of a row value"),
        "MEDIAN"
    );
    let percentile = message(&format!("PERCENTILE({ratio}, 0.25)"));
    assert!(
        percentile.starts_with("PERCENTILE of a row value"),
        "{percentile}"
    );
}

#[test]
fn rule_l10_a_fixed_in_an_outer_lod_dimension_still_blocks() {
    let high =
        "<column caption='High' datatype='boolean' name='[High]' role='dimension' type='nominal'>
              <calculation class='tableau' formula='[Amount] &gt; {FIXED : AVG([Amount])}' />
            </column>";
    let plan = nested_value_plan("{FIXED [High] : SUM([Amount])}", high, None);
    assert!(sheet(&plan, "Nested Value").query.is_none());
    assert_eq!(nested_value_blockers(&plan), ["nestedLod"]);
}

#[test]
fn rule_l10_an_include_in_an_outer_lod_body_still_blocks() {
    let plan = nested_value_plan(
        "{FIXED [Area] : SUM([Amount] - {INCLUDE [Client] : AVG([Amount])})}",
        "",
        None,
    );
    assert!(sheet(&plan, "Nested Value").query.is_none());
    assert_eq!(nested_value_blockers(&plan), ["nestedLod"]);
}

#[test]
fn rule_l10_reading_the_inner_value_per_row_is_a_deliberate_violation() {
    let deviation = rfm_plan::Deviation::from_name("nested-fixed-row-value")
        .expect("nested-fixed-row-value deviation");
    let plan = nested_value_plan(L10_LATEST, "", Some(deviation));
    query(&plan, "Nested Value");
    assert!(nested_value_blockers(&plan).is_empty());
    let text = sql(&plan);
    let column = nested_value_line(&text);
    assert!(
        column.contains("CASE WHEN (`sold_on` = `sold_on`)"),
        "{column}"
    );
    assert!(!column.contains("OVER ()"), "{column}");
}

#[test]
fn rule_l10_partitioning_the_inner_value_by_outer_dimensions_is_a_deliberate_violation() {
    let deviation = rfm_plan::Deviation::from_name("nested-fixed-in-outer-partition")
        .expect("nested-fixed-in-outer-partition deviation");
    let plan = nested_value_plan(L10_LATEST, "", Some(deviation));
    query(&plan, "Nested Value");
    assert!(nested_value_blockers(&plan).is_empty());
    assert_nested_date_window(&sql(&plan), "max(`sold_on`) OVER (PARTITION BY `area`)");
}

#[test]
fn rule_l10_r2_preserves_a_partition_that_already_has_the_outer_dimensions() {
    let r2 = Some(rfm_plan::Deviation::NestedFixedInOuterPartition);
    let coincident = "{FIXED [Area] : SUM([Amount] - {FIXED [Area], [Client] : AVG([Amount])})}";
    let plain = nested_value_plan(coincident, "", None);
    let deviated = nested_value_plan(coincident, "", r2);
    for plan in [&plain, &deviated] {
        query(plan, "Nested Value");
        assert!(nested_value_blockers(plan).is_empty());
    }
    assert_eq!(sql(&plain), sql(&deviated));
    assert_eq!(plain, deviated);

    let differing = "{FIXED [Area] : SUM([Amount] - {FIXED [Client] : AVG([Amount])})}";
    for (deviation, partition) in [(None, "`client`"), (r2, "`client`, `area`")] {
        let plan = nested_value_plan(differing, "", deviation);
        query(&plan, "Nested Value");
        assert!(nested_value_blockers(&plan).is_empty());
        let text = sql(&plan);
        let window = format!("avg(`amount`) OVER (PARTITION BY {partition})");
        let alias = text
            .lines()
            .filter_map(|line| line.rsplit_once(" AS "))
            .find_map(|(expr, alias)| {
                (expr.contains(&window) && alias.starts_with("`__rfm_nested_"))
                    .then_some(alias.trim_end_matches(','))
            })
            .unwrap_or_else(|| panic!("{text}"));
        assert!(
            nested_value_line(&text).contains(&format!("`amount` - {alias}")),
            "{text}"
        );
    }
}

#[test]
fn snapshots() {
    let plan = default_plan();
    insta::assert_json_snapshot!("placement_plan", plan);
    insta::assert_snapshot!("placement_sql", sql(&plan));
    let mut queries = String::new();
    for w in &plan.worksheets {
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
    insta::assert_snapshot!("placement_dax", queries);
}
