//! A Spark session through Fabric's Livy API, in which several programs run one after another
//! without a notebook item or a job of their own (`docs/spikes/batch-run.md`, round 8).
//!
//! A notebook job pays about a minute before its first cell (a Spark session is started for
//! it, and ended after it); a run's stage, statistics and derive jobs each paid it. A session
//! is started once (about 15 s), each program then runs as one statement of it, and the
//! session is deleted when the caller is done. A session is not a workspace item: nothing is
//! left to clean.
//!
//! Each program is the generated notebook's source: its cells run in order, in a namespace of
//! their own (the session's `spark` and `notebookutils` and nothing of an earlier program), so
//! that a program sees what it would see as a notebook of its own.

use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use crate::Audience;
use crate::capacity::{CapacityWait, Waiter};
use crate::encoding::{base64_encode, encode_path};
use crate::error::{Error, ServiceError};
use crate::fabric::{FabricClient, SETTLE_TIMEOUT};
use crate::http::{Method, Request};
use crate::marker::{HeldMarker, Kind, OrphanOutcome};
use crate::stage::JobReport;

/// The version of the Livy API used.
pub const LIVY_API_VERSION: &str = "2023-12-01";

/// How long a session may take to start, and how often it and its statements are polled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPolicy {
    /// Give up when the session is not idle after this long.
    pub start_timeout: Duration,
    /// Wait between polls.
    pub interval: Duration,
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self {
            start_timeout: Duration::from_secs(10 * 60),
            interval: Duration::from_secs(2),
        }
    }
}

/// A started Spark session of a lakehouse, deleted when closed or dropped.
#[derive(Debug)]
pub struct SparkSession {
    fabric: FabricClient,
    workspace_id: String,
    lakehouse_id: String,
    id: String,
    policy: SessionPolicy,
    started_seconds: f64,
    capacity: CapacityWait,
    state: Mutex<State>,
    marker: Mutex<Option<HeldMarker>>,
}

#[derive(Debug, Default)]
struct State {
    closed: bool,
    broken: Option<String>,
    programs: usize,
}

/// A program run as a statement of a session ([`SparkSession::run_notebook`]).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SessionRun {
    /// The program's outcome in the form of a notebook job's: `Completed` when the statement
    /// ended without an exception, `Failed` with the exception when it raised one, `unknown`
    /// when the session failed under it.
    pub job: JobReport,
    /// What went wrong, worded as a step's problem, when something did.
    pub problem: Option<String>,
}

impl SparkSession {
    /// Starts a session of `lakehouse_id` named `name` and waits until it is idle, through
    /// refusals for lack of capacity as a notebook job does (see [`crate::capacity`]); `note`
    /// is told about each wait.
    ///
    /// # Errors
    ///
    /// [`Error::CapacityRefused`] when the capacity refused it until the wait was over;
    /// [`Error::JobFailed`] when the session ended before it was idle; [`Error::Timeout`]; any
    /// [`Error`] of a request.
    pub fn open(
        fabric: &FabricClient,
        workspace_id: &str,
        lakehouse_id: &str,
        name: &str,
        policy: SessionPolicy,
        note: &mut dyn FnMut(&str),
    ) -> Result<Self, Error> {
        let clock = fabric.clock();
        let start = clock.now();
        let base = sessions_url(fabric, workspace_id, lakehouse_id);
        let mut waiter = Waiter::new(fabric.capacity_policy(), clock, "the Spark session");
        let id = loop {
            let request = Request::new(Method::Post, &base, Audience::Fabric)
                .json(&serde_json::json!({ "name": name }))?;
            match fabric.send(&request) {
                Ok(response) => {
                    let body: Value = response.json("POST .../livyapi/.../sessions")?;
                    break id_of(&body).ok_or_else(|| Error::UnexpectedResponse {
                        context: "POST .../livyapi/.../sessions".to_owned(),
                        message: "the answer names no session id".to_owned(),
                    })?;
                }
                Err(error) => waiter.absorb(error, note)?,
            }
        };
        let marker = fabric.job_markers().and_then(|markers| {
            match markers.write(Kind::SparkSession, workspace_id, lakehouse_id, &id, name) {
                Ok(marker) => Some(marker),
                Err(error) => {
                    note(&format!(
                        "warning: no marker for Spark session {id}: {error}"
                    ));
                    None
                }
            }
        });
        let mut session = Self {
            fabric: fabric.clone(),
            workspace_id: workspace_id.to_owned(),
            lakehouse_id: lakehouse_id.to_owned(),
            id,
            policy,
            started_seconds: 0.0,
            capacity: waiter.wait().clone(),
            state: Mutex::new(State::default()),
            marker: Mutex::new(marker),
        };
        // From here on, dropping `session` deletes it.
        loop {
            let body: Value = fabric
                .send(&Request::new(
                    Method::Get,
                    session.url(""),
                    Audience::Fabric,
                ))?
                .json("GET .../livyapi/.../sessions/{id}")?;
            let state = body.get("state").and_then(Value::as_str).unwrap_or("");
            match state {
                "idle" => break,
                "error" | "dead" | "killed" | "success" | "shutting_down" => {
                    return Err(Error::JobFailed {
                        job_instance_id: session.id.clone(),
                        status: format!("the Spark session is {state}"),
                        failure: log_tail(&body).map(|message| {
                            Box::new(ServiceError {
                                error_code: Some("SparkSessionEnded".to_owned()),
                                message: Some(message),
                                ..ServiceError::default()
                            })
                        }),
                    });
                }
                _ => {}
            }
            let waited = clock.now().duration_since(start);
            if waited + policy.interval > policy.start_timeout {
                return Err(Error::Timeout {
                    what: "the Spark session to start".to_owned(),
                    waited,
                });
            }
            clock.sleep(policy.interval);
        }
        session.started_seconds = round_ms(clock.now().duration_since(start));
        Ok(session)
    }

    /// Seconds from the request to an idle session, capacity waits included.
    #[must_use]
    pub fn started_seconds(&self) -> f64 {
        self.started_seconds
    }

    /// What waiting for capacity cost before the session was accepted.
    #[must_use]
    pub fn capacity(&self) -> &CapacityWait {
        &self.capacity
    }

    /// How many programs ran in it.
    #[must_use]
    pub fn programs(&self) -> usize {
        self.state.lock().map_or(0, |s| s.programs)
    }

    /// Why the session can no longer run programs, when it cannot (it ended, or a request to it
    /// failed); a program that raised does not break it.
    #[must_use]
    pub fn broken(&self) -> Option<String> {
        self.state.lock().ok().and_then(|s| s.broken.clone())
    }

    /// Runs a generated notebook's cells (`ipynb`, as [`crate::notebook`] writes it) as one
    /// statement and waits for it, at most `timeout`. `what` names the program in messages.
    #[must_use]
    pub fn run_notebook(
        &self,
        ipynb: &str,
        what: &str,
        timeout: Duration,
        note: &mut dyn FnMut(&str),
    ) -> SessionRun {
        let failed = |status: &str, failure: String, problem: String| SessionRun {
            job: JobReport {
                status: status.to_owned(),
                failure: Some(failure),
                in_session: true,
                ..JobReport::default()
            },
            problem: Some(problem),
        };
        if let Some(reason) = self.broken() {
            return failed(
                "unknown",
                reason.clone(),
                format!("{what} did not run: the Spark session {reason}"),
            );
        }
        let code = match statement(ipynb) {
            Ok(code) => code,
            Err(error) => {
                return failed(
                    "unknown",
                    error.to_string(),
                    format!("{what} did not run: {error}"),
                );
            }
        };
        if let Ok(mut state) = self.state.lock() {
            state.programs += 1;
        }
        match self.run(&code, timeout) {
            Ok(output) if output.get("status").and_then(Value::as_str) == Some("ok") => {
                note(&format!("{what}: done in the Spark session"));
                SessionRun {
                    job: JobReport {
                        status: "Completed".to_owned(),
                        in_session: true,
                        ..JobReport::default()
                    },
                    problem: None,
                }
            }
            Ok(output) => {
                let reason = exception(&output);
                failed(
                    "Failed",
                    reason.clone(),
                    format!("{what} ended as Failed: {reason}"),
                )
            }
            Err(error) => {
                let reason = format!("failed: {error}");
                if let Ok(mut state) = self.state.lock() {
                    state.broken = Some(reason.clone());
                }
                failed(
                    "unknown",
                    error.to_string(),
                    format!("waiting for {what} in the Spark session failed: {error}"),
                )
            }
        }
    }

    /// Runs one statement and returns its `output`.
    fn run(&self, code: &str, timeout: Duration) -> Result<Value, Error> {
        let clock = self.fabric.clock();
        let start = clock.now();
        let request = Request::new(Method::Post, self.url("/statements"), Audience::Fabric)
            .json(&serde_json::json!({ "code": code, "kind": "pyspark" }))?;
        let mut body: Value = self
            .fabric
            .send(&request)?
            .json("POST .../livyapi/.../statements")?;
        let id = id_of(&body).ok_or_else(|| Error::UnexpectedResponse {
            context: "POST .../livyapi/.../statements".to_owned(),
            message: "the answer names no statement id".to_owned(),
        })?;
        loop {
            match body.get("state").and_then(Value::as_str).unwrap_or("") {
                "available" | "error" => {
                    return Ok(body.get("output").cloned().unwrap_or(Value::Null));
                }
                "cancelled" | "cancelling" => {
                    return Err(Error::JobFailed {
                        job_instance_id: format!("{}/{id}", self.id),
                        status: "Cancelled".to_owned(),
                        failure: None,
                    });
                }
                _ => {}
            }
            let waited = clock.now().duration_since(start);
            if waited + self.policy.interval > timeout {
                return Err(Error::Timeout {
                    what: "a statement of the Spark session".to_owned(),
                    waited,
                });
            }
            clock.sleep(self.policy.interval);
            body = self
                .fabric
                .send(&Request::new(
                    Method::Get,
                    self.url(&format!("/statements/{}", encode_path(&id))),
                    Audience::Fabric,
                ))?
                .json("GET .../livyapi/.../statements/{id}")?;
        }
    }

    /// Deletes the session. Closing twice deletes once.
    ///
    /// # Errors
    ///
    /// Any [`Error`] of the request; a session already gone (404) is not one.
    pub fn close(&self) -> Result<(), Error> {
        {
            let Ok(mut state) = self.state.lock() else {
                return Ok(());
            };
            if state.closed {
                return Ok(());
            }
            state.closed = true;
            state.broken.get_or_insert_with(|| "is closed".to_owned());
        }
        let deleted = match self.fabric.send(&Request::new(
            Method::Delete,
            self.url(""),
            Audience::Fabric,
        )) {
            Err(error) if error.status() != Some(404) => Err(error),
            _ => Ok(()),
        };
        if let Some(marker) = self.marker.lock().ok().and_then(|mut marker| marker.take()) {
            if deleted.is_ok() {
                let _ = marker.finish();
            } else {
                marker.abandon();
            }
        }
        deleted
    }

    fn url(&self, rest: &str) -> String {
        format!(
            "{}/{}{rest}",
            sessions_url(&self.fabric, &self.workspace_id, &self.lakehouse_id),
            encode_path(&self.id)
        )
    }
}

impl Drop for SparkSession {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// Checks an earlier run's Spark session and, if it is still active, deletes it and waits for
/// shutdown to be confirmed.
///
/// # Errors
///
/// A failed initial GET other than 404, or a failed DELETE other than 404.
pub fn settle_orphaned_session(
    fabric: &FabricClient,
    workspace_id: &str,
    lakehouse_id: &str,
    session_id: &str,
    note: &mut dyn FnMut(&str),
) -> Result<OrphanOutcome, Error> {
    let url = format!(
        "{}/{}",
        sessions_url(fabric, workspace_id, lakehouse_id),
        encode_path(session_id)
    );
    let get = Request::new(Method::Get, &url, Audience::Fabric);
    let read = |request: &Request| match fabric.send(request) {
        Ok(response) => {
            let body: Value = response.json("GET .../livyapi/.../sessions/{id}")?;
            Ok(Some(body["state"].as_str().unwrap_or("").to_owned()))
        }
        Err(error) if error.status() == Some(404) => Ok(None),
        Err(error) => Err(error),
    };
    let is_final = |state: &str| matches!(state, "dead" | "killed" | "success" | "error");
    let Some(state) = read(&get)? else {
        return Ok(OrphanOutcome::Ended {
            status: "not found".to_owned(),
        });
    };
    if is_final(&state) {
        return Ok(OrphanOutcome::Ended { status: state });
    }
    note(&format!(
        "cancelling Spark session {session_id} from an earlier run"
    ));
    if let Err(error) = fabric.send(&Request::new(Method::Delete, url, Audience::Fabric))
        && error.status() != Some(404)
    {
        return Err(error);
    }
    let clock = fabric.clock();
    let start = clock.now();
    let interval = fabric.poll_policy().interval;
    let mut last = format!("its state last read {state}");
    loop {
        let remaining = SETTLE_TIMEOUT.saturating_sub(clock.now().duration_since(start));
        if remaining <= interval {
            clock.sleep(remaining);
            return Ok(OrphanOutcome::MayBeRunning {
                message: format!(
                    "the session did not read final within {} s; {last}",
                    SETTLE_TIMEOUT.as_secs()
                ),
            });
        }
        clock.sleep(interval);
        let remaining = SETTLE_TIMEOUT.saturating_sub(clock.now().duration_since(start));
        match read(&get.clone().time_limit(remaining)) {
            Ok(None) => return Ok(OrphanOutcome::Cancelled),
            Ok(Some(state)) if is_final(&state) => return Ok(OrphanOutcome::Cancelled),
            Ok(Some(state)) => last = format!("its state last read {state}"),
            Err(error) => last = format!("its state could not be read: {error}"),
        }
    }
}

fn sessions_url(fabric: &FabricClient, workspace_id: &str, lakehouse_id: &str) -> String {
    fabric.workspace_url(
        workspace_id,
        &format!(
            "lakehouses/{}/livyapi/versions/{LIVY_API_VERSION}/sessions",
            encode_path(lakehouse_id)
        ),
    )
}

/// A session's or statement's id: a string or a number.
fn id_of(body: &Value) -> Option<String> {
    match body.get("id")? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn log_tail(body: &Value) -> Option<String> {
    let lines: Vec<&str> = body
        .get("log")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let tail = lines[lines.len().saturating_sub(5)..].join("\n");
    (!tail.is_empty()).then_some(tail)
}

/// The exception of a statement's `error` output: its name, value and the last lines of its
/// traceback.
fn exception(output: &Value) -> String {
    let text = |k: &str| output.get(k).and_then(Value::as_str).unwrap_or("");
    let mut reason = format!("{}: {}", text("ename"), text("evalue"));
    if let Some(trace) = output.get("traceback").and_then(Value::as_array) {
        let lines: Vec<&str> = trace.iter().filter_map(Value::as_str).collect();
        let tail = lines[lines.len().saturating_sub(6)..].concat();
        if !tail.trim().is_empty() {
            reason.push('\n');
            reason.push_str(tail.trim_end());
        }
    }
    if reason.len() > 4000 {
        let mut cut = reason.len() - 4000;
        while !reason.is_char_boundary(cut) {
            cut += 1;
        }
        reason = format!("...{}", &reason[cut..]);
    }
    reason
}

/// The statement that runs a notebook's cells in order in a namespace of their own, so that no
/// global of an earlier program (such as `RFM_NO_MAIN`, which a staging program with
/// statistics sets) reaches this one.
fn statement(ipynb: &str) -> Result<String, Error> {
    let notebook: Value = serde_json::from_str(ipynb)
        .map_err(|e| Error::InvalidArgument(format!("the notebook is not JSON: {e}")))?;
    let cells: Vec<String> = notebook
        .get("cells")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::InvalidArgument("the notebook has no cells".to_owned()))?
        .iter()
        .map(|cell| match cell.get("source") {
            Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect(),
            Some(Value::String(source)) => source.clone(),
            _ => String::new(),
        })
        .collect();
    let cells = serde_json::to_vec(&cells)
        .map_err(|e| Error::InvalidArgument(format!("cannot serialize the cells: {e}")))?;
    Ok(format!(
        "import base64 as _rfm_b64, json as _rfm_json\n\
         _rfm_ns = {{\"__name__\": \"__main__\"}}\n\
         for _rfm_k in (\"spark\", \"sc\", \"sqlContext\", \"notebookutils\", \"mssparkutils\", \"display\"):\n\
         \x20   if _rfm_k in globals():\n\
         \x20       _rfm_ns[_rfm_k] = globals()[_rfm_k]\n\
         try:\n\
         \x20   for _rfm_i, _rfm_cell in enumerate(_rfm_json.loads(_rfm_b64.b64decode(\"{}\").decode(\"utf-8\"))):\n\
         \x20       exec(compile(_rfm_cell, \"<cell %d>\" % (_rfm_i + 1), \"exec\"), _rfm_ns)\n\
         finally:\n\
         \x20   del _rfm_ns\n",
        base64_encode(&cells)
    ))
}

fn round_ms(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::encoding::base64_decode;
    use crate::http::{HttpClient, RetryPolicy};
    use crate::marker::JobMarkers;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    fn client(server: &FakeServer, clock: &Arc<FakeClock>) -> FabricClient {
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone());
        FabricClient::with_base_url(http, server.base())
    }

    const NOTEBOOK: &str = r#"{"cells":[{"source":["CONFIG = 1\n","RFM_NO_MAIN = True\n"]},{"source":["main(CONFIG)\n"]}]}"#;

    fn cells_of(code: &str) -> Vec<String> {
        let encoded = code
            .split("b64decode(\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        serde_json::from_slice(&base64_decode(encoded).unwrap()).unwrap()
    }

    #[test]
    fn a_session_marker_is_removed_on_close_and_kept_unlocked_if_delete_fails() {
        for status in [200, 404, 500] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir
                .path()
                .join("spark.lock.jobs")
                .join("sparkSession-s-1.json");
            let server = FakeServer::start(vec![
                Reply::status(202).json(r#"{"id":"s-1"}"#),
                Reply::status(200).json(r#"{"state":"idle"}"#),
                Reply::status(status),
            ]);
            let http = HttpClient::new(Arc::new(StaticTokens))
                .with_clock(Arc::new(FakeClock::new()))
                .with_retry(RetryPolicy {
                    max_retries: 0,
                    ..RetryPolicy::default()
                });
            let fabric = FabricClient::with_base_url(http, server.base())
                .with_job_markers(JobMarkers::beside(&dir.path().join("spark.lock")));
            let session = SparkSession::open(
                &fabric,
                "w",
                "lh",
                "the session",
                SessionPolicy::default(),
                &mut |_| {},
            )
            .unwrap();
            assert!(path.is_file());
            let closed = session.close();
            if status == 500 {
                assert_eq!(closed.unwrap_err().status(), Some(500));
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .try_lock()
                    .unwrap();
            } else {
                closed.unwrap();
                assert!(!path.exists());
            }
            drop(session);
            assert_eq!(server.requests().len(), 3);
        }
    }

    #[test]
    fn a_session_runs_a_notebook_as_one_statement_and_is_deleted_when_dropped() {
        let server = FakeServer::start(vec![
            Reply::status(202).json(r#"{"id":"s-1","state":"not_started"}"#),
            Reply::status(200).json(r#"{"id":"s-1","state":"starting"}"#),
            Reply::status(200).json(r#"{"id":"s-1","state":"idle"}"#),
            Reply::status(201).json(r#"{"id":0,"state":"waiting"}"#),
            Reply::status(200).json(r#"{"id":0,"state":"running"}"#),
            Reply::status(200)
                .json(r#"{"id":0,"state":"available","output":{"status":"ok","data":{}}}"#),
            Reply::status(200).json("{}"),
        ]);
        let clock = Arc::new(FakeClock::new());
        let fabric = client(&server, &clock);
        let session = SparkSession::open(
            &fabric,
            "w",
            "lh",
            "rfm_x_session",
            SessionPolicy::default(),
            &mut |_| {},
        )
        .unwrap();
        assert!((session.started_seconds() - 2.0).abs() < 1e-9);
        let run = session.run_notebook(
            NOTEBOOK,
            "the program",
            Duration::from_secs(60),
            &mut |_| {},
        );
        assert_eq!(run.job.status, "Completed");
        assert!(run.job.in_session);
        assert!(run.problem.is_none());
        assert_eq!(session.programs(), 1);
        drop(session);

        let requests = server.requests();
        let targets: Vec<String> = requests
            .iter()
            .map(|r| format!("{} {}", r.method, r.target))
            .collect();
        let base = "/v1/workspaces/w/lakehouses/lh/livyapi/versions/2023-12-01/sessions";
        let expected: Vec<String> = [
            ("POST", ""),
            ("GET", "/s-1"),
            ("GET", "/s-1"),
            ("POST", "/s-1/statements"),
            ("GET", "/s-1/statements/0"),
            ("GET", "/s-1/statements/0"),
            ("DELETE", "/s-1"),
        ]
        .iter()
        .map(|(m, rest)| format!("{m} {base}{rest}"))
        .collect();
        assert_eq!(targets, expected);
        assert_eq!(requests[0].body_json()["name"], "rfm_x_session");
        let statement = requests[3].body_json();
        assert_eq!(statement["kind"], "pyspark");
        let code = statement["code"].as_str().unwrap();
        assert_eq!(
            cells_of(code),
            vec!["CONFIG = 1\nRFM_NO_MAIN = True\n", "main(CONFIG)\n"]
        );
        assert!(code.contains("exec(compile(_rfm_cell"));
    }

    #[test]
    fn an_exception_fails_the_program_but_not_the_session() {
        let server = FakeServer::start(vec![
            Reply::status(202).json(r#"{"id":"s-1"}"#),
            Reply::status(200).json(r#"{"id":"s-1","state":"idle"}"#),
            Reply::status(201).json(
                r#"{"id":0,"state":"available","output":{"status":"error","ename":"ValueError","evalue":"bad","traceback":["Traceback\n","  line 3\n","ValueError: bad\n"]}}"#,
            ),
            Reply::status(201)
                .json(r#"{"id":1,"state":"available","output":{"status":"ok"}}"#),
            Reply::status(200).json("{}"),
        ]);
        let clock = Arc::new(FakeClock::new());
        let fabric = client(&server, &clock);
        let session = SparkSession::open(
            &fabric,
            "w",
            "lh",
            "n",
            SessionPolicy::default(),
            &mut |_| {},
        )
        .unwrap();
        let run = session.run_notebook(
            NOTEBOOK,
            "the derive program",
            Duration::from_secs(60),
            &mut |_| {},
        );
        assert_eq!(run.job.status, "Failed");
        assert!(
            run.job
                .failure
                .as_deref()
                .unwrap()
                .starts_with("ValueError: bad")
        );
        assert!(
            run.problem
                .unwrap()
                .starts_with("the derive program ended as Failed")
        );
        assert!(session.broken().is_none());
        let next = session.run_notebook(NOTEBOOK, "the next", Duration::from_secs(60), &mut |_| {});
        assert_eq!(next.job.status, "Completed");
        session.close().unwrap();
        session.close().unwrap();
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|r| r.method == "DELETE")
                .count(),
            1
        );
    }

    #[test]
    fn a_session_that_dies_while_starting_is_an_error_and_is_deleted() {
        let server = FakeServer::start(vec![
            Reply::status(202).json(r#"{"id":"s-1"}"#),
            Reply::status(200)
                .json(r#"{"id":"s-1","state":"dead","log":["a","b","no executors"]}"#),
            Reply::status(404),
        ]);
        let clock = Arc::new(FakeClock::new());
        let fabric = client(&server, &clock);
        let error = SparkSession::open(
            &fabric,
            "w",
            "lh",
            "n",
            SessionPolicy::default(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(
            matches!(&error, Error::JobFailed { status, failure: Some(f), .. }
                if status == "the Spark session is dead"
                    && f.message.as_deref().unwrap().ends_with("no executors")),
            "{error:?}"
        );
        assert_eq!(server.requests().last().unwrap().method, "DELETE");
    }

    #[test]
    fn a_failed_request_breaks_the_session_and_later_programs_do_not_run() {
        let server = FakeServer::start(vec![
            Reply::status(202).json(r#"{"id":"s-1"}"#),
            Reply::status(200).json(r#"{"id":"s-1","state":"idle"}"#),
            Reply::status(404).json(r#"{"errorCode":"NotFound","message":"no session"}"#),
            Reply::status(404),
        ]);
        let clock = Arc::new(FakeClock::new());
        let fabric = client(&server, &clock);
        let session = SparkSession::open(
            &fabric,
            "w",
            "lh",
            "n",
            SessionPolicy::default(),
            &mut |_| {},
        )
        .unwrap();
        let run = session.run_notebook(NOTEBOOK, "the stage", Duration::from_secs(60), &mut |_| {});
        assert_eq!(run.job.status, "unknown");
        assert!(session.broken().is_some());
        let next =
            session.run_notebook(NOTEBOOK, "the derive", Duration::from_secs(60), &mut |_| {});
        assert_eq!(next.job.status, "unknown");
        assert!(next.problem.unwrap().starts_with("the derive did not run"));
        drop(session);
        // One statement, then only the delete.
        assert_eq!(server.requests().len(), 4);
    }
}
