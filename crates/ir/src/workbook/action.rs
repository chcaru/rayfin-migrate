//! Actions: filter, highlight, URL, navigation, parameter and set actions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Activation, FieldRef, KeyValue, SheetRef};
use crate::{NodeId, SourceLocation};

/// An action (`<action>`, `<edit-parameter-action>` or `<edit-group-action>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    /// Node id (`action:<name without brackets>`).
    pub id: NodeId,
    /// The action element.
    pub location: SourceLocation,
    /// Internal name (`name`), with brackets.
    pub name: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// What triggers the action (`activation@type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<Activation>,
    /// Whether clearing the selection clears the action's effect (`activation@auto-clear`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_clear: Option<bool>,
    /// Where the action is triggered.
    pub source: ActionSource,
    /// All parameters of the action (`command/param` or `params/param`), verbatim and in
    /// document order. The typed fields of [`ActionKind`] are read from these.
    pub params: Vec<KeyValue>,
    /// What the action does.
    pub kind: ActionKind,
}

/// The source of an action (`<source>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActionSource {
    /// Source type (`type`), for example `sheet` or `datasource`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The dashboard (`dashboard`); the action applies to the sheets of this dashboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<SheetRef>,
    /// The worksheet (`worksheet`); absent when every sheet of the dashboard is a source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<SheetRef>,
    /// Sheets excluded as sources (`exclude-sheet@name`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_sheets: Vec<SheetRef>,
    /// The data source (`datasource`) when the source type is `datasource`: every sheet using
    /// it is a source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datasource: Option<String>,
}

/// What an action does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ActionKind {
    /// Filter the target sheets (`command='tsc:tsl-filter'`).
    Filter {
        /// Target sheet or dashboard (`target` parameter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<SheetRef>,
        /// Target sheets excluded (`exclude` parameter, comma-separated).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        exclude: Vec<SheetRef>,
        /// Fields filtered (`special-fields` parameter): `all` for all fields, absent for
        /// the fields in [`ActionKind::Filter::mappings`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        special_fields: Option<String>,
        /// Explicit field mappings, parsed from the link expression.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mappings: Vec<FieldMapping>,
        /// The link (`<link>`), when the action has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<ActionLink>,
    },
    /// Highlight marks in the target sheets (`command='tsc:brush'`).
    Highlight {
        /// Target sheet or dashboard (`target` parameter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<SheetRef>,
        /// Target sheets excluded (`exclude` parameter, comma-separated).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        exclude: Vec<SheetRef>,
        /// Fields highlighted (`special-fields` parameter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        special_fields: Option<String>,
        /// Selected fields by caption (`field-captions` parameter, comma-separated).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        field_captions: Vec<String>,
        /// The link, when the action has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<ActionLink>,
    },
    /// Open a URL (a `<link>` that is not a `tsl:` filter expression).
    Url {
        /// The link.
        link: ActionLink,
    },
    /// Go to a sheet (`command='tsc:goto-sheet'`).
    Navigation {
        /// Target sheet (`target` parameter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<SheetRef>,
    },
    /// Set a parameter from the selected marks (`<edit-parameter-action>`).
    Parameter {
        /// Field whose value is used (`source-field` parameter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_field: Option<FieldRef>,
        /// Parameter set (`target-parameter` parameter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_parameter: Option<FieldRef>,
        /// Aggregation of the source field across selected marks (`agg-type@type`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        aggregation: Option<String>,
        /// What happens when the selection is cleared (`clear-option@type`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear_option: Option<String>,
        /// The value set on clearing (`clear-option@value`), when there is one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear_value: Option<String>,
    },
    /// Change the members of a set from the selected marks (`<edit-group-action>`).
    Set {
        /// The set (`target-group` parameter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_set: Option<FieldRef>,
        /// `assign`, `add` or `remove` (`add-or-remove-marks@value`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        behavior: Option<String>,
        /// What happens when the selection is cleared (`selection-clear-set-option`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear_option: Option<String>,
    },
    /// An `<action>` with a command that is not recognized (reported).
    Other {
        /// The command (`command@command`), or empty when there is none.
        command: String,
    },
}

/// The link of an action (`<link>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActionLink {
    /// The expression (`expression`), verbatim: a URL template or a `tsl:` filter
    /// expression. URL templates embed fields as `<[ds].[field]>`.
    pub expression: String,
    /// `caption`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Separator of multiple values (`delimiter`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<String>,
    /// Escape character (`escape`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escape: Option<String>,
    /// `include-null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_null: Option<bool>,
    /// `multi-select`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_select: Option<bool>,
    /// `url-escape`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_escape: Option<bool>,
    /// `target`: where a URL opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// A field mapping of a filter action: the selected value of the source field filters the
/// target field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldMapping {
    /// The field filtered on the target sheets.
    pub target: FieldRef,
    /// The field on the source sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<FieldRef>,
}
