//! Normalization: every cell becomes a [`Norm`] of its column's comparison type.
//!
//! The rules are documented as a table in the parent module.

use std::cmp::Ordering;

use rfm_ir::gates::{BooleanEncoding, Cell, ValueType, temporal};
use rfm_ir::oracle::NonFinite;

/// Largest integer such that every integer up to it is exactly representable as an `f64`.
const EXACT_INTEGER_LIMIT: f64 = 9_007_199_254_740_992.0;

/// A normalized cell. Equality is exact; real columns compare their [`Norm::Real`] values within
/// a tolerance elsewhere.
#[derive(Debug, Clone)]
pub(super) enum Norm {
    Null,
    Bool(bool),
    Int(i64),
    /// A finite real; negative zero is stored as zero.
    Real(f64),
    Text(String),
    /// Days from 1970-01-01.
    Date(i64),
    /// Milliseconds from 1970-01-01T00:00:00.
    DateTime(i64),
    NaN,
    PosInf,
    NegInf,
    /// A cell that cannot be read at all (for example a malformed oracle date), kept as is.
    Invalid(Box<Cell>),
}

impl Norm {
    const fn rank(&self) -> u8 {
        match self {
            Self::Null => 0,
            Self::Bool(_) => 1,
            Self::Int(_) => 2,
            Self::Real(_) => 3,
            Self::NaN => 4,
            Self::PosInf => 5,
            Self::NegInf => 6,
            Self::Text(_) => 7,
            Self::Date(_) => 8,
            Self::DateTime(_) => 9,
            Self::Invalid(_) => 10,
        }
    }

    /// The finite real value, for [`Norm::Real`].
    pub(super) const fn real(&self) -> Option<f64> {
        match self {
            Self::Real(value) => Some(*value),
            _ => None,
        }
    }

    pub(super) const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub(super) const fn is_non_finite(&self) -> bool {
        matches!(self, Self::NaN | Self::PosInf | Self::NegInf)
    }

    /// Values that a broken null handling typically turns a missing value into.
    pub(super) fn is_blank_like(&self) -> bool {
        match self {
            Self::Null | Self::NaN | Self::PosInf | Self::NegInf | Self::Bool(false) => true,
            Self::Int(value) => *value == 0,
            Self::Real(value) => *value == 0.0,
            Self::Text(text) => text.is_empty() || text == "Null" || text == "%null%",
            _ => false,
        }
    }

    /// The cell as reported: dates and date-times in canonical text.
    pub(super) fn to_cell(&self) -> Cell {
        match self {
            Self::Null => Cell::Null,
            Self::Bool(value) => Cell::Boolean(*value),
            Self::Int(value) => Cell::Integer(*value),
            Self::Real(value) => Cell::Real(*value),
            Self::Text(text) => Cell::Text(text.clone()),
            Self::Date(days) => Cell::date(temporal::format_date(*days)),
            Self::DateTime(ms) => Cell::date_time(temporal::format_date_time(*ms)),
            Self::NaN => Cell::NonFinite {
                non_finite: NonFinite::NaN,
            },
            Self::PosInf => Cell::NonFinite {
                non_finite: NonFinite::Infinity,
            },
            Self::NegInf => Cell::NonFinite {
                non_finite: NonFinite::NegativeInfinity,
            },
            Self::Invalid(cell) => (**cell).clone(),
        }
    }
}

impl Ord for Norm {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Int(a), Self::Int(b)) | (Self::Date(a), Self::Date(b)) => a.cmp(b),
            (Self::DateTime(a), Self::DateTime(b)) => a.cmp(b),
            (Self::Real(a), Self::Real(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Invalid(a), Self::Invalid(b)) => invalid_text(a).cmp(&invalid_text(b)),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

impl PartialOrd for Norm {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Norm {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Norm {}

fn invalid_text(cell: &Cell) -> String {
    serde_json::to_string(cell).unwrap_or_default()
}

/// How one column's cells are read.
#[derive(Debug, Clone, Copy)]
pub(super) struct ColumnRead {
    pub kind: ValueType,
    pub blank_as_zero: bool,
    pub boolean_encoding: Option<BooleanEncoding>,
    /// Read text as a date or date-time (a candidate column declared as one).
    pub parse_text_dates: bool,
    /// Read an integer `yyyymmdd` as that day: Tableau's summary data reports an exact date used
    /// as a discrete key (the derivation `md`, month/day/year) in that form.
    pub integer_dates: bool,
}

/// Whether a normalized cell fits its column's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fit {
    Conforming,
    /// The value does not fit the column's type; it is kept as is, so it only equals an
    /// identical value.
    Nonconforming,
    /// A missing value read as zero.
    BlankAsZero,
}

/// Normalizes one cell for its column.
pub(super) fn normalize(cell: &Cell, read: ColumnRead) -> (Norm, Fit) {
    let natural = natural(cell);
    if natural.is_null() {
        return match (read.blank_as_zero, read.kind) {
            (true, ValueType::Integer) => (Norm::Int(0), Fit::BlankAsZero),
            (true, ValueType::Real) => (Norm::Real(0.0), Fit::BlankAsZero),
            _ => (Norm::Null, Fit::Conforming),
        };
    }
    let coerced = match read.kind {
        ValueType::Text if matches!(natural, Norm::Text(_)) => Ok(natural),
        ValueType::Text => Err(natural),
        ValueType::Integer => as_integer(natural),
        ValueType::Real => as_real(natural),
        ValueType::Boolean => as_boolean(natural, read.boolean_encoding),
        ValueType::Date | ValueType::DateTime => as_temporal(natural, read),
    };
    match coerced {
        Ok(norm) => (norm, Fit::Conforming),
        Err(norm) => (norm, Fit::Nonconforming),
    }
}

/// The cell's own value, before its column's type is applied.
fn natural(cell: &Cell) -> Norm {
    match cell {
        Cell::Null => Norm::Null,
        Cell::Boolean(value) => Norm::Bool(*value),
        Cell::Integer(value) => Norm::Int(*value),
        Cell::Real(value) => real(*value),
        Cell::Text(text) => Norm::Text(text.clone()),
        Cell::Date { date } => temporal::parse_date(date)
            .map_or_else(|| Norm::Invalid(Box::new(cell.clone())), Norm::Date),
        Cell::DateTime { date_time } => temporal::parse_date_time(date_time).map_or_else(
            || Norm::Invalid(Box::new(cell.clone())),
            |parts| Norm::DateTime(parts.millis()),
        ),
        Cell::NonFinite { non_finite } => match non_finite {
            NonFinite::NaN => Norm::NaN,
            NonFinite::Infinity => Norm::PosInf,
            NonFinite::NegativeInfinity => Norm::NegInf,
        },
    }
}

fn real(value: f64) -> Norm {
    if value.is_nan() {
        Norm::NaN
    } else if value.is_infinite() {
        if value > 0.0 {
            Norm::PosInf
        } else {
            Norm::NegInf
        }
    } else if value == 0.0 {
        Norm::Real(0.0)
    } else {
        Norm::Real(value)
    }
}

fn as_integer(norm: Norm) -> Result<Norm, Norm> {
    match norm {
        Norm::Int(_) => Ok(norm),
        Norm::Real(value) if value.fract() == 0.0 && value.abs() <= EXACT_INTEGER_LIMIT => {
            // Integral and within ±2^53, so the conversion is exact.
            #[allow(
                clippy::cast_possible_truncation,
                reason = "the value is integral and within ±2^53"
            )]
            Ok(Norm::Int(value as i64))
        }
        other => Err(other),
    }
}

fn as_real(norm: Norm) -> Result<Norm, Norm> {
    match norm {
        Norm::Real(_) | Norm::NaN | Norm::PosInf | Norm::NegInf => Ok(norm),
        #[allow(
            clippy::cast_precision_loss,
            reason = "integers beyond ±2^53 are compared within the column's tolerance"
        )]
        Norm::Int(value) => Ok(real(value as f64)),
        other => Err(other),
    }
}

fn as_boolean(norm: Norm, encoding: Option<BooleanEncoding>) -> Result<Norm, Norm> {
    match (norm, encoding) {
        (norm @ Norm::Bool(_), _) => Ok(norm),
        (Norm::Int(value @ (0 | 1)), Some(BooleanEncoding::ZeroOne)) => Ok(Norm::Bool(value == 1)),
        (Norm::Real(value), Some(BooleanEncoding::ZeroOne)) if value == 0.0 || value == 1.0 => {
            Ok(Norm::Bool(value == 1.0))
        }
        (Norm::Text(text), Some(BooleanEncoding::Text)) if text.eq_ignore_ascii_case("true") => {
            Ok(Norm::Bool(true))
        }
        (Norm::Text(text), Some(BooleanEncoding::Text)) if text.eq_ignore_ascii_case("false") => {
            Ok(Norm::Bool(false))
        }
        (other, _) => Err(other),
    }
}

fn as_temporal(norm: Norm, read: ColumnRead) -> Result<Norm, Norm> {
    let norm = match norm {
        Norm::Text(text) if read.parse_text_dates => {
            if let Some(days) = temporal::parse_date(&text) {
                Norm::Date(days)
            } else if let Some(parts) = temporal::parse_date_time(&text) {
                Norm::DateTime(parts.millis())
            } else {
                return Err(Norm::Text(text));
            }
        }
        Norm::Int(value) if read.integer_dates => match integer_date(value) {
            Some(days) => Norm::Date(days),
            None => return Err(Norm::Int(value)),
        },
        other => other,
    };
    match (norm, read.kind) {
        (norm @ Norm::Date(_), ValueType::Date)
        | (norm @ Norm::DateTime(_), ValueType::DateTime) => Ok(norm),
        (Norm::DateTime(ms), ValueType::Date) if ms.rem_euclid(temporal::MS_PER_DAY) == 0 => {
            Ok(Norm::Date(ms.div_euclid(temporal::MS_PER_DAY)))
        }
        (Norm::Date(days), ValueType::DateTime) => Ok(Norm::DateTime(days * temporal::MS_PER_DAY)),
        (other, _) => Err(other),
    }
}

/// The day an integer `yyyymmdd` names, if it names one.
fn integer_date(value: i64) -> Option<i64> {
    if !(1_000_101..=99_991_231).contains(&value) {
        return None;
    }
    let (year, month, day) = (value / 10_000, value / 100 % 100, value % 100);
    temporal::parse_date(&format!("{year:04}-{month:02}-{day:02}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn read(kind: ValueType) -> ColumnRead {
        ColumnRead {
            kind,
            blank_as_zero: false,
            boolean_encoding: None,
            parse_text_dates: false,
            integer_dates: false,
        }
    }

    fn norm(cell: &Cell, read: ColumnRead) -> Norm {
        normalize(cell, read).0
    }

    fn fit(cell: &Cell, read: ColumnRead) -> Fit {
        normalize(cell, read).1
    }

    #[test]
    fn a_date_at_utc_midnight_equals_a_candidate_date() {
        let date = read(ValueType::Date);
        let oracle = norm(&Cell::date("2024-01-31"), date);
        assert_eq!(norm(&Cell::date_time("2024-01-31T00:00:00"), date), oracle);
        assert_eq!(
            norm(&Cell::date_time("2024-01-31T00:00:00.000Z"), date),
            oracle
        );
        assert_eq!(
            fit(&Cell::date_time("2024-01-31T00:00:00"), date),
            Fit::Conforming
        );
        let late = Cell::date_time("2024-01-31T00:00:01");
        assert_ne!(norm(&late, date), oracle);
        assert_eq!(fit(&late, date), Fit::Nonconforming);
        assert_ne!(norm(&Cell::date("2024-02-01"), date), oracle);
    }

    #[test]
    fn a_date_time_column_reads_dates_as_midnight() {
        let date_time = read(ValueType::DateTime);
        assert_eq!(
            norm(&Cell::date("2024-01-31"), date_time),
            norm(&Cell::date_time("2024-01-31T00:00:00"), date_time)
        );
        assert_eq!(
            norm(&Cell::date_time("2024-01-31 13:45:00.250"), date_time),
            norm(&Cell::date_time("2024-01-31T13:45:00.25"), date_time)
        );
        assert_ne!(
            norm(&Cell::date_time("2024-01-31T13:45:00.250"), date_time),
            norm(&Cell::date_time("2024-01-31T13:45:00.251"), date_time)
        );
    }

    #[test]
    fn text_dates_are_read_only_for_a_declared_temporal_candidate_column() {
        let mut date = read(ValueType::Date);
        assert_eq!(fit(&Cell::text("2024-01-31"), date), Fit::Nonconforming);
        date.parse_text_dates = true;
        assert_eq!(
            norm(&Cell::text("2024-01-31"), date),
            norm(&Cell::date("2024-01-31"), date)
        );
        assert_eq!(
            norm(&Cell::text("2024-01-31T00:00:00"), date),
            norm(&Cell::date("2024-01-31"), date)
        );
        assert_eq!(fit(&Cell::text("31/01/2024"), date), Fit::Nonconforming);
    }

    #[test]
    fn an_integral_real_equals_an_integer_but_a_fraction_never_rounds() {
        let integer = read(ValueType::Integer);
        assert_eq!(norm(&Cell::Real(42.0), integer), Norm::Int(42));
        assert_eq!(norm(&Cell::Real(-0.0), integer), Norm::Int(0));
        assert_eq!(fit(&Cell::Real(42.0), integer), Fit::Conforming);
        let fraction = Cell::Real(42.000_000_1);
        assert_eq!(fit(&fraction, integer), Fit::Nonconforming);
        assert_ne!(norm(&fraction, integer), Norm::Int(42));
        assert_eq!(fit(&Cell::Real(1e300), integer), Fit::Nonconforming);
        let real = read(ValueType::Real);
        assert_eq!(norm(&Cell::Integer(3), real), Norm::Real(3.0));
    }

    #[test]
    fn null_is_only_null() {
        for kind in [
            ValueType::Text,
            ValueType::Integer,
            ValueType::Real,
            ValueType::Boolean,
            ValueType::Date,
            ValueType::DateTime,
        ] {
            let null = norm(&Cell::Null, read(kind));
            assert_eq!(null, Norm::Null);
            for other in [
                Cell::text(""),
                Cell::text("Null"),
                Cell::text("%null%"),
                Cell::Integer(0),
                Cell::Real(0.0),
                Cell::Boolean(false),
                Cell::real(f64::NAN),
            ] {
                assert_ne!(norm(&other, read(kind)), null, "{kind}: {other:?}");
            }
        }
    }

    #[test]
    fn blank_as_zero_reads_null_as_zero_and_says_so() {
        let mut real = read(ValueType::Real);
        real.blank_as_zero = true;
        assert_eq!(
            normalize(&Cell::Null, real),
            (Norm::Real(0.0), Fit::BlankAsZero)
        );
        let mut integer = read(ValueType::Integer);
        integer.blank_as_zero = true;
        assert_eq!(
            normalize(&Cell::Null, integer),
            (Norm::Int(0), Fit::BlankAsZero)
        );
        assert_eq!(
            normalize(&Cell::Integer(0), integer),
            (Norm::Int(0), Fit::Conforming)
        );
    }

    #[test]
    fn non_finite_values_equal_only_themselves_and_negative_zero_is_zero() {
        let real = read(ValueType::Real);
        assert_eq!(norm(&Cell::real(f64::NAN), real), Norm::NaN);
        assert_eq!(norm(&Cell::Real(f64::NAN), real), Norm::NaN);
        assert_ne!(norm(&Cell::real(f64::INFINITY), real), Norm::NegInf);
        assert_eq!(norm(&Cell::Real(f64::NEG_INFINITY), real), Norm::NegInf);
        assert_ne!(norm(&Cell::real(f64::NAN), real), Norm::Null);
        assert_eq!(norm(&Cell::Real(-0.0), real), Norm::Real(0.0));
        assert!(matches!(norm(&Cell::Real(-0.0), real), Norm::Real(z) if z.is_sign_positive()));
    }

    #[test]
    fn booleans_accept_other_encodings_only_when_the_mapping_says_so() {
        let mut boolean = read(ValueType::Boolean);
        assert_eq!(fit(&Cell::Integer(1), boolean), Fit::Nonconforming);
        assert_eq!(fit(&Cell::text("true"), boolean), Fit::Nonconforming);
        boolean.boolean_encoding = Some(BooleanEncoding::ZeroOne);
        assert_eq!(norm(&Cell::Integer(1), boolean), Norm::Bool(true));
        assert_eq!(norm(&Cell::Real(0.0), boolean), Norm::Bool(false));
        assert_eq!(fit(&Cell::Integer(2), boolean), Fit::Nonconforming);
        assert_eq!(fit(&Cell::text("true"), boolean), Fit::Nonconforming);
        boolean.boolean_encoding = Some(BooleanEncoding::Text);
        assert_eq!(norm(&Cell::text("TRUE"), boolean), Norm::Bool(true));
        assert_eq!(norm(&Cell::text("false"), boolean), Norm::Bool(false));
        assert_eq!(fit(&Cell::text("yes"), boolean), Fit::Nonconforming);
        assert_eq!(fit(&Cell::Integer(1), boolean), Fit::Nonconforming);
    }

    #[test]
    fn text_is_exact() {
        let text = read(ValueType::Text);
        assert_ne!(norm(&Cell::text("a"), text), norm(&Cell::text("A"), text));
        assert_ne!(norm(&Cell::text("a"), text), norm(&Cell::text("a "), text));
        assert_ne!(norm(&Cell::text(""), text), norm(&Cell::Null, text));
        // Precomposed and decomposed forms of the same letter stay distinct.
        assert_ne!(
            norm(&Cell::text("\u{e9}"), text),
            norm(&Cell::text("e\u{301}"), text)
        );
        assert_eq!(fit(&Cell::Integer(1), text), Fit::Nonconforming);
    }

    #[test]
    fn malformed_cells_are_kept_and_compare_as_themselves() {
        let date = read(ValueType::Date);
        let bad = Cell::date("2024-02-30");
        assert!(matches!(norm(&bad, date), Norm::Invalid(_)));
        assert_eq!(fit(&bad, date), Fit::Nonconforming);
        assert_eq!(norm(&bad, date).to_cell(), bad);
    }
}
