//! Gates G4b (render and layout), G4a (bindings) and G4c (rendered fidelity): the generated app,
//! rendered in fixture mode, compared with what Tableau drew.
//!
//! [`render`] opens every dashboard of the built app in a headless browser and reads what it drew
//! (see [`render`](render::render)). The checks are pure functions of that observation, the
//! assembly input and the oracle capture:
//!
//! - [`g4b`]: every zone is in the page, rendered, without an error, warning or placeholder; its
//!   rectangle is within 2 px of the object Tableau reports for the same zone id (the outer box,
//!   margins included); a legend shows exactly its scale's domain; a text zone shows its text; and
//!   the page logged no error or warning.
//! - [`g4a`]: for each worksheet drawn with the chart grammar, the shelves, the marks cards, their
//!   mark types and the field on each channel, as the rendered chart declares them, equal Tableau's
//!   visual specification; and the rows bound to each layer's marks equal the fixture rows, folded
//!   and repeated as the layer is drawn.
//! - [`g4c`]: what each zone shows against Tableau's rendered view (the oracle's evidence
//!   capture): its text blocks, legends and controls and, where it draws a chart, its axes and
//!   headers and its tooltips.

mod fidelity;
mod live;
mod load;
mod outline;
mod ramp;
mod reference;
mod render;
mod serve;
mod tabs;
mod totals;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::NodeId;
use rfm_ir::app::{
    AppInput, DashboardModule, Fixture, LegendChannel, Paragraph, QueryField, QueryFieldRole,
    QueryFieldType, QueryModule, Run, SheetModule, ZoneModule, ZoneRender,
};
use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, CandidateColumn, CandidateTable, Cell, ColumnMapping,
    ColumnRule, G4aDisagreement, G4aDisagreementKind, G4aLayerData, G4aReport, G4aWorksheet,
    G4bCounts, G4bDashboard, G4bIssue, G4bIssueKind, G4bReport, G4bUnchecked, G4bZone, GateOutcome,
    LibraryLayer, PixelRect, RowWindow, RowWindowBy, SheetLayer,
};
use rfm_ir::oracle::{
    Column, DashboardObject, Encoding, MarksSpecification, NativeValue, OracleCapture,
    SheetCapture, SheetType, SpecField, VisualSpecCapture, VisualSpecification,
};
use rfm_ir::visual::{
    FieldUse, HeaderLevel, LabelPlan, MarkType, ShelfPlan, TemplatePart, TextStyle, WorksheetPlan,
};
use serde_json::Value;

use super::g1::{G1Options, OracleTable, compare_tables};
pub use fidelity::{
    Rows, TableauView, g4c, g4c_rows, picture_path, screenshot_path, write_comparisons,
    write_screenshots,
};
pub use live::{
    CallCost, CallStatus, LIVE_ENDPOINT, LiveCall, LiveEndpoint, LiveError, LiveTable, QueryRunner,
    RunFailure, held_by_g1, live_data, live_data_with_coordinates, reference_undecided,
};
pub use render::{
    DashboardRender, FailedQuery, Render, RenderOptions, RenderTiming, RenderedZone, render,
    render_with,
};
pub(crate) use render::{Tab, dashboard_charts, expected_charts, observe, page_url};
pub(crate) use serve::{Api, Extras, StaticServer};
pub use tabs::tab_zone_ids;

/// The largest difference, in CSS pixels, between an edge Tableau reports and the rendered one.
pub const TOLERANCE_PX: f64 = 2.0;

/// Name prefix of the marks the library draws nested header bands with (HEADER_MARK in the kit).
const HEADER_MARK: &str = "rfm_header_";

/// At most this many missing and extra points are listed per layer.
const LISTED_POINTS: usize = 5;

// ---- G4b -----------------------------------------------------------------------------------------

/// Gate G4b over a rendered app. A dashboard's rectangles are compared with the objects the
/// oracle capture reports; a worksheet tab's with the zones of Tableau's rendered view of the
/// worksheet (`view`), which the oracle capture does not hold.
#[must_use]
pub fn g4b(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    view: &TableauView,
    render: &Render,
) -> G4bReport {
    let app = input.app.package.clone();
    let failed = |why| G4bReport {
        app: app.clone(),
        outcome: GateOutcome::NotEvaluable,
        not_evaluable: Some(why),
        dashboards: Vec::new(),
    };
    if let Err(error) = input.check_pages() {
        return failed(no_render(&error.to_string()));
    }
    if let Some(failure) = &render.failure {
        return failed(no_render(failure));
    }
    let dashboards = input
        .dashboards
        .iter()
        .map(|dashboard| {
            let rendered = render
                .dashboards
                .iter()
                .find(|r| r.dom_id == dashboard.dom_id);
            let is_tab = tabs::is_tab(dashboard)?;
            let tab = is_tab.then(|| {
                view.page(dashboard)
                    .map(|evidence| tabs::objects(&evidence))
                    .ok()
            });
            let objects = match &tab {
                Some(objects) => objects.as_deref(),
                None => capture.and_then(|c| dashboard_objects(c, &dashboard.name)),
            };
            Ok(g4b_dashboard(
                input,
                capture,
                &render.sheets,
                dashboard,
                rendered,
                objects,
                is_tab,
            ))
        })
        .collect::<Result<Vec<_>, rfm_ir::app::PageShapeError>>();
    let dashboards = match dashboards {
        Ok(dashboards) => dashboards,
        Err(error) => return failed(no_render(&error.to_string())),
    };
    let (outcome, not_evaluable) = combine(
        dashboards
            .iter()
            .map(|d| (d.outcome, d.not_evaluable.as_ref())),
        "the app has no dashboard",
    );
    G4bReport {
        app,
        outcome,
        not_evaluable,
        dashboards,
    }
}

fn g4b_dashboard(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    sheets: &[SheetLayer],
    dashboard: &DashboardModule,
    rendered: Option<&DashboardRender>,
    objects: Option<&[DashboardObject]>,
    is_tab: bool,
) -> G4bDashboard {
    let mut out = G4bDashboard {
        dashboard: dashboard.name.clone(),
        outcome: GateOutcome::NotEvaluable,
        not_evaluable: None,
        counts: G4bCounts::default(),
        threw: rendered.and_then(|r| r.threw.clone()),
        console: Vec::new(),
        zones: Vec::new(),
    };
    let Some(rendered) = rendered.filter(|r| r.failure.is_none()) else {
        let message = rendered
            .and_then(|r| r.failure.clone())
            .unwrap_or_else(|| "the dashboard was not opened".to_owned());
        out.not_evaluable = Some(no_render(&message));
        return out;
    };
    out.console.clone_from(&rendered.console);
    if !rendered.settled {
        out.not_evaluable = Some(not_settled(rendered));
        return out;
    }
    if dashboard.plan.is_none() {
        out.not_evaluable = Some(if capture.is_none() {
            AppNotEvaluable {
                reason: AppNotEvaluableReason::NoReference,
                message: "no data capture was given".to_owned(),
            }
        } else {
            no_layout_plan("page", &dashboard.name)
        });
        return out;
    }
    let by_id: BTreeMap<i64, &DashboardObject> = objects
        .unwrap_or_default()
        .iter()
        .map(|object| (object.id, object))
        .collect();
    let mut matched = BTreeSet::new();
    for zone in &dashboard.zones {
        let object = zone.zone_id.and_then(|id| by_id.get(&id)).copied();
        if let Some(object) = object {
            matched.insert(object.id);
        }
        if let Some(toggle) = hidden_by(dashboard, zone) {
            out.counts.hidden += 1;
            let issues = check_hidden(zone, toggle, rendered, object);
            if !issues.is_empty() {
                out.zones.push(G4bZone {
                    zone: zone.dom_id.clone(),
                    zone_id: zone.zone_id,
                    kind: zone_kind(&zone.content).to_owned(),
                    worksheet: zone_worksheet(input, zone, object),
                    expected: None,
                    rendered: rendered.zones.get(&zone.dom_id).map(|z| z.rect),
                    issues,
                    unchecked: Vec::new(),
                });
            }
            continue;
        }
        out.counts.drawn += 1;
        if object.is_some() {
            out.counts.compared += 1;
        } else if objects.is_some() {
            out.counts.unreported += 1;
        }
        let result = check_zone(input, capture, sheets, dashboard, zone, rendered, object);
        if result.issues.is_empty() && result.unchecked.is_empty() {
            out.counts.passing += 1;
        } else {
            if result.issues.is_empty() {
                out.counts.unchecked += 1;
            }
            out.zones.push(result);
        }
    }
    for object in objects.unwrap_or_default() {
        if matched.contains(&object.id) {
            continue;
        }
        if !object.visible || is_layout_object(&object.object_type) {
            out.counts.undrawn_objects += 1;
            continue;
        }
        out.zones.push(G4bZone {
            zone: String::new(),
            zone_id: Some(object.id),
            kind: object.object_type.clone(),
            worksheet: object.worksheet.clone(),
            expected: Some(object_rect(object)),
            rendered: None,
            issues: vec![G4bIssue::new(
                G4bIssueKind::Missing,
                format!(
                    "Tableau shows a {} object {:?} (zone id {}) that the app does not draw",
                    object.object_type, object.name, object.id
                ),
            )],
            unchecked: Vec::new(),
        });
    }
    let failed = out.threw.is_some()
        || out.zones.iter().any(|z| !z.issues.is_empty())
        || !out.console.is_empty();
    let mut reasons = out
        .zones
        .iter()
        .filter_map(|zone| zone.unchecked.first().map(|why| (zone, why)));
    let unchecked = reasons.next().map(|first| {
        let (zone, why) = if first.1.reason == AppNotEvaluableReason::NoLayoutPlan {
            reasons
                .find(|(_, why)| why.reason != AppNotEvaluableReason::NoLayoutPlan)
                .unwrap_or(first)
        } else {
            first
        };
        AppNotEvaluable {
            reason: why.reason,
            message: format!("zone {}: {}", zone.zone, why.message),
        }
    });
    out.outcome = if failed {
        GateOutcome::Fail
    } else if objects.is_none() {
        out.not_evaluable = Some(AppNotEvaluable {
            reason: AppNotEvaluableReason::NoReference,
            message: if is_tab {
                "the evidence capture does not show the worksheet, so its tab's rectangles \
                 cannot be compared"
            } else {
                "the capture does not show the dashboard, so its rectangles cannot be compared"
            }
            .to_owned(),
        });
        GateOutcome::NotEvaluable
    } else if let Some(unchecked) = unchecked {
        out.not_evaluable = Some(unchecked);
        GateOutcome::NotEvaluable
    } else {
        GateOutcome::Pass
    };
    out
}

/// The show/hide state that keeps `zone` hidden when the dashboard opens, if any.
pub(crate) fn hidden_by<'a>(dashboard: &'a DashboardModule, zone: &ZoneModule) -> Option<&'a str> {
    let name = zone.shown_by.as_deref()?;
    dashboard
        .toggles
        .iter()
        .find(|t| t.name == name && !t.initially_shown)
        .map(|t| t.name.as_str())
}

/// Whether the pictures of the opening page leave `zone` out: a parameter's value hides it, or it
/// draws a sheet that opens closed.
fn swapped_out(dashboard: &DashboardModule, zone: &ZoneModule) -> bool {
    hidden_by(dashboard, zone).is_some_and(|name| {
        let mut states = dashboard.toggles.iter();
        matches!(zone.content, ZoneRender::Sheet { .. })
            || states.any(|t| t.name == name && t.follows.is_some())
    })
}

/// Whether every zone that shows `sheet` is hidden when its dashboard opens.
fn opens_closed(input: &AppInput, sheet: &SheetModule) -> bool {
    let of = |z: &&ZoneModule| matches!(&z.content, ZoneRender::Sheet { sheet: id, .. } if *id == sheet.id);
    let mut hidden = input
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter().filter(of).map(|z| hidden_by(d, z).is_some()))
        .peekable();
    hidden.peek().is_some() && hidden.all(|h| h)
}

/// A zone hidden when the dashboard opens: not in the page, and hidden in Tableau's view too.
fn check_hidden(
    zone: &ZoneModule,
    toggle: &str,
    rendered: &DashboardRender,
    object: Option<&DashboardObject>,
) -> Vec<G4bIssue> {
    let mut issues = Vec::new();
    if rendered.zones.contains_key(&zone.dom_id) {
        issues.push(G4bIssue::new(
            G4bIssueKind::Visibility,
            format!(
                "the zone is drawn when the dashboard opens, but its show/hide state `{toggle}` \
                 starts off"
            ),
        ));
    }
    if let Some(object) = object.filter(|o| o.visible) {
        issues.push(G4bIssue::new(
            G4bIssueKind::Visibility,
            format!(
                "Tableau shows the {} object {:?} when the dashboard opens; the app hides it \
                 until `{toggle}` is on",
                object.object_type, object.name
            ),
        ));
    }
    issues
}

/// The worksheet a zone shows: as Tableau reports the zone's object, else as the app names the
/// sheet it draws there.
fn zone_worksheet(
    input: &AppInput,
    zone: &ZoneModule,
    object: Option<&DashboardObject>,
) -> Option<String> {
    object
        .and_then(|object| object.worksheet.clone())
        .or_else(|| match &zone.content {
            ZoneRender::Sheet { sheet, .. } => input
                .sheets
                .iter()
                .find(|module| &module.id == sheet)
                .map(|module| module.name.clone()),
            _ => None,
        })
}

/// Objects Tableau reports that lay others out and draw nothing of their own.
fn is_layout_object(object_type: &str) -> bool {
    object_type.starts_with("layout") || object_type == "blank"
}

fn check_zone(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    sheets: &[SheetLayer],
    dashboard: &DashboardModule,
    zone: &ZoneModule,
    rendered: &DashboardRender,
    object: Option<&DashboardObject>,
) -> G4bZone {
    let element = rendered.zones.get(&zone.dom_id);
    let mut issues = Vec::new();
    let mut unchecked = Vec::new();
    let worksheet = zone_worksheet(input, zone, object);
    if let Some(element) = element {
        if let Some((construct, label)) = zone.content.unfinished() {
            issues.push(G4bIssue {
                kind: G4bIssueKind::Placeholder,
                message: format!("placeholder for {label} (blocked by {construct:?})"),
                blocked_by: vec![construct],
            });
        } else if element.placeholder {
            issues.push(G4bIssue::new(
                G4bIssueKind::Placeholder,
                "the zone shows an unsupported-content placeholder".to_owned(),
            ));
        }
    }
    let mut issue = |kind, message: String| issues.push(G4bIssue::new(kind, message));
    let expected = object.map(object_rect);
    let Some(element) = element else {
        issue(
            G4bIssueKind::Missing,
            format!("no element [data-rfm-zone={:?}] in the page", zone.dom_id),
        );
        return G4bZone {
            zone: zone.dom_id.clone(),
            zone_id: zone.zone_id,
            kind: zone_kind(&zone.content).to_owned(),
            worksheet,
            expected,
            rendered: None,
            issues,
            unchecked,
        };
    };
    match &zone.content {
        ZoneRender::Sheet { sheet, .. } => {
            if let Err(why) = check_sheet(input, capture, sheets, sheet, zone, rendered, &mut issue)
            {
                unchecked.push(why);
            }
        }
        ZoneRender::Legend { scale, .. } => {
            if let Err(why) = check_legend(input, scale, zone, rendered, &mut issue) {
                unchecked.push(why);
            }
        }
        ZoneRender::FieldLegend {
            channel,
            sheet,
            field,
            ..
        } => {
            if let Err(why) =
                check_field_legend(input, *channel, sheet, field, zone, rendered, &mut issue)
            {
                unchecked.push(why);
            }
        }
        ZoneRender::Text { paragraphs, .. } => {
            let shown = squash(&element.text);
            for paragraph in paragraphs {
                // A parameter's value is drawn as the library labels it (its alias or format),
                // which the plan does not hold: the text around it is expected, in order, with at
                // least one character drawn where each value stands.
                let mut from = 0;
                let pieces = paragraph
                    .runs
                    .split(|r| r.input.is_some())
                    .map(|runs| squash(&runs.iter().map(|r| r.text.as_str()).collect::<String>()));
                for (i, piece) in pieces.enumerate() {
                    if i > 0 {
                        match shown[from..].chars().next() {
                            Some(value) => from += value.len_utf8(),
                            None => from = usize::MAX,
                        }
                    }
                    match shown.get(from..).and_then(|rest| rest.find(&piece)) {
                        Some(at) => from += at + piece.len(),
                        None => {
                            let text: String =
                                paragraph.runs.iter().map(|r| r.text.as_str()).collect();
                            issue(
                                G4bIssueKind::Text,
                                format!("the zone does not show {:?}", text.trim()),
                            );
                            break;
                        }
                    }
                }
            }
        }
        ZoneRender::NavigationButton { dashboard: to, .. } => {
            let target = input.dashboards.iter().find(|d| &d.id == to);
            check_button(rendered, zone, &mut issue, |content| {
                let expected = target.map(|d| d.dom_id.as_str());
                match (content["action"].as_str(), content["target"].as_str()) {
                    (Some("navigate"), drawn) if drawn == expected => None,
                    (Some("navigate"), drawn) => Some(format!(
                        "the button goes to {}; the workbook's goes to dashboard {:?} ({})",
                        drawn.map_or_else(|| "no dashboard".to_owned(), |d| format!("#{d}")),
                        target.map_or_else(|| to.as_str(), |d| d.name.as_str()),
                        expected.map_or_else(|| "not in the app".to_owned(), |d| format!("#{d}")),
                    )),
                    (action, _) => Some(format!(
                        "the button's action is {action:?}, not a navigation"
                    )),
                }
            });
        }
        ZoneRender::ShowHideButton { toggle, .. } => {
            let opens = dashboard
                .toggles
                .iter()
                .find(|t| &t.name == toggle)
                .map(|t| t.initially_shown);
            check_button(rendered, zone, &mut issue, |content| {
                match (content["action"].as_str(), content["shown"].as_bool()) {
                    (Some("toggle"), shown) if shown == opens => None,
                    (Some("toggle"), shown) => Some(format!(
                        "the button opens with its zones {}; in the workbook they open {}",
                        shown_word(shown),
                        shown_word(opens)
                    )),
                    (action, _) => Some(format!(
                        "the button's action is {action:?}, not a show/hide"
                    )),
                }
            });
        }
        ZoneRender::ParameterControl {
            input: key,
            title: authored,
            untitled,
            ..
        } => {
            check_control(rendered, zone, &mut issue, |content| {
                let caption =
                    input
                        .inputs
                        .iter()
                        .find(|i| &i.key == key)
                        .and_then(|i| match &i.input {
                            rfm_ir::plan::PlanInput::Parameter { caption, .. } => Some(caption),
                            _ => None,
                        });
                let expected = if *untitled {
                    Some("")
                } else {
                    authored.as_deref().or(caption.map(String::as_str))
                };
                match (content["kind"].as_str(), content["title"].as_str()) {
                    (Some("parameter"), title) if title == expected => None,
                    (Some("parameter"), title) => Some(format!(
                        "the control's title is {title:?}; the zone's is {expected:?} (the parameter's caption is {caption:?})"
                    )),
                    (kind, _) => Some(format!(
                        "the control is a {kind:?} control, not a parameter's"
                    )),
                }
            });
        }
        ZoneRender::FilterControl { .. } => {
            check_control(rendered, zone, &mut issue, |content| {
                (content["kind"] != "filter").then(|| "the control is not a filter's".to_owned())
            });
        }
        ZoneRender::Frame | ZoneRender::Image { .. } | ZoneRender::Placeholder { .. } => {}
    }
    if let Some(expected) = expected {
        let r = element.rect;
        let edges = [
            ("left", r.x - expected.x),
            ("top", r.y - expected.y),
            ("right", (r.x + r.width) - (expected.x + expected.width)),
            ("bottom", (r.y + r.height) - (expected.y + expected.height)),
        ];
        if edges.iter().any(|(_, d)| d.abs() > TOLERANCE_PX + 1e-6) {
            let detail: Vec<String> = edges
                .iter()
                .filter(|(_, d)| d.abs() > TOLERANCE_PX + 1e-6)
                .map(|(edge, d)| format!("{edge} {d:+.1} px"))
                .collect();
            issue(
                G4bIssueKind::Rectangle,
                format!(
                    "rendered {} but Tableau reports {}: {}",
                    show_rect(&r),
                    show_rect(&expected),
                    detail.join(", ")
                ),
            );
        }
    }
    G4bZone {
        zone: zone.dom_id.clone(),
        zone_id: zone.zone_id,
        kind: zone_kind(&zone.content).to_owned(),
        worksheet,
        expected,
        rendered: Some(element.rect),
        issues,
        unchecked,
    }
}

/// Checks that a sheet's chart or component rendered cleanly, and a chart's header levels.
///
/// # Errors
///
/// The check that could not be made (see [`check_headers`]).
fn check_sheet(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    sheets: &[SheetLayer],
    sheet: &NodeId,
    zone: &ZoneModule,
    rendered: &DashboardRender,
    issue: &mut impl FnMut(G4bIssueKind, String),
) -> Result<(), G4bUnchecked> {
    let Some(module) = input.sheets.iter().find(|s| &s.id == sheet) else {
        return Ok(());
    };
    // On live data the app sends nothing for a query not written yet, and the sheet says so.
    if rendered.live && !planned(input, &module.query) {
        return Err(G4bUnchecked {
            check: G4bIssueKind::NotRendered,
            reason: AppNotEvaluableReason::NotPlanned,
            message: format!(
                "query {} has no DAX yet: on live data the app sends nothing for sheet {:?}",
                module.query, module.name
            ),
        });
    }
    let failed: Vec<_> = rendered
        .failed
        .iter()
        .filter(|f| f.name == module.query)
        .collect();
    // On live data a query that failed is the model's or the service's answer, not the app's
    // drawing: the live-data check reports it, and the zone is read again.
    if rendered.live
        && let Some(query) = failed.iter().find(|f| !f.refused)
    {
        return Err(G4bUnchecked {
            check: G4bIssueKind::QueryFailed,
            reason: AppNotEvaluableReason::QueryFailed,
            message: format!(
                "query {} failed on live data: {}",
                query.name, query.message
            ),
        });
    }
    for query in &failed {
        issue(
            G4bIssueKind::QueryFailed,
            format!(
                "query {} {}: {}",
                query.name,
                if query.refused {
                    "was refused by its guard"
                } else {
                    "failed"
                },
                query.message
            ),
        );
    }
    let charts = rendered.snapshot["charts"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    if let Some(chart) = charts.iter().find(|c| c["id"] == module.dom_id.as_str()) {
        match chart["status"].as_str() {
            Some("rendered") => {}
            // The chart showing its query's error is that error, already named.
            Some("error")
                if failed
                    .iter()
                    .any(|f| chart["error"].as_str() == Some(f.message.as_str())) => {}
            Some("error") => issue(
                G4bIssueKind::RenderError,
                format!(
                    "chart {}: {}",
                    module.dom_id,
                    chart["error"].as_str().unwrap_or("error")
                ),
            ),
            other => issue(
                G4bIssueKind::NotRendered,
                format!(
                    "chart {} is {} after the page settled",
                    module.dom_id,
                    other.unwrap_or("unknown")
                ),
            ),
        }
        for warning in chart["warnings"].as_array().into_iter().flatten() {
            issue(
                G4bIssueKind::RenderWarning,
                format!(
                    "chart {}: {}",
                    module.dom_id,
                    warning.as_str().unwrap_or_default()
                ),
            );
        }
        if chart["status"] == "rendered" && chart["grammar"].is_object() {
            let untitled = matches!(zone.content, ZoneRender::Sheet { untitled: true, .. });
            check_title(module, untitled, chart, issue);
            return check_headers(input, capture, module, chart, issue);
        }
        return Ok(());
    }
    let components = rendered.snapshot["components"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let drawn = components
        .iter()
        .any(|c| c["zone"] == zone.dom_id.as_str() || c["id"] == module.dom_id.as_str());
    let layer = sheets
        .iter()
        .find(|s| s.sheet == module.name)
        .map(|s| s.layer);
    if !drawn && failed.is_empty() && layer != Some(LibraryLayer::Placeholder) {
        issue(
            G4bIssueKind::NotRendered,
            format!(
                "the probe reports nothing for sheet {:?} ({})",
                module.name, module.dom_id
            ),
        );
    }
    Ok(())
}

/// Compares the title a chart draws with the zone's: whether there is one (none in a zone that
/// hides the title the sheet draws elsewhere), its text, and the style of each character, wherever
/// the runs are split; a size or colour a run leaves unset is the library's text base on both
/// sides. A paragraph's alignment is not compared: the probe does not report it.
fn check_title(
    module: &SheetModule,
    untitled: bool,
    chart: &Value,
    issue: &mut impl FnMut(G4bIssueKind, String),
) {
    let expected = module
        .chart
        .as_ref()
        .and_then(|c| c.title.as_deref())
        .filter(|_| !untitled);
    let drawn = chart["title"].as_object();
    let text_of = |paragraphs: &[Paragraph]| {
        paragraphs
            .iter()
            .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (expected, drawn) = match (expected, drawn) {
        (None, None) => return,
        (Some(expected), None) => {
            issue(
                G4bIssueKind::Title,
                format!(
                    "chart {} draws no title; the zone shows {:?}",
                    module.dom_id,
                    text_of(expected)
                ),
            );
            return;
        }
        (None, Some(drawn)) => {
            issue(
                G4bIssueKind::Title,
                format!(
                    "chart {} draws the title {}; the zone shows none",
                    module.dom_id, drawn["text"]
                ),
            );
            return;
        }
        (Some(expected), Some(drawn)) => (expected, drawn),
    };
    let substituted;
    let expected = if expected
        .iter()
        .flat_map(|p| &p.runs)
        .any(|r| r.field.is_some())
    {
        match with_field_values(expected, drawn["text"].as_str().unwrap_or_default()) {
            Some(paragraphs) => {
                substituted = paragraphs;
                &substituted[..]
            }
            None => {
                issue(
                    G4bIssueKind::Title,
                    format!(
                        "chart {} draws the title {}; the zone shows {:?}, with a field's value \
                         in place of each reference",
                        module.dom_id,
                        drawn["text"],
                        text_of(expected)
                    ),
                );
                return;
            }
        }
    } else {
        expected
    };
    let text = text_of(expected);
    if drawn["text"].as_str() != Some(text.as_str()) {
        issue(
            G4bIssueKind::Title,
            format!(
                "chart {} draws the title {}; the zone shows {text:?}",
                module.dom_id, drawn["text"]
            ),
        );
        return;
    }
    let runs = drawn["runs"].as_array().map_or(&[][..], Vec::as_slice);
    let expected: Vec<(char, TitleStyle)> = expected
        .iter()
        .flat_map(|p| &p.runs)
        .flat_map(|r| {
            let style = TitleStyle::planned(r);
            r.text.chars().map(move |c| (c, style.clone()))
        })
        .collect();
    let drawn: Vec<(char, TitleStyle)> = runs
        .iter()
        .flat_map(|r| {
            let style = TitleStyle::drawn(r);
            r["text"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .map(move |c| (c, style.clone()))
        })
        .collect();
    let text = |chars: &[(char, TitleStyle)]| chars.iter().map(|(c, _)| *c).collect::<String>();
    if text(&expected) != text(&drawn) {
        issue(
            G4bIssueKind::Title,
            format!(
                "chart {} draws the runs of its title as {:?}; the zone's are {:?}",
                module.dom_id,
                text(&drawn),
                text(&expected)
            ),
        );
        return;
    }
    let mut i = 0;
    while i < expected.len() {
        let (want, got) = (&expected[i].1, &drawn[i].1);
        let mut end = i + 1;
        while end < expected.len() && expected[end].1 == *want && drawn[end].1 == *got {
            end += 1;
        }
        let differs = want.differences(got);
        if !differs.is_empty() {
            issue(
                G4bIssueKind::Title,
                format!(
                    "chart {} draws {:?} of its title with {}",
                    module.dom_id,
                    text(&expected[i..end]),
                    differs.join(", ")
                ),
            );
        }
        i = end;
    }
}

/// A title's paragraphs with each run that shows a field's value (`Run::field`) given the text the
/// chart drew in its place, read from the drawn title around the literal runs; `None` when the
/// literal text does not appear as written. Of two adjacent references the last takes the text.
fn with_field_values(paragraphs: &[Paragraph], drawn: &str) -> Option<Vec<Paragraph>> {
    /// The title as literal text (a run or a paragraph break) and the runs of fields between.
    enum Piece<'a> {
        Text(&'a str),
        Field { paragraph: usize, run: usize },
    }
    let mut pieces = Vec::new();
    for (p, paragraph) in paragraphs.iter().enumerate() {
        if p > 0 {
            pieces.push(Piece::Text("\n"));
        }
        for (r, run) in paragraph.runs.iter().enumerate() {
            pieces.push(match run.field {
                None => Piece::Text(&run.text),
                Some(_) => Piece::Field {
                    paragraph: p,
                    run: r,
                },
            });
        }
    }
    let mut out = paragraphs.to_vec();
    let mut rest = drawn;
    for (i, piece) in pieces.iter().enumerate() {
        let (paragraph, run) = match *piece {
            Piece::Text(text) => {
                rest = rest.strip_prefix(text)?;
                continue;
            }
            Piece::Field { paragraph, run } => (paragraph, run),
        };
        let following = &pieces[i + 1..];
        let after: String = following
            .iter()
            .map_while(|p| match p {
                Piece::Text(t) => Some(*t),
                Piece::Field { .. } => None,
            })
            .collect();
        let value = if after.is_empty() && following.is_empty() {
            rest
        } else if after.is_empty() {
            ""
        } else {
            &rest[..rest.find(after.as_str())?]
        };
        out[paragraph].runs[run].text = value.to_owned();
        rest = &rest[value.len()..];
    }
    rest.is_empty().then_some(out)
}

/// The library's style for a worksheet title where a run sets none (`TEXT_DEFAULTS.worksheetTitle`
/// in the kit's `text.tsx`, Tableau's default): Tableau Book, 15 pt, `#333333`.
const TITLE_BASE_FONT: &str = "tableau book";
const TITLE_BASE_SIZE: f64 = 15.0;
const TITLE_BASE_COLOR: &str = "#333333";

/// The style a title's text is drawn in, with what a run leaves unset taken from the base.
#[derive(Clone, PartialEq)]
struct TitleStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    font: String,
    size: f64,
    color: String,
}

impl TitleStyle {
    fn planned(run: &Run) -> Self {
        Self {
            bold: run.bold,
            italic: run.italic,
            underline: run.underline,
            font: run
                .font_family
                .as_deref()
                .unwrap_or(TITLE_BASE_FONT)
                .to_ascii_lowercase(),
            size: run.font_size.unwrap_or(TITLE_BASE_SIZE),
            color: run
                .color
                .as_deref()
                .unwrap_or(TITLE_BASE_COLOR)
                .to_ascii_lowercase(),
        }
    }

    fn drawn(run: &Value) -> Self {
        Self {
            bold: run["bold"].as_bool().unwrap_or_default(),
            italic: run["italic"].as_bool().unwrap_or_default(),
            underline: run["underline"].as_bool().unwrap_or_default(),
            font: run["fontFamily"]
                .as_str()
                .unwrap_or(TITLE_BASE_FONT)
                .to_ascii_lowercase(),
            size: run["fontSize"].as_f64().unwrap_or(TITLE_BASE_SIZE),
            color: run["color"]
                .as_str()
                .unwrap_or(TITLE_BASE_COLOR)
                .to_ascii_lowercase(),
        }
    }

    /// What `got` draws differently from `self`, as `<property> <drawn>, not <planned>`.
    fn differences(&self, got: &Self) -> Vec<String> {
        let mut out = Vec::new();
        for (what, want, drawn) in [
            ("bold", self.bold, got.bold),
            ("italic", self.italic, got.italic),
            ("underline", self.underline, got.underline),
        ] {
            if want != drawn {
                out.push(format!("{what} {drawn}, not {want}"));
            }
        }
        if self.font != got.font {
            out.push(format!("font {:?}, not {:?}", got.font, self.font));
        }
        if (self.size - got.size).abs() > 1e-6 {
            out.push(format!("size {}, not {}", got.size, self.size));
        }
        if self.color != got.color {
            out.push(format!("color {}, not {}", got.color, self.color));
        }
        out
    }
}

/// Compares a chart's header levels, as the probe reports them, with the visual plan's, per
/// shelf: the fields outer to inner and their visibility; with nested levels, a band drawn for
/// each visible level and none for a hidden one, with one label per member; the members of each
/// level tiling the facet cells, each outer member spanning whole inner members; and the cells
/// being exactly the combinations of the levels' members in Tableau's rows. On a shelf without a
/// continuous field the innermost header is the band axis, checked by [`check_band_axis`], unless
/// the chart drew it as the facet's innermost level ([`drawn_levels`]).
///
/// # Errors
///
/// The check that could not be made: the cells, when Tableau's rows are not known.
fn check_headers(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    module: &SheetModule,
    chart: &Value,
    issue: &mut impl FnMut(G4bIssueKind, String),
) -> Result<(), G4bUnchecked> {
    let unchecked = |reason, message: String| G4bUnchecked {
        check: G4bIssueKind::Headers,
        reason,
        message,
    };
    let Some(query) = input.queries.iter().find(|q| q.name == module.query) else {
        return Err(unchecked(
            AppNotEvaluableReason::NoReference,
            format!("the assembly input has no query {}", module.query),
        ));
    };
    let headers = &chart["grammar"]["headers"];
    if !headers.is_object() {
        issue(
            G4bIssueKind::Headers,
            format!(
                "chart {}: the probe reports no header levels (it reports them from version 3)",
                module.dom_id
            ),
        );
        return Ok(());
    }
    let Some(plan) = &module.plan else {
        let why = no_layout_plan("worksheet", &module.name);
        return Err(unchecked(why.reason, why.message));
    };
    let table = &plan.table;
    let levels =
        |shelf: &str, plan| drawn_levels(plan, headers[shelf].as_array().map_or(0, Vec::len));
    let nested =
        levels("rows", &table.rows).0.len() > 1 || levels("columns", &table.columns).0.len() > 1;
    let bands: BTreeMap<&str, usize> = chart["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|layer| {
            let name = layer["name"].as_str()?;
            Some((
                name,
                layer["items"]
                    .as_array()
                    .map_or(0, |items| seen_items(items).count()),
            ))
        })
        .collect();
    let mut not_compared = None;
    // Measure Names is drawn by its members' names, under the library's name for it.
    let mv = module
        .chart
        .as_ref()
        .and_then(|c| c.measure_values.as_ref());
    let titles = mv.map(|_| member_titles(capture, &module.name));
    let key = |h: &HeaderLevel| -> (Option<&QueryField>, String) {
        let field = query.fields.iter().find(|f| f.instance == h.field.instance);
        let name = match field {
            Some(f) if mv.is_some_and(|mv| mv.names == f.key) => MEASURE_NAMES.to_owned(),
            Some(f) => f.key.clone(),
            None => format!("{}?", h.field.instance),
        };
        (field, name)
    };
    for (shelf, plan) in [("rows", &table.rows), ("columns", &table.columns)] {
        let at = format!("{shelf} of chart {}", module.dom_id);
        let (facet, band_axis) = levels(shelf, plan);
        if let Some(level) = band_axis {
            check_band_axis(chart, shelf, &key(level).1, level.visible, &at, issue);
        }
        let (fields, expected): (Vec<Option<&QueryField>>, Vec<String>) =
            facet.iter().map(key).unzip();
        let drawn: Vec<&Value> = headers[shelf].as_array().into_iter().flatten().collect();
        let drawn_fields: Vec<String> = drawn
            .iter()
            .map(|level| level["field"].as_str().unwrap_or_default().to_owned())
            .collect();
        if drawn_fields != expected {
            issue(
                G4bIssueKind::Headers,
                format!("{at}: {}", level_difference(&expected, &drawn_fields)),
            );
            continue;
        }
        for ((level, plan_level), name) in drawn.iter().zip(facet).zip(&expected) {
            let shown = level["visible"].as_bool().unwrap_or(true);
            if shown != plan_level.visible {
                issue(
                    G4bIssueKind::Headers,
                    format!(
                        "{at}: Tableau {} the header `{name}`, the chart declares it {}",
                        if plan_level.visible { "shows" } else { "hides" },
                        if shown { "shown" } else { "hidden" },
                    ),
                );
            }
            if !nested {
                continue;
            }
            let band = format!("{HEADER_MARK}{shelf}_{}_marks", band_name(name));
            let members = level["members"].as_array().map_or(0, Vec::len);
            match (plan_level.visible, bands.get(band.as_str())) {
                (true, None) => issue(
                    G4bIssueKind::Headers,
                    format!("{at}: Tableau shows the header `{name}` but no band {band} is drawn"),
                ),
                (true, Some(&labels)) if labels != members => issue(
                    G4bIssueKind::Headers,
                    format!(
                        "{at}: the band of `{name}` draws {labels} labels for {members} members"
                    ),
                ),
                (false, Some(_)) => issue(
                    G4bIssueKind::Headers,
                    format!("{at}: Tableau hides the header `{name}` but the band {band} is drawn"),
                ),
                _ => {}
            }
        }
        if drawn.is_empty() {
            continue;
        }
        let Some(cells) = header_cells(&drawn, &expected, &fields, &at, issue) else {
            continue;
        };
        match tableau_cells(input, query, &expected, &fields, titles.as_ref()) {
            Ok(tableau) => compare_cells(&cells, &tableau, &at, issue),
            Err(why) => {
                not_compared.get_or_insert_with(|| {
                    unchecked(
                        AppNotEvaluableReason::DataNotCaptured,
                        format!(
                            "{at}: the header fields agree with Tableau; the cells their members \
                             span were not compared: {why}"
                        ),
                    )
                });
            }
        }
    }
    not_compared.map_or(Ok(()), Err)
}

/// A shelf's header levels the library draws as facet headers, and the one it draws as the band
/// axis instead: the innermost, when the shelf has no continuous field.
fn facet_levels(plan: &ShelfPlan) -> (&[HeaderLevel], Option<&HeaderLevel>) {
    match plan.headers.split_last() {
        Some((band, outer)) if plan.slots.is_empty() => (outer, Some(band)),
        _ => (&plan.headers, None),
    }
}

/// The levels of [`facet_levels`] as the chart drew them. Where the combinations of the outer
/// members and the band's present are fewer than their cross product, the library draws the band
/// as the facet's innermost level instead (one cell per combination present, as Tableau draws
/// it): the chart then reports every header level of the shelf, the band's included, and the
/// band is checked as a header.
fn drawn_levels(plan: &ShelfPlan, reported: usize) -> (&[HeaderLevel], Option<&HeaderLevel>) {
    match facet_levels(plan) {
        (_, Some(_)) if plan.headers.len() > 1 && reported == plan.headers.len() => {
            (&plan.headers, None)
        }
        levels => levels,
    }
}

/// Checks the innermost discrete field of a shelf without a continuous field, which the library
/// draws as the band axis (y for rows, x for columns) rather than as a header: every pane binds
/// the shelf's position to it as a discrete field, and an axis with labels is drawn on a band
/// scale of that position exactly when Tableau shows the header.
fn check_band_axis(
    chart: &Value,
    shelf: &str,
    name: &str,
    visible: bool,
    at: &str,
    issue: &mut impl FnMut(G4bIssueKind, String),
) {
    let channel = if shelf == "rows" { "y" } else { "x" };
    let panes: Vec<&Value> = chart["grammar"]["panes"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let bound: BTreeSet<String> = panes
        .iter()
        .map(|pane| {
            let position = &pane[channel];
            match (position["field"].as_str(), position["kind"].as_str()) {
                (Some(field), Some(kind)) => format!("`{field}` ({kind})"),
                _ => "nothing".to_owned(),
            }
        })
        .collect();
    let wanted = format!("`{name}` (discrete)");
    if bound.len() != 1 || !bound.contains(&wanted) {
        let bound: Vec<String> = bound.into_iter().collect();
        issue(
            G4bIssueKind::Headers,
            format!(
                "{at}: missing header level `{name}`: Tableau shows it as the innermost header, \
                 which the chart draws as its {channel} band axis, but the panes bind {channel} to \
                 {}",
                if bound.is_empty() {
                    "nothing (no panes)".to_owned()
                } else {
                    bound.join(", ")
                }
            ),
        );
        return;
    }
    let suffix = format!("_{channel}");
    let band_scales: BTreeSet<&str> = chart["scales"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|scale| matches!(scale["type"].as_str(), Some("band" | "point")))
        .filter_map(|scale| scale["name"].as_str())
        .filter(|scale| *scale == channel || scale.ends_with(&suffix))
        .collect();
    let shown = chart["axes"].as_array().into_iter().flatten().any(|axis| {
        axis["scale"]
            .as_str()
            .is_some_and(|scale| band_scales.contains(scale))
            && axis["labels"].as_array().is_some_and(|l| !l.is_empty())
    });
    if shown != visible {
        issue(
            G4bIssueKind::Headers,
            format!(
                "{at}: Tableau {} the header `{name}`, the chart's {channel} band axis {}",
                if visible { "shows" } else { "hides" },
                if shown {
                    "draws labels"
                } else {
                    "draws no labels"
                },
            ),
        );
    }
}

/// How two lists of header levels (outer to inner) differ, naming the levels.
fn level_difference(tableau: &[String], drawn: &[String]) -> String {
    let show = |levels: &[String]| -> String {
        levels
            .iter()
            .map(|l| format!("`{l}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let missing: Vec<String> = tableau
        .iter()
        .filter(|l| !drawn.contains(l))
        .cloned()
        .collect();
    let extra: Vec<String> = drawn
        .iter()
        .filter(|l| !tableau.contains(l))
        .cloned()
        .collect();
    let mut what = Vec::new();
    if !missing.is_empty() {
        what.push(format!("missing header level {}", show(&missing)));
    }
    if !extra.is_empty() {
        what.push(format!("extra header level {}", show(&extra)));
    }
    if what.is_empty() {
        what.push("header levels in another order".to_owned());
    }
    format!(
        "{}: Tableau has [{}] outer to inner, the chart [{}]",
        what.join(", "),
        show(tableau),
        show(drawn)
    )
}

/// The name the library gives a header band's marks for a field.
fn band_name(field: &str) -> String {
    field
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The facet cells the drawn header levels make, each as the members of every level spanning it,
/// outer to inner; `None` (with an issue) when the members do not tile the cells or an outer
/// member splits an inner one.
fn header_cells(
    drawn: &[&Value],
    names: &[String],
    fields: &[Option<&QueryField>],
    at: &str,
    issue: &mut impl FnMut(G4bIssueKind, String),
) -> Option<Vec<Vec<String>>> {
    let spans: Vec<Vec<(i64, i64, String)>> = drawn
        .iter()
        .zip(fields)
        .map(|(level, field)| {
            level["members"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| {
                    (
                        m["start"].as_i64().unwrap_or(-1),
                        m["end"].as_i64().unwrap_or(-1),
                        member_key(&m["value"], *field),
                    )
                })
                .collect()
        })
        .collect();
    let count = spans
        .iter()
        .flatten()
        .map(|(_, end, _)| end + 1)
        .max()
        .unwrap_or(0);
    let mut sound = true;
    for (depth, (level, name)) in spans.iter().zip(names).enumerate() {
        let mut next = 0;
        for (start, end, value) in level {
            if *start != next || end < start {
                issue(
                    G4bIssueKind::Headers,
                    format!(
                        "{at}: member {value} of `{name}` spans cells {start}–{end}, expected to \
                         start at cell {next}"
                    ),
                );
                sound = false;
            }
            next = end + 1;
        }
        if next != count {
            issue(
                G4bIssueKind::Headers,
                format!("{at}: the members of `{name}` end at cell {next} of {count}"),
            );
            sound = false;
        }
        let Some(inner) = spans.get(depth + 1) else {
            if let Some((start, end, value)) = level.iter().find(|(s, e, _)| s != e) {
                issue(
                    G4bIssueKind::Headers,
                    format!(
                        "{at}: member {value} of the innermost level `{name}` spans cells \
                         {start}–{end}, not one"
                    ),
                );
                sound = false;
            }
            continue;
        };
        for (start, end, value) in level {
            let aligned =
                inner.iter().any(|(s, _, _)| s == start) && inner.iter().any(|(_, e, _)| e == end);
            if !aligned {
                issue(
                    G4bIssueKind::Headers,
                    format!(
                        "{at}: member {value} of `{name}` spans cells {start}–{end}, which splits \
                         a member of `{}`",
                        names.get(depth + 1).map_or("", String::as_str)
                    ),
                );
                sound = false;
            }
        }
    }
    if !sound {
        return None;
    }
    Some(
        (0..count)
            .map(|cell| {
                spans
                    .iter()
                    .map(|level| {
                        level
                            .iter()
                            .find(|(s, e, _)| (*s..=*e).contains(&cell))
                            .map(|(_, _, v)| v.clone())
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .collect(),
    )
}

/// The cells Tableau's rows make: each distinct combination of the header fields' values.
///
/// # Errors
///
/// Why they are not known (see [`query_column`]).
fn tableau_cells(
    input: &AppInput,
    query: &QueryModule,
    keys: &[String],
    fields: &[Option<&QueryField>],
    titles: Option<&BTreeMap<String, String>>,
) -> Result<BTreeSet<Vec<String>>, String> {
    let columns: Vec<Vec<Value>> = keys
        .iter()
        .zip(fields)
        .map(|(key, field)| match (key.as_str(), field, titles) {
            (MEASURE_NAMES, Some(field), Some(titles)) => {
                query_column(input, &query.name, &field.key)?
                    .into_iter()
                    .map(|v| match v.as_str() {
                        Some(member) => titles.get(member).cloned().map(Value::String).ok_or_else(
                            || {
                                format!(
                                    "the capture does not name the member {member} of Measure Names"
                                )
                            },
                        ),
                        None => Ok(v),
                    })
                    .collect()
            }
            _ => query_column(input, &query.name, key),
        })
        .collect::<Result<_, _>>()?;
    let rows = columns.first().map_or(0, Vec::len);
    Ok((0..rows)
        .map(|row| {
            columns
                .iter()
                .zip(fields)
                .map(|(column, field)| member_key(&column[row], *field))
                .collect()
        })
        .collect())
}

fn compare_cells(
    drawn: &[Vec<String>],
    tableau: &BTreeSet<Vec<String>>,
    at: &str,
    issue: &mut impl FnMut(G4bIssueKind, String),
) {
    let show = |cells: &[&Vec<String>]| -> String {
        let listed: Vec<String> = cells
            .iter()
            .take(LISTED_POINTS)
            .map(|c| format!("[{}]", c.join(", ")))
            .collect();
        let more = cells.len().saturating_sub(LISTED_POINTS);
        if more > 0 {
            format!("{} and {more} more", listed.join(", "))
        } else {
            listed.join(", ")
        }
    };
    let mut seen = BTreeSet::new();
    let twice: Vec<&Vec<String>> = drawn.iter().filter(|c| !seen.insert(*c)).collect();
    let missing: Vec<&Vec<String>> = tableau.iter().filter(|c| !seen.contains(c)).collect();
    let extra: Vec<&Vec<String>> = seen
        .iter()
        .copied()
        .filter(|c| !tableau.contains(*c))
        .collect();
    if !missing.is_empty() {
        issue(
            G4bIssueKind::Headers,
            format!(
                "{at}: {} header cells of Tableau's are not drawn: {}",
                missing.len(),
                show(&missing)
            ),
        );
    }
    if !extra.is_empty() {
        issue(
            G4bIssueKind::Headers,
            format!(
                "{at}: {} header cells are drawn that Tableau's rows do not have: {}",
                extra.len(),
                show(&extra)
            ),
        );
    }
    if !twice.is_empty() {
        issue(
            G4bIssueKind::Headers,
            format!(
                "{at}: {} header cells are drawn twice: {}",
                twice.len(),
                show(&twice)
            ),
        );
    }
}

/// A header member as compared: dates (which the probe reports as instants) as ISO text, booleans
/// as the text the fixture holds, otherwise as [`canonical`].
fn member_key(value: &Value, field: Option<&QueryField>) -> String {
    match value {
        Value::Number(n) if field.is_some_and(|f| f.value_type == QueryFieldType::Date) => n
            .as_f64()
            .and_then(iso_from_millis)
            .map_or_else(|| canonical(value), |iso| canonical(&Value::String(iso))),
        Value::Bool(b) => canonical(&Value::String(b.to_string())),
        other => canonical(other),
    }
}

/// An instant in milliseconds since the epoch as ISO 8601 text in UTC, without a zone.
fn iso_from_millis(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms.abs() > 1e15 {
        return None;
    }
    // In range (checked above) and whole: dates are drawn at whole milliseconds.
    #[allow(clippy::cast_possible_truncation)]
    let ms = ms.round() as i64;
    let days = ms.div_euclid(86_400_000);
    let time = ms.rem_euclid(86_400_000);
    // Days to a civil date in the proleptic Gregorian calendar (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (hour, minute, second, milli) = (
        time / 3_600_000,
        time / 60_000 % 60,
        time / 1000 % 60,
        time % 1000,
    );
    let mut iso = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    if milli != 0 {
        iso.push_str(&format!(".{milli:03}"));
    }
    Some(iso)
}

/// Compares a legend's entries with its scale's domain: the scale's members when the plan assigns
/// them, else the values of its field in Tableau's rows.
///
/// # Errors
///
/// The check that could not be made, when the domain is not known.
fn check_legend(
    input: &AppInput,
    scale: &str,
    zone: &ZoneModule,
    rendered: &DashboardRender,
    issue: &mut impl FnMut(G4bIssueKind, String),
) -> Result<(), G4bUnchecked> {
    let unchecked = |reason, message: String| G4bUnchecked {
        check: G4bIssueKind::LegendEntries,
        reason,
        message,
    };
    let components = rendered.snapshot["components"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let Some(legend) = components.iter().find(|c| {
        c["zone"] == zone.dom_id.as_str()
            && c["kind"].as_str().is_some_and(|k| k.ends_with("-legend"))
    }) else {
        issue(
            G4bIssueKind::NotRendered,
            format!("the probe reports no legend in zone {}", zone.dom_id),
        );
        return Ok(());
    };
    let Some(module) = input.scales.iter().find(|s| s.name == scale) else {
        return Err(unchecked(
            AppNotEvaluableReason::NoReference,
            format!("the assembly input has no scale {scale}"),
        ));
    };
    if let Some(ramp) = &module.ramp {
        let values =
            query_column(input, &module.query, &module.field).map_err(|why| G4bUnchecked {
                check: G4bIssueKind::LegendRamp,
                reason: AppNotEvaluableReason::DataNotCaptured,
                message: format!(
                    "the legend's range comes from the data and could not be compared: {why}; \
                     the zone's rectangle was checked"
                ),
            })?;
        let values: Vec<f64> = values.iter().filter_map(Value::as_f64).collect();
        if let Some(message) = ramp::check(ramp, &values, &legend["content"]["ramp"]) {
            issue(G4bIssueKind::LegendRamp, message);
        }
        return Ok(());
    }
    let shown: Vec<Value> = legend["content"]["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| entry["value"].clone())
        .collect();
    let domain: Vec<Value> = if module.members.is_empty() {
        let values = query_column(input, &module.query, &module.field).map_err(|why| {
            unchecked(
                AppNotEvaluableReason::DataNotCaptured,
                format!(
                    "the legend's entries come from the data and could not be compared: {why}; \
                     the zone's rectangle was checked"
                ),
            )
        })?;
        let mut seen = BTreeSet::new();
        values
            .into_iter()
            .filter(|v| !v.is_null() && seen.insert(canonical(v)))
            .collect()
    } else {
        module.members.clone()
    };
    let shown_keys: Vec<String> = shown.iter().map(canonical).collect();
    let domain_keys: Vec<String> = domain.iter().map(canonical).collect();
    let same = if module.members.is_empty() {
        shown_keys.iter().collect::<BTreeSet<_>>() == domain_keys.iter().collect::<BTreeSet<_>>()
            && shown_keys.len() == domain_keys.len()
    } else {
        shown_keys == domain_keys
    };
    if !same {
        issue(
            G4bIssueKind::LegendEntries,
            format!(
                "legend shows [{}] but the scale's domain is [{}]{}",
                shown_keys.join(", "),
                domain_keys.join(", "),
                if module.members.is_empty() {
                    ""
                } else {
                    " (in that order)"
                }
            ),
        );
    }
    if let Some(message) = wrong_entry_color(module, legend) {
        issue(G4bIssueKind::LegendEntries, message);
    }
    Ok(())
}

/// A size or shape legend: drawn, as one entry per value of a discrete field, or from the least to
/// the greatest value of a continuous one (the sizes between are the library's sampling of
/// Tableau's, not judged here).
fn check_field_legend(
    input: &AppInput,
    channel: LegendChannel,
    sheet: &NodeId,
    field: &str,
    zone: &ZoneModule,
    rendered: &DashboardRender,
    issue: &mut impl FnMut(G4bIssueKind, String),
) -> Result<(), G4bUnchecked> {
    let unchecked = |reason, message: String| G4bUnchecked {
        check: G4bIssueKind::LegendEntries,
        reason,
        message,
    };
    let kind = if channel == LegendChannel::Size {
        "size-legend"
    } else {
        "shape-legend"
    };
    let components = rendered.snapshot["components"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let Some(legend) = components
        .iter()
        .find(|c| c["zone"] == zone.dom_id.as_str() && c["kind"] == kind)
    else {
        issue(
            G4bIssueKind::NotRendered,
            format!("the probe reports no {kind} in zone {}", zone.dom_id),
        );
        return Ok(());
    };
    let Some(module) = input.sheets.iter().find(|s| &s.id == sheet) else {
        return Err(unchecked(
            AppNotEvaluableReason::NoReference,
            format!("the assembly input has no sheet {sheet}"),
        ));
    };
    let continuous = module.chart.iter().flat_map(|c| &c.layers).any(|l| {
        let by = if channel == LegendChannel::Size {
            &l.size
        } else {
            &l.shape
        };
        by.as_ref()
            .is_some_and(|f| f.field == field && f.continuous)
    });
    let values = query_column(input, &module.query, field).map_err(|why| {
        unchecked(
            AppNotEvaluableReason::DataNotCaptured,
            format!(
                "the legend's entries come from the data and could not be compared: {why}; \
                 the zone's rectangle was checked"
            ),
        )
    })?;
    let shown: Vec<&Value> = legend["content"]["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| &entry["value"])
        .collect();
    if continuous {
        let numbers: Vec<f64> = values.iter().filter_map(Value::as_f64).collect();
        let least = numbers.iter().copied().reduce(f64::min);
        let greatest = numbers.iter().copied().reduce(f64::max);
        let ends = (
            shown.first().and_then(|v| v.as_f64()),
            shown.last().and_then(|v| v.as_f64()),
        );
        if ends != (least, greatest) {
            let show = |v: Option<f64>| v.map_or_else(|| "nothing".to_owned(), |v| v.to_string());
            issue(
                G4bIssueKind::LegendEntries,
                format!(
                    "the legend runs from {} to {}, but the data from {} to {}",
                    show(ends.0),
                    show(ends.1),
                    show(least),
                    show(greatest)
                ),
            );
        }
        return Ok(());
    }
    let mut seen = BTreeSet::new();
    let domain: BTreeSet<String> = values
        .iter()
        .filter(|v| !v.is_null() && seen.insert(canonical(v)))
        .map(canonical)
        .collect();
    let shown_keys: Vec<String> = shown.iter().map(|v| canonical(v)).collect();
    if shown_keys.iter().cloned().collect::<BTreeSet<_>>() != domain
        || shown_keys.len() != domain.len()
    {
        issue(
            G4bIssueKind::LegendEntries,
            format!(
                "legend shows [{}] but the field's values are [{}]",
                shown_keys.join(", "),
                domain.into_iter().collect::<Vec<_>>().join(", ")
            ),
        );
    }
    Ok(())
}

/// The first legend entry whose color is not the workbook's: the color assigned to its member,
/// else the next of the workbook's palette, in entry order. Members the library's default palette
/// colors are not judged: that palette is a stated deviation (`ASM0103`), not the workbook's.
fn wrong_entry_color(module: &rfm_ir::app::ScaleModule, legend: &Value) -> Option<String> {
    let mut unassigned = 0;
    for entry in legend["content"]["entries"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let value = &entry["value"];
        let assigned = module.assign.iter().find_map(|(key, color)| {
            let member = match value {
                Value::Null => Value::String(String::new()),
                Value::Number(_) => serde_json::from_str(key).unwrap_or(Value::Null),
                _ => Value::String(key.clone()),
            };
            let same = if value.is_null() {
                key.is_empty()
            } else {
                canonical(&member) == canonical(value)
            };
            same.then_some(color)
        });
        let expected = match assigned {
            Some(color) => Some(color.clone()),
            None => {
                let next = (!module.palette.is_empty())
                    .then(|| module.palette[unassigned % module.palette.len()].clone());
                unassigned += 1;
                next
            }
        };
        let Some(expected) = expected else { continue };
        let shown = entry["color"].as_str().unwrap_or_default();
        if !shown.eq_ignore_ascii_case(&expected) {
            return Some(format!(
                "legend entry {} is drawn {shown} but the workbook gives it {expected}",
                canonical(value)
            ));
        }
    }
    None
}

/// Tableau's values of one field over a query's fixture rows.
///
/// # Errors
///
/// Why they are not known: no such field or fixture, or the capture does not hold them.
fn query_column(input: &AppInput, query: &str, key: &str) -> Result<Vec<Value>, String> {
    let column = input
        .queries
        .iter()
        .find(|q| q.name == query)
        .and_then(|q| q.fields.iter().find(|f| f.key == key))
        .map(|f| f.column.as_str())
        .ok_or_else(|| format!("query {query} has no field {key}"))?;
    let fixture = input
        .fixture(query)
        .ok_or_else(|| format!("the assembly input has no fixture for query {query}"))?;
    if let Some(missing) = &fixture.missing {
        return Err(format!(
            "Tableau's rows for query {query} are not known ({}: {})",
            missing.reason, missing.message
        ));
    }
    let index = fixture
        .columns
        .iter()
        .position(|c| c == column)
        .filter(|_| fixture.knows(column))
        .ok_or_else(|| format!("the capture does not hold column {column} of query {query}"))?;
    Ok(fixture
        .rows
        .iter()
        .map(|row| row.get(index).cloned().unwrap_or(Value::Null))
        .collect())
}

/// Checks the probe's report of a zone's button; `wrong` says what differs from the workbook.
fn check_button(
    rendered: &DashboardRender,
    zone: &ZoneModule,
    issue: &mut impl FnMut(G4bIssueKind, String),
    wrong: impl FnOnce(&Value) -> Option<String>,
) {
    let components = rendered.snapshot["components"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let button = components
        .iter()
        .find(|c| c["kind"] == "button" && c["id"].as_str() == Some(zone.dom_id.as_str()));
    match button {
        None => issue(
            G4bIssueKind::Button,
            format!("the probe reports no button {:?}", zone.dom_id),
        ),
        Some(button) => {
            if let Some(message) = wrong(&button["content"]) {
                issue(G4bIssueKind::Button, message);
            }
        }
    }
}

/// Checks the probe's report of a zone's control; `wrong` says what differs from the workbook.
fn check_control(
    rendered: &DashboardRender,
    zone: &ZoneModule,
    issue: &mut impl FnMut(G4bIssueKind, String),
    wrong: impl FnOnce(&Value) -> Option<String>,
) {
    let control = rendered.snapshot["components"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["kind"] == "control" && c["id"].as_str() == Some(zone.dom_id.as_str()));
    match control {
        None => issue(
            G4bIssueKind::Control,
            format!("the probe reports no control {:?}", zone.dom_id),
        ),
        Some(control) => {
            if let Some(message) = wrong(&control["content"]) {
                issue(G4bIssueKind::Control, message);
            }
        }
    }
}

fn shown_word(shown: Option<bool>) -> &'static str {
    match shown {
        Some(true) => "shown",
        Some(false) => "hidden",
        None => "in no known state",
    }
}

const fn zone_kind(content: &ZoneRender) -> &'static str {
    match content {
        ZoneRender::Frame => "frame",
        ZoneRender::Sheet { .. } => "sheet",
        ZoneRender::Text { .. } => "text",
        ZoneRender::Image { .. } => "image",
        ZoneRender::Legend { .. } | ZoneRender::FieldLegend { .. } => "legend",
        ZoneRender::NavigationButton { .. } | ZoneRender::ShowHideButton { .. } => "button",
        ZoneRender::ParameterControl { .. } | ZoneRender::FilterControl { .. } => "control",
        ZoneRender::Placeholder { .. } => "placeholder",
    }
}

#[allow(clippy::cast_precision_loss)]
fn object_rect(object: &DashboardObject) -> PixelRect {
    PixelRect {
        x: object.position.x as f64,
        y: object.position.y as f64,
        width: object.size.width as f64,
        height: object.size.height as f64,
    }
}

fn show_rect(r: &PixelRect) -> String {
    format!("({:.1}, {:.1}, {:.1} x {:.1})", r.x, r.y, r.width, r.height)
}

/// Text without whitespace, for containment checks that ignore wrapping and spacing.
fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The objects of a dashboard in the capture's first scenario: its own sheet, else the first story
/// point showing it (as the layout comparison reads them).
fn dashboard_objects<'a>(capture: &'a OracleCapture, name: &str) -> Option<&'a [DashboardObject]> {
    let sheets = &capture.scenarios.first()?.sheets;
    let named = |sheet: &&SheetCapture| sheet.name == name && !sheet.objects.is_empty();
    sheets
        .iter()
        .filter(named)
        .find(|s| s.sheet_type == SheetType::Dashboard && s.story_point.is_none())
        .or_else(|| {
            sheets
                .iter()
                .filter(named)
                .find(|s| s.story_point.is_some())
        })
        .map(|s| s.objects.as_slice())
}

// ---- G4a -----------------------------------------------------------------------------------------

/// Gate G4a over a rendered app.
#[must_use]
pub fn g4a(input: &AppInput, capture: Option<&OracleCapture>, render: &Render) -> G4aReport {
    g4a_with(input, capture, render, &BTreeMap::new())
}

/// [`g4a`] with each worksheet whose query is in `held` (query name: G1's reason, which
/// [`reference_undecided`] accepts, and G1's message) not evaluable as
/// [`AppNotEvaluableReason::ReferenceUndecided`] where it had passed or failed on the data bound
/// to its marks alone: G1 does not judge the rows that data rests on. A disagreement of the
/// binding (a shelf, mark type, channel or reference line) does not rest on rows and still fails;
/// a row window does. The worksheet keeps what the comparison found.
#[must_use]
pub fn g4a_with(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    render: &Render,
    held: &BTreeMap<String, (String, String)>,
) -> G4aReport {
    g4a_with_coordinates(input, capture, render, held, &BTreeMap::new())
}

/// Two proven generated coordinate fields, by query field key and source field ID.
#[derive(Debug, Clone)]
pub struct GeneratedCoordinates {
    /// The latitude and longitude, each as (query field key, Tableau field ID).
    pub axes: [(String, String); 2],
}

impl GeneratedCoordinates {
    fn reason(&self, coverage: &str) -> AppNotEvaluable {
        let [(_, lat), (_, lon)] = &self.axes;
        AppNotEvaluable {
            reason: AppNotEvaluableReason::GeneratedCoordinateNotCompared,
            message: format!(
                "Generated coordinate numbers were not compared ({lat}, {lon}): this fill \
                 draws outlines, not these points. {coverage}. Check the painted outlines \
                 separately; this does not verify their identity or boundaries."
            ),
        }
    }

    fn has(&self, field: &str) -> bool {
        self.axes.iter().any(|(key, _)| key == field)
    }
}

fn coordinate_present(value: Option<&Value>) -> Option<bool> {
    let value = value?;
    if value.is_null() {
        Some(false)
    } else {
        value.as_f64().filter(|v| v.is_finite()).map(|_| true)
    }
}

/// Live G4a with a run-proven coordinate hold, keyed by query module.
#[must_use]
pub fn g4a_with_coordinates(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    render: &Render,
    held: &BTreeMap<String, (String, String)>,
    coordinates: &BTreeMap<String, GeneratedCoordinates>,
) -> G4aReport {
    g4a_with_geography(input, capture, render, held, coordinates, None)
}

/// Checks marks with the source model and the packages directory used by the run, which allow
/// filled outlines to be judged independently of the app's selected feature.
#[must_use]
pub fn g4a_with_geography(
    input: &AppInput,
    capture: Option<&OracleCapture>,
    render: &Render,
    held: &BTreeMap<String, (String, String)>,
    coordinates: &BTreeMap<String, GeneratedCoordinates>,
    geography: Option<(&rfm_ir::semantic::SemanticModel, &Path)>,
) -> G4aReport {
    let app = input.app.package.clone();
    let failure = input
        .check_pages()
        .err()
        .map(|error| no_render(&error.to_string()))
        .or_else(|| render.failure.as_deref().map(no_render));
    if let Some(why) = failure {
        return G4aReport {
            app,
            outcome: GateOutcome::NotEvaluable,
            not_evaluable: Some(why),
            worksheets: Vec::new(),
        };
    }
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
    let layers: BTreeMap<&str, &SheetLayer> = render
        .sheets
        .iter()
        .map(|s| (s.sheet.as_str(), s))
        .collect();
    let mut worksheets: Vec<G4aWorksheet> = input
        .sheets
        .iter()
        .map(|sheet| {
            let layer = layers.get(sheet.name.as_str()).copied();
            let chart = charts.get(sheet.dom_id.as_str()).copied();
            let mut out = g4a_worksheet(
                input,
                sheet,
                layer,
                chart,
                capture,
                coordinates.get(&sheet.query),
            );
            let undrawn = out.not_evaluable.as_ref().is_some_and(|n| {
                matches!(
                    n.reason,
                    AppNotEvaluableReason::NoRender | AppNotEvaluableReason::ReferenceFailed
                )
            });
            if undrawn && let Some(why) = undrawn_because(input, render, sheet, chart) {
                out.not_evaluable = Some(why);
            }
            out
        })
        .collect();
    let outlines = outline::Reference::new(geography);
    for (w, sheet) in worksheets.iter_mut().zip(&input.sheets) {
        let wide = outside_zone(input, render, sheet);
        if !wide.is_empty() {
            w.disagreements.extend(wide);
            w.outcome = GateOutcome::Fail;
            w.not_evaluable = None;
        }
        if let Some((reason, message)) = held.get(&sheet.query) {
            hold_by_g1(w, reason, message);
        }
        if !outline::applies(sheet) {
            continue;
        }
        let charts: Vec<(&str, &Value)> = render
            .dashboards
            .iter()
            .flat_map(|d| {
                d.snapshot["charts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|c| c["id"] == sheet.dom_id)
                    .map(|c| (d.dashboard.as_str(), c))
            })
            .collect();
        w.painted_outlines = outlines.check(input, sheet, &charts);
        // A separate outline check cannot change a held sheet's outcome.
        if w.outcome == GateOutcome::Pass {
            if w.painted_outlines
                .iter()
                .any(|c| c.outcome == GateOutcome::Fail)
            {
                w.outcome = GateOutcome::Fail;
            } else if let Some(check) = w
                .painted_outlines
                .iter()
                .find(|c| c.outcome == GateOutcome::NotEvaluable && !c.not_checked)
            {
                w.outcome = GateOutcome::NotEvaluable;
                w.not_evaluable = Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::PaintedOutlineUndecided,
                    message: format!(
                        "painted outlines not evaluated: {}",
                        check.details.join("; ")
                    ),
                });
            }
        }
    }
    let (outcome, not_evaluable) = combine(
        worksheets
            .iter()
            .zip(&input.sheets)
            .filter(|(w, sheet)| {
                !opens_closed(input, sheet)
                    && layers
                        .get(w.worksheet.as_str())
                        .is_none_or(|s| s.layer != LibraryLayer::Composite || s.grammar)
            })
            .map(|(w, _)| (w.outcome, w.not_evaluable.as_ref())),
        "the app draws no worksheet with the chart grammar",
    );
    G4aReport {
        app,
        outcome,
        not_evaluable,
        worksheets,
    }
}

/// Every place where the panes of `sheet` reach more than [`TOLERANCE_PX`] past a side of the room
/// inside its zone's frame, from the page's own evidence. A zone without room (collapsed) is not
/// judged, nor the upper and lower edges, nor an axis or a column header. The measured rectangle
/// takes in row header bands that show their field's name; without panes it is the whole drawing.
#[allow(clippy::cast_precision_loss)]
fn outside_zone(input: &AppInput, render: &Render, sheet: &SheetModule) -> Vec<G4aDisagreement> {
    let mut found = Vec::new();
    for shown in &render.dashboards {
        let page = input.dashboards.iter().find(|d| d.name == shown.dashboard);
        for plot in shown.evidence["plots"].as_array().into_iter().flatten() {
            let zone = page.and_then(|d| d.zones.iter().find(|z| plot["zone"] == z.dom_id));
            let (x, width) = (&plot["rect"]["x"], &plot["rect"]["width"]);
            let (Some(zone), Some(x), Some(width)) = (zone, x.as_f64(), width.as_f64()) else {
                continue;
            };
            let (frame, rect) = (&zone.frame, zone.rect);
            let border = frame.border.as_ref().map_or(0, |b| b.width);
            let left = rect.x + frame.margin.left + frame.padding.left + border;
            let right = rect.x + rect.width - frame.margin.right - frame.padding.right - border;
            let height = rect.height
                - (frame.margin.top + frame.margin.bottom)
                - (frame.padding.top + frame.padding.bottom)
                - 2 * border;
            if plot["chart"] != sheet.dom_id || right - left <= 1 || height <= 1 {
                continue;
            }
            for (edge, past) in [
                ("left", left as f64 - x),
                ("right", x + width - right as f64),
            ] {
                if past > TOLERANCE_PX {
                    found.push(G4aDisagreement {
                        kind: G4aDisagreementKind::ChartOutsideZone,
                        layer: None,
                        channel: None,
                        reference: None,
                        tableau: None,
                        rendered: Some(format!(
                            "{past:.0} px past the {edge} edge of zone {} ({} px inside) on {}",
                            zone.dom_id,
                            right - left,
                            shown.dashboard
                        )),
                    });
                }
            }
        }
    }
    found
}

/// A worksheet of [`g4a_with`] held on G1's `reason` and `message`.
fn hold_by_g1(w: &mut G4aWorksheet, reason: &str, message: &str) {
    let on_rows = |d: &G4aDisagreement| d.kind == G4aDisagreementKind::RowWindow;
    if w.outcome == GateOutcome::NotEvaluable || !w.disagreements.iter().all(on_rows) {
        return;
    }
    let mut found: Vec<String> = w
        .data
        .iter()
        .filter(|d| d.outcome == GateOutcome::Fail)
        .map(|d| {
            format!(
                "layer {} binds {} points of {} expected ({} missing, {} extra shown)",
                d.layer,
                d.rendered,
                d.expected,
                d.missing.len(),
                d.extra.len()
            )
        })
        .chain(
            w.references
                .iter()
                .filter(|r| r.outcome == GateOutcome::Fail)
                .map(|r| format!("reference {} differs", r.reference)),
        )
        .collect();
    if !w.disagreements.is_empty() {
        found.push(format!(
            "{} row window disagreements",
            w.disagreements.len()
        ));
    }
    let found = if found.is_empty() {
        "the data bound to marks agrees".to_owned()
    } else {
        found.join("; ")
    };
    w.outcome = GateOutcome::NotEvaluable;
    w.not_evaluable = Some(AppNotEvaluable {
        reason: AppNotEvaluableReason::ReferenceUndecided,
        message: format!("G1 does not judge these rows ({reason}: {message}); {found}"),
    });
}

/// Whether the data path wrote the query: one with no DAX yet sends nothing on live data.
fn planned(input: &AppInput, query: &str) -> bool {
    input
        .queries
        .iter()
        .any(|q| q.name == query && q.dax.is_some())
}

/// Why a chart the app should draw is not there for G4a, when the cause lies outside the app: on
/// live data its query failed on a page it is on, or a page it is on did not settle.
fn undrawn_because(
    input: &AppInput,
    render: &Render,
    sheet: &SheetModule,
    chart: Option<&Value>,
) -> Option<AppNotEvaluable> {
    if chart.is_some_and(|c| c["status"] == "rendered" && c["grammar"].is_object()) {
        return None;
    }
    if opens_closed(input, sheet) {
        return Some(AppNotEvaluable {
            reason: AppNotEvaluableReason::NoReference,
            message: format!("chart {} is not on the page when it opens", sheet.dom_id),
        });
    }
    let pages: Vec<&DashboardRender> = input
        .dashboards
        .iter()
        .filter(|d| {
            d.zones.iter().any(
                |z| matches!(&z.content, ZoneRender::Sheet { sheet: id, .. } if *id == sheet.id),
            )
        })
        .filter_map(|d| render.dashboards.iter().find(|r| r.dom_id == d.dom_id))
        .filter(|r| r.failure.is_none())
        .collect();
    if !planned(input, &sheet.query) && pages.iter().any(|page| page.live) {
        return Some(AppNotEvaluable {
            reason: AppNotEvaluableReason::NotPlanned,
            message: format!(
                "chart {} was not drawn: query {} has no DAX yet, and on live data the app sends \
                 nothing for it",
                sheet.dom_id, sheet.query
            ),
        });
    }
    let failed = pages
        .iter()
        .filter(|page| page.live)
        .flat_map(|page| &page.failed)
        .find(|f| f.name == sheet.query && !f.refused);
    if let Some(failed) = failed {
        return Some(AppNotEvaluable {
            reason: AppNotEvaluableReason::QueryFailed,
            message: format!(
                "chart {} was not drawn: query {} failed on live data: {}",
                sheet.dom_id, failed.name, failed.message
            ),
        });
    }
    pages
        .iter()
        .find(|page| !page.settled)
        .map(|page| not_settled(page))
}

fn g4a_worksheet(
    input: &AppInput,
    sheet: &SheetModule,
    layer: Option<&SheetLayer>,
    chart: Option<&Value>,
    capture: Option<&OracleCapture>,
    coordinates: Option<&GeneratedCoordinates>,
) -> G4aWorksheet {
    let mut out = G4aWorksheet {
        worksheet: sheet.name.clone(),
        chart: sheet.dom_id.clone(),
        outcome: GateOutcome::NotEvaluable,
        not_evaluable: None,
        fallback: None,
        disagreements: Vec::new(),
        data: Vec::new(),
        painted_outlines: Vec::new(),
        references: Vec::new(),
        totals: Vec::new(),
    };
    let not_evaluable = |reason, message: String| Some(AppNotEvaluable { reason, message });
    if !layer.is_some_and(SheetLayer::draws_chart) {
        out.not_evaluable = not_evaluable(
            AppNotEvaluableReason::NotAChart,
            match layer.map(|s| s.layer) {
                Some(LibraryLayer::Composite) => {
                    format!("drawn by the composite {}", sheet.component)
                }
                Some(LibraryLayer::Placeholder) => "drawn as a placeholder".to_owned(),
                _ => "the app's source map does not list the sheet".to_owned(),
            },
        );
        return out;
    }
    let spec = find_spec(capture, &sheet.name);
    let fallback = match &spec {
        Ok(_) => None,
        Err((AppNotEvaluableReason::ReferenceFailed, message)) => Some(message.clone()),
        Err((reason, message)) => {
            out.not_evaluable = not_evaluable(*reason, message.clone());
            return out;
        }
    };
    let could_not_compare = |reason, message: String| match &fallback {
        Some(failure) => not_evaluable(
            AppNotEvaluableReason::ReferenceFailed,
            format!("{failure}; nor could the fallback compare the chart: {message}"),
        ),
        None => not_evaluable(reason, message),
    };
    let Some(chart) = chart.filter(|c| c["status"] == "rendered" && c["grammar"].is_object())
    else {
        out.not_evaluable = could_not_compare(
            AppNotEvaluableReason::NoRender,
            format!("chart {} did not render (see G4b)", sheet.dom_id),
        );
        return out;
    };
    let Some(query) = input.queries.iter().find(|q| q.name == sheet.query) else {
        out.not_evaluable = could_not_compare(
            AppNotEvaluableReason::NoRender,
            format!("the assembly input has no query {}", sheet.query),
        );
        return out;
    };
    let Some(plan) = &sheet.plan else {
        let why = no_layout_plan("worksheet", &sheet.name);
        out.not_evaluable = could_not_compare(why.reason, why.message);
        return out;
    };
    let planned_sheet = PlannedSheet {
        module: sheet,
        plan,
    };
    let sheet = &planned_sheet;
    let names = FieldNames::new(query, sheet);
    let planned;
    let spec = match &spec {
        Ok(spec) => *spec,
        Err(_) => {
            planned = planned_specification(sheet, query, &names);
            &planned
        }
    };
    out.fallback = fallback;
    let grammar = &chart["grammar"];
    compare_shelf(
        &names,
        &grammar["rows"],
        &spec.row_fields,
        G4aDisagreementKind::RowFields,
        &mut out.disagreements,
    );
    compare_shelf(
        &names,
        &grammar["columns"],
        &spec.column_fields,
        G4aDisagreementKind::ColumnFields,
        &mut out.disagreements,
    );
    let plan_layers: Vec<u32> = grammar["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(j, _)| {
            sheet
                .chart
                .as_ref()
                .and_then(|c| c.layers.get(j))
                .map_or(u32::try_from(j).unwrap_or(u32::MAX), |l| l.plan_layer)
        })
        .collect();
    compare_layers(
        &names,
        sheet,
        chart,
        spec,
        &plan_layers,
        &mut out.disagreements,
    );
    reference::compare_references(sheet, query, &input.inputs, grammar, &mut out.disagreements);
    let fixture = match input.fixture(&query.name) {
        None => Err(AppNotEvaluable {
            reason: AppNotEvaluableReason::NoReference,
            message: format!("the assembly input has no fixture for query {}", query.name),
        }),
        Some(Fixture {
            missing: Some(missing),
            ..
        }) => Err(AppNotEvaluable {
            reason: AppNotEvaluableReason::DataNotCaptured,
            message: format!(
                "the points bound to marks were not compared: Tableau's rows are not known ({}: {})",
                missing.reason, missing.message
            ),
        }),
        Some(fixture) => Ok(fixture),
    };
    let titles = member_titles(capture, &sheet.name);
    let total_window = fixture
        .as_ref()
        .ok()
        .and_then(|fixture| totals::total_window(input, fixture, query, sheet, chart, &titles));
    out.totals = totals::total_data(
        input,
        sheet,
        chart,
        &plan_layers,
        &titles,
        total_window.as_ref(),
    );
    if let Ok(fixture) = &fixture {
        out.data = compare_data(
            input,
            fixture,
            query,
            sheet,
            chart,
            &plan_layers,
            &titles,
            &mut out.disagreements,
            coordinates,
        );
        out.references = reference::reference_data(fixture, query, sheet, chart, &titles);
    }
    let unknown = fixture.err().or_else(|| {
        out.data
            .iter()
            .map(|d| &d.not_evaluable)
            .chain(out.references.iter().map(|r| &r.not_evaluable))
            .chain(out.totals.iter().map(|t| &t.not_evaluable))
            .find_map(Clone::clone)
    });
    out.outcome = if !out.disagreements.is_empty()
        || out.data.iter().any(|d| d.outcome == GateOutcome::Fail)
        || out
            .references
            .iter()
            .any(|r| r.outcome == GateOutcome::Fail)
        || out.totals.iter().any(|t| t.outcome == GateOutcome::Fail)
    {
        GateOutcome::Fail
    } else if let Some(failure) = &out.fallback {
        let data = unknown.map_or_else(
            || "its points agree with Tableau's rows".to_owned(),
            |why| why.message,
        );
        out.not_evaluable = not_evaluable(
            AppNotEvaluableReason::ReferenceFailed,
            format!(
                "{failure}; in its place the chart agrees with the workbook's visual plan, which is not independent evidence; {data}"
            ),
        );
        GateOutcome::NotEvaluable
    } else if let Some(why) = unknown {
        out.not_evaluable = not_evaluable(
            why.reason,
            format!(
                "the shelves, marks and channels agree with Tableau's visual specification; {}",
                why.message
            ),
        );
        GateOutcome::NotEvaluable
    } else {
        GateOutcome::Pass
    };
    out
}

/// The workbook's visual plan of a worksheet written as Tableau describes a worksheet, for the
/// comparison to fall back on when Tableau's own description failed. Fields are named as the
/// chart names them, through the query's fields.
fn planned_specification(
    sheet: &PlannedSheet<'_>,
    query: &QueryModule,
    names: &FieldNames<'_>,
) -> VisualSpecification {
    let mv = sheet.chart.as_ref().and_then(|c| c.measure_values.as_ref());
    let field = |use_: &FieldUse| {
        let key = query
            .fields
            .iter()
            .find(|f| f.instance == use_.instance)
            .map(|f| f.key.as_str());
        let name = match (key, mv) {
            (Some(k), Some(mv)) if k == mv.names => Some(MEASURE_NAMES),
            (Some(k), Some(mv)) if mv.values.as_deref() == Some(k) => Some(MEASURE_VALUES),
            (k, _) => k,
        };
        SpecField {
            name: use_.instance.to_string(),
            field_id: name.and_then(|n| names.tableau_id(n)),
            aggregation: None,
            role: None,
            column_type: Some(
                if use_.continuous {
                    "continuous"
                } else {
                    "discrete"
                }
                .to_owned(),
            ),
            data_type: None,
            calculated: None,
            number_format: None,
        }
    };
    let shelf = |shelf: &ShelfPlan| -> Vec<SpecField> {
        shelf
            .headers
            .iter()
            .map(|h| field(&h.field))
            .chain(
                shelf
                    .slots
                    .iter()
                    .flat_map(|s| s.axes.iter())
                    .map(|a| field(&a.field)),
            )
            .collect()
    };
    let plan = sheet.plan;
    VisualSpecification {
        row_fields: shelf(&plan.table.rows),
        column_fields: shelf(&plan.table.columns),
        active_marks_index: 0,
        marks: plan
            .layers
            .iter()
            .map(|layer| MarksSpecification {
                primitive_type: match layer.mark {
                    MarkType::Gantt => "gantt-bar".to_owned(),
                    MarkType::FilledMap => "map".to_owned(),
                    other => other.as_str().to_owned(),
                },
                encodings: layer
                    .channels
                    .iter()
                    .map(|b| Encoding {
                        channel: b.channel.as_str().to_owned(),
                        field: Some(field(&b.field)),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Tableau's visual specification of a worksheet: the first one captured, over all scenarios.
fn find_spec<'a>(
    capture: Option<&'a OracleCapture>,
    worksheet: &str,
) -> Result<&'a VisualSpecification, (AppNotEvaluableReason, String)> {
    let Some(capture) = capture else {
        return Err((
            AppNotEvaluableReason::NoReference,
            "no capture was given".to_owned(),
        ));
    };
    let mut failed = None;
    for spec in capture
        .scenarios
        .iter()
        .flat_map(|s| s.sheets.iter())
        .flat_map(|s| s.worksheets.iter())
        .filter(|w| w.name == worksheet)
        .filter_map(|w| w.visual_specification.as_ref())
    {
        match spec {
            VisualSpecCapture::Captured(spec) => return Ok(spec),
            VisualSpecCapture::Failed(failure) => failed = Some(failure.message.clone()),
        }
    }
    Err(failed.map_or_else(
        || {
            (
                AppNotEvaluableReason::NoReference,
                "the capture holds no visual specification for the worksheet".to_owned(),
            )
        },
        |message| {
            (
                AppNotEvaluableReason::ReferenceFailed,
                format!("Tableau's visual specification failed to capture: {message}"),
            )
        },
    ))
}

/// Field names as the rendered chart writes them (query field keys), mapped to Tableau's ids.
struct FieldNames<'a> {
    by_key: BTreeMap<&'a str, &'a str>,
    instances: BTreeMap<&'a str, &'a str>,
    datasource: Option<&'a str>,
}

impl<'a> FieldNames<'a> {
    fn new(query: &'a QueryModule, sheet: &'a SheetModule) -> Self {
        let by_key = query
            .fields
            .iter()
            .map(|f| (f.key.as_str(), f.tableau_id.as_str()))
            .collect();
        let mut instances: BTreeMap<&str, &str> = query
            .fields
            .iter()
            .map(|f| (f.key.as_str(), f.instance.as_str()))
            .collect();
        // The chart names Measure Names and Measure Values by the library's names for them.
        if let Some(mv) = sheet.chart.as_ref().and_then(|c| c.measure_values.as_ref()) {
            for (name, key) in [
                (MEASURE_NAMES, Some(&mv.names)),
                (MEASURE_VALUES, mv.values.as_ref()),
            ] {
                if let Some(instance) = key.and_then(|key| instances.get(key.as_str()).copied()) {
                    instances.insert(name, instance);
                }
            }
        }
        let datasource = query
            .fields
            .iter()
            .find_map(|f| f.tableau_id.split_once("].[").map(|(ds, _)| &ds[1..]));
        Self {
            by_key,
            instances,
            datasource,
        }
    }

    /// Tableau's id of a field the chart names; Measure Names and Measure Values are named after
    /// the query's data source, as Tableau names them.
    fn tableau_id(&self, name: &str) -> Option<String> {
        if let Some(id) = self.by_key.get(name) {
            return Some((*id).to_owned());
        }
        let pseudo = match name {
            ":Measure Names" => ":Measure Names",
            ":Measure Values" => "Multiple Values",
            _ => return None,
        };
        self.datasource.map(|ds| format!("[{ds}].[{pseudo}]"))
    }

    fn key(&self, name: &str, continuous: bool) -> Key {
        Key {
            reference: self.tableau_id(name).ok_or_else(|| name.to_owned()),
            continuous,
        }
    }
}

/// A field as compared: Tableau's id (or the unknown name the chart used) and its continuity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    reference: Result<String, String>,
    continuous: bool,
}

impl Key {
    fn reported(field: &SpecField) -> Self {
        Self {
            reference: Ok(field.field_id.clone().unwrap_or_else(|| field.name.clone())),
            continuous: field.column_type.as_deref() == Some("continuous"),
        }
    }

    fn show(&self) -> String {
        let reference = match &self.reference {
            Ok(id) => id.clone(),
            Err(name) => format!("{name}?"),
        };
        format!("{reference}({})", if self.continuous { "c" } else { "d" })
    }
}

fn show_keys(keys: &[Key]) -> String {
    keys.iter().map(Key::show).collect::<Vec<_>>().join(", ")
}

fn is_continuous(binding: &Value) -> bool {
    binding["kind"] == "continuous"
}

fn compare_shelf(
    names: &FieldNames<'_>,
    rendered: &Value,
    reported: &[SpecField],
    kind: G4aDisagreementKind,
    out: &mut Vec<G4aDisagreement>,
) {
    let rendered: Vec<Key> = rendered
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| names.key(f["field"].as_str().unwrap_or_default(), is_continuous(f)))
        .collect();
    unknown_fields(&rendered, None, None, out);
    let reported: Vec<Key> = reported.iter().map(Key::reported).collect();
    let split = |keys: &[Key], continuous: bool| -> Vec<Key> {
        keys.iter()
            .filter(|k| k.continuous == continuous)
            .cloned()
            .collect()
    };
    if split(&rendered, false) != split(&reported, false)
        || split(&rendered, true) != split(&reported, true)
    {
        out.push(G4aDisagreement {
            kind,
            layer: None,
            channel: None,
            reference: None,
            tableau: Some(show_keys(&reported)),
            rendered: Some(show_keys(&rendered)),
        });
    }
}

fn unknown_fields(
    keys: &[Key],
    layer: Option<u32>,
    channel: Option<&str>,
    out: &mut Vec<G4aDisagreement>,
) {
    for key in keys {
        if let Err(name) = &key.reference {
            out.push(G4aDisagreement {
                kind: G4aDisagreementKind::UnknownField,
                layer,
                channel: channel.map(str::to_owned),
                reference: None,
                tableau: None,
                rendered: Some(name.clone()),
            });
        }
    }
}

/// The name Tableau's visual specification uses for a mark the chart grammar declares.
fn report_mark(mark: &str) -> &str {
    match mark {
        "gantt" => "gantt-bar",
        other => other,
    }
}

/// The channel name Tableau's visual specification uses, as the visual plan compares it.
fn report_channel(channel: &str) -> &str {
    match channel {
        "text" | "label" => "label",
        "lod" | "detail" => "detail",
        "wedge-size" | "angle" => "angle",
        other => other,
    }
}

fn compare_layers(
    names: &FieldNames<'_>,
    sheet: &PlannedSheet<'_>,
    chart: &Value,
    spec: &VisualSpecification,
    plan_layers: &[u32],
    out: &mut Vec<G4aDisagreement>,
) {
    let grammar = &chart["grammar"];
    let planned = sheet.plan;
    if spec.marks.len() != planned.layers.len() {
        out.push(G4aDisagreement {
            kind: G4aDisagreementKind::LayerCount,
            layer: None,
            channel: None,
            reference: None,
            tableau: Some(format!("{} marks cards", spec.marks.len())),
            rendered: Some(format!("{} marks cards planned", planned.layers.len())),
        });
    }
    // A map of several marks cards draws no layer for the card for all of them: Tableau's scene
    // has no marks of its own for it either.
    let all_card =
        sheet.chart.as_ref().is_some_and(|c| c.map.is_some()) && planned.layers.len() > 1;
    let drawn: BTreeSet<u32> = planned
        .table
        .grid
        .cells
        .iter()
        .flat_map(|cell| cell.layers.iter().copied())
        .filter(|&card| !(all_card && card == 0))
        .collect();
    let rendered: BTreeSet<u32> = plan_layers.iter().copied().collect();
    if drawn != rendered || rendered.len() != plan_layers.len() {
        let show = |set: &mut dyn Iterator<Item = &u32>| {
            set.map(u32::to_string).collect::<Vec<_>>().join(", ")
        };
        out.push(G4aDisagreement {
            kind: G4aDisagreementKind::LayerCount,
            layer: None,
            channel: None,
            reference: None,
            tableau: Some(format!("cards drawn: {}", show(&mut drawn.iter()))),
            rendered: Some(format!("cards drawn: {}", show(&mut plan_layers.iter()))),
        });
    }
    let layers = grammar["layers"].as_array().map_or(&[][..], Vec::as_slice);
    for (j, (layer, &card_index)) in layers.iter().zip(plan_layers).enumerate() {
        let Some(card) = usize::try_from(card_index)
            .ok()
            .and_then(|i| spec.marks.get(i))
        else {
            continue;
        };
        let mark = report_mark(layer["mark"].as_str().unwrap_or_default());
        if mark != card.primitive_type {
            out.push(G4aDisagreement {
                kind: G4aDisagreementKind::MarkType,
                layer: Some(card_index),
                channel: None,
                reference: None,
                tableau: Some(card.primitive_type.clone()),
                rendered: Some(mark.to_owned()),
            });
        }
        let mut reported: BTreeMap<String, Vec<Key>> = BTreeMap::new();
        for encoding in &card.encodings {
            if let Some(field) = &encoding.field {
                reported
                    .entry(report_channel(&encoding.channel).to_owned())
                    .or_default()
                    .push(Key::reported(field));
            }
        }
        let mut bound: BTreeMap<String, Vec<Key>> = BTreeMap::new();
        for binding in layer["encodings"].as_array().into_iter().flatten() {
            let channel = binding["channel"].as_str().unwrap_or_default();
            if channel == "x" || channel == "y" {
                continue;
            }
            bound
                .entry(report_channel(channel).to_owned())
                .or_default()
                .push(names.key(
                    binding["field"].as_str().unwrap_or_default(),
                    is_continuous(binding),
                ));
        }
        let channels: BTreeSet<&String> = reported.keys().chain(bound.keys()).collect();
        for channel in channels {
            let empty = Vec::new();
            let r = reported.get(channel).unwrap_or(&empty);
            let b = bound.get(channel).unwrap_or(&empty);
            unknown_fields(b, Some(card_index), Some(channel), out);
            for i in 0..r.len().max(b.len()) {
                let kind = match (r.get(i), b.get(i)) {
                    (Some(t), Some(a)) if t.reference != a.reference => {
                        G4aDisagreementKind::ChannelField
                    }
                    (Some(t), Some(a)) if t.continuous != a.continuous => {
                        G4aDisagreementKind::Continuity
                    }
                    (Some(_), None) => G4aDisagreementKind::MissingChannel,
                    (None, Some(_)) => G4aDisagreementKind::ExtraChannel,
                    _ => continue,
                };
                out.push(G4aDisagreement {
                    kind,
                    layer: Some(card_index),
                    channel: Some(channel.clone()),
                    reference: None,
                    tableau: r.get(i).map(Key::show),
                    rendered: b.get(i).map(Key::show),
                });
            }
        }
        if let Some(plan) = planned.layers.iter().find(|l| l.index == card_index) {
            compare_tooltip(names, sheet, plan, layer, out);
            let text_mark = plan.mark == rfm_ir::visual::MarkType::Text;
            // The labels of a mark the workbook draws transparent still show in Tableau (a table
            // of transparent circles labelled with names); a text mark drawn transparent is not
            // judged on being seen, since whether Tableau's own text then shows is not established.
            let unseen = unseen_label(chart, j, text_mark && !transparent_as_written(Some(plan)));
            if compare_label(names, plan, &layer["label"], unseen.as_deref(), out)
                && (plan.label.shown || text_mark)
                && let Some(template) = &plan.label.template
            {
                let base = planned_label_base(&plan.label);
                compare_template_styles(
                    plan.index,
                    template,
                    layer,
                    TemplateStyleCheck {
                        parts_key: "label",
                        styles_key: "labelStyles",
                        base: Some((&base, &layer["labelBase"])),
                        aligns_lines: false,
                        kind: G4aDisagreementKind::LabelText,
                        channel: "label style",
                    },
                    out,
                );
            }
        }
    }
}

/// Why the label of the chart's layer `j` is drawn but not seen: every item of its label marks
/// (`rfm_layer_<j>_<n>_label_marks`; for a text mark, its marks too) is hidden (the probe's
/// `hidden`, read with `seen`). `None` when one of them can be seen, none is drawn, or the
/// snapshot does not say.
fn unseen_label(chart: &Value, j: usize, text_mark: bool) -> Option<String> {
    let prefix = format!("{}{j}_", rfm_layer_prefix());
    let digits = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit());
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    let mut total = 0;
    for layer in chart["layers"].as_array().into_iter().flatten() {
        let Some(rest) = layer["name"].as_str().and_then(|n| n.strip_prefix(&prefix)) else {
            continue;
        };
        let is_label = rest.strip_suffix("_label_marks").is_some_and(digits)
            || (text_mark && rest.strip_suffix("_marks").is_some_and(digits));
        if !is_label {
            continue;
        }
        for item in layer["items"].as_array().into_iter().flatten() {
            total += 1;
            if let Some(kind) = hidden(item) {
                *kinds.entry(kind).or_default() += 1;
            }
        }
    }
    let unseen: usize = kinds.values().sum();
    (total > 0 && unseen == total).then(|| {
        let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{n} {k}")).collect();
        format!(
            "label drawn but not seen: all {total} of its items are hidden ({})",
            kinds.join(", ")
        )
    })
}

/// A piece of mark text as compared: literal text, or the column instance of a field (the name
/// the chart used, when it has none).
#[derive(Debug, PartialEq, Eq)]
enum TextPiece {
    Text(String),
    Field(Result<String, String>),
}

fn push_piece(pieces: &mut Vec<TextPiece>, piece: TextPiece) {
    match (pieces.last_mut(), piece) {
        (_, TextPiece::Text(t)) if t.is_empty() => {}
        (Some(TextPiece::Text(last)), TextPiece::Text(t)) => last.push_str(&t),
        (_, piece) => pieces.push(piece),
    }
}

fn show_pieces(what: &str, pieces: Option<&[TextPiece]>) -> String {
    let Some(pieces) = pieces else {
        return format!("no {what}");
    };
    pieces
        .iter()
        .map(|p| match p {
            TextPiece::Text(t) => Value::String(t.clone()).to_string(),
            TextPiece::Field(Ok(instance)) => format!("<{instance}>"),
            TextPiece::Field(Err(name)) => format!("<{name}?>"),
        })
        .collect()
}

/// The text a chart drew for a layer (`null`: none), as pieces.
fn drawn_pieces(names: &FieldNames<'_>, rendered: &Value) -> Option<Vec<TextPiece>> {
    rendered.as_array().map(|parts| {
        let mut pieces = Vec::new();
        for part in parts {
            let piece = match part {
                Value::String(t) => TextPiece::Text(t.clone()),
                other => {
                    let name = other["field"].as_str().unwrap_or_default();
                    TextPiece::Field(
                        names
                            .instances
                            .get(name)
                            .map(|i| (*i).to_owned())
                            .ok_or_else(|| name.to_owned()),
                    )
                }
            };
            push_piece(&mut pieces, piece);
        }
        pieces
    })
}

/// A workbook template as pieces, or `None` when a part has no place in the app (a field outside
/// the query, or one of Tableau's own values): the app then draws the library's text under an
/// assembler diagnostic, and there is nothing to compare.
fn template_pieces(
    names: &FieldNames<'_>,
    template: &rfm_ir::visual::TextTemplate,
) -> Option<Vec<TextPiece>> {
    use rfm_ir::visual::TemplatePart;
    let known: BTreeSet<&str> = names.instances.values().copied().collect();
    let mut pieces = Vec::new();
    for part in &template.parts {
        let piece = match part {
            TemplatePart::Text { text, .. } => TextPiece::Text(text.clone()),
            TemplatePart::Field { field, .. } if known.contains(field.instance.as_str()) => {
                TextPiece::Field(Ok(field.instance.as_str().to_owned()))
            }
            TemplatePart::Field { .. } | TemplatePart::Placeholder { .. } => return None,
        };
        push_piece(&mut pieces, piece);
    }
    Some(pieces)
}

fn text_disagreement(
    kind: G4aDisagreementKind,
    what: &str,
    layer: u32,
    expected: Option<&[TextPiece]>,
    drawn: Option<&[TextPiece]>,
    out: &mut Vec<G4aDisagreement>,
) {
    if expected != drawn {
        out.push(G4aDisagreement {
            kind,
            layer: Some(layer),
            channel: Some(what.to_owned()),
            reference: None,
            tableau: Some(show_pieces(what, expected)),
            rendered: Some(show_pieces(what, drawn)),
        });
    }
}

/// A layer's tooltip text against the workbook's (Tableau's visual specification does not
/// describe it): a hidden tooltip draws none, and a template whose every part the app can show
/// (literal text and fields of the query) is drawn as written, in the styles the template sets.
/// Tableau's default text lists more fields than the library's, under an assembler diagnostic:
/// not compared.
fn compare_tooltip(
    names: &FieldNames<'_>,
    sheet: &PlannedSheet<'_>,
    plan: &rfm_ir::visual::Layer,
    layer: &Value,
    out: &mut Vec<G4aDisagreement>,
) {
    let shown = plan.tooltip.as_ref().is_none_or(|t| t.shown);
    let template = plan
        .tooltip
        .as_ref()
        .and_then(|t| t.template.as_ref())
        .map(|t| card_tooltip(sheet, plan, t));
    let expected = if shown {
        let Some(template) = template.as_ref() else {
            return;
        };
        let Some(pieces) = template_pieces(names, template) else {
            return;
        };
        Some(pieces)
    } else {
        None
    };
    let drawn = drawn_pieces(names, &layer["tooltip"]);
    let before = out.len();
    text_disagreement(
        G4aDisagreementKind::TooltipText,
        "tooltip",
        plan.index,
        expected.as_deref(),
        drawn.as_deref(),
        out,
    );
    if out.len() == before
        && shown
        && let Some(template) = template.as_ref()
    {
        compare_template_styles(
            plan.index,
            template,
            layer,
            TemplateStyleCheck {
                parts_key: "tooltip",
                styles_key: "tooltipStyles",
                base: None,
                aligns_lines: true,
                kind: G4aDisagreementKind::TooltipText,
                channel: "tooltip style",
            },
            out,
        );
    }
}

/// The tooltip a layer of a map of several layers shows from the text the workbook writes: every
/// pane of such a worksheet holds the same text, and Tableau places each layer's marks by its own
/// fields, so a layer shows a line only when it carries one of the line's fields (bound on the
/// card, on any channel, or on a shelf), as the state layer of a state and city map shows its
/// state line alone. Lines of text and parameters alone stay. Any other worksheet shows the text
/// as written: the cards of a dual axis share the worksheet's rows, and Tableau shows every line
/// on each (a synchronised line and circle whose other lines are table calculations bound on one
/// card only). The other half of this rule is the assembler's `layerTooltipText`
/// (`packages/assembler/src/geo.ts`), which draws a map layer's tooltip by it: the two change
/// together.
fn card_tooltip(
    sheet: &PlannedSheet<'_>,
    card: &rfm_ir::visual::Layer,
    template: &rfm_ir::visual::TextTemplate,
) -> rfm_ir::visual::TextTemplate {
    use rfm_ir::visual::{TemplatePart, TextTemplate};
    let planned = sheet.plan;
    if planned.layers.len() < 2 || !drawn_as_map(sheet) {
        return template.clone();
    }
    let shelves = [&planned.table.rows, &planned.table.columns];
    let carried = |field: &FieldUse| {
        field.field.as_str().starts_with("fld:Parameters/")
            || card.channels.iter().any(|b| b.field.field == field.field)
            || shelves.iter().any(|shelf| {
                shelf.headers.iter().any(|h| h.field.field == field.field)
                    || shelf
                        .slots
                        .iter()
                        .flat_map(|s| &s.axes)
                        .any(|a| a.field.field == field.field)
            })
    };
    // The template's lines, and the line break (with its style) that ends each but the last.
    let mut lines: Vec<Vec<TemplatePart>> = Vec::new();
    let mut line: Vec<TemplatePart> = Vec::new();
    let mut breaks: Vec<TemplatePart> = Vec::new();
    for part in &template.parts {
        let TemplatePart::Text { text, style } = part else {
            line.push(part.clone());
            continue;
        };
        for (i, piece) in text.split('\n').enumerate() {
            if i > 0 {
                breaks.push(TemplatePart::Text {
                    text: "\n".to_owned(),
                    style: style.clone(),
                });
                lines.push(std::mem::take(&mut line));
            }
            if !piece.is_empty() {
                line.push(TemplatePart::Text {
                    text: piece.to_owned(),
                    style: style.clone(),
                });
            }
        }
    }
    lines.push(line);
    let shown = |line: &[TemplatePart]| {
        let fields: Vec<&FieldUse> = line
            .iter()
            .filter_map(|p| match p {
                TemplatePart::Field { field, .. } => Some(field),
                _ => None,
            })
            .collect();
        fields.is_empty() || fields.into_iter().any(carried)
    };
    if lines.iter().all(|l| shown(l)) {
        return template.clone();
    }
    let mut parts: Vec<TemplatePart> = Vec::new();
    let mut push = |part: &TemplatePart| match (parts.last_mut(), part) {
        (
            Some(TemplatePart::Text { text, style }),
            TemplatePart::Text {
                text: more,
                style: same,
            },
        ) if style == same => text.push_str(more),
        _ => parts.push(part.clone()),
    };
    let mut last: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if !shown(line) {
            continue;
        }
        if let Some(brk) = last.and_then(|l| breaks.get(l)) {
            push(brk);
        }
        line.iter().for_each(&mut push);
        last = Some(i);
    }
    TextTemplate { parts }
}

/// The style a workbook template gives one character (or field value) of its text, as far as the
/// app can draw it: a property the template leaves unset, or sets to a value the assembler cannot
/// read (under its diagnostic), is `None` and not compared, except that an unset bold, italic or
/// underline is plain text, as Tableau draws it.
#[derive(Debug, Clone, PartialEq)]
struct PieceStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    font: Option<String>,
    size: Option<f64>,
    color: Option<String>,
    align: Option<&'static str>,
}

impl PieceStyle {
    fn planned(s: &TextStyle, base: Option<&TextStyle>) -> Self {
        Self {
            bold: s.bold.or_else(|| base.and_then(|b| b.bold)) == Some(true),
            italic: s.italic == Some(true),
            underline: s.underline == Some(true),
            font: s
                .font_name
                .as_ref()
                .or_else(|| base.and_then(|b| b.font_name.as_ref()))
                .cloned(),
            size: s
                .font_size
                .as_deref()
                .or_else(|| base.and_then(|b| b.font_size.as_deref()))
                .and_then(|v| v.trim().parse::<f64>().ok()),
            color: s
                .color
                .as_deref()
                .or_else(|| base.and_then(|b| b.color.as_deref()))
                .and_then(|c| {
                    let hex = c.trim().strip_prefix('#')?.to_ascii_lowercase();
                    match hex.len() {
                        6 => Some(format!("#{hex}")),
                        8 if hex.ends_with("ff") => Some(format!("#{}", &hex[..6])),
                        _ => None,
                    }
                }),
            align: match s.alignment.as_deref() {
                Some("0" | "left") => Some("left"),
                Some("1" | "center") => Some("center"),
                Some("2" | "right") => Some("right"),
                _ => None,
            },
        }
    }

    fn drawn(s: &Value, base: Option<&Value>) -> Self {
        let value = |k: &str| {
            let own = &s[k];
            if own.is_null() {
                base.map_or(own, |base| &base[k])
            } else {
                own
            }
        };
        let text = |k: &str| value(k).as_str().map(str::to_owned);
        Self {
            bold: value("bold").as_bool() == Some(true),
            italic: value("italic").as_bool() == Some(true),
            underline: value("underline").as_bool() == Some(true),
            font: text("fontFamily"),
            size: value("fontSize").as_f64(),
            color: text("color").map(|c| c.to_ascii_lowercase()),
            align: match value("align").as_str() {
                Some("left") => Some("left"),
                Some("center") => Some("center"),
                Some("right") => Some("right"),
                _ => None,
            },
        }
    }

    /// Whether `drawn` draws every property this style sets.
    fn drawn_by(&self, drawn: &Self) -> bool {
        fn set<T: PartialEq>(planned: &Option<T>, drawn: &Option<T>) -> bool {
            planned.is_none() || planned == drawn
        }
        self.bold == drawn.bold
            && self.italic == drawn.italic
            && self.underline == drawn.underline
            && set(&self.font, &drawn.font)
            && set(&self.size, &drawn.size)
            && set(&self.color, &drawn.color)
            && set(&self.align, &drawn.align)
    }

    fn show(&self) -> String {
        let mut out = Vec::new();
        for (on, name) in [
            (self.bold, "bold"),
            (self.italic, "italic"),
            (self.underline, "underline"),
        ] {
            if on {
                out.push(name.to_owned());
            }
        }
        if let Some(f) = &self.font {
            out.push(format!("font {f}"));
        }
        if let Some(s) = self.size {
            out.push(format!("{s} pt"));
        }
        if let Some(c) = &self.color {
            out.push(c.clone());
        }
        if let Some(a) = self.align {
            out.push(format!("aligned {a}"));
        }
        if out.is_empty() {
            "plain".to_owned()
        } else {
            out.join(", ")
        }
    }
}

fn planned_label_base(label: &LabelPlan) -> TextStyle {
    let style = label.style.as_ref();
    // The builder's mark_font applies these same weight and size rules.
    TextStyle {
        bold: style
            .and_then(|s| s.font_weight.as_deref())
            .and_then(|w| match w.trim() {
                "bold" => Some(true),
                "normal" => Some(false),
                number => number
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(|v| v >= 600.0),
            }),
        font_name: style.and_then(|s| s.font_family.clone()),
        font_size: style
            .and_then(|s| s.font_size.as_ref())
            .filter(|s| {
                s.trim()
                    .parse::<f64>()
                    .is_ok_and(|v| v.is_finite() && v > 0.0)
            })
            .cloned(),
        color: label.color.clone(),
        ..TextStyle::default()
    }
}

struct TemplateStyleCheck<'a> {
    parts_key: &'static str,
    styles_key: &'static str,
    base: Option<(&'a TextStyle, &'a Value)>,
    aligns_lines: bool,
    kind: G4aDisagreementKind,
    channel: &'static str,
}

// Visible content can surround a newline within one run or across runs.
fn has_visible_line_break(parts: &[TemplatePart]) -> bool {
    let mut visible = false;
    let mut after_break = false;
    for part in parts {
        match part {
            TemplatePart::Text { text, .. } => {
                for c in text.chars() {
                    match c {
                        '\n' => after_break |= visible,
                        c if c.is_whitespace() => {}
                        _ if after_break => return true,
                        _ => visible = true,
                    }
                }
            }
            TemplatePart::Field { .. } if after_break => return true,
            TemplatePart::Field { .. } => visible = true,
            TemplatePart::Placeholder { .. } => {}
        }
    }
    false
}

/// The declared styles against the template's, once its text agrees: each character of literal
/// text, and each field value as one unit, keeps its part's style.
/// Whitespace is skipped, as is a probe that reports no styles.
fn compare_template_styles(
    index: u32,
    template: &rfm_ir::visual::TextTemplate,
    layer: &Value,
    check: TemplateStyleCheck<'_>,
    out: &mut Vec<G4aDisagreement>,
) {
    let (Some(parts), Some(styles)) = (
        layer[check.parts_key].as_array(),
        layer[check.styles_key].as_array(),
    ) else {
        return;
    };
    let (planned_base, declared_base) = check.base.unzip();
    let mut planned: Vec<(String, PieceStyle)> = Vec::new();
    for part in &template.parts {
        match part {
            TemplatePart::Text { text, style } => {
                let style = PieceStyle::planned(style, planned_base);
                planned.extend(
                    text.chars()
                        .filter(|c| !c.is_whitespace())
                        .map(|c| (c.to_string(), style.clone())),
                );
            }
            TemplatePart::Field { field, style } => planned.push((
                format!("<{}>", field.instance.as_str()),
                PieceStyle::planned(style, planned_base),
            )),
            TemplatePart::Placeholder { .. } => return,
        }
    }
    let mut drawn: Vec<PieceStyle> = Vec::new();
    for (part, style) in parts.iter().zip(styles) {
        let style = PieceStyle::drawn(style, declared_base);
        match part {
            Value::String(t) => drawn.extend(
                t.chars()
                    .filter(|c| !c.is_whitespace())
                    .map(|_| style.clone()),
            ),
            _ => drawn.push(style),
        }
    }
    if planned.len() != drawn.len() {
        return;
    }
    if !check.aligns_lines && !has_visible_line_break(&template.parts) {
        for (_, style) in &mut planned {
            style.align = None;
        }
    }
    if let Some(((piece, want), got)) = planned
        .iter()
        .zip(&drawn)
        .find(|((_, want), got)| !want.drawn_by(got))
    {
        out.push(G4aDisagreement {
            kind: check.kind,
            layer: Some(index),
            channel: Some(check.channel.to_owned()),
            reference: None,
            tableau: Some(format!("{piece}: {}", want.show())),
            rendered: Some(format!("{piece}: {}", got.show())),
        });
    }
}

/// A layer's mark label text against the workbook's, as for tooltips: hidden labels draw none
/// (a text mark always draws its text); a template the app can show is drawn as written, styles
/// aside, and an empty one draws none; without a template, Tableau's default is the label
/// fields, one per line. Returns whether the text was compared and agreed.
fn compare_label(
    names: &FieldNames<'_>,
    plan: &rfm_ir::visual::Layer,
    rendered: &Value,
    unseen: Option<&str>,
    out: &mut Vec<G4aDisagreement>,
) -> bool {
    use rfm_ir::visual::{Channel, MarkType};
    let shown = plan.label.shown || plan.mark == MarkType::Text;
    let expected = if !shown {
        None
    } else if let Some(template) = &plan.label.template {
        let Some(pieces) = template_pieces(names, template) else {
            return false;
        };
        (!pieces.is_empty()).then_some(pieces)
    } else {
        let mut pieces = Vec::new();
        for binding in plan.channels.iter().filter(|c| c.channel == Channel::Label) {
            if !pieces.is_empty() {
                push_piece(&mut pieces, TextPiece::Text("\n".to_owned()));
            }
            pieces.push(TextPiece::Field(Ok(binding
                .field
                .instance
                .as_str()
                .to_owned())));
        }
        (!pieces.is_empty()).then_some(pieces)
    };
    // A label of no text draws nothing, as Tableau's empty template does.
    let drawn = drawn_pieces(names, rendered).filter(|p| !p.is_empty());
    // A label Tableau shows that the app draws where no viewer can see it is not shown.
    if let (Some(expected), Some(why)) = (&expected, unseen) {
        out.push(G4aDisagreement {
            kind: G4aDisagreementKind::LabelText,
            layer: Some(plan.index),
            channel: Some("label".to_owned()),
            reference: None,
            tableau: Some(show_pieces("label", Some(expected))),
            rendered: Some(why.to_owned()),
        });
        return false;
    }
    let before = out.len();
    text_disagreement(
        G4aDisagreementKind::LabelText,
        "label",
        plan.index,
        expected.as_deref(),
        drawn.as_deref(),
        out,
    );
    out.len() == before
}

/// The rows bound to each layer's marks against the fixture rows.
///
/// A layer draws every (folded) row once in each pane cell that draws it, except rows whose
/// position on a continuous axis of that cell is null, which no mark can show. A point is a row
/// projected onto the fields the layer uses (discrete shelf fields, then the cell's positions and
/// the layer's channels); values are compared as JSON after normalising numbers to 10 significant
/// digits and dates to ISO 8601 without zone. Where that leaves as many points missing as extra,
/// the points are paired again with fractional measures within G1's tolerance: two sums that
/// differ in their last bits can lie on the two sides of a rounding edge.
#[allow(
    clippy::too_many_arguments,
    reason = "one call site: the worksheet's parts, and its report's disagreements"
)]
fn compare_data(
    input: &AppInput,
    fixture: &Fixture,
    query: &QueryModule,
    sheet: &PlannedSheet<'_>,
    chart: &Value,
    plan_layers: &[u32],
    titles: &BTreeMap<String, String>,
    disagreements: &mut Vec<G4aDisagreement>,
    coordinates: Option<&GeneratedCoordinates>,
) -> Vec<G4aLayerData> {
    let grammar = &chart["grammar"];
    let window: Option<RowWindow> = serde_json::from_value(chart["window"].clone()).ok();
    let mut rows = fixture_rows(fixture, query, sheet, titles);
    let mut padded = padded_fields(fixture, query, sheet);
    let mut not_compared = None;
    if let Some(window) = window {
        match window_rows(input, sheet, query, grammar, window, &rows, disagreements) {
            Ok(keep) => {
                let mut kept = keep.iter();
                rows.retain(|_| kept.next().copied().unwrap_or(false));
                let mut kept = keep.iter();
                padded.retain(|_| kept.next().copied().unwrap_or(false));
            }
            Err(why) => not_compared = Some(why),
        }
    } else {
        whole_rows(input, sheet, grammar, &rows, disagreements);
    }
    let unknown = unknown_point_fields(fixture, query, sheet, titles);
    let spec = sheet.chart.as_ref();
    let grain = spec.and_then(|c| c.grain.as_deref());
    let unattributed = grain.map_or(0, |g| {
        rows.iter()
            .filter(|r| r.get(g).is_none_or(Value::is_null))
            .count()
    });
    let shelf_fields: Vec<&str> = ["rows", "columns"]
        .iter()
        .flat_map(|shelf| grammar[*shelf].as_array().into_iter().flatten())
        .filter(|f| !is_continuous(f))
        .filter_map(|f| f["field"].as_str())
        .collect();
    let layer_count = grammar["layers"].as_array().map_or(0, Vec::len);
    let union = LayerUnion::of_map(sheet, grain, grammar, &rows);
    let unattributed = unattributed + union.as_ref().map_or(0, |u| u.unclaimed(&rows));
    let mut out = Vec::new();
    for (j, &card) in plan_layers.iter().enumerate().take(layer_count) {
        let pane_marks: Vec<&Value> = grammar["panes"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|pane| pane["marks"].as_array().into_iter().flatten())
            .filter(|mark| mark["layer"].as_u64() == u64::try_from(j).ok())
            .collect();
        let mut fields: Vec<&str> = Vec::new();
        for name in shelf_fields.iter().copied().chain(
            pane_marks
                .iter()
                .flat_map(|m| m["encodings"].as_array().into_iter().flatten())
                .filter_map(|b| b["field"].as_str()),
        ) {
            if !fields.contains(&name) {
                fields.push(name);
            }
        }
        // With a grain column a layer draws exactly the rows of its grain, and a line keeps the
        // rows whose position is null as gaps; otherwise a row without a position draws nothing.
        let layer_grain = grain.and_then(|_| spec?.layers.get(j)?.grain);
        let at_grain = |row: &BTreeMap<String, Value>| {
            grain.is_none_or(|g| row.get(g).and_then(Value::as_u64) == layer_grain.map(u64::from))
                && union.as_ref().is_none_or(|u| u.claims(j, row))
        };
        let as_written = transparent_as_written(sheet.plan.layers.iter().find(|l| l.index == card))
            || spec
                .and_then(|c| c.layers.get(j))
                .is_some_and(|l| l.blank_shape);
        let tallied = |fields: &[&str],
                       coordinates: Option<&GeneratedCoordinates>,
                       mut points: Option<&mut [Vec<Vec<Value>>; 2]>| {
            let point = |row: &BTreeMap<String, Value>| {
                let mut values = project(row, fields);
                if let Some(coordinates) = coordinates {
                    values.extend(coordinates.axes.iter().map(|(key, _)| {
                        coordinate_present(row.get(key)).map_or(Value::Null, Value::Bool)
                    }));
                }
                values
            };
            let mut expected: BTreeMap<String, (Vec<Value>, i64)> = BTreeMap::new();
            for mark in &pane_marks {
                let positions: Vec<&str> = mark["encodings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| (b["channel"] == "x" || b["channel"] == "y") && is_continuous(b))
                    .filter_map(|b| b["field"].as_str())
                    .collect();
                let gaps = grain.is_some() && mark["mark"] == "line";
                for row in rows.iter().filter(|r| at_grain(r)) {
                    if !gaps
                        && positions
                            .iter()
                            .any(|p| row.get(*p).is_none_or(Value::is_null))
                    {
                        continue;
                    }
                    tally(&mut expected, point(row), 1);
                    if let Some([theirs, _]) = points.as_deref_mut() {
                        theirs.push(point(row));
                    }
                }
            }
            let prefix = format!("{}{j}_", rfm_layer_prefix());
            let mut drawn = expected.clone();
            let mut rendered_count: u64 = 0;
            let mut hidden_count: u64 = 0;
            for layer in chart["layers"].as_array().into_iter().flatten() {
                let name = layer["name"].as_str().unwrap_or_default();
                let Some(rest) = name.strip_prefix(&prefix) else {
                    continue;
                };
                let is_data_marks = rest
                    .strip_suffix("_marks")
                    .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
                if !is_data_marks {
                    continue;
                }
                for item in layer["items"].as_array().into_iter().flatten() {
                    let Some(datum) = item["datum"].as_object() else {
                        continue;
                    };
                    // A transparent item of a card the workbook draws transparent, by its opacity
                    // or by an image with no visible pixel, is drawn as written.
                    if hidden(item).is_some_and(|kind| !(as_written && kind == "transparent"))
                        || (!as_written
                            && layer["markType"] == "rect"
                            && without_extent(item, &pane_marks))
                    {
                        hidden_count += 1;
                        continue;
                    }
                    rendered_count += 1;
                    let row: BTreeMap<String, Value> =
                        datum.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    tally(&mut drawn, point(&row), -1);
                    if let Some([_, ours]) = points.as_deref_mut() {
                        ours.push(point(&row));
                    }
                }
            }
            (expected, drawn, rendered_count, hidden_count)
        };
        let count = |fields: &[&str], coordinates: Option<&GeneratedCoordinates>| {
            let mut counted = tallied(fields, coordinates, None);
            let surplus = || counted.1.values().map(|(_, n)| *n);
            if surplus().any(|n| n != 0) && surplus().sum::<i64>() == 0 {
                let mut points = [Vec::new(), Vec::new()];
                tallied(fields, coordinates, Some(&mut points));
                let mut measures: Vec<bool> = fields.iter().map(|f| is_measure(query, f)).collect();
                measures.resize(
                    fields.len() + coordinates.map_or(0, |c| c.axes.len()),
                    false,
                );
                if points_pair(&points[0], &points[1], &measures) {
                    for (_, n) in counted.1.values_mut() {
                        *n = 0;
                    }
                }
            }
            counted
        };
        let held_axes = coordinates.filter(|axes| {
            pane_marks.iter().all(|m| m["mark"] == "map")
                && !pane_marks.is_empty()
                && axes.axes.iter().all(|(key, _)| {
                    fields.contains(&key.as_str())
                        && !unknown.contains(key.as_str())
                        && padded.iter().all(|keys| !keys.contains(key))
                        && rows
                            .iter()
                            .all(|row| coordinate_present(row.get(key)).is_some())
                })
                && not_compared.is_none()
                && unattributed == 0
        });
        if let Some(axes) = held_axes {
            fields.retain(|f| !axes.has(f) && !unknown.contains(*f));
        }
        let (mut expected, mut drawn, rendered_count, hidden_count) = count(&fields, held_axes);
        let differs_without_numbers = held_axes.is_some() && drawn.values().any(|(_, n)| *n != 0);
        let coordinate_hold = held_axes.map(|axes| {
            if differs_without_numbers {
                return axes.reason(&format!(
                    "{rendered_count} rendered marks; the remaining comparison found differences"
                ));
            }
            let mut coverage = format!(
                "{rendered_count} marks matched, with {} other fields compared and \
                     coordinate availability checked",
                fields.len()
            );
            let missing: Vec<_> = unknown.iter().map(String::as_str).collect();
            if !missing.is_empty() {
                coverage.push_str(&format!("; no Tableau values for {}", missing.join(", ")));
            }
            axes.reason(&coverage)
        });
        // Fields whose cells on every row this layer draws are layer padding no hover shows (gate
        // G1's layer-null rule): when the points differ, they are compared without them. A field
        // padded on only some of those rows stays compared, so a wrong cell on the others fails.
        let unjudged: Vec<&str> = fields
            .iter()
            .copied()
            .filter(|f| {
                let mut layer_rows = rows
                    .iter()
                    .zip(&padded)
                    .filter(|(row, _)| at_grain(row))
                    .peekable();
                layer_rows.peek().is_some() && layer_rows.all(|(_, keys)| keys.contains(*f))
            })
            .collect();
        let mut left_out = false;
        if held_axes.is_none() && !unjudged.is_empty() && drawn.values().any(|(_, n)| *n != 0) {
            let judged: Vec<&str> = fields
                .iter()
                .copied()
                .filter(|f| !unjudged.contains(f))
                .collect();
            (expected, drawn, _, _) = count(&judged, None);
            left_out = true;
        }
        let expected_count: i64 = expected.values().map(|(_, n)| *n).sum();
        let unknown: Vec<&str> = fields
            .iter()
            .copied()
            .filter(|f| unknown.contains(*f))
            .collect();
        let agree = drawn.values().all(|(_, n)| *n == 0);
        let cause = fixture.unjudged.as_ref().map(|u| u.cause.as_str());
        let (outcome, not_evaluable) = if differs_without_numbers {
            (GateOutcome::Fail, coordinate_hold)
        } else if let Some(why) = coordinate_hold {
            (GateOutcome::NotEvaluable, Some(why))
        } else if let Some(why) = &not_compared {
            (
                GateOutcome::NotEvaluable,
                Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::DataNotCaptured,
                    message: format!(
                        "the points of layer {card} were not compared: the chart draws part of \
                         its rows and {why}"
                    ),
                }),
            )
        } else if unattributed > 0 {
            let message = match &union {
                Some(u) => format!(
                    "the points of layer {card} were not compared: Tableau's rows are the union \
                     of its layers' rows ({}), and {unattributed} of them hold none of any \
                     layer's own fields, so its data does not say which layer draws them",
                    u.evidence(plan_layers)
                ),
                None => format!(
                    "the points of layer {card} were not compared: {unattributed} of Tableau's \
                     rows could not be attributed to one grain of the query, and its data does \
                     not say which layer draws them"
                ),
            };
            (
                GateOutcome::NotEvaluable,
                Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::DataNotCaptured,
                    message,
                }),
            )
        } else if unknown.is_empty() {
            match (agree, left_out, cause) {
                (true, true, Some(cause)) => (
                    GateOutcome::NotEvaluable,
                    Some(AppNotEvaluable {
                        reason: AppNotEvaluableReason::LayerNullUnconfirmed,
                        message: format!(
                            "the points of layer {card} agree on every field but {}, which are \
                             layer padding and were not judged: {cause}",
                            unjudged.join(", ")
                        ),
                    }),
                ),
                (true, _, _) => (GateOutcome::Pass, None),
                (false, _, _) => (GateOutcome::Fail, None),
            }
        } else {
            let message = format!(
                "the points of layer {card} were not compared: the capture does not hold Tableau's \
                 values of {}",
                unknown.join(", ")
            );
            (
                GateOutcome::NotEvaluable,
                Some(AppNotEvaluable {
                    reason: AppNotEvaluableReason::DataNotCaptured,
                    message,
                }),
            )
        };
        out.push(G4aLayerData {
            layer: card,
            outcome,
            not_evaluable,
            fields: fields.iter().map(|f| (*f).to_owned()).collect(),
            expected: u64::try_from(expected_count).unwrap_or_default(),
            rendered: rendered_count,
            hidden: hidden_count,
            missing: listed(&drawn, |n| n > 0),
            extra: listed(&drawn, |n| n < 0),
            window,
        });
    }
    out
}

/// Whether the app draws the worksheet as a map: the assembler gives its chart a map exactly when
/// the plan's rows shelf holds a latitude and its columns shelf a longitude (Tableau's generated
/// coordinates, or the author's of those roles), which is when Tableau draws a map. A map places
/// each layer's marks by that layer's own fields, so its layers may hold different rows and
/// tooltip lines; the cards of any other worksheet of several cards share its rows.
///
/// The gate reads the app's own `chart.map`, not the plan and the model. That is sound only while
/// the assembler's `map::prepare` (`crates/assemble/src/map.rs`) decides from the plan alone. If
/// it declines a worksheet, the strict rule applies, which is safe; if its test widens, this
/// gate's rules widen with it. Change the two together.
fn drawn_as_map(sheet: &SheetModule) -> bool {
    sheet.chart.as_ref().is_some_and(|c| c.map.is_some())
}

/// Tableau's rows of a map of several layers and no grain column, when they are evidently
/// the union of its layers' rows (as a map of a state layer and a city layer reports them): every
/// layer with fields of its own (bound on its pane marks alone: no shelf field, and none another
/// layer binds) has a row where all of them are null while another layer's own field is not,
/// and no row holds the own fields of two layers (each layer's query gave its rows alone).
/// A layer then draws the rows that hold one of its own fields, or every row when it has none of
/// its own. Without that evidence a null is a member like any other (a genuine null member a
/// layer is coloured by, a measure null on some rows of a table of several cards), and every row
/// is expected on every layer, as on every worksheet that is not a map (a dual axis whose cards
/// each draw one measure of the same rows: a row whose measure is null draws no point).
#[derive(Debug)]
struct LayerUnion {
    /// Each grammar layer's own fields.
    own: Vec<Vec<String>>,
    /// Each grammar layer's rows where its own fields are all null and another layer's are not.
    others: Vec<usize>,
}

impl LayerUnion {
    /// The union of a worksheet's rows: only on a map of several layers without a grain column.
    fn of_map(
        sheet: &SheetModule,
        grain: Option<&str>,
        grammar: &Value,
        rows: &[BTreeMap<String, Value>],
    ) -> Option<Self> {
        let layers = grammar["layers"].as_array().map_or(0, Vec::len);
        if grain.is_some() || layers < 2 || !drawn_as_map(sheet) {
            return None;
        }
        Self::of(grammar, rows)
    }

    fn of(grammar: &Value, rows: &[BTreeMap<String, Value>]) -> Option<Self> {
        let layers = grammar["layers"].as_array().map_or(0, Vec::len);
        let shelf: BTreeSet<&str> = ["rows", "columns"]
            .iter()
            .flat_map(|shelf| grammar[*shelf].as_array().into_iter().flatten())
            .filter_map(|f| f["field"].as_str())
            .collect();
        let bound: Vec<BTreeSet<&str>> = (0..layers)
            .map(|j| {
                grammar["panes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|pane| pane["marks"].as_array().into_iter().flatten())
                    .filter(|mark| mark["layer"].as_u64() == u64::try_from(j).ok())
                    .flat_map(|m| m["encodings"].as_array().into_iter().flatten())
                    .filter_map(|b| b["field"].as_str())
                    .filter(|f| !shelf.contains(f))
                    .collect()
            })
            .collect();
        let own: Vec<Vec<String>> = (0..layers)
            .map(|j| {
                bound[j]
                    .iter()
                    .filter(|f| (0..layers).all(|k| k == j || !bound[k].contains(*f)))
                    .map(|f| (*f).to_owned())
                    .collect()
            })
            .collect();
        let held = |row: &BTreeMap<String, Value>, fields: &[String]| {
            fields
                .iter()
                .any(|f| row.get(f).is_some_and(|v| !v.is_null()))
        };
        let others: Vec<usize> = (0..layers)
            .map(|j| {
                rows.iter()
                    .filter(|row| {
                        !held(row, &own[j]) && (0..layers).any(|k| k != j && held(row, &own[k]))
                    })
                    .count()
            })
            .collect();
        let with_own: Vec<usize> = (0..layers).filter(|j| !own[*j].is_empty()).collect();
        let disjoint = rows
            .iter()
            .all(|row| with_own.iter().filter(|j| held(row, &own[**j])).count() < 2);
        (with_own.len() > 1 && with_own.iter().all(|j| others[*j] > 0) && disjoint)
            .then_some(Self { own, others })
    }

    /// Whether grammar layer `layer` draws `row`.
    fn claims(&self, layer: usize, row: &BTreeMap<String, Value>) -> bool {
        self.own.get(layer).is_none_or(|own| {
            own.is_empty() || own.iter().any(|f| row.get(f).is_some_and(|v| !v.is_null()))
        })
    }

    /// The rows no layer draws.
    fn unclaimed(&self, rows: &[BTreeMap<String, Value>]) -> usize {
        rows.iter()
            .filter(|row| (0..self.own.len()).all(|j| !self.claims(j, row)))
            .count()
    }

    /// The evidence, by card: `layer 1 (city): 59 rows hold another layer's own fields and none of its`.
    fn evidence(&self, cards: &[u32]) -> String {
        self.own
            .iter()
            .zip(&self.others)
            .zip(cards)
            .filter(|((own, _), _)| !own.is_empty())
            .map(|((own, n), card)| {
                format!(
                    "layer {card} ({}): {n} rows hold another layer's own fields and none of its",
                    own.join(", ")
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Tableau's row height when the workbook sets none: measured on 79 of 79 tables.
const DEFAULT_ROW_HEIGHT: i64 = 20;
const HEADER_LINE_HEIGHT: i64 = 20;

/// Which of Tableau's rows a chart that draws only part of them must draw, one flag per fixture
/// row, from Tableau's rows and the sheet's plan rather than from what the chart drew; the
/// window the chart reports is checked against the same reference, each difference a
/// [`G4aDisagreementKind::RowWindow`]. The page has just loaded, so the window starts at the
/// first row.
///
/// - A scrolling table (`headers`) shows a run of its row headers (the combinations of the
///   discrete fields on rows) in the sheet's order, as many as the zone's height holds at the
///   row height; its total is the number of combinations in Tableau's rows.
/// - A chart over the mark budget (`rows`) draws the query's first rows, as many as the budget
///   allows at its marks per row; its total is the number of Tableau's rows.
///
/// A reported count within one row of the reference is taken as it is (the zone's chrome is
/// estimated); otherwise the reference's rows are expected.
///
/// # Errors
///
/// Why the rows in view are not known: the sheet orders a row header in a way the gate does not
/// reproduce.
fn window_rows(
    input: &AppInput,
    sheet: &PlannedSheet<'_>,
    query: &QueryModule,
    grammar: &Value,
    window: RowWindow,
    rows: &[BTreeMap<String, Value>],
    out: &mut Vec<G4aDisagreement>,
) -> Result<Vec<bool>, String> {
    let mut differ =
        |what: &str, tableau: String, rendered: u64| out.push(row_window(what, tableau, rendered));
    let (of, total) = match window.by {
        RowWindowBy::Rows => ((0..rows.len()).collect::<Vec<_>>(), rows.len()),
        RowWindowBy::Headers => {
            let fields: Vec<&str> = grammar["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| !is_continuous(f))
                .filter_map(|f| f["field"].as_str())
                .collect();
            header_order(sheet, query, &fields, rows)?
        }
    };
    if window.total != to_u64(total) {
        differ("total", total.to_string(), window.total);
    }
    if window.first != 0 {
        differ("first", "0".to_owned(), window.first);
    }
    let expected = match window.by {
        RowWindowBy::Rows => Some(budget_rows(sheet).min(total)),
        RowWindowBy::Headers => held_rows(input, sheet).map(|held| held.min(total)),
    };
    let shown = usize::try_from(window.shown).unwrap_or(usize::MAX);
    let shown = match expected {
        Some(expected)
            if shown.abs_diff(expected) > usize::from(window.by == RowWindowBy::Headers) =>
        {
            let at = match window.by {
                RowWindowBy::Rows => format!("{expected} (the first rows within the mark budget)"),
                RowWindowBy::Headers => {
                    format!("{expected} (the rows the zone's height holds, within one)")
                }
            };
            differ("shown", at, window.shown);
            expected
        }
        _ if total > 0 && shown == 0 => {
            differ("shown", "at least 1".to_owned(), window.shown);
            1
        }
        _ => shown.min(total),
    };
    Ok(of.into_iter().map(|i| i < shown).collect())
}

/// Checks that a chart reporting no window may draw all of Tableau's `rows`, against the same
/// reference as [`window_rows`]: a scrolling table whose row headers the zone holds (within one
/// row), and a chart whose rows are within the mark budget. Otherwise the chart should have drawn
/// part of them, and each difference is a [`G4aDisagreementKind::RowWindow`] on `shown`.
fn whole_rows(
    input: &AppInput,
    sheet: &PlannedSheet<'_>,
    grammar: &Value,
    rows: &[BTreeMap<String, Value>],
    out: &mut Vec<G4aDisagreement>,
) {
    if sheet.scrolls_rows {
        let fields: Vec<&str> = grammar["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| !is_continuous(f))
            .filter_map(|f| f["field"].as_str())
            .collect();
        let headers: BTreeSet<Vec<String>> = rows
            .iter()
            .map(|row| {
                fields
                    .iter()
                    .map(|f| canonical(row.get(*f).unwrap_or(&Value::Null)))
                    .collect()
            })
            .collect();
        if let Some(held) = held_rows(input, sheet)
            && headers.len() > held + 1
        {
            out.push(row_window(
                "shown",
                format!("{held} (the rows the zone's height holds, within one)"),
                to_u64(headers.len()),
            ));
        }
    } else if rows.len() > budget_rows(sheet) {
        out.push(row_window(
            "shown",
            format!(
                "{} (the first rows within the mark budget)",
                budget_rows(sheet)
            ),
            to_u64(rows.len()),
        ));
    }
}

/// How many of the query's rows a chart draws within the mark budget, at its marks per row.
fn budget_rows(sheet: &SheetModule) -> usize {
    let marks = sheet.chart.as_ref().map_or(1, |c| {
        if c.grain.is_some() {
            1
        } else {
            c.layers.len().max(1)
        }
    });
    (rfm_ir::app::MARK_BUDGET / marks).max(1)
}

fn row_window(what: &str, tableau: String, rendered: u64) -> G4aDisagreement {
    G4aDisagreement {
        kind: G4aDisagreementKind::RowWindow,
        layer: None,
        channel: Some(what.to_owned()),
        reference: None,
        tableau: Some(tableau),
        rendered: Some(rendered.to_string()),
    }
}

fn to_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// The row headers of a table in the sheet's order: for each row, the index of its combination
/// of the `fields` (outer to inner), and the number of combinations. Each field's members are in
/// the order the assembly input gives its header (a manual order, the weekdays from the data
/// source's first day), Measure Names in its members' order, a numeric field in data source
/// order by value, else in the order of Tableau's rows as the query returns them.
///
/// # Errors
///
/// The sheet orders a field alphabetically or by another field: the rows Tableau shows first
/// are not known to the gate.
fn header_order(
    sheet: &PlannedSheet<'_>,
    query: &QueryModule,
    fields: &[&str],
    rows: &[BTreeMap<String, Value>],
) -> Result<(Vec<usize>, usize), String> {
    use rfm_ir::visual::Ordering;
    let spec = sheet.chart.as_ref();
    let mut ranks: Vec<BTreeMap<String, usize>> = Vec::with_capacity(fields.len());
    for &name in fields {
        let instance = query
            .fields
            .iter()
            .find(|f| f.key == name)
            .map(|f| &f.instance);
        let order =
            instance.and_then(|i| sheet.plan.orders.iter().find(|o| o.field.instance == *i));
        if let Some(order) = order
            && matches!(
                order.order,
                Ordering::Alphabetic { .. } | Ordering::ByField { .. }
            )
        {
            return Err(format!(
                "Tableau orders the row header `{name}` {}, which the gate does not reproduce",
                if matches!(order.order, Ordering::Alphabetic { .. }) {
                    "alphabetically"
                } else {
                    "by another field"
                }
            ));
        }
        let header = spec.and_then(|c| c.headers.iter().find(|h| h.field == name));
        let last: Vec<String> = header
            .and_then(|h| h.order_last.as_ref())
            .map(|members| members.iter().map(canonical).collect())
            .unwrap_or_default();
        let listed: Vec<String> = match header.and_then(|h| h.order.as_ref()) {
            Some(members) => members.iter().map(canonical).collect(),
            None if name == MEASURE_NAMES => spec
                .and_then(|c| c.measure_values.as_ref())
                .map(|mv| {
                    mv.members
                        .iter()
                        .map(|m| canonical(&Value::String(m.title.clone())))
                        .collect()
                })
                .unwrap_or_default(),
            None => numeric_members(rows, name, order.map(|o| &o.order)),
        };
        let mut rank = BTreeMap::new();
        let others = rows
            .iter()
            .map(|r| canonical(r.get(name).unwrap_or(&Value::Null)))
            .filter(|m| !last.contains(m));
        for member in listed.into_iter().chain(others).chain(last.iter().cloned()) {
            let next = rank.len();
            rank.entry(member).or_insert(next);
        }
        ranks.push(rank);
    }
    let tuples: Vec<Vec<usize>> = rows
        .iter()
        .map(|row| {
            fields
                .iter()
                .zip(&ranks)
                .map(|(name, rank)| rank[&canonical(row.get(*name).unwrap_or(&Value::Null))])
                .collect()
        })
        .collect();
    let combinations: BTreeSet<&Vec<usize>> = tuples.iter().collect();
    let index: BTreeMap<&Vec<usize>, usize> = combinations
        .iter()
        .enumerate()
        .map(|(i, t)| (*t, i))
        .collect();
    Ok((
        tuples.iter().map(|t| index[t]).collect(),
        combinations.len(),
    ))
}

/// A numeric row header's members in data source order (ascending by value, or its reverse),
/// which Tableau's rows do not follow: they come in Tableau's own order, and a first outer
/// member that holds only some of the inner members would rank those first. Empty when the
/// field is ordered otherwise or holds a member that is not a number; members with no value
/// then follow in the order of Tableau's rows.
fn numeric_members(
    rows: &[BTreeMap<String, Value>],
    name: &str,
    order: Option<&rfm_ir::visual::Ordering>,
) -> Vec<String> {
    use rfm_ir::visual::Ordering;
    let descending = match order {
        None => false,
        Some(Ordering::DataSource { direction }) => !direction.is_ascending(),
        Some(_) => return Vec::new(),
    };
    let mut members = Vec::new();
    for row in rows {
        match row.get(name).unwrap_or(&Value::Null) {
            Value::Null => {}
            value => match value.as_f64() {
                Some(n) => members.push((n, canonical(value))),
                None => return Vec::new(),
            },
        }
    }
    members.sort_by(|a, b| a.0.total_cmp(&b.0));
    if descending {
        members.reverse();
    }
    members.dedup_by(|a, b| a.1 == b.1);
    members.into_iter().map(|(_, m)| m).collect()
}

/// How many rows of a table the zone that shows `sheet` holds: its height inside the frame, less
/// a line for each visible column header level, two for the axes on columns and one for the
/// title where the zone draws it, at the estimated chrome line height. Counts the partial row
/// along the bottom, at the workbook's row height or the measured default. Uses the first page
/// showing the sheet, whose chart the probe reports. `None` when no page shows the sheet.
fn held_rows(input: &AppInput, sheet: &PlannedSheet<'_>) -> Option<usize> {
    let zone = input
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .find(|z| matches!(&z.content, ZoneRender::Sheet { sheet: s, .. } if *s == sheet.id))?;
    let frame = &zone.frame;
    let height = zone.rect.height
        - frame.margin.top
        - frame.margin.bottom
        - frame.padding.top
        - frame.padding.bottom
        - 2 * frame.border.as_ref().map_or(0, |b| b.width);
    let columns = &sheet.plan.table.columns;
    let chrome = columns.headers.iter().filter(|h| h.visible).count()
        + if columns
            .slots
            .iter()
            .flat_map(|s| &s.axes)
            .any(|a| a.visible)
        {
            2
        } else {
            0
        }
        + usize::from(
            sheet.chart.as_ref().is_some_and(|c| c.title.is_some())
                && !matches!(zone.content, ZoneRender::Sheet { untitled: true, .. }),
        );
    let chrome = i64::try_from(chrome)
        .unwrap_or(i64::MAX)
        .saturating_mul(HEADER_LINE_HEIGHT);
    let available = height.saturating_sub(chrome).max(1);
    // The assembler emits unpivoted Measure Names, so each row header takes one line.
    let row_height = sheet.row_height.map_or(DEFAULT_ROW_HEIGHT, i64::from);
    let shown = (available - 1).checked_div(row_height)? + 1;
    Some(usize::try_from(shown).unwrap_or(usize::MAX))
}

/// The point fields (as the chart names them) whose values Tableau's rows do not hold. Measure
/// Names is unknown when a member in the rows has no name in the capture.
fn unknown_point_fields(
    fixture: &Fixture,
    query: &QueryModule,
    sheet: &SheetModule,
    titles: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = query
        .fields
        .iter()
        .filter(|f| !fixture.knows(&f.column))
        .map(|f| f.key.clone())
        .collect();
    if let Some(mv) = sheet.chart.as_ref().and_then(|c| c.measure_values.as_ref()) {
        let names = fixture
            .columns
            .iter()
            .position(|c| *c == column_of(query, &mv.names));
        let untitled = names.is_none_or(|i| {
            fixture.rows.iter().any(|row| {
                row.get(i)
                    .and_then(Value::as_str)
                    .is_some_and(|key| !titles.contains_key(key))
            })
        });
        if untitled || out.contains(&mv.names) {
            out.insert(MEASURE_NAMES.to_owned());
        }
        if mv.values.as_ref().is_some_and(|v| out.contains(v)) {
            out.insert(MEASURE_VALUES.to_owned());
        }
    }
    out
}

/// The field names the library gives Measure Names and Measure Values in a chart's rows.
const MEASURE_NAMES: &str = ":Measure Names";
const MEASURE_VALUES: &str = ":Measure Values";

fn column_of<'q>(query: &'q QueryModule, key: &str) -> &'q str {
    query
        .fields
        .iter()
        .find(|f| f.key == key)
        .map_or("", |f| f.column.as_str())
}

/// Tableau's name for each member of Measure Names, by its value in the rows: the formatted
/// value Tableau's captured data shows beside it. Empty when the worksheet's data has no
/// Measure Names column.
fn member_titles(capture: Option<&OracleCapture>, worksheet: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let data = capture
        .into_iter()
        .flat_map(|c| c.scenarios.iter())
        .flat_map(|s| s.sheets.iter())
        .flat_map(|s| s.worksheets.iter())
        .filter(|w| w.name == worksheet)
        .filter_map(|w| w.data.captured());
    for data in data {
        let Some(i) = data.columns.iter().position(|c| {
            c.field_id
                .as_deref()
                .is_some_and(|id| id.ends_with(".[:Measure Names]"))
        }) else {
            continue;
        };
        for cell in data.rows.iter().filter_map(|row| row.get(i)) {
            if let NativeValue::String(key) = &cell.value {
                out.entry(key.clone())
                    .or_insert_with(|| cell.formatted.clone());
            }
        }
    }
    out
}

const fn rfm_layer_prefix() -> &'static str {
    "rfm_layer_"
}

/// Why a viewer cannot see a drawn item (the probe's `hidden`, read with `seen`: "transparent",
/// "covered", or "clipped" for a map mark judged by a label drawn outside the chart); `None` when
/// it can, or when the snapshot does not say. Read as a plain string: any reason is hidden.
pub(crate) fn hidden(item: &Value) -> Option<&str> {
    item["hidden"].as_str()
}

/// Whether a drawn bar or tick has no thickness, or no length for a value that is not zero: nothing
/// of it can be seen, where Tableau draws it. A bar of the value zero has no length in Tableau too.
fn without_extent(item: &Value, marks: &[&Value]) -> bool {
    [("x", "width"), ("y", "height")]
        .iter()
        .any(|(axis, side)| {
            item["bounds"][side].as_f64() == Some(0.0)
                && !marks
                    .iter()
                    .flat_map(|m| m["encodings"].as_array().into_iter().flatten())
                    .filter(|b| {
                        (b["channel"] == *axis || b["channel"] == "size") && is_continuous(b)
                    })
                    .filter_map(|b| b["field"].as_str())
                    .any(|f| item["datum"][f].as_f64() == Some(0.0))
        })
}

/// The items of a drawn layer a viewer can see (all of them when the snapshot does not say).
pub(crate) fn seen_items(items: &[Value]) -> impl Iterator<Item = &Value> {
    seen_as_written(items, false)
}

/// The items of a drawn layer that count as drawn: those a viewer can see and, when the workbook
/// itself draws them fully transparent (`transparent_as_written`), the transparent ones too:
/// Tableau's marks are as unseen as the app's. A covered item never counts.
pub(crate) fn seen_as_written(
    items: &[Value],
    transparent_as_written: bool,
) -> impl Iterator<Item = &Value> {
    items.iter().filter(move |item| match hidden(item) {
        None => true,
        Some(kind) => transparent_as_written && kind == "transparent",
    })
}

/// Whether the workbook draws a marks card's marks fully transparent (its colour's opacity
/// written as 0, a common way to place labels or a hit target where no mark shows).
fn transparent_as_written(plan: Option<&rfm_ir::visual::Layer>) -> bool {
    plan.and_then(|p| p.color.as_ref()?.opacity.as_deref())
        .and_then(|o| o.trim().parse::<f64>().ok())
        .is_some_and(|o| o <= 0.0)
}

fn tally(counts: &mut BTreeMap<String, (Vec<Value>, i64)>, point: Vec<Value>, by: i64) {
    let key = point
        .iter()
        .map(canonical)
        .collect::<Vec<_>>()
        .join("\u{1f}");
    counts.entry(key).or_insert_with(|| (point, 0)).1 += by;
}

fn listed(
    counts: &BTreeMap<String, (Vec<Value>, i64)>,
    keep: impl Fn(i64) -> bool,
) -> Vec<Vec<Value>> {
    counts
        .values()
        .filter(|(_, n)| keep(*n))
        .take(LISTED_POINTS)
        .map(|(point, _)| point.clone())
        .collect()
}

fn project(row: &BTreeMap<String, Value>, fields: &[&str]) -> Vec<Value> {
    fields
        .iter()
        .map(|f| row.get(*f).cloned().unwrap_or(Value::Null))
        .collect()
}

/// Per fixture row, the keys of the query's fields whose cell in it no gate judges (the fixture's
/// `unjudged`: layer padding no hover shows, by gate G1's layer-null rule). A row whose Measure
/// Values cell is padding has the derived Measure Values key too ([`fixture_rows`]).
fn padded_fields(
    fixture: &Fixture,
    query: &QueryModule,
    sheet: &SheetModule,
) -> Vec<BTreeSet<String>> {
    let mut out = vec![BTreeSet::new(); fixture.rows.len()];
    for field in &query.fields {
        for &row in fixture.unjudged_rows(&field.column) {
            if let Some(keys) = out.get_mut(row) {
                keys.insert(field.key.clone());
            }
        }
    }
    if let Some(values) = sheet
        .chart
        .as_ref()
        .and_then(|c| c.measure_values.as_ref())
        .and_then(|mv| mv.values.as_deref())
    {
        for keys in out.iter_mut().filter(|keys| keys.contains(values)) {
            keys.insert(MEASURE_VALUES.to_owned());
        }
    }
    out
}

/// The fixture rows of a query keyed by field key. With Measure Values each row (one per member,
/// as Tableau's data has them) also carries Measure Names, as Tableau names the member, and
/// Measure Values, as the library's chart rows do.
fn fixture_rows(
    fixture: &Fixture,
    query: &QueryModule,
    sheet: &SheetModule,
    titles: &BTreeMap<String, String>,
) -> Vec<BTreeMap<String, Value>> {
    let rows: Vec<BTreeMap<String, Value>> = fixture
        .rows
        .iter()
        .map(|row| {
            query
                .fields
                .iter()
                .filter_map(|field| {
                    let index = fixture.columns.iter().position(|c| *c == field.column)?;
                    Some((
                        field.key.clone(),
                        row.get(index).cloned().unwrap_or(Value::Null),
                    ))
                })
                .collect()
        })
        .collect();
    let Some(mv) = sheet.chart.as_ref().and_then(|c| c.measure_values.as_ref()) else {
        return rows;
    };
    rows.into_iter()
        .map(|mut row| {
            let title = row
                .get(&mv.names)
                .and_then(Value::as_str)
                .and_then(|key| titles.get(key))
                .map_or(Value::Null, |t| Value::String(t.clone()));
            let value = match &mv.values {
                Some(values) if !title.is_null() => row.get(values).cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            };
            row.insert(MEASURE_NAMES.to_owned(), title);
            row.insert(MEASURE_VALUES.to_owned(), value);
            row
        })
        .collect()
}

/// Whether a point's field holds a measure's numbers.
fn is_measure(query: &QueryModule, key: &str) -> bool {
    let number = |f: &QueryField| {
        f.role == QueryFieldRole::Measure && f.value_type == QueryFieldType::Number
    };
    key == MEASURE_VALUES || query.fields.iter().any(|f| f.key == key && number(f))
}

/// Whether two bags of drawn points are one table under G1's rule: the numbers of a `measures`
/// column within the default tolerance where one of them has a fraction, every other cell by its
/// [`canonical`] text.
fn points_pair(theirs: &[Vec<Value>], ours: &[Vec<Value>], measures: &[bool]) -> bool {
    let broken = |i: usize| {
        let mut cells = theirs.iter().chain(ours).filter_map(|p| p[i].as_f64());
        measures[i] && cells.any(|x| x.fract() != 0.0)
    };
    let near: Vec<bool> = (0..measures.len()).map(broken).collect();
    let cell = |(cell, near): (&Value, &bool)| match cell.as_f64() {
        Some(x) if *near => Cell::Real(x),
        _ => Cell::Text(canonical(cell)),
    };
    let rows = |points: &[Vec<Value>]| -> Vec<Vec<Cell>> {
        let row = |p: &Vec<Value>| p.iter().zip(&near).map(cell).collect();
        points.iter().map(row).collect()
    };
    let column = |(i, near): (usize, &bool)| Column {
        field_name: i.to_string(),
        field_id: None,
        data_type: if *near { "float" } else { "string" }.to_owned(),
    };
    let oracle = OracleTable {
        columns: near.iter().enumerate().map(column).collect(),
        rows: rows(theirs),
    };
    let names = || (0..near.len()).map(|i| i.to_string());
    let candidate = CandidateTable {
        columns: names().map(CandidateColumn::new).collect(),
        rows: rows(ours),
    };
    let mapping = ColumnMapping::new(names().map(|n| ColumnRule::new(n.clone(), n)).collect());
    let options = G1Options::default();
    compare_tables("", "", &oracle, &candidate, &mapping, &options).outcome == GateOutcome::Pass
}

/// A value as compared: numbers to 10 significant digits, ISO dates without zone or zero
/// fraction, everything else as JSON.
fn canonical(value: &Value) -> String {
    match value {
        Value::Number(n) => n.as_f64().map_or_else(
            || n.to_string(),
            |x| {
                if x == 0.0 {
                    "0".to_owned()
                } else {
                    format!("{x:.9e}")
                }
            },
        ),
        Value::String(s) => canonical_date(s).unwrap_or_else(|| value.to_string()),
        other => other.to_string(),
    }
}

fn canonical_date(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let is_date = bytes.len() >= 10
        && bytes[..10].iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !is_date {
        return None;
    }
    if bytes.len() == 10 {
        return Some(format!("{text}T00:00:00"));
    }
    if bytes[10] != b'T' {
        return None;
    }
    let mut rest = text.strip_suffix('Z').unwrap_or(text);
    if let Some((whole, fraction)) = rest.split_once('.')
        && fraction.chars().all(|c| c == '0')
    {
        rest = whole;
    }
    Some(rest.to_owned())
}

// ---- shared --------------------------------------------------------------------------------------

fn no_layout_plan(kind: &str, name: &str) -> AppNotEvaluable {
    AppNotEvaluable {
        reason: AppNotEvaluableReason::NoLayoutPlan,
        message: format!("{kind} {name:?} has no layout plan"),
    }
}

struct PlannedSheet<'a> {
    module: &'a SheetModule,
    plan: &'a WorksheetPlan,
}

impl std::ops::Deref for PlannedSheet<'_> {
    type Target = SheetModule;

    fn deref(&self) -> &SheetModule {
        self.module
    }
}

fn no_render(message: &str) -> AppNotEvaluable {
    AppNotEvaluable {
        reason: AppNotEvaluableReason::NoRender,
        message: message.to_owned(),
    }
}

/// Why a page read before it settled is not judged: what was still pending when the settle
/// timeout passed (the charts still drawing, and the queries a component asked for and had no
/// answer to, as the run names them), and the earlier attempts discarded, if any. Its legends,
/// zones and charts may be those of a query not yet answered.
fn unsettled(rendered: &DashboardRender) -> String {
    let mut pending: Vec<&str> = rendered.snapshot["charts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["status"] == "pending")
        .filter_map(|c| c["id"].as_str())
        .collect();
    for query in &rendered.pending {
        if !pending.contains(&query.as_str()) {
            pending.push(query);
        }
    }
    let mut message = if !pending.is_empty() {
        let also = if rendered.unsettled.is_empty() {
            String::new()
        } else {
            format!(" ({})", rendered.unsettled.join("; "))
        };
        format!(
            "the page did not settle before the timeout: the queries of {} were still pending{also}, \
             so what it showed was not judged",
            pending.join(", ")
        )
    } else if !rendered.unsettled.is_empty() {
        format!(
            "the page did not settle before the timeout ({}): what it showed was not judged",
            rendered.unsettled.join("; ")
        )
    } else {
        "the page did not settle before the timeout (its fonts were loading or its zones still \
         moving): what it showed was not judged"
            .to_owned()
    };
    if !rendered.retried.is_empty() {
        message.push_str(&format!(
            " (it was opened again in a new tab {} time(s) first: {})",
            rendered.retried.len(),
            rendered.retried.join("; ")
        ));
    }
    message.push_str(&waited(&rendered.timing));
    message
}

/// How long an unsettled page was waited for, and how loaded the machine was meanwhile.
fn waited(timing: &RenderTiming) -> String {
    let seconds = |ms: u64| std::time::Duration::from_millis(ms).as_secs_f64();
    let end = if timing.capped {
        "the overall cap was reached while it still progressed".to_owned()
    } else {
        format!("{:.0} s without progress", seconds(timing.stalled_ms))
    };
    let load = timing.cpu.map_or_else(
        || "machine load not measured".to_owned(),
        |cpu| cpu.to_string(),
    );
    format!(
        "; waited {:.0} s over {} reads, {end}; {load}",
        seconds(timing.settle_ms),
        timing.reads
    )
}

/// A page read before it settled, as a reason not to judge what it showed.
fn not_settled(rendered: &DashboardRender) -> AppNotEvaluable {
    AppNotEvaluable {
        reason: AppNotEvaluableReason::NotSettled,
        message: unsettled(rendered),
    }
}

/// The outcome over items: fail when any fails, pass when all pass, otherwise not evaluable with
/// the first reason a not-evaluable item gives, preferring other reasons over a missing plan.
/// When there are no items, not evaluable with `empty`.
pub fn combine<'a>(
    items: impl Iterator<Item = (GateOutcome, Option<&'a AppNotEvaluable>)>,
    empty: &str,
) -> (GateOutcome, Option<AppNotEvaluable>) {
    let mut any = false;
    let mut failed = false;
    let mut first_reason: Option<&AppNotEvaluable> = None;
    let mut all_pass = true;
    for (outcome, reason) in items {
        any = true;
        match outcome {
            GateOutcome::Fail => failed = true,
            GateOutcome::Pass => {}
            GateOutcome::NotEvaluable => {
                all_pass = false;
                if let Some(reason) = reason
                    && first_reason.is_none_or(|first| {
                        first.reason == AppNotEvaluableReason::NoLayoutPlan
                            && reason.reason != AppNotEvaluableReason::NoLayoutPlan
                    })
                {
                    first_reason = Some(reason);
                }
            }
        }
    }
    if !any {
        return (
            GateOutcome::NotEvaluable,
            Some(AppNotEvaluable {
                reason: AppNotEvaluableReason::NoReference,
                message: empty.to_owned(),
            }),
        );
    }
    if failed {
        (GateOutcome::Fail, None)
    } else if all_pass {
        (GateOutcome::Pass, None)
    } else {
        (GateOutcome::NotEvaluable, first_reason.cloned())
    }
}

#[cfg(test)]
mod tests;
