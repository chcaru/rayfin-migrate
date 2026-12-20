//! The cross-engine check: the cases shared by the offline test (`tests/cross_engine.rs`, which
//! asserts what each emitter writes for them) and the live test
//! (`crates/pipeline/tests/cross_engine.rs`, which evaluates both forms in Fabric).
//!
//! Every case is one Tableau formula over the columns of a small synthetic input table whose
//! rows hit the functions' edges: nulls, empty strings, negative numbers, zero, month and year
//! boundaries, leap days, large values, mixed case, non-ASCII text, characters outside the Basic
//! Multilingual Plane, and booleans that are null. Each case appears twice
//! in a synthetic workbook: as a row-level calculation, which the planner makes a physical
//! column computed by Spark, and as the same formula over `MIN` of each input column, which
//! the planner makes a DAX measure. A worksheet per case shows both by `Id`; each `Id` has one
//! row, so the two must agree row by row. A grouped case shows its aggregate by `G` instead,
//! the Spark form computing it per group with `FIXED` (a window) and the DAX form as a measure
//! over the group's rows. Every name and value here is invented.

#![allow(dead_code, reason = "shared by two test crates, each using part of it")]

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_plan::{NameMap, PlanOptions, Planning};
use rfm_tableau::{Limits, extract, read};

/// The Delta table the live test writes the input rows to.
pub const INPUT_TABLE: &str = "pe_xengine_input";

/// The data source of the synthetic workbook.
pub const DATASOURCE: &str = "federated.xengine";

/// The model table's name: the data source caption.
pub const MODEL_TABLE: &str = "Cases";

/// The input columns: Tableau name, Tableau type, Spark type.
pub const COLUMNS: &[(&str, &str, &str)] = &[
    ("Id", "integer", "BIGINT"),
    ("D", "date", "DATE"),
    ("E", "date", "DATE"),
    ("T", "datetime", "TIMESTAMP"),
    ("S", "string", "STRING"),
    ("U", "string", "STRING"),
    ("X", "real", "DOUBLE"),
    ("Y", "real", "DOUBLE"),
    ("N", "integer", "BIGINT"),
    ("M", "integer", "BIGINT"),
    ("B", "boolean", "BOOLEAN"),
    ("G", "string", "STRING"),
];

/// The groups of `G`: each pairs two rows, so that `B` is all true, all false, mixed, true and
/// null, false and null, and all null.
pub const GROUPS: usize = 6;

/// The input rows as Spark SQL literals, one per column of [`COLUMNS`], `Id` ascending.
pub const ROWS: &[[&str; 12]] = &[
    [
        "1",
        "DATE'2024-02-29'",
        "DATE'2024-03-01'",
        "TIMESTAMP'2024-02-29 23:59:59'",
        "'Hello World'",
        "'o'",
        "2.5D",
        "2.0D",
        "7L",
        "3L",
        "TRUE",
        "'g1'",
    ],
    [
        "2",
        "DATE'2023-12-31'",
        "DATE'2024-01-01'",
        "TIMESTAMP'2023-12-31 00:00:00'",
        "''",
        "''",
        "-2.5D",
        "-2.0D",
        "-7L",
        "3L",
        "TRUE",
        "'g1'",
    ],
    [
        "3",
        "DATE'2024-01-01'",
        "DATE'2023-12-31'",
        "TIMESTAMP'2024-01-01 12:30:45'",
        "'abc'",
        "'ABC'",
        "0.5D",
        "0.0D",
        "7L",
        "-3L",
        "FALSE",
        "'g2'",
    ],
    [
        "4",
        "DATE'2021-01-03'",
        "DATE'2021-01-09'",
        "TIMESTAMP'2021-01-03 06:00:00'",
        "'  pad  '",
        "' '",
        "-0.5D",
        "3.0D",
        "-7L",
        "-3L",
        "FALSE",
        "'g2'",
    ],
    [
        "5",
        "NULL",
        "DATE'2024-06-15'",
        "NULL",
        "NULL",
        "'x'",
        "NULL",
        "1.0D",
        "NULL",
        "2L",
        "TRUE",
        "'g3'",
    ],
    [
        "6",
        "DATE'2020-12-31'",
        "DATE'2021-01-01'",
        "TIMESTAMP'2020-12-31 18:00:00'",
        "'Ünïcödé straße'",
        "'ß'",
        "1234567890123.5D",
        "7.0D",
        "0L",
        "5L",
        "FALSE",
        "'g3'",
    ],
    [
        "7",
        "DATE'2024-12-30'",
        "DATE'2025-01-05'",
        "TIMESTAMP'2024-12-30 00:00:01'",
        "'a,b,,c'",
        "','",
        "1.005D",
        "0.1D",
        "2147483647L",
        "0L",
        "TRUE",
        "'g4'",
    ],
    [
        "8",
        "DATE'2019-07-04'",
        "DATE'2019-07-04'",
        "TIMESTAMP'2019-07-04 12:00:00'",
        "'MiXeD'",
        "'mixed'",
        "-123.456D",
        "-1.5D",
        "0L",
        "0L",
        "NULL",
        "'g4'",
    ],
    [
        "9",
        "DATE'2000-02-29'",
        "DATE'1999-12-31'",
        "TIMESTAMP'2000-02-29 00:00:00'",
        "'x'",
        "NULL",
        "0.0D",
        "NULL",
        "1L",
        "NULL",
        "FALSE",
        "'g5'",
    ],
    [
        "10",
        "DATE'2023-01-01'",
        "DATE'2023-01-07'",
        "TIMESTAMP'2023-01-31 08:15:00'",
        "'ends '",
        "'E'",
        "1.5D",
        "4.0D",
        "-1L",
        "2L",
        "NULL",
        "'g5'",
    ],
    [
        "11",
        "DATE'2023-01-31'",
        "DATE'2023-03-31'",
        "TIMESTAMP'2023-03-31 23:00:00'",
        "'a'",
        "'a'",
        "-1.5D",
        "0.5D",
        "10L",
        "-2L",
        "NULL",
        "'g6'",
    ],
    [
        "12",
        "DATE'2016-02-29'",
        "DATE'2016-03-01'",
        "TIMESTAMP'2016-02-29 10:00:00'",
        "'😀a😀bc'",
        "'b'",
        "2.25D",
        "1.5D",
        "3L",
        "2L",
        "NULL",
        "'g6'",
    ],
];

/// One case: a key (the worksheet's name), a Tableau formula over the input columns, and the
/// Tableau type of its result.
#[derive(Debug, Clone, Copy)]
pub struct Case {
    /// The case's name.
    pub key: &'static str,
    /// The formula, over the input columns: the Spark form.
    pub formula: &'static str,
    /// The result's Tableau type.
    pub datatype: &'static str,
    /// The measure's formula, the DAX form, when it is not [`measure_formula`] of `formula`.
    pub measure: Option<&'static str>,
    /// The input column the worksheet shows the case by: `Id` (one row each) or `G` (two).
    pub by: &'static str,
    /// The first month of the fiscal year of the case's data source, 1 for the calendar year:
    /// a case with another start is planned over a data source of its own (see
    /// [`datasource`]).
    pub fiscal: u8,
}

impl Case {
    /// The formula of the measure: the DAX form.
    #[must_use]
    pub fn dax_formula(&self) -> String {
        self.measure
            .map_or_else(|| measure_formula(self.formula), str::to_owned)
    }

    /// The number of rows the case's worksheet shows.
    #[must_use]
    pub const fn rows(&self) -> usize {
        if matches!(self.by.as_bytes(), b"G") {
            GROUPS
        } else {
            ROWS.len()
        }
    }
}

/// A case shown by `Id`, its DAX form [`measure_formula`] of its formula.
pub const fn case(key: &'static str, formula: &'static str, datatype: &'static str) -> Case {
    Case {
        key,
        formula,
        datatype,
        measure: None,
        by: "Id",
        fiscal: 1,
    }
}

/// A case shown by `Id` over a data source whose fiscal year starts in month `fiscal`.
pub const fn fiscal(
    fiscal: u8,
    key: &'static str,
    formula: &'static str,
    datatype: &'static str,
) -> Case {
    Case {
        fiscal,
        ..case(key, formula, datatype)
    }
}

/// The cases of one fiscal year start `$s` (2 to 12): the year, quarter and week parts and the
/// year and quarter truncations of `[D]` moved `$s - 1` months later, so that the rows on 31
/// December and 1 January of the input fall on the last day of the month before `$s` and the
/// first day of `$s`, and the leap days on the last days of February moved alike.
macro_rules! fiscal_start {
    ($s:literal, $shift:literal) => {
        [
            fiscal(
                $s,
                concat!("fy", $s, "_year"),
                concat!("DATEPART('year', DATEADD('month', ", $shift, ", [D]))"),
                "integer",
            ),
            fiscal(
                $s,
                concat!("fy", $s, "_quarter"),
                concat!("DATEPART('quarter', DATEADD('month', ", $shift, ", [D]))"),
                "integer",
            ),
            fiscal(
                $s,
                concat!("fy", $s, "_week"),
                concat!("DATEPART('week', DATEADD('month', ", $shift, ", [D]))"),
                "integer",
            ),
            fiscal(
                $s,
                concat!("fy", $s, "_trunc_year"),
                concat!("DATETRUNC('year', DATEADD('month', ", $shift, ", [D]))"),
                "date",
            ),
            fiscal(
                $s,
                concat!("fy", $s, "_trunc_quarter"),
                concat!("DATETRUNC('quarter', DATEADD('month', ", $shift, ", [D]))"),
                "date",
            ),
        ]
    };
}

/// The fiscal cases: every start month from February to December, and, with an April and an
/// October start, the date-time `[T]` and the parts that are not fiscal.
pub const FISCAL_CASES: &[[Case; 5]] = &[
    fiscal_start!(2, 1),
    fiscal_start!(3, 2),
    fiscal_start!(4, 3),
    fiscal_start!(5, 4),
    fiscal_start!(6, 5),
    fiscal_start!(7, 6),
    fiscal_start!(8, 7),
    fiscal_start!(9, 8),
    fiscal_start!(10, 9),
    fiscal_start!(11, 10),
    fiscal_start!(12, 11),
    [
        fiscal(4, "fy4_t_year", "DATEPART('year', [T])", "integer"),
        fiscal(4, "fy4_t_quarter", "DATEPART('quarter', [T])", "integer"),
        fiscal(4, "fy4_t_week", "DATEPART('week', [T])", "integer"),
        fiscal(4, "fy4_t_trunc_year", "DATETRUNC('year', [T])", "datetime"),
        fiscal(
            4,
            "fy4_t_trunc_quarter",
            "DATETRUNC('quarter', [T])",
            "datetime",
        ),
    ],
    [
        fiscal(10, "fy10_t_year", "DATEPART('year', [T])", "integer"),
        fiscal(10, "fy10_t_quarter", "DATEPART('quarter', [T])", "integer"),
        fiscal(10, "fy10_t_week", "DATEPART('week', [T])", "integer"),
        fiscal(
            10,
            "fy10_t_trunc_year",
            "DATETRUNC('year', [T])",
            "datetime",
        ),
        fiscal(
            10,
            "fy10_t_trunc_quarter",
            "DATETRUNC('quarter', [T])",
            "datetime",
        ),
    ],
    // Not fiscal: the month, the month and week truncations, the weekday.
    [
        fiscal(4, "fy4_month", "MONTH([D])", "integer"),
        fiscal(4, "fy4_trunc_month", "DATETRUNC('month', [D])", "date"),
        fiscal(4, "fy4_trunc_week", "DATETRUNC('week', [D])", "date"),
        fiscal(4, "fy4_weekday", "DATEPART('weekday', [D])", "integer"),
        fiscal(4, "fy4_day", "DAY([D])", "integer"),
    ],
];

/// The name of the data source of a fiscal year start: [`DATASOURCE`] for the calendar year.
#[must_use]
pub fn datasource(fiscal: u8) -> String {
    if fiscal == 1 {
        DATASOURCE.to_owned()
    } else {
        format!("{DATASOURCE}_fy{fiscal:02}")
    }
}

/// The caption of the data source of a fiscal year start: the model table's name.
#[must_use]
pub fn model_table(fiscal: u8) -> String {
    if fiscal == 1 {
        MODEL_TABLE.to_owned()
    } else {
        format!("{MODEL_TABLE} FY{fiscal:02}")
    }
}

/// The Delta table a data source of a fiscal year start reads: [`INPUT_TABLE`] for the
/// calendar year, a copy of it otherwise (a model table per data source is derived from its
/// input table's name, so two data sources cannot share one).
#[must_use]
pub fn input_table(fiscal: u8) -> String {
    if fiscal == 1 {
        INPUT_TABLE.to_owned()
    } else {
        format!("{INPUT_TABLE}_fy{fiscal:02}")
    }
}

/// Every case: [`CASES`] and [`FISCAL_CASES`].
#[must_use]
pub fn all_cases() -> Vec<Case> {
    CASES
        .iter()
        .chain(FISCAL_CASES.iter().flatten())
        .copied()
        .collect()
}

/// A case over the groups of `G`: the Spark form computes the aggregate per group with a
/// `FIXED` expression, a window in the derive step; the DAX form is the aggregate as a measure.
pub const fn grouped(
    key: &'static str,
    formula: &'static str,
    measure: &'static str,
    datatype: &'static str,
) -> Case {
    Case {
        key,
        formula,
        datatype,
        measure: Some(measure),
        by: "G",
        fiscal: 1,
    }
}

/// The cases, by function family.
pub const CASES: &[Case] = &[
    // Numbers.
    case("abs_real", "ABS([X])", "real"),
    case("abs_int", "ABS([N])", "integer"),
    case("ceiling", "CEILING([X])", "integer"),
    case("floor", "FLOOR([X])", "integer"),
    case("round", "ROUND([X])", "real"),
    case("round_1", "ROUND([X], 1)", "real"),
    case("round_minus_1", "ROUND([X], -1)", "real"),
    case("sign", "SIGN([X])", "integer"),
    case("sqrt", "SQRT([Y])", "real"),
    case("square", "SQUARE([X])", "real"),
    case("power", "POWER([X], [Y])", "real"),
    case("exp", "EXP([Y])", "real"),
    case("ln", "LN([Y])", "real"),
    case("log", "LOG([Y])", "real"),
    case("log_2", "LOG([Y], 2)", "real"),
    case("div", "DIV([N], [M])", "integer"),
    case("pi", "PI() * [Y]", "real"),
    case("sin", "SIN([Y])", "real"),
    case("cos", "COS([Y])", "real"),
    case("tan", "TAN([Y])", "real"),
    case("cot", "COT([Y])", "real"),
    case("asin", "ASIN([Y])", "real"),
    case("acos", "ACOS([Y])", "real"),
    case("atan", "ATAN([Y])", "real"),
    case("atan2", "ATAN2([Y], [X])", "real"),
    case("degrees", "DEGREES([Y])", "real"),
    case("radians", "RADIANS([Y])", "real"),
    // Operators.
    case("remainder", "[N] % [M]", "integer"),
    case("remainder_round", "ROUND([X]) % [M]", "integer"),
    case("remainder_round_1", "(ROUND([X], 1) * 10) % [M]", "integer"),
    case("remainder_round_minus_1", "ROUND([X], -1) % 7", "integer"),
    case("divide_real", "[X] / [Y]", "real"),
    case("divide_int", "[N] / [M]", "real"),
    case("add", "[X] + [Y]", "real"),
    case("multiply_int", "[N] * [M]", "integer"),
    case("negate", "-[X]", "real"),
    // A boolean that can be null, shown through IIF and as itself.
    case("compare", "IIF([X] > [Y], 'T', 'F', 'N')", "string"),
    case("and", "IIF([X] > 0 AND [Y] > 0, 'T', 'F', 'N')", "string"),
    case("or", "IIF([X] > 0 OR [Y] > 0, 'T', 'F', 'N')", "string"),
    case("not", "IIF(NOT [X] > 0, 'T', 'F', 'N')", "string"),
    case(
        "not_and",
        "IIF(NOT ([X] > 0 AND [N] > 0), 'T', 'F', 'N')",
        "string",
    ),
    case("if_not", "IF NOT [X] > 0 THEN 'a' ELSE 'b' END", "string"),
    case("int_boolean", "INT([X] > [Y])", "integer"),
    // Booleans that can be null, as values: a measure holds Tableau's null.
    case("boolean", "[B]", "boolean"),
    case("boolean_compare", "[X] > [Y]", "boolean"),
    case("boolean_and", "[B] AND [X] > 0", "boolean"),
    case("boolean_or", "[B] OR [X] > 0", "boolean"),
    case("boolean_not", "NOT [B]", "boolean"),
    case("boolean_ifnull", "IFNULL([B], [X] > 0)", "boolean"),
    case("boolean_if", "IF [B] THEN 'T' ELSE 'F' END", "string"),
    // Aggregates of a boolean over groups: all true, all false, mixed, with nulls, all null.
    grouped("group_max", "{FIXED [G] : MAX([B])}", "MAX([B])", "boolean"),
    grouped("group_min", "{FIXED [G] : MIN([B])}", "MIN([B])", "boolean"),
    grouped(
        "group_attr",
        "IF {FIXED [G] : MIN([B])} = {FIXED [G] : MAX([B])} THEN {FIXED [G] : MIN([B])} END",
        "ATTR([B])",
        "boolean",
    ),
    grouped(
        "group_count",
        "{FIXED [G] : COUNT([B])}",
        "COUNT([B])",
        "integer",
    ),
    grouped(
        "group_if_max",
        "IF {FIXED [G] : MAX([B])} THEN {FIXED [G] : COUNT([Id])} END",
        "IF MAX([B]) THEN COUNT([Id]) END",
        "integer",
    ),
    grouped(
        "group_max_compare",
        "{FIXED [G] : MAX([X] > [Y])}",
        "MAX([X] > [Y])",
        "boolean",
    ),
    grouped(
        "group_sum_positive",
        "{FIXED [G] : SUM([X])} > 0",
        "SUM([X]) > 0",
        "boolean",
    ),
    // Distinct counts and medians per group: duplicates, a null beside a value, all null.
    grouped(
        "group_countd",
        "{FIXED [G] : COUNTD([M])}",
        "COUNTD([M])",
        "integer",
    ),
    grouped(
        "group_countd_boolean",
        "{FIXED [G] : COUNTD([B])}",
        "COUNTD([B])",
        "integer",
    ),
    grouped(
        "group_median",
        "{FIXED [G] : MEDIAN([X])}",
        "MEDIAN([X])",
        "real",
    ),
    grouped(
        "group_median_y",
        "{FIXED [G] : MEDIAN([Y])}",
        "MEDIAN([Y])",
        "real",
    ),
    // The condition takes every value of g1 away: a boolean computed by Spark, null on every row
    // of the group. (A group with no rows at all has no result row to compare; in DAX it reaches
    // the same blank code as these.)
    grouped(
        "group_max_where",
        "{FIXED [G] : MAX(IF [Id] > 2 THEN [B] END)}",
        "MAX(IF [Id] > 2 THEN [B] END)",
        "boolean",
    ),
    grouped(
        "group_min_where",
        "{FIXED [G] : MIN(IF [Id] > 2 THEN [B] END)}",
        "MIN(IF [Id] > 2 THEN [B] END)",
        "boolean",
    ),
    // An aggregate of a value under a condition on the clock (rule P6), the clock at 2025-01-01:
    // the condition removes row 7 (g4), so g4's values are row 8's alone. B is all true, all
    // false, mixed, null alone, false and null, all null; N has one value in g3 and g4.
    grouped(
        "clock_attr_boolean",
        "IF {FIXED [G] : MIN(IF [E] < #2025-01-01# THEN [B] END)} = {FIXED [G] : MAX(IF [E] < #2025-01-01# THEN [B] END)} THEN {FIXED [G] : MIN(IF [E] < #2025-01-01# THEN [B] END)} END",
        "ATTR(IF [E] < TODAY() THEN [B] END)",
        "boolean",
    ),
    grouped(
        "clock_min_boolean",
        "{FIXED [G] : MIN(IF [E] < #2025-01-01# THEN [B] END)}",
        "MIN(IF [E] < TODAY() THEN [B] END)",
        "boolean",
    ),
    grouped(
        "clock_max_boolean",
        "{FIXED [G] : MAX(IF [E] < #2025-01-01# THEN [B] END)}",
        "MAX(IF [E] < TODAY() THEN [B] END)",
        "boolean",
    ),
    grouped(
        "clock_attr_integer",
        "IF {FIXED [G] : MIN(IF [E] < #2025-01-01# THEN [N] END)} = {FIXED [G] : MAX(IF [E] < #2025-01-01# THEN [N] END)} THEN {FIXED [G] : MIN(IF [E] < #2025-01-01# THEN [N] END)} END",
        "ATTR(IF [E] < TODAY() THEN [N] END)",
        "integer",
    ),
    // Aggregates of two arguments over groups of two rows: M has ties (g1, g2, g4) and a group
    // with one value (g5); X and Y have groups with one pair (g3, g5) and a value of 1.2e12.
    grouped(
        "percentile_0",
        "{FIXED [G] : PERCENTILE([X], 0)}",
        "PERCENTILE([X], 0)",
        "real",
    ),
    grouped(
        "percentile_1",
        "{FIXED [G] : PERCENTILE([X], 1)}",
        "PERCENTILE([X], 1)",
        "real",
    ),
    grouped(
        "percentile_quarter",
        "{FIXED [G] : PERCENTILE([X], 0.25)}",
        "PERCENTILE([X], 0.25)",
        "real",
    ),
    grouped(
        "percentile_ties",
        "{FIXED [G] : PERCENTILE([M], 0.9)}",
        "PERCENTILE([M], 0.9)",
        "real",
    ),
    grouped(
        "percentile_where",
        "{FIXED [G] : PERCENTILE(IF [Id] > 2 THEN [X] END, 0.5)}",
        "PERCENTILE(IF [Id] > 2 THEN [X] END, 0.5)",
        "real",
    ),
    grouped(
        "corr",
        "{FIXED [G] : CORR([X], [Y])}",
        "CORR([X], [Y])",
        "real",
    ),
    grouped(
        "covar",
        "{FIXED [G] : COVAR([X], [Y])}",
        "COVAR([X], [Y])",
        "real",
    ),
    grouped(
        "covarp",
        "{FIXED [G] : COVARP([X], [N])}",
        "COVARP([X], [N])",
        "real",
    ),
    grouped(
        "corr_all",
        "{FIXED : CORR([X], [M])}",
        "MIN({EXCLUDE [G] : CORR([X], [M])})",
        "real",
    ),
    // Strings.
    case("left", "LEFT([S], 3)", "string"),
    case("left_by", "LEFT([S], [M])", "string"),
    case("right", "RIGHT([S], 3)", "string"),
    case("right_by", "RIGHT([S], [M])", "string"),
    case("mid_2", "MID([S], 2)", "string"),
    case("mid_2_3", "MID([S], 2, 3)", "string"),
    case("mid_by", "MID([S], [M], 2)", "string"),
    case("len", "LEN([S])", "integer"),
    case("replace", "REPLACE([S], [U], '-')", "string"),
    case("find", "FIND([S], [U])", "integer"),
    case("find_from", "FIND([S], [U], 3)", "integer"),
    case(
        "contains",
        "IIF(CONTAINS([S], [U]), 'T', 'F', 'N')",
        "string",
    ),
    case("ascii", "ASCII([S])", "integer"),
    case("space", "SPACE([M])", "string"),
    case("concat", "[S] + [U]", "string"),
    case("str_int", "STR([N])", "string"),
    case("str_round", "STR(ROUND([X]))", "string"),
    case("str_round_1", "STR(ROUND([X], 1))", "string"),
    case("str_round_small", "STR(ROUND([X] / 10, 0))", "string"),
    case("str_round_small_1", "STR(ROUND([X] / 100, 1))", "string"),
    case("str_whole", "STR(INT([X] / 5.0) * 5.0)", "string"),
    case(
        "str_whole_bin",
        "STR(INT([X] / 5.0) * 5.0 + 5.0 - 1)",
        "string",
    ),
    case(
        "str_whole_negated",
        "STR(-(INT([X] / 5.0) * 5.0))",
        "string",
    ),
    case("text_equal", "IIF([S] = [U], 'T', 'F', 'N')", "string"),
    // Logic.
    case("isnull", "ISNULL([X])", "boolean"),
    case("isnull_compare", "ISNULL([X] > [Y])", "boolean"),
    case("ifnull", "IFNULL([X], [Y])", "real"),
    case(
        "ifnull_boolean",
        "IIF(IFNULL([X] > 0, [Y] > 0), 'T', 'F', 'N')",
        "string",
    ),
    case("zn", "ZN([X])", "real"),
    case("iif", "IIF([X] > 0, 'positive', 'other')", "string"),
    case(
        "iif_unknown",
        "IIF([X] > 0, 'positive', 'other', 'unknown')",
        "string",
    ),
    case(
        "if_elseif",
        "IF [X] > 1 THEN 'big' ELSEIF [X] > 0 THEN 'small' ELSE 'other' END",
        "string",
    ),
    case(
        "case_text",
        "CASE [S] WHEN 'abc' THEN 1 WHEN '' THEN 2 ELSE 3 END",
        "integer",
    ),
    // Type conversions.
    case("int_real", "INT([X])", "integer"),
    case("float_int", "FLOAT([N])", "real"),
    case("date_of_datetime", "DATE([T])", "date"),
    case("datetime_of_date", "DATETIME([D])", "datetime"),
    // Dates.
    case("year", "YEAR([D])", "integer"),
    case("quarter", "QUARTER([D])", "integer"),
    case("month", "MONTH([D])", "integer"),
    case("day", "DAY([D])", "integer"),
    case("week", "WEEK([D])", "integer"),
    case("datepart_week", "DATEPART('week', [D])", "integer"),
    case(
        "datepart_week_monday",
        "DATEPART('week', [D], 'monday')",
        "integer",
    ),
    case("datepart_weekday", "DATEPART('weekday', [D])", "integer"),
    case("datepart_hour", "DATEPART('hour', [T])", "integer"),
    case("datepart_minute", "DATEPART('minute', [T])", "integer"),
    case("datepart_second", "DATEPART('second', [T])", "integer"),
    case("isoweek", "ISOWEEK([D])", "integer"),
    case("isoweekday", "ISOWEEKDAY([D])", "integer"),
    case("isoyear", "ISOYEAR([D])", "integer"),
    case("datename_month", "DATENAME('month', [D])", "string"),
    case("datename_weekday", "DATENAME('weekday', [D])", "string"),
    case("datename_year", "DATENAME('year', [D])", "string"),
    case("datetrunc_year", "DATETRUNC('year', [D])", "date"),
    case("datetrunc_quarter", "DATETRUNC('quarter', [D])", "date"),
    case("datetrunc_month", "DATETRUNC('month', [D])", "date"),
    case("datetrunc_week", "DATETRUNC('week', [D])", "date"),
    case("datetrunc_iso_week", "DATETRUNC('iso-week', [D])", "date"),
    case("dateadd_month", "DATEADD('month', 1, [D])", "date"),
    case("dateadd_year", "DATEADD('year', 1, [D])", "date"),
    case("dateadd_quarter", "DATEADD('quarter', 1, [D])", "date"),
    case("dateadd_week", "DATEADD('week', -1, [D])", "date"),
    case("dateadd_day_by", "DATEADD('day', [M], [D])", "date"),
    case("datediff_day", "DATEDIFF('day', [D], [E])", "integer"),
    case("datediff_week", "DATEDIFF('week', [D], [E])", "integer"),
    case(
        "datediff_week_monday",
        "DATEDIFF('week', [D], [E], 'monday')",
        "integer",
    ),
    case("datediff_month", "DATEDIFF('month', [D], [E])", "integer"),
    case(
        "datediff_quarter",
        "DATEDIFF('quarter', [D], [E])",
        "integer",
    ),
    case("datediff_year", "DATEDIFF('year', [D], [E])", "integer"),
    // Forms of the census of public workbooks: days added to a date with + and -, a date-time
    // compared with a date, the day of the year, text to an integer.
    case("date_plus_days", "[D] + [M]", "date"),
    case("date_minus_days", "[D] - [M]", "date"),
    case("days_plus_date", "7 + [E]", "date"),
    case("date_minus_literal", "[D] - 7", "date"),
    case("days_between", "[E] - [D]", "real"),
    case(
        "compare_datetime_date",
        "IIF([T] < [E], 'lt', IIF([T] = [D], 'eq', 'gt'), 'null')",
        "string",
    ),
    case("dayofyear", "DATEPART('dayofyear', [D])", "integer"),
    case(
        "dayofyear_datetime",
        "DATEPART('dayofyear', [T])",
        "integer",
    ),
    spark_only(
        "datetime_plus_days",
        "[T] + [M]",
        "MIN([Calc_datetime_plus_days_s])",
        "datetime",
    ),
    spark_only(
        "int_text",
        "INT(CASE [Id] WHEN 1 THEN '12' WHEN 2 THEN ' 12 ' WHEN 3 THEN '2.5' \
         WHEN 4 THEN '-2.5' WHEN 5 THEN '1e3' WHEN 6 THEN '1,234' WHEN 7 THEN 'abc' \
         WHEN 8 THEN '' WHEN 9 THEN '+7' WHEN 10 THEN '.5' \
         WHEN 11 THEN '99999999999999999999' WHEN 12 THEN '5.' END)",
        "MIN([Calc_int_text_s])",
        "integer",
    ),
    spark_only(
        "float_text",
        "FLOAT(CASE [Id] WHEN 1 THEN '12' WHEN 2 THEN ' 12 ' WHEN 3 THEN '2.5' \
         WHEN 4 THEN '-2.5' WHEN 5 THEN '1e3' WHEN 6 THEN '1,234' WHEN 7 THEN 'NaN' \
         WHEN 8 THEN '' WHEN 9 THEN '+7' WHEN 10 THEN '.5' \
         WHEN 11 THEN '99999999999999999999' WHEN 12 THEN '5.' END)",
        "MIN([Calc_float_text_s])",
        "real",
    ),
    // Dates built from parts and parsed from text.
    case("isoquarter", "ISOQUARTER([D])", "integer"),
    case(
        "datepart_isoquarter",
        "DATEPART('iso-quarter', DATEADD('week', [M] + 10, #2021-01-04#))",
        "integer",
    ),
    case("makedate", "MAKEDATE(2020, [M] + 2, [N] + 25)", "date"),
    case("makedate_leap", "MAKEDATE([N] + 2000, 2, 29)", "date"),
    case(
        "makedate_last",
        "MAKEDATE(9999, [M] + 10, [M] + 29)",
        "date",
    ),
    spark_only(
        "maketime",
        "DATEDIFF('second', #1899-01-01 00:00:00#, MAKETIME([M] + 12, [N], 30))",
        "MIN([Calc_maketime_s])",
        "integer",
    ),
    case(
        "dateparse",
        "DATEPARSE('yyyy-MM-dd', CASE [Id] WHEN 1 THEN '2020-02-29' WHEN 2 THEN '2021-02-29' \
         WHEN 3 THEN '2020-13-01' WHEN 4 THEN '2020-2-5' WHEN 5 THEN '2020-02-05 ' \
         WHEN 6 THEN '' WHEN 7 THEN '2020-02-00' WHEN 8 THEN '+2020-02-05' \
         WHEN 9 THEN '9999-12-31' WHEN 10 THEN '1900-03-01' WHEN 11 THEN '2020-12-31' END)",
        "datetime",
    ),
    case(
        "dateparse_time",
        "DATEPARSE('dd.MM.yyyy HH:mm:ss', CASE [Id] WHEN 1 THEN '29.02.2024 23:59:59' \
         WHEN 2 THEN '01.01.2021 24:00:00' WHEN 3 THEN '31.12.1999 00:00:00' \
         WHEN 4 THEN '31.12.1999 00:60:00' WHEN 5 THEN '31.04.2021 12:00:00' \
         WHEN 6 THEN '29.02.2100 00:00:00' WHEN 7 THEN '01.01.2000 00:00:60' END)",
        "datetime",
    ),
    case(
        "dateparse_literal",
        "DATEPARSE(\"yyyyMMdd'T'HHmm\", CASE [Id] WHEN 1 THEN '20200229T2359' \
         WHEN 2 THEN '20200229t2359' WHEN 3 THEN '20200229T235' WHEN 4 THEN '20200229T23590' END)",
        "datetime",
    ),
    // A year before 1900 is not a case: DAX's dates begin there (a stated deviation).
    case(
        "dateparse_year",
        "DATEPARSE('yyyy', CASE [Id] WHEN 1 THEN '2020' WHEN 2 THEN ' 2020' WHEN 3 THEN '20200' \
         WHEN 4 THEN '' WHEN 5 THEN '1900' WHEN 6 THEN '9999' WHEN 7 THEN '2O20' \
         WHEN 8 THEN '-202' WHEN 9 THEN '02020' END)",
        "datetime",
    ),
    case(
        "dateparse_quarter",
        "DATEPARSE('q/yyyy', CASE [Id] WHEN 1 THEN '3/2020' WHEN 2 THEN '0/2020' \
         WHEN 3 THEN '5/2020' WHEN 4 THEN '03/2020' WHEN 5 THEN '4/9999' WHEN 6 THEN '1/1900' \
         WHEN 7 THEN 'Q/2020' WHEN 8 THEN '2-2020' WHEN 9 THEN '' WHEN 10 THEN '2/2024' END)",
        "datetime",
    ),
    case(
        "dateparse_name",
        "DATEPARSE('MMM yyyy', CASE [Id] WHEN 1 THEN 'Sep 2020' WHEN 2 THEN 'sEp 2020' \
         WHEN 3 THEN 'Sept 2020' WHEN 4 THEN 'September 2020' WHEN 5 THEN 'September. 2020' \
         WHEN 6 THEN 'May. 2020' WHEN 7 THEN 'Mai 2020' WHEN 8 THEN ' Dec  9999 ' \
         WHEN 9 THEN 'Sep2020' WHEN 10 THEN 'Apr\u{130}l 2020' WHEN 11 THEN '\u{17f}ep 2020' \
         WHEN 12 THEN 'Sep 02020' END)",
        "datetime",
    ),
    case(
        "dateparse_quarter_name",
        "DATEPARSE('yyyy QQQ', CASE [Id] WHEN 1 THEN '2020 Q3' WHEN 2 THEN '2020 q3.' \
         WHEN 3 THEN '2020 3rd quarter' WHEN 4 THEN '2020 1ST QUARTER' \
         WHEN 5 THEN '2020 3rd  quarter' WHEN 6 THEN '2020 Q5' WHEN 7 THEN '2020 Q03' \
         WHEN 8 THEN '2020 3rd\u{a0}quarter' WHEN 9 THEN '2020Q3' WHEN 10 THEN '9999 Q4' \
         WHEN 11 THEN '2020 Q3..' WHEN 12 THEN '2020 4th quarter' END)",
        "datetime",
    ),
    case(
        "dateparse_clock",
        "DATEPARSE('hh:mm a', CASE [Id] WHEN 1 THEN '12:00 AM' WHEN 2 THEN '12:00 PM' \
         WHEN 3 THEN '12:30 am' WHEN 4 THEN '01:00 am' WHEN 5 THEN '11:59 Pm' \
         WHEN 6 THEN '00:30 AM' WHEN 7 THEN '13:00 PM' WHEN 8 THEN '08:30PM' \
         WHEN 9 THEN '8:5 PM' WHEN 10 THEN '08:30 a.m.' WHEN 11 THEN ' 1:00 am ' \
         WHEN 12 THEN '08:60 AM' END)",
        "datetime",
    ),
    case(
        "dateparse_run",
        "DATEPARSE('yyyyMMdd', CASE [Id] WHEN 1 THEN '20200205' WHEN 2 THEN '2020 0205' \
         WHEN 3 THEN '2020 02 5' WHEN 4 THEN '2020 02 5 ' WHEN 5 THEN '+2020+02+05' \
         WHEN 6 THEN '020200205' WHEN 7 THEN '20200230' WHEN 8 THEN '2020025' \
         WHEN 9 THEN '20202 05' WHEN 10 THEN '202002051' WHEN 11 THEN '-20200205' \
         WHEN 12 THEN '20201231' END)",
        "datetime",
    ),
    // Whitespace outside ASCII, and digits that are not ASCII.
    case(
        "dateparse_space",
        "DATEPARSE('yyyy-MM-dd', CASE [Id] WHEN 1 THEN '\u{a0}2020-02-05' \
         WHEN 2 THEN '2020-\u{3000}02-05' WHEN 3 THEN '2020-\u{200b}02-05' \
         WHEN 4 THEN '2020-02-05\u{202f}' WHEN 5 THEN '\u{2003}2020-02-05' \
         WHEN 6 THEN '\u{180e}2020-02-05' WHEN 7 THEN '2020-02-05\u{2028}' \
         WHEN 8 THEN '\u{662}\u{660}\u{662}\u{660}-02-05' WHEN 9 THEN '\u{feff}2020-02-05' \
         WHEN 10 THEN '\u{ff12}\u{ff10}\u{ff12}\u{ff10}-02-05' WHEN 11 THEN '2020-\u{1680}02-05' \
         WHEN 12 THEN '2020-02-05\u{205f}' END)",
        "datetime",
    ), // Text functions with no DAX form.
    spark_only("proper", "PROPER([S])", "ATTR([Calc_proper_s])", "string"),
    spark_only(
        "proper_marks",
        "PROPER(\"o'neil 3rd-ßa éB_x \" + [U])",
        "ATTR([Calc_proper_marks_s])",
        "string",
    ),
    spark_only(
        "findnth",
        "FINDNTH([S], [U], 2)",
        "MIN([Calc_findnth_s])",
        "integer",
    ),
    spark_only(
        "findnth_overlap",
        "FINDNTH('aaaa', [U] + [U], 2)",
        "MIN([Calc_findnth_overlap_s])",
        "integer",
    ),
    spark_only(
        "regexp_extract_nth",
        "REGEXP_EXTRACT_NTH([S], '([a-z])([a-z])?', 2)",
        "ATTR([Calc_regexp_extract_nth_s])",
        "string",
    ),
    // Regular expressions over text outside ASCII: ICU's classes are Unicode, Java's only with
    // the (?U) flag the Spark forms add.
    spark_only(
        "regexp_word",
        "REGEXP_EXTRACT(CASE [Id] WHEN 1 THEN 'café crème' WHEN 2 THEN 'naïve-x' \
         WHEN 3 THEN 'Ωmega 42' WHEN 4 THEN 'x٣y z' WHEN 5 THEN '-- ab' WHEN 6 THEN 'ﬁn' END, \
         '(\\w+)')",
        "ATTR([Calc_regexp_word_s])",
        "string",
    ),
    spark_only(
        "regexp_digit",
        "REGEXP_EXTRACT(CASE [Id] WHEN 1 THEN 'n° ٣٤5' WHEN 2 THEN '１２x' WHEN 3 THEN 'abc' \
         WHEN 4 THEN '७' END, '(\\d+)')",
        "ATTR([Calc_regexp_digit_s])",
        "string",
    ),
    spark_only(
        "regexp_space",
        "REGEXP_REPLACE(CASE [Id] WHEN 1 THEN 'a\u{a0}b' WHEN 2 THEN 'a\u{2003}b' \
         WHEN 3 THEN 'a\tb' WHEN 4 THEN 'a  b' END, '\\s', '_')",
        "ATTR([Calc_regexp_space_s])",
        "string",
    ),
    spark_only(
        "regexp_boundary",
        "IIF(REGEXP_MATCH(CASE [Id] WHEN 1 THEN 'café' WHEN 2 THEN 'x é' ELSE 'éa' END, \
         '\\bé'), 1, 0)",
        "MIN([Calc_regexp_boundary_s])",
        "integer",
    ),
    spark_only(
        "regexp_case",
        "IIF(REGEXP_MATCH(CASE [Id] WHEN 1 THEN 'ÉCOLE' WHEN 2 THEN 'école' \
         WHEN 3 THEN 'ecole' ELSE 'ÀB' END, '(?i)^(école|àb)$'), 1, 0)",
        "MIN([Calc_regexp_case_s])",
        "integer",
    ),
];

/// A case of a function with no DAX form: `measure` reads the Spark form's column, so the
/// record holds the Spark values for the reference test to check.
pub const fn spark_only(
    key: &'static str,
    formula: &'static str,
    measure: &'static str,
    datatype: &'static str,
) -> Case {
    Case {
        key,
        formula,
        datatype,
        measure: Some(measure),
        by: "Id",
        fiscal: 1,
    }
}

/// The caption of a case's row-level calculation: the Spark form.
#[must_use]
pub fn spark_caption(key: &str) -> String {
    format!("{key} spark")
}

/// The caption of a case's aggregate calculation: the DAX form.
#[must_use]
pub fn dax_caption(key: &str) -> String {
    format!("{key} dax")
}

/// The formula with every input column `[C]` replaced by `MIN([C])` (`ATTR([C])` for text,
/// whose `MIN` depends on collation): on a group of one row it has the row-level formula's
/// value, and the planner makes it a measure.
#[must_use]
pub fn measure_formula(formula: &str) -> String {
    let mut out = formula.to_owned();
    for (name, datatype, _) in COLUMNS {
        let aggregate = if *datatype == "string" { "ATTR" } else { "MIN" };
        out = out.replace(&format!("[{name}]"), &format!("{aggregate}([{name}])"));
    }
    out
}

/// The Spark SQL statement that writes the input rows.
#[must_use]
pub fn input_sql() -> String {
    let names: Vec<String> = COLUMNS
        .iter()
        .map(|(name, _, _)| format!("c_{}", name.to_ascii_lowercase()))
        .collect();
    let select: Vec<String> = COLUMNS
        .iter()
        .zip(&names)
        .map(|((name, _, spark), raw)| {
            format!("CAST({raw} AS {spark}) AS `{}`", name.to_ascii_lowercase())
        })
        .collect();
    let rows: Vec<String> = ROWS
        .iter()
        .map(|row| format!("({})", row.join(", ")))
        .collect();
    format!(
        "SELECT {} FROM VALUES {} AS v({})",
        select.join(", "),
        rows.join(", "),
        names.join(", ")
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The field type and the column-instance suffix of a result type.
fn kind(datatype: &str) -> (&'static str, &'static str) {
    match datatype {
        "string" | "boolean" => ("nominal", "nk"),
        "integer" | "real" => ("quantitative", "qk"),
        _ => ("ordinal", "ok"),
    }
}

fn calculation(name: &str, caption: &str, datatype: &str, role: &str, formula: &str) -> String {
    let (kind, _) = kind(datatype);
    let kind = if role == "dimension" && kind == "quantitative" {
        "ordinal"
    } else {
        kind
    };
    format!(
        "<column caption='{}' datatype='{datatype}' name='[{name}]' role='{role}' type='{kind}'>\
         <calculation class='tableau' formula='{}' /></column>",
        escape(caption),
        escape(formula)
    )
}

fn input_column(name: &str, datatype: &str) -> String {
    let kind = if datatype == "string" {
        "nominal"
    } else {
        "ordinal"
    };
    format!("<column datatype='{datatype}' name='[{name}]' role='dimension' type='{kind}' />")
}

fn worksheet(case: &Case) -> String {
    let (dax_kind, short) = kind(case.datatype);
    let (spark, dax) = (
        format!("Calc_{}_s", case.key),
        format!("Calc_{}_d", case.key),
    );
    let (spark_kind, spark_short) = if short == "nk" {
        ("nominal", "nk")
    } else {
        ("ordinal", "ok")
    };
    let (by_type, by_kind, by_short) = if case.by == "G" {
        ("string", "nominal", "nk")
    } else {
        ("integer", "ordinal", "ok")
    };
    let by = case.by;
    let id = input_column(by, by_type);
    let s = calculation(
        &spark,
        &spark_caption(case.key),
        case.datatype,
        "dimension",
        case.formula,
    );
    let d = calculation(
        &dax,
        &dax_caption(case.key),
        case.datatype,
        "measure",
        &case.dax_formula(),
    );
    let ds = datasource(case.fiscal);
    let caption = model_table(case.fiscal);
    format!(
        "<worksheet name='{key}'><table><view><datasources>\
         <datasource caption='{caption}' name='{ds}' /></datasources>\
         <datasource-dependencies datasource='{ds}'>{id}{s}{d}\
         <column-instance column='[{by}]' derivation='None' name='[none:{by}:{by_short}]' pivot='key' type='{by_kind}' />\
         <column-instance column='[{spark}]' derivation='None' name='[none:{spark}:{spark_short}]' pivot='key' type='{spark_kind}' />\
         <column-instance column='[{dax}]' derivation='User' name='[usr:{dax}:{short}]' pivot='key' type='{dax_kind}' />\
         </datasource-dependencies><aggregation value='true' /></view><style />\
         <panes><pane><view><breakdown value='auto' /></view><mark class='Text' />\
         <encodings><text column='[{ds}].[usr:{dax}:{short}]' /></encodings></pane></panes>\
         <rows>([{ds}].[none:{by}:{by_short}] / [{ds}].[none:{spark}:{spark_short}])</rows>\
         <cols /></table></worksheet>",
        key = case.key,
    )
}

/// The synthetic workbook: a data source over the input columns per fiscal year start, and per
/// case a worksheet with `Id` and the case's row-level calculation on rows and its aggregate
/// calculation as text.
#[must_use]
pub fn workbook_xml() -> String {
    workbook_xml_of(&all_cases())
}

/// [`workbook_xml`] with other cases.
#[must_use]
pub fn workbook_xml_of(cases: &[Case]) -> String {
    let mut starts: Vec<u8> = cases.iter().map(|c| c.fiscal).collect();
    starts.sort_unstable();
    starts.dedup();
    let datasources: String = starts
        .iter()
        .map(|&start| {
            let of_start: Vec<Case> = cases
                .iter()
                .filter(|c| c.fiscal == start)
                .copied()
                .collect();
            datasource_xml(start, &of_start)
        })
        .collect();
    let mut worksheets = String::new();
    let mut zones = String::new();
    let mut windows = String::new();
    for (i, case) in cases.iter().enumerate() {
        worksheets.push_str(&worksheet(case));
        let _ = write!(
            zones,
            "<zone h='1000' id='{}' name='{}' w='100000' x='0' y='{}' />",
            i + 2,
            case.key,
            i * 1000
        );
        let _ = write!(
            windows,
            "<window class='worksheet' hidden='true' name='{}' />",
            case.key
        );
    }
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>\n\
         <workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1'>\
         <datasources>{datasources}</datasources>\
         <worksheets>{worksheets}</worksheets>\
         <dashboards><dashboard name='Board'><style /><size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />\
         <zones><zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>{zones}</zone></zones>\
         </dashboard></dashboards>\
         <windows source-height='30'>{windows}<window class='dashboard' name='Board' /></windows>\
         </workbook>\n"
    )
}

/// The data source of one fiscal year start, with the calculations of its cases.
fn datasource_xml(start: u8, cases: &[Case]) -> String {
    const MONTHS: [&str; 12] = [
        "january",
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
    let mut columns = String::new();
    for (name, datatype, _) in COLUMNS {
        columns.push_str(&input_column(name, datatype));
    }
    for case in cases {
        columns.push_str(&calculation(
            &format!("Calc_{}_s", case.key),
            &spark_caption(case.key),
            case.datatype,
            "dimension",
            case.formula,
        ));
        columns.push_str(&calculation(
            &format!("Calc_{}_d", case.key),
            &dax_caption(case.key),
            case.datatype,
            "measure",
            &case.dax_formula(),
        ));
    }
    let mut records = String::new();
    for (name, datatype, _) in COLUMNS {
        let _ = write!(
            records,
            "<metadata-record class='column'><remote-name>{name}</remote-name>\
             <local-name>[{name}]</local-name><parent-name>[Extract]</parent-name>\
             <local-type>{datatype}</local-type></metadata-record>"
        );
    }
    let options = MONTHS
        .get(usize::from(start).saturating_sub(1))
        .filter(|_| start > 1)
        .map(|month| format!("<date-options fiscal-year-start='{month}' />"))
        .unwrap_or_default();
    let (ds, caption) = (datasource(start), model_table(start));
    format!(
        "<datasource caption='{caption}' inline='true' name='{ds}' version='18.1'>\
         <connection class='federated'><relation connection='db.xengine' name='{caption}' table='[dbo].[{caption}]' type='table' /></connection>\
         {columns}{options}\
         <extract count='-1' enabled='true' units='records'>\
         <connection class='hyper' dbname='Data/Extracts/xengine.hyper' schema='Extract' tablename='Extract'>\
         <relation name='Extract' table='[Extract].[Extract]' type='table' />\
         <metadata-records>{records}</metadata-records></connection></extract>\
         </datasource>"
    )
}

/// Plans the synthetic workbook, reading the input rows from [`INPUT_TABLE`].
///
/// # Panics
///
/// When the workbook cannot be read: a defect of this module.
#[must_use]
pub fn planning() -> Planning {
    planning_of(&all_cases(), &options())
}

/// The reading of the clock the cases are planned at: `TODAY()` is 2025-01-01, which the Spark
/// forms of the cases that read the clock write as a literal.
pub const AS_OF: &str = "2025-01-01T00:00:00Z";

/// The options [`planning`] plans with: the clock read at [`AS_OF`].
///
/// # Panics
///
/// Never: [`AS_OF`] is a valid reading.
#[must_use]
#[allow(clippy::expect_used, reason = "test helper")]
pub fn options() -> PlanOptions {
    PlanOptions {
        clock: Some(rfm_plan::Clock::parse_rfc3339(AS_OF).expect("a valid reading")),
        ..PlanOptions::default()
    }
}

/// [`planning`] of other cases, or with other options.
///
/// # Panics
///
/// When the workbook cannot be read: a defect of this module.
#[must_use]
#[allow(clippy::expect_used, reason = "test helper")]
pub fn planning_of(cases: &[Case], options: &PlanOptions) -> Planning {
    planning_of_xml(&workbook_xml_of(cases), options)
}

/// [`planning_of`] of a workbook's text: [`workbook_xml_of`]'s, edited.
///
/// # Panics
///
/// When the workbook cannot be read: a defect of the caller.
#[must_use]
#[allow(clippy::expect_used, reason = "test helper")]
pub fn planning_of_xml(xml: &str, options: &PlanOptions) -> Planning {
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "CrossEngine.twb",
        &Limits::default(),
    )
    .expect("the synthetic workbook reads");
    let workbook = extract(&raw)
        .expect("the synthetic workbook extracts")
        .workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    for (name, binding) in &mut names.sources {
        let start = (1..=12).find(|&s| datasource(s) == *name).unwrap_or(1);
        for table in &mut binding.tables {
            table.delta_table = input_table(start);
            // The synthetic map stages every case's extract as one table, which names each
            // copy's model table apart; here each data source reads an input table of its own.
            table.model_delta_table = None;
        }
    }
    rfm_plan::plan(&resolution.model, &names, options)
}
