use std::fmt;

use rfm_ir::gates::{
    ReportVisualReason as Reason,
    temporal::{DateTimeParts, parse_date, parse_date_time},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{CaptureIssue, Error};

mod check;
mod wire;
use wire::{canonical, decode, digest, hash, read};

pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_ROWS: usize = 20_000;
pub(super) const MAX_COLUMNS: usize = 64;
pub(super) const MAX_TEXT: usize = 65_536;

/// A completed Power BI page-result capture. Its contents are sensitive.
///
/// ```compile_fail
/// # use rfm_powerbi::comparison::Capture;
/// let _ = serde_json::from_str::<Capture>("{}");
/// ```
#[derive(Debug)]
pub struct Capture {
    pub(super) report: ReportIdentity,
    pub(super) model: ModelIdentity,
    pub(super) id_form: IdForm,
    captured_at: String,
    pages: Vec<Page>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CaptureRecord {
    #[serde(rename = "version")]
    _version: u8,
    #[serde(rename = "source")]
    _source: String,
    report: ReportIdentity,
    model: ModelIdentity,
    id_form: IdForm,
    captured_at: String,
    adapter: Adapter,
    pages: Vec<PageRecord>,
    #[serde(rename = "completed")]
    _completed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum IdForm {
    Live,
    FixtureAlias,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReportIdentity {
    pub id: String,
    pub revision: String,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ModelIdentity {
    pub id: String,
    pub revision: String,
    pub data_epoch: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Adapter {
    version: String,
    decoder: String,
}

/// A captured saved opening state and the complete SDK visual inventory.
#[derive(Debug)]
pub struct Page {
    pub(super) page_id: String,
    pub(super) state_key: String,
    state: State,
    visuals: Vec<Visual>,
    unsupported_state_part: Option<&'static str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PageRecord {
    page_id: String,
    state_key: String,
    state: State,
    sdk_visual_count: usize,
    visuals: Vec<VisualRecord>,
}

/// The saved-state values and their claimed basis. Only a parsed, supported page certifies them.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct State {
    /// Opening mode.
    pub mode: Part<String>,
    /// Conjoined, scoped predicates.
    pub filters: Part<Vec<Filter>>,
    /// Slicer selections; only an observed empty list is currently supported.
    pub slicers: Part<Vec<Value>>,
    /// CSS viewport width and height in pixels.
    pub viewport: Part<[u32; 2]>,
    /// Language tag.
    pub locale: Part<String>,
    /// Ordered engine sort keys by visual.
    pub sort: Part<Vec<VisualSort>>,
    /// Drill state; only an empty list is currently supported.
    pub drill: Part<Vec<Value>>,
    /// Opaque tag for effective filters and roles.
    pub security_context: Part<String>,
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("State")
            .field("filters", &self.filters.value.len())
            .field("slicers", &self.slicers.value.len())
            .field("sorts", &self.sort.value.len())
            .finish_non_exhaustive()
    }
}

/// One state part and its provenance.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part<T> {
    /// Whether this value was observed or obtained from the definition.
    pub basis: Basis,
    /// State value included in the key.
    pub value: T,
}

/// Source of a state value. The basis is not part of the state key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Basis {
    /// Observed on the page.
    Observed,
    /// Read from the saved definition.
    FromDefinition,
}

/// A state predicate as recorded, not independently attested against a project.
#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Filter {
    /// Report, page or visual scope.
    pub scope: String,
    /// The technical ID of the owner at that scope.
    pub owner_id: String,
    /// Semantic grouping projection identifying the filtered model field.
    pub field_id: String,
    /// Native type name as written in the record.
    #[serde(rename = "type")]
    pub ty: String,
    /// Predicate operation. Only `in` is certified.
    pub op: String,
    /// Typed member set in the wire's native encoding.
    pub values: Vec<Value>,
}

impl fmt::Debug for Filter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Filter")
            .field("members", &self.values.len())
            .finish_non_exhaustive()
    }
}

/// Sort for one technical visual ID, in precedence order.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VisualSort {
    /// Technical visual ID.
    pub visual_id: String,
    /// Sort keys in precedence order.
    pub keys: Vec<SortKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// A key in an ordered list of engine sort keys.
pub struct SortKey {
    /// The semantic projection to sort by.
    pub column_id: String,
    /// Sort direction as recorded by the engine.
    pub direction: Direction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
/// Direction of a certified engine sort key.
pub enum Direction {
    /// Ascending.
    Asc,
    /// Descending.
    Desc,
}

/// One SDK visual and the status of its reference result.
pub struct Visual {
    pub(super) record: VisualRecord,
    pub(super) state_certified: bool,
}

impl fmt::Debug for Visual {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Visual")
            .field("status", &self.record.status)
            .field("columns", &self.record.columns.len())
            .field("rows", &self.record.rows.len())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct VisualRecord {
    pub(super) sdk_visual_id: String,
    pub(super) kind: String,
    pub(super) status: Status,
    #[serde(deserialize_with = "nullable")]
    pub(super) reason: Option<Reason>,
    pub(super) columns: Vec<Column>,
    grain_keys: Vec<String>,
    pub(super) rows: Vec<Row>,
    #[serde(deserialize_with = "nullable")]
    pub(super) window: Option<Window>,
    provenance: Provenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Status {
    Comparable,
    UnknownShape,
    Windowed,
    NoData,
    Failed,
}

/// A semantic column in a capture or caller-supplied native table.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    /// Semantic projection ID, including any grouping aggregate.
    pub id: String,
    /// Native column type.
    #[serde(rename = "type", default = "unread", deserialize_with = "column_type")]
    pub ty: NativeType,
    /// Whether this column is a group or a measure.
    pub role: ColumnRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
/// How a projected column participates in alignment.
pub enum ColumnRole {
    /// Group key, compared exactly.
    Key,
    /// Measure at the displayed grain.
    Measure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
/// The wire's native cell type; there is no generic string coercion.
pub enum NativeType {
    /// Boolean.
    Bool,
    /// Text without normalization.
    Text,
    /// Signed 64-bit integer.
    I64,
    /// Signed scale-four integer units.
    Decimal4,
    /// Finite binary64 value.
    F64,
    /// Calendar date.
    Date,
    /// Wall-clock milliseconds.
    DateTime,
    /// Native type the reader cannot interpret.
    #[serde(other)]
    Unread,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Row {
    pub role: RowRole,
    #[serde(deserialize_with = "nullable")]
    pub level: Option<Vec<String>>,
    pub cells: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
/// The declared row band at displayed grain.
pub enum RowRole {
    /// A detail row.
    Detail,
    /// A subtotal with explicit retained keys.
    Subtotal,
    /// A grand total with no retained keys.
    GrandTotal,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Window {
    pub mode: WindowMode,
    #[serde(deserialize_with = "nullable")]
    pub offset: Option<usize>,
    #[serde(deserialize_with = "nullable")]
    shown_detail_rows: Option<usize>,
    #[serde(deserialize_with = "nullable")]
    pub total_detail_rows: Option<usize>,
    #[serde(deserialize_with = "nullable")]
    pub sort: Option<Vec<SortKey>>,
    #[serde(deserialize_with = "nullable")]
    requested: Option<Requested>,
    #[serde(deserialize_with = "nullable")]
    basis: Option<WindowBasis>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum WindowMode {
    Complete,
    Prefix,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WindowBasis {
    EngineMark,
    NoReduction,
    BelowCount,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Requested {
    kind: String,
    #[serde(deserialize_with = "nullable")]
    count: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Provenance {
    channel: Channel,
    binding: Owner,
    #[serde(deserialize_with = "nullable")]
    observed_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Channel {
    PageResult,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Owner {
    ExactOwner,
    None,
}

fn nullable<'de, D, T>(de: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(de)
}

fn unread() -> NativeType {
    NativeType::Unread
}

fn column_type<'de, D: serde::Deserializer<'de>>(de: D) -> Result<NativeType, D::Error> {
    match Option::<String>::deserialize(de)? {
        Some(name) => NativeType::deserialize(serde::de::value::StringDeserializer::new(name)),
        None => Ok(NativeType::Unread),
    }
}

fn real_cell(text: &str) -> Option<f64> {
    let value = text.parse::<f64>().ok()?;
    if value == 0.0 {
        return (text == "0").then_some(0.0);
    }
    (value.is_finite() && text == value.to_string()).then_some(value)
}

pub(super) fn wall_clock(text: &str) -> Option<DateTimeParts> {
    if text.ends_with('Z')
        || text.as_bytes().get(10) != Some(&b'T')
        || !matches!(text.len(), 19 | 23)
    {
        return None;
    }
    parse_date_time(text)
}

pub(super) fn native_cell(ty: NativeType, value: &Value) -> Option<rfm_ir::gates::Cell> {
    use rfm_ir::gates::Cell;
    if ty == NativeType::Unread {
        return None;
    }
    if value.is_null() {
        return Some(Cell::Null);
    }
    match ty {
        NativeType::Bool => value.as_bool().map(Cell::Boolean),
        NativeType::Text => value
            .as_str()
            .filter(|s| s.len() <= MAX_TEXT)
            .map(|s| Cell::Text(s.to_owned())),
        NativeType::I64 | NativeType::Decimal4 => {
            let text = value.as_str()?;
            let integer = text.parse::<i64>().ok()?;
            (integer.to_string() == text).then_some(Cell::Integer(integer))
        }
        NativeType::F64 => real_cell(value.as_str()?).map(Cell::Real),
        NativeType::Date => {
            let s = value.as_str()?;
            parse_date(s).map(|_| Cell::Date { date: s.to_owned() })
        }
        NativeType::DateTime => {
            let s = value.as_str()?;
            (!s.ends_with(".000") && wall_clock(s).is_some()).then(|| Cell::DateTime {
                date_time: s.to_owned(),
            })
        }
        NativeType::Unread => None,
    }
}
