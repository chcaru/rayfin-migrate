//! `rayfin-migrate run`: everything from a workbook to a gated, deployed and landed app.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, bail};
use rfm_fabric::stage;
use rfm_ir::gates::RunResult;
use rfm_pipeline::run::source::SourceRun;
use rfm_plan::FinishingColumns;
use rfm_run::{G5_RUNS, RunOptions, SignedInSite};

/// The exit code of a run that passed only because a person accepted each remaining failure.
pub const ACCEPTED_EXIT: u8 = 3;

/// The exit code of a run that passed but was not fully evaluated: a gate on how the app looks or
/// behaves lacked an input the user can give, or a report was not fully compared.
/// 4 is the oracle's "timed out".
pub const NOT_FULLY_EVALUATED_EXIT: u8 = 5;

/// The commit this binary was built from (`build.rs`), with `-dirty` when its sources differed.
pub(crate) const BUILD_COMMIT: &str = env!("RFM_BUILD_COMMIT");

/// Where the built TypeScript packages are, when not this repository's `packages/`.
pub(crate) const PACKAGES_ENV: &str = "RFM_PACKAGES_DIR";
/// The fleet checkout to land apps in, when `--fleet` is not given.
const FLEET_ENV: &str = "RFM_FLEET_DIR";

/// The fleet checkout under the home directory when neither `--fleet` nor `RFM_FLEET_DIR` is
/// given. A macro, so that `--fleet`'s help and [`fleet_dir`] read the same text.
macro_rules! default_fleet {
    () => {
        ".rayfin-migrate/fleet/rayfin-migrate-samples"
    };
}

/// Arguments of `run`.
#[derive(Debug, clap::Args)]
#[command(
    long_about = "Run everything from a workbook to a gated, deployed and landed app: \
    migrate the data path (G0, G1), plan and generate the app with the generated DAX, build it \
    and run the app gates in fixture mode (G6, G4a, G4b, G4c) and in live mode against the \
    deployed model (G4a, G4b, G4c, G5), deploy it with the rayfin CLI (--deploy) and land it in a fleet \
    checkout on its migrate/ branch, merged with any hand edits made to the app since its last \
    migration.\n\nWrites scorecard.json and scorecard.html to --out \
    and prints the scorecard. Exits with 0 when the run passed: every visible worksheet is \
    planned, emitted without a placeholder and passes every gate that can be evaluated. Exits \
    with 3 when the only failures left are checks a named person accepted as deviations in the \
    app's accepted-deviations.yaml on the fleet's main (read from --fleet, also with \
    --no-land); the scorecard shows them as failed, accepted. Exits with 5 when nothing failed \
    but a gate on how the app looks or behaves could not be evaluated for want of an input you \
    can give: G4c without Tableau's rendered view (--evidence), G3 when the app reads a filter \
    or parameter and the capture records no scenario that changes one (oracle capture \
    --scenarios); the result is \"passed, not fully evaluated\", not a pass, and the scorecard \
    and stderr name the gates and what to supply. Exits with 1 otherwise. Steps \
    whose inputs have not changed since the last run into the same --out are skipped (--force \
    runs them all). Without --deploy, neither Tableau nor the app is timed: G5 judges only the \
    deployed app (--g5-without-deploy measures through the validation endpoint anyway)."
)]
pub struct Args {
    /// The packaged workbook (.twbx).
    workbook: PathBuf,
    /// The published view the oracle captures.
    #[arg(long)]
    view_url: String,
    /// Where to write the artifacts, the app and the scorecard; reused across runs.
    #[arg(long)]
    out: PathBuf,
    /// An oracle capture of the view to use instead of capturing.
    #[arg(long)]
    capture: Option<PathBuf>,
    /// The view `--capture` is of, when the batch kept an earlier capture of this workbook after
    /// it could not take `--view-url`'s: G1 judges on it (`fleet run`).
    #[arg(long, value_name = "URL", hide = true, requires = "capture")]
    capture_view: Option<String>,
    /// Tableau's rendered view (`oracle evidence --out`) for gate G4c to compare the app with;
    /// defaults to `<id>.evidence.json` beside the capture `<id>.json`, when there is one.
    #[arg(long, value_name = "EVIDENCE")]
    evidence: Option<PathBuf>,
    /// A marker that exists while a batch is still taking `--evidence`: the run starts without
    /// it and waits for the marker to go before the gates that read the view, and reads the view
    /// only when the batch gave it (`fleet run`).
    #[arg(long, value_name = "MARKER", hide = true, requires = "evidence")]
    evidence_pending: Option<PathBuf>,
    /// Deploy the app with the rayfin CLI and check the deployed connector path.
    #[arg(long)]
    deploy: bool,
    /// The staging id (lowercase letters, digits, `_`); default from the workbook file name.
    #[arg(long)]
    staging_id: Option<String>,
    #[arg(
        long,
        help = concat!(
            "The fleet checkout to land the app in and to read its accepted deviations from; \
            default from RFM_FLEET_DIR, else `",
            default_fleet!(),
            "` under the home directory (USERPROFILE, else HOME). Created (with `git init`) when \
            absent. With --no-land it is only read, and only when given"
        )
    )]
    fleet: Option<PathBuf>,
    /// Do not land the app in a fleet checkout.
    #[arg(long)]
    no_land: bool,
    /// Update the fleet's copy of the component library (packages/kit) when it differs from the
    /// one this app was built with, even though other apps use it (they are not re-gated; the
    /// pull request lists them). Without it, such a landing is refused.
    #[arg(long, conflicts_with = "no_land")]
    update_library: bool,
    /// For an app whose catalog entry records no baseline (landed by fleet v0): the commit whose
    /// apps/<slug> was the tool's untouched output, for a three-way merge with the hand edits.
    #[arg(long, value_name = "COMMIT", conflicts_with = "no_land")]
    baseline: Option<String>,
    /// The lakehouse, `rfm_<scope>_<name>`; created when absent.
    #[arg(long, default_value = stage::RUN_LAKEHOUSE)]
    lakehouse: String,
    /// The semantic model; default from the lakehouse scope and the model id.
    #[arg(long)]
    model: Option<String>,
    /// The model id: names the model tables, the derive notebook and, by default, the model;
    /// default the staging id. A run on a staged copy other runs share needs its own.
    #[arg(long)]
    model_id: Option<String>,
    /// Never stage: a staged copy that is not current stops the data path instead of being
    /// replaced (for a staged copy other runs share).
    #[arg(long)]
    no_stage: bool,
    /// The workspace id; default from RFM_FABRIC_WORKSPACE_ID or the dev environment file.
    #[arg(long)]
    workspace: Option<String>,
    /// The time zone Tableau read its clock in when the capture was taken: the Tableau site's,
    /// an IANA name such as `America/Los_Angeles` or `UTC`. Without one, a worksheet that reads
    /// `TODAY()` or `NOW()` is blocked. Repeat it while the zone is not decided: a worksheet
    /// whose plan differs between the zones is not evaluable (`clockZoneUndecided`), and so is one
    /// that fails while its plan under the first zone differs a day before the capture
    /// (`clockStale`: Tableau can serve a view computed hours before). The source server's zone:
    /// UTC for Tableau Public, the server's own zone for a Tableau Server.
    #[arg(long = "time-zone", value_parser = crate::migrate::parse_zone)]
    time_zones: Vec<rfm_plan::Zone>,
    /// Swap the result columns of two same-typed fields of this query module (the teeth check
    /// of the join; the fixtures are swapped alike, so only live data can tell). Implies
    /// --no-land and no deploy.
    #[arg(long, value_name = "QUERY")]
    swap_columns: Option<String>,
    /// Run every step, even when its inputs have not changed.
    #[arg(long)]
    force: bool,
    /// Runs per G5 series (cold and warm).
    #[arg(long, default_value_t = G5_RUNS)]
    g5_runs: u32,
    /// Load the app in G5 with every query sent alone (`?requests=off`) instead of each
    /// dashboard's requests, to compare the two (the reports say which in their key).
    #[arg(long)]
    g5_requests_off: bool,
    /// Time Tableau and the app (G5 through the validation endpoint, and five warm runs of
    /// each query on the data path) even without --deploy. Without a deployment G5 judges
    /// nothing, so by default such a run times neither.
    #[arg(long, conflicts_with = "deploy")]
    g5_without_deploy: bool,
    /// A directory of installs shared between runs: the app's node_modules becomes a link to
    /// the install there for its exact dependencies, made once (the rayfin CLI deploys from it
    /// too; it does not write into it).
    #[arg(long, value_name = "DIR")]
    deps: Option<PathBuf>,
    /// A directory of results reused across runs (Tableau's timing of a view, for a week);
    /// default `~/.rayfin-migrate/cache`.
    #[arg(long, value_name = "DIR")]
    cache: Option<PathBuf>,
    /// Use no cache directory.
    #[arg(long, conflicts_with = "cache")]
    no_cache: bool,
    /// A lock file shared by the runs of a batch: the steps that query the model (the data
    /// path, the gates on live data, G5 through the validation endpoint) hold it, so that one
    /// run at a time sends queries under the identity's request limit.
    #[arg(long, value_name = "FILE")]
    query_lane: Option<PathBuf>,
    /// A lock file shared by the runs of a batch for the machine: a timed series (Tableau's,
    /// G5's) holds it alone, and the steps that load the machine (installs, builds, browsers,
    /// the deploy) hold it shared, so that no run's timings are measured beside another's build.
    #[arg(long, value_name = "FILE")]
    quiet_lane: Option<PathBuf>,
    /// A lock file shared by runs on one capacity: the data path's Spark jobs (stage, derive,
    /// statistics) hold it alone, so that one workbook's Spark work runs at a time.
    #[arg(long, value_name = "FILE")]
    spark_lane: Option<PathBuf>,
    /// Leave a job's notebook in the workspace when its job failed, to debug it there. Every
    /// job notebook is otherwise deleted when its job ends (a workspace holds at most 1,000
    /// items); its source is kept locally under `notebooks/`.
    #[arg(long)]
    keep_failed_notebooks: bool,
    /// Run the Spark programs (staging, statistics, derive) as one notebook job each, as before
    /// the Spark session: by default they run in one session of the lakehouse, started once and
    /// deleted after the last of them.
    #[arg(long)]
    no_spark_session: bool,
    /// Which staged columns the model also holds, hidden, for finishing blocked worksheets by
    /// hand: `blocked` (every staged column a blocked worksheet reads), `all` (every staged
    /// column) or `none` (only what the planned queries read). No planned query changes.
    #[arg(long, default_value = "blocked", value_parser = crate::migrate::parse_finishing)]
    finishing_columns: FinishingColumns,
    /// Plan a map's generated latitude, longitude and geometry from the bundled gazetteer and
    /// draw it with the library's map component, as `migrate data` and `assemble` do with the
    /// same switch (`docs/spikes/maps.md`). Not proven against Tableau.
    #[arg(long)]
    experimental_maps: bool,
    /// Also measure G5 on the deployed site itself, in a visible browser window a person signs
    /// in to (once per browser profile). Needs --deploy.
    #[arg(long, requires = "deploy")]
    g5_sign_in: bool,
    /// The browser profile kept for --g5-sign-in; default
    /// `~/.rayfin-migrate/g5-profile`. It holds the site's sign-in: keep it private.
    #[arg(long, requires = "g5_sign_in")]
    g5_profile: Option<PathBuf>,
    /// The deployed site's address for --g5-sign-in, needed when the deploy is skipped because
    /// nothing changed (the deploy prints it).
    #[arg(long, requires = "g5_sign_in")]
    g5_site_url: Option<String>,
    /// Read access tokens handed over by `fleet run` on stdin before anything else (one fetch
    /// per batch instead of one per run); each is used until five minutes before it expires,
    /// then the Azure CLI is asked. The tokens never go to a command the run starts.
    #[arg(long, hide = true)]
    tokens_on_stdin: bool,
    /// Run only what needs no Fabric, for comparing how two builds draw the same captures: the
    /// data planned on this machine, then the app planned, generated and built, and the gates on
    /// fixtures (G6, G2, G4a, G4b, G4c, the modules gate, G3). No workspace is read and no token
    /// fetched; G0, G1, the domains and every live gate are not run, and the run never passes
    /// (exit 1, its first failure says why). Needs --capture.
    #[arg(
        long,
        requires = "capture",
        conflicts_with_all = [
            "deploy", "g5_without_deploy", "tokens_on_stdin", "swap_columns", "fleet",
            "update_library", "baseline",
        ]
    )]
    fixture_only: bool,
    /// With --fixture-only: plan on the staged copy an earlier run of the data path on Fabric
    /// left, read from DIR (that run's output directory, its `data` directory, or the
    /// `staged-copy.json` itself): its names, types and statistics, with the rules that read
    /// statistics on, so that the same worksheets are planned as on Fabric. A copy this build
    /// would not plan on (other extracts, another staging program, statistics of another staging
    /// run or by another statistics program) fails the data step with the reason. Without it the
    /// plan uses synthetic names and no statistics.
    #[arg(long, value_name = "DIR", requires = "fixture_only")]
    statistics: Option<PathBuf>,
    /// Carry the app's offline steps (G6 with its fixture build, G2, the gates on fixtures, the
    /// modules gate, G3 on fixtures) from the earlier run in DIR, usually a --fixture-only run of
    /// the same tool build, instead of running them: a step is carried only when it settled
    /// there with exactly this run's key (the same generated app tree, kit, packages, evaluator,
    /// that is this program, and the step's inputs) and DIR's installed dependencies are this
    /// run's; otherwise it runs here. Each carried step names DIR and its key in the scorecard.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["fixture_only", "force"])]
    carry_from: Option<PathBuf>,
    /// Go on when the view is a corpus sample's and its capture or rendered view is not the one
    /// `corpus/captures.lock.toml` pins (an experiment with a fresh capture): the scorecard
    /// records the override, and a comparison made under it is not the project's. Without it
    /// the mismatch is only recorded; `fleet run` refuses it.
    #[arg(long)]
    capture_override: bool,
}

pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let staging_id = match &args.staging_id {
        Some(id) => stage::validate_staging_id(id)?,
        None => stage::default_staging_id(&args.workbook),
    };
    if let Some(model) = &args.model {
        rfm_fabric::model::check_name(model)?;
    }
    if args.g5_runs == 0 {
        bail!("--g5-runs must be at least 1");
    }
    let teeth = args.swap_columns.is_some();
    // With --no-land an explicit --fleet is still read, for its accepted deviations.
    let fleet = if teeth || args.fixture_only || (args.no_land && args.fleet.is_none()) {
        None
    } else {
        Some(fleet_dir(args.fleet.as_deref())?)
    };
    let options = RunOptions {
        workbook: args.workbook.clone(),
        view_url: args.view_url.clone(),
        out: args.out.clone(),
        capture: args.capture.clone(),
        capture_view: args.capture_view.clone(),
        evidence: args.evidence.clone(),
        evidence_pending: args.evidence_pending.clone(),
        staging_id,
        // A fixture-only run reads no workspace and fetches no token.
        workspace_id: if args.fixture_only {
            String::new()
        } else {
            crate::fabric::resolve_workspace(args.workspace.as_deref())?
        },
        lakehouse: args.lakehouse.clone(),
        model_id: args
            .model_id
            .as_deref()
            .map(stage::validate_model_id)
            .transpose()?,
        model: args.model.clone(),
        allow_staging: !args.no_stage,
        time_zones: args.time_zones.clone(),
        tokens: if args.fixture_only {
            std::sync::Arc::new(rfm_fabric::EnvTokenProvider::with_lookup(|_| None))
        } else if args.tokens_on_stdin {
            let mut handed = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut handed)
                .context("cannot read the handed tokens on stdin")?;
            rfm_fabric::environment::token_provider_handed(Some(&handed))
                .context("cannot use the handed tokens")?
        } else {
            crate::fabric::token_provider()?
        },
        packages: packages_dir(),
        source: packages_dir().parent().map(Path::to_path_buf),
        commit: BUILD_COMMIT.to_owned(),
        deploy: args.deploy && !teeth,
        fleet,
        no_land: args.no_land || args.fixture_only,
        swap_columns: args.swap_columns.clone(),
        force: args.force,
        g5_runs: args.g5_runs,
        g5_requests_off: args.g5_requests_off,
        g5_without_deploy: args.g5_without_deploy,
        deps: args.deps.clone(),
        cache: if args.no_cache {
            None
        } else {
            match &args.cache {
                Some(dir) => Some(dir.clone()),
                None => Some(home()?.join(".rayfin-migrate").join("cache")),
            }
        },
        query_lane: args.query_lane.clone(),
        quiet_lane: args.quiet_lane.clone(),
        spark_lane: args.spark_lane.clone(),
        keep_failed_notebooks: args.keep_failed_notebooks,
        spark_session: !args.no_spark_session,
        finishing: args.finishing_columns,
        experimental_maps: args.experimental_maps,
        land: rfm_run::land::LandOptions {
            update_library: args.update_library,
            baseline: args.baseline.clone(),
        },
        g5_site: if args.g5_sign_in {
            Some(SignedInSite {
                url: args.g5_site_url.clone(),
                profile: match &args.g5_profile {
                    Some(dir) => dir.clone(),
                    None => home()?.join(".rayfin-migrate").join("g5-profile"),
                },
            })
        } else {
            None
        },
        fixture_only: args.fixture_only,
        statistics: args.statistics.clone(),
        carry_from: args.carry_from.clone(),
        capture_override: args.capture_override,
    };
    dispatch(
        SourceRun::Tableau(&options),
        |_| {
            Err(rfm_run::Error::Usage(
                "no report comparator registered".to_owned(),
            ))
        },
        &[],
    )
}

fn dispatch(
    input: SourceRun<'_, &RunOptions>,
    compare: impl FnOnce(
        &rfm_pipeline::run::source::ReportInput<'_>,
    ) -> Result<rfm_run::ReportComparison, rfm_run::Error>,
    report_rule_files: &[(&str, &[u8])],
) -> anyhow::Result<ExitCode> {
    let finished = rfm_run::run_source(input, compare, report_rule_files, &mut |line| {
        eprintln!("{line}")
    })?;
    crate::print_json(&finished.scorecard)?;
    if let Some(url) = &finished.url {
        eprintln!("deployed app: {url}");
    }
    exit_code(&finished.scorecard)
}

/// The exit code for a run's result: 0 passed, [`ACCEPTED_EXIT`] passed with accepted
/// deviations, [`NOT_FULLY_EVALUATED_EXIT`] not fully evaluated or compared, an error (1) failed.
fn exit_code(card: &rfm_ir::gates::RunScorecard) -> anyhow::Result<ExitCode> {
    let unevaluated = rfm_run::score::unevaluated_line(&card.unevaluated);
    match card.result {
        RunResult::Passed => Ok(ExitCode::SUCCESS),
        RunResult::PassedNotFullyEvaluated => {
            if matches!(card.source, rfm_ir::gates::ScorecardSource::Report { .. }) {
                eprintln!("all report visuals matched; other gates were not run");
                return Ok(ExitCode::from(NOT_FULLY_EVALUATED_EXIT));
            }
            eprintln!(
                "the run passed, {}",
                unevaluated.as_deref().unwrap_or("not fully evaluated")
            );
            Ok(ExitCode::from(NOT_FULLY_EVALUATED_EXIT))
        }
        RunResult::NotFullyCompared => {
            if let rfm_ir::gates::ScorecardSource::Report { report } = &card.source {
                let matched = report
                    .visuals
                    .iter()
                    .filter(|visual| {
                        visual.outcome == rfm_ir::gates::ReportVisualOutcome::ProducedValuesMatched
                    })
                    .count();
                eprintln!(
                    "the report was not fully compared: {matched} of {} visuals matched",
                    report.visuals.len()
                );
            } else {
                eprintln!("the report was not fully compared");
            }
            Ok(ExitCode::from(NOT_FULLY_EVALUATED_EXIT))
        }
        RunResult::PassedWithAcceptedDeviations => {
            let accepted: Vec<String> = card
                .failed_checks
                .iter()
                .filter_map(|c| {
                    c.accepted.as_ref().map(|a| {
                        format!(
                            "{} {} {} (accepted by {})",
                            rfm_run::score::check_gate(c),
                            c.subject,
                            c.check,
                            a.accepted_by
                        )
                    })
                })
                .collect();
            eprintln!(
                "the run passed only with accepted deviations: {}",
                accepted.join("; ")
            );
            Ok(ExitCode::from(ACCEPTED_EXIT))
        }
        RunResult::Failed => match unevaluated {
            Some(line) => bail!(
                "the run did not pass: {}; also {line}",
                card.failures.join("; ")
            ),
            None => bail!("the run did not pass: {}", card.failures.join("; ")),
        },
    }
}

pub(crate) fn packages_dir() -> PathBuf {
    std::env::var_os(PACKAGES_ENV).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages"),
        PathBuf::from,
    )
}

fn fleet_dir(given: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Some(dir) = given {
        return Ok(dir.to_path_buf());
    }
    if let Some(dir) = std::env::var_os(FLEET_ENV) {
        return Ok(PathBuf::from(dir));
    }
    let home = home().map_err(|_| {
        anyhow::anyhow!("no home directory: pass --fleet, set {FLEET_ENV} or pass --no-land")
    })?;
    Ok(default_fleet_under(&home))
}

fn default_fleet_under(home: &Path) -> PathBuf {
    default_fleet!()
        .split('/')
        .fold(home.to_path_buf(), |dir, part| dir.join(part))
}

fn home() -> anyhow::Result<PathBuf> {
    match std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        Some(home) => Ok(PathBuf::from(home)),
        None => bail!("no home directory"),
    }
}

#[cfg(test)]
mod tests {
    const REPORT_RULES: &[(&str, &[u8])] = &[("crates/cli/src/run.rs", include_bytes!("run.rs"))];

    #[test]
    fn unobserved_report_uses_exit_five() {
        let out = tempfile::tempdir().unwrap();
        let code = super::dispatch(
            rfm_pipeline::run::source::SourceRun::Report(rfm_pipeline::run::source::ReportInput {
                file: std::path::Path::new("toy.report"),
                capture: rfm_pipeline::run::source::ReportCapture::Missing,
                out: out.path(),
                tool: rfm_ir::gates::ToolIdentity {
                    version: "0".into(),
                    commit: "test".into(),
                },
            }),
            |_| {
                Ok(rfm_run::ReportComparison {
                    evidence_status: None,
                    visuals: vec![],
                })
            },
            REPORT_RULES,
        )
        .unwrap();
        assert_eq!(code, std::process::ExitCode::from(5));
    }

    #[test]
    fn failed_and_all_matched_reports_use_the_cli_exit_contract() {
        use rfm_ir::gates::{
            ReportEvidenceStatus, ReportVisual, ReportVisualOutcome, ToolIdentity,
        };
        use rfm_pipeline::run::source::{ReportCapture, ReportInput, SourceRun};
        use std::{path::Path, process::ExitCode};

        for outcome in [
            ReportVisualOutcome::ProducedValuesFailed,
            ReportVisualOutcome::ProducedValuesMatched,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let code = super::dispatch(
                SourceRun::Report(ReportInput {
                    file: Path::new("toy.report"),
                    capture: ReportCapture::File(Path::new("toy.capture")),
                    out: dir.path(),
                    tool: ToolIdentity {
                        version: "0".into(),
                        commit: "test".into(),
                    },
                }),
                |_| {
                    Ok(rfm_run::ReportComparison {
                        evidence_status: Some(ReportEvidenceStatus::Available),
                        visuals: vec![ReportVisual {
                            id: "visual".into(),
                            outcome,
                            reasons: vec![],
                        }],
                    })
                },
                REPORT_RULES,
            );
            if outcome == ReportVisualOutcome::ProducedValuesFailed {
                let error =
                    code.expect_err("the failed comparison must reach the CLI failure path");
                assert!(
                    error
                        .to_string()
                        .starts_with("the run did not pass: visual: values failed"),
                    "expected a failed visual verdict, not an unrelated error: {error:#}"
                );
            } else {
                assert_eq!(code.unwrap(), ExitCode::from(5));
            }
        }
    }

    #[test]
    fn spent_report_budget_round_trips_and_exits_five() {
        use rfm_ir::gates::{
            Cell, ReportEvidenceStatus, ReportVisual, ReportVisualOutcome, RunScorecard,
            ToolIdentity,
        };
        use rfm_pipeline::run::source::{ReportCapture, ReportInput, SourceRun};
        use rfm_validate::gates::g1::G1Options;
        use rfm_validate::reference::{
            ReferenceColumn, ReferenceOutcome, ReferenceTable, ReferenceType,
        };

        let table = |pairs: [[f64; 2]; 2]| ReferenceTable {
            columns: ["x", "y"]
                .map(|id| ReferenceColumn {
                    id: id.into(),
                    value_type: ReferenceType::F64,
                    measure: true,
                })
                .to_vec(),
            rows: pairs
                .into_iter()
                .map(|pair| pair.into_iter().map(|x| Cell::Real(x * 1e-9)).collect())
                .collect(),
        };
        let dir = tempfile::tempdir().unwrap();
        let code = super::dispatch(
            SourceRun::Report(ReportInput {
                file: Path::new("toy.report"),
                capture: ReportCapture::File(Path::new("toy.capture")),
                out: dir.path(),
                tool: ToolIdentity {
                    version: "0".into(),
                    commit: "test".into(),
                },
            }),
            |_| {
                let (outcome, report) = table([[0.0, 0.0], [0.1, 1.8]]).compare(
                    "saved",
                    "visual",
                    &table([[0.05, 0.9], [0.5, -0.5]]),
                    &G1Options {
                        matching_budget: 1,
                        ..G1Options::default()
                    },
                );
                Ok(rfm_run::ReportComparison {
                    evidence_status: Some(ReportEvidenceStatus::Available),
                    visuals: vec![ReportVisual {
                        id: "visual".into(),
                        outcome: match outcome {
                            ReferenceOutcome::Failed => ReportVisualOutcome::ProducedValuesFailed,
                            ReferenceOutcome::Matched { .. } => {
                                ReportVisualOutcome::ProducedValuesMatched
                            }
                            _ => ReportVisualOutcome::ProducedNotCompared,
                        },
                        reasons: outcome.visual_reasons(&report),
                    }],
                })
            },
            REPORT_RULES,
        );
        assert_eq!(
            code.expect("budget exhaustion must not enter the exit-1 path"),
            ExitCode::from(5)
        );
        let bytes = std::fs::read(dir.path().join("scorecard.json")).unwrap();
        let card: RunScorecard = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(card.result, RunResult::NotFullyCompared);
        assert!(!card.passed);
        assert!(card.failures.is_empty());
        let json = serde_json::to_value(card).unwrap();
        assert_eq!(
            json,
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
        );
        assert_eq!(json["version"], 9);
        assert_eq!(
            json["report"]["visuals"][0]["outcome"],
            "producedNotCompared"
        );
        assert_eq!(
            json["report"]["visuals"][0]["reasons"],
            serde_json::json!(["matchingUndecided"])
        );
        let html = std::fs::read_to_string(dir.path().join("scorecard.html")).unwrap();
        assert!(html.contains("ProducedNotCompared (matchingUndecided)"));
    }

    use super::*;
    use clap::Parser as _;

    #[test]
    fn either_live_coordinate_hold_exits_five() {
        use rfm_run::score::{Identity, Results, scorecard};
        use serde_json::{Value, json};

        for hold_marks in [true, false] {
            let reason = json!({
                "reason":"generatedCoordinateNotCompared", "message":"coordinate numbers not compared"
            });
            let status = |hold| if hold { "notEvaluable" } else { "pass" };
            let why = |hold| if hold { reason.clone() } else { Value::Null };
            let a = serde_json::from_value(json!({
                "app":"test", "outcome":status(hold_marks), "worksheets":[{
                    "worksheet":"map", "chart":"map", "outcome":status(hold_marks),
                    "notEvaluable":why(hold_marks), "data":[], "disagreements":[]
                }]
            }))
            .unwrap();
            let b = serde_json::from_value(json!({
                "app":"test", "outcome":"pass", "dashboards":[]
            }))
            .unwrap();
            let d = serde_json::from_value(json!({
                "app":"test", "outcome":status(!hold_marks), "queries":[{
                    "query":"map", "outcome":status(!hold_marks), "notEvaluable":why(!hold_marks),
                    "rows":1, "expectedRows":1, "fields":[]
                }]
            }))
            .unwrap();
            let mut card = scorecard(
                Identity {
                    tool: serde_json::from_value(json!({"version":"0", "commit":"test"})).unwrap(),
                    packages: None,
                    workbook: serde_json::from_value(json!({
                        "file":"test.twbx", "sha256":"00", "viewUrl":"https://example.invalid"
                    }))
                    .unwrap(),
                    lakehouse: "test".into(),
                    rules: Default::default(),
                },
                &Results {
                    live: Some((a, b, d)),
                    ..Results::default()
                },
                Vec::new(),
                Default::default(),
            );
            // This synthetic card only ran the live checks; isolate their effect on an
            // otherwise successful run.
            card.failures.clear();
            card.result = RunResult::Passed;
            card.result = rfm_run::score::result_of(&card);
            assert!(matches!(
                &card.source,
                rfm_ir::gates::ScorecardSource::Tableau { .. }
            ));
            assert_eq!(
                serde_json::to_value(&card).unwrap()["result"],
                "passedNotFullyEvaluated"
            );
            assert_eq!(exit_code(&card).unwrap(), ExitCode::from(5));
        }
    }

    #[derive(Debug, clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    #[test]
    fn run_takes_the_documented_arguments() {
        let cli = Cli::try_parse_from([
            "x",
            "book.twbx",
            "--view-url",
            "https://example.com/v",
            "--out",
            "out",
            "--capture",
            "c.json",
            "--deploy",
            "--staging-id",
            "ws_book",
        ])
        .unwrap();
        let args = cli.args;
        assert!(args.deploy);
        assert_eq!(args.staging_id.as_deref(), Some("ws_book"));
        assert_eq!(args.lakehouse, "rfm_slice_lakehouse");
        assert_eq!(args.g5_runs, G5_RUNS);
        assert!(!args.no_land && args.fleet.is_none());
        assert!(
            args.model_id.is_none() && !args.no_stage,
            "default: own model, may stage"
        );
        let shared = Cli::try_parse_from([
            "x",
            "b",
            "--view-url",
            "u",
            "--out",
            "o",
            "--staging-id",
            "p2_book",
            "--model-id",
            "rs_book",
            "--no-stage",
        ])
        .unwrap()
        .args;
        assert!(shared.model_id.as_deref() == Some("rs_book") && shared.no_stage);
        assert!(!shared.g5_without_deploy && shared.deps.is_none() && !shared.no_cache);
        let base = ["x", "b", "--view-url", "u", "--out", "o"];
        let with = |extra: &[&str]| Cli::try_parse_from(base.iter().chain(extra)).map(|c| c.args);
        assert!(with(&["--deps", "d", "--g5-without-deploy"]).is_ok());
        assert!(with(&["--deps", "d", "--deploy", "--quiet-lane", "q"]).is_ok());
        assert!(with(&["--g5-without-deploy", "--deploy"]).is_err());
        assert!(with(&["--cache", "c", "--no-cache"]).is_err());
        assert!(!shared.experimental_maps, "maps are off by default");
        assert!(with(&["--experimental-maps"]).unwrap().experimental_maps);
        let read_only = Cli::try_parse_from([
            "x",
            "b",
            "--view-url",
            "u",
            "--out",
            "o",
            "--fleet",
            "f",
            "--no-land",
        ])
        .unwrap()
        .args;
        assert!(
            read_only.no_land && read_only.fleet.is_some(),
            "--fleet with --no-land reads the accepted deviations without landing"
        );
        assert!(Cli::try_parse_from(["x", "b", "--view-url", "u"]).is_err());
        assert!(!args.g5_sign_in);
        let signed_in = Cli::try_parse_from([
            "x",
            "b",
            "--view-url",
            "u",
            "--out",
            "o",
            "--deploy",
            "--g5-sign-in",
            "--g5-profile",
            "p",
            "--g5-site-url",
            "https://example.com/app",
        ])
        .unwrap()
        .args;
        assert!(signed_in.g5_sign_in);
        assert_eq!(signed_in.g5_profile, Some(PathBuf::from("p")));
        assert!(
            Cli::try_parse_from(["x", "b", "--view-url", "u", "--out", "o", "--g5-sign-in"])
                .is_err(),
            "measuring the deployed site needs --deploy"
        );
        assert!(
            Cli::try_parse_from([
                "x",
                "b",
                "--view-url",
                "u",
                "--out",
                "o",
                "--deploy",
                "--g5-profile",
                "p"
            ])
            .is_err(),
            "a profile without --g5-sign-in is a mistake"
        );
    }

    #[test]
    fn an_explicit_fleet_wins() {
        assert_eq!(fleet_dir(Some(Path::new("f"))).unwrap(), PathBuf::from("f"));
    }

    #[test]
    fn the_fleet_help_names_the_default_the_code_uses() {
        let default = default_fleet_under(Path::new("home"));
        let shown: Vec<String> = default
            .strip_prefix("home")
            .unwrap()
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let command = <Cli as clap::CommandFactory>::command();
        let fleet = command
            .get_arguments()
            .find(|a| a.get_id() == "fleet")
            .unwrap();
        let help = fleet.get_help().unwrap().to_string();
        assert!(help.contains(&format!("`{}`", shown.join("/"))), "{help}");
    }
}
