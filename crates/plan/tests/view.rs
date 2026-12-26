#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of the shape of the view and of table calculations, on two synthetic workbooks.
//!
//! `fixtures/view_table_calcs.twb` varies table calculations: windows with and without a
//! frame, a running average, a difference (a lookup then an expression), a rank, an index,
//! partitions by a view dimension and by a row-level calculated dimension, percent of total
//! over the whole view, within a partition and under a filter, a measure that is null for
//! some marks, a hostile name, and the addressing orders that must block (no setting, a field
//! outside the view, the pane, a sort, a text order, another table calculation, a level of
//! the addressing).
//!
//! `fixtures/view_shape.twb` varies the shape of the view: panes at one grain and at several,
//! Measure Names with Measure Values (with a hostile member), the table's count of rows, an
//! hour's full range (guarded), and what must block (a table calculation among panes at
//! different grains, generated coordinates, Measure Names without Measure Values).
//!
//! `fixtures/view_grains.twb` varies layers and grains: layers at the view's grain in each
//! arrangement Tableau was seen to list once per layer or once (measures side by side, a dual
//! axis of one measure or of two) and in arrangements that block, layers of a dual axis merged
//! at one grain among panes at different grains, a measure filter and table
//! calculations among panes at different grains, Measure Names across grains, and grand totals
//! and subtotals (which block).
//!
//! `fixtures/view_calc_filters.twb` varies filters on table calculations (stage 8): a hidden
//! `INDEX()` compared with a parameter, a range over a hidden index, a filter on a shown running
//! sum and on percent of total, a `LOOKUP` comparison kept where true and where not false (its
//! first mark is null), the same comparison shown (which blocks), hidden members of a dimension
//! under a percent of total and under a sum, and what must block (text order, panes at
//! different grains).
//!
//! `fixtures/view_measure_layers.twb` varies the layers of Measure Names: one pane named by its
//! axis measure, a layer Measure Names names beside one it does not (also beside a layer coloured
//! by a flag, or by a table calculation that reads the named measure or a copy of it), Measure
//! Values on one layer beside an unnamed or a named layer, and what must block (Measure Names on
//! a header, two unnamed layers, a measure beside Measure Values on its layer, a flag that reads
//! another layer's measure, a table calculation under a measure filter, over layers at different
//! groupings, or of true or false).
//!
//! `fixtures/view_shared_columns.twb` puts fields that read one physical column in panes at
//! different grains: a dimension and a copy of it, and three calculations that fold to one
//! constant, of text and of true or false. A grain whose panes do not show a field holds null
//! for it. A sort by a measure that some of the grains do not draw blocks.
//!
//! `fixtures/view_full_range.twb` shows missing values: of a month alone and crossed with a
//! dimension (guarded), and of a year and a text dimension (which block).
//!
//! `fixtures/view_table_calc_sorts.twb` sorts the view on a dimension an `INDEX()` addresses:
//! by a computed and by a shelf sort over the whole grain and a manual order (which plan), and
//! one of two addressed dimensions or a nested sort over a completed domain (which block).
//! Variants cover partitioned field sorts and defaults on a derived dimension.
//!
//! `fixtures/view_totals.twb` draws grand totals of rows, of columns and of both, and what is
//! left out by name (a total using another aggregation, a totalled dimension on the marks
//! card, subtotals).
//!
//! `fixtures/view_tooltips.twb` puts fields in tooltips: on the tooltip shelf, in the tooltip's
//! text (written with and without a derivation, on no other shelf, a parameter), and over panes at
//! different grains; each is mapped to the result column that carries it on its pane.
//!
//! `fixtures/view_quick.twb` varies quick table calculations: a difference, a percent
//! difference, a moving average, a rank down the table and within a cell (which plan), and a
//! difference at a level of its addressing (which blocks).
//!
//! `fixtures/view_order_values.twb` sorts a header by a measure the app cannot order it by from
//! the rows it draws: a distinct count over rows finer than the header (with a total of the
//! rows), an average nested within an enclosing header, a member of Measure Values and an
//! average beside it under one fold of Measure Names, and what needs no value of its own (one
//! row per member, the measure already returned, a sum) or cannot have one, named for why (a
//! measure filter, panes at several grains, a sort by a dimension).
//!
//! Each rule is asserted by name, each deliberate violation by what it changes, and the plans
//! and queries are snapshot-tested.

use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::plan::{
    ColumnRef, DataPlan, ExistenceRule, FilterOrigin, FilterPredicate, FrameBound, GuardKind,
    InputTest, Literal, LodRealization, NothingReason, ParameterEffectKind, ParameterSite,
    PlanInput, QueryPlan, QueryVariant, RequestIssuer, ResultColumn, ResultSource, ScalarType,
    TableCalcFilter, TableCalcFunction, TableCalcPlan, TieOrder, TotalKind, TotalPlan, WindowFrame,
    WorksheetPlan,
};
use rfm_ir::semantic::{
    ACTION_FILTER, FilterKind, MemberMode, Place, SCENARIO_FILTER, SemanticModel, ViewRole,
};
use rfm_ir::workbook::Workbook;
use rfm_ir::{NodeId, workbook::reference::FieldRef};
use rfm_plan::names::KeyCounts;
use rfm_plan::template::{self, Rendering, State};
use rfm_plan::{Deviation, Experiments, NameMap, PlanOptions, Planning, plan, plan_with};
use rfm_tableau::{Limits, extract, read};

const TABLE_CALCS: &str = include_str!("fixtures/view_table_calcs.twb");
const SHAPE: &str = include_str!("fixtures/view_shape.twb");
const GRAINS: &str = include_str!("fixtures/view_grains.twb");
const CALC_PARAMS: &str = include_str!("fixtures/view_calc_params.twb");
const CALC_FILTERS: &str = include_str!("fixtures/view_calc_filters.twb");
const FULL_RANGE: &str = include_str!("fixtures/view_full_range.twb");
const SORTS: &str = include_str!("fixtures/view_table_calc_sorts.twb");
const TOTALS: &str = include_str!("fixtures/view_totals.twb");
const QUICK: &str = include_str!("fixtures/view_quick.twb");
const LAYERS: &str = include_str!("fixtures/view_measure_layers.twb");
const SHARED: &str = include_str!("fixtures/view_shared_columns.twb");
const TOOLTIPS: &str = include_str!("fixtures/view_tooltips.twb");
const ORDER_VALUES: &str = include_str!("fixtures/view_order_values.twb");

fn plan_fixture(fixture: &str, file: &str, deviation: Option<Deviation>) -> Planning {
    let xml = fixture.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), file, &Limits::default()).unwrap();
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
}

/// The plan with rule S1 off (Experiments::sort_measures): every sort-by measure the result would
/// not return blocks.
fn plan_without_s1(fixture: &str, file: &str, deviation: Option<Deviation>) -> DataPlan {
    let xml = fixture.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), file, &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan_with(
        &resolution.model,
        &names,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
        &Experiments {
            sort_measures: false,
            ..Experiments::default()
        },
    )
    .plan
}

fn calcs() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(TABLE_CALCS, "Calcs.twb", None))
        .plan
}

fn shape() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(SHAPE, "Shape.twb", None))
        .plan
}

fn grains() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(GRAINS, "Grains.twb", None))
        .plan
}

fn layers() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(LAYERS, "Layers.twb", None))
        .plan
}

fn shared() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(SHARED, "Shared.twb", None))
        .plan
}

fn calc_filters() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(CALC_FILTERS, "CalcFilters.twb", None))
        .plan
}

fn totals() -> &'static Planning {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    PLANNING.get_or_init(|| plan_fixture(TOTALS, "Totals.twb", None))
}

fn quick() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(QUICK, "Quick.twb", None))
        .plan
}

fn total<'a>(plan: &'a DataPlan, name: &str, kind: TotalKind) -> &'a TotalPlan {
    sheet(plan, name)
        .totals
        .iter()
        .find(|t| t.kind == kind)
        .unwrap_or_else(|| panic!("{name} has no {}", kind.as_str()))
}

fn deviated(deviation: Deviation) -> DataPlan {
    plan_fixture(TABLE_CALCS, "Calcs.twb", Some(deviation)).plan
}

fn sheet<'a>(plan: &'a DataPlan, name: &str) -> &'a WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn query<'a>(plan: &'a DataPlan, name: &str) -> &'a QueryPlan {
    let ws = sheet(plan, name);
    ws.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", ws.blockers))
}

fn calc<'a>(plan: &'a DataPlan, sheet: &str, name: &str) -> &'a TableCalcPlan {
    query(plan, sheet)
        .table_calcs
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no table calculation {name} in {sheet}"))
}

fn dax(plan: &DataPlan, name: &str) -> String {
    rfm_plan::dax::query(query(plan, name)).unwrap()
}

fn blocked(plan: &DataPlan) -> Vec<(&str, Vec<&str>)> {
    plan.worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            (
                w.name.as_str(),
                w.blockers.iter().map(|b| b.construct.as_str()).collect(),
            )
        })
        .collect()
}

fn columns(refs: &[ColumnRef]) -> Vec<&str> {
    refs.iter().map(|c| c.column.as_str()).collect()
}

const YEAR: &str = "Sold On (Year)";

fn current(offset: i64) -> FrameBound {
    FrameBound::Current { offset }
}

#[test]
fn table_calcs_that_cannot_be_addressed_exactly_block() {
    assert_eq!(
        blocked(calcs()),
        vec![
            ("Index At Level", vec!["tableCalcOrdering:atLevel"]),
            (
                "Index Stacked By Color",
                vec!["tableCalcOrdering:marksCard"]
            ),
            ("No Setting", vec!["tableCalcOrdering:default"]),
            ("Outside Grain", vec!["tableCalcOrdering:outsideGrain"]),
            ("Pane Ordering", vec!["tableCalcOrdering:Pane"]),
            (
                "Partition By Table Calc",
                vec!["tableCalcOrdering:computedDimension"]
            ),
            ("Share Of Circles", vec!["tableCalcOrdering:marksCard"]),
            (
                "Share Of Group Within Member",
                vec!["tableCalcOrdering:groupBase"]
            ),
            ("Sorted Within Area", vec!["tableCalcSort"]),
            ("Text Order", vec!["tableCalcTextOrder:undeclared"]),
        ]
    );
    assert_eq!(calcs().worksheets.len(), 39);
}

/// `fixtures/view_table_calcs.twb` with `Area` under the declared `collation`.
fn calcs_under(collation: &str) -> DataPlan {
    let fixture = TABLE_CALCS.replace("\r\n", "\n").replacen(
        "<remote-name>Area</remote-name>",
        &format!("<remote-name>Area</remote-name>\n              <collation flag='0' name='{collation}' />"),
        1,
    );
    plan_fixture(&fixture, "Calcs.twb", None).plan
}

#[test]
fn a_total_beside_a_text_rank_removes_the_rank_with_the_text() {
    // The rank is grouped beside the text, so a total that removed only the text would still be
    // held to each member by its rank (every share 1: G1 against Tableau on a public sankey).
    let fixture = TABLE_CALCS.replace("\r\n", "\n").replacen(
        "<remote-name>Area</remote-name>",
        "<remote-name>Area</remote-name>\n              <collation flag='0' name='LEN_RUS_S2' />",
        1,
    );
    let start = fixture.find("<worksheet name='Text Order'>").unwrap();
    let end = start + fixture[start..].find("</worksheet>").unwrap();
    let sheet_text = fixture[start..end]
        .replacen(
            "<column-instance column='[Area]'",
            "<column caption='Share' datatype='real' name='[Calc_Share]' role='measure' \
             type='quantitative'>\n              <calculation class='tableau' \
             formula='SUM([Amount]) / TOTAL(SUM([Amount]))' />\n            </column>\n            \
             <column-instance column='[Calc_Share]' derivation='User' \
             name='[usr:Calc_Share:qk]' pivot='key' type='quantitative'>\n              \
             <table-calc ordering-type='Columns' />\n            </column-instance>\n            \
             <column-instance column='[Area]'",
            1,
        )
        .replacen(
            "<cols>[federated.shop].[usr:Calc_RunSum:qk]</cols>",
            "<cols>([federated.shop].[usr:Calc_RunSum:qk] + [federated.shop].[usr:Calc_Share:qk])</cols>",
            1,
        );
    let fixture = format!("{}{sheet_text}{}", &fixture[..start], &fixture[end..]);
    let plan = plan_fixture(&fixture, "Calcs.twb", None).plan;
    assert!(sheet(&plan, "Text Order").blockers.is_empty());
    let q = query(&plan, "Text Order");
    assert_eq!(q.table_calcs[0].ranks[0].column, "Area (rank)");
    let text = dax(&plan, "Text Order");
    assert!(
        text.contains("REMOVEFILTERS('Shop'[Area], 'Shop'[Area (rank)])"),
        "{text}"
    );
}
#[test]
fn a_table_calculation_along_text_orders_by_a_staged_rank() {
    let plan = calcs_under("LEN_RUS_S2");
    assert!(sheet(&plan, "Text Order").blockers.is_empty());
    let q = query(&plan, "Text Order");
    let calc = &q.table_calcs[0];
    assert_eq!(calc.ranks.len(), 1);
    let rank = &calc.ranks[0];
    assert_eq!(rank.column, "Area (rank)");
    // The rank orders, the text breaks no tie the rank leaves (values equal under the
    // collation share a rank and the model merges them).
    assert_eq!(calc.order_by[0], *rank);
    assert_eq!(calc.order_by[1].column, "Area");
    assert!(q.group_by.contains(rank));
    assert!(!q.result.iter().any(|c| c.name.contains("rank")));

    let shown = dax(&plan, "Text Order");
    assert!(
        shown.contains("ORDERBY('Shop'[Area (rank)], ASC, 'Shop'[Area], ASC)"),
        "{shown}"
    );
    assert!(
        shown.contains("ISEMPTY(FILTER(__result, ISBLANK('Shop'[Area (rank)])))"),
        "{shown}"
    );

    let sql: Vec<String> = plan
        .designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .map(|t| t.sql)
        .collect();
    let ranked = sql
        .iter()
        .find(|s| s.contains("area__rank"))
        .unwrap_or_else(|| panic!("no rank column in {sql:#?}"));
    assert!(
        ranked.contains("dense_rank() OVER (ORDER BY `__rfm_v`)"),
        "{ranked}"
    );
    assert!(
        ranked.contains("SELECT DISTINCT `area` COLLATE UNICODE_CI AS"),
        "{ranked}"
    );
    assert!(!ranked.contains("COLLATE UNICODE_CI_AI"), "{ranked}");

    // A worksheet that orders by no text gets no rank, and plans as it did.
    let plain = calcs();
    for w in &plan.worksheets {
        if w.name != "Text Order" {
            assert_eq!(
                w.query.as_ref().map(|q| (&q.group_by, &q.table_calcs)),
                sheet(plain, &w.name)
                    .query
                    .as_ref()
                    .map(|q| (&q.group_by, &q.table_calcs)),
                "{}",
                w.name
            );
        }
    }
}

#[test]
fn a_text_order_under_a_collation_spark_does_not_reproduce_blocks_by_name() {
    for (collation, member) in [
        // Spanish tailors the root order (ñ); Swedish too (å, ä, ö after z).
        ("LES_RES_S2", "tableCalcTextOrder:collation"),
        ("LSV_RSE", "tableCalcTextOrder:collation"),
        ("LFR_RCA_S2", "tableCalcTextOrder:collation"),
        ("unknown", "tableCalcTextOrder:collation"),
    ] {
        let plan = calcs_under(collation);
        let got: Vec<&str> = sheet(&plan, "Text Order")
            .blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect();
        assert_eq!(got, vec![member], "{collation}");
    }
}

/// `fixtures/view_table_calcs.twb` under a collation Spark reproduces, with `aliases` in the
/// declaration of `Area` and `options` in its data source.
fn calcs_aliased(aliases: &str, options: &str, deviation: Option<Deviation>) -> DataPlan {
    let fixture = TABLE_CALCS
        .replace("\r\n", "\n")
        .replacen(
            "<column datatype='string' name='[Area]' role='dimension' type='nominal' />",
            &format!(
                "<column datatype='string' name='[Area]' role='dimension' type='nominal'>\n        \
                 <aliases>\n          {aliases}\n        </aliases>\n      </column>{options}"
            ),
            1,
        )
        .replacen(
            "<remote-name>Area</remote-name>",
            "<remote-name>Area</remote-name>\n              <collation flag='0' name='LEN_RUS_S2' />",
            1,
        );
    plan_fixture(&fixture, "Calcs.twb", deviation).plan
}

#[test]
fn a_table_calculation_along_members_with_aliases_blocks_by_name() {
    // Tableau orders a dimension by its members' alias text (a captured index along a text
    // dimension puts the aliased member where its alias sorts); how it orders two members
    // that share an alias is not established, so that blocks by name.
    let constructs = |plan: &DataPlan| -> Vec<String> {
        sheet(plan, "Text Order")
            .blockers
            .iter()
            .map(|b| b.construct.clone())
            .collect()
    };
    let plan = calcs_aliased(
        "<alias key='\"North\"' value='Same' />\n          <alias key='\"South\"' value='same' />",
        "",
        None,
    );
    assert_eq!(constructs(&plan), vec!["tableCalcTextOrder:alias"]);
    // Aliases that reorder the members, or that begin with no letter, plan by the alias rank.
    for aliases in [
        "<alias key='\"North\"' value='Zenith' />\n          <alias key='\"South\"' value='Alpha' />",
        "<alias key='\"North\"' value='#1' />",
        "<alias key='\"North\"' value='' />",
    ] {
        let plan = calcs_aliased(aliases, "", None);
        assert!(
            constructs(&plan).is_empty(),
            "{aliases}: {:?}",
            constructs(&plan)
        );
        let calc = &query(&plan, "Text Order").table_calcs[0];
        assert_eq!(calc.ranks[0].column, "Area (alias rank)", "{aliases}");
    }
    // An alias that repeats its member changes nothing, and a data source that turns aliases
    // off shows, and orders by, the members.
    for plan in [
        calcs_aliased("<alias key='\"North\"' value='North' />", "", None),
        calcs_aliased(
            "<alias key='\"North\"' value='Zenith' />",
            "\n      <aliases enabled='no' />",
            None,
        ),
    ] {
        assert!(constructs(&plan).is_empty(), "{:?}", constructs(&plan));
        let calc = &query(&plan, "Text Order").table_calcs[0];
        assert_eq!((calc.ranks.len(), calc.aliased.len()), (1, 0));
        assert_eq!(calc.ranks[0].column, "Area (rank)");
    }
}

/// The Spark statements of every design column of `plan`.
fn derive_statements(plan: &DataPlan) -> Vec<String> {
    plan.designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .map(|t| t.sql)
        .collect()
}

#[test]
fn a_table_calculation_along_aliased_members_orders_by_the_alias_rank() {
    // The marks order by a staged rank of the text Tableau shows: each aliased member's
    // alias, every other member's own text, under the column's collation. The query refuses a
    // result where two marks of different members share that rank, whose order is unknown.
    let plan = calcs_aliased(
        "<alias key='\"North\"' value='Zenith' />\n          <alias key='\"South\"' value='Alpha' />",
        "",
        None,
    );
    let w = sheet(&plan, "Text Order");
    assert!(w.blockers.is_empty(), "{:?}", w.blockers);
    let calc = &query(&plan, "Text Order").table_calcs[0];
    let rank = &calc.ranks[0];
    assert_eq!(rank.column, "Area (alias rank)");
    assert_eq!(calc.order_by[0], *rank);
    assert_eq!(calc.order_by[1].column, "Area");
    let got: Vec<(&str, &str)> = calc
        .aliased
        .iter()
        .map(|a| (a.column.column.as_str(), a.rank.column.as_str()))
        .collect();
    assert_eq!(got, vec![("Area", "Area (alias rank)")]);

    let sql = derive_statements(&plan);
    let ranked = sql
        .iter()
        .find(|s| s.contains("area__alias_rank"))
        .unwrap_or_else(|| panic!("no alias rank column in {sql:#?}"));
    let shown = "(CASE WHEN `area` COLLATE UNICODE_CI = 'North' THEN 'Zenith' WHEN `area` \
                 COLLATE UNICODE_CI = 'South' THEN 'Alpha' ELSE `area` END)";
    assert!(
        ranked.contains(&format!("SELECT DISTINCT {shown} COLLATE UNICODE_CI AS")),
        "{ranked}"
    );
    assert!(ranked.contains("WHERE `area` IS NOT NULL"), "{ranked}");
    assert!(
        ranked.contains(&format!("= {shown} COLLATE UNICODE_CI)")),
        "{ranked}"
    );

    let alias: Vec<_> = w
        .guards
        .iter()
        .filter(|g| g.kind == GuardKind::AliasOrder)
        .collect();
    assert_eq!(alias.len(), 1, "{:?}", w.guards);
    let text = dax(&plan, "Text Order");
    assert!(
        text.contains("ORDERBY('Shop'[Area (alias rank)], ASC, 'Shop'[Area], ASC)"),
        "{text}"
    );
    assert!(
        text.contains(
            "COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@r\", 'Shop'[Area (alias rank)], \
             \"@v\", 'Shop'[Area]))) = COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@r\", \
             'Shop'[Area (alias rank)])))"
        ),
        "{text}"
    );
    assert!(
        text.contains(&format!("ERROR(\"{}\")", alias[0].message)),
        "{text}"
    );
}

#[test]
fn the_alias_order_ignored_deviation_orders_by_the_stored_text() {
    let plan = calcs_aliased(
        "<alias key='\"North\"' value='Zenith' />\n          <alias key='\"South\"' value='Alpha' />",
        "",
        Some(Deviation::AliasOrderIgnored),
    );
    let w = sheet(&plan, "Text Order");
    assert!(w.blockers.is_empty(), "{:?}", w.blockers);
    let calc = &query(&plan, "Text Order").table_calcs[0];
    assert_eq!(calc.ranks[0].column, "Area (rank)");
    assert!(calc.aliased.is_empty());
    assert!(!w.guards.iter().any(|g| g.kind == GuardKind::AliasOrder));
    let sql = derive_statements(&plan);
    assert!(
        sql.iter()
            .any(|s| s.contains("area__rank") && !s.contains("THEN 'Zenith'")),
        "{sql:#?}"
    );
    assert!(
        !sql.iter().any(|s| s.contains("area__alias_rank")),
        "{sql:#?}"
    );
}

/// The layers of "Named Beside A Window Flag", which share their table calculation, with an
/// INDEX on the circles' colour in place of the flag, addressing `table_calc`, `columns` on
/// Columns, and the text of Area and Channel ordered by `collation`.
fn layers_with_an_index(table_calc: &str, columns: &str, collation: &str) -> DataPlan {
    let name = "Named Beside A Window Flag";
    let mut fixture = LAYERS.replace("\r\n", "\n");
    for field in ["Area", "Channel"] {
        fixture = fixture.replacen(
            &format!("<remote-name>{field}</remote-name>"),
            &format!(
                "<remote-name>{field}</remote-name>\n              <collation flag='0' name='{collation}' />"
            ),
            1,
        );
    }
    let start = fixture.find(&format!("<worksheet name='{name}'>")).unwrap();
    let end = start + fixture[start..].find("</worksheet>").unwrap();
    let definition = "<column caption='Index' datatype='integer' name='[Calc_Index]' role='measure' type='quantitative'><calculation class='tableau' formula='INDEX()' /></column>";
    let sheet_xml = fixture[start..end]
        .replace(
            "<column-instance column='[Area]'",
            &format!(
                "{definition}<column datatype='string' name='[Channel]' role='dimension' type='nominal' /><column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' /><column-instance column='[Calc_Index]' derivation='User' name='[usr:Calc_Index:qk]' pivot='key' type='quantitative'>{table_calc}</column-instance><column-instance column='[Area]'"
            ),
        )
        .replace(
            "<color column='[federated.shop].[usr:Calc_Peak:nk]' />",
            "<color column='[federated.shop].[usr:Calc_Index:qk]' />",
        )
        .replace(
            "<cols>[federated.shop].[none:Area:nk]</cols>",
            &format!("<cols>{columns}</cols>"),
        );
    assert!(sheet_xml.contains("usr:Calc_Index:qk]' />"), "{sheet_xml}");
    let fixture = format!("{}{}{}", &fixture[..start], sheet_xml, &fixture[end..]).replacen(
        "<extract ",
        &format!("{definition}\n      <extract "),
        1,
    );
    plan_fixture(&fixture, "Layers.twb", None).plan
}

#[test]
fn a_text_order_across_grains_blocks_by_its_own_name_only() {
    // An index along the area's text over layers that share it: the rank is requested, then
    // left out of the grouping the union cannot pad, so no emitter error follows.
    let plan = layers_with_an_index(
        "<table-calc ordering-field='[federated.shop].[Area]' ordering-type='Field' />",
        "[federated.shop].[none:Area:nk]",
        "LEN_RUS_S2",
    );
    let got: Vec<&str> = sheet(&plan, "Named Beside A Window Flag")
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(got, vec!["tableCalcTextOrder:panes"]);
}

#[test]
fn a_completed_domain_across_grains_blocks() {
    // An index across two nested headers over layers that share it: the domain Tableau
    // completes is checked at query time at one grain only.
    let plan = layers_with_an_index(
        "<table-calc ordering-type='Rows' />",
        "([federated.shop].[none:Channel:nk] / [federated.shop].[none:Area:nk])",
        "binary",
    );
    let w = sheet(&plan, "Named Beside A Window Flag");
    assert!(w.query.is_none());
    assert!(
        w.blockers.iter().any(|b| b.construct == "domainCompletion"
            && b.message.contains("panes at different grains")),
        "{:?}",
        w.blockers
    );
}

#[test]
fn the_shapes_that_are_not_reproduced_block() {
    assert_eq!(
        blocked(shape()),
        vec![
            (
                "Map Coordinates",
                vec![
                    "generated:GeneratedLatitude",
                    "generated:GeneratedLongitude"
                ]
            ),
            ("Measure Values Beside A Table Calc", vec!["measureValues"]),
            (
                "Measure Values Beside An Axis",
                vec!["measureNames", "measureValues"]
            ),
            ("Names Without Values", vec!["measureNames", "measureNames"]),
        ]
    );
    // The hour's range is fixed, so it is planned with a guard rather than blocked.
    let hour = &query(shape(), "Every Hour").full_ranges[0];
    assert_eq!((hour.first, hour.last), (0, 23));
    assert_eq!(shape().worksheets.len(), 16);
}

#[test]
fn a_window_frame_is_relative_to_the_current_mark_along_the_addressing() {
    let moving = calc(calcs(), "Moving Sum Down", "Moving Sum");
    assert_eq!(moving.function, TableCalcFunction::WindowSum);
    assert_eq!(columns(&moving.order_by), [YEAR]);
    assert!(moving.partition_by.is_empty());
    assert_eq!(
        moving.frame,
        Some(WindowFrame {
            start: current(-2),
            end: current(0)
        })
    );
    assert!(dax(calcs(), "Moving Sum Down").contains(
        "SUMX(WINDOW(-2, REL, 0, REL, __result, ORDERBY('Shop'[Sold On (Year)], ASC)), [@m1])"
    ));

    let running = calc(calcs(), "Running Average Down", "Running Average");
    assert_eq!(running.function, TableCalcFunction::WindowAvg);
    assert_eq!(
        running.frame,
        Some(WindowFrame {
            start: FrameBound::First,
            end: current(0)
        })
    );

    // Without a frame, a window is the whole partition.
    let whole = calc(calcs(), "Hostile Name", "Max \"Window\" ]] 'q'");
    assert_eq!(whole.function, TableCalcFunction::WindowMax);
    assert_eq!(whole.frame, None);
    assert!(dax(calcs(), "Hostile Name").contains("WINDOW(1, ABS, -1, ABS, __result"));
}

#[test]
fn a_difference_is_a_lookup_of_the_previous_mark_then_an_expression_of_the_row() {
    let plan = query(calcs(), "Change Down");
    let functions: Vec<_> = plan.table_calcs.iter().map(|c| &c.function).collect();
    assert_eq!(
        functions,
        [&TableCalcFunction::Lookup, &TableCalcFunction::Expression]
    );
    let lookup = &plan.table_calcs[0];
    assert_eq!(lookup.offset, Some(-1));
    assert_eq!(columns(&lookup.order_by), [YEAR]);
    let expression = &plan.table_calcs[1];
    assert!(expression.order_by.is_empty() && expression.expr.is_some());
    assert!(dax(calcs(), "Change Down").contains("OFFSET(-1, __result"));
}

const PREVIOUS_VALUE_RUNNING_FORM: &str =
    "PREVIOUS_VALUE(SUM([Amount])) + ZN(LOOKUP(SUM([Amount]), -1))";

fn previous_value_plan(formula: &str, deviation: Option<Deviation>) -> DataPlan {
    let fixture = TABLE_CALCS
        .replace("\r\n", "\n")
        .replace("SUM([Amount]) - LOOKUP(SUM([Amount]), -1)", formula);
    plan_fixture(&fixture, "Calcs.twb", deviation).plan
}

#[test]
fn previous_value_adds_a_running_sum_to_the_first_rows_seed() {
    use TableCalcFunction as F;
    let plan = previous_value_plan(PREVIOUS_VALUE_RUNNING_FORM, None);
    let q = query(&plan, "Change Down");
    let steps: Vec<_> = q
        .table_calcs
        .iter()
        .filter(|c| c.function != F::Expression)
        .collect();
    let [lookup, first, running] = steps.as_slice() else {
        panic!("expected a lookup, first-row window and running sum: {steps:?}");
    };
    assert_eq!(lookup.function, F::Lookup);
    assert_eq!(lookup.offset, Some(-1));
    assert_eq!(first.function, F::WindowMax);
    assert_eq!(
        first.frame,
        Some(WindowFrame {
            start: FrameBound::First,
            end: FrameBound::First,
        })
    );
    assert_eq!(running.function, F::RunningSum);
    assert!(running.frame.is_none());
    for step in [first, running] {
        assert_eq!(step.order_by, lookup.order_by);
        assert_eq!(step.partition_by, lookup.partition_by);
    }

    let text = dax(&plan, "Change Down");
    assert!(text.contains("WINDOW(1, ABS, 1, ABS"), "{text}");
    assert!(
        text.contains("WINDOW(-MOD(") && text.contains(", REL, 0, REL"),
        "{text}"
    );
    assert!(text.contains("ISBLANK("), "{text}");
}

#[test]
fn previous_value_recognizes_the_commuted_and_parenthesized_running_form() {
    let canonical = previous_value_plan(PREVIOUS_VALUE_RUNNING_FORM, None);
    let steps = &query(&canonical, "Change Down").table_calcs;
    for formula in [
        "ZN(LOOKUP(SUM([Amount]), -1)) + PREVIOUS_VALUE(SUM([Amount]))",
        &format!("({PREVIOUS_VALUE_RUNNING_FORM})"),
    ] {
        let variant = previous_value_plan(formula, None);
        assert_eq!(
            &query(&variant, "Change Down").table_calcs,
            steps,
            "{formula}"
        );
    }
}

#[test]
fn previous_value_can_accumulate_an_aggregate_without_a_lookup() {
    use TableCalcFunction as F;
    let plan = previous_value_plan("PREVIOUS_VALUE(0) + ZN(SUM([Amount]))", None);
    let functions: Vec<_> = query(&plan, "Change Down")
        .table_calcs
        .iter()
        .filter(|c| c.function != F::Expression)
        .map(|c| &c.function)
        .collect();
    assert_eq!(functions, [&F::WindowMax, &F::RunningSum]);
}

#[test]
fn previous_value_outside_the_numeric_non_null_running_form_blocks() {
    use rfm_plan::codes::{TABLE_CALC_FIELD, TYPE_MISMATCH};
    for (formula, code, reason) in [
        (
            "PREVIOUS_VALUE(SUM([Amount])) + LOOKUP(SUM([Amount]), -1)",
            TABLE_CALC_FIELD,
            "can be null",
        ),
        (
            "PREVIOUS_VALUE(SUM([Amount]))",
            TABLE_CALC_FIELD,
            "only as a whole calculation",
        ),
        (
            "IIF(ISNULL(SUM([Amount])), PREVIOUS_VALUE(0), SUM([Amount]))",
            TABLE_CALC_FIELD,
            "only as a whole calculation",
        ),
        (
            "PREVIOUS_VALUE(SUM([Amount])) - ZN(LOOKUP(SUM([Amount]), -1))",
            TABLE_CALC_FIELD,
            "only as a whole calculation",
        ),
        (
            "(PREVIOUS_VALUE(SUM([Amount])) + ZN(LOOKUP(SUM([Amount]), -1))) * 2",
            TABLE_CALC_FIELD,
            "only as a whole calculation",
        ),
        (
            "PREVIOUS_VALUE(&quot;&quot;) + &quot;x&quot;",
            TYPE_MISMATCH,
            "of a String value",
        ),
        (
            "PREVIOUS_VALUE(SUM([Amount])) + PREVIOUS_VALUE(SUM([Amount]))",
            TABLE_CALC_FIELD,
            "only as a whole calculation",
        ),
    ] {
        let plan = previous_value_plan(formula, None);
        let ws = sheet(&plan, "Change Down");
        assert!(ws.query.is_none(), "{formula}");
        let [blocker] = ws.blockers.as_slice() else {
            panic!("expected one blocker for {formula}: {:?}", ws.blockers);
        };
        assert_eq!(blocker.construct, "function:PREVIOUS_VALUE", "{formula}");
        assert_eq!(blocker.code, code, "{formula}");
        assert!(blocker.message.contains(reason), "{formula}: {blocker:?}");
    }
}

#[test]
fn previous_value_reversed_uses_the_last_seed_and_sums_to_the_last_row() {
    let plan = previous_value_plan(
        PREVIOUS_VALUE_RUNNING_FORM,
        Some(Deviation::TableCalcReversed),
    );
    let steps = &query(&plan, "Change Down").table_calcs;
    let seed = steps
        .iter()
        .find(|c| c.function == TableCalcFunction::WindowMax)
        .unwrap();
    let running = steps
        .iter()
        .find(|c| c.function == TableCalcFunction::WindowSum)
        .unwrap();
    assert_eq!(
        seed.frame,
        Some(WindowFrame {
            start: FrameBound::Last,
            end: FrameBound::Last,
        })
    );
    assert_eq!(
        running.frame,
        Some(WindowFrame {
            start: current(0),
            end: FrameBound::Last,
        })
    );
}

#[test]
fn a_rank_orders_values_not_marks_and_leaves_null_values_unranked() {
    let rank = calc(calcs(), "Rank By Area", "Rank");
    assert_eq!(rank.function, TableCalcFunction::Rank);
    assert!(rank.descending);
    assert!(
        dax(calcs(), "Rank By Area").contains(
            "IF(ISBLANK([@m1]), BLANK(), RANK(SKIP, __result, ORDERBY([@m1], DESC), LAST))"
        )
    );
}

#[test]
fn a_partition_is_every_view_dimension_the_calculation_does_not_address() {
    let window = calc(calcs(), "Window Average Within Area", "Window Average");
    assert_eq!(columns(&window.partition_by), ["Area"]);
    assert_eq!(columns(&window.order_by), [YEAR]);
    assert!(
        dax(calcs(), "Window Average Within Area")
            .contains("ORDERBY('Shop'[Sold On (Year)], ASC), PARTITIONBY('Shop'[Area])")
    );

    // A row-level calculated dimension is a column like any other.
    let index = calc(calcs(), "Index Within Band", "Index");
    assert_eq!(index.function, TableCalcFunction::Index);
    assert_eq!(columns(&index.partition_by), ["Band"]);
    assert_eq!(columns(&index.order_by), [YEAR]);
}

#[test]
fn a_table_calculation_shown_as_a_header_does_not_partition_the_others() {
    let plan = query(calcs(), "Table Calc Header");
    assert_eq!(columns(&plan.group_by), [YEAR]);
    for c in &plan.table_calcs {
        assert!(c.partition_by.is_empty(), "{} is partitioned", c.name);
    }
    let bucket = plan.result.iter().find(|r| r.name == "Bucket").unwrap();
    assert!(matches!(&bucket.source, ResultSource::TableCalc { name } if name == "Bucket"));
}

/// `fixtures/view_table_calcs.twb` with `Index Down` given a discrete `SUM(Amount)` on its rows,
/// outside its year (`rows`) or inside it.
fn calcs_with_discrete_aggregate(rows: &str, deviation: Option<Deviation>) -> DataPlan {
    let fixture = TABLE_CALCS.replace("\r\n", "\n");
    let start = fixture.find("<worksheet name='Index Down'>").unwrap();
    let end = start + fixture[start..].find("</worksheet>").unwrap();
    let sheet = fixture[start..end]
        .replacen(
            "<column datatype='date' name='[Sold On]'",
            "<column aggregation='Sum' datatype='real' name='[Amount]' role='measure' \
             type='quantitative' />\n            <column datatype='date' name='[Sold On]'",
            1,
        )
        .replacen(
            "<column-instance column='[Sold On]'",
            "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:ok]' \
             pivot='key' type='ordinal' />\n            <column-instance column='[Amount]' \
             derivation='Avg' name='[avg:Amount:ok]' pivot='key' type='ordinal' />\n            \
             <column-instance column='[Sold On]'",
            1,
        )
        .replacen("<rows>[federated.shop].[yr:Sold On:ok]</rows>", rows, 1);
    let fixture = format!("{}{sheet}{}", &fixture[..start], &fixture[end..]);
    plan_fixture(&fixture, "Calcs.twb", deviation).plan
}

#[test]
fn a_table_calculation_inside_a_discrete_aggregates_headers_runs_in_the_order_of_its_values() {
    // Tableau orders the marks by a discrete aggregate's headers, ascending, before the
    // dimension inside them (an index filter under one on columns, G1 against Tableau: the
    // order by the dimension alone was wrong on 7 of 8 states, the order by the aggregate gave
    // Tableau's mark on all 8), so the calculation sorts by it, ties broken by the addressing.
    let outside =
        "<rows>([federated.shop].[sum:Amount:ok] / [federated.shop].[yr:Sold On:ok])</rows>";
    let plan = calcs_with_discrete_aggregate(outside, None);
    assert!(sheet(&plan, "Index Down").blockers.is_empty());
    let index = &query(&plan, "Index Down").table_calcs[0];
    let sort = index.sort.as_ref().unwrap();
    assert!(!sort.descending);
    assert_eq!(sort.ties, Some(TieOrder::Ascending));
    assert_eq!(columns(&index.order_by), [YEAR]);
    let text = dax(&plan, "Index Down");
    assert!(text.contains("MEASURE 'Shop'[Index (part 1)] =\n        SUM('Shop'[Amount])"));
    assert!(text.contains("\"@m2\", [Index (part 1)]"), "{text}");
    assert!(
        text.contains("ORDERBY([@m2], ASC, 'Shop'[Sold On (Year)], ASC)"),
        "{text}"
    );
    assert!(
        text.contains("sorted by a measure with a null value"),
        "{text}"
    );
    // The deliberate violation plans it along the year alone, which the gate refutes.
    let deviated =
        calcs_with_discrete_aggregate(outside, Some(Deviation::DiscreteAggregateIgnored));
    let index = &query(&deviated, "Index Down").table_calcs[0];
    assert!(index.sort.is_none());
    assert_eq!(columns(&index.order_by), [YEAR]);
    // Inside the year it orders nothing the index runs along (rows of dimensions that end in
    // discrete aggregates, G1 against Tableau on a public workbook).
    let inside = calcs_with_discrete_aggregate(
        "<rows>([federated.shop].[yr:Sold On:ok] / [federated.shop].[sum:Amount:ok])</rows>",
        None,
    );
    assert!(sheet(&inside, "Index Down").blockers.is_empty());
    let index = &query(&inside, "Index Down").table_calcs[0];
    assert!(index.sort.is_none());
    assert_eq!(columns(&index.order_by), [YEAR]);
    // Two headers of aggregates around each other: how they combine is not established.
    let nested = calcs_with_discrete_aggregate(
        "<rows>(([federated.shop].[sum:Amount:ok] / [federated.shop].[avg:Amount:ok]) / \
         [federated.shop].[yr:Sold On:ok])</rows>",
        None,
    );
    let got: Vec<&str> = sheet(&nested, "Index Down")
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(got, vec!["tableCalcOrdering:discreteAggregate"]);
}

#[test]
fn a_mark_whose_measure_is_null_still_occupies_its_position() {
    // Every group with a row is a mark (the Rows existence rule), so a window, an index or an
    // offset reads every mark of the grouped result, null or not; aggregates skip the nulls.
    let plan = query(calcs(), "Rare Window");
    assert_eq!(plan.row_existence.rule, ExistenceRule::Rows);
    let text = dax(calcs(), "Rare Window");
    assert!(text.contains("\"@rows\", COUNTROWS('Shop')"));
    assert!(
        text.contains("SUMX(WINDOW(1, ABS, -1, ABS, __result, ORDERBY('Shop'[Area], ASC)), [@m1])")
    );
    assert!(!text.contains("NOT ISBLANK"));

    // MEDIANX alone counts a blank as zero, so the median skips the null marks explicitly.
    let median = calc(calcs(), "Rare Median", "Rare Median");
    assert_eq!(median.function, TableCalcFunction::WindowMedian);
    assert!(dax(calcs(), "Rare Median").contains(
        "MEDIANX(FILTER(WINDOW(1, ABS, -1, ABS, __result, ORDERBY('Shop'[Area], ASC)), NOT ISBLANK([@m1])), [@m1])"
    ));
}

#[test]
fn percent_of_total_divides_by_the_total_over_the_addressing() {
    let within = dax(calcs(), "Share Within Area");
    assert!(within.contains("REMOVEFILTERS('Shop'[Channel])"));
    assert!(!within.contains("REMOVEFILTERS('Shop'[Area])"));
    assert!(within.contains("DIVIDE(SUM('Shop'[Amount]), [% of Total SUM(Amount) (total)])"));
    let whole = dax(calcs(), "Share Down");
    assert!(whole.contains("REMOVEFILTERS('Shop'[Area])"));
}

#[test]
fn a_cell_partitions_by_the_shelves_and_runs_across_the_marks_card_dimensions() {
    // A public line chart (G1 against Tableau): a percent of total computed by cell, over a
    // continuous year, coloured by a dimension, is each mark's share of its year.
    let share = query(calcs(), "Share Of Cell By Area");
    let pct = share
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert_eq!(columns(&pct.dimensions), ["Area"]);
}

#[test]
fn marks_card_dimensions_are_the_addressing_of_a_view_with_no_dimension_on_a_shelf() {
    // Area is on color only: the view is one cell, and the share is across its marks.
    let share = query(calcs(), "Share By Color");
    let pct = share
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert_eq!(columns(&pct.dimensions), ["Area"]);
    assert!(dax(calcs(), "Share By Color").contains("REMOVEFILTERS('Shop'[Area])"));

    let plan = deviated(Deviation::MarksCardPartitions);
    let share = query(&plan, "Share By Color");
    let pct = share
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert!(pct.dimensions.is_empty());
}

#[test]
fn marks_card_dimensions_are_the_addressing_along_a_shelf_with_no_dimension() {
    // Table (across) with Channel on rows and nothing on columns: the share is across the
    // colors of each channel (a 100% stacked bar), Channel partitions.
    let share = query(calcs(), "Share Color Beside Rows");
    let pct = share
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert_eq!(columns(&pct.dimensions), ["Area"]);
    let text = dax(calcs(), "Share Color Beside Rows");
    assert!(text.contains("REMOVEFILTERS('Shop'[Area])"), "{text}");
    assert!(!text.contains("REMOVEFILTERS('Shop'[Channel])"), "{text}");

    // Deviation: the colors partition, and every bar is 100%.
    let plan = deviated(Deviation::MarksCardPartitions);
    let text = dax(&plan, "Share Color Beside Rows");
    assert!(!text.contains("REMOVEFILTERS('Shop'[Area])"), "{text}");
}

#[test]
fn a_marks_card_dimension_is_addressed_with_its_group_on_the_addressed_shelf() {
    // The group of Area on columns, Area on color, Table (across): the share is across every
    // area of each channel, not within each area (which would be 100% everywhere).
    let text = dax(calcs(), "Share Within Group Colored By Member");
    assert!(
        text.contains("REMOVEFILTERS('Shop'[Area Group], 'Shop'[Area])"),
        "{text}"
    );
    assert!(!text.contains("REMOVEFILTERS('Shop'[Channel]"), "{text}");

    let plan = deviated(Deviation::GroupBasePartitions);
    let text = dax(&plan, "Share Within Group Colored By Member");
    assert!(!text.contains("'Shop'[Area])"), "{text}");
}

#[test]
fn a_percent_of_total_on_stacked_marks_addresses_the_marks_card_dimension() {
    // Table (down) along Channel, Area on color, an automatic mark Tableau draws as a bar:
    // each segment is its share of the whole table, not of its own area (100% everywhere).
    let share = query(calcs(), "Share Of Table Stacked");
    let pct = share
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert_eq!(columns(&pct.dimensions), ["Channel", "Area"]);
    let text = dax(calcs(), "Share Of Table Stacked");
    assert!(text.contains("'Shop'[Area]"), "{text}");

    let plan = deviated(Deviation::MarksCardPartitions);
    let share = query(&plan, "Share Of Table Stacked");
    let pct = share
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert_eq!(columns(&pct.dimensions), ["Channel"]);
}

#[test]
fn a_running_calculation_on_lines_is_partitioned_by_the_marks_card_dimension() {
    // An automatic mark under a date header is a line: one running sum per area.
    let q = query(calcs(), "Running Sum Lines By Color");
    let [calc] = q.table_calcs.as_slice() else {
        panic!("one table calculation: {:?}", q.table_calcs);
    };
    assert_eq!(columns(&calc.order_by), [YEAR]);
    assert_eq!(columns(&calc.partition_by), ["Area"]);

    // Measure Values is continuous: across a continuous date it is a line, not a bar.
    let q = query(calcs(), "Running Sum Of Values By Color");
    let [calc] = q.table_calcs.as_slice() else {
        panic!("one table calculation: {:?}", q.table_calcs);
    };
    assert_eq!(columns(&calc.partition_by), ["Area"]);
}

#[test]
fn a_marks_card_dimension_that_cannot_split_a_mark_asks_nothing() {
    // A constant on color has one member under the state: an index on stacked bars gives the
    // same values whether it partitions or is addressed, so the question does not block.
    let q = query(calcs(), "Index Stacked By Constant");
    let [calc] = q.table_calcs.as_slice() else {
        panic!("one table calculation: {:?}", q.table_calcs);
    };
    assert_eq!(columns(&calc.order_by), [YEAR]);

    // A percent of total on a line colored by the year of its own axis: the color has the
    // axis's members and is addressed with it, so the share is of the whole line.
    let share = query(calcs(), "Share Of Line By Its Year");
    let pct = share
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert_eq!(columns(&pct.dimensions), [YEAR]);

    // Circles split by a calculation that only copies the row's dimension (a public hospital
    // dashboard, G1 on main): the copy has the row's members and is addressed with it (the copy
    // reads the row's column, so the grain is the row alone).
    let copy = query(calcs(), "Share Of Circles By A Copy Of Their Row");
    assert_eq!(columns(&copy.group_by), ["Channel"]);
    let pct = copy
        .lods
        .iter()
        .find(|l| l.name.ends_with("(total)"))
        .unwrap();
    assert_eq!(columns(&pct.dimensions), ["Channel"]);
}

#[test]
fn hostile_names_are_escaped() {
    let text = dax(calcs(), "Hostile Name");
    assert!(text.contains("MEASURE 'Shop'[Max \"Window\" ]]]] 'q' (part 1)]"));
    assert!(text.contains("\"Max \"\"Window\"\" ]] 'q'\", [@t1]"));
    let text = dax(shape(), "Measure Values Hostile");
    assert!(text.contains("SUM('Shop'[Odd \"Value\" ]]]] 'q'])"));
}

#[test]
fn measure_values_of_one_member_is_not_a_union() {
    // Fabric refuses `UNION` with a single table: a union of one is its argument.
    let text = dax(shape(), "Measure Values One Member");
    assert!(!text.contains("UNION("), "{text}");
    assert!(text.contains("\"Measure Names\", \"[federated.shop].[sum:Amount:qk]\""));
}

#[test]
fn a_measure_on_the_cards_beside_measure_values_is_carried_on_every_member_row() {
    let plan = query(shape(), "Measure Values Beside A Tooltip");
    assert!(plan.grains.is_empty());
    assert_eq!(
        result_names(plan),
        [
            "Area",
            "SUM(Odd \"Value\" ]] 'q')",
            "Measure Names",
            "Measure Values"
        ]
    );
    let text = dax(shape(), "Measure Values Beside A Tooltip");
    // One selection per member, each reading the carried measure from the same row.
    assert_eq!(text.matches("SELECTCOLUMNS(").count(), 2, "{text}");
    assert_eq!(
        text.matches("\"SUM(Odd \"\"Value\"\" ]] 'q')\", [@m")
            .count(),
        2,
        "{text}"
    );
    assert!(!text.contains("[@grain]"), "{text}");
}

#[test]
fn a_member_also_on_the_cards_keeps_its_own_column_on_every_member_row() {
    let plan = query(shape(), "Measure Values Member On A Card");
    assert!(plan.grains.is_empty());
    assert_eq!(
        result_names(plan),
        ["Area", "AVG(Amount)", "Measure Names", "Measure Values"]
    );
    let text = dax(shape(), "Measure Values Member On A Card");
    assert_eq!(text.matches("SELECTCOLUMNS(").count(), 2, "{text}");
    assert_eq!(text.matches("\"AVG(Amount)\", [@m").count(), 2, "{text}");
}

#[test]
fn a_measure_beside_measure_values_that_is_not_carried_blocks() {
    let reasons = |name: &str| -> Vec<String> {
        sheet(shape(), name)
            .blockers
            .iter()
            .filter(|b| b.construct == "measureValues")
            .map(|b| b.message.clone())
            .collect()
    };
    let calc = reasons("Measure Values Beside A Table Calc");
    assert!(
        calc.iter()
            .any(|m| m.contains("a table calculation beside Measure Values")),
        "{calc:?}"
    );
    let axis = reasons("Measure Values Beside An Axis");
    assert!(
        axis.iter()
            .any(|m| m.contains("not a member of Measure Values")),
        "{axis:?}"
    );
}

#[test]
fn carried_measure_own_rows_gives_the_carried_measure_rows_of_its_own() {
    let plan = plan_fixture(SHAPE, "Shape.twb", Some(Deviation::CarriedMeasureOwnRows)).plan;
    let q = query(&plan, "Measure Values Beside A Tooltip");
    assert_eq!(q.grains.len(), 2);
    assert!(q.grains[0].measure_values && !q.grains[1].measure_values);
    let text = rfm_plan::dax::query(q).unwrap();
    assert!(text.contains("[@grain] IN {2}"), "{text}");
}

#[test]
fn a_measure_names_filter_on_a_view_without_measure_names_filters_nothing() {
    // Left on the shelf from an earlier arrangement: it lists the average, the view draws the
    // sum, and Tableau lists the sum.
    let plan = query(shape(), "Measure Names Filter Left Behind");
    assert!(plan.filters.is_empty());
    let names: Vec<&str> = plan.measures.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["SUM(Amount)"]);
    let applied = plan_fixture(
        SHAPE,
        "Shape.twb",
        Some(Deviation::MeasureNamesFilterApplied),
    )
    .plan;
    assert!(
        query(&applied, "Measure Names Filter Left Behind")
            .measures
            .is_empty()
    );
}

#[test]
fn table_calc_unpartitioned_clears_the_partition() {
    let plan = deviated(Deviation::TableCalcUnpartitioned);
    let window = calc(&plan, "Window Average Within Area", "Window Average");
    assert!(window.partition_by.is_empty());
    assert_eq!(columns(&window.order_by), [YEAR]);
    assert!(
        calc(&plan, "Index Within Band", "Index")
            .partition_by
            .is_empty()
    );
}

#[test]
fn table_calc_reversed_reverses_each_order() {
    let plan = deviated(Deviation::TableCalcReversed);
    assert!(!calc(&plan, "Rank By Area", "Rank").descending);
    assert_eq!(
        calc(&plan, "Change Down", "Change (step 1)").offset,
        Some(1)
    );
    assert_eq!(
        calc(&plan, "Running Average Down", "Running Average").frame,
        Some(WindowFrame {
            start: current(0),
            end: FrameBound::Last
        })
    );
    assert_eq!(
        calc(&plan, "Moving Sum Down", "Moving Sum").frame,
        Some(WindowFrame {
            start: current(0),
            end: current(2)
        })
    );
    let running = calc(&plan, "Running Sum Quick", "Running Sum of SUM(Amount)");
    assert_eq!(running.function, TableCalcFunction::WindowSum);
    assert_eq!(
        running.frame,
        Some(WindowFrame {
            start: current(0),
            end: FrameBound::Last
        })
    );
}

#[test]
fn table_calc_frame_off_by_one_ends_one_mark_later() {
    let plan = deviated(Deviation::TableCalcFrameOffByOne);
    assert_eq!(
        calc(&plan, "Moving Sum Down", "Moving Sum").frame,
        Some(WindowFrame {
            start: current(-2),
            end: current(1)
        })
    );
    assert_eq!(
        calc(&plan, "Running Average Down", "Running Average").frame,
        Some(WindowFrame {
            start: FrameBound::First,
            end: current(1)
        })
    );
    assert_eq!(
        calc(&plan, "Change Down", "Change (step 1)").offset,
        Some(0)
    );
    // A window over the whole partition has no end to move.
    assert_eq!(
        calc(&plan, "Hostile Name", "Max \"Window\" ]] 'q'").frame,
        None
    );
}

#[test]
fn table_calc_whole_window_running_stops_at_the_current_mark() {
    let plan = deviated(Deviation::TableCalcWholeWindowRunning);
    assert_eq!(
        calc(&plan, "Hostile Name", "Max \"Window\" ]] 'q'").frame,
        Some(WindowFrame {
            start: FrameBound::First,
            end: current(0)
        })
    );
    assert_eq!(
        calc(&plan, "Moving Sum Down", "Moving Sum").frame,
        Some(WindowFrame {
            start: current(-2),
            end: current(0)
        })
    );
}

#[test]
fn pct_total_wrong_scope_divides_by_the_partition_instead() {
    let plan = deviated(Deviation::PctTotalWrongScope);
    let text = rfm_plan::dax::query(query(&plan, "Share Within Area")).unwrap();
    assert!(text.contains("REMOVEFILTERS('Shop'[Area])"));
    assert!(!text.contains("REMOVEFILTERS('Shop'[Channel])"));
}

#[test]
fn panes_at_different_grains_are_a_union_of_one_grouped_result_per_grain() {
    let plan = query(shape(), "Two Grains");
    assert_eq!(columns(&plan.group_by), ["Area", "Channel"]);
    let grains: Vec<(Vec<&str>, Vec<&str>)> = plan
        .grains
        .iter()
        .map(|g| {
            (
                columns(&g.group_by),
                g.measures.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        grains,
        vec![
            (vec!["Area"], vec!["SUM(Amount)"]),
            (vec!["Area", "Channel"], vec!["AVG(Amount)"]),
        ]
    );
    let text = dax(shape(), "Two Grains");
    assert!(text.contains("VAR __grain1"));
    assert!(text.contains("VAR __grain2"));
    assert!(text.contains("UNION("));
    assert!(text.contains("\"@g2\", CONVERT(BLANK(), STRING)"));
    assert!(text.contains("\"@m2\", CONVERT(BLANK(), DOUBLE)"));
    assert!(!text.contains(", BLANK()"));
    assert!(text.contains("\"Channel\", [@g2]"));

    // A pane may have no dimension at all: its grain is the whole view.
    let coarse = query(shape(), "Coarse Pane");
    assert!(coarse.grains[0].group_by.is_empty());
    assert_eq!(coarse.grains[0].measures, ["SUM(Amount)"]);

    // Panes at one grain are one grouped result.
    assert!(query(shape(), "Same Grain Panes").grains.is_empty());
}

/// "Two Grains" with a computed dimension (rule P7) on the detail of every pane, planned at a
/// fixed clock: a calculation of `datatype` and the formula `formula` (escaped for XML).
fn two_grains_with_computed(datatype: &str, formula: &str) -> DataPlan {
    let xml = SHAPE.replace("\r\n", "\n");
    let start = xml.find("<worksheet name='Two Grains'>").unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let kind = if datatype == "string" { "nk" } else { "ok" };
    let calc = format!(
        "<column caption='Day' datatype='{datatype}' name='[Calc_Day]' role='dimension' \
         type='ordinal'>\n<calculation class='tableau' formula='{formula}' />\n</column>"
    );
    let detail = format!("<lod column='[federated.shop].[none:Calc_Day:{kind}]' />");
    let sheet = xml[start..end]
        .replacen(
            "<column-instance ",
            &format!(
                "{calc}\n<column-instance column='[Calc_Day]' derivation='None' \
                 name='[none:Calc_Day:{kind}]' pivot='key' type='ordinal' />\n<column-instance "
            ),
            1,
        )
        .replace(
            "<mark class='Bar' />\n            <encodings>",
            "<mark class='Bar' />\n            <encodings>\n{detail}",
        )
        .replace(
            "<mark class='Bar' />\n          </pane>",
            "<mark class='Bar' />\n<encodings>\n{detail}\n</encodings>\n          </pane>",
        )
        .replace("{detail}", &detail);
    let source = xml.find("<column caption='Orders'").unwrap();
    let xml = format!(
        "{}{calc}\n{}{sheet}{}",
        &xml[..source],
        &xml[source..start],
        &xml[end..]
    );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Grains.twb",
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
            clock: Some(rfm_plan::Clock::parse_rfc3339("2025-01-01T00:00:00Z").unwrap()),
            ..PlanOptions::default()
        },
    )
    .plan
}

#[test]
fn p7_a_computed_dimension_that_reads_no_column_is_one_value_in_every_grain() {
    let plan = two_grains_with_computed("date", "TODAY()");
    let q = query(&plan, "Two Grains");
    let [computed] = &q.computed_dimensions[..] else {
        panic!("one computed dimension: {:?}", q.computed_dimensions);
    };
    assert!(computed.reads.is_empty(), "{:?}", computed.reads);
    for g in &q.grains {
        assert!(g.group_by.contains(&computed.column), "{:?}", g.group_by);
    }
    let text = dax(&plan, "Two Grains");
    // The clock is read once, in one row every grain is grouped through.
    assert_eq!(
        text.matches("VAR __combos =\n        ROW(").count(),
        1,
        "{text}"
    );
    assert_eq!(
        text.matches("GENERATE(\n            DISTINCT(SELECTCOLUMNS(__combos, \"@d1\", [@d1])),")
            .count(),
        2,
        "{text}"
    );
    // Never a model column: the value is the computed one in each grain.
    assert!(!text.contains("'Shop'[Day"), "{text}");
    let at = q
        .group_by
        .iter()
        .position(|c| c == &computed.column)
        .unwrap()
        + 1;
    assert_eq!(
        text.matches(&format!("\"@g{at}\", [@d1]")).count(),
        2,
        "{text}"
    );
}

#[test]
fn p7_a_computed_dimension_that_reads_a_column_blocks_over_panes_at_different_grains() {
    let plan = two_grains_with_computed(
        "string",
        "IF [Sold On] &gt; TODAY() THEN &apos;later&apos; ELSE &apos;earlier&apos; END",
    );
    let w = sheet(&plan, "Two Grains");
    assert!(w.query.is_none());
    let found: Vec<(&str, &str)> = w
        .blockers
        .iter()
        .map(|b| (b.construct.as_str(), b.message.as_str()))
        .collect();
    assert!(
        found.iter().any(|(c, m)| *c == "clock:computedDimension"
            && m.starts_with("a computed dimension on a worksheet with panes at different grains")),
        "{found:?}"
    );

    // The emitter refuses the same form on its own.
    let admitted = two_grains_with_computed("date", "TODAY()");
    let mut q = query(&admitted, "Two Grains").clone();
    q.computed_dimensions[0]
        .reads
        .push(q.grains[0].group_by[0].clone());
    let refused = rfm_plan::dax::query(&q).unwrap_err().to_string();
    assert!(
        refused.contains("a computed dimension over panes at different grains"),
        "{refused}"
    );
}

#[test]
fn a_computed_sort_written_in_the_older_form_is_read_as_one() {
    // Workbooks of version 10.5 and earlier write a computed sort as `<sort class='computed'>`;
    // read as no sort, the measure it is by was dropped and the worksheet planned without it.
    let older = CALC_PARAMS.replace("\r\n", "\n").replacen(
        "<shelf-sorts>\n            <shelf-sort-v2 dimension-to-sort='[federated.shop].[none:Area:nk]' direction='DESC' is-on-innermost-dimension='true' measure-to-sort-by='[federated.shop].[avg:Amount:qk]' shelf='rows' />\n          </shelf-sorts>",
        "<sort class='computed' column='[federated.shop].[none:Area:nk]' direction='DESC' using='[federated.shop].[avg:Amount:qk]' />",
        1,
    );
    assert_ne!(older, CALC_PARAMS.replace("\r\n", "\n"));
    let plan = plan_without_s1(&older, "CalcParams.twb", None);
    assert_eq!(
        sheet(&plan, "Sorted By Hidden")
            .blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect::<Vec<_>>(),
        ["lostField:sortMeasure"]
    );
    let sorted_plan = plan_fixture(&older, "CalcParams.twb", None).plan;
    let names: Vec<&str> = sheet(&sorted_plan, "Sorted By Hidden")
        .query
        .as_ref()
        .unwrap()
        .result
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Area", "SUM(Amount)", "AVG(Amount)"]);
}

#[test]
fn a_sort_measure_beside_measure_names_is_not_asked_for() {
    // Rule S1: with Measure Names or Measure Values on the view, Tableau's summary data lists only
    // the measures shown, not the one the view is sorted by. The plan leaves it out and does not
    // block; with the rule off, the guard still blocks it.
    let fixture = SHAPE.replace("\r\n", "\n");
    let (head, tail) = fixture
        .split_once("<worksheet name='Measure Values One Member'>")
        .unwrap();
    let tail = tail
        .replacen(
            "</datasource-dependencies>",
            "  <column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:qk]' pivot='key' type='quantitative' />\n          </datasource-dependencies>",
            1,
        )
        .replacen(
            "<aggregation value='true' />",
            "<shelf-sorts>\n            <shelf-sort-v2 dimension-to-sort='[federated.shop].[none:Area:nk]' direction='DESC' is-on-innermost-dimension='true' measure-to-sort-by='[federated.shop].[avg:Amount:qk]' shelf='rows' />\n          </shelf-sorts>\n          <aggregation value='true' />",
            1,
        );
    let sorted = format!("{head}<worksheet name='Measure Values One Member'>{tail}");

    let plan = plan_fixture(&sorted, "Shape.twb", None).plan;
    let names = sheet(&plan, "Measure Values One Member");
    assert!(names.blockers.is_empty(), "{:?}", names.blockers);
    // The header still needs the average per member to be ordered: it is the order value, a
    // column G1 does not compare, and the columns compared are those of the view unsorted.
    let result = result_names(names.query.as_ref().unwrap());
    let compared: Vec<_> = result
        .iter()
        .filter(|n| !n.ends_with(" (order)"))
        .cloned()
        .collect();
    assert!(!compared.iter().any(|n| n.contains("AVG")), "{result:?}");
    assert_eq!(
        compared,
        result_names(query(shape(), "Measure Values One Member"))
    );
    let [order] = names.query.as_ref().unwrap().order_values.as_slice() else {
        panic!("{result:?}");
    };
    assert!(order.using.as_str().ends_with("/avg:Amount:qk"));

    let off = plan_without_s1(&sorted, "Shape.twb", None);
    assert_eq!(
        sheet(&off, "Measure Values One Member")
            .blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect::<Vec<_>>(),
        ["lostField:sortMeasure"]
    );
}

#[test]
fn a_measure_written_once_beside_a_running_window_combines_into_its_request() {
    // The running window's statement variables (`__w1` and the like) and a measure's own
    // variables for what it reads twice must not share a name: combining moves the statement's
    // variables beside the measures, and refuses a measure that names one.
    let twice = TABLE_CALCS.replace(
        "formula='RUNNING_AVG(SUM([Amount]))'",
        "formula='RUNNING_AVG(IF SUM([Amount]) &gt; 0 THEN SUM([Amount]) END)'",
    );
    assert_ne!(twice, TABLE_CALCS);
    let xml = twice.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "TableCalcs.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let plan = plan(
        &model,
        &NameMap::synthetic(&workbook),
        &PlanOptions::default(),
    )
    .plan;
    let both = plan
        .worksheets
        .iter()
        .filter_map(|w| w.query.as_ref())
        .filter_map(|q| rfm_plan::dax::query(q).ok())
        .filter(|t| t.contains("VAR __sv1 = ") && t.contains("VAR __w1"))
        .count();
    assert!(both > 0);
    let mut rendered = 0;
    for request in plan.requests.iter().flat_map(|d| &d.requests) {
        let text = rfm_plan::requests::saved_request(&model, &plan, request)
            .unwrap_or_else(|e| panic!("{}: {e}", request.name));
        rendered += usize::from(text.is_some());
    }
    assert!(rendered > 0);
}

#[test]
fn a_parameter_inside_an_aggregate_of_a_table_calculation_is_planned_as_outside_one() {
    let plan = plan_fixture(CALC_PARAMS, "CalcParams.twb", None).plan;
    // An open parameter as a factor in the argument of an aggregate a window or a total reads
    // is taken out of that aggregate (`docs/spikes/parameters.md`, form 3), exactly as for the
    // same aggregate outside a table calc: the table calc reads `SUM(x) * k` per cell, the
    // same numbers as `SUM(x * k)`.
    assert_eq!(blocked(&plan), Vec::<(&str, Vec<&str>)>::new());
    let product = "(VAR __l1 = SUM('Shop'[Amount]) VAR __r2 = 1.5 RETURN IF(ISBLANK(__l1) || ISBLANK(__r2), BLANK(), __l1 * __r2))";
    let window = dax(&plan, "Window Open Part");
    assert!(
        window.contains(&format!(
            "MEASURE 'Shop'[Open Window (part 1)] =\n        {product}\n"
        )),
        "{window}"
    );
    let total = dax(&plan, "Total Open Part");
    // The sum the share reads twice is written once.
    let shared = "(VAR __sv1 = SUM('Shop'[Amount]) RETURN DIVIDE(__sv1, (VAR __l1 = __sv1 VAR __r2 = 1.5 RETURN IF(ISBLANK(__l1) || ISBLANK(__r2), BLANK(), __l1 * __r2))))";
    assert!(
        total.contains(&format!("MEASURE 'Shop'[Open Share] =\n        {shared}\n")),
        "{total}"
    );
    // An argument no form covers still blocks inside a table calc, as outside one: `SUM` of
    // `x + k` adds `k` once per row, and `MIN` of `x * k` depends on the sign of `k`.
    let uncovered = CALC_PARAMS
        .replace(
            "WINDOW_SUM(SUM([Amount] * [Parameters].[Parameter 3]))",
            "WINDOW_SUM(SUM([Amount] + [Parameters].[Parameter 3]))",
        )
        .replace(
            "TOTAL(SUM([Amount] * [Parameters].[Parameter 3]))",
            "TOTAL(MIN([Amount] * [Parameters].[Parameter 3]))",
        );
    assert_eq!(
        blocked(&plan_fixture(&uncovered, "CalcParams.twb", None).plan),
        vec![
            ("Total Open Part", vec!["parameter:rowIterator"]),
            ("Window Open Part", vec!["parameter:rowIterator"]),
        ]
    );
    // A measure the view is sorted by and does not show, in a data source of one logical table
    // with neither Measure Names nor Measure Values on the view, is a column of Tableau's
    // summary data (rule S1): the plan returns it as a measure, after the shown ones.
    let sorted_plan = plan.clone();
    let sorted = sheet(&sorted_plan, "Sorted By Hidden");
    let names: Vec<&str> = sorted
        .query
        .as_ref()
        .unwrap()
        .result
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Area", "SUM(Amount)", "AVG(Amount)"]);
    // The deliberate violation negates the sort measure's value, for the value gate.
    let swapped = plan_fixture(
        CALC_PARAMS,
        "CalcParams.twb",
        Some(Deviation::SortMeasureNegated),
    )
    .plan;
    let (right, wrong) = (
        dax(&sorted_plan, "Sorted By Hidden"),
        dax(&swapped, "Sorted By Hidden"),
    );
    assert!(right.contains("AVERAGE("), "{right}");
    assert!(!right.contains("-__v1"), "{right}");
    assert!(wrong.contains("-__v1"), "{wrong}");
    // On panes at different grains of a single-table data source, a sort measure no pane draws
    // is listed on every grain's rows, each at its own grain (`view-shape.md`, "A sort across
    // grains").
    let two = SHAPE.replace("\r\n", "\n").replacen(
        "<column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:qk]' pivot='key' type='quantitative' />\n          </datasource-dependencies>\n          <aggregation value='true' />\n        </view>\n        <style />\n        <panes>\n          <pane>\n            <view>\n              <breakdown value='auto' />\n            </view>\n            <mark class='Bar' />\n          </pane>\n          <pane id='1'",
        "<column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:qk]' pivot='key' type='quantitative' />\n            <column-instance column='[Amount]' derivation='Min' name='[min:Amount:qk]' pivot='key' type='quantitative' />\n          </datasource-dependencies>\n          <shelf-sorts>\n            <shelf-sort-v2 dimension-to-sort='[federated.shop].[none:Area:nk]' direction='DESC' is-on-innermost-dimension='true' measure-to-sort-by='[federated.shop].[min:Amount:qk]' shelf='rows' />\n          </shelf-sorts>\n          <aggregation value='true' />\n        </view>\n        <style />\n        <panes>\n          <pane>\n            <view>\n              <breakdown value='auto' />\n            </view>\n            <mark class='Bar' />\n          </pane>\n          <pane id='1'",
        1,
    );
    assert_ne!(two, SHAPE.replace("\r\n", "\n"));
    let two = plan_fixture(&two, "Shape.twb", None).plan;
    let grains = &query(&two, "Two Grains").grains;
    assert!(grains.len() >= 2);
    assert!(
        grains
            .iter()
            .all(|g| g.measures.contains(&"MIN(Amount)".to_owned())),
        "{grains:?}"
    );
    // A parameter on the marks card is a column of Tableau's summary data. The plan returns it
    // as a constant column, so the guard has nothing to block.
    let shown = sheet(&plan, "Parameter Shown");
    let shown = shown.query.as_ref().unwrap();
    assert!(
        shown
            .result
            .iter()
            .any(|c| matches!(c.source, ResultSource::Parameter { .. }))
    );
    // A listed parameter in a condition of the aggregate a window reads is computed in the
    // query (rule P6), as for the same aggregate outside a table calc: a literal, not a column
    // per value.
    let listed = sheet(&plan, "Window Listed Part");
    assert!(listed.query.is_some());
    let effects: Vec<ParameterEffectKind> = listed.parameters.iter().map(|p| p.effect).collect();
    assert_eq!(effects, [ParameterEffectKind::Literal]);
    let text = rfm_plan::dax::query(listed.query.as_ref().unwrap()).unwrap();
    assert!(text.contains("KEEPFILTERS(TREATAS({2023}, "), "{text}");
    // One text for every year: the module has one variant, where a column per value had one
    // per year.
    assert_eq!(listed.module.as_ref().unwrap().variants.len(), 1);
}

#[test]
fn a_column_a_grain_lacks_is_padded_with_a_blank_of_its_type() {
    // A column a grain lacks is padded with a blank of its type (`CONVERT(BLANK(), T)`).
    let plan = query(grains(), "Grains Date Padded");
    let date = plan
        .result
        .iter()
        .find(|c| matches!(c.source, ResultSource::GroupBy { .. }) && c.value_type.is_temporal())
        .unwrap();
    assert_eq!(date.name, "Sold On");
    let text = dax(grains(), "Grains Date Padded");
    assert!(text.contains("\"@g2\", CONVERT(BLANK(), DATETIME)"));
    assert!(text.contains("\"@g2\", 'Shop'[Sold On]"));
    assert!(!text.contains(", BLANK()"));
}

#[test]
fn a_true_or_false_value_a_grain_lacks_crosses_the_union_as_its_code() {
    // A true-or-false value has no blank in DAX (a converted blank is false); its integer code
    // unions as any number does and is turned back at the end.
    let text = dax(grains(), "Grains Boolean Padded");
    assert!(
        text.contains("\"@g2\", CONVERT(BLANK(), INTEGER)"),
        "{text}"
    );
    assert!(
        text.contains("IF(ISBLANK(__k), BLANK(), IF(__k, 1, 0))"),
        "{text}"
    );
    assert!(
        text.contains("RETURN FILTER({__k = 1}, NOT(ISBLANK(__k)))"),
        "{text}"
    );
    let text = dax(grains(), "Grains Boolean Measure");
    assert!(text.contains(", CONVERT(BLANK(), INTEGER)"), "{text}");
    assert!(
        text.contains("RETURN FILTER({__k = 1}, NOT(ISBLANK(__k)))"),
        "{text}"
    );
    // The result column stays true-or-false: the gate compares the decoded value.
    for name in ["Grains Boolean Padded", "Grains Boolean Measure"] {
        assert!(
            query(grains(), name)
                .result
                .iter()
                .any(|c| c.value_type == ScalarType::Boolean),
            "{name}"
        );
    }
}

#[test]
fn the_layers_and_grains_that_are_not_reproduced_block() {
    assert_eq!(
        blocked(grains()),
        vec![
            ("Grains Measure Filter", vec!["measureFilterAcrossGrains"]),
            ("Grains Running Sum", vec!["paneGrains"]),
            ("Layers Donut", vec!["layerCopies"]),
            ("Layers Merged Ranked", vec!["layerCopies"]),
            ("Layers Two Measures Trend Coloured", vec!["layerCopies"]),
            (
                "Layers Two Measures Trend Named Other Colour",
                vec!["layerCopies"]
            ),
            ("Name Layers Partly Shared", vec!["measureNames"]),
        ]
    );
    assert_eq!(grains().worksheets.len(), 39);
}

#[test]
fn a_dual_axis_of_one_table_calculation_coloured_over_a_continuous_date_blocks() {
    // Tableau lists a dual axis of one aggregate, coloured by a dimension over a continuous date
    // (Automatic, Automatic and Circle marks), once (a sample workbook); and the same
    // arrangement and marks with a rank of a sum once per layer (a public workbook, every mark
    // twice). The measure, the date part and the colour field differ; the narrow condition, a
    // table calculation, blocks.
    let ranked = grains()
        .worksheets
        .iter()
        .find(|w| w.name == "Layers Merged Ranked")
        .unwrap();
    assert!(ranked.query.is_none());
    let reasons: Vec<&str> = ranked
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(reasons, ["layerCopies"]);
    assert!(
        ranked.blockers[0]
            .message
            .contains("not established when the repeated measure is a table calculation"),
        "{:?}",
        ranked.blockers
    );
    // The aggregate in the same arrangement is listed once, as before.
    let summed = query(grains(), "Layers Merged Summed");
    assert!(summed.grains.is_empty());
    assert!(!rfm_plan::dax::query(summed).unwrap().contains("@grain"));
}

#[test]
fn a_dimension_concatenated_beside_another_axis_is_its_own_pane_grain() {
    // A shelf that concatenates a continuous dimension with another field (`a + b`) draws each
    // in its own pane, and the other pane's level of detail does not hold the dimension (a
    // public KPI card, G1 against Tableau: the measure pane's one row has the dimension null,
    // where a query grouped by it gives one row per member). The resolver gives every pane
    // every shelf field, so the planner refuses it by name.
    let fixture = GRAINS.replace("\r\n", "\n");
    let start = fixture
        .find("<worksheet name='Layers Two Measures Over Time'>")
        .unwrap();
    let end = start + fixture[start..].find("</worksheet>").unwrap();
    let pane = |id: &str, axis: &str, mark: &str| {
        format!(
            "<pane id='{id}' x-axis-name='[federated.shop].[{axis}]'>\n            <view>\n              <breakdown value='auto' />\n            </view>\n            <mark class='{mark}' />\n          </pane>"
        )
    };
    let concatenated = |name: &str, second: &str| {
        let sheet_xml = fixture[start..end]
            .replace("Layers Two Measures Over Time", name)
            .replace(
                "<pane id='1' y-axis-name='[federated.shop].[sum:Amount:qk]'>\n            <view>\n              <breakdown value='auto' />\n            </view>\n            <mark class='Bar' />\n          </pane>",
                &pane("1", "tmn:Sold On:qk", "Line"),
            )
            .replace(
                "<pane id='2' y-axis-name='[federated.shop].[avg:Amount:qk]' y-index='1'>\n            <view>\n              <breakdown value='auto' />\n            </view>\n            <mark class='Bar' />\n          </pane>",
                &pane("2", second, "Text"),
            )
            .replace(
                "<rows>([federated.shop].[sum:Amount:qk] + [federated.shop].[avg:Amount:qk])</rows>",
                "<rows>[federated.shop].[none:Area:nk]</rows>",
            )
            .replace(
                "<cols>([federated.shop].[none:Area:nk] * [federated.shop].[tmn:Sold On:qk])</cols>",
                &format!(
                    "<cols>([federated.shop].[tmn:Sold On:qk] + [federated.shop].[{second}])</cols>"
                ),
            );
        assert!(sheet_xml.contains("x-axis-name='[federated.shop].[tmn:Sold On:qk]'"));
        assert!(sheet_xml.contains("<rows>[federated.shop].[none:Area:nk]</rows>"));
        sheet_xml
    };
    // The new worksheet follows the one it is made from; the tail closes it. It is shown on a
    // tab of its own.
    // A copy coloured by a MIN on the date's pane: that pane's grain is finer than the measure
    // pane's only because the concatenation leaves the date out of the other, a pair no capture
    // shows, so rule R-ND does not apply and the kind rules block the MIN as before.
    let coloured = concatenated("Dimension Beside A Measure Coloured", "avg:Amount:qk")
        .replacen(
            "<mark class='Line' />\n          </pane>",
            "<mark class='Line' />\n            <encodings>\n              <color column='[federated.shop].[min:Amount:qk]' />\n            </encodings>\n          </pane>",
            1,
        )
        .replacen(
            "          </datasource-dependencies>",
            "            <column-instance column='[Amount]' derivation='Min' name='[min:Amount:qk]' pivot='key' type='quantitative' />\n          </datasource-dependencies>",
            1,
        );
    assert!(coloured.contains("[min:Amount:qk]' />\n            </encodings>"));
    // A copy sorted by a measure no pane draws keeps the sort's refusal for the same reason
    // (rule R-SO's captures hold no concatenation).
    let sorted = concatenated("Dimension Beside A Measure Sorted", "avg:Amount:qk").replacen(
        "          </datasource-dependencies>",
        "            <column-instance column='[Amount]' derivation='Min' name='[min:Amount:qk]' pivot='key' type='quantitative' />\n          </datasource-dependencies>\n          <shelf-sorts>\n            <shelf-sort-v2 dimension-to-sort='[federated.shop].[none:Area:nk]' direction='DESC' is-on-innermost-dimension='true' measure-to-sort-by='[federated.shop].[min:Amount:qk]' shelf='rows' />\n          </shelf-sorts>",
        1,
    );
    assert!(sorted.contains("<shelf-sorts>"));
    let fixture = format!(
        "{}</worksheet>\n    {}</worksheet>\n    {}</worksheet>\n    {}{}",
        &fixture[..end],
        concatenated("Dimension Beside A Measure", "avg:Amount:qk"),
        coloured,
        sorted,
        &fixture[end..]
    )
    .replacen(
        "<window class='worksheet' hidden='true' name='Layers Two Measures Over Time' />",
        "<window class='worksheet' hidden='true' name='Layers Two Measures Over Time' />\n    <window class='worksheet' name='Dimension Beside A Measure' />\n    <window class='worksheet' name='Dimension Beside A Measure Coloured' />\n    <window class='worksheet' name='Dimension Beside A Measure Sorted' />",
        1,
    );
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    let side = query(&plan, "Dimension Beside A Measure");
    let by: Vec<Vec<&str>> = side.grains.iter().map(|g| columns(&g.group_by)).collect();
    assert_eq!(by.len(), 2, "{by:?}");
    assert!(by.iter().any(|g| !g.contains(&"Sold On")), "{by:?}");
    let coloured = sheet(&plan, "Dimension Beside A Measure Coloured");
    assert!(coloured.query.is_none());
    let blocks: Vec<(&str, Option<&str>)> = coloured
        .blockers
        .iter()
        .map(|b| (b.construct.as_str(), b.node.as_ref().map(|n| n.as_str())))
        .collect();
    assert_eq!(
        blocks,
        [(
            "paneGrains",
            Some("inst:Dimension Beside A Measure Coloured/federated.shop/min:Amount:qk")
        )]
    );
    assert!(
        coloured.blockers[0]
            .message
            .contains("not established for its kind")
    );
    let sorted = sheet(&plan, "Dimension Beside A Measure Sorted");
    assert!(sorted.query.is_none());
    let constructs: Vec<&str> = sorted
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(constructs, ["paneGrains"]);
    assert!(
        sorted.blockers[0]
            .message
            .contains("some of its panes at other grains do not draw")
    );
    // The worksheet it was made from, two measures concatenated on the other shelf and the date
    // shared by both panes (recorded on neither pane's axis), still plans at one grain.
    assert!(
        query(&plan, "Layers Two Measures Over Time")
            .grains
            .is_empty()
    );
}

#[test]
fn two_dimensions_concatenated_list_each_mark_once_per_axis() {
    // A Gantt of a start date and an end date folded into a dual axis under a discrete header,
    // each date its own layer's axis and nothing but the header shared: Tableau lists every
    // mark once per axis, that axis's date and card filled and the other date null (a public
    // project timeline, G1 against Tableau, two worksheets: one grain grouped by both dates
    // matched no row). Each layer is planned at its own grain, with the cards (colour and
    // detail on every layer) or without them.
    for name in ["Layers Two Dimensions", "Layers Two Dimensions Bare"] {
        let plan = query(grains(), name);
        let by: Vec<Vec<&str>> = plan.grains.iter().map(|g| columns(&g.group_by)).collect();
        assert_eq!(by.len(), 2, "{name}: {by:?}");
        assert_ne!(by[0], by[1], "{name}");
        assert!(
            by.iter().all(|g| g.len() < plan.group_by.len()),
            "{name}: {by:?}"
        );
    }
    // The deviation plans one grain grouped by both, the wrong result the rule removes.
    let violated = plan_fixture(GRAINS, "Grains.twb", Some(Deviation::PanesAtViewGrain)).plan;
    assert!(query(&violated, "Layers Two Dimensions").grains.is_empty());
}

#[test]
fn a_donut_of_one_measure_on_both_axes_lists_each_mark_once() {
    // A public workbook (five worksheets, G1 against Tableau): one calculation twice on a dual
    // axis, the marks split on colour, is listed once; two different ones per layer (blocked).
    let plan = query(grains(), "Layers Donut One Measure");
    assert_eq!(columns(&plan.group_by), ["Area"]);
    assert!(plan.grains.is_empty());
    // Two different ones with the dimension on detail only, once (another, four worksheets).
    let plan = query(grains(), "Layers Donut On Detail");
    assert_eq!(columns(&plan.group_by), ["Area"]);
    assert!(plan.grains.is_empty());
    // Two different ones whose layers draw the same mark split and sized alike, once (another,
    // two worksheets).
    let plan = query(grains(), "Layers Donut Alike");
    assert_eq!(columns(&plan.group_by), ["Area"]);
    assert!(plan.grains.is_empty());
}

#[test]
fn totals_and_subtotals_leave_the_query_at_the_marks() {
    // Tableau's summary data lists the marks only, never a total row: the query is the view's
    // grain, with no total.
    let plan = query(grains(), "Grand Totals");
    assert_eq!(columns(&plan.group_by), ["Area"]);
    assert!(plan.grains.is_empty());
    let plan = query(grains(), "Subtotals");
    assert_eq!(columns(&plan.group_by), ["Area", "Channel"]);
    assert!(plan.grains.is_empty());
    let text = dax(grains(), "Subtotals");
    assert!(!text.contains("ROLLUP"), "{text}");
}

#[test]
fn measure_names_without_measure_values_lists_each_mark_once_per_layer() {
    let plan = query(grains(), "Name Layers");
    type Layer<'a> = (Vec<&'a str>, &'a [usize], Option<&'a str>, Vec<&'a str>);
    let layers: Vec<Layer> = plan
        .grains
        .iter()
        .map(|g| {
            (
                columns(&g.group_by),
                g.panes.as_slice(),
                g.measure_names.as_deref(),
                g.measures.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    // Each layer's own measures on its rows; the measure every layer draws on every layer's
    // rows, as Tableau's hover shows it on every layer's marks.
    assert_eq!(
        layers,
        [
            (
                vec!["Area"],
                &[1][..],
                Some("[federated.shop].[sum:Amount:qk]"),
                vec!["MAX(Sold On)", "MIN(Amount)", "SUM(Amount)"]
            ),
            (
                vec!["Area"],
                &[2][..],
                Some("[federated.shop].[sum:Calc_Odd:qk]"),
                vec!["MAX(Sold On)", "SUM(Odd \"Value\" ]] 'q')"]
            ),
        ]
    );
    let names: Vec<(&str, &ResultSource)> = plan
        .result
        .iter()
        .map(|r| (r.name.as_str(), &r.source))
        .take(2)
        .collect();
    assert_eq!(names[1], ("Measure Names", &ResultSource::MeasureNames));
    assert_eq!(plan.result.last().unwrap().source, ResultSource::Grain);
    // The Measure Names filter keeps no row out.
    assert!(plan.filters.is_empty());
    let text = dax(grains(), "Name Layers");
    assert!(text.contains(
        "\"Measure Names\", SWITCH([@grain], 1, \"[federated.shop].[sum:Amount:qk]\", 2, \
         \"[federated.shop].[sum:Calc_Odd:qk]\")"
    ));
    // The shared date is filled on both layers' rows, so no grain pads it.
    assert!(!text.contains("CONVERT(BLANK(), DATETIME)"), "{text}");
}

#[test]
fn a_measure_that_every_layer_draws_fills_every_layer_s_rows() {
    // Tableau's summary data lists a sum, a ratio or a minimum that every layer draws on the
    // rows of the layer whose name sorts last, a count and a layer's axis measure on every
    // layer's; its hover shows each on every layer's marks, and so does the query.
    for (name, measure) in [
        ("Name Layers Shared Minimum", "MIN(Amount)"),
        ("Name Layers Shared Count", "COUNTD(Amount)"),
        ("Name Layers Axis Shared", "SUM(Amount)"),
    ] {
        let plan = query(grains(), name);
        let holds: Vec<bool> = plan
            .grains
            .iter()
            .map(|g| g.measures.iter().any(|m| m == measure))
            .collect();
        assert_eq!(holds, [true, true], "{name}");
    }
}

#[test]
fn name_layers_shared_first_fills_the_shared_measures_on_the_first_layer_only() {
    let plan = plan_fixture(GRAINS, "Grains.twb", Some(Deviation::NameLayersSharedFirst)).plan;
    let layers = &query(&plan, "Name Layers").grains;
    assert!(layers[0].measures.iter().any(|m| m == "MAX(Sold On)"));
    assert!(!layers[1].measures.iter().any(|m| m == "MAX(Sold On)"));
}

#[test]
fn measure_names_filter_applied_keeps_only_the_listed_layers() {
    let plan = plan_fixture(
        GRAINS,
        "Grains.twb",
        Some(Deviation::MeasureNamesFilterApplied),
    )
    .plan;
    let one = query(&plan, "Name Layers");
    let names: Vec<Option<&str>> = one
        .grains
        .iter()
        .map(|g| g.measure_names.as_deref())
        .collect();
    assert_eq!(names, [Some("[federated.shop].[sum:Calc_Odd:qk]")]);
    let text = rfm_plan::dax::query(one).unwrap();
    assert!(!text.contains("UNION"));
}

#[test]
fn a_query_with_grains_says_each_row_s_grain() {
    let plan = query(shape(), "Two Grains");
    let grain = plan.result.last().unwrap();
    assert_eq!(grain.source, ResultSource::Grain);
    assert_eq!(grain.name, "@grain");
    assert!(grain.oracle_field.is_empty());
    assert_eq!(grain.value_type, ScalarType::Integer);
    let panes: Vec<&[usize]> = plan.grains.iter().map(|g| g.panes.as_slice()).collect();
    assert_eq!(panes, [&[2][..], &[1][..]]);
    let text = dax(shape(), "Two Grains");
    assert!(text.contains("\"@grain\", 1"));
    assert!(text.contains("\"@grain\", 2"));
    assert!(text.contains("\"@grain\", [@grain]"));
    assert!(text.contains("ORDER BY [@grain], [Area], [Channel]"));

    // A query with one grain has no grain column.
    let single = query(shape(), "Same Grain Panes");
    assert!(
        single
            .result
            .iter()
            .all(|r| r.source != ResultSource::Grain)
    );
}

#[test]
fn layers_at_one_grain_are_listed_as_tableau_was_seen_to_list_them() {
    // A dual axis of one measure, no dimension on the marks cards, a discrete header and a
    // continuous dimension: once per layer, each copy a whole row.
    let plan = query(grains(), "Layer Copies");
    let copies: Vec<(usize, &[usize])> = plan
        .grains
        .iter()
        .map(|g| (g.group_by.len(), g.panes.as_slice()))
        .collect();
    assert_eq!(copies, [(2, &[1][..]), (2, &[2][..])]);
    let text = dax(grains(), "Layer Copies");
    // Grouped once, with lineage, then selected once per layer.
    assert!(!text.contains("__grain1"));
    assert!(text.contains("\"Area\", 'Shop'[Area]"));
    assert!(text.contains("\"@grain\", 1"));
    assert!(text.contains("\"@grain\", 2"));
    // A measure filter applies to the one grouped result.
    let filtered = dax(grains(), "Layer Copies Filtered");
    assert!(filtered.contains("VAR __grouped"));
    assert!(filtered.contains("\"@grain\", 2"));

    // Once: measures side by side (not folded); no dimension on a shelf; a dual axis of one
    // measure with dimensions on colour only and a continuous date, or on detail and a
    // continuous dimension that is not a date; a dual axis of two measures with a discrete
    // header and a continuous dimension, or with no header, a continuous month and a dimension
    // on detail (with it on colour instead, it blocks). A dual axis of two continuous dimensions
    // is listed once per axis (`two_dimensions_concatenated_list_each_mark_once_per_axis`).
    for name in [
        "Layers Side By Side",
        "Layers Scatter",
        "Layers Merged",
        "Layers Detail",
        "Layers Two Measures Over Time",
        "Layers Two Measures Trend",
    ] {
        let once = query(grains(), name);
        assert!(once.grains.is_empty(), "{name}");
        assert!(
            once.result.iter().all(|r| r.source != ResultSource::Grain),
            "{name}"
        );
    }
}

#[test]
fn layers_listed_per_layer_copies_the_layers_tableau_lists_once() {
    let plan = plan_fixture(GRAINS, "Grains.twb", Some(Deviation::LayersListedPerLayer)).plan;
    for name in [
        "Layers Side By Side",
        "Layers Merged",
        "Layers Two Measures Over Time",
        "Layers Two Measures Trend",
        "Layers Two Measures Trend Named Marks",
        "Layers Two Measures Trend Other Colour",
    ] {
        let copies = query(&plan, name);
        assert_eq!(copies.grains.len(), 2, "{name}");
        assert!(
            rfm_plan::dax::query(copies).unwrap().contains("@grain"),
            "{name}"
        );
    }
}

fn with_grains_worksheet(name: &str, change: impl FnOnce(&str) -> String) -> String {
    let start = GRAINS.find(&format!("<worksheet name='{name}'>")).unwrap();
    let end = start + GRAINS[start..].find("</worksheet>").unwrap();
    let mut fixture = GRAINS.to_owned();
    fixture.replace_range(start..end, &change(&GRAINS[start..end]));
    fixture
}

fn header_without_continuous_dimension(worksheet: &str) -> String {
    worksheet.replace(
        "([federated.shop].[none:Area:nk] * [federated.shop].[tmn:Sold On:qk])",
        "[federated.shop].[none:Area:nk]",
    )
}

fn layer_copy_sets(query: &QueryPlan) -> Vec<(&[usize], Vec<&str>)> {
    query
        .grains
        .iter()
        .map(|g| (g.panes.as_slice(), columns(&g.group_by)))
        .collect()
}

fn assert_layers_list_once(fixture: &str, name: &str, grouping: &[&str]) {
    let plain = plan_fixture(fixture, "Grains.twb", None).plan;
    let one = query(&plain, name);
    assert_eq!(columns(&one.group_by), grouping);
    assert!(one.grains.is_empty(), "{name}");
    assert!(!dax(&plain, name).contains("@grain"), "{name}");

    let inverse = plan_fixture(fixture, "Grains.twb", Some(Deviation::LayersListedPerLayer)).plan;
    assert_eq!(
        layer_copy_sets(query(&inverse, name)),
        [(&[1][..], grouping.to_vec()), (&[2][..], grouping.to_vec())]
    );
    let text = dax(&inverse, name);
    assert!(text.contains("\"@grain\", 1"), "{text}");
    assert!(text.contains("\"@grain\", 2"), "{text}");
}

#[test]
fn layer_copies_one_measure_under_a_header_list_once() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, header_without_continuous_dimension);
    assert_layers_list_once(&fixture, name, &["Area"]);
}

#[test]
fn layer_copies_one_measure_over_a_continuous_date_list_once() {
    assert_layers_list_once(GRAINS, "Layers Unknown", &["Sold On (Start of Month)"]);
}

#[test]
fn layer_copies_one_measure_with_colour_under_a_header_list_once() {
    assert_layers_list_once(GRAINS, "Layers Both", &["Area", "Channel"]);
}

#[test]
fn layer_copies_different_measures_under_a_category_header_list_once() {
    assert_layers_list_once(GRAINS, "Layers Two Measures", &["Area"]);
}

const LAYER_FOLD: &str = "Layers Two Measures Trend";

fn assert_fold_lists_both_measures_once(fixture: &str, grouping: &[&str]) {
    assert_layers_list_once(fixture, LAYER_FOLD, grouping);
    let plan = plan_fixture(fixture, "Grains.twb", None).plan;
    let query = query(&plan, LAYER_FOLD);
    for axis in ["SUM(Amount)", "AVG(Amount)"] {
        assert!(query.measures.iter().any(|m| m.name == axis), "{axis}");
    }
}

fn layer_fold_shelf(ws: &str, reference: &str) -> String {
    ws.replace(
        "<cols>[federated.shop].[tmn:Sold On:qk]</cols>",
        &format!("<cols>[federated.shop].{reference}</cols>"),
    )
}

fn layer_fold_date(ws: &str, derivation: &str, prefix: &str, suffix: &str, ty: &str) -> String {
    let reference = format!("[{prefix}:Sold On:{suffix}]");
    layer_fold_shelf(ws, &reference).replace(
        "<column-instance column='[Sold On]'",
        &format!(
            "<column-instance column='[Sold On]' derivation='{derivation}' \
             name='{reference}' pivot='key' type='{ty}' />\
             <column-instance column='[Sold On]'",
        ),
    )
}

fn layer_fold_card(ws: &str, reference: &str) -> String {
    ws.replace(
        "<lod column='[federated.shop].[none:Area:nk]' />",
        &format!("<lod column='[federated.shop].{reference}' />"),
    )
}

fn layer_fold_reason(fixture: &str, reason: &str) {
    let plan = plan_fixture(fixture, "Grains.twb", None).plan;
    let worksheet = sheet(&plan, LAYER_FOLD);
    assert!(worksheet.query.is_none(), "must not plan: {reason}");
    assert!(
        worksheet
            .blockers
            .iter()
            .any(|b| b.construct == "layerCopies" && b.message.contains(reason)),
        "expected layerCopies for {reason}: {:?}",
        worksheet.blockers
    );
}

#[test]
fn layer_fold_shared_shelf_dimension_does_not_make_copies() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| layer_fold_shelf(ws, "[none:Area:nk]"));
    assert_fold_lists_both_measures_once(&fixture, &["Area"]);
}

fn with_fold_mark(mut worksheet: String, pane: usize, mark: &str) -> String {
    let start = worksheet.find(&format!("<pane id='{pane}'")).unwrap();
    let end = start + worksheet[start..].find("</pane>").unwrap();
    let pane =
        worksheet[start..end].replace("<mark class='Line' />", &format!("<mark class='{mark}' />"));
    worksheet.replace_range(start..end, &pane);
    worksheet
}

fn with_second_fold_mark(worksheet: String, mark: &str) -> String {
    with_fold_mark(worksheet, 2, mark)
}

fn transpose_fold_shelves(worksheet: &str) -> String {
    worksheet
        .replace("scope='rows'", "scope='cols'")
        .replace("y-axis-name", "x-axis-name")
        .replace("y-index", "x-index")
        .replace("<cols>", "<swap>")
        .replace("</cols>", "</swap>")
        .replace("<rows>", "<cols>")
        .replace("</rows>", "</cols>")
        .replace("<swap>", "<rows>")
        .replace("</swap>", "</rows>")
}

const FOLD_SYMBOL_REASON: &str = "folds a line with circles or shapes";

fn assert_fold_symbols_refused(symbol: &str, transpose: bool) {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = with_second_fold_mark(layer_fold_shelf(ws, "[none:Area:nk]"), symbol);
        if transpose {
            transpose_fold_shelves(&ws)
        } else {
            ws
        }
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_line_and_circles_under_a_plain_header_stay_refused() {
    assert_fold_symbols_refused("Circle", false);
}

#[test]
fn layer_fold_shapes_before_line_under_a_plain_header_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        with_fold_mark(layer_fold_shelf(ws, "[none:Area:nk]"), 1, "Shape")
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_line_and_circles_under_a_transposed_header_stay_refused() {
    assert_fold_symbols_refused("Circle", true);
}

#[test]
fn layer_fold_line_and_circles_over_a_date_part_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "Month", "mn", "qk", "quantitative");
        with_second_fold_mark(layer_fold_card(&ws, "[mn:Sold On:qk]"), "Circle")
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_automatic_line_and_circles_over_a_date_part_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "Month", "mn", "qk", "quantitative");
        let ws = with_fold_mark(layer_fold_card(&ws, "[mn:Sold On:qk]"), 1, "Automatic");
        with_second_fold_mark(ws, "Circle")
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_circles_before_automatic_line_over_a_date_part_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "Month", "mn", "qk", "quantitative");
        let ws = with_fold_mark(layer_fold_card(&ws, "[mn:Sold On:qk]"), 1, "Circle");
        with_second_fold_mark(ws, "Automatic")
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_automatic_and_circles_under_an_innermost_date_aggregate_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = ws
            .replace(
                "<cols>[federated.shop].[tmn:Sold On:qk]</cols>",
                "<cols>([federated.shop].[none:Area:nk] * [federated.shop].[max:Sold On:ok])</cols>",
            )
            .replace(
                "</datasource-dependencies>",
                "<column-instance column='[Sold On]' derivation='Max' name='[max:Sold On:ok]' \
                pivot='key' type='ordinal' /></datasource-dependencies>",
            );
        with_second_fold_mark(with_fold_mark(ws, 1, "Automatic"), "Circle")
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_automatic_bars_and_circles_under_a_plain_header_list_once() {
    // Named bars among the gains support this control; no captured Automatic worksheet does.
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = with_fold_mark(layer_fold_shelf(ws, "[none:Area:nk]"), 1, "Automatic");
        with_second_fold_mark(ws, "Circle")
    });
    assert_fold_lists_both_measures_once(&fixture, &["Area"]);
}

fn layer_fold_group(worksheet: &str) -> String {
    layer_fold_card(worksheet, "[Area Group]").replace(
        "<column-instance column='[Area]'",
        "<column datatype='string' name='[Area Group]' role='dimension' type='nominal'>\
                <calculation class='categorical-bin' column='[Area]' new-bin='true'>\
                    <bin default-name='false' value='&quot;East&quot;'>\
                        <value>&quot;E1&quot;</value>\
                    </bin>\
                </calculation>\
            </column><column-instance column='[Area]'",
    )
}

#[test]
fn layer_fold_grouped_header_lists_once() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_group(&layer_fold_shelf(ws, "[Area Group]"))
    });
    assert_fold_lists_both_measures_once(&fixture, &["Area Group"]);
}

#[test]
fn layer_fold_line_and_area_under_a_grouped_header_list_once() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        with_second_fold_mark(
            layer_fold_group(&layer_fold_shelf(ws, "[Area Group]")),
            "Area",
        )
    });
    assert_fold_lists_both_measures_once(&fixture, &["Area Group"]);
}

#[test]
fn layer_fold_line_and_circles_under_a_grouped_header_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        with_second_fold_mark(
            layer_fold_group(&layer_fold_shelf(ws, "[Area Group]")),
            "Circle",
        )
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

fn layer_fold_group_beside_axes(worksheet: &str) -> String {
    layer_fold_group(worksheet).replace(
        "<rows>([federated.shop].[sum:Amount:qk] + [federated.shop].[avg:Amount:qk])</rows>",
        "<rows>([federated.shop].[Area Group] * \
         ([federated.shop].[sum:Amount:qk] + [federated.shop].[avg:Amount:qk]))</rows>",
    )
}

#[test]
fn layer_fold_line_and_shapes_with_only_a_header_beside_the_axes_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_group_beside_axes(ws)
            .replace("<cols>[federated.shop].[tmn:Sold On:qk]</cols>", "<cols />");
        with_second_fold_mark(ws, "Shape")
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_line_and_shapes_with_a_discrete_measure_opposite_the_axes_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_shelf(&layer_fold_group_beside_axes(ws), "[avg:Amount:ok]").replace(
            "</datasource-dependencies>",
            "<column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:ok]' \
                pivot='key' type='ordinal' /></datasource-dependencies>",
        );
        with_second_fold_mark(ws, "Shape")
    });
    layer_fold_reason(&fixture, FOLD_SYMBOL_REASON);
}

#[test]
fn layer_fold_later_discrete_aggregate_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let mut ws = layer_fold_shelf(ws, "[none:Area:nk]").replace(
            "</datasource-dependencies>",
            "<column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:ok]' \
                pivot='key' type='ordinal' /></datasource-dependencies>",
        );
        ws.insert_str(
            ws.rfind("</encodings>").unwrap(),
            "<text column='[federated.shop].[avg:Amount:ok]' />",
        );
        ws
    });
    layer_fold_reason(
        &fixture,
        "only the later marks card holds a discrete aggregate",
    );
}

#[test]
fn layer_fold_different_discrete_aggregates_on_both_cards_list_once() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let mut ws = layer_fold_shelf(ws, "[none:Area:nk]").replace(
            "</datasource-dependencies>",
            "<column-instance column='[Amount]' derivation='Min' name='[min:Amount:ok]' \
                pivot='key' type='ordinal' />\
             <column-instance column='[Amount]' derivation='Max' name='[max:Amount:ok]' \
                pivot='key' type='ordinal' /></datasource-dependencies>",
        );
        for (pane, agg) in [(1, "min"), (2, "max")] {
            let start = ws.find(&format!("<pane id='{pane}'")).unwrap();
            let end = start + ws[start..].find("</encodings>").unwrap();
            ws.insert_str(
                end,
                &format!("<text column='[federated.shop].[{agg}:Amount:ok]' />"),
            );
        }
        ws
    });
    assert_fold_lists_both_measures_once(&fixture, &["Area"]);
}

#[test]
fn layer_fold_continuous_date_part_lists_once() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "Month", "mn", "qk", "quantitative");
        layer_fold_card(&ws, "[mn:Sold On:qk]")
    });
    assert_fold_lists_both_measures_once(&fixture, &["Sold On (Month)"]);
}

#[test]
fn layer_fold_filter_only_measure_names_does_not_make_copies() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_shelf(ws, "[none:Area:nk]").replacen(
            "<aggregation value='true' />",
            "<filter class='categorical' column='[federated.shop].[:Measure Names]'>\
                <groupfilter function='member' level='[:Measure Names]' \
                  member='&quot;[federated.shop].[sum:Amount:qk]&quot;' />\
             </filter><slices><column>[federated.shop].[:Measure Names]</column></slices>\
             <aggregation value='true' />",
            1,
        )
    });
    assert_fold_lists_both_measures_once(&fixture, &["Area"]);
}

#[test]
fn layer_fold_card_dimension_beside_a_plain_header_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_shelf(ws, "[none:Area:nk]")
            .replace(
                "</datasource-dependencies>",
                "<column-instance column='[Sold On]' derivation='None' name='[none:Sold On:ok]' \
                    pivot='key' type='ordinal' /></datasource-dependencies>",
            )
            .replace(
                "<lod column='[federated.shop].[none:Area:nk]' />",
                "<lod column='[federated.shop].[none:Area:nk]' />\
                 <lod column='[federated.shop].[none:Sold On:ok]' />",
            )
    });
    layer_fold_reason(
        &fixture,
        "a marks-card dimension is absent from the shelves,",
    );
}

#[test]
fn layer_fold_card_dimension_beside_a_continuous_date_part_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_date(ws, "Month", "mn", "qk", "quantitative")
    });
    layer_fold_reason(
        &fixture,
        "a marks-card dimension is absent from the shelves,",
    );
}

#[test]
fn layer_fold_card_dimension_beside_a_discrete_date_part_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_date(ws, "Month", "mn", "ok", "ordinal")
    });
    layer_fold_reason(&fixture, "beside a discrete date-part header");
}

fn layer_fold_measure_tooltip(field: &str) -> String {
    with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_shelf(ws, "[none:Area:nk]").replace(
            "</encodings>",
            &format!(
                "</encodings><customized-tooltip><formatted-text>\
                   <run>&lt;[federated.shop].[:{field}]&gt;</run>\
                 </formatted-text></customized-tooltip>",
            ),
        )
    })
}

#[test]
fn layer_fold_displayed_measure_names_stays_refused() {
    layer_fold_reason(
        &layer_fold_measure_tooltip("Measure Names"),
        "Measure Names or Measure Values is on the view",
    );
}

#[test]
fn layer_fold_displayed_measure_values_stays_refused() {
    layer_fold_reason(
        &layer_fold_measure_tooltip("Measure Values"),
        "Measure Names or Measure Values is on the view",
    );
}

#[test]
fn layer_fold_discrete_date_part_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "Month", "mn", "ok", "ordinal");
        layer_fold_card(&ws, "[mn:Sold On:ok]")
    });
    layer_fold_reason(&fixture, "a discrete date-part header");
}

#[test]
fn layer_fold_discrete_truncation_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "Month-Trunc", "tmn", "ok", "ordinal");
        layer_fold_card(&ws, "[tmn:Sold On:ok]")
    });
    layer_fold_reason(&fixture, "a discrete date-truncation header");
}

#[test]
fn layer_fold_raw_continuous_dimension_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "None", "none", "qk", "quantitative");
        layer_fold_card(&ws, "[none:Sold On:qk]")
    });
    layer_fold_reason(&fixture, "a raw continuous shelf dimension");
}

#[test]
fn layer_fold_raw_discrete_date_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "None", "none", "ok", "ordinal");
        layer_fold_card(&ws, "[none:Sold On:ok]")
    });
    layer_fold_reason(&fixture, "a raw discrete date header");
}

#[test]
fn layer_fold_opposite_continuous_measure_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_shelf(ws, "[none:Area:nk] * [federated.shop].[min:Amount:qk]").replace(
            "</datasource-dependencies>",
            "<column-instance column='[Amount]' derivation='Min' name='[min:Amount:qk]' \
                    pivot='key' type='quantitative' /></datasource-dependencies>",
        )
    });
    layer_fold_reason(
        &fixture,
        "both layers share a continuous measure on a shelf",
    );
}

#[test]
fn layer_fold_neither_kind_of_shelf_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_group(&layer_fold_date(ws, "Month", "mn", "qk", "quantitative")).replace(
            "<cols>[federated.shop].[mn:Sold On:qk]</cols>",
            "<cols>([federated.shop].[Area Group] * [federated.shop].[mn:Sold On:qk])</cols>",
        )
    });
    layer_fold_reason(&fixture, "the shelves have neither");
}

#[test]
fn layer_fold_three_layers_stay_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let mut ws = layer_fold_shelf(ws, "[none:Area:nk]")
            .replace(
                "</datasource-dependencies>",
                "<column-instance column='[Amount]' derivation='Min' name='[min:Amount:qk]' \
                    pivot='key' type='quantitative' /></datasource-dependencies>",
            )
            .replace(
                " + [federated.shop].[avg:Amount:qk])</rows>",
                " + [federated.shop].[avg:Amount:qk] + [federated.shop].[min:Amount:qk])</rows>",
            );
        let start = ws.find("<pane id='2'").unwrap();
        let end = start + ws[start..].find("</pane>").unwrap() + "</pane>".len();
        let third = ws[start..end]
            .replace("id='2'", "id='3'")
            .replace("y-index='1'", "y-index='2'")
            .replace("avg:Amount:qk", "min:Amount:qk");
        ws.insert_str(end, &third);
        ws
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(blocked(&plan).contains(&(LAYER_FOLD, vec!["layerCopies"])));
}

#[test]
fn layer_fold_without_two_single_axes_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        layer_fold_shelf(ws, "[none:Area:nk]").replace(
            "<pane id='2' y-axis-name='[federated.shop].[avg:Amount:qk]' y-index='1'>",
            "<pane id='2'>",
        )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(blocked(&plan).contains(&(LAYER_FOLD, vec!["layerCopies"])));
}

#[test]
fn layer_fold_continuous_truncation_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        ws.replace("<lod ", "<color ").replace(
            "[federated.shop].[none:Area:nk]' />",
            "[federated.shop].[tmn:Sold On:qk]' />",
        )
    });
    layer_fold_reason(&fixture, "a continuous date truncation");
}

#[test]
fn layer_copies_different_measures_under_a_truncation_header_block() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        ws.replace(
            "<cols>[federated.shop].[none:Area:nk]</cols>",
            "<cols>[federated.shop].[tmn:Sold On:ok]</cols>",
        )
        .replace(
            "<column-instance column='[Area]'",
            "<column-instance column='[Sold On]' derivation='Month-Trunc' \
             name='[tmn:Sold On:ok]' pivot='key' type='ordinal' />\
             <column-instance column='[Area]'",
        )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(blocked(&plan).contains(&(name, vec!["layerCopies"])));
}

#[test]
fn layer_copies_automatic_layers_over_a_continuous_number_list_once() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        ws.replace("class='Bar'", "class='Automatic'")
            .replace(
                "<cols>[federated.shop].[none:Area:nk]</cols>",
                "<cols>[federated.shop].[none:Calc_Step:qk]</cols>",
            )
            .replace(
                "<column-instance column='[Area]'",
                "<column-instance column='[Calc_Step]' derivation='None' \
                 name='[none:Calc_Step:qk]' pivot='key' type='quantitative' />\
                 <column-instance column='[Area]'",
            )
    });
    assert_layers_list_once(&fixture, name, &["Step"]);
}

#[test]
fn layer_copies_refuse_a_discrete_aggregate_added_only_on_a_later_card() {
    let name = "Layer Copies";
    for pane in [1, 2] {
        let fixture = with_grains_worksheet(name, |ws| {
            let mut ws = header_without_continuous_dimension(ws).replace(
                "<column-instance column='[Area]'",
                "<column-instance column='[Amount]' derivation='Max' \
                 name='[max:Amount:ok]' pivot='key' type='ordinal' />\
                 <column-instance column='[Area]'",
            );
            let start = ws.find(&format!("<pane id='{pane}'")).unwrap();
            let end = start + ws[start..].find("</pane>").unwrap();
            ws.insert_str(
                end,
                "<encodings><text column='[federated.shop].[max:Amount:ok]' /></encodings>",
            );
            ws
        });
        let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
        if pane == 1 {
            assert!(query(&plan, name).grains.is_empty());
        } else {
            assert!(blocked(&plan).contains(&(name, vec!["layerCopies"])));
        }
    }
}

fn with_card_encodings(mut worksheet: String, pane: &str, encodings: &str) -> String {
    let start = worksheet.find(pane).unwrap();
    let end = start + worksheet[start..].find("</pane>").unwrap();
    worksheet.insert_str(end, &format!("<encodings>{encodings}</encodings>"));
    worksheet
}

fn assert_listing_refused(plan: &DataPlan, name: &str, reason: &str) {
    let worksheet = sheet(plan, name);
    assert!(worksheet.query.is_none(), "{name} must not plan");
    assert!(
        worksheet
            .blockers
            .iter()
            .any(|b| b.construct == "layerCopies" && b.message.contains(reason)),
        "{name}: expected {reason}, got {:?}",
        worksheet.blockers
    );
}

const HEADER_CONTINUOUS_REASON: &str = "dimension that is not a continuous date truncation";
const PERCENT_FOLD_REASON: &str = "has a quick percent of total on an axis";
const LINE_SYMBOL_REASON: &str = "folds a line with circles or shapes under a raw discrete header";

fn raw_continuous_date(worksheet: &str) -> String {
    worksheet
        .replace("derivation='Month-Trunc'", "derivation='None'")
        .replace("tmn:Sold On:qk", "none:Sold On:qk")
}

fn later_card_aggregate_over_time(worksheet: &str) -> String {
    let mut worksheet = worksheet.replace(
        "<column-instance column='[Area]'",
        "<column-instance column='[Amount]' derivation='Max' \
         name='[max:Amount:ok]' pivot='key' type='ordinal' />\
         <column-instance column='[Area]'",
    );
    worksheet = worksheet.replacen("<mark class='Bar' />", "<mark class='Automatic' />", 2);
    let start = worksheet.find("<pane id='2'").unwrap();
    worksheet.replace_range(
        start..,
        &worksheet[start..].replace("<mark class='Bar' />", "<mark class='Circle' />"),
    );
    with_card_encodings(
        worksheet,
        "<pane id='2'",
        "<color column='[federated.shop].[max:Amount:ok]' />",
    )
}

#[test]
fn layer_listing_guards_hold_a_later_card_aggregate_over_a_raw_dimension() {
    let name = "Layers Two Measures Over Time";
    let fixture = with_grains_worksheet(name, |ws| {
        raw_continuous_date(&later_card_aggregate_over_time(ws))
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(&plan, name, HEADER_CONTINUOUS_REASON);
}

#[test]
fn layer_listing_guards_hold_raw_continuous_date_without_card_aggregates() {
    let name = "Layers Two Measures Over Time";
    let fixture = with_grains_worksheet(name, raw_continuous_date);
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(&plan, name, HEADER_CONTINUOUS_REASON);
}

#[test]
fn layer_listing_guards_hold_same_grain_layers_above_a_coarser_pane() {
    let name = "Layers Two Measures Over Time";
    let fixture = with_grains_worksheet(name, |ws| {
        let ws = raw_continuous_date(ws).replace(
            "</datasource-dependencies>",
            "<column datatype='string' name='[Channel]' role='dimension' type='nominal' />\
             <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' \
             pivot='key' type='nominal' /></datasource-dependencies>",
        );
        let colour = "<color column='[federated.shop].[none:Channel:nk]' />";
        let ws = with_card_encodings(ws, "<pane id='1'", colour);
        with_card_encodings(ws, "<pane id='2'", colour)
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(&plan, name, HEADER_CONTINUOUS_REASON);
}

#[test]
fn layer_listing_guards_a_discrete_truncation_does_not_clear_a_raw_continuous_date() {
    let name = "Layers Two Measures Over Time";
    let fixture = with_grains_worksheet(name, |ws| {
        raw_continuous_date(&later_card_aggregate_over_time(ws))
            .replace(
                "</datasource-dependencies>",
                "<column-instance column='[Sold On]' derivation='Month-Trunc' \
                 name='[tmn:Sold On:ok]' pivot='key' type='ordinal' /></datasource-dependencies>",
            )
            .replace(
                "<cols>([federated.shop].[none:Area:nk]",
                "<cols>([federated.shop].[tmn:Sold On:ok]",
            )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(&plan, name, HEADER_CONTINUOUS_REASON);
}

#[test]
fn layer_listing_guards_keep_a_later_card_aggregate_over_a_truncation() {
    let name = "Layers Two Measures Over Time";
    let fixture = with_grains_worksheet(name, later_card_aggregate_over_time);
    assert_layers_list_once(&fixture, name, &["Area", "Sold On (Start of Month)"]);
}

#[test]
fn layer_listing_guards_keep_a_merged_group_over_a_raw_continuous_dimension() {
    let name = "Grains Folded Merge";
    let fixture = with_grains_worksheet(name, |ws| {
        ws.replace(
            "</datasource-dependencies>",
            "<column datatype='date' name='[Sold On]' role='dimension' type='ordinal' />\
             <column-instance column='[Sold On]' derivation='None' name='[none:Sold On:qk]' \
             pivot='key' type='quantitative' /></datasource-dependencies>",
        )
        .replace(
            "<cols>[federated.shop].[none:Area:nk]</cols>",
            "<cols>([federated.shop].[none:Area:nk] * [federated.shop].[none:Sold On:qk])</cols>",
        )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_eq!(
        layer_copy_sets(query(&plan, name)),
        [
            (&[1][..], vec!["Area", "Sold On", "Channel"]),
            (&[2, 3][..], vec!["Area", "Sold On"]),
        ]
    );
}

fn quick_percent_axis(worksheet: &str, axis: &str, stacked: bool) -> String {
    let running_total = if stacked {
        "<table-calc ordering-type='Rows' type='CumTotal' />"
    } else {
        ""
    };
    let instance = format!("name='{axis}' pivot='key' type='quantitative'");
    worksheet.replace(
        &format!("{instance} />"),
        &format!(
            "{instance}>{running_total}\
             <table-calc ordering-type='Rows' type='PctTotal' /></column-instance>"
        ),
    )
}

const SHARED_FOLD_PERCENT_REASON: &str = "a quick percent of total on either axis";

#[test]
fn layer_fold_percent_when_older_rules_cannot_tell_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        quick_percent_axis(
            &layer_fold_shelf(ws, "[none:Area:nk]"),
            "[sum:Amount:qk]",
            false,
        )
    });
    layer_fold_reason(&fixture, SHARED_FOLD_PERCENT_REASON);
}

#[test]
fn layer_fold_percent_under_a_grouped_header_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_group(&layer_fold_shelf(ws, "[Area Group]"));
        quick_percent_axis(&ws, "[avg:Amount:qk]", false)
    });
    layer_fold_reason(&fixture, SHARED_FOLD_PERCENT_REASON);
}

#[test]
fn layer_fold_percent_over_a_continuous_date_part_stays_refused() {
    let fixture = with_grains_worksheet(LAYER_FOLD, |ws| {
        let ws = layer_fold_date(ws, "Month", "mn", "qk", "quantitative");
        quick_percent_axis(
            &layer_fold_card(&ws, "[mn:Sold On:qk]"),
            "[avg:Amount:qk]",
            false,
        )
    });
    layer_fold_reason(&fixture, SHARED_FOLD_PERCENT_REASON);
}

fn percent_header_cards(worksheet: String) -> String {
    with_card_encodings(
        worksheet,
        "<pane id='1'",
        "<color column='[federated.shop].[none:Area:nk]' />\
         <text column='[federated.shop].[sum:Amount:qk]' />",
    )
}

#[test]
fn layer_listing_guards_hold_stacked_percent_under_a_header() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        percent_header_cards(quick_percent_axis(ws, "[avg:Amount:qk]", true))
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(blocked(&plan).contains(&(name, vec!["layerCopies", "stackedTableCalcs"])));
    assert_listing_refused(&plan, name, PERCENT_FOLD_REASON);
}

#[test]
fn layer_listing_guards_hold_stacked_percent_with_detail_and_no_shelf_dimension() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        // The captured Detail view also has a measure on the opposite shelf.
        let detail = "<lod column='[federated.shop].[none:Area:nk]' />";
        let ws = quick_percent_axis(ws, "[avg:Amount:qk]", true)
            .replace("<cols>[federated.shop].[none:Area:nk]</cols>", "<cols />")
            .replacen("<mark class='Bar' />", "<mark class='Line' />", 2);
        let ws = with_card_encodings(ws, "<pane>", detail);
        let ws = with_card_encodings(ws, "<pane id='1'", detail);
        with_card_encodings(
            ws,
            "<pane id='2'",
            &format!("<color column='[federated.shop].[avg:Amount:qk]' />{detail}"),
        )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(blocked(&plan).contains(&(name, vec!["layerCopies", "stackedTableCalcs"])));
    assert_listing_refused(&plan, name, PERCENT_FOLD_REASON);
}

fn assert_single_percent_refused(axis: &str) {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        percent_header_cards(quick_percent_axis(ws, axis, false))
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(&plan, name, PERCENT_FOLD_REASON);
    assert!(
        blocked(&plan).contains(&(name, vec!["layerCopies"])),
        "{axis}"
    );
}

#[test]
fn layer_listing_guards_hold_a_single_percent_on_first_axis() {
    assert_single_percent_refused("[sum:Amount:qk]");
}

#[test]
fn layer_listing_guards_hold_a_single_percent_on_second_axis() {
    assert_single_percent_refused("[avg:Amount:qk]");
}

#[test]
fn layer_listing_guards_keep_a_repeated_percent_axis_listed_once() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, |ws| {
        quick_percent_axis(
            &header_without_continuous_dimension(ws),
            "[sum:Amount:qk]",
            false,
        )
    });
    assert_layers_list_once(&fixture, name, &["Area"]);
}

#[test]
fn layer_listing_guards_keep_an_older_refusal_for_distinct_percent_axes() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        let ws = quick_percent_axis(ws, "[avg:Amount:qk]", false)
            .replace("<cols>[federated.shop].[none:Area:nk]</cols>", "<cols />");
        ["<pane>", "<pane id='1'", "<pane id='2'"].into_iter().fold(
            mixed_layer_marks(&ws, "Line", "Area"),
            |ws, pane| {
                with_card_encodings(
                    ws,
                    pane,
                    "<color column='[federated.shop].[none:Area:nk]' />",
                )
            },
        )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(
        &plan,
        name,
        "with no dimension on its shelves splits its marks",
    );
}

#[test]
fn layer_listing_guards_keep_a_per_layer_answer_with_a_percent_axis() {
    let name = "Layers Two Measures Trend Measure Colour";
    let fixture =
        with_grains_worksheet(name, |ws| quick_percent_axis(ws, "[sum:Amount:qk]", false));
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    let sets = layer_copy_sets(query(&plan, name));
    assert_eq!(sets.len(), 2);
    assert_eq!((sets[0].0, sets[1].0), (&[1][..], &[2][..]));
}

#[test]
fn layer_listing_guards_keep_side_by_side_percent_measures_listed_once() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        quick_percent_axis(ws, "[avg:Amount:qk]", false).replace("fold='true'", "fold='false'")
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(query(&plan, name).grains.is_empty());
}

#[test]
fn layer_listing_guards_keep_three_folded_measures_with_percent_listed_once() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        let mut ws = quick_percent_axis(ws, "[avg:Amount:qk]", false)
            .replace(
                "</datasource-dependencies>",
                "<column-instance column='[Amount]' derivation='Min' name='[min:Amount:qk]' \
                 pivot='key' type='quantitative' /></datasource-dependencies>",
            )
            .replace(
                " + [federated.shop].[avg:Amount:qk])</rows>",
                " + [federated.shop].[avg:Amount:qk] + [federated.shop].[min:Amount:qk])</rows>",
            );
        let start = ws.find("<pane id='2'").unwrap();
        let end = start + ws[start..].find("</pane>").unwrap() + "</pane>".len();
        let third = ws[start..end]
            .replace("id='2'", "id='3'")
            .replace("y-index='1'", "y-index='2'")
            .replace("avg:Amount:qk", "min:Amount:qk");
        ws.insert_str(end, &third);
        ws
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(query(&plan, name).grains.is_empty());
}

fn mixed_layer_marks(worksheet: &str, first: &str, second: &str) -> String {
    let start = worksheet.find("<pane id='1'").unwrap();
    let second_pane = worksheet.find("<pane id='2'").unwrap();
    format!(
        "{}{}{}",
        &worksheet[..start],
        worksheet[start..second_pane]
            .replace("<mark class='Bar' />", &format!("<mark class='{first}' />")),
        worksheet[second_pane..].replace(
            "<mark class='Bar' />",
            &format!("<mark class='{second}' />")
        ),
    )
}

#[test]
fn layer_listing_guards_hold_line_and_circles_on_raw_headers() {
    let name = "Layer Copies";
    for symbol in ["Circle", "Shape"] {
        let fixture = with_grains_worksheet(name, |ws| {
            let ws = header_without_continuous_dimension(ws)
                .replace(
                    "<column-instance column='[Area]'",
                    "<column caption='Step' datatype='integer' name='[Calc_Step]' role='dimension' \
                     type='ordinal'><calculation class='tableau' formula='INT([Amount])' /></column>\
                     <column-instance column='[Calc_Step]' derivation='None' \
                     name='[none:Calc_Step:ok]' pivot='key' type='ordinal' />\
                     <column-instance column='[Area]'",
                )
                .replace(
                    "<cols>[federated.shop].[none:Area:nk]</cols>",
                    "<cols>[federated.shop].[none:Calc_Step:ok]</cols>",
                );
            mixed_layer_marks(&ws, "Line", symbol)
        });
        let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
        assert_listing_refused(&plan, name, LINE_SYMBOL_REASON);
    }
}

#[test]
fn layer_listing_guards_hold_line_and_circles_on_a_raw_rows_header() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, |ws| {
        transpose_fold_shelves(&mixed_layer_marks(
            &header_without_continuous_dimension(ws),
            "Line",
            "Circle",
        ))
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(&plan, name, LINE_SYMBOL_REASON);
}

#[test]
fn layer_listing_guards_hold_a_discrete_date_part_but_not_a_truncation() {
    let name = "Layer Copies";
    for (derivation, prefix) in [("Month", "mn"), ("Month-Trunc", "tmn")] {
        let fixture = with_grains_worksheet(name, |ws| {
            let ws = header_without_continuous_dimension(ws).replace(
                "<cols>[federated.shop].[none:Area:nk]</cols>",
                "<cols>[federated.shop].[tmn:Sold On:qk]</cols>",
            );
            let ws = layer_fold_date(&ws, derivation, prefix, "ok", "ordinal");
            mixed_layer_marks(&ws, "Line", "Circle")
        });
        if derivation == "Month" {
            let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
            assert_listing_refused(&plan, name, "beside a discrete date-part header");
        } else {
            assert_layers_list_once(&fixture, name, &["Sold On (Start of Month)"]);
        }
    }
}

#[test]
fn layer_listing_guards_keep_line_and_circles_without_shelf_dimensions_listed_once() {
    let name = "Layers Two Measures";
    let fixture = with_grains_worksheet(name, |ws| {
        mixed_layer_marks(ws, "Line", "Circle")
            .replace("<cols>[federated.shop].[none:Area:nk]</cols>", "<cols />")
    });
    assert_layers_list_once(&fixture, name, &[]);
}

fn coloured_line_and_circles(worksheet: &str) -> String {
    let ws = header_without_continuous_dimension(worksheet).replace(
        "</datasource-dependencies>",
        "<column datatype='string' name='[Channel]' role='dimension' type='nominal' />\
         <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' \
         pivot='key' type='nominal' /></datasource-dependencies>",
    );
    ["<pane>", "<pane id='1'", "<pane id='2'"].into_iter().fold(
        mixed_layer_marks(&ws, "Line", "Circle"),
        |ws, pane| {
            with_card_encodings(
                ws,
                pane,
                "<color column='[federated.shop].[none:Channel:nk]' />",
            )
        },
    )
}

#[test]
fn layer_listing_guards_hold_line_and_symbols_coloured_by_a_dimension() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, coloured_line_and_circles);
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(&plan, name, LINE_SYMBOL_REASON);
}

#[test]
fn layer_listing_guards_hold_a_repeated_table_calc_despite_an_existing_alias_refusal() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, |ws| {
        coloured_line_and_circles(ws)
            .replace("[sum:Amount:qk]", "[usr:Calc_RunSum:qk]")
            .replace(
                "<column-instance column='[Amount]' derivation='Sum' \
                 name='[usr:Calc_RunSum:qk]' pivot='key' type='quantitative' />",
                "<column caption='Running Sum' datatype='real' name='[Calc_RunSum]' role='measure' \
                 type='quantitative'><calculation class='tableau' formula='RUNNING_SUM(SUM([Amount]))' /></column>\
                 <column-instance column='[Calc_RunSum]' derivation='User' \
                 name='[usr:Calc_RunSum:qk]' pivot='key' type='quantitative'>\
                 <table-calc ordering-type='Rows' /></column-instance>",
            )
    })
    .replacen(
        "<column datatype='string' name='[Area]' role='dimension' semantic-role='[State].[Name]' type='nominal' />",
        "<column datatype='string' name='[Area]' role='dimension' type='nominal'><aliases>\
         <alias key='\"North\"' value='Same' /><alias key='\"South\"' value='same' />\
         </aliases></column>",
        1,
    )
    .replacen(
        "<remote-name>Area</remote-name>",
        "<remote-name>Area</remote-name><collation flag='0' name='LEN_RUS_S2' />",
        1,
    );
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(
        blocked(&plan).contains(&(name, vec!["layerCopies", "tableCalcTextOrder:alias"])),
        "{:?}",
        sheet(&plan, name).blockers
    );
    assert_listing_refused(&plan, name, LINE_SYMBOL_REASON);
}

fn line_and_circles_over_a_raw_date(worksheet: &str) -> String {
    let ws = worksheet.replace(
        "<cols>([federated.shop].[none:Area:nk] * [federated.shop].[tmn:Sold On:qk])</cols>",
        "<cols>[federated.shop].[tmn:Sold On:qk]</cols>",
    );
    mixed_layer_marks(&raw_continuous_date(&ws), "Line", "Circle")
}

#[test]
fn layer_listing_guards_keep_line_and_circles_over_a_raw_date_listed_once() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, line_and_circles_over_a_raw_date);
    assert_layers_list_once(&fixture, name, &["Sold On"]);
}

#[test]
fn layer_listing_guards_keep_line_and_circles_with_detail_over_a_raw_date_listed_once() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, |ws| {
        let ws = line_and_circles_over_a_raw_date(ws).replace(
            "</datasource-dependencies>",
            "<column caption='Big' datatype='boolean' name='[Calc_Big]' role='dimension' \
             type='nominal'><calculation class='tableau' formula='[Amount] &gt; 10' /></column>\
             <column caption='Small' datatype='boolean' name='[Calc_Small]' role='dimension' \
             type='nominal'><calculation class='tableau' formula='[Amount] &lt; 5' /></column>\
             <column-instance column='[Calc_Big]' derivation='None' name='[none:Calc_Big:nk]' \
             pivot='key' type='nominal' />\
             <column-instance column='[Calc_Small]' derivation='None' name='[none:Calc_Small:nk]' \
             pivot='key' type='nominal' /></datasource-dependencies>",
        );
        ["<pane>", "<pane id='1'", "<pane id='2'"]
            .into_iter()
            .fold(ws, |ws, pane| {
                with_card_encodings(
                    ws,
                    pane,
                    "<lod column='[federated.shop].[none:Calc_Big:nk]' />\
                     <lod column='[federated.shop].[none:Calc_Small:nk]' />",
                )
            })
    });
    assert_layers_list_once(&fixture, name, &["Sold On", "Big", "Small"]);
}

#[test]
fn layer_listing_guards_keep_an_older_refusal_for_line_and_shapes() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, |ws| {
        with_card_encodings(
            mixed_layer_marks(&raw_continuous_date(ws), "Line", "Shape"),
            "<pane id='2'",
            "<color column='[federated.shop].[none:Area:nk]' />",
        )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_listing_refused(
        &plan,
        name,
        "draws this measure on every layer, in an arrangement",
    );
}

#[test]
fn layer_listing_guards_keep_line_and_circles_over_date_truncation_listed_once() {
    let name = "Layers Two Measures Over Time";
    let fixture = with_grains_worksheet(name, |ws| mixed_layer_marks(ws, "Circle", "Line"));
    assert_layers_list_once(&fixture, name, &["Area", "Sold On (Start of Month)"]);
}

#[test]
fn layer_listing_guards_keep_area_and_line_over_raw_headers_listed_once() {
    let name = "Layer Copies";
    let fixture = with_grains_worksheet(name, |ws| {
        mixed_layer_marks(&header_without_continuous_dimension(ws), "Area", "Line")
    });
    assert_layers_list_once(&fixture, name, &["Area"]);
}

#[test]
fn layer_copies_repeated_axes_at_one_grain_share_rows_in_a_union() {
    let name = "Grains Date Padded";
    let fixture = with_grains_worksheet(name, |ws| {
        let start = ws.find("<pane id='1'").unwrap();
        let end = start + ws[start..].find("</pane>").unwrap() + "</pane>".len();
        let second = ws[start..end].replacen("<pane id='1'", "<pane id='2'", 1);
        let mut ws = ws.replace("<pane id='2'", "<pane id='3'");
        ws.insert_str(ws.find("<pane id='3'").unwrap(), &second);
        ws.replace(
            "<cols>([federated.shop].[avg:Amount:qk] +",
            "<cols>([federated.shop].[avg:Amount:qk] + [federated.shop].[avg:Amount:qk] +",
        )
    });
    let plain = plan_fixture(&fixture, "Grains.twb", None).plan;
    let union = query(&plain, name);
    assert_eq!(
        layer_copy_sets(union),
        [
            (&[3][..], vec!["Area"]),
            (&[1, 2][..], vec!["Area", "Sold On"])
        ]
    );
    let text = dax(&plain, name);
    for deviation in [Deviation::LayersListedPerLayer, Deviation::MergeLayerCopies] {
        let other = plan_fixture(&fixture, "Grains.twb", Some(deviation)).plan;
        assert_eq!(layer_copy_sets(query(&other, name)), layer_copy_sets(union));
        assert_eq!(dax(&other, name), text);
    }
}

fn without_all_card_encodings(worksheet: &str) -> String {
    let start = worksheet.find("<encodings>").unwrap();
    let end = start + worksheet[start..].find("</encodings>").unwrap() + "</encodings>".len();
    let mut worksheet = worksheet.to_owned();
    worksheet.replace_range(start..end, "");
    worksheet
}

#[test]
fn layer_copies_at_full_grain_exclude_the_empty_coarser_card() {
    let name = "Layers Both";
    let fixture = with_grains_worksheet(name, without_all_card_encodings);
    let plain = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert_eq!(
        layer_copy_sets(query(&plain, name)),
        [
            (&[1][..], vec!["Area", "Channel"]),
            (&[2][..], vec!["Area", "Channel"])
        ]
    );
    let text = dax(&plain, name);
    assert!(text.contains("\"@grain\", 1"), "{text}");
    assert!(text.contains("\"@grain\", 2"), "{text}");

    let merged = plan_fixture(&fixture, "Grains.twb", Some(Deviation::MergeLayerCopies)).plan;
    let one = query(&merged, name);
    assert_eq!(columns(&one.group_by), ["Area", "Channel"]);
    assert!(one.grains.is_empty());
    assert!(!dax(&merged, name).contains("@grain"));
}

#[test]
fn layer_copies_with_a_coarser_card_and_measure_names_block() {
    let name = "Layers Both";
    let fixture = with_grains_worksheet(name, |ws| {
        without_all_card_encodings(ws).replace(
            "</encodings>",
            "<text column='[federated.shop].[:Measure Names]' /></encodings>",
        )
    });
    let plan = plan_fixture(&fixture, "Grains.twb", None).plan;
    assert!(blocked(&plan).contains(&(name, vec!["measureNames", "layerCopies"])));
}

#[test]
fn a_trend_of_two_measures_one_layer_coloured_by_its_own_measure_is_listed_per_layer() {
    // A public workbook (six worksheets, G1 against Tableau): two different measures over a
    // continuous month, no header, an area and a circle coloured by its own measure, each month
    // listed once per layer. Layers that draw alike are listed once whatever their marks (two
    // public workbooks: a line and a circle, a line and an area, nothing on the cards but
    // tooltips), as "Layers Two Measures Trend Named Marks" and "Layers Two Measures Trend" are,
    // and so are Automatic layers one of which is coloured by a measure that is no layer's axis
    // (a third, seventeen worksheets), as "Layers Two Measures Trend Other Colour" is. Named
    // marks coloured by another measure have not been seen and block.
    let copies = query(grains(), "Layers Two Measures Trend Measure Colour");
    assert_eq!(copies.grains.len(), 2);
    let text = rfm_plan::dax::query(copies).unwrap();
    assert!(text.contains("\"@grain\", 1"), "{text}");
    assert!(text.contains("\"@grain\", 2"), "{text}");
    for name in [
        "Layers Two Measures Trend Named Marks",
        "Layers Two Measures Trend Other Colour",
        "Layers Two Measures Trend",
    ] {
        assert!(query(grains(), name).grains.is_empty(), "{name}");
    }
}

#[test]
fn merge_layer_copies_lists_each_mark_once() {
    let plan = plan_fixture(GRAINS, "Grains.twb", Some(Deviation::MergeLayerCopies)).plan;
    for name in ["Layer Copies", "Layers Two Measures Trend Measure Colour"] {
        let copies = query(&plan, name);
        assert!(copies.grains.is_empty(), "{name}");
        assert!(
            !rfm_plan::dax::query(copies).unwrap().contains("@grain"),
            "{name}"
        );
    }
}

#[test]
fn panes_at_view_grain_plans_one_grain() {
    let plan = plan_fixture(GRAINS, "Grains.twb", Some(Deviation::PanesAtViewGrain)).plan;
    let one = query(&plan, "Grains Date Padded");
    assert!(one.grains.is_empty());
    assert!(!rfm_plan::dax::query(one).unwrap().contains("UNION"));
}

#[test]
fn percent_of_total_across_grains_is_computed_per_grain() {
    let plan = query(grains(), "Grains Percent Of Total");
    assert!(plan.table_calcs.is_empty());
    assert_eq!(plan.grains.len(), 2);
    let fine = plan.grains.iter().find(|g| g.group_by.len() == 2).unwrap();
    assert!(fine.measures.iter().any(|m| m == "AVG(Amount)"));
    let coarse = plan.grains.iter().find(|g| g.group_by.len() == 1).unwrap();
    assert!(!coarse.measures.iter().any(|m| m == "AVG(Amount)"));
    assert_eq!(coarse.measures.len(), 1);
}

#[test]
fn measure_values_across_grains_list_each_member_at_the_grains_that_draw_it() {
    let plan = query(grains(), "Names Across Grains");
    let names: Vec<&str> = plan.result.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Area",
            "Channel",
            "AVG(Amount)",
            "Measure Names",
            "Measure Values",
            "@grain"
        ]
    );
    // Grain 1 (area) draws the average, grain 2 (area, channel) the members.
    let coarse = &plan.grains[0];
    assert_eq!(coarse.measures, ["AVG(Amount)"]);
    assert_eq!(plan.grains[1].measures.len(), 2);
    assert_eq!(plan.grains[1].measures[0], "SUM(Amount)");
    let text = dax(grains(), "Names Across Grains");
    assert!(text.contains("FILTER(__result, [@grain] IN {2})"));
    assert!(text.contains("FILTER(__result, [@grain] IN {1})"));
}

#[test]
fn measure_values_unpivot_the_members_in_the_filter_order() {
    let plan = query(shape(), "Measures Side By Side");
    let kinds: Vec<(&str, ScalarType)> = plan
        .result
        .iter()
        .map(|r| (r.name.as_str(), r.value_type))
        .collect();
    assert_eq!(
        kinds,
        [
            ("Area", ScalarType::String),
            ("Measure Names", ScalarType::String),
            ("Measure Values", ScalarType::Real),
        ]
    );
    let ResultSource::MeasureValues { members } = &plan.result[2].source else {
        panic!("not Measure Values: {:?}", plan.result[2].source);
    };
    let names: Vec<(&str, &str)> = members
        .iter()
        .map(|m| (m.name.as_str(), m.label.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("[federated.shop].[sum:Amount:qk]", "SUM(Amount)"),
            ("[federated.shop].[avg:Amount:qk]", "AVG(Amount)"),
        ]
    );
    let text = dax(shape(), "Measures Side By Side");
    assert!(text.contains("\"Measure Names\", \"[federated.shop].[sum:Amount:qk]\""));
    assert!(text.contains("ORDER BY [Area], [Measure Names]"));
}

const NAMED_MEASURES: &[&str] = &["Alpha", "Beta", "Gamma", "Low adjusted", "Low"];
const SAVED_MEASURES: &[&str] = &["Alpha", "Beta", "Gamma"];
const CONTROL_SHEET: &str = "Measure Control";
const OTHER_CONTROL_SHEET: &str = "Measure Control Copy";
const COUNT_MEMBER: &str =
    "[federated.x].[__tableau_internal_object_id__].[cnt:Orders_0A1B2C3D:qk]";

fn measure_ids(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| format!("[federated.x].[sum:{name}:qk]"))
        .collect()
}

fn measure_control_fixture(
    declared: &[&str],
    recorded: &[&str],
    saved: &[&str],
    manual: &[&str],
    object_count: bool,
    copy: bool,
) -> String {
    let columns: String = declared
        .iter()
        .map(|name| {
            format!("<column datatype='real' name='[{name}]' role='measure' type='quantitative' />")
        })
        .collect();
    let records: String = recorded
        .iter()
        .map(|name| {
            format!(
                "<metadata-record class='column'><remote-name>{name}</remote-name>\
         <local-name>[{name}]</local-name><parent-name>[Extract]</parent-name>\
         <local-type>real</local-type><aggregation>Sum</aggregation></metadata-record>"
            )
        })
        .collect();
    let saved: String = measure_ids(saved).iter().map(|member| format!(
        "<groupfilter function='member' level='[:Measure Names]' member='&quot;{member}&quot;' />"
    )).collect();
    let manual = if manual.is_empty() {
        String::new()
    } else {
        let buckets: String = measure_ids(manual)
            .iter()
            .map(|id| format!("<bucket>\"{id}\"</bucket>"))
            .collect();
        format!(
            "<manual-sort column='[federated.x].[:Measure Names]'><dictionary>{buckets}</dictionary></manual-sort>"
        )
    };
    let sheet = |name| {
        format!(
            "<worksheet name='{name}'><table><view>\
         <datasources><datasource caption='Shop' name='federated.x' /></datasources>\
         <filter class='categorical' column='[federated.x].[:Measure Names]'>\
         <groupfilter function='union' user:op='manual'>{saved}</groupfilter></filter>\
         {manual}<aggregation value='true' /></view><style /><panes><pane><view>\
         <breakdown value='auto' /></view><mark class='Bar' /></pane></panes>\
         <rows>[federated.x].[:Measure Names]</rows><cols>[federated.x].[Multiple Values]</cols>\
         </table></worksheet>"
        )
    };
    let zones = |name, id: u32, y| {
        format!(
            "<zone id='{id}' name='{name}' x='0' y='{y}' w='100000' h='40000' />\
         <zone id='{}' name='{name}' type-v2='filter' mode='checkdropdown' \
         param='[federated.x].[:Measure Names]' x='0' y='{}' w='100000' h='10000' />",
            id + 1,
            y + 40_000,
        )
    };
    let mut sheets = sheet(CONTROL_SHEET);
    let mut drawing = zones(CONTROL_SHEET, 2, 0);
    if copy {
        sheets.push_str(&sheet(OTHER_CONTROL_SHEET));
        drawing.push_str(&zones(OTHER_CONTROL_SHEET, 4, 50_000));
    }
    let hide_count = if object_count { "" } else { " hidden='true'" };
    format!(
        "<workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1' xmlns:user='http://www.tableausoftware.com/xml/user'>\
         <datasources><datasource name='federated.x' caption='Shop' inline='true' version='18.1'>\
         <connection class='federated'><relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />\
         <metadata-records>{records}</metadata-records></connection>\
         {columns}<column caption='Orders' datatype='table' name='[__tableau_internal_object_id__].[Orders_0A1B2C3D]' role='measure' type='quantitative'{hide_count} />\
         <extract count='-1' enabled='true' units='records'><connection class='hyper' dbname='Data/Extracts/x.hyper' schema='Extract' tablename='Extract'>\
         <relation name='Extract' table='[Extract].[Extract]' type='table' />\
         <metadata-records>{records}</metadata-records></connection></extract>\
         <object-graph><objects><object caption='Orders' id='Orders_0A1B2C3D'><properties context=''>\
         <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />\
         </properties></object></objects></object-graph></datasource></datasources>\
         <worksheets>{sheets}</worksheets><dashboards><dashboard name='Board'><style />\
         <zones><zone id='1' type-v2='layout-basic' x='0' y='0' w='100000' h='100000'>{drawing}\
         </zone></zones></dashboard></dashboards></workbook>"
    )
}

fn measure_control_model(xml: &str) -> (Workbook, SemanticModel, NameMap) {
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Measure Control.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let names = NameMap::synthetic(&workbook);
    (workbook, model, names)
}

fn measure_control_plan(
    model: &SemanticModel,
    names: &NameMap,
    deviation: Option<Deviation>,
) -> DataPlan {
    plan(
        model,
        names,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
    )
    .plan
}

fn ordinary_measure_control() -> (Workbook, SemanticModel, NameMap) {
    measure_control_model(&measure_control_fixture(
        NAMED_MEASURES,
        NAMED_MEASURES,
        SAVED_MEASURES,
        &[],
        false,
        false,
    ))
}

fn folded_members(query: &QueryPlan) -> &[rfm_ir::plan::MeasureValuesMember] {
    query
        .result
        .iter()
        .find_map(|r| match &r.source {
            ResultSource::MeasureValues { members } => Some(members.as_slice()),
            _ => None,
        })
        .unwrap()
}

fn check_refused_measure_control(model: &SemanticModel, names: &NameMap, key: &str) -> String {
    let mut unwired = model.clone();
    unwired
        .filters
        .iter_mut()
        .for_each(|f| f.drivers.control = false);
    let static_plan = measure_control_plan(&unwired, names, None);
    let refused = measure_control_plan(model, names, None);
    let sheet = sheet(&refused, CONTROL_SHEET);
    assert!(sheet.blockers.is_empty(), "{:?}", sheet.blockers);
    assert_eq!(
        dax(&refused, CONTROL_SHEET),
        dax(&static_plan, CONTROL_SHEET)
    );
    assert_eq!(
        refused.designs, static_plan.designs,
        "the trial left physical columns"
    );
    let [control] = sheet.controls.as_slice() else {
        panic!("no Measure Names control: {:?}", sheet.controls);
    };
    assert!(control.input.is_none() && control.measures.is_none() && control.query.is_none());
    let [blocker] = control.blockers.as_slice() else {
        panic!(
            "the control did not name one refusal: {:?}",
            control.blockers
        );
    };
    assert_eq!(blocker.construct, format!("domainMember:{key}"));
    blocker.message.clone()
}

#[test]
fn measure_names_control_computes_the_domain_but_keeps_exactly_the_saved_arms() {
    let (_, mut model, names) = ordinary_measure_control();
    let wired = measure_control_plan(&model, &names, None);
    model.filters[0].drivers.control = false;
    let static_plan = measure_control_plan(&model, &names, None);
    let q = query(&wired, CONTROL_SHEET);
    let mn = q.measure_names.as_ref().unwrap();
    let (input, predicate) = mn.wiring.input().unwrap();
    let expected = measure_ids(&["Alpha", "Beta", "Gamma", "Low", "Low adjusted"]);
    assert!(folded_members(q).iter().map(|m| &m.name).eq(&expected));
    let original = query(&static_plan, CONTROL_SHEET);
    assert_eq!(&folded_members(q)[..3], folded_members(original));
    assert_eq!(q.group_by, original.group_by);
    assert_eq!(q.row_existence, original.row_existence);
    let default = template::input(&wired.inputs, &input.id).unwrap();
    assert!(matches!(default, PlanInput::Filter { default, .. } if default == predicate));
    let control = &sheet(&wired, CONTROL_SHEET).controls[0];
    assert_eq!(control.measures.as_deref(), Some(mn.members.as_slice()));
    assert!(control.query.is_none() && control.module.is_none());
    insta::assert_snapshot!("measure_names_control_dax", dax(&wired, CONTROL_SHEET));
}

#[test]
fn measure_names_control_with_one_arm_keeps_the_filter_wrapper() {
    let one = &["Alpha"];
    let (_, model, names) =
        measure_control_model(&measure_control_fixture(one, one, one, &[], false, false));
    let plan = measure_control_plan(&model, &names, None);
    let text = dax(&plan, CONTROL_SHEET);
    assert!(text.contains("EVALUATE\n    FILTER(\n        SELECTCOLUMNS("));
    assert!(text.contains("        TRUE()\n    )\nORDER BY [Measure Names]"));
    assert!(!text.contains("UNION("));
}

#[test]
fn measure_names_control_renders_each_planned_choice_and_answers_empty_without_text() {
    let (_, mut model, names) = ordinary_measure_control();
    let saved = measure_control_plan(&model, &names, None);
    let worksheet = sheet(&saved, CONTROL_SHEET);
    let module = worksheet.module.as_ref().unwrap();
    let mn = worksheet
        .query
        .as_ref()
        .unwrap()
        .measure_names
        .as_ref()
        .unwrap();
    let input = &mn.wiring.input().unwrap().0.id;
    let state: State = [(input.clone(), FilterPredicate::Empty.into())]
        .into_iter()
        .collect();
    assert!(
        matches!(&module.variants[0], QueryVariant::Empty { when } if
        matches!(&when[0].tests[0], InputTest::IsEmpty { input: id, members, outcome: true } if id == input && *members == mn.member_ids()))
    );
    assert!(matches!(
        template::render(&saved.inputs, module, &state).unwrap(),
        Rendering::Empty
    ));
    let kept = measure_control_plan(&model, &names, Some(Deviation::NothingTickedKeepsLast));
    let kept_module = sheet(&kept, CONTROL_SHEET).module.as_ref().unwrap();
    assert!(matches!(
        &kept_module.variants[0],
        QueryVariant::Served { .. }
    ));
    assert!(
        kept_module
            .variants
            .iter()
            .all(|v| !matches!(v, QueryVariant::Empty { .. }))
    );
    assert!(
        matches!(template::render(&kept.inputs, kept_module, &state).unwrap(),
        Rendering::Query(text) if text == dax(&saved, CONTROL_SHEET))
    );
    let unfiltered = rfm_plan::dax::query_with(
        worksheet.query.as_ref().unwrap(),
        Some(Deviation::MeasureNamesUnfiltered),
    )
    .unwrap();
    assert_eq!(unfiltered.matches("\"Measure Values\",").count(), 5);
    assert!(!unfiltered.contains("EVALUATE\n    FILTER("));

    model.filters[0].saved = Some(model.filters[0].kind.clone());
    let mut texts = Vec::new();
    for pair in [["Low", "Alpha"], ["Beta", "Low adjusted"]] {
        let ids = measure_ids(&pair);
        model.filters[0].kind = FilterKind::Members {
            mode: MemberMode::Include,
            members: ids.iter().map(|id| format!("\"{id}\"")).collect(),
            ranges: Vec::new(),
        };
        let planned = measure_control_plan(&model, &names, None);
        let q = query(&planned, CONTROL_SHEET);
        let (template, values) = rfm_plan::dax::query_template(q).unwrap();
        let rendered = rfm_plan::dax::render(&template, &values).unwrap();
        let expected: Vec<_> = mn
            .member_ids()
            .into_iter()
            .filter(|id| ids.contains(id))
            .map(|id| format!("\"{id}\""))
            .collect();
        assert!(rendered.contains(&format!("[Measure Names] IN {{{}}}", expected.join(", "))));
        assert_eq!(rendered, rfm_plan::dax::query_with(q, None).unwrap());
        assert!(matches!(template::input(&planned.inputs, input),
            Some(PlanInput::Filter { default, .. }) if default == mn.wiring.input().unwrap().1));
        texts.push(rendered);
    }
    assert_ne!(texts[0], texts[1]);
}

#[test]
fn measure_names_control_follows_the_visual_sort_and_checks_unlisted_order() {
    let manual = &["Beta", "Gamma", "Alpha"];
    let (workbook, model, names) = measure_control_model(&measure_control_fixture(
        NAMED_MEASURES,
        NAMED_MEASURES,
        SAVED_MEASURES,
        manual,
        false,
        false,
    ));
    let plan = measure_control_plan(&model, &names, None);
    let q = query(&plan, CONTROL_SHEET);
    let drawn = model
        .measure_members(&model.worksheets[0], &workbook.worksheets[0].sorts)
        .unwrap();
    assert_ne!(
        drawn.members,
        model
            .measure_members(&model.worksheets[0], &[])
            .unwrap()
            .members
    );
    let all = folded_members(q);
    assert!(all.iter().take(3).map(|m| &m.instance).eq(&drawn.members));
    assert!(all.iter().map(|m| &m.name).eq(&measure_ids(&[
        "Beta",
        "Gamma",
        "Alpha",
        "Low adjusted",
        "Low"
    ])));
    assert!(q.measure_names.as_ref().unwrap().wiring.input().is_some());

    let (_, model, names) = measure_control_model(&measure_control_fixture(
        NAMED_MEASURES,
        NAMED_MEASURES,
        &["Beta", "Alpha", "Gamma"],
        &[],
        false,
        false,
    ));
    check_refused_measure_control(&model, &names, "order");

    let recorded = &["Alpha", "Beta", "Gamma", "Low", "Low adjusted"];
    let (_, model, names) = measure_control_model(&measure_control_fixture(
        NAMED_MEASURES,
        recorded,
        SAVED_MEASURES,
        manual,
        false,
        false,
    ));
    check_refused_measure_control(&model, &names, "unlistedOrder");

    let numeric = &NAMED_MEASURES[..4];
    let (_, model, names) = measure_control_model(&measure_control_fixture(
        numeric,
        numeric,
        SAVED_MEASURES,
        manual,
        true,
        false,
    ));
    check_refused_measure_control(&model, &names, "unlistedOrder");

    let (_, model, names) = measure_control_model(&measure_control_fixture(
        numeric,
        numeric,
        SAVED_MEASURES,
        numeric,
        true,
        false,
    ));
    let plan = measure_control_plan(&model, &names, None);
    let q = query(&plan, CONTROL_SHEET);
    assert_eq!(folded_members(q).last().unwrap().name, COUNT_MEMBER);
    assert!(q.measure_names.as_ref().unwrap().wiring.input().is_some());
}

#[test]
fn measure_names_control_refusals_do_not_change_the_static_query() {
    let xml = measure_control_fixture(
        NAMED_MEASURES,
        NAMED_MEASURES,
        SAVED_MEASURES,
        &[],
        false,
        false,
    );
    let carried = xml.replace("<mark class='Bar' />", "<mark class='Bar' /><encodings><color column='[federated.x].[sum:Alpha:qk]' /></encodings>");
    let (_, model, names) = measure_control_model(&carried);
    check_refused_measure_control(&model, &names, "layout");

    let (_, mut model, names) = measure_control_model(&xml);
    model.filters[0].group = Some("shared control".to_owned());
    check_refused_measure_control(&model, &names, "shared");

    let labels: Vec<String> = (0..28).map(|n| format!("Measure {n:02}")).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let (_, model, names) = measure_control_model(&measure_control_fixture(
        &labels,
        &labels,
        &labels[..3],
        &[],
        false,
        false,
    ));
    check_refused_measure_control(&model, &names, "bound");

    let (_, mut model, names) = measure_control_model(&xml);
    let id = FieldRef::parse(&measure_ids(&["Low"])[0]).unwrap().name;
    model
        .instances
        .iter_mut()
        .find(|i| i.name == id)
        .unwrap()
        .role = ViewRole::Dimension;
    let why = check_refused_measure_control(&model, &names, "arm");
    assert!(
        why.contains("[sum:Low:qk]") && why.contains("measureRole"),
        "{why}"
    );

    let text_source = xml.replace(
        "<local-name>[Low]</local-name><parent-name>[Extract]</parent-name><local-type>real",
        "<local-name>[Low]</local-name><parent-name>[Extract]</parent-name><local-type>string",
    );
    let (_, model, names) = measure_control_model(&text_source);
    check_refused_measure_control(&model, &names, "textSource");
}

#[test]
fn measure_names_control_and_nothing_ticked_use_the_same_driver_test() {
    let (_, original, names) = ordinary_measure_control();
    let mut empty = original.clone();
    let none = FilterKind::Members {
        mode: MemberMode::None,
        members: Vec::new(),
        ranges: Vec::new(),
    };
    let filter = &mut empty.filters[0];
    filter.saved = Some(std::mem::replace(&mut filter.kind, none.clone()));
    let plan = measure_control_plan(&empty, &names, None);
    assert_eq!(
        plan.worksheets[0].nothing.as_ref().unwrap().reason,
        NothingReason::NoMeasureTicked
    );
    for driver in [
        rfm_plan::Driver::Action,
        rfm_plan::Driver::Step,
        rfm_plan::Driver::Parameter,
    ] {
        let mut model = original.clone();
        let filter = &mut model.filters[0];
        filter.group = Some("the driver refuses first".to_owned());
        match driver {
            rfm_plan::Driver::Action => filter
                .drivers
                .actions
                .push(NodeId::parse("action:Board/f").unwrap()),
            rfm_plan::Driver::Step => {
                let id = NodeId::root(SCENARIO_FILTER, "Test");
                let old = std::mem::replace(&mut filter.id, id.clone());
                for ws in &mut model.worksheets {
                    for f in &mut ws.filters {
                        if *f == old {
                            *f = id.clone();
                        }
                    }
                    for usage in &mut ws.usages {
                        if let Place::Filter { filter } = &mut usage.place
                            && *filter == old
                        {
                            *filter = id.clone();
                        }
                    }
                }
            }
            rfm_plan::Driver::Parameter => filter
                .drivers
                .parameters
                .push(NodeId::parse("field:Parameters/p").unwrap()),
        }
        assert_eq!(
            rfm_plan::measure_names_driver(&model.filters[0]),
            Some(driver)
        );
        check_refused_measure_control(&model, &names, "driven");
        let filter = &mut model.filters[0];
        filter.saved = Some(std::mem::replace(&mut filter.kind, none.clone()));
        assert!(
            measure_control_plan(&model, &names, None).worksheets[0]
                .nothing
                .is_none()
        );
    }
    let mut action = original.filters[0].clone();
    action.id = NodeId::root(ACTION_FILTER, "Test");
    assert_eq!(
        rfm_plan::measure_names_driver(&action),
        Some(rfm_plan::Driver::Action)
    );
}

#[test]
fn measure_names_control_prevents_fusion_only_when_wired() {
    let (_, mut model, names) = measure_control_model(&measure_control_fixture(
        NAMED_MEASURES,
        NAMED_MEASURES,
        SAVED_MEASURES,
        &[],
        false,
        true,
    ));
    let wired = measure_control_plan(&model, &names, None);
    assert_eq!(dax(&wired, CONTROL_SHEET), dax(&wired, OTHER_CONTROL_SHEET));
    assert_ne!(
        sheet(&wired, CONTROL_SHEET).controls[0].input,
        sheet(&wired, OTHER_CONTROL_SHEET).controls[0].input
    );
    assert!(wired.fused.is_empty());
    for filter in &mut model.filters {
        filter.group = Some("shared control".to_owned());
    }
    let refused = measure_control_plan(&model, &names, None);
    assert_eq!(
        dax(&refused, CONTROL_SHEET),
        dax(&refused, OTHER_CONTROL_SHEET)
    );
    assert_eq!(refused.fused.len(), 1);
    assert_eq!(refused.fused[0].members.len(), 2);
}

#[test]
fn the_count_of_rows_counts_a_value_no_row_lacks() {
    let plan = query(shape(), "Row Count");
    let count = plan
        .result
        .iter()
        .find(|r| r.name == "COUNT(Orders)")
        .unwrap();
    assert_eq!(count.value_type, ScalarType::Integer);
    assert!(dax(shape(), "Row Count").contains("COALESCE(COUNTA("));
}

#[test]
fn plans_and_queries_are_stable() {
    let mut queries = String::new();
    for (label, plan) in [("calcs", calcs()), ("shape", shape()), ("grains", grains())] {
        for ws in &plan.worksheets {
            if let Some(q) = &ws.query {
                let _ = writeln!(
                    queries,
                    "-- {label}: {}\n{}",
                    ws.name,
                    rfm_plan::dax::query(q).unwrap()
                );
            }
        }
    }
    insta::assert_json_snapshot!("view_table_calcs_plan", calcs());
    insta::assert_json_snapshot!("view_shape_plan", shape());
    insta::assert_json_snapshot!("view_grains_plan", grains());
    insta::assert_snapshot!("view_dax", queries);
    let mut queries = String::new();
    for ws in &layers().worksheets {
        if let Some(q) = &ws.query {
            let _ = writeln!(
                queries,
                "-- {}\n{}",
                ws.name,
                rfm_plan::dax::query(q).unwrap()
            );
        }
    }
    insta::assert_json_snapshot!("view_measure_layers_plan", layers());
    insta::assert_snapshot!("view_measure_layers_dax", queries);
    let mut queries = String::new();
    for ws in &shared().worksheets {
        if let Some(q) = &ws.query {
            let _ = writeln!(
                queries,
                "-- {}\n{}",
                ws.name,
                rfm_plan::dax::query(q).unwrap()
            );
        }
    }
    insta::assert_json_snapshot!("view_shared_columns_plan", shared());
    insta::assert_snapshot!("view_shared_columns_dax", queries);
    let filtered = calc_filters();
    let mut queries = String::new();
    for ws in &filtered.worksheets {
        if let Some(q) = &ws.query {
            let _ = writeln!(
                queries,
                "-- {}\n{}",
                ws.name,
                rfm_plan::dax::query(q).unwrap()
            );
        }
    }
    insta::assert_json_snapshot!("view_calc_filters_plan", filtered);
    insta::assert_snapshot!("view_calc_filters_dax", queries);
}

#[test]
fn a_table_calculation_filter_keeps_the_marks_that_pass_with_the_values_computed_over_all() {
    let plan = calc_filters();
    let q = query(plan, "Index Kept");
    assert_eq!(q.table_calc_filters.len(), 1);
    let f = &q.table_calc_filters[0];
    assert_eq!(f.calc, "Row At");
    assert_eq!(
        f.predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Boolean { value: true }]
        }
    );
    // The calculations filtered on are not columns of the result: Tableau's summary data
    // lists only the marks' fields.
    let names: Vec<&str> = q.result.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Sold On (Year)", "SUM(Amount)"]);
    // The index the comparison reads is a hidden step of the same calculation.
    assert_eq!(
        calc(plan, "Index Kept", "Row At (step 1)").function,
        TableCalcFunction::Index
    );
    // The filter runs after the last layer of calculations, so a kept mark keeps its index
    // among all marks.
    let text = dax(plan, "Index Kept");
    let kept = text.find("VAR __kept").unwrap();
    assert!(text.find("VAR __calc2").unwrap() < kept, "{text}");
    assert!(text.contains("FILTER(\n            __calc2,"), "{text}");
    assert!(text.contains("SELECTCOLUMNS(\n        __kept,"), "{text}");
    // The parameter the filter compares with is read at the filter, as a literal.
    let ws = sheet(plan, "Index Kept");
    let uses: Vec<&ParameterSite> = ws
        .parameters
        .iter()
        .flat_map(|p| &p.uses)
        .map(|u| &u.site)
        .collect();
    assert!(
        uses.iter()
            .any(|s| matches!(s, ParameterSite::Filter { filter } if filter.as_ref() == f.filter.as_ref())),
        "{uses:?}"
    );
    assert!(
        ws.parameters
            .iter()
            .all(|p| p.effect == ParameterEffectKind::Literal)
    );

    // A range over a hidden index, a shown running sum and percent of total.
    let range = &query(plan, "Index Range").table_calc_filters[0];
    assert_eq!(range.calc, "Row");
    assert!(matches!(range.predicate, FilterPredicate::Range { .. }));
    let running = query(plan, "Running Sum Filtered");
    assert_eq!(
        running.table_calc_filters[0].calc,
        "Running Sum of SUM(Amount)"
    );
    assert!(
        running
            .result
            .iter()
            .any(|c| c.name == "Running Sum of SUM(Amount)")
    );
    // Percent of total is a measure of the grouped result, filtered after it.
    let share = query(plan, "Share Filtered");
    assert_eq!(share.table_calc_filters[0].calc, "% of Total SUM(Amount)");
    assert!(dax(plan, "Share Filtered").contains("FILTER(\n            __result,"));
}

#[test]
fn hidden_members_drop_marks_after_every_value_is_computed_with_them() {
    let plan = calc_filters();
    // A dimension filter would remove North's rows before the total, and the shares of the
    // members left would add up to 100%; hidden, North still counts in the total.
    let share = query(plan, "Share Hiding");
    assert!(share.filters.is_empty(), "{:?}", share.filters);
    let [hidden] = share.table_calc_filters.as_slice() else {
        panic!("one filter at stage 8: {:?}", share.table_calc_filters);
    };
    let expected = TableCalcFilter {
        filter: hidden.filter.clone(),
        calc: "Area".to_owned(),
        column: Some(ColumnRef {
            table: "Shop".to_owned(),
            column: "Area".to_owned(),
        }),
        predicate: FilterPredicate::NotIn {
            ranges: Vec::new(),
            values: vec![Literal::String {
                value: "North".to_owned(),
            }],
        },
        interactive: false,
        origin: FilterOrigin::Workbook,
    };
    assert_eq!(*hidden, expected);
    let text = dax(plan, "Share Hiding");
    assert!(!text.contains("TREATAS"), "{text}");
    assert!(
        text.contains(
            "FILTER(\n            __result,\n            (NOT 'Shop'[Area] IN {\"North\"})"
        ),
        "{text}"
    );
    // Without a table calculation the marks are the same as a dimension filter's, at stage 8.
    let sum = query(plan, "Sum Hiding");
    assert!(sum.filters.is_empty(), "{:?}", sum.filters);
    assert_eq!(sum.table_calc_filters.len(), 1);
    assert_eq!(sum.table_calc_filters[0].column, expected.column);
    // A card on the field is the card of its categorical filter: the viewer changes that one,
    // and the hidden members stay a literal list at stage 8.
    let carded = query(plan, "Carded Hiding");
    assert_eq!(carded.filters.len(), 1, "{:?}", carded.filters);
    assert_eq!(carded.filters[0].origin, FilterOrigin::Control);
    let [hidden] = carded.table_calc_filters.as_slice() else {
        panic!("one filter at stage 8: {:?}", carded.table_calc_filters);
    };
    assert_eq!(hidden.origin, FilterOrigin::Workbook);
    assert_eq!(hidden.predicate, expected.predicate);
    // A parameter the hidden field reads moves rows between members; the list stays literal.
    let place = query(plan, "Place Hiding");
    let [hidden] = place.table_calc_filters.as_slice() else {
        panic!("one filter at stage 8: {:?}", place.table_calc_filters);
    };
    assert_eq!(hidden.predicate, expected.predicate);
    assert_eq!(hidden.column.as_ref(), place.group_by.first());
}

#[test]
fn a_boolean_table_calculation_s_null_matches_neither_true_nor_false() {
    let plan = calc_filters();
    // `LOOKUP(SUM(x), -1) < SUM(x)` is null on the first mark; DAX would read blank as zero
    // and call it true, so the filter reads the null from the operands.
    let unknown = "NOT((ISBLANK([@t1]) || ISBLANK([@m2])))";
    let kept = dax(plan, "Change Kept");
    assert!(kept.contains(&format!("(({unknown} && [@t2]))")), "{kept}");
    // Excluding false keeps the null mark.
    let not_shrunk = dax(plan, "Change Not Shrunk");
    assert!(
        not_shrunk.contains(&format!("(NOT(({unknown} && NOT([@t2]))))")),
        "{not_shrunk}"
    );
}

#[test]
fn a_boolean_table_calculation_shown_is_null_where_an_operand_is() {
    // Shown as a column, the comparison is held as one value: a table of the boolean, empty
    // when either operand is blank, which reads as blank. A plain comparison would call the
    // first mark of the lookup true or false.
    let shown = dax(calc_filters(), "Change Shown");
    assert!(
        shown.contains("RETURN FILTER({__b1}, NOT(__u2))"),
        "{shown}"
    );
    assert!(
        shown.contains("(ISBLANK([@t1]) || ISBLANK([@m2]))"),
        "{shown}"
    );
    assert!(!shown.contains("\"@t2\", ([@t1] < [@m2])"), "{shown}");
}

#[test]
fn a_lookup_of_a_boolean_blocks_by_type() {
    // MAXX over the neighbour refuses a true-or-false value; the planner must not emit it.
    let ws = sheet(calc_filters(), "Change Looked Up");
    assert!(ws.query.is_none(), "{:?}", ws.query);
    assert!(
        ws.blockers
            .iter()
            .any(|b| b.construct == "function:LOOKUP" && b.code == rfm_plan::codes::TYPE_MISMATCH),
        "{:?}",
        ws.blockers
    );
}

#[test]
fn the_table_calculation_filters_that_are_not_reproduced_block() {
    assert_eq!(
        blocked(calc_filters()),
        vec![
            // MAXX over the neighbour refuses a true-or-false value.
            ("Change Looked Up", vec!["function:LOOKUP"]),
            // Which grain a filter on a table calculation applies to is not established.
            ("Grains Index Kept", vec!["paneGrains"]),
            ("Index Kept By Area", vec!["tableCalcTextOrder:undeclared"]),
        ]
    );
}

#[test]
fn a_position_over_a_completed_domain_is_checked_at_query_time() {
    // Tableau completes Year × Channel before INDEX; the query has no empty cells, so it
    // refuses unless every combination of their members already has its row.
    let plan = calc_filters();
    let name = "Index In Grid";
    let w = sheet(plan, name);
    assert!(
        w.guards
            .iter()
            .any(|g| g.kind == GuardKind::DomainCompletion),
        "{:?}",
        w.guards
    );
    let [calc] = query(plan, name).table_calcs.as_slice() else {
        panic!("one table calculation");
    };
    assert_eq!(columns(&calc.completed), ["Sold On (Year)", "Channel"]);
    let text = dax(plan, name);
    assert!(text.contains("VAR __completed"), "{text}");
    assert!(
        text.contains("COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@v1\""),
        "{text}"
    );
}

#[test]
fn a_position_partitioned_by_a_marks_card_dimension_on_circles_is_not_completed() {
    // A public INDEX down nested dimensions, partitioned by a colour on circles, passes G1
    // with no added marks; only stacking marks were seen padded, and they block by their marks.
    let plan = calc_filters();
    for (name, order) in [
        ("Index By Color", vec!["Sold On (Year)"]),
        (
            "Index By Color Over Months",
            vec!["Sold On (Year)", "Sold On (Month)"],
        ),
    ] {
        let q = query(plan, name);
        let [calc] = q.table_calcs.as_slice() else {
            panic!("{name}: one table calculation: {:?}", q.table_calcs);
        };
        assert_eq!(calc.function, TableCalcFunction::Index, "{name}");
        assert_eq!(columns(&calc.order_by), order, "{name}");
        assert_eq!(columns(&calc.partition_by), ["Channel"], "{name}");
    }
}

#[test]
fn table_calc_filter_ignored_keeps_every_mark() {
    let plan = plan_fixture(
        CALC_FILTERS,
        "CalcFilters.twb",
        Some(Deviation::TableCalcFilterIgnored),
    )
    .plan;
    let q = query(&plan, "Index Kept");
    assert!(q.table_calc_filters.is_empty());
    assert!(!dax(&plan, "Index Kept").contains("__kept"));
}

#[test]
fn a_fixed_date_part_range_is_guarded_and_any_other_range_blocks() {
    let plan = plan_fixture(FULL_RANGE, "FullRange.twb", None).plan;
    let month = query(&plan, "Month Range");
    assert_eq!(month.full_ranges.len(), 1);
    assert_eq!(month.full_ranges[0].column.column, "Sold On (Month)");
    assert_eq!(
        (month.full_ranges[0].first, month.full_ranges[0].last),
        (1, 12)
    );
    // The query refuses unless every month is present: it never pads, and never returns rows
    // the range would have added to.
    let text = dax(&plan, "Month Range");
    assert!(text.contains("[@v] >= 1 && [@v] <= 12)) = 12"), "{text}");
    assert!(text.contains("IF(__complete, TRUE(), ERROR("), "{text}");
    assert!(
        text.contains("SELECTCOLUMNS(\n        __guarded,"),
        "{text}"
    );
    // The plan names the guard, and its message is the error the query raises.
    let guards = &sheet(&plan, "Month Range").guards;
    assert_eq!(
        guards
            .iter()
            .map(|g| (g.kind, g.subject.as_str()))
            .collect::<Vec<_>>(),
        [(GuardKind::FullRange, "Shop[Sold On (Month)]")]
    );
    assert!(
        text.contains(&format!("ERROR(\"{}\")", guards[0].message)),
        "{text}"
    );
    // Crossed with another dimension, every combination must be present too.
    let crossed = dax(&plan, "Month By Area");
    assert!(
        crossed.contains("COUNTROWS(__result) = COUNTROWS(DISTINCT("),
        "{crossed}"
    );
    assert_eq!(
        crossed.matches("* COUNTROWS(DISTINCT(").count(),
        1,
        "{crossed}"
    );
    // A year's range and a text dimension's depend on the data: they block.
    let mut blocked = blocked(&plan);
    blocked.sort();
    assert_eq!(
        blocked,
        [
            ("Area Range", vec!["showFullRange"]),
            ("Year Range", vec!["showFullRange"])
        ]
    );
    // The deliberate violation moves the range one member up, so a complete month range fails
    // the guard.
    let shifted = plan_fixture(
        FULL_RANGE,
        "FullRange.twb",
        Some(Deviation::FullRangeShifted),
    )
    .plan;
    let range = &query(&shifted, "Month Range").full_ranges[0];
    assert_eq!((range.first, range.last), (2, 13));
    insta::assert_snapshot!("view_full_range_dax", crossed);
}

#[test]
fn a_custom_sort_by_a_measure_at_the_mark_orders_the_addressing_and_refuses_ties() {
    let index = calc(calcs(), "Sorted Addressing", "Index");
    let sort = index.sort.as_ref().expect("a custom sort");
    assert!(sort.descending);
    assert_eq!(columns(&index.order_by), [YEAR]);
    // The measure sorted by is a hidden measure of the grouped result, not a result column.
    let q = query(calcs(), "Sorted Addressing");
    assert!(q.measures.iter().any(|m| m.name == sort.measure));
    assert!(q.result.iter().all(|c| c.name != sort.measure));
    let text = dax(calcs(), "Sorted Addressing");
    assert!(
        text.contains("ROWNUMBER(__result, ORDERBY([@m1], DESC, 'Shop'[Sold On (Year)], ASC))"),
        "{text}"
    );
    // Ties and nulls would be ordered by Tableau's tie-breaking, which is not established: the
    // query refuses them.
    assert!(text.contains("VAR __sortable1"), "{text}");
    assert!(
        text.contains(
            "COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@v\", [@m1]))) = COUNTROWS(__result)"
        ),
        "{text}"
    );
    // An index at a row whose sort value is unique is the same however other ties break, so a
    // returned row is refused only when its own value ties or a value is null.
    assert!(
        text.contains(
            "IF(IF(__sortable1, TRUE(), __sortableBlankFree1 && (VAR __v = [@m1] RETURN \
             COUNTROWS(FILTER(__result, [@m1] = __v)) = 1)), TRUE(), ERROR("
        ),
        "{text}"
    );
    let guards = &sheet(calcs(), "Sorted Addressing").guards;
    assert_eq!(
        guards
            .iter()
            .map(|g| (g.kind, g.subject.as_str()))
            .collect::<Vec<_>>(),
        [(GuardKind::CalcSortTies, index.name.as_str())]
    );
    assert!(
        text.contains(&format!("ERROR(\"{}\")", guards[0].message)),
        "{text}"
    );
    // A query without a guard lists none.
    assert!(sheet(calcs(), "Index Down").guards.is_empty());
    // With the order decided by the measure, the addressing's text only breaks ties, which
    // are refused, so a sorted text addressing plans.
    assert!(calc(calcs(), "Sorted Text", "Index").sort.is_some());
    // The deliberate violation reverses the sort.
    let reversed = deviated(Deviation::TableCalcReversed);
    assert!(
        !calc(&reversed, "Sorted Addressing", "Index")
            .sort
            .as_ref()
            .expect("a custom sort")
            .descending
    );
}

#[test]
fn a_view_sort_by_a_measure_orders_a_calculation_addressing_the_whole_grain() {
    let planning = plan_fixture(SORTS, "Sorts.twb", None);
    let plan = &planning.plan;
    for (sheet, descending) in [("Top By Computed Sort", true), ("Top By Shelf Sort", false)] {
        let index = calc(plan, sheet, "Index");
        let sort = index.sort.as_ref().expect("the view's sort");
        assert_eq!(sort.descending, descending, "{sheet}");
        assert_eq!(columns(&index.order_by), ["Area"], "{sheet}");
        assert!(index.partition_by.is_empty(), "{sheet}");
        // The measure sorted by is the one on the view; ties and nulls are refused.
        let text = dax(plan, sheet);
        assert!(text.contains("VAR __sortable1"), "{text}");
    }
    // The sort does not lift the separate check of the completed domain.
    let reasons: Vec<(&str, Vec<&str>)> = plan
        .worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            (
                w.name.as_str(),
                w.blockers.iter().map(|b| b.message.as_str()).collect(),
            )
        })
        .collect();
    let has = |sheet: &str, text: &str| {
        reasons
            .iter()
            .any(|(n, m)| *n == sheet && m.iter().any(|m| m.contains(text)))
    };
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(has("Sorted One Of Two", "one of several"), "{reasons:?}");
    assert!(
        sheet(plan, "Sorted Within Channel")
            .guards
            .iter()
            .any(|g| g.kind == GuardKind::DomainCompletion)
    );
}

fn change_sort_sheet(xml: &str, name: &str, change: impl FnOnce(&str) -> String) -> String {
    let start = xml.find(&format!("<worksheet name='{name}'>")).unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    format!(
        "{}{}{}",
        &xml[..start],
        change(&xml[start..end]),
        &xml[end..]
    )
}

fn sort_with_constant_detail(name: &str) -> String {
    let definition = "<column caption='Marker' datatype='integer' name='[Marker]' role='dimension' type='ordinal'><calculation class='tableau' formula='1' /></column>";
    let xml = SORTS.replacen(
        "<extract count='-1'",
        &format!("{definition}<extract count='-1'"),
        1,
    );
    change_sort_sheet(&xml, name, |s| {
        s.replace("<column-instance column='[Area]'", &format!(
            "{definition}<column-instance column='[Marker]' derivation='None' name='[none:Marker:ok]' pivot='key' type='ordinal' /><column-instance column='[Area]'"
        )).replace("</encodings>", "<detail column='[federated.shop].[none:Marker:ok]' /></encodings>")
    })
}

#[test]
fn a_constant_marks_dimension_keeps_a_field_sort_at_the_mark() {
    let name = "Top By Computed Sort";
    let planning = plan_fixture(&sort_with_constant_detail(name), "Sorts.twb", None);
    let q = query(&planning.plan, name);
    let index = calc(&planning.plan, name, "Index");
    let sort_key = &index.sort.as_ref().unwrap().measure;
    assert!(
        q.measures.iter().any(|m| &m.name == sort_key
            && matches!(m.expr.node, rfm_ir::plan::ExprNode::Aggregate { .. }))
    );
    let [partition] = index.partition_by.as_slice() else {
        panic!("the constant Detail must stay in the partition");
    };
    let partition = rfm_plan::dax::column_ref(partition);
    let text = dax(&planning.plan, name);
    assert!(
        text.contains(&format!("PARTITIONBY({partition})")),
        "{text}"
    );
    assert!(
        text.contains(&format!("FILTER(__result, {partition} == __p0)")),
        "{text}"
    );
}

#[test]
fn a_constant_partition_dimension_does_not_hide_a_completed_domain() {
    let name = "Top By Computed Sort";
    let fixture = |header: bool, constant: bool| {
        let xml = sort_with_constant_detail(name);
        change_sort_sheet(&xml, name, |s| {
            let mut s = s
                .replace("<mark class='Bar' />", "<mark class='Circle' />")
                .replace("<rows>[federated.shop].[none:Area:nk]</rows>", "<rows />")
                .replace(
                    "<detail column='[federated.shop].[none:Marker:ok]' />",
                    if constant {
                        "<color column='[federated.shop].[none:Marker:ok]' />"
                    } else {
                        ""
                    },
                )
                .replace(
                    "</encodings>",
                    "<detail column='[federated.shop].[none:Area:nk]' /></encodings>",
                );
            if header {
                s = s.replace(
                    "<cols>[federated.shop].[sum:Amount:qk]</cols>",
                    "<cols>([federated.shop].[none:Channel:nk] / [federated.shop].[sum:Amount:qk])</cols>",
                );
            }
            s
        })
    };
    let checked = |w: &WorksheetPlan| {
        w.guards
            .iter()
            .any(|g| g.kind == GuardKind::DomainCompletion)
    };
    for constant in [true, false] {
        let plan = plan_fixture(&fixture(true, constant), "Sorts.twb", None).plan;
        let w = sheet(&plan, name);
        assert!(w.query.is_some(), "constant = {constant}: {:?}", w.blockers);
        assert!(checked(w), "constant = {constant}");
        assert_eq!(
            columns(&calc(&plan, name, "Index").completed),
            ["Area", "Channel"],
            "constant = {constant}"
        );
    }

    let plan = plan_fixture(&fixture(false, true), "Sorts.twb", None).plan;
    let w = sheet(&plan, name);
    assert!(w.query.is_some(), "{:?}", w.blockers);
    assert!(!checked(w));
}

const NESTED_ROWS: &str =
    "<rows>([federated.shop].[none:Channel:nk] / [federated.shop].[none:Area:nk])</rows>";
const NESTED_SHEET: &str = "Sorted Within Channel";
const NESTED_CALC: &str = "Running Sales";

fn nested_sort_fixture() -> String {
    // A running sum needs the order, but not the padded positions that INDEX needs.
    let definition = "<column caption='Running Sales' datatype='real' name='[Calc_Running_Sales]' role='measure' type='quantitative'><calculation class='tableau' formula='RUNNING_SUM(SUM([Amount]))' /></column>";
    let xml = sort_with_constant_detail(NESTED_SHEET).replacen(
        "<extract count='-1'",
        &format!("{definition}<extract count='-1'"),
        1,
    );
    change_sort_sheet(&xml, NESTED_SHEET, |s| {
        s.replace(NESTED_ROWS, "<rows>([federated.shop].[usr:Calc_Index:qk] / ([federated.shop].[none:Channel:nk] / [federated.shop].[none:Area:nk]))</rows>")
            .replace("Calc_Index", "Calc_Running_Sales")
            .replace("caption='Index' datatype='integer'", "caption='Running Sales' datatype='real'")
            .replace("INDEX()", "RUNNING_SUM(SUM([Amount]))")
    })
}

fn sort_refused(plan: &DataPlan, name: &str, reason: &str) {
    let w = sheet(plan, name);
    assert!(w.query.is_none(), "{name}");
    assert!(
        w.blockers
            .iter()
            .any(|b| b.construct == "tableCalcSort" && b.message.contains(reason)),
        "{:?}",
        w.blockers
    );
}

#[test]
fn a_nested_shelf_sort_uses_the_mark_inside_its_outer_headers() {
    let xml = nested_sort_fixture();
    let planning = plan_fixture(&xml, "Sorts.twb", None);
    let q = query(&planning.plan, NESTED_SHEET);
    let running = calc(&planning.plan, NESTED_SHEET, NESTED_CALC);
    let sort = running.sort.as_ref().unwrap();
    assert!(sort.descending);
    assert!(q.measures.iter().any(|m| m.name == sort.measure
        && matches!(m.expr.node, rfm_ir::plan::ExprNode::Aggregate { .. })));
    assert!(columns(&running.partition_by).contains(&"Channel"));
    let text = dax(&planning.plan, NESTED_SHEET);
    assert!(text.contains("'Shop'[Channel] == __p"), "{text}");
    assert!(
        text.contains("ISEMPTY(FILTER(__part, ISBLANK([@m"),
        "{text}"
    );
    let crossed = change_sort_sheet(&xml, NESTED_SHEET, |s| {
        s.replace(
            " / ([federated.shop].[none:Channel:nk] / [federated.shop].[none:Area:nk]))",
            " / [federated.shop].[none:Area:nk])",
        )
        .replace(
            "<cols>[federated.shop].[sum:Amount:qk]</cols>",
            "<cols>([federated.shop].[none:Channel:nk] / [federated.shop].[sum:Amount:qk])</cols>",
        )
    });
    sort_refused(
        &plan_fixture(&crossed, "Sorts.twb", None).plan,
        NESTED_SHEET,
        "within partitions",
    );
}

#[test]
fn a_field_sort_excludes_partitions_but_not_early_filters() {
    let xml = change_sort_sheet(&nested_sort_fixture(), NESTED_SHEET, |s| {
        let first = s.find("<shelf-sorts>").unwrap();
        let end = s.find("</shelf-sorts>").unwrap() + "</shelf-sorts>".len();
        format!(
            "{}{}{}",
            &s[..first],
            r#"<computed-sort column='[federated.shop].[none:Area:nk]' direction='DESC' using='[federated.shop].[sum:Amount:qk]' />
          <filter class='categorical' column='[federated.shop].[none:Channel:nk]'>
            <groupfilter function='member' level='[none:Channel:nk]' member='&quot;Mail&quot;' />
          </filter>
          <filter class='categorical' column='[federated.shop].[none:Channel:nk]' kind='hide'>
            <groupfilter function='except'>
              <groupfilter function='level-members' level='[none:Channel:nk]' />
              <groupfilter function='member' level='[none:Channel:nk]' member='&quot;Phone&quot;' />
            </groupfilter>
          </filter>"#,
            &s[end..]
        )
    });
    let planning = plan_fixture(&xml, "Sorts.twb", None);
    let q = query(&planning.plan, NESTED_SHEET);
    let running = calc(&planning.plan, NESTED_SHEET, NESTED_CALC);
    let sort_key = &running.sort.as_ref().unwrap().measure;
    let key = q.measures.iter().find(|m| &m.name == sort_key).unwrap();
    let rfm_ir::plan::ExprNode::Aggregate { arg, .. } = &key.expr.node else {
        panic!("sort key must be an aggregate: {key:?}");
    };
    let rfm_ir::plan::ExprNode::Lod { name } = &arg.node else {
        panic!("sort key is not an EXCLUDE: {key:?}");
    };
    let lod = q.lods.iter().find(|l| &l.name == name).unwrap();
    assert_eq!(lod.kind, rfm_ir::calc::LodKind::Exclude);
    let LodRealization::Query {
        remove, reapply, ..
    } = &lod.realization
    else {
        panic!("sort key must be at query time");
    };
    assert!(columns(remove).contains(&"Channel"));
    assert!(!columns(remove).contains(&"Area"));
    assert_eq!(reapply, &[q.filters[0].filter.clone()]);
    assert_eq!(q.table_calc_filters.len(), 1);
    let text = dax(&planning.plan, NESTED_SHEET);
    assert!(text.contains("REMOVEFILTERS("), "{text}");
    assert!(text.contains("VAR __kept"), "{text}");
    let broken = plan_fixture(&xml, "Sorts.twb", Some(Deviation::ComputedSortAtMark)).plan;
    assert_ne!(dax(&broken, NESTED_SHEET), text);
    let q = query(&broken, NESTED_SHEET);
    let running = calc(&broken, NESTED_SHEET, NESTED_CALC);
    let sort_key = &running.sort.as_ref().unwrap().measure;
    let key = q.measures.iter().find(|m| &m.name == sort_key).unwrap();
    assert!(matches!(
        &key.expr.node,
        rfm_ir::plan::ExprNode::Aggregate { arg, .. }
            if matches!(arg.node, rfm_ir::plan::ExprNode::Column { .. })
    ));
}

const MANUAL_SHEET: &str = "Manual Order";

fn derived_manual_sort(default: bool, view_sort: &str, default_sort: &str) -> String {
    let definition = "<column caption='Cohort' datatype='string' name='[Cohort]' role='dimension' type='nominal'><calculation class='tableau' formula='IF [Amount] = {MAX([Amount])} THEN &quot;RECENT&quot; ELSEIF [Amount] &lt; 0 THEN &quot;EARLIER&quot; ELSE &quot;OTHER&quot; END' /></column>";
    let lookup = "<column caption='Prior' datatype='real' name='[Calc_Prior]' role='measure' type='quantitative'><calculation class='tableau' formula='LOOKUP(ZN(SUM([Amount])), -1)' /></column>";
    let xml = SORTS.replacen(
        "<extract count='-1'",
        &format!("{definition}{lookup}{default_sort}<extract count='-1'"),
        1,
    );
    change_sort_sheet(&xml, MANUAL_SHEET, |s| {
        let start = s.find("<manual-sort").unwrap();
        let end = s.find("</manual-sort>").unwrap() + "</manual-sort>".len();
        let view_sort = if default {
            view_sort
        } else {
            "<manual-sort column='[federated.shop].[none:Cohort:nk]' direction='ASC'><dictionary><bucket>&quot;EARLIER&quot;</bucket><bucket>&quot;RECENT&quot;</bucket><bucket>&quot;OTHER&quot;</bucket></dictionary></manual-sort>"
        };
        let hide = r#"<filter class='categorical' column='[federated.shop].[none:Cohort:nk]' kind='hide'>
            <groupfilter function='except'>
              <groupfilter function='level-members' level='[none:Cohort:nk]' />
              <groupfilter function='member' level='[none:Cohort:nk]' member='&quot;EARLIER&quot;' />
            </groupfilter>
          </filter>"#;
        format!("{}{}{}{}", &s[..start], view_sort, hide, &s[end..])
            .replace("[none:Area:nk]", "[none:Cohort:nk]")
            .replace(
                "<column-instance column='[Area]'",
                &format!("{definition}<column-instance column='[Cohort]'"),
            )
            .replace(
                "caption='Index' datatype='integer'",
                "caption='Prior' datatype='real'",
            )
            .replace("Calc_Index", "Calc_Prior")
            .replace("INDEX()", "LOOKUP(ZN(SUM([Amount])), -1)")
    })
}

const MANUAL_DEFAULT: &str = "<default-sorts><manual-sort column='[none:Cohort:nk]' direction='ASC'><dictionary><bucket>&quot;EARLIER&quot;</bucket><bucket>&quot;RECENT&quot;</bucket><bucket>&quot;OTHER&quot;</bucket></dictionary></manual-sort></default-sorts>";

#[test]
fn a_manual_default_orders_a_lookup_over_its_derived_grouping() {
    let xml = derived_manual_sort(true, "", MANUAL_DEFAULT);
    let planning = plan_fixture(&xml, "Sorts.twb", None);
    let q = query(&planning.plan, MANUAL_SHEET);
    let rank = &q.manual_ranks[0];
    assert!(q.group_by.contains(&rank.column));
    assert!(
        planning
            .plan
            .designs
            .iter()
            .flat_map(|d| &d.tables)
            .any(|t| {
                t.name == rank.column.table
                    && t.columns.iter().any(|c| {
                        c.name == rank.column.column
                            && matches!(
                                c.definition,
                                rfm_ir::plan::ColumnDefinition::Derived { .. }
                            )
                    })
            })
    );
    let text = dax(&planning.plan, MANUAL_SHEET);
    assert!(
        text.contains("SWITCH('Shop'[Cohort], \"EARLIER\", 1, \"RECENT\", 2, \"OTHER\", 3"),
        "{text}"
    );
    assert!(text.contains("OFFSET(-1, __ranked, ORDERBY("), "{text}");
    assert!(text.contains("VAR __kept"), "{text}");
    let broken = plan_fixture(&xml, "Sorts.twb", Some(Deviation::DefaultSortIgnored)).plan;
    let text = dax(&broken, MANUAL_SHEET);
    assert!(
        text.contains("SWITCH('Shop'[Cohort], \"EARLIER\", 1, \"OTHER\", 2, \"RECENT\", 3"),
        "{text}"
    );
    let explicit = plan_fixture(&derived_manual_sort(false, "", ""), "Sorts.twb", None);
    assert_eq!(
        dax(&explicit.plan, MANUAL_SHEET),
        dax(&planning.plan, MANUAL_SHEET)
    );
}

#[test]
fn default_sorts_keep_direction_and_do_not_silently_replace_a_natural_view_sort() {
    let natural = "<default-sorts><natural-sort column='[none:Cohort:nk]' direction='DESC' /></default-sorts>";
    let xml = derived_manual_sort(true, "", natural);
    sort_refused(
        &plan_fixture(&xml, "Sorts.twb", None).plan,
        MANUAL_SHEET,
        "default sort",
    );
    let view = "<natural-sort column='[federated.shop].[none:Cohort:nk]' direction='ASC' />";
    let xml = derived_manual_sort(true, view, MANUAL_DEFAULT);
    sort_refused(
        &plan_fixture(&xml, "Sorts.twb", None).plan,
        MANUAL_SHEET,
        "which of the two Tableau follows",
    );
}

#[test]
fn a_default_sort_on_another_version_of_the_field_refuses() {
    fn fixture(year: bool, defaults: &str, view_sort: &str) -> String {
        let definition =
            "<column datatype='date' name='[Sold On]' role='dimension' type='ordinal' />";
        let (instance, derivation, kind) = if year {
            ("[yr:Sold On:ok]", "Year", "ordinal")
        } else {
            ("[none:Sold On:nk]", "None", "nominal")
        };
        let xml = SORTS.replacen(
            "<extract count='-1'",
            &format!("{definition}{defaults}<extract count='-1'"),
            1,
        );
        change_sort_sheet(&xml, MANUAL_SHEET, |s| {
            let start = s.find("<manual-sort").unwrap();
            let end = s.find("</manual-sort>").unwrap() + "</manual-sort>".len();
            format!("{}{view_sort}{}", &s[..start], &s[end..])
                .replace("[none:Area:nk]", instance)
                .replace(
                    "<column-instance column='[Area]' derivation='None'",
                    &format!(
                        "{definition}<column-instance column='[Sold On]' derivation='{derivation}'"
                    ),
                )
                .replace(
                    &format!("name='{instance}' pivot='key' type='nominal'"),
                    &format!("name='{instance}' pivot='key' type='{kind}'"),
                )
        })
    }

    let desc = "<default-sorts><natural-sort column='[none:Sold On:nk]' direction='DESC' /></default-sorts>";
    let other_instance = "another version of the field";
    let plan = plan_fixture(&fixture(true, desc, ""), "Sorts.twb", None).plan;
    sort_refused(&plan, MANUAL_SHEET, other_instance);

    let plan = plan_fixture(&fixture(false, desc, ""), "Sorts.twb", None).plan;
    sort_refused(&plan, MANUAL_SHEET, "default sort");
    assert!(
        sheet(&plan, MANUAL_SHEET)
            .blockers
            .iter()
            .all(|b| !b.message.contains(other_instance))
    );

    let view = "<natural-sort column='[federated.shop].[yr:Sold On:ok]' direction='DESC' />";
    let plan = plan_fixture(&fixture(true, desc, view), "Sorts.twb", None).plan;
    assert!(
        sheet(&plan, MANUAL_SHEET)
            .blockers
            .iter()
            .all(|b| !b.message.contains(other_instance))
    );

    let asc = desc.replace("DESC", "ASC");
    let plan = plan_fixture(&fixture(true, &asc, ""), "Sorts.twb", None).plan;
    let no_default = plan_fixture(&fixture(true, "", ""), "Sorts.twb", None).plan;
    assert_eq!(dax(&plan, MANUAL_SHEET), dax(&no_default, MANUAL_SHEET));
}

#[test]
fn a_manual_sort_guards_unlisted_members_and_reads_literals_in_the_field_type() {
    let plan = plan_fixture(SORTS, "Sorts.twb", None).plan;
    let text = dax(&plan, MANUAL_SHEET);
    assert!(
        text.contains("SWITCH('Shop'[Area], \"North\", 1, \"East\", 2, BLANK())"),
        "{text}"
    );
    assert!(
        text.contains("ISEMPTY(FILTER(__ranked, ISBLANK([@w1manual])))"),
        "{text}"
    );
    for (member, reason) in [
        ("&quot;NORTH&quot;", "differ only in case"),
        ("&quot;broken", "cannot read as the field's type"),
    ] {
        let xml = SORTS.replace(
            "<bucket>&quot;East&quot;</bucket>",
            &format!("<bucket>{member}</bucket>"),
        );
        sort_refused(
            &plan_fixture(&xml, "Sorts.twb", None).plan,
            MANUAL_SHEET,
            reason,
        );
    }
    let numeric = SORTS
        .replace(
            "datatype='string' name='[Area]'",
            "datatype='integer' name='[Area]'",
        )
        .replacen(
            "<local-type>string</local-type>",
            "<local-type>integer</local-type>",
            1,
        )
        .replace("&quot;North&quot;", "%null%")
        .replace("&quot;East&quot;", "1");
    let plan = plan_fixture(&numeric, "Sorts.twb", None).plan;
    let text = dax(&plan, MANUAL_SHEET);
    assert!(
        text.contains("IF(ISBLANK('Shop'[Area]), 1, SWITCH('Shop'[Area], 1, 2, BLANK()))"),
        "{text}"
    );
    let mismatch = numeric.replace("<bucket>1</bucket>", "<bucket>&quot;1&quot;</bucket>");
    sort_refused(
        &plan_fixture(&mismatch, "Sorts.twb", None).plan,
        MANUAL_SHEET,
        "cannot read as the field's type",
    );
}

#[test]
fn a_view_sort_alphabetic_along_the_addressing_blocks_by_name() {
    // Tableau runs a calculation from the last member under an alphabetic sort descending,
    // which the collation's order alone would not: the sort is read, and refused.
    let xml = SORTS.replace("\r\n", "\n").replacen(
        "<computed-sort column='[federated.shop].[none:Area:nk]' direction='DESC' using='[federated.shop].[sum:Amount:qk]' />",
        "<alphabetic-sort column='[federated.shop].[none:Area:nk]' direction='DESC' />",
        1,
    );
    assert_ne!(xml, SORTS.replace("\r\n", "\n"));
    let plan = plan_fixture(&xml, "Sorts.twb", None).plan;
    let w = sheet(&plan, "Top By Computed Sort");
    assert!(w.query.is_none());
    assert!(
        w.blockers
            .iter()
            .any(|b| b.construct == "tableCalcSort" && b.message.contains("alphabetically")),
        "{:?}",
        w.blockers
    );
}

#[test]
fn a_view_sort_in_data_source_order_along_the_addressing() {
    // Ascending, "Data source order" is the order the dimension has without a sort; descending,
    // it runs the calculation from the last member, which is refused by name.
    let computed = "<computed-sort column='[federated.shop].[none:Area:nk]' direction='DESC' using='[federated.shop].[sum:Amount:qk]' />";
    let with = |sort: &str| {
        let xml = SORTS.replace("\r\n", "\n").replacen(computed, sort, 1);
        assert_ne!(xml, SORTS.replace("\r\n", "\n"));
        plan_fixture(&xml, "Sorts.twb", None).plan
    };
    let unsorted = with("");
    let ascending =
        with("<natural-sort column='[federated.shop].[none:Area:nk]' direction='ASC' />");
    let (a, b) = (
        sheet(&unsorted, "Top By Computed Sort"),
        sheet(&ascending, "Top By Computed Sort"),
    );
    assert_eq!(
        serde_json::to_string(&(&a.query, &a.blockers)).unwrap(),
        serde_json::to_string(&(&b.query, &b.blockers)).unwrap()
    );
    let descending =
        with("<sort class='natural' column='[federated.shop].[none:Area:nk]' direction='DESC' />");
    let w = sheet(&descending, "Top By Computed Sort");
    assert!(w.query.is_none());
    assert!(
        w.blockers
            .iter()
            .any(|b| b.construct == "tableCalcSort" && b.message.contains("data source order")),
        "{:?}",
        w.blockers
    );
}

#[test]
fn a_sort_measure_with_a_parameter_condition_is_rewritten_once() {
    // The sort measure of an `INDEX()` is lowered as a measure (P6 computes its condition's
    // row side in a model column), then read again as the calculation's hidden measure. The
    // second pass must reuse that column: a derived column defined as a model column has no
    // Spark form, and the worksheet would be refused by the emitter.
    let xml = SORTS
        .replace("\r\n", "\n")
        .replacen(
            "  <datasources>\n",
            "  <datasources>\n    <datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>\n      <column caption='Pick' datatype='string' name='[Parameter 1]' param-domain-type='any' role='measure' type='nominal' value='&quot;Web&quot;'>\n        <calculation class='tableau' formula='&quot;Web&quot;' />\n      </column>\n    </datasource>\n",
            1,
        )
        .replacen(
            "<column caption='Index' datatype='integer' name='[Calc_Index]'",
            "<column caption='Picked' datatype='real' name='[Calc_Picked]' role='measure' type='quantitative'>\n        <calculation class='tableau' formula='IF [Channel] = [Parameters].[Parameter 1] THEN [Amount] END' />\n      </column>\n      <column caption='Index' datatype='integer' name='[Calc_Index]'",
            2,
        )
        .replacen(
            "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />",
            "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />\n            <column-instance column='[Calc_Picked]' derivation='Sum' name='[sum:Calc_Picked:qk]' pivot='key' type='quantitative' />",
            1,
        )
        .replacen(
            "using='[federated.shop].[sum:Amount:qk]'",
            "using='[federated.shop].[sum:Calc_Picked:qk]'",
            1,
        );
    let planning = plan_fixture(&xml, "Sorts.twb", None);
    let plan = &planning.plan;
    let blockers = &sheet(plan, "Top By Computed Sort").blockers;
    assert!(blockers.is_empty(), "{blockers:?}");
    assert!(calc(plan, "Top By Computed Sort", "Index").sort.is_some());
    for design in &plan.designs {
        rfm_plan::sql::derive_sql(design).expect("every derived column has a Spark form");
    }
    // The sort measure and the hidden measure read the same column with the same comparison.
    let text = dax(plan, "Top By Computed Sort");
    let picked = "CALCULATE(SUM('Shop'[Amount]), KEEPFILTERS(FILTER(CALCULATETABLE(VALUES('Shop'[Channel]), TREATAS({\"Web\"}, 'Shop'[Channel])), (NOT((ISBLANK('Shop'[Channel]))) && EXACT('Shop'[Channel], \"Web\")))))";
    for measure in ["Index (part 1)", "SUM(Picked)"] {
        assert!(
            text.contains(&format!("MEASURE 'Shop'[{measure}] =\n        {picked}\n")),
            "{text}"
        );
    }
}

#[test]
fn ties_under_a_view_sort_along_aliased_members_follow_the_alias_rank() {
    // Ties under the view's sort follow the addressing's default order, which for members
    // with aliases is the alias text's: the alias rank breaks them, and the query refuses
    // two marks of different members that show the same text.
    let xml = SORTS
        .replace("\r\n", "\n")
        .replacen(
            "<column datatype='string' name='[Area]' role='dimension' type='nominal' />",
            "<column datatype='string' name='[Area]' role='dimension' type='nominal'>\n        \
             <aliases>\n          <alias key='\"North\"' value='Zenith' />\n        </aliases>\n      \
             </column>",
            1,
        )
        .replacen(
            "<remote-name>Area</remote-name>",
            "<remote-name>Area</remote-name>\n              <collation flag='0' name='LEN_RUS_S2' />",
            1,
        );
    let plan = plan_fixture(&xml, "Sorts.twb", None).plan;
    let w = sheet(&plan, "Top By Computed Sort");
    assert!(w.blockers.is_empty(), "{:?}", w.blockers);
    let index = calc(&plan, "Top By Computed Sort", "Index");
    assert_eq!(
        index.sort.as_ref().and_then(|s| s.ties),
        Some(TieOrder::Ascending)
    );
    let text = dax(&plan, "Top By Computed Sort");
    assert!(
        text.contains("ORDERBY([@m2], DESC, 'Shop'[Area (alias rank)], ASC, 'Shop'[Area], ASC)"),
        "{text}"
    );
    assert_eq!(
        w.guards.iter().map(|g| g.kind).collect::<Vec<_>>(),
        [GuardKind::CalcSortTies, GuardKind::AliasOrder]
    );
}
#[test]
fn ties_under_a_view_sort_follow_the_addressing_in_the_observed_direction() {
    // `Area` under a collation Spark reproduces, so its order is a staged rank; and the shelf
    // sort descending, the direction observed on public workbooks.
    let declared = SORTS.replace("\r\n", "\n").replacen(
        "<remote-name>Area</remote-name>",
        "<remote-name>Area</remote-name>\n              <collation flag='0' name='LEN_RUS_S2' />",
        1,
    );
    let descending = declared.replacen(
        "direction='ASC' is-on-innermost-dimension='true'",
        "direction='DESC' is-on-innermost-dimension='true'",
        1,
    );
    let ascending = plan_fixture(&declared, "Sorts.twb", None).plan;
    let shelf_descending = plan_fixture(&descending, "Sorts.twb", None).plan;
    let undeclared = plan_fixture(SORTS, "Sorts.twb", None).plan;
    let ties = |plan: &DataPlan, sheet: &str| {
        calc(plan, sheet, "Index")
            .sort
            .as_ref()
            .expect("the view's sort")
            .ties
    };
    // A computed sort keeps the addressing ascending among ties, though the sort descends; a
    // shelf sort descending reverses the whole order; a shelf sort ascending is not observed.
    assert_eq!(
        ties(&ascending, "Top By Computed Sort"),
        Some(TieOrder::Ascending)
    );
    assert_eq!(
        ties(&shelf_descending, "Top By Shelf Sort"),
        Some(TieOrder::Descending)
    );
    assert_eq!(ties(&ascending, "Top By Shelf Sort"), None);
    // A text addressing without a rank has no order Spark reproduces: ties stay refused.
    assert_eq!(ties(&undeclared, "Top By Computed Sort"), None);
    assert!(
        calc(&undeclared, "Top By Computed Sort", "Index")
            .ranks
            .is_empty()
    );

    let computed = dax(&ascending, "Top By Computed Sort");
    assert!(
        computed.contains("ORDERBY([@m2], DESC, 'Shop'[Area (rank)], ASC, 'Shop'[Area], ASC)"),
        "{computed}"
    );
    let reversed = dax(&shelf_descending, "Top By Shelf Sort");
    assert!(
        reversed.contains("ORDERBY([@m2], DESC, 'Shop'[Area (rank)], DESC, 'Shop'[Area], DESC)"),
        "{reversed}"
    );
    // Ties no longer refuse an index; a null value, or a null member among tied marks, does.
    // A null member that ties with nothing has its place from the value, so the rank's
    // global guard is not added.
    assert!(
        computed.contains(
            "IF(IF(__sortable1, TRUE(), (__sortableBlankFree1 && (VAR __v = [@m2] RETURN \
             COUNTROWS(FILTER(__result, [@m2] = __v)) = 1)) || (__sortableBlankFree1 && \
             ISEMPTY(FILTER(__result, ISBLANK('Shop'[Area (rank)]) && (VAR __v = [@m2] RETURN \
             COUNTROWS(FILTER(__result, [@m2] = __v)) > 1))) && ISEMPTY(FILTER(__result, \
             ISBLANK('Shop'[Area]) && (VAR __v = [@m2] RETURN COUNTROWS(FILTER(__result, \
             [@m2] = __v)) > 1))))), TRUE(), ERROR("
        ),
        "{computed}"
    );
    assert!(
        !computed.contains("ISEMPTY(FILTER(__result, ISBLANK('Shop'[Area (rank)])))"),
        "{computed}"
    );
    let guards = &sheet(&ascending, "Top By Computed Sort").guards;
    assert_eq!(
        guards.iter().map(|g| g.kind).collect::<Vec<_>>(),
        [GuardKind::CalcSortTies]
    );
    assert!(
        computed.contains(&format!("ERROR(\"{}\")", guards[0].message)),
        "{computed}"
    );
    assert_ne!(
        guards[0].message,
        sheet(&undeclared, "Top By Computed Sort").guards[0].message
    );
}

#[test]
fn a_grand_total_aggregates_the_rows_again_without_the_totalled_shelf() {
    // Tableau aggregates a grand total from the rows, not from the marks: an average or a
    // distinct count of the total is not the sum of the marks', so the total's query is the
    // view's with the same measures and no grouping by the totalled dimension.
    let plan = &totals().plan;
    let own = query(plan, "Rows Total");
    let rows = total(plan, "Rows Total", TotalKind::Rows);
    assert!(rows.blockers.is_empty(), "{:?}", rows.blockers);
    let q = rows.query.as_ref().unwrap();
    assert_eq!(columns(&own.group_by), ["Area"]);
    assert!(q.group_by.is_empty());
    assert_eq!(q.measures, own.measures);
    assert_eq!(q.filters, own.filters);
    let names = |q: &QueryPlan| q.result.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(q), ["AVG(Amount)", "COUNTD(Channel)"]);
    assert_eq!(rows.across.len(), 1);
    assert!(!q.result.iter().any(|c| rows.across.contains(&c.instance)));
    let text = rfm_plan::dax::query(q).unwrap();
    assert!(text.contains("AVERAGE('Shop'[Amount])"), "{text}");
    assert!(
        text.contains("DISTINCTCOUNTNOBLANK('Shop'[Channel])"),
        "{text}"
    );
    assert!(!text.contains("'Shop'[Area]"), "{text}");
    // Totals are new statements: the worksheet's own query is unchanged.
    assert!(dax(plan, "Rows Total").contains("'Shop'[Area],"));
}

#[test]
fn both_grand_totals_are_three_queries_one_per_coarser_grain() {
    let plan = &totals().plan;
    let grouped = |kind| {
        columns(
            &total(plan, "Both Totals", kind)
                .query
                .as_ref()
                .unwrap()
                .group_by,
        )
    };
    assert_eq!(grouped(TotalKind::Rows), ["Channel"]);
    assert_eq!(grouped(TotalKind::Columns), ["Area"]);
    assert!(grouped(TotalKind::Both).is_empty());
    let kinds: Vec<TotalKind> = sheet(plan, "Both Totals")
        .totals
        .iter()
        .map(|t| t.kind)
        .collect();
    assert_eq!(
        kinds,
        [TotalKind::Rows, TotalKind::Columns, TotalKind::Both]
    );
    assert_eq!(total(plan, "Both Totals", TotalKind::Both).across.len(), 2);
}

#[test]
fn a_total_the_rule_does_not_cover_is_left_out_by_name_and_the_worksheet_still_plans() {
    let planning = totals();
    let plan = &planning.plan;
    let left_out = |name: &str, kind| {
        let t = total(plan, name, kind);
        assert!(t.query.is_none() && t.module.is_none());
        t.blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        left_out("Total Using Sum", TotalKind::Rows),
        ["totals:totalUsing"]
    );
    assert_eq!(
        left_out("Total Marked", TotalKind::Rows),
        ["totals:markedDimension"]
    );
    assert_eq!(
        left_out("Subtotalled", TotalKind::Subtotals),
        ["totals:subtotals"]
    );
    // The grand total of a view with subtotals is still drawn: across every row dimension.
    let grand = total(plan, "Subtotalled", TotalKind::Rows);
    assert!(grand.query.as_ref().unwrap().group_by.is_empty());
    assert!(blocked(plan).is_empty(), "{:?}", blocked(plan));
    let warned: Vec<&str> = planning
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "PLN0112")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(warned.len(), 3, "{warned:?}");
    assert!(
        warned
            .iter()
            .all(|m| m.contains("a total is left out and not drawn"))
    );
}

#[test]
fn each_total_is_a_statement_of_its_worksheet_s_request_and_conforms() {
    let xml = TOTALS.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Totals.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let names = NameMap::synthetic(&workbook);
    let options = PlanOptions::default();
    let plan = plan(&model, &names, &options).plan;
    let issuers: Vec<String> = plan
        .requests
        .iter()
        .flat_map(|d| &d.requests)
        .flat_map(|r| &r.issuers)
        .filter_map(|i| match i {
            RequestIssuer::Total { worksheet, total } => {
                Some(format!("{} {}", worksheet.as_str(), total.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        issuers,
        [
            "ws:Both Totals rows",
            "ws:Both Totals columns",
            "ws:Both Totals both",
            "ws:Rows Total rows",
            "ws:Subtotalled rows",
        ]
    );
    let (cases, excess) = rfm_plan::requests::request_conformance(
        &model,
        &names,
        (&options, &rfm_plan::Experiments::default()),
        &plan,
        &[],
    );
    assert!(excess.is_empty());
    assert!(!cases.is_empty());
    for case in &cases {
        assert!(case.agrees(), "{case:#?}");
        let totals = case
            .statements
            .iter()
            .filter(|s| matches!(s, rfm_plan::requests::StatementSource::Total { .. }))
            .count();
        assert_eq!(totals, 5);
    }
}

#[test]
fn a_quick_difference_is_a_lookup_of_the_zeroed_measure_then_an_expression() {
    // Tableau writes a quick difference as `ZN(m) - LOOKUP(ZN(m), -1)`: a mark without a value
    // counts as zero, and the first mark of its partition has none.
    let plan = quick();
    let lookup = calc(plan, "Difference", "Difference in SUM(Amount) (step 1)");
    assert_eq!(lookup.function, TableCalcFunction::Lookup);
    assert_eq!(lookup.offset, Some(-1));
    assert_eq!(columns(&lookup.order_by), [YEAR]);
    let text = dax(plan, "Difference");
    assert!(
        text.contains("COALESCE(SUM('Shop'[Amount]), 0.0)"),
        "{text}"
    );
    assert!(
        text.contains("MAXX(OFFSET(-1, __result, ORDERBY('Shop'[Sold On (Year)], ASC)), [@m1])"),
        "{text}"
    );
    assert!(text.contains("__l1 - __r2"), "{text}");
    // A percent difference divides by the previous value's magnitude; a zero is null.
    let pct = calc(plan, "Percent Difference", "% Difference in AVG(Amount)");
    assert_eq!(pct.function, TableCalcFunction::Expression);
    let text = dax(plan, "Percent Difference");
    assert!(
        text.contains("COALESCE(AVERAGE('Shop'[Amount]), 0.0)"),
        "{text}"
    );
    assert!(text.contains("DIVIDE("), "{text}");
    assert!(text.contains("ABS(__d3)"), "{text}");
}

#[test]
fn a_quick_moving_calculation_and_a_quick_rank_are_their_functions() {
    let plan = quick();
    let moving = calc(plan, "Moving Average", "Moving SUM(Amount)");
    assert_eq!(moving.function, TableCalcFunction::WindowAvg);
    assert_eq!(
        moving.frame,
        Some(WindowFrame {
            start: current(-2),
            end: current(0)
        })
    );
    assert_eq!(columns(&moving.order_by), [YEAR]);
    let rank = calc(plan, "Rank Down", "Rank of SUM(Amount)");
    assert_eq!(rank.function, TableCalcFunction::Rank);
    assert!(rank.descending);
    assert_eq!(columns(&rank.order_by), ["Area"]);
    // Cell addressing with nothing on the marks cards: every mark is its own partition.
    let cell = calc(plan, "Rank Cell", "Rank of SUM(Amount)");
    assert_eq!(cell.function, TableCalcFunction::RankDense);
    assert!(cell.order_by.is_empty());
    assert_eq!(columns(&cell.partition_by), ["Area", YEAR]);
    // A difference at a level of its addressing is not planned, by name.
    let reasons = blocked(plan);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert_eq!(reasons[0].0, "Level Difference");
    assert!(
        sheet(plan, "Level Difference")
            .blockers
            .iter()
            .any(|b| b.construct == "quickTableCalc:PctDiff"),
        "{reasons:?}"
    );
}

#[test]
fn a_view_with_aggregation_switched_off_blocks_by_name() {
    // "Aggregate Measures" unticked: Tableau shows one mark per row of the data, which a grouped
    // query does not return. The same worksheet with aggregation on plans.
    assert!(sheet(quick(), "Rank Down").blockers.is_empty());
    let xml = QUICK.replace("\r\n", "\n");
    let at = xml.find("<worksheet name='Rank Down'>").unwrap();
    let (head, tail) = xml.split_at(at);
    let tail = tail.replacen(
        "<aggregation value='true' />",
        "<aggregation value='false' />",
        1,
    );
    let plan = plan_fixture(&format!("{head}{tail}"), "Quick.twb", None).plan;
    let ws = sheet(&plan, "Rank Down");
    assert!(ws.query.is_none());
    assert!(
        ws.blockers
            .iter()
            .any(|b| b.construct == "disaggregatedView"),
        "{:?}",
        ws.blockers
    );
    assert_eq!(blocked(&plan).len(), 2);
}

#[test]
fn a_view_showing_empty_rows_blocks_by_name_where_headers_cross() {
    // "Show Empty Rows": Tableau lists every combination of the row headers' members with the
    // column headers', a cell with no data included (two public heat maps, weekdays on rows by
    // hours on columns), which a grouped query does not return: that blocks. With one header
    // there is nothing to combine, so the same setting plans; so do headers nested on one
    // shelf, which Tableau lists as the data pairs them (a public pipeline chart: 7 rows where
    // a cross would give 49). A cross of two headers on one shelf (`a * b`) has not been seen
    // and blocks.
    let xml = QUICK.replace("\r\n", "\n");
    let edit = |xml: &str, name: &str, from: &str, to: &str| {
        let at = xml.find(&format!("<worksheet name='{name}'>")).unwrap();
        let (head, tail) = xml.split_at(at);
        format!("{head}{}", tail.replacen(from, to, 1))
    };
    let with_empty =
        |xml: &str, name: &str| edit(xml, name, "<rows>", "<rows include-empty='true'>");
    let xml = with_empty(&with_empty(&xml, "Rank Cell"), "Rank Down");
    let plan = plan_fixture(&xml, "Quick.twb", None).plan;
    let cell = sheet(&plan, "Rank Cell");
    assert!(cell.query.is_none());
    assert!(
        cell.blockers.iter().any(|b| b.construct == "showEmpty"),
        "{:?}",
        cell.blockers
    );
    assert!(sheet(&plan, "Rank Down").blockers.is_empty());
    assert_eq!(blocked(&plan).len(), blocked(quick()).len() + 1);

    let area = "[federated.shop].[none:Area:nk]";
    let year = "[federated.shop].[yr:Sold On:ok]";
    let on_rows = |op: &str| {
        let moved = edit(
            &xml,
            "Rank Cell",
            &format!("<rows include-empty='true'>{area}</rows>"),
            &format!("<rows include-empty='true'>({area} {op} {year})</rows>"),
        );
        let moved = edit(
            &moved,
            "Rank Cell",
            &format!("<cols>{year}</cols>"),
            "<cols />",
        );
        plan_fixture(&moved, "Quick.twb", None).plan
    };
    let nested = on_rows("/");
    let nest = sheet(&nested, "Rank Cell");
    assert!(
        nest.blockers.iter().all(|b| b.construct != "showEmpty"),
        "{:?}",
        nest.blockers
    );
    assert_eq!(query(&nested, "Rank Cell").group_by.len(), 2);
    let crossed = on_rows("*");
    assert!(
        sheet(&crossed, "Rank Cell")
            .blockers
            .iter()
            .any(|b| b.construct == "showEmpty"),
        "{:?}",
        sheet(&crossed, "Rank Cell").blockers
    );
}

const AREA: &str = include_str!("fixtures/view_area.twb");
const QUARTER: &str = "Sold On (Start of Quarter)";

#[test]
fn an_area_chart_is_padded_along_its_continuous_axis() {
    // Tableau stacks areas and lists a null mark for every series at every value of the axis
    // that some series has: the query crosses the axis's values with the colour's members.
    let plan = plan_fixture(AREA, "Area.twb", None).plan;
    for name in ["Stacked Areas", "Areas Down"] {
        let q = query(&plan, name);
        assert_eq!(columns(&q.padded_along), [QUARTER], "{name}");
        let text = dax(&plan, name);
        assert!(
            text.contains("VAR __unpadded =\n        SUMMARIZECOLUMNS("),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "    VAR __result =\n        NATURALLEFTOUTERJOIN(\n            CROSSJOIN(\n                DISTINCT(SELECTCOLUMNS(__unpadded, 'Shop'[{QUARTER}])),\n                DISTINCT(SELECTCOLUMNS(__unpadded, 'Shop'[Channel]))\n            ),\n            __unpadded\n        )"
            )),
            "{text}"
        );
    }
    // One series, or lines: nothing is padded.
    for name in ["One Area", "Stacked Lines"] {
        assert!(query(&plan, name).padded_along.is_empty(), "{name}");
        assert!(!dax(&plan, name).contains("__unpadded"), "{name}");
    }
    // A header on a shelf: whether each pane is padded alone is not observed.
    assert_eq!(blocked(&plan), [("Areas By Area", vec!["areaPadding"])]);
}

#[test]
fn an_area_chart_beside_a_table_calculation_or_measure_filter_is_unpadded_and_guarded() {
    // Whether a running sum runs over the null marks, or a measure filter removes them, is not
    // observed: the query does not pad, and refuses unless padding would add no row, every
    // quarter in the result having a row for every channel in it.
    let xml = AREA.replace("\r\n", "\n");
    let at = xml.find("<worksheet name='Stacked Areas'>").unwrap();
    let (head, tail) = xml.split_at(at);
    let running = tail
        .replacen(
            "name='[sum:Amount:qk]' pivot='key' type='quantitative' />",
            "name='[cum:sum:Amount:qk]' pivot='key' type='quantitative'>\n              \
             <table-calc ordering-field='[federated.shop].[tqr:Sold On:qk]' \
             ordering-type='Field' type='CumTotal' />\n            </column-instance>",
            1,
        )
        .replacen("[sum:Amount:qk]</rows>", "[cum:sum:Amount:qk]</rows>", 1);
    let filtered = tail.replacen(
        "          <aggregation value='true' />",
        "          <filter class='quantitative' column='[federated.shop].[sum:Amount:qk]' \
         included-values='in-range'>\n            <min>5</min>\n          </filter>\n          \
         <aggregation value='true' />",
        1,
    );
    for (tail, what) in [
        (running, "a table calculation"),
        (filtered, "a measure filter"),
    ] {
        let workbook = format!("{head}{tail}");
        let plan = plan_fixture(&workbook, "Area.twb", None).plan;
        let ws = sheet(&plan, "Stacked Areas");
        assert!(ws.blockers.is_empty(), "{what}: {:?}", ws.blockers);
        let q = query(&plan, "Stacked Areas");
        assert!(q.padded_along.is_empty(), "{what}");
        assert_eq!(columns(&q.dense_along), [QUARTER], "{what}");
        let text = dax(&plan, "Stacked Areas");
        assert!(!text.contains("__unpadded"), "{text}");
        assert!(
            text.contains(&format!(
                "    VAR __dense =\n        COUNTROWS(__result) = COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@v1\", 'Shop'[{QUARTER}])))\n            * COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@v1\", 'Shop'[Channel])))"
            )),
            "{text}"
        );
        assert!(text.contains("IF(__dense, TRUE(), ERROR("), "{text}");
        assert_eq!(
            ws.guards
                .iter()
                .map(|g| (g.kind, g.subject.as_str()))
                .collect::<Vec<_>>(),
            [(GuardKind::AreaPadding, "Shop[Sold On (Start of Quarter)]")],
            "{what}"
        );
        assert!(
            text.contains(&format!("ERROR(\"{}\")", ws.guards[0].message)),
            "{text}"
        );
        // The deliberate violation drops the guard with the padding.
        let plan = plan_fixture(&workbook, "Area.twb", Some(Deviation::AreaUnpadded)).plan;
        assert!(
            query(&plan, "Stacked Areas").dense_along.is_empty(),
            "{what}"
        );
        assert!(!dax(&plan, "Stacked Areas").contains("__dense"), "{what}");
    }
}

#[test]
fn an_unstacked_area_chart_is_not_padded() {
    // With Stack Marks off Tableau lists only the marks with rows; the deliberate violation
    // pads it as a stacked area.
    let xml = AREA.replace("\r\n", "\n");
    let at = xml.find("<worksheet name='Stacked Areas'>").unwrap();
    let (head, tail) = xml.split_at(at);
    let end = tail.find("</worksheet>").unwrap();
    let (sheet_xml, rest) = tail.split_at(end);
    assert!(
        sheet_xml.contains("<breakdown value='auto' />"),
        "{sheet_xml}"
    );
    let unstacked = sheet_xml.replace("<breakdown value='auto' />", "<breakdown value='off' />");
    let workbook = format!("{head}{unstacked}{rest}");
    let plan = plan_fixture(&workbook, "Area.twb", None).plan;
    assert!(sheet(&plan, "Stacked Areas").blockers.is_empty());
    let q = query(&plan, "Stacked Areas");
    assert!(q.padded_along.is_empty());
    assert!(q.dense_along.is_empty());
    assert!(!dax(&plan, "Stacked Areas").contains("__unpadded"));
    // The other worksheets keep their padding.
    assert_eq!(columns(&query(&plan, "Areas Down").padded_along), [QUARTER]);
    let plan = plan_fixture(&workbook, "Area.twb", Some(Deviation::UnstackedAreaPadded)).plan;
    assert_eq!(
        columns(&query(&plan, "Stacked Areas").padded_along),
        [QUARTER]
    );
    assert!(dax(&plan, "Stacked Areas").contains("__unpadded"));
}

#[test]
fn deviation_area_unpadded_lists_only_the_groups_with_rows() {
    let plan = plan_fixture(AREA, "Area.twb", Some(Deviation::AreaUnpadded)).plan;
    let q = query(&plan, "Stacked Areas");
    assert!(q.padded_along.is_empty());
    assert!(!dax(&plan, "Stacked Areas").contains("__unpadded"));
}

/// The area fixture with one worksheet's XML edited.
fn area_edited(name: &str, edit: impl Fn(&str) -> String) -> String {
    let xml = AREA.replace("\r\n", "\n");
    let at = xml.find(&format!("<worksheet name='{name}'>")).unwrap();
    let (head, tail) = xml.split_at(at);
    let end = tail.find("</worksheet>").unwrap();
    let (sheet_xml, rest) = tail.split_at(end);
    format!("{head}{}{rest}", edit(sheet_xml))
}

const ON_AREA: &str = "<cols>[federated.shop].[none:Area:nk]</cols>";
const ON_QUARTER: &str = "<cols>[federated.shop].[tqr:Sold On:qk]</cols>";

#[test]
fn a_line_or_area_chart_over_one_header_is_padded_along_it() {
    // Over one discrete header and a colour dimension Tableau lists a null mark for every
    // series at every member of the header that some series has, for lines as for areas.
    let crossed = "    VAR __result =\n        NATURALLEFTOUTERJOIN(\n            CROSSJOIN(\n                DISTINCT(SELECTCOLUMNS(__unpadded, 'Shop'[Area])),\n                DISTINCT(SELECTCOLUMNS(__unpadded, 'Shop'[Channel]))\n            ),\n            __unpadded\n        )";
    for name in ["Stacked Lines", "Stacked Areas"] {
        let workbook = area_edited(name, |s| s.replace(ON_QUARTER, ON_AREA));
        let plan = plan_fixture(&workbook, "Area.twb", None).plan;
        assert!(sheet(&plan, name).blockers.is_empty(), "{name}");
        let q = query(&plan, name);
        assert_eq!(columns(&q.padded_along), ["Area"], "{name}");
        assert!(q.dense_along.is_empty(), "{name}");
        let text = dax(&plan, name);
        assert!(text.contains(crossed), "{text}");
        // The deliberate violation lists only the pairings with rows, and checks nothing.
        let plan = plan_fixture(&workbook, "Area.twb", Some(Deviation::HeaderUnpadded)).plan;
        let q = query(&plan, name);
        assert!(
            q.padded_along.is_empty() && q.dense_along.is_empty(),
            "{name}"
        );
        assert!(!dax(&plan, name).contains("__unpadded"), "{name}");
    }
}

#[test]
fn a_line_chart_over_a_header_with_more_on_its_card_is_unpadded_and_guarded() {
    // A detail beside the colour, or a measure filter, was not observed: the query does not
    // pad, and refuses unless padding would add no row.
    let detail = area_edited("Stacked Lines", |s| {
        s.replace(ON_QUARTER, ON_AREA).replace(
            "</encodings>",
            "  <lod column='[federated.shop].[tqr:Sold On:qk]' />\n            </encodings>",
        )
    });
    let filtered = area_edited("Stacked Lines", |s| {
        s.replace(ON_QUARTER, ON_AREA).replacen(
            "          <aggregation value='true' />",
            "          <filter class='quantitative' column='[federated.shop].[sum:Amount:qk]' \
             included-values='in-range'>\n            <min>5</min>\n          </filter>\n          \
             <aggregation value='true' />",
            1,
        )
    });
    for (workbook, what) in [(detail, "a detail"), (filtered, "a measure filter")] {
        let plan = plan_fixture(&workbook, "Area.twb", None).plan;
        let ws = sheet(&plan, "Stacked Lines");
        assert!(ws.blockers.is_empty(), "{what}: {:?}", ws.blockers);
        let q = query(&plan, "Stacked Lines");
        assert!(q.padded_along.is_empty(), "{what}");
        assert_eq!(columns(&q.dense_along), ["Area"], "{what}");
        let text = dax(&plan, "Stacked Lines");
        assert!(text.contains("IF(__dense, TRUE(), ERROR("), "{text}");
        assert_eq!(
            ws.guards.iter().map(|g| g.kind).collect::<Vec<_>>(),
            [GuardKind::AreaPadding],
            "{what}"
        );
    }
}

#[test]
fn a_line_chart_whose_colour_is_its_header_is_not_padded() {
    // With nothing on the card but its headers, each pane draws one series.
    let workbook = area_edited("Stacked Lines", |s| {
        s.replace(
            ON_QUARTER,
            "<cols>([federated.shop].[none:Area:nk] / [federated.shop].[none:Channel:nk])</cols>",
        )
    });
    let plan = plan_fixture(&workbook, "Area.twb", None).plan;
    assert!(sheet(&plan, "Stacked Lines").blockers.is_empty());
    let q = query(&plan, "Stacked Lines");
    assert!(q.padded_along.is_empty() && q.dense_along.is_empty());
}

#[test]
fn a_rank_beside_the_header_of_a_line_chart_splits_no_series() {
    // A table calculation along text groups the text's rank beside it: one value per member,
    // so a line over that header alone still draws one series, and a checked header carries
    // its rank rather than counting it among the series.
    let under_rank = |edit: &dyn Fn(&str) -> String| {
        let fixture = TABLE_CALCS.replace("\r\n", "\n").replacen(
            "<remote-name>Area</remote-name>",
            "<remote-name>Area</remote-name>\n              <collation flag='0' name='LEN_RUS_S2' />",
            1,
        );
        let start = fixture.find("<worksheet name='Text Order'>").unwrap();
        let end = start + fixture[start..].find("</worksheet>").unwrap();
        let sheet_text =
            edit(&fixture[start..end].replacen("<mark class='Bar' />", "<mark class='Line' />", 1));
        let fixture = format!("{}{sheet_text}{}", &fixture[..start], &fixture[end..]);
        plan_fixture(&fixture, "Calcs.twb", None).plan
    };
    let plan = under_rank(&|s| s.to_owned());
    assert!(sheet(&plan, "Text Order").blockers.is_empty());
    let q = query(&plan, "Text Order");
    assert_eq!(q.table_calcs[0].ranks[0].column, "Area (rank)");
    assert!(q.padded_along.is_empty() && q.dense_along.is_empty());
    assert!(!dax(&plan, "Text Order").contains("__dense"));

    let plan = under_rank(&|s| {
        s.replacen(
            "<column-instance column='[Area]'",
            "<column datatype='string' name='[Channel]' role='dimension' type='nominal' />\n            \
             <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' \
             pivot='key' type='nominal' />\n            <column-instance column='[Area]'",
            1,
        )
        .replacen(
            "<mark class='Line' />",
            "<mark class='Line' />\n            <encodings>\n              \
             <color column='[federated.shop].[none:Channel:nk]' />\n            </encodings>",
            1,
        )
    });
    let ws = sheet(&plan, "Text Order");
    assert!(ws.blockers.is_empty(), "{:?}", ws.blockers);
    let q = query(&plan, "Text Order");
    assert!(q.padded_along.is_empty());
    assert_eq!(columns(&q.dense_along), ["Area", "Area (rank)"]);
    let text = dax(&plan, "Text Order");
    assert!(
        text.contains(
            "COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@v1\", 'Shop'[Area], \"@v2\", \
             'Shop'[Area (rank)])))\n            * COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \
             \"@v1\", 'Shop'[Channel])))"
        ),
        "{text}"
    );
}

#[test]
fn a_line_chart_over_nested_headers_is_padded_along_the_inner_one() {
    // Tableau pads every series at every member of the inner header, within each pairing of the
    // outer header and the colour that has a row (one captured worksheet over two headers).
    let workbook = area_edited("Stacked Lines", |s| {
        s.replace(
            "<column-instance column='[Area]'",
            "<column-instance column='[Sold On]' derivation='Quarter' name='[qr:Sold On:ok]' \
             pivot='key' type='ordinal' />\n            <column-instance column='[Area]'",
        )
        .replace(
            ON_QUARTER,
            "<cols>([federated.shop].[none:Area:nk] / [federated.shop].[qr:Sold On:ok])</cols>",
        )
    });
    let plan = plan_fixture(&workbook, "Area.twb", None).plan;
    let ws = sheet(&plan, "Stacked Lines");
    assert!(ws.blockers.is_empty(), "{:?}", ws.blockers);
    let q = query(&plan, "Stacked Lines");
    assert_eq!(columns(&q.padded_along), ["Sold On (Quarter)"]);
    assert!(q.dense_along.is_empty());
    let text = dax(&plan, "Stacked Lines");
    assert!(
        text.contains(
            "            CROSSJOIN(\n                \
             DISTINCT(SELECTCOLUMNS(__unpadded, 'Shop'[Sold On (Quarter)])),\n                \
             DISTINCT(SELECTCOLUMNS(__unpadded, 'Shop'[Area], 'Shop'[Channel]))\n            ),"
        ),
        "{text}"
    );
}

#[test]
fn an_unstacked_area_and_a_line_on_two_axes_over_a_header_are_padded() {
    // One captured worksheet draws an unstacked area and a line on two axes by a colour, over a
    // discrete header: Tableau pads both series along it.
    let workbook = area_edited("Stacked Lines", |s| {
        let pane = |id: &str, mark: &str| {
            format!(
                "<pane{id}>\n<view>\n<breakdown value='off' />\n</view>\n<mark class='{mark}' />\n\
                 <encodings>\n<color column='[federated.shop].[none:Channel:nk]' />\n\
                 </encodings>\n</pane>\n"
            )
        };
        let panes = format!(
            "<panes>\n{}{}{}</panes>",
            pane("", "Area"),
            pane(
                " id='1' y-axis-name='[federated.shop].[sum:Amount:qk]'",
                "Line"
            ),
            pane(
                " id='2' y-axis-name='[federated.shop].[avg:Amount:qk]'",
                "Area"
            ),
        );
        let (at, end) = (s.find("<panes>").unwrap(), s.find("</panes>").unwrap() + 8);
        format!("{}{panes}{}", &s[..at], &s[end..])
            .replace(
                "<column-instance column='[Area]'",
                "<column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:qk]' \
                 pivot='key' type='quantitative' />\n            <column-instance column='[Area]'",
            )
            .replace(ON_QUARTER, ON_AREA)
            .replace(
                "<rows>[federated.shop].[sum:Amount:qk]</rows>",
                "<rows>([federated.shop].[sum:Amount:qk] + [federated.shop].[avg:Amount:qk])</rows>",
            )
    });
    let plan = plan_fixture(&workbook, "Area.twb", None).plan;
    let ws = sheet(&plan, "Stacked Lines");
    assert!(ws.blockers.is_empty(), "{:?}", ws.blockers);
    let q = query(&plan, "Stacked Lines");
    assert_eq!(columns(&q.padded_along), ["Area"]);
    assert!(q.dense_along.is_empty());
    assert!(dax(&plan, "Stacked Lines").contains("__unpadded"));
}
type Layer<'a> = (&'a [usize], Option<&'a str>, bool, Vec<&'a str>);

fn layer_sets(plan: &QueryPlan) -> Vec<Layer<'_>> {
    plan.grains
        .iter()
        .map(|g| {
            (
                g.panes.as_slice(),
                g.measure_names.as_deref(),
                g.measure_values,
                g.measures.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

fn result_names(plan: &QueryPlan) -> Vec<&str> {
    plan.result.iter().map(|r| r.name.as_str()).collect()
}

#[test]
fn the_measure_layers_that_are_not_reproduced_block() {
    assert_eq!(
        blocked(layers()),
        vec![
            // Public worksheets disagree on whether a dual axis's unnamed layer of field
            // aggregations lists the named layer's axis measure.
            ("Named And Unnamed On A Dual Axis", vec!["measureNames"]),
            // A measure filter in a view of layers: Tableau lists the filter's measure on the
            // unnamed layer's rows (captures of public workbooks), by a rule not established.
            ("Named Beside A Filtered Window Flag", vec!["measureNames"]),
            // A table calculation over layers at different groupings: Measure Names does not
            // name such layers (the planner's own refusal of the case is not reached).
            (
                "Named Beside A Finer Window Flag",
                vec!["measureNames", "paneGrains"]
            ),
            // A true-or-false table calculation the named layer does not draw: DAX has no blank
            // true-or-false value for its rows.
            ("Named Beside A Window Test", vec!["booleanAcrossGrains"]),
            // A named constant beside an aggregate calculation of another formula: seen empty
            // on the unnamed layer's rows, and filled beside the same formula.
            ("Named Constant Beside A Constant", vec!["measureNames"]),
            // A header is not the marks cards: no capture shows how Tableau names its layers.
            ("Names On A Header", vec!["measureNames"]),
            ("Two Unnamed Layers", vec!["measureNames"]),
            // An unnamed layer beside a layer of Measure Values: captures disagree on which of
            // its rows hold its own measures.
            (
                "Values And Unnamed",
                vec![
                    "measureNames",
                    "measureValues",
                    "measureValuesBesideUnnamed"
                ]
            ),
            (
                "Values Beside A Measure",
                vec![
                    "measureNames",
                    "measureValues",
                    "measureValuesBesideUnnamed"
                ]
            ),
        ]
    );
    assert_eq!(layers().worksheets.len(), 25);
}

#[test]
fn measure_names_on_a_view_of_one_pane_names_its_axis_measure() {
    let plan = query(layers(), "Single Layer");
    assert_eq!(
        layer_sets(plan),
        [(
            &[0][..],
            Some("[federated.shop].[sum:Amount:qk]"),
            false,
            vec!["SUM(Amount)"]
        )]
    );
    assert_eq!(
        result_names(plan),
        ["Area", "Measure Names", "SUM(Amount)", "@grain"]
    );
    let text = dax(layers(), "Single Layer");
    assert!(
        text.contains(
            "\"Measure Names\", SWITCH([@grain], 1, \"[federated.shop].[sum:Amount:qk]\")"
        )
    );
    assert!(!text.contains("UNION"));
}

/// Tableau fills only what an unnamed layer draws: a public workbook's six layered bars of a
/// measure (named) against a target (unnamed) leave the measure null on the target's rows.
#[test]
fn a_layer_without_measure_names_on_its_card_holds_none_and_fills_what_it_draws() {
    let plan = query(layers(), "Named And Unnamed");
    assert_eq!(
        layer_sets(plan),
        [
            (
                &[1][..],
                Some("[federated.shop].[sum:Amount:qk]"),
                false,
                vec!["SUM(Amount)"]
            ),
            (&[2][..], None, false, vec!["SUM(Odd \"Value\" ]] 'q')"]),
        ]
    );
    let text = dax(layers(), "Named And Unnamed");
    // The unnamed layer's rows fall outside the switch, so their Measure Names is blank.
    assert!(
        text.contains(
            "\"Measure Names\", SWITCH([@grain], 1, \"[federated.shop].[sum:Amount:qk]\"),"
        )
    );
}

/// A target parameter on the unnamed layer's axis is that layer's column: null on the named
/// layer's rows, and the named layer's measure null on the target's.
#[test]
fn a_parameter_on_one_layer_s_axis_is_null_on_the_other_layers_rows() {
    let plan = query(layers(), "Named Beside A Target");
    assert_eq!(
        layer_sets(plan),
        [
            (
                &[1][..],
                Some("[federated.shop].[sum:Amount:qk]"),
                false,
                vec!["SUM(Amount)"]
            ),
            (&[2][..], None, false, vec![]),
        ]
    );
    assert_eq!(absent(plan), [vec!["Target"], vec![]]);
    let text = dax(layers(), "Named Beside A Target");
    assert!(text.contains("\"Target\", IF([@grain] = 1, BLANK(), 500.0),"));
    assert!(text.contains("\"@grain\", 2,\n                \"@rows\", [@rows],\n                \"@m1\", CONVERT(BLANK(), DOUBLE)"));
}

/// A dual axis of two measures with no dimension on a shelf: the first layer coloured by an
/// aggregate flag with the second layer's axis measure on its detail, the second coloured by
/// Measure Names. Tableau lists one row per layer; only the second is named, the flag is the
/// first's alone, and the second's axis measure is filled on both (a public workbook's three
/// sheets of this arrangement match Tableau in every cell this rule decides).
#[test]
fn a_layer_named_beside_a_flagged_layer_keeps_its_own_axis_measure() {
    let plan = query(layers(), "Named Beside A Flag");
    assert_eq!(
        layer_sets(plan),
        [
            (
                &[1][..],
                None,
                false,
                vec!["AVG(Amount)", "SUM(Odd \"Value\" ]] 'q')", "Any Big"]
            ),
            (
                &[2][..],
                Some("[federated.shop].[sum:Calc_Odd:qk]"),
                false,
                vec!["SUM(Odd \"Value\" ]] 'q')"]
            ),
        ]
    );
    let text = dax(layers(), "Named Beside A Flag");
    assert!(text.contains(
        "\"Measure Names\", SWITCH([@grain], 2, \"[federated.shop].[sum:Calc_Odd:qk]\"),"
    ));
    // The named layer's own axis measure is read, not blanked; the flag is blank there.
    assert!(text.contains("\"@grain\", 2,\n                \"@rows\", [@rows],\n                \"@m1\", CONVERT(BLANK(), DOUBLE),\n                \"@m2\", [@m2],\n                \"@m3\", CONVERT(BLANK(), INTEGER)"));
}

/// The unnamed layer coloured by an aggregate calculation, beside a layer that Measure Names
/// names: Tableau fills the named layer's axis measure on the unnamed layer's row too, whether
/// the calculation reads that measure or not (a public workbook's two worksheets: one reads
/// the target measure, the other two calculations that are neither layer's axis measure). The
/// deliberate violation leaves it empty there, as on a layer that fills only what it draws.
#[test]
fn an_unnamed_layer_s_aggregate_flag_fills_the_named_layer_s_axis_measure() {
    let target = "SUM(Odd \"Value\" ]] 'q')";
    for name in ["Named Beside A Reading Flag", "Named Beside A Copy Flag"] {
        let plan = query(layers(), name);
        let flag = if name.contains("Copy") {
            "Over Copy"
        } else {
            "Over"
        };
        assert_eq!(
            layer_sets(plan),
            [
                (
                    &[1][..],
                    Some("[federated.shop].[sum:Calc_Odd:qk]"),
                    false,
                    vec![target]
                ),
                (&[2][..], None, false, vec!["AVG(Amount)", target, flag]),
            ],
            "{name}"
        );
    }
    let violated = plan_fixture(LAYERS, "Layers.twb", Some(Deviation::UnnamedFlagUnfilled)).plan;
    for name in ["Named Beside A Reading Flag", "Named Beside A Copy Flag"] {
        let unnamed = &query(&violated, name).grains[1];
        assert!(unnamed.measure_names.is_none(), "{name}");
        assert!(!unnamed.measures.contains(&target.to_owned()), "{name}");
    }
}

/// The unnamed layer draws an aggregate calculation on its axis (no flag on its card), beside a
/// line that Measure Names names: Tableau fills the named layer's axis measure on the unnamed
/// layer's rows too, and leaves the calculation empty on the named layer's (a public call-centre
/// worksheet, 30 rows per layer). The deliberate violation leaves the named measure empty there.
#[test]
fn an_aggregate_calculation_on_the_unnamed_layer_s_axis_fills_the_named_axis_measure() {
    let name = "Named Beside An Axis Calculation";
    let named = "SUM(Odd \"Value\" ]] 'q')";
    assert_eq!(
        layer_sets(query(layers(), name)),
        [
            (
                &[1][..],
                Some("[federated.shop].[sum:Calc_Odd:qk]"),
                false,
                vec![named]
            ),
            (&[2][..], None, false, vec![named, "Gap"]),
        ]
    );
    let violated = plan_fixture(LAYERS, "Layers.twb", Some(Deviation::UnnamedFlagUnfilled)).plan;
    let unnamed = &query(&violated, name).grains[1];
    assert!(!unnamed.measures.contains(&named.to_owned()));
}

/// An aggregate calculation on the unnamed layer's axis that does not read the named layer's
/// axis measure, with nothing on that layer's marks card: a public worksheet leaves the named
/// measure empty on the unnamed layer's rows, where the calculation that reads it fills it, so
/// the view is refused. The deliberate violation plans it filled, as before.
#[test]
fn an_unread_aggregate_calculation_on_the_unnamed_axis_is_refused() {
    let name = "Named Beside An Axis Calculation";
    let from = "formula='700 - SUM([Calc_Odd])'";
    assert_eq!(LAYERS.matches(from).count(), 1);
    let workbook = LAYERS.replace(from, "formula='700 - SUM([Amount])'");
    let plan = plan_fixture(&workbook, "Layers.twb", None).plan;
    let ws = sheet(&plan, name);
    assert!(ws.query.is_none());
    assert_eq!(ws.blockers.len(), 1);
    assert_eq!(ws.blockers[0].construct, "measureNames");
    assert!(ws.blockers[0].message.contains("none of them reads"));
    let violated = plan_fixture(
        &workbook,
        "Layers.twb",
        Some(Deviation::UnnamedFillUndecided),
    )
    .plan;
    let unnamed = &query(&violated, name).grains[1];
    assert!(
        unnamed
            .measures
            .contains(&"SUM(Odd \"Value\" ]] 'q')".to_owned())
    );
}

/// A dual axis whose unnamed layer draws only an aggregation of a field, beside a layer Measure
/// Names names: one public worksheet lists the named layer's axis measure on the unnamed
/// layer's rows, three others leave it empty, so the view is refused. The deliberate violation
/// plans it as on separate axes, the named measure empty there (the public worksheet that
/// fills it then fails the value gate on 24 of its 48 rows).
#[test]
fn a_dual_axis_unnamed_layer_of_field_aggregations_is_refused() {
    let name = "Named And Unnamed On A Dual Axis";
    let ws = sheet(layers(), name);
    assert!(ws.query.is_none());
    assert_eq!(ws.blockers.len(), 1);
    assert_eq!(ws.blockers[0].construct, "measureNames");
    assert!(ws.blockers[0].message.contains("on a dual axis"));
    let violated = plan_fixture(LAYERS, "Layers.twb", Some(Deviation::UnnamedFillUndecided)).plan;
    assert_eq!(
        layer_sets(query(&violated, name)),
        [
            (
                &[1][..],
                Some("[federated.shop].[sum:Amount:qk]"),
                false,
                vec!["SUM(Amount)"]
            ),
            (&[2][..], None, false, vec!["SUM(Odd \"Value\" ]] 'q')"]),
        ]
    );
}

/// A named axis measure that aggregates a literal constant, beside an unnamed axis of another
/// constant: six public worksheets leave it empty on the unnamed layer's rows, where a flag
/// would fill it, so the view is refused; beside a calculation of the same formula (spaces
/// aside) two public worksheets fill it, and it is planned so. The deliberate violation plans
/// the refused view filled.
#[test]
fn a_named_constant_fills_only_beside_its_own_formula() {
    let ws = sheet(layers(), "Named Constant Beside A Constant");
    assert_eq!(ws.blockers.len(), 1);
    assert!(ws.blockers[0].message.contains("aggregates a constant"));
    assert_eq!(
        layer_sets(query(layers(), "Named Constant Beside Its Formula")),
        [
            (
                &[1][..],
                Some("[federated.shop].[usr:Calc_Zero:qk]"),
                false,
                vec!["Zero"]
            ),
            (&[2][..], None, false, vec!["Zero", "Zero Copy"]),
        ]
    );
    let violated = plan_fixture(LAYERS, "Layers.twb", Some(Deviation::UnnamedFillUndecided)).plan;
    let unnamed = &query(&violated, "Named Constant Beside A Constant").grains[1];
    assert_eq!(unnamed.measures, ["Half", "Zero"]);
}

/// A quick running total of an aggregate calculation, on the unnamed layer's axis, is a table
/// calculation and not a flag: a public worksheet leaves the named layer's axis measure empty
/// on that layer's rows.
#[test]
fn a_running_total_of_an_aggregate_calculation_is_not_a_flag() {
    let plan = query(layers(), "Named Beside A Running Calculation");
    let unnamed = &plan.grains[1];
    assert!(unnamed.measure_names.is_none());
    assert!(
        !unnamed
            .measures
            .contains(&"SUM(Odd \"Value\" ]] 'q')".to_owned())
    );
}

/// A layer Measure Names does not name, coloured by a table calculation that reads the named
/// layer's axis measure, both layers at one grouping. Tableau computes the calculation over
/// the unnamed layer's marks and leaves the named measure empty on its rows, whether the
/// calculation reads that measure or a copy of its formula (captures of public workbooks; see
/// the view-shape record). Grouped once, the calculations computed over the one grouping, then
/// selected once per layer with what that layer draws.
#[test]
fn layers_at_one_grouping_share_their_table_calculations() {
    let named = "SUM(Odd \"Value\" ]] 'q')";
    for (name, calc) in [
        ("Named Beside A Window Flag", "Peak"),
        ("Named Beside A Copy Window Flag", "Peak Copy"),
    ] {
        let plan = query(layers(), name);
        assert_eq!(
            layer_sets(plan),
            [
                (
                    &[1][..],
                    Some("[federated.shop].[sum:Calc_Odd:qk]"),
                    false,
                    vec![named]
                ),
                (&[2][..], None, false, vec!["AVG(Amount)", calc]),
            ],
            "{name}"
        );
        let text = dax(layers(), name);
        assert!(!text.contains("__grain1"), "{name}: {text}");
        assert_eq!(
            text.matches("SUMMARIZECOLUMNS(").count(),
            1,
            "{name}: {text}"
        );
        assert!(
            text.contains("MAXX(WINDOW(1, ABS, -1, ABS, __result, ORDERBY('Shop'[Area], ASC))"),
            "{name}: {text}"
        );
        // The named layer's rows leave the calculation empty, the unnamed layer's the named
        // measure.
        let (first, second) = text.split_once("\"@grain\", 1").expect("two layers");
        assert!(
            first.contains(&format!("\"{calc}\", CONVERT(BLANK(), STRING)")),
            "{name}: {text}"
        );
        assert!(
            second.contains(&format!(
                "\"{}\", CONVERT(BLANK(), DOUBLE)",
                named.replace('"', "\"\"")
            )),
            "{name}: {text}"
        );
    }
    let violated = plan_fixture(LAYERS, "Layers.twb", Some(Deviation::LayerCalcsFilled)).plan;
    for (name, calc) in [
        ("Named Beside A Window Flag", "Peak"),
        ("Named Beside A Copy Window Flag", "Peak Copy"),
    ] {
        let named_layer = &query(&violated, name).grains[0];
        assert!(named_layer.measure_names.is_some(), "{name}");
        assert!(named_layer.measures.contains(&calc.to_owned()), "{name}");
    }
}

/// Every layer named by Measure Names, one drawing an aggregate calculation that reads the
/// other's axis measure: each layer fills what it draws, as on any named layer (ten
/// worksheets of public workbooks of this form match Tableau). An unnamed layer's flag fills
/// the named layers' axis measures instead
/// (`an_unnamed_layer_s_aggregate_flag_fills_the_named_layer_s_axis_measure`).
#[test]
fn a_named_layer_s_calculation_reading_another_layer_s_measure_plans() {
    let plan = query(layers(), "Named Layers Reading Each Other");
    assert_eq!(
        layer_sets(plan),
        [
            (
                &[1][..],
                Some("[federated.shop].[sum:Calc_Odd:qk]"),
                false,
                vec!["SUM(Odd \"Value\" ]] 'q')"]
            ),
            (
                &[2][..],
                Some("[federated.shop].[avg:Amount:qk]"),
                false,
                vec!["AVG(Amount)", "Over"]
            ),
        ]
    );
}

#[test]
fn unnamed_layers_named_names_every_layer() {
    let plan = plan_fixture(LAYERS, "Layers.twb", Some(Deviation::UnnamedLayersNamed)).plan;
    let names: Vec<Option<&str>> = query(&plan, "Named And Unnamed")
        .grains
        .iter()
        .map(|g| g.measure_names.as_deref())
        .collect();
    assert_eq!(
        names,
        [
            Some("[federated.shop].[sum:Amount:qk]"),
            Some("[federated.shop].[sum:Calc_Odd:qk]")
        ]
    );
}

#[test]
fn measure_values_on_one_layer_unpivots_that_layer_s_rows_only() {
    // Beside a named layer, the members' columns go, and that layer's rows hold its name.
    let named = query(layers(), "Values And Named");
    assert_eq!(
        result_names(named),
        [
            "Area",
            "AVG(Amount)",
            "Measure Names",
            "Measure Values",
            "@grain"
        ]
    );
    assert!(
        dax(layers(), "Values And Named").contains(
            "\"Measure Names\", SWITCH([@grain], 2, \"[federated.shop].[avg:Amount:qk]\")"
        )
    );

    // A member that a named layer draws keeps its column, which that layer's rows fill (the
    // layers drawn unlike, a line and circles; drawn alike, it blocks, below).
    assert_eq!(
        result_names(query(layers(), "Values And A Named Member")),
        [
            "Area",
            "SUM(Amount)",
            "Measure Names",
            "Measure Values",
            "@grain"
        ]
    );
    let member = dax(layers(), "Values And A Named Member");
    assert!(member.contains("\"SUM(Amount)\", CONVERT(BLANK(), DOUBLE)"));
    assert!(member.contains("\"SUM(Amount)\", [@m"));
}

/// `fixtures/view_measure_layers.twb` with the worksheet "Values And Named" edited by `edits`
/// (each a text and its replacement, applied once inside that worksheet), planned under
/// `deviation`.
fn values_and_named_with(edits: &[(&str, &str)], deviation: Option<Deviation>) -> DataPlan {
    let fixture = LAYERS.replace("\r\n", "\n");
    let start = fixture.find("<worksheet name='Values And Named'>").unwrap();
    let end = start + fixture[start..].find("</worksheet>").unwrap();
    let mut text = fixture[start..end].to_owned();
    for (from, to) in edits {
        assert!(text.contains(from), "{from}");
        text = text.replacen(from, to, 1);
    }
    let fixture = format!("{}{text}{}", &fixture[..start], &fixture[end..]);
    plan_fixture(&fixture, "Layers.twb", deviation).plan
}

#[test]
fn layer_listing_guards_keep_a_raw_fold_with_measure_values_on_one_axis() {
    let plan = values_and_named_with(
        &[
            (
                "<style />",
                "<style><style-rule element='axis'>\
                 <encoding attr='space' class='1' field='[federated.shop].[Multiple Values]' \
                 field-type='quantitative' fold='true' scope='rows' type='space' />\
                 </style-rule></style>",
            ),
            (
                concat!(
                    "<pane id='2' y-axis-name='[federated.shop].[avg:Amount:qk]' y-index='1'>\n",
                    "            <view>\n",
                    "              <breakdown value='auto' />\n",
                    "            </view>\n",
                    "            <mark class='Line' />",
                ),
                "<pane id='2' y-axis-name='[federated.shop].[avg:Amount:qk]' y-index='1'>\
                 <view><breakdown value='auto' /></view><mark class='Circle' />",
            ),
        ],
        None,
    );
    let q = query(&plan, "Values And Named");
    assert_eq!(
        layer_copy_sets(q),
        [(&[1][..], vec!["Area"]), (&[2][..], vec!["Area"])]
    );
    assert!(q.grains[0].measure_values && !q.grains[1].measure_values);
}

const MIN_AMOUNT: (&str, &str) = (
    "<column-instance column='[Area]'",
    "<column-instance column='[Amount]' derivation='Min' name='[min:Amount:qk]' pivot='key' \
     type='quantitative' />\n            <column-instance column='[Area]'",
);

/// The selections of the query's final union, each the text from one `SELECTCOLUMNS(` to the
/// next.
fn selections(text: &str) -> Vec<&str> {
    let body = &text[text.find("EVALUATE").unwrap()..];
    body.split("SELECTCOLUMNS(").skip(1).collect()
}

/// Whether the grouping of grain `k` (its variable `__grain<k>`) computes `measure`.
fn grain_computes(text: &str, k: usize, measure: &str) -> bool {
    let start = text.find(&format!("VAR __grain{k} =")).unwrap();
    let rest = &text[start + 4..];
    rest[..rest.find("VAR ").unwrap_or(rest.len())].contains(measure)
}

#[test]
fn a_measure_on_the_marks_card_of_the_values_layer_fills_that_layer_s_rows() {
    let on_card = [
        MIN_AMOUNT,
        (
            "<color column='[federated.shop].[:Measure Names]' />\n            </encodings>",
            "<color column='[federated.shop].[:Measure Names]' />\n              <tooltip \
             column='[federated.shop].[min:Amount:qk]' />\n            </encodings>",
        ),
    ];
    let plan = values_and_named_with(&on_card, None);
    assert!(sheet(&plan, "Values And Named").blockers.is_empty());
    let text = dax(&plan, "Values And Named");
    let parts = selections(&text);
    assert_eq!(parts.len(), 3, "{text}");
    // One selection per member, then the named layer's.
    for member in &parts[..2] {
        assert!(member.contains("\"MIN(Amount)\", [@m"), "{text}");
    }
    // The named layer's grouping does not compute it, so its rows hold it empty.
    assert!(!grain_computes(&text, 2, "[MIN(Amount)]"), "{text}");

    // The deliberate violation: the layer of Measure Values holds only the members.
    let deviated = values_and_named_with(&on_card, Some(Deviation::ValuesLayerDrawsOnlyMembers));
    let text = dax(&deviated, "Values And Named");
    for member in &selections(&text)[..2] {
        assert!(
            member.contains("\"MIN(Amount)\", CONVERT(BLANK(), DOUBLE)"),
            "{text}"
        );
    }
}

#[test]
fn a_measure_on_the_marks_card_for_all_panes_fills_every_layer_s_rows() {
    let on_all = [
        MIN_AMOUNT,
        (
            "<mark class='Line' />\n          </pane>",
            "<mark class='Line' />\n            <encodings>\n              <tooltip \
             column='[federated.shop].[min:Amount:qk]' />\n            </encodings>\n          \
             </pane>",
        ),
    ];
    let plan = values_and_named_with(&on_all, None);
    assert!(sheet(&plan, "Values And Named").blockers.is_empty());
    let text = dax(&plan, "Values And Named");
    let parts = selections(&text);
    assert_eq!(parts.len(), 3, "{text}");
    for part in &parts {
        assert!(part.contains("\"MIN(Amount)\", [@m"), "{text}");
    }

    // Under the violation, the named layer's rows keep it and the members' rows lose it.
    let deviated = values_and_named_with(&on_all, Some(Deviation::ValuesLayerDrawsOnlyMembers));
    let text = dax(&deviated, "Values And Named");
    let parts = selections(&text);
    for member in &parts[..2] {
        assert!(
            member.contains("\"MIN(Amount)\", CONVERT(BLANK(), DOUBLE)"),
            "{text}"
        );
    }
    assert!(parts[2].contains("\"MIN(Amount)\", [@m"), "{text}");
}

#[test]
fn a_member_on_the_marks_card_of_the_values_layer_keeps_its_column() {
    let plan = values_and_named_with(
        &[(
            "<color column='[federated.shop].[:Measure Names]' />\n            </encodings>",
            "<color column='[federated.shop].[:Measure Names]' />\n              <size \
             column='[federated.shop].[sum:Amount:qk]' />\n            </encodings>",
        )],
        None,
    );
    let q = query(&plan, "Values And Named");
    assert_eq!(
        result_names(q),
        [
            "Area",
            "AVG(Amount)",
            "SUM(Amount)",
            "Measure Names",
            "Measure Values",
            "@grain"
        ]
    );
    let text = dax(&plan, "Values And Named");
    let parts = selections(&text);
    for member in &parts[..2] {
        assert!(member.contains("\"SUM(Amount)\", [@m"), "{text}");
    }
    assert!(!grain_computes(&text, 2, "[SUM(Amount)]"), "{text}");
}

#[test]
fn a_table_calculation_beside_a_layer_of_measure_values_is_computed_once_for_every_member() {
    let text = dax(layers(), "Values And A Named Window Flag");
    let parts = selections(&text);
    assert_eq!(parts.len(), 3, "{text}");
    // Every selection reads the one grouping with the calculation added.
    for part in &parts {
        assert!(part.trim_start().starts_with("__calc2,"), "{text}");
    }
    for member in &parts[..2] {
        assert!(
            member.contains("\"Peak\", CONVERT(BLANK(), STRING)"),
            "{text}"
        );
    }
    assert!(parts[0].contains("\"Measure Values\", [@m2]"), "{text}");
    assert!(parts[1].contains("\"Measure Values\", [@m3]"), "{text}");
    assert!(parts[2].contains("\"Peak\", [@t2]"), "{text}");
    assert!(
        parts[2].contains("\"Measure Values\", CONVERT(BLANK(), DOUBLE)"),
        "{text}"
    );
}

#[test]
fn a_layer_named_by_a_member_of_measure_values_blocks_when_the_layers_draw_alike() {
    // The named layer draws `sum:Amount`, a member of Measure Values, on its own axis, a line
    // like the layer of Measure Values ("Values And A Named Member" draws it as circles).
    let member_axis = [
        (
            "<pane id='2' y-axis-name='[federated.shop].[avg:Amount:qk]'",
            "<pane id='2' y-axis-name='[federated.shop].[sum:Amount:qk]'",
        ),
        (
            "<rows>([federated.shop].[Multiple Values] + [federated.shop].[avg:Amount:qk])</rows>",
            "<rows>([federated.shop].[Multiple Values] + [federated.shop].[sum:Amount:qk])</rows>",
        ),
    ];
    let plan = values_and_named_with(&member_axis, None);
    let ws = sheet(&plan, "Values And Named");
    assert!(ws.query.is_none());
    assert!(
        ws.blockers
            .iter()
            .any(|b| b.construct == "measureValuesMemberNamed"),
        "{:?}",
        ws.blockers
    );
}

#[test]
fn measure_names_on_two_layers_of_one_axis_measure_blocks_by_name() {
    let plan = values_and_named_with(
        &[
            (
                "</panes>",
                "  <pane id='3' y-axis-name='[federated.shop].[avg:Amount:qk]' y-index='2'>\n            \
                 <view>\n              <breakdown value='auto' />\n            </view>\n            \
                 <mark class='Circle' />\n            <encodings>\n              <color \
                 column='[federated.shop].[:Measure Names]' />\n            </encodings>\n          \
                 </pane>\n        </panes>",
            ),
            (
                "<rows>([federated.shop].[Multiple Values] + [federated.shop].[avg:Amount:qk])</rows>",
                "<rows>([federated.shop].[Multiple Values] + [federated.shop].[avg:Amount:qk] + \
                 [federated.shop].[avg:Amount:qk])</rows>",
            ),
        ],
        None,
    );
    let ws = sheet(&plan, "Values And Named");
    assert!(ws.query.is_none());
    // Beside it, the two constructs every unreproduced view of measure layers names.
    assert_eq!(
        ws.blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect::<Vec<_>>(),
        ["measureNames", "measureNamesSameAxis", "measureValues"]
    );
}

#[test]
fn measure_names_on_two_layers_of_one_axis_measure_without_measure_values_keeps_its_name() {
    // "Values And Named" without Measure Values: pane 1 draws `sum:Amount` unnamed, and
    // panes 2 and 3 are named layers of `avg:Amount`.
    let plan = values_and_named_with(
        &[
            (
                "<filter class='categorical' column='[federated.shop].[:Measure Names]'>\n            \
                 <groupfilter function='union' user:op='manual'>\n              \
                 <groupfilter function='member' level='[:Measure Names]' \
                 member='&quot;[federated.shop].[sum:Amount:qk]&quot;' />\n              \
                 <groupfilter function='member' level='[:Measure Names]' \
                 member='&quot;[federated.shop].[sum:Calc_Odd:qk]&quot;' />\n            \
                 </groupfilter>\n          </filter>\n          ",
                "",
            ),
            (
                "<pane id='1' y-axis-name='[federated.shop].[Multiple Values]'>\n            \
                 <view>\n              <breakdown value='auto' />\n            </view>\n            \
                 <mark class='Line' />\n            <encodings>\n              <color \
                 column='[federated.shop].[:Measure Names]' />\n            </encodings>\n          \
                 </pane>",
                "<pane id='1' y-axis-name='[federated.shop].[sum:Amount:qk]'>\n            \
                 <view>\n              <breakdown value='auto' />\n            </view>\n            \
                 <mark class='Line' />\n          </pane>",
            ),
            (
                "</panes>",
                "  <pane id='3' y-axis-name='[federated.shop].[avg:Amount:qk]' y-index='2'>\n            \
                 <view>\n              <breakdown value='auto' />\n            </view>\n            \
                 <mark class='Circle' />\n            <encodings>\n              <color \
                 column='[federated.shop].[:Measure Names]' />\n            </encodings>\n          \
                 </pane>\n        </panes>",
            ),
            (
                "<rows>([federated.shop].[Multiple Values] + [federated.shop].[avg:Amount:qk])</rows>",
                "<rows>([federated.shop].[sum:Amount:qk] + [federated.shop].[avg:Amount:qk] + \
                 [federated.shop].[avg:Amount:qk])</rows>",
            ),
        ],
        None,
    );
    let ws = sheet(&plan, "Values And Named");
    assert!(ws.query.is_none());
    let blockers: Vec<_> = ws
        .blockers
        .iter()
        .map(|b| (b.construct.as_str(), b.message.as_str()))
        .collect();
    assert_eq!(
        blockers,
        [(
            "measureNames",
            "Measure Names on layers that draw the same axis measure: what tells their rows \
             apart is not established"
        )]
    );
}

#[test]
fn a_table_calculation_along_measure_names_beside_a_layer_of_measure_values_blocks() {
    // "Values And A Named Window Flag", its calculation computed along Measure Names instead of
    // down the rows.
    let fixture = LAYERS.replace("\r\n", "\n");
    let start = fixture
        .find("<worksheet name='Values And A Named Window Flag'>")
        .unwrap();
    let from = "<table-calc ordering-type='Rows' />";
    let at = start + fixture[start..].find(from).unwrap();
    let fixture = format!(
        "{}<table-calc ordering-type='Field'>\n                <order field='[federated.shop].[:Measure Names]' />\n              </table-calc>{}",
        &fixture[..at],
        &fixture[at + from.len()..]
    );
    let plan = plan_fixture(&fixture, "Layers.twb", None).plan;
    let ws = sheet(&plan, "Values And A Named Window Flag");
    assert!(ws.query.is_none());
    assert_eq!(
        ws.blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect::<Vec<_>>(),
        ["tableCalcOrdering:measureNames"]
    );
}

fn absent(plan: &QueryPlan) -> Vec<Vec<&str>> {
    plan.grains
        .iter()
        .map(|g| g.absent.iter().map(String::as_str).collect())
        .collect()
}

#[test]
fn a_field_a_grain_does_not_show_is_null_there_though_the_grain_groups_by_its_column() {
    // A dimension and a copy of it read one column; the copy is shown by the coarser pane only.
    let copy = query(shared(), "Copy In Another Pane");
    assert_eq!(absent(copy), [vec![], vec!["Area (2)"]]);
    let text = dax(shared(), "Copy In Another Pane");
    assert!(text.contains("\"Area\", [@g1],"));
    assert!(text.contains("\"Area (2)\", IF([@grain] = 2, BLANK(), [@g1]),"));

    // Three calculations fold to one constant and share its column; each pane shows one.
    let folded = query(shared(), "One Constant In Each Pane");
    assert_eq!(
        absent(folded),
        [
            vec!["tag (constant) (2)", "tag (constant) (3)"],
            vec!["tag (constant)", "tag (constant) (2)"],
            vec!["tag (constant)", "tag (constant) (3)"]
        ]
    );
    let text = dax(shared(), "One Constant In Each Pane");
    assert!(text.contains("\"tag (constant)\", IF([@grain] IN {2, 3}, BLANK(), [@g2]),"));
    assert!(text.contains("\"tag (constant) (2)\", IF([@grain] IN {1, 2}, BLANK(), [@g2]),"));
    assert!(text.contains("\"tag (constant) (3)\", IF([@grain] IN {1, 3}, BLANK(), [@g2]),"));

    // The same with true-or-false constants: a blank in a true-or-false `IF` reads back as
    // false, so the union carries the code and the test blanks the code before decoding it.
    let tests = query(shared(), "One Test In Each Pane");
    assert_eq!(
        absent(tests),
        [
            vec!["Check One (2)", "Check One (3)"],
            vec!["Check One", "Check One (2)"],
            vec!["Check One", "Check One (3)"]
        ]
    );
    let text = dax(shared(), "One Test In Each Pane");
    assert!(text.contains(
        "\"@g2\", (VAR __k = 'Shop'[Check One] RETURN IF(ISBLANK(__k), BLANK(), IF(__k, 1, 0))),"
    ));
    assert!(text.contains(
        "\"Check One\", (VAR __k = IF([@grain] IN {2, 3}, BLANK(), [@g2]) RETURN \
         FILTER({__k = 1}, NOT(ISBLANK(__k)))),"
    ));
}

#[test]
fn shared_column_filled_fills_every_field_on_the_column_in_every_grain() {
    let plan = plan_fixture(SHARED, "Shared.twb", Some(Deviation::SharedColumnFilled)).plan;
    for name in [
        "Copy In Another Pane",
        "One Constant In Each Pane",
        "One Test In Each Pane",
        "Continuous Copy On A Card",
    ] {
        assert!(absent(query(&plan, name)).iter().all(Vec::is_empty));
        assert!(!dax(&plan, name).contains("BLANK(), [@g"));
    }
    assert!(dax(&plan, "Copy In Another Pane").contains("\"Area (2)\", [@g1],"));
}

#[test]
fn a_sort_by_a_measure_a_finer_grain_does_not_draw_blocks() {
    // Tableau left such a measure empty on the finer pane's rows 26 times and filled it once.
    let sorted = sheet(shared(), "Sorted By One Pane");
    assert!(sorted.query.is_none());
    let constructs: Vec<&str> = sorted
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(constructs, ["paneGrains"]);
    assert!(
        sorted.blockers[0]
            .message
            .contains("a pane at a finer grain does not")
    );
}

#[test]
fn a_sort_by_a_measure_one_pane_draws_blocks_where_the_other_reads_the_same_columns() {
    // The panes differ only by constants, so both group the rows by Area: Tableau was seen to
    // fill the sort measure on the other pane's rows there (seen in one census workbook).
    let sorted = sheet(shared(), "Sorted By One Pane Across Constants");
    assert!(sorted.query.is_none());
    let constructs: Vec<&str> = sorted
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(constructs, ["paneGrains"]);
    assert!(
        sorted.blockers[0]
            .message
            .contains("reads every column the drawing pane's dimensions read")
    );
}

#[test]
fn an_undrawn_sort_measure_is_listed_at_each_grain_and_a_drawn_one_on_its_panes_only() {
    // On a single-table data source Tableau lists a sort measure no pane draws on every grain's
    // rows, each at its own grain (42 worksheets, none otherwise), and leaves a varying measure
    // a finer pane draws empty on a coarser or unrelated pane's rows (17, none filled).
    let undrawn = query(shared(), "Sorted By An Undrawn Measure Across Grains");
    assert_eq!(undrawn.grains.len(), 2);
    assert!(
        undrawn
            .grains
            .iter()
            .all(|g| g.measures.contains(&"AVG(Amount)".to_owned()))
    );
    let finer = query(shared(), "Sorted By The Finer Pane Measure");
    let coarse = finer
        .grains
        .iter()
        .find(|g| g.group_by.len() == 1)
        .expect("a coarser grain");
    assert!(!coarse.measures.contains(&"SUM(Amount)".to_owned()));
}

#[test]
fn sort_measure_unfilled_leaves_an_undrawn_sort_measure_off_every_grain() {
    let plan = plan_fixture(SHARED, "Shared.twb", Some(Deviation::SortMeasureUnfilled)).plan;
    let undrawn = query(&plan, "Sorted By An Undrawn Measure Across Grains");
    assert!(
        undrawn
            .grains
            .iter()
            .all(|g| !g.measures.contains(&"AVG(Amount)".to_owned()))
    );
}

#[test]
fn finer_measure_filled_fills_a_finer_measure_on_the_coarser_rows() {
    let plan = plan_fixture(SHARED, "Shared.twb", Some(Deviation::FinerMeasureFilled)).plan;
    let sum = query(&plan, "Finer Sum On Coarser Rows");
    let coarse = sum
        .grains
        .iter()
        .find(|g| g.group_by.len() == 1)
        .expect("a coarser grain");
    assert!(coarse.measures.contains(&"SUM(Amount)".to_owned()));
}

const LITERAL_AXIS: &str = "[federated.shop].[usr:Calc_Literal_Axis:qk]";
const LITERAL_AXIS_NODE: &str = "inst:Two Panes/federated.shop/usr:Calc_Literal_Axis:qk";
const COARSE_AXIS: &str = "[federated.shop].[avg:Amount:qk]";
const FINE_CARD: &str = "<color column='[federated.shop].[none:Calc_Area_East:nk]' />";
const COARSE_CARD: &str = "<text column='[federated.shop].[avg:Amount:qk]' />";
const PANE_ROWS: &str = "<rows>[federated.shop].[none:Area:nk]</rows>";

fn literal_axis_fixture(formula: &str, datatype: &str, rows: &str, coarse_card: &str) -> String {
    let columns = format!(
        "<column caption='Literal Axis' datatype='{datatype}' name='[Calc_Literal_Axis]' \
          role='measure' type='quantitative'>\
          <calculation class='tableau' formula='{formula}' /></column>"
    );
    let instances = "<column-instance column='[Calc_Literal_Axis]' derivation='User' \
                     name='[usr:Calc_Literal_Axis:qk]' pivot='key' type='quantitative' />\
                     <column-instance column='[Calc_Literal_Axis]' derivation='Min' \
                     name='[min:Calc_Literal_Axis:qk]' pivot='key' type='quantitative' />";
    let prefix = SHARED.split_once("<worksheets>").unwrap().0;
    let prefix = prefix.replacen("<extract ", &format!("{columns}<extract "), 1);
    format!(
        "{prefix}<worksheets><worksheet name='Two Panes'><table><view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>{columns}{instances}
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
            <column-instance column='[Calc_Area_East]' derivation='None' name='[none:Calc_Area_East:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies><aggregation value='true' />
        </view><panes>
          <pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane>
          <pane id='1' x-axis-name='{LITERAL_AXIS}'><view><breakdown value='auto' /></view>
            <mark class='Bar' /><encodings>{FINE_CARD}</encodings></pane>
          <pane id='2' x-axis-name='{COARSE_AXIS}'><view><breakdown value='auto' /></view>
            <mark class='Bar' /><encodings>{coarse_card}</encodings></pane>
        </panes>{rows}<cols>({LITERAL_AXIS} + {COARSE_AXIS})</cols>
        </table></worksheet></worksheets>
        <windows><window class='worksheet' name='Two Panes' /></windows></workbook>"
    )
}

fn literal_axis_plan(xml: &str, deviation: Option<Deviation>) -> DataPlan {
    plan_fixture(xml, "Two Panes.twb", deviation).plan
}

fn sortable_literal_axis(formula: &str, datatype: &str, coarse_card: &str) -> String {
    literal_axis_fixture(formula, datatype, PANE_ROWS, coarse_card).replace(
        FINE_CARD,
        "<color column='[federated.shop].[none:Channel:nk]' />",
    )
}

fn sort_by_literal_axis(xml: &str, axis: &str) -> String {
    xml.replace(
        "<aggregation value='true' />",
        &format!(
            "<shelf-sorts><shelf-sort-v2 dimension-to-sort='[federated.shop].[none:Area:nk]' \
             direction='DESC' is-on-innermost-dimension='true' measure-to-sort-by='{axis}' \
             shelf='rows' /></shelf-sorts><aggregation value='true' />"
        ),
    )
}

#[test]
fn a_sort_by_a_literal_aggregate_drawn_at_only_one_grain_is_refused() {
    let unsorted = sortable_literal_axis("AVG(-7)", "real", COARSE_CARD);
    assert_eq!(
        query(&literal_axis_plan(&unsorted, None), "Two Panes")
            .grains
            .len(),
        2
    );
    let min_axis = "[federated.shop].[min:Calc_Literal_Axis:qk]";
    let min = sortable_literal_axis("1", "integer", COARSE_CARD).replace(LITERAL_AXIS, min_axis);
    for (xml, axis) in [(unsorted, LITERAL_AXIS), (min, min_axis)] {
        let plan = literal_axis_plan(&sort_by_literal_axis(&xml, axis), None);
        let sheet = plan
            .worksheets
            .iter()
            .find(|w| w.name == "Two Panes")
            .unwrap();
        assert!(
            sheet.query.is_none(),
            "must not plan a partially drawn constant sort measure: {axis}"
        );
        assert!(sheet.blockers.iter().any(|r| r.code.as_str() == "PLN0105"
            && r.construct == "paneGrains"
            && r.message
                == "a sort reads a constant (such as AVG(0)) that only some panes draw: whether \
                    Tableau also lists the constant on the other panes' rows is not established"));
    }
}

fn assert_sorted_axis_coverage(xml: &str, axis: &str, every_pane: bool) {
    let plan = literal_axis_plan(&sort_by_literal_axis(xml, axis), None);
    let q = query(&plan, "Two Panes");
    assert_eq!(q.grains.len(), 2);
    let measure = q
        .measures
        .iter()
        .find(|m| m.name.contains("Literal Axis"))
        .expect("project the sorted axis measure");
    for grain in &q.grains {
        assert_eq!(
            grain.measures.contains(&measure.name),
            grain.group_by.len() > 1 || every_pane
        );
    }
}

#[test]
fn a_sort_by_a_row_count_calculation_still_plans() {
    for formula in ["SUM(1)", "COUNT(1)"] {
        assert_sorted_axis_coverage(
            &sortable_literal_axis(formula, "integer", COARSE_CARD),
            LITERAL_AXIS,
            false,
        );
    }
}

#[test]
fn a_sort_by_a_row_count_instance_still_plans() {
    let axis = "[federated.shop].[sum:Calc_Literal_Axis:qk]";
    let xml = sortable_literal_axis("1", "integer", COARSE_CARD)
        .replace("derivation='Min'", "derivation='Sum'")
        .replace(
            "name='[min:Calc_Literal_Axis:qk]'",
            "name='[sum:Calc_Literal_Axis:qk]'",
        )
        .replace(LITERAL_AXIS, axis);
    assert_sorted_axis_coverage(&xml, axis, false);
}

#[test]
fn a_sort_by_a_constant_every_pane_draws_still_plans() {
    let xml = sortable_literal_axis(
        "AVG(-7)",
        "real",
        &format!("<text column='{LITERAL_AXIS}' />"),
    );
    assert_sorted_axis_coverage(&xml, LITERAL_AXIS, true);
}

fn assert_literal_axis_mask(plan: &DataPlan, coarse_keys: usize) {
    let q = query(plan, "Two Panes");
    let masks = absent(q);
    assert_eq!(q.grains.len(), 2);
    for (grain, missing) in q.grains.iter().zip(masks) {
        let coarse = grain.group_by.len() == coarse_keys;
        assert_eq!(grain.group_by.len(), coarse_keys + usize::from(!coarse));
        assert_eq!(
            grain.measures.iter().any(|m| m == "Literal Axis"),
            !coarse,
            "finer constant must be null only on the coarser rows"
        );
        assert_eq!(grain.measures.iter().any(|m| m == "AVG(Amount)"), coarse);
        assert_eq!(
            grain.group_by.iter().any(|c| c.column == "East Flag")
                && !missing.contains(&"East Flag"),
            !coarse
        );
    }
}

#[test]
fn nested_literal_axis_is_null_in_both_coarse_grain_regimes() {
    for (rows, card, keys, formula) in [
        ("", COARSE_CARD, 0, "MIN(0.5)"),
        (PANE_ROWS, "", 1, "(MIN(-(0.25)))"),
    ] {
        let xml = literal_axis_fixture(formula, "real", rows, card);
        let plan = literal_axis_plan(&xml, None);
        assert_literal_axis_mask(&plan, keys);
        if keys != 0 {
            assert!(dax(&plan, "Two Panes").contains("0.25"));
        }
    }
}

type LiteralAxisRow<'a> = (Vec<&'a str>, Option<i64>, Option<&'static str>);

fn project_literal_axis_rows<'a, K: Copy>(
    q: &QueryPlan,
    rows: &[(K, i64)],
    value_of_key: impl Fn(&str, K) -> &'a str,
    coarse_measure: &str,
) -> Vec<LiteralAxisRow<'a>> {
    let mut result = Vec::new();
    for g in &q.grains {
        let mut groups = std::collections::BTreeMap::<_, (i64, i64)>::new();
        for &(values, amount) in rows {
            let key = g
                .group_by
                .iter()
                .map(|c| value_of_key(&c.column, values))
                .collect::<Vec<_>>();
            let (total, count) = groups.entry(key).or_default();
            *total += amount;
            *count += 1;
        }
        for (key, (total, count)) in groups {
            let average = g
                .measures
                .iter()
                .any(|m| m == coarse_measure)
                .then_some(total / count);
            let constant = g
                .measures
                .iter()
                .any(|m| m == "Literal Axis")
                .then_some("0.5");
            result.push((key, average, constant));
        }
    }
    result.sort_unstable();
    result
}

#[test]
fn nested_literal_axis_preserves_one_coarse_row_to_several_finer_rows() {
    let rows = "<rows>([federated.shop].[none:Calc_Area_East:nk] * [federated.shop].[none:Year:ok])</rows>";
    let xml = literal_axis_fixture("MIN(0.5)", "real", rows, "")
        .replace(
            FINE_CARD,
            "<color column='[federated.shop].[none:Area:nk]' />",
        )
        .replace(
            "</datasource-dependencies>",
            "<column-instance column='[Year]' derivation='None' name='[none:Year:ok]' \
             pivot='key' type='ordinal' /></datasource-dependencies>",
        );
    let rows = [
        (("2024", "West"), 10),
        (("2024", "West"), 30),
        (("2024", "North"), 20),
        (("2024", "East"), 40),
        (("2025", "West"), 70),
    ];
    let materialize = |deviation| {
        let plan = literal_axis_plan(&xml, deviation);
        let q = query(&plan, "Two Panes");
        project_literal_axis_rows(
            q,
            &rows,
            |key, (year, area)| match key {
                "Year" => year,
                "Area" => area,
                "East Flag" if area == "East" => "east",
                "East Flag" => "other",
                extra => panic!("unexpected key {extra}"),
            },
            "AVG(Amount)",
        )
    };
    let ordinary = materialize(None);
    assert_eq!(
        ordinary,
        [
            (vec!["east", "2024"], Some(40), None),
            (vec!["east", "2024", "East"], None, Some("0.5")),
            (vec!["other", "2024"], Some(20), None),
            (vec!["other", "2024", "North"], None, Some("0.5")),
            (vec!["other", "2024", "West"], None, Some("0.5")),
            (vec!["other", "2025"], Some(70), None),
            (vec!["other", "2025", "West"], None, Some("0.5")),
        ]
    );
    let wrong = materialize(Some(Deviation::FinerLiteralAxisFilled));
    assert_eq!(ordinary.len(), wrong.len());
    for (before, after) in ordinary.iter().zip(wrong) {
        assert_eq!((&before.0, before.1), (&after.0, after.1));
        assert_eq!(after.2, Some("0.5"));
    }
}

#[test]
fn nested_literal_axis_preserves_other_nestedness_and_shared_axis_decisions() {
    let base = literal_axis_fixture("MIN(0.5)", "real", PANE_ROWS, "");
    let equal = base.replace(FINE_CARD, "");
    let plan = literal_axis_plan(&equal, None);
    let q = query(&plan, "Two Panes");
    assert!(q.grains.is_empty(), "equal keys are still one grain");
    assert!(q.measures.iter().any(|m| m.name == "Literal Axis"));

    let unrelated = base.replace(
        "<encodings></encodings>",
        "<encodings><lod column='[federated.shop].[none:Channel:nk]' /></encodings>",
    );
    let plan = literal_axis_plan(&unrelated, None);
    let q = query(&plan, "Two Panes");
    assert_eq!(q.grains.len(), 2);
    for grain in &q.grains {
        assert_eq!(grain.group_by.len(), 2);
        assert_eq!(
            grain.measures.iter().any(|m| m == "Literal Axis"),
            grain.group_by.iter().any(|c| c.column == "East Flag")
        );
    }
}

#[test]
fn nested_literal_axis_keeps_two_constants_on_the_finer_grain() {
    let other_axis = "[federated.shop].[usr:Calc_Second:qk]";
    let column = "<column caption='Second Axis' datatype='real' name='[Calc_Second]' \
                  role='measure' type='quantitative'>\
                  <calculation class='tableau' formula='MIN(-0.25)' /></column>";
    let xml = literal_axis_fixture("MIN(0.5)", "real", PANE_ROWS, "")
        .replacen("<extract ", &format!("{column}<extract "), 1)
        .replace(
            "</datasource-dependencies>",
            &format!(
                "{column}<column-instance column='[Calc_Second]' derivation='User' \
                 name='[usr:Calc_Second:qk]' pivot='key' type='quantitative' />\
                 </datasource-dependencies>"
            ),
        )
        .replace(
            "</panes>",
            &format!(
                "<pane id='3' x-axis-name='{other_axis}'><view><breakdown value='auto' /></view>
                 <mark class='Bar' /><encodings>{FINE_CARD}</encodings></pane></panes>"
            ),
        )
        .replace(
            &format!("({LITERAL_AXIS} + {COARSE_AXIS})"),
            &format!("({LITERAL_AXIS} + {COARSE_AXIS} + {other_axis})"),
        );
    let plan = literal_axis_plan(&xml, None);
    let q = query(&plan, "Two Panes");
    let fine = q.grains.iter().find(|g| g.group_by.len() == 2).unwrap();
    assert_eq!(fine.measures, ["Literal Axis", "Second Axis"]);
    let coarse = q.grains.iter().find(|g| g.group_by.len() == 1).unwrap();
    assert_eq!(coarse.measures, ["AVG(Amount)"]);
}

#[test]
fn nested_literal_axis_does_not_cover_names_or_a_dimension_set_apart() {
    let xml = literal_axis_fixture("MIN(0.5)", "real", PANE_ROWS, "");
    let names = xml.replace(
        FINE_CARD,
        &format!("{FINE_CARD}<lod column='[federated.shop].[:Measure Names]' />"),
    );
    let apart = xml
        .replace(
            PANE_ROWS,
            "<rows>([federated.shop].[none:Area:nk] * \
             ([federated.shop].[none:Year:qk] + [federated.shop].[sum:Amount:qk]))</rows>",
        )
        .replace(
            &format!("x-axis-name='{LITERAL_AXIS}'"),
            &format!("x-axis-name='{LITERAL_AXIS}' y-axis-name='[federated.shop].[none:Year:qk]'"),
        )
        .replace(
            &format!("x-axis-name='{COARSE_AXIS}'"),
            &format!("x-axis-name='{COARSE_AXIS}' y-axis-name='[federated.shop].[sum:Amount:qk]'"),
        )
        .replace(
            "</datasource-dependencies>",
            "<column-instance column='[Year]' derivation='None' name='[none:Year:qk]' \
             pivot='key' type='quantitative' />\
             <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' \
             pivot='key' type='quantitative' /></datasource-dependencies>",
        );
    for (xml, reason) in [(names, "measureNames"), (apart, "paneGrains")] {
        let plan = literal_axis_plan(&xml, None);
        let ws = sheet(&plan, "Two Panes");
        assert!(ws.query.is_none(), "planned despite {reason}");
        assert!(
            ws.blockers.iter().any(|b| b.construct == reason
                && (reason != "paneGrains"
                    || b.node
                        .as_ref()
                        .is_some_and(|n| n.as_str() == LITERAL_AXIS_NODE))),
            "{:?}",
            ws.blockers
        );
    }
}

#[test]
fn nested_literal_axis_fill_control_changes_only_its_coarse_cell() {
    for (rows, card, keys) in [("", COARSE_CARD, 0), (PANE_ROWS, "", 1)] {
        let xml = literal_axis_fixture("MIN(0.5)", "real", rows, card);
        let ordinary = literal_axis_plan(&xml, None);
        let wrong = literal_axis_plan(&xml, Some(Deviation::FinerLiteralAxisFilled));
        assert_literal_axis_mask(&ordinary, keys);
        let expected = query(&ordinary, "Two Panes");
        let mut actual = query(&wrong, "Two Panes").clone();
        let coarse = actual
            .grains
            .iter_mut()
            .find(|g| g.group_by.len() == keys)
            .unwrap();
        let prior = coarse.measures.len();
        coarse.measures.retain(|m| m != "Literal Axis");
        assert_eq!(coarse.measures.len() + 1, prior);
        assert_eq!(&actual, expected);
        assert_ne!(dax(&ordinary, "Two Panes"), dax(&wrong, "Two Panes"));
    }
}

#[test]
fn nested_literal_axis_keeps_unwitnessed_aggregates_refused() {
    for (formula, datatype) in [
        ("MAX(0.5)", "real"),
        ("MIN(1 + 1)", "real"),
        ("MIN(&apos;a&apos;)", "string"),
        ("MIN(#2025-01-02#)", "date"),
        ("SUM(0.5)", "real"),
        ("MIN([Amount])", "real"),
        ("MIN([Parameters].[Parameter 1])", "integer"),
        ("MIN(-(-1))", "integer"),
    ] {
        let xml = literal_axis_fixture(formula, datatype, PANE_ROWS, "");
        let plan = literal_axis_plan(&xml, None);
        let ws = sheet(&plan, "Two Panes");
        assert!(ws.query.is_none(), "{formula} planned");
        assert!(
            ws.blockers.iter().any(|b| b.construct == "paneGrains"
                && b.node
                    .as_ref()
                    .is_some_and(|n| n.as_str() == LITERAL_AXIS_NODE)),
            "{formula}: {:?}",
            ws.blockers
        );
    }
    let xml = literal_axis_fixture("0.5", "real", PANE_ROWS, "")
        .replace(LITERAL_AXIS, "[federated.shop].[min:Calc_Literal_Axis:qk]");
    let plan = literal_axis_plan(&xml, None);
    let ws = sheet(&plan, "Two Panes");
    assert!(ws.query.is_none());
    assert!(ws.blockers.iter().any(|b| b.construct == "paneGrains"
        && b.node.as_ref().is_some_and(
            |n| n.as_str() == "inst:Two Panes/federated.shop/min:Calc_Literal_Axis:qk"
        )));

    let constant = "<column name='[Constant]' datatype='real' role='measure' type='quantitative'>\
                    <calculation class='tableau' formula='0.5' /></column>";
    let xml = literal_axis_fixture("MIN([Constant])", "real", PANE_ROWS, "")
        .replacen("<extract ", &format!("{constant}<extract "), 1)
        .replace(
            "</datasource-dependencies>",
            &format!("{constant}</datasource-dependencies>"),
        );
    let plan = literal_axis_plan(&xml, None);
    let ws = sheet(&plan, "Two Panes");
    assert!(ws.query.is_none());
    assert!(ws.blockers.iter().any(|b| {
        b.construct == "paneGrains"
            && b.node
                .as_ref()
                .is_some_and(|n| n.as_str() == LITERAL_AXIS_NODE)
    }));
}

#[test]
fn nested_literal_axis_does_not_remove_the_independent_finer_lod_refusal() {
    let lod = "<column name='[Calc_Fine]' datatype='real' role='measure' type='quantitative'>\
               <calculation class='tableau' formula='AVG({FIXED [Area], [Channel]: SUM([Amount])})' />\
               </column>";
    let xml = literal_axis_fixture("MIN(0.5)", "real", PANE_ROWS, "")
        .replacen("<extract ", &format!("{lod}<extract "), 1)
        .replace(
            "</datasource-dependencies>",
            &format!(
                "{lod}<column-instance column='[Calc_Fine]' derivation='User' \
                 name='[usr:Calc_Fine:qk]' pivot='key' type='quantitative' /></datasource-dependencies>"
            ),
        )
        .replace(
            FINE_CARD,
            &format!("{FINE_CARD}<text column='[federated.shop].[usr:Calc_Fine:qk]' />"),
        );
    let plan = literal_axis_plan(&xml, None);
    let ws = sheet(&plan, "Two Panes");
    assert!(ws.query.is_none());
    assert!(
        ws.blockers.iter().any(|b| b.construct == "paneGrains"
            && b.message
                .contains("a level-of-detail value finer than the view")),
        "{:?}",
        ws.blockers
    );
}

#[test]
fn nested_literal_axis_requires_an_owned_axis_and_a_card_at_the_empty_grain() {
    let assert_refused = |label: &str, xml: &str| {
        let plan = literal_axis_plan(xml, None);
        let ws = sheet(&plan, "Two Panes");
        assert!(ws.query.is_none(), "planned despite {label}");
        assert!(
            ws.blockers.iter().any(|b| b.construct == "paneGrains"
                && b.node
                    .as_ref()
                    .is_some_and(|n| n.as_str() == LITERAL_AXIS_NODE)),
            "{label}: {:?}",
            ws.blockers
        );
    };
    assert_refused(
        "empty coarse grain without an owned card",
        &literal_axis_fixture("MIN(0.5)", "real", "", ""),
    );
    let xml = literal_axis_fixture("MIN(0.5)", "real", PANE_ROWS, "");
    let card_only = xml
        .replace(
            &format!("x-axis-name='{LITERAL_AXIS}'"),
            "x-axis-name='[federated.shop].[avg:Year:qk]'",
        )
        .replace(
            &format!("({LITERAL_AXIS} + {COARSE_AXIS})"),
            &format!("([federated.shop].[avg:Year:qk] + {COARSE_AXIS})"),
        )
        .replace(
            "</datasource-dependencies>",
            "<column-instance column='[Year]' derivation='Avg' \
             name='[avg:Year:qk]' pivot='key' type='quantitative' /></datasource-dependencies>",
        )
        .replace(
            FINE_CARD,
            &format!("{FINE_CARD}<text column='{LITERAL_AXIS}' />"),
        );
    assert_refused("literal on the finer card alone", &card_only);

    let shared = xml.replacen(
        "<encodings></encodings>",
        &format!("<encodings><text column='{LITERAL_AXIS}' /></encodings>"),
        1,
    );
    let plan = literal_axis_plan(&shared, None);
    let q = query(&plan, "Two Panes");
    assert_eq!(q.grains.len(), 2);
    assert!(
        q.grains
            .iter()
            .all(|g| g.measures.iter().any(|m| m == "Literal Axis"))
    );
}

#[test]
fn nested_literal_axis_direct_and_transitive_sort_dependencies_still_refuse() {
    let reference = "<column datatype='real' name='[Calc_Sort]' role='measure' type='quantitative'>\
                     <calculation class='tableau' formula='[Calc_Literal_Axis] + 1' /></column>";
    let older = "reads every column the drawing pane's dimensions read";
    let rule = "is not established for its kind of aggregation";
    let transitive = "[federated.shop].[usr:Calc_Sort:qk]";
    for (rows, card, sorted, using, reason) in [
        (
            "",
            COARSE_CARD,
            "none:Calc_Area_East:nk",
            LITERAL_AXIS,
            rule,
        ),
        ("", COARSE_CARD, "none:Calc_Area_East:nk", transitive, rule),
        (PANE_ROWS, "", "none:Area:nk", LITERAL_AXIS, older),
        (PANE_ROWS, "", "none:Area:nk", transitive, rule),
    ] {
        let xml = literal_axis_fixture("MIN(0.5)", "real", rows, card)
            .replacen("<extract ", &format!("{reference}<extract "), 1)
            .replace(
                "</datasource-dependencies>",
                &format!(
                    "{reference}<column-instance column='[Calc_Sort]' derivation='User' \
                     name='[usr:Calc_Sort:qk]' pivot='key' type='quantitative' />\
                     </datasource-dependencies>"
                ),
            )
            .replace(
                "<aggregation value='true' />",
                &format!(
                    "<computed-sort column='[federated.shop].[{sorted}]' direction='DESC' \
                     using='{using}' /><aggregation value='true' />"
                ),
            );
        let plan = literal_axis_plan(&xml, None);
        let ws = sheet(&plan, "Two Panes");
        assert!(
            ws.query.is_none(),
            "planned despite sort by {using} over {rows:?}"
        );
        assert!(
            ws.blockers.iter().any(|b| b.construct == "paneGrains"
                && b.message.contains(reason)
                && b.node
                    .as_ref()
                    .is_some_and(|n| n.as_str() == LITERAL_AXIS_NODE)),
            "{using} over {rows:?}: {:?}",
            ws.blockers
        );
    }
}

#[test]
fn nested_literal_axis_drawn_table_calc_refuses_at_different_grains() {
    let column = "<column datatype='integer' name='[Calc_Index]' role='measure' type='quantitative'>\
                    <calculation class='tableau' formula='INDEX()' /></column>";
    let coarse = "<text column='[federated.shop].[usr:Calc_Index:qk]' />";
    let xml = literal_axis_fixture("MIN(0.5)", "real", PANE_ROWS, coarse)
        .replacen("<extract ", &format!("{column}<extract "), 1)
        .replace(
            "</datasource-dependencies>",
            &format!(
                "{column}<column-instance column='[Calc_Index]' derivation='User' \
                     name='[usr:Calc_Index:qk]' pivot='key' type='quantitative'>\
                     <table-calc ordering-type='Field'>\
                     <order field='[federated.shop].[none:Area:nk]' />\
                     <order field='[federated.shop].[none:Calc_Area_East:nk]' />\
                     <sort direction='DESC' using='{LITERAL_AXIS}' />\
                     </table-calc></column-instance></datasource-dependencies>"
            ),
        );
    let plan = literal_axis_plan(&xml, None);
    let ws = sheet(&plan, "Two Panes");
    let refused = ws.blockers.iter().any(|b| {
        b.construct == "paneGrains"
            && b.message
                .contains("a table calculation in a view whose panes are at different grains")
    });
    assert!(
        ws.query.is_none() && refused,
        "drawn calculation at different grains: {:?}",
        ws.blockers
    );
}

fn related_literal_axis(distinct: u64, sort: Option<&str>) -> Planning {
    let source = include_str!("fixtures/relationship_lookup.twb");
    let formula = "<column caption='Literal Axis' datatype='real' name='[Calc_Literal_Axis]' \
                   role='measure' type='quantitative'>\
                   <calculation class='tableau' formula='MIN(0.5)' /></column>";
    let xml = literal_axis_fixture("MIN(0.5)", "real", "", COARSE_CARD);
    let mut pane = xml.split_once("<worksheets>").unwrap().1
        .replace("federated.shop", "federated.lookup")
        .replace("caption='Shop'", "caption='Lookup'")
        .replace("avg:Amount:qk", "avg:Units:qk")
        .replace("column='[Amount]'", "column='[Units]'")
        .replace("none:Calc_Area_East:nk", "none:Unit Cost:ok")
        .replace(
            "column='[Calc_Area_East]' derivation='None' name='[none:Unit Cost:ok]' pivot='key' type='nominal'",
            "column='[Unit Cost]' derivation='None' name='[none:Unit Cost:ok]' pivot='key' type='ordinal'",
        );
    let mut columns = formula.to_owned();
    if let Some(using) = sort {
        let sort = if using.is_empty() {
            String::new()
        } else {
            format!("<sort direction='DESC' using='{using}' />")
        };
        let sorts = "<column datatype='real' name='[Calc_Sort]' role='measure' type='quantitative'>\
                     <calculation class='tableau' formula='[Calc_Literal_Axis] + 1' /></column>\
                     <column datatype='integer' name='[Calc_Index]' role='measure' type='quantitative'>\
                     <calculation class='tableau' formula='INDEX()' /></column>";
        columns.push_str(sorts);
        pane = pane
            .replace(
                "</datasource-dependencies>",
                &format!(
                    "{sorts}<column-instance column='[Calc_Sort]' derivation='User' \
                     name='[usr:Calc_Sort:qk]' pivot='key' type='quantitative' />\
                     <column-instance column='[Calc_Index]' derivation='User' \
                     name='[usr:Calc_Index:qk]' pivot='key' type='quantitative'>\
                     <table-calc ordering-type='Field'>\
                     <order field='[federated.lookup].[none:Unit Cost:ok]' />\
                     {sort}</table-calc></column-instance></datasource-dependencies>"
                ),
            )
            .replace(
                "<aggregation value='true' />",
                "<computed-sort column='[federated.lookup].[none:Unit Cost:ok]' \
                 direction='DESC' using='[federated.lookup].[usr:Calc_Index:qk]' />\
                 <aggregation value='true' />",
            );
    }
    let prefix = source.split_once("<worksheets>").unwrap().0.replacen(
        "<extract ",
        &format!("{columns}<extract "),
        1,
    );
    let xml = format!("{prefix}<worksheets>{pane}");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Related panes.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    if let Some(using) = sort {
        let ws = &model.worksheets[0];
        let index = ws.sorts[0].using.as_ref().unwrap();
        assert!(index.as_str().ends_with("/usr:Calc_Index:qk"));
        assert!(!ws.measures.contains(index), "the sort must not be drawn");
        let calc = &model.instance(index).unwrap().table_calcs[0];
        let by = calc.sort_using.as_ref().and_then(|s| s.instance.as_ref());
        assert_eq!(
            by.and_then(|id| id.as_str().rsplit('/').next()),
            using
                .rsplit_once('.')
                .map(|(_, f)| f.trim_matches(['[', ']']))
        );
    }
    let mut names = NameMap::synthetic(&workbook);
    let binding = names.sources.get_mut("federated.lookup").unwrap();
    binding.statistics_command = Some("rayfin-migrate migrate statistics".to_owned());
    for table in &mut binding.tables {
        table.row_count = Some(if table.relation == "Sales_0A1B" { 4 } else { 3 });
    }
    let counts = |distinct| KeyCounts {
        distinct,
        null_keys: 0,
        unmatched: 0,
    };
    for (field, keys) in [("[Product ID]", 2), ("[Product ID (Catalogue)]", distinct)] {
        let column = binding.fields.get_mut(field).unwrap();
        column.distinct_count = Some(keys);
        column.null_count = Some(0);
    }
    names.set_key_counts("federated.lookup", 0, counts(2), counts(distinct));
    plan(&model, &names, &PlanOptions::default())
}

#[test]
fn nested_literal_axis_used_by_undrawn_addressing_sort_is_refused() {
    let control = related_literal_axis(3, Some(""));
    let q = query(&control.plan, "Two Panes");
    assert_eq!(q.grains.len(), 2);
    for grain in &q.grains {
        assert_eq!(
            grain.measures.iter().any(|m| m == "Literal Axis"),
            !grain.group_by.is_empty()
        );
    }
    let mut unexpected = Vec::new();
    for using in [
        "[federated.lookup].[usr:Calc_Literal_Axis:qk]",
        "[federated.lookup].[usr:Calc_Sort:qk]",
    ] {
        let planning = related_literal_axis(3, Some(using));
        let ws = sheet(&planning.plan, "Two Panes");
        if ws.query.is_some() {
            unexpected.push(using);
            continue;
        }
        assert!(
            ws.blockers.iter().any(|b| b.construct == "paneGrains"
                && b.node.as_ref().is_some_and(|node| node.as_str()
                    == "inst:Two Panes/federated.lookup/usr:Calc_Literal_Axis:qk")
                && b.message
                    .contains("is not established for its kind of aggregation")),
            "addressing sort by {using}: {:?}",
            ws.blockers
        );
    }
    assert!(
        unexpected.is_empty(),
        "planned despite addressing sort by {unexpected:?}"
    );
}

#[test]
fn nested_literal_axis_across_related_tables_plans_with_a_unique_one_side() {
    let planning = related_literal_axis(3, None);
    let q = query(&planning.plan, "Two Panes");
    assert_eq!(q.grains.len(), 2);
    let fine = q.grains.iter().find(|g| g.group_by.len() == 1).unwrap();
    assert_eq!(fine.measures, ["Literal Axis"]);
    assert_eq!(fine.group_by[0].column, "Unit Cost");
    let coarse = q.grains.iter().find(|g| g.group_by.is_empty()).unwrap();
    assert_eq!(coarse.measures, ["AVG(Units)"]);
    // Joined rows: the units of a sale and the unit cost of its product.
    let rows = [("2", 10), ("2", 20), ("5", 60)];
    assert_eq!(
        project_literal_axis_rows(
            q,
            &rows,
            |key, cost| {
                assert_eq!(key, "Unit Cost");
                cost
            },
            "AVG(Units)",
        ),
        [
            (vec![], Some(30), None),
            (vec!["2"], None, Some("0.5")),
            (vec!["5"], None, Some("0.5")),
        ]
    );
}

#[test]
fn nested_literal_axis_across_related_tables_refuses_a_repeating_one_side() {
    let planning = related_literal_axis(2, None);
    let ws = sheet(&planning.plan, "Two Panes");
    assert!(ws.query.is_none());
    let b = ws
        .blockers
        .iter()
        .find(|b| b.construct == "multipleTables")
        .unwrap();
    assert!(
        ws.blockers.iter().all(|b| b.construct != "paneGrains"),
        "{:?}",
        ws.blockers
    );
    assert!(
        b.message.contains(
            "the key [Product ID (Catalogue)] of `Products` is not unique \
             (2 distinct values on 3 rows, nulls not counted): a many-to-many relationship is not planned"
        ),
        "{b:?}"
    );
}

#[test]
fn a_finer_measure_is_null_on_coarser_rows_when_the_finer_dimension_reads_another_column() {
    // Tableau leaves a measure of the finer pane empty on the coarser pane's rows when a
    // dimension of the finer pane reads a column the coarser dimensions do not (158 public pairs,
    // none filled), whatever its kind and wherever the finer pane draws it.
    let sum = query(shared(), "Finer Sum On Coarser Rows");
    assert_eq!(sum.grains.len(), 2);
    let coarse = sum
        .grains
        .iter()
        .find(|g| g.group_by.len() == 1)
        .expect("a coarser grain");
    assert!(!coarse.measures.contains(&"SUM(Amount)".to_owned()));
    let average = query(shared(), "Finer Average On Coarser Rows");
    assert_eq!(average.grains.len(), 2);
    let ratio = query(shared(), "Finer Ratio On Coarser Rows");
    assert_eq!(ratio.grains.len(), 2);
    let card = query(shared(), "Finer Sum On A Card");
    assert_eq!(card.grains.len(), 2);
    let count = query(shared(), "Finer Count On A Card");
    assert_eq!(count.grains.len(), 2);
    let axis = query(shared(), "Finer Count On An Axis");
    assert_eq!(axis.grains.len(), 2);
    let coarse = axis
        .grains
        .iter()
        .find(|g| g.group_by.len() == 1)
        .expect("a coarser grain");
    assert!(!coarse.measures.contains(&"COUNT(Amount)".to_owned()));

    // A finer dimension computed from the coarser pane's own columns is the case Tableau was
    // seen to fill a sum on (a public KPI workbook): it still blocks.
    let derived = sheet(shared(), "Finer Sum Of A Derived Flag On Coarser Rows");
    assert!(derived.query.is_none());
    let blocks: Vec<(&str, Option<&str>)> = derived
        .blockers
        .iter()
        .map(|b| (b.construct.as_str(), b.node.as_ref().map(|n| n.as_str())))
        .collect();
    assert_eq!(
        blocks,
        [(
            "paneGrains",
            Some("inst:Finer Sum Of A Derived Flag On Coarser Rows/federated.shop/sum:Amount:qk")
        )]
    );
    assert!(
        derived.blockers[0]
            .message
            .contains("Tableau lists the sum filled")
    );
}

#[test]
fn a_count_of_a_finer_pane_is_filled_on_the_empty_grain_of_a_pane_with_no_card_measure() {
    // A donut whose hole is a pane at the empty grain drawing only its axis (two public
    // workbooks, G1 against Tableau): the count that sizes the wedges is listed on the hole's
    // row too, over all the rows; their average stays empty.
    let count = query(shared(), "Count On The Empty Grain");
    assert!(count.grains[0].group_by.is_empty());
    assert!(
        count.grains[0]
            .measures
            .contains(&"COUNT(Amount)".to_owned())
    );
    assert!(!count.grains[0].measures.contains(&"AVG(Amount)".to_owned()));
    // So is a distinct count, here a calculation that is one.
    let distinct = query(shared(), "Distinct Count On The Empty Grain");
    assert!(distinct.grains[0].measures.contains(&"Channels".to_owned()));
    // A sum that sizes the wedges stays empty there, and so does an attribute (a public donut,
    // G1 against Tableau).
    let sum = query(shared(), "Sum On The Empty Grain");
    assert!(sum.grains[0].group_by.is_empty());
    assert_eq!(sum.grains[0].measures, ["Per Channel"]);
    // Any other kind is not established.
    let min = sheet(shared(), "Minimum On The Empty Grain");
    assert!(min.query.is_none());
    assert_eq!(min.blockers.len(), 1);
    assert_eq!(min.blockers[0].construct, "paneGrains");
    assert!(
        min.blockers[0]
            .message
            .contains("not established for its kind")
    );
    // With a measure on the hole's card, the count stays empty (a public workbook).
    let beside = query(shared(), "Count Beside A Card On The Empty Grain");
    assert!(
        !beside.grains[0]
            .measures
            .contains(&"COUNT(Amount)".to_owned())
    );
    // So does a distinct count with a parameter on the hole's card (a public donut, G1 against
    // Tableau: null on the hole's row).
    let parameter = query(
        shared(),
        "Distinct Count Beside A Parameter On The Empty Grain",
    );
    assert!(parameter.grains[0].group_by.is_empty());
    assert!(
        !parameter.grains[0]
            .measures
            .contains(&"Channels".to_owned())
    );
    // With the wedges sized by the count's percent of total and the count only on size and
    // label, it stays empty too (a third public workbook, four worksheets).
    let off = query(shared(), "Count Off The Angle On The Empty Grain");
    assert!(off.grains[0].group_by.is_empty());
    assert!(!off.grains[0].measures.contains(&"COUNT(Amount)".to_owned()));

    // The deliberate violation leaves the count empty on the hole's row.
    let plan = plan_fixture(
        SHARED,
        "Shared.twb",
        Some(Deviation::EmptyGrainCountUnfilled),
    )
    .plan;
    let unfilled = query(&plan, "Count On The Empty Grain");
    assert_eq!(unfilled.grains[0].measures, ["Per Channel"]);
}

#[test]
fn the_count_on_the_empty_grain_is_filled_only_beside_a_worksheet_that_computes_it() {
    // Tableau lists the count on the hole's row only where another worksheet on the dashboard
    // computes it over all the rows under the same filters (one public worksheet: the count on
    // a dashboard with such a worksheet, null on its own tab; four public donuts with one beside
    // them filled, four without one null). The donuts above sit beside two such worksheets.
    let filled = query(shared(), "Count On The Empty Grain");
    assert!(
        filled.grains[0]
            .measures
            .contains(&"COUNT(Amount)".to_owned())
    );
    // On a dashboard without one, the count stays empty.
    let alone = query(shared(), "Count On The Empty Grain Alone");
    assert!(alone.grains[0].group_by.is_empty());
    assert_eq!(alone.grains[0].measures, ["Per Channel"]);
    // So it does beside one whose filters differ.
    let filtered = query(shared(), "Count On The Empty Grain Filtered");
    assert!(filtered.grains[0].group_by.is_empty());
    assert_eq!(filtered.grains[0].measures, ["Per Channel"]);
    // A filter that keeps every member is not in the query (a public telecom donut whose
    // filter shelf lists such a filter in another order than its neighbour's): it fills.
    let all = query(shared(), "Count On The Empty Grain Beside An All Filter");
    assert!(all.grains[0].measures.contains(&"COUNT(Amount)".to_owned()));
    // A worksheet shown on such a dashboard and on its own tab has two answers: it blocks.
    let tab = sheet(shared(), "Count On The Empty Grain On A Tab");
    assert!(tab.query.is_none());
    assert_eq!(tab.blockers.len(), 1);
    assert_eq!(tab.blockers[0].construct, "paneGrains");
    assert!(
        tab.blockers[0]
            .message
            .contains("the views that show this worksheet differ")
    );

    // The deliberate violation fills the count in every view.
    let plan = plan_fixture(
        SHARED,
        "Shared.twb",
        Some(Deviation::EmptyGrainFillUnshared),
    )
    .plan;
    for name in [
        "Count On The Empty Grain Alone",
        "Count On The Empty Grain Filtered",
        "Count On The Empty Grain On A Tab",
    ] {
        assert!(
            query(&plan, name).grains[0]
                .measures
                .contains(&"COUNT(Amount)".to_owned()),
            "{name}"
        );
    }
}

#[test]
fn a_continuous_copy_of_a_dimension_on_one_pane_is_not_a_finer_grain() {
    // A public selector (G1 against Tableau): the year discrete on the shelf and continuous on
    // one layer's label. Both read one column, so the layers group the same rows; the label is
    // null on the other layer's rows, and the sum that layer draws is not filled there.
    let copy = query(shared(), "Continuous Copy On A Card");
    assert_eq!(copy.grains.len(), 2);
    assert_eq!(absent(copy), [vec!["Year (2)"], vec![]]);
    let text = dax(shared(), "Continuous Copy On A Card");
    assert!(
        text.contains("\"Year (2)\", IF([@grain] = 1, BLANK(), [@g1]),"),
        "{text}"
    );
}

#[test]
fn each_tooltip_field_names_the_result_column_that_carries_it_on_its_pane() {
    use rfm_plan::tooltips::{TooltipPlace, TooltipValue, tooltip_fields};
    let xml = TOOLTIPS.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Tooltips.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let names = NameMap::synthetic(&workbook);
    let fields = |name: &str, deviation: Option<Deviation>| {
        let planning = plan(
            &model,
            &names,
            &PlanOptions {
                deviation,
                ..PlanOptions::default()
            },
        );
        let ws = model.worksheets.iter().find(|w| w.name == name).unwrap();
        tooltip_fields(&model, ws, query(&planning.plan, name))
            .into_iter()
            .map(|f| (f.pane, f.place, f.reference, f.value))
            .collect::<Vec<_>>()
    };
    let column = |name: &str| TooltipValue::Column { name: name.into() };
    let not_on_pane = |name: &str| TooltipValue::NotOnPane { name: name.into() };
    let text = |pane: usize, reference: &str, value: TooltipValue| {
        (pane, TooltipPlace::Text, reference.to_owned(), value)
    };

    // One pane: a shelf field and the fields its text references, a field written without a
    // derivation (the view's instance without one), a field on no shelf (not a column of the
    // summary data: Tableau drops its line) and a parameter (its value).
    assert_eq!(
        fields("Tooltip Fields", None),
        [
            (
                0,
                TooltipPlace::Shelf,
                "[avg:Amount:qk]".to_owned(),
                column("AVG(Amount)")
            ),
            text(0, "[none:Area:nk]", column("Area")),
            text(0, "[Area]", column("Area")),
            text(0, "[sum:Amount:qk]", column("SUM(Amount)")),
            text(0, "[none:Channel:nk]", TooltipValue::NotOnView),
            text(
                0,
                "[Parameter 1]",
                TooltipValue::Parameter {
                    parameter: rfm_ir::NodeId::parse("fld:Parameters/Parameter 1").unwrap(),
                }
            ),
        ]
    );
    // Panes at different grains: a field renders on a pane's marks where that pane's grain
    // carries it (the count filled on the empty grain), and not where it is null.
    let across = [
        text(1, "[none:Channel:nk]", column("Channel")),
        text(1, "[usr:Calc_Per_Channel:qk]", not_on_pane("Per Channel")),
        text(2, "[cnt:Amount:qk]", column("COUNT(Amount)")),
        text(2, "[none:Channel:nk]", not_on_pane("Channel")),
    ];
    assert_eq!(fields("Tooltip Across Grains", None), across);
    // Deliberate violation: without the fill, the count is null on the empty grain's row.
    let mut unfilled = across.clone();
    unfilled[2].3 = not_on_pane("COUNT(Amount)");
    assert_eq!(
        fields(
            "Tooltip Across Grains",
            Some(Deviation::EmptyGrainCountUnfilled)
        ),
        unfilled
    );
}

#[test]
fn a_bracket_in_a_data_source_name_is_doubled_in_every_capture_field_id() {
    // Tableau writes `name='a [b] c'` on the data source and `[a [b]] c]` in every reference
    // to it, and the capture names its columns the second way. A caption with a trailing space
    // changes nothing: the gate matches the capture by id.
    let bracketed = SHAPE
        .replace("[federated.shop]", "[shop.xls [Sheet1]] Connection]")
        .replace("'federated.shop'", "'shop.xls [Sheet1] Connection'")
        .replace("caption='Shop'", "caption='Shop '");
    let renamed = plan_fixture(&bracketed, "Shape.twb", None).plan;
    let ids = |plan: &DataPlan| -> Vec<(String, Vec<String>)> {
        plan.worksheets
            .iter()
            .map(|ws| {
                let mut ids: Vec<String> = ws
                    .query
                    .iter()
                    .flat_map(|q| {
                        q.result
                            .iter()
                            .map(|r| r.oracle_field.clone())
                            .chain(q.grains.iter().filter_map(|g| g.measure_names.clone()))
                    })
                    .collect();
                ids.retain(|id| !id.is_empty());
                (ws.name.clone(), ids)
            })
            .collect()
    };
    let expected: Vec<(String, Vec<String>)> = ids(shape())
        .into_iter()
        .map(|(ws, ids)| {
            let ids = ids
                .iter()
                .map(|id| id.replace("[federated.shop]", "[shop.xls [Sheet1]] Connection]"))
                .collect();
            (ws, ids)
        })
        .collect();
    assert!(
        expected
            .iter()
            .any(|(_, ids)| ids.iter().any(|id| id.contains("]] Connection]")))
    );
    assert_eq!(ids(&renamed), expected);
}

fn order_values() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| plan_fixture(ORDER_VALUES, "Order.twb", None))
        .plan
}

/// The result column of a header's order value: named after its measure, with no oracle field.
fn order_column<'a>(plan: &'a DataPlan, name: &str) -> &'a ResultColumn {
    let q = query(plan, name);
    let [order] = q.order_values.as_slice() else {
        panic!("{name} has {} order values", q.order_values.len());
    };
    q.result
        .iter()
        .find(|c| c.instance == order.instance)
        .unwrap_or_else(|| panic!("{name} does not return its order value"))
}

#[test]
fn a_header_sorted_by_an_aggregate_over_finer_rows_is_given_its_value_per_member() {
    let plan = order_values();
    let q = query(plan, "Count Over Finer Rows");
    let order = &q.order_values[0];
    assert!(order.header.as_str().ends_with("/none:Area:nk"));
    assert!(order.using.as_str().ends_with("/ctd:Customer:qk"));
    assert!(order.enclosing.is_empty());
    let column = order_column(plan, "Count Over Finer Rows");
    assert_eq!(column.name, "COUNTD(Customer) (order)");
    assert_eq!(column.oracle_field, "");
    // Per member of Area: Channel, finer than the header, is removed; the filters stay.
    let text = dax(plan, "Count Over Finer Rows");
    assert!(
        text.contains(
            "CALCULATE(\n            COALESCE(DISTINCTCOUNTNOBLANK('Shop'[Customer]), 0),\n            \
             REMOVEFILTERS('Shop'[Channel])\n        )"
        ),
        "{text}"
    );
    // The total of the rows is planned, without the order value.
    let rows = total(plan, "Count Over Finer Rows", TotalKind::Rows);
    let tq = rows.query.as_ref().expect("the Rows total is planned");
    assert!(tq.order_values.is_empty());
    assert!(tq.result.iter().all(|c| !c.name.ends_with("(order)")));
}

#[test]
fn a_nested_sort_is_given_its_value_per_enclosing_member() {
    let plan = order_values();
    let q = query(plan, "Nested Within Channel");
    let order = &q.order_values[0];
    assert!(order.header.as_str().ends_with("/none:Area:nk"));
    assert!(order.using.as_str().ends_with("/avg:Amount:qk"));
    let enclosing: Vec<&str> = order.enclosing.iter().map(|e| e.as_str()).collect();
    assert_eq!(enclosing.len(), 1);
    assert!(enclosing[0].ends_with("/none:Channel:nk"));
    assert_eq!(
        order_column(plan, "Nested Within Channel").name,
        "AVG(Amount) (order)"
    );
    // Per (Channel, Area): only Segment is removed.
    let text = dax(plan, "Nested Within Channel");
    assert!(
        text.contains(
            "CALCULATE(\n            AVERAGE('Shop'[Amount]),\n            \
             REMOVEFILTERS('Shop'[Segment])\n        )"
        ),
        "{text}"
    );
}

#[test]
fn no_order_value_where_the_result_already_orders_the_header_or_cannot() {
    let plan = order_values();
    // One row per member, the sort's own column; a sum, which the app sums over the member's
    // rows; a measure filter, which a value per member would not see.
    for name in [
        "Average One Row Each",
        "Average Not Returned",
        "Sum Over Finer Rows",
        "Measure Filtered",
    ] {
        let q = query(plan, name);
        assert!(q.order_values.is_empty(), "{name}: {:?}", q.order_values);
        assert!(
            q.result.iter().all(|c| !c.name.ends_with("(order)")),
            "{name}"
        );
    }
}

#[test]
fn a_header_folded_under_measure_names_is_given_its_value_per_member() {
    let plan = order_values();
    // A member of Measure Values folds into it and returns no column of its own; a measure
    // that is not a member is not returned at all. Each gets its value per member, a column
    // beside the fold that every folded row of the member carries.
    for (name, using, column) in [
        (
            "Folded By A Member",
            "/sum:Amount:qk",
            "SUM(Amount) (order)",
        ),
        (
            "Folded By An Average",
            "/avg:Amount:qk",
            "AVG(Amount) (order)",
        ),
    ] {
        let q = query(plan, name);
        let [order] = q.order_values.as_slice() else {
            panic!("{name} has {} order values", q.order_values.len());
        };
        assert!(order.header.as_str().ends_with("/none:Area:nk"), "{name}");
        assert!(order.using.as_str().ends_with(using), "{name}");
        assert_eq!(order_column(plan, name).name, column);
        assert!(
            q.result
                .iter()
                .any(|c| matches!(c.source, ResultSource::MeasureValues { .. })),
            "{name} is not folded"
        );
        assert!(sheet(plan, name).order_values_left_out.is_empty(), "{name}");
    }
}

#[test]
fn a_header_that_needs_a_value_per_member_and_gets_none_names_why() {
    let plan = order_values();
    for (name, construct) in [
        ("Measure Filtered", "orderValue:measureFilter"),
        ("Sorted By A Dimension", "orderValue:dimension"),
    ] {
        let w = sheet(plan, name);
        assert!(w.query.is_some(), "{name} is blocked: {:?}", w.blockers);
        let [left] = w.order_values_left_out.as_slice() else {
            panic!("{name}: {:?}", w.order_values_left_out);
        };
        assert_eq!(left.reason.construct, construct, "{name}");
        assert_eq!(left.reason.node.as_ref(), Some(&left.header), "{name}");
        assert!(left.header.as_str().ends_with("/none:Area:nk"), "{name}");
        assert!(query(plan, name).order_values.is_empty(), "{name}");
    }
    // A header the query's rows order, or that has its value, needs no name.
    for name in [
        "Average One Row Each",
        "Average Not Returned",
        "Sum Over Finer Rows",
        "Count Over Finer Rows",
        "Nested Within Channel",
        "Two Grains Sorted",
    ] {
        let w = sheet(plan, name);
        assert!(w.order_values_left_out.is_empty(), "{name}");
    }
}

#[test]
fn a_two_grain_average_still_names_why_its_order_is_left_out() {
    let (before, sorted) = ORDER_VALUES
        .split_once("<worksheet name='Two Grains Sorted'>")
        .unwrap();
    let sorted = sorted.replacen(
        "direction='DESC' using='[federated.shop].[sum:Amount:qk]'",
        "direction='DESC' using='[federated.shop].[avg:Amount:qk]'",
        1,
    );
    let fixture = format!("{before}<worksheet name='Two Grains Sorted'>{sorted}");
    let name = "Two Grains Sorted";
    let planning = plan_fixture(&fixture, "Order.twb", None);
    let q = query(&planning.plan, name);
    assert_eq!(q.grains.len(), 2);
    assert!(q.result.iter().any(|r| r.name == "AVG(Amount)"));
    let [note] = sheet(&planning.plan, name).order_values_left_out.as_slice() else {
        panic!("missing paneGrains note");
    };
    assert_eq!(note.reason.construct, "orderValue:paneGrains");
    assert!(note.using.as_str().ends_with("/avg:Amount:qk"));
}

#[test]
fn both_arms_of_a_donut_group_by_its_sorted_row_header() {
    let (before, donut) = ORDER_VALUES
        .split_once("<worksheet name='Two Grains Sorted'>")
        .unwrap();
    let (donut, after) = donut.split_once("</worksheet>").unwrap();
    let donut = donut
        .replacen("<mark class='Bar' />", "<mark class='Pie' />", 2)
        .replace("<mark class='Bar' />", "<mark class='Circle' />")
        .replace("<style />", "<style><style-rule element='axis'><encoding attr='space' class='1' field='[federated.shop].[avg:Amount:qk]' field-type='quantitative' fold='true' scope='cols' type='space' /></style-rule></style>")
        .replace("id='2' x-axis-name", "id='2' x-index='1' x-axis-name");
    let fixture = format!("{before}<worksheet name='Two Grains Sorted'>{donut}</worksheet>{after}");
    let planning = plan_fixture(&fixture, "Donut.twb", None);
    let name = "Two Grains Sorted";
    let q = query(&planning.plan, name);
    assert_eq!(q.grains.len(), 2);
    assert!(q.grains.iter().all(|g| {
        g.group_by.iter().any(|c| c.column == "Area")
            && g.measures.iter().any(|m| m == "SUM(Amount)")
    }));
    assert!(sheet(&planning.plan, name).order_values_left_out.is_empty());
}

#[test]
fn a_sorted_header_on_columns_needs_no_note_across_levels_of_detail() {
    let (before, sorted) = ORDER_VALUES
        .split_once("<worksheet name='Two Grains Sorted'>")
        .unwrap();
    let (sorted, after) = sorted.split_once("</worksheet>").unwrap();
    let sorted = sorted
        .replace("x-axis-name", "y-axis-name")
        .replace("<rows>", "<shelf>")
        .replace("</rows>", "</shelf>")
        .replace("<cols>", "<rows>")
        .replace("</cols>", "</rows>")
        .replace("<shelf>", "<cols>")
        .replace("</shelf>", "</cols>");
    let fixture =
        format!("{before}<worksheet name='Two Grains Sorted'>{sorted}</worksheet>{after}");
    let plan = plan_fixture(&fixture, "ColumnSort.twb", None).plan;
    let name = "Two Grains Sorted";
    assert_eq!(query(&plan, name).grains.len(), 2);
    assert!(sheet(&plan, name).order_values_left_out.is_empty());
}

#[test]
fn a_sort_on_the_marks_card_keeps_its_note_without_a_header() {
    let (before, sorted) = ORDER_VALUES
        .split_once("<worksheet name='Two Grains Sorted'>")
        .unwrap();
    let (sorted, after) = sorted.split_once("</worksheet>").unwrap();
    let detail = "<lod column='[federated.shop].[none:Area:nk]' />";
    let sorted = sorted
        .replace("<rows>[federated.shop].[none:Area:nk]</rows>", "<rows />")
        .replace("<encodings>", &format!("<encodings>{detail}"))
        .replace(
            "</pane>\n        </panes>",
            &format!("<encodings>{detail}</encodings></pane>\n        </panes>"),
        );
    let fixture =
        format!("{before}<worksheet name='Two Grains Sorted'>{sorted}</worksheet>{after}");
    let plan = plan_fixture(&fixture, "MarksCardSort.twb", None).plan;
    let name = "Two Grains Sorted";
    assert_eq!(query(&plan, name).grains.len(), 2);
    let [note] = sheet(&plan, name).order_values_left_out.as_slice() else {
        panic!("missing marks-card sort note");
    };
    assert_eq!(note.reason.construct, "orderValue:paneGrains");
}

#[test]
fn a_sort_on_the_marks_card_needs_no_value_at_one_level_of_detail() {
    let name = "Average One Row Each";
    let open = format!("<worksheet name='{name}'>");
    let (before, sorted) = ORDER_VALUES.split_once(&open).unwrap();
    let (sorted, after) = sorted.split_once("</worksheet>").unwrap();
    let detail = "<lod column='[federated.shop].[none:Area:nk]' />";
    let sorted = sorted
        .replace("<rows>[federated.shop].[none:Area:nk]</rows>", "<rows />")
        .replace(
            "</pane>",
            &format!("<encodings>{detail}</encodings></pane>"),
        );
    let fixture = format!("{before}{open}{sorted}</worksheet>{after}");
    let plan = plan_fixture(&fixture, "OneLevelMarksCardSort.twb", None).plan;
    let q = query(&plan, name);
    assert!(q.grains.is_empty());
    assert!(q.order_values.is_empty(), "{:?}", q.order_values);
    assert!(sheet(&plan, name).order_values_left_out.is_empty());
}

#[test]
fn a_header_sorted_by_itself_needs_no_value_per_member() {
    // Sorted by its own instance, a header is in the order of its own values: no column, and
    // nothing to name.
    let fixture = ORDER_VALUES.replace("\r\n", "\n");
    let (head, tail) = fixture
        .split_once("<worksheet name='Sorted By A Dimension'>")
        .unwrap();
    let tail = tail.replacen(
        "using='[federated.shop].[none:Segment:nk]'",
        "using='[federated.shop].[none:Area:nk]'",
        1,
    );
    let itself = format!("{head}<worksheet name='Sorted By A Dimension'>{tail}");
    let plan = plan_fixture(&itself, "Order.twb", None).plan;
    let w = sheet(&plan, "Sorted By A Dimension");
    assert!(w.query.is_some(), "{:?}", w.blockers);
    assert!(
        w.order_values_left_out.is_empty(),
        "{:?}",
        w.order_values_left_out
    );
    assert!(w.query.as_ref().unwrap().order_values.is_empty());
}

#[test]
fn deviation_order_value_unpartitioned_takes_one_value_over_every_member() {
    let plan = plan_fixture(
        ORDER_VALUES,
        "Order.twb",
        Some(Deviation::OrderValueUnpartitioned),
    )
    .plan;
    let text = dax(&plan, "Count Over Finer Rows");
    assert!(
        text.contains("REMOVEFILTERS('Shop'[Area], 'Shop'[Channel])"),
        "{text}"
    );
    assert_ne!(text, dax(order_values(), "Count Over Finer Rows"));
}
