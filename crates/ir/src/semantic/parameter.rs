//! Parameters: the state a parameter has in the saved workbook, and its domain.
//!
//! A parameter is also a [`super::Field`] of kind [`super::FieldKind::Parameter`]; this record
//! carries what the field does not: the current value and the values a viewer may choose. The
//! planner plans a worksheet under one state of the dashboard, in which every parameter has a
//! value; an oracle scenario's `setParameter` step replaces [`ParameterInfo::value`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::NodeId;
use crate::workbook::datasource::ValueRange;
use crate::workbook::{DataType, FieldRef, ParamDomainType};

/// A parameter's value and domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParameterInfo {
    /// The id of the parameter's field (`fld:Parameters/<name>`).
    pub field: NodeId,
    /// The id of the source parameter (`param:<name>`).
    pub source: NodeId,
    /// Name, with brackets, as references spell it.
    pub name: String,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Data type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datatype: Option<DataType>,
    /// The value in this state, a Tableau literal (`"East"`, `10`, `#2024-01-01#`, `true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Domain type; none means any value of the data type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_type: Option<ParamDomainType>,
    /// The values of a list domain, as Tableau literals, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// The bounds and step of a range domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<ValueRange>,
    /// The field whose values Tableau reads the list (or the range's bounds) from when the
    /// workbook opens; the saved document holds none of them, so [`ParameterInfo::members`]
    /// is empty (and [`ParameterInfo::range`] absent) whatever the domain is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_field: Option<FieldRef>,
    /// The field whose value Tableau gives the parameter when the workbook opens;
    /// [`ParameterInfo::value`] is the value it had when the workbook was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_field: Option<FieldRef>,
}
