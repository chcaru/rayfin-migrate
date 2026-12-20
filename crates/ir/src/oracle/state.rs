//! Parameters and the effective state of a view after a scenario's steps.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Column, DataValue, Failure, NativeValue};

/// A workbook parameter, as Tableau reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Parameter {
    /// Parameter name (caption).
    pub name: String,
    /// Tableau's parameter id (for example `[Parameters].[Parameter 1]`), when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Tableau's data type, verbatim: `string`, `int`, `float`, `bool`, `date` or `date-time`.
    pub data_type: String,
    /// The current value.
    pub current: DataValue,
    /// The values the parameter accepts.
    pub allowable: AllowableValues,
}

/// The values a parameter accepts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AllowableValues {
    /// Any value of the data type.
    All,
    /// One of a fixed list.
    List {
        /// The members, in Tableau's order.
        values: Vec<DataValue>,
    },
    /// A range.
    Range {
        /// Lower bound, when the range has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<DataValue>,
        /// Upper bound, when the range has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<DataValue>,
        /// Step size, when the range has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step_size: Option<serde_json::Number>,
        /// Unit of the step for date ranges, verbatim (for example `years`, `months`, `days`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        date_step_period: Option<String>,
    },
}

/// The state of the view after a scenario's steps were applied: what a re-implementation must
/// reproduce to show the same data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveState {
    /// The published sheet that is active.
    pub active_sheet: String,
    /// The active story point, when the active sheet is a story.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story_point: Option<u32>,
    /// Every parameter's current value, sorted by name.
    pub parameters: Vec<ParameterValue>,
    /// The marks selected on the worksheets of the active sheet, one entry per worksheet with a
    /// non-empty selection or whose selection could not be read, sorted by worksheet name.
    /// A reset restores the saved view, so the default scenario holds the selection the author
    /// saved with the workbook, if any.
    #[serde(default)]
    pub selections: Vec<SelectionState>,
    /// The filters of each worksheet the scenario shows, sorted by worksheet name: those of the
    /// active sheet as the state is read, then those of each worksheet first shown by a sheet
    /// or story point the scenario visits, read as that sheet is captured (a worksheet shown
    /// again keeps its first reading). In a whole-workbook capture's default scenario, also
    /// those of the worksheets read from other views, as each view opened.
    #[serde(default)]
    pub filters: Vec<WorksheetFilters>,
    /// The marks Tableau highlights on the worksheets of the active dashboard, read from the
    /// view's own model at the scenario's end: one entry per worksheet with highlighted marks or
    /// whose highlighting could not be read, sorted by worksheet name. A worksheet whose zone
    /// Tableau drew on its server as images is not read (`serverRendered`): its model can list
    /// nothing while marks are highlighted. Absent when it was not read: in captures made
    /// before it existed, and when the active sheet is not a dashboard shown directly (a
    /// worksheet, or a dashboard inside a story). Present and empty when nothing is
    /// highlighted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlights: Option<Vec<HighlightCapture>>,
}

/// The marks Tableau highlights on one worksheet (by a highlight action, or as the source's own
/// selection), decoded into their dimension values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlightCapture {
    /// Worksheet name.
    pub worksheet: String,
    /// Whether Tableau highlights any mark of the worksheet: false whenever its list of
    /// highlighted tuples is empty, including when the highlighting could not be read.
    pub active: bool,
    /// One entry per pane that holds highlighted marks, sorted by pane. Empty when `failure` is
    /// present.
    #[serde(default)]
    pub panes: Vec<HighlightPane>,
    /// How many distinct tuple ids Tableau lists as highlighted.
    pub tuple_ids_seen: u32,
    /// How many of them were decoded into dimension values.
    pub tuple_ids_decoded: u32,
    /// The highlighted tuple ids that no pane draws because their row has a null on a continuous
    /// axis of the pane, per pane, kept apart from `panes`. An id enters only when both are
    /// shown: no pane of Tableau's model has a row for it, and the worksheet's view data in the
    /// same state has a row of its group with a null on an axis field of the pane (see
    /// `docs/spikes/oracle-evidence.md`, "Highlighted marks"). Without a failure,
    /// `tuple_ids_seen` is `tuple_ids_decoded` plus their ids. Empty in captures made before it
    /// existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub null_axis: Vec<NullAxisMarks>,
    /// Why the highlighting could not be read or decoded in full. Fails closed: when present,
    /// `panes` and `null_axis` are empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

impl HighlightCapture {
    /// How many highlighted tuple ids are kept apart as undrawn marks with a null on an axis.
    #[must_use]
    pub fn null_axis_count(&self) -> u32 {
        self.null_axis
            .iter()
            .map(|marks| u32::try_from(marks.tuple_ids.len()).unwrap_or(u32::MAX))
            .fold(0, u32::saturating_add)
    }
}

/// Highlighted marks of one pane that Tableau lists and does not draw: each one's row has a
/// null on a field on a continuous axis of the pane, so the mark has no position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NullAxisMarks {
    /// The index of the pane in Tableau's model whose marks they are.
    pub pane: u32,
    /// Their tuple ids, ascending.
    pub tuple_ids: Vec<i64>,
    /// The axis fields (column-instance names) that are null in their rows of the view data.
    pub fields: Vec<String>,
}

/// The highlighted marks of one pane of a worksheet. A dual-axis chart has a pane per axis, each
/// with its own tuple ids for the same marks; the panes of one worksheet can also carry
/// different dimensions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlightPane {
    /// The pane's index in Tableau's model of the worksheet.
    pub pane: u32,
    /// The pane's highlighted marks.
    pub table: HighlightTable,
}

/// Highlighted marks by their dimension values: one row per distinct tuple of values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlightTable {
    /// The pane's dimension columns: `field_name` is the caption, `field_id` the
    /// column-instance name.
    pub columns: Vec<Column>,
    /// Rows, one native value per column, in the order of the pane's first highlighted tuple of
    /// each.
    pub rows: Vec<Vec<NativeValue>>,
}

/// A parameter's value in a state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParameterValue {
    /// Parameter name.
    pub name: String,
    /// Current value.
    pub value: DataValue,
}

/// The selected marks of one worksheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SelectionState {
    /// Worksheet name.
    pub worksheet: String,
    /// One table per pane holding selected marks, as Tableau reports them.
    #[serde(default)]
    pub tables: Vec<SelectionTable>,
    /// Why the selection could not be read. When present, `tables` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

/// The selected marks of one pane: one row per mark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SelectionTable {
    /// Columns.
    pub columns: Vec<Column>,
    /// Rows, one value per column.
    pub rows: Vec<Vec<DataValue>>,
}

/// The filters of one worksheet, or why they could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetFilters {
    /// Worksheet name.
    pub worksheet: String,
    /// The filters.
    pub filters: FilterCapture,
}

/// A worksheet's filters, or the reason they could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FilterCapture {
    /// Read.
    Captured {
        /// The filters, sorted by field name then filter type.
        filters: Vec<FilterState>,
    },
    /// Not read.
    Failed(Failure),
}

/// One filter as Tableau reports it.
///
/// Tableau reports action filters as categorical filters and keeps a cleared filter listed with
/// every value selected; both are recorded as reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilterState {
    /// Field caption.
    pub field_name: String,
    /// Tableau's field id, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_id: Option<String>,
    /// Tableau's filter type, verbatim: `categorical`, `range`, `relative-date` or
    /// `hierarchical`.
    pub filter_type: String,
    /// Whether every value is selected (categorical filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_selected: Option<bool>,
    /// Whether the applied values are excluded (categorical filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<bool>,
    /// The applied values, in Tableau's order (categorical filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_values: Option<Vec<DataValue>>,
    /// Lower bound (range filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<DataValue>,
    /// Upper bound (range filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<DataValue>,
    /// Whether null values are kept (range filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_nulls: Option<bool>,
    /// The anchor, period and range (relative-date filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_date: Option<RelativeDateState>,
    /// The values the filter can take, when the capture read them (by default; not with
    /// `--no-domains`) and the filter has a domain (categorical and range filters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domains: Option<FilterDomains>,
}

/// A relative-date filter's settings, as Tableau reports them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RelativeDateState {
    /// The date the range is counted from, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_date: Option<DataValue>,
    /// Tableau's period type, verbatim (`years`, `quarters`, `months`, ...).
    pub period_type: String,
    /// Tableau's range type, verbatim (`last`, `last-n`, `next`, `next-n`, `current`,
    /// `to-date`).
    pub range_type: String,
    /// How many periods, for `last-n` and `next-n`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_n: Option<i64>,
}

/// A filter's domains, as Tableau's `getDomainAsync` reports them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilterDomains {
    /// Every value in the data source (`database`).
    pub database: DomainCapture,
    /// The values the worksheet's other filters leave (`relevant`).
    pub relevant: DomainCapture,
}

/// One domain of a filter, or why it could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DomainCapture {
    /// Read.
    Captured {
        /// The members, in Tableau's order (categorical filters).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        values: Option<Vec<DataValue>>,
        /// The lowest value (range filters).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<DataValue>,
        /// The highest value (range filters).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<DataValue>,
    },
    /// Not read.
    Failed(Failure),
}
