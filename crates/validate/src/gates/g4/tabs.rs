//! Tableau's evidence of a worksheet published as a tab of its own, read as the page the app
//! draws for it.
//!
//! An evidence capture of a lone worksheet numbers its zones itself (the root `layout-basic`, the
//! `viz`, a `layout-flow` per column of cards and a zone per card), and the app's page numbers
//! its own ([`rfm_ir::layout::PageKind::Worksheet`]: 1 the root, 2 the view, then each column
//! followed by its cards). [`page_ids`] pairs them by role, never by rectangle, so that a zone
//! drawn in the wrong place is still compared with the zone it stands for:
//!
//! - the root with the root, the view with the view;
//! - a column with the column on the same side of the view;
//! - a card with the card of the same kind on the same side, in order from the top.
//!
//! A Tableau zone with no counterpart keeps an id no page zone has ([`UNPAIRED`] plus its own), so
//! that G4b reports it as an object the app does not draw and G4c compares nothing with it.

use std::collections::BTreeMap;

use rfm_ir::app::{DashboardModule, PageShapeError};
use rfm_ir::layout::{DashboardPlan, PageKind, ZoneKind};
use rfm_ir::oracle::{DashboardObject, Evidence, Position, SheetEvidence, Size, Zone};

/// Added to the id of a Tableau zone that pairs with no zone of the page.
pub(super) const UNPAIRED: i64 = 1_000_000;

/// Whether `page` is a worksheet's tab.
pub(super) fn is_tab(page: &DashboardModule) -> Result<bool, PageShapeError> {
    Ok(page.page_spec()?.kind == PageKind::Worksheet)
}

/// What a zone is, for pairing: the root, the view, a column, or a card of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Root,
    View,
    Column,
    Card(Card),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Card {
    Color,
    Size,
    Shape,
    Map,
    Filter,
    Parameter,
    Highlight,
}

impl Role {
    fn of_plan(kind: &ZoneKind) -> Option<Self> {
        Some(match kind {
            ZoneKind::TiledContainer => Self::Root,
            ZoneKind::Worksheet => Self::View,
            ZoneKind::VerticalContainer => Self::Column,
            ZoneKind::ColorLegend => Self::Card(Card::Color),
            ZoneKind::SizeLegend => Self::Card(Card::Size),
            ZoneKind::ShapeLegend => Self::Card(Card::Shape),
            ZoneKind::MapLegend => Self::Card(Card::Map),
            ZoneKind::FilterControl => Self::Card(Card::Filter),
            ZoneKind::ParameterControl => Self::Card(Card::Parameter),
            ZoneKind::HighlightControl => Self::Card(Card::Highlight),
            _ => return None,
        })
    }

    fn of_evidence(kind: &str) -> Option<Self> {
        Some(match kind {
            "layout-basic" => Self::Root,
            "viz" => Self::View,
            "layout-flow" => Self::Column,
            "color" => Self::Card(Card::Color),
            "size" => Self::Card(Card::Size),
            "shape" => Self::Card(Card::Shape),
            "map" => Self::Card(Card::Map),
            "filter" => Self::Card(Card::Filter),
            "paramctrl" => Self::Card(Card::Parameter),
            "highlighter" => Self::Card(Card::Highlight),
            _ => return None,
        })
    }
}

/// The side of the view a zone is on: left of it, or not.
fn left_of(x: f64, view_x: f64) -> bool {
    x < view_x
}

/// Pairs the evidence's zones with the page's: Tableau's zone id to the page's.
pub(super) fn page_ids(
    page: &DashboardModule,
    sheet: &SheetEvidence,
) -> Option<BTreeMap<i64, i64>> {
    Some(tab_zone_ids(page.plan.as_ref()?, sheet))
}

/// Pairs the zones of the evidence of a worksheet's tab with the zones of the page planned for
/// it ([`PageKind::Worksheet`]), by role as the module describes: Tableau's zone id to the
/// page's, or `UNPAIRED` plus its own for a zone with no counterpart.
#[must_use]
pub fn tab_zone_ids(page: &DashboardPlan, sheet: &SheetEvidence) -> BTreeMap<i64, i64> {
    let page_view = page
        .zones
        .iter()
        .find(|z| z.kind == ZoneKind::Worksheet)
        .map_or(0.0, |z| z.outer.x as f64);
    let sheet_view = sheet
        .zones
        .iter()
        .find(|z| z.kind == "viz")
        .map_or(0.0, |z| z.rect.x);
    let mut ours: BTreeMap<(Role, bool), Vec<(f64, i64)>> = BTreeMap::new();
    for zone in &page.zones {
        if let (Some(role), Some(id)) = (Role::of_plan(&zone.kind), zone.zone_id) {
            let left = left_of(zone.outer.x as f64, page_view);
            ours.entry(key(role, left))
                .or_default()
                .push((zone.outer.y as f64, id));
        }
    }
    let mut theirs: BTreeMap<(Role, bool), Vec<(f64, i64)>> = BTreeMap::new();
    for zone in &sheet.zones {
        if let Some(role) = Role::of_evidence(&zone.kind) {
            let left = left_of(zone.rect.x, sheet_view);
            theirs
                .entry(key(role, left))
                .or_default()
                .push((zone.rect.y, zone.id));
        }
    }
    let mut ids: BTreeMap<i64, i64> = sheet
        .zones
        .iter()
        .map(|z| (z.id, UNPAIRED + z.id))
        .collect();
    for (role, mut zones) in theirs {
        let Some(mut page_zones) = ours.remove(&role) else {
            continue;
        };
        zones.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        page_zones.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for ((_, theirs), (_, ours)) in zones.iter().zip(&page_zones) {
            ids.insert(*theirs, *ours);
        }
    }
    ids
}

/// The root and the view are one per page, wherever they are.
const fn key(role: Role, left: bool) -> (Role, bool) {
    match role {
        Role::Root | Role::View => (role, false),
        _ => (role, left),
    }
}

/// The worksheet's evidence with every zone id, and every section's, rewritten to the page's.
pub(super) fn as_page(sheet: &SheetEvidence, ids: &BTreeMap<i64, i64>) -> SheetEvidence {
    let id = |zone: i64| ids.get(&zone).copied().unwrap_or(UNPAIRED + zone);
    let mut out = sheet.clone();
    for zone in &mut out.zones {
        zone.id = id(zone.id);
    }
    remap(&mut out.texts, |t| &mut t.zone, id);
    remap(&mut out.legends, |l| &mut l.zone, id);
    remap(&mut out.controls, |c| &mut c.zone, id);
    remap(&mut out.axes, |a| &mut a.zone, id);
    remap(&mut out.mark_colours, |m| &mut m.zone, id);
    remap(&mut out.custom_shapes, |s| &mut s.zone, id);
    remap(&mut out.labels, |l| &mut l.zone, id);
    remap(&mut out.order, |o| &mut o.zone, id);
    remap(&mut out.tooltips, |t| &mut t.zone, id);
    out
}

fn remap<T>(
    section: &mut Option<Evidence<Vec<T>>>,
    zone: impl Fn(&mut T) -> &mut i64,
    id: impl Fn(i64) -> i64,
) {
    if let Some(Evidence::Captured(items)) = section {
        for item in items {
            let zone = zone(item);
            *zone = id(*zone);
        }
    }
}

/// The page's zones as Tableau draws them, as the dashboard objects G4b compares rectangles with
/// (`sheet` already read [`as_page`]).
pub(super) fn objects(sheet: &SheetEvidence) -> Vec<DashboardObject> {
    sheet.zones.iter().map(|zone| object(sheet, zone)).collect()
}

fn object(sheet: &SheetEvidence, zone: &Zone) -> DashboardObject {
    let object_type = match zone.kind.as_str() {
        "viz" => "worksheet",
        "layout-basic" | "layout-flow" | "empty" => "blank",
        "color" | "size" | "shape" | "map" => "legend",
        "filter" => "quick-filter",
        "paramctrl" => "parameter-control",
        "title" | "text" => "text",
        other => other,
    };
    #[allow(clippy::cast_possible_truncation)]
    let px = |v: f64| v.round() as i64;
    DashboardObject {
        id: zone.id,
        object_type: object_type.to_owned(),
        name: zone.name.clone().unwrap_or_default(),
        position: Position {
            x: px(zone.rect.x),
            y: px(zone.rect.y),
        },
        size: Size {
            width: px(zone.rect.width),
            height: px(zone.rect.height),
        },
        floating: false,
        visible: true,
        worksheet: (zone.kind == "viz").then(|| sheet.name.clone()),
    }
}
