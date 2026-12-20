#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Relative date filters over a synthetic workbook written here: a fixed anchor gives one range
//! of two dates; today's date gives a range per bound, each computed from `clock:TODAY` (its
//! slot when the bound is the clock itself), so that every reading of the clock renders the
//! planner's query. The window honours the data source's first day of the week and fiscal year
//! start, a date-time field is compared by its date, and what is not planned blocks by name.

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{DataPlan, FilterPredicate, Literal, PlanInput, QueryFilter, WorksheetPlan};
use rfm_ir::semantic::SemanticModel;
use rfm_plan::template;
use rfm_plan::{Clock, Deviation, Experiments, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const AS_OF: &str = "2024-03-15T10:20:30Z";

/// A worksheet: its name, data source, filtered column and the filter's attributes.
struct Sheet {
    name: &'static str,
    fiscal: bool,
    column: &'static str,
    filter: &'static str,
}

const fn sheet(
    name: &'static str,
    fiscal: bool,
    column: &'static str,
    filter: &'static str,
) -> Sheet {
    Sheet {
        name,
        fiscal,
        column,
        filter,
    }
}

const SHEETS: &[Sheet] = &[
    sheet(
        "Months",
        false,
        "D",
        "anchor='2024-03-15' first-period='-2' include-future='true' last-period='0' period-type='month'",
    ),
    sheet(
        "Year to date",
        false,
        "D",
        "anchor='#2024-03-15#' first-period='0' include-future='false' last-period='0' period-type='year'",
    ),
    sheet(
        "Days",
        false,
        "D",
        "anchor='2024-03-15' first-period='-6' last-period='0' period-type='day'",
    ),
    sheet(
        "Last year",
        false,
        "D",
        "anchor='2024-03-15' first-period='-1' include-future='false' last-period='-1' period-type='year'",
    ),
    sheet(
        "Week from Monday",
        true,
        "D",
        "anchor='2024-03-15' first-period='0' last-period='0' period-type='week'",
    ),
    sheet(
        "Fiscal year",
        true,
        "D",
        "anchor='2024-03-15' first-period='0' last-period='0' period-type='year'",
    ),
    sheet(
        "Fiscal quarters",
        true,
        "D",
        "anchor='2024-03-15' first-period='-1' last-period='0' period-type='quarter'",
    ),
    sheet(
        "Date-time days",
        false,
        "T",
        "anchor='2024-03-15 10:00:00' first-period='-1' last-period='0' period-type='day'",
    ),
    sheet(
        "Context anchor",
        false,
        "D",
        "context='true' anchor='2024-03-15' first-period='0' last-period='0' period-type='month'",
    ),
    sheet(
        "Today, 30 years, nulls",
        false,
        "D",
        "first-period='-30' include-future='false' include-null='true' last-period='0' period-type='year'",
    ),
    sheet(
        "Today, months",
        false,
        "D",
        "first-period='-2' last-period='0' period-type='month'",
    ),
    sheet(
        "Today, fiscal quarter",
        true,
        "D",
        "first-period='0' last-period='0' period-type='quarter'",
    ),
    sheet(
        "Today, date-time week",
        true,
        "T",
        "first-period='-1' last-period='0' period-type='week'",
    ),
    sheet(
        "Today in a context",
        false,
        "D",
        "context='true' first-period='0' last-period='0' period-type='month'",
    ),
    sheet(
        "Hours",
        false,
        "T",
        "first-period='-3' last-period='0' period-type='hour'",
    ),
    sheet(
        "Next to date",
        false,
        "D",
        "anchor='2024-03-15' first-period='1' include-future='false' last-period='2' period-type='month'",
    ),
    // The form Tableau writes (a census of public workbooks): `period-anchor`, a date-time
    // literal, and `period-type-v2`, alone for months.
    sheet(
        "Written form",
        false,
        "D",
        "first-period='-2' include-future='true' include-null='false' last-period='0' \
         period-anchor='#2024-03-15 00:00:00#' period-type-v2='month'",
    ),
];

fn datasource(name: &str, options: &str) -> String {
    let records: String = [("Id", "integer"), ("D", "date"), ("T", "datetime")]
        .iter()
        .map(|(c, t)| {
            format!(
                "<metadata-record class='column'><remote-name>{c}</remote-name><local-name>[{c}]</local-name>\
                 <parent-name>[Extract]</parent-name><local-type>{t}</local-type></metadata-record>"
            )
        })
        .collect();
    format!(
        "<datasource caption='{name}' inline='true' name='federated.{name}' version='18.1'>\
         <connection class='federated'><relation connection='db.{name}' name='{name}' table='[dbo].[{name}]' type='table' /></connection>\
         <column datatype='integer' name='[Id]' role='dimension' type='ordinal' />\
         <column datatype='date' name='[D]' role='dimension' type='ordinal' />\
         <column datatype='datetime' name='[T]' role='dimension' type='ordinal' />{options}\
         <extract count='-1' enabled='true' units='records'>\
         <connection class='hyper' dbname='Data/Extracts/{name}.hyper' schema='Extract' tablename='Extract'>\
         <relation name='Extract' table='[Extract].[Extract]' type='table' /><metadata-records>{records}</metadata-records>\
         </connection></extract></datasource>"
    )
}

fn workbook() -> String {
    let mut worksheets = String::new();
    let mut zones = String::new();
    let mut windows = String::new();
    for (i, s) in SHEETS.iter().enumerate() {
        let (ds, caption) = if s.fiscal {
            ("federated.fy", "fy")
        } else {
            ("federated.rel", "rel")
        };
        let (c, datatype) = (s.column, if s.column == "T" { "datetime" } else { "date" });
        let _ = write!(
            worksheets,
            "<worksheet name='{}'><table><view><datasources><datasource caption='{caption}' name='{ds}' /></datasources>\
             <datasource-dependencies datasource='{ds}'>\
             <column datatype='integer' name='[Id]' role='dimension' type='ordinal' />\
             <column datatype='{datatype}' name='[{c}]' role='dimension' type='ordinal' />\
             <column-instance column='[Id]' derivation='None' name='[none:Id:ok]' pivot='key' type='ordinal' />\
             <column-instance column='[{c}]' derivation='None' name='[none:{c}:qk]' pivot='key' type='quantitative' />\
             </datasource-dependencies>\
             <filter class='relative-date' column='[{ds}].[none:{c}:qk]' {} />\
             <slices><column>[{ds}].[none:{c}:qk]</column></slices>\
             <aggregation value='true' /></view><style />\
             <panes><pane><view><breakdown value='auto' /></view><mark class='Text' /></pane></panes>\
             <rows>[{ds}].[none:Id:ok]</rows><cols /></table></worksheet>",
            s.name, s.filter
        );
        let _ = write!(
            zones,
            "<zone h='1000' id='{}' name='{}' w='100000' x='0' y='{}' />",
            i + 2,
            s.name,
            i * 1000
        );
        let _ = write!(
            windows,
            "<window class='worksheet' hidden='true' name='{}' />",
            s.name
        );
    }
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>\n\
         <workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1'>\
         <datasources>{}{}</datasources>\
         <worksheets>{worksheets}</worksheets>\
         <dashboards><dashboard name='Board'><style /><size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />\
         <zones><zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>{zones}</zone></zones>\
         </dashboard></dashboards>\
         <windows source-height='30'>{windows}<window class='dashboard' name='Board' /></windows>\
         </workbook>\n",
        datasource("rel", ""),
        datasource(
            "fy",
            "<date-options fiscal-year-start='february' start-of-week='monday' />"
        ),
    )
}

fn load() -> (SemanticModel, NameMap) {
    let xml = workbook();
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Relative.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    (resolution.model, NameMap::synthetic(&workbook))
}

fn options(deviation: Option<Deviation>) -> PlanOptions {
    PlanOptions {
        clock: Clock::parse_rfc3339(AS_OF),
        deviation,
        ..PlanOptions::default()
    }
}

fn plan_at(deviation: Option<Deviation>) -> DataPlan {
    let (model, names) = load();
    plan(&model, &names, &options(deviation)).plan
}

fn worksheet<'a>(plan: &'a DataPlan, name: &str) -> &'a WorksheetPlan {
    plan.worksheets.iter().find(|w| w.name == name).unwrap()
}

fn filters<'a>(plan: &'a DataPlan, name: &str) -> &'a [QueryFilter] {
    let w = worksheet(plan, name);
    &w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
        .filters
}

fn date(value: &str) -> Literal {
    Literal::Date {
        value: value.to_owned(),
    }
}

fn range(min: Option<&str>, max: Option<&str>, keep_null: bool) -> FilterPredicate {
    FilterPredicate::Range {
        min: min.map(date),
        max: max.map(date),
        keep_null,
    }
}

#[test]
fn the_worksheets_plan_or_block_by_name() {
    let plan = plan_at(None);
    let outcome: Vec<(&str, Vec<&str>)> = SHEETS
        .iter()
        .map(|s| {
            let w = worksheet(&plan, s.name);
            assert_eq!(w.query.is_some(), w.blockers.is_empty(), "{}", s.name);
            (
                s.name,
                w.blockers.iter().map(|b| b.construct.as_str()).collect(),
            )
        })
        .collect();
    let blocked: Vec<(&str, Vec<&str>)> =
        outcome.into_iter().filter(|(_, b)| !b.is_empty()).collect();
    assert_eq!(
        blocked,
        [
            (
                "Today in a context",
                vec!["relativeDateFilter:contextClock"]
            ),
            ("Hours", vec!["relativeDateFilter:period"]),
            ("Next to date", vec!["relativeDateFilter:window"]),
        ]
    );
}

/// A fixed anchor: whole periods from the anchor's, the end at the anchor without
/// `include-future`, the week from the data source's first day and the year and quarter from
/// its fiscal start; a date-time field by its date.
#[test]
fn a_fixed_anchor_is_a_range_of_two_dates() {
    let plan = plan_at(None);
    let only = |name: &str| -> FilterPredicate {
        let f = filters(&plan, name);
        let ours: Vec<&QueryFilter> = f.iter().filter(|q| q.computed.is_none()).collect();
        assert_eq!(ours.len(), 1, "{name}: {f:?}");
        assert!(ours[0].parameter.is_none(), "{name}");
        ours[0].predicate.clone()
    };
    let cases = [
        (
            "Months",
            range(Some("2024-01-01"), Some("2024-03-31"), false),
        ),
        (
            "Year to date",
            range(Some("2024-01-01"), Some("2024-03-15"), false),
        ),
        ("Days", range(Some("2024-03-09"), Some("2024-03-15"), false)),
        (
            "Last year",
            range(Some("2023-01-01"), Some("2023-12-31"), false),
        ),
        (
            "Week from Monday",
            range(Some("2024-03-11"), Some("2024-03-17"), false),
        ),
        (
            "Fiscal year",
            range(Some("2024-02-01"), Some("2025-01-31"), false),
        ),
        (
            "Fiscal quarters",
            range(Some("2023-11-01"), Some("2024-04-30"), false),
        ),
        (
            "Context anchor",
            range(Some("2024-03-01"), Some("2024-03-31"), false),
        ),
        (
            "Written form",
            range(Some("2024-01-01"), Some("2024-03-31"), false),
        ),
    ];
    for (name, want) in cases {
        assert_eq!(only(name), want, "{name}");
    }
    assert_eq!(
        only("Date-time days"),
        FilterPredicate::Range {
            min: Some(Literal::DateTime {
                value: "2024-03-14T00:00:00".to_owned()
            }),
            max: Some(Literal::DateTime {
                value: "2024-03-15T00:00:00".to_owned()
            }),
            keep_null: false,
        }
    );
}

/// Today's date: a filter per bound, the lower computed from the clock, the upper the clock's
/// own slot when the window ends today; `include-null` keeps null dates on both.
#[test]
fn today_is_a_range_per_bound_computed_from_the_clock() {
    let plan = plan_at(None);
    assert!(
        plan.inputs
            .iter()
            .any(|i| matches!(i, PlanInput::Clock { id, .. } if id == "clock:TODAY"))
    );
    let f = filters(&plan, "Today, 30 years, nulls");
    assert_eq!(f.len(), 2, "{f:?}");
    assert_eq!(f[0].predicate, range(Some("1994-01-01"), None, true));
    assert!(f[0].computed.is_some() && f[0].parameter.is_none());
    assert_eq!(f[1].predicate, range(None, Some("2024-03-15"), true));
    assert_eq!(
        f[1].parameter.as_ref().map(ToString::to_string).as_deref(),
        Some("clock:TODAY")
    );
    let f = filters(&plan, "Today, months");
    assert_eq!(
        f.iter().map(|q| q.predicate.clone()).collect::<Vec<_>>(),
        [
            range(Some("2024-01-01"), None, false),
            range(None, Some("2024-03-31"), false)
        ]
    );
    assert!(f.iter().all(|q| q.computed.is_some()));
    let f = filters(&plan, "Today, fiscal quarter");
    assert_eq!(
        f.iter().map(|q| q.predicate.clone()).collect::<Vec<_>>(),
        [
            range(Some("2024-02-01"), None, false),
            range(None, Some("2024-04-30"), false)
        ]
    );
    let f = filters(&plan, "Today, date-time week");
    let dt = |v: &str| {
        Some(Literal::DateTime {
            value: v.to_owned(),
        })
    };
    assert_eq!(
        f.iter().map(|q| q.predicate.clone()).collect::<Vec<_>>(),
        [
            FilterPredicate::Range {
                min: dt("2024-03-04T00:00:00"),
                max: None,
                keep_null: false
            },
            FilterPredicate::Range {
                min: None,
                max: dt("2024-03-17T00:00:00"),
                keep_null: false
            }
        ]
    );
}

/// The teeth: under `clock-off-by-one-day` the window of today moves a day, and a window that
/// starts a period moves with it.
#[test]
fn the_off_by_one_day_clock_moves_the_window() {
    let plan = plan_at(Some(Deviation::ClockOffByOneDay));
    let f = filters(&plan, "Today, 30 years, nulls");
    assert_eq!(f[1].predicate, range(None, Some("2024-03-14"), true));
    let fixed = filters(&plan, "Months");
    assert_eq!(
        fixed[0].predicate,
        range(Some("2024-01-01"), Some("2024-03-31"), false)
    );
}

/// Every module rendered at every reading of the conformance set (the period boundaries of a
/// month, a quarter, a fiscal quarter and a year, the leap day) is the planner's query planned
/// under that reading.
#[test]
fn every_reading_renders_the_planners_query() {
    let (model, names) = load();
    let options = options(None);
    let plan = plan(&model, &names, &options).plan;
    let cases = template::conformance(
        &model,
        &names,
        (&options, &Experiments::default()),
        &plan,
        &[],
    )
    .cases;
    let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
    assert!(disagree.is_empty(), "{disagree:#?}");
    for reading in ["2024-02-29", "1999-12-31", "2000-01-01", "2024-03-01"] {
        assert!(
            cases.iter().any(|c| c
                .state
                .values()
                .any(|v| *v == rfm_ir::plan::InputValue::Value(date(reading)))
                && c.rendered.is_some()),
            "no served state at {reading}"
        );
    }
    assert!(cases.len() >= 4 * 8, "{}", cases.len());
}

/// The board's request, rendered at every reading of its statements' conformance set, is the
/// planner's statements under that reading combined: a bound computed from the clock renders in
/// a request as it does alone.
#[test]
fn every_reading_renders_the_boards_request() {
    let (model, names) = load();
    let options = options(None);
    let plan = plan(&model, &names, &options).plan;
    let (cases, _) = rfm_plan::requests::request_conformance(
        &model,
        &names,
        (&options, &Experiments::default()),
        &plan,
        &[],
    );
    let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
    assert!(disagree.is_empty(), "{disagree:#?}");
    let computed = plan
        .worksheets
        .iter()
        .filter(|w| {
            w.query
                .as_ref()
                .is_some_and(|q| q.filters.iter().any(|f| f.computed.is_some()))
        })
        .count();
    assert!(computed >= 2, "{computed}");
    let readings = cases
        .iter()
        .filter(|c| c.statements.len() >= computed && c.rendered.is_some())
        .filter_map(|c| c.state.get("clock:TODAY").and_then(|v| v.literal()))
        .map(|v| format!("{v:?}"))
        .collect::<std::collections::BTreeSet<_>>();
    assert!(readings.len() >= 4, "{readings:?}");
}

#[test]
fn the_emitted_forms_are_stable() {
    let plan = plan_at(None);
    let mut out = String::new();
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
    insta::assert_snapshot!("relative_date", out);
}
