//! Worksheets: shelves, panes, marks, encodings, filters, sorts and analytics.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::datasource::{DataSourceUse, Dependency};
use super::style::StyleRule;
use super::{
    EncodingChannel, FieldRef, FilterClass, FormattedText, GenericElement, GroupFilterFunction,
    MarkClass, ReferenceLineFormula, ReferenceLineScope, SortDirection,
};
use crate::{NodeId, SourceLocation};

/// A worksheet (`<worksheet>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Worksheet {
    /// Node id (`ws:<name>`).
    pub id: NodeId,
    /// The `<worksheet>` element.
    pub location: SourceLocation,
    /// Name (`name`).
    pub name: String,
    /// Sheet id (`simple-id@uuid`). Navigation buttons refer to the window id instead
    /// ([`Window::uuid`](super::Window::uuid)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Custom title (`layout-options/title`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<FormattedText>,
    /// Caption (`layout-options/caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<FormattedText>,
    /// Data sources the sheet uses (`view/datasources`), in document order.
    pub datasources: Vec<DataSourceUse>,
    /// Fields used, per data source (`view/datasource-dependencies`), in document order.
    pub dependencies: Vec<Dependency>,
    /// Whether measures are aggregated (`view/aggregation@value`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate_measures: Option<bool>,
    /// Filters (`view/filter`), in document order.
    pub filters: Vec<Filter>,
    /// Fields in the view's level of detail that are on no shelf (`view/slices/column`), in
    /// document order: filter fields and the like.
    pub slices: Vec<FieldRef>,
    /// Sorts (`view/computed-sort`, `view/manual-sort`, `view/shelf-sorts`), in document
    /// order.
    pub sorts: Vec<Sort>,
    /// Map sources the view uses (`view/mapsources/mapsource@name`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub map_sources: Vec<String>,
    /// The rows shelf.
    pub rows: Shelf,
    /// The columns shelf.
    pub cols: Shelf,
    /// Panes, in document order. The first pane is the default for the whole view; others
    /// apply to one axis (a measure on rows or columns).
    pub panes: Vec<Pane>,
    /// `panes@customization-axis`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customization_axis: Option<String>,
    /// Fields whose full range is shown (`show-full-range/column`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub show_full_range: Vec<FieldRef>,
    /// Dimensions the view shows subtotals of (`subtotals/column`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtotals: Vec<FieldRef>,
    /// Annotations, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<Annotation>,
    /// Forecast settings (`forecast-specification`). Generic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<BTreeMap<String, String>>,
    /// Tooltip mode (`tooltip-style@tooltip-mode`), for example `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip_mode: Option<String>,
    /// The sheet's style rules (`table/style`), in document order.
    pub style: Vec<StyleRule>,
}

/// A shelf (rows or columns): the original text and its parse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Shelf {
    /// The shelf text exactly as written, empty for an empty shelf.
    pub text: String,
    /// The parsed shelf, absent when the shelf is empty or does not parse (which is reported).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<ShelfExpr>,
    /// Whether the view shows a grand total across this shelf's dimensions (`total`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<bool>,
    /// Whether the view shows empty rows or columns along this shelf (`include-empty`, "Show
    /// Empty Rows" or "Show Empty Columns").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_empty: Option<bool>,
}

/// A parsed shelf expression. Tableau writes `a / b` for nesting, `a * b` for crossing and
/// `a + b` for concatenation (side by side), with parentheses for grouping; nesting binds
/// tightest and concatenation loosest. Chains of one operator are n-ary; parentheses are kept
/// as structure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ShelfExpr {
    /// A field (a column instance, `[ds].[sum:Sales:qk]`) or a generated field such as
    /// `[:Measure Names]`.
    Field {
        /// The field.
        field: FieldRef,
    },
    /// `a + b + ...`: side by side.
    Concat {
        /// Operands, left to right.
        operands: Vec<ShelfExpr>,
    },
    /// `a * b * ...`: crossed.
    Cross {
        /// Operands, left to right.
        operands: Vec<ShelfExpr>,
    },
    /// `a / b / ...`: nested.
    Nest {
        /// Operands, outer to inner.
        operands: Vec<ShelfExpr>,
    },
}

impl ShelfExpr {
    /// The fields of the expression, left to right.
    #[must_use]
    pub fn fields(&self) -> Vec<&FieldRef> {
        let mut out = Vec::new();
        let mut stack = vec![self];
        while let Some(expr) = stack.pop() {
            match expr {
                Self::Field { field } => out.push(field),
                Self::Concat { operands } | Self::Cross { operands } | Self::Nest { operands } => {
                    stack.extend(operands.iter().rev());
                }
            }
        }
        out
    }
}

/// A pane (`<pane>`): the marks of the view, or of one measure axis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Pane {
    /// Node id (`pane:<worksheet>/<position>`).
    pub id: NodeId,
    /// The `<pane>` element.
    pub location: SourceLocation,
    /// Pane id (`id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    /// The field of the column axis this pane belongs to (`x-axis-name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_axis: Option<FieldRef>,
    /// Position of the column axis (`x-index`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_index: Option<String>,
    /// The field of the row axis this pane belongs to (`y-axis-name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y_axis: Option<FieldRef>,
    /// Position of the row axis (`y-index`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y_index: Option<String>,
    /// `selection-relaxation-option`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_relaxation: Option<String>,
    /// `generated-title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_title: Option<String>,
    /// Mark type (`mark@class`).
    pub mark: MarkClass,
    /// Mark sizing settings (`mark-sizing`), by attribute name. Generic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_sizing: Option<BTreeMap<String, String>>,
    /// `view/breakdown@value`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakdown: Option<String>,
    /// Encodings, in document order.
    pub encodings: Vec<Encoding>,
    /// Fields whose values label marks (`label-data@column`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub label_data: Vec<FieldRef>,
    /// Custom label (`customized-label`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<FormattedText>,
    /// Custom tooltip (`customized-tooltip`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<FormattedText>,
    /// `customized-tooltip@show-buttons`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip_show_buttons: Option<bool>,
    /// Reference lines, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_lines: Vec<ReferenceLine>,
    /// Drop lines (`dropline`), by attribute name. Generic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_lines: Option<BTreeMap<String, String>>,
    /// Trend line (`trend-line`), by attribute name, for example `fit` (`linear`, `log`,
    /// `exp`, `polynomial`, `power`). Generic: there is none in the reference corpus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend_line: Option<BTreeMap<String, String>>,
    /// The pane's style rules, in document order.
    pub style: Vec<StyleRule>,
}

/// An encoding (`encodings/<channel column='...'>`): a field on the Marks card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Encoding {
    /// Node id (`enc:<worksheet>/<pane>/<channel>/<position>`).
    pub id: NodeId,
    /// The encoding element.
    pub location: SourceLocation,
    /// Channel.
    pub channel: EncodingChannel,
    /// The field (`column`).
    pub field: FieldRef,
}

/// A filter (`<filter>`), on a worksheet, a data source or an extract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    /// Node id (`filter:<owner>/<position>`).
    pub id: NodeId,
    /// The `<filter>` element.
    pub location: SourceLocation,
    /// Class (`class`).
    pub class: FilterClass,
    /// Filtered field (`column`).
    pub field: FieldRef,
    /// Whether this is a context filter (`context`).
    pub context: bool,
    /// Filter group (`filter-group`): filters with the same group are applied together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_group: Option<String>,
    /// Quantitative filter: which values are kept (`included-values`), for example
    /// `in-range` or `non-null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub included_values: Option<String>,
    /// Quantitative filter minimum (`min`), a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    /// Quantitative filter maximum (`max`), a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    /// Categorical filter: the member selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<GroupFilter>,
    /// Relative-date filter: the period window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_date: Option<RelativeDate>,
    /// Whether null values pass the filter (`include-null`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_null: Option<bool>,
    /// Whether the filter is driven by a filter action (a group filter marked
    /// `user:ui-action-filter`).
    pub from_action: bool,
    /// Whether a filter control for this filter is shown: a `filter` card in the worksheet's
    /// window, or a `filter` zone on a dashboard naming this worksheet and field.
    pub shown_as_control: bool,
    /// Whether the filter hides members rather than excluding them (`kind='hide'`, written by
    /// "Hide" on a header): their marks are removed after every table calculation, so they still
    /// count in a total of the view.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// The window of a relative-date filter: periods `first_period..=last_period` of `period_type`
/// counted from the anchor (today when absent). For example, `-2..=0` months is "last 3
/// months".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RelativeDate {
    /// Period unit (`period-type-v2`, else `period-type`), for example `year`, `quarter`,
    /// `month`, `week` or `day`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_type: Option<String>,
    /// First period relative to the anchor (`first-period`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_period: Option<i64>,
    /// Last period relative to the anchor (`last-period`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_period: Option<i64>,
    /// Anchor date (`period-anchor`, else `anchor`), a Tableau literal such as
    /// `#2024-03-15 00:00:00#`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// Whether dates after the window are kept (`include-future`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_future: Option<bool>,
}

/// A node of a member selection (`<groupfilter>`): Tableau's set algebra over members.
///
/// - `member`: one member ([`GroupFilter::member`]) of a level.
/// - `union`, `intersection`, `except`, `crossjoin`: combine the children.
/// - `level-members`: all members of a level ("all").
/// - `range`: members from [`GroupFilter::from`] to [`GroupFilter::to`].
/// - `end`: top or bottom N ([`GroupFilter::end`], [`GroupFilter::count`]) of the child.
/// - `order`: the child ordered by an expression.
/// - `filter`: members satisfying a condition ([`GroupFilter::expression`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupFilter {
    /// Function (`function`).
    pub function: GroupFilterFunction,
    /// Level (`level`), a field name with brackets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// Member (`member`), a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// Range start (`from`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Range end (`to`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Number of members for top or bottom N (`count`), a literal or a parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<String>,
    /// `top` or `bottom` (`end`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// Direction of an `order` (`direction`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    /// Formula of an `order` or a `filter` (`expression`), verbatim. Not parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
    /// `units`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    /// Tableau UI hints in the `user:` namespace (`ui-enumeration`, `ui-marker`,
    /// `ui-domain`, `ui-action-filter`, `ui-top-by-field`, `op` and so on), by local name.
    /// Generic.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub user: BTreeMap<String, String>,
    /// Children, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<GroupFilter>,
}

/// A sort.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Sort {
    /// Node id (`sort:<owner>/<position>`).
    pub id: NodeId,
    /// The sort element.
    pub location: SourceLocation,
    /// The sort.
    pub kind: SortKind,
}

/// The kinds of sort.
///
/// Data-source-order sorts are not modelled: the sample corpus has none, so their XML form
/// is not known; an unmodelled sort element is reported as unhandled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum SortKind {
    /// Sort by a field's value (`computed-sort`; `sort class='computed'` in workbooks of
    /// version 10.5 and earlier).
    Computed {
        /// The sorted field (`column`).
        field: FieldRef,
        /// Direction (`direction`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<SortDirection>,
        /// Sort by (`using`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        using: Option<FieldRef>,
    },
    /// Manual order (`manual-sort`; `sort class='manual'` in workbooks of version 10.5 and
    /// earlier).
    Manual {
        /// The sorted field (`column`).
        field: FieldRef,
        /// Direction (`direction`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<SortDirection>,
        /// Members in order (`dictionary/bucket`), Tableau literals.
        members: Vec<String>,
    },
    /// Alphabetic order of the members (`alphabetic-sort`; `sort class='alphabetic'` in
    /// workbooks of version 10.5 and earlier).
    Alphabetic {
        /// The sorted field (`column`).
        field: FieldRef,
        /// Direction (`direction`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<SortDirection>,
    },
    /// The data source's order of the members, Tableau's "Data source order"
    /// (`natural-sort`; `sort class='natural'` in workbooks of version 10.5 and earlier).
    Natural {
        /// The sorted field (`column`).
        field: FieldRef,
        /// Direction (`direction`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<SortDirection>,
    },
    /// A sort set from the toolbar on a shelf (`shelf-sorts/shelf-sort-v2`).
    Shelf {
        /// The sorted dimension (`dimension-to-sort`).
        field: FieldRef,
        /// Direction (`direction`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<SortDirection>,
        /// Sort by (`measure-to-sort-by`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        using: Option<FieldRef>,
        /// Shelf (`shelf`), `rows` or `columns`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shelf: Option<String>,
        /// `is-on-innermost-dimension`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        innermost: Option<bool>,
    },
}

/// A reference line or band (`<reference-line>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceLine {
    /// Node id (`refline:<worksheet>/<pane>/<position>`).
    pub id: NodeId,
    /// The `<reference-line>` element.
    pub location: SourceLocation,
    /// Line id (`id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_id: Option<String>,
    /// Computation (`formula`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<ReferenceLineFormula>,
    /// The box plot this element stands for. Tableau then draws no line, whatever `formula` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_plot: Option<BoxPlot>,
    /// Scope (`scope`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ReferenceLineScope>,
    /// The axis (`axis-column`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<FieldRef>,
    /// The computed field (`value-column`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_field: Option<FieldRef>,
    /// Constant value (`value`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// The other line of a band (`paired-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_id: Option<String>,
    /// Label type (`label-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_type: Option<String>,
    /// Tooltip type (`tooltip-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip_type: Option<String>,
    /// Custom tooltip (`tooltip`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    /// Confidence or percentile (`probability`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probability: Option<String>,
    /// `symmetric`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symmetric: Option<bool>,
    /// Drawing order (`z-order`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_order: Option<String>,
    /// `enable-instant-analytics`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instant_analytics: Option<bool>,
}

/// A box plot: a `<reference-line>` with at least one of these attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoxPlot {
    /// `boxplot-whisker-type`, for example `standard` or `minmax`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whisker_type: Option<String>,
    /// `boxplot-mark-exclusion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_exclusion: Option<String>,
}

/// An annotation (`<annotation>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Annotation {
    /// Node id (`annot:<worksheet>/<position>`).
    pub id: NodeId,
    /// The `<annotation>` element.
    pub location: SourceLocation,
    /// Class (`class`): `mark`, `point` or `area`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Annotation id (`id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_id: Option<String>,
    /// `mark-position`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_position: Option<String>,
    /// `pullback`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pullback: Option<String>,
    /// `text-width`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_width: Option<String>,
    /// Position of the text box (`body@x`, `body@y`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<(String, String)>,
    /// The text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<FormattedText>,
    /// The annotated point (`point`): a visual coordinate. Generic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<GenericElement>,
}
