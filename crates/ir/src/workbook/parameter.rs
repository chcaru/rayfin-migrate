//! Parameters.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::datasource::{Member, ValueRange};
use super::reference::PARAMETERS_DATASOURCE;
use super::{DataType, FieldRef, FieldType, KeyValue, ParamDomainType, Role};
use crate::{NodeId, SourceLocation};

/// A parameter: a column of the `Parameters` data source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Parameter {
    /// Node id (`param:<name without brackets>`).
    pub id: NodeId,
    /// The `<column>` element in the `Parameters` data source.
    pub location: SourceLocation,
    /// Name (`name`), with brackets, for example `[Parameter 1]`. Fields refer to the
    /// parameter as `[Parameters].[Parameter 1]`.
    pub name: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Data type (`datatype`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datatype: Option<DataType>,
    /// Role (`role`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Measurement type (`type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_type: Option<FieldType>,
    /// Current value (`value`), a Tableau literal such as `"East"`, `10` or `#2024-01-01#`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// The value as a formula (`calculation@formula`); normally the same literal as
    /// [`Parameter::value`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    /// Display alias of the current value (`alias`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Domain type (`param-domain-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_type: Option<ParamDomainType>,
    /// List members, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    /// Member aliases (`aliases/alias`), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<KeyValue>,
    /// Range: minimum, maximum and step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<ValueRange>,
    /// Display format (`default-format`), verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_format: Option<String>,
    /// The field whose values Tableau reads the list (or the range's bounds) from when the
    /// workbook opens (`source-field`); the document then holds no members (no bounds), and
    /// [`Parameter::aliases`] only caption some of the field's values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_field: Option<FieldRef>,
    /// The field whose value Tableau gives the parameter when the workbook opens
    /// (`default-value-field`); [`Parameter::value`] is its value when the workbook was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_field: Option<FieldRef>,
}

impl Parameter {
    /// The reference fields use for this parameter: `[Parameters].[name]`.
    #[must_use]
    pub fn reference(&self) -> FieldRef {
        FieldRef::new(Some(PARAMETERS_DATASOURCE), &self.name)
    }
}
