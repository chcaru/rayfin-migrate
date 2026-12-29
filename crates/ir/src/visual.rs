//! The visual plan: what each worksheet draws, described without reference to Tableau's file
//! format or to any rendering library.
//!
//! A [`WorksheetPlan`] is complete: an assembler emits a chart from it, the semantic model (for
//! the fields and column instances it names) and the query results, without reading the
//! workbook again. It describes:
//!
//! - the **table**: rows and columns each split into discrete fields, which make nested
//!   headers ([`HeaderLevel`]), and continuous fields, which make axes ([`AxisSlot`]); the
//!   explicit grid of panes those produce ([`PaneGrid`]); and, when Measure Names or Measure
//!   Values appear, the measures they fold ([`MeasureFold`]);
//! - the **layers**: one per marks card, each with a resolved mark type and where it came from
//!   ([`MarkSource`]), the field on each channel, the fields that split marks, stacking, labels,
//!   tooltips and colour, shape and size assignments;
//! - the **order** of members of every discrete field, **reference lines**, the title, and a
//!   **support level** per feature with the codes of the diagnostics that set it.
//!
//! Fields are named by [`FieldUse`]: the column instance and base field of the semantic model
//! ([`crate::semantic`]), with how the view uses them. Values Tableau writes as text (colours,
//! format strings, axis bounds, member values) are kept as written.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::semantic::ViewRole;
use crate::{DiagnosticCode, Diagnostics, NodeId, SupportLevel};

/// Version of the visual plan format. Incremented on every incompatible change.
pub const VISUAL_SCHEMA_VERSION: u32 = 1;

/// The visual plans of one workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VisualPlans {
    /// Version of this format: [`VISUAL_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The workbook.
    pub workbook: NodeId,
    /// One plan per visible worksheet, sorted by id. Worksheets nobody can see are not planned;
    /// a diagnostic names each of them.
    pub worksheets: Vec<WorksheetPlan>,
    /// Findings of the planner (codes `VIS…`), sorted.
    #[serde(default, skip_serializing_if = "Diagnostics::is_empty")]
    pub diagnostics: Diagnostics,
}

impl VisualPlans {
    /// The plan of the worksheet with the given id.
    #[must_use]
    pub fn worksheet(&self, id: &NodeId) -> Option<&WorksheetPlan> {
        self.worksheets
            .binary_search_by(|plan| plan.id.cmp(id))
            .ok()
            .map(|i| &self.worksheets[i])
    }
}

/// The visual plan of one worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetPlan {
    /// The worksheet (`ws:<name>`), as in the source IR and the semantic model.
    pub id: NodeId,
    /// The worksheet name.
    pub name: String,
    /// [`SupportLevel::Unsupported`] when the chart as a whole cannot be drawn from this plan:
    /// a core feature (table, marks, channels or maps) is unsupported, as for a map.
    /// [`SupportLevel::Approximate`] when any feature is less than exact (an annotation or a
    /// trend line left out, for example), [`SupportLevel::Exact`] otherwise.
    pub support: SupportLevel,
    /// Support per feature the worksheet uses, sorted by feature. Features not used are absent.
    pub features: Vec<FeatureSupport>,
    /// The title as authored; absent when the worksheet keeps the default title (its name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TextTemplate>,
    /// Headers, axes and the grid of panes.
    pub table: TablePlan,
    /// The layers of marks, in marks-card order.
    pub layers: Vec<Layer>,
    /// The member order of each discrete field in the view, in order of first appearance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orders: Vec<MemberOrder>,
    /// Reference lines and bands, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_lines: Vec<ReferenceLinePlan>,
    /// When Tableau shows the worksheet's tooltips.
    #[serde(default, skip_serializing_if = "TooltipMode::is_responsive")]
    pub tooltip_mode: TooltipMode,
}

/// When Tableau shows a worksheet's tooltips (the worksheet's tooltip mode).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TooltipMode {
    /// As soon as the pointer is on a mark (Tableau's default, "responsive").
    #[default]
    Responsive,
    /// After the pointer rests on a mark ("on hover", `sticky` in the workbook).
    OnHover,
    /// Never: the worksheet's tooltips are switched off.
    None,
}

impl TooltipMode {
    /// The mode a workbook writes (`tooltip-mode`); absent is the default.
    #[must_use]
    pub fn from_workbook(mode: Option<&str>) -> Self {
        match mode {
            Some("none") => Self::None,
            Some("sticky") => Self::OnHover,
            _ => Self::Responsive,
        }
    }

    /// Whether this is the default mode.
    #[must_use]
    pub fn is_responsive(&self) -> bool {
        *self == Self::Responsive
    }
}

/// A feature of a chart for which support is reported separately.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Feature {
    /// Rows, columns, headers and the pane grid.
    Table,
    /// Measure Names and Measure Values.
    MeasureFold,
    /// Mark types.
    Marks,
    /// Fields on the channels of the marks cards.
    Channels,
    /// Stacking of marks.
    Stacking,
    /// Member order of discrete fields.
    Order,
    /// Axes: titles, ranges, scales, tick formats.
    Axes,
    /// Headers of discrete fields.
    Headers,
    /// Mark labels.
    Labels,
    /// Tooltips.
    Tooltips,
    /// The worksheet title.
    Title,
    /// Reference lines and bands.
    ReferenceLines,
    /// Colour assignments.
    Colors,
    /// Shape assignments.
    Shapes,
    /// Size assignments.
    Sizes,
    /// Geographic maps (filled and point).
    Maps,
    /// Annotations.
    Annotations,
    /// Trend lines.
    TrendLines,
    /// Drop lines.
    DropLines,
    /// Forecasts.
    Forecast,
    /// Grand totals and subtotals.
    Totals,
}

/// The support level of one feature of a worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSupport {
    /// The feature.
    pub feature: Feature,
    /// How faithfully it is planned.
    pub support: SupportLevel,
    /// Codes of the diagnostics that lowered the level, sorted and unique; empty when exact.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<DiagnosticCode>,
}

/// A field as a view uses it: a column instance of the semantic model and its base field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldUse {
    /// The column instance (`inst:…` or `dsinst:…`).
    pub instance: NodeId,
    /// The base field (`fld:…`).
    pub field: NodeId,
    /// Continuous (makes an axis or a ramp) rather than discrete (makes headers or categories).
    pub continuous: bool,
    /// Whether it acts as a dimension (splits marks) or a measure (is aggregated) here.
    pub role: ViewRole,
}

/// Which of the two shelves.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ShelfKind {
    /// Rows: headers down the left, axes vertical.
    Rows,
    /// Columns: headers across the top, axes horizontal.
    Columns,
}

/// The table structure of a worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TablePlan {
    /// The rows shelf.
    pub rows: ShelfPlan,
    /// The columns shelf.
    pub columns: ShelfPlan,
    /// The grid of panes the axis slots of both shelves make.
    pub grid: PaneGrid,
    /// The measures Measure Names and Measure Values stand for, when either is in the view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure_fold: Option<MeasureFold>,
    /// The fill behind the table, its headers and panes (the worksheet's `table` background
    /// colour), as `#rrggbb` or `#rrggbbaa` in lower case: an alpha of `00` is Tableau's "None",
    /// through which the dashboard shows. Absent where it is Tableau's default, white.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

/// One shelf: discrete fields make headers, continuous fields make axes.
///
/// Headers partition the shelf: every combination of their members repeats the shelf's axis
/// slots (or, with no axis slot, makes one cell of a text table or a row of discrete marks).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShelfPlan {
    /// Discrete fields, outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<HeaderLevel>,
    /// Continuous fields, in shelf order: each slot is one track of panes. Several slots lie
    /// side by side (columns) or stacked (rows); a slot with two axes is a dual axis.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<AxisSlot>,
    /// The worksheet hides the field labels of this shelf's headers (Tableau shows them unless
    /// a worksheet style rule sets `display-field-labels` to false for the shelf).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub field_labels_hidden: bool,
    /// The shelf's dividers, where the worksheet formats them.
    #[serde(default, skip_serializing_if = "Dividers::is_default")]
    pub dividers: Dividers,
}

/// A shelf's dividers as the worksheet formats them (row dividers on rows, column dividers on
/// columns); each is absent where Tableau's default applies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dividers {
    /// The lines across the panes between header groups (`table-div`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<LineFormat>,
    /// The line between the shelf's headers and the panes (`header-div`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<LineFormat>,
    /// How many header levels, outermost first, are divided (`table-div`: `div-level`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
}

impl Dividers {
    /// Whether every divider takes Tableau's default.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A level of headers made by a discrete field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderLevel {
    /// The field.
    pub field: FieldUse,
    /// Whether the header labels are shown.
    pub visible: bool,
    /// The format of the header labels, as Tableau writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// The height in pixels the worksheet stores for a column header's band (a header rule's
    /// format `height` addressed to the field); Tableau draws the band at that height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// The width in pixels the worksheet stores for a row header's band (a header rule's format
    /// `width` addressed to the field); Tableau draws the band at that width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// A track of panes for one continuous position on a shelf.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AxisSlot {
    /// Position on the shelf among the slots, from 0.
    pub index: u32,
    /// One axis, or two for a dual axis (the primary first, drawn on the leading side).
    pub axes: Vec<AxisPlan>,
    /// Present when the slot is a dual axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dual: Option<DualAxis>,
}

/// How the two axes of a dual axis relate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DualAxis {
    /// Whether both axes share one scale (synchronized) or each has its own.
    pub synchronized: bool,
    /// Whether the primary axis's marks are drawn above the secondary's (by default the
    /// secondary's marks are drawn on top).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary_on_top: bool,
}

/// One continuous axis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AxisPlan {
    /// The field the axis measures.
    pub field: FieldUse,
    /// The title.
    pub title: AxisTitle,
    /// Whether the axis (line, ticks, labels and title) is shown.
    pub visible: bool,
    /// The range of values the axis spans.
    pub range: AxisRange,
    /// Whether the range is shared by all panes of the slot or computed per pane.
    pub range_scope: RangeScope,
    /// Whether the axis runs from high to low.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reversed: bool,
    /// Linear or logarithmic.
    pub scale: AxisScale,
    /// The tick label format, as Tableau writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_format: Option<String>,
    /// Tick spacing, when fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticks: Option<TickSpacing>,
    /// The lines the axis draws, where the worksheet formats them.
    #[serde(default, skip_serializing_if = "AxisLines::is_default")]
    pub lines: AxisLines,
    /// The axis's thickness in pixels across its length, its title included, where the worksheet
    /// stores one (`axis` format `height` for an axis on columns, `width` for one on rows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
}

/// The lines of an axis as the worksheet formats them; each is absent where Tableau's default
/// applies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AxisLines {
    /// The axis line along the pane's edge (`axis`: `line-visibility`, `stroke-color`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruler: Option<LineFormat>,
    /// The tick marks (`axis`: `tick-color`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticks: Option<LineFormat>,
    /// The grid lines across the panes at the ticks (`gridline`, by the axis's shelf).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<LineFormat>,
    /// The line at zero across the panes (`zeroline`, by the axis's shelf).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero: Option<LineFormat>,
}

impl AxisLines {
    /// Whether every line takes Tableau's default.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// How a line is formatted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LineFormat {
    /// Not drawn: its visibility is off, or its color fully transparent.
    Hidden,
    /// Drawn; in its own color (`#rrggbb`), pattern and width when the worksheet sets them.
    Drawn {
        /// The color.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        /// The pattern as Tableau writes it (`line-pattern-only`): `solid`, `dashed`, `dotted`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        /// The width in pixels (`stroke-size`), where the worksheet sets one other than 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
    },
}

/// The title of an axis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AxisTitle {
    /// The title as authored; absent when the default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<String>,
    /// The default title Tableau derives from the field (its name with the aggregation, such as
    /// `Avg. Sales`). Best effort: Tableau's wording is not reproduced for every derivation.
    pub default: String,
    /// The subtitle as authored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
}

/// The range of an axis. Bounds are kept as written: numbers, or `#…#` date literals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum AxisRange {
    /// From the data.
    Automatic {
        /// Whether zero is always included.
        include_zero: bool,
    },
    /// Both bounds fixed.
    Fixed {
        /// Lower bound.
        min: String,
        /// Upper bound.
        max: String,
    },
    /// The lower bound fixed, the upper from the data.
    FixedMin {
        /// Lower bound.
        min: String,
    },
    /// The upper bound fixed, the lower from the data.
    FixedMax {
        /// Upper bound.
        max: String,
    },
}

/// Whether an automatic range is shared.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum RangeScope {
    /// One range for every pane of the slot (Tableau's "uniform").
    Shared,
    /// Each row or column of panes has its own range.
    Independent,
}

/// The scale of an axis.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum AxisScale {
    /// Linear.
    Linear,
    /// Logarithmic.
    Logarithmic,
}

/// Fixed tick spacing of an axis, as written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TickSpacing {
    /// Distance between major ticks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub major_spacing: Option<String>,
    /// A value a major tick falls on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub major_origin: Option<String>,
    /// Unit of the major spacing on a date axis (`years`, `months`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub major_units: Option<String>,
    /// Whether major ticks (and with them the tick labels) are shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub major_visible: Option<bool>,
    /// Distance between minor ticks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor_spacing: Option<String>,
    /// A value a minor tick falls on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor_origin: Option<String>,
    /// Unit of the minor spacing on a date axis (`months`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor_units: Option<String>,
    /// Whether minor ticks are shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor_visible: Option<bool>,
}

/// The grid of panes: one row per axis slot of the rows shelf (one row when it has none),
/// times one column per axis slot of the columns shelf (likewise). Headers then repeat the
/// whole grid for every combination of their members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaneGrid {
    /// Number of rows of panes.
    pub rows: u32,
    /// Number of columns of panes.
    pub columns: u32,
    /// Every cell, row-major.
    pub cells: Vec<PaneCell>,
}

/// One cell of the pane grid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaneCell {
    /// Row, from 0.
    pub row: u32,
    /// Column, from 0.
    pub column: u32,
    /// The axis slot of the rows shelf that gives the vertical position, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_slot: Option<u32>,
    /// The axis slot of the columns shelf that gives the horizontal position, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_slot: Option<u32>,
    /// The layers drawn in the cell, bottom first (indexes into [`WorksheetPlan::layers`]).
    pub layers: Vec<u32>,
}

/// The measures Measure Names and Measure Values fold into a name and a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureFold {
    /// The measures, in the order their names are shown.
    pub measures: Vec<FieldUse>,
    /// Where Measure Names is, if in the view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<FieldUse>,
    /// Where Measure Values is, if in the view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<FieldUse>,
    /// The format of each measure's values where Measure Values shows them, as Tableau writes
    /// it (the worksheet's cell format of the measure, else its column's default), sorted by
    /// instance; measures without one are not listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<ValueFormat>,
}

/// A layer of marks: one marks card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    /// Position in [`WorksheetPlan::layers`], from 0.
    pub index: u32,
    /// The source pane whose marks card the layer follows.
    pub pane: NodeId,
    /// The axis this marks card belongs to. Absent for the card that applies to every axis
    /// (Tableau's "All" card, and the only card of a view with no more than one measure axis);
    /// a pane cell draws that card for each of its axes that has no card of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<LayerAxis>,
    /// The mark type.
    pub mark: MarkType,
    /// Where the mark type comes from.
    pub mark_source: MarkSource,
    /// What the inference rule gives, when the workbook leaves the mark type automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inferred_mark: Option<MarkType>,
    /// The field on each channel, in marks-card order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ChannelBinding>,
    /// The level of detail: every field that acts as a dimension and so splits the marks of
    /// this layer (on rows, then columns, then the channels of this card), as column instances,
    /// in that order, each once. Measure Names counts as a dimension.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<NodeId>,
    /// Whether and how marks stack.
    pub stacking: Stacking,
    /// Mark labels.
    pub label: LabelPlan,
    /// The tooltip; absent when the default tooltip applies.
    ///
    /// The default lists every field of the marks card, rows and columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<TooltipPlan>,
    /// Colour assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorPlan>,
    /// Shape assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<ShapePlan>,
    /// Size assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<SizePlan>,
    /// Formats of values shown in the marks (labels, text and tooltips), as Tableau writes
    /// them, sorted by instance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub value_formats: Vec<ValueFormat>,
    /// Line markers (`mark-markers-mode`), as written: `all` draws one at every point, `auto`
    /// (the default) only on selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markers: Option<String>,
    /// Mark borders (`has-stroke` true): the border colour as written (`stroke-color`); absent
    /// when the pane draws none or does not write its colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
}

/// The axis a marks card belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerAxis {
    /// The shelf.
    pub shelf: ShelfKind,
    /// The slot on the shelf.
    pub slot: u32,
    /// The axis within the slot: 0 primary, 1 the second of a dual axis.
    pub axis: u32,
}

/// A mark type.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum MarkType {
    /// Bars from zero (or stacked on the previous bar).
    Bar,
    /// A line through the marks, in path order.
    Line,
    /// A filled area under a line.
    Area,
    /// A square, filling the cell in a heat map or a highlight table.
    Square,
    /// A circle.
    Circle,
    /// A shape from a shape palette.
    Shape,
    /// Text.
    Text,
    /// A pie, its wedges sized by the angle channel.
    Pie,
    /// A Gantt bar: a bar starting at the position and as long as the size.
    Gantt,
    /// A polygon, its vertices in path order.
    Polygon,
    /// A filled geographic area.
    FilledMap,
    /// A density (heat) map.
    Density,
}

impl MarkType {
    /// The name as serialized.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Line => "line",
            Self::Area => "area",
            Self::Square => "square",
            Self::Circle => "circle",
            Self::Shape => "shape",
            Self::Text => "text",
            Self::Pie => "pie",
            Self::Gantt => "gantt",
            Self::Polygon => "polygon",
            Self::FilledMap => "filledMap",
            Self::Density => "density",
        }
    }
}

/// Where a resolved mark type comes from.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum MarkSource {
    /// The workbook names the mark type.
    Workbook,
    /// The workbook says "Automatic"; Tableau's report of the rendered view gives the type.
    Report,
    /// The workbook says "Automatic" and no report is available; a rule gives the type.
    Inferred,
}

/// A channel of a marks card.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    /// Colour.
    Color,
    /// Size.
    Size,
    /// Shape.
    Shape,
    /// Label (text of text marks).
    Label,
    /// Detail: splits marks without encoding anything visible.
    Detail,
    /// Tooltip only.
    Tooltip,
    /// Path: the order of points along a line or polygon.
    Path,
    /// Angle: the size of a pie wedge.
    Angle,
    /// Geometry: a spatial value drawn as is.
    Geometry,
}

impl Channel {
    /// The name as serialized.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Size => "size",
            Self::Shape => "shape",
            Self::Label => "label",
            Self::Detail => "detail",
            Self::Tooltip => "tooltip",
            Self::Path => "path",
            Self::Angle => "angle",
            Self::Geometry => "geometry",
        }
    }
}

/// A field on a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelBinding {
    /// The channel.
    pub channel: Channel,
    /// The field.
    pub field: FieldUse,
}

/// Stacking of the marks of a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Stacking {
    /// Whether marks that share a position stack along the measure axis.
    pub stacked: bool,
    /// Whether the workbook sets stacking or the rule for "Automatic" gives it.
    pub source: StackingSource,
}

/// Where a stacking decision comes from.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum StackingSource {
    /// The workbook turns stacking on or off.
    Workbook,
    /// Tableau's automatic rule: bars and areas on a measure axis stack, other marks overlap.
    Rule,
}

/// Mark labels of a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelPlan {
    /// Whether labels are shown. Text marks always show their text.
    pub shown: bool,
    /// The label text as authored; absent when the default (the label channel fields, one per
    /// line) applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<TextTemplate>,
    /// The colour the worksheet gives its labels (`#rrggbb`): a `datalabel` colour in the
    /// author's colour mode, or for a text mark the pane text's (`cell`) colour. Absent for
    /// Tableau's automatic colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// The base font of a shown label, with pane settings taking precedence over worksheet settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<LabelStyle>,
    /// Which marks carry a label (Tableau's "Marks to label"); absent where every mark does. Text
    /// marks always show their text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marks: Option<LabelMarks>,
    /// The side of a circle or shape the author puts its label on (the label's own horizontal
    /// alignment); absent for Tableau's automatic side and for a label above or below its mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<LabelSide>,
}

/// Where a point's label stands: beside its mark or on it, always centred on its height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LabelSide {
    /// To the left of the mark.
    Left,
    /// On the mark.
    Center,
    /// To the right of the mark.
    Right,
}

/// The marks a layer labels, where not all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LabelMarks {
    /// The first and last mark of each line: the marks of a pane that share their discrete
    /// colour, size, shape and splitting detail, in the order of the path or of the position
    /// that is not the measure.
    LineEnds {
        /// Whether the first mark is labelled.
        first: bool,
        /// Whether the last mark is labelled.
        last: bool,
    },
    /// The marks at the minimum and maximum of a field within each scope; every mark at an
    /// extreme when several tie.
    Range {
        /// Whether the marks at the minimum are labelled.
        min: bool,
        /// Whether the marks at the maximum are labelled.
        max: bool,
        /// Over which marks the extremes are taken.
        scope: LabelScope,
        /// The field whose extremes are taken; absent for the measure the marks are drawn at.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<FieldUse>,
    },
}

/// Over which marks a range of labels takes its minimum and maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LabelScope {
    /// Each pane.
    Pane,
    /// Each cell: a pane and its members of the innermost discrete fields on both shelves.
    Cell,
    /// The whole table.
    Table,
}

/// Font attributes that apply wherever a label run does not set its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelStyle {
    /// Font size in points, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<String>,
    /// Font family, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// Font weight, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<String>,
}

/// The tooltip of a layer, when it differs from the default (every field of the marks card).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipPlan {
    /// Whether tooltips are shown at all.
    pub shown: bool,
    /// The tooltip text as authored; absent when the default text applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<TextTemplate>,
}

/// Text with embedded field references, as authored in a title, a label or a tooltip.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextTemplate {
    /// The parts, in order.
    pub parts: Vec<TemplatePart>,
}

/// A piece of a [`TextTemplate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum TemplatePart {
    /// Literal text (it may hold line breaks).
    Text {
        /// The text.
        text: String,
        /// Its style.
        #[serde(default, skip_serializing_if = "TextStyle::is_plain")]
        style: TextStyle,
    },
    /// The value of a field for the mark (or the view, in a title).
    Field {
        /// The field.
        field: FieldUse,
        /// Its style.
        #[serde(default, skip_serializing_if = "TextStyle::is_plain")]
        style: TextStyle,
    },
    /// A value Tableau supplies, such as the sheet name, by its name as written.
    Placeholder {
        /// The name, for example `Sheet Name`.
        name: String,
        /// Its style.
        #[serde(default, skip_serializing_if = "TextStyle::is_plain")]
        style: TextStyle,
    },
}

/// Character style of a piece of text, as written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextStyle {
    /// Bold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    /// Italic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    /// Underlined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline: Option<bool>,
    /// Font family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_name: Option<String>,
    /// Font size in points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<String>,
    /// Colour, `#rrggbb` or `#rrggbbaa`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Horizontal alignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment: Option<String>,
}

impl TextStyle {
    /// Whether nothing is set.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// The colour of the marks of a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColorPlan {
    /// The colour of every mark when no field is on the colour channel, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// The field on the colour channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldUse>,
    /// How the field's values map to colours; absent when Tableau's default palette applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<ColorScheme>,
    /// Opacity of the marks, as written: from 0 (transparent) to 255 (opaque).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<String>,
    /// Set when several fields are on the colour channel: Tableau colours by their combination.
    /// [`ColorPlan::field`] and [`ColorPlan::scheme`] then describe the first field alone and do
    /// not apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combination: Option<ColorCombination>,
}

/// Colour by the combination of several fields: one colour per distinct combination of their
/// members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColorCombination {
    /// The fields, in the order the workbook's palette lists their members (the order of the
    /// colour shelf when the workbook has no palette for them).
    pub fields: Vec<FieldUse>,
    /// The palette name; absent for the default palette.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<String>,
    /// Explicit assignments, in document order; other combinations take palette colours.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignments: Vec<CombinationAssignment>,
}

/// A colour assigned to one combination of members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CombinationAssignment {
    /// One member per field of the combination, in its order, as Tableau writes a literal.
    pub members: Vec<String>,
    /// The colour (`#rrggbb`).
    pub value: String,
}

/// How a field's values map to colours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ColorScheme {
    /// Discrete values: a palette, with members assigned explicitly.
    Categorical {
        /// The palette name; absent for the default palette.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        palette: Option<String>,
        /// Explicit assignments, in document order; other members take palette colours in
        /// member order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        assignments: Vec<MemberAssignment>,
    },
    /// Continuous values: a ramp.
    Ramp {
        /// The palette name; absent for a custom ramp.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        palette: Option<String>,
        /// The ramp's colours, low to high, for a custom ramp.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        colors: Vec<String>,
        /// Whether the ramp diverges around a centre rather than running sequentially; absent
        /// for a named palette, whose kind the workbook does not record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diverging: Option<bool>,
        /// Number of steps, when stepped rather than smooth.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
        /// Whether the ramp runs high to low.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reversed: bool,
        /// Fixed start of the ramp, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<String>,
        /// Fixed end of the ramp, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<String>,
        /// Fixed centre of a diverging ramp, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<String>,
        /// Tableau's "Use Full Color Range" (`symmetric` false): each side of a diverging ramp's
        /// centre spans its own distance to the end of the data.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full_range: bool,
        /// Whether totals count when the ramp's range is computed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        include_totals: bool,
    },
}

/// A member assigned a colour or a shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemberAssignment {
    /// The member, as Tableau writes a literal: quoted string, number, `true`/`false`, `#…#`
    /// date, or `%null%`.
    pub member: String,
    /// The colour (`#rrggbb`) or shape (palette path) assigned.
    pub value: String,
}

/// The shapes of the marks of a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShapePlan {
    /// The shape of every mark when no field is on the shape channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// The field on the shape channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldUse>,
    /// Explicit assignments, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignments: Vec<MemberAssignment>,
}

/// The sizes of the marks of a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SizePlan {
    /// The size of every mark (the size slider), as written: a fraction of the largest size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// The field on the size channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldUse>,
    /// How values map to sizes, when the workbook says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<SizeScale>,
}

/// How values map to sizes, as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SizeScale {
    /// Smallest mark size, as a fraction of the largest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_size: Option<String>,
    /// Largest mark size, as a fraction of the largest available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size: Option<String>,
    /// Value given the smallest size, when fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    /// Value given the largest size, when fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    /// How sizes vary with values, as written: `quantsize`, `rangesize` or `centersize`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Whether the setting is for the width of bars rather than the size of marks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bar_width: bool,
}

/// The format of a field's values where marks show them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ValueFormat {
    /// The column instance.
    pub instance: NodeId,
    /// The format, as Tableau writes it.
    pub format: String,
}

/// The order of the members of a discrete field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemberOrder {
    /// The field.
    pub field: FieldUse,
    /// The order.
    pub order: Ordering,
    /// Who sets it.
    pub source: OrderSource,
}

/// An order of members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum Ordering {
    /// The order the data source returns (for most sources, ascending by value), or its reverse.
    DataSource {
        /// Direction; absent for ascending.
        #[serde(default, skip_serializing_if = "Direction::is_ascending")]
        direction: Direction,
    },
    /// Alphabetical (by value).
    Alphabetic {
        /// Direction.
        direction: Direction,
    },
    /// An explicit list; members not listed follow in data source order.
    Manual {
        /// Direction the list is read in.
        direction: Direction,
        /// Members as Tableau writes literals.
        members: Vec<String>,
    },
    /// By the aggregate of another field.
    ByField {
        /// Direction.
        direction: Direction,
        /// The field sorted by.
        using: FieldUse,
        /// Whether the order applies within each member of the enclosing headers (nested)
        /// rather than over the whole view.
        nested: bool,
        /// Set from the toolbar on a shelf (`shelf-sort-v2`) rather than in the sort dialog
        /// (`computed-sort`). The two order members with equal values differently.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        toolbar: bool,
    },
}

/// A sort direction.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    /// Low to high.
    #[default]
    Ascending,
    /// High to low.
    Descending,
}

impl Direction {
    /// Whether this is low to high.
    #[must_use]
    pub fn is_ascending(&self) -> bool {
        *self == Self::Ascending
    }
}

/// Who sets a member order.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum OrderSource {
    /// A sort on the worksheet.
    Worksheet,
    /// The field's default sort on its data source.
    DataSource,
    /// Nothing: Tableau's default applies.
    Default,
}

/// A reference line or band.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceLinePlan {
    /// The source IR node.
    pub id: NodeId,
    /// The layer whose marks card defines it.
    pub layer: u32,
    /// The axis it is drawn across; absent when the workbook does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<FieldUse>,
    /// The value it marks.
    pub value: ReferenceValue,
    /// Over which marks the value is computed.
    pub scope: ReferenceScope,
    /// Present when this line is one edge of a band; names the other edge's source node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub band_with: Option<NodeId>,
    /// How the line is labelled, as written (`automatic`, `value`, `none`, `custom`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The custom tooltip text, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    /// What the tooltip shows, as written (`automatic`, `none`, `custom`, …); absent: Tableau's
    /// default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip_type: Option<String>,
    /// The line's own format (the worksheet's `refline` style rules: those without an id, then
    /// those with this line's id).
    #[serde(default, skip_serializing_if = "ReferenceStyle::is_empty")]
    pub style: ReferenceStyle,
    /// The format of the band this line is an edge of (`refband` style rules with this line's
    /// id); empty for a line, and for the band edge whose id the workbook does not use.
    #[serde(default, skip_serializing_if = "ReferenceStyle::is_empty")]
    pub band_style: ReferenceStyle,
}

/// The format of a reference line or band, each value as written; absent when the workbook does
/// not set it (Tableau's default applies).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceStyle {
    /// Line color (`stroke-color`), `#rrggbb` or `#rrggbbaa`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_color: Option<String>,
    /// Line width (`stroke-size`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_size: Option<String>,
    /// Line pattern (`line-pattern-only`): `solid`, `dashed`, `dotted`, …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// Whether the line is drawn (`line-visibility`: `on` or `off`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_visible: Option<bool>,
    /// Band fill (`fill-color`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// Fill above a line (`fill-above`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_above: Option<String>,
    /// Fill below a line (`fill-below`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_below: Option<String>,
    /// Other attributes of the rule, by name, as written (label font, text format, …).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub other: BTreeMap<String, String>,
}

impl ReferenceStyle {
    /// Nothing is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// The value a reference line marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ReferenceValue {
    /// A constant, as written.
    Constant {
        /// The value.
        value: String,
    },
    /// A parameter's current value.
    Parameter {
        /// The parameter.
        field: FieldUse,
    },
    /// An aggregate of a field over the scope.
    Aggregate {
        /// The aggregate.
        function: ReferenceAggregate,
        /// The field aggregated.
        field: FieldUse,
    },
}

/// The aggregate of a reference line.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ReferenceAggregate {
    /// Average.
    Average,
    /// Median.
    Median,
    /// Minimum.
    Min,
    /// Maximum.
    Max,
    /// Sum.
    Sum,
    /// Total: the aggregate of the measure over the scope.
    Total,
}

/// The scope of a reference line.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ReferenceScope {
    /// The whole table.
    Table,
    /// Each pane.
    Pane,
    /// Each cell.
    Cell,
}

/// A plan compared with Tableau's own report of the rendered views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// Per planned worksheet, sorted by id.
    pub worksheets: Vec<WorksheetComparison>,
    /// Totals.
    pub summary: ComparisonSummary,
}

/// One worksheet's plan compared with the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetComparison {
    /// The worksheet.
    pub worksheet: NodeId,
    /// Whether a report is available.
    pub report: ReportStatus,
    /// Every difference; empty when the plan agrees (or no report is available).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disagreements: Vec<Disagreement>,
}

/// Whether Tableau's report of a worksheet is available.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ReportStatus {
    /// Captured.
    Available,
    /// The capture tried and failed.
    Failed,
    /// The capture did not visit the worksheet.
    Absent,
}

/// A difference between the plan and Tableau's report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Disagreement {
    /// What differs.
    pub kind: DisagreementKind,
    /// The layer (marks card), when the difference is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// The channel, when the difference is on one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// What Tableau reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<String>,
    /// What the plan says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned: Option<String>,
}

/// The kind of a [`Disagreement`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DisagreementKind {
    /// The number of marks cards.
    LayerCount,
    /// The mark type of a marks card.
    MarkType,
    /// A channel holds a different field.
    ChannelField,
    /// Tableau reports a channel binding the plan lacks.
    MissingChannel,
    /// The plan has a channel binding Tableau does not report.
    ExtraChannel,
    /// The fields on rows.
    RowFields,
    /// The fields on columns.
    ColumnFields,
    /// A field is discrete in one and continuous in the other.
    Continuity,
}

/// Totals of a [`Comparison`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonSummary {
    /// Worksheets planned.
    pub planned: u32,
    /// Of those, with a report.
    pub with_report: u32,
    /// Of those, agreeing in everything compared.
    pub agreeing: u32,
    /// Disagreements by kind, sorted by kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disagreements: Vec<KindCount>,
    /// How well the inference rule predicts Tableau's automatic mark types.
    pub inference: InferenceAccuracy,
}

/// A count of disagreements of one kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KindCount {
    /// The kind.
    pub kind: DisagreementKind,
    /// How many.
    pub count: u32,
}

/// The inference rule measured against Tableau: over marks cards whose mark type the workbook
/// leaves automatic and for which Tableau reports the resolved type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InferenceAccuracy {
    /// Automatic marks cards with a reported type.
    pub cards: u32,
    /// Of those, where the rule gives the reported type.
    pub agreeing: u32,
    /// The misses, by inferred and reported type, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub misses: Vec<InferenceMiss>,
}

/// Automatic marks cards for which the rule gives one type and Tableau reports another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InferenceMiss {
    /// What the rule gives.
    pub inferred: MarkType,
    /// What Tableau reports, as it names it.
    pub reported: String,
    /// How many cards.
    pub count: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_serialization() {
        for mark in [MarkType::Bar, MarkType::FilledMap, MarkType::Gantt] {
            assert_eq!(
                serde_json::to_value(mark).ok(),
                Some(serde_json::Value::String(mark.as_str().to_owned()))
            );
        }
        for channel in [Channel::Color, Channel::Detail, Channel::Angle] {
            assert_eq!(
                serde_json::to_value(channel).ok(),
                Some(serde_json::Value::String(channel.as_str().to_owned()))
            );
        }
    }
}
