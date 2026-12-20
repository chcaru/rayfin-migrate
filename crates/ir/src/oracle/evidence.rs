//! Rendered evidence: what Tableau draws for a view, read from the rendered page rather than
//! through the Embedding API.
//!
//! The Embedding API describes a worksheet's data and encodings, but not its tooltip text, title
//! styles, legend entries and colours, control modes, axis ticks or the pixels of its marks. The
//! oracle's evidence capture reads those from Tableau's own DOM and canvases in the scripted
//! browser, per scenario and per sheet, and takes a screenshot of each sheet at its native size.
//!
//! None of it is a public API of Tableau: it relies on the class names and structure Tableau
//! renders (see `docs/spikes/oracle-evidence.md`). It fails closed like the data capture: every
//! section is either [`Evidence::Captured`] or [`Evidence::Failed`] with a [`Failure`], and a
//! section that was not requested is absent; nothing that could not be read is recorded as empty.
//!
//! An [`EvidenceCapture`] is its own document, written beside the data capture so that existing
//! captures stay valid; [`super::OracleCapture::evidence`] can also carry it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Failure, ListedSheet, NativeValue, Provenance, SheetSize, SheetType, Size, Step, StoryPointRef,
};
use crate::Diagnostics;

/// The rendered evidence of one view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceCapture {
    /// Version of the oracle format: [`super::ORACLE_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The view URL as requested.
    pub view_url: String,
    /// When, with what and by what the capture was made; volatile.
    pub provenance: Provenance,
    /// The size of the browser viewport in which the view was rendered, in CSS pixels.
    pub viewport: Size,
    /// The device pixel ratio the view was rendered at, when it was not 1 (robustness
    /// experiments; the gates compare captures made at 1, as the app is rendered). Screenshots
    /// and every measure in the document are in CSS pixels whatever the ratio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_scale_factor: Option<f64>,
    /// Font families Tableau had loaded once every sheet was rendered, sorted.
    pub fonts: Evidence<Vec<String>>,
    /// One entry per scenario, in the requested order; the first is the default scenario.
    pub scenarios: Vec<ScenarioEvidence>,
    /// Durations; volatile.
    pub timings: EvidenceTimings,
    /// Non-fatal findings of the harness (codes `ORC…`); volatile.
    #[serde(default, skip_serializing_if = "Diagnostics::is_empty")]
    pub diagnostics: Diagnostics,
    /// For a whole-workbook capture, every sheet the workbook lists and what was done with it,
    /// as in [`super::CaptureSource::workbook_sheets`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workbook_sheets: Vec<ListedSheet>,
}

impl EvidenceCapture {
    /// Clears what legitimately differs between two runs against the same view: provenance,
    /// timings, diagnostics and screenshot digests (anti-aliasing and font hinting change pixels
    /// without changing what is drawn).
    pub fn strip_volatile(&mut self) {
        self.provenance = Provenance::default();
        self.timings = EvidenceTimings::default();
        self.diagnostics = Diagnostics::new();
        for scenario in &mut self.scenarios {
            scenario.total_ms = 0;
            for sheet in &mut scenario.sheets {
                sheet.timings = SheetEvidenceTimings::default();
                if let Some(Evidence::Captured(shot)) = &mut sheet.screenshot {
                    shot.sha256.clear();
                }
                if let Some(Evidence::Captured(shot)) = &mut sheet.marks_screenshot {
                    shot.sha256.clear();
                }
            }
        }
    }

    /// Every requested section that could not be read, with where it is.
    #[must_use]
    pub fn failures(&self) -> Vec<EvidenceFailure<'_>> {
        let mut out = Vec::new();
        if let Evidence::Failed(failure) = &self.fonts {
            out.push(EvidenceFailure::new("", None, "fonts", failure));
        }
        for scenario in &self.scenarios {
            if let Some(failure) = &scenario.failure {
                out.push(EvidenceFailure::new(
                    &scenario.id,
                    None,
                    "scenario",
                    failure,
                ));
            }
            for sheet in &scenario.sheets {
                if let Some(failure) = &sheet.failure {
                    out.push(EvidenceFailure::new(
                        &scenario.id,
                        Some(sheet),
                        "sheet",
                        failure,
                    ));
                }
                for (name, failure) in sheet.section_failures() {
                    out.push(EvidenceFailure::new(
                        &scenario.id,
                        Some(sheet),
                        name,
                        failure,
                    ));
                }
            }
        }
        out
    }
}

/// Where a section of an [`EvidenceCapture`] is missing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvidenceFailure<'a> {
    /// Scenario id; empty for view-level sections.
    pub scenario: &'a str,
    /// The sheet, when the failure is per sheet.
    pub sheet: Option<&'a SheetEvidence>,
    /// The section: `scenario`, `sheet`, `fonts`, `texts`, `legends`, `controls`, `axes`,
    /// `markColours`, `tooltips`, `screenshot` or `marksScreenshot`.
    pub section: &'static str,
    /// Why.
    pub failure: &'a Failure,
}

impl<'a> EvidenceFailure<'a> {
    const fn new(
        scenario: &'a str,
        sheet: Option<&'a SheetEvidence>,
        section: &'static str,
        failure: &'a Failure,
    ) -> Self {
        Self {
            scenario,
            sheet,
            section,
            failure,
        }
    }
}

impl std::fmt::Display for EvidenceFailure<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.scenario.is_empty() {
            write!(f, "scenario `{}`, ", self.scenario)?;
        }
        if let Some(sheet) = self.sheet {
            write!(f, "sheet `{}`", sheet.name)?;
            if let Some(point) = &sheet.story_point {
                write!(f, " (story point {})", point.index)?;
            }
            write!(f, ", ")?;
        }
        write!(f, "{}: {}", self.section, self.failure)
    }
}

/// A section of evidence, or why it could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", content = "value", rename_all = "camelCase")]
pub enum Evidence<T> {
    /// Read.
    Captured(T),
    /// Not read.
    Failed(Failure),
}

impl<T> Evidence<T> {
    /// The value, when captured.
    #[must_use]
    pub const fn captured(&self) -> Option<&T> {
        match self {
            Self::Captured(value) => Some(value),
            Self::Failed(_) => None,
        }
    }

    /// The failure, when not captured.
    #[must_use]
    pub const fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Captured(_) => None,
            Self::Failed(failure) => Some(failure),
        }
    }
}

/// Evidence durations, in milliseconds; volatile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceTimings {
    /// From navigation to Tableau's `firstinteractive` event, on the successful attempt.
    pub first_interactive_ms: u64,
    /// Number of attempts needed to load the view.
    pub load_attempts: u32,
    /// The whole capture, from browser launch to the last scenario.
    pub total_ms: u64,
}

/// The evidence of one scenario: the view reset, the steps applied, then every sheet read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioEvidence {
    /// Scenario id.
    pub id: String,
    /// The steps, as requested.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// Why the scenario could not be completed. When present, `sheets` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// One entry per visited published sheet, or per story point for a story.
    #[serde(default)]
    pub sheets: Vec<SheetEvidence>,
    /// The whole scenario, in milliseconds; volatile.
    pub total_ms: u64,
}

/// What Tableau rendered for one sheet (a dashboard, a worksheet, or a story point's sheet).
///
/// Every rectangle is in CSS pixels relative to the sheet's top-left corner, [`Self::bounds`],
/// like the Embedding API's dashboard object positions. A section is absent when it was not
/// requested or the whole sheet failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetEvidence {
    /// Sheet name.
    pub name: String,
    /// Sheet type.
    pub sheet_type: SheetType,
    /// The view this sheet was read from, when it is not the published view (a whole-workbook
    /// capture); its screenshots are in a subdirectory of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// For a sheet shown by a story point, which point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story_point: Option<StoryPointRef>,
    /// Why the sheet could not be read at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// The rendered sheet's rectangle in the viewport: the union of its zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
    /// The sheet's size settings as the Embedding API reports them (a dashboard's; none for a
    /// worksheet shown alone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<SheetSize>,
    /// How the sheet met the viewport it was read in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<ViewportFit>,
    /// Every visible zone, by id. Ids are the Embedding API's dashboard object ids.
    #[serde(default)]
    pub zones: Vec<Zone>,
    /// Text objects, titles and control and legend titles, as rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texts: Option<Evidence<Vec<TextBlock>>>,
    /// Legends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legends: Option<Evidence<Vec<Legend>>>,
    /// Filter and parameter controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<Evidence<Vec<Control>>>,
    /// Axis tick labels, axis titles and headers per viz zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axes: Option<Evidence<Vec<VizAxes>>>,
    /// Exact colours of the marks canvases per viz zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_colours: Option<Evidence<Vec<MarkColours>>>,
    /// The images each viz zone's custom shape marks are drawn with; a zone not listed draws
    /// none (its marks are not shapes, or are Tableau's built-in shapes). Absent from evidence
    /// captured before it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_shapes: Option<Evidence<Vec<ZoneShapes>>>,
    /// The text Tableau draws on the marks (labels and text marks), per viz zone on screen, read
    /// from its scene. Absent from evidence captured before it was read: unknown, not "no
    /// labels". The section fails `noModel` without Tableau's application model; a zone fails on
    /// its own ([`ZoneLabels::labels`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Evidence<Vec<ZoneLabels>>>,
    /// The order in which Tableau displays each viz zone's discrete headers on screen, read
    /// from its scene's header tree: every member, scrolled out of view included. Absent from
    /// evidence captured before it was read: unknown. The section fails `noModel` without
    /// Tableau's application model; a zone fails on its own ([`ZoneOrder::order`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Evidence<Vec<ZoneOrder>>>,
    /// Tooltips read by hovering marks, per viz zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltips: Option<Evidence<Vec<ZoneTooltips>>>,
    /// A screenshot of the sheet at its rendered size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<Evidence<Screenshot>>,
    /// A screenshot of the same rectangle showing only what the canvases paint (the marks and
    /// the guides drawn with them), on a transparent background: what [`Self::mark_colours`]
    /// counts. Absent when screenshots were not written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marks_screenshot: Option<Evidence<Screenshot>>,
    /// Durations; volatile.
    #[serde(default)]
    pub timings: SheetEvidenceTimings,
}

/// How a sheet met the viewport it was read in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewportFit {
    /// The sheet's size follows the viewport (automatic, at most a size, or at least a size the
    /// viewport meets): it has no size of its own to fit, so it was read once at the viewport,
    /// [`EvidenceCapture::viewport`], without reloading. A viewer's window decides its size.
    pub follows_viewport: bool,
    /// When some zones extend past the viewport, the viewport that would show them all; the
    /// sheet's screenshots then fail by name. Seen on a sheet that follows the viewport with a
    /// floating zone the author placed past its edge (Tableau moves it with the size, so a larger
    /// viewport never shows it whole), and on a fixed size still larger than the viewport after
    /// the capture's reloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needed: Option<Size>,
}

impl SheetEvidence {
    /// The failed sections, by name.
    #[must_use]
    pub fn section_failures(&self) -> Vec<(&'static str, &Failure)> {
        [
            ("texts", self.texts.as_ref().and_then(Evidence::failure)),
            ("legends", self.legends.as_ref().and_then(Evidence::failure)),
            (
                "controls",
                self.controls.as_ref().and_then(Evidence::failure),
            ),
            ("axes", self.axes.as_ref().and_then(Evidence::failure)),
            (
                "markColours",
                self.mark_colours.as_ref().and_then(Evidence::failure),
            ),
            ("labels", self.labels.as_ref().and_then(Evidence::failure)),
            ("order", self.order.as_ref().and_then(Evidence::failure)),
            (
                "tooltips",
                self.tooltips.as_ref().and_then(Evidence::failure),
            ),
            (
                "screenshot",
                self.screenshot.as_ref().and_then(Evidence::failure),
            ),
            (
                "marksScreenshot",
                self.marks_screenshot.as_ref().and_then(Evidence::failure),
            ),
        ]
        .into_iter()
        .filter_map(|(name, failure)| failure.map(|failure| (name, failure)))
        .collect()
    }

    /// The zone with this id.
    #[must_use]
    pub fn zone(&self, id: i64) -> Option<&Zone> {
        self.zones.iter().find(|zone| zone.id == id)
    }
}

/// Per-sheet durations, in milliseconds; volatile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetEvidenceTimings {
    /// Activating the sheet or story point.
    pub activate_ms: u64,
    /// Reading the DOM and canvases.
    pub read_ms: u64,
    /// Hovering marks for tooltips.
    pub tooltips_ms: u64,
    /// Of `tooltipsMs`, reading where the marks are and which (Tableau's scene and the marks'
    /// values).
    #[serde(default)]
    pub tooltip_marks_ms: u64,
    /// Taking the screenshot.
    pub screenshot_ms: u64,
    /// Stepping sliders through their stops ([`Control::stops`]), restoring the view included.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub slider_stops_ms: u64,
    /// Of `readMs`, reading the marks' text ([`SheetEvidence::labels`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub labels_ms: u64,
    /// Of `readMs`, reading the headers' display order ([`SheetEvidence::order`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order_ms: u64,
}

const fn is_zero(value: &u64) -> bool {
    *value == 0
}

const fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}

/// A rectangle in CSS pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

/// A point in CSS pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

/// A rendered dashboard zone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Zone {
    /// Zone id: the Embedding API's dashboard object id.
    pub id: i64,
    /// Tableau's rendered kind (the `tabZone-<kind>` class), for example `viz`, `text`, `title`,
    /// `filter`, `paramctrl`, `color`, `size`, `bitmap`, `layout-flow`.
    pub kind: String,
    /// The rendered rectangle.
    pub rect: Rect,
    /// The dashboard object's name, when the Embedding API reported this id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The worksheet the zone shows, for a worksheet zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// The zone's content box: [`Self::rect`] less the zone's outer padding, its border and
    /// its inner padding. Absent in captures made before it was read, and where Tableau does
    /// not lay the zone out with those boxes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Rect>,
}

/// What a block of formatted text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TextRole {
    /// A dashboard text object.
    Text,
    /// The dashboard title zone.
    DashboardTitle,
    /// A worksheet's title.
    WorksheetTitle,
    /// A legend's title.
    LegendTitle,
    /// A filter or parameter control's title.
    ControlTitle,
}

/// A block of formatted text as rendered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextBlock {
    /// The zone the text is in.
    pub zone: i64,
    /// What the text is.
    pub role: TextRole,
    /// Whether it is shown. A hidden worksheet title is recorded as not shown, with no lines.
    pub shown: bool,
    /// Its rectangle, when shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    /// Its lines, top to bottom, with fields and parameters substituted.
    #[serde(default)]
    pub lines: Vec<TextLine>,
}

impl TextBlock {
    /// The text without styles, lines joined by `\n`.
    #[must_use]
    pub fn plain(&self) -> String {
        plain_lines(&self.lines)
    }
}

/// The lines of formatted text without styles, joined by `\n`.
#[must_use]
pub fn plain_lines(lines: &[TextLine]) -> String {
    lines
        .iter()
        .map(TextLine::plain)
        .collect::<Vec<_>>()
        .join("\n")
}

/// One line of formatted text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextLine {
    /// The line's computed `text-align` (`left`, `center`, `right`, `start`…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// Its styled runs, in order. Empty for a blank line.
    #[serde(default)]
    pub runs: Vec<TextRun>,
    /// How many rows the line takes on screen: more than one when the line wraps. Absent in
    /// captures made before it was read, and for lines with no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u32>,
}

impl TextLine {
    /// The line's text without styles. Runs in different table cells are separated by a tab.
    #[must_use]
    pub fn plain(&self) -> String {
        let mut out = String::new();
        let mut cell = None;
        for run in &self.runs {
            if run.cell.is_some() && cell.is_some() && run.cell != cell {
                out.push('\t');
            }
            cell = run.cell.or(cell);
            out.push_str(&run.text);
        }
        out
    }
}

/// A run of text with one computed style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRun {
    /// The text, with non-breaking spaces turned into spaces.
    pub text: String,
    /// The first family of the computed `font-family`, for example `Tableau Book`.
    pub font_family: String,
    /// Computed font size in CSS pixels (1 pt is 4/3 px).
    pub font_size_px: f64,
    /// Weight: 300 light, 400 regular or book, 500 medium, 600 semibold, 700 bold. Tableau names
    /// the weight in the family and leaves the CSS weight at 400; this takes the family's.
    pub font_weight: u16,
    /// Italic.
    pub italic: bool,
    /// Underlined.
    pub underline: bool,
    /// Computed colour, `#rrggbb`.
    pub color: String,
    /// For text laid out as a table (tooltip lines `label: value`), the zero-based cell index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<u32>,
}

/// A rendered legend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Legend {
    /// The zone it is in.
    pub zone: i64,
    /// The zone's rendered kind: `color`, `size`, `shape`…
    pub kind: String,
    /// The DOM id Tableau gives the legend, which names the worksheet and field it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// The title as plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Entries or ramp.
    pub content: LegendContent,
}

/// What a legend shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LegendContent {
    /// One entry per member.
    Categorical {
        /// Entries in displayed order.
        entries: Vec<LegendEntry>,
        /// Whether the legend scrolls; if so, `entries` may lack members not rendered.
        scrollable: bool,
    },
    /// A continuous colour ramp.
    #[serde(rename_all = "camelCase")]
    Quantitative {
        /// The label at the ramp's start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_label: Option<String>,
        /// The label at the ramp's end.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_label: Option<String>,
        /// Whether the ramp has a centre mark (a diverging palette).
        center_mark: bool,
        /// Tableau's accessible description of the legend.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Colours sampled at 0, 25, 50, 75 and 100 % along the ramp, `#rrggbb`. Empty when the
        /// ramp canvas could not be read.
        stops: Vec<String>,
    },
    /// A legend whose structure the reader does not know.
    Unknown {
        /// Class names found in it, for diagnosis.
        classes: Vec<String>,
    },
}

/// An entry of a categorical legend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegendEntry {
    /// The label as displayed.
    pub label: String,
    /// The swatch colour, `#rrggbb`, when the swatch is a colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Whether the swatch is an image (a shape or size legend).
    pub image: bool,
    /// Whether the entry is highlighted as selected.
    pub selected: bool,
}

/// Whether a control is a filter or a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ControlKind {
    /// A filter card.
    Filter,
    /// A parameter control.
    Parameter,
}

/// How a control is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ControlMode {
    /// A drop-down.
    Dropdown,
    /// A list of radio buttons or check boxes.
    List,
    /// A slider.
    Slider,
    /// A text box.
    TypeIn,
    /// Not recognised; see [`Control::classes`].
    Unknown,
}

/// A rendered filter or parameter control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    /// The zone it is in.
    pub zone: i64,
    /// Filter or parameter.
    pub kind: ControlKind,
    /// Its title as plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// How it is rendered.
    pub mode: ControlMode,
    /// For a list, whether it allows several values (check boxes) or one (radio buttons).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiple: Option<bool>,
    /// The value shown in a drop-down or text box, for example `(All)`, `(Multiple values)` or a
    /// relative-date filter's `Last 3 months`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_value: Option<String>,
    /// A list's members in displayed order, with their selection.
    #[serde(default)]
    pub members: Vec<ControlMember>,
    /// Whether `members` holds every member (false when the list scrolls).
    pub members_complete: bool,
    /// A slider's displayed value labels: the value it is on, or a range's lower and upper bound,
    /// formatted as displayed. For a relative-date filter (a drop-down naming its period), the
    /// dates its picker previews, for example `1/4/2026 to 1/17/2026`, when the picker is shown.
    #[serde(default)]
    pub readouts: Vec<String>,
    /// The value a single-value slider is on, as its handle names it (`aria-valuetext`), read
    /// also when the author hides the readout and nothing on the page prints it. Absent for a
    /// range (two handles) and for other modes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slider_value: Option<String>,
    /// A categorical filter's domain as Tableau's control holds it: every member, in the order
    /// the control lists them (for a slider, its stops after any "(All)" stop), with native
    /// values (a Null member is `null`) and selection. Includes members a scrolling list or a
    /// closed drop-down does not show; never "(All)". Empty for parameters, ranges, and when
    /// Tableau's control could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain: Vec<DomainMember>,
    /// For a single-value slider over a categorical filter's members, whether its first stop is
    /// "(All)" (its handle has one more stop than [`Self::domain`] has members). Absent for other
    /// controls, or when the stops do not add up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_stop: Option<bool>,
    /// For a single-value slider over a categorical filter's members, the label it shows at each
    /// stop, read by stepping it through them (every stop applies the filter) and then returning
    /// it to the stop it was on, with the view checked to be as before. Read in the default
    /// scenario (in every scenario when the capture asks for it), after everything else on the
    /// sheet; absent for other controls, in scenarios not stepped, for a slider with more stops
    /// than the capture steps, and for readers that do not step sliders (an app's). Fails on a
    /// story point (a filter change there can leave the story), when the view could not be
    /// restored, and (`timeout`, "not stepped: time limit") when the capture's time limit came
    /// near before the slider was stepped through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stops: Option<Evidence<SliderStops>>,
    /// A drop-down filter's list as it shows when opened: the members as displayed, in order,
    /// with "(All)" and Null where Tableau lists them. Read by opening the drop-down after
    /// everything else on the sheet was read, and closing it without choosing. Absent for other
    /// modes and for readers that do not open drop-downs (an app's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<Evidence<ControlList>>,
    /// Whether the control offers a search box (a categorical filter's search button); absent
    /// when the control has no such option or it was not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<bool>,
    /// Tableau's class names on the control, for diagnosis.
    #[serde(default)]
    pub classes: Vec<String>,
}

/// A member of a list control as displayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlMember {
    /// The label as displayed.
    pub label: String,
    /// Whether it is selected.
    pub selected: bool,
    /// Whether it is the "(All)" entry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
}

/// A member of a categorical filter's domain (see [`Control::domain`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DomainMember {
    /// The native value; `null` for the Null member.
    pub value: NativeValue,
    /// Whether Tableau's widget holds it as selected. A slider's stop and a single selection agree
    /// with the page; with "(All)" in effect the widget may hold every member unselected, so a
    /// list's selection is read from what it lists.
    pub selected: bool,
}

/// A slider's stops as stepping through them shows them (see [`Control::stops`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SliderStops {
    /// The label at each stop, first to last, as its handle names it (`aria-valuetext`; the
    /// printed readout, when there is one, said the same at every stop): "(All)" first when the
    /// slider offers it.
    pub labels: Vec<String>,
    /// The stop it was on (0 is the first), and was returned to.
    pub start: u32,
}

/// The members a control lists (see [`Control::opened`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlList {
    /// The members as displayed, in order.
    pub members: Vec<ControlMember>,
    /// Whether `members` holds the whole list (scrolled to its end).
    pub complete: bool,
}

/// Axis tick labels, axis titles and headers of one viz zone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VizAxes {
    /// The zone.
    pub zone: i64,
    /// Axes with their tick labels, per side.
    #[serde(default)]
    pub axes: Vec<Axis>,
    /// Axis titles.
    #[serde(default)]
    pub titles: Vec<AxisTitle>,
    /// Header labels, per side: `top` for column headers, `left` for row headers, `bottom`
    /// for discrete headers drawn along the bottom.
    #[serde(default)]
    pub headers: Vec<HeaderGroup>,
    /// The field labels shown above or beside headers (the names of the header fields), per
    /// side: `top` for column field labels above the column headers, `left` for row field
    /// labels (drawn in the corner above the row headers), `bottom` when the column headers
    /// are along the bottom.
    #[serde(default)]
    pub field_labels: Vec<HeaderGroup>,
    /// Whether the reader looked for field labels everywhere Tableau draws them (the margins
    /// and the corner), so that an empty [`Self::field_labels`] means that Tableau shows none.
    /// `false` in captures made before the corner was read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub field_labels_read: bool,
    /// The field labels with their text boxes, relative to the sheet like [`Self::pane`], and
    /// the row Tableau draws them in. Empty when Tableau shows none, and in captures made
    /// before they were read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_label_boxes: Vec<FieldLabelBox>,
    /// The header bands, per side, with their levels and cells, relative to the sheet like
    /// [`Self::pane`]. Empty when the viz has no headers, and in captures made before they
    /// were read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub header_bands: Vec<HeaderBand>,
    /// The panes: the rectangle in which the marks are drawn, relative to the sheet. Absent in
    /// older captures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<Rect>,
    /// Whether Tableau drew the viz as server-rendered image tiles: headers, axes and marks
    /// are then pixels, and none of them can be read from the page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image_tiles: bool,
    /// The zone is a map: what it shows besides its marks. Absent for other charts and in
    /// captures made before maps were read. Tableau's map without a basemap, scale bar or
    /// attribution is known from its worksheet's visual specification (generated latitude and
    /// longitude, or a filled map's marks), when Tableau gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<MapView>,
}

/// What a map shows besides its marks: whether a basemap is drawn under them, and its scale.
/// On a map the scale is what the axes are on a chart: how positions map to the data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapView {
    /// Whether a background is drawn under the marks (Tableau's basemap tiles; the land an app
    /// draws). It is not part of the marks: the marks render hides it, and a zone with one is
    /// scored on the marks renders. On a map Tableau renders as image tiles, the basemap is in
    /// the tiles with the marks: it is known from the credit Tableau prints for it (captures
    /// made before that was read state `false`), and the zone is scored on the pages.
    pub basemap: bool,
    /// The scale bar as Tableau shows it, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<MapScale>,
    /// Ground metres per CSS pixel along a parallel at the map's centre, when the renderer
    /// reports it (the app's probe); for Tableau taken from [`Self::scale`] (see
    /// [`Self::metres_per_pixel`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metres_per_pixel: Option<f64>,
    /// The ground the plot rectangle shows, in degrees: its corners inverted through the
    /// projection. The app's probe reports it; for Tableau it comes from the projection fitted
    /// to the marks ([`MapMarks::projection`]). Absent when neither is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent: Option<MapExtent>,
    /// The projection, `mercator` (Web Mercator) on both sides today. Absent when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<String>,
}

/// A rectangle of the ground, in degrees. Longitudes are not wrapped: east is greater than west,
/// and a view panned across the antimeridian or wider than the world has an edge beyond ±180.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapExtent {
    /// Longitude of the left edge.
    pub west: f64,
    /// Latitude of the bottom edge.
    pub south: f64,
    /// Longitude of the right edge.
    pub east: f64,
    /// Latitude of the top edge.
    pub north: f64,
}

/// Every mark of a map zone with its place on the page and on the ground, and the projection
/// that maps one onto the other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapMarks {
    /// Where each mark's latitude and longitude come from.
    pub source: MapMarksSource,
    /// The field giving the latitude (the last field on the rows) and the longitude (the last
    /// on the columns), as Tableau names them.
    pub latitude_field: String,
    /// See [`Self::latitude_field`].
    pub longitude_field: String,
    /// The marks of Tableau's scene, in its order.
    pub marks: Vec<MapMark>,
    /// The projection fitted to the marks.
    pub projection: MapProjection,
}

/// How a map's marks were given their latitude and longitude.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MapMarksSource {
    /// Each mark's own values, read by selecting the marks.
    Selection,
    /// The worksheet's summary data, which names no mark: its points were matched to the
    /// marks by a projection fitted to both sets as wholes (their means and spreads), each mark
    /// taking the nearest point, and the fit then refined on those pairs. Used where selecting
    /// the marks reads nothing back (an action on select that redraws the sheet).
    SummaryData,
}

/// One mark of a map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapMark {
    /// Tableau's tuple id of the mark.
    pub tuple: u64,
    /// The pane, `[row, column]` of the scene's pane grid.
    pub pane: [u32; 2],
    /// The marks layer, when the selection read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// Where Tableau places the mark, relative to the sheet, in CSS pixels.
    pub x: f64,
    /// See [`Self::x`].
    pub y: f64,
    /// Whether that place is inside the view on screen.
    pub in_view: bool,
    /// The mark's latitude, in degrees: Tableau's generated coordinate (its own geocoding) or
    /// the workbook's field.
    pub lat: f64,
    /// The mark's longitude, in degrees.
    pub lon: f64,
}

/// Web Mercator as Tableau draws one map: a mark at longitude λ and latitude φ (radians) is at
/// `x = originX + scale·λ`, `y = originY − scale·ln tan(π/4 + φ/2)`, in CSS pixels relative to
/// the sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapProjection {
    /// `mercator`.
    pub kind: String,
    /// CSS pixels per radian of longitude.
    pub scale: f64,
    /// Where longitude 0 is, in CSS pixels relative to the sheet.
    pub origin_x: f64,
    /// Where the equator is, in CSS pixels relative to the sheet.
    pub origin_y: f64,
    /// The web map zoom level the scale gives (256 px tiles): `log2(scale·2π / 256)`.
    pub zoom: f64,
    /// The distinct points the fit was made on.
    pub points: u32,
    /// The largest distance between a mark and its point projected, in CSS pixels.
    pub max_residual_px: f64,
    /// Whole worlds (360° of longitude) between the scene's places and where the marks are
    /// drawn: Tableau's scene can place every mark of a view panned across the antimeridian a
    /// world away from the copy it draws. The marks' positions and the origin here are where they
    /// are drawn. Absent when 0.
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub worlds: i32,
    /// The view on screen the extent is taken at, relative to the sheet.
    pub view: Rect,
    /// The ground that view shows.
    pub extent: MapExtent,
}

impl MapView {
    /// Ground metres per CSS pixel: [`Self::metres_per_pixel`], else the scale bar's distance
    /// over its length.
    #[must_use]
    pub fn metres_per_pixel(&self) -> Option<f64> {
        self.metres_per_pixel
            .or_else(|| self.scale.as_ref().and_then(MapScale::metres_per_pixel))
    }
}

/// A map's scale bar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapScale {
    /// The readout as displayed, for example `~3000 mi` or `500 km`.
    pub readout: String,
    /// The bar's length in CSS pixels.
    pub length: f64,
    /// How far the scale is from true over the map, as Tableau states it (`±10000 mi`): large
    /// on a map of a continent or the world, where a Mercator scale varies with latitude.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accuracy: Option<String>,
}

impl MapScale {
    /// The readout's distance over the bar's length, in metres per CSS pixel; `None` when the
    /// readout's number or unit (`mi`, `km`, `m`, `ft`, `nmi`) is not recognised or the bar has
    /// no length.
    #[must_use]
    pub fn metres_per_pixel(&self) -> Option<f64> {
        let metres = distance_metres(&self.readout)?;
        (self.length > 0.0 && metres > 0.0).then(|| metres / self.length)
    }

    /// [`Self::accuracy`] as a fraction of the readout's distance; `None` when either is not
    /// stated or not recognised.
    #[must_use]
    pub fn relative_accuracy(&self) -> Option<f64> {
        let readout = distance_metres(&self.readout)?;
        let accuracy = distance_metres(self.accuracy.as_deref()?)?;
        (readout > 0.0).then(|| accuracy / readout)
    }
}

/// A distance as Tableau's map scale writes it (`~3000 mi`, `±1,000 km`), in metres.
fn distance_metres(text: &str) -> Option<f64> {
    let text = text.trim().trim_start_matches(['~', '±']).trim();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',' || c == '\u{a0}'))
        .unwrap_or(text.len());
    let number: f64 = text[..split]
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .parse()
        .ok()?;
    let unit = match text[split..].trim() {
        "mi" => 1_609.344,
        "km" => 1_000.0,
        "m" => 1.0,
        "ft" => 0.3048,
        "nmi" => 1_852.0,
        _ => return None,
    };
    Some(number * unit)
}

impl VizAxes {
    /// Whether every axis has its own rectangle: one [`Axis`] per axis drawn, ticks in screen
    /// order. Older captures hold one entry per side with the ticks of every axis on that side
    /// concatenated in DOM order.
    #[must_use]
    pub fn per_axis(&self) -> bool {
        self.axes.iter().all(|axis| axis.rect.is_some())
    }
}

/// The tick labels of one axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Axis {
    /// `left`, `right`, `top`, `bottom` or `unknown`.
    pub position: String,
    /// Tick labels as displayed, in screen order: top to bottom for a vertical axis, left to
    /// right for a horizontal one. In older captures (without [`Self::rect`]) one entry per
    /// side, with the ticks of every axis on that side concatenated in DOM order.
    pub ticks: Vec<String>,
    /// The axis's rectangle relative to the sheet. An axis Tableau draws once for several
    /// panes is one axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    /// The axis's length along its direction in CSS pixels: the extent of the pane it spans,
    /// without the overhang of its first and last labels. Reported by the app's probe (its
    /// scale's range); for Tableau, whose axis element spans exactly its panes, absent and taken
    /// from [`Self::rect`] (see [`Self::extent`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
}

impl Axis {
    /// The axis's length along its direction: [`Self::length`], else its rectangle's height for
    /// a vertical axis and width for a horizontal one.
    #[must_use]
    pub fn extent(&self) -> Option<f64> {
        let vertical = self.position == "left" || self.position == "right";
        self.length.or_else(|| {
            self.rect
                .map(|rect| if vertical { rect.height } else { rect.width })
        })
    }
}

/// An axis title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AxisTitle {
    /// `left`, `right`, `top` or `bottom`.
    pub position: String,
    /// The title as displayed.
    pub text: String,
}

/// Header labels on one side of a viz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderGroup {
    /// `left`, `right`, `top`, `bottom` or `unknown`.
    pub position: String,
    /// Labels in DOM order, as displayed.
    pub labels: Vec<String>,
    /// How many of `labels` each header level lists, outer first. Given by the app for a scrolling
    /// table's row headers, which list every row, those out of view too, where Tableau lists the
    /// rows in its own view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<usize>>,
}

/// A field label with where Tableau draws it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldLabelBox {
    /// The side of the panes it belongs to, as in [`VizAxes::headers`].
    pub position: String,
    /// The label, as displayed.
    pub text: String,
    /// The label's text box.
    pub rect: Rect,
    /// The row the field labels are drawn in (the band above or below the column headers),
    /// when Tableau gives them one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<Rect>,
}

/// The headers on one side of a viz: the band they fill, its levels, and their cells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderBand {
    /// `top`, `bottom` (column headers), `left` or `right` (row headers).
    pub position: String,
    /// The band: every header of the side, from the panes' edge to its outer edge.
    pub rect: Rect,
    /// One level per header field, outer level (farthest from the panes) first.
    pub levels: Vec<HeaderLevel>,
}

/// One level of a header band: the headers of one field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderLevel {
    /// The level: the band's length along the panes, and the level's cells across it.
    pub rect: Rect,
    /// The cells along the panes, in screen order.
    pub cells: Vec<HeaderCell>,
}

/// One header cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderCell {
    /// The cell.
    pub rect: Rect,
    /// Its label, when it shows one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<HeaderLabel>,
}

/// A header cell's label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderLabel {
    /// The label, as displayed.
    pub text: String,
    /// Its text box.
    pub rect: Rect,
    /// How many lines the text takes (more than one when the label wraps).
    pub lines: u32,
}

/// The colours painted in a viz zone's panes.
///
/// Older captures ([`ColourSource::CanvasOpaque`]) counted the fully opaque pixels of the
/// zone's canvases, which misses anti-aliased lines; newer ones
/// ([`ColourSource::Screenshot`]) count the pixels of a screenshot of the pane in which
/// everything but what the canvases paint is hidden, cluster near colours, and split the
/// clusters into marks and guides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkColours {
    /// The zone.
    pub zone: i64,
    /// Number of pixels counted: fully opaque canvas pixels for
    /// [`ColourSource::CanvasOpaque`], pixels at least half opaque for
    /// [`ColourSource::Screenshot`].
    pub opaque_pixels: u64,
    /// The most frequent colours, most frequent first (at most 24): exact colours for
    /// [`ColourSource::CanvasOpaque`], the clusters of both classes for
    /// [`ColourSource::Screenshot`].
    pub colours: Vec<ColourCount>,
    /// How the pixels were read.
    #[serde(default)]
    pub source: ColourSource,
    /// The rectangle counted, relative to the sheet (the panes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plot: Option<Rect>,
    /// Whether every pixel the panes paint was counted. Absent for older captures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<ColourCoverage>,
    /// Clusters that are marks, most frequent first; shares are of the marks' pixels.
    #[serde(default)]
    pub marks: Vec<ColourCluster>,
    /// Clusters that are guides (gridlines, zero lines, dividers, axis rules, reference lines
    /// and bands, mark labels), most frequent first; shares are of the guides' pixels.
    #[serde(default)]
    pub guides: Vec<ColourCluster>,
}

/// How a [`MarkColours`] was read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ColourSource {
    /// The fully opaque pixels of the zone's canvases (captures before the format had
    /// `source`); incomplete for anti-aliased marks.
    #[default]
    CanvasOpaque,
    /// A screenshot of the panes with everything else hidden (the same way on both sides).
    Screenshot,
}

/// Whether the pixels counted are all the pixels the panes paint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColourCoverage {
    /// Complete, partial or none.
    pub status: CoverageStatus,
    /// Why it is not complete, in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

impl ColourCoverage {
    /// Complete coverage.
    #[must_use]
    pub const fn complete() -> Self {
        Self {
            status: CoverageStatus::Complete,
            reasons: Vec::new(),
        }
    }
}

/// How much of a zone's panes a [`MarkColours`] covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CoverageStatus {
    /// Every pixel the panes paint, and only those.
    Complete,
    /// Some of them: what was counted is there, but something may be missing.
    Partial,
    /// Nothing could be counted (for example server-rendered image tiles).
    None,
}

/// A cluster of near colours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColourCluster {
    /// The cluster's most frequent exact colour, `#rrggbb`.
    pub color: String,
    /// Pixels in the cluster.
    pub pixels: u64,
    /// Share of its class's pixels, from 0 to 1.
    pub share: f64,
    /// How opaque the colour is painted, from 0 to 1: the alpha of the cluster's more opaque
    /// pixels (the 90th percentile; edges are less opaque). What a viewer sees on a white pane
    /// is `color` at this opacity over white.
    #[serde(default = "one")]
    pub opacity: f64,
    /// The shape of what is painted in this colour; absent for clusters too small to measure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<MarkGeometry>,
}

const fn one() -> f64 {
    1.0
}

/// The shape of what one colour paints, measured on pixels.
///
/// Every pixel's ink thickness is the shorter of its horizontal and vertical runs of the same
/// cluster, each pixel weighed by its opacity (so that an anti-aliased one-pixel line measures
/// about one pixel). A bar's pixels have the bar's width (or height) as thickness; a line's
/// have its width (slanted lines read up to 1.4 times wider).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkGeometry {
    /// The stroke: the lower quartile of the pixels' ink thicknesses, in pixels to a tenth (low,
    /// because where two strokes touch their runs join and measure both).
    pub thickness: f64,
    /// Blobs at least 2 px thicker than the stroke and about as large as a disc that wide (point
    /// markers on a line); 0 when the cluster is not line-like (a stroke above 4 pixels).
    pub markers: u32,
    /// The same shape read with the median of the ink thicknesses as the stroke. A difference
    /// in shape stands only where both readings find it: a cluster near a threshold can cross
    /// it under one statistic and not the other. Absent from evidence captured before it was
    /// recorded, which is then judged on the lower quartile alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median: Option<StrokeReading>,
}

/// One reading of a cluster's shape: its stroke and the point markers above it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StrokeReading {
    /// The stroke, in pixels to a tenth.
    pub thickness: f64,
    /// Blobs at least 2 px thicker than this stroke and about as large as a disc that wide.
    pub markers: u32,
}

/// The custom shapes one viz zone's marks are drawn with: the images a workbook brings in a shape
/// palette of its own (icons), as Tableau sends them to the page.
///
/// Which mark is drawn with which image is not read (Tableau keeps it in a binary scene store),
/// only that the zone's marks use these images.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneShapes {
    /// The zone.
    pub zone: i64,
    /// The images, in Tableau's order.
    pub shapes: Vec<CustomShape>,
}

/// One custom shape image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CustomShape {
    /// A neutral key for the image: `sha256:` and the first 16 hex digits of the SHA-256 of its
    /// PNG bytes. The same image has the same key on every zone, sheet and capture; the key never
    /// carries the image's file name.
    pub key: String,
    /// The image's width in pixels, as sent (Tableau scales it to the mark's size when drawing).
    pub width: u32,
    /// The image's height in pixels, as sent.
    pub height: u32,
}

/// The text Tableau draws on one viz zone's marks: mark labels and the text of text marks, as its
/// scene holds them, already formatted and laid out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneLabels {
    /// The zone.
    pub zone: i64,
    /// The zone's labels, or why they could not be read: `notFound` (the model has no scene for
    /// the zone), `serverRendered` (Tableau drew the view on its server as images, so the page
    /// holds no scene), `tooMany` (more labelled marks than are read per zone) or `inconsistent`
    /// (the scene contradicts itself: a mark table names no pane, or a mark's tuple is not in
    /// the zone's pane data or does not decode).
    pub labels: Evidence<LabelSet>,
}

/// One zone's drawn text, mark by mark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelSet {
    /// The zone's dimension columns, which [`LabelValue::column`] indexes; field ids as in the
    /// summary data.
    #[serde(default)]
    pub columns: Vec<super::Column>,
    /// The text styles, which [`LabelRun::style`] indexes.
    #[serde(default)]
    pub styles: Vec<LabelStyle>,
    /// Every mark that draws text, in Tableau's order (pane by pane). A mark whose label Tableau
    /// hides (overlap) is not listed; an empty list means the zone draws no mark text.
    #[serde(default)]
    pub marks: Vec<MarkLabel>,
}

/// The text one mark draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkLabel {
    /// Which layer of the scene holds it.
    pub layer: LabelLayer,
    /// Tableau's tuple id of the mark.
    pub tuple: u64,
    /// The pane, `[row, column]` of the scene's pane grid.
    pub pane: [u32; 2],
    /// The text's box as Tableau lays it out, relative to the sheet.
    pub rect: Rect,
    /// The drawn lines, top to bottom. Tableau has already wrapped the text: a line here is a line
    /// on screen.
    pub lines: Vec<LabelLine>,
    /// The mark's dimension values, one per column its pane carries; empty for a mark of a pane
    /// without dimensions.
    #[serde(default)]
    pub values: Vec<LabelValue>,
}

/// Which layer of Tableau's scene a [`MarkLabel`] comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LabelLayer {
    /// A mark label (bars, lines, circles and so on with labels switched on).
    Label,
    /// The text of a mark of the text type (a text table's cell, a KPI card).
    Text,
}

/// One drawn line of a mark's text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelLine {
    /// The line's runs, left to right: one per change of style. A run may be empty (Tableau
    /// sends an empty run for an empty line of the label's text).
    pub runs: Vec<LabelRun>,
}

/// A run of text in one style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelRun {
    /// The text as drawn, formatted.
    pub text: String,
    /// Where Tableau draws it: the start of its baseline, relative to the sheet.
    pub origin: Point,
    /// Index into [`LabelSet::styles`].
    pub style: u32,
}

/// A text style of drawn mark text, as Tableau's scene gives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelStyle {
    /// The font family.
    pub font_family: String,
    /// The font size in points (measured: Tableau draws a size of `n` as `n * 4 / 3` CSS
    /// pixels).
    pub font_size_pt: f64,
    /// Tableau's weight code: 0 normal and 1 bold seen.
    pub weight: i32,
    /// Tableau's font style code: 0 normal seen.
    pub font_style: i32,
    /// Underlined.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    /// Struck through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strikethrough: bool,
    /// The text colour, `#rrggbb`.
    pub color: String,
    /// The colour's alpha, 0 to 255.
    pub alpha: u8,
    /// Tableau's text orientation code (1 seen for horizontal text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<i32>,
}

/// One dimension value of a labelled mark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LabelValue {
    /// Index into [`LabelSet::columns`].
    pub column: u32,
    /// The native value; absent when Tableau's model holds only the text it displays for it
    /// (a true/false calculation, a date part shown as text), which is then [`Self::shown`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<NativeValue>,
    /// The displayed text, when the model holds no native value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
}

/// The order in which Tableau displays one viz zone's discrete headers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneOrder {
    /// The zone.
    pub zone: i64,
    /// The zone's headers, or why they could not be read: `notFound` (the model has no scene or
    /// no header tree for the zone), `serverRendered` (Tableau drew the view on its server as
    /// images, so the page holds no scene), `tooMany` (more header nodes than are read per zone)
    /// or `inconsistent` (the tree contradicts itself: a level skipped, texts or layout that do
    /// not match its nodes, two headers at one depth).
    pub order: Evidence<HeaderOrder>,
}

/// A zone's discrete headers, per side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderOrder {
    /// The row headers (left or right of the panes).
    pub rows: OrderSide,
    /// The column headers (above or below the panes).
    pub columns: OrderSide,
}

/// The discrete headers of one side of a zone, in display order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderSide {
    /// The header levels, outermost first; empty when the side has no discrete header (an
    /// axis only, or nothing). A continuous field's axis is not a level.
    #[serde(default)]
    pub levels: Vec<OrderLevel>,
    /// Every member of every level, in display order (top to bottom, left to right), depth
    /// first: a member is followed by its own members of the next level, so a nested level's
    /// order is per parent. All of them, those scrolled out of view included.
    #[serde(default)]
    pub members: Vec<OrderMember>,
    /// The side's whole length in pixels, scrolled out of view included; longer than the zone
    /// shows when the side scrolls. 0 without a header tree.
    pub extent: f64,
}

/// One level of a side's discrete headers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderLevel {
    /// Tableau's field name, `[data source].[derivation:field:type]`.
    pub field: String,
    /// The header's field label as Tableau gives it (empty when it gives none).
    pub caption: String,
    /// Tableau does not show the header (its "Show Header" is off): the level still orders the
    /// panes. Its members keep their text where Tableau sends one, which it does not when every
    /// level of the side is hidden. A member of a shown level always has text; empty text there is
    /// a blank member.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Where it is drawn: `top` or `bottom` for columns, `left` or `right` for rows.
    pub location: HeaderLocation,
}

/// Where a header level is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HeaderLocation {
    /// Above the panes.
    Top,
    /// Below the panes.
    Bottom,
    /// Right of the panes.
    Right,
    /// Left of the panes.
    Left,
}

/// One header member.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderMember {
    /// Index into [`OrderSide::levels`].
    pub level: u32,
    /// Index into [`OrderSide::members`] of the member it is nested in; absent at level 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    /// The member's text, formatted and with aliases applied (a total's text as Tableau gives
    /// it); absent only on a hidden level, when Tableau sends no text for the side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The text as drawn, when Tableau shortened it to fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn: Option<String>,
    /// Where it starts along the side, in pixels from the start of the side's whole length.
    pub offset: f64,
    /// Its length along the side, in pixels.
    pub size: f64,
}

/// A colour and how many pixels have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColourCount {
    /// `#rrggbb`.
    pub color: String,
    /// Pixel count.
    pub pixels: u64,
}

/// Tooltips read by hovering one viz zone's marks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneTooltips {
    /// The zone.
    pub zone: i64,
    /// The worksheet the zone shows, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// How many points were hovered.
    pub hovered: u32,
    /// How many of them showed a tooltip.
    pub shown: u32,
    /// Distinct tooltips, in the order first seen.
    pub samples: Vec<TooltipSample>,
    /// Distinct tooltips of the total cells (the cells in line with a `Grand Total` or `Total`
    /// header), in the order first seen; read only when asked for (`--total-cells`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub total_cells: Vec<TooltipSample>,
    /// How the marks to hover were chosen and how many were left out. Absent in captures made
    /// before hovers were recorded one by one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<HoverPlan>,
    /// Every hover, in order, with the mark aimed at and what it showed. Absent in captures
    /// made before hovers were recorded one by one, which cannot tell a hover that missed every
    /// mark from a worksheet whose tooltips are off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hovers: Vec<TooltipHover>,
    /// A map zone's marks with their latitude and longitude, and the projection fitted to them;
    /// read with the hover plan. Absent for other zones and in captures made before maps'
    /// marks were read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<Evidence<MapMarks>>,
}

impl ZoneTooltips {
    /// Whether the zone's tooltips are known to be off: hovers landed on marks (the page showed
    /// the pointer over them) and none showed a tooltip. `None` when no hover is recorded (an
    /// older capture), or when no hover landed and none showed one, which proves nothing.
    #[must_use]
    pub fn tooltips_off(&self) -> Option<bool> {
        if self.shown > 0 || !self.samples.is_empty() {
            return Some(false);
        }
        self.hovers
            .iter()
            .any(|hover| hover.outcome == HoverOutcome::NoTooltip)
            .then_some(true)
    }
}

/// How a zone's marks were chosen for hovering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HoverPlan {
    /// Where the points came from.
    pub method: HoverMethod,
    /// The marks Tableau's scene lists for the worksheet (`scene` method), or the painted blobs
    /// found in the canvas (`pixels` method).
    pub marks: u32,
    /// Of those, the marks outside the zone's visible area (scrolled away or clipped), which
    /// cannot be hovered.
    pub out_of_view: u32,
    /// Of those in view, the marks not hovered because Tableau's hit test would answer for
    /// another mark: every point of them is covered by a mark of a later layer (a line's vertex
    /// inside a bar of a dual axis), where hovering shows that mark's tooltip, or they are
    /// segments of a stack too short to aim at. Never hovered; counted in `not_hovered`.
    #[serde(default)]
    pub covered: u32,
    /// The cap on hovers per zone.
    pub cap: u32,
    /// Marks never hovered: beyond the cap, out of view, covered, or after an early stop. Never
    /// silent: `marks` = hovered + `not_hovered` for the scene method.
    pub not_hovered: u32,
    /// Why hovering stopped before the plan ran out, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<HoverStop>,
    /// Why Tableau's scene could not be read, when the plan fell back to the canvas pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_failure: Option<Failure>,
    /// Why the marks' values could not be read (the hovers then name the mark by its tuple
    /// only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_failure: Option<Failure>,
    /// Why Tableau's visual specification of the worksheet could not be read (`scene` method).
    /// Nothing then says which marks are bars, so a mark that another mark's bar could cover
    /// (one placed above it in its column or right of it in its row) counts as `covered`, and
    /// the rest are aimed at their positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_failure: Option<Failure>,
    /// Donut holes found where Tableau's scene places a pie's slices (`pixels` method, when the
    /// scene placed every slice of a pane at its pie's centre): a disk of one colour at the
    /// centre, ringed on every side by painted slices of other colours. Hovers inside one are
    /// marked [`TooltipHover::in_hole`]. Empty for a pie with no hole and for every other plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<DonutHole>,
    /// Why the pies' centres could not be read for holes; the hovers then say nothing about
    /// holes, and a hover in one is not marked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hole_failure: Option<Failure>,
}

/// A donut's hole, as the canvas paints it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DonutHole {
    /// The pie's centre (Tableau's scene position of its slices), relative to the sheet.
    pub centre: Point,
    /// The hole's radius in CSS pixels: the shortest run of the centre's colour from the centre
    /// to the slices.
    pub radius: f64,
}

/// Where hover points come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HoverMethod {
    /// Tableau's own mark positions (its scene), one point per mark.
    Scene,
    /// Painted blobs of the marks canvas, largest first (when the scene cannot be read).
    Pixels,
}

/// Why hovering a zone stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HoverStop {
    /// Several hovers landed on marks (the pointer cursor) and none showed a tooltip: the
    /// worksheet's tooltips are off.
    TooltipsOff,
    /// Several hovers in a row landed on no mark and none showed a tooltip.
    Missed,
}

/// Why a mark was hovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HoverReason {
    /// The layer's first mark.
    First,
    /// The layer's last mark.
    Last,
    /// The layer's first mark holding a null.
    Null,
    /// The layer's first mark holding no null, when its first mark holds one.
    NotNull,
    /// The first mark of a pane not reached yet.
    Pane,
    /// Spread evenly over the remaining marks.
    Spread,
    /// A painted blob of the canvas (`pixels` method).
    Blob,
    /// A cell in line with a total header.
    TotalCell,
}

/// What a hover showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HoverOutcome {
    /// A tooltip appeared.
    Shown,
    /// The pointer was over a mark (the page showed the pointer cursor) and no tooltip appeared.
    NoTooltip,
    /// No tooltip appeared and the pointer was not over a mark, also one pixel further.
    Missed,
}

/// One hover.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipHover {
    /// Where the mouse was, relative to the sheet.
    pub point: Point,
    /// Why this mark.
    pub reason: HoverReason,
    /// The mark aimed at (`scene` method).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<HoveredMark>,
    /// What it showed.
    pub outcome: HoverOutcome,
    /// The CSS cursor the page showed at the point (`pointer` over a mark).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// For a hover that missed: the dashboard zone whose object lay on top at the point (a
    /// floating object over the mark), which no hover can get past.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<i64>,
    /// The tooltip shown: an index into the zone's `samples` (or `totalCells` for a total
    /// cell).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<u32>,
    /// The point is inside a donut's hole ([`HoverPlan::holes`]): no slice is under it, and
    /// what it shows (often the pie's total, or no tooltip) is the hole's own mark, a mark of
    /// another layer, not a slice's tooltip.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_hole: bool,
}

/// A mark of Tableau's scene, as hovered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HoveredMark {
    /// Tableau's tuple id of the mark.
    pub tuple: u64,
    /// The pane, `[row, column]` of the scene's pane grid.
    pub pane: [u32; 2],
    /// The marks layer (index of the marks specification), when the values were read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// The mark's values as Tableau's selection reports them, in its column order; empty when
    /// they could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<MarkValue>,
}

impl HoveredMark {
    /// Whether any of the mark's values is null.
    #[must_use]
    pub fn has_null(&self) -> bool {
        self.values
            .iter()
            .any(|value| value.value.value == super::NativeValue::Null)
    }
}

/// One field's value of a mark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkValue {
    /// The field name, as the selection's column reports it.
    pub field: String,
    /// The value.
    pub value: super::DataValue,
}

/// A tooltip as displayed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipSample {
    /// Where the mouse was, relative to the sheet.
    pub point: Point,
    /// Its lines. A `label: value` line laid out as a table has runs with cell indexes.
    pub lines: Vec<TextLine>,
    /// Labels of the visible buttons and links it holds (Tableau shows its command buttons only
    /// once the tooltip is pinned, so a hover sees none of them here; see `command_buttons`).
    #[serde(default)]
    pub actions: Vec<String>,
    /// Whether it embeds a viz (Viz in Tooltip). True without a `viz` when the tooltip held the
    /// viz's slot but Tableau's image for it had not arrived within the wait.
    pub embedded_viz: bool,
    /// The command buttons the tooltip offers (Tableau's names: `KeepOnly`, `Exclude`,
    /// `ShowData`…), read whether or not they are on screen; empty when the worksheet turns
    /// them off. Absent when not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_buttons: Option<Vec<String>>,
    /// The tooltip's box, relative to the sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    /// The viz it embeds (Viz in Tooltip), when it shows one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viz: Option<TooltipViz>,
}

/// A viz inside a tooltip (Viz in Tooltip): Tableau renders it on the server and shows it as
/// an image; its data is not exposed to the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipViz {
    /// Where it is, relative to the tooltip's box.
    pub rect: Rect,
    /// The element that shows it (`img` or `canvas`).
    pub element: String,
    /// The index in the tooltip's `lines` at which it sits: the lines before it are above it
    /// (blank lines included). Absent when the page did not mark its slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// A screenshot of it, when screenshots are taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Evidence<Screenshot>>,
}

impl TooltipSample {
    /// The text without styles, lines joined by `\n` and table cells by a tab.
    #[must_use]
    pub fn plain(&self) -> String {
        plain_lines(&self.lines)
    }
}

/// A screenshot of a sheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    /// The PNG file, relative to the evidence document.
    pub file: String,
    /// Width in pixels (CSS pixels at a device scale factor of 1).
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// SHA-256 of the PNG file, hex; volatile.
    pub sha256: String,
}
