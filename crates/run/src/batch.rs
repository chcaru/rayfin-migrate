//! The batch run: many workbooks, one command, one portfolio summary.
//!
//! A manifest lists the workbooks with their published views and captures. Each workbook is run
//! by `run` in a child process of its own (a crash, a panic or a held port stays with its
//! workbook), into `<out>/workbooks/<id>/`, at most `jobs` at a time. Each finished workbook leaves
//! a record keyed on everything its run reads from outside its output directory (the workbook,
//! the capture, the view, the staging and model ids, the lakehouse, the tool and the built
//! packages); a later batch with the same key does not start it again, so an interrupted batch
//! resumes where it stopped, and inside a restarted run the run's own skip keys do the rest. The
//! portfolio summary is rebuilt from every workbook's scorecard at the end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rfm_fabric::stage;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::util::{self, Hasher};

/// The version of the manifest format.
pub const MANIFEST_VERSION: u32 = 1;

/// The most workbooks run at once. Every run stages and refreshes on the one shared Fabric
/// capacity, sends its DAX within the same user's `executeQueries` quota (paced across processes
/// by `rfm_fabric::quota`), and drives a headless browser of its own on this machine; beyond four,
/// runs slow each other down more than they overlap.
pub const MAX_JOBS: usize = 4;

/// The exit code of a run that passed with accepted deviations (as `run` exits).
pub const ACCEPTED_EXIT: i32 = 3;

/// The exit code of a run that passed but was not fully evaluated (as `run` exits): a gate on how
/// the app looks or behaves lacked an input the user can give. 4 is the oracle's "timed out".
pub const NOT_FULLY_EVALUATED_EXIT: i32 = 5;

/// A manifest as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// [`MANIFEST_VERSION`].
    pub version: u32,
    /// What every workbook shares unless it says otherwise.
    #[serde(default)]
    pub defaults: Defaults,
    /// The workbooks.
    #[serde(default, rename = "workbook")]
    pub workbooks: Vec<Entry>,
    /// Semantic models shared by the workbooks of a data cluster (`fleet organize --share-models`).
    #[serde(default, rename = "model")]
    pub models: Vec<ModelEntry>,
    /// The Fabric workspaces the workbooks name, by name (`[workspaces.<name>]`).
    #[serde(default)]
    pub workspaces: BTreeMap<String, WorkspaceEntry>,
}

/// A Fabric workspace a manifest's workbooks are run in. The name is what every other file
/// refers to; only this table holds the id.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceEntry {
    /// The workspace id (a GUID).
    pub id: String,
    /// Its lakehouse, for the workbooks run in it.
    pub lakehouse: Option<String>,
}

/// The workspace a workbook is run in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// Its name in the manifest.
    pub name: String,
    /// Its id.
    pub id: String,
}

/// A semantic model shared by several workbooks: every member of its data cluster, in this wave
/// or another, so that its design is the same union whichever wave builds it first.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEntry {
    /// The model id the members' entries name.
    pub id: String,
    /// The staging id the members' entries name.
    pub staging_id: String,
    /// Every member's workbook, relative to the manifest.
    pub workbooks: Vec<PathBuf>,
}

/// The defaults of a manifest.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    /// The workspace every workbook is run in, by its name in `[workspaces]`; `fleet run
    /// --workspace` (or its default) when absent.
    pub workspace: Option<String>,
    /// The lakehouse; the workspace's, else `run`'s default, when absent.
    pub lakehouse: Option<String>,
    /// The staging id is this prefix and the workbook's id, unless the workbook names one.
    pub staging_prefix: Option<String>,
    /// The model id is this prefix and the workbook's id, unless the workbook names one.
    pub model_prefix: Option<String>,
    /// A directory of captures: `<id>.json` there is the workbook's capture; the batch's capture
    /// step writes it there when it is missing.
    pub captures: Option<PathBuf>,
    /// A directory of Tableau's rendered views (`oracle evidence --out`): `<id>.evidence.json`
    /// there is the workbook's, for gate G4c. Without it, the rendered view is beside the capture.
    pub evidence: Option<PathBuf>,
    /// Never stage: a staged copy that is not current stops the workbook's data path.
    #[serde(default)]
    pub no_stage: bool,
    /// The time zones Tableau reads its clock in (`run --time-zone`): the site's zone, one
    /// IANA name, or several while it is not decided. A property of the portfolio's site.
    #[serde(default)]
    pub time_zones: Vec<String>,
}

/// One workbook of a manifest.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The workbook's id in the portfolio: lowercase letters, digits and `_`, starting with a
    /// letter; names its output directory.
    pub id: String,
    /// The packaged workbook, relative to the manifest; `workbooks/<id>.twbx` for a sample.
    pub workbook: Option<PathBuf>,
    /// The published view; the sample's for a sample.
    pub view_url: Option<String>,
    /// The oracle capture, relative to the manifest; taken there by the capture step when it is
    /// missing.
    pub capture: Option<PathBuf>,
    /// Tableau's rendered view for gate G4c, relative to the manifest; taken there by the capture
    /// step when it is missing.
    pub evidence: Option<PathBuf>,
    /// The staging id.
    pub staging_id: Option<String>,
    /// The model id.
    pub model_id: Option<String>,
    /// The time zones of the clock, when not the defaults'.
    pub time_zones: Option<Vec<String>>,
    /// The workspace, by name, when not the defaults'.
    pub workspace: Option<String>,
    /// A control: a workbook run beside the portfolio to check the tool (a sample whose results
    /// are known), counted apart from the portfolio's truth table and wholly migrated lines.
    #[serde(default)]
    pub control: bool,
    /// A corpus sample (`corpus/manifest.toml`), named by its corpus id as `id`: its workbook is
    /// `workbooks/<id>.twbx` beside the manifest, its view the sample's published view, its
    /// capture `<id>.json` in `RFM_CAPTURE_DIR` (else in `captures/` beside the manifest) and its
    /// rendered view `<id>.evidence.json` in `RFM_EVIDENCE_DIR` (else beside the capture), unless
    /// the entry names them. A run whose view is a sample's is checked against the sample's pins
    /// either way ([`crate::samples`]).
    #[serde(default)]
    pub sample: bool,
}

/// One workbook, resolved: what its run is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The id.
    pub id: String,
    /// The workbook file.
    pub workbook: PathBuf,
    /// The published view.
    pub view_url: String,
    /// The capture, when there is one.
    pub capture: Option<PathBuf>,
    /// The view `capture` is of when the capture step kept an earlier one of this workbook after
    /// it could not take `view_url`'s; the run judges on it.
    pub capture_view: Option<String>,
    /// Tableau's rendered view, when the manifest names one; else `run` looks beside the capture.
    pub evidence: Option<PathBuf>,
    /// While the batch is still taking the rendered view: the marker that exists until it is
    /// taken or has failed ([`crate::captures::pending_marker`]). The run waits for it only at
    /// the gates that read the view.
    pub evidence_pending: Option<PathBuf>,
    /// Where the manifest puts the capture (whether or not it is there yet); the batch's output
    /// directory when it does not say.
    pub capture_target: Option<PathBuf>,
    /// Where the manifest puts the rendered view; beside the capture when it does not say.
    pub evidence_target: Option<PathBuf>,
    /// The staging id; `run`'s default from the file name when absent.
    pub staging_id: Option<String>,
    /// The model id; the staging id when absent.
    pub model_id: Option<String>,
    /// The workspace, when the manifest names one; else the batch's.
    pub workspace: Option<Workspace>,
    /// The lakehouse.
    pub lakehouse: Option<String>,
    /// Never stage.
    pub no_stage: bool,
    /// The time zones of the clock; empty when none is known.
    pub time_zones: Vec<String>,
    /// A control, counted apart from the portfolio ([`Entry::control`]).
    pub control: bool,
    /// The corpus id when the workbook is a corpus sample: named so ([`Entry::sample`]) or run on
    /// a sample's published view. Its capture and rendered view must be the pinned ones.
    pub sample: Option<String>,
}

/// Reads a manifest and resolves its workbooks, refusing it whole when any entry is not valid:
/// a batch that starts is one whose every workbook can be run.
///
/// # Errors
///
/// [`Error::Usage`] naming every problem; I/O errors when the manifest cannot be read.
pub fn load(path: &Path) -> Result<Vec<Job>, Error> {
    let text = util::read_text(path)?;
    let manifest: Manifest = toml::from_str(&text)
        .map_err(|e| Error::Usage(format!("{} is not a valid manifest: {e}", path.display())))?;
    let base = path.parent().unwrap_or(Path::new("."));
    resolve(&manifest, base)
}

/// Resolves a manifest's workbooks against the manifest's directory.
///
/// # Errors
///
/// [`Error::Usage`] naming every problem.
pub fn resolve(manifest: &Manifest, base: &Path) -> Result<Vec<Job>, Error> {
    let mut problems = Vec::new();
    if manifest.version != MANIFEST_VERSION {
        problems.push(format!(
            "version {} is not {MANIFEST_VERSION}",
            manifest.version
        ));
    }
    if manifest.workbooks.is_empty() {
        problems.push("no [[workbook]]".to_owned());
    }
    let defaults = &manifest.defaults;
    for (name, workspace) in &manifest.workspaces {
        if !valid_id(name) {
            problems.push(format!(
                "workspace {name}: the name must be lowercase letters, digits and `_`, starting \
                 with a letter"
            ));
        }
        if !is_guid(&workspace.id) {
            problems.push(format!(
                "workspace {name}: the id must be a workspace id (a GUID)"
            ));
        }
    }
    let mut jobs: Vec<Job> = Vec::new();
    for entry in &manifest.workbooks {
        let id = &entry.id;
        let mut problem = |what: String| problems.push(format!("workbook {id}: {what}"));
        if !valid_id(id) {
            problem(
                "the id must be lowercase letters, digits and `_`, starting with a letter".into(),
            );
        }
        let workbook = match (&entry.workbook, entry.sample) {
            (Some(file), _) => base.join(file),
            (None, true) => base.join("workbooks").join(format!("{id}.twbx")),
            (None, false) => {
                problem("no workbook".into());
                PathBuf::new()
            }
        };
        if (entry.workbook.is_some() || entry.sample) && !workbook.is_file() {
            problem(format!("{} is not a file", workbook.display()));
        }
        let named_sample = if entry.sample {
            match crate::samples::by_id(id) {
                Ok(Some(sample)) => Some(sample),
                Ok(None) => {
                    problem(format!("`{id}` is not a sample of the corpus manifest"));
                    None
                }
                Err(e) => {
                    problem(e.to_string());
                    None
                }
            }
        } else {
            None
        };
        let view_url = match (&entry.view_url, &named_sample) {
            (Some(url), Some(sample))
                if crate::samples::of_view(url).ok().flatten().as_ref() != Some(sample) =>
            {
                problem(format!(
                    "view_url is not the published view of sample {id} ({})",
                    sample.view_url
                ));
                url.clone()
            }
            (Some(url), _) => url.clone(),
            (None, Some(sample)) => sample.view_url.clone(),
            (None, None) => {
                if !entry.sample {
                    problem("no view_url".into());
                }
                String::new()
            }
        };
        let sample = named_sample.map(|s| s.id).or_else(|| {
            crate::samples::of_view(&view_url)
                .ok()
                .flatten()
                .map(|s| s.id)
        });
        if !view_url.is_empty() {
            if !view_url.starts_with("https://") {
                problem("view_url must be an https address".into());
            } else if view_url.starts_with(crate::organize::UNKNOWN_VIEW) {
                problem(
                    "no view known (`fleet organize` found none): give its view_url, the \
                     published view, before running"
                        .into(),
                );
            }
        }
        // A named capture that is not there yet is where the capture step puts it.
        let sample_captures = base.join("captures");
        let capture_target = entry
            .capture
            .as_ref()
            .map(|c| base.join(c))
            .or_else(|| {
                defaults
                    .captures
                    .as_ref()
                    .map(|dir| base.join(dir).join(format!("{id}.json")))
            })
            .or_else(|| {
                entry
                    .sample
                    .then(|| crate::samples::capture_path(id, &sample_captures))
            });
        let evidence_target = entry
            .evidence
            .as_ref()
            .map(|e| base.join(e))
            .or_else(|| {
                defaults
                    .evidence
                    .as_ref()
                    .map(|dir| base.join(dir).join(format!("{id}.evidence.json")))
            })
            .or_else(|| {
                entry
                    .sample
                    .then(|| crate::samples::evidence_path(id, &sample_captures))
            });
        let capture = capture_target.clone().filter(|c| c.is_file());
        let evidence = evidence_target.clone().filter(|e| e.is_file());
        let staging_id = entry
            .staging_id
            .clone()
            .or_else(|| defaults.staging_prefix.as_ref().map(|p| prefixed(p, id)));
        if let Some(Err(e)) = staging_id.as_deref().map(stage::validate_staging_id) {
            problem(e.to_string());
        }
        let model_id = entry
            .model_id
            .clone()
            .or_else(|| defaults.model_prefix.as_ref().map(|p| prefixed(p, id)));
        if let Some(Err(e)) = model_id.as_deref().map(stage::validate_model_id) {
            problem(e.to_string());
        }
        let time_zones = entry
            .time_zones
            .clone()
            .unwrap_or_else(|| defaults.time_zones.clone());
        for zone in &time_zones {
            if rfm_plan::Zone::parse(zone).is_none() {
                problem(format!(
                    "`{zone}` is not a time zone of the IANA database (time_zones)"
                ));
            }
        }
        let named = entry.workspace.as_ref().or(defaults.workspace.as_ref());
        let table = named.and_then(|name| manifest.workspaces.get(name));
        if let (Some(name), None) = (named, table) {
            problem(format!("the workspace {name} has no [workspaces.{name}]"));
        }
        let workspace = named.zip(table).map(|(name, table)| Workspace {
            name: name.clone(),
            id: table.id.to_ascii_lowercase(),
        });
        // A lakehouse belongs to its workspace: one named twice must be the same.
        let lakehouse = match (
            table.and_then(|t| t.lakehouse.as_ref()),
            &defaults.lakehouse,
        ) {
            (Some(theirs), Some(default)) if theirs != default => {
                problem(format!(
                    "the lakehouse of workspace {} is {theirs}, [defaults] says {default}",
                    named.map_or("", String::as_str)
                ));
                Some(theirs.clone())
            }
            (theirs, default) => theirs.or(default.as_ref()).cloned(),
        };
        jobs.push(Job {
            id: id.clone(),
            workbook,
            view_url,
            capture,
            capture_view: None,
            evidence,
            evidence_pending: None,
            capture_target,
            evidence_target,
            staging_id,
            model_id,
            workspace,
            lakehouse,
            no_stage: defaults.no_stage,
            time_zones,
            control: entry.control,
            sample,
        });
    }
    // Two workbooks on one id, one staged copy or one model would overwrite each other.
    for (what, key) in [
        (
            "id",
            (|j: &Job| Some(j.id.clone())) as fn(&Job) -> Option<String>,
        ),
        ("staging id", |j| j.staging_id.clone()),
        ("model id", |j| {
            j.model_id.clone().or_else(|| j.staging_id.clone())
        }),
    ] {
        let mut seen = std::collections::BTreeMap::<String, &str>::new();
        // Shared only where a [[model]] entry declares it.
        let declared = |value: &str| {
            what != "id"
                && manifest
                    .models
                    .iter()
                    .any(|m| m.id == value || m.staging_id == value)
        };
        for job in &jobs {
            if let Some(value) = key(job)
                && !declared(&value)
                && let Some(first) = seen.insert(value.clone(), &job.id)
            {
                problems.push(format!(
                    "workbooks {first} and {} share the {what} {value}",
                    job.id
                ));
            }
        }
    }
    // One model built from several workbooks needs the data path to plan every member and stage
    // their union (`designs::merge`); until it does, members sharing a model would overwrite
    // each other's tables. The table is read and checked, so that a manifest written by
    // `fleet organize --share-models` is refused for that reason and no other.
    for model in &manifest.models {
        let members: Vec<&Job> = jobs
            .iter()
            .filter(|j| j.model_id.as_deref() == Some(model.id.as_str()))
            .collect();
        for job in &members {
            if job.staging_id.as_deref() != Some(model.staging_id.as_str()) {
                problems.push(format!(
                    "workbook {}: model {} is staged under {}, not {}",
                    job.id,
                    model.id,
                    model.staging_id,
                    job.staging_id.as_deref().unwrap_or("its own staging id")
                ));
            }
        }
        problems.push(format!(
            "model {} is shared by {} workbooks ({} in this manifest): the data path does not yet \
             build one model from several workbooks; organize the wave without --share-models",
            model.id,
            model.workbooks.len(),
            members.len()
        ));
    }
    if problems.is_empty() {
        Ok(jobs)
    } else {
        Err(Error::Usage(format!(
            "the manifest is not valid:\n  {}",
            problems.join("\n  ")
        )))
    }
}

/// A prefix and a workbook's id, as a staging or model id: as they are when that fits in
/// [`stage::MAX_STAGING_ID`] characters, else the id cut short and ended with six hex digits of
/// its digest, so that two long ids that start alike stay apart and the same id always gives the
/// same name (a batch resumed finds its staged copy and model again).
fn prefixed(prefix: &str, id: &str) -> String {
    let whole = format!("{prefix}{id}");
    if whole.len() <= stage::MAX_STAGING_ID {
        return whole;
    }
    let digest = util::sha256(id.as_bytes());
    let keep = stage::MAX_STAGING_ID.saturating_sub(prefix.len() + 7);
    let head = id.get(..keep).unwrap_or(id).trim_end_matches('_');
    if head.is_empty() {
        format!("{prefix}{}", &digest[..6])
    } else {
        format!("{prefix}{head}_{}", &digest[..6])
    }
}

fn valid_id(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The output directory of a workbook's run.
pub fn run_dir(out: &Path, id: &str) -> PathBuf {
    out.join("workbooks").join(id)
}

/// Refuses, naming each, a capture or rendered view the manifest puts inside the runs' own
/// output (`<out>/workbooks`): a run writes its own capture there (`data/capture.json`) when it
/// is given none, so a file of the manifest's there could be overwritten by it, or read as the
/// manifest's after the batch withheld it.
///
/// # Errors
///
/// [`Error::Usage`] naming every such file.
pub fn outside_runs(jobs: &[Job], out: &Path) -> Result<(), Error> {
    let runs = comparable(&out.join("workbooks"));
    let runs = &runs;
    let problems: Vec<String> = jobs
        .iter()
        .flat_map(|job| {
            [
                ("capture", &job.capture_target),
                ("rendered view", &job.evidence_target),
            ]
            .into_iter()
            .filter_map(move |(what, path)| {
                let path = path.as_ref()?;
                comparable(path).starts_with(runs).then(|| {
                    format!(
                        "workbook {}: its {what} {} is inside the runs' output {}: name a path \
                         outside it",
                        job.id,
                        path.display(),
                        out.join("workbooks").display()
                    )
                })
            })
        })
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(Error::Usage(format!(
            "the manifest is not valid:\n  {}",
            problems.join("\n  ")
        )))
    }
}

/// `path` made absolute with `.` and `..` resolved by name, and in lowercase on Windows, whose
/// file names are compared without case.
fn comparable(path: &Path) -> PathBuf {
    use std::path::Component;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut resolved = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            other => resolved.push(other),
        }
    }
    if cfg!(windows) {
        PathBuf::from(resolved.to_string_lossy().to_lowercase())
    } else {
        resolved
    }
}

/// Where a workbook's record is kept.
fn record_path(out: &Path, id: &str) -> PathBuf {
    out.join("state").join(format!("{id}.json"))
}

/// How a workbook's run ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    /// The workbook's id.
    pub id: String,
    /// The key of its inputs (see the module documentation).
    pub key: String,
    /// The run's exit code; none when it could not be started or was killed.
    pub exit: Option<i32>,
    /// Why it could not be started, or what it printed last when it did not finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Its wall time, in seconds.
    pub seconds: f64,
    /// Whether this batch did not start it because a finished run with the same key exists.
    #[serde(default, skip_serializing)]
    pub reused: bool,
}

impl Record {
    /// Whether the run finished with a result: passed (0), passed with accepted deviations (3),
    /// passed but not fully evaluated (5) or failed (1), and wrote its scorecard (no `error`; see
    /// [`own_scorecard`]). Anything else (a usage error, a panic, a kill, an error that stopped
    /// the run before its scorecard, which exits 1 like a failure) did not finish.
    pub fn finished(&self) -> bool {
        self.error.is_none() && finished_exit(self.exit)
    }
}

fn finished_exit(exit: Option<i32>) -> bool {
    matches!(exit, Some(0 | 1 | ACCEPTED_EXIT | NOT_FULLY_EVALUATED_EXIT))
}

/// What `spawned` says once it is known whether the run wrote `scorecard` itself (modified at or
/// after `since`): an exit with a result whose scorecard is an earlier run's (the run stopped on
/// an error before writing one, and exits 1 like a failure) carries an error naming that, so
/// that the earlier run's verdict is neither reported as this run's nor reused.
fn own_scorecard(spawned: Spawned, scorecard: &Path, since: std::time::SystemTime) -> Spawned {
    if !finished_exit(spawned.exit) {
        return spawned;
    }
    let written = std::fs::metadata(scorecard).and_then(|m| m.modified());
    if written.is_ok_and(|written| written >= since) {
        return Spawned {
            exit: spawned.exit,
            error: None,
        };
    }
    let earlier = if scorecard.is_file() {
        " (the one in its directory is an earlier run's and is not read)"
    } else {
        ""
    };
    Spawned {
        error: Some(format!(
            "the run exited with {} without writing its scorecard{earlier}: {}",
            spawned.exit.unwrap_or_default(),
            spawned
                .error
                .unwrap_or_else(|| "its log says why".to_owned())
        )),
        ..spawned
    }
}

/// What a child run reported.
#[derive(Debug, Clone, PartialEq)]
pub struct Spawned {
    /// Its exit code, when it exited.
    pub exit: Option<i32>,
    /// Why it could not be started or did not finish (for an exit with a result, what it said
    /// last, kept only when it wrote no scorecard of its own).
    pub error: Option<String>,
}

/// How to run a batch.
#[derive(Debug, Clone)]
pub struct BatchOptions {
    /// The batch's output directory.
    pub out: PathBuf,
    /// At most this many workbooks at once (1 to [`MAX_JOBS`]).
    pub jobs: usize,
    /// Start every workbook again, even those whose last run finished with the same key (each
    /// run still skips its own unchanged steps).
    pub force: bool,
    /// Start again the workbooks whose last run failed.
    pub rerun_failed: bool,
    /// What else every run's key depends on: the tool and the built packages.
    pub tool_key: String,
}

/// The key of a workbook's inputs.
///
/// # Errors
///
/// When the workbook or the capture cannot be read.
pub fn key(job: &Job, tool_key: &str) -> Result<String, Error> {
    let mut key = Hasher::new();
    key.add("tool", tool_key)
        .add("workbook", util::sha256(&util::read(&job.workbook)?))
        .add("view", &job.view_url)
        .add("staging", job.staging_id.as_deref().unwrap_or(""))
        .add("model", job.model_id.as_deref().unwrap_or(""))
        .add("lakehouse", job.lakehouse.as_deref().unwrap_or(""))
        .add("stage", if job.no_stage { "never" } else { "allowed" })
        .add("timeZones", job.time_zones.join(","));
    // Only when named, so that a manifest naming none keeps its runs' keys.
    if let Some(workspace) = &job.workspace {
        key.add("workspace", &workspace.id);
    }
    match &job.capture {
        Some(capture) => key.add("capture", util::sha256(&util::read(capture)?)),
        None => key.add("capture", "none"),
    };
    match evidence_digest(job)? {
        Some(digest) => key.add("evidence", digest),
        None => key.add("evidence", "none"),
    };
    Ok(key.hex())
}

/// The digest of the rendered view a run of `job` reads: the one named, or else the one beside
/// the capture.
fn evidence_digest(job: &Job) -> Result<Option<String>, Error> {
    let evidence = job.evidence.clone().or_else(|| {
        job.capture
            .as_deref()
            .and_then(rfm_validate::gates::g4::TableauView::beside)
    });
    evidence
        .map(|e| util::read(&e).map(|b| util::sha256(&b)))
        .transpose()
}

/// Whether the run in `dir` read the rendered view `settled` names (its scorecard's
/// `workbook.evidenceSha256`): a run that waited for its view and went on without it (the wait
/// ran out) was not compared with the view the batch took after all.
fn read_the_view(settled: &Job, dir: &Path) -> bool {
    let card: Option<serde_json::Value> = util::read_json(&dir.join("scorecard.json")).ok();
    let read = card
        .as_ref()
        .and_then(|c| c["workbook"]["evidenceSha256"].as_str().map(str::to_owned));
    evidence_digest(settled).is_ok_and(|digest| digest == read)
}

/// The last record of each job in `out`, as a batch that starts nothing would see it: every
/// finished run counts as reused, whether or not its inputs have changed since; a job with no
/// record did not run.
pub fn recorded(jobs: &[Job], out: &Path) -> Vec<Record> {
    jobs.iter()
        .map(
            |job| match util::read_json::<Record>(&record_path(out, &job.id)) {
                Ok(record) => Record {
                    reused: true,
                    ..record
                },
                Err(_) => Record {
                    id: job.id.clone(),
                    key: String::new(),
                    exit: None,
                    error: Some("not run in this output directory".to_owned()),
                    seconds: 0.0,
                    reused: true,
                },
            },
        )
        .collect()
}

/// The jobs and records a portfolio covers after a batch that ran only `ran` of the manifest's
/// `jobs` (`--only`): the records of this batch, and the last record in `out` of every other job
/// that has one, as [`recorded`] reads it (reused), in the manifest's order. So a rerun of a few
/// workbooks leaves a portfolio of every workbook run in `out`, not of the few; a job never run
/// in `out` is not listed.
pub fn with_earlier(
    jobs: &[Job],
    ran: &[Job],
    records: Vec<Record>,
    out: &Path,
) -> (Vec<Job>, Vec<Record>) {
    let mut all_jobs = Vec::new();
    let mut all_records = records;
    for job in jobs {
        if ran.iter().any(|r| r.id == job.id) {
            all_jobs.push(job.clone());
        } else if record_path(out, &job.id).is_file() {
            all_records.extend(recorded(std::slice::from_ref(job), out));
            all_jobs.push(job.clone());
        }
    }
    (all_jobs, all_records)
}

/// Runs the batch: every job not reused, through `spawn`, at most `jobs` at a time. One
/// workbook's failure, error or crash is recorded and the others go on. Returns each job's
/// record, in the manifest's order.
///
/// # Errors
///
/// [`Error::Usage`] for a job count out of range; I/O errors writing a record.
pub fn run(
    jobs: &[Job],
    options: &BatchOptions,
    spawn: &(dyn Fn(&Job, &Path) -> Spawned + Sync),
    progress: &(dyn Fn(&str) + Sync),
) -> Result<Vec<Record>, Error> {
    run_prepared(
        jobs,
        options,
        &|job| job.clone(),
        &|job| job.clone(),
        spawn,
        progress,
    )
}

/// [`run`], with each job first given to `prepare` (which may wait, for example for its
/// captures) by the worker about to start it, in the manifest's order: whether it is reused is
/// decided on the prepared job. A prepared job whose rendered view is still being taken
/// (`evidence_pending`) is started without that decision (the view is new, so the run cannot be
/// reused), and its key is that of the job `settle` returns once the run has ended (which may
/// wait for the view).
///
/// # Errors
///
/// As [`run`].
pub fn run_prepared(
    jobs: &[Job],
    options: &BatchOptions,
    prepare: &(dyn Fn(&Job) -> Job + Sync),
    settle: &(dyn Fn(&Job) -> Job + Sync),
    spawn: &(dyn Fn(&Job, &Path) -> Spawned + Sync),
    progress: &(dyn Fn(&str) + Sync),
) -> Result<Vec<Record>, Error> {
    if !(1..=MAX_JOBS).contains(&options.jobs) {
        return Err(Error::Usage(format!(
            "--jobs must be 1 to {MAX_JOBS}: the capacity, the query quota and this machine are \
             shared by every run"
        )));
    }
    let total = jobs.len();
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, Record)>> = Mutex::new(Vec::new());
    let failed_write: Mutex<Option<Error>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..options.jobs.min(total.max(1)) {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::SeqCst);
                    let Some(listed) = jobs.get(n) else {
                        break;
                    };
                    let job = prepare(listed);
                    let pending = job.evidence_pending.is_some();
                    let keyed = if pending {
                        Ok(None)
                    } else {
                        key(&job, &options.tool_key).map(Some)
                    };
                    let record = match keyed {
                        Err(e) => {
                            progress(&format!("{}: not started: {e}", job.id));
                            Record {
                                id: job.id.clone(),
                                key: String::new(),
                                exit: None,
                                error: Some(e.to_string()),
                                seconds: 0.0,
                                reused: false,
                            }
                        }
                        Ok(key) => {
                            match key.as_deref().and_then(|key| reusable(&job, key, options)) {
                                Some(mut record) => {
                                    record.reused = true;
                                    progress(&format!(
                                        "{}: unchanged since its last run, not started",
                                        job.id
                                    ));
                                    record
                                }
                                None => {
                                    progress(&format!("[{}/{total}] {}: started", n + 1, job.id));
                                    let started = Instant::now();
                                    // A second's margin: a file's time can lag the precise
                                    // clock by a tick of the coarse one.
                                    let since = std::time::SystemTime::now()
                                        - std::time::Duration::from_secs(1);
                                    let dir = run_dir(&options.out, &job.id);
                                    let spawned = own_scorecard(
                                        spawn(&job, &dir),
                                        &dir.join("scorecard.json"),
                                        since,
                                    );
                                    // Keyed on the view it was compared with, now that it is
                                    // there; never reused when it went on without that view.
                                    let key = key.unwrap_or_else(|| {
                                        let settled = settle(&job);
                                        if read_the_view(&settled, &run_dir(&options.out, &job.id))
                                        {
                                            crate::batch::key(&settled, &options.tool_key)
                                                .unwrap_or_default()
                                        } else {
                                            String::new()
                                        }
                                    });
                                    let record = Record {
                                        id: job.id.clone(),
                                        key,
                                        exit: spawned.exit,
                                        error: spawned.error,
                                        seconds: util::seconds(started),
                                        reused: false,
                                    };
                                    progress(&format!(
                                        "[{}/{total}] {}: {} in {:.0} s",
                                        n + 1,
                                        job.id,
                                        describe(&record),
                                        record.seconds
                                    ));
                                    if let Err(e) = util::write_json(
                                        &record_path(&options.out, &job.id),
                                        &record,
                                    ) && let Ok(mut slot) = failed_write.lock()
                                    {
                                        slot.get_or_insert(e);
                                    }
                                    record
                                }
                            }
                        }
                    };
                    if let Ok(mut done) = done.lock() {
                        done.push((n, record));
                    }
                }
            });
        }
    });
    if let Some(e) = failed_write.into_inner().ok().flatten() {
        return Err(e);
    }
    let mut records = done.into_inner().unwrap_or_default();
    records.sort_by_key(|(index, _)| *index);
    Ok(records.into_iter().map(|(_, record)| record).collect())
}

/// A job's last record, when this batch need not start it again: it finished with the same key
/// and left its scorecard, no run was cut off in its directory since, and neither --force nor
/// --rerun-failed (for a failure) says otherwise.
fn reusable(job: &Job, key: &str, options: &BatchOptions) -> Option<Record> {
    let last: Option<Record> = util::read_json(&record_path(&options.out, &job.id)).ok();
    let dir = run_dir(&options.out, &job.id);
    let scorecard = dir.join("scorecard.json");
    last.filter(|r| {
        !options.force
            && r.key == key
            && r.finished()
            && scorecard.is_file()
            && crate::unfinished(&dir).is_none()
            && !(options.rerun_failed && r.exit == Some(1))
    })
}

fn describe(record: &Record) -> String {
    if let (Some(_), Some(error)) = (record.exit, &record.error)
        && finished_exit(record.exit)
    {
        return format!("stopped before its result: {error}");
    }
    match record.exit {
        Some(0) => "passed".to_owned(),
        Some(ACCEPTED_EXIT) => "passed with accepted deviations".to_owned(),
        Some(NOT_FULLY_EVALUATED_EXIT) => "passed, not fully evaluated".to_owned(),
        Some(1) => "failed".to_owned(),
        Some(code) => format!("did not finish (exit {code})"),
        None => format!(
            "did not finish ({})",
            record.error.as_deref().unwrap_or("no exit code")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("portfolio.toml");
        std::fs::write(&path, body).unwrap();
        path
    }

    fn setup() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("books")).unwrap();
        std::fs::create_dir_all(dir.path().join("captures")).unwrap();
        for id in ["a", "b", "c"] {
            std::fs::write(dir.path().join(format!("books/{id}.twbx")), id).unwrap();
        }
        std::fs::write(dir.path().join("captures/a.json"), "{}").unwrap();
        dir
    }

    const THREE: &str = r#"
version = 1
[defaults]
staging_prefix = "p2_"
model_prefix = "rs_"
captures = "captures"
no_stage = true

[[workbook]]
id = "a"
workbook = "books/a.twbx"
view_url = "https://example.com/views/A/Board"

[[workbook]]
id = "b"
workbook = "books/b.twbx"
view_url = "https://example.com/views/B/Board"

[[workbook]]
id = "c"
workbook = "books/c.twbx"
view_url = "https://example.com/views/C/Board"
model_id = "own_c"
control = true
"#;

    #[test]
    fn a_manifest_resolves_defaults_and_names_every_problem() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        assert_eq!(jobs.len(), 3);
        assert_eq!(jobs[0].staging_id.as_deref(), Some("p2_a"));
        assert_eq!(jobs[0].model_id.as_deref(), Some("rs_a"));
        assert!(
            jobs[0]
                .capture
                .as_ref()
                .unwrap()
                .ends_with("captures/a.json")
        );
        assert_eq!(jobs[1].capture, None, "no capture in the directory: none");
        assert_eq!(jobs[2].model_id.as_deref(), Some("own_c"));
        assert!(jobs.iter().all(|j| j.no_stage));
        assert_eq!(
            jobs.iter().map(|j| j.control).collect::<Vec<_>>(),
            [false, false, true]
        );

        let bad = r#"
version = 1
[[workbook]]
id = "A"
workbook = "books/missing.twbx"
view_url = "http://example.com/v"
[[workbook]]
id = "b"
workbook = "books/b.twbx"
view_url = "https://example.com/v"
staging_id = "same"
[[workbook]]
id = "c"
workbook = "books/c.twbx"
view_url = "https://unknown.invalid/c"
staging_id = "same"
"#;
        let Err(Error::Usage(message)) = load(&manifest(dir.path(), bad)) else {
            panic!("a bad manifest is refused");
        };
        for expected in [
            "workbook A: the id must be",
            "missing.twbx is not a file",
            "view_url must be an https address",
            "workbooks b and c share the staging id same",
            "workbook c: no view known",
        ] {
            assert!(message.contains(expected), "{expected}: {message}");
        }
        let unknown = "version = 1\n[[workbook]]\nid = \"a\"\nworkbook = \"books/a.twbx\"\nview_url = \"https://e\"\ncolour = 1\n";
        assert!(
            load(&manifest(dir.path(), unknown)).is_err(),
            "unknown keys"
        );
    }

    #[test]
    fn a_sample_is_named_by_its_corpus_id_and_found_by_its_view() {
        let sample = crate::samples::samples().unwrap().remove(0);
        let dir = setup();
        std::fs::create_dir_all(dir.path().join("workbooks")).unwrap();
        std::fs::write(
            dir.path().join(format!("workbooks/{}.twbx", sample.id)),
            "w",
        )
        .unwrap();
        let body = format!(
            "version = 1\n[[workbook]]\nid = \"{id}\"\nsample = true\n\
             [[workbook]]\nid = \"a\"\nworkbook = \"books/a.twbx\"\nview_url = \"{url}/\"\n\
             [[workbook]]\nid = \"b\"\nworkbook = \"books/b.twbx\"\nview_url = \"https://example.com/views/B/Board\"\n",
            id = sample.id,
            url = sample.view_url.replacen("/views/", "/VIEWS/", 1),
        );
        let jobs = load(&manifest(dir.path(), &body)).unwrap();
        assert!(
            jobs[0]
                .workbook
                .ends_with(format!("workbooks/{}.twbx", sample.id))
        );
        assert_eq!(jobs[0].view_url, sample.view_url);
        assert!(
            jobs[0]
                .capture_target
                .as_ref()
                .unwrap()
                .ends_with(format!("{}.json", sample.id))
        );
        assert!(
            jobs[0]
                .evidence_target
                .as_ref()
                .unwrap()
                .ends_with(format!("{}.evidence.json", sample.id))
        );
        assert_eq!(
            jobs.iter().map(|j| j.sample.as_deref()).collect::<Vec<_>>(),
            [Some(sample.id.as_str()), Some(sample.id.as_str()), None],
            "a sample by its id, by its view under another id, and no sample"
        );

        let bad = format!(
            "version = 1\n[[workbook]]\nid = \"not_a_sample\"\nsample = true\n\
             [[workbook]]\nid = \"{id}\"\nsample = true\nview_url = \"https://example.com/views/B/Board\"\n\
             [[workbook]]\nid = \"c\"\nworkbook = \"books/c.twbx\"\n",
            id = sample.id,
        );
        let Err(Error::Usage(message)) = load(&manifest(dir.path(), &bad)) else {
            panic!("a bad manifest is refused");
        };
        for expected in [
            "`not_a_sample` is not a sample of the corpus manifest",
            "not_a_sample.twbx is not a file",
            "view_url is not the published view of sample",
            "workbook c: no view_url",
        ] {
            assert!(message.contains(expected), "{expected}: {message}");
        }
    }

    #[test]
    fn the_committed_fixture_manifest_names_every_sample_and_no_file() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/fixture-eight.toml");
        let manifest: Manifest = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let ids: Vec<&str> = manifest.workbooks.iter().map(|w| w.id.as_str()).collect();
        let samples = crate::samples::samples().unwrap();
        assert_eq!(
            ids,
            samples.iter().map(|s| s.id.as_str()).collect::<Vec<_>>()
        );
        assert!(manifest.workbooks.iter().all(|w| w.sample
            && w.workbook.is_none()
            && w.view_url.is_none()
            && w.capture.is_none()
            && w.evidence.is_none()));
    }

    #[test]
    fn a_manifest_names_its_workspaces_and_each_workbook_runs_in_one() {
        let dir = setup();
        let named = r#"
version = 1
[defaults]
workspace = "wave_a"

[workspaces.wave_a]
id = "00000000-0000-0000-0000-00000000000A"
lakehouse = "lake_a"

[workspaces.wave_b]
id = "00000000-0000-0000-0000-00000000000b"

[[workbook]]
id = "a"
workbook = "books/a.twbx"
view_url = "https://example.com/views/A/Board"

[[workbook]]
id = "b"
workbook = "books/b.twbx"
view_url = "https://example.com/views/B/Board"
workspace = "wave_b"
"#;
        let jobs = load(&manifest(dir.path(), named)).unwrap();
        let workspace = |j: &Job| j.workspace.clone().map(|w| (w.name, w.id));
        assert_eq!(
            workspace(&jobs[0]),
            Some((
                "wave_a".into(),
                "00000000-0000-0000-0000-00000000000a".into()
            ))
        );
        assert_eq!(jobs[0].lakehouse.as_deref(), Some("lake_a"));
        assert_eq!(workspace(&jobs[1]).unwrap().0, "wave_b");
        assert_eq!(jobs[1].lakehouse, None, "wave_b names no lakehouse");

        // The workspace is an input of the run: another id is another key; none keeps the old.
        let unnamed = Job {
            workspace: None,
            ..jobs[0].clone()
        };
        let moved = Job {
            workspace: jobs[1].workspace.clone(),
            ..jobs[0].clone()
        };
        let keys: Vec<String> = [&jobs[0], &moved, &unnamed]
            .iter()
            .map(|j| key(j, "tool").unwrap())
            .collect();
        assert!(keys[0] != keys[1] && keys[0] != keys[2] && keys[1] != keys[2]);

        let bad = r#"
version = 1
[defaults]
workspace = "wave_a"
lakehouse = "other_lake"

[workspaces.wave_a]
id = "00000000-0000-0000-0000-00000000000a"
lakehouse = "lake_a"

[workspaces.Wave]
id = "not-a-guid"

[[workbook]]
id = "a"
workbook = "books/a.twbx"
view_url = "https://example.com/views/A/Board"

[[workbook]]
id = "b"
workbook = "books/b.twbx"
view_url = "https://example.com/views/B/Board"
workspace = "missing"
"#;
        let Err(Error::Usage(message)) = load(&manifest(dir.path(), bad)) else {
            panic!("a bad manifest is refused");
        };
        for expected in [
            "workspace Wave: the name must be",
            "workspace Wave: the id must be a workspace id",
            "workbook a: the lakehouse of workspace wave_a is lake_a, [defaults] says other_lake",
            "workbook b: the workspace missing has no [workspaces.missing]",
        ] {
            assert!(message.contains(expected), "{expected}: {message}");
        }
    }

    #[test]
    fn a_prefixed_id_too_long_for_fabric_is_cut_short_and_stays_apart() {
        assert_eq!(prefixed("p_", "short"), "p_short");
        let long = "a_workbook_whose_id_is_much_too_long_x";
        let other = "a_workbook_whose_id_is_much_too_long_y";
        for prefix in ["rfm_waves_model_", "b6m_", "x"] {
            let (one, two) = (prefixed(prefix, long), prefixed(prefix, other));
            assert!(one.len() <= stage::MAX_STAGING_ID, "{one}");
            assert!(stage::validate_model_id(&one).is_ok(), "{one}");
            assert!(one.starts_with(prefix) && one != two, "{one} {two}");
            assert_eq!(one, prefixed(prefix, long), "the same id, the same name");
        }
    }

    #[test]
    fn a_manifest_names_the_evidence_captures_and_they_are_in_the_key() {
        let dir = setup();
        std::fs::create_dir_all(dir.path().join("evidence")).unwrap();
        std::fs::write(dir.path().join("evidence/a.evidence.json"), "{}").unwrap();
        let body = THREE.replace(
            "captures = \"captures\"\n",
            "captures = \"captures\"\nevidence = \"evidence\"\n",
        );
        let jobs = load(&manifest(dir.path(), &body)).unwrap();
        assert!(
            jobs[0]
                .evidence
                .as_ref()
                .unwrap()
                .ends_with("evidence/a.evidence.json")
        );
        assert_eq!(jobs[1].evidence, None, "none in the directory: none");
        let before = key(&jobs[0], "t").unwrap();
        std::fs::write(dir.path().join("evidence/a.evidence.json"), "{\"x\":1}").unwrap();
        assert_ne!(
            key(&jobs[0], "t").unwrap(),
            before,
            "a new rendering reruns"
        );

        // Without a name, the one beside the capture is the run's and the key's.
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let before = key(&jobs[0], "t").unwrap();
        std::fs::write(dir.path().join("captures/a.evidence.json"), "{}").unwrap();
        assert_ne!(key(&jobs[0], "t").unwrap(), before);

        let missing = THREE.replace(
            "id = \"b\"\n",
            "id = \"b\"\nevidence = \"evidence/none.json\"\n",
        );
        let jobs = load(&manifest(dir.path(), &missing)).unwrap();
        assert_eq!(jobs[1].evidence, None, "not there yet");
        assert!(
            jobs[1]
                .evidence_target
                .as_ref()
                .unwrap()
                .ends_with("evidence/none.json"),
            "the capture step puts it where the manifest says"
        );
    }

    #[test]
    fn a_shared_model_is_read_checked_and_refused_until_the_data_path_builds_one() {
        let dir = setup();
        let shared = format!(
            "{}\n[[model]]\nid = \"rs_m_a\"\nstaging_id = \"p2_m_a\"\nworkbooks = [\"books/a.twbx\", \"books/b.twbx\"]\n",
            THREE
                .replace(
                    "id = \"a\"\n",
                    "id = \"a\"\nstaging_id = \"p2_m_a\"\nmodel_id = \"rs_m_a\"\n"
                )
                .replace(
                    "id = \"b\"\n",
                    "id = \"b\"\nstaging_id = \"p2_m_b\"\nmodel_id = \"rs_m_a\"\n"
                )
        );
        let Err(Error::Usage(message)) = load(&manifest(dir.path(), &shared)) else {
            panic!("a shared model is refused");
        };
        for expected in [
            "model rs_m_a is shared by 2 workbooks (2 in this manifest): the data path does not yet build one model",
            "workbook b: model rs_m_a is staged under p2_m_a, not p2_m_b",
        ] {
            assert!(message.contains(expected), "{expected}: {message}");
        }
        assert!(!message.contains("unknown field"), "{message}");
    }

    #[test]
    fn a_prepared_job_is_keyed_and_run_as_prepared() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let out = dir.path().join("out");
        let started = Mutex::new(Vec::new());
        // The capture step hands b its capture as the batch reaches it.
        std::fs::write(dir.path().join("captures/b.json"), "{}").unwrap();
        let prepare = |job: &Job| Job {
            capture: job.capture_target.clone().filter(|c| c.is_file()),
            ..job.clone()
        };
        let spawn = |job: &Job, dir: &Path| {
            started
                .lock()
                .unwrap()
                .push((job.id.clone(), job.capture.is_some()));
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("scorecard.json"), "{}").unwrap();
            Spawned {
                exit: Some(0),
                error: None,
            }
        };
        let records = run_prepared(
            &jobs,
            &options(&out),
            &prepare,
            &|job| job.clone(),
            &spawn,
            &|_| {},
        )
        .unwrap();
        assert_eq!(
            records.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        let mut seen = started.lock().unwrap().clone();
        seen.sort();
        assert_eq!(
            seen,
            [("a".into(), true), ("b".into(), true), ("c".into(), false)]
        );
        assert_eq!(records[1].key, key(&prepare(&jobs[1]), "tool-1").unwrap());
    }

    #[test]
    fn a_job_whose_view_is_still_being_taken_starts_and_is_keyed_on_the_view_it_got() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let only_a = &jobs[..1];
        let out = dir.path().join("out");
        let view = dir.path().join("captures/a.evidence.json");
        let marker = dir.path().join("a.pending");
        let prepare = |job: &Job| Job {
            evidence: Some(view.clone()),
            evidence_pending: Some(marker.clone()),
            ..job.clone()
        };
        let settle = |job: &Job| Job {
            evidence_pending: None,
            ..job.clone()
        };
        let spawn = |_: &Job, run: &Path| {
            std::fs::create_dir_all(run).unwrap();
            // The view arrives while the run goes on, and the run reads it.
            std::fs::write(&view, "{\"view\": 1}").unwrap();
            let read = util::sha256(b"{\"view\": 1}");
            std::fs::write(
                run.join("scorecard.json"),
                format!("{{\"workbook\": {{\"evidenceSha256\": \"{read}\"}}}}"),
            )
            .unwrap();
            Spawned {
                exit: Some(0),
                error: None,
            }
        };
        let batch = |prepare: &(dyn Fn(&Job) -> Job + Sync)| {
            run_prepared(only_a, &options(&out), prepare, &settle, &spawn, &|_| {}).unwrap()
        };
        let records = batch(&prepare);
        assert!(records[0].error.is_none(), "{:?}", records[0].error);
        assert_eq!(
            records[0].key,
            key(&settle(&prepare(&jobs[0])), "tool-1").unwrap()
        );
        // A view being taken again is new: the run starts again.
        assert!(!batch(&prepare)[0].reused);
        // The same view, there before the run starts: the run is reused.
        assert!(batch(&|job: &Job| settle(&prepare(job)))[0].reused);
    }

    #[test]
    fn a_run_that_went_on_without_its_view_is_not_keyed_on_the_view_taken_after() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let only_a = &jobs[..1];
        let out = dir.path().join("out");
        let view = dir.path().join("captures/a.evidence.json");
        let marker = dir.path().join("a.pending");
        let prepare = |job: &Job| Job {
            evidence: Some(view.clone()),
            evidence_pending: Some(marker.clone()),
            ..job.clone()
        };
        let settle = |job: &Job| Job {
            evidence_pending: None,
            ..job.clone()
        };
        // The run's wait ran out: its scorecard names no view; the batch took it afterwards.
        let spawn = |_: &Job, run: &Path| {
            std::fs::create_dir_all(run).unwrap();
            std::fs::write(run.join("scorecard.json"), "{\"workbook\": {}}").unwrap();
            std::fs::write(&view, "{\"view\": 1}").unwrap();
            Spawned {
                exit: Some(5),
                error: None,
            }
        };
        let records =
            run_prepared(only_a, &options(&out), &prepare, &settle, &spawn, &|_| {}).unwrap();
        assert_eq!(records[0].key, "", "never reused");
        let again = run_prepared(
            only_a,
            &options(&out),
            &|job: &Job| settle(&prepare(job)),
            &settle,
            &spawn,
            &|_| {},
        )
        .unwrap();
        assert!(!again[0].reused, "compared with the view this time");
    }

    #[test]
    fn a_capture_or_view_inside_the_runs_own_output_is_refused_by_name() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let out = dir.path().join("out");
        outside_runs(&jobs, &out).unwrap();
        let mut aliased = jobs.clone();
        aliased[1].capture_target = Some(dir.path().join("out/x/../workbooks/b/data/capture.json"));
        aliased[2].evidence_target = Some(if cfg!(windows) {
            dir.path().join("OUT/Workbooks/c.evidence.json")
        } else {
            dir.path().join("out/workbooks/c.evidence.json")
        });
        let refused = outside_runs(&aliased, &out).unwrap_err().to_string();
        assert!(refused.contains("workbook b: its capture"), "{refused}");
        assert!(
            refused.contains("workbook c: its rendered view"),
            "{refused}"
        );
        assert!(!refused.contains("workbook a"), "{refused}");
    }

    fn options(out: &Path) -> BatchOptions {
        BatchOptions {
            out: out.to_path_buf(),
            jobs: 2,
            force: false,
            rerun_failed: false,
            tool_key: "tool-1".into(),
        }
    }

    /// A fake run: writes a scorecard and exits as `exits` says; `b` panics in its "process".
    fn fake(started: &Mutex<Vec<String>>) -> impl Fn(&Job, &Path) -> Spawned + Sync + '_ {
        move |job, dir| {
            started.lock().unwrap().push(job.id.clone());
            if job.id == "b" {
                return Spawned {
                    exit: Some(101),
                    error: Some("thread 'main' panicked".into()),
                };
            }
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("scorecard.json"), "{}").unwrap();
            Spawned {
                exit: Some(if job.id == "a" { 0 } else { 1 }),
                error: None,
            }
        }
    }

    #[test]
    fn a_batch_survives_a_crash_and_resumes_where_it_stopped() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let out = dir.path().join("out");
        let started = Mutex::new(Vec::new());
        let records = run(&jobs, &options(&out), &fake(&started), &|_| {}).unwrap();
        assert_eq!(
            records
                .iter()
                .map(|r| (r.id.as_str(), r.exit))
                .collect::<Vec<_>>(),
            [("a", Some(0)), ("b", Some(101)), ("c", Some(1))]
        );
        assert_eq!(started.lock().unwrap().len(), 3);

        // Again: the two that finished are not started; the crash is.
        let started = Mutex::new(Vec::new());
        let records = run(&jobs, &options(&out), &fake(&started), &|_| {}).unwrap();
        assert_eq!(*started.lock().unwrap(), ["b"]);
        assert!(records[0].reused && !records[1].reused && records[2].reused);

        // A changed capture changes the key; --rerun-failed starts the failure again.
        std::fs::write(dir.path().join("captures/a.json"), "{\"changed\":1}").unwrap();
        let started = Mutex::new(Vec::new());
        let rerun = BatchOptions {
            rerun_failed: true,
            ..options(&out)
        };
        run(&jobs, &rerun, &fake(&started), &|_| {}).unwrap();
        let mut ids = started.lock().unwrap().clone();
        ids.sort();
        assert_eq!(ids, ["a", "b", "c"]);

        // A new tool starts everything; so does --force.
        let started = Mutex::new(Vec::new());
        let new_tool = BatchOptions {
            tool_key: "tool-2".into(),
            ..options(&out)
        };
        run(&jobs, &new_tool, &fake(&started), &|_| {}).unwrap();
        assert_eq!(started.lock().unwrap().len(), 3);
        let started = Mutex::new(Vec::new());
        let force = BatchOptions {
            force: true,
            ..new_tool
        };
        run(&jobs, &force, &fake(&started), &|_| {}).unwrap();
        assert_eq!(started.lock().unwrap().len(), 3);

        // A summary alone starts nothing and reads every last record, whatever changed.
        let records = recorded(&jobs, &out);
        assert!(records.iter().all(|r| r.reused && !r.key.is_empty()));
        assert_eq!(records[1].exit, Some(101));
        let other = recorded(&jobs, &dir.path().join("elsewhere"));
        assert!(other.iter().all(|r| r.exit.is_none() && !r.finished()));
    }

    #[test]
    fn a_run_that_stops_before_its_scorecard_is_not_given_the_earlier_runs() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let out = dir.path().join("out");
        let started = Mutex::new(Vec::new());
        run(&jobs[..1], &options(&out), &fake(&started), &|_| {}).unwrap();
        let earlier = run_dir(&out, "a").join("scorecard.json");
        std::fs::File::options()
            .write(true)
            .open(&earlier)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        // Then a stopped on an error before its scorecard, exiting 1 like a failure.
        let stops = |_: &Job, _: &Path| Spawned {
            exit: Some(1),
            error: Some("error: the kit's dist was built from other source".into()),
        };
        let force = BatchOptions {
            force: true,
            ..options(&out)
        };
        let records = run(&jobs[..1], &force, &stops, &|_| {}).unwrap();
        assert!(!records[0].finished(), "{records:?}");
        let error = records[0].error.as_deref().unwrap_or_default();
        assert!(
            error.contains("without writing its scorecard (the one in its directory is an earlier")
                && error.ends_with("the kit's dist was built from other source"),
            "{error}"
        );
        assert!(describe(&records[0]).starts_with("stopped before its result: "));
        // Nor reused as a finished failure by the next batch.
        let started = Mutex::new(Vec::new());
        run(&jobs[..1], &options(&out), &fake(&started), &|_| {}).unwrap();
        assert_eq!(*started.lock().unwrap(), ["a"]);
        // A run that failed and wrote its scorecard keeps no error: what it said last is its
        // verdict, which the scorecard holds.
        let fails = |_: &Job, dir: &Path| {
            std::fs::write(dir.join("scorecard.json"), "{}").unwrap();
            Spawned {
                exit: Some(1),
                error: Some("error: the run did not pass: G1".into()),
            }
        };
        let records = run(&jobs[..1], &force, &fails, &|_| {}).unwrap();
        assert!(records[0].finished() && records[0].error.is_none());
    }

    #[test]
    fn a_run_cut_off_with_its_batch_is_started_again_never_reused() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let out = dir.path().join("out");
        let started = Mutex::new(Vec::new());
        run(&jobs[..1], &options(&out), &fake(&started), &|_| {}).unwrap();
        // The next batch's run of `a` is cut off with the batch: its directory has the earlier
        // run's scorecard and record, and the mark of a run that did not finish.
        std::fs::write(
            run_dir(&out, "a").join(crate::UNFINISHED),
            crate::UNFINISHED_TEXT,
        )
        .unwrap();
        let started = Mutex::new(Vec::new());
        let records = run(&jobs[..1], &options(&out), &fake(&started), &|_| {}).unwrap();
        assert_eq!(*started.lock().unwrap(), ["a"]);
        assert!(!records[0].reused);
    }

    #[test]
    fn a_batch_of_some_workbooks_leaves_the_portfolio_of_every_workbook_run() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        let out = dir.path().join("out");
        let started = Mutex::new(Vec::new());
        // Only a and b were ever run in `out`; then b again alone (`--only b`).
        run(&jobs[..2], &options(&out), &fake(&started), &|_| {}).unwrap();
        let only = vec![jobs[1].clone()];
        let records = run(
            &only,
            &BatchOptions {
                force: true,
                ..options(&out)
            },
            &fake(&started),
            &|_| {},
        )
        .unwrap();
        let (all, records) = with_earlier(&jobs, &only, records, &out);
        assert_eq!(
            all.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"],
            "a, run earlier, stays; c, never run here, is not listed"
        );
        let record = |id: &str| records.iter().find(|r| r.id == id).unwrap();
        assert!(record("a").reused && record("a").exit == Some(0));
        assert!(!record("b").reused, "b ran in this batch");
    }

    #[test]
    fn the_job_count_is_bounded() {
        let dir = setup();
        let jobs = load(&manifest(dir.path(), THREE)).unwrap();
        for bad in [0, MAX_JOBS + 1] {
            let options = BatchOptions {
                jobs: bad,
                ..options(dir.path())
            };
            assert!(run(&jobs, &options, &|_, _| unreachable!(), &|_| {}).is_err());
        }
    }
}
