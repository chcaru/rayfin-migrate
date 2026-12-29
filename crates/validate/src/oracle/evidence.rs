//! The evidence capture: what Tableau rendered, read from the page.
//!
//! The data capture ([`super::capture`]) reads what Tableau's Embedding API reports. This flow
//! loads the same host page in the same way, applies the same scenarios with the same reset,
//! and for every sheet (and story point) reads Tableau's own rendering from inside the view's
//! frame with `oracle/assets/evidence.js`: styled text, legends, controls, axes and headers, the
//! colours of the marks canvases, tooltips found by hovering marks, and a screenshot. See
//! [`rfm_ir::oracle::EvidenceCapture`] for the format and `docs/spikes/oracle-evidence.md` for
//! what each section is worth.
//!
//! The view's frame is a separate (out-of-process) target. The harness reaches it by turning on
//! DevTools auto-attach on the tab, which attaches every frame of the page and reports a session
//! for each; mouse events are dispatched to the tab and reach the frame as trusted input.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use rfm_ir::oracle::{
    ColourCoverage, ColourSource, Control, ControlKind, ControlList, ControlMember, ControlMode,
    CoverageStatus, CustomShape, DataCapture, DonutHole, Evidence, EvidenceCapture,
    EvidenceTimings, Failure, FailureReason, HoverMethod, HoverOutcome, HoverPlan, HoverReason,
    HoverStop, HoveredMark, Legend, MapExtent, MapMark, MapMarks, MapMarksSource, MapProjection,
    MapView, MarkColours, MarkValue, NativeValue, ORACLE_SCHEMA_VERSION, Point, Provenance,
    PublishedSheet, Rect, Scenario, ScenarioEvidence, Screenshot, SheetEvidence,
    SheetEvidenceTimings, SheetSize, SheetType, Size, SliderStops, SpecField, StoryPointRef,
    TextBlock, TooltipHover, TooltipSample, TooltipViz, ViewportFit, VizAxes, Zone, ZoneLabels,
    ZoneOrder, ZoneShapes, ZoneTooltips,
};
use rfm_ir::{Diagnostics, oracle::EffectiveState};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::browser::Browser;
use super::cdp::CdpError;
use super::host::{HostServer, embedding_api_url, host_page, loads_fresh};
use super::hover::{self, PlanMark};
use super::labels;
use super::limit::{LastStep, within_limit};
use super::order;
use super::payload::{self, Findings, Outcome, WireLayout};
use super::projection;
use super::scenario::normalize;
use super::session::{Session, Tab, browser_line, millis, rfc3339, timeout_ms};
use super::{CaptureOptions, HARNESS_VERSION, OracleError};
use crate::gates::evidence::Rgb;
use crate::gates::evidence::colour::histogram;
use crate::gates::evidence::similarity::Image;

/// The frame-side reader, evaluated in the view's frame.
pub(super) const EVIDENCE_JS: &str = include_str!("assets/evidence.js");

/// How long to wait for the view's frame to be reported after turning on auto-attach.
const ATTACH_TIMEOUT: Duration = Duration::from_secs(10);

/// How often to look for a tooltip after moving the mouse.
const TOOLTIP_POLL: Duration = Duration::from_millis(100);
/// How long a tooltip's viz (Viz in Tooltip) may take to arrive once the tooltip shows: Tableau
/// renders it on the server, in about half a second on Tableau Public.
const VIZ_WAIT: Duration = Duration::from_secs(5);

/// How long a sheet may take to finish rendering after it is activated.
const RENDER_TIMEOUT: Duration = Duration::from_secs(20);

/// A worksheet's visual specification as the aim uses it (`layer_cards`): its marks cards, each
/// `(primitive type, names of the fields encoded on it)`; whether its columns hold an axis of
/// bins; the field on the size of its marks; whether it is a map; and why it could not be read,
/// if it could not.
#[derive(Debug, Default)]
struct LayerCards {
    cards: Vec<(String, Vec<String>)>,
    binned: bool,
    size_field: Option<String>,
    geographic: bool,
    /// The last field on the rows and the last on the columns: a map's latitude and longitude.
    map_axes: Option<(SpecField, SpecField)>,
    failure: Option<Failure>,
}

/// A screenshot is kept once two consecutive ones, this far apart, are identical (map tiles and
/// images load after Tableau reports the sheet rendered).
const SCREENSHOT_INTERVAL: Duration = Duration::from_millis(750);

/// How many screenshots to take at most while waiting for two identical ones.
const SCREENSHOT_ATTEMPTS: usize = 8;

/// Hovers in a zone that land on marks without a tooltip, or in a row on no mark, before the
/// zone is given up when none showed a tooltip.
const EARLY_STOP: u32 = 3;

/// The most marks of a zone whose values are read (by selecting them) to plan the hovers.
const IDENTIFY_LIMIT: usize = 5000;

/// The farthest, in CSS pixels, a map's projection fitted to its marks may draw one of them
/// from where Tableau draws it before the fit is not trusted.
const MAP_RESIDUAL_PX: f64 = 3.0;

/// Readings of a sheet after a restore, a settle apart, before it is called unrestored.
const RESTORE_READS: usize = 3;

/// The time a sheet's hover plan may spend restoring the view after reading values moved it,
/// and then reading values zone by zone; the zones left are planned without values.
const RESTORE_BUDGET: Duration = Duration::from_secs(180);

/// What changed the view, in a failed restore's message, when reading the marks' values did.
const MARK_VALUES: &str = "reading the marks' values";

/// How long a slider may take to settle on a stop after a key press.
const SLIDER_STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// How often a slider is read while it settles on a stop.
const SLIDER_POLL: Duration = Duration::from_millis(250);

/// The least of a capture's time limit that slider stepping leaves to the rest of the capture
/// (restoring the view, the sheets still to read, writing); it leaves a quarter when that is more.
const STEPPING_RESERVE: Duration = Duration::from_secs(4 * 60);

/// The message of a slider whose stops were not read because the time limit was near.
const NOT_STEPPED_TIME_LIMIT: &str = "not stepped: time limit";

/// How long into a capture with this time limit sliders may be stepped: a slider is not started,
/// and one being stepped is returned to its stop, once it has passed. Stepping is the one part
/// of a capture that can be left out whole, so it gives way before the limit stops the browser
/// and the capture with it.
fn stepping_window(limit: Duration) -> Duration {
    limit.saturating_sub((limit / 4).max(STEPPING_RESERVE))
}

/// Unwraps a result whose error is a recorded failure, or returns that failure as the
/// function's recorded failure (`Ok(Err(failure))`).
macro_rules! attempt {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(failure) => return Ok(Err(failure)),
        }
    };
}

/// What evidence to capture.
#[derive(Debug, Clone)]
pub struct EvidenceRequest {
    /// The view's URL.
    pub view_url: String,
    /// The scenarios, as for a data capture. The default scenario is always first.
    pub scenarios: Vec<Scenario>,
    /// Browser, viewport, sheets, timeouts and progress, as for a data capture
    /// (`visual_spec`, `max_rows` and `page_rows` do not apply).
    pub options: CaptureOptions,
    /// What to read beyond the DOM.
    pub evidence: EvidenceOptions,
}

impl EvidenceRequest {
    /// A request for the default scenario with default options.
    #[must_use]
    pub fn new(view_url: impl Into<String>) -> Self {
        Self {
            view_url: view_url.into(),
            scenarios: Vec::new(),
            options: CaptureOptions::default(),
            evidence: EvidenceOptions::default(),
        }
    }
}

/// What to read beyond the DOM.
#[derive(Debug, Clone)]
pub struct EvidenceOptions {
    /// The most marks to hover per viz zone for tooltips (the hover plan's cap); 0 reads no
    /// tooltips.
    pub tooltips_per_zone: u32,
    /// Total cells to hover per viz zone (the cells in line with a `Grand Total` or `Total`
    /// header, which the largest marks rarely include); 0 reads none.
    pub total_cells_per_zone: u32,
    /// How long to wait for a tooltip after the mouse comes to rest on a mark.
    pub tooltip_wait: Duration,
    /// Whether to read the colours of the marks canvases.
    pub mark_colours: bool,
    /// Where to write screenshots; none are taken when absent.
    pub screenshots: Option<ScreenshotTarget>,
    /// Whether to take screenshots in every scenario, or only in the default scenario.
    pub screenshot_every_scenario: bool,
    /// Whether to enlarge the viewport, by reloading the view, when a visited sheet has a fixed
    /// size larger than it, so that screenshots show the sheet whole at its native size. A sheet
    /// whose size follows the viewport is never refitted: it is read once at the viewport, and
    /// its `fit` says so. At most [`MAX_REFITS`] reloads in any case.
    pub fit_viewport: bool,
    /// The most stops of a single-value slider over a categorical filter's members to step
    /// through for their labels ([`Control::stops`]), in the default scenario; a slider with
    /// more is not stepped. Each stop applies the filter. 0 steps none.
    pub slider_stops: u32,
    /// Whether to step sliders in every scenario, or only in the default scenario.
    pub slider_stops_every_scenario: bool,
}

impl Default for EvidenceOptions {
    fn default() -> Self {
        Self {
            tooltips_per_zone: 12,
            total_cells_per_zone: 0,
            tooltip_wait: Duration::from_millis(1500),
            mark_colours: true,
            screenshots: None,
            screenshot_every_scenario: true,
            fit_viewport: true,
            slider_stops: 60,
            slider_stops_every_scenario: false,
        }
    }
}

/// The most reloads to fit a view's sheets. One is the rule; a later sheet larger than the first
/// can take more. A guard: the case that reloaded without end (a public dashboard of at least
/// 420 x 560 whose floating zone past its edge moved out 13% with each reload, 30 reloads past
/// 60,000 pixels) follows the viewport and is no longer refitted at all.
pub const MAX_REFITS: usize = 3;

/// Where screenshots go.
#[derive(Debug, Clone)]
pub struct ScreenshotTarget {
    /// The directory the PNG files are written to; created when missing.
    pub dir: PathBuf,
    /// The prefix recorded before each file name in [`Screenshot::file`], so that the path is
    /// relative to the evidence document (for example `view.evidence/`).
    pub reference_prefix: String,
}

/// Captures a view's rendered evidence in a new headless browser, which is closed (and its
/// profile deleted) before returning.
///
/// # Errors
///
/// As [`super::capture`]; screenshots that cannot be written are an [`OracleError::Io`].
pub fn capture_evidence(request: &EvidenceRequest) -> Result<EvidenceCapture, OracleError> {
    let started = Instant::now();
    embedding_api_url(&request.view_url)?;
    normalize(&request.scenarios)?;
    let last_step = LastStep::default();
    let request = EvidenceRequest {
        options: last_step.wrap(&request.options),
        ..request.clone()
    };
    if let Some(progress) = &request.options.progress {
        progress("launching the browser");
    }
    let mut launch = request.options.launch.clone();
    let ratio = request.options.device_scale_factor;
    if (ratio - 1.0).abs() > f64::EPSILON {
        // Emulation sets the ratio of the host page only: the view is a cross-origin frame,
        // rendered by another process, that keeps the screen's. The flag applies to every frame.
        launch
            .extra_args
            .push(format!("--force-device-scale-factor={ratio}"));
    }
    let browser = Browser::launch(&launch)?;
    if let Some(progress) = &request.options.progress {
        progress(&browser_line(&browser));
    }
    within_limit(
        request.options.time_limit,
        started,
        &last_step,
        || browser.terminate(),
        || capture_evidence_in(&browser, &request),
    )
}

/// Captures a view's rendered evidence in a new tab of a running browser.
///
/// # Errors
///
/// As [`capture_evidence`], except for starting the browser.
pub fn capture_evidence_in(
    browser: &Browser,
    request: &EvidenceRequest,
) -> Result<EvidenceCapture, OracleError> {
    let started = Instant::now();
    let mut options = request.options.clone();
    let mut evidence = request.evidence.clone();
    let mut refits = 0;
    loop {
        match capture_at(browser, request, &evidence, &options, started)? {
            Attempt::Done(capture) => return Ok(*capture),
            Attempt::Refit(size) if refits == MAX_REFITS => {
                if let Some(progress) = &options.progress {
                    progress(&format!(
                        "a sheet still needs {} x {} after {MAX_REFITS} reloads: its size follows \
                         the viewport; capturing at {} x {}",
                        size.width, size.height, options.viewport.width, options.viewport.height
                    ));
                }
                evidence.fit_viewport = false;
            }
            Attempt::Refit(size) => {
                refits += 1;
                if let Some(progress) = &options.progress {
                    progress(&format!(
                        "reloading at {} x {} so that every sheet fits",
                        size.width, size.height
                    ));
                }
                options.viewport = size;
            }
        }
    }
}

/// The outcome of one attempt at a capture.
enum Attempt {
    Done(Box<EvidenceCapture>),
    /// The view must be reloaded in a larger viewport.
    Refit(Size),
}

/// Whether a sheet with these size settings takes its size from the viewport rather than having
/// one of its own: automatic, at most a size, or at least (or a range from) a size the viewport
/// meets. Behaviours are the Embedding API's `SheetSizeBehavior` names.
fn follows_viewport(size: &SheetSize, viewport: Size) -> bool {
    let met = |min: Option<Size>| {
        min.is_none_or(|min| min.width <= viewport.width && min.height <= viewport.height)
    };
    match size.behavior.as_str() {
        "automatic" | "atmost" => true,
        "atleast" | "range" => met(size.min_size),
        _ => false,
    }
}

/// The viewport that shows a sheet with these bounds whole, when it is larger than `viewport`.
/// (The Embedding API reports a sheet's size only once the sheet is active, so the need is
/// discovered while visiting.)
fn fitted_viewport(viewport: Size, bounds: Rect) -> Option<Size> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "sheet sizes are small positive numbers of pixels"
    )]
    let needed = |extent: f64| (extent - 0.5).ceil().max(0.0) as i64;
    let fitted = Size {
        width: viewport.width.max(needed(bounds.x + bounds.width)),
        height: viewport.height.max(needed(bounds.y + bounds.height)),
    };
    (fitted != viewport).then_some(fitted)
}

fn capture_at(
    browser: &Browser,
    request: &EvidenceRequest,
    evidence: &EvidenceOptions,
    options: &CaptureOptions,
    started: Instant,
) -> Result<Attempt, OracleError> {
    // The view's clock is read when it loads: the attempt that is kept is the one that counts.
    let started_at = SystemTime::now();
    let scenarios = normalize(&request.scenarios)?;
    let api = embedding_api_url(&request.view_url)?;
    if let Some(target) = &evidence.screenshots {
        std::fs::create_dir_all(&target.dir).map_err(|source| OracleError::Io {
            path: target.dir.clone(),
            source,
        })?;
    }
    let server = HostServer::start(host_page(
        &request.view_url,
        options.viewport,
        options.refresh,
    )?)?;
    let tab = Tab::open(browser.cdp(), options)?;
    let mut run = Run {
        browser,
        session: Session {
            tab,
            options,
            page_url: server.url(),
            diagnostics: Diagnostics::new(),
            findings: Findings::default(),
        },
        evidence,
        fonts: BTreeSet::new(),
        fonts_read: false,
        refit: None,
        geographic: RefCell::new(HashMap::new()),
        shapes_loaded: None,
        stepping_until: options
            .time_limit
            .map(|limit| started + stepping_window(limit)),
    };
    run.session
        .progress(&format!("loading {}", request.view_url));
    let (first_interactive_ms, load_attempts) = run.session.load()?;
    let description = run.session.describe()?;
    let targets = run.session.targets(&description.published)?;
    // Tableau has sent no custom shape images yet only if the first sheet read is the one the
    // view opened on: another would have come with its own.
    if targets
        .first()
        .is_some_and(|first| first.name == description.initial_sheet)
    {
        run.shapes_loaded = Some(0);
    }

    // The initial state is what later scenarios are reset to; with the default scenario alone
    // it is not needed, and on a large dashboard it can take as long as its read deadline.
    let baseline = if scenarios.len() > 1 {
        match run.session.read_state()? {
            Ok(state) => Some(state),
            Err(failure) => {
                return Err(OracleError::Tableau {
                    action: "reading the initial state".into(),
                    failure,
                });
            }
        }
    } else {
        None
    };
    let mut out = Vec::with_capacity(scenarios.len());
    for (index, scenario) in scenarios.iter().enumerate() {
        run.session.progress(&format!("scenario `{}`", scenario.id));
        out.push(run.scenario(index, scenario, baseline.as_ref(), &targets)?);
        if let Some(size) = run.refit {
            return Ok(Attempt::Refit(size));
        }
    }
    let clock = run.session.tab.clock()?;
    let fonts = if run.fonts_read {
        Evidence::Captured(run.fonts.iter().cloned().collect())
    } else {
        Evidence::Failed(Failure::new(
            FailureReason::InvalidResult,
            "no sheet reported its fonts",
        ))
    };
    Ok(Attempt::Done(Box::new(EvidenceCapture {
        schema_version: ORACLE_SCHEMA_VERSION,
        view_url: request.view_url.clone(),
        provenance: Provenance {
            captured_at: rfc3339(started_at),
            browser: browser.info().clone(),
            harness_version: HARNESS_VERSION.to_owned(),
            embedding_api: api,
            clock: Some(clock),
            refreshed: Some(loads_fresh(&request.view_url, options.refresh)),
            views: Vec::new(),
        },
        viewport: options.viewport,
        device_scale_factor: ((options.device_scale_factor - 1.0).abs() > f64::EPSILON)
            .then_some(options.device_scale_factor),
        fonts,
        scenarios: out,
        timings: EvidenceTimings {
            first_interactive_ms,
            load_attempts,
            total_ms: millis(started.elapsed()),
        },
        diagnostics: run.session.diagnostics,
        workbook_sheets: Vec::new(),
    })))
}

struct Run<'a> {
    browser: &'a Browser,
    session: Session<'a>,
    evidence: &'a EvidenceOptions,
    fonts: BTreeSet<String>,
    fonts_read: bool,
    /// A sheet did not fit the viewport: the capture must start again in this one.
    refit: Option<Size>,
    /// Whether each worksheet asked so far is a map ([`Run::complete_maps`]).
    geographic: RefCell<HashMap<String, bool>>,
    /// How many custom shape images Tableau had loaded in this session before the sheet on
    /// screen was shown, when known ([`shapes_source`]).
    shapes_loaded: Option<usize>,
    /// When slider stepping gives way to the time limit ([`stepping_window`]).
    stepping_until: Option<Instant>,
}

/// [`Run::restore`] on a fixture's session.
#[cfg(test)]
pub(super) fn restore_on_a_fixture<'a>(
    browser: &'a Browser,
    session: Session<'a>,
    scenario: &Scenario,
    sheet: &str,
) -> (Result<(), Failure>, Session<'a>) {
    let evidence: &'static EvidenceOptions = Box::leak(Box::default());
    let run = Run {
        browser,
        session,
        evidence,
        fonts: BTreeSet::new(),
        fonts_read: false,
        refit: None,
        geographic: RefCell::new(HashMap::new()),
        shapes_loaded: None,
        stepping_until: None,
    };
    let restored = {
        let frame = Frame::attach(&run.session.tab, run.session.options.device_scale_factor)
            .expect("the sheet's frame");
        frame.wait_rendered().expect("a rendered sheet");
        let shown = Shown {
            name: sheet,
            url: None,
            scenario,
            sheet_type: SheetType::Dashboard,
            story_point: None,
            activate_ms: 0,
            scenario_index: 1,
            sheet_index: 0,
        };
        run.restore(&frame, &shown).expect("the restore's calls")
    };
    (restored, run.session)
}

/// Which sheet is being read, for file names and progress.
struct Shown<'a> {
    name: &'a str,
    /// The sheet's own URL; none for a story point, which has none.
    url: Option<&'a str>,
    /// The scenario the sheet is shown in, to restore it after reading the marks' values.
    scenario: &'a Scenario,
    sheet_type: SheetType,
    story_point: Option<StoryPointRef>,
    activate_ms: u64,
    scenario_index: usize,
    sheet_index: usize,
}

impl Run<'_> {
    fn scenario(
        &mut self,
        index: usize,
        scenario: &Scenario,
        baseline: Option<&EffectiveState>,
        targets: &[PublishedSheet],
    ) -> Result<ScenarioEvidence, OracleError> {
        let started = Instant::now();
        let mut failure = None;
        if index > 0
            && let Some(baseline) = baseline
            && let Err(reset) = self.session.reset(baseline)?
        {
            failure = Some(reset);
        }
        if failure.is_none() {
            failure = self.session.apply_steps(scenario)?.failure;
            if failure.is_none() && !scenario.steps.is_empty() {
                std::thread::sleep(self.session.options.settle);
            }
        }
        let sheets = if failure.is_none() {
            self.visit(index, scenario, targets)?
        } else {
            Vec::new()
        };
        Ok(ScenarioEvidence {
            id: scenario.id.clone(),
            steps: scenario.steps.clone(),
            failure,
            sheets,
            total_ms: millis(started.elapsed()),
        })
    }

    fn visit(
        &mut self,
        scenario_index: usize,
        scenario: &Scenario,
        targets: &[PublishedSheet],
    ) -> Result<Vec<SheetEvidence>, OracleError> {
        let mut out = Vec::new();
        let activation = self.session.options.activation_timeout;
        for sheet in targets {
            self.session.progress(&format!("  sheet `{}`", sheet.name));
            let args = json!({ "name": sheet.name, "timeoutMs": timeout_ms(activation) });
            let activate_ms = match self.session.tab.run("activateSheet", args, activation)? {
                Outcome::Ok { ms, .. } => ms,
                Outcome::Failed(failure) => {
                    out.push(failed(&sheet.name, sheet.sheet_type, None, failure));
                    continue;
                }
            };
            if sheet.sheet_type != SheetType::Story {
                let shown = Shown {
                    name: &sheet.name,
                    url: sheet.url.as_deref(),
                    scenario,
                    sheet_type: sheet.sheet_type,
                    story_point: None,
                    activate_ms,
                    scenario_index,
                    sheet_index: out.len(),
                };
                out.push(self.read_shown(&shown)?);
                if self.refit.is_some() {
                    return Ok(out);
                }
                continue;
            }
            let points = match self.session.layout()? {
                Ok(WireLayout {
                    story: Some(story), ..
                }) => story,
                Ok(_) => {
                    let failure = Failure::new(FailureReason::InvalidResult, "no story points");
                    out.push(failed(&sheet.name, sheet.sheet_type, None, failure));
                    continue;
                }
                Err(failure) => {
                    out.push(failed(&sheet.name, sheet.sheet_type, None, failure));
                    continue;
                }
            };
            for point in points.points {
                self.session
                    .progress(&format!("    story point {}", point.index));
                let reference = StoryPointRef {
                    story: points.name.clone(),
                    index: point.index,
                    caption: point.caption,
                };
                let args = json!({ "index": point.index, "timeoutMs": timeout_ms(activation) });
                let ms = match self
                    .session
                    .tab
                    .run("activateStoryPoint", args, activation)?
                {
                    Outcome::Ok { ms, .. } => ms,
                    Outcome::Failed(failure) => {
                        out.push(failed(
                            &sheet.name,
                            sheet.sheet_type,
                            Some(reference),
                            failure,
                        ));
                        continue;
                    }
                };
                let shown = Shown {
                    name: &sheet.name,
                    url: None,
                    scenario,
                    sheet_type: sheet.sheet_type,
                    story_point: Some(reference),
                    activate_ms: ms,
                    scenario_index,
                    sheet_index: out.len(),
                };
                out.push(self.read_shown(&shown)?);
                if self.refit.is_some() {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// Reads the sheet on screen.
    fn read_shown(&mut self, shown: &Shown<'_>) -> Result<SheetEvidence, OracleError> {
        // Unknown again until this sheet's read says how many images Tableau holds.
        let shapes_before = self.shapes_loaded.take();
        let fail = |failure| {
            failed(
                shown.name,
                shown.sheet_type,
                shown.story_point.clone(),
                failure,
            )
        };
        // The Embedding API's description of the sheet: its size settings, and the worksheet of
        // each zone.
        let (size, objects, lone) = match self.session.layout()? {
            Ok(WireLayout {
                sheet: Some(sheet), ..
            }) => {
                let (size, objects) = sheet.layout();
                let lone = (sheet.sheet_type == "worksheet").then(|| sheet.name.clone());
                (size, objects, lone)
            }
            Ok(_) => (None, Vec::new(), None),
            Err(failure) => return Ok(fail(failure)),
        };
        let frame = match Frame::attach(&self.session.tab, self.session.options.device_scale_factor)
        {
            Ok(frame) => frame,
            Err(failure) => return Ok(fail(failure)),
        };
        if let Err(failure) = frame.wait_rendered() {
            return Ok(fail(failure));
        }
        let read_started = Instant::now();
        let value = match frame.call("read", &json!({}), self.session.options.call_timeout) {
            Ok(value) => value,
            Err(failure) => return Ok(fail(failure)),
        };
        let read = match decode_read(value) {
            Ok(read) => read,
            Err(message) => return Ok(fail(Failure::new(FailureReason::InvalidResult, message))),
        };
        let read_ms = millis(read_started.elapsed());
        if let Evidence::Captured(shapes) = &read.custom_shapes {
            self.shapes_loaded = Some(shapes.loaded);
        }
        if let Some(message) = read.view_error {
            return Ok(fail(Failure::new(
                FailureReason::ViewError,
                format!("Tableau shows an error in place of the sheet: {message}"),
            )));
        }
        let Some(bounds) = read.bounds else {
            return Ok(fail(Failure::new(
                FailureReason::InvalidResult,
                "Tableau rendered no zone for the sheet",
            )));
        };
        let viewport = self.session.options.viewport;
        let fit = ViewportFit {
            follows_viewport: size
                .as_ref()
                .is_some_and(|size| follows_viewport(size, viewport)),
            needed: fitted_viewport(viewport, bounds),
        };
        // A sheet that follows the viewport is read where it is: reloading wider only moves
        // what lies past its edge further out.
        if self.evidence.fit_viewport
            && !fit.follows_viewport
            && let Some(size) = fit.needed
        {
            self.refit = Some(size);
            return Ok(fail(Failure::new(
                FailureReason::InvalidResult,
                "the sheet does not fit the viewport",
            )));
        }
        if let Evidence::Captured(fonts) = &read.fonts {
            self.fonts.extend(fonts.iter().cloned());
            self.fonts_read = true;
        }
        let zones = annotate(read.zones, &objects, lone.as_deref());
        let mut axes = read.axes;
        self.complete_maps(&zones, &mut axes)?;

        let screenshot_started = Instant::now();
        let write = match &self.evidence.screenshots {
            Some(target)
                if shown.scenario_index == 0 || self.evidence.screenshot_every_scenario =>
            {
                Some(target)
            }
            _ => None,
        };
        let screenshot = match write {
            Some(target) => Some(self.screenshot(&frame, bounds, target, shown)?),
            None => None,
        };
        let (mark_colours, marks_screenshot) = if self.evidence.mark_colours {
            self.mark_colours(&frame, bounds, &read.panes, write, shown)?
        } else {
            (None, None)
        };
        let screenshot_ms = millis(screenshot_started.elapsed());

        let tooltips_started = Instant::now();
        let mut run = TooltipRun::default();
        if let Evidence::Captured(axes) = &axes {
            run.maps = axes
                .iter()
                .filter(|viz| viz.map.is_some())
                .map(|viz| viz.zone)
                .collect();
        }
        let tooltips =
            if self.evidence.tooltips_per_zone == 0 && self.evidence.total_cells_per_zone == 0 {
                None
            } else {
                Some(self.tooltips(&frame, bounds, &zones, shown, write, &mut run)?)
            };
        let tooltips_ms = millis(tooltips_started.elapsed());
        if let (Evidence::Captured(axes), Some(Evidence::Captured(found))) = (&mut axes, &tooltips)
        {
            place_maps(axes, found);
        }
        // Last, because an open list covers the sheet: what each drop-down lists.
        let mut controls = read.controls;
        if let Evidence::Captured(controls) = &mut controls {
            self.open_lists(&frame, controls);
        }
        // After the lists, because every stop applies a filter: what each slider shows per stop.
        let sliders_started = Instant::now();
        if let Evidence::Captured(controls) = &mut controls
            && (shown.scenario_index == 0 || self.evidence.slider_stops_every_scenario)
            && self.evidence.slider_stops > 0
        {
            self.step_sliders(&frame, controls, shown)?;
        }
        let slider_stops_ms = millis(sliders_started.elapsed());
        let custom_shapes = self.custom_shapes(read.custom_shapes, shapes_before, shown)?;
        Ok(SheetEvidence {
            name: shown.name.to_owned(),
            sheet_type: shown.sheet_type,
            view: None,
            story_point: shown.story_point.clone(),
            failure: None,
            bounds: Some(bounds),
            size,
            fit: Some(fit),
            zones,
            texts: Some(read.texts),
            legends: Some(read.legends),
            controls: Some(controls),
            axes: Some(axes),
            mark_colours,
            custom_shapes: Some(custom_shapes),
            labels: Some(read.labels),
            order: Some(read.order),
            tooltips,
            screenshot,
            marks_screenshot,
            timings: SheetEvidenceTimings {
                activate_ms: shown.activate_ms,
                read_ms,
                tooltips_ms,
                tooltip_marks_ms: millis(run.marks),
                screenshot_ms,
                slider_stops_ms,
                labels_ms: read.labels_ms,
                order_ms: read.order_ms,
            },
        })
    }

    /// The sheet's custom shapes: as read, or from a load of the sheet on its own when its read
    /// may lack images Tableau sent earlier in the session ([`shapes_source`]).
    fn custom_shapes(
        &self,
        read: Evidence<SheetShapes>,
        before: Option<usize>,
        shown: &Shown<'_>,
    ) -> Result<Evidence<Vec<ZoneShapes>>, OracleError> {
        let read = match read {
            Evidence::Captured(read) => read,
            Evidence::Failed(failure) => return Ok(Evidence::Failed(failure)),
        };
        let stepped = !shown.scenario.steps.is_empty();
        let source = shapes_source(before, read.loaded, shown.url, stepped);
        Ok(match source {
            ShapesSource::Read => Evidence::Captured(read.zones),
            ShapesSource::Reload(url) => {
                self.session
                    .progress("    custom shapes, from a load of the sheet on its own");
                self.reloaded_shapes(url)?
            }
            ShapesSource::Unknown(failure) => Evidence::Failed(failure),
        })
    }

    /// Reads the custom shapes of the sheet at `url` loaded in a new tab: a session of its own,
    /// in which Tableau sends every image the sheet uses.
    fn reloaded_shapes(&self, url: &str) -> Result<Evidence<Vec<ZoneShapes>>, OracleError> {
        let options = self.session.options;
        let server = HostServer::start(host_page(url, options.viewport, options.refresh)?)?;
        let tab = Tab::open(self.browser.cdp(), options)?;
        let timeout = options.load_timeout;
        if let Err(message) = tab.navigate(&server.url(), timeout)? {
            return Ok(Evidence::Failed(Failure::new(
                FailureReason::ApiError,
                format!("loading the sheet on its own: {message}"),
            )));
        }
        let args = json!({ "timeoutMs": timeout_ms(timeout) });
        if let Outcome::Failed(failure) = tab.run("waitReady", args, timeout)? {
            return Ok(Evidence::Failed(failure));
        }
        let shapes = Frame::attach(&tab, options.device_scale_factor)
            .and_then(|frame| {
                frame.wait_rendered()?;
                frame.call("customShapes", &json!({}), options.call_timeout)
            })
            .and_then(|value| {
                serde_json::from_value::<WireSheetShapes>(value)
                    .map_err(|error| Failure::new(FailureReason::InvalidResult, error.to_string()))
            })
            .and_then(SheetShapes::decode);
        Ok(shapes.map_or_else(Evidence::Failed, |shapes| Evidence::Captured(shapes.zones)))
    }

    /// Opens each drop-down filter, reads what it lists, and closes it ([`Control::opened`]).
    /// A list that cannot be read is recorded as failed on its control; the sheet stays read.
    fn open_lists(&self, frame: &Frame<'_>, controls: &mut [Control]) {
        for control in controls
            .iter_mut()
            .filter(|c| c.kind == ControlKind::Filter && c.mode == ControlMode::Dropdown)
        {
            let result = frame.call(
                "listMembers",
                &json!({ "zone": control.zone }),
                self.session.options.call_timeout,
            );
            control.opened = match result.map(decode_list) {
                Ok(Ok(Some(list))) => Some(Evidence::Captured(list)),
                Ok(Ok(None)) => None,
                Ok(Err(failure)) | Err(failure) => Some(Evidence::Failed(failure)),
            };
        }
    }

    /// Steps each single-value slider over a categorical filter's members through its stops and
    /// reads the label at each ([`Control::stops`]), then returns it to the stop it was on. Every
    /// stop applies the filter, so the sheet's signature is compared afterwards and the
    /// scenario's state restored when it moved. When the view cannot be restored, the slider's
    /// stops fail and no later slider is stepped.
    fn step_sliders(
        &self,
        frame: &Frame<'_>,
        controls: &mut [Control],
        shown: &Shown<'_>,
    ) -> Result<(), OracleError> {
        let mut steppable: Vec<&mut Control> =
            controls.iter_mut().filter(|c| steppable(c)).collect();
        if steppable.is_empty() {
            return Ok(());
        }
        if shown.story_point.is_some() {
            let failure = Failure::new(
                FailureReason::StoryContained,
                "a story point's sliders are not stepped: a filter change there can leave the story",
            );
            for control in steppable {
                control.stops = Some(Evidence::Failed(failure.clone()));
            }
            return Ok(());
        }
        let before = match self.signature()? {
            Ok(signature) => signature,
            Err(failure) => {
                let failure = Failure::new(
                    failure.reason,
                    format!(
                        "the sliders are not stepped: the view's signature cannot be read, so a restore could not be checked: {failure}"
                    ),
                );
                for control in steppable {
                    control.stops = Some(Evidence::Failed(failure.clone()));
                }
                return Ok(());
            }
        };
        let deadline = Instant::now() + RESTORE_BUDGET;
        let mut unrestored: Option<Failure> = None;
        for control in &mut steppable {
            if let Some(failure) = &unrestored {
                control.stops = Some(Evidence::Failed(Failure::new(
                    failure.reason,
                    format!(
                        "not stepped, because an earlier slider's view was not restored: {}",
                        failure.message
                    ),
                )));
                continue;
            }
            if self.out_of_stepping_time() {
                control.stops = Some(Evidence::Failed(Failure::new(
                    FailureReason::Timeout,
                    NOT_STEPPED_TIME_LIMIT,
                )));
                continue;
            }
            self.session
                .progress(&format!("    stepping the slider in zone {}", control.zone));
            let stepped = self.step_slider(frame, control.zone)?;
            if matches!(stepped, Ok(None)) {
                continue;
            }
            let moved = !self
                .signature_until(Some(deadline))?
                .as_deref()
                .is_ok_and(|now| matches_known(&before, now));
            if moved
                && let Err(failure) =
                    self.restore_to(frame, shown, &before, deadline, "stepping a slider")?
            {
                control.stops = Some(Evidence::Failed(failure.clone()));
                unrestored = Some(failure);
                continue;
            }
            control.stops = match stepped {
                Ok(stops) => stops.map(Evidence::Captured),
                Err(failure) => Some(Evidence::Failed(failure)),
            };
        }
        Ok(())
    }

    /// Whether slider stepping must give way to the capture's time limit.
    fn out_of_stepping_time(&self) -> bool {
        self.stepping_until
            .is_some_and(|until| Instant::now() >= until)
    }

    /// Steps the slider in `zone` from its first stop to its last, reading the label at each,
    /// then back to the stop it was on. `Ok(None)` when it has more stops than the capture
    /// steps (it is not touched). When the time limit comes near on the way, it goes back from
    /// where it is and its stops fail as not stepped.
    fn step_slider(
        &self,
        frame: &Frame<'_>,
        zone: i64,
    ) -> Result<Result<Option<SliderStops>, Failure>, OracleError> {
        let first = attempt!(self.slider_at(frame, zone, false));
        let count = first.max - first.min + 1;
        if count < 1 || first.now < first.min || first.now > first.max {
            return Ok(Err(Failure::new(
                FailureReason::InvalidResult,
                format!(
                    "the slider's handle is on stop {} of {}..{}",
                    first.now, first.min, first.max
                ),
            )));
        }
        if u32::try_from(count)
            .ok()
            .is_none_or(|count| count > self.evidence.slider_stops)
        {
            self.session.progress(&format!(
                "    the slider in zone {zone} has {count} stops, more than the {} stepped",
                self.evidence.slider_stops
            ));
            return Ok(Ok(None));
        }
        let mut labels = Vec::new();
        let read = |reading: &SliderReading| reading.label.clone().unwrap_or_default();
        let mut at = attempt!(self.press(frame, zone, SliderKey::Home, first.min, &first));
        labels.push(read(&at));
        let mut cut_short = false;
        while at.now < first.max {
            if self.out_of_stepping_time() {
                cut_short = true;
                break;
            }
            let target = at.now + 1;
            at = attempt!(self.press(frame, zone, SliderKey::Right, target, &first));
            labels.push(read(&at));
        }
        let (key, presses) = return_path(first.now, first.min, at.now);
        if key == SliderKey::Home {
            at = attempt!(self.press(frame, zone, SliderKey::Home, first.min, &first));
        }
        for _ in 0..presses {
            let (k, target) = match key {
                SliderKey::Left => (SliderKey::Left, at.now - 1),
                _ => (SliderKey::Right, at.now + 1),
            };
            at = attempt!(self.press(frame, zone, k, target, &first));
        }
        if at.label != first.label {
            return Ok(Err(Failure::new(
                FailureReason::ResetFailed,
                format!(
                    "the slider is back on stop {} but names {:?}, not {:?} as before",
                    at.now, at.label, first.label
                ),
            )));
        }
        if cut_short {
            // The stops read are not kept: a slider's stops are all of them or none.
            return Ok(Err(Failure::new(
                FailureReason::Timeout,
                format!(
                    "{NOT_STEPPED_TIME_LIMIT} (it came near after {} of {count} stops)",
                    labels.len()
                ),
            )));
        }
        let start = u32::try_from(first.now - first.min).unwrap_or_default();
        Ok(Ok(Some(SliderStops { labels, start })))
    }

    /// Focuses the slider's handle, presses `key` and waits for it to settle on stop `target`
    /// with the same stops as `first`.
    fn press(
        &self,
        frame: &Frame<'_>,
        zone: i64,
        key: SliderKey,
        target: i64,
        first: &SliderReading,
    ) -> Result<SliderReading, Failure> {
        // The keys go to the page's focused frame: the view's frame, then the handle in it.
        self.session
            .tab
            .call(
                "Runtime.evaluate",
                json!({ "expression": FOCUS_FRAME_JS, "returnByValue": true }),
                self.session.options.call_timeout,
            )
            .map_err(|error| Failure::new(FailureReason::ApiError, error.to_string()))?;
        let focused = self.slider_at(frame, zone, true)?;
        if !focused.focused {
            return Err(Failure::new(
                FailureReason::ApiError,
                format!("the slider's handle in zone {zone} does not take the keyboard's focus"),
            ));
        }
        let (name, code) = key.code();
        for kind in ["rawKeyDown", "keyUp"] {
            let params = json!({
                "type": kind, "key": name, "code": name,
                "windowsVirtualKeyCode": code, "nativeVirtualKeyCode": code,
            });
            self.session
                .tab
                .call(
                    "Input.dispatchKeyEvent",
                    params,
                    self.session.options.call_timeout,
                )
                .map_err(|error| Failure::new(FailureReason::ApiError, error.to_string()))?;
        }
        let deadline = Instant::now() + SLIDER_STOP_TIMEOUT;
        let mut last: Option<SliderReading> = None;
        loop {
            std::thread::sleep(SLIDER_POLL);
            let reading = self.slider_at(frame, zone, false)?;
            if (reading.min, reading.max) != (first.min, first.max) {
                return Err(Failure::new(
                    FailureReason::InvalidResult,
                    format!(
                        "the slider's stops changed while it was stepped, from {}..{} to {}..{}",
                        first.min, first.max, reading.min, reading.max
                    ),
                ));
            }
            if reading.settled_on(target) && last.as_ref() == Some(&reading) {
                return Ok(reading);
            }
            if Instant::now() >= deadline {
                return Err(Failure::new(
                    FailureReason::Timeout,
                    format!(
                        "the slider in zone {zone} did not settle on stop {target} within {} s: \
                         it is on {} named {:?}, its readout says {:?}{}",
                        SLIDER_STOP_TIMEOUT.as_secs(),
                        reading.now,
                        reading.label,
                        reading.readout,
                        if reading.busy {
                            ", Tableau is busy"
                        } else {
                            ""
                        }
                    ),
                ));
            }
            last = Some(reading);
        }
    }

    fn slider_at(
        &self,
        frame: &Frame<'_>,
        zone: i64,
        focus: bool,
    ) -> Result<SliderReading, Failure> {
        let value = frame.call(
            "sliderAt",
            &json!({ "zone": zone, "focus": focus }),
            self.session.options.call_timeout,
        )?;
        if value.is_null() {
            return Err(Failure::new(
                FailureReason::InvalidResult,
                format!("zone {zone} has no single slider handle"),
            ));
        }
        serde_json::from_value(value)
            .map_err(|error| Failure::new(FailureReason::InvalidResult, error.to_string()))
    }

    fn screenshot(
        &self,
        frame: &Frame<'_>,
        bounds: Rect,
        target: &ScreenshotTarget,
        shown: &Shown<'_>,
    ) -> Result<Evidence<Screenshot>, OracleError> {
        let bytes = match self.stable_png(frame, bounds)? {
            Ok(bytes) => bytes,
            Err(failure) => return Ok(Evidence::Failed(failure)),
        };
        let name = format!("s{:02}-{:02}.png", shown.scenario_index, shown.sheet_index);
        write_png(&bytes, target, &name)
    }

    /// Takes screenshots of the sheet until two consecutive ones are identical.
    fn stable_png(
        &self,
        frame: &Frame<'_>,
        bounds: Rect,
    ) -> Result<Result<Vec<u8>, Failure>, OracleError> {
        let viewport = self.session.options.viewport;
        #[allow(
            clippy::cast_precision_loss,
            reason = "viewport sizes are small integers"
        )]
        let (frame_width, frame_height) = (viewport.width as f64, viewport.height as f64);
        if bounds.x + bounds.width > frame_width + 0.5
            || bounds.y + bounds.height > frame_height + 0.5
        {
            return Ok(Err(Failure::new(
                FailureReason::InvalidResult,
                format!(
                    "the sheet ({} x {} from its origin) does not fit the viewport ({} x {}); \
                     the sheet's `fit` says why",
                    bounds.x + bounds.width,
                    bounds.y + bounds.height,
                    viewport.width,
                    viewport.height
                ),
            )));
        }
        self.stable_clip(frame, bounds)
    }

    /// Takes screenshots of a rectangle of the frame until two consecutive ones are identical.
    fn stable_clip(
        &self,
        frame: &Frame<'_>,
        rect: Rect,
    ) -> Result<Result<Vec<u8>, Failure>, OracleError> {
        let clip = json!({
            "x": frame.offset.x + rect.x,
            "y": frame.offset.y + rect.y,
            "width": rect.width,
            "height": rect.height,
            // In CSS pixels whatever the device pixel ratio: every measure is.
            "scale": 1.0 / self.session.options.device_scale_factor,
        });
        let params = json!({ "format": "png", "clip": clip, "captureBeyondViewport": false });
        let mut previous: Option<Vec<u8>> = None;
        for attempt in 0..SCREENSHOT_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(SCREENSHOT_INTERVAL);
            }
            let result = match self.session.tab.call(
                "Page.captureScreenshot",
                params.clone(),
                self.session.options.call_timeout,
            ) {
                Ok(result) => result,
                Err(error @ CdpError::Closed(_)) => return Err(error.into()),
                Err(error) => {
                    return Ok(Err(Failure::new(
                        FailureReason::ApiError,
                        error.to_string(),
                    )));
                }
            };
            let Some(bytes) = result["data"].as_str().and_then(decode_base64) else {
                return Ok(Err(Failure::new(
                    FailureReason::InvalidResult,
                    "the screenshot is not base64",
                )));
            };
            if previous.as_ref() == Some(&bytes) {
                return Ok(Ok(bytes));
            }
            previous = Some(bytes);
        }
        Ok(Err(Failure::new(
            FailureReason::Timeout,
            format!(
                "the sheet kept changing: no two of {SCREENSHOT_ATTEMPTS} screenshots {} ms apart were identical",
                SCREENSHOT_INTERVAL.as_millis()
            ),
        )))
    }

    /// The colours each viz zone's panes paint, counted on a screenshot of the sheet in which
    /// everything but the panes' canvases is hidden on a transparent page (the way the app's
    /// marks are counted), with each zone's coverage judged from the frame's inventory of its
    /// panes. The marks screenshot is written beside the sheet's when `write` is given.
    #[allow(
        clippy::type_complexity,
        reason = "two sections read together, each optional"
    )]
    fn mark_colours(
        &self,
        frame: &Frame<'_>,
        bounds: Rect,
        panes: &Evidence<Vec<PaneInventory>>,
        write: Option<&ScreenshotTarget>,
        shown: &Shown<'_>,
    ) -> Result<
        (
            Option<Evidence<Vec<MarkColours>>>,
            Option<Evidence<Screenshot>>,
        ),
        OracleError,
    > {
        let panes = match panes {
            Evidence::Captured(panes) => panes,
            Evidence::Failed(failure) => {
                return Ok((Some(Evidence::Failed(failure.clone())), None));
            }
        };
        let bytes = match self.isolated_png(frame, bounds)? {
            Ok(bytes) => bytes,
            Err(failure) => {
                return Ok((
                    Some(Evidence::Failed(failure.clone())),
                    write.map(|_| Evidence::Failed(failure)),
                ));
            }
        };
        let image = match Image::decode_png(&bytes) {
            Ok(image) => image,
            Err(error) => {
                let failure = Failure::new(FailureReason::InvalidResult, error.to_string());
                return Ok((Some(Evidence::Failed(failure)), None));
            }
        };
        let mut colours: Vec<MarkColours> = panes
            .iter()
            .map(|pane| zone_colours(&image, pane))
            .collect();
        mark_overlaps(&mut colours);
        let screenshot = match write {
            Some(target) => {
                let name = format!(
                    "s{:02}-{:02}.marks.png",
                    shown.scenario_index, shown.sheet_index
                );
                Some(write_png(&bytes, target, &name)?)
            }
            None => None,
        };
        Ok((Some(Evidence::Captured(colours)), screenshot))
    }

    /// A stable screenshot of the sheet with only the panes' canvases shown, on a transparent
    /// background. The page is restored afterwards, whatever happened.
    fn isolated_png(
        &self,
        frame: &Frame<'_>,
        bounds: Rect,
    ) -> Result<Result<Vec<u8>, Failure>, OracleError> {
        let timeout = self.session.options.call_timeout;
        let tab = &self.session.tab;
        let page = |on: bool| {
            let expression = format!("({TRANSPARENT_PAGE_JS})({on})");
            tab.call(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true }),
                timeout,
            )
        };
        let transparent = json!({ "color": { "r": 0, "g": 0, "b": 0, "a": 0 } });
        let setup = frame
            .call("isolate", &json!({ "on": true }), timeout)
            .and_then(|_| {
                page(true)
                    .and_then(|_| {
                        tab.call(
                            "Emulation.setDefaultBackgroundColorOverride",
                            transparent,
                            timeout,
                        )
                    })
                    .map_err(|error| Failure::new(FailureReason::ApiError, error.to_string()))
            });
        let result = match setup {
            Ok(_) => {
                // Let the hidden page repaint before the first screenshot.
                std::thread::sleep(Duration::from_millis(100));
                self.stable_png(frame, bounds)
            }
            Err(failure) => Ok(Err(failure)),
        };
        let _ = tab.call(
            "Emulation.setDefaultBackgroundColorOverride",
            json!({}),
            timeout,
        );
        let _ = page(false);
        let _ = frame.call("isolate", &json!({ "on": false }), timeout);
        result
    }

    /// Hovers the marks the hover plan picks in every viz zone and records each hover and the
    /// tooltips shown. Viz-in-tooltip images are written to `write` when given. The zones in
    /// `run.maps` (and those whose visual specification places marks by geography) also get
    /// their marks placed on the ground ([`ZoneTooltips::map`]).
    fn tooltips(
        &self,
        frame: &Frame<'_>,
        bounds: Rect,
        zones: &[Zone],
        shown: &Shown<'_>,
        write: Option<&ScreenshotTarget>,
        run: &mut TooltipRun,
    ) -> Result<Evidence<Vec<ZoneTooltips>>, OracleError> {
        let zones: Vec<&Zone> = zones.iter().filter(|zone| zone.kind == "viz").collect();
        let mut planned: Vec<Option<Planned>> = zones.iter().map(|_| None).collect();
        if self.evidence.tooltips_per_zone > 0 {
            let started = Instant::now();
            let plans = self.plan_zones(frame, &zones, shown, &run.maps);
            run.marks = started.elapsed();
            self.dismiss_errors(frame);
            match plans? {
                Ok(plans) => planned = plans.into_iter().map(Some).collect(),
                Err(failure) => return Ok(Evidence::Failed(failure)),
            }
        }
        let mut out = Vec::new();
        let mut result = Ok(());
        for (zone, planned) in zones.into_iter().zip(planned) {
            match self.zone_tooltips(frame, bounds, zone, shown, write, planned)? {
                Ok(found) => out.push(found),
                Err(failure) => {
                    result = Err(failure);
                    break;
                }
            }
        }
        // Leave the mouse where it hovers nothing.
        let _ = self.mouse(Point { x: 0.0, y: 0.0 });
        Ok(match result {
            Ok(()) => Evidence::Captured(out),
            Err(failure) => Evidence::Failed(failure),
        })
    }

    fn zone_tooltips(
        &self,
        frame: &Frame<'_>,
        bounds: Rect,
        zone: &Zone,
        shown: &Shown<'_>,
        write: Option<&ScreenshotTarget>,
        planned: Option<Planned>,
    ) -> Result<Result<ZoneTooltips, Failure>, OracleError> {
        let mut found = ZoneTooltips {
            zone: zone.id,
            worksheet: zone.worksheet.clone(),
            hovered: 0,
            shown: 0,
            samples: Vec::new(),
            total_cells: Vec::new(),
            plan: None,
            hovers: Vec::new(),
            map: None,
        };
        let vit = write.map(|target| VitShots {
            target,
            prefix: format!(
                "s{:02}-{:02}-z{}-tip",
                shown.scenario_index, shown.sheet_index, zone.id
            ),
        });
        let vit = vit.as_ref();
        if let Some((mut plan, targets, mut map)) = planned {
            for hole in &mut plan.holes {
                hole.centre = relative(hole.centre, bounds);
            }
            let (mut stopped, mut hovered) =
                attempt!(self.hover_marks(frame, zone.id, bounds, &targets, &mut found, vit)?);
            if stopped == Some(HoverStop::Missed) && plan.method == HoverMethod::Scene {
                // Tableau's positions hit no mark (a layout the reading of the scene does not
                // place right): the canvas's painted blobs are the next best thing.
                let points = attempt!(self.points(frame, "markPoints", zone, plan.cap));
                let missed = hovered;
                if let Some(Evidence::Captured(_)) = map {
                    map = Some(Evidence::Failed(Failure::new(
                        FailureReason::InvalidResult,
                        format!(
                            "Tableau's mark positions hit no mark ({missed} hovers missed), so \
                             they do not say where the marks are drawn"
                        ),
                    )));
                }
                plan = HoverPlan {
                    method: HoverMethod::Pixels,
                    marks: count(points.len()),
                    out_of_view: 0,
                    covered: 0,
                    not_hovered: 0,
                    stopped: None,
                    scene_failure: Some(Failure::new(
                        FailureReason::InvalidResult,
                        format!("Tableau's mark positions hit no mark ({missed} hovers missed)"),
                    )),
                    identity_failure: None,
                    spec_failure: None,
                    ..plan
                };
                let targets = blob_targets(points);
                (stopped, hovered) =
                    attempt!(self.hover_marks(frame, zone.id, bounds, &targets, &mut found, vit)?);
            }
            plan.stopped = stopped;
            plan.not_hovered = plan.marks.saturating_sub(hovered);
            found.plan = Some(plan);
            found.map = map.map(|map| match map {
                Evidence::Captured(marks) => Evidence::Captured(relative_map(marks, bounds)),
                Evidence::Failed(failure) => Evidence::Failed(failure),
            });
        }
        if self.evidence.total_cells_per_zone > 0 {
            // No early stop here: a total row of bars can start with an empty cell.
            let budget = self.evidence.total_cells_per_zone;
            for point in attempt!(self.points(frame, "totalPoints", zone, budget)) {
                let hit = attempt!(self.hover(frame, zone.id, bounds, point, &[], None)?);
                let sample = hit
                    .sample
                    .map(|sample| index_of(&mut found.total_cells, sample));
                found.hovers.push(TooltipHover {
                    point: relative(point, bounds),
                    reason: HoverReason::TotalCell,
                    mark: None,
                    outcome: hit.outcome,
                    cursor: hit.cursor,
                    covered_by: hit.covered_by,
                    sample,
                    in_hole: false,
                });
            }
        }
        Ok(Ok(found))
    }

    /// Hovers `targets` in order until the plan runs out or an early stop: several hovers
    /// landed on marks and none showed a tooltip (tooltips off), or several in a row landed on
    /// no mark and none showed one. Returns the stop and how many targets were hovered.
    fn hover_marks(
        &self,
        frame: &Frame<'_>,
        zone: i64,
        bounds: Rect,
        targets: &[HoverTarget],
        found: &mut ZoneTooltips,
        vit: Option<&VitShots<'_>>,
    ) -> Result<Result<(Option<HoverStop>, u32), Failure>, OracleError> {
        let (mut no_tooltip, mut missed_in_a_row, mut hovered) = (0, 0, 0);
        if !targets.is_empty() {
            // Come in from the corner like every later hover (`hover` leaves the mouse there),
            // with no tooltip of the planning pass left open.
            attempt!(self.mouse(Point { x: 0.0, y: 0.0 }));
            attempt!(self.tooltip_closed(frame));
        }
        for target in targets {
            if found.shown == 0 {
                if no_tooltip >= EARLY_STOP {
                    return Ok(Ok((Some(HoverStop::TooltipsOff), hovered)));
                }
                if missed_in_a_row >= EARLY_STOP {
                    return Ok(Ok((Some(HoverStop::Missed), hovered)));
                }
            }
            hovered += 1;
            found.hovered += 1;
            let mut point = target.point;
            let mut hit = attempt!(self.hover(frame, zone, bounds, point, &found.samples, vit)?);
            if hit.outcome == HoverOutcome::Missed && hit.covered_by.is_none() {
                // A mark's position can sit on its edge: one pixel further in.
                point = Point {
                    x: point.x + 1.0,
                    y: point.y + 1.0,
                };
                hit = attempt!(self.hover(frame, zone, bounds, point, &found.samples, vit)?);
            }
            match hit.outcome {
                HoverOutcome::Shown => {
                    found.shown += 1;
                    missed_in_a_row = 0;
                }
                HoverOutcome::NoTooltip => {
                    no_tooltip += 1;
                    missed_in_a_row = 0;
                }
                HoverOutcome::Missed => missed_in_a_row += 1,
            }
            let sample = hit
                .sample
                .map(|sample| index_of(&mut found.samples, sample));
            found.hovers.push(TooltipHover {
                point: relative(point, bounds),
                reason: target.reason,
                mark: target.mark.clone(),
                outcome: hit.outcome,
                cursor: hit.cursor,
                covered_by: hit.covered_by,
                sample,
                in_hole: target.in_hole,
            });
        }
        Ok(Ok((None, hovered)))
    }

    /// A plan from the canvas's largest painted blobs, for a zone whose scene places no mark.
    /// `holes` are the donut holes found at the pies' centres (frame coordinates): a blob hover
    /// inside one is marked as in the hole.
    fn pixels_plan(
        &self,
        frame: &Frame<'_>,
        zone: &Zone,
        cap: u32,
        failure: Failure,
        holes: Result<Vec<FoundHole>, Failure>,
    ) -> Result<Result<Planned, Failure>, OracleError> {
        let points = attempt!(self.points(frame, "markPoints", zone, cap));
        let (holes, hole_failure) = match holes {
            Ok(holes) => (holes, None),
            Err(failure) => (Vec::new(), Some(failure)),
        };
        let circles: Vec<(f64, f64, f64)> = holes.iter().map(|h| (h.x, h.y, h.radius)).collect();
        let mut targets = blob_targets(points);
        for target in &mut targets {
            target.in_hole = hover::in_hole((target.point.x, target.point.y), &circles);
        }
        let plan = HoverPlan {
            method: HoverMethod::Pixels,
            marks: count(targets.len()),
            out_of_view: 0,
            covered: 0,
            cap,
            not_hovered: 0,
            stopped: None,
            scene_failure: Some(failure),
            identity_failure: None,
            spec_failure: None,
            // Frame coordinates until `zone_tooltips` makes them relative to the sheet.
            holes: holes
                .iter()
                .map(|hole| DonutHole {
                    centre: Point {
                        x: hole.x,
                        y: hole.y,
                    },
                    radius: hole.radius,
                })
                .collect(),
            hole_failure,
        };
        Ok(Ok((plan, targets, None)))
    }

    /// The marks to hover in a zone: Tableau's own mark positions (its scene) planned by
    /// [`hover::plan`], with each mark's values read through a selection; or, when the scene
    /// cannot be read or places all of a pane's marks at one point, the canvas's largest
    /// painted blobs.
    fn hover_targets(
        &self,
        frame: &Frame<'_>,
        zone: &Zone,
        shown: &Shown<'_>,
        maps: &HashSet<i64>,
        check: &mut Check,
    ) -> Result<Result<Planned, Failure>, OracleError> {
        let cap = self.evidence.tooltips_per_zone;
        let scene = match &zone.worksheet {
            Some(worksheet) => self.scene(frame, zone, worksheet)?,
            None => Err(Failure::new(
                FailureReason::InvalidResult,
                "the zone names no worksheet",
            )),
        };
        let (marks, view) = match scene {
            Ok(scene) => scene,
            Err(failure) => {
                let map = maps
                    .contains(&zone.id)
                    .then(|| Evidence::Failed(failure.clone()));
                return Ok(self
                    .pixels_plan(frame, zone, cap, failure, Ok(Vec::new()))?
                    .map(|(plan, targets, _)| (plan, targets, map)));
            }
        };
        let positions: Vec<([u32; 2], u64, f64, f64)> = marks
            .iter()
            .map(|mark| (mark.pane, mark.tuple, mark.x, mark.y))
            .collect();
        if let Some(stacked) = hover::stacked(&positions) {
            let failure = Failure::new(
                FailureReason::InvalidResult,
                format!(
                    "Tableau's scene places {stacked} marks at one point per pane (a pie's \
                     slices at its centre), which places none of them"
                ),
            );
            let centres: Vec<Point> = hover::stacked_centres(&positions)
                .into_iter()
                .map(|(x, y)| Point {
                    x: view.x + x - view.scroll_x,
                    y: view.y + y - view.scroll_y,
                })
                .collect();
            let holes = self.holes(frame, zone, &centres);
            let map = maps
                .contains(&zone.id)
                .then(|| Evidence::Failed(failure.clone()));
            return Ok(self
                .pixels_plan(frame, zone, cap, failure, holes)?
                .map(|(plan, targets, _)| (plan, targets, map)));
        }
        let worksheet = zone.worksheet.as_deref().unwrap_or_default();
        let mut tuples: Vec<u64> = marks.iter().map(|mark| mark.tuple).collect();
        tuples.sort_unstable();
        tuples.dedup();
        let mut identity_failure = None;
        let mut values = HashMap::new();
        if tuples.len() > IDENTIFY_LIMIT {
            identity_failure = Some(Failure::new(
                FailureReason::RowCountLimited,
                format!(
                    "{} marks: the values of more than {IDENTIFY_LIMIT} are not read",
                    tuples.len()
                ),
            ));
        } else if let Check::Unreadable(failure) = check {
            identity_failure = Some(failure.clone());
        } else {
            match self.identify(frame, worksheet, &tuples, shown, check)? {
                Identity::Read(read) => values = read,
                Identity::Failed(failure) => identity_failure = Some(failure),
                Identity::Unrestored(failure) => return Ok(Err(failure)),
            }
        }
        let inside = |point: Point| {
            let visible = view.visible;
            point.x >= visible.x + 1.0
                && point.x <= visible.x + visible.width - 1.0
                && point.y >= visible.y + 1.0
                && point.y <= visible.y + visible.height - 1.0
        };
        let mut located: Vec<(Point, HoveredMark)> = marks
            .iter()
            .map(|mark| {
                let point = Point {
                    x: view.x + mark.x - view.scroll_x,
                    y: view.y + mark.y - view.scroll_y,
                };
                let (layer, values) = values
                    .get(&mark.tuple)
                    .cloned()
                    .map_or((None, Vec::new()), |(layer, values)| (Some(layer), values));
                let hovered = HoveredMark {
                    tuple: mark.tuple,
                    pane: mark.pane,
                    layer,
                    values,
                };
                (point, hovered)
            })
            .collect();
        // Where Tableau's hit test answers for each mark: a bar inside its segment, a table cell
        // inside its cell, nowhere for a mark covered by a layer drawn above it.
        let LayerCards {
            cards,
            binned,
            size_field,
            geographic,
            map_axes,
            failure: spec_failure,
        } = self.layer_cards(worksheet)?;
        let mut shift_x = 0.0;
        let map = if maps.contains(&zone.id) || geographic {
            let fields = match map_axes {
                Some(axes) => Ok(axes),
                None => Err(spec_failure.clone()),
            };
            let (map, shift) =
                self.map_marks(worksheet, &located, &inside, view.visible, fields)?;
            // The marks are aimed where they are drawn, a world away from the scene's places.
            shift_x = shift;
            for (point, _) in &mut located {
                point.x += shift;
            }
            Some(map)
        } else {
            None
        };
        let mut layer_fields: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        for (_, mark) in &located {
            if let Some(layer) = mark.layer {
                let fields = layer_fields.entry(layer).or_default();
                for value in &mark.values {
                    if !fields.contains(&value.field) {
                        fields.push(value.field.clone());
                    }
                }
            }
        }
        let bars = hover::bar_layers(&cards, &layer_fields);
        let uniform = hover::uniform_bar(&cards).unwrap_or(false);
        let dots = hover::kind_layers(&cards, &layer_fields, hover::DOT_KINDS);
        let uniform_dot = hover::uniform_kind(&cards, hover::DOT_KINDS).unwrap_or(false);
        let mut placed: Vec<hover::Placed> = marks
            .iter()
            .zip(&located)
            .map(|(mark, (point, hovered))| hover::Placed {
                x: point.x,
                y: point.y,
                rect: mark.rect.map(|[x, y, w, h]| {
                    [
                        view.x + x - view.scroll_x + shift_x,
                        view.y + y - view.scroll_y,
                        w,
                        h,
                    ]
                }),
                at: mark.at,
                pane: mark.pane,
                layer: hovered.layer,
                bar: hovered
                    .layer
                    .map_or(uniform, |layer| bars.get(&layer).copied().unwrap_or(false)),
                dot: hovered.layer.map_or(uniform_dot, |layer| {
                    dots.get(&layer).copied().unwrap_or(false)
                }),
                binned,
            })
            .collect();
        // Gantt bars drawn back from their positions, as stacked bars are, are aimed as bars.
        let gantt_cards: Vec<(String, Vec<String>)> = cards
            .iter()
            .map(|(kind, fields)| {
                let kind = if kind == "gantt-bar" { "bar" } else { kind };
                (kind.to_owned(), fields.clone())
            })
            .collect();
        if let (Some(size_field), true) = (&size_field, gantt_cards != cards) {
            let gantt = hover::bar_layers(&gantt_cards, &layer_fields);
            let uniform_gantt = hover::uniform_bar(&gantt_cards).unwrap_or(false);
            let sizes: Vec<Option<f64>> = located
                .iter()
                .map(|(_, mark)| {
                    mark.values
                        .iter()
                        .find(|value| &value.field == size_field)
                        .and_then(|value| match &value.value.value {
                            NativeValue::Number(number) => number.as_f64(),
                            _ => None,
                        })
                })
                .collect();
            let mut layers: BTreeMap<Option<u32>, Vec<usize>> = BTreeMap::new();
            for (index, mark) in placed.iter().enumerate() {
                let typed = mark.layer.map_or(uniform_gantt, |layer| {
                    gantt.get(&layer).copied().unwrap_or(false)
                });
                if typed && !mark.bar {
                    layers.entry(mark.layer).or_default().push(index);
                }
            }
            for members in layers.values() {
                if hover::ends_at_positions(&placed, &sizes, members) {
                    for &index in members {
                        placed[index].bar = true;
                    }
                }
            }
        }
        let mut aims = hover::aims(&placed);
        if spec_failure.is_some() {
            hover::cover_unknown_kinds(&placed, &mut aims);
        }
        let planned: Vec<PlanMark> = located
            .iter()
            .zip(&aims)
            .map(|((point, mark), aim)| PlanMark {
                pane: mark.pane,
                layer: mark.layer,
                has_null: mark.has_null(),
                in_view: inside(aim.map_or(*point, |(x, y)| Point { x, y })),
                covered: aim.is_none(),
            })
            .collect();
        let out_of_view = count(planned.iter().filter(|mark| !mark.in_view).count());
        let covered = count(
            planned
                .iter()
                .filter(|mark| mark.in_view && mark.covered)
                .count(),
        );
        let targets = hover::plan(&planned, usize::try_from(cap).unwrap_or(usize::MAX))
            .into_iter()
            .map(|(index, reason)| HoverTarget {
                point: aims[index].map_or(located[index].0, |(x, y)| Point { x, y }),
                reason,
                mark: Some(located[index].1.clone()),
                in_hole: false,
            })
            .collect();
        let plan = HoverPlan {
            method: HoverMethod::Scene,
            marks: count(marks.len()),
            out_of_view,
            covered,
            cap,
            not_hovered: 0,
            stopped: None,
            scene_failure: None,
            identity_failure,
            spec_failure,
            holes: Vec::new(),
            hole_failure: None,
        };
        Ok(Ok((plan, targets, map)))
    }

    /// A map zone's marks placed on the ground, with the projection fitted to them (frame
    /// coordinates). Each mark's own latitude and longitude come from its values (read by
    /// selecting it) when every mark has them; otherwise the worksheet's summary data gives the
    /// places, and each mark is paired with one by [`projection::register`]. `fields` are the
    /// latitude and longitude fields, or why the visual specification that names them could not
    /// be read. Fails closed on fewer than two places and when the fitted projection misses a mark
    /// by more than [`MAP_RESIDUAL_PX`].
    ///
    /// Also returns how far, in pixels along x, the marks are drawn from the scene's places: a
    /// whole number of worlds when the scene places every mark out of view and that many worlds
    /// over places some in view (a view panned across the antimeridian draws the copy there),
    /// else 0.
    fn map_marks(
        &self,
        worksheet: &str,
        located: &[(Point, HoveredMark)],
        inside: &dyn Fn(Point) -> bool,
        visible: Rect,
        fields: Result<(SpecField, SpecField), Option<Failure>>,
    ) -> Result<(Evidence<MapMarks>, f64), OracleError> {
        let invalid = |message: String| {
            Ok((
                Evidence::Failed(Failure::new(FailureReason::InvalidResult, message)),
                0.0,
            ))
        };
        let (latitude, longitude) = match fields {
            Ok(fields) => fields,
            Err(Some(failure)) => {
                return Ok((
                    Evidence::Failed(Failure::new(
                        failure.reason,
                        format!(
                            "the visual specification, which names the map's latitude and \
                             longitude, cannot be read: {}",
                            failure.message
                        ),
                    )),
                    0.0,
                ));
            }
            Err(None) => {
                return invalid(
                    "the visual specification has no field on the rows or on the columns to \
                     place the map's marks by"
                        .to_owned(),
                );
            }
        };
        // A dual axis draws each axis's marks in its own pane over the same ground; small
        // multiples draw each pane with its own projection, which one fit cannot explain and the
        // residual check below fails.
        let panes: BTreeSet<[u32; 2]> = located.iter().map(|(_, mark)| mark.pane).collect();
        let positions: Vec<[f64; 2]> = located
            .iter()
            .map(|(point, _)| [point.x, point.y])
            .collect();
        let own: Vec<Option<[f64; 2]>> = located
            .iter()
            .map(|(_, mark)| own_place(&mark.values, &latitude, &longitude))
            .collect();
        let own_pairs: Vec<([f64; 2], [f64; 2])> = own
            .iter()
            .zip(&positions)
            .filter_map(|(place, position)| place.map(|place| (place, *position)))
            .collect();
        let seed = projection::fit_pairs(&own_pairs);
        let (source, fit, places) = if own.iter().all(Option::is_some) {
            match seed {
                Ok(fit) => (
                    MapMarksSource::Selection,
                    fit,
                    own.into_iter().flatten().collect(),
                ),
                Err(message) => return invalid(format!("the marks' own places: {message}")),
            }
        } else {
            let points = match self.summary_places(worksheet, &latitude, &longitude)? {
                Ok(points) => points,
                Err(failure) => return Ok((Evidence::Failed(failure), 0.0)),
            };
            match projection::register(&points, &positions, seed.ok()) {
                Ok((fit, paired)) => (
                    MapMarksSource::SummaryData,
                    fit,
                    paired
                        .into_iter()
                        .map(|index| points[index])
                        .collect::<Vec<_>>(),
                ),
                Err(message) => return invalid(format!("the summary data's places: {message}")),
            }
        };
        let worst = places
            .iter()
            .zip(&positions)
            .map(|(&place, &position)| fit.residual(place, position))
            .fold(0.0, f64::max);
        if worst > MAP_RESIDUAL_PX {
            let from = match source {
                MapMarksSource::Selection => "the marks' own places",
                MapMarksSource::SummaryData => "the summary data's places, paired by position,",
            };
            let panes = if panes.len() > 1 {
                format!(
                    " (the marks lie in {} panes, which may each have their own)",
                    panes.len()
                )
            } else {
                String::new()
            };
            return invalid(format!(
                "a Web Mercator projection fitted to {from} misses a mark by {worst:.2} px (more \
                 than {MAP_RESIDUAL_PX}): the marks are not drawn where Tableau's coordinates put \
                 them by one projection{panes}"
            ));
        }
        let distinct: HashSet<(u64, u64)> = places
            .iter()
            .map(|[lon, lat]| (lon.to_bits(), lat.to_bits()))
            .collect();
        let positions: Vec<Point> = located.iter().map(|(point, _)| *point).collect();
        let worlds = drawn_worlds(&positions, fit.world(), inside);
        let shift = f64::from(worlds) * fit.world();
        let fit = projection::Fit {
            origin_x: fit.origin_x + shift,
            ..fit
        };
        let [west, north] = fit.invert([visible.x, visible.y]);
        let [east, south] = fit.invert([visible.x + visible.width, visible.y + visible.height]);
        let marks = located
            .iter()
            .zip(places)
            .map(|((point, mark), [lon, lat])| {
                let drawn = Point {
                    x: point.x + shift,
                    y: point.y,
                };
                MapMark {
                    tuple: mark.tuple,
                    pane: mark.pane,
                    layer: mark.layer,
                    x: drawn.x,
                    y: drawn.y,
                    in_view: inside(drawn),
                    lat,
                    lon,
                }
            })
            .collect();
        let map = Evidence::Captured(MapMarks {
            source,
            latitude_field: latitude.name,
            longitude_field: longitude.name,
            marks,
            projection: MapProjection {
                kind: "mercator".to_owned(),
                scale: fit.scale,
                origin_x: fit.origin_x,
                origin_y: fit.origin_y,
                zoom: round2(fit.zoom()),
                points: count(distinct.len()),
                max_residual_px: round2(worst),
                worlds,
                view: visible,
                extent: MapExtent {
                    west: round6(west),
                    south: round6(south),
                    east: round6(east),
                    north: round6(north),
                },
            },
        });
        Ok((map, shift))
    }

    /// The places of a worksheet's summary data rows that have a projectable latitude and
    /// longitude, as `[lon, lat]`. Fails when the data cannot be read, has more than
    /// [`IDENTIFY_LIMIT`] rows, or has no column for either field.
    fn summary_places(
        &self,
        worksheet: &str,
        latitude: &SpecField,
        longitude: &SpecField,
    ) -> Result<Result<Vec<[f64; 2]>, Failure>, OracleError> {
        let options = &self.session.options;
        let limit = IDENTIFY_LIMIT as u64;
        let args = json!({
            "worksheet": worksheet,
            "maxRows": limit,
            "pageRows": options.page_rows,
            "timeoutMs": timeout_ms(options.call_timeout),
            "deadlineMs": timeout_ms(options.read_deadline),
        });
        let value = match self.session.tab.run(
            "readWorksheet",
            args,
            options.read_deadline + options.call_timeout,
        )? {
            Outcome::Ok { value, .. } => value,
            Outcome::Failed(failure) => return Ok(Err(failure)),
        };
        let data = match payload::worksheet_data(value, Some(limit)) {
            DataCapture::Captured(data) => data,
            DataCapture::Failed(failure) => return Ok(Err(failure)),
        };
        if data.is_truncated() {
            return Ok(Err(Failure::new(
                FailureReason::RowCountLimited,
                format!(
                    "{} rows of summary data: the places of more than {IDENTIFY_LIMIT} are not read",
                    data.row_count
                ),
            )));
        }
        let column = |field: &SpecField| {
            data.columns.iter().position(|column| {
                same_field(field, &column.field_name, column.field_id.as_deref())
            })
        };
        let (Some(lat), Some(lon)) = (column(latitude), column(longitude)) else {
            return Ok(Err(Failure::new(
                FailureReason::InvalidResult,
                format!(
                    "the summary data has no column for the latitude `{}` or the longitude `{}`",
                    latitude.name, longitude.name
                ),
            )));
        };
        Ok(Ok(data
            .rows
            .iter()
            .filter_map(|row| Some([number(&row.get(lon)?.value)?, number(&row.get(lat)?.value)?]))
            .filter(|&place| projection::projectable(place))
            .collect()))
    }

    /// The marks cards of a worksheet's visual specification, each `(primitive type, names of
    /// the fields encoded on it)`, for telling which layers draw bars
    /// ([`hover::bar_layers`]); whether its columns hold an axis of bins
    /// ([`hover::binned_axis`]); and the field on the size of its marks, when the cards that
    /// encode one agree on it (a Gantt bar's length). When the specification cannot be read
    /// (Tableau fails it for some sheets), none of these and the failure.
    fn layer_cards(&self, worksheet: &str) -> Result<LayerCards, OracleError> {
        let timeout = self.session.options.call_timeout;
        let args = json!({ "worksheet": worksheet, "timeoutMs": timeout_ms(timeout) });
        let unread = |failure| {
            Ok(LayerCards {
                failure: Some(failure),
                ..LayerCards::default()
            })
        };
        let value = match self.session.tab.run("visualSpec", args, timeout)? {
            Outcome::Ok { value, .. } => value,
            Outcome::Failed(failure) => return unread(failure),
        };
        let spec = match payload::visual_spec(value, &mut Findings::default()) {
            Ok(spec) => spec,
            Err(message) => return unread(Failure::new(FailureReason::InvalidResult, message)),
        };
        let binned = hover::binned_axis(&spec.column_fields);
        let geographic = geographic(&spec);
        let map_axes = spec
            .row_fields
            .last()
            .cloned()
            .zip(spec.column_fields.last().cloned());
        let mut sizes: Vec<String> = spec
            .marks
            .iter()
            .flat_map(|card| &card.encodings)
            .filter(|encoding| encoding.channel == "size")
            .filter_map(|encoding| encoding.field.as_ref().map(|field| field.name.clone()))
            .collect();
        sizes.sort();
        sizes.dedup();
        let size_field = match sizes.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        };
        let cards = spec
            .marks
            .into_iter()
            .map(|card| {
                let fields = card
                    .encodings
                    .into_iter()
                    .filter_map(|encoding| encoding.field.map(|field| field.name))
                    .collect();
                (card.primitive_type, fields)
            })
            .collect();
        Ok(LayerCards {
            cards,
            binned,
            size_field,
            geographic,
            map_axes,
            failure: None,
        })
    }

    /// Marks as maps the viz zones whose page shows nothing of a map (no basemap, scale bar or
    /// attribution: a map whose author turned the background off) while their worksheet's
    /// visual specification places the marks by geography. Each worksheet is asked once per
    /// run; one whose specification Tableau cannot give stays as the page read it, and so does
    /// a map on latitude and longitude fields of the workbook's own (not recognised).
    fn complete_maps(
        &self,
        zones: &[Zone],
        axes: &mut Evidence<Vec<VizAxes>>,
    ) -> Result<(), OracleError> {
        let Evidence::Captured(axes) = axes else {
            return Ok(());
        };
        for viz in axes
            .iter_mut()
            .filter(|viz| viz.map.is_none() && !viz.image_tiles)
        {
            let Some(worksheet) = zones
                .iter()
                .find(|zone| zone.id == viz.zone)
                .and_then(|zone| zone.worksheet.as_deref())
            else {
                continue;
            };
            let cached = self.geographic.borrow().get(worksheet).copied();
            let geographic = match cached {
                Some(known) => known,
                None => {
                    let known = self.layer_cards(worksheet)?.geographic;
                    self.geographic
                        .borrow_mut()
                        .insert(worksheet.to_owned(), known);
                    known
                }
            };
            if geographic {
                viz.map = Some(MapView::default());
            }
        }
        Ok(())
    }

    /// Tableau's scene of a worksheet (every mark's tuple id, pane and position in the view)
    /// and where the zone's view is in the frame. A scene without marks counts as unread, so
    /// that the canvas is looked at instead.
    fn scene(
        &self,
        frame: &Frame<'_>,
        zone: &Zone,
        worksheet: &str,
    ) -> Result<Result<(Vec<SceneMark>, ViewRect), Failure>, OracleError> {
        let timeout = self.session.options.call_timeout;
        let args = json!({ "worksheet": worksheet, "timeoutMs": timeout_ms(timeout) });
        let value = match self.session.tab.run("scene", args, timeout)? {
            Outcome::Ok { value, .. } => value,
            Outcome::Failed(failure) => return Ok(Err(failure)),
        };
        let scene: Scene = attempt!(
            payload::decode("scene", value)
                .map_err(|message| Failure::new(FailureReason::InvalidResult, message))
        );
        if scene.marks.is_empty() {
            return Ok(Err(Failure::new(
                FailureReason::InvalidResult,
                "Tableau's scene lists no marks",
            )));
        }
        let view = attempt!(frame.call("viewRect", &json!({ "zone": zone.id }), timeout));
        if view.is_null() {
            return Ok(Err(Failure::new(
                FailureReason::InvalidResult,
                "the zone shows no view (`.tab-tvView`) on screen",
            )));
        }
        let view: ViewRect = attempt!(
            payload::decode("viewRect", view)
                .map_err(|message| Failure::new(FailureReason::InvalidResult, message))
        );
        Ok(Ok((scene.marks, view)))
    }

    /// Every viz zone's hover plan. Reading the marks' values selects them, which can fire the
    /// dashboard's actions. The zones are read one after another and the sheet's signature
    /// compared once at the end, as a selection cleared normally undoes its action; when it
    /// moved, the state is restored and the zones are read again, each checked and restored on
    /// its own. A state that cannot be restored fails the sheet's tooltips.
    fn plan_zones(
        &self,
        frame: &Frame<'_>,
        zones: &[&Zone],
        shown: &Shown<'_>,
        maps: &HashSet<i64>,
    ) -> Result<Result<Vec<Planned>, Failure>, OracleError> {
        if shown.story_point.is_some() {
            // An action that leaves a story (to the dashboard its target is on) cannot be undone
            // reliably: shown again, the story point stays undrawn and every later point times
            // out. So a story point's marks are hovered without their values.
            let mut check = Check::Unreadable(Failure::new(
                FailureReason::StoryContained,
                "a story point's marks are not selected to read their values: an action that \
                 leaves the story leaves its later points unreadable",
            ));
            return self.plan_each(frame, zones, shown, maps, &mut check);
        }
        let before = match self.signature()? {
            Ok(signature) => signature,
            Err(failure) => {
                let mut check = Check::Unreadable(failure);
                return self.plan_each(frame, zones, shown, maps, &mut check);
            }
        };
        let planned = self.plan_each(frame, zones, shown, maps, &mut Check::AtEnd)?;
        let after = self.signature()?;
        if after
            .as_deref()
            .is_ok_and(|after| matches_known(&before, after))
        {
            return Ok(planned);
        }
        let what = match &after {
            Ok(after) => signature_difference(&before, after),
            Err(failure) => format!("the view cannot be read again: {failure}"),
        };
        self.session.progress(&format!(
            "    reading mark values moved the view ({what}); restoring, then zone by zone"
        ));
        // One budget for restoring and for reading zone by zone: on a starved page every
        // reading and every revert can run to its time limit, and retries multiply them.
        let deadline = Instant::now() + RESTORE_BUDGET;
        // The restored view becomes the baseline: it is `before` on every line `before` read,
        // and it also has the worksheets whose first reading timed out.
        let before = match self.restore_to(frame, shown, &before, deadline, MARK_VALUES)? {
            Ok(restored) => restored,
            Err(failure) => return Ok(Err(failure)),
        };
        let mut check = Check::EachZone(before, deadline);
        let mut planned = Vec::with_capacity(zones.len());
        for zone in zones {
            // Each zone's reading can cost a restore; past the budget, the zones left are
            // hovered without their values.
            if matches!(check, Check::EachZone(..)) && Instant::now() >= deadline {
                check = Check::Unreadable(Failure::new(
                    FailureReason::Timeout,
                    format!(
                        "reading the marks' values moved the view, and restoring it zone by \
                         zone took more than {} s: the zones left are hovered without values",
                        RESTORE_BUDGET.as_secs()
                    ),
                ));
            }
            planned.push(attempt!(
                self.hover_targets(frame, zone, shown, maps, &mut check)?
            ));
        }
        Ok(Ok(planned))
    }

    fn plan_each(
        &self,
        frame: &Frame<'_>,
        zones: &[&Zone],
        shown: &Shown<'_>,
        maps: &HashSet<i64>,
        check: &mut Check,
    ) -> Result<Result<Vec<Planned>, Failure>, OracleError> {
        let mut planned = Vec::with_capacity(zones.len());
        for zone in zones {
            planned.push(attempt!(
                self.hover_targets(frame, zone, shown, maps, check)?
            ));
        }
        Ok(Ok(planned))
    }

    /// Restores the scenario's state and checks that the sheet's signature is `before` again
    /// (on every line `before` read: see [`matches_known`]); returns the restored signature.
    /// Retries (of a revert that timed out, of readings) stop at `deadline`.
    fn restore_to(
        &self,
        frame: &Frame<'_>,
        shown: &Shown<'_>,
        before: &str,
        deadline: Instant,
        cause: &str,
    ) -> Result<Result<String, Failure>, OracleError> {
        let mut restored = self.restore(frame, shown)?;
        // On a saturated machine Tableau can miss a call's time limit once (a revert, the
        // parameters); that says nothing about the state, so the restore is tried once more.
        if matches!(&restored, Err(failure) if failure.reason == FailureReason::Timeout)
            && Instant::now() < deadline
        {
            restored = self.restore(frame, shown)?;
        }
        if let Err(failure) = restored {
            return Ok(Err(Failure::new(
                FailureReason::ResetFailed,
                format!("{cause} changed the view, and restoring it failed: {failure}"),
            )));
        }
        // Tableau can still be redrawing after a revert (marks moving to their place), so the
        // view is read again a few times before it is called unrestored.
        let mut after = self.signature_until(Some(deadline))?;
        let restored = |after: &Result<String, Failure>| {
            after
                .as_deref()
                .is_ok_and(|after| matches_known(before, after))
        };
        for _ in 1..RESTORE_READS {
            if restored(&after) || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(self.session.options.settle);
            after = self.signature_until(Some(deadline))?;
        }
        // A story point that was left and shown again draws its worksheets anew, and can still
        // be empty after those reads: while that is the only difference, the view is given up to
        // the call timeout to draw.
        let started = Instant::now();
        while let Ok(text) = &after
            && !matches_known(before, text)
            && only_undrawn(before, text)
            && started.elapsed() < self.session.options.call_timeout
            && Instant::now() < deadline
        {
            std::thread::sleep(self.session.options.settle);
            after = self.signature_until(Some(deadline))?;
        }
        match after {
            Ok(after) if matches_known(before, &after) => Ok(Ok(after)),
            after => {
                let what = match &after {
                    Ok(after) => signature_difference(before, after),
                    Err(failure) => format!("the view cannot be read again: {failure}"),
                };
                Ok(Err(Failure::new(
                    FailureReason::ResetFailed,
                    format!("{cause} changed the view, and it was not restored: {what}"),
                )))
            }
        }
    }

    /// The values of the marks with these tuple ids, read by selecting them; with
    /// [`Check::EachZone`], the sheet's signature is compared afterwards and the state restored
    /// when it moved.
    fn identify(
        &self,
        frame: &Frame<'_>,
        worksheet: &str,
        tuples: &[u64],
        shown: &Shown<'_>,
        check: &Check,
    ) -> Result<Identity, OracleError> {
        let timeout = self.session.options.call_timeout;
        let args =
            json!({ "worksheet": worksheet, "tuples": tuples, "timeoutMs": timeout_ms(timeout) });
        let outcome = self.session.tab.run("identify", args, timeout * 3)?;
        if let Check::EachZone(before, deadline) = check
            && !self
                .signature_until(Some(*deadline))?
                .as_deref()
                .is_ok_and(|now| matches_known(before, now))
            && let Err(failure) = self.restore_to(frame, shown, before, *deadline, MARK_VALUES)?
        {
            return Ok(Identity::Unrestored(failure));
        }
        let value = match outcome {
            Outcome::Ok { value, .. } => value,
            Outcome::Failed(failure) => return Ok(Identity::Failed(failure)),
        };
        Ok(identity_of(tuples, value))
    }

    /// Closes the error dialogs that a scene the server could not give leaves over the view:
    /// while one is open, no hover shows a tooltip.
    fn dismiss_errors(&self, frame: &Frame<'_>) {
        let closed = frame
            .call(
                "dismissErrors",
                &json!({}),
                self.session.options.call_timeout,
            )
            .ok()
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        if closed > 0 {
            self.session.progress(&format!(
                "    closed {closed} server error dialog(s) left by unreadable scenes"
            ));
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// What the sheet on screen shows, as the page script fingerprints it. A reading in which
    /// Tableau did not answer in time (a scene or the parameters) says nothing about the view, so
    /// it is taken again, a settle apart, and kept only when Tableau keeps not answering.
    fn signature(&self) -> Result<Result<String, Failure>, OracleError> {
        self.signature_until(None)
    }

    /// [`Self::signature`], taken again only until `deadline`.
    fn signature_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<Result<String, Failure>, OracleError> {
        let mut reading = self.read_signature()?;
        for _ in 1..RESTORE_READS {
            let timed_out = match &reading {
                Ok(text) => text.lines().any(|line| line.ends_with(": error timeout")),
                Err(failure) => failure.reason == FailureReason::Timeout,
            };
            if !timed_out || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break;
            }
            std::thread::sleep(self.session.options.settle);
            reading = self.read_signature()?;
        }
        Ok(reading)
    }

    fn read_signature(&self) -> Result<Result<String, Failure>, OracleError> {
        let timeout = self.session.options.call_timeout;
        let args = json!({ "timeoutMs": timeout_ms(timeout) });
        Ok(
            match self.session.tab.run("signature", args, timeout * 2)? {
                Outcome::Ok { value, .. } => value["signature"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        Failure::new(
                            FailureReason::InvalidResult,
                            "the signature is not a string",
                        )
                    }),
                Outcome::Failed(failure) => Err(failure),
            },
        )
    }

    /// Puts the sheet back in the scenario's state: Tableau's revert, the scenario's steps,
    /// the sheet and its story point.
    fn restore(
        &self,
        frame: &Frame<'_>,
        shown: &Shown<'_>,
    ) -> Result<Result<(), Failure>, OracleError> {
        let activation = self.session.options.activation_timeout;
        let tab = &self.session.tab;
        let args = json!({ "sheet": shown.name, "timeoutMs": timeout_ms(activation) });
        if let Outcome::Failed(failure) = tab.run("reset", args, activation * 2)? {
            return Ok(Err(failure));
        }
        if let Some(failure) = self.session.apply_steps(shown.scenario)?.failure {
            return Ok(Err(failure));
        }
        let args = json!({ "name": shown.name, "timeoutMs": timeout_ms(activation) });
        if let Outcome::Failed(failure) = tab.run("activateSheet", args, activation)? {
            return Ok(Err(failure));
        }
        if let Some(point) = &shown.story_point {
            let args = json!({ "index": point.index, "timeoutMs": timeout_ms(activation) });
            if let Outcome::Failed(failure) = tab.run("activateStoryPoint", args, activation)? {
                return Ok(Err(failure));
            }
        }
        std::thread::sleep(self.session.options.settle);
        Ok(frame.wait_rendered())
    }

    /// The points the reader's `function` (`markPoints` or `totalPoints`) proposes in a zone.
    fn points(
        &self,
        frame: &Frame<'_>,
        function: &str,
        zone: &Zone,
        budget: u32,
    ) -> Result<Vec<Point>, Failure> {
        let timeout = self.session.options.call_timeout;
        let args = json!({ "zone": zone.id, "budget": budget });
        serde_json::from_value(frame.call(function, &args, timeout)?)
            .map_err(|error| Failure::new(FailureReason::InvalidResult, error.to_string()))
    }

    /// The donut holes the reader's `holes` finds at `centres` (frame coordinates, one per pie).
    fn holes(
        &self,
        frame: &Frame<'_>,
        zone: &Zone,
        centres: &[Point],
    ) -> Result<Vec<FoundHole>, Failure> {
        let timeout = self.session.options.call_timeout;
        let args = json!({ "zone": zone.id, "centres": centres });
        serde_json::from_value(frame.call("holes", &args, timeout)?)
            .map_err(|error| Failure::new(FailureReason::InvalidResult, error.to_string()))
    }

    /// Hovers one point (frame coordinates): the tooltip shown, if any, and the cursor the page
    /// showed there; then moves off and lets the tooltip close, so that the next hover does not
    /// read this one. A miss records the zone on top at the point when it is not `zone`. With
    /// `vit`, a viz in a tooltip whose lines are not among `known` is photographed while it is
    /// on screen.
    fn hover(
        &self,
        frame: &Frame<'_>,
        zone: i64,
        bounds: Rect,
        point: Point,
        known: &[TooltipSample],
        vit: Option<&VitShots<'_>>,
    ) -> Result<Result<Hit, Failure>, OracleError> {
        let timeout = self.session.options.call_timeout;
        attempt!(self.mouse(Point {
            x: frame.offset.x + point.x,
            y: frame.offset.y + point.y,
        }));
        let deadline = Instant::now() + self.evidence.tooltip_wait;
        let mut viz_deadline = None;
        let mut shown = Value::Null;
        let tip = loop {
            std::thread::sleep(TOOLTIP_POLL);
            let value = attempt!(frame.call("tooltip", &json!({}), timeout));
            if value.is_null() {
                // A tooltip that closed while its viz loaded is read as it last was.
                if !shown.is_null() || Instant::now() >= deadline {
                    break shown;
                }
                continue;
            }
            if value["vizPending"].as_bool() == Some(true)
                && Instant::now() < *viz_deadline.get_or_insert_with(|| Instant::now() + VIZ_WAIT)
            {
                shown = value;
                continue;
            }
            break value;
        };
        let at = attempt!(frame.call("cursorAt", &json!({ "x": point.x, "y": point.y }), timeout));
        let cursor = at["cursor"].as_str().map(str::to_owned);
        if tip.is_null() {
            let on_top = at["zone"].as_i64();
            let (outcome, covered_by) = if cursor.as_deref() == Some("pointer") {
                (HoverOutcome::NoTooltip, None)
            } else {
                (HoverOutcome::Missed, on_top.filter(|&id| id != zone))
            };
            return Ok(Ok(Hit {
                outcome,
                cursor,
                covered_by,
                sample: None,
            }));
        }
        let mut sample = attempt!(tooltip_sample(&tip, point, bounds));
        if let Some(shots) = vit
            && let Some(viz) = &mut sample.viz
            && !known.iter().any(|seen| seen.lines == sample.lines)
        {
            let tip_rect = tip_rect(&tip);
            let clip = Rect {
                x: tip_rect.x + viz.rect.x,
                y: tip_rect.y + viz.rect.y,
                width: viz.rect.width,
                height: viz.rect.height,
            };
            let name = format!("{}{:02}.png", shots.prefix, known.len());
            viz.image = Some(match self.stable_clip(frame, clip)? {
                Ok(bytes) => write_png(&bytes, shots.target, &name)?,
                Err(failure) => Evidence::Failed(failure),
            });
        }
        attempt!(self.mouse(Point { x: 0.0, y: 0.0 }));
        attempt!(self.tooltip_closed(frame));
        Ok(Ok(Hit {
            outcome: HoverOutcome::Shown,
            cursor,
            covered_by: None,
            sample: Some(sample),
        }))
    }

    /// Waits, up to the tooltip wait, for no tooltip to be open.
    fn tooltip_closed(&self, frame: &Frame<'_>) -> Result<(), Failure> {
        let timeout = self.session.options.call_timeout;
        let deadline = Instant::now() + self.evidence.tooltip_wait;
        while Instant::now() < deadline && !frame.call("tooltip", &json!({}), timeout)?.is_null() {
            std::thread::sleep(TOOLTIP_POLL);
        }
        Ok(())
    }

    fn mouse(&self, point: Point) -> Result<(), Failure> {
        let params = json!({ "type": "mouseMoved", "x": point.x, "y": point.y });
        self.session
            .tab
            .call(
                "Input.dispatchMouseEvent",
                params,
                self.session.options.call_timeout,
            )
            .map(|_| ())
            .map_err(|error| Failure::new(FailureReason::ApiError, error.to_string()))
    }
}

/// A zone's hover plan, the marks it hovers in order, and a map's marks placed on the ground
/// (frame coordinates until `zone_tooltips` makes them relative to the sheet).
type Planned = (HoverPlan, Vec<HoverTarget>, Option<Evidence<MapMarks>>);

/// The view's frame, attached as its own DevTools session, with the reader loaded.
pub(super) struct Frame<'a> {
    tab: &'a Tab,
    session_id: String,
    /// The frame's top-left corner in the page.
    pub(super) offset: Point,
}

impl<'a> Frame<'a> {
    /// Attaches to the view's frame. Auto-attach is turned off and on again so that the frame
    /// is reported even after a reload replaced it.
    pub(super) fn attach(tab: &'a Tab, ratio: f64) -> Result<Self, Failure> {
        let frame = Self::attach_bare(tab)?;
        frame.evaluate(EVIDENCE_JS, ATTACH_TIMEOUT)?;
        // Every pixel measure assumes the frame renders at the requested device pixel ratio; a
        // browser started without it renders the view at the screen's.
        let rendered = frame.evaluate("devicePixelRatio", ATTACH_TIMEOUT)?.as_f64();
        if rendered.is_none_or(|rendered| (rendered - ratio).abs() > 0.01) {
            return Err(Failure::new(
                FailureReason::InvalidResult,
                format!(
                    "the view renders at device pixel ratio {rendered:?}, not the {ratio} requested; start the browser with --force-device-scale-factor={ratio}"
                ),
            ));
        }
        Ok(frame)
    }

    /// Attaches to the view's frame without loading the evidence reader.
    pub(super) fn attach_bare(tab: &'a Tab) -> Result<Self, Failure> {
        let cdp = tab.cdp();
        let page = tab.session_id();
        let api = |error: CdpError| Failure::new(FailureReason::ApiError, error.to_string());
        let attached = cdp.subscribe(Some(page), "Target.attachedToTarget");
        let off = json!({ "autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true });
        tab.call("Target.setAutoAttach", off, ATTACH_TIMEOUT)
            .map_err(api)?;
        // With a forced time zone, frames start paused until the zone watcher has set it.
        let paused = tab.pauses_new_frames();
        let on = json!({ "autoAttach": true, "waitForDebuggerOnStart": paused, "flatten": true });
        tab.call("Target.setAutoAttach", on, ATTACH_TIMEOUT)
            .map_err(api)?;
        let deadline = Instant::now() + ATTACH_TIMEOUT;
        let session_id = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let Some(event) = attached.next(remaining) else {
                return Err(Failure::new(
                    FailureReason::Timeout,
                    "the view's frame was not reported by auto-attach",
                ));
            };
            if event["targetInfo"]["type"] == "iframe"
                && let Some(id) = event["sessionId"].as_str()
            {
                break id.to_owned();
            }
        };
        let offset = frame_offset(tab).map_err(api)??;
        Ok(Self {
            tab,
            session_id,
            offset,
        })
    }

    /// Reads the frame's position in the page again (after the page scrolled).
    pub(super) fn relocate(&mut self) -> Result<(), Failure> {
        self.offset = frame_offset(self.tab)
            .map_err(|error| Failure::new(FailureReason::ApiError, error.to_string()))??;
        Ok(())
    }

    /// Waits until the sheet's zones are laid out and stop moving.
    pub(super) fn wait_rendered(&self) -> Result<(), Failure> {
        let deadline = Instant::now() + RENDER_TIMEOUT;
        let mut last = Value::Null;
        loop {
            let bounds = self.call("bounds", &json!({}), ATTACH_TIMEOUT)?;
            if !bounds.is_null() && bounds == last {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Failure::new(
                    FailureReason::Timeout,
                    "the sheet's zones did not settle",
                ));
            }
            last = bounds;
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// Calls `window.__rfmEvidence[function](args)` in the frame.
    pub(super) fn call(
        &self,
        function: &str,
        args: &Value,
        timeout: Duration,
    ) -> Result<Value, Failure> {
        self.evaluate(
            &format!("window.__rfmEvidence[{}]({args})", json!(function)),
            timeout,
        )
    }

    pub(super) fn evaluate(&self, expression: &str, timeout: Duration) -> Result<Value, Failure> {
        // Awaited so that a page function may wait (opening a drop-down); a plain value is
        // returned as is.
        let params =
            json!({ "expression": expression, "returnByValue": true, "awaitPromise": true });
        let result = self
            .tab
            .cdp()
            .call(Some(&self.session_id), "Runtime.evaluate", params, timeout)
            .map_err(|error| match error {
                CdpError::Timeout { .. } => Failure::new(FailureReason::Timeout, error.to_string()),
                _ => Failure::new(FailureReason::ApiError, error.to_string()),
            })?;
        if let Some(exception) = result.get("exceptionDetails") {
            let description = exception["exception"]["description"]
                .as_str()
                .or_else(|| exception["text"].as_str())
                .unwrap_or("unknown exception");
            return Err(Failure::new(FailureReason::InvalidResult, description));
        }
        Ok(result["result"]["value"].clone())
    }
}

impl Drop for Frame<'_> {
    fn drop(&mut self) {
        let _ = self.tab.cdp().call(
            None,
            "Target.detachFromTarget",
            json!({ "sessionId": self.session_id }),
            Duration::from_secs(5),
        );
    }
}

/// The frame's top-left corner in the page, read from the host page.
fn frame_offset(tab: &Tab) -> Result<Result<Point, Failure>, CdpError> {
    let offset = tab.call(
        "Runtime.evaluate",
        json!({ "expression": FRAME_OFFSET_JS, "returnByValue": true }),
        ATTACH_TIMEOUT,
    )?;
    Ok(serde_json::from_value(offset["result"]["value"].clone())
        .map_err(|error| Failure::new(FailureReason::InvalidResult, error.to_string())))
}

/// Where the view's frame is in the host page.
const FRAME_OFFSET_JS: &str = "(() => {
  const viz = document.querySelector('tableau-viz');
  const frame = (viz && (viz.querySelector('iframe') || (viz.shadowRoot && viz.shadowRoot.querySelector('iframe'))))
    || document.querySelector('iframe') || viz;
  const r = frame.getBoundingClientRect();
  return { x: r.left + (frame.clientLeft || 0), y: r.top + (frame.clientTop || 0) };
})()";

/// Gives the view's frame the host page's focus, so that key presses reach it.
const FOCUS_FRAME_JS: &str = "(() => {
  const viz = document.querySelector('tableau-viz');
  const frame = (viz && (viz.querySelector('iframe') || (viz.shadowRoot && viz.shadowRoot.querySelector('iframe'))))
    || document.querySelector('iframe');
  if (frame) frame.focus();
  return !!frame;
})()";

/// Whether a control is a single-value slider over a categorical filter's members, whose stops
/// are stepped ([`Control::stops`]).
fn steppable(control: &Control) -> bool {
    control.kind == ControlKind::Filter
        && control.mode == ControlMode::Slider
        && control.slider_value.is_some()
        && control
            .classes
            .iter()
            .any(|class| class == "CategoricalFilter")
}

/// A key that moves a slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SliderKey {
    Home,
    Left,
    Right,
}

impl SliderKey {
    /// The key's DOM name and Windows virtual key code.
    const fn code(self) -> (&'static str, u32) {
        match self {
            Self::Home => ("Home", 36),
            Self::Left => ("ArrowLeft", 37),
            Self::Right => ("ArrowRight", 39),
        }
    }
}

/// The shorter way from the stop a slider is on (`now`) back to `start`: Home and that many
/// presses right, or that many presses left; from before `start`, that many presses right.
fn return_path(start: i64, min: i64, now: i64) -> (SliderKey, i64) {
    if now < start {
        return (SliderKey::Right, start - now);
    }
    let from_home = start - min;
    let from_end = now - start;
    if from_home + 1 < from_end {
        (SliderKey::Home, from_home)
    } else {
        (SliderKey::Left, from_end)
    }
}

/// What `sliderAt` reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SliderReading {
    now: i64,
    min: i64,
    max: i64,
    label: Option<String>,
    readout: Option<String>,
    focused: bool,
    busy: bool,
}

impl SliderReading {
    /// On stop `target`, with Tableau done applying it and the readout, when printed, saying
    /// what the handle names.
    fn settled_on(&self, target: i64) -> bool {
        self.now == target
            && !self.busy
            && self.label.is_some()
            && self
                .readout
                .as_ref()
                .is_none_or(|readout| Some(readout) == self.label.as_ref())
    }
}

/// What `read` returns.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireRead {
    bounds: Option<Rect>,
    #[serde(default)]
    view_error: Option<String>,
    #[serde(default)]
    zones: Vec<Zone>,
    texts: Option<Evidence<Vec<TextBlock>>>,
    legends: Option<Evidence<Vec<Legend>>>,
    controls: Option<Evidence<Vec<Control>>>,
    axes: Option<Evidence<Vec<VizAxes>>>,
    panes: Option<Evidence<Vec<PaneInventory>>>,
    fonts: Option<Evidence<Vec<String>>>,
    custom_shapes: Option<Evidence<WireSheetShapes>>,
    labels: Option<Evidence<labels::WireLabels>>,
    order: Option<Evidence<order::WireOrder>>,
}

/// The reader's `customShapes`: the visible zones' images, and how many images Tableau had
/// loaded in its session when it was read.
#[derive(Debug, Deserialize)]
struct WireSheetShapes {
    zones: Vec<WireZoneShapes>,
    loaded: usize,
}

/// One zone's custom shapes as the reader returns them (`customShapes`): the images as base64.
#[derive(Debug, Deserialize)]
struct WireZoneShapes {
    zone: i64,
    shapes: Vec<WireShape>,
}

#[derive(Debug, Deserialize)]
struct WireShape {
    image: String,
}

/// What the frame knows of one viz zone's panes (`paneInventory` in the reader).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaneInventory {
    zone: i64,
    /// The panes' rectangle, relative to the sheet.
    pane: Option<Rect>,
    /// Canvases that paint anything.
    painted: u32,
    /// A painting canvas extends beyond the panes' rectangle.
    clipped: bool,
    /// The panes scroll: part of the marks is off screen.
    scrolls: bool,
    /// The panes are server-rendered image tiles, not canvases.
    image_tiles: bool,
    /// The main colours painted on the canvases (at least 5% of the painted pixels).
    #[serde(default)]
    colours: Vec<PaneColour>,
}

#[derive(Debug, Clone, Deserialize)]
struct PaneColour {
    color: String,
    share: f64,
}

/// How far (CIE ΔE) a colour the canvases paint may be from every colour counted on the marks
/// screenshot before the screenshot is judged to have missed it. Wider than the comparison's
/// tolerance: the canvas colours are means of 5-bit buckets.
const CROSS_CHECK_DELTA_E: f64 = 10.0;

/// Counts one zone's colours on the marks screenshot and judges the count's coverage.
fn zone_colours(image: &Image, pane: &PaneInventory) -> MarkColours {
    let none = |reason: &str| MarkColours {
        zone: pane.zone,
        opaque_pixels: 0,
        colours: Vec::new(),
        source: ColourSource::Screenshot,
        plot: pane.pane,
        coverage: Some(ColourCoverage {
            status: CoverageStatus::None,
            reasons: vec![reason.to_owned()],
        }),
        marks: Vec::new(),
        guides: Vec::new(),
    };
    if pane.image_tiles {
        return none("the panes are server-rendered image tiles");
    }
    let Some(rect) = pane.pane else {
        return none("the panes were not found");
    };
    if pane.painted == 0 {
        return none("no canvas paints anything");
    }
    let mut colours = histogram(image, pane.zone, &rect);
    let mut reasons = Vec::new();
    if pane.scrolls {
        reasons.push("the panes scroll: marks off screen were not counted".to_owned());
    }
    if pane.clipped {
        reasons.push("a canvas extends beyond the panes' rectangle".to_owned());
    }
    let counted: Vec<Rgb> = colours
        .marks
        .iter()
        .chain(&colours.guides)
        .filter_map(|cluster| Rgb::parse(&cluster.color))
        .collect();
    for painted in &pane.colours {
        let Some(colour) = Rgb::parse(&painted.color) else {
            continue;
        };
        if !counted
            .iter()
            .any(|other| colour.delta_e(*other) <= CROSS_CHECK_DELTA_E)
        {
            reasons.push(format!(
                "the canvases paint {} ({:.0}% of their pixels), which the screenshot did not count",
                painted.color,
                painted.share * 100.0
            ));
        }
    }
    if !reasons.is_empty() {
        colours.coverage = Some(ColourCoverage {
            status: CoverageStatus::Partial,
            reasons,
        });
    }
    colours
}

/// Share of a zone's panes that another zone's panes may cover before the pixels there can no
/// longer be said to be the zone's own. Above a border's width, well below any real overlap.
const OVERLAP_SHARE: f64 = 0.05;

/// Marks as partial every counted zone whose panes overlap another zone's: the screenshot shows
/// one of them on top (a worksheet swapped for another in the same place, a floating chart over
/// another), so the pixels there cannot be attributed to either.
fn mark_overlaps(zones: &mut [MarkColours]) {
    let counted = |zone: &MarkColours| {
        zone.coverage
            .as_ref()
            .is_none_or(|coverage| coverage.status != CoverageStatus::None)
    };
    let plots: Vec<(i64, Rect)> = zones
        .iter()
        .filter(|zone| counted(zone))
        .filter_map(|zone| Some((zone.zone, zone.plot?)))
        .collect();
    for zone in zones.iter_mut().filter(|zone| counted(zone)) {
        let Some(plot) = zone.plot else {
            continue;
        };
        let area = plot.width * plot.height;
        for (other, rect) in &plots {
            if *other == zone.zone || area <= 0.0 {
                continue;
            }
            let shared = (plot.x + plot.width).min(rect.x + rect.width) - plot.x.max(rect.x);
            let tall = (plot.y + plot.height).min(rect.y + rect.height) - plot.y.max(rect.y);
            if shared <= 0.0 || tall <= 0.0 || shared * tall <= area * OVERLAP_SHARE {
                continue;
            }
            let reason =
                format!("the panes overlap zone {other}'s: the pixels there cannot be told apart");
            let coverage = zone.coverage.get_or_insert_with(ColourCoverage::complete);
            coverage.status = CoverageStatus::Partial;
            if !coverage.reasons.contains(&reason) {
                coverage.reasons.push(reason);
            }
        }
    }
}

/// Counts the mark colours of every zone again from the marks screenshots stored beside an
/// evidence document (`dir` is the directory its screenshot paths are relative to), keeping
/// each zone's coverage: what a newer [`histogram`] would have counted at capture time, without
/// a browser. Zones counted on canvases (legacy captures), zones whose coverage is none and
/// sheets without a marks screenshot are left as they are. Returns how many zones were counted.
///
/// # Errors
///
/// A stored marks screenshot that cannot be read or decoded.
pub fn recount_mark_colours(
    evidence: &mut EvidenceCapture,
    dir: &std::path::Path,
) -> Result<usize, OracleError> {
    let mut counted = 0;
    for sheet in evidence
        .scenarios
        .iter_mut()
        .flat_map(|scenario| scenario.sheets.iter_mut())
    {
        counted += recount_sheet(sheet, dir)?;
    }
    Ok(counted)
}

/// [`recount_mark_colours`] as a gate needs it, so that the histograms it compares are always
/// those of the comparison it runs: a sheet whose stored marks screenshot cannot be read or
/// decoded has its mark colours recorded as failed with the reason (its zones are then not
/// evaluable), and the other sheets are counted. Returns how many zones were counted.
pub fn recount_mark_colours_per_sheet(
    evidence: &mut EvidenceCapture,
    dir: &std::path::Path,
) -> usize {
    let mut counted = 0;
    for sheet in evidence
        .scenarios
        .iter_mut()
        .flat_map(|scenario| scenario.sheets.iter_mut())
    {
        match recount_sheet(sheet, dir) {
            Ok(zones) => counted += zones,
            Err(error) => {
                sheet.mark_colours = Some(Evidence::Failed(Failure::new(
                    FailureReason::InvalidResult,
                    format!("the mark colours could not be counted again: {error}"),
                )));
            }
        }
    }
    counted
}

/// [`recount_mark_colours`] for one sheet.
fn recount_sheet(sheet: &mut SheetEvidence, dir: &std::path::Path) -> Result<usize, OracleError> {
    let Some(file) = sheet
        .marks_screenshot
        .as_ref()
        .and_then(|shot| shot.captured())
        .map(|shot| dir.join(&shot.file))
    else {
        return Ok(0);
    };
    let Some(Evidence::Captured(zones)) = sheet.mark_colours.as_mut() else {
        return Ok(0);
    };
    let bytes = std::fs::read(&file).map_err(|error| OracleError::Read {
        path: file.clone(),
        message: error.to_string(),
    })?;
    let image = Image::decode_png(&bytes).map_err(|error| OracleError::Read {
        path: file.clone(),
        message: error.to_string(),
    })?;
    let mut counted = 0;
    for zone in zones.iter_mut() {
        let status = zone.coverage.as_ref().map(|coverage| coverage.status);
        let (Some(plot), ColourSource::Screenshot) = (zone.plot, zone.source) else {
            continue;
        };
        if status == Some(CoverageStatus::None) {
            continue;
        }
        let coverage = zone.coverage.take();
        *zone = histogram(&image, zone.zone, &plot);
        zone.coverage = coverage;
        counted += 1;
    }
    mark_overlaps(zones);
    Ok(counted)
}

/// Writes a PNG beside the evidence and describes it.
fn write_png(
    bytes: &[u8],
    target: &ScreenshotTarget,
    name: &str,
) -> Result<Evidence<Screenshot>, OracleError> {
    let Some((width, height)) = png_size(bytes) else {
        return Ok(Evidence::Failed(Failure::new(
            FailureReason::InvalidResult,
            "the screenshot is not a PNG",
        )));
    };
    let path = target.dir.join(name);
    std::fs::write(&path, bytes).map_err(|source| OracleError::Io { path, source })?;
    Ok(Evidence::Captured(Screenshot {
        file: format!("{}{name}", target.reference_prefix),
        width,
        height,
        sha256: hex(&Sha256::digest(bytes)),
    }))
}

/// Makes the host page around the view's frame transparent (`true`) or restores it (`false`).
const TRANSPARENT_PAGE_JS: &str = "(on) => {
  const old = document.getElementById('rfm-transparent');
  if (old) old.remove();
  if (!on) return true;
  const style = document.createElement('style');
  style.id = 'rfm-transparent';
  style.textContent = 'html, body, tableau-viz, iframe { background: transparent !important; }';
  document.head.appendChild(style);
  return true;
}";

/// A decoded `read` result; sections are present whenever `bounds` is.
#[derive(Debug)]
struct Read {
    bounds: Option<Rect>,
    view_error: Option<String>,
    zones: Vec<Zone>,
    texts: Evidence<Vec<TextBlock>>,
    legends: Evidence<Vec<Legend>>,
    controls: Evidence<Vec<Control>>,
    axes: Evidence<Vec<VizAxes>>,
    panes: Evidence<Vec<PaneInventory>>,
    fonts: Evidence<Vec<String>>,
    custom_shapes: Evidence<SheetShapes>,
    labels: Evidence<Vec<ZoneLabels>>,
    /// How long the reader took for the labels, in milliseconds.
    labels_ms: u64,
    order: Evidence<Vec<ZoneOrder>>,
    /// How long the reader took for the headers' order, in milliseconds.
    order_ms: u64,
}

/// A decoded `customShapes` result.
#[derive(Debug)]
struct SheetShapes {
    zones: Vec<ZoneShapes>,
    /// How many images Tableau had loaded in its session when the sheet was read.
    loaded: usize,
}

impl SheetShapes {
    fn decode(wire: WireSheetShapes) -> Result<Self, Failure> {
        Ok(Self {
            zones: zone_shapes(wire.zones)?,
            loaded: wire.loaded,
        })
    }
}

/// What `listMembers` resolved to: the list, nothing (the zone has no drop-down list), or why
/// it could not be read.
fn decode_list(value: Value) -> Result<Option<ControlList>, Failure> {
    #[derive(Deserialize)]
    struct Wire {
        members: Option<Vec<ControlMember>>,
        complete: Option<bool>,
        error: Option<String>,
    }
    let wire: Wire = serde_json::from_value(value)
        .map_err(|error| Failure::new(FailureReason::InvalidResult, error.to_string()))?;
    if let Some(error) = wire.error {
        return Err(Failure::new(FailureReason::InvalidResult, error));
    }
    Ok(wire.members.map(|members| ControlList {
        members,
        complete: wire.complete.unwrap_or(false),
    }))
}

fn decode_read(value: Value) -> Result<Read, String> {
    let wire: WireRead = serde_json::from_value(value).map_err(|error| error.to_string())?;
    fn missing<T>() -> Evidence<T> {
        Evidence::Failed(Failure::new(
            FailureReason::InvalidResult,
            "the reader returned no such section",
        ))
    }
    let (labels, labels_ms) = match wire.labels {
        Some(Evidence::Captured(wire)) => {
            let (zones, ms) = labels::decode(wire);
            (Evidence::Captured(zones), ms)
        }
        Some(Evidence::Failed(failure)) => (Evidence::Failed(failure), 0),
        None => (missing(), 0),
    };
    let (order, order_ms) = match wire.order {
        Some(Evidence::Captured(wire)) => {
            let (zones, ms) = order::decode(wire);
            (Evidence::Captured(zones), ms)
        }
        Some(Evidence::Failed(failure)) => (Evidence::Failed(failure), 0),
        None => (missing(), 0),
    };
    Ok(Read {
        bounds: wire.bounds,
        view_error: wire.view_error,
        zones: wire.zones,
        texts: wire.texts.unwrap_or_else(missing),
        legends: wire.legends.unwrap_or_else(missing),
        controls: wire.controls.unwrap_or_else(missing),
        axes: wire.axes.unwrap_or_else(missing),
        panes: wire.panes.unwrap_or_else(missing),
        fonts: wire.fonts.unwrap_or_else(missing),
        custom_shapes: match wire.custom_shapes {
            Some(Evidence::Captured(shapes)) => {
                SheetShapes::decode(shapes).map_or_else(Evidence::Failed, Evidence::Captured)
            }
            Some(Evidence::Failed(failure)) => Evidence::Failed(failure),
            None => missing(),
        },
        labels,
        labels_ms,
        order,
        order_ms,
    })
}

/// Where a sheet's custom shapes are read from ([`shapes_source`]).
#[derive(Debug, PartialEq)]
enum ShapesSource<'s> {
    /// The sheet's own read is complete.
    Read,
    /// From a load of the sheet on its own, at this URL.
    Reload(&'s str),
    /// Neither is possible.
    Unknown(Failure),
}

/// Where a sheet's custom shapes can be read from. Tableau sends each image once per session,
/// so a sheet's read lists every image it uses only when Tableau held none before the sheet
/// was shown (`before`), or holds none at all (`loaded`). Otherwise the sheet is loaded on its
/// own, in a session of its own: possible for a sheet with a URL shown in its default state,
/// not for a story point or after a scenario's steps.
fn shapes_source(
    before: Option<usize>,
    loaded: usize,
    url: Option<&str>,
    stepped: bool,
) -> ShapesSource<'_> {
    if loaded == 0 || before == Some(0) {
        return ShapesSource::Read;
    }
    match url {
        Some(url) if !stepped => ShapesSource::Reload(url),
        _ => ShapesSource::Unknown(Failure::new(
            FailureReason::InvalidResult,
            "Tableau sent its custom shape images with an earlier sheet, and this sheet cannot be \
             loaded on its own in the state it is shown in (a story point, or after a \
             scenario's steps)",
        )),
    }
}

/// Keys each custom shape image by its bytes' hash and reads its size; fails when an image is not
/// a base64 PNG.
fn zone_shapes(wire: Vec<WireZoneShapes>) -> Result<Vec<ZoneShapes>, Failure> {
    wire.into_iter()
        .map(|zone| {
            let shapes = zone
                .shapes
                .into_iter()
                .map(|shape| {
                    let bytes = decode_base64(&shape.image).ok_or_else(|| {
                        Failure::new(FailureReason::InvalidResult, "a custom shape is not base64")
                    })?;
                    let (width, height) = png_size(&bytes).ok_or_else(|| {
                        Failure::new(FailureReason::InvalidResult, "a custom shape is not a PNG")
                    })?;
                    let digest = hex(&Sha256::digest(&bytes));
                    Ok(CustomShape {
                        key: format!("sha256:{}", &digest[..16]),
                        width,
                        height,
                    })
                })
                .collect::<Result<_, Failure>>()?;
            Ok(ZoneShapes {
                zone: zone.zone,
                shapes,
            })
        })
        .collect()
}
/// Adds the Embedding API's object name and worksheet to each rendered zone. A worksheet shown
/// on its own (a tab, or a story point holding one) has no dashboard objects: its one viz zone
/// is that worksheet.
fn annotate(
    mut zones: Vec<Zone>,
    objects: &[rfm_ir::oracle::DashboardObject],
    lone: Option<&str>,
) -> Vec<Zone> {
    for zone in &mut zones {
        if let Some(object) = objects.iter().find(|object| object.id == zone.id) {
            zone.name = Some(object.name.clone()).filter(|name| !name.is_empty());
            zone.worksheet.clone_from(&object.worksheet);
        }
    }
    if let Some(lone) = lone {
        let mut viz = zones.iter_mut().filter(|zone| zone.kind == "viz");
        if let (Some(zone), None) = (viz.next(), viz.next())
            && zone.worksheet.is_none()
        {
            zone.worksheet = Some(lone.to_owned());
        }
    }
    zones
}

/// Whether a visual specification places its marks by geography: a filled map's marks card, or
/// the latitude and longitude Tableau generates from a geographic field on the rows or columns
/// (recognised by their field ids, which the locale does not change).
fn geographic(spec: &rfm_ir::oracle::VisualSpecification) -> bool {
    let generated = |field: &rfm_ir::oracle::SpecField| {
        field.field_id.as_deref().is_some_and(|id| {
            id.ends_with("[Latitude (generated)]") || id.ends_with("[Longitude (generated)]")
        })
    };
    spec.marks.iter().any(|card| card.primitive_type == "map")
        || spec
            .row_fields
            .iter()
            .chain(&spec.column_fields)
            .any(generated)
}

/// How many worlds of `world` pixels along x the marks at `positions` are drawn from there: 0 when
/// any is in view; otherwise the nearest number of worlds (1 or 2, either way) that puts the most
/// in view, 0 when none does.
fn drawn_worlds(positions: &[Point], world: f64, inside: &dyn Fn(Point) -> bool) -> i32 {
    let seen = |worlds: i32| {
        let shift = f64::from(worlds) * world;
        positions
            .iter()
            .filter(|point| {
                inside(Point {
                    x: point.x + shift,
                    y: point.y,
                })
            })
            .count()
    };
    if seen(0) > 0 {
        return 0;
    }
    let mut best = (0, 0);
    for worlds in [-1, 1, -2, 2] {
        let count = seen(worlds);
        if count > best.1 {
            best = (worlds, count);
        }
    }
    best.0
}
/// A mark's own `[lon, lat]`, from the values its selection read, when both are projectable
/// numbers.
fn own_place(
    values: &[MarkValue],
    latitude: &SpecField,
    longitude: &SpecField,
) -> Option<[f64; 2]> {
    let find = |field: &SpecField| {
        values
            .iter()
            .find(|value| same_field(field, &value.field, None))
            .and_then(|value| number(&value.value.value))
    };
    let place = [find(longitude)?, find(latitude)?];
    projection::projectable(place).then_some(place)
}

/// Whether a column (or a selection's value) named `name`, with Tableau's field id `id`, is the
/// specification's `field`: the same field id, or the same name once an aggregation around it
/// (`AVG(…)`) is taken off either.
fn same_field(field: &SpecField, name: &str, id: Option<&str>) -> bool {
    if let (Some(one), Some(other)) = (field.field_id.as_deref(), id)
        && one == other
    {
        return true;
    }
    bare(&field.name) == bare(name)
}

/// A field name without an aggregation around it: `AVG(Lat)` is `Lat`; `Latitude (generated)`
/// stays as it is.
fn bare(name: &str) -> &str {
    match name.split_once('(') {
        Some((function, rest))
            if !function.is_empty()
                && function.chars().all(|c| c.is_ascii_uppercase())
                && rest.ends_with(')') =>
        {
            &rest[..rest.len() - 1]
        }
        _ => name,
    }
}

fn number(value: &NativeValue) -> Option<f64> {
    match value {
        NativeValue::Number(number) => number.as_f64(),
        _ => None,
    }
}

/// Gives each map of the page the extent and the projection fitted to its zone's marks.
fn place_maps(axes: &mut [VizAxes], found: &[ZoneTooltips]) {
    for viz in axes {
        let fitted = found
            .iter()
            .find(|zone| zone.zone == viz.zone)
            .and_then(|zone| match &zone.map {
                Some(Evidence::Captured(marks)) => Some(&marks.projection),
                _ => None,
            });
        if let (Some(map), Some(projection)) = (viz.map.as_mut(), fitted) {
            map.extent = Some(projection.extent);
            map.projection = Some(projection.kind.clone());
        }
    }
}

/// A map's marks and projection in frame coordinates made relative to the sheet at `bounds`.
fn relative_map(mut map: MapMarks, bounds: Rect) -> MapMarks {
    for mark in &mut map.marks {
        let point = relative(
            Point {
                x: mark.x,
                y: mark.y,
            },
            bounds,
        );
        (mark.x, mark.y) = (point.x, point.y);
    }
    let projection = &mut map.projection;
    projection.origin_x = round2(projection.origin_x - bounds.x);
    projection.origin_y = round2(projection.origin_y - bounds.y);
    projection.scale = round2(projection.scale);
    let corner = relative(
        Point {
            x: projection.view.x,
            y: projection.view.y,
        },
        bounds,
    );
    projection.view = Rect {
        x: corner.x,
        y: corner.y,
        width: round2(projection.view.width),
        height: round2(projection.view.height),
    };
    map
}

fn failed(
    name: &str,
    sheet_type: SheetType,
    story_point: Option<StoryPointRef>,
    failure: Failure,
) -> SheetEvidence {
    SheetEvidence {
        name: name.to_owned(),
        sheet_type,
        view: None,
        story_point,
        failure: Some(failure),
        bounds: None,
        size: None,
        fit: None,
        zones: Vec::new(),
        texts: None,
        legends: None,
        controls: None,
        axes: None,
        mark_colours: None,
        custom_shapes: None,
        labels: None,
        order: None,
        tooltips: None,
        screenshot: None,
        marks_screenshot: None,
        timings: SheetEvidenceTimings::default(),
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// Where two signatures of a sheet differ, for a failure's message: the first line of each
/// that the other lacks (a line is a worksheet's marks or a parameter's value), shortened.
fn signature_difference(before: &str, after: &str) -> String {
    let short = |line: &str| -> String {
        let text: String = line.chars().take(120).collect();
        if text.len() < line.len() {
            format!("{text}…")
        } else {
            text
        }
    };
    let only = |of: &str, other: &str| {
        let other: HashSet<&str> = other.lines().collect();
        of.lines().find(|line| !other.contains(line)).map(short)
    };
    match (only(before, after), only(after, before)) {
        (Some(was), Some(is)) => format!("`{was}` became `{is}`"),
        (Some(was), None) => format!("`{was}` is gone"),
        (None, Some(is)) => format!("`{is}` is new"),
        (None, None) => "the same lines in another order".to_owned(),
    }
}

/// Whether `after` is the view `before` describes, on every line `before` knows: a worksheet
/// whose reading timed out in `before` (`<ws>: error timeout`) says nothing about its marks, so
/// any one reading of that worksheet in `after` matches it. Everything else must be equal.
fn matches_known<'a>(before: &'a str, after: &'a str) -> bool {
    const UNKNOWN: &str = "error timeout";
    let unknown: Vec<&str> = before
        .lines()
        .filter_map(|line| line.strip_suffix(UNKNOWN))
        .filter(|prefix| prefix.ends_with(": "))
        .collect();
    let known = |text: &'a str| -> Vec<&'a str> {
        text.lines()
            .filter(|line| !unknown.iter().any(|prefix| line.starts_with(prefix)))
            .collect()
    };
    before.lines().count() == after.lines().count() && known(before) == known(after)
}

/// Whether two signatures differ only in worksheets that show no marks yet in `after` and
/// showed some in `before`: a view still drawing, not a view in another state.
fn only_undrawn(before: &str, after: &str) -> bool {
    let was: HashSet<&str> = before.lines().collect();
    before.lines().count() == after.lines().count()
        && after
            .lines()
            .filter(|line| !was.contains(line))
            .all(|line| {
                line.ends_with(": ")
                    && before
                        .lines()
                        .any(|old| old.len() > line.len() && old.starts_with(line))
            })
}

/// A mark of Tableau's scene: its tuple id, pane and position relative to the zone's view.
#[derive(Debug, Deserialize)]
struct SceneMark {
    tuple: u64,
    pane: [u32; 2],
    x: f64,
    y: f64,
    /// The pane's rectangle `[x, y, width, height]` (absent from older scripts' results).
    #[serde(default)]
    rect: Option<[f64; 4]>,
    /// The place in the pane as fractions, y counted upwards.
    #[serde(default)]
    at: Option<[f64; 2]>,
}

#[derive(Debug, Deserialize)]
struct Scene {
    marks: Vec<SceneMark>,
}

/// Where a zone's view is in the frame (`viewRect`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewRect {
    x: f64,
    y: f64,
    scroll_x: f64,
    scroll_y: f64,
    visible: Rect,
}

/// A point to hover (frame coordinates), why, and the mark it aims at.
struct HoverTarget {
    point: Point,
    reason: HoverReason,
    mark: Option<HoveredMark>,
    /// The point is inside a donut's hole.
    in_hole: bool,
}

/// A donut's hole as the reader's `holes` reports it, in frame coordinates.
#[derive(Deserialize)]
struct FoundHole {
    x: f64,
    y: f64,
    radius: f64,
}

/// What the hovers of one sheet measure.
#[derive(Default)]
struct TooltipRun {
    /// The viz zones the page shows as maps.
    maps: HashSet<i64>,
    /// Time spent reading where the marks are and which they are.
    marks: Duration,
}

/// How reading the marks' values is checked against the actions it can fire.
enum Check {
    /// The values are not read, for this reason (the signature cannot be read, a story point).
    Unreadable(Failure),
    /// Checked once after every zone was read.
    AtEnd,
    /// Checked after each zone against this signature, retrying until this instant.
    EachZone(String, Instant),
}

/// What one hover found.
struct Hit {
    outcome: HoverOutcome,
    cursor: Option<String>,
    covered_by: Option<i64>,
    sample: Option<TooltipSample>,
}

/// Where the images of the vizzes in a zone's tooltips go: `<prefix><sample index>.png`.
struct VitShots<'a> {
    target: &'a ScreenshotTarget,
    prefix: String,
}

/// Per tuple id: the marks layer and the values.
type MarkValues = HashMap<u64, (u32, Vec<MarkValue>)>;

/// The marks' values, read by selecting them.
enum Identity {
    /// Per tuple id: the marks layer and the values.
    Read(MarkValues),
    /// They could not be read; the view is as it was.
    Failed(Failure),
    /// Reading them changed the view, and it could not be put back.
    Unrestored(Failure),
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn blob_targets(points: Vec<Point>) -> Vec<HoverTarget> {
    points
        .into_iter()
        .map(|point| HoverTarget {
            point,
            reason: HoverReason::Blob,
            mark: None,
            in_hole: false,
        })
        .collect()
}

/// The index of the sample with the same lines, the sample added when there is none.
fn index_of(samples: &mut Vec<TooltipSample>, sample: TooltipSample) -> u32 {
    let index = match samples.iter().position(|seen| seen.lines == sample.lines) {
        Some(index) => index,
        None => {
            samples.push(sample);
            samples.len() - 1
        }
    };
    count(index)
}

/// A frame point relative to the sheet, rounded.
fn relative(point: Point, bounds: Rect) -> Point {
    Point {
        x: round2(point.x - bounds.x),
        y: round2(point.y - bounds.y),
    }
}

/// The tooltip's box in the frame, as `tooltip` reports it.
fn tip_rect(tip: &Value) -> Rect {
    serde_json::from_value(tip["rect"].clone()).unwrap_or_default()
}

/// The sample of a tooltip `tooltip` read while the mouse was at `point` (frame coordinates).
fn tooltip_sample(tip: &Value, point: Point, bounds: Rect) -> Result<TooltipSample, Failure> {
    let invalid = |error: serde_json::Error| {
        Failure::new(FailureReason::InvalidResult, format!("tooltip: {error}"))
    };
    let rect = tip.get("rect").filter(|rect| !rect.is_null()).map(|_| {
        let rect = tip_rect(tip);
        Rect {
            x: round2(rect.x - bounds.x),
            y: round2(rect.y - bounds.y),
            ..rect
        }
    });
    let viz = match tip.get("viz").filter(|viz| !viz.is_null()) {
        Some(viz) => Some(TooltipViz {
            rect: serde_json::from_value(viz["rect"].clone()).map_err(invalid)?,
            element: viz["element"].as_str().unwrap_or_default().to_owned(),
            line: viz["line"]
                .as_u64()
                .and_then(|line| usize::try_from(line).ok()),
            image: None,
        }),
        None => None,
    };
    Ok(TooltipSample {
        point: relative(point, bounds),
        lines: serde_json::from_value(tip["lines"].clone()).map_err(invalid)?,
        actions: serde_json::from_value(tip["actions"].clone()).map_err(invalid)?,
        embedded_viz: tip["embeddedViz"].as_bool().unwrap_or(false),
        command_buttons: serde_json::from_value(tip["commandButtons"].clone()).map_err(invalid)?,
        rect,
        viz,
    })
}

/// The values `identify` read for the marks with these tuple ids. A read that holds none of them
/// fails: the hovers would otherwise name every mark by its tuple only, with no reason given.
fn identity_of(tuples: &[u64], value: Value) -> Identity {
    match mark_values(value) {
        Ok((values, _)) if tuples.iter().any(|tuple| values.contains_key(tuple)) => {
            Identity::Read(values)
        }
        Ok((_, rows)) => Identity::Failed(lost_selection(tuples.len(), rows)),
        Err(message) => Identity::Failed(Failure::new(FailureReason::InvalidResult, message)),
    }
}

/// Decodes `identify`: per marks layer, its columns, rows and each row's tuple id; with the number
/// of rows read.
fn mark_values(value: Value) -> Result<(MarkValues, usize), String> {
    #[derive(Deserialize)]
    struct Layer {
        columns: Vec<Value>,
        rows: Vec<Vec<Value>>,
        tuples: Vec<Option<u64>>,
    }
    #[derive(Deserialize)]
    struct Read {
        layers: Vec<Layer>,
    }
    let read: Read = payload::decode("identify", value)?;
    let mut out = HashMap::new();
    let mut rows = 0;
    for (layer, table) in read.layers.into_iter().enumerate() {
        rows += table.rows.len();
        let fields: Vec<String> = table
            .columns
            .iter()
            .map(|column| column["fieldName"].as_str().unwrap_or_default().to_owned())
            .collect();
        for (row, tuple) in table.rows.iter().zip(&table.tuples) {
            let Some(tuple) = tuple else { continue };
            let values = row
                .iter()
                .zip(&fields)
                .map(|(cell, field)| {
                    Ok(MarkValue {
                        field: field.clone(),
                        value: payload::cell(cell)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            out.entry(*tuple).or_insert((count(layer), values));
        }
    }
    Ok((out, rows))
}

/// Why a selection of `selected` marks read back none of them (`rows` rows of other marks, or
/// none). A sheet whose action on select redraws the sheet itself (a drill-down) can lose the
/// marks selected before the selection is read; their values cannot be read this way.
fn lost_selection(selected: usize, rows: usize) -> Failure {
    Failure::new(
        FailureReason::NoMatch,
        format!(
            "selecting the {selected} marks to read their values read back {rows} row(s), none \
             of them a mark selected (an action that runs on select can redraw the sheet first)"
        ),
    )
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// Decodes standard base64 (with padding), as DevTools returns binary data. `None` when the
/// input is not base64.
pub(crate) fn decode_base64(text: &str) -> Option<Vec<u8>> {
    const fn sextet(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a') as u32 + 26),
            b'0'..=b'9' => Some((byte - b'0') as u32 + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = text.trim_end_matches('=').as_bytes();
    if bytes.len() % 4 == 1 || text.len() - bytes.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut acc = 0_u32;
        for (k, &byte) in chunk.iter().enumerate() {
            acc |= sextet(byte)? << (18 - 6 * k);
        }
        let [_, a, b, c] = acc.to_be_bytes();
        out.push(a);
        if chunk.len() > 2 {
            out.push(b);
        }
        if chunk.len() > 3 {
            out.push(c);
        }
    }
    Some(out)
}

/// The width and height of a PNG, from its header.
pub(crate) fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || !bytes.starts_with(SIGNATURE) || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{DashboardObject, LegendContent, Position, Size, TextRole};

    use super::*;

    #[test]
    fn names_what_a_restore_left_changed() {
        let before = "D\n\na: 1@0,0\nb: 2@0,0\nP = 1";
        assert_eq!(
            signature_difference(before, "D\n\na: 1@0,0\nb: 2@5,0\nP = 1"),
            "`b: 2@0,0` became `b: 2@5,0`"
        );
        assert_eq!(
            signature_difference(before, "D\n\na: 1@0,0\nP = 1"),
            "`b: 2@0,0` is gone"
        );
        assert_eq!(
            signature_difference(before, "D\n\nb: 2@0,0\na: 1@0,0\nP = 1"),
            "the same lines in another order"
        );
    }

    #[test]
    fn a_selection_that_reads_back_none_of_its_marks_fails_and_says_what_it_read() {
        let read = |tuples: &[Option<u64>]| {
            json!({ "layers": [{
                "columns": [{ "fieldName": "State" }],
                "rows": tuples.iter().map(|_| json!([["Texas", "Texas"]])).collect::<Vec<_>>(),
                "tuples": tuples,
            }] })
        };
        let Identity::Read(values) = identity_of(&[1, 2], read(&[Some(2), Some(9)])) else {
            panic!("one mark selected was read back");
        };
        assert_eq!(values.len(), 2);
        assert!(values.contains_key(&2));
        for (value, rows) in [(read(&[]), 0), (read(&[Some(7), None]), 2)] {
            let Identity::Failed(failure) = identity_of(&[1, 2], value) else {
                panic!("no mark selected was read back");
            };
            assert_eq!(failure.reason, FailureReason::NoMatch);
            assert!(
                failure.message.contains(&format!(
                    "2 marks to read their values read back {rows} row(s)"
                )),
                "{}",
                failure.message
            );
        }
    }

    #[test]
    fn a_reading_that_timed_out_matches_any_reading_of_its_worksheet() {
        let before = "D\n\na: error timeout\nb: 2@0,0\nP = 1";
        assert!(matches_known(
            before,
            "D\n\na: 1@0,0|2@5,0\nb: 2@0,0\nP = 1"
        ));
        assert!(matches_known(before, before));
        assert!(matches_known(
            "D\n\na: 1@0,0\nP = 1",
            "D\n\na: 1@0,0\nP = 1"
        ));
        // Every line the first reading knew must still be equal, and no line may come or go.
        assert!(!matches_known(before, "D\n\na: 1@0,0\nb: 2@5,0\nP = 1"));
        assert!(!matches_known(before, "D\n\na: 1@0,0\nb: 2@0,0\nP = 2"));
        assert!(!matches_known(before, "D\n\nb: 2@0,0\nP = 1"));
        // A timeout afterwards proves nothing: a worksheet read before must be read again.
        assert!(!matches_known(
            "D\n\na: 1@0,0\nP = 1",
            "D\n\na: error timeout\nP = 1"
        ));
    }

    #[test]
    fn waits_only_for_worksheets_that_have_not_drawn_yet() {
        let before = "D\n0\na: 1@0,0\nb: 2@0,0\nP = 1";
        assert!(only_undrawn(before, "D\n0\na: \nb: 2@0,0\nP = 1"));
        assert!(only_undrawn(before, "D\n0\na: \nb: \nP = 1"));
        // Marks that moved, another parameter value or another story point are another state.
        assert!(!only_undrawn(before, "D\n0\na: 1@5,0\nb: 2@0,0\nP = 1"));
        assert!(!only_undrawn(before, "D\n0\na: \nb: 2@0,0\nP = 2"));
        assert!(!only_undrawn(before, "D\n1\na: \nb: 2@0,0\nP = 1"));
        // A worksheet that was empty before is not waited for.
        assert!(!only_undrawn("D\n0\na: \nP = 1", "D\n0\na: 1@0,0\nP = 1"));
    }

    #[test]
    fn decodes_base64() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
        assert_eq!(decode_base64("+/+/").unwrap(), [0xfb, 0xff, 0xbf]);
        assert!(decode_base64("Zm9v!").is_none());
        assert!(decode_base64("Z").is_none());
        assert!(decode_base64("Zg===").is_none());
    }

    #[test]
    fn a_maps_coordinates_are_found_by_field_id_or_by_name_without_its_aggregation() {
        let field = |name: &str, id: Option<&str>| SpecField {
            name: name.to_owned(),
            field_id: id.map(str::to_owned),
            aggregation: None,
            role: None,
            column_type: None,
            data_type: None,
            calculated: None,
            number_format: None,
        };
        let generated = field("Latitude (generated)", Some("[ds].[Latitude (generated)]"));
        assert!(same_field(&generated, "Latitude (generated)", None));
        assert!(same_field(
            &generated,
            "Breite (generiert)",
            Some("[ds].[Latitude (generated)]")
        ));
        assert!(!same_field(&generated, "Longitude (generated)", None));
        let own = field("Lat", Some("[ds].[avg:Lat:qk]"));
        assert!(same_field(&own, "AVG(Lat)", None));
        assert!(!same_field(&own, "Latitude", None));
        let value = |field: &str, number: f64| MarkValue {
            field: field.to_owned(),
            value: rfm_ir::oracle::DataValue::new(
                NativeValue::Number(serde_json::Number::from_f64(number).unwrap()),
                number.to_string(),
            ),
        };
        let longitude = field("Lon", None);
        let values = [value("AVG(Lat)", 47.6), value("AVG(Lon)", -122.3)];
        assert_eq!(own_place(&values, &own, &longitude), Some([-122.3, 47.6]));
        // A place Web Mercator cannot draw is no place.
        let polar = [value("AVG(Lat)", 89.0), value("AVG(Lon)", 0.0)];
        assert_eq!(own_place(&polar, &own, &longitude), None);
    }

    #[test]
    fn marks_the_scene_places_a_world_from_the_view_are_drawn_on_the_copy_in_view() {
        let view = Rect {
            x: 0.0,
            y: 0.0,
            width: 1400.0,
            height: 1000.0,
        };
        let inside = |p: Point| {
            p.x >= view.x
                && p.x <= view.x + view.width
                && p.y >= view.y
                && p.y <= view.y + view.height
        };
        let at = |x: f64| Point { x, y: 500.0 };
        let world = 1130.0;
        // Every mark left of the view, the copy one world right in it.
        let left = [at(-742.0), at(-52.0), at(-436.0)];
        assert_eq!(drawn_worlds(&left, world, &inside), 1);
        let right = [at(1500.0), at(2000.0)];
        assert_eq!(drawn_worlds(&right, world, &inside), -1);
        // Any mark in view: the scene is where the marks are drawn.
        assert_eq!(drawn_worlds(&[at(-742.0), at(10.0)], world, &inside), 0);
        // No copy in view: none is assumed.
        assert_eq!(drawn_worlds(&[at(-9000.0)], world, &inside), 0);
    }

    #[test]
    fn a_worksheet_is_a_map_by_its_generated_coordinates_or_a_filled_map_card() {
        let spec = |rows: Value, primitive: &str| -> rfm_ir::oracle::VisualSpecification {
            serde_json::from_value(json!({
                "rowFields": rows, "columnFields": [], "activeMarksIndex": 0,
                "marks": [{ "primitiveType": primitive, "encodings": [] }],
            }))
            .unwrap()
        };
        // A localised caption: the id is what is recognised.
        let latitude = json!([{ "name": "Breite (generiert)",
            "fieldId": "[federated.x].[Latitude (generated)]" }]);
        assert!(geographic(&spec(latitude, "circle")));
        assert!(geographic(&spec(json!([]), "map")));
        assert!(!geographic(&spec(json!([]), "bar")));
    }

    #[test]
    fn a_sheet_follows_the_viewport_unless_it_has_a_size_larger_than_it() {
        let viewport = Size {
            width: 1600,
            height: 1100,
        };
        let size = |behavior: &str, width, height| SheetSize {
            behavior: behavior.to_owned(),
            min_size: Some(Size { width, height }),
            max_size: None,
        };
        // The wave's dashboard that reloaded without end: at least 420 x 560, with a floating
        // zone past its right edge.
        assert!(follows_viewport(&size("atleast", 420, 560), viewport));
        assert!(follows_viewport(&size("range", 800, 600), viewport));
        assert!(follows_viewport(&size("automatic", 0, 0), viewport));
        assert!(follows_viewport(&size("atmost", 2000, 2000), viewport));
        assert!(!follows_viewport(&size("atleast", 1800, 560), viewport));
        assert!(!follows_viewport(&size("exactly", 1000, 800), viewport));
        assert!(!follows_viewport(&size("somethingNew", 10, 10), viewport));
    }

    #[test]
    fn a_slider_returns_by_the_shorter_way_to_its_stop() {
        // Thirteen stops (All, January..December) on May: Home and five right, not seven left.
        assert_eq!(return_path(5, 0, 12), (SliderKey::Home, 5));
        assert_eq!(return_path(12, 0, 12), (SliderKey::Left, 0));
        assert_eq!(return_path(9, 0, 12), (SliderKey::Left, 3));
        // A tie goes left: Home is one press more.
        assert_eq!(return_path(6, 0, 12), (SliderKey::Left, 6));
        assert_eq!(return_path(0, 0, 6), (SliderKey::Home, 0));
        // Cut short on stop 4 of a slider that was on 9: five right.
        assert_eq!(return_path(9, 0, 4), (SliderKey::Right, 5));
    }

    #[test]
    fn slider_stepping_gives_way_ahead_of_the_time_limit() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        // A quarter of a long limit is left to the rest of the capture...
        assert_eq!(stepping_window(minutes(20)), minutes(15));
        assert_eq!(stepping_window(minutes(60)), minutes(45));
        // ...and at least four minutes of a short one; a shorter one steps nothing.
        assert_eq!(stepping_window(minutes(6)), minutes(2));
        assert_eq!(stepping_window(minutes(3)), Duration::ZERO);
    }

    #[test]
    fn a_slider_has_settled_only_on_its_stop_with_tableau_done_and_the_readout_agreeing() {
        let reading = |now, readout: Option<&str>, busy| SliderReading {
            now,
            min: 0,
            max: 12,
            label: Some("May".to_owned()),
            readout: readout.map(str::to_owned),
            focused: false,
            busy,
        };
        assert!(reading(5, Some("May"), false).settled_on(5));
        assert!(reading(5, None, false).settled_on(5));
        assert!(!reading(4, Some("May"), false).settled_on(5));
        assert!(!reading(5, Some("May"), true).settled_on(5));
        // The handle moved but the readout still names the stop before.
        assert!(!reading(5, Some("April"), false).settled_on(5));
        let unnamed = SliderReading {
            label: None,
            ..reading(5, None, false)
        };
        assert!(!unnamed.settled_on(5));
    }

    #[test]
    fn only_single_value_sliders_over_members_are_stepped() {
        let control = |kind, mode, value: Option<&str>, class: &str| Control {
            zone: 9,
            kind,
            title: None,
            mode,
            multiple: None,
            shown_value: None,
            members: Vec::new(),
            members_complete: true,
            readouts: Vec::new(),
            slider_value: value.map(str::to_owned),
            domain: Vec::new(),
            all_stop: None,
            stops: None,
            opened: None,
            search: None,
            classes: vec![class.to_owned()],
        };
        use ControlKind::{Filter, Parameter};
        use ControlMode::{Dropdown, Slider};
        assert!(steppable(&control(
            Filter,
            Slider,
            Some("2015"),
            "CategoricalFilter"
        )));
        // A range (two handles: no single value), a quantitative slider, a parameter, a list.
        assert!(!steppable(&control(
            Filter,
            Slider,
            None,
            "CategoricalFilter"
        )));
        assert!(!steppable(&control(
            Filter,
            Slider,
            Some("3"),
            "QuantitativeFilter"
        )));
        assert!(!steppable(&control(
            Parameter,
            Slider,
            Some("3"),
            "ParameterControl"
        )));
        assert!(!steppable(&control(
            Filter,
            Dropdown,
            None,
            "CategoricalFilter"
        )));
    }

    #[test]
    fn reads_png_size() {
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        header.extend_from_slice(&640_u32.to_be_bytes());
        header.extend_from_slice(&480_u32.to_be_bytes());
        assert_eq!(png_size(&header), Some((640, 480)));
        assert_eq!(png_size(b"GIF89a"), None);
        header[12] = b'X';
        assert_eq!(png_size(&header), None);
    }

    fn object(id: i64, name: &str, worksheet: Option<&str>) -> DashboardObject {
        DashboardObject {
            id,
            object_type: "worksheet".into(),
            name: name.into(),
            position: Position { x: 0, y: 0 },
            size: Size {
                width: 1,
                height: 1,
            },
            floating: false,
            visible: true,
            worksheet: worksheet.map(str::to_owned),
        }
    }

    /// A synthetic `read` result as the frame script returns it.
    fn payload() -> Value {
        json!({
            "bounds": { "x": 10, "y": 20, "width": 800, "height": 600 },
            "zones": [
                { "id": 3, "kind": "viz", "rect": { "x": 0, "y": 40, "width": 400, "height": 300 } },
                { "id": 4, "kind": "text", "rect": { "x": 0, "y": 0, "width": 800, "height": 40 } },
            ],
            "texts": { "status": "captured", "value": [{
                "zone": 4, "role": "text", "shown": true,
                "rect": { "x": 0, "y": 0, "width": 800, "height": 40 },
                "lines": [{ "align": "center", "runs": [
                    { "text": "Alpha ", "fontFamily": "Tableau Bold", "fontSizePx": 20,
                      "fontWeight": 700, "italic": false, "underline": false, "color": "#333333",
                      "cell": null },
                    { "text": "Beta", "fontFamily": "Tableau Book", "fontSizePx": 20,
                      "fontWeight": 400, "italic": true, "underline": false, "color": "#ff0000" }
                ]}]
            }]},
            "legends": { "status": "captured", "value": [
                { "zone": 5, "kind": "color", "sourceId": null, "title": "Kind",
                  "content": { "type": "categorical", "scrollable": false, "entries": [
                      { "label": "One", "color": "#4e79a7", "image": false, "selected": false },
                      { "label": "Null", "color": null, "image": true, "selected": false }
                  ]}},
                { "zone": 6, "kind": "color", "title": "Amount",
                  "content": { "type": "quantitative", "minLabel": "0", "maxLabel": "9",
                               "centerMark": false, "description": null,
                               "stops": ["#ffffff", "#000000"] }}
            ]},
            "controls": { "status": "failed", "value": { "reason": "invalidResult", "message": "boom" } },
            "axes": { "status": "captured", "value": [] },
            "panes": { "status": "captured", "value": [
                { "zone": 3, "pane": { "x": 10, "y": 50, "width": 380, "height": 280 },
                  "painted": 1, "clipped": false, "scrolls": false, "imageTiles": false,
                  "colours": [{ "color": "#4e79a7", "share": 0.9 }] }
            ]},
            "fonts": { "status": "captured", "value": ["Tableau Book"] }
        })
    }

    #[test]
    fn decodes_the_read_payload_and_keeps_section_failures() {
        let read = decode_read(payload()).unwrap();
        assert_eq!(read.bounds.unwrap().width, 800.0);
        assert_eq!(read.zones.len(), 2);
        let texts = read.texts.captured().unwrap();
        assert_eq!(texts[0].role, TextRole::Text);
        assert_eq!(texts[0].plain(), "Alpha Beta");
        assert_eq!(texts[0].lines[0].runs[0].cell, None);
        assert!(texts[0].lines[0].runs[1].italic);
        let legends = read.legends.captured().unwrap();
        assert!(matches!(
            &legends[0].content,
            LegendContent::Categorical { entries, .. } if entries[1].color.is_none()
        ));
        assert!(matches!(
            &legends[1].content,
            LegendContent::Quantitative { stops, .. } if stops.len() == 2
        ));
        assert_eq!(
            read.controls.failure().unwrap().reason,
            FailureReason::InvalidResult
        );
        let panes = read.panes.captured().unwrap();
        assert_eq!(panes[0].zone, 3);
        assert!(!panes[0].image_tiles);
    }

    /// A transparent sheet with one opaque square of `colour` at (10, 10)–(30, 30).
    fn square(colour: [u8; 3]) -> Image {
        let (width, height) = (40, 40);
        let mut rgba = vec![0; width * height * 4];
        for y in 10..30 {
            for x in 10..30 {
                let at = (y * width + x) * 4;
                rgba[at..at + 4].copy_from_slice(&[colour[0], colour[1], colour[2], 255]);
            }
        }
        Image {
            width,
            height,
            rgba,
        }
    }

    fn inventory(colours: &[&str]) -> PaneInventory {
        PaneInventory {
            zone: 7,
            pane: Some(Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 40.0,
            }),
            painted: 1,
            clipped: false,
            scrolls: false,
            image_tiles: false,
            colours: colours
                .iter()
                .map(|color| PaneColour {
                    color: (*color).to_owned(),
                    share: 0.5,
                })
                .collect(),
        }
    }

    #[test]
    fn zones_whose_panes_overlap_are_partial() {
        let image = square([0x4e, 0x79, 0xa7]);
        let mut first = zone_colours(&image, &inventory(&["#4e79a7"]));
        let mut second = first.clone();
        second.zone = first.zone + 1;
        let mut apart = first.clone();
        apart.zone = first.zone + 2;
        let plot = first.plot.unwrap();
        second.plot = Some(Rect {
            x: plot.x + 1.0,
            y: plot.y + 3.0,
            ..plot
        });
        apart.plot = Some(Rect {
            x: plot.x + plot.width,
            ..plot
        });
        first.coverage = Some(ColourCoverage::complete());
        let mut zones = vec![first, second, apart];
        mark_overlaps(&mut zones);
        for zone in &zones[..2] {
            let coverage = zone.coverage.as_ref().unwrap();
            assert_eq!(coverage.status, CoverageStatus::Partial);
            assert!(coverage.reasons[0].contains("overlap"));
        }
        // A border's width in common is not an overlap.
        assert_eq!(zones[2].coverage, Some(ColourCoverage::complete()));
    }

    #[test]
    fn zone_coverage_is_complete_partial_or_none() {
        let image = square([0x4e, 0x79, 0xa7]);
        let complete = zone_colours(&image, &inventory(&["#4f7aa6"]));
        assert_eq!(complete.coverage, Some(ColourCoverage::complete()));
        assert_eq!(complete.marks[0].color, "#4e79a7");
        // The canvases paint a colour the screenshot did not count.
        let missed = zone_colours(&image, &inventory(&["#4e79a7", "#e15759"]));
        let coverage = missed.coverage.unwrap();
        assert_eq!(coverage.status, CoverageStatus::Partial);
        assert!(coverage.reasons[0].contains("#e15759"));
        let mut scrolling = inventory(&[]);
        scrolling.scrolls = true;
        let partial = zone_colours(&image, &scrolling).coverage.unwrap();
        assert_eq!(partial.status, CoverageStatus::Partial);
        let mut tiles = inventory(&[]);
        tiles.image_tiles = true;
        let none = zone_colours(&image, &tiles);
        assert_eq!(none.coverage.unwrap().status, CoverageStatus::None);
        assert!(none.marks.is_empty());
        let mut blank = inventory(&[]);
        blank.painted = 0;
        let none = zone_colours(&image, &blank).coverage.unwrap();
        assert_eq!(none.status, CoverageStatus::None);
    }

    #[test]
    fn recounting_reads_the_stored_marks_screenshot_and_keeps_coverage() {
        let dir = tempfile::tempdir().unwrap();
        let image = square([0x4e, 0x79, 0xa7]);
        std::fs::write(dir.path().join("marks.png"), image.encode_png().unwrap()).unwrap();
        let counted = zone_colours(&image, &inventory(&["#4e79a7", "#e15759"]));
        let mut stale = counted.clone();
        stale.marks.clear();
        stale.colours.clear();
        let mut tiles = inventory(&[]);
        tiles.image_tiles = true;
        let untouched = zone_colours(&image, &tiles);
        let mut sheet: SheetEvidence =
            serde_json::from_value(json!({ "name": "Board", "sheetType": "dashboard" })).unwrap();
        sheet.marks_screenshot = Some(Evidence::Captured(Screenshot {
            file: "marks.png".to_owned(),
            width: 40,
            height: 40,
            sha256: String::new(),
        }));
        sheet.mark_colours = Some(Evidence::Captured(vec![stale, untouched.clone()]));
        assert_eq!(recount_sheet(&mut sheet, dir.path()).unwrap(), 1);
        let Some(Evidence::Captured(zones)) = &sheet.mark_colours else {
            panic!("captured");
        };
        assert_eq!(zones[0], counted);
        assert_eq!(zones[1], untouched);
        // A screenshot that is not there is an error, not a silent skip.
        sheet.marks_screenshot = Some(Evidence::Captured(Screenshot {
            file: "gone.png".to_owned(),
            width: 40,
            height: 40,
            sha256: String::new(),
        }));
        assert!(matches!(
            recount_sheet(&mut sheet, dir.path()),
            Err(OracleError::Read { .. })
        ));
    }

    #[test]
    fn a_missing_section_is_a_failure_not_an_empty_list() {
        let mut value = payload();
        value.as_object_mut().unwrap().remove("legends");
        let read = decode_read(value).unwrap();
        assert!(read.legends.failure().is_some());
    }

    #[test]
    fn a_malformed_section_rejects_the_payload() {
        let mut value = payload();
        value["texts"]["value"][0]["role"] = json!("banner");
        assert!(decode_read(value).is_err());
    }

    #[test]
    fn custom_shapes_are_keyed_by_their_bytes_and_an_image_that_is_not_a_png_fails_the_section() {
        // A 1 x 1 PNG.
        const DOT: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let shapes = |images: &[&str]| {
            let mut value = payload();
            value["customShapes"] = json!({ "status": "captured", "value": { "zones": [
                { "zone": 4, "shapes": images.iter().map(|i| json!({ "image": i })).collect::<Vec<_>>() },
                { "zone": 9, "shapes": [{ "image": DOT }] },
            ], "loaded": 2 } });
            decode_read(value).unwrap().custom_shapes
        };
        let Evidence::Captured(SheetShapes { zones, loaded: 2 }) = shapes(&[DOT]) else {
            panic!("custom shapes not captured");
        };
        let key = format!(
            "sha256:{}",
            &hex(&Sha256::digest(decode_base64(DOT).unwrap()))[..16]
        );
        let dot = CustomShape {
            key,
            width: 1,
            height: 1,
        };
        assert_eq!(
            zones,
            vec![
                ZoneShapes {
                    zone: 4,
                    shapes: vec![dot.clone()],
                },
                ZoneShapes {
                    zone: 9,
                    shapes: vec![dot],
                },
            ]
        );
        assert!(shapes(&["R0lGODlhAQABAAAAACw="]).failure().is_some());
        assert!(shapes(&["not base64!"]).failure().is_some());

        let mut value = payload();
        value.as_object_mut().unwrap().remove("customShapes");
        assert!(
            decode_read(value)
                .unwrap()
                .custom_shapes
                .failure()
                .is_some()
        );
    }

    #[test]
    fn a_sheet_shown_after_tableau_sent_custom_shape_images_is_read_from_a_load_of_its_own() {
        const URL: &str = "https://example.com/views/book/sheet";
        let url = Some(URL);
        // Nothing loaded before the sheet, or nothing at all: the sheet's read is complete.
        assert_eq!(shapes_source(Some(0), 5, url, false), ShapesSource::Read);
        assert_eq!(shapes_source(None, 0, None, true), ShapesSource::Read);
        // Images loaded with an earlier sheet, or not known not to be: the read may lack them.
        assert_eq!(
            shapes_source(Some(5), 5, url, false),
            ShapesSource::Reload(URL)
        );
        assert_eq!(
            shapes_source(None, 2, url, false),
            ShapesSource::Reload(URL)
        );
        // A story point, or a state that a load of the sheet does not reproduce, cannot be.
        for (url, stepped) in [(None, false), (url, true)] {
            let ShapesSource::Unknown(failure) = shapes_source(Some(5), 5, url, stepped) else {
                panic!("read although images may be missing");
            };
            assert_eq!(failure.reason, FailureReason::InvalidResult);
        }
    }

    #[test]
    fn zones_get_the_api_names_and_worksheets() {
        let zones = decode_read(payload()).unwrap().zones;
        let zones = annotate(
            zones,
            &[
                object(3, "Chart", Some("Sheet A")),
                object(9, "Other", None),
            ],
            None,
        );
        assert_eq!(zones[0].worksheet.as_deref(), Some("Sheet A"));
        assert_eq!(zones[0].name.as_deref(), Some("Chart"));
        assert_eq!(zones[1].worksheet, None);
    }

    #[test]
    fn a_worksheet_shown_alone_names_its_one_viz_zone() {
        let zones = annotate(decode_read(payload()).unwrap().zones, &[], Some("Alone"));
        assert_eq!(zones[0].worksheet.as_deref(), Some("Alone"));
        assert_eq!(zones[1].worksheet, None);
    }

    #[test]
    fn a_failed_sheet_has_no_sections() {
        let sheet = failed(
            "Board",
            SheetType::Dashboard,
            None,
            Failure::new(FailureReason::Timeout, "slow"),
        );
        assert!(sheet.texts.is_none() && sheet.screenshot.is_none());
        assert!(sheet.section_failures().is_empty());
    }
}
