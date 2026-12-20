#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/clock_variants.twb`) that reads Tableau's clock
//! (`TODAY()`, `NOW()`): the clock is an input like a parameter with an open domain, its value
//! given by [`PlanOptions::clock`]. A condition on it inside an aggregate (P6), a filter folded
//! to a member or a range, a computed dimension (P7), a literal of a measure, the clock shown,
//! and a row-level value aggregated (which blocks: D5). Without a clock every worksheet that
//! reads it blocks by name. The clock is an input of the module contract (`clock:TODAY`,
//! `clock:NOW`): its readings are slots, a monotone date part of it compared with a constant
//! selects a variant, and every reading of the conformance set renders the planner's query.
//! And the planner's folding of a date function of the clock agrees with the values both
//! engines computed for the same function in the cross-engine record.

mod xengine;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::plan::{
    BinaryOperator, ClockExpiry, CompareOutcome, DataPlan, FilterPredicate, InputTest, InputValue,
    Literal, ModuleStatus, ParameterDomain, ParameterEffectKind, ParameterSite, PlanInput,
    QueryPlan, QueryVariant, ScalarType, TemplateSegment, WorksheetPlan,
};
use rfm_ir::semantic::SemanticModel;
use rfm_plan::template::{self, Rendering, State};
use rfm_plan::{Clock, Deviation, Experiments, NameMap, PlanOptions, Planning, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/clock_variants.twb");

const AS_OF: &str = "2024-03-15T10:20:30Z";

fn load(xml: &str) -> (SemanticModel, NameMap) {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Clock.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    (resolution.model, NameMap::synthetic(&workbook))
}

fn plan_xml(xml: &str, options: &PlanOptions) -> Planning {
    let (model, names) = load(xml);
    plan(&model, &names, options)
}

fn options(deviation: Option<Deviation>) -> PlanOptions {
    PlanOptions {
        clock: Clock::parse_rfc3339(AS_OF),
        deviation,
        ..PlanOptions::default()
    }
}

fn plan_with(clock: Option<&str>, deviation: Option<Deviation>) -> Planning {
    plan_xml(
        FIXTURE,
        &PlanOptions {
            clock: clock.map(|c| Clock::parse_rfc3339(c).unwrap()),
            deviation,
            ..PlanOptions::default()
        },
    )
}

fn data_plan() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING.get_or_init(|| plan_with(Some(AS_OF), None)).plan
}

fn sheet_in<'a>(plan: &'a DataPlan, name: &str) -> &'a WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn query_in<'a>(plan: &'a DataPlan, name: &str) -> &'a QueryPlan {
    let w = sheet_in(plan, name);
    w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
}

fn constructs(w: &WorksheetPlan) -> Vec<&str> {
    w.blockers.iter().map(|b| b.construct.as_str()).collect()
}

fn predicates(plan: &DataPlan, name: &str) -> Vec<FilterPredicate> {
    query_in(plan, name)
        .filters
        .iter()
        .map(|f| f.predicate.clone())
        .collect()
}

fn date(value: &str) -> Literal {
    Literal::Date {
        value: value.to_owned(),
    }
}

#[test]
fn the_variants_plan_or_block_as_designed() {
    let plan = data_plan();
    let outcome: Vec<(&str, Vec<&str>)> = plan
        .worksheets
        .iter()
        .map(|w| (w.name.as_str(), constructs(w)))
        .collect();
    assert_eq!(
        outcome,
        vec![
            ("Age Band", vec![]),
            ("Days Since Last", vec![]),
            ("Month Of Year Switch", vec![]),
            ("Month Switch", vec![]),
            ("Month To Date", vec![]),
            ("Recent Amount", vec![]),
            // D5: a staged column cannot hold the clock, and `SUM(f(row, TODAY()))` is not
            // the query-time form of P6.
            ("Row Age", vec!["clock:rowExpressionInAggregate"]),
            ("Shown Today", vec![]),
            ("This Year Filter", vec![]),
            ("Until Now Filter", vec![]),
            ("Window Filter", vec![]),
            ("Year Switch", vec![]),
        ]
    );
}

/// Without a value for the clock, each worksheet that reads it blocks by name, once, and the
/// others are unaffected.
#[test]
fn without_a_clock_a_worksheet_that_reads_it_blocks() {
    let plan = plan_with(None, None).plan;
    for w in &plan.worksheets {
        assert_eq!(constructs(w), ["clock:asOf"], "{}", w.name);
    }
}

/// The plan records the clock as it records a parameter: its value, an open domain, and each
/// place it is read, so that the app and the speed gate know the result changes with it.
#[test]
fn the_clock_is_recorded_like_a_parameter() {
    let plan = data_plan();
    let w = sheet_in(plan, "This Year Filter");
    let [effect] = w.parameters.as_slice() else {
        panic!("{:?}", w.parameters)
    };
    assert_eq!(effect.parameter.as_str(), "clock:TODAY");
    assert_eq!(effect.value, date("2024-03-15"));
    assert_eq!(effect.domain, ParameterDomain::Any);
    assert_eq!(effect.effect, ParameterEffectKind::Literal);
    assert!(matches!(
        effect.uses.as_slice(),
        [u] if matches!(u.site, ParameterSite::Filter { .. })
    ));
    let w = sheet_in(plan, "Until Now Filter");
    assert_eq!(w.parameters[0].parameter.as_str(), "clock:NOW");
    assert_eq!(
        w.parameters[0].value,
        Literal::DateTime {
            value: "2024-03-15T10:20:30".to_owned()
        }
    );
    for name in ["Recent Amount", "Days Since Last", "Month To Date"] {
        let w = sheet_in(plan, name);
        assert!(
            matches!(w.parameters[0].uses[0].site, ParameterSite::Measure { .. }),
            "{name}"
        );
    }
    for name in ["Age Band", "Shown Today"] {
        let w = sheet_in(plan, name);
        assert!(
            matches!(w.parameters[0].uses[0].site, ParameterSite::GroupBy { .. }),
            "{name}"
        );
    }
}

/// P5 for the clock: a filter kept at true folds the clock and filters a clock-free column, by
/// member (`YEAR([d]) = YEAR(TODAY())`) or by range (`>=`, and `<` on a date as `<=` the day
/// before); a date-time compared with `NOW()` keeps its time.
#[test]
fn a_filter_on_the_clock_is_a_member_or_a_range_of_a_clock_free_column() {
    let plan = data_plan();
    assert_eq!(
        predicates(plan, "This Year Filter"),
        [FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Integer { value: 2024 }]
        }]
    );
    assert_eq!(
        predicates(plan, "Window Filter"),
        [
            FilterPredicate::Range {
                min: Some(date("2024-02-14")),
                max: None,
                keep_null: false
            },
            FilterPredicate::Range {
                min: None,
                max: Some(date("2024-03-14")),
                keep_null: false
            },
        ]
    );
    assert_eq!(
        predicates(plan, "Until Now Filter"),
        [FilterPredicate::Range {
            min: None,
            max: Some(Literal::DateTime {
                value: "2024-03-15T10:20:30".to_owned()
            }),
            keep_null: false
        }]
    );
    // No staged column holds the clock (D5): the derive step is the same for any clock.
    let other = plan_with(Some("2031-07-01T00:00:00Z"), None).plan;
    let sql = |plan: &DataPlan| -> Vec<String> {
        plan.designs
            .iter()
            .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
            .map(|t| t.sql)
            .collect()
    };
    assert_eq!(sql(plan), sql(&other));
}

/// The deliberate violation `clock-off-by-one-day` plans under the day before the clock: the
/// literal of every clock reading moves by one day.
#[test]
fn the_off_by_one_day_deviation_moves_the_clock() {
    let plan = plan_with(Some(AS_OF), Some(Deviation::ClockOffByOneDay)).plan;
    let w = sheet_in(&plan, "This Year Filter");
    assert_eq!(w.parameters[0].value, date("2024-03-14"));
    assert!(
        rfm_plan::dax::query(query_in(&plan, "Recent Amount"))
            .unwrap()
            .contains("DATE(2024, 3, 14)")
    );
}

#[test]
fn the_emitted_forms_are_stable() {
    let plan = data_plan();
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
    insta::assert_snapshot!("clock", out);
}

/// The cross-engine cases whose formula is a date function the planner folds, with the input
/// column the clock stands for.
const FOLDED: &[(&str, &str)] = &[
    ("year", "D"),
    ("quarter", "D"),
    ("month", "D"),
    ("day", "D"),
    ("datepart_hour", "T"),
    ("datepart_minute", "T"),
    ("datepart_second", "T"),
    ("datetrunc_year", "D"),
    ("datetrunc_quarter", "D"),
    ("datetrunc_month", "D"),
    ("dateadd_month", "D"),
    ("dateadd_year", "D"),
    ("dateadd_quarter", "D"),
    ("dateadd_week", "D"),
    ("datetrunc_week", "D"),
];

/// The fiscal year starts of the cross-engine record (y2 to y12), by month name.
const FISCAL_STARTS: [&str; 11] = [
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// A workbook with one worksheet per folded case: a boolean filter `[Id] = <case>` (or
/// `[D] = <case>` for a date result) with the case's input column replaced by the clock, so
/// that the planner folds the case into the filter's member.
fn folding_workbook() -> String {
    folding_xml(FOLDED, "")
}

/// [olding_workbook] for some cases, with options (a <date-options>) in the data source.
fn folding_xml(folded: &[(&str, &str)], options: &str) -> String {
    let mut columns = String::from(
        "<column datatype='integer' name='[Id]' role='dimension' type='ordinal' />\
         <column datatype='date' name='[D]' role='dimension' type='ordinal' />",
    );
    let mut worksheets = String::new();
    let mut zones = String::new();
    let mut windows = String::new();
    for (i, (key, input)) in folded.iter().enumerate() {
        let case = xengine::CASES
            .iter()
            .chain(xengine::FISCAL_CASES.iter().flatten())
            .find(|c| c.key == *key)
            .unwrap();
        let clock = if *input == "T" { "NOW()" } else { "TODAY()" };
        let row = if case.datatype == "date" {
            "[D]"
        } else {
            "[Id]"
        };
        let formula = format!(
            "{row} = {}",
            case.formula.replace(&format!("[{input}]"), clock)
        )
        .replace('\'', "&apos;");
        let _ = write!(
            columns,
            "<column caption='{key}' datatype='boolean' name='[Calc_{key}]' role='dimension' type='nominal'>\
             <calculation class='tableau' formula='{formula}' /></column>"
        );
        let _ = write!(
            worksheets,
            "<worksheet name='{key}'><table><view><datasources><datasource caption='Fold' name='federated.fold' /></datasources>\
             <datasource-dependencies datasource='federated.fold'>\
             <column datatype='integer' name='[Id]' role='dimension' type='ordinal' />\
             <column-instance column='[Id]' derivation='None' name='[none:Id:ok]' pivot='key' type='ordinal' />\
             <column-instance column='[Calc_{key}]' derivation='None' name='[none:Calc_{key}:nk]' pivot='key' type='nominal' />\
             </datasource-dependencies>\
             <filter class='categorical' column='[federated.fold].[none:Calc_{key}:nk]'>\
             <groupfilter function='member' level='[none:Calc_{key}:nk]' member='true' />\
             </filter><aggregation value='true' /></view><style />\
             <panes><pane><view><breakdown value='auto' /></view><mark class='Text' /></pane></panes>\
             <rows>[federated.fold].[none:Id:ok]</rows><cols /></table></worksheet>"
        );
        let _ = write!(
            zones,
            "<zone h='1000' id='{}' name='{key}' w='100000' x='0' y='{}' />",
            i + 2,
            i * 1000
        );
        let _ = write!(
            windows,
            "<window class='worksheet' hidden='true' name='{key}' />"
        );
    }
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>\n\
         <workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1'>\
         <datasources><datasource caption='Fold' inline='true' name='federated.fold' version='18.1'>\
         <connection class='federated'><relation connection='db.fold' name='Fold' table='[dbo].[Fold]' type='table' /></connection>\
         {columns}{options}\
         <extract count='-1' enabled='true' units='records'>\
         <connection class='hyper' dbname='Data/Extracts/fold.hyper' schema='Extract' tablename='Extract'>\
         <relation name='Extract' table='[Extract].[Extract]' type='table' /><metadata-records>\
         <metadata-record class='column'><remote-name>Id</remote-name><local-name>[Id]</local-name><parent-name>[Extract]</parent-name><local-type>integer</local-type></metadata-record>\
         <metadata-record class='column'><remote-name>D</remote-name><local-name>[D]</local-name><parent-name>[Extract]</parent-name><local-type>date</local-type></metadata-record>\
         </metadata-records></connection></extract></datasource></datasources>\
         <worksheets>{worksheets}</worksheets>\
         <dashboards><dashboard name='Board'><style /><size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />\
         <zones><zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>{zones}</zone></zones>\
         </dashboard></dashboards>\
         <windows source-height='30'>{windows}<window class='dashboard' name='Board' /></windows>\
         </workbook>\n"
    )
}

/// The clock reading of an input literal of the cross-engine rows (`DATE'…'`,
/// `TIMESTAMP'…'`), as an instant in UTC.
fn clock_of(literal: &str) -> Option<Clock> {
    let inner = literal
        .strip_prefix("DATE'")
        .map(|d| format!("{}T00:00:00Z", d.trim_end_matches('\'')))
        .or_else(|| {
            literal
                .strip_prefix("TIMESTAMP'")
                .map(|t| format!("{}Z", t.trim_end_matches('\'').replace(' ', "T")))
        })?;
    Clock::parse_rfc3339(&inner)
}

/// The planner's folding of a date function of the clock is a third engine: it must give, for
/// every row of the cross-engine input, the value both Spark and DAX computed for the same
/// function of that row (`fixtures/cross_engine_expected.json`, recorded from Fabric). The
/// fiscal year and quarter truncations too, over a data source for every fiscal year start.
#[test]
fn the_planner_folds_dates_as_both_engines_compute_them() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cross_engine_expected.json");
    let record: BTreeMap<String, BTreeMap<String, serde_json::Value>> =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let fiscal: Vec<(Vec<(String, &str)>, String)> = FISCAL_STARTS
        .iter()
        .enumerate()
        .map(|(i, month)| {
            let s = i + 2;
            (
                vec![
                    (format!("fy{s}_trunc_year"), "D"),
                    (format!("fy{s}_trunc_quarter"), "D"),
                ],
                format!("<date-options fiscal-year-start='{month}' />"),
            )
        })
        .collect();
    let mut workbooks: Vec<(String, Vec<(&str, &str)>)> =
        vec![(folding_workbook(), FOLDED.to_vec())];
    for (cases, options) in &fiscal {
        let cases: Vec<(&str, &str)> = cases.iter().map(|(k, i)| (k.as_str(), *i)).collect();
        workbooks.push((folding_xml(&cases, options), cases));
    }
    let column = |name: &str| {
        xengine::COLUMNS
            .iter()
            .position(|(c, _, _)| *c == name)
            .unwrap()
    };
    let mut checked = 0;
    for (row, (xml, folded)) in xengine::ROWS
        .iter()
        .flat_map(|row| workbooks.iter().map(move |w| (row, w)))
    {
        let id = row[column("Id")];
        for input in ["D", "T"] {
            let Some(clock) = clock_of(row[column(input)]) else {
                continue;
            };
            if !folded.iter().any(|(_, i)| *i == input) {
                continue;
            }
            let planning = plan_xml(
                xml,
                &PlanOptions {
                    clock: Some(clock),
                    ..PlanOptions::default()
                },
            );
            for (key, _) in folded.iter().filter(|(_, i)| *i == input) {
                let expected = &record[*key][id];
                let found = predicates(&planning.plan, key);
                let [FilterPredicate::In { values, .. }] = found.as_slice() else {
                    panic!("{key}: not folded to a member: {found:?}")
                };
                let folded = match &values[..] {
                    [Literal::Integer { value }] => serde_json::json!(value),
                    [Literal::Date { value }] => serde_json::json!(format!("{value}T00:00:00")),
                    other => panic!("{key}: {other:?}"),
                };
                assert_eq!(&folded, expected, "{key} of row {id}");
                checked += 1;
            }
        }
    }
    assert!(checked >= 380, "{checked}");
}

/// The module contract's view of the clock: two inputs, `clock:TODAY` (a date, expiring at
/// midnight UTC) and `clock:NOW` (a date-time, expiring on every query), their defaults the
/// reading the plan was made under; each worksheet that reads the clock has a module whose
/// every reading is a slot of its input, and the template rendered in the saved state is the
/// planner's query.
#[test]
fn the_clock_is_an_input_of_the_contract() {
    let plan = data_plan();
    assert_eq!(
        plan.inputs
            .iter()
            .filter(|i| i.id().starts_with("clock:"))
            .cloned()
            .collect::<Vec<_>>(),
        [
            PlanInput::Clock {
                id: "clock:NOW".to_owned(),
                value_type: ScalarType::DateTime,
                default: Literal::DateTime {
                    value: "2024-03-15T10:20:30".to_owned()
                },
                expiry: ClockExpiry::EveryQuery,
                time_zone: "UTC".to_owned(),
            },
            PlanInput::Clock {
                id: "clock:TODAY".to_owned(),
                value_type: ScalarType::Date,
                default: date("2024-03-15"),
                expiry: ClockExpiry::Midnight,
                time_zone: "UTC".to_owned(),
            },
        ]
    );
    let (model, _) = load(FIXTURE);
    for w in &plan.worksheets {
        let (Some(q), Some(m)) = (&w.query, &w.module) else {
            assert!(w.query.is_none() && w.module.is_none(), "{}", w.name);
            continue;
        };
        let reads: Vec<&str> = m.inputs.iter().map(|i| i.input.as_str()).collect();
        assert!(
            reads == ["clock:TODAY"] || reads == ["clock:NOW"],
            "{}: {reads:?}",
            w.name
        );
        let expected = if w.name == "Month Of Year Switch" {
            ModuleStatus::Partial
        } else {
            ModuleStatus::Complete
        };
        assert_eq!(m.status, expected, "{}", w.name);
        for v in &m.variants {
            let QueryVariant::Served { template, .. } = v else {
                continue;
            };
            let slots: Vec<&str> = template
                .segments
                .iter()
                .filter_map(|s| match s {
                    TemplateSegment::Slot { input, .. } => Some(input.as_str()),
                    _ => None,
                })
                .collect();
            // A switch folds the clock away: its text reads no value of it.
            assert!(
                w.name.ends_with("Switch") || !slots.is_empty(),
                "{}: the clock is written, not a slot",
                w.name
            );
            assert!(
                slots.iter().all(|s| *s == reads[0]),
                "{}: {slots:?}",
                w.name
            );
        }
        let saved = template::state_of(&model, &plan.inputs, m).unwrap();
        let Rendering::Query(text) = template::render(&plan.inputs, m, &saved).unwrap() else {
            panic!("{}: unserved in its saved state", w.name)
        };
        assert_eq!(text, rfm_plan::dax::query(q).unwrap(), "{}", w.name);
    }
}

/// A monotone date part of the clock compared with a constant (`YEAR(TODAY()) >= 2025`,
/// `DATETRUNC('month', TODAY()) = #2024-03-01#`) selects a variant by a comparison of the
/// clock with the part's first day; a part that is not monotone (`MONTH(TODAY()) = 3`) is
/// decided in the saved state only.
#[test]
fn a_date_part_of_the_clock_compared_with_a_constant_selects_a_variant() {
    let plan = data_plan();
    let tests = |name: &str| -> Vec<Vec<InputTest>> {
        sheet_in(plan, name)
            .module
            .as_ref()
            .unwrap()
            .variants
            .iter()
            .map(|v| v.when().iter().flat_map(|c| c.tests.clone()).collect())
            .collect()
    };
    let compare = |op, value: &str, outcome| InputTest::Compare {
        input: "clock:TODAY".to_owned(),
        op,
        value: date(value),
        outcome,
    };
    assert_eq!(
        tests("Year Switch"),
        [
            vec![compare(
                BinaryOperator::Ge,
                "2025-01-01",
                CompareOutcome::False
            )],
            vec![compare(
                BinaryOperator::Ge,
                "2025-01-01",
                CompareOutcome::True
            )],
        ]
    );
    // In March 2024 (`>= 2024-03-01` and `< 2024-04-01`), and either side of it: one
    // variant of two cases, the impossible fourth left out.
    let month = sheet_in(plan, "Month Switch").module.as_ref().unwrap();
    let cases: Vec<usize> = month.variants.iter().map(|v| v.when().len()).collect();
    assert_eq!(cases, [1, 2], "{month:#?}");
    assert!(
        tests("Month Switch").iter().flatten().all(|t| matches!(
            t,
            InputTest::Compare { value, .. }
                if *value == date("2024-03-01") || *value == date("2024-04-01")
        )),
        "{month:#?}"
    );
    let partial = sheet_in(plan, "Month Of Year Switch")
        .module
        .as_ref()
        .unwrap();
    assert!(
        matches!(
            partial.variants.as_slice(),
            [QueryVariant::Served { .. }, QueryVariant::Unserved { constructs, .. }]
                if constructs == &["parameter:variants"]
        ),
        "{partial:#?}"
    );
}

/// Every module of the fixture rendered at every reading of the conformance set (the saved
/// one, the days either side, a year's end, the leap day, midnight and the last second of a
/// day) is the planner's query planned under that reading; under the deliberate violation
/// `clock-off-by-one-day` too, whose saved reading is the day before the clock.
#[test]
fn every_reading_of_the_conformance_set_renders_the_planners_query() {
    let (model, names) = load(FIXTURE);
    for deviation in [None, Some(Deviation::ClockOffByOneDay)] {
        let options = options(deviation);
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
        assert!(disagree.is_empty(), "{deviation:?}: {disagree:#?}");
        let at = |value: &str| {
            cases.iter().any(|c| {
                c.state
                    .values()
                    .filter_map(InputValue::literal)
                    .any(|v| match v {
                        Literal::Date { value: d } => d == value,
                        Literal::DateTime { value: d } => d.starts_with(value),
                        _ => false,
                    })
                    && c.rendered.is_some()
            })
        };
        for reading in ["2024-02-29", "1999-12-31", "2000-01-01", "2024-03-01"] {
            assert!(at(reading), "{deviation:?}: no served state at {reading}");
        }
        assert!(
            cases
                .iter()
                .any(|c| c.state.values().any(|v| *v == date("2025-01-01").into())),
            "{deviation:?}: no witness of the year switch"
        );
        assert!(cases.len() > 80, "{}", cases.len());
    }
}

/// The teeth of `clock-off-by-one-day` through the contract: the plan's default reading is the
/// day before the clock, so the module rendered in its saved state reads it, as the run renders
/// it for the gate.
#[test]
fn the_off_by_one_day_deviation_moves_the_saved_reading() {
    let (model, names) = load(FIXTURE);
    let plan = plan(&model, &names, &options(Some(Deviation::ClockOffByOneDay))).plan;
    assert!(plan.inputs.contains(&PlanInput::Clock {
        id: "clock:TODAY".to_owned(),
        value_type: ScalarType::Date,
        default: date("2024-03-14"),
        expiry: ClockExpiry::Midnight,
        time_zone: "UTC".to_owned(),
    }));
    let m = sheet_in(&plan, "Recent Amount").module.as_ref().unwrap();
    let saved = template::state_of(&model, &plan.inputs, m).unwrap();
    let Rendering::Query(text) = template::render(&plan.inputs, m, &saved).unwrap() else {
        panic!("unserved")
    };
    assert!(text.contains("DATE(2024, 3, 14)"), "{text}");
}

/// A state sets the clock: `clock:NOW` its reading; `clock:TODAY` alone that date at the time
/// of day of the plan's reading; both only when they read one clock.
#[test]
fn a_state_sets_the_clock() {
    let (model, _) = load(FIXTURE);
    let options = options(None);
    let state = |pairs: &[(&str, Literal)]| -> State {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone().into()))
            .collect()
    };
    let at = |s: &State| template::in_state(&model, &options, s).map(|(_, o)| o.clock);
    assert_eq!(
        at(&state(&[("clock:TODAY", date("2024-02-29"))])),
        Ok(Clock::parse_rfc3339("2024-02-29T10:20:30Z"))
    );
    let midnight = Literal::DateTime {
        value: "2000-01-01T00:00:00".to_owned(),
    };
    assert_eq!(
        at(&state(&[("clock:NOW", midnight.clone())])),
        Ok(Clock::parse_rfc3339("2000-01-01T00:00:00Z"))
    );
    assert_eq!(
        at(&state(&[
            ("clock:NOW", midnight.clone()),
            ("clock:TODAY", date("2000-01-01"))
        ])),
        Ok(Clock::parse_rfc3339("2000-01-01T00:00:00Z"))
    );
    assert!(
        at(&state(&[
            ("clock:NOW", midnight),
            ("clock:TODAY", date("1999-12-31"))
        ]))
        .is_err()
    );
    assert!(at(&state(&[("clock:TODAY", Literal::Integer { value: 1 })])).is_err());
    assert_eq!(
        template::clock_values(ScalarType::Date, &date("2024-03-15")),
        [
            "2024-03-15",
            "2024-03-14",
            "2024-03-16",
            "1999-12-31",
            "2000-01-01",
            "2024-02-28",
            "2024-02-29",
            "2024-03-01"
        ]
        .map(date)
    );
}
