#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The offline half of the cross-engine check (`tests/xengine/mod.rs`): every case plans, and
//! what each emitter writes for it is pinned. The live half, which evaluates both forms in
//! Fabric and compares them, is `crates/pipeline/tests/cross_engine.rs`.

mod xengine;

use std::fmt::Write as _;
use std::sync::OnceLock;

use rfm_plan::{Deviation, PlanOptions, Planning};

fn planning() -> &'static Planning {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    PLANNING.get_or_init(xengine::planning)
}

#[test]
fn every_case_plans() {
    let plan = &planning().plan;
    let blocked: Vec<String> = plan
        .worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
            format!("{}: {}", w.name, constructs.join(", "))
        })
        .collect();
    assert!(blocked.is_empty(), "blocked cases:\n{}", blocked.join("\n"));
    assert_eq!(plan.worksheets.len(), xengine::all_cases().len());
}

#[test]
fn every_case_has_recorded_values() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cross_engine_expected.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let record: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, serde_json::Value>,
    > = serde_json::from_str(&text).unwrap();
    for case in &xengine::all_cases() {
        let values = record
            .get(case.key)
            .unwrap_or_else(|| panic!("{} has no recorded values", case.key));
        assert_eq!(values.len(), case.rows(), "{}", case.key);
    }
    assert_eq!(record.len(), xengine::all_cases().len());
}

#[test]
fn the_emitted_forms_are_stable() {
    let plan = &planning().plan;
    let mut out = String::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    for case in &xengine::all_cases() {
        let ws = plan.worksheets.iter().find(|w| w.name == case.key).unwrap();
        if let Some(query) = &ws.query {
            let _ = writeln!(
                out,
                "-- {}\n{}",
                case.key,
                rfm_plan::dax::query(query).unwrap()
            );
        }
    }
    insta::assert_snapshot!("cross_engine", out);
}

/// A form an engine has no row for is one blocker, raised by the engine check; the emitter's
/// trial of the planned query refuses the same key and is not reported again.
#[test]
fn a_refused_form_is_reported_once() {
    let cases = [xengine::Case {
        measure: Some("UPPER(ATTR([S]))"),
        ..xengine::case("upper_text", "UPPER([S])", "string")
    }];
    let planning = xengine::planning_of(&cases, &PlanOptions::default());
    let ws = planning.plan.worksheets.first().unwrap();
    let constructs: Vec<&str> = ws.blockers.iter().map(|b| b.construct.as_str()).collect();
    assert_eq!(constructs, ["dax:UPPER"]);
}

/// Rule L-X: an EXCLUDE expression inside a larger expression under an aggregate plans as an
/// expression of EXCLUDE values alone under AVG, MIN, MAX or ATTR, taken once per mark, or as a
/// factor or divisor of a row value under SUM or AVG, the aggregate of the row value times or
/// over the EXCLUDE value. Any other place refuses as `lodInExpression:exclude`, SUM of EXCLUDE
/// values alone included: once per mark or once per row is not established.
#[test]
fn an_exclude_inside_an_aggregated_expression_follows_rule_lx() {
    let fixed = "{FIXED [G] : SUM([X])}";
    let cases = [
        xengine::grouped(
            "lx_divisor",
            fixed,
            "SUM([X] / {EXCLUDE [G] : SUM([X])})",
            "real",
        ),
        xengine::grouped(
            "lx_factor",
            fixed,
            "AVG(-({EXCLUDE [G] : SUM([X])} * [X]))",
            "real",
        ),
        xengine::grouped(
            "lx_alone",
            fixed,
            "SUM({EXCLUDE [G] : SUM([X])} * 2)",
            "real",
        ),
        xengine::grouped(
            "lx_alone_avg",
            fixed,
            "AVG({EXCLUDE [G] : SUM([X])} * 2)",
            "real",
        ),
        xengine::grouped(
            "lx_min",
            fixed,
            "MIN([X] * {EXCLUDE [G] : SUM([X])})",
            "real",
        ),
        xengine::grouped(
            "lx_count",
            fixed,
            "COUNT({EXCLUDE [G] : SUM([X])} * 2)",
            "integer",
        ),
        xengine::grouped(
            "lx_sum",
            fixed,
            "SUM([X] + {EXCLUDE [G] : SUM([X])})",
            "real",
        ),
    ];
    let planning = xengine::planning_of(&cases, &PlanOptions::default());
    let mut out = String::new();
    for ws in &planning.plan.worksheets {
        let constructs: Vec<&str> = ws.blockers.iter().map(|b| b.construct.as_str()).collect();
        let planned = ["lx_divisor", "lx_factor", "lx_alone_avg"].contains(&ws.name.as_str());
        if planned {
            assert!(constructs.is_empty(), "{}: {constructs:?}", ws.name);
        } else {
            assert_eq!(constructs, ["lodInExpression:exclude"], "{}", ws.name);
        }
        if let Some(query) = &ws.query {
            let _ = writeln!(
                out,
                "-- {}\n{}",
                ws.name,
                rfm_plan::dax::query(query).unwrap()
            );
        }
    }
    insta::assert_snapshot!("lx_forms", out);

    // The deliberate violation sums the per-mark value over the mark's rows: the form under SUM
    // changes, and those under AVG do not.
    let options = PlanOptions {
        deviation: rfm_plan::Deviation::from_name("exclude-summed-per-row"),
        ..PlanOptions::default()
    };
    assert!(options.deviation.is_some());
    let texts = |p: &rfm_plan::Planning| -> Vec<(String, Option<String>)> {
        p.plan
            .worksheets
            .iter()
            .map(|ws| {
                let text = ws.query.as_ref().map(|q| rfm_plan::dax::query(q).unwrap());
                (ws.name.clone(), text)
            })
            .collect()
    };
    let deviated = xengine::planning_of(&cases, &options);
    for ((name, plain), (_, deviated)) in texts(&planning).into_iter().zip(texts(&deviated)) {
        if plain.is_some() {
            assert_eq!(plain != deviated, name == "lx_divisor", "{name}");
        }
    }
}

/// STR of a real plans only when ROUND gives it 0 or 1 decimal places or it is whole by
/// construction: whether Tableau keeps trailing zeros past the first, and how it writes a
/// fractional real, are not observed. A real column without the staged copy's statistics, or a
/// product with a fractional literal, is not whole by construction (`tests/str_text.rs` plans a
/// column by its statistics).
#[test]
fn str_of_a_real_blocks_unless_rounded_to_0_or_1_digits_or_whole() {
    let cases = [
        xengine::case("str_real", "STR([X])", "string"),
        xengine::case("str_fraction", "STR(INT([X] / 2.5) * 2.5)", "string"),
        xengine::case("str_column_sum", "STR([X] + 1)", "string"),
        xengine::case("str_round_2", "STR(ROUND([X], 2))", "string"),
        xengine::case("str_round_minus_1", "STR(ROUND([X], -1))", "string"),
    ];
    let planning = xengine::planning_of(&cases, &PlanOptions::default());
    let found: Vec<Vec<&str>> = planning
        .plan
        .worksheets
        .iter()
        .map(|w| {
            let mut constructs: Vec<&str> =
                w.blockers.iter().map(|b| b.construct.as_str()).collect();
            constructs.dedup();
            constructs
        })
        .collect();
    let rounded = "function:STR(a real rounded to 0 or 1 digits)";
    let str = vec!["function:STR(real)"];
    assert_eq!(
        found,
        [str.clone(), str.clone(), str, vec![rounded], vec![rounded]]
    );
}

/// STR of a real that is whole by a real parameter's value plans in the saved state alone:
/// another value may be fractional, which no form writes as Tableau does. A fractional saved
/// value blocks.
#[test]
fn str_of_a_real_whole_by_a_parameter_serves_the_saved_state_alone() {
    let cases = [xengine::case(
        "str_bin",
        "STR(INT([X] / [Parameters].[Parameter 1]) * [Parameters].[Parameter 1])",
        "string",
    )];
    let planned = |value: &str| {
        let parameters = format!(
            "<datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>\
             <column caption='Bin' datatype='real' name='[Parameter 1]' \
             param-domain-type='any' role='measure' type='quantitative' value='{value}'>\
             <calculation class='tableau' formula='{value}' /></column></datasource>"
        );
        let xml = xengine::workbook_xml_of(&cases).replacen(
            "<datasources>",
            &format!("<datasources>{parameters}"),
            1,
        );
        xengine::planning_of_xml(&xml, &PlanOptions::default())
    };
    let whole = planned("5.0");
    assert!(!whole.plan.worksheets.is_empty());
    for w in &whole.plan.worksheets {
        assert!(w.query.is_some(), "{}: {:?}", w.name, w.blockers);
        let module = w.module.as_ref().unwrap();
        assert_eq!(
            module.status,
            rfm_ir::plan::ModuleStatus::Partial,
            "{}",
            w.name
        );
        let served = module
            .variants
            .iter()
            .filter(|v| matches!(v, rfm_ir::plan::QueryVariant::Served { .. }))
            .count();
        assert_eq!(served, 1, "{}", w.name);
    }
    for w in &planned("2.5").plan.worksheets {
        let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
        assert!(
            constructs.contains(&"function:STR(real)"),
            "{}: {constructs:?}",
            w.name
        );
    }
}

/// The remainder of a real plans only when the real is whole by construction: how Tableau treats
/// a fractional dividend is not observed, and `ROUND(x, 2) * 100` need not be whole in binary.
#[test]
fn the_remainder_of_a_real_blocks_unless_whole_by_construction() {
    let cases = [
        xengine::case("remainder_real", "[X] % 3", "integer"),
        xengine::case("remainder_round_1", "(10 * ROUND([X], 1)) % 10", "integer"),
        xengine::case(
            "remainder_round_1_by_100",
            "(ROUND([X], 1) * 100) % 10",
            "integer",
        ),
        xengine::case("remainder_round_2", "(ROUND([X], 2) * 100) % 10", "integer"),
    ];
    let planning = xengine::planning_of(&cases, &PlanOptions::default());
    let found: Vec<Vec<&str>> = planning
        .plan
        .worksheets
        .iter()
        .map(|w| {
            let mut constructs: Vec<&str> =
                w.blockers.iter().map(|b| b.construct.as_str()).collect();
            constructs.dedup();
            constructs
        })
        .collect();
    let real = vec!["operator:%"];
    assert_eq!(found, [real.clone(), vec![], real.clone(), real]);
}

/// The aggregates of two arguments block by name what the planner cannot reproduce: a fraction
/// that is not a constant in [0, 1], an argument that is not a number, an argument that is a
/// level-of-detail value, and an aggregate of two arguments used as a row value.
#[test]
fn the_aggregates_of_two_arguments_block_by_name() {
    let misuse = |key, measure| xengine::Case {
        measure: Some(measure),
        ..xengine::grouped(key, "{FIXED [G] : SUM([X])}", "", "real")
    };
    let cases = [
        misuse("fraction_aggregate", "PERCENTILE([X], AVG([Y]))"),
        misuse("fraction_above_one", "PERCENTILE([X], 1.5)"),
        misuse("fraction_column", "PERCENTILE([X], [Y])"),
        misuse("percentile_text", "PERCENTILE([S], 0.5)"),
        misuse("covar_text", "COVAR([X], [S])"),
        misuse("corr_of_lod", "CORR({FIXED [G] : SUM([X])}, [Y])"),
        misuse(
            "percentile_of_lod",
            "PERCENTILE({FIXED [G] : SUM([X])}, 0.5)",
        ),
        misuse("covarp_in_row", "SUM([X] * COVARP([X], [Y]))"),
    ];
    let planning = xengine::planning_of(&cases, &PlanOptions::default());
    let found: Vec<String> = planning
        .plan
        .worksheets
        .iter()
        .map(|w| {
            let constructs: Vec<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
            format!("{}: {}", w.name, constructs.join(", "))
        })
        .collect();
    insta::assert_snapshot!("two_argument_misuse", found.join("\n"));
}

/// The deliberate violation of the boolean order swaps MIN and MAX of a boolean, in the
/// Spark window and in the DAX measure alike, and leaves other aggregates alone.
#[test]
fn the_boolean_order_deviation_reverses_min_and_max_of_a_boolean() {
    let cases = [
        xengine::grouped("group_max", "{FIXED [G] : MAX([B])}", "MAX([B])", "boolean"),
        xengine::grouped(
            "group_max_number",
            "{FIXED [G] : MAX([X])}",
            "MAX([X])",
            "real",
        ),
    ];
    let reversed = xengine::planning_of(
        &cases,
        &PlanOptions {
            deviation: Some(Deviation::BooleanOrderReversed),
            ..PlanOptions::default()
        },
    );
    let plan = &reversed.plan;
    let sql: String = plan
        .designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .map(|t| t.sql)
        .collect();
    assert!(sql.contains("min(`b`) OVER (PARTITION BY `g`) AS BOOLEAN) AS `group_max_spark`"));
    assert!(sql.contains("max(`x`) OVER (PARTITION BY `g`)"));
    let query = |key: &str| {
        let ws = plan.worksheets.iter().find(|w| w.name == key).unwrap();
        rfm_plan::dax::query(ws.query.as_ref().unwrap()).unwrap()
    };
    assert!(query("group_max").contains("MINX(VALUES('Cases'[B])"));
    assert!(query("group_max_number").contains("MAX('Cases'[X])"));
}

/// Days from 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `DATEADD('month', k, d)`: the day is kept, or the month's last day when the month is shorter.
fn add_months((y, m, d): (i64, i64, i64), k: i64) -> (i64, i64, i64) {
    let index = y * 12 + (m - 1) + k;
    let (y, m) = (index.div_euclid(12), index.rem_euclid(12) + 1);
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    let last = days(ny, nm, 1) - days(y, m, 1);
    (y, m, d.min(last))
}

/// The fiscal rule of `docs/architecture.md` ("Dates and time"), in plain arithmetic: the value
/// of a fiscal case at a date, as the record writes it.
fn fiscal_reference(part: &str, start: i64, date: (i64, i64, i64)) -> serde_json::Value {
    let (y, m, _) = date;
    let back_year = (m - start).rem_euclid(12);
    let year_start = add_months((y, m, 1), -back_year);
    let iso = |(y, m, d): (i64, i64, i64)| format!("{y:04}-{m:02}-{d:02}T00:00:00");
    // Weeks begin on Sunday: the latest Sunday on or before the day.
    let week_start = |(y, m, d): (i64, i64, i64)| {
        let n = days(y, m, d);
        n - (n + 4).rem_euclid(7)
    };
    match part {
        "year" => (y + i64::from(m >= start)).into(),
        "quarter" => (back_year / 3 + 1).into(),
        "week" => ((week_start(date) - week_start(year_start)) / 7 + 1).into(),
        "trunc_year" => iso(year_start).into(),
        "trunc_quarter" => iso(add_months((y, m, 1), -(m - start).rem_euclid(3))).into(),
        _ => unreachable!("{part}"),
    }
}

/// A date of the input rows, `DATE'2024-02-29'` or `TIMESTAMP'2024-02-29 23:59:59'`.
fn input_date(literal: &str) -> Option<(i64, i64, i64)> {
    let text = literal.split('\'').nth(1)?;
    let mut parts = text
        .get(..10)?
        .split('-')
        .map(|p| p.parse::<i64>().unwrap());
    Some((parts.next()?, parts.next()?, parts.next()?))
}

/// The fiscal cases' recorded values, which both engines produced, are the documented rule:
/// the year the fiscal year ends in, quarter 1 from the start month, week 1 holding the fiscal
/// year's first day, and the truncations to the first day of the fiscal year and quarter.
#[test]
fn the_fiscal_cases_follow_the_rule() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cross_engine_expected.json");
    let record: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, serde_json::Value>,
    > = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut checked = 0;
    for case in xengine::FISCAL_CASES.iter().flatten() {
        let Some(rest) = case.key.strip_prefix(&format!("fy{}_", case.fiscal)) else {
            continue;
        };
        let (column, part, shift) = match rest.strip_prefix("t_") {
            Some(part) => (3, part, 0),
            None => (1, rest, i64::from(case.fiscal) - 1),
        };
        if !matches!(
            part,
            "year" | "quarter" | "week" | "trunc_year" | "trunc_quarter"
        ) {
            continue;
        }
        let values = record.get(case.key).unwrap();
        for (i, row) in xengine::ROWS.iter().enumerate() {
            let want = input_date(row[column]).map_or(serde_json::Value::Null, |d| {
                fiscal_reference(part, i64::from(case.fiscal), add_months(d, shift))
            });
            let got = &values[&(i + 1).to_string()];
            assert_eq!(got, &want, "{} Id {}", case.key, i + 1);
            checked += 1;
        }
    }
    assert_eq!(checked, (11 * 5 + 2 * 5) * xengine::ROWS.len());
}
/// The civil date of a count of days from 1970-01-01 (Howard Hinnant's algorithm).
fn civil(n: i64) -> (i64, i64, i64) {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The quarter of the ISO week-based year: weeks 1 to 13 are quarter 1, and so on.
fn iso_quarter(n: i64) -> i64 {
    let thursday = n - (n + 3).rem_euclid(7) + 3;
    let (year, _, _) = civil(thursday);
    let week = (thursday - days(year, 1, 1)) / 7 + 1;
    ((week - 1) / 13 + 1).min(4)
}

/// `MAKEDATE(y, m, d)`: January of `y`, plus `m - 1` months and `d - 1` days; null out of range.
fn make_date(y: i64, m: i64, d: i64) -> serde_json::Value {
    if !(1..=9999).contains(&y) || m.abs() > 120_000 || d.abs() > 3_660_000 {
        return serde_json::Value::Null;
    }
    let (y, m, _) = add_months((y, 1, 1), m - 1);
    let (y, m, d) = civil(days(y, m, 1) + d - 1);
    if (1..=9999).contains(&y) {
        format!("{y:04}-{m:02}-{d:02}T00:00:00").into()
    } else {
        serde_json::Value::Null
    }
}

/// `PROPER(s)`: lower case, then each character after one that is not a letter or a digit (or
/// at the start) in upper case.
fn proper(s: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for c in s.to_lowercase().chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        start = !c.is_alphanumeric();
    }
    out
}

/// `FINDNTH(s, sub, n)`: each search starts one character after the previous occurrence.
fn find_nth(s: &str, sub: &str, n: usize) -> i64 {
    let s: Vec<char> = s.chars().collect();
    let sub: Vec<char> = sub.chars().collect();
    let mut at = 0;
    for _ in 0..n {
        let Some(found) = (at..s.len()).find(|&i| s[i..].starts_with(&sub)) else {
            return 0;
        };
        at = found + 1;
    }
    i64::try_from(at).unwrap()
}

/// The text of a Spark string literal of the input rows, or `None` for `NULL`.
fn input_text(literal: &str) -> Option<String> {
    let inner = literal.strip_prefix('\'')?.strip_suffix('\'')?;
    Some(inner.to_owned())
}

/// An integer of the input rows, `7L`, or `None` for `NULL`.
fn input_integer(literal: &str) -> Option<i64> {
    (literal != "NULL").then(|| literal.trim_end_matches('L').parse().unwrap())
}

/// The library cases' recorded values, which both engines produced (or Spark alone, for the
/// functions with no DAX form), are the stated rules of the function table's rows ISOQUARTER,
/// MAKEDATE, MAKETIME, PROPER, FINDNTH, REGEXP_EXTRACT_NTH, of the regular
/// expression classes over text outside ASCII (ICU's Unicode classes), and of the forms of the
/// census: days added to a date with + and -, a date-time compared with a date, the day of the
/// year, INT of text, STR of a rounded real, the remainder of a whole real.
#[test]
fn the_library_cases_follow_the_rule() {
    use serde_json::Value;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cross_engine_expected.json");
    let record: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Value>> =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let parsed = |cases: &[(usize, &str)], id: usize| {
        cases
            .iter()
            .find(|(i, _)| *i == id)
            .map_or(Value::Null, |(_, v)| Value::from(*v))
    };
    let mut checked = 0;
    for (i, row) in xengine::ROWS.iter().enumerate() {
        let id = i + 1;
        let (d, s, u) = (input_date(row[1]), input_text(row[4]), input_text(row[5]));
        let (n, m) = (input_integer(row[8]), input_integer(row[9]));
        let (e, t) = (input_date(row[2]), input_time(row[3]));
        let iso = |(y, mo, dd): (i64, i64, i64)| format!("{y:04}-{mo:02}-{dd:02}T00:00:00");
        let plus = |date: Option<(i64, i64, i64)>, k: Option<i64>| {
            date.zip(k).map_or(Value::Null, |((y, mo, dd), k)| {
                iso(civil(days(y, mo, dd) + k)).into()
            })
        };
        let day_number = |(y, mo, dd): (i64, i64, i64)| days(y, mo, dd);
        let expected: [(&str, Value); 37] = [
            (
                "isoquarter",
                d.map_or(Value::Null, |(y, mo, dd)| {
                    iso_quarter(days(y, mo, dd)).into()
                }),
            ),
            (
                "datepart_isoquarter",
                m.map_or(Value::Null, |m| {
                    iso_quarter(days(2021, 1, 4) + 7 * (m + 10)).into()
                }),
            ),
            (
                "makedate",
                m.zip(n)
                    .map_or(Value::Null, |(m, n)| make_date(2020, m + 2, n + 25)),
            ),
            (
                "makedate_leap",
                n.map_or(Value::Null, |n| make_date(n + 2000, 2, 29)),
            ),
            (
                "makedate_last",
                m.map_or(Value::Null, |m| make_date(9999, m + 10, m + 29)),
            ),
            (
                "maketime",
                m.zip(n).map_or(Value::Null, |(m, n)| {
                    if n.abs() > 1_000_000 {
                        return Value::Null;
                    }
                    ((m + 12) * 3600 + n * 60 + 30).into()
                }),
            ),
            (
                "proper",
                s.as_deref().map_or(Value::Null, |s| proper(s).into()),
            ),
            (
                "proper_marks",
                u.as_deref().map_or(Value::Null, |u| {
                    proper(&format!("o'neil 3rd-ßa éB_x {u}")).into()
                }),
            ),
            (
                "findnth",
                match (s.as_deref(), u.as_deref()) {
                    (_, Some("")) => unchecked(),
                    (Some(s), Some(u)) => find_nth(s, u, 2).into(),
                    _ => Value::Null,
                },
            ),
            (
                "findnth_overlap",
                match u.as_deref() {
                    Some("") => unchecked(),
                    Some(u) => find_nth("aaaa", &format!("{u}{u}"), 2).into(),
                    None => Value::Null,
                },
            ),
            (
                "regexp_extract_nth",
                s.as_deref().map_or(Value::Null, |s| {
                    let chars: Vec<char> = s.chars().collect();
                    chars
                        .iter()
                        .position(char::is_ascii_lowercase)
                        .map_or(Value::Null, |at| {
                            chars
                                .get(at + 1)
                                .filter(|c| c.is_ascii_lowercase())
                                .map_or_else(String::new, char::to_string)
                                .into()
                        })
                }),
            ),
            (
                "regexp_word",
                parsed(
                    &[
                        (1, "café"),
                        (2, "naïve"),
                        (3, "Ωmega"),
                        (4, "x٣y"),
                        (5, "ab"),
                        (6, "ﬁn"),
                    ],
                    id,
                ),
            ),
            (
                "regexp_digit",
                parsed(&[(1, "٣٤5"), (2, "１２"), (4, "७")], id),
            ),
            (
                "regexp_space",
                parsed(&[(1, "a_b"), (2, "a_b"), (3, "a_b"), (4, "a__b")], id),
            ),
            ("regexp_boundary", Value::from(i64::from(id != 1))),
            ("regexp_case", Value::from(i64::from(id != 3))),
            ("date_plus_days", plus(d, m)),
            ("date_minus_days", plus(d, m.map(|m| -m))),
            ("days_plus_date", plus(e, Some(7))),
            ("date_minus_literal", plus(d, Some(-7))),
            (
                "days_between",
                d.zip(e).map_or(Value::Null, |(d, e)| {
                    Value::from((day_number(e) - day_number(d)) as f64)
                }),
            ),
            (
                "compare_datetime_date",
                // A date is the date-time at its midnight: a date-time before E's midnight is
                // 'lt', at D's midnight 'eq'.
                match (t, e) {
                    (Some((date, seconds)), Some(e)) => {
                        let at = (day_number(date), seconds);
                        if at < (day_number(e), 0) {
                            Value::from("lt")
                        } else {
                            d.map_or(Value::Null, |d| {
                                Value::from(if at == (day_number(d), 0) { "eq" } else { "gt" })
                            })
                        }
                    }
                    _ => Value::from("null"),
                },
            ),
            (
                "dayofyear",
                d.map_or(Value::Null, |(y, mo, dd)| {
                    (days(y, mo, dd) - days(y, 1, 1) + 1).into()
                }),
            ),
            (
                "dayofyear_datetime",
                t.map_or(Value::Null, |((y, mo, dd), _)| {
                    (days(y, mo, dd) - days(y, 1, 1) + 1).into()
                }),
            ),
            (
                "datetime_plus_days",
                t.zip(m).map_or(Value::Null, |((date, seconds), m)| {
                    let (y, mo, dd) = civil(day_number(date) + m);
                    let (h, mi, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
                    format!("{y:04}-{mo:02}-{dd:02}T{h:02}:{mi:02}:{s:02}").into()
                }),
            ),
            (
                "int_text",
                // Truncated toward zero; null for an exponent, a separator, other text, the empty
                // string and a value outside 64 bits.
                match id {
                    1 | 2 => 12.into(),
                    3 => 2.into(),
                    4 => (-2).into(),
                    9 => 7.into(),
                    10 => 0.into(),
                    12 => 5.into(),
                    _ => Value::Null,
                },
            ),
            (
                "float_text",
                // A plain decimal numeral, spaces around it allowed; null otherwise.
                match id {
                    1 | 2 => 12.0.into(),
                    3 => 2.5.into(),
                    4 => (-2.5).into(),
                    9 => 7.0.into(),
                    10 => 0.5.into(),
                    11 => 1e20.into(),
                    12 => 5.0.into(),
                    _ => Value::Null,
                },
            ),
            // STR of a rounded real: exactly the digits' places, no grouping, and zero for a
            // negative value that rounds to zero; halves away from zero.
            (
                "str_round",
                parsed(
                    &[
                        (1, "3"),
                        (2, "-3"),
                        (3, "1"),
                        (4, "-1"),
                        (6, "1234567890124"),
                        (7, "1"),
                        (8, "-123"),
                        (9, "0"),
                        (10, "2"),
                        (11, "-2"),
                        (12, "2"),
                    ],
                    id,
                ),
            ),
            (
                "str_round_1",
                parsed(
                    &[
                        (1, "2.5"),
                        (2, "-2.5"),
                        (3, "0.5"),
                        (4, "-0.5"),
                        (6, "1234567890123.5"),
                        (7, "1.0"),
                        (8, "-123.5"),
                        (9, "0.0"),
                        (10, "1.5"),
                        (11, "-1.5"),
                        (12, "2.3"),
                    ],
                    id,
                ),
            ),
            (
                "str_round_small",
                parsed(
                    &[
                        (1, "0"),
                        (2, "0"),
                        (3, "0"),
                        (4, "0"),
                        (6, "123456789012"),
                        (7, "0"),
                        (8, "-12"),
                        (9, "0"),
                        (10, "0"),
                        (11, "0"),
                        (12, "0"),
                    ],
                    id,
                ),
            ),
            (
                "str_round_small_1",
                parsed(
                    &[
                        (1, "0.0"),
                        (2, "0.0"),
                        (3, "0.0"),
                        (4, "0.0"),
                        (6, "12345678901.2"),
                        (7, "0.0"),
                        (8, "-1.2"),
                        (9, "0.0"),
                        (10, "0.0"),
                        (11, "0.0"),
                        (12, "0.0"),
                    ],
                    id,
                ),
            ),
            // STR of a whole real: the integer it holds, with no point; a negated zero is "0".
            (
                "str_whole",
                parsed(
                    &[
                        (1, "0"),
                        (2, "0"),
                        (3, "0"),
                        (4, "0"),
                        (6, "1234567890120"),
                        (7, "0"),
                        (8, "-120"),
                        (9, "0"),
                        (10, "0"),
                        (11, "0"),
                        (12, "0"),
                    ],
                    id,
                ),
            ),
            (
                "str_whole_bin",
                parsed(
                    &[
                        (1, "4"),
                        (2, "4"),
                        (3, "4"),
                        (4, "4"),
                        (6, "1234567890124"),
                        (7, "4"),
                        (8, "-116"),
                        (9, "4"),
                        (10, "4"),
                        (11, "4"),
                        (12, "4"),
                    ],
                    id,
                ),
            ),
            (
                "str_whole_negated",
                parsed(
                    &[
                        (1, "0"),
                        (2, "0"),
                        (3, "0"),
                        (4, "0"),
                        (6, "-1234567890120"),
                        (7, "0"),
                        (8, "120"),
                        (9, "0"),
                        (10, "0"),
                        (11, "0"),
                        (12, "0"),
                    ],
                    id,
                ),
            ),
            // The remainder of a whole real: the sign of the dividend, null for a zero divisor.
            (
                "remainder_round",
                match id {
                    3 => 1.into(),
                    4 => (-1).into(),
                    6 => 4.into(),
                    1 | 2 | 10..=12 => 0.into(),
                    _ => Value::Null,
                },
            ),
            (
                "remainder_round_1",
                match id {
                    1 | 10 | 12 => 1.into(),
                    2 | 11 => (-1).into(),
                    3 => 2.into(),
                    4 => (-2).into(),
                    6 => 0.into(),
                    _ => Value::Null,
                },
            ),
            (
                "remainder_round_minus_1",
                match id {
                    5 => Value::Null,
                    6 => 5.into(),
                    8 => (-1).into(),
                    _ => 0.into(),
                },
            ),
        ];
        for (key, want) in expected {
            if want == unchecked() {
                continue;
            }
            let got = &record.get(key).unwrap()[&id.to_string()];
            assert_eq!(got, &want, "{key} Id {id}");
            checked += 1;
        }
    }
    // An empty substring (Id 2) is not stated for FINDNTH: two rows unchecked.
    assert_eq!(checked, 37 * xengine::ROWS.len() - 2);
}

/// The `DATEPARSE` cases' recorded values, which both engines produced, are what Hyper's
/// `tableau.dateparse` returns for the same text (`tests/fixtures/dateparse_hyper.json`, English
/// (United States)), but null where Hyper's year is outside 1900 to 9999: the row DATEPARSE of
/// the function table.
#[test]
fn the_dateparse_cases_read_as_hyper_does() {
    use serde_json::Value;
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let read = |name: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(fixtures.join(name)).unwrap()).unwrap()
    };
    let record = read("cross_engine_expected.json");
    let hyper = read("dateparse_hyper.json");
    let mut checked = 0;
    for case in xengine::CASES
        .iter()
        .filter(|c| c.formula.starts_with("DATEPARSE("))
    {
        let rest = &case.formula["DATEPARSE(".len()..];
        let quote = rest.chars().next().unwrap();
        let pattern = rest[1..].split(quote).next().unwrap();
        let readings = &hyper["locales"]["en_US"][pattern];
        let texts: std::collections::BTreeMap<usize, &str> = case
            .formula
            .split(" WHEN ")
            .skip(1)
            .map(|when| {
                let (id, text) = when.split_once(" THEN '").unwrap();
                (id.parse().unwrap(), text.split('\'').next().unwrap())
            })
            .collect();
        for id in 1..=xengine::ROWS.len() {
            let want = texts.get(&id).map_or(Value::Null, |text| {
                let reading = &readings[*text];
                assert!(
                    readings.get(*text).is_some(),
                    "{} Id {id}: {text:?} is not measured",
                    case.key
                );
                let v: Vec<i64> = reading.as_array().map_or_else(Vec::new, |v| {
                    v.iter().map(|x| x.as_i64().unwrap()).collect()
                });
                match v[..] {
                    [y, mo, d, h, mi, s] if (1900..=9999).contains(&y) => {
                        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}").into()
                    }
                    _ => Value::Null,
                }
            });
            assert_eq!(
                record[case.key][id.to_string()],
                want,
                "{} Id {id}",
                case.key
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 10 * xengine::ROWS.len());
}
/// A date-time of the input rows, `TIMESTAMP'2024-02-29 23:59:59'`: its date and the seconds
/// since its midnight, or `None` for `NULL`.
fn input_time(literal: &str) -> Option<((i64, i64, i64), i64)> {
    let date = input_date(literal)?;
    let text = literal.split('\'').nth(1)?;
    let mut parts = text
        .get(11..19)?
        .split(':')
        .map(|p| p.parse::<i64>().unwrap());
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    Some((date, h * 3600 + m * 60 + s))
}

/// The marker of a value the rule does not state.
fn unchecked() -> serde_json::Value {
    serde_json::Value::String("\u{0}unchecked".to_owned())
}
