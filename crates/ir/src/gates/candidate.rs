//! The candidate side of a value comparison: the migrated app's result for one worksheet.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Cell, ValueType};

/// A table produced by the migrated app for one worksheet and scenario, for example the result
/// of the worksheet's DAX query.
///
/// ```json
/// {
///   "columns": [{ "name": "Kind", "type": "text" }, { "name": "Amount" }],
///   "rows": [["a", 10.5], ["b", null]]
/// }
/// ```
///
/// Every row has one cell per column, in column order. Column names are unique.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CandidateTable {
    /// The columns, in result order.
    pub columns: Vec<CandidateColumn>,
    /// The rows, in result order (which does not matter to the comparison).
    #[serde(default)]
    pub rows: Vec<Vec<Cell>>,
}

impl CandidateTable {
    /// The index of the column with the given name.
    #[must_use]
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|column| column.name == name)
    }
}

/// A column of a [`CandidateTable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CandidateColumn {
    /// Column name, unique in the table.
    pub name: String,
    /// The declared type, when the producer knows it. It lets text cells be read as dates and
    /// is checked against the oracle column's type.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub value_type: Option<ValueType>,
}

impl CandidateColumn {
    /// A column without a declared type.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value_type: None,
        }
    }

    /// A column with a declared type.
    #[must_use]
    pub fn typed(name: impl Into<String>, value_type: ValueType) -> Self {
        Self {
            name: name.into(),
            value_type: Some(value_type),
        }
    }
}
