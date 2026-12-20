//! `rayfin-migrate fleet organize`: what is in a portfolio, offline (architecture section 12).

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use rfm_ir::gates::ToolIdentity;
use rfm_run::batch::Spawned;
use rfm_run::organize::{self, Options, analyze::WaveLimits};
use serde::Serialize;

/// Arguments of `fleet organize`.
#[derive(Debug, clap::Args)]
#[command(
    long_about = "Profile every workbook of a portfolio offline (no Fabric, no Tableau), each in \
    a process of its own with a time limit, into a catalog under --out/fleet/catalog/ and its \
    pattern index; then write one report, organize.json and organize.html: exact copies and \
    near-duplicates, workbooks that read the same data, the coverage curve of worksheet shapes, \
    repetition by level, what blocks the most worksheets, and a wave plan with one manifest per \
    wave that `fleet run` accepts (--out/waves/). The workbooks are those of <DIR>/inventory.json, \
    of --inventory, or every .twb and .twbx file under <DIR>. A workbook whose profile in --out \
    was made by this program from the same bytes and clock is not profiled again."
)]
pub struct Args {
    /// The directory of the workbooks (and of their inventory, when it has one).
    dir: PathBuf,
    /// The output directory; reused across runs.
    #[arg(long)]
    out: PathBuf,
    /// The inventory (JSON), when it is not `<DIR>/inventory.json`; its files are relative to <DIR>.
    #[arg(long)]
    inventory: Option<PathBuf>,
    /// At most this many profilers at once (default: the processors, at most 8).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=64))]
    jobs: Option<u16>,
    /// Stop a workbook's profiler after this many seconds: the workbook is a row of the report.
    #[arg(long, default_value_t = 120)]
    timeout: u64,
    /// The clock the plans are made under: an RFC 3339 instant and the Tableau site's time zone
    /// in brackets (`2026-05-01T00:00:00Z[America/Los_Angeles]`); without it, a worksheet that
    /// reads the clock (`TODAY()`, `NOW()`) is blocked.
    #[arg(long)]
    as_of: Option<String>,
    /// At most this many workbooks in a wave.
    #[arg(long, default_value_t = WaveLimits::default().workbooks)]
    wave_workbooks: usize,
    /// At most this many worksheets in a wave (a workbook larger than this is a wave alone).
    #[arg(long, default_value_t = WaveLimits::default().worksheets)]
    wave_worksheets: usize,
    /// Profile every workbook again.
    #[arg(long)]
    force: bool,
    /// Also write near-pairs.json: every pair the index proposes with the near-duplicate
    /// rule's measures, to calibrate it.
    #[arg(long, hide = true)]
    pairs: bool,
    /// Measure at scale: fabricate this many workbooks from the profiles of --from (an earlier
    /// output directory of the same <DIR>) instead of profiling; the counts mean nothing.
    #[arg(long, requires = "from")]
    resample: Option<usize>,
    /// The output directory whose profiles --resample draws from.
    #[arg(long, requires = "resample")]
    from: Option<PathBuf>,
    /// The seed of --resample.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// The lakehouse each wave's manifest names (`[defaults] lakehouse`).
    #[arg(long)]
    lakehouse: Option<String>,
    /// Prefixed to each workbook's manifest id for its staging id (`[defaults] staging_prefix`).
    #[arg(long)]
    staging_prefix: Option<String>,
    /// Prefixed to each model id (`[defaults] model_prefix`).
    #[arg(long)]
    model_prefix: Option<String>,
    /// The directory of the captures, `<manifest id>.json` (`[defaults] captures`), relative to
    /// <DIR> or absolute.
    #[arg(long)]
    captures: Option<PathBuf>,
    /// Give the workbooks of a wave that share data one model id (D6). `fleet run` refuses a
    /// model id shared by several workbooks until it builds one model from their plans' union.
    #[arg(long)]
    share_models: bool,
}

/// Arguments of the hidden `fleet organize-profile`: one workbook, in the child process.
#[derive(Debug, clap::Args)]
pub struct ProfileArgs {
    /// The workbook.
    workbook: PathBuf,
    /// The profile to write.
    #[arg(long)]
    out: PathBuf,
    /// The clock: an RFC 3339 instant and a time zone in brackets.
    #[arg(long)]
    as_of: Option<String>,
}

fn tool() -> ToolIdentity {
    ToolIdentity {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: crate::run::BUILD_COMMIT.to_owned(),
    }
}

/// The child: profiles one workbook and writes its profile.
pub fn profile(args: &ProfileArgs) -> anyhow::Result<()> {
    organize::profile_to(&args.workbook, args.as_of.as_deref(), tool(), &args.out)?;
    Ok(())
}

/// What `fleet organize` prints: the totals and the counts; the rest is in organize.json.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary<'a> {
    totals: &'a organize::Totals,
    coverage: &'a [organize::analyze::Coverage],
    copies: usize,
    near_families: usize,
    near_workbooks: usize,
    data_clusters: usize,
    staging: organize::analyze::Saving,
    models: organize::analyze::Saving,
    waves: usize,
    seconds: &'a std::collections::BTreeMap<String, f64>,
    cache: organize::CacheSize,
    report: String,
}

pub fn run(args: &Args) -> anyhow::Result<()> {
    if let Some(text) = &args.as_of
        && rfm_plan::Clock::parse(text).is_none()
    {
        anyhow::bail!("--as-of `{text}`: {}", crate::migrate::AS_OF_FORMAT);
    }
    let exe = std::env::current_exe().context("cannot find this program")?;
    let tool_key = rfm_run::util::sha256(
        &std::fs::read(&exe).with_context(|| format!("cannot read {}", exe.display()))?,
    );
    let jobs = args.jobs.map_or_else(
        || {
            std::thread::available_parallelism()
                .map_or(1, std::num::NonZero::get)
                .min(8)
        },
        usize::from,
    );
    let options = Options {
        out: args.out.clone(),
        jobs,
        as_of: args.as_of.clone(),
        tool_key,
        tool: tool(),
        force: args.force,
        pairs: args.pairs,
        limits: WaveLimits {
            workbooks: args.wave_workbooks.max(1),
            worksheets: args.wave_worksheets.max(1),
        },
        manifest: organize::ManifestDefaults {
            lakehouse: args.lakehouse.clone(),
            staging_prefix: args.staging_prefix.clone(),
            model_prefix: args.model_prefix.clone(),
            captures: args.captures.clone(),
            share_models: args.share_models,
        },
    };
    options.manifest.check()?;
    let started = Instant::now();
    let mut timings = std::collections::BTreeMap::new();
    let (inventory, root, profiles, reused) = match (&args.resample, &args.from) {
        (Some(n), Some(from)) => {
            let sources = organize::resample::read_profiles(from)?;
            let (inventory, profiles) = organize::resample::resample(&sources, *n, args.seed)?;
            timings.insert("resample".to_owned(), rfm_run::util::seconds(started));
            (inventory, args.dir.clone(), profiles, 0)
        }
        _ => {
            let (inventory, root) = organize::inventory(&args.dir, args.inventory.as_deref())?;
            if inventory.workbooks.is_empty() {
                bail!("{} holds no workbook", args.dir.display());
            }
            let logs = args.out.join("logs");
            std::fs::create_dir_all(&logs)
                .with_context(|| format!("cannot create {}", logs.display()))?;
            let timeout = Duration::from_secs(args.timeout.max(1));
            let profiler = |workbook: &Path, out: &Path| {
                spawn(&exe, workbook, out, args.as_of.as_deref(), &logs, timeout)
            };
            let (profiles, reused) =
                organize::profile_all(&inventory, &root, &options, &profiler, &|line| {
                    eprintln!("{line}")
                })?;
            timings.insert("profiles".to_owned(), rfm_run::util::seconds(started));
            (inventory, root, profiles, reused)
        }
    };
    let report = organize::organize(&inventory, &root, &profiles, reused, &options, timings)?;
    let summary = Summary {
        totals: &report.totals,
        coverage: &report.coverage,
        copies: report.copies.iter().map(|c| c.copies.len()).sum(),
        near_families: report.near.families.len(),
        near_workbooks: report.near.families.iter().map(|f| f.workbooks.len()).sum(),
        data_clusters: report.shared_data.clusters.len(),
        staging: report.shared_data.staging,
        models: report.shared_data.models,
        waves: report.waves.len(),
        seconds: &report.seconds,
        cache: report.cache,
        report: args.out.join("organize.html").display().to_string(),
    };
    crate::print_json(&summary)
}

/// Profiles one workbook in a child process, its output to `logs/<profile>.log`, killed when
/// it outlives `timeout`.
fn spawn(
    exe: &Path,
    workbook: &Path,
    out: &Path,
    as_of: Option<&str>,
    logs: &Path,
    timeout: Duration,
) -> Spawned {
    let failed = |error: String| Spawned {
        exit: None,
        error: Some(error),
    };
    let stem = out.file_stem().map_or_else(
        || "profile".to_owned(),
        |s| s.to_string_lossy().into_owned(),
    );
    let log: PathBuf = logs.join(format!("{stem}.log"));
    let Ok(err) = File::create(&log) else {
        return failed(format!("cannot create {}", log.display()));
    };
    let mut command = Command::new(exe);
    command
        .arg("fleet")
        .arg("organize-profile")
        .arg(workbook)
        .arg("--out")
        .arg(out);
    if let Some(as_of) = as_of {
        command.arg("--as-of").arg(as_of);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(err));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return failed(format!("cannot start {}: {e}", exe.display())),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Spawned {
                    exit: status.code(),
                    error: (!status.success()).then(|| {
                        format!(
                            "the profiler failed ({}): {}",
                            status
                                .code()
                                .map_or_else(|| "no exit code".to_owned(), |c| format!("exit {c}")),
                            last_line(&log)
                        )
                    }),
                };
            }
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return failed(format!(
                    "the profiler did not finish within {} s",
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return failed(format!("cannot wait for the profiler: {e}")),
        }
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
        .unwrap_or_else(|| "no output".to_owned())
}
