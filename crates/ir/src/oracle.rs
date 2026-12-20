//! Oracle capture format.
//!
//! The oracle is the source tool's own rendering of a view: a headless browser embeds the
//! published view through Tableau's Embedding API and reads back, for each scenario (a dashboard
//! state), every sheet's layout and every worksheet's summary data and visual specification.
//! The gates compare the migrated app against these captures.
//!
//! An [`OracleCapture`] is a single JSON document. Everything in it is comparable between two
//! runs against the same view except the [`Provenance`] block, the `timings` blocks and the
//! diagnostics; [`OracleCapture::strip_volatile`] clears those.
//!
//! The format fails closed: data that could not be read is recorded as a [`Failure`] with a
//! machine-readable [`FailureReason`], never as an empty table. [`OracleCapture::failures`]
//! lists every place where data is missing.

mod evidence;
mod scenario;
mod sheet;
mod state;
mod value;
mod workbook;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Diagnostics;

pub use evidence::{
    Axis, AxisTitle, ColourCluster, ColourCount, ColourCoverage, ColourSource, Control,
    ControlKind, ControlList, ControlMember, ControlMode, CoverageStatus, CustomShape,
    DomainMember, DonutHole, Evidence, EvidenceCapture, EvidenceFailure, EvidenceTimings,
    FieldLabelBox, HeaderBand, HeaderCell, HeaderGroup, HeaderLabel, HeaderLevel, HeaderLocation,
    HeaderOrder, HoverMethod, HoverOutcome, HoverPlan, HoverReason, HoverStop, HoveredMark,
    LabelLayer, LabelLine, LabelRun, LabelSet, LabelStyle, LabelValue, Legend, LegendContent,
    LegendEntry, MapExtent, MapMark, MapMarks, MapMarksSource, MapProjection, MapScale, MapView,
    MarkColours, MarkGeometry, MarkLabel, MarkValue, OrderLevel, OrderMember, OrderSide, Point,
    Rect, ScenarioEvidence, Screenshot, SheetEvidence, SheetEvidenceTimings, SliderStops,
    StrokeReading, TextBlock, TextLine, TextRole, TextRun, TooltipHover, TooltipSample, TooltipViz,
    ViewportFit, VizAxes, Zone, ZoneLabels, ZoneOrder, ZoneShapes, ZoneTooltips, plain_lines,
};
pub use scenario::{
    ClickTarget, DEFAULT_SCENARIO_ID, DatePeriod, DateRange, FilterUpdateMode, NO_MARK_SELECTED,
    RangeNullOption, Scenario, SelectionMode, Step,
};
pub use sheet::{
    Column, DashboardObject, DataCapture, Encoding, LayerNullField, MarksSpecification,
    NumberFormat, Position, SheetCapture, SheetSize, SheetTimings, Size, SpecField, StoryPointRef,
    SummaryData, VisualSpecCapture, VisualSpecification, WorksheetCapture, WorksheetTimings,
};
pub use state::{
    AllowableValues, DomainCapture, EffectiveState, FilterCapture, FilterDomains, FilterState,
    HighlightCapture, HighlightPane, HighlightTable, NullAxisMarks, Parameter, ParameterValue,
    RelativeDateState, SelectionState, SelectionTable, WorksheetFilters,
};
pub use value::{DataValue, NativeValue, NonFinite};
pub use workbook::{ListedSheet, ListedStatus, ViewProvenance};

/// Version of the capture format. Incremented on every incompatible change, and on additions a
/// reader may want to detect: version 2 added the optional rendered evidence
/// ([`EvidenceCapture`]); version 3 added whole-workbook captures, whose sheets can be read
/// from other views than the published one ([`SheetCapture::view`],
/// [`CaptureSource::workbook_sheets`], [`Provenance::views`]); version 4 added the text Tableau
/// draws on the marks ([`SheetEvidence::labels`]); version 5 the order in which it displays the
/// headers ([`SheetEvidence::order`]). Older documents read unchanged.
pub const ORACLE_SCHEMA_VERSION: u32 = 5;

/// Everything the oracle captured for one view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OracleCapture {
    /// Version of this format: [`ORACLE_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The view that was captured.
    pub source: CaptureSource,
    /// When, with what and by what the capture was made; volatile.
    pub provenance: Provenance,
    /// Load durations; volatile.
    pub timings: CaptureTimings,
    /// The workbook's parameters as the view opens, sorted by name.
    pub parameters: Vec<Parameter>,
    /// One capture per scenario, in the requested order. The first is always the default
    /// scenario (no steps).
    pub scenarios: Vec<ScenarioCapture>,
    /// Non-fatal findings of the harness (codes `ORC…`); volatile.
    #[serde(default, skip_serializing_if = "Diagnostics::is_empty")]
    pub diagnostics: Diagnostics,
    /// What Tableau rendered, read from the page (tooltips, styled text, legends, controls,
    /// axes, mark colours, screenshots). Absent from data captures: the evidence capture writes
    /// it as its own document beside them; a tool may carry both in one file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<EvidenceCapture>,
}

impl OracleCapture {
    /// Clears everything that legitimately differs between two runs against the same view:
    /// provenance, timings and diagnostics. Two captures of an unchanged view in the same
    /// viewport are expected to be equal after this.
    pub fn strip_volatile(&mut self) {
        self.provenance = Provenance::default();
        self.timings = CaptureTimings::default();
        self.diagnostics = Diagnostics::new();
        if let Some(evidence) = &mut self.evidence {
            evidence.strip_volatile();
        }
        for scenario in &mut self.scenarios {
            scenario.timings = ScenarioTimings::default();
            for sheet in &mut scenario.sheets {
                sheet.timings = SheetTimings::default();
                for worksheet in &mut sheet.worksheets {
                    worksheet.timings = WorksheetTimings::default();
                }
            }
        }
    }

    /// Every place where requested data is missing: failed scenarios, selections or filters of
    /// the effective state that could not be read, sheets that could not be visited and
    /// worksheets whose summary data could not be read. A capture with any such failure is
    /// partial. Visual specification failures are listed separately by
    /// [`OracleCapture::visual_spec_failures`] because they do not make the data partial.
    #[must_use]
    pub fn failures(&self) -> Vec<FailureLocation<'_>> {
        let mut out = Vec::new();
        for scenario in &self.scenarios {
            if let Some(failure) = &scenario.failure {
                out.push(FailureLocation::new(scenario, None, None, failure));
            }
            for selection in &scenario.state.selections {
                if let Some(failure) = &selection.failure {
                    out.push(FailureLocation::state(
                        scenario,
                        &selection.worksheet,
                        failure,
                    ));
                }
            }
            for filters in &scenario.state.filters {
                if let FilterCapture::Failed(failure) = &filters.filters {
                    out.push(FailureLocation::state(
                        scenario,
                        &filters.worksheet,
                        failure,
                    ));
                }
            }
            for sheet in &scenario.sheets {
                if let Some(failure) = &sheet.failure {
                    out.push(FailureLocation::new(scenario, Some(sheet), None, failure));
                }
                for worksheet in &sheet.worksheets {
                    if let Some(failure) = worksheet.data.failure() {
                        out.push(FailureLocation::new(
                            scenario,
                            Some(sheet),
                            Some(worksheet),
                            failure,
                        ));
                    }
                }
            }
        }
        out
    }

    /// Every worksheet whose highlighted marks could not be read or decoded in full. Listed apart
    /// from [`OracleCapture::failures`]: highlighting is read from Tableau's own model, not the
    /// Embedding API, and does not make the data partial.
    #[must_use]
    pub fn highlight_failures(&self) -> Vec<FailureLocation<'_>> {
        let mut out = Vec::new();
        for scenario in &self.scenarios {
            for highlight in scenario.state.highlights.iter().flatten() {
                if let Some(failure) = &highlight.failure {
                    out.push(FailureLocation::state(
                        scenario,
                        &highlight.worksheet,
                        failure,
                    ));
                }
            }
        }
        out
    }

    /// Every worksheet whose visual specification was requested but could not be read.
    #[must_use]
    pub fn visual_spec_failures(&self) -> Vec<FailureLocation<'_>> {
        let mut out = Vec::new();
        for scenario in &self.scenarios {
            for sheet in &scenario.sheets {
                for worksheet in &sheet.worksheets {
                    if let Some(failure) = worksheet
                        .visual_specification
                        .as_ref()
                        .and_then(VisualSpecCapture::failure)
                    {
                        out.push(FailureLocation::new(
                            scenario,
                            Some(sheet),
                            Some(worksheet),
                            failure,
                        ));
                    }
                }
            }
        }
        out
    }

    /// The capture of the scenario with the given id.
    #[must_use]
    pub fn scenario(&self, id: &str) -> Option<&ScenarioCapture> {
        self.scenarios.iter().find(|scenario| scenario.id == id)
    }

    /// Whether some sheets were read from other views than the published one (a whole-workbook
    /// capture that found sheets the published view does not reach).
    #[must_use]
    pub fn is_merged(&self) -> bool {
        self.scenarios
            .iter()
            .flat_map(|scenario| &scenario.sheets)
            .any(|sheet| sheet.view.is_some())
    }

    /// When the view a sheet was read from was captured (RFC 3339 in UTC): the instant at which
    /// a worksheet that reads the clock is judged. `view` is [`SheetCapture::view`]; `None`, or
    /// a view the provenance does not list, is the published view.
    #[must_use]
    pub fn captured_at(&self, view: Option<&str>) -> &str {
        view.and_then(|url| self.provenance.views.iter().find(|v| v.url == url))
            .map_or(self.provenance.captured_at.as_str(), |v| {
                v.captured_at.as_str()
            })
    }
}

/// Where a [`Failure`] was recorded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FailureLocation<'a> {
    /// Scenario id.
    pub scenario: &'a str,
    /// Sheet name, unless the scenario itself failed.
    pub sheet: Option<&'a str>,
    /// Story point index, when the sheet was visited through a story point.
    pub story_point: Option<u32>,
    /// Worksheet name, when a worksheet failed.
    pub worksheet: Option<&'a str>,
    /// The failure.
    pub failure: &'a Failure,
}

impl<'a> FailureLocation<'a> {
    fn new(
        scenario: &'a ScenarioCapture,
        sheet: Option<&'a SheetCapture>,
        worksheet: Option<&'a WorksheetCapture>,
        failure: &'a Failure,
    ) -> Self {
        Self {
            scenario: &scenario.id,
            sheet: sheet.map(|sheet| sheet.name.as_str()),
            story_point: sheet.and_then(|sheet| sheet.story_point.as_ref().map(|p| p.index)),
            worksheet: worksheet.map(|worksheet| worksheet.name.as_str()),
            failure,
        }
    }

    const fn state(
        scenario: &'a ScenarioCapture,
        worksheet: &'a str,
        failure: &'a Failure,
    ) -> Self {
        Self {
            scenario: scenario.id.as_str(),
            sheet: None,
            story_point: None,
            worksheet: Some(worksheet),
            failure,
        }
    }
}

impl std::fmt::Display for FailureLocation<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "scenario `{}`", self.scenario)?;
        if let Some(sheet) = self.sheet {
            write!(f, ", sheet `{sheet}`")?;
        }
        if let Some(point) = self.story_point {
            write!(f, " (story point {point})")?;
        }
        if let Some(worksheet) = self.worksheet {
            write!(f, ", worksheet `{worksheet}`")?;
        }
        write!(f, ": {}", self.failure)
    }
}

/// Why something could not be captured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    /// Machine-readable reason.
    pub reason: FailureReason,
    /// What Tableau or the harness said, for humans.
    pub message: String,
    /// For a scenario failure, the zero-based index of the step that failed. Absent when the
    /// failure happened before the steps (for example during the reset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
}

impl Failure {
    /// Creates a failure.
    #[must_use]
    pub fn new(reason: FailureReason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            step: None,
        }
    }

    /// Sets the index of the failed step.
    #[must_use]
    pub const fn at_step(mut self, step: u32) -> Self {
        self.step = Some(step);
        self
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.reason.as_str())?;
        if let Some(step) = self.step {
            write!(f, " at step {step}")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// Machine-readable reason of a [`Failure`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum FailureReason {
    /// The worksheet is shown by a story point; Tableau's Embedding API returns no summary data
    /// for such worksheets.
    StoryContained,
    /// Tableau returned a result without columns.
    NoColumns,
    /// An Embedding API call did not complete in time.
    Timeout,
    /// An Embedding API call failed; the message holds Tableau's error.
    ApiError,
    /// The rows read do not add up to the row count Tableau reported.
    RowCountMismatch,
    /// Tableau reported that it capped the rows it returns, so the data is incomplete.
    RowCountLimited,
    /// Tableau returned something the harness could not interpret.
    InvalidResult,
    /// The view could not be restored to its original state before the scenario.
    ResetFailed,
    /// A step did not take effect (for example a parameter kept its old value).
    StepFailed,
    /// A selection or filter step matched nothing.
    NoMatch,
    /// A sheet or worksheet named by the request or a step does not exist.
    SheetNotFound,
    /// Tableau shows an error in place of the sheet (for example: its data source cannot be
    /// read); the message holds Tableau's text. What is on screen is not the view.
    ViewError,
    /// Tableau's application model, which the rendered evidence reads some sections from, was
    /// not found on the page.
    NoModel,
    /// Tableau's model has nothing for the object read (for example no scene for a zone).
    NotFound,
    /// What Tableau's model holds contradicts itself (for example a mark that names no pane).
    Inconsistent,
    /// There is more than the harness reads; nothing was recorded rather than a part.
    TooMany,
    /// Tableau rendered the view on its server as images: the page holds no scene to read.
    ServerRendered,
}

impl FailureReason {
    /// The reason as serialized, for example `storyContained`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StoryContained => "storyContained",
            Self::NoColumns => "noColumns",
            Self::Timeout => "timeout",
            Self::ApiError => "apiError",
            Self::RowCountMismatch => "rowCountMismatch",
            Self::RowCountLimited => "rowCountLimited",
            Self::InvalidResult => "invalidResult",
            Self::ResetFailed => "resetFailed",
            Self::StepFailed => "stepFailed",
            Self::NoMatch => "noMatch",
            Self::SheetNotFound => "sheetNotFound",
            Self::ViewError => "viewError",
            Self::NoModel => "noModel",
            Self::NotFound => "notFound",
            Self::Inconsistent => "inconsistent",
            Self::TooMany => "tooMany",
            Self::ServerRendered => "serverRendered",
        }
    }
}

/// The type of a sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SheetType {
    /// A dashboard.
    Dashboard,
    /// A worksheet.
    Worksheet,
    /// A story.
    Story,
}

/// The view that was captured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSource {
    /// The view URL as requested.
    pub view_url: String,
    /// The workbook name as Tableau reports it.
    pub workbook: String,
    /// The sheet that is active when the view opens.
    pub initial_sheet: String,
    /// The published sheets (tabs), in Tableau's order.
    pub published_sheets: Vec<PublishedSheet>,
    /// The size of the embedded view, in CSS pixels. Dashboard object positions depend on it.
    pub viewport: Size,
    /// For a whole-workbook capture, every sheet the workbook lists, hidden ones included, in
    /// the listing's order, with what was done with it. Empty for a capture of one view.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workbook_sheets: Vec<ListedSheet>,
}

/// A published sheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublishedSheet {
    /// Sheet name.
    pub name: String,
    /// Sheet type.
    pub sheet_type: SheetType,
    /// The sheet's own URL, when Tableau reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether the sheet is hidden. Hidden sheets are not visited.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// How the capture was made; volatile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    /// When the capture started, RFC 3339 in UTC.
    pub captured_at: String,
    /// The browser that ran Tableau.
    pub browser: BrowserInfo,
    /// Version of the harness (the rayfin-migrate version).
    pub harness_version: String,
    /// URL of the Embedding API script that was loaded.
    pub embedding_api: String,
    /// The clock the page ran on, besides `captured_at`; absent in captures made before it was
    /// recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<CaptureClock>,
    /// Whether the view (and every other view a whole-workbook capture opened) was loaded with
    /// `:refresh=yes`, which asks the server to compute it afresh rather than answer from its
    /// cache of the view: `true` by default, `false` for a capture told not to ask
    /// (`--no-refresh`). Absent in captures made before it was recorded, which were loaded
    /// without it unless their view URL carried it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refreshed: Option<bool>,
    /// For a whole-workbook capture, when each other view that was opened was read, in the
    /// order they were opened. The fields above are the published view's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<ViewProvenance>,
}

/// The clock the page ran on. What Tableau shows for `TODAY()`, `NOW()` and a relative date
/// filter depends on the date at `captured_at` in the zone Tableau evaluates the clock in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptureClock {
    /// The browser's IANA time zone as the page reports it
    /// (`Intl.DateTimeFormat().resolvedOptions().timeZone`), for example `America/Los_Angeles`.
    pub time_zone: String,
    /// Whether the harness forced that zone on the page and every frame in it
    /// (`Emulation.setTimezoneOverride`), rather than the machine's own.
    pub forced: bool,
}

/// The browser that ran Tableau.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrowserInfo {
    /// Browser name, for example `Edge`, `Chrome` or `Chromium`.
    pub name: String,
    /// Browser version, for example `140.0.3485.54`.
    pub version: String,
    /// The browser's user agent.
    pub user_agent: String,
}

/// Load durations, in milliseconds; volatile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTimings {
    /// From navigation to Tableau's `firstinteractive` event, on the successful attempt.
    pub first_interactive_ms: u64,
    /// Number of attempts needed to load the view (1 when the first succeeded).
    pub load_attempts: u32,
    /// The whole capture, from browser launch to the last scenario.
    pub total_ms: u64,
}

/// One scenario: the steps applied after resetting the view, the resulting state, and every
/// sheet as it then appears.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioCapture {
    /// Scenario id.
    pub id: String,
    /// The steps, as requested.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// Why the scenario could not be completed. When present, `sheets` is empty and `state`
    /// is what could be read after the failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// What each applied selection step (`selectMarks`, `selectByClick`) did, in step order. Such
    /// a step is accepted when it selects the mark or when a parameter action of the mark takes
    /// the selection and changes a parameter; this says which. Absent for other steps and in
    /// captures taken before it was recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub step_effects: Vec<StepEffect>,
    /// The complete effective state after the steps.
    pub state: EffectiveState,
    /// One capture per visited published sheet, or per story point for a story, in published
    /// order then story point order.
    #[serde(default)]
    pub sheets: Vec<SheetCapture>,
    /// Durations; volatile.
    pub timings: ScenarioTimings,
}

/// What one applied selection step did, read right after Tableau applied it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StepEffect {
    /// The step's index in `steps`.
    pub step: u32,
    /// Marks selected on the step's worksheet right after the step (`getSelectedMarksAsync`;
    /// for a click, the marks of the selection Tableau announced for it).
    pub selected_marks: u64,
    /// The parameters whose value the step changed (a parameter action), by name.
    #[serde(default)]
    pub parameters_changed: Vec<String>,
    /// The marks counted in `selected_marks`, in the form of the state's `selections`: read at
    /// the same moment, before the next step, so a selection that a later step replaces or
    /// clears is still known. No table when the step selected no mark (a parameter action took
    /// the selection). Absent in captures taken before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<SelectionState>,
}

/// Scenario durations, in milliseconds; volatile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioTimings {
    /// Time to restore the original state before the scenario. Absent when the view was
    /// already in its original state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_ms: Option<u64>,
    /// How long Tableau took to apply each step, in step order.
    #[serde(default)]
    pub steps_ms: Vec<u64>,
    /// The whole scenario, including reading every sheet.
    pub total_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Diagnostic, DiagnosticCode};
    use serde_json::json;

    fn worksheet(
        name: &str,
        data: DataCapture,
        spec: Option<VisualSpecCapture>,
    ) -> WorksheetCapture {
        WorksheetCapture {
            name: name.into(),
            data,
            visual_specification: spec,
            layer_null_fields: Vec::new(),
            timings: WorksheetTimings {
                read_ms: 12,
                visual_spec_ms: Some(3),
            },
        }
    }

    fn sample() -> OracleCapture {
        let captured = DataCapture::Captured(SummaryData {
            columns: vec![Column {
                field_name: "Region".into(),
                field_id: Some("[none:Region:nk]".into()),
                data_type: "string".into(),
            }],
            row_count: 2,
            rows: vec![
                vec![DataValue::new(NativeValue::String("North".into()), "North")],
                vec![DataValue::new(NativeValue::Null, "Null")],
            ],
            row_limit: None,
        });
        let failed = DataCapture::Failed(Failure::new(FailureReason::NoColumns, "no columns"));
        let spec_failed =
            VisualSpecCapture::Failed(Failure::new(FailureReason::ApiError, "unsupported"));
        OracleCapture {
            schema_version: ORACLE_SCHEMA_VERSION,
            source: CaptureSource {
                view_url: "https://example.test/views/Book/Overview".into(),
                workbook: "Book".into(),
                initial_sheet: "Overview".into(),
                published_sheets: vec![PublishedSheet {
                    name: "Overview".into(),
                    sheet_type: SheetType::Dashboard,
                    url: None,
                    hidden: false,
                }],
                viewport: Size {
                    width: 1600,
                    height: 1100,
                },
                workbook_sheets: vec![],
            },
            provenance: Provenance {
                captured_at: "2030-01-01T00:00:00Z".into(),
                browser: BrowserInfo {
                    name: "Edge".into(),
                    version: "1.0".into(),
                    user_agent: "ua".into(),
                },
                harness_version: "0.1.0".into(),
                embedding_api: "https://example.test/api.js".into(),
                clock: None,
                refreshed: None,
                views: vec![],
            },
            timings: CaptureTimings {
                first_interactive_ms: 2000,
                load_attempts: 1,
                total_ms: 9000,
            },
            parameters: vec![],
            scenarios: vec![ScenarioCapture {
                id: DEFAULT_SCENARIO_ID.into(),
                steps: vec![],
                failure: None,
                step_effects: vec![],
                state: EffectiveState {
                    active_sheet: "Overview".into(),
                    ..EffectiveState::default()
                },
                sheets: vec![SheetCapture {
                    name: "Overview".into(),
                    sheet_type: SheetType::Dashboard,
                    view: None,
                    story_point: Some(StoryPointRef {
                        story: "Story".into(),
                        index: 2,
                        caption: String::new(),
                    }),
                    failure: None,
                    size: None,
                    objects: vec![],
                    worksheets: vec![
                        worksheet("Good", captured, Some(spec_failed)),
                        worksheet("Bad", failed, None),
                    ],
                    timings: SheetTimings {
                        activate_ms: Some(5),
                    },
                }],
                timings: ScenarioTimings {
                    reset_ms: Some(1),
                    steps_ms: vec![],
                    total_ms: 50,
                },
            }],
            diagnostics: [Diagnostic::info(
                DiagnosticCode::from_static("ORC0001"),
                "retried",
            )]
            .into_iter()
            .collect(),
            evidence: None,
        }
    }

    #[test]
    fn failures_list_data_failures_and_spec_failures_separately() {
        let capture = sample();
        let failures = capture.failures();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].worksheet, Some("Bad"));
        assert_eq!(failures[0].story_point, Some(2));
        assert_eq!(failures[0].failure.reason, FailureReason::NoColumns);
        assert_eq!(
            failures[0].to_string(),
            "scenario `default`, sheet `Overview` (story point 2), worksheet `Bad`: noColumns: no columns"
        );
        let spec = capture.visual_spec_failures();
        assert_eq!(spec.len(), 1);
        assert_eq!(spec[0].worksheet, Some("Good"));
    }

    #[test]
    fn strip_volatile_leaves_only_comparable_content() {
        let mut a = sample();
        let mut b = sample();
        b.provenance.captured_at = "2031-01-01T00:00:00Z".into();
        b.timings.total_ms = 1;
        b.scenarios[0].sheets[0].worksheets[0].timings.read_ms = 999;
        b.diagnostics = Diagnostics::new();
        assert_ne!(a, b);
        a.strip_volatile();
        b.strip_volatile();
        assert_eq!(a, b);
        let json = serde_json::to_value(&a).unwrap();
        assert!(json.get("diagnostics").is_none());
        assert_eq!(
            json["scenarios"][0]["timings"],
            json!({ "stepsMs": [], "totalMs": 0 })
        );
    }

    #[test]
    fn a_capture_says_whether_its_view_was_loaded_fresh() {
        let mut capture = sample();
        let provenance =
            |capture: &OracleCapture| serde_json::to_value(capture).unwrap()["provenance"].clone();
        assert!(
            provenance(&capture).get("refreshed").is_none(),
            "older captures"
        );
        for refreshed in [true, false] {
            capture.provenance.refreshed = Some(refreshed);
            let json = serde_json::to_value(&capture).unwrap();
            assert_eq!(json["provenance"]["refreshed"], json!(refreshed));
            assert_eq!(
                serde_json::from_value::<OracleCapture>(json).unwrap(),
                capture
            );
        }
    }

    #[test]
    fn statuses_are_tagged_and_round_trip() {
        let capture = sample();
        let json = serde_json::to_value(&capture).unwrap();
        let worksheets = &json["scenarios"][0]["sheets"][0]["worksheets"];
        assert_eq!(worksheets[0]["data"]["status"], "captured");
        assert_eq!(
            worksheets[0]["data"]["rows"][1][0],
            json!({ "value": null, "formatted": "Null" })
        );
        assert_eq!(
            worksheets[1]["data"],
            json!({ "status": "failed", "reason": "noColumns", "message": "no columns" })
        );
        assert_eq!(worksheets[0]["visualSpecification"]["status"], "failed");
        assert_eq!(
            serde_json::from_value::<OracleCapture>(json).unwrap(),
            capture
        );
    }

    #[test]
    fn allowable_values_are_tagged_by_type() {
        let range = AllowableValues::Range {
            min: Some(DataValue::new(NativeValue::Number(1.into()), "1")),
            max: None,
            step_size: Some(1.into()),
            date_step_period: None,
        };
        let json = serde_json::to_value(&range).unwrap();
        assert_eq!(
            json,
            json!({ "type": "range", "min": { "value": 1, "formatted": "1" }, "stepSize": 1 })
        );
        assert_eq!(
            serde_json::from_value::<AllowableValues>(json).unwrap(),
            range
        );
        assert_eq!(
            serde_json::to_value(AllowableValues::All).unwrap(),
            json!({ "type": "all" })
        );
    }
}
