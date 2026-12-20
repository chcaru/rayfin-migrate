//! How the oracle's columns correspond to a candidate's columns, and how each is compared.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ValueType;

/// Default absolute tolerance for real columns.
pub const DEFAULT_ABSOLUTE_TOLERANCE: f64 = 1e-9;

/// Default relative tolerance for real columns.
pub const DEFAULT_RELATIVE_TOLERANCE: f64 = 1e-9;

/// The column correspondence of one worksheet: which oracle column is which candidate column.
///
/// Every oracle column needs exactly one rule, and every candidate column must be mapped or
/// listed in `ignoreCandidate`; anything else fails the gate. The query planner produces this
/// from the workbook, where Tableau's field identifiers are the column-instance names.
///
/// ```json
/// {
///   "columns": [
///     { "oracle": "[none:Kind:nk]", "candidate": "Kind" },
///     { "oracle": "[sum:Amount:qk]", "candidate": "Amount", "absoluteTolerance": 0.005 },
///     { "oracle": "[Measure Names]", "ignore": "rendered as the column headers" }
///   ]
/// }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ColumnMapping {
    /// Absolute tolerance for every real column without its own; default
    /// [`DEFAULT_ABSOLUTE_TOLERANCE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute_tolerance: Option<f64>,
    /// Relative tolerance for every real column without its own; default
    /// [`DEFAULT_RELATIVE_TOLERANCE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_tolerance: Option<f64>,
    /// One rule per oracle column.
    pub columns: Vec<ColumnRule>,
    /// Candidate columns deliberately left out of the comparison.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_candidate: Vec<IgnoredCandidate>,
}

impl ColumnMapping {
    /// A mapping with the given rules and default tolerances.
    #[must_use]
    pub fn new(columns: Vec<ColumnRule>) -> Self {
        Self {
            columns,
            ..Self::default()
        }
    }

    /// The mapping-level tolerance, with defaults applied.
    #[must_use]
    pub fn default_tolerance(&self) -> Tolerance {
        Tolerance {
            absolute: self
                .absolute_tolerance
                .unwrap_or(DEFAULT_ABSOLUTE_TOLERANCE),
            relative: self
                .relative_tolerance
                .unwrap_or(DEFAULT_RELATIVE_TOLERANCE),
        }
    }
}

/// How one oracle column is compared.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ColumnRule {
    /// The oracle column: its field identifier, or its field name when Tableau reports no
    /// identifier.
    pub oracle: String,
    /// The candidate column it corresponds to. Exactly one of `candidate` and `ignore` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
    /// Why the oracle column is left out of the comparison. Exactly one of `candidate` and
    /// `ignore` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore: Option<String>,
    /// Compare as this type instead of the oracle column's type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_as: Option<ValueType>,
    /// Absolute tolerance, for real columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute_tolerance: Option<f64>,
    /// Relative tolerance, for real columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_tolerance: Option<f64>,
    /// Read a missing value as zero on both sides, for integer and real columns. Off by
    /// default: a blank and a zero are different values. The report counts the cells read so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blank_as_zero: bool,
    /// How the candidate may encode a boolean column besides `true` and `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boolean_encoding: Option<BooleanEncoding>,
    /// Why Tableau's summary data may lack this oracle column. Where it has the column the rule
    /// applies as usual; where it does not, the rule's candidate column is left out of the
    /// comparison with this reason instead of failing the mapping. Unset, a missing oracle
    /// column fails the gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_absent: Option<String>,
}

impl ColumnRule {
    /// A rule mapping an oracle column to a candidate column.
    #[must_use]
    pub fn new(oracle: impl Into<String>, candidate: impl Into<String>) -> Self {
        Self {
            oracle: oracle.into(),
            candidate: Some(candidate.into()),
            ..Self::default()
        }
    }

    /// A rule leaving an oracle column out of the comparison.
    #[must_use]
    pub fn ignored(oracle: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            oracle: oracle.into(),
            ignore: Some(reason.into()),
            ..Self::default()
        }
    }
}

/// A candidate column left out of the comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IgnoredCandidate {
    /// The candidate column.
    pub column: String,
    /// Why it is left out.
    pub reason: String,
}

/// How a candidate may encode a boolean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BooleanEncoding {
    /// The integers 0 and 1 (or the reals 0.0 and 1.0).
    ZeroOne,
    /// The text `true` or `false`, in any ASCII case.
    Text,
}

/// The tolerance of a real column: two values `a` and `b` are equal when
/// `|a - b| <= absolute` or `|a - b| <= relative * max(|a|, |b|)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Tolerance {
    /// Absolute tolerance, finite and not negative.
    pub absolute: f64,
    /// Relative tolerance, at least 0 and below 1.
    pub relative: f64,
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            absolute: DEFAULT_ABSOLUTE_TOLERANCE,
            relative: DEFAULT_RELATIVE_TOLERANCE,
        }
    }
}

impl Tolerance {
    /// Whether two finite values are equal within this tolerance.
    #[must_use]
    pub fn accepts(self, a: f64, b: f64) -> bool {
        if a == b {
            return true;
        }
        let difference = (a - b).abs();
        difference <= self.absolute || difference <= self.relative * a.abs().max(b.abs())
    }

    /// Whether the tolerance is usable: both parts finite, the absolute part not negative and
    /// the relative part in `[0, 1)`.
    #[must_use]
    pub fn is_valid(self) -> bool {
        self.absolute.is_finite()
            && self.absolute >= 0.0
            && self.relative.is_finite()
            && (0.0..1.0).contains(&self.relative)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerance_is_absolute_or_relative() {
        let tolerance = Tolerance::default();
        assert!(tolerance.accepts(1.0, 1.0 + 5e-10));
        assert!(!tolerance.accepts(1.0, 1.0 + 2e-9));
        assert!(tolerance.accepts(1e12, 1e12 + 500.0));
        assert!(!tolerance.accepts(1e12, 1e12 + 2000.0));
        assert!(tolerance.accepts(-0.0, 0.0));
        assert!(Tolerance::default().is_valid());
        assert!(
            !Tolerance {
                absolute: -1.0,
                relative: 0.0
            }
            .is_valid()
        );
        assert!(
            !Tolerance {
                absolute: 0.0,
                relative: 1.0
            }
            .is_valid()
        );
    }

    #[test]
    fn mappings_read_from_json() {
        let mapping: ColumnMapping = serde_json::from_str(
            r#"{"relativeTolerance": 1e-6, "columns": [
                {"oracle": "a", "candidate": "A", "compareAs": "date"},
                {"oracle": "b", "ignore": "not shown"}
            ], "ignoreCandidate": [{"column": "Z", "reason": "helper"}]}"#,
        )
        .unwrap();
        assert_eq!(mapping.columns[0].compare_as, Some(ValueType::Date));
        assert_eq!(mapping.default_tolerance().relative, 1e-6);
        assert_eq!(mapping.default_tolerance().absolute, 1e-9);
        assert!(serde_json::from_str::<ColumnMapping>(r#"{"columns": [], "x": 1}"#).is_err());
    }
}
