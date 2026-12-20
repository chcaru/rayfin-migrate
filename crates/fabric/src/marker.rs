//! Local markers for Spark work started while holding a lane.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::livy::settle_orphaned_session;
use crate::{Error, FabricClient, JobSettlement};

const VERSION: u32 = 1;

/// The job marker directory beside a Spark lane lock.
#[derive(Debug, Clone)]
pub struct JobMarkers {
    dir: PathBuf,
    #[cfg(test)]
    inspect: Option<fn(&mut File)>,
}

impl JobMarkers {
    /// Locates the marker directory without creating it.
    #[must_use]
    pub fn beside(lock: &Path) -> Self {
        let mut dir = lock.as_os_str().to_owned();
        dir.push(".jobs");
        Self {
            dir: dir.into(),
            #[cfg(test)]
            inspect: None,
        }
    }

    pub(crate) fn write(
        &self,
        kind: Kind,
        workspace_id: &str,
        item_id: &str,
        id: &str,
        what: &str,
    ) -> io::Result<HeldMarker> {
        if id.contains(['/', '\\']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid job id",
            ));
        }
        let marker = Marker {
            version: VERSION,
            kind,
            workspace_id: workspace_id.to_owned(),
            item_id: item_id.to_owned(),
            id: id.to_owned(),
            what: what.to_owned(),
            pid: std::process::id(),
            started_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_secs(),
        };
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}-{id}.json", kind.as_str()));
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.lock()?;
        serde_json::to_writer(&mut file, &marker).map_err(io::Error::other)?;
        file.sync_data()?;
        #[cfg(test)]
        if let Some(inspect) = self.inspect {
            inspect(&mut file);
        }
        Ok(HeldMarker { path, file })
    }

    #[cfg(test)]
    pub(crate) fn with_inspector(mut self, inspect: fn(&mut File)) -> Self {
        self.inspect = Some(inspect);
        self
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    NotebookJob,
    SparkSession,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotebookJob => "notebookJob",
            Self::SparkSession => "sparkSession",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    version: u32,
    kind: Kind,
    workspace_id: String,
    item_id: String,
    id: String,
    what: String,
    pid: u32,
    started_unix: u64,
}

#[derive(Debug)]
pub(crate) struct HeldMarker {
    path: PathBuf,
    file: File,
}

impl HeldMarker {
    pub(crate) fn finish(self) -> io::Result<()> {
        match fs::remove_file(self.release()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub(crate) fn abandon(self) {
        drop(self);
    }

    fn release(self) -> PathBuf {
        drop(self.file);
        self.path
    }
}

/// A job marker found beside the lane, and what became of it when checked.
#[derive(Debug)]
#[non_exhaustive]
pub struct Orphan {
    /// The marker kind, or `unknown` if it could not be determined.
    pub kind: String,
    /// The job or session id, taken from the file name if the contents could not be read.
    pub id: String,
    /// What the job ran under, when the marker could be read.
    pub what: Option<String>,
    /// The process that started the job, when the marker could be read.
    pub pid: Option<u32>,
    /// What happened when the marker was checked.
    pub outcome: OrphanOutcome,
}

impl Orphan {
    /// Describes a checked marker; `what` and `pid` are absent if its contents were unavailable.
    #[must_use]
    pub fn new(
        kind: impl Into<String>,
        id: impl Into<String>,
        what: Option<String>,
        pid: Option<u32>,
        outcome: OrphanOutcome,
    ) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
            what,
            pid,
            outcome,
        }
    }

    fn from_name(path: &Path, outcome: OrphanOutcome) -> Self {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let (kind, id) = match name.split_once('-') {
            Some((kind @ ("notebookJob" | "sparkSession"), id)) => (kind, id),
            _ => ("unknown", name.as_ref()),
        };
        Self::new(kind, id, None, None, outcome)
    }
}

/// The result of checking and, when necessary, settling a job left in the Spark lane.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OrphanOutcome {
    /// The marker is locked, so no request was sent.
    HeldByLiveRun,
    /// The marker was invalid or used an unknown format version.
    Unreadable,
    /// The notebook job instance was not found.
    Gone,
    /// The job or session was already over, or ended on its own.
    Ended {
        /// The final status, or `not found` for an absent session.
        status: String,
    },
    /// The job or session was cancelled and was seen to stop.
    Cancelled,
    /// The job or session may still be running.
    MayBeRunning {
        /// Why its end could not be confirmed.
        message: String,
    },
    /// The check failed and the marker was kept.
    NotChecked {
        /// The error that prevented the check.
        error: String,
    },
}

impl fmt::Display for OrphanOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeldByLiveRun => f.write_str("held by a live run"),
            Self::Unreadable => f.write_str("unreadable"),
            Self::Gone => f.write_str("gone"),
            Self::Ended { status } => write!(f, "ended ({status})"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::MayBeRunning { message } => write!(f, "may be running: {message}"),
            Self::NotChecked { error } => write!(f, "not checked: {error}"),
        }
    }
}

/// Checks the lane's markers in file-name order. The caller holds the lane throughout.
pub fn settle_orphans(
    fabric: &FabricClient,
    markers: &JobMarkers,
    note: &mut dyn FnMut(&str),
) -> Vec<Orphan> {
    let Ok(entries) = fs::read_dir(&markers.dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension() == Some(OsStr::new("json")))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| settle_marker(fabric, path, note))
        .collect()
}

fn not_checked(error: impl fmt::Display) -> OrphanOutcome {
    OrphanOutcome::NotChecked {
        error: error.to_string(),
    }
}

fn settle_marker(fabric: &FabricClient, path: PathBuf, note: &mut dyn FnMut(&str)) -> Orphan {
    let file = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) => return Orphan::from_name(&path, not_checked(error)),
    };
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Orphan::from_name(&path, OrphanOutcome::HeldByLiveRun);
        }
        Err(TryLockError::Error(error)) => return Orphan::from_name(&path, not_checked(error)),
    }
    let marker = match serde_json::from_reader::<_, Marker>(BufReader::new(&file)) {
        Ok(marker) if marker.version == VERSION => marker,
        Err(error) if error.is_io() => return Orphan::from_name(&path, not_checked(error)),
        _ => {
            drop(file);
            let orphan = Orphan::from_name(&path, OrphanOutcome::Unreadable);
            if let Err(error) = fs::rename(&path, path.with_extension("json.unreadable")) {
                note(&format!(
                    "warning: cannot rename an unreadable Spark job marker: {error}"
                ));
            }
            return orphan;
        }
    };
    let outcome = match marker.kind {
        Kind::NotebookJob => settle_notebook(fabric, &marker, note),
        Kind::SparkSession => settle_orphaned_session(
            fabric,
            &marker.workspace_id,
            &marker.item_id,
            &marker.id,
            note,
        )
        .unwrap_or_else(not_checked),
    };
    let held = HeldMarker { path, file };
    if matches!(
        outcome,
        OrphanOutcome::Gone | OrphanOutcome::Ended { .. } | OrphanOutcome::Cancelled
    ) {
        if let Err(error) = held.finish() {
            note(&format!(
                "warning: cannot remove a Spark job marker: {error}"
            ));
        }
    } else {
        held.abandon();
    }
    Orphan::new(
        marker.kind.as_str(),
        marker.id,
        Some(marker.what),
        Some(marker.pid),
        outcome,
    )
}

fn settle_notebook(
    fabric: &FabricClient,
    marker: &Marker,
    note: &mut dyn FnMut(&str),
) -> OrphanOutcome {
    let (workspace, item, id) = (&marker.workspace_id, &marker.item_id, &marker.id);
    match fabric.get_job_instance(workspace, item, id) {
        Err(error) if error.status() == Some(404) => return OrphanOutcome::Gone,
        Err(error) => return not_checked(error),
        Ok(instance) if instance.is_terminal() => {
            return OrphanOutcome::Ended {
                status: instance.status,
            };
        }
        Ok(_) => {}
    }
    match fabric.settle_orphaned_job(workspace, item, id, &marker.what, marker.pid, note) {
        Ok(crate::JobInstance { status, .. }) | Err(Error::JobFailed { status, .. }) => {
            OrphanOutcome::Ended { status }
        }
        Err(Error::JobWaitFailed(failure)) if failure.settled == JobSettlement::Cancelled => {
            OrphanOutcome::Cancelled
        }
        Err(Error::JobWaitFailed(failure)) => OrphanOutcome::MayBeRunning {
            message: failure.to_string(),
        },
        Err(error) => not_checked(error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::HttpClient;
    use crate::fabric::{PollPolicy, SETTLE_TIMEOUT};
    use crate::testing::{FakeClock, FakeServer, Recorded, Reply, StaticTokens};

    fn client(server: &FakeServer) -> FabricClient {
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));
        FabricClient::with_base_url(http, server.base()).with_poll_policy(PollPolicy {
            interval: SETTLE_TIMEOUT / 3,
            ..PollPolicy::default()
        })
    }

    fn notebook(status: &str) -> Reply {
        Reply::status(200).json(&format!(r#"{{"id":"j","status":"{status}"}}"#))
    }

    fn check_marker(kind: Kind, replies: Vec<Reply>) -> (Orphan, bool, Vec<Recorded>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let markers = JobMarkers::beside(&dir.path().join("spark.lock"));
        let held = markers.write(kind, "w", "item", "j", "the job").unwrap();
        let path = held.path.clone();
        held.abandon();
        let server = FakeServer::start(replies);
        let mut notes = Vec::new();
        let mut results = settle_orphans(&client(&server), &markers, &mut |line| {
            notes.push(line.to_owned())
        });
        assert_eq!(results.len(), 1);
        let kept = path.exists();
        if kept {
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .unwrap()
                .try_lock()
                .unwrap();
        }
        (results.pop().unwrap(), kept, server.requests(), notes)
    }

    #[test]
    fn a_missing_marker_directory_sends_no_requests() {
        let dir = tempfile::tempdir().unwrap();
        let markers = JobMarkers::beside(&dir.path().join("spark.lock"));
        let server = FakeServer::start(vec![Reply::status(404)]);
        let results = settle_orphans(&client(&server), &markers, &mut |line| panic!("{line}"));
        assert!(results.is_empty());
        assert!(server.requests().is_empty());
    }

    #[test]
    fn a_locked_marker_is_kept_without_checking_the_job() {
        let dir = tempfile::tempdir().unwrap();
        let markers = JobMarkers::beside(&dir.path().join("spark.lock"));
        let held = markers
            .write(Kind::NotebookJob, "w", "item", "j", "the job")
            .unwrap();
        let server = FakeServer::start(vec![Reply::status(404)]);
        let results = settle_orphans(&client(&server), &markers, &mut |_| {});
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].outcome, OrphanOutcome::HeldByLiveRun);
        assert!(server.requests().is_empty());
        assert!(held.path.exists());
    }

    #[test]
    fn an_orphan_notebook_is_checked_cancelled_and_seen_to_stop() {
        let (orphan, kept, requests, notes) = check_marker(
            Kind::NotebookJob,
            vec![
                notebook("Running"),
                Reply::status(202),
                notebook("Cancelled"),
            ],
        );
        assert_eq!(orphan.outcome, OrphanOutcome::Cancelled);
        assert!(!kept);
        assert_eq!(
            notes,
            [format!(
                "the job (job instance j) of process {} is still running and nothing waits for \
                 it; cancelling it before going on",
                std::process::id()
            )]
        );
        assert_eq!(
            requests
                .iter()
                .map(|r| (r.method.as_str(), r.target.as_str()))
                .collect::<Vec<_>>(),
            [
                ("GET", "/v1/workspaces/w/items/item/jobs/instances/j"),
                (
                    "POST",
                    "/v1/workspaces/w/items/item/jobs/instances/j/cancel"
                ),
                ("GET", "/v1/workspaces/w/items/item/jobs/instances/j"),
            ]
        );
    }

    #[test]
    fn an_orphan_notebook_that_ends_before_its_cancel_takes_effect_says_so_without_a_failure() {
        let (orphan, kept, _, notes) = check_marker(
            Kind::NotebookJob,
            vec![
                notebook("Running"),
                Reply::status(202),
                notebook("Completed"),
            ],
        );
        assert_eq!(
            orphan.outcome,
            OrphanOutcome::Ended {
                status: "Completed".to_owned()
            }
        );
        assert!(!kept);
        assert_eq!(
            notes,
            [
                format!(
                    "the job (job instance j) of process {} is still running and nothing waits \
                     for it; cancelling it before going on",
                    std::process::id()
                ),
                format!(
                    "the job (job instance j) of process {} ended before the cancel took effect \
                     as Completed",
                    std::process::id()
                ),
            ]
        );
        assert!(notes.iter().all(|note| !note.contains("failed")));
    }

    #[test]
    fn an_orphan_notebook_that_completed_is_not_cancelled() {
        let (orphan, kept, requests, _) =
            check_marker(Kind::NotebookJob, vec![notebook("Completed")]);
        assert_eq!(
            orphan.outcome,
            OrphanOutcome::Ended {
                status: "Completed".to_owned()
            }
        );
        assert!(!kept);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
    }

    #[test]
    fn an_orphan_notebook_that_is_gone_loses_its_marker() {
        let (orphan, kept, requests, _) = check_marker(Kind::NotebookJob, vec![Reply::status(404)]);
        assert_eq!(orphan.outcome, OrphanOutcome::Gone);
        assert!(!kept);
        assert_eq!(requests.len(), 1);
    }

    #[test]
    fn an_orphan_notebook_still_running_at_the_deadline_keeps_its_marker() {
        let mut replies = vec![notebook("Running"), Reply::status(202)];
        replies.extend(std::iter::repeat_n(notebook("Running"), 4));
        let (orphan, kept, requests, _) = check_marker(Kind::NotebookJob, replies);
        let OrphanOutcome::MayBeRunning { message } = orphan.outcome else {
            panic!("{:?}", orphan.outcome);
        };
        assert!(
            message.contains(&format!("{} s later", SETTLE_TIMEOUT.as_secs())),
            "{message}"
        );
        assert!(
            message.contains(
                &Error::OrphanedJob {
                    pid: std::process::id()
                }
                .to_string()
            ),
            "{message}"
        );
        assert!(kept);
        assert_eq!(requests.len(), 6);
    }

    #[test]
    fn an_unauthorized_orphan_notebook_check_keeps_its_marker() {
        let (orphan, kept, requests, _) = check_marker(Kind::NotebookJob, vec![Reply::status(401)]);
        assert!(
            matches!(orphan.outcome, OrphanOutcome::NotChecked { error } if error.contains("401"))
        );
        assert!(kept);
        assert_eq!(requests.len(), 1);
    }

    #[test]
    fn an_idle_orphan_session_is_deleted_but_an_ended_one_is_not() {
        let (orphan, kept, requests, _) = check_marker(
            Kind::SparkSession,
            vec![
                Reply::status(200).json(r#"{"state":"idle"}"#),
                Reply::status(200),
                Reply::status(404),
            ],
        );
        assert_eq!(orphan.outcome, OrphanOutcome::Cancelled);
        assert!(!kept);
        assert_eq!(
            requests
                .iter()
                .map(|r| r.method.as_str())
                .collect::<Vec<_>>(),
            ["GET", "DELETE", "GET"]
        );
        assert!(requests.iter().all(|r| r.target
            == "/v1/workspaces/w/lakehouses/item/livyapi/versions/2023-12-01/sessions/j"));

        let (orphan, kept, requests, _) = check_marker(
            Kind::SparkSession,
            vec![Reply::status(200).json(r#"{"state":"dead"}"#)],
        );
        assert_eq!(
            orphan.outcome,
            OrphanOutcome::Ended {
                status: "dead".to_owned()
            }
        );
        assert!(!kept);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
    }

    #[test]
    fn invalid_and_unknown_version_markers_are_quarantined_in_name_order() {
        let dir = tempfile::tempdir().unwrap();
        let markers = JobMarkers::beside(&dir.path().join("spark.lock"));
        let held = markers
            .write(Kind::NotebookJob, "w", "item", "z", "the job")
            .unwrap();
        let newer = held.path.clone();
        held.abandon();
        let mut marker: serde_json::Value =
            serde_json::from_slice(&fs::read(&newer).unwrap()).unwrap();
        marker["version"] = 2.into();
        fs::write(&newer, serde_json::to_vec(&marker).unwrap()).unwrap();
        let invalid = markers.dir.join("notebookJob-a.json");
        fs::write(&invalid, b"{").unwrap();

        let server = FakeServer::start(vec![Reply::status(404)]);
        let results = settle_orphans(&client(&server), &markers, &mut |_| {});
        assert_eq!(
            results
                .iter()
                .map(|result| result.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "z"]
        );
        assert!(
            results
                .iter()
                .all(|result| result.outcome == OrphanOutcome::Unreadable)
        );
        assert!(server.requests().is_empty());
        for path in [invalid, newer] {
            assert!(!path.exists());
            assert!(path.with_extension("json.unreadable").is_file());
        }
    }
}
