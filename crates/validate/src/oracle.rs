//! The oracle capture harness.
//!
//! [`capture`] launches a headless Chromium-family browser ([`Browser`]), serves a local page
//! that embeds the view with Tableau's Embedding API v3, and drives the page script
//! (`oracle/assets/oracle.js`) over the DevTools protocol to read back, for every scenario, the
//! effective state, the layout of every published sheet (and every story point) and every
//! worksheet's summary data and visual specification. The result is an
//! [`rfm_ir::oracle::OracleCapture`].
//!
//! Everything is blocking: a small WebSocket client with a reader thread talks to the browser,
//! and every call has a timeout, both in Rust and around every Embedding API call in the page.
//!
//! The harness fails closed: data it could not read is a recorded failure, never an empty
//! table, and the caller decides with [`rfm_ir::oracle::OracleCapture::failures`] whether a
//! partial capture is acceptable.
//!
//! [`capture_evidence`] is a second flow over the same page and scenarios: it reads what Tableau
//! rendered (styled text, legends, controls, axes, mark colours, tooltips, screenshots) into an
//! [`rfm_ir::oracle::EvidenceCapture`], written beside the data capture.
//!
//! # Parallel captures
//!
//! [`capture_in`] opens its own tab in a [`Browser`] that can be shared between threads, so
//! several captures can run side by side against one browser, or against several.
//!
//! # Diagnostics
//!
//! Non-fatal findings are recorded in the capture with these codes:
//!
//! | Code | Severity | Meaning |
//! |---|---|---|
//! | `ORC0001` | warning | the view did not become interactive and was reloaded |
//! | `ORC0002` | info | a hidden published sheet was skipped |
//! | `ORC0003` | warning | resetting the view did not restore its state; it was reloaded |
//! | `ORC0004` | info | Tableau reported number format keys the capture format does not know |
//! | `ORC0005` | warning | a row cap was applied; the data must not be used by gates |
//! | `ORC0006` | warning | a parameter has an unknown allowable-values type; treated as `all` |
//! | `ORC0007` | warning | a sheet the workbook lists could not be read at its own address |
//! | `ORC0008` | info | a worksheet's summary data leaves a field Null on one marks layer ([`layers`]) |
//!
//! # Whole workbooks
//!
//! [`capture_workbook`] and [`capture_workbook_evidence`] capture the published view and then
//! every sheet the workbook lists ([`public_workbook_views`]) that holds a worksheet no view
//! read yet, hidden dashboards included, into one document; see the `workbook` module.

mod browser;
pub(crate) mod cdp;
mod click;
mod evidence;
mod highlights;
mod host;
mod hover;
mod labels;
pub mod layers;
mod limit;
mod order;
mod payload;
mod projection;
#[cfg(test)]
mod reader_fixtures;
mod scenario;
mod series;
mod session;
mod workbook;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rfm_ir::oracle::{Failure, Scenario, Size};

pub use browser::{
    BROWSER_ARGS_ENV, BROWSER_ENV, Browser, LaunchOptions, PROFILE_PREFIX, find_browser,
    process_profile_prefix, stop_all_browsers,
};
pub use cdp::CdpError;
pub(crate) use evidence::decode_base64;
pub use evidence::{
    EvidenceOptions, EvidenceRequest, ScreenshotTarget, capture_evidence, capture_evidence_in,
    recount_mark_colours, recount_mark_colours_per_sheet,
};
pub use scenario::{ScenarioFile, parse_scenarios};
pub use series::{END_CONDITION, MAX_SERIES_RUNS, SERIES_PAUSE, SeriesRequest, load_series};
pub use session::{capture, capture_in};
pub use workbook::{
    WorkbookView, capture_workbook, capture_workbook_evidence, public_workbook_views,
};

/// The default total time limit of a whole-workbook capture (every view together; each view
/// also keeps [`CaptureOptions::time_limit`]).
pub const DEFAULT_WORKBOOK_TIME_LIMIT: Duration = Duration::from_secs(60 * 60);

/// The default total time limit of a capture: well above the slowest evidence capture of 30
/// public workbooks (274 s), so that in practice only a view that does not settle reaches it.
pub const DEFAULT_TIME_LIMIT: Duration = Duration::from_secs(20 * 60);

/// The default of [`CaptureOptions::read_deadline`]. A state read with domains makes two calls
/// per filter, which on a dashboard of many worksheets and filters can take longer.
pub const DEFAULT_READ_DEADLINE: Duration = Duration::from_secs(120);

/// Version of the harness, recorded in every capture's provenance.
pub const HARNESS_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Diagnostic codes of the harness.
pub mod codes {
    use rfm_ir::DiagnosticCode;

    /// The view did not become interactive and was reloaded.
    pub const LOAD_RETRIED: DiagnosticCode = DiagnosticCode::from_static("ORC0001");
    /// A hidden published sheet was skipped.
    pub const HIDDEN_SHEET_SKIPPED: DiagnosticCode = DiagnosticCode::from_static("ORC0002");
    /// Resetting the view did not restore its state; the view was reloaded.
    pub const RESET_RELOADED: DiagnosticCode = DiagnosticCode::from_static("ORC0003");
    /// Tableau reported number format keys the capture format does not know.
    pub const UNKNOWN_FORMAT_KEYS: DiagnosticCode = DiagnosticCode::from_static("ORC0004");
    /// A row cap was applied.
    pub const ROW_CAP: DiagnosticCode = DiagnosticCode::from_static("ORC0005");
    /// A parameter has an unknown allowable-values type.
    pub const UNKNOWN_ALLOWABLE: DiagnosticCode = DiagnosticCode::from_static("ORC0006");
    /// A sheet the workbook lists could not be read at its own address; its worksheets are
    /// absent from a whole-workbook capture.
    pub const LISTED_VIEW_FAILED: DiagnosticCode = DiagnosticCode::from_static("ORC0007");
    /// A worksheet's summary data leaves a field on the marks card for all layers Null on
    /// every row of one layer while another layer's rows hold it; recorded on the worksheet as
    /// its `layerNullFields`.
    pub const LAYER_NULL_FIELDS: DiagnosticCode = DiagnosticCode::from_static("ORC0008");
    /// A view reloaded to reset it restored other saved selections than its first load; its
    /// sheet, parameters and filters matched, so the scenario went ahead.
    pub const SAVED_SELECTIONS_VARIED: DiagnosticCode = DiagnosticCode::from_static("ORC0009");
}

/// A progress callback: receives one human-readable line per step of the capture.
pub type Progress = Arc<dyn Fn(&str) + Send + Sync>;

/// What to capture.
#[derive(Debug, Clone)]
pub struct CaptureRequest {
    /// The view's URL, for example `https://public.tableau.com/views/<workbook>/<view>`.
    pub view_url: String,
    /// The scenarios, in order. The default scenario (no steps) is always captured first; list
    /// it explicitly only to choose its position, which must then be first.
    pub scenarios: Vec<Scenario>,
    /// How to capture.
    pub options: CaptureOptions,
}

impl CaptureRequest {
    /// A request for the default scenario with default options.
    #[must_use]
    pub fn new(view_url: impl Into<String>) -> Self {
        Self {
            view_url: view_url.into(),
            scenarios: Vec::new(),
            options: CaptureOptions::default(),
        }
    }
}

/// How to capture.
#[derive(Clone)]
pub struct CaptureOptions {
    /// Published sheets to visit, by name; all visible published sheets when empty.
    pub sheets: Vec<String>,
    /// Whether to read every worksheet's visual specification.
    pub visual_spec: bool,
    /// Whether to read each filter's database and relevant domains with the state.
    pub domains: bool,
    /// How long the view may take to become interactive, per attempt.
    pub load_timeout: Duration,
    /// Timeout of a single Embedding API call.
    pub call_timeout: Duration,
    /// How long reading one worksheet's data, or the effective state, may take in total.
    pub read_deadline: Duration,
    /// Timeout of activating a sheet or story point (slower than other calls).
    pub activation_timeout: Duration,
    /// How many times to reload a view that does not become interactive.
    pub load_retries: u32,
    /// Pause after a scenario's steps before reading, so dependent sheets finish refreshing.
    /// Not counted in any timing.
    pub settle: Duration,
    /// Stop reading a worksheet after this many rows (debugging only: such data must not be
    /// used by gates and is flagged with `ORC0005`).
    pub max_rows: Option<u64>,
    /// Rows per page when reading summary data.
    pub page_rows: u32,
    /// Size of the embedded view in CSS pixels.
    pub viewport: Size,
    /// The device pixel ratio to render at (1: as the app is rendered for the gates). Evidence
    /// screenshots are taken in CSS pixels whatever the ratio: the browser downsamples them.
    pub device_scale_factor: f64,
    /// Force this IANA time zone (for example `Asia/Tokyo`) on the page and every frame in it,
    /// rather than the machine's. What Tableau shows for `TODAY()`, `NOW()` and relative dates
    /// can depend on it; the capture records the zone either way.
    pub time_zone: Option<String>,
    /// Load each view with `:refresh=yes`, so that the server computes it afresh rather than
    /// answering from its cache of the view, which can hold values computed on an earlier day
    /// (on by default; off for a server that refuses it, and for testing). The capture records
    /// which it was in its provenance's `refreshed`.
    pub refresh: bool,
    /// How long [`capture`] and [`capture_evidence`] may take in all, browser start included;
    /// `None` for no limit. When it passes, the browser's process tree is stopped and the result
    /// is [`OracleError::TimedOut`]. Captures in a browser the caller started ([`capture_in`],
    /// [`capture_evidence_in`]) are not limited: stopping a shared browser would stop the other
    /// captures in it. An evidence capture's slider stepping gives way ahead of the limit in
    /// either case, so that the rest of the capture can finish.
    pub time_limit: Option<Duration>,
    /// The browser to use when [`capture`] launches one.
    pub launch: LaunchOptions,
    /// Receives progress lines.
    pub progress: Option<Progress>,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            sheets: Vec::new(),
            visual_spec: true,
            domains: false,
            load_timeout: Duration::from_secs(90),
            call_timeout: Duration::from_secs(30),
            read_deadline: DEFAULT_READ_DEADLINE,
            activation_timeout: Duration::from_secs(60),
            load_retries: 2,
            settle: Duration::from_millis(500),
            max_rows: None,
            page_rows: 10_000,
            viewport: Size {
                width: 1600,
                height: 1100,
            },
            device_scale_factor: 1.0,
            time_zone: None,
            refresh: true,
            time_limit: Some(DEFAULT_TIME_LIMIT),
            launch: LaunchOptions::default(),
            progress: None,
        }
    }
}

impl fmt::Debug for CaptureOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CaptureOptions")
            .field("sheets", &self.sheets)
            .field("visual_spec", &self.visual_spec)
            .field("domains", &self.domains)
            .field("load_timeout", &self.load_timeout)
            .field("call_timeout", &self.call_timeout)
            .field("read_deadline", &self.read_deadline)
            .field("activation_timeout", &self.activation_timeout)
            .field("load_retries", &self.load_retries)
            .field("settle", &self.settle)
            .field("max_rows", &self.max_rows)
            .field("page_rows", &self.page_rows)
            .field("viewport", &self.viewport)
            .field("device_scale_factor", &self.device_scale_factor)
            .field("time_zone", &self.time_zone)
            .field("refresh", &self.refresh)
            .field("time_limit", &self.time_limit)
            .field("launch", &self.launch)
            .field("progress", &self.progress.as_ref().map(|_| "callback"))
            .finish()
    }
}

/// Why a capture could not be produced at all. Failures limited to part of the view (one
/// worksheet, one scenario) are recorded in the capture instead.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OracleError {
    /// No browser was found.
    #[error("no browser found: {0}")]
    BrowserNotFound(String),
    /// The browser could not be started.
    #[error("cannot start the browser `{}`", path.display())]
    BrowserLaunch {
        /// The executable.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The browser started but did not become usable.
    #[error("the browser did not start: {0}")]
    BrowserStart(String),
    /// The temporary profile could not be created.
    #[error("cannot create the browser profile")]
    Profile(#[source] std::io::Error),
    /// The local host page server could not be started.
    #[error("cannot serve the host page")]
    HostServer(#[source] std::io::Error),
    /// The DevTools connection failed.
    #[error(transparent)]
    Cdp(#[from] CdpError),
    /// The request is invalid (bad URL, unknown sheet, bad scenario).
    #[error("invalid capture request: {0}")]
    InvalidRequest(String),
    /// The workbook's list of sheets could not be read (a whole-workbook capture).
    #[error("cannot list the workbook's sheets at `{url}`: {message}")]
    Listing {
        /// The listing's address.
        url: String,
        /// What went wrong.
        message: String,
    },
    /// The capture did not finish within its total time limit
    /// ([`CaptureOptions::time_limit`]); the browser's process tree was stopped. It concerns
    /// this view only: a batch can go on with the next one.
    #[error(
        "the capture did not finish within {} s (last step: {during}); the browser was stopped",
        limit.as_secs()
    )]
    TimedOut {
        /// The limit.
        limit: Duration,
        /// The last progress step reached before the limit passed (empty when none).
        during: String,
    },
    /// The view never became interactive.
    #[error("the view did not load after {attempts} attempt(s): {message}")]
    LoadFailed {
        /// Load attempts made.
        attempts: u32,
        /// The last failure.
        message: String,
    },
    /// Tableau failed a call the whole capture depends on.
    #[error("{action} failed: {failure}")]
    Tableau {
        /// What the harness was doing.
        action: String,
        /// Tableau's failure.
        failure: Failure,
    },
    /// The page script threw or is missing.
    #[error("the page script failed: {0}")]
    PageScript(String),
    /// The page script returned something the harness cannot decode.
    #[error("unexpected result from `{function}`: {message}")]
    Payload {
        /// The page script function.
        function: String,
        /// What was wrong.
        message: String,
    },
    /// A scenario file is invalid.
    #[error("invalid scenarios: {0}")]
    Scenarios(String),
    /// The requested time zone was not in force on the page or one of its frames.
    #[error("the time zone could not be forced: {0}")]
    TimeZone(String),
    /// A file the harness writes (a screenshot) could not be written.
    #[error("cannot write `{}`", path.display())]
    Io {
        /// The file or directory.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// A stored file the harness reads back (a screenshot) could not be read or decoded.
    #[error("cannot read `{}`: {message}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
}
