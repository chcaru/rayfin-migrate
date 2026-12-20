//! Decoding of the page script's results into the capture types.
//!
//! The page script (`assets/oracle.js`) returns plain JSON. Everything here is defensive: the
//! payload comes from a third-party page, so an unexpected shape becomes a typed error or a
//! recorded failure, never a panic.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::oracle::{
    AllowableValues, Column, DashboardObject, DataCapture, DataValue, DomainCapture,
    EffectiveState, Encoding, Failure, FailureReason, FilterCapture, FilterDomains, FilterState,
    MarksSpecification, NativeValue, NonFinite, NumberFormat, Parameter, ParameterValue, Position,
    PublishedSheet, RelativeDateState, SelectionState, SelectionTable, SheetSize, SheetType, Size,
    SpecField, SummaryData, VisualSpecification, WorksheetFilters,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The envelope every page script function returns.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Envelope {
    ok: bool,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    ms: f64,
}

/// A page script result: the value and the time it took, or a failure.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    /// The function succeeded.
    Ok {
        /// Its value.
        value: Value,
        /// Its duration in milliseconds.
        ms: u64,
    },
    /// The function failed.
    Failed(Failure),
}

impl Envelope {
    pub(crate) fn into_outcome(self) -> Outcome {
        if self.ok {
            return Outcome::Ok {
                value: self.value,
                ms: millis(self.ms),
            };
        }
        let code = self.code.unwrap_or_default();
        let reason = reason_from_code(&code);
        Outcome::Failed(Failure::new(
            reason,
            self.message
                .unwrap_or_else(|| format!("{code} (no message)")),
        ))
    }
}

/// Maps a page script failure code to a reason; Tableau's own errors are API errors.
pub(crate) fn reason_from_code(code: &str) -> FailureReason {
    serde_json::from_value(Value::String(code.to_owned())).unwrap_or(FailureReason::ApiError)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a clamped, rounded, non-negative duration"
)]
fn millis(ms: f64) -> u64 {
    if ms.is_finite() && ms > 0.0 {
        ms.round().min(u64::MAX as f64) as u64
    } else {
        0
    }
}

/// Deserializes a page script value.
pub(crate) fn decode<T: DeserializeOwned>(function: &str, value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| format!("{function}: {error}"))
}

/// Things worth a diagnostic, collected while decoding.
#[derive(Debug, Default)]
pub(crate) struct Findings {
    /// Number format keys Tableau reported that the capture format does not know.
    pub(crate) unknown_format_keys: BTreeSet<String>,
    /// Parameter allowable-value types the capture format does not know.
    pub(crate) unknown_allowable_types: BTreeSet<String>,
    /// Worksheets with fields the summary data leaves Null on one marks layer, each with
    /// `field (layer n)` descriptions.
    pub(crate) layer_null_fields: BTreeMap<String, BTreeSet<String>>,
}

// ---- values ------------------------------------------------------------------------------------

/// Decodes a `[native, formatted]` pair.
pub(crate) fn cell(value: &Value) -> Result<DataValue, String> {
    let Some([native, formatted]) = value
        .as_array()
        .map(Vec::as_slice)
        .and_then(|pair| <&[Value; 2]>::try_from(pair).ok())
    else {
        return Err(format!("expected a [native, formatted] pair, got {value}"));
    };
    let formatted = formatted
        .as_str()
        .ok_or_else(|| format!("formatted value is not a string: {formatted}"))?;
    Ok(DataValue::new(native_value(native)?, formatted))
}

fn native_value(value: &Value) -> Result<NativeValue, String> {
    Ok(match value {
        Value::Null => NativeValue::Null,
        Value::Bool(b) => NativeValue::Boolean(*b),
        Value::Number(n) => NativeValue::Number(n.clone()),
        Value::String(s) => NativeValue::String(s.clone()),
        Value::Object(map) if map.len() == 1 => {
            let (key, inner) = map.iter().next().ok_or("empty object")?;
            let text = inner.as_str();
            match (key.as_str(), text) {
                ("date", Some(date)) => NativeValue::Date {
                    date: date.to_owned(),
                },
                ("dateTime", Some(date_time)) => NativeValue::DateTime {
                    date_time: date_time.to_owned(),
                },
                ("nonFinite", Some("NaN")) => NativeValue::NonFinite {
                    non_finite: NonFinite::NaN,
                },
                ("nonFinite", Some("Infinity")) => NativeValue::NonFinite {
                    non_finite: NonFinite::Infinity,
                },
                ("nonFinite", Some("-Infinity")) => NativeValue::NonFinite {
                    non_finite: NonFinite::NegativeInfinity,
                },
                ("invalid", Some(why)) => return Err(why.to_owned()),
                _ => return Err(format!("unrecognised value {value}")),
            }
        }
        other => return Err(format!("unrecognised value {other}")),
    })
}

fn cells(values: &[Value]) -> Result<Vec<DataValue>, String> {
    values.iter().map(cell).collect()
}

fn optional_cell(value: Option<&Value>) -> Result<Option<DataValue>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => cell(value).map(Some),
    }
}

// ---- describe ----------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireDescription {
    pub(crate) workbook: String,
    pub(crate) active_sheet: String,
    pub(crate) published: Vec<WirePublished>,
    pub(crate) parameters: Vec<WireParameter>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePublished {
    name: String,
    sheet_type: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireParameter {
    name: String,
    #[serde(default)]
    id: Option<String>,
    data_type: String,
    current: Value,
    allowable: WireAllowable,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireAllowable {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    values: Vec<Value>,
    #[serde(default)]
    min: Option<Value>,
    #[serde(default)]
    max: Option<Value>,
    #[serde(default)]
    step_size: Option<serde_json::Number>,
    #[serde(default)]
    date_step_period: Option<String>,
}

pub(crate) fn sheet_type(text: &str) -> Result<SheetType, String> {
    match text {
        "dashboard" => Ok(SheetType::Dashboard),
        "worksheet" => Ok(SheetType::Worksheet),
        "story" => Ok(SheetType::Story),
        other => Err(format!("unknown sheet type `{other}`")),
    }
}

pub(crate) fn published(sheets: Vec<WirePublished>) -> Result<Vec<PublishedSheet>, String> {
    sheets
        .into_iter()
        .map(|sheet| {
            Ok(PublishedSheet {
                sheet_type: sheet_type(&sheet.sheet_type)?,
                name: sheet.name,
                url: sheet.url.filter(|url| !url.is_empty()),
                hidden: sheet.hidden,
            })
        })
        .collect()
}

/// Decodes parameters, sorted by name (Tableau's order is not stable between calls).
pub(crate) fn parameters(
    wire: Vec<WireParameter>,
    findings: &mut Findings,
) -> Result<Vec<Parameter>, String> {
    let mut out = wire
        .into_iter()
        .map(|p| {
            let context = |e: String| format!("parameter `{}`: {e}", p.name);
            let allowable = match p.allowable.kind.as_deref() {
                Some("list") => AllowableValues::List {
                    values: cells(&p.allowable.values).map_err(context)?,
                },
                Some("range") => AllowableValues::Range {
                    min: non_null(optional_cell(p.allowable.min.as_ref()).map_err(context)?),
                    max: non_null(optional_cell(p.allowable.max.as_ref()).map_err(context)?),
                    step_size: p.allowable.step_size.clone(),
                    date_step_period: p.allowable.date_step_period.clone(),
                },
                Some("all") => AllowableValues::All,
                other => {
                    findings
                        .unknown_allowable_types
                        .insert(other.unwrap_or("(missing)").to_owned());
                    AllowableValues::All
                }
            };
            Ok(Parameter {
                current: cell(&p.current).map_err(context)?,
                name: p.name,
                id: p.id.filter(|id| !id.is_empty()),
                data_type: p.data_type,
                allowable,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn non_null(value: Option<DataValue>) -> Option<DataValue> {
    value.filter(|value| !value.value.is_null())
}

// ---- layout ------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireLayout {
    #[serde(default)]
    pub(crate) story: Option<WireStory>,
    #[serde(default)]
    pub(crate) sheet: Option<WireSheet>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireStory {
    pub(crate) name: String,
    pub(crate) points: Vec<WireStoryPoint>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireStoryPoint {
    pub(crate) index: u32,
    #[serde(default)]
    pub(crate) caption: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireSheet {
    pub(crate) name: String,
    pub(crate) sheet_type: String,
    #[serde(default)]
    size: Option<WireSize>,
    #[serde(default)]
    objects: Vec<WireObject>,
    pub(crate) worksheets: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSize {
    behavior: String,
    #[serde(default)]
    min_size: Option<Size>,
    #[serde(default)]
    max_size: Option<Size>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireObject {
    id: i64,
    object_type: String,
    #[serde(default)]
    name: String,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    floating: bool,
    visible: bool,
    #[serde(default)]
    worksheet: Option<String>,
}

impl WireSheet {
    /// The size settings and zones of the sheet.
    pub(crate) fn layout(&self) -> (Option<SheetSize>, Vec<DashboardObject>) {
        let size = self.size.as_ref().map(|size| SheetSize {
            behavior: size.behavior.clone(),
            min_size: size.min_size,
            max_size: size.max_size,
        });
        let objects = self
            .objects
            .iter()
            .map(|o| DashboardObject {
                id: o.id,
                object_type: o.object_type.clone(),
                name: o.name.clone(),
                position: Position { x: o.x, y: o.y },
                size: Size {
                    width: o.width,
                    height: o.height,
                },
                floating: o.floating,
                visible: o.visible,
                worksheet: o.worksheet.clone(),
            })
            .collect();
        (size, objects)
    }
}

// ---- worksheet data ----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireColumn {
    field_name: String,
    #[serde(default)]
    field_id: Option<String>,
    #[serde(default)]
    data_type: Option<String>,
}

impl From<WireColumn> for Column {
    fn from(column: WireColumn) -> Self {
        Self {
            field_name: column.field_name,
            field_id: column.field_id.filter(|id| !id.is_empty()),
            data_type: column.data_type.unwrap_or_default(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireData {
    columns: Vec<WireColumn>,
    row_count: u64,
    rows: Vec<Vec<Value>>,
    /// Tableau's reader counted no rows and no pages, and Tableau named no column: a view
    /// without marks.
    #[serde(default)]
    no_marks: bool,
}

/// Decodes a `readWorksheet` result. Fails closed: no columns, a ragged row, an undecodable
/// cell or a row count that does not add up is a failure, not data. The one result without
/// columns that is data is a view without marks, which the harness marks only when Tableau's
/// reader counts no rows and no pages: it is captured with no columns and no rows.
pub(crate) fn worksheet_data(value: Value, row_limit: Option<u64>) -> DataCapture {
    let wire: WireData = match decode("readWorksheet", value) {
        Ok(wire) => wire,
        Err(message) => return invalid(message),
    };
    if wire.columns.is_empty() && wire.no_marks && wire.row_count == 0 && wire.rows.is_empty() {
        return DataCapture::Captured(SummaryData {
            columns: Vec::new(),
            row_count: 0,
            rows: Vec::new(),
            row_limit,
        });
    }
    if wire.columns.is_empty() {
        return DataCapture::Failed(Failure::new(
            FailureReason::NoColumns,
            "Tableau returned no columns",
        ));
    }
    let width = wire.columns.len();
    let mut rows = Vec::with_capacity(wire.rows.len());
    for (index, row) in wire.rows.iter().enumerate() {
        if row.len() != width {
            return invalid(format!(
                "row {index} has {} values for {width} columns",
                row.len()
            ));
        }
        match cells(row) {
            Ok(values) => rows.push(values),
            Err(message) => return invalid(format!("row {index}: {message}")),
        }
    }
    let expected = row_limit.map_or(wire.row_count, |limit| limit.min(wire.row_count));
    if rows.len() as u64 != expected {
        return DataCapture::Failed(Failure::new(
            FailureReason::RowCountMismatch,
            format!(
                "read {} rows but Tableau reported {}",
                rows.len(),
                wire.row_count
            ),
        ));
    }
    DataCapture::Captured(SummaryData {
        columns: wire.columns.into_iter().map(Column::from).collect(),
        row_count: wire.row_count,
        rows,
        row_limit,
    })
}

fn invalid(message: String) -> DataCapture {
    DataCapture::Failed(Failure::new(FailureReason::InvalidResult, message))
}

// ---- visual specification ----------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSpec {
    row_fields: Vec<WireField>,
    column_fields: Vec<WireField>,
    #[serde(default)]
    active_marks_index: Option<u32>,
    marks: Vec<WireMarks>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireMarks {
    primitive_type: String,
    encodings: Vec<WireEncoding>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireEncoding {
    channel: String,
    #[serde(default)]
    field: Option<WireField>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireField {
    name: String,
    #[serde(default)]
    field_id: Option<String>,
    #[serde(default)]
    aggregation: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    column_type: Option<String>,
    #[serde(default)]
    data_type: Option<String>,
    #[serde(default)]
    calculated: Option<bool>,
    #[serde(default)]
    format: Option<WireFormat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireFormat {
    #[serde(default)]
    options: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    other_keys: Vec<String>,
}

/// Decodes a `visualSpec` result.
pub(crate) fn visual_spec(
    value: Value,
    findings: &mut Findings,
) -> Result<VisualSpecification, String> {
    let wire: WireSpec = decode("visualSpec", value)?;
    let mut field = |f: WireField| spec_field(f, findings);
    Ok(VisualSpecification {
        row_fields: wire.row_fields.into_iter().map(&mut field).collect(),
        column_fields: wire.column_fields.into_iter().map(&mut field).collect(),
        active_marks_index: wire.active_marks_index.unwrap_or_default(),
        marks: wire
            .marks
            .into_iter()
            .map(|marks| MarksSpecification {
                primitive_type: marks.primitive_type,
                encodings: marks
                    .encodings
                    .into_iter()
                    .map(|encoding| Encoding {
                        channel: encoding.channel,
                        field: encoding.field.map(&mut field),
                    })
                    .collect(),
            })
            .collect(),
    })
}

fn spec_field(f: WireField, findings: &mut Findings) -> SpecField {
    let non_empty = |s: Option<String>| s.filter(|s| !s.is_empty());
    SpecField {
        name: f.name,
        field_id: non_empty(f.field_id),
        aggregation: non_empty(f.aggregation),
        role: non_empty(f.role),
        column_type: non_empty(f.column_type),
        data_type: non_empty(f.data_type),
        calculated: f.calculated,
        number_format: f.format.and_then(|format| number_format(format, findings)),
    }
}

fn number_format(format: WireFormat, findings: &mut Findings) -> Option<NumberFormat> {
    findings.unknown_format_keys.extend(
        format
            .other_keys
            .into_iter()
            .map(|key| format!("dataFormat.{key}")),
    );
    let options = format.options?;
    let mut out = NumberFormat::default();
    for (key, value) in options {
        if value.is_null() {
            continue;
        }
        let text = || value.as_str().map(str::to_owned);
        let known = match key.as_str() {
            "formatType" => set(&mut out.format_type, text()),
            "locale" => set(&mut out.locale, text()),
            "decimals" => set(&mut out.decimals, value.as_i64()),
            "decimalCharacter" => set(&mut out.decimal_character, text()),
            "showSeparators" => set(&mut out.show_separators, value.as_bool()),
            "separatorCharacter" => set(&mut out.separator_character, text()),
            "prefix" => set(&mut out.prefix, text()),
            "suffix" => set(&mut out.suffix, text()),
            "units" => set(&mut out.units, text()),
            "negativeFormat" => set(&mut out.negative_format, text()),
            "customFormatString" => set(&mut out.custom_format_string, text()),
            _ => false,
        };
        if !known {
            findings
                .unknown_format_keys
                .insert(format!("dataFormat.defaultOptions.{key}"));
        }
    }
    (out != NumberFormat::default()).then_some(out)
}

/// Stores a value of the expected type; `false` when the type did not match.
fn set<T>(slot: &mut Option<T>, value: Option<T>) -> bool {
    let matched = value.is_some();
    *slot = value;
    matched
}

// ---- state -------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireState {
    active_sheet: String,
    #[serde(default)]
    story_point: Option<u32>,
    parameters: Vec<WireParameterValue>,
    selections: Vec<WireSelection>,
    filters: Vec<WireFilters>,
}

#[derive(Debug, Deserialize)]
struct WireParameterValue {
    name: String,
    value: Value,
}

#[derive(Debug, Deserialize)]
struct WireError {
    code: String,
    message: String,
}

impl From<WireError> for Failure {
    fn from(error: WireError) -> Self {
        Self::new(reason_from_code(&error.code), error.message)
    }
}

#[derive(Debug, Deserialize)]
struct WireSelection {
    worksheet: String,
    #[serde(default)]
    tables: Vec<WireTable>,
    #[serde(default)]
    error: Option<WireError>,
}

#[derive(Debug, Deserialize)]
struct WireTable {
    columns: Vec<WireColumn>,
    rows: Vec<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
struct WireFilters {
    worksheet: String,
    #[serde(default)]
    filters: Vec<WireFilter>,
    #[serde(default)]
    error: Option<WireError>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireFilter {
    field_name: String,
    #[serde(default)]
    field_id: Option<String>,
    filter_type: String,
    #[serde(default)]
    all_selected: Option<bool>,
    #[serde(default)]
    exclude: Option<bool>,
    #[serde(default)]
    applied_values: Option<Vec<Value>>,
    #[serde(default)]
    min: Option<Value>,
    #[serde(default)]
    max: Option<Value>,
    #[serde(default)]
    include_nulls: Option<bool>,
    #[serde(default)]
    relative_date: Option<WireRelativeDate>,
    #[serde(default)]
    domains: Option<WireDomains>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireRelativeDate {
    #[serde(default)]
    anchor_date: Option<Value>,
    period_type: String,
    range_type: String,
    #[serde(default)]
    range_n: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct WireDomains {
    database: WireDomain,
    relevant: WireDomain,
}

#[derive(Debug, Deserialize)]
struct WireDomain {
    #[serde(default)]
    values: Option<Vec<Value>>,
    #[serde(default)]
    min: Option<Value>,
    #[serde(default)]
    max: Option<Value>,
    #[serde(default)]
    error: Option<WireError>,
}

/// A domain as captured; a value that cannot be decoded fails the domain, not the state.
fn domain(wire: WireDomain) -> DomainCapture {
    if let Some(error) = wire.error {
        return DomainCapture::Failed(error.into());
    }
    let decoded = (|| {
        Ok::<_, String>(DomainCapture::Captured {
            values: wire.values.as_deref().map(cells).transpose()?,
            min: optional_cell(wire.min.as_ref())?,
            max: optional_cell(wire.max.as_ref())?,
        })
    })();
    decoded.unwrap_or_else(|message| {
        DomainCapture::Failed(Failure::new(FailureReason::InvalidResult, message))
    })
}

/// Decodes a `state` result into a deterministic order.
pub(crate) fn state(value: Value) -> Result<EffectiveState, String> {
    let wire: WireState = decode("state", value)?;
    let mut parameters = wire
        .parameters
        .into_iter()
        .map(|p| {
            Ok(ParameterValue {
                value: cell(&p.value).map_err(|e| format!("parameter `{}`: {e}", p.name))?,
                name: p.name,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    parameters.sort_by(|a, b| a.name.cmp(&b.name));

    let mut selections = Vec::new();
    for selection in wire.selections {
        selections.push(selection_state(selection));
    }
    selections.sort_by(|a, b| a.worksheet.cmp(&b.worksheet));

    Ok(EffectiveState {
        active_sheet: wire.active_sheet,
        story_point: wire.story_point,
        parameters,
        selections,
        filters: worksheet_filters(wire.filters),
        highlights: None,
    })
}

/// Decodes a `sheetFilters` result: the filters of the worksheets of a visited sheet.
pub(crate) fn sheet_filters(value: Value) -> Result<Vec<WorksheetFilters>, String> {
    #[derive(Deserialize)]
    struct Wire {
        filters: Vec<WireFilters>,
    }
    let wire: Wire = decode("sheetFilters", value)?;
    Ok(worksheet_filters(wire.filters))
}

/// Each worksheet's filters, or why they could not be read, sorted by worksheet name.
fn worksheet_filters(wire: Vec<WireFilters>) -> Vec<WorksheetFilters> {
    let mut filters = Vec::new();
    for entry in wire {
        let capture = match entry.error {
            Some(error) => FilterCapture::Failed(error.into()),
            None => match filter_states(entry.filters) {
                Ok(filters) => FilterCapture::Captured { filters },
                Err(message) => {
                    FilterCapture::Failed(Failure::new(FailureReason::InvalidResult, message))
                }
            },
        };
        filters.push(WorksheetFilters {
            worksheet: entry.worksheet,
            filters: capture,
        });
    }
    filters.sort_by(|a, b| a.worksheet.cmp(&b.worksheet));
    filters
}

/// Decodes a selection step's `tables` (the marks it selected on `worksheet`) as the state's
/// selections are decoded; a payload that cannot be decoded is the selection's failure.
pub(crate) fn step_selection(worksheet: &str, tables: Value) -> SelectionState {
    match serde_json::from_value::<Vec<WireTable>>(tables) {
        Ok(tables) => selection_state(WireSelection {
            worksheet: worksheet.to_owned(),
            tables,
            error: None,
        }),
        Err(error) => SelectionState {
            worksheet: worksheet.to_owned(),
            tables: Vec::new(),
            failure: Some(Failure::new(
                FailureReason::InvalidResult,
                format!("the selected marks: {error}"),
            )),
        },
    }
}

fn selection_state(selection: WireSelection) -> SelectionState {
    let (tables, failure) = match selection.error {
        Some(error) => (Vec::new(), Some(error.into())),
        None => match selection_tables(selection.tables) {
            Ok(tables) => (tables, None),
            Err(message) => (
                Vec::new(),
                Some(Failure::new(FailureReason::InvalidResult, message)),
            ),
        },
    };
    SelectionState {
        worksheet: selection.worksheet,
        tables,
        failure,
    }
}

fn selection_tables(tables: Vec<WireTable>) -> Result<Vec<SelectionTable>, String> {
    tables
        .into_iter()
        .map(|table| {
            Ok(SelectionTable {
                rows: table
                    .rows
                    .iter()
                    .map(|row| cells(row))
                    .collect::<Result<_, String>>()?,
                columns: table.columns.into_iter().map(Column::from).collect(),
            })
        })
        .collect()
}

fn filter_states(filters: Vec<WireFilter>) -> Result<Vec<FilterState>, String> {
    let mut out = filters
        .into_iter()
        .map(|f| {
            Ok(FilterState {
                applied_values: f.applied_values.as_deref().map(cells).transpose()?,
                min: optional_cell(f.min.as_ref())?,
                max: optional_cell(f.max.as_ref())?,
                field_name: f.field_name,
                field_id: f.field_id.filter(|id| !id.is_empty()),
                filter_type: f.filter_type,
                all_selected: f.all_selected,
                exclude: f.exclude,
                include_nulls: f.include_nulls,
                relative_date: f
                    .relative_date
                    .map(|r| {
                        Ok::<_, String>(RelativeDateState {
                            anchor_date: optional_cell(r.anchor_date.as_ref())?,
                            period_type: r.period_type,
                            range_type: r.range_type,
                            range_n: r.range_n,
                        })
                    })
                    .transpose()?,
                domains: f.domains.map(|d| FilterDomains {
                    database: domain(d.database),
                    relevant: domain(d.relevant),
                }),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    out.sort_by(|a, b| {
        (&a.field_name, &a.filter_type, &a.field_id).cmp(&(
            &b.field_name,
            &b.filter_type,
            &b.field_id,
        ))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn envelopes_map_codes_to_reasons() {
        let ok: Envelope =
            serde_json::from_value(json!({ "ok": true, "value": 1, "ms": 12.6 })).unwrap();
        assert_eq!(
            ok.into_outcome(),
            Outcome::Ok {
                value: json!(1),
                ms: 13
            }
        );
        for (code, reason) in [
            ("timeout", FailureReason::Timeout),
            ("storyContained", FailureReason::StoryContained),
            ("noColumns", FailureReason::NoColumns),
            ("apiError", FailureReason::ApiError),
            ("invalid-parameter", FailureReason::ApiError),
        ] {
            let failed: Envelope = serde_json::from_value(
                json!({ "ok": false, "code": code, "message": "m", "ms": 1 }),
            )
            .unwrap();
            assert_eq!(
                failed.into_outcome(),
                Outcome::Failed(Failure::new(reason, "m"))
            );
        }
    }

    #[test]
    fn cells_keep_nulls_dates_and_non_finite_numbers_apart() {
        let decoded: Vec<DataValue> = cells(&[
            json!([null, "Null"]),
            json!(["Null", "Null"]),
            json!([{ "date": "2020-02-29" }, "29/02/2020"]),
            json!([{ "dateTime": "2020-02-29T10:00:00" }, "29/02/2020 10:00"]),
            json!([{ "nonFinite": "NaN" }, "NaN"]),
            json!([1.5, "1.50"]),
            json!([false, "False"]),
        ])
        .unwrap();
        assert_eq!(decoded[0].value, NativeValue::Null);
        assert_eq!(decoded[1].value, NativeValue::String("Null".into()));
        assert!(matches!(decoded[2].value, NativeValue::Date { ref date } if date == "2020-02-29"));
        assert!(matches!(decoded[3].value, NativeValue::DateTime { .. }));
        assert!(matches!(
            decoded[4].value,
            NativeValue::NonFinite {
                non_finite: NonFinite::NaN
            }
        ));
        assert_eq!(decoded[5].formatted, "1.50");
        assert_eq!(decoded[6].value, NativeValue::Boolean(false));
        assert!(
            cell(&json!([{ "invalid": "odd" }, "x"]))
                .unwrap_err()
                .contains("odd")
        );
        assert!(cell(&json!([{ "date": 1 }, "x"])).is_err());
        assert!(cell(&json!(["only one"])).is_err());
        assert!(cell(&json!([1, 2])).is_err());
    }

    fn data(columns: usize, rows: Value, row_count: u64) -> Value {
        let columns: Vec<Value> = (0..columns)
            .map(|i| json!({ "fieldName": format!("F{i}"), "fieldId": format!("[f{i}]"), "dataType": "int" }))
            .collect();
        json!({ "columns": columns, "rowCount": row_count, "rows": rows })
    }

    #[test]
    fn worksheet_data_is_captured_with_explicit_nulls() {
        let capture = worksheet_data(data(2, json!([[[1, "1"], [null, "Null"]]]), 1), None);
        let data = capture.captured().unwrap();
        assert_eq!(data.columns[1].field_id.as_deref(), Some("[f1]"));
        assert_eq!(data.rows[0][1], DataValue::new(NativeValue::Null, "Null"));
        assert!(!data.is_truncated());
    }

    #[test]
    fn worksheet_data_fails_closed() {
        let reason = |capture: DataCapture| capture.failure().unwrap().reason;
        assert_eq!(
            reason(worksheet_data(data(0, json!([]), 0), None)),
            FailureReason::NoColumns
        );
        assert_eq!(
            reason(worksheet_data(data(2, json!([[[1, "1"]]]), 1), None)),
            FailureReason::InvalidResult
        );
        assert_eq!(
            reason(worksheet_data(data(1, json!([[[1, "1"]]]), 2), None)),
            FailureReason::RowCountMismatch
        );
        assert_eq!(
            reason(worksheet_data(
                data(1, json!([[[{ "invalid": "x" }, "1"]]]), 1),
                None
            )),
            FailureReason::InvalidResult
        );
        assert_eq!(
            reason(worksheet_data(json!({ "columns": "nope" }), None)),
            FailureReason::InvalidResult
        );
    }

    #[test]
    fn a_row_limit_is_recorded_and_not_a_failure() {
        let capture = worksheet_data(data(1, json!([[[1, "1"]]]), 5), Some(1));
        let data = capture.captured().unwrap();
        assert_eq!((data.row_count, data.row_limit), (5, Some(1)));
        assert!(data.is_truncated());
    }

    #[test]
    fn a_view_without_marks_is_data_only_when_the_harness_says_so() {
        let marked = json!({ "columns": [], "rowCount": 0, "rows": [], "noMarks": true });
        let data = worksheet_data(marked, None);
        let data = data.captured().unwrap();
        assert!(data.columns.is_empty() && data.rows.is_empty() && data.row_count == 0);
        let counted = json!({ "columns": [], "rowCount": 3, "rows": [], "noMarks": true });
        assert_eq!(
            worksheet_data(counted, None).failure().unwrap().reason,
            FailureReason::NoColumns
        );
    }

    #[test]
    fn empty_results_with_columns_are_data() {
        let capture = worksheet_data(data(1, json!([]), 0), None);
        assert_eq!(capture.captured().unwrap().row_count, 0);
    }

    #[test]
    fn parameters_are_sorted_and_keep_native_bounds() {
        let mut findings = Findings::default();
        let wire: Vec<WireParameter> = serde_json::from_value(json!([
            { "name": "Zeta", "dataType": "int", "current": [3, "3"],
              "allowable": { "type": "range", "values": [], "min": [1, "1"], "max": [null, "Null"],
                             "stepSize": 1, "dateStepPeriod": null } },
            { "name": "Alpha", "id": "[Parameters].[P1]", "dataType": "string", "current": ["b", "B"],
              "allowable": { "type": "list", "values": [["a", "A"], ["b", "B"]] } },
            { "name": "Mid", "dataType": "date", "current": [{ "date": "2020-01-01" }, "1/1/2020"],
              "allowable": { "type": "somethingNew" } }
        ]))
        .unwrap();
        let decoded = parameters(wire, &mut findings).unwrap();
        let names: Vec<&str> = decoded.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Mid", "Zeta"]);
        assert!(
            matches!(&decoded[0].allowable, AllowableValues::List { values } if values.len() == 2)
        );
        assert!(matches!(
            &decoded[2].allowable,
            AllowableValues::Range {
                min: Some(_),
                max: None,
                step_size: Some(_),
                ..
            }
        ));
        assert_eq!(decoded[1].allowable, AllowableValues::All);
        assert!(findings.unknown_allowable_types.contains("somethingNew"));
    }

    #[test]
    fn visual_spec_keeps_known_format_keys_and_reports_others() {
        let mut findings = Findings::default();
        let field = json!({ "name": "SUM(Amount)", "fieldId": "[sum:Amount:qk]", "aggregation": "sum",
            "role": "measure", "columnType": "continuous", "dataType": "float", "calculated": false,
            "format": { "options": { "formatType": "number", "decimals": 2, "showSeparators": true,
                                      "brandNewKey": 1, "prefix": null }, "otherKeys": ["extra"] } });
        let spec = visual_spec(
            json!({ "rowFields": [field], "columnFields": [], "activeMarksIndex": 0,
                    "marks": [{ "primitiveType": "bar", "encodings": [
                        { "channel": "color", "field": { "name": "Region" } }, { "channel": "detail", "field": null } ] }] }),
            &mut findings,
        )
        .unwrap();
        let format = spec.row_fields[0].number_format.as_ref().unwrap();
        assert_eq!(format.decimals, Some(2));
        assert_eq!(format.format_type.as_deref(), Some("number"));
        assert_eq!(format.prefix, None);
        assert_eq!(
            spec.marks[0].encodings[0].field.as_ref().unwrap().name,
            "Region"
        );
        assert!(spec.marks[0].encodings[1].field.is_none());
        assert_eq!(
            findings.unknown_format_keys.iter().collect::<Vec<_>>(),
            ["dataFormat.defaultOptions.brandNewKey", "dataFormat.extra"]
        );
    }

    #[test]
    fn state_is_ordered_and_failures_are_kept_per_worksheet() {
        let decoded = state(json!({
            "activeSheet": "Story", "storyPoint": 1,
            "parameters": [{ "name": "b", "value": [2, "2"] }, { "name": "a", "value": ["x", "x"] }],
            "selections": [
                { "worksheet": "W2", "tables": [{ "columns": [{ "fieldName": "F", "dataType": "string" }], "rows": [[["v", "v"]]] }] },
                { "worksheet": "W1", "error": { "code": "timeout", "message": "slow" } }
            ],
            "filters": [
                { "worksheet": "W2", "filters": [
                    { "fieldName": "Z", "filterType": "categorical", "allSelected": true },
                    { "fieldName": "A", "filterType": "range", "min": [1, "1"], "max": [9, "9"], "includeNulls": false },
                    { "fieldName": "M", "filterType": "relative-date",
                      "relativeDate": { "periodType": "months", "rangeType": "last-n", "rangeN": 3 } } ] },
                { "worksheet": "W1", "error": { "code": "apiError", "message": "boom" } }
            ]
        }))
        .unwrap();
        assert_eq!(decoded.story_point, Some(1));
        assert_eq!(decoded.parameters[0].name, "a");
        assert_eq!(decoded.selections[0].worksheet, "W1");
        assert_eq!(
            decoded.selections[0].failure.as_ref().unwrap().reason,
            FailureReason::Timeout
        );
        assert_eq!(decoded.selections[1].tables[0].rows.len(), 1);
        assert_eq!(decoded.filters[0].worksheet, "W1");
        assert!(matches!(
            decoded.filters[0].filters,
            FilterCapture::Failed(_)
        ));
        let FilterCapture::Captured { filters } = &decoded.filters[1].filters else {
            panic!("captured");
        };
        assert_eq!(filters[0].field_name, "A");
        assert!(filters[0].min.is_some());
        assert_eq!(filters[0].domains, None);
        assert_eq!(filters[0].relative_date, None);
        assert_eq!(
            filters[1].relative_date,
            Some(RelativeDateState {
                anchor_date: None,
                period_type: "months".into(),
                range_type: "last-n".into(),
                range_n: Some(3),
            })
        );
    }

    #[test]
    fn filter_domains_decode_and_fail_per_domain() {
        let decoded = state(json!({
            "activeSheet": "D", "parameters": [], "selections": [],
            "filters": [{ "worksheet": "W", "filters": [
                { "fieldName": "C", "filterType": "categorical", "allSelected": true,
                  "domains": {
                      "database": { "values": [["b", "b"], [null, "Null"], ["a", "a"]] },
                      "relevant": { "error": { "code": "timeout", "message": "slow" } } } },
                { "fieldName": "R", "filterType": "range", "min": [1, "1"], "max": [9, "9"],
                  "domains": {
                      "database": { "min": [0, "0"], "max": [12, "12"] },
                      "relevant": { "values": [["no pair"]] } } }
            ] }]
        }))
        .unwrap();
        let FilterCapture::Captured { filters } = &decoded.filters[0].filters else {
            panic!("captured");
        };
        let categorical = filters[0].domains.as_ref().unwrap();
        let DomainCapture::Captured { values, min, .. } = &categorical.database else {
            panic!("database domain");
        };
        let values = values.as_ref().unwrap();
        assert_eq!(values.len(), 3, "Tableau's order and its null are kept");
        assert_eq!(values[1].value, NativeValue::Null);
        assert_eq!(*min, None);
        assert!(matches!(
            &categorical.relevant,
            DomainCapture::Failed(f) if f.reason == FailureReason::Timeout
        ));
        let range = filters[1].domains.as_ref().unwrap();
        assert!(matches!(
            &range.database,
            DomainCapture::Captured {
                values: None,
                min: Some(_),
                max: Some(_)
            }
        ));
        assert!(matches!(
            &range.relevant,
            DomainCapture::Failed(f) if f.reason == FailureReason::InvalidResult
        ));
    }

    #[test]
    fn layouts_decode_story_points_and_zones() {
        let layout: WireLayout = serde_json::from_value(json!({
            "story": { "name": "Story", "points": [{ "index": 0, "caption": "" }, { "index": 1 }], "active": 0 },
            "sheet": { "name": "Board", "sheetType": "dashboard",
                "size": { "behavior": "automatic", "minSize": null, "maxSize": null },
                "objects": [{ "id": 3, "objectType": "worksheet", "name": "", "x": 0, "y": 10,
                              "width": 800, "height": 600, "floating": false, "visible": true, "worksheet": "W" }],
                "worksheets": ["W"] }
        }))
        .unwrap();
        assert_eq!(layout.story.as_ref().unwrap().points.len(), 2);
        let sheet = layout.sheet.unwrap();
        let (size, objects) = sheet.layout();
        assert_eq!(size.unwrap().min_size, None);
        assert_eq!(objects[0].position, Position { x: 0, y: 10 });
        assert_eq!(objects[0].worksheet.as_deref(), Some("W"));
        assert_eq!(sheet_type(&sheet.sheet_type), Ok(SheetType::Dashboard));
        assert!(sheet_type("map").is_err());
    }
}
