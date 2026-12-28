//! Experimental: a geographic map worksheet drawn by the library's `MapChart`, behind the maps
//! switch ([`crate::Inputs::maps`]).
//!
//! A worksheet qualifies when maps are all that blocks its visual plan: Tableau's generated
//! latitude on rows and generated longitude on columns, no headers, and a layer whose marks sit on
//! a geographic role. The sheet is lowered as a chart of one layer, the one at the finest place
//! (a city layer over a state layer), with the coordinates off the shelves and filled marks as
//! circles, so that color, size and tooltip are lowered exactly as on any chart; the chart then
//! carries a [`MapSpec`] the map component reads. Other layers of the map are not drawn.
//!
//! A map that places a city by the GeoNames data (CC BY 4.0) shows its credit in its corner
//! ([`MapSpec::credits`], `docs/spikes/maps.md`, "Credits"); one placed only by public-domain
//! data (Natural Earth, the US Census Bureau, the USGS) shows none. The data path counts, over
//! every staged member, those a GeoNames city places; without that count (fixture mode, a plan
//! alone) a map credits GeoNames whenever its plan lets it place a city outside the US.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use rfm_geo::Role;
use rfm_geo::gazetteer::{Gazetteer, Resolution};
use rfm_ir::app::{
    Blocker, ChartSpec, Construct, Fixture, MapBasemap, MapCredit, MapDualAxis, MapKind,
    MapLayerSpec, MapShape, MapSpec, MapStyle, QueryField,
};
use rfm_ir::calc::{Expr, UnaryOp};
use rfm_ir::semantic::{Calc, CalcStatus, FieldKind, SemanticModel, ViewRole};
use rfm_ir::visual::{
    AxisPlan, AxisRange, Channel, ChannelBinding, Feature, FieldUse, Layer, MarkType, PaneCell,
    PaneGrid, ShelfKind, ShelfPlan, WorksheetPlan,
};
use rfm_ir::workbook::style::StyleRule;
use rfm_ir::workbook::worksheet::Worksheet;
use rfm_ir::workbook::{DataType, Workbook};
use rfm_ir::{Diagnostic, NodeId, SupportLevel};

use crate::codes;

/// The outlines of every country, under the library's `geo` folder.
pub const COUNTRIES: &str = "countries.json";

/// The border lines between countries, under the library's `geo` folder.
pub const BORDERS: &str = "borders.json";

/// The outlines of the US counties (US Census Bureau), under the library's `geo` folder.
pub const US_COUNTIES: &str = "counties/840.json";

/// The outlines of the US core-based statistical areas (US Census Bureau), under the library's
/// `geo` folder.
pub const US_METROS: &str = "metros/840.json";

/// At most this many countries' state borders are bundled with a map: a map of more lies at the
/// scale of a continent, where Tableau's basemap shows the borders between countries only.
const STATE_BORDER_COUNTRIES: usize = 4;

/// How Tableau's view draws its background map, read from the worksheet: the parts of
/// [`MapBasemap`] the worksheet alone decides (the border files also need the map's members).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub style: MapStyle,
    pub washout: f64,
    pub water: bool,
    pub country_borders: bool,
    pub state_borders: bool,
}

/// The background map Tableau's view draws, or `None` when it draws none: the worksheet names no
/// map source, washes the map out fully, switches its base layer off (`tab_base`, the layer sets
/// before 2019), or switches off every layer it saves. The style: an empty or `normal`
/// `map-style` is Normal (Tableau writes the empty value when the author picks Normal), `dark`
/// Dark, `streets` or `outdoors` Streets, and no style, `light` or any other (a custom map
/// source's) Light. A border kind is shown unless every layer of that kind the worksheet saves
/// is switched off (Tableau saves a layer's `enabled` only when the author changes it).
#[must_use]
pub fn look(worksheet: &Worksheet) -> Option<Look> {
    read_look(&worksheet.map_sources, &worksheet.style)
}

fn read_look(map_sources: &[String], style: &[StyleRule]) -> Option<Look> {
    if map_sources.iter().all(String::is_empty) {
        return None;
    }
    let formats = |element: &'static str| {
        style
            .iter()
            .filter(move |r| r.element == element)
            .flat_map(|r| r.formats.iter())
    };
    let washout = formats("map")
        .filter(|f| f.attr == "washout")
        .find_map(|f| f.value.as_deref()?.parse::<f64>().ok())
        .unwrap_or(0.0)
        .max(0.0);
    if washout >= 1.0 {
        return None;
    }
    let style_name = formats("map")
        .find(|f| f.attr == "map-style")
        .map(|f| f.value.clone().unwrap_or_default());
    let style = match style_name
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("" | "normal") => MapStyle::Normal,
        Some("dark" | "tableau-z-black") => MapStyle::Dark,
        Some("streets" | "outdoors") => MapStyle::Streets,
        _ => MapStyle::Light,
    };
    let saved: Vec<(&str, bool)> = formats("map-layer")
        .filter(|f| f.attr == "enabled")
        .filter_map(|f| Some((f.format_id.as_deref()?, f.value.as_deref() != Some("false"))))
        .collect();
    let base_off = saved.iter().any(|(id, on)| *id == "tab_base" && !on);
    if base_off || (!saved.is_empty() && saved.iter().all(|(_, on)| !on)) {
        return None;
    }
    let bare = |id: &str| {
        id.strip_prefix("light-")
            .or_else(|| id.strip_prefix("light_"))
            .unwrap_or(id)
            .to_owned()
    };
    let shown = |is: &dyn Fn(&str) -> bool| {
        let of_kind: Vec<bool> = saved
            .iter()
            .filter(|(id, _)| is(&bare(id)))
            .map(|(_, on)| *on)
            .collect();
        of_kind.is_empty() || of_kind.iter().any(|on| *on)
    };
    Some(Look {
        style,
        washout,
        water: shown(&|id| id == "water"),
        country_borders: shown(&|id| id.contains("adm0_bnd") || id.starts_with("admin-0-boundar")),
        state_borders: shown(&|id| id.contains("statebounds") || id.starts_with("admin-1-boundar")),
    })
}

/// Whether Tableau's view shows streets at city scale: it names a background map, the map is not
/// fully washed out, and its street layers are not all switched off (Tableau saves a layer's
/// `enabled` only when the author changes it).
#[must_use]
pub fn streets(worksheet: &Worksheet) -> bool {
    shows_streets(&worksheet.map_sources, &worksheet.style)
}

fn shows_streets(map_sources: &[String], style: &[StyleRule]) -> bool {
    if map_sources.iter().all(String::is_empty) {
        return false;
    }
    let formats = |element: &'static str| {
        style
            .iter()
            .filter(move |r| r.element == element)
            .flat_map(|r| r.formats.iter())
    };
    let washed_out = formats("map").any(|f| {
        f.attr == "washout"
            && f.value
                .as_deref()
                .and_then(|v| v.parse::<f64>().ok())
                .is_some_and(|w| w >= 1.0)
    });
    if washed_out {
        return false;
    }
    let street = |id: &str| {
        [
            "street",
            "road",
            "motorway",
            "highway",
            "trunk",
            "primary",
            "secondary",
        ]
        .iter()
        .any(|k| id.contains(k))
    };
    let saved: Vec<bool> = formats("map-layer")
        .filter(|f| f.attr == "enabled" && f.format_id.as_deref().is_some_and(street))
        .map(|f| f.value.as_deref() != Some("false"))
        .collect();
    saved.is_empty() || saved.iter().any(|on| *on)
}

/// Whether the worksheet centres its mark labels vertically: a pane's `cell` rule (the label
/// dialog's alignment) sets `vertical-align` to `center`. Tableau then draws a circle's label on
/// the mark; its automatic alignment draws it below (`docs/spikes/maps.md`, "Labels on a map's
/// marks").
#[must_use]
pub fn labels_on_marks(worksheet: &Worksheet) -> bool {
    worksheet
        .panes
        .iter()
        .any(|pane| centres_labels(&pane.style))
}

/// The colour of the worksheet's text when it is not black: the sheet's `worksheet` rule (Format,
/// Font, Worksheet), else the workbook's (Format Workbook, Fonts, Worksheets), else the workbook's
/// `all` rule. Tableau draws a map's automatic labels in it where it would draw them black
/// (`docs/spikes/maps.md`, "Labels on a map's marks"). In lower case.
#[must_use]
pub fn label_ink(workbook: &[StyleRule], worksheet: &Worksheet) -> Option<String> {
    text_color(workbook, &worksheet.style)
}

fn text_color(workbook: &[StyleRule], sheet: &[StyleRule]) -> Option<String> {
    let color = |rules: &[StyleRule]| {
        rules
            .iter()
            .filter(|r| r.element == "worksheet")
            .flat_map(|r| r.formats.iter())
            .filter(|f| f.attr == "color" && f.field.is_none() && f.scope.is_none())
            .find_map(|f| f.value.as_deref())
            .map(str::to_ascii_lowercase)
    };
    color(sheet)
        .or_else(|| color(workbook))
        .or_else(|| crate::zones::workbook_font(workbook).1)
        .filter(|c| c.len() == 7 && c.starts_with('#') && c != "#000000")
}

fn centres_labels(style: &[StyleRule]) -> bool {
    style
        .iter()
        .filter(|r| r.element == "cell")
        .flat_map(|r| r.formats.iter())
        .rfind(|f| f.attr == "vertical-align" && f.field.is_none())
        .is_some_and(|f| f.value.as_deref() == Some("center"))
}

/// [`MapSpec::outline`] when the border is off.
pub const NO_OUTLINE: &str = "none";

/// What a pane sets for its marks that the chart layer does not carry.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaneMarks {
    /// The line round its marks (Color, Border): the colour the author chose, in lower case, when
    /// the border is on (`has-stroke` true) and its colour written; [`NO_OUTLINE`] when it is off;
    /// `None` for Tableau's automatic one.
    pub outline: Option<String>,
    /// Its marks are written fully opaque (`mark-transparency` 255), which the chart layer's
    /// opacity does not tell apart from none written; a filled map draws the latter at 80%.
    pub opaque: bool,
    /// The halo Tableau draws round its symbols over a background map: its colour, or `None`
    /// for none ([`halo`]).
    pub halo: Option<String>,
    /// Its mark size slider (Size on the marks card), as written; `None` when unwritten.
    pub mark_size: Option<f64>,
}

/// What each pane sets for its marks, in the order of the worksheet's panes, which the visual
/// plan's layers keep (`docs/spikes/maps.md`, round 16).
#[must_use]
pub fn pane_marks(worksheet: &Worksheet) -> Vec<PaneMarks> {
    worksheet
        .panes
        .iter()
        .map(|pane| PaneMarks {
            outline: outline(&pane.style),
            opaque: opaque(&pane.style),
            halo: halo(&pane.style),
            mark_size: mark_size(&pane.style),
        })
        .collect()
}

/// Tableau's light grey halo, where the pane writes no `halo-color`.
pub const HALO: &str = "#f0f0f0";

/// The halo round a pane's symbols when its map shows a background map (Color, Effects, Halo):
/// on when the pane writes `has-halo` true; off when it writes false; unwritten, on only for
/// marks with no opacity written or written fully opaque (72 map zones of Tableau's marks
/// renders: a ring 1 to 2 px wide round symbols, none round marks at 82% or 88% opacity with no
/// halo written, `docs/spikes/maps.md`, round 19). Its colour is `halo-color`, else [`HALO`].
/// The pane's mark size slider (Size on the marks card), when written as a positive number.
fn mark_size(style: &[StyleRule]) -> Option<f64> {
    mark_format(style, "size")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.0)
}

fn halo(style: &[StyleRule]) -> Option<String> {
    let on = match mark_format(style, "has-halo") {
        Some("true") => true,
        Some(_) => false,
        None => mark_format(style, "mark-transparency")
            .is_none_or(|o| o.trim().parse::<f64>().is_ok_and(|o| o >= 255.0)),
    };
    on.then(|| {
        mark_format(style, "halo-color")
            .map(str::to_ascii_lowercase)
            .filter(|c| {
                c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
            })
            .unwrap_or_else(|| HALO.to_owned())
    })
}

fn mark_format<'s>(style: &'s [StyleRule], attr: &str) -> Option<&'s str> {
    style
        .iter()
        .filter(|r| r.element == "mark")
        .flat_map(|r| r.formats.iter())
        .find(|f| f.attr == attr && f.field.is_none())
        .and_then(|f| f.value.as_deref())
}

fn opaque(style: &[StyleRule]) -> bool {
    mark_format(style, "mark-transparency")
        .and_then(|o| o.trim().parse::<f64>().ok())
        .is_some_and(|o| o >= 255.0)
}

fn outline(style: &[StyleRule]) -> Option<String> {
    let mark = |attr: &str| mark_format(style, attr);
    match mark("has-stroke") {
        Some("false") => Some(NO_OUTLINE.to_owned()),
        Some("true") => mark("stroke-color")
            .map(str::to_ascii_lowercase)
            .filter(|c| {
                c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
            }),
        _ => None,
    }
}

/// A map worksheet, prepared for the chart lowering.
pub struct Prepared {
    /// The plan the query's fields are built from: the drawn layers, with the coordinates on the
    /// shelves and the generated geometry (which Tableau's description lists on the marks card).
    pub query: WorksheetPlan,
    /// The plan the chart is lowered from: the drawn layers alone, as circles, with no shelves.
    pub draw: WorksheetPlan,
    /// The layers the component draws, in drawing order (`stacking`, then the plan's order).
    drawn: Vec<Drawn>,
    /// The finest of them, in `drawn`: the place the map is described by.
    finest: usize,
    latitude: FieldUse,
    longitude: FieldUse,
    layers: usize,
    /// The layers the component does not draw: the pane each follows, and the layer described
    /// (`a density by city`).
    undrawn: Vec<(NodeId, String)>,
    extent: Option<[f64; 4]>,
    /// The coordinate the view puts on a dual axis, which its description lists twice.
    dual_axis: Option<MapDualAxis>,
    supplied: bool,
    /// The custom shape images drawn layers show that the map does not draw (a visible pixel,
    /// or not decodable): the pane each layer follows, and the images' names.
    images: Vec<(NodeId, Vec<String>)>,
}

/// One layer the map draws: how its marks are placed.
struct Drawn {
    /// The layer's index in the visual plan.
    index: u32,
    kind: MapKind,
    /// The data source's default country ("Edit Locations"), when the layer holds no parent.
    country: Option<String>,
    /// The data source's default state ("Edit Locations"), when the layer places counties or
    /// cities and holds no state.
    state: Option<String>,
    location: Option<FieldUse>,
    location_role: Option<Role>,
    parent: Option<FieldUse>,
    geometry: Option<FieldUse>,
    /// What the data's own coordinates build the layer's geometry into, when they do.
    built: Option<Built>,
    /// The shape of its symbols, where not a circle.
    shape: Option<MapShape>,
}

/// A geometry the data's own coordinates build, as the layer's Geometry field computes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Built {
    /// `MAKEPOINT(latitude, longitude)`: a point per row, which Tableau's generated coordinates
    /// of the mark are.
    Point,
    /// `MAKELINE(point, point)`: a line per row between two such points.
    Line,
}

/// What the layer's Geometry field builds from the data's own coordinates: a line where
/// `MAKELINE` is called, else a point where `MAKEPOINT(latitude, longitude)` is; `None` when the
/// geometry is Tableau's generated one, reads a spatial column, calls a spatial function that
/// builds anything else (`BUFFER`, `OUTLINE`, a `MAKEPOINT` in another reference system), or is
/// not resolved.
fn built(model: &SemanticModel, layer: &Layer) -> Option<Built> {
    let use_ = spatial_binding(model, layer)?;
    let calc = model.field(&use_.field.field)?.calc.as_ref()?;
    let dependencies = &calc.dependencies.transitive;
    let spatial_column = dependencies.fields.iter().any(|id| {
        model
            .field(id)
            .is_some_and(|f| matches!(f.datatype, Some(DataType::Spatial)))
    });
    let mut calcs: Vec<&Calc> = vec![calc];
    calcs.extend(
        dependencies
            .calcs
            .iter()
            .filter_map(|id| model.field(id)?.calc.as_ref()),
    );
    if spatial_column || calcs.iter().any(|c| c.status != CalcStatus::Resolved) {
        return None;
    }
    let (mut point, mut line) = (false, false);
    for expr in calcs.iter().filter_map(|c| c.expr.as_ref()) {
        let mut stack = vec![expr];
        while let Some(e) = stack.pop() {
            if let Expr::Call(call) = e {
                match call.function.as_ref().map(|f| f.name.as_str()) {
                    Some("MAKEPOINT")
                        if call.args.len() == 2 && call.args.iter().all(places_a_point) =>
                    {
                        point = true;
                    }
                    Some("MAKELINE") => line = true,
                    Some("MAKEPOINT" | "BUFFER" | "OUTLINE" | "VALIDATE" | "COLLECT") => {
                        return None;
                    }
                    _ => {}
                }
            }
            stack.extend(e.children());
        }
    }
    if line {
        Some(Built::Line)
    } else if point {
        Some(Built::Point)
    } else {
        None
    }
}

/// The binding whose spatial value places the layer's marks: its Geometry, else a spatial
/// calculation on another card of the layer (Tableau places the marks by a point on Detail as it
/// does by one on Geometry, and the plan computes the coordinates from either).
fn spatial_binding<'l>(model: &SemanticModel, layer: &'l Layer) -> Option<&'l ChannelBinding> {
    layer
        .channels
        .iter()
        .find(|b| b.channel == Channel::Geometry)
        .or_else(|| {
            layer.channels.iter().find(|b| {
                model.field(&b.field.field).is_some_and(|f| {
                    matches!(f.datatype, Some(DataType::Spatial)) && f.calc.is_some()
                })
            })
        })
}

/// Whether a `MAKEPOINT` argument is a coordinate the plan computes: one that reads a column,
/// or a number (a constant point is one mark per row of its layer, at the constant).
fn places_a_point(expr: &Expr) -> bool {
    reads_a_field(expr) || is_number(expr)
}

fn is_number(expr: &Expr) -> bool {
    match expr {
        Expr::Number(_) => true,
        Expr::Paren(p) => is_number(&p.inner),
        Expr::Unary(u) => u.op == UnaryOp::Neg && is_number(&u.operand),
        _ => false,
    }
}

/// Whether an expression reads a column.
fn reads_a_field(expr: &Expr) -> bool {
    let mut stack = vec![expr];
    while let Some(e) = stack.pop() {
        if matches!(e, Expr::Field(_) | Expr::Qualified(_)) {
            return true;
        }
        stack.extend(e.children());
    }
    false
}

/// How one drawn layer's marks place, measured on the fixture's rows.
struct Placing {
    spec: MapLayerSpec,
    regions: BTreeMap<String, Vec<String>>,
    tally: Tally,
    /// The ids of the countries the layer's members resolve in.
    countries: BTreeSet<String>,
}

fn kind(model: &SemanticModel, field: &FieldUse) -> Option<FieldKind> {
    model.field(&field.field).map(|f| f.kind)
}

fn role(model: &SemanticModel, field: &FieldUse) -> Option<Role> {
    model
        .field(&field.field)?
        .geographic_role
        .as_deref()
        .and_then(Role::from_semantic_role)
        .filter(Role::is_place)
}

/// The only axis of a shelf when every axis on it measures a coordinate `is` accepts (a dual
/// axis repeats it).
fn coordinate(shelf: &ShelfPlan, is: impl Fn(&FieldUse) -> bool) -> Option<&AxisPlan> {
    if !shelf.headers.is_empty() || shelf.slots.len() != 1 {
        return None;
    }
    let axes = &shelf.slots.first()?.axes;
    if axes.is_empty() || axes.iter().any(|a| !is(&a.field)) {
        return None;
    }
    axes.first()
}

/// A field the author gives a latitude or longitude role (`[Geographical].[Latitude]`).
fn authored(model: &SemanticModel, field: &FieldUse, want: &Role) -> bool {
    model
        .field(&field.field)
        .and_then(|f| f.geographic_role.as_deref())
        .and_then(Role::from_semantic_role)
        .is_some_and(|r| &r == want)
}

/// Web Mercator's sphere radius, in metres (EPSG:3857).
const MERCATOR_RADIUS: f64 = 6_378_137.0;
/// The latitude Web Mercator stops at.
const MERCATOR_LIMIT: f64 = 85.051_128_779_806_59;

/// The extent the workbook saves (west, south, east, north, in degrees): both coordinate axes
/// fixed, as a saved view of a map is (`range-type='fixed'`, in Web Mercator metres; older files
/// may hold degrees).
fn saved_extent(latitude: &AxisPlan, longitude: &AxisPlan) -> Option<[f64; 4]> {
    let bounds = |axis: &AxisPlan| match &axis.range {
        AxisRange::Fixed { min, max } => {
            let (a, b) = (
                min.trim().parse::<f64>().ok()?,
                max.trim().parse::<f64>().ok()?,
            );
            (a.is_finite() && b.is_finite() && a < b).then_some((a, b))
        }
        _ => None,
    };
    let (south, north) = bounds(latitude)?;
    let (west, east) = bounds(longitude)?;
    let metres = [south, north, west, east].iter().any(|v| v.abs() > 360.0);
    let lon = |x: f64| {
        if metres {
            (x / MERCATOR_RADIUS).to_degrees()
        } else {
            x
        }
    };
    let lat = |y: f64| {
        let deg = if metres {
            (2.0 * (y / MERCATOR_RADIUS).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees()
        } else {
            y
        };
        deg.clamp(-MERCATOR_LIMIT, MERCATOR_LIMIT)
    };
    let (west, east) = longitudes(lon(west), lon(east));
    let round = |v: f64| (v * 1e6).round() / 1e6;
    Some([
        round(west),
        round(lat(south)),
        round(east),
        round(lat(north)),
    ])
}

/// Whether an axis on the author's latitude or longitude holds a map's saved view: bounds in Web
/// Mercator metres, which are no range of the degrees the field holds.
pub(crate) fn saved_view(model: &SemanticModel, axis: &AxisPlan) -> bool {
    let AxisRange::Fixed { min, max } = &axis.range else {
        return false;
    };
    let metres = |bound: &str| {
        let bound = bound.trim().parse::<f64>();
        bound.is_ok_and(|v| v.is_finite() && v.abs() > 360.0)
    };
    (metres(min) || metres(max))
        && (authored(model, &axis.field, &Role::Latitude)
            || authored(model, &axis.field, &Role::Longitude))
}

/// A saved view's west and east edges brought onto the one world the app draws, [-180, 180]: a
/// view Tableau saved on a neighbouring copy of the world (its pane scrolls past the antimeridian)
/// is moved by whole turns, and an edge still past it wraps, so the view crosses the antimeridian
/// (west above east), as the kit reads it. A view a turn or more wide shows the whole world.
fn longitudes(west: f64, east: f64) -> (f64, f64) {
    if east - west >= 360.0 {
        return (-180.0, 180.0);
    }
    let turns = ((west + east) / 2.0 / 360.0 + 0.5).floor() * 360.0;
    let (mut west, mut east) = (west - turns, east - turns);
    if west < -180.0 {
        west += 360.0;
    }
    if east > 180.0 {
        east -= 360.0;
    }
    (west, east)
}

/// The finest place among a layer's fields.
fn place(model: &SemanticModel, layer: &Layer) -> Option<(Role, FieldUse)> {
    finest_place(
        layer
            .channels
            .iter()
            .filter_map(|b| Some((role(model, &b.field)?, &b.field))),
    )
}

/// The finest of a layer's places among its dimensions: Tableau places a mark by the
/// geographic fields that split the marks, so a place only aggregated on the layer (`ATTR` of
/// a city on a filled map of states) does not move it. A layer with no geographic dimension
/// keeps the finest of all its places.
fn finest_place<'a>(
    places: impl Iterator<Item = (Role, &'a FieldUse)>,
) -> Option<(Role, FieldUse)> {
    let places: Vec<(Role, &FieldUse)> = places.collect();
    let dimensions = places.iter().any(|(_, f)| f.role == ViewRole::Dimension);
    places
        .into_iter()
        .filter(|(_, f)| !dimensions || f.role == ViewRole::Dimension)
        .max_by_key(|(r, _)| r.fineness())
        .map(|(r, f)| (r, f.clone()))
}

fn filled(layer: &Layer) -> bool {
    matches!(layer.mark, MarkType::FilledMap | MarkType::Polygon)
        || layer
            .channels
            .iter()
            .any(|b| b.channel == Channel::Geometry)
}

/// What a layer's shape marks draw, from the workbook's facts about its custom shapes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shapes {
    /// A circle, as the map draws any symbol: no shape mark, Tableau's own shapes, or a field
    /// whose custom shapes all draw nothing.
    Circle,
    /// Every mark is a custom shape whose image draws nothing (`nothing.png` and the like).
    Blank,
    /// Custom shape images the map does not draw, by name: their pixels show, or they could not
    /// be decoded.
    Images(Vec<String>),
}

/// What a layer's marks draw as shapes. A name starting with `:` is one of Tableau's own shapes;
/// any other is a custom shape, blank only where the reader found no visible pixel
/// ([`rfm_ir::workbook::ShapeFact`]): a name with no fact is visible when the workbook holds it,
/// and unknown (an image the map does not draw) when it does not. Only a layer with no field on
/// Shape and a blank default draws nothing: with a field, members with no assignment draw
/// Tableau's own shapes.
fn shapes(workbook: &Workbook, layer: &Layer) -> Shapes {
    let Some(plan) = layer
        .shape
        .as_ref()
        .filter(|_| layer.mark == MarkType::Shape)
    else {
        return Shapes::Circle;
    };
    let blank = |name: &str| {
        workbook
            .shape_facts
            .iter()
            .any(|f| f.name == name && f.blank == Some(true))
    };
    let names: Vec<&str> = match &plan.field {
        None => plan.default.as_deref().into_iter().collect(),
        Some(_) => plan.assignments.iter().map(|a| a.value.as_str()).collect(),
    };
    let custom: Vec<&str> = names
        .into_iter()
        .filter(|n| !n.starts_with(':') && !n.is_empty())
        .collect();
    let mut images: Vec<String> = custom
        .iter()
        .filter(|n| !blank(n))
        .map(|n| (*n).to_owned())
        .collect();
    images.sort();
    images.dedup();
    if !images.is_empty() {
        Shapes::Images(images)
    } else if plan.field.is_none() && !custom.is_empty() {
        Shapes::Blank
    } else {
        Shapes::Circle
    }
}

/// Prepares a worksheet for the map component, or `None` when it does not qualify. The workbook
/// says which custom shapes draw nothing ([`shapes`]).
#[must_use]
pub fn prepare(
    model: &SemanticModel,
    plan: &WorksheetPlan,
    workbook: &Workbook,
) -> Option<Prepared> {
    let maps = plan.features.iter().any(|f| f.feature == Feature::Maps);
    let other_blocker = plan
        .features
        .iter()
        .any(|f| f.feature != Feature::Maps && f.support == SupportLevel::Unsupported);
    if other_blocker || plan.table.measure_fold.is_some() {
        return None;
    }
    let generated = || {
        Some((
            coordinate(&plan.table.rows, |f| {
                kind(model, f) == Some(FieldKind::GeneratedLatitude)
            })?,
            coordinate(&plan.table.columns, |f| {
                kind(model, f) == Some(FieldKind::GeneratedLongitude)
            })?,
        ))
    };
    // The author's coordinates draw a map in Tableau, and plan as an ordinary scatter of two
    // measures: no maps feature blocks them.
    let author = || {
        Some((
            coordinate(&plan.table.rows, |f| authored(model, f, &Role::Latitude))?,
            coordinate(&plan.table.columns, |f| {
                authored(model, f, &Role::Longitude)
            })?,
        ))
    };
    let (latitude_axis, longitude_axis, supplied) = match (maps, generated(), author()) {
        (true, Some((la, lo)), _) => (la, lo, false),
        (_, None, Some((la, lo))) => (la, lo, true),
        _ => return None,
    };
    let latitude = latitude_axis.field.clone();
    let longitude = longitude_axis.field.clone();
    let extent = saved_extent(latitude_axis, longitude_axis);
    let used: BTreeSet<u32> = plan
        .table
        .grid
        .cells
        .iter()
        .flat_map(|c| c.layers.iter().copied())
        .collect();
    let layers: Vec<&Layer> = plan
        .layers
        .iter()
        .filter(|l| used.contains(&l.index))
        .collect();
    // A layer is drawn when it places its marks: by a geographic role, at the author's
    // coordinates, or at the points and lines the data's own coordinates build; a density is not
    // drawn.
    let mut shown: Vec<&Layer> = layers
        .iter()
        .copied()
        .filter(|l| {
            l.mark != MarkType::Density
                && (supplied || place(model, l).is_some() || built(model, l).is_some())
        })
        .collect();
    // Later layers paint over earlier ones: Tableau draws a dual axis's second marks over its
    // primary's unless the author put the primary on top, whatever order the panes are written in.
    shown.sort_by_key(|l| (stacking(plan, l), l.index));
    let finest = shown
        .iter()
        .enumerate()
        .filter_map(|(i, l)| Some((place(model, l)?.0, i, l)))
        .max_by_key(|(r, _, l)| (r.fineness(), l.channels.len(), l.index))
        .map(|(_, i, _)| i);
    let finest = match finest {
        Some(i) => i,
        // The author's coordinates need no member: a mark per row of each layer; nor do the
        // points and lines the data's coordinates build.
        None if (supplied || shown.iter().any(|l| built(model, l).is_some()))
            && !shown.is_empty() =>
        {
            0
        }
        None => return None,
    };
    let looks: Vec<Shapes> = shown.iter().map(|l| shapes(workbook, l)).collect();
    let drawn: Vec<Drawn> = shown
        .iter()
        .zip(&looks)
        .map(|(l, look)| describe(model, l, supplied, look))
        .collect();
    let images: Vec<(NodeId, Vec<String>)> = shown
        .iter()
        .zip(looks)
        .filter_map(|(l, look)| match look {
            Shapes::Images(names) => Some((l.pane.clone(), names)),
            Shapes::Circle | Shapes::Blank => None,
        })
        .collect();
    let undrawn: Vec<(NodeId, String)> = layers
        .iter()
        .filter(|l| !shown.iter().any(|s| s.index == l.index))
        .map(|l| {
            let marks = if l.mark == MarkType::Density {
                "a density"
            } else if filled(l) {
                "filled areas"
            } else {
                "marks"
            };
            let described = match place(model, l) {
                Some((r, _)) => format!("{marks} by {}", r.label()),
                None => format!("{marks} placed by no geographic role"),
            };
            (l.pane.clone(), described)
        })
        .collect();

    // A line keeps its path, which orders its points as the chart grammar's line does.
    let cleaned: Vec<Layer> = shown
        .iter()
        .zip(&drawn)
        .map(|(l, d)| {
            let mut layer = (*l).clone();
            layer.axis = None;
            layer.channels.retain(|b| match b.channel {
                Channel::Path => d.kind == MapKind::Path,
                Channel::Angle | Channel::Shape => false,
                _ => true,
            });
            layer
        })
        .collect();
    let cell = PaneCell {
        row: 0,
        column: 0,
        row_slot: None,
        column_slot: None,
        layers: cleaned.iter().map(|l| l.index).collect(),
    };

    let mut query = plan.clone();
    query.layers = cleaned;
    query.table.grid = PaneGrid {
        rows: 1,
        columns: 1,
        cells: vec![PaneCell {
            row_slot: Some(0),
            column_slot: Some(0),
            ..cell.clone()
        }],
    };

    let mut draw = query.clone();
    for l in &mut draw.layers {
        let point = spatial_binding(model, l).map(|b| b.field.instance.clone());
        l.channels.retain(|b| {
            b.channel != Channel::Geometry && Some(&b.field.instance) != point.as_ref()
        });
    }
    draw.table.rows.slots.clear();
    draw.table.columns.slots.clear();
    draw.table.grid.cells = vec![cell];
    // Text and lines are lowered as the grammar's text and line marks (their labels, path, width
    // and markers); every other mark as a circle.
    for (l, d) in draw.layers.iter_mut().zip(&drawn) {
        l.mark = match d.kind {
            MapKind::Text => MarkType::Text,
            MapKind::Path => MarkType::Line,
            MapKind::Symbol | MapKind::Filled | MapKind::Line => MarkType::Circle,
        };
        l.shape = None;
    }
    draw.support = SupportLevel::Approximate;
    for feature in &mut draw.features {
        if feature.feature == Feature::Maps {
            feature.support = SupportLevel::Approximate;
        }
    }
    Some(Prepared {
        query,
        draw,
        layers: drawn.len() + undrawn.len(),
        drawn,
        finest,
        latitude,
        longitude,
        undrawn,
        extent,
        dual_axis: dual_axis(plan),
        supplied,
        images,
    })
}

/// The coordinate shelf whose one slot holds two axes (a map's dual axis), as the map's
/// description lists it.
fn dual_axis(plan: &WorksheetPlan) -> Option<MapDualAxis> {
    [
        (ShelfKind::Rows, &plan.table.rows),
        (ShelfKind::Columns, &plan.table.columns),
    ]
    .into_iter()
    .find_map(|(kind, shelf)| {
        let slot = shelf.slots.first().filter(|s| s.axes.len() > 1)?;
        Some(MapDualAxis {
            shelf: kind,
            synchronized: slot.dual.as_ref().is_some_and(|d| d.synchronized),
        })
    })
}

/// Where a layer is stacked among the map's: 0 beneath, 1 on top. A layer on no axis, or on a
/// slot without a dual axis, is the primary's.
fn stacking(plan: &WorksheetPlan, layer: &Layer) -> u32 {
    let Some(axis) = &layer.axis else {
        return 0;
    };
    let shelf = match axis.shelf {
        ShelfKind::Rows => &plan.table.rows,
        ShelfKind::Columns => &plan.table.columns,
    };
    let primary_on_top = shelf
        .slots
        .iter()
        .find(|s| s.index == axis.slot)
        .and_then(|s| s.dual.as_ref())
        .is_some_and(|d| d.primary_on_top);
    let second = u32::from(axis.axis > 0);
    if primary_on_top { 1 - second } else { second }
}

/// How a drawn layer places its marks: by its finest place, within its parent when it holds one.
/// A text mark draws its text and a line mark a line through its points, whatever places them;
/// a filled area stays filled.
fn describe(model: &SemanticModel, layer: &Layer, supplied: bool, look: &Shapes) -> Drawn {
    let (location_role, location) = match place(model, layer) {
        Some((r, f)) => (Some(r), Some(f)),
        None => (None, None),
    };
    let parent_level = location_role
        .as_ref()
        .and_then(Role::level)
        .and_then(rfm_geo::gazetteer::parent_level);
    let parent = parent_level.and_then(|level| {
        layer
            .channels
            .iter()
            .find(|b| role(model, &b.field).and_then(|r| r.level()) == Some(level))
            .map(|b| b.field.clone())
    });
    let built = built(model, layer);
    let area = built.is_none() && filled(layer) && !supplied;
    let kind = match (built, layer.mark) {
        (Some(Built::Line), _) => MapKind::Line,
        (_, MarkType::Text) if !area => MapKind::Text,
        (_, MarkType::Line) if !area => MapKind::Path,
        _ if area => MapKind::Filled,
        _ => MapKind::Symbol,
    };
    let shape = (kind == MapKind::Symbol && *look == Shapes::Blank).then_some(MapShape::None);
    let geometry = spatial_binding(model, layer).map(|b| b.field.clone());
    let country = location
        .as_ref()
        .filter(|_| parent.is_none())
        .and_then(|f| model.field(&f.field))
        .and_then(|f| model.datasources.iter().find(|d| d.name == f.datasource))
        .and_then(|d| d.default_country.clone());
    // A county or a city without its state lies in the data source's default state, as the
    // plan looks it up.
    let state = location
        .as_ref()
        .filter(|_| parent.is_none() && parent_level == Some("state"))
        .and_then(|f| model.field(&f.field))
        .and_then(|f| model.datasources.iter().find(|d| d.name == f.datasource))
        .and_then(|d| d.default_state.clone());
    Drawn {
        index: layer.index,
        kind,
        country,
        state,
        location,
        location_role,
        parent,
        geometry,
        built,
        shape,
    }
}

fn gazetteer() -> Option<&'static Gazetteer> {
    static BUNDLED: OnceLock<Option<Gazetteer>> = OnceLock::new();
    BUNDLED.get_or_init(|| Gazetteer::bundled().ok()).as_ref()
}

/// The region outline files by the country prefix of a region's area id (the part before its
/// `-`): `US` names the United States' and Puerto Rico's files, as the gazetteer's regions do.
fn region_index() -> BTreeMap<String, Vec<String>> {
    static INDEX: OnceLock<BTreeMap<String, Vec<String>>> = OnceLock::new();
    INDEX
        .get_or_init(|| {
            let mut index: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for e in gazetteer().map(Gazetteer::entries).unwrap_or_default() {
                let Some((prefix, _)) = e.id.split_once('-') else {
                    continue;
                };
                if e.level == "state" && !e.parent.is_empty() {
                    index
                        .entry(prefix.to_owned())
                        .or_default()
                        .insert(format!("regions/{}.json", e.parent));
                }
            }
            index
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect()
        })
        .clone()
}

/// Whether the library bundles the state borders of country `id` (`borders/<id>.json`): every
/// country whose first-level regions the gazetteer holds has the file, as it has their outlines.
fn state_borders_bundled(id: &str) -> bool {
    static COUNTRIES: OnceLock<BTreeSet<String>> = OnceLock::new();
    COUNTRIES
        .get_or_init(|| {
            gazetteer()
                .map(Gazetteer::entries)
                .unwrap_or_default()
                .iter()
                .filter(|e| e.level == "state" && !e.parent.is_empty())
                .map(|e| e.parent.clone())
                .collect()
        })
        .contains(id)
}

/// The diagnostic's words for what the marks are drawn over.
fn describe_basemap(basemap: Option<&MapBasemap>) -> String {
    let Some(basemap) = basemap else {
        return "without a basemap, as Tableau's view has none".to_owned();
    };
    let style = match basemap.style {
        MapStyle::Light => "light",
        MapStyle::Normal => "normal",
        MapStyle::Dark => "dark",
        MapStyle::Streets => "streets",
    };
    let mut out = format!("over a {style} basemap drawn from bundled outlines");
    if basemap.washout > 0.0 {
        out.push_str(&format!(" (washed out {})", basemap.washout));
    }
    let countries = basemap.borders.iter().any(|b| b == BORDERS);
    let states = basemap.borders.iter().filter(|b| *b != BORDERS).count();
    match (countries, states) {
        (false, 0) => out.push_str(", without borders"),
        (true, 0) => out.push_str(", with country borders"),
        (c, n) => out.push_str(&format!(
            ", with {}state borders of {n} {}",
            if c { "country and " } else { "" },
            if n == 1 { "country" } else { "countries" }
        )),
    }
    out.push_str("; no streets, terrain or place labels");
    out
}

fn text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// How the fixture's members resolve in the open gazetteer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Tally {
    resolved: usize,
    unresolved: usize,
    ambiguous: usize,
    /// Of the resolved, those placed by a GeoNames city.
    geonames: usize,
}

impl Prepared {
    /// The omission of the layers the component does not draw (a density, or a layer placed by
    /// no geographic role), by name: the sheet is drawn without them, so the app is not complete.
    #[must_use]
    pub fn omission(&self) -> Option<Blocker> {
        if self.undrawn.is_empty() {
            return None;
        }
        Some(Blocker {
            construct: Construct::MapLayer,
            detail: format!(
                "{} of its {} layers {} not drawn: {}",
                self.undrawn.len(),
                self.layers,
                if self.undrawn.len() == 1 { "is" } else { "are" },
                self.undrawn_described().join("; ")
            ),
        })
    }

    /// The custom shape images the map draws as circles (ASM0191), as a diagnostic and an
    /// omission: the marks are placed and drawn, but not as Tableau's images.
    #[must_use]
    pub fn shape_images(&self, sheet: &str) -> Option<(Diagnostic, Blocker)> {
        if self.images.is_empty() {
            return None;
        }
        let mut names: Vec<&str> = self
            .images
            .iter()
            .flat_map(|(_, n)| n.iter().map(String::as_str))
            .collect();
        names.sort_unstable();
        names.dedup();
        let listed = names
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let layers = self.images.len();
        let detail = format!(
            "{layers} of its {} layers {} custom shape images, drawn as circles: {listed}",
            self.layers,
            if layers == 1 { "draws" } else { "draw" },
        );
        Some((
            Diagnostic::warning(codes::MAP_SHAPE_IMAGE, format!("sheet `{sheet}`: {detail}"))
                .with_support(SupportLevel::Approximate),
            Blocker {
                construct: Construct::Scheme,
                detail,
            },
        ))
    }

    fn undrawn_described(&self) -> Vec<&str> {
        self.undrawn.iter().map(|(_, d)| d.as_str()).collect()
    }

    /// The author's own latitude and longitude, when the map is drawn at them: Tableau's default
    /// tooltip lists them as it lists any axis; generated coordinates it leaves out.
    #[must_use]
    pub fn authored_coordinates(&self) -> Option<[&FieldUse; 2]> {
        self.supplied.then_some([&self.latitude, &self.longitude])
    }

    /// The layers the component does not draw, by the pane each follows, described: their marks
    /// cannot be selected, so no action reads a selection of them.
    #[must_use]
    pub fn undrawn_layers(&self) -> &[(NodeId, String)] {
        &self.undrawn
    }

    /// Types the generated coordinates as numbers: the model declares no data type for them.
    pub(crate) fn coordinates_are_numbers(&self, fields: &mut crate::fields::QueryFields) {
        for f in [&self.latitude, &self.longitude] {
            fields.set_type(&f.instance, rfm_ir::app::QueryFieldType::Number);
        }
    }

    /// How one drawn layer places its marks, from the fixture's rows of its grain (`grain`: the
    /// grain column and the layer's grain, on a map whose query returns several). The outlines a
    /// filled layer needs are those of the countries its members resolve to in the open
    /// gazetteer; a filled layer at a role without outlines is drawn as symbols.
    fn placing(
        &self,
        layer: &Drawn,
        fields: &[QueryField],
        fixture: &Fixture,
        grain: Option<(usize, u32)>,
        panes: &[PaneMarks],
    ) -> Placing {
        let key = |f: &FieldUse| {
            fields
                .iter()
                .find(|q| q.instance == f.instance)
                .map(|q| q.key.clone())
        };
        let column = |f: &FieldUse| {
            fields
                .iter()
                .position(|q| q.instance == f.instance)
                .filter(|_| fixture.missing.is_none())
        };
        let level = layer.location_role.as_ref().and_then(Role::level);
        let mut tally = Tally::default();
        let mut parents = BTreeSet::new();
        let mut countries = BTreeSet::new();
        if let (Some(level), Some(i), Some(gazetteer)) =
            (level, layer.location.as_ref().and_then(column), gazetteer())
        {
            let p = layer.parent.as_ref().and_then(column);
            let mut seen = BTreeSet::new();
            let mine = |row: &[serde_json::Value]| {
                grain.is_none_or(|(c, g)| {
                    row.get(c).and_then(serde_json::Value::as_u64) == Some(u64::from(g))
                })
            };
            for row in fixture.rows.iter().filter(|r| mine(r)) {
                let Some(member) = row.get(i).and_then(text) else {
                    continue;
                };
                let parent = p
                    .and_then(|p| row.get(p))
                    .and_then(text)
                    .or_else(|| layer.state.clone());
                if !seen.insert((member.clone(), parent.clone())) {
                    continue;
                }
                match gazetteer.resolve_in(
                    level,
                    &member,
                    parent.as_deref(),
                    layer.country.as_deref(),
                ) {
                    Resolution::Resolved(entry) => {
                        tally.resolved += 1;
                        if entry.source == rfm_geo::gazetteer::source::GEONAMES {
                            tally.geonames += 1;
                        }
                        parents.insert(entry.parent.clone());
                        if let Some(country) = gazetteer.country_of(entry) {
                            countries.insert(country.to_owned());
                        }
                    }
                    Resolution::Unresolved => tally.unresolved += 1,
                    Resolution::Ambiguous(_) => tally.ambiguous += 1,
                }
            }
        }
        let areas: Vec<String> = match (layer.kind, &layer.location_role) {
            (MapKind::Filled, Some(Role::Country)) => vec![COUNTRIES.to_owned()],
            (MapKind::Filled, Some(Role::State)) => parents
                .into_iter()
                .filter(|p| !p.is_empty())
                .map(|p| format!("regions/{p}.json"))
                .collect(),
            (MapKind::Filled, Some(Role::County)) => vec![US_COUNTIES.to_owned()],
            (MapKind::Filled, Some(Role::Cbsa)) => vec![US_METROS.to_owned()],
            _ => Vec::new(),
        };
        // Live, the query's area ids (the generated geometry is the gazetteer's area id) name
        // the countries whose region outlines the app loads.
        let regions = match (layer.kind, &layer.location_role, &layer.geometry) {
            (MapKind::Filled, Some(Role::State), Some(_)) => region_index(),
            _ => BTreeMap::default(),
        };
        let kind = match layer.kind {
            MapKind::Filled if areas.is_empty() && regions.is_empty() => MapKind::Symbol,
            kind => kind,
        };
        let area = match kind {
            MapKind::Filled => layer.geometry.as_ref().and_then(key),
            MapKind::Symbol | MapKind::Line | MapKind::Text | MapKind::Path => None,
        };
        let pane = panes.get(layer.index as usize);
        let outline = match kind {
            MapKind::Filled => pane.and_then(|p| p.outline.clone()),
            MapKind::Symbol | MapKind::Line | MapKind::Text | MapKind::Path => None,
        };
        let opaque = pane.is_some_and(|p| p.opaque);
        // Tableau's halo is round its symbols: an area drawn here as a symbol had none there, nor
        // has a symbol that draws nothing.
        let halo = match (layer.kind, kind) {
            (MapKind::Symbol, MapKind::Symbol) if layer.shape.is_none() => {
                pane.and_then(|p| p.halo.clone())
            }
            _ => None,
        };
        // The slider sizes Tableau's symbols; an area drawn here as a symbol had no symbol size.
        let mark_size = match (layer.kind, kind) {
            (MapKind::Symbol, MapKind::Symbol) => pane.and_then(|p| p.mark_size),
            _ => None,
        };
        Placing {
            spec: MapLayerSpec {
                kind,
                location: layer.location.as_ref().and_then(key),
                geometry: layer.geometry.as_ref().and_then(key),
                area,
                areas,
                outline,
                opaque,
                halo,
                mark_size,
                shape: layer.shape.filter(|_| kind == MapKind::Symbol),
            },
            regions,
            tally,
            countries,
        }
    }

    /// Whether a layer may place a mark at a GeoNames city (CC BY 4.0), so that the map shows its
    /// credit when the data path has not counted the members GeoNames places: the layer's marks
    /// are placed at Tableau's generated coordinates of a city, and the data source does not
    /// confine its cities to the US, whose cities resolve from public-domain data only. Decided
    /// from the plan, not from the members, which a live app reads only when it runs (a filter
    /// can show cities Tableau's opening view does not); so a US city map without a default
    /// country credits GeoNames although its members resolve elsewhere.
    fn may_place_by_geonames(&self, layer: &Drawn) -> bool {
        !self.supplied
            && cities_may_be_geonames(layer.location_role.as_ref(), layer.country.as_deref())
    }

    /// What a layer of `kind` draws, in the diagnostic's words.
    fn drawn_as(&self, layer: &Drawn, kind: MapKind) -> &'static str {
        match kind {
            MapKind::Symbol if layer.shape == Some(MapShape::None) => {
                "marks whose custom shape draws nothing (no symbol; labels and tooltips kept)"
            }
            MapKind::Symbol if layer.built == Some(Built::Point) => {
                "points the data's own coordinates build (MAKEPOINT)"
            }
            MapKind::Symbol if self.supplied => "symbols at the author's coordinates",
            MapKind::Symbol => "symbols at Tableau's generated coordinates",
            MapKind::Filled => "filled outlines joined by area id, else by member name",
            MapKind::Line => "lines the data's own coordinates build (MAKELINE)",
            MapKind::Text => "text centred on each point",
            MapKind::Path => "a line through the points in path order",
        }
    }

    /// The map the chart carries, and the diagnostic saying how it is drawn. A map of one layer
    /// is described by its own fields; a map of several, or one whose query returns several
    /// grains, by a layer each, in the order of the chart's layers (each draws the rows of its
    /// own grain, by the chart layer's color, size and tooltip). `geonames`: how many distinct
    /// city members of the staged data the sheet's query reads a GeoNames city places
    /// ([`crate::data::DataQueries::placed_by_geonames`]), which decides the credit when known;
    /// the plan decides it otherwise ([`Prepared::may_place_by_geonames`]). `look`: Tableau's
    /// background map ([`look`]); `None` draws no land. `panes`: what each of the worksheet's
    /// panes sets for its marks ([`pane_marks`]).
    #[allow(clippy::too_many_arguments)]
    pub fn spec(
        &self,
        fields: &[QueryField],
        fixture: &Fixture,
        chart: &ChartSpec,
        sheet: &str,
        streets: bool,
        geonames: Option<u64>,
        look: Option<Look>,
        panes: &[PaneMarks],
    ) -> (MapSpec, Diagnostic) {
        let several = self.drawn.len() > 1 || chart.grain.is_some();
        let grain_column = chart
            .grain
            .as_ref()
            .and_then(|g| fields.iter().position(|q| &q.key == g));
        // The drawn layers in the chart's order, which lowers them in drawing order.
        let order: Vec<usize> = chart
            .layers
            .iter()
            .filter_map(|l| self.drawn.iter().position(|d| d.index == l.plan_layer))
            .collect();
        let placings: Vec<(usize, Placing)> = order
            .iter()
            .map(|&i| {
                let grain = chart
                    .layers
                    .iter()
                    .find(|l| l.plan_layer == self.drawn[i].index)
                    .and_then(|l| l.grain)
                    .filter(|_| several)
                    .and_then(|g| Some((grain_column?, g)));
                (
                    i,
                    self.placing(&self.drawn[i], fields, fixture, grain, panes),
                )
            })
            .collect();
        let key = |f: &FieldUse| {
            fields
                .iter()
                .find(|q| q.instance == f.instance)
                .map(|q| q.key.clone())
        };
        let finest = placings
            .iter()
            .find(|(i, _)| *i == self.finest)
            .or(placings.first());
        let top_drawn = finest.map_or(&self.drawn[self.finest], |(i, _)| &self.drawn[*i]);
        let finest = finest.map(|(_, p)| p);
        let regions: BTreeMap<String, Vec<String>> = placings
            .iter()
            .flat_map(|(_, p)| p.regions.clone())
            .collect();
        let top = finest.map(|p| p.spec.clone()).unwrap_or(MapLayerSpec {
            kind: MapKind::Symbol,
            location: None,
            geometry: None,
            area: None,
            areas: Vec::new(),
            outline: None,
            opaque: false,
            halo: None,
            mark_size: None,
            shape: None,
        });
        let may_credit = placings
            .iter()
            .any(|(i, _)| self.may_place_by_geonames(&self.drawn[*i]));
        let basemap = look.map(|look| {
            let mut borders = Vec::new();
            if look.country_borders {
                borders.push(BORDERS.to_owned());
            }
            if look.state_borders {
                let mut countries: BTreeSet<String> = placings
                    .iter()
                    .flat_map(|(_, p)| p.countries.iter().cloned())
                    .collect();
                countries.extend(placings.iter().filter_map(|(i, _)| {
                    let name = self.drawn[*i].country.as_deref()?;
                    Some(Gazetteer::regions()?.country_id(name)?.to_owned())
                }));
                if countries.len() <= STATE_BORDER_COUNTRIES {
                    borders.extend(
                        countries
                            .into_iter()
                            .filter(|c| state_borders_bundled(c))
                            .map(|c| format!("borders/{c}.json")),
                    );
                }
            }
            MapBasemap {
                style: look.style,
                washout: look.washout,
                water: look.water,
                borders,
            }
        });
        let spec = MapSpec {
            kind: top.kind,
            location: top.location,
            latitude: key(&self.latitude),
            longitude: key(&self.longitude),
            geometry: top.geometry,
            area: top.area,
            areas: top.areas,
            outline: top.outline,
            opaque: top.opaque,
            // The halo sets the marks off from a background map: without one, Tableau draws none.
            halo: top.halo.filter(|_| look.is_some()),
            mark_size: top.mark_size,
            shape: top.shape,
            background: look.map(|_| COUNTRIES.to_owned()),
            extent: self.extent,
            regions,
            streets,
            credits: if geonames.map_or(may_credit, |n| n > 0) {
                vec![MapCredit::Geonames]
            } else {
                Vec::new()
            },
            layers: if several {
                placings
                    .iter()
                    .map(|(_, p)| MapLayerSpec {
                        halo: p.spec.halo.clone().filter(|_| look.is_some()),
                        ..p.spec.clone()
                    })
                    .collect()
            } else {
                Vec::new()
            },
            basemap,
            dual_axis: self.dual_axis.clone(),
            framed: self.supplied,
            labels_on_marks: false,
            label_ink: None,
        };
        let over = describe_basemap(spec.basemap.as_ref());
        let mut detail = if several {
            let each: Vec<String> = placings
                .iter()
                .map(|(i, p)| {
                    let layer = &self.drawn[*i];
                    match &layer.location_role {
                        Some(role) if layer.built.is_none() => {
                            format!("by {}: {}", role.label(), self.drawn_as(layer, p.spec.kind))
                        }
                        _ => self.drawn_as(layer, p.spec.kind).to_owned(),
                    }
                })
                .collect();
            format!(
                "sheet `{sheet}` is drawn by the experimental map component as {} layers ({}), \
                 {over}",
                placings.len(),
                each.join("; ")
            )
        } else {
            format!(
                "sheet `{sheet}` is drawn by the experimental map component as {}, {over}",
                self.drawn_as(top_drawn, spec.kind)
            )
        };
        for (i, p) in &placings {
            let Some(role) = &self.drawn[*i].location_role else {
                continue;
            };
            let t = p.tally;
            detail.push_str(&format!(
                "; {} of {} distinct {} members resolve in the open gazetteer ({} unresolved, {} \
                 ambiguous)",
                t.resolved,
                t.resolved + t.unresolved + t.ambiguous,
                role.label(),
                t.unresolved,
                t.ambiguous,
            ));
            if t.geonames > 0 {
                detail.push_str(&format!(", {} of them by GeoNames", t.geonames));
            }
        }
        let credit = rfm_geo::credits::geonames_credit();
        match geonames {
            Some(n) if n > 0 => detail.push_str(&format!(
                "; {n} distinct city {} of its data {} placed by GeoNames data (CC BY 4.0): the map \
                 shows the credit `{credit}`",
                if n == 1 { "member" } else { "members" },
                if n == 1 { "is" } else { "are" },
            )),
            Some(_) if may_credit => detail.push_str(
                "; none of the city members of its data is placed by GeoNames data: the map shows \
                 no credit",
            ),
            None if may_credit => detail.push_str(&format!(
                "; its cities may be placed by GeoNames data (CC BY 4.0), which the data path has \
                 not counted: the map shows the credit `{credit}`"
            )),
            _ => {}
        }
        if self.extent.is_some() {
            detail.push_str("; the initial view is the extent the workbook saves");
        }
        if streets {
            detail.push_str(
                "; Tableau's background map shows streets at city scale, which the app does not: \
                 the map says so in its corner at that scale",
            );
        }
        if !self.undrawn.is_empty() {
            detail.push_str(&format!(
                "; {} of its {} layers are not drawn ({})",
                self.undrawn.len(),
                self.layers,
                self.undrawn_described().join("; ")
            ));
        }
        for (i, p) in &placings {
            let layer = &self.drawn[*i];
            if layer.kind == MapKind::Filled && p.spec.kind == MapKind::Symbol {
                match (several, &layer.location_role) {
                    (true, Some(role)) => detail.push_str(&format!(
                        "; no bundled outlines for the members by {}: drawn as symbols",
                        role.label()
                    )),
                    _ => detail.push_str("; no bundled outlines for its members: drawn as symbols"),
                }
            }
        }
        let diagnostic = Diagnostic::warning(codes::MAP_EXPERIMENTAL, detail)
            .with_support(SupportLevel::Approximate)
            .with_node(self.draw.id.clone());
        (spec, diagnostic)
    }
}

/// Whether a layer whose marks are placed at the generated coordinates of members in `role` may
/// place one by the GeoNames cities: its members are cities, and the data source's default
/// country (`country`) does not confine them to the US, whose cities resolve from public-domain
/// data only (`Gazetteer::resolve_in`).
fn cities_may_be_geonames(role: Option<&Role>, country: Option<&str>) -> bool {
    const UNITED_STATES: &str = "840";
    let in_the_us = country
        .and_then(|c| Gazetteer::regions()?.country_id(c))
        .is_some_and(|id| id == UNITED_STATES);
    role.and_then(Role::level) == Some("city") && !in_the_us
}

#[cfg(test)]
mod tests {
    use rfm_ir::workbook::style::{Format, StyleRule};

    use super::{
        HALO, Look, MapStyle, NO_OUTLINE, Role, centres_labels, cities_may_be_geonames,
        finest_place, halo, longitudes, mark_size, opaque, outline, read_look, shows_streets,
        text_color,
    };

    #[test]
    fn a_layer_is_placed_by_its_finest_geographic_dimension_not_an_aggregated_place() {
        use rfm_ir::semantic::ViewRole;
        use rfm_ir::visual::FieldUse;
        use rfm_ir::{NodeId, NodeKind};
        let use_of = |name: &str, role: ViewRole| FieldUse {
            instance: NodeId::root(NodeKind::new("inst"), name),
            field: NodeId::root(NodeKind::new("fld"), name),
            continuous: false,
            role,
        };
        let state = use_of("state", ViewRole::Dimension);
        let city = use_of("city", ViewRole::Measure);
        // A filled map of states whose tooltip lists ATTR(city): the states place the marks.
        let (role, field) =
            finest_place([(Role::State, &state), (Role::City, &city)].into_iter()).unwrap();
        assert_eq!((role, field.field), (Role::State, state.field.clone()));
        // A city that splits the marks is finer than the state.
        let split = use_of("city", ViewRole::Dimension);
        let (role, _) =
            finest_place([(Role::State, &state), (Role::City, &split)].into_iter()).unwrap();
        assert_eq!(role, Role::City);
        // No geographic dimension: the finest place there is.
        let (role, _) = finest_place([(Role::City, &city)].into_iter()).unwrap();
        assert_eq!(role, Role::City);
        assert!(finest_place(std::iter::empty()).is_none());
    }

    #[test]
    fn a_saved_view_is_brought_onto_the_world_the_app_draws() {
        let near = |(w, e): (f64, f64), (ww, we): (f64, f64)| {
            assert!(
                (w - ww).abs() < 1e-9 && (e - we).abs() < 1e-9,
                "{w},{e} against {ww},{we}"
            );
        };
        near(longitudes(-125.0, -67.0), (-125.0, -67.0));
        // Saved a turn east: the same view, not both edges at the antimeridian.
        near(longitudes(232.2, 292.4), (-127.8, -67.6));
        near(longitudes(-523.1, -173.0), (-163.1, -173.0));
        // Past the antimeridian on one side: the view crosses it.
        near(longitudes(-185.6, -125.4), (174.4, -125.4));
        near(longitudes(160.0, 200.0), (160.0, -160.0));
        near(longitudes(-194.0, 212.4), (-180.0, 180.0));
    }

    #[test]
    fn the_basemap_follows_the_map_source_its_style_washout_and_layers() {
        let tableau = ["Tableau".to_owned()];
        let look = |rules: &[StyleRule]| read_look(&tableau, rules);
        assert_eq!(read_look(&[String::new()], &[]), None, "no map source");
        assert_eq!(
            look(&[]),
            Some(Look {
                style: MapStyle::Light,
                washout: 0.0,
                water: true,
                country_borders: true,
                state_borders: true,
            })
        );
        let style = |s: &str| look(&[rule("map", &[("map-style", None, s)])]).map(|l| l.style);
        assert_eq!(
            style(""),
            Some(MapStyle::Normal),
            "the empty style is Normal"
        );
        assert_eq!(style("normal"), Some(MapStyle::Normal));
        assert_eq!(style("dark"), Some(MapStyle::Dark));
        assert_eq!(style("streets"), Some(MapStyle::Streets));
        assert_eq!(style("light"), Some(MapStyle::Light));
        assert_eq!(style("mapbox://styles/x/y"), Some(MapStyle::Light));
        assert_eq!(look(&[rule("map", &[("washout", None, "1.0")])]), None);
        assert_eq!(
            look(&[rule("map", &[("washout", None, "0.54")])]).map(|l| l.washout),
            Some(0.54)
        );
        assert_eq!(
            look(&[rule("map-layer", &[("enabled", Some("tab_base"), "false")])]),
            None
        );
        let all_off = rule(
            "map-layer",
            &[
                ("enabled", Some("background"), "false"),
                ("enabled", Some("water"), "false"),
            ],
        );
        assert_eq!(look(&[all_off]), None, "every saved layer off");
        let some = look(&[rule(
            "map-layer",
            &[
                ("enabled", Some("light-water"), "false"),
                ("enabled", Some("light-admin-0-boundaries"), "false"),
                ("enabled", Some("light-admin-0-boundaries-bg"), "false"),
                ("enabled", Some("admin-1-boundaries"), "true"),
            ],
        )])
        .unwrap();
        assert!(!some.water && !some.country_borders && some.state_borders);
        let legacy = look(&[rule(
            "map-layer",
            &[
                ("enabled", Some("um_adm0_bnd"), "true"),
                ("enabled", Some("light_pp2_statebounds"), "false"),
                ("enabled", Some("pp2_statebounds"), "false"),
            ],
        )])
        .unwrap();
        assert!(legacy.country_borders && !legacy.state_borders);
    }

    #[test]
    fn only_cities_outside_a_us_default_country_credit_geonames() {
        let city = Role::from_semantic_role("[City].[Name]").unwrap();
        assert_eq!(city.level(), Some("city"));
        assert!(cities_may_be_geonames(Some(&city), None));
        assert!(cities_may_be_geonames(Some(&city), Some("France")));
        assert!(!cities_may_be_geonames(Some(&city), Some("United States")));
        for other in ["[Country].[Name]", "[State].[Name]", "[ZipCode].[Name]"] {
            let role = Role::from_semantic_role(other).unwrap();
            assert!(!cities_may_be_geonames(Some(&role), None), "{other}");
        }
        assert!(!cities_may_be_geonames(None, None));
    }

    fn rule(element: &str, formats: &[(&str, Option<&str>, &str)]) -> StyleRule {
        StyleRule {
            element: element.to_owned(),
            formats: formats
                .iter()
                .map(|(attr, id, value)| Format {
                    attr: (*attr).to_owned(),
                    value: Some((*value).to_owned()),
                    field: None,
                    scope: None,
                    class: None,
                    data_class: None,
                    format_id: id.map(str::to_owned),
                    text: None,
                })
                .collect(),
            encodings: Vec::new(),
        }
    }

    #[test]
    fn streets_follow_the_background_map_its_washout_and_its_street_layers() {
        let tableau = ["Tableau".to_owned()];
        assert!(shows_streets(&tableau, &[]));
        assert!(!shows_streets(&[], &[]));
        assert!(!shows_streets(&[String::new()], &[]));
        assert!(!shows_streets(
            &tableau,
            &[rule("map", &[("washout", None, "1.0")])]
        ));
        assert!(shows_streets(
            &tableau,
            &[rule("map", &[("washout", None, "0.5")])]
        ));
        let off = rule(
            "map-layer",
            &[
                ("enabled", Some("road-primary"), "false"),
                ("enabled", Some("bridge-street"), "false"),
                ("enabled", Some("admin-0-boundary"), "true"),
            ],
        );
        assert!(!shows_streets(&tableau, &[off]));
        let one_on = rule(
            "map-layer",
            &[
                ("enabled", Some("road-primary"), "false"),
                ("enabled", Some("road-secondary"), "true"),
            ],
        );
        assert!(shows_streets(&tableau, &[one_on]));
    }

    #[test]
    fn labels_sit_on_the_marks_only_when_the_cell_rule_centres_them_vertically() {
        assert!(!centres_labels(&[]));
        assert!(centres_labels(&[rule(
            "cell",
            &[
                ("text-align", None, "center"),
                ("vertical-align", None, "center")
            ]
        )]));
        assert!(!centres_labels(&[rule(
            "cell",
            &[("vertical-align", None, "bottom")]
        )]));
        assert!(!centres_labels(&[rule(
            "label",
            &[("vertical-align", None, "center")]
        )]));
        assert!(!centres_labels(&[rule(
            "cell",
            &[
                ("vertical-align", None, "center"),
                ("vertical-align", None, "top")
            ]
        )]));
    }

    #[test]
    fn automatic_labels_take_the_sheets_text_colour_else_the_workbooks_and_never_black() {
        let sheet = |c: &str| rule("worksheet", &[("color", None, c)]);
        let all = rule("all", &[("color", None, "#336699")]);
        assert_eq!(text_color(&[], &[]), None);
        assert_eq!(
            text_color(&[sheet("#001A24")], &[]).as_deref(),
            Some("#001a24")
        );
        assert_eq!(
            text_color(&[sheet("#001a24")], &[sheet("#666666")]).as_deref(),
            Some("#666666")
        );
        assert_eq!(
            text_color(std::slice::from_ref(&all), &[]).as_deref(),
            Some("#336699")
        );
        assert_eq!(text_color(&[all, sheet("#000000")], &[]), None);
        assert_eq!(
            text_color(&[rule("cell", &[("color", None, "#ff0000")])], &[]),
            None
        );
    }

    #[test]
    fn an_areas_outline_is_the_border_the_pane_sets_else_tableaus_automatic_one() {
        let mark = |formats: &[(&str, Option<&str>, &str)]| vec![rule("mark", formats)];
        assert_eq!(outline(&[]), None);
        assert_eq!(
            outline(&mark(&[
                ("has-stroke", None, "true"),
                ("stroke-color", None, "#B4B4B4")
            ]))
            .as_deref(),
            Some("#b4b4b4")
        );
        assert_eq!(
            outline(&mark(&[
                ("has-stroke", None, "false"),
                ("stroke-color", None, "#b4b4b4")
            ]))
            .as_deref(),
            Some(NO_OUTLINE)
        );
        // A colour without the border switched on, or a border with no colour written, is the
        // automatic outline.
        assert_eq!(outline(&mark(&[("stroke-color", None, "#b4b4b4")])), None);
        assert_eq!(outline(&mark(&[("has-stroke", None, "true")])), None);
        assert_eq!(
            outline(&[rule("cell", &[("has-stroke", None, "false")])]),
            None
        );
    }

    #[test]
    fn marks_are_opaque_only_when_the_pane_writes_full_opacity() {
        let mark = |value: &str| vec![rule("mark", &[("mark-transparency", None, value)])];
        assert!(!opaque(&[]));
        assert!(opaque(&mark("255")));
        assert!(!opaque(&mark("180")));
        assert!(!opaque(&mark("full")));
    }

    #[test]
    fn a_symbols_halo_is_on_unless_switched_off_or_the_marks_are_written_translucent() {
        let mark = |formats: &[(&str, Option<&str>, &str)]| vec![rule("mark", formats)];
        assert_eq!(halo(&[]).as_deref(), Some(HALO));
        assert_eq!(
            halo(&mark(&[("mark-transparency", None, "255")])).as_deref(),
            Some(HALO)
        );
        assert_eq!(halo(&mark(&[("mark-transparency", None, "224")])), None);
        assert_eq!(halo(&mark(&[("has-halo", None, "false")])), None);
        assert_eq!(
            halo(&mark(&[
                ("has-halo", None, "true"),
                ("halo-color", None, "#F5F5F5"),
                ("mark-transparency", None, "150")
            ]))
            .as_deref(),
            Some("#f5f5f5")
        );
    }

    #[test]
    fn a_panes_mark_size_slider_is_read_when_written_as_a_positive_number() {
        let mark = |value: &str| vec![rule("mark", &[("size", None, value)])];
        assert_eq!(mark_size(&[]), None);
        assert_eq!(mark_size(&mark("1.3509")), Some(1.3509));
        assert_eq!(mark_size(&mark("0")), None);
        assert_eq!(mark_size(&mark("large")), None);
    }
}
