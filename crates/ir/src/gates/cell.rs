//! The neutral value model the gates compare.

use schemars::JsonSchema;
use serde::de::Error as _;
use serde::ser::SerializeMap as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::temporal;
use crate::oracle::{NativeValue, NonFinite};

/// One value of a table the gates compare.
///
/// The JSON form is the same as the oracle's [`NativeValue`], so an oracle cell is also a valid
/// candidate cell:
///
/// | Value | JSON |
/// |---|---|
/// | missing (Tableau null, DAX blank) | `null` |
/// | boolean | `true` |
/// | integer | `12` (any JSON number without a fraction or exponent that fits in 64 bits) |
/// | real | `0.5`, `12.0`, `1e3` |
/// | text | `"text"` |
/// | date | `{"date": "2024-01-31"}` |
/// | date and time | `{"dateTime": "2024-01-31T13:45:00"}` (wall-clock time, no zone) |
/// | non-finite number | `{"nonFinite": "NaN"}`, `"Infinity"` or `"-Infinity"` |
///
/// Reading checks dates and date-times (see [`temporal`]). A [`Cell::Real`] that is not finite
/// is written as `{"nonFinite": …}`; [`Cell::real`] builds that form directly.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(untagged)]
pub enum Cell {
    /// No value.
    Null,
    /// A boolean.
    Boolean(bool),
    /// An integer.
    Integer(i64),
    /// A finite real number.
    Real(f64),
    /// A string.
    Text(String),
    /// A calendar date.
    Date {
        /// ISO 8601 date, `YYYY-MM-DD`.
        date: String,
    },
    /// A date and wall-clock time.
    DateTime {
        /// ISO 8601 local date and time, `YYYY-MM-DDTHH:MM:SS[.fffffffff]`, without a zone.
        #[schemars(rename = "dateTime")]
        date_time: String,
    },
    /// A number that JSON cannot represent.
    NonFinite {
        /// Which non-finite number.
        #[schemars(rename = "nonFinite")]
        non_finite: NonFinite,
    },
}

impl Cell {
    /// A real number; non-finite values become [`Cell::NonFinite`].
    #[must_use]
    pub const fn real(value: f64) -> Self {
        if value.is_nan() {
            Self::NonFinite {
                non_finite: NonFinite::NaN,
            }
        } else if value.is_infinite() && value.is_sign_positive() {
            Self::NonFinite {
                non_finite: NonFinite::Infinity,
            }
        } else if value.is_infinite() {
            Self::NonFinite {
                non_finite: NonFinite::NegativeInfinity,
            }
        } else {
            Self::Real(value)
        }
    }

    /// A text cell.
    #[must_use]
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }

    /// A date cell. The text is not checked here; see [`temporal::parse_date`].
    #[must_use]
    pub fn date(value: impl Into<String>) -> Self {
        Self::Date { date: value.into() }
    }

    /// A date-time cell. The text is not checked here; see [`temporal::parse_date_time`].
    #[must_use]
    pub fn date_time(value: impl Into<String>) -> Self {
        Self::DateTime {
            date_time: value.into(),
        }
    }

    /// Whether this is [`Cell::Null`].
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Reads a cell from JSON (see the type documentation).
    ///
    /// # Errors
    ///
    /// [`CellError`] when the JSON is not one of the accepted forms or a date is invalid.
    pub fn from_json(value: &serde_json::Value) -> Result<Self, CellError> {
        use serde_json::Value;
        match value {
            Value::Null => Ok(Self::Null),
            Value::Bool(value) => Ok(Self::Boolean(*value)),
            Value::Number(number) => Ok(Self::from_number(number)),
            Value::String(text) => Ok(Self::Text(text.clone())),
            Value::Array(_) => Err(CellError::Shape),
            Value::Object(object) => {
                let mut entries = object.iter();
                let (Some((key, inner)), None) = (entries.next(), entries.next()) else {
                    return Err(CellError::Shape);
                };
                match (key.as_str(), inner) {
                    ("date", Value::String(text)) => {
                        temporal::parse_date(text)
                            .ok_or_else(|| CellError::InvalidDate(text.clone()))?;
                        Ok(Self::date(text.clone()))
                    }
                    ("dateTime", Value::String(text)) => {
                        temporal::parse_date_time(text)
                            .ok_or_else(|| CellError::InvalidDateTime(text.clone()))?;
                        Ok(Self::date_time(text.clone()))
                    }
                    ("nonFinite", inner) => serde_json::from_value(inner.clone())
                        .map(|non_finite| Self::NonFinite { non_finite })
                        .map_err(|_| CellError::Shape),
                    _ => Err(CellError::Shape),
                }
            }
        }
    }

    fn from_number(number: &serde_json::Number) -> Self {
        if let Some(value) = number.as_i64() {
            Self::Integer(value)
        } else {
            // Without arbitrary precision every JSON number has an f64 value; integers beyond
            // the i64 range are read as reals.
            Self::real(number.as_f64().unwrap_or(f64::NAN))
        }
    }
}

impl From<&NativeValue> for Cell {
    fn from(value: &NativeValue) -> Self {
        match value {
            NativeValue::Null => Self::Null,
            NativeValue::Boolean(value) => Self::Boolean(*value),
            NativeValue::Number(number) => Self::from_number(number),
            NativeValue::String(text) => Self::Text(text.clone()),
            NativeValue::Date { date } => Self::date(date.clone()),
            NativeValue::DateTime { date_time } => Self::date_time(date_time.clone()),
            NativeValue::NonFinite { non_finite } => Self::NonFinite {
                non_finite: *non_finite,
            },
        }
    }
}

impl Serialize for Cell {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn single<S: Serializer, V: Serialize + ?Sized>(
            serializer: S,
            key: &str,
            value: &V,
        ) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(Some(1))?;
            map.serialize_entry(key, value)?;
            map.end()
        }
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Boolean(value) => serializer.serialize_bool(*value),
            Self::Integer(value) => serializer.serialize_i64(*value),
            Self::Real(value) if value.is_finite() => serializer.serialize_f64(*value),
            Self::Real(value) => match Self::real(*value) {
                Self::NonFinite { non_finite } => single(serializer, "nonFinite", &non_finite),
                _ => serializer.serialize_f64(*value),
            },
            Self::Text(text) => serializer.serialize_str(text),
            Self::Date { date } => single(serializer, "date", date),
            Self::DateTime { date_time } => single(serializer, "dateTime", date_time),
            Self::NonFinite { non_finite } => single(serializer, "nonFinite", non_finite),
        }
    }
}

impl<'de> Deserialize<'de> for Cell {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Self::from_json(&value).map_err(D::Error::custom)
    }
}

/// Why a JSON value is not a [`Cell`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CellError {
    /// The JSON is not one of the accepted forms.
    #[error(
        "a cell must be null, a boolean, a number, a string, or an object with one key `date`, `dateTime` or `nonFinite`"
    )]
    Shape,
    /// A `date` that is not a valid `YYYY-MM-DD`.
    #[error("invalid date `{0}`, expected YYYY-MM-DD")]
    InvalidDate(String),
    /// A `dateTime` that is not a valid wall-clock date-time.
    #[error("invalid date-time `{0}`, expected YYYY-MM-DDTHH:MM:SS[.fff]")]
    InvalidDateTime(String),
}

/// The type of a column, as declared by a candidate or forced by a mapping.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ValueType {
    /// Text, compared exactly.
    Text,
    /// Integers, compared exactly.
    Integer,
    /// Real numbers, compared within a tolerance.
    Real,
    /// Booleans.
    Boolean,
    /// Calendar dates.
    Date,
    /// Dates with a wall-clock time.
    DateTime,
}

impl ValueType {
    /// The type for Tableau's `dataType` text (`string`, `int`, `float`, `bool`, `date`,
    /// `date-time`); `None` for `spatial` and anything unknown.
    #[must_use]
    pub fn from_tableau(data_type: &str) -> Option<Self> {
        match data_type {
            "string" => Some(Self::Text),
            "int" | "integer" => Some(Self::Integer),
            "float" | "real" => Some(Self::Real),
            "bool" | "boolean" => Some(Self::Boolean),
            "date" => Some(Self::Date),
            "date-time" | "datetime" => Some(Self::DateTime),
            _ => None,
        }
    }

    /// The type as serialized, for example `dateTime`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Integer => "integer",
            Self::Real => "real",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::DateTime => "dateTime",
        }
    }
}

impl std::fmt::Display for ValueType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cells_round_trip_in_the_oracle_form() {
        let cases = [
            (Cell::Null, json!(null)),
            (Cell::Boolean(false), json!(false)),
            (Cell::Integer(-12), json!(-12)),
            (Cell::Real(0.5), json!(0.5)),
            (Cell::Real(12.0), json!(12.0)),
            (Cell::text("Null"), json!("Null")),
            (Cell::date("2024-02-29"), json!({ "date": "2024-02-29" })),
            (
                Cell::date_time("2024-01-31T13:45:00.250"),
                json!({ "dateTime": "2024-01-31T13:45:00.250" }),
            ),
            (Cell::real(f64::NAN), json!({ "nonFinite": "NaN" })),
            (
                Cell::real(f64::NEG_INFINITY),
                json!({ "nonFinite": "-Infinity" }),
            ),
        ];
        for (cell, expected) in cases {
            assert_eq!(serde_json::to_value(&cell).unwrap(), expected);
            let back: Cell = serde_json::from_value(expected).unwrap();
            assert_eq!(back, cell);
        }
    }

    #[test]
    fn a_non_finite_real_is_written_as_non_finite() {
        assert_eq!(
            serde_json::to_value(Cell::Real(f64::INFINITY)).unwrap(),
            json!({ "nonFinite": "Infinity" })
        );
    }

    #[test]
    fn integers_and_reals_are_told_apart_by_their_json_form() {
        assert_eq!(serde_json::from_str::<Cell>("3").unwrap(), Cell::Integer(3));
        assert_eq!(
            serde_json::from_str::<Cell>("3.0").unwrap(),
            Cell::Real(3.0)
        );
        assert_eq!(
            serde_json::from_str::<Cell>("18446744073709551615").unwrap(),
            Cell::Real(1.844_674_407_370_955_2e19)
        );
    }

    #[test]
    fn invalid_cells_are_rejected() {
        for text in [
            r#"{"date": "2024-02-30"}"#,
            r#"{"dateTime": "2024-01-31"}"#,
            r#"{"nonFinite": "nan"}"#,
            r#"{"date": "2024-01-31", "extra": 1}"#,
            r#"{"value": 1}"#,
            "[1]",
        ] {
            assert!(serde_json::from_str::<Cell>(text).is_err(), "{text}");
        }
    }

    #[test]
    fn oracle_values_convert_to_cells() {
        let value: NativeValue = serde_json::from_value(json!(7)).unwrap();
        assert_eq!(Cell::from(&value), Cell::Integer(7));
        let value: NativeValue = serde_json::from_value(json!(7.25)).unwrap();
        assert_eq!(Cell::from(&value), Cell::Real(7.25));
        let value: NativeValue = serde_json::from_value(json!({ "date": "2024-01-31" })).unwrap();
        assert_eq!(Cell::from(&value), Cell::date("2024-01-31"));
    }

    #[test]
    fn tableau_types_map_to_value_types() {
        assert_eq!(ValueType::from_tableau("float"), Some(ValueType::Real));
        assert_eq!(
            ValueType::from_tableau("date-time"),
            Some(ValueType::DateTime)
        );
        assert_eq!(ValueType::from_tableau("spatial"), None);
    }
}
