#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/functions_dates.twb`) whose data sources set
//! the date options date parts depend on: a start of week other than the default, a fiscal year
//! that does not start in January, and a start of week the planner cannot read. Its worksheets
//! use week and weekday parts as pills and in calculations, `DATEDIFF` with and without a
//! start-of-week argument, `%`, and text functions with `ATTR` over text.

use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::plan::{DataPlan, GuardKind, QueryPlan, ResultSource, ScalarType, WorksheetPlan};
use rfm_plan::{Deviation, NameMap, PlanOptions, Planning, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/functions_dates.twb");

fn planning_with(options: &PlanOptions) -> Planning {
    planning_xml(FIXTURE, options)
}

fn planning_xml(xml: &str, options: &PlanOptions) -> Planning {
    planning_xml_with_names(xml, options, |_| {})
}

fn planning_xml_with_names(
    xml: &str,
    options: &PlanOptions,
    bind: impl FnOnce(&mut NameMap),
) -> Planning {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Functions.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    bind(&mut names);
    plan(&resolution.model, &names, options)
}

fn data_plan() -> &'static DataPlan {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    &PLANNING
        .get_or_init(|| planning_with(&PlanOptions::default()))
        .plan
}

fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn query<'p>(plan: &'p DataPlan, name: &str) -> &'p QueryPlan {
    let ws = sheet(plan, name);
    ws.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", ws.blockers))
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

fn blockers(plan: &DataPlan, name: &str) -> Vec<String> {
    sheet(plan, name)
        .blockers
        .iter()
        .map(|b| b.construct.clone())
        .collect()
}

fn line_of<'s>(sql: &'s str, column: &str) -> &'s str {
    let alias = format!("AS `{column}`,");
    let last = format!("AS `{column}`\n");
    sql.lines()
        .find(|l| l.ends_with(&alias) || format!("{l}\n").ends_with(&last))
        .unwrap_or_else(|| panic!("no column {column} in\n{sql}"))
}

#[test]
fn only_an_unknown_week_start_and_a_weekday_start_argument_block() {
    let blocked: Vec<(&str, Vec<String>)> = data_plan()
        .worksheets
        .iter()
        .filter(|w| w.query.is_none() && !w.name.starts_with("Clock "))
        .map(|w| (w.name.as_str(), blockers(data_plan(), &w.name)))
        .collect();
    assert_eq!(
        blocked,
        vec![
            (
                "Unknown Week Start",
                vec!["datePart:StartOfWeek".to_owned()]
            ),
            (
                "Weekday Named Start",
                vec!["datePart:WeekdayStartArgument".to_owned()]
            ),
        ]
    );
}

/// The data source starts weeks on Monday (2 counting from Sunday = 1): every week form
/// counts from it, in Spark and in DAX, except the number of a weekday, on a shelf or from
/// `DATEPART('weekday')` in a calculation, which Tableau numbers from Sunday = 1 whatever the
/// start of week (the start of week orders the weekdays, it does not number them): the shelf's
/// weekday and the calculation are one staged column.
#[test]
fn the_data_source_start_of_week_decides_every_week_form() {
    let sql = sql(data_plan());
    assert!(
        line_of(&sql, "week_number").contains(
            "((dayofyear(`day`) + 6 + pmod(dayofweek(trunc(`day`, 'YEAR')) - 2, 7)) div 7)"
        )
    );
    assert!(line_of(&sql, "weekday_number").contains("(pmod(dayofweek(`day`) - 1, 7) + 1)"));
    assert!(
        line_of(&sql, "day_start_of_week")
            .contains("date_sub(CAST(`day` AS DATE), pmod(dayofweek(`day`) - 2, 7))")
    );
    assert!(line_of(&sql, "weeks_between").contains("pmod(dayofweek(`due`) - 2, 7)"));
    let dax = dax(data_plan(), "Week Calcs");
    assert!(dax.contains("WEEKNUM(__a1, 2)"), "{dax}");
    assert!(dax.contains("MOD(WEEKDAY(__a2, 1) - 2, 7)"), "{dax}");
}

/// `DATEDIFF('week', a, b, 'sunday')` counts Sunday boundaries whatever the data source says.
#[test]
fn a_start_of_week_argument_overrides_the_data_source() {
    let sql = sql(data_plan());
    let line = line_of(&sql, "weeks_between_sunday");
    assert!(line.contains("pmod(dayofweek(`due`) - 1, 7)"), "{line}");
    assert!(line.contains("pmod(dayofweek(`day`) - 1, 7)"), "{line}");
    assert!(!line.contains("- 2, 7"), "{line}");
}

/// An unreadable start of week blocks the week parts and nothing else.
#[test]
fn date_settings_the_planner_does_not_reproduce_block_only_the_parts_they_decide() {
    assert_eq!(
        blockers(data_plan(), "Unknown Week Start"),
        ["datePart:StartOfWeek"]
    );
    assert!(blockers(data_plan(), "Unknown Week Start Month").is_empty());
}

/// The `Fiscal` data source's `<date-options>`, its `[Day]` column, and its `Fiscal Year`
/// worksheet's row replaced: `day` is the column's XML and, with `calc`, the row is a
/// calculation `(datatype, formula)` instead of the year of `[Day]`.
fn fiscal_plan(options: &str, day: &str, calc: Option<(&str, &str)>) -> DataPlan {
    let declared = "      <column datatype='date' name='[Day]' role='dimension' type='ordinal' />\n      \
        <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />\n      \
        <date-options fiscal-year-start='april' />";
    let mut xml = FIXTURE.replace("\r\n", "\n");
    assert!(xml.contains(declared));
    let calc_column = calc.map(|(datatype, formula)| {
        format!(
            "<column caption='F' datatype='{datatype}' name='[Calc_F]' role='dimension' \
             type='ordinal'><calculation class='tableau' formula='{formula}' /></column>"
        )
    });
    xml = xml.replace(
        declared,
        &format!(
            "      {day}\n      {}\n      <column aggregation='Sum' datatype='real' name='[Amount]' \
             role='measure' type='quantitative' />\n      {options}",
            calc_column.clone().unwrap_or_default()
        ),
    );
    if let Some(column) = calc_column {
        let instance = "<column-instance column='[Day]' derivation='Year' name='[yr:Day:ok]' \
            pivot='key' type='ordinal' />";
        assert!(xml.contains(instance));
        xml = xml
            .replace(
                instance,
                &format!(
                    "{column}<column-instance column='[Calc_F]' derivation='None' \
                     name='[none:Calc_F:ok]' pivot='key' type='ordinal' />"
                ),
            )
            .replace(
                "<rows>[federated.fiscal].[yr:Day:ok]</rows>",
                "<rows>[federated.fiscal].[none:Calc_F:ok]</rows>",
            );
    }
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Functions.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(&resolution.model, &names, &PlanOptions::default()).plan
}

const DAY: &str = "<column datatype='date' name='[Day]' role='dimension' type='ordinal' />";
const APRIL: &str = "<date-options fiscal-year-start='april' />";

/// A fiscal year starting in April: the year of a date is the year its fiscal year ends in, in
/// Spark and in DAX; the month is not fiscal.
#[test]
fn a_fiscal_year_start_decides_the_year_quarter_and_week() {
    let sql = sql(data_plan());
    assert!(
        line_of(&sql, "day_year")
            .contains("(year(`day`) + CASE WHEN month(`day`) >= 4 THEN 1 ELSE 0 END)")
    );
    assert!(line_of(&sql, "day_month").contains("month(`day`)"));
    let calcs = [
        (
            "integer",
            "DATEPART(&apos;quarter&apos;, [Day])",
            "(pmod(month(`day`) - 4, 12) div 3 + 1)",
        ),
        (
            "date",
            "DATETRUNC(&apos;year&apos;, [Day])",
            "add_months(trunc(`day`, 'MM'), 0 - pmod(month(`day`) - 4, 12))",
        ),
        (
            "date",
            "DATETRUNC(&apos;quarter&apos;, [Day])",
            "add_months(trunc(`day`, 'MM'), 0 - pmod(month(`day`) - 4, 3))",
        ),
        (
            "integer",
            "DATEPART(&apos;week&apos;, [Day])",
            " div 7 + 1)",
        ),
        ("integer", "YEAR([Day])", "month(`day`) >= 4"),
        // Weeks start on the same day in either calendar; the month is the calendar month.
        (
            "date",
            "DATETRUNC(&apos;week&apos;, [Day])",
            "date_sub(CAST(`day` AS DATE), pmod(dayofweek(`day`) - 1, 7))",
        ),
        (
            "integer",
            "DATEPART(&apos;month&apos;, [Day]) * 10",
            "CAST((month(`day`) * 10L) AS BIGINT)",
        ),
    ];
    for (datatype, formula, form) in calcs {
        let plan = fiscal_plan(APRIL, DAY, Some((datatype, formula)));
        assert!(
            sheet(&plan, "Fiscal Year").blockers.is_empty(),
            "{formula}: {:?}",
            sheet(&plan, "Fiscal Year").blockers
        );
        let sql = self::sql(&plan);
        assert!(line_of(&sql, "f").contains(form), "{formula}\n{sql}");
    }
}

fn month_year_plan(
    date_options: &str,
    member_filter: &str,
    continuous: bool,
    date: bool,
) -> DataPlan {
    let mut xml = FIXTURE
        .replace(APRIL, date_options)
        .replace(
            "derivation='Year' name='[yr:Day:ok]'",
            "derivation='MY' name='[yr:Day:ok]'",
        )
        .replace("[yr:Day:ok]", "[my:Day:ok]");
    if continuous {
        xml = xml
            .replace(
                "name='[my:Day:ok]' pivot='key' type='ordinal'",
                "name='[my:Day:qk]' pivot='key' type='quantitative'",
            )
            .replace("[my:Day:ok]", "[my:Day:qk]");
    }
    if !date {
        xml = xml
            .replace(DAY, &DAY.replace("datatype='date'", "datatype='integer'"))
            .replace(
                "<local-type>date</local-type>",
                "<local-type>integer</local-type>",
            );
    }
    let first = xml.find("<worksheet name='Fiscal Year'>").unwrap();
    let pos = first + xml[first..].find("<aggregation ").unwrap();
    xml.insert_str(pos, member_filter);
    planning_xml(&xml, &PlanOptions::default()).plan
}

#[test]
fn a_month_year_shelf_and_its_filters_share_the_integer_calendar_key() {
    let member =
        |raw| format!("<groupfilter function='member' level='[my:Day:ok]' member='{raw}' />");
    let filter = |group| {
        format!(
            "<filter class='categorical' column='[federated.fiscal].[my:Day:ok]'>{group}</filter>"
        )
    };
    let union = format!(
        "<groupfilter function='union' user:ui-enumeration='inclusive'>{}{}</groupfilter>",
        member("219712"),
        member("219801"),
    );
    for (group, keys) in [(member("219712"), "219712"), (union, "219712, 219801")] {
        let plan = month_year_plan("", &filter(group), false, true);
        let query = query(&plan, "Fiscal Year");
        let month_key = query
            .result
            .iter()
            .find(|c| c.oracle_field == "[federated.fiscal].[my:Day:ok]")
            .unwrap();
        assert_eq!(month_key.value_type, ScalarType::Integer);
        let ResultSource::GroupBy { column } = &month_key.source else {
            panic!("MY did not group by a physical column: {month_key:?}");
        };
        assert_eq!(query.group_by.as_slice(), std::slice::from_ref(column));
        let sql = sql(&plan);
        let delta_column = rfm_plan::names::slug(&column.column);
        assert!(
            line_of(&sql, &delta_column).contains("(year(`day`) * 100 + month(`day`))"),
            "{sql}"
        );
        let dax = dax(&plan, "Fiscal Year");
        let dax_column = rfm_plan::dax::column_ref(column);
        assert!(
            dax.contains(&format!("TREATAS({{{keys}}}, {dax_column})")),
            "{dax}"
        );
    }
    for invalid in ["219713", "#2197-12-01#", "219712.0"] {
        let plan = month_year_plan("", &filter(member(invalid)), false, true);
        assert_eq!(
            blockers(&plan, "Fiscal Year"),
            ["filterMember"],
            "{invalid}"
        );
    }
}

#[test]
fn month_year_refuses_unproved_date_settings_and_non_dates() {
    for setting in [APRIL, "<date-options fiscal-year-start='brumaire' />"] {
        let plan = month_year_plan(setting, "", false, true);
        assert_eq!(blockers(&plan, "Fiscal Year"), ["datePart:FiscalYear"]);
    }
    for (continuous, date) in [(true, true), (false, false)] {
        let plan = month_year_plan("", "", continuous, date);
        assert_eq!(
            blockers(&plan, "Fiscal Year"),
            ["derivation:datePart"],
            "continuous={continuous}, date={date}"
        );
    }
}

/// `DATEDIFF` and `DATENAME` of the fiscal parts have no stated rule and block; a start the
/// planner cannot read blocks the year, quarter and week and nothing else.
#[test]
fn fiscal_parts_without_a_stated_rule_block() {
    for formula in [
        "DATEDIFF(&apos;year&apos;, [Day], [Day])",
        "DATEDIFF(&apos;quarter&apos;, [Day], [Day])",
        "DATEDIFF(&apos;week&apos;, [Day], [Day])",
        "DATENAME(&apos;year&apos;, [Day])",
    ] {
        let datatype = if formula.starts_with("DATENAME") {
            "string"
        } else {
            "integer"
        };
        let plan = fiscal_plan(APRIL, DAY, Some((datatype, formula)));
        assert_eq!(
            blockers(&plan, "Fiscal Year"),
            ["datePart:FiscalYear"],
            "{formula}"
        );
    }
    let month = fiscal_plan(
        APRIL,
        DAY,
        Some(("integer", "DATEDIFF(&apos;month&apos;, [Day], [Day])")),
    );
    assert!(blockers(&month, "Fiscal Year").is_empty());
    let unknown = fiscal_plan("<date-options fiscal-year-start='brumaire' />", DAY, None);
    assert_eq!(blockers(&unknown, "Fiscal Year"), ["datePart:FiscalYear"]);
    assert!(blockers(&unknown, "Fiscal Month").is_empty());
}

/// A field that sets its own fiscal year start: a date part on a shelf reads it; a
/// calculation's fiscal parts block, since which of the two starts it reads is not known.
#[test]
fn a_field_s_own_fiscal_year_start() {
    let own = "<column datatype='date' fiscal-year-start='7' name='[Day]' role='dimension' \
        type='ordinal' />";
    let shelf = fiscal_plan(APRIL, own, None);
    assert!(
        line_of(&sql(&shelf), "day_year").contains("month(`day`) >= 7"),
        "{}",
        sql(&shelf)
    );
    let calc = fiscal_plan(
        APRIL,
        own,
        Some(("integer", "DATEPART(&apos;quarter&apos;, [Day])")),
    );
    assert_eq!(
        blockers(&calc, "Fiscal Year"),
        ["datePart:FiscalYearPerField"]
    );
    let month = fiscal_plan(
        APRIL,
        own,
        Some(("integer", "DATEPART(&apos;month&apos;, [Day])")),
    );
    assert!(blockers(&month, "Fiscal Year").is_empty());
    // A field whose start equals its data source's is not apart from it.
    let same = "<column datatype='date' fiscal-year-start='4' name='[Day]' role='dimension' \
        type='ordinal' />";
    let calc = fiscal_plan(
        APRIL,
        same,
        Some(("integer", "DATEPART(&apos;quarter&apos;, [Day])")),
    );
    assert!(blockers(&calc, "Fiscal Year").is_empty());
}

/// A field's own fiscal year start leaves undecided only a date part whose date argument is
/// that field, parentheses aside. A date part of an expression of it (here `DATEADD`, the way
/// a workbook builds its fiscal year by hand) reads the data source's start.
#[test]
fn a_field_s_own_start_leaves_undecided_only_a_part_of_that_field() {
    let own = "<column datatype='date' fiscal-year-start='7' name='[Day]' role='dimension' \
        type='ordinal' />";
    for (datatype, formula) in [
        ("integer", "YEAR([Day])"),
        ("integer", "DATEPART(&apos;quarter&apos;, (([Day])))"),
        ("date", "DATETRUNC(&apos;year&apos;, [Day])"),
    ] {
        let plan = fiscal_plan(APRIL, own, Some((datatype, formula)));
        assert_eq!(
            blockers(&plan, "Fiscal Year"),
            ["datePart:FiscalYearPerField"],
            "{formula}"
        );
    }
    for (datatype, formula, form) in [
        (
            "integer",
            "DATEPART(&apos;quarter&apos;, DATEADD(&apos;month&apos;, 3, [Day]))",
            "month(add_months(",
        ),
        (
            "integer",
            "YEAR(DATEADD(&apos;month&apos;, 3, [Day]))",
            ")) >= 4 THEN 1 ELSE 0 END)",
        ),
    ] {
        let plan = fiscal_plan(APRIL, own, Some((datatype, formula)));
        assert!(
            sheet(&plan, "Fiscal Year").blockers.is_empty(),
            "{formula}: {:?}",
            sheet(&plan, "Fiscal Year").blockers
        );
        let sql = self::sql(&plan);
        let line = line_of(&sql, "f");
        assert!(line.contains(form), "{formula}\n{sql}");
        assert!(!line.contains(">= 7"), "{formula}\n{sql}");
    }
}

/// The fixture with the `Week Number` calculation (`DATEPART('week', [Day])` under the Monday
/// data source) replaced by `formula` of `datatype`.
fn week_calc_plan(formula: &str, datatype: &str) -> DataPlan {
    let xml = FIXTURE
        .replace("\r\n", "\n")
        .replace(
            "datatype='integer' name='[Calc_Week]'",
            &format!("datatype='{datatype}' name='[Calc_Week]'"),
        )
        .replace(
            "formula='DATEPART(&apos;week&apos;, [Day])'",
            &format!("formula='{formula}'"),
        );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Functions.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(&resolution.model, &names, &PlanOptions::default()).plan
}

/// `WEEK(d)` counts weeks from Sunday under a data source that starts them on Monday, while
/// `DATEPART('week', d)` of the same data source counts from Monday; `DATENAME('week', d)` is
/// the number as text under a Sunday start and is held by name under another.
#[test]
fn week_counts_from_sunday_and_datename_of_the_week_needs_a_sunday_start() {
    let week = week_calc_plan("WEEK([Day])", "integer");
    assert!(blockers(&week, "Week Calcs").is_empty());
    let sql = sql(&week);
    assert!(
        line_of(&sql, "week_number").contains(
            "((dayofyear(`day`) + 6 + pmod(dayofweek(trunc(`day`, 'YEAR')) - 1, 7)) div 7)"
        ),
        "{sql}"
    );
    assert!(line_of(&sql, "weeks_between").contains("pmod(dayofweek(`due`) - 2, 7)"));
    let monday = week_calc_plan("DATENAME(&apos;week&apos;, [Day])", "string");
    assert_eq!(
        blockers(&monday, "Week Calcs"),
        ["datePart:WeekStartUndecided"]
    );
    let sunday = week_calc_plan(
        "DATENAME(&apos;week&apos;, [Day], &apos;sunday&apos;)",
        "string",
    );
    assert!(blockers(&sunday, "Week Calcs").is_empty());
    let line = line_of(&self::sql(&sunday), "week_number").to_owned();
    assert!(
        line.contains("pmod(dayofweek(trunc(`day`, 'YEAR')) - 1, 7)"),
        "{line}"
    );
}

/// The deliberate violation for the value gate: weeks start one day later than the data source
/// says, in every week form; a start of week the calculation names is kept.
#[test]
fn the_week_start_deviation_shifts_the_data_source_start_of_week() {
    let shifted = planning_with(&PlanOptions {
        deviation: Some(Deviation::WeekStartShifted),
        ..PlanOptions::default()
    })
    .plan;
    let sql = sql(&shifted);
    assert!(line_of(&sql, "week_number").contains("pmod(dayofweek(trunc(`day`, 'YEAR')) - 3, 7)"));
    assert!(line_of(&sql, "weekday_number").contains("(pmod(dayofweek(`day`) - 1, 7) + 1)"));
    assert!(line_of(&sql, "weeks_between_sunday").contains("pmod(dayofweek(`due`) - 1, 7)"));
    assert!(dax(&shifted, "Week Calcs").contains("WEEKNUM(__a1, 12)"));
}

/// `%` on integers is a remainder whose divisor of zero gives null; `+` on text concatenates;
/// `ATTR` over text is the value when the group's minimum equals its maximum.
#[test]
fn remainders_text_and_attr_over_text_are_planned() {
    let sql = sql(data_plan());
    assert!(line_of(&sql, "units_rest").contains("(`units` % NULLIF(3L, 0))"));
    assert!(line_of(&sql, "tag").contains("concat(left(`label`, 2L), "));
    let dax = dax(data_plan(), "Text Calcs");
    assert!(
        dax.contains("IF(MIN('Weeks'[Label]) = MAX('Weeks'[Label]), MIN('Weeks'[Label]))"),
        "{dax}"
    );
}

/// The context-filtered worksheet of `fixtures/placement_variants.twb` with its calculation's
/// value and aggregation replaced: `AGG(IF [Sold On] = {MAX([Sold On])} THEN value END)`.
fn conditional_dax(value: &str, datatype: &str, derivation: &str, prefix: &str) -> String {
    let xml = include_str!("fixtures/placement_variants.twb")
        .replace("\r\n", "\n")
        .replace(
            "{MAX([Sold On])} THEN [Amount] END",
            &format!("{{MAX([Sold On])}} THEN {value} END"),
        )
        .replace(
            "datatype='real' name='[Calc_Latest]'",
            &format!("datatype='{datatype}' name='[Calc_Latest]'"),
        )
        .replace(
            "derivation='Sum' name='[sum:Calc_Latest:qk]'",
            &format!("derivation='{derivation}' name='[{prefix}:Calc_Latest:qk]'"),
        )
        .replace(
            "[sum:Calc_Latest:qk]",
            &format!("[{prefix}:Calc_Latest:qk]"),
        );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Placement.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let plan = plan(&resolution.model, &names, &PlanOptions::default()).plan;
    dax(&plan, "Latest Context Filter")
}

/// `ATTR`, `MIN` and `MAX` of `IF c THEN x END` where `c` reads a value of the query (rule L5):
/// the value is aggregated over the rows `c` keeps, and a true-or-false value is ranked by its
/// code over its distinct values, since DAX's `MIN`, `MAX` and the comparison of `ATTR` refuse
/// booleans. `ATTR` of any other type is the value when the minimum equals the maximum.
#[test]
fn attr_min_and_max_of_a_conditional_value_are_planned_under_a_context_filter() {
    let filter = "KEEPFILTERS(FILTER(ALL('Place'[Sold On]), ";
    let number = conditional_dax("[Amount]", "real", "Attribute", "attr");
    assert!(
        number.contains(&format!(
            "CALCULATE(IF(MIN('Place'[Amount]) = MAX('Place'[Amount]), MIN('Place'[Amount])), {filter}"
        )),
        "{number}"
    );
    for (derivation, prefix) in [("Attribute", "attr"), ("Min", "min"), ("Max", "max")] {
        let flag = conditional_dax("[Amount] &gt; 0", "boolean", derivation, prefix);
        assert!(flag.contains(filter), "{flag}");
        assert!(flag.contains(" = 1}, NOT(ISBLANK(__"), "{flag}");
        // The value column is read only through VALUES, never by MIN or MAX.
        assert_eq!(
            flag.matches("(value)])").count(),
            flag.matches("VALUES('Place'[").count(),
            "{flag}"
        );
    }
}

/// A calculation of literals only (`1 + 1`) is row-level by its class but reads no row; Tableau
/// accepts it beside an aggregate, and the planner lowers it there as the constant it is.
#[test]
fn a_constant_calculation_beside_an_aggregate_is_planned_as_a_literal() {
    let factor = "<column caption='Factor' datatype='integer' name='[Calc_Factor]' \
                  role='measure' type='quantitative'>\
                  <calculation class='tableau' formula='1 + 1' /></column>";
    let xml = FIXTURE
        .replace("\r\n", "\n")
        .replace(
            "DATEPART(&apos;week&apos;, MAX([Day]))",
            "SUM([Units]) * [Calc_Factor]",
        )
        .replace(
            "<column caption='Week Number' datatype='integer' name='[Calc_Week]'",
            &format!("{factor}<column caption='Week Number' datatype='integer' name='[Calc_Week]'"),
        );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Functions.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let plan = plan(&resolution.model, &names, &PlanOptions::default()).plan;
    let dax = dax(&plan, "Week Calcs");
    assert!(
        dax.contains("VAR __l1 = SUM('Weeks'[Units]) VAR __r2 = (1 + 1) RETURN"),
        "{dax}"
    );
}

/// A FIXED `MIN` or `MAX` of a calculated text (`WINDOW MAX (text)`) is computed by Spark in
/// binary order with a flag column set where the partition's binary minimum and maximum
/// differ; the query that reads it refuses when any row has the flag set, the two windows over
/// the same text and partition share one flag, and a worksheet of the same data source that
/// does not read the value carries no guard.
#[test]
fn a_fixed_extreme_of_text_is_guarded_by_its_flag() {
    let plan = week_calc_plan(
        "{FIXED [Due] : MIN(STR(YEAR([Day])))} + {FIXED [Due] : MAX(STR(YEAR([Day])))}",
        "string",
    );
    assert!(blockers(&plan, "Week Calcs").is_empty());
    let flag = "Week Number (undecided)";
    let q = query(&plan, "Week Calcs");
    assert_eq!(
        q.undecided_extremes
            .iter()
            .map(|c| c.column.as_str())
            .collect::<Vec<_>>(),
        [flag]
    );
    let guards = &sheet(&plan, "Week Calcs").guards;
    assert!(
        guards
            .iter()
            .any(|g| g.kind == GuardKind::TextExtremeUndecided
                && g.subject == format!("'Weeks'[{flag}]")),
        "{guards:?}"
    );
    let dax = dax(&plan, "Week Calcs");
    assert!(
        dax.contains(&format!(
            "VAR __decided1 =\n        ISEMPTY(FILTER(ALL('Weeks'[{flag}]), 'Weeks'[{flag}]))"
        )),
        "{dax}"
    );
    assert!(dax.contains("IF(__decided1, TRUE(), ERROR("), "{dax}");
    let sql = sql(&plan);
    let window = "(CAST(year(`day`) AS STRING)) OVER (PARTITION BY `due`)";
    assert!(
        line_of(&sql, "week_number_undecided").contains(&format!(
            "CASE WHEN (min{window} <> max{window}) THEN TRUE ELSE FALSE END"
        )),
        "{sql}"
    );
    assert!(query(&plan, "Text Calcs").undecided_extremes.is_empty());
    assert!(
        sheet(&plan, "Text Calcs")
            .guards
            .iter()
            .all(|g| g.kind != GuardKind::TextExtremeUndecided)
    );
}
#[test]
fn makedatetime_hour_reads_the_datetime_when_the_date_is_not_null() {
    let plan = data_plan();
    query(plan, "Clock Hour");
    let derive = sql(plan);
    let line = line_of(&derive, "clock_value_hour");
    assert!(
        line.contains("hour(CASE WHEN (NOT (`d` IS NULL)) THEN `t` END)"),
        "{line}"
    );
}

#[test]
fn makedatetime_deliberate_violations_change_the_clock_hour() {
    let right = sql(data_plan());
    assert!(
        line_of(&right, "clock_value_hour")
            .contains("hour(CASE WHEN (NOT (`d` IS NULL)) THEN `t` END)")
    );
    for (deviation, value) in [
        (Deviation::MakeDateTimeClockOfDate, "CAST(`d` AS TIMESTAMP)"),
        (
            Deviation::MakeDateTimeHourShifted,
            "timestampadd(HOUR, 1L, `t`)",
        ),
    ] {
        let planning = planning_with(&PlanOptions {
            deviation: Some(deviation),
            ..PlanOptions::default()
        });
        query(&planning.plan, "Clock Hour");
        let derive = sql(&planning.plan);
        let line = line_of(&derive, "clock_value_hour");
        assert!(!line.contains(" THEN `t` END) "), "{line}");
        assert!(
            line.contains(&format!(
                "hour(CASE WHEN (NOT (`d` IS NULL)) THEN {value} END)"
            )),
            "{deviation:?}: {line}"
        );
    }
}

#[test]
fn makedatetime_hour_of_a_parsed_clock_reads_the_parse() {
    let plan = data_plan();
    query(plan, "Clock Parsed Hour");
    let derive = sql(plan);
    let line = line_of(&derive, "parsed_clock_value_hour");
    assert!(
        line.contains("hour(CASE WHEN (NOT (`d` IS NULL)) THEN CASE WHEN")
            && line.contains("regexp_extract(")
            && line.contains("`s`")
            && line.contains("make_timestamp(1900, 1, 1,"),
        "{line}"
    );
}

#[test]
fn makedatetime_minute_and_second_read_the_datetime() {
    let plan = data_plan();
    let derive = sql(plan);
    for (name, part) in [("Clock Minute", "minute"), ("Clock Second", "second")] {
        query(plan, name);
        let line = line_of(&derive, &format!("clock_value_{part}"));
        assert!(
            line.contains(&format!(
                "{part}(CASE WHEN (NOT (`d` IS NULL)) THEN `t` END)"
            )),
            "{line}"
        );
    }
}

#[test]
fn makedatetime_refuses_the_wrong_argument_types() {
    let plan = data_plan();
    for (name, construct) in [
        (
            "Clock Datetime First",
            "function:MAKEDATETIME(date argument not a date)",
        ),
        (
            "Clock Text Second",
            "function:MAKEDATETIME(time argument not a date-time)",
        ),
    ] {
        assert_eq!(blockers(plan, name), [construct], "{name}");
    }
}

#[test]
fn makedatetime_remains_unmapped_outside_time_parts_on_shelves() {
    let plan = data_plan();
    for name in [
        "Clock Value",
        "Clock Day Truncation",
        "Clock Hour Calculation",
        "Clock Year",
    ] {
        assert_eq!(blockers(plan, name), ["function:MAKEDATETIME"], "{name}");
    }
}

#[test]
fn makedatetime_checks_the_date_arguments_null_count() {
    let with = |change: &dyn Fn(&mut rfm_plan::names::BoundColumn), live| {
        planning_xml_with_names(FIXTURE, &PlanOptions::default(), |names| {
            let binding = names.sources.get_mut("federated.clock").unwrap();
            change(binding.fields.get_mut("[D]").unwrap());
            if live {
                binding.statistics_command = Some("rayfin-migrate migrate statistics".to_owned());
            }
        })
    };
    let one_null = with(&|c| c.null_count = Some(1), false);
    assert_eq!(
        blockers(&one_null.plan, "Clock Hour"),
        ["function:MAKEDATETIME(null date)"]
    );
    let zero_nulls = with(&|c| c.null_count = Some(0), true);
    assert!(sheet(&zero_nulls.plan, "Clock Hour").query.is_some());
    let missing_live = with(&|c| c.null_count = None, true);
    assert_eq!(
        blockers(&missing_live.plan, "Clock Hour"),
        ["function:MAKEDATETIME(null date)"]
    );
    let missing_offline = with(&|c| c.null_count = None, false);
    assert!(sheet(&missing_offline.plan, "Clock Hour").query.is_some());
}

#[test]
fn plans_sql_and_queries_are_stable() {
    let plan = data_plan();
    let mut out = sql(plan);
    for w in &plan.worksheets {
        if w.query.is_some() {
            let _ = writeln!(out, "-- {}\n{}", w.name, dax(plan, &w.name));
        }
    }
    insta::assert_snapshot!("functions_dates", out);
}
