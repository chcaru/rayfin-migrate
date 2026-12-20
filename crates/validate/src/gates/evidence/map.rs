//! A drawn map's marks against Tableau's.
//!
//! Tableau's side is the map record of the zone's tooltips ([`MapMarks`]): every mark of its
//! scene, with its layer. The app's side is the marks its evidence lists for the zone
//! ([`AppMarks`]), each with the layer that draws it, in drawing order.
//!
//! The count of marks on each layer is compared exactly. A mark out of the view still counts:
//! the count says which rows are drawn, and where the view is is the extent's question. Tableau's
//! scene names the layer of each mark when a selection read it; when it names none, a map drawn
//! in several panes (a dual axis on the map's shelves) has one layer per pane, in the panes'
//! order. Tableau's layer is the order of its marks cards, which is not always the order it draws
//! them in (an author can bring the first layer to the front), so counts that agree only in
//! another order of the layers are not evaluable rather than a failure.
//!
//! The map's view and its marks' positions are measured, not yet judged: each reports as not
//! evaluable with the reason `calibrating` and its measure in the note until its tolerance is
//! approved from a measured distribution. The view is measured over the box of Tableau's marks on
//! the ground: how much of each side's view that box fills (the zoom, whatever the views' shapes
//! and sizes) and how far apart the two centres are. A mark's position is where the app draws it
//! against where Tableau's coordinates for the same mark fall in the app's own view; how far the
//! app's coordinates are from Tableau's (its geocoding, in km) is stated apart from how far its
//! marks are from its own coordinates (its drawing, in px). Neither is measured where Tableau's
//! projection rests on one point, fits its marks worse than 3 px, or has every mark out of view.

use std::collections::BTreeMap;

use rfm_ir::oracle::{MapExtent, MapMarks, Rect};

use super::tooltip::{AppMark, AppMarks};
use super::{Difference, DifferenceKind, NotEvaluableReason, Outcome};

/// Tableau's count of marks on each layer, in layer order, and whether the layers were told
/// apart by pane (the scene named none).
#[must_use]
pub fn tableau_layers(want: &MapMarks) -> (Vec<usize>, bool) {
    if want.marks.iter().all(|m| m.layer.is_some()) {
        let mut by: BTreeMap<u32, usize> = BTreeMap::new();
        for mark in &want.marks {
            *by.entry(mark.layer.unwrap_or_default()).or_default() += 1;
        }
        return (by.into_values().collect(), false);
    }
    let mut by: BTreeMap<[u32; 2], usize> = BTreeMap::new();
    for mark in &want.marks {
        *by.entry(mark.pane).or_default() += 1;
    }
    let panes = by.len() > 1;
    (by.into_values().collect(), panes)
}

/// The app's count of marks on each layer, in layer order.
fn app_layers(app: &AppMarks) -> Vec<usize> {
    let mut by: BTreeMap<u32, usize> = BTreeMap::new();
    for mark in &app.marks {
        *by.entry(mark.layer).or_default() += 1;
    }
    by.into_values().collect()
}

fn describe(counts: &[usize]) -> String {
    let total: usize = counts.iter().sum();
    match counts {
        [] => "no marks".to_owned(),
        [_] => format!("{total} marks"),
        _ => format!(
            "{total} marks on {} layers ({})",
            counts.len(),
            counts
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The map's marks, layer by layer: a pass when the app draws as many marks as Tableau on each
/// layer, a failure naming each layer whose count differs, and not evaluable when the app's
/// list is not whole or the counts agree only in another order of the layers.
#[must_use]
pub fn compare_map_marks(want: &MapMarks, app: Option<&AppMarks>) -> Outcome {
    let Some(app) = app else {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            "the app's evidence lists no marks for the map, so its marks are not counted",
        );
    };
    if !app.complete {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            "the app's evidence lists only some of the map's marks, so they are not counted",
        );
    }
    let (tableau, by_pane) = tableau_layers(want);
    let ours = app_layers(app);
    if tableau == ours {
        return Outcome::Pass;
    }
    let (mut a, mut b) = (tableau.clone(), ours.clone());
    a.sort_unstable();
    b.sort_unstable();
    let told = if by_pane {
        " (Tableau's layers told apart by pane)"
    } else {
        ""
    };
    if a == b {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            format!(
                "the map's marks agree layer for layer only in another order of the layers: \
                 Tableau {}, the app {}{told}; Tableau's drawing order is not captured",
                describe(&tableau),
                describe(&ours)
            ),
        );
    }
    let layers = tableau.len().max(ours.len());
    let differences = (0..layers)
        .filter_map(|layer| {
            let (t, o) = (tableau.get(layer), ours.get(layer));
            (t != o).then(|| {
                let count = |c: Option<&usize>| match c {
                    None => "no layer".to_owned(),
                    Some(1) => "1 mark".to_owned(),
                    Some(c) => format!("{c} marks"),
                };
                let at = if layers > 1 {
                    format!("map layer {}{told}", layer + 1)
                } else {
                    "map marks".to_owned()
                };
                Difference::new(DifferenceKind::MapMarkCount, at, count(t), count(o))
                    .sides(t.is_some(), o.is_some())
            })
        })
        .collect();
    Outcome::from_differences(differences)
}

/// The proposed tolerance on the zoom of a map's view, in zoom levels (one level halves the
/// ground a pixel shows), where the workbook saves no extent. Not yet approved: see
/// [`compare_map_extent`].
pub const EXTENT_ZOOM_TOLERANCE: f64 = 0.25;
/// The proposed tolerance on the centre of a map's view, as a share of Tableau's span on each
/// axis. Not yet approved.
pub const EXTENT_CENTRE_TOLERANCE: f64 = 0.05;
/// The proposed tolerance on a mark's position, as a share of the plot's diagonal (or the
/// mark's radius, when larger). Not yet approved: see [`compare_map_positions`].
pub const POSITION_TOLERANCE: f64 = 0.015;
/// The largest distance, in CSS pixels, between Tableau's marks and its fitted projection for
/// the marks' coordinates to be trusted.
pub const MAX_FIT_RESIDUAL_PX: f64 = 3.0;
/// The most marks on one layer that are paired one to one by distance.
const MAX_PAIRED_MARKS: usize = 4000;

const MERCATOR_LIMIT: f64 = 85.051_128_78;
const EARTH_RADIUS_KM: f64 = 6371.0088;

/// Web Mercator's vertical coordinate of a latitude in degrees, in radians of longitude.
fn mercator_y(lat: f64) -> f64 {
    let phi = lat.clamp(-MERCATOR_LIMIT, MERCATOR_LIMIT).to_radians();
    (std::f64::consts::FRAC_PI_4 + phi / 2.0).tan().ln()
}

/// `lon` moved by whole worlds to within half a world of `centre`.
fn near(lon: f64, centre: f64) -> f64 {
    lon - 360.0 * ((lon - centre) / 360.0).round()
}

/// A view of the ground in Web Mercator units (radians of longitude on both axes).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    /// The west edge's longitude, in degrees, unwrapped.
    west: f64,
    /// The north edge, in Mercator units.
    top: f64,
    /// The span east to west, in Mercator units.
    width: f64,
    /// The span north to south, in Mercator units.
    height: f64,
}

impl Frame {
    /// The frame of `extent`, its longitudes moved by whole worlds near `centre` when given.
    /// An extent whose east is not beyond its west crosses the antimeridian (the app states
    /// both in [-180, 180)).
    fn of(extent: &MapExtent, centre: Option<f64>) -> Option<Self> {
        let mut east = extent.east;
        if east <= extent.west {
            east += 360.0;
        }
        let mut west = extent.west;
        if let Some(centre) = centre {
            let mid = (west + east) / 2.0;
            let shift = near(mid, centre) - mid;
            west += shift;
        }
        let east = west + (east - extent.west);
        let frame = Self {
            west,
            top: mercator_y(extent.north),
            width: (east - west).to_radians(),
            height: mercator_y(extent.north) - mercator_y(extent.south),
        };
        (frame.width > 0.0 && frame.height > 0.0 && frame.width.is_finite()).then_some(frame)
    }

    fn centre_lon(&self) -> f64 {
        self.west + self.width.to_degrees() / 2.0
    }

    /// The centre, in Mercator units.
    fn centre(&self) -> (f64, f64) {
        (self.centre_lon().to_radians(), self.top - self.height / 2.0)
    }

    /// Where `lat`, `lon` fall in `rect` when this frame fills it.
    fn place(&self, rect: &Rect, lat: f64, lon: f64) -> (f64, f64) {
        let lon = near(lon, self.centre_lon());
        let u = (lon - self.west).to_radians() / self.width;
        let v = (self.top - mercator_y(lat)) / self.height;
        (rect.x + u * rect.width, rect.y + v * rect.height)
    }
}

/// Why Tableau's map record cannot anchor a comparison of the extent or the positions, if it
/// cannot: a projection fitted on one point, or poorly, or no mark in Tableau's view.
fn unusable(want: &MapMarks) -> Option<String> {
    let projection = &want.projection;
    if projection.points < 2 {
        return Some(
            "Tableau's map rests on one point: one mark fixes where the map is, not its scale"
                .to_owned(),
        );
    }
    if projection.max_residual_px > MAX_FIT_RESIDUAL_PX {
        return Some(format!(
            "Tableau's marks fit its projection only to {:.1} px (more than {MAX_FIT_RESIDUAL_PX} \
             px), so their coordinates are not trusted",
            projection.max_residual_px
        ));
    }
    if !want.marks.iter().any(|m| m.in_view) {
        return Some("every one of Tableau's marks is out of its view".to_owned());
    }
    None
}

/// A map's view against Tableau's, measured over the box of Tableau's marks on the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtentMeasure {
    /// How much of Tableau's view the marks' box fills on the axis it fills most (1 = edge to
    /// edge).
    pub tableau_fill: f64,
    /// The same, in the app's view.
    pub app_fill: f64,
    /// `log2(app_fill / tableau_fill)`: zoom levels the app's view is closer in than Tableau's.
    pub zoom: f64,
    /// How far east the app's centre is from Tableau's, as a share of Tableau's span.
    pub east: f64,
    /// How far north, as a share of Tableau's span.
    pub north: f64,
}

/// Measures the app's view of a map against Tableau's: the zoom over the box of Tableau's
/// marks (whatever the shapes and sizes of the two views), and the centres.
///
/// # Errors
/// Why the views cannot be measured.
pub fn measure_map_extent(
    want: &MapMarks,
    app: Option<&MapExtent>,
) -> Result<ExtentMeasure, String> {
    if let Some(why) = unusable(want) {
        return Err(why);
    }
    let tableau = Frame::of(&want.projection.extent, None)
        .ok_or_else(|| "Tableau's view of the map is empty".to_owned())?;
    let app = app.ok_or_else(|| {
        "the app's map states no extent (`data-rfm-map-extent`), so its view is not measured"
            .to_owned()
    })?;
    let app = Frame::of(app, Some(tableau.centre_lon()))
        .ok_or_else(|| "the app's map states an empty extent".to_owned())?;
    let (mut west, mut east) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut south, mut north) = (f64::INFINITY, f64::NEG_INFINITY);
    for mark in &want.marks {
        let lon = near(mark.lon, tableau.centre_lon());
        west = west.min(lon);
        east = east.max(lon);
        south = south.min(mercator_y(mark.lat));
        north = north.max(mercator_y(mark.lat));
    }
    let (dx, dy) = ((east - west).to_radians(), north - south);
    if !(dx > 1e-9 || dy > 1e-9) {
        return Err("Tableau's marks are all at one point".to_owned());
    }
    let fill = |f: &Frame| (dx / f.width).max(dy / f.height);
    let (tableau_fill, app_fill) = (fill(&tableau), fill(&app));
    let (tc, ac) = (tableau.centre(), app.centre());
    Ok(ExtentMeasure {
        tableau_fill,
        app_fill,
        zoom: (app_fill / tableau_fill).log2(),
        east: (ac.0 - tc.0) / tableau.width,
        north: (ac.1 - tc.1) / tableau.height,
    })
}

/// The app's view of a map against Tableau's. Calibrating: the measure is stated and the check
/// is not evaluable until [`EXTENT_ZOOM_TOLERANCE`] and [`EXTENT_CENTRE_TOLERANCE`] are
/// approved.
#[must_use]
pub fn compare_map_extent(want: &MapMarks, app: Option<&MapExtent>) -> Outcome {
    match measure_map_extent(want, app) {
        Err(why) => Outcome::not_evaluable(NotEvaluableReason::EvidenceInsufficient, why),
        Ok(m) => Outcome::not_evaluable(
            NotEvaluableReason::Calibrating,
            format!(
                "calibrating: the app's view of the map is {:+.2} zoom levels from Tableau's \
                 (Tableau's marks fill {:.0}% of its view, {:.0}% of the app's) and its centre \
                 is {:+.1}% east and {:+.1}% north of Tableau's, as a share of Tableau's span; \
                 the proposed tolerances are {EXTENT_ZOOM_TOLERANCE} zoom levels and {:.0}% of \
                 the span, and the view counts toward no outcome until they are approved",
                m.zoom,
                m.tableau_fill * 100.0,
                m.app_fill * 100.0,
                m.east * 100.0,
                m.north * 100.0,
                EXTENT_CENTRE_TOLERANCE * 100.0
            ),
        ),
    }
}

/// The app's marks against Tableau's on the ground and on the page.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionMeasure {
    /// Pairs of a Tableau mark and an app mark, made one to one by distance on the ground.
    pub paired: usize,
    /// Tableau's marks left without an app mark, and the app's without one of Tableau's.
    pub unpaired: (usize, usize),
    /// Pairs whose app mark lies within the proposed tolerance of where Tableau's coordinates
    /// fall in the app's view.
    pub within: usize,
    /// The proposed tolerance in CSS pixels before a mark's radius: [`POSITION_TOLERANCE`] of
    /// the plot's diagonal.
    pub tolerance_px: f64,
    /// For each pair: how far the app's mark is from where Tableau's coordinates fall in the
    /// app's view, in CSS pixels (rendering and geocoding together).
    pub offsets_px: Vec<f64>,
    /// For each pair: how far the app's coordinates are from Tableau's, in km (geocoding).
    pub gaps_km: Vec<f64>,
    /// For each pair: how far the app's mark is from where its own coordinates fall in its
    /// view, in CSS pixels (rendering).
    pub drawn_px: Vec<f64>,
}

fn km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (p1, p2) = (a.0.to_radians(), b.0.to_radians());
    let dp = p2 - p1;
    let dl = (b.1 - a.1).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * h.sqrt().min(1.0).asin()
}

/// Pairs `a` with `b` one to one, nearest on the ground first.
fn pair_nearest(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(usize, usize)> {
    let mut all: Vec<(f64, usize, usize)> = a
        .iter()
        .enumerate()
        .flat_map(|(i, p)| b.iter().enumerate().map(move |(j, q)| (km(*p, *q), i, j)))
        .collect();
    all.sort_by(|x, y| x.0.total_cmp(&y.0));
    let (mut used_a, mut used_b) = (vec![false; a.len()], vec![false; b.len()]);
    let mut out = Vec::new();
    for (_, i, j) in all {
        if !used_a[i] && !used_b[j] {
            used_a[i] = true;
            used_b[j] = true;
            out.push((i, j));
        }
    }
    out
}

fn median(values: &[f64]) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    match v.len() {
        0 => f64::NAN,
        n if n % 2 == 1 => v[n / 2],
        n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
    }
}

fn largest(values: &[f64]) -> f64 {
    values.iter().copied().fold(0.0, f64::max)
}

/// Measures where the app draws a map's points against where Tableau's coordinates for the same
/// marks fall in the app's own view. Marks are paired layer by layer (all together where the
/// two sides have other numbers of layers), nearest on the ground first.
///
/// # Errors
/// Why the positions cannot be measured.
pub fn measure_map_positions(
    want: &MapMarks,
    app_marks: Option<&AppMarks>,
    app_extent: Option<&MapExtent>,
    plot: Option<&Rect>,
) -> Result<PositionMeasure, String> {
    if let Some(why) = unusable(want) {
        return Err(why);
    }
    let marks = app_marks.ok_or_else(|| {
        "the app's evidence lists no marks for the map, so their positions are not measured"
            .to_owned()
    })?;
    let extent = app_extent.ok_or_else(|| {
        "the app's map states no extent (`data-rfm-map-extent`), so its marks cannot be placed"
            .to_owned()
    })?;
    let plot = plot.ok_or_else(|| "the app reports no plot surface for the map".to_owned())?;
    let tableau_frame = Frame::of(&want.projection.extent, None);
    let frame = Frame::of(extent, tableau_frame.map(|f| f.centre_lon()))
        .ok_or_else(|| "the app's map states an empty extent".to_owned())?;
    let points: Vec<&AppMark> = marks
        .marks
        .iter()
        .filter(|m| m.x.is_some() && m.y.is_some() && m.lat.is_some() && m.lon.is_some())
        .collect();
    if points.is_empty() {
        return Err(if marks.marks.iter().any(|m| m.x.is_some()) {
            "the app's marks state no coordinates (a filled map's areas are placed by their \
             outlines), so their positions are not measured"
                .to_owned()
        } else {
            "the app's evidence states no mark positions, so they are not measured".to_owned()
        });
    }
    let (tableau_layers, _) = tableau_layers(want);
    let tableau_keys = layer_keys(want);
    let app_keys: Vec<u32> = {
        let set: std::collections::BTreeSet<u32> = marks.marks.iter().map(|m| m.layer).collect();
        set.into_iter().collect()
    };
    let by_layer = tableau_layers.len() == app_keys.len();
    let groups: Vec<(Vec<usize>, Vec<usize>)> = if by_layer {
        (0..app_keys.len())
            .map(|i| {
                let t = (0..want.marks.len())
                    .filter(|&k| tableau_keys[k] == i)
                    .collect();
                let a = (0..points.len())
                    .filter(|&k| points[k].layer == app_keys[i])
                    .collect();
                (t, a)
            })
            .collect()
    } else {
        vec![((0..want.marks.len()).collect(), (0..points.len()).collect())]
    };
    let diagonal = plot.width.hypot(plot.height);
    let tolerance_px = POSITION_TOLERANCE * diagonal;
    let mut out = PositionMeasure {
        paired: 0,
        unpaired: (0, 0),
        within: 0,
        tolerance_px,
        offsets_px: Vec::new(),
        gaps_km: Vec::new(),
        drawn_px: Vec::new(),
    };
    for (t, a) in groups {
        if t.len() > MAX_PAIRED_MARKS || a.len() > MAX_PAIRED_MARKS {
            return Err(format!(
                "a layer has more than {MAX_PAIRED_MARKS} marks, too many to pair one by one"
            ));
        }
        let tp: Vec<(f64, f64)> = t
            .iter()
            .map(|&k| (want.marks[k].lat, want.marks[k].lon))
            .collect();
        let ap: Vec<(f64, f64)> = a
            .iter()
            .map(|&k| {
                (
                    points[k].lat.unwrap_or_default(),
                    points[k].lon.unwrap_or_default(),
                )
            })
            .collect();
        let pairs = pair_nearest(&tp, &ap);
        out.unpaired.0 += t.len() - pairs.len();
        out.unpaired.1 += a.len() - pairs.len();
        for (i, j) in pairs {
            let mark = points[a[j]];
            let drawn = (mark.x.unwrap_or_default(), mark.y.unwrap_or_default());
            let at = frame.place(plot, tp[i].0, tp[i].1);
            let own = frame.place(plot, ap[j].0, ap[j].1);
            let offset = (drawn.0 - at.0).hypot(drawn.1 - at.1);
            if offset <= tolerance_px.max(mark.r.unwrap_or_default()) {
                out.within += 1;
            }
            out.paired += 1;
            out.offsets_px.push(offset);
            out.gaps_km.push(km(tp[i], ap[j]));
            out.drawn_px.push((drawn.0 - own.0).hypot(drawn.1 - own.1));
        }
    }
    if out.paired == 0 {
        return Err("no mark of the app's pairs with one of Tableau's".to_owned());
    }
    Ok(out)
}

/// Each of Tableau's marks' layer as an index into [`tableau_layers`]' order.
fn layer_keys(want: &MapMarks) -> Vec<usize> {
    if want.marks.iter().all(|m| m.layer.is_some()) {
        let keys: std::collections::BTreeSet<u32> =
            want.marks.iter().filter_map(|m| m.layer).collect();
        let keys: Vec<u32> = keys.into_iter().collect();
        want.marks
            .iter()
            .map(|m| {
                keys.binary_search(&m.layer.unwrap_or_default())
                    .unwrap_or_default()
            })
            .collect()
    } else {
        let keys: std::collections::BTreeSet<[u32; 2]> =
            want.marks.iter().map(|m| m.pane).collect();
        let keys: Vec<[u32; 2]> = keys.into_iter().collect();
        want.marks
            .iter()
            .map(|m| keys.binary_search(&m.pane).unwrap_or_default())
            .collect()
    }
}

/// Where the app draws a map's points against Tableau's. Calibrating: the measure is stated and
/// the check is not evaluable until [`POSITION_TOLERANCE`] is approved. Geocoding (the app's
/// coordinates against Tableau's, in km) is stated apart from drawing (the app's marks against
/// its own coordinates, in px).
#[must_use]
pub fn compare_map_positions(
    want: &MapMarks,
    app_marks: Option<&AppMarks>,
    app_extent: Option<&MapExtent>,
    plot: Option<&Rect>,
) -> Outcome {
    match measure_map_positions(want, app_marks, app_extent, plot) {
        Err(why) => Outcome::not_evaluable(NotEvaluableReason::EvidenceInsufficient, why),
        Ok(m) => {
            let unpaired = match m.unpaired {
                (0, 0) => String::new(),
                (t, a) => format!(" ({t} of Tableau's and {a} of the app's left unpaired)"),
            };
            Outcome::not_evaluable(
                NotEvaluableReason::Calibrating,
                format!(
                    "calibrating: {} of {} paired marks{unpaired} lie within the proposed \
                     tolerance ({:.1} px, {:.1}% of the plot's diagonal, or the mark's radius) of \
                     where Tableau's coordinates fall in the app's view, median {:.1} px, largest \
                     {:.1} px; geocoding: the app places them a median {:.2} km from Tableau's \
                     coordinates, largest {:.2} km; drawing: within {:.1} px of the app's own \
                     coordinates; positions count toward no outcome until the tolerance is \
                     approved",
                    m.within,
                    m.paired,
                    m.tolerance_px,
                    POSITION_TOLERANCE * 100.0,
                    median(&m.offsets_px),
                    largest(&m.offsets_px),
                    median(&m.gaps_km),
                    largest(&m.gaps_km),
                    largest(&m.drawn_px),
                ),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{MapMark, MapMarksSource, MapProjection};

    use super::*;

    fn tableau(marks: &[([u32; 2], Option<u32>)]) -> MapMarks {
        MapMarks {
            source: MapMarksSource::Selection,
            latitude_field: "Latitude (generated)".into(),
            longitude_field: "Longitude (generated)".into(),
            marks: marks
                .iter()
                .enumerate()
                .map(|(i, &(pane, layer))| MapMark {
                    tuple: i as u64 + 1,
                    pane,
                    layer,
                    x: 0.0,
                    y: 0.0,
                    in_view: i % 5 != 0,
                    lat: 0.0,
                    lon: 0.0,
                })
                .collect(),
            projection: MapProjection {
                kind: "mercator".into(),
                scale: 100.0,
                origin_x: 0.0,
                origin_y: 0.0,
                worlds: 0,
                zoom: 1.0,
                points: 2,
                max_residual_px: 0.0,
                view: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
                extent: MapExtent {
                    west: 0.0,
                    south: 0.0,
                    east: 1.0,
                    north: 1.0,
                },
            },
        }
    }

    fn app(layers: &[u32], complete: bool) -> AppMarks {
        AppMarks {
            marks: layers
                .iter()
                .map(|&layer| AppMark {
                    layer,
                    values: Vec::new(),
                    ..AppMark::default()
                })
                .collect(),
            complete,
        }
    }

    fn repeat<T: Clone>(item: T, n: usize) -> Vec<T> {
        vec![item; n]
    }

    #[test]
    fn a_maps_marks_are_counted_layer_by_layer_and_out_of_view_marks_count() {
        let want = tableau(&[repeat(([0, 0], Some(0)), 5), repeat(([0, 1], Some(1)), 2)].concat());
        let same = app(&[repeat(0, 5), repeat(1, 2)].concat(), true);
        assert!(compare_map_marks(&want, Some(&same)).is_pass());

        let fewer = app(&[repeat(0, 5), repeat(1, 1)].concat(), true);
        let outcome = compare_map_marks(&want, Some(&fewer));
        let [d] = outcome.differences() else {
            panic!("{outcome:?}")
        };
        assert_eq!(d.kind, DifferenceKind::MapMarkCount);
        assert_eq!(
            (d.at.as_str(), d.expected.as_str(), d.actual.as_str()),
            ("map layer 2", "2 marks", "1 mark")
        );

        let one = app(&repeat(0, 7), true);
        let outcome = compare_map_marks(&want, Some(&one));
        assert_eq!(outcome.differences().len(), 2, "{outcome:?}");
        assert_eq!(
            outcome.differences()[1].direction,
            rfm_ir::gates::DifferenceDirection::MissingFromApp
        );
    }

    #[test]
    fn a_dual_axis_map_whose_scene_names_no_layer_is_counted_by_pane() {
        let want = tableau(&[repeat(([0, 0], None), 6), repeat(([1, 0], None), 3)].concat());
        assert_eq!(tableau_layers(&want), (vec![6, 3], true));
        let same = app(&[repeat(0, 6), repeat(1, 3)].concat(), true);
        assert!(compare_map_marks(&want, Some(&same)).is_pass());
        let one = tableau(&repeat(([0, 0], None), 4));
        assert_eq!(tableau_layers(&one), (vec![4], false));
    }

    #[test]
    fn counts_that_agree_only_in_another_layer_order_or_an_incomplete_list_are_not_judged() {
        let want = tableau(&[repeat(([0, 0], Some(0)), 5), repeat(([0, 1], Some(1)), 2)].concat());
        let swapped = app(&[repeat(0, 2), repeat(1, 5)].concat(), true);
        assert!(matches!(
            compare_map_marks(&want, Some(&swapped)),
            Outcome::NotEvaluable(n) if n.message.contains("another order")
        ));
        let partial = app(&[repeat(0, 5), repeat(1, 2)].concat(), false);
        assert!(matches!(
            compare_map_marks(&want, Some(&partial)),
            Outcome::NotEvaluable(_)
        ));
        assert!(matches!(
            compare_map_marks(&want, None),
            Outcome::NotEvaluable(_)
        ));
    }

    fn extent(west: f64, south: f64, east: f64, north: f64) -> MapExtent {
        MapExtent {
            west,
            south,
            east,
            north,
        }
    }

    /// Tableau's record of marks at `points` (latitude, longitude) in a view of `view`.
    fn placed(view: MapExtent, points: &[(f64, f64)]) -> MapMarks {
        let mut want = tableau(&repeat(([0, 0], Some(0)), points.len()));
        for (mark, &(lat, lon)) in want.marks.iter_mut().zip(points) {
            (mark.lat, mark.lon, mark.in_view) = (lat, lon, true);
        }
        want.projection.extent = view;
        want.projection.points = u32::try_from(points.len()).unwrap();
        want.projection.max_residual_px = 0.01;
        want
    }

    const PLOT: Rect = Rect {
        x: 10.0,
        y: 20.0,
        width: 400.0,
        height: 300.0,
    };

    /// The app's points at `points`, drawn where its view `view` places them in [`PLOT`].
    fn drawn(view: &MapExtent, points: &[(f64, f64)]) -> AppMarks {
        let frame = Frame::of(view, None).unwrap();
        AppMarks {
            marks: points
                .iter()
                .map(|&(lat, lon)| {
                    let (x, y) = frame.place(&PLOT, lat, lon);
                    AppMark {
                        x: Some(x),
                        y: Some(y),
                        r: Some(4.0),
                        lat: Some(lat),
                        lon: Some(lon),
                        ..AppMark::default()
                    }
                })
                .collect(),
            complete: true,
        }
    }

    fn calibrating(outcome: Outcome) -> String {
        match outcome {
            Outcome::NotEvaluable(why) if why.reason == NotEvaluableReason::Calibrating => {
                why.message
            }
            other => panic!("expected calibrating, got {other:?}"),
        }
    }

    const POINTS: [(f64, f64); 3] = [(40.0, -100.0), (45.0, -90.0), (35.0, -80.0)];

    #[test]
    fn a_maps_view_is_measured_by_how_much_of_it_tableaus_marks_fill() {
        let view = extent(-110.0, 30.0, -70.0, 50.0);
        let want = placed(view, &POINTS);
        let same = measure_map_extent(&want, Some(&view)).unwrap();
        assert!(same.zoom.abs() < 1e-9 && same.east.abs() < 1e-9 && same.north.abs() < 1e-9);
        assert!(calibrating(compare_map_extent(&want, Some(&view))).contains("+0.00 zoom levels"));

        // Half the span about the same centre: one level closer in.
        let closer = measure_map_extent(&want, Some(&extent(-100.0, 35.2, -80.0, 45.4))).unwrap();
        assert!((closer.zoom - 1.0).abs() < 0.02, "{closer:?}");
        // Panned east by a tenth of the span.
        let east = measure_map_extent(&want, Some(&extent(-106.0, 30.0, -66.0, 50.0))).unwrap();
        assert!((east.east - 0.1).abs() < 1e-9 && east.north.abs() < 1e-9);

        // Across the antimeridian, the app states east in [-180, 180).
        let pacific = placed(
            extent(160.0, -30.0, 200.0, 10.0),
            &[(-20.0, 170.0), (0.0, -170.0)],
        );
        let across = measure_map_extent(&pacific, Some(&extent(160.0, -30.0, -160.0, 10.0)));
        assert!(across.unwrap().zoom.abs() < 1e-9);
    }

    #[test]
    fn a_map_whose_tableau_record_cannot_anchor_it_is_not_measured() {
        let view = extent(-110.0, 30.0, -70.0, 50.0);
        let mut one = placed(view, &POINTS[..1]);
        one.projection.points = 1;
        let mut loose = placed(view, &POINTS);
        loose.projection.max_residual_px = 5.0;
        let mut outside = placed(view, &POINTS);
        for mark in &mut outside.marks {
            mark.in_view = false;
        }
        for (want, cause) in [
            (&one, "one point"),
            (&loose, "5.0 px"),
            (&outside, "out of its view"),
        ] {
            let Outcome::NotEvaluable(why) = compare_map_extent(want, Some(&view)) else {
                panic!("{cause}")
            };
            assert_eq!(why.reason, NotEvaluableReason::EvidenceInsufficient);
            assert!(why.message.contains(cause), "{}", why.message);
        }
        assert!(matches!(
            compare_map_extent(&placed(view, &POINTS), None),
            Outcome::NotEvaluable(why) if why.message.contains("no extent")
        ));
    }

    #[test]
    fn a_maps_points_are_placed_against_tableaus_coordinates_and_geocoding_is_apart() {
        let view = extent(-110.0, 30.0, -70.0, 50.0);
        let want = placed(view, &POINTS);
        let exact = measure_map_positions(
            &want,
            Some(&drawn(&view, &POINTS)),
            Some(&view),
            Some(&PLOT),
        )
        .unwrap();
        assert_eq!((exact.paired, exact.within, exact.unpaired), (3, 3, (0, 0)));
        assert!(largest(&exact.offsets_px) < 1e-9 && largest(&exact.gaps_km) < 1e-9);

        // The app geocodes one mark a degree east and draws it where its own coordinates say.
        let mut moved = POINTS;
        moved[1].1 += 1.0;
        let gap =
            measure_map_positions(&want, Some(&drawn(&view, &moved)), Some(&view), Some(&PLOT))
                .unwrap();
        assert_eq!(gap.within, 2);
        assert!((largest(&gap.gaps_km) - 78.8).abs() < 1.0, "{gap:?}");
        assert!((largest(&gap.offsets_px) - 10.0).abs() < 0.01, "{gap:?}");
        assert!(largest(&gap.drawn_px) < 1e-9);
        let note = calibrating(compare_map_positions(
            &want,
            Some(&drawn(&view, &moved)),
            Some(&view),
            Some(&PLOT),
        ));
        assert!(note.contains("2 of 3 paired marks"), "{note}");

        // A filled map's areas state a centre and no coordinates.
        let mut areas = drawn(&view, &POINTS);
        for mark in &mut areas.marks {
            (mark.lat, mark.lon) = (None, None);
        }
        assert!(matches!(
            compare_map_positions(&want, Some(&areas), Some(&view), Some(&PLOT)),
            Outcome::NotEvaluable(why) if why.message.contains("outlines")
        ));
    }
}
