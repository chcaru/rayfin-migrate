#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/filters_variants.twb`) that varies the filters a
//! worksheet can have: data source filters (members and a date range), a context filter,
//! member ranges on text and on a year, row ranges (in range, in range or null, non-null, one
//! bound, dates), measure filters on a shown and a hidden measure, null and empty member
//! lists, action filters with each clearing option, a filter control, hostile members and
//! names, members of a month/day/year date, and the variants that must block.
//!
//! The plans, the derive SQL and each DAX query are snapshot-tested; the assertions name the
//! rule each worksheet exercises, and each deliberate violation is checked to change exactly
//! what its rule governs.

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{
    DataPlan, FilterOrigin, FilterPredicate, FilterShape, Literal, QueryPlan, WorksheetPlan,
};
use rfm_ir::semantic::Stage;
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/filters_variants.twb");

fn plan_xml(xml: &str, options: &PlanOptions) -> DataPlan {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Filters.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(&resolution.model, &names, options).plan
}

fn planned(options: &PlanOptions) -> DataPlan {
    plan_xml(FIXTURE, options)
}

fn deviated(deviation: Deviation) -> DataPlan {
    planned(&PlanOptions {
        deviation: Some(deviation),
        ..PlanOptions::default()
    })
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

fn dax(plan: &DataPlan, name: &str) -> String {
    rfm_plan::dax::query(query(plan, name)).unwrap()
}

fn sql(plan: &DataPlan) -> String {
    let mut out = String::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    out
}

fn default_plan() -> DataPlan {
    planned(&PlanOptions::default())
}

fn text(value: &str) -> Literal {
    Literal::String {
        value: value.to_owned(),
    }
}

fn int(value: i64) -> Literal {
    Literal::Integer { value }
}

fn real(value: &str) -> Literal {
    Literal::Real {
        value: value.to_owned(),
    }
}

fn date(value: &str) -> Literal {
    Literal::Date {
        value: value.to_owned(),
    }
}

fn range(min: Option<Literal>, max: Option<Literal>, keep_null: bool) -> FilterPredicate {
    FilterPredicate::Range {
        min,
        max,
        keep_null,
    }
}

/// A worksheet's query filters other than those of the action inputs the dashboard's actions
/// add with nothing selected (every worksheet of the fixture's dashboard has them).
fn own_filters<'p>(plan: &'p DataPlan, name: &str) -> Vec<&'p rfm_ir::plan::QueryFilter> {
    query(plan, name)
        .filters
        .iter()
        .filter(|f| f.filter.kind() != rfm_ir::semantic::ACTION_FILTER.as_str())
        .collect()
}

/// The one query filter of a worksheet (besides the action inputs' with nothing selected).
fn only_filter(plan: &DataPlan, name: &str) -> rfm_ir::plan::QueryFilter {
    let filters = own_filters(plan, name);
    assert_eq!(filters.len(), 1, "{name}: {filters:?}");
    filters[0].clone()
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

/// The worksheets whose plan differs between two plans of the fixture.
/// The worksheets whose plans differ, apart from a blocked worksheet's hand-off, which says
/// where each of its filters is applied and so follows a deviation of the model's tables.
fn changed(a: &DataPlan, b: &DataPlan) -> Vec<String> {
    let bare = |w: &WorksheetPlan| WorksheetPlan {
        finishing: None,
        ..w.clone()
    };
    a.worksheets
        .iter()
        .zip(&b.worksheets)
        .filter(|(x, y)| bare(x) != bare(y))
        .map(|(x, _)| x.name.clone())
        .collect()
}

#[test]
fn every_variant_plans_but_those_that_must_block() {
    let plan = default_plan();
    let expected: Vec<(String, Vec<String>)> = [
        ("Backslash Member", "quotedMember"),
        ("Context Aggregate", "contextFilter"),
        ("Measure Members", "measureFilter"),
        ("Member Range Unbounded", "memberRangeFilter:bounds"),
        ("Quoted Member", "quotedMember"),
        ("Saved Action Selection", "actionFilter"),
        ("Unknown Included Values", "rangeFilter"),
    ]
    .iter()
    .map(|(w, c)| ((*w).to_owned(), vec![(*c).to_owned()]))
    .collect();
    assert_eq!(blocked(&plan), expected);
    assert_eq!(plan.worksheets.len(), 31);
}

#[test]
fn datasource_filters_are_row_filters_written_before_any_value_is_computed() {
    // Rule 1: stage 1 removes rows before everything else, so the derive step writes only the
    // rows that pass, and no query repeats the filter.
    let plan = default_plan();
    assert_eq!(plan.designs.len(), 1);
    let rows = &plan.designs[0].tables[0].row_filters;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().any(|r| r.predicate
        == FilterPredicate::NotIn {
            ranges: Vec::new(),
            values: vec![text("Internal")]
        }));
    assert!(
        rows.iter().any(
            |r| r.predicate == range(Some(date("2020-01-01")), Some(date("2024-12-31")), false)
        )
    );
    let sql = sql(&plan);
    assert!(
        sql.contains("WHERE (CAST(`channel` AS STRING) IS NULL OR NOT CAST(`channel` AS STRING) IN ('Internal'))"),
        "{sql}"
    );
    assert!(sql.contains(">= DATE'2020-01-01'"), "{sql}");
    assert!(own_filters(&plan, "Source Filtered").is_empty());
}

#[test]
fn a_datasource_filter_on_an_aggregate_or_a_text_range_blocks_every_worksheet() {
    let aggregate = FIXTURE.replace(
        "<filter class='quantitative' column='[none:Sold On:qk]' filter-group='3' included-values='in-range'>",
        "<filter class='quantitative' column='[sum:Amount:qk]' filter-group='3' included-values='in-range'>",
    );
    let text_range = FIXTURE.replace(
        "<filter class='quantitative' column='[none:Sold On:qk]' filter-group='3' included-values='in-range'>\n        <min>#2020-01-01#</min>\n        <max>#2024-12-31#</max>\n      </filter>",
        "<filter class='categorical' column='[Area]' filter-group='3'>\n        <groupfilter from='&quot;A&quot;' function='range' level='[Area]' to='&quot;M&quot;' />\n      </filter>",
    );
    let text_runs = FIXTURE.replace(
        "<filter class='quantitative' column='[none:Sold On:qk]' filter-group='3' included-values='in-range'>\n        <min>#2020-01-01#</min>\n        <max>#2024-12-31#</max>\n      </filter>",
        "<filter class='categorical' column='[Area]' filter-group='3'>\n        <groupfilter function='union'>\n          <groupfilter function='member' level='[Area]' member='&quot;Z&quot;' />\n          <groupfilter from='&quot;A&quot;' function='range' level='[Area]' to='&quot;M&quot;' />\n        </groupfilter>\n      </filter>",
    );
    for (variant, xml) in [
        ("aggregate", aggregate),
        ("text range", text_range),
        ("text runs in a list", text_runs),
    ] {
        assert_ne!(xml, FIXTURE, "{variant}: the fixture changed");
        let plan = plan_xml(&xml, &PlanOptions::default());
        for w in &plan.worksheets {
            assert!(w.query.is_none(), "{variant}: {}", w.name);
            assert!(
                w.blockers.iter().any(|b| b.construct == "datasourceFilter"),
                "{variant}: {}: {:?}",
                w.name,
                w.blockers
            );
        }
    }
}

#[test]
fn a_datasource_member_list_with_runs_of_dates_writes_each_run_as_a_closed_range() {
    let runs = FIXTURE.replace(
        "<filter class='quantitative' column='[none:Sold On:qk]' filter-group='3' included-values='in-range'>\n        <min>#2020-01-01#</min>\n        <max>#2024-12-31#</max>\n      </filter>",
        "<filter class='categorical' column='[Sold On]' filter-group='3'>\n        <groupfilter function='union'>\n          <groupfilter from='#2021-03-01#' function='range' level='[Sold On]' to='#2021-03-31#' />\n          <groupfilter function='member' level='[Sold On]' member='#2020-01-01#' />\n        </groupfilter>\n      </filter>",
    );
    assert_ne!(runs, FIXTURE);
    let plan = plan_xml(&runs, &PlanOptions::default());
    assert!(
        plan.designs[0].tables[0]
            .row_filters
            .iter()
            .any(|r| r.predicate
                == FilterPredicate::In {
                    values: vec![date("2020-01-01")],
                    ranges: vec![span(date("2021-03-01"), date("2021-03-31"))],
                })
    );
    let sql = sql(&plan);
    assert!(
        sql.contains(" IN (DATE'2020-01-01') OR (") && sql.contains(">= DATE'2021-03-01' AND "),
        "{sql}"
    );
}

#[test]
fn a_context_filter_is_a_query_filter_at_its_stage() {
    // Rule 2: without a FIXED value or a top-N filter after it, a context filter keeps the
    // same rows as a dimension filter.
    let plan = default_plan();
    let f = only_filter(&plan, "Context Members");
    assert_eq!(f.stage, Stage::ContextFilter);
    assert_eq!(
        f.predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![text("North"), text("South")]
        }
    );
    assert!(dax(&plan, "Context Members").contains("TREATAS({\"North\", \"South\"}"));
}

#[test]
fn ranges_keep_both_bounds_and_null_only_when_the_filter_says_so() {
    // Rule 3: both bounds inclusive; null fails a range unless the included values are
    // `in-range-or-null`; `non-null` is a range without bounds.
    let plan = default_plan();
    let cases = [
        (
            "Member Range Text",
            range(Some(text("Birch")), Some(text("Maple")), false),
        ),
        (
            "Member Range Year",
            range(Some(int(2021)), Some(int(2022)), false),
        ),
        (
            "Range Row",
            range(Some(real("10.0")), Some(real("500.5")), false),
        ),
        ("Range Min Only", range(Some(real("10.0")), None, false)),
        (
            "Date Range",
            range(Some(date("2021-03-01")), Some(date("2021-09-30")), false),
        ),
        (
            "Range Or Null",
            range(Some(real("1.0")), Some(real("4.0")), true),
        ),
        ("Range Non Null", range(None, None, false)),
    ];
    for (name, predicate) in cases {
        let f = only_filter(&plan, name);
        assert_eq!(f.stage, Stage::DimensionFilter, "{name}");
        assert_eq!(f.predicate, predicate, "{name}");
        assert_eq!(f.origin, FilterOrigin::Workbook, "{name}");
    }
    let text = dax(&plan, "Range Row");
    assert!(
        text.contains(">= 10") && text.contains("<= 500.5"),
        "{text}"
    );
    assert!(dax(&plan, "Range Or Null").contains("ISBLANK("));
}

#[test]
fn measure_filters_keep_the_groups_whose_aggregate_passes() {
    // Rule 4: after the measures, before table calculations: a filter over the grouped
    // result. A measure the view does not show is planned for the filter and left out.
    let plan = default_plan();
    let shown = query(&plan, "Measure Shown");
    assert_eq!(shown.measure_filters.len(), 1);
    assert_eq!(shown.measures.len(), 1);
    assert_eq!(shown.measure_filters[0].measure, shown.measures[0].name);
    assert_eq!(
        shown.measure_filters[0].predicate,
        range(Some(real("20.5")), Some(real("80.25")), false)
    );
    let hidden = query(&plan, "Measure Hidden");
    assert_eq!(hidden.measures.len(), 2, "the filtered measure is planned");
    let filtered = &hidden.measure_filters[0].measure;
    assert!(
        hidden.result.iter().all(|c| &c.name != filtered),
        "the filtered measure is not in the result: {:?}",
        hidden.result
    );
    assert_eq!(hidden.result.len(), 2);
    let non_null = query(&plan, "Measure Non Null");
    assert_eq!(
        non_null.measure_filters[0].predicate,
        range(None, None, false)
    );
    let text = dax(&plan, "Measure Hidden");
    assert!(
        text.contains("VAR __grouped =\n        SUMMARIZECOLUMNS("),
        "{text}"
    );
    assert!(text.contains("FILTER(\n            __grouped,"), "{text}");
}

#[test]
fn member_lists_read_null_and_empty_selections() {
    let plan = default_plan();
    assert_eq!(
        only_filter(&plan, "Null Include").predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Null, text("Bolt")]
        }
    );
    assert_eq!(
        only_filter(&plan, "Null Exclude").predicate,
        FilterPredicate::NotIn {
            ranges: Vec::new(),
            values: vec![Literal::Null]
        }
    );
    assert_eq!(
        only_filter(&plan, "Empty Selection").predicate,
        FilterPredicate::Empty
    );
    assert_eq!(
        only_filter(&plan, "Month Day Year").predicate,
        FilterPredicate::NotIn {
            ranges: Vec::new(),
            values: vec![date("2021-11-14"), date("2021-11-15")]
        }
    );
}

#[test]
fn an_action_filter_with_nothing_selected_follows_its_clearing_option() {
    // Decision 2: the workbook says what clearing the selection shows.
    let plan = default_plan();
    for (name, predicate) in [
        ("Action Show All", FilterPredicate::All),
        ("Action Exclude All", FilterPredicate::Empty),
        ("Action Keep Filtered", FilterPredicate::All),
    ] {
        let f = only_filter(&plan, name);
        assert_eq!(f.predicate, predicate, "{name}");
        assert!(
            matches!(&f.origin, FilterOrigin::Action { actions } if actions.len() == 1),
            "{name}: {:?}",
            f.origin
        );
    }
    let text = dax(&plan, "Action Show All");
    assert!(!text.contains("TREATAS"), "All applies nothing: {text}");
}

#[test]
fn an_action_whose_clearing_option_is_unknown_blocks() {
    let xml = FIXTURE.replace(
        "<param name='on-empty' value='none' />",
        "<param name='on-empty' value='something-new' />",
    );
    assert_ne!(xml, FIXTURE);
    let plan = plan_xml(&xml, &PlanOptions::default());
    let w = sheet(&plan, "Action Exclude All");
    assert!(w.query.is_none());
    assert!(w.blockers.iter().any(|b| b.construct == "actionFilter"));
    assert!(sheet(&plan, "Action Show All").query.is_some());
}

#[test]
fn a_filter_a_viewer_can_change_is_kept_with_its_origin() {
    let plan = default_plan();
    let f = only_filter(&plan, "Control All");
    assert_eq!(f.predicate, FilterPredicate::All);
    assert_eq!(f.origin, FilterOrigin::Control);
    assert!(f.interactive);
    // A filter that keeps every row and that nobody can change is not kept.
    assert!(own_filters(&plan, "Source Filtered").is_empty());
}

#[test]
fn a_relative_date_filter_needs_a_reading_of_the_clock_only_when_it_counts_from_today() {
    // The rule is `planner/relative_date.rs` (docs/spikes/functions.md). Unverified against
    // Tableau: no sample has a relative-date filter.
    let range = "<filter class='quantitative' column='[federated.shop].[none:Sold On:qk]' included-values='in-range'>\n            <min>#2021-03-01#</min>\n            <max>#2021-09-30#</max>\n          </filter>";
    assert!(FIXTURE.contains(range));
    for (relative, anchored) in [
        (
            "<filter class='relative-date' column='[federated.shop].[none:Sold On:qk]' first-period='-2' include-future='true' include-null='false' last-period='0' period-type='month' />",
            false,
        ),
        (
            "<filter anchor='#2021-06-15#' class='relative-date' column='[federated.shop].[none:Sold On:qk]' first-period='-1' include-future='false' include-null='false' last-period='0' period-type='quarter' />",
            true,
        ),
    ] {
        let plan = plan_xml(
            &FIXTURE.replacen(range, relative, 1),
            &PlanOptions::default(),
        );
        let w = sheet(&plan, "Date Range");
        let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
        if anchored {
            // A window from a fixed date reads no clock: it plans.
            assert!(w.query.is_some(), "{constructs:?}");
        } else {
            // A window counted from today, in a plan made without a reading of the clock.
            assert!(w.query.is_none());
            assert_eq!(constructs, ["clock:asOf"]);
        }
    }
}

#[test]
fn hostile_members_and_names_are_quoted() {
    let plan = default_plan();
    assert_eq!(
        only_filter(&plan, "Hostile Members").predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![text("It's ]] {odd} 'x'"), text("[y]")]
        }
    );
    let text = dax(&plan, "Hostile Members");
    assert!(text.contains("\"It's ]] {odd} 'x'\""), "{text}");
    assert!(text.contains("\"[y]\""), "{text}");
}

#[test]
fn each_deviation_changes_exactly_what_its_rule_governs() {
    let base = default_plan();
    let names = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

    let plan = deviated(Deviation::DatasourceFilterIgnored);
    assert!(plan.designs[0].tables[0].row_filters.is_empty());
    assert!(!sql(&plan).contains("\nWHERE"));
    assert!(changed(&base, &plan).is_empty(), "only the model table");
    let applied = |plan: &DataPlan| {
        plan.worksheets
            .iter()
            .filter_map(|w| w.finishing.as_ref())
            .flat_map(|f| &f.filters)
            .filter(|f| !f.applied_in.is_empty())
            .count()
    };
    assert!(applied(&base) > 0);
    assert_eq!(
        applied(&plan),
        0,
        "the hand-offs say the filter is applied nowhere"
    );

    let plan = deviated(Deviation::ContextFilterIgnored);
    assert_eq!(changed(&base, &plan), names(&["Context Members"]));
    assert!(own_filters(&plan, "Context Members").is_empty());

    let plan = deviated(Deviation::RangeBoundsExclusive);
    assert_eq!(
        only_filter(&plan, "Member Range Year").predicate,
        range(Some(int(2022)), Some(int(2021)), false)
    );
    assert_eq!(
        only_filter(&plan, "Date Range").predicate,
        range(Some(date("2021-03-02")), Some(date("2021-09-29")), false)
    );
    assert_eq!(
        changed(&base, &plan),
        names(&[
            "Date Range",
            "Measure Hidden",
            "Measure Shown",
            "Member Range Year",
            "Range Min Only",
            "Range Or Null",
            "Range Row",
            "Shared Range One",
            "Shared Range Two",
            "Unshared Range",
        ])
    );

    let plan = deviated(Deviation::RangeKeepsNull);
    assert_eq!(
        only_filter(&plan, "Range Row").predicate,
        range(Some(real("10.0")), Some(real("500.5")), true)
    );
    assert!(own_filters(&plan, "Range Non Null").is_empty());

    let plan = deviated(Deviation::NullMemberIgnored);
    assert_eq!(
        changed(&base, &plan),
        names(&["Null Exclude", "Null Include"])
    );
    assert_eq!(
        only_filter(&plan, "Null Include").predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![text("Bolt")]
        }
    );

    let plan = deviated(Deviation::MeasureFilterIgnored);
    assert_eq!(
        changed(&base, &plan),
        names(&[
            "Measure Hidden",
            "Measure Non Null",
            "Measure Shown",
            "Shared Range One",
            "Shared Range Two",
            "Unshared Range",
        ])
    );
    assert!(query(&plan, "Measure Shown").measure_filters.is_empty());

    // Every worksheet holding a filter that an action showing or excluding all values sets
    // with nothing selected: the saved ones, the dashboard's action inputs (in the query, or
    // deferred to the module when they keep every row), and a blocked target holding one.
    let plan = deviated(Deviation::ActionClearingInverted);
    let not_keep = |id: &str| !id.ends_with("_KEEP");
    let governed: Vec<String> = base
        .worksheets
        .iter()
        .filter(|w| {
            w.query.as_ref().is_some_and(|q| {
                q.filters.iter().any(|f| {
                    matches!(&f.origin, FilterOrigin::Action { actions }
                        if actions.iter().all(|a| not_keep(a.path())))
                })
            }) || w.module.as_ref().is_some_and(|m| {
                m.inputs.iter().any(|u| {
                    u.input
                        .strip_prefix("action:actfilter:")
                        .is_some_and(not_keep)
                })
            }) || w.blockers.iter().any(|b| b.construct == "actionFilter")
        })
        .map(|w| w.name.clone())
        .collect();
    assert!(governed.len() > 2, "{governed:?}");
    assert_eq!(changed(&base, &plan), governed);
    assert_eq!(
        only_filter(&plan, "Action Show All").predicate,
        FilterPredicate::Empty
    );
    assert_eq!(
        only_filter(&plan, "Action Exclude All").predicate,
        FilterPredicate::All
    );
}

/// The fixture with `from` replaced by `to` inside worksheet `name` only.
fn in_sheet(name: &str, from: &str, to: &str) -> String {
    let start = FIXTURE
        .find(&format!("<worksheet name='{name}'>"))
        .unwrap_or_else(|| panic!("no worksheet {name}"));
    let end = start + FIXTURE[start..].find("</worksheet>").unwrap();
    let body = &FIXTURE[start..end];
    assert!(body.contains(from), "{name}: {from}");
    format!(
        "{}{}{}",
        &FIXTURE[..start],
        body.replacen(from, to, 1),
        &FIXTURE[end..]
    )
}

const TEXT_RANGE: &str = "<groupfilter from='&quot;Birch&quot;' function='range' level='[none:Client:nk]' to='&quot;Maple&quot;' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate' />";
const YEAR_RANGE: &str = "<groupfilter from='2021' function='range' level='[yr:Sold On:ok]' to='2022' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate' />";

fn span(min: Literal, max: Literal) -> rfm_ir::plan::ValueSpan {
    rfm_ir::plan::ValueSpan { min, max }
}

#[test]
fn a_member_list_keeps_its_runs_of_members_in_one_predicate() {
    // Rule 8: a run of members in a list is a closed range of values in the list's predicate,
    // written once whatever order the list saved it in.
    let union = "<groupfilter function='union' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate'>\n<groupfilter from='&quot;Oak&quot;' function='range' level='[none:Client:nk]' to='&quot;Pine&quot;' />\n<groupfilter function='member' level='[none:Client:nk]' member='&quot;Ash&quot;' />\n<groupfilter from='&quot;Birch&quot;' function='range' level='[none:Client:nk]' to='&quot;Maple&quot;' />\n</groupfilter>";
    let plan = plan_xml(
        &in_sheet("Member Range Text", TEXT_RANGE, union),
        &PlanOptions::default(),
    );
    assert_eq!(
        only_filter(&plan, "Member Range Text").predicate,
        FilterPredicate::In {
            values: vec![text("Ash")],
            ranges: vec![
                span(text("Birch"), text("Maple")),
                span(text("Oak"), text("Pine"))
            ],
        }
    );
    let query = dax(&plan, "Member Range Text");
    assert!(query.contains("IN {\"Ash\"}"), "{query}");
    // The runs compare ranks in the declared collation, never the text itself.
    assert!(query.contains("'Shop'[Client] == \"Birch\""), "{query}");
    assert!(query.contains("'Shop'[Client] == \"Pine\""), "{query}");
    // Listed members sit beside the runs, so the form filters the pairs of value and rank.
    assert!(
        query.contains("FILTER(ALL('Shop'[Client], 'Shop'[Client (rank)]), ('Shop'[Client] IN"),
        "{query}"
    );
    assert!(
        query.contains("'Shop'[Client (rank)] <= __runEnd4"),
        "{query}"
    );
    assert!(!query.contains(">= \"Birch\""), "{query}");

    // Excluded runs of years merge, and a member inside a run is written once.
    let except = "<groupfilter function='except' user:ui-domain='database' user:ui-enumeration='exclusive' user:ui-marker='enumerate'>\n<groupfilter function='level-members' level='[yr:Sold On:ok]' />\n<groupfilter function='union'>\n<groupfilter from='2021' function='range' level='[yr:Sold On:ok]' to='2022' />\n<groupfilter function='member' level='[yr:Sold On:ok]' member='2022' />\n<groupfilter function='member' level='[yr:Sold On:ok]' member='2024' />\n<groupfilter from='2019' function='range' level='[yr:Sold On:ok]' to='2021' />\n</groupfilter>\n</groupfilter>";
    let plan = plan_xml(
        &in_sheet("Member Range Year", YEAR_RANGE, except),
        &PlanOptions::default(),
    );
    assert_eq!(
        only_filter(&plan, "Member Range Year").predicate,
        FilterPredicate::NotIn {
            values: vec![int(2024)],
            ranges: vec![span(int(2019), int(2022))],
        }
    );
    let query = dax(&plan, "Member Range Year");
    assert!(query.contains("NOT("), "{query}");

    // A list of one run is the member range itself.
    let one = "<groupfilter function='union' user:ui-enumeration='inclusive' user:ui-marker='enumerate'>\n<groupfilter from='2021' function='range' level='[yr:Sold On:ok]' to='2022' />\n</groupfilter>";
    let plan = plan_xml(
        &in_sheet("Member Range Year", YEAR_RANGE, one),
        &PlanOptions::default(),
    );
    assert_eq!(
        only_filter(&plan, "Member Range Year"),
        only_filter(&default_plan(), "Member Range Year")
    );
}

#[test]
fn a_run_of_members_needs_the_field_in_its_own_order() {
    let blocked_by = |xml: &str, name: &str| -> Vec<String> {
        let plan = plan_xml(xml, &PlanOptions::default());
        let w = sheet(&plan, name);
        assert!(w.query.is_none(), "{name} planned");
        w.blockers.iter().map(|b| b.construct.clone()).collect()
    };
    let order = vec!["memberRangeFilter:order".to_owned()];
    // Ends out of order.
    let reversed = YEAR_RANGE.replace("from='2021'", "from='2023'");
    assert_eq!(
        blocked_by(
            &in_sheet("Member Range Year", YEAR_RANGE, &reversed),
            "Member Range Year"
        ),
        order
    );
    // The data source sorts the field by hand.
    let manual = FIXTURE.replacen(
        "<extract count='-1'",
        "<default-sorts><manual-sort column='[Client]' direction='ASC'><dictionary><bucket>&quot;Maple&quot;</bucket><bucket>&quot;Birch&quot;</bucket></dictionary></manual-sort></default-sorts>\n      <extract count='-1'",
        1,
    );
    assert_eq!(blocked_by(&manual, "Member Range Text"), order);
    // A worksheet's sort of any kind leaves the run in the values' order (shown on public
    // workbooks: by hand, by a measure, from the toolbar), as does a sort by the field itself.
    for sort in [
        "<manual-sort column='[federated.shop].[none:Client:nk]' direction='ASC'><dictionary><bucket>&quot;Maple&quot;</bucket><bucket>&quot;Birch&quot;</bucket></dictionary></manual-sort>",
        "<shelf-sorts><shelf-sort-v2 dimension-to-sort='[federated.shop].[none:Client:nk]' direction='DESC' is-on-innermost-dimension='true' measure-to-sort-by='[federated.shop].[sum:Amount:qk]' shelf='rows' /></shelf-sorts>",
        "<computed-sort column='[federated.shop].[none:Client:nk]' direction='DESC' using='[federated.shop].[sum:Amount:qk]' />",
        "<computed-sort column='[federated.shop].[none:Client:nk]' direction='DESC' />",
    ] {
        let xml = in_sheet(
            "Member Range Text",
            "</datasource-dependencies>",
            &format!("</datasource-dependencies>\n          {sort}"),
        );
        let plan = plan_xml(&xml, &PlanOptions::default());
        assert_eq!(
            only_filter(&plan, "Member Range Text"),
            only_filter(&default_plan(), "Member Range Text"),
            "{sort}"
        );
    }
}

#[test]
fn a_control_over_runs_of_members_waits_for_the_app_to_read_them() {
    let control = "<groupfilter function='level-members' level='[none:Channel:nk]' user:ui-enumeration='all' user:ui-marker='enumerate' />";
    let runs = "<groupfilter function='union' user:ui-enumeration='inclusive' user:ui-marker='enumerate'>\n<groupfilter from='&quot;A&quot;' function='range' level='[none:Channel:nk]' to='&quot;F&quot;' />\n</groupfilter>";
    let plan = plan_xml(
        &in_sheet("Control All", control, runs),
        &PlanOptions::default(),
    );
    let w = sheet(&plan, "Control All");
    assert!(w.query.is_none());
    let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
    assert_eq!(constructs, ["memberFilterStage:ranges"]);
}

const CLIENT_COLLATION: &str =
    "<remote-name>Client</remote-name>\n              <collation flag='0' name='binary' />";

/// The fixture with `[Client]` declared under `collation` (none for `None`) and "Member Range
/// Text" keeping the run of clients from `from` to `to`.
fn text_run(collation: Option<&str>, from: &str, to: &str) -> String {
    let run = TEXT_RANGE
        .replace("&quot;Birch&quot;", &format!("&quot;{from}&quot;"))
        .replace("&quot;Maple&quot;", &format!("&quot;{to}&quot;"));
    let declared = match collation {
        Some(name) => format!(
            "<remote-name>Client</remote-name>\n              <collation flag='0' name='{name}' />"
        ),
        None => "<remote-name>Client</remote-name>".to_owned(),
    };
    let xml = in_sheet("Member Range Text", TEXT_RANGE, &run);
    assert!(xml.contains(CLIENT_COLLATION));
    xml.replacen(CLIENT_COLLATION, &declared, 1)
}

/// The members a span of the plan's predicate keeps when the staged rank orders `members` as
/// `collation` does: a dense rank of the distinct values, compared at the ends' ranks.
fn kept_by_rank<'m>(members: &[&'m str], collation: &str, from: &str, to: &str) -> Vec<&'m str> {
    let key = |s: &str| match collation {
        "UTF8_BINARY" => s.to_owned(),
        // The fixture's members are ASCII: a case-insensitive collation is their lower case.
        _ => s.to_lowercase(),
    };
    let mut keys: Vec<String> = members.iter().map(|m| key(m)).collect();
    keys.sort();
    keys.dedup();
    let rank = |s: &str| keys.iter().position(|k| *k == key(s)).unwrap();
    members
        .iter()
        .copied()
        .filter(|m| (rank(from)..=rank(to)).contains(&rank(m)))
        .collect()
}

#[test]
fn a_run_of_text_compares_by_the_declared_collation_not_the_models() {
    // Two members that differ in case at the second letter: in code points `CSAT` < `Calls`
    // ('S' 0x53 < 'a' 0x61), so a binary collation leaves `CSAT` outside the run from
    // `Calls` to `Escalations`, where a comparison that ignores case (the model's) keeps it.
    // The same split shows on a public workbook's capture (docs/spikes/filters.md, "Text ranges
    // and collation").
    let members = ["CSAT", "Calls", "Chats", "Emails", "Escalations", "Web"];
    let tableau = ["Calls", "Chats", "Emails", "Escalations"];
    let plan = plan_xml(
        &text_run(Some("binary"), "Calls", "Escalations"),
        &PlanOptions::default(),
    );
    let f = only_filter(&plan, "Member Range Text");
    assert_eq!(
        f.predicate,
        range(Some(text("Calls")), Some(text("Escalations")), false)
    );
    let order = f.order.expect("a run of text is compared by a rank column");
    let rank = plan.designs[0]
        .tables
        .iter()
        .flat_map(|t| &t.columns)
        .find(|c| c.name == order.column)
        .unwrap();
    let rfm_ir::plan::ColumnDefinition::Rank { collation, .. } = &rank.definition else {
        panic!("{rank:?}");
    };
    assert_eq!(collation, "UTF8_BINARY");
    assert_eq!(
        kept_by_rank(&members, collation, "Calls", "Escalations"),
        tableau
    );
    // What the model's own comparison keeps, and the form that compared it, are gone.
    assert_ne!(
        kept_by_rank(&members, "UNICODE_CI", "Calls", "Escalations"),
        tableau
    );
    let query = dax(&plan, "Member Range Text");
    assert!(!query.contains(">= \"Calls\""), "{query}");
    // Each end's rank is read once and the staged rank column is filtered to the run itself,
    // with no lookup of a value's rank (docs/performance.md, "Filter on a run of text").
    let rank_col = format!("'Shop'[{}]", order.column);
    let end = |v: &str| {
        format!("CALCULATE(MIN({rank_col}), REMOVEFILTERS('Shop'), 'Shop'[Client] == \"{v}\")")
    };
    let form = format!(
        "VAR __runEnd1 = {} VAR __runEnd2 = {} RETURN CALCULATETABLE(VALUES('Shop'[Client]), \
         REMOVEFILTERS('Shop'), FILTER(ALL({rank_col}), NOT ISBLANK({rank_col}) && \
         (ISBLANK(__runEnd1) || {rank_col} >= __runEnd1) && \
         (ISBLANK(__runEnd2) || {rank_col} <= __runEnd2)))",
        end("Calls"),
        end("Escalations")
    );
    assert!(query.contains(&form), "{query}");
    assert!(!query.contains("ALLEXCEPT"), "{query}");
    assert!(!query.contains("FILTER(ALL('Shop'[Client])"), "{query}");
    // An end that is not a member makes the filter keep a superset; the guard on the grouped
    // result refuses any row of it, before the measures are read, and the plan says so.
    assert!(!query.contains("RETURN IF(ISBLANK(__runEnd"), "{query}");
    let guard = query
        .find("IF(__runEnds1, TRUE(), ERROR(")
        .expect("the run's ends are guarded");
    assert!(query[..guard].contains("FILTER(\n            __grouped,"));
    let guards = &sheet(&plan, "Member Range Text").guards;
    assert!(
        guards
            .iter()
            .any(|g| g.kind == rfm_ir::plan::GuardKind::TextRunEnd),
        "{guards:?}"
    );
}

#[test]
fn a_run_of_text_with_no_collation_spark_can_apply_blocks_by_name() {
    let blocked_by = |xml: &str| -> Vec<String> {
        let plan = plan_xml(xml, &PlanOptions::default());
        let w = sheet(&plan, "Member Range Text");
        assert!(w.query.is_none());
        w.blockers.iter().map(|b| b.construct.clone()).collect()
    };
    assert_eq!(
        blocked_by(&text_run(None, "Birch", "Maple")),
        ["memberRangeFilter:undeclared"]
    );
    // A tailored language: its order is not the root collation's.
    assert_eq!(
        blocked_by(&text_run(Some("LSV_S2"), "Birch", "Maple")),
        ["memberRangeFilter:collation"]
    );
    // An accent-insensitive collation Spark reproduces, which differs in kind from the model's
    // accent-sensitive comparison, and under which no capture has measured how Tableau compares
    // a run: refused until one does, whatever the members. (Its column is also refused for
    // itself, by the model's rule.)
    assert_eq!(
        blocked_by(&text_run(Some("LEN_S1"), "Birch", "Maple")),
        [
            "collation:accentInsensitive",
            "memberRangeFilter:unmeasured"
        ]
    );
}

#[test]
fn a_run_of_text_under_a_case_insensitive_collation_compares_as_the_model_does() {
    // The declared collation and the model's comparison agree in kind: the run is the text
    // comparison, with no rank column and no guard on its ends. ICU's tertiary strength (the
    // default, `LEN_RUS`, and the root) orders distinct members as the secondary does unless
    // they differ only in case, which the column's statistics refuse for themselves.
    for collation in ["LEN_RUS_S2", "LEN_RUS", "LROOT"] {
        a_run_compares_as_the_model_does(collation);
    }
}

fn a_run_compares_as_the_model_does(collation: &str) {
    let plan = plan_xml(
        &text_run(Some(collation), "Birch", "Maple"),
        &PlanOptions::default(),
    );
    let w = sheet(&plan, "Member Range Text");
    assert!(w.blockers.is_empty(), "{collation}: {:?}", w.blockers);
    let f = only_filter(&plan, "Member Range Text");
    assert_eq!(
        f.predicate,
        range(Some(text("Birch")), Some(text("Maple")), false)
    );
    assert!(f.order.is_none(), "{collation}: {:?}", f.order);
    assert!(
        plan.designs[0]
            .tables
            .iter()
            .flat_map(|t| &t.columns)
            .all(|c| !matches!(c.definition, rfm_ir::plan::ColumnDefinition::Rank { .. }))
    );
    let query = dax(&plan, "Member Range Text");
    assert!(query.contains(">= \"Birch\""), "{query}");
    assert!(query.contains("<= \"Maple\""), "{query}");
    assert!(!query.contains("__runEnds"), "{query}");
    assert!(
        w.guards
            .iter()
            .all(|g| g.kind != rfm_ir::plan::GuardKind::TextRunEnd),
        "{:?}",
        w.guards
    );
}

/// The fixture with a calculated text `[Calc_Band]` (each of `labels` for one client, the last
/// otherwise) and "Member Range Text" keeping its run of values from `from` to `to`.
fn computed_text_run(labels: [&str; 3], from: &str, to: &str) -> String {
    let [a, b, other] = labels;
    let calc = format!(
        "<column caption='Client Band' datatype='string' name='[Calc_Band]' role='dimension' type='nominal'>\n        <calculation class='tableau' formula='IF [Client] = &apos;Birch&apos; THEN &apos;{a}&apos; ELSEIF [Client] = &apos;Maple&apos; THEN &apos;{b}&apos; ELSE &apos;{other}&apos; END' />\n      </column>\n      "
    );
    let xml = text_run(Some("binary"), from, to);
    let at = xml
        .find("<filter class='categorical' column='[Channel]' filter-group='2'>")
        .unwrap();
    let xml = format!("{}{calc}{}", &xml[..at], &xml[at..]);
    let start = xml.find("<worksheet name='Member Range Text'>").unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let body = xml[start..end]
        .replace(
            "<column-instance column='[Client]' derivation='None' name='[none:Client:nk]'",
            "<column-instance column='[Calc_Band]' derivation='None' name='[none:Calc_Band:nk]'",
        )
        .replace("[none:Client:nk]", "[none:Calc_Band:nk]")
        .replacen(
            "<column datatype='string' name='[Client]' role='dimension' type='nominal' />",
            &format!(
                "<column datatype='string' name='[Client]' role='dimension' type='nominal' />\n            {}",
                calc.trim_end()
            ),
            1,
        );
    format!("{}{body}{}", &xml[..start], &xml[end..])
}

#[test]
fn a_run_of_a_computed_text_plans_only_where_every_order_agrees() {
    // A group's labels: every value the text can take is known, and each order (by code point,
    // without case, ICU's root) keeps the same of them between the ends.
    let plan = plan_xml(
        &computed_text_run(["DIESEL", "PETROL", "Other"], "DIESEL", "PETROL"),
        &PlanOptions::default(),
    );
    let w = sheet(&plan, "Member Range Text");
    assert!(w.blockers.is_empty(), "{:?}", w.blockers);
    let f = only_filter(&plan, "Member Range Text");
    assert!(f.order.is_none(), "{:?}", f.order);
    let query = dax(&plan, "Member Range Text");
    assert!(query.contains(">= \"DIESEL\""), "{query}");
    // `CSAT` is before `Calls` by code point and after it without case: the orders disagree on
    // a value the text can take, and the computed text has no collation to rank it by.
    let plan = plan_xml(
        &computed_text_run(["CSAT", "Calls", "Escalations"], "Calls", "Escalations"),
        &PlanOptions::default(),
    );
    let w = sheet(&plan, "Member Range Text");
    assert!(w.query.is_none());
    let blockers: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
    assert_eq!(blockers, ["memberRangeFilter:calculation"]);
}

#[test]
fn a_range_of_text_a_control_sets_compares_by_rank_in_every_state() {
    let control = "<filter class='categorical' column='[federated.shop].[none:Channel:nk]'>\n            <groupfilter function='level-members' level='[none:Channel:nk]' user:ui-enumeration='all' user:ui-marker='enumerate' />\n          </filter>";
    let range = "<filter class='categorical' column='[federated.shop].[none:Channel:nk]'>\n            <groupfilter from='&quot;A&quot;' function='range' level='[none:Channel:nk]' to='&quot;M&quot;' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate' />\n          </filter>";
    let plan = plan_xml(
        &in_sheet("Control All", control, range),
        &PlanOptions::default(),
    );
    let w = sheet(&plan, "Control All");
    assert!(w.blockers.is_empty(), "{:?}", w.blockers);
    let f = w
        .query
        .as_ref()
        .unwrap()
        .filters
        .iter()
        .find(|f| f.column.column == "Channel")
        .unwrap();
    assert_eq!(f.input.as_ref().unwrap().shape, FilterShape::Range);
    let order = f.order.as_ref().expect("the control's range is ranked");
    // The saved state's query and the slot every other state renders compare ranks: the form
    // the app's renderer receives carries the rank column.
    let query = dax(&plan, "Control All");
    assert!(!query.contains(">= \"A\""), "{query}");
    assert!(
        query.contains(&format!("MIN('Shop'[{}])", order.column)),
        "{query}"
    );
    let module = serde_json::to_string(&w.module).unwrap();
    assert!(
        module.contains(&format!(
            "\"rank\":{{\"column\":\"'Shop'[{}]\",\"table\":\"'Shop'\"}}",
            order.column
        )),
        "{module}"
    );
}

/// The fixture with an exclusion of marks over `[Area]` and `[Client]` on "Member Range
/// Text", the tuples written as `(area, client)` member texts.
fn excluded_marks(tuples: &[(&str, &str)]) -> String {
    let group = "<group hidden='true' name='[Exclusions (Area,Client)]' name-style='unqualified' user:auto-column='exclude'>\n        <groupfilter function='crossjoin'>\n          <groupfilter function='level-members' level='[none:Area:nk]' />\n          <groupfilter function='level-members' level='[none:Client:nk]' />\n        </groupfilter>\n      </group>\n      <extract count='-1'";
    let xml = FIXTURE.replacen("<extract count='-1'", group, 1);
    let marks: String = tuples
        .iter()
        .map(|(a, c)| {
            format!(
                "<groupfilter function='crossjoin'><groupfilter function='member' level='[none:Client:nk]' member='{c}' /><groupfilter function='member' level='[none:Area:nk]' member='{a}' /></groupfilter>\n"
            )
        })
        .collect();
    let filter = format!(
        "<groupfilter function='except' user:ui-domain='database' user:ui-enumeration='exclusive' user:ui-marker='enumerate'>\n<groupfilter function='crossjoin'>\n<groupfilter function='level-members' level='[none:Area:nk]' />\n<groupfilter function='level-members' level='[none:Client:nk]' />\n</groupfilter>\n<groupfilter function='reorder-dimensionality'>\n<groupfilter function='union'>\n{marks}</groupfilter>\n</groupfilter>\n</groupfilter>"
    );
    let start = xml.find("<worksheet name='Member Range Text'>").unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let body = xml[start..end]
        .replacen(
            "<filter class='categorical' column='[federated.shop].[none:Client:nk]'>",
            "<filter class='categorical' column='[federated.shop].[Exclusions (Area,Client)]'>",
            1,
        )
        .replacen(TEXT_RANGE, &filter, 1)
        .replacen(
            "<column-instance column='[Client]'",
            "<column datatype='string' name='[Area]' role='dimension' type='nominal' />\n            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />\n            <column-instance column='[Client]'",
            1,
        );
    format!("{}{}{}", &xml[..start], body, &xml[end..])
}

#[test]
fn excluded_marks_keep_every_combination_but_theirs() {
    // Rule 9: "Exclude" on marks of two dimensions removes each mark's combination of values,
    // not each value.
    let plan = plan_xml(
        &excluded_marks(&[
            ("&quot;South&quot;", "&quot;Oak&quot;"),
            ("&quot;North&quot;", "&quot;Birch&quot;"),
        ]),
        &PlanOptions::default(),
    );
    let f = only_filter(&plan, "Member Range Text");
    assert_eq!(f.origin, FilterOrigin::Workbook);
    let FilterPredicate::Tuples {
        with,
        rows,
        exclude,
    } = &f.predicate
    else {
        panic!("{:?}", f.predicate);
    };
    assert!(*exclude);
    assert_eq!(with.len(), 1);
    assert_eq!(
        rows,
        &vec![
            vec![text("North"), text("Birch")],
            vec![text("South"), text("Oak")]
        ]
    );
    let query = dax(&plan, "Member Range Text");
    assert!(query.contains("NOT(("), "{query}");
    assert!(
        query.contains("IN {(\"North\", \"Birch\"), (\"South\", \"Oak\")}"),
        "{query}"
    );

    // A null in a mark is not yet shown to be compared as Tableau compares it.
    let plan = plan_xml(
        &excluded_marks(&[("%null%", "&quot;Oak&quot;")]),
        &PlanOptions::default(),
    );
    let w = sheet(&plan, "Member Range Text");
    assert!(w.query.is_none());
    let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
    assert_eq!(constructs, ["nullMember"]);
}

/// `view_table_calcs.twb` with an exclusion of the mark `(North, Web)` over `[Area]` and
/// `[Channel]` on "Share Within Area", followed by `more` filters.
fn share_within_area_excluding_a_mark(more: &str) -> String {
    let xml = include_str!("fixtures/view_table_calcs.twb").replace("\r\n", "\n");
    let group = "<group hidden='true' name='[Exclusions (Area,Channel)]' name-style='unqualified' user:auto-column='exclude'>\n        <groupfilter function='crossjoin'>\n          <groupfilter function='level-members' level='[none:Area:nk]' />\n          <groupfilter function='level-members' level='[none:Channel:nk]' />\n        </groupfilter>\n      </group>\n      <extract count='-1'";
    let xml = xml.replacen("<extract count='-1'", group, 1);
    let filter = format!(
        "<filter class='categorical' column='[federated.shop].[Exclusions (Area,Channel)]'>\n<groupfilter function='except' user:ui-domain='database' user:ui-enumeration='exclusive' user:ui-marker='enumerate'>\n<groupfilter function='crossjoin'>\n<groupfilter function='level-members' level='[none:Area:nk]' />\n<groupfilter function='level-members' level='[none:Channel:nk]' />\n</groupfilter>\n<groupfilter function='reorder-dimensionality'>\n<groupfilter function='union'>\n<groupfilter function='crossjoin'><groupfilter function='member' level='[none:Channel:nk]' member='&quot;Web&quot;' /><groupfilter function='member' level='[none:Area:nk]' member='&quot;North&quot;' /></groupfilter>\n</groupfilter>\n</groupfilter>\n</groupfilter>\n</filter>\n{more}          <aggregation value='true' />"
    );
    let start = xml.find("<worksheet name='Share Within Area'>").unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let body = xml[start..end].replacen("<aggregation value='true' />", &filter, 1);
    format!("{}{}{}", &xml[..start], body, &xml[end..])
}

#[test]
fn a_total_that_removes_one_column_of_excluded_marks_keeps_the_whole_exclusion() {
    // Rule 9 beside a total: dimension filters apply before table calculations, so a total
    // that removes `[Channel]` sees the exclusion of `(Area, Channel)` marks whole. The
    // exclusion is reapplied in the total, not left to what removing one column leaves of it,
    // and intersected with the cell's `[Area]`, which the total keeps, not put in its place.
    let plan = plan_xml(
        &share_within_area_excluding_a_mark(""),
        &PlanOptions::default(),
    );

    let q = query(&plan, "Share Within Area");
    let [f] = &q.filters[..] else {
        panic!("{:?}", q.filters);
    };
    assert!(
        matches!(&f.predicate, FilterPredicate::Tuples { exclude: true, .. }),
        "{:?}",
        f.predicate
    );
    let text = dax(&plan, "Share Within Area");
    let total = text
        .split("MEASURE ")
        .find(|m| m.contains("REMOVEFILTERS('Shop'[Channel])"))
        .unwrap_or_else(|| panic!("{text}"));
    let reapplied = total
        .split("KEEPFILTERS(")
        .nth(1)
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        reapplied.contains("NOT(('Shop'[Area], 'Shop'[Channel]) IN {(\"North\", \"Web\")})"),
        "{text}"
    );
}

#[test]
fn a_total_that_removes_one_column_of_excluded_marks_beside_another_filter_blocks() {
    // The query applies the view's filters together, so it keeps another filter's column only
    // on the values that occur with the cell's member of the removed column; a total that
    // removes one column of the exclusion then misses the rows of the others. It blocks by
    // name until a form that lifts that is approved.
    let area = "<filter class='categorical' column='[federated.shop].[none:Area:nk]'>\n<groupfilter function='union' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate'>\n<groupfilter function='member' level='[none:Area:nk]' member='&quot;North&quot;' />\n<groupfilter function='member' level='[none:Area:nk]' member='&quot;South&quot;' />\n</groupfilter>\n</filter>\n";
    let plan = plan_xml(
        &share_within_area_excluding_a_mark(area),
        &PlanOptions::default(),
    );
    let w = sheet(&plan, "Share Within Area");
    assert!(w.query.is_none());
    let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
    assert_eq!(constructs, ["tableCalcTotalTuple"]);
}

/// `view_table_calcs.twb` with the set `[Channel Out]` (every channel but `Phone`) and, in the
/// worksheet `sheet`, the filter `filter`.
fn table_calcs_with(sheet: &str, filter: &str) -> String {
    let xml = include_str!("fixtures/view_table_calcs.twb").replace("\r\n", "\n");
    let set = "<group caption='Channel Out' name='[Channel Out]' name-style='unqualified' user:ui-builder='filter-group'>\n<groupfilter function='except' user:ui-domain='database' user:ui-enumeration='exclusive' user:ui-marker='enumerate'>\n<groupfilter function='level-members' level='[Channel]' />\n<groupfilter function='member' level='[Channel]' member='&quot;Phone&quot;' />\n</groupfilter>\n</group>\n      <extract count='-1'";
    let xml = xml.replacen("<extract count='-1'", set, 1);
    let start = xml
        .find(&format!("<worksheet name='{sheet}'>"))
        .unwrap_or_else(|| panic!("no worksheet {sheet}"));
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let body = xml[start..end].replacen(
        "<aggregation value='true' />",
        &format!("{filter}\n          <aggregation value='true' />"),
        1,
    );
    format!("{}{}{}", &xml[..start], body, &xml[end..])
}

/// A filter on the set `[Channel Out]`, in context or not.
fn channel_set_filter(context: bool) -> String {
    let context = if context { " context='true'" } else { "" };
    format!(
        "<filter class='categorical' column='[federated.shop].[Channel Out]'{context} />\n<slices>\n<column>[federated.shop].[Channel Out]</column>\n</slices>"
    )
}

/// A member filter in context on `[Channel]` that removes `Phone`.
const CHANNEL_CONTEXT_FILTER: &str = "<filter class='categorical' column='[federated.shop].[none:Channel:nk]' context='true'>\n<groupfilter function='except' user:ui-domain='database' user:ui-enumeration='exclusive' user:ui-marker='enumerate'>\n<groupfilter function='level-members' level='[none:Channel:nk]' />\n<groupfilter function='member' level='[none:Channel:nk]' member='&quot;Phone&quot;' />\n</groupfilter>\n</filter>\n<slices>\n<column>[federated.shop].[none:Channel:nk]</column>\n</slices>";

/// A top-2 filter on `level` (a column instance) by `SUM([Amount])`.
fn top_two(level: &str) -> String {
    format!(
        "<filter class='categorical' column='[federated.shop].[{level}]'>\n<groupfilter count='2' end='top' function='end' units='records' user:ui-marker='end' user:ui-top-by-field='true'>\n<groupfilter direction='DESC' expression='SUM([Amount])' function='order' user:ui-marker='order'>\n<groupfilter function='level-members' level='[{level}]' user:ui-enumeration='all' user:ui-marker='enumerate' />\n</groupfilter>\n</groupfilter>\n</filter>\n<slices>\n<column>[federated.shop].[{level}]</column>\n</slices>"
    )
}

/// The measure of a planned worksheet that removes `'Shop'[Channel]`: its percent of total's
/// total.
fn channel_total(plan: &DataPlan, name: &str) -> String {
    let text = dax(plan, name);
    text.split("MEASURE ")
        .find(|m| m.contains("REMOVEFILTERS('Shop'[Channel])"))
        .unwrap_or_else(|| panic!("{text}"))
        .to_owned()
}

#[test]
fn a_total_reapplies_the_context_and_dimension_filters_on_the_columns_it_removes() {
    // Order of operations: context filters (stage 2) and dimension filters (stage 4) apply
    // before table calculations (stage 7), so the total of a percent of total is taken over
    // the members they keep. `Share Within Area`'s total removes its addressing `[Channel]`
    // from the filter context, and with it every filter on `[Channel]`; each is reapplied,
    // whatever kind of filter it is. Without it the total counts `Phone`, which no mark shows,
    // and every share is too small (a donut in one census workbook: a set in context on one
    // dimension, 15 of 16 shares wrong).
    let cases = [
        (CHANNEL_CONTEXT_FILTER.to_owned(), Stage::ContextFilter),
        (channel_set_filter(true), Stage::ContextFilter),
        (channel_set_filter(false), Stage::DimensionFilter),
    ];
    for (filter, stage) in &cases {
        let xml = table_calcs_with("Share Within Area", filter);
        let plan = plan_xml(&xml, &PlanOptions::default());
        let q = query(&plan, "Share Within Area");
        let [f] = &q.filters[..] else {
            panic!("{:?}", q.filters);
        };
        assert_eq!(f.stage, *stage, "{filter}");
        let total = channel_total(&plan, "Share Within Area");
        assert!(total.contains("\"Phone\""), "{filter}\n{total}");

        // The deliberate violation keeps only the dimension filters in the total.
        let plan = plan_xml(
            &xml,
            &PlanOptions {
                deviation: Some(Deviation::TotalKeepsDimensionFiltersOnly),
                ..PlanOptions::default()
            },
        );
        let total = channel_total(&plan, "Share Within Area");
        assert_eq!(
            total.contains("\"Phone\""),
            *stage == Stage::DimensionFilter,
            "{filter}\n{total}"
        );
    }
}

#[test]
fn a_total_over_a_ranked_text_reapplies_the_filter_on_the_text() {
    // A text with a collation is grouped beside its rank, and a total that removes the text
    // removes the rank too. The filter on the text is still found and reapplied on the text
    // alone: the rank follows the text, so it needs no filter of its own.
    let xml = include_str!("fixtures/view_table_calcs.twb")
        .replace("\r\n", "\n")
        .replacen(
            "<remote-name>Area</remote-name>",
            "<remote-name>Area</remote-name>\n              <collation flag='0' name='LEN_RUS_S2' />",
            1,
        );
    let start = xml.find("<worksheet name='Text Order'>").unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let sheet_text = xml[start..end]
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
    for context in [" context='true'", ""] {
        let filter = format!(
            "<filter class='categorical' column='[federated.shop].[none:Area:nk]'{context}>\n<groupfilter function='except' user:ui-domain='database' user:ui-enumeration='exclusive' user:ui-marker='enumerate'>\n<groupfilter function='level-members' level='[none:Area:nk]' />\n<groupfilter function='member' level='[none:Area:nk]' member='&quot;West&quot;' />\n</groupfilter>\n</filter>\n<slices>\n<column>[federated.shop].[none:Area:nk]</column>\n</slices>\n          <aggregation value='true' />"
        );
        let body = sheet_text.replacen("<aggregation value='true' />", &filter, 1);
        let xml = format!("{}{body}{}", &xml[..start], &xml[end..]);
        for deviation in [None, Some(Deviation::TotalKeepsDimensionFiltersOnly)] {
            let plan = plan_xml(
                &xml,
                &PlanOptions {
                    deviation,
                    ..PlanOptions::default()
                },
            );
            assert!(sheet(&plan, "Text Order").blockers.is_empty());
            let text = dax(&plan, "Text Order");
            let total = text
                .split("MEASURE ")
                .find(|m| m.contains("REMOVEFILTERS('Shop'[Area], 'Shop'[Area (rank)])"))
                .unwrap_or_else(|| panic!("{text}"));
            assert_eq!(
                total.contains("FILTER(ALL('Shop'[Area]), NOT 'Shop'[Area] IN {\"West\"})"),
                deviation.is_none() || context.is_empty(),
                "{context}\n{total}"
            );
        }
    }
}

#[test]
fn a_top_n_filter_on_a_column_a_total_removes_blocks_and_one_on_its_partition_plans() {
    // A top-N filter (stage 3) also applies before the total, which would have to reapply it;
    // no form for that is established, so it blocks. On `[Area]`, the partition, the total
    // keeps it from the cell and nothing is reapplied.
    let xml = table_calcs_with("Share Within Area", &top_two("none:Channel:nk"));
    let plan = plan_xml(&xml, &PlanOptions::default());
    let w = sheet(&plan, "Share Within Area");
    assert!(w.query.is_none());
    let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
    assert_eq!(constructs, ["topNFilter:total"]);

    let xml = table_calcs_with("Share Within Area", &top_two("none:Area:nk"));
    let plan = plan_xml(&xml, &PlanOptions::default());
    let q = query(&plan, "Share Within Area");
    assert!(
        q.filters
            .iter()
            .any(|f| matches!(f.predicate, FilterPredicate::Top { .. })),
        "{:?}",
        q.filters
    );
    let total = channel_total(&plan, "Share Within Area");
    assert!(!total.contains("TOPN"), "{total}");
}

#[test]
fn table_calculations_other_than_totals_read_the_filtered_rows() {
    // Running, moving, difference, index and rank calculations run over the grouped result,
    // which every filter has already cut: none is a query-time value that removes a filter, so
    // a set on the Filters shelf, in context or not, cannot be lost from them.
    let sheets = [
        "Running Average Down",
        "Moving Sum Down",
        "Change Down",
        "Index Down",
        "Rank By Area",
        "Window Average Within Area",
        "Running Sum Quick",
    ];
    for name in sheets {
        for context in [false, true] {
            let xml = table_calcs_with(name, &channel_set_filter(context));
            let plan = plan_xml(&xml, &PlanOptions::default());
            let q = query(&plan, name);
            assert!(!q.table_calcs.is_empty(), "{name}");
            assert_eq!(q.filters.len(), 1, "{name}: {:?}", q.filters);
            assert!(q.lods.is_empty(), "{name}: {:?}", q.lods);
            let text = dax(&plan, name);
            assert!(!text.contains("REMOVEFILTERS"), "{name}\n{text}");
        }
    }
}
/// A worksheet `Stacked Share Kept Channels` added to `view_table_calcs.twb`: bars of
/// `[Area]` stacked by `[Channel]` on colour, a percent of total of `SUM([Amount])` down the
/// table, and a filter keeping two of `[Channel]`'s three members.
fn stacked_share_under_a_colour_filter() -> String {
    let xml = include_str!("fixtures/view_table_calcs.twb").replace("\r\n", "\n");
    let worksheet = "<worksheet name='Stacked Share Kept Channels'>
      <table>
        <view>
          <datasources>
            <datasource caption='Shop' name='federated.shop' />
          </datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[pcto:sum:Amount:qk]' pivot='key' type='quantitative'>
              <table-calc ordering-type='Columns' type='PctTotal' />
            </column-instance>
          </datasource-dependencies>
          <filter class='categorical' column='[federated.shop].[none:Channel:nk]'>
            <groupfilter function='union' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate'>
              <groupfilter function='member' level='[none:Channel:nk]' member='&quot;Store&quot;' />
              <groupfilter function='member' level='[none:Channel:nk]' member='&quot;Web&quot;' />
            </groupfilter>
          </filter>
          <slices>
            <column>[federated.shop].[none:Channel:nk]</column>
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
            <encodings>
              <color column='[federated.shop].[none:Channel:nk]' />
            </encodings>
          </pane>
        </panes>
        <rows>[federated.shop].[none:Area:nk]</rows>
        <cols>[federated.shop].[pcto:sum:Amount:qk]</cols>
      </table>
    </worksheet>
    <worksheet name='Share Down'>";
    xml.replacen("<worksheet name='Share Down'>", worksheet, 1)
        .replacen(
            "<window class='worksheet' hidden='true' name='Share Down' />",
            "<window class='worksheet' hidden='true' name='Stacked Share Kept Channels' />\n    <window class='worksheet' hidden='true' name='Share Down' />",
            1,
        )
        .replacen(
            "<zone h='4347' id='2' name='Share Down'",
            "<zone h='4347' id='99' name='Stacked Share Kept Channels' w='100000' x='0' y='0' />\n          <zone h='4347' id='2' name='Share Down'",
            1,
        )
}

#[test]
#[ignore = "colour addressing on stacked marks beside the reapply: not yet planned together"]
fn a_stacked_percent_of_total_counts_only_the_colour_members_a_filter_keeps() {
    // Order of operations: the dimension filter (stage 4) applies before the table
    // calculation, so the total of a percent of total is taken over the members the filter
    // keeps. On stacked marks Tableau addresses the colour dimension with the shelf, so the
    // total is the whole table's. With rows
    //   (North, Web, 10) (North, Store, 30) (North, Phone, 60)
    //   (South, Web, 20) (South, Store, 40) (South, Phone, 40)
    // and `Phone` filtered out, Tableau shows North/Web 10%, North/Store 30%, South/Web 20%,
    // South/Store 40% (each over 100). A total that also lifts the filter on `[Channel]`
    // gives 5% for North/Web (over 200); a total partitioned by colour gives 33.3% (10/30).
    //
    // The form that computes Tableau's value: the total removes both `[Area]` and `[Channel]`
    // and applies the `[Channel]` filter again where it removes it. This states the
    // expectation for the colour addressing beside the filter's reapply; it is ignored until
    // both are planned together, where it must pass without Fabric.
    let plan = plan_xml(
        &stacked_share_under_a_colour_filter(),
        &PlanOptions::default(),
    );
    let q = query(&plan, "Stacked Share Kept Channels");
    let [f] = &q.filters[..] else {
        panic!("{:?}", q.filters);
    };
    assert_eq!(
        f.predicate,
        FilterPredicate::In {
            values: vec![text("Store"), text("Web")],
            ranges: vec![],
        }
    );
    let text = dax(&plan, "Stacked Share Kept Channels");
    let removes = |m: &str, column: &str| {
        let column = format!("'Shop'[{column}]");
        m.split("REMOVEFILTERS(").skip(1).any(|args| {
            let args = args.split(')').next().unwrap_or_default();
            args == "'Shop'" || args.split(", ").any(|a| a == column)
        }) || m.contains("ALL('Shop')")
    };
    let total = text
        .split("MEASURE ")
        .find(|m| removes(m, "Channel"))
        .unwrap_or_else(|| panic!("no total removes [Channel] (colour not addressed): {text}"));
    assert!(removes(total, "Area"), "the total keeps [Area]: {text}");
    assert!(
        total.contains("TREATAS({\"Store\", \"Web\"}, 'Shop'[Channel])")
            || total.contains("'Shop'[Channel] IN {\"Store\", \"Web\"}"),
        "the total lifts the filter on [Channel]: {text}"
    );
}

#[test]
fn plans_sql_and_queries_are_stable() {
    let plan = default_plan();
    insta::assert_json_snapshot!("filters_plan", plan);
    insta::assert_snapshot!("filters_sql", sql(&plan));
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
    insta::assert_snapshot!("filters_dax", queries);
}
