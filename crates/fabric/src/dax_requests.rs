//! Several DAX statements in one request, through `executeDaxQueries` (Arrow).
//!
//! The endpoint answers one Arrow stream per `EVALUATE` statement, in order
//! ([`crate::arrow`]). An error ends the answer with an error rowset, and nothing after it
//! comes back (`docs/spikes/fusion.md`, "What an error does").
//! [`ExecuteDaxQueriesTransport::execute_statements`] splits an answer by statement ([`split`])
//! so that every statement of a request has its own outcome: its complete result, its own
//! error, or not reached (to be issued again on its own).

use std::time::Duration;

use crate::arrow::{ArrowError, ArrowTable, read_streams};
use crate::dax::{
    DEFAULT_QUERY_LIMIT, DaxColumn, DaxError, DaxQuery, DaxResult, DaxTransport, DaxType, DaxValue,
    RequestRecord, strip_markup,
};
use crate::error::Error;
use crate::http::decode_error;
use crate::powerbi::PowerBiClient;

mod bounded;
pub use bounded::BoundedFailure;
pub use bounded::{ReadTable, ReadTableFailure};

/// The columns of the error rowset the endpoint answers for a statement that fails.
const ERROR_CODE: &str = "ErrorCode";
const ERROR_MESSAGE: &str = "ErrorMessage";
const START_LINE: &str = "StartLine";

/// What one statement of a request came to.
#[derive(Debug)]
#[non_exhaustive]
pub enum StatementOutcome {
    /// The statement's complete result.
    Answered(DaxResult),
    /// The statement's own error: its error rowset, or its result at the row limit.
    Failed(DaxError),
    /// Its result did not come back: an error before it, or one that cannot be attributed to a
    /// statement, ended the answer. Issued again on its own, it has its own outcome.
    NotReached,
}

impl StatementOutcome {
    /// The result, or the error; a statement not reached is [`DaxError::Unexpected`].
    ///
    /// # Errors
    ///
    /// The statement's error, or that it was not reached.
    pub fn into_result(self) -> Result<DaxResult, DaxError> {
        match self {
            Self::Answered(result) => Ok(result),
            Self::Failed(error) => Err(error),
            Self::NotReached => Err(DaxError::Unexpected(
                "the statement was not run: a statement before it in the request failed".to_owned(),
            )),
        }
    }
}

/// The Power BI REST `executeDaxQueries` endpoint (Arrow), with the `PowerBi` token audience.
#[derive(Debug, Clone)]
pub struct ExecuteDaxQueriesTransport {
    client: PowerBiClient,
    workspace_id: String,
    dataset_id: String,
    time_limit: Duration,
}

impl ExecuteDaxQueriesTransport {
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

    /// Replaces the time limit of each request.
    #[must_use]
    pub fn with_time_limit(mut self, limit: Duration) -> Self {
        self.time_limit = limit;
        self
    }

    /// The raw answer to a query text: the body of a `200` answer.
    ///
    /// # Errors
    ///
    /// [`DaxError::Service`] for an answer of another status or a failed request;
    /// [`DaxError::TimedOut`] when the time limit passes first.
    pub fn body(&self, text: &str) -> Result<Vec<u8>, DaxError> {
        self.recorded_body(text).map(|(body, _)| body)
    }

    /// The raw answer to a query text, and how its request went: the attempts refused and
    /// retried, and its wait for the process's quota ([`crate::quota`]).
    ///
    /// # Errors
    ///
    /// As [`Self::body`].
    pub fn recorded_body(&self, text: &str) -> Result<(Vec<u8>, RequestRecord), DaxError> {
        let (request, response) = self
            .client
            .execute_dax_queries(&self.workspace_id, &self.dataset_id, text, self.time_limit)
            .map_err(|e| match e {
                Error::TimedOut { limit, .. } => DaxError::TimedOut { limit },
                other => DaxError::Service(other),
            })?;
        if response.status >= 300 {
            return Err(Error::Api(Box::new(decode_error(&request, &response))).into());
        }
        let record = RequestRecord {
            retries: response.retries,
            attempt_ms: response.attempt_ms,
            quota_wait_ms: response.quota_wait_ms,
        };
        Ok((response.body, record))
    }

    /// Every Arrow stream of the answer to a query text, in order.
    ///
    /// # Errors
    ///
    /// As [`Self::body`]; [`DaxError::Unexpected`] when the body is not Arrow this client
    /// reads.
    pub fn streams(&self, text: &str) -> Result<Vec<ArrowTable>, DaxError> {
        self.recorded_streams(text).map(|(streams, _)| streams)
    }

    /// Every Arrow stream of the answer to a query text, and how its request went.
    ///
    /// # Errors
    ///
    /// As [`Self::streams`].
    pub fn recorded_streams(
        &self,
        text: &str,
    ) -> Result<(Vec<ArrowTable>, RequestRecord), DaxError> {
        let (body, record) = self.recorded_body(text)?;
        Ok((read_streams(&body).map_err(unexpected)?, record))
    }

    /// Runs `text`, a request of `statements.len()` `EVALUATE` statements whose `EVALUATE`s
    /// start on `first_lines` (from 1), and returns one outcome per statement, in order. Each
    /// statement's declared column types ([`DaxQuery::expected`]) apply to its own result; its
    /// text is not sent (the request's is). With the outcomes, how the request went.
    ///
    /// # Errors
    ///
    /// As [`Self::streams`] and [`split`].
    pub fn execute_statements(
        &self,
        text: &str,
        statements: &[DaxQuery],
        first_lines: &[usize],
    ) -> Result<(Vec<StatementOutcome>, RequestRecord), DaxError> {
        let (streams, record) = self.recorded_streams(text)?;
        Ok((split(streams, statements, first_lines)?, record))
    }
}

impl DaxTransport for ExecuteDaxQueriesTransport {
    fn execute(&self, query: &DaxQuery) -> Result<DaxResult, DaxError> {
        let (mut outcomes, record) =
            self.execute_statements(&query.text, std::slice::from_ref(query), &[1])?;
        match outcomes.pop() {
            Some(outcome) => outcome.into_result().map(|mut result| {
                result.request = record;
                result
            }),
            None => Err(DaxError::Unexpected("no outcome for the query".to_owned())),
        }
    }
}

fn unexpected(error: ArrowError) -> DaxError {
    DaxError::Unexpected(format!("cannot read the Arrow answer: {error}"))
}

/// The most rows `executeDaxQueries` returns for one statement by default
/// (`resultSetRowCountLimit`, Learn: "Datasets - Execute Dax Queries"), so a table of this many
/// rows is not known to be complete.
pub const MAX_STATEMENT_ROWS: usize = 1_000_000;

/// The outcome of each statement from the streams of an answer.
///
/// `first_lines[i]` is the line (from 1) on which statement `i`'s `EVALUATE` starts in the
/// request's text; lines before the first statement are the request's `DEFINE`. What the
/// endpoint does, measured:
///
/// - Every statement answers one table, in order, each ending with its end-of-stream marker.
/// - A statement that fails at run time is answered by the rows it produced before the error
///   (often none), then an error rowset; nothing follows it. Its table looks complete; it is
///   not.
/// - A request that fails to compile (a syntax or name error, an error the engine folds as a
///   constant) is answered by the error rowset alone, with no tables, even for the statements
///   before it.
/// - The error rowset's `StartLine` is the line of the expression that raised it: inside the
///   statement for a statement's own expression or variable, in the `DEFINE` for a measure
///   or a query-level variable.
///
/// An error before any table, in a request of several statements, is not attributed: its line can
/// name the next statement's (measured on the deployed connector, `docs/spikes/connector-path.md`,
/// "Several statements in one request"), so every statement is not reached and each is issued
/// again on its own. Otherwise the error follows the last table, whose statement raised it (its
/// schema comes before its error, in every case measured): it is that statement's when its line is
/// inside that statement, and the statements after it are not reached. An error in the `DEFINE`,
/// with no position, or pointing past the last table's statement, cannot be attributed: the
/// tables before the last one that came are answered, and the last one's statement and every
/// later one are not reached (the caller issues them again on their own), unless that leaves
/// one statement, whose error it then is. A table of [`MAX_STATEMENT_ROWS`] rows is
/// [`DaxError::RowLimit`].
///
/// # Errors
///
/// [`DaxError::Unexpected`] when the streams do not fit that shape or the statements, or
/// `first_lines` does not give one increasing line per statement.
pub fn split(
    streams: Vec<ArrowTable>,
    statements: &[DaxQuery],
    first_lines: &[usize],
) -> Result<Vec<StatementOutcome>, DaxError> {
    if first_lines.len() != statements.len() || first_lines.windows(2).any(|w| w[0] >= w[1]) {
        return Err(DaxError::Unexpected(format!(
            "{} statements and {} increasing first lines",
            statements.len(),
            first_lines.len()
        )));
    }
    let mut tables = Vec::with_capacity(streams.len());
    let mut error = None;
    let mut streams = streams.into_iter();
    for stream in streams.by_ref() {
        match error_of(&stream) {
            Some(found) => {
                error = Some(found);
                break;
            }
            None => tables.push(stream),
        }
    }
    if streams.next().is_some() {
        return Err(DaxError::Unexpected(
            "a stream follows an error rowset".to_owned(),
        ));
    }
    if tables.len() > statements.len() {
        return Err(DaxError::Unexpected(format!(
            "{} tables for the request's {} statements",
            tables.len(),
            statements.len()
        )));
    }
    if let Some(stream) = tables.iter().find(|t| !t.complete) {
        return Err(DaxError::Unexpected(format!(
            "a table ended without its end-of-stream marker after {} rows",
            stream.rows.len()
        )));
    }
    let Some((error, line)) = error else {
        if tables.len() < statements.len() {
            return Err(DaxError::Unexpected(format!(
                "{} tables for {} statements, and no error",
                tables.len(),
                statements.len()
            )));
        }
        return tables
            .into_iter()
            .zip(statements)
            .map(|(table, statement)| answered(table, statement))
            .collect();
    };
    if tables.is_empty() && statements.len() > 1 {
        return Ok(statements
            .iter()
            .map(|_| StatementOutcome::NotReached)
            .collect());
    }
    // The last table's statement raised it, or no one can say: its table may be cut short.
    let last = tables.len().saturating_sub(1);
    let pointed = line.and_then(|line| first_lines.iter().rposition(|first| *first <= line));
    if let Some(j) = pointed.filter(|j| *j < last) {
        return Err(DaxError::Unexpected(format!(
            "{} tables before an error in statement {}",
            tables.len(),
            j + 1
        )));
    }
    let culprit = (pointed == Some(last) || statements.len() - last == 1).then_some(last);
    let answered_before = last;
    let mut outcomes = Vec::with_capacity(statements.len());
    let mut tables = tables.into_iter();
    let mut error = Some(error);
    for (i, statement) in statements.iter().enumerate() {
        let table = tables.next();
        outcomes.push(match (i < answered_before, table, culprit == Some(i)) {
            (true, Some(table), _) => answered(table, statement)?,
            (_, _, true) => StatementOutcome::Failed(
                error
                    .take()
                    .ok_or_else(|| DaxError::Unexpected("one error, two statements".to_owned()))?,
            ),
            _ => StatementOutcome::NotReached,
        });
    }
    Ok(outcomes)
}

/// A complete table as its statement's outcome: its result, or [`DaxError::RowLimit`] when it
/// has [`MAX_STATEMENT_ROWS`] rows.
fn answered(table: ArrowTable, statement: &DaxQuery) -> Result<StatementOutcome, DaxError> {
    if table.rows.len() >= MAX_STATEMENT_ROWS {
        return Ok(StatementOutcome::Failed(DaxError::RowLimit {
            rows_returned: table.rows.len(),
            message: format!(
                "executeDaxQueries returns at most {MAX_STATEMENT_ROWS} rows per statement"
            ),
        }));
    }
    Ok(StatementOutcome::Answered(result(table, statement)?))
}

/// The error an error rowset holds and the line it points at; `None` for a table.
fn error_of(stream: &ArrowTable) -> Option<(DaxError, Option<usize>)> {
    let code = stream.field(ERROR_CODE)?;
    let message = stream.field(ERROR_MESSAGE)?;
    let row = stream.rows.first()?;
    let text = |i: usize| match row.get(i) {
        Some(DaxValue::String(s)) => Some(s.clone()),
        Some(DaxValue::Int64(n)) => Some(n.to_string()),
        _ => None,
    };
    let line = stream
        .field(START_LINE)
        .and_then(|i| match row.get(i) {
            Some(DaxValue::Int64(n)) => usize::try_from(*n).ok(),
            _ => None,
        })
        .filter(|line| *line > 0);
    let message = text(message).unwrap_or_else(|| "no message".to_owned());
    let message = strip_markup(&message.replace("<ccon>", "").replace("</ccon>", ""));
    Some((
        DaxError::Query {
            status: 200,
            code: Some("ArrowErrorRowset".to_owned()),
            message,
            engine_code: text(code),
        },
        line,
    ))
}

/// A table stream as the result of `statement`: its columns typed by the stream, and the
/// statement's declared types checked and applied.
fn result(stream: ArrowTable, statement: &DaxQuery) -> Result<DaxResult, DaxError> {
    for (column, _) in &statement.expected {
        if stream.field(column).is_none() {
            return Err(DaxError::UnknownColumn {
                column: column.clone(),
            });
        }
    }
    let declared: Vec<Option<DaxType>> = stream
        .fields
        .iter()
        .map(|f| {
            statement
                .expected
                .iter()
                .find(|(c, _)| *c == f.name)
                .map(|(_, t)| *t)
        })
        .collect();
    let mut rows = stream.rows;
    for (r, row) in rows.iter_mut().enumerate() {
        for ((value, field), declared) in row.iter_mut().zip(&stream.fields).zip(&declared) {
            if let Some(expected) = declared {
                *value = coerce(value, *expected).ok_or_else(|| DaxError::TypeMismatch {
                    column: field.name.clone(),
                    row: r,
                    expected: *expected,
                    found: format!("{value:?}"),
                })?;
            }
        }
    }
    let columns = stream
        .fields
        .into_iter()
        .zip(&declared)
        .map(|(f, declared)| DaxColumn {
            name: f.name,
            data_type: declared.unwrap_or(f.data_type),
            declared: true,
        })
        .collect();
    Ok(DaxResult {
        columns,
        rows,
        at_row_limit: false,
        request: RequestRecord::default(),
    })
}

/// A typed value as the declared type, when it is one: the conversions the JSON client makes
/// for a declared column (an integer as a double or a decimal, a whole double as an integer).
fn coerce(value: &DaxValue, expected: DaxType) -> Option<DaxValue> {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "checked to be exact"
    )]
    Some(match (value, expected) {
        (DaxValue::Blank, _) | (_, DaxType::Variant) => value.clone(),
        (DaxValue::Int64(_), DaxType::Int64)
        | (DaxValue::Double(_), DaxType::Double)
        | (DaxValue::Decimal(_), DaxType::Decimal)
        | (DaxValue::DateTime(_), DaxType::DateTime)
        | (DaxValue::Boolean(_), DaxType::Boolean)
        | (DaxValue::String(_), DaxType::String) => value.clone(),
        (DaxValue::Int64(n), DaxType::Double) if (*n as f64) as i64 == *n => {
            DaxValue::Double(*n as f64)
        }
        (DaxValue::Int64(n), DaxType::Decimal) => DaxValue::Decimal(format!("{n}.0")),
        (DaxValue::Double(x), DaxType::Int64)
            if x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0 =>
        {
            DaxValue::Int64(*x as i64)
        }
        (DaxValue::Decimal(text), DaxType::Double) => DaxValue::Double(text.parse().ok()?),
        _ => return None,
    })
}

/// Splits an error into its outcome for a request whose own error it is, for callers that
/// run statements one request each: every statement of the request has failed with it.
#[must_use]
pub fn all_failed(statements: usize, error: &DaxError) -> Vec<StatementOutcome> {
    (0..statements)
        .map(|_| StatementOutcome::Failed(DaxError::Unexpected(error.to_string())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arrow::ArrowField;

    fn table(columns: &[(&str, DaxType)], rows: Vec<Vec<DaxValue>>, complete: bool) -> ArrowTable {
        ArrowTable {
            fields: columns
                .iter()
                .map(|(n, t)| ArrowField {
                    name: (*n).to_owned(),
                    data_type: *t,
                })
                .collect(),
            rows,
            complete,
        }
    }

    fn ints(name: &str, values: &[i64]) -> ArrowTable {
        table(
            &[(name, DaxType::Int64)],
            values.iter().map(|v| vec![DaxValue::Int64(*v)]).collect(),
            true,
        )
    }

    /// An error rowset as the endpoint answers it, pointing at `line` (0: no position).
    fn error(message: &str, line: i64) -> ArrowTable {
        table(
            &[
                (ERROR_CODE, DaxType::String),
                (ERROR_MESSAGE, DaxType::String),
                (START_LINE, DaxType::Int64),
            ],
            vec![vec![
                DaxValue::String("-1".to_owned()),
                DaxValue::String(format!("Query ({line}, 1) <ccon>{message}</ccon>")),
                DaxValue::Int64(line),
            ]],
            true,
        )
    }

    fn queries(n: usize) -> Vec<DaxQuery> {
        (0..n)
            .map(|i| DaxQuery::new(format!("EVALUATE {i}")))
            .collect()
    }

    /// Statements on lines 3, 5, 7, ...: a `DEFINE` on lines 1 and 2, two lines each.
    fn lines(n: usize) -> Vec<usize> {
        (0..n).map(|i| 3 + 2 * i).collect()
    }

    fn shape(outcomes: &[StatementOutcome]) -> Vec<String> {
        outcomes
            .iter()
            .map(|o| match o {
                StatementOutcome::Answered(r) => format!("rows {}", r.rows.len()),
                StatementOutcome::Failed(DaxError::RowLimit { rows_returned, .. }) => {
                    format!("row limit at {rows_returned}")
                }
                StatementOutcome::Failed(DaxError::Query { message, .. }) => {
                    format!("failed: {message}")
                }
                StatementOutcome::Failed(e) => format!("failed: {e}"),
                StatementOutcome::NotReached => "not reached".to_owned(),
            })
            .collect()
    }

    fn run(streams: Vec<ArrowTable>, n: usize) -> Vec<String> {
        shape(&split(streams, &queries(n), &lines(n)).unwrap())
    }

    #[test]
    fn each_table_answers_its_statement() {
        let out = run(vec![ints("[a]", &[1, 2]), ints("[b]", &[])], 2);
        assert_eq!(out, ["rows 2", "rows 0"]);
    }

    #[test]
    fn a_run_time_error_is_the_statement_it_points_into() {
        // A guard in statement 2 of 3: statement 1's table, statement 2's rows before the
        // error (none), the error on statement 2's line, nothing after.
        let out = run(
            vec![ints("[a]", &[1]), ints("[n]", &[]), error("guard", 5)],
            3,
        );
        assert_eq!(out, ["rows 1", "failed: Query (5, 1) guard", "not reached"]);
        // An error late in a statement's rows: the rows before it are discarded.
        let partial = ints("[n]", &[1, 2, 3]);
        let out = run(vec![ints("[a]", &[1]), partial, error("late", 6)], 2);
        assert_eq!(out, ["rows 1", "failed: Query (6, 1) late"]);
        // Pointing past the last table's statement: that table may be cut short, so it and
        // every later statement are issued again alone.
        let out = run(vec![ints("[a]", &[1]), error("guard", 5)], 3);
        assert_eq!(out, ["not reached", "not reached", "not reached"]);
    }

    #[test]
    fn an_error_before_any_table_fails_no_one_statement() {
        // A syntax error, or an error the engine folds as a constant: no tables at all, and a
        // line that may be the next statement's. Each statement is issued again alone.
        let out = run(vec![error("syntax", 5)], 3);
        assert_eq!(out, ["not reached", "not reached", "not reached"]);
        let one = split(vec![error("syntax", 3)], &queries(1), &[3]).unwrap();
        assert_eq!(shape(&one), ["failed: Query (3, 1) syntax"]);
    }

    #[test]
    fn an_error_in_the_define_is_not_attributed() {
        // A measure, or a query-level variable, used by statement 2: its rows before the
        // error came; statement 2 or 3 could have raised it.
        let out = run(
            vec![ints("[a]", &[1]), ints("[n]", &[]), error("measure", 1)],
            3,
        );
        assert_eq!(out, ["rows 1", "not reached", "not reached"]);
        let out = run(vec![error("measure", 0)], 2);
        assert_eq!(out, ["not reached", "not reached"]);
        // The last table that came may be cut short by the error: not reached either.
        let out = run(vec![ints("[a]", &[1]), error("measure", 1)], 2);
        assert_eq!(out, ["not reached", "not reached"]);
        // The one statement it can be is its own.
        let out = run(
            vec![ints("[a]", &[1]), ints("[b]", &[]), error("measure", 1)],
            2,
        );
        assert_eq!(out, ["rows 1", "failed: Query (1, 1) measure"]);
        let one = split(vec![error("measure", 1)], &queries(1), &[1]).unwrap();
        assert_eq!(shape(&one), ["failed: Query (1, 1) measure"]);
    }

    #[test]
    fn a_table_at_the_row_limit_is_not_complete() {
        let rows = vec![vec![DaxValue::Int64(1)]; MAX_STATEMENT_ROWS];
        let full = table(&[("[a]", DaxType::Int64)], rows, true);
        let out = run(vec![full, ints("[b]", &[1, 2])], 2);
        assert_eq!(out, ["row limit at 1000000", "rows 2"]);
    }

    #[test]
    fn answers_that_do_not_fit_the_statements_are_errors() {
        let fails = |streams: Vec<ArrowTable>, n: usize| split(streams, &queries(n), &lines(n));
        assert!(fails(vec![ints("[a]", &[1])], 2).is_err());
        assert!(fails(vec![ints("[a]", &[1]), ints("[b]", &[1])], 1).is_err());
        assert!(fails(vec![error("x", 3), ints("[a]", &[1])], 2).is_err());
        assert!(fails(vec![ints("[a]", &[1]), ints("[b]", &[1]), error("x", 3)], 2).is_err());
        let mut cut = ints("[a]", &[1, 2]);
        cut.complete = false;
        assert!(fails(vec![cut], 1).is_err());
        assert!(split(vec![ints("[a]", &[1])], &queries(1), &[]).is_err());
        assert!(split(vec![], &queries(2), &[3, 3]).is_err());
    }

    #[test]
    fn declared_types_apply_to_their_statement() {
        let query = DaxQuery::new("EVALUATE").expect("[a]", DaxType::Double);
        let out = split(vec![ints("[a]", &[2])], &[query], &[1]).unwrap();
        let StatementOutcome::Answered(result) = &out[0] else {
            panic!("answered");
        };
        assert_eq!(result.rows[0][0], DaxValue::Double(2.0));
        assert_eq!(result.columns[0].data_type, DaxType::Double);
        let missing = DaxQuery::new("EVALUATE").expect("[z]", DaxType::Double);
        assert!(split(vec![ints("[a]", &[2])], &[missing], &[1]).is_err());
        let wrong = DaxQuery::new("EVALUATE").expect("[a]", DaxType::String);
        assert!(split(vec![ints("[a]", &[2])], &[wrong], &[1]).is_err());
    }
}
