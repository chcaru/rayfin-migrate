//! Column instances, worksheet usage, grain and reachability.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::NodeId;
use crate::workbook::datasource::QuickOptions;
use crate::workbook::{
    EncodingChannel, FieldRef, MarkClass, OrderingType, SortDirection, TableCalcType,
};

use super::Stage;

/// A column instance: a field plus a derivation, as placed on a shelf, an encoding or a filter.
///
/// Instances come from the worksheet's dependency block (`column-instance`), from the data
/// source's own instances (used by its filters), or are implied when a worksheet names a field
/// directly (a set, a parameter, `Measure Names`); implied instances have derivation
/// [`InstanceDerivation::None`] and `declared: false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInstance {
    /// `inst:<worksheet>/<data source>/<name>` or `dsinst:<data source>/<name>`.
    pub id: NodeId,
    /// The worksheet that declares or uses it; absent for data source instances.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<NodeId>,
    /// The data source name.
    pub datasource: String,
    /// The instance name as Tableau writes it (`[sum:Sales:qk]`), or the field name for an
    /// implied instance.
    pub name: String,
    /// Whether a `column-instance` element declares it.
    pub declared: bool,
    /// The source IR node, for a declared instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<NodeId>,
    /// The base field; absent when the base does not resolve (a diagnostic says so).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
    /// What is done to the base field.
    pub derivation: InstanceDerivation,
    /// Continuous (`quantitative`, `:qk`) rather than discrete, when the instance says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuous: Option<bool>,
    /// Whether it acts as a dimension or a measure in the view.
    pub role: ViewRole,
    /// Table calculations on the instance: a quick table calculation, or the addressing of a
    /// table-calculation field. In document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub table_calcs: Vec<TableCalcSetting>,
    /// The forecast column type, as written (`forecast-indicator`: the generated forecast
    /// indicator; `forecast-value`: the forecast of the measure the derivation computes).
    /// Absent for instances outside a forecast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<String>,
    /// How the view's totals aggregate the instance (`column-instance@visual-totals`), as
    /// written; absent for automatic (or as its base field says,
    /// [`DataSourceInfo::field_total_using`](super::DataSourceInfo::field_total_using)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_using: Option<String>,
}

impl ColumnInstance {
    /// Whether a quick table calculation applies to the instance.
    #[must_use]
    pub fn has_quick_table_calc(&self) -> bool {
        self.table_calcs.iter().any(|calc| calc.quick.is_some())
    }
}

/// What a column instance does to its base field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum InstanceDerivation {
    /// The field's values as they are (`none`).
    None,
    /// An aggregation (`sum`, `avg`, `attr`, `cntd`, …).
    Aggregate {
        /// The aggregation.
        function: AggregateFunction,
    },
    /// A discrete date part (`year`, `month`, `weekday`, `mdy`, …).
    DatePart {
        /// The part.
        part: DatePart,
    },
    /// A date truncated to a part (`tyr`, `tmn`, …), continuous or exact.
    DateTrunc {
        /// The unit truncated to.
        part: DatePart,
    },
    /// A calculation that aggregates itself (`usr`): the base field's own level applies.
    UserAggregate,
    /// Set membership: in or out (`InOut`).
    SetMembership,
    /// A derivation outside the known vocabulary, kept verbatim.
    Unknown {
        /// The value as written.
        value: String,
    },
}

impl InstanceDerivation {
    /// The family name used in summaries: `none`, `aggregate`, `datePart`, `dateTrunc`,
    /// `userAggregate`, `setMembership` or `unknown`.
    #[must_use]
    pub const fn family(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Aggregate { .. } => "aggregate",
            Self::DatePart { .. } => "datePart",
            Self::DateTrunc { .. } => "dateTrunc",
            Self::UserAggregate => "userAggregate",
            Self::SetMembership => "setMembership",
            Self::Unknown { .. } => "unknown",
        }
    }
}

/// An aggregation applied by a column instance.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum AggregateFunction {
    /// `SUM`.
    Sum,
    /// `AVG`.
    Avg,
    /// `MIN`.
    Min,
    /// `MAX`.
    Max,
    /// `COUNT`.
    Count,
    /// `COUNTD`.
    CountD,
    /// `MEDIAN`.
    Median,
    /// `ATTR`.
    Attribute,
    /// `COLLECT` (spatial).
    Collect,
    /// `STDEV`.
    Stdev,
    /// `STDEVP`.
    StdevP,
    /// `VAR`.
    Var,
    /// `VARP`.
    VarP,
}

/// A part of a date.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DatePart {
    /// Year.
    Year,
    /// Quarter.
    Quarter,
    /// Month.
    Month,
    /// Week.
    Week,
    /// Day of the week.
    Weekday,
    /// Day.
    Day,
    /// Hour.
    Hour,
    /// Minute.
    Minute,
    /// Second.
    Second,
    /// The month and year as a discrete integer (`MY`, `yyyymm`).
    My,
    /// The whole date, discrete (`MDY`).
    Mdy,
}

/// How a column instance acts in a view.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ViewRole {
    /// Splits the marks: part of the level of detail.
    Dimension,
    /// Aggregated to the level of detail.
    Measure,
    /// A parameter's value: neither splits nor aggregates.
    Parameter,
}

/// One `table-calc` element of a column instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TableCalcSetting {
    /// The quick table calculation (`type`), when this is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<TableCalcType>,
    /// The table-calculation field this setting addresses, for a calculated field that holds
    /// several table calculations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<ResolvedField>,
    /// Compute using: table, pane, rows, columns, cell or specific fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordering: Option<OrderingType>,
    /// The field for `ordering = field`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordering_field: Option<ResolvedField>,
    /// The addressing fields, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addressing: Vec<ResolvedField>,
    /// Sort direction of the addressing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_direction: Option<SortDirection>,
    /// The field the addressing is sorted by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_using: Option<ResolvedField>,
    /// The aggregation of a secondary calculation, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregation: Option<String>,
    /// The options of a quick table calculation, as written.
    #[serde(default, skip_serializing_if = "QuickOptions::is_empty")]
    pub options: QuickOptions,
}

/// A field reference from the source IR and what it resolves to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedField {
    /// The reference as the source IR holds it.
    pub reference: FieldRef,
    /// The column instance, where the reference is in a worksheet's or data source's scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<NodeId>,
    /// The base field; absent when the reference does not resolve (a diagnostic says so).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
}

/// One place where a worksheet uses a field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    /// Where.
    pub place: Place,
    /// What.
    pub field: ResolvedField,
}

/// A place in a worksheet that can hold a field.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum Place {
    /// The rows shelf.
    Rows,
    /// The columns shelf.
    Columns,
    /// A marks-card channel of a pane.
    Encoding {
        /// The pane index, in document order.
        pane: usize,
        /// The channel.
        channel: EncodingChannel,
    },
    /// The axis field of a pane (`x-axis-name`, `y-axis-name`).
    Axis {
        /// The pane index.
        pane: usize,
    },
    /// The fields labelling marks (`label-data`).
    LabelData {
        /// The pane index.
        pane: usize,
    },
    /// A reference inside the pane's mark label text.
    Label {
        /// The pane index.
        pane: usize,
    },
    /// A reference inside the pane's tooltip text.
    Tooltip {
        /// The pane index.
        pane: usize,
    },
    /// A reference line, band or distribution.
    ReferenceLine {
        /// The pane index.
        pane: usize,
        /// The reference line's id.
        line: NodeId,
    },
    /// A reference inside the worksheet title.
    Title,
    /// A reference inside the worksheet caption.
    Caption,
    /// A reference inside an annotation.
    Annotation,
    /// The field of a filter.
    Filter {
        /// The filter's id.
        filter: NodeId,
    },
    /// A field on the filters shelf (`slices`).
    FilterShelf,
    /// A sort, its field or the field it sorts by.
    Sort {
        /// The sort's id.
        sort: NodeId,
    },
    /// A field whose full range is shown.
    ShowFullRange,
    /// A dimension the view shows subtotals of.
    Subtotal,
    /// A field named by a column instance's table-calculation settings.
    TableCalc {
        /// The instance the settings belong to.
        instance: NodeId,
    },
}

/// The semantics of one worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetSemantics {
    /// The worksheet's id.
    pub id: NodeId,
    /// The worksheet's name.
    pub name: String,
    /// Whether, and through what, a viewer can see the worksheet.
    pub visibility: Visibility,
    /// The data sources the worksheet uses, sorted (`Parameters` excluded).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasources: Vec<String>,
    /// Every use of a field, in a fixed order: rows, columns, then per pane the encodings,
    /// axes, label data, label and tooltip text and reference lines, then title, caption,
    /// annotations, filters, filter shelf, sorts, full-range fields and table-calculation
    /// settings; within a place, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usages: Vec<Usage>,
    /// The level of detail.
    pub grain: Grain,
    /// The measure instances the view computes (on rows, columns or encodings), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<NodeId>,
    /// The filters that apply: data source and extract filters of the data sources used, then
    /// the worksheet's own; sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<NodeId>,
    /// Every calculation the worksheet reaches, with its stage, sorted by calc id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calcs: Vec<CalcStage>,
    /// Every field the worksheet reaches, through its usages, its filters, actions it takes part
    /// in and the dependency closure; sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reaches: Vec<NodeId>,
    /// The grand totals the view shows; subtotals are usages ([`Place::Subtotal`]).
    #[serde(default, skip_serializing_if = "GrandTotals::is_none")]
    pub grand_totals: GrandTotals,
    /// The view's sorts, resolved, in document order; their fields are also usages
    /// ([`Place::Sort`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sorts: Vec<ViewSort>,
    /// Whether aggregation is switched off (`view/aggregation@value` false, "Aggregate Measures"
    /// unticked): the view then shows one mark per row of the data.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disaggregated: bool,
    /// Whether the view shows empty rows or columns (`include-empty` on the rows or columns
    /// shelf): Tableau then lists every combination of the row headers' members with the
    /// column headers', data or not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show_empty: bool,
    /// Whether a shelf crosses discrete fields (`a * b`, two or more operands each holding a
    /// discrete field), rather than nesting them (`a / b`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crossed_headers: bool,
}

/// A view or default sort with its fields resolved to column instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewSort {
    /// The sort's id.
    pub id: NodeId,
    /// The kind of sort.
    pub kind: ViewSortKind,
    /// The sorted dimension's instance, when it resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
    /// The instance sorted by (computed and shelf sorts), when it resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<NodeId>,
    /// Direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<SortDirection>,
    /// A shelf sort's `is-on-innermost-dimension`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub innermost: Option<bool>,
    /// The literal members of a manual order, in list order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
}

/// The kinds of a view sort ([`crate::workbook::SortKind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ViewSortKind {
    /// Sort by a field's value, set from the field's sort dialog.
    Computed,
    /// Manual order.
    Manual,
    /// A sort set from the toolbar on a shelf.
    Shelf,
    /// Alphabetic order of the members.
    Alphabetic,
    /// The data source's order of the members.
    Natural,
}

/// The grand totals a view shows (`rows@total`, `cols@total`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GrandTotals {
    /// A total across the dimensions of the rows shelf.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rows: bool,
    /// A total across the dimensions of the columns shelf.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub columns: bool,
}

impl GrandTotals {
    /// Whether the view shows no grand total.
    pub fn is_none(&self) -> bool {
        !self.rows && !self.columns
    }
}

/// Whether a viewer can see a worksheet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Visibility {
    /// Placed on a dashboard, shown by a story point, published as a tab of its own, or shown in
    /// a visible worksheet's tooltip.
    pub visible: bool,
    /// Published as a tab of its own: the workbook has a worksheet window for it that is not
    /// hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tab: bool,
    /// The dashboards with a zone that shows it, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dashboards: Vec<NodeId>,
    /// The stories with a point that shows it, directly or through a dashboard, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stories: Vec<NodeId>,
    /// The worksheets whose tooltip shows it, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tooltips: Vec<NodeId>,
}

/// A worksheet's level of detail: the dimensions that split its marks.
///
/// Counted: dimension instances on rows, columns and every marks-card channel (color, size,
/// shape, label, detail, tooltip, path, angle, geometry), which is Tableau's rule that any
/// dimension on the marks card adds to the level of detail. Not counted: measures, parameters,
/// fields only on the filters shelf, in sorts, in text templates or in reference lines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Grain {
    /// The union over all panes: dimension instances, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dimensions: Vec<NodeId>,
    /// Per pane, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<PaneGrain>,
    /// Whether every shelf and encoding reference resolved, so the grain is exact.
    pub complete: bool,
    /// Whether the view folds measure axes onto one another (a dual axis, `fold='true'` on an
    /// axis), so its layers overlay; measures concatenated on a shelf without it stand side by
    /// side.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
}

/// The level of detail of one pane: rows and columns plus the pane's own encodings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaneGrain {
    /// The pane index.
    pub pane: usize,
    /// Dimension instances, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dimensions: Vec<NodeId>,
    /// The pane's mark type as saved (`Automatic` when Tableau chooses it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<MarkClass>,
    /// Whether Stack Marks is set off for the pane (`view/breakdown@value='off'`); by default
    /// Tableau stacks bars and areas.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unstacked: bool,
}

/// A calculation a worksheet reaches and the stage at which it is evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CalcStage {
    /// The calculated field.
    pub calc: NodeId,
    /// Its stage; absent when the calculation is unresolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
}
