//! The capture step of a batch: for each workbook, what Tableau computes for its published view
//! (`oracle capture`) and what Tableau draws (`oracle evidence`), so that a wave runs from its
//! manifest alone.
//!
//! The source is a public site that serves people: captures run one at a time, in the manifest's
//! order, with a pause between two calls. A refusal by the source (an HTTP 429 or 403, "too many
//! requests", "access denied"), or two workbooks in a row of which nothing could be captured,
//! stops the wave's remaining captures and says so; their workbooks run with what they have. A
//! capture that cannot be read whole is taken again as a partial one (`--allow-partial`), as a
//! person would: a story's worksheets, for example, never give their rows.
//!
//! Each capture the step writes has a stamp beside it (`<name>.stamp.json`): the workbook's
//! digest, the view and the digest of each file written. A capture whose stamp matches the
//! workbook, the view and the file is reused; one whose workbook or view has changed is taken
//! again. A capture without a stamp was put there by someone else and is used as given: nothing
//! says which workbook it was taken for.
//!
//! A data capture is taken again beside the one it replaces (`<name>.taking.json`) and moved
//! over it only once taken: when the new one fails, the earlier one is kept with its stamp, the
//! summary says so, and the run is given it only when it was taken for the same workbook. A
//! rendered view is staged with its screenshots and published as a pair; an older view not
//! taken for the same workbook is kept out of the run's lookup paths. A placeholder view
//! address starts no take ([`placeholder`]), but startup still recovers and sets evidence aside.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::batch::Job;
use crate::util;

/// The pause between two calls to the source.
pub const PAUSE: Duration = Duration::from_secs(5);

/// Where the summary of a batch's captures is written, under its output directory.
pub const SUMMARY: &str = "state/captures.json";

/// The two documents captured per workbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Tableau's data: `oracle capture`.
    Capture,
    /// Tableau's rendered view: `oracle evidence`.
    Evidence,
}

impl Kind {
    /// The `oracle` subcommand.
    pub fn command(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Evidence => "evidence",
        }
    }
}

/// One call of `oracle <kind>` as it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// Its exit code, when it exited.
    pub exit: Option<i32>,
    /// What it printed on stderr.
    pub stderr: String,
    /// The time limit it reached, when it was stopped there (with its browser).
    pub timed_out: Option<Duration>,
}

/// The cause named when a capture's process reached its time limit and was stopped.
pub const TIMED_OUT: &str = "captureTimedOut";

/// How long one `oracle capture` may take before it is stopped: a view that never settles
/// would otherwise hold every later workbook's capture (a wave lost 16 minutes to one).
pub const CAPTURE_LIMIT: Duration = Duration::from_secs(300);

/// The same for `oracle evidence`, which hovers marks and takes longer.
pub const EVIDENCE_LIMIT: Duration = Duration::from_secs(600);

/// Runs `oracle <kind> <view> --out <file>`, with `--allow-partial` when the flag is set.
pub type Source<'a> = dyn Fn(&Job, Kind, &Path, bool) -> Attempt + Sync + 'a;

/// What became of one document of one workbook. Its fields are camelCase like the rest of the
/// summary; a summary written before they were (`timed_out`, `view_url`) is still read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum Outcome {
    /// Captured by an earlier batch for this workbook and view, and unchanged since.
    Reused,
    /// There before, without a stamp: put there by someone else, used as is.
    Given,
    /// Captured now; `partial` when only with `--allow-partial`.
    Captured {
        /// Whether some sheets or sections could not be read.
        partial: bool,
        /// How long it took, both attempts.
        seconds: f64,
    },
    /// Not captured.
    Failed {
        /// The last error the capture printed, or [`TIMED_OUT`] and the limit.
        reason: String,
        /// How long it took, both attempts.
        seconds: f64,
        /// Whether it was stopped at its time limit (then it is not taken again partially).
        #[serde(
            default,
            rename = "timedOut",
            alias = "timed_out",
            skip_serializing_if = "std::ops::Not::not"
        )]
        timed_out: bool,
    },
    /// Not attempted: the captures had stopped.
    NotRun {
        /// Why they stopped.
        reason: String,
    },
    /// The document for the manifest's view could not be taken, and the one taken earlier, which
    /// it was to replace, was kept unchanged with its stamp.
    Kept {
        /// Why the new one could not be taken (as [`Outcome::Failed`]'s reason).
        reason: String,
        /// How long the attempt took.
        seconds: f64,
        /// The view the kept document was taken from, by its stamp.
        #[serde(rename = "viewUrl", alias = "view_url")]
        view_url: String,
        /// Whether the run is given it: its stamp names the same workbook.
        judged: bool,
        /// The folder beside the evidence target where an earlier view was kept out of lookup.
        #[serde(default, rename = "keptAside", skip_serializing_if = "Option::is_none")]
        kept_aside: Option<String>,
    },
}

impl Outcome {
    /// Whether the document is there for the run.
    pub fn present(&self) -> bool {
        matches!(
            self,
            Self::Reused | Self::Given | Self::Captured { .. } | Self::Kept { judged: true, .. }
        )
    }

    /// The source's time it took.
    pub fn seconds(&self) -> f64 {
        match self {
            Self::Captured { seconds, .. }
            | Self::Failed { seconds, .. }
            | Self::Kept { seconds, .. } => *seconds,
            _ => 0.0,
        }
    }
}

/// The cause named when a manifest's view address is plainly a placeholder.
pub const PLACEHOLDER: &str = "placeholderViewUrl";

/// Why a view address is plainly a placeholder and not a view, when it is: empty, not `http` or
/// `https`, on a top-level domain reserved for names that do not resolve (`.invalid`, `.test`,
/// `.example`, `.localhost`, RFC 2606), or holding a template's brackets or whitespace.
pub fn placeholder(view_url: &str) -> Option<String> {
    let url = view_url.trim();
    let why = if url.is_empty() {
        "it is empty".to_owned()
    } else if url.contains(char::is_whitespace) || url.contains(['<', '>', '{', '}']) {
        "it holds whitespace or a template's brackets".to_owned()
    } else {
        let Some(rest) = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
        else {
            return Some(format!(
                "{PLACEHOLDER}: the manifest's view `{url}` is a placeholder: it is not an http(s) address"
            ));
        };
        let host = rest
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default()
            .rsplit('@')
            .next()
            .unwrap_or_default();
        let host = host
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let tld = host
            .trim_end_matches('.')
            .rsplit('.')
            .next()
            .unwrap_or_default();
        if host.is_empty() {
            "it names no host".to_owned()
        } else if ["invalid", "test", "example", "localhost"].contains(&tld) {
            format!("its host `{host}` is on a reserved domain that does not resolve")
        } else {
            return None;
        }
    };
    Some(format!(
        "{PLACEHOLDER}: the manifest's view `{url}` is a placeholder: {why}"
    ))
}

/// The captures of one workbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Captured {
    /// The workbook's id.
    pub id: String,
    /// Tableau's data.
    pub capture: Outcome,
    /// Tableau's rendered view.
    pub evidence: Outcome,
}

/// The capture step of a batch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSummary {
    /// Per workbook, in the manifest's order.
    pub workbooks: Vec<Captured>,
    /// Why the captures stopped before the last workbook, when they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    /// The step's wall time, pauses included.
    pub seconds: f64,
    /// How many calls to the source it made at once at most (0 in a summary written before
    /// there were lanes, which made one).
    #[serde(default)]
    pub lanes: usize,
}

impl CaptureSummary {
    /// One line per fact: counts by outcome, and why the captures stopped.
    pub fn lines(&self) -> Vec<String> {
        let mut counts = BTreeMap::<String, usize>::new();
        for w in &self.workbooks {
            for (kind, outcome) in [("capture", &w.capture), ("evidence", &w.evidence)] {
                let what = match outcome {
                    Outcome::Reused => "reused",
                    Outcome::Given => "given",
                    Outcome::Captured { partial: false, .. } => "captured",
                    Outcome::Captured { partial: true, .. } => "captured partially",
                    Outcome::Failed { .. } => "failed",
                    Outcome::NotRun { .. } => "not run",
                    Outcome::Kept { .. } => "kept from before",
                };
                let kind = if kind == "capture" { "data" } else { kind };
                *counts.entry(format!("{kind} {what}")).or_default() += 1;
            }
        }
        let mut lines = vec![format!(
            "captures: {} workbooks in {:.0} s on {} lane(s): {}",
            self.workbooks.len(),
            self.seconds,
            self.lanes.max(1),
            counts
                .iter()
                .map(|(what, n)| format!("{n} {what}"))
                .collect::<Vec<_>>()
                .join(", ")
        )];
        for w in &self.workbooks {
            for (kind, outcome) in [("capture", &w.capture), ("evidence", &w.evidence)] {
                if let Outcome::Failed { reason, .. } = outcome {
                    lines.push(format!("captures: {} {kind} failed: {reason}", w.id));
                }
                if let Outcome::Kept {
                    reason,
                    view_url,
                    judged,
                    kept_aside,
                    ..
                } = outcome
                {
                    let view = if view_url.is_empty() {
                        "whose view its stamp did not name".to_owned()
                    } else {
                        format!("of {view_url} by its stamp")
                    };
                    let kept = match kept_aside {
                        Some(dir) => format!(
                            "kept aside unchanged in `{dir}` beside the evidence target; \
                             the run is not given it"
                        ),
                        None if *judged => "kept unchanged and the run judges on it (its stamp names the same workbook)".into(),
                        None => "kept unchanged; the run is not given it (its stamp names another workbook)".into(),
                    };
                    lines.push(format!(
                        "captures: {} {kind}: the manifest's view could not be captured ({reason}); \
                         the earlier {kind}, {view}, was {kept}", w.id
                    ));
                }
            }
        }
        if let Some(stopped) = &self.stopped {
            lines.push(format!("captures: stopped: {stopped}"));
        }
        lines
    }
}

/// The files a workbook's captures go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Targets {
    /// Tableau's data.
    pub capture: PathBuf,
    /// Tableau's rendered view.
    pub evidence: PathBuf,
}

/// Where a job's captures go: where the manifest says, else `<out>/captures/<id>.json`; the
/// rendered view beside the capture unless the manifest names its place.
pub fn targets(job: &Job, out: &Path) -> Targets {
    let capture = job
        .capture_target
        .clone()
        .unwrap_or_else(|| out.join("captures").join(format!("{}.json", job.id)));
    let evidence = job.evidence_target.clone().unwrap_or_else(|| {
        rfm_validate::gates::g4::TableauView::beside(&capture)
            .unwrap_or_else(|| capture.with_extension("evidence.json"))
    });
    Targets { capture, evidence }
}

/// A capture's stamp: what it was taken for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stamp {
    /// The workbook's digest.
    workbook: String,
    /// The view.
    view_url: String,
    /// The digest of each document written, by kind.
    #[serde(default)]
    files: BTreeMap<String, Part>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    sha256: String,
    partial: bool,
    /// The workbook and view this document was taken for, when not the stamp's: a capture kept
    /// after its retake for the stamp's view failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    taken_for: Option<TakenFor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TakenFor {
    workbook: String,
    view_url: String,
}

impl Stamp {
    /// What the document of `kind` on disk was taken for, by this stamp.
    fn taken_for(&self, kind: Kind) -> Option<(&Part, TakenFor)> {
        let part = self.files.get(kind.command())?;
        let taken_for = part.taken_for.clone().unwrap_or_else(|| TakenFor {
            workbook: self.workbook.clone(),
            view_url: self.view_url.clone(),
        });
        Some((part, taken_for))
    }
}

/// Where a data capture is taken again beside the one it replaces: `<name>.taking.json`.
fn taking_path(capture: &Path) -> PathBuf {
    let name = util::file_name(capture);
    let stem = name.strip_suffix(".json").unwrap_or(&name);
    capture.with_file_name(format!("{stem}.taking.json"))
}

/// The stamp beside a capture: `<name>.stamp.json` for `<name>.json`.
fn stamp_path(capture: &Path) -> PathBuf {
    let name = util::file_name(capture);
    let stem = name.strip_suffix(".json").unwrap_or(&name);
    capture.with_file_name(format!("{stem}.stamp.json"))
}

/// Staging changes the parent, not the basenames: the oracle stores screenshot references
/// relative to the JSON's parent, starting with the screenshot directory's name.
struct EvidenceFiles {
    json: PathBuf,
    screenshots: PathBuf,
    taking: PathBuf,
    kept: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum EvidenceEdit {
    Replace(Stamp),
    SetAside,
}

impl EvidenceFiles {
    fn new(json: &Path) -> Self {
        let name = util::file_name(json);
        let stem = name.strip_suffix(".json");
        let screenshots = stem.map_or_else(|| format!("{name}.files"), str::to_owned);
        let stem = stem.unwrap_or(&name);
        Self {
            json: json.to_owned(),
            screenshots: json.with_file_name(screenshots),
            taking: json.with_file_name(format!("{stem}.taking")),
            kept: json.with_file_name(format!("{stem}.kept")),
        }
    }

    fn pair_in(&self, dir: &Path) -> (PathBuf, PathBuf) {
        (
            dir.join(self.json.file_name().unwrap_or_default()),
            dir.join(self.screenshots.file_name().unwrap_or_default()),
        )
    }

    fn record(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.taken-for.json", util::file_name(&self.json)))
    }

    fn kept_part(&self) -> Result<Option<(Part, TakenFor)>, Error> {
        if !evidence_exists(&self.kept)? {
            return Ok(None);
        }
        let record = self.record(&self.kept);
        let part: Part = util::read_json(&record)?;
        let taken_for = part.taken_for.clone().ok_or_else(|| {
            Error::Step(format!("{} does not say what was kept", record.display()))
        })?;
        Ok(Some((part, taken_for)))
    }

    fn prepare(&self, edit: &EvidenceEdit) -> Result<(), Error> {
        let preparing = self.taking.join("preparing");
        util::write_json(&preparing, edit)?;
        evidence_rename(&preparing, &self.taking.join("prepared"))
    }

    /// Recover before reading the stamp or handing over a path. A default JSON is moved out
    /// first and moved back last, even on rollback.
    fn recover(&self, stamp_file: &Path) -> Result<(), Error> {
        let prepared = self.taking.join("prepared");
        if evidence_exists(&prepared)? {
            let new = self.taking.join("new");
            let (json, shots) = self.pair_in(&new);
            let older = self.taking.join("older");
            match util::read_json(&prepared)? {
                EvidenceEdit::Replace(stamp) if !evidence_exists(&json)? => {
                    util::write_json_whole(stamp_file, &stamp)?;
                    evidence_move_if_present(&self.kept, &older)?;
                }
                EvidenceEdit::Replace(_) => {
                    let (old_json, old_shots) = self.pair_in(&self.taking.join("old"));
                    if !evidence_exists(&shots)? {
                        evidence_rename(&self.screenshots, &shots)?;
                    }
                    evidence_move_if_present(&old_shots, &self.screenshots)?;
                    evidence_move_if_present(&old_json, &self.json)?;
                }
                EvidenceEdit::SetAside if evidence_exists(&new)? => {
                    evidence_move_if_present(&older, &self.kept)?;
                    evidence_move_if_present(&shots, &self.screenshots)?;
                    evidence_move_if_present(&json, &self.json)?;
                }
                EvidenceEdit::SetAside => {}
            }
            // Mark recovery complete before deleting any scratch it used to recognise the state.
            evidence_rename(&prepared, &self.taking.join("settled"))?;
        }
        util::remove_dir(&self.taking)
    }

    fn set_aside(&self, stamp_file: &Path, part: &Part) -> Result<(), Error> {
        let new = self.taking.join("new");
        util::write_json(&self.record(&new), part)?;
        self.prepare(&EvidenceEdit::SetAside)?;
        let (json, shots) = self.pair_in(&new);
        let moved = (|| {
            evidence_rename(&self.json, &json)?;
            evidence_move_if_present(&self.screenshots, &shots)?;
            evidence_move_if_present(&self.kept, &self.taking.join("older"))?;
            evidence_rename(&new, &self.kept)
        })();
        self.recover(stamp_file)?;
        moved
    }

    fn publish(
        &self,
        stamp_file: &Path,
        stamp: &mut Stamp,
        outcome: Outcome,
    ) -> Result<Outcome, Error> {
        let Outcome::Captured { partial, seconds } = outcome else {
            return Ok(outcome);
        };
        let (json, shots) = self.pair_in(&self.taking.join("new"));
        // Recovery uses a missing staged directory to recognise that it was already moved.
        if !fs::metadata(&shots)
            .map_err(Error::io("read", &shots))?
            .is_dir()
        {
            return Err(Error::Step(format!(
                "the staged screenshots at {} are not a directory",
                shots.display()
            )));
        }
        let mut next = stamp.clone();
        next.files.insert(
            Kind::Evidence.command().to_owned(),
            Part {
                sha256: util::sha256(&util::read(&json)?),
                partial,
                taken_for: None,
            },
        );
        let old = self.taking.join("old");
        fs::create_dir_all(&old).map_err(Error::io("create", &old))?;
        let (old_json, old_shots) = self.pair_in(&old);
        self.prepare(&EvidenceEdit::Replace(next.clone()))?;
        let moved = (|| {
            evidence_move_if_present(&self.json, &old_json)?;
            evidence_move_if_present(&self.screenshots, &old_shots)?;
            evidence_rename(&shots, &self.screenshots)?;
            evidence_rename(&json, &self.json) // Commit: the final JSON never names the old shots.
        })();
        self.recover(stamp_file)?;
        if let Err(error) = moved {
            return Ok(Outcome::Failed {
                reason: format!(
                    "the evidence was taken but could not replace {}: {error}",
                    self.json.display()
                ),
                seconds,
                timed_out: false,
            });
        }
        *stamp = next;
        Ok(outcome)
    }
}

fn evidence_exists(path: &Path) -> Result<bool, Error> {
    path.try_exists()
        .map_err(Error::io("check whether there is", path))
}

fn evidence_rename(from: &Path, to: &Path) -> Result<(), Error> {
    evidence_rename_with_retry(from, || fs::rename(from, to), std::thread::sleep)
        .map_err(Error::io("rename", from))
}

fn evidence_rename_with_retry(
    from: &Path,
    mut rename: impl FnMut() -> io::Result<()>,
    mut pause: impl FnMut(Duration),
) -> io::Result<()> {
    for _ in 0..4 {
        match rename() {
            Err(e)
                if e.kind() == io::ErrorKind::ResourceBusy || windows_rename_in_use(from, &e) =>
            {
                pause(Duration::from_millis(250));
            }
            result => return result,
        }
    }
    rename()
}

#[cfg(windows)]
fn windows_rename_in_use(from: &Path, error: &io::Error) -> bool {
    use std::os::windows::fs::OpenOptionsExt as _;

    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;

    fn has_open_file(dir: &Path) -> bool {
        fs::read_dir(dir).is_ok_and(|entries| {
            entries.filter_map(Result::ok).any(|entry| {
                entry.file_type().is_ok_and(|kind| {
                    let path = entry.path();
                    if kind.is_dir() {
                        has_open_file(&path)
                    } else {
                        kind.is_file()
                            && fs::OpenOptions::new()
                                .read(true)
                                .share_mode(0)
                                .open(path)
                                .is_err_and(|e| {
                                    matches!(
                                        e.raw_os_error(),
                                        Some(SHARING_VIOLATION | LOCK_VIOLATION)
                                    )
                                })
                    }
                })
            })
        })
    }

    match error.raw_os_error() {
        Some(SHARING_VIOLATION | LOCK_VIOLATION) => true,
        // Windows also reports access denied for a directory with an open descendant.
        // Confirm sharing contention before retrying an otherwise ambiguous denial.
        Some(ACCESS_DENIED) => has_open_file(from),
        _ => false,
    }
}

#[cfg(not(windows))]
fn windows_rename_in_use(_from: &Path, _error: &io::Error) -> bool {
    false
}

fn evidence_move_if_present(from: &Path, to: &Path) -> Result<(), Error> {
    if evidence_exists(from)? {
        evidence_rename(from, to)?;
    }
    Ok(())
}

/// Whether what a failed capture printed says the source refused it.
pub fn refusal(stderr: &str) -> Option<String> {
    stderr.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        let status = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "429" || word == "403");
        let phrase = [
            "too many requests",
            "access denied",
            "forbidden",
            "rate limit",
        ]
        .iter()
        .any(|p| lower.contains(p));
        (status || phrase).then(|| line.trim().to_owned())
    })
}

/// The last error line of what a capture printed.
fn last_error(attempt: &Attempt) -> String {
    let lines: Vec<&str> = attempt
        .stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines
        .iter()
        .rev()
        .find(|l| l.to_ascii_lowercase().starts_with("error"))
        .or(lines.last())
        .map_or_else(
            || {
                format!(
                    "exit {}",
                    attempt.exit.map_or("none".into(), |c| c.to_string())
                )
            },
            |l| (*l).to_owned(),
        )
}

/// Jobs as their captures make them ready, for the runs waiting on them.
#[derive(Debug, Default)]
pub struct Ready {
    jobs: Mutex<BTreeMap<String, Job>>,
    changed: Condvar,
}

impl Ready {
    /// Hands a job over, its captures set.
    pub fn put(&self, job: Job) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.insert(job.id.clone(), job);
        }
        self.changed.notify_all();
    }

    /// Waits for a job's captures and returns the job with them.
    pub fn take(&self, id: &str) -> Option<Job> {
        let mut jobs = self.jobs.lock().ok()?;
        loop {
            if let Some(job) = jobs.remove(id) {
                return Some(job);
            }
            jobs = self.changed.wait(jobs).ok()?;
        }
    }
}

/// Where the batch marks a workbook whose rendered view it is still taking, under its output
/// directory: `<id>.pending` there exists from before the workbook is handed to its run until the
/// view is taken or has failed, and the run waits for it to go before the gates that read the
/// view.
pub const PENDING: &str = "state/evidence-pending";

/// The marker of a workbook's rendered view still being taken.
pub fn pending_marker(out: &Path, id: &str) -> PathBuf {
    out.join(PENDING).join(format!("{id}.pending"))
}

/// Written beside a workbook's marker (`<id>.given`) before the marker goes, only when the
/// step's outcome gives the run its rendered view. A run that waited reads the view only when it
/// is there: a view withheld, a wait that ran out and a step that ended early all leave the run
/// without it, whatever lies at the view's path.
pub fn given_marker(marker: &Path) -> PathBuf {
    marker.with_extension("given")
}

/// What a run that waited for its rendered view is to do with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    /// The step gave it: read it.
    Given,
    /// The step could not take it, withheld it, or ended early: go on without it.
    Withheld,
    /// The marker was still there at the end of the wait: go on without it.
    TimedOut,
}

/// Waits, at most `wait`, for a workbook's marker to go, and says whether its view was given.
pub fn wait_for_view(marker: &Path, wait: Duration) -> Waited {
    let started = Instant::now();
    while marker.exists() && started.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(500).min(wait));
    }
    if marker.exists() {
        Waited::TimedOut
    } else if given_marker(marker).is_file() {
        Waited::Given
    } else {
        Waited::Withheld
    }
}

/// Whether a run's data path reads the rendered view's hovers now, and whether it defers them,
/// given the view's pending marker (none: the view is not being taken, so whatever is at the
/// evidence path is read): read when given; deferred while it is still being taken (the run
/// decides G1's layer-null rule again once it arrives); neither when withheld.
#[must_use]
pub fn hovers_now(marker: Option<&Path>) -> (bool, bool) {
    match marker.map(|marker| wait_for_view(marker, Duration::ZERO)) {
        None | Some(Waited::Given) => (true, false),
        Some(Waited::TimedOut) => (false, true),
        Some(Waited::Withheld) => (false, false),
    }
}

/// What a run concluded about Tableau's rendered view, once: the view it reads, and how the wait
/// for it went when the batch was still taking it.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewConclusion {
    /// The rendered view the run reads; `None` when it has none.
    pub path: Option<PathBuf>,
    /// The wait, when the view was pending: its seconds and what came of it.
    pub waited: Option<(f64, String)>,
}

/// A run's one conclusion about Tableau's rendered view. The first step that needs the view
/// concludes (waiting for a pending one); every later step reads the same conclusion, so a view
/// that lands after a wait ran out is read by none of them, and no two steps of a run judge on
/// different views.
#[derive(Debug)]
pub struct ViewWait {
    marker: Option<PathBuf>,
    evidence: Option<PathBuf>,
    beside: Option<PathBuf>,
    wait: Duration,
    concluded: Option<ViewConclusion>,
}

impl ViewWait {
    /// For a run given `evidence` (or a view `beside` its capture), pending while `marker` is
    /// there, waited for at most `wait`.
    #[must_use]
    pub const fn new(
        marker: Option<PathBuf>,
        evidence: Option<PathBuf>,
        beside: Option<PathBuf>,
        wait: Duration,
    ) -> Self {
        Self {
            marker,
            evidence,
            beside,
            wait,
            concluded: None,
        }
    }

    /// Whether the batch is still taking the view and the run has not concluded yet.
    #[cfg(test)]
    fn pending(&self) -> bool {
        self.concluded.is_none() && self.marker.is_some()
    }

    /// The conclusion so far; `None` before the first [`Self::conclude`].
    #[must_use]
    pub const fn concluded(&self) -> Option<&ViewConclusion> {
        self.concluded.as_ref()
    }

    /// Concludes, waiting for a pending view, on the first call; returns the conclusion and
    /// whether this call reached it.
    pub fn conclude(&mut self) -> (&ViewConclusion, bool) {
        let first = self.concluded.is_none();
        if first {
            self.concluded = Some(self.reach());
        }
        (
            self.concluded.as_ref().unwrap_or_else(|| unreachable!()),
            first,
        )
    }

    fn reach(&self) -> ViewConclusion {
        let mut given = true;
        let mut waited = None;
        if let Some(marker) = &self.marker {
            let started = std::time::Instant::now();
            let outcome = wait_for_view(marker, self.wait);
            given = outcome == Waited::Given;
            let arrived = given && self.evidence.as_deref().is_some_and(Path::is_file);
            let detail = match outcome {
                Waited::TimedOut => format!(
                    "the rendered view did not arrive within {} s: the run goes on without it",
                    self.wait.as_secs()
                ),
                Waited::Given if arrived => format!(
                    "the rendered view arrived after {:.0} s of waiting",
                    started.elapsed().as_secs_f64()
                ),
                Waited::Given => {
                    "the batch gave the rendered view but it is not at its path".into()
                }
                Waited::Withheld => {
                    "the batch could not take the rendered view, or withheld it".into()
                }
            };
            waited = Some((crate::util::seconds(started), detail));
        }
        // A view the batch did not give is not looked for beside the capture either.
        let path = given
            .then(|| self.evidence.clone().or_else(|| self.beside.clone()))
            .flatten()
            .filter(|path| path.is_file());
        ViewConclusion { path, waited }
    }
}

/// Removes every marker: a capture step that ended early must not leave a run waiting.
pub fn clear_pending(out: &Path) {
    let _ = std::fs::remove_dir_all(out.join(PENDING));
}

/// The most calls to the source at once: one lane takes the data captures and then rendered
/// views, the other only rendered views.
pub const MAX_LANES: usize = 2;

/// One workbook of the step.
struct Book {
    job: Job,
    targets: Targets,
    evidence_files: EvidenceFiles,
    stamp_file: PathBuf,
    marker: PathBuf,
    /// Why its view address is a placeholder, when it is: nothing is called or deleted.
    placeholder: Option<String>,
    /// The data capture this step took earlier and is to replace, when there is one: the view it
    /// was taken from and whether it was taken for this workbook.
    earlier_capture: Option<(String, bool)>,
    /// The same for the rendered view.
    earlier_evidence: Option<(String, bool)>,
    /// The folder's name, when the earlier view is kept out of the run's lookup paths.
    evidence_aside: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct Calls {
    made: bool,
    took: bool,
}

/// What the lanes share.
struct Shared {
    stamps: Vec<Stamp>,
    capture: Vec<Option<Outcome>>,
    evidence: Vec<Option<Outcome>>,
    handed: Vec<bool>,
    /// The calls this step made to the source for each workbook: whether any, and whether any
    /// took its document. Kept, reused and refused-by-name documents made none.
    calls: Vec<Calls>,
    next_capture: usize,
    next_evidence: usize,
    stopped: Option<String>,
    empty_in_a_row: usize,
    error: Option<Error>,
}

impl Shared {
    /// The job as its run is to be given it now: each document that is there, and the rendered
    /// view with its marker while it is still being taken.
    fn handover(&self, i: usize, book: &Book) -> Job {
        let mut job = book.job.clone();
        let capture = self.capture[i].as_ref();
        job.capture = capture
            .is_some_and(Outcome::present)
            .then(|| book.targets.capture.clone());
        job.capture_view = match capture {
            Some(Outcome::Kept {
                view_url,
                judged: true,
                ..
            }) if *view_url != job.view_url => Some(view_url.clone()),
            _ => None,
        };
        match &self.evidence[i] {
            Some(evidence) => {
                job.evidence = evidence.present().then(|| book.targets.evidence.clone());
                job.evidence_pending = None;
            }
            None => {
                job.evidence = Some(book.targets.evidence.clone());
                job.evidence_pending = Some(book.marker.clone());
            }
        }
        job
    }

    /// Counts a workbook of which every call this step made failed, once both its documents are
    /// known. What the run ends up with does not count: a document kept from before after a
    /// failed retake is no sign that the source answers, and a view refused by name made no call.
    fn judge(&mut self, i: usize) {
        if self.capture[i].is_none() || self.evidence[i].is_none() {
            return;
        }
        let calls = self.calls[i];
        if calls.made && !calls.took {
            self.empty_in_a_row += 1;
        } else if calls.made {
            self.empty_in_a_row = 0;
        }
        if self.empty_in_a_row >= 2 && self.stopped.is_none() {
            self.stopped = Some(
                "nothing could be captured for two workbooks in a row: the source may be refusing"
                    .to_owned(),
            );
        }
    }
}

/// Runs the capture step over `jobs` on `lanes` lanes (1 to [`MAX_LANES`]): the first takes
/// every data capture in the manifest's order, then rendered views; the others take rendered
/// views in the manifest's order from the start. Each lane pauses `pause` between two of its
/// calls. A job is handed to `ready` as soon as its data capture is there, with its rendered
/// view either there or marked pending ([`pending_marker`]), which its run waits for only at the
/// gates that read it; once a pending view is taken or has failed, the job is handed over again
/// as it now is. Writes the summary under `out` and returns it.
///
/// # Errors
///
/// I/O errors staging, publishing or recovering rendered evidence, or writing a stamp, a
/// marker or the summary.
pub fn run(
    jobs: &[Job],
    out: &Path,
    source: &Source<'_>,
    pause: Duration,
    lanes: usize,
    ready: &(dyn Fn(Job) + Sync),
    progress: &(dyn Fn(&str) + Sync),
) -> Result<CaptureSummary, Error> {
    let started = Instant::now();
    let lanes = lanes.clamp(1, MAX_LANES);
    let mut books = Vec::with_capacity(jobs.len());
    let mut shared = Shared {
        stamps: Vec::new(),
        capture: Vec::new(),
        evidence: Vec::new(),
        handed: vec![false; jobs.len()],
        calls: vec![Calls::default(); jobs.len()],
        next_capture: 0,
        next_evidence: 0,
        stopped: None,
        empty_in_a_row: 0,
        error: None,
    };
    let (mut capture_tasks, mut evidence_tasks) = (Vec::new(), Vec::new());
    for (i, job) in jobs.iter().enumerate() {
        let targets = targets(job, out);
        let evidence_files = EvidenceFiles::new(&targets.evidence);
        let placeholder = placeholder(&job.view_url);
        let workbook = util::read(&job.workbook)
            .map(|b| util::sha256(&b))
            .unwrap_or_default();
        let stamp_file = stamp_path(&targets.capture);
        evidence_files.recover(&stamp_file)?;
        let old: Stamp = util::read_json(&stamp_file).unwrap_or_default();
        let current = old.workbook == workbook && old.view_url == job.view_url;
        let on_disk = |file: &Path| util::read(file).ok().map(|b| util::sha256(&b));
        let known = |kind: Kind, file: &Path| -> Option<Outcome> {
            let on_disk = on_disk(file);
            let stamped = old.taken_for(kind);
            match (&on_disk, &stamped) {
                (Some(disk), Some((part, taken_for)))
                    if taken_for.workbook == workbook
                        && (kind == Kind::Capture || !taken_for.workbook.is_empty())
                        && taken_for.view_url == job.view_url
                        && *disk == part.sha256 =>
                {
                    Some(Outcome::Reused)
                }
                // There, and not what this step wrote for another workbook or view.
                (Some(disk), stamped)
                    if stamped
                        .as_ref()
                        .is_none_or(|(part, _)| part.sha256 != *disk) =>
                {
                    Some(Outcome::Given)
                }
                _ => None,
            }
        };
        // What this step wrote earlier and is now to replace: the view it was taken from and
        // whether for this workbook.
        let earlier = |kind: Kind, file: &Path| -> Option<(Part, TakenFor)> {
            let (part, taken_for) = old.taken_for(kind)?;
            (on_disk(file).as_ref() == Some(&part.sha256)).then(|| (part.clone(), taken_for))
        };
        let capture = known(Kind::Capture, &targets.capture);
        let evidence = known(Kind::Evidence, &targets.evidence);
        let earlier_capture = capture
            .is_none()
            .then(|| earlier(Kind::Capture, &targets.capture))
            .flatten();
        let mut evidence_aside = None;
        let earlier_evidence = if evidence.is_some() {
            None
        } else if let Some((mut part, taken_for)) = earlier(Kind::Evidence, &targets.evidence) {
            if taken_for.workbook.is_empty() || taken_for.workbook != workbook {
                // A run given no view can look beside its capture if it never waited.
                // Put an ineligible pair out of reach before any handover.
                part.taken_for = Some(taken_for.clone());
                evidence_files.set_aside(&stamp_file, &part)?;
                evidence_aside = Some(util::file_name(&evidence_files.kept));
            }
            Some((part, taken_for))
        } else {
            let kept = evidence_files.kept_part()?;
            evidence_aside = kept.as_ref().map(|_| util::file_name(&evidence_files.kept));
            kept
        };
        let marker = pending_marker(out, &job.id);
        if capture.is_none() {
            capture_tasks.push(i);
        }
        if evidence.is_none() {
            evidence_tasks.push(i);
            // One left by an earlier batch must not give this batch's view.
            let given = given_marker(&marker);
            if given.exists() {
                std::fs::remove_file(&given).map_err(Error::io("remove", &given))?;
            }
            util::write(&marker, job.view_url.as_bytes())?;
        }
        shared.stamps.push(if current {
            old.clone()
        } else {
            // A document kept from before stays described by what it was taken for, so that it
            // is neither reused for the new view nor taken for one put there by hand.
            let files = [
                (Kind::Capture, &earlier_capture),
                (Kind::Evidence, &earlier_evidence),
            ]
            .into_iter()
            .filter_map(|(kind, earlier)| {
                let (part, taken_for) = earlier.clone()?;
                Some((
                    kind.command().to_owned(),
                    Part {
                        taken_for: Some(taken_for),
                        ..part
                    },
                ))
            })
            .collect();
            Stamp {
                workbook: workbook.clone(),
                view_url: job.view_url.clone(),
                files,
            }
        });
        shared.capture.push(capture);
        shared.evidence.push(evidence);
        let judged = |e: Option<(Part, TakenFor)>| {
            e.map(|(_, t)| {
                let same = t.workbook == workbook;
                (t.view_url, same)
            })
        };
        books.push(Book {
            job: job.clone(),
            targets,
            evidence_files,
            stamp_file,
            marker,
            placeholder,
            earlier_capture: judged(earlier_capture),
            earlier_evidence: earlier_evidence.map(|(_, t)| {
                let same =
                    evidence_aside.is_none() && !t.workbook.is_empty() && t.workbook == workbook;
                (t.view_url, same)
            }),
            evidence_aside,
        });
    }
    // The jobs whose data capture is there already start now.
    for (i, book) in books.iter().enumerate() {
        if shared.capture[i].is_some() {
            shared.handed[i] = true;
            ready(shared.handover(i, book));
        }
    }
    let shared = Mutex::new(shared);
    let lane = |first: bool| {
        let mut called = false;
        loop {
            let task = {
                let Ok(mut s) = shared.lock() else { return };
                if s.error.is_some() {
                    return;
                }
                let task = if first && s.next_capture < capture_tasks.len() {
                    s.next_capture += 1;
                    Some((capture_tasks[s.next_capture - 1], Kind::Capture))
                } else if s.next_evidence < evidence_tasks.len() {
                    s.next_evidence += 1;
                    Some((evidence_tasks[s.next_evidence - 1], Kind::Evidence))
                } else {
                    None
                };
                task.map(|(i, kind)| (i, kind, s.stopped.clone()))
            };
            let Some((i, kind, stopped)) = task else {
                return;
            };
            let book = &books[i];
            let mut refused = None;
            let calls_source = stopped.is_none() && book.placeholder.is_none();
            let attempt = match (stopped, &book.placeholder) {
                (Some(reason), _) => Ok(Outcome::NotRun { reason }),
                // Refused by name: no take starts.
                (None, Some(why)) => Ok(Outcome::Failed {
                    reason: why.clone(),
                    seconds: 0.0,
                    timed_out: false,
                }),
                (None, None) => {
                    if called {
                        std::thread::sleep(pause);
                    }
                    called = true;
                    progress(&format!("captures: {} {}", book.job.id, kind.command()));
                    take(book, kind, source, &mut refused)
                }
            };
            let written = match (&attempt, kind) {
                (Ok(Outcome::Captured { partial, .. }), Kind::Capture) => {
                    util::read(&book.targets.capture).map(|b| Some((util::sha256(&b), *partial)))
                }
                _ => Ok(None),
            };
            let (line, handover) = {
                let Ok(mut s) = shared.lock() else { return };
                if s.error.is_some() {
                    return;
                }
                if let Some(line) = refused {
                    s.stopped.get_or_insert(line);
                }
                if calls_source {
                    s.calls[i].made = true;
                    s.calls[i].took |= matches!(attempt, Ok(Outcome::Captured { .. }));
                }
                let result = attempt.and_then(|outcome| match kind {
                    Kind::Capture => Ok(outcome),
                    Kind::Evidence => {
                        book.evidence_files
                            .publish(&book.stamp_file, &mut s.stamps[i], outcome)
                    }
                });
                let outcome = match result {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        s.error.get_or_insert(error);
                        return;
                    }
                };
                let (earlier, aside) = match kind {
                    Kind::Capture => (&book.earlier_capture, None),
                    Kind::Evidence => (&book.earlier_evidence, book.evidence_aside.as_ref()),
                };
                let keep = |reason, seconds, (view_url, judged): &(String, bool)| Outcome::Kept {
                    reason,
                    seconds,
                    view_url: view_url.clone(),
                    judged: *judged,
                    kept_aside: aside.cloned(),
                };
                let outcome = match (outcome, earlier) {
                    (
                        Outcome::Failed {
                            reason, seconds, ..
                        },
                        Some(earlier),
                    ) => keep(reason, seconds, earlier),
                    // Skipped: what this step took earlier stays, judged as after a failure.
                    (Outcome::NotRun { reason }, Some(earlier)) => keep(reason, 0.0, earlier),
                    (outcome, _) => outcome,
                };
                let mut line = format!(
                    "captures: {}: {} {}",
                    book.job.id,
                    kind.command(),
                    word(&outcome)
                );
                if let Outcome::Kept {
                    kept_aside: Some(dir),
                    ..
                } = &outcome
                {
                    line.push_str(&format!(
                        "; kept aside in `{dir}` beside the evidence target"
                    ));
                }
                match written {
                    Ok(Some((sha256, partial))) => {
                        s.stamps[i].files.insert(
                            kind.command().to_owned(),
                            Part {
                                sha256,
                                partial,
                                taken_for: None,
                            },
                        );
                        // Whole or not at all: a torn stamp reads as none, and every document
                        // beside it would then count as given by hand.
                        if let Err(e) = util::write_json_whole(&book.stamp_file, &s.stamps[i]) {
                            s.error.get_or_insert(e);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        s.error.get_or_insert(e);
                    }
                }
                match kind {
                    Kind::Capture => s.capture[i] = Some(outcome),
                    Kind::Evidence => {
                        if outcome.present()
                            && let Err(e) = util::write(&given_marker(&book.marker), b"")
                        {
                            s.error.get_or_insert(e);
                        }
                        s.evidence[i] = Some(outcome);
                        let _ = std::fs::remove_file(&book.marker);
                    }
                }
                s.judge(i);
                // A job is first handed over on its data capture; a view taken before it waits.
                let hand = kind == Kind::Capture || s.handed[i];
                s.handed[i] |= hand;
                (line, hand.then(|| s.handover(i, book)))
            };
            progress(&line);
            if let Some(job) = handover {
                ready(job);
            }
        }
    };
    std::thread::scope(|scope| {
        for n in 0..lanes {
            let lane = &lane;
            scope.spawn(move || lane(n == 0));
        }
    });
    let mut shared = shared
        .into_inner()
        .map_err(|_| Error::Step("a capture lane panicked".to_owned()))?;
    if let Some(e) = shared.error.take() {
        clear_pending(out);
        return Err(e);
    }
    let mut summary = CaptureSummary {
        lanes,
        stopped: shared.stopped.clone(),
        ..CaptureSummary::default()
    };
    for (i, book) in books.iter().enumerate() {
        let not_run = || Outcome::NotRun {
            reason: shared.stopped.clone().unwrap_or_default(),
        };
        summary.workbooks.push(Captured {
            id: book.job.id.clone(),
            capture: shared.capture[i].clone().unwrap_or_else(not_run),
            evidence: shared.evidence[i].clone().unwrap_or_else(not_run),
        });
    }
    summary.seconds = util::seconds(started);
    util::write_json(&out.join(SUMMARY), &summary)?;
    Ok(summary)
}

fn word(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Reused => "reused",
        Outcome::Given => "given",
        Outcome::Captured { partial: false, .. } => "captured",
        Outcome::Captured { partial: true, .. } => "captured partially",
        Outcome::Failed { .. } => "failed",
        Outcome::NotRun { .. } => "not run",
        Outcome::Kept { .. } => "failed; the earlier one kept",
    }
}

/// Takes one document: whole, else partial; a refusal sets `stopped`. A data capture is moved
/// over the old one here; evidence waits in staging to be published with its stamp.
fn take(
    book: &Book,
    kind: Kind,
    source: &Source<'_>,
    stopped: &mut Option<String>,
) -> Result<Outcome, Error> {
    let started = Instant::now();
    if kind == Kind::Evidence {
        let evidence = &book.evidence_files;
        let new = evidence.taking.join("new");
        let (target, shots) = evidence.pair_in(&new);
        let clean = || {
            util::remove_dir(&new)?;
            fs::create_dir_all(&shots).map_err(Error::io("create", &shots))
        };
        clean()?;
        let outcome = take_into(&book.job, kind, &target, source, stopped, started, clean)?;
        if !matches!(outcome, Outcome::Captured { .. }) {
            util::remove_dir(&evidence.taking)?;
        }
        return Ok(outcome);
    }

    let file = &book.targets.capture;
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let target = taking_path(file);
    let _ = fs::remove_file(&target);
    let outcome = take_into(
        &book.job,
        kind,
        &target,
        source,
        stopped,
        started,
        || Ok(()),
    )?;
    if matches!(outcome, Outcome::Captured { .. }) {
        if let Err(e) = fs::rename(&target, file) {
            let _ = fs::remove_file(&target);
            return Ok(Outcome::Failed {
                reason: format!(
                    "the {} was taken but could not replace {}: {e}",
                    kind.command(),
                    file.display()
                ),
                seconds: util::seconds(started),
                timed_out: false,
            });
        }
    } else {
        let _ = fs::remove_file(&target);
    }
    Ok(outcome)
}

/// [`take`] into `file`.
fn take_into(
    job: &Job,
    kind: Kind,
    file: &Path,
    source: &Source<'_>,
    stopped: &mut Option<String>,
    started: Instant,
    before_retry: impl FnOnce() -> Result<(), Error>,
) -> Result<Outcome, Error> {
    let mut attempt = source(job, kind, file, false);
    // A view that did not settle in the limit would not settle for a partial capture either.
    if attempt.exit != Some(0) && attempt.timed_out.is_none() && refusal(&attempt.stderr).is_none()
    {
        before_retry()?;
        attempt = source(job, kind, file, true);
        if attempt.exit == Some(0) {
            return Ok(Outcome::Captured {
                partial: true,
                seconds: util::seconds(started),
            });
        }
    }
    if attempt.exit == Some(0) {
        return Ok(Outcome::Captured {
            partial: false,
            seconds: util::seconds(started),
        });
    }
    if let Some(line) = refusal(&attempt.stderr) {
        *stopped = Some(format!(
            "the source refused the {} of {}: {line}",
            kind.command(),
            job.id
        ));
    }
    if let Some(limit) = attempt.timed_out {
        let _ = fs::remove_file(file);
        return Ok(Outcome::Failed {
            reason: format!(
                "{TIMED_OUT}: the {} did not finish within {} s and was stopped",
                kind.command(),
                limit.as_secs()
            ),
            seconds: util::seconds(started),
            timed_out: true,
        });
    }
    Ok(Outcome::Failed {
        reason: last_error(&attempt),
        seconds: util::seconds(started),
        timed_out: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(dir: &Path, id: &str) -> Job {
        let workbook = dir.join(format!("{id}.twbx"));
        if !workbook.exists() {
            std::fs::write(&workbook, id).unwrap();
        }
        Job {
            id: id.to_owned(),
            workbook,
            view_url: format!("https://example.com/views/{id}/Board"),
            capture: None,
            capture_view: None,
            evidence: None,
            evidence_pending: None,
            capture_target: None,
            evidence_target: None,
            staging_id: None,
            model_id: None,
            workspace: None,
            lakehouse: None,
            no_stage: false,
            time_zones: Vec::new(),
            control: false,
            sample: None,
        }
    }

    /// A source that writes `{"<id>": "<kind>"}` and answers as `answer` says for each call.
    fn source<'a>(
        calls: &'a Mutex<Vec<String>>,
        answer: &'a (dyn Fn(&str, Kind, bool) -> Attempt + Sync),
    ) -> impl Fn(&Job, Kind, &Path, bool) -> Attempt + Sync + 'a {
        move |job, kind, file, partial| {
            calls.lock().unwrap().push(format!(
                "{} {}{}",
                job.id,
                kind.command(),
                if partial { " partial" } else { "" }
            ));
            let attempt = answer(&job.id, kind, partial);
            if attempt.exit == Some(0) {
                std::fs::write(file, format!("{{\"{}\": \"{}\"}}", job.id, kind.command()))
                    .unwrap();
            }
            attempt
        }
    }

    fn ok() -> Attempt {
        Attempt {
            exit: Some(0),
            stderr: String::new(),
            timed_out: None,
        }
    }

    fn failed(stderr: &str) -> Attempt {
        Attempt {
            exit: Some(1),
            stderr: stderr.to_owned(),
            timed_out: None,
        }
    }

    /// The summary and each job as last handed over, in the manifest's order, on one lane.
    fn run_all(dir: &Path, jobs: &[Job], source: &Source<'_>) -> (CaptureSummary, Vec<Job>) {
        let (summary, handed) = run_lanes(dir, jobs, source, 1);
        let last = jobs
            .iter()
            .map(|job| {
                handed
                    .iter()
                    .rev()
                    .find(|h| h.id == job.id)
                    .cloned()
                    .expect("every job is handed over")
            })
            .collect();
        (summary, last)
    }

    /// The summary and every handover, in order.
    fn run_lanes(
        dir: &Path,
        jobs: &[Job],
        source: &Source<'_>,
        lanes: usize,
    ) -> (CaptureSummary, Vec<Job>) {
        let readied = Mutex::new(Vec::new());
        let summary = run(
            jobs,
            dir,
            source,
            Duration::ZERO,
            lanes,
            &|job| readied.lock().unwrap().push(job),
            &|_| {},
        )
        .unwrap();
        (summary, readied.into_inner().unwrap())
    }

    #[test]
    fn outcome_fields_are_written_camel_case_and_a_summary_with_the_old_names_is_still_read() {
        let kept = Outcome::Kept {
            reason: "r".to_owned(),
            seconds: 1.0,
            view_url: "https://example.org/views/a".to_owned(),
            judged: true,
            kept_aside: None,
        };
        let failed = Outcome::Failed {
            reason: "r".to_owned(),
            seconds: 2.0,
            timed_out: true,
        };
        let written = serde_json::to_value(CaptureSummary {
            workbooks: vec![Captured {
                id: "a".to_owned(),
                capture: kept.clone(),
                evidence: failed.clone(),
            }],
            ..CaptureSummary::default()
        })
        .unwrap();
        let book = &written["workbooks"][0];
        assert_eq!(book["capture"]["viewUrl"], "https://example.org/views/a");
        assert_eq!(book["evidence"]["timedOut"], true);
        assert!(book["capture"].get("view_url").is_none());
        assert!(book["evidence"].get("timed_out").is_none());

        let old: CaptureSummary = serde_json::from_value(serde_json::json!({
            "workbooks": [{
                "id": "a",
                "capture": {
                    "outcome": "kept", "reason": "r", "seconds": 1.0,
                    "view_url": "https://example.org/views/a", "judged": true
                },
                "evidence": {"outcome": "failed", "reason": "r", "seconds": 2.0, "timed_out": true}
            }],
            "seconds": 0.0
        }))
        .unwrap();
        assert_eq!(old.workbooks[0].capture, kept);
        assert_eq!(old.workbooks[0].evidence, failed);
    }

    #[test]
    fn captures_are_taken_once_reused_while_current_and_taken_again_when_the_workbook_changes() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = [job(dir.path(), "a"), job(dir.path(), "b")];
        let calls = Mutex::new(Vec::new());
        let answer = |id: &str, kind: Kind, partial: bool| match (id, kind, partial) {
            // A story: the whole capture fails, the partial one is written.
            ("b", Kind::Capture, false) => failed("error: the capture is partial (13 failure(s))"),
            _ => ok(),
        };
        let source = source(&calls, &answer);
        let (summary, ready) = run_all(dir.path(), &jobs, &source);
        assert_eq!(
            *calls.lock().unwrap(),
            [
                "a capture",
                "b capture",
                "b capture partial",
                "a evidence",
                "b evidence"
            ],
            "on one lane, the data captures first"
        );
        assert!(matches!(
            summary.workbooks[1].capture,
            Outcome::Captured { partial: true, .. }
        ));
        let a = &ready[0];
        assert!(a.capture.as_ref().unwrap().ends_with("captures/a.json"));
        assert!(
            a.evidence
                .as_ref()
                .unwrap()
                .ends_with("captures/a.evidence.json"),
            "beside the capture, where the run looks"
        );
        assert!(dir.path().join("captures/a.stamp.json").is_file());
        assert!(dir.path().join(SUMMARY).is_file());

        // Again: nothing is taken.
        calls.lock().unwrap().clear();
        let (summary, _) = run_all(dir.path(), &jobs, &source);
        assert!(calls.lock().unwrap().is_empty());
        assert!(
            summary
                .workbooks
                .iter()
                .all(|w| w.capture == Outcome::Reused && w.evidence == Outcome::Reused)
        );

        // A new workbook is captured again; a capture put there by hand is used as given.
        std::fs::write(&jobs[0].workbook, "a, changed").unwrap();
        std::fs::write(dir.path().join("captures/b.json"), "{\"by\": \"hand\"}").unwrap();
        let (summary, _) = run_all(dir.path(), &jobs, &source);
        assert_eq!(*calls.lock().unwrap(), ["a capture", "a evidence"]);
        assert_eq!(summary.workbooks[1].capture, Outcome::Given);
        assert_eq!(summary.workbooks[1].evidence, Outcome::Reused);
    }

    #[test]
    fn a_retake_that_fails_leaves_the_bytes_of_the_old_capture_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let mut jobs = [job(dir.path(), "a")];
        let calls = Mutex::new(Vec::new());
        let fail = std::sync::atomic::AtomicBool::new(false);
        let answer = |_: &str, kind: Kind, _: bool| {
            if kind == Kind::Capture && fail.load(std::sync::atomic::Ordering::SeqCst) {
                failed("error: the view did not load")
            } else {
                ok()
            }
        };
        let inner = source(&calls, &answer);
        // A failing capture writes half a file where it was told to, as a process killed part
        // way would.
        let source = |job: &Job, kind: Kind, file: &Path, partial: bool| {
            let attempt = inner(job, kind, file, partial);
            if attempt.exit != Some(0) {
                std::fs::write(file, "{\"half").unwrap();
            }
            attempt
        };
        run_all(dir.path(), &jobs, &source);
        let capture = dir.path().join("captures/a.json");
        let before = std::fs::read(&capture).unwrap();
        let first_view = jobs[0].view_url.clone();

        // The manifest names another view, whose capture fails: the earlier one is kept.
        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        jobs[0].view_url = "https://example.com/views/a/Other".into();
        calls.lock().unwrap().clear();
        let (summary, ready) = run_all(dir.path(), &jobs, &source);
        assert_eq!(std::fs::read(&capture).unwrap(), before);
        assert!(!dir.path().join("captures/a.taking.json").exists());
        let Outcome::Kept {
            view_url, judged, ..
        } = &summary.workbooks[0].capture
        else {
            panic!("{:?}", summary.workbooks[0].capture)
        };
        assert_eq!((view_url.as_str(), *judged), (first_view.as_str(), true));
        assert_eq!(
            ready[0].capture.as_deref(),
            Some(capture.as_path()),
            "taken for the same workbook: judged on"
        );
        assert!(
            summary
                .lines()
                .iter()
                .any(|l| l.contains("was kept unchanged")
                    && l.contains(&first_view)
                    && l.contains("the view did not load"))
        );

        // Again: still not reused for the new view, and still kept.
        calls.lock().unwrap().clear();
        let (summary, _) = run_all(dir.path(), &jobs, &source);
        assert!(calls.lock().unwrap().iter().any(|c| c == "a capture"));
        assert!(matches!(summary.workbooks[0].capture, Outcome::Kept { .. }));
        assert_eq!(std::fs::read(&capture).unwrap(), before);

        // A placeholder is refused by name: nothing is called, nothing deleted.
        jobs[0].view_url = "https://unknown.invalid/a".into();
        let evidence = dir.path().join("captures/a.evidence.json");
        let evidence_before = std::fs::read(&evidence).unwrap();
        calls.lock().unwrap().clear();
        let (summary, _) = run_all(dir.path(), &jobs, &source);
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(std::fs::read(&capture).unwrap(), before);
        assert_eq!(std::fs::read(&evidence).unwrap(), evidence_before);
        let Outcome::Kept { reason, .. } = &summary.workbooks[0].capture else {
            panic!("{:?}", summary.workbooks[0].capture)
        };
        assert!(reason.starts_with(PLACEHOLDER), "{reason}");

        // Kept for another workbook: on disk, but the run is not given it.
        std::fs::write(&jobs[0].workbook, "a, changed").unwrap();
        jobs[0].view_url = "https://example.com/views/a/Other".into();
        let (summary, ready) = run_all(dir.path(), &jobs, &source);
        assert!(matches!(
            summary.workbooks[0].capture,
            Outcome::Kept { judged: false, .. }
        ));
        assert!(ready[0].capture.is_none());
        assert_eq!(std::fs::read(&capture).unwrap(), before);

        // A retake that succeeds replaces it.
        fail.store(false, std::sync::atomic::Ordering::SeqCst);
        let (summary, _) = run_all(dir.path(), &jobs, &source);
        assert!(matches!(
            summary.workbooks[0].capture,
            Outcome::Captured { .. }
        ));
        assert!(!dir.path().join("captures/a.taking.json").exists());
        let (summary, _) = run_all(dir.path(), &jobs, &source);
        assert_eq!(summary.workbooks[0].capture, Outcome::Reused);
    }

    const OLD_SHOTS: &[(&str, &str)] = &[
        ("s00-00.marks.png", "old marks"),
        ("s00-00.png", "old view"),
        ("s00-01.png", "old only"),
    ];
    const NEW_SHOTS: &[(&str, &str)] = &[
        ("s00-00.marks.png", "new marks"),
        ("s00-00.png", "new view"),
    ];

    fn evidence_bytes(shots: &[(&str, &str)]) -> Vec<u8> {
        let references: BTreeMap<_, _> = shots
            .iter()
            .map(|(name, bytes)| (format!("a.evidence/{name}"), bytes))
            .collect();
        serde_json::to_vec(&references).unwrap()
    }

    fn write_pair(json: &Path, shots: &[(&str, &str)]) {
        for (name, bytes) in shots {
            util::write(&json.with_extension("").join(name), bytes).unwrap();
        }
        util::write(json, evidence_bytes(shots)).unwrap();
    }

    // An explicit reader never needs the stamp to decide if the default JSON is there.
    fn assert_reader_safe(json: &Path) {
        if json.is_file() {
            let references: BTreeMap<String, String> = util::read_json(json).unwrap();
            for (file, bytes) in references {
                assert_eq!(
                    fs::read(json.parent().unwrap().join(file)).unwrap(),
                    bytes.as_bytes()
                );
            }
        }
    }

    fn assert_pair(json: &Path, shots: &[(&str, &str)]) {
        assert_eq!(fs::read(json).unwrap(), evidence_bytes(shots));
        assert_reader_safe(json);
        assert_eq!(
            util::files(&json.with_extension(""), &|_, _| true).unwrap(),
            shots.iter().map(|(name, _)| *name).collect::<Vec<_>>()
        );
    }

    fn evidence_attempt(file: &Path, kind: Kind, shots: &[(&str, &str)]) -> Attempt {
        match kind {
            Kind::Capture => fs::write(file, "{}").unwrap(),
            Kind::Evidence => write_pair(file, shots),
        }
        ok()
    }

    fn seed_pair(dir: &Path, job: &Job) -> EvidenceFiles {
        run_all(dir, std::slice::from_ref(job), &|_, kind, file, _| {
            evidence_attempt(file, kind, OLD_SHOTS)
        });
        let paths = EvidenceFiles::new(&dir.join("captures/a.evidence.json"));
        assert_pair(&paths.json, OLD_SHOTS);
        paths
    }

    fn fail_evidence(kind: Kind, file: &Path) -> Attempt {
        if kind == Kind::Evidence {
            write_pair(file, NEW_SHOTS);
            failed("error: the view did not load")
        } else {
            evidence_attempt(file, kind, NEW_SHOTS)
        }
    }

    #[test]
    fn a_failed_evidence_retake_keeps_the_same_workbooks_whole_pair() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path(), "a");
        let paths = seed_pair(dir.path(), &job);
        let stamp_file = stamp_path(&targets(&job, dir.path()).capture);
        let before: Stamp = util::read_json(&stamp_file).unwrap();
        let first_view = std::mem::replace(
            &mut job.view_url,
            "https://example.com/views/a/Other".into(),
        );
        let calls = Mutex::new(0);
        let source = |_: &Job, kind, file: &Path, _| {
            if kind == Kind::Evidence {
                assert_ne!(file, paths.json);
                assert_pair(&paths.json, OLD_SHOTS);
                *calls.lock().unwrap() += 1;
            }
            fail_evidence(kind, file)
        };
        for attempts in [2, 4] {
            let (summary, ready) = run_all(dir.path(), std::slice::from_ref(&job), &source);
            assert_matches_kept(&summary, &first_view, true, None);
            assert_eq!(ready[0].evidence.as_deref(), Some(paths.json.as_path()));
            assert_pair(&paths.json, OLD_SHOTS);
            assert!(!paths.taking.exists());
            assert_eq!(*calls.lock().unwrap(), attempts);
            let stamp: Stamp = util::read_json(&stamp_file).unwrap();
            let (part, origin) = stamp.taken_for(Kind::Evidence).unwrap();
            let (old_part, old_origin) = before.taken_for(Kind::Evidence).unwrap();
            assert_eq!(origin, old_origin);
            assert_eq!(
                (part.sha256.as_str(), part.partial),
                (old_part.sha256.as_str(), old_part.partial)
            );
            assert!(
                summary
                    .lines()
                    .iter()
                    .any(|line| line.contains(&first_view) && line.contains("was kept unchanged"))
            );
        }
    }

    #[test]
    fn a_successful_evidence_retake_replaces_the_whole_pair() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path(), "a");
        let paths = seed_pair(dir.path(), &job);
        job.view_url = "https://example.com/views/a/Other".into();
        let (summary, ready) = run_all(
            dir.path(),
            std::slice::from_ref(&job),
            &|_, kind, file, partial| {
                if kind == Kind::Evidence && !partial {
                    write_pair(file, &[("from-failed-attempt.png", "not in the new pair")]);
                    return failed("error: partial evidence");
                }
                evidence_attempt(file, kind, NEW_SHOTS)
            },
        );
        assert!(matches!(
            summary.workbooks[0].evidence,
            Outcome::Captured { partial: true, .. }
        ));
        assert_eq!(ready[0].evidence.as_deref(), Some(paths.json.as_path()));
        assert_pair(&paths.json, NEW_SHOTS);
        assert!(!paths.taking.exists());
        let (summary, _) = run_all(dir.path(), &[job], &|_, _, _, _| panic!("already current"));
        assert_eq!(summary.workbooks[0].evidence, Outcome::Reused);
    }

    #[test]
    fn evidence_rename_retries_only_in_use_errors_and_stops_after_four_waits() {
        let dir = tempfile::tempdir().unwrap();
        for (kind, attempts) in [
            (io::ErrorKind::ResourceBusy, 5),
            (io::ErrorKind::PermissionDenied, 1),
        ] {
            let mut calls = 0;
            let mut waits = Vec::new();
            let result = evidence_rename_with_retry(
                dir.path(),
                || {
                    calls += 1;
                    Err(
                        if cfg!(windows) && kind == io::ErrorKind::PermissionDenied {
                            io::Error::from_raw_os_error(5)
                        } else {
                            io::Error::from(kind)
                        },
                    )
                },
                |wait| waits.push(wait),
            );
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(calls, attempts);
            assert_eq!(waits, vec![Duration::from_millis(250); attempts - 1]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_directory_rename_retries_after_an_open_screenshot_is_released() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("before");
        let to = dir.path().join("after");
        let shot = Path::new("subview").join("view.png");
        util::write(&from.join(&shot), b"synthetic").unwrap();
        let mut held = Some(
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(from.join(&shot))
                .unwrap(),
        );
        evidence_rename_with_retry(
            &from,
            || fs::rename(&from, &to),
            |_| {
                drop(
                    held.take()
                        .expect("one wait before the screenshot can be moved"),
                )
            },
        )
        .unwrap();
        assert!(held.is_none());
        assert!(!from.exists());
        assert_eq!(fs::read(to.join(&shot)).unwrap(), b"synthetic");
    }

    #[test]
    fn orphan_taking_json_or_screenshots_are_removed_before_the_next_take() {
        for orphan_json in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let job = job(dir.path(), "a");
            let paths = EvidenceFiles::new(&targets(&job, dir.path()).evidence);
            let (json, shots) = paths.pair_in(&paths.taking.join("new"));
            let orphan = if orphan_json {
                json
            } else {
                shots.join("orphan.png")
            };
            util::write(&orphan, b"unfinished").unwrap();
            let (summary, ready) = run_all(dir.path(), &[job], &|_, kind, file, _| {
                if kind == Kind::Evidence {
                    assert!(!orphan.exists());
                    assert!(!paths.json.exists());
                }
                fail_evidence(kind, file)
            });
            assert!(matches!(
                summary.workbooks[0].evidence,
                Outcome::Failed { .. }
            ));
            assert!(ready[0].evidence.is_none());
            assert!(!paths.taking.exists());
        }
    }

    #[test]
    fn a_placeholder_leaves_every_evidence_file_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path(), "a");
        let paths = seed_pair(dir.path(), &job);
        let (scratch, _) = paths.pair_in(&paths.taking.join("new"));
        util::write(&scratch, b"unfinished").unwrap();
        let view = std::mem::replace(&mut job.view_url, "https://unknown.invalid/a".into());
        let (summary, ready) = run_all(dir.path(), &[job], &|_, _, _, _| panic!("placeholder"));
        assert!(matches!(&summary.workbooks[0].evidence,
            Outcome::Kept { reason, .. } if reason.starts_with(PLACEHOLDER)));
        assert_matches_kept(&summary, &view, true, None);
        assert_eq!(
            ready.last().unwrap().evidence.as_deref(),
            Some(paths.json.as_path())
        );
        assert_pair(&paths.json, OLD_SHOTS);
        assert!(!paths.taking.exists());
        assert!(!paths.kept.exists());
    }

    #[test]
    fn a_placeholder_keeps_another_workbooks_pair_aside() {
        for interrupted in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut job = job(dir.path(), "a");
            let paths = seed_pair(dir.path(), &job);
            let target = targets(&job, dir.path()).capture;
            let stamp: Stamp = util::read_json(&stamp_path(&target)).unwrap();
            let (part, taken_for) = stamp.taken_for(Kind::Evidence).unwrap();
            let retained = Part {
                taken_for: Some(taken_for.clone()),
                ..part.clone()
            };
            if interrupted {
                let (staged, _) = paths.pair_in(&paths.taking.join("new"));
                write_pair(&staged, NEW_SHOTS);
                let old = paths.taking.join("old");
                fs::create_dir(&old).unwrap();
                paths.prepare(&EvidenceEdit::Replace(stamp)).unwrap();
                fs::rename(&paths.json, paths.pair_in(&old).0).unwrap();
            }
            fs::write(&job.workbook, "another version of a").unwrap();
            // A supplied capture also exercises the reader's beside-capture fallback.
            util::write(&target, b"given capture").unwrap();
            job.view_url = "https://unknown.invalid/a".into();
            let marker = pending_marker(dir.path(), &job.id);
            let (summary, ready) = run_all(dir.path(), &[job], &|_, _, _, _| panic!("placeholder"));
            assert!(matches!(&summary.workbooks[0].evidence,
                Outcome::Kept { reason, .. } if reason.starts_with(PLACEHOLDER)));
            assert_matches_kept(
                &summary,
                &taken_for.view_url,
                false,
                Some("a.evidence.kept"),
            );
            assert!(!paths.json.exists() && !paths.screenshots.exists() && !paths.taking.exists());
            assert_eq!(wait_for_view(&marker, Duration::ZERO), Waited::Withheld);
            let settled = ready.last().unwrap();
            assert!(settled.evidence.is_none());
            assert!(
                rfm_validate::gates::g4::TableauView::beside(settled.capture.as_deref().unwrap())
                    .is_none()
            );
            assert_pair(&paths.pair_in(&paths.kept).0, OLD_SHOTS);
            assert_eq!(
                util::read_json::<Part>(&paths.record(&paths.kept)).unwrap(),
                retained
            );
        }
    }

    fn assert_matches_kept(
        summary: &CaptureSummary,
        view: &str,
        judged: bool,
        aside: Option<&str>,
    ) {
        let actual = &summary.workbooks[0].evidence;
        assert!(
            matches!(
                actual, Outcome::Kept { view_url, judged: actual, kept_aside, .. }
                    if view_url == view && *actual == judged && kept_aside.as_deref() == aside
            ),
            "{actual:?}"
        );
    }

    fn change_and_fail(dir: &Path, job: &mut Job, unknown_workbook: bool) -> (EvidenceFiles, Part) {
        let files = seed_pair(dir, job);
        let stamp_file = stamp_path(&targets(job, dir).capture);
        let mut stamp: Stamp = util::read_json(&stamp_file).unwrap();
        if unknown_workbook {
            stamp.workbook.clear();
            util::write_json(&stamp_file, &stamp).unwrap();
        }
        let (part, taken_for) = stamp.taken_for(Kind::Evidence).unwrap();
        let part = Part {
            taken_for: Some(taken_for.clone()),
            ..part.clone()
        };
        fs::write(&job.workbook, "another version of a").unwrap();
        let ready = Mutex::new(Vec::new());
        let log = Mutex::new(Vec::new());
        let summary = run(
            std::slice::from_ref(job),
            dir,
            &|_, kind, file, _| fail_evidence(kind, file),
            Duration::ZERO,
            1,
            &|job| {
                assert!(!files.json.exists() && !files.screenshots.exists());
                assert_reader_safe(&files.json);
                ready.lock().unwrap().push(job);
            },
            &|line| log.lock().unwrap().push(line.to_owned()),
        )
        .unwrap();
        let handed = ready.into_inner().unwrap();
        assert!(
            handed[0].evidence_pending.is_some(),
            "withheld even from an early reader"
        );
        assert!(handed[1].evidence.is_none() && handed[1].evidence_pending.is_none());
        assert!(
            rfm_validate::gates::g4::TableauView::beside(handed[1].capture.as_deref().unwrap())
                .is_none()
        );
        assert_matches_kept(
            &summary,
            &taken_for.view_url,
            false,
            Some("a.evidence.kept"),
        );
        for lines in [log.into_inner().unwrap(), summary.lines()] {
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains("kept aside") && line.contains("a.evidence.kept"))
            );
        }
        assert!(!files.taking.exists());
        assert_pair(&files.pair_in(&files.kept).0, OLD_SHOTS);
        assert_eq!(
            util::read_json::<Part>(&files.record(&files.kept)).unwrap(),
            part
        );
        let stamp: Stamp = util::read_json(&stamp_file).unwrap();
        assert_eq!(stamp.taken_for(Kind::Evidence).unwrap().1, taken_for);
        (files, part)
    }

    #[test]
    fn a_failed_retake_keeps_another_or_unknown_workbooks_evidence_aside() {
        for unknown_workbook in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut job = job(dir.path(), "a");
            change_and_fail(dir.path(), &mut job, unknown_workbook);
        }
    }

    #[test]
    fn a_success_after_keeping_evidence_aside_retires_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path(), "a");
        let (files, _) = change_and_fail(dir.path(), &mut job, false);
        let (summary, _) = run_all(dir.path(), &[job], &|_, kind, file, _| {
            evidence_attempt(file, kind, NEW_SHOTS)
        });
        assert!(matches!(
            summary.workbooks[0].evidence,
            Outcome::Captured { .. }
        ));
        assert_pair(&files.json, NEW_SHOTS);
        assert!(!files.kept.exists() && !files.taking.exists());
    }

    #[test]
    fn another_failure_leaves_the_existing_kept_aside_set_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = job(dir.path(), "a");
        let (files, part) = change_and_fail(dir.path(), &mut job, false);
        let snapshot = |root: &Path| {
            util::files(root, &|_, _| true)
                .unwrap()
                .into_iter()
                .map(|file| {
                    let bytes = fs::read(root.join(&file)).unwrap();
                    (file, bytes)
                })
                .collect::<BTreeMap<_, _>>()
        };
        let before = snapshot(&files.kept);
        let (summary, ready) = run_all(dir.path(), &[job], &|_, kind, file, _| {
            fail_evidence(kind, file)
        });
        assert_matches_kept(
            &summary,
            &part.taken_for.unwrap().view_url,
            false,
            Some("a.evidence.kept"),
        );
        assert_eq!(snapshot(&files.kept), before);
        assert!(ready[0].evidence.is_none());
        assert!(!files.json.exists() && !files.screenshots.exists() && !files.taking.exists());
    }

    fn stopped_evidence_is_kept(aside: bool) {
        let dir = tempfile::tempdir().unwrap();
        let first = job(dir.path(), "first");
        let mut book = job(dir.path(), "a");
        let view = book.view_url.clone();
        let (paths, retained) = if aside {
            let (paths, part) = change_and_fail(dir.path(), &mut book, false);
            (paths, Some(part))
        } else {
            (seed_pair(dir.path(), &book), None)
        };
        book.view_url = "https://example.com/views/a/Other".into();
        for item in [&first, &book] {
            util::write(&targets(item, dir.path()).capture, b"given capture").unwrap();
        }
        let marker = pending_marker(dir.path(), &book.id);
        let (summary, ready) = run_all(dir.path(), &[first, book], &|job, kind, _, _| {
            assert_eq!((job.id.as_str(), kind), ("first", Kind::Evidence));
            failed("error: 403 access denied")
        });
        let outcome = &summary.workbooks[1].evidence;
        let kept_dir = aside.then_some("a.evidence.kept");
        assert!(
            matches!(outcome, Outcome::Kept { reason, view_url, judged, kept_aside, .. }
                if Some(reason) == summary.stopped.as_ref()
                    && view_url == &view && *judged != aside && kept_aside.as_deref() == kept_dir),
            "{outcome:?}"
        );
        let settled = ready.iter().find(|job| job.id == "a").unwrap();
        if let Some(part) = retained {
            assert_eq!(wait_for_view(&marker, Duration::ZERO), Waited::Withheld);
            assert!(settled.evidence.is_none());
            assert!(!paths.json.exists() && !paths.screenshots.exists());
            assert_pair(&paths.pair_in(&paths.kept).0, OLD_SHOTS);
            assert_eq!(
                util::read_json::<Part>(&paths.record(&paths.kept)).unwrap(),
                part
            );
        } else {
            assert_eq!(wait_for_view(&marker, Duration::ZERO), Waited::Given);
            assert_eq!(settled.evidence.as_deref(), Some(paths.json.as_path()));
            assert_pair(&paths.json, OLD_SHOTS);
        }
    }

    #[test]
    fn a_skipped_evidence_retake_reports_and_gives_the_same_workbooks_pair() {
        stopped_evidence_is_kept(false);
    }

    #[test]
    fn a_skipped_evidence_retake_reports_the_pair_already_kept_aside() {
        stopped_evidence_is_kept(true);
    }

    fn interrupted_pair(dir: &Path) -> (Job, EvidenceFiles, PathBuf, Stamp, Part) {
        let job = job(dir, "a");
        let paths = targets(&job, dir);
        let files = EvidenceFiles::new(&paths.evidence);
        let stamp_file = stamp_path(&paths.capture);
        util::write(&paths.capture, b"{}").unwrap();
        write_pair(&files.json, OLD_SHOTS);
        assert_reader_safe(&files.json);
        let part = |shots| Part {
            sha256: util::sha256(&evidence_bytes(shots)),
            partial: false,
            taken_for: None,
        };
        let stamp = Stamp {
            view_url: job.view_url.clone(),
            workbook: util::sha256(&fs::read(&job.workbook).unwrap()),
            files: BTreeMap::from([("evidence".into(), part(OLD_SHOTS))]),
        };
        util::write_json(&stamp_file, &stamp).unwrap();
        let older = Part {
            taken_for: Some(TakenFor {
                workbook: "older".into(),
                view_url: "https://example.com/views/a/Older".into(),
            }),
            ..part(NEW_SHOTS)
        };
        write_pair(&files.pair_in(&files.kept).0, NEW_SHOTS);
        util::write_json(&files.record(&files.kept), &older).unwrap();
        (job, files, stamp_file, stamp, older)
    }

    #[test]
    fn putting_a_newer_pair_aside_replaces_the_previous_kept_set() {
        let dir = tempfile::tempdir().unwrap();
        let (job, files, _, stamp, _) = interrupted_pair(dir.path());
        let first_view = job.view_url.clone();
        fs::write(&job.workbook, "another version of a").unwrap();
        let (summary, handed) = resume_interrupted(dir.path(), job, &files, &|_, kind, file, _| {
            fail_evidence(kind, file)
        });
        assert_matches_kept(&summary, &first_view, false, Some("a.evidence.kept"));
        assert!(!files.json.exists() && !files.screenshots.exists());
        assert!(handed.last().unwrap().evidence.is_none());
        assert_pair(&files.pair_in(&files.kept).0, OLD_SHOTS);
        let record: Part = util::read_json(&files.record(&files.kept)).unwrap();
        let (part, origin) = stamp.taken_for(Kind::Evidence).unwrap();
        assert_eq!(record.sha256, part.sha256);
        assert_eq!(record.taken_for, Some(origin));
    }

    fn resume_interrupted(
        dir: &Path,
        job: Job,
        files: &EvidenceFiles,
        source: &Source<'_>,
    ) -> (CaptureSummary, Vec<Job>) {
        let handed = Mutex::new(Vec::new());
        let summary = run(
            &[job],
            dir,
            source,
            Duration::ZERO,
            1,
            &|job| {
                assert_reader_safe(&files.json);
                handed.lock().unwrap().push(job);
            },
            &|_| {},
        )
        .unwrap();
        assert_reader_safe(&files.json);
        assert!(!files.taking.exists());
        (summary, handed.into_inner().unwrap())
    }

    fn recover_replacement(step: u8, rollback: u8) {
        let dir = tempfile::tempdir().unwrap();
        let (mut job, files, stamp_file, old, older) = interrupted_pair(dir.path());
        let mut next = old.clone();
        next.view_url = "https://example.com/views/a/New".into();
        next.files.get_mut("evidence").unwrap().sha256 = util::sha256(&evidence_bytes(NEW_SHOTS));
        let (json, shots) = files.pair_in(&files.taking.join("new"));
        write_pair(&json, NEW_SHOTS);
        let backup = files.taking.join("old");
        fs::create_dir(&backup).unwrap();
        let (saved_json, saved_shots) = files.pair_in(&backup);
        let preparing = files.taking.join("preparing");
        let prepared = files.taking.join("prepared");
        let retiring = files.taking.join("older");
        let temp_stamp = stamp_file.with_extension("json.writing");
        assert_reader_safe(&files.json);
        for phase in 1..=step {
            match phase {
                1 => util::write_json(&preparing, &EvidenceEdit::Replace(next.clone())).unwrap(),
                2 => fs::rename(&preparing, &prepared).unwrap(),
                3 => fs::rename(&files.json, &saved_json).unwrap(),
                4 => fs::rename(&files.screenshots, &saved_shots).unwrap(),
                5 => fs::rename(&shots, &files.screenshots).unwrap(),
                6 => fs::rename(&json, &files.json).unwrap(),
                7 => fs::write(&temp_stamp, b"unfinished stamp").unwrap(),
                8 => {
                    util::write_json(&temp_stamp, &next).unwrap();
                    fs::rename(&temp_stamp, &stamp_file).unwrap();
                }
                9 => fs::rename(&files.kept, &retiring).unwrap(),
                10 => fs::rename(&prepared, files.taking.join("settled")).unwrap(),
                11 => fs::remove_file(&saved_json).unwrap(),
                _ => unreachable!(),
            }
            assert_reader_safe(&files.json);
        }
        for phase in 1..=rollback {
            match phase {
                1 => fs::rename(&files.screenshots, &shots).unwrap(),
                2 => fs::rename(&saved_shots, &files.screenshots).unwrap(),
                3 => fs::rename(&saved_json, &files.json).unwrap(),
                _ => unreachable!(),
            }
            assert_reader_safe(&files.json);
        }
        let committed = step >= 6;
        let expected = if committed { next } else { old };
        job.view_url.clone_from(&expected.view_url);
        let (summary, handed) = resume_interrupted(dir.path(), job, &files, &|_, _, _, _| {
            panic!("recovery should make the same view reusable")
        });
        assert_eq!(summary.workbooks[0].evidence, Outcome::Reused);
        assert_eq!(handed.len(), 1);
        assert_eq!(handed[0].evidence.as_deref(), Some(files.json.as_path()));
        assert!(handed[0].evidence_pending.is_none());
        assert_eq!(util::read_json::<Stamp>(&stamp_file).unwrap(), expected);
        assert!(!temp_stamp.exists());
        assert_pair(&files.json, if committed { NEW_SHOTS } else { OLD_SHOTS });
        if committed {
            assert!(!files.kept.exists());
        } else {
            assert_pair(&files.pair_in(&files.kept).0, NEW_SHOTS);
            assert_eq!(
                util::read_json::<Part>(&files.record(&files.kept)).unwrap(),
                older
            );
        }
    }

    fn recover_aside(step: u8, rollback: u8) {
        let dir = tempfile::tempdir().unwrap();
        let (job, files, stamp_file, stamp, older) = interrupted_pair(dir.path());
        let (part, taken_for) = stamp.taken_for(Kind::Evidence).unwrap();
        let part = Part {
            taken_for: Some(taken_for.clone()),
            ..part.clone()
        };
        let new = files.taking.join("new");
        let (json, shots) = files.pair_in(&new);
        let retiring = files.taking.join("older");
        let preparing = files.taking.join("preparing");
        let prepared = files.taking.join("prepared");
        util::write_json(&files.record(&new), &part).unwrap();
        assert_reader_safe(&files.json);
        for phase in 1..=step {
            match phase {
                1 => util::write_json(&preparing, &EvidenceEdit::SetAside).unwrap(),
                2 => fs::rename(&preparing, &prepared).unwrap(),
                3 => fs::rename(&files.json, &json).unwrap(),
                4 => fs::rename(&files.screenshots, &shots).unwrap(),
                5 => fs::rename(&files.kept, &retiring).unwrap(),
                6 => fs::rename(&new, &files.kept).unwrap(),
                7 => fs::rename(&prepared, files.taking.join("settled")).unwrap(),
                8 => fs::remove_file(files.pair_in(&retiring).0).unwrap(),
                _ => unreachable!(),
            }
            assert_reader_safe(&files.json);
        }
        for phase in 1..=rollback {
            match phase {
                1 => fs::rename(&retiring, &files.kept).unwrap(),
                2 => fs::rename(&shots, &files.screenshots).unwrap(),
                3 => fs::rename(&json, &files.json).unwrap(),
                _ => unreachable!(),
            }
            assert_reader_safe(&files.json);
        }
        let committed = step >= 6;
        let (summary, handed) = resume_interrupted(dir.path(), job, &files, &|_, kind, file, _| {
            assert!(committed && kind == Kind::Evidence);
            assert!(!files.json.exists() && !files.screenshots.exists());
            fail_evidence(kind, file)
        });
        assert_eq!(util::read_json::<Stamp>(&stamp_file).unwrap(), stamp);
        if committed {
            assert_matches_kept(
                &summary,
                &taken_for.view_url,
                false,
                Some("a.evidence.kept"),
            );
            assert_pair(&files.pair_in(&files.kept).0, OLD_SHOTS);
            assert_eq!(
                util::read_json::<Part>(&files.record(&files.kept)).unwrap(),
                part
            );
            assert!(handed.last().unwrap().evidence.is_none());
            assert!(!files.json.exists() && !files.screenshots.exists());
        } else {
            assert_eq!(summary.workbooks[0].evidence, Outcome::Reused);
            assert_eq!(handed.len(), 1);
            assert_eq!(handed[0].evidence.as_deref(), Some(files.json.as_path()));
            assert_pair(&files.json, OLD_SHOTS);
            assert_pair(&files.pair_in(&files.kept).0, NEW_SHOTS);
            assert_eq!(
                util::read_json::<Part>(&files.record(&files.kept)).unwrap(),
                older
            );
        }
    }

    macro_rules! interruptions {
        ($recover:ident, $($test:ident: $step:literal $(+ $rollback:literal)?),+ $(,)?) => {
            $(
                #[test]
                fn $test() {
                    $recover($step, 0 $(+ $rollback)?);
                }
            )+
        };
    }

    interruptions! {
        recover_replacement,
        replacement_interrupted_after_staging: 0,
        replacement_interrupted_during_preparation: 1,
        replacement_interrupted_after_preparation: 2,
        replacement_interrupted_after_moving_old_json: 3,
        replacement_interrupted_after_moving_old_screenshots: 4,
        replacement_interrupted_after_installing_new_screenshots: 5,
        replacement_interrupted_after_commit: 6,
        replacement_interrupted_during_stamp_write: 7,
        replacement_interrupted_after_stamp: 8,
        replacement_interrupted_after_retiring_kept_evidence: 9,
        replacement_interrupted_after_settlement: 10,
        replacement_interrupted_during_cleanup: 11,
        replacement_rollback_interrupted_after_removing_new_screenshots: 5 + 1,
        replacement_rollback_interrupted_after_restoring_old_screenshots: 5 + 2,
        replacement_rollback_interrupted_after_restoring_old_json: 5 + 3,
    }

    interruptions! {
        recover_aside,
        aside_interrupted_after_recording_origin: 0,
        aside_interrupted_during_preparation: 1,
        aside_interrupted_after_preparation: 2,
        aside_interrupted_after_moving_json: 3,
        aside_interrupted_after_moving_screenshots: 4,
        aside_interrupted_after_saving_previous_kept_evidence: 5,
        aside_interrupted_after_commit: 6,
        aside_interrupted_after_settlement: 7,
        aside_interrupted_during_cleanup: 8,
        aside_rollback_interrupted_after_restoring_previous_kept_evidence: 5 + 1,
        aside_rollback_interrupted_after_restoring_screenshots: 5 + 2,
        aside_rollback_interrupted_after_restoring_json: 5 + 3,
    }

    #[test]
    fn a_placeholder_view_is_known_by_its_form_not_by_a_list_of_sites() {
        for url in [
            "",
            "https://unknown.invalid/x",
            "https://views.test/a/b",
            "http://localhost./a",
            "TODO",
            "https://public.tableau.com/views/<id>/Sheet",
            "ftp://public.tableau.com/views/a/b",
        ] {
            assert!(placeholder(url).is_some(), "{url}");
        }
        for url in [
            "https://public.tableau.com/views/A/B",
            "https://tableau.example.org/#/site/s/views/A/B",
            "https://example.com/views/a/Board",
        ] {
            assert_eq!(placeholder(url), None, "{url}");
        }
    }

    #[test]
    fn a_refusal_stops_the_captures_and_the_workbooks_run_without() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = [
            job(dir.path(), "a"),
            job(dir.path(), "b"),
            job(dir.path(), "c"),
        ];
        let calls = Mutex::new(Vec::new());
        let answer = |id: &str, _: Kind, _: bool| match id {
            "b" => failed(
                "loading https://example.com/views/b/Board\nerror: HTTP 429 Too Many Requests",
            ),
            _ => ok(),
        };
        let source = source(&calls, &answer);
        let (summary, ready) = run_all(dir.path(), &jobs, &source);
        assert_eq!(
            *calls.lock().unwrap(),
            ["a capture", "b capture"],
            "no partial retry after a refusal, and nothing after it"
        );
        let stopped = summary.stopped.as_deref().unwrap();
        assert!(stopped.contains("refused the capture of b") && stopped.contains("429"));
        assert!(matches!(
            summary.workbooks[1].capture,
            Outcome::Failed { .. }
        ));
        assert!(matches!(
            summary.workbooks[2].evidence,
            Outcome::NotRun { .. }
        ));
        assert_eq!(ready.len(), 3, "every workbook is handed over");
        assert!(ready[2].capture.is_none());
        assert!(
            summary
                .lines()
                .iter()
                .any(|l| l.starts_with("captures: stopped"))
        );
    }

    #[test]
    fn two_workbooks_in_a_row_with_nothing_captured_stop_the_captures() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = [
            job(dir.path(), "a"),
            job(dir.path(), "b"),
            job(dir.path(), "c"),
        ];
        let calls = Mutex::new(Vec::new());
        let answer =
            |_: &str, _: Kind, _: bool| failed("error: capture failed: the page did not load");
        let source = source(&calls, &answer);
        let (summary, _) = run_all(dir.path(), &jobs, &source);
        assert_eq!(
            calls.lock().unwrap().len(),
            10,
            "every data capture, then a's and b's views, each whole and partial"
        );
        assert!(matches!(
            summary.workbooks[2].evidence,
            Outcome::NotRun { .. }
        ));
        assert!(summary.stopped.unwrap().contains("two workbooks in a row"));
        assert_eq!(
            summary.workbooks[0].capture,
            Outcome::Failed {
                reason: "error: capture failed: the page did not load".into(),
                seconds: match summary.workbooks[0].capture {
                    Outcome::Failed { seconds, .. } => seconds,
                    _ => 0.0,
                },
                timed_out: false,
            }
        );
    }

    #[test]
    fn the_stop_counts_calls_that_failed_not_what_was_kept_or_refused_by_name() {
        // Two placeholders in a row made no call: the next workbook is still taken.
        let dir = tempfile::tempdir().unwrap();
        let mut jobs = [
            job(dir.path(), "a"),
            job(dir.path(), "b"),
            job(dir.path(), "c"),
        ];
        for job in &mut jobs[..2] {
            job.view_url = format!("https://unknown.invalid/{}", job.id);
        }
        let (summary, _) = run_all(dir.path(), &jobs, &|job, kind, file, _| {
            assert_eq!(job.id, "c", "a placeholder starts no take");
            evidence_attempt(file, kind, NEW_SHOTS)
        });
        assert!(summary.stopped.is_none(), "{:?}", summary.stopped);
        assert!(matches!(
            summary.workbooks[2].evidence,
            Outcome::Captured { .. }
        ));

        // Two retakes in a row that failed and kept the same workbook's documents: the run has
        // something to judge on, but the source did not answer.
        let dir = tempfile::tempdir().unwrap();
        let mut jobs = [
            job(dir.path(), "a"),
            job(dir.path(), "b"),
            job(dir.path(), "c"),
        ];
        run_all(dir.path(), &jobs, &|_, kind, file, _| {
            evidence_attempt(file, kind, OLD_SHOTS)
        });
        for job in &mut jobs {
            job.view_url.push_str("/Other");
        }
        let (summary, _) = run_all(dir.path(), &jobs, &|_, _, _, _| {
            failed("error: the page did not load")
        });
        assert!(matches!(
            summary.workbooks[0].evidence,
            Outcome::Kept { judged: true, .. }
        ));
        let stopped = summary.stopped.clone().unwrap_or_default();
        assert!(stopped.contains("two workbooks in a row"), "{stopped:?}");
        assert!(matches!(
            &summary.workbooks[2].evidence,
            Outcome::Kept { reason, .. } if *reason == stopped
        ));
    }

    #[test]
    fn a_run_that_waited_is_given_its_view_exactly_when_the_outcome_gives_it() {
        const OTHER: &str = "https://example.com/views/a/Other";
        const PLACEHOLDER_VIEW: &str = "https://unknown.invalid/a";
        let given_after = |seed: bool, another_workbook: bool, view: &str, takes: bool| {
            let dir = tempfile::tempdir().unwrap();
            let mut job = job(dir.path(), "a");
            let marker = pending_marker(dir.path(), "a");
            if seed {
                seed_pair(dir.path(), &job);
            }
            // One left by an earlier batch gives nothing to this one.
            util::write(&given_marker(&marker), b"").unwrap();
            if another_workbook {
                fs::write(&job.workbook, "another version of a").unwrap();
            }
            job.view_url = view.to_owned();
            let (summary, ready) = run_all(dir.path(), &[job], &|_, kind, file, _| {
                if takes {
                    evidence_attempt(file, kind, NEW_SHOTS)
                } else {
                    fail_evidence(kind, file)
                }
            });
            let waited = wait_for_view(&marker, Duration::ZERO);
            assert_eq!(
                ready[0].evidence.is_some(),
                waited == Waited::Given,
                "the handover and the marker agree"
            );
            (summary.workbooks[0].evidence.clone(), waited)
        };
        let kept = |judged: bool| move |o: &Outcome| matches!(o, Outcome::Kept { judged: j, .. } if *j == judged);
        let captured = |o: &Outcome| matches!(o, Outcome::Captured { .. });
        let failed = |o: &Outcome| matches!(o, Outcome::Failed { .. });
        // Name, seeded, another workbook, view, the take succeeds, the outcome, the run's view.
        type Case<'a> = (
            &'a str,
            bool,
            bool,
            &'a str,
            bool,
            &'a dyn Fn(&Outcome) -> bool,
            Waited,
        );
        let cases: [Case<'_>; 7] = [
            ("taken", true, false, OTHER, true, &captured, Waited::Given),
            (
                "failed, same workbook kept",
                true,
                false,
                OTHER,
                false,
                &kept(true),
                Waited::Given,
            ),
            (
                "placeholder, same workbook kept",
                true,
                false,
                PLACEHOLDER_VIEW,
                false,
                &kept(true),
                Waited::Given,
            ),
            (
                "failed, another workbook's set aside",
                true,
                true,
                OTHER,
                false,
                &kept(false),
                Waited::Withheld,
            ),
            (
                "placeholder, another workbook's set aside",
                true,
                true,
                PLACEHOLDER_VIEW,
                false,
                &kept(false),
                Waited::Withheld,
            ),
            (
                "failed, nothing earlier",
                false,
                false,
                OTHER,
                false,
                &failed,
                Waited::Withheld,
            ),
            (
                "placeholder, nothing earlier",
                false,
                false,
                PLACEHOLDER_VIEW,
                false,
                &failed,
                Waited::Withheld,
            ),
        ];
        for (name, seed, another, view, takes, outcome, expected) in cases {
            let (actual, waited) = given_after(seed, another, view, takes);
            assert!(outcome(&actual), "{name}: {actual:?}");
            assert_eq!(waited, expected, "{name}");
        }
    }
    #[test]
    fn a_skipped_capture_retake_keeps_and_gives_the_same_workbooks_capture() {
        let dir = tempfile::tempdir().unwrap();
        let mut jobs = [job(dir.path(), "a"), job(dir.path(), "b")];
        let (_, taken) = run_all(dir.path(), &jobs, &|_, kind, file, _| {
            evidence_attempt(file, kind, OLD_SHOTS)
        });
        assert!(taken.iter().all(|job| job.capture_view.is_none()));
        for job in &mut jobs {
            job.view_url.push_str("/Other");
        }
        let first = jobs[1].view_url.replace("/Other", "");
        let calls = Mutex::new(0);
        let (summary, ready) = run_all(dir.path(), &jobs, &|job, kind, _, _| {
            assert_eq!((job.id.as_str(), kind), ("a", Kind::Capture));
            *calls.lock().unwrap() += 1;
            failed("error: 403 access denied")
        });
        assert_eq!(*calls.lock().unwrap(), 1);
        let stopped = summary.stopped.clone().unwrap();
        assert!(
            matches!(&summary.workbooks[1].capture,
                Outcome::Kept { reason, view_url, judged: true, .. }
                    if *reason == stopped && *view_url == first),
            "{:?}",
            summary.workbooks[1].capture
        );
        let target = targets(&jobs[1], dir.path()).capture;
        assert_eq!(ready[1].capture.as_deref(), Some(target.as_path()));
        // The data path is told which view it judges on: the kept one, not the manifest's.
        assert_eq!(ready[1].capture_view.as_deref(), Some(first.as_str()));
        assert_eq!(fs::read(&target).unwrap(), b"{}");
    }
    #[test]
    fn a_capture_stopped_at_its_limit_is_not_retried_and_the_next_workbook_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = [job(dir.path(), "a"), job(dir.path(), "b")];
        let calls = Mutex::new(Vec::new());
        let answer = |id: &str, kind: Kind, _: bool| match (id, kind) {
            ("a", Kind::Evidence) => Attempt {
                exit: None,
                stderr: "reloading the view (3)".into(),
                timed_out: Some(EVIDENCE_LIMIT),
            },
            _ => ok(),
        };
        let source = source(&calls, &answer);
        let (summary, ready) = run_all(dir.path(), &jobs, &source);
        assert_eq!(
            *calls.lock().unwrap(),
            ["a capture", "b capture", "a evidence", "b evidence"],
            "no partial retry of a timed-out evidence"
        );
        let Outcome::Failed {
            reason, timed_out, ..
        } = &summary.workbooks[0].evidence
        else {
            panic!("{:?}", summary.workbooks[0].evidence)
        };
        assert!(*timed_out);
        assert_eq!(
            reason,
            "captureTimedOut: the evidence did not finish within 600 s and was stopped"
        );
        assert!(ready[0].capture.is_some() && ready[0].evidence.is_none());
        assert!(summary.stopped.is_none(), "a timeout is not a refusal");
        assert!(ready[1].evidence.is_some());
    }

    #[test]
    fn a_run_starts_on_its_data_capture_and_is_handed_its_view_when_it_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = [job(dir.path(), "a"), job(dir.path(), "b")];
        let calls = Mutex::new(Vec::new());
        let answer = |id: &str, kind: Kind, _: bool| match (id, kind) {
            ("b", Kind::Evidence) => failed("error: the view did not load"),
            _ => ok(),
        };
        let source = source(&calls, &answer);
        let markers = Mutex::new(Vec::new());
        let readied = Mutex::new(Vec::new());
        run(
            &jobs,
            dir.path(),
            &source,
            Duration::ZERO,
            1,
            &|job| {
                markers
                    .lock()
                    .unwrap()
                    .push(job.evidence_pending.as_ref().is_some_and(|m| m.is_file()));
                readied.lock().unwrap().push(job);
            },
            &|_| {},
        )
        .unwrap();
        let readied = readied.into_inner().unwrap();
        let first: Vec<_> = readied.iter().map(|j| j.id.as_str()).collect();
        assert_eq!(
            first,
            ["a", "b", "a", "b"],
            "on its capture, then on its view"
        );
        assert_eq!(*markers.lock().unwrap(), [true, true, false, false]);
        let marker = pending_marker(dir.path(), "a");
        assert_eq!(
            readied[0].evidence_pending.as_deref(),
            Some(marker.as_path())
        );
        assert!(readied[0].evidence.is_some(), "where the run is to read it");
        assert!(!marker.exists(), "gone once the view is taken");
        assert!(readied[2].evidence.is_some() && readied[2].evidence_pending.is_none());
        assert!(
            readied[3].evidence.is_none() && readied[3].evidence_pending.is_none(),
            "a view that failed is not given"
        );
        assert!(!pending_marker(dir.path(), "b").exists());
        assert!(given_marker(&pending_marker(dir.path(), "a")).is_file());
        assert!(
            !given_marker(&pending_marker(dir.path(), "b")).exists(),
            "a run that waited for b's view does not read what lies at its path"
        );
    }

    #[test]
    fn a_run_reads_a_view_it_waited_for_only_when_the_batch_gave_it() {
        let dir = tempfile::tempdir().unwrap();
        let marker = pending_marker(dir.path(), "a");
        util::write(&marker, "v").unwrap();
        assert_eq!(wait_for_view(&marker, Duration::ZERO), Waited::TimedOut);
        // The data path does not read the hovers of a view still being taken: it defers them.
        assert_eq!(hovers_now(Some(&marker)), (false, true));
        std::fs::remove_file(&marker).unwrap();
        assert_eq!(wait_for_view(&marker, Duration::ZERO), Waited::Withheld);
        assert_eq!(hovers_now(Some(&marker)), (false, false));
        util::write(&given_marker(&marker), "").unwrap();
        assert_eq!(wait_for_view(&marker, Duration::ZERO), Waited::Given);
        assert_eq!(hovers_now(Some(&marker)), (true, false));
        assert_eq!(hovers_now(None), (true, false));
        // A later batch taking the view again removes what the earlier one gave.
        let jobs = [job(dir.path(), "a")];
        let calls = Mutex::new(Vec::new());
        let answer = |_: &str, kind: Kind, _: bool| match kind {
            Kind::Evidence => failed("error: the view did not load"),
            Kind::Capture => ok(),
        };
        let source = source(&calls, &answer);
        run_all(dir.path(), &jobs, &source);
        assert_eq!(wait_for_view(&marker, Duration::ZERO), Waited::Withheld);
    }

    #[test]
    fn a_second_lane_takes_views_beside_the_data_captures_and_never_more_than_two_calls() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = [
            job(dir.path(), "a"),
            job(dir.path(), "b"),
            job(dir.path(), "c"),
        ];
        let calls = Mutex::new(Vec::new());
        let (now, most) = (
            std::sync::atomic::AtomicUsize::new(0),
            std::sync::atomic::AtomicUsize::new(0),
        );
        let answer = |id: &str, kind: Kind, _: bool| {
            use std::sync::atomic::Ordering::SeqCst;
            let at_once = now.fetch_add(1, SeqCst) + 1;
            most.fetch_max(at_once, SeqCst);
            // a's view is still being taken when c's data capture is called: on one lane it
            // would wait for ever, so it gives up after a while and fails the test.
            let waited = Instant::now();
            let mut attempt = ok();
            if (id, kind) == ("a", Kind::Evidence) {
                while !calls.lock().unwrap().iter().any(|c| c == "c capture") {
                    if waited.elapsed() > Duration::from_secs(20) {
                        attempt = failed("error: c's capture was not taken beside a's view");
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            now.fetch_sub(1, SeqCst);
            attempt
        };
        let source = source(&calls, &answer);
        let (summary, _) = run_lanes(dir.path(), &jobs, &source, 2);
        assert!(
            summary
                .workbooks
                .iter()
                .all(|w| w.capture.present() && w.evidence.present()),
            "{summary:?}"
        );
        assert_eq!(calls.lock().unwrap().len(), 6);
        assert!(most.load(std::sync::atomic::Ordering::SeqCst) <= 2);
        assert_eq!(summary.lanes, 2);
    }

    #[test]
    fn a_refusal_is_read_from_a_status_or_a_phrase_not_from_any_number() {
        assert!(refusal("error: HTTP 403 Forbidden").is_some());
        assert!(refusal("error: Too Many Requests").is_some());
        assert!(refusal("rows: 4290\ninteractive after 1429 ms").is_none());
    }

    #[test]
    fn a_job_waits_for_its_own_captures_only() {
        let ready = Ready::default();
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| ready.take("b").map(|j| j.id));
            ready.put(job(dir.path(), "a"));
            ready.put(job(dir.path(), "b"));
            assert_eq!(waiting.join().unwrap().as_deref(), Some("b"));
        });
        assert_eq!(ready.take("a").map(|j| j.id).as_deref(), Some("a"));
    }

    /// The layer-null rule's two readers (the fixture, filled at plan, and G1, decided again
    /// after the fixture gates) read the view of one conclusion: a view that lands after the wait
    /// ran out is read by neither, and one that arrived in time by both.
    #[test]
    fn a_run_concludes_on_its_rendered_view_once_whatever_lands_later() {
        let dir = tempfile::tempdir().unwrap();
        let evidence = dir.path().join("a.evidence.json");

        // Pending when the plan concludes; present by the time G1 would be decided again.
        let marker = pending_marker(dir.path(), "a");
        util::write(&marker, "v").unwrap();
        let mut late = ViewWait::new(
            Some(marker.clone()),
            Some(evidence.clone()),
            None,
            Duration::ZERO,
        );
        assert!(late.pending());
        let (at_plan, first) = late.conclude();
        assert!(first && at_plan.path.is_none());
        let at_plan = at_plan.clone();
        assert!(
            at_plan
                .waited
                .as_ref()
                .unwrap()
                .1
                .contains("did not arrive")
        );
        util::write(&evidence, "{}").unwrap();
        util::write(&given_marker(&marker), "").unwrap();
        std::fs::remove_file(&marker).unwrap();
        assert_eq!(
            hovers_now(Some(&marker)),
            (true, false),
            "a fresh look would see it"
        );
        let (at_rejudge, first) = late.conclude();
        assert!(!first);
        assert_eq!(at_rejudge, &at_plan, "G1 stands as first judged");
        assert!(!late.pending());

        // Arrived in time: both readers read it, and G1 is decided again.
        let mut in_time = ViewWait::new(Some(marker), Some(evidence.clone()), None, Duration::ZERO);
        let (at_plan, first) = in_time.conclude();
        assert!(first);
        assert_eq!(at_plan.path.as_deref(), Some(evidence.as_path()));
        assert!(at_plan.waited.as_ref().unwrap().1.contains("arrived after"));
        let at_plan = at_plan.clone();
        assert_eq!(in_time.conclude(), (&at_plan, false));

        // Not pending: the view is read as given, with no wait to record.
        let mut given = ViewWait::new(None, Some(evidence.clone()), None, Duration::ZERO);
        assert!(!given.pending());
        let (concluded, _) = given.conclude();
        assert_eq!(concluded.path.as_deref(), Some(evidence.as_path()));
        assert!(concluded.waited.is_none());
    }
}
