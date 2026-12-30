//! Live mode of the render gates.
//!
//! The app's fixture build, opened as `fixture.html?data=live`, sends each query's name and DAX to
//! [`LIVE_ENDPOINT`] on its own origin. The harness's server answers there with a
//! [`LiveEndpoint`]: it accepts a query only when its name is one of the app's query modules and the
//! SHA-256 of its text equals that of the module's `.dax` file, runs it with a [`QueryRunner`] (the
//! tool's own client, supplied by the caller) and returns the result in the shape the app reads.
//! The page never holds a token and the endpoint runs nothing the app does not ship.
//!
//! [`live_data`] then checks, per query and field, that the live result carries Tableau's values in
//! the column the app's query module reads them from: the mismatch between a module's fields and
//! its query's result columns that neither the data path nor fixture mode can see alone.
//!
//! Queries with parameter slots (`{{name}}` in the text) would arrive bound, with a text that differs
//! from the file's; the endpoint rejects them until slots are supported.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rfm_ir::app::{AppInput, QueryFieldType};
use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, GateOutcome, LiveCallRecord, LiveCallStatus,
    LiveDataReport, LiveField, LiveQuery, NotEvaluableReason, Tolerance, temporal,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::canonical;
use super::serve::Api;
use crate::gates::g6::FRONTEND;

/// The path of the validation endpoint on the app's origin.
pub const LIVE_ENDPOINT: &str = "/__rfm/query";

/// Runs one query on the semantic model for the validation endpoint.
pub trait QueryRunner: Send + Sync {
    /// Runs `dax` and returns its complete result.
    ///
    /// # Errors
    ///
    /// A message for humans, without secrets or environment identifiers.
    fn run(&self, dax: &str) -> Result<LiveTable, String>;

    /// As [`QueryRunner::run`], saying whether a failure was the model refusing the caller's
    /// request rate (HTTP 429) after the runner's own retries, which is not the app's fault.
    ///
    /// # Errors
    ///
    /// As [`QueryRunner::run`].
    fn run_call(&self, dax: &str) -> Result<LiveTable, RunFailure> {
        self.run(dax).map_err(|message| RunFailure {
            message,
            throttled: false,
        })
    }

    /// As [`QueryRunner::run_call`], with what the call cost besides the answering attempt.
    ///
    /// # Errors
    ///
    /// As [`QueryRunner::run`].
    fn run_costed(&self, dax: &str) -> (Result<LiveTable, RunFailure>, CallCost) {
        let result = self.run_call(dax);
        let throttled = result.as_ref().is_err_and(|f| f.throttled);
        (
            result,
            CallCost {
                throttled,
                ..CallCost::default()
            },
        )
    }
}

/// What one call cost besides the attempt that answered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CallCost {
    /// The model refused an attempt for the caller's request rate (HTTP 429) before the answer:
    /// the call's time is the wait, not the query's.
    pub throttled: bool,
    /// Milliseconds on refused attempts and the waits after them.
    pub retry_ms: u64,
    /// Milliseconds the call waited for the process's request quota before anything was sent.
    pub quota_wait_ms: u64,
}

/// Why a [`QueryRunner`] returned no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFailure {
    /// For humans, without secrets or environment identifiers.
    pub message: String,
    /// The model refused the call for the caller's request rate, and retrying ran out.
    pub throttled: bool,
}

/// What became of one query the app sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CallStatus {
    /// The runner answered: a result or the query's own error.
    #[default]
    Answered,
    /// The model refused the call for the caller's request rate, and retrying ran out.
    Throttled,
    /// The runner was still waiting for the model when the calls were read.
    Unanswered,
}

/// A query result as the app reads it: columns named as the service returns them (`[name]`), and
/// JSON values (numbers, strings, booleans, `null` for blank; dates as ISO 8601 text without zone).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveTable {
    /// Column names, in result order.
    pub columns: Vec<String>,
    /// Rows, each with one value per column.
    pub rows: Vec<Vec<Value>>,
}

impl LiveTable {
    /// The table in the app's `TabularResult` shape.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "columns": self.columns.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
            "rows": self.rows,
        })
    }
}

/// One query the app sent the endpoint.
#[derive(Debug, Clone)]
pub struct LiveCall {
    /// The query module's name.
    pub query: String,
    /// Time spent in the runner (so far, when unanswered).
    pub elapsed: Duration,
    /// The result, or why there is none.
    pub result: Result<LiveTable, String>,
    /// Whether the runner answered, the model throttled the call, or the answer is still coming.
    pub status: CallStatus,
    /// What the call cost besides its answering attempt.
    pub cost: CallCost,
}

/// Why the endpoint could not be set up.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LiveError {
    /// The app's query files could not be read.
    #[error("cannot read the app's queries in {path}: {source}")]
    Queries {
        /// The directory, relative to the app.
        path: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
}

/// The validation endpoint for one generated app.
pub struct LiveEndpoint {
    allowed: BTreeMap<String, String>,
    runner: Arc<dyn QueryRunner>,
    calls: Mutex<Vec<LiveCall>>,
    /// Calls received and not yet answered: id → query name, received at.
    running: Mutex<BTreeMap<u64, (String, Instant)>>,
    next: AtomicU64,
    answered: AtomicU64,
}

impl std::fmt::Debug for LiveEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveEndpoint")
            .field("allowed", &self.allowed)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    name: String,
    dax: String,
}

impl LiveEndpoint {
    /// An endpoint that accepts the queries of the app at `app`
    /// (`packages/frontend/src/queries/<name>.dax`) and runs them with `runner`.
    ///
    /// # Errors
    ///
    /// [`LiveError::Queries`] when the query directory cannot be read.
    pub fn for_app(app: &Path, runner: Arc<dyn QueryRunner>) -> Result<Self, LiveError> {
        let relative = format!("{FRONTEND}/src/queries");
        let error = |source| LiveError::Queries {
            path: relative.clone(),
            source,
        };
        let mut allowed = BTreeMap::new();
        for entry in std::fs::read_dir(app.join(&relative)).map_err(error)? {
            let path = entry.map_err(error)?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("dax") {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let text = std::fs::read(&path).map_err(error)?;
            allowed.insert(name.to_owned(), sha256(&text));
        }
        Ok(Self::new(allowed, runner))
    }

    /// An endpoint that accepts exactly the given queries: name → SHA-256 of the text, lowercase
    /// hex.
    #[must_use]
    pub fn new(allowed: BTreeMap<String, String>, runner: Arc<dyn QueryRunner>) -> Self {
        Self {
            allowed,
            runner,
            calls: Mutex::new(Vec::new()),
            running: Mutex::new(BTreeMap::new()),
            next: AtomicU64::new(0),
            answered: AtomicU64::new(0),
        }
    }

    /// Whether a call is with the runner now: an answer known to be coming.
    #[must_use]
    pub fn answering(&self) -> bool {
        !self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }

    /// How many times a call was received or answered so far: it changes whenever the endpoint
    /// makes progress, which a page waiting on it is waited for.
    #[must_use]
    pub fn activity(&self) -> u64 {
        self.next.load(Ordering::Relaxed) + self.answered.load(Ordering::Relaxed)
    }

    /// The accepted queries: name → SHA-256 of the text.
    #[must_use]
    pub const fn allowed(&self) -> &BTreeMap<String, String> {
        &self.allowed
    }

    /// Every query answered so far, in order, then those still with the runner.
    #[must_use]
    pub fn calls(&self) -> Vec<LiveCall> {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let mut calls = self
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        calls.extend(unanswered(&running));
        calls
    }

    /// Removes and returns every query answered so far, then lists those still with the runner
    /// (which are recorded when their answer comes).
    pub fn take_calls(&self) -> Vec<LiveCall> {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let mut calls =
            std::mem::take(&mut *self.calls.lock().unwrap_or_else(PoisonError::into_inner));
        calls.extend(unanswered(&running));
        calls
    }

    /// Answers one request: the request's `Origin` (if any) must be the server's own; the body is
    /// `{ "name", "dax" }`.
    #[must_use]
    pub fn handle(
        &self,
        request_origin: Option<&str>,
        origin: &str,
        body: &[u8],
    ) -> (u16, &'static str, Vec<u8>) {
        const TEXT: &str = "text/plain; charset=utf-8";
        if request_origin.is_some_and(|o| o != origin) {
            return (403, TEXT, b"cross-origin request".to_vec());
        }
        let Ok(request) = serde_json::from_slice::<Request>(body) else {
            return (400, TEXT, b"expected {\"name\", \"dax\"}".to_vec());
        };
        let Some(expected) = self.allowed.get(&request.name) else {
            return (403, TEXT, b"not a query of this app".to_vec());
        };
        if sha256(request.dax.as_bytes()) != *expected {
            return (
                403,
                TEXT,
                format!("the text of query {} is not the app's", request.name).into_bytes(),
            );
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, (request.name.clone(), started));
        let (result, cost) = self.runner.run_costed(&request.dax);
        let elapsed = started.elapsed();
        let (response, status) = match &result {
            Ok(table) => (
                (
                    200,
                    "application/json",
                    table.to_json().to_string().into_bytes(),
                ),
                CallStatus::Answered,
            ),
            Err(failure) => (
                (502, TEXT, failure.message.clone().into_bytes()),
                if failure.throttled {
                    CallStatus::Throttled
                } else {
                    CallStatus::Answered
                },
            ),
        };
        // Recorded and taken out of the running set under one lock, so that a reader sees each
        // call exactly once.
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(LiveCall {
                query: request.name,
                elapsed,
                result: result.map_err(|f| f.message),
                status,
                cost,
            });
        running.remove(&id);
        drop(running);
        self.answered.fetch_add(1, Ordering::Relaxed);
        response
    }

    /// The request floor: `runs` times the trivial query `EVALUATE {1}` through the same runner,
    /// in milliseconds; failed runs are left out. Not recorded as calls.
    #[must_use]
    pub fn floor(&self, runs: u32) -> Vec<f64> {
        (0..runs)
            .filter_map(|_| {
                let started = Instant::now();
                self.runner
                    .run("EVALUATE {1}")
                    .ok()
                    .map(|_| started.elapsed().as_secs_f64() * 1000.0)
            })
            .collect()
    }

    /// The endpoint as an API of the static server.
    pub(crate) fn api(self: &Arc<Self>) -> Api {
        let endpoint = Arc::clone(self);
        Api {
            path: LIVE_ENDPOINT,
            handle: Arc::new(move |request_origin, origin, body| {
                endpoint.handle(request_origin, origin, body)
            }),
        }
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The calls with the runner now, as [`CallStatus::Unanswered`] calls.
fn unanswered(running: &BTreeMap<u64, (String, Instant)>) -> Vec<LiveCall> {
    running
        .values()
        .map(|(query, received)| {
            let elapsed = received.elapsed();
            LiveCall {
                query: query.clone(),
                elapsed,
                result: Err(format!(
                    "the app sent query {query}; the model had not answered it after {:.0} s \
                     when the page was read",
                    elapsed.as_secs_f64()
                )),
                status: CallStatus::Unanswered,
                cost: CallCost::default(),
            }
        })
        .collect()
}

/// The live-data check: for each query of the app, the first answer the endpoint gave against
/// Tableau's rows (the app's fixtures), field by field. A field passes when the result has the
/// column the module reads it from and that column's values, as a multiset, equal Tableau's values
/// of the field. A query the model throttled, or had not answered when the page was read, is not
/// evaluable and says so; only a query the app never sent is reported as not sent.
#[must_use]
pub fn live_data(input: &AppInput, calls: &[LiveCall]) -> LiveDataReport {
    live_data_with_coordinates(input, calls, &BTreeMap::new())
}

/// Checks live data, comparing only presence for the run-proven coordinate pair.
#[must_use]
pub fn live_data_with_coordinates(
    input: &AppInput,
    calls: &[LiveCall],
    coordinates: &BTreeMap<String, super::GeneratedCoordinates>,
) -> LiveDataReport {
    if let Err(error) = input.check_pages() {
        return LiveDataReport {
            app: input.app.package.clone(),
            outcome: GateOutcome::NotEvaluable,
            not_evaluable: Some(AppNotEvaluable {
                reason: AppNotEvaluableReason::NoRender,
                message: error.to_string(),
            }),
            queries: Vec::new(),
            calls: Vec::new(),
        };
    }
    let queries: Vec<LiveQuery> = input
        .queries
        .iter()
        .map(|query| {
            let mut out = LiveQuery {
                query: query.name.clone(),
                outcome: GateOutcome::NotEvaluable,
                not_evaluable: None,
                error: None,
                rows: 0,
                expected_rows: 0,
                fields: Vec::new(),
            };
            let fixture = input.fixtures.iter().find(|f| f.query == query.name);
            let grains: Vec<&str> = input
                .sheets
                .iter()
                .filter(|s| s.query == query.name)
                .filter_map(|s| s.chart.as_ref()?.grain.as_deref())
                .collect();
            out.expected_rows = fixture.map_or(0, |f| f.rows.len() as u64);
            if query.dax.is_none() {
                out.not_evaluable = Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::NotPlanned,
                    message: format!(
                        "query {} has no DAX yet: its worksheet is not planned, and the app \
                         sends nothing for it",
                        query.name
                    ),
                });
                return out;
            }
            let mine = || calls.iter().filter(|c| c.query == query.name);
            let call = [
                CallStatus::Answered,
                CallStatus::Throttled,
                CallStatus::Unanswered,
            ]
            .into_iter()
            .find_map(|status| mine().find(|c| c.status == status));
            let Some(call) = call else {
                let (reason, why) = if closed(input, &query.name) {
                    let why = ": its worksheet is not on the page when it opens";
                    (AppNotEvaluableReason::NoReference, why)
                } else {
                    (AppNotEvaluableReason::NoRender, "")
                };
                out.not_evaluable = Some(AppNotEvaluable {
                    reason,
                    message: format!("the app did not send query {}{why}", query.name),
                });
                return out;
            };
            let table = match (&call.result, call.status) {
                (Ok(table), _) => table,
                (Err(message), CallStatus::Answered) => {
                    out.outcome = GateOutcome::Fail;
                    out.error = Some(message.clone());
                    return out;
                }
                (Err(message), CallStatus::Throttled) => {
                    out.not_evaluable = Some(AppNotEvaluable {
                        reason: AppNotEvaluableReason::Throttled,
                        message: format!("throttled: {message}"),
                    });
                    return out;
                }
                (Err(message), CallStatus::Unanswered) => {
                    out.not_evaluable = Some(AppNotEvaluable {
                        reason: AppNotEvaluableReason::Unanswered,
                        message: message.clone(),
                    });
                    return out;
                }
            };
            out.rows = table.rows.len() as u64;
            let Some(fixture) = fixture else {
                out.not_evaluable = Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::NoReference,
                    message: format!("no Tableau rows for query {}", query.name),
                });
                return out;
            };
            // The fixture says whether Tableau's rows are known, by the rule G1 applies
            // (`g1::oracle_summary`): empty rows without `missing` are a view with no data.
            if let Some(missing) = &fixture.missing {
                out.not_evaluable = Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::DataNotCaptured,
                    message: format!(
                        "Tableau's rows for query {} are not known ({}: {}); the query ran and \
                         returned {} rows",
                        query.name, missing.reason, missing.message, out.rows
                    ),
                });
                return out;
            }
            let hold = coordinates.get(&query.name).filter(|axes| {
                let presence = |columns: &[String], rows: &[Vec<Value>], column: &str| {
                    let at = columns.iter().position(|c| c == column)?;
                    if columns.iter().filter(|c| *c == column).count() != 1 {
                        return None;
                    }
                    let mut counts = [0usize; 2];
                    for row in rows {
                        counts[usize::from(super::coordinate_present(row.get(at))?)] += 1;
                    }
                    Some(counts)
                };
                axes.axes.iter().all(|(key, _)| {
                    let Some(field) = query.fields.iter().find(|f| f.key == *key) else {
                        return false;
                    };
                    fixture.knows(&field.column)
                        && fixture.unjudged_rows(&field.column).is_empty()
                        && presence(&table.columns, &table.rows, &field.column).is_some_and(|p| {
                            presence(&fixture.columns, &fixture.rows, &field.column) == Some(p)
                        })
                })
            });
            for field in &query.fields {
                // The grain column is the planner's own (which pane a row is at); the fixture's
                // grain is the assembler's attribution of Tableau's rows, not Tableau's: G1
                // compares no such column, and neither does this check.
                if grains.contains(&field.key.as_str()) {
                    continue;
                }
                let live = table.columns.iter().position(|c| *c == field.column);
                let tableau = fixture
                    .columns
                    .iter()
                    .position(|c| *c == field.column)
                    .filter(|_| fixture.knows(&field.column));
                // A result without rows may come back without columns, and a view without data
                // (known, since `missing` is absent) carries none: either column is then empty,
                // not missing.
                let live_empty = table.rows.is_empty() && table.columns.is_empty();
                let tableau_empty = fixture.rows.is_empty();
                let values = |rows: &[Vec<Value>], at: Option<usize>| -> Vec<Value> {
                    at.map_or_else(Vec::new, |at| {
                        rows.iter()
                            .map(|r| decoded(r.get(at), field.value_type))
                            .collect()
                    })
                };
                let (outcome, message) = match (live, tableau) {
                    (Some(_), Some(_)) if hold.is_some_and(|axes| axes.has(&field.key)) => (
                        GateOutcome::NotEvaluable,
                        Some(
                            "Generated coordinate number not compared; availability matches".into(),
                        ),
                    ),
                    (None, _) if !live_empty => (
                        GateOutcome::Fail,
                        Some(format!("the result has no column {}", field.column)),
                    ),
                    (_, None) if !tableau_empty => (
                        GateOutcome::NotEvaluable,
                        Some(format!("Tableau's rows do not carry {}", field.column)),
                    ),
                    (live, tableau) => compare_padded(
                        values(&table.rows, live),
                        values(&fixture.rows, tableau),
                        fixture.unjudged_rows(&field.column),
                    ),
                };
                out.fields.push(LiveField {
                    field: field.key.clone(),
                    column: field.column.clone(),
                    outcome,
                    message,
                });
            }
            let fields = out.fields.iter().map(|f| (f.outcome, None));
            let (outcome, empty) = super::combine(fields, "the query has no field");
            out.outcome = outcome;
            if let Some(axes) = hold {
                let absent: Vec<_> = out
                    .fields
                    .iter()
                    .filter(|f| f.outcome == GateOutcome::NotEvaluable && !axes.has(&f.field))
                    .map(|f| f.column.as_str())
                    .collect();
                let equal = out
                    .fields
                    .iter()
                    .filter(|f| f.outcome == GateOutcome::Pass)
                    .count();
                let mut coverage = format!(
                    "{equal} other fields compared and equal; coordinate availability agrees \
                     over {} rows",
                    out.rows
                );
                if !absent.is_empty() {
                    coverage.push_str(&format!("; no Tableau values for {}", absent.join(", ")));
                }
                out.not_evaluable = Some(axes.reason(&coverage));
            } else if out.outcome == GateOutcome::NotEvaluable {
                let (padded, unknown): (Vec<&LiveField>, Vec<&LiveField>) = out
                    .fields
                    .iter()
                    .filter(|f| f.outcome == GateOutcome::NotEvaluable)
                    .partition(|f| !fixture.unjudged_rows(&f.column).is_empty());
                let names = |fields: &[&LiveField]| {
                    fields
                        .iter()
                        .map(|f| f.column.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let compared = out.fields.len() - padded.len() - unknown.len();
                let cause = fixture.unjudged.as_ref().map(|u| u.cause.as_str());
                out.not_evaluable = Some(match (padded.is_empty(), unknown.is_empty(), cause) {
                    (true, true, _) => empty.unwrap_or(AppNotEvaluable {
                        reason: AppNotEvaluableReason::NoReference,
                        message: "no field of the query could be compared".to_owned(),
                    }),
                    (false, true, Some(cause)) => AppNotEvaluable {
                        reason: AppNotEvaluableReason::LayerNullUnconfirmed,
                        message: format!(
                            "{} not judged on layer padding: {cause}; {compared} of {} fields \
                             were compared and equal",
                            names(&padded),
                            out.fields.len()
                        ),
                    },
                    _ => AppNotEvaluable {
                        reason: AppNotEvaluableReason::DataNotCaptured,
                        message: format!(
                            "Tableau's rows do not carry {}{}; {compared} of {} fields were \
                             compared and equal",
                            names(&unknown),
                            if padded.is_empty() {
                                String::new()
                            } else {
                                format!(" ({} not judged on layer padding)", names(&padded))
                            },
                            out.fields.len()
                        ),
                    },
                });
            }
            out
        })
        .collect();
    let calls: Vec<LiveCallRecord> = calls.iter().map(LiveCall::record).collect();
    let (outcome, not_evaluable) = app_outcome(input, &queries, &calls);
    LiveDataReport {
        app: input.app.package.clone(),
        outcome,
        not_evaluable,
        queries,
        calls,
    }
}

/// Whether worksheets use `query` and all of them are closed when their pages open.
fn closed(input: &AppInput, query: &str) -> bool {
    let mut sheets = input.sheets.iter().filter(|s| s.query == query).peekable();
    sheets.peek().is_some() && sheets.all(|s| super::opens_closed(input, s))
}

/// The app's outcome over its queries. One that only closed worksheets use counts only if the app
/// sent it.
fn app_outcome(
    input: &AppInput,
    queries: &[LiveQuery],
    calls: &[LiveCallRecord],
) -> (GateOutcome, Option<AppNotEvaluable>) {
    super::combine(
        queries
            .iter()
            .filter(|q| !closed(input, &q.query) || calls.iter().any(|c| c.query == q.query))
            .map(|q| (q.outcome, q.not_evaluable.as_ref())),
        "the app has no query for a worksheet that is open when its page opens",
    )
}

impl LiveCall {
    /// The call as the live-data report records it.
    fn record(&self) -> LiveCallRecord {
        let (status, message) = match (&self.result, self.status) {
            (Ok(_), _) => (LiveCallStatus::Answered, None),
            (Err(message), CallStatus::Answered) => (LiveCallStatus::Failed, Some(message)),
            (Err(message), CallStatus::Throttled) => (LiveCallStatus::Throttled, Some(message)),
            (Err(message), CallStatus::Unanswered) => (LiveCallStatus::Unanswered, Some(message)),
        };
        LiveCallRecord {
            query: self.query.clone(),
            status,
            seconds: (self.elapsed.as_secs_f64() * 10.0).round() / 10.0,
            message: message.cloned(),
        }
    }
}

/// Whether gate G1's reason for leaving a worksheet unjudged (its serialized
/// [`NotEvaluableReason`]) lies in Tableau's reference rows rather than in the app or the model:
/// the live comparison against those same rows may then neither pass nor fail.
#[must_use]
pub fn reference_undecided(g1_reason: &str) -> bool {
    [
        NotEvaluableReason::ClockZoneUndecided,
        NotEvaluableReason::ClockStale,
        NotEvaluableReason::EmptyInTableau,
        NotEvaluableReason::RowLimited,
        NotEvaluableReason::InconsistentVisits,
        NotEvaluableReason::InvalidOracleData,
        NotEvaluableReason::StateNotCaptured,
        NotEvaluableReason::ScenarioFailed,
    ]
    .iter()
    .any(|r| r.as_str() == g1_reason)
}

/// The live check with each query in `held` (query name: G1's reason, which
/// [`reference_undecided`] accepts, and G1's message) not evaluable as
/// [`AppNotEvaluableReason::ReferenceUndecided`] where it had passed or failed: G1 does not judge
/// the rows it would rest on. Its fields keep what the comparison found. A generated-coordinate
/// hold keeps its reason and also records why G1 cannot judge a difference on those rows.
#[must_use]
pub fn held_by_g1(
    input: &AppInput,
    mut report: LiveDataReport,
    held: &BTreeMap<String, (String, String)>,
) -> LiveDataReport {
    for query in &mut report.queries {
        let Some((reason, message)) = held.get(&query.query) else {
            continue;
        };
        if query.outcome == GateOutcome::NotEvaluable {
            continue;
        }
        let found = match query.fields.iter().find(|f| f.outcome == GateOutcome::Fail) {
            Some(f) => format!(
                "the comparison differs on {}: {}",
                f.column,
                f.message.as_deref().unwrap_or("its values differ")
            ),
            None => "the compared fields agree".to_owned(),
        };
        query.outcome = GateOutcome::NotEvaluable;
        let detail = format!("G1 does not judge these rows ({reason}: {message}); {found}");
        if let Some(why) = query
            .not_evaluable
            .as_mut()
            .filter(|why| why.reason == AppNotEvaluableReason::GeneratedCoordinateNotCompared)
        {
            why.message.push(' ');
            why.message.push_str(&detail);
        } else {
            query.not_evaluable = Some(AppNotEvaluable {
                reason: AppNotEvaluableReason::ReferenceUndecided,
                message: detail,
            });
        }
    }
    let (outcome, not_evaluable) = app_outcome(input, &report.queries, &report.calls);
    report.outcome = outcome;
    report.not_evaluable = not_evaluable;
    report
}

/// A value as the app reads it for a field of the given type (the kit's `decodeValue`): a text
/// field shows a boolean or a number from the model as its text, a boolean as `True`/`False` as
/// Tableau writes it (and as the fixture holds it), so the model's `true` and Tableau's `"True"`
/// are the same value on the page.
fn decoded(value: Option<&Value>, value_type: QueryFieldType) -> Value {
    match (value, value_type) {
        (None, _) => Value::Null,
        (Some(Value::Bool(b)), QueryFieldType::String) => {
            Value::String(if *b { "True" } else { "False" }.to_owned())
        }
        (Some(Value::Number(n)), QueryFieldType::String) => {
            Value::String(match (n.as_i64(), n.as_f64()) {
                (Some(i), _) => i.to_string(),
                (None, Some(x)) if x.fract() == 0.0 && x.abs() < 1e15 => format!("{x:.0}"),
                _ => n.to_string(),
            })
        }
        // Tableau's summary data reports an exact date used as a discrete key as an integer
        // `yyyymmdd` (G1's rule for the `md` derivation): read as that day when it names one.
        (Some(Value::Number(n)), QueryFieldType::Date) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|x| x.fract() == 0.0).map(|x| x as i64))
            .and_then(integer_day)
            .map_or_else(|| Value::Number(n.clone()), Value::String),
        (Some(other), _) => other.clone(),
    }
}

/// The day an integer `yyyymmdd` names, as `yyyy-mm-dd`, if it names one.
fn integer_day(value: i64) -> Option<String> {
    if !(1_000_101..=99_991_231).contains(&value) {
        return None;
    }
    let text = format!(
        "{:04}-{:02}-{:02}",
        value / 10_000,
        value / 100 % 100,
        value % 100
    );
    temporal::parse_date(&text).map(|_| text)
}

/// Compares a live column with Tableau's as multisets, leaving out Tableau's cells in rows
/// `unjudged` (the fixture's layer padding no hover shows, by gate G1's layer-null rule). When the
/// whole columns differ but every judged cell of Tableau's is among the live ones and the live
/// column has one cell more per padded cell, the column is not judged: the app fills cells that
/// Tableau's summary data leaves null and no evidence says what Tableau draws there.
fn compare_padded(
    live: Vec<Value>,
    tableau: Vec<Value>,
    unjudged: &[usize],
) -> (GateOutcome, Option<String>) {
    let whole = compare_column(live.iter().cloned(), tableau.iter().cloned());
    if unjudged.is_empty() || whole.0 == GateOutcome::Pass {
        return whole;
    }
    let listed = tableau.len();
    let judged: Vec<Value> = tableau
        .into_iter()
        .enumerate()
        .filter(|(i, _)| unjudged.binary_search(i).is_err())
        .map(|(_, v)| v)
        .collect();
    let padded = listed - judged.len();
    let mut counts: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for value in &live {
        counts.entry(canonical(value)).or_default().0 += 1;
    }
    for value in &judged {
        counts.entry(canonical(value)).or_default().1 += 1;
    }
    let contained = counts.values().all(|(l, t)| l >= t);
    if contained && live.len() == judged.len() + padded {
        return (
            GateOutcome::NotEvaluable,
            Some(format!(
                "{padded} of Tableau's cells are layer padding no hover shows (not judged); the \
                 other {} are among the model's values",
                judged.len()
            )),
        );
    }
    whole
}

/// Compares two columns as multisets of canonical values. Numbers that differ only within G1's
/// default tolerance ([`Tolerance::default`]) are the same value: each side's numbers left
/// unmatched by their canonical text are paired in increasing order.
fn compare_column(
    live: impl Iterator<Item = Value>,
    tableau: impl Iterator<Item = Value>,
) -> (GateOutcome, Option<String>) {
    let mut counts: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    let mut numbers: BTreeMap<String, f64> = BTreeMap::new();
    let mut count = |value: Value, live: bool| {
        let key = canonical(&value);
        if let Some(x) = value.as_f64().filter(|x| x.is_finite()) {
            numbers.insert(key.clone(), x);
        }
        let entry = counts.entry(key).or_default();
        if live {
            entry.0 += 1;
        } else {
            entry.1 += 1;
        }
    };
    live.for_each(|v| count(v, true));
    tableau.for_each(|v| count(v, false));
    within_tolerance(&mut counts, &numbers);
    let differing: Vec<(&String, &(i64, i64))> =
        counts.iter().filter(|(_, (l, t))| l != t).collect();
    if differing.is_empty() {
        return (GateOutcome::Pass, None);
    }
    let only_live = differing.iter().find(|(_, (l, t))| l > t).map(|(v, _)| *v);
    let only_tableau = differing.iter().find(|(_, (l, t))| t > l).map(|(v, _)| *v);
    let mut message = format!("{} distinct values differ in count", differing.len());
    if let Some(v) = only_tableau {
        message.push_str(&format!("; Tableau shows {v} more often"));
    }
    if let Some(v) = only_live {
        message.push_str(&format!("; the model returns {v} more often"));
    }
    (GateOutcome::Fail, Some(message))
}

/// Pairs the numbers one side holds more often than the other with those the other side holds
/// more often, in increasing order, where [`Tolerance::default`] accepts them, and counts each
/// pair as agreeing.
fn within_tolerance(counts: &mut BTreeMap<String, (i64, i64)>, numbers: &BTreeMap<String, f64>) {
    let surplus = |live: bool| {
        let mut out: Vec<(f64, String)> = Vec::new();
        for (key, (l, t)) in counts.iter() {
            let extra = if live { l - t } else { t - l };
            if let Some(&x) = numbers.get(key) {
                for _ in 0..extra.max(0) {
                    out.push((x, key.clone()));
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    };
    let (live, tableau) = (surplus(true), surplus(false));
    let tolerance = Tolerance::default();
    let (mut i, mut j) = (0, 0);
    let mut paired = Vec::new();
    while i < live.len() && j < tableau.len() {
        if tolerance.accepts(live[i].0, tableau[j].0) {
            paired.push((i, j));
            i += 1;
            j += 1;
        } else if live[i].0 < tableau[j].0 {
            i += 1;
        } else {
            j += 1;
        }
    }
    for (i, j) in paired {
        if let Some(entry) = counts.get_mut(&live[i].1) {
            entry.0 -= 1;
        }
        if let Some(entry) = counts.get_mut(&tableau[j].1) {
            entry.1 -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;

    impl QueryRunner for Echo {
        fn run(&self, dax: &str) -> Result<LiveTable, String> {
            Ok(LiveTable {
                columns: vec!["[n]".into()],
                rows: vec![vec![json!(dax.len())]],
            })
        }
    }

    fn endpoint() -> LiveEndpoint {
        LiveEndpoint::new(
            BTreeMap::from([("totals".to_owned(), sha256(b"EVALUATE {1}\n"))]),
            Arc::new(Echo),
        )
    }

    #[test]
    fn runs_only_the_apps_queries_with_their_exact_text_from_the_same_origin() {
        let e = endpoint();
        let me = "http://127.0.0.1:1";
        let ok = e.handle(Some(me), me, br#"{"name":"totals","dax":"EVALUATE {1}\n"}"#);
        assert_eq!(ok.0, 200);
        assert_eq!(
            String::from_utf8(ok.2).unwrap(),
            r#"{"columns":[{"name":"[n]"}],"rows":[[13]]}"#
        );
        let changed = e.handle(None, me, br#"{"name":"totals","dax":"EVALUATE {2}\n"}"#);
        assert_eq!(changed.0, 403);
        let unknown = e.handle(None, me, br#"{"name":"other","dax":"EVALUATE {1}\n"}"#);
        assert_eq!(unknown.0, 403);
        let foreign = e.handle(
            Some("http://evil.test"),
            me,
            br#"{"name":"totals","dax":"EVALUATE {1}\n"}"#,
        );
        assert_eq!(foreign.0, 403);
        assert_eq!(e.handle(None, me, b"{}").0, 400);
        let calls = e.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].query, "totals");
    }

    fn golden() -> AppInput {
        serde_json::from_str(include_str!(
            "../../../../assemble/tests/golden/app-input.json"
        ))
        .expect("golden assembly input")
    }

    /// Every query answered with exactly Tableau's rows.
    fn answers(input: &AppInput) -> Vec<LiveCall> {
        input
            .fixtures
            .iter()
            .map(|f| LiveCall {
                query: f.query.clone(),
                elapsed: Duration::ZERO,
                result: Ok(LiveTable {
                    columns: f.columns.clone(),
                    rows: f.rows.clone(),
                }),
                status: CallStatus::Answered,
                cost: CallCost::default(),
            })
            .collect()
    }

    #[test]
    fn an_unsent_query_for_a_closed_chart_has_no_opening_reference() {
        use rfm_ir::app::{FollowedParameter, ToggleState, ZoneRender};
        use rfm_ir::plan::Literal;

        let mut input = golden();
        let chart = input
            .sheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .unwrap();
        let (sheet, name) = (chart.id.clone(), chart.query.clone());
        let page = &mut input.dashboards[0];
        let zone = page
            .zones
            .iter_mut()
            .find(|z| matches!(&z.content, ZoneRender::Sheet { sheet: id, .. } if id == &sheet))
            .unwrap();
        zone.shown_by = Some("regionShown".to_owned());
        page.toggles.push(ToggleState {
            name: "regionShown".to_owned(),
            button: None,
            follows: Some(FollowedParameter {
                input: "breakdown".to_owned(),
                values: vec![Literal::String {
                    value: "Segment".to_owned(),
                }],
            }),
            initially_shown: false,
        });
        let mut calls = answers(&input);
        let opened = live_data(&input, &calls).outcome;
        assert_eq!(opened, GateOutcome::Pass);
        let mut refused = answers(&input);
        refused.iter_mut().find(|c| c.query == name).unwrap().result =
            Err("no such column".to_owned());
        assert_eq!(
            live_data(&input, &refused).outcome,
            GateOutcome::Fail,
            "a query the app sent is judged"
        );
        calls.retain(|c| c.query != name);
        let reason = |input: &AppInput| {
            query(&live_data(input, &calls), &name)
                .not_evaluable
                .as_ref()
                .unwrap()
                .reason
        };
        assert_eq!(reason(&input), AppNotEvaluableReason::NoReference);
        assert_eq!(
            live_data(&input, &calls).outcome,
            opened,
            "a closed chart is left out"
        );
        assert_eq!(
            held_by_g1(&input, live_data(&input, &calls), &BTreeMap::new()).outcome,
            opened,
            "also in the report a run writes, after G1's holds"
        );

        // The chart also stands open: beside the closed zone, on another page, or as a second
        // worksheet of the same query. The page must then send it.
        let is_chart = |z: &&rfm_ir::app::ZoneModule| matches!(&z.content, ZoneRender::Sheet { sheet: id, .. } if id == &sheet);
        let mut open = input.dashboards[0]
            .zones
            .iter()
            .find(is_chart)
            .unwrap()
            .clone();
        open.shown_by = None;
        for page in [0, 1] {
            let mut input = input.clone();
            input.dashboards[page].zones.push(open.clone());
            assert_eq!(
                reason(&input),
                AppNotEvaluableReason::NoRender,
                "page {page}"
            );
        }
        let mut twin = input.clone();
        twin.sheets
            .iter_mut()
            .find(|s| s.name == "Totals")
            .unwrap()
            .query = name.clone();
        assert_eq!(reason(&twin), AppNotEvaluableReason::NoRender);

        input.dashboards[0]
            .toggles
            .last_mut()
            .unwrap()
            .initially_shown = true;
        assert_eq!(reason(&input), AppNotEvaluableReason::NoRender);
        assert_ne!(
            live_data(&input, &calls).outcome,
            GateOutcome::Pass,
            "an open chart the app did not ask for counts"
        );
    }

    #[test]
    fn generated_coordinate_numbers_are_not_compared_for_an_outline() {
        let mut input = golden();
        let fixture = &mut input.fixtures[0];
        let name = fixture.query.clone();
        let module = input.queries.iter_mut().find(|q| q.name == name).unwrap();
        for key in ["latitude", "longitude"] {
            let mut field = module.fields[0].clone();
            key.clone_into(&mut field.key);
            key.clone_into(&mut field.column);
            field.value_type = QueryFieldType::Number;
            module.fields.push(field);
            fixture.columns.push(key.to_owned());
            for row in &mut fixture.rows {
                row.push(json!(12.5));
            }
        }
        let mut calls = answers(&input);
        let table = calls[0].result.as_mut().unwrap();
        for row in &mut table.rows {
            let n = row.len();
            row[n - 2..].clone_from_slice(&[json!(12), json!(13)]);
        }
        let hold = BTreeMap::from([(
            name.clone(),
            super::super::GeneratedCoordinates {
                axes: [
                    ("latitude".into(), "[geo].[lat]".into()),
                    ("longitude".into(), "[geo].[lon]".into()),
                ],
            },
        )]);
        assert_eq!(
            query(&live_data(&input, &calls), &name).outcome,
            GateOutcome::Fail
        );
        let report = live_data_with_coordinates(&input, &calls, &hold);
        let checked = query(&report, &name);
        assert_eq!(checked.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            checked
                .fields
                .iter()
                .filter(|f| f.outcome != GateOutcome::Pass)
                .map(|f| (f.field.as_str(), f.outcome))
                .collect::<Vec<_>>(),
            [
                ("latitude", GateOutcome::NotEvaluable),
                ("longitude", GateOutcome::NotEvaluable),
            ]
        );
        assert!(
            checked
                .fields
                .iter()
                .any(|f| f.outcome == GateOutcome::Pass)
        );
        let why = checked.not_evaluable.as_ref().unwrap();
        assert_eq!(
            why.reason,
            AppNotEvaluableReason::GeneratedCoordinateNotCompared
        );
        assert!(why.message.contains("[geo].[lat]") && why.message.contains("[geo].[lon]"));
        let broken = |edit: fn(&mut LiveTable)| {
            let mut changed = calls.clone();
            edit(changed[0].result.as_mut().unwrap());
            query(&live_data_with_coordinates(&input, &changed, &hold), &name).outcome
        };
        assert_eq!(
            broken(|t| t.rows[0][0] = json!("wrong business value")),
            GateOutcome::Fail,
            "another field must still fail while the coordinates are held"
        );
        let mut wrong = calls.clone();
        wrong[0].result.as_mut().unwrap().rows[0][0] = json!("wrong business value");
        let report = held_by_g1(
            &input,
            live_data_with_coordinates(&input, &wrong, &hold),
            &BTreeMap::from([(name.clone(), ("rowLimited".into(), "reference".into()))]),
        );
        let checked = query(&report, &name);
        assert_eq!(
            checked.outcome,
            GateOutcome::NotEvaluable,
            "a business-field difference cannot fail live data when G1 cannot judge the rows"
        );
        let why = checked.not_evaluable.as_ref().unwrap();
        assert_eq!(
            why.reason,
            AppNotEvaluableReason::GeneratedCoordinateNotCompared
        );
        assert!(why.message.contains("[geo].[lat]") && why.message.contains("[geo].[lon]"));
        assert!(
            why.message
                .contains("G1 does not judge these rows (rowLimited: reference)")
        );
        assert!(why.message.contains("the comparison differs on"));
        assert_eq!(
            broken(|t| {
                t.rows[0][t.columns.len() - 1] = Value::Null;
            }),
            GateOutcome::Fail
        );
        assert_eq!(
            broken(|t| {
                t.columns.pop();
            }),
            GateOutcome::Fail
        );
        let mut both_null = calls;
        let row = &mut both_null[0].result.as_mut().unwrap().rows[0];
        let n = row.len();
        row[n - 2..].fill(Value::Null);
        input.fixtures[0].rows[0][n - 2..].fill(Value::Null);
        let report = live_data_with_coordinates(&input, &both_null, &hold);
        let checked = query(&report, &name);
        assert_eq!(checked.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            checked.not_evaluable.as_ref().map(|why| why.reason),
            Some(AppNotEvaluableReason::GeneratedCoordinateNotCompared)
        );
    }

    /// A runner that the model throttles, or that waits until released.
    struct Slow {
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl QueryRunner for Slow {
        fn run(&self, _: &str) -> Result<LiveTable, String> {
            unreachable!("the endpoint calls run_call")
        }

        fn run_call(&self, dax: &str) -> Result<LiveTable, RunFailure> {
            if dax.contains("{2}") {
                return Err(RunFailure {
                    message: "HTTP 429 after 3 retries".into(),
                    throttled: true,
                });
            }
            let _ = self.release.lock().unwrap().recv();
            Ok(LiveTable::default())
        }
    }

    #[test]
    fn a_throttled_or_unanswered_query_is_reported_as_such_never_as_not_sent() {
        let input = golden();
        let names: Vec<String> = input.queries.iter().map(|q| q.name.clone()).collect();
        let (release, wait) = std::sync::mpsc::channel();
        let e = Arc::new(LiveEndpoint::new(
            BTreeMap::from([
                (names[0].clone(), sha256(b"EVALUATE {1}")),
                (names[1].clone(), sha256(b"EVALUATE {2}")),
            ]),
            Arc::new(Slow {
                release: Mutex::new(wait),
            }),
        ));
        let me = "http://127.0.0.1:1";
        let body = |name: &str, dax: &str| json!({ "name": name, "dax": dax }).to_string();
        let throttled = e.handle(None, me, body(&names[1], "EVALUATE {2}").as_bytes());
        assert_eq!(throttled.0, 502);
        let slow = std::thread::spawn({
            let e = Arc::clone(&e);
            let body = body(&names[0], "EVALUATE {1}");
            move || e.handle(None, me, body.as_bytes()).0
        });
        while !e.answering() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let report = live_data(&input, &e.take_calls());
        let why = |name: &str| query(&report, name).not_evaluable.clone().unwrap();
        assert_eq!(why(&names[0]).reason, AppNotEvaluableReason::Unanswered);
        assert!(why(&names[0]).message.contains("had not answered"));
        assert_eq!(why(&names[1]).reason, AppNotEvaluableReason::Throttled);
        assert!(why(&names[1]).message.starts_with("throttled: HTTP 429"));
        assert_eq!(why(&names[2]).reason, AppNotEvaluableReason::NoRender);
        let calls: Vec<_> = report
            .calls
            .iter()
            .map(|c| (c.query.as_str(), c.status, c.message.is_some()))
            .collect();
        assert_eq!(
            calls,
            [
                (names[1].as_str(), LiveCallStatus::Throttled, true),
                (names[0].as_str(), LiveCallStatus::Unanswered, true),
            ]
        );
        assert_eq!(e.activity(), 3);
        release.send(()).unwrap();
        assert_eq!(slow.join().unwrap(), 200);
        assert!(!e.answering());
        let later = e.take_calls();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].status, CallStatus::Answered);
    }

    fn query<'r>(report: &'r LiveDataReport, name: &str) -> &'r LiveQuery {
        report.queries.iter().find(|q| q.query == name).unwrap()
    }

    #[test]
    fn a_query_without_dax_is_not_planned_not_a_failure() {
        let mut input = golden();
        input.queries[0].dax = None;
        let name = input.queries[0].name.clone();
        let mut calls = answers(&input);
        for call in calls.iter_mut().filter(|c| c.query == name) {
            call.result = Err(format!("query {name} has no DAX yet"));
        }
        let report = live_data(&input, &calls);
        let placeholder = query(&report, &name);
        assert_eq!(placeholder.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            placeholder.not_evaluable.as_ref().unwrap().reason,
            AppNotEvaluableReason::NotPlanned
        );
        assert_ne!(report.outcome, GateOutcome::Fail);
    }

    #[test]
    fn a_text_field_compares_the_models_booleans_and_numbers_as_the_app_shows_them() {
        let mut input = golden();
        let query_ = input
            .queries
            .iter()
            .find(|q| q.name == "sales-by-region")
            .unwrap();
        let text = query_
            .fields
            .iter()
            .find(|f| f.value_type == QueryFieldType::String)
            .unwrap()
            .column
            .clone();
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "sales-by-region")
            .unwrap();
        let at = fixture.columns.iter().position(|c| *c == text).unwrap();
        let tableau = ["True", "False", "2024"];
        for (i, row) in fixture.rows.iter_mut().enumerate() {
            row[at] = json!(tableau[i % 3]);
        }
        let mut calls = answers(&input);
        let call = calls
            .iter_mut()
            .find(|c| c.query == "sales-by-region")
            .unwrap();
        let model = [json!(true), json!(false), json!(2024.0)];
        for (i, row) in call.result.as_mut().unwrap().rows.iter_mut().enumerate() {
            row[at] = model[i % 3].clone();
        }
        assert_eq!(
            query(&live_data(&input, &calls), "sales-by-region").outcome,
            GateOutcome::Pass
        );
        // The app shows the model's `true` as `True`, never as `true`.
        let lower = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "sales-by-region")
            .unwrap();
        let shown = lower.rows[0][at].clone();
        lower.rows[0][at] = json!("true");
        assert_eq!(
            query(&live_data(&input, &calls), "sales-by-region").outcome,
            GateOutcome::Fail
        );
        input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "sales-by-region")
            .unwrap()
            .rows[0][at] = shown;
        // A different boolean is still a different value.
        let call = calls
            .iter_mut()
            .find(|c| c.query == "sales-by-region")
            .unwrap();
        call.result.as_mut().unwrap().rows[0][at] = json!(false);
        assert_eq!(
            query(&live_data(&input, &calls), "sales-by-region").outcome,
            GateOutcome::Fail
        );
    }

    #[test]
    fn rows_tableau_did_not_return_are_not_evaluable_whatever_the_model_returns() {
        let mut input = golden();
        let calls = answers(&input);
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "totals")
            .unwrap();
        fixture.rows.clear();
        fixture.missing = Some(rfm_ir::gates::NotEvaluable {
            reason: rfm_ir::gates::NotEvaluableReason::DataNotCaptured,
            message: "the summary data did not load".into(),
        });
        let report = live_data(&input, &calls);
        let totals = query(&report, "totals");
        assert_eq!(totals.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            totals.not_evaluable.as_ref().unwrap().reason,
            AppNotEvaluableReason::DataNotCaptured
        );
        assert!(totals.fields.is_empty(), "{:?}", totals.fields);
        assert_eq!((totals.rows, totals.expected_rows), (1, 0));
        assert_eq!(report.outcome, GateOutcome::NotEvaluable);
        assert_eq!(query(&report, "sales-by-region").outcome, GateOutcome::Pass);
    }

    #[test]
    fn a_view_tableau_showed_empty_is_compared_as_empty() {
        let mut input = golden();
        for f in &mut input.fixtures {
            if f.query == "totals" {
                f.rows.clear();
            }
        }
        let mut calls = answers(&input);
        assert_eq!(
            query(&live_data(&input, &calls), "totals").outcome,
            GateOutcome::Pass
        );
        let totals = calls.iter_mut().find(|c| c.query == "totals").unwrap();
        totals.result.as_mut().unwrap().rows = vec![vec![json!(1), json!(2)]];
        let report = live_data(&input, &calls);
        assert_eq!(query(&report, "totals").outcome, GateOutcome::Fail);
        assert_eq!(report.outcome, GateOutcome::Fail);
    }

    #[test]
    fn a_query_that_refuses_fails_with_the_guards_message_even_where_tableau_showed_nothing() {
        let mut input = golden();
        for f in &mut input.fixtures {
            if f.query == "totals" {
                f.rows.clear();
            }
        }
        let mut calls = answers(&input);
        let guard = "Query (5, 45) rfm guard: a member of the date range is missing";
        calls
            .iter_mut()
            .find(|c| c.query == "totals")
            .unwrap()
            .result = Err(guard.into());
        let report = live_data(&input, &calls);
        let totals = query(&report, "totals");
        assert_eq!(totals.outcome, GateOutcome::Fail);
        assert_eq!(totals.error.as_deref(), Some(guard));
        assert_eq!(report.outcome, GateOutcome::Fail);
    }

    #[test]
    fn columns_the_capture_does_not_carry_are_skipped_and_the_rest_compared() {
        let mut input = golden();
        let mut calls = answers(&input);
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "totals")
            .unwrap();
        fixture.missing_columns.push("[SUM(Profit)]".into());
        for row in &mut fixture.rows {
            row[1] = Value::Null;
        }
        let report = live_data(&input, &calls);
        let totals = query(&report, "totals");
        assert_eq!(totals.outcome, GateOutcome::NotEvaluable);
        let why = totals.not_evaluable.as_ref().unwrap();
        assert_eq!(why.reason, AppNotEvaluableReason::DataNotCaptured);
        assert!(why.message.contains("1 of 2"), "{}", why.message);
        let outcomes: Vec<_> = totals.fields.iter().map(|f| f.outcome).collect();
        assert_eq!(outcomes, [GateOutcome::Pass, GateOutcome::NotEvaluable]);
        // A wrong value in a column that is known still fails.
        let call = calls.iter_mut().find(|c| c.query == "totals").unwrap();
        call.result.as_mut().unwrap().rows[0][0] = json!(-1);
        assert_eq!(
            query(&live_data(&input, &calls), "totals").outcome,
            GateOutcome::Fail
        );
    }

    /// Cells Tableau leaves null on a marks layer and no hover confirms (the fixture's
    /// `unjudged`, by G1's layer-null rule) are left out: filled by the model, the column is not
    /// judged with G1's cause; copied as null, it passes; a wrong judged cell still fails.
    #[test]
    fn layer_padding_no_hover_shows_is_not_judged_and_the_rest_compared() {
        let mut input = golden();
        let mut calls = answers(&input);
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "totals")
            .unwrap();
        fixture.rows[0][1] = Value::Null;
        fixture.unjudged = Some(rfm_ir::app::UnjudgedCells {
            cause: "no hover on that layer shows what Tableau draws there".into(),
            cells: BTreeMap::from([("[SUM(Profit)]".to_owned(), vec![0])]),
        });
        let report = live_data(&input, &calls);
        let totals = query(&report, "totals");
        assert_eq!(totals.outcome, GateOutcome::NotEvaluable);
        let why = totals.not_evaluable.as_ref().unwrap();
        assert_eq!(why.reason, AppNotEvaluableReason::LayerNullUnconfirmed);
        assert!(
            why.message
                .contains("[SUM(Profit)] not judged on layer padding: no hover"),
            "{}",
            why.message
        );
        let outcomes: Vec<_> = totals.fields.iter().map(|f| f.outcome).collect();
        assert_eq!(outcomes, [GateOutcome::Pass, GateOutcome::NotEvaluable]);
        let call = calls.iter_mut().find(|c| c.query == "totals").unwrap();
        let rows = &mut call.result.as_mut().unwrap().rows;
        let filled = rows[0][1].clone();
        rows[0][1] = Value::Null;
        assert_eq!(
            query(&live_data(&input, &calls), "totals").outcome,
            GateOutcome::Pass
        );
        let call = calls.iter_mut().find(|c| c.query == "totals").unwrap();
        let rows = &mut call.result.as_mut().unwrap().rows;
        rows[0][1] = filled;
        rows[0][0] = json!(-1);
        assert_eq!(
            query(&live_data(&input, &calls), "totals").outcome,
            GateOutcome::Fail
        );
    }

    #[test]
    fn columns_compare_as_multisets_of_canonical_values() {
        let a = [json!(1.0), json!("2024-01-01"), Value::Null];
        let b = [Value::Null, json!(1), json!("2024-01-01T00:00:00")];
        assert_eq!(
            compare_column(a.into_iter(), b.into_iter()),
            (GateOutcome::Pass, None)
        );
        let c = [json!(1), json!(2)];
        let d = [json!(1), json!(3)];
        let (outcome, message) = compare_column(c.into_iter(), d.into_iter());
        assert_eq!(outcome, GateOutcome::Fail);
        let message = message.unwrap();
        assert!(message.contains("Tableau shows") && message.contains("the model returns"));
    }

    #[test]
    fn numbers_within_g1s_tolerance_are_the_same_value() {
        // Equal to G1 (relative 4e-10), different in the 10th significant digit.
        let (a, b) = (241_367_595.9, 241_367_595.8);
        assert_ne!(canonical(&json!(a)), canonical(&json!(b)));
        let live = [json!(a), json!(1), Value::Null];
        let tableau = [Value::Null, json!(b), json!(1)];
        assert_eq!(
            compare_column(live.into_iter(), tableau.into_iter()),
            (GateOutcome::Pass, None)
        );
        let (outcome, _) = compare_column([json!(1.0)].into_iter(), [json!(1.001)].into_iter());
        assert_eq!(outcome, GateOutcome::Fail);
        // A number paired once is not paired again.
        let (outcome, _) = compare_column(
            [json!(a), json!(a)].into_iter(),
            [json!(b), json!(7)].into_iter(),
        );
        assert_eq!(outcome, GateOutcome::Fail);
    }

    #[test]
    fn tableaus_integer_yyyymmdd_is_the_day_on_a_date_field() {
        let day = decoded(Some(&json!(20_210_527)), QueryFieldType::Date);
        assert_eq!(day, json!("2021-05-27"));
        assert_eq!(
            compare_column(
                [json!("2021-05-27T00:00:00")].into_iter(),
                [day].into_iter()
            ),
            (GateOutcome::Pass, None)
        );
        // An integer that names no day stays a number; a number field is left alone.
        assert_eq!(
            decoded(Some(&json!(20_211_340)), QueryFieldType::Date),
            json!(20_211_340)
        );
        assert_eq!(
            decoded(Some(&json!(20_210_527)), QueryFieldType::Number),
            json!(20_210_527)
        );
    }

    #[test]
    fn an_empty_result_without_columns_is_compared_as_empty_columns() {
        let mut input = golden();
        for f in &mut input.fixtures {
            if f.query == "totals" {
                f.rows.clear();
            }
        }
        let mut calls = answers(&input);
        let totals = calls.iter_mut().find(|c| c.query == "totals").unwrap();
        totals.result = Ok(LiveTable {
            columns: Vec::new(),
            rows: Vec::new(),
        });
        assert_eq!(
            query(&live_data(&input, &calls), "totals").outcome,
            GateOutcome::Pass
        );
        // A view without data carries no columns: the capture's missing columns are empty too.
        for f in &mut input.fixtures {
            if f.query == "totals" {
                f.missing_columns.clone_from(&f.columns);
            }
        }
        assert_eq!(
            query(&live_data(&input, &calls), "totals").outcome,
            GateOutcome::Pass
        );
        // Where Tableau has rows, the empty result fails on them, not on a missing column.
        let input = golden();
        let report = live_data(&input, &calls);
        let totals = query(&report, "totals");
        assert_eq!(totals.outcome, GateOutcome::Fail);
        assert!(
            totals
                .fields
                .iter()
                .all(|f| !f.message.as_deref().unwrap_or("").contains("no column")),
            "{:?}",
            totals.fields
        );
        // A result with rows but without the column still fails on the column.
        let totals = calls.iter_mut().find(|c| c.query == "totals").unwrap();
        totals.result = Ok(LiveTable {
            columns: vec!["[other]".into()],
            rows: vec![vec![json!(1)]],
        });
        let report = live_data(&input, &calls);
        assert!(
            query(&report, "totals").fields[0]
                .message
                .as_deref()
                .unwrap()
                .contains("no column")
        );
    }

    #[test]
    fn the_grain_column_is_not_compared() {
        let mut input = golden();
        let (name, grain) = input
            .sheets
            .iter()
            .find_map(|s| Some((s.query.clone(), s.chart.as_ref()?.grain.clone()?)))
            .unwrap();
        let column = input
            .queries
            .iter()
            .find(|q| q.name == name)
            .unwrap()
            .fields
            .iter()
            .find(|f| f.key == grain)
            .unwrap()
            .column
            .clone();
        let calls = answers(&input);
        // The assembler's attribution leaves some of Tableau's rows without a grain.
        let fixture = input.fixtures.iter_mut().find(|f| f.query == name).unwrap();
        let at = fixture.columns.iter().position(|c| *c == column).unwrap();
        fixture.rows[0][at] = Value::Null;
        let report = live_data(&input, &calls);
        let fused = query(&report, &name);
        assert_eq!(fused.outcome, GateOutcome::Pass, "{:?}", fused.fields);
        assert!(fused.fields.iter().all(|f| f.column != column));
    }

    #[test]
    fn rows_g1_holds_on_tableaus_reference_are_neither_passed_nor_failed() {
        assert!(reference_undecided("clockZoneUndecided"));
        assert!(reference_undecided("emptyInTableau"));
        assert!(!reference_undecided("notPlanned"));
        assert!(!reference_undecided("noCandidate"));
        let input = golden();
        let mut calls = answers(&input);
        let call = calls.iter_mut().find(|c| c.query == "totals").unwrap();
        call.result.as_mut().unwrap().rows[0][0] = json!(-1);
        let report = live_data(&input, &calls);
        assert_eq!(report.outcome, GateOutcome::Fail);
        let zone = (
            "clockZoneUndecided".to_owned(),
            "the zone is not decided".to_owned(),
        );
        let held = BTreeMap::from([
            ("totals".to_owned(), zone.clone()),
            ("sales-by-region".to_owned(), zone),
        ]);
        let report = held_by_g1(&input, report, &held);
        assert_ne!(report.outcome, GateOutcome::Fail);
        for (name, found) in [
            ("totals", "the comparison differs on"),
            ("sales-by-region", "the compared fields agree"),
        ] {
            let q = query(&report, name);
            assert_eq!(q.outcome, GateOutcome::NotEvaluable);
            let why = q.not_evaluable.as_ref().unwrap();
            assert_eq!(why.reason, AppNotEvaluableReason::ReferenceUndecided);
            assert!(
                why.message.contains("clockZoneUndecided") && why.message.contains(found),
                "{}",
                why.message
            );
        }
    }
}
