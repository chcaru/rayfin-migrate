//! `rayfin-migrate oracle`: capture what the source tool shows.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, bail};
use clap::Subcommand;
use rfm_ir::Severity;
use rfm_ir::oracle::{
    Evidence, EvidenceCapture, FailureReason, ListedSheet, ListedStatus, OracleCapture, Scenario,
    Size, SliderStops,
};
use rfm_validate::oracle::{
    CaptureOptions, CaptureRequest, DEFAULT_READ_DEADLINE, DEFAULT_TIME_LIMIT,
    DEFAULT_WORKBOOK_TIME_LIMIT, EvidenceOptions, EvidenceRequest, OracleError, ScreenshotTarget,
    capture, capture_evidence, capture_workbook, capture_workbook_evidence, parse_scenarios,
    public_workbook_views, recount_mark_colours, stop_all_browsers,
};
use serde::Serialize;

/// Arguments of `oracle`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: OracleCommand,
}

#[derive(Debug, Subcommand)]
enum OracleCommand {
    /// Capture a published Tableau view in a headless browser: every worksheet's data,
    /// Tableau's description of each chart, layout, parameters and timings, per scenario.
    ///
    /// Needs Microsoft Edge, Google Chrome or Chromium (override with RFM_BROWSER) and network
    /// access to the view. Fails (exit 1, nothing written) when any worksheet could not be read,
    /// unless --allow-partial is given.
    Capture(CaptureArgs),
    /// Capture what Tableau renders for a published view, read from the page rather than the
    /// Embedding API: styled titles and text, legends, filter and parameter controls, axes and
    /// headers, mark colours, tooltips (by hovering marks) and a screenshot of each sheet.
    ///
    /// Written beside the data capture as its own document. Screenshots go to a directory named
    /// after --out without its `.json` extension. Fails (exit 1, nothing written) when any
    /// section could not be read, unless --allow-partial is given.
    Evidence(EvidenceArgs),
    /// Count the mark colours of an evidence document again from the marks screenshots stored
    /// beside it, in place, with this version's counting (no browser, no network). Use after
    /// the counting changes, so that older evidence is judged as a new capture would be.
    Recount(RecountArgs),
}

#[derive(Debug, clap::Args)]
struct RecountArgs {
    /// The evidence document (written by `oracle evidence --out`); rewritten in place.
    evidence: PathBuf,
}

/// What `oracle recount` prints on stdout.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecountSummary {
    out: PathBuf,
    zones: usize,
}

#[derive(Debug, clap::Args)]
struct CaptureArgs {
    /// URL of the view, for example https://public.tableau.com/views/<workbook>/<view>.
    view_url: String,
    /// JSON file of scenarios to capture after the default one:
    /// {"scenarios": [{"id": "...", "steps": [...]}]}.
    #[arg(long, value_name = "FILE")]
    scenarios: Option<PathBuf>,
    /// Visit only this published sheet (repeatable). Default: every visible published sheet.
    #[arg(long = "sheet", value_name = "NAME")]
    sheets: Vec<String>,
    /// Do not read the visual specification of worksheets.
    #[arg(long)]
    no_visual_spec: bool,
    /// Do not read each filter's database and relevant domains, which are read by default in
    /// every state and on every sheet visited (two calls per filter); a gate comparing filter
    /// controls then cannot judge them.
    #[arg(long, overrides_with = "domains")]
    no_domains: bool,
    /// Read the filters' domains (the default; kept for scripts that pass it).
    #[arg(long, hide = true, overrides_with = "no_domains")]
    domains: bool,
    /// Read at most N rows per worksheet (debugging; such captures must not be used by gates).
    #[arg(long, value_name = "N")]
    max_rows: Option<u64>,
    /// Write the capture even when some worksheets or scenarios could not be captured.
    #[arg(long)]
    allow_partial: bool,
    /// Force this IANA time zone (for example Asia/Tokyo) on the page and every frame in it,
    /// instead of the machine's. The capture records the zone either way.
    #[arg(long, value_name = "ZONE")]
    timezone: Option<String>,
    /// Load the view as the server has it cached, without asking for a fresh computation
    /// (:refresh=yes, the default): for a server that refuses it, and for testing. The capture
    /// records which it was (provenance.refreshed).
    #[arg(long)]
    no_refresh: bool,
    /// Give up after this many seconds in all (0: no limit): the browser is stopped, nothing is
    /// written, stdout gets {"outcome": "timedOut", ...} and the exit code is 4.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_TIME_LIMIT.as_secs())]
    time_limit: u64,
    /// How long reading one worksheet's data, or the filters and selections of a state, may
    /// take in all, in seconds. A dashboard of many worksheets with domains can need more than
    /// the default; the read then fails as a timeout.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_READ_DEADLINE.as_secs(), value_parser = clap::value_parser!(u64).range(1..))]
    read_deadline: u64,
    /// Capture the whole workbook: this view, then every sheet the workbook lists (hidden
    /// dashboards included) that holds a worksheet no view read yet, each at its own address,
    /// merged into one document. Tableau Public only. --time-limit then applies to each view;
    /// a listed view that fails or runs out of time is recorded as failed (warning ORC0007).
    #[arg(long, conflicts_with = "sheets")]
    whole_workbook: bool,
    /// With --whole-workbook, the limit of all views together, in seconds (0: none); the views
    /// left when it passes are recorded as failed.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_WORKBOOK_TIME_LIMIT.as_secs())]
    workbook_time_limit: u64,
    /// Write the capture to FILE instead of stdout (stdout then gets a summary).
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
struct EvidenceArgs {
    /// URL of the view, for example https://public.tableau.com/views/<workbook>/<view>.
    view_url: String,
    /// JSON file of scenarios to capture after the default one, as for `oracle capture`.
    #[arg(long, value_name = "FILE")]
    scenarios: Option<PathBuf>,
    /// Visit only this published sheet (repeatable). Default: every visible published sheet.
    #[arg(long = "sheet", value_name = "NAME")]
    sheets: Vec<String>,
    /// The most marks to hover per viz zone for tooltips (0: no tooltips). The plan reaches every
    /// marks layer's first, last and first null mark and every pane's first mark before it
    /// spreads the rest; the marks left out are counted in the evidence.
    #[arg(long, value_name = "N", default_value_t = 12)]
    tooltips: u32,
    /// Total cells to hover per viz zone: the cells in line with a `Grand Total` or `Total`
    /// header, whose tooltips the totals gate compares (0: none).
    #[arg(long, value_name = "N", default_value_t = 0)]
    total_cells: u32,
    /// Do not read the colours of the marks canvases.
    #[arg(long)]
    no_mark_colours: bool,
    /// The most stops of a single-value slider over a filter's members to step through for the
    /// label at each, in the default scenario (each stop applies the filter; 0: none). Stepping
    /// stops ahead of --time-limit; the sliders left are recorded as not stepped.
    #[arg(long, value_name = "N", default_value_t = 60)]
    slider_stops: u32,
    /// Step sliders in every scenario, not only in the default one (each scenario's view is
    /// restored after its sliders are stepped).
    #[arg(long)]
    slider_stops_every_scenario: bool,
    /// Take no screenshots.
    #[arg(long)]
    no_screenshots: bool,
    /// Take screenshots in the default scenario only.
    #[arg(long)]
    screenshots_default_only: bool,
    /// Write the evidence even when some sections could not be read.
    #[arg(long)]
    allow_partial: bool,
    /// Size of the embedded view in CSS pixels, as WIDTHxHEIGHT (default 1600x1100; enlarged
    /// when a sheet with a size of its own does not fit; a sheet whose size follows the
    /// viewport takes this one).
    #[arg(long, value_name = "WxH", value_parser = parse_size)]
    viewport: Option<Size>,
    /// Render at this device pixel ratio (robustness experiments; the gates compare captures
    /// made at 1). Screenshots stay in CSS pixels.
    #[arg(long, value_name = "F", default_value_t = 1.0)]
    device_scale_factor: f64,
    /// Force this IANA time zone (for example Asia/Tokyo) on the page and every frame in it,
    /// instead of the machine's. The capture records the zone either way.
    #[arg(long, value_name = "ZONE")]
    timezone: Option<String>,
    /// Load the view as the server has it cached, without asking for a fresh computation
    /// (:refresh=yes, the default): for a server that refuses it, and for testing. The capture
    /// records which it was (provenance.refreshed).
    #[arg(long)]
    no_refresh: bool,
    /// Give up after this many seconds in all (0: no limit): the browser is stopped, nothing is
    /// written, stdout gets {"outcome": "timedOut", ...} and the exit code is 4.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_TIME_LIMIT.as_secs())]
    time_limit: u64,
    /// How long reading one worksheet's data, or the filters and selections of a state, may
    /// take in all, in seconds, as for `oracle capture`.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_READ_DEADLINE.as_secs(), value_parser = clap::value_parser!(u64).range(1..))]
    read_deadline: u64,
    /// Capture the whole workbook: this view, then every sheet the workbook lists (hidden
    /// dashboards included) that holds a worksheet no view read yet, each at its own address,
    /// merged into one document. Tableau Public only. --time-limit then applies to each view;
    /// a listed view that fails or runs out of time is recorded as failed (warning ORC0007).
    #[arg(long, conflicts_with = "sheets")]
    whole_workbook: bool,
    /// With --whole-workbook, the limit of all views together, in seconds (0: none); the views
    /// left when it passes are recorded as failed.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_WORKBOOK_TIME_LIMIT.as_secs())]
    workbook_time_limit: u64,
    /// Write the evidence to FILE (stdout then gets a summary). Required for screenshots.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
}

/// What `oracle evidence --out` prints on stdout.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EvidenceSummary {
    out: PathBuf,
    scenarios: usize,
    sheets: usize,
    screenshots: usize,
    tooltips: usize,
    /// Hovers made for tooltips, marks left unhovered (of them, covered by a later layer's mark),
    /// zones whose tooltips are off, and tooltips that embed a viz.
    hovers: usize,
    not_hovered: u64,
    covered: u64,
    tooltips_off: usize,
    viz_in_tooltip: usize,
    failures: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    sliders: Option<SliderSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workbook: Option<WorkbookSummary>,
}

/// The sliders a capture stepped through their stops, those it did not (of them, for the time
/// limit), and the time stepping took, restoring the view included.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SliderSummary {
    stepped: usize,
    not_stepped: usize,
    time_limit: usize,
    seconds: f64,
}

impl SliderSummary {
    /// `None` when the capture stepped no slider and tried none.
    fn of(evidence: &EvidenceCapture) -> Option<Self> {
        let sheets = || evidence.scenarios.iter().flat_map(|s| &s.sheets);
        let stops: Vec<&Evidence<SliderStops>> = sheets()
            .filter_map(|sheet| sheet.controls.as_ref()?.captured())
            .flatten()
            .filter_map(|control| control.stops.as_ref())
            .collect();
        if stops.is_empty() {
            return None;
        }
        let failed = || stops.iter().filter_map(|stops| stops.failure());
        let ms: u64 = sheets().map(|sheet| sheet.timings.slider_stops_ms).sum();
        #[allow(
            clippy::cast_precision_loss,
            reason = "a capture's milliseconds are far below 2^52"
        )]
        let seconds = (ms as f64 / 100.0).round() / 10.0;
        Some(Self {
            stepped: stops.len() - failed().count(),
            not_stepped: failed().count(),
            time_limit: failed()
                .filter(|failure| failure.reason == FailureReason::Timeout)
                .count(),
            seconds,
        })
    }

    fn line(&self) -> String {
        let mut line = format!(
            "stepped {} slider(s) through their stops in {} s",
            self.stepped, self.seconds
        );
        if self.not_stepped > 0 {
            let why = if self.time_limit > 0 {
                format!(" ({} for the time limit)", self.time_limit)
            } else {
                String::new()
            };
            line = format!("{line}; {} not stepped{why}", self.not_stepped);
        }
        line
    }
}

/// How a whole-workbook capture treated the sheets the workbook lists, by status.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkbookSummary {
    listed: usize,
    published: usize,
    reached: usize,
    captured: usize,
    nothing_new: usize,
    failed: usize,
}

impl WorkbookSummary {
    fn of(listed: &[ListedSheet]) -> Option<Self> {
        let count = |status| listed.iter().filter(|l| l.status == status).count();
        (!listed.is_empty()).then(|| Self {
            listed: listed.len(),
            published: count(ListedStatus::Published),
            reached: count(ListedStatus::Reached),
            captured: count(ListedStatus::Captured),
            nothing_new: count(ListedStatus::NothingNew),
            failed: count(ListedStatus::Failed),
        })
    }
}

/// What `oracle capture --out` prints on stdout.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    out: PathBuf,
    scenarios: usize,
    sheets: usize,
    worksheets: usize,
    rows: u64,
    failures: usize,
    visual_spec_failures: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    workbook: Option<WorkbookSummary>,
}

/// What `oracle capture` and `oracle evidence` print on stdout when they ran out of time: a
/// batch stops this view only and goes on with the next.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TimedOut<'a> {
    outcome: &'static str,
    view_url: &'a str,
    limit_seconds: u64,
    last_step: &'a str,
}

/// The exit code of `oracle capture` and `oracle evidence` when they ran out of time.
pub const TIMED_OUT_EXIT: u8 = 4;

/// Runs `oracle`.
pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    match &args.command {
        OracleCommand::Capture(args) => {
            stop_browsers_on_cancel();
            run_capture(args)
        }
        OracleCommand::Evidence(args) => {
            stop_browsers_on_cancel();
            run_evidence(args)
        }
        OracleCommand::Recount(args) => run_recount(args).map(|()| ExitCode::SUCCESS),
    }
}

/// On Ctrl+C or a termination signal, stops the browser's process tree and removes its profile
/// before the process ends (exit code 130), since the browser's own cleanup does not run then.
fn stop_browsers_on_cancel() {
    // Fails only when a handler is already set, which then stays in charge.
    let _ = ctrlc::set_handler(|| {
        stop_all_browsers();
        eprintln!("cancelled: the browser was stopped");
        std::process::exit(130);
    });
}

const fn time_limit(seconds: u64) -> Option<Duration> {
    if seconds == 0 {
        None
    } else {
        Some(Duration::from_secs(seconds))
    }
}

/// Reports a time-out as its own outcome; any other error as a failed command.
fn timed_out(view_url: &str, error: OracleError, what: &str) -> anyhow::Result<ExitCode> {
    match error {
        OracleError::TimedOut { limit, during } => {
            eprintln!(
                "error: the {what} did not finish within {} s (last step: {during}); the browser \
                 was stopped and nothing was written",
                limit.as_secs()
            );
            crate::print_json(&TimedOut {
                outcome: "timedOut",
                view_url,
                limit_seconds: limit.as_secs(),
                last_step: &during,
            })?;
            Ok(ExitCode::from(TIMED_OUT_EXIT))
        }
        error => Err(anyhow::Error::new(error).context(format!("{what} failed"))),
    }
}

fn run_recount(args: &RecountArgs) -> anyhow::Result<()> {
    let path = &args.evidence;
    let bytes = std::fs::read(path).with_context(|| format!("cannot read `{}`", path.display()))?;
    let mut evidence: EvidenceCapture = serde_json::from_slice(&bytes)
        .with_context(|| format!("`{}` is not an evidence document", path.display()))?;
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let zones = recount_mark_colours(&mut evidence, dir).context("recount failed")?;
    let mut json = serde_json::to_vec_pretty(&evidence).context("cannot serialize")?;
    json.push(b'\n');
    std::fs::write(path, json).with_context(|| format!("cannot write `{}`", path.display()))?;
    crate::print_json(&RecountSummary {
        out: path.clone(),
        zones,
    })
}

fn read_scenarios(path: Option<&PathBuf>) -> anyhow::Result<Vec<Scenario>> {
    Ok(match path {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read `{}`", path.display()))?;
            parse_scenarios(&text).with_context(|| format!("in `{}`", path.display()))?
        }
        None => Vec::new(),
    })
}

impl CaptureArgs {
    /// Whether the capture reads the filters' domains: by default, the last of `--domains` and
    /// `--no-domains` deciding.
    const fn reads_domains(&self) -> bool {
        self.domains || !self.no_domains
    }
}

fn run_capture(args: &CaptureArgs) -> anyhow::Result<ExitCode> {
    let scenarios = read_scenarios(args.scenarios.as_ref())?;
    let request = CaptureRequest {
        view_url: args.view_url.clone(),
        scenarios,
        options: CaptureOptions {
            sheets: args.sheets.clone(),
            visual_spec: !args.no_visual_spec,
            domains: args.reads_domains(),
            max_rows: args.max_rows,
            time_zone: args.timezone.clone(),
            refresh: !args.no_refresh,
            time_limit: time_limit(args.time_limit),
            read_deadline: Duration::from_secs(args.read_deadline),
            progress: Some(Arc::new(|line: &str| eprintln!("{line}"))),
            ..CaptureOptions::default()
        },
    };
    let capture = if args.whole_workbook {
        let views = public_workbook_views(&args.view_url).context("whole-workbook capture")?;
        eprintln!("the workbook lists {} sheet(s)", views.len());
        capture_workbook(&request, &views, time_limit(args.workbook_time_limit))
    } else {
        capture(&request)
    };
    let capture = match capture {
        Ok(capture) => capture,
        Err(error) => return timed_out(&args.view_url, error, "capture"),
    };

    for diagnostic in capture.diagnostics.iter() {
        let label = match diagnostic.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "note",
        };
        eprintln!("{label}: {} {}", diagnostic.code, diagnostic.message);
    }
    for failure in capture.visual_spec_failures() {
        eprintln!("warning: no visual specification for {failure}");
    }
    let failures = capture.failures();
    for failure in &failures {
        eprintln!(
            "{}: {failure}",
            if args.allow_partial {
                "warning"
            } else {
                "error"
            }
        );
    }
    if !failures.is_empty() && !args.allow_partial {
        bail!(
            "the capture is partial ({} failure(s)); nothing was written (pass --allow-partial \
             to write it anyway)",
            failures.len()
        );
    }

    match &args.out {
        None => crate::print_json(&capture)?,
        Some(path) => {
            let mut json = serde_json::to_vec_pretty(&capture).context("cannot serialize")?;
            json.push(b'\n');
            std::fs::write(path, json)
                .with_context(|| format!("cannot write `{}`", path.display()))?;
            crate::print_json(&summary(path.clone(), &capture))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn summary(out: PathBuf, capture: &OracleCapture) -> Summary {
    let sheets = capture
        .scenarios
        .iter()
        .flat_map(|scenario| &scenario.sheets);
    let worksheets = sheets.clone().flat_map(|sheet| &sheet.worksheets);
    Summary {
        out,
        scenarios: capture.scenarios.len(),
        sheets: sheets.count(),
        worksheets: worksheets.clone().count(),
        rows: worksheets
            .filter_map(|worksheet| worksheet.data.captured())
            .map(|data| data.rows.len() as u64)
            .sum(),
        failures: capture.failures().len(),
        visual_spec_failures: capture.visual_spec_failures().len(),
        workbook: WorkbookSummary::of(&capture.source.workbook_sheets),
    }
}

/// The screenshot directory for an evidence file: its path without the .json extension, or
/// with `.files` appended when it has another extension.
fn screenshot_dir(out: &std::path::Path) -> PathBuf {
    let name = out
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let dir = name
        .strip_suffix(".json")
        .map_or_else(|| format!("{name}.files"), str::to_owned);
    out.with_file_name(dir)
}

fn parse_size(text: &str) -> Result<Size, String> {
    let parsed = text
        .split_once(['x', 'X'])
        .and_then(|(w, h)| Some((w.trim().parse::<i64>().ok()?, h.trim().parse::<i64>().ok()?)));
    match parsed {
        Some((width, height)) if width > 0 && height > 0 => Ok(Size { width, height }),
        _ => Err(format!("expected WIDTHxHEIGHT in pixels, got `{text}`")),
    }
}

fn run_evidence(args: &EvidenceArgs) -> anyhow::Result<ExitCode> {
    if !(args.device_scale_factor.is_finite() && args.device_scale_factor > 0.0) {
        bail!("--device-scale-factor must be a positive number");
    }
    let scenarios = read_scenarios(args.scenarios.as_ref())?;
    let screenshots = match (&args.out, args.no_screenshots) {
        (Some(out), false) => {
            let dir = screenshot_dir(out);
            let prefix = dir
                .file_name()
                .map_or_else(String::new, |name| format!("{}/", name.to_string_lossy()));
            Some(ScreenshotTarget {
                dir,
                reference_prefix: prefix,
            })
        }
        _ => None,
    };
    let request = EvidenceRequest {
        view_url: args.view_url.clone(),
        scenarios,
        options: CaptureOptions {
            sheets: args.sheets.clone(),
            progress: Some(Arc::new(|line: &str| eprintln!("{line}"))),
            viewport: args.viewport.unwrap_or(CaptureOptions::default().viewport),
            device_scale_factor: args.device_scale_factor,
            time_zone: args.timezone.clone(),
            refresh: !args.no_refresh,
            time_limit: time_limit(args.time_limit),
            read_deadline: Duration::from_secs(args.read_deadline),
            ..CaptureOptions::default()
        },
        evidence: EvidenceOptions {
            tooltips_per_zone: args.tooltips,
            total_cells_per_zone: args.total_cells,
            mark_colours: !args.no_mark_colours,
            slider_stops: args.slider_stops,
            slider_stops_every_scenario: args.slider_stops_every_scenario,
            screenshots: screenshots.clone(),
            screenshot_every_scenario: !args.screenshots_default_only,
            ..EvidenceOptions::default()
        },
    };
    let evidence = if args.whole_workbook {
        let views = public_workbook_views(&args.view_url).context("whole-workbook capture")?;
        eprintln!("the workbook lists {} sheet(s)", views.len());
        capture_workbook_evidence(&request, &views, time_limit(args.workbook_time_limit))
    } else {
        capture_evidence(&request)
    };
    let evidence = match evidence {
        Ok(evidence) => evidence,
        Err(error) => {
            // Screenshots taken before the limit belong to no evidence document.
            if let Some(target) = &screenshots
                && matches!(error, OracleError::TimedOut { .. })
            {
                let _ = std::fs::remove_dir_all(&target.dir);
            }
            return timed_out(&args.view_url, error, "evidence capture");
        }
    };
    for diagnostic in evidence.diagnostics.iter() {
        let label = if diagnostic.severity == Severity::Warning {
            "warning"
        } else {
            "note"
        };
        eprintln!("{label}: {} {}", diagnostic.code, diagnostic.message);
    }
    let failures = evidence.failures();
    for failure in &failures {
        let label = if args.allow_partial {
            "warning"
        } else {
            "error"
        };
        eprintln!("{label}: {failure}");
    }
    if !failures.is_empty() && !args.allow_partial {
        if let Some(target) = &screenshots {
            let _ = std::fs::remove_dir_all(&target.dir);
        }
        bail!(
            "the evidence is partial ({} failure(s)); nothing was written (pass --allow-partial \
             to write it anyway)",
            failures.len()
        );
    }
    if let Some(sliders) = SliderSummary::of(&evidence) {
        eprintln!("{}", sliders.line());
    }
    match &args.out {
        None => crate::print_json(&evidence)?,
        Some(path) => {
            let mut json = serde_json::to_vec_pretty(&evidence).context("cannot serialize")?;
            json.push(b'\n');
            std::fs::write(path, json)
                .with_context(|| format!("cannot write `{}`", path.display()))?;
            crate::print_json(&evidence_summary(path.clone(), &evidence))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn evidence_summary(out: PathBuf, evidence: &EvidenceCapture) -> EvidenceSummary {
    let sheets = || {
        evidence
            .scenarios
            .iter()
            .flat_map(|scenario| &scenario.sheets)
    };
    let zones = || {
        sheets()
            .filter_map(|sheet| sheet.tooltips.as_ref()?.captured())
            .flatten()
    };
    EvidenceSummary {
        out,
        scenarios: evidence.scenarios.len(),
        sheets: sheets().count(),
        screenshots: sheets()
            .filter(|sheet| matches!(&sheet.screenshot, Some(shot) if shot.captured().is_some()))
            .count(),
        tooltips: sheets()
            .filter_map(|sheet| sheet.tooltips.as_ref()?.captured())
            .flatten()
            .map(|zone| zone.samples.len())
            .sum(),
        hovers: zones().map(|zone| zone.hovers.len()).sum(),
        not_hovered: zones()
            .filter_map(|zone| zone.plan.as_ref())
            .map(|plan| u64::from(plan.not_hovered))
            .sum(),
        covered: zones()
            .filter_map(|zone| zone.plan.as_ref())
            .map(|plan| u64::from(plan.covered))
            .sum(),
        tooltips_off: zones()
            .filter(|zone| zone.tooltips_off() == Some(true))
            .count(),
        viz_in_tooltip: zones()
            .flat_map(|zone| &zone.samples)
            .filter(|sample| sample.viz.is_some())
            .count(),
        failures: evidence.failures().len(),
        sliders: SliderSummary::of(evidence),
        workbook: WorkbookSummary::of(&evidence.workbook_sheets),
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[test]
    fn a_capture_reads_domains_unless_told_not_to() {
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            capture: CaptureArgs,
        }
        let reads = |flags: &[&str]| {
            let args = ["capture", "https://example.org/views/a/b"]
                .iter()
                .chain(flags);
            Cli::try_parse_from(args)
                .expect("parses")
                .capture
                .reads_domains()
        };
        assert!(reads(&[]));
        assert!(reads(&["--domains"]));
        assert!(!reads(&["--no-domains"]));
        assert!(reads(&["--no-domains", "--domains"]));
        assert!(!reads(&["--domains", "--no-domains"]));
    }

    #[test]
    fn captures_ask_for_a_fresh_view_unless_told_not_to() {
        #[derive(Parser)]
        enum Cli {
            Capture(CaptureArgs),
            Evidence(EvidenceArgs),
        }
        let refresh = |command: &str, flags: &[&str]| {
            let head = [command, "https://example.org/views/a/b"];
            let args = head.iter().chain(flags);
            match Cli::try_parse_from(["oracle"].iter().chain(args)).expect("parses") {
                Cli::Capture(args) => !args.no_refresh,
                Cli::Evidence(args) => !args.no_refresh,
            }
        };
        for command in ["capture", "evidence"] {
            assert!(refresh(command, &[]), "{command}");
            assert!(!refresh(command, &["--no-refresh"]), "{command}");
        }
    }

    #[test]
    fn screenshots_go_beside_the_evidence_file() {
        assert_eq!(
            screenshot_dir(std::path::Path::new("out/view.evidence.json")),
            PathBuf::from("out/view.evidence")
        );
        assert_eq!(
            screenshot_dir(std::path::Path::new("out/view.txt")),
            PathBuf::from("out/view.txt.files")
        );
    }
}
