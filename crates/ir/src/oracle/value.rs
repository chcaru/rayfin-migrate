//! Values as Tableau reports them: a native value and its formatted string.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A value read from Tableau: the native value and the string Tableau displays for it.
///
/// Used for cells, parameter values, list members and filter values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataValue {
    /// The native value. A missing value is [`NativeValue::Null`] (JSON `null`), never the
    /// placeholder string Tableau uses for it internally.
    pub value: NativeValue,
    /// The string Tableau displays, with the worksheet's formatting and aliases applied. For a
    /// null this is Tableau's display string for null (for example `Null`), which is why the
    /// native value is kept separately.
    pub formatted: String,
}

impl DataValue {
    /// Creates a value.
    #[must_use]
    pub fn new(value: NativeValue, formatted: impl Into<String>) -> Self {
        Self {
            value,
            formatted: formatted.into(),
        }
    }
}

/// A native value.
///
/// Serializes as plain JSON where JSON can represent the value unambiguously (`null`, booleans,
/// numbers, strings) and as a single-key object otherwise, so a date is never confused with a
/// string and a non-finite number is never lost:
///
/// | Value | JSON |
/// |---|---|
/// | missing | `null` |
/// | boolean | `true` |
/// | number | `12`, `0.5` (as Tableau's JavaScript produced it) |
/// | string | `"text"` |
/// | date | `{"date": "2024-01-31"}` |
/// | date and time | `{"dateTime": "2024-01-31T13:45:00"}` (wall-clock time, no zone) |
/// | non-finite number | `{"nonFinite": "NaN"}`, `"Infinity"` or `"-Infinity"` |
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum NativeValue {
    /// No value (Tableau's null).
    Null,
    /// A boolean.
    Boolean(bool),
    /// A finite number, exactly as Tableau's JavaScript produced it.
    Number(serde_json::Number),
    /// A string.
    String(String),
    /// A calendar date.
    Date {
        /// ISO 8601 date, `YYYY-MM-DD`.
        date: String,
    },
    /// A date and wall-clock time.
    DateTime {
        /// ISO 8601 local date and time, `YYYY-MM-DDTHH:MM:SS[.fff]`, without a zone.
        #[serde(rename = "dateTime")]
        date_time: String,
    },
    /// A number that JSON cannot represent.
    NonFinite {
        /// Which non-finite number.
        #[serde(rename = "nonFinite")]
        non_finite: NonFinite,
    },
}

impl NativeValue {
    /// Whether this is [`NativeValue::Null`].
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

/// A number that JSON cannot represent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum NonFinite {
    /// Not a number.
    #[serde(rename = "NaN")]
    NaN,
    /// Positive infinity.
    #[serde(rename = "Infinity")]
    Infinity,
    /// Negative infinity.
    #[serde(rename = "-Infinity")]
    NegativeInfinity,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_values_round_trip_and_stay_distinguishable() {
        let cases = [
            (NativeValue::Null, json!(null)),
            (NativeValue::Boolean(true), json!(true)),
            (NativeValue::Number(12.into()), json!(12)),
            (
                NativeValue::Number(serde_json::Number::from_f64(0.5).unwrap()),
                json!(0.5),
            ),
            (NativeValue::String("Null".into()), json!("Null")),
            (NativeValue::String("%null%".into()), json!("%null%")),
            (
                NativeValue::Date {
                    date: "2024-01-31".into(),
                },
                json!({ "date": "2024-01-31" }),
            ),
            (
                NativeValue::DateTime {
                    date_time: "2024-01-31T13:45:00".into(),
                },
                json!({ "dateTime": "2024-01-31T13:45:00" }),
            ),
            (
                NativeValue::NonFinite {
                    non_finite: NonFinite::NegativeInfinity,
                },
                json!({ "nonFinite": "-Infinity" }),
            ),
        ];
        for (value, expected) in cases {
            assert_eq!(serde_json::to_value(&value).unwrap(), expected);
            assert_eq!(
                serde_json::from_value::<NativeValue>(expected).unwrap(),
                value
            );
        }
    }

    #[test]
    fn a_null_cell_keeps_its_display_string_separately() {
        let cell = DataValue::new(NativeValue::Null, "Null");
        assert_eq!(
            serde_json::to_value(&cell).unwrap(),
            json!({ "value": null, "formatted": "Null" })
        );
        assert!(cell.value.is_null());
        let text = DataValue::new(NativeValue::String("Null".into()), "Null");
        assert_ne!(cell, text);
    }
}
