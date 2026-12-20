//! Comparison of a plan with what Tableau drew.
//!
//! An oracle capture ([`OracleCapture`]) holds, for every dashboard it opened, the rectangle,
//! type and flags Tableau's API reports for each dashboard object. Objects carry Tableau's zone
//! id, so planned zones and captured objects are matched by zone id, per dashboard. A dashboard
//! that the capture shows only through a story point is compared through that story point. A
//! worksheet's tab is not compared here: the capture has no objects for a worksheet (the
//! evidence capture's zones are its reference, in gate G4b).

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::layout::{
    DashboardPlan, GeometrySource, LayoutPlan, PageKind, PixelSize, Rect, ZoneKind,
};
use rfm_ir::oracle::{
    DashboardObject, DomainCapture, FilterCapture, OracleCapture, SheetCapture, SheetType,
};
use rfm_ir::workbook::FieldRef;
use rfm_ir::workbook::kind::WORKSHEET;
use serde::{Deserialize, Serialize};

/// The height of the toolbar Tableau draws under an embedded view, in pixels: a published
/// worksheet's room is the viewport less this (measured: every worksheet the evidence capture
/// rendered spans the viewport's width and its height less 27).
pub const TOOLBAR_HEIGHT: i64 = 27;

/// The comparison of a plan with a capture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// Per planned dashboard the capture shows, in plan order.
    pub dashboards: Vec<DashboardComparison>,
    /// Planned dashboards the capture does not show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_captured: Vec<NodeId>,
    /// Totals over [`Comparison::dashboards`].
    pub totals: Counts,
}

/// Counts of a comparison.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    /// Zones planned.
    pub planned: usize,
    /// Objects in the capture.
    pub objects: usize,
    /// Zones matched with an object.
    pub matched: usize,
    /// Matched zones whose four edges are all exact.
    pub within_0px: usize,
    /// Matched zones whose four edges are all within 1 pixel.
    pub within_1px: usize,
    /// Matched zones whose four edges are all within 2 pixels.
    pub within_2px: usize,
    /// Matched zones with an edge more than 2 pixels off.
    pub worse: usize,
    /// Matched zones whose initial visibility differs from the object's.
    pub visibility_mismatches: usize,
    /// Zones planned without a matching object, by kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plan_only: BTreeMap<String, usize>,
    /// Objects without a matching zone, by object type.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capture_only: BTreeMap<String, usize>,
    /// Matched zones more than 2 pixels off, by kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub worse_by_kind: BTreeMap<String, usize>,
}

impl Counts {
    fn add(&mut self, other: &Self) {
        self.planned += other.planned;
        self.objects += other.objects;
        self.matched += other.matched;
        self.within_0px += other.within_0px;
        self.within_1px += other.within_1px;
        self.within_2px += other.within_2px;
        self.worse += other.worse;
        self.visibility_mismatches += other.visibility_mismatches;
        for (target, source) in [
            (&mut self.plan_only, &other.plan_only),
            (&mut self.capture_only, &other.capture_only),
            (&mut self.worse_by_kind, &other.worse_by_kind),
        ] {
            for (key, count) in source {
                *target.entry(key.clone()).or_default() += count;
            }
        }
    }
}

/// The comparison of one dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardComparison {
    /// The dashboard.
    pub dashboard: NodeId,
    /// Whether the capture shows it only through a story point.
    pub via_story: bool,
    /// The size the plan was computed for.
    pub planned_size: PixelSize,
    /// The counts.
    pub counts: Counts,
    /// Matched zones by their largest edge difference in pixels.
    pub edge_differences: BTreeMap<i64, usize>,
    /// Matched zones more than 2 pixels off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub residuals: Vec<Residual>,
}

/// A matched zone more than 2 pixels off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Residual {
    /// The zone.
    pub zone: NodeId,
    /// Its kind.
    pub kind: ZoneKind,
    /// How the planned rectangle was obtained.
    pub geometry: GeometrySource,
    /// The planned rectangle.
    pub planned: Rect,
    /// The rectangle Tableau reported.
    pub captured: Rect,
}

/// Compares a plan with the first scenario of a capture.
#[must_use]
pub fn compare(plan: &LayoutPlan, capture: &OracleCapture) -> Comparison {
    let mut comparison = Comparison::default();
    for dashboard in plan
        .dashboards
        .iter()
        .filter(|d| d.page == PageKind::Dashboard)
    {
        match sheet_for(capture, &dashboard.name) {
            Some((sheet, via_story)) => {
                let result = compare_dashboard(dashboard, sheet, via_story);
                comparison.totals.add(&result.counts);
                comparison.dashboards.push(result);
            }
            None => comparison.not_captured.push(dashboard.id.clone()),
        }
    }
    comparison
}

/// The size Tableau drew each dashboard that is not fixed-size at: the size of its tiled
/// root; and each worksheet tab the capture's view publishes: the viewport less the toolbar
/// ([`TOOLBAR_HEIGHT`]). Use it as [`crate::Options::targets`] to compare such pages at that
/// size.
#[must_use]
pub fn rendered_sizes(plan: &LayoutPlan, capture: &OracleCapture) -> BTreeMap<NodeId, PixelSize> {
    let mut sizes = BTreeMap::new();
    for dashboard in &plan.dashboards {
        if dashboard.page == PageKind::Worksheet {
            let viewport = capture.source.viewport;
            let published = capture.source.published_sheets.iter().any(|sheet| {
                sheet.sheet_type == SheetType::Worksheet && sheet.name == dashboard.name
            });
            if published && viewport.width > 0 && viewport.height > TOOLBAR_HEIGHT {
                sizes.insert(
                    dashboard.id.clone(),
                    PixelSize {
                        width: viewport.width,
                        height: viewport.height - TOOLBAR_HEIGHT,
                    },
                );
            }
            continue;
        }
        if dashboard.sizing.mode == rfm_ir::workbook::SizingMode::Fixed {
            continue;
        }
        let root = dashboard
            .zones
            .iter()
            .find(|zone| zone.parent.is_none() && !zone.floating)
            .and_then(|zone| zone.zone_id);
        let object = sheet_for(capture, &dashboard.name)
            .and_then(|(sheet, _)| sheet.objects.iter().find(|object| Some(object.id) == root));
        if let Some(object) = object {
            sizes.insert(
                dashboard.id.clone(),
                PixelSize {
                    width: object.size.width,
                    height: object.size.height,
                },
            );
        }
    }
    sizes
}

/// How many members each field of each worksheet shows, from the first scenario of a capture,
/// for [`crate::Options::members`]: the distinct displayed values of each column of the
/// worksheet's summary data (read on its own tab when the capture visited it, else on the first
/// sheet that shows it; never from truncated data), then, for a field the data does not hold,
/// the members of a categorical filter's domain (all values in the data source). Keys are the
/// worksheet's id and the column's field id, as Tableau writes it.
#[must_use]
pub fn members(capture: &OracleCapture) -> BTreeMap<NodeId, BTreeMap<String, usize>> {
    let mut out: BTreeMap<NodeId, BTreeMap<String, usize>> = BTreeMap::new();
    let Some(scenario) = capture.scenarios.first() else {
        return out;
    };
    let own = |sheet: &&SheetCapture| sheet.sheet_type == SheetType::Worksheet;
    let ordered = scenario
        .sheets
        .iter()
        .filter(own)
        .chain(scenario.sheets.iter().filter(|s| !own(s)));
    for worksheet in ordered.flat_map(|sheet| &sheet.worksheets) {
        let id = NodeId::root(WORKSHEET, &worksheet.name);
        if out.contains_key(&id) {
            continue;
        }
        let Some(data) = worksheet.data.captured().filter(|d| !d.is_truncated()) else {
            continue;
        };
        let counts = out.entry(id).or_default();
        for (index, column) in data.columns.iter().enumerate() {
            let Some(key) = column.field_id.as_deref().and_then(key) else {
                continue;
            };
            let distinct: BTreeSet<&str> = data
                .rows
                .iter()
                .filter_map(|row| row.get(index))
                .map(|value| value.formatted.as_str())
                .collect();
            counts.insert(key, distinct.len());
        }
    }
    for filters in &scenario.state.filters {
        let FilterCapture::Captured { filters: states } = &filters.filters else {
            continue;
        };
        let counts = out
            .entry(NodeId::root(WORKSHEET, &filters.worksheet))
            .or_default();
        for state in states {
            let Some(key) = state.field_id.as_deref().and_then(key) else {
                continue;
            };
            if let Some(DomainCapture::Captured {
                values: Some(values),
                ..
            }) = state.domains.as_ref().map(|d| &d.database)
            {
                counts.entry(key).or_insert(values.len());
            }
        }
    }
    out.retain(|_, counts| !counts.is_empty());
    out
}

/// A field id as a key of [`members`]: the reference as Tableau writes it.
fn key(field_id: &str) -> Option<String> {
    FieldRef::parse(field_id).map(|reference| reference.to_xml())
}

/// The capture's view of a dashboard: its own sheet, else the first story point showing it.
fn sheet_for<'a>(capture: &'a OracleCapture, name: &str) -> Option<(&'a SheetCapture, bool)> {
    let sheets = &capture.scenarios.first()?.sheets;
    let named = |sheet: &&SheetCapture| sheet.name == name && !sheet.objects.is_empty();
    sheets
        .iter()
        .filter(named)
        .find(|sheet| sheet.sheet_type == SheetType::Dashboard && sheet.story_point.is_none())
        .map(|sheet| (sheet, false))
        .or_else(|| {
            sheets
                .iter()
                .filter(named)
                .find(|sheet| sheet.story_point.is_some())
                .map(|sheet| (sheet, true))
        })
}

fn compare_dashboard(
    dashboard: &DashboardPlan,
    sheet: &SheetCapture,
    via_story: bool,
) -> DashboardComparison {
    let mut counts = Counts {
        planned: dashboard.zones.len(),
        objects: sheet.objects.len(),
        ..Counts::default()
    };
    let objects: BTreeMap<i64, &DashboardObject> = sheet
        .objects
        .iter()
        .map(|object| (object.id, object))
        .collect();
    let mut edge_differences = BTreeMap::new();
    let mut residuals = Vec::new();
    let mut matched_ids = Vec::new();
    for zone in &dashboard.zones {
        let Some(object) = zone.zone_id.and_then(|id| objects.get(&id)) else {
            *counts.plan_only.entry(kind_name(&zone.kind)).or_default() += 1;
            continue;
        };
        matched_ids.push(object.id);
        counts.matched += 1;
        let captured = Rect {
            x: object.position.x,
            y: object.position.y,
            width: object.size.width,
            height: object.size.height,
        };
        let planned = zone.outer;
        let difference = [
            planned.x - captured.x,
            planned.y - captured.y,
            planned.right() - captured.right(),
            planned.bottom() - captured.bottom(),
        ]
        .into_iter()
        .map(i64::abs)
        .max()
        .unwrap_or(0);
        *edge_differences.entry(difference).or_default() += 1;
        match difference {
            0 => counts.within_0px += 1,
            1 => counts.within_1px += 1,
            2 => counts.within_2px += 1,
            _ => {
                counts.worse += 1;
                *counts
                    .worse_by_kind
                    .entry(kind_name(&zone.kind))
                    .or_default() += 1;
                residuals.push(Residual {
                    zone: zone.id.clone(),
                    kind: zone.kind.clone(),
                    geometry: zone.geometry,
                    planned,
                    captured,
                });
            }
        }
        if zone.visibility.initially_visible != object.visible {
            counts.visibility_mismatches += 1;
        }
    }
    for object in &sheet.objects {
        if !matched_ids.contains(&object.id) {
            *counts
                .capture_only
                .entry(object.object_type.clone())
                .or_default() += 1;
        }
    }
    DashboardComparison {
        dashboard: dashboard.id.clone(),
        via_story,
        planned_size: dashboard.size,
        counts,
        edge_differences,
        residuals,
    }
}

/// The JSON name of a zone kind.
fn kind_name(kind: &ZoneKind) -> String {
    match kind {
        ZoneKind::Unknown(value) => format!("unknown:{value}"),
        known => serde_json_name(known),
    }
}

fn serde_json_name(kind: &ZoneKind) -> String {
    // The unit variants serialize as plain strings; Debug gives the same word capitalised.
    let debug = format!("{kind:?}");
    let mut chars = debug.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}
