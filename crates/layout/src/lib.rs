//! Layout planner: the rectangle of every dashboard zone, in CSS pixels.
//!
//! [`plan`] turns each dashboard of a workbook into a [`DashboardPlan`]: the size it is drawn
//! at and every zone (worksheets, text, images, controls, legends, buttons, blanks and the
//! layout containers around them) with its rectangle relative to the dashboard, its decoration,
//! what it shows and whether it is shown. Findings are diagnostics with `LAY` codes
//! ([`codes::CODES`]); [`compare`] measures a plan against what Tableau drew (an oracle
//! capture).
//!
//! # How Tableau stores zone geometry
//!
//! The rules below were derived from, and are checked against, the rectangles Tableau reports
//! for every dashboard object of the sample corpus.
//!
//! - **Units.** A zone's `x`, `y`, `w` and `h` are integers in layout units: the dashboard spans
//!   0 to 100000 on each axis, whatever its size in pixels. The origin is the dashboard's
//!   top-left corner and every zone, nested or floating, is stored in that one frame.
//! - **Outer rectangle.** The stored rectangle is the zone's outer rectangle, margins included;
//!   it is also the rectangle Tableau's API reports for the object.
//! - **Rounding.** At the size the coordinates were authored for, each pixel edge is the stored
//!   edge scaled and rounded half up (`(units × size + 50000) div 100000`), and a width or
//!   height is the difference of its two rounded edges. Adjacent zones therefore share edges
//!   exactly, at any size. This reproduces Tableau's rectangles for fixed-size dashboards.
//! - **Content box.** A zone's content box is its outer rectangle less its margin, then its
//!   border (counted only when `border-style` is set and not `none`), then its padding.
//!   `margin` and `padding` set all four sides; `margin-top` and the like override one side.
//! - **Tiled root (`layout-basic`).** Children are positioned freely. When the dashboard is
//!   resized they keep their stored position and size as a proportion of the root's content
//!   box. Fixed-size dashboards store children inside the root's insets; automatic dashboards
//!   store them relative to the content box (a child touches the root's edge on a side that has
//!   a margin), and the planner detects which.
//! - **Layout containers (`layout-flow`).** Children are stacked along the container's
//!   direction and fill it across. A child with `is-fixed` gets its `fixed-size` (which
//!   excludes its margins) plus its margins along the axis; `fixed-size` without `is-fixed` is
//!   a remembered size and is ignored. The other children share what is left in proportion to
//!   their stored extents. When fixed children need more room than there is, Tableau shrinks
//!   them; the planner shrinks them in proportion and says so. When the children's stored
//!   extents add up to less than the container (a container with empty space at its end), the
//!   children keep their own sizes, stacked from the start: their stored extents are dashboard
//!   units, scaled by the dashboard's size (not the container's).
//! - **Content-sized controls.** Tableau draws a drop-down filter control in a vertical layout
//!   container at least as tall as its content (title line and drop-down), whatever its stored
//!   height, and moves the zones below it down. The planner raises such a control to an
//!   estimated natural height (see below) when the container has room.
//! - **Floating zones** are the top-level zones after the tiled root. They are placed at their
//!   stored rectangle and drawn above the tiled tree, in document order.
//!
//! # Sizes
//!
//! A fixed-size dashboard is planned at its size, from the stored coordinates
//! ([`GeometrySource::Stored`]). A dashboard that is automatic or range-sized is planned at
//! [`Options::target`] (clamped to the range), or at [`DEFAULT_SIZE`] without one, by the rules
//! above ([`GeometrySource::Solved`]); its floating zones are scaled with the dashboard, an
//! estimate ([`GeometrySource::Estimated`]).
//!
//! # What the file does not determine
//!
//! - Tableau sizes filter controls, parameter controls and legends inside layout containers to
//!   their content, which depends on fonts and data (`LAY0106`). The plan keeps their stored
//!   size, raised for drop-down filters that are not fixed-size to an estimated natural content
//!   height plus margins: 44 pixels for a multiple-value drop-down, 49 for a single-value one
//!   (measured on Tableau's rendering at default fonts).
//! - A worksheet title's height depends on font metrics; [`TitlePlan::estimated_height`] is
//!   the title font size (15 when unset) times 1.25 for the line, rounded, plus 4 pixels above
//!   and below (`LAY0108`).
//! - Device layouts and stories are recorded, not planned (`LAY0001`, `LAY0002`).

pub mod codes;
pub mod compare;
mod geometry;
pub mod tabs;

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::layout::{
    ButtonStatePlan, CaptionPlan, DashboardPlan, GeometrySource, LayoutPlan, PageKind, PixelSize,
    Rect, SizeBasis, TitlePlan, ZoneContent, ZoneKind, ZonePlan, ZoneVisibility,
};
use rfm_ir::semantic::{FIELD, SemanticModel};
use rfm_ir::workbook::dashboard::{Dashboard, Sizing, Zone};
use rfm_ir::workbook::kind::{DASHBOARD, STORY, WORKSHEET};
use rfm_ir::workbook::reference::{split_bracketed, unbracket};
use rfm_ir::workbook::{FieldRef, FormattedText, SizingMode, Workbook, ZoneType};
use rfm_ir::{Diagnostic, Diagnostics, NodeId};
use serde::{Deserialize, Serialize};

pub use compare::compare;

/// The size a dashboard that is not fixed-size is planned at when no target is given: Tableau's
/// default dashboard size.
pub const DEFAULT_SIZE: PixelSize = PixelSize {
    width: 1000,
    height: 800,
};

/// Default font size of a worksheet title, in pixels.
const DEFAULT_TITLE_FONT: f64 = 15.0;

/// Options of [`plan`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    /// The size to plan dashboards that are not fixed-size at.
    pub target: Option<PixelSize>,
    /// Per-page targets (by dashboard id, or by worksheet id for a worksheet's tab), which take
    /// precedence over [`Options::target`].
    #[serde(default)]
    pub targets: BTreeMap<NodeId, PixelSize>,
    /// How many members each field of a worksheet shows (by worksheet id, then by the field's
    /// reference as Tableau writes it, `[data source].[instance]`), for sizing the legends and
    /// lists of a worksheet's tab; read from a capture ([`compare::members`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<NodeId, BTreeMap<String, usize>>,
}

/// The result of [`plan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Planning {
    /// The plan.
    pub plan: LayoutPlan,
    /// Findings, in a deterministic order.
    pub diagnostics: Diagnostics,
}

/// Plans every dashboard of a workbook.
///
/// Deterministic: the same inputs give the same plan, byte for byte once serialized.
#[must_use]
pub fn plan(workbook: &Workbook, model: &SemanticModel, options: &Options) -> Planning {
    let mut diagnostics = Diagnostics::new();
    let dashboards = workbook
        .dashboards
        .iter()
        .map(|dashboard| {
            Planner {
                workbook,
                model,
                dashboard,
                diagnostics: &mut diagnostics,
            }
            .plan(options)
        })
        .collect::<Vec<_>>();
    let dashboards = dashboards
        .into_iter()
        .chain(tabs::plan(workbook, model, options, &mut diagnostics))
        .collect();
    for story in &workbook.stories {
        diagnostics.push(
            Diagnostic::info(
                codes::STORY_NOT_PLANNED,
                format!(
                    "story with {} point(s) is recorded, not planned",
                    story.points.len()
                ),
            )
            .with_node(story.id.clone())
            .with_location(story.location.clone()),
        );
    }
    Planning {
        plan: LayoutPlan {
            workbook: workbook.id.clone(),
            dashboards,
        },
        diagnostics,
    }
}

/// The size a dashboard is planned at, and whether its stored coordinates apply as they are.
fn planned_size(dashboard: &Dashboard, options: &Options) -> (PixelSize, SizeBasis, bool) {
    let sizing = &dashboard.sizing;
    if sizing.mode == SizingMode::Fixed
        && let (Some(width), Some(height)) = (
            sizing.max_width.or(sizing.min_width),
            sizing.max_height.or(sizing.min_height),
        )
    {
        return (PixelSize { width, height }, SizeBasis::Authored, true);
    }
    let (size, basis) = match options
        .targets
        .get(&dashboard.id)
        .or(options.target.as_ref())
    {
        Some(size) => (*size, SizeBasis::Target),
        None => (DEFAULT_SIZE, SizeBasis::Default),
    };
    (clamp(size, sizing), basis, false)
}

/// Clamps a size to the range a range-sized dashboard allows.
fn clamp(size: PixelSize, sizing: &Sizing) -> PixelSize {
    if sizing.mode != SizingMode::Range {
        return size;
    }
    let bound = |value: i64, min: Option<i64>, max: Option<i64>| {
        let value = min.map_or(value, |min| value.max(min));
        max.filter(|max| *max > 0)
            .map_or(value, |max| value.min(max))
    };
    PixelSize {
        width: bound(size.width, sizing.min_width, sizing.max_width),
        height: bound(size.height, sizing.min_height, sizing.max_height),
    }
}

struct Planner<'a> {
    workbook: &'a Workbook,
    model: &'a SemanticModel,
    dashboard: &'a Dashboard,
    diagnostics: &'a mut Diagnostics,
}

impl Planner<'_> {
    fn plan(mut self, options: &Options) -> DashboardPlan {
        let dashboard = self.dashboard;
        let (size, basis, stored) = planned_size(dashboard, options);
        if !stored {
            let (code, how) = match basis {
                SizeBasis::Default => (codes::DEFAULT_SIZE, "no target size: default"),
                _ => (codes::SOLVED_AT_TARGET, "target"),
            };
            self.diagnostics.push(
                Diagnostic::info(
                    code,
                    format!(
                        "{} dashboard planned at {} size {}x{} by rule",
                        dashboard.sizing.mode.as_xml(),
                        how,
                        size.width,
                        size.height
                    ),
                )
                .with_node(dashboard.id.clone()),
            );
        }
        for layout in &dashboard.device_layouts {
            self.diagnostics.push(
                Diagnostic::info(
                    codes::DEVICE_LAYOUT_NOT_PLANNED,
                    format!(
                        "device layout with {} sizing is recorded, not planned",
                        layout.sizing.mode.as_xml()
                    ),
                )
                .with_node(layout.id.clone())
                .with_location(layout.location.clone()),
            );
        }
        let (placed, notes) = geometry::place(&dashboard.zones, size, stored);
        self.geometry_notes(&notes);
        let toggles = self.toggles();
        let mut zones: Vec<ZonePlan> = Vec::with_capacity(placed.len());
        let mut content_sized = 0_usize;
        let mut titles = 0_usize;
        let bounds = Rect {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };
        for (index, item) in placed.iter().enumerate() {
            let zone = item.zone;
            let parent = item.parent.and_then(|parent| zones.get(parent));
            let decoration = geometry::decoration(zone);
            let kind = self.kind(zone);
            let in_container = parent.is_some_and(|parent| {
                matches!(
                    parent.kind,
                    ZoneKind::HorizontalContainer | ZoneKind::VerticalContainer
                )
            });
            let mut source = item.source;
            if in_container && is_content_sized(&kind) {
                content_sized += 1;
                source = GeometrySource::Estimated;
            }
            let (title, caption) = self.title_and_caption(zone);
            if title.as_ref().is_some_and(|title| title.shown) {
                titles += 1;
            }
            let mut toggled_by: BTreeSet<NodeId> = toggles
                .get(&zone.zone_id.unwrap_or(i64::MIN))
                .cloned()
                .unwrap_or_default();
            if let Some(parent) = parent {
                toggled_by.extend(parent.visibility.toggled_by.iter().cloned());
            }
            let visibility = ZoneVisibility {
                initially_visible: !zone.hidden
                    && parent.is_none_or(|parent| parent.visibility.initially_visible),
                toggled_by: toggled_by.into_iter().collect(),
                hidden: zone.hidden,
            };
            let content = self.content(zone, &kind);
            let outer = clip(item.outer, bounds);
            if outer != item.outer {
                self.diagnostics.push(
                    Diagnostic::info(
                        codes::CLIPPED,
                        "zone extends beyond the dashboard: clipped to it",
                    )
                    .with_node(zone.id.clone()),
                );
            }
            zones.push(ZonePlan {
                id: zone.id.clone(),
                zone_id: zone.zone_id,
                parent: parent.map(|parent| parent.id.clone()),
                kind,
                content,
                outer,
                inner: geometry::inner_rect(outer, &decoration),
                decoration,
                floating: zone.floating || parent.is_some_and(|parent| parent.floating),
                z: u32::try_from(index).unwrap_or(u32::MAX),
                visibility,
                geometry: source,
                title,
                caption,
            });
        }
        if content_sized > 0 {
            self.diagnostics.push(
                Diagnostic::info(
                    codes::CONTENT_SIZED,
                    format!(
                        "{content_sized} control(s) or legend(s) in layout containers are sized \
                         to their content by Tableau: stored size, drop-down filters raised to \
                         an estimated natural height"
                    ),
                )
                .with_node(dashboard.id.clone()),
            );
        }
        if titles > 0 {
            self.diagnostics.push(
                Diagnostic::info(
                    codes::TITLE_ESTIMATED,
                    format!("{titles} worksheet title(s) shown: their height is estimated"),
                )
                .with_node(dashboard.id.clone()),
            );
        }
        DashboardPlan {
            id: dashboard.id.clone(),
            page: PageKind::Dashboard,
            name: dashboard.name.clone(),
            sizing: dashboard.sizing.clone(),
            size,
            size_basis: basis,
            device_layouts: dashboard
                .device_layouts
                .iter()
                .map(|layout| layout.id.clone())
                .collect(),
            zones,
        }
    }

    fn geometry_notes(&mut self, notes: &geometry::Notes) {
        let mut push = |code, message: &str, node: &NodeId| {
            self.diagnostics
                .push(Diagnostic::warning(code, message).with_node(node.clone()));
        };
        for node in &notes.missing {
            push(
                codes::MISSING_GEOMETRY,
                "zone has no stored coordinates: given its container's content box",
                node,
            );
        }
        for node in &notes.overflow {
            push(
                codes::FIXED_OVERFLOW,
                "fixed-size children overflow the container: shrunk in proportion",
                node,
            );
        }
        for node in &notes.partial {
            self.diagnostics.push(
                Diagnostic::info(
                    codes::PARTIAL_FILL,
                    "container is partly empty: children keep their stored share",
                )
                .with_node(node.clone()),
            );
        }
        if notes.floating_scaled > 0 {
            self.diagnostics.push(
                Diagnostic::info(
                    codes::FLOATING_SCALED,
                    format!(
                        "{} floating zone(s) scaled to the planned size: an estimate",
                        notes.floating_scaled
                    ),
                )
                .with_node(self.dashboard.id.clone()),
            );
        }
    }

    /// The show/hide buttons that toggle each zone id.
    fn toggles(&mut self) -> BTreeMap<i64, BTreeSet<NodeId>> {
        let mut toggles: BTreeMap<i64, BTreeSet<NodeId>> = BTreeMap::new();
        let mut ids = BTreeSet::new();
        visit(&self.dashboard.zones, &mut |zone| {
            if let Some(id) = zone.zone_id {
                ids.insert(id);
            }
        });
        let mut unresolved = Vec::new();
        visit(&self.dashboard.zones, &mut |zone| {
            if let Some(button) = &zone.button {
                for target in &button.toggled_zones {
                    if ids.contains(target) {
                        toggles.entry(*target).or_default().insert(zone.id.clone());
                    } else {
                        unresolved.push((zone.id.clone(), *target));
                    }
                }
            }
        });
        for (node, target) in unresolved {
            self.diagnostics.push(
                Diagnostic::warning(
                    codes::UNRESOLVED_BUTTON,
                    format!("show/hide button toggles zone {target}, which does not exist"),
                )
                .with_node(node),
            );
        }
        toggles
    }

    fn kind(&mut self, zone: &Zone) -> ZoneKind {
        match &zone.zone_type {
            ZoneType::Worksheet => ZoneKind::Worksheet,
            ZoneType::LayoutBasic => ZoneKind::TiledContainer,
            ZoneType::LayoutFlow => match zone.direction {
                Some(rfm_ir::workbook::LayoutDirection::Vertical) => ZoneKind::VerticalContainer,
                _ => ZoneKind::HorizontalContainer,
            },
            ZoneType::Text => ZoneKind::Text,
            ZoneType::Title => ZoneKind::DashboardTitle,
            ZoneType::Bitmap => ZoneKind::Image,
            ZoneType::Empty => ZoneKind::Blank,
            ZoneType::Web => ZoneKind::WebPage,
            ZoneType::Filter => ZoneKind::FilterControl,
            ZoneType::ParamCtrl => ZoneKind::ParameterControl,
            ZoneType::Color => ZoneKind::ColorLegend,
            ZoneType::Size => ZoneKind::SizeLegend,
            ZoneType::Shape => ZoneKind::ShapeLegend,
            ZoneType::Map => ZoneKind::MapLegend,
            ZoneType::Highlighter => ZoneKind::HighlightControl,
            ZoneType::DashboardObject => button_kind(zone),
            ZoneType::Extension => ZoneKind::Extension,
            ZoneType::Flipboard | ZoneType::FlipboardNav => ZoneKind::StoryNavigator,
            ZoneType::Unknown(value) => {
                self.diagnostics.push(
                    Diagnostic::warning(
                        codes::UNKNOWN_KIND,
                        format!("zone type `{value}` is unknown: positioned, not interpreted"),
                    )
                    .with_node(zone.id.clone())
                    .with_location(zone.location.clone()),
                );
                ZoneKind::Unknown(value.clone())
            }
        }
    }

    fn content(&mut self, zone: &Zone, kind: &ZoneKind) -> Option<ZoneContent> {
        match kind {
            ZoneKind::Worksheet => self
                .worksheet(zone)
                .map(|worksheet| ZoneContent::Worksheet { worksheet }),
            ZoneKind::Text => zone.text.clone().map(|text| ZoneContent::Text { text }),
            ZoneKind::DashboardTitle => zone
                .text
                .clone()
                .or_else(|| self.dashboard.title.clone())
                .map(|text| ZoneContent::Text { text }),
            ZoneKind::Image => zone.param.as_ref().map(|path| {
                let asset = self.asset(path);
                if asset.is_none() {
                    self.diagnostics.push(
                        Diagnostic::warning(
                            codes::MISSING_IMAGE,
                            "image file is not in the workbook",
                        )
                        .with_node(zone.id.clone()),
                    );
                }
                ZoneContent::Image {
                    path: path.clone(),
                    asset,
                    scaled: flag(zone, "is-scaled").unwrap_or(false),
                    centered: flag(zone, "is-centered").unwrap_or(true),
                    url: zone.url.clone(),
                }
            }),
            ZoneKind::WebPage => Some(ZoneContent::WebPage {
                url: zone.url.clone(),
            }),
            ZoneKind::ParameterControl => zone.field.as_ref().map(|reference| {
                let parameter = self.parameter(reference);
                if parameter.is_none() {
                    self.unresolved_field(zone, "parameter");
                }
                ZoneContent::Parameter {
                    parameter,
                    reference: reference.clone(),
                    mode: zone.mode.clone(),
                }
            }),
            ZoneKind::FilterControl
            | ZoneKind::ColorLegend
            | ZoneKind::SizeLegend
            | ZoneKind::ShapeLegend
            | ZoneKind::MapLegend
            | ZoneKind::HighlightControl => zone.field.as_ref().map(|reference| {
                let field = self.field(reference);
                if field.is_none() {
                    self.unresolved_field(zone, "field");
                }
                let worksheet = zone
                    .name
                    .as_deref()
                    .map(|name| NodeId::root(WORKSHEET, name))
                    .filter(|id| self.model.worksheet(id).is_some());
                ZoneContent::Field {
                    reference: reference.clone(),
                    field,
                    worksheet,
                    mode: zone.mode.clone(),
                }
            }),
            ZoneKind::NavigationButton
            | ZoneKind::ShowHideButton
            | ZoneKind::DownloadButton
            | ZoneKind::Button => zone.button.as_ref().map(|button| {
                let target = button.target.as_ref().and_then(|sheet| {
                    let id = self.sheet(sheet.as_str());
                    if id.is_none() {
                        self.diagnostics.push(
                            Diagnostic::warning(
                                codes::UNRESOLVED_BUTTON,
                                "navigation button's target sheet does not resolve",
                            )
                            .with_node(zone.id.clone()),
                        );
                    }
                    id
                });
                let mut toggles = Vec::new();
                visit(&self.dashboard.zones, &mut |other| {
                    if other
                        .zone_id
                        .is_some_and(|id| button.toggled_zones.contains(&id))
                    {
                        toggles.push(other.id.clone());
                    }
                });
                toggles.sort();
                let state = button.states.first();
                ZoneContent::Button {
                    target,
                    toggles,
                    caption: state.and_then(|state| state.caption.clone()),
                    image: state.and_then(|state| state.image.clone()),
                    states: button
                        .states
                        .iter()
                        .map(|state| ButtonStatePlan {
                            caption: state.caption.clone(),
                            image: state.image.clone(),
                            asset: state.image.as_deref().and_then(|path| self.asset(path)),
                            tooltip: state.tooltip.clone(),
                            font: state.font.clone(),
                        })
                        .collect(),
                    active_state: button
                        .active_state
                        .as_deref()
                        .and_then(|index| index.parse().ok()),
                }
            }),
            _ => None,
        }
    }

    fn worksheet(&mut self, zone: &Zone) -> Option<NodeId> {
        let name = zone
            .worksheet
            .as_ref()
            .map(|sheet| sheet.as_str())
            .or(zone.name.as_deref())?;
        let id = NodeId::root(WORKSHEET, name);
        let visible = self
            .model
            .worksheet(&id)
            .map(|worksheet| worksheet.visibility.visible);
        if visible != Some(true) {
            let why = if visible.is_some() {
                "is not visible"
            } else {
                "does not exist"
            };
            self.diagnostics.push(
                Diagnostic::warning(
                    codes::UNRESOLVED_WORKSHEET,
                    format!("worksheet zone's worksheet {why}"),
                )
                .with_node(zone.id.clone()),
            );
        }
        visible.map(|_| id)
    }

    fn title_and_caption(&self, zone: &Zone) -> (Option<TitlePlan>, Option<CaptionPlan>) {
        if zone.zone_type != ZoneType::Worksheet {
            return (None, None);
        }
        let worksheet = zone
            .worksheet
            .as_ref()
            .map(|sheet| sheet.as_str())
            .or(zone.name.as_deref())
            .and_then(|name| self.workbook.worksheets.iter().find(|ws| ws.name == name));
        let text = worksheet.and_then(|ws| ws.title.clone());
        let shown = zone.show_title.unwrap_or(true);
        let title = TitlePlan {
            shown,
            estimated_height: if shown {
                title_height(text.as_ref())
            } else {
                0
            },
            text,
        };
        let caption = CaptionPlan {
            shown: flag(zone, "show-caption").unwrap_or(false),
            text: worksheet.and_then(|ws| ws.caption.clone()),
        };
        (Some(title), Some(caption))
    }

    fn unresolved_field(&mut self, zone: &Zone, what: &str) {
        self.diagnostics.push(
            Diagnostic::warning(
                codes::UNRESOLVED_FIELD,
                format!("control or legend's {what} does not resolve"),
            )
            .with_node(zone.id.clone()),
        );
    }

    fn parameter(&self, reference: &FieldRef) -> Option<NodeId> {
        parameter(self.workbook, reference)
    }

    fn field(&self, reference: &FieldRef) -> Option<NodeId> {
        field(self.model, reference)
    }

    fn sheet(&self, name: &str) -> Option<NodeId> {
        if self.workbook.worksheets.iter().any(|ws| ws.name == name) {
            Some(NodeId::root(WORKSHEET, name))
        } else if self.workbook.dashboards.iter().any(|db| db.name == name) {
            Some(NodeId::root(DASHBOARD, name))
        } else if self.workbook.stories.iter().any(|story| story.name == name) {
            Some(NodeId::root(STORY, name))
        } else {
            None
        }
    }

    /// The packaged file an image path names: the same path, or the same file name.
    fn asset(&self, path: &str) -> Option<String> {
        let normalized = path.replace('\\', "/");
        let file = normalized.rsplit('/').next().unwrap_or(&normalized);
        let assets = &self.workbook.assets;
        assets
            .iter()
            .find(|asset| asset.name == normalized)
            .or_else(|| {
                assets
                    .iter()
                    .find(|asset| asset.name.rsplit('/').next() == Some(file))
            })
            .map(|asset| asset.name.clone())
    }
}

/// The kind of a `dashboard-object` zone, from its button.
fn button_kind(zone: &Zone) -> ZoneKind {
    let Some(button) = &zone.button else {
        return ZoneKind::Button;
    };
    let action = button.action.as_deref().unwrap_or_default();
    if button.toggle_action.is_some() || !button.toggled_zones.is_empty() {
        ZoneKind::ShowHideButton
    } else if button.target.is_some() || action.contains("goto-sheet") {
        ZoneKind::NavigationButton
    } else if action.contains("export") || action.contains("download") {
        ZoneKind::DownloadButton
    } else {
        ZoneKind::Button
    }
}

/// The parameter a parameter control shows.
fn parameter(workbook: &Workbook, reference: &FieldRef) -> Option<NodeId> {
    workbook
        .parameters
        .iter()
        .find(|parameter| parameter.name == reference.name)
        .map(|parameter| parameter.id.clone())
}

/// The field a control or legend shows: the field named, or the base field of the column
/// instance named (`[derivation:name:suffix]`).
fn field(model: &SemanticModel, reference: &FieldRef) -> Option<NodeId> {
    let datasource = reference.datasource.as_deref()?;
    let id = |name: &str| NodeId::root(FIELD, datasource).child(FIELD, name);
    let direct = match split_bracketed(&reference.name) {
        Some(parts) if parts.len() == 1 => unbracket(&reference.name),
        _ => reference.name.clone(),
    };
    if model.field(&id(&direct)).is_some() {
        return Some(id(&direct));
    }
    let mut parts = direct.splitn(3, ':');
    let (_, base) = (parts.next()?, parts.next()?);
    let base = id(base);
    model.field(&base).is_some().then_some(base)
}

/// Whether Tableau sizes zones of this kind to their content inside layout containers.
const fn is_content_sized(kind: &ZoneKind) -> bool {
    matches!(
        kind,
        ZoneKind::FilterControl
            | ZoneKind::ParameterControl
            | ZoneKind::ColorLegend
            | ZoneKind::SizeLegend
            | ZoneKind::ShapeLegend
            | ZoneKind::MapLegend
            | ZoneKind::HighlightControl
    )
}

/// A boolean display option (`true`/`false` or `1`/`0`).
fn flag(zone: &Zone, name: &str) -> Option<bool> {
    match zone.options.get(name)?.as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

/// The estimated height of a worksheet title band: the largest font size of its text (15 when
/// unset) times 1.25 for the line, rounded half up, plus 4 pixels above and below.
fn title_height(text: Option<&FormattedText>) -> i64 {
    let size = text
        .into_iter()
        .flat_map(|text| &text.runs)
        .filter_map(|run| run.font_size.as_deref()?.trim().parse::<f64>().ok())
        .filter(|size| size.is_finite() && *size > 0.0 && *size < 1000.0)
        .fold(None, |max: Option<f64>, size| {
            Some(max.map_or(size, |max| max.max(size)))
        })
        .unwrap_or(DEFAULT_TITLE_FONT);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the font size is bounded above"
    )]
    let line = (size * 1.25 + 0.5).floor() as i64;
    line + 8
}

/// The part of `rect` inside `bounds` (empty, at the nearest point, when they do not meet).
fn clip(rect: Rect, bounds: Rect) -> Rect {
    let left = rect.x.clamp(bounds.x, bounds.right());
    let top = rect.y.clamp(bounds.y, bounds.bottom());
    let right = rect.right().clamp(left, bounds.right());
    let bottom = rect.bottom().clamp(top, bounds.bottom());
    Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// Visits every zone of a tree, depth first.
fn visit<'a>(zones: &'a [Zone], f: &mut impl FnMut(&'a Zone)) {
    for zone in zones {
        f(zone);
        visit(&zone.children, f);
    }
}
