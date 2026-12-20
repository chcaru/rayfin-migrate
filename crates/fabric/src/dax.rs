//! DAX queries against a semantic model, and their typed results.
//!
//! A [`DaxTransport`] runs one [`DaxQuery`] and returns a [`DaxResult`]. The first transport is
//! [`ExecuteQueriesTransport`], the Power BI REST `executeQueries` endpoint, which answers in
//! JSON without column types. Its values come back as follows (observed; see
//! `docs/spikes/model-and-dax.md`):
//!
//! | DAX value | JSON |
//! |---|---|
//! | integer | an integer literal, exact over the whole `i64` range |
//! | double | a literal with `.` or an exponent (`2.0`, `1E+20`), up to 17 significant digits |
//! | currency (fixed decimal) | a literal with `.` (`12.3456`, `5.0`): not distinguishable from a double |
//! | date-time | a string `YYYY-MM-DDTHH:MM:SS[.fff]`, no zone |
//! | boolean | `true` or `false` |
//! | string | a string; the empty string is `""` |
//! | blank (of any type) | `null` |
//! | infinite or NaN double | the strings `"Infinity"`, `"-Infinity"`, `"NaN"` |
//!
//! So each column's type is inferred from its values ([`DaxType`] names the rule), and a caller
//! that knows better states the expected type of a column ([`DaxQuery::expect`]). The endpoint
//! returns no column names for an empty result.

use std::fmt;
use std::str::FromStr;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::error::Error;
use crate::http::{Request, Response, decode_error};
use crate::powerbi::PowerBiClient;
use crate::redact::Redactor;

/// The most rows `executeQueries` returns for one query.
pub const MAX_ROWS: usize = 100_000;
/// The most values (rows times columns) `executeQueries` returns for one query.
pub const MAX_VALUES: usize = 1_000_000;
/// The most bytes of result data `executeQueries` returns for one query (15 MiB).
pub const MAX_BYTES: usize = 15 * 1024 * 1024;

/// The row limit that applies to a result with this many columns: the smaller of
/// [`MAX_ROWS`] and [`MAX_VALUES`] divided by the number of columns.
#[must_use]
pub fn row_limit(columns: usize) -> usize {
    MAX_ROWS.min(MAX_VALUES / columns.max(1))
}

/// A DAX table name as a quoted table reference: `'Sales ''24'`.
#[must_use]
pub fn table_ref(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

/// A DAX query and what the caller knows about its result columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaxQuery {
    /// The query text, for example `EVALUATE ROW("n", 1)`.
    pub text: String,
    /// Declared column types, by result column name as the service returns it (`[n]` for a
    /// `ROW` or `SELECTCOLUMNS` column, `table[column]` for a model column), in no
    /// particular order.
    pub expected: Vec<(String, DaxType)>,
}

impl DaxQuery {
    /// A query with no declared column types.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            expected: Vec::new(),
        }
    }

    /// Declares the type of a result column; its values must convert to that type.
    #[must_use]
    pub fn expect(mut self, column: impl Into<String>, data_type: DaxType) -> Self {
        let column = column.into();
        self.expected.retain(|(c, _)| *c != column);
        self.expected.push((column, data_type));
        self
    }

    fn expected_type(&self, column: &str) -> Option<DaxType> {
        self.expected
            .iter()
            .find(|(c, _)| c == column)
            .map(|(_, t)| *t)
    }
}

/// The type of a result column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DaxType {
    /// 64-bit integers. Inferred when every non-blank value is an integer literal.
    Int64,
    /// Doubles. Inferred when every non-blank value is a number or one of the strings `NaN`,
    /// `Infinity`, `-Infinity`, and at least one is a number with a fraction or an exponent.
    Double,
    /// Fixed decimals (DAX currency), kept as the exact text the service sent. Never inferred
    /// from values, except for integer literals outside the `i64` range; declare it.
    Decimal,
    /// Date-times, kept as the text `YYYY-MM-DDTHH:MM:SS[.fff]` (no zone). Inferred when every
    /// non-blank value is a string of that form.
    DateTime,
    /// Booleans. Inferred when every non-blank value is `true` or `false`.
    Boolean,
    /// Text. Inferred when every non-blank value is a string and not all are date-times.
    String,
    /// Every value is blank, so nothing is known. Never declared.
    Unknown,
    /// Values of different kinds; each value keeps its own kind.
    Variant,
}

impl DaxType {
    /// The name used in JSON and on the command line.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Int64 => "int64",
            Self::Double => "double",
            Self::Decimal => "decimal",
            Self::DateTime => "dateTime",
            Self::Boolean => "boolean",
            Self::String => "string",
            Self::Unknown => "unknown",
            Self::Variant => "variant",
        }
    }
}

impl fmt::Display for DaxType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DaxType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let all = [
            Self::Int64,
            Self::Double,
            Self::Decimal,
            Self::DateTime,
            Self::Boolean,
            Self::String,
            Self::Variant,
        ];
        all.into_iter()
            .find(|t| t.as_str().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                let names: Vec<&str> = all.iter().map(|t| t.as_str()).collect();
                format!("unknown type `{s}`; expected one of {}", names.join(", "))
            })
    }
}

/// One value of a result.
#[derive(Debug, Clone, PartialEq)]
pub enum DaxValue {
    /// BLANK, sent as `null`. Distinct from zero and from the empty string.
    Blank,
    /// A boolean.
    Boolean(bool),
    /// A 64-bit integer.
    Int64(i64),
    /// A double, at full precision; may be infinite or NaN.
    Double(f64),
    /// A fixed decimal, as the exact text the service sent.
    Decimal(String),
    /// A date-time, as the text the service sent (`YYYY-MM-DDTHH:MM:SS[.fff]`, no zone).
    DateTime(String),
    /// Text.
    String(String),
}

impl Serialize for DaxValue {
    /// Blank is `null`; infinite and NaN doubles are the strings `Infinity`, `-Infinity` and
    /// `NaN`; decimals and date-times are strings.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Blank => serializer.serialize_unit(),
            Self::Boolean(b) => serializer.serialize_bool(*b),
            Self::Int64(n) => serializer.serialize_i64(*n),
            Self::Double(x) if x.is_nan() => serializer.serialize_str("NaN"),
            Self::Double(x) if x.is_infinite() && *x > 0.0 => serializer.serialize_str("Infinity"),
            Self::Double(x) if x.is_infinite() => serializer.serialize_str("-Infinity"),
            Self::Double(x) => serializer.serialize_f64(*x),
            Self::Decimal(s) | Self::DateTime(s) | Self::String(s) => serializer.serialize_str(s),
        }
    }
}

/// A result column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DaxColumn {
    /// The name exactly as the service returned it, for example `[n]` or `Sales[Amount]`.
    pub name: String,
    /// The type: declared by the caller, or inferred from the values.
    pub data_type: DaxType,
    /// Whether the type was declared rather than inferred.
    pub declared: bool,
}

/// The result of a query: one table, columns in the order the service returned them. Two results
/// are equal when their content is (the request record is not compared).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DaxResult {
    /// The columns. Empty when the result has no rows: the endpoint names columns only in rows.
    pub columns: Vec<DaxColumn>,
    /// The rows; each has one value per column, in column order.
    pub rows: Vec<Vec<DaxValue>>,
    /// The row count equals the endpoint's limit for this many columns. The service reports a
    /// result beyond the limit as an error ([`DaxError::RowLimit`]), so the result is complete,
    /// but one more row would not have fitted.
    pub at_row_limit: bool,
    /// How the request went: the attempts refused and retried before this answer, and how long
    /// the answering attempt took. Not part of the result's content (never serialized).
    #[serde(skip)]
    pub request: RequestRecord,
}

impl PartialEq for DaxResult {
    fn eq(&self, other: &Self) -> bool {
        self.columns == other.columns
            && self.rows == other.rows
            && self.at_row_limit == other.at_row_limit
    }
}

/// How the request that gave a result went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequestRecord {
    /// The attempts refused and retried before the answer, with each wait.
    pub retries: Vec<crate::http::RetryWait>,
    /// How long the answering attempt took, in milliseconds.
    pub attempt_ms: u64,
    /// How long the request waited for the process's quota before its attempts were sent, in
    /// milliseconds ([`crate::quota`]): no request was in flight, so a caller timing the
    /// query leaves it out.
    pub quota_wait_ms: u64,
}

impl RequestRecord {
    /// A record of the refused attempts before an answer, and how long the answer took.
    #[must_use]
    pub const fn new(retries: Vec<crate::http::RetryWait>, attempt_ms: u64) -> Self {
        Self {
            retries,
            attempt_ms,
            quota_wait_ms: 0,
        }
    }

    /// Milliseconds spent on refused attempts and the waits after them.
    #[must_use]
    pub fn retry_ms(&self) -> u64 {
        self.retries
            .iter()
            .map(|r| r.attempt_ms.saturating_add(r.wait_ms))
            .sum()
    }

    /// Whether an attempt was refused because the service was throttling.
    #[must_use]
    pub fn throttled(&self) -> bool {
        self.retries.iter().any(crate::http::RetryWait::throttled)
    }
}

/// Why a query produced no complete result.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DaxError {
    /// The service rejected or failed to evaluate the query: a syntax or name error (HTTP
    /// 400), or an evaluation error such as an overflow (HTTP 200 with an error and no rows).
    #[error("the DAX query failed (HTTP {status}{}): {message}", code.as_deref().map(|c| format!(", {c}")).unwrap_or_default())]
    Query {
        /// The HTTP status.
        status: u16,
        /// The service's error code, for example `DatasetExecuteQueriesError` or
        /// `QueryUserError`.
        code: Option<String>,
        /// The engine's message, for example `Query (1, 11) Failed to resolve name 'x'.`,
        /// without the service's `<oii>` markup.
        message: String,
        /// The Analysis Services error code, when given.
        engine_code: Option<String>,
    },
    /// The result has more rows than the endpoint returns (100,000, or fewer when 1,000,000
    /// values are reached first). The rows that came back are not a complete result.
    #[error("the result exceeds the row limit; {rows_returned} rows came back: {message}")]
    RowLimit {
        /// The rows that came back.
        rows_returned: usize,
        /// The service's message.
        message: String,
    },
    /// The result is larger than the endpoint returns (15 MiB).
    #[error("the result exceeds the size limit; {rows_returned} rows came back: {message}")]
    SizeLimit {
        /// The rows that came back.
        rows_returned: usize,
        /// The service's message.
        message: String,
    },
    /// The service reported another error after returning some rows.
    #[error("the result is truncated after {rows_returned} rows ({}): {message}", code.as_deref().unwrap_or("no code"))]
    Truncated {
        /// The rows that came back.
        rows_returned: usize,
        /// The service's error code.
        code: Option<String>,
        /// The service's message.
        message: String,
    },
    /// The query did not answer within its time limit. The request was abandoned (its
    /// connection closed) and not repeated; the endpoint has no way to cancel the query, so it
    /// may go on running on the capacity until the capacity's own query timeout.
    #[error("the query did not answer within its time limit of {} s and was abandoned", limit.as_secs_f64())]
    TimedOut {
        /// The limit it was given.
        limit: std::time::Duration,
    },
    /// A value does not convert to the declared type of its column.
    #[error("row {row}, column {column}: {found} is not a {expected} value")]
    TypeMismatch {
        /// The column name.
        column: String,
        /// The row index, from 0.
        row: usize,
        /// The declared type.
        expected: DaxType,
        /// The JSON value found, abbreviated.
        found: String,
    },
    /// A type was declared for a column the result does not have.
    #[error("a type is declared for column {column}, which the result does not have")]
    UnknownColumn {
        /// The declared column name.
        column: String,
    },
    /// The answer does not have the documented shape.
    #[error("unexpected executeQueries answer: {0}")]
    Unexpected(String),
    /// The request failed (authorization, missing model, throttling, transport).
    #[error(transparent)]
    Service(#[from] Error),
}

impl DaxError {
    /// The error with every id the redactor knows replaced in its text.
    #[must_use]
    pub fn redacted(self, redactor: &Redactor) -> Self {
        match self {
            Self::Service(error) => Self::Service(redactor.error(error)),
            Self::Query {
                status,
                code,
                message,
                engine_code,
            } => Self::Query {
                status,
                code,
                message: redactor.text(&message),
                engine_code,
            },
            Self::Truncated {
                rows_returned,
                code,
                message,
            } => Self::Truncated {
                rows_returned,
                code,
                message: redactor.text(&message),
            },
            other => other,
        }
    }
}

/// Runs DAX queries against one semantic model.
pub trait DaxTransport {
    /// Runs one query and returns its complete result.
    ///
    /// # Errors
    ///
    /// [`DaxError`]: a query error, a result beyond the transport's limits, a declared type
    /// that does not fit, or a failed request.
    fn execute(&self, query: &DaxQuery) -> Result<DaxResult, DaxError>;
}

/// The time limit of one DAX query when the caller sets none: every attempt of the request
/// together. The slowest query of the samples has taken 15 s cold and 2.6 s warm (702 queries
/// over 104 runs), so 120 s is eight times the slowest and still below the three minutes a
/// Power BI report gives a query.
pub const DEFAULT_QUERY_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// The Power BI REST `executeQueries` endpoint (JSON), with the `PowerBi` token audience.
#[derive(Debug, Clone)]
pub struct ExecuteQueriesTransport {
    client: PowerBiClient,
    workspace_id: String,
    dataset_id: String,
    time_limit: std::time::Duration,
}

impl ExecuteQueriesTransport {
    /// A transport for one semantic model (dataset), with [`DEFAULT_QUERY_LIMIT`].
    #[must_use]
    pub fn new(client: PowerBiClient, workspace_id: &str, dataset_id: &str) -> Self {
        Self {
            client,
            workspace_id: workspace_id.to_owned(),
            dataset_id: dataset_id.to_owned(),
            time_limit: DEFAULT_QUERY_LIMIT,
        }
    }

    /// Replaces the time limit of each query run with [`DaxTransport::execute`].
    #[must_use]
    pub fn with_time_limit(mut self, limit: std::time::Duration) -> Self {
        self.time_limit = limit;
        self
    }

    /// The process's quota of requests a minute these queries are sent within; 0 when none.
    #[must_use]
    pub fn quota_per_minute(&self) -> u32 {
        self.client.quota().map_or(0, |quota| quota.per_minute())
    }

    /// Runs one query within `limit` instead of the transport's own limit.
    ///
    /// # Errors
    ///
    /// As [`DaxTransport::execute`]; [`DaxError::TimedOut`] when `limit` passes first.
    pub fn execute_within(
        &self,
        query: &DaxQuery,
        limit: std::time::Duration,
    ) -> Result<DaxResult, DaxError> {
        let body = serde_json::json!({
            "queries": [{ "query": query.text }],
            "serializerSettings": { "includeNulls": true },
        });
        let (request, response) = self
            .client
            .execute_queries(&self.workspace_id, &self.dataset_id, &body, limit)
            .map_err(|e| match e {
                Error::TimedOut { limit, .. } => DaxError::TimedOut { limit },
                other => DaxError::Service(other),
            })?;
        decode_response(&request, &response, query)
    }
}

impl DaxTransport for ExecuteQueriesTransport {
    fn execute(&self, query: &DaxQuery) -> Result<DaxResult, DaxError> {
        self.execute_within(query, self.time_limit)
    }
}

/// Decodes an `executeQueries` answer of any status.
pub(crate) fn decode_response(
    request: &Request,
    response: &Response,
    query: &DaxQuery,
) -> Result<DaxResult, DaxError> {
    if response.status == 400
        && let Some(error) = query_error(400, &response.body)
    {
        return Err(error);
    }
    if response.status >= 400 {
        return Err(Error::Api(Box::new(decode_error(request, response))).into());
    }
    let body: Body = serde_json::from_slice(&response.body)
        .map_err(|e| DaxError::Unexpected(format!("cannot decode the JSON body: {e}")))?;
    if let Some(error) = body.error {
        return Err(service_error(response.status, &error, 0));
    }
    let [result] = <[ResultSet; 1]>::try_from(body.results).map_err(|r| {
        DaxError::Unexpected(format!("{} results for one query, expected 1", r.len()))
    })?;
    let mut tables = result.tables;
    let table = match tables.len() {
        0 => TableSet::default(),
        1 => tables.remove(0),
        n => return Err(DaxError::Unexpected(format!("{n} tables, expected 1"))),
    };
    if let Some(error) = result.error.or(table.error) {
        return Err(service_error(response.status, &error, table.rows.len()));
    }
    let mut result = build_result(table.rows, query)?;
    result.request = RequestRecord {
        retries: response.retries.clone(),
        attempt_ms: response.attempt_ms,
        quota_wait_ms: response.quota_wait_ms,
    };
    Ok(result)
}

/// A `400` answer's DAX error, when it has the shape of one.
fn query_error(status: u16, body: &[u8]) -> Option<DaxError> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let error = value.get("error")?;
    let code = error.get("code").and_then(Value::as_str).map(str::to_owned);
    let pbi = error.get("pbi.error");
    let details = pbi
        .and_then(|p| p.get("details"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let detail = |name: &str| {
        details
            .iter()
            .find(|d| d.get("code").and_then(Value::as_str) == Some(name))
            .and_then(|d| d.get("detail")?.get("value"))
            .and_then(scalar_text)
    };
    let message = detail("DetailsMessage")
        .or_else(|| {
            error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            pbi.and_then(|p| p.get("code"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })?;
    Some(DaxError::Query {
        status,
        code,
        message: strip_markup(&message),
        engine_code: detail("AnalysisServicesErrorCode"),
    })
}

/// The error of a `200` answer, given how many rows came with it.
fn service_error(status: u16, error: &Value, rows_returned: usize) -> DaxError {
    let code = error.get("code").and_then(Value::as_str).map(str::to_owned);
    let message = strip_markup(
        error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("no message"),
    );
    let engine_code = error
        .get("details")
        .and_then(Value::as_array)
        .and_then(|ds| {
            ds.iter().find(|d| {
                d.get("code").and_then(Value::as_str) == Some("AnalysisServicesErrorCode")
            })
        })
        .and_then(|d| d.get("detail")?.get("value"))
        .and_then(scalar_text);
    match code.as_deref() {
        Some("DaxRowCountNotSupported") => DaxError::RowLimit {
            rows_returned,
            message,
        },
        Some("DaxByteCountNotSupported") => DaxError::SizeLimit {
            rows_returned,
            message,
        },
        _ if rows_returned > 0 => DaxError::Truncated {
            rows_returned,
            code,
            message,
        },
        _ => DaxError::Query {
            status,
            code,
            message,
            engine_code,
        },
    }
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Removes the service's information-protection markup (`<oii>name</oii>`, `<pii>...</pii>`)
/// around names in messages, keeping the names.
pub(crate) fn strip_markup(message: &str) -> String {
    ["<oii>", "</oii>", "<pii>", "</pii>", "<euii>", "</euii>"]
        .iter()
        .fold(message.to_owned(), |text, tag| text.replace(tag, ""))
}

#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    results: Vec<ResultSet>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct ResultSet {
    #[serde(default)]
    tables: Vec<TableSet>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize, Default)]
struct TableSet {
    #[serde(default)]
    rows: Vec<Row>,
    #[serde(default)]
    error: Option<Value>,
}

/// A row with its keys in the order the service sent them, and each value's exact text.
struct Row(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Row {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RowVisitor;
        impl<'de> Visitor<'de> for RowVisitor {
            type Value = Row;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a row object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Row, A::Error> {
                let mut cells = Vec::new();
                while let Some(entry) = map.next_entry::<String, Box<RawValue>>()? {
                    cells.push(entry);
                }
                Ok(Row(cells))
            }
        }
        deserializer.deserialize_map(RowVisitor)
    }
}

/// A value as sent, before typing.
#[derive(Debug)]
enum Cell<'a> {
    Null,
    Bool(bool),
    /// An integer literal (no fraction or exponent), as text.
    Integer(&'a str),
    /// Another number literal, as text.
    Number(&'a str),
    Text(String),
}

fn cell(raw: &RawValue) -> Result<Cell<'_>, DaxError> {
    let text = raw.get().trim();
    Ok(match text {
        "null" => Cell::Null,
        "true" => Cell::Bool(true),
        "false" => Cell::Bool(false),
        _ if text.starts_with('"') => Cell::Text(
            serde_json::from_str(text)
                .map_err(|e| DaxError::Unexpected(format!("cannot read a string value: {e}")))?,
        ),
        _ if text.starts_with(['-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']) => {
            if text.contains(['.', 'e', 'E']) {
                Cell::Number(text)
            } else {
                Cell::Integer(text)
            }
        }
        _ => {
            return Err(DaxError::Unexpected(format!(
                "a value is neither a scalar nor null: {}",
                abbreviate(text)
            )));
        }
    })
}

fn build_result(rows: Vec<Row>, query: &DaxQuery) -> Result<DaxResult, DaxError> {
    let Some(first) = rows.first() else {
        return Ok(DaxResult {
            columns: Vec::new(),
            rows: Vec::new(),
            at_row_limit: false,
            request: RequestRecord::default(),
        });
    };
    let names: Vec<String> = first.0.iter().map(|(name, _)| name.clone()).collect();
    for (column, _) in &query.expected {
        if !names.contains(column) {
            return Err(DaxError::UnknownColumn {
                column: column.clone(),
            });
        }
    }
    let mut cells: Vec<Vec<Cell<'_>>> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let same_keys = row.0.len() == names.len()
            && row
                .0
                .iter()
                .zip(&names)
                .all(|((name, _), expected)| name == expected);
        if !same_keys {
            return Err(DaxError::Unexpected(format!(
                "row {index} does not have the columns of row 0 in the same order"
            )));
        }
        cells.push(
            row.0
                .iter()
                .map(|(_, raw)| cell(raw))
                .collect::<Result<_, _>>()?,
        );
    }
    let mut columns = Vec::with_capacity(names.len());
    for (index, name) in names.into_iter().enumerate() {
        let declared = query.expected_type(&name);
        let data_type = declared.unwrap_or_else(|| infer(cells.iter().map(|row| &row[index])));
        columns.push(DaxColumn {
            name,
            data_type,
            declared: declared.is_some(),
        });
    }
    let mut out = Vec::with_capacity(cells.len());
    for (row_index, row) in cells.iter().enumerate() {
        let mut values = Vec::with_capacity(row.len());
        for (column, value) in columns.iter().zip(row) {
            values.push(convert(value, column.data_type).ok_or_else(|| {
                DaxError::TypeMismatch {
                    column: column.name.clone(),
                    row: row_index,
                    expected: column.data_type,
                    found: describe(value),
                }
            })?);
        }
        out.push(values);
    }
    let at_row_limit = out.len() == row_limit(columns.len());
    Ok(DaxResult {
        columns,
        rows: out,
        at_row_limit,
        request: RequestRecord::default(),
    })
}

const NON_FINITE: [&str; 3] = ["NaN", "Infinity", "-Infinity"];

/// The inference rule documented on [`DaxType`].
fn infer<'c, 'a: 'c>(cells: impl Iterator<Item = &'c Cell<'a>>) -> DaxType {
    let (mut bools, mut ints, mut wide_ints, mut numbers) = (false, false, false, false);
    let (mut non_finite, mut date_times, mut texts) = (false, false, false);
    for cell in cells {
        match cell {
            Cell::Null => {}
            Cell::Bool(_) => bools = true,
            Cell::Integer(text) if text.parse::<i64>().is_ok() => ints = true,
            Cell::Integer(_) => wide_ints = true,
            Cell::Number(_) => numbers = true,
            Cell::Text(s) if NON_FINITE.contains(&s.as_str()) => non_finite = true,
            Cell::Text(s) if is_date_time(s) => date_times = true,
            Cell::Text(_) => texts = true,
        }
    }
    let numeric = ints || wide_ints || numbers;
    match (bools, numeric, non_finite || date_times || texts) {
        (false, false, false) => DaxType::Unknown,
        (true, false, false) => DaxType::Boolean,
        (false, true, false) if !numbers && !wide_ints => DaxType::Int64,
        (false, true, false) if !numbers => DaxType::Decimal,
        (false, true, _) if !date_times && !texts => DaxType::Double,
        (false, false, true) if date_times && !texts && !non_finite => DaxType::DateTime,
        (false, false, true) => DaxType::String,
        _ => DaxType::Variant,
    }
}

/// Converts a value to a type; `None` when it does not fit.
fn convert(cell: &Cell<'_>, data_type: DaxType) -> Option<DaxValue> {
    if matches!(cell, Cell::Null) {
        return Some(DaxValue::Blank);
    }
    match data_type {
        DaxType::Int64 => match cell {
            Cell::Integer(text) => text.parse().ok().map(DaxValue::Int64),
            // A decimal or currency literal with a zero fraction, such as `5.0`.
            Cell::Number(text) => {
                let (whole, fraction) = text.split_once('.')?;
                (fraction.bytes().all(|b| b == b'0') && !fraction.is_empty())
                    .then(|| whole.parse().ok().map(DaxValue::Int64))
                    .flatten()
            }
            _ => None,
        },
        DaxType::Double => match cell {
            Cell::Integer(text) | Cell::Number(text) => text.parse().ok().map(DaxValue::Double),
            Cell::Text(s) => match s.as_str() {
                "NaN" => Some(DaxValue::Double(f64::NAN)),
                "Infinity" => Some(DaxValue::Double(f64::INFINITY)),
                "-Infinity" => Some(DaxValue::Double(f64::NEG_INFINITY)),
                _ => None,
            },
            _ => None,
        },
        DaxType::Decimal => match cell {
            Cell::Integer(text) | Cell::Number(text) => Some(DaxValue::Decimal((*text).to_owned())),
            _ => None,
        },
        DaxType::DateTime => match cell {
            Cell::Text(s) if is_date_time(s) => Some(DaxValue::DateTime(s.clone())),
            _ => None,
        },
        DaxType::Boolean => match cell {
            Cell::Bool(b) => Some(DaxValue::Boolean(*b)),
            _ => None,
        },
        DaxType::String => match cell {
            Cell::Text(s) => Some(DaxValue::String(s.clone())),
            _ => None,
        },
        DaxType::Unknown | DaxType::Variant => Some(match cell {
            Cell::Null => DaxValue::Blank,
            Cell::Bool(b) => DaxValue::Boolean(*b),
            Cell::Integer(text) => text
                .parse()
                .map_or_else(|_| DaxValue::Decimal((*text).to_owned()), DaxValue::Int64),
            Cell::Number(text) => DaxValue::Double(text.parse().ok()?),
            Cell::Text(s) => DaxValue::String(s.clone()),
        }),
    }
}

/// `YYYY-MM-DDTHH:MM:SS` with an optional fraction of 1 to 7 digits.
fn is_date_time(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| b[range].iter().all(u8::is_ascii_digit);
    if b.len() < 19
        || !digits(0..4)
        || b[4] != b'-'
        || !digits(5..7)
        || b[7] != b'-'
        || !digits(8..10)
        || b[10] != b'T'
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return false;
    }
    match &b[19..] {
        [] => true,
        [b'.', fraction @ ..] => {
            (1..=7).contains(&fraction.len()) && fraction.iter().all(u8::is_ascii_digit)
        }
        _ => false,
    }
}

fn describe(cell: &Cell<'_>) -> String {
    match cell {
        Cell::Null => "null".to_owned(),
        Cell::Bool(b) => b.to_string(),
        Cell::Integer(text) | Cell::Number(text) => abbreviate(text),
        Cell::Text(s) => format!("\"{}\"", abbreviate(s)),
    }
}

fn abbreviate(text: &str) -> String {
    const MAX: usize = 40;
    if text.chars().count() <= MAX {
        text.to_owned()
    } else {
        format!("{}...", text.chars().take(MAX).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::http::HttpClient;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    const WS: &str = "0123abcd-0000-4000-8000-00000000aaaa";
    const DS: &str = "0123abcd-0000-4000-8000-00000000bbbb";

    fn transport(server: &FakeServer) -> ExecuteQueriesTransport {
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));

        let client = PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg"));
        ExecuteQueriesTransport::new(client, WS, DS)
    }

    fn run(reply: Reply, query: &DaxQuery) -> Result<DaxResult, DaxError> {
        let server = FakeServer::start(vec![reply]);
        transport(&server).execute(query)
    }

    fn ok(rows: &str) -> Reply {
        Reply::status(200).json(&format!(
            r#"{{"results":[{{"tables":[{{"rows":{rows}}}]}}],"informationProtectionLabel":{{"id":"x","name":"General"}}}}"#
        ))
    }

    #[test]
    fn sends_the_query_with_nulls_included() {
        let server = FakeServer::start(vec![ok(r#"[{"[n]":1}]"#)]);
        transport(&server)
            .execute(&DaxQuery::new("EVALUATE ROW(\"n\", 1)"))
            .unwrap();
        let request = &server.requests()[0];
        assert_eq!(request.method, "POST");
        assert_eq!(
            request.target,
            format!("/v1.0/myorg/groups/{WS}/datasets/{DS}/executeQueries")
        );
        assert_eq!(
            request.body_json(),
            serde_json::json!({
                "queries": [{"query": "EVALUATE ROW(\"n\", 1)"}],
                "serializerSettings": {"includeNulls": true}
            })
        );
    }

    #[test]
    fn infers_every_type_and_keeps_column_order() {
        let rows = r#"[
            {"[z int]":9223372036854775807,"[a dbl]":0.33333333333333331,"[m dt]":"2024-02-29T13:45:30.123",
             "[b bool]":true,"[s]":"","[blank]":null,"[inf]":"Infinity","[mixed]":1,"t[col]":"x"},
            {"[z int]":-9223372036854775808,"[a dbl]":1E+20,"[m dt]":"1899-12-30T01:02:03",
             "[b bool]":false,"[s]":"0","[blank]":null,"[inf]":2.5,"[mixed]":"one","t[col]":null}
        ]"#;
        let result = run(ok(rows), &DaxQuery::new("q")).unwrap();
        let columns: Vec<(&str, DaxType)> = result
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.data_type))
            .collect();
        assert_eq!(
            columns,
            [
                ("[z int]", DaxType::Int64),
                ("[a dbl]", DaxType::Double),
                ("[m dt]", DaxType::DateTime),
                ("[b bool]", DaxType::Boolean),
                ("[s]", DaxType::String),
                ("[blank]", DaxType::Unknown),
                ("[inf]", DaxType::Double),
                ("[mixed]", DaxType::Variant),
                ("t[col]", DaxType::String),
            ]
        );
        assert_eq!(
            result.rows[0],
            [
                DaxValue::Int64(i64::MAX),
                DaxValue::Double(1.0 / 3.0),
                DaxValue::DateTime("2024-02-29T13:45:30.123".to_owned()),
                DaxValue::Boolean(true),
                DaxValue::String(String::new()),
                DaxValue::Blank,
                DaxValue::Double(f64::INFINITY),
                DaxValue::Int64(1),
                DaxValue::String("x".to_owned()),
            ]
        );
        assert_eq!(result.rows[1][0], DaxValue::Int64(i64::MIN));
        assert_eq!(result.rows[1][7], DaxValue::String("one".to_owned()));
        assert_eq!(result.rows[1][8], DaxValue::Blank);
        assert!(!result.at_row_limit);
        let json = serde_json::to_string(&result.rows[0]).unwrap();
        assert_eq!(
            json,
            r#"[9223372036854775807,0.3333333333333333,"2024-02-29T13:45:30.123",true,"",null,"Infinity",1,"x"]"#
        );
    }

    #[test]
    fn keeps_full_double_precision_and_extremes() {
        let rows = r#"[{"[x]":3.5399999999999991},{"[x]":1.7976931348623157E+308},
            {"[x]":4.94065645841247E-324},{"[x]":"NaN"},{"[x]":"-Infinity"},{"[x]":0.0},{"[x]":null}]"#;
        let result = run(ok(rows), &DaxQuery::new("q")).unwrap();
        let values: Vec<&DaxValue> = result.rows.iter().map(|r| &r[0]).collect();
        // `3.5399999999999991` is the double just below 3.54.
        assert_eq!(values[0], &DaxValue::Double(3.539_999_999_999_999));
        assert_ne!(
            values[0],
            &DaxValue::Double(3.54),
            "not rounded to 15 digits"
        );
        assert_eq!(values[1], &DaxValue::Double(f64::MAX));
        assert_eq!(values[2], &DaxValue::Double(5e-324));
        assert!(matches!(values[3], DaxValue::Double(x) if x.is_nan()));
        assert_eq!(values[4], &DaxValue::Double(f64::NEG_INFINITY));
        assert_eq!(values[5], &DaxValue::Double(0.0));
        assert_eq!(values[6], &DaxValue::Blank);
    }

    #[test]
    fn declared_types_convert_or_fail() {
        let rows = r#"[{"[c]":12.3456,"[i]":5.0,"[d]":"2024-01-01T00:00:00","[n]":"NaN"},
                       {"[c]":900000000000000.1024,"[i]":7,"[d]":null,"[n]":1}]"#;
        let query = DaxQuery::new("q")
            .expect("[c]", DaxType::Decimal)
            .expect("[i]", DaxType::Int64)
            .expect("[n]", DaxType::Double);
        let result = run(ok(rows), &query).unwrap();
        assert!(result.columns[0].declared);
        assert!(!result.columns[2].declared);
        assert_eq!(result.rows[0][0], DaxValue::Decimal("12.3456".to_owned()));
        assert_eq!(
            result.rows[1][0],
            DaxValue::Decimal("900000000000000.1024".to_owned())
        );
        assert_eq!(result.rows[0][1], DaxValue::Int64(5));
        assert_eq!(result.rows[1][3], DaxValue::Double(1.0));

        let mismatch = run(
            ok(r#"[{"[i]":1},{"[i]":2.5}]"#),
            &DaxQuery::new("q").expect("[i]", DaxType::Int64),
        )
        .unwrap_err();
        assert!(
            matches!(&mismatch, DaxError::TypeMismatch { column, row: 1, expected: DaxType::Int64, found } if column == "[i]" && found == "2.5"),
            "{mismatch:?}"
        );
        let unknown = run(
            ok(r#"[{"[i]":1}]"#),
            &DaxQuery::new("q").expect("[j]", DaxType::Int64),
        )
        .unwrap_err();
        assert!(matches!(unknown, DaxError::UnknownColumn { .. }));
    }

    #[test]
    fn an_empty_result_has_no_columns() {
        let result = run(ok("[]"), &DaxQuery::new("q").expect("[x]", DaxType::Int64)).unwrap();
        assert!(result.columns.is_empty() && result.rows.is_empty());
    }

    #[test]
    fn rows_with_other_keys_are_rejected() {
        let error = run(
            ok(r#"[{"[a]":1,"[b]":2},{"[b]":2,"[a]":1}]"#),
            &DaxQuery::new("q"),
        )
        .unwrap_err();
        assert!(matches!(error, DaxError::Unexpected(_)), "{error:?}");
    }

    #[test]
    fn a_compile_error_is_a_query_error() {
        let body = r#"{"error":{"code":"DatasetExecuteQueriesError","pbi.error":{"code":"DatasetExecuteQueriesError","parameters":{},
            "details":[{"code":"DetailsMessage","detail":{"type":1,"value":"Query (1, 32) Failed to resolve name '<oii>nope</oii>'. It is not a valid table, variable, or function name."}},
                       {"code":"AnalysisServicesErrorCode","detail":{"type":1,"value":"3241803821"}}]}}}"#;
        let server = FakeServer::start(vec![Reply::status(400).json(body)]);
        let error = transport(&server).execute(&DaxQuery::new("q")).unwrap_err();
        let DaxError::Query {
            status,
            code,
            message,
            engine_code,
        } = &error
        else {
            panic!("{error:?}");
        };
        assert_eq!(*status, 400);
        assert_eq!(code.as_deref(), Some("DatasetExecuteQueriesError"));
        assert_eq!(
            message,
            "Query (1, 32) Failed to resolve name 'nope'. It is not a valid table, variable, or function name."
        );
        assert_eq!(engine_code.as_deref(), Some("3241803821"));
        assert_eq!(server.requests().len(), 1, "a 400 is not retried");
    }

    #[test]
    fn an_evaluation_error_is_a_query_error() {
        let body = r#"{"results":[{"tables":[{"rows":[]}],"error":{"code":"QueryUserError",
            "message":"Query (5, 76) The result of a conversion or arithmetic operation is either too large or too small.",
            "details":[{"code":"AnalysisServicesErrorCode","detail":{"type":"1","value":3241803834}}]}}]}"#;
        let error = run(Reply::status(200).json(body), &DaxQuery::new("q")).unwrap_err();
        assert!(
            matches!(&error, DaxError::Query { status: 200, code: Some(c), engine_code: Some(e), .. }
                if c == "QueryUserError" && e == "3241803834"),
            "{error:?}"
        );
    }

    #[test]
    fn limits_are_distinct_errors() {
        let rows = r#"[{"[n]":1},{"[n]":2}]"#;
        let limit = |code: &str| {
            Reply::status(200).json(&format!(
                r#"{{"results":[{{"tables":[{{"rows":{rows}}}],"error":{{"code":"{code}","message":"More than 100000 rows"}}}}]}}"#
            ))
        };
        let error = run(limit("DaxRowCountNotSupported"), &DaxQuery::new("q")).unwrap_err();
        assert!(
            matches!(
                error,
                DaxError::RowLimit {
                    rows_returned: 2,
                    ..
                }
            ),
            "{error:?}"
        );
        let error = run(limit("DaxByteCountNotSupported"), &DaxQuery::new("q")).unwrap_err();
        assert!(
            matches!(
                error,
                DaxError::SizeLimit {
                    rows_returned: 2,
                    ..
                }
            ),
            "{error:?}"
        );
        let error = run(limit("SomethingElse"), &DaxQuery::new("q")).unwrap_err();
        assert!(
            matches!(
                error,
                DaxError::Truncated {
                    rows_returned: 2,
                    ..
                }
            ),
            "{error:?}"
        );
        let table_level = Reply::status(200).json(
            r#"{"results":[{"tables":[{"rows":[{"[n]":1}],"error":{"code":"DaxRowCountNotSupported","message":"m"}}]}]}"#,
        );
        let error = run(table_level, &DaxQuery::new("q")).unwrap_err();
        assert!(
            matches!(
                error,
                DaxError::RowLimit {
                    rows_returned: 1,
                    ..
                }
            ),
            "{error:?}"
        );
    }

    #[test]
    fn a_result_at_the_row_limit_is_flagged() {
        assert_eq!(row_limit(1), 100_000);
        assert_eq!(row_limit(11), 90_909);
        let rows: Vec<String> = (0..100_000).map(|i| format!(r#"{{"[n]":{i}}}"#)).collect();
        let result = run(ok(&format!("[{}]", rows.join(","))), &DaxQuery::new("q")).unwrap();
        assert_eq!(result.rows.len(), 100_000);
        assert!(result.at_row_limit);
    }

    #[test]
    fn service_errors_keep_their_status_and_redact() {
        let server =
            FakeServer::start(vec![Reply::status(404).json(
                r#"{"error":{"code":"ItemNotFound","message":"Dataset not found"}}"#,
            )]);
        let error = transport(&server).execute(&DaxQuery::new("q")).unwrap_err();
        let DaxError::Service(inner) = &error else {
            panic!("{error:?}");
        };
        assert_eq!(inner.status(), Some(404));
        let text = error.to_string();
        assert!(text.contains(WS) && text.contains(DS), "{text}");
        let mut redactor = Redactor::new();
        redactor.add(WS, "<workspace-id>");
        redactor.add(DS, "<model-id>");
        let redacted = error.redacted(&redactor).to_string();
        assert!(
            redacted.contains("/groups/<workspace-id>/datasets/<model-id>/executeQueries"),
            "{redacted}"
        );
        assert!(!redacted.contains(WS) && !redacted.contains(DS));
    }

    #[test]
    fn throttling_is_retried() {
        let server = FakeServer::start(vec![
            Reply::status(429).header("Retry-After", "1"),
            ok(r#"[{"[n]":1}]"#),
        ]);
        let result = transport(&server).execute(&DaxQuery::new("q")).unwrap();
        assert_eq!(result.rows, [[DaxValue::Int64(1)]]);
    }

    #[test]
    fn a_query_that_never_answers_times_out_once() {
        let server = FakeServer::start(vec![Reply::never(), ok(r#"[{"[n]":1}]"#)]);
        let limit = std::time::Duration::from_millis(400);
        let error = transport(&server)
            .with_time_limit(limit)
            .execute(&DaxQuery::new("q"))
            .unwrap_err();
        assert!(
            matches!(error, DaxError::TimedOut { limit: l } if l == limit),
            "{error}"
        );
        assert!(error.to_string().contains("0.4 s"), "{error}");
        // Not sent again: the second scripted reply would have answered it.
        assert_eq!(server.requests_at_least(1).len(), 1);
    }

    #[test]
    fn date_time_pattern() {
        assert!(is_date_time("2024-01-01T00:00:00"));
        assert!(is_date_time("0100-01-01T00:00:00.01"));
        assert!(!is_date_time("2024-01-01"));
        assert!(!is_date_time("2024-01-01T00:00:00Z"));
        assert!(!is_date_time("2024-01-01T00:00:00."));
    }

    #[test]
    fn types_parse_from_their_names() {
        assert_eq!("dateTime".parse::<DaxType>(), Ok(DaxType::DateTime));
        assert_eq!("INT64".parse::<DaxType>(), Ok(DaxType::Int64));
        assert!("unknown".parse::<DaxType>().is_err());
        assert_eq!(table_ref("Sales '24"), "'Sales ''24'");
    }
}
