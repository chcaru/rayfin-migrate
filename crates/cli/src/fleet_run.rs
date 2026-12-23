//! `rayfin-migrate fleet run`: a batch of workbooks, each through `run`, and one portfolio
//! summary.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use rfm_fabric::AzureCliTokenProvider;
use rfm_ir::gates::{RunResult, ToolIdentity};
use rfm_ir::pins::{PinKind, PinStatus};
use rfm_run::batch::{self, BatchOptions, Job, MAX_JOBS, Spawned};
use rfm_run::captures::{self, Attempt, Kind, Ready};
use rfm_run::portfolio;

/// Arguments of `fleet run`.
#[derive(Debug, clap::Args)]
#[command(
    long_about = "Run every workbook of a manifest through `run` (without landing, and without \
    deploying unless --deploy), each in a process of its own, at most --jobs at a time, and write \
    one portfolio \
    summary: portfolio.json (also printed) and portfolio.html in --out. One workbook's failure or \
    crash does not stop the others. First, one workbook at a time and paced, Tableau's data and \
    rendered view of each workbook that has none (`oracle capture`, `oracle evidence`, partial \
    when whole fails), where the manifest names them or under --out/captures; a refusal by the \
    source stops the captures, not the batch. Each run starts as soon as its own captures are \
    done. A workbook whose last run in --out finished with the same \
    inputs (workbook, capture, view, staging and model ids, lakehouse, tool and built packages) \
    is not started again, so an interrupted batch resumes where it stopped. Exits with 0 when \
    every workbook passed, 1 when any failed, else 5 when any passed but was not fully evaluated \
    (as `run` exits 5), else 3 when the rest passed with accepted deviations."
)]
pub struct Args {
    /// The manifest (TOML): `version = 1`, optional `[defaults]` (workspace, lakehouse,
    /// staging_prefix, model_prefix, captures, evidence, no_stage, time_zones), optional
    /// `[workspaces.<name>]` tables (id, lakehouse) and one `[[workbook]]` per workbook (id,
    /// workbook, view_url, optional capture, evidence, staging_id, model_id, time_zones,
    /// workspace, control); paths relative to the manifest.
    manifest: PathBuf,
    /// The batch's output directory: `workbooks/<id>/` per run, `logs/`, `state/` and the
    /// portfolio; reused across batches.
    #[arg(long)]
    out: PathBuf,
    /// At most this many workbooks at once: the Fabric capacity, the query quota of the signed-in
    /// user and this machine's headless browsers are shared by every run. The runs query at once
    /// within the identity's quota, except while one times a series through the validation
    /// endpoint (--g5-without-deploy): then it queries alone.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=MAX_JOBS as i64))]
    jobs: u8,
    /// Only these workbooks (manifest ids, comma separated). The portfolio still covers every
    /// workbook run in `--out`, the others by their last run; the exit code and `--compare` cover
    /// these only.
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Start every workbook again (each run still skips its own unchanged steps).
    #[arg(long)]
    force: bool,
    /// Start again the workbooks whose last run failed.
    #[arg(long)]
    rerun_failed: bool,
    /// Start nothing: rebuild the portfolio from each workbook's last run in --out, whatever has
    /// changed since (a new tool would otherwise start every workbook again).
    #[arg(long, conflicts_with_all = ["force", "rerun_failed"])]
    summary_only: bool,
    /// A fleet checkout to read each app's accepted deviations from.
    #[arg(long)]
    fleet: Option<PathBuf>,
    /// The workspace id of the workbooks whose manifest names no workspace; default from
    /// RFM_FABRIC_WORKSPACE_ID or the dev environment file. Refused when it is not the id of a
    /// workspace the manifest names.
    #[arg(long)]
    workspace: Option<String>,
    /// Time Tableau and each app through the validation endpoint (G5 informs; it judges only a
    /// deployed app). Off by default: it costs minutes per workbook.
    #[arg(long, conflicts_with = "deploy")]
    g5_without_deploy: bool,
    /// Deploy each app with the rayfin CLI and check its connector, so that G5 judges: one item
    /// per workbook in the workspace, and Tableau's and G5's timed series, which the batch runs
    /// one at a time on a quiet machine (the other runs wait for it to finish, and it for them).
    #[arg(long)]
    deploy: bool,
    /// An earlier batch's portfolio.json: list every workbook result, gate, dashboard and
    /// worksheet outcome and failed check that differs from it (in the portfolio, its page and
    /// the log). Two runs of the same inputs should not differ.
    #[arg(long)]
    compare: Option<PathBuf>,
    /// Take no captures: run each workbook with the captures it has (none where the manifest's
    /// are missing).
    #[arg(long)]
    no_capture: bool,
    /// Take the data captures without the filters' domains (`oracle capture` with
    /// `--no-domains`): faster, by about half a second per filter of each worksheet in each state,
    /// but no filter control's listed values are compared with Tableau's, and each run that has
    /// a control is not fully evaluated. A capture already taken is reused either way.
    #[arg(long)]
    no_domains: bool,
    /// Where the runs' shared installs of the apps' dependencies are kept (default --out/deps).
    /// One directory for every batch on a machine installs each set of dependencies once, not
    /// once per batch: an install is keyed by what it depends on and only read once made.
    #[arg(long)]
    deps: Option<PathBuf>,
    /// The lock file the runs' Spark jobs (stage, derive, statistics) take one at a time
    /// (default --out/state/spark.lock). Give every batch on one capacity the same file: a
    /// small capacity has the cores for one workbook's Spark work at a time.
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
    /// Which staged columns each model also holds for finishing blocked worksheets, passed to
    /// each run (`none`, `blocked`, `all`).
    #[arg(long, default_value = "blocked", value_parser = crate::migrate::parse_finishing)]
    finishing_columns: rfm_plan::FinishingColumns,
    /// Pass `--experimental-maps` to each run: maps planned from the bundled gazetteer and
    /// drawn by the library's map component. Part of every run's key, so a batch with it does
    /// not reuse runs made without it.
    #[arg(long)]
    experimental_maps: bool,
    /// Start even when the workspace has no room for the models and apps the batch would
    /// create. By default the batch counts them against the workspace's 1,000 items first.
    #[arg(long)]
    no_room_check: bool,
    /// Stop an `oracle capture` that has not finished after this many seconds (with its
    /// browser), so that one view that never settles cannot hold the captures of every later
    /// workbook; its workbook runs without it (`captureTimedOut`).
    #[arg(long, value_name = "SECONDS", default_value_t = captures::CAPTURE_LIMIT.as_secs())]
    capture_timeout: u64,
    /// The same for `oracle evidence`.
    #[arg(long, value_name = "SECONDS", default_value_t = captures::EVIDENCE_LIMIT.as_secs())]
    evidence_timeout: u64,
    /// Calls to Tableau Public at once: the first lane takes every data capture and then
    /// rendered views, the second only rendered views. A run starts on its data capture and
    /// waits for its rendered view only at the gates that read it.
    #[arg(long, value_name = "LANES", default_value_t = 2,
          value_parser = clap::value_parser!(u8).range(1..=captures::MAX_LANES as i64))]
    capture_lanes: u8,
    /// The `packages` directory of a built checkout to generate and build every app with
    /// (default RFM_PACKAGES_DIR, else the checkout this binary was built in). Name a checkout
    /// that does not move during the batch: each run reads the packages when it starts, so a
    /// rebuild in the default checkout half-way through a wave changes the library of the runs
    /// after it. Each scorecard records the packages it used (`packages`).
    #[arg(long, value_name = "DIR")]
    packages: Option<PathBuf>,
    /// Run each workbook as `run --fixture-only`: only what needs no Fabric (no workspace, no
    /// token, no model, no staging), with the captures the manifest names (none is taken), so
    /// that a change to how marks are drawn is seen before any batch on Fabric. The summary
    /// tallies the fixture gates (G6, G2, the modules gate, G4a, G4b, G4c and G3 on fixtures)
    /// and says that G1 and the live gates were not run; no workbook is judged passed. Exits 0,
    /// or 1 when --base shows a fixture gate worse, else 5 when a run did not finish or a
    /// workbook could not be compared.
    #[arg(long, conflicts_with_all = ["deploy", "g5_without_deploy", "fleet", "compare"])]
    fixture_only: bool,
    /// With --fixture-only: plan each workbook on the staged copy an earlier batch on Fabric
    /// left, so that the same worksheets are planned as on Fabric (`run --statistics`): DIR is
    /// that batch's --out (each workbook's copy under `workbooks/<id>`) or a directory with one
    /// `<id>` directory per workbook. A workbook whose copy is missing or refused fails its data
    /// step with the reason. The summary says which basis the plans were made on.
    #[arg(long, value_name = "DIR", requires = "fixture_only")]
    statistics: Option<PathBuf>,
    /// With --fixture-only: an earlier fixture-only batch's --out to compare with. Prints, per
    /// workbook, the fixture gates whose outcome changed and the failed checks gained (`+`) and
    /// lost (`-`), and a summary line.
    #[arg(long, value_name = "DIR", requires = "fixture_only")]
    base: Option<PathBuf>,
    /// With --base: also write the comparison as JSON to this file.
    #[arg(long, value_name = "FILE", requires = "base")]
    json: Option<PathBuf>,
    /// Carry each app's offline steps (G6 with its fixture build, G2, the gates on fixtures, the
    /// modules gate, G3 on fixtures) from an earlier batch of the same tool build, usually a
    /// --fixture-only one, instead of running them (`run --carry-from`): DIR is that batch's
    /// --out (each workbook's run under `workbooks/<id>`) or a directory with one `<id>`
    /// directory per workbook. A step is carried only when it settled there with exactly the
    /// key it has here, on the same installed dependencies; otherwise it runs. The batch's
    /// keys are unchanged by it: a carried result is the result the step would have.
    #[arg(long, value_name = "DIR", conflicts_with = "fixture_only")]
    carry_from: Option<PathBuf>,
    /// Run corpus samples whose capture or rendered view is not the one
    /// `corpus/captures.lock.toml` pins (an experiment with a fresh capture of your own), and
    /// let the capture step take a sample's missing files. Each run's scorecard records the
    /// override; a comparison made under it is not the project's. Without it such a batch is
    /// refused before anything runs.
    #[arg(long)]
    capture_override: bool,
}

/// Refuses a batch in which a corpus sample would be judged against other files than its pinned
/// capture and rendered view: a file that differs from its pin, or one missing that the capture
/// step would take afresh. A file missing that is not taken (`taking_none`, or no place to take a
/// rendered view to) is no refusal: the run goes without what reads it. With `overridden` the
/// samples' differences are said and the batch goes on.
fn check_samples(jobs: &[Job], taking_none: bool, overridden: bool) -> anyhow::Result<()> {
    let lock = rfm_run::samples::lock()?;
    let mut problems = Vec::new();
    for job in jobs {
        let Some(id) = &job.sample else { continue };
        let capture = job.capture.as_deref().filter(|c| c.is_file());
        let evidence = job.evidence.as_deref().filter(|e| e.is_file());
        let pins = rfm_run::samples::status(
            &lock,
            id,
            rfm_run::samples::file_sha256(capture).as_deref(),
            rfm_run::samples::file_sha256(evidence).as_deref(),
            overridden,
        );
        let taken = |kind: PinKind| {
            !taking_none
                && match kind {
                    PinKind::Capture => job.capture_target.is_some(),
                    PinKind::Evidence => job.evidence_target.is_some(),
                }
        };
        let status = |kind: PinKind| match kind {
            PinKind::Capture => pins.capture,
            PinKind::Evidence => pins.evidence,
        };
        let found = rfm_run::samples::problems(
            &lock,
            &pins,
            capture.or(job.capture_target.as_deref()),
            evidence.or(job.evidence_target.as_deref()),
        );
        problems.extend(
            found
                .into_iter()
                .filter(|(kind, _)| status(*kind) != PinStatus::Absent || taken(*kind))
                .map(|(_, p)| format!("{}: {p}", job.id)),
        );
    }
    if problems.is_empty() {
        return Ok(());
    }
    if overridden {
        for problem in &problems {
            eprintln!("CAPTURE NOT PINNED (--capture-override): {problem}");
        }
        return Ok(());
    }
    bail!(
        "corpus samples would be judged against files other than their pinned ones \
         (corpus/captures.lock.toml):\n  {}\nPut the pinned files in place (RFM_CAPTURE_DIR, \
         RFM_EVIDENCE_DIR), pin new ones with `cargo xtask corpus pin`, or run an experiment \
         with --capture-override, whose results are not the project's.",
        problems.join("\n  ")
    )
}

pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let started = std::time::Instant::now();
    let mut jobs = batch::load(&args.manifest)?;
    batch::outside_runs(&jobs, &args.out)?;
    let manifest_jobs = jobs.clone();
    if !args.only.is_empty() {
        let unknown: Vec<&String> = args
            .only
            .iter()
            .filter(|id| !jobs.iter().any(|j| &j.id == *id))
            .collect();
        if !unknown.is_empty() {
            bail!("--only names workbooks the manifest does not have: {unknown:?}");
        }
        jobs.retain(|j| args.only.contains(&j.id));
    }
    // A fixture-only run judges the app against its capture; a workbook without one has nothing
    // to run on, and none is taken here.
    if args.fixture_only && !args.summary_only {
        let (with, without): (Vec<Job>, Vec<Job>) = jobs
            .into_iter()
            .partition(|j| j.capture.as_ref().is_some_and(|c| c.is_file()));
        for job in &without {
            eprintln!(
                "{}: not run: --fixture-only needs its capture, and it has none",
                job.id
            );
        }
        jobs = with;
    }
    if !args.summary_only {
        check_samples(
            &jobs,
            args.fixture_only || args.no_capture,
            args.capture_override,
        )?;
    }
    // Every run of the batch builds its app with this Node; one it cannot use is said once,
    // here, before any capture is taken or any run started.
    if !args.summary_only {
        rfm_validate::gates::toolchain::NodeToolchain::find()?;
    }
    if !args.summary_only && !args.no_room_check && !args.fixture_only {
        for (workspace, jobs) in by_workspace(&jobs, args.workspace.as_deref())? {
            if let Some(name) = jobs.first().and_then(|j| j.workspace.as_ref()) {
                eprintln!("workspace {}:", name.name);
            }
            crate::fabric_items::check_room(workspace, &jobs, &args.out, args.deploy)?;
        }
    }
    let exe = std::env::current_exe().context("cannot find this program")?;
    let packages = match &args.packages {
        Some(dir) => {
            std::path::absolute(dir).with_context(|| format!("cannot resolve {}", dir.display()))?
        }
        None => crate::run::packages_dir(),
    };
    let built = rfm_run::packages::verify(&packages)?;
    let mut tool_key = format!(
        "{}\n{}\n{}\ntimed: {}\ndeploy: {}{}",
        rfm_run::util::sha256(
            &std::fs::read(&exe).with_context(|| format!("cannot read {}", exe.display()))?
        ),
        built.kit,
        built.assembler,
        args.g5_without_deploy,
        args.deploy,
        // A fixture-only run is never reused as a full run's, nor the reverse.
        if args.fixture_only {
            "\nfixture-only: true"
        } else {
            ""
        }
    );
    // Only when on, so that a batch without the switch keeps its runs' keys.
    if args.experimental_maps {
        tool_key.push_str("\nmaps: true");
    }
    if args.capture_override {
        tool_key.push_str("\ncapture override: true");
    }
    // Every workbook's staged copy, so that a run is redone when any copy changes.
    if let Some(dir) = &args.statistics {
        tool_key.push_str("\nstatistics: ");
        tool_key.push_str(&statistics_key(dir, &manifest_jobs));
    }
    let options = BatchOptions {
        out: args.out.clone(),
        jobs: usize::from(args.jobs),
        force: args.force,
        rerun_failed: args.rerun_failed,
        tool_key,
    };
    let logs = args.out.join("logs");
    std::fs::create_dir_all(&logs).with_context(|| format!("cannot create {}", logs.display()))?;
    // One fetch of each token for the whole batch: a process's first `az` call costs 3 to 15 s.
    let tokens = (!args.summary_only && !args.fixture_only)
        .then(rfm_fabric::environment::batch_token_provider)
        .flatten()
        .filter(|provider| match provider.handoff() {
            Ok(_) => true,
            Err(e) => {
                eprintln!("tokens: each run asks the Azure CLI itself: {e}");
                false
            }
        });
    let spawn = |job: &Job, dir: &Path| spawn(&exe, args, job, dir, &logs, tokens.as_ref());
    let progress = |line: &str| eprintln!("{line}");
    let records = if args.summary_only {
        batch::recorded(&jobs, &args.out)
    } else if args.no_capture || args.fixture_only {
        batch::run(&jobs, &options, &spawn, &progress)?
    } else {
        // The captures run on threads of their own; each run waits only for its own workbook's
        // data capture to start, and for its rendered view before the gates that read it.
        let ready = Ready::default();
        let source = |job: &Job, kind: Kind, file: &Path, partial: bool| {
            let limit = Duration::from_secs(match kind {
                Kind::Capture => args.capture_timeout,
                Kind::Evidence => args.evidence_timeout,
            });
            let flag = domains_flag(kind, args.no_domains);
            oracle(&exe, job, (kind, flag), file, partial, &logs, limit)
        };
        let (captured, records) = std::thread::scope(|scope| {
            let capturing = scope.spawn(|| {
                let summary = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    captures::run(
                        &jobs,
                        &args.out,
                        &source,
                        captures::PAUSE,
                        usize::from(args.capture_lanes),
                        &|job| ready.put(job),
                        &progress,
                    )
                }));
                // A capture step that ends early must not leave a run waiting.
                if !matches!(summary, Ok(Ok(_))) {
                    captures::clear_pending(&args.out);
                    for job in &jobs {
                        ready.put(job.clone());
                    }
                }
                summary
            });
            let prepare = |job: &Job| ready.take(&job.id).unwrap_or_else(|| job.clone());
            // A job started with its view pending is handed over again once the view is taken.
            let records =
                batch::run_prepared(&jobs, &options, &prepare, &prepare, &spawn, &progress);
            (capturing.join(), records)
        });
        let captured = captured
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| anyhow::anyhow!("the capture step panicked"))?
            .context("the capture step")?;
        for line in captured.lines() {
            eprintln!("{line}");
        }
        records?
    };
    let tool = ToolIdentity {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: crate::run::BUILD_COMMIT.to_owned(),
    };
    let manifest = args
        .manifest
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    // A batch of some workbooks (`--only`) still leaves the portfolio of every workbook run in
    // `--out`; its exit code is that of the workbooks it ran.
    let ran = (!args.only.is_empty())
        .then(|| portfolio::build(tool.clone(), &manifest, &args.out, &jobs, &records));
    let (all_jobs, all_records) = if args.only.is_empty() {
        (jobs.clone(), records)
    } else {
        batch::with_earlier(&manifest_jobs, &jobs, records, &args.out)
    };
    let mut summary = portfolio::build(tool, &manifest, &args.out, &all_jobs, &all_records);
    summary.captures = (!args.no_capture && !args.fixture_only)
        .then(|| rfm_run::util::read_json(&args.out.join(captures::SUMMARY)).ok())
        .flatten();
    summary.wall_seconds = (!args.summary_only).then(|| rfm_run::util::seconds(started));
    if args.fixture_only {
        return fixture_summary(args, &summary);
    }
    for line in portfolio::truth_lines(&summary)
        .into_iter()
        .chain(portfolio::headline_lines(&summary))
    {
        eprintln!("{line}");
    }
    if let Some(earlier) = &args.compare {
        let comparison = rfm_run::compare::compare_only(earlier, &summary, &args.out, &args.only)?;
        for line in rfm_run::compare::lines(&comparison) {
            eprintln!("{line}");
        }
        summary.comparison = Some(comparison);
    }
    rfm_run::util::write_json(&args.out.join("portfolio.json"), &summary)?;
    rfm_run::util::write_json(
        &args.out.join(portfolio::TRUTH_SHEETS),
        &portfolio::truth_sheets(&args.out, &summary.rows),
    )?;
    rfm_run::util::write_json(
        &args.out.join(rfm_run::zones::ZONES),
        &rfm_run::zones::zones(&args.out, &summary.rows),
    )?;
    rfm_run::util::write(
        &args.out.join("portfolio.html"),
        portfolio::render(&summary),
    )?;
    crate::print_json(&summary)?;
    let judged = match &ran {
        Some(ran) => {
            eprintln!(
                "portfolio: {} workbooks, {} run by this batch (--only), the others as their last run in {}",
                summary.rows.len(),
                ran.rows.len(),
                args.out.display()
            );
            ran
        }
        None => &summary,
    };
    let r = &judged.results;
    match portfolio::result(judged) {
        RunResult::Passed => Ok(ExitCode::SUCCESS),
        RunResult::PassedWithAcceptedDeviations => {
            eprintln!(
                "every workbook passed, {} only with accepted deviations",
                r.passed_with_accepted_deviations
            );
            Ok(ExitCode::from(crate::run::ACCEPTED_EXIT))
        }
        RunResult::PassedNotFullyEvaluated => {
            eprintln!(
                "no workbook failed, but {} were not fully evaluated (a gate left unevaluated for want of \
                 an input you can give; each row names it); see {}",
                r.passed_not_fully_evaluated,
                args.out.join("portfolio.html").display()
            );
            Ok(ExitCode::from(crate::run::NOT_FULLY_EVALUATED_EXIT))
        }
        RunResult::NotFullyCompared | RunResult::Failed => bail!(
            "{} of {} workbooks failed, and {} did not finish (not judged: run them again){}; see {}",
            r.failed,
            judged.rows.len(),
            r.did_not_finish,
            if r.passed_not_fully_evaluated > 0 {
                format!(
                    ", and {} more were not fully evaluated (each row names the gate and what to supply)",
                    r.passed_not_fully_evaluated
                )
            } else {
                String::new()
            },
            args.out.join("portfolio.html").display()
        ),
    }
}

/// The end of a fixture-only batch: the portfolio in its usual files, the fixture gates tallied,
/// and with `--base` the comparison. Never a pass: exits 0 when nothing got worse, 1 when a
/// fixture gate did, else 5 when a run did not finish or a workbook could not be compared.
fn fixture_summary(args: &Args, summary: &portfolio::Portfolio) -> anyhow::Result<ExitCode> {
    rfm_run::util::write_json(&args.out.join("portfolio.json"), summary)?;
    rfm_run::util::write(&args.out.join("portfolio.html"), portfolio::render(summary))?;
    crate::print_json(summary)?;
    let tally = rfm_run::fixture::tally(&args.out)?;
    for line in tally.lines() {
        eprintln!("{line}");
    }
    let mut unfinished = !tally.unfinished.is_empty();
    let mut worse = false;
    if let Some(base) = &args.base {
        let comparison = rfm_run::fixture::compare(base, &args.out)?;
        let text = comparison.markdown();
        rfm_run::util::write(&args.out.join(rfm_run::fixture::COMPARISON), &text)?;
        eprint!("\n{text}");
        if let Some(path) = &args.json {
            rfm_run::util::write_json(path, &comparison)?;
        }
        worse = comparison.worse > 0;
        unfinished |= comparison.not_compared > 0;
    }
    Ok(if worse {
        ExitCode::FAILURE
    } else if unfinished {
        ExitCode::from(crate::run::NOT_FULLY_EVALUATED_EXIT)
    } else {
        ExitCode::SUCCESS
    })
}

/// The workspace a job runs in: the manifest's, else the batch's `--workspace` (else `run`'s
/// default).
fn workspace_of<'a>(job: &'a Job, flag: Option<&'a str>) -> Option<&'a str> {
    job.workspace.as_ref().map(|w| w.id.as_str()).or(flag)
}

/// Where `fleet run --statistics DIR` finds workbook `id`'s staged copy: an earlier batch's run
/// directory (`DIR/workbooks/<id>`), else `DIR/<id>`; when neither exists, the first, which the
/// run then refuses as missing.
fn statistics_dir(dir: &Path, id: &str) -> PathBuf {
    let batch = dir.join("workbooks").join(id);
    let flat = dir.join(id);
    if !batch.exists() && flat.exists() {
        flat
    } else {
        batch
    }
}

/// A hash of every workbook's staged copy (or of its absence), in the manifest's order.
fn statistics_key(dir: &Path, jobs: &[Job]) -> String {
    let mut text = String::new();
    for job in jobs {
        let copy = rfm_pipeline::StagedCopy::read(&statistics_dir(dir, &job.id))
            .ok()
            .and_then(|(file, _)| std::fs::read(file).ok())
            .map_or_else(|| "none".to_owned(), |bytes| rfm_run::util::sha256(&bytes));
        text.push_str(&format!("{}={copy}\n", job.id));
    }
    rfm_run::util::sha256(text.as_bytes())
}

/// The jobs by the workspace they run in, so that each workspace's room is counted once. A
/// `--workspace` that names another id than a workspace of the manifest is refused: one of the
/// two is a mistake.
fn by_workspace<'a>(
    jobs: &'a [Job],
    flag: Option<&'a str>,
) -> anyhow::Result<std::collections::BTreeMap<Option<&'a str>, Vec<Job>>> {
    if let Some(flag) = flag
        && let Some(named) = jobs
            .iter()
            .filter_map(|j| j.workspace.as_ref())
            .find(|w| !w.id.eq_ignore_ascii_case(flag))
    {
        bail!(
            "--workspace {flag} is not the workspace {} of the manifest ({}): name the \
             workspace in one place",
            named.name,
            named.id
        );
    }
    let mut groups = std::collections::BTreeMap::<Option<&str>, Vec<Job>>::new();
    for job in jobs {
        groups
            .entry(workspace_of(job, flag))
            .or_default()
            .push(job.clone());
    }
    Ok(groups)
}

/// The flag that says whether a data capture reads the filters' domains, stated either way so
/// that the child's default does not decide it; none for the rendered view.
fn domains_flag(kind: Kind, no_domains: bool) -> Option<&'static str> {
    (kind == Kind::Capture).then_some(if no_domains {
        "--no-domains"
    } else {
        "--domains"
    })
}

/// Runs `oracle <kind>` for one workbook in a child process (with `flag`, the domains flag of a
/// data capture), its stderr to `logs/<id>.<kind>.log` (and `.partial.log`); stops it, its
/// browser with it, at `limit`.
fn oracle(
    exe: &Path,
    job: &Job,
    (kind, flag): (Kind, Option<&str>),
    file: &Path,
    partial: bool,
    logs: &Path,
    limit: Duration,
) -> Attempt {
    let log = logs.join(format!(
        "{}.{}{}.log",
        job.id,
        kind.command(),
        if partial { ".partial" } else { "" }
    ));
    let failed = |stderr: String| Attempt {
        exit: None,
        stderr,
        timed_out: None,
    };
    let Ok(err) = File::create(&log) else {
        return failed(format!("cannot create {}", log.display()));
    };
    let mut command = Command::new(exe);
    command
        .arg("oracle")
        .arg(kind.command())
        .arg(&job.view_url)
        .arg("--out")
        .arg(file);
    if partial {
        command.arg("--allow-partial");
    }
    if let Some(flag) = flag {
        command.arg(flag);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(err));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return failed(format!("cannot start {}: {e}", exe.display())),
    };
    match wait_within(&mut child, limit) {
        Ok(Some(status)) => Attempt {
            exit: status.code(),
            stderr: std::fs::read_to_string(&log).unwrap_or_default(),
            timed_out: None,
        },
        Ok(None) => Attempt {
            exit: None,
            stderr: std::fs::read_to_string(&log).unwrap_or_default(),
            timed_out: Some(limit),
        },
        Err(e) => failed(format!("cannot wait for {}: {e}", exe.display())),
    }
}

/// Waits for a child at most `limit`; past it, kills the child and everything it started (on
/// Windows a browser outlives a killed parent) and returns `None`.
fn wait_within(child: &mut Child, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if cfg!(windows) {
        let taskkill = std::env::var_os("SystemRoot").map_or_else(
            || PathBuf::from("taskkill.exe"),
            |root| PathBuf::from(root).join("System32").join("taskkill.exe"),
        );
        let _ = Command::new(taskkill)
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(None)
}

/// Runs one workbook as `run` in a child process, its output to `logs/<id>.json` and
/// `logs/<id>.log`; with the batch's tokens on its stdin when `tokens` is given.
fn spawn(
    exe: &Path,
    args: &Args,
    job: &Job,
    dir: &Path,
    logs: &Path,
    tokens: Option<&AzureCliTokenProvider>,
) -> Spawned {
    let failed = |error: String| Spawned {
        exit: None,
        error: Some(error),
    };
    let stdout = logs.join(format!("{}.json", job.id));
    let stderr = logs.join(format!("{}.log", job.id));
    let (Ok(out), Ok(err)) = (File::create(&stdout), File::create(&stderr)) else {
        return failed(format!("cannot create the logs of {}", job.id));
    };
    let mut command = Command::new(exe);
    if let Some(dir) = &args.packages {
        command.env(
            crate::run::PACKAGES_ENV,
            std::path::absolute(dir).unwrap_or_else(|_| dir.clone()),
        );
    }
    command
        .arg("run")
        .arg(&job.workbook)
        .arg("--view-url")
        .arg(&job.view_url)
        .arg("--out")
        .arg(dir)
        .arg("--no-land");
    if let Some(capture) = &job.capture {
        command.arg("--capture").arg(capture);
        if let Some(view) = &job.capture_view {
            command.arg("--capture-view").arg(view);
        }
    }
    if let Some(evidence) = &job.evidence {
        command.arg("--evidence").arg(evidence);
        if let Some(marker) = &job.evidence_pending {
            command.arg("--evidence-pending").arg(marker);
        }
    }
    for (flag, value) in [
        ("--staging-id", job.staging_id.as_deref()),
        ("--model-id", job.model_id.as_deref()),
        ("--lakehouse", job.lakehouse.as_deref()),
        ("--workspace", workspace_of(job, args.workspace.as_deref())),
    ] {
        // A fixture-only run reaches no workspace.
        if let Some(value) = value.filter(|_| !args.fixture_only) {
            command.arg(flag).arg(value);
        }
    }
    if job.no_stage {
        command.arg("--no-stage");
    }
    for zone in &job.time_zones {
        command.arg("--time-zone").arg(zone);
    }
    if let Some(fleet) = &args.fleet {
        command.arg("--fleet").arg(fleet);
    }
    // One install per set of dependencies for the whole batch (or every batch sharing --deps),
    // not one per workbook.
    command
        .arg("--deps")
        .arg(args.deps.clone().unwrap_or_else(|| args.out.join("deps")));
    // No run queries while another times a series through the validation endpoint.
    command
        .arg("--query-lane")
        .arg(args.out.join("state").join("query.lock"));
    // A timed series runs alone on the machine; builds, browsers and deploys share it.
    command
        .arg("--quiet-lane")
        .arg(args.out.join("state").join("quiet.lock"));
    // One workbook's Spark job at a time on the capacity.
    command.arg("--spark-lane").arg(
        args.spark_lane
            .clone()
            .unwrap_or_else(|| args.out.join("state").join("spark.lock")),
    );
    if args.keep_failed_notebooks {
        command.arg("--keep-failed-notebooks");
    }
    if args.no_spark_session {
        command.arg("--no-spark-session");
    }
    command
        .arg("--finishing-columns")
        .arg(args.finishing_columns.as_str());
    if args.experimental_maps {
        command.arg("--experimental-maps");
    }
    if args.g5_without_deploy {
        command.arg("--g5-without-deploy");
    }
    if args.deploy {
        command.arg("--deploy");
    }
    if args.fixture_only {
        command.arg("--fixture-only");
        if let Some(statistics) = &args.statistics {
            command
                .arg("--statistics")
                .arg(statistics_dir(statistics, &job.id));
        }
    }
    if let Some(carry) = &args.carry_from {
        command
            .arg("--carry-from")
            .arg(statistics_dir(carry, &job.id));
    }
    if args.capture_override {
        command.arg("--capture-override");
    }
    // The batch's tokens, fetched once (or again when near expiry) rather than once per run.
    let handed = tokens.and_then(|provider| match provider.handoff() {
        Ok(text) => Some(text),
        Err(e) => {
            eprintln!("tokens: {}: the run asks the Azure CLI itself: {e}", job.id);
            None
        }
    });
    if handed.is_some() {
        command.arg("--tokens-on-stdin");
    }
    command
        .stdin(if handed.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    let status = command.spawn().and_then(|mut child| {
        if let (Some(text), Some(mut stdin)) = (&handed, child.stdin.take()) {
            // Dropped at once: the run reads to the end before anything else.
            if let Err(e) = std::io::Write::write_all(&mut stdin, text.as_bytes()) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
        child.wait()
    });
    match status {
        Ok(status) => Spawned {
            exit: status.code(),
            // Kept for an exit with a result only when the run wrote no scorecard of its own
            // (`batch::run_prepared`): an error that stopped it early exits 1 like a failure.
            error: (status.code() != Some(0)).then(|| last_line(&stderr)),
        },
        Err(e) => failed(format!("cannot start {}: {e}", exe.display())),
    }
}

fn last_line(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            text.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| format!("see {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[derive(Debug, clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    #[test]
    fn fleet_run_takes_a_manifest_and_bounds_the_jobs() {
        let args = Cli::try_parse_from(["x", "m.toml", "--out", "o", "--only", "a,b"])
            .unwrap()
            .args;
        assert_eq!(args.jobs, 1, "one at a time by default");
        assert_eq!(args.only, ["a", "b"]);
        assert!(args.compare.is_none() && !args.deploy && !args.no_capture);
        assert!(args.deps.is_none(), "the batch's own store by default");
        assert!(!args.experimental_maps, "maps are off by default");
        assert!(
            Cli::try_parse_from(["x", "m.toml", "--out", "o", "--experimental-maps"])
                .unwrap()
                .args
                .experimental_maps
        );
        assert!(Cli::try_parse_from(["x", "m.toml", "--out", "o", "--deploy"]).is_ok());
        assert!(
            Cli::try_parse_from(["x", "m", "--out", "o", "--deploy", "--g5-without-deploy"])
                .is_err()
        );
        assert!(Cli::try_parse_from(["x", "m.toml", "--out", "o", "--jobs", "4"]).is_ok());
        assert!(Cli::try_parse_from(["x", "m.toml", "--out", "o", "--jobs", "5"]).is_err());
        assert!(Cli::try_parse_from(["x", "m.toml", "--out", "o", "--jobs", "0"]).is_err());
        assert!(
            Cli::try_parse_from(["x", "m.toml", "--out", "o", "--statistics", "s"]).is_err(),
            "--statistics only with --fixture-only"
        );
        let args = Cli::try_parse_from([
            "x",
            "m.toml",
            "--out",
            "o",
            "--fixture-only",
            "--statistics",
            "s",
        ])
        .unwrap()
        .args;
        assert_eq!(args.statistics.as_deref(), Some(Path::new("s")));
        assert!(
            Cli::try_parse_from([
                "x",
                "m",
                "--out",
                "o",
                "--fixture-only",
                "--carry-from",
                "f"
            ])
            .is_err(),
            "a fixture-only batch has nothing to carry"
        );
        let args = Cli::try_parse_from(["x", "m.toml", "--out", "o", "--carry-from", "f"])
            .unwrap()
            .args;
        assert_eq!(args.carry_from.as_deref(), Some(Path::new("f")));
    }

    #[test]
    fn a_data_capture_is_told_whether_to_read_domains_and_the_rendered_view_is_not() {
        // `oracle capture` reads domains unless told not to: `--no-domains` must reach it.
        assert_eq!(domains_flag(Kind::Capture, true), Some("--no-domains"));
        assert_eq!(domains_flag(Kind::Capture, false), Some("--domains"));
        assert_eq!(domains_flag(Kind::Evidence, true), None);
        assert_eq!(domains_flag(Kind::Evidence, false), None);
    }

    #[test]
    fn a_workbooks_staged_copy_is_found_in_a_batch_or_a_flat_directory_and_keys_the_batch() {
        let job = |id: &str| Job {
            id: id.into(),
            workbook: PathBuf::from(format!("{id}.twbx")),
            view_url: "https://e".into(),
            capture: None,
            capture_view: None,
            evidence: None,
            capture_target: None,
            evidence_target: None,
            evidence_pending: None,
            staging_id: None,
            model_id: None,
            workspace: None,
            lakehouse: None,
            no_stage: false,
            time_zones: Vec::new(),
            control: false,
            sample: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("workbooks/a/data")).unwrap();
        std::fs::create_dir_all(d.join("b")).unwrap();
        assert_eq!(statistics_dir(d, "a"), d.join("workbooks/a"));
        assert_eq!(statistics_dir(d, "b"), d.join("b"));
        assert_eq!(
            statistics_dir(d, "c"),
            d.join("workbooks/c"),
            "missing: refused later"
        );

        let jobs = [job("a"), job("b")];
        let none = statistics_key(d, &jobs);
        let copy = |text: &str| {
            let staging = serde_json::json!({"schemaVersion": 1, "stagingId": "s",
                                             "runId": text, "status": "succeeded"});
            let file = serde_json::json!({"schemaVersion": 1, "staging": staging});
            std::fs::write(
                d.join("workbooks/a/data")
                    .join(rfm_pipeline::STAGED_COPY_FILE),
                serde_json::to_vec(&file).unwrap(),
            )
            .unwrap();
        };
        copy("r1");
        let one = statistics_key(d, &jobs);
        assert_ne!(one, none, "a copy that appears reruns the batch");
        assert_eq!(statistics_key(d, &jobs), one);
        copy("r2");
        assert_ne!(
            statistics_key(d, &jobs),
            one,
            "and so does one that changes"
        );
    }

    #[test]
    fn each_workspace_is_counted_once_and_a_contrary_flag_is_refused() {
        let job = |id: &str, workspace: Option<&str>| Job {
            id: id.into(),
            workbook: PathBuf::from(format!("{id}.twbx")),
            view_url: "https://e".into(),
            capture: None,
            capture_view: None,
            evidence: None,
            capture_target: None,
            evidence_target: None,
            evidence_pending: None,
            staging_id: None,
            model_id: None,
            workspace: workspace.map(|id| rfm_run::batch::Workspace {
                name: format!("w{}", &id[..1]),
                id: id.into(),
            }),
            lakehouse: None,
            no_stage: false,
            time_zones: Vec::new(),
            control: false,
            sample: None,
        };
        let (one, two) = (
            "10000000-0000-0000-0000-000000000000",
            "20000000-0000-0000-0000-000000000000",
        );
        let jobs = [
            job("a", Some(one)),
            job("b", Some(two)),
            job("c", None),
            job("d", Some(one)),
        ];
        let ids = |groups: std::collections::BTreeMap<Option<&str>, Vec<Job>>| {
            groups
                .into_iter()
                .map(|(w, jobs)| {
                    (
                        w.map(str::to_owned),
                        jobs.iter().map(|j| j.id.clone()).collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(by_workspace(&jobs, None).unwrap()),
            [
                (None, vec!["c".to_owned()]),
                (Some(one.to_owned()), vec!["a".to_owned(), "d".to_owned()]),
                (Some(two.to_owned()), vec!["b".to_owned()]),
            ]
        );
        assert_eq!(workspace_of(&jobs[2], Some(one)), Some(one));
        let refused = by_workspace(&jobs, Some(one)).unwrap_err().to_string();
        assert!(refused.contains("is not the workspace w2"), "{refused}");
        assert!(by_workspace(&jobs[..1], Some(one)).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn a_child_past_its_limit_is_stopped_with_what_it_started() {
        // cmd starts ping, which would outlive a killed cmd.
        let mut child = Command::new("cmd")
            .args(["/c", "ping -n 30 127.0.0.1 >nul"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now();
        assert!(
            wait_within(&mut child, Duration::from_secs(1))
                .unwrap()
                .is_none()
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        let mut quick = Command::new("cmd").args(["/c", "exit 3"]).spawn().unwrap();
        let status = wait_within(&mut quick, Duration::from_secs(20)).unwrap();
        assert_eq!(status.and_then(|s| s.code()), Some(3));
    }
}
