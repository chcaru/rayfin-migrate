#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Condition filters (rule 11 of `planner/filters.rs`) over a synthetic workbook written here:
//! a condition that reads only the filtered field keeps the members for which it is true, as a
//! member or range test of the field when it compares the field with a constant, or a boolean
//! column kept at `true`; at the dimension filters' stage, at the context filters' when marked
//! as context, and as a row filter of the model table in a data source filter. A condition that
//! also reads a parameter (at its value in this state), or reads text, plans only under
//! `--experimental-conditions`; without it, it blocks by name (`:parameter`, `:text`), and in
//! a data source filter a parameter blocks either way (`:dataSourceParameter`). A condition
//! constant in this state keeps every row or none. Every other form blocks by name, and each
//! deliberate violation changes what it governs. Every name and value is invented.

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{DataPlan, FilterOrigin, FilterPredicate, Literal, QueryFilter, WorksheetPlan};
use rfm_ir::semantic::Stage;
use rfm_plan::{Deviation, Experiments, NameMap, PlanOptions, plan_with};
use rfm_tableau::{Limits, extract, read};

/// A worksheet of the `cond` data source with one condition filter.
struct Sheet {
    name: &'static str,
    /// The filtered column instance.
    instance: &'static str,
    /// The condition, XML-escaped.
    condition: &'static str,
    /// The selection the condition is tested on.
    tested: &'static str,
    context: bool,
    /// Set by the filter action [`ACTION`] from [`SOURCE_ROWS`].
    action: bool,
}

const EVERY: &str = "level-members";

const fn sheet(name: &'static str, instance: &'static str, condition: &'static str) -> Sheet {
    Sheet {
        name,
        instance,
        condition,
        tested: EVERY,
        context: false,
        action: false,
    }
}

const SHEETS: &[Sheet] = &[
    sheet("At least", "none:Y:ok", "[Y]&gt;=2005"),
    sheet("Above", "none:Y:ok", "[Y]&gt;1992"),
    sheet("Above a real", "none:R:ok", "[R]&gt;1.5"),
    sheet(
        "Equals a parameter",
        "none:S:nk",
        "[S]=[Parameters].[Parameter 2]",
    ),
    sheet(
        "Prefix equals a parameter",
        "none:S:nk",
        "LEFT([S],2 )=[Parameters].[Parameter 2]",
    ),
    sheet(
        "At least a parameter",
        "none:Y:ok",
        "[Y]&gt;=[Parameters].[Parameter 1]",
    ),
    sheet("Nulls", "none:Calculation_1:ok", "[Calculation_1]&gt;0"),
    sheet("Equals a text", "none:S:nk", "[S]=&quot;ab&quot;"),
    sheet("Between", "none:Y:ok", "[Y]&gt;=2000 AND [Y]&lt;=2010"),
    sheet("Always", "none:Y:ok", "[Parameters].[Parameter 1]&gt;2000"),
    Sheet {
        context: true,
        ..sheet("In context", "none:Y:ok", "[Y]&gt;=2005")
    },
    sheet("Aggregate", "none:Y:ok", "SUM([R])&gt;0"),
    sheet("Another field", "none:Y:ok", "[R]&gt;0"),
    sheet("Year part", "yr:D:ok", "YEAR([D])&gt;2020"),
    Sheet {
        tested: "member",
        ..sheet("Some members", "none:Y:ok", "[Y]&gt;=2005")
    },
    sheet("Not a boolean", "none:Y:ok", "[Y]"),
    sheet("Unknown field", "none:Y:ok", "[Nope]&gt;1"),
];

/// The worksheets of the data sources with a data source condition filter.
const SOURCE_ROWS: &str = "Source rows";
const SOURCE_PARAMETER: &str = "Source parameter";

/// Two forms planned in a workbook of their own, so that the forms above and what they emit
/// stay as they are: the condition of "At least" set by a filter action, and a condition false
/// for every member.
const SET_BY_ACTION: &str = "Set by an action";
const NEVER: &str = "Never";
const MORE: &[Sheet] = &[
    Sheet {
        action: true,
        ..sheet(SET_BY_ACTION, "none:Y:ok", "[Y]&gt;=2005")
    },
    sheet(NEVER, "none:Y:ok", "1&gt;2"),
];

/// The filter action that sets [`SET_BY_ACTION`]'s condition.
const ACTION: &str = "Action1";

const COLUMNS: &[(&str, &str, &str)] = &[
    ("Id", "integer", "ordinal"),
    ("Y", "integer", "ordinal"),
    ("R", "real", "ordinal"),
    ("S", "string", "nominal"),
    ("D", "date", "ordinal"),
];

/// A calculation that is null below a year, so that a condition on it meets nulls.
const CALC: &str = "<column caption='C' datatype='integer' name='[Calculation_1]' role='dimension' \
     type='ordinal'><calculation class='tableau' formula='IF [Y] &gt; 2000 THEN [Y] - 2000 END' \
     /></column>";

const PARAMETERS: &str = "<column caption='Since' datatype='integer' name='[Parameter 1]' \
     param-domain-type='any' role='measure' type='quantitative' value='2005'>\
     <calculation class='tableau' formula='2005' /></column>\
     <column caption='Prefix' datatype='string' name='[Parameter 2]' param-domain-type='any' \
     role='measure' type='nominal' value='&quot;ab&quot;'>\
     <calculation class='tableau' formula='&quot;ab&quot;' /></column>";

fn columns() -> String {
    let mut out: String = COLUMNS
        .iter()
        .map(|(c, t, k)| {
            format!("<column datatype='{t}' name='[{c}]' role='dimension' type='{k}' />")
        })
        .collect();
    out.push_str(CALC);
    out
}

fn condition_filter(column: &str, level: &str, condition: &str, tested: &str) -> String {
    let inner = if tested == "member" {
        format!("<groupfilter function='member' level='[{level}]' member='2005' />")
    } else {
        format!(
            "<groupfilter function='{tested}' level='[{level}]' user:ui-enumeration='all' \
             user:ui-marker='enumerate' />"
        )
    };
    format!(
        "<filter class='categorical' column='{column}'><groupfilter expression='{condition}' \
         function='filter' user:ui-marker='filter-by'>{inner}</groupfilter></filter>",
    )
}

fn datasource(name: &str, filter: &str) -> String {
    let records: String = COLUMNS
        .iter()
        .map(|(c, t, _)| {
            format!(
                "<metadata-record class='column'><remote-name>{c}</remote-name><local-name>[{c}]</local-name>\
                 <parent-name>[Extract]</parent-name><local-type>{t}</local-type></metadata-record>"
            )
        })
        .collect();
    format!(
        "<datasource caption='{name}' inline='true' name='federated.{name}' version='18.1'>\
         <connection class='federated'><relation connection='db.{name}' name='{name}' table='[dbo].[{name}]' type='table' /></connection>\
         {}<extract count='-1' enabled='true' units='records'>\
         <connection class='hyper' dbname='Data/Extracts/{name}.hyper' schema='Extract' tablename='Extract'>\
         <relation name='Extract' table='[Extract].[Extract]' type='table' /><metadata-records>{records}</metadata-records>\
         </connection></extract>{filter}</datasource>",
        columns()
    )
}

fn instance(name: &str) -> String {
    let mut parts = name.split(':');
    let (derivation, column) = (parts.next().unwrap(), parts.next().unwrap());
    let derivation = if derivation == "yr" { "Year" } else { "None" };
    format!(
        "<column-instance column='[{column}]' derivation='{derivation}' name='[{name}]' pivot='key' type='ordinal' />"
    )
}

fn worksheet(name: &str, ds: &str, filter: &str, filtered: &str) -> String {
    format!(
        "<worksheet name='{name}'><table><view><datasources><datasource name='Parameters' />\
         <datasource caption='{ds}' name='federated.{ds}' /></datasources>\
         <datasource-dependencies datasource='Parameters'>{PARAMETERS}</datasource-dependencies>\
         <datasource-dependencies datasource='federated.{ds}'>{}{}{}</datasource-dependencies>\
         {filter}<slices><column>[federated.{ds}].[{filtered}]</column></slices>\
         <aggregation value='true' /></view><style />\
         <panes><pane><view><breakdown value='auto' /></view><mark class='Text' /></pane></panes>\
         <rows>[federated.{ds}].[none:Id:ok]</rows><cols /></table></worksheet>",
        columns(),
        instance("none:Id:ok"),
        if filtered == "none:Id:ok" {
            String::new()
        } else {
            instance(filtered)
        },
    )
}

fn workbook_of(sheets: &[Sheet]) -> String {
    let mut worksheets = String::new();
    let mut names: Vec<&str> = Vec::new();
    let mut actions = String::new();
    for s in sheets {
        let mut filter = condition_filter(
            &format!("[federated.cond].[{}]", s.instance),
            s.instance,
            s.condition,
            s.tested,
        );
        if s.context {
            filter = filter.replacen(
                "class='categorical'",
                "class='categorical' context='true'",
                1,
            );
        }
        if s.action {
            filter = filter.replacen(
                "user:ui-enumeration",
                &format!("user:ui-action-filter='[{ACTION}]' user:ui-enumeration"),
                1,
            );
            actions = format!(
                "<actions><action caption='{ACTION}' name='[{ACTION}]'>\
                 <activation auto-clear='true' type='on-select' />\
                 <source dashboard='Board' type='sheet' worksheet='{SOURCE_ROWS}' />\
                 <command command='tsc:tsl-filter'><param name='special-fields' value='all' />\
                 <param name='target' value='{}' /></command></action></actions>",
                s.name
            );
        }
        worksheets.push_str(&worksheet(s.name, "cond", &filter, s.instance));
        names.push(s.name);
    }
    worksheets.push_str(&worksheet(SOURCE_ROWS, "rows", "", "none:Id:ok"));
    worksheets.push_str(&worksheet(SOURCE_PARAMETER, "prows", "", "none:Id:ok"));
    names.extend([SOURCE_ROWS, SOURCE_PARAMETER]);
    let mut zones = String::new();
    let mut windows = String::new();
    for (i, name) in names.iter().enumerate() {
        let _ = write!(
            zones,
            "<zone h='1000' id='{}' name='{name}' w='100000' x='0' y='{}' />",
            i + 2,
            i * 1000
        );
        let _ = write!(
            windows,
            "<window class='worksheet' hidden='true' name='{name}' />"
        );
    }
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>\n\
         <workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1' \
         xmlns:user='http://www.tableausoftware.com/xml/user'>\
         <datasources><datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>{PARAMETERS}</datasource>\
         {}{}{}</datasources>{actions}\
         <worksheets>{worksheets}</worksheets>\
         <dashboards><dashboard name='Board'><style /><size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />\
         <zones><zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>{zones}</zone></zones>\
         </dashboard></dashboards>\
         <windows source-height='30'>{windows}<window class='dashboard' name='Board' /></windows>\
         </workbook>\n",
        datasource("cond", ""),
        datasource("rows", &condition_filter("[Y]", "Y", "[Y]&gt;=2005", EVERY)),
        datasource(
            "prows",
            &condition_filter("[Y]", "Y", "[Y]&gt;=[Parameters].[Parameter 1]", EVERY)
        ),
    )
}

fn plan_at(deviation: Option<Deviation>) -> DataPlan {
    plan_under(deviation, false)
}

/// The plan with the forms no capture has judged (a parameter, text) planned.
fn plan_unproven(deviation: Option<Deviation>) -> DataPlan {
    plan_under(deviation, true)
}

fn plan_under(deviation: Option<Deviation>, conditions: bool) -> DataPlan {
    plan_of(SHEETS, deviation, conditions)
}

fn plan_of(sheets: &[Sheet], deviation: Option<Deviation>, conditions: bool) -> DataPlan {
    let xml = workbook_of(sheets);
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Conditions.twb",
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
    let experiments = Experiments {
        conditions,
        ..Experiments::default()
    };
    plan_with(&resolution.model, &names, &options, &experiments).plan
}

fn worksheet_in<'a>(plan: &'a DataPlan, name: &str) -> &'a WorksheetPlan {
    plan.worksheets.iter().find(|w| w.name == name).unwrap()
}

fn filters<'a>(plan: &'a DataPlan, name: &str) -> &'a [QueryFilter] {
    let w = worksheet_in(plan, name);
    &w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
        .filters
}

fn only<'a>(plan: &'a DataPlan, name: &str) -> &'a QueryFilter {
    let f = filters(plan, name);
    assert_eq!(f.len(), 1, "{name}: {f:?}");
    &f[0]
}

fn int(value: i64) -> Literal {
    Literal::Integer { value }
}

fn at_least(min: i64, keep_null: bool) -> FilterPredicate {
    FilterPredicate::Range {
        min: Some(int(min)),
        max: None,
        keep_null,
    }
}

fn blocked(plan: &DataPlan) -> Vec<(&str, Vec<&str>)> {
    plan.worksheets
        .iter()
        .map(|w| {
            assert_eq!(w.query.is_some(), w.blockers.is_empty(), "{}", w.name);
            (
                w.name.as_str(),
                w.blockers.iter().map(|b| b.construct.as_str()).collect(),
            )
        })
        .filter(|(_, b): &(&str, Vec<&str>)| !b.is_empty())
        .collect()
}

/// The forms no capture has judged block by name; under the experiment they plan, and the
/// rest block as before.
#[test]
fn the_worksheets_plan_or_block_by_name() {
    let parameter = || vec!["conditionFilter:parameter"];
    let plan = plan_at(None);
    assert_eq!(
        blocked(&plan),
        [
            ("Aggregate", vec!["conditionFilter:aggregate"]),
            ("Always", parameter()),
            ("Another field", vec!["conditionFilter:field"]),
            ("At least a parameter", parameter()),
            ("Equals a parameter", parameter()),
            ("Equals a text", vec!["conditionFilter:text"]),
            ("Not a boolean", vec!["conditionFilter:type"]),
            ("Prefix equals a parameter", parameter()),
            ("Some members", vec!["conditionFilter:members"]),
            (
                SOURCE_PARAMETER,
                vec!["conditionFilter:dataSourceParameter"]
            ),
            ("Unknown field", vec!["conditionFilter:unresolved"]),
            ("Year part", vec!["conditionFilter:derivation"]),
        ]
    );
    let plan = plan_unproven(None);
    assert_eq!(
        blocked(&plan),
        [
            ("Aggregate", vec!["conditionFilter:aggregate"]),
            ("Another field", vec!["conditionFilter:field"]),
            ("Not a boolean", vec!["conditionFilter:type"]),
            ("Some members", vec!["conditionFilter:members"]),
            (
                SOURCE_PARAMETER,
                vec!["conditionFilter:dataSourceParameter"]
            ),
            ("Unknown field", vec!["conditionFilter:unresolved"]),
            ("Year part", vec!["conditionFilter:derivation"]),
        ]
    );
}

/// Under the experiment, text equal to a literal is a staged boolean column of the field, kept
/// at `true`: compared where the field is staged, not under the model's collation.
#[test]
fn a_text_equal_to_a_literal_is_a_staged_test() {
    let plan = plan_unproven(None);
    let f = only(&plan, "Equals a text");
    assert_eq!(
        f.predicate,
        FilterPredicate::members(vec![Literal::Boolean { value: true }])
    );
    assert!(f.computed.is_none() && f.parameter.is_none(), "{f:?}");
}

/// A comparison of the field with a literal is a range of the field's own column, strict on an
/// integer stepped to the next value; null fails it. A real compared strictly is a boolean
/// column kept at `true`.
#[test]
fn a_comparison_with_a_literal_is_a_range_of_the_field() {
    let plan = plan_at(None);
    let f = only(&plan, "At least");
    assert_eq!(f.predicate, at_least(2005, false));
    assert_eq!(f.stage, Stage::DimensionFilter);
    assert_eq!(f.origin, FilterOrigin::Workbook);
    assert!(f.parameter.is_none() && f.computed.is_none());
    assert_eq!(only(&plan, "Above").predicate, at_least(1993, false));
    assert_eq!(only(&plan, "Nulls").predicate, at_least(1, false));
    let between = filters(&plan, "Between");
    assert_eq!(between.len(), 2, "{between:?}");
    // `[Y]>=2000 AND [Y]<=2010`: each conjunct is a range of Y with its bound as written, both
    // inclusive (only `<` and `>` step), and null fails each.
    let bounds: Vec<&FilterPredicate> = between.iter().map(|f| &f.predicate).collect();
    assert!(bounds.contains(&&at_least(2000, false)), "{bounds:?}");
    assert!(
        bounds.contains(&&FilterPredicate::Range {
            min: None,
            max: Some(int(2010)),
            keep_null: false,
        }),
        "{bounds:?}"
    );
    assert_eq!(
        only(&plan, "Above a real").predicate,
        FilterPredicate::members(vec![Literal::Boolean { value: true }])
    );
}

/// Under the experiment, a parameter is its value in this state, recorded as the parameter the
/// test reads. A text
/// compared with one is not a member test (members compare under the model's collation, the
/// condition under the data source's): it is the parameter rules' text comparison, computed
/// in the query on a column free of the parameter. Each worksheet records the parameter, even
/// where the condition is true for every member in this state.
#[test]
fn a_parameter_is_its_value_in_this_state() {
    let plan = plan_unproven(None);
    for (name, parameter) in [
        ("Equals a parameter", "Parameter 2"),
        ("Prefix equals a parameter", "Parameter 2"),
        ("At least a parameter", "Parameter 1"),
        ("Always", "Parameter 1"),
    ] {
        let read: Vec<&str> = worksheet_in(&plan, name)
            .parameters
            .iter()
            .map(|p| p.parameter.as_str())
            .collect();
        assert!(
            read.iter().any(|p| p.contains(parameter)),
            "{name}: {read:?}"
        );
    }
    for name in ["Equals a parameter", "Prefix equals a parameter"] {
        let f = only(&plan, name);
        assert_eq!(
            f.predicate,
            FilterPredicate::members(vec![Literal::Boolean { value: true }]),
            "{name}"
        );
        let dax = rfm_plan::dax::query(worksheet_in(&plan, name).query.as_ref().unwrap()).unwrap();
        assert!(
            dax.contains("EXACT(") && dax.contains("\"ab\""),
            "{name}: {dax}"
        );
    }
    let f = only(&plan, "At least a parameter");
    assert_eq!(f.predicate, at_least(2005, false));
    // True in this state for every member: no filter.
    assert!(filters(&plan, "Always").is_empty());
}

#[test]
fn a_context_condition_is_a_context_filter() {
    let plan = plan_at(None);
    let f = only(&plan, "In context");
    assert_eq!(f.stage, Stage::ContextFilter);
    assert_eq!(f.predicate, at_least(2005, false));
}

/// In a data source filter, the condition is a row filter of the model table, and the
/// worksheet's query repeats nothing.
#[test]
fn a_data_source_condition_is_a_row_filter() {
    let plan = plan_at(None);
    let rows: Vec<&FilterPredicate> = plan
        .designs
        .iter()
        .flat_map(|d| &d.tables)
        .flat_map(|t| &t.row_filters)
        .map(|r| &r.predicate)
        .collect();
    assert_eq!(rows, [&at_least(2005, false)]);
    assert!(filters(&plan, SOURCE_ROWS).is_empty());
}

/// The condition of "At least", which plans as a range, blocks by name when a filter action
/// sets it, with or without the experiment.
#[test]
fn a_condition_set_by_an_action_blocks_by_name() {
    for conditions in [false, true] {
        let plan = plan_of(MORE, None, conditions);
        // The action's refusal comes before the experiment's; "Never" plans, and the only other
        // blocker is the data source filter that reads a parameter, as in the other workbook.
        assert_eq!(
            blocked(&plan),
            [
                (SET_BY_ACTION, vec!["conditionFilter:action"]),
                (
                    SOURCE_PARAMETER,
                    vec!["conditionFilter:dataSourceParameter"]
                ),
            ],
            "experiment: {conditions}"
        );
    }
}

/// A condition false for every member keeps no member: one filter on the dimension filters'
/// stage that keeps no row, with no parameter and nothing computed in the query.
#[test]
fn a_condition_false_for_every_member_keeps_no_row() {
    let plan = plan_of(MORE, None, false);
    // `1>2` reads no field and is false whatever the member of Y: no member is kept.
    let f = only(&plan, NEVER);
    assert_eq!(f.predicate, FilterPredicate::Empty);
    assert_eq!(f.stage, Stage::DimensionFilter);
    assert_eq!(f.origin, FilterOrigin::Workbook);
    assert!(f.parameter.is_none() && f.computed.is_none(), "{f:?}");
}

/// Ignoring condition filters drops every one, in a data source filter too; ignoring data
/// source filters drops only that one.
#[test]
fn ignoring_condition_filters_drops_exactly_them() {
    let plan = plan_at(Some(Deviation::ConditionFilterIgnored));
    for s in SHEETS {
        let w = worksheet_in(&plan, s.name);
        if w.query.is_some() {
            assert!(filters(&plan, s.name).is_empty(), "{}", s.name);
        }
    }
    assert!(
        plan.designs
            .iter()
            .flat_map(|d| &d.tables)
            .all(|t| t.row_filters.is_empty())
    );
    let plan = plan_at(Some(Deviation::DatasourceFilterIgnored));
    assert!(
        plan.designs
            .iter()
            .flat_map(|d| &d.tables)
            .all(|t| t.row_filters.is_empty())
    );
    assert_eq!(only(&plan, "At least").predicate, at_least(2005, false));
}

#[test]
fn keeping_null_changes_only_the_ranges_and_the_booleans() {
    let plan = plan_unproven(Some(Deviation::ConditionKeepsNull));
    assert_eq!(only(&plan, "Nulls").predicate, at_least(1, true));
    assert_eq!(only(&plan, "At least").predicate, at_least(2005, true));
    assert_eq!(
        only(&plan, "Above a real").predicate,
        FilterPredicate::NotIn {
            values: vec![Literal::Boolean { value: false }],
            ranges: Vec::new(),
        }
    );
    let saved = plan_unproven(None);
    assert_eq!(
        only(&saved, "Above a real").predicate,
        FilterPredicate::members(vec![Literal::Boolean { value: true }])
    );
    let mut kept = only(&plan, "Equals a parameter").clone();
    assert_eq!(
        kept.predicate,
        FilterPredicate::NotIn {
            values: vec![Literal::Boolean { value: false }],
            ranges: Vec::new(),
        }
    );
    kept.predicate = FilterPredicate::members(vec![Literal::Boolean { value: true }]);
    assert_eq!(&kept, only(&saved, "Equals a parameter"));
}

#[test]
fn the_emitted_forms_are_stable() {
    let plan = plan_unproven(None);
    let mut out = String::new();
    for name in [
        "At least",
        "Above a real",
        "Equals a parameter",
        "Prefix equals a parameter",
        "Nulls",
        "In context",
        SOURCE_ROWS,
    ] {
        let w = worksheet_in(&plan, name);
        let _ = writeln!(
            out,
            "-- {name}\n{}",
            rfm_plan::dax::query(w.query.as_ref().unwrap()).unwrap()
        );
    }
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    insta::assert_snapshot!(out);
}
