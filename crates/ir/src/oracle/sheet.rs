//! Sheets and worksheets as captured: data, Tableau's visual specification and layout.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DataValue, Failure, SheetType};

/// One sheet as visited in a scenario: a published dashboard or worksheet, or the sheet shown by
/// one story point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetCapture {
    /// Sheet name. For a story point, the name of the sheet the point shows.
    pub name: String,
    /// Sheet type. For a story point, the type of the sheet the point shows.
    pub sheet_type: SheetType,
    /// The view this sheet was read from, when it is not the published view: in a
    /// whole-workbook capture, the address of a listed sheet ([`super::ListedSheet::url`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// The story point this sheet was captured through, when the published sheet is a story.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story_point: Option<StoryPointRef>,
    /// Why the sheet could not be visited at all. When present, `worksheets` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// Dashboard size settings. Absent for a worksheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<SheetSize>,
    /// Dashboard zones, in Tableau's order. Empty for a worksheet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<DashboardObject>,
    /// The worksheets of the sheet, in Tableau's order (the sheet itself for a worksheet).
    #[serde(default)]
    pub worksheets: Vec<WorksheetCapture>,
    /// Durations; volatile.
    pub timings: SheetTimings,
}

/// A story point through which a sheet was captured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoryPointRef {
    /// Name of the published story.
    pub story: String,
    /// Zero-based index of the story point.
    pub index: u32,
    /// Caption of the story point (often empty).
    pub caption: String,
}

/// Dashboard size settings, as Tableau reports them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetSize {
    /// Tableau's sizing behaviour, verbatim: `exactly`, `range`, `atleast`, `atmost` or
    /// `automatic`.
    pub behavior: String,
    /// Minimum size, when the behaviour has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_size: Option<Size>,
    /// Maximum size, when the behaviour has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size: Option<Size>,
}

/// A width and a height in pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Size {
    /// Width in pixels.
    pub width: i64,
    /// Height in pixels.
    pub height: i64,
}

/// A position in pixels, from the dashboard's top-left corner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    /// Horizontal offset in pixels.
    pub x: i64,
    /// Vertical offset in pixels.
    pub y: i64,
}

/// One dashboard zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardObject {
    /// Tableau's zone id.
    pub id: i64,
    /// Tableau's object type, verbatim (for example `worksheet`, `quick-filter`, `legend`,
    /// `parameter-control`, `text`, `image`, `blank`).
    pub object_type: String,
    /// Zone name (often empty).
    pub name: String,
    /// Top-left corner, in pixels, as laid out at the capture's viewport.
    pub position: Position,
    /// Size in pixels.
    pub size: Size,
    /// Whether the zone floats.
    pub floating: bool,
    /// Whether the zone is visible.
    pub visible: bool,
    /// The worksheet the zone shows, for worksheet zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
}

/// Durations of a sheet visit, in milliseconds; volatile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetTimings {
    /// How long Tableau took to activate the sheet or story point. Absent when the sheet was
    /// already active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activate_ms: Option<u64>,
}

/// One worksheet: its summary data and Tableau's description of what it drew.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetCapture {
    /// Worksheet name.
    pub name: String,
    /// The summary data, or why it could not be read. A worksheet whose data is not
    /// [`DataCapture::Captured`] has no data: it must never be treated as an empty table.
    pub data: DataCapture,
    /// Tableau's visual specification, or why it could not be read. Absent when not requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_specification: Option<VisualSpecCapture>,
    /// Fields the summary data leaves Null on every row of one marks layer although they are
    /// on the marks card for all layers and filled on another layer's rows (see
    /// [`LayerNullField`]). Empty when there are none, or when the data or the visual
    /// specification was not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layer_null_fields: Vec<LayerNullField>,
    /// Durations; volatile.
    pub timings: WorksheetTimings,
}

/// A field of a worksheet with several marks layers (measures on a dual or shared axis) that
/// the summary data leaves Null on every row of one layer, although the field is encoded on the
/// marks card for all layers and is filled on another layer's rows.
///
/// Observed on Tableau Public by hovering such marks: the hovered mark's values carry the field
/// with the value the other layer's rows hold for the same mark (the same week, say), and
/// Tableau's tooltip prints it. The Null is then the summary data's, not what a viewer sees: an
/// app that shows the value agrees with Tableau's tooltip, not with this column of the data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerNullField {
    /// The summary data column's field caption, for example `MAX(Order Date)`.
    pub field_name: String,
    /// The column's field identifier, when Tableau reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_id: Option<String>,
    /// The marks layer whose rows hold Null, in the order of the measures on the shelf.
    pub layer: u32,
    /// The identifier of that layer's measure, as the `Measure Names` column names it.
    pub layer_measure: String,
    /// The number of that layer's rows (all Null in this column).
    pub rows: u64,
}

/// The summary data of a worksheet, or the reason it could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DataCapture {
    /// Read completely (up to the requested row cap, see [`SummaryData::row_limit`]).
    Captured(SummaryData),
    /// Not read.
    Failed(Failure),
}

impl DataCapture {
    /// The data, when captured.
    #[must_use]
    pub const fn captured(&self) -> Option<&SummaryData> {
        match self {
            Self::Captured(data) => Some(data),
            Self::Failed(_) => None,
        }
    }

    /// The failure, when not captured.
    #[must_use]
    pub const fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Captured(_) => None,
            Self::Failed(failure) => Some(failure),
        }
    }
}

/// A worksheet's summary data: one row per mark tuple, read with every page, ignoring the
/// selection, with native and formatted values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SummaryData {
    /// The columns, in Tableau's order. Never empty: a result without columns is a failure.
    pub columns: Vec<Column>,
    /// Number of rows Tableau reports for the worksheet.
    pub row_count: u64,
    /// The rows; each has one value per column, in column order. Equal in number to
    /// `rowCount` unless `rowLimit` is present.
    pub rows: Vec<Vec<DataValue>>,
    /// The row cap the capture was asked to apply (for debugging). When present, `rows` may
    /// hold fewer rows than `rowCount`, and the data must not be used by gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_limit: Option<u64>,
}

impl SummaryData {
    /// Whether `rows` holds fewer rows than Tableau reported.
    #[must_use]
    pub fn is_truncated(&self) -> bool {
        (self.rows.len() as u64) < self.row_count
    }
}

/// A summary data column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    /// Field caption as Tableau shows it, for example `SUM(Sales)`.
    pub field_name: String,
    /// Tableau's field identifier: the workbook's column-instance name, an exact join key into
    /// the workbook XML. Absent when Tableau does not report one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_id: Option<String>,
    /// Tableau's data type, verbatim: `string`, `int`, `float`, `bool`, `date`, `date-time` or
    /// `spatial`.
    pub data_type: String,
}

/// Tableau's visual specification of a worksheet, or the reason it could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum VisualSpecCapture {
    /// Read.
    Captured(VisualSpecification),
    /// Not read.
    Failed(Failure),
}

impl VisualSpecCapture {
    /// The specification, when captured.
    #[must_use]
    pub const fn captured(&self) -> Option<&VisualSpecification> {
        match self {
            Self::Captured(spec) => Some(spec),
            Self::Failed(_) => None,
        }
    }

    /// The failure, when not captured.
    #[must_use]
    pub const fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Captured(_) => None,
            Self::Failed(failure) => Some(failure),
        }
    }
}

/// What Tableau drew on a worksheet: the shelves and, per pane, the resolved mark type and the
/// field on each channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VisualSpecification {
    /// Fields on the rows shelf, in order.
    pub row_fields: Vec<SpecField>,
    /// Fields on the columns shelf, in order.
    pub column_fields: Vec<SpecField>,
    /// Index into `marks` of the marks card that is active in the authoring view.
    pub active_marks_index: u32,
    /// One marks specification per pane (several for multi-pane and dual-axis sheets).
    pub marks: Vec<MarksSpecification>,
}

/// One pane's marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarksSpecification {
    /// The resolved mark type, verbatim (for example `bar`, `line`, `circle`, `text`, `pie`,
    /// `gantt-bar`, `map`): never `automatic`.
    pub primitive_type: String,
    /// The channels with a field on them, in Tableau's order.
    pub encodings: Vec<Encoding>,
}

/// A field on a marks channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Encoding {
    /// The channel, verbatim (for example `color`, `size`, `label`, `detail`, `tooltip`,
    /// `shape`, `geometry`).
    pub channel: String,
    /// The field on the channel. Absent when Tableau reports a channel without a field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<SpecField>,
}

/// A field as used on a shelf or a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpecField {
    /// Field caption, including the aggregation, for example `SUM(Sales)`.
    pub name: String,
    /// Tableau's field identifier (column-instance name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_id: Option<String>,
    /// Aggregation, verbatim (for example `sum`, `count`, `user`, `none`, `year`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregation: Option<String>,
    /// `dimension` or `measure`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// `discrete` or `continuous`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_type: Option<String>,
    /// Data type, verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_type: Option<String>,
    /// Whether the field is a calculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calculated: Option<bool>,
    /// The number format, when Tableau provides one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number_format: Option<NumberFormat>,
}

/// A number format as Tableau describes it. Every field is optional because Tableau reports
/// only what applies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NumberFormat {
    /// Format kind, verbatim (for example `auto-format`, `number`, `currency`, `percentage`,
    /// `scientific`, `custom`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_type: Option<String>,
    /// Locale, for example `en-us`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Number of decimal places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<i64>,
    /// Decimal separator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimal_character: Option<String>,
    /// Whether thousands separators are shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_separators: Option<bool>,
    /// Thousands separator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separator_character: Option<String>,
    /// Prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// Suffix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    /// Display units, verbatim (for example `units-none`, `units-thousands`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    /// Negative number style, verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative_format: Option<String>,
    /// Custom format string, when the kind is custom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_format_string: Option<String>,
}

/// Durations of a worksheet read, in milliseconds; volatile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetTimings {
    /// Time to read the summary data (or to fail).
    pub read_ms: u64,
    /// Time to read the visual specification, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_spec_ms: Option<u64>,
}
