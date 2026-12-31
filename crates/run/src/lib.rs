//! One run from a workbook to a gated, deployed and source-controlled app
//! (`rayfin-migrate run`).
//!
//! The run calls the data path ([`data`]), plans and generates the app with the data path's
//! queries joined in, installs it in a scratch fleet under the output directory, runs the gates
//! (G6; G2 on the capture's summary data; G4b, G4a and G4c on fixtures; G4b, G4a, G4c and the
//! live-data check on live data through the validation endpoint; G5), deploys it with the
//! `rayfin` CLI and checks the deployed connector path, and lands it in a checkout of the fleet
//! repository. Each step is skipped when its inputs have not changed since the last run into the
//! same output directory ([`steps`]). One scorecard ([`rfm_ir::gates::RunScorecard`]) and its page
//! ([`page`]) record the outcome.
//!
//! Nothing the run writes holds an environment identifier, a token, a user name, the deployed
//! app's address or an absolute path: every text passes through [`steps::Steps::clean`].

pub mod accepted;
pub mod affected;
pub mod batch;
pub mod captures;
pub mod catalog;
pub mod compare;
mod coordinates;
pub mod data;
pub mod deploy;
pub mod deps;
pub mod drawn;
pub mod fingerprint;
pub mod fixture;
pub mod fleet;
mod g3;
pub mod git;
pub mod index;
pub mod judged;
pub mod land;
pub mod landed;
pub mod lane;
pub mod library;
pub mod organize;
pub mod packages;
pub mod page;
pub mod portfolio;
pub mod regen;
pub mod repair;
pub mod rules;
pub mod runner;
pub mod samples;
pub mod score;
pub mod settled;
pub mod steps;
pub mod upgrade;
pub mod util;
pub mod zones;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rfm_assemble::data::DataQueries;
use rfm_assemble::stages::Prepared;
use rfm_fabric::{Audience, FabricClient, HttpClient, PowerBiClient, TokenProvider};
use rfm_ir::app::AppInput;
use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, CarriedStep, CheckScope, DataMode, DeploySummary,
    FailedCheck, FixturePlan, FleetSummary, G2Report, G3Report, G4aReport, G4bReport, G4cReport,
    G5Report, G5Separate, G5Series, G6Report, G6StepKind, GateCard, GateId, GateOutcome,
    LiveDataReport, ModuleConformanceReport, PackagesIdentity, PageTime, RequestPath, RunResult,
    RunScorecard, StepScore, StepStatus, TableauTiming, Tally, ToolIdentity, WorkbookIdentity,
};
use rfm_ir::oracle::OracleCapture;
use rfm_ir::pins::{PinKind, PinStatus};
use rfm_pipeline::run::source::{ReportCapture, ReportInput, SourceRun};
use rfm_validate::gates::toolchain::NodeToolchain;
use rfm_validate::gates::{g2, g4, g5, g6};
use rfm_validate::oracle;
use serde_json::{Value, json};

use crate::fleet::{Checkout, Scratch};
use crate::runner::ModelRunner;
use crate::score::{Identity, Results};
use crate::steps::{Done, Steps};
use crate::util::Hasher;

/// Why a run could not be carried out.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A page does not have exactly one source of its kind and size.
    #[error(transparent)]
    PageShape(#[from] rfm_ir::app::PageShapeError),
    /// The report comparison did not satisfy the shared scorecard contract.
    #[error(transparent)]
    ReportCard(#[from] rfm_ir::gates::ReportCardError),
    /// A file could not be read or written.
    #[error("cannot {action} {path}: {source}")]
    Io {
        /// What was attempted.
        action: &'static str,
        /// The file.
        path: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// JSON could not be read or written.
    #[error("cannot read or write {path} as JSON: {source}")]
    Json {
        /// The file or stream.
        path: String,
        /// The cause.
        #[source]
        source: serde_json::Error,
    },
    /// A step failed.
    #[error("{0}")]
    Step(String),
    /// The run was asked for something it cannot do.
    #[error("{0}")]
    Usage(String),
}

impl Error {
    /// Maps an I/O error on `path`.
    pub fn io<'a>(action: &'static str, path: &'a Path) -> impl Fn(std::io::Error) -> Self + 'a {
        move |source| Self::Io {
            action,
            path: path.display().to_string(),
            source,
        }
    }
}

/// The default number of runs per G5 series.
pub const G5_RUNS: u32 = 10;

/// The longest a run waits for a rendered view the batch is still taking.
pub const EVIDENCE_WAIT: Duration = Duration::from_secs(3600);

/// What to run.
pub struct RunOptions {
    /// The workbook (`.twb` or `.twbx`).
    pub workbook: PathBuf,
    /// The published view's address.
    pub view_url: String,
    /// The output directory.
    pub out: PathBuf,
    /// An oracle capture to use instead of capturing the view.
    pub capture: Option<PathBuf>,
    /// The view `capture` is of when it is not `view_url`: one the batch kept for this workbook
    /// after it could not take the manifest's view ([`rfm_pipeline::MigrateOptions::capture_view`]).
    pub capture_view: Option<String>,
    /// Tableau's rendered view (`oracle evidence`) to compare the app with; `None` for the one
    /// beside `capture` (`<id>.evidence.json` beside `<id>.json`) when there is one.
    pub evidence: Option<PathBuf>,
    /// A marker that exists while the batch is still taking `evidence`: the run starts without
    /// it and waits for the marker to go (at most [`EVIDENCE_WAIT`]) before the gates that read
    /// the view, or before planning when G1's layer-null rule flags a field of the capture, and
    /// then reads it only when the batch gave it ([`captures::given_marker`]). The run concludes
    /// on the view once ([`captures::ViewWait`]).
    pub evidence_pending: Option<PathBuf>,
    /// The staging id.
    pub staging_id: String,
    /// The Fabric workspace.
    pub workspace_id: String,
    /// The lakehouse the data path stages into.
    pub lakehouse: String,
    /// The model id (the model tables, the derive notebook and, by default, the model's name),
    /// when not the staging id. A run on a staged copy other runs share needs its own.
    pub model_id: Option<String>,
    /// The semantic model's name, when not the data path's default.
    pub model: Option<String>,
    /// Whether the run may stage. False on a shared staged copy: one that is not current stops
    /// the data path instead of being replaced.
    pub allow_staging: bool,
    /// The time zones Tableau may have read its clock in (the data path's
    /// [`rfm_pipeline::MigrateOptions::time_zones`]); empty when none is known.
    pub time_zones: Vec<rfm_plan::Zone>,
    /// Tokens for Fabric, OneLake and Power BI.
    pub tokens: Arc<dyn TokenProvider>,
    /// This repository's built TypeScript packages (`kit` and `assembler`).
    pub packages: PathBuf,
    /// The root of the checkout the packages are read from (the parent of [Self::packages]),
    /// for the kit's commit; `None` when not known.
    pub source: Option<PathBuf>,
    /// The commit the tool was built from, with `-dirty` when its sources differed; `unknown`
    /// when not known.
    pub commit: String,
    /// Whether to deploy the app.
    pub deploy: bool,
    /// The fleet checkout: the app's accepted deviations are read from its `main`, and the app
    /// is landed in it unless `no_land`; `None` for neither.
    pub fleet: Option<PathBuf>,
    /// Reads the accepted deviations from `fleet` but does not land the app in it.
    pub no_land: bool,
    /// Swaps the result columns of two fields of this query module (the teeth check of the
    /// join): the fixtures are swapped alike, so only live data can tell.
    pub swap_columns: Option<String>,
    /// Runs every step, even when its inputs have not changed.
    pub force: bool,
    /// Runs per G5 series.
    pub g5_runs: u32,
    /// Loads the app with `?requests=off` in G5: every query sent alone instead of each
    /// dashboard's requests, to compare the two.
    pub g5_requests_off: bool,
    /// Times Tableau and the app through the validation endpoint even without `deploy` (G5 then
    /// informs and judges nothing); without it, a run that does not deploy times neither, and
    /// the data path answers each query once instead of once cold and five times warm.
    pub g5_without_deploy: bool,
    /// A directory of installs shared by runs (see [`deps`]); `None` installs the run's own.
    pub deps: Option<PathBuf>,
    /// A directory of results that do not depend on the run and are reused across runs:
    /// Tableau's timing of a view, for a week; `None` for none.
    pub cache: Option<PathBuf>,
    /// A lock file shared by the runs of a batch: a timed series through the validation endpoint
    /// holds it alone, and the steps that query the model hold it shared, so that no other run
    /// queries during a series (see [`lane`]); `None` for a run on its own.
    pub query_lane: Option<PathBuf>,
    /// A lock file shared by the runs of a batch for the machine: a timed series holds it alone
    /// and the steps that load the machine hold it shared (see [`lane`]); `None` for a run on
    /// its own.
    pub quiet_lane: Option<PathBuf>,
    /// A lock file shared by runs on one capacity, which the data path's Spark jobs hold alone
    /// (`rfm_pipeline::MigrateOptions::spark_lane`); `None` for a run on its own.
    pub spark_lane: Option<PathBuf>,
    /// Leave a job's notebook in the workspace when its job failed
    /// (`rfm_pipeline::MigrateOptions::keep_failed_notebooks`).
    pub keep_failed_notebooks: bool,
    /// Run the Spark programs in one session (`rfm_pipeline::MigrateOptions::spark_session`).
    pub spark_session: bool,
    /// Which staged columns the model also holds for finishing blocked worksheets
    /// (`rfm_pipeline::MigrateOptions::finishing`).
    pub finishing: rfm_plan::FinishingColumns,
    /// Experimental: maps planned from the bundled gazetteer
    /// (`rfm_pipeline::MigrateOptions::experiments`) and drawn by the library's map component
    /// (`rfm_assemble::Inputs::maps`).
    pub experimental_maps: bool,
    /// The operator's choices for landing.
    pub land: land::LandOptions,
    /// The deployed site to measure G5 on in a visible browser a person signs in to (gate G5 on
    /// the deployed path as users reach it); `None` to measure only what needs no person.
    pub g5_site: Option<SignedInSite>,
    /// Runs only what needs no Fabric: the data planned on this machine ([`data::offline`]),
    /// then the app planned, generated and built, and the gates on fixtures (G6, G2, G4a, G4b,
    /// G4c, the modules gate, G3). No workspace is read, no token used, nothing deployed or
    /// landed; G0, G1, the domains and every live gate are not run, and the run never passes.
    /// For comparing how two builds draw the same captures.
    pub fixture_only: bool,
    /// With [`Self::fixture_only`]: the staged copy an earlier run of the data path on Fabric
    /// left (`rfm_pipeline::StagedCopy`: that run's output directory, its `data` directory, or
    /// the file). The offline plan is then made on the copy's names and statistics, with the
    /// rules that read statistics on, as the data path plans; a copy this build would not plan
    /// on is refused with the reason. `None`: synthetic names and no statistics.
    pub statistics: Option<PathBuf>,
    /// An earlier run's output directory to carry the app's offline steps from (G6 with its
    /// fixture build, G2, the gates on fixtures, the modules gate, G3 on fixtures): a step whose
    /// key there is this run's, on the same installed dependencies, is copied instead of run,
    /// and recorded as carried ([`rfm_ir::gates::StepScore::carried`]). `None`: nothing carried.
    pub carry_from: Option<PathBuf>,
    /// Whether the run was told to go on with a corpus sample's capture or rendered view that is
    /// not the pinned one (`fleet run --capture-override`), recorded in the scorecard
    /// ([`rfm_ir::pins::SamplePins::overridden`]).
    pub capture_override: bool,
}

/// The deployed site, measured in a browser a person signs in to.
#[derive(Debug, Clone)]
pub struct SignedInSite {
    /// The site's address; `None` to take the one the deploy reports (a deploy skipped because
    /// nothing changed does not know it). Never written to a file.
    pub url: Option<String>,
    /// A browser profile kept for this purpose, so that the sign-in survives between runs.
    pub profile: PathBuf,
}

/// The outcome of a run.
pub struct Finished {
    /// The scorecard, as written to `scorecard.json`.
    pub scorecard: RunScorecard,
    /// The deployed site's address, when this run deployed it: for the person running the tool,
    /// never written to a file.
    pub url: Option<String>,
}

/// A source comparator's independently declared inventory and comparison evidence.
///
/// Page and visual declarations, page and visual outcomes, exclusions and measure IDs must be in
/// bytewise ID order. Visual reasons must be in declaration order.
pub struct ReportComparison {
    /// Stable source kind.
    pub kind: String,
    /// The definition's digest, computed with [`rfm_ir::gates::report_source_digest`].
    pub source_digest: String,
    /// Whether the supplied record could be used.
    pub evidence_status: rfm_ir::gates::ReportEvidenceStatus,
    /// The capture's RFC 3339 timestamp. Required with available evidence, absent with missing
    /// evidence, and optional with invalid evidence.
    pub captured_at: Option<String>,
    /// All source-declared pages, including exclusions.
    pub page_scope: Vec<rfm_ir::gates::ReportScope>,
    /// Each in-scope page's declared visuals and coverage.
    pub pages: Vec<rfm_ir::gates::ReportPageInput>,
    /// Every out-of-scope page.
    pub excluded_pages: Vec<rfm_ir::gates::ReportExclusion>,
    /// The outcomes, including each unmatched visual and each visual not produced.
    pub visuals: Vec<rfm_ir::gates::ReportVisual>,
}

/// Dispatches a Tableau run on its existing path or calls a registered report comparator.
///
/// The comparator receives the exact hashed capture bytes, or `None` when none was supplied.
/// It reports invalid evidence in its result, not as a run error.
/// `report_rule_files` names the source's own comparison rules (workspace-relative paths and
/// their `include_bytes!` contents). The shared rules are included automatically. A report
/// comparator must provide at least one source rule file.
///
/// # Errors
///
/// A usage error if the report comparator provides no source rule files. An error if a supplied
/// capture cannot be read, the report card is refused, or the selected run cannot be carried out
/// or its scorecard cannot be written.
pub fn run_source(
    input: SourceRun<'_, &RunOptions>,
    compare_report: impl FnOnce(&ReportInput<'_>, Option<&[u8]>) -> Result<ReportComparison, Error>,
    report_rule_files: &[(&str, &[u8])],
    progress: &mut dyn FnMut(&str),
) -> Result<Finished, Error> {
    let input = match input {
        SourceRun::Tableau(options) => return run(options, progress),
        SourceRun::Report(input) => input,
    };
    if report_rule_files.is_empty() {
        return Err(Error::Usage(
            "report comparator must supply its own rule files".to_owned(),
        ));
    }
    let marker = input.out.join(UNFINISHED);
    util::write(&marker, "Report comparison not finished.\n")?;
    util::remove_file(&input.out.join(PROVISIONAL))?;
    let capture = match input.capture {
        ReportCapture::Missing => None,
        ReportCapture::File(path) => Some(
            std::fs::read(path)
                .map_err(|error| Error::Step(format!("cannot read report capture: {error}")))?,
        ),
    };
    let comparison = compare_report(&input, capture.as_deref())?;
    let card = score::report_scorecard(
        util::file_name(input.file),
        input.tool,
        comparison,
        capture.as_deref().map(util::sha256),
        rules::report_rules_print(report_rule_files),
    )?;
    util::write(&input.out.join("scorecard.html"), page::render(&card))?;
    util::write_json_whole(&input.out.join("scorecard.json"), &card)?;
    std::fs::remove_file(&marker).map_err(Error::io("remove", &marker))?;
    Ok(Finished {
        scorecard: card,
        url: None,
    })
}

/// The steps of a run, in order.
pub const STEPS: &[&str] = &[
    "data",
    "plan",
    "generate",
    "install",
    "g6",
    "g2",
    "fixture-gates",
    "modules",
    "g3-fixture",
    "live-gates",
    "g3-live",
    "deploy",
    "connector",
    "tableau-timing",
    "g5",
    "g5-deployed",
    "land",
    "fleet-checks",
    "landed-gates",
];

/// The item type of a Rayfin app backend.
const APP_BACKEND: &str = "AppBackend";
/// The item type of the function a deploy creates for the app's connectors.
const USER_DATA_FUNCTION: &str = "UserDataFunction";
/// The name of the app's semantic-model connector, as `rayfin.yml` declares it.
const CONNECTOR: &str = "model";
/// The placeholder id the app is built with when no model is wired.
const NIL: &str = "00000000-0000-0000-0000-000000000000";

/// G5 through the validation endpoint, relative to the output directory.
const G5_ENDPOINT_REPORT: &str = "reports/g5.json";

/// Why a run without a deployment times neither the app nor Tableau.
const G5_NOT_TIMED: &str = "not run: without a deployment G5 judges nothing (only the deployed \
     path binds; the validation endpoint informs); run with --deploy, or with \
     --g5-without-deploy to measure through the validation endpoint anyway";

/// Why a fixture-only run did not run a step or gate.
const FIXTURE_ONLY: &str = "not run: a fixture-only run (--fixture-only) reaches no Fabric";

/// The provisional scorecard, written after each step, relative to the output directory.
const PROVISIONAL: &str = "scorecard.provisional.json";

/// Present in a run's output directory from the moment the run starts writing there until its
/// scorecard is written, relative to the output directory: a run cut off (a crash, a power loss)
/// leaves it, beside reports it may have half rewritten and the earlier run's `scorecard.json`.
const UNFINISHED: &str = "run.unfinished";

/// What [`UNFINISHED`] says to a person who opens it.
const UNFINISHED_TEXT: &str = "A run started in this directory and has not finished. Until it \
    does, scorecard.json (if there) is an earlier run's, and the reports beside it may be this \
    run's, half written. Run it again.\n";

/// Why the run in `dir` has not finished, when it has not: it started and has written no
/// scorecard since ([`UNFINISHED`]), or it left a provisional scorecard. Its reports are then
/// not one run's, and nothing may be read from them as its result.
#[must_use]
pub fn unfinished(dir: &Path) -> Option<String> {
    let provisional = dir.join(PROVISIONAL);
    if !dir.join(UNFINISHED).is_file() && !provisional.is_file() {
        return None;
    }
    let after = util::read_json::<Value>(&provisional)
        .ok()
        .and_then(|v| v["provisional"]["after"].as_str().map(str::to_owned));
    Some(match after {
        Some(step) => format!(
            "this run did not finish (it was cut off, or is still going): it stopped after \
             the step `{step}` ({PROVISIONAL} is there), so its reports are not one run's and \
             scorecard.json, if there, is an earlier run's; run it again"
        ),
        None => format!(
            "this run did not finish (it was cut off, or is still going): it started \
             ({UNFINISHED} is there) and wrote no scorecard, so its reports are not one run's \
             and scorecard.json, if there, is an earlier run's; run it again"
        ),
    })
}

/// The detail of a step a provisional scorecard lists as still to come.
const PENDING: &str = "pending: the run has not reached it yet";

/// How long Tableau's timing of a view is reused from the timing cache: Tableau's own service
/// changes, so an old series stops being a fair reference.
const TABLEAU_TIMING_MAX_AGE: std::time::Duration =
    std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// Tableau's load times, timed by the oracle harness, relative to the output directory.
const TABLEAU_TIMING: &str = "reports/tableau-timing.json";

/// The data path's conformance states, by artifact name (the planner's query for each module in
/// each state it checks).
const CONFORMANCE_ARTIFACT: &str = "data.conformance";

/// The modules gate's report and G3's, relative to the output directory.
const MODULES_REPORT: &str = "reports/modules.json";
const G3_FIXTURE_REPORT: &str = "reports/g3.fixture.json";
const G3_LIVE_REPORT: &str = "reports/g3.live.json";

/// G5 through the deployed app, by request path; `true` where the report needs a person to sign
/// in.
const G5_DEPLOYED_REPORTS: [(&str, bool); 3] = [
    ("reports/g5.connector.json", false),
    ("reports/g5.bundle.json", false),
    ("reports/g5.site.json", true),
];

/// The pause between two measurements on the deployed connector, so that one measurement's calls
/// do not throttle the next.
const THROTTLE_WINDOW: std::time::Duration = std::time::Duration::from_secs(65);

/// How long a person has to sign in to the deployed site.
const SIGN_IN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// The deployed site's address, recorded by the deploy that made it, relative to the output
/// directory: private state, never scrubbed into a report.
const SITE_STATE: &str = "state/site.json";

/// When the run last called the deployed connector, relative to the output directory.
const TOUCH_STATE: &str = "state/connector-touched.json";

/// How long the deployed connector must have been idle before G5's idle load: long enough that
/// the load is the first after an idle pause.
const IDLE_BEFORE_LOAD: std::time::Duration = std::time::Duration::from_secs(360);

/// Runs everything, writes the scorecard, its page and the pull-request text into the output
/// directory, and returns the scorecard. A failing step does not end the run early unless what
/// follows needs it; the scorecard says what failed and what did not run.
///
/// # Errors
///
/// When the run cannot start (no Node, the packages not built, the output not writable) or its
/// scorecard cannot be written.
pub fn run(options: &RunOptions, progress: &mut dyn FnMut(&str)) -> Result<Finished, Error> {
    let toolchain = NodeToolchain::find().map_err(|e| Error::Usage(e.to_string()))?;
    let built = packages::verify(&options.packages)?;
    std::fs::create_dir_all(&options.out).map_err(Error::io("create", &options.out))?;
    // Not canonicalize: its verbatim form (`\\?\`) on Windows is a path git and npm cannot read.
    let out = std::path::absolute(&options.out).map_err(Error::io("resolve", &options.out))?;
    let workbook = util::read(&options.workbook)?;
    let kit_commit = tool_commit(options.source.as_deref());
    let evaluator = evaluator()?;

    let mut scrub = vec![
        (plain(&out), "<out>".to_owned()),
        (plain(&options.out), "<out>".to_owned()),
        (options.workspace_id.clone(), "<workspace>".to_owned()),
    ];
    if let Some(fleet) = &options.fleet {
        scrub.push((plain(fleet), "<fleet>".to_owned()));
    }
    if let Some(source) = &options.source {
        scrub.push((plain(source), "<source>".to_owned()));
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        scrub.push((plain(Path::new(&home)), "~".to_owned()));
    }
    let evidence = options
        .evidence
        .clone()
        .or_else(|| options.capture.as_deref().and_then(g4::TableauView::beside));
    let capture_sha256 = digest(options.capture.as_deref());
    let evidence_sha256 = digest(evidence.as_deref());
    let lock = samples::lock()?;
    let sample = samples::of_view(&options.view_url)?.map(|sample| {
        samples::status(
            &lock,
            &sample.id,
            capture_sha256.as_deref(),
            evidence_sha256.as_deref(),
            options.capture_override,
        )
    });
    let shown = |path: Option<&Path>| path.map(|p| steps::scrub(&plain(p), &scrub));
    let identity = Identity {
        tool: ToolIdentity {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            commit: options.commit.clone(),
        },
        packages: Some(PackagesIdentity {
            commit: kit_commit.clone(),
            kit: built.kit.clone(),
            assembler: built.assembler.clone(),
        }),
        workbook: WorkbookIdentity {
            file: util::file_name(&options.workbook),
            sha256: util::sha256(&workbook),
            view_url: options.view_url.clone(),
            capture: shown(options.capture.as_deref()),
            capture_sha256,
            evidence: shown(evidence.as_deref()).filter(|_| evidence_sha256.is_some()),
            evidence_sha256,
            sample,
        },
        lakehouse: options.lakehouse.clone(),
        rules: rules::digests(),
    };

    let mut state = Run {
        options,
        identity,
        out,
        toolchain,
        kit_commit,
        built,
        evaluator,
        steps: Steps::new(&options.out, options.force, scrub),
        results: Results::default(),
        capture: None,
        capture_bytes: Vec::new(),
        view: g4::TableauView::absent(),
        view_bytes: Vec::new(),
        view_wait: captures::ViewWait::new(
            options.evidence_pending.clone(),
            options.evidence.clone(),
            options.capture.as_deref().and_then(g4::TableauView::beside),
            EVIDENCE_WAIT,
        ),
        hovers_deferred: false,
        prepared: None,
        app: None,
        fixture_built: false,
        queries: None,
        url: None,
        record: None,
        tableau: None,
        landing: None,
        lane_waited: 0.0,
        rendered: Vec::new(),
        deps_key: None,
        progress,
    };
    util::write(&state.out.join(UNFINISHED), UNFINISHED_TEXT)?;
    util::write(
        &state.out.join(EVALUATOR_KEY),
        format!("{}\n", state.evaluator),
    )?;
    if let Err(error) = state.all() {
        let message = state.steps.clean(&error.to_string());
        (state.progress)(&format!("run: stopped: {message}"));
    }
    for step in STEPS {
        state
            .steps
            .not_run(step, "an earlier step it needs did not complete");
    }
    // With the rendered view the run compared, when it arrived while the run went on.
    let identity = clone_identity(&state.identity);
    state.finish(&identity)
}

/// The text of a path as the scrubber matches it.
fn plain(path: &Path) -> String {
    let text = std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string();
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

/// This repository's commit, with `-dirty` when its tree has changes. Read only: the index is not
/// refreshed.
pub fn tool_commit(source: Option<&Path>) -> String {
    let git = |args: &[&str]| {
        let source = source?;
        let output = Command::new("git")
            .arg("--no-optional-locks")
            .arg("-C")
            .arg(source)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    match git(&["rev-parse", "HEAD"]) {
        Some(head) if !head.is_empty() => {
            let dirty = git(&["status", "--porcelain"]).is_none_or(|s| !s.is_empty());
            if dirty { format!("{head}-dirty") } else { head }
        }
        _ => "unknown".to_owned(),
    }
}

/// The key of `generate`: the assembly input, the assembler's build and both packages' source.
fn generate_key(input: &[u8], packages: &Path, built: &packages::Built) -> Result<String, Error> {
    let assembler = packages.join("assembler/dist");
    let mut key = Hasher::new();
    key.add("input", input)
        .add("kit source", &built.kit)
        .add("assembler source", &built.assembler);
    key.add_files(&assembler, &util::files(&assembler, &|_, _| true)?)?;
    Ok(key.hex())
}

/// Where a run records the [`evaluator`] that made it, under its output directory: `repair check`
/// judges an item again only with the same program.
pub(crate) const EVALUATOR_KEY: &str = "state/evaluator.key";

/// The key of the dependencies a run installed the app with ([`deps::installed_key`]), under its
/// output directory: a step is carried between two runs only when theirs are the same.
const DEPS_KEY: &str = "state/deps.key";

/// Why `step` cannot be carried from the earlier run in `from` with `key`, on this run's
/// installed dependencies `deps`; `None` when it can: that run finished, the step settled there
/// with `key`, its dependencies' key is `deps`, and its `required` results are all there.
fn carry_miss(
    from: &Path,
    step: &str,
    key: &str,
    deps: Option<&str>,
    required: &[&str],
) -> Option<&'static str> {
    let theirs = |relative: &str| {
        std::fs::read_to_string(util::join(from, relative))
            .ok()
            .map(|text| text.trim().to_owned())
    };
    if unfinished(from).is_some() || !from.join("scorecard.json").is_file() {
        Some("that run did not finish")
    } else if theirs(&format!("state/{step}.key")).is_none() {
        Some(
            "it did not settle there: it failed, or something outside its inputs kept it from \
             being judged, and such a result is never carried",
        )
    } else if theirs(&format!("state/{step}.key")).as_deref() != Some(key) {
        Some("it settled there with another key (another app, kit, packages, evaluator or input)")
    } else if deps.is_none() {
        Some("this run's installed dependencies have no key")
    } else if theirs(DEPS_KEY).as_deref() != deps {
        Some("the installed dependencies differ")
    } else if required.iter().any(|p| !util::join(from, p).exists()) {
        Some("its result is not all there")
    } else {
        None
    }
}

/// Copies each of `paths` that is in `from` (a file, or a directory, which replaces the one in
/// `to`) to the same place under `to`.
fn copy_carried(from: &Path, to: &Path, paths: &[&str]) -> Result<(), Error> {
    for relative in paths {
        let source = util::join(from, relative);
        let target = util::join(to, relative);
        if source.is_dir() {
            util::remove_dir(&target)?;
            util::copy_dir(&source, &target)?;
        } else if source.is_file() {
            util::write(&target, util::read(&source)?)?;
        }
    }
    Ok(())
}

const FIXTURE_GATE_OPTIONAL: &[&str] = &["screenshots", repair::OUTLINE_MODEL];

fn add_outline_inputs(
    key: &mut Hasher,
    workbook_sha: &str,
    model: Option<&rfm_ir::semantic::SemanticModel>,
    plan: Option<&rfm_ir::plan::DataPlan>,
) -> Result<(), Error> {
    let inputs = serde_json::to_vec(&(model, plan)).map_err(|source| Error::Json {
        path: "the painted outline's source model and data plan".into(),
        source,
    })?;
    key.add("outline workbook", workbook_sha)
        .add("outline inputs", inputs);
    Ok(())
}

/// The identity of the code that judges a generated app: this program's own bytes. Every step that
/// reads the app is keyed by it, so that a corrected gate judges the app again on the next run
/// instead of carrying the old verdict forward.
pub(crate) fn evaluator() -> Result<String, Error> {
    let exe = std::env::current_exe().map_err(Error::io("find", Path::new("this program")))?;
    Ok(util::sha256(&util::read(&exe)?))
}

/// The hash of an app's source, the kit's build, both packages' source and the evaluator.
fn tree_key(
    app: &Path,
    packages: &Path,
    built: &packages::Built,
    evaluator: &str,
) -> Result<String, Error> {
    let kit = packages.join("kit/dist");
    let mut hash = Hasher::new();
    hash.add_files(app, &util::files(app, &fleet::is_app_tree)?)?;
    hash.add_files(&kit, &util::files(&kit, &|_, _| true)?)?;
    hash.add("kit source", &built.kit)
        .add("assembler source", &built.assembler)
        .add("evaluator", evaluator);
    Ok(hash.hex())
}

fn live_report_key(
    tree: &str,
    capture: &[u8],
    evidence: &[u8],
    model: Option<(String, String)>,
    data: Option<&data::DataOutcome>,
    experimental_maps: bool,
) -> Result<String, Error> {
    let mut key = Hasher::new();
    key.add("tree", tree)
        .add("capture", capture)
        .add("evidence", evidence);
    if let Some((workspace, model)) = model {
        key.add("workspace", workspace).add("model", model);
    }
    if let Some(data) = data {
        key.add("data", &data.key);
    }
    if experimental_maps {
        key.add("experimental maps", b"on");
        if let Some(data) = data {
            for (sheet, answer) in &data.geographic {
                let evidence = serde_json::to_vec(&(
                    &answer.report,
                    &answer.dax,
                    &answer.columns,
                    coordinates::judged_rows(&answer.rows),
                ))
                .map_err(|error| {
                    Error::Step(format!("could not key geographic evidence: {error}"))
                })?;
                key.add("geographic sheet", sheet)
                    .add("judged answer", evidence);
            }
        }
    }
    Ok(key.hex())
}

/// A landing in progress: the checkout and what landing did.
struct Landing {
    checkout: Checkout,
    landed: land::Landed,
    slug: String,
}

struct Run<'a> {
    options: &'a RunOptions,
    identity: Identity,
    out: PathBuf,
    toolchain: NodeToolchain,
    /// The commit of the checkout the packages are read from: the kit's.
    kit_commit: String,
    /// The source hashes of the verified package builds.
    built: packages::Built,
    /// The hash of this program, which evaluates the gates.
    evaluator: String,
    steps: Steps,
    results: Results,
    capture: Option<OracleCapture>,
    capture_bytes: Vec<u8>,
    /// Tableau's rendered view, and the bytes of its capture (for the gates' keys).
    view: g4::TableauView,
    view_bytes: Vec<u8>,
    /// The run's one conclusion about the rendered view (after waiting for it when it was
    /// pending): every step that reads the view reads this one.
    view_wait: captures::ViewWait,
    /// Whether the data path ran without the rendered view's hovers because the batch was still
    /// taking the view: G1's layer-null rule is then decided again once it arrives
    /// ([`Run::rejudge_layer_null`]).
    hovers_deferred: bool,
    prepared: Option<Prepared>,
    app: Option<PathBuf>,
    fixture_built: bool,
    /// The planned queries the app was built from, with the state of the inputs in each of the
    /// capture's scenarios (G3's cases).
    queries: Option<DataQueries>,
    url: Option<String>,
    /// The deployment record, when this run deployed; never written to a file.
    record: Option<deploy::Record>,
    /// Tableau's load times, timed by the oracle harness.
    tableau: Option<TableauTiming>,
    landing: Option<Landing>,
    /// Seconds the current step waited for the batch's query lane.
    lane_waited: f64,
    /// Where the current step's render spent its time, page by page.
    rendered: Vec<PageTime>,
    /// The key of the dependencies the app was installed with ([deps::installed_key]), once
    /// installed: a step is carried from an earlier run only when that run's was the same.
    deps_key: Option<String>,
    progress: &'a mut dyn FnMut(&str),
}

impl Run<'_> {
    fn say(&mut self, line: &str) {
        let line = self.steps.clean(line);
        (self.progress)(&line);
    }

    /// Enters the batch's query lane before a step queries the model (see [`lane`]): alone for
    /// a timed series through the validation endpoint, shared for a step that only queries.
    fn enter_lane(&mut self, alone: bool) -> Result<Option<lane::Held>, Error> {
        let Some(path) = self.options.query_lane.as_ref() else {
            return Ok(None);
        };
        let held = if alone {
            lane::enter(path)?
        } else {
            lane::enter_shared(path)?
        };
        self.lane_waited += held.waited;
        if held.waited >= 1.0 {
            self.say(&format!(
                "run: waited {:.0} s for {}",
                held.waited,
                if alone {
                    "the batch's other runs to stop querying before a timed series"
                } else {
                    "another run's timed series to stop querying"
                }
            ));
        }
        Ok(Some(held))
    }

    /// Enters the batch's quiet lane (see [`lane`]): alone for a timed series, shared for a step
    /// that loads the machine. Taken after the query lane, never before it.
    fn enter_quiet(&mut self, alone: bool) -> Result<Option<lane::Held>, Error> {
        let Some(path) = self.options.quiet_lane.as_ref() else {
            return Ok(None);
        };
        let held = if alone {
            lane::enter(path)?
        } else {
            lane::enter_shared(path)?
        };
        self.lane_waited += held.waited;
        if held.waited >= 1.0 {
            self.say(&format!(
                "run: waited {:.0} s for {}",
                held.waited,
                if alone {
                    "the batch's other runs to leave the machine quiet for a timed series"
                } else {
                    "another run's timed series to finish"
                }
            ));
        }
        Ok(Some(held))
    }

    /// Notes on `step` how long it waited for the batch's lanes (its seconds include the wait).
    /// Attaches the pages the step rendered, and says which took longest.
    fn note_pages(&mut self, step: &str) {
        let pages = std::mem::take(&mut self.rendered);
        if pages.is_empty() {
            return;
        }
        let mut slow: Vec<&PageTime> = pages.iter().collect();
        slow.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
        let shown: Vec<String> = slow
            .iter()
            .take(3)
            .map(|p| {
                format!(
                    "{} {:.1} s (settle {:.1} s, read {:.1} s{})",
                    p.page,
                    p.seconds,
                    p.settle_seconds,
                    p.read_seconds,
                    if p.settled { "" } else { ", unsettled" }
                )
            })
            .collect();
        let total: f64 = pages.iter().map(|p| p.seconds).sum();
        self.say(&format!(
            "run: {step}: {} page(s) rendered in {total:.1} s; slowest: {}",
            pages.len(),
            shown.join("; ")
        ));
        self.steps.pages(step, pages);
    }

    fn note_lane(&mut self, step: &str) {
        let waited = std::mem::take(&mut self.lane_waited);
        if waited >= 1.0 {
            self.steps.note(
                step,
                &format!(
                    "{waited:.1} s of it waiting for other runs of the batch (their queries, or a \
                     timed series)"
                ),
            );
        }
    }

    fn reason(&mut self, gate: GateId, mode: Option<DataMode>, why: &str) {
        let why = self.steps.clean(why);
        self.results.reasons.entry((gate, mode)).or_insert(why);
    }

    fn input(&self) -> Result<&AppInput, Error> {
        self.results
            .input
            .as_ref()
            .ok_or_else(|| Error::Step("no assembly input".into()))
    }

    fn app(&self) -> Result<PathBuf, Error> {
        self.app
            .clone()
            .ok_or_else(|| Error::Step("no generated app".into()))
    }

    /// Writes a report under the output directory, with every string cleaned.
    fn report(&self, relative: &str, value: &impl serde::Serialize) -> Result<(), Error> {
        let path = util::join(&self.out, relative);
        let mut value = serde_json::to_value(value).map_err(|source| Error::Json {
            path: relative.to_owned(),
            source,
        })?;
        clean_value(&mut value, &self.steps);
        util::write_json(&path, &value)
    }

    fn read_report<T: serde::de::DeserializeOwned>(&self, relative: &str) -> Option<T> {
        util::read_json(&util::join(&self.out, relative)).ok()
    }

    fn has(&self, relative: &str) -> bool {
        util::join(&self.out, relative).exists()
    }

    /// Runs one step and says which of the steps it recorded were skipped.
    fn step(&mut self, body: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        let before = self.steps.list().len();
        let result = body(self);
        let skipped: Vec<String> = self.steps.list()[before..]
            .iter()
            .filter(|s| s.status == StepStatus::Skipped)
            .map(|s| s.step.clone())
            .collect();
        for step in skipped {
            self.say(&format!("run: {step} skipped, its inputs have not changed"));
        }
        self.provisional();
        result
    }

    /// Whether this run times the app and Tableau: only a deployed app can be judged by G5 (the
    /// validation endpoint only informs), unless asked for anyway.
    fn timed(&self) -> bool {
        self.options.deploy || self.options.g5_without_deploy
    }

    /// Writes the scorecard as it stands after the last step that ran, so that what is known
    /// shows before the slowest step ends: `scorecard.provisional.json` (the scorecard with a
    /// `provisional` member naming the last step and those still to come) and `scorecard.html`
    /// with a provisional verdict. `scorecard.json` stays the last finished run's until this one
    /// finishes. A failure to write it is said and does not stop the run.
    fn provisional(&mut self) {
        let Some(after) = self.steps.list().last().map(|s| s.step.clone()) else {
            return;
        };
        let pending: Vec<String> = STEPS
            .iter()
            .filter(|step| !self.steps.recorded(step))
            .map(|step| (*step).to_owned())
            .collect();
        let card = self.card_with(&self.identity, &pending);
        let written = serde_json::to_value(&card)
            .map_err(|source| Error::Json {
                path: PROVISIONAL.to_owned(),
                source,
            })
            .and_then(|mut value| {
                if let Some(object) = value.as_object_mut() {
                    // No result until the run ends: a failure so far is final, a pass is not.
                    let failed = object.remove("result")
                        == Some(serde_json::to_value(RunResult::Failed).unwrap_or_default());
                    object.insert(
                        "provisional".to_owned(),
                        json!({ "after": after, "pending": pending, "failedSoFar": failed }),
                    );
                }
                util::write_json(&self.out.join(PROVISIONAL), &value)
            })
            .and_then(|()| {
                util::write(
                    &self.out.join("scorecard.html"),
                    page::render_provisional(&card, &after, &pending),
                )
            });
        if let Err(error) = written {
            self.say(&format!(
                "run: the provisional scorecard was not written: {error}"
            ));
        }
    }

    fn all(&mut self) -> Result<(), Error> {
        if self.options.fixture_only {
            return self.fixture_only();
        }
        self.data();
        self.provisional();
        self.step(Self::plan)?;
        self.step(Self::generate)?;
        self.step(Self::install)?;
        self.step(Self::g6)?;
        self.step(Self::g2)?;
        self.step(Self::fixture_gates)?;
        self.rejudge_layer_null();
        self.step(Self::modules)?;
        self.step(Self::g3_fixture)?;
        self.step(Self::live_gates)?;
        self.step(Self::g3_live)?;
        // The deploy and its connector check come before Tableau's series and G5 on the
        // endpoint, which together take minutes and never call the connector: that is the idle
        // time G5's idle load needs, at no cost to the run.
        if self.options.deploy {
            let started = Instant::now();
            if let Err(error) = self.step(Self::deploy) {
                // Recorded, not fatal: Tableau's series and G5 on the endpoint do not need it.
                let message = self.steps.clean(&error.to_string());
                if !self.steps.recorded("deploy") {
                    self.steps.push(
                        "deploy",
                        StepStatus::Failed,
                        util::seconds(started),
                        Some(&message),
                    );
                }
                self.steps.not_run("connector", "the deploy failed");
                self.say(&format!("run: the deploy failed: {message}"));
            }
            self.note_lane("deploy");
        } else {
            let why = "not requested (run with --deploy)";
            self.reason(GateId::Connector, None, why);
            self.steps.not_run("deploy", why);
            self.steps.not_run("connector", why);
        }
        if self.timed() {
            self.step(Self::tableau_timing)?;
            self.step(Self::g5)?;
        } else {
            self.reason(GateId::G5, Some(DataMode::Live), G5_NOT_TIMED);
            self.steps.not_run("tableau-timing", G5_NOT_TIMED);
            self.steps.not_run("g5", G5_NOT_TIMED);
        }
        if self.options.deploy {
            self.step(Self::g5_deployed)?;
        } else {
            self.steps
                .not_run("g5-deployed", "not requested (run with --deploy)");
        }
        if self.options.fleet.is_some() && !self.options.no_land {
            self.step(|run| {
                let identity = clone_identity(&run.identity);
                run.land(&identity)
            })?;
        } else {
            let why = if self.options.fleet.is_some() {
                "not requested (--no-land)"
            } else {
                "no fleet checkout given"
            };
            self.steps.not_run("land", why);
            self.steps.not_run("fleet-checks", why);
            self.steps.not_run("landed-gates", why);
        }
        Ok(())
    }

    /// A fixture-only run ([`RunOptions::fixture_only`]): the data planned offline, then every
    /// step that needs no Fabric; every other step and gate is recorded as not run, with why.
    fn fixture_only(&mut self) -> Result<(), Error> {
        self.results.fixture_only = true;
        for (gate, mode) in [
            (GateId::G0, None),
            (GateId::G1, None),
            (GateId::Domains, None),
            (GateId::G4a, Some(DataMode::Live)),
            (GateId::G4b, Some(DataMode::Live)),
            (GateId::G4c, Some(DataMode::Live)),
            (GateId::LiveData, Some(DataMode::Live)),
            (GateId::G3, Some(DataMode::Live)),
            (GateId::G5, Some(DataMode::Live)),
            (GateId::Connector, None),
        ] {
            self.reason(gate, mode, FIXTURE_ONLY);
        }
        self.say("run: data planned on this machine (fixture-only: no Fabric)");
        let started = Instant::now();
        match data::offline(self.options) {
            Ok((outcome, basis)) => {
                let reason = match &basis {
                    FixturePlan::Synthetic => {
                        "fixture-only: planned on this machine on synthetic names without \
                         statistics; nothing staged, derived, deployed or queried"
                            .to_owned()
                    }
                    FixturePlan::StagedCopy { staging_run, .. } => format!(
                        "fixture-only: planned on this machine on the staged copy's names and \
                         statistics (staging run {staging_run}); nothing staged, derived, \
                         deployed or queried"
                    ),
                };
                self.steps.push(
                    "data",
                    StepStatus::Ran,
                    util::seconds(started),
                    Some(&reason),
                );
                self.results.fixture_plan = Some(basis);
                self.results.data_artifacts = outcome.artifacts.clone();
                self.results.data = Some(outcome);
            }
            Err(failure) => {
                self.steps.push(
                    "data",
                    StepStatus::Failed,
                    util::seconds(started),
                    Some(&failure.message),
                );
            }
        }
        self.provisional();
        self.step(Self::plan)?;
        self.step(Self::generate)?;
        self.step(Self::install)?;
        self.step(Self::g6)?;
        self.step(Self::g2)?;
        self.step(Self::fixture_gates)?;
        self.step(Self::modules)?;
        self.step(Self::g3_fixture)?;
        for step in [
            "live-gates",
            "g3-live",
            "deploy",
            "connector",
            "tableau-timing",
            "g5",
            "g5-deployed",
            "land",
            "fleet-checks",
            "landed-gates",
        ] {
            self.steps.not_run(step, FIXTURE_ONLY);
        }
        Ok(())
    }

    fn data(&mut self) {
        self.say("run: data path");
        let started = Instant::now();
        let lane = match self.enter_lane(false) {
            Ok(lane) => lane,
            Err(e) => {
                let message = e.to_string();
                self.steps.push(
                    "data",
                    StepStatus::Failed,
                    util::seconds(started),
                    Some(&message),
                );
                let why = format!("the data path failed: {message}");
                self.reason(GateId::G1, None, &why);
                self.reason(GateId::G0, None, &why);
                return;
            }
        };
        let options = self.options;
        // A view the batch is still taking is not read now (waiting here would hold the shared
        // query lane): its hovers decide G1's layer-null rule once it arrives. A view the batch
        // withheld is not read at all, as at the gates.
        let (hovers, deferred) = captures::hovers_now(options.evidence_pending.as_deref());
        self.hovers_deferred = deferred;
        if self.hovers_deferred {
            self.say(
                "run: Tableau's rendered view is still being taken: G1's layer-null rule is \
                 decided by its hovers, and the filter controls by its pages, once it arrives",
            );
        }
        // The run's one conclusion about the view, reached now when it is not pending (no wait):
        // the gates that read it later read the same.
        let view = if hovers {
            self.ensure_evidence();
            self.view_wait.concluded().and_then(|c| c.path.clone())
        } else {
            None
        };
        let progress = &mut *self.progress;
        let result = data::migrate(options, view.as_deref(), options.force, &mut |line| {
            progress(line);
        });
        drop(lane);
        match result {
            Ok(outcome) => {
                let ran: Vec<String> = outcome
                    .steps
                    .iter()
                    .filter(|(_, ran, _)| *ran)
                    .map(|(name, _, seconds)| format!("{name} {seconds:.1} s"))
                    .collect();
                let (status, detail) = if ran.is_empty() {
                    (
                        StepStatus::Skipped,
                        "the data path's inputs are unchanged; its earlier results are used"
                            .to_owned(),
                    )
                } else {
                    (StepStatus::Ran, format!("ran: {}", ran.join(", ")))
                };
                if let Some(id) = &outcome.model_id {
                    self.steps.scrub_also(id, "<model>");
                }
                self.steps
                    .push("data", status, util::seconds(started), Some(&detail));
                self.results.data_artifacts = outcome.artifacts.clone();
                self.results.items.extend(&outcome.items);
                self.results.data = Some(outcome);
            }
            Err(data::DataFailure {
                message,
                g0,
                artifacts,
                blockers,
                planned,
                items,
            }) => {
                self.results.items.extend(&items);
                self.results.data_artifacts = artifacts;
                self.results.data_blockers = blockers;
                self.results.data_planned = planned;
                self.steps.push(
                    "data",
                    StepStatus::Failed,
                    util::seconds(started),
                    Some(&message),
                );
                self.results.g0 = g0;
                let why = format!("the data path failed: {message}");
                self.reason(GateId::G1, None, &why);
                if g0.is_none() {
                    self.reason(GateId::G0, None, &why);
                }
            }
        }
        self.note_lane("data");
    }

    /// Decides G1's layer-null rule again once the rendered view the batch was still taking when
    /// the data path ran has arrived, when the data path held a worksheet for want of its hovers
    /// or judged a filter control without the pages that show it (the domain gate's rule (a)),
    /// recorded as the `data-rejudge` step. A held worksheet runs the data path again with the
    /// view, on the shared query lane like the first time (every step and query reused, so only
    /// G1 and the domains are judged again); controls alone are judged from the answers the data
    /// path saved, with no lane and no step run again ([`data::rejudge_controls`]), since their
    /// inputs in Fabric did not change. Nothing when the view did not arrive (the `evidence` step
    /// says why) and the worksheet stays held, the controls as first judged.
    fn rejudge_layer_null(&mut self) {
        if !std::mem::take(&mut self.hovers_deferred) {
            return;
        }
        let (held, controls) = self.results.data.as_ref().map_or((false, false), |d| {
            (
                d.sheets.iter().any(data::layer_null_unconfirmed),
                d.sheets.iter().any(data::controls_judged),
            )
        });
        if !held && !controls {
            return;
        }
        self.ensure_evidence();
        // The run's one conclusion, not a fresh look: a view that landed after the wait ran out
        // was read by no gate, so G1 does not read it either.
        let Some(view) = self.view_wait.concluded().and_then(|c| c.path.clone()) else {
            return;
        };
        let started = Instant::now();
        if !held {
            self.say("run: the filter controls, by the pages of the rendered view that arrived");
            let decided = match &self.results.data {
                Some(first) => data::rejudge_controls(self.options, first, &view),
                None => Err("no data path outcome".to_owned()),
            };
            let (status, detail) = match decided {
                Ok((outcome, detail)) => {
                    self.results.data = Some(outcome);
                    (StepStatus::Ran, detail)
                }
                Err(why) => (StepStatus::NotRun, why),
            };
            self.steps.push(
                "data-rejudge",
                status,
                util::seconds(started),
                Some(&detail),
            );
            return;
        }
        self.say(
            "run: G1's layer-null rule and the filter controls, by the rendered view that arrived",
        );
        let again = match self.enter_lane(false) {
            Ok(lane) => {
                let options = self.options;
                let progress = &mut *self.progress;
                // Never forced: the first run did the work; only G1 is judged again.
                let again = data::migrate(options, Some(&view), false, &mut |line| progress(line));
                drop(lane);
                again.map_err(|failure| {
                    format!(
                        "the data path failed when run again: {}; G1 stands as first judged",
                        failure.message
                    )
                })
            }
            Err(e) => Err(format!("{e}; G1 stands as first judged")),
        };
        let decided = again.and_then(|again| match &self.results.data {
            Some(first) => data::rejudged(first, again),
            None => Err("no data path outcome".to_owned()),
        });
        let (status, detail) = match decided {
            Ok((outcome, detail)) => {
                self.results.data_artifacts = outcome.artifacts.clone();
                self.results.data = Some(outcome);
                (StepStatus::Ran, detail)
            }
            // Not a failure of the run: the worksheets stay held (not judged), as first judged.
            Err(why) => (StepStatus::NotRun, why),
        };
        self.steps.push(
            "data-rejudge",
            status,
            util::seconds(started),
            Some(&detail),
        );
        self.note_lane("data-rejudge");
    }

    /// The oracle capture the run reads: the data path's, or the one given.
    fn capture_path(&self) -> Option<PathBuf> {
        match &self.results.data {
            Some(data) => Some(data.capture.clone()),
            None => self
                .results
                .data_artifacts
                .get("data.capture")
                .map(|path| util::join(&self.out, path))
                .or_else(|| self.options.capture.clone()),
        }
    }

    fn plan(&mut self) -> Result<(), Error> {
        self.say("run: plan");
        let started = Instant::now();
        let concluded_before = self.view_wait.concluded().is_some();
        let result = self.plan_inner();
        // A wait for the rendered view is the `evidence` step's time, not the plan's.
        let waited = self
            .view_wait
            .concluded()
            .filter(|_| !concluded_before)
            .and_then(|c| c.waited.as_ref())
            .map_or(Duration::ZERO, |(seconds, _)| {
                Duration::from_secs_f64(seconds.max(0.0))
            });
        self.steps.finish(
            "plan",
            started.checked_add(waited).unwrap_or(started),
            result,
        )
    }

    fn plan_inner(&mut self) -> Result<Done, Error> {
        if let Some(path) = &self.capture_path() {
            self.capture_bytes = util::read(path)?;
            self.capture = Some(
                serde_json::from_slice(&self.capture_bytes).map_err(|source| Error::Json {
                    path: util::file_name(path),
                    source,
                })?,
            );
        } else {
            let why = "no oracle capture";
            for gate in [GateId::G4a, GateId::G4b] {
                for mode in [DataMode::Fixture, DataMode::Live] {
                    self.reason(gate, Some(mode), why);
                }
            }
        }
        self.results.captured_at = self
            .capture
            .as_ref()
            .map(|c| c.provenance.captured_at.clone());
        // A view still being taken is waited for at the gates that read it, not here; except
        // when the capture has a field the layer-null rule flags: the fixture is filled by that
        // rule's hovers, so the plan waits, and the fixture and G1 read the same view.
        let flagged = self
            .capture
            .as_ref()
            .is_some_and(rfm_validate::gates::g1::layer_null::any_flagged);
        if self.options.evidence_pending.is_none() || flagged {
            self.ensure_evidence();
        }
        // A worksheet tab fills Tableau's window, so it is planned at the window of the evidence
        // it is compared with, which can differ from the oracle capture's.
        let prepared = rfm_assemble::stages::prepare_with_tabs(
            &self.options.workbook,
            self.capture.as_ref(),
            &self.view.tab_sizes(),
        )
        .map_err(|e| Error::Step(format!("cannot plan the app: {e}")))?;
        let mut queries = self
            .results
            .data
            .as_ref()
            .map_or_else(DataQueries::new, |d| d.queries.clone());
        if let Some(capture) = &self.capture {
            let states = rfm_pipeline::scenario::input_states(
                &prepared.model,
                queries.inputs(),
                queries.actions(),
                capture,
                |w| queries.planned(w),
            );
            queries.set_states(states);
        }
        let mut input = rfm_assemble::build(
            &prepared
                .inputs(self.capture.as_ref())
                .with_evidence(self.view.evidence())
                .with_maps(self.options.experimental_maps)
                .with_data(&queries),
        );
        if let Some(query) = &self.options.swap_columns {
            let (a, b) = swap_columns(&mut input, query)?;
            self.say(&format!(
                "run: teeth check: swapped the result columns of fields {a} and {b} of {query}"
            ));
        }
        self.report("app-input.json", &input)?;
        self.results.input = Some(input);
        self.results.app_worksheets = Some(rfm_ir::reach::app_worksheets(
            &prepared.workbook,
            &prepared.model,
        ));
        self.prepared = Some(prepared);
        self.queries = Some(queries);
        Ok(Done::Ran)
    }

    fn generate(&mut self) -> Result<(), Error> {
        self.say("run: generate");
        let started = Instant::now();
        let result = self.generate_inner();
        self.steps.finish("generate", started, result)
    }

    fn generate_inner(&mut self) -> Result<Done, Error> {
        let slug = self.input()?.app.package.clone();
        let scratch = Scratch::create(
            &self.out.join("fleet"),
            &self.options.packages,
            &self.kit_commit,
        )?;
        let app = scratch.app_dir(&slug);
        self.app = Some(app.clone());
        let assembler = self.options.packages.join("assembler/dist");
        let key = generate_key(
            &util::read(&self.out.join("app-input.json"))?,
            &self.options.packages,
            &self.built,
        )?;
        if self
            .steps
            .reuse("generate", &key, || app.is_dir().then_some(()))?
            .is_some()
        {
            return Ok(Done::Skipped);
        }
        for step in [
            "g6",
            "g2",
            "fixture-gates",
            "modules",
            "g3-fixture",
            "live-gates",
            "g3-live",
            "g5",
        ] {
            self.steps.forget(step)?;
        }
        scratch.assemble(
            &self.toolchain,
            &assembler.join("cli.js"),
            &self.out.join("app-input.json"),
            &app,
        )?;
        self.steps.settle("generate", &key, true)?;
        Ok(Done::Ran)
    }

    fn install(&mut self) -> Result<(), Error> {
        self.say("run: install");
        let started = Instant::now();
        let root = self.out.join("fleet");
        let quiet = self.enter_quiet(false);
        let result = quiet.and_then(|_quiet| match &self.options.deps {
            Some(stores) => deps::link(stores, &root, &self.toolchain).map(|linked| {
                let which = if linked.installed {
                    "installed"
                } else {
                    "reused"
                };
                self.say(&format!(
                    "run: node_modules linked to the shared install in {} ({which})",
                    linked.store.display()
                ));
                if linked.installed {
                    Done::Ran
                } else {
                    Done::Skipped
                }
            }),
            None => deps::unlink(&root).and_then(|()| {
                fleet::install(&root, &self.toolchain)
                    .map(|ran| if ran { Done::Ran } else { Done::Skipped })
            }),
        });
        let finished = self.steps.finish("install", started, result);
        self.note_lane("install");
        if finished.is_ok() {
            self.record_deps_key(&root);
        }
        finished
    }

    /// Records the key of the installed dependencies in [`DEPS_KEY`], or removes it when it
    /// cannot be known; a failure is said and only means nothing is carried to or from this run.
    fn record_deps_key(&mut self, root: &Path) {
        let path = self.out.join(DEPS_KEY);
        let key = match deps::installed_key(root, &self.toolchain) {
            Ok(key) => key,
            Err(error) => {
                self.say(&format!(
                    "run: the installed dependencies' key is not known ({error}): no step is \
                     carried to or from this run"
                ));
                None
            }
        };
        let written = match &key {
            Some(key) => util::write(&path, format!("{key}\n")),
            None => util::remove_file(&path),
        };
        if let Err(error) = written {
            self.say(&format!(
                "run: the installed dependencies' key was not recorded ({error}): no step is \
                 carried from this run"
            ));
        }
        self.deps_key = key;
    }

    /// Carries `step` from the run in [`RunOptions::carry_from`] when this run has no settled
    /// result of its own for `key`, the step settled there with `key`, both runs installed the
    /// same dependencies ([`DEPS_KEY`]), that run finished, and every one of its `required`
    /// paths (relative to the output directories) is there: they are copied in, with the
    /// `optional` ones that are there, and the step's key is settled, so that the step's own
    /// reuse then reads the copied result. Anything else carries nothing and the step runs.
    fn carry(
        &mut self,
        step: &str,
        key: &str,
        required: &[&str],
        optional: &[&str],
    ) -> Result<(), Error> {
        let Some(from) = self.options.carry_from.clone() else {
            return Ok(());
        };
        if self.steps.fresh(step, key) {
            return Ok(());
        }
        if let Some(why) = carry_miss(&from, step, key, self.deps_key.as_deref(), required) {
            let miss = format!("not carried from {}: {why}", plain(&from));
            self.say(&format!("run: {step} {miss}"));
            self.steps.missed(step, &miss);
            return Ok(());
        }
        copy_carried(&from, &self.out, required)?;
        copy_carried(&from, &self.out, optional)?;
        let carried = CarriedStep {
            from: plain(&from),
            key: key.to_owned(),
            deps: self.deps_key.clone().unwrap_or_default(),
        };
        self.steps.carry(step, key, carried)
    }

    /// The generated app's directory relative to the output directory, with forward slashes.
    fn app_relative(&self) -> Result<String, Error> {
        let app = self.app()?;
        let relative = app.strip_prefix(&self.out).map_err(|_| {
            Error::Step("the generated app is not under the output directory".into())
        })?;
        Ok(relative.to_string_lossy().replace('\\', "/"))
    }

    /// The hash of the app's source, the kit's build and both packages' source: the root of the
    /// key of every step that reads the generated app.
    fn tree(&self) -> Result<String, Error> {
        tree_key(
            &self.app()?,
            &self.options.packages,
            &self.built,
            &self.evaluator,
        )
    }

    fn g6(&mut self) -> Result<(), Error> {
        self.say("run: G6 (typecheck, lint, format, test, build, fixture build, bundle)");
        let started = Instant::now();
        let result = self.g6_inner();
        if let Some(report) = &self.results.g6 {
            self.fixture_built = report
                .steps
                .iter()
                .any(|s| s.step == G6StepKind::FixtureBuild && s.exit_code == Some(0));
        }
        if let Ok(app) = self.app() {
            match g6::read_source_map(&app) {
                Ok((_, sheets)) => {
                    self.results.layers =
                        sheets.into_iter().map(|s| (s.sheet.clone(), s)).collect();
                }
                Err(message) => self.say(&format!("run: no source map: {message}")),
            }
        }
        let finished = self.steps.finish("g6", started, result);
        self.note_lane("g6");
        finished
    }

    fn g6_inner(&mut self) -> Result<Done, Error> {
        let app = self.app()?;
        let key = self.tree()?;
        let dist = format!("{}/{}/dist-fixture", self.app_relative()?, g6::FRONTEND);
        self.carry("g6", &key, &["reports/g6.json", &dist], &[])?;
        let built = app
            .join(g6::FRONTEND)
            .join("dist-fixture/fixture.html")
            .is_file();
        if let Some(report) = self.steps.reuse("g6", &key, || {
            built
                .then(|| self.read_report::<G6Report>("reports/g6.json"))
                .flatten()
        })? {
            self.results.g6 = Some(report);
            return Ok(Done::Skipped);
        }
        let input = self.input()?;
        let prefix = &input.app.env_prefix;
        let env = vec![
            (format!("{prefix}_MODEL_WORKSPACE_ID"), NIL.to_owned()),
            (format!("{prefix}_MODEL_ID"), NIL.to_owned()),
        ];
        let _quiet = self.enter_quiet(false)?;
        let run = g6::run(&g6::G6Options {
            app,
            toolchain: self.toolchain.clone(),
            assembler: self.options.packages.join("assembler/dist/cli.js"),
            env,
        });
        self.say(&format!(
            "run: G6 took {}",
            run.timings
                .iter()
                .map(|(kind, took)| format!("{kind:?} {:.0} s", took.as_secs_f64()))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        for step in &run.report.steps {
            for retried in &step.retried {
                self.say(&format!("run: G6 {:?}: {retried}", step.step));
            }
        }
        self.report("reports/g6.json", &run.report)?;
        let settled = settled::g6(&run.report);
        self.results.g6 = Some(run.report);
        self.steps.settle("g6", &key, settled)?;
        Ok(Done::Ran)
    }

    fn g2(&mut self) -> Result<(), Error> {
        self.say("run: G2 (formats)");
        let started = Instant::now();
        let result = self.g2_inner();
        self.steps.finish("g2", started, result)
    }

    fn g2_inner(&mut self) -> Result<Done, Error> {
        let Some(capture) = self.capture_path() else {
            self.reason(GateId::G2, None, "no oracle capture");
            return Ok(Done::Skipped);
        };
        // The hovered values of Tableau's rendered view are checked too.
        self.ensure_evidence();
        let evidence = self.view_wait.concluded().and_then(|c| c.path.clone());
        let mut key = Hasher::new();
        key.add("tree", self.tree()?)
            .add("capture", &self.capture_bytes)
            .add("evidence", &self.view_bytes)
            .add("input", util::read(&self.out.join("app-input.json"))?);
        let key = key.hex();
        self.carry("g2", &key, &["reports/g2.json"], &[])?;
        if let Some(report) = self.steps.reuse("g2", &key, || {
            self.read_report::<G2Report>("reports/g2.json")
        })? {
            self.results.g2 = Some(report);
            return Ok(Done::Skipped);
        }
        let report = g2::run(&g2::G2Options {
            toolchain: self.toolchain.clone(),
            assembler: self.options.packages.join("assembler/dist/cli.js"),
            input: self.out.join("app-input.json"),
            app: self.app()?,
            capture,
            evidence,
        });
        self.report("reports/g2.json", &report)?;
        let settled = report.outcome != GateOutcome::NotEvaluable || report.not_evaluable.is_none();
        self.results.g2 = Some(report);
        self.steps.settle("g2", &key, settled)?;
        Ok(Done::Ran)
    }

    fn fixture_gates(&mut self) -> Result<(), Error> {
        self.say("run: G4b, G4a and G4c on fixtures");
        let started = Instant::now();
        let result = self.fixture_inner();
        let finished = self.steps.finish("fixture-gates", started, result);
        self.note_lane("fixture-gates");
        self.note_pages("fixture-gates");
        finished
    }

    /// Judges the rendered view the run read against the sample's pin, when it is a sample's.
    fn set_evidence_pin(&mut self, sha256: Option<&str>) {
        if let (Some(sample), Ok(lock)) = (&mut self.identity.workbook.sample, samples::lock()) {
            sample.evidence = PinStatus::of(lock.get(&sample.id, PinKind::Evidence), sha256);
        }
    }

    /// Reads Tableau's rendered view once: when the batch is still taking it, after waiting for
    /// its marker to go (recorded as the `evidence` step, with the wait).
    fn ensure_evidence(&mut self) {
        if self.view_wait.concluded().is_some() {
            return;
        }
        if self
            .options
            .evidence_pending
            .as_deref()
            .is_some_and(Path::exists)
        {
            self.say("run: waiting for Tableau's rendered view, which the batch is taking");
        }
        let (concluded, _) = self.view_wait.conclude();
        let concluded = concluded.clone();
        if let Some((seconds, detail)) = &concluded.waited {
            self.steps
                .push("evidence", StepStatus::Ran, *seconds, Some(detail));
        }
        match concluded.path {
            Some(path) => {
                self.view_bytes = std::fs::read(&path).unwrap_or_default();
                self.view = g4::TableauView::load(&path);
                self.results.tooltip_evidence = score::tooltip_evidence(&self.view_bytes);
                let sha = util::sha256(&self.view_bytes);
                self.identity.workbook.evidence = Some(self.steps.clean(&plain(&path)));
                self.set_evidence_pin(Some(&sha));
                self.identity.workbook.evidence_sha256 = Some(sha);
            }
            None => {
                self.identity.workbook.evidence_sha256 = None;
                self.identity.workbook.evidence = None;
                self.set_evidence_pin(None);
                self.say(
                    "run: no evidence capture: the app is not compared with Tableau's rendered \
                     view",
                );
            }
        }
    }

    fn fixture_inner(&mut self) -> Result<Done, Error> {
        self.ensure_evidence();
        let mut key = Hasher::new();
        key.add("tree", self.tree()?)
            .add("capture", &self.capture_bytes)
            .add("evidence", &self.view_bytes);
        if self.options.experimental_maps {
            add_outline_inputs(
                &mut key,
                &self.identity.workbook.sha256,
                self.prepared.as_ref().map(|p| &p.model),
                self.results.data.as_ref().map(|data| &data.plan),
            )?;
        }
        let key = key.hex();
        let outline_path = self.out.join(repair::OUTLINE_MODEL);
        if !self.steps.fresh("fixture-gates", &key) {
            util::remove_file(&outline_path)?;
        }
        self.carry(
            "fixture-gates",
            &key,
            &[
                "reports/g4a.fixture.json",
                "reports/g4b.fixture.json",
                "reports/g4c.fixture.json",
            ],
            FIXTURE_GATE_OPTIONAL,
        )?;
        if let Some((a, b, c)) = self.steps.reuse("fixture-gates", &key, || {
            Some((
                self.read_report::<G4aReport>("reports/g4a.fixture.json")?,
                self.read_report::<G4bReport>("reports/g4b.fixture.json")?,
                self.read_report::<G4cReport>("reports/g4c.fixture.json")?,
            ))
        })? {
            self.results.fixture = Some((a, b));
            self.results.fixture_g4c = Some(c);
            return Ok(Done::Skipped);
        }
        let _quiet = self.enter_quiet(false)?;
        let input = self.input()?;
        let app = self.app()?;
        let render = g4::render(&g4::RenderOptions {
            input,
            app: app.clone(),
            built: self.fixture_built,
            evidence: true,
            screenshot: true,
        });
        let pages = page_times(&render);
        let b = g4::g4b(input, self.capture.as_ref(), &self.view, &render);
        let a = g4::g4a_with_geography(
            input,
            self.capture.as_ref(),
            &render,
            &BTreeMap::new(),
            &BTreeMap::new(),
            self.prepared
                .as_ref()
                .map(|p| (&p.model, self.options.packages.as_path())),
        );
        let c = g4::g4c(input, &render, &self.view);
        if a.worksheets.iter().any(|w| !w.painted_outlines.is_empty())
            && let Some(prepared) = &self.prepared
        {
            util::write_json(&outline_path, &prepared.model)?;
        }
        g4::write_screenshots(&render, &self.out)
            .map_err(|e| Error::Step(format!("cannot write the screenshots: {e}")))?;
        g4::write_comparisons(input, &render, &self.view, &self.out)
            .map_err(|e| Error::Step(format!("cannot write the reviewer's pictures: {e}")))?;
        self.rendered = pages;
        self.report("reports/g4b.fixture.json", &b)?;
        self.report("reports/g4a.fixture.json", &a)?;
        self.report("reports/g4c.fixture.json", &c)?;
        let settled = settled::g4(&a, &b) && settled::g4c(&c);
        self.results.fixture = Some((a, b));
        self.results.fixture_g4c = Some(c);
        self.steps.settle("fixture-gates", &key, settled)?;
        Ok(Done::Ran)
    }

    /// The modules gate's conformance half: each query module that reads an input, as it is on
    /// disk, run through the library's renderer in every state the planner checks its modules
    /// under, against the plan's module. Its other half, the partial modules, is read from the
    /// data plan by the scorecard.
    fn modules(&mut self) -> Result<(), Error> {
        let Some(cases) = self
            .results
            .data_artifacts
            .get(CONFORMANCE_ARTIFACT)
            .map(|path| util::join(&self.out, path))
            .filter(|path| path.is_file())
        else {
            let why = if self.results.data.is_some() {
                "the data path wrote no conformance states"
            } else {
                "no data plan: the data path did not complete"
            };
            self.reason(GateId::Modules, None, why);
            self.steps.not_run("modules", why);
            return Ok(());
        };
        self.say("run: the query modules against the plan's, in every conformance state");
        let started = Instant::now();
        let result = self.modules_inner(&cases);
        self.steps.finish("modules", started, result)
    }

    fn modules_inner(&mut self, cases: &Path) -> Result<Done, Error> {
        let mut key = Hasher::new();
        key.add("tree", self.tree()?)
            .add("input", util::read(&self.out.join("app-input.json"))?)
            .add("cases", util::read(cases)?);
        let key = key.hex();
        self.carry("modules", &key, &[MODULES_REPORT], &[])?;
        if let Some(report) = self.steps.reuse("modules", &key, || {
            self.read_report::<ModuleConformanceReport>(MODULES_REPORT)
        })? {
            self.results.modules = Some(report);
            return Ok(Done::Skipped);
        }
        let reads_input = self.results.data.as_ref().is_some_and(|d| {
            d.plan
                .worksheets
                .iter()
                .any(|w| w.module.as_ref().is_some_and(|m| !m.inputs.is_empty()))
        });
        let report = if reads_input {
            rfm_validate::gates::modules::run(&rfm_validate::gates::modules::ModulesOptions {
                toolchain: self.toolchain.clone(),
                assembler: self.options.packages.join("assembler/dist/cli.js"),
                input: self.out.join("app-input.json"),
                app: self.app()?,
                cases: cases.to_path_buf(),
            })
        } else {
            ModuleConformanceReport {
                outcome: GateOutcome::NotEvaluable,
                states: 0,
                agree: 0,
                not_run: 0,
                left_out: 0,
                not_evaluable: Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::NoReference,
                    message: "no query module reads an input: each has one state, the saved \
                              one, which G1 and G4 judge"
                        .to_owned(),
                }),
                modules: Vec::new(),
            }
        };
        self.report(MODULES_REPORT, &report)?;
        let settled = settled::modules(&report);
        self.results.modules = Some(report);
        self.steps.settle("modules", &key, settled)?;
        Ok(Done::Ran)
    }

    /// G3's cases: each captured scenario with the state of the inputs it sets.
    fn g3_cases(&self) -> Result<Vec<rfm_validate::gates::g3::G3Case>, Error> {
        let states = self
            .queries
            .as_ref()
            .map(DataQueries::states)
            .unwrap_or_default();
        let layers = if self.capture.as_ref().is_some_and(|capture| {
            capture
                .scenarios
                .iter()
                .any(|s| s.state.highlights.is_some())
        }) {
            let (_, sheets) = g6::read_source_map(&self.app()?).map_err(Error::Step)?;
            sheets.into_iter().map(|s| (s.sheet.clone(), s)).collect()
        } else {
            BTreeMap::new()
        };
        rfm_assemble::module::g3_cases(self.input()?, states, self.capture.as_ref(), &layers)
            .map_err(|error| Error::Step(error.to_string()))
    }

    /// Why G3 cannot run in this run, when it cannot.
    fn g3_blocked(&self) -> Option<&'static str> {
        if self.capture.is_none() {
            Some("no oracle capture")
        } else if self.results.data.is_none() {
            Some("no data plan: the data path did not complete")
        } else {
            None
        }
    }

    fn g3_fixture(&mut self) -> Result<(), Error> {
        if let Some(why) = self.g3_blocked() {
            self.reason(GateId::G3, Some(DataMode::Fixture), why);
            self.steps.not_run("g3-fixture", why);
            return Ok(());
        }
        self.say("run: G3 on fixtures, after each captured interaction");
        let started = Instant::now();
        let result = self.g3_fixture_inner();
        let finished = self.steps.finish("g3-fixture", started, result);
        self.note_lane("g3-fixture");
        finished
    }

    fn g3_fixture_inner(&mut self) -> Result<Done, Error> {
        let mut key = Hasher::new();
        key.add("tree", self.tree()?)
            .add("capture", &self.capture_bytes);
        let key = key.hex();
        self.carry("g3-fixture", &key, &[G3_FIXTURE_REPORT], &[])?;
        if let Some(report) = self.steps.reuse("g3-fixture", &key, || {
            self.read_report::<G3Report>(G3_FIXTURE_REPORT)
        })? {
            self.results.g3_fixture = Some(report);
            return Ok(Done::Skipped);
        }
        let cases = self.g3_cases()?;
        let _quiet = self.enter_quiet(false)?;
        let report = rfm_validate::gates::g3::run(&rfm_validate::gates::g3::G3Options {
            input: self.input()?,
            app: self.app()?,
            built: self.fixture_built,
            cases: &cases,
            live: None,
            values: None,
        });
        self.report(G3_FIXTURE_REPORT, &report)?;
        let settled = settled::g3(&report);
        self.results.g3_fixture = Some(report);
        self.steps.settle("g3-fixture", &key, settled)?;
        Ok(Done::Ran)
    }

    fn g3_live(&mut self) -> Result<(), Error> {
        let blocked = self.g3_blocked().or_else(|| {
            self.model()
                .is_none()
                .then_some("no deployed semantic model: the data path did not complete")
        });
        if let Some(why) = blocked {
            self.reason(GateId::G3, Some(DataMode::Live), why);
            self.steps.not_run("g3-live", why);
            return Ok(());
        }
        self.say("run: G3 on live data, after each captured interaction");
        let started = Instant::now();
        let result = self.g3_live_inner();
        let finished = self.steps.finish("g3-live", started, result);
        self.note_lane("g3-live");
        finished
    }

    fn g3_live_inner(&mut self) -> Result<Done, Error> {
        let key = self.live_key()?;
        if let Some(report) = self.steps.reuse("g3-live", &key, || {
            self.read_report::<G3Report>(G3_LIVE_REPORT)
        })? {
            self.results.g3_live = Some(report);
            return Ok(Done::Skipped);
        }
        let cases = self.g3_cases()?;
        let (workspace, model) = self
            .model()
            .ok_or_else(|| Error::Step("no deployed semantic model".into()))?;
        let client = PowerBiClient::new(HttpClient::new(self.options.tokens.clone()));
        let runner = Arc::new(ModelRunner::new(client, &workspace, &model).recording());
        let will_drive = cases.iter().any(rfm_validate::gates::g3::driven);
        // Opening the live app sends the saved queries even when the scenario changes no input.
        let _lane = if will_drive {
            self.enter_lane(false)?
        } else {
            None
        };
        if will_drive {
            // As in the live gates: the client's start-up is paid before any page opens.
            g4::QueryRunner::run(&*runner, "EVALUATE {1}").map_err(|e| {
                Error::Step(format!(
                    "the validation endpoint cannot query the model: {e}"
                ))
            })?;
        }
        let _quiet = self.enter_quiet(false)?;
        let (Some(data), Some(capture), Some(queries)) =
            (&self.results.data, &self.capture, &self.queries)
        else {
            return Err(Error::Step("no data plan or capture".into()));
        };
        let judge = g3::values_judge(&data.plan, queries.states(), capture, &runner);
        let live: Arc<dyn g4::QueryRunner> = runner.clone();
        let report = rfm_validate::gates::g3::run(&rfm_validate::gates::g3::G3Options {
            input: self.input()?,
            app: self.app()?,
            built: self.fixture_built,
            cases: &cases,
            live: Some(live),
            values: Some(&judge),
        });
        self.report(G3_LIVE_REPORT, &report)?;
        let settled = settled::g3(&report);
        self.results.g3_live = Some(report);
        self.steps.settle("g3-live", &key, settled)?;
        Ok(Done::Ran)
    }

    /// The model the live gates query: the workspace and the model's id.
    fn model(&self) -> Option<(String, String)> {
        let data = self.results.data.as_ref()?;
        Some((self.options.workspace_id.clone(), data.model_id.clone()?))
    }

    fn endpoint(&self) -> Result<Arc<g4::LiveEndpoint>, Error> {
        let (workspace, model) = self
            .model()
            .ok_or_else(|| Error::Step("no deployed semantic model".into()))?;
        let client = PowerBiClient::new(HttpClient::new(self.options.tokens.clone()));
        let runner = Arc::new(ModelRunner::new(client, &workspace, &model));
        // The first call pays for the client's start-up (a token from the Azure CLI, a
        // connection). Inside a page's settle window that once outlasted it on a loaded machine,
        // and every sheet was reported as never having sent its query; here it is paid before
        // any page opens, and a model that cannot answer fails the step by name.
        g4::QueryRunner::run(&*runner, "EVALUATE {1}").map_err(|e| {
            Error::Step(format!(
                "the validation endpoint cannot query the model: {e}"
            ))
        })?;
        g4::LiveEndpoint::for_app(&self.app()?, runner)
            .map(Arc::new)
            .map_err(|e| Error::Step(e.to_string()))
    }

    fn live_key(&self) -> Result<String, Error> {
        live_report_key(
            &self.tree()?,
            &self.capture_bytes,
            &self.view_bytes,
            self.model(),
            self.results.data.as_ref(),
            self.options.experimental_maps,
        )
    }

    /// The queries whose worksheet G1 left unjudged for a reason in Tableau's reference
    /// ([`g4::reference_undecided`]), with G1's reason and message: the live check and the live
    /// G4a hold them unjudged too ([`g4::held_by_g1`], [`g4::g4a_with`]). A worksheet G1 passed
    /// only at an earlier reading of the clock is held as `clockStale`: the app's query reads
    /// the clock at the capture's time, whose result G1 found differs from Tableau's.
    fn held_by_g1(&self, input: &AppInput) -> BTreeMap<String, (String, String)> {
        let Some(data) = &self.results.data else {
            return BTreeMap::new();
        };
        input
            .sheets
            .iter()
            .filter_map(|module| {
                let sheet = data.sheets.iter().find(|s| s.name == module.name)?;
                if let Some(reading) = &sheet.clock_matched_earlier {
                    let detail = format!(
                        "G1 passed only at the earlier reading of the clock {reading}, within the \
                         window Tableau may serve a stale view; the app reads the clock at the \
                         capture's time"
                    );
                    return Some((module.query.clone(), ("clockStale".to_owned(), detail)));
                }
                let cause = sheet.cause.as_deref()?;
                (sheet.g1 == Some(GateOutcome::NotEvaluable) && g4::reference_undecided(cause))
                    .then(|| {
                        (
                            module.query.clone(),
                            (cause.to_owned(), sheet.detail.clone().unwrap_or_default()),
                        )
                    })
            })
            .collect()
    }

    fn live_gates(&mut self) -> Result<(), Error> {
        self.say("run: G4b, G4a, G4c and the live-data check on live data");
        let started = Instant::now();
        if self.model().is_none() {
            let why = "no deployed semantic model: the data path did not complete";
            for gate in [GateId::G4a, GateId::G4b, GateId::G4c, GateId::LiveData] {
                self.reason(gate, Some(DataMode::Live), why);
            }
            self.reason(GateId::G5, Some(DataMode::Live), why);
            self.steps.not_run("live-gates", why);
            self.steps.not_run("g5", why);
            return Ok(());
        }
        let result = self.live_inner();
        let finished = self.steps.finish("live-gates", started, result);
        self.note_lane("live-gates");
        self.note_pages("live-gates");
        finished
    }

    fn live_inner(&mut self) -> Result<Done, Error> {
        self.ensure_evidence();
        let key = self.live_key()?;
        if let Some((a, b, d, c)) = self.steps.reuse("live-gates", &key, || {
            Some((
                self.read_report::<G4aReport>("reports/g4a.live.json")?,
                self.read_report::<G4bReport>("reports/g4b.live.json")?,
                self.read_report::<LiveDataReport>("reports/live-data.json")?,
                self.read_report::<G4cReport>("reports/g4c.live.json")?,
            ))
        })? {
            self.results.live = Some((a, b, d));
            self.results.live_g4c = Some(c);
            return Ok(Done::Skipped);
        }
        let _lane = self.enter_lane(false)?;
        let endpoint = self.endpoint()?;
        let _quiet = self.enter_quiet(false)?;
        let input = self.input()?;
        let render = g4::render_with(
            &g4::RenderOptions {
                input,
                app: self.app()?,
                built: self.fixture_built,
                evidence: true,
                screenshot: true,
            },
            Some(&endpoint),
        );
        let pages = page_times(&render);
        let calls = endpoint.take_calls();
        // A page read before every component had its answer is not one to carry forward.
        let unsettled: Vec<String> = render
            .dashboards
            .iter()
            .filter(|d| !d.settled)
            .map(|d| {
                if d.pending.is_empty() {
                    d.dashboard.clone()
                } else {
                    format!("{} (waiting for {})", d.dashboard, d.pending.join(", "))
                }
            })
            .collect();
        let b = g4::g4b(input, self.capture.as_ref(), &self.view, &render);
        let held = self.held_by_g1(input);
        let coordinates = coordinates::for_live(
            self.options.experimental_maps,
            self.results.data.as_ref(),
            input,
            &render,
            &calls,
            endpoint.allowed(),
        );
        let a = g4::g4a_with_geography(
            input,
            self.capture.as_ref(),
            &render,
            &held,
            &coordinates,
            self.prepared
                .as_ref()
                .map(|p| (&p.model, self.options.packages.as_path())),
        );
        let c = g4::g4c_rows(input, &render, &self.view, g4::Rows::Live(&calls));
        let d = g4::held_by_g1(
            input,
            g4::live_data_with_coordinates(input, &calls, &coordinates),
            &held,
        );
        self.rendered = pages;
        if !unsettled.is_empty() {
            self.say(&format!(
                "run: live pages read before they settled: {}",
                unsettled.join("; ")
            ));
        }
        util::remove_dir(&self.out.join("live"))?;
        for call in &calls {
            if let Ok(table) = &call.result {
                util::write_json(
                    &self.out.join("live").join(format!("{}.json", call.query)),
                    &table.to_json(),
                )?;
            }
        }
        self.report("reports/g4b.live.json", &b)?;
        self.report("reports/g4a.live.json", &a)?;
        self.report("reports/g4c.live.json", &c)?;
        self.report("reports/live-data.json", &d)?;
        let settled = settled::live(&a, &b, &d) && settled::g4c(&c) && unsettled.is_empty();
        self.results.live = Some((a, b, d));
        self.results.live_g4c = Some(c);
        self.steps.settle("live-gates", &key, settled)?;
        Ok(Done::Ran)
    }

    fn g5(&mut self) -> Result<(), Error> {
        if self.steps.recorded("g5") {
            return Ok(());
        }
        self.say(&format!(
            "run: G5, {} cold and {} warm loads per dashboard",
            self.options.g5_runs, self.options.g5_runs
        ));
        let started = Instant::now();
        let result = self.g5_inner();
        let finished = self.steps.finish("g5", started, result);
        self.note_lane("g5");
        finished
    }

    fn g5_inner(&mut self) -> Result<Done, Error> {
        let mut key = Hasher::new();
        key.add("live", self.live_key()?)
            .add("runs", self.options.g5_runs.to_string())
            .add("tableau", self.tableau_key());
        if self.options.g5_requests_off {
            key.add("requests", "off");
        }
        let key = key.hex();
        if let Some(report) = self.steps.reuse("g5", &key, || {
            self.read_report::<G5Report>(G5_ENDPOINT_REPORT)
        })? {
            self.headline(G5_ENDPOINT_REPORT, report);
            return Ok(Done::Skipped);
        }
        let _lane = self.enter_lane(true)?;
        let endpoint = self.endpoint()?;
        let _quiet = self.enter_quiet(true)?;
        let input = self.input()?;
        let measurement = g5::measure(&g5::G5Options {
            input,
            app: self.app()?,
            target: g5::G5Target::Fixture {
                built: self.fixture_built,
                endpoint: &endpoint,
            },
            runs: self.options.g5_runs,
            requests_off: self.options.g5_requests_off,
        });
        let report = g5::evaluate(
            &input.app.package,
            &measurement,
            self.capture.as_ref(),
            self.tableau.as_ref(),
            RequestPath::ValidationEndpoint,
        );
        self.report(G5_ENDPOINT_REPORT, &report)?;
        let settled = settled::g5(&report);
        self.headline(G5_ENDPOINT_REPORT, report);
        self.steps.settle("g5", &key, settled)?;
        Ok(Done::Ran)
    }

    /// Records a G5 report of one request path; the closest path to the real thing measured is the
    /// gate's.
    fn headline(&mut self, file: &str, report: G5Report) {
        self.results.g5_paths.retain(|(_, r)| r.path != report.path);
        self.results.g5_paths.push((file.to_owned(), report));
        self.results.g5_paths.sort_by_key(|(_, r)| r.path);
        if let Some((file, report)) = self.results.g5_paths.last() {
            self.results.g5 = Some(report.clone());
            self.results.g5_report = Some(file.clone());
        }
    }

    /// What Tableau's timing contributes to the keys of the G5 steps.
    fn tableau_key(&self) -> String {
        self.tableau
            .as_ref()
            .and_then(|t| serde_json::to_vec(t).ok())
            .map(|bytes| crate::util::sha256(&bytes))
            .unwrap_or_default()
    }

    /// Tableau's load time as a series, with the oracle harness: a failure is recorded and does
    /// not stop the run (G5 then has no comparable reference and says so).
    fn tableau_timing(&mut self) -> Result<(), Error> {
        let runs = self.options.g5_runs.min(oracle::MAX_SERIES_RUNS);
        self.say(&format!(
            "run: Tableau's load time, {runs} cold and {runs} warm loads of the published view, \
             one at a time with a pause of {} s before each",
            oracle::SERIES_PAUSE.as_secs()
        ));
        let started = Instant::now();
        let result = self.tableau_inner(runs);
        if let Err(error) = self.steps.finish("tableau-timing", started, result) {
            let why = format!("Tableau's load time could not be measured: {error}");
            self.say(&format!("run: {why}"));
        }
        self.note_lane("tableau-timing");
        Ok(())
    }

    fn tableau_inner(&mut self, runs: u32) -> Result<Done, Error> {
        let mut options = oracle::CaptureOptions::default();
        if let Some(capture) = &self.capture {
            options.viewport = capture.source.viewport;
        }
        let mut key = Hasher::new();
        key.add("view", &self.options.view_url)
            .add("runs", runs.to_string())
            .add("harness", oracle::HARNESS_VERSION)
            .add(
                "viewport",
                serde_json::to_string(&options.viewport).unwrap_or_default(),
            );
        let key = key.hex();
        if let Some(timing) = self.steps.reuse("tableau-timing", &key, || {
            self.read_report::<TableauTiming>(TABLEAU_TIMING)
                .filter(settled::tableau)
        })? {
            self.tableau = Some(timing);
            return Ok(Done::Skipped);
        }
        let cached = self
            .options
            .cache
            .as_ref()
            .map(|dir| dir.join("tableau-timing").join(format!("{key}.json")));
        if let Some(path) = cached.as_ref().filter(|_| !self.options.force)
            && let Some(timing) = cached_timing(path)
        {
            self.say(&format!(
                "run: Tableau's load time reused from {} (measured {})",
                path.display(),
                timing.measured_at
            ));
            self.report(TABLEAU_TIMING, &timing)?;
            self.tableau = Some(timing);
            self.steps.settle("tableau-timing", &key, true)?;
            return Ok(Done::Skipped);
        }
        let quiet = self.enter_quiet(true)?;
        let timing = oracle::load_series(&oracle::SeriesRequest {
            view_url: self.options.view_url.clone(),
            runs,
            pause: oracle::SERIES_PAUSE,
            options,
        })
        .map_err(|e| Error::Step(e.to_string()));
        drop(quiet);
        let timing = timing?;
        self.report(TABLEAU_TIMING, &timing)?;
        let complete = settled::tableau(&timing);
        let failures = timing.failures.len();
        if complete
            && let Some(path) = &cached
            && let Err(error) = util::write_json(path, &timing)
        {
            self.say(&format!("run: Tableau's load time was not cached: {error}"));
        }
        self.tableau = Some(timing);
        if !complete {
            return Err(Error::Step(format!(
                "{failures} of Tableau's loads did not finish; see {TABLEAU_TIMING}"
            )));
        }
        self.steps.settle("tableau-timing", &key, true)?;
        Ok(Done::Ran)
    }

    /// G5 through the deployed app: its connector behind the validation endpoint, then its
    /// production bundle with its own client, and the deployed site itself when a person signs
    /// in. A failure is recorded and does not stop the run.
    fn g5_deployed(&mut self) -> Result<(), Error> {
        if !self.steps.completed("deploy") {
            let why = "the app was not deployed";
            self.steps.not_run("g5-deployed", why);
            return Ok(());
        }
        self.say("run: G5 through the deployed app's connector");
        let started = Instant::now();
        let result = self.g5_deployed_inner();
        if let Err(error) = self.steps.finish("g5-deployed", started, result) {
            self.say(&format!("run: G5 through the deployed app failed: {error}"));
        }
        self.note_lane("g5-deployed");
        Ok(())
    }

    fn g5_deployed_inner(&mut self) -> Result<Done, Error> {
        let (workspace, model) = self
            .model()
            .ok_or_else(|| Error::Step("no deployed semantic model".into()))?;
        let (item, _) = self.item_names()?;
        let runs = self.options.g5_runs;
        let mut key = Hasher::new();
        key.add("tree", self.tree()?)
            .add("workspace", &workspace)
            .add("model", &model)
            .add("item", &item)
            .add("runs", runs.to_string())
            .add("tableau", self.tableau_key())
            .add(
                "signed-in",
                if self.options.g5_site.is_some() {
                    "yes"
                } else {
                    "no"
                },
            );
        if self.options.g5_requests_off {
            key.add("requests", "off");
        }
        let key = key.hex();
        let site_url = self
            .options
            .g5_site
            .as_ref()
            .and_then(|s| s.url.clone())
            .or_else(|| self.url.clone());
        if self.options.g5_site.is_some() && site_url.is_none() {
            return Err(Error::Usage(
                "a G5 measurement on the deployed site needs its address, and no deploy into this \
                 output directory recorded one: pass it with --g5-site-url"
                    .into(),
            ));
        }
        let files: Vec<&str> = G5_DEPLOYED_REPORTS
            .iter()
            .filter(|(_, site)| !site || self.options.g5_site.is_some())
            .map(|(file, _)| *file)
            .collect();
        if let Some(reports) = self.steps.reuse("g5-deployed", &key, || {
            let reports: Vec<(&str, G5Report)> = files
                .iter()
                .filter_map(|f| self.read_report::<G5Report>(f).map(|r| (*f, r)))
                .collect();
            (reports.len() == files.len()).then_some(reports)
        })? {
            for (file, report) in reports {
                self.headline(file, report);
            }
            return Ok(Done::Skipped);
        }

        let record = match self.record.clone() {
            Some(record) => record,
            None => deploy::lookup_record(
                &HttpClient::new(self.options.tokens.clone()),
                &workspace,
                &item,
                APP_BACKEND,
            )?,
        };
        self.steps.scrub_also(&record.item_id, "<item>");
        self.steps.scrub_also(&record.api_url, "<api>");
        self.steps.scrub_also(&record.publishable_key, "<key>");
        let fleet = self.out.join("fleet");
        let bridge = Arc::new(deploy::Bridge::start(
            &fleet,
            &self.toolchain,
            &record,
            &workspace,
            CONNECTOR,
        )?);
        let app = self.app()?;

        // The session: what a signed-in user's first load pays before it can query.
        let mut entra = Vec::new();
        let mut exchange = Vec::new();
        let mut session = None;
        for _ in 0..runs {
            let made = bridge
                .session()
                .map_err(|e| Error::Step(format!("no app session: {e}")))?;
            entra.push(made.entra_ms);
            exchange.push(made.exchange_ms);
            session = Some(made.session);
        }
        let session = session.unwrap_or_default();
        self.steps.scrub_also(&session, "<session>");

        // The idle load comes first: nothing of this step calls the connector before it (the
        // session exchange goes to the app's backend, not to the connector's function).
        let input = self.input()?.clone();
        let dist = self.out.join("g5").join("bundle");
        {
            let _quiet = self.enter_quiet(false)?;
            deploy::build_bundle(&fleet, &app, &self.toolchain, &dist)?;
        }
        let runtime_config = bridge
            .runtime_config()
            .map_err(|e| Error::Step(format!("no runtime configuration: {e}")))?;
        let bundle_site = |floor: Option<Arc<dyn g4::QueryRunner>>| g5::BundleSite {
            dist: dist.clone(),
            runtime_config: runtime_config.clone(),
            session: session.clone(),
            floor,
            hosted: None,
        };
        let _quiet;
        let idle = {
            let since = self.touched().unwrap_or(std::time::UNIX_EPOCH);
            let idle = std::time::SystemTime::now()
                .duration_since(since)
                .unwrap_or_default();
            if let Some(wait) = IDLE_BEFORE_LOAD.checked_sub(idle).filter(|w| !w.is_zero()) {
                self.say(&format!(
                    "run: G5, waiting {} s more for the connector to be idle {} s before the idle \
                     load",
                    wait.as_secs(),
                    IDLE_BEFORE_LOAD.as_secs()
                ));
                std::thread::sleep(wait);
            }
            // Waited holding no lane, so that the runs of a batch wait for their connectors
            // to idle at the same time; the series from here on holds the machine alone.
            _quiet = self.enter_quiet(true)?;
            self.say("run: G5, the first load of the production bundle after the connector idled");
            let idle = g5::idle_load(
                &g5::G5Options {
                    input: &input,
                    app: app.clone(),
                    target: g5::G5Target::Bundle(bundle_site(None)),
                    runs: 1,
                    requests_off: self.options.g5_requests_off,
                },
                since,
            );
            self.touch()?;
            idle
        };

        let mut separate = vec![
            G5Separate {
                what: "session exchange".into(),
                runs: G5Series::new(exchange),
                note: "the brokered exchange of an Entra token for the app's session, end to end \
                       from the harness; a user pays it once per sign-in (the session lasts about \
                       an hour), not on every load"
                    .into(),
            },
            G5Separate {
                what: "Entra token from the cached sign-in".into(),
                runs: G5Series::new(entra),
                note: "silent token from the rayfin CLI's cached sign-in; in the browser the \
                       Fabric sign-in broker does this once per sign-in"
                    .into(),
            },
        ];
        let mut preflight = Vec::new();
        for _ in 0..runs {
            if let Ok((_, ms)) = bridge.preflight("http://127.0.0.1") {
                preflight.push(ms);
            }
        }
        separate.push(G5Separate {
            what: "cross-origin preflight".into(),
            runs: G5Series::new(preflight),
            note: "the OPTIONS request a browser sends before a connector call, the API being on \
                   another origin than the page. The browser series include it, the loopback \
                   origin being cross-origin too; this entry sizes it"
                .into(),
        });
        if let Some(url) = site_url.clone() {
            self.steps.scrub_also(&url, "<site>");
            let mut gate = Vec::new();
            for _ in 0..runs {
                if let Ok((_, ms)) = bridge.get(&url) {
                    gate.push(ms);
                }
            }
            separate.push(G5Separate {
                what: "site's sign-in gate, first document".into(),
                runs: G5Series::new(gate),
                note: "the deployed site's answer to a request without its sign-in cookie: a \
                       lower bound on fetching the app's HTML from the site; the bundle's \
                       scripts and styles from the site are unmeasured"
                    .into(),
            });
        }

        let tableau = self.tableau.clone();
        let capture = self.capture.clone();
        let evaluate = |measurement: &g5::G5Measurement, path| {
            g5::evaluate(
                &input.app.package,
                measurement,
                capture.as_ref(),
                tableau.as_ref(),
                path,
            )
        };
        let runner: Arc<dyn g4::QueryRunner> = bridge.clone();
        let endpoint = Arc::new(
            g4::LiveEndpoint::for_app(&app, runner).map_err(|e| Error::Step(e.to_string()))?,
        );
        // Each measurement on the deployed connector stays under the service's limit, with a
        // pause between them.
        let cool_down = || std::thread::sleep(THROTTLE_WINDOW);
        cool_down();
        self.say("run: G5, the fixture build with the deployed connector behind the endpoint");
        let measurement = g5::measure(&g5::G5Options {
            input: &input,
            app: app.clone(),
            target: g5::G5Target::Fixture {
                built: self.fixture_built,
                endpoint: &endpoint,
            },
            runs,
            requests_off: self.options.g5_requests_off,
        });
        let connector = evaluate(&measurement, RequestPath::ConnectorViaEndpoint);
        drop(endpoint);
        self.touch()?;

        self.say("run: G5, the production bundle with its own client and a signed-in session");
        cool_down();
        let floor: Arc<dyn g4::QueryRunner> = bridge.clone();
        let mut measurement = g5::measure(&g5::G5Options {
            input: &input,
            app: app.clone(),
            target: g5::G5Target::Bundle(bundle_site(Some(floor))),
            runs,
            requests_off: self.options.g5_requests_off,
        });
        measurement.separate.clone_from(&separate);
        measurement.idle = Some(idle);
        let bundle = evaluate(&measurement, RequestPath::DeployedBundle);
        util::remove_dir(&dist)?;
        self.touch()?;

        let site = match (&self.options.g5_site, &site_url) {
            (Some(site), Some(url)) => {
                cool_down();
                self.say(
                    "run: G5 on the deployed site: a browser window opens; sign in there if it \
                     asks (once per profile)",
                );
                let floor: Arc<dyn g4::QueryRunner> = bridge.clone();
                let progress: g5::Progress = Arc::new(|line: &str| eprintln!("{line}"));
                let mut measurement = g5::measure(&g5::G5Options {
                    input: &input,
                    app: app.clone(),
                    target: g5::G5Target::Site(g5::SignedInSite {
                        url: url.clone(),
                        profile: site.profile.clone(),
                        sign_in_timeout: SIGN_IN_TIMEOUT,
                        floor: Some(floor),
                        progress: Some(progress),
                    }),
                    runs,
                    requests_off: self.options.g5_requests_off,
                });
                measurement.separate.clone_from(&separate);
                Some(evaluate(&measurement, RequestPath::DeployedConnector))
            }
            _ => None,
        };
        drop(bridge);
        if site.is_some() {
            self.touch()?;
        }

        let mut written = vec![
            (G5_DEPLOYED_REPORTS[0].0, connector),
            (G5_DEPLOYED_REPORTS[1].0, bundle),
        ];
        if let Some(site) = site {
            written.push((G5_DEPLOYED_REPORTS[2].0, site));
        }
        let mut all_settled = true;
        for (file, report) in written {
            self.report(file, &report)?;
            let report = self
                .read_report::<G5Report>(file)
                .ok_or_else(|| Error::Step(format!("cannot read back {file}")))?;
            all_settled &= settled::g5(&report);
            self.headline(file, report);
        }
        self.steps.settle("g5-deployed", &key, all_settled)?;
        Ok(Done::Ran)
    }

    fn item_names(&self) -> Result<(String, String), Error> {
        let slug = &self.input()?.app.package;
        let item = format!("rfm-ws-{slug}");
        let function = format!("{}_connector", item.replace('-', "_"));
        Ok((item, function))
    }

    fn deploy(&mut self) -> Result<(), Error> {
        self.say("run: deploy with the rayfin CLI");
        let started = Instant::now();
        let Some((workspace, model)) = self.model() else {
            let why = "no deployed semantic model to wire the app to";
            self.reason(GateId::Connector, None, why);
            self.steps.not_run("deploy", why);
            self.steps.not_run("connector", why);
            return Ok(());
        };
        let (item, function) = self.item_names()?;
        let mut key = Hasher::new();
        key.add("tree", self.tree()?)
            .add("workspace", &workspace)
            .add("model", &model)
            .add("item", &item);
        let key = key.hex();
        if let Some(mut summary) = self.steps.reuse("deploy", &key, || {
            self.read_report::<DeploySummary>("reports/deploy.json")
        })? {
            self.url = self.site();
            if let Some(url) = &self.url {
                self.steps.scrub_also(url, "<site>");
            }
            for found in &summary.items {
                self.results.items.left(found.clone());
            }
            self.steps.push(
                "deploy",
                StepStatus::Skipped,
                util::seconds(started),
                Some(
                    "the app and the model are unchanged since the last deploy; its record is \
                     used",
                ),
            );
            if self.steps.reuse("connector", &key, || Some(()))?.is_some() {
                self.steps.push(
                    "connector",
                    StepStatus::Skipped,
                    0.0,
                    Some("unchanged since the last deploy; its earlier result is used"),
                );
                self.results.deploy = Some(summary);
                return Ok(());
            }
            // The deploy stands but its connector check did not pass last time: check again.
            let started = Instant::now();
            let record = deploy::lookup_record(
                &HttpClient::new(self.options.tokens.clone()),
                &workspace,
                &item,
                APP_BACKEND,
            )
            .map_err(|e| e.to_string());
            if let Ok(record) = &record {
                self.steps.scrub_also(&record.item_id, "<item>");
                self.steps.scrub_also(&record.api_url, "<api>");
                self.steps.scrub_also(&record.publishable_key, "<key>");
            }
            let (connector, _) = self.connector(record.as_ref());
            summary.connector = connector;
            self.report("reports/deploy.json", &summary)?;
            let settled = settled::connector(summary.connector.outcome);
            self.results.deploy = Some(summary);
            self.steps
                .push("connector", StepStatus::Ran, util::seconds(started), None);
            self.steps.settle("connector", &key, settled)?;
            return Ok(());
        }
        self.steps.forget("connector")?;
        util::remove_file(&self.out.join(SITE_STATE))?;
        // The rayfin CLI builds the app: a load on the machine, as an install is.
        let _quiet = self.enter_quiet(false)?;

        let app = self.app()?;
        let input = self.input()?;
        let prefix = input.app.env_prefix.clone();
        let token = self
            .options
            .tokens
            .token(Audience::Fabric)
            .map_err(|e| Error::Step(format!("no Fabric token for the deploy: {e}")))?;
        let fleet_root = self.out.join("fleet");
        let fabric = FabricClient::new(HttpClient::new(self.options.tokens.clone()));
        // What stood before the deploy, so that the scorecard can say what it created.
        let before: Vec<String> = [(APP_BACKEND, &item), (USER_DATA_FUNCTION, &function)]
            .into_iter()
            .filter(|(kind, name)| !matches!(fabric.find_item(&workspace, kind, name), Ok(None)))
            .map(|(kind, name)| format!("{kind} {name}"))
            .collect();
        let deployed = deploy::deploy(&deploy::DeployOptions {
            app: &app,
            fleet: &fleet_root,
            toolchain: &self.toolchain,
            workspace: &workspace,
            item: &item,
            token: token.secret().to_owned(),
            model_env: vec![
                (format!("{prefix}_MODEL_WORKSPACE_ID"), workspace.clone()),
                (format!("{prefix}_MODEL_ID"), model.clone()),
            ],
        });
        let deployed = match deployed {
            Ok(deployed) => deployed,
            Err(error) => {
                let message = self.steps.clean(&error.to_string());
                let mut connector = blank_card();
                connector.reason = Some("the deploy failed".into());
                let summary = DeploySummary {
                    outcome: GateOutcome::Fail,
                    reason: Some(message.clone()),
                    item,
                    items: Vec::new(),
                    seconds: util::seconds(started),
                    restored: Vec::new(),
                    connector,
                    first_call_ms: None,
                };
                self.report("reports/deploy.json", &summary)?;
                self.results.deploy = Some(summary);
                self.steps.push(
                    "deploy",
                    StepStatus::Failed,
                    util::seconds(started),
                    Some(&message),
                );
                self.steps.not_run("connector", "the deploy failed");
                return Ok(());
            }
        };
        self.url = deployed.url.clone();
        if let Some(url) = &deployed.url {
            util::write_json(&self.out.join(SITE_STATE), &json!({ "url": url }))?;
        }
        self.record = deployed.record.as_ref().ok().cloned();
        if let Ok(record) = &deployed.record {
            self.steps.scrub_also(&record.item_id, "<item>");
            self.steps.scrub_also(&record.api_url, "<api>");
            self.steps.scrub_also(&record.publishable_key, "<key>");
        }
        if let Some(url) = &deployed.url {
            self.steps.scrub_also(url, "<site>");
        }
        let mut items = Vec::new();
        let mut missing = Vec::new();
        for (kind, name) in [(APP_BACKEND, &item), (USER_DATA_FUNCTION, &function)] {
            match fabric.find_item(&workspace, kind, name) {
                Ok(Some(_)) => {
                    let found = format!("{kind} {name}");
                    if !before.contains(&found) {
                        self.results.items.created(found.clone());
                    }
                    self.results.items.left(found.clone());
                    items.push(found);
                }
                Ok(None) => missing.push(format!("{kind} {name}")),
                Err(error) => missing.push(format!("{kind} {name} ({error})")),
            }
        }
        let outcome = if missing.is_empty() {
            GateOutcome::Pass
        } else {
            GateOutcome::Fail
        };
        let reason = (!missing.is_empty()).then(|| {
            self.steps.clean(&format!(
                "not found after the deploy: {}",
                missing.join(", ")
            ))
        });
        self.steps.push(
            "deploy",
            if outcome == GateOutcome::Pass {
                StepStatus::Ran
            } else {
                StepStatus::Failed
            },
            deployed.seconds,
            reason.as_deref(),
        );
        let started = Instant::now();
        let (connector, first_call_ms) = self.connector(deployed.record.as_ref());
        let summary = DeploySummary {
            outcome,
            reason,
            item,
            items,
            seconds: deployed.seconds,
            restored: deployed.restored,
            connector,
            first_call_ms,
        };
        self.report("reports/deploy.json", &summary)?;
        let deployed = settled::deploy(summary.outcome);
        let checked = settled::connector(summary.connector.outcome);
        self.results.deploy = Some(summary);
        self.steps
            .push("connector", StepStatus::Ran, util::seconds(started), None);
        self.steps.settle("deploy", &key, deployed)?;
        self.steps.settle("connector", &key, deployed && checked)?;
        Ok(())
    }

    /// The deployed site's address, as the last deploy into this output directory recorded it.
    fn site(&self) -> Option<String> {
        let state: Value = util::read_json(&self.out.join(SITE_STATE)).ok()?;
        state["url"].as_str().map(str::to_owned)
    }

    /// Records that the run has just called the deployed connector.
    fn touch(&self) -> Result<(), Error> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        util::write_json(
            &self.out.join(TOUCH_STATE),
            &json!({ "unixMs": u64::try_from(now.as_millis()).unwrap_or(u64::MAX) }),
        )
    }

    /// When the run last called the deployed connector; `None` when it never did.
    fn touched(&self) -> Option<std::time::SystemTime> {
        let state: Value = util::read_json(&self.out.join(TOUCH_STATE)).ok()?;
        let ms = state["unixMs"].as_u64()?;
        Some(std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms))
    }

    /// Checks the deployed connector path against the validation endpoint's rows; with the
    /// first call's time after a deploy.
    fn connector(&mut self, record: Result<&deploy::Record, &String>) -> (GateCard, Option<f64>) {
        let mut card = blank_card();
        let record = match record {
            Ok(record) => record,
            Err(why) => {
                card.outcome = Some(GateOutcome::NotEvaluable);
                card.reason = Some(
                    self.steps
                        .clean(&format!("the deployment record could not be read: {why}")),
                );
                return (card, None);
            }
        };
        match self.connector_inner(record) {
            Ok(checked) => checked,
            Err(error) => {
                card.outcome = Some(GateOutcome::NotEvaluable);
                card.reason = Some(self.steps.clean(&error.to_string()));
                (card, None)
            }
        }
    }

    fn connector_inner(
        &mut self,
        record: &deploy::Record,
    ) -> Result<(GateCard, Option<f64>), Error> {
        let app = self.app()?;
        let input = self.input()?;
        let mut queries = Vec::new();
        for module in input.queries.iter().filter(|q| q.dax.is_some()) {
            let path = app
                .join(g6::FRONTEND)
                .join("src/queries")
                .join(format!("{}.dax", module.name));
            queries.push(json!({ "name": module.name, "dax": util::read_text(&path)? }));
        }
        let list = self.out.join("state/connector-queries.json");
        util::write_json(&list, &queries)?;
        let run = deploy::invoke(
            &self.out.join("fleet"),
            &self.toolchain,
            record,
            CONNECTOR,
            &list,
        );
        util::remove_file(&list)?;
        let run = run?;
        self.touch()?;
        let mut card = blank_card();
        card.report = Some("reports/connector.json".into());
        let mut rows = Vec::new();
        self.results.connector_failures.clear();
        let fail = |subject: &str, check: &str, message: String| FailedCheck {
            gate: GateId::Connector,
            mode: None,
            subject: subject.to_owned(),
            check: check.to_owned(),
            message,
            accepted: None,
        };
        let mut failures = Vec::new();
        if run.status != "ok" {
            // The deployed app refusing its own deployer's session is a measured failure of the
            // app; no cached sign-in to try with measures nothing.
            card.outcome = Some(if run.status == "exchange-failed" {
                GateOutcome::Fail
            } else {
                GateOutcome::NotEvaluable
            });
            card.reason = Some(
                self.steps
                    .clean(run.message.as_deref().unwrap_or(&run.status)),
            );
            if card.outcome == Some(GateOutcome::Fail) {
                failures.push(fail(
                    "session",
                    "exchange",
                    card.reason.clone().unwrap_or_default(),
                ));
            }
        } else {
            let mut pass = 0;
            for query in &run.queries {
                let expected: Option<Value> =
                    util::read_json(&self.out.join("live").join(format!("{}.json", query.name)))
                        .ok();
                let refused = query.code.as_deref() == Some(deploy::QUERY_REFUSED);
                let (outcome, message) = match (&query.error, expected) {
                    // A guard that refuses on the validation endpoint leaves no rows there; the
                    // same refusal through the deployed path agrees with it, and live G4 fails
                    // the sheet with the guard's message.
                    (Some(error), None) if refused => (
                        GateOutcome::NotEvaluable,
                        Some(format!(
                            "the query refused, and the validation endpoint returned no rows: {error}"
                        )),
                    ),
                    (Some(error), _) => (GateOutcome::Fail, Some(error.clone())),
                    (None, None) => (
                        GateOutcome::NotEvaluable,
                        Some("the validation endpoint returned no rows to compare with".into()),
                    ),
                    (None, Some(expected)) => {
                        let columns: Vec<String> = expected["columns"]
                            .as_array()
                            .map(|c| {
                                c.iter()
                                    .filter_map(|c| c["name"].as_str().map(str::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let rows: Vec<Vec<Value>> =
                            serde_json::from_value(expected["rows"].clone()).unwrap_or_default();
                        match deploy::compare(&columns, &rows, &query.columns, &query.rows) {
                            None => (GateOutcome::Pass, None),
                            Some(why) => (GateOutcome::Fail, Some(why)),
                        }
                    }
                };
                if outcome == GateOutcome::Pass {
                    pass += 1;
                }
                let message = message.map(|m| self.steps.clean(&m));
                if outcome == GateOutcome::Fail {
                    failures.push(fail(
                        &query.name,
                        if query.error.is_some() {
                            "error"
                        } else {
                            "rows"
                        },
                        message.clone().unwrap_or_default(),
                    ));
                }
                rows.push(json!({
                    "query": query.name,
                    "ms": query.ms,
                    "rows": query.rows.len(),
                    "outcome": outcome,
                    "message": message,
                }));
            }
            let outcomes: Vec<&str> = rows.iter().filter_map(|r| r["outcome"].as_str()).collect();
            card.passing = Some(Tally {
                pass,
                of: run.queries.len(),
            });
            let refusal = deploy::refusal_failure(run.refusal.as_ref());
            if let Some(why) = &refusal {
                failures.push(fail("refusal", "errorStream", self.steps.clean(why)));
            }
            let empty = deploy::empty_failure(run.empty.as_ref());
            if let Some(why) = &empty {
                failures.push(fail("empty", "emptyResult", self.steps.clean(why)));
            }
            let probes: Vec<&String> = refusal.iter().chain(&empty).collect();
            card.outcome = Some(if outcomes.contains(&"fail") || !probes.is_empty() {
                GateOutcome::Fail
            } else if !outcomes.is_empty() && outcomes.iter().all(|o| *o == "pass") {
                GateOutcome::Pass
            } else {
                GateOutcome::NotEvaluable
            });
            card.reason = match (probes.is_empty(), card.outcome) {
                (false, _) => Some(
                    self.steps.clean(
                        &probes
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join("; "),
                    ),
                ),
                (true, Some(GateOutcome::NotEvaluable)) => {
                    Some("not every query could be compared".into())
                }
                _ => None,
            };
        }
        self.results.connector_failures = failures;
        self.report(
            "reports/connector.json",
            &json!({
                "status": run.status,
                "message": run.message,
                "exchangeMs": run.exchange_ms,
                "queries": rows,
                "refusal": run.refusal.as_ref().map(|probe| json!({
                    "probe": probe,
                    "failure": deploy::refusal_failure(Some(probe)),
                    "packReadsFirstResultSetOnly": probe.pack_defect(),
                })),
                "empty": run.empty.as_ref().map(|probe| json!({
                    "probe": probe,
                    "failure": deploy::empty_failure(Some(probe)),
                })),
            }),
        )?;
        let first = run.queries.first().and_then(|q| q.ms).map(|ms| ms as f64);
        Ok((card, first))
    }

    fn land(&mut self, identity: &Identity) -> Result<(), Error> {
        self.say("run: land the app in the fleet checkout");
        let started = Instant::now();
        let result = self.land_inner(identity);
        self.steps.finish("land", started, result)?;
        self.say("run: the fleet's checks in the checkout");
        let started = Instant::now();
        let result = self.fleet_checks();
        self.steps.finish("fleet-checks", started, result)?;
        let landing = self.landing.as_ref();
        match landed::not_needed(
            landing.map(|l| &l.landed.regeneration),
            landing.is_some_and(|l| l.landed.nothing),
        ) {
            Some(why) => self.steps.not_run("landed-gates", why),
            None => {
                self.say("run: G6 and the fixture gates on the app as it lands, with hand edits");
                let started = Instant::now();
                let result = self.landed_gates();
                self.steps.finish("landed-gates", started, result)?;
            }
        }
        Ok(())
    }

    /// The modules gate's inputs on the landed app: run there when it ran with Node on the tool's
    /// output (some module reads an input), with the output's unserved checks carried over.
    fn landed_modules(&self) -> Option<landed::ModulesRequest> {
        let report = self.results.modules.as_ref()?;
        if report.modules.is_empty() {
            return None;
        }
        let cases = self
            .results
            .data_artifacts
            .get(CONFORMANCE_ARTIFACT)
            .map(|path| util::join(&self.out, path))?;
        let partial = score::failed_checks(&self.results)
            .into_iter()
            .filter(|c| c.gate == GateId::Modules && c.check.starts_with("module:"))
            .collect();
        Some(landed::ModulesRequest {
            input: self.out.join("app-input.json"),
            cases,
            partial,
        })
    }

    /// The gates on the landed app, merged with hand edits ([`landed`]).
    fn landed_gates(&mut self) -> Result<Done, Error> {
        let Some(landing) = &self.landing else {
            return Err(Error::Step("nothing was landed".into()));
        };
        let modules = self.landed_modules();
        let run = landed::run(&landed::Request {
            root: landing.checkout.root(),
            slug: &landing.slug,
            input: self.input()?,
            capture: self.capture.as_ref(),
            geography: self
                .prepared
                .as_ref()
                .map(|p| (&p.model, self.options.packages.as_path())),
            view: &self.view,
            toolchain: &self.toolchain,
            assembler: self.options.packages.join("assembler/dist/cli.js"),
            regeneration: &landing.landed.regeneration,
            accepted: self.results.accepted.as_ref(),
            modules,
        })?;
        for (path, value) in &run.reports {
            self.report(path, value)?;
        }
        if let Some(fleet) = &mut self.results.fleet {
            fleet.landed = Some(run.gates);
        }
        Ok(Done::Ran)
    }

    fn land_inner(&mut self, identity: &Identity) -> Result<Done, Error> {
        let Some(root) = self.options.fleet.clone() else {
            return Err(Error::Usage("no fleet checkout".into()));
        };
        std::fs::create_dir_all(&root).map_err(Error::io("create", &root))?;
        let progress = &mut *self.progress;
        let (checkout, created) = Checkout::open_or_create(
            &root,
            &self.options.packages,
            &self.kit_commit,
            &self.toolchain,
            &mut |line| progress(line),
        )?;
        if created {
            self.say("run: created fleet v0 in the checkout");
        }
        self.read_accepted();
        let entry = self.catalog(identity)?;
        let clean = |text: &str| self.steps.clean(text);
        util::write(
            &self.out.join("catalog.yaml"),
            clean(&entry.to_yaml().map_err(|e| Error::Step(e.to_string()))?),
        )?;
        let slug = self.input()?.app.package.clone();
        let app = self.app()?;
        let landed = checkout.land(
            land::Request {
                slug: &slug,
                app: &app,
                packages: &self.options.packages,
                kit_commit: &self.kit_commit,
                entry,
                clean: &clean,
                options: &self.options.land,
            },
            &self.toolchain,
        )?;
        util::write(
            &self.out.join("catalog.yaml"),
            clean(
                &landed
                    .entry
                    .to_yaml()
                    .map_err(|e| Error::Step(e.to_string()))?,
            ),
        )?;
        for note in &landed.notes {
            self.say(&format!("run: {note}"));
        }
        let changed = landed.changed;
        if landed.previous.is_some() {
            // The entry was settled against the main it lands on: the run is judged by the same.
            self.results.previous.clone_from(&landed.previous);
        }
        self.results.fleet = Some(FleetSummary {
            branch: landed.branch.clone(),
            commit: None,
            app_dir: format!("apps/{slug}"),
            catalog: format!("catalog/{slug}.yaml"),
            checks: BTreeMap::new(),
            checked: Some(landed.scope.clone()),
            regeneration: Some(landed.regeneration.clone()),
            library: Some(landed.library.clone()),
            landed: None,
        });
        self.landing = Some(Landing {
            checkout,
            landed,
            slug,
        });
        Ok(if changed { Done::Ran } else { Done::Skipped })
    }

    fn catalog(&self, identity: &Identity) -> Result<rfm_ir::catalog::CatalogEntry, Error> {
        let card = score::scorecard(
            clone_identity(identity),
            &self.results,
            self.steps.list().to_vec(),
            BTreeMap::new(),
        );
        let input = self.input()?;
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| Error::Step("no plan".into()))?;
        let prints = fingerprint::app(prepared, input);
        let content = prepared
            .workbook
            .source
            .content_sha256
            .clone()
            .ok_or_else(|| Error::Step("the workbook's content digest is not known".into()))?;
        let kit: Value = util::read_json(&self.options.packages.join("kit/package.json"))?;
        let field = |name: &str| {
            kit.get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let library = rfm_ir::catalog::LibraryIdentity {
            package: field("name"),
            version: field("version"),
            commit: self.kit_commit.clone(),
        };
        let composites: BTreeMap<&str, &str> = self
            .results
            .layers
            .values()
            .filter_map(|l| Some((l.sheet.as_str(), l.composite.as_deref()?)))
            .collect();
        Ok(catalog::entry(
            &card,
            &content,
            Some(library),
            &prints,
            &composites,
            self.results.previous.as_ref(),
        ))
    }
    fn fleet_checks(&mut self) -> Result<Done, Error> {
        let Some(landing) = &self.landing else {
            return Err(Error::Step("nothing was landed".into()));
        };
        if landing.landed.nothing {
            return Ok(Done::Skipped);
        }
        let head = landing.checkout.git(&["rev-parse", "HEAD"])?;
        let main = landing.checkout.git(&["rev-parse", "main"])?;
        let reusable = !landing.landed.changed && head != main;
        let reused = if reusable {
            self.steps.reuse("fleet-checks", &head, || {
                self.read_report::<BTreeMap<String, Value>>("reports/fleet-checks.json")
                    .filter(|checks| settled::fleet_checks(outcomes(checks).values()))
            })?
        } else {
            self.steps.forget("fleet-checks")?;
            None
        };
        if let Some(checks) = reused {
            if let Some(fleet) = &mut self.results.fleet {
                fleet.checks = outcomes(&checks);
                fleet.commit = Some(head);
            }
            return Ok(Done::Skipped);
        }
        let root = landing.checkout.root().to_path_buf();
        let apps: Vec<String> = match &landing.landed.scope {
            CheckScope::App { app } => vec![app.clone()],
            CheckScope::All { .. } => Vec::new(),
        };
        let before = landing.checkout.git(&["status", "--porcelain"])?;
        let mut report = BTreeMap::new();
        let unresolved = regen::unresolved(&root, &apps)?;
        report.insert(
            "conflicts".to_owned(),
            if unresolved.is_empty() {
                json!({ "outcome": GateOutcome::Pass })
            } else {
                json!({
                    "outcome": GateOutcome::Fail,
                    "message": format!(
                        "unresolved migration conflicts: {}",
                        unresolved.join(", ")
                    ),
                })
            },
        );
        let only: Vec<&str> = if apps.is_empty() {
            Vec::new()
        } else {
            std::iter::once("--")
                .chain(apps.iter().map(String::as_str))
                .collect()
        };
        let with = |args: &[&'static str]| -> Vec<&str> {
            args.iter().copied().chain(only.iter().copied()).collect()
        };
        // Each app is an npm project of its own, installed from its own lockfile.
        let checks: [(&str, Vec<&str>); 6] = [
            (
                "install",
                vec!["ci", "--no-audit", "--no-fund", "--prefer-offline"],
            ),
            ("install-apps", with(&["run", "ci:apps"])),
            ("typecheck", with(&["run", "typecheck"])),
            ("lint", with(&["run", "lint"])),
            ("test", with(&["test"])),
            ("build", with(&["run", "build"])),
        ];
        for (name, args) in checks {
            // The landing installed the root workspace and the landed app as their manifests and
            // lockfiles now say (an app's stamp also holds the library copy it installs), and left
            // the lockfiles those installs wrote: `npm ci` would install the same trees again.
            let skip = match name {
                "install" => fleet::installed(&root)?,
                "install-apps" => fleet::apps_installed(&root, &apps)?,
                _ => false,
            };
            if skip {
                report.insert(
                    name.to_owned(),
                    json!({
                        "outcome": GateOutcome::Pass,
                        "seconds": 0.0,
                        "skipped": true,
                        "message": "installed by the landing from the same manifests and \
                                    lockfile; not installed again",
                    }),
                );
                continue;
            }
            self.say(&format!("run: fleet {name}"));
            let started = Instant::now();
            let result = fleet::npm(
                &root,
                &self.toolchain,
                &args,
                &format!("npm {}", args.join(" ")),
            );
            let (outcome, message) = match result {
                Ok(()) => (GateOutcome::Pass, None),
                Err(error) => (
                    GateOutcome::Fail,
                    Some(self.steps.clean(&error.to_string())),
                ),
            };
            report.insert(
                name.to_owned(),
                json!({ "outcome": outcome, "seconds": util::seconds(started), "message": message }),
            );
            if name.starts_with("install") {
                if outcome == GateOutcome::Fail {
                    break;
                }
                if name == "install" {
                    fleet::mark_installed(&root)?;
                } else {
                    fleet::mark_apps_installed(&root, &apps)?;
                }
            }
        }
        let Some(landing) = &self.landing else {
            return Err(Error::Step("nothing was landed".into()));
        };
        let after = landing.checkout.git(&["status", "--porcelain"])?;
        if after != before {
            report.insert(
                "clean".to_owned(),
                json!({
                    "outcome": GateOutcome::Fail,
                    "message": format!(
                        "the checks left files that the fleet's .gitignore does not cover:\n{after}"
                    ),
                }),
            );
        }
        self.report("reports/fleet-checks.json", &report)?;
        if let Some(fleet) = &mut self.results.fleet {
            fleet.checks = outcomes(&report);
        }
        Ok(Done::Ran)
    }

    /// Builds the scorecard, commits the landing, and writes the scorecard, its page, the
    /// catalog entry and the pull-request text.
    fn finish(mut self, identity: &Identity) -> Result<Finished, Error> {
        self.read_accepted();
        let mut card = self.card(identity);
        if let Some(mut landing) = self.landing.take() {
            let head = landing.checkout.git(&["rev-parse", "HEAD"])?;
            let commit = if landing.landed.nothing {
                landing.checkout.discard()?;
                None
            } else if landing.landed.changed {
                // The entry was written before the fleet's checks: it takes the final verdict.
                let previous = self.results.previous.as_ref();
                catalog::conclude(&mut landing.landed.entry, &card, previous);
                let yaml = landing
                    .landed
                    .entry
                    .to_yaml()
                    .map_err(|e| Error::Step(e.to_string()))?;
                let yaml = self.steps.clean(&yaml);
                landing.checkout.write_entry(&landing.slug, &yaml)?;
                util::write(&self.out.join("catalog.yaml"), &yaml)?;
                let json = to_json(&card)?;
                let html = page::render(&card);
                let message = self.out.join("commit-message.txt");
                util::write(&message, score::commit_message(&card, &landing.slug))?;
                let landed = landing
                    .checkout
                    .commit_landing(&landing.slug, &json, &html, &message);
                match landed {
                    Ok(commit) => Some(commit),
                    Err(error) => {
                        let detail = self.steps.clean(&error.to_string());
                        self.steps
                            .push("commit", StepStatus::Failed, 0.0, Some(&detail));
                        None
                    }
                }
            } else {
                landing.checkout.discard()?;
                landing.landed.kept.clone().or(Some(head))
            };
            if let Some(commit) = &commit {
                // Only checks that all passed on this commit may be skipped next time.
                let passed = self
                    .results
                    .fleet
                    .as_ref()
                    .is_some_and(|f| settled::fleet_checks(f.checks.values()));
                self.steps.settle("fleet-checks", commit, passed)?;
            }
            if let Some(fleet) = &mut self.results.fleet {
                fleet.commit = commit;
            }
            card = self.card(identity);
        }
        let json = to_json(&card)?;
        util::write(&self.out.join("scorecard.json"), &json)?;
        util::write(&self.out.join("scorecard.html"), page::render(&card))?;
        let provisional = self.out.join(PROVISIONAL);
        match std::fs::remove_file(&provisional) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(Error::io("remove", &provisional)(error));
            }
            _ => {}
        }
        util::write(
            &self.out.join("pull-request.md"),
            score::pull_request(&card),
        )?;
        util::remove_file(&self.out.join(UNFINISHED))?;
        Ok(Finished {
            scorecard: card,
            url: self.url,
        })
    }

    /// Reads the app's accepted deviations from the fleet checkout's `main`, once: written by
    /// people and reviewed there, never by this tool.
    fn read_accepted(&mut self) {
        if self.results.accepted.is_some() {
            return;
        }
        let (Some(root), Some(input)) = (&self.options.fleet, &self.results.input) else {
            return;
        };
        let (root, slug) = (root.clone(), input.app.package.clone());
        let loaded = accepted::read(&root, &slug);
        if let Some(error) = &loaded.error {
            self.say(&format!(
                "run: the accepted deviations cannot be read: {error}"
            ));
        } else if !loaded.entries.is_empty() {
            self.say(&format!(
                "run: {} accepted deviations in {} on main",
                loaded.entries.len(),
                loaded.file
            ));
        }
        self.results.accepted = Some(loaded);
        let commit = self
            .results
            .accepted
            .as_ref()
            .and_then(|l| l.commit.clone());
        if self.results.previous.is_none()
            && let Some(commit) = commit
        {
            match catalog::on_commit(&root, &commit, &slug) {
                Ok(previous) => self.results.previous = previous,
                Err(error) => self.say(&format!(
                    "run: the app's catalog entry on main cannot be read: {error}"
                )),
            }
        }
    }

    fn card(&self, identity: &Identity) -> RunScorecard {
        self.card_with(identity, &[])
    }

    /// The scorecard, with `pending` steps listed as not run yet (a provisional scorecard).
    fn card_with(&self, identity: &Identity, pending: &[String]) -> RunScorecard {
        let mut artifacts = self.results.data_artifacts.clone();
        let slug = self.results.input.as_ref().map(|i| i.app.package.clone());
        let mut add = |name: &str, path: String| {
            artifacts.insert(name.to_owned(), path);
        };
        add("input", "app-input.json".into());
        if let Some(slug) = &slug {
            add("app", format!("fleet/apps/{slug}"));
        }
        for (name, file) in [
            ("reports.g6", "reports/g6.json"),
            ("reports.g2", "reports/g2.json"),
            ("reports.g4b.fixture", "reports/g4b.fixture.json"),
            ("reports.g4a.fixture", "reports/g4a.fixture.json"),
            ("reports.g4c.fixture", "reports/g4c.fixture.json"),
            ("reports.g4b.live", "reports/g4b.live.json"),
            ("reports.g4a.live", "reports/g4a.live.json"),
            ("reports.g4c.live", "reports/g4c.live.json"),
            ("reports.liveData", "reports/live-data.json"),
            ("reports.modules", MODULES_REPORT),
            ("reports.g3.fixture", G3_FIXTURE_REPORT),
            ("reports.g3.live", G3_LIVE_REPORT),
            ("reports.g5", "reports/g5.json"),
            ("reports.deploy", "reports/deploy.json"),
            ("reports.connector", "reports/connector.json"),
            ("reports.fleetChecks", "reports/fleet-checks.json"),
            ("reports.landed.g6", landed::G6_REPORT),
            ("reports.landed.g4b.fixture", landed::G4B_REPORT),
            ("reports.landed.g4a.fixture", landed::G4A_REPORT),
            ("live", "live"),
            ("catalog", "catalog.yaml"),
            ("commitMessage", "commit-message.txt"),
        ] {
            add(name, file.into());
        }
        add("scorecard", "scorecard.json".into());
        add("page", "scorecard.html".into());
        add("pullRequest", "pull-request.md".into());
        let always = ["scorecard", "page", "pullRequest"];
        artifacts.retain(|name, path| always.contains(&name.as_str()) || self.has(path));
        let mut steps = self.steps.list().to_vec();
        for step in pending {
            steps.push(StepScore {
                step: step.clone(),
                status: StepStatus::NotRun,
                seconds: 0.0,
                detail: Some(PENDING.to_owned()),
                pages: Vec::new(),
                carried: None,
            });
        }
        let card = score::scorecard(clone_identity(identity), &self.results, steps, artifacts);
        let mut value = serde_json::to_value(&card).unwrap_or(Value::Null);
        clean_value(&mut value, &self.steps);
        serde_json::from_value(value).unwrap_or(card)
    }
}

fn blank_card() -> GateCard {
    GateCard {
        gate: GateId::Connector,
        mode: None,
        outcome: None,
        reason: None,
        passing: None,
        accepted: None,
        report: None,
        coverage: None,
    }
}

/// The SHA-256 of the file at `path`, when there is one and it can be read.
fn digest(path: Option<&Path>) -> Option<String> {
    std::fs::read(path?).ok().map(|bytes| util::sha256(&bytes))
}

/// Where each page of a render spent its time.
fn page_times(render: &g4::Render) -> Vec<PageTime> {
    let seconds = |ms: u64| Duration::from_millis(ms).as_secs_f64();
    render
        .dashboards
        .iter()
        .map(|d| PageTime {
            page: d.dashboard.clone(),
            seconds: seconds(d.timing.total_ms),
            load_seconds: seconds(d.timing.load_ms),
            settle_seconds: seconds(d.timing.settle_ms),
            reads: d.timing.reads,
            read_seconds: seconds(d.timing.read_ms),
            settled: d.settled,
            attempts: u32::try_from(d.retried.len()).map_or(u32::MAX, |n| n.saturating_add(1)),
            cpu: d.timing.cpu,
        })
        .collect()
}

fn clone_identity(identity: &Identity) -> Identity {
    Identity {
        tool: identity.tool.clone(),
        packages: identity.packages.clone(),
        workbook: identity.workbook.clone(),
        lakehouse: identity.lakehouse.clone(),
        rules: identity.rules.clone(),
    }
}

/// Tableau's timing from the cache at `path`, when it is a complete series written less than
/// [`TABLEAU_TIMING_MAX_AGE`] ago.
fn cached_timing(path: &Path) -> Option<TableauTiming> {
    let age = std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()?;
    if age > TABLEAU_TIMING_MAX_AGE {
        return None;
    }
    let timing: TableauTiming = util::read_json(path).ok()?;
    settled::tableau(&timing).then_some(timing)
}

fn outcomes(report: &BTreeMap<String, Value>) -> BTreeMap<String, GateOutcome> {
    report
        .iter()
        .filter_map(|(name, entry)| {
            let outcome = serde_json::from_value(entry.get("outcome")?.clone()).ok()?;
            Some((name.clone(), outcome))
        })
        .collect()
}

fn to_json(card: &RunScorecard) -> Result<String, Error> {
    let mut json = serde_json::to_string_pretty(card).map_err(|source| Error::Json {
        path: "scorecard.json".into(),
        source,
    })?;
    json.push('\n');
    Ok(json)
}

/// Cleans every string in a JSON value.
fn clean_value(value: &mut Value, steps: &Steps) {
    match value {
        Value::String(text) => *text = steps.clean(text),
        Value::Array(items) => items.iter_mut().for_each(|v| clean_value(v, steps)),
        Value::Object(map) => map.values_mut().for_each(|v| clean_value(v, steps)),
        _ => {}
    }
}

/// The teeth check of the join: swaps the result columns of the first two fields of `query`
/// that have the same value type and different columns, and swaps the fixture's column names
/// alike, so that the fixture app draws the same marks and only live data can tell. Returns the
/// two fields' keys.
///
/// # Errors
///
/// [`Error::Usage`] when the query does not exist or has no such pair of fields.
pub fn swap_columns(input: &mut AppInput, query: &str) -> Result<(String, String), Error> {
    let module = input
        .queries
        .iter_mut()
        .find(|q| q.name == query)
        .ok_or_else(|| Error::Usage(format!("no query module named {query}")))?;
    let fields = &mut module.fields;
    let pair = (0..fields.len())
        .flat_map(|i| (i + 1..fields.len()).map(move |j| (i, j)))
        .find(|&(i, j)| {
            fields[i].value_type == fields[j].value_type && fields[i].column != fields[j].column
        })
        .ok_or_else(|| {
            Error::Usage(format!(
                "query {query} has no two fields of the same type on different columns"
            ))
        })?;
    let (i, j) = pair;
    let a = fields[i].column.clone();
    let b = fields[j].column.clone();
    fields[i].column.clone_from(&b);
    fields[j].column.clone_from(&a);
    let keys = (fields[i].key.clone(), fields[j].key.clone());
    for fixture in input.fixtures.iter_mut().filter(|f| f.query == query) {
        for column in &mut fixture.columns {
            if *column == a {
                column.clone_from(&b);
            } else if *column == b {
                column.clone_from(&a);
            }
        }
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finished earlier run in which `g6` settled with key `k` on dependencies `d`, with its
    /// report and its fixture build.
    fn carry_source() -> tempfile::TempDir {
        let from = tempfile::tempdir().unwrap();
        let root = from.path();
        util::write(&root.join("scorecard.json"), "{}\n").unwrap();
        util::write(&root.join("state/g6.key"), "k\n").unwrap();
        util::write(&root.join(DEPS_KEY), "d\n").unwrap();
        util::write(&root.join("reports/g6.json"), "{\"g6\":1}\n").unwrap();
        util::write(&root.join("app/dist-fixture/fixture.html"), "<html>\n").unwrap();
        from
    }

    const CARRIED: [&str; 2] = ["reports/g6.json", "app/dist-fixture"];

    #[test]
    fn a_changed_plan_prevents_carrying_the_fixture_outline_model() {
        let from = carry_source();
        let model = rfm_assemble::stages::prepare(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../assemble/tests/golden/golden-orders.twb"),
            None,
        )
        .unwrap()
        .model;
        let mut plan = rfm_plan::plan(
            &model,
            &rfm_plan::NameMap::default(),
            &rfm_plan::PlanOptions::default(),
        )
        .plan;
        let key = |plan: &rfm_ir::plan::DataPlan| {
            let mut key = Hasher::new();
            key.add("tree", "unchanged");
            add_outline_inputs(&mut key, "same workbook", Some(&model), Some(plan)).unwrap();
            key.hex()
        };
        let original = key(&plan);
        util::write_json(&from.path().join(repair::OUTLINE_MODEL), &model).unwrap();
        util::write(&from.path().join("state/fixture-gates.key"), &original).unwrap();
        let miss = |key: &str| carry_miss(from.path(), "fixture-gates", key, Some("d"), &CARRIED);
        assert_eq!(miss(&original), None);
        assert!(!plan.worksheets.is_empty());
        plan.worksheets.clear();
        assert!(miss(&key(&plan)).is_some_and(|why| why.contains("another key")));
    }

    #[test]
    fn a_step_is_carried_only_with_its_key_on_the_same_dependencies_from_a_finished_run() {
        let from = carry_source();
        let from = from.path();
        assert_eq!(carry_miss(from, "g6", "k", Some("d"), &CARRIED), None);
        let miss = |key, deps| carry_miss(from, "g6", key, deps, &CARRIED);
        // A changed app (or kit, packages, evaluator or input) is another key.
        assert!(miss("k2", Some("d")).unwrap().contains("another key"));
        assert_eq!(
            miss("k", Some("d2")),
            Some("the installed dependencies differ")
        );
        assert_eq!(
            miss("k", None),
            Some("this run's installed dependencies have no key")
        );
        // A step that did not settle there left no key.
        assert!(
            carry_miss(from, "g2", "k", Some("d"), &["reports/g2.json"])
                .unwrap()
                .contains("did not settle there: it failed")
        );
        assert_eq!(
            carry_miss(
                from,
                "g6",
                "k",
                Some("d"),
                &["reports/g6.json", "app/missing"]
            ),
            Some("its result is not all there")
        );
        util::write(&from.join(UNFINISHED), UNFINISHED_TEXT).unwrap();
        assert_eq!(miss("k", Some("d")), Some("that run did not finish"));
    }

    #[test]
    fn a_carried_step_copies_its_results_and_is_recorded_as_carried_with_its_source() {
        let from = carry_source();
        let out = tempfile::tempdir().unwrap();
        // A stale fixture build in this run is replaced, not merged.
        util::write(&out.path().join("app/dist-fixture/stale.js"), "x\n").unwrap();
        copy_carried(from.path(), out.path(), &CARRIED).unwrap();
        let model = rfm_assemble::stages::prepare(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../assemble/tests/golden/golden-orders.twb"),
            None,
        )
        .unwrap()
        .model;
        util::write_json(&from.path().join(repair::OUTLINE_MODEL), &model).unwrap();
        copy_carried(from.path(), out.path(), FIXTURE_GATE_OPTIONAL).unwrap();
        let carried_model: rfm_ir::semantic::SemanticModel =
            util::read_json(&out.path().join(repair::OUTLINE_MODEL))
                .expect("fixture carry kept a readable outline model");
        assert_eq!(
            serde_json::to_value(carried_model).unwrap(),
            serde_json::to_value(model).unwrap()
        );
        assert!(out.path().join("app/dist-fixture/fixture.html").is_file());
        assert!(!out.path().join("app/dist-fixture/stale.js").exists());
        assert_eq!(
            util::read_text(&out.path().join("reports/g6.json")).unwrap(),
            "{\"g6\":1}\n"
        );

        let source = plain(from.path());
        let mut steps = Steps::new(
            out.path(),
            false,
            vec![(source.clone(), "<earlier>".to_owned())],
        );
        let carried = CarriedStep {
            from: source,
            key: "k".to_owned(),
            deps: "d".to_owned(),
        };
        steps.carry("g6", "k", carried.clone()).unwrap();
        assert_eq!(steps.reuse("g6", "k", || Some(())).unwrap(), Some(()));
        steps
            .finish("g6", Instant::now(), Ok(steps::Done::Skipped))
            .unwrap();
        let score = &steps.list()[0];
        assert_eq!(score.status, StepStatus::Skipped);
        assert_eq!(
            score.carried,
            Some(CarriedStep {
                from: "<earlier>".to_owned(),
                ..carried.clone()
            })
        );
        assert!(score.detail.as_deref().unwrap().contains("<earlier>"));

        // A carried step whose result could not be read back runs, and is not recorded as carried.
        steps.carry("g2", "k", carried).unwrap();
        steps
            .finish("g2", Instant::now(), Ok(steps::Done::Ran))
            .unwrap();
        assert_eq!(steps.list()[1].carried, None);
    }

    #[test]
    fn a_change_to_either_packages_source_changes_the_keys_of_generate_and_of_the_app_gates() {
        let root = tempfile::tempdir().unwrap();
        packages::fixture::write(root.path());
        let packages = root.path().join("packages");
        let app = root.path().join("app");
        util::write(&app.join("package.json"), "{}\n").unwrap();
        let keys = |built: &packages::Built| {
            (
                generate_key(b"input", &packages, built).unwrap(),
                tree_key(&app, &packages, built, "evaluator").unwrap(),
            )
        };
        let before = keys(&packages::verify(&packages).unwrap());
        // Edits that leave the build's output unchanged still change both keys, once rebuilt.
        for source in ["kit/src/index.ts", "assembler/src/index.ts"] {
            util::write(&packages.join(source), "// a comment\nexport {};\n").unwrap();
            assert!(
                packages::verify(&packages).is_err(),
                "{source} without a rebuild"
            );
            packages::fixture::stamp(root.path());
            let after = keys(&packages::verify(&packages).unwrap());
            assert_ne!(after.0, before.0, "generate after {source}");
            assert_ne!(after.1, before.1, "the app's tree after {source}");
        }
        // A different program judges the same app again: its gates may have been corrected.
        let built = packages::verify(&packages).unwrap();
        assert_ne!(
            tree_key(&app, &packages, &built, "evaluator").unwrap(),
            tree_key(&app, &packages, &built, "a corrected evaluator").unwrap()
        );
    }
}
