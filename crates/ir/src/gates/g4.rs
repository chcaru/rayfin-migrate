//! Reports of gates G4a (bindings), G4b (render and layout) and G4c (rendered fidelity): does the
//! rendered app draw what Tableau drew, where Tableau drew it, and does it look as Tableau's view
//! looks?

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::GateOutcome;
use crate::app::Construct;
use crate::visual::TooltipMode;

/// A rectangle in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PixelRect {
    /// Left edge, relative to the dashboard.
    pub x: f64,
    /// Top edge, relative to the dashboard.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

/// Why a gate could not evaluate an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppNotEvaluable {
    /// Machine-readable reason.
    pub reason: AppNotEvaluableReason,
    /// Details, for humans.
    pub message: String,
}

/// Machine-readable reasons an app gate could not evaluate an item.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum AppNotEvaluableReason {
    /// No capture was given, or it holds nothing for the item.
    NoReference,
    /// Tableau's description of the worksheet failed to capture.
    ReferenceFailed,
    /// The app could not be built, served or opened in a browser.
    NoRender,
    /// The page was read before it settled: a query still unanswered, a chart still drawing or
    /// zones still moving when the settle limit passed. The message says what was pending, how
    /// long the page was waited for and how loaded the machine was. Not a verdict on the app:
    /// the run reads the page again.
    NotSettled,
    /// On live data, the item's query failed (the message says how), so what the app drew from
    /// it could not be judged. The data checks report the failure itself; the run reads the
    /// page again.
    QueryFailed,
    /// The item is drawn by a component that reports no chart grammar (a composite or a
    /// placeholder).
    NotAChart,
    /// Tableau's rows for the item are not known (the fixture's `missing`, by the rule G1
    /// applies, or a column the capture does not carry), so nothing that depends on them was
    /// compared. The message says what was checked without them.
    DataNotCaptured,
    /// Tableau's rendered view of the item was not captured: no evidence capture was given, it
    /// holds no such sheet or zone, or the section failed to capture.
    EvidenceMissing,
    /// Tableau's rendered view was captured but shows nothing to compare with (no axis, no
    /// opaque mark pixel, no hovered tooltip, a legend or control whose content is unknown).
    EvidenceInsufficient,
    /// Every compared value matches, but cells were left out: Tableau's summary data leaves them
    /// null on one marks layer of a field the layers share, the app fills them, and no hover on
    /// that layer shows what Tableau draws there (the fixture's `unjudged`, by gate G1's
    /// layer-null rule and in its words, as G1's `layerNullUnconfirmed`).
    LayerNullUnconfirmed,
    /// The app sent the query and the model refused it for the caller's request rate (HTTP 429)
    /// until the runner's retries ran out: the identity's limit, not the app, so nothing was
    /// compared.
    Throttled,
    /// The app sent the query and no answer had come from the model when the page was read,
    /// after waiting for it: nothing was compared. The message says how long it waited.
    Unanswered,
    /// The query has no DAX yet (its worksheet is not planned): on live data the app sends nothing
    /// for it and shows that the worksheet is not migrated, so there is nothing of the app's to
    /// judge. The worksheet is counted as not ready, not as failing.
    NotPlanned,
    /// The page or worksheet has no layout or visual plan, so a check that needs it was not run.
    NoLayoutPlan,
    /// The item was measured, but the tolerance that would judge it has not yet been approved
    /// from a measured distribution of real workbooks: the message states the measured values
    /// and the proposed tolerance, and the item counts toward no outcome. G4c's map checks
    /// (scale, extent, mark positions) report this until their tolerances are set.
    Calibrating,
    /// None of the captured tooltip samples could be paired with the app by mark or text.
    Unpaired,
    /// Tableau draws the zone's marks with custom shape images (icons the workbook brings) and
    /// the app does not draw them: the message names the images. What the marks' pixels show is
    /// then the images', so G4c's mark colours and geometry are not compared on the zone.
    CustomShapesNotDrawn,
    /// Gate G1 holds the worksheet's rows unjudged for a reason that lies in Tableau's reference,
    /// not in the app (the time zone Tableau read its clock in is not decided, its view is empty,
    /// its rows were capped, its visits disagree): no pass or fail may rest on those rows here
    /// either. The message gives G1's reason and what the comparison found.
    ReferenceUndecided,
    /// Generated coordinate numbers on an outline-only fill were not compared.
    GeneratedCoordinateNotCompared,
    /// The painted outline could not be judged. The message names the missing or unusable evidence.
    PaintedOutlineUndecided,
}

// ---- G4b -----------------------------------------------------------------------------------------

/// The result of gate G4b for one generated app: every dashboard rendered in fixture mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4bReport {
    /// The app's package name.
    pub app: String,
    /// Pass when every dashboard passes; not evaluable when none could be rendered.
    pub outcome: GateOutcome,
    /// Why nothing could be evaluated; present exactly when the outcome is not evaluable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// The dashboards, in workbook order.
    pub dashboards: Vec<G4bDashboard>,
}

/// G4b for one dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4bDashboard {
    /// Dashboard name.
    pub dashboard: String,
    /// Pass when every zone passes and the page logged no error or warning.
    pub outcome: GateOutcome,
    /// Why the dashboard could not be evaluated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Zone counts.
    pub counts: G4bCounts,
    /// The page threw on load: the first exception it did not catch, as the browser reported it.
    /// It fails the dashboard and is named before anything it caused (zones missing or not
    /// rendered).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threw: Option<String>,
    /// Errors and warnings the page logged that no zone owns, in the order logged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub console: Vec<String>,
    /// The zones with an issue, in the order the dashboard draws them; passing zones are counted
    /// only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<G4bZone>,
}

/// Zone counts of one dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4bCounts {
    /// Zones the app draws.
    pub drawn: u32,
    /// Drawn zones whose rectangle was compared with a Tableau object.
    pub compared: u32,
    /// Drawn zones Tableau reports no object for (exempt from the rectangle check).
    pub unreported: u32,
    /// Tableau objects with no drawn zone: layout containers with nothing to draw.
    pub undrawn_objects: u32,
    /// Zones that pass.
    pub passing: u32,
    /// Zones with no issue but a check that could not be made (see [`G4bZone::unchecked`]);
    /// they do not pass.
    #[serde(default)]
    pub unchecked: u32,
    /// Zones the app keeps hidden when the dashboard opens until a show/hide button shows them:
    /// checked to be absent from the page and hidden in Tableau's view; not in `drawn`.
    #[serde(default)]
    pub hidden: u32,
}

/// A zone with an issue or a check that could not be made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4bZone {
    /// The zone's DOM id (`data-rfm-zone`).
    pub zone: String,
    /// Tableau's zone id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<i64>,
    /// What the zone draws: `sheet`, `text`, `image`, `legend`, `button`, `frame` or `placeholder`.
    pub kind: String,
    /// The worksheet the zone shows, by its name in the workbook: as Tableau reports the zone's
    /// object, else as the app's sheet module names it. Absent for a zone that shows none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// The rectangle Tableau reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<PixelRect>,
    /// The rectangle the app rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered: Option<PixelRect>,
    /// The issues, in a fixed order.
    pub issues: Vec<G4bIssue>,
    /// Checks that could not be made, with why, in a fixed order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unchecked: Vec<G4bUnchecked>,
}

/// A check of a zone that could not be made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4bUnchecked {
    /// The check, named by the issue it would raise.
    pub check: G4bIssueKind,
    /// Why it could not be made.
    pub reason: AppNotEvaluableReason,
    /// Details, for humans.
    pub message: String,
}

/// One issue of a zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4bIssue {
    /// Machine-readable kind.
    pub kind: G4bIssueKind,
    /// Details, for humans.
    pub message: String,
    /// For a placeholder, the constructs that keep the zone from being drawn, by name; empty
    /// otherwise, and for a placeholder the plan does not explain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<Construct>,
}

impl G4bIssue {
    /// An issue with nothing blocking it.
    #[must_use]
    pub const fn new(kind: G4bIssueKind, message: String) -> Self {
        Self {
            kind,
            message,
            blocked_by: Vec::new(),
        }
    }
}

/// The kinds of G4b issue.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum G4bIssueKind {
    /// The zone's element is not in the page.
    Missing,
    /// The zone's content did not finish rendering.
    NotRendered,
    /// The zone's content reported an error.
    RenderError,
    /// The query a sheet reads failed on the page (the state probe's `failed` event), or one of
    /// its guards refused it: a sheet error, whatever the chart then shows.
    QueryFailed,
    /// The zone's content reported a warning.
    RenderWarning,
    /// The zone shows a placeholder for something the app cannot express.
    Placeholder,
    /// An edge of the zone is more than 2 px from Tableau's.
    Rectangle,
    /// A legend's entries differ from its scale's domain, or an entry's color from the one the
    /// workbook assigns its member or its palette gives it.
    LegendEntries,
    /// A continuous color legend's range, or the colors at its ends, differ from the workbook's
    /// ramp over Tableau's values.
    LegendRamp,
    /// Text the workbook shows is not in the zone.
    Text,
    /// A chart's title differs from the workbook's: drawn or not, its text, or a style one of its
    /// runs sets (bold, italic, underline, font, size, color).
    Title,
    /// A chart's header levels differ from the visual plan's: their fields, order or visibility,
    /// the bands drawn for them, or the cells their members span.
    Headers,
    /// A button's action differs from the workbook's: a navigation button goes to another
    /// dashboard than its target, or a show/hide button is not one, or opens in the other state.
    Button,
    /// A zone a show/hide button hides when the dashboard opens is drawn, or Tableau shows a zone
    /// the app hides (or hides one the app shows).
    Visibility,
    /// A control is not reported to the probe, is not the workbook's kind (filter or parameter),
    /// or a parameter control's title is not the parameter's caption.
    Control,
}

// ---- G4a -----------------------------------------------------------------------------------------

/// The result of gate G4a for one generated app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4aReport {
    /// The app's package name.
    pub app: String,
    /// Pass when every worksheet passes; fail when any fails; otherwise not evaluable. Worksheets a
    /// composite draws declare no chart grammar and do not count.
    pub outcome: GateOutcome,
    /// Why nothing could be evaluated; present exactly when the outcome is not evaluable for
    /// the whole app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// The worksheets the app draws, in workbook order.
    pub worksheets: Vec<G4aWorksheet>,
}

/// G4a for one worksheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4aWorksheet {
    /// Worksheet name.
    pub worksheet: String,
    /// The chart's id in the probe.
    pub chart: String,
    /// The outcome.
    pub outcome: GateOutcome,
    /// Why the worksheet could not be evaluated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Set when Tableau could not describe the worksheet: the failure. The disagreements then
    /// compare the drawn chart with the workbook's visual plan in place of Tableau's description
    /// (their `tableau` side is the plan's), which is not independent evidence; only the data
    /// compared with Tableau's rows is. Such a worksheet fails or is not evaluable, never passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    /// Where the rendered bindings differ from Tableau's description, in a fixed order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disagreements: Vec<G4aDisagreement>,
    /// The data bound to each layer's marks, compared with the fixture rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<G4aLayerData>,
    /// Place identity and point containment for filled layers, independently of mark data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub painted_outlines: Vec<G4aOutline>,
    /// The values each reference line and band is drawn at, compared with those computed from the
    /// fixture rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<G4aReferenceData>,
    /// The rows each grand total the sheet draws is drawn from, compared with Tableau's total
    /// cells.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub totals: Vec<G4aTotalData>,
}

/// Whether one filled layer painted the bundled outlines for its captured places.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4aOutline {
    /// The layer's marks card.
    pub layer: u32,
    /// The dashboard where the mark was checked, when a chart rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<String>,
    /// Pass when every known row has the right outline containing its point, with no extras.
    pub outcome: GateOutcome,
    /// This layer or grain is outside the check's scope; its outcome does not affect G4a.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_checked: bool,
    /// Captured rows at this layer other than unknown rows, including undecided rows.
    pub expected: usize,
    /// Captured rows lacking a place or point, which must not draw a mark.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    #[schemars(with = "u64")]
    pub unknown: usize,
    /// Visible marks on the layer.
    pub rendered: usize,
    /// Rows paired with and proved by an outline.
    pub matched: usize,
    /// Why the check did not pass (up to five examples).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

/// A difference between the rendered chart and Tableau's description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4aDisagreement {
    /// Machine-readable kind.
    pub kind: G4aDisagreementKind,
    /// The layer (marks card), when the difference is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// The channel, when the difference is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// The reference line or band (`line <k>`, `band <k>`, numbered per kind in the chart's
    /// order), when the difference is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// What Tableau describes. Fields are written `[datasource].[instance](d|c)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau: Option<String>,
    /// What the app rendered, in the same notation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered: Option<String>,
}

/// The kinds of G4a disagreement.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum G4aDisagreementKind {
    /// The row shelf differs.
    RowFields,
    /// The column shelf differs.
    ColumnFields,
    /// The number of layers differs.
    LayerCount,
    /// A layer's mark type differs.
    MarkType,
    /// A channel is bound to a different field.
    ChannelField,
    /// A field is discrete on one side and continuous on the other.
    Continuity,
    /// Tableau binds a channel the app does not.
    MissingChannel,
    /// The app binds a channel Tableau does not.
    ExtraChannel,
    /// A field the app binds has no column in the assembly input's query.
    UnknownField,
    /// A reference line or band differs from the workbook's: its kind, axis, scope, values, line
    /// or fill. Tableau's visual specification does not describe reference lines, so the workbook
    /// (through the visual plan) is the reference.
    Reference,
    /// A layer's tooltip text differs from the workbook's: shown where the workbook hides it, or
    /// other literal text or fields than the template the app can draw. Tableau's visual
    /// specification does not describe tooltip text, so the workbook (through the visual plan) is
    /// the reference; the styles the template sets are compared (`channel` "tooltip style").
    TooltipText,
    /// A layer's mark label text differs from the workbook's: drawn where the workbook hides it,
    /// or other literal text or fields than the workbook's template (or, without one, the label
    /// fields one per line). As for tooltips, the workbook is the reference.
    LabelText,
    /// A chart that draws part of its rows reports a window other than Tableau's rows make it:
    /// a total other than Tableau's count, a first row other than the first, or (`channel`
    /// "shown") not as many rows as the zone's height holds (a scrolling table) or the mark
    /// budget allows.
    RowWindow,
    /// The chart's panes reach past the left or right edge of the room inside its zone's frame, so
    /// part of it is cut off, drawn over a neighbour or off the page. The zone is the reference.
    ChartOutsideZone,
}

/// The values one reference line or band is drawn at: one point per table, pane or cell, made of
/// the pane's header fields and the values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4aReferenceData {
    /// The reference, as in [`G4aDisagreement::reference`].
    pub reference: String,
    /// Pass when the drawn points are exactly those computed from the fixture rows; not evaluable
    /// when Tableau's values of a field they are computed from are not known.
    pub outcome: GateOutcome,
    /// Why the values could not be compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// The fields a point is made of (the pane's header fields as the probe names them), then
    /// `value` (a line) or `from` and `to` (a band).
    pub fields: Vec<String>,
    /// Points expected from the fixture rows.
    pub expected: u64,
    /// Points drawn (a unit the probe reports hidden is not; the pieces of one line drawn across the
    /// facet cells of a pane, under nested headers, are one point).
    pub rendered: u64,
    /// Expected points not drawn (at most 5), each as values in `fields` order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<Vec<serde_json::Value>>,
    /// Points drawn that were not expected (at most 5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<Vec<serde_json::Value>>,
}

/// The rows one grand total is drawn from on one layer: the points its marks carry, compared with
/// the total's fixture rows, which are the total cells Tableau drew (the number each shows, at the
/// precision shown).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4aTotalData {
    /// Which total.
    pub kind: crate::plan::TotalKind,
    /// The layer whose total marks were compared.
    pub layer: u32,
    /// Pass when the compared points equal the expected points, as a multiset. The comparison
    /// omits hidden marks and qualifying blanks at confirmed total cells. Not evaluable when
    /// the evidence does not show the total cells or when the total is below the row window
    /// and is not drawn.
    pub outcome: GateOutcome,
    /// Why the points could not be compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// The fields a point is made of: the total query's, by key.
    pub fields: Vec<String>,
    /// Points expected from the total's fixture rows.
    pub expected: u64,
    /// Points carried by the total's marks that enter the comparison, excluding hidden marks
    /// and qualifying blanks at confirmed total cells.
    pub rendered: u64,
    /// Expected points no mark carries (at most 5), each as values in `fields` order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<Vec<serde_json::Value>>,
    /// Points marks carry that were not expected (at most 5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<Vec<serde_json::Value>>,
}

/// The data bound to one layer's marks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4aLayerData {
    /// The layer.
    pub layer: u32,
    /// Pass when the marks carry exactly the expected points, as a multiset; not evaluable when
    /// Tableau's values of a field the points are made of are not known.
    pub outcome: GateOutcome,
    /// Why the points could not be compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// The fields a point is made of, as the probe names them.
    pub fields: Vec<String>,
    /// Points expected from the fixture rows.
    pub expected: u64,
    /// Points bound to marks.
    pub rendered: u64,
    /// Marks drawn that a viewer cannot see (the probe's `hidden`: transparent, or covered by an
    /// element that is not the kit's; or a bar or tick with no thickness, or with no length for a
    /// value that is not zero), not counted in `rendered` nor as points drawn.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hidden: u64,
    /// Expected points no mark carries (at most 5), each as values in `fields` order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<Vec<serde_json::Value>>,
    /// Points marks carry that were not expected (at most 5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<Vec<serde_json::Value>>,
    /// The rows the chart draws when it does not draw all of the query's (the probe's `window`).
    /// The gate does not take the rows from it: the expected points are those of the rows
    /// Tableau's data puts in view (a run of the sheet's row headers in its order from the first,
    /// as many as the zone holds, or the query's first rows within the budget), and a window
    /// that disagrees is a [`G4aDisagreementKind::RowWindow`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<RowWindow>,
}

/// Which of its rows a chart draws: the rows of a scrolling table in view, or the first rows
/// within the component library's mark budget ([`crate::app::MARK_BUDGET`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowWindow {
    /// What `first`, `shown` and `total` count.
    pub by: RowWindowBy,
    /// The first shown, from 0.
    pub first: u64,
    /// How many are shown.
    pub shown: u64,
    /// How many there are.
    pub total: u64,
}

/// What a [`RowWindow`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RowWindowBy {
    /// Row header combinations, in header order: the rows of a scrolling table in view.
    Headers,
    /// The query's rows, in its order: the first rows within the mark budget.
    Rows,
}

// ---- G4c -----------------------------------------------------------------------------------------

/// The result of gate G4c (rendered fidelity) for one generated app: what each dashboard zone
/// shows, compared with Tableau's rendered view of it (the oracle's evidence capture).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4cReport {
    /// The app's package name.
    pub app: String,
    /// Pass when every zone compared passes; not evaluable when there was no rendered view to
    /// compare with, or nothing could be rendered.
    pub outcome: GateOutcome,
    /// Why nothing could be evaluated; present exactly when the outcome is not evaluable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Whether the app was compared with Tableau's rendered view, and how each check fared.
    pub evidence: EvidenceSummary,
    /// The dashboards, in workbook order.
    pub dashboards: Vec<G4cDashboard>,
    /// The tooltip gate: a line per zone that draws a worksheet, in the order of the dashboards
    /// and their zones, whatever its status (also when nothing could be compared).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tooltips: Vec<TooltipLine>,
}

/// G4c for one dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4cDashboard {
    /// Dashboard name.
    pub dashboard: String,
    /// The dashboard's DOM id in the app.
    pub dom_id: String,
    /// Pass when every zone compared passes.
    pub outcome: GateOutcome,
    /// Why the dashboard could not be compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Every zone a check was made on, in the order the dashboard draws them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<G4cZone>,
    /// How alike the app's screenshot and Tableau's look, as a whole and per zone: evidence for a
    /// reviewer, never a pass or a failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<Similarity>,
}

/// G4c for one zone: its text blocks, legends and controls and, in a zone that draws a
/// worksheet's chart, its axes and headers and its tooltips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G4cZone {
    /// The zone's DOM id.
    pub zone: String,
    /// Tableau's zone id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<i64>,
    /// The worksheet the zone draws.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// Fail when a check failed; not evaluable when none failed and one could not be made.
    pub outcome: GateOutcome,
    /// The checks that failed or could not be made, in a fixed order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<EvidenceCheck>,
    /// The colours the zone's panes paint on each side, as counted for the colour and geometry
    /// checks: what a reviewer reads beside the screenshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_colours: Option<MarkColourEvidence>,
    /// What the app says it leaves out of the zone (a map's "Streets not shown"), in its own
    /// words: an omission for the scorecard to list, never a pass or a failure, and never
    /// compared as text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omissions: Vec<String>,
}

/// The version of [`TooltipLine`]'s shape: raised when a field changes meaning. Version 3 counts
/// a sample tied neither by mark nor by text as unpaired, with a reason, and not as compared.
pub const TOOLTIP_LINE_VERSION: u32 = 3;

/// The tooltip gate for one zone that draws a worksheet (a worksheet drawn twice has two lines):
/// of the tooltips Tableau showed on the marks its capture hovered, how many the app shows
/// exactly (text with the values, styled runs and command buttons), and how much of the
/// worksheet the hover covered. Listed whatever the outcome, so that a worksheet whose tooltips
/// agree is told apart from one whose tooltips were never compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipLine {
    /// [`TOOLTIP_LINE_VERSION`].
    pub version: u32,
    /// The dashboard the zone is on.
    pub dashboard: String,
    /// The zone's DOM id.
    pub zone: String,
    /// Tableau's zone id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<i64>,
    /// The worksheet, as named in the visual plan.
    pub worksheet: String,
    /// When the workbook shows the worksheet's tooltips (`none` also when every layer turns
    /// them off).
    pub tableau_shows: TooltipMode,
    /// The worksheet's tooltips as a whole.
    pub status: TooltipStatus,
    /// Marks whose tooltip Tableau showed, compared with the app's, excluding unpaired samples.
    pub compared: u32,
    /// Of those, the tooltips the app shows exactly.
    pub agreeing: u32,
    /// Of those, the tooltips that differ (`compared - agreeing`), excluding unpaired samples.
    pub differing: u32,
    /// Shown samples with no tie to an app mark or tooltip.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub unpaired: u32,
    /// Why the unpaired samples could not be tied, counted by reason.
    #[serde(default, skip_serializing_if = "TooltipUnpairedCounts::is_empty")]
    pub unpaired_by: TooltipUnpairedCounts,
    /// The unpaired samples, in the order of Tableau's samples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpaired_samples: Vec<TooltipUnpaired>,
    /// How much of the worksheet the comparison covers.
    pub coverage: TooltipCoverage,
    /// Whether the app shows no tooltip on any mark of the worksheet.
    pub app_shows_none: bool,
    /// When the app shows none, why, as its evidence states it for each chart in the zone (empty
    /// when it does not say, as before probe 11).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub app_empty: Vec<AppTooltipsEmpty>,
    /// Why nothing was compared; present exactly when the status is not evaluated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<TooltipReason>,
    /// The first difference, or why nothing was compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Distinct shapes among the app's tooltips (lines, and the weights of each line's runs): a
    /// layer, a pane or a null each can make one.
    pub shapes: u32,
    /// Of those shapes, how many a compared tooltip matched.
    pub shapes_seen: u32,
    /// How each compared tooltip was tied to one of the app's.
    #[serde(default)]
    pub ties: TooltipTies,
    /// One per differing mark, in the order of Tableau's samples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<TooltipDifference>,
}

/// The reasons shown tooltip samples could not be paired.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipUnpairedCounts {
    /// The live query did not answer with rows.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub query_not_run: u32,
    /// Tableau's tooltip contradicts the values its hover recorded.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub misaimed: u32,
    /// The app's rows hold the mark, but it does not draw it in the visible window.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub outside_window: u32,
    /// The app's rows do not hold the hovered values.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub no_such_mark: u32,
}

impl TooltipUnpairedCounts {
    /// Whether there are no unpaired samples.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.query_not_run == 0
            && self.misaimed == 0
            && self.outside_window == 0
            && self.no_such_mark == 0
    }

    /// Counts one unpaired sample under its reason.
    pub fn record(&mut self, reason: TooltipUnpairedReason) {
        *match reason {
            TooltipUnpairedReason::QueryNotRun => &mut self.query_not_run,
            TooltipUnpairedReason::Misaimed => &mut self.misaimed,
            TooltipUnpairedReason::OutsideWindow => &mut self.outside_window,
            TooltipUnpairedReason::NoSuchMark => &mut self.no_such_mark,
        } += 1;
    }

    fn add(&mut self, other: Self) {
        self.query_not_run += other.query_not_run;
        self.misaimed += other.misaimed;
        self.outside_window += other.outside_window;
        self.no_such_mark += other.no_such_mark;
    }
}

/// One shown tooltip that could not be paired with the app by mark or text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipUnpaired {
    /// Tableau's sample number, from 1.
    pub sample: u32,
    /// Why it could not be paired.
    pub reason: TooltipUnpairedReason,
    /// The hovered values when the app's query rows hold them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    /// The evidence for that reason.
    pub detail: String,
}

/// Why a tooltip with no text match could not be paired by mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TooltipUnpairedReason {
    /// The live query did not answer with rows.
    QueryNotRun,
    /// Tableau's tooltip contradicts the values its hover recorded.
    Misaimed,
    /// The app's rows hold the hovered values, outside the visible window.
    OutsideWindow,
    /// The app's rows do not hold the hovered values.
    NoSuchMark,
}

/// How the tooltips compared on a line were tied to the app's: by the hovered mark, or by text.
///
/// Tableau's capture records, for each hover, the values of the mark it landed on; the app's
/// evidence lists each mark it draws with its row's values and the tooltip a pointer on it shows.
/// A sample is tied **by mark** when the app draws a mark with the same values, and compared with
/// that mark's tooltip only; otherwise it is tied **by text**, to whichever of the app's tooltips
/// has its text, as before marks were recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipTies {
    /// Compared with the tooltip of the app's mark that has the hovered mark's values.
    pub mark: u32,
    /// Tied by text: the hover recorded no mark values, or the app's evidence lists no marks.
    pub text: u32,
    /// Tied by text because no mark the app draws has the hovered mark's values (the data
    /// differs, or a value is written another way: G1 judges the data).
    pub no_such_mark: u32,
    /// Tied by text because the app's mark with those values lies under something else on the
    /// page, where a pointer does not reach it.
    pub covered: u32,
    /// Tied by text because Tableau's own tooltip contradicts the values its hover aimed at (a
    /// `Label: value` line of a hovered field with another value): the tooltip shown was another
    /// mark's, so the aim cannot say which of the app's marks to compare.
    pub misaimed: u32,
}

/// How much of a worksheet a tooltip comparison covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipCoverage {
    /// Marks Tableau's capture hovered: the distinct tooltips it saw (two marks with one tooltip
    /// count once, so a lower bound).
    pub hovered: u32,
    /// Points the capture hovered, on a mark or not (several may land on one mark).
    #[serde(default)]
    pub points: u32,
    /// Marks the app draws with a tooltip in the saved state (one tooltip per mark).
    pub of: u32,
    /// How the capture chose the marks it hovered.
    pub rule: String,
}

/// A worksheet's tooltips, as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TooltipStatus {
    /// At least one tooltip compared, and every one agrees.
    Agreeing,
    /// A tooltip compared differs, or the app shows tooltips the workbook hides.
    Differing,
    /// Tableau showed a tooltip on a mark it hovered and the app shows no tooltip on any mark of
    /// the worksheet: a failure of its own, never passed.
    AppShowsNone,
    /// The workbook shows no tooltip and the app shows none: a pass.
    SwitchedOff,
    /// Nothing compared: never counted as agreeing.
    NotEvaluated,
}

/// Why a worksheet's tooltips were not compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TooltipReason {
    /// No evidence capture, or it holds no such dashboard, zone or tooltip section.
    NoEvidence,
    /// Tableau's capture hovered no mark, or showed no tooltip on any mark it hovered, where
    /// the workbook shows tooltips.
    HoverMissed,
    /// The app does not draw the worksheet as a chart.
    NotDrawn,
    /// No shown sample could be paired by mark or text.
    Unpaired,
    /// The app, or its rendered-view evidence, did not render.
    NoRender,
    /// The page was read before it settled ([`AppNotEvaluableReason::NotSettled`]).
    NotSettled,
    /// The page or worksheet has no layout or visual plan.
    NoLayoutPlan,
}

/// Why the app's evidence lists no tooltip for a chart, as the app's evidence reader states it
/// (the probe's tooltip entry, `empty`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum AppTooltipsEmpty {
    /// The chart has no tooltip renderer at all.
    NoRenderer,
    /// Every mark tried lies under something else on the page, so no pointer reaches one.
    Unreachable,
    /// The chart has not drawn, or failed to.
    NotDrawn,
    /// The chart drew no mark of a layer.
    NoMarks,
    /// No layer the chart drew has a tooltip template: the generated app gives it none.
    NoTemplate,
    /// A layer has a template, and it renders no text on any mark drawn.
    Blank,
}

/// How one hovered mark's tooltip differs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipDifference {
    /// Tableau's sample, from 1.
    pub sample: u32,
    /// The main difference.
    pub kind: TooltipDifferenceKind,
    /// Tableau's tooltip, one line per line.
    pub expected: String,
    /// The tooltip of the app's mark with the hovered mark's values when the sample was tied by
    /// mark; else the app's closest tooltip.
    pub actual: String,
    /// The hovered mark's values as Tableau wrote them (`field = value`, one per line), when the
    /// sample was tied by mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
}

/// What differs in a tooltip, the first that applies in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TooltipDifferenceKind {
    /// The app shows a tooltip where the workbook hides it.
    ShownWhereHidden,
    /// Tableau shows a tooltip and the app shows none.
    HiddenWhereShown,
    /// A field is missing, extra or labelled otherwise (`Label: value` lines).
    FieldName,
    /// The same fields in another order.
    Order,
    /// Text other than a `Label: value` line differs (an edited template's static text).
    Text,
    /// A value differs.
    Value,
    /// A number is the same value written in another format (`$0.7M` and `$715.8K`).
    Format,
    /// The text agrees and a run's style differs (weight, size, colour, family, alignment).
    Style,
    /// The command buttons differ.
    Actions,
}

/// The tooltip gate over an app's zones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipTotals {
    /// Lines (zones drawing a worksheet) whose every compared tooltip agrees.
    pub agreeing: u32,
    /// Lines with a compared tooltip that differs.
    pub differing: u32,
    /// Lines where Tableau showed a tooltip and the app shows none.
    #[serde(default)]
    pub app_shows_none: u32,
    /// Lines whose tooltips both sides switch off.
    pub switched_off: u32,
    /// Lines whose tooltips were not compared.
    pub not_evaluated: u32,
    /// Lines not compared where the app shows no tooltip on any mark although the workbook
    /// shows tooltips (counted in `not_evaluated` too).
    #[serde(default)]
    pub not_evaluated_app_shows_none: u32,
    /// Tooltips compared, over all lines.
    pub marks_compared: u32,
    /// Tooltips compared that agree.
    pub marks_agreeing: u32,
    /// Shown samples that could not be paired, over all lines.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub marks_unpaired: u32,
    /// The reasons the samples could not be paired, over all lines.
    #[serde(default, skip_serializing_if = "TooltipUnpairedCounts::is_empty")]
    pub unpaired_by: TooltipUnpairedCounts,
    /// Tooltips compared that were tied to the app's mark by the hovered mark's values.
    #[serde(default)]
    pub marks_tied: u32,
    /// Marks hovered, over all lines.
    pub marks_hovered: u32,
    /// The app's tooltips, over the lines compared.
    pub marks_drawn: u32,
}

impl TooltipTotals {
    /// Adds one line.
    pub fn add(&mut self, line: &TooltipLine) {
        match line.status {
            TooltipStatus::Agreeing => self.agreeing += 1,
            TooltipStatus::Differing => self.differing += 1,
            TooltipStatus::AppShowsNone => self.app_shows_none += 1,
            TooltipStatus::SwitchedOff => self.switched_off += 1,
            TooltipStatus::NotEvaluated => {
                self.not_evaluated += 1;
                if line.app_shows_none && line.tableau_shows != TooltipMode::None {
                    self.not_evaluated_app_shows_none += 1;
                }
            }
        }
        self.marks_compared += line.compared;
        self.marks_agreeing += line.agreeing;
        self.marks_unpaired += line.unpaired;
        self.unpaired_by.add(line.unpaired_by);
        self.marks_tied += line.ties.mark;
        self.marks_hovered += line.coverage.hovered;
        if line.compared > 0 {
            self.marks_drawn += line.coverage.of;
        }
    }
}
// ---- Rendered-view evidence ----------------------------------------------------------------------

/// One comparison of what the app shows with what Tableau's rendered view shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceCheck {
    /// What was compared.
    pub check: EvidenceCheckKind,
    /// Which of the zone's elements, when the check has several kinds (`worksheet title`,
    /// `legend title`, `text`), with its position when the zone has several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Fail when the two differ; not evaluable when Tableau's side was not captured or shows
    /// nothing to compare.
    pub outcome: GateOutcome,
    /// Why the comparison could not be made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// What differs, in the order found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<EvidenceDifference>,
}

/// The comparisons with Tableau's rendered view that G4c makes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceCheckKind {
    /// A text block's lines, runs and their styles (titles, text objects, legend titles).
    Text,
    /// A legend's kind, entries in order, and swatch colours or ramp stops.
    Legend,
    /// A filter or parameter control as displayed.
    Control,
    /// A chart's tick labels (the sequence on each side), axis titles, header labels and field
    /// labels.
    Axes,
    /// Tooltip text and styles, for the marks Tableau's capture hovered.
    Tooltips,
    /// The colours a chart's marks paint, counted the same way on both sides (a screenshot of
    /// the panes with everything else hidden): each significant colour on one side is on the
    /// other. Not evaluable where Tableau's panes were not counted whole.
    MarkColours,
    /// The colours of what a chart draws with its marks in the panes (gridlines, zero lines,
    /// dividers, reference lines and bands, mark labels), compared as mark colours are.
    GuideColours,
    /// The shape of each mark colour: a bar's thickness, a line's width, point markers drawn or
    /// not.
    MarkGeometry,
    /// A drawn map's marks: as many on each layer as Tableau's scene lists, counted exactly.
    /// Made only for a zone where either side draws a map.
    MapMarks,
    /// A drawn map's view: how much of it the box of Tableau's marks fills (its zoom) and where
    /// its centre is, against Tableau's. Calibrating until its tolerance is approved.
    MapExtent,
    /// A drawn map's points: where the app draws each against where Tableau's coordinates for
    /// it fall in the app's view, with the app's geocoding (km) stated apart. Calibrating until
    /// its tolerance is approved.
    MapPositions,
    /// A mark Tableau's capture hovered is in the app's rows but outside its visible window.
    MarkWindow,
    /// The custom shape images (icons) Tableau draws a chart's marks with. Made only for a zone
    /// Tableau's capture lists as drawing them, or on every chart zone when that section failed;
    /// not evaluable while the app draws no custom shape.
    CustomShapes,
    /// A chart's discrete headers in Tableau's display order: every member of each level, per
    /// parent, those scrolled out of view included. Made only where Tableau's capture reads the
    /// display order.
    MemberOrder,
}

/// One difference between the app and Tableau's rendered view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceDifference {
    /// Machine-readable kind (`text`, `fontSize`, `color`, `axisTicks`, `markColour`, …).
    pub kind: String,
    /// Where, for humans: the line, run, side or entry.
    pub at: String,
    /// Tableau's value.
    pub expected: String,
    /// The app's value.
    pub actual: String,
    /// Which side has what differs. Absent in reports written before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<DifferenceDirection>,
}

/// Which side of a comparison has what differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DifferenceDirection {
    /// Tableau shows it and the app does not (an entry, a line, a control, a readout, a colour).
    MissingFromApp,
    /// The app shows it and Tableau does not.
    NotInTableau,
    /// Both sides show it, differently.
    Differs,
}

/// Whether the app was compared with Tableau's rendered view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceSummary {
    /// Compared, or why not.
    pub status: EvidenceStatus,
    /// The evidence capture's path, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Details, for humans: why the comparison was not made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Per check, how many comparisons passed, failed and could not be made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<EvidenceCount>,
    /// Zones whose mark colours are reported beside their checks.
    #[serde(default)]
    pub mark_colours: u32,
    /// The tooltip gate over the app's zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltips: Option<TooltipTotals>,
    /// Sheets in the capture the app has nothing to compare with (standalone worksheets and
    /// stories, which the app does not draw as pages), by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncompared: Vec<String>,
}

/// Whether the evidence comparison was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceStatus {
    /// The app was compared with the capture.
    Compared,
    /// No evidence capture was given: nothing the rendered view shows was checked.
    Absent,
    /// The evidence capture could not be read, or its scenario failed.
    Failed,
}

/// How the comparisons of one kind fared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceCount {
    /// The check.
    pub check: EvidenceCheckKind,
    /// Comparisons that passed.
    pub pass: u32,
    /// Comparisons that failed.
    pub fail: u32,
    /// Comparisons that could not be made.
    pub not_evaluable: u32,
}

/// The colours a zone's panes paint in Tableau and in the app, by pixel count. The checks
/// ([`EvidenceCheckKind::MarkColours`], [`EvidenceCheckKind::GuideColours`],
/// [`EvidenceCheckKind::MarkGeometry`]) carry what differs; this is what they were made on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkColourEvidence {
    /// Tableau's histogram, counted on the evidence capture's marks screenshot when the gate
    /// ran; absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau: Option<ColourHistogram>,
    /// The app's histogram, counted on its mark screenshot over the zone's plot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<ColourHistogram>,
    /// Unused since the colour checks joined the gate (their differences are on the checks);
    /// kept so that older reports still read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<EvidenceDifference>,
    /// Why a side is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The colours counted present only because the other side paints them exactly, its
    /// clusters there being named after neighbouring shades.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub painted: Vec<PaintedColour>,
}

/// A colour of one side that no cluster of the other side is named within the tolerance of,
/// counted present because the other side's marks screenshot paints it: the exact pixels that
/// matched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaintedColour {
    /// Whose colour it is: Tableau's (found in the app's pixels) or the app's (found in
    /// Tableau's).
    pub side: ColourSide,
    /// The check it was found for: mark colours or guide colours.
    pub check: EvidenceCheckKind,
    /// The colour's cluster, `#rrggbb`.
    pub color: String,
    /// The cluster's share of its class, from 0 to 1.
    pub share: f64,
    /// ΔE to the nearest cluster name on the other side; absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nearest_delta_e: Option<f64>,
    /// The other side's exact pixels within the distance.
    pub pixels: u64,
    /// Their share of the other side's pixels on the page, from 0 to 1.
    pub page_share: f64,
    /// The other side's cluster holding most of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster: Option<String>,
    /// The exact colours that matched, most pixels first (at most five).
    pub exact: Vec<crate::oracle::ColourCount>,
}

/// One side of a comparison with Tableau's rendered view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ColourSide {
    /// Tableau's rendered view.
    Tableau,
    /// The app.
    App,
}

/// One side's pane pixels, by colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColourHistogram {
    /// Pixels counted (at least half opaque on a screenshot; fully opaque on the canvases of an
    /// older capture).
    pub opaque_pixels: u64,
    /// The most frequent colours, most frequent first.
    pub colours: Vec<crate::oracle::ColourCount>,
    /// Whether every pixel the panes paint was counted, and why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<crate::oracle::ColourCoverage>,
    /// The clusters that are marks, with their shapes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<crate::oracle::ColourCluster>,
    /// The clusters that are guides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guides: Vec<crate::oracle::ColourCluster>,
}

/// How alike two screenshots of a dashboard are (`1` identical), as a whole and per zone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Similarity {
    /// The whole dashboard; absent when either screenshot is too small to score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<f64>,
    /// Each zone both sides draw, worst first; zones too small to score last.
    pub zones: Vec<ZoneSimilarity>,
    /// The app's screenshot, relative to the run's output folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_screenshot: Option<String>,
    /// Tableau's screenshot, as a path relative to the evidence capture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_screenshot: Option<String>,
    /// The reviewer's picture (Tableau, the app and their difference side by side, zones
    /// outlined and numbered worst first), relative to the run's output folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

/// How alike one zone looks in the app and in Tableau.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneSimilarity {
    /// The zone's DOM id.
    pub zone: String,
    /// Tableau's zone id.
    pub zone_id: i64,
    /// What the zone shows, which decides how its structure is compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SimilarityZoneKind>,
    /// `structure × colour`, `0` to `1` (`1` identical); absent when the zone is too small to
    /// score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// The structural term: line structure for text, blurred SSIM otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure: Option<f64>,
    /// The hue-set term.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<f64>,
    /// Whether the score is below 0.7: a reviewer should look at this zone. Above it,
    /// calibration saw benign differences only (a pixel or two of shift, a face 1% narrower).
    #[serde(default)]
    pub look: bool,
    /// The zone's rank, worst first, from 1; 0 when it could not be scored. The reviewer's
    /// picture labels each zone with it.
    #[serde(default)]
    pub rank: u32,
}

/// What a scored zone shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SimilarityZoneKind {
    /// A text object or a title: compared by line structure.
    Text,
    /// A worksheet.
    Viz,
    /// A filter, parameter, legend, highlighter or button.
    Control,
    /// An image or a web page.
    Image,
}

const fn is_zero(n: &u64) -> bool {
    *n == 0
}

const fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}

const fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}
