//! Actions as an interaction graph.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::NodeId;
use crate::workbook::Activation;

use super::ResolvedField;

/// An action: which worksheets' selection drives which filter, parameter or set on which
/// worksheets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActionInfo {
    /// The source action's id.
    pub id: NodeId,
    /// The action's name.
    pub name: String,
    /// The display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// What it does.
    pub action_type: ActionType,
    /// How it is triggered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<Activation>,
    /// Worksheets whose selection triggers it, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<NodeId>,
    /// Worksheets it changes, sorted: the targets of a filter or highlight action; for a
    /// parameter or set action, the worksheets whose shelves, encodings, texts or filters reach
    /// the parameter or set (directly or through calculations; not merely as an action source).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<NodeId>,
    /// Field mappings of a filter action, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mappings: Vec<ActionMapping>,
    /// A filter or highlight action that maps all fields (`special-fields='all'`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_fields: bool,
    /// A highlight action that matches date and time fields (`special-fields='date-time'`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub highlight_date_time: bool,
    /// The fields of a selected-fields highlight action, in caption order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlight_fields: Vec<HighlightField>,
    /// A filter or highlight action whose target is a dashboard: its worksheets, except those
    /// excluded, are `targets`. Tableau does not filter a source worksheet through such a
    /// target, although `targets` lists it when the dashboard holds it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dashboard_target: bool,
    /// Worksheet filters this action sets, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<NodeId>,
    /// The field whose selected value a parameter action takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_field: Option<ResolvedField>,
    /// The parameter a parameter action sets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter: Option<NodeId>,
    /// How a parameter action combines the source field's values over the selected marks
    /// (`agg-type@type`, verbatim: `attr`, `sum`, `min`, `max`, `count`, …); absent when the
    /// workbook names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregation: Option<String>,
    /// What a parameter action does to its parameter when the selection is cleared; absent for
    /// other actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_clearing: Option<ParameterClearing>,
    /// The set a set action changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<NodeId>,
    /// The sheet (worksheet, dashboard or story id) a navigation action opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub navigates_to: Option<NodeId>,
    /// What a filter action's targets show when its selection is cleared; absent for other
    /// actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearing: Option<ActionClearing>,
}

/// One caption a highlight action names and how it resolves in the sources' data sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlightField {
    /// The caption the action names.
    pub caption: String,
    /// The field shared by all sources, when the caption identifies exactly one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
    /// Why the caption cannot be resolved to a plain field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

/// A highlighter card (a `highlighter` dashboard zone, or a `highlighter` card on a worksheet
/// tab): the viewer picks members of a field and every mark of them is highlighted. Not planned;
/// recorded so that it is named.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlighterInfo {
    /// Where it is: the dashboard zone's id, or the worksheet window's id for a card on a
    /// worksheet tab.
    pub at: NodeId,
    /// For a card on a worksheet tab, its index among the window's cards (document order, from
    /// 0); absent for a dashboard zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<u32>,
    /// The worksheet it belongs to: the zone's `name`, or the window's sheet, when the workbook
    /// has a worksheet of that name; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<NodeId>,
}

/// What the targets of a filter action show when the selection is cleared ("Clearing the
/// selection will" in Tableau's dialog).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ActionClearing {
    /// Keep the last selection's filter (`auto-clear` off or absent).
    KeepFiltered,
    /// Remove the filter: every value (`auto-clear` on, with no `on-empty` parameter or
    /// `on-empty` = `all`).
    ShowAll,
    /// Keep no value (`auto-clear` on and `on-empty` = `none`, `exclude` or `exclude-all`).
    ExcludeAll,
}

/// What a parameter action does to its parameter when the selection is cleared (`clear-option`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ParameterClearing {
    /// Keep the current value (`do-nothing`, or no `clear-option`).
    Keep,
    /// Set a fixed value (`assign-fixed-value`): `value` is `clear-option@value` verbatim, a
    /// typed text such as `s:LROOT:text`, `i:3` or `b:true`.
    Assign {
        /// The value, verbatim.
        value: String,
    },
    /// Another option, verbatim.
    Other {
        /// `clear-option@type`.
        option: String,
    },
}

/// What an action does.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ActionType {
    /// Filters the targets.
    Filter,
    /// Highlights marks in the targets.
    Highlight,
    /// Opens a URL.
    Url,
    /// Opens another sheet.
    Navigation,
    /// Sets a parameter.
    Parameter,
    /// Changes the members of a set.
    Set,
    /// Something else.
    Other,
}

/// One field mapping of a filter action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActionMapping {
    /// The field on the source sheets; absent when the mapping names only the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedField>,
    /// The field filtered on the targets.
    pub target: ResolvedField,
}
