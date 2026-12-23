//! The live data path (`migrate data`): capture, stage, plan, derive, deploy, query, gate.
//!
//! Every step writes its artifacts to the output directory. Whether staging, the derive step and
//! the model are current is decided from content hashes recorded with their products in Fabric,
//! not from the output directory: a run into a new directory, or on
//! another machine, skips what the lakehouse and the model already hold. The oracle capture is
//! reused from the output directory when its view URL matches, or given with
//! [`MigrateOptions::capture`]. `force` runs every step.
//!
//! Two ids name what a run writes:
//!
//! - The **staging id** names a copy of the workbook's extracts: the staged tables
//!   `<staging id>_…`, the staging notebook and `Files/rfm/staging/<staging id>/`. Runs on the
//!   same extracts can share it, and do not restage it while it is current.
//! - The **model id** (by default the staging id) names what is built on that copy: the model
//!   tables, the derive notebook, `Files/rfm/models/<model id>/` and the semantic model. Two
//!   runs that change different constructs of one sample use one staging id and two model ids,
//!   and cannot overwrite each other's model tables: a model id whose tables were derived from
//!   another staging id is refused unless forced.
//!
//! A run plans every visible worksheet in every chosen scenario, derives and deploys the union
//! of the scenarios' physical designs once, and queries and gates the chosen worksheets (by
//! default all) in each scenario. With [`MigrateOptions::templates`], a scenario's query is not
//! its own plan's: it is the worksheet's query module, planned once in the saved state, rendered
//! with the scenario's parameter values and filter inputs' states (`docs/interaction.md`).
//!
//! The statistics of the staged copy that the planner's rules need (see
//! [`rfm_fabric::statistics`]) are computed by their own program after staging, kept beside the
//! staging result and current while they are this program's and of the current staging run. A
//! run that may not compute them ([`MigrateOptions::allow_statistics`]) plans without what is
//! missing: a rule that needs a missing statistic blocks as `statistics:missing`, naming
//! [`MigrateOptions::statistics_command`].
//!
//! A Direct Lake refresh of newly written model tables can fail for minutes before the tables
//! become readable; the model step retries it on exactly that error, within a bound, and records
//! the wait as the step `tables readable` (see `readiness`).

pub mod source;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rfm_fabric::capacity::CapacityWait;
use rfm_fabric::dax::DaxValue;
use rfm_fabric::dax::ExecuteQueriesTransport;
use rfm_fabric::g0::StagingResult;
use rfm_fabric::livy::{SessionPolicy, SparkSession};
use rfm_fabric::marker::{Orphan, OrphanOutcome, settle_orphans};
use rfm_fabric::model::{self, DEFAULT_CULTURE, SEMANTIC_MODEL};
use rfm_fabric::notebook::{DeriveTableSpec, KeyExpressions, RelationshipKeys, SeedTable};
use rfm_fabric::stage::{self, DeriveOptions, DeriveResult, StageOptions};
use rfm_fabric::statistics::{self as statistics, Statistics, StatisticsOptions};
use rfm_fabric::{FabricClient, OneLakeClient, PowerBiClient, Redactor, TableLayout};
use rfm_ir::NodeId;
use rfm_ir::gates::{
    CaptureFailures, G1Class, G1Report, GateOutcome, NotEvaluable, NotEvaluableReason,
    WorkspaceItems,
};
use rfm_ir::oracle::{EvidenceCapture, OracleCapture, TooltipSample};
use rfm_ir::plan::{
    DataPlan, FusedMember, FusedQuery, GuardKind, PhysicalDesign, QueryPlan, RuntimeGuard,
    TotalKind, TotalPlan, WorksheetPlan,
};
use rfm_model::DirectLakeSource;
use rfm_plan::{
    Clock, Deviation, Experiments, FinishingColumns, GroupingLimits, NameMap, PlanOptions, Zone,
};
use rfm_validate::gates::g1;
use rfm_validate::gates::g1::geo::GeoReport;
use rfm_validate::oracle::{CaptureOptions, CaptureRequest};
use serde::{Deserialize, Serialize};

use crate::domains::{self, DomainScore};
use crate::freshness::{self, Decision, MARKER_VERSION, ModelAction, ModelMarker};
use crate::fusion::{self, FusedMemberScore, FusedScore};
use crate::offline::{
    BlockerLine, Loaded, counted_relationships, load, plan_report, staged_tables, with_key_counts,
    with_statistics,
};
use crate::output::{MigrateError, Migrated, ScenarioData, artifact};
use crate::readiness::{self, RefreshFailure};
use crate::reuse::{self, QUERY_RECORD_VERSION, QueryRecord};
use crate::staged_copy::{STAGED_COPY_FILE, StagedCopy};
use crate::totals::{self, TotalGate};
use crate::{PipelineError, candidate, designs, spec};

pub mod opening;
mod requests;
pub use requests::{
    IN_FLIGHT, RequestScore, RequestSheetScore, RequestTimings, StatementScore, StatementState,
};

/// The step of a failed model refresh in [`PipelineError::Fabric`].
const REFRESH_STEP: &str = "refresh the semantic model";
/// The scorecard step that times the wait for Direct Lake to read the tables.
const READABLE_STEP: &str = "tables readable";
/// The scorecard step for the wait for capacity before the staging job ran.
const STAGE_CAPACITY_STEP: &str = "stage capacity";
/// The scorecard step for the wait for capacity before the bind job ran.
const BIND_CAPACITY_STEP: &str = "bind capacity";
/// The scorecard step for the wait for capacity before the derive job ran.
const DERIVE_CAPACITY_STEP: &str = "derive capacity";
/// The scorecard step of the statistics of the staged copy.
const STATISTICS_STEP: &str = "statistics";
/// Opens (creating it and its directory if need be) and exclusively locks a lane's lock file,
/// waiting for whoever holds it; the lock is released when the file is dropped. Returns the file
/// and the seconds waited.
fn hold_lane(path: &Path) -> Result<(std::fs::File, f64), PipelineError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(PipelineError::io("create", parent))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(PipelineError::io("create", path))?;
    let started = Instant::now();
    file.lock().map_err(PipelineError::io("lock", path))?;
    Ok((file, started.elapsed().as_secs_f64()))
}

fn orphan_report(orphans: &[Orphan], current_pid: u32) -> (Vec<String>, Option<String>) {
    let mut outcomes = Vec::with_capacity(orphans.len());
    let lines = orphans
        .iter()
        .map(|orphan| {
            let outcome = orphan.outcome.to_string();
            outcomes.push(match &orphan.outcome {
                OrphanOutcome::MayBeRunning { .. } => "may be running".to_owned(),
                OrphanOutcome::NotChecked { .. } => "not checked".to_owned(),
                _ => outcome.clone(),
            });
            let run = if orphan.pid == Some(current_pid) {
                "this run's"
            } else {
                "an earlier run's"
            };
            let what = orphan.what.as_deref().unwrap_or("unknown");
            let pid = orphan
                .pid
                .map_or_else(|| "unknown".to_owned(), |pid| pid.to_string());
            format!(
                "warning: {run} {} {} ({what}, process {pid}): {outcome}",
                orphan.kind, orphan.id
            )
        })
        .collect();
    (lines, (!outcomes.is_empty()).then(|| outcomes.join("; ")))
}

/// The scorecard step for the wait for capacity before the statistics job ran.
const STATISTICS_CAPACITY_STEP: &str = "statistics capacity";
/// The step that records how long a Spark job waited for another run's (see
/// [`MigrateOptions::spark_lane`]), named after the job.
const SPARK_LANE_STEP: &str = "spark lane";
/// The scorecard step for checking Spark work left by earlier runs.
const ORPHAN_STEP: &str = "orphaned spark job";
/// The run's Spark session ([`MigrateOptions::spark_session`]): its start, and how many programs
/// ran in it.
const SPARK_SESSION_STEP: &str = "spark session";
/// The wait for capacity before the Spark session was accepted.
const SPARK_SESSION_CAPACITY_STEP: &str = "spark session capacity";

/// What a run names when statistics are missing and it may not compute them, unless the caller
/// names another command.
pub const DEFAULT_STATISTICS_COMMAND: &str =
    "rayfin-migrate migrate data with the same staging id and without --no-stage";

/// The scenario worksheets are gated against unless another is chosen.
pub const DEFAULT_SCENARIO: &str = "default";

/// The time limit of one worksheet's evaluation when none is chosen. The slowest worksheet of
/// the samples has taken 15 s cold and 2.6 s per warm run, under 30 s for a cold run and five
/// warm ones; 300 s is ten times that, and room for one query at the full
/// [`rfm_fabric::dax::DEFAULT_QUERY_LIMIT`] and a few more.
pub const DEFAULT_WORKSHEET_LIMIT: Duration = Duration::from_secs(300);

/// [`MigrateOptions::clock_window`] by default: a whole day, until the oracle's probe bounds
/// how old a view Tableau serves can be.
pub const CLOCK_WINDOW: Duration = Duration::from_secs(86_400);

/// The clients of the services the pipeline calls.
#[derive(Debug, Clone)]
pub struct Clients {
    /// Fabric REST.
    pub fabric: FabricClient,
    /// OneLake, bound to the workspace.
    pub onelake: OneLakeClient,
    /// Power BI REST (refresh, DAX).
    pub powerbi: PowerBiClient,
}

/// What to migrate and where.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct MigrateOptions {
    /// The packaged workbook (`.twbx`).
    pub workbook: PathBuf,
    /// The view on Tableau Public (or a server) the oracle captures.
    pub view_url: String,
    /// The staging id: names the copy of the extracts (the staged tables and the staging
    /// notebook).
    pub staging_id: String,
    /// The model id: names the model tables, the derive notebook, the documents under
    /// `Files/rfm/models/<model id>/` and, by default, the semantic model. Set it with
    /// [`MigrateOptions::set_model_id`].
    pub model_id: String,
    /// A capture to use instead of capturing.
    pub capture: Option<PathBuf>,
    /// The view `capture` is of, when it is not `view_url`: a batch that could not take the
    /// manifest's view kept the earlier capture of the same workbook, and G1 judges on it. A
    /// capture of any other view is refused.
    pub capture_view: Option<String>,
    /// Where every artifact is written.
    pub out: PathBuf,
    /// The workspace. Never written to an artifact.
    pub workspace_id: String,
    /// The lakehouse, `rfm_<scope>_…`; created by staging when absent.
    pub lakehouse_name: String,
    /// The semantic model, `rfm_<scope>_model_…`.
    pub model_name: String,
    /// The oracle scenarios to plan and gate against, in order, without repeats; each one's
    /// filter steps become worksheet filters (see [`crate::scenario`]).
    pub scenarios: Vec<String>,
    /// The worksheets to query and gate, by name; empty for every visible worksheet. Every
    /// worksheet is still planned, and the model holds what all of them need.
    pub worksheets: Vec<String>,
    /// A deliberate violation of one planning rule (teeth checks only).
    pub deviation: Option<Deviation>,
    /// Planning rules built but not proven against Tableau (measurement only); recorded in the
    /// scorecard.
    pub experiments: Experiments,
    /// Query each scenario with the worksheets' query modules rendered, instead of each
    /// scenario's own plan.
    pub templates: Option<Templates>,
    /// Warm runs per query, after one cold run.
    pub warm_runs: usize,
    /// The time limit of one DAX request (see [`rfm_fabric::dax::DEFAULT_QUERY_LIMIT`]).
    pub query_limit: Duration,
    /// The time limit of one worksheet's whole evaluation: the cold run, the warm runs and any
    /// retries. A worksheet over either limit fails as [`SheetFailure::QueryTimedOut`] and the
    /// run goes on with the next one.
    pub worksheet_limit: Duration,
    /// Run every step, even when its product is current.
    pub force: bool,
    /// Whether the run may stage. When false, a staged copy that is not current stops the run
    /// with [`PipelineError::NotStaged`] instead of restaging it: runs on a shared staged copy
    /// must never replace it.
    pub allow_staging: bool,
    /// Also query each filter control's domain and compare it with the domain the capture
    /// records (see [`crate::domains`]); recorded per worksheet, never part of G1.
    pub domains: bool,
    /// Use the staging result under the staging id as it is, without the workbook's extracts:
    /// for tables written by another tool (the scale fixture), whose copy no extract describes.
    /// G0 is then not evaluable and the stage step is recorded as skipped.
    pub prestaged: bool,
    /// Read the workbook's data sources from the Delta tables a binding names instead of from a
    /// copy of their extracts (`docs/user/binding.md`). The staging id is then the binding id:
    /// the bind program describes the tables under `Files/rfm/bindings/<id>/`, staging is not
    /// run, G0 is not evaluable and G0b decides whether the tables are what the workbook reads.
    /// The model tables always take the model id's prefix (`<model id>__…`), so that no model
    /// table is named like a table the binding reads.
    pub binding: Option<crate::binding::Binding>,
    /// How long to wait for the derive notebook job, when not the derive step's default
    /// (30 minutes): a table of hundreds of millions of rows takes longer.
    pub derive_timeout: Option<Duration>,
    /// How long to wait for the bind notebook job, when not the bind step's default (30
    /// minutes): counting a bound table of hundreds of millions of rows takes longer.
    pub bind_timeout: Option<Duration>,
    /// Whether the run may compute the statistics of the staged copy when they are not
    /// current. The program only reads the staged tables and writes its own document; a run on
    /// a shared copy that may not compute them plans without them.
    pub allow_statistics: bool,
    /// The command a blocker names when a statistic a rule needs is missing.
    pub statistics_command: String,
    /// Also send each dashboard's statements together, as the plan's requests (one text of
    /// several `EVALUATE` statements through `executeDaxQueries`), and check that each
    /// statement's rows from the request are its own query's and pass G1 alike (see
    /// [`requests`]).
    pub requests: bool,
    /// The time zones Tableau may have read its clock in when the capture was taken (the
    /// site's zone: `docs/spikes/functions.md`, "The clock"), without repeats. Empty: no zone
    /// is known, and a worksheet that reads the clock is blocked (`clock:asOf`). One: the
    /// zone. Several: the zone is undecided; every worksheet is planned under the first, and
    /// one whose plan differs under another is not evaluable
    /// ([`NotEvaluableReason::ClockZoneUndecided`]), so that no pass or fail rests on a zone
    /// that is not known.
    pub time_zones: Vec<Zone>,
    /// How long before the capture Tableau may have computed the view it served (Tableau serves
    /// cached views). A worksheet whose plan under the
    /// first zone differs at the capture's time and this long before it, and that fails at the
    /// capture's time, is not evaluable ([`NotEvaluableReason::ClockStale`]); zero compares
    /// nothing. [`CLOCK_WINDOW`] by default.
    pub clock_window: Duration,
    /// Evidence of the rendered view (`oracle evidence --total-cells`) taken with the same
    /// scenarios as the capture: each total's rows are gated against the tooltips of the total
    /// cells it holds ([`crate::totals`]). Without it no gate compares a total.
    pub evidence: Option<PathBuf>,
    /// Evidence of the rendered view whose hovers decide G1's layer-null rule
    /// (`rfm_validate::gates::g1::evaluate_with_evidence`) and whose pages show what each filter
    /// control lists for the domain gate's rule (a) ([`crate::domains`]); no total is gated
    /// on it. `None`: [`Self::evidence`]'s, and without either no hover confirms the rule and
    /// no control is compared with its page.
    /// Each is read only when it is of the view the capture is of (with [`Self::capture_view`],
    /// the kept one): hovers of another view are set aside with a warning, and an `evidence` of
    /// another view is refused.
    pub hovers: Option<PathBuf>,
    /// A lock file the runs of a batch share for Spark: the staging, derive and statistics
    /// jobs each hold it alone, so that one workbook's Spark work runs at a time (a small
    /// capacity has the cores for one); the queries never take it. `None` for a run on its own.
    pub spark_lane: Option<PathBuf>,
    /// Leave a job's notebook in the workspace when its job failed, for debugging. Otherwise
    /// every job notebook (staging, statistics, derive) is deleted when its job ends, and its
    /// source is kept under `notebooks/` in the output.
    pub keep_failed_notebooks: bool,
    /// How many groups a query may group by on the capacity the model runs on: above
    /// [`GroupingLimits::warn`] a planned worksheet carries a warning, from
    /// [`GroupingLimits::refuse`] it is refused (`groupingMembers`). Staging's statistics bound
    /// the groups; without them nothing is warned or refused.
    pub grouping: GroupingLimits,
    /// Run the run's Spark programs (staging, statistics, derive) in one Spark session of the
    /// lakehouse, started at the first of them and deleted after the last, instead of one
    /// notebook job each (see [`rfm_fabric::livy`]). The run holds the Spark lane from the
    /// first to the last. When the lakehouse does not exist yet, or the session cannot start
    /// or breaks, the programs run as notebook jobs and the scorecard says why.
    pub spark_session: bool,
    /// Which staged columns the model holds that no planned query reads, as hidden finishing
    /// columns for finishing blocked worksheets by hand (`--finishing-columns`).
    pub finishing: FinishingColumns,
}

impl MigrateOptions {
    /// Options with the defaults: the model id is the staging id, the model
    /// `<lakehouse scope>model_<model id>`, the default scenario, every worksheet, 5 warm runs.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] when the lakehouse name has no `rfm_<scope>_` prefix.
    pub fn new(
        workbook: PathBuf,
        view_url: String,
        staging_id: String,
        out: PathBuf,
        workspace_id: String,
        lakehouse_name: String,
    ) -> Result<Self, PipelineError> {
        let prefix = scope(&lakehouse_name)?;
        Ok(Self {
            model_name: format!("{prefix}model_{staging_id}"),
            model_id: staging_id.clone(),
            workbook,
            view_url,
            staging_id,
            capture: None,
            capture_view: None,
            out,
            workspace_id,
            lakehouse_name,
            scenarios: vec![DEFAULT_SCENARIO.to_owned()],
            worksheets: Vec::new(),
            deviation: None,
            experiments: Experiments::default(),
            templates: None,
            warm_runs: 5,
            query_limit: rfm_fabric::dax::DEFAULT_QUERY_LIMIT,
            worksheet_limit: DEFAULT_WORKSHEET_LIMIT,
            force: false,
            allow_staging: true,
            domains: false,
            prestaged: false,
            binding: None,
            derive_timeout: None,
            bind_timeout: None,
            allow_statistics: true,
            statistics_command: DEFAULT_STATISTICS_COMMAND.to_owned(),
            requests: false,
            time_zones: Vec::new(),
            clock_window: CLOCK_WINDOW,
            evidence: None,
            hovers: None,
            spark_lane: None,
            keep_failed_notebooks: false,
            grouping: GroupingLimits::MEASURED,
            spark_session: true,
            finishing: FinishingColumns::default(),
        })
    }

    /// Sets the model id, and the model name to its default for that id.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] when the id is not a valid model id.
    pub fn set_model_id(&mut self, model_id: &str) -> Result<(), PipelineError> {
        let model_id = stage::validate_model_id(model_id)
            .map_err(|e| PipelineError::InvalidOption(e.to_string()))?;
        self.model_name = format!("{}model_{model_id}", scope(&self.lakehouse_name)?);
        self.model_id = model_id;
        Ok(())
    }
}

fn scope(lakehouse_name: &str) -> Result<String, PipelineError> {
    stage::scope_prefix(lakehouse_name).ok_or_else(|| {
        PipelineError::InvalidOption(format!(
            "the lakehouse `{lakehouse_name}` does not start with `rfm_<scope>_`"
        ))
    })
}

/// The outcome of a run.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Scorecard {
    /// The workbook file name.
    pub workbook: String,
    /// The staging id.
    pub staging_id: String,
    /// The model id.
    pub model_id: String,
    /// The semantic model.
    pub model: String,
    /// G0 on the staged copy, evaluated whether staging ran or was skipped as current.
    pub g0: GateOutcome,
    /// The deliberate deviation, when one was planned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deviation: Option<String>,
    /// The planning experiments turned on: what they plan is not proven against Tableau.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub experiments: Vec<String>,
    /// Where the queries came from, when they were rendered from query modules
    /// ([`Templates::name`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub templates: Option<String>,
    /// A stated deviation of the data: per model column, the dates the semantic model cannot
    /// hold (before 1899-12-30 or after 9999-12-31) that the derive step wrote as null, keeping
    /// their rows. A worksheet that shows such a value fails G1 on it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unheld_dates: Vec<UnheldDates>,
    /// Per geocoded model column (a map's generated coordinates), how the gazetteer placed the
    /// distinct members of the rows written; a column with members of which none resolved is a
    /// finding ([`GeocodedColumn::finding`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub geocoded: Vec<GeocodedColumn>,
    /// Per step, whether it ran, why, and how long it took.
    pub steps: BTreeMap<String, StepRecord>,
    /// Per scenario, in the order chosen.
    pub scenarios: Vec<ScenarioScore>,
    /// Per parameter Tableau opens on a field's value and the plan reads with an opening
    /// query: the saved value, Tableau's opening value and the model's ([`opening`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub openings: Vec<opening::OpeningScore>,
    /// Every scenario passed.
    pub passed: bool,
    /// Whether the capacity throttled the queries of this run, and the probes that detect a
    /// delay the service does not report. Absent when no query ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub throttling: Option<Throttling>,
    /// The workspace items this run created, deleted and left.
    pub items: WorkspaceItems,
}

/// Whether the capacity throttled a run's queries.
///
/// Two kinds are seen. A refusal (HTTP 429) is retried by the client and recorded per run in
/// [`QueryTimings`]. A capacity past its smoothing instead delays every query (Learn:
/// "Understand capacity throttling and smoothing", interactive delays) with nothing in the
/// response: only a trivial query timed before and after the run shows it, so its times are
/// here and a warning is given when they are far above the request floor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Throttling {
    /// A trivial query (`EVALUATE ROW("probe", 1)`), timed [`PROBE_RUNS`] times before the
    /// first query ran, in milliseconds.
    pub probe_before_ms: Vec<u64>,
    /// The same, after the last query.
    pub probe_after_ms: Vec<u64>,
    /// The probe time above which a warning is given, in milliseconds.
    pub probe_warning_ms: u64,
    /// The queries that ran (not reused).
    pub queries: usize,
    /// Of those, the queries with at least one run refused because the service was throttling.
    pub throttled_queries: usize,
    /// The runs (cold or warm) refused at least once because the service was throttling.
    pub throttled_runs: usize,
    /// Milliseconds of the queries' wall time spent on refused attempts and the waits after
    /// them, probes included.
    pub retry_ms: u64,
    /// The process's quota of `executeQueries` requests a minute
    /// ([`rfm_fabric::quota::execute_queries_quota`]); 0 when it has none.
    pub quota_per_minute: u32,
    /// Milliseconds the queries and probes waited for that quota before they were sent. Never
    /// part of a query's time: no request was in flight.
    pub quota_wait_ms: u64,
    /// The runs (and probes) that waited for the quota.
    pub quota_waited_runs: usize,
    /// The service's reasons for the refused attempts, each once, in the order first met (at
    /// most [`MAX_REASONS`]): for a 429, which limit it was (the per-user request rate or the
    /// capacity) and when to retry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// What a reader of the timings must know: throttled queries, probes above the warning
    /// time, a probe that failed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// How many distinct refusal reasons [`Throttling::reasons`] keeps.
pub const MAX_REASONS: usize = 5;

impl Throttling {
    /// Whether the run's timings are suspect: a query was throttled or a probe was slow.
    #[must_use]
    pub fn throttled(&self) -> bool {
        !self.warnings.is_empty()
    }

    /// Keeps the reasons of a request's refused attempts not already kept, and its wait for
    /// the quota.
    fn note(&mut self, request: &rfm_fabric::dax::RequestRecord) {
        for retry in &request.retries {
            if self.reasons.len() < MAX_REASONS && !self.reasons.contains(&retry.reason) {
                self.reasons.push(retry.reason.clone());
            }
        }
        if request.quota_wait_ms > 0 {
            self.quota_wait_ms = self.quota_wait_ms.saturating_add(request.quota_wait_ms);
            self.quota_waited_runs += 1;
        }
    }

    /// Adds a query's timings.
    fn add(&mut self, timings: &QueryTimings) {
        self.queries += 1;
        if !timings.throttled_runs.is_empty() {
            self.throttled_queries += 1;
        }
        self.throttled_runs += timings.throttled_runs.len();
        self.retry_ms = self
            .retry_ms
            .saturating_add(timings.retry_ms.iter().sum::<u64>());
    }

    /// Sets the warnings from what was recorded.
    fn conclude(&mut self) {
        if self.throttled_queries > 0 {
            self.warnings.push(format!(
                "{} of {} queries were throttled (HTTP 429) on {} run(s), {} ms of waiting: their \
                 wall times include it; use the unthrottled medians",
                self.throttled_queries, self.queries, self.throttled_runs, self.retry_ms
            ));
        }
        for (when, probes) in [
            ("before", &self.probe_before_ms),
            ("after", &self.probe_after_ms),
        ] {
            if let Some(fastest) = probes.iter().min()
                && *fastest > self.probe_warning_ms
            {
                self.warnings.push(format!(
                    "the trivial query took at least {fastest} ms {when} the queries (warning \
                     above {} ms): the capacity was delaying requests, and every time in this \
                     run may include the delay",
                    self.probe_warning_ms
                ));
            }
        }
    }
}

/// How many times the throttling probe runs before and after the queries.
pub const PROBE_RUNS: usize = 3;

/// The probe time above which a run is reported as delayed by the capacity, in milliseconds:
/// about 2 s over the quiet floor of the validation endpoint.
pub const PROBE_WARNING_MS: u64 = 3_000;

impl Scorecard {
    /// The worksheets scored, over every scenario.
    #[must_use]
    pub fn scored(&self) -> usize {
        self.scenarios.iter().map(|s| s.worksheets.len()).sum()
    }

    /// The worksheets scored that are not planned or do not pass G1, over every scenario.
    #[must_use]
    pub fn failing(&self) -> usize {
        self.scenarios
            .iter()
            .flat_map(|s| &s.worksheets)
            .filter(|w| !w.passed())
            .count()
    }

    /// The worksheets whose query refused at query time ([`SheetFailure::Refused`]), over every
    /// scenario; each is also among [`Scorecard::failing`].
    #[must_use]
    pub fn refused(&self) -> usize {
        self.scenarios
            .iter()
            .flat_map(|s| &s.worksheets)
            .filter(|w| matches!(w.failure, Some(SheetFailure::Refused { .. })))
            .count()
    }

    /// The filter controls whose domain was compared with Tableau's and differs, over every
    /// scenario. Not part of [`Scorecard::passed`], which is G1's; a run that gates domains
    /// fails on these too.
    #[must_use]
    pub fn failing_domains(&self) -> usize {
        self.scenarios
            .iter()
            .flat_map(|s| &s.worksheets)
            .flat_map(|w| &w.domains)
            .filter(|d| d.outcome == Some(GateOutcome::Fail))
            .count()
    }

    /// The fused queries that do not give every member its own rows, or lose a member's G1,
    /// over every scenario.
    #[must_use]
    pub fn failing_fused(&self) -> usize {
        self.scenarios
            .iter()
            .flat_map(|s| &s.fused)
            .filter(|f| !f.passed())
            .count()
    }

    /// The requests that were not sent, or in which a statement's rows are not its own query's
    /// or lose a worksheet's G1, over every scenario.
    #[must_use]
    pub fn failing_requests(&self) -> usize {
        self.scenarios
            .iter()
            .flat_map(|s| &s.requests)
            .filter(|r| !r.passed())
            .count()
    }
}

/// The dates of one model column that the model cannot hold, written as null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct UnheldDates {
    /// The model table.
    pub table: String,
    /// The Delta column.
    pub column: String,
    /// How many values were written as null.
    pub count: u64,
}

/// The seed tables a derive reads, each with its bytes.
pub(crate) type Seeds = Vec<(SeedTable, Vec<u8>)>;

/// What the derive notebook is given for `designs`: one table per model table, with its
/// statements, and the seed tables they read.
pub(crate) fn derive_tables(
    designs: &[PhysicalDesign],
    deviation: Option<Deviation>,
) -> Result<(Vec<DeriveTableSpec>, Seeds), PipelineError> {
    let mut tables = Vec::new();
    for design in designs {
        for table in rfm_plan::sql::derive_sql_with(design, deviation)
            .map_err(|e| PipelineError::Emit(e.to_string()))?
        {
            tables.push(
                DeriveTableSpec::new(
                    table.table,
                    table.source_table,
                    table.delta_table,
                    table.sql,
                )
                .reading(table.reads)
                .keeping(table.kept_sql)
                .checking_lookup_rows(table.lookup_rows_sql)
                .counting_unheld(table.unheld_sql)
                .counting_geocoded(table.geocode_sql),
            );
        }
    }
    if tables.is_empty() {
        return Err(PipelineError::Derive(
            "no worksheet is planned, so there is no model table to write".to_owned(),
        ));
    }
    let seeds = seed_tables(&mut tables)?;
    Ok((tables, seeds))
}

/// The input key of a derive run ([`freshness::derive_key`]), with the seed program and the
/// seeds' bytes when it has seeds.
pub(crate) fn derive_input_key(
    staging_id: &str,
    staging_run: &str,
    model_id: &str,
    tables: &[DeriveTableSpec],
    seeds: &[(SeedTable, Vec<u8>)],
) -> String {
    let key = freshness::derive_key(staging_id, staging_run, model_id, tables);
    if seeds.is_empty() {
        return key;
    }
    let mut parts: Vec<&[u8]> = vec![key.as_bytes()];
    parts.push(rfm_fabric::notebook::SEEDS_PY.as_bytes());
    parts.extend(seeds.iter().map(|(_, bytes)| bytes.as_slice()));
    freshness::digest(&parts)
}

/// The TMDL files of the Direct Lake model of `designs`, named `name` and reading `source`.
pub(crate) fn model_definition(
    workbook: &NodeId,
    designs: &[PhysicalDesign],
    name: &str,
    source: DirectLakeSource,
    schema: Option<&str>,
) -> Result<Vec<rfm_model::DefinitionFile>, PipelineError> {
    let plan = DataPlan {
        workbook: workbook.clone(),
        designs: designs.to_vec(),
        inputs: Vec::new(),
        worksheets: Vec::new(),
        fused: Vec::new(),
        requests: Vec::new(),
        unserved_actions: Vec::new(),
        actions: Vec::new(),
        highlights: Vec::new(),
        highlighters: Vec::new(),
    };
    let mut spec = spec::spec_from_plan(&plan, name, DEFAULT_CULTURE, source)?;
    // In a lakehouse with schemas the derive step wrote the model tables in the default one.
    if let Some(schema) = schema {
        for table in &mut spec.tables {
            table.schema_name = Some(schema.to_owned());
        }
    }
    Ok(rfm_model::write_tmdl(&spec)?)
}

/// The seed tables the derive SQL reads (the gazetteer of a map's generated coordinates, written
/// only when a planned table reads it), taken out of each table's staged reads: the derive
/// program registers a seed as a view from its uploaded file, not from a staged Delta table.
/// The file is named after its content (`Files/rfm/seeds/<table>-<digest>.tsv`), so every
/// workbook staged in the lakehouse shares one copy and the derive step uploads it only once.
fn seed_tables(tables: &mut [DeriveTableSpec]) -> Result<Vec<(SeedTable, Vec<u8>)>, PipelineError> {
    let gazetteer = rfm_geo::gazetteer::TABLE;
    let mut read = false;
    for table in tables.iter_mut() {
        let before = table.reads.len();
        table.reads.retain(|r| r != gazetteer);
        read |= table.reads.len() != before;
    }
    if !read {
        return Ok(Vec::new());
    }
    let bundled = rfm_geo::gazetteer::Gazetteer::bundled()
        .map_err(|e| PipelineError::Derive(format!("the bundled gazetteer cannot be read: {e}")))?;
    let text = bundled.staged_tsv();
    // A header line, then one line per row, each ended by a newline.
    let rows = text.matches('\n').count().saturating_sub(1) as u64;
    let bytes = text.into_bytes();
    let digest = freshness::digest(&[&bytes]);
    let short = digest.get(..16).unwrap_or(&digest);
    Ok(vec![(
        SeedTable::new(
            gazetteer.to_owned(),
            format!("Files/rfm/seeds/{gazetteer}-{short}.tsv"),
            rfm_geo::gazetteer::STAGED_SCHEMA.to_owned(),
            rows,
        )
        .requiring(
            ["level", "key", "area", "latitude", "longitude"]
                .map(str::to_owned)
                .to_vec(),
        ),
        bytes,
    )])
}

/// How the gazetteer placed the members of one geocoded model column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct GeocodedColumn {
    /// The model table.
    pub table: String,
    /// The Delta column.
    pub column: String,
    /// The counts of its distinct members.
    #[serde(flatten)]
    pub counts: stage::GeocodeCounts,
    /// What the run reports about the column: that none of its members was placed (every mark
    /// of a map drawn from it would be missing).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finding: Option<String>,
}

/// The geocoded columns the derive step reported, by table and column.
fn geocoded(tables: &[stage::DerivedTable]) -> Vec<GeocodedColumn> {
    tables
        .iter()
        .flat_map(|t| {
            t.geocoded.iter().map(|(column, counts)| GeocodedColumn {
                table: t.table.clone(),
                column: column.clone(),
                counts: *counts,
                finding: (counts.members > 0 && counts.resolved == 0).then(|| {
                    format!(
                        "none of its {} members was placed ({} ambiguous, {} unknown)",
                        counts.members, counts.ambiguous, counts.unknown
                    )
                }),
            })
        })
        .collect()
}

/// The unheld dates the derive step reported, by table and column.
fn unheld_dates(tables: &[stage::DerivedTable]) -> Vec<UnheldDates> {
    tables
        .iter()
        .flat_map(|t| {
            t.unheld_dates.iter().map(|(column, count)| UnheldDates {
                table: t.table.clone(),
                column: column.clone(),
                count: *count,
            })
        })
        .collect()
}

/// The worksheets of one scenario.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ScenarioScore {
    /// The oracle scenario the worksheets were planned and gated against.
    pub scenario: String,
    /// The key of the scenario's result ([`ScenarioData::key`]).
    pub key: String,
    /// Per chosen visible worksheet, in plan order.
    pub worksheets: Vec<SheetScore>,
    /// Per fused query with a chosen member, in plan order: its members' conformance with their
    /// own queries and their G1 from the fused result.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fused: Vec<FusedScore>,
    /// Per request of the plan that issues a statement for a chosen worksheet, in plan order,
    /// when the run sends requests ([MigrateOptions::requests]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<RequestScore>,
    /// Every worksheet is planned and passes G1 (and there is at least one), every fused
    /// query gives its members their own rows, and every request gives its statements theirs.
    pub passed: bool,
    /// The failures the capture records in the scenario: per reason, how many and how many G1
    /// tolerated, and the worksheets they leave not evaluable. Absent when there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_failures: Option<CaptureFailures>,
}

/// The rows of a query's result.
type Rows = Vec<Vec<DaxValue>>;

/// One step of a run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StepRecord {
    /// `ran` or `skipped`; for the statistics, also `missing` (not current, and the run may not
    /// compute them).
    pub status: &'static str,
    /// Seconds, including the check that decided to skip.
    pub seconds: f64,
    /// Why the step ran or was skipped, when there was a choice.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// One worksheet of a run.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SheetScore {
    /// The worksheet.
    pub name: String,
    /// Whether it was planned.
    pub planned: bool,
    /// What blocks it, when it was not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<BlockerLine>,
    /// What its query answers over the capacity's budget, when it was planned
    /// (`groupingMembers`): known before anything runs, beside the query's timings.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<BlockerLine>,
    /// What the run found in its planned query's result that keeps it from being ready
    /// (`geocode:unplacedMembers`): it is planned, its query ran, and it is held back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<BlockerLine>,
    /// The query's timings, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryTimings>,
    /// The result's row count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// The G1 outcome, when the gate ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub g1: Option<GateOutcome>,
    /// Geographic judgment made with this worksheet's own query answer in this run.
    #[serde(skip)]
    pub geographic: Option<GeographicAnswer>,
    /// The G1 failure classes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<G1Class>,
    /// The earlier reading of Tableau's clock at which G1 passed, when the worksheet failed at
    /// the capture's time while its plan differs over the clock window
    /// ([`NotEvaluableReason::ClockStale`]): a pass, which the live checks hold, since the
    /// app's queries read the clock at the capture's time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_matched_earlier: Option<String>,
    /// Why the worksheet failed without a comparison, when it did: its query did not answer in
    /// time. G1 is then `fail`, never `notEvaluable`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<SheetFailure>,
    /// Why the query or the gate could not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Its filter controls' domains, when the run gates them ([`MigrateOptions::domains`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<DomainScore>,
    /// The runtime guards of the query it was gated with, in the order the query checks them:
    /// each can make the query refuse ([`SheetFailure::Refused`]). Known before anything runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<GuardKind>,
    /// Each total of the view with a query, run on its own (`queries/<slug>.total-<kind>`).
    /// Tableau's summary data lists the marks alone: a total is gated only against the
    /// tooltips of its total cells, with [`MigrateOptions::evidence`] ([`TotalScore::gate`]),
    /// and never counts in G1.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub totals: Vec<TotalScore>,
}

/// The current geographic report and the exact answer it judged, kept off the wire.
#[derive(Debug, Clone)]
pub struct GeographicAnswer {
    /// The geographic report for this query's state.
    pub report: GeoReport,
    /// The DAX actually judged, including its state and variant.
    pub dax: String,
    /// Columns returned by the query.
    pub columns: Vec<String>,
    /// Rows judged by the geographic rule.
    pub rows: Vec<Vec<DaxValue>>,
}

/// One total of a worksheet, run.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TotalScore {
    /// Which total.
    pub kind: TotalKind,
    /// The query's timings, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryTimings>,
    /// The result's row count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// Why the query could not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The total against the tooltips of its total cells, when the run has evidence
    /// ([`MigrateOptions::evidence`]) and the result was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<TotalGate>,
}

/// A worksheet that failed before G1 could compare.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "class",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum SheetFailure {
    /// A run of the query did not answer within its time limit, or the worksheet's evaluation
    /// passed its own limit. The query was abandoned, not repeated.
    QueryTimedOut {
        /// Which run: 0 is the cold run, then the warm runs in order.
        run: usize,
        /// The time limit the run was given, in seconds: the query limit, or what was left of
        /// the worksheet's limit when that was less.
        limit_seconds: f64,
        /// The worksheet's limit, in seconds.
        worksheet_limit_seconds: f64,
        /// Seconds spent on the worksheet's queries until it failed.
        seconds: f64,
    },
    /// Fabric refused the query under its memory limit (Resource Governance): an outcome of
    /// the query's shape on this capacity, not of the state. The app shows a message where
    /// Tableau shows a chart.
    QueryMemoryLimit {
        /// The limit Fabric names, in MB, when its message gives one.
        limit_mb: Option<u64>,
        /// The query's text, in bytes, as sent.
        bytes: usize,
        /// Its aggregate calls ([`rfm_plan::dax::aggregate_calls`]).
        aggregate_calls: usize,
        /// Fabric's message, redacted as the error is today.
        message: String,
    },
    /// The query refused at query time: one of its runtime guards found that its rows could
    /// differ from Tableau's and raised an error. The app shows a message in this state where
    /// Tableau shows a chart.
    Refused {
        /// The guard that refused.
        guard: GuardKind,
        /// The guard's message, the error the query raised.
        message: String,
    },
    /// The parameter the worksheet reads opens on a field's value (`default-value-field`),
    /// and the model's opening query does not give Tableau's opening value: the app would open
    /// the worksheet in another state than Tableau's ([`opening`]).
    OpeningValue {
        /// The parameter's caption.
        parameter: String,
        /// Why, in words.
        message: String,
    },
}

impl SheetFailure {
    /// The class as serialized, for example `queryTimedOut`.
    #[must_use]
    pub const fn class(&self) -> &'static str {
        match self {
            Self::QueryTimedOut { .. } => "queryTimedOut",
            Self::QueryMemoryLimit { .. } => "queryMemoryLimit",
            Self::Refused { .. } => "refused",
            Self::OpeningValue { .. } => "openingValue",
        }
    }

    /// One line for a person.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::QueryTimedOut {
                run,
                limit_seconds,
                worksheet_limit_seconds,
                seconds,
            } => {
                let which = if *run == 0 {
                    "the cold run".to_owned()
                } else {
                    format!("warm run {run}")
                };
                format!(
                    "queryTimedOut: {which} of the query did not answer within {limit_seconds} s \
                     (worksheet limit {worksheet_limit_seconds} s, {seconds:.1} s spent) and was \
                     abandoned"
                )
            }
            Self::QueryMemoryLimit {
                limit_mb,
                bytes,
                aggregate_calls,
                ..
            } => {
                let limit = limit_mb.map_or_else(
                    || "limit not stated".to_owned(),
                    |limit| format!("{limit} MB"),
                );
                format!(
                    "queryMemoryLimit: Fabric refused the query under its memory limit \
                     ({limit}): {bytes} bytes, {aggregate_calls} aggregate calls"
                )
            }
            Self::Refused { guard, message } => {
                let guard = match guard {
                    GuardKind::FullRange => "full-range",
                    GuardKind::CalcSortTies => "sort",
                    GuardKind::TextRankNull => "text-rank",
                    GuardKind::TextRunEnd => "text-run",
                    GuardKind::TextExtremeUndecided => "text-extreme",
                    GuardKind::AreaPadding => "area-padding",
                    GuardKind::AliasOrder => "alias-order",
                    GuardKind::DomainCompletion => "domain-completion",
                };
                format!("refused: the query's {guard} guard raised \"{message}\"")
            }
            Self::OpeningValue { message, .. } => format!("openingValue: {message}"),
        }
    }

    fn names_memory_limit(error: &str) -> bool {
        error.contains("Resource Governance") && error.contains("memory")
    }

    /// The memory refusal `error` reports, measured on the text the service refused.
    pub(crate) fn memory_limit(error: &str, text: &str) -> Option<Self> {
        Self::names_memory_limit(error).then(|| Self::QueryMemoryLimit {
            limit_mb: error.split("memory limit ").skip(1).find_map(|rest| {
                rest.split(|c: char| !c.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            }),
            bytes: text.len(),
            aggregate_calls: rfm_plan::dax::aggregate_calls(text),
            message: error.to_owned(),
        })
    }

    /// The refusal `error` reports, when it is the error one of `guards` raises.
    fn refusal(guards: &[RuntimeGuard], error: &str) -> Option<Self> {
        guards
            .iter()
            .find(|g| error.contains(&g.message))
            .map(|g| Self::Refused {
                guard: g.kind,
                message: g.message.clone(),
            })
    }
}

/// A total's result: its column names and rows.
type TotalRows = (Vec<String>, Vec<Vec<DaxValue>>);

/// What gating a total reads beside its own result.
struct Gated<'a> {
    capture: &'a OracleCapture,
    /// The worksheet's name and the slug of its artifacts.
    worksheet: &'a str,
    worksheet_slug: &'a str,
    /// The worksheet's query.
    sheet: &'a QueryPlan,
    /// The tooltips of the worksheet's total cells in the scenario; None without evidence.
    tooltips: Option<Vec<TooltipSample>>,
}

const fn outcome_word(outcome: GateOutcome) -> &'static str {
    match outcome {
        GateOutcome::Pass => "passes",
        GateOutcome::Fail => "fails",
        GateOutcome::NotEvaluable => "is not evaluable",
    }
}

/// Why a worksheet's query did not give a result.
#[derive(Debug)]
enum QueryFailure {
    /// The query, or writing what it returned, failed.
    Error(String),
    /// A run passed its time limit.
    TimedOut(SheetFailure),
}

impl From<String> for QueryFailure {
    fn from(error: String) -> Self {
        Self::Error(error)
    }
}

/// The time limits of one worksheet's runs.
#[derive(Debug, Clone, Copy)]
struct QueryLimits {
    /// The cold run and the warm runs.
    runs: usize,
    /// The limit of each run.
    query: Duration,
    /// The limit of all the runs together.
    worksheet: Duration,
}

/// Why [`timed_runs`] stopped.
#[derive(Debug)]
enum RunsFailed {
    Dax(rfm_fabric::dax::DaxError),
    TimedOut(SheetFailure),
}

/// Runs a query `limits.runs` times through `execute`, which is given the time limit of each
/// run: the query limit, or what is left of the worksheet's limit when that is less. Returns
/// the last result and each run's milliseconds. A run that passes its limit, or a worksheet
/// whose limit is spent before its next run, stops the runs at once: nothing is repeated.
///
/// `execute` also returns how many of the run's milliseconds were spent waiting for the
/// process's request quota: they are left out of the run's time and of the worksheet's limit,
/// since no request was in flight.
fn timed_runs<T>(
    limits: &QueryLimits,
    mut execute: impl FnMut(Duration) -> Result<(T, u64), rfm_fabric::dax::DaxError>,
) -> Result<(T, Vec<u64>), RunsFailed> {
    let started = Instant::now();
    let mut quota_wait = Duration::ZERO;
    let timed_out = |run: usize, limit: Duration, quota_wait: Duration| {
        RunsFailed::TimedOut(SheetFailure::QueryTimedOut {
            run,
            limit_seconds: limit.as_secs_f64(),
            worksheet_limit_seconds: limits.worksheet.as_secs_f64(),
            seconds: started.elapsed().saturating_sub(quota_wait).as_secs_f64(),
        })
    };
    let mut times = Vec::new();
    for run in 0.. {
        let left = limits
            .worksheet
            .saturating_sub(started.elapsed().saturating_sub(quota_wait));
        let limit = limits.query.min(left);
        if limit.is_zero() {
            return Err(timed_out(run, limit, quota_wait));
        }
        let run_started = Instant::now();
        let (result, waited_ms) = match execute(limit) {
            Ok(result) => result,
            Err(rfm_fabric::dax::DaxError::TimedOut { .. }) => {
                return Err(timed_out(run, limit, quota_wait));
            }
            Err(other) => return Err(RunsFailed::Dax(other)),
        };
        let waited = Duration::from_millis(waited_ms);
        quota_wait += waited;
        times.push(
            u64::try_from(run_started.elapsed().saturating_sub(waited).as_millis())
                .unwrap_or(u64::MAX),
        );
        if run + 1 >= limits.runs {
            return Ok((result, times));
        }
    }
    unreachable!("the runs end on their last run")
}

impl SheetScore {
    /// Planned and passing G1.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.planned && self.g1 == Some(GateOutcome::Pass)
    }

    /// Records a failure before comparison: G1 fails, whatever a saved comparison said.
    fn fail(&mut self, failure: SheetFailure) {
        self.error = Some(failure.message());
        self.g1 = Some(GateOutcome::Fail);
        self.classes.clear();
        self.failure = Some(failure);
    }

    /// Records a refusal by a guard the staged data decides ([`held_at_run`]): the worksheet is
    /// held back at run under the guard's construct, with no G1 outcome.
    fn hold(&mut self, held: &rfm_plan::blockers::Construct, message: String) {
        self.g1 = None;
        self.classes.clear();
        self.held.push(BlockerLine {
            code: held.codes[0].clone(),
            construct: held.name.to_owned(),
            message,
        });
    }
}

/// The construct under which a refusal by a guard holds a worksheet back at run, for the guards
/// that the staged data decides rather than the view: a FIXED extreme of text with more than one
/// text in a partition (`textExtremeUndecided`), an area chart whose series the query does not
/// pad and that lack an axis value Tableau pads (`areaPaddingNeeded`), a member an alias would
/// move among a table calculation's marks (`aliasOrderNeeded`), a combination of members the
/// staged data lacks in a domain Tableau completes (`domainCompletionNeeded`). None for the others,
/// whose refusal fails G1.
#[must_use]
pub fn held_at_run(guard: GuardKind) -> Option<&'static rfm_plan::blockers::Construct> {
    match guard {
        GuardKind::TextExtremeUndecided => Some(&rfm_plan::blockers::TEXT_EXTREME_UNDECIDED),
        GuardKind::AreaPadding => Some(&rfm_plan::blockers::AREA_PADDING_NEEDED),
        GuardKind::AliasOrder => Some(&rfm_plan::blockers::ALIAS_ORDER_NEEDED),
        GuardKind::DomainCompletion => Some(&rfm_plan::blockers::DOMAIN_COMPLETION_NEEDED),
        GuardKind::FullRange
        | GuardKind::CalcSortTies
        | GuardKind::TextRankNull
        | GuardKind::TextRunEnd => None,
    }
}

/// Client-measured query times, in milliseconds.
///
/// Each run's time is its wall time, what a viewer would wait, retries included. A run refused
/// and retried says so in `retry_ms` and, when the refusal was throttling, in `throttled_runs`;
/// [`QueryTimings::unthrottled_median_warm_ms`] is the median to use for a verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct QueryTimings {
    /// The first run.
    pub cold_ms: u64,
    /// The following runs, in order.
    pub warm_ms: Vec<u64>,
    /// The median of the warm runs.
    pub median_warm_ms: u64,
    /// Per run, the cold run first, the milliseconds of its time spent on refused attempts and
    /// the waits after them. Empty when no run was retried.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retry_ms: Vec<u64>,
    /// The runs (0 is the cold run) refused at least once because the service was throttling
    /// (HTTP 429).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub throttled_runs: Vec<usize>,
    /// The median of the warm runs that were not throttled, when a warm run was (otherwise it
    /// is `median_warm_ms`); absent too when every warm run was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_warm_unthrottled_ms: Option<u64>,
}

impl QueryTimings {
    /// The timings of runs, the cold run first, with the request record of each run that
    /// answered.
    #[must_use]
    pub fn from_runs(times: &[u64], requests: &[rfm_fabric::dax::RequestRecord]) -> Self {
        let cold_ms = times.first().copied().unwrap_or_default();
        let warm_ms: Vec<u64> = times.iter().skip(1).copied().collect();
        let retry_ms: Vec<u64> = requests.iter().map(|r| r.retry_ms()).collect();
        let throttled_runs: Vec<usize> = requests
            .iter()
            .enumerate()
            .filter(|(_, r)| r.throttled())
            .map(|(run, _)| run)
            .collect();
        let median_warm_unthrottled_ms = if throttled_runs.iter().any(|run| *run > 0) {
            let clean: Vec<u64> = warm_ms
                .iter()
                .enumerate()
                .filter(|(i, _)| !throttled_runs.contains(&(i + 1)))
                .map(|(_, ms)| *ms)
                .collect();
            median(&clean)
        } else {
            None
        };
        Self {
            cold_ms,
            median_warm_ms: median(&warm_ms).unwrap_or(cold_ms),
            warm_ms,
            retry_ms: if retry_ms.iter().any(|ms| *ms > 0) {
                retry_ms
            } else {
                Vec::new()
            },
            throttled_runs,
            median_warm_unthrottled_ms,
        }
    }

    /// The median of the warm runs without the throttled ones: none when every warm run was
    /// throttled (the cold run's time when there are no warm runs and it was not).
    #[must_use]
    pub fn unthrottled_median_warm_ms(&self) -> Option<u64> {
        if self.throttled_runs.iter().any(|run| *run > 0) {
            self.median_warm_unthrottled_ms
        } else if self.warm_ms.is_empty() && self.throttled_runs.contains(&0) {
            None
        } else {
            Some(self.median_warm_ms)
        }
    }
}

/// Where a scenario's queries come from when they are rendered from query modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Templates {
    /// Each worksheet's module, planned once in the workbook's saved state, rendered with the
    /// scenario's parameter values and the states its filter steps set for the filter inputs
    /// and its selections set for the action inputs ([`crate::scenario::apply_inputs`]). A
    /// scenario with any other step that changes what a worksheet computes (a filter that is not
    /// a control's, a selection whose target filter is not an action input) is refused: a module
    /// has no input for it yet; such a step that rewrites only worksheets with no module in the
    /// saved state is not, as nothing rendered reads it. A worksheet whose
    /// rendered text is not the planner's query for the scenario's state (against the saved
    /// plan's designs, as [`rfm_plan::plan_under`]) is an error, and is not run. Each fused
    /// query's module is rendered alike: its rendering must be the planner's fused query for
    /// the state, text and members ([`rfm_plan::fused_under`]); a state its module leaves
    /// unfused issues no fused query.
    Render,
    /// As [`Templates::Render`], with the values of the next chosen scenario (the last takes the
    /// first's): a deliberate violation, to check that G1 catches a module rendered in the wrong
    /// state.
    RenderOtherState,
    /// As [`Templates::Render`], with the variant the next chosen scenario's values select,
    /// written with the scenario's own values: a deliberate violation, to check that G1 catches
    /// a module that picks the wrong variant. A worksheet whose two variants are the same is not
    /// a violation, and is not run.
    RenderOtherVariant,
}

impl Templates {
    /// The name the scorecard records.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Render => "render",
            Self::RenderOtherState => "renderOtherState",
            Self::RenderOtherVariant => "renderOtherVariant",
        }
    }
}

enum TemplateAnswer<T> {
    Query(T),
    ShowsNothing,
}

struct TemplateRendering {
    state: rfm_plan::template::State,
    answer: TemplateAnswer<(Vec<rfm_ir::plan::ResultColumn>, String)>,
}

#[derive(Debug, thiserror::Error)]
enum TemplateQueryError {
    #[error("cannot cross-render a variant that shows nothing: it has no query text")]
    EmptyVariant,
    #[error("{0}")]
    Render(String),
}

impl From<String> for TemplateQueryError {
    fn from(error: String) -> Self {
        Self::Render(error)
    }
}

/// A module's answer for scenario `own`, with `source` the scenario a violation reads. For
/// [`Templates::Render`], `own`'s variant with `own`'s values; for
/// [`Templates::RenderOtherState`], `source`'s variant with `source`'s values; for
/// [`Templates::RenderOtherVariant`], `source`'s variant with `own`'s values.
fn template_query(
    inputs: &[rfm_ir::plan::PlanInput],
    module: &rfm_ir::plan::QueryModule,
    own: &crate::scenario::Applied,
    source: &crate::scenario::Applied,
    templates: Templates,
) -> Result<TemplateRendering, TemplateQueryError> {
    use rfm_ir::plan::QueryVariant;
    use rfm_plan::template::{Rendering, render, select, state_with};
    let own_state = state_with(&own.model, inputs, module, &own.state)?;
    let source_state = state_with(&source.model, inputs, module, &source.state)?;
    let variant_of = |state| match select(module, state) {
        Some(QueryVariant::Served {
            template, result, ..
        }) => Ok((template, result)),
        Some(QueryVariant::Unserved { constructs, .. }) => Err(format!(
            "the module leaves the state unserved ({})",
            constructs.join(", ")
        )
        .into()),
        Some(QueryVariant::Empty { .. }) => Err(TemplateQueryError::EmptyVariant),
        None => Err("no variant applies to the state".to_owned().into()),
    };
    match templates {
        Templates::Render | Templates::RenderOtherState => {
            let state = if templates == Templates::Render {
                own_state
            } else {
                source_state
            };
            let answer = match render(inputs, module, &state).map_err(|e| e.to_string())? {
                Rendering::Query(text) => {
                    let (_, result) = variant_of(&state)?;
                    TemplateAnswer::Query((result.clone(), text))
                }
                Rendering::Empty => TemplateAnswer::ShowsNothing,
                Rendering::Unserved(constructs) => {
                    return Err(format!(
                        "the module leaves the state unserved ({})",
                        constructs.join(", ")
                    )
                    .into());
                }
            };
            Ok(TemplateRendering { state, answer })
        }
        Templates::RenderOtherVariant => {
            if [&own_state, &source_state]
                .into_iter()
                .any(|state| matches!(select(module, state), Some(QueryVariant::Empty { .. })))
            {
                return Err(TemplateQueryError::EmptyVariant);
            }
            let (own_template, _) = variant_of(&own_state)?;
            let (template, result) = variant_of(&source_state)?;
            if template == own_template {
                return Err("the other scenario's state selects the same variant"
                    .to_owned()
                    .into());
            }
            // Checked as `render` checks it: every value of the scenario's state is well formed.
            render(inputs, module, &own_state).map_err(|e| e.to_string())?;
            let text = rfm_plan::dax::render(template, &own_state).map_err(|e| e.to_string())?;
            Ok(TemplateRendering {
                state: own_state,
                answer: TemplateAnswer::Query((result.clone(), text)),
            })
        }
    }
}
/// A worksheet's rendered answer: no rows, or the text and plan of its selected variant.
type Rendered = Result<TemplateAnswer<(String, Box<QueryPlan>)>, String>;

/// A fused query's module rendered for a scenario: the text and the fused query whose result
/// columns and members are the rendered variant's, or `None` when the state is unfused (each
/// member issues its own query).
type RenderedFused = Result<Option<(String, FusedQuery)>, String>;

/// A fused module's query for the scenario `own` (its model, and the states its steps set for
/// the filter inputs), `source` being the scenario a violation reads, as [`template_query`] for a worksheet's module: the state
/// written, and the text, result columns and members of its variant, or `None` when the
/// variant is unfused.
#[allow(clippy::type_complexity, reason = "one rendering")]
fn fused_template_query(
    inputs: &[rfm_ir::plan::PlanInput],
    module: &rfm_ir::plan::FusedModule,
    own: &crate::scenario::Applied,
    source: &crate::scenario::Applied,
    templates: Templates,
) -> Result<
    (
        rfm_plan::template::State,
        Option<(String, Vec<rfm_ir::plan::ResultColumn>, Vec<FusedMember>)>,
    ),
    String,
> {
    use rfm_ir::plan::FusedVariant;
    use rfm_plan::template::{
        FusedRendering, fused_as_module, render_fused, select_fused, state_with,
    };
    let as_module = fused_as_module(module);
    let own_state = state_with(&own.model, inputs, &as_module, &own.state)?;
    let source_state = state_with(&source.model, inputs, &as_module, &source.state)?;
    let variant_of = |state| {
        select_fused(module, state).ok_or_else(|| "no variant applies to the state".to_owned())
    };
    match templates {
        Templates::Render | Templates::RenderOtherState => {
            let state = if templates == Templates::Render {
                own_state
            } else {
                source_state
            };
            let result = match variant_of(&state)? {
                FusedVariant::Fused { result, .. } => result.clone(),
                FusedVariant::Unfused { .. } => return Ok((state, None)),
            };
            match render_fused(inputs, module, &state).map_err(|e| e.to_string())? {
                FusedRendering::Query { text, members } => {
                    Ok((state, Some((text, result, members.to_vec()))))
                }
                FusedRendering::Unfused => Ok((state, None)),
            }
        }
        Templates::RenderOtherVariant => {
            let own_variant = variant_of(&own_state)?;
            let variant = variant_of(&source_state)?;
            if variant == own_variant {
                return Err("the other scenario's state selects the same variant".to_owned());
            }
            let FusedVariant::Fused {
                template,
                result,
                members,
                ..
            } = variant
            else {
                return Err("the other scenario's state is unfused".to_owned());
            };
            render_fused(inputs, module, &own_state).map_err(|e| e.to_string())?;
            let text = rfm_plan::dax::render(template, &own_state).map_err(|e| e.to_string())?;
            Ok((own_state, Some((text, result.clone(), members.clone()))))
        }
    }
}

/// What staging left in the lakehouse.
struct Staged {
    lakehouse_id: String,
    result: StagingResult,
    /// The statistics of the staged copy, as far as they are known.
    statistics: Option<Statistics>,
    /// The statistics run this run's staging session was asked to make after staging, when it
    /// staged (see [`StageOptions::statistics_program`]).
    inline_statistics: Option<String>,
    /// Where the lakehouse keeps its tables: told for a bound run, whose lakehouse is not
    /// ours; [`TableLayout::Flat`] for a staged copy, whose lakehouse staging made.
    layout: TableLayout,
    /// Where each bound table is, in a bound run.
    located: Vec<crate::binding::Located>,
}

/// One scenario's plan.
struct Planned {
    scenario: String,
    dir: PathBuf,
    plan: DataPlan,
    /// The scenario's artifacts written so far, by name.
    artifacts: BTreeMap<String, String>,
    /// With [`MigrateOptions::templates`]: per worksheet with a module in the saved state, its
    /// rendered query.
    rendered: BTreeMap<String, Rendered>,
    /// With [`MigrateOptions::templates`]: per fused query of the saved state with a module, in
    /// plan order, its name and its module's query for the scenario.
    rendered_fused: Vec<(String, RenderedFused)>,
    /// The worksheets whose plan differs between the candidate time zones of the clock
    /// ([`MigrateOptions::time_zones`]) or over [`MigrateOptions::clock_window`], each with
    /// the reason and why: held by [`hold_clock`].
    clock_undecided: BTreeMap<String, ClockHold>,
    /// The requests the scenario's queries are sent in: the plan's, or with
    /// [MigrateOptions::templates] the saved state's plan's.
    requests: Vec<rfm_ir::plan::DashboardRequests>,
    /// The fused queries the requests name: the plan's, or the saved state's.
    request_groups: Vec<FusedQuery>,
    /// With [`MigrateOptions::templates`]: per worksheet with a module in the saved state, by
    /// worksheet name and filter, each control's domain query rendered from its domain module.
    rendered_domains: BTreeMap<(String, rfm_ir::NodeId), Result<String, String>>,
    /// The saved plan's admitted Measure Names controls, by worksheet, even when a scenario
    /// shows nothing and has no worksheet control plan of its own.
    saved_measure_controls: Arc<BTreeMap<NodeId, rfm_ir::plan::ControlPlan>>,
}

impl Planned {
    fn empty_measure_control(
        &self,
        sheet: &rfm_ir::plan::WorksheetPlan,
    ) -> Option<&rfm_ir::plan::ControlPlan> {
        let control = self.saved_measure_controls.get(&sheet.worksheet)?;
        let renders_empty = matches!(
            self.rendered.get(&sheet.name),
            Some(Ok(TemplateAnswer::ShowsNothing))
        );
        let emptied_control = sheet.nothing.as_ref().is_some_and(|nothing| {
            nothing.origin == rfm_ir::plan::FilterOrigin::Control
                && nothing.filter == control.filter
        });
        (renders_empty || emptied_control).then_some(control)
    }

    /// [`hold_clock`] with the worksheet's hold, if any.
    fn hold_undecided(&self, report: &mut G1Report) {
        hold_clock(self.clock_undecided.get(&report.worksheet), report);
    }

    /// The worksheet's plan a window before the capture, when it fails at the capture's time
    /// and its plan differs then ([`NotEvaluableReason::ClockStale`]): the reading of the
    /// clock and the query planned under it.
    fn earlier(&self, report: &G1Report) -> Option<&(String, QueryPlan)> {
        let hold = self.clock_undecided.get(&report.worksheet)?;
        (hold.reason == NotEvaluableReason::ClockStale && report.outcome == GateOutcome::Fail)
            .then_some(hold.earlier.as_ref())
            .flatten()
    }
}

/// Why a worksheet's plan depends on a reading of Tableau's clock that is not decided
/// ([`clock_holds`]).
#[derive(Debug, Clone)]
struct ClockHold {
    reason: NotEvaluableReason,
    message: String,
    /// With [`NotEvaluableReason::ClockStale`]: the reading of the clock the window before the
    /// capture, as the message names it, and the worksheet's query planned under it; `None`
    /// when it plans no query then.
    earlier: Option<(String, QueryPlan)>,
}

/// `report` made not evaluable when its worksheet's plan depends on a reading of the clock that
/// is not decided, with what it would have been under the first candidate zone at the
/// capture's time. An undecided zone holds whatever the outcome. A view Tableau may have served
/// stale ([`NotEvaluableReason::ClockStale`]) holds only a fail: a pass at the capture's time
/// proves the app equals what Tableau served, and a worksheet not evaluable for a reason of its
/// own keeps it.
fn hold_clock(held: Option<&ClockHold>, report: &mut G1Report) {
    let Some(ClockHold {
        reason, message, ..
    }) = held
    else {
        return;
    };
    if *reason == NotEvaluableReason::ClockStale && report.outcome != GateOutcome::Fail {
        if report.outcome == GateOutcome::Pass {
            report.notes.push(format!(
                "the plan differs over the clock window, and the worksheet passes at the \
                 capture's time: {message}"
            ));
        }
        return;
    }
    report.notes.push(format!(
        "under the first candidate time zone G1 would be {}",
        report.outcome.as_str()
    ));
    report.outcome = GateOutcome::NotEvaluable;
    report.classes.clear();
    report.diagnosis = None;
    report.not_evaluable = Some(NotEvaluable {
        reason: *reason,
        message: message.clone(),
    });
}

/// G1 of a worksheet that fails at the capture's time while its plan differs a window before it
/// ([`NotEvaluableReason::ClockStale`]), decided by `judged`, G1 of its query planned under
/// the earlier `reading` of the clock. A pass there is a pass: `report` becomes it, with a
/// note, and the result is `true`. When it does not pass there either, the fail stands, a note
/// naming both readings. When the earlier query could not be judged, the fail is held as
/// [`hold_clock`] holds it. Returns whether it matched at the earlier reading, and the geocoding
/// report that goes with `report`.
fn clock_earlier(
    judged: Result<(G1Report, Option<GeoReport>), String>,
    hold: Option<&ClockHold>,
    reading: &str,
    report: &mut G1Report,
    geo: Option<GeoReport>,
) -> (bool, Option<GeoReport>) {
    let message = hold.map(|h| h.message.as_str()).unwrap_or_default();
    match judged {
        Ok((earlier, earlier_geo)) if earlier.outcome == GateOutcome::Pass => {
            *report = earlier;
            report.notes.push(format!(
                "the worksheet fails at the capture's time and passes at the earlier reading of \
                 the clock {reading}, within the window Tableau may serve a view computed before \
                 the capture: {message}"
            ));
            (true, earlier_geo)
        }
        Ok((earlier, _)) => {
            report.notes.push(format!(
                "the worksheet fails at the capture's time and is {} at the earlier reading of \
                 the clock {reading} too: {message}",
                earlier.outcome.as_str()
            ));
            (false, geo)
        }
        Err(error) => {
            hold_clock(hold, report);
            report.notes.push(format!(
                "the plan at the earlier reading of the clock {reading} could not be judged: \
                 {error}"
            ));
            (false, geo)
        }
    }
}

/// The readings of Tableau's clock a capture may have been computed under.
struct ClockCandidates<'a> {
    /// The capture's instant (RFC 3339).
    at: &'a str,
    /// [`MigrateOptions::time_zones`].
    zones: &'a [Zone],
    /// [`MigrateOptions::clock_window`].
    window: Duration,
}

/// The worksheets of `plan` (planned under the first candidate zone at the capture's time)
/// whose query or totals differ when `model` is planned under another candidate zone
/// ([`NotEvaluableReason::ClockZoneUndecided`]: what they show depends on a zone that is not
/// decided), or under the first zone the window before the capture
/// ([`NotEvaluableReason::ClockStale`]: Tableau may have served a view computed then). An
/// undecided zone is named before a stale view.
fn clock_holds(
    model: &rfm_ir::semantic::SemanticModel,
    names: &NameMap,
    plan: &DataPlan,
    base: &PlanOptions,
    experiments: &Experiments,
    clock: &ClockCandidates<'_>,
) -> BTreeMap<String, ClockHold> {
    let at = clock.at;
    let Some((&first, others)) = clock.zones.split_first() else {
        return BTreeMap::new();
    };
    let reading = |clock: Option<Clock>, zone| {
        clock
            .map(|c| format!("{} in {zone}", c.date_time()))
            .unwrap_or_default()
    };
    let window = i64::try_from(clock.window.as_secs()).unwrap_or(i64::MAX);
    let mut alternatives: Vec<(Option<Clock>, Zone, NotEvaluableReason)> = others
        .iter()
        .map(|&zone| {
            (
                Clock::at(at, zone),
                zone,
                NotEvaluableReason::ClockZoneUndecided,
            )
        })
        .collect();
    if let Some(before) = (window > 0)
        .then(|| Clock::before(at, first, window))
        .flatten()
    {
        alternatives.push((Some(before), first, NotEvaluableReason::ClockStale));
    }
    let mut out = BTreeMap::new();
    for (reading_at, zone, reason) in alternatives {
        let options = PlanOptions {
            clock: reading_at,
            ..*base
        };
        let other = rfm_plan::plan_with(model, names, &options, experiments).plan;
        for w in &plan.worksheets {
            let earlier = other.worksheets.iter().find(|o| o.name == w.name);
            let same = earlier.is_some_and(|o| o.query == w.query && o.totals == w.totals);
            if same {
                continue;
            }
            out.entry(w.name.clone()).or_insert_with(|| {
                let message = if reason == NotEvaluableReason::ClockStale {
                    format!(
                        "the worksheet reads Tableau's clock and Tableau may serve a view \
                         computed before the capture: the plan differs between the capture's \
                         instant {at} ({}) and {window} seconds before it ({})",
                        reading(Clock::at(at, first), first),
                        reading(reading_at, zone),
                    )
                } else {
                    format!(
                        "the worksheet reads Tableau's clock and the time zone Tableau read it \
                         in is not decided: the capture's instant {at} reads {} and {}, and \
                         the plan differs between them",
                        reading(Clock::at(at, first), first),
                        reading(reading_at, zone),
                    )
                };
                let earlier = (reason == NotEvaluableReason::ClockStale)
                    .then(|| earlier.and_then(|o| o.query.clone()))
                    .flatten()
                    .map(|query| (reading(reading_at, zone), query));
                ClockHold {
                    reason,
                    message,
                    earlier,
                }
            });
        }
    }
    out
}
/// What a run sends its DAX queries to: the model's `executeQueries` endpoint, or a fake in
/// the tests.
trait QueryService {
    /// Runs a query, giving up after `limit`.
    fn execute_within(
        &self,
        query: &rfm_fabric::dax::DaxQuery,
        limit: Duration,
    ) -> Result<rfm_fabric::dax::DaxResult, rfm_fabric::dax::DaxError>;

    /// The process's request quota per minute; 0 when unlimited.
    fn quota_per_minute(&self) -> u32;
}

impl QueryService for ExecuteQueriesTransport {
    fn execute_within(
        &self,
        query: &rfm_fabric::dax::DaxQuery,
        limit: Duration,
    ) -> Result<rfm_fabric::dax::DaxResult, rfm_fabric::dax::DaxError> {
        Self::execute_within(self, query, limit)
    }

    fn quota_per_minute(&self) -> u32 {
        Self::quota_per_minute(self)
    }
}

/// The calls of [`readiness::until_ready`] for a run's model: refresh it, recreate it (only a
/// model the run has just deployed, in `deployed`), and say each wait in the run's progress
/// with the service's full error text.
struct ModelRefresh<'r, 'a> {
    run: &'r mut Run<'a>,
    /// The model's current item id.
    item_id: String,
    deployed: Option<(
        &'r mut model::DeployReport,
        &'r rfm_fabric::fabric::ItemDefinition,
    )>,
}

impl readiness::Refresher for ModelRefresh<'_, '_> {
    type Outcome = rfm_fabric::powerbi::RefreshOutcome;
    type Fault = PipelineError;

    fn refresh(&mut self) -> Result<Self::Outcome, rfm_fabric::Error> {
        let (clients, options) = (self.run.clients, self.run.options);
        clients
            .powerbi
            .refresh(&options.workspace_id, &self.item_id)
    }

    fn recreate(
        &mut self,
        recreation: usize,
        error: &rfm_fabric::Error,
    ) -> Result<(), PipelineError> {
        let (clients, options) = (self.run.clients, self.run.options);
        let Some((report, definition)) = self.deployed.as_mut() else {
            return Err(PipelineError::Fabric {
                step: "recreate the semantic model".to_owned(),
                source: rfm_fabric::Error::InvalidArgument(
                    "only a model this run has just created is recreated".to_owned(),
                ),
            });
        };
        let text = self.run.redactor.text(&error.to_string());
        self.run.say(&format!(
            "{REFRESH_STEP}: Direct Lake cannot read the tables yet ({}); deleting and creating \
             the model again (recreation {recreation} of at most {}), since a new model usually \
             reads them at once: {text}",
            readiness::NOT_READY_CODE,
            readiness::MAX_RECREATES
        ));
        // A semantic model has no soft delete: this removes it for good, holding no slot.
        clients
            .fabric
            .delete_item(&options.workspace_id, &report.item_id)
            .map_err(|e| self.run.redactor.error(e))
            .map_err(PipelineError::fabric(
                "delete the unreadable semantic model",
            ))?;
        // The name may stay taken for a moment after the delete.
        let mut tries = 0;
        **report = loop {
            match model::deploy(
                &clients.fabric,
                &clients.powerbi,
                &options.workspace_id,
                &options.model_name,
                definition,
                false,
            ) {
                Ok(deployed) => break deployed,
                Err(error) if tries < 6 => {
                    tries += 1;
                    let shown = self.run.redactor.text(&error.to_string());
                    self.run.say(&format!(
                        "recreate {}: {shown}; retrying in 10 s",
                        options.model_name
                    ));
                    std::thread::sleep(Duration::from_secs(10));
                }
                Err(error) => return Err(error.redacted(&self.run.redactor).into()),
            }
        };
        self.run.redactor.add(&report.item_id, "<model-id>");
        self.item_id.clone_from(&report.item_id);
        Ok(())
    }

    fn wait(&mut self, error: &rfm_fabric::Error, failures: usize, pause: Duration) {
        let text = self.run.redactor.text(&error.to_string());
        self.run.say(&format!(
            "{REFRESH_STEP}: Direct Lake cannot read the tables yet ({}, attempt {failures}); \
             retrying in {} s: {text}",
            readiness::NOT_READY_CODE,
            pause.as_secs()
        ));
        std::thread::sleep(pause);
    }

    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct Run<'a> {
    clients: &'a Clients,
    options: &'a MigrateOptions,
    redactor: Redactor,
    steps: BTreeMap<String, StepRecord>,
    progress: &'a mut dyn FnMut(&str),
    /// The artifacts outside the scenarios written so far, by name.
    artifacts: BTreeMap<String, String>,
    /// G0, once staging is evaluated.
    g0: Option<GateOutcome>,
    /// The key of the model's contents, once the model step is done.
    content_key: String,
    /// Whether the run gates more than one scenario.
    several_scenarios: bool,
    /// The throttling record, once a query has run.
    throttling: Option<Throttling>,
    /// Once the derive step is done: the dates the model cannot hold that it wrote as null.
    unheld_dates: Vec<UnheldDates>,
    /// The evidence of the rendered view ([`MigrateOptions::evidence`]), once the capture is read.
    evidence: Option<EvidenceCapture>,
    /// The evidence of [`MigrateOptions::hovers`] when it is not [`MigrateOptions::evidence`],
    /// once the capture is read.
    hovers: Option<EvidenceCapture>,
    /// Once a control's page is first looked for: the page planned for each worksheet's tab, by
    /// worksheet name, which a control is paired on with its evidence.
    tab_pages: Option<BTreeMap<String, rfm_ir::layout::DashboardPlan>>,
    /// Once the derive step is done: how the gazetteer placed each geocoded column's members.
    geocoded: Vec<GeocodedColumn>,
    /// The workspace items created, deleted and left so far.
    items: WorkspaceItems,
    /// With [`MigrateOptions::spark_session`], from the run's first Spark program to
    /// [`Run::end_spark`]: the Spark lane and the session the programs run in.
    spark: Option<SparkHeld>,
    /// Why the run's Spark programs run as notebook jobs although a session was asked for,
    /// once it is known.
    spark_fallback: Option<String>,
}

/// The Spark lane and session a run holds from its first Spark program to its last.
struct SparkHeld {
    _lane: Option<std::fs::File>,
    session: Arc<SparkSession>,
}

/// What one Spark program runs under: the lane held for it alone (notebook jobs), or the run's
/// session.
struct SparkTurn {
    _lane: Option<std::fs::File>,
    session: Option<Arc<SparkSession>>,
}

/// Runs the data path on one workbook and gates the chosen worksheets against Tableau in every
/// chosen scenario.
///
/// A run that completes with failing worksheets returns a scorecard whose `passed` is false.
/// What the run hands on is described in [`crate::output`].
///
/// # Errors
///
/// [`MigrateError`], with G0 and the artifacts written so far, when a step that every worksheet depends on fails: loading, the capture,
/// staging (or G0), planning a scenario, the derive step, or the model; or when an option names
/// a scenario or a worksheet that does not exist.
pub fn migrate_data(
    clients: &Clients,
    options: &MigrateOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<Migrated, MigrateError> {
    let mut redactor = Redactor::new();
    redactor.add(&options.workspace_id, "<workspace-id>");
    let mut run = Run {
        clients,
        options,
        redactor,
        steps: BTreeMap::new(),
        progress,
        artifacts: BTreeMap::new(),
        g0: None,
        content_key: String::new(),
        several_scenarios: false,
        throttling: None,
        unheld_dates: Vec::new(),
        evidence: None,
        hovers: None,
        tab_pages: None,
        geocoded: Vec::new(),
        items: WorkspaceItems::default(),
        spark: None,
        spark_fallback: None,
    };
    match run.go() {
        Ok(migrated) => Ok(migrated),
        Err(error) => Err(MigrateError {
            error: Box::new(error),
            g0: run.g0,
            artifacts: run.artifacts,
            items: Box::new(run.items),
        }),
    }
}

/// What [`stage_only`] did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Restaged {
    /// The stage step: `ran`, or `skipped` because the staged copy was current.
    pub step: StepRecord,
    /// G0 on the staged copy.
    pub g0: GateOutcome,
    /// The statistics step: `ran`, or `skipped` because they were current.
    pub statistics: Option<StepRecord>,
    /// The artifacts written, by name, relative to the output directory.
    pub artifacts: BTreeMap<String, String>,
    /// The workspace items created, deleted and left.
    pub items: WorkspaceItems,
}

/// Stages the workbook's extracts under the options' staging id when the staged copy is not
/// current (always, with `force`), evaluates G0, and computes the copy's statistics when they
/// are not current; nothing else. This is how a shared staged
/// copy is brought up to date: the runs on it (`allow_staging = false`) refuse a copy whose
/// staging key is not the tool's. Ignores `allow_staging`, `allow_statistics` and every option
/// of the later steps.
///
/// # Errors
///
/// [`MigrateError`] when staging or G0 fails.
pub fn stage_only(
    clients: &Clients,
    options: &MigrateOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<Restaged, MigrateError> {
    let mut options = options.clone();
    options.allow_staging = true;
    options.allow_statistics = true;
    options.prestaged = false;
    let mut redactor = Redactor::new();
    redactor.add(&options.workspace_id, "<workspace-id>");
    let mut run = Run {
        clients,
        options: &options,
        redactor,
        steps: BTreeMap::new(),
        progress,
        artifacts: BTreeMap::new(),
        g0: None,
        content_key: String::new(),
        several_scenarios: false,
        throttling: None,
        unheld_dates: Vec::new(),
        evidence: None,
        hovers: None,
        tab_pages: None,
        geocoded: Vec::new(),
        items: WorkspaceItems::default(),
        spark: None,
        spark_fallback: None,
    };
    let staged = std::fs::create_dir_all(&options.out)
        .map_err(PipelineError::io("create", &options.out))
        .and_then(|()| {
            let loaded = load(&options.workbook)?;
            let staged = run.stage_step()?;
            run.statistics_step(staged, &loaded)
        })
        .and_then(|staged| run.write_staged_copy(&staged));
    run.end_spark();
    match staged {
        Ok(_) => Ok(Restaged {
            step: run.steps.remove("stage").unwrap_or(StepRecord {
                status: "ran",
                seconds: 0.0,
                reason: String::new(),
            }),
            g0: run.g0.unwrap_or(GateOutcome::NotEvaluable),
            statistics: run.steps.remove(STATISTICS_STEP),
            artifacts: run.artifacts,
            items: run.items,
        }),
        Err(error) => Err(MigrateError {
            error: Box::new(error),
            g0: run.g0,
            artifacts: run.artifacts,
            items: Box::new(run.items),
        }),
    }
}

/// The key of this version's statistics program: the statistics of a staged copy are current
/// when its document records a successful run of it on the copy's staging run.
#[must_use]
pub fn statistics_program() -> String {
    freshness::statistics_key()
}

/// What [`statistics_only`] did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Counted {
    /// The statistics step: `ran`, or `skipped` because they were current.
    pub step: StepRecord,
    /// The artifacts written, by name, relative to the output directory.
    pub artifacts: BTreeMap<String, String>,
    /// The workspace items created, deleted and left.
    pub items: WorkspaceItems,
}

/// Computes the statistics of the staged copy under the options' staging id when they are not
/// current (always, with `force`); nothing else. It neither stages nor checks that the staged
/// copy's staging key is the tool's: the statistics are of the copy the lakehouse holds, and
/// belong to its staging run. Ignores `allow_statistics` and every option of the later steps.
///
/// # Errors
///
/// [`MigrateError`] when there is no staged copy, or the statistics program fails.
pub fn statistics_only(
    clients: &Clients,
    options: &MigrateOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<Counted, MigrateError> {
    let mut options = options.clone();
    options.allow_statistics = true;
    let mut redactor = Redactor::new();
    redactor.add(&options.workspace_id, "<workspace-id>");
    let mut run = Run {
        clients,
        options: &options,
        redactor,
        steps: BTreeMap::new(),
        progress,
        artifacts: BTreeMap::new(),
        g0: None,
        content_key: String::new(),
        several_scenarios: false,
        throttling: None,
        unheld_dates: Vec::new(),
        evidence: None,
        hovers: None,
        tab_pages: None,
        geocoded: Vec::new(),
        items: WorkspaceItems::default(),
        spark: None,
        spark_fallback: None,
    };
    let counted = std::fs::create_dir_all(&options.out)
        .map_err(PipelineError::io("create", &options.out))
        .and_then(|()| {
            let lakehouse_id = run
                .lakehouse_id()?
                .ok_or_else(|| PipelineError::NotStaged {
                    staging_id: options.staging_id.clone(),
                    reason: format!("there is no lakehouse `{}`", options.lakehouse_name),
                })?;
            let result = run.read_staging(&lakehouse_id)?;
            let loaded = load(&options.workbook)?;
            let staged = run.statistics_step(
                Staged {
                    lakehouse_id,
                    result,
                    statistics: None,
                    inline_statistics: None,
                    layout: TableLayout::Flat,
                    located: Vec::new(),
                },
                &loaded,
            )?;
            run.write_staged_copy(&staged)
        });
    run.end_spark();
    match counted {
        Ok(_) => Ok(Counted {
            step: run.steps.remove(STATISTICS_STEP).unwrap_or(StepRecord {
                status: "ran",
                seconds: 0.0,
                reason: String::new(),
            }),
            artifacts: run.artifacts,
            items: run.items,
        }),
        Err(error) => Err(MigrateError {
            error: Box::new(error),
            g0: run.g0,
            artifacts: run.artifacts,
            items: Box::new(run.items),
        }),
    }
}

/// Reads the staged copy under the options' staging id and its statistics from the lakehouse and
/// writes them to the output directory as the data path does ([`artifact::STAGED_COPY`]), with
/// nothing staged or computed: what a fixture-only run plans on (`run --fixture-only
/// --statistics`) when the run that left the copy predates the file. Returns the copy as written.
///
/// # Errors
///
/// [`MigrateError`] when there is no lakehouse or no staging result, or the file cannot be
/// written.
pub fn staged_copy_only(
    clients: &Clients,
    options: &MigrateOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<StagedCopy, MigrateError> {
    let mut redactor = Redactor::new();
    redactor.add(&options.workspace_id, "<workspace-id>");
    let mut run = Run {
        clients,
        options,
        redactor,
        steps: BTreeMap::new(),
        progress,
        artifacts: BTreeMap::new(),
        g0: None,
        content_key: String::new(),
        several_scenarios: false,
        throttling: None,
        unheld_dates: Vec::new(),
        evidence: None,
        hovers: None,
        tab_pages: None,
        geocoded: Vec::new(),
        items: WorkspaceItems::default(),
        spark: None,
        spark_fallback: None,
    };
    let read = std::fs::create_dir_all(&options.out)
        .map_err(PipelineError::io("create", &options.out))
        .and_then(|()| {
            let lakehouse_id = run
                .lakehouse_id()?
                .ok_or_else(|| PipelineError::NotStaged {
                    staging_id: options.staging_id.clone(),
                    reason: format!("there is no lakehouse `{}`", options.lakehouse_name),
                })?;
            let result = run.read_staging(&lakehouse_id)?;
            let path = statistics::statistics_path(&options.staging_id);
            let statistics: Option<Statistics> =
                run.read_record(&lakehouse_id, &path, "a statistics document")?;
            let staged = Staged {
                lakehouse_id,
                result,
                statistics,
                inline_statistics: None,
                layout: TableLayout::Flat,
                located: Vec::new(),
            };
            run.write_staged_copy(&staged)?;
            Ok(StagedCopy::new(staged.result, staged.statistics))
        });
    read.map_err(|error| MigrateError {
        error: Box::new(error),
        g0: run.g0,
        artifacts: run.artifacts,
        items: Box::new(run.items),
    })
}

/// What [`plan_on_staged_copy`] planned: per scenario, in order, its id, its directory under the
/// output (with `plan.json`, `diagnostics.json`, the default scenario's `conformance.json` and
/// the blocked worksheets' `remainder/`) and its plan, which holds the run's design.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PlannedOnCopy {
    /// Per scenario: its id, directory and plan.
    pub scenarios: Vec<(String, PathBuf, DataPlan)>,
}

/// Refuses every token: [`plan_on_staged_copy`] reaches no service.
struct NoTokens;

impl rfm_fabric::TokenProvider for NoTokens {
    fn token(
        &self,
        audience: rfm_fabric::Audience,
    ) -> Result<rfm_fabric::AccessToken, rfm_fabric::Error> {
        Err(rfm_fabric::Error::Token {
            audience: audience.resource().to_owned(),
            message: "planning on a staged copy reaches no service".to_owned(),
        })
    }
}

/// Plans the workbook on `copy` exactly as [`migrate_data`]'s plan step does with the same
/// options (every chosen scenario, or every captured one; the finishing columns added jointly;
/// the designs merged and their model tables named), and writes what that step writes under the
/// output directory, without reaching any service: nothing is staged, derived, deployed or
/// queried. `options.capture` must be given. The plan is the data path's for that staged copy,
/// except that maps are not geocoded (the derive step decides that from the data).
///
/// # Errors
///
/// [`PipelineError`] when the capture is missing or of another view, a scenario does not exist,
/// or the workbook cannot be loaded or planned.
pub fn plan_on_staged_copy(
    options: &MigrateOptions,
    copy: &StagedCopy,
    progress: &mut dyn FnMut(&str),
) -> Result<PlannedOnCopy, PipelineError> {
    if options.capture.is_none() {
        return Err(PipelineError::InvalidOption(
            "planning on a staged copy needs a capture".to_owned(),
        ));
    }
    let http = rfm_fabric::HttpClient::new(Arc::new(NoTokens));
    let clients = Clients {
        fabric: FabricClient::new(http.clone()),
        onelake: OneLakeClient::new(http.clone(), &options.workspace_id),
        powerbi: PowerBiClient::new(http),
    };
    let mut redactor = Redactor::new();
    redactor.add(&options.workspace_id, "<workspace-id>");
    let mut run = Run {
        clients: &clients,
        options,
        redactor,
        steps: BTreeMap::new(),
        progress,
        artifacts: BTreeMap::new(),
        g0: None,
        content_key: String::new(),
        several_scenarios: false,
        throttling: None,
        unheld_dates: Vec::new(),
        evidence: None,
        hovers: None,
        tab_pages: None,
        geocoded: Vec::new(),
        items: WorkspaceItems::default(),
        spark: None,
        spark_fallback: None,
    };
    std::fs::create_dir_all(&options.out).map_err(PipelineError::io("create", &options.out))?;
    let mut loaded = load(&options.workbook)?;
    let (capture, _) = run.capture()?;
    // As the data path opens them; with no model, no opening query is checked against them.
    run.open_parameters(&mut loaded, &capture);
    let scenarios = run.scenarios_of(&capture)?;
    let staged = Staged {
        lakehouse_id: String::new(),
        result: copy.staging.clone(),
        statistics: copy.statistics.clone(),
        inline_statistics: None,
        layout: TableLayout::Flat,
        located: Vec::new(),
    };
    let (planned, merged) = run.plan(&loaded, &capture, &staged, &scenarios)?;
    write_json(&options.out.join("design.json"), &merged)?;
    Ok(PlannedOnCopy {
        scenarios: planned
            .into_iter()
            .map(|p| (p.scenario, p.dir, p.plan))
            .collect(),
    })
}

impl Run<'_> {
    /// Opens, in the loaded model, each parameter Tableau opens on a field's value at the value
    /// the capture records it opened on, so that every state is planned under it; the opened
    /// parameters, for their opening queries to be checked against the model.
    fn open_parameters(
        &self,
        loaded: &mut Loaded,
        capture: &OracleCapture,
    ) -> Vec<crate::scenario::Opened> {
        let (model, opened) = crate::scenario::open_parameters(
            &loaded.resolution.model,
            &capture.parameters,
            self.options.deviation,
        );
        loaded.resolution.model = model;
        opened
    }

    /// The scenarios the run plans and gates: the chosen ones, else every captured one, each
    /// checked to be in the capture.
    fn scenarios_of(&mut self, capture: &OracleCapture) -> Result<Vec<String>, PipelineError> {
        // Query modules are rendered in every captured state unless scenarios are chosen.
        let scenarios: Vec<String> = if self.options.scenarios.is_empty() {
            capture.scenarios.iter().map(|s| s.id.clone()).collect()
        } else {
            distinct(&self.options.scenarios)
        };
        if scenarios.is_empty() {
            return Err(PipelineError::InvalidOption(
                "the capture has no scenario".to_owned(),
            ));
        }
        self.several_scenarios = scenarios.len() > 1;
        for scenario in &scenarios {
            if capture.scenario(scenario).is_none() {
                let known: Vec<&str> = capture.scenarios.iter().map(|s| s.id.as_str()).collect();
                return Err(PipelineError::InvalidOption(format!(
                    "the capture has no scenario `{scenario}`; it has: {}",
                    known.join(", ")
                )));
            }
        }
        Ok(scenarios)
    }

    fn go(&mut self) -> Result<Migrated, PipelineError> {
        let out = self.options.out.clone();
        std::fs::create_dir_all(&out).map_err(PipelineError::io("create", &out))?;
        if self.options.scenarios.is_empty() && self.options.templates.is_none() {
            return Err(PipelineError::InvalidOption(
                "choose at least one scenario".to_owned(),
            ));
        }

        let started = Instant::now();
        let mut loaded = load(&self.options.workbook)?;
        self.record("load", started, true, String::new());

        let (capture, capture_path) = self.capture()?;
        // The opening queries are checked against the opened values once the model is up.
        let opened = self.open_parameters(&mut loaded, &capture);
        let scenarios = self.scenarios_of(&capture)?;
        let staged = self.stage_step()?;
        let staged = self.statistics_step(staged, &loaded)?;
        self.write_staged_copy(&staged)?;

        let started = Instant::now();
        let (planned, merged) = self.plan(&loaded, &capture, &staged, &scenarios)?;
        let chosen = self.chosen_worksheets(&planned)?;
        write_json(&out.join("design.json"), &merged)?;
        self.wrote(artifact::DESIGN, &out.join("design.json"));
        self.record("plan", started, true, String::new());
        if planned.iter().all(|p| {
            p.plan
                .worksheets
                .iter()
                .all(|w| w.query.is_none() && w.nothing.is_none())
        }) {
            return Err(PipelineError::NothingPlanned);
        }

        let derive_run = self.derive_step(&merged, &staged)?;
        self.end_spark();
        let item_id = self.model_step(
            &loaded,
            &merged,
            &staged.lakehouse_id,
            staged.layout.model_schema(),
            &derive_run,
        )?;

        let transport = ExecuteQueriesTransport::new(
            self.clients.powerbi.clone(),
            &self.options.workspace_id,
            &item_id,
        )
        .with_time_limit(self.options.query_limit);
        let started = Instant::now();
        let mut scores = Vec::new();
        let mut reused = 0;
        let requests = self.options.requests.then(|| {
            rfm_fabric::dax_requests::ExecuteDaxQueriesTransport::new(
                self.clients.powerbi.clone(),
                &self.options.workspace_id,
                &item_id,
            )
            .with_time_limit(self.options.query_limit)
        });
        let openings = self.query_openings(&transport, &planned, &opened);
        for planned in &planned {
            let (mut score, n) =
                self.query_scenario(&transport, &capture, &loaded, planned, &chosen)?;
            if opening::fail_readers(planned, &mut score.worksheets, &openings) {
                score.passed = false;
            }
            if let Some(requests) = &requests {
                score.requests = self.query_requests(
                    requests,
                    &capture,
                    planned,
                    &score.worksheets,
                    &score.fused,
                );
                score.passed = score.passed && score.requests.iter().all(RequestScore::passed);
            }
            scores.push(score);
            reused += n;
        }
        if self.throttling.is_some() {
            let probe_after_ms = self.probe(&transport, "after");
            if let Some(throttling) = &mut self.throttling {
                throttling.probe_after_ms = probe_after_ms;
            }
        }
        let throttling = self.throttling.take().map(|mut throttling| {
            throttling.conclude();
            for warning in &throttling.warnings {
                self.say(&format!("warning: {warning}"));
            }
            if throttling.quota_waited_runs > 0 {
                self.say(&format!(
                    "waited {} ms for the request quota ({} a minute) on {} run(s), outside the \
                     queries' times",
                    throttling.quota_wait_ms,
                    throttling.quota_per_minute,
                    throttling.quota_waited_runs
                ));
            }
            throttling
        });
        let queried: usize = scores
            .iter()
            .flat_map(|s| &s.worksheets)
            .filter(|w| w.query.is_some())
            .count();
        let mut reasons = Vec::new();
        if !self.options.worksheets.is_empty() {
            reasons.push(format!(
                "{} chosen worksheet(s) in {} scenario(s)",
                chosen.len(),
                scores.len()
            ));
        }
        if reused > 0 {
            reasons.push(format!(
                "{reused} of {queried} results reused from this output directory: their DAX and \
                 the model's contents are unchanged; G1 evaluated again"
            ));
        }
        if queried == 0 {
            reasons.push("no chosen worksheet has a planned query".to_owned());
        }
        let ran = reused < queried;
        self.record("query", started, ran, reasons.join("; "));

        let scenario_data: Vec<ScenarioData> = planned
            .into_iter()
            .zip(&scores)
            .map(|(planned, score)| {
                let mut artifacts = planned.artifacts;
                let sheets = &score.worksheets;
                for (name, present) in [
                    (artifact::QUERIES, sheets.iter().any(|w| w.query.is_some())),
                    (artifact::RESULTS, sheets.iter().any(|w| w.query.is_some())),
                    (artifact::G1, sheets.iter().any(|w| w.g1.is_some())),
                    (
                        artifact::DOMAINS,
                        sheets.iter().any(|w| !w.domains.is_empty()),
                    ),
                ] {
                    if present {
                        let path = relative(&out, &planned.dir.join(name));
                        artifacts.insert(name.to_owned(), path);
                    }
                }
                ScenarioData {
                    scenario: planned.scenario,
                    plan: planned.plan,
                    key: score.key.clone(),
                    artifacts,
                }
            })
            .collect();
        let scorecard = Scorecard {
            workbook: loaded.file_name,
            staging_id: self.options.staging_id.clone(),
            model_id: self.options.model_id.clone(),
            model: self.options.model_name.clone(),
            g0: self.g0.unwrap_or(GateOutcome::NotEvaluable),
            deviation: self.options.deviation.map(|d| d.name().to_owned()),
            experiments: [
                (self.options.experiments.relationships, "relationships"),
                (self.options.experiments.maps, "maps"),
                (self.options.experiments.sort_measures, "sortMeasures"),
                (self.options.experiments.conditions, "conditions"),
                (self.options.experiments.partial_bound, "partialBound"),
            ]
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, name)| name.to_owned())
            .collect(),
            templates: self.options.templates.map(|t| t.name().to_owned()),
            unheld_dates: std::mem::take(&mut self.unheld_dates),
            geocoded: std::mem::take(&mut self.geocoded),
            steps: self.steps.clone(),
            passed: scores.iter().all(|s| s.passed) && openings.iter().all(|o| o.passed()),
            scenarios: scores,
            openings,
            throttling,
            items: self.items.clone(),
        };
        write_json(&out.join("scorecard.json"), &scorecard)?;
        self.wrote(artifact::SCORECARD, &out.join("scorecard.json"));
        Ok(Migrated {
            scorecard,
            model_item_id: item_id,
            capture: capture_path,
            scenarios: scenario_data,
            artifacts: self.artifacts.clone(),
        })
    }

    /// Records a job notebook's fate, and keeps its source under `notebooks/` in the output.
    fn notebook(
        &mut self,
        name: &str,
        created: bool,
        in_session: bool,
        left: Option<&str>,
        source: Option<&str>,
    ) -> Result<(), PipelineError> {
        // A program run in the Spark session had no notebook item.
        if !in_session {
            self.items.notebook(name, created, left);
        }
        if let Some(source) = source {
            let dir = self.options.out.join("notebooks");
            write_text(&dir.join(format!("{name}.ipynb")), source)?;
            self.wrote(artifact::NOTEBOOKS, &dir);
        }
        Ok(())
    }

    /// Lists an artifact under its name, by its path relative to the output directory.
    fn wrote(&mut self, name: &str, path: &Path) {
        let path = relative(&self.options.out, path);
        self.artifacts.insert(name.to_owned(), path);
    }

    fn record(&mut self, step: &str, started: Instant, ran: bool, reason: String) {
        self.steps.insert(
            step.to_owned(),
            StepRecord {
                status: if ran { "ran" } else { "skipped" },
                seconds: seconds(started),
                reason,
            },
        );
    }

    fn record_seconds(&mut self, step: &str, seconds: f64, reason: String) {
        self.steps.insert(
            step.to_owned(),
            StepRecord {
                status: "ran",
                seconds: (seconds * 1000.0).round() / 1000.0,
                reason,
            },
        );
    }

    /// Records the wait for capacity before a notebook job ran as its own step, when there was
    /// one, so that the scorecard shows where the time went and why.
    fn record_capacity(&mut self, step: &str, wait: Option<&CapacityWait>, what: &str) {
        if let Some(wait) = wait.filter(|w| !w.is_none()) {
            self.record_seconds(step, wait.seconds, wait.reason(what));
        }
    }

    fn say(&mut self, line: &str) {
        (self.progress)(line);
    }

    /// What the `job` program runs under. With [`MigrateOptions::spark_session`] and a
    /// lakehouse, the run's session: started (and the lane taken) at the first program, kept
    /// to [`Run::end_spark`]. Otherwise, or once the session could not start or broke, the lane
    /// for this job alone, and the program runs as a notebook job.
    fn spark_turn(
        &mut self,
        job: &str,
        lakehouse_id: Option<&str>,
    ) -> Result<SparkTurn, PipelineError> {
        if let Some(held) = &self.spark {
            match held.session.broken() {
                None => {
                    return Ok(SparkTurn {
                        _lane: None,
                        session: Some(held.session.clone()),
                    });
                }
                Some(reason) => {
                    self.end_spark();
                    self.spark_fallback = Some(format!("the Spark session broke: {reason}"));
                }
            }
        }
        let lane = self.enter_spark(job)?;
        let Some(lakehouse_id) =
            lakehouse_id.filter(|_| self.options.spark_session && self.spark_fallback.is_none())
        else {
            return Ok(SparkTurn {
                _lane: lane,
                session: None,
            });
        };
        let name = format!(
            "{}session_{}",
            scope(&self.options.lakehouse_name)?,
            self.options.staging_id
        );
        self.say(&format!("start a Spark session for the {job} program"));
        let progress = &mut *self.progress;
        let opened = SparkSession::open(
            &self.clients.fabric,
            &self.options.workspace_id,
            lakehouse_id,
            &name,
            SessionPolicy::default(),
            &mut |line| progress(line),
        );
        match opened {
            Ok(session) => {
                let session = Arc::new(session);
                self.record_capacity(
                    SPARK_SESSION_CAPACITY_STEP,
                    Some(session.capacity()),
                    "the Spark session",
                );
                self.spark = Some(SparkHeld {
                    _lane: lane,
                    session: session.clone(),
                });
                Ok(SparkTurn {
                    _lane: None,
                    session: Some(session),
                })
            }
            Err(error) => {
                let reason = self.redactor.text(&error.to_string());
                self.say(&format!(
                    "warning: the Spark session did not start ({reason}); the programs run as notebook jobs"
                ));
                self.spark_fallback = Some(format!("the Spark session did not start: {reason}"));
                self.record_seconds(
                    SPARK_SESSION_STEP,
                    0.0,
                    format!(
                        "{}; the programs ran as notebook jobs",
                        self.spark_fallback.clone().unwrap_or_default()
                    ),
                );
                Ok(SparkTurn {
                    _lane: lane,
                    session: None,
                })
            }
        }
    }

    /// Ends the run's Spark session, when it has one, and lets the lane go; records the session
    /// as its own step: what it cost to start, and how many programs ran in it.
    fn end_spark(&mut self) {
        let Some(held) = self.spark.take() else {
            return;
        };
        let session = held.session;
        let programs = session.programs();
        let broken = session.broken();
        let closed = session
            .close()
            .err()
            .map(|e| self.redactor.text(&e.to_string()));
        let mut reason = format!(
            "{programs} Spark program{} ran in one session of the lakehouse instead of a notebook job each; the seconds are its start",
            if programs == 1 { "" } else { "s" }
        );
        if let Some(broken) = broken {
            reason.push_str(&format!("; it broke: {}", self.redactor.text(&broken)));
        }
        if let Some(error) = closed {
            self.say(&format!(
                "warning: the Spark session was not deleted: {error}"
            ));
            reason.push_str(&format!(
                "; deleting it failed ({error}): Fabric ends it when it has been idle"
            ));
        }
        self.record_seconds(SPARK_SESSION_STEP, session.started_seconds(), reason);
    }

    /// Waits for the batch's Spark lane and holds it until the returned file is dropped (see
    /// [`MigrateOptions::spark_lane`]); a wait of a second or more is recorded as its own step.
    fn enter_spark(&mut self, job: &str) -> Result<Option<std::fs::File>, PipelineError> {
        let Some(path) = self.options.spark_lane.clone() else {
            return Ok(None);
        };
        let (file, waited) = hold_lane(&path)?;
        if let Some(markers) = self.clients.fabric.job_markers() {
            let started = Instant::now();
            let orphans = settle_orphans(&self.clients.fabric, markers, &mut *self.progress);
            let seconds = started.elapsed().as_secs_f64();
            let (lines, reason) = orphan_report(&orphans, std::process::id());
            for line in lines {
                self.say(&line);
            }
            if let Some(reason) = reason {
                self.record_seconds(ORPHAN_STEP, seconds, reason);
            }
        }
        if waited >= 1.0 {
            self.say(&format!(
                "waited {waited:.0} s for another run's Spark job before the {job} job"
            ));
            self.record_seconds(
                &format!("{job} {SPARK_LANE_STEP}"),
                waited,
                format!(
                    "the {job} job waited for another run of the batch to finish its Spark job"
                ),
            );
        }
        Ok(Some(file))
    }

    /// The capture, and the file it was read from.
    fn capture(&mut self) -> Result<(OracleCapture, PathBuf), PipelineError> {
        let started = Instant::now();
        let cached = self.options.out.join("capture.json");
        let (path, ran, reason) = match &self.options.capture {
            Some(path) => (path.clone(), false, "--capture is given".to_owned()),
            None => {
                let workbook = std::fs::read(&self.options.workbook)
                    .map_err(PipelineError::io("read", &self.options.workbook))?;
                let key = CaptureKey {
                    workbook_digest: freshness::digest(&[&workbook]),
                    view_url: self.options.view_url.clone(),
                };
                let reusable = cached_capture_is_current(&cached, &key)?;
                let reason = if self.options.force {
                    "--force"
                } else if reusable {
                    "the output directory holds a capture of this view for this workbook"
                } else {
                    "the output directory holds no capture of this view for this workbook"
                };
                if !reusable || self.options.force {
                    self.say("capture the oracle");
                    let request = CaptureRequest {
                        view_url: self.options.view_url.clone(),
                        scenarios: Vec::new(),
                        options: CaptureOptions {
                            progress: Some(Arc::new(|line: &str| eprintln!("{line}"))),
                            ..CaptureOptions::default()
                        },
                    };
                    let capture = rfm_validate::oracle::capture(&request)?;
                    // No key while the capture is replaced: one cut short is taken again.
                    let key_path = capture_key_path(&cached);
                    match std::fs::remove_file(&key_path) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                            return Err(PipelineError::io("remove", &key_path)(e));
                        }
                        _ => {}
                    }
                    write_json(&cached, &capture)?;
                    write_json(&key_path, &key)?;
                }
                (
                    cached.clone(),
                    !reusable || self.options.force,
                    reason.to_owned(),
                )
            }
        };
        let capture = read_json::<OracleCapture>(&path, "an oracle capture")?.ok_or_else(|| {
            PipelineError::InvalidOption(format!("there is no capture {}", path.display()))
        })?;
        if !capture_is_of(
            &capture,
            &self.options.view_url,
            self.options.capture_view.as_deref(),
        ) {
            return Err(PipelineError::InvalidOption(format!(
                "the capture {} is of another view",
                path.display()
            )));
        }
        if capture.source.view_url != self.options.view_url {
            self.say(&format!(
                "judge on the capture of {}, kept by the batch for this workbook",
                capture.source.view_url
            ));
        }
        if let Some(evidence) = &self.options.evidence {
            self.evidence = Some(read_evidence(evidence, &capture)?);
        }
        if let Some(hovers) = self.options.hovers.clone()
            && self.options.evidence.as_ref() != Some(&hovers)
        {
            // Not refused: without its hovers the layer-null rule judges nothing it would
            // have confirmed, which is the stricter outcome.
            match read_evidence(&hovers, &capture) {
                Ok(read) => self.hovers = Some(read),
                Err(e) => self.say(&format!(
                    "warning: the layer-null rule has no hovers to decide by: {e}"
                )),
            }
        }
        // A capture with failures is not refused: G1 decides per worksheet which of them it
        // tolerates, and each scenario's score counts them (`ScenarioScore::capture_failures`).
        self.record("capture", started, ran, reason);
        if path == cached {
            self.wrote(artifact::CAPTURE, &cached);
        }
        Ok((capture, path))
    }

    fn lakehouse_id(&mut self) -> Result<Option<String>, PipelineError> {
        let item = self
            .clients
            .fabric
            .find_item(
                &self.options.workspace_id,
                "Lakehouse",
                &self.options.lakehouse_name,
            )
            .map_err(|e| self.redactor.error(e))
            .map_err(PipelineError::fabric("find the lakehouse"))?;
        if let Some(item) = &item {
            self.redactor.add(&item.id, "<lakehouse-id>");
        }
        Ok(item.map(|i| i.id))
    }

    /// The tables of `names` whose Delta log OneLake holds (see [`stage::logged_tables`]): the
    /// witness that a table is there, since the Lakehouse tables API can follow OneLake by
    /// minutes.
    fn logged_tables(
        &self,
        lakehouse_id: &str,
        names: &[&str],
    ) -> Result<Vec<String>, PipelineError> {
        stage::logged_tables(&self.clients.onelake, lakehouse_id, names)
            .map_err(|e| self.redactor.error(e))
            .map_err(PipelineError::fabric("read the tables' Delta logs"))
    }

    /// The staged tables of a staging result whose Delta log OneLake holds.
    fn logged_staged_tables(
        &self,
        lakehouse_id: &str,
        result: &StagingResult,
    ) -> Result<Vec<String>, PipelineError> {
        let names: Vec<&str> = result
            .tables
            .iter()
            .filter_map(|t| t.delta_table.as_deref())
            .collect();
        self.logged_tables(lakehouse_id, &names)
    }

    /// Whether the lakehouse has schemas, from its properties.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] when that cannot be told: a table's path would be a
    /// guess.
    fn table_layout(&self, lakehouse_id: &str) -> Result<TableLayout, PipelineError> {
        let lakehouse = self
            .clients
            .fabric
            .get_lakehouse(&self.options.workspace_id, lakehouse_id)
            .map_err(|e| self.redactor.error(e))
            .map_err(PipelineError::fabric("read the lakehouse's properties"))?;
        TableLayout::of(&lakehouse).map_err(PipelineError::InvalidOption)
    }

    fn read_lakehouse_json<T: serde::de::DeserializeOwned>(
        &self,
        lakehouse_id: &str,
        path: &str,
        what: &'static str,
    ) -> Result<Option<T>, PipelineError> {
        let bytes = self
            .clients
            .onelake
            .read(lakehouse_id, path)
            .map_err(|e| self.redactor.error(e))
            .map_err(PipelineError::fabric(&format!("read {path}")))?;
        bytes
            .map(|b| serde_json::from_slice(&b))
            .transpose()
            .map_err(|source| PipelineError::Json {
                path: PathBuf::from(path),
                what,
                source,
            })
    }

    /// A document that decides whether a step is current: one that cannot be read as expected
    /// (an earlier format) counts as absent, so the step runs and replaces it.
    fn read_record<T: serde::de::DeserializeOwned>(
        &mut self,
        lakehouse_id: &str,
        path: &str,
        what: &'static str,
    ) -> Result<Option<T>, PipelineError> {
        match self.read_lakehouse_json(lakehouse_id, path, what) {
            Err(PipelineError::Json { .. }) => {
                self.say(&format!("{path} is not {what}; it will be replaced"));
                Ok(None)
            }
            other => other,
        }
    }

    /// The staging result's file under the staging id: `bind.json` in a bound run.
    fn result_path(&self) -> String {
        rfm_fabric::g0::result_path(&self.options.staging_id, self.options.binding.is_some())
    }

    /// Refuses a staging id that names the other kind of copy: a staged copy for a bound run,
    /// a binding for a staged one. One id is one copy, so that a statistics document, a derive
    /// run's owner or a model's tables are never taken from the other kind.
    fn check_copy_kind(&self, lakehouse_id: &str) -> Result<(), PipelineError> {
        let bound = self.options.binding.is_some();
        let other = rfm_fabric::g0::result_path(&self.options.staging_id, !bound);
        let exists = self
            .clients
            .onelake
            .read(lakehouse_id, &other)
            .map_err(|e| self.redactor.error(e))
            .map_err(PipelineError::fabric(&format!("read {other}")))?
            .is_some();
        crate::binding::copy_kind(&self.options.staging_id, bound, &other, exists)
    }

    fn stage_step(&mut self) -> Result<Staged, PipelineError> {
        if self.options.prestaged {
            return self.prestaged();
        }
        if self.options.binding.is_some() {
            return self.bound_step();
        }
        let started = Instant::now();
        let mut options = StageOptions::for_lakehouse(
            self.options.workspace_id.clone(),
            &self.options.lakehouse_name,
        )?;
        options.staging_id = Some(self.options.staging_id.clone());
        options.keep_failed_notebook = self.options.keep_failed_notebooks;
        let (assets, key) = crate::staged_copy::staging_inputs(&self.options.workbook, &options)?;

        let lakehouse_id = self.lakehouse_id()?;
        if let Some(id) = &lakehouse_id {
            // Refuse a model id that belongs to another staging id before staging, not after.
            let path = stage::derive_result_path(&self.options.model_id);
            let derived: Option<DeriveResult> = self.read_record(id, &path, "a derive result")?;
            self.check_owner(derived.as_ref())?;
            self.check_copy_kind(id)?;
        }
        let (current, logged) = match &lakehouse_id {
            Some(id) => {
                let path = self.result_path();
                let current: Option<StagingResult> =
                    self.read_record(id, &path, "a staging result")?;
                let logged = match &current {
                    Some(result) => self.logged_staged_tables(id, result)?,
                    None => Vec::new(),
                };
                (current, logged)
            }
            None => (None, Vec::new()),
        };
        let decision = freshness::staging(
            self.options.force,
            current.as_ref(),
            &self.options.staging_id,
            &key,
            &assets,
            &logged,
        );
        if let (Decision::Skip(reason), Some(lakehouse_id), Some(result)) =
            (&decision, &lakehouse_id, current)
        {
            // The decision to skip evaluated G0 on the recorded result; record the verdict.
            let verdict = rfm_fabric::g0::evaluate(
                &result,
                &assets,
                Some(rfm_fabric::g0::Presence::logged(&logged)),
            );
            self.g0 = Some(g0_outcome(verdict.outcome));
            let path = self.options.out.join("g0.json");
            write_json(&path, &verdict)?;
            self.wrote(artifact::G0, &path);
            self.record("stage", started, false, reason.clone());
            return Ok(Staged {
                lakehouse_id: lakehouse_id.clone(),
                result,
                statistics: None,
                inline_statistics: None,
                layout: TableLayout::Flat,
                located: Vec::new(),
            });
        }
        let reason = match decision {
            Decision::Skip(reason) | Decision::Run(reason) => reason,
        };
        if !self.options.allow_staging {
            return Err(PipelineError::NotStaged {
                staging_id: self.options.staging_id.clone(),
                reason,
            });
        }

        self.say(&format!("stage {} ({reason})", self.options.staging_id));
        options.input_key = Some(key);
        if self.options.allow_statistics {
            // One Spark session for both: the statistics run in the staging notebook, after the
            // copy is staged; the statistics step reads what they wrote, or falls back.
            options.statistics_program = Some(freshness::statistics_key());
        }
        let turn = self.spark_turn("stage", lakehouse_id.as_deref())?;
        options.spark_session.clone_from(&turn.session);
        let progress = &mut *self.progress;
        let report = stage::stage(
            &self.clients.fabric,
            &self.clients.onelake,
            &self.options.workbook,
            &options,
            &mut |line| progress(line),
        )?;
        drop(turn);
        if report.lakehouse_created {
            self.items
                .created(format!("Lakehouse {}", self.options.lakehouse_name));
        }
        self.notebook(
            &report.notebook,
            report.notebook_created,
            report.job.in_session,
            report.notebook_left.as_deref(),
            report.notebook_source.as_deref(),
        )?;
        write_json(&self.options.out.join("stage.json"), &report)?;
        self.wrote(artifact::STAGE, &self.options.out.join("stage.json"));
        self.record_capacity(
            STAGE_CAPACITY_STEP,
            report.job.capacity.as_ref(),
            "the staging job",
        );
        self.g0 = Some(g0_outcome(report.outcome));
        if let Some(verdict) = &report.verdict {
            let path = self.options.out.join("g0.json");
            write_json(&path, verdict)?;
            self.wrote(artifact::G0, &path);
        }
        if report.outcome != rfm_fabric::g0::Outcome::Pass {
            return Err(PipelineError::Staging(format!(
                "G0 did not pass: the outcome is {:?}; {}",
                report.outcome,
                report.problems.join("; ")
            )));
        }
        let lakehouse_id = self.lakehouse_id()?.ok_or_else(|| {
            PipelineError::Staging("the lakehouse is gone after staging".to_owned())
        })?;
        let result = self.read_staging(&lakehouse_id)?;
        self.record("stage", started, true, reason);
        Ok(Staged {
            lakehouse_id,
            result,
            statistics: None,
            inline_statistics: report.statistics_run,
            layout: TableLayout::Flat,
            located: Vec::new(),
        })
    }

    /// The tables a binding names, described by the bind program and checked by G0b (see
    /// [`MigrateOptions::binding`]). The bind program runs when its result is not for the
    /// binding and the tables' current Delta versions; it reads the tables and writes only its
    /// own result document. The run stops when G0b fails.
    fn bound_step(&mut self) -> Result<Staged, PipelineError> {
        let started = Instant::now();
        let binding = self
            .options
            .binding
            .clone()
            .ok_or_else(|| PipelineError::InvalidOption("no binding".to_owned()))?;
        binding.check_for_run(&self.options.staging_id)?;
        // Before any job: the binding must bind what the workbook's connections read.
        let loaded = crate::load(&self.options.workbook)?;
        binding.check(&loaded.workbook)?;
        let lakehouse_id = self
            .lakehouse_id()?
            .ok_or_else(|| PipelineError::NotStaged {
                staging_id: self.options.staging_id.clone(),
                reason: format!(
                    "there is no lakehouse `{}`; a binding reads tables already in it",
                    self.options.lakehouse_name
                ),
            })?;
        let path = stage::derive_result_path(&self.options.model_id);
        let derived: Option<DeriveResult> =
            self.read_record(&lakehouse_id, &path, "a derive result")?;
        self.check_owner(derived.as_ref())?;
        self.check_copy_kind(&lakehouse_id)?;
        let layout = self.table_layout(&lakehouse_id)?;
        let located = binding.locate(&layout)?;
        let paths: Vec<String> = located.iter().map(|l| l.path.clone()).collect();
        let versions =
            rfm_fabric::bind::table_versions(&self.clients.onelake, &lakehouse_id, &paths)
                .map_err(|e| PipelineError::Staging(self.redactor.text(&e.to_string())))?;
        // Listed by path, known from here on by the name the run reads each table as.
        let versions: Vec<rfm_fabric::bind::TableVersion> = located
            .iter()
            .zip(versions)
            .map(|(l, v)| {
                rfm_fabric::bind::TableVersion::new(l.name.clone(), v.version, v.last_modified)
            })
            .collect();
        // Every program of the run reads each table at the version listed here.
        let tables = binding.bind_tables(&loaded.workbook, &located, &versions);
        let key = binding.input_key(&tables, &versions);
        let path = self.result_path();
        let current: Option<StagingResult> =
            self.read_record(&lakehouse_id, &path, "a bind result")?;
        let decision = freshness::bound(
            self.options.force,
            current.as_ref(),
            &binding.binding_id,
            &key,
            &path,
        );
        let (result, ran, reason) = match (decision, current) {
            (Decision::Skip(reason), Some(result)) => (result, false, reason),
            (Decision::Skip(reason) | Decision::Run(reason), _) => {
                if !self.options.allow_staging {
                    return Err(PipelineError::NotStaged {
                        staging_id: self.options.staging_id.clone(),
                        reason,
                    });
                }
                self.say(&format!("bind {} ({reason})", binding.binding_id));
                let mut options = rfm_fabric::bind::BindOptions::new(
                    self.options.workspace_id.clone(),
                    &self.options.lakehouse_name,
                    key,
                )?;
                options.keep_failed_notebook = self.options.keep_failed_notebooks;
                if let Some(timeout) = self.options.bind_timeout {
                    options.job_timeout = timeout;
                }
                let turn = self.spark_turn("bind", Some(&lakehouse_id))?;
                options.spark_session.clone_from(&turn.session);
                let progress = &mut *self.progress;
                let report = rfm_fabric::bind::bind(
                    &self.clients.fabric,
                    &self.clients.onelake,
                    &binding.binding_id,
                    &tables,
                    &options,
                    &mut |line| progress(line),
                )?;
                drop(turn);
                self.notebook(
                    &report.notebook,
                    report.notebook_created,
                    report.job.in_session,
                    report.notebook_left.as_deref(),
                    report.notebook_source.as_deref(),
                )?;
                let out = self.options.out.join("bind.json");
                write_json(&out, &report)?;
                self.wrote(artifact::BIND, &out);
                self.record_capacity(
                    BIND_CAPACITY_STEP,
                    report.job.capacity.as_ref(),
                    "the bind job",
                );
                let result = match (report.passed, report.result) {
                    (true, Some(result)) => result,
                    _ => {
                        return Err(PipelineError::Staging(format!(
                            "the bind program failed: {}",
                            report.problems.join("; ")
                        )));
                    }
                };
                (result, true, reason)
            }
        };
        let (resolved, verdict) =
            crate::binding::resolve(&loaded.workbook, &binding, &result, &versions);
        let out = self.options.out.join("g0b.json");
        write_json(&out, &verdict)?;
        self.wrote(artifact::G0B, &out);
        self.g0 = Some(GateOutcome::NotEvaluable);
        if verdict.outcome != crate::binding::G0bOutcome::Pass {
            let problems: Vec<String> = verdict
                .problems
                .iter()
                .chain(verdict.tables.iter().flat_map(|t| &t.problems))
                .cloned()
                .collect();
            return Err(PipelineError::Staging(format!(
                "G0b did not pass: {}",
                problems.join("; ")
            )));
        }
        self.record("stage", started, ran, reason);
        Ok(Staged {
            lakehouse_id,
            result: resolved,
            statistics: None,
            inline_statistics: None,
            layout,
            located,
        })
    }
    /// The staging result of tables another tool wrote, read as it is (see
    /// [`MigrateOptions::prestaged`]). Every table it names must be in the lakehouse.
    fn prestaged(&mut self) -> Result<Staged, PipelineError> {
        let started = Instant::now();
        let lakehouse_id = self
            .lakehouse_id()?
            .ok_or_else(|| PipelineError::NotStaged {
                staging_id: self.options.staging_id.clone(),
                reason: format!("there is no lakehouse `{}`", self.options.lakehouse_name),
            })?;
        let path = stage::derive_result_path(&self.options.model_id);
        let derived: Option<DeriveResult> =
            self.read_record(&lakehouse_id, &path, "a derive result")?;
        self.check_owner(derived.as_ref())?;
        let result = self.read_staging(&lakehouse_id)?;
        let logged = self.logged_staged_tables(&lakehouse_id, &result)?;
        let missing: Vec<&str> = result
            .tables
            .iter()
            .filter_map(|t| t.delta_table.as_deref())
            .filter(|t| !logged.iter().any(|l| l == t))
            .collect();
        if !missing.is_empty() {
            return Err(PipelineError::NotStaged {
                staging_id: self.options.staging_id.clone(),
                reason: format!("OneLake holds no Delta log for {}", missing.join(", ")),
            });
        }
        self.g0 = Some(GateOutcome::NotEvaluable);
        self.record(
            "stage",
            started,
            false,
            "prestaged: the staging result is used as it is; no extract describes these tables, \
             so G0 is not evaluable"
                .to_owned(),
        );
        Ok(Staged {
            lakehouse_id,
            result,
            statistics: None,
            inline_statistics: None,
            layout: TableLayout::Flat,
            located: Vec::new(),
        })
    }

    /// Keeps the staged copy the run plans on ([`artifact::STAGED_COPY`]): what a later plan on
    /// this machine reads (`run --fixture-only --statistics`).
    fn write_staged_copy(&mut self, staged: &Staged) -> Result<(), PipelineError> {
        let copy = StagedCopy::new(staged.result.clone(), staged.statistics.clone());
        let path = self.options.out.join(STAGED_COPY_FILE);
        let mut text =
            serde_json::to_string_pretty(&copy).map_err(|source| PipelineError::Json {
                path: path.clone(),
                what: "serializable",
                source,
            })?;
        text.push('\n');
        write_text(&path, &self.redactor.text(&text))?;
        self.wrote(artifact::STAGED_COPY, &path);
        Ok(())
    }

    /// Reads the statistics of the staged copy, and computes them when they are not current and
    /// the run may. When it may not, the step is recorded as `missing` and the statistics the
    /// lakehouse holds for this staging run (an earlier program's) are used as far as they go.
    ///
    /// When this run staged, the staging session computed them already: the step reads what it
    /// wrote and skips, and falls back to the separate notebook only when that run failed.
    ///
    /// The keys of the workbook's relationships are counted as well
    /// ([`crate::offline::counted_relationships`]); the staging session does not count them, so
    /// a workbook with relationships runs the separate notebook once after it is staged.
    fn statistics_step(
        &mut self,
        mut staged: Staged,
        loaded: &Loaded,
    ) -> Result<Staged, PipelineError> {
        let started = Instant::now();
        let program = freshness::statistics_key();
        let tables = staged_tables(&staged.result);
        let relationships = counted_relationships(
            &loaded.resolution.model,
            &self.names_on(loaded, &tables),
            &tables,
        );
        let needed: Vec<String> = relationships.iter().map(|(id, _)| id.clone()).collect();
        let path = statistics::statistics_path_of(&self.options.staging_id, staged.result.bound);
        let current: Option<Statistics> =
            self.read_record(&staged.lakehouse_id, &path, "a statistics document")?;
        let allowed = self.options.allow_statistics;
        let inline = staged.inline_statistics.as_deref().map(|id| {
            let run = current
                .as_ref()
                .filter(|d| d.is_for(&staged.result))
                .and_then(|d| {
                    d.runs
                        .iter()
                        .rev()
                        .find(|r| r.run_id.as_deref() == Some(id))
                });
            (id.to_owned(), run.map(|r| (r.status.clone(), r.seconds)))
        });
        let decision = freshness::statistics(
            self.options.force && allowed && inline.is_none(),
            current.as_ref(),
            &staged.result,
            &program,
            &needed,
        );
        let reason = match decision {
            Decision::Skip(reason) => {
                let reason = match &inline {
                    Some((id, Some((status, seconds)))) if status == "succeeded" => format!(
                        "computed in the staging session (statistics run {id}{})",
                        seconds.map(|s| format!(", {s:.1} s")).unwrap_or_default()
                    ),
                    _ => reason,
                };
                self.record(STATISTICS_STEP, started, false, reason);
                staged.statistics = current;
                return Ok(staged);
            }
            Decision::Run(reason) => match &inline {
                Some((id, run)) => format!(
                    "the staging session's statistics run {id} {}; {reason}",
                    match run {
                        Some((status, _)) => format!("ended {status}"),
                        None => "left no record".to_owned(),
                    }
                ),
                None => reason,
            },
        };
        if !allowed {
            staged.statistics = current.filter(|s| s.is_for(&staged.result));
            let reason = not_computed(
                &reason,
                staged.statistics.is_some(),
                staged.result.bound,
                &self.options.statistics_command,
            );
            self.say(&format!(
                "warning: the statistics are not current ({reason})"
            ));
            self.steps.insert(
                STATISTICS_STEP.to_owned(),
                StepRecord {
                    status: "missing",
                    seconds: seconds(started),
                    reason,
                },
            );
            return Ok(staged);
        }

        self.say(&format!(
            "statistics of {} ({reason})",
            self.options.staging_id
        ));
        let mut options = StatisticsOptions::new(
            self.options.workspace_id.clone(),
            &self.options.lakehouse_name,
            program,
        )?;
        options.keep_failed_notebook = self.options.keep_failed_notebooks;
        options.relationships = relationships
            .into_iter()
            .map(|(id, keys)| {
                let end = |e: rfm_plan::KeyValues| KeyExpressions::new(e.delta_table, e.parts);
                RelationshipKeys::new(id, end(keys.first), end(keys.second))
            })
            .collect();
        let turn = self.spark_turn("statistics", Some(&staged.lakehouse_id))?;
        options.spark_session.clone_from(&turn.session);
        let progress = &mut *self.progress;
        let report = statistics::compute(
            &self.clients.fabric,
            &self.clients.onelake,
            &staged.result,
            &options,
            &mut |line| progress(line),
        )?;
        drop(turn);
        self.notebook(
            &report.notebook,
            report.notebook_created,
            report.job.in_session,
            report.notebook_left.as_deref(),
            report.notebook_source.as_deref(),
        )?;
        let out = self.options.out.join("statistics.json");
        write_json(&out, &report)?;
        self.wrote(artifact::STATISTICS, &out);
        self.record_capacity(
            STATISTICS_CAPACITY_STEP,
            report.job.capacity.as_ref(),
            "the statistics job",
        );
        if !report.passed {
            return Err(PipelineError::Staging(format!(
                "the statistics program failed: {}",
                report.problems.join("; ")
            )));
        }
        self.record(STATISTICS_STEP, started, true, reason);
        staged.statistics = report.statistics;
        Ok(staged)
    }

    fn read_staging(&self, lakehouse_id: &str) -> Result<StagingResult, PipelineError> {
        let path = self.result_path();
        let result: StagingResult = self
            .read_lakehouse_json(lakehouse_id, &path, "a staging result")?
            .ok_or_else(|| PipelineError::Staging(format!("there is no {path}")))?;
        if result.staging_id != self.options.staging_id {
            return Err(PipelineError::Staging(format!(
                "{path} is for staging id `{}`",
                result.staging_id
            )));
        }
        Ok(result)
    }

    /// The reading of Tableau's clock when the capture was taken, in the first candidate time
    /// zone; `None` without one.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] when the capture's time is not an RFC 3339 instant.
    fn capture_clock(&self, capture: &OracleCapture) -> Result<Option<Clock>, PipelineError> {
        let Some(&zone) = self.options.time_zones.first() else {
            return Ok(None);
        };
        let at = &capture.provenance.captured_at;
        Clock::at(at, zone).map(Some).ok_or_else(|| {
            PipelineError::InvalidOption(format!(
                "the capture's time `{at}` is not an RFC 3339 instant"
            ))
        })
    }

    /// [`clock_holds`] under the run's options.
    fn clock_undecided(
        &self,
        model: &rfm_ir::semantic::SemanticModel,
        names: &NameMap,
        capture: &OracleCapture,
        plan: &DataPlan,
    ) -> BTreeMap<String, ClockHold> {
        let base = PlanOptions {
            deviation: self.options.deviation,
            clock: None,
            grouping: self.options.grouping,
            // Only queries and totals are compared.
            finishing: FinishingColumns::None,
        };
        let clock = ClockCandidates {
            at: &capture.provenance.captured_at,
            zones: &self.options.time_zones,
            window: self.options.clock_window,
        };
        clock_holds(model, names, plan, &base, &self.options.experiments, &clock)
    }
    /// The names the workbook is planned on: its data sources bound to `tables` (the bound ones
    /// to the tables the binding gives them), on a staged copy whose statistics the run's
    /// statistics command computes.
    fn names_on(&self, loaded: &Loaded, tables: &[rfm_plan::StagedTable]) -> NameMap {
        let bound = self
            .options
            .binding
            .as_ref()
            .map(crate::binding::Binding::data_source_names)
            .unwrap_or_default();
        NameMap::from_tables(&loaded.workbook, tables, &bound)
            .on_staged_copy(&self.options.statistics_command)
    }

    /// Plans every scenario and writes each one's plan and diagnostics; returns the plans and the
    /// physical design the run derives and deploys: the union of the scenarios' designs (and the
    /// saved state's, with templates), with the finishing columns of every scenario added once.
    fn plan(
        &mut self,
        loaded: &Loaded,
        capture: &OracleCapture,
        staged: &Staged,
        scenarios: &[String],
    ) -> Result<(Vec<Planned>, Vec<PhysicalDesign>), PipelineError> {
        let mut tables = staged_tables(&staged.result);
        if let Some(statistics) = &staged.statistics {
            with_statistics(&mut tables, statistics);
        }
        let mut names = self.names_on(loaded, &tables);
        if let Some(statistics) = &staged.statistics {
            with_key_counts(&mut names, &loaded.resolution.model, &tables, statistics);
        }
        // The finishing columns are added once, to the run's design, after every scenario is
        // planned (`rfm_plan::add_finishing_jointly`).
        let options = PlanOptions {
            deviation: self.options.deviation,
            clock: self.capture_clock(capture)?,
            grouping: self.options.grouping,
            finishing: FinishingColumns::None,
        };
        // A scenario writes the saved state's inputs, including those of competing actions.
        // Keep its static Measure Names lists too: a sheet showing nothing still has a control to judge.
        let saved = rfm_plan::plan_with(
            &loaded.resolution.model,
            &names,
            &options,
            &self.options.experiments,
        )
        .plan;
        let saved_measure_controls = Arc::new(
            saved
                .worksheets
                .into_iter()
                .filter_map(|sheet| {
                    let control = sheet.controls.into_iter().find(|c| c.measures.is_some())?;
                    Some((sheet.worksheet, control))
                })
                .collect(),
        );
        let mut used = BTreeSet::new();
        let mut planned = Vec::new();
        let mut models = Vec::new();
        let context = crate::scenario::CaptureContext::new(Some(capture), &saved.actions);
        for scenario in scenarios {
            let captured = capture.scenario(scenario);
            let model = match captured {
                Some(captured) => crate::scenario::apply_capture_with(
                    &loaded.resolution.model,
                    &loaded.workbook,
                    &saved.inputs,
                    captured,
                    &context,
                    self.options.deviation,
                ),
                None => crate::scenario::apply_inputs_with(
                    &loaded.resolution.model,
                    &loaded.workbook,
                    &saved.inputs,
                    scenario,
                    &[],
                    None,
                    self.options.deviation,
                ),
            }
            .map_err(|source| PipelineError::Scenario {
                id: scenario.clone(),
                source,
            })?
            .model;
            // The plan and its checks decide the names of derived columns once.
            let (planning, clock_undecided, conformance) = rfm_plan::sharing_names(|| {
                let planning =
                    rfm_plan::plan_with(&model, &names, &options, &self.options.experiments);
                let clock_undecided = self.clock_undecided(&model, &names, capture, &planning.plan);
                // The states each module of the saved state is checked under, with the planner's
                // query for each: what the app gates hold the generated modules to.
                let conformance = (scenario == DEFAULT_SCENARIO).then(|| {
                    let rules = (&options, &self.options.experiments);
                    let cases =
                        rfm_plan::template::conformance(&model, &names, rules, &planning.plan, &[]);
                    let fused = rfm_plan::template::fused_conformance(
                        &model,
                        &names,
                        rules,
                        &planning.plan,
                        &[],
                    );
                    // The requests as the app sends them.
                    let requests = rfm_plan::requests::request_conformance(
                        &model,
                        &names,
                        rules,
                        &rfm_plan::requests::app_requests(&planning.plan),
                        &[],
                    );
                    (cases, fused, requests)
                });
                (planning, clock_undecided, conformance)
            });
            let plan = planning.plan;
            let dir = self
                .options
                .out
                .join("scenarios")
                .join(unique_slug(scenario, &mut used));
            write_json(&dir.join("diagnostics.json"), &planning.diagnostics)?;
            let wrote_conformance = conformance.is_some();
            if let Some((conformance, (fused, fused_excess), (requests, request_excess))) =
                conformance
            {
                // The file `migrate plan --out` writes.
                let path = dir.join("conformance.json");
                let text = rfm_plan::conformance::artifact(
                    conformance,
                    (fused, &fused_excess),
                    (requests, &request_excess),
                )
                .and_then(|file| rfm_plan::conformance::text(&file))
                .map_err(|source| PipelineError::Json {
                    path: path.clone(),
                    what: "serializable",
                    source,
                })?;
                write_text(&path, &text)?;
            }
            let artifacts = [
                (artifact::PLAN, "plan.json"),
                (artifact::DIAGNOSTICS, "diagnostics.json"),
            ]
            .into_iter()
            .chain(wrote_conformance.then_some((artifact::CONFORMANCE, "conformance.json")))
            .map(|(name, file)| {
                (
                    name.to_owned(),
                    relative(&self.options.out, &dir.join(file)),
                )
            })
            .collect();
            let (requests, request_groups) = (plan.requests.clone(), plan.fused.clone());
            planned.push(Planned {
                scenario: scenario.clone(),
                dir,
                plan,
                clock_undecided,
                artifacts,
                rendered: BTreeMap::new(),
                rendered_fused: Vec::new(),
                requests,
                request_groups,
                rendered_domains: BTreeMap::new(),
                saved_measure_controls: Arc::clone(&saved_measure_controls),
            });
            models.push(model);
        }
        let saved = match self.options.templates {
            Some(templates) => {
                Some(self.render_templates(loaded, capture, &names, templates, &mut planned)?)
            }
            None => None,
        };
        let mut merged = designs::merge(
            planned
                .iter()
                .map(|p| p.plan.designs.as_slice())
                .chain(saved.iter().map(|s| s.designs.as_slice())),
        )
        .map_err(|e| PipelineError::InvalidOption(format!("the scenarios disagree: {e}")))?;
        {
            let mut plans: Vec<(&rfm_ir::semantic::SemanticModel, &mut DataPlan)> = models
                .iter()
                .zip(planned.iter_mut())
                .map(|(model, p)| (model, &mut p.plan))
                .collect();
            rfm_plan::add_finishing_jointly(
                &names,
                self.options.finishing,
                &mut plans,
                &saved.iter().collect::<Vec<_>>(),
                &mut merged,
            );
        }
        designs::name_model_tables(
            &mut merged,
            &self.options.staging_id,
            &self.options.model_id,
            self.options.binding.is_some(),
        );
        if self.options.binding.is_some() {
            crate::binding::Binding::refuse_overwrite(
                &staged.located,
                &staged.layout,
                merged
                    .iter()
                    .flat_map(|d| &d.tables)
                    .map(|t| t.delta_table.as_str()),
            )?;
        }
        for p in &mut planned {
            // Each scenario's plan holds the design the run deploys, which its hand-offs name.
            p.plan.designs.clone_from(&merged);
            write_json(&p.dir.join("plan.json"), &p.plan)?;
            // The hand-off of each blocked worksheet, as `migrate plan --out` writes it.
            for sheet in &p.plan.worksheets {
                if let Some(text) = rfm_plan::remainder::render(sheet) {
                    let file = format!("{}.md", rfm_plan::names::slug(&sheet.name));
                    write_text(&p.dir.join("remainder").join(file), &text)?;
                }
            }
        }
        Ok((planned, merged))
    }

    /// Plans the saved state once and renders each worksheet's module with each scenario's
    /// parameter values and filter inputs' states (or, for [`Templates::RenderOtherState`], the next scenario's; for
    /// [`Templates::RenderOtherVariant`], the next scenario's variant with the scenario's
    /// values). Writes each scenario's rendered states to `template-states.json`. Returns the
    /// saved state's plan, whose designs the rendered queries read.
    fn render_templates(
        &mut self,
        loaded: &Loaded,
        capture: &OracleCapture,
        names: &NameMap,
        templates: Templates,
        planned: &mut [Planned],
    ) -> Result<DataPlan, PipelineError> {
        let options = PlanOptions {
            deviation: self.options.deviation,
            clock: self.capture_clock(capture)?,
            grouping: self.options.grouping,
            finishing: FinishingColumns::None,
        };
        let saved = rfm_plan::plan(&loaded.resolution.model, names, &options).plan;
        let base = saved.clone();
        let mut models = Vec::new();
        let context = crate::scenario::CaptureContext::new(Some(capture), &saved.actions);
        for p in planned.iter() {
            let captured = capture.scenario(&p.scenario);
            let applied = match captured {
                Some(captured) => crate::scenario::apply_capture_with(
                    &loaded.resolution.model,
                    &loaded.workbook,
                    &saved.inputs,
                    captured,
                    &context,
                    self.options.deviation,
                ),
                None => crate::scenario::apply_inputs_with(
                    &loaded.resolution.model,
                    &loaded.workbook,
                    &saved.inputs,
                    &p.scenario,
                    &[],
                    None,
                    self.options.deviation,
                ),
            }
            .map_err(|source| PipelineError::Scenario {
                id: p.scenario.clone(),
                source,
            })?;
            // A step rewriting only worksheets that have no module in the saved state changes
            // nothing rendered: those worksheets are not run from templates.
            let unmodelled = |i: &usize| {
                applied.rewritten_targets.get(i).is_some_and(|targets| {
                    targets.iter().all(|t| {
                        base.worksheets
                            .iter()
                            .all(|w| w.worksheet != *t || w.module.is_none())
                    })
                })
            };
            if let Some(step) = applied
                .rewritten
                .iter()
                .find(|i| !unmodelled(i))
                .and_then(|&i| captured?.steps.get(i))
            {
                return Err(PipelineError::InvalidOption(format!(
                    "scenario `{}` has a step ({}) a query module has no input for: only \
                     parameter steps and filter steps on a filter control's filters can be \
                     rendered",
                    p.scenario,
                    step.op()
                )));
            }
            models.push(applied);
        }
        let n = planned.len();
        for (i, p) in planned.iter_mut().enumerate() {
            let source = match templates {
                Templates::Render => i,
                Templates::RenderOtherState | Templates::RenderOtherVariant => (i + 1) % n,
            };
            let mut states = BTreeMap::new();
            for w in &base.worksheets {
                let (Some(query), Some(module)) = (&w.query, &w.module) else {
                    continue;
                };
                // The planner's query in this state against the saved plan's designs: a derived
                // column is named once, for the first state that defines it, so a plan of the
                // scenario alone can name the same column otherwise.
                let under = rfm_plan::plan_under(
                    &models[i].model,
                    names,
                    &options,
                    &self.options.experiments,
                    &saved,
                    &w.worksheet,
                );
                let own = under
                    .as_ref()
                    .and_then(|own| own.query.as_ref())
                    .map(|q| rfm_plan::dax::query_with(q, options.deviation));
                let inputs = &base.inputs;
                let rendered =
                    template_query(inputs, module, &models[i], &models[source], templates)
                        .map_err(|error| error.to_string())
                        .and_then(|TemplateRendering { state, answer }| {
                            states.insert(w.name.clone(), state);
                            match answer {
                                TemplateAnswer::ShowsNothing => {
                                    if templates == Templates::Render
                                        && !under
                                            .as_ref()
                                            .and_then(|p| p.nothing.as_ref())
                                            .is_some_and(|nothing| {
                                                nothing.reason
                                                    == rfm_ir::plan::NothingReason::NoMeasureTicked
                                            })
                                    {
                                        return Err("rendered in this state, the module shows \
                                            nothing but its scenario plan does not"
                                            .to_owned());
                                    }
                                    Ok(TemplateAnswer::ShowsNothing)
                                }
                                TemplateAnswer::Query((variant, text)) => {
                                    if templates == Templates::Render
                                        && !matches!(&own, Some(Ok(own)) if *own == text)
                                    {
                                        return Err(
                                            "rendered in this state, the module is not the \
                                            scenario's planned query"
                                                .to_owned(),
                                        );
                                    }
                                    let mut query = Box::new(query.clone());
                                    query.result = variant;
                                    Ok(TemplateAnswer::Query((text, query)))
                                }
                            }
                        });
                p.rendered.insert(w.name.clone(), rendered);
                for control in &w.controls {
                    let Some(domain) = &control.module else {
                        continue;
                    };
                    // The planner's domain query in this state, which the module must render.
                    let own = under
                        .as_ref()
                        .and_then(|u| u.controls.iter().find(|c| c.filter == control.filter))
                        .and_then(|c| c.query.as_ref())
                        .map(|q| rfm_plan::dax::query_with(&q.plan, options.deviation));
                    let rendered =
                        template_query(inputs, domain, &models[i], &models[source], templates)
                            .map_err(|error| error.to_string())
                            .and_then(|rendering| {
                                let TemplateAnswer::Query((_, text)) = rendering.answer else {
                                    return Err("a query-backed domain module has no query in \
                                        this state"
                                        .to_owned());
                                };
                                if templates == Templates::Render
                                    && !matches!(&own, Some(Ok(own)) if *own == text)
                                {
                                    return Err("rendered in this state, the domain module is \
                                                not the scenario's planned domain query"
                                        .to_owned());
                                }
                                Ok(text)
                            });
                    p.rendered_domains
                        .insert((w.name.clone(), control.filter.clone()), rendered);
                }
            }
            let path = p.dir.join("template-states.json");
            write_json(&path, &states)?;
            let mut fused_states = BTreeMap::new();
            for f in &base.fused {
                let Some(module) = &f.module else {
                    continue;
                };
                let rendered = fused_template_query(
                    &base.inputs,
                    module,
                    &models[i],
                    &models[source],
                    templates,
                )
                .and_then(|(state, variant)| {
                    let shown: Option<Vec<&str>> = variant.as_ref().map(|(_, _, members)| {
                        members
                            .iter()
                            .filter_map(|m| {
                                base.worksheets
                                    .iter()
                                    .find(|w| w.worksheet == m.worksheet)
                                    .map(|w| w.name.as_str())
                            })
                            .collect()
                    });
                    fused_states.insert(
                        f.name.clone(),
                        serde_json::json!({ "state": state, "members": shown }),
                    );
                    if templates == Templates::Render {
                        // The planner's fused query for the state, against the saved plan's
                        // designs: the rendering must be it, text and members.
                        let own = rfm_plan::fused_under(
                            &loaded.resolution.model,
                            names,
                            (&options, &self.options.experiments),
                            &saved,
                            f,
                            &state,
                        )?;
                        let own = match own {
                            Some(q) => Some((
                                rfm_plan::dax::query_with(&q.query, options.deviation)
                                    .map_err(|e| e.to_string())?,
                                q.members,
                            )),
                            None => None,
                        };
                        let same = match (&own, &variant) {
                            (None, None) => true,
                            (Some((own, own_members)), Some((text, _, members))) => {
                                own == text && own_members == members
                            }
                            _ => false,
                        };
                        if !same {
                            return Err("rendered in this state, the fused module is not the \
                                        planner's fused query"
                                .to_owned());
                        }
                    }
                    Ok(variant.map(|(text, result, members)| {
                        let mut fused = f.clone();
                        fused.query.result = result;
                        fused.members = members;
                        fused.module = None;
                        (text, fused)
                    }))
                });
                p.rendered_fused.push((f.name.clone(), rendered));
            }
            write_json(&p.dir.join("template-fused.json"), &fused_states)?;
            p.requests.clone_from(&base.requests);
            p.request_groups.clone_from(&base.fused);
        }
        Ok(base)
    }

    /// The chosen worksheet names; every visible worksheet when none is chosen.
    fn chosen_worksheets(&self, planned: &[Planned]) -> Result<BTreeSet<String>, PipelineError> {
        let visible: Vec<&str> = planned
            .first()
            .map(|p| p.plan.worksheets.iter().map(|w| w.name.as_str()).collect())
            .unwrap_or_default();
        if self.options.worksheets.is_empty() {
            return Ok(visible.iter().map(|&n| n.to_owned()).collect());
        }
        let mut chosen = BTreeSet::new();
        for name in &self.options.worksheets {
            if !visible.contains(&name.as_str()) {
                return Err(PipelineError::InvalidOption(format!(
                    "the workbook has no visible worksheet `{name}`; it has: {}",
                    visible.join(", ")
                )));
            }
            chosen.insert(name.clone());
        }
        Ok(chosen)
    }

    /// Refuses (unless forced) a model id whose model tables were derived from another staging
    /// id.
    fn check_owner(&self, derived: Option<&DeriveResult>) -> Result<(), PipelineError> {
        match freshness::other_owner(derived, &self.options.staging_id) {
            Some(owner) if !self.options.force => Err(PipelineError::InvalidOption(format!(
                "the model id `{}` holds model tables derived from staging id `{owner}`; choose \
                 another model id, or pass --force to replace them",
                self.options.model_id
            ))),
            _ => Ok(()),
        }
    }

    fn derive_step(
        &mut self,
        designs: &[PhysicalDesign],
        staged: &Staged,
    ) -> Result<String, PipelineError> {
        let started = Instant::now();
        let dir = self.options.out.join("derive");
        std::fs::create_dir_all(&dir).map_err(PipelineError::io("create", &dir))?;
        let (tables, seeds) = derive_tables(designs, self.options.deviation)?;
        for table in &tables {
            let file = dir.join(format!("{}.sql", rfm_plan::names::slug(&table.table)));
            write_text(&file, &table.sql)?;
            self.wrote(artifact::SQL, &dir);
        }
        let key = derive_input_key(
            &self.options.staging_id,
            staged.result.run_id.as_deref().unwrap_or_default(),
            &self.options.model_id,
            &tables,
            &seeds,
        );
        let path = stage::derive_result_path(&self.options.model_id);
        let current: Option<DeriveResult> =
            self.read_record(&staged.lakehouse_id, &path, "a derive result")?;
        self.check_owner(current.as_ref())?;
        let logged = match &current {
            Some(_) => freshness::logged_model_tables(&staged.layout, &tables, |paths| {
                self.logged_tables(&staged.lakehouse_id, paths)
            })?,
            None => Vec::new(),
        };
        let reason =
            match freshness::derive(self.options.force, current.as_ref(), &key, &tables, &logged) {
                Decision::Skip(reason) => {
                    self.record("derive", started, false, reason);
                    if let Some(c) = &current {
                        self.unheld_dates = unheld_dates(&c.tables);
                        self.geocoded = geocoded(&c.tables);
                    }
                    return Ok(current.and_then(|c| c.run_id).unwrap_or_default());
                }
                Decision::Run(reason) => reason,
            };

        self.say(&format!("derive {} tables ({reason})", tables.len()));
        let mut options = DeriveOptions::new(
            self.options.workspace_id.clone(),
            &self.options.lakehouse_name,
            self.options.staging_id.clone(),
            tables,
        )?;
        options.model_id.clone_from(&self.options.model_id);
        options.input_key = Some(key);
        options.seeds = seeds;
        // A bound table is read at the version its bind result recorded; a staged copy has none.
        options.versions = staged
            .result
            .tables
            .iter()
            .filter_map(|t| Some((t.delta_table.clone()?, t.version?)))
            .collect();
        // A bound table in a lakehouse with schemas is read from its path; the model tables
        // are written in the default schema.
        options.sources = staged
            .result
            .tables
            .iter()
            .filter_map(|t| Some((t.delta_table.clone()?, t.path.clone()?)))
            .collect();
        options.table_schema = staged.layout.model_schema().map(str::to_owned);
        options.keep_failed_notebook = self.options.keep_failed_notebooks;
        if let Some(timeout) = self.options.derive_timeout {
            options.job_timeout = timeout;
        }
        let turn = self.spark_turn("derive", Some(&staged.lakehouse_id))?;
        options.spark_session.clone_from(&turn.session);
        let progress = &mut *self.progress;
        let report = stage::derive(
            &self.clients.fabric,
            &self.clients.onelake,
            &options,
            &mut |line| progress(line),
        )?;
        drop(turn);
        self.notebook(
            &report.notebook,
            report.notebook_created,
            report.job.in_session,
            report.notebook_left.as_deref(),
            report.notebook_source.as_deref(),
        )?;
        write_json(&self.options.out.join("derive.json"), &report)?;
        self.wrote(artifact::DERIVE, &self.options.out.join("derive.json"));
        self.record_capacity(
            DERIVE_CAPACITY_STEP,
            report.job.capacity.as_ref(),
            "the derive job",
        );
        if !report.passed {
            let mut problems = report.problems.clone();
            problems.extend(
                report
                    .tables
                    .iter()
                    .filter(|t| t.status != "succeeded")
                    .map(|t| {
                        format!(
                            "{}: {}",
                            t.table,
                            t.error
                                .as_ref()
                                .map_or_else(|| t.status.clone(), |e| e.message.clone())
                        )
                    }),
            );
            return Err(PipelineError::Derive(
                self.redactor.text(&problems.join("; ")),
            ));
        }
        self.record("derive", started, true, reason);
        self.unheld_dates = unheld_dates(&report.tables);
        self.geocoded = geocoded(&report.tables);
        let findings: Vec<String> = self
            .geocoded
            .iter()
            .filter_map(|c| {
                let finding = c.finding.as_ref()?;
                Some(format!("finding: {}.{}: {finding}", c.table, c.column))
            })
            .collect();
        for finding in &findings {
            self.say(finding);
        }
        Ok(report.run_id)
    }

    fn model_step(
        &mut self,
        loaded: &Loaded,
        designs: &[PhysicalDesign],
        lakehouse_id: &str,
        schema: Option<&str>,
        derive_run: &str,
    ) -> Result<String, PipelineError> {
        let started = Instant::now();
        let (clients, options) = (self.clients, self.options);
        let source = DirectLakeSource {
            workspace_id: options.workspace_id.clone(),
            lakehouse_id: lakehouse_id.to_owned(),
        };
        let files = model_definition(
            &loaded.workbook.id,
            designs,
            &options.model_name,
            source,
            schema,
        )?;
        let dir = options.out.join("model");
        for file in &files {
            write_text(&dir.join(&file.path), &self.redactor.text(&file.content))?;
        }
        self.wrote(artifact::TMDL, &dir);
        let tmdl_key = freshness::tmdl_key(&files);
        self.content_key = reuse::content_key(&tmdl_key, derive_run);
        let existing = clients
            .fabric
            .find_item(&options.workspace_id, SEMANTIC_MODEL, &options.model_name)
            .map_err(|e| self.redactor.error(e))
            .map_err(PipelineError::fabric("find the semantic model"))?;
        if let Some(item) = &existing {
            self.redactor.add(&item.id, "<model-id>");
        }
        let marker_path = freshness::marker_path(&options.model_id);
        let marker: Option<ModelMarker> =
            self.read_record(lakehouse_id, &marker_path, "a deployment marker")?;
        let action = freshness::model(
            options.force,
            existing.as_ref().map(|i| i.id.as_str()),
            marker.as_ref(),
            &options.model_name,
            &tmdl_key,
            derive_run,
        );
        let model_item = format!("{SEMANTIC_MODEL} {}", options.model_name);
        if existing.is_none() {
            self.items.created(model_item.clone());
        }
        self.items.left(model_item);
        let (item_id, reason) = match action {
            ModelAction::Skip(reason) => {
                self.record("model", started, false, reason);
                return Ok(existing.map(|i| i.id).unwrap_or_default());
            }
            ModelAction::Refresh(reason) => {
                let item_id = existing.map(|i| i.id).unwrap_or_default();
                self.say(&format!("refresh {} ({reason})", options.model_name));
                let outcome = self.refresh_until_readable(&item_id, None)?;
                self.write_report("refresh.json", &outcome)?;
                self.wrote(artifact::REFRESH, &options.out.join("refresh.json"));
                (item_id, reason)
            }
            ModelAction::Deploy(reason) => {
                self.say(&format!("deploy {} ({reason})", options.model_name));
                let definition = model::definition(&files);
                // Deploy without the refresh, then refresh until Direct Lake reads the tables,
                // recreating the model while it cannot.
                let mut report = model::deploy(
                    &clients.fabric,
                    &clients.powerbi,
                    &options.workspace_id,
                    &options.model_name,
                    &definition,
                    false,
                )
                .map_err(|e| e.redacted(&self.redactor))?;
                self.redactor.add(&report.item_id, "<model-id>");
                let refreshing = Instant::now();
                let item_id = report.item_id.clone();
                let outcome =
                    self.refresh_until_readable(&item_id, Some((&mut report, &definition)))?;
                report.timings.insert(
                    "refresh".to_owned(),
                    u64::try_from(refreshing.elapsed().as_millis()).unwrap_or(u64::MAX),
                );
                report.refresh = Some(outcome);
                self.write_report("deploy.json", &report)?;
                self.wrote(artifact::DEPLOY, &options.out.join("deploy.json"));
                (report.item_id, reason)
            }
        };
        let marker = ModelMarker {
            schema_version: MARKER_VERSION,
            model_id: options.model_id.clone(),
            staging_id: options.staging_id.clone(),
            model: options.model_name.clone(),
            item_id: item_id.clone(),
            tmdl_key,
            derive_run_id: derive_run.to_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&marker).map_err(|source| PipelineError::Json {
            path: PathBuf::from(&marker_path),
            what: "a deployment marker",
            source,
        })?;
        clients
            .onelake
            .upload_bytes(lakehouse_id, &marker_path, &bytes)
            .map_err(|e| self.redactor.error(e))
            .map_err(PipelineError::fabric(&format!("write {marker_path}")))?;
        self.record("model", started, true, reason);
        Ok(item_id)
    }

    /// Refreshes the model until Direct Lake reads its tables (see [`readiness`]), and records
    /// the wait as the [`READABLE_STEP`] step. `deployed` is the report and definition of a
    /// model this run has just created, which is deleted and created again while its refresh
    /// cannot read the tables yet, before any record of its item id is written; an existing
    /// model (`None`) is only ever refreshed again.
    fn refresh_until_readable(
        &mut self,
        item_id: &str,
        deployed: Option<(
            &mut model::DeployReport,
            &rfm_fabric::fabric::ItemDefinition,
        )>,
    ) -> Result<rfm_fabric::powerbi::RefreshOutcome, PipelineError> {
        let started = Instant::now();
        let just_deployed = deployed.is_some();
        let mut refresher = ModelRefresh {
            run: self,
            item_id: item_id.to_owned(),
            deployed,
        };
        match readiness::until_ready(&mut refresher, just_deployed) {
            Ok((outcome, waited)) => {
                self.record_seconds(READABLE_STEP, waited.seconds, waited.reason());
                Ok(outcome)
            }
            Err(RefreshFailure::Failed { error, waited }) => {
                let reason = format!(
                    "the refresh failed with another error than {} after {} not-ready \
                     attempt(s) and {} recreation(s)",
                    readiness::NOT_READY_CODE,
                    waited.not_ready,
                    waited.recreated
                );
                self.record_seconds(READABLE_STEP, waited.seconds, reason);
                Err(PipelineError::Fabric {
                    step: REFRESH_STEP.to_owned(),
                    source: self.redactor.error(error),
                })
            }
            Err(RefreshFailure::Recreate { error, waited }) => {
                let reason = format!("recreating the model failed after {}", waited.tally());
                self.record_seconds(READABLE_STEP, seconds(started), reason);
                Err(error)
            }
            Err(RefreshFailure::NotReady { error, waited }) => {
                let reason = format!("{} and none passed", waited.tally());
                self.record_seconds(READABLE_STEP, seconds(started), reason);
                Err(PipelineError::Fabric {
                    step: format!(
                        "{REFRESH_STEP}: Direct Lake still could not read the source tables \
                         after {} refreshes, {} of them answered by recreating the model, over \
                         {:.0} s ({}, \"source tables either do not exist or access was \
                         denied\"). A newly written table has taken minutes to become readable \
                         (docs/spikes/data-path.md); rerun the same command to resume, which \
                         skips staging and derive. If it persists, check that the derive step \
                         wrote the tables and that the model's owner can read the lakehouse",
                        waited.not_ready,
                        waited.recreated,
                        waited.seconds,
                        readiness::NOT_READY_CODE,
                    ),
                    source: self.redactor.error(error),
                })
            }
        }
    }

    /// Writes a service report with every identifier the run knows redacted.
    fn write_report<T: Serialize>(&self, file: &str, report: &T) -> Result<(), PipelineError> {
        let mut shown = serde_json::to_value(report).map_err(|source| PipelineError::Json {
            path: PathBuf::from(file),
            what: "a report",
            source,
        })?;
        self.redactor.value(&mut shown);
        write_json(&self.options.out.join(file), &shown)
    }

    /// Measures the recorded text as sent, including overrides, after a memory refusal.
    fn read_memory_limit(&mut self, error: &str, path: &Path) -> Option<SheetFailure> {
        match std::fs::read_to_string(path) {
            Ok(text) if !text.is_empty() => SheetFailure::memory_limit(error, &text),
            Ok(_) => None,
            Err(read) => {
                self.say(&format!("could not read the sent query: {read}"));
                None
            }
        }
    }

    /// Queries and gates the chosen worksheets of a scenario; also returns how many results were
    /// reused.
    fn query_scenario(
        &mut self,
        transport: &dyn QueryService,
        capture: &OracleCapture,
        loaded: &Loaded,
        planned: &Planned,
        chosen: &BTreeSet<String>,
    ) -> Result<(ScenarioScore, usize), PipelineError> {
        let mut reused = 0;
        let report = plan_report(&loaded.file_name, &planned.plan);
        let mut used = BTreeSet::new();
        let mut worksheets = Vec::new();
        let mut slugs = BTreeMap::new();
        for (sheet, status) in planned.plan.worksheets.iter().zip(report.worksheets) {
            // Slugs are given in plan order to every worksheet, chosen or not, so that a
            // worksheet's artifacts have one name whatever is chosen.
            let slug = unique_slug(&sheet.name, &mut used);
            slugs.insert(sheet.worksheet.clone(), slug.clone());
            if !chosen.contains(&sheet.name) {
                continue;
            }
            let mut score = SheetScore {
                name: sheet.name.clone(),
                planned: status.planned,
                blockers: status.blockers,
                warnings: status.warnings,
                held: Vec::new(),
                query: None,
                rows: None,
                g1: None,
                geographic: None,
                classes: Vec::new(),
                clock_matched_earlier: None,
                failure: None,
                error: None,
                domains: Vec::new(),
                guards: Vec::new(),
                totals: Vec::new(),
            };
            // A worksheet that shows nothing in this state sends no request: G1 judges the
            // shape Tableau gives it.
            let rendered = planned.rendered.get(&sheet.name);
            let nothing = match rendered {
                Some(Ok(TemplateAnswer::ShowsNothing)) => {
                    Some(rfm_ir::plan::NothingReason::NoMeasureTicked)
                }
                Some(_) => None,
                None => sheet.nothing.as_ref().map(|n| n.reason),
            };
            if let Some(nothing) = nothing {
                score.rows = Some(0);
                let mut report = g1::evaluate_shows_nothing(
                    capture,
                    &planned.scenario,
                    &sheet.name,
                    nothing.as_str(),
                );
                planned.hold_undecided(&mut report);
                if let Err(error) = write_json(
                    &planned.dir.join("g1").join(format!("{slug}.json")),
                    &report,
                ) {
                    score.error = Some(error.to_string());
                }
                score.g1 = Some(report.outcome);
                score.classes = report.classes;
                if self.options.domains
                    && let Some(control) = planned.empty_measure_control(sheet)
                    && let Some(members) = &control.measures
                {
                    let (domain_score, domain_report) = self.static_domain(
                        capture,
                        loaded,
                        (&planned.scenario, sheet),
                        (control, members),
                    );
                    write_json(
                        &planned.dir.join("domains").join(format!("{slug}.json")),
                        &domain_report.into_iter().collect::<Vec<_>>(),
                    )?;
                    score.domains.push(domain_score);
                }
                worksheets.push(score);
                continue;
            }
            let source = if self.options.templates.is_some() {
                match rendered {
                    Some(Ok(TemplateAnswer::Query((text, query)))) => {
                        Some((query.as_ref(), Some(text.as_str())))
                    }
                    Some(Ok(TemplateAnswer::ShowsNothing)) => None,
                    Some(Err(error)) => {
                        score.error = Some(format!("the module does not render: {error}"));
                        None
                    }
                    None if sheet.query.is_some() => {
                        score.error = Some(
                            "planned in the scenario, but not in the saved state: no module"
                                .to_owned(),
                        );
                        None
                    }
                    None => None,
                }
            } else {
                sheet.query.as_ref().map(|query| (query, None))
            };
            if let Some((query, text)) = source {
                let guards = rfm_plan::dax::runtime_guards(query);
                score.guards = guards.iter().map(|g| g.kind).collect();
                match self.query(
                    transport,
                    capture,
                    planned,
                    (query, text),
                    &slug,
                    &mut score,
                ) {
                    Ok(true) => reused += 1,
                    Ok(false) => {}
                    Err(QueryFailure::Error(error)) if SheetFailure::names_memory_limit(&error) => {
                        let path = planned.dir.join("queries").join(format!("{slug}.dax"));
                        if let Some(failure) = self.read_memory_limit(&error, &path) {
                            self.say(&format!("{}: {}", score.name, failure.message()));
                            score.fail(failure);
                        } else {
                            score.error = Some(error);
                        }
                    }
                    Err(QueryFailure::Error(error)) => {
                        match SheetFailure::refusal(&guards, &error) {
                            // The data, not the view, decides this guard: the worksheet is held
                            // back at run by name, neither failed nor passed.
                            Some(SheetFailure::Refused { guard, message })
                                if held_at_run(guard).is_some() =>
                            {
                                self.say(&format!("{}: held at run: {message}", score.name));
                                if let Some(held) = held_at_run(guard) {
                                    score.hold(held, message);
                                }
                            }
                            // A refusal is an outcome of the state, not a blank: G1 fails.
                            Some(failure) => {
                                self.say(&format!("{}: {}", score.name, failure.message()));
                                score.fail(failure);
                            }
                            None => score.error = Some(error),
                        }
                    }
                    Err(QueryFailure::TimedOut(failure)) => {
                        self.say(&format!("{}: {}", score.name, failure.message()));
                        score.fail(failure);
                    }
                }
                if self.options.domains {
                    score.domains =
                        self.domains(transport, capture, loaded, planned, sheet, &slug)?;
                }
                // A rendered scenario's totals are not rendered: only a planned scenario's run.
                if self.options.templates.is_none() {
                    for total in &sheet.totals {
                        if let Some(total_query) = &total.query {
                            let tooltips = self.total_cells(&planned.scenario, &sheet.name);
                            let gated = Gated {
                                capture,
                                worksheet: &sheet.name,
                                worksheet_slug: &slug,
                                sheet: query,
                                tooltips,
                            };
                            score.totals.push(self.query_total(
                                transport,
                                planned,
                                total,
                                total_query,
                                &gated,
                            ));
                        }
                    }
                }
            }
            worksheets.push(score);
        }
        let mut fused = Vec::new();
        if self.options.templates.is_some() {
            // The saved state's groups, rendered for the scenario: a group unfused in its state
            // issues no query of its own (its members' own queries are already scored).
            for (name, rendered) in &planned.rendered_fused {
                let score = match rendered {
                    Ok(Some((text, query))) => self.query_fused(
                        transport,
                        capture,
                        planned,
                        (query, Some(text.as_str())),
                        &slugs,
                        &worksheets,
                    ),
                    Ok(None) => None,
                    Err(error) => {
                        let pairs: Vec<_> = planned
                            .plan
                            .fused
                            .iter()
                            .find(|group| &group.name == name)
                            .into_iter()
                            .flat_map(|group| &group.members)
                            .filter_map(|member| {
                                let plan = planned
                                    .plan
                                    .worksheets
                                    .iter()
                                    .find(|w| w.worksheet == member.worksheet)?;
                                let sheet = worksheets.iter().find(|s| s.name == plan.name)?;
                                Some((plan.name.clone(), sheet.g1))
                            })
                            .collect();
                        let message = format!("the fused module does not render: {error}");
                        self.say(&format!("{name}: {message}"));
                        Some(FusedScore::failed(name, &pairs, message, None))
                    }
                };
                fused.extend(score);
            }
        } else {
            for query in &planned.plan.fused {
                if let Some(score) = self.query_fused(
                    transport,
                    capture,
                    planned,
                    (query, None),
                    &slugs,
                    &worksheets,
                ) {
                    fused.push(score);
                }
            }
        }
        let score = ScenarioScore {
            scenario: planned.scenario.clone(),
            key: reuse::data_key(&self.content_key, &planned.plan)?,
            passed: !worksheets.is_empty()
                && worksheets.iter().all(SheetScore::passed)
                && fused.iter().all(FusedScore::passed),
            worksheets,
            fused,
            requests: Vec::new(),
            capture_failures: g1::capture_failures(capture, &planned.scenario),
        };
        Ok((score, reused))
    }

    /// Runs a fused query once cold and then warm, projects its result on each chosen member,
    /// compares that with the member's own result (fusion conformance), and evaluates the
    /// member's G1 from it. None when no member is chosen.
    fn query_fused(
        &mut self,
        transport: &dyn QueryService,
        capture: &OracleCapture,
        planned: &Planned,
        (fused, text): (&FusedQuery, Option<&str>),
        slugs: &BTreeMap<NodeId, String>,
        scores: &[SheetScore],
    ) -> Option<FusedScore> {
        let members: Vec<(&FusedMember, &WorksheetPlan, &SheetScore, &String)> = fused
            .members
            .iter()
            .filter_map(|m| {
                let plan = planned
                    .plan
                    .worksheets
                    .iter()
                    .find(|w| w.worksheet == m.worksheet)?;
                let score = scores.iter().find(|s| s.name == plan.name)?;
                Some((m, plan, score, slugs.get(&m.worksheet)?))
            })
            .collect();
        if members.is_empty() {
            return None;
        }
        let mut score = FusedScore {
            name: fused.name.clone(),
            query: None,
            rows: None,
            members: Vec::new(),
            error: None,
            failure: None,
        };
        let pairs: Vec<_> = members
            .iter()
            .map(|(_, plan, own_score, _)| (plan.name.clone(), own_score.g1))
            .collect();
        let result = self.fused_result(transport, planned, (fused, text));
        let (names, rows) = match result {
            Ok((names, rows, timings)) => {
                score.query = Some(timings);
                score.rows = Some(rows.len());
                (names, rows)
            }
            Err(QueryFailure::Error(error)) => {
                let failure = if SheetFailure::names_memory_limit(&error) {
                    let path = planned
                        .dir
                        .join("queries")
                        .join("fused")
                        .join(format!("{}.dax", fused.name));
                    self.read_memory_limit(&error, &path)
                } else {
                    None
                };
                let message = failure.as_ref().map(SheetFailure::message);
                self.say(&format!(
                    "{}: {}",
                    fused.name,
                    message.as_deref().unwrap_or(&error)
                ));
                return Some(FusedScore::failed(&fused.name, &pairs, error, failure));
            }
            Err(QueryFailure::TimedOut(failure)) => {
                let message = failure.message();
                self.say(&format!("{}: {message}", fused.name));
                return Some(FusedScore::failed(
                    &fused.name,
                    &pairs,
                    message,
                    Some(failure),
                ));
            }
        };
        let dir = planned.dir.join("fused").join(&fused.name);
        for (member, plan, own_score, slug) in members {
            let mut m = FusedMemberScore {
                name: plan.name.clone(),
                rows: None,
                conformance: None,
                g1: None,
                own_g1: own_score.g1,
                error: None,
            };
            // A rendered member's own query is its module's for the scenario.
            let own = if self.options.templates.is_some() {
                match planned.rendered.get(&plan.name) {
                    Some(Ok(TemplateAnswer::Query((_, query)))) => Some(query.as_ref()),
                    _ => None,
                }
            } else {
                plan.query.as_ref()
            };
            if let Err(error) = self.fused_member(
                capture,
                planned,
                fused,
                member,
                (plan, own),
                slug,
                own_score.rows.is_some(),
                &dir,
                &names,
                &rows,
                &mut m,
            ) {
                m.error = Some(error);
            }
            score.members.push(m);
        }
        Some(score)
    }

    /// The result of a fused query: saved under this output directory when its key is
    /// unchanged, run otherwise.
    fn fused_result(
        &mut self,
        transport: &dyn QueryService,
        planned: &Planned,
        (fused, text): (&FusedQuery, Option<&str>),
    ) -> Result<(Vec<String>, Rows, QueryTimings), QueryFailure> {
        let out = &planned.dir;
        let dax = match text {
            Some(text) => candidate::dax_query_text(&fused.query, text.to_owned()),
            None => candidate::dax_query(&fused.query, self.options.deviation)
                .map_err(|e| e.to_string())?,
        };
        let name = &fused.name;
        write_text(
            &out.join("queries")
                .join("fused")
                .join(format!("{name}.dax")),
            &dax.text,
        )
        .map_err(|e| e.to_string())?;
        let key = reuse::query_key(
            &self.content_key,
            &fused.query,
            &dax.text,
            self.options.warm_runs,
        )
        .map_err(|e| e.to_string())?;
        let record_path = out
            .join("queries")
            .join("fused")
            .join(format!("{name}.json"));
        let result_path = out
            .join("results")
            .join("fused")
            .join(format!("{name}.json"));
        let saved = if self.options.force {
            None
        } else {
            saved_result(&record_path, &result_path, &key)
        };
        if let Some((record, result)) = saved {
            return Ok((result.names, result.rows, record.timings));
        }
        let (result, timings) = self.run_query(transport, planned, &dax, name)?;
        write_json(&result_path, &result).map_err(|e| e.to_string())?;
        let record = QueryRecord {
            schema_version: QUERY_RECORD_VERSION,
            key,
            timings: timings.clone(),
        };
        write_json(&record_path, &record).map_err(|e| e.to_string())?;
        let names = result.columns.iter().map(|c| c.name.clone()).collect();
        Ok((names, result.rows, timings))
    }

    /// One member of a fused query: its projection, conformance and G1 from the fused result,
    /// each report written under `dir`.
    #[allow(clippy::too_many_arguments, reason = "one step of one member")]
    fn fused_member(
        &self,
        capture: &OracleCapture,
        planned: &Planned,
        fused: &FusedQuery,
        member: &FusedMember,
        (plan, own): (&WorksheetPlan, Option<&QueryPlan>),
        slug: &str,
        own_ran: bool,
        dir: &Path,
        names: &[String],
        rows: &[Vec<DaxValue>],
        score: &mut FusedMemberScore,
    ) -> Result<(), String> {
        let own = own.ok_or("the member has no query of its own")?;
        let (names, rows) = fusion::project(fused, member, own, names, rows)?;
        score.rows = Some(rows.len());
        let own_path = planned.dir.join("results").join(format!("{slug}.json"));
        // The own result on disk is this run's only when the own query gave one.
        let own_result = if own_ran {
            read_json::<serde_json::Value>(&own_path, "a query result")
                .map_err(|e| e.to_string())?
                .and_then(|saved| reuse::read_result(&saved))
        } else {
            None
        };
        if let Some(own_result) = own_result {
            let report = fusion::conformance(
                &planned.scenario,
                &plan.name,
                own,
                (&own_result.names, &own_result.rows),
                (&names, &rows),
            )?;
            write_json(&dir.join(format!("{slug}.conformance.json")), &report)
                .map_err(|e| e.to_string())?;
            score.conformance = Some(report.outcome);
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let candidate = candidate::candidate_from(own, &names, &rows).map_err(|e| e.to_string())?;
        let (mut report, geo) = crate::geo::evaluate(
            (capture, self.hover_evidence()),
            &planned.scenario,
            &plan.name,
            own,
            candidate,
        );
        // A stale fail stands when the worksheet's own query failed at both readings of the
        // clock; otherwise it is held: the fused query is not run at the earlier reading.
        if planned.earlier(&report).is_some() && score.own_g1 == Some(GateOutcome::Fail) {
            report.notes.push(
                "the plan differs over the clock window, and the worksheet's own query fails \
                 at the capture's time and at the earlier reading too"
                    .to_owned(),
            );
        } else {
            planned.hold_undecided(&mut report);
        }
        write_json(&dir.join(format!("{slug}.g1.json")), &report).map_err(|e| e.to_string())?;
        if let Some(geo) = geo {
            write_json(&dir.join(format!("{slug}.g1.geo.json")), &geo)
                .map_err(|e| e.to_string())?;
        }
        score.g1 = Some(report.outcome);
        Ok(())
    }

    fn query(
        &mut self,
        transport: &dyn QueryService,
        capture: &OracleCapture,
        planned: &Planned,
        (query, text): (&QueryPlan, Option<&str>),
        slug: &str,
        score: &mut SheetScore,
    ) -> Result<bool, QueryFailure> {
        let out = &planned.dir;
        let dax = match text {
            Some(text) => candidate::dax_query_text(query, text.to_owned()),
            None => {
                candidate::dax_query(query, self.options.deviation).map_err(|e| e.to_string())?
            }
        };
        write_text(&out.join("queries").join(format!("{slug}.dax")), &dax.text)
            .map_err(|e| e.to_string())?;
        let key = reuse::query_key(&self.content_key, query, &dax.text, self.options.warm_runs)
            .map_err(|e| e.to_string())?;
        let record_path = out.join("queries").join(format!("{slug}.json"));
        let result_path = out.join("results").join(format!("{slug}.json"));
        let saved = if self.options.force {
            None
        } else {
            saved_result(&record_path, &result_path, &key)
        };
        let (names, rows, timings, reused) = match saved {
            Some((record, result)) => (result.names, result.rows, record.timings, true),
            None => {
                let (result, timings) = self.run_query(transport, planned, &dax, &score.name)?;
                write_json(&result_path, &result).map_err(|e| e.to_string())?;
                let record = QueryRecord {
                    schema_version: QUERY_RECORD_VERSION,
                    key,
                    timings: timings.clone(),
                };
                write_json(&record_path, &record).map_err(|e| e.to_string())?;
                let names = result.columns.iter().map(|c| c.name.clone()).collect();
                (names, result.rows, timings, false)
            }
        };
        score.query = Some(timings);
        score.rows = Some(rows.len());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let unplaced = candidate::candidate_from(query, &names, &rows)
            .ok()
            .and_then(|candidate| crate::geo::unplaced(query, &candidate.table.rows));
        let (mut report, geo) = candidate::judge_geo(
            (capture, self.hover_evidence()),
            &planned.scenario,
            &score.name,
            query,
            &names,
            &rows,
        )
        .map_err(|e| e.to_string())?;
        if let Some(message) = crate::geo::held(unplaced.as_ref(), geo.as_ref()) {
            let geocode = &rfm_plan::blockers::GEOCODE;
            score.held.push(BlockerLine {
                code: geocode.codes[0].clone(),
                construct: format!("{}:unplacedMembers", geocode.name),
                message,
            });
        }
        let geo = match planned.earlier(&report).cloned() {
            Some((reading, earlier)) => {
                let judged =
                    self.earlier_g1(transport, capture, planned, &earlier, slug, &score.name);
                let hold = planned.clock_undecided.get(&report.worksheet);
                let (matched, geo) = clock_earlier(judged, hold, &reading, &mut report, geo);
                if matched {
                    score.clock_matched_earlier = Some(reading);
                }
                geo
            }
            None => {
                planned.hold_undecided(&mut report);
                geo
            }
        };
        write_json(&out.join("g1").join(format!("{slug}.json")), &report)
            .map_err(|e| e.to_string())?;
        if let Some(geo) = geo {
            write_json(&out.join("g1").join(format!("{slug}.geo.json")), &geo)
                .map_err(|e| e.to_string())?;
            if self.options.experiments.maps && score.clock_matched_earlier.is_none() {
                score.geographic = Some(GeographicAnswer {
                    report: geo,
                    dax: dax.text,
                    columns: names.into_iter().map(str::to_owned).collect(),
                    rows,
                });
            }
        }
        score.g1 = Some(report.outcome);
        score.classes = report.classes;
        Ok(reused)
    }

    /// G1 of a worksheet's query planned under an earlier reading of the clock
    /// ([`clock_earlier`]): run once cold and then warm, or read from its saved result
    /// (`queries/<slug>.earlier`, `results/<slug>.earlier`), and judged as the worksheet's own.
    fn earlier_g1(
        &mut self,
        transport: &dyn QueryService,
        capture: &OracleCapture,
        planned: &Planned,
        query: &QueryPlan,
        slug: &str,
        worksheet: &str,
    ) -> Result<(G1Report, Option<GeoReport>), String> {
        let out = &planned.dir;
        let slug = format!("{slug}.earlier");
        let dax = candidate::dax_query(query, self.options.deviation).map_err(|e| e.to_string())?;
        write_text(&out.join("queries").join(format!("{slug}.dax")), &dax.text)
            .map_err(|e| e.to_string())?;
        let key = reuse::query_key(&self.content_key, query, &dax.text, self.options.warm_runs)
            .map_err(|e| e.to_string())?;
        let record_path = out.join("queries").join(format!("{slug}.json"));
        let result_path = out.join("results").join(format!("{slug}.json"));
        let saved = if self.options.force {
            None
        } else {
            saved_result(&record_path, &result_path, &key)
        };
        let (names, rows) = match saved {
            Some((_, result)) => (result.names, result.rows),
            None => {
                let label = format!("{worksheet} (the clock's earlier reading)");
                let (result, timings) =
                    self.run_query(transport, planned, &dax, &label)
                        .map_err(|failure| match failure {
                            QueryFailure::Error(error) => error,
                            QueryFailure::TimedOut(failure) => failure.message(),
                        })?;
                write_json(&result_path, &result).map_err(|e| e.to_string())?;
                let record = QueryRecord {
                    schema_version: QUERY_RECORD_VERSION,
                    key,
                    timings,
                };
                write_json(&record_path, &record).map_err(|e| e.to_string())?;
                let names = result.columns.iter().map(|c| c.name.clone()).collect();
                (names, result.rows)
            }
        };
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        candidate::judge_geo(
            (capture, self.hover_evidence()),
            &planned.scenario,
            worksheet,
            query,
            &names,
            &rows,
        )
        .map_err(|e| e.to_string())
    }

    /// Runs a total's query once cold and then warm (or reads its saved result), writes its
    /// result beside the worksheet's and, with evidence, gates it against the tooltips of its
    /// total cells. With [`Deviation::TotalSumsMarks`] the total's rows are instead the sum of
    /// the worksheet's own rows, and nothing is written but the score.
    fn query_total(
        &mut self,
        transport: &dyn QueryService,
        planned: &Planned,
        total: &TotalPlan,
        query: &QueryPlan,
        gated: &Gated<'_>,
    ) -> TotalScore {
        let mut score = TotalScore {
            kind: total.kind,
            query: None,
            rows: None,
            error: None,
            gate: None,
        };
        let slug = format!("{}.total-{}", gated.worksheet_slug, total.kind.as_str());
        let result = if self.options.deviation == Some(Deviation::TotalSumsMarks) {
            self.sum_of_marks(planned, query, gated.worksheet_slug)
        } else {
            self.total_result(transport, planned, query, &slug)
                .map(|(rows, timings)| {
                    score.query = Some(timings);
                    rows
                })
        };
        let (names, rows) = match result {
            Ok(result) => result,
            Err(error) => {
                score.error = Some(error);
                return score;
            }
        };
        score.rows = Some(rows.len());
        if let Some(tooltips) = &gated.tooltips {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let tooltips: Vec<&TooltipSample> = tooltips.iter().collect();
            let gate = totals::judge(
                gated.capture,
                &planned.scenario,
                gated.worksheet,
                gated.sheet,
                total,
                query,
                &names,
                &rows,
                &tooltips,
            );
            let mut line = format!(
                "{}: the {} total {} ({} of {} values of {} tooltips match)",
                gated.worksheet,
                total.kind.as_str(),
                outcome_word(gate.outcome),
                gate.matched,
                gate.compared,
                gate.tooltips,
            );
            if let Some(reason) = &gate.reason {
                line.push_str(&format!(": {reason}"));
            }
            self.say(&line);
            score.gate = Some(gate);
        }
        score
    }

    /// The deliberate violation's total: the worksheet's saved rows summed across the total's
    /// dimensions.
    fn sum_of_marks(
        &self,
        planned: &Planned,
        query: &QueryPlan,
        worksheet_slug: &str,
    ) -> Result<TotalRows, String> {
        let path = planned
            .dir
            .join("results")
            .join(format!("{worksheet_slug}.json"));
        let saved: serde_json::Value = read_json(&path, "a query result")
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "the worksheet has no saved result".to_owned())?;
        let saved = reuse::read_result(&saved)
            .ok_or_else(|| "the worksheet's saved result cannot be read back".to_owned())?;
        let names: Vec<&str> = saved.names.iter().map(String::as_str).collect();
        totals::sum_of_marks(query, &names, &saved.rows)
    }

    /// The evidence whose hovers decide G1's layer-null rule ([`MigrateOptions::hovers`]).
    fn hover_evidence(&self) -> Option<&EvidenceCapture> {
        self.hovers.as_ref().or(self.evidence.as_ref())
    }

    /// The tooltips of the total cells drawn for a worksheet in a scenario, without repeats;
    /// `None` without evidence.
    fn total_cells(&self, scenario: &str, worksheet: &str) -> Option<Vec<TooltipSample>> {
        let evidence = self.evidence.as_ref()?;
        let mut seen = BTreeSet::new();
        Some(
            evidence
                .scenarios
                .iter()
                .filter(|s| s.id == scenario)
                .flat_map(|s| &s.sheets)
                .filter_map(|s| s.tooltips.as_ref()?.captured())
                .flatten()
                .filter(|z| z.worksheet.as_deref() == Some(worksheet))
                .flat_map(|z| &z.total_cells)
                .filter(|t| seen.insert(t.plain()))
                .cloned()
                .collect(),
        )
    }

    fn total_result(
        &mut self,
        transport: &dyn QueryService,
        planned: &Planned,
        query: &QueryPlan,
        slug: &str,
    ) -> Result<(TotalRows, QueryTimings), String> {
        let out = &planned.dir;
        let dax = candidate::dax_query(query, self.options.deviation).map_err(|e| e.to_string())?;
        write_text(&out.join("queries").join(format!("{slug}.dax")), &dax.text)
            .map_err(|e| e.to_string())?;
        let key = reuse::query_key(&self.content_key, query, &dax.text, self.options.warm_runs)
            .map_err(|e| e.to_string())?;
        let record_path = out.join("queries").join(format!("{slug}.json"));
        let result_path = out.join("results").join(format!("{slug}.json"));
        let saved = if self.options.force {
            None
        } else {
            saved_result(&record_path, &result_path, &key)
        };
        if let Some((record, result)) = saved {
            return Ok(((result.names, result.rows), record.timings));
        }
        let (result, timings) =
            self.run_query(transport, planned, &dax, slug)
                .map_err(|failure| match failure {
                    QueryFailure::Error(error) => error,
                    QueryFailure::TimedOut(failure) => failure.message(),
                })?;
        write_json(&result_path, &result).map_err(|e| e.to_string())?;
        let record = QueryRecord {
            schema_version: QUERY_RECORD_VERSION,
            key,
            timings: timings.clone(),
        };
        write_json(&record_path, &record).map_err(|e| e.to_string())?;
        let names = result.columns.iter().map(|c| c.name.clone()).collect();
        Ok(((names, result.rows), timings))
    }

    /// Runs a query once cold and then warm, and returns the last result and the timings.
    fn run_query(
        &mut self,
        transport: &dyn QueryService,
        planned: &Planned,
        dax: &rfm_fabric::dax::DaxQuery,
        label: &str,
    ) -> Result<(rfm_fabric::dax::DaxResult, QueryTimings), QueryFailure> {
        if self.several_scenarios {
            self.say(&format!("query {label} ({})", planned.scenario));
        } else {
            self.say(&format!("query {label}"));
        }
        let limits = QueryLimits {
            runs: self.options.warm_runs + 1,
            query: self.options.query_limit,
            worksheet: self.options.worksheet_limit,
        };
        if self.throttling.is_none() {
            self.throttling = Some(Throttling {
                probe_warning_ms: PROBE_WARNING_MS,
                quota_per_minute: transport.quota_per_minute(),
                ..Throttling::default()
            });
            let probe_before_ms = self.probe(transport, "before");
            if let Some(throttling) = &mut self.throttling {
                throttling.probe_before_ms = probe_before_ms;
            }
        }
        let mut requests = Vec::new();
        let (result, times) = timed_runs(&limits, |limit| {
            let result = transport.execute_within(dax, limit)?;
            requests.push(result.request.clone());
            let waited = result.request.quota_wait_ms;
            Ok((result, waited))
        })
        .map_err(|failure| match failure {
            RunsFailed::Dax(e) => QueryFailure::Error(e.redacted(&self.redactor).to_string()),
            RunsFailed::TimedOut(failure) => QueryFailure::TimedOut(failure),
        })?;
        let timings = QueryTimings::from_runs(&times, &requests);
        if let Some(throttling) = &mut self.throttling {
            throttling.add(&timings);
            for request in &requests {
                throttling.note(request);
            }
        }
        if !timings.throttled_runs.is_empty() {
            self.say(&format!(
                "{label}: throttled on {} run(s), {} ms waiting",
                timings.throttled_runs.len(),
                timings.retry_ms.iter().sum::<u64>()
            ));
        }
        Ok((result, timings))
    }

    /// Queries every filter control's domain of a worksheet and compares it with the captured
    /// domain, or with what the control shows on the worksheet's page where the evidence says
    /// ([`domains::Basis`]). A control whose query cannot run or compare is recorded with the
    /// reason; only a failure to write the record stops the run.
    fn domains(
        &mut self,
        transport: &dyn QueryService,
        capture: &OracleCapture,
        loaded: &Loaded,
        planned: &Planned,
        sheet: &rfm_ir::plan::WorksheetPlan,
        slug: &str,
    ) -> Result<Vec<DomainScore>, PipelineError> {
        let dir = planned.dir.join("domains");
        let mut scores = Vec::new();
        let mut reports = Vec::new();
        for (index, control) in sheet.controls.iter().enumerate() {
            if let Some(members) = &control.measures {
                let (score, report) = self.static_domain(
                    capture,
                    loaded,
                    (&planned.scenario, sheet),
                    (control, members),
                );
                reports.extend(report);
                scores.push(score);
                continue;
            }
            let mut score = DomainScore::new(control);
            if let Some(query) = &control.query {
                let on_page = self.on_page(loaded, &planned.scenario, sheet, control);
                let control_slug = format!("{slug}.{index}");
                match self.domain(
                    transport,
                    capture,
                    planned,
                    (sheet, control, query),
                    &on_page,
                    &control_slug,
                    &mut score,
                ) {
                    Ok(Some((dax, report))) => {
                        write_text(&dir.join(format!("{control_slug}.dax")), &dax)?;
                        reports.push(report);
                    }
                    Ok(None) => {}
                    Err(error) => score.error = Some(error),
                }
            }
            scores.push(score);
        }
        if !scores.is_empty() {
            write_json(&dir.join(format!("{slug}.json")), &reports)?;
        }
        Ok(scores)
    }

    fn static_domain(
        &mut self,
        capture: &OracleCapture,
        loaded: &Loaded,
        (scenario, sheet): (&str, &rfm_ir::plan::WorksheetPlan),
        (control, members): (&rfm_ir::plan::ControlPlan, &[rfm_ir::plan::NamedMember]),
    ) -> (DomainScore, Option<G1Report>) {
        let mut score = DomainScore::new(control);
        let on_page = self.on_page(loaded, scenario, sheet, control);
        score.listed = Some(members.len());
        let captured = match &on_page {
            domains::OnPage::Shown(shown) => Ok(Some(shown.values.clone())),
            _ if !domains::worksheet_filters_captured(capture, scenario, &sheet.name) => {
                score.without_filters(&on_page, control);
                Ok(None)
            }
            _ => domains::captured_filter(capture, scenario, &sheet.name, &control.oracle_field)
                .and_then(|filter| {
                    if filter.domains.is_none() {
                        score
                            .without_domains(&on_page, control)
                            .map_or(Ok(None), Err)
                    } else {
                        domains::measure_names_labels(filter).map(Some)
                    }
                }),
        };
        let report = match captured {
            Ok(Some(captured)) => Some(domains::judge_measure_names(
                (scenario, &sheet.name),
                control,
                members,
                captured,
                &on_page,
                &mut score,
            )),
            Ok(None) => None,
            Err(error) => {
                score.error = Some(error);
                None
            }
        };
        (score, report)
    }

    /// What `control` shows on its worksheet's own page in the scenario, by the run's evidence
    /// ([`control_on_page`]); [`domains::OnPage::Absent`] without evidence or a page.
    fn on_page(
        &mut self,
        loaded: &Loaded,
        scenario: &str,
        sheet: &rfm_ir::plan::WorksheetPlan,
        control: &rfm_ir::plan::ControlPlan,
    ) -> domains::OnPage {
        if control.listing != rfm_ir::plan::ControlListing::Members {
            return domains::OnPage::Absent("a range: only members are read".into());
        }
        if self.hover_evidence().is_none() {
            return domains::OnPage::Absent("the run has no evidence".into());
        }
        let pages = self.tab_pages.get_or_insert_with(|| tab_pages(loaded));
        // The fields, not `hover_evidence`, so the borrow of the pages stays apart.
        let evidence = self.hovers.as_ref().or(self.evidence.as_ref());
        control_on_page(loaded, pages, evidence, scenario, sheet, control)
    }

    /// Runs one control's domain query (or reads its saved result back, as [`Run::query`] does)
    /// and compares its result ([`domains::judge`]); returns the DAX and G1's report, or `None`
    /// when the control is decided without a comparison ([`DomainScore::without_domains`]). A
    /// control whose filter the capture holds without its domains still has its query run (its
    /// page, once evidence of it arrives, can judge it from the saved answer); one the page
    /// cannot pair does not.
    #[allow(
        clippy::too_many_arguments,
        reason = "the run's context, as `query` has it"
    )]
    fn domain(
        &mut self,
        transport: &dyn QueryService,
        capture: &OracleCapture,
        planned: &Planned,
        (sheet, control, query): (
            &rfm_ir::plan::WorksheetPlan,
            &rfm_ir::plan::ControlPlan,
            &rfm_ir::plan::DomainQuery,
        ),
        on_page: &domains::OnPage,
        slug: &str,
        score: &mut DomainScore,
    ) -> Result<Option<(String, rfm_ir::gates::G1Report)>, String> {
        let mut unfiltered = false;
        let captured = match on_page {
            domains::OnPage::Shown(shown) => Some(shown.values.clone()),
            _ if !domains::worksheet_filters_captured(capture, &planned.scenario, &sheet.name) => {
                unfiltered = true;
                None
            }
            _ => {
                let filter = domains::captured_filter(
                    capture,
                    &planned.scenario,
                    &sheet.name,
                    &control.oracle_field,
                )?;
                match filter.domains {
                    Some(_) => Some(domains::oracle_domain(filter, control)?),
                    None if matches!(on_page, domains::OnPage::Ambiguous(_)) => {
                        return match score.without_domains(on_page, control) {
                            Some(error) => Err(error),
                            None => Ok(None),
                        };
                    }
                    None => None,
                }
            }
        };
        let dax = if self.options.templates.is_some() {
            match planned
                .rendered_domains
                .get(&(sheet.name.clone(), control.filter.clone()))
            {
                Some(Ok(text)) => candidate::dax_query_text(&query.plan, text.clone()),
                Some(Err(error)) => {
                    return Err(format!("the domain module does not render: {error}"));
                }
                None => {
                    return Err(
                        "planned in the scenario, but the saved state has no domain \
                                module for the control"
                            .to_owned(),
                    );
                }
            }
        } else {
            candidate::dax_query(&query.plan, self.options.deviation).map_err(|e| e.to_string())?
        };
        let shown = format!("{} control {}", sheet.name, control.oracle_field);
        let dir = planned.dir.join(artifact::DOMAINS);
        let key = reuse::query_key(
            &self.content_key,
            &query.plan,
            &dax.text,
            self.options.warm_runs,
        )
        .map_err(|e| e.to_string())?;
        let record_path = dir.join("queries").join(format!("{slug}.json"));
        let result_path = dir.join("results").join(format!("{slug}.json"));
        let saved = if self.options.force {
            None
        } else {
            saved_result(&record_path, &result_path, &key)
        };
        let (names, rows, timings) = match saved {
            Some((record, result)) => (result.names, result.rows, record.timings),
            None => {
                let (result, timings) =
                    self.run_query(transport, planned, &dax, &shown)
                        .map_err(|failure| match failure {
                            QueryFailure::Error(error) => error,
                            QueryFailure::TimedOut(failure) => failure.message(),
                        })?;
                write_json(&result_path, &result).map_err(|e| e.to_string())?;
                let record = QueryRecord {
                    schema_version: QUERY_RECORD_VERSION,
                    key,
                    timings: timings.clone(),
                };
                write_json(&record_path, &record).map_err(|e| e.to_string())?;
                let names = result.columns.iter().map(|c| c.name.clone()).collect();
                (names, result.rows, timings)
            }
        };
        score.query = Some(timings);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let Some(captured) = captured else {
            let (listed, _) = domains::listed_domain(query, control.listing, &names, &rows)?;
            score.listed = Some(listed.len());
            if unfiltered {
                score.without_filters(on_page, control);
                return Ok(None);
            }
            return match score.without_domains(on_page, control) {
                Some(error) => Err(error),
                None => Ok(None),
            };
        };
        let evidence = self.hover_evidence().is_some();
        let report = domains::judge(
            (&planned.scenario, &sheet.name),
            (control, query),
            (&names, &rows),
            captured,
            on_page,
            evidence,
            score,
        )?;
        Ok(Some((dax.text, report)))
    }

    /// Times the trivial query [`PROBE_RUNS`] times. A failed probe is said and ends the probe:
    /// it is a measurement, not a step the run depends on.
    fn probe(&mut self, transport: &dyn QueryService, when: &str) -> Vec<u64> {
        let query = rfm_fabric::dax::DaxQuery::new(r#"EVALUATE ROW("probe", 1)"#);
        let mut times = Vec::new();
        for _ in 0..PROBE_RUNS {
            let started = Instant::now();
            match transport.execute_within(&query, Duration::from_secs(60)) {
                Ok(result) => {
                    let elapsed = started
                        .elapsed()
                        .saturating_sub(Duration::from_millis(result.request.quota_wait_ms));
                    times.push(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
                    if let Some(throttling) = &mut self.throttling {
                        throttling.retry_ms = throttling
                            .retry_ms
                            .saturating_add(result.request.retry_ms());
                        throttling.note(&result.request);
                    }
                }
                Err(error) => {
                    let error = error.redacted(&self.redactor).to_string();
                    if let Some(throttling) = &mut self.throttling {
                        throttling.warnings.push(format!(
                            "the throttling probe {when} the queries failed: {error}"
                        ));
                    }
                    break;
                }
            }
        }
        times
    }
}

/// Each worksheet published as a page of its own, by name: the pages whose filter cards the
/// domain gate's rule (a) reads ([`domains::on_page`]).
fn tab_pages(loaded: &Loaded) -> BTreeMap<String, rfm_ir::layout::DashboardPlan> {
    rfm_layout::plan(
        &loaded.workbook,
        &loaded.resolution.model,
        &rfm_layout::Options::default(),
    )
    .plan
    .dashboards
    .into_iter()
    .filter(|d| d.page == rfm_ir::layout::PageKind::Worksheet)
    .map(|d| (d.name.clone(), d))
    .collect()
}

/// What `control` shows on its worksheet's own page in `scenario`, by `evidence` of the rendered
/// view ([`domains::on_page`]); [`domains::OnPage::Absent`] for a range, without evidence, or
/// without a page.
fn control_on_page(
    loaded: &Loaded,
    pages: &BTreeMap<String, rfm_ir::layout::DashboardPlan>,
    evidence: Option<&EvidenceCapture>,
    scenario: &str,
    sheet: &rfm_ir::plan::WorksheetPlan,
    control: &rfm_ir::plan::ControlPlan,
) -> domains::OnPage {
    use domains::OnPage;
    if control.listing != rfm_ir::plan::ControlListing::Members {
        return OnPage::Absent("a range: only members are read".into());
    }
    let Some(evidence) = evidence else {
        return OnPage::Absent("the run has no evidence".into());
    };
    let Some(field) = loaded
        .workbook
        .worksheets
        .iter()
        .flat_map(|ws| &ws.filters)
        .find(|f| f.id == control.filter)
        .map(|f| f.field.name.as_str())
    else {
        return OnPage::Absent("the control's filter is not one of the workbook's".into());
    };
    let Some(page) = pages.get(&sheet.name) else {
        return OnPage::Absent("the worksheet is not published as a page of its own".into());
    };
    let found = evidence
        .scenarios
        .iter()
        .filter(|s| s.id == scenario)
        .flat_map(|s| &s.sheets)
        .find(|s| s.sheet_type == rfm_ir::oracle::SheetType::Worksheet && s.name == sheet.name);
    match found {
        Some(evidence) if control.measures.is_some() => {
            domains::measure_names_on_page(page, evidence, field)
        }
        Some(evidence) => domains::on_page(page, evidence, field),
        None => OnPage::Absent("the evidence has no page of the worksheet in the scenario".into()),
    }
}

/// What [`rejudge_on_pages`] reads: the data run's own inputs and the answers it saved.
#[derive(Debug, Clone, Copy)]
pub struct PagesRejudge<'a> {
    /// The workbook the data run planned.
    pub workbook: &'a Path,
    /// The capture it judged on.
    pub capture: &'a Path,
    /// The evidence of Tableau's rendered view that arrived after it ran.
    pub view: &'a Path,
    /// The scenario's directory of domain answers ([`artifact::DOMAINS`]).
    pub domains: &'a Path,
    /// The scenario's data plan, as the data run planned it.
    pub plan: &'a rfm_ir::plan::DataPlan,
    /// The scenario.
    pub scenario: &'a str,
}

/// Judges again, on the pages of a rendered view that arrived after the data run, each filter
/// control `judged_without` names (its worksheet, its index in the worksheet's plan) whose page
/// now shows it (the domain gate's rule (a)), from the answer the data run saved for its query:
/// no query is sent and no step of the data run runs again. Returns each control judged, with
/// its worksheet, index and new score; their reports are written beside the first ones
/// (`<worksheet>.pages.json`). A static Measure Names control uses its listed labels directly.
/// A control the page does not show, or whose query answer was not saved, stands as first judged.
///
/// # Errors
///
/// When the workbook, the capture or the evidence cannot be read, the evidence is of another
/// view than the capture, or a report cannot be written.
pub fn rejudge_on_pages(
    request: &PagesRejudge<'_>,
    judged_without: &dyn Fn(&str, usize) -> bool,
) -> Result<Vec<(String, usize, DomainScore)>, PipelineError> {
    let loaded = load(request.workbook)?;
    let capture =
        read_json::<OracleCapture>(request.capture, "an oracle capture")?.ok_or_else(|| {
            PipelineError::InvalidOption(format!(
                "there is no capture {}",
                request.capture.display()
            ))
        })?;
    let evidence = read_evidence(request.view, &capture)?;
    let pages = tab_pages(&loaded);
    let mut used = BTreeSet::new();
    let mut judged = Vec::new();
    // Slugs as the data run gave them: to every worksheet of the plan, in its order.
    for sheet in &request.plan.worksheets {
        let slug = unique_slug(&sheet.name, &mut used);
        let mut reports = Vec::new();
        for (index, control) in sheet.controls.iter().enumerate() {
            if (control.measures.is_none() && control.query.is_none())
                || !judged_without(&sheet.name, index)
            {
                continue;
            }
            let on_page = control_on_page(
                &loaded,
                &pages,
                Some(&evidence),
                request.scenario,
                sheet,
                control,
            );
            let domains::OnPage::Shown(shown) = &on_page else {
                continue;
            };
            if let Some(members) = &control.measures {
                let mut score = DomainScore::new(control);
                reports.push(domains::judge_measure_names(
                    (request.scenario, &sheet.name),
                    control,
                    members,
                    shown.values.clone(),
                    &on_page,
                    &mut score,
                ));
                judged.push((sheet.name.clone(), index, score));
                continue;
            }
            let Some(query) = &control.query else {
                continue;
            };
            let control_slug = format!("{slug}.{index}");
            let answer = read_json::<serde_json::Value>(
                &request
                    .domains
                    .join("results")
                    .join(format!("{control_slug}.json")),
                "a query result",
            )?
            .and_then(|saved| reuse::read_result(&saved));
            let Some(answer) = answer else {
                continue;
            };
            let record = read_json::<QueryRecord>(
                &request
                    .domains
                    .join("queries")
                    .join(format!("{control_slug}.json")),
                "a query record",
            )?;
            let mut score = DomainScore::new(control);
            score.query = record.map(|r| r.timings);
            let names: Vec<&str> = answer.names.iter().map(String::as_str).collect();
            match domains::judge(
                (request.scenario, &sheet.name),
                (control, query),
                (&names, &answer.rows),
                shown.values.clone(),
                &on_page,
                true,
                &mut score,
            ) {
                Ok(report) => reports.push(report),
                Err(error) => score.error = Some(error),
            }
            judged.push((sheet.name.clone(), index, score));
        }
        if !reports.is_empty() {
            write_json(
                &request.domains.join(format!("{slug}.pages.json")),
                &reports,
            )?;
        }
    }
    Ok(judged)
}

/// The record and the saved result of a query that ran under `key` into this output directory,
/// when both can be read back exactly.
fn saved_result(
    record_path: &Path,
    result_path: &Path,
    key: &str,
) -> Option<(QueryRecord, reuse::SavedResult)> {
    let record: QueryRecord = read_json(record_path, "a query record").ok()??;
    if !record.matches(key) {
        return None;
    }
    let saved: serde_json::Value = read_json(result_path, "a query result").ok()??;
    Some((record, reuse::read_result(&saved)?))
}

/// A path under the output directory, relative to it, with `/` separators.
fn relative(out: &Path, path: &Path) -> String {
    let path = path.strip_prefix(out).unwrap_or(path);
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

const fn g0_outcome(outcome: rfm_fabric::g0::Outcome) -> GateOutcome {
    match outcome {
        rfm_fabric::g0::Outcome::Pass => GateOutcome::Pass,
        rfm_fabric::g0::Outcome::Fail => GateOutcome::Fail,
        rfm_fabric::g0::Outcome::Incomplete => GateOutcome::NotEvaluable,
    }
}

/// The values in order, without repeats.
fn distinct(values: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .iter()
        .filter(|v| seen.insert(v.as_str()))
        .cloned()
        .collect()
}

/// The file name (without extension) a worksheet's artifacts take in a run and in
/// `migrate plan --out`: the worksheet name's slug (`worksheet` when it has none), numbered
/// `_2`, `_3`, ... when an earlier name in `used` took it. Callers give every worksheet a slug
/// in plan order, planned or not, so that one plan names its worksheets one way everywhere.
#[must_use]
pub fn unique_slug(name: &str, used: &mut BTreeSet<String>) -> String {
    let base = rfm_plan::names::slug(name);
    let base = if base.is_empty() {
        "worksheet".to_owned()
    } else {
        base
    };
    let mut slug = base.clone();
    let mut n = 2;
    while !used.insert(slug.clone()) {
        slug = format!("{base}_{n}");
        n += 1;
    }
    slug
}

fn median(values: &[u64]) -> Option<u64> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => sorted.get(n / 2).copied(),
        _ => Some((sorted.get(n / 2 - 1)? + sorted.get(n / 2)?) / 2),
    }
}

fn seconds(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0
}

/// Why the statistics step did not compute statistics that are not current, in a run that may
/// not compute them. With a stored document of this copy the plan uses it, and a worksheet is
/// refused only where a value it needs is absent (the planner then says so on that worksheet);
/// without one, every rule that needs a statistic is refused.
fn not_computed(reason: &str, stored: bool, bound: bool, command: &str) -> String {
    let again = if bound { "" } else { " or restage" };
    if stored {
        format!(
            "{reason}; this run may not compute them: the stored statistics are used; run \
             `{command}`{again} to make them current"
        )
    } else {
        format!(
            "{reason}; this run may not compute them and none are stored: a rule that needs \
             them blocks as statistics:missing (run `{command}`{again})"
        )
    }
}

/// Written beside the capture the data path took itself (`capture.key.json`): the workbook and
/// view it was taken for. The capture is reused only for the same of both, so that a workbook
/// changed under an unchanged view is not judged against what its earlier version showed; a
/// capture without a key (an older output directory, or a write cut short) is taken again.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaptureKey {
    workbook_digest: String,
    view_url: String,
}

fn capture_key_path(cached: &Path) -> PathBuf {
    cached.with_file_name("capture.key.json")
}

/// Whether the data path's own capture at `cached` was taken for `key`.
fn cached_capture_is_current(cached: &Path, key: &CaptureKey) -> Result<bool, PipelineError> {
    let Some(capture) = read_json::<OracleCapture>(cached, "an oracle capture")? else {
        return Ok(false);
    };
    let stamped = read_json::<CaptureKey>(&capture_key_path(cached), "a capture key")
        .ok()
        .flatten();
    Ok(capture.source.view_url == key.view_url && stamped.as_ref() == Some(key))
}

/// Whether a given capture is of the run's view, or of the one the batch kept it for
/// ([`MigrateOptions::capture_view`]).
fn capture_is_of(capture: &OracleCapture, view_url: &str, kept_view: Option<&str>) -> bool {
    capture.source.view_url == view_url || kept_view == Some(capture.source.view_url.as_str())
}

fn read_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    what: &'static str,
) -> Result<Option<T>, PipelineError> {
    match std::fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|source| PipelineError::Json {
                    path: path.to_path_buf(),
                    what,
                    source,
                })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PipelineError::io("read", path)(e)),
    }
}

/// An evidence read beside the capture G1 judges on: it must be of the view that capture is of,
/// which is the manifest's or the one the batch kept it for ([`capture_is_of`]). Hovers of
/// another view never decide on a capture's rows.
fn read_evidence(path: &Path, capture: &OracleCapture) -> Result<EvidenceCapture, PipelineError> {
    let read = read_json::<EvidenceCapture>(path, "an evidence capture")?.ok_or_else(|| {
        PipelineError::InvalidOption(format!("there is no evidence {}", path.display()))
    })?;
    if read.view_url != capture.source.view_url {
        return Err(PipelineError::InvalidOption(format!(
            "the evidence {} is of {}, and the capture judged on is of {}",
            path.display(),
            read.view_url,
            capture.source.view_url
        )));
    }
    Ok(read)
}

pub(crate) fn write_json<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> Result<(), PipelineError> {
    let mut text = serde_json::to_string_pretty(value).map_err(|source| PipelineError::Json {
        path: path.to_path_buf(),
        what: "serializable",
        source,
    })?;
    text.push('\n');
    write_text(path, &text)
}

pub(crate) fn write_text(path: &Path, text: &str) -> Result<(), PipelineError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(PipelineError::io("create", parent))?;
    }
    std::fs::write(path, text).map_err(PipelineError::io("write", path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_paths_own_capture_is_reused_only_for_the_workbook_and_view_it_was_taken_for() {
        let dir = tempfile::tempdir().unwrap();
        let golden =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../assemble/tests/golden/capture.json");
        let capture: OracleCapture = read_json(&golden, "an oracle capture").unwrap().unwrap();
        let cached = dir.path().join("capture.json");
        let key = |workbook: &[u8]| CaptureKey {
            workbook_digest: freshness::digest(&[workbook]),
            view_url: capture.source.view_url.clone(),
        };
        assert!(!cached_capture_is_current(&cached, &key(b"w1")).unwrap());
        write_json(&cached, &capture).unwrap();
        assert!(
            !cached_capture_is_current(&cached, &key(b"w1")).unwrap(),
            "a capture without a key is taken again"
        );
        write_json(&capture_key_path(&cached), &key(b"w1")).unwrap();
        assert!(cached_capture_is_current(&cached, &key(b"w1")).unwrap());
        assert!(
            !cached_capture_is_current(&cached, &key(b"w2")).unwrap(),
            "the workbook changed under the same view"
        );
        let other_view = CaptureKey {
            view_url: "https://example.org/views/other".to_owned(),
            ..key(b"w1")
        };
        assert!(!cached_capture_is_current(&cached, &other_view).unwrap());
        std::fs::write(capture_key_path(&cached), "{").unwrap();
        assert!(
            !cached_capture_is_current(&cached, &key(b"w1")).unwrap(),
            "a key that cannot be read is no key"
        );
    }

    #[test]
    fn a_given_capture_of_another_view_is_judged_on_only_when_the_batch_kept_it_for_that_view() {
        let golden =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../assemble/tests/golden/capture.json");
        let capture: OracleCapture = read_json(&golden, "an oracle capture").unwrap().unwrap();
        let taken = capture.source.view_url.as_str();
        let manifest = "https://example.org/views/placeholder";
        assert!(capture_is_of(&capture, taken, None));
        assert!(!capture_is_of(&capture, manifest, None));
        assert!(capture_is_of(&capture, manifest, Some(taken)));
        assert!(!capture_is_of(
            &capture,
            manifest,
            Some("https://example.org/views/third")
        ));
    }

    #[test]
    fn evidence_is_read_beside_a_capture_only_when_it_is_of_the_view_the_capture_is_of() {
        let dir = tempfile::tempdir().unwrap();
        let golden =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../assemble/tests/golden/capture.json");
        let capture: OracleCapture = read_json(&golden, "an oracle capture").unwrap().unwrap();
        let kept = capture.source.view_url.clone();
        let manifest = "https://example.org/views/placeholder";
        assert!(capture_is_of(&capture, manifest, Some(&kept)));
        let evidence = |name: &str, view: &str| {
            let path = dir.path().join(name);
            let json = serde_json::json!({
                "schemaVersion": 3, "viewUrl": view,
                "provenance": {
                    "capturedAt": "", "browser": {"name": "", "version": "", "userAgent": ""},
                    "harnessVersion": "", "embeddingApi": "",
                },
                "viewport": {"width": 1, "height": 1},
                "fonts": {"status": "captured", "value": []},
                "scenarios": [],
                "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
            });
            std::fs::write(&path, json.to_string()).unwrap();
            path
        };
        let read = read_evidence(&evidence("kept.json", &kept), &capture)
            .expect("the kept view's evidence");
        assert_eq!(read.view_url, kept);
        let err = read_evidence(&evidence("manifest.json", manifest), &capture)
            .expect_err("hovers of the manifest's view never decide on the kept view's rows")
            .to_string();
        assert!(err.contains(manifest) && err.contains(&kept), "{err}");
    }

    #[test]
    fn slugs_are_unique_and_medians_are_central() {
        let mut used = BTreeSet::new();
        assert_eq!(
            unique_slug("Sheet 1", &mut used),
            unique_slug("Sheet 1", &mut used).replace("_2", "")
        );
        assert_eq!(median(&[5, 1, 3]), Some(3));
        assert_eq!(median(&[4, 1, 3, 2]), Some(2));
        assert_eq!(median(&[]), None);
    }

    #[test]
    fn the_gazetteer_is_a_seed_only_when_a_table_reads_it() {
        let table = |reads: &[&str]| {
            DeriveTableSpec::new("t".into(), "s".into(), "m__s".into(), "SELECT 1".into())
                .reading(reads.iter().map(|&r| r.to_owned()).collect())
        };
        let mut plain = vec![table(&["other"])];
        assert!(seed_tables(&mut plain).unwrap().is_empty());
        assert_eq!(plain[0].reads, ["other"]);
        let mut mapped = vec![table(&["other", rfm_geo::gazetteer::TABLE]), table(&[])];
        let seeds = seed_tables(&mut mapped).unwrap();
        assert_eq!(mapped[0].reads, ["other"]);
        let [(seed, bytes)] = seeds.as_slice() else {
            panic!("one seed: {seeds:?}");
        };
        assert_eq!(seed.table, rfm_geo::gazetteer::TABLE);
        let digest = freshness::digest(&[bytes]);
        assert_eq!(
            seed.path,
            format!("Files/rfm/seeds/{}-{}.tsv", seed.table, &digest[..16])
        );
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(text.starts_with("level\tparent_key\tkey\tarea\tlatitude\tlongitude\tcountry\n"));
        assert!(text.lines().skip(1).all(|l| l.split('\t').count() == 7));
        // The derive program checks the rows it reads back against these.
        assert_eq!(seed.rows, text.lines().count() as u64 - 1);
        assert!(seed.rows > 0);
        let columns: Vec<&str> = text.lines().next().unwrap().split('\t').collect();
        for required in &seed.required {
            let i = columns.iter().position(|c| c == required).unwrap();
            assert!(
                text.lines()
                    .skip(1)
                    .all(|l| !l.split('\t').nth(i).unwrap().is_empty()),
                "every row has a {required}"
            );
        }
    }

    #[test]
    fn a_geocoded_column_with_no_member_placed_is_a_finding() {
        let table: rfm_fabric::stage::DerivedTable = serde_json::from_value(serde_json::json!({
            "table": "T", "deltaTable": "d", "sourceTable": "s", "rows": 8, "status": "succeeded",
            "geocoded": {
                "lat": {"members": 7, "resolved": 0, "ambiguous": 0, "unknown": 7},
                "lon": {"members": 7, "resolved": 6, "ambiguous": 1, "unknown": 0},
                "none": {"members": 0, "resolved": 0, "ambiguous": 0, "unknown": 0}
            }
        }))
        .unwrap();
        let columns = geocoded(&[table]);
        let findings: Vec<_> = columns
            .iter()
            .filter_map(|c| c.finding.as_deref().map(|f| (c.column.as_str(), f)))
            .collect();
        assert_eq!(
            findings,
            [(
                "lat",
                "none of its 7 members was placed (0 ambiguous, 7 unknown)"
            )]
        );
        let json = serde_json::to_value(&columns[1]).unwrap();
        assert_eq!(json["resolved"], 6);
        assert!(json.get("finding").is_none());
    }

    fn refused(status: u16, wait_ms: u64) -> rfm_fabric::RetryWait {
        rfm_fabric::RetryWait {
            status: Some(status),
            reason: "Retry in 60 seconds.".to_owned(),
            attempt_ms: 100,
            wait_ms,
            retry_after_s: None,
        }
    }

    #[test]
    fn throttled_runs_are_flagged_and_left_out_of_the_unthrottled_median() {
        use rfm_fabric::dax::RequestRecord;
        let clean = RequestRecord::default();
        let throttled = RequestRecord::new(vec![refused(429, 60_000)], 900);
        let retried = RequestRecord::new(vec![refused(503, 1_000)], 900);
        // Cold, then four warm runs: the second warm run waited out a 429, the third a 503.
        let timings = QueryTimings::from_runs(
            &[2_000, 900, 61_000, 2_000, 950],
            &[
                clean.clone(),
                clean.clone(),
                throttled.clone(),
                retried,
                clean,
            ],
        );
        assert_eq!(timings.median_warm_ms, 1_475);
        assert_eq!(timings.retry_ms, vec![0, 0, 60_100, 1_100, 0]);
        assert_eq!(timings.throttled_runs, vec![2]);
        // A 503's retry is recorded as waiting but is not throttling.
        assert_eq!(timings.median_warm_unthrottled_ms, Some(950));
        assert_eq!(timings.unthrottled_median_warm_ms(), Some(950));

        let mut throttling = Throttling {
            probe_before_ms: vec![850, 840, 860],
            probe_after_ms: vec![21_000, 20_900, 21_100],
            probe_warning_ms: PROBE_WARNING_MS,
            ..Throttling::default()
        };
        throttling.add(&timings);
        throttling.add(&QueryTimings::from_runs(&[900, 880], &[]));
        throttling.conclude();
        assert_eq!(
            (
                throttling.queries,
                throttling.throttled_queries,
                throttling.throttled_runs,
                throttling.retry_ms
            ),
            (2, 1, 1, 61_200)
        );
        assert!(throttling.throttled());
        assert_eq!(throttling.warnings.len(), 2, "{:?}", throttling.warnings);
        assert!(throttling.warnings[1].contains("20900 ms after"));

        // The service's reason for a refusal is kept once, however often it recurs.
        throttling.note(&throttled);
        throttling.note(&throttled);
        assert_eq!(throttling.reasons, vec!["Retry in 60 seconds.".to_owned()]);
    }

    #[test]
    fn a_run_without_retries_has_no_retry_fields() {
        let timings = QueryTimings::from_runs(&[2_000, 900, 950], &vec![Default::default(); 3]);
        assert_eq!(timings.unthrottled_median_warm_ms(), Some(925));
        let json = serde_json::to_string(&timings).unwrap();
        assert_eq!(
            json,
            r#"{"coldMs":2000,"warmMs":[900,950],"medianWarmMs":925}"#
        );
        let mut quiet = Throttling {
            probe_before_ms: vec![850],
            probe_after_ms: vec![900],
            probe_warning_ms: PROBE_WARNING_MS,
            ..Throttling::default()
        };
        quiet.add(&timings);
        quiet.conclude();
        assert!(!quiet.throttled());
    }

    fn limits(runs: usize, query_ms: u64, worksheet_ms: u64) -> QueryLimits {
        QueryLimits {
            runs,
            query: Duration::from_millis(query_ms),
            worksheet: Duration::from_millis(worksheet_ms),
        }
    }

    fn timed_out(limit: Duration) -> rfm_fabric::dax::DaxError {
        rfm_fabric::dax::DaxError::TimedOut { limit }
    }

    #[test]
    fn every_run_is_given_the_query_limit_while_the_worksheet_has_time() {
        let mut given = Vec::new();
        let (last, times) = timed_runs(&limits(3, 100, 60_000), |limit| {
            given.push(limit);
            Ok((given.len(), 0))
        })
        .unwrap_or_else(|_| panic!("the runs should pass"));
        assert_eq!((last, times.len()), (3, 3));
        assert!(given.iter().all(|l| *l == Duration::from_millis(100)));
    }

    #[test]
    fn a_run_that_times_out_stops_the_runs_and_is_not_repeated() {
        let mut calls = 0;
        let failed = timed_runs::<()>(&limits(6, 100, 60_000), |limit| {
            calls += 1;
            if calls == 2 {
                Err(timed_out(limit))
            } else {
                Ok(((), 0))
            }
        });
        assert_eq!(calls, 2);
        let Err(RunsFailed::TimedOut(failure)) = failed else {
            panic!("expected a timeout")
        };
        let SheetFailure::QueryTimedOut {
            run,
            limit_seconds,
            worksheet_limit_seconds,
            ..
        } = &failure
        else {
            panic!("expected a timeout")
        };
        assert_eq!(
            (*run, *limit_seconds, *worksheet_limit_seconds),
            (1, 0.1, 60.0)
        );
        assert_eq!(failure.class(), "queryTimedOut");
        assert!(
            failure.message().contains("warm run 1"),
            "{}",
            failure.message()
        );
    }

    #[test]
    fn a_wait_for_the_request_quota_is_neither_run_time_nor_worksheet_time() {
        // Each run sleeps 60 ms and reports all but 10 ms of what it slept as "waiting for the
        // quota" (measured, so a loaded machine's oversleep is wait, not query time): 3 runs
        // take at least 180 ms of wall time against a 100 ms worksheet limit, but about 30 ms
        // of it is query time.
        let failed = timed_runs::<()>(&limits(3, 1_000, 100), |_| {
            let started = Instant::now();
            std::thread::sleep(Duration::from_millis(60));
            let waited = started.elapsed().saturating_sub(Duration::from_millis(10));
            Ok(((), u64::try_from(waited.as_millis()).unwrap_or(u64::MAX)))
        });
        let Ok(((), times)) = failed else {
            panic!("the quota's waits should not spend the worksheet's limit")
        };
        assert_eq!(times.len(), 3);
        assert!(times.iter().all(|t| *t < 50), "{times:?}");
    }

    #[test]
    fn the_worksheet_limit_shortens_the_last_runs_and_ends_them() {
        let mut given = Vec::new();
        let failed = timed_runs::<()>(&limits(10, 1_000, 120), |limit| {
            given.push(limit);
            std::thread::sleep(Duration::from_millis(50));
            Ok(((), 0))
        });
        assert!(matches!(failed, Err(RunsFailed::TimedOut(_))));
        // 50 ms each: the third run gets what is left (under 120 ms), and no run starts once
        // the worksheet's 120 ms are spent.
        assert!(given.len() <= 3, "{given:?}");
        assert!(
            given.iter().all(|l| *l <= Duration::from_millis(120)),
            "{given:?}"
        );
    }

    #[test]
    fn another_query_error_is_not_a_timeout() {
        let failed = timed_runs::<()>(&limits(2, 100, 1_000), |_| {
            Err(rfm_fabric::dax::DaxError::Truncated {
                rows_returned: 0,
                code: None,
                message: "m".to_owned(),
            })
        });
        assert!(matches!(failed, Err(RunsFailed::Dax(_))));
    }

    #[test]
    fn memory_limit_names_the_service_refusal_and_measures_the_query() {
        let error = "the DAX query failed (HTTP 400): Resource Governance: This query uses more \
                     memory than the configured limit. Details: consumed memory 1024 MB, \
                     memory limit 1024 MB.";
        let text = "EVALUATE ROW(\"café\", SUM('T'[N]), \"n\", COUNTROWS('T'))";
        assert_eq!(
            SheetFailure::memory_limit(error, text),
            Some(SheetFailure::QueryMemoryLimit {
                limit_mb: Some(1024),
                bytes: text.len(),
                aggregate_calls: 2,
                message: error.to_owned(),
            })
        );
        let without_limit =
            "Resource Governance: This query uses more memory than the configured limit.";
        let failure = SheetFailure::memory_limit(without_limit, text).unwrap();
        assert_eq!(
            failure.message(),
            format!(
                "queryMemoryLimit: Fabric refused the query under its memory limit \
                 (limit not stated): {} bytes, 2 aggregate calls",
                text.len()
            )
        );
    }

    #[test]
    fn memory_limit_does_not_name_a_syntax_error() {
        let error = "the DAX query failed (HTTP 400): The syntax for 'memory' is incorrect";
        assert!(SheetFailure::memory_limit(error, "EVALUATE ROW(").is_none());
    }

    #[test]
    fn statistics_not_computed_say_whether_the_stored_ones_are_used() {
        let why = "this version's statistics program has not run on this staged copy";
        let stored = not_computed(why, true, false, "rayfin-migrate migrate statistics");
        assert_eq!(
            stored,
            "this version's statistics program has not run on this staged copy; this run may \
             not compute them: the stored statistics are used; run `rayfin-migrate migrate \
             statistics` or restage to make them current"
        );
        // A stored document refuses nothing by itself: no blocker is named.
        assert!(!stored.contains("statistics:missing"));
        let none = not_computed(why, false, false, "rayfin-migrate migrate statistics");
        assert!(none.ends_with(
            "none are stored: a rule that needs them blocks as statistics:missing (run \
             `rayfin-migrate migrate statistics` or restage)"
        ));
        assert!(!not_computed(why, true, true, "c").contains("restage"));
    }

    #[test]
    fn memory_limit_does_not_name_a_guard_refusal() {
        let error = "the DAX query failed (HTTP 400): the view shows missing values";
        assert!(
            SheetFailure::memory_limit(error, "EVALUATE ERROR(\"the view shows missing values\")")
                .is_none()
        );
    }

    #[test]
    fn a_timed_out_worksheet_fails_g1_with_its_class_and_never_passes() {
        let mut score = SheetScore {
            name: "s".to_owned(),
            planned: true,
            blockers: Vec::new(),
            warnings: Vec::new(),
            held: Vec::new(),
            query: None,
            rows: None,
            g1: None,
            classes: Vec::new(),
            clock_matched_earlier: None,
            geographic: None,
            failure: None,
            error: None,
            domains: Vec::new(),
            guards: Vec::new(),
            totals: Vec::new(),
        };
        score.fail(SheetFailure::QueryTimedOut {
            run: 0,
            limit_seconds: 120.0,
            worksheet_limit_seconds: 300.0,
            seconds: 120.2,
        });
        assert_eq!(score.g1, Some(GateOutcome::Fail));
        assert!(!score.passed());
        let json = serde_json::to_value(&score).unwrap_or_default();
        assert_eq!(json["failure"]["class"], "queryTimedOut");
        assert_eq!(json["failure"]["limitSeconds"], 120.0);
        assert_eq!(json["g1"], "fail");
    }

    #[test]
    fn a_guards_refusal_fails_g1_with_its_class_and_another_error_does_not() {
        let guards = [RuntimeGuard {
            kind: GuardKind::FullRange,
            subject: "T[c]".to_owned(),
            message: "the view shows missing values".to_owned(),
        }];
        let raised = "the DAX query failed (HTTP 400, DatasetExecuteQueriesError): Query (38, 36) \
                      the view shows missing values";
        let Some(failure) = SheetFailure::refusal(&guards, raised) else {
            panic!("a guard's error is a refusal");
        };
        let mut score = SheetScore {
            name: "s".to_owned(),
            planned: true,
            blockers: Vec::new(),
            warnings: Vec::new(),
            held: Vec::new(),
            query: None,
            rows: None,
            g1: None,
            classes: Vec::new(),
            clock_matched_earlier: None,
            geographic: None,
            failure: None,
            error: None,
            domains: Vec::new(),
            guards: vec![GuardKind::FullRange],
            totals: Vec::new(),
        };
        score.fail(failure);
        assert!(!score.passed());
        let json = serde_json::to_value(&score).unwrap_or_default();
        assert_eq!(json["g1"], "fail");
        assert_eq!(json["failure"]["class"], "refused");
        assert_eq!(json["failure"]["guard"], "fullRange");
        assert_eq!(json["guards"][0], "fullRange");
        assert!(SheetFailure::refusal(&guards, "the DAX query failed: a syntax error").is_none());
        assert!(SheetFailure::refusal(&[], raised).is_none());
    }

    #[test]
    fn a_text_extreme_refusal_holds_the_worksheet_at_run_without_a_g1() {
        let mut score = SheetScore {
            name: "s".to_owned(),
            planned: true,
            blockers: Vec::new(),
            warnings: Vec::new(),
            held: Vec::new(),
            query: None,
            rows: None,
            g1: Some(GateOutcome::Pass),
            classes: Vec::new(),
            clock_matched_earlier: None,
            geographic: None,
            failure: None,
            error: None,
            domains: Vec::new(),
            guards: vec![GuardKind::TextExtremeUndecided],
            totals: Vec::new(),
        };
        score.hold(
            &rfm_plan::blockers::TEXT_EXTREME_UNDECIDED,
            "a partition holds more than one text".to_owned(),
        );
        assert!(!score.passed());
        let json = serde_json::to_value(&score).unwrap_or_default();
        assert!(json.get("g1").is_none());
        assert!(json.get("failure").is_none());
        assert_eq!(json["held"][0]["construct"], "textExtremeUndecided");
        assert_eq!(json["held"][0]["code"], "PLN0202");
    }

    #[test]
    fn only_the_guards_the_staged_data_decides_hold_a_worksheet_at_run() {
        let held = |g| held_at_run(g).map(|c| c.name);
        assert_eq!(held(GuardKind::AreaPadding), Some("areaPaddingNeeded"));
        assert_eq!(held(GuardKind::AliasOrder), Some("aliasOrderNeeded"));
        assert_eq!(
            held(GuardKind::DomainCompletion),
            Some("domainCompletionNeeded")
        );
        assert_eq!(
            held(GuardKind::TextExtremeUndecided),
            Some("textExtremeUndecided")
        );
        for refusal in [
            GuardKind::FullRange,
            GuardKind::CalcSortTies,
            GuardKind::TextRankNull,
            GuardKind::TextRunEnd,
        ] {
            assert_eq!(held(refusal), None, "{refusal:?}");
        }
    }

    #[test]
    fn scenarios_are_taken_once_in_order() {
        let given = ["b", "a", "b"].map(str::to_owned);
        assert_eq!(distinct(&given), ["b", "a"]);
    }

    #[test]
    fn a_model_id_names_the_model_by_default() {
        let mut options = MigrateOptions::new(
            PathBuf::from("book.twbx"),
            "https://example.com/v".to_owned(),
            "s1".to_owned(),
            PathBuf::from("out"),
            "ws".to_owned(),
            "rfm_x_lakehouse".to_owned(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (options.model_id.as_str(), options.model_name.as_str()),
            ("s1", "rfm_x_model_s1")
        );
        options.set_model_id("m1").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (options.model_id.as_str(), options.model_name.as_str()),
            ("m1", "rfm_x_model_m1")
        );
        assert!(options.set_model_id("M__1").is_err());
        assert_eq!(options.staging_id, "s1");
    }

    #[test]
    fn orphan_report_is_empty_without_markers_and_names_each_outcome_in_order() {
        let current_pid = 43;
        assert_eq!(orphan_report(&[], current_pid), (Vec::new(), None));
        let orphans = [
            OrphanOutcome::HeldByLiveRun,
            OrphanOutcome::Unreadable,
            OrphanOutcome::Gone,
            OrphanOutcome::Ended {
                status: "Completed".to_owned(),
            },
            OrphanOutcome::Cancelled,
            OrphanOutcome::MayBeRunning {
                message: "cancel not confirmed".to_owned(),
            },
            OrphanOutcome::NotChecked {
                error: "401 Unauthorized".to_owned(),
            },
        ]
        .into_iter()
        .enumerate()
        .map(|(i, outcome)| {
            Orphan::new(
                if i == 4 {
                    "sparkSession"
                } else {
                    "notebookJob"
                },
                format!("job-{i}"),
                (i > 1).then(|| "the stage".to_owned()),
                (i > 1).then_some(if i == 5 { current_pid } else { 42 }),
                outcome,
            )
        })
        .collect::<Vec<_>>();
        let (lines, reason) = orphan_report(&orphans, current_pid);
        assert_eq!(
            lines,
            [
                "warning: an earlier run's notebookJob job-0 (unknown, process unknown): held by a live run",
                "warning: an earlier run's notebookJob job-1 (unknown, process unknown): unreadable",
                "warning: an earlier run's notebookJob job-2 (the stage, process 42): gone",
                "warning: an earlier run's notebookJob job-3 (the stage, process 42): ended (Completed)",
                "warning: an earlier run's sparkSession job-4 (the stage, process 42): cancelled",
                "warning: this run's notebookJob job-5 (the stage, process 43): may be running: cancel not confirmed",
                "warning: an earlier run's notebookJob job-6 (the stage, process 42): not checked: 401 Unauthorized",
            ],
        );
        assert_eq!(
            reason.as_deref(),
            Some(
                "held by a live run; unreadable; gone; ended (Completed); cancelled; may be running; not checked"
            ),
        );
    }

    #[test]
    fn a_second_spark_job_waits_until_the_first_leaves_the_lane() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state").join("spark.lock");
        let (first, waited) = hold_lane(&path).unwrap();
        assert!(waited < 1.0);
        let (tx, rx) = std::sync::mpsc::channel();
        let (started_tx, started) = std::sync::mpsc::channel();
        let waiter = {
            let path = path.clone();
            std::thread::spawn(move || {
                started_tx.send(()).unwrap();
                let (held, _) = hold_lane(&path).unwrap();
                let entered = std::time::Instant::now();
                tx.send(()).unwrap();
                drop(held);
                entered
            })
        };
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "a second Spark job started while the first held the lane"
        );
        // On the clock both threads read: the waiter's own measure of its wait depends on when
        // it was scheduled, which a loaded machine delays.
        let released = std::time::Instant::now();
        drop(first);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            waiter.join().unwrap() >= released,
            "the second job entered the lane before the first left it"
        );
    }

    /// A query service that answers every query with the same error and records what it was
    /// sent.
    struct Refusing {
        error: fn(Duration) -> rfm_fabric::dax::DaxError,
        sent: std::cell::RefCell<Vec<String>>,
    }

    impl QueryService for Refusing {
        fn execute_within(
            &self,
            query: &rfm_fabric::dax::DaxQuery,
            limit: Duration,
        ) -> Result<rfm_fabric::dax::DaxResult, rfm_fabric::dax::DaxError> {
            self.sent.borrow_mut().push(query.text.clone());
            Err((self.error)(limit))
        }

        fn quota_per_minute(&self) -> u32 {
            0
        }
    }

    const FUSED_TEXT: &str = "EVALUATE SUMMARIZECOLUMNS('T'[Area], \"A\", SUM('T'[N]), \
                              \"B\", AVERAGE('T'[N]), \"@grain\", 1)";

    /// Runs the fixture's fused query (`fused-1`, members `One` passing and `Two` failing G1
    /// on their own) through [`Run::query_fused`] against `service`; returns its score and
    /// what the run said.
    fn query_fused_against(service: &Refusing) -> (FusedScore, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let http = rfm_fabric::HttpClient::new(Arc::new(rfm_fabric::EnvTokenProvider::new()));
        let clients = Clients {
            fabric: FabricClient::new(http.clone()),
            onelake: OneLakeClient::new(http.clone(), "ws"),
            powerbi: PowerBiClient::new(http),
        };
        let options = MigrateOptions::new(
            PathBuf::from("w.twbx"),
            "https://example.org/views/v".to_owned(),
            "s".to_owned(),
            dir.path().to_owned(),
            "workspace".to_owned(),
            "rfm_t_lakehouse".to_owned(),
        )
        .unwrap();
        let fused = crate::fusion::tests::fused();
        let plan: DataPlan = serde_json::from_value(serde_json::json!({
            "workbook": "wb:W",
            "worksheets": [
                {"worksheet": "ws:One", "name": "One"},
                {"worksheet": "ws:Two", "name": "Two"},
            ],
        }))
        .unwrap();
        let planned = Planned {
            scenario: DEFAULT_SCENARIO.to_owned(),
            dir: dir.path().join("plan"),
            plan,
            artifacts: BTreeMap::new(),
            rendered: BTreeMap::new(),
            rendered_fused: Vec::new(),
            clock_undecided: BTreeMap::new(),
            requests: Vec::new(),
            request_groups: Vec::new(),
            rendered_domains: BTreeMap::new(),
            saved_measure_controls: Arc::default(),
        };
        let golden =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../assemble/tests/golden/capture.json");
        let capture: OracleCapture = read_json(&golden, "an oracle capture").unwrap().unwrap();
        let slugs: BTreeMap<NodeId, String> = [("ws:One", "one"), ("ws:Two", "two")]
            .into_iter()
            .map(|(id, slug)| (id.parse().unwrap(), slug.to_owned()))
            .collect();
        let score = |name: &str, g1| SheetScore {
            geographic: None,
            name: name.to_owned(),
            planned: true,
            blockers: Vec::new(),
            warnings: Vec::new(),
            held: Vec::new(),
            query: None,
            rows: Some(1),
            g1: Some(g1),
            classes: Vec::new(),
            clock_matched_earlier: None,
            failure: None,
            error: None,
            domains: Vec::new(),
            guards: Vec::new(),
            totals: Vec::new(),
        };
        let scores = [
            score("One", GateOutcome::Pass),
            score("Two", GateOutcome::Fail),
        ];
        let mut said = Vec::new();
        let mut progress = |line: &str| said.push(line.to_owned());
        let mut run = Run {
            clients: &clients,
            options: &options,
            redactor: Redactor::new(),
            steps: BTreeMap::new(),
            progress: &mut progress,
            artifacts: BTreeMap::new(),
            g0: None,
            content_key: String::new(),
            several_scenarios: false,
            // Measured already: the throttling probe is not this test's.
            throttling: Some(Throttling::default()),
            unheld_dates: Vec::new(),
            evidence: None,
            hovers: None,
            tab_pages: None,
            geocoded: Vec::new(),
            items: WorkspaceItems::default(),
            spark: None,
            spark_fallback: None,
        };
        let fused_score = run
            .query_fused(
                service,
                &capture,
                &planned,
                (&fused, Some(FUSED_TEXT)),
                &slugs,
                &scores,
            )
            .expect("both members are chosen");
        drop(run);
        (fused_score, said)
    }

    fn refusing(error: fn(Duration) -> rfm_fabric::dax::DaxError) -> Refusing {
        Refusing {
            error,
            sent: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn query_empty_against(
        templates: Option<Templates>,
        labels: [&str; 2],
    ) -> (G1Report, G1Report) {
        use serde_json::json;

        const WORKSHEET: &str = "Segment Summary";
        const FIELD: &str = "[federated.golden].[:Measure Names]";
        const FILTER: &str = "filter:Segment Summary/1";
        const INPUT: &str = "control:filter:Segment Summary/1";
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assemble/tests/golden");
        let loaded = load(&golden.join("golden-orders.twb")).unwrap();
        let mut capture = serde_json::to_value(
            read_json::<OracleCapture>(&golden.join("capture.json"), "an oracle capture")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let values = labels
            .iter()
            .enumerate()
            .map(|(i, label)| json!({"value": format!("id{i}"), "formatted": label}))
            .collect::<Vec<_>>();
        capture["scenarios"] = json!([{
            "id": "none",
            "steps": [],
            "state": {
                "activeSheet": WORKSHEET, "parameters": [], "selections": [],
                "filters": [{"worksheet": WORKSHEET, "filters": {
                    "status": "captured", "filters": [{
                        "fieldName": "Measure Names", "fieldId": FIELD, "filterType": "categorical",
                        "domains": {
                            "database": {"status": "captured", "values": values},
                            "relevant": {"status": "captured", "values": []}
                        }
                    }]
                }}]
            },
            "sheets": [{
                "name": WORKSHEET, "sheetType": "worksheet", "timings": {},
                "worksheets": [{"name": WORKSHEET, "timings": {"readMs": 1}, "data": {
                    "status": "captured", "columns": [], "rowCount": 0, "rows": []
                }}]
            }],
            "timings": {"totalMs": 1, "stepsMs": []}
        }]);
        let capture: OracleCapture = serde_json::from_value(capture).unwrap();
        let mut plan: DataPlan = serde_json::from_value(json!({
            "workbook": "wb:W",
            "worksheets": [{
                "worksheet": "ws:Segment Summary", "name": WORKSHEET,
                "nothing": {"reason": "noMeasureTicked", "filter": FILTER, "origin": {"kind": "control"}}
            }],
            "inputs": [{
                "kind": "filter", "id": INPUT, "caption": "Measure Names", "shape": "members",
                "valueTypes": ["string"], "default": {"kind": "all"},
                "source": {"kind": "control", "filters": [FILTER], "worksheets": ["ws:Segment Summary"]}
            }]
        })).unwrap();
        let control = serde_json::from_value(json!({
            "filter": FILTER, "oracleField": FIELD, "listing": "members", "input": INPUT,
            "measures": [{"id": "id0", "label": "Profit"}, {"id": "id1", "label": "Sales"}]
        }))
        .unwrap();
        let rendered = if let Some(mode) = templates {
            let module = serde_json::from_value(json!({
                "status": "complete",
                "inputs": [{"input": INPUT, "effect": "shape"}],
                "variants": [
                    {"status": "empty", "when": [{"tests": [{
                        "kind": "isEmpty", "input": INPUT, "members": ["id0", "id1"], "outcome": true
                    }]}]},
                    {"status": "served", "template": {"segments": [{"kind": "text", "text": "EVALUATE ROW(\"V\", 1)"}]},
                     "result": []}
                ]
            })).unwrap();
            let applied = |empty| crate::scenario::Applied {
                model: loaded.resolution.model.clone(),
                state: if empty {
                    BTreeMap::from([(
                        INPUT.to_owned(),
                        rfm_ir::plan::FilterPredicate::Empty.into(),
                    )])
                } else {
                    BTreeMap::new()
                },
                set_by: BTreeMap::new(),
                rewritten: Vec::new(),
                rewritten_targets: BTreeMap::new(),
            };
            let empty = applied(true);
            let saved = applied(false);
            for (own, source) in [(&empty, &saved), (&saved, &empty)] {
                assert!(matches!(
                    template_query(
                        &plan.inputs,
                        &module,
                        own,
                        source,
                        Templates::RenderOtherVariant
                    ),
                    Err(TemplateQueryError::EmptyVariant)
                ));
            }
            let own = if mode == Templates::RenderOtherState {
                plan.worksheets[0].nothing = None;
                &saved
            } else {
                &empty
            };
            let rendering = template_query(&plan.inputs, &module, own, &empty, mode).unwrap();
            assert!(matches!(rendering.answer, TemplateAnswer::ShowsNothing));
            BTreeMap::from([(WORKSHEET.to_owned(), Ok(TemplateAnswer::ShowsNothing))])
        } else {
            BTreeMap::new()
        };
        let dir = tempfile::tempdir_in(".").unwrap();
        let saved_measure_controls = Arc::new(BTreeMap::from([(
            plan.worksheets[0].worksheet.clone(),
            control,
        )]));
        let planned = Planned {
            scenario: "none".to_owned(),
            dir: dir.path().to_owned(),
            plan,
            artifacts: BTreeMap::new(),
            rendered,
            rendered_fused: Vec::new(),
            clock_undecided: BTreeMap::new(),
            requests: Vec::new(),
            request_groups: Vec::new(),
            rendered_domains: BTreeMap::new(),
            saved_measure_controls,
        };
        let http = rfm_fabric::HttpClient::new(Arc::new(NoTokens));
        let clients = Clients {
            fabric: FabricClient::new(http.clone()),
            onelake: OneLakeClient::new(http.clone(), "ws"),
            powerbi: PowerBiClient::new(http),
        };
        let mut options = MigrateOptions::new(
            PathBuf::from("w.twbx"),
            "https://example.test/views/v".to_owned(),
            "s".to_owned(),
            dir.path().to_owned(),
            "workspace".to_owned(),
            "rfm_t_lakehouse".to_owned(),
        )
        .unwrap();
        options.domains = true;
        options.templates = templates;
        let mut run = Run {
            clients: &clients,
            options: &options,
            redactor: Redactor::new(),
            steps: BTreeMap::new(),
            progress: &mut |_| {},
            artifacts: BTreeMap::new(),
            g0: None,
            content_key: String::new(),
            several_scenarios: false,
            throttling: None,
            unheld_dates: Vec::new(),
            evidence: None,
            hovers: None,
            tab_pages: None,
            geocoded: Vec::new(),
            items: WorkspaceItems::default(),
            spark: None,
            spark_fallback: None,
        };
        let service = refusing(timed_out);
        let (score, _) = run
            .query_scenario(
                &service,
                &capture,
                &loaded,
                &planned,
                &BTreeSet::from([WORKSHEET.to_owned()]),
            )
            .unwrap();
        assert!(service.sent.borrow().is_empty(), "{:?}", service.sent);
        let worksheet = &score.worksheets[0];
        assert_eq!(
            (worksheet.rows, worksheet.g1),
            (Some(0), Some(GateOutcome::Pass))
        );
        assert!(worksheet.query.is_none() && worksheet.domains[0].query.is_none());
        let g1 = read_json(
            &dir.path().join("g1/segment_summary.json"),
            "the empty worksheet's G1 report",
        )
        .unwrap()
        .unwrap();
        let mut domains: Vec<G1Report> = read_json(
            &dir.path().join("domains/segment_summary.json"),
            "the static domain's report",
        )
        .unwrap()
        .unwrap();
        (g1, domains.pop().unwrap())
    }

    #[test]
    fn the_empty_state_plan_judges_the_saved_control_list_without_issuing_a_query() {
        let (g1, domain) = query_empty_against(None, ["Profit", "Sales"]);
        assert!(g1.notes.iter().any(|note| note.contains("noMeasureTicked")));
        assert_eq!(domain.outcome, GateOutcome::Pass);
    }

    #[test]
    fn an_empty_template_answer_judges_the_saved_list_without_issuing_a_query() {
        for mode in [Templates::Render, Templates::RenderOtherState] {
            let (g1, domain) = query_empty_against(Some(mode), ["Profit", "Sales"]);
            assert!(g1.notes.iter().any(|note| note.contains("noMeasureTicked")));
            assert_eq!(domain.outcome, GateOutcome::Pass);
        }
    }

    #[test]
    fn the_empty_leg_fails_the_domain_gate_when_the_list_differs_not_g1() {
        let (g1, domain) = query_empty_against(None, ["Sales", "Profit"]);
        assert_eq!(g1.outcome, GateOutcome::Pass);
        assert_eq!(domain.outcome, GateOutcome::Fail);
        assert!(
            domain
                .notes
                .iter()
                .any(|note| note.contains("item 1 differs"))
        );
    }

    /// Every chosen member is listed with its own G1 and `detail`, and none has a G1 of its
    /// own from the fused result.
    fn assert_members(score: &FusedScore, detail: &str) {
        let members: Vec<_> = score
            .members
            .iter()
            .map(|m| (m.name.as_str(), m.own_g1, m.g1, m.rows, m.error.as_deref()))
            .collect();
        assert_eq!(
            members,
            [
                ("One", Some(GateOutcome::Pass), None, None, Some(detail)),
                ("Two", Some(GateOutcome::Fail), None, None, Some(detail)),
            ]
        );
        assert!(!score.passed());
        assert_eq!((score.query.as_ref(), score.rows), (None, None));
    }

    #[test]
    fn a_fused_query_refused_for_memory_lists_every_member_with_the_measured_refusal() {
        let service = refusing(|_| rfm_fabric::dax::DaxError::Query {
            status: 400,
            code: Some("DatasetExecuteQueriesError".to_owned()),
            message: "Resource Governance: This query uses more memory than the configured \
                      limit. Details: consumed memory 1024 MB, memory limit 1024 MB."
                .to_owned(),
            engine_code: None,
        });
        let (score, said) = query_fused_against(&service);
        // Sent once, and no member is queried again on its own after the refusal.
        assert_eq!(*service.sent.borrow(), [FUSED_TEXT]);
        let error = "the DAX query failed (HTTP 400, DatasetExecuteQueriesError): Resource \
                     Governance: This query uses more memory than the configured limit. \
                     Details: consumed memory 1024 MB, memory limit 1024 MB.";
        assert_eq!(score.error.as_deref(), Some(error));
        let json = serde_json::to_value(&score).unwrap();
        assert_eq!(json["failure"]["class"], "queryMemoryLimit");
        assert_eq!(json["failure"]["limitMb"], 1024);
        // Measured on the text as sent, which the run recorded before sending it.
        assert_eq!(json["failure"]["bytes"], FUSED_TEXT.len());
        assert_eq!(json["failure"]["aggregateCalls"], 2);
        let detail = format!(
            "`fused-1`: queryMemoryLimit: Fabric refused the query under its memory limit \
             (1024 MB): {} bytes, 2 aggregate calls",
            FUSED_TEXT.len()
        );
        assert_members(&score, &detail);
        assert!(
            said.iter().any(|line| line == &detail.replace('`', "")),
            "{said:?}"
        );
    }

    #[test]
    fn a_fused_query_failing_otherwise_lists_every_member_with_its_error_and_no_class() {
        let service = refusing(|_| rfm_fabric::dax::DaxError::Query {
            status: 400,
            code: None,
            message: "Query (1, 11) Failed to resolve name 'x'.".to_owned(),
            engine_code: None,
        });
        let (score, _) = query_fused_against(&service);
        assert_eq!(*service.sent.borrow(), [FUSED_TEXT]);
        let error = "the DAX query failed (HTTP 400): Query (1, 11) Failed to resolve name 'x'.";
        assert_eq!(score.error.as_deref(), Some(error));
        assert!(score.failure.is_none());
        assert!(
            serde_json::to_value(&score)
                .unwrap()
                .get("failure")
                .is_none()
        );
        assert_members(&score, &format!("`fused-1`: {error}"));
    }

    #[test]
    fn a_fused_query_that_times_out_lists_every_member_with_the_timeout() {
        let service = refusing(|limit| rfm_fabric::dax::DaxError::TimedOut { limit });
        let (score, _) = query_fused_against(&service);
        // The cold run timed out: no warm run follows.
        assert_eq!(*service.sent.borrow(), [FUSED_TEXT]);
        let Some(failure @ SheetFailure::QueryTimedOut { run: 0, .. }) = &score.failure else {
            panic!("expected the cold run's timeout: {:?}", score.failure)
        };
        assert_eq!(failure.class(), "queryTimedOut");
        assert_eq!(score.error.as_deref(), Some(failure.message().as_str()));
        assert_members(&score, &format!("`fused-1`: {}", failure.message()));
    }

    #[test]
    fn a_worksheet_whose_plan_differs_over_the_clock_window_is_held_as_stale() {
        let xml =
            include_str!("../../plan/tests/fixtures/clock_variants.twb").replace("\r\n", "\n");
        let raw = rfm_tableau::read(
            std::io::Cursor::new(xml.as_bytes()),
            "Clock.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let names = NameMap::synthetic(&workbook);
        // 14 March in Los Angeles, 15 March in UTC.
        let at = "2024-03-15T03:20:30Z";
        let base = PlanOptions::default();
        let experiments = Experiments::default();
        let plan = rfm_plan::plan_with(
            &model,
            &names,
            &PlanOptions {
                clock: Clock::at(at, Zone::UTC),
                ..base
            },
            &experiments,
        )
        .plan;
        let holds = |zones: &[Zone], window: u64| {
            let clock = ClockCandidates {
                at,
                zones,
                window: Duration::from_secs(window),
            };
            clock_holds(&model, &names, &plan, &base, &experiments, &clock)
        };
        let stale = holds(&[Zone::UTC], 86_400);
        // The date shown differs a day earlier: held when the worksheet fails.
        let shown = &stale["Shown Today"];
        assert_eq!(shown.reason, NotEvaluableReason::ClockStale);
        let message = &shown.message;
        assert!(
            message.contains("2024-03-15T03:20:30 in UTC")
                && message.contains("2024-03-14T03:20:30 in UTC"),
            "{message}"
        );
        // The query of the earlier reading is kept, to be run when the worksheet fails.
        let (reading, earlier) = shown.earlier.as_ref().unwrap();
        assert_eq!(reading, "2024-03-14T03:20:30 in UTC");
        let now = plan.worksheets.iter().find(|w| w.name == "Shown Today");
        assert_ne!(now.and_then(|w| w.query.as_ref()), Some(earlier));
        // A query that writes the clock differs in its text a day earlier, whether or not its
        // rows would (`YEAR([Sold On]) = YEAR(TODAY())`); a switch folds the clock away, and
        // the same branch a day earlier is the same plan: judged as today.
        assert_eq!(
            stale.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "Age Band",
                "Days Since Last",
                "Month To Date",
                "Recent Amount",
                "Shown Today",
                "This Year Filter",
                "Until Now Filter",
                "Window Filter",
            ]
        );
        assert!(!stale.contains_key("Year Switch"), "{stale:?}");
        assert!(!stale.contains_key("Month Switch"), "{stale:?}");
        assert!(
            holds(&[Zone::UTC], 0).is_empty(),
            "no window compares nothing"
        );
        // A zone that is not decided is named before a stale view.
        let la = Zone::parse("America/Los_Angeles").unwrap();
        let both = holds(&[Zone::UTC, la], 86_400);
        assert_eq!(
            both["Shown Today"].reason,
            NotEvaluableReason::ClockZoneUndecided
        );
        assert!(both["Shown Today"].earlier.is_none());
    }

    #[test]
    fn a_stale_clock_holds_a_fail_and_never_a_pass() {
        let report = |outcome: &str| -> G1Report {
            serde_json::from_value(serde_json::json!({
                "scenario": "default",
                "worksheet": "Shown Today",
                "outcome": outcome,
                "classes": if outcome == "fail" { vec!["rowCount"] } else { vec![] },
                "rows": {"oracle": 1, "candidate": 1},
            }))
            .unwrap()
        };
        let stale = ClockHold {
            reason: NotEvaluableReason::ClockStale,
            message: "differs a day earlier".to_owned(),
            earlier: None,
        };
        // A pass at the capture's time is a pass, whatever the plan a day earlier.
        let mut passed = report("pass");
        hold_clock(Some(&stale), &mut passed);
        assert_eq!(passed.outcome, GateOutcome::Pass);
        assert!(passed.notes[0].contains("passes at the capture's time"));
        // A fail whose plan is the same a day earlier is judged as it is.
        let mut failed = report("fail");
        hold_clock(None, &mut failed);
        assert_eq!(failed.outcome, GateOutcome::Fail);
        // A fail whose plan differs a day earlier is held.
        let mut held = report("fail");
        hold_clock(Some(&stale), &mut held);
        assert_eq!(held.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            held.not_evaluable.as_ref().map(|n| n.reason),
            Some(NotEvaluableReason::ClockStale)
        );
        assert!(held.classes.is_empty());
        // An undecided zone holds a pass too.
        let zone = ClockHold {
            reason: NotEvaluableReason::ClockZoneUndecided,
            message: "zones".to_owned(),
            earlier: None,
        };
        let mut undecided = report("pass");
        hold_clock(Some(&zone), &mut undecided);
        assert_eq!(undecided.outcome, GateOutcome::NotEvaluable);
    }

    #[test]
    fn a_stale_fail_is_judged_again_at_the_earlier_reading_of_the_clock() {
        let report = |outcome: &str| -> G1Report {
            serde_json::from_value(serde_json::json!({
                "scenario": "default",
                "worksheet": "Shown Today",
                "outcome": outcome,
                "classes": if outcome == "fail" { vec!["rowCount"] } else { vec![] },
                "rows": {"oracle": 1, "candidate": 1},
            }))
            .unwrap()
        };
        let stale = ClockHold {
            reason: NotEvaluableReason::ClockStale,
            message: "differs a day earlier".to_owned(),
            earlier: None,
        };
        let earlier = "2024-03-14T03:20:30 in UTC";
        // It passes at the earlier reading: a pass.
        let mut matched = report("fail");
        let (hit, _) = clock_earlier(
            Ok((report("pass"), None)),
            Some(&stale),
            earlier,
            &mut matched,
            None,
        );
        assert!(hit);
        assert_eq!(matched.outcome, GateOutcome::Pass);
        assert!(matched.notes.iter().any(|n| n.contains(earlier)));
        // It fails at both readings: a fail, naming both.
        let mut neither = report("fail");
        let (hit, _) = clock_earlier(
            Ok((report("fail"), None)),
            Some(&stale),
            earlier,
            &mut neither,
            None,
        );
        assert!(!hit);
        assert_eq!(neither.outcome, GateOutcome::Fail);
        assert!(
            neither
                .notes
                .iter()
                .any(|n| n.contains("capture's time") && n.contains(earlier)),
            "{:?}",
            neither.notes
        );
        // The earlier query could not be judged: held, as before.
        let mut unrun = report("fail");
        let (hit, _) = clock_earlier(
            Err("no column".to_owned()),
            Some(&stale),
            earlier,
            &mut unrun,
            None,
        );
        assert!(!hit);
        assert_eq!(unrun.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            unrun.not_evaluable.as_ref().map(|n| n.reason),
            Some(NotEvaluableReason::ClockStale)
        );
    }
}
