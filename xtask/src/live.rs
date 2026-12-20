//! `cargo xtask corpus run ...`: the data path over every corpus sample, live, and a summary of
//! how many worksheets pass gate G1 with no one in the loop (the Phase 2 metric).
//!
//! Each sample runs `migrate data` on its shared staged copy (`<staging prefix>_<id>`) and never
//! stages: a staged copy that is absent or whose staging key is not the tool's (the extracts,
//! the staging program or its options changed) is never used; the sample is reported as
//! `notStaged` with the one command that restages it, `cargo xtask corpus stage --id <id>`
//! (`corpus stage`, below, is the only command that writes a shared staged copy). The model id is
//! `<model prefix>_<id>`, so a run under its own prefix cannot overwrite another's model tables.
//! A sample never computes its staged copy's statistics either: when they are missing (or an
//! older statistics program's), the worksheets whose rules need them are blocked as
//! `statistics:missing` and the summary names `cargo xtask corpus stats --id <id>` (`corpus
//! stats`, read-only, one job per copy, a pause between jobs and a trivial query to check the
//! shared capacity before each).
//! A sample without a capture is reported as `notEvaluable`, and one with no planned worksheet
//! as `blocked`, each with its worksheets counted from an offline plan; nothing is skipped
//! silently. A capture with failures is not refused: G1 decides per worksheet (a visit through
//! a story point is tolerated when another visit has the data), and each sample's summary
//! counts the capture's failures by reason, how many were tolerated, and the worksheets they
//! leave not evaluable.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use rfm_fabric::{FabricClient, HttpClient, OneLakeClient, PowerBiClient, stage};
use rfm_ir::gates::{CaptureFailures, GateOutcome};
use rfm_ir::oracle::OracleCapture;
use rfm_pipeline::run::{SheetFailure, SheetScore};
use rfm_pipeline::{Clients, MigrateOptions, PipelineError, Scorecard};
use rfm_plan::{NameMap, PlanOptions};
use rfm_testkit::corpus::{self, Entry};
use serde::Serialize;

/// What `corpus run` is asked to do.
#[derive(Debug, clap::Args)]
pub struct RunArgs {
    /// The model id prefix: each sample's model id is `<prefix>_<id>`.
    #[arg(long)]
    model_prefix: String,
    /// The staging id prefix: each sample runs on the shared staged copy `<prefix>_<id>`.
    #[arg(long, default_value = "p2")]
    staging_prefix: String,
    /// Run only this sample; repeat for several. Default: every manifest workbook.
    #[arg(long = "id")]
    ids: Vec<String>,
    /// Where the captures are (`<id>.json`). Default: $RFM_CAPTURE_DIR, then corpus/captures.
    #[arg(long)]
    captures: Option<PathBuf>,
    /// Where to write each sample's artifacts and `summary.json`. Default:
    /// `target/rfm-corpus/<model prefix>`.
    #[arg(long)]
    out: Option<PathBuf>,
    /// The workspace id; default from RFM_FABRIC_WORKSPACE_ID or the dev environment file.
    #[arg(long)]
    workspace: Option<String>,
    /// The lakehouse holding the staged copies.
    #[arg(long, default_value = "rfm_slice_lakehouse")]
    lakehouse: String,
    /// Samples run at the same time. The capacity is shared: keep it small.
    #[arg(long, default_value_t = 1)]
    jobs: usize,
    /// Warm runs per query, after one cold run.
    #[arg(long, default_value_t = 1)]
    warm_runs: usize,
    /// The time limit of one DAX query, in seconds; a query over it fails its worksheet as
    /// `queryTimedOut`.
    #[arg(long, default_value_t = rfm_fabric::dax::DEFAULT_QUERY_LIMIT.as_secs())]
    query_limit: u64,
    /// The time limit of one worksheet's queries together (cold, warm and retries), in seconds.
    #[arg(long, default_value_t = rfm_pipeline::run::DEFAULT_WORKSHEET_LIMIT.as_secs())]
    worksheet_limit: u64,
    /// Which staged columns the model also holds hidden for finishing blocked worksheets:
    /// `none`, `blocked` or `all` (`migrate data --finishing-columns`).
    #[arg(long, default_value = "blocked", value_parser = parse_finishing)]
    finishing_columns: rfm_plan::FinishingColumns,
}

fn parse_finishing(text: &str) -> Result<rfm_plan::FinishingColumns, String> {
    rfm_plan::FinishingColumns::parse(text)
        .ok_or_else(|| "expected one of: none, blocked, all".to_owned())
}

/// What `corpus stage` is asked to do.
#[derive(Debug, clap::Args)]
pub struct StageArgs {
    /// The staging id prefix: each sample is staged as `<prefix>_<id>`.
    #[arg(long, default_value = "p2")]
    staging_prefix: String,
    /// Stage only this sample; repeat for several. Default: every manifest workbook.
    #[arg(long = "id")]
    ids: Vec<String>,
    /// Where to write each sample's staging report. Default: `target/rfm-corpus/stage`.
    #[arg(long)]
    out: Option<PathBuf>,
    /// The workspace id; default from RFM_FABRIC_WORKSPACE_ID or the dev environment file.
    #[arg(long)]
    workspace: Option<String>,
    /// The lakehouse holding the staged copies.
    #[arg(long, default_value = "rfm_slice_lakehouse")]
    lakehouse: String,
    /// Stage even when the staged copy is current.
    #[arg(long)]
    force: bool,
}

/// The one command that restages a sample's shared staged copy.
fn restage_command(staging_prefix: &str, id: &str) -> String {
    if staging_prefix == "p2" {
        format!("cargo xtask corpus stage --id {id}")
    } else {
        format!("cargo xtask corpus stage --id {id} --staging-prefix {staging_prefix}")
    }
}

/// The one command that computes the statistics of a sample's shared staged copy.
fn stats_command(staging_prefix: &str, id: &str) -> String {
    if staging_prefix == "p2" {
        format!("cargo xtask corpus stats --id {id}")
    } else {
        format!("cargo xtask corpus stats --id {id} --staging-prefix {staging_prefix}")
    }
}

/// Stages the selected samples' extracts as their shared staged copies, one at a time, where
/// a copy is absent or its staging key is not the tool's: the only command that writes a
/// shared staged copy. The runs on it never stage.
pub fn stage(args: &StageArgs) -> anyhow::Result<()> {
    let manifest =
        corpus::Manifest::load(&corpus::manifest_path()).context("invalid corpus/manifest.toml")?;
    let entries: Vec<&Entry> = if args.ids.is_empty() {
        manifest.workbooks.iter().collect()
    } else {
        args.ids
            .iter()
            .map(|id| {
                manifest
                    .get(id)
                    .with_context(|| format!("no workbook `{id}` in the corpus manifest"))
            })
            .collect::<anyhow::Result<_>>()?
    };
    let out = args.out.clone().unwrap_or_else(|| {
        rfm_testkit::workspace_root()
            .join("target")
            .join("rfm-corpus")
            .join("stage")
    });
    let workspace_id = rfm_fabric::environment::workspace_id(args.workspace.as_deref())?;
    let http = HttpClient::new(
        rfm_fabric::environment::token_provider().context("cannot use the Azure CLI for tokens")?,
    );
    let clients = Clients {
        fabric: FabricClient::new(http.clone()),
        onelake: OneLakeClient::new(http.clone(), &workspace_id),
        powerbi: PowerBiClient::new(http),
    };
    let mut failed = Vec::new();
    for entry in entries {
        let staging_id = staging_id(&args.staging_prefix, &entry.id);
        stage::validate_staging_id(&staging_id)?;
        let workbook = corpus::workbook_path(&entry.id);
        if !workbook.is_file() {
            eprintln!(
                "{}: the workbook is not fetched (cargo xtask corpus fetch)",
                entry.id
            );
            failed.push(entry.id.as_str());
            continue;
        }
        let mut options = MigrateOptions::new(
            workbook,
            entry.source_page.clone(),
            staging_id.clone(),
            out.join(&entry.id),
            workspace_id.clone(),
            args.lakehouse.clone(),
        )?;
        options.force = args.force;
        let id = entry.id.clone();
        match rfm_pipeline::run::stage_only(&clients, &options, &mut |line| {
            eprintln!("{id}: {line}");
        }) {
            Ok(restaged) => {
                eprintln!(
                    "{}: {staging_id} {} in {:.0} s, G0 {:?}{}",
                    entry.id,
                    restaged.step.status,
                    restaged.step.seconds,
                    restaged.g0,
                    if restaged.step.reason.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", restaged.step.reason)
                    }
                );
                if let Some(step) = &restaged.statistics {
                    eprintln!(
                        "{}: statistics {} in {:.0} s ({})",
                        entry.id, step.status, step.seconds, step.reason
                    );
                }
            }
            Err(error) => {
                eprintln!("{}: {staging_id}: {error}", entry.id);
                failed.push(entry.id.as_str());
            }
        }
    }
    if !failed.is_empty() {
        bail!(
            "{} sample(s) not staged: {}",
            failed.len(),
            failed.join(", ")
        );
    }
    Ok(())
}

/// What `corpus stats` is asked to do.
#[derive(Debug, clap::Args)]
pub struct StatsArgs {
    /// The staging id prefix of the shared staged copies.
    #[arg(long, default_value = "p2")]
    staging_prefix: String,
    /// Only this sample; repeat for several. Default: every manifest workbook.
    #[arg(long = "id")]
    ids: Vec<String>,
    /// Where to write each sample's statistics report. Default: `target/rfm-corpus/stats`.
    #[arg(long)]
    out: Option<PathBuf>,
    /// The workspace id; default from RFM_FABRIC_WORKSPACE_ID or the dev environment file.
    #[arg(long)]
    workspace: Option<String>,
    /// The lakehouse holding the staged copies.
    #[arg(long, default_value = "rfm_slice_lakehouse")]
    lakehouse: String,
    /// Compute them even when they are current.
    #[arg(long)]
    force: bool,
    /// Minutes to wait after a job before the next one: the capacity is shared.
    #[arg(long, default_value_t = 5)]
    gap_minutes: u64,
    /// A semantic model to time a trivial query on before each job; a job waits while the
    /// capacity is busy (the floor above `--busy-ms`, or a 429), and the command stops after
    /// three such waits.
    #[arg(long)]
    probe_model: Option<String>,
    /// The floor above which the capacity counts as busy, in milliseconds.
    #[arg(long, default_value_t = 2850)]
    busy_ms: u64,
    /// Compute nothing: read each copy's staging result and statistics from the lakehouse and
    /// write them to `<out>/<id>/staged-copy.json`, what `run --fixture-only --statistics`
    /// plans on, for copies whose runs predate that file.
    #[arg(long, conflicts_with_all = ["force", "probe_model"])]
    read_only: bool,
}

/// Computes the statistics of the selected samples' shared staged copies, one at a time, where
/// they are not current. It only reads the staged tables and writes each copy's statistics
/// document beside its staging result; it never restages. `corpus run` never computes them,
/// and names this command when they are missing.
pub fn stats(args: &StatsArgs) -> anyhow::Result<()> {
    let manifest =
        corpus::Manifest::load(&corpus::manifest_path()).context("invalid corpus/manifest.toml")?;
    let entries: Vec<&Entry> = if args.ids.is_empty() {
        manifest.workbooks.iter().collect()
    } else {
        args.ids
            .iter()
            .map(|id| {
                manifest
                    .get(id)
                    .with_context(|| format!("no workbook `{id}` in the corpus manifest"))
            })
            .collect::<anyhow::Result<_>>()?
    };
    let out = args.out.clone().unwrap_or_else(|| {
        rfm_testkit::workspace_root()
            .join("target")
            .join("rfm-corpus")
            .join("stats")
    });
    let workspace_id = rfm_fabric::environment::workspace_id(args.workspace.as_deref())?;
    let http = HttpClient::new(
        rfm_fabric::environment::token_provider().context("cannot use the Azure CLI for tokens")?,
    );
    let clients = Clients {
        fabric: FabricClient::new(http.clone()),
        onelake: OneLakeClient::new(http.clone(), &workspace_id),
        powerbi: PowerBiClient::new(http.clone()),
    };
    let probe = match &args.probe_model {
        Some(name) => {
            let model = clients
                .fabric
                .find_item(&workspace_id, "SemanticModel", name)?
                .with_context(|| format!("there is no semantic model `{name}`"))?;
            let timing = PowerBiClient::new(http.with_retry(rfm_fabric::RetryPolicy {
                max_retries: 0,
                ..rfm_fabric::http::RetryPolicy::default()
            }));
            Some(rfm_fabric::dax::ExecuteQueriesTransport::new(
                timing,
                &workspace_id,
                &model.id,
            ))
        }
        None => None,
    };
    let mut failed = Vec::new();
    let mut ran_before = false;
    let mut waits = 0;
    for entry in entries {
        let staging_id = staging_id(&args.staging_prefix, &entry.id);
        stage::validate_staging_id(&staging_id)?;
        let mut options = MigrateOptions::new(
            corpus::workbook_path(&entry.id),
            entry.source_page.clone(),
            staging_id.clone(),
            out.join(&entry.id),
            workspace_id.clone(),
            args.lakehouse.clone(),
        )?;
        options.force = args.force;
        if args.read_only {
            let id = entry.id.clone();
            match rfm_pipeline::run::staged_copy_only(&clients, &options, &mut |line| {
                eprintln!("{id}: {line}");
            }) {
                Ok(copy) => eprintln!(
                    "{}: {staging_id}: staging run {}, statistics {}: {}",
                    entry.id,
                    copy.staging.run_id.as_deref().unwrap_or("?"),
                    if copy.statistics.is_some() {
                        "read"
                    } else {
                        "none"
                    },
                    options.out.join(rfm_pipeline::STAGED_COPY_FILE).display()
                ),
                Err(error) => {
                    eprintln!("{}: {staging_id}: {error}", entry.id);
                    failed.push(entry.id.as_str());
                }
            }
            continue;
        }
        if ran_before {
            eprintln!("{}: waiting {} minutes", entry.id, args.gap_minutes);
            std::thread::sleep(Duration::from_secs(args.gap_minutes * 60));
        }
        if let Some(transport) = &probe {
            // The first request may load the probe's model; the floor is the next one.
            let _ = transport.execute_within(
                &rfm_fabric::dax::DaxQuery::new("EVALUATE ROW(\"x\", 1)"),
                Duration::from_secs(120),
            );
            loop {
                let started = Instant::now();
                let result = transport.execute_within(
                    &rfm_fabric::dax::DaxQuery::new("EVALUATE ROW(\"x\", 1)"),
                    Duration::from_secs(120),
                );
                // A wait for the process's request quota is not the floor.
                let quota_wait = result
                    .as_ref()
                    .map_or(0, |r| u128::from(r.request.quota_wait_ms));
                let ms = started.elapsed().as_millis().saturating_sub(quota_wait);
                let busy = match result {
                    Ok(_) if ms <= u128::from(args.busy_ms) => None,
                    Ok(_) => Some(format!("the floor is {ms} ms")),
                    Err(error) => Some(format!("the floor query failed: {error}")),
                };
                eprintln!("{}: floor {ms} ms", entry.id);
                let Some(reason) = busy else { break };
                waits += 1;
                if waits > 3 {
                    bail!("{reason}: the capacity is busy; stopped after three waits");
                }
                eprintln!(
                    "{}: {reason}: the capacity is busy; waiting 15 minutes",
                    entry.id
                );
                std::thread::sleep(Duration::from_secs(15 * 60));
            }
        }
        let id = entry.id.clone();
        match rfm_pipeline::run::statistics_only(&clients, &options, &mut |line| {
            eprintln!("{id}: {line}");
        }) {
            Ok(counted) => {
                ran_before = counted.step.status == "ran";
                eprintln!(
                    "{}: {staging_id} statistics {} in {:.0} s ({})",
                    entry.id, counted.step.status, counted.step.seconds, counted.step.reason
                );
            }
            Err(error) => {
                ran_before = true;
                eprintln!("{}: {staging_id}: {error}", entry.id);
                failed.push(entry.id.as_str());
            }
        }
    }
    if !failed.is_empty() {
        bail!(
            "{} sample(s) without statistics: {}",
            failed.len(),
            failed.join(", ")
        );
    }
    Ok(())
}

/// How a sample ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum SampleStatus {
    /// The data path completed and its worksheets were gated.
    Gated,
    /// Every worksheet is blocked, so there is nothing to build or gate.
    Blocked,
    /// There is no capture, so nothing can be gated.
    NotEvaluable,
    /// The shared staged copy is absent or not current; the run does not stage.
    NotStaged,
    /// A step every worksheet depends on failed.
    Error,
}

/// One worksheet's outcome in the summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum SheetOutcome {
    Pass,
    Fail,
    /// Planned, but G1 could not be evaluated (or the sample could not be gated).
    NotEvaluable,
    /// Planned, but its query failed or the sample's run stopped before querying.
    Error,
    /// Not planned: blocked by unsupported constructs.
    Blocked,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SheetLine {
    name: String,
    outcome: SheetOutcome,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    classes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    blockers: Vec<String>,
    /// The time limit the query was given, in seconds, when it did not answer within it.
    #[serde(skip_serializing_if = "Option::is_none")]
    timed_out_after: Option<f64>,
    /// The runtime guards its query carries: each a state in which it can refuse.
    #[serde(skip_serializing_if = "is_zero")]
    guards: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Worksheet counts, per sample and in total.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    visible: usize,
    planned: usize,
    passing: usize,
    failing: usize,
    /// Failing worksheets per G1 failure class (a worksheet can have several).
    failing_by_class: BTreeMap<String, usize>,
    not_evaluable: usize,
    errors: usize,
    /// Planned worksheets whose query carries runtime guards, known before anything runs.
    guarded: usize,
    /// Fused queries with a chosen member, and those that do not give every member its own rows
    /// or lose a member's G1 (`docs/spikes/fusion.md`).
    fused: usize,
    fused_failing: usize,
}

impl Counts {
    fn of(sheets: &[SheetLine]) -> Self {
        let mut counts = Self {
            visible: sheets.len(),
            ..Self::default()
        };
        for sheet in sheets {
            if sheet.outcome != SheetOutcome::Blocked {
                counts.planned += 1;
            }
            if sheet.guards > 0 {
                counts.guarded += 1;
            }
            match sheet.outcome {
                SheetOutcome::Pass => counts.passing += 1,
                SheetOutcome::Fail => {
                    counts.failing += 1;
                    for class in &sheet.classes {
                        *counts.failing_by_class.entry(class.clone()).or_default() += 1;
                    }
                }
                SheetOutcome::NotEvaluable => counts.not_evaluable += 1,
                SheetOutcome::Error => counts.errors += 1,
                SheetOutcome::Blocked => {}
            }
        }
        counts
    }

    fn add(&mut self, other: &Self) {
        self.visible += other.visible;
        self.planned += other.planned;
        self.passing += other.passing;
        self.failing += other.failing;
        for (class, n) in &other.failing_by_class {
            *self.failing_by_class.entry(class.clone()).or_default() += n;
        }
        self.not_evaluable += other.not_evaluable;
        self.errors += other.errors;
        self.guarded += other.guarded;
        self.fused += other.fused;
        self.fused_failing += other.fused_failing;
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SampleSummary {
    id: String,
    status: SampleStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    staging_id: String,
    model_id: String,
    #[serde(flatten)]
    counts: Counts,
    /// Wall-clock seconds for the sample.
    seconds: f64,
    /// Seconds per step, and whether it ran or was skipped, when the run completed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    steps: BTreeMap<String, String>,
    /// The failures the capture records in the default scenario and what G1 makes of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_failures: Option<CaptureFailures>,
    /// Whether the capacity throttled the sample's queries (the scorecard's record), when any
    /// ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    throttling: Option<rfm_pipeline::run::Throttling>,
    /// Why the staged copy's statistics are missing and the command that computes them, when
    /// they are: the worksheets whose rules need them are blocked as `statistics:missing`.
    #[serde(skip_serializing_if = "Option::is_none")]
    statistics_missing: Option<String>,
    worksheets: Vec<SheetLine>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    model_prefix: String,
    staging_prefix: String,
    /// The time limit of one query, in seconds.
    query_limit_seconds: u64,
    /// The time limit of one worksheet's queries together, in seconds.
    worksheet_limit_seconds: u64,
    samples: Vec<SampleSummary>,
    totals: Counts,
    seconds: f64,
}

/// Runs the data path over the selected samples and writes the summary.
pub fn run(args: &RunArgs) -> anyhow::Result<()> {
    let manifest =
        corpus::Manifest::load(&corpus::manifest_path()).context("invalid corpus/manifest.toml")?;
    let entries: Vec<&Entry> = if args.ids.is_empty() {
        manifest.workbooks.iter().collect()
    } else {
        args.ids
            .iter()
            .map(|id| {
                manifest
                    .get(id)
                    .with_context(|| format!("no workbook `{id}` in the corpus manifest"))
            })
            .collect::<anyhow::Result<_>>()?
    };
    for entry in &entries {
        stage::validate_staging_id(&staging_id(&args.staging_prefix, &entry.id))?;
        stage::validate_model_id(&model_id(&args.model_prefix, &entry.id))?;
    }
    // G1 here is judged against the samples' captures: only the pinned ones, as in the tests.
    let lock = corpus::capture_lock();
    let unpinned: Vec<String> = entries
        .iter()
        .filter_map(|entry| {
            let path = capture_path(args.captures.as_deref(), &entry.id)?;
            corpus::check_pin(&lock, &entry.id, rfm_ir::pins::PinKind::Capture, &path).err()
        })
        .collect();
    if !unpinned.is_empty() {
        let overridden = corpus::capture_overridden();
        if !overridden {
            bail!(
                "{}\nPlace the pinned captures there, or set {}=1 to run on these anyway (a \
                 comparison that is not the project's)",
                unpinned.join("\n"),
                corpus::CAPTURE_OVERRIDE_ENV
            );
        }
        for problem in &unpinned {
            eprintln!(
                "CAPTURE NOT PINNED ({}): {problem}",
                corpus::CAPTURE_OVERRIDE_ENV
            );
        }
    }
    let out = args.out.clone().unwrap_or_else(|| {
        rfm_testkit::workspace_root()
            .join("target")
            .join("rfm-corpus")
            .join(&args.model_prefix)
    });
    std::fs::create_dir_all(&out).with_context(|| format!("cannot create {}", out.display()))?;
    let workspace_id = rfm_fabric::environment::workspace_id(args.workspace.as_deref())?;
    let http = HttpClient::new(
        rfm_fabric::environment::token_provider().context("cannot use the Azure CLI for tokens")?,
    );
    let clients = Clients {
        fabric: FabricClient::new(http.clone()),
        onelake: OneLakeClient::new(http.clone(), &workspace_id),
        powerbi: PowerBiClient::new(http),
    };

    let started = Instant::now();
    let queue = Mutex::new(entries.iter().copied().enumerate().collect::<VecDeque<_>>());
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..args.jobs.max(1) {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().map(|mut q| q.pop_front()).ok().flatten();
                    let Some((index, entry)) = next else { break };
                    let summary = run_sample(args, &clients, &workspace_id, &out, entry);
                    eprintln!(
                        "{}: {} ({} of {} worksheets pass G1) in {:.0} s{}",
                        entry.id,
                        status_name(summary.status),
                        summary.counts.passing,
                        summary.counts.visible,
                        summary.seconds,
                        summary
                            .reason
                            .as_deref()
                            .map(|r| format!(": {}", short(r)))
                            .unwrap_or_default()
                    );
                    for warning in summary.throttling.iter().flat_map(|t| &t.warnings) {
                        eprintln!("{}: warning: {warning}", entry.id);
                    }
                    for reason in summary.throttling.iter().flat_map(|t| &t.reasons) {
                        eprintln!("{}: refused because: {}", entry.id, short(reason));
                    }
                    if let Some(missing) = &summary.statistics_missing {
                        eprintln!("{}: warning: {missing}", entry.id);
                    }
                    if let Ok(mut done) = done.lock() {
                        done.push((index, summary));
                    }
                }
            });
        }
    });
    let mut samples = done.into_inner().unwrap_or_default();
    samples.sort_by_key(|(index, _)| *index);
    let samples: Vec<SampleSummary> = samples.into_iter().map(|(_, s)| s).collect();
    if samples.len() != entries.len() {
        bail!("a sample's worker stopped without a result");
    }
    let mut totals = Counts::default();
    for sample in &samples {
        totals.add(&sample.counts);
    }
    let summary = Summary {
        model_prefix: args.model_prefix.clone(),
        staging_prefix: args.staging_prefix.clone(),
        query_limit_seconds: args.query_limit,
        worksheet_limit_seconds: args.worksheet_limit,
        samples,
        totals,
        seconds: round(started.elapsed().as_secs_f64()),
    };
    let path = out.join("summary.json");
    let mut json = serde_json::to_vec_pretty(&summary)?;
    json.push(b'\n');
    std::fs::write(&path, json).with_context(|| format!("cannot write {}", path.display()))?;
    print!("{}", table(&summary));
    let throttled: Vec<&str> = summary
        .samples
        .iter()
        .filter(|s| s.throttling.as_ref().is_some_and(|t| t.throttled()))
        .map(|s| s.id.as_str())
        .collect();
    if !throttled.is_empty() {
        println!(
            "throttled: {} (their query times include the capacity's delays; see each sample's \
             `throttling`)",
            throttled.join(", ")
        );
    }
    let missing: Vec<&str> = summary
        .samples
        .iter()
        .filter(|s| s.statistics_missing.is_some())
        .map(|s| s.id.as_str())
        .collect();
    if !missing.is_empty() {
        println!(
            "statistics missing: {} (worksheets whose rules need them are blocked as \
             statistics:missing; compute them with `cargo xtask corpus stats{}`)",
            missing.join(", "),
            missing
                .iter()
                .map(|id| format!(" --id {id}"))
                .collect::<String>()
        );
    }
    println!("wrote {}", path.display());
    let errors: Vec<&str> = summary
        .samples
        .iter()
        .filter(|s| matches!(s.status, SampleStatus::Error | SampleStatus::NotStaged))
        .map(|s| s.id.as_str())
        .collect();
    if !errors.is_empty() {
        bail!(
            "{} sample(s) did not run to the end (error or not staged): {}",
            errors.len(),
            errors.join(", ")
        );
    }
    Ok(())
}

fn staging_id(prefix: &str, id: &str) -> String {
    format!("{prefix}_{id}")
}

fn model_id(prefix: &str, id: &str) -> String {
    format!("{prefix}_{id}")
}

fn capture_path(given: Option<&Path>, id: &str) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = match given {
        Some(dir) => vec![dir.to_path_buf()],
        None => std::env::var_os(corpus::CAPTURE_DIR_ENV)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .into_iter()
            .chain([corpus::captures_dir()])
            .collect(),
    };
    dirs.into_iter()
        .map(|dir| dir.join(format!("{id}.json")))
        .find(|path| path.is_file())
}

fn run_sample(
    args: &RunArgs,
    clients: &Clients,
    workspace_id: &str,
    out: &Path,
    entry: &Entry,
) -> SampleSummary {
    let started = Instant::now();
    let staging_id = staging_id(&args.staging_prefix, &entry.id);
    let model_id = model_id(&args.model_prefix, &entry.id);
    let mut summary = SampleSummary {
        id: entry.id.clone(),
        status: SampleStatus::Error,
        reason: None,
        staging_id: staging_id.clone(),
        model_id: model_id.clone(),
        counts: Counts::default(),
        seconds: 0.0,
        steps: BTreeMap::new(),
        capture_failures: None,
        throttling: None,
        statistics_missing: None,
        worksheets: Vec::new(),
    };
    let workbook = corpus::workbook_path(&entry.id);
    let capture = capture_path(args.captures.as_deref(), &entry.id);
    summary.capture_failures = capture.as_deref().and_then(capture_failures);
    let outcome = if workbook.is_file() {
        match capture {
            Some(capture) => migrate(
                args,
                clients,
                workspace_id,
                out,
                entry,
                &workbook,
                capture,
                &staging_id,
                &model_id,
            ),
            None => Outcome::Stopped(SampleStatus::NotEvaluable, "no capture".to_owned()),
        }
    } else {
        Outcome::Stopped(
            SampleStatus::Error,
            "the workbook is not fetched (cargo xtask corpus fetch)".to_owned(),
        )
    };
    let mut fused = (0, 0);
    match outcome {
        Outcome::Scored(scorecard) => {
            summary.status = SampleStatus::Gated;
            fused = scorecard.scenarios.first().map_or((0, 0), |s| {
                (
                    s.fused.len(),
                    s.fused.iter().filter(|f| !f.passed()).count(),
                )
            });
            summary.worksheets = scorecard
                .scenarios
                .first()
                .map(|s| s.worksheets.iter().map(sheet_line).collect())
                .unwrap_or_default();
            summary.steps = scorecard
                .steps
                .iter()
                .map(|(name, step)| {
                    (
                        name.clone(),
                        format!("{} {:.1} s", step.status, step.seconds),
                    )
                })
                .collect();
            summary.throttling = scorecard.throttling.clone();
            summary.statistics_missing = scorecard
                .steps
                .get("statistics")
                .filter(|step| step.status == "missing")
                .map(|step| format!("the staged copy's statistics: {}", step.reason));
        }
        Outcome::Stopped(status, reason) => {
            summary.status = status;
            let sheet_outcome = if status == SampleStatus::Error {
                SheetOutcome::Error
            } else {
                SheetOutcome::NotEvaluable
            };
            summary.worksheets = match offline(&workbook) {
                Ok(sheets) => sheets
                    .into_iter()
                    .map(|(name, blockers, guards)| SheetLine {
                        name,
                        outcome: if blockers.is_empty() {
                            sheet_outcome
                        } else {
                            SheetOutcome::Blocked
                        },
                        classes: Vec::new(),
                        blockers,
                        timed_out_after: None,
                        guards,
                        error: None,
                    })
                    .collect(),
                Err(error) => {
                    summary.reason = Some(format!("{reason}; and cannot plan offline: {error:#}"));
                    Vec::new()
                }
            };
            // Staging comes before planning, so a sample with nothing to plan stops at a
            // missing staged copy; it is blocked, and the metric is not missing anything.
            let nothing_planned = !summary.worksheets.is_empty()
                && summary
                    .worksheets
                    .iter()
                    .all(|w| w.outcome == SheetOutcome::Blocked);
            if status == SampleStatus::NotStaged && nothing_planned {
                summary.status = SampleStatus::Blocked;
                summary.reason = Some(format!("no worksheet is planned (and {reason})"));
            }
            summary.reason.get_or_insert(reason);
        }
    }
    summary.counts = Counts::of(&summary.worksheets);
    (summary.counts.fused, summary.counts.fused_failing) = fused;
    summary.seconds = round(started.elapsed().as_secs_f64());
    summary
}

enum Outcome {
    Scored(Box<Scorecard>),
    Stopped(SampleStatus, String),
}

#[allow(
    clippy::too_many_arguments,
    reason = "one call site; the arguments are distinct"
)]
fn migrate(
    args: &RunArgs,
    clients: &Clients,
    workspace_id: &str,
    out: &Path,
    entry: &Entry,
    workbook: &Path,
    capture: PathBuf,
    staging_id: &str,
    model_id: &str,
) -> Outcome {
    let options = (|| -> anyhow::Result<MigrateOptions> {
        let mut options = MigrateOptions::new(
            workbook.to_path_buf(),
            entry.source_page.clone(),
            staging_id.to_owned(),
            out.join(&entry.id),
            workspace_id.to_owned(),
            args.lakehouse.clone(),
        )?;
        options.set_model_id(model_id)?;
        options.capture = Some(capture);
        options.warm_runs = args.warm_runs;
        options.query_limit = Duration::from_secs(args.query_limit);
        options.worksheet_limit = Duration::from_secs(args.worksheet_limit);
        options.finishing = args.finishing_columns;
        options.allow_staging = false;
        options.allow_statistics = false;
        options.statistics_command = stats_command(&args.staging_prefix, &entry.id);
        Ok(options)
    })();
    let options = match options {
        Ok(options) => options,
        Err(error) => return Outcome::Stopped(SampleStatus::Error, format!("{error:#}")),
    };
    let id = entry.id.clone();
    match rfm_pipeline::migrate_data(clients, &options, &mut |line| eprintln!("{id}: {line}")) {
        Ok(migrated) => Outcome::Scored(Box::new(migrated.scorecard)),
        Err(error) => {
            let (status, message) = match *error.error {
                PipelineError::NotStaged { .. } => (
                    SampleStatus::NotStaged,
                    format!(
                        "{error}; this run does not use it: restage it with `{}`",
                        restage_command(&args.staging_prefix, &entry.id)
                    ),
                ),
                PipelineError::NothingPlanned => (SampleStatus::Blocked, error.to_string()),
                _ => (SampleStatus::Error, error.to_string()),
            };
            Outcome::Stopped(status, message)
        }
    }
}

/// Each visible worksheet and the constructs that block it, planned offline.
/// Per worksheet, its name, what blocks it and how many runtime guards its query carries.
fn offline(workbook: &Path) -> anyhow::Result<Vec<(String, Vec<String>, usize)>> {
    let loaded = rfm_pipeline::load(workbook)?;
    let names = NameMap::synthetic(&loaded.workbook);
    let planning = rfm_plan::plan(&loaded.resolution.model, &names, &PlanOptions::default());
    let report = rfm_pipeline::plan_report(&loaded.file_name, &planning.plan);
    Ok(report
        .worksheets
        .into_iter()
        .map(|w| {
            let blockers = if w.planned {
                Vec::new()
            } else {
                constructs(w.blockers.iter().map(|b| b.construct.as_str()))
            };
            (w.name, blockers, w.guards.len())
        })
        .collect())
}

/// The capture's failures in the default scenario, as G1 judges them. A capture that cannot be
/// read here is left to the run, which reports it.
fn capture_failures(path: &Path) -> Option<CaptureFailures> {
    let text = std::fs::read_to_string(path).ok()?;
    let capture: OracleCapture = serde_json::from_str(&text).ok()?;
    rfm_validate::gates::g1::capture_failures(&capture, rfm_pipeline::run::DEFAULT_SCENARIO)
}

fn constructs<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut names: Vec<String> = names.map(str::to_owned).collect();
    names.sort();
    names.dedup();
    names
}

fn sheet_line(sheet: &SheetScore) -> SheetLine {
    let outcome = if !sheet.planned {
        SheetOutcome::Blocked
    } else {
        match sheet.g1 {
            Some(GateOutcome::Pass) => SheetOutcome::Pass,
            Some(GateOutcome::Fail) => SheetOutcome::Fail,
            Some(GateOutcome::NotEvaluable) => SheetOutcome::NotEvaluable,
            None => SheetOutcome::Error,
        }
    };
    let failure = sheet.failure.as_ref();
    SheetLine {
        name: sheet.name.clone(),
        outcome,
        classes: failure
            .map(|f| f.class().to_owned())
            .into_iter()
            .chain(
                sheet
                    .classes
                    .iter()
                    .filter_map(|c| serde_json::to_value(c).ok())
                    .filter_map(|v| v.as_str().map(str::to_owned)),
            )
            .collect(),
        blockers: constructs(sheet.blockers.iter().map(|b| b.construct.as_str())),
        timed_out_after: failure.and_then(|f| match f {
            SheetFailure::QueryTimedOut { limit_seconds, .. } => Some(*limit_seconds),
            _ => None,
        }),
        guards: sheet.guards.len(),
        error: sheet.error.clone(),
    }
}

const fn status_name(status: SampleStatus) -> &'static str {
    match status {
        SampleStatus::Gated => "gated",
        SampleStatus::Blocked => "blocked",
        SampleStatus::NotEvaluable => "not evaluable",
        SampleStatus::NotStaged => "not staged",
        SampleStatus::Error => "error",
    }
}

/// A reason cut to one readable line; summary.json keeps it whole.
fn short(reason: &str) -> String {
    const MAX: usize = 160;
    match reason.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}...", &reason[..end]),
        None => reason.to_owned(),
    }
}

fn round(seconds: f64) -> f64 {
    (seconds * 10.0).round() / 10.0
}

fn table(summary: &Summary) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "time limits: {} s per query, {} s per worksheet",
        summary.query_limit_seconds, summary.worksheet_limit_seconds
    );
    let _ = writeln!(
        text,
        "{:10} {:14} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8}",
        "sample", "status", "visible", "planned", "pass", "fail", "n/e", "error", "seconds"
    );
    let row = |text: &mut String, name: &str, status: &str, c: &Counts, seconds: f64| {
        let _ = writeln!(
            text,
            "{:10} {:14} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8.0}",
            name,
            status,
            c.visible,
            c.planned,
            c.passing,
            c.failing,
            c.not_evaluable,
            c.errors,
            seconds
        );
    };
    for sample in &summary.samples {
        row(
            &mut text,
            &sample.id,
            status_name(sample.status),
            &sample.counts,
            sample.seconds,
        );
    }
    row(&mut text, "total", "", &summary.totals, summary.seconds);
    for sample in &summary.samples {
        if let Some(reason) = &sample.reason {
            let _ = writeln!(text, "{}: {}", sample.id, short(reason));
        }
        if let Some(failures) = &sample.capture_failures {
            let reasons: Vec<String> = failures
                .reasons
                .iter()
                .map(|(reason, n)| {
                    format!(
                        "{} {} ({} tolerated)",
                        reason.as_str(),
                        n.failures,
                        n.tolerated
                    )
                })
                .collect();
            let _ = writeln!(
                text,
                "{}: capture failures: {}; worksheets left not evaluable: {}",
                sample.id,
                reasons.join(", "),
                failures.not_evaluable.len()
            );
        }
        if !sample.counts.failing_by_class.is_empty() {
            let classes: Vec<String> = sample
                .counts
                .failing_by_class
                .iter()
                .map(|(class, n)| format!("{class} {n}"))
                .collect();
            let _ = writeln!(
                text,
                "{}: failing by class: {}",
                sample.id,
                classes.join(", ")
            );
        }
        if sample.counts.guarded > 0 {
            let _ = writeln!(
                text,
                "{}: planned with runtime guards: {}",
                sample.id, sample.counts.guarded
            );
        }
        if sample.counts.fused > 0 {
            let _ = writeln!(
                text,
                "{}: fused queries: {}, failing: {}",
                sample.id, sample.counts.fused, sample.counts.fused_failing
            );
        }
        for sheet in &sample.worksheets {
            if let Some(limit) = sheet.timed_out_after {
                let _ = writeln!(
                    text,
                    "{}: {}: queryTimedOut, no answer within {limit} s",
                    sample.id, sheet.name
                );
            }
            if sheet.classes.iter().any(|c| c == "refused") {
                let _ = writeln!(
                    text,
                    "{}: {}: {}",
                    sample.id,
                    sheet.name,
                    sheet.error.as_deref().unwrap_or("refused")
                );
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(outcome: SheetOutcome, classes: &[&str]) -> SheetLine {
        SheetLine {
            name: "s".to_owned(),
            outcome,
            classes: classes.iter().map(|c| (*c).to_owned()).collect(),
            blockers: Vec::new(),
            timed_out_after: None,
            guards: 0,
            error: None,
        }
    }

    #[test]
    fn a_query_that_timed_out_is_a_failure_with_its_class_and_limit() {
        let mut timed_out = line(SheetOutcome::Fail, &["queryTimedOut"]);
        timed_out.timed_out_after = Some(120.0);
        let sheets = vec![line(SheetOutcome::Pass, &[]), timed_out];
        let counts = Counts::of(&sheets);
        assert_eq!((counts.failing, counts.not_evaluable), (1, 0));
        assert_eq!(counts.failing_by_class["queryTimedOut"], 1);
        let summary = Summary {
            model_prefix: "pm".to_owned(),
            staging_prefix: "p2".to_owned(),
            query_limit_seconds: 120,
            worksheet_limit_seconds: 300,
            samples: vec![SampleSummary {
                id: "x".to_owned(),
                status: SampleStatus::Gated,
                reason: None,
                staging_id: "p2_x".to_owned(),
                model_id: "pm_x".to_owned(),
                counts: counts.clone(),
                seconds: 1.0,
                steps: BTreeMap::new(),
                capture_failures: None,
                throttling: None,
                statistics_missing: None,
                worksheets: sheets,
            }],
            totals: counts,
            seconds: 1.0,
        };
        let text = table(&summary);
        assert!(
            text.contains("time limits: 120 s per query, 300 s per worksheet"),
            "{text}"
        );
        assert!(
            text.contains("x: failing by class: queryTimedOut 1"),
            "{text}"
        );
        assert!(
            text.contains("x: s: queryTimedOut, no answer within 120 s"),
            "{text}"
        );
        assert!(!text.contains("fused queries"), "{text}");
        let mut refused = line(SheetOutcome::Fail, &["refused"]);
        refused.guards = 1;
        refused.error = Some("refused: the query's full-range guard raised \"m\"".to_owned());
        let counts = Counts::of(&[refused.clone()]);
        assert_eq!((counts.failing, counts.guarded), (1, 1));
        assert_eq!(counts.failing_by_class["refused"], 1);
        let mut with_refusal = summary.clone();
        with_refusal.samples[0].counts = counts;
        with_refusal.samples[0].worksheets = vec![refused];
        let text = table(&with_refusal);
        assert!(text.contains("x: planned with runtime guards: 1"), "{text}");
        assert!(
            text.contains("x: s: refused: the query's full-range guard raised \"m\""),
            "{text}"
        );
        let mut fused = summary;
        fused.samples[0].counts.fused = 3;
        fused.samples[0].counts.fused_failing = 1;
        let text = table(&fused);
        assert!(text.contains("x: fused queries: 3, failing: 1"), "{text}");
    }

    #[test]
    fn counts_split_worksheets_by_outcome_and_failures_by_class() {
        let sheets = [
            line(SheetOutcome::Pass, &[]),
            line(SheetOutcome::Fail, &["rowCount", "measureValues"]),
            line(SheetOutcome::Fail, &["measureValues"]),
            line(SheetOutcome::NotEvaluable, &[]),
            line(SheetOutcome::Error, &[]),
            line(SheetOutcome::Blocked, &[]),
        ];
        let counts = Counts::of(&sheets);
        assert_eq!(counts.visible, 6);
        assert_eq!(counts.planned, 5);
        assert_eq!(
            (
                counts.passing,
                counts.failing,
                counts.not_evaluable,
                counts.errors
            ),
            (1, 2, 1, 1)
        );
        assert_eq!(counts.failing_by_class["measureValues"], 2);
        assert_eq!(counts.failing_by_class["rowCount"], 1);
        let mut total = counts.clone();
        total.add(&counts);
        assert_eq!(total.visible, 12);
        assert_eq!(total.failing_by_class["measureValues"], 4);
    }

    #[test]
    fn ids_combine_the_prefix_and_the_sample() {
        assert_eq!(staging_id("p2", "lod"), "p2_lod");
        assert_eq!(model_id("pm_r1", "drill"), "pm_r1_drill");
    }
}
