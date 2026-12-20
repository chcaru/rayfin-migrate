//! The fiscal date parts in both engines: the rows `DATEPART (fiscal year)`, `DATEPART (fiscal
//! quarter)`, `DATEPART (fiscal week)`, `DATETRUNC (fiscal year)` and `DATETRUNC (fiscal
//! quarter)` of the function table. A data source whose fiscal year starts in month `s` (2 to
//! 12) numbers the fiscal year by the calendar year it ends in, begins its first quarter in
//! month `s`, and counts week 1 from the week holding the first day of the fiscal year.
//!
//! Each form uses only month arithmetic and the start of the week, which both engines compute
//! the same way, so that a fiscal part of a date and of a date-time agree: the year is
//! `YEAR(d) + (MONTH(d) >= s)`, the quarter `(MONTH(d) - s) mod 12 div 3 + 1`, the first day of
//! the fiscal year `(MONTH(d) - s) mod 12` months before the first of `d`'s month, and the week
//! the whole weeks from that day's week to `d`'s, plus one.

use rfm_ir::plan::{ScalarFunction, ScalarType};
use rfm_ir::semantic::DatePart;

/// The months from the first month of the fiscal year or quarter to `d`'s month.
fn spark_months_in(x: &str, start: u8, part: DatePart) -> String {
    let period = if part == DatePart::Quarter { 3 } else { 12 };
    format!("pmod(month({x}) - {start}, {period})")
}

/// The first day of the fiscal year or quarter, as a date.
fn spark_first_day(x: &str, start: u8, part: DatePart) -> String {
    format!(
        "add_months(trunc({x}, 'MM'), 0 - {})",
        spark_months_in(x, start, part)
    )
}

/// The Spark form of a fiscal function of `x`, or `None` for another function or part.
pub(crate) fn spark(function: ScalarFunction, x: &str, value_type: ScalarType) -> Option<String> {
    Some(match function {
        ScalarFunction::FiscalDatePart {
            part: DatePart::Year,
            start,
        } => format!("(year({x}) + CASE WHEN month({x}) >= {start} THEN 1 ELSE 0 END)"),
        ScalarFunction::FiscalDatePart {
            part: DatePart::Quarter,
            start,
        } => format!("({} div 3 + 1)", spark_months_in(x, start, DatePart::Year)),
        ScalarFunction::FiscalDateTrunc {
            part: part @ (DatePart::Year | DatePart::Quarter),
            start,
        } => {
            let first = spark_first_day(x, start, part);
            if value_type == ScalarType::Date {
                first
            } else {
                format!("CAST({first} AS TIMESTAMP)")
            }
        }
        ScalarFunction::FiscalWeek { start, week_start } => {
            let first = spark_first_day(x, start, DatePart::Year);
            format!(
                "(datediff({}, {}) div 7 + 1)",
                crate::sql::week_start(x, week_start),
                crate::sql::week_start(&first, week_start)
            )
        }
        _ => return None,
    })
}

/// The months from the first month of the fiscal year or quarter to `v`'s month. DAX's `MOD`
/// takes the sign of the divisor, as Spark's `pmod` does.
fn dax_months_in(v: &str, start: u8, part: DatePart) -> String {
    let period = if part == DatePart::Quarter { 3 } else { 12 };
    format!("MOD(MONTH({v}) - {start}, {period})")
}

/// The first day of the fiscal year or quarter. `DATE` rolls a month below 1 into the year
/// before.
fn dax_first_day(v: &str, start: u8, part: DatePart) -> String {
    format!(
        "DATE(YEAR({v}), MONTH({v}) - {}, 1)",
        dax_months_in(v, start, part)
    )
}

/// The DAX form of a fiscal function of `v` (a variable that is not blank), or `None` for
/// another function or part. A truncation is a date-time at midnight, as `DATETRUNC`'s DAX
/// form is for either type.
pub(crate) fn dax(function: ScalarFunction, v: &str) -> Option<String> {
    Some(match function {
        ScalarFunction::FiscalDatePart {
            part: DatePart::Year,
            start,
        } => format!("(YEAR({v}) + IF(MONTH({v}) >= {start}, 1, 0))"),
        ScalarFunction::FiscalDatePart {
            part: DatePart::Quarter,
            start,
        } => format!(
            "(QUOTIENT({}, 3) + 1)",
            dax_months_in(v, start, DatePart::Year)
        ),
        ScalarFunction::FiscalDateTrunc {
            part: part @ (DatePart::Year | DatePart::Quarter),
            start,
        } => dax_first_day(v, start, part),
        ScalarFunction::FiscalWeek { start, week_start } => {
            let first = dax_first_day(v, start, DatePart::Year);
            format!(
                "(QUOTIENT({} - {}, 7) + 1)",
                crate::dax::week_start(v, week_start),
                crate::dax::week_start(&first, week_start)
            )
        }
        _ => return None,
    })
}
