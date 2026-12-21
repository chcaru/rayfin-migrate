//! The conformance workbook: a synthetic Tableau workbook, written by code, whose captured
//! summary data verifies rows of the planner's function table against Tableau.
//!
//! One table of invented rows hits the functions' edges (nulls, empty strings, text outside the
//! Basic Multilingual Plane, negative and fractional numbers, halves, zero divisors, leap days,
//! year and ISO-week boundaries, the six true-or-false groups). Each worksheet shows the inputs
//! beside the results of one family of functions, so one capture verifies many rows:
//!
//! - [`Form::Rows`]: every probe a row-level calculation, a discrete dimension on Rows after
//!   the inputs it reads. The planner computes these in Spark.
//! - [`Form::Measures`]: the same probes over `MIN` (`ATTR` for text) of each input, measures on
//!   Text by `Id`. Each `Id` is one row, so they equal the row-level values; the planner makes
//!   them DAX measures.
//! - [`Form::Aggregates`]: aggregates by group, measures on Text.
//! - [`Form::TableCalcs`]: table calculations down the table (`ordering-type='Columns'`, which
//!   is Tableau's Table (down)) along `Id` on Rows.
//!
//! Four data sources read the same rows with different date settings: the default (weeks start
//! on Sunday), weeks starting on Monday, a fiscal year starting in April, and the same with the
//! date field `D` starting its own in July. Every value here is invented. [`files`] is what `cargo xtask conformance write` writes; the committed copies in
//! `corpus/conformance/` are checked against it.

use std::fmt::Write as _;

mod format;
pub mod siblings;

pub use format::{Format, FormatError, FormatOption, OPTIONS, options_markdown};

/// The workbook's file name.
pub const WORKBOOK: &str = "Conformance.twb";

/// The data as CSV, for people and for a text-file connection.
pub const CSV: &str = "conformance.csv";

/// The columns, rows and extracts as JSON: what the Hyper builder reads, because CSV cannot
/// tell a null from an empty string.
pub const SPEC: &str = "conformance.json";

/// What each worksheet verifies, as Markdown ([`coverage_markdown`]).
pub const COVERAGE: &str = "COVERAGE.md";

/// A data source of the workbook. All four read the same rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// No date options: weeks start on Sunday, the fiscal year is the calendar year.
    Sunday,
    /// Weeks start on Monday.
    Monday,
    /// Weeks start on Monday and the fiscal year in April.
    Fiscal,
    /// As [`Source::Fiscal`], but the date field `D` sets its own fiscal year start: July.
    FiscalField,
}

impl Source {
    /// Every data source, in the workbook's order.
    pub const ALL: [Self; 4] = [Self::Sunday, Self::Monday, Self::Fiscal, Self::FiscalField];

    /// The data source's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sunday => "federated.conformance_sunday",
            Self::Monday => "federated.conformance_monday",
            Self::Fiscal => "federated.conformance_fiscal",
            Self::FiscalField => "federated.conformance_fiscal_field",
        }
    }

    /// The data source's caption: the model table's name.
    #[must_use]
    pub const fn caption(self) -> &'static str {
        match self {
            Self::Sunday => "Conformance",
            Self::Monday => "Conformance Monday",
            Self::Fiscal => "Conformance Fiscal",
            Self::FiscalField => "Conformance Fiscal Field",
        }
    }

    /// The extract's path inside the packaged workbook.
    #[must_use]
    pub const fn extract(self) -> &'static str {
        match self {
            Self::Sunday => "Data/Extracts/conformance_sunday.hyper",
            Self::Monday => "Data/Extracts/conformance_monday.hyper",
            Self::Fiscal => "Data/Extracts/conformance_fiscal.hyper",
            Self::FiscalField => "Data/Extracts/conformance_fiscal_field.hyper",
        }
    }

    /// The data source's `<date-options>` element, if it has one. The fiscal year start is
    /// written as option `fiscal-year-start` says: `april` or `4`.
    fn date_options(self, f: &Format) -> Option<String> {
        let april = if f.is("fiscal-year-start", "number") {
            "4"
        } else {
            "april"
        };
        match self {
            Self::Sunday => None,
            Self::Monday => Some("date-options start-of-week='monday'".to_owned()),
            Self::Fiscal | Self::FiscalField => Some(format!(
                "date-options fiscal-year-start='{april}' start-of-week='monday'"
            )),
        }
    }

    /// A field's own fiscal year start: the column and the month, as Tableau writes it on a
    /// `<column>` (a number).
    const fn field_fiscal_start(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::FiscalField => Some(("D", "7")),
            _ => None,
        }
    }
}

/// The input columns: name and Tableau type.
pub const COLUMNS: &[(&str, &str)] = &[
    ("Id", "integer"),
    ("G", "string"),
    ("K", "string"),
    ("S", "string"),
    ("U", "string"),
    ("X", "real"),
    ("Y", "real"),
    ("N", "integer"),
    ("M", "integer"),
    ("D", "date"),
    ("E", "date"),
    ("T", "datetime"),
    ("B", "boolean"),
];

/// The rows, one value per column of [`COLUMNS`] as text (`None` is null). Groups `g1` to `g6`
/// have three rows each: `B` is all true, all false, both, all null, true and null, false and
/// null; `K` is one value, two values, values differing only in case, all null, one value and
/// null, all empty. `X` and `Y` give a group with ties, a constant group, an all-null group and
/// a group with one pair.
#[rustfmt::skip]
pub const ROWS: &[[Option<&str>; 13]] = &[
    row(["1", "g1", "same", "alpha", "a", "1.5", "2", "-2", "3", "2020-02-29", "2020-03-01", "2020-02-29 23:59:59", "true"]),
    row(["2", "g1", "same", "Mixed Case", "case", "2.5", "4", "-1", "-3", "2020-12-31", "2021-01-01", "2020-12-31 00:00:00", "true"]),
    row(["3", "g1", "same", "", "", "-0.5", "1", "0", "0", "2021-01-01", "2021-01-03", "2021-01-01 12:30:45", "true"]),
    row(["4", "g2", "a", "\0", "a", "0.5", "1", "1", "2", "2021-01-03", "2021-01-04", "2021-01-03 06:07:08", "false"]),
    row(["5", "g2", "b", "  padded  ", " ", "0.5", "2", "2", "\0", "2021-01-04", "2020-12-28", "2021-01-04 18:00:00", "false"]),
    row(["6", "g2", "a", "café", "é", "0.5", "3", "3", "-2", "2022-01-01", "2021-12-31", "2022-01-01 00:00:01", "false"]),
    row(["7", "g3", "A", "naïve", "Ï", "0", "-1", "5", "4", "2018-12-31", "2019-01-01", "2018-12-31 23:00:00", "true"]),
    row(["8", "g3", "a", "\u{1F600}smile", "\u{1F600}", "0", "-1", "100", "0", "2019-12-29", "2020-01-05", "2019-12-29 11:59:59", "false"]),
    row(["9", "g3", "a", "a\u{1F600}b\u{1F600}c", "b", "100", "5", "\0", "7", "2019-12-30", "2019-12-29", "2019-12-30 12:00:00", "true"]),
    row(["10", "g4", "\0", "x-y-z", "-", "\0", "7", "4", "3", "1999-12-31", "2000-01-01", "1999-12-31 23:59:59", "\0"]),
    row(["11", "g4", "\0", "abc123def45", "123", "\0", "\0", "7", "-4", "2000-01-01", "1999-12-31", "\0", "\0"]),
    row(["12", "g4", "\0", "UPPER", "upper", "\0", "0", "10", "5", "2000-02-29", "2000-03-01", "2000-02-29 00:00:00", "\0"]),
    row(["13", "g5", "x", "Straße", "SS", "3.14159", "\0", "1", "1", "1970-01-01", "1970-01-01", "1970-01-01 00:00:00", "true"]),
    row(["14", "g5", "\0", "日本語", "本", "\0", "1", "2", "-1", "\0", "2024-06-15", "2024-06-15 08:30:00", "\0"]),
    row(["15", "g5", "x", "aaa", "aa", "-2.5", "2", "3", "2", "2023-01-01", "2023-12-31", "2023-01-01 00:00:00", "true"]),
    row(["16", "g6", "", "12", "2", "-1", "-1", "0", "0", "2023-12-31", "2024-01-01", "2023-12-31 23:59:59", "false"]),
    row(["17", "g6", "", "-", "-", "1", "1", "-5", "3", "2024-12-30", "2025-01-01", "2024-12-30 00:00:00", "\0"]),
    row(["18", "g6", "", "\0", "\0", "2", "2", "26", "-7", "2026-01-01", "2026-12-31", "\0", "false"]),
];

/// A row written with `"\0"` for null, so the table above stays one line per row.
const fn row(values: [&'static str; 13]) -> [Option<&'static str>; 13] {
    let mut out = [None; 13];
    let mut i = 0;
    while i < 13 {
        let v = values[i];
        out[i] = if v.len() == 1 && v.as_bytes()[0] == 0 {
            None
        } else {
            Some(v)
        };
        i += 1;
    }
    out
}

/// One function applied to the inputs: the function-table row it verifies, a name unique in
/// its data source, the Tableau formula and Tableau's result type.
#[derive(Debug, Clone, Copy)]
pub struct Probe {
    /// The function-table row (`rfm_plan::functions::MAPPINGS`) the probe verifies; empty for a
    /// control that verifies none.
    pub key: &'static str,
    /// The calculation's name and caption.
    pub name: &'static str,
    /// The formula.
    pub formula: &'static str,
    /// Tableau's result type.
    pub datatype: &'static str,
    /// Whether the probe appears in the family's [`Form::Measures`] worksheet: false when the
    /// function has no DAX form, or no measure form makes sense.
    pub measure: bool,
    /// Whether the probe appears in the family's [`Form::Rows`] worksheet: false when the
    /// function has no Spark form.
    pub row: bool,
}

const fn p(
    key: &'static str,
    name: &'static str,
    formula: &'static str,
    datatype: &'static str,
) -> Probe {
    Probe {
        key,
        name,
        formula,
        datatype,
        measure: true,
        row: true,
    }
}

/// A probe with no measure form.
const fn r(
    key: &'static str,
    name: &'static str,
    formula: &'static str,
    datatype: &'static str,
) -> Probe {
    Probe {
        key,
        name,
        formula,
        datatype,
        measure: false,
        row: true,
    }
}

/// A probe with no row form.
const fn m(
    key: &'static str,
    name: &'static str,
    formula: &'static str,
    datatype: &'static str,
) -> Probe {
    Probe {
        key,
        name,
        formula,
        datatype,
        measure: true,
        row: false,
    }
}

/// How a worksheet shows its probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Rows: `by`, the inputs the probes read, then each probe, all discrete dimensions.
    Rows,
    /// Rows: `Id`; Text: each probe (with `measure`) over `MIN`/`ATTR` of its inputs.
    Measures,
    /// Rows: `by`; Text: each probe, an aggregate formula.
    Aggregates,
    /// Rows: `Id`; Text: each probe, a table calculation computed down the table.
    TableCalcs,
}

/// A worksheet of the conformance workbook.
#[derive(Debug, Clone, Copy)]
pub struct Sheet {
    /// The worksheet's name.
    pub name: &'static str,
    /// Its data source.
    pub source: Source,
    /// How it shows the probes.
    pub form: Form,
    /// The dimensions on Rows before anything else.
    pub by: &'static [&'static str],
    /// The probes.
    pub probes: &'static [Probe],
    /// The stated assumptions (of `docs/spikes/functions.md`) its capture verifies.
    pub assumptions: &'static [&'static str],
    /// The blockers (`construct` names) the planner is expected to report; empty when it plans.
    pub blocks: &'static [&'static str],
    /// Date levels on Rows after the inputs, before the probes: (derivation, column), such as
    /// `("Year", "D")`, the year of `D` as a shelf shows it.
    pub levels: &'static [(&'static str, &'static str)],
}

const NUMBERS: &[Probe] = &[
    p("ABS", "num_abs", "ABS([X])", "real"),
    p("CEILING", "num_ceiling", "CEILING([X])", "integer"),
    p("FLOOR", "num_floor", "FLOOR([X])", "integer"),
    p("INT", "num_int", "INT([X])", "integer"),
    p("ROUND", "num_round", "ROUND([X])", "real"),
    p("ROUND", "num_round_1", "ROUND([X], 1)", "real"),
    p("SIGN", "num_sign", "SIGN([X])", "integer"),
    p("SQUARE", "num_square", "SQUARE([X])", "real"),
    p("SQRT", "num_sqrt", "SQRT([X])", "real"),
    p("EXP", "num_exp", "EXP([X])", "real"),
    p("LN", "num_ln", "LN([X])", "real"),
    p("LOG", "num_log", "LOG([X])", "real"),
    p("LOG", "num_log_2", "LOG([X], 2)", "real"),
    p("POWER", "num_power", "POWER([X], 2)", "real"),
    p("POWER", "num_power_y", "[X] ^ [Y]", "real"),
    p("DIV", "num_div", "DIV([N], [M])", "integer"),
    p("OP %", "num_mod", "[N] % [M]", "integer"),
    p("OP /", "num_divide", "[N] / [M]", "real"),
    p("FLOAT", "num_float", "FLOAT([N])", "real"),
    p("MAX (two values)", "num_max2", "MAX([X], [Y])", "real"),
    p("MIN (two values)", "num_min2", "MIN([X], [Y])", "real"),
    p("PI", "num_pi", "PI() * [N]", "real"),
    p("IFNULL", "num_zn", "ZN([X])", "real"),
];

const TRIG: &[Probe] = &[
    p("ACOS", "trig_acos", "ACOS([X])", "real"),
    p("ASIN", "trig_asin", "ASIN([X])", "real"),
    p("ATAN", "trig_atan", "ATAN([X])", "real"),
    p("ATAN2", "trig_atan2", "ATAN2([Y], [X])", "real"),
    p("COS", "trig_cos", "COS([X])", "real"),
    p("COT", "trig_cot", "COT([X])", "real"),
    p("SIN", "trig_sin", "SIN([X])", "real"),
    p("TAN", "trig_tan", "TAN([X])", "real"),
    p("DEGREES", "trig_degrees", "DEGREES([X])", "real"),
    p("RADIANS", "trig_radians", "RADIANS([X])", "real"),
];

const TEXT: &[Probe] = &[
    p("ASCII", "text_ascii", "ASCII([S])", "integer"),
    m("CHAR", "text_char", "CHAR([N] + 64)", "string"),
    m("CHAR", "text_char_astral", "CHAR([N] + 128450)", "string"),
    p("LEN", "text_len", "LEN([S])", "integer"),
    p("LEFT", "text_left", "LEFT([S], [N])", "string"),
    p("RIGHT", "text_right", "RIGHT([S], [N])", "string"),
    p("MID", "text_mid", "MID([S], [N])", "string"),
    p("MID", "text_mid_2", "MID([S], [N], 2)", "string"),
    r("LOWER", "text_lower", "LOWER([S])", "string"),
    r("UPPER", "text_upper", "UPPER([S])", "string"),
    r("LTRIM", "text_ltrim", "LTRIM([S])", "string"),
    r("RTRIM", "text_rtrim", "RTRIM([S])", "string"),
    r("TRIM", "text_trim", "TRIM([S])", "string"),
    p("SPACE", "text_space", "SPACE([N])", "string"),
    p("IFNULL", "text_ifnull", "IFNULL([S], '(none)')", "string"),
];

const SEARCH: &[Probe] = &[
    p(
        "CONTAINS",
        "search_contains",
        "CONTAINS([S], [U])",
        "boolean",
    ),
    r(
        "STARTSWITH",
        "search_startswith",
        "STARTSWITH([S], [U])",
        "boolean",
    ),
    r(
        "ENDSWITH",
        "search_endswith",
        "ENDSWITH([S], [U])",
        "boolean",
    ),
    p("FIND", "search_find", "FIND([S], [U])", "integer"),
    p("FIND", "search_find_from", "FIND([S], [U], 2)", "integer"),
    p(
        "REPLACE",
        "search_replace",
        "REPLACE([S], [U], '_')",
        "string",
    ),
    r("SPLIT", "search_split", "SPLIT([S], '-', 2)", "string"),
    r(
        "SPLIT",
        "search_split_last",
        "SPLIT([S], '-', -1)",
        "string",
    ),
    r(
        "REGEXP_EXTRACT",
        "search_regexp_extract",
        "REGEXP_EXTRACT([S], '([0-9]+)')",
        "string",
    ),
    r(
        "REGEXP_MATCH",
        "search_regexp_match",
        "REGEXP_MATCH([S], '^[a-z]')",
        "boolean",
    ),
    r(
        "REGEXP_REPLACE",
        "search_regexp_replace",
        "REGEXP_REPLACE([S], '[aeiou]', '*')",
        "string",
    ),
];

const DATES: &[Probe] = &[
    p("DATE", "date_date", "DATE([T])", "date"),
    p("DATETIME", "date_datetime", "DATETIME([D])", "datetime"),
    p(
        "DATEADD",
        "date_add_month",
        "DATEADD('month', 1, [D])",
        "date",
    ),
    r(
        "DATEADD (date-time)",
        "date_add_hour",
        "DATEADD('hour', 5, [T])",
        "datetime",
    ),
    r(
        "DATEADD (date-time)",
        "date_add_minute",
        "DATEADD('minute', -90, [T])",
        "datetime",
    ),
    p(
        "DATENAME (month)",
        "date_name_month",
        "DATENAME('month', [D])",
        "string",
    ),
    r(
        "DATETRUNC (time)",
        "date_trunc_hour",
        "DATETRUNC('hour', [T])",
        "datetime",
    ),
    r(
        "DATETRUNC (time)",
        "date_trunc_minute",
        "DATETRUNC('minute', [T])",
        "datetime",
    ),
    p(
        "DATETRUNC",
        "date_trunc_quarter",
        "DATETRUNC('quarter', [D])",
        "date",
    ),
    p("ISOWEEK", "date_isoweek", "ISOWEEK([D])", "integer"),
    p(
        "ISOWEEKDAY",
        "date_isoweekday",
        "ISOWEEKDAY([D])",
        "integer",
    ),
    p("ISOYEAR", "date_isoyear", "ISOYEAR([D])", "integer"),
    p("DAYS BETWEEN", "date_days_between", "[E] - [D]", "real"),
    p(
        "DATEDIFF",
        "date_diff_day",
        "DATEDIFF('day', [D], [E])",
        "integer",
    ),
    p(
        "DATEDIFF",
        "date_diff_week_monday",
        "DATEDIFF('week', [D], [E], 'monday')",
        "integer",
    ),
];

const WEEKS: &[Probe] = &[
    p("WEEK", "week_week", "DATEPART('week', [D])", "integer"),
    p(
        "WEEKDAY",
        "week_weekday",
        "DATEPART('weekday', [D])",
        "integer",
    ),
    p(
        "DATENAME (weekday)",
        "week_name_weekday",
        "DATENAME('weekday', [D])",
        "string",
    ),
    p("WEEK START", "week_start", "DATETRUNC('week', [D])", "date"),
    p(
        "WEEK START",
        "week_iso_start",
        "DATETRUNC('iso-week', [D])",
        "date",
    ),
    p(
        "DATEDIFF",
        "week_diff",
        "DATEDIFF('week', [D], [E])",
        "integer",
    ),
];

/// The fiscal parts of a data source whose fiscal year starts in April, and beside them the
/// parts that are not fiscal (month, weekday, the month and week truncations).
const FISCAL: &[Probe] = &[
    p(
        "FISCAL YEAR",
        "fiscal_year",
        "DATEPART('year', [D])",
        "integer",
    ),
    p("FISCAL YEAR", "fiscal_year_fn", "YEAR([D])", "integer"),
    p(
        "FISCAL QUARTER",
        "fiscal_quarter",
        "DATEPART('quarter', [D])",
        "integer",
    ),
    p(
        "FISCAL WEEK",
        "fiscal_week",
        "DATEPART('week', [D])",
        "integer",
    ),
    p("FISCAL WEEK", "fiscal_week_fn", "WEEK([D])", "integer"),
    p(
        "FISCAL YEAR START",
        "fiscal_year_start",
        "DATETRUNC('year', [D])",
        "date",
    ),
    p(
        "FISCAL QUARTER START",
        "fiscal_quarter_start",
        "DATETRUNC('quarter', [D])",
        "date",
    ),
    p(
        "FISCAL YEAR START",
        "fiscal_year_start_t",
        "DATETRUNC('year', [T])",
        "datetime",
    ),
    p(
        "FISCAL QUARTER",
        "fiscal_quarter_t",
        "DATEPART('quarter', [T])",
        "integer",
    ),
    p(
        "DATEPART",
        "fiscal_month",
        "DATEPART('month', [D])",
        "integer",
    ),
    p(
        "DATETRUNC",
        "fiscal_month_start",
        "DATETRUNC('month', [D])",
        "date",
    ),
    p(
        "WEEK START",
        "fiscal_week_start",
        "DATETRUNC('week', [D])",
        "date",
    ),
    p(
        "WEEKDAY",
        "fiscal_weekday",
        "DATEPART('weekday', [D])",
        "integer",
    ),
];

/// What the planner has no rule for under a fiscal year start: `DATEDIFF` and `DATENAME` of
/// the fiscal parts. The worksheet blocks; its capture states the rule.
const FISCAL_UNDECIDED: &[Probe] = &[
    r(
        "DATEDIFF",
        "fiscal_diff_year",
        "DATEDIFF('year', [D], [E])",
        "integer",
    ),
    r(
        "DATEDIFF",
        "fiscal_diff_quarter",
        "DATEDIFF('quarter', [D], [E])",
        "integer",
    ),
    r(
        "DATEDIFF",
        "fiscal_diff_week",
        "DATEDIFF('week', [D], [E])",
        "integer",
    ),
    r("", "fiscal_name_year", "DATENAME('year', [D])", "string"),
];

/// A calculation's fiscal parts where the field `D` sets its own start (July) and its data
/// source another (April): which one a calculation reads, for `D` and for `E`.
const FISCAL_FIELD: &[Probe] = &[
    r(
        "FISCAL YEAR",
        "fiscal_field_year",
        "DATEPART('year', [D])",
        "integer",
    ),
    r(
        "FISCAL QUARTER",
        "fiscal_field_quarter",
        "DATEPART('quarter', [D])",
        "integer",
    ),
    r(
        "FISCAL YEAR",
        "fiscal_field_other_year",
        "DATEPART('year', [E])",
        "integer",
    ),
];

/// The date levels a shelf shows of `D`: the fiscal ones and, beside them, the month.
const FISCAL_LEVELS: &[(&str, &str)] = &[
    ("Year", "D"),
    ("Quarter", "D"),
    ("Month", "D"),
    ("Week", "D"),
    ("Year-Trunc", "D"),
    ("Quarter-Trunc", "D"),
    ("Week-Trunc", "D"),
];

const CLOCK: &[Probe] = &[
    r("", "clock_constant", "#2000-01-01#", "date"),
    r("CLOCK", "clock_today", "TODAY()", "date"),
    r("CLOCK", "clock_now_date", "DATE(NOW())", "date"),
    r(
        "CLOCK",
        "clock_now_hour",
        "DATEPART('hour', NOW())",
        "integer",
    ),
    p(
        "CLOCK",
        "clock_age",
        "DATEDIFF('day', [D], TODAY())",
        "integer",
    ),
    m(
        "CLOCK",
        "clock_recent",
        "[D] >= DATEADD('year', -10, TODAY())",
        "boolean",
    ),
];

const FIXED: &[Probe] = &[
    r("WINDOW AVG", "fixed_avg", "{FIXED [G] : AVG([X])}", "real"),
    r(
        "WINDOW COUNT",
        "fixed_count",
        "{FIXED [G] : COUNT([X])}",
        "integer",
    ),
    r("WINDOW SUM", "fixed_sum", "{FIXED [G] : SUM([X])}", "real"),
    r("WINDOW MIN", "fixed_min", "{FIXED [G] : MIN([X])}", "real"),
    r("WINDOW MAX", "fixed_max", "{FIXED [G] : MAX([X])}", "real"),
    r(
        "WINDOW COUNTD",
        "fixed_countd",
        "{FIXED [G] : COUNTD([M])}",
        "integer",
    ),
    r(
        "WINDOW COUNTD (text)",
        "fixed_countd_text",
        "{FIXED [G] : COUNTD([K])}",
        "integer",
    ),
    r(
        "WINDOW MEDIAN",
        "fixed_median",
        "{FIXED [G] : MEDIAN([X])}",
        "real",
    ),
    r(
        "WINDOW MIN (boolean)",
        "fixed_min_b",
        "{FIXED [G] : MIN([B])}",
        "boolean",
    ),
    r(
        "WINDOW MAX (boolean)",
        "fixed_max_b",
        "{FIXED [G] : MAX([B])}",
        "boolean",
    ),
    // `K` with its groups of two values (g2) and of case variants (g3) left out: every
    // partition then holds one text (g1), nulls only (g2, g3, g4), one text and a null (g5) or
    // the empty text (g6), as the guard of the text extreme requires; a group of two values
    // would refuse the worksheet's query at run.
    r(
        "WINDOW MIN (text)",
        "fixed_min_k",
        "{FIXED [G] : MIN(IF [G] <> 'g2' AND [G] <> 'g3' THEN [K] END)}",
        "string",
    ),
    r(
        "WINDOW MAX (text)",
        "fixed_max_k",
        "{FIXED [G] : MAX(IF [G] <> 'g2' AND [G] <> 'g3' THEN [K] END)}",
        "string",
    ),
    r(
        "WINDOW PERCENTILE",
        "fixed_percentile",
        "{FIXED [G] : PERCENTILE([X], 0.25)}",
        "real",
    ),
];

const STATISTICS: &[Probe] = &[
    p("AGG MEDIAN", "stat_median", "MEDIAN([X])", "real"),
    p("AGG PERCENTILE", "stat_p0", "PERCENTILE([X], 0)", "real"),
    p(
        "AGG PERCENTILE",
        "stat_p25",
        "PERCENTILE([X], 0.25)",
        "real",
    ),
    p("AGG PERCENTILE", "stat_p50", "PERCENTILE([X], 0.5)", "real"),
    p("AGG PERCENTILE", "stat_p100", "PERCENTILE([X], 1)", "real"),
    p("AGG STDEV", "stat_stdev", "STDEV([X])", "real"),
    p("AGG STDEVP", "stat_stdevp", "STDEVP([X])", "real"),
    p("AGG VAR", "stat_var", "VAR([X])", "real"),
    p("AGG VARP", "stat_varp", "VARP([X])", "real"),
    p("CORR", "stat_corr", "CORR([X], [Y])", "real"),
    p("COVAR", "stat_covar", "COVAR([X], [Y])", "real"),
    p("COVARP", "stat_covarp", "COVARP([X], [Y])", "real"),
    p("AGG MIN", "stat_min", "MIN([X])", "real"),
    p("AGG MAX", "stat_max", "MAX([X])", "real"),
    p("AGG MIN", "stat_min_date", "MIN([D])", "date"),
    p("AGG MAX", "stat_max_time", "MAX([T])", "datetime"),
];

const BOOLEANS: &[Probe] = &[
    p("AGG MIN (boolean)", "bool_min", "MIN([B])", "boolean"),
    p("AGG MAX (boolean)", "bool_max", "MAX([B])", "boolean"),
    p("AGG ATTR (boolean)", "bool_attr", "ATTR([B])", "boolean"),
    p("AGG COUNT", "bool_count", "COUNT([B])", "integer"),
];

const COLLATION: &[Probe] = &[
    p("AGG ATTR", "coll_attr", "ATTR([K])", "string"),
    p("AGG COUNTD (text)", "coll_countd", "COUNTD([K])", "integer"),
];

/// `MIN` and `MAX` of text follow the collation the column declares (a rank column under it);
/// the conformance data source declares none, so the worksheet blocks, and its capture records
/// what Tableau shows.
const COLLATION_ORDER: &[Probe] = &[
    p("AGG MIN (text)", "coll_min", "MIN([K])", "string"),
    p("AGG MAX (text)", "coll_max", "MAX([K])", "string"),
];

const COLLATION_ROWS: &[Probe] = &[
    r("OP = (text)", "coll_equal_a", "[K] = 'a'", "boolean"),
    r("OP = (text)", "coll_equal_su", "[S] = [U]", "boolean"),
];

const RUNNING: &[Probe] = &[
    p("AGG SUM", "run_base", "SUM([X])", "real"),
    p(
        "TABLECALC RUNNING_SUM",
        "run_sum",
        "RUNNING_SUM(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC RUNNING_AVG",
        "run_avg",
        "RUNNING_AVG(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC RUNNING_COUNT",
        "run_count",
        "RUNNING_COUNT(SUM([X]))",
        "integer",
    ),
    p(
        "TABLECALC RUNNING_MAX",
        "run_max",
        "RUNNING_MAX(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC RUNNING_MIN",
        "run_min",
        "RUNNING_MIN(SUM([X]))",
        "real",
    ),
];

const WINDOWS: &[Probe] = &[
    p("AGG SUM", "win_base", "SUM([X])", "real"),
    p(
        "TABLECALC WINDOW_SUM",
        "win_sum",
        "WINDOW_SUM(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_SUM",
        "win_sum_frame",
        "WINDOW_SUM(SUM([X]), -1, 1)",
        "real",
    ),
    p(
        "TABLECALC WINDOW_AVG",
        "win_avg",
        "WINDOW_AVG(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_COUNT",
        "win_count",
        "WINDOW_COUNT(SUM([X]))",
        "integer",
    ),
    p(
        "TABLECALC WINDOW_MAX",
        "win_max",
        "WINDOW_MAX(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_MIN",
        "win_min",
        "WINDOW_MIN(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_MEDIAN",
        "win_median",
        "WINDOW_MEDIAN(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_STDEV",
        "win_stdev",
        "WINDOW_STDEV(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_STDEVP",
        "win_stdevp",
        "WINDOW_STDEVP(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_VAR",
        "win_var",
        "WINDOW_VAR(SUM([X]))",
        "real",
    ),
    p(
        "TABLECALC WINDOW_VARP",
        "win_varp",
        "WINDOW_VARP(SUM([X]))",
        "real",
    ),
];

const POSITIONS: &[Probe] = &[
    p("AGG SUM", "pos_base", "SUM([X])", "real"),
    p("TABLECALC INDEX", "pos_index", "INDEX()", "integer"),
    p("TABLECALC FIRST", "pos_first", "FIRST()", "integer"),
    p("TABLECALC LAST", "pos_last", "LAST()", "integer"),
    p("TABLECALC SIZE", "pos_size", "SIZE()", "integer"),
    p(
        "TABLECALC LOOKUP",
        "pos_lookup",
        "LOOKUP(SUM([X]), -1)",
        "real",
    ),
    p("TABLECALC TOTAL", "pos_total", "TOTAL(SUM([X]))", "real"),
    p("TABLECALC RANK", "pos_rank", "RANK(SUM([X]))", "integer"),
    p(
        "TABLECALC RANK",
        "pos_rank_asc",
        "RANK(SUM([X]), 'asc')",
        "integer",
    ),
    p(
        "TABLECALC RANK_DENSE",
        "pos_rank_dense",
        "RANK_DENSE(SUM([X]))",
        "integer",
    ),
    p(
        "TABLECALC RANK_MODIFIED",
        "pos_rank_modified",
        "RANK_MODIFIED(SUM([X]))",
        "integer",
    ),
    p(
        "TABLECALC RANK_UNIQUE",
        "pos_rank_unique",
        "RANK_UNIQUE(SUM([X]))",
        "integer",
    ),
];

/// Dates built from parts and parsed from text, and the text functions the samples never use.
/// `DATEADD('week', [N] + 9, #2021-01-04#)` walks ISO weeks from week 1 of 2021, so that `N`
/// of 3 and 4 give weeks 13 and 14, either side of the first quarter's end; the `CASE`
/// formulas give each `Id` its own awkward text to parse.
const LIBRARY: &[Probe] = &[
    p("ISOQUARTER", "lib_isoquarter", "ISOQUARTER([D])", "integer"),
    p(
        "ISOQUARTER",
        "lib_isoquarter_part",
        "DATEPART('iso-quarter', DATEADD('week', [N] + 9, #2021-01-04#))",
        "integer",
    ),
    p(
        "MAKEDATE",
        "lib_makedate",
        "MAKEDATE(2020, [M] + 2, [N] + 28)",
        "date",
    ),
    p(
        "MAKEDATE",
        "lib_makedate_leap",
        "MAKEDATE([N] + 2000, 2, 29)",
        "date",
    ),
    r(
        "MAKEDATE",
        "lib_makedate_early",
        "MAKEDATE([N] + 1895, 1, 1)",
        "date",
    ),
    r(
        "MAKETIME",
        "lib_maketime",
        "DATEDIFF('second', #1899-01-01 00:00:00#, MAKETIME([M] + 12, [N], 30))",
        "integer",
    ),
    r(
        "MAKETIME",
        "lib_maketime_hours",
        "DATEDIFF('second', #1899-01-01 00:00:00#, MAKETIME([N], 0, 0))",
        "integer",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse",
        "DATEPARSE('yyyy-MM-dd', CASE [Id] WHEN 1 THEN '2020-02-29' WHEN 2 THEN '2021-02-29' \
         WHEN 3 THEN '2020-13-01' WHEN 4 THEN '2020-2-5' WHEN 5 THEN '2020-02-05 ' WHEN 6 THEN '' \
         WHEN 7 THEN '0001-01-01' WHEN 8 THEN '9999-12-31' WHEN 9 THEN '2020-02-00' \
         WHEN 10 THEN '+2020-02-05' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_time",
        "DATEPARSE('dd.MM.yyyy HH:mm:ss', CASE [Id] WHEN 1 THEN '29.02.2020 23:59:59' \
         WHEN 2 THEN '01.01.2021 24:00:00' WHEN 3 THEN '31.12.1999 00:00:00' \
         WHEN 4 THEN '31.12.1999 00:60:00' WHEN 5 THEN '31.04.2021 12:00:00' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_literal",
        "DATEPARSE(\"yyyyMMdd'T'HHmm\", CASE [Id] WHEN 1 THEN '20200229T2359' \
         WHEN 2 THEN '20200229t2359' WHEN 3 THEN '20200229T235' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_year",
        "DATEPARSE('yyyy', CASE [Id] WHEN 1 THEN '2020' WHEN 2 THEN ' 2020' WHEN 3 THEN '20200' \
         WHEN 4 THEN '' WHEN 5 THEN '0999' WHEN 6 THEN '2O20' WHEN 7 THEN '-202' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_quarter",
        "DATEPARSE('q/yyyy', CASE [Id] WHEN 1 THEN '3/2020' WHEN 2 THEN '0/2020' \
         WHEN 3 THEN '5/2020' WHEN 4 THEN '03/2020' WHEN 5 THEN 'Q/2020' WHEN 6 THEN '2-2020' \
         WHEN 7 THEN '' WHEN 8 THEN '4/1899' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_name",
        "DATEPARSE('dd MMM yyyy', CASE [Id] WHEN 1 THEN '05 Sep 2020' WHEN 2 THEN '05 september 2020' \
         WHEN 3 THEN '05 May. 2020' WHEN 4 THEN '29 feb 2024' WHEN 5 THEN '31 Jun 2020' \
         WHEN 6 THEN '5 SEPT 2020' WHEN 7 THEN '05Sep 2020' WHEN 8 THEN '05 Septem 2020' \
         WHEN 9 THEN '' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_short",
        "DATEPARSE('yyyy-M-d', CASE [Id] WHEN 1 THEN '2020-2-5' WHEN 2 THEN '2020-02-05' \
         WHEN 3 THEN '2020-002-005' WHEN 4 THEN ' 2020 - 2 - 5 ' WHEN 5 THEN '2020-13-1' \
         WHEN 6 THEN '2020-2-30' WHEN 7 THEN '' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_quarter_name",
        "DATEPARSE('yyyy QQQQ', CASE [Id] WHEN 1 THEN '2020 Q3' WHEN 2 THEN '2020 Q3.' \
         WHEN 3 THEN '2020 3rd quarter' WHEN 4 THEN '2020 3RD QUARTER' \
         WHEN 5 THEN '2020 3rd  quarter' WHEN 6 THEN '2020 third quarter' \
         WHEN 7 THEN '2020 3rdquarter' END)",
        "datetime",
    ),
    r(
        "DATEPARSE",
        "lib_dateparse_clock",
        "DATEPARSE('h:mm a', CASE [Id] WHEN 1 THEN '8:30 PM' WHEN 2 THEN '08:30 PM' \
         WHEN 3 THEN '12:05 am' WHEN 4 THEN '12:05 pm' WHEN 5 THEN '12:15 AM' \
         WHEN 6 THEN '0:30 AM' WHEN 7 THEN '0:05 am' END)",
        "datetime",
    ),
    r("PROPER", "lib_proper", "PROPER([S])", "string"),
    r(
        "PROPER",
        "lib_proper_marks",
        "PROPER(\"o'neil 3rd-ßa éB_x \" + [U])",
        "string",
    ),
    r("FINDNTH", "lib_findnth", "FINDNTH([S], [U], 2)", "integer"),
    r(
        "FINDNTH",
        "lib_findnth_dash",
        "FINDNTH([S], '-', 2)",
        "integer",
    ),
    r(
        "REGEXP_EXTRACT_NTH",
        "lib_regexp_extract_nth",
        "REGEXP_EXTRACT_NTH([S], '([a-z]+)([0-9]+)?', 2)",
        "string",
    ),
    // Forms the census of public workbooks uses that the samples do not.
    r(
        "INT (text)",
        "lib_int_text",
        "INT(CASE [Id] WHEN 1 THEN '12' WHEN 2 THEN ' 12 ' WHEN 3 THEN '2.5' \
         WHEN 4 THEN '-2.5' WHEN 5 THEN '1e3' WHEN 6 THEN '1,234' WHEN 7 THEN 'abc' \
         WHEN 8 THEN '' WHEN 9 THEN '+7' WHEN 10 THEN '.5' END)",
        "integer",
    ),
    r(
        "FLOAT (text)",
        "lib_float_text",
        "FLOAT(CASE [Id] WHEN 1 THEN '12' WHEN 2 THEN ' 12 ' WHEN 3 THEN '2.5' \
         WHEN 4 THEN '-2.5' WHEN 5 THEN '1e3' WHEN 6 THEN '1,234' WHEN 7 THEN 'NaN' \
         WHEN 8 THEN '' WHEN 9 THEN '+7' WHEN 10 THEN '.5' END)",
        "real",
    ),
    p("DATEADD", "lib_date_plus_days", "[D] + [M]", "date"),
    p("DATEADD", "lib_date_minus_days", "[D] - [M]", "date"),
    p("DATEADD", "lib_days_plus_date", "7 + [E]", "date"),
    r(
        "DATEADD (date-time)",
        "lib_datetime_plus_days",
        "[T] + [M]",
        "datetime",
    ),
    p(
        "OP CMP",
        "lib_compare_datetime_date",
        "IIF([T] < [E], 'lt', IIF([T] = [D], 'eq', 'gt'), 'null')",
        "string",
    ),
    p(
        "DATEDIFF",
        "lib_dayofyear",
        "DATEPART('dayofyear', [D])",
        "integer",
    ),
];

/// The library's functions and forms that stay unmapped: the capture shows what Tableau
/// returns, for a mapping later.
const LIBRARY_UNMAPPED: &[Probe] = &[
    r("", "lib_isdate", "ISDATE([S])", "boolean"),
    r("", "lib_makedatetime", "MAKEDATETIME([D], [T])", "datetime"),
    r(
        "",
        "lib_dateparse_fraction",
        "DATEPARSE('yyyy-MM-dd HH:mm:ss.SSS', [S])",
        "datetime",
    ),
    r(
        "",
        "lib_regexp_extract_nth_0",
        "REGEXP_EXTRACT_NTH([S], '([a-z])([0-9])', 0)",
        "string",
    ),
];

const fn sheet(
    name: &'static str,
    source: Source,
    form: Form,
    by: &'static [&'static str],
    probes: &'static [Probe],
) -> Sheet {
    Sheet {
        name,
        source,
        form,
        by,
        probes,
        assumptions: &[],
        blocks: &[],
        levels: &[],
    }
}

/// The worksheets, in the workbook's order.
pub const SHEETS: &[Sheet] = &[
    Sheet {
        assumptions: &["division by zero is null", "halves round away from zero"],
        ..sheet("Numbers", Source::Sunday, Form::Rows, &["Id"], NUMBERS)
    },
    sheet(
        "Numbers measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        NUMBERS,
    ),
    Sheet {
        assumptions: &["a function outside its domain is null"],
        ..sheet("Trigonometry", Source::Sunday, Form::Rows, &["Id"], TRIG)
    },
    sheet(
        "Trigonometry measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        TRIG,
    ),
    Sheet {
        assumptions: &["a character outside the Basic Multilingual Plane counts as one"],
        ..sheet("Text", Source::Sunday, Form::Rows, &["Id"], TEXT)
    },
    sheet(
        "Text measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        TEXT,
    ),
    Sheet {
        assumptions: &["text search is case-sensitive"],
        ..sheet("Search", Source::Sunday, Form::Rows, &["Id"], SEARCH)
    },
    sheet(
        "Search measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        SEARCH,
    ),
    sheet("Dates", Source::Sunday, Form::Rows, &["Id"], DATES),
    sheet(
        "Dates measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        DATES,
    ),
    Sheet {
        assumptions: &[
            "ISO quarters are ISO weeks 1 to 13, 14 to 26, 27 to 39 and 40 on",
            "MAKEDATE and MAKETIME roll over months, days, hours and minutes out of range",
            "DATEPARSE reads text as Hyper's tableau.dateparse does, and text it does not read, or \
             naming no valid date, is null",
            "PROPER starts a word after any character that is not a letter or a digit",
            "FINDNTH finds overlapping occurrences",
            "REGEXP_EXTRACT_NTH of a group outside the match is empty",
            "INT of text rounds halves away from zero and is null for anything but a plain \
             decimal numeral",
            "a date compared with a date-time is the date-time at the date's midnight",
        ],
        ..sheet("Library", Source::Sunday, Form::Rows, &["Id"], LIBRARY)
    },
    sheet(
        "Library measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        LIBRARY,
    ),
    Sheet {
        assumptions: &[
            "what ISDATE, MAKEDATETIME, DATEPARSE with a fraction of a second, and \
             REGEXP_EXTRACT_NTH of group 0 return",
        ],
        blocks: &[
            "function:DATEPARSE(fraction of a second)",
            "function:ISDATE",
            "function:MAKEDATETIME",
            "function:REGEXP_EXTRACT_NTH(a literal group from 1 to the pattern's groups)",
        ],
        ..sheet(
            "Library unmapped",
            Source::Sunday,
            Form::Rows,
            &["Id"],
            LIBRARY_UNMAPPED,
        )
    },
    Sheet {
        assumptions: &["weeks start on Sunday when the data source sets no start"],
        ..sheet("Weeks", Source::Sunday, Form::Rows, &["Id"], WEEKS)
    },
    sheet(
        "Weeks measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        WEEKS,
    ),
    Sheet {
        assumptions: &["the data source's start of week decides the week parts"],
        ..sheet("Weeks Monday", Source::Monday, Form::Rows, &["Id"], WEEKS)
    },
    Sheet {
        assumptions: &[
            "a calculation's year, quarter and week parts and truncations read the fiscal year \
             start",
            "the fiscal year is the year it ends in",
            "fiscal week 1 holds the fiscal year's first day",
            "the month, the weekday and the month and week truncations are not fiscal",
        ],
        ..sheet("Fiscal", Source::Fiscal, Form::Rows, &["Id"], FISCAL)
    },
    sheet(
        "Fiscal measures",
        Source::Fiscal,
        Form::Measures,
        &["Id"],
        FISCAL,
    ),
    Sheet {
        assumptions: &[
            "a shelf's year, quarter and week levels and truncations read the fiscal year start",
        ],
        levels: FISCAL_LEVELS,
        ..sheet(
            "Fiscal levels",
            Source::Fiscal,
            Form::Rows,
            &["Id", "D"],
            &[],
        )
    },
    Sheet {
        assumptions: &["DATEDIFF and DATENAME of the fiscal parts"],
        blocks: &["datePart:FiscalYear"],
        ..sheet(
            "Fiscal undecided",
            Source::Fiscal,
            Form::Rows,
            &["Id"],
            FISCAL_UNDECIDED,
        )
    },
    Sheet {
        assumptions: &["a shelf's date levels read the field's own fiscal year start"],
        levels: FISCAL_LEVELS,
        ..sheet(
            "Fiscal field levels",
            Source::FiscalField,
            Form::Rows,
            &["Id", "D"],
            &[],
        )
    },
    Sheet {
        assumptions: &["which fiscal year start a calculation reads when its field sets its own"],
        blocks: &["datePart:FiscalYearPerField"],
        ..sheet(
            "Fiscal field calcs",
            Source::FiscalField,
            Form::Rows,
            &["Id"],
            FISCAL_FIELD,
        )
    },
    Sheet {
        assumptions: &[
            "the clock is the site's time zone (UTC by default) at query time",
            "NOW() has whole seconds",
        ],
        ..sheet("Clock", Source::Sunday, Form::Rows, &["Id"], CLOCK)
    },
    sheet(
        "Clock measures",
        Source::Sunday,
        Form::Measures,
        &["Id"],
        CLOCK,
    ),
    Sheet {
        assumptions: &["a FIXED COUNTD of text is case-sensitive"],
        ..sheet("Fixed", Source::Sunday, Form::Rows, &["Id", "G"], FIXED)
    },
    Sheet {
        assumptions: &[
            "PERCENTILE interpolates linearly between closest ranks",
            "a statistic of one row or of no non-null rows",
        ],
        ..sheet(
            "Statistics",
            Source::Sunday,
            Form::Aggregates,
            &["G"],
            STATISTICS,
        )
    },
    Sheet {
        assumptions: &[
            "MIN of a boolean is AND and MAX is OR",
            "MIN, MAX and ATTR of an all-null group are null",
            "ATTR over a group with both values",
        ],
        ..sheet(
            "Booleans",
            Source::Sunday,
            Form::Aggregates,
            &["G"],
            BOOLEANS,
        )
    },
    Sheet {
        assumptions: &[
            "ATTR of differing text shows *",
            "COUNTD and ATTR of text are case-sensitive",
        ],
        ..sheet(
            "Collation",
            Source::Sunday,
            Form::Aggregates,
            &["G"],
            COLLATION,
        )
    },
    Sheet {
        assumptions: &["MIN and MAX of text are case-sensitive"],
        blocks: &["dax:AGG MAX (text)", "dax:AGG MIN (text)"],
        ..sheet(
            "Collation order",
            Source::Sunday,
            Form::Aggregates,
            &["G"],
            COLLATION_ORDER,
        )
    },
    Sheet {
        assumptions: &["text equality is case-sensitive"],
        ..sheet(
            "Collation rows",
            Source::Sunday,
            Form::Rows,
            &["Id"],
            COLLATION_ROWS,
        )
    },
    sheet(
        "Running",
        Source::Sunday,
        Form::TableCalcs,
        &["Id"],
        RUNNING,
    ),
    sheet(
        "Windows",
        Source::Sunday,
        Form::TableCalcs,
        &["Id"],
        WINDOWS,
    ),
    Sheet {
        assumptions: &["ties rank in the order of the addressing field"],
        ..sheet(
            "Positions",
            Source::Sunday,
            Form::TableCalcs,
            &["Id"],
            POSITIONS,
        )
    },
];

/// The dashboard that shows every worksheet.
pub const DASHBOARD: &str = "Conformance";

/// The probes a worksheet shows, in order.
#[must_use]
pub fn probes(sheet: &Sheet) -> Vec<Probe> {
    sheet
        .probes
        .iter()
        .filter(|p| match sheet.form {
            Form::Measures => p.measure,
            Form::Rows => p.row,
            Form::Aggregates | Form::TableCalcs => true,
        })
        .copied()
        .collect()
}

/// The calculation's internal name for a probe as shown on `form`.
#[must_use]
pub fn calc_name(probe: &Probe, form: Form) -> String {
    match form {
        Form::Measures => format!("m_{}", probe.name),
        _ => format!("c_{}", probe.name),
    }
}

/// The calculation's caption for a probe as shown on `form`.
#[must_use]
pub fn caption(probe: &Probe, form: Form) -> String {
    match form {
        Form::Measures => format!("{} (measure)", probe.name),
        _ => probe.name.to_owned(),
    }
}

/// The formula of a probe as shown on `form`: over `MIN` (`ATTR` for text and booleans) of each
/// input for [`Form::Measures`], which on a group of one row has the row-level value.
#[must_use]
pub fn formula(probe: &Probe, form: Form) -> String {
    if form != Form::Measures {
        return probe.formula.to_owned();
    }
    let mut out = probe.formula.to_owned();
    for (name, datatype) in COLUMNS {
        let aggregate = if matches!(*datatype, "string" | "boolean") {
            "ATTR"
        } else {
            "MIN"
        };
        out = out.replace(&format!("[{name}]"), &format!("{aggregate}([{name}])"));
    }
    out
}

/// The input columns a formula reads, in [`COLUMNS`] order.
fn inputs(formula: &str) -> Vec<(&'static str, &'static str)> {
    COLUMNS
        .iter()
        .filter(|(name, _)| formula.contains(&format!("[{name}]")))
        .copied()
        .collect()
}

/// The inputs a worksheet shows on Rows after `by`: those its probes read.
#[must_use]
pub fn shown_inputs(sheet: &Sheet) -> Vec<&'static str> {
    if sheet.form != Form::Rows {
        return Vec::new();
    }
    COLUMNS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !sheet.by.contains(name))
        .filter(|name| {
            sheet
                .probes
                .iter()
                .any(|p| p.formula.contains(&format!("[{name}]")))
        })
        .collect()
}

fn datatype_of(name: &str) -> &'static str {
    COLUMNS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("string", |(_, t)| t)
}

fn is_measure_column(name: &str) -> bool {
    matches!(name, "X" | "Y" | "N" | "M")
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&apos;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// The role, type and instance suffix of a discrete dimension of `datatype`.
const fn dimension_kind(datatype: &str) -> (&'static str, &'static str) {
    match datatype.as_bytes() {
        b"string" | b"boolean" => ("nominal", "nk"),
        _ => ("ordinal", "ok"),
    }
}

/// The type and instance suffix of a measure of `datatype`.
const fn measure_kind(datatype: &str) -> (&'static str, &'static str) {
    match datatype.as_bytes() {
        b"string" | b"boolean" => ("nominal", "nk"),
        b"integer" | b"real" => ("quantitative", "qk"),
        _ => ("ordinal", "ok"),
    }
}

const fn remote_type(datatype: &str) -> u32 {
    match datatype.as_bytes() {
        b"integer" => 20,
        b"real" => 5,
        b"date" => 133,
        b"datetime" => 135,
        b"boolean" => 11,
        _ => 129,
    }
}

const fn default_aggregation(datatype: &str) -> &'static str {
    match datatype.as_bytes() {
        b"integer" | b"real" => "Sum",
        b"date" | b"datetime" => "Year",
        _ => "Count",
    }
}

/// An indenting XML writer: Tableau's two spaces per level, LF line ends.
struct Xml {
    out: String,
    depth: usize,
}

impl Xml {
    fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }
    fn open(&mut self, tag: &str) {
        self.line(&format!("<{tag}>"));
        self.depth += 1;
    }
    fn close(&mut self, name: &str) {
        self.depth -= 1;
        self.line(&format!("</{name}>"));
    }
    fn empty(&mut self, tag: &str) {
        self.line(&format!("<{tag} />"));
    }
    fn text(&mut self, name: &str, text: &str) {
        if text.is_empty() {
            self.empty(name);
        } else {
            self.line(&format!("<{name}>{}</{name}>", escape(text)));
        }
    }
}

/// A calculation shown on a worksheet: internal name, caption, formula, datatype, role, type
/// and whether it is a table calculation.
struct Calc {
    name: String,
    caption: String,
    formula: String,
    datatype: &'static str,
    role: &'static str,
    kind: &'static str,
    table_calc: bool,
}

fn calcs(sheet: &Sheet) -> Vec<Calc> {
    probes(sheet)
        .iter()
        .map(|probe| {
            let (role, kind) = if sheet.form == Form::Rows {
                ("dimension", dimension_kind(probe.datatype).0)
            } else {
                ("measure", measure_kind(probe.datatype).0)
            };
            Calc {
                name: calc_name(probe, sheet.form),
                caption: caption(probe, sheet.form),
                formula: formula(probe, sheet.form),
                datatype: probe.datatype,
                role,
                kind,
                table_calc: sheet.form == Form::TableCalcs,
            }
        })
        .collect()
}

fn input_column(x: &mut Xml, source: Source, name: &str) {
    let datatype = datatype_of(name);
    let (role, kind) = if is_measure_column(name) {
        ("measure", "quantitative")
    } else {
        ("dimension", dimension_kind(datatype).0)
    };
    let fiscal = match source.field_fiscal_start() {
        Some((column, month)) if column == name => format!(" fiscal-year-start='{month}'"),
        _ => String::new(),
    };
    x.empty(&format!(
        "column datatype='{datatype}'{fiscal} name='[{name}]' role='{role}' type='{kind}'"
    ));
}

/// The prefix of a date level's column instance name, as Tableau writes it (`yr:`, `tqr:`).
fn level_prefix(derivation: &str) -> &'static str {
    match derivation {
        "Year" => "yr",
        "Quarter" => "qr",
        "Month" => "mn",
        "Week" => "wk",
        "Weekday" => "wd",
        "Day" => "dy",
        "Year-Trunc" => "tyr",
        "Quarter-Trunc" => "tqr",
        "Month-Trunc" => "tmn",
        "Week-Trunc" => "twk",
        "Day-Trunc" => "tdy",
        _ => "none",
    }
}

/// The `<table-calc>` element of a table calculation down the table.
fn table_calc(x: &mut Xml, f: &Format) {
    x.empty(&format!(
        "table-calc ordering-type='{}'",
        f.get("table-calc-ordering")
    ));
}

fn calc_column(x: &mut Xml, f: &Format, calc: &Calc) {
    x.open(&format!(
        "column caption='{}' datatype='{}' name='[{}]' role='{}' type='{}'",
        escape(&calc.caption),
        calc.datatype,
        calc.name,
        calc.role,
        calc.kind
    ));
    let calculation = format!(
        "calculation class='tableau' formula='{}'",
        escape(&calc.formula)
    );
    if calc.table_calc && f.is("table-calc-placement", "both") {
        x.open(&calculation);
        table_calc(x, f);
        x.close("calculation");
    } else {
        x.empty(&calculation);
    }
    x.close("column");
}

/// One column's metadata record: remote name, local name, the relation it belongs to, ordinal
/// type, and optional text collation.
fn metadata_record(
    x: &mut Xml,
    f: &Format,
    (remote, local, parent): (&str, &str, &str),
    ordinal: usize,
    datatype: &str,
    text_collation: Option<&str>,
) {
    x.open("metadata-record class='column'");
    x.text("remote-name", remote);
    if f.yes("remote-types") {
        x.text("remote-type", &remote_type(datatype).to_string());
    }
    x.text("local-name", &format!("[{local}]"));
    x.text("parent-name", &format!("[{parent}]"));
    x.text("remote-alias", remote);
    x.text("ordinal", &ordinal.to_string());
    x.text("local-type", datatype);
    x.text("aggregation", default_aggregation(datatype));
    x.text("contains-null", "true");
    if let Some(collation) = text_collation.filter(|_| datatype == "string") {
        x.empty(&format!("collation flag='0' name='{}'", escape(collation)));
    }
    x.close("metadata-record");
}

fn metadata_records(x: &mut Xml, f: &Format, parent: &str) {
    for (ordinal, (name, datatype)) in COLUMNS.iter().enumerate() {
        metadata_record(x, f, (name, name, parent), ordinal, datatype, None);
    }
}

/// The text file connection's `capability` record for the relation named `parent`.
fn capability_record(x: &mut Xml, f: &Format, parent: &str) {
    if !f.yes("capability-record") {
        return;
    }
    x.open("metadata-record class='capability'");
    x.empty("remote-name");
    x.text("remote-type", "0");
    x.text("parent-name", &format!("[{parent}]"));
    x.empty("remote-alias");
    x.text("aggregation", "Count");
    x.text("contains-null", "true");
    x.open("attributes");
    for (attribute, value) in [
        ("character-set", "UTF-8"),
        ("collation", "en_US"),
        ("field-delimiter", ","),
        ("header-row", "true"),
        ("locale", "en_US"),
        ("single-char", ""),
    ] {
        x.line(&format!(
            "<attribute datatype='string' name='{attribute}'>&quot;{}&quot;</attribute>",
            escape(value)
        ));
    }
    x.close("attributes");
    x.close("metadata-record");
}

/// The text file connection named `name` to the CSV files in `Data/conformance`.
fn textscan_connection(x: &mut Xml, name: &str) {
    x.open("named-connections");
    x.open(&format!(
        "named-connection caption='conformance' name='{name}'"
    ));
    x.empty("connection class='textscan' directory='Data/conformance' workgroup-auth-mode='as-is'");
    x.close("named-connection");
    x.close("named-connections");
}

/// A connection to the `.hyper` file `dbname` itself, named `name` (option `connection=hyper`).
fn hyper_connection(x: &mut Xml, name: &str, dbname: &str) {
    x.open("named-connections");
    x.open(&format!(
        "named-connection caption='{}' name='{name}'",
        dbname
            .rsplit('/')
            .next()
            .unwrap_or(dbname)
            .trim_end_matches(".hyper")
    ));
    x.empty(&format!(
        "connection class='hyper' dbname='{dbname}' default-settings='yes' schema='Extract' \
         tablename='Extract'"
    ));
    x.close("named-connection");
    x.close("named-connections");
}

/// The extract's connection element, with or without the attributes Desktop writes.
fn extract_connection(f: &Format, dbname: &str) -> String {
    if f.yes("extract-attributes") {
        format!(
            "connection class='hyper' dbname='{dbname}' default-settings='yes' schema='Extract' \
             tablename='Extract' update-time='01/01/2026 12:00:00 AM'"
        )
    } else {
        format!("connection class='hyper' dbname='{dbname}' schema='Extract' tablename='Extract'")
    }
}

fn datasource(x: &mut Xml, f: &Format, source: Source) {
    let name = source.name();
    let hyper = f.is("connection", "hyper");
    let connection = if hyper {
        format!("hyper.{}", name.trim_start_matches("federated."))
    } else {
        "textscan.conformance".to_owned()
    };
    x.open(&format!(
        "datasource caption='{}' inline='true' name='{name}' version='{}'",
        source.caption(),
        f.get("version")
    ));
    x.open("connection class='federated'");
    if hyper {
        hyper_connection(x, &connection, source.extract());
        x.empty(&format!(
            "relation connection='{connection}' name='Extract' table='[Extract].[Extract]' \
             type='table'"
        ));
        x.open("metadata-records");
        metadata_records(x, f, "Extract");
    } else {
        textscan_connection(x, &connection);
        x.open(&format!(
            "relation connection='{connection}' name='{CSV}' table='[conformance#csv]' \
             type='table'"
        ));
        x.open("columns character-set='UTF-8' header='yes' locale='en_US' separator=','");
        for (ordinal, (column, datatype)) in COLUMNS.iter().enumerate() {
            x.empty(&format!(
                "column datatype='{datatype}' name='{column}' ordinal='{ordinal}'"
            ));
        }
        x.close("columns");
        x.close("relation");
        x.open("metadata-records");
        capability_record(x, f, CSV);
        metadata_records(x, f, CSV);
    }
    x.close("metadata-records");
    x.close("connection");
    x.empty("aliases enabled='yes'");
    let mut columns: Vec<(String, Option<Calc>)> = COLUMNS
        .iter()
        .map(|(n, _)| ((*n).to_owned(), None))
        .collect();
    for sheet in SHEETS.iter().filter(|s| s.source == source) {
        for calc in calcs(sheet) {
            if !columns.iter().any(|(n, _)| *n == calc.name) {
                columns.push((calc.name.clone(), Some(calc)));
            }
        }
    }
    columns.sort_by(|a, b| a.0.cmp(&b.0));
    for (column, calc) in &columns {
        match calc {
            Some(calc) => calc_column(x, f, calc),
            None => input_column(x, source, column),
        }
    }
    let date_options = |x: &mut Xml| {
        if let Some(options) = source.date_options(f) {
            x.empty(&options);
        }
    };
    if f.is("date-options-position", "before-extract") {
        date_options(x);
    }
    if !hyper {
        x.open("extract count='-1' enabled='true' units='records'");
        x.open(&extract_connection(f, source.extract()));
        x.empty("relation name='Extract' table='[Extract].[Extract]' type='table'");
        x.open("metadata-records");
        metadata_records(x, f, "Extract");
        x.close("metadata-records");
        x.close("connection");
        x.close("extract");
    }
    x.empty("layout dim-ordering='alphabetic' measure-ordering='alphabetic' show-structure='true'");
    if f.is("date-options-position", "after-layout") {
        date_options(x);
    }
    x.close("datasource");
}

/// A column instance: (instance name, column, derivation, type, is a table calculation).
type Instance = (String, String, &'static str, &'static str, bool);

fn worksheet(x: &mut Xml, f: &Format, sheet: &Sheet) {
    let ds = sheet.source.name();
    let calcs = calcs(sheet);
    let mut instances: Vec<Instance> = Vec::new();
    let mut rows: Vec<String> = Vec::new();
    let mut text: Vec<String> = Vec::new();
    let dimension = |name: &str, datatype: &str| -> Instance {
        let (kind, short) = dimension_kind(datatype);
        (
            format!("none:{name}:{short}"),
            name.to_owned(),
            "None",
            kind,
            false,
        )
    };
    for name in sheet.by.iter().copied().chain(shown_inputs(sheet)) {
        let instance = dimension(name, datatype_of(name));
        rows.push(format!("[{ds}].[{}]", instance.0));
        instances.push(instance);
    }
    for (derivation, column) in sheet.levels {
        let instance = (
            format!("{}:{column}:ok", level_prefix(derivation)),
            (*column).to_owned(),
            *derivation,
            "ordinal",
            false,
        );
        rows.push(format!("[{ds}].[{}]", instance.0));
        instances.push(instance);
    }
    for calc in &calcs {
        if sheet.form == Form::Rows {
            let instance = dimension(&calc.name, calc.datatype);
            rows.push(format!("[{ds}].[{}]", instance.0));
            instances.push(instance);
        } else {
            let (kind, short) = measure_kind(calc.datatype);
            let instance = (
                format!("usr:{}:{short}", calc.name),
                calc.name.clone(),
                "User",
                kind,
                calc.table_calc,
            );
            text.push(format!("[{ds}].[{}]", instance.0));
            instances.push(instance);
        }
    }
    let mut read: Vec<&str> = sheet.by.to_vec();
    for (_, column) in sheet.levels {
        if !read.contains(column) {
            read.push(column);
        }
    }
    for calc in &calcs {
        for (name, _) in inputs(&calc.formula) {
            if !read.contains(&name) {
                read.push(name);
            }
        }
    }
    read.sort_unstable();
    instances.sort_by(|a, b| a.0.cmp(&b.0));

    x.open(&format!("worksheet name='{}'", escape(sheet.name)));
    x.open("table");
    x.open("view");
    x.open("datasources");
    x.empty(&format!(
        "datasource caption='{}' name='{ds}'",
        sheet.source.caption()
    ));
    x.close("datasources");
    x.open(&format!("datasource-dependencies datasource='{ds}'"));
    let mut columns: Vec<(String, Option<&Calc>)> = read
        .iter()
        .map(|n| ((*n).to_owned(), None))
        .chain(calcs.iter().map(|c| (c.name.clone(), Some(c))))
        .collect();
    columns.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, calc) in &columns {
        match calc {
            Some(calc) => calc_column(x, f, calc),
            None => input_column(x, sheet.source, name),
        }
    }
    for (name, column, derivation, kind, is_table_calc) in &instances {
        let tag = format!(
            "column-instance column='[{column}]' derivation='{derivation}' name='[{name}]' \
             pivot='key' type='{kind}'"
        );
        if *is_table_calc {
            x.open(&tag);
            table_calc(x, f);
            x.close("column-instance");
        } else {
            x.empty(&tag);
        }
    }
    x.close("datasource-dependencies");
    x.empty("aggregation value='true'");
    x.close("view");
    x.empty("style");
    x.open("panes");
    x.open(&pane_tag(f, ""));
    x.open("view");
    x.empty("breakdown value='auto'");
    x.close("view");
    x.empty(if text.is_empty() {
        "mark class='Automatic'"
    } else {
        "mark class='Text'"
    });
    if !text.is_empty() {
        x.open("encodings");
        for column in &text {
            x.empty(&format!("text column='{column}'"));
        }
        x.close("encodings");
    }
    x.close("pane");
    x.close("panes");
    let shelf = match rows.as_slice() {
        [one] => one.clone(),
        many => format!("({})", many.join(" / ")),
    };
    x.text("rows", &shelf);
    x.empty("cols");
    x.close("table");
    x.close("worksheet");
}

/// A pane's opening tag with `attributes` (each with a leading space).
fn pane_tag(f: &Format, attributes: &str) -> String {
    let relaxation = if f.yes("selection-relaxation") {
        " selection-relaxation-option='selection-relaxation-allow'"
    } else {
        ""
    };
    format!("pane{attributes}{relaxation}")
}

/// A dashboard named `name` showing `sheets` one above another, and the windows: one per
/// worksheet and the dashboard's, maximized.
fn dashboard_and_windows(x: &mut Xml, f: &Format, name: &str, sheets: &[&str]) {
    x.open("dashboards");
    x.open(&format!("dashboard name='{}'", escape(name)));
    x.empty("style");
    x.empty("size maxheight='4000' maxwidth='1600' minheight='4000' minwidth='1600'");
    x.open("zones");
    x.open(&format!(
        "zone h='100000' id='1' type-v2='{}' w='100000' x='0' y='0'",
        f.get("dashboard-layout")
    ));
    let height = 100_000 / sheets.len().max(1);
    for (i, sheet) in sheets.iter().enumerate() {
        x.empty(&format!(
            "zone h='{height}' id='{}' name='{}' w='100000' x='0' y='{}'",
            i + 2,
            escape(sheet),
            i * height
        ));
    }
    x.close("zone");
    x.close("zones");
    x.close("dashboard");
    x.close("dashboards");
    x.open("windows source-height='30'");
    for sheet in sheets {
        x.empty(&format!(
            "window class='worksheet' name='{}'",
            escape(sheet)
        ));
    }
    x.empty(&format!(
        "window class='dashboard' maximized='true' name='{}'",
        escape(name)
    ));
    x.close("windows");
}

/// The XML declaration and the workbook's opening tag.
fn workbook_open(f: &Format) -> Xml {
    let mut x = Xml {
        out: String::from("<?xml version='1.0' encoding='utf-8' ?>\n\n"),
        depth: 0,
    };
    let version = f.get("version");
    x.open(&format!(
        "workbook original-version='{version}' source-build='{}' source-platform='win' \
         version='{version}' xmlns:user='http://www.tableausoftware.com/xml/user'",
        escape(f.get("source-build"))
    ));
    x
}

/// The workbook document, in the committed form.
#[must_use]
pub fn workbook_xml() -> String {
    workbook_xml_with(&Format::default())
}

/// The workbook document, with the format's guesses.
#[must_use]
pub fn workbook_xml_with(f: &Format) -> String {
    let mut x = workbook_open(f);
    x.open("datasources");
    for source in Source::ALL {
        datasource(&mut x, f, source);
    }
    x.close("datasources");
    x.open("worksheets");
    for sheet in SHEETS {
        worksheet(&mut x, f, sheet);
    }
    x.close("worksheets");
    let names: Vec<&str> = SHEETS.iter().map(|s| s.name).collect();
    dashboard_and_windows(&mut x, f, DASHBOARD, &names);
    x.close("workbook");
    x.out
}

fn csv_field(value: Option<&str>, datatype: &str) -> String {
    match value {
        None => String::new(),
        Some(v) if datatype == "string" => format!("\"{}\"", v.replace('"', "\"\"")),
        Some(v) => v.to_owned(),
    }
}

/// The rows as CSV: a header, text quoted, null an empty unquoted field.
#[must_use]
pub fn csv() -> String {
    let rows: Vec<&[Option<&str>]> = ROWS.iter().map(|r| &r[..]).collect();
    csv_of(COLUMNS, &rows)
}

/// Rows of `columns` as CSV: a header, text quoted, null an empty unquoted field.
fn csv_of(columns: &[(&str, &str)], rows: &[&[Option<&str>]]) -> String {
    let mut out = String::new();
    let header: Vec<&str> = columns.iter().map(|(n, _)| *n).collect();
    out.push_str(&header.join(","));
    out.push('\n');
    for row in rows {
        let fields: Vec<String> = row
            .iter()
            .zip(columns)
            .map(|(v, (_, t))| csv_field(*v, t))
            .collect();
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    out
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A table of a package's data, by name: its columns (name and type) and rows.
struct Data<'a> {
    name: &'a str,
    columns: &'a [(&'a str, &'a str)],
    rows: Vec<&'a [Option<&'a str>]>,
}

/// An extract of a package: its data source, its file in the package, and its tables in the
/// `Extract` schema, each with the name of the [`Data`] it holds.
struct PackageExtract<'a> {
    datasource: &'a str,
    file: &'a str,
    tables: Vec<(String, &'a str)>,
}

/// What `build_twbx.py` reads to package a workbook: the extracts' data, where each extract
/// goes, the text collation and the CSV files packaged beside them (option `package-csv`).
fn package_json(
    workbook: &str,
    f: &Format,
    data: &[Data<'_>],
    extracts: &[PackageExtract<'_>],
    csvs: &[&str],
) -> String {
    let mut out = String::from("{\n");
    let _ = writeln!(out, "  \"workbook\": {},", json_string(workbook));
    let _ = writeln!(
        out,
        "  \"collation\": {},",
        json_string(f.get("extract-collation"))
    );
    let files: Vec<String> = if f.yes("package-csv") {
        csvs.iter()
            .map(|c| {
                format!(
                    "    {{ \"from\": {}, \"to\": {} }}",
                    json_string(c),
                    json_string(&format!("Data/conformance/{c}"))
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    if files.is_empty() {
        out.push_str("  \"files\": [],\n");
    } else {
        let _ = writeln!(out, "  \"files\": [\n{}\n  ],", files.join(",\n"));
    }
    out.push_str("  \"extracts\": [\n");
    let extracts: Vec<String> = extracts
        .iter()
        .map(|e| {
            let tables: Vec<String> = e
                .tables
                .iter()
                .map(|(table, data)| {
                    format!(
                        "{{ \"name\": {}, \"data\": {} }}",
                        json_string(table),
                        json_string(data)
                    )
                })
                .collect();
            format!(
                "    {{ \"datasource\": {}, \"file\": {}, \"tables\": [{}] }}",
                json_string(e.datasource),
                json_string(e.file),
                tables.join(", ")
            )
        })
        .collect();
    out.push_str(&extracts.join(",\n"));
    out.push_str("\n  ],\n  \"data\": {\n");
    let data: Vec<String> = data
        .iter()
        .map(|d| {
            let columns: Vec<String> = d
                .columns
                .iter()
                .map(|(n, t)| {
                    format!(
                        "        {{ \"name\": {}, \"type\": {} }}",
                        json_string(n),
                        json_string(t)
                    )
                })
                .collect();
            let rows: Vec<String> = d
                .rows
                .iter()
                .map(|row| {
                    let values: Vec<String> = row
                        .iter()
                        .zip(d.columns)
                        .map(|(v, (_, t))| match (v, *t) {
                            (None, _) => "null".to_owned(),
                            (Some(v), "integer" | "real" | "boolean") => (*v).to_owned(),
                            (Some(v), _) => json_string(v),
                        })
                        .collect();
                    format!("        [{}]", values.join(", "))
                })
                .collect();
            let rows = if rows.is_empty() {
                "[]".to_owned()
            } else {
                format!("[\n{}\n      ]", rows.join(",\n"))
            };
            format!(
                "    {}: {{\n      \"columns\": [\n{}\n      ],\n      \"rows\": {rows}\n    }}",
                json_string(d.name),
                columns.join(",\n")
            )
        })
        .collect();
    out.push_str(&data.join(",\n"));
    out.push_str("\n  }\n}\n");
    out
}

/// The columns, rows and extracts as JSON, for the Hyper builder (`build_twbx.py`).
#[must_use]
pub fn spec_json() -> String {
    spec_json_with(&Format::default())
}

/// [`spec_json`] with the format's packaging options.
#[must_use]
pub fn spec_json_with(f: &Format) -> String {
    let data = Data {
        name: "conformance",
        columns: COLUMNS,
        rows: ROWS.iter().map(|r| &r[..]).collect(),
    };
    let extracts: Vec<PackageExtract<'_>> = Source::ALL
        .iter()
        .map(|s| PackageExtract {
            datasource: s.name(),
            file: s.extract(),
            tables: vec![("Extract".to_owned(), "conformance")],
        })
        .collect();
    package_json(WORKBOOK, f, &[data], &extracts, &[CSV])
}

/// The coverage table: per worksheet, its form, the function-table rows its probes exercise
/// and the assumptions its capture verifies, as Markdown.
#[must_use]
pub fn coverage_markdown() -> String {
    let mut out = String::from(
        "# Conformance workbook coverage\n\n\
         Generated by `cargo xtask conformance write`; do not edit. Each worksheet, once \
         captured, verifies the function-table rows its probes exercise and the stated \
         assumptions.\n\n\
         | Worksheet | Data source | Form | Function-table rows | Assumptions | Expected |\n\
         |---|---|---|---|---|---|\n",
    );
    for sheet in SHEETS {
        let mut keys: Vec<&str> = Vec::new();
        for p in probes(sheet) {
            if !p.key.is_empty() && !keys.contains(&p.key) {
                keys.push(p.key);
            }
        }
        let expected = if sheet.blocks.is_empty() {
            "plans".to_owned()
        } else {
            format!("blocks: `{}`", sheet.blocks.join("`, `"))
        };
        let _ = writeln!(
            out,
            "| {} | {} | {:?} | {} | {} | {} |",
            sheet.name,
            sheet.source.caption(),
            sheet.form,
            keys.join(", "),
            sheet.assumptions.join("; "),
            expected
        );
    }
    for sibling in siblings::SIBLINGS {
        out.push('\n');
        out.push_str(&siblings::coverage_markdown(sibling));
    }
    out.push_str(
        "\n## Format guesses\n\n\
         What the generator guesses about Tableau's file format, each a named option. The \
         committed files use the defaults; `cargo xtask conformance write --out <dir> --option \
         <name>` writes every workbook with the next value, `--option <name>=<value>` with \
         any.\n\n",
    );
    out.push_str(&options_markdown());
    out
}

/// The generated files: name and contents. `cargo xtask conformance write` writes them.
#[must_use]
pub fn files() -> Vec<(&'static str, String)> {
    files_with(&Format::default())
}

/// The generated files with the format's guesses: the conformance workbook's, then each
/// sibling workbook's ([`siblings::SIBLINGS`]).
#[must_use]
pub fn files_with(f: &Format) -> Vec<(&'static str, String)> {
    let mut out = vec![
        (WORKBOOK, workbook_xml_with(f)),
        (CSV, csv()),
        (SPEC, spec_json_with(f)),
        (COVERAGE, coverage_markdown()),
    ];
    for sibling in siblings::SIBLINGS {
        out.extend(siblings::files(sibling, f));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_are_deterministic() {
        assert_eq!(files(), files());
    }

    #[test]
    fn probe_names_are_unique_per_data_source() {
        for source in Source::ALL {
            let mut seen: Vec<String> = Vec::new();
            for sheet in SHEETS.iter().filter(|s| s.source == source) {
                for probe in probes(sheet) {
                    let name = calc_name(&probe, sheet.form);
                    let same = SHEETS
                        .iter()
                        .filter(|s| s.source == source)
                        .flat_map(|s| s.probes.iter())
                        .filter(|q| q.name == probe.name)
                        .all(|q| q.formula == probe.formula);
                    assert!(same, "{name}: one name, two formulas");
                    if !seen.contains(&name) {
                        seen.push(name);
                    }
                }
            }
        }
    }

    #[test]
    fn every_row_has_a_value_per_column() {
        for row in ROWS {
            assert_eq!(row.len(), COLUMNS.len());
        }
        let ids: Vec<&str> = ROWS.iter().filter_map(|r| r[0]).collect();
        assert_eq!(ids.len(), ROWS.len(), "every row has an Id");
    }
}
