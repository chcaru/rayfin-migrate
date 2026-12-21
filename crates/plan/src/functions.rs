//! The function mapping table: one row per Tableau operator, function or aggregation the
//! planner translates, with its Spark SQL and DAX forms and their behaviour against Tableau's.
//!
//! The table is the single place where support is decided. The translator turns a Tableau
//! construct into a plan node only when it has a row here; each emitter emits a node only when
//! the row names a form for its engine ([`supported`]). Everything else is reported as
//! unsupported ([`crate::codes::UNSUPPORTED_FUNCTION`]), never approximated.
//!
//! "Null" below means Tableau's null, Spark's `NULL` and DAX's `BLANK()`. DAX treats `BLANK()`
//! as zero or the empty string in arithmetic and comparisons, so the DAX forms guard nullable
//! operands explicitly; the guard is written only when the operand can be null.

use rfm_ir::plan::{BinaryOperator, ExprNode, ScalarFunction, TypedExpr, UnaryOperator};
use rfm_ir::semantic::{AggregateFunction, DatePart};

pub use crate::expr::{Support, support};

/// A query engine the plan is emitted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Engine {
    /// Spark SQL, for derived columns.
    Spark,
    /// DAX, for measures, filters and level-of-detail values computed in the query.
    Dax,
}

/// One row of the mapping table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mapping {
    /// The key plan nodes map to (see [`key`]).
    pub key: &'static str,
    /// The Tableau form.
    pub tableau: &'static str,
    /// The Spark SQL form, when verified.
    pub spark: Option<&'static str>,
    /// The DAX form, when verified.
    pub dax: Option<&'static str>,
    /// Null, type and edge-case behaviour in Tableau and in both engines.
    pub semantics: &'static str,
}

/// The table, sorted by key.
pub const MAPPINGS: &[Mapping] = &[
    Mapping {
        key: "ABS",
        tableau: "ABS(n)",
        spark: Some("abs(n)"),
        dax: Some("ABS(n)"),
        semantics: "Null in, null out in all three; the type is kept (integer stays integer). \
            Not verified against Tableau.",
    },
    Mapping {
        key: "ACOS",
        tableau: "ACOS(n)",
        spark: Some("CASE WHEN abs(n) <= 1 THEN acos(n) END"),
        dax: Some("IF(ABS(n) > 1, BLANK(), ACOS(n)), guarded"),
        semantics: "Radians, real. Outside [-1, 1] Spark gives NaN and DAX an error; the \
            forms give null, which is assumed to be Tableau's result. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "AGG ATTR",
        tableau: "ATTR(x)",
        spark: None,
        dax: Some("IF(MIN(c) = MAX(c), MIN(c))"),
        semantics: "Tableau: the value when every non-null value of the group is the same, \
            otherwise `*`. DAX: MIN and MAX ignore blanks and IF without else gives BLANK(), so \
            a mixed group is blank and an all-null group is blank; how the oracle's summary \
            data shows `*` is not established (no capture holds a mixed group), and G1 fails \
            on such a cell rather than passing. Text: DAX MIN, MAX and = ignore case, so a \
            group whose values differ only in case is one value in DAX and `*` in Tableau (the \
            collation risk in the roadmap; G1 classes it textNormalization); no gated group \
            has values that differ only in case, so that case is not verified; a worksheet \
            that shows the text of a staged column with such values blocks (caseVariants) \
            under either collation. Of a value under \
            a condition (`ATTR(IF c THEN x END)`), the same over the rows c keeps, inside \
            CALCULATE (P6, L5). Verified \
            against Tableau (lod and drill, numbers; drill, text; kpi, dates; kpi, an integer \
            under a condition on a FIXED value after a context filter, in six filter states).",
    },
    Mapping {
        key: "AGG ATTR (boolean)",
        tableau: "ATTR(b)",
        spark: None,
        dax: Some(
            "VAR lo = MINX(VALUES(c), code) VAR hi = MAXX(VALUES(c), code) RETURN \
            FILTER({hi = 1}, NOT(ISBLANK(hi)) && lo = hi), code = IF(c, 1, 0), guarded",
        ),
        semantics: "The value when every non-null value of the group is the same, else `*` \
            (Tableau); null for a group that is all null. DAX's MIN, MAX, MINX and MAXX refuse \
            booleans, so the form ranks each distinct value by its code (1 for true, 0 for \
            false, blank for null) and returns the boolean as one value the way every DAX \
            boolean that can be null is returned (see BOOLEAN (null)). A mixed group is blank, \
            as for ATTR (and fails G1 rather than passing). The iteration is over the \
            column's distinct values, at most three, not over rows. The same form, and that of \
            AGG MIN (boolean) and AGG MAX (boolean), inside CALCULATE when the value is taken \
            under a condition on parameters or the clock (P6) or on a value of the query (L5): \
            a plain MIN, MAX or comparison of the boolean column there is refused by DAX. Groups \
            that are mixed or all null, plain and under a condition on the clock, are covered \
            by the cross-engine check only. Verified against Tableau \
            (drill, groups of one value, true and false).",
    },
    Mapping {
        key: "AGG AVG",
        tableau: "AVG(n)",
        spark: Some("avg(n)"),
        dax: Some("AVERAGE(c)"),
        semantics: "Nulls are ignored; the mean of no values is null (Spark) or BLANK() (DAX). \
            The result is real in all three, also for integer input. Numbers only: Tableau's AVG of a \
            date is a date, which no form here states. Verified against Tableau (lod; kpi \
            and seattle, integers).",
    },
    Mapping {
        key: "AGG COUNT",
        tableau: "COUNT(x)",
        spark: Some("count(x)"),
        dax: Some("COALESCE(COUNTA(c), 0)"),
        semantics: "Counts non-null values; zero when there are none. DAX COUNTA counts non-blank \
            values of any type (COUNT rejects booleans) and returns BLANK() for none, hence \
            COALESCE. Integer. Verified against Tableau (kpi, text).",
    },
    Mapping {
        key: "AGG COUNTD",
        tableau: "COUNTD(x)",
        spark: Some("count(DISTINCT x)"),
        dax: Some("COALESCE(DISTINCTCOUNTNOBLANK(c), 0)"),
        semantics: "Counts distinct non-null values; zero when there are none. DISTINCTCOUNT \
            would count BLANK() as a value, hence the NOBLANK form. Integer. Numbers, dates \
            and booleans; text has its own row (AGG COUNTD (text)). Verified against Tableau \
            (drill, integers).",
    },
    Mapping {
        key: "AGG COUNTD (text)",
        tableau: "COUNTD(s)",
        spark: Some("count(DISTINCT s)"),
        dax: Some("COALESCE(DISTINCTCOUNTNOBLANK(c), 0)"),
        semantics: "As AGG COUNTD, with distinctness by collation. Tableau compares by the \
            collation the workbook declares for the column (its metadata record; Tableau's \
            default, tertiary, when none): binary and tertiary ones keep values that differ \
            only in case apart, LEN_RUS_S2 and the other secondary ones count them once, a \
            primary one (S1) also counts values that differ only in accents once. Spark \
            compares exactly (the staged copy is binary); the model ignores case and compares \
            accents. Each form is used only where it agrees, which the caseVariants rule \
            decides from the staged copy's statistics (distinct values against distinct \
            lower-cased values): Spark where the collation keeps case apart or the column has \
            no case variants; DAX, over a copy of the column, where the collation ignores case \
            or the column has no case variants; a primary collation blocks \
            (collation:accentInsensitive) unless the staged copy holds no value outside \
            printable ASCII (nonAsciiCount, statistics:missing when not counted), when it is \
            treated as the secondary one, as do variants or unknown counts (caseVariants, \
            statistics:missing). Unguarded: a \
            tertiary collation counts canonically equivalent spellings (a precomposed and a \
            decomposed accent) and code points ICU ignores as one, Spark as two. Integer. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "AGG MAX",
        tableau: "MAX(x)",
        spark: Some("max(x)"),
        dax: Some("MAX(c)"),
        semantics: "Nulls are ignored; null for no values. Numbers and dates only (text order \
            depends on collation). Not verified against Tableau.",
    },
    Mapping {
        key: "AGG MAX (boolean)",
        tableau: "MAX(b)",
        spark: Some("max(b)"),
        dax: Some(
            "VAR hi = MAXX(VALUES(c), code) RETURN FILTER({hi = 1}, NOT(ISBLANK(hi))), \
            code = IF(c, 1, 0), guarded",
        ),
        semantics: "True when any non-null value is true, false when all are false (false \
            orders before true; Tableau's MAX of a boolean is OR); nulls are ignored; null for \
            a group that is all null or empty. Spark orders booleans the same way. DAX's MAX \
            and MAXX refuse booleans, hence the code (1 for true, 0 for false, blank for null) \
            over the column's distinct values, at most three, not over rows; the result is \
            returned as every DAX boolean that can be null is (see BOOLEAN (null)). Verified \
            against Tableau (hr, on groups of one true or one false value, in a union of \
            grains that carries the boolean as its code; the order of false before true is \
            verified only through the Spark window form of MAX of a boolean).",
    },
    Mapping {
        key: "AGG MAX (text)",
        tableau: "MAX(s)",
        spark: None,
        dax: Some("VAR r = MAX(rank) RETURN IF(ISBLANK(r), BLANK(), CALCULATE(MIN(c), rank = r))"),
        semantics: "As AGG MIN (text), with the last value in the collation's order: the \
            maximum of the rank column, then the text at that rank. Verified against Tableau \
            (a public workbook's capture of 8,280 marks, MAX of a text column under a \
            condition, one value per mark: four-digit years and the empty text, which the form \
            keeps apart from null; the order between different values is not exercised).",
    },
    Mapping {
        key: "AGG MEDIAN",
        tableau: "MEDIAN(n)",
        spark: Some("percentile(n, 0.5)"),
        dax: Some("MEDIAN(c)"),
        semantics: "Nulls are ignored; null for no values; an even count gives the mean of the \
            two middle values in all three (Spark's exact percentile interpolates; \
            percentile_approx would not). Real. Numbers only. Not over a level-of-detail value \
            (it would need an iterator). Not verified against Tableau.",
    },
    Mapping {
        key: "AGG MIN",
        tableau: "MIN(x)",
        spark: Some("min(x)"),
        dax: Some("MIN(c)"),
        semantics: "Nulls are ignored; null for no values. Numbers and dates only (text order \
            depends on collation). Not verified against Tableau.",
    },
    Mapping {
        key: "AGG MIN (boolean)",
        tableau: "MIN(b)",
        spark: Some("min(b)"),
        dax: Some(
            "VAR lo = MINX(VALUES(c), code) RETURN FILTER({lo = 1}, NOT(ISBLANK(lo))), \
            code = IF(c, 1, 0), guarded",
        ),
        semantics: "As AGG MAX (boolean) with the order reversed: false when any non-null value \
            is false (Tableau's MIN of a boolean is AND), true when all are true, null for a \
            group that is all null or empty. Not verified against Tableau.",
    },
    Mapping {
        key: "AGG MIN (text)",
        tableau: "MIN(s)",
        spark: None,
        dax: Some("VAR r = MIN(rank) RETURN IF(ISBLANK(r), BLANK(), CALCULATE(MIN(c), rank = r))"),
        semantics: "The first value in the order of the collation the workbook declares for \
            the column; nulls are ignored; null for no values. The model's own MIN of text \
            orders by the model's collation, so the DAX form takes the minimum of the column's \
            rank column (ColumnDefinition::Rank: a dense rank by the Spark collation that \
            orders as the declared one does, null for a null value) and returns the text at \
            that rank. Only over a staged text column of the worksheet's table with a declared \
            collation that has a Spark equivalent (names::spark_collation), aggregated \
            directly, under a condition, or as a level-of-detail value constant over the \
            view's cell; anything else blocks as dax:AGG MIN (text), naming why. Values the \
            collation counts as one share a rank and are one member of the model: where the \
            collation keeps case apart and the column has values that differ only in case the \
            worksheet blocks (caseVariants), and a primary collation blocks \
            (collation:accentInsensitive) unless the staged copy holds no value outside \
            printable ASCII. Where the collation ignores case and the column has values that \
            differ only in case the worksheet blocks too (caseVariants): Tableau returns the \
            spelling of the mark's own rows, the model one spelling of the member. No Spark form: \
            Spark's min of text compares bytes. Verified against Tableau (a public workbook's \
            capture of 2,940 marks, MIN of a text column compared with a literal by EXACT \
            inside a label, one value per mark; the order between different values is not \
            exercised).",
    },
    Mapping {
        key: "AGG PERCENTILE",
        tableau: "PERCENTILE(n, p)",
        spark: Some("percentile(n, p)"),
        dax: Some("IF(COUNT(c) = 0, BLANK(), PERCENTILE.INC(c, p))"),
        semantics: "p is a numeric constant in [0, 1] (Tableau requires a constant; anything \
            else blocks as aggregate:PERCENTILE). Nulls are ignored; null for no values. The \
            value at rank 1 + p(n - 1) of the sorted non-null values, interpolating linearly \
            between neighbours: DAX PERCENTILE.INC and Spark's exact percentile both compute \
            that (PERCENTILE.EXC and percentile_approx do not); 0 is the minimum, 1 the \
            maximum, one value is itself for every p. DAX is guarded for an empty group. Real. \
            Numbers only. Not over a level-of-detail value, and in DAX not of a condition on \
            parameters (it would need the column form inside CALCULATE, not yet written). \
            Tableau's interpolation is assumed to be Hyper's PERCENTILE_CONT (linear), which \
            is what the documentation's MEDIAN implies but does not state. On a data source \
            Tableau does not read from a Hyper file it blocks as PERCENTILE(live): the mapping \
            assumes Hyper's results, which were not observed on any data source. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "AGG STDEV",
        tableau: "STDEV(n)",
        spark: Some("stddev_samp(n)"),
        dax: Some("IF(COUNT(c) < 2, BLANK(), STDEV.S(c))"),
        semantics: "The sample standard deviation of the non-null values; null for fewer than \
            two (Spark 3 returns NULL there; DAX STDEV.S errors, hence the guard). Real. \
            Numbers only. Not over a level-of-detail value. Not verified against Tableau.",
    },
    Mapping {
        key: "AGG STDEVP",
        tableau: "STDEVP(n)",
        spark: Some("stddev_pop(n)"),
        dax: Some("IF(COUNT(c) = 0, BLANK(), STDEV.P(c))"),
        semantics: "The population standard deviation of the non-null values; null for none, \
            zero for one. Real. Numbers only. Not over a level-of-detail value. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "AGG SUM",
        tableau: "SUM(n)",
        spark: Some("sum(n)"),
        dax: Some("SUM(c)"),
        semantics: "Nulls are ignored; null (BLANK()) when every value is null or there are no \
            rows. Integer input gives an integer. Numbers only (DAX SUM of a date column is a \
            number of days). Verified against Tableau (lod, drill, kpi, seattle and window).",
    },
    Mapping {
        key: "AGG VAR",
        tableau: "VAR(n)",
        spark: Some("var_samp(n)"),
        dax: Some("IF(COUNT(c) < 2, BLANK(), VAR.S(c))"),
        semantics: "As for STDEV, the sample variance. Not verified against Tableau.",
    },
    Mapping {
        key: "AGG VARP",
        tableau: "VARP(n)",
        spark: Some("var_pop(n)"),
        dax: Some("IF(COUNT(c) = 0, BLANK(), VAR.P(c))"),
        semantics: "As for STDEVP, the population variance. Not verified against Tableau.",
    },
    Mapping {
        key: "ASCII",
        tableau: "ASCII(s)",
        spark: Some("CASE WHEN s = '' THEN NULL ELSE ascii(s) END"),
        dax: Some("IF(LEN(s) = 0, BLANK(), UNICODE(s)), guarded"),
        semantics: "The code of the first character; null for null or empty text (assumed for \
            Tableau). Integer. Spark's ascii and DAX's UNICODE agree on ASCII text; the \
            cross-engine check records what each gives for other characters. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "ASIN",
        tableau: "ASIN(n)",
        spark: Some("CASE WHEN abs(n) <= 1 THEN asin(n) END"),
        dax: Some("IF(ABS(n) > 1, BLANK(), ASIN(n)), guarded"),
        semantics: "As for ACOS. Not verified against Tableau.",
    },
    Mapping {
        key: "ATAN",
        tableau: "ATAN(n)",
        spark: Some("atan(n)"),
        dax: Some("ATAN(n), guarded"),
        semantics: "Radians, real; null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "ATAN2",
        tableau: "ATAN2(y, x)",
        spark: Some("atan2(y, x)"),
        dax: Some(
            "IF(x > 0, ATAN(y / x), IF(x < 0, IF(y >= 0, ATAN(y / x) + PI(), ATAN(y / x) - \
            PI()), IF(y > 0, PI() / 2, IF(y < 0, -PI() / 2, 0)))), guarded",
        ),
        semantics: "The angle of the point (x, y) in (-π, π]; 0 for (0, 0) as in Spark. DAX has \
            no ATAN2, hence the quadrant form; a negative zero y with negative x gives -π in \
            Spark and π in DAX. Null when either is null. Not verified against Tableau.",
    },
    Mapping {
        key: "BOOLEAN (null)",
        tableau: "a boolean that can be null, held as one value (a measure, a column)",
        spark: Some("b, a nullable BOOLEAN"),
        dax: Some(
            "VAR v = value VAR u = unknown RETURN FILTER({v}, NOT(u)), as a scalar; an \
            aggregate is already one",
        ),
        semantics: "Tableau's booleans are true, false or null; the summary data shows them \
            typed as booleans and null as null. Spark has a null boolean, and a Delta \
            boolean column keeps it; Direct Lake reads it as BLANK(). DAX computes no blank \
            boolean (IF(c, BLANK(), FALSE()) is FALSE), but a table of one boolean column and \
            at most one row converts to a scalar that is blank when the table is empty, and \
            ISBLANK and the strict IN see it. So inside an expression DAX carries a boolean's \
            null beside its value (see OP AND), and wherever it must hold the boolean as one \
            value it keeps {value} only when the null condition is false. A boolean that \
            cannot be null is its value. No gated cell holds a null boolean, so the null is \
            covered by the cross-engine check only. Verified against Tableau (kpi and drill, \
            measures that can be null and are true or false).",
    },
    Mapping {
        key: "CEILING",
        tableau: "CEILING(n)",
        spark: Some("ceil(n)"),
        dax: Some("-INT(-n), guarded"),
        semantics: "The smallest integer not below n; integer; null in, null out. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "CHAR",
        tableau: "CHAR(n)",
        spark: None,
        dax: Some("IF(n < 1, BLANK(), UNICHAR(n)), guarded"),
        semantics: "The character of a code point. Spark's chr takes the code modulo 256, so \
            there is no faithful Spark form. Null below 1 (assumed for Tableau). Not verified \
            against Tableau.",
    },
    Mapping {
        key: "CLOCK",
        tableau: "TODAY(), NOW()",
        spark: None,
        dax: Some(
            "the reading the plan is made under, as a literal: DATE(y, m, d) for TODAY(), \
            DATE(y, m, d) + TIME(h, mi, s) for NOW(); in a filter, folded into the bound",
        ),
        semantics: "Tableau: TODAY() is the current date (a date) and NOW() the current date \
            and time (a date-time, whole seconds assumed), read per query; for an extract on \
            Tableau Cloud or Server, in the site's time zone for extracts, UTC unless an \
            administrator set another (documented); on Tableau Public, assumed UTC. The plan \
            treats the clock as an input like a parameter with an open domain (clock:TODAY, \
            clock:NOW in the parameter record): never in a staged column (rule D5), so no \
            Spark form; in DAX the literal of the run's reading: the capture's time for a \
            gate, the query time for the app (UTCTODAY() and UTCNOW() reproduce the default \
            zone; another zone is a fixed offset, a stated deviation across daylight saving). \
            A constant date function of the clock (DATEPART and DATETRUNC but their week \
            parts, and DATEADD) is folded by the planner as both engines compute it. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "CONTAINS",
        tableau: "CONTAINS(s, sub)",
        spark: Some("(instr(s, sub) > 0)"),
        dax: Some("CONTAINSSTRINGEXACT(s, sub), guarded"),
        semantics: "Case-sensitive in all three (Tableau's string functions compare exactly; DAX \
            CONTAINSSTRING would ignore case, hence the EXACT form), so not exposed to the \
            model's collation. True for an empty sub. Null when either is null. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "CORR",
        tableau: "CORR(x, y)",
        spark: Some(
            "derived x' = IF NOT ISNULL(y) THEN FLOAT(x) END, y' likewise, x'y', x'², y'²; \
            the formula below over their sum and count",
        ),
        dax: Some("the formula below over SUM and COUNT of the derived columns"),
        semantics: "Pearson's correlation (documented) of the pairs where both are non-null, \
            lowered by the planner to (nΣx'y' − Σx'Σy') / SQRT((nΣx'² − (Σx')²)(nΣy'² − \
            (Σy')²)) with n = COUNT(x'), from aggregates every engine already has: the row \
            products are derived columns, the sums and counts are the AGG SUM and AGG COUNT \
            rows (windows under FIXED). Null for no pairs, for one pair, and for a constant x \
            or y (division by zero is null); the one-pass formula loses precision when the \
            spread is tiny beside the mean (relative error about ε·mean²/variance in both \
            engines). Real. Numbers only; not over a level-of-detail value, and not in a row \
            expression. Not verified against Tableau.",
    },
    Mapping {
        key: "COS",
        tableau: "COS(n)",
        spark: Some("cos(n)"),
        dax: Some("COS(n), guarded"),
        semantics: "Of radians; real; null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "COT",
        tableau: "COT(n)",
        spark: Some("CASE WHEN n = 0 THEN NULL ELSE cot(n) END"),
        dax: Some("IF(n = 0, BLANK(), COT(n)), guarded"),
        semantics: "Of radians; real; null at zero, where Spark gives infinity and DAX an \
            error (assumed null in Tableau). Not verified against Tableau.",
    },
    Mapping {
        key: "COVAR",
        tableau: "COVAR(x, y)",
        spark: Some("as CORR: derived x', y', x'y'; (Σx'y' − Σx'Σy'/n) / (n − 1)"),
        dax: Some("as CORR: SUM and COUNT of the derived columns, the same formula"),
        semantics: "Sample covariance (documented: normalised by n − 1, over the pairs where \
            both are non-null; COVAR(x, x) is VAR(x)), lowered as CORR is. Null for no pairs \
            and for one pair. Real. Numbers only. Not verified against Tableau.",
    },
    Mapping {
        key: "COVARP",
        tableau: "COVARP(x, y)",
        spark: Some("as CORR: derived x', y', x'y'; (Σx'y' − Σx'Σy'/n) / n"),
        dax: Some("as CORR: SUM and COUNT of the derived columns, the same formula"),
        semantics: "Population covariance (documented: normalised by n), lowered as CORR is. \
            Null for no pairs, 0 for one pair. Real. Numbers only. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "DATE",
        tableau: "DATE(d) of a date-time",
        spark: Some("CAST(d AS DATE)"),
        dax: Some("DATE(YEAR(d), MONTH(d), DAY(d)), guarded"),
        semantics: "The date part; a date is kept as it is. Text and numbers are not mapped \
            (DATE of text parses it in the workbook's locale). Not verified against Tableau.",
    },
    Mapping {
        key: "DATEADD",
        tableau: "DATEADD('year'|'quarter'|'month'|'week'|'day', n, d) of a date",
        spark: Some(
            "add_months(d, CAST(n * 12 AS INT)), add_months(d, CAST(n * 3 AS INT)), \
            add_months(d, CAST(n AS INT)), date_add(d, CAST(n * 7 AS INT)), \
            date_add(d, CAST(n AS INT))",
        ),
        dax: Some("EDATE(d, 12 * n), EDATE(d, 3 * n), EDATE(d, n), d + 7 * n, d + n, guarded"),
        semantics: "n is an integer. Adding months to a day past the end of the target month \
            gives the month's last day in all three (31 January + 1 month is 28 or 29 \
            February). A date stays a date; time parts of a date are not mapped (Tableau \
            returns a date-time). Null when either is null. A number of days added to or taken \
            from a date with + and - (d + n, n + d, d - n: Tableau's documentation of the \
            operators, an integer n) is planned as DATEADD('day', n, d) or \
            DATEADD('day', -n, d); of a date-time, as DATEADD (date-time). Verified against \
            Tableau (kpi, the year part, Spark form).",
    },
    Mapping {
        key: "DATEADD (date-time)",
        tableau: "DATEADD(part, n, d) of a date-time",
        spark: Some("timestampadd(YEAR|QUARTER|MONTH|WEEK|DAY|HOUR|MINUTE|SECOND, n, d)"),
        dax: None,
        semantics: "As DATEADD of a date, with time parts; the time of day is kept. Spark's \
            timestampadd works in the session time zone (UTC in the derive job). DAX has no \
            form yet that keeps the time through EDATE. Not verified against Tableau.",
    },
    Mapping {
        key: "DATEDIFF",
        tableau: "DATEDIFF(part, a, b[, start of week])",
        spark: Some(
            "(year(b) - year(a)); ((year(b) * 4 + quarter(b)) - (year(a) * 4 + quarter(a))); \
            the same with month; datediff of the week starts div 7; \
            datediff(CAST(b AS DATE), CAST(a AS DATE)); and for time parts the day difference \
            times 24 (60, 60) plus the difference of the parts",
        ),
        dax: Some(
            "YEAR(b) - YEAR(a); ...; QUOTIENT(week start of b - week start of a, 7); \
            INT(b) - INT(a); ..., guarded",
        ),
        semantics: "The number of part boundaries crossed from a to b, not the elapsed units: \
            DATEDIFF('year', 31 December, 1 January) is 1. Negative when b is before a. Weeks \
            begin on the call's start of week, else the data source's. Spark's datediff counts \
            elapsed days and DAX's DATEDIFF fixes its own week start, hence the explicit \
            arithmetic. Integer. Null when either is null. Verified against Tableau (kpi, the \
            year and month parts of two dates, Spark form).",
    },
    Mapping {
        key: "DATENAME (month)",
        tableau: "DATENAME('month', d)",
        spark: Some("element_at(array('January', ..., 'December'), month(d))"),
        dax: Some("SWITCH(MONTH(d), 1, \"January\", ...), guarded"),
        semantics: "The English month name; Tableau uses the workbook's locale, so a \
            non-English workbook differs (assumed English). On a data source Tableau does not \
            read from a Hyper file it blocks as DATENAME(live): the mapping assumes Hyper's \
            results, which were not observed on any data source. Null in, null out. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "DATENAME (weekday)",
        tableau: "DATENAME('weekday', d)",
        spark: Some("element_at(array('Sunday', ..., 'Saturday'), dayofweek(d))"),
        dax: Some("SWITCH(WEEKDAY(d, 1), 1, \"Sunday\", ...), guarded"),
        semantics: "The English day name, independent of the start of week; locale as for the \
            month name. On a data source Tableau does not read from a Hyper file it blocks as \
            DATENAME(live): the mapping assumes Hyper's results, which were not observed on \
            any data source. Null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "DATEPARSE",
        tableau: "DATEPARSE(pattern, s), pattern a literal of the fields y, yyyy, q, M, MM, d, \
            dd, H, HH, h, hh, m, mm, s and ss, month names (MMM, MMMM, LLL), quarter names (QQQ, \
            QQQQ, qqq) and am/pm (a), with literals and spaces between them",
        spark: Some(
            "CASE WHEN translate(s, the other whitespace, tabs) RLIKE one anchored expression \
            that never backtracks AND the fields name a date and time THEN make_timestamp(y, m, \
            d, h, mi, se) END, each field read by regexp_extract",
        ),
        dax: Some(
            "(VAR t = s VAR n = LEN(t) VAR a1 = the first position after whitespace ... RETURN \
            IF(every element read && the fields in range, IF(the day is in its month, DATE(y, \
            m, d) + TIME(h, mi, se)))), each character read by UNICODE(MID(t, i, 1) & \" \")",
        ),
        semantics: "Hyper, Tableau's extract engine, reads the pattern with rules of its own \
            (crates/plan/src/dateparse.rs): whitespace may come before every element and at the \
            end; a pattern space needs at least one whitespace character; literals match \
            exactly, case included; a number takes an optional sign and every digit, leading \
            zeros included, except in an abutting run of numeric fields (yyyyMMdd), where the \
            year takes exactly 4 digits and any other field up to its width; month names (full \
            names first, then abbreviations with an optional dot; English (United Kingdom) \
            Sept, English (United States) Sep), quarter names (Q1 to Q4, 1st quarter to 4th \
            quarter) and am/pm in any ASCII case; am/pm makes the hour 1 to 12. A field the \
            pattern does not hold is 1900, January (the quarter's first month), the first day \
            or zero. The result is a date-time. Null when s is null, does not read, or names no \
            valid date or time (a 13th month, 30 February, hour 24). Hyper never goes back to \
            try another reading; an arrangement that would need it blocks (function:DATEPARSE(\
            pattern)), as do a two-digit year, a day name, a fraction of a second, a time zone, \
            am/pm without an hour, any other letter or width, a pattern that is not a literal, \
            and names in a workbook locale other than English (United States or United Kingdom) \
            (function:DATEPARSE(locale)), and any pattern on a data source Tableau does not read \
            from a Hyper file (function:DATEPARSE(live)): the mapping follows Hyper's results, \
            which were not observed on such a data source. \
            Neither engine's own parser is used: Spark's patterns \
            are not Tableau's and DAX has none. Spark's (?i) and DAX's folding are ASCII only, \
            as Hyper's is. Deviation: Hyper reads years 0, negative and above 9999; Spark's \
            dates begin in year 1 and DAX's in 1900, so such a year is null (blank), as for \
            MAKEDATE. Verified against Hyper's tableau.dateparse (Hyper API 0.0.27579) on 996 \
            invented texts over 135 patterns in two locales \
            (tests/fixtures/dateparse_hyper.json): the interpreter on every text, the Spark \
            expressions under an emulation of Java's regular expressions (1,708 readings) and \
            the DAX forms in a semantic model (1,091 readings), with no difference; the \
            cross-engine check ran 10 cases in Spark and in a semantic model (120 readings), \
            each equal to Hyper's reading. On the 631 distinct texts that two public workbooks' \
            extracts hold for a quarter name and a 12-hour clock, the interpreter and the DAX \
            forms equal Hyper's reading and the Spark expression accepts each. Verified against \
            Tableau (yyyy and q/yyyy of whole numbers in a public workbook's parameter \
            calculation, in its saved state and in two captured states, with the fixed-width \
            DAX forms this reader replaced; the reader reads those texts the same way).",
    },
    Mapping {
        key: "DATEPART",
        tableau: "DATEPART('year'|'quarter'|'month'|'day'|'hour'|'minute'|'second', d), \
            YEAR(d), QUARTER(d), MONTH(d), DAY(d), and the discrete date-part derivations",
        spark: Some("year(d), quarter(d), month(d), dayofmonth(d), hour(d), minute(d), second(d)"),
        dax: Some(
            "IF(ISBLANK(d), BLANK(), YEAR(d)) (and QUARTER, MONTH, DAY, HOUR, MINUTE, \
            SECOND)",
        ),
        semantics: "Integer; null for a null date. DAX YEAR(BLANK()) is 1899, hence the guard. \
            Week and weekday are their own rows (WEEK, WEEKDAY). The day of the year \
            (DATEPART('dayofyear', d), of the calendar year: assumed not fiscal) is planned \
            as DATEDIFF('day', DATETRUNC('year', d), d) + 1. Under a fiscal year start the \
            year and quarter are the FISCAL YEAR and FISCAL QUARTER rows; a start the planner \
            cannot read blocks (datePart:FiscalYear), as does a field's own start that differs \
            from its data source's, in a calculation whose date argument is that field \
            (datePart:FiscalYearPerField; a shelf's date part reads the field's own). A date \
            part of an expression of such a field (DATEADD of it, say) reads the data \
            source's start: stated from the documentation, which applies a field's own start \
            to that field's date levels, and not verified against Tableau. Verified against \
            Tableau (lod, the \
            year part; window and drill, the year, quarter and month parts of a date; \
            seattle, the year and month parts of a date-time; all Spark form).",
    },
    Mapping {
        key: "DATEPART (my)",
        tableau: "The discrete MY column-instance derivation (month and year)",
        spark: Some("year(d) * 100 + month(d)"),
        dax: Some("IF(ISBLANK(d), BLANK(), YEAR(d) * 100 + MONTH(d))"),
        semantics: "An integer calendar month key (yyyymm) from a date or date-time; null \
            for a null input. Week start does not change it. Native fiscal year starts \
            are not mapped. Two public workbook summaries report these integer keys. The \
            generated forms have not been run on the captured data. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "DATETIME",
        tableau: "DATETIME(d) of a date",
        spark: Some("CAST(d AS TIMESTAMP)"),
        dax: Some("d"),
        semantics: "Midnight of the date; a date-time is kept as it is. Text and numbers are \
            not mapped. Not verified against Tableau.",
    },
    Mapping {
        key: "DATETRUNC",
        tableau: "DATETRUNC('year'|'quarter'|'month'|'day', d) and the truncation derivations",
        spark: Some(
            "CAST(date_trunc('YEAR', d) AS DATE) for a date; date_trunc(...) for a \
            timestamp",
        ),
        dax: Some(
            "DATE(YEAR(d), 1, 1), DATE(YEAR(d), (QUARTER(d) - 1) * 3 + 1, 1), \
            DATE(YEAR(d), MONTH(d), 1), DATE(YEAR(d), MONTH(d), DAY(d)), guarded for BLANK()",
        ),
        semantics: "The first instant of the part; null for a null date. A date stays a date. \
            Week is its own row (WEEK START). Verified against Tableau (lod, the year and day \
            parts; drill, the year and month parts; kpi, the day part; the quarter part is \
            not verified).",
    },
    Mapping {
        key: "DATETRUNC (time)",
        tableau: "DATETRUNC('hour'|'minute'|'second', d) of a date-time",
        spark: Some("date_trunc('HOUR', d), date_trunc('MINUTE', d), date_trunc('SECOND', d)"),
        dax: None,
        semantics: "The first instant of the part; null for a null date-time. Not for a date. \
            DAX has no form here yet: DATE(...) drops the time and TIME(...) has no date. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "DAYS BETWEEN",
        tableau: "d1 - d2 (dates)",
        spark: Some("CAST(datediff(d1, d2) AS DOUBLE)"),
        dax: Some("CONVERT(INT(d1) - INT(d2), DOUBLE), guarded"),
        semantics: "The number of days as a real; null when either is null. Dates only: for \
            date-times Tableau returns fractional days and Spark's datediff truncates. DAX's \
            INT of a date is its serial day number, as DATEDIFF's day form reads it. Verified \
            against Tableau (lod, Spark form).",
    },
    Mapping {
        key: "DEGREES",
        tableau: "DEGREES(n)",
        spark: Some("degrees(n)"),
        dax: Some("DEGREES(n), guarded"),
        semantics: "Radians to degrees; real; null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "DIV",
        tableau: "DIV(a, b) of integers",
        spark: Some("(a div NULLIF(b, 0))"),
        dax: Some("IF(b = 0, BLANK(), QUOTIENT(a, b)), guarded"),
        semantics: "Integer division truncated toward zero (DIV(-7, 2) is -3) in all three; null \
            for a zero divisor (assumed for Tableau, as for /). Integers only. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "ENDSWITH",
        tableau: "ENDSWITH(s, suffix)",
        spark: Some("(right(rtrim(s), char_length(suffix)) = suffix)"),
        dax: None,
        semantics: "Case-sensitive, as CONTAINS; true for an empty suffix. Tableau's \
            documentation says trailing spaces of s are ignored, hence rtrim (spaces only, as \
            in Tableau's TRIM). DAX has no RTRIM (its TRIM also collapses inner spaces), so \
            there is no DAX form. Null when either is null. Not verified against Tableau.",
    },
    Mapping {
        key: "EXP",
        tableau: "EXP(n)",
        spark: Some("CASE WHEN n > 709.782712893384 THEN NULL ELSE exp(n) END"),
        dax: Some("IF(n > 709.782712893384, BLANK(), EXP(n)), guarded"),
        semantics: "e to the power n; real. Above the largest finite result Spark gives \
            infinity and DAX an error; the forms give null (Tableau's result there is \
            assumed). Not verified against Tableau.",
    },
    Mapping {
        key: "FIND",
        tableau: "FIND(s, sub[, start])",
        spark: Some("locate(sub, s[, start])"),
        dax: Some("FIND(sub, s, start, 0), as IF(LEN(sub) = 0, 1, ...) with start, guarded"),
        semantics: "The one-based position of sub, 0 when absent; case-sensitive in all three \
            (DAX SEARCH would ignore case), so not exposed to the model's collation. start is \
            an integer literal of at least 1. An empty sub is found at 1, whatever start \
            (Spark's locate; DAX's FIND gives 0 once start passes the text, hence its guard; \
            Tableau's result is assumed, not established). Null when s or sub is null. Positions count \
            characters; DAX counts UTF-16 units, so characters outside the Basic Multilingual \
            Plane shift DAX's positions (a DAX probe gave LEN 3 and FIND 3 for a supplementary \
            character followed by \"a\"; the cross-engine rows hold no such character, and \
            LEN, LEFT, RIGHT and MID share the exposure). Not verified against \
            Tableau.",
    },
    Mapping {
        key: "FINDNTH",
        tableau: "FINDNTH(s, sub, n), n an integer literal from 1 to 1000",
        spark: Some(
            "aggregate(sequence(1, n), 0, (acc, i) -> CASE WHEN acc IS NULL THEN NULL WHEN i > 1 \
            AND acc = 0 THEN 0 ELSE locate(sub, s, acc + 1) END)",
        ),
        dax: None,
        semantics: "The one-based position of the n-th occurrence of sub in s, 0 when there \
            are fewer (Tableau's documentation: FINDNTH(\"Calculation\", \"a\", 2) is 7). Each \
            search starts one character after the previous occurrence, so occurrences may \
            overlap (FINDNTH(\"aaaa\", \"aa\", 2) is 2: assumed). Case-sensitive, positions \
            count characters, and an empty sub is found at each position in turn (assumed), \
            as for FIND. Null when s or sub is null. A non-literal or out-of-range n blocks \
            (function:FINDNTH(...)). No DAX form (a derived column only). Not verified against \
            Tableau.",
    },
    Mapping {
        key: "FISCAL QUARTER",
        tableau: "DATEPART('quarter', d), QUARTER(d) and the quarter derivation, of a data \
            source (or, on a shelf, a field) whose fiscal year starts in month S, 2 to 12",
        spark: Some("(pmod(month(d) - S, 12) div 3 + 1)"),
        dax: Some("(QUOTIENT(MOD(MONTH(d) - S, 12), 3) + 1), guarded"),
        semantics: "Quarter 1 begins in month S (Tableau's documentation: with an April start, \
            1 June 2004 is in Q1). A date and a date-time alike; integer; null in, null out. \
            Spark's pmod and DAX's MOD both take the divisor's sign. Tableau's header shows \
            the quarter as `Q1` with no fiscal mark. Not verified against Tableau.",
    },
    Mapping {
        key: "FISCAL QUARTER START",
        tableau: "DATETRUNC('quarter', d) and the quarter truncation, of a fiscal data source",
        spark: Some(
            "add_months(trunc(d, 'MM'), 0 - pmod(month(d) - S, 3)), cast back to TIMESTAMP for \
            a date-time",
        ),
        dax: Some("DATE(YEAR(d), MONTH(d) - MOD(MONTH(d) - S, 3), 1), guarded"),
        semantics: "The first day of the fiscal quarter: the first of the latest month on or \
            before d whose distance from S is a multiple of 3 (Tableau's documentation: with a \
            July start, 1 June 2004 truncates to 1 April 2004). DAX's DATE rolls a month below \
            1 into the year before. The type is kept; null in, null out. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "FISCAL WEEK",
        tableau: "DATEPART('week', d), WEEK(d) and the week derivation, of a fiscal data \
            source",
        spark: Some(
            "(datediff(week start of d, week start of F) div 7 + 1), F the first day of the \
            fiscal year (FISCAL YEAR START)",
        ),
        dax: Some("(QUOTIENT(week start of d - week start of F, 7) + 1), guarded"),
        semantics: "Week 1 is the week holding the first day of the fiscal year, each week \
            beginning on the start of week as for WEEK (Tableau's documentation: with an April \
            start, 1 April 2004 is in week 1; that the weeks then run from the start-of-week \
            day, as the calendar WEEK does from 1 January, is assumed). Integer; null in, null \
            out. With S = 1 the form equals WEEK. Not verified against Tableau.",
    },
    Mapping {
        key: "FISCAL YEAR",
        tableau: "DATEPART('year', d), YEAR(d) and the year derivation, of a fiscal data source",
        spark: Some("(year(d) + CASE WHEN month(d) >= S THEN 1 ELSE 0 END)"),
        dax: Some("(YEAR(d) + IF(MONTH(d) >= S, 1, 0)), guarded"),
        semantics: "The calendar year the fiscal year ends in (Tableau's documentation: with an \
            April start, 1 June 2004 is in FY 2005). The value is the number; the `FY ` before \
            it in a header is a format (assumed: the summary data shows the number). Integer; \
            null in, null out. Month, day, weekday, week start and the time parts are not \
            fiscal (documented). DATEDIFF and DATENAME of the year, quarter and week parts \
            still block (datePart:FiscalYear): no rule is stated for them. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "FISCAL YEAR START",
        tableau: "DATETRUNC('year', d) and the year truncation, of a fiscal data source",
        spark: Some(
            "add_months(trunc(d, 'MM'), 0 - pmod(month(d) - S, 12)), cast back to TIMESTAMP for \
            a date-time",
        ),
        dax: Some("DATE(YEAR(d), MONTH(d) - MOD(MONTH(d) - S, 12), 1), guarded"),
        semantics: "The first day of month S on or before d (Tableau's documentation: with a \
            May start, 1 June 2004 truncates to 1 May 2004). The type is kept; null in, null \
            out. Not verified against Tableau.",
    },
    Mapping {
        key: "FLOAT",
        tableau: "FLOAT(x) of an integer",
        spark: Some("CAST(x AS DOUBLE)"),
        dax: Some("CONVERT(x, DOUBLE), guarded"),
        semantics: "The same number as a real; a real is kept; a boolean is planned as \
            IF(b, 1.0, 0.0). Text is its own row (FLOAT (text)). Not verified against Tableau.",
    },
    Mapping {
        key: "FLOAT (text)",
        tableau: "FLOAT(s) of text",
        spark: Some(
            "CASE WHEN s RLIKE '^ *[+-]?([0-9]+[.]?[0-9]*|[.][0-9]+) *$' THEN \
            try_cast(trim(s) AS DOUBLE) END",
        ),
        dax: None,
        semantics: "Tableau's documentation: FLOAT(\"3\") is 3.0. Assumed, as for INT (text): \
            spaces around the numeral are ignored, and anything that is not a plain decimal \
            numeral (an exponent, a thousands separator, a tab, an empty string, NaN, \
            Infinity, text) is null; Spark's own cast would read several of those. Null in, \
            null out. Real. Spark only: text is a row-level value, a derived column. On a data \
            source Tableau does not read from a Hyper file it blocks as FLOAT(text, live): the \
            mapping assumes Hyper's results, which were not observed on any data source. \
            Not verified against Tableau.",
    },
    Mapping {
        key: "FLOOR",
        tableau: "FLOOR(n)",
        spark: Some("floor(n)"),
        dax: Some("INT(n), guarded"),
        semantics: "The largest integer not above n; integer; null in, null out. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "IF",
        tableau: "IF c THEN a [ELSEIF ...] [ELSE b] END, CASE, IIF(c, a, b[, u])",
        spark: Some("CASE WHEN c THEN a ... [ELSE b] END"),
        dax: Some("IF(c, a, b) or SWITCH(TRUE(), c1, a1, ..., b)"),
        semantics: "A null condition takes the next branch in all three: in DAX each condition \
            is (NOT(null) && c), its null computed as for AND. Without ELSE the result is \
            null. IIF(c, a, b[, u]) is planned as IF c THEN a ELSEIF ISNULL(c) THEN u ELSE b \
            END, u null by default. Verified against Tableau (drill and kpi, Spark form; \
            drill and window, DAX form).",
    },
    Mapping {
        key: "IFNULL",
        tableau: "IFNULL(a, b), ZN(n) = IFNULL(n, 0)",
        spark: Some("coalesce(a, b)"),
        dax: Some("COALESCE(a, b)"),
        semantics: "a unless a is null, else b. DAX COALESCE tests for BLANK(); of a boolean, \
            IF(null of a, b, a) (see AND). Operand types must agree. Not verified against Tableau.",
    },
    Mapping {
        key: "IN MEMBERS",
        tableau: "membership in a set saved as a list of members of one field (In/Out)",
        spark: Some("(x IN (m1, m2, ...))"),
        dax: None,
        semantics: "Null for a null x; the planner tests null first, against whether the set \
            lists the null member, so that membership is never null, as in Tableau. Members \
            are values of x's type read from the saved set, never null. Text compares by the \
            stored value in Spark (binary), which is Tableau's member identity when the data \
            has no two members that differ only in case (the same assumption as a member \
            filter's `IN` in the derive step). Spark only: a set is a derived column. \
            Verified against Tableau (drill).",
    },
    Mapping {
        key: "INT",
        tableau: "INT(x) of a real",
        spark: Some("CAST(x AS BIGINT)"),
        dax: Some("TRUNC(x), guarded"),
        semantics: "Truncated toward zero (INT(-2.7) is -2) in all three; an integer is kept; \
            a boolean is planned as IF(b, 1, 0). Text is its own row (INT (text)); dates are \
            not mapped. Not verified against Tableau.",
    },
    Mapping {
        key: "INT (text)",
        tableau: "INT(s) of text",
        spark: Some(
            "CASE WHEN s RLIKE '^ *[+-]?([0-9]+[.]?[0-9]*|[.][0-9]+) *$' AND \
            abs(try_cast(trim(s) AS DOUBLE)) < 9.2233720368547758E18 THEN \
            CAST(try_cast(trim(s) AS DOUBLE) AS BIGINT) END",
        ),
        dax: None,
        semantics: "The numeral read as a real, then truncated toward zero like INT of a real: \
            INT('1599.51') is 1599 and INT('2.5') is 2. Tableau's documentation says the real \
            is rounded; the extract engine truncates. Spaces around the numeral are ignored; \
            anything that is not a plain decimal numeral (an exponent, a thousands separator, \
            a tab, an empty string, other text) is null, as is a value outside the 64-bit \
            range (assumed). Spark only: text is a row-level value, a derived column. Negative \
            numerals are not observed: toward zero is assumed, as for INT of a real. On a data \
            source Tableau does not read from a Hyper file it blocks as INT(text, live): the \
            mapping follows Hyper's results, which were not observed on such a data source. \
            Verified against Tableau (positive numerals in a \
            public workbook's \
            extract: 14 sums of INT over a text column of 7,043 numerals, 6,911 with cents, \
            each equal to the sum of the truncated values and none to the rounded; the 137 \
            exact halves and the 3,466 fractions above a half all went down).",
    },
    Mapping {
        key: "ISNULL",
        tableau: "ISNULL(x)",
        spark: Some("(x IS NULL)"),
        dax: Some("ISBLANK(x)"),
        semantics: "Never null. Not for text in DAX: the empty string is not BLANK() but Hyper \
            extracts can hold both. Of a boolean, DAX tests its computed null (see AND). \
            Verified against Tableau (drill, a date and text, Spark form).",
    },
    Mapping {
        key: "ISOQUARTER",
        tableau: "ISOQUARTER(d), DATEPART('iso-quarter', d)",
        spark: Some("CASE WHEN weekofyear(d) >= 40 THEN 4 ELSE (weekofyear(d) - 1) div 13 + 1 END"),
        dax: Some("MIN(INT((WEEKNUM(d, 21) - 1) / 13) + 1, 4), guarded"),
        semantics: "The quarter of the ISO 8601 week-based year (Tableau's documentation: \
            ISOQUARTER(#1986-03-25#) is 1): ISO weeks 1 to 13 are quarter 1, 14 to 26 quarter \
            2, 27 to 39 quarter 3, and 40 to 52 or 53 quarter 4 (assumed: the documentation \
            gives no rule), so 30 December 2024, in ISO week 1 of 2025, is quarter 1, and 1 \
            January 2023, in week 52 of 2022, is quarter 4. Integer; null in, null out. \
            DATETRUNC('iso-quarter') is not mapped (datePart:IsoQuarter). Not verified against \
            Tableau.",
    },
    Mapping {
        key: "ISOWEEK",
        tableau: "ISOWEEK(d), DATEPART('iso-week', d)",
        spark: Some("weekofyear(d)"),
        dax: Some("WEEKNUM(d, 21), guarded"),
        semantics: "The ISO 8601 week (weeks begin on Monday; week 1 holds the first Thursday), \
            whatever the data source's start of week. Integer; null in, null out. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "ISOWEEKDAY",
        tableau: "ISOWEEKDAY(d), DATEPART('iso-weekday', d)",
        spark: Some("(pmod(dayofweek(d) - 2, 7) + 1)"),
        dax: Some("WEEKDAY(d, 2), guarded"),
        semantics: "Monday is 1, Sunday 7. Integer; null in, null out. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "ISOYEAR",
        tableau: "ISOYEAR(d), DATEPART('iso-year', d)",
        spark: Some("year(date_add(date_sub(CAST(d AS DATE), pmod(dayofweek(d) - 2, 7)), 3))"),
        dax: Some("YEAR(d - WEEKDAY(d, 3) + 3), guarded"),
        semantics: "The year of the Thursday of the date's ISO week (29 December 2025 is in \
            ISO year 2026). Integer; null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "LEFT",
        tableau: "LEFT(s, n)",
        spark: Some("left(s, n)"),
        dax: Some("LEFT(s, MAX(n, 0)), guarded"),
        semantics: "The first n characters; all of s when n exceeds its length; empty for n of \
            0 or less (assumed for Tableau; DAX errors on a negative n, hence MAX). Null when \
            either is null. Characters as for FIND. Verified against Tableau (hr, a text key \
            cut to a fixed length shorter than some values, nulls included, Spark form).",
    },
    Mapping {
        key: "LEN",
        tableau: "LEN(s)",
        spark: Some("char_length(s)"),
        dax: Some("LEN(s), guarded"),
        semantics: "The number of characters; 0 for empty text; null for null (DAX LEN(BLANK()) \
            is 0, hence the guard). Characters as for FIND. Not verified against Tableau.",
    },
    Mapping {
        key: "LN",
        tableau: "LN(n)",
        spark: Some("CASE WHEN n > 0 THEN ln(n) END"),
        dax: Some("IF(n <= 0, BLANK(), LN(n)), guarded"),
        semantics: "The natural logarithm; real; null for n not above zero (Spark gives NULL, \
            DAX an error). Not verified against Tableau.",
    },
    Mapping {
        key: "LOG",
        tableau: "LOG(n[, base])",
        spark: Some(
            "CASE WHEN n > 0 THEN log10(n) END; CASE WHEN n > 0 AND b > 0 AND b <> 1 THEN log(b, n) END",
        ),
        dax: Some(
            "IF(n <= 0, BLANK(), LOG10(n)); IF(n <= 0 || b <= 0 || b = 1, BLANK(), LOG(n, b)), guarded",
        ),
        semantics: "Base 10 by default; real; null for n not above zero and for a base not \
            above zero or of 1. Spark's log takes the base first. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "LOWER",
        tableau: "LOWER(s)",
        spark: Some("lower(s)"),
        dax: None,
        semantics: "Lower case; null in, null out. Spark maps case fully (U+0130 becomes i \
            and a combining dot); DAX maps one character to one, so the engines disagree \
            outside ASCII and the function is Spark only (the cross-engine check measured \
            the same split for UPPER; Tableau is assumed to map fully). The result is text \
            the model then compares without regard to case. Not verified against Tableau.",
    },
    Mapping {
        key: "LTRIM",
        tableau: "LTRIM(s)",
        spark: Some("ltrim(s)"),
        dax: None,
        semantics: "Without leading spaces (U+0020 only, assumed for Tableau). DAX has no LTRIM. \
            Null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "MAKEDATE",
        tableau: "MAKEDATE(y, m, d) of integers",
        spark: Some(
            "CASE WHEN y BETWEEN 1 AND 9999 AND abs(m) <= 120000 AND abs(d) <= 3660000 THEN \
            date_add(add_months(make_date(y, 1, 1), m - 1), d - 1) END, null outside 0001-01-01 \
            to 9999-12-31",
        ),
        dax: Some(
            "IF(the same bounds, y >= 1900, VAR r = EDATE(DATE(1900, 1, 1), (y - 1900) * 12 + \
            m - 1) + d - 1 RETURN IF(r within 1900-01-01 to 9999-12-31, r)), guarded",
        ),
        semantics: "The date of y, m and d, with a month or day outside its range rolling over: \
            the first of January of y, plus m - 1 months, plus d - 1 days. Tableau documents \
            the day's rollover (MAKEDATE(2020, 4, 31) is 1 May 2020); the month's (13 is \
            January of the next year), a day of 0 or less (the days before the month) and \
            negative months are assumed to roll over the same way. Null when any argument is \
            null, the year is outside 1 to 9999, or the result outside the date range \
            (assumed). Integers only: reals block (function:MAKEDATE, a type mismatch), as \
            Tableau's truncation of them is not stated. DAX's dates begin in 1900, so the DAX \
            form is blank for a year before 1900 or a result before 1900, where Spark's is a \
            date: a stated deviation of the DAX form, which is used only in a query, never for \
            a derived column. Not verified against Tableau.",
    },
    Mapping {
        key: "MAKEDATETIME (time part)",
        tableau: "Hour, minute or second on a discrete shelf of the field MAKEDATETIME(d, t), \
            d a date and t a date-time",
        spark: Some("hour/minute/second(CASE WHEN d IS NOT NULL THEN t END)"),
        dax: None,
        semantics: "The part of t when d is a non-null date. Spark derives the key; \
            DAX only groups by the derived column. Null if either is null; for d this \
            is stated, not observed, so a positive null count, an absent count in a live plan, \
            or a nullable date expression other than a physical column blocks \
            (function:MAKEDATETIME(null date)). A first argument other than a date blocks \
            (function:MAKEDATETIME(date argument not a date)); a second argument other than a \
            date-time blocks (function:MAKEDATETIME(time argument not a date-time)). A physical \
            time-of-day column still blocks as columnType:time. The full value, truncations, \
            other date parts and uses inside a calculation remain function:MAKEDATETIME. The \
            hour is from a capture (357 cells, one workbook); the minute and second are from \
            documentation. Not verified against Tableau.",
    },
    Mapping {
        key: "MAKETIME",
        tableau: "MAKETIME(h, m, s) of integers",
        spark: Some(
            "CASE WHEN abs(h), abs(m), abs(s) <= 1000000 THEN timestampadd(SECOND, h * 3600 + \
            m * 60 + s, TIMESTAMP'1899-01-01 00:00:00') END",
        ),
        dax: None,
        semantics: "A date-time on 1 January 1899 (Tableau's documentation: MAKETIME(14, 52, 40) \
            is #1/1/1899 14:52:40#). Values outside their range roll over into the next or \
            previous hour or day (assumed), and arguments of more than a million are null \
            (assumed). Null when any argument is null. Integers only. No DAX form: DAX \
            date-time arithmetic is in fractional days, as for DATEADD (date-time); a derived \
            column only. The semantic model cannot return a date-time before 30 December 1899 \
            (measured: the query fails), so a field whose value is a MAKETIME result blocks as \
            function:MAKETIME(value); MAKETIME inside a date part or a DATEDIFF is mapped. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "MAX (two values)",
        tableau: "MAX(a, b) of numbers or dates",
        spark: Some("CASE WHEN a IS NULL OR b IS NULL THEN NULL ELSE greatest(a, b) END"),
        dax: Some("IF(a > b, a, b), guarded"),
        semantics: "Null when either is null in Tableau; Spark's greatest skips nulls, hence \
            the CASE. Text is not mapped (collation). Not verified against Tableau.",
    },
    Mapping {
        key: "MID",
        tableau: "MID(s, start[, length])",
        spark: Some("CASE WHEN start < 1 THEN NULL ELSE substring(s, start[, length]) END"),
        dax: Some("IF(start < 1, BLANK(), MID(s, start, MAX(length, 0) or LEN(s))), guarded"),
        semantics: "From the one-based start to the end, or length characters; empty past the \
            end and for a negative length; null for a start below 1 (assumed for Tableau: \
            Spark reads 0 as 1 and negative starts from the end, DAX errors). Characters as \
            for FIND. Not verified against Tableau.",
    },
    Mapping {
        key: "MIN (two values)",
        tableau: "MIN(a, b) of numbers or dates",
        spark: Some("CASE WHEN a IS NULL OR b IS NULL THEN NULL ELSE least(a, b) END"),
        dax: Some("IF(a < b, a, b), guarded"),
        semantics: "As for MAX of two values. Not verified against Tableau.",
    },
    Mapping {
        key: "OP %",
        tableau: "a % b of integers, or of a whole real by an integer",
        spark: Some(
            "(a % NULLIF(b, 0)); a whole real a as CAST(a AS BIGINT), rounded first if a \
            product",
        ),
        dax: Some(
            "IF(b = 0, BLANK(), a - b * QUOTIENT(a, b)), guarded; a whole real a as TRUNC(a), \
            rounded first if a product",
        ),
        semantics: "The remainder with the sign of the dividend (-7 % 3 is -1, 7 % -3 is 1), as \
            in Spark; DAX QUOTIENT truncates toward zero, so the same. DAX MOD is not used: it \
            takes the divisor's sign. Null for a zero divisor (assumed for Tableau). The result \
            is an integer. A real dividend is mapped \
            only when it is whole by construction, ROUND(x) or ROUND(x, d) with d of 0 or \
            less, or ROUND(x, 1) * 10, which is exactly whole in binary below 2^52; the \
            product is rounded to that whole number first, so that neither engine's rounding \
            error can truncate it. Tableau documents % for integers only, and how it treats a \
            fractional real is not observed, so other reals block. Negative operands and a \
            zero divisor are not observed. Verified against Tableau (a public workbook's \
            number formats: the remainder by 10 of ROUND of a positive x to 1 digit, times 10, \
            in 12 values beside the measure each formats; 11 written by STR as one digit with \
            no point, one equal to 0).",
    },
    Mapping {
        key: "OP *",
        tableau: "a * b",
        spark: Some("(a * b)"),
        dax: Some("(a * b), guarded like +"),
        semantics: "As for +. Verified against Tableau (window, reals, DAX form).",
    },
    Mapping {
        key: "OP +",
        tableau: "a + b (numbers)",
        spark: Some("(a + b)"),
        dax: Some("(a + b), as IF(ISBLANK(a) || ISBLANK(b), BLANK(), a + b) when nullable"),
        semantics: "Null when either is null. DAX treats BLANK() as 0, hence the guard. Integer \
            + integer is an integer; otherwise real. Text is its own row (OP + (text)); a date \
            and an integer number of days is DATEADD's row; a date and a real is not mapped. \
            Verified against Tableau (window, reals, DAX form).",
    },
    Mapping {
        key: "OP + (text)",
        tableau: "a + b (text)",
        spark: Some("concat(a, b)"),
        dax: Some("(a & b), guarded when nullable"),
        semantics: "Concatenation; null when either is null (Spark's concat is; DAX's & reads \
            BLANK() as empty text, hence the guard). Verified against Tableau (drill, Spark \
            form).",
    },
    Mapping {
        key: "OP -",
        tableau: "a - b (numbers)",
        spark: Some("(a - b)"),
        dax: Some("(a - b), guarded like +"),
        semantics: "As for +. Verified against Tableau (kpi, integers and reals; window, \
            reals; DAX form).",
    },
    Mapping {
        key: "OP /",
        tableau: "a / b",
        spark: Some("try_divide(a, b)"),
        dax: Some("DIVIDE(a, b)"),
        semantics: "Always real, also for integers (7 / 2 is 3.5). Null when either is null or \
            b is zero: Spark try_divide returns NULL for a zero divisor, DAX DIVIDE returns \
            BLANK() for a zero or blank divisor and a blank numerator. Verified against \
            Tableau (kpi, integers and reals, DAX form; a zero divisor is not verified).",
    },
    Mapping {
        key: "OP = (text)",
        tableau: "a = b, a <> b (text)",
        spark: Some("(a = b), (a <> b)"),
        dax: Some("EXACT(a, b), NOT(EXACT(a, b)), guarded when nullable"),
        semantics: "Exact, case-sensitive equality, as Tableau's extract compares; DAX's = \
            ignores case, hence EXACT, so this is not exposed to the model's collation. Null \
            when either is null (DAX EXACT reads BLANK() as empty text, hence the guard). \
            Order comparisons of text are not mapped (OP CMP (text)). Verified against \
            Tableau (drill, Spark form; values that differ only in case are not).",
    },
    Mapping {
        key: "OP AND",
        tableau: "a AND b",
        spark: Some("(a AND b)"),
        dax: Some("(a && b), its null computed from the operands"),
        semantics: "Three-valued: false when either is false, else null when either is null. \
            DAX computes no blank boolean (IF(c, BLANK(), FALSE()) is FALSE), so the DAX form \
            carries the null beside the value, computed from the operands' blanks, and uses \
            it wherever the boolean is consumed (a condition, ISNULL, IFNULL, IIF's unknown \
            branch); a measure whose value is a boolean that can be null is returned as \
            BOOLEAN (null) states. Verified against Tableau (drill and kpi, Spark form).",
    },
    Mapping {
        key: "OP CMP",
        tableau: "a = b, a <> b, a < b, a <= b, a > b, a >= b (numbers, dates, booleans)",
        spark: Some("(a = b), (a <> b), ..."),
        dax: Some(
            "(a = b), ..., as IF(ISBLANK(a) || ISBLANK(b), BLANK(), a = b) when \
            nullable",
        ),
        semantics: "Null when either is null (DAX: BLANK() = 0 is TRUE, hence the guard; the \
            guarded boolean is FALSE, its null carried as for AND). \
            Text equality is its own row (OP = (text)); text order is not mapped: Tableau \
            orders with the column's collation. A date compared with a date-time is first \
            made the date-time at its midnight (DATETIME's row; assumed for Tableau). Verified against Tableau (drill and kpi, \
            integers, dates and booleans, Spark form; drill, kpi and window, numbers, DAX \
            form).",
    },
    Mapping {
        key: "OP NEG",
        tableau: "-a",
        spark: Some("(- a)"),
        dax: Some("(- a), guarded when nullable"),
        semantics: "Null in, null out. Verified against Tableau (kpi, Spark form).",
    },
    Mapping {
        key: "OP NOT",
        tableau: "NOT a",
        spark: Some("(NOT a)"),
        dax: Some("NOT(a), its null that of a"),
        semantics: "Null in, null out. In DAX the null is carried beside the value as for \
            AND, so NOT of an unknown condition does not take the branch. Verified against \
            Tableau (drill, Spark form).",
    },
    Mapping {
        key: "OP OR",
        tableau: "a OR b",
        spark: Some("(a OR b)"),
        dax: Some("(a || b), its null computed from the operands"),
        semantics: "Three-valued: true when either is true, else null when either is null. \
            In DAX as for AND. Verified against Tableau (kpi, two conditions on dates, each \
            true on some rows, Spark form).",
    },
    Mapping {
        key: "PI",
        tableau: "PI()",
        spark: Some("pi()"),
        dax: Some("PI()"),
        semantics: "π as a real. Not verified against Tableau.",
    },
    Mapping {
        key: "POWER",
        tableau: "POWER(a, b), a ^ b",
        spark: Some(
            "CASE WHEN (a < 0 AND b <> floor(b)) OR (a = 0 AND b < 0) THEN NULL ELSE \
            power(a, b) END",
        ),
        dax: Some("IF((a < 0 && b <> INT(b)) || (a = 0 && b < 0), BLANK(), POWER(a, b)), guarded"),
        semantics: "Real. Null for a negative base with a fractional exponent (Spark NaN, DAX \
            error) and for zero to a negative power (Spark infinity, DAX error); assumed null \
            in Tableau. Null when either is null. Not verified against Tableau.",
    },
    Mapping {
        key: "PROPER",
        tableau: "PROPER(s)",
        spark: Some(
            "array_join(transform(split(lower(s), '(?<=[^\\\\p{L}\\\\p{N}])', -1), w -> \
            concat(upper(substr(w, 1, 1)), substr(w, 2))), '')",
        ),
        dax: None,
        semantics: "The first letter of each word in upper case and the rest in lower case \
            (Tableau's documentation: PROPER(\"PRODUCT name\") is \"Product Name\", and \
            PROPER(\"darcy-mae\") is \"Darcy-Mae\", so a word ends at any character that is \
            not a letter or a digit). A word is a run of Unicode letters and digits (assumed: \
            the documentation names spaces and non-alphanumeric characters; an apostrophe ends \
            a word, so o'neil is O'Neil, and a digit does not, so 3rd stays 3rd). Case maps as \
            for UPPER and LOWER (ß stays ß in lower case; an initial ß would become SS, \
            assumed). Spark's initcap is not used: it splits at spaces only. Empty text is \
            empty; null in, null out. No DAX form (a derived column only). Not verified \
            against Tableau.",
    },
    Mapping {
        key: "RADIANS",
        tableau: "RADIANS(n)",
        spark: Some("radians(n)"),
        dax: Some("RADIANS(n), guarded"),
        semantics: "Degrees to radians; real; null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "REGEXP_EXTRACT",
        tableau: "REGEXP_EXTRACT(s, pattern)",
        spark: Some("CASE WHEN s RLIKE p THEN regexp_extract(s, p, 1) END, p = '(?U)' + pattern"),
        dax: None,
        semantics: "The first capturing group of the first match; null when nothing matches \
            (Spark's regexp_extract gives empty text, hence the CASE). The pattern is a literal \
            with a capturing group. Tableau documents ICU for its extracts; Spark uses Java \
            regular expressions. \
            The Spark forms prefix every pattern with (?U) (p above is '(?U)' + pattern), which \
            makes Java's \\w, \\d, \\b, the POSIX classes and (?i) Unicode-aware as ICU's are \
            (without it they are ASCII-only: an accented letter would not be a word character, \
            a fullwidth digit not a digit, and (?i) would not fold É to é). Remaining \
            differences a Tableau author could write, from the two engines' documentation: \\s \
            also matches U+000B and U+0085 in Java, not in ICU ([\\t\\n\\f\\r\\p{Z}]); ICU's set \
            difference [[a-z]--[aeiou]] is not Java syntax (both have &&); a bare script name \
            \\p{Greek} is ICU syntax, Java wants \\p{IsGreek} (general categories \\p{L} and \
            \\p{Lu} agree). Named groups, possessive and atomic forms, \\Q...\\E and \\x{...} \
            agree. DAX has no regular expressions. On a data source Tableau does not read from \
            a Hyper file it blocks as REGEXP_EXTRACT(live): on a live connection the database's \
            own regular-expression dialect decides the result, and the mapping assumes ICU's \
            regular expressions, as Tableau documents for its extracts; Tableau's results \
            were not observed on any data source. Not verified against Tableau.",
    },
    Mapping {
        key: "REGEXP_EXTRACT_NTH",
        tableau: "REGEXP_EXTRACT_NTH(s, pattern, n), n an integer literal from 1 to the \
            pattern's capturing groups",
        spark: Some("CASE WHEN s RLIKE p THEN regexp_extract(s, p, n) END"),
        dax: None,
        semantics: "The n-th capturing group of the first match; null when nothing matches, \
            as for REGEXP_EXTRACT (pattern syntax likewise). A group that takes no part in the \
            match is empty text in Spark (assumed the same in Tableau). An n of 0 blocks: \
            Tableau's documentation says it returns \"the entire string\", which may be the \
            match or s. A non-literal pattern or n blocks (function:REGEXP_EXTRACT_NTH(...)). \
            No DAX form (a derived column only). On a data source Tableau does not read from a \
            Hyper file it blocks as REGEXP_EXTRACT_NTH(live): on a live connection the \
            database's own regular-expression dialect decides the result, and the mapping \
            assumes ICU's regular expressions, as Tableau documents for its extracts; \
            Tableau's results were not observed on any data source. Not verified against Tableau.",
    },
    Mapping {
        key: "REGEXP_MATCH",
        tableau: "REGEXP_MATCH(s, pattern)",
        spark: Some("(s RLIKE p)"),
        dax: None,
        semantics: "Whether the pattern matches anywhere in s; case-sensitive unless the \
            pattern says (?i). Pattern syntax as for REGEXP_EXTRACT. Null when s is null. No \
            DAX form. On a data source Tableau does not read from a Hyper file it blocks as \
            REGEXP_MATCH(live): on a live connection the database's own regular-expression \
            dialect decides the result, and the mapping assumes ICU's regular expressions, as \
            Tableau documents for its extracts; Tableau's results were not observed on any \
            data source. Not verified against Tableau.",
    },
    Mapping {
        key: "REGEXP_REPLACE",
        tableau: "REGEXP_REPLACE(s, pattern, replacement)",
        spark: Some("regexp_replace(s, p, r)"),
        dax: None,
        semantics: "Every match replaced; $1 names a group in both syntaxes. Pattern syntax as \
            for REGEXP_EXTRACT. Null when any is null. No DAX form. On a data source Tableau \
            does not read from a Hyper file it blocks as REGEXP_REPLACE(live): on a live \
            connection the database's own regular-expression dialect decides the result, and \
            the mapping assumes ICU's regular expressions, as Tableau documents for its \
            extracts; Tableau's results were not observed on any data source. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "REPLACE",
        tableau: "REPLACE(s, from, to)",
        spark: Some("replace(s, from, to)"),
        dax: Some("SUBSTITUTE(s, from, to), guarded"),
        semantics: "Every occurrence of from replaced, case-sensitively in all three, so not \
            exposed to the model's collation; s unchanged for an empty from. Null when any is \
            null. Not verified against Tableau.",
    },
    Mapping {
        key: "RIGHT",
        tableau: "RIGHT(s, n)",
        spark: Some("right(s, n)"),
        dax: Some("RIGHT(s, MAX(n, 0)), guarded"),
        semantics: "As for LEFT, from the end. Not verified against Tableau.",
    },
    Mapping {
        key: "ROUND",
        tableau: "ROUND(n[, digits])",
        spark: Some("round(n[, digits])"),
        dax: Some("ROUND(n, digits or 0), guarded"),
        semantics: "Halves round away from zero (ROUND(-2.5) is -3) in Spark (HALF_UP on the \
            shortest decimal form of the double, so 2.675 rounds to 2.68) and in DAX; Tableau \
            is assumed to do the same. digits is an integer literal from -15 to 15; negative \
            digits round to tens, hundreds. The type is kept. Null in, null out. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "RTRIM",
        tableau: "RTRIM(s)",
        spark: Some("rtrim(s)"),
        dax: None,
        semantics: "As for LTRIM, trailing spaces. Not verified against Tableau.",
    },
    Mapping {
        key: "SIGN",
        tableau: "SIGN(n)",
        spark: Some("CAST(signum(n) AS BIGINT)"),
        dax: Some("SIGN(n), guarded"),
        semantics: "-1, 0 or 1 as an integer; null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "SIN",
        tableau: "SIN(n)",
        spark: Some("sin(n)"),
        dax: Some("SIN(n), guarded"),
        semantics: "As for COS. Not verified against Tableau.",
    },
    Mapping {
        key: "SPACE",
        tableau: "SPACE(n)",
        spark: Some("repeat(' ', n)"),
        dax: Some("REPT(\" \", MAX(n, 0)), guarded"),
        semantics: "n spaces; empty for n of 0 or less. Null in, null out. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "SPLIT",
        tableau: "SPLIT(s, delimiter, n)",
        spark: Some("split_part(s, delimiter, n)"),
        dax: None,
        semantics: "The n-th part, counted from the end when n is negative; empty text when \
            there is no such part. n is a non-zero integer literal. The delimiter matches \
            case-sensitively. DAX has no form (PATHITEM needs a single-character delimiter \
            and fails on |). Not verified against Tableau.",
    },
    Mapping {
        key: "SQRT",
        tableau: "SQRT(n)",
        spark: Some("CASE WHEN n < 0 THEN NULL ELSE sqrt(n) END"),
        dax: Some("IF(n < 0, BLANK(), SQRT(n)), guarded"),
        semantics: "Real; null for a negative n (Spark NaN, DAX error). Not verified against \
            Tableau.",
    },
    Mapping {
        key: "SQUARE",
        tableau: "SQUARE(n)",
        spark: Some("power(n, 2)"),
        dax: Some("POWER(n, 2), guarded"),
        semantics: "Real; null in, null out. Not verified against Tableau.",
    },
    Mapping {
        key: "STARTSWITH",
        tableau: "STARTSWITH(s, prefix)",
        spark: Some("(left(ltrim(s), char_length(prefix)) = prefix)"),
        dax: None,
        semantics: "As for ENDSWITH, at the start: Tableau's documentation says leading spaces \
            of s are ignored, hence ltrim, and DAX has no LTRIM. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "STR",
        tableau: "STR(n) of an integer",
        spark: Some("CAST(n AS STRING)"),
        dax: Some("FORMAT(n, \"0\"), guarded"),
        semantics: "Decimal digits with a leading minus, no separators (FORMAT's \"0\" has no \
            locale-dependent part); text is kept. Reals are mapped only when rounded (STR \
            (rounded real)), whole by construction (STR (whole real)) or of few decimal places \
            by the staged copy's statistics (STR (real of few places)); a date only as STR \
            (date); a date-time is not mapped: no capture shows Tableau's text for one. Null \
            in, null out. Verified against Tableau (drill, Spark form).",
    },
    Mapping {
        key: "STR (date)",
        tableau: "STR(d) of a date column, in a workbook of the locale en_US",
        spark: Some("CAST(d AS STRING)"),
        dax: Some("FORMAT(d, \"yyyy-MM-dd\", \"en-US\"), guarded"),
        semantics: "The date as yyyy-MM-dd, the year in four digits, the month and the day in \
            two: \"2021-06-01\". Tableau's extract engine writes the same for years below \
            1000 (\"0999-03-04\"), as do Spark and the model's FORMAT with the en-US culture \
            (both verified on Fabric, with \"9999-12-31\"; a blank is guarded, FORMAT giving \
            the empty text). The \
            planner maps it only for a date column, which the extract engine writes, and in a \
            workbook whose locale is en_US or not stated. A constant date (TODAY(), a date \
            literal) blocks as STR(constant date): Tableau computes it before the query and \
            writes it in a format of its own, \"12/16/2026\" for TODAY() in one public \
            workbook whose locale is not stated, whose rule (the workbook's, the site's or \
            the viewer's locale) is not established. Any other date (DATE(), MAKEDATE, \
            DATETRUNC, DATEADD, date arithmetic) may be typed a date-time by Tableau, whose \
            text differs, and blocks as STR(computed date); another locale blocks as STR(date, \
            locale), its text being unobserved. A date column of a data source Tableau does not \
            read from a Hyper file (no enabled Hyper extract and no connection to a Hyper file) \
            blocks as STR(date, live): the mapping follows Hyper's results, which were not \
            observed on such a data source. \
            Null in, null out. Verified against Tableau \
            (one public workbook: a comparison of STR of a date column with two literals \
            keeps exactly the months it does under this text, 7 and 1 of 96).",
    },
    Mapping {
        key: "STR (real of few places)",
        tableau: "STR(n) of a real column whose values have at most 1 to 4 decimal places",
        spark: Some(
            "CASE WHEN n IS NULL THEN NULL WHEN NOT isnan(n) AND abs(n) < 1e(15 - places) AND \
             try_cast(try_cast(n AS DECIMAL(38, places)) AS DOUBLE) = n THEN \
             regexp_replace(CAST(try_cast(n AS DECIMAL(38, places)) AS STRING), '[.]?0+$', '') \
             ELSE raise_error(...) END",
        ),
        dax: None,
        semantics: "Tableau writes a real as its shortest decimal that reads back as the same \
            double, without an exponent from 0.0001 up to 10^15 and with none of Java's \
            trailing \".0\": 26 is \"26\", 26.5 is \"26.5\", 0.1 + 0.2 is \
            \"0.30000000000000004\". Spark's text for a double is Java's, which differs, so a \
            real column is mapped only where the staged copy's statistics (offScaleCounts) \
            show that every value is a decimal of at most places digits after the point and \
            at most 15 - places before it: such a decimal has at most 15 significant \
            digits, so it is the shortest decimal of its double (two decimals of 15 digits \
            never share one), and the form writes it at that scale with the trailing zeros \
            and a bare point removed. A column with no such places (0 means whole) blocks as \
            STR(real); without statistics, statistics:missing on a live run and STR \
            offline. The form refuses by name a value off the scale, which the statistics \
            exclude. Negative values are not observed (both give \"-26.5\"), nor negative \
            zero (Tableau's extract engine and the form both give \"0\"). The form and the \
            counts were checked on Fabric (Spark 4.1) against the shortest decimal of 31 \
            doubles, among them 0.1 + 0.2, 2.675, 10^15 - 1, NaN, infinities and the smallest \
            and largest doubles. No DAX form: the \
            value is a column's. On a data source Tableau does not read from a Hyper file it \
            blocks as STR(real, live): the mapping follows Hyper's results, which were not \
            observed on such a data source. Null in, null out. \
            Verified against Tableau (one public \
            workbook: the last character of STR of a real column of whole and half values, \
            mapped to six labels, gives the capture's counts of each label, 52, 48, 46, 43, \
            37 and 11, where Java's text or two places give others).",
    },
    Mapping {
        key: "STR (rounded real)",
        tableau: "STR(ROUND(n, digits)) of a real, digits 0 or 1",
        spark: Some("CAST(try_cast(ROUND(n, digits) AS DECIMAL(38, digits)) AS STRING)"),
        dax: Some("FORMAT(ROUND(n, digits), \"0\" or \"0.0\", \"en-US\"), guarded"),
        semantics: "The rounded value with exactly digits decimal places: STR(ROUND(400.04, \
            1)) is \"400.0\" and STR(ROUND(2.9, 0)) is \"3\", with no point. A point \
            separates, no thousands are grouped, a minus leads. DAX names the en-US culture, \
            so the model's culture cannot change the point; Spark's decimal is exact at that \
            scale, and is null from 10^37 up. digits is a literal; none counts as 0. Digits \
            of 2 or more block: no capture tells exactly that many places (\"1.50\") from the \
            shortest form (\"1.5\"); nor does a bare STR of a real. Negative values are not \
            observed (both engines give \"-2.3\"), nor negative zero (both give \"0.0\"). The \
            rounding is ROUND's. On a data source Tableau does not read from a Hyper file it \
            blocks as STR(real, live): the mapping follows Hyper's results, which were not \
            observed on such a data source. Null in, null out. \
            Verified against Tableau (six public \
            workbooks: 319 values at 1 digit beside the measure they format, 23 at 0 digits, \
            and 14 more strings).",
    },
    Mapping {
        key: "STR (whole real)",
        tableau: "STR(n) of a real that holds a whole number by construction",
        spark: Some(
            "CASE WHEN n IS NULL THEN NULL WHEN n = floor(n) AND abs(n) < 1e15 THEN \
             CAST(CAST(n AS BIGINT) AS STRING) ELSE raise_error(...) END",
        ),
        dax: Some(
            "IF(n = TRUNC(n) && ABS(n) < 1E15, FORMAT(n, \"0\", \"en-US\"), ERROR(...)), \
             guarded",
        ),
        semantics: "Decimal digits with no point: STR(INT(62 / 5.0) * 5.0) is \"60\", not \
            \"60.0\". The real is whole by its form in the state planned: an integer, a whole \
            literal or real parameter value, ROUND to 0 digits or fewer, FLOAT of an integer, \
            and sums, differences, products and negations of these, and IF and CASE whose every \
            result is one of these or null. A real parameter it reads \
            makes the module serve the saved state alone, since another value may be \
            fractional. A real column is whole where the staged copy's statistics show it \
            (offScaleCounts, as for STR (real of few places)); otherwise it blocks. Both forms \
            refuse a fractional value, or one of \
            10^15 or more, by name rather than write it; neither can occur in a state served. \
            Negative values and negative zero are not observed (both engines give \"-5\" and \
            \"0\"). On a data source Tableau does not read from a Hyper file it blocks as \
            STR(real, live): the mapping follows Hyper's results, which were not observed on \
            such a data source. Null in, null out. Verified \
            against Tableau (one public workbook: the \
            labels of three worksheets binning by a real parameter of 5.0 and 2.0, as \
            \"60-64\" and \"4-5\").",
    },
    Mapping {
        key: "TABLECALC FIRST",
        tableau: "FIRST()",
        spark: None,
        dax: Some("1 - ROWNUMBER(r, ORDERBY(a), PARTITIONBY(p))"),
        semantics: "The offset to the first row of the partition (0 or negative). Every row \
            counts, whatever its measures. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC INDEX",
        tableau: "INDEX()",
        spark: None,
        dax: Some("ROWNUMBER(r, ORDERBY(a), PARTITIONBY(p))"),
        semantics: "The position in the partition from 1. Addressing and partition together are \
            the grain, so the order is total. A row whose measures are all null counts. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC LAST",
        tableau: "LAST()",
        spark: None,
        dax: Some("COUNTROWS(WINDOW(1, ABS, -1, ABS, ...)) - ROWNUMBER(...)"),
        semantics: "The offset to the last row of the partition (0 or positive). Not verified \
            against Tableau.",
    },
    Mapping {
        key: "TABLECALC LOOKUP",
        tableau: "LOOKUP(x, n)",
        spark: None,
        dax: Some("MAXX(OFFSET(n, r, ORDERBY(a), PARTITIONBY(p)), x)"),
        semantics: "The value n rows away in the partition; null outside it (OFFSET returns no \
            row). Constant n only. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC PREVIOUS_VALUE",
        tableau: "PREVIOUS_VALUE(e) + f",
        spark: None,
        dax: Some(
            "MAXX(WINDOW(1, ABS, 1, ABS, r, ORDERBY(a), PARTITIONBY(p)), e) + \
             SUMX(WINDOW(1, ABS, 0, REL, ...), f), the running sum in its blocked form where it applies",
        ),
        semantics: "This calculation's value on the previous row; e on the first row. Planned only \
            as the whole formula PREVIOUS_VALUE(e) + f (either order), e and f numbers and f never \
            null: v1 = e1 + f1 and vn = vn-1 + fn, so vn = e1 + RUNNING_SUM(f). A null e1 is null \
            on every row, as Tableau's null + x. The recurrence holds on captured marks of public \
            workbooks; every other form is refused. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RANK",
        tableau: "RANK(x, ['asc'|'desc'])",
        spark: None,
        dax: Some("IF(ISBLANK(x), BLANK(), RANK(SKIP, r, ORDERBY(x, DESC), LAST, PARTITIONBY(p)))"),
        semantics: "Competition rank (1, 2, 2, 4), descending by default. Tableau ignores nulls: \
            a null is not ranked and does not count; blanks sort last in DAX, so they never \
            precede a value. Numbers and dates only (text follows a collation). Not verified \
            against Tableau.",
    },
    Mapping {
        key: "TABLECALC RANK_DENSE",
        tableau: "RANK_DENSE(x, ['asc'|'desc'])",
        spark: None,
        dax: Some("RANK(DENSE, ...), as for RANK"),
        semantics: "Dense rank (1, 2, 2, 3); nulls as for RANK. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RANK_MODIFIED",
        tableau: "RANK_MODIFIED(x, ['asc'|'desc'])",
        spark: None,
        dax: Some("COUNTX(partition, x) + 1 - RANK(SKIP, ..., other direction)"),
        semantics: "Modified competition rank (1, 3, 3, 4): the number of non-null values at or \
            before this one. Nulls as for RANK. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RANK_UNIQUE",
        tableau: "RANK_UNIQUE(x, ['asc'|'desc'])",
        spark: None,
        dax: Some("ROWNUMBER(r, ORDERBY(x, DESC, a), LAST, PARTITIONBY(p))"),
        semantics: "Unique rank; ties broken by the addressing order, ascending (not yet proven \
            against Tableau). Nulls as for RANK. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RUNNING_AVG",
        tableau: "RUNNING_AVG(x)",
        spark: None,
        dax: Some("AVERAGEX(WINDOW(1, ABS, 0, REL, ...), x)"),
        semantics: "As WINDOW_AVG(x, FIRST(), 0). Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RUNNING_COUNT",
        tableau: "RUNNING_COUNT(x)",
        spark: None,
        dax: Some("COALESCE(COUNTX(WINDOW(1, ABS, 0, REL, ...), x), 0)"),
        semantics: "As WINDOW_COUNT(x, FIRST(), 0). Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RUNNING_MAX",
        tableau: "RUNNING_MAX(x)",
        spark: None,
        dax: Some("MAXX(WINDOW(1, ABS, 0, REL, ...), x)"),
        semantics: "As WINDOW_MAX(x, FIRST(), 0). Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RUNNING_MIN",
        tableau: "RUNNING_MIN(x)",
        spark: None,
        dax: Some("MINX(WINDOW(1, ABS, 0, REL, ...), x)"),
        semantics: "As WINDOW_MIN(x, FIRST(), 0). Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC RUNNING_SUM",
        tableau: "RUNNING_SUM(x)",
        spark: None,
        dax: Some("SUMX(WINDOW(1, ABS, 0, REL, r, ORDERBY(a), PARTITIONBY(p)), x)"),
        semantics: "The sum of the non-null values from the first row to this one; null while all \
            are null. Verified against Tableau (lod, as the running-sum quick calculation).",
    },
    Mapping {
        key: "TABLECALC SIZE",
        tableau: "SIZE()",
        spark: None,
        dax: Some("COUNTROWS(WINDOW(1, ABS, -1, ABS, r, ORDERBY(a), PARTITIONBY(p)))"),
        semantics: "The number of rows in the partition, null measures included. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "TABLECALC TOTAL",
        tableau: "TOTAL(agg)",
        spark: None,
        dax: Some("CALCULATE([agg], REMOVEFILTERS(addressing), reapplied filters)"),
        semantics: "The aggregate recomputed from the rows of the whole partition (not a sum of \
            the marks: TOTAL(COUNTD(x)) counts distinct values across the partition), after the \
            dimension filters. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_AVG",
        tableau: "WINDOW_AVG(x, [start, end])",
        spark: None,
        dax: Some("AVERAGEX(WINDOW(start, end, r, ORDERBY(a), PARTITIONBY(p)), x)"),
        semantics: "The mean of the frame's non-null values; null when there are none. The frame \
            is clipped to the partition. Without bounds, the whole partition. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_COUNT",
        tableau: "WINDOW_COUNT(x, [start, end])",
        spark: None,
        dax: Some("COALESCE(COUNTX(WINDOW(...), x), 0)"),
        semantics: "The number of non-null values in the frame; zero when there are none. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_MAX",
        tableau: "WINDOW_MAX(x, [start, end])",
        spark: None,
        dax: Some("MAXX(WINDOW(...), x)"),
        semantics: "As for WINDOW_AVG; numbers and dates. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_MEDIAN",
        tableau: "WINDOW_MEDIAN(x, [start, end])",
        spark: None,
        dax: Some("MEDIANX(FILTER(WINDOW(...), NOT ISBLANK(x)), x)"),
        semantics: "As for WINDOW_AVG. MEDIANX counts a blank as 0, so the frame is filtered \
            first (found on Fabric). Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_MIN",
        tableau: "WINDOW_MIN(x, [start, end])",
        spark: None,
        dax: Some("MINX(WINDOW(...), x)"),
        semantics: "As for WINDOW_AVG; numbers and dates. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_STDEV",
        tableau: "WINDOW_STDEV(x, [start, end])",
        spark: None,
        dax: Some("STDEVX.S over the frame's non-blank rows; BLANK() below two"),
        semantics: "Sample standard deviation of the non-null values; null for fewer than two. \
            Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_STDEVP",
        tableau: "WINDOW_STDEVP(x, [start, end])",
        spark: None,
        dax: Some("STDEVX.P over the frame's non-blank rows; BLANK() when none"),
        semantics: "Population standard deviation of the non-null values. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_SUM",
        tableau: "WINDOW_SUM(x, [start, end])",
        spark: None,
        dax: Some("SUMX(WINDOW(...), x)"),
        semantics: "As for WINDOW_AVG. Not verified against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_VAR",
        tableau: "WINDOW_VAR(x, [start, end])",
        spark: None,
        dax: Some("VARX.S over the frame's non-blank rows; BLANK() below two"),
        semantics: "Sample variance of the non-null values; null for fewer than two. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "TABLECALC WINDOW_VARP",
        tableau: "WINDOW_VARP(x, [start, end])",
        spark: None,
        dax: Some("VARX.P over the frame's non-blank rows; BLANK() when none"),
        semantics: "Population variance of the non-null values. Not verified against Tableau.",
    },
    Mapping {
        key: "TAN",
        tableau: "TAN(n)",
        spark: Some("tan(n)"),
        dax: Some("TAN(n), guarded"),
        semantics: "As for COS. Not verified against Tableau.",
    },
    Mapping {
        key: "TRIM",
        tableau: "TRIM(s)",
        spark: Some("trim(s)"),
        dax: None,
        semantics: "Without leading and trailing spaces. DAX's TRIM also collapses runs of \
            inner spaces, so there is no DAX form. Null in, null out. Not verified against \
            Tableau.",
    },
    Mapping {
        key: "UPPER",
        tableau: "UPPER(s)",
        spark: Some("upper(s)"),
        dax: None,
        semantics: "Upper case; null in, null out. Spark maps ß to SS and ligatures to their \
            letters; DAX keeps them (measured by the cross-engine check), so the function is \
            Spark only, as LOWER. Not verified against Tableau.",
    },
    Mapping {
        key: "WEEK",
        tableau: "DATEPART('week', d[, start]), WEEK(d), DATENAME('week', d[, start])",
        spark: Some(
            "((dayofyear(d) + 6 + pmod(dayofweek(trunc(d, 'YEAR')) - S, 7)) div 7), S the \
            start of week (Sunday 1)",
        ),
        dax: Some(
            "WEEKNUM(d, 1|2|12|13|14|15|16) for weeks from Sunday|Monday|...|Saturday, \
            guarded",
        ),
        semantics: "Week 1 is the week holding 1 January, however few of its days fall in \
            the year (not ISO, not a first full week). DATEPART('week') and the shelf's week \
            part begin each week on the call's start of week, else the data source's \
            (date-options@start-of-week), else Sunday (what the oracle shows for a data source \
            that states none; see WEEK START). WEEK(d) counts from Sunday whatever the data \
            source saves: observed on one workbook with its own control (a data source saved \
            with a Monday start, WEEK() in a filter counts Sunday to Saturday while the \
            shelf's week truncation of the same data source starts on Monday); a second \
            observation is wanted. DATENAME('week') is the number as text under a Sunday \
            start; under another start whether it follows that day or Sunday is not observed \
            and it blocks (datePart:WeekStartUndecided). A day the planner does not recognise \
            blocks (datePart:StartOfWeek) except for WEEK(d). Under a fiscal year start the \
            week is the FISCAL WEEK row (DATENAME blocks, datePart:FiscalYear). Spark's \
            weekofyear and DAX's default WEEKNUM do not follow it. Integer; null in, null \
            out. Verified against Tableau (drill, a date with a Sunday start; public workbook \
            J, a shelf week part with a Monday start across the 2026-2027 year boundary, 27 \
            December to 25 January: 1 to 3 January 2027 are week 1 and Monday 4 January week \
            2; public workbook H, the WEEK function under a Monday start; Spark form).",
    },
    Mapping {
        key: "WEEK START",
        tableau: "DATETRUNC('week', d[, start]), DATETRUNC('iso-week', d)",
        spark: Some(
            "date_sub(CAST(d AS DATE), pmod(dayofweek(d) - S, 7)), cast back to TIMESTAMP for a \
            date-time",
        ),
        dax: Some("DATE(YEAR(d), MONTH(d), DAY(d)) - MOD(WEEKDAY(d, 1) - S, 7), guarded"),
        semantics: "The latest start-of-week day on or before d, at midnight; may fall in the \
            previous year. Start of week as for WEEK (Monday for iso-week). The type is kept. \
            Null in, null out. Verified against Tableau (window, a date with a Sunday start: \
            every group of the view matched, and a Monday start matched none; drill, a date \
            with a Sunday start; Spark form).",
    },
    Mapping {
        key: "WEEKDAY",
        tableau: "DATEPART('weekday', d[, start])",
        spark: Some("(pmod(dayofweek(d) - S, 7) + 1)"),
        dax: Some("(MOD(WEEKDAY(d, 1) - S, 7) + 1), guarded"),
        semantics: "1 for the start of week through 7; start of week as for WEEK. DAX MOD takes \
            the divisor's sign, as Spark's pmod. Integer; null in, null out. Verified against \
            Tableau (kpi, a date with a Sunday start as a key of the view, Spark form).",
    },
    Mapping {
        key: "WINDOW AVG",
        tableau: "{FIXED d : AVG(n)} as a row value",
        spark: Some("avg(n) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "Spark partitions put nulls of d in one partition, as Tableau groups them. \
            Text keys partition by binary equality in Spark; staging checks that the data has \
            no keys that differ only in case. Not verified against Tableau.",
    },
    Mapping {
        key: "WINDOW COUNT",
        tableau: "{FIXED d : COUNT(x)} as a row value",
        spark: Some("count(x) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG; zero when the partition has no non-null value. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "WINDOW COUNTD",
        tableau: "{FIXED d : COUNTD(x)} as a row value",
        spark: Some("CAST(size(collect_set(x) OVER (PARTITION BY d)) AS BIGINT)"),
        dax: None,
        semantics: "As for WINDOW AVG. Spark has no distinct window aggregate; the set of the \
            partition's values counts them. collect_set skips nulls, so zero when the \
            partition has no non-null value, as AGG COUNTD. Numbers, dates and booleans; text \
            has its own row (WINDOW COUNTD (text)). Not verified against Tableau.",
    },
    Mapping {
        key: "WINDOW COUNTD (text)",
        tableau: "{FIXED d : COUNTD(s)} as a row value",
        spark: Some("CAST(size(collect_set(s) OVER (PARTITION BY d)) AS BIGINT)"),
        dax: None,
        semantics: "As WINDOW COUNTD, with the distinctness of AGG COUNTD (text): collect_set \
            compares exactly, so the form is used only where the column's collation keeps case \
            apart or the staged copy's statistics show no values that differ only in case \
            (caseVariants, statistics:missing otherwise; a primary collation blocks unless the \
            staged copy is plain ASCII, collation:accentInsensitive). Not \
            verified against Tableau.",
    },
    Mapping {
        key: "WINDOW MAX",
        tableau: "{FIXED d : MAX(x)} as a row value",
        spark: Some("max(x) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG. Verified against Tableau (drill and kpi, dates; drill, \
            integers).",
    },
    Mapping {
        key: "WINDOW MAX (boolean)",
        tableau: "{FIXED d : MAX(b)} as a row value",
        spark: Some("max(b) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG, with the order of AGG MAX (boolean): false before true, \
            nulls ignored, null for a partition that is all null. A partition that is all \
            null is covered by the cross-engine check only. Verified against Tableau (drill, \
            partitions holding true and false: a deliberate reversal of the order fails it).",
    },
    Mapping {
        key: "WINDOW MAX (text)",
        tableau: "{FIXED d : MAX(s)} as a row value",
        spark: Some(
            "max(s) OVER (PARTITION BY d), with the flag CASE WHEN min(s) OVER (PARTITION BY d) \
            <> max(s) OVER (PARTITION BY d) THEN TRUE ELSE FALSE END, guarded",
        ),
        dax: None,
        semantics: "The last value of the partition in the order of the column's collation; \
            nulls are ignored; null for a partition that is all null. Spark's max of text \
            compares bytes (the staged strings are UTF8_BINARY), not by Tableau's collation, \
            and the argument is often a calculated text, whose order in Tableau is not \
            established. So the form makes no claim about order: the derive step also \
            computes, as a model column, a flag set on every row of a partition whose binary \
            minimum and maximum differ, and every query that reads the value, and every \
            control listing its members, refuses (a query error naming it, guard \
            TextExtremeUndecided) when any row of the table has the flag set. When the binary \
            minimum equals the binary maximum the partition's non-null values are one text, \
            byte for byte, and that text is the extreme under every collation, with its own \
            spelling: values that differ only in case, in accents or in trailing spaces set \
            the flag. The empty text is a value, kept apart from null, in Spark and in the \
            flag. The check is on the whole table, not on the rows the view keeps, so a \
            partition the view filters out can refuse the query. Spark form verified on \
            Fabric (a partition of one value, of one value with nulls, of nulls only, of the \
            empty text with nulls, of two spellings of one word, of an accented and a plain \
            letter, of a value with and without a trailing space, and of two values; and the \
            conformance probes FIXED MIN and MAX of text over their rows); the \
            flag's condition is computed in the same engine as the value. The rule rests on one \
            value being its own extreme, which needs no observation of the order. Not \
            verified against Tableau.",
    },
    Mapping {
        key: "WINDOW MEDIAN",
        tableau: "{FIXED d : MEDIAN(n)} as a row value",
        spark: Some("percentile(n, 0.5) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG, with the interpolation of AGG MEDIAN: nulls ignored, \
            null for a partition with no value, the mean of the two middle values of an even \
            count. Real. Numbers only. Not verified against Tableau.",
    },
    Mapping {
        key: "WINDOW MIN",
        tableau: "{FIXED d : MIN(x)} as a row value",
        spark: Some("min(x) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG. Verified against Tableau (lod; drill, dates).",
    },
    Mapping {
        key: "WINDOW MIN (boolean)",
        tableau: "{FIXED d : MIN(b)} as a row value",
        spark: Some("min(b) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG, with the order of AGG MIN (boolean). Not verified \
            against Tableau.",
    },
    Mapping {
        key: "WINDOW MIN (text)",
        tableau: "{FIXED d : MIN(s)} as a row value",
        spark: Some("min(s) OVER (PARTITION BY d), with the flag of WINDOW MAX (text), guarded"),
        dax: None,
        semantics: "As WINDOW MAX (text), with the first value in the collation's order: \
            the same flag and guard, since a partition whose binary minimum equals its binary \
            maximum holds one text, which is both extremes. Spark form verified on Fabric \
            with WINDOW MAX (text). Not verified against Tableau.",
    },
    Mapping {
        key: "WINDOW PERCENTILE",
        tableau: "{FIXED d : PERCENTILE(n, p)} as a row value",
        spark: Some("percentile(n, p) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG, with the interpolation of AGG PERCENTILE. Not verified \
            against Tableau.",
    },
    Mapping {
        key: "WINDOW SUM",
        tableau: "{FIXED d : SUM(n)} as a row value",
        spark: Some("sum(n) OVER (PARTITION BY d)"),
        dax: None,
        semantics: "As for WINDOW AVG. Not verified against Tableau.",
    },
];

/// The row for `key`.
#[must_use]
pub fn mapping(key: &str) -> Option<&'static Mapping> {
    MAPPINGS.iter().find(|m| m.key == key)
}

/// Whether `key` has a verified form for `engine`.
#[must_use]
pub fn supported(key: &str, engine: Engine) -> bool {
    mapping(key).is_some_and(|m| match engine {
        Engine::Spark => m.spark.is_some(),
        Engine::Dax => m.dax.is_some(),
    })
}

/// The mapping key of an aggregation.
#[must_use]
pub const fn aggregate_key(function: AggregateFunction) -> &'static str {
    match function {
        AggregateFunction::Sum => "AGG SUM",
        AggregateFunction::Avg => "AGG AVG",
        AggregateFunction::Min => "AGG MIN",
        AggregateFunction::Max => "AGG MAX",
        AggregateFunction::Count => "AGG COUNT",
        AggregateFunction::CountD => "AGG COUNTD",
        AggregateFunction::Attribute => "AGG ATTR",
        AggregateFunction::Median => "AGG MEDIAN",
        AggregateFunction::Collect => "AGG COLLECT",
        AggregateFunction::Stdev => "AGG STDEV",
        AggregateFunction::StdevP => "AGG STDEVP",
        AggregateFunction::Var => "AGG VAR",
        AggregateFunction::VarP => "AGG VARP",
    }
}

/// The mapping key of an aggregation computed as a window (a static FIXED value per row).
#[must_use]
pub const fn window_key(function: AggregateFunction) -> &'static str {
    match function {
        AggregateFunction::Sum => "WINDOW SUM",
        AggregateFunction::Avg => "WINDOW AVG",
        AggregateFunction::Min => "WINDOW MIN",
        AggregateFunction::Max => "WINDOW MAX",
        AggregateFunction::Count => "WINDOW COUNT",
        AggregateFunction::CountD => "WINDOW COUNTD",
        AggregateFunction::Attribute => "WINDOW ATTR",
        AggregateFunction::Median => "WINDOW MEDIAN",
        AggregateFunction::Collect => "WINDOW COLLECT",
        AggregateFunction::Stdev => "WINDOW STDEV",
        AggregateFunction::StdevP => "WINDOW STDEVP",
        AggregateFunction::Var => "WINDOW VAR",
        AggregateFunction::VarP => "WINDOW VARP",
    }
}

/// The mapping key of one node (not its children); `None` for leaves, which need no mapping.
#[must_use]
pub fn key(node: &ExprNode) -> Option<&'static str> {
    Some(match node {
        ExprNode::Source { .. }
        | ExprNode::Column { .. }
        | ExprNode::Literal { .. }
        | ExprNode::Lod { .. }
        | ExprNode::Parameter { .. }
        | ExprNode::Cell { .. } => return None,
        ExprNode::Unary { op, .. } => match op {
            UnaryOperator::Neg => "OP NEG",
            UnaryOperator::Not => "OP NOT",
        },
        ExprNode::Binary { op, left, .. } => match op {
            BinaryOperator::Add => "OP +",
            BinaryOperator::Sub => "OP -",
            BinaryOperator::Mul => "OP *",
            BinaryOperator::Div => "OP /",
            BinaryOperator::And => "OP AND",
            BinaryOperator::Or => "OP OR",
            BinaryOperator::Eq | BinaryOperator::Ne
                if left.value_type == rfm_ir::plan::ScalarType::String =>
            {
                "OP = (text)"
            }
            BinaryOperator::Eq
            | BinaryOperator::Ne
            | BinaryOperator::Lt
            | BinaryOperator::Le
            | BinaryOperator::Gt
            | BinaryOperator::Ge => "OP CMP",
        },
        ExprNode::If { .. } => "IF",
        ExprNode::Call { function, args } => call_key(*function, args),
        ExprNode::Aggregate {
            function: AggregateFunction::Median,
            percentile: Some(_),
            ..
        } => "AGG PERCENTILE",
        ExprNode::Window {
            function: AggregateFunction::Median,
            percentile: Some(_),
            ..
        } => "WINDOW PERCENTILE",
        ExprNode::Aggregate { function, .. } => aggregate_key(*function),
        ExprNode::Window { function, .. } => window_key(*function),
    })
}

/// The mapping key of a function call.
fn call_key(function: ScalarFunction, args: &[TypedExpr]) -> &'static str {
    use rfm_ir::plan::ScalarType;
    match function {
        ScalarFunction::Abs => "ABS",
        ScalarFunction::IsNull => "ISNULL",
        ScalarFunction::IfNull => "IFNULL",
        ScalarFunction::DatePart { part } => match part {
            DatePart::Week | DatePart::Weekday => "DATEPART (week)",
            DatePart::My => "DATEPART (my)",
            DatePart::Mdy => "DATEPART (mdy)",
            _ => "DATEPART",
        },
        ScalarFunction::DateTrunc { part } => match part {
            DatePart::Hour | DatePart::Minute | DatePart::Second => "DATETRUNC (time)",
            DatePart::Week | DatePart::Weekday => "DATETRUNC (week)",
            DatePart::My => "DATETRUNC (my)",
            DatePart::Mdy => "DATETRUNC (mdy)",
            _ => "DATETRUNC",
        },
        ScalarFunction::DaysBetween => "DAYS BETWEEN",
        ScalarFunction::InMembers => "IN MEMBERS",
        ScalarFunction::Week { .. } => "WEEK",
        ScalarFunction::Weekday { .. } => "WEEKDAY",
        ScalarFunction::WeekTrunc { .. } => "WEEK START",
        ScalarFunction::IsoWeek => "ISOWEEK",
        ScalarFunction::IsoWeekday => "ISOWEEKDAY",
        ScalarFunction::IsoYear => "ISOYEAR",
        ScalarFunction::MonthName => "DATENAME (month)",
        ScalarFunction::WeekdayName => "DATENAME (weekday)",
        ScalarFunction::DateDiff { part, .. } => match part {
            DatePart::Weekday | DatePart::My | DatePart::Mdy => "DATEDIFF (part)",
            _ => "DATEDIFF",
        },
        ScalarFunction::DateAdd { part } => match (part, args.get(1).map(|d| d.value_type)) {
            (DatePart::Weekday | DatePart::My | DatePart::Mdy, _) => "DATEADD (part)",
            (_, Some(ScalarType::DateTime)) => "DATEADD (date-time)",
            (DatePart::Hour | DatePart::Minute | DatePart::Second, _) => "DATEADD (time)",
            _ => "DATEADD",
        },
        ScalarFunction::Round => "ROUND",
        ScalarFunction::Ceiling => "CEILING",
        ScalarFunction::Floor => "FLOOR",
        ScalarFunction::Sign => "SIGN",
        ScalarFunction::Sqrt => "SQRT",
        ScalarFunction::Square => "SQUARE",
        ScalarFunction::Exp => "EXP",
        ScalarFunction::Ln => "LN",
        ScalarFunction::Log => "LOG",
        ScalarFunction::Power => "POWER",
        ScalarFunction::Mod => "OP %",
        ScalarFunction::IntDiv => "DIV",
        ScalarFunction::Pi => "PI",
        ScalarFunction::Radians => "RADIANS",
        ScalarFunction::Degrees => "DEGREES",
        ScalarFunction::Sin => "SIN",
        ScalarFunction::Cos => "COS",
        ScalarFunction::Tan => "TAN",
        ScalarFunction::Cot => "COT",
        ScalarFunction::Asin => "ASIN",
        ScalarFunction::Acos => "ACOS",
        ScalarFunction::Atan => "ATAN",
        ScalarFunction::Atan2 => "ATAN2",
        ScalarFunction::Least => "MIN (two values)",
        ScalarFunction::Greatest => "MAX (two values)",
        ScalarFunction::Len => "LEN",
        ScalarFunction::Left => "LEFT",
        ScalarFunction::Right => "RIGHT",
        ScalarFunction::Mid => "MID",
        ScalarFunction::Upper => "UPPER",
        ScalarFunction::Lower => "LOWER",
        ScalarFunction::Trim => "TRIM",
        ScalarFunction::LTrim => "LTRIM",
        ScalarFunction::RTrim => "RTRIM",
        ScalarFunction::Contains => "CONTAINS",
        ScalarFunction::StartsWith => "STARTSWITH",
        ScalarFunction::EndsWith => "ENDSWITH",
        ScalarFunction::Find => "FIND",
        ScalarFunction::Replace => "REPLACE",
        ScalarFunction::Concat => "OP + (text)",
        ScalarFunction::Split => "SPLIT",
        ScalarFunction::Space => "SPACE",
        ScalarFunction::Ascii => "ASCII",
        ScalarFunction::Char => "CHAR",
        ScalarFunction::RegexpMatch => "REGEXP_MATCH",
        ScalarFunction::RegexpExtract => "REGEXP_EXTRACT",
        ScalarFunction::RegexpReplace => "REGEXP_REPLACE",
        ScalarFunction::Str if args.len() == 2 => "STR (rounded real)",
        ScalarFunction::Str
            if args
                .first()
                .is_some_and(|a| a.value_type == ScalarType::Real) =>
        {
            "STR (whole real)"
        }
        ScalarFunction::Str
            if args
                .first()
                .is_some_and(|a| a.value_type == ScalarType::Date) =>
        {
            "STR (date)"
        }
        ScalarFunction::Str => "STR",
        ScalarFunction::StrPlaces { .. } => "STR (real of few places)",
        ScalarFunction::ToInteger => match args.first().map(|a| a.value_type) {
            Some(ScalarType::String) => "INT (text)",
            _ => "INT",
        },
        ScalarFunction::ToReal => match args.first().map(|a| a.value_type) {
            Some(ScalarType::String) => "FLOAT (text)",
            _ => "FLOAT",
        },
        ScalarFunction::ToDate => "DATE",
        ScalarFunction::ToDateTime => "DATETIME",
        ScalarFunction::FiscalDatePart { part, .. } => match part {
            DatePart::Quarter => "FISCAL QUARTER",
            _ => "FISCAL YEAR",
        },
        ScalarFunction::FiscalDateTrunc { part, .. } => match part {
            DatePart::Quarter => "FISCAL QUARTER START",
            _ => "FISCAL YEAR START",
        },
        ScalarFunction::FiscalWeek { .. } => "FISCAL WEEK",
        ScalarFunction::IsoQuarter => "ISOQUARTER",
        ScalarFunction::MakeDate => "MAKEDATE",
        ScalarFunction::MakeTime => "MAKETIME",
        ScalarFunction::DateParse { .. } => "DATEPARSE",
        ScalarFunction::Proper => "PROPER",
        ScalarFunction::FindNth => "FINDNTH",
        ScalarFunction::RegexpExtractNth => "REGEXP_EXTRACT_NTH",
    }
}

/// The row of `MIN` or `MAX` of a text (`function` is one of the two): DAX has its form only
/// through the column's rank ([`rfm_ir::plan::QueryPlan::text_ranks`]).
#[must_use]
pub const fn text_extreme_key(function: AggregateFunction) -> &'static str {
    match function {
        AggregateFunction::Max => "AGG MAX (text)",
        _ => "AGG MIN (text)",
    }
}

/// The decimal places of `STR (rounded real)`: its second argument, a literal 0 or 1.
pub(crate) fn str_digits(digits: &TypedExpr) -> Option<u8> {
    match &digits.node {
        ExprNode::Literal {
            value: rfm_ir::plan::Literal::Integer { value: 0 },
        } => Some(0),
        ExprNode::Literal {
            value: rfm_ir::plan::Literal::Integer { value: 1 },
        } => Some(1),
        _ => None,
    }
}

/// Every key in `expr` without a verified form for `engine`, sorted and deduplicated.
#[must_use]
pub fn unsupported(expr: &TypedExpr, engine: Engine) -> Vec<&'static str> {
    let mut out = Vec::new();
    visit(expr, &mut |e| {
        if let Some(k) = key(&e.node)
            && !supported(k, engine)
        {
            out.push(k);
        }
        if let Some(k) = text_restriction(e, engine)
            && !supported(k, engine)
        {
            out.push(k);
        }
        if let Some(k) = operand_restriction(e)
            && !supported(k, engine)
        {
            out.push(k);
        }
        if let ExprNode::Aggregate {
            function,
            arg,
            percentile,
        } = &e.node
        {
            match (&arg.node, percentile) {
                (ExprNode::Lod { .. }, Some(_)) => out.push("AGG PERCENTILE (level of detail)"),
                (ExprNode::Lod { .. }, None) => out.extend(statistic_of_lod(*function)),
                (ExprNode::Column { .. }, _) | (_, None) => {}
                (_, Some(_)) if engine == Engine::Dax => out.push("AGG PERCENTILE (condition)"),
                (_, Some(_)) => {}
            }
        }
    });
    out.sort_unstable();
    out.dedup();
    out
}

/// Every row of the table `expr` exercises in either engine, whether or not it has a form:
/// each node's [`key`] and the rows that restrict it by operand type or collation; sorted and
/// deduplicated.
#[must_use]
pub fn rows(expr: &TypedExpr) -> Vec<&'static str> {
    let mut out = Vec::new();
    visit(expr, &mut |e| {
        out.extend(key(&e.node));
        out.extend(operand_restriction(e));
        out.extend(text_restriction(e, Engine::Dax));
        out.extend(text_restriction(e, Engine::Spark));
    });
    out.sort_unstable();
    out.dedup();
    out
}

/// A value an engine must hold as Tableau does, whatever its form: a boolean that can be null,
/// as a measure's value, has its own row (`BOOLEAN (null)`), since DAX computes no blank
/// boolean; `Some` when that row has no form for `engine`.
#[must_use]
pub fn result_restriction(expr: &TypedExpr, engine: Engine) -> Option<&'static str> {
    const KEY: &str = "BOOLEAN (null)";
    (expr.value_type == rfm_ir::plan::ScalarType::Boolean
        && expr.nullable
        && !supported(KEY, engine))
    .then_some(KEY)
}

/// The statistics have no stated form over a level-of-detail value: they would have to count
/// each combination of the value's grain once, which the column forms do not.
#[must_use]
pub const fn statistic_of_lod(function: AggregateFunction) -> Option<&'static str> {
    match function {
        AggregateFunction::Median => Some("AGG MEDIAN (level of detail)"),
        AggregateFunction::Stdev => Some("AGG STDEV (level of detail)"),
        AggregateFunction::StdevP => Some("AGG STDEVP (level of detail)"),
        AggregateFunction::Var => Some("AGG VAR (level of detail)"),
        AggregateFunction::VarP => Some("AGG VARP (level of detail)"),
        _ => None,
    }
}

/// The aggregation rows above whose stated operand types exclude the argument's type, in both
/// engines: SUM and AVG are for numbers; MIN, MAX and ATTR for numbers, dates and text (text
/// is restricted per engine by [`text_restriction`]), and for booleans where a row of their
/// own (`AGG MAX (boolean)`, ...) states a form. Tableau accepts AVG, MIN and MAX of
/// other types with semantics no row states; the engines would accept some of them with
/// different ones (DAX SUM of a date column is a number of days).
fn operand_restriction(expr: &TypedExpr) -> Option<&'static str> {
    use rfm_ir::plan::ScalarType;
    let (function, arg, window, percentile) = match &expr.node {
        ExprNode::Aggregate {
            function,
            arg,
            percentile,
        } => (*function, arg, false, percentile.is_some()),
        ExprNode::Window {
            function,
            arg,
            percentile,
            ..
        } => (*function, arg, true, percentile.is_some()),
        _ => return None,
    };
    let t = arg.value_type;
    let allowed = match function {
        AggregateFunction::Sum
        | AggregateFunction::Avg
        | AggregateFunction::Median
        | AggregateFunction::Stdev
        | AggregateFunction::StdevP
        | AggregateFunction::Var
        | AggregateFunction::VarP => t.is_numeric(),
        AggregateFunction::Min | AggregateFunction::Max | AggregateFunction::Attribute => {
            t != ScalarType::Boolean
        }
        _ => true,
    };
    if allowed {
        return None;
    }
    Some(match (window, function, t) {
        (false, AggregateFunction::Sum, ScalarType::Boolean) => "AGG SUM (boolean)",
        (false, AggregateFunction::Sum, ScalarType::String) => "AGG SUM (text)",
        (false, AggregateFunction::Sum, _) => "AGG SUM (date)",
        (false, AggregateFunction::Avg, ScalarType::Boolean) => "AGG AVG (boolean)",
        (false, AggregateFunction::Avg, ScalarType::String) => "AGG AVG (text)",
        (false, AggregateFunction::Avg, _) => "AGG AVG (date)",
        (false, AggregateFunction::Min, _) => "AGG MIN (boolean)",
        (false, AggregateFunction::Max, _) => "AGG MAX (boolean)",
        (false, AggregateFunction::Attribute, _) => "AGG ATTR (boolean)",
        (false, AggregateFunction::Median, _) if percentile => "AGG PERCENTILE (not a number)",
        (false, AggregateFunction::Median, _) => "AGG MEDIAN (not a number)",
        (false, AggregateFunction::Stdev | AggregateFunction::StdevP, _) => {
            "AGG STDEV (not a number)"
        }
        (false, _, _) => "AGG VAR (not a number)",
        (true, AggregateFunction::Sum, ScalarType::Boolean) => "WINDOW SUM (boolean)",
        (true, AggregateFunction::Sum, ScalarType::String) => "WINDOW SUM (text)",
        (true, AggregateFunction::Sum, _) => "WINDOW SUM (date)",
        (true, AggregateFunction::Avg, ScalarType::Boolean) => "WINDOW AVG (boolean)",
        (true, AggregateFunction::Avg, ScalarType::String) => "WINDOW AVG (text)",
        (true, AggregateFunction::Avg, _) => "WINDOW AVG (date)",
        (true, AggregateFunction::Min, _) => "WINDOW MIN (boolean)",
        (true, AggregateFunction::Max, _) => "WINDOW MAX (boolean)",
        (true, AggregateFunction::Attribute, _) => "WINDOW ATTR (boolean)",
        (true, _, _) => "WINDOW STATISTIC (not a number)",
    })
}

/// The rows above that restrict text operands by collation: a key without a form for `engine`
/// blocks there; `AGG COUNTD (text)` and `WINDOW COUNTD (text)` have forms, which the
/// `caseVariants` rule guards, `AGG MIN (text)` and `AGG MAX (text)` a DAX form through a
/// rank column, which the planner blocks where no rank applies
/// ([`text_extreme_key`]), and `WINDOW MIN (text)` and `WINDOW MAX (text)` a Spark form that
/// every query reading it guards ([`rfm_ir::plan::QueryPlan::undecided_extremes`]).
fn text_restriction(expr: &TypedExpr, engine: Engine) -> Option<&'static str> {
    use rfm_ir::plan::ScalarType;
    let text = |e: &TypedExpr| e.value_type == ScalarType::String;
    match (&expr.node, engine) {
        (
            ExprNode::Aggregate {
                function: AggregateFunction::CountD,
                arg,
                ..
            },
            _,
        ) if text(arg) => Some("AGG COUNTD (text)"),
        (ExprNode::Aggregate { function, arg, .. }, Engine::Dax) if text(arg) => match function {
            AggregateFunction::Min => Some("AGG MIN (text)"),
            AggregateFunction::Max => Some("AGG MAX (text)"),
            _ => None,
        },
        (ExprNode::Aggregate { function, arg, .. }, Engine::Spark) if text(arg) => match function {
            AggregateFunction::Min => Some("AGG MIN (text)"),
            AggregateFunction::Max => Some("AGG MAX (text)"),
            _ => None,
        },
        (ExprNode::Window { function, arg, .. }, Engine::Spark) if text(arg) => match function {
            AggregateFunction::CountD => Some("WINDOW COUNTD (text)"),
            AggregateFunction::Min => Some("WINDOW MIN (text)"),
            AggregateFunction::Max => Some("WINDOW MAX (text)"),
            _ => None,
        },
        (ExprNode::Binary { op, left, right }, _)
            if matches!(
                op,
                BinaryOperator::Lt | BinaryOperator::Le | BinaryOperator::Gt | BinaryOperator::Ge
            ) && (text(left) || text(right)) =>
        {
            Some("OP CMP (text)")
        }
        (ExprNode::Call { function, args }, Engine::Dax)
            if *function == ScalarFunction::IsNull && args.iter().any(text) =>
        {
            Some("ISNULL (text)")
        }
        _ => None,
    }
}

/// Calls `f` on `expr` and every sub-expression, parents first.
pub fn visit(expr: &TypedExpr, f: &mut impl FnMut(&TypedExpr)) {
    f(expr);
    match &expr.node {
        ExprNode::Source { .. }
        | ExprNode::Column { .. }
        | ExprNode::Literal { .. }
        | ExprNode::Lod { .. }
        | ExprNode::Parameter { .. }
        | ExprNode::Cell { .. } => {}
        ExprNode::Unary { operand, .. } => visit(operand, f),
        ExprNode::Binary { left, right, .. } => {
            visit(left, f);
            visit(right, f);
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                visit(&branch.when, f);
                visit(&branch.then, f);
            }
            if let Some(otherwise) = otherwise {
                visit(otherwise, f);
            }
        }
        ExprNode::Call { args, .. } => {
            for arg in args {
                visit(arg, f);
            }
        }
        ExprNode::Aggregate { arg, .. } => visit(arg, f),
        ExprNode::Window {
            arg, partition_by, ..
        } => {
            visit(arg, f);
            for p in partition_by {
                visit(p, f);
            }
        }
    }
}

/// One node of each operator, function (with every date part) and aggregation the plan can
/// hold, over well-typed operands: `value` makes an operand of a scalar node, `column` the
/// argument of an aggregate or a window. The emitters' tests check against it that each emits
/// exactly what this table says it does.
#[cfg(test)]
pub(crate) fn samples(
    value: &dyn Fn(rfm_ir::plan::ScalarType) -> TypedExpr,
    column: &dyn Fn(rfm_ir::plan::ScalarType) -> TypedExpr,
) -> Vec<TypedExpr> {
    use rfm_ir::plan::ScalarType as T;
    let node = |value_type: T, node: ExprNode| TypedExpr {
        value_type,
        nullable: true,
        node,
    };
    let call = |t: T, function: ScalarFunction, args: Vec<TypedExpr>| {
        node(t, ExprNode::Call { function, args })
    };
    let parts = [
        DatePart::Year,
        DatePart::Quarter,
        DatePart::Month,
        DatePart::Week,
        DatePart::Weekday,
        DatePart::Day,
        DatePart::Hour,
        DatePart::Minute,
        DatePart::Second,
        DatePart::My,
        DatePart::Mdy,
    ];
    let aggregates = [
        AggregateFunction::Sum,
        AggregateFunction::Avg,
        AggregateFunction::Min,
        AggregateFunction::Max,
        AggregateFunction::Count,
        AggregateFunction::CountD,
        AggregateFunction::Attribute,
        AggregateFunction::Median,
        AggregateFunction::Collect,
        AggregateFunction::Stdev,
        AggregateFunction::StdevP,
        AggregateFunction::Var,
        AggregateFunction::VarP,
    ];
    let mut out = vec![
        call(T::Real, ScalarFunction::Abs, vec![value(T::Real)]),
        call(T::Boolean, ScalarFunction::IsNull, vec![value(T::Real)]),
        call(
            T::Real,
            ScalarFunction::IfNull,
            vec![value(T::Real), value(T::Real)],
        ),
        call(
            T::Real,
            ScalarFunction::DaysBetween,
            vec![value(T::Date), value(T::Date)],
        ),
        call(
            T::Boolean,
            ScalarFunction::InMembers,
            vec![
                value(T::String),
                node(
                    T::String,
                    ExprNode::Literal {
                        value: rfm_ir::plan::Literal::String {
                            value: "a".to_owned(),
                        },
                    },
                ),
            ],
        ),
        node(
            T::Real,
            ExprNode::Unary {
                op: UnaryOperator::Neg,
                operand: Box::new(value(T::Real)),
            },
        ),
        node(
            T::Boolean,
            ExprNode::Unary {
                op: UnaryOperator::Not,
                operand: Box::new(value(T::Boolean)),
            },
        ),
        node(
            T::Real,
            ExprNode::If {
                branches: vec![rfm_ir::plan::Branch {
                    when: value(T::Boolean),
                    then: value(T::Real),
                }],
                otherwise: Some(Box::new(value(T::Real))),
            },
        ),
    ];
    for t in [T::Date, T::DateTime] {
        for part in parts {
            out.push(call(
                T::Integer,
                ScalarFunction::DatePart { part },
                vec![value(t)],
            ));
            let time = matches!(part, DatePart::Hour | DatePart::Minute | DatePart::Second);
            if !(time && t == T::Date) {
                out.push(call(t, ScalarFunction::DateTrunc { part }, vec![value(t)]));
            }
        }
        for part in [DatePart::Year, DatePart::Quarter] {
            out.push(call(
                T::Integer,
                ScalarFunction::FiscalDatePart { part, start: 4 },
                vec![value(t)],
            ));
            out.push(call(
                t,
                ScalarFunction::FiscalDateTrunc { part, start: 4 },
                vec![value(t)],
            ));
        }
        out.push(call(
            T::Integer,
            ScalarFunction::FiscalWeek {
                start: 4,
                week_start: rfm_ir::plan::DayOfWeek::Sunday,
            },
            vec![value(t)],
        ));
    }
    for op in [
        BinaryOperator::Add,
        BinaryOperator::Sub,
        BinaryOperator::Mul,
        BinaryOperator::Div,
        BinaryOperator::Eq,
        BinaryOperator::Ne,
        BinaryOperator::Lt,
        BinaryOperator::Le,
        BinaryOperator::Gt,
        BinaryOperator::Ge,
    ] {
        let t = if matches!(
            op,
            BinaryOperator::Add | BinaryOperator::Sub | BinaryOperator::Mul | BinaryOperator::Div
        ) {
            T::Real
        } else {
            T::Boolean
        };
        out.push(node(
            t,
            ExprNode::Binary {
                op,
                left: Box::new(value(T::Real)),
                right: Box::new(value(T::Real)),
            },
        ));
    }
    for op in [BinaryOperator::And, BinaryOperator::Or] {
        out.push(node(
            T::Boolean,
            ExprNode::Binary {
                op,
                left: Box::new(value(T::Boolean)),
                right: Box::new(value(T::Boolean)),
            },
        ));
    }
    for function in aggregates {
        let arg = column(T::Real);
        out.push(node(
            T::Real,
            ExprNode::Aggregate {
                function,
                arg: Box::new(arg.clone()),
                percentile: None,
            },
        ));
        out.push(node(
            T::Real,
            ExprNode::Window {
                function,
                arg: Box::new(arg.clone()),
                partition_by: vec![column(T::String)],
                percentile: None,
            },
        ));
    }
    out.push(node(
        T::Real,
        ExprNode::Aggregate {
            function: AggregateFunction::Median,
            arg: Box::new(column(T::Real)),
            percentile: Some("0.25".to_owned()),
        },
    ));
    out.push(node(
        T::Real,
        ExprNode::Window {
            function: AggregateFunction::Median,
            arg: Box::new(column(T::Real)),
            partition_by: vec![column(T::String)],
            percentile: Some("0.25".to_owned()),
        },
    ));
    out.push(node(
        T::String,
        ExprNode::Aggregate {
            function: AggregateFunction::Attribute,
            arg: Box::new(column(T::String)),
            percentile: None,
        },
    ));
    out.extend(new_samples(value));
    out
}

/// The samples of the functions added with the week rule and the function library.
#[cfg(test)]
fn new_samples(value: &dyn Fn(rfm_ir::plan::ScalarType) -> TypedExpr) -> Vec<TypedExpr> {
    use ScalarFunction as F;
    use rfm_ir::plan::{DayOfWeek, ScalarType as T};
    let call = |value_type: T, function: ScalarFunction, args: Vec<TypedExpr>| TypedExpr {
        value_type,
        nullable: true,
        node: ExprNode::Call { function, args },
    };
    let digits = TypedExpr {
        value_type: T::Integer,
        nullable: false,
        node: ExprNode::Literal {
            value: rfm_ir::plan::Literal::Integer { value: 2 },
        },
    };
    let parts = [
        DatePart::Year,
        DatePart::Quarter,
        DatePart::Month,
        DatePart::Week,
        DatePart::Weekday,
        DatePart::Day,
        DatePart::Hour,
        DatePart::Minute,
        DatePart::Second,
        DatePart::My,
        DatePart::Mdy,
    ];
    let mut out = Vec::new();
    for t in [T::Date, T::DateTime] {
        for start in DayOfWeek::ALL {
            out.push(call(T::Integer, F::Week { start }, vec![value(t)]));
            out.push(call(T::Integer, F::Weekday { start }, vec![value(t)]));
            out.push(call(t, F::WeekTrunc { start }, vec![value(t)]));
        }
        for f in [F::IsoWeek, F::IsoWeekday, F::IsoYear, F::IsoQuarter] {
            out.push(call(T::Integer, f, vec![value(t)]));
        }
        out.push(call(T::String, F::MonthName, vec![value(t)]));
        out.push(call(T::String, F::WeekdayName, vec![value(t)]));
        for part in parts {
            let start = DayOfWeek::Monday;
            out.push(call(
                T::Integer,
                F::DateDiff { part, start },
                vec![value(t), value(t)],
            ));
            out.push(call(
                t,
                F::DateAdd { part },
                vec![value(T::Integer), value(t)],
            ));
        }
    }
    out.push(call(T::Date, F::ToDate, vec![value(T::DateTime)]));
    out.push(call(T::DateTime, F::ToDateTime, vec![value(T::Date)]));
    for f in [
        F::Round,
        F::Sqrt,
        F::Square,
        F::Exp,
        F::Ln,
        F::Log,
        F::Radians,
        F::Degrees,
        F::Sin,
        F::Cos,
        F::Tan,
        F::Cot,
        F::Asin,
        F::Acos,
        F::Atan,
    ] {
        out.push(call(T::Real, f, vec![value(T::Real)]));
    }
    for f in [F::Ceiling, F::Floor, F::Sign, F::ToInteger] {
        out.push(call(T::Integer, f, vec![value(T::Real)]));
    }
    out.push(call(T::Real, F::Round, vec![value(T::Real), digits]));
    for f in [F::Log, F::Power, F::Atan2, F::Least, F::Greatest] {
        out.push(call(T::Real, f, vec![value(T::Real), value(T::Real)]));
    }
    for f in [F::Mod, F::IntDiv] {
        out.push(call(
            T::Integer,
            f,
            vec![value(T::Integer), value(T::Integer)],
        ));
    }
    out.push(call(T::Real, F::Pi, Vec::new()));
    out.push(call(T::Real, F::ToReal, vec![value(T::Integer)]));
    let text_calls: [(ScalarFunction, &[T], T); 28] = [
        (F::Len, &[T::String], T::Integer),
        (F::Left, &[T::String, T::Integer], T::String),
        (F::Right, &[T::String, T::Integer], T::String),
        (F::Mid, &[T::String, T::Integer], T::String),
        (F::Mid, &[T::String, T::Integer, T::Integer], T::String),
        (F::Upper, &[T::String], T::String),
        (F::Lower, &[T::String], T::String),
        (F::Trim, &[T::String], T::String),
        (F::LTrim, &[T::String], T::String),
        (F::RTrim, &[T::String], T::String),
        (F::Contains, &[T::String, T::String], T::Boolean),
        (F::StartsWith, &[T::String, T::String], T::Boolean),
        (F::EndsWith, &[T::String, T::String], T::Boolean),
        (F::Find, &[T::String, T::String], T::Integer),
        (F::Find, &[T::String, T::String, T::Integer], T::Integer),
        (F::Replace, &[T::String, T::String, T::String], T::String),
        (F::Concat, &[T::String, T::String], T::String),
        (F::Split, &[T::String, T::String, T::Integer], T::String),
        (F::Space, &[T::Integer], T::String),
        (F::Ascii, &[T::String], T::Integer),
        (F::Char, &[T::Integer], T::String),
        (F::RegexpMatch, &[T::String, T::String], T::Boolean),
        (F::RegexpExtract, &[T::String, T::String], T::String),
        (
            F::RegexpReplace,
            &[T::String, T::String, T::String],
            T::String,
        ),
        (F::Str, &[T::Integer], T::String),
        (F::Str, &[T::Real], T::String),
        (F::Str, &[T::Date], T::String),
        (F::StrPlaces { places: 2 }, &[T::Real], T::String),
    ];
    for (f, params, result) in text_calls {
        out.push(call(result, f, params.iter().map(|t| value(*t)).collect()));
    }
    for op in [BinaryOperator::Eq, BinaryOperator::Ne] {
        out.push(TypedExpr {
            value_type: T::Boolean,
            nullable: true,
            node: ExprNode::Binary {
                op,
                left: Box::new(value(T::String)),
                right: Box::new(value(T::String)),
            },
        });
    }
    out.extend(library_samples(value));
    out
}

/// The samples of the functions added to close the unmapped list.
#[cfg(test)]
fn library_samples(value: &dyn Fn(rfm_ir::plan::ScalarType) -> TypedExpr) -> Vec<TypedExpr> {
    use ScalarFunction as F;
    use rfm_ir::plan::{Literal, ScalarType as T};
    let call = |value_type: T, function: ScalarFunction, args: Vec<TypedExpr>| TypedExpr {
        value_type,
        nullable: true,
        node: ExprNode::Call { function, args },
    };
    let literal = |value_type: T, value: Literal| TypedExpr {
        value_type,
        nullable: false,
        node: ExprNode::Literal { value },
    };
    let two = literal(T::Integer, Literal::Integer { value: 2 });
    let pattern = literal(
        T::String,
        Literal::String {
            value: "yyyy-MM-dd HH:mm".to_owned(),
        },
    );
    let integers = || vec![value(T::Integer), value(T::Integer), value(T::Integer)];
    vec![
        call(T::Date, F::MakeDate, integers()),
        call(T::DateTime, F::MakeTime, integers()),
        call(
            T::DateTime,
            F::DateParse {
                locale: rfm_ir::plan::DateLocale::EnUs,
            },
            vec![pattern, value(T::String)],
        ),
        call(T::String, F::Proper, vec![value(T::String)]),
        call(
            T::Integer,
            F::FindNth,
            vec![value(T::String), value(T::String), two.clone()],
        ),
        call(
            T::String,
            F::RegexpExtractNth,
            vec![value(T::String), value(T::String), two],
        ),
    ]
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_and_unique() {
        for pair in MAPPINGS.windows(2) {
            if let [a, b] = pair {
                assert!(a.key < b.key, "{} before {}", a.key, b.key);
            }
        }
    }

    #[test]
    fn unmapped_keys_are_unsupported() {
        assert!(supported("AGG MEDIAN", Engine::Dax));
        assert!(!supported("AGG MEDIAN (level of detail)", Engine::Dax));
        assert!(!supported("WINDOW SUM", Engine::Dax));
        assert!(supported("WINDOW SUM", Engine::Spark));
        assert!(!supported("INT (text)", Engine::Dax));
        assert!(!supported("FLOAT (text)", Engine::Dax));
        assert!(!supported("WINDOW COUNTD (text)", Engine::Dax));
        assert!(!supported("WINDOW MIN (text)", Engine::Dax));
        assert!(supported("WINDOW MIN (text)", Engine::Spark));
        assert!(!supported("TRIM", Engine::Dax));
        assert!(!supported("CHAR", Engine::Spark));
    }

    #[test]
    fn every_semantics_says_whether_it_is_verified_against_tableau() {
        for m in MAPPINGS {
            let verified = m
                .semantics
                .rsplit_once("Verified against Tableau (")
                .is_some_and(|(_, on)| on.ends_with(").") && !on[..on.len() - 2].contains(')'));
            assert!(
                verified || m.semantics.ends_with("Not verified against Tableau."),
                "{}: {}",
                m.key,
                m.semantics
            );
        }
    }
}
