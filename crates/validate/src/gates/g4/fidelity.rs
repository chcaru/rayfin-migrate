//! Gate G4c: the app compared with Tableau's rendered view, the oracle's evidence capture
//! ([`EvidenceCapture`]) against the evidence the app's probe reports for the same dashboard
//! (`__rfmProbe.evidence()`, read by [`render`](super::render)).
//!
//! Each dashboard of the app is paired with the capture's dashboard of the same name, and each
//! zone with Tableau's zone of the same id. Every zone's text blocks (text objects, dashboard,
//! worksheet titles, legend titles), legends and controls are compared; in a zone that draws a
//! worksheet's chart, so are its axes and headers, its tooltips and its panes' colours (not
//! evaluable for a worksheet the app does not draw as a chart of the grammar). The comparisons
//! are those of [`crate::gates::evidence`]; this module pairs the two sides and adds what those
//! functions leave to the caller:
//!
//! - an element Tableau shows and the app does not draw at all is a `missing` difference, and one
//!   the app draws where Tableau shows none of its kind is an `extra` difference (the functions
//!   compare two elements that exist);
//! - a zone where Tableau shows no axis or header (and hovered marks that showed no tooltip) is
//!   compared as such: the app must show none either. Tableau's evidence is then the absence; a
//!   section that was not captured, or a zone that was not hovered, stays not evaluable;
//! - axes are compared per axis by [`axes::compare_axes`]: on each side as many axes as Tableau
//!   draws (an axis Tableau draws once for several panes is one axis), and each axis's tick
//!   labels equal to Tableau's, in screen order.
//!
//! A zone that draws a chart also has its panes' colours compared, both sides counted the same
//! way ([`colour::histogram`] on a screenshot of the panes with everything but the marks
//! layer hidden; Tableau's counted again from its stored screenshot when the capture is
//! loaded, so that an older capture is read by today's counting): the mark colours, the guide
//! colours, and the shape each mark colour paints, each its own check. A zone whose panes
//! Tableau's capture did not count whole is not evaluable for all three. The histograms are
//! kept on the zone for a reviewer. The screenshots' similarity is a reviewer's evidence and
//! never gates: [`write_comparisons`] writes the picture a reviewer reads it from.
//!
//! A zone where either side draws a map also has its marks counted, layer by layer
//! ([`map::compare_map_marks`]) against the marks of Tableau's scene, read with the zone's
//! tooltips.
//!
//! A chart zone whose marks Tableau draws with custom shape images (the capture's
//! `customShapes`) is not evaluable on them, the images named, since the app draws none; its mark
//! colours and geometry are then not evaluable for the same reason, because the pixels counted
//! are the images'. Which mark draws which image is not captured, so this holds for the whole
//! zone.
//!
//! A chart zone, where Tableau's capture reads its display order (the capture's `order`), also
//! has each discrete header level's members compared in order, per parent
//! ([`order::compare_side`]), against the order the app's chart reports in its probe snapshot
//! (`grammar.order`), every member counted, those outside a window or scrolled out of view too.
//!
//! A sheet drawn by a composite built on the chart grammar ([`rfm_ir::gates::SheetLayer::draws_chart`], for
//! example a single-value card) is checked as a chart: the composite reports to the probe what
//! the chart it is made of draws. Any other composite is `notAChart` for the chart checks.
//!
//! Font families are compared by the first family a run names: the app declares each of Tableau's
//! families under its own name, mapped to a bundled substitute (`packages/kit/fonts/faces.json`),
//! and keeps a system font's name, so a run naming another family is a real difference.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rfm_ir::NodeId;
use rfm_ir::app::{AppInput, DashboardModule, SheetModule, ZoneModule, ZoneRender};
use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, AppTooltipsEmpty, ColourHistogram, DifferenceDirection,
    EvidenceCheck, EvidenceCheckKind, EvidenceCount, EvidenceDifference, EvidenceStatus,
    EvidenceSummary, G4cDashboard, G4cReport, G4cZone, GateOutcome, MarkColourEvidence, RowWindow,
    Similarity, SimilarityZoneKind, TooltipLine, TooltipReason, TooltipTotals,
    TooltipUnpairedReason, ZoneSimilarity,
};
use rfm_ir::layout::PixelSize;
use rfm_ir::oracle::{
    ColourSource, Control, ControlMode, CustomShape, Evidence, EvidenceCapture, Failure,
    FailureReason, Legend, MarkColours, Rect, SheetEvidence, SheetType, TextBlock, TextRole,
    VizAxes, ZoneOrder, ZoneShapes, ZoneTooltips,
};
use rfm_ir::visual::{Channel, MarkType, TemplatePart, TooltipMode, TooltipPlan, WorksheetPlan};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::live::{CallStatus, LiveCall};
use super::render::DashboardRender;
use super::tabs;
use crate::gates::evidence::similarity::{Image, ZonePair};
use crate::gates::evidence::tooltip::{AppMark, AppMarks, AppTooltip, LineHead};
use crate::gates::evidence::{
    Difference, DifferenceKind, NotEvaluableReason, Outcome, Tolerances, axes, colour, control,
    legend, map, order, similarity, text, tooltip,
};

/// Fails the mark colours of a capture rendered at a device pixel ratio other than 1, the app's:
/// Tableau draws hairlines one device pixel wide (half a CSS pixel at 2, fainter on the
/// screenshot) and anti-aliases at the device's resolution, so its colours and shapes are not
/// those the app's render can be held to. Their zones are then not evaluable on colours, guides
/// and geometry. The other checks read the DOM and do not depend on the ratio.
fn refuse_pixels_at_another_ratio(capture: &mut EvidenceCapture) {
    let Some(ratio) = capture
        .device_scale_factor
        .filter(|ratio| (ratio - 1.0).abs() > f64::EPSILON)
    else {
        return;
    };
    for sheet in capture
        .scenarios
        .iter_mut()
        .flat_map(|scenario| scenario.sheets.iter_mut())
    {
        if sheet.mark_colours.is_some() {
            sheet.mark_colours = Some(Evidence::Failed(Failure::new(
                FailureReason::InvalidResult,
                format!(
                    "the view was captured at device pixel ratio {ratio} and the app is rendered at 1: \
                     hairlines and anti-aliasing differ, so colours and shapes are not compared"
                ),
            )));
        }
    }
}

/// The comparisons' tolerances, with font families compared through the app's font mapping.
fn tolerances() -> Tolerances {
    Tolerances {
        font_family: true,
        ..Tolerances::default()
    }
}

/// Tableau's rendered view of a workbook, as an evidence capture holds it: given, absent, or
/// unreadable.
#[derive(Debug, Clone)]
pub struct TableauView {
    source: Option<PathBuf>,
    state: State,
}

#[derive(Debug, Clone)]
enum State {
    Absent,
    Failed(String),
    Loaded(Box<EvidenceCapture>),
}

impl TableauView {
    /// No evidence capture: the gates say that nothing the rendered view shows was compared.
    #[must_use]
    pub const fn absent() -> Self {
        Self {
            source: None,
            state: State::Absent,
        }
    }

    /// Reads an evidence capture. A file that cannot be read is recorded, not an error: the gates
    /// then report the comparison as failed to load. The mark colours are counted again from the
    /// marks screenshots stored beside it, so that a capture taken before the counting changed
    /// is compared by today's counting, never silently by an older one.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let state = match std::fs::read(path) {
            Err(error) => State::Failed(format!("cannot read {}: {error}", path.display())),
            Ok(bytes) => match serde_json::from_slice::<EvidenceCapture>(&bytes) {
                Err(error) => State::Failed(format!(
                    "{} is not an evidence capture: {error}",
                    path.display()
                )),
                Ok(capture) => return Self::from_capture(capture, path),
            },
        };
        Self {
            source: Some(path.to_owned()),
            state,
        }
    }

    /// The evidence capture beside an oracle capture (`<id>.evidence.json` beside `<id>.json`, as
    /// `oracle evidence` and `cargo xtask corpus evidence` write them), when there is one.
    #[must_use]
    pub fn beside(capture: &Path) -> Option<PathBuf> {
        let stem = capture.file_stem()?.to_str()?;
        let path = capture.with_file_name(format!("{stem}.evidence.json"));
        path.is_file().then_some(path)
    }

    /// An evidence capture already read; `source` is where it came from. Its mark colours are
    /// counted again from the marks screenshots beside `source`, as [`Self::load`] does.
    #[must_use]
    pub fn from_capture(mut capture: EvidenceCapture, source: &Path) -> Self {
        let dir = source.parent().unwrap_or_else(|| Path::new(""));
        crate::oracle::recount_mark_colours_per_sheet(&mut capture, dir);
        refuse_pixels_at_another_ratio(&mut capture);
        Self {
            source: Some(source.to_owned()),
            state: State::Loaded(Box::new(capture)),
        }
    }

    /// The evidence capture, when one was read.
    #[must_use]
    pub fn evidence(&self) -> Option<&EvidenceCapture> {
        match &self.state {
            State::Loaded(capture) => Some(capture),
            State::Absent | State::Failed(_) => None,
        }
    }

    /// The size Tableau drew each worksheet shown alone at, by name: the page a worksheet tab
    /// fills in the window the evidence was read in, whichever address of the workbook it was
    /// read at. Plan tabs at it so that the app's tab is compared with Tableau's at the same
    /// window. Empty when there is no readable evidence.
    #[must_use]
    pub fn tab_sizes(&self) -> BTreeMap<String, PixelSize> {
        let Ok(scenario) = self.scenario() else {
            return BTreeMap::new();
        };
        scenario
            .sheets
            .iter()
            .filter_map(|s| {
                // Found as the gates find the tab's evidence: a worksheet outside any story, the
                // first of its name, and none when that one failed.
                let compared = self.sheet(SheetType::Worksheet, "worksheet", &s.name);
                let bounds = compared.ok()?.bounds?;
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "a page's size in CSS pixels is far inside i64"
                )]
                let size = PixelSize {
                    width: bounds.width.round() as i64,
                    height: bounds.height.round() as i64,
                };
                (size.width > 0 && size.height > 0).then(|| (s.name.clone(), size))
            })
            .collect()
    }

    /// The capture's default scenario, or why there is none to compare with.
    fn scenario(&self) -> Result<&rfm_ir::oracle::ScenarioEvidence, String> {
        let State::Loaded(capture) = &self.state else {
            return Err("no evidence capture".to_owned());
        };
        let scenario = capture
            .scenarios
            .first()
            .ok_or_else(|| "the evidence capture has no scenario".to_owned())?;
        match &scenario.failure {
            Some(failure) => Err(format!(
                "the evidence capture's scenario {} failed: {}",
                scenario.id, failure.message
            )),
            None => Ok(scenario),
        }
    }

    /// Tableau's evidence of the page `page` (a dashboard, or a worksheet shown as a tab of its
    /// own, whose zones are then numbered as the page numbers them: see [`tabs`]), or why it is
    /// not there.
    pub(super) fn page(
        &self,
        page: &DashboardModule,
    ) -> Result<Cow<'_, SheetEvidence>, AppNotEvaluable> {
        let missing = |message| AppNotEvaluable {
            reason: AppNotEvaluableReason::EvidenceMissing,
            message,
        };
        if tabs::is_tab(page).map_err(|error| super::no_render(&error.to_string()))? {
            let sheet = self
                .sheet(SheetType::Worksheet, "worksheet", &page.name)
                .map_err(missing)?;
            let ids = tabs::page_ids(page, sheet)
                .ok_or_else(|| super::no_layout_plan("page", &page.name))?;
            Ok(Cow::Owned(tabs::as_page(sheet, &ids)))
        } else {
            self.sheet(SheetType::Dashboard, "dashboard", &page.name)
                .map(Cow::Borrowed)
                .map_err(missing)
        }
    }

    /// Tableau's evidence of the sheet of type `sheet_type` (`what`) named `name`, outside any
    /// story, or why it is not there.
    fn sheet(
        &self,
        sheet_type: SheetType,
        what: &str,
        name: &str,
    ) -> Result<&SheetEvidence, String> {
        let scenario = self.scenario()?;
        let sheet = scenario
            .sheets
            .iter()
            .find(|s| s.sheet_type == sheet_type && s.story_point.is_none() && s.name == name)
            .ok_or_else(|| format!("the evidence capture does not show the {what} {name:?}"))?;
        match &sheet.failure {
            Some(failure) => Err(format!(
                "the evidence of the {what} {name:?} failed: {}",
                failure.message
            )),
            None => Ok(sheet),
        }
    }

    /// The summary a report starts from: compared, absent or failed, with no counts yet.
    fn summary(&self, input: &AppInput) -> EvidenceSummary {
        let (status, message) = match &self.state {
            State::Absent => (
                EvidenceStatus::Absent,
                Some(
                    "no evidence capture was given: what Tableau's rendered view shows (text \
                     styles, legends, controls, axes, tooltips) was not compared"
                        .to_owned(),
                ),
            ),
            State::Failed(message) => (EvidenceStatus::Failed, Some(message.clone())),
            State::Loaded(_) => match self.scenario() {
                Ok(_) => (EvidenceStatus::Compared, None),
                Err(message) => (EvidenceStatus::Failed, Some(message)),
            },
        };
        let uncompared = self
            .scenario()
            .map(|scenario| {
                scenario
                    .sheets
                    .iter()
                    .filter(|s| {
                        let page = match s.sheet_type {
                            SheetType::Dashboard => false,
                            SheetType::Worksheet => true,
                            SheetType::Story => return true,
                        };
                        s.story_point.is_some()
                            || !input
                                .dashboards
                                .iter()
                                .any(|d| d.name == s.name && tabs::is_tab(d) == Ok(page))
                    })
                    .map(|s| match &s.story_point {
                        Some(point) => format!("{} (story point {})", s.name, point.index + 1),
                        None => s.name.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        EvidenceSummary {
            status,
            source: self.source.as_ref().map(|p| p.display().to_string()),
            message,
            checks: Vec::new(),
            mark_colours: 0,
            tooltips: None,
            uncompared,
        }
    }

    /// The folder screenshot paths in the capture are relative to.
    fn folder(&self) -> Option<&Path> {
        self.source.as_deref().and_then(Path::parent)
    }
}

// ---- The app's side ------------------------------------------------------------------------------

/// What the app's probe reported for one dashboard, keyed by zone DOM id.
#[derive(Debug, Default)]
struct AppView {
    /// Why the app's evidence is not there; every check is then not evaluable.
    failure: Option<String>,
    texts: Vec<(String, TextBlock)>,
    legends: Vec<(String, Legend)>,
    controls: Vec<(String, Control)>,
    axes: Vec<(String, VizAxes)>,
    tooltips: Vec<(String, Vec<AppTooltip>)>,
    /// The marks the app draws, by zone, when its evidence lists them.
    tooltip_marks: Vec<(String, AppMarks)>,
    /// The windows of charts that do not draw all their rows, by zone.
    windows: Vec<(String, RowWindow)>,
    /// The order each chart lays its discrete headers out in, by zone.
    orders: Vec<(String, ProbeOrder)>,
    /// Why a chart lists no tooltip, by zone, when the app's evidence says.
    tooltip_empty: Vec<(String, AppTooltipsEmpty)>,
    plots: Vec<(String, Rect)>,
    /// The app's statements of what it leaves out, by zone.
    omissions: Vec<(String, String)>,
    marks: Option<Image>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeEvidence {
    #[serde(default)]
    texts: Vec<Value>,
    #[serde(default)]
    legends: Vec<Value>,
    #[serde(default)]
    controls: Vec<Value>,
    #[serde(default)]
    axes: Vec<Value>,
    #[serde(default)]
    tooltips: Vec<ProbeTooltips>,
    #[serde(default)]
    plots: Vec<ProbePlot>,
    #[serde(default)]
    omissions: Vec<ProbeOmission>,
}

/// A chart's grammar `order`: per side, its discrete fields by the chart's names for them.
#[derive(Debug, Deserialize)]
struct ProbeOrder {
    rows: ProbeOrderSide,
    columns: ProbeOrderSide,
}

#[derive(Debug, Deserialize)]
struct ProbeOrderSide {
    levels: Vec<ProbeOrderLevel>,
    members: Vec<order::AppMember>,
    complete: bool,
}

#[derive(Debug, Deserialize)]
struct ProbeOrderLevel {
    field: String,
}

#[derive(Debug, Deserialize)]
struct ProbeOmission {
    zone: Option<String>,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeTooltips {
    zone: Option<String>,
    #[serde(default)]
    tooltips: Vec<ProbeTooltip>,
    #[serde(default)]
    marks: Option<Vec<ProbeMark>>,
    #[serde(default)]
    marks_complete: Option<bool>,
    #[serde(default)]
    empty: Option<AppTooltipsEmpty>,
}

#[derive(Debug, Deserialize)]
struct ProbeMark {
    layer: u32,
    #[serde(default)]
    values: Vec<Value>,
    tooltip: Option<usize>,
    reach: Option<bool>,
    #[serde(default)]
    x: Option<f64>,
    #[serde(default)]
    y: Option<f64>,
    #[serde(default)]
    r: Option<f64>,
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct ProbeTooltip {
    lines: Vec<rfm_ir::oracle::TextLine>,
    #[serde(default)]
    actions: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ProbePlot {
    zone: Option<String>,
    rect: Rect,
}

impl AppView {
    fn read(render: &DashboardRender) -> Self {
        let mut view = Self::default();
        if render.evidence.is_null() {
            view.failure = Some(if render.evidence_failures.is_empty() {
                "the app's rendered-view evidence was not read".to_owned()
            } else {
                render.evidence_failures.join("; ")
            });
            return view;
        }
        let parsed = serde_json::from_value::<ProbeEvidence>(render.evidence.clone())
            .map_err(|e| e.to_string())
            .and_then(|probe| {
                Ok((
                    probe.texts.as_slice().try_into_keyed()?,
                    probe.legends.as_slice().try_into_keyed()?,
                    probe.controls.as_slice().try_into_keyed()?,
                    probe.axes.as_slice().try_into_keyed()?,
                    probe,
                ))
            });
        let (texts, legends, controls, axes, probe) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                view.failure = Some(format!("the app's evidence does not parse: {error}"));
                return view;
            }
        };
        view.texts = texts;
        view.legends = legends;
        view.controls = controls;
        view.axes = axes;
        view.windows = render.snapshot["charts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|chart| {
                let zone = chart["zone"].as_str()?;
                let window = RowWindow::deserialize(&chart["window"]).ok()?;
                (window.shown < window.total).then(|| (zone.to_owned(), window))
            })
            .collect();
        view.orders = render.snapshot["charts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|chart| {
                let zone = chart["zone"].as_str()?;
                let order = ProbeOrder::deserialize(&chart["grammar"]["order"]).ok()?;
                Some((zone.to_owned(), order))
            })
            .collect();
        view.tooltips = Vec::new();
        for t in probe.tooltips {
            let Some(zone) = t.zone else { continue };
            if let Some(empty) = t.empty.filter(|_| t.tooltips.is_empty()) {
                view.tooltip_empty.push((zone.clone(), empty));
            }
            // Indices into the zone's tooltips, which gather every chart of the zone in order.
            let offset: usize = AppView::in_zone(&view.tooltips, &zone)
                .iter()
                .map(|t| t.len())
                .sum();
            if let Some(marks) = t.marks {
                let at = match view.tooltip_marks.iter().position(|(z, _)| *z == zone) {
                    Some(at) => at,
                    None => {
                        view.tooltip_marks.push((
                            zone.clone(),
                            AppMarks {
                                marks: Vec::new(),
                                complete: true,
                            },
                        ));
                        view.tooltip_marks.len() - 1
                    }
                };
                let entry = &mut view.tooltip_marks[at].1;
                entry.complete &= t.marks_complete != Some(false);
                entry.marks.extend(marks.into_iter().map(|m| AppMark {
                    layer: m.layer,
                    values: m.values,
                    tooltip: m.tooltip.map(|i| i + offset),
                    reach: m.reach,
                    x: m.x,
                    y: m.y,
                    r: m.r,
                    lat: m.lat,
                    lon: m.lon,
                }));
            }
            let tooltips = t
                .tooltips
                .into_iter()
                .map(|tooltip| AppTooltip {
                    lines: tooltip.lines,
                    actions: tooltip.actions,
                })
                .collect();
            view.tooltips.push((zone, tooltips));
        }
        view.plots = probe
            .plots
            .into_iter()
            .filter_map(|p| Some((p.zone?, p.rect)))
            .collect();
        view.omissions = probe
            .omissions
            .into_iter()
            .filter_map(|o| Some((o.zone?, o.text)))
            .collect();
        view.marks = render
            .marks
            .as_deref()
            .and_then(|png| Image::decode_png(png).ok());
        view
    }

    fn in_zone<'a, T>(items: &'a [(String, T)], zone: &str) -> Vec<&'a T> {
        items
            .iter()
            .filter(|(z, _)| z == zone)
            .map(|(_, item)| item)
            .collect()
    }
}

/// Probe entries name their zone by DOM id where Tableau's evidence has a zone id: the entries
/// are read with a zone id of 0 and keyed by the DOM id. An entry outside any zone is dropped.
trait TryIntoKeyed {
    fn try_into_keyed<T: DeserializeOwned>(self) -> Result<Vec<(String, T)>, String>;
}

impl TryIntoKeyed for &[Value] {
    fn try_into_keyed<T: DeserializeOwned>(self) -> Result<Vec<(String, T)>, String> {
        let mut out = Vec::new();
        for item in self {
            let Some(zone) = item["zone"].as_str() else {
                continue;
            };
            let mut item = item.clone();
            item["zone"] = Value::from(0);
            let parsed = serde_json::from_value(item).map_err(|e| format!("zone {zone}: {e}"))?;
            out.push((zone.to_owned(), parsed));
        }
        Ok(out)
    }
}

// ---- The gate ------------------------------------------------------------------------------------

/// Gate G4c over a rendered app, compared with Tableau's rendered view (`view`, which may be
/// [`TableauView::absent`]: the gate is then not evaluable, and its summary says that nothing the
/// view shows was compared).
#[must_use]
pub fn g4c(input: &AppInput, render: &super::Render, view: &TableauView) -> G4cReport {
    g4c_rows(input, render, view, Rows::Fixtures)
}

/// Which query result the app draws its marks from.
#[derive(Debug, Clone, Copy)]
pub enum Rows<'a> {
    /// The saved-state fixture of each worksheet.
    Fixtures,
    /// The app's live calls; only an answered call with a result supplies rows.
    Live(&'a [LiveCall]),
}

impl<'a> Rows<'a> {
    fn for_sheet(self, input: &'a AppInput, sheet: &SheetModule) -> Option<&'a [Vec<Value>]> {
        match self {
            Self::Fixtures => Some(
                input
                    .fixtures
                    .iter()
                    .find(|f| f.query == sheet.query)
                    .filter(|f| f.missing.is_none())
                    .map_or(&[], |f| f.rows.as_slice()),
            ),
            Self::Live(calls) => {
                if !input
                    .queries
                    .iter()
                    .any(|q| q.name == sheet.query && q.dax.is_some())
                {
                    return None;
                }
                calls
                    .iter()
                    .filter(|c| c.query == sheet.query && c.status == CallStatus::Answered)
                    .find_map(|c| c.result.as_ref().ok())
                    .map(|table| table.rows.as_slice())
            }
        }
    }
}

/// Gate G4c, using `rows` to distinguish a mark outside the app's window from a missing row.
#[must_use]
pub fn g4c_rows(
    input: &AppInput,
    render: &super::Render,
    view: &TableauView,
    rows: Rows<'_>,
) -> G4cReport {
    let app = input.app.package.clone();
    let invalid = input.check_pages().err();
    let mut evidence = view.summary(input);
    let unmade = if let Some(error) = &invalid {
        Some(super::no_render(&error.to_string()))
    } else if let Some(failure) = &render.failure {
        Some(super::no_render(failure))
    } else if evidence.status == EvidenceStatus::Compared {
        None
    } else {
        Some(AppNotEvaluable {
            reason: AppNotEvaluableReason::EvidenceMissing,
            message: evidence.message.clone().unwrap_or_default(),
        })
    };
    if let Some(unmade) = unmade {
        let reason = if render.failure.is_some() {
            TooltipReason::NoRender
        } else {
            TooltipReason::NoEvidence
        };
        let mut tally = Tally::default();
        if invalid.is_none() {
            for dashboard in &input.dashboards {
                tally.unscored(input, dashboard, reason, &unmade.message);
            }
        }
        let tooltips = tally.finish(&mut evidence);
        return G4cReport {
            app,
            outcome: GateOutcome::NotEvaluable,
            not_evaluable: Some(unmade),
            evidence,
            dashboards: Vec::new(),
            tooltips,
        };
    }
    let charted = charted(input, render);
    let mut tally = Tally::default();
    let dashboards: Vec<G4cDashboard> = input
        .dashboards
        .iter()
        .map(|dashboard| {
            let rendered = render
                .dashboards
                .iter()
                .find(|r| r.dom_id == dashboard.dom_id);
            g4c_dashboard(input, view, dashboard, rendered, &charted, &mut tally, rows)
        })
        .collect();
    let reported = dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .filter(|z| z.mark_colours.is_some())
        .count();
    evidence.mark_colours = u32::try_from(reported).unwrap_or(u32::MAX);
    let tooltips = tally.finish(&mut evidence);
    let (outcome, not_evaluable) = super::combine(
        dashboards
            .iter()
            .map(|d| (d.outcome, d.not_evaluable.as_ref())),
        "the app has no dashboard",
    );
    G4cReport {
        app,
        outcome,
        not_evaluable,
        evidence,
        dashboards,
        tooltips,
    }
}

/// The worksheets (by id) drawn as a chart of the grammar, directly or by a composite built on
/// it, and rendered: the zones that draw them have axes, tooltips and pane colours to compare.
fn charted<'a>(input: &'a AppInput, render: &super::Render) -> BTreeSet<&'a NodeId> {
    let mut charts: BTreeMap<&str, &Value> = BTreeMap::new();
    for dashboard in &render.dashboards {
        for chart in dashboard.snapshot["charts"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(id) = chart["id"].as_str() {
                charts.entry(id).or_insert(chart);
            }
        }
    }
    let grammar: BTreeSet<&str> = render
        .sheets
        .iter()
        .filter(|s| s.draws_chart())
        .map(|s| s.sheet.as_str())
        .collect();
    input
        .sheets
        .iter()
        .filter(|sheet| {
            grammar.contains(sheet.name.as_str())
                && charts
                    .get(sheet.dom_id.as_str())
                    .is_some_and(|c| c["status"] == "rendered" && c["grammar"].is_object())
        })
        .map(|sheet| &sheet.id)
        .collect()
}

fn zone_sheet<'a>(input: &'a AppInput, zone: &ZoneModule) -> Option<&'a SheetModule> {
    match &zone.content {
        ZoneRender::Sheet { sheet, .. } => input.sheets.iter().find(|s| &s.id == sheet),
        _ => None,
    }
}

fn empty_dashboard(dashboard: &DashboardModule) -> G4cDashboard {
    G4cDashboard {
        dashboard: dashboard.name.clone(),
        dom_id: dashboard.dom_id.clone(),
        outcome: GateOutcome::NotEvaluable,
        not_evaluable: None,
        zones: Vec::new(),
        similarity: None,
    }
}

fn g4c_dashboard(
    input: &AppInput,
    view: &TableauView,
    dashboard: &DashboardModule,
    rendered: Option<&DashboardRender>,
    charted: &BTreeSet<&NodeId>,
    tally: &mut Tally,
    rows: Rows<'_>,
) -> G4cDashboard {
    let mut out = empty_dashboard(dashboard);
    let rendered = match rendered {
        Some(rendered) if rendered.failure.is_none() => rendered,
        _ => {
            let message = rendered
                .and_then(|r| r.failure.as_deref())
                .unwrap_or("the dashboard was not rendered");
            tally.unscored(input, dashboard, TooltipReason::NoRender, message);
            out.not_evaluable = Some(super::no_render(message));
            return out;
        }
    };
    if !rendered.settled {
        let why = super::not_settled(rendered);
        tally.unscored(input, dashboard, TooltipReason::NotSettled, &why.message);
        out.not_evaluable = Some(why);
        return out;
    }
    let tableau = match view.page(dashboard) {
        Ok(tableau) => tableau,
        Err(mut why) => {
            if why.reason == AppNotEvaluableReason::NoLayoutPlan
                && let Some(failure) = AppView::read(rendered).failure
            {
                why = super::no_render(&failure);
            }
            let reason = match why.reason {
                AppNotEvaluableReason::NoLayoutPlan => TooltipReason::NoLayoutPlan,
                AppNotEvaluableReason::NoRender => TooltipReason::NoRender,
                _ => TooltipReason::NoEvidence,
            };
            tally.unscored(input, dashboard, reason, &why.message);
            out.not_evaluable = Some(why);
            return out;
        }
    };
    out.similarity = similarity(view, &tableau, dashboard, rendered);
    let pair = DashboardPair {
        tableau: &tableau,
        tableau_marks: tableau
            .marks_screenshot
            .as_ref()
            .and_then(Evidence::captured)
            .and_then(|shot| std::fs::read(view.folder()?.join(&shot.file)).ok())
            .and_then(|bytes| Image::decode_png(&bytes).ok()),
        app: AppView::read(rendered),
        rows,
        maps_read: view
            .evidence()
            .is_some_and(|capture| capture.schema_version >= axes::MAP_SCHEMA_VERSION),
        view_url: view.evidence().map(|capture| capture.view_url.clone()),
    };
    if let Some(failure) = &pair.app.failure {
        tally.unscored(input, dashboard, TooltipReason::NoRender, failure);
        out.not_evaluable = Some(super::no_render(failure));
        return out;
    }
    if dashboard.plan.is_none() {
        let why = super::no_layout_plan("page", &dashboard.name);
        tally.unscored(input, dashboard, TooltipReason::NoLayoutPlan, &why.message);
        out.not_evaluable = Some(why);
        return out;
    }
    for (index, zone) in dashboard.zones.iter().enumerate() {
        if super::swapped_out(dashboard, zone) {
            continue;
        }
        let sheet = zone_sheet(input, zone);
        let mut checks = zone_checks(&pair, zone);
        let mut mark_colours = None;
        match sheet {
            Some(sheet)
                if let Some(plan) = &sheet.plan
                    && charted.contains(&sheet.id) =>
            {
                let over = tooltips_over(&pair, zone, &dashboard.zones[index + 1..]);
                let (more, colours, line) = chart_checks(
                    &pair,
                    zone,
                    &line_head(dashboard, zone, sheet, plan),
                    &over,
                    draws_text(plan),
                    pair.rows.for_sheet(input, sheet),
                );
                checks.extend(more);
                checks.extend(order_checks(&pair, zone, input, sheet));
                mark_colours = colours;
                tally.line(line);
            }
            Some(sheet) if charted.contains(&sheet.id) => {
                let why = super::no_layout_plan("worksheet", &sheet.name);
                checks.extend(
                    CHART_CHECKS
                        .into_iter()
                        .map(|kind| unmade(kind, None, why.reason, why.message.clone())),
                );
                tally.unscored_sheet(
                    dashboard,
                    zone,
                    sheet,
                    TooltipReason::NoLayoutPlan,
                    &why.message,
                );
            }
            Some(sheet) => {
                if sheet.plan.is_some() {
                    tally.unscored_sheet(
                        dashboard,
                        zone,
                        sheet,
                        TooltipReason::NotDrawn,
                        "the app draws no chart of the grammar",
                    );
                } else {
                    tally.unscored_sheet(
                        dashboard,
                        zone,
                        sheet,
                        TooltipReason::NoLayoutPlan,
                        &super::no_layout_plan("worksheet", &sheet.name).message,
                    );
                }
                let order = pair
                    .tableau
                    .order
                    .is_some()
                    .then_some(EvidenceCheckKind::MemberOrder);
                checks.extend(CHART_CHECKS.into_iter().chain(order).map(|kind| {
                    unmade(
                        kind,
                        None,
                        AppNotEvaluableReason::NotAChart,
                        format!(
                            "the app draws no chart of the grammar for {} (a composite not built \
                         on it, a placeholder or a chart that did not render): its axes, \
                         header order, tooltips and pane colours are not compared",
                            sheet.name
                        ),
                    )
                }));
            }
            None => {}
        }
        if checks.is_empty() {
            continue;
        }
        for c in &checks {
            tally.add(c);
        }
        let outcome = if checks.iter().any(|c| c.outcome == GateOutcome::Fail) {
            GateOutcome::Fail
        } else if checks
            .iter()
            .any(|c| c.outcome == GateOutcome::NotEvaluable)
        {
            GateOutcome::NotEvaluable
        } else {
            GateOutcome::Pass
        };
        checks.retain(|c| c.outcome != GateOutcome::Pass);
        out.zones.push(G4cZone {
            zone: zone.dom_id.clone(),
            zone_id: zone.zone_id,
            worksheet: sheet.map(|s| s.name.clone()),
            outcome,
            checks,
            mark_colours,
            omissions: AppView::in_zone(&pair.app.omissions, &zone.dom_id)
                .into_iter()
                .cloned()
                .collect(),
        });
    }
    (out.outcome, out.not_evaluable) = super::combine(
        out.zones.iter().map(|z| {
            (
                z.outcome,
                z.checks.iter().find_map(|c| c.not_evaluable.as_ref()),
            )
        }),
        "no zone of the dashboard shows anything to compare",
    );
    out
}

// ---- Checks --------------------------------------------------------------------------------------

/// Counts of every check made, by kind.
#[derive(Debug, Default)]
struct Tally {
    checks: BTreeMap<EvidenceCheckKind, (u32, u32, u32)>,
    tooltips: TooltipTotals,
    lines: Vec<TooltipLine>,
}

/// Where a zone's tooltip line belongs, and which of its chart layers the workbook leaves silent.
fn line_head(
    dashboard: &DashboardModule,
    zone: &ZoneModule,
    sheet: &SheetModule,
    plan: &WorksheetPlan,
) -> LineHead {
    let layers = &plan.layers;
    let silent = |tooltip: Option<&TooltipPlan>| {
        tooltip.is_some_and(|t| {
            !t.shown
                || t.template.as_ref().is_some_and(|template| {
                    template.parts.iter().all(
                        |part| matches!(part, TemplatePart::Text { text, .. } if text.trim().is_empty()),
                    )
                })
        })
    };
    let off = !layers.is_empty() && layers.iter().all(|layer| silent(layer.tooltip.as_ref()));
    let silent_layers = sheet
        .chart
        .iter()
        .flat_map(|chart| &chart.layers)
        .enumerate()
        .filter_map(|(index, chart)| {
            let layer = layers.get(usize::try_from(chart.plan_layer).ok()?)?;
            if silent(layer.tooltip.as_ref()) {
                u32::try_from(index).ok()
            } else {
                None
            }
        })
        .collect();
    LineHead {
        dashboard: dashboard.name.clone(),
        zone: zone.dom_id.clone(),
        zone_id: zone.zone_id,
        worksheet: sheet.name.clone(),
        tableau_shows: if off {
            TooltipMode::None
        } else {
            plan.tooltip_mode
        },
        silent_layers,
    }
}

impl Tally {
    fn line(&mut self, line: TooltipLine) {
        self.tooltips.add(&line);
        self.lines.push(line);
    }

    fn unscored_sheet(
        &mut self,
        dashboard: &DashboardModule,
        zone: &ZoneModule,
        sheet: &SheetModule,
        reason: TooltipReason,
        detail: &str,
    ) {
        let head = match &sheet.plan {
            Some(plan) => line_head(dashboard, zone, sheet, plan),
            None => LineHead {
                dashboard: dashboard.name.clone(),
                zone: zone.dom_id.clone(),
                zone_id: zone.zone_id,
                worksheet: sheet.name.clone(),
                tableau_shows: TooltipMode::default(),
                silent_layers: BTreeSet::new(),
            },
        };
        self.line(tooltip::unscored(&head, reason, detail));
    }

    /// A line, not evaluated for `reason`, for every zone of `dashboard` that draws a worksheet.
    fn unscored(
        &mut self,
        input: &AppInput,
        dashboard: &DashboardModule,
        reason: TooltipReason,
        detail: &str,
    ) {
        for zone in &dashboard.zones {
            if let Some(sheet) = zone_sheet(input, zone) {
                self.unscored_sheet(dashboard, zone, sheet, reason, detail);
            }
        }
    }

    fn add(&mut self, check: &EvidenceCheck) {
        let entry = self.checks.entry(check.check).or_default();
        match check.outcome {
            GateOutcome::Pass => entry.0 += 1,
            GateOutcome::Fail => entry.1 += 1,
            GateOutcome::NotEvaluable => entry.2 += 1,
        }
    }

    fn finish(self, summary: &mut EvidenceSummary) -> Vec<TooltipLine> {
        summary.tooltips = Some(self.tooltips);
        summary.checks = self
            .checks
            .into_iter()
            .map(|(check, (pass, fail, not_evaluable))| EvidenceCount {
                check,
                pass,
                fail,
                not_evaluable,
            })
            .collect();
        self.lines
    }
}

/// One dashboard's two sides.
struct DashboardPair<'a> {
    tableau: &'a SheetEvidence,
    /// Tableau's marks screenshot, decoded, for the exact colours of each zone's panes.
    tableau_marks: Option<Image>,
    app: AppView,
    rows: Rows<'a>,
    /// Whether Tableau's capture records maps (its schema is [`axes::MAP_SCHEMA_VERSION`] or
    /// later): in an older one, a zone without a map is a zone whose map is unknown.
    maps_read: bool,
    /// The view Tableau's capture was taken of, for a recapture command.
    view_url: Option<String>,
}

impl DashboardPair<'_> {
    /// Tableau's id of `zone`, or why Tableau's evidence has nothing for it.
    fn zone_id(&self, zone: &ZoneModule) -> Result<i64, String> {
        match zone.zone_id {
            Some(id) if self.tableau.zone(id).is_some() => Ok(id),
            Some(id) => Err(format!("Tableau's evidence has no zone {id}")),
            None => Err("the zone has no Tableau zone id".to_owned()),
        }
    }
}

fn check(kind: EvidenceCheckKind, subject: Option<String>, outcome: Outcome) -> EvidenceCheck {
    let (outcome, not_evaluable, differences) = match outcome {
        Outcome::Pass => (GateOutcome::Pass, None, Vec::new()),
        Outcome::Fail(differences) => (
            GateOutcome::Fail,
            None,
            differences.into_iter().map(difference).collect(),
        ),
        Outcome::NotEvaluable(why) => (
            GateOutcome::NotEvaluable,
            Some(AppNotEvaluable {
                reason: match why.reason {
                    NotEvaluableReason::EvidenceMissing => AppNotEvaluableReason::EvidenceMissing,
                    NotEvaluableReason::EvidenceInsufficient => {
                        AppNotEvaluableReason::EvidenceInsufficient
                    }
                    NotEvaluableReason::Calibrating => AppNotEvaluableReason::Calibrating,
                },
                message: why.message,
            }),
            Vec::new(),
        ),
    };
    EvidenceCheck {
        check: kind,
        subject,
        outcome,
        not_evaluable,
        differences,
    }
}

fn difference(d: Difference) -> EvidenceDifference {
    EvidenceDifference {
        kind: serde_json::to_value(d.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        at: d.at,
        expected: d.expected,
        actual: d.actual,
        direction: Some(d.direction),
    }
}

/// A check that could not be made, with `reason`.
fn unmade(
    kind: EvidenceCheckKind,
    subject: Option<String>,
    reason: AppNotEvaluableReason,
    message: impl Into<String>,
) -> EvidenceCheck {
    let mut out = check(kind, subject, Outcome::Pass);
    out.outcome = GateOutcome::NotEvaluable;
    out.not_evaluable = Some(AppNotEvaluable {
        reason,
        message: message.into(),
    });
    out
}

/// A Tableau section's entries for one zone, or why the section is not there.
fn section<'a, T>(
    name: &str,
    section: Option<&'a Evidence<Vec<T>>>,
    zone_of: impl Fn(&T) -> i64,
    zone: i64,
) -> Result<Vec<&'a T>, String> {
    match section {
        None => Err(format!("Tableau's {name} were not captured")),
        Some(Evidence::Failed(failure)) => Err(format!(
            "Tableau's {name} failed to capture: {}",
            failure.message
        )),
        Some(Evidence::Captured(items)) => {
            Ok(items.iter().filter(|item| zone_of(item) == zone).collect())
        }
    }
}

/// Pairs Tableau's elements of one kind in a zone with the app's, in order, and compares each
/// pair; an element on one side only is missing or extra. Elements hidden on both sides (an
/// untitled worksheet) are not checks.
fn pair<'a, T>(
    kind: EvidenceCheckKind,
    subject: &str,
    tableau: &[&'a T],
    app: &[&'a T],
    shown: impl Fn(&T) -> bool,
    compare: impl Fn(&T, &T) -> Outcome,
    out: &mut Vec<EvidenceCheck>,
) {
    let several = tableau.len().max(app.len()) > 1;
    for index in 0..tableau.len().max(app.len()) {
        let name = if several {
            format!("{subject} {}", index + 1)
        } else {
            subject.to_owned()
        };
        let outcome = match (tableau.get(index), app.get(index)) {
            (Some(want), Some(got)) => compare(want, got),
            (Some(want), None) if shown(want) => Outcome::Fail(vec![missing(&name)]),
            (None, Some(got)) if shown(got) => Outcome::Fail(vec![extra(&name)]),
            _ => continue,
        };
        out.push(check(kind, Some(name), outcome));
    }
}

fn missing(what: &str) -> Difference {
    Difference::new(
        DifferenceKind::Visibility,
        what,
        "shown",
        "(the app draws none)",
    )
    .sides(true, false)
}

fn extra(what: &str) -> Difference {
    Difference::new(
        DifferenceKind::Visibility,
        what,
        "(Tableau shows none)",
        "shown",
    )
    .sides(false, true)
}

/// The checks of one zone that every zone has: its text blocks, legends and controls.
fn zone_checks(pair_: &DashboardPair<'_>, zone: &ZoneModule) -> Vec<EvidenceCheck> {
    let app_has = |kind: EvidenceCheckKind| match kind {
        EvidenceCheckKind::Text => !AppView::in_zone(&pair_.app.texts, &zone.dom_id).is_empty(),
        EvidenceCheckKind::Legend => !AppView::in_zone(&pair_.app.legends, &zone.dom_id).is_empty(),
        EvidenceCheckKind::Control => {
            !AppView::in_zone(&pair_.app.controls, &zone.dom_id).is_empty()
        }
        _ => false,
    };
    let sheet = pair_.tableau;
    let id = match pair_.zone_id(zone) {
        Ok(id) => id,
        Err(message) => {
            // Only what the app draws can be said to be unchecked.
            return [
                EvidenceCheckKind::Text,
                EvidenceCheckKind::Legend,
                EvidenceCheckKind::Control,
            ]
            .into_iter()
            .filter(|k| app_has(*k))
            .map(|k| {
                unmade(
                    k,
                    None,
                    AppNotEvaluableReason::EvidenceMissing,
                    message.clone(),
                )
            })
            .collect();
        }
    };
    let tolerances = tolerances();
    let mut out = Vec::new();

    match section("texts", sheet.texts.as_ref(), |t: &TextBlock| t.zone, id) {
        Err(message) if app_has(EvidenceCheckKind::Text) => out.push(unmade(
            EvidenceCheckKind::Text,
            None,
            AppNotEvaluableReason::EvidenceMissing,
            message,
        )),
        Err(_) => {}
        Ok(blocks) => {
            let app = AppView::in_zone(&pair_.app.texts, &zone.dom_id);
            for (subject, tableau_roles, app_role) in [
                (
                    "text",
                    &[TextRole::Text, TextRole::DashboardTitle][..],
                    TextRole::Text,
                ),
                (
                    "worksheet title",
                    &[TextRole::WorksheetTitle][..],
                    TextRole::WorksheetTitle,
                ),
                (
                    "legend title",
                    &[TextRole::LegendTitle][..],
                    TextRole::LegendTitle,
                ),
            ] {
                let want: Vec<&TextBlock> = blocks
                    .iter()
                    .copied()
                    .filter(|b| tableau_roles.contains(&b.role))
                    .collect();
                let got: Vec<&TextBlock> =
                    app.iter().copied().filter(|b| b.role == app_role).collect();
                pair(
                    EvidenceCheckKind::Text,
                    subject,
                    &want,
                    &got,
                    |b| {
                        b.shown
                            && b.lines
                                .iter()
                                .any(|l| l.runs.iter().any(|r| !r.text.trim().is_empty()))
                    },
                    |want, got| text::compare_text(want, got, &tolerances),
                    &mut out,
                );
            }
        }
    }

    match section("legends", sheet.legends.as_ref(), |l: &Legend| l.zone, id) {
        Err(message) if app_has(EvidenceCheckKind::Legend) => out.push(unmade(
            EvidenceCheckKind::Legend,
            None,
            AppNotEvaluableReason::EvidenceMissing,
            message,
        )),
        Err(_) => {}
        Ok(want) => {
            let got = AppView::in_zone(&pair_.app.legends, &zone.dom_id);
            pair(
                EvidenceCheckKind::Legend,
                "legend",
                &want,
                &got,
                |_| true,
                |want, got| legend::compare_legend(want, got, &tolerances),
                &mut out,
            );
        }
    }

    // Each control Tableau shows is paired with the app's control of the same zone, in order.
    match section(
        "controls",
        sheet.controls.as_ref(),
        |c: &Control| c.zone,
        id,
    ) {
        Err(message) if !AppView::in_zone(&pair_.app.controls, &zone.dom_id).is_empty() => {
            out.push(unmade(
                EvidenceCheckKind::Control,
                None,
                AppNotEvaluableReason::EvidenceMissing,
                message,
            ));
        }
        Err(_) => {}
        Ok(want) => {
            let got = AppView::in_zone(&pair_.app.controls, &zone.dom_id);
            let several = want.len().max(got.len()) > 1;
            for index in 0..want.len().max(got.len()) {
                let subject = if several {
                    format!("control {}", index + 1)
                } else {
                    "control".to_owned()
                };
                let outcome = match (want.get(index), got.get(index)) {
                    (Some(want), Some(got)) => control::compare_control(want, got),
                    (Some(want), None) if want.mode == ControlMode::Unknown => {
                        Outcome::not_evaluable(
                            NotEvaluableReason::EvidenceInsufficient,
                            "the reader did not recognise Tableau's control",
                        )
                    }
                    (Some(want), None) => Outcome::Fail(vec![
                        Difference::new(
                            DifferenceKind::Visibility,
                            subject.clone(),
                            describe_control(want),
                            "(the app draws no control)",
                        )
                        .sides(true, false),
                    ]),
                    (None, Some(_)) => Outcome::Fail(vec![extra(&subject)]),
                    (None, None) => continue,
                };
                out.push(check(EvidenceCheckKind::Control, Some(subject), outcome));
            }
        }
    }
    out
}

/// A control as a failure names it: `a dropdown filter control titled "Region"`.
fn describe_control(control: &Control) -> String {
    format!(
        "a {:?} {} control{}",
        control.mode,
        match control.kind {
            rfm_ir::oracle::ControlKind::Filter => "filter",
            rfm_ir::oracle::ControlKind::Parameter => "parameter",
        },
        control
            .title
            .as_ref()
            .map(|t| format!(" titled {t:?}"))
            .unwrap_or_default()
    )
    .to_lowercase()
}

/// The checks a zone that draws a worksheet makes when the worksheet is a chart.
const CHART_CHECKS: [EvidenceCheckKind; 5] = [
    EvidenceCheckKind::Axes,
    EvidenceCheckKind::Tooltips,
    EvidenceCheckKind::MarkColours,
    EvidenceCheckKind::GuideColours,
    EvidenceCheckKind::MarkGeometry,
];

/// The checks made on a zone's pane colours.
const COLOUR_CHECKS: [EvidenceCheckKind; 3] = [
    EvidenceCheckKind::MarkColours,
    EvidenceCheckKind::GuideColours,
    EvidenceCheckKind::MarkGeometry,
];

/// The tooltips of the zones drawn after `zone` (so over it) that draw a sheet and cover at
/// least half of it, each with its zone's element id: where a viewer's pointer over `zone`
/// reaches one of those, that zone's tooltip shows, in Tableau as in the app.
fn tooltips_over(
    pair_: &DashboardPair<'_>,
    zone: &ZoneModule,
    later: &[ZoneModule],
) -> Vec<(String, AppTooltip)> {
    let area = |r: &rfm_ir::layout::Rect| r.width.max(0) * r.height.max(0);
    let covered = |by: &rfm_ir::layout::Rect| {
        let (a, b) = (&zone.rect, by);
        let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
        let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
        w > 0 && h > 0 && 2 * w * h >= area(a)
    };
    later
        .iter()
        .filter(|z| matches!(z.content, ZoneRender::Sheet { .. }) && covered(&z.rect))
        .flat_map(|z| {
            AppView::in_zone(&pair_.app.tooltips, &z.dom_id)
                .into_iter()
                .flatten()
                .map(|t| (z.dom_id.clone(), t.clone()))
        })
        .collect()
}

/// Whether a worksheet's panes draw text only: every layer is a text mark, or the view has no
/// rows and no columns (one pane) and every layer writes a label. Its pane colours then paint
/// letters, and their strokes are the text's weight ([`colour::compare_text_geometry`]).
fn draws_text(plan: &WorksheetPlan) -> bool {
    let one_pane =
        |shelf: &rfm_ir::visual::ShelfPlan| shelf.headers.is_empty() && shelf.slots.is_empty();
    !plan.layers.is_empty()
        && (plan.layers.iter().all(|l| l.mark == MarkType::Text)
            || (one_pane(&plan.table.rows)
                && one_pane(&plan.table.columns)
                && plan
                    .layers
                    .iter()
                    .all(|l| l.channels.iter().any(|c| c.channel == Channel::Label))))
}

/// The checks of a zone that draws a worksheet's chart: its axes and headers, its tooltips, and
/// its panes' colours (with the histograms they were made on, for a reviewer). `text` says the
/// panes draw text only ([`draws_text`]).
fn chart_checks(
    pair_: &DashboardPair<'_>,
    zone: &ZoneModule,
    head: &LineHead,
    over: &[(String, AppTooltip)],
    text: bool,
    rows: Option<&[Vec<Value>]>,
) -> (Vec<EvidenceCheck>, Option<MarkColourEvidence>, TooltipLine) {
    let sheet = pair_.tableau;
    let id = match pair_.zone_id(zone) {
        Ok(id) => id,
        Err(message) => {
            let checks = CHART_CHECKS
                .into_iter()
                .map(|k| {
                    unmade(
                        k,
                        None,
                        AppNotEvaluableReason::EvidenceMissing,
                        message.clone(),
                    )
                })
                .collect();
            let line = tooltip::unscored(head, TooltipReason::NoEvidence, message.clone());
            return (checks, None, line);
        }
    };
    let tolerances = tolerances();
    let mut out = Vec::new();

    let shows = |a: &VizAxes| {
        a.axes.iter().any(|x| !x.ticks.is_empty())
            || !a.titles.is_empty()
            || a.headers.iter().any(|h| !h.labels.is_empty())
            || a.field_labels.iter().any(|h| !h.labels.is_empty())
    };
    let empty = VizAxes {
        zone: id,
        ..VizAxes::default()
    };
    let app_axes = AppView::in_zone(&pair_.app.axes, &zone.dom_id)
        .first()
        .copied()
        .unwrap_or(&empty);
    out.push(
        match section("axes", sheet.axes.as_ref(), |a: &VizAxes| a.zone, id) {
            Err(message) => unmade(
                EvidenceCheckKind::Axes,
                None,
                AppNotEvaluableReason::EvidenceMissing,
                message,
            ),
            Ok(want) => match want.first().copied() {
                Some(want)
                    if want.image_tiles
                        || shows(want)
                        || want.map.is_some()
                        || app_axes.map.is_some() =>
                {
                    check(
                        EvidenceCheckKind::Axes,
                        None,
                        axes::compare_axes_in(want, app_axes, pair_.maps_read),
                    )
                }
                _ if shows(app_axes) => check(
                    EvidenceCheckKind::Axes,
                    None,
                    Outcome::Fail(vec![extra("axes and headers")]),
                ),
                _ => check(EvidenceCheckKind::Axes, None, Outcome::Pass),
            },
        },
    );

    let app_tooltips: Vec<AppTooltip> = AppView::in_zone(&pair_.app.tooltips, &zone.dom_id)
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let app_marks = pair_
        .app
        .tooltip_marks
        .iter()
        .find(|(z, _)| *z == zone.dom_id)
        .map(|(_, m)| m);
    let window = pair_
        .app
        .windows
        .iter()
        .find_map(|(id, window)| (*id == zone.dom_id).then_some(*window));
    let missing = |message: String| {
        (
            unmade(
                EvidenceCheckKind::Tooltips,
                None,
                AppNotEvaluableReason::EvidenceMissing,
                message.clone(),
            ),
            tooltip::unscored(head, TooltipReason::NoEvidence, message),
        )
    };
    let (tooltip_check, score) = match section(
        "tooltips",
        sheet.tooltips.as_ref(),
        |t: &ZoneTooltips| t.zone,
        id,
    ) {
        Err(message) => missing(message),
        Ok(want) => match want.first() {
            None => missing(format!("Tableau's tooltips have no entry for zone {id}")),
            Some(want) => {
                let (outcome, mut line) = tooltip::score_tooltips_marked(
                    head,
                    want,
                    &app_tooltips,
                    app_marks,
                    over,
                    window,
                    rows,
                    &tolerances,
                );
                if line.app_shows_none {
                    explain_empty(&mut line, &pair_.app.tooltip_empty, &zone.dom_id);
                }
                let mut tooltip_check = check(EvidenceCheckKind::Tooltips, None, outcome);
                if line.reason == Some(TooltipReason::Unpaired)
                    && let Some(why) = &mut tooltip_check.not_evaluable
                {
                    why.reason = AppNotEvaluableReason::Unpaired;
                }
                (tooltip_check, line)
            }
        },
    };
    out.push(tooltip_check);
    if score.unpaired_by.outside_window > 0 {
        out.push(mark_window_check(&score));
    }
    out.extend(map_checks(pair_, zone, id, app_axes, app_marks));
    let (mut colours, evidence) = colour_checks(pair_, zone, id, text);
    if let Some((shapes, icons)) = custom_shapes(sheet, id) {
        if let Some(icons) = icons {
            set_aside_for_icons(&mut colours, &icons);
        }
        out.push(shapes);
    }
    out.extend(colours);
    (out, Some(evidence), score)
}

/// The zone's header order checks, one per discrete header level of each side
/// ([`order::compare_side`]), where Tableau's capture reads its display order; none where the
/// capture predates that section.
fn order_checks(
    pair_: &DashboardPair<'_>,
    zone: &ZoneModule,
    input: &AppInput,
    sheet: &SheetModule,
) -> Vec<EvidenceCheck> {
    let Some(captured) = pair_.tableau.order.as_ref() else {
        return Vec::new();
    };
    let unmade_ = |reason, message: String| {
        vec![unmade(
            EvidenceCheckKind::MemberOrder,
            None,
            reason,
            message,
        )]
    };
    let missing = |message| unmade_(AppNotEvaluableReason::EvidenceMissing, message);
    let id = match pair_.zone_id(zone) {
        Ok(id) => id,
        Err(message) => return missing(message),
    };
    let want = match section("header order", Some(captured), |z: &ZoneOrder| z.zone, id) {
        Err(message) => return missing(message),
        Ok(found) => match found.first().map(|z| &z.order) {
            None => return missing(format!("Tableau's header order has no entry for zone {id}")),
            Some(Evidence::Failed(failure)) => {
                return missing(format!(
                    "Tableau's header order of zone {id} was not read: {}",
                    failure.message
                ));
            }
            Some(Evidence::Captured(order)) => order,
        },
    };
    let Some(app) = AppView::in_zone(&pair_.app.orders, &zone.dom_id)
        .first()
        .copied()
    else {
        return unmade_(
            AppNotEvaluableReason::EvidenceInsufficient,
            "the app's chart reports no header order".to_owned(),
        );
    };
    let names = input
        .queries
        .iter()
        .find(|q| q.name == sheet.query)
        .map(|q| super::FieldNames::new(q, sheet));
    let side = |got: &ProbeOrderSide| order::AppSide {
        levels: got
            .levels
            .iter()
            .map(|l| {
                names
                    .as_ref()
                    .and_then(|n| n.tableau_id(&l.field))
                    .ok_or_else(|| l.field.clone())
            })
            .collect(),
        members: got.members.clone(),
        complete: got.complete,
    };
    [
        ("rows", &want.rows, &app.rows),
        ("columns", &want.columns, &app.columns),
    ]
    .into_iter()
    .flat_map(|(name, want, got)| order::compare_side(name, want, &side(got)))
    .map(|(subject, outcome)| check(EvidenceCheckKind::MemberOrder, Some(subject), outcome))
    .collect()
}

fn mark_window_check(line: &TooltipLine) -> EvidenceCheck {
    EvidenceCheck {
        check: EvidenceCheckKind::MarkWindow,
        subject: None,
        outcome: GateOutcome::Fail,
        not_evaluable: None,
        differences: line
            .unpaired_samples
            .iter()
            .filter(|s| s.reason == TooltipUnpairedReason::OutsideWindow)
            .map(|s| EvidenceDifference {
                kind: "markWindow".to_owned(),
                at: format!("zone {} sample {}", line.zone, s.sample),
                expected: format!("{} in view", s.mark.as_deref().unwrap_or_default()),
                actual: s.detail.clone(),
                direction: Some(DifferenceDirection::MissingFromApp),
            })
            .collect(),
    }
}

/// The zone's custom shape check, where Tableau's capture reads custom shapes: not evaluable
/// where it lists the zone as drawing its marks with images (the app draws none), with the
/// images named for [`set_aside_for_icons`], and where the section failed (whether the zone draws any
/// is unknown); none where the zone draws none, or the capture predates the section.
fn custom_shapes(sheet: &SheetEvidence, id: i64) -> Option<(EvidenceCheck, Option<String>)> {
    sheet.custom_shapes.as_ref()?;
    let found = match section(
        "custom shapes",
        sheet.custom_shapes.as_ref(),
        |s: &ZoneShapes| s.zone,
        id,
    ) {
        Err(message) => {
            let check = unmade(
                EvidenceCheckKind::CustomShapes,
                None,
                AppNotEvaluableReason::EvidenceMissing,
                format!("{message}, so whether the marks are drawn with images is not known"),
            );
            return Some((check, None));
        }
        Ok(found) => found,
    };
    let shapes: Vec<&CustomShape> = found.iter().flat_map(|z| &z.shapes).collect();
    if shapes.is_empty() {
        return None;
    }
    let names: Vec<String> = shapes
        .iter()
        .map(|s| format!("{} {}×{} px", s.key, s.width, s.height))
        .collect();
    let icons = format!(
        "Tableau draws the zone's marks with {} custom shape image{} ({}), which the app does not \
         draw",
        shapes.len(),
        if shapes.len() == 1 { "" } else { "s" },
        names.join(", ")
    );
    let check = unmade(
        EvidenceCheckKind::CustomShapes,
        None,
        AppNotEvaluableReason::CustomShapesNotDrawn,
        icons.clone(),
    );
    Some((check, Some(icons)))
}

/// Sets aside the mark colours and geometry of a zone whose marks Tableau draws with images, as
/// not evaluable: what the marks paint there is the images' pixels, which no mark the app
/// draws can match. A check that was not made keeps its own reason, and guide colours are kept.
fn set_aside_for_icons(colours: &mut [EvidenceCheck], icons: &str) {
    for c in colours {
        let what = match c.check {
            EvidenceCheckKind::MarkColours => "colours",
            EvidenceCheckKind::MarkGeometry => "geometry",
            _ => continue,
        };
        if c.outcome != GateOutcome::NotEvaluable {
            *c = unmade(
                c.check,
                c.subject.clone(),
                AppNotEvaluableReason::CustomShapesNotDrawn,
                format!("{icons}: the marks' {what} are not compared"),
            );
        }
    }
}

/// A drawn map's marks, view and positions, where either side draws a map: Tableau's side is
/// the zone's map record (read with its tooltips). None where neither side draws a map, or where
/// only the app does and Tableau's capture says Tableau draws none (the axes check reports
/// that).
fn map_checks(
    pair_: &DashboardPair<'_>,
    zone: &ZoneModule,
    id: i64,
    app_axes: &VizAxes,
    app_marks: Option<&AppMarks>,
) -> Vec<EvidenceCheck> {
    const KINDS: [EvidenceCheckKind; 3] = [
        EvidenceCheckKind::MapMarks,
        EvidenceCheckKind::MapExtent,
        EvidenceCheckKind::MapPositions,
    ];
    let sheet = pair_.tableau;
    let record = section(
        "tooltips",
        sheet.tooltips.as_ref(),
        |t: &ZoneTooltips| t.zone,
        id,
    )
    .ok()
    .and_then(|t| t.first().and_then(|t| t.map.as_ref()));
    let unmade_all = |message: String| {
        KINDS
            .into_iter()
            .map(|kind| {
                unmade(
                    kind,
                    None,
                    AppNotEvaluableReason::EvidenceMissing,
                    message.clone(),
                )
            })
            .collect()
    };
    match record {
        Some(Evidence::Captured(marks)) => {
            let extent = app_axes.map.as_ref().and_then(|m| m.extent.as_ref());
            let plot = AppView::in_zone(&pair_.app.plots, &zone.dom_id)
                .first()
                .copied();
            vec![
                check(
                    EvidenceCheckKind::MapMarks,
                    None,
                    map::compare_map_marks(marks, app_marks),
                ),
                check(
                    EvidenceCheckKind::MapExtent,
                    None,
                    map::compare_map_extent(marks, extent),
                ),
                check(
                    EvidenceCheckKind::MapPositions,
                    None,
                    map::compare_map_positions(marks, app_marks, extent, plot),
                ),
            ]
        }
        Some(Evidence::Failed(failure)) => unmade_all(format!(
            "Tableau's map marks failed to capture: {}",
            failure.message
        )),
        None => {
            let tableau_map = match section("axes", sheet.axes.as_ref(), |a: &VizAxes| a.zone, id) {
                Ok(axes) if axes.first().is_some_and(|a| a.map.is_some()) => Some(true),
                Ok(_) if pair_.maps_read => Some(false),
                _ => None,
            };
            let unknown = tableau_map.is_none() && app_axes.map.is_some();
            if tableau_map == Some(true) || unknown {
                unmade_all(format!(
                    "Tableau's capture has no record of the map's marks (it was taken before \
                     they were read, or without tooltips), so the map is not judged on its \
                     marks, view or positions: recapture with `rayfin-migrate oracle evidence \
                     {} --tooltips 12 --out <file>` to compare them",
                    pair_.view_url.as_deref().unwrap_or("<view URL>")
                ))
            } else {
                Vec::new()
            }
        }
    }
}

/// Names on a tooltip line where the app shows none why its evidence lists none, for each chart
/// of the zone that says (`appEmpty`, and the detail's end).
fn explain_empty(line: &mut TooltipLine, empty: &[(String, AppTooltipsEmpty)], zone: &str) {
    let reasons: BTreeSet<AppTooltipsEmpty> =
        AppView::in_zone(empty, zone).into_iter().copied().collect();
    if reasons.is_empty() {
        return;
    }
    line.app_empty = reasons.into_iter().collect();
    let names: Vec<String> = line
        .app_empty
        .iter()
        .filter_map(|r| serde_json::to_value(r).ok()?.as_str().map(str::to_owned))
        .collect();
    let said = format!("the app's evidence says why: {}", names.join(", "));
    line.detail = Some(match line.detail.take() {
        Some(detail) => format!("{detail} ({said})"),
        None => said,
    });
}

/// The zone's pane colours on both sides, compared: mark colours, guide colours and the shape
/// of each mark colour (the text's weight where the panes draw text only); with the histograms,
/// for a reviewer.
fn colour_checks(
    pair_: &DashboardPair<'_>,
    zone: &ZoneModule,
    id: i64,
    text: bool,
) -> (Vec<EvidenceCheck>, MarkColourEvidence) {
    let tableau = section(
        "mark colours",
        pair_.tableau.mark_colours.as_ref(),
        |m: &MarkColours| m.zone,
        id,
    )
    .and_then(|found| {
        found
            .first()
            .copied()
            .ok_or_else(|| format!("Tableau's mark colours have no entry for zone {id}"))
    });
    let plot = AppView::in_zone(&pair_.app.plots, &zone.dom_id)
        .first()
        .copied();
    let app = match (&pair_.app.marks, plot) {
        (Some(image), Some(plot)) => Ok(colour::histogram(image, id, plot)),
        (None, _) => Err("the app's mark screenshot was not taken".to_owned()),
        (Some(_), None) => Err("the app reports no plot surface in the zone".to_owned()),
    };
    let tolerances = tolerances();
    let mut painted_colours = Vec::new();
    let checks = match (&tableau, &app) {
        (Err(message), _) => COLOUR_CHECKS
            .map(|k| {
                unmade(
                    k,
                    None,
                    AppNotEvaluableReason::EvidenceMissing,
                    message.clone(),
                )
            })
            .to_vec(),
        (Ok(_), Err(message)) => COLOUR_CHECKS
            .map(|k| unmade(k, None, AppNotEvaluableReason::NoRender, message.clone()))
            .to_vec(),
        (Ok(want), Ok(got)) => {
            // Each side's exact colours, counted over the same panes as its histogram.
            let theirs = pair_
                .tableau_marks
                .as_ref()
                .zip(
                    want.plot
                        .filter(|_| want.source == ColourSource::Screenshot),
                )
                .map(|(image, plot)| colour::Painted::of(image, &plot));
            let ours = pair_
                .app
                .marks
                .as_ref()
                .zip(plot)
                .map(|(image, plot)| colour::Painted::of(image, plot));
            let painted = colour::PaintedSides {
                tableau: theirs.as_ref(),
                app: ours.as_ref(),
            };
            let compared = colour::compare_zone_colours(want, got, painted, &tolerances, text);
            painted_colours = compared.painted;
            let [marks, guides, geometry] = compared.checks;
            vec![
                check(EvidenceCheckKind::MarkColours, None, marks),
                check(EvidenceCheckKind::GuideColours, None, guides),
                check(EvidenceCheckKind::MarkGeometry, None, geometry),
            ]
        }
    };
    let histogram = |m: &MarkColours| ColourHistogram {
        opaque_pixels: m.opaque_pixels,
        colours: m.colours.clone(),
        coverage: m.coverage.clone(),
        marks: m.marks.clone(),
        guides: m.guides.clone(),
    };
    let notes: Vec<String> = [tableau.as_ref().err(), app.as_ref().err()]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let evidence = MarkColourEvidence {
        tableau: tableau.ok().map(histogram),
        app: app.as_ref().ok().map(histogram),
        differences: Vec::new(),
        note: (!notes.is_empty()).then(|| notes.join("; ")),
        painted: painted_colours,
    };
    (checks, evidence)
}

/// One dashboard's screenshots and zones, ready to score: Tableau's screenshot and its path in
/// the capture, the app's, and the zones paired by rectangle. Both rectangles are relative to
/// their own screenshot: Tableau's zones and screenshot share the dashboard's origin (the
/// screenshot is clipped at the union of the zones, which zone positions are relative to), and
/// the app's zone rectangles and screenshot share the dashboard element's.
struct Scored {
    tableau: Image,
    shot: String,
    app: Image,
    pairs: Vec<ZonePair>,
    report: similarity::SimilarityReport,
}

fn scored(
    view: &TableauView,
    tableau: &SheetEvidence,
    dashboard: &DashboardModule,
    render: &DashboardRender,
) -> Option<Scored> {
    let app = Image::decode_png(render.screenshot.as_deref()?).ok()?;
    let shot = tableau.screenshot.as_ref()?.captured()?;
    let bytes = std::fs::read(view.folder()?.join(&shot.file)).ok()?;
    let theirs = Image::decode_png(&bytes).ok()?;
    let pairs = zone_pairs(tableau, dashboard, render);
    // Zones over a basemap are scored on the marks renders, where both sides hide it.
    let tableau_marks = tableau
        .marks_screenshot
        .as_ref()
        .and_then(Evidence::captured)
        .and_then(|shot| std::fs::read(view.folder()?.join(&shot.file)).ok())
        .and_then(|bytes| Image::decode_png(&bytes).ok());
    let app_marks = render
        .marks
        .as_deref()
        .and_then(|bytes| Image::decode_png(bytes).ok());
    let marks = tableau_marks.as_ref().zip(app_marks.as_ref());
    let report = similarity::score_layers(&theirs, &app, marks, &pairs);
    Some(Scored {
        tableau: theirs,
        shot: shot.file.clone(),
        app,
        pairs,
        report,
    })
}

/// The dashboard's zones that are scored, paired by rectangle: the zones with a Tableau zone of
/// a kind that is scored (not a layout container or a blank) and a rendered rectangle.
fn zone_pairs(
    tableau: &SheetEvidence,
    dashboard: &DashboardModule,
    render: &DashboardRender,
) -> Vec<ZonePair> {
    dashboard
        .zones
        .iter()
        .filter_map(|zone| {
            let object = tableau.zone(zone.zone_id?)?;
            let kind = similarity::ZoneKind::of(&object.kind)?;
            let rendered = render.zones.get(&zone.dom_id)?;
            // A server-rendered map's marks render is blank (its marks are in the tiles), so
            // such a zone stays scored on the pages.
            let marks_only = tableau
                .axes
                .as_ref()
                .and_then(Evidence::captured)
                .and_then(|axes| axes.iter().find(|a| a.zone == object.id))
                .is_some_and(|axes| {
                    !axes.image_tiles && axes.map.as_ref().is_some_and(|map| map.basemap)
                });
            Some(ZonePair {
                name: zone.dom_id.clone(),
                tableau: object.rect,
                app: Rect {
                    x: rendered.rect.x,
                    y: rendered.rect.y,
                    width: rendered.rect.width,
                    height: rendered.rect.height,
                },
                kind,
                marks_only,
            })
        })
        .collect()
}

/// The similarity of the app's screenshot of a dashboard to Tableau's, per zone.
fn similarity(
    view: &TableauView,
    tableau: &SheetEvidence,
    dashboard: &DashboardModule,
    render: &DashboardRender,
) -> Option<Similarity> {
    let scored = scored(view, tableau, dashboard, render)?;
    let ids: BTreeMap<&str, i64> = dashboard
        .zones
        .iter()
        .filter_map(|z| Some((z.dom_id.as_str(), z.zone_id?)))
        .collect();
    Some(Similarity {
        whole: scored.report.whole,
        zones: scored
            .report
            .zones
            .into_iter()
            .map(|z| ZoneSimilarity {
                zone_id: ids.get(z.name.as_str()).copied().unwrap_or_default(),
                zone: z.name,
                kind: Some(match z.kind {
                    similarity::ZoneKind::Text => SimilarityZoneKind::Text,
                    similarity::ZoneKind::Viz => SimilarityZoneKind::Viz,
                    similarity::ZoneKind::Control => SimilarityZoneKind::Control,
                    similarity::ZoneKind::Image => SimilarityZoneKind::Image,
                }),
                score: z.score,
                structure: z.structure,
                colour: z.colour,
                look: z.look,
                rank: u32::try_from(z.rank).unwrap_or(u32::MAX),
            })
            .collect(),
        app_screenshot: Some(screenshot_path(&dashboard.dom_id)),
        tableau_screenshot: Some(scored.shot),
        picture: Some(picture_path(&dashboard.dom_id)),
    })
}

/// Where a dashboard's screenshot is written, relative to the run's output folder.
#[must_use]
pub fn screenshot_path(dom_id: &str) -> String {
    format!("screenshots/{dom_id}.png")
}

/// Where a dashboard's reviewer picture is written ([`write_comparisons`]), relative to the
/// run's output folder.
#[must_use]
pub fn picture_path(dom_id: &str) -> String {
    format!("screenshots/{dom_id}.compare.png")
}

/// Writes under `out`, for each dashboard whose similarity G4c scored, the reviewer's picture
/// ([`picture_path`]): Tableau's screenshot, the app's and their difference side by side, the
/// scored zones outlined and numbered worst first (red below 0.7, green above, grey
/// unscored), as [`similarity::picture`] draws it. Run it beside [`write_screenshots`] with
/// the render and the view [`g4c`] was given: the report's `picture` fields name these files.
///
/// # Errors
///
/// When a file cannot be written or a picture cannot be encoded.
pub fn write_comparisons(
    input: &AppInput,
    render: &super::Render,
    view: &TableauView,
    out: &Path,
) -> std::io::Result<()> {
    for dashboard in &input.dashboards {
        let Some(rendered) = render
            .dashboards
            .iter()
            .find(|r| r.dom_id == dashboard.dom_id && r.failure.is_none())
        else {
            continue;
        };
        let Ok(tableau) = view.page(dashboard) else {
            continue;
        };
        let Some(scored) = scored(view, &tableau, dashboard, rendered) else {
            continue;
        };
        let picture =
            similarity::picture(&scored.tableau, &scored.app, &scored.pairs, &scored.report);
        let png = picture.encode_png().map_err(std::io::Error::other)?;
        let path = out.join(picture_path(&dashboard.dom_id));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, png)?;
    }
    Ok(())
}

/// Writes each dashboard's screenshots under `out`: the page as drawn
/// ([`screenshot_path`]) and its marks alone (`.marks.png`, what the mark colours are counted
/// on), for a reviewer to set beside Tableau's; and the app's side of the evidence comparisons
/// (`.evidence.json`: its texts, legends, axes, every tooltip), for the same reviewer.
///
/// # Errors
///
/// When a file cannot be written.
pub fn write_screenshots(render: &super::Render, out: &Path) -> std::io::Result<()> {
    for dashboard in &render.dashboards {
        for (bytes, path) in [
            (&dashboard.screenshot, screenshot_path(&dashboard.dom_id)),
            (
                &dashboard.marks,
                format!("screenshots/{}.marks.png", dashboard.dom_id),
            ),
        ] {
            if let Some(bytes) = bytes {
                let path = out.join(path);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(path, bytes)?;
            }
        }
        if !dashboard.evidence.is_null() {
            let path = out.join(format!("screenshots/{}.evidence.json", dashboard.dom_id));
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let json =
                serde_json::to_vec_pretty(&dashboard.evidence).map_err(std::io::Error::other)?;
            std::fs::write(path, json)?;
        }
    }
    Ok(())
}
