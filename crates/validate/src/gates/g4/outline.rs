//! Painted country and state outlines, compared apart from the coordinates bound to the marks.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_geo::Role;
use rfm_geo::gazetteer::{Gazetteer, Resolution, match_key};
use rfm_geo::outlines::{Outlines, ReadError, Rings};
use rfm_ir::app::{AppInput, Fixture, MapKind, QueryField, QueryModule, SheetModule};
use rfm_ir::gates::{G4aOutline, GateOutcome};
use rfm_ir::semantic::{Field, SemanticModel, ViewRole};
use rfm_ir::visual::Layer;
use serde_json::Value;

use super::{fixture_rows, rfm_layer_prefix, seen_as_written, transparent_as_written};

pub(super) fn applies(sheet: &SheetModule) -> bool {
    sheet
        .chart
        .as_ref()
        .and_then(|c| c.map.as_ref())
        .is_some_and(|map| {
            if map.layers.is_empty() {
                map.kind == MapKind::Filled
            } else {
                map.layers.iter().any(|layer| layer.kind == MapKind::Filled)
            }
        })
}

pub(super) struct Reference<'a> {
    source: Option<(&'a SemanticModel, &'a Path)>,
    outlines: OnceCell<Result<Outlines, ReadError>>,
}

impl<'a> Reference<'a> {
    pub(super) const fn new(source: Option<(&'a SemanticModel, &'a Path)>) -> Self {
        Self {
            source,
            outlines: OnceCell::new(),
        }
    }

    pub(super) fn check(
        &self,
        input: &AppInput,
        sheet: &SheetModule,
        charts: &[(&str, &Value)],
    ) -> Vec<G4aOutline> {
        self.check_with_gazetteer(input, sheet, charts, Gazetteer::regions())
    }

    pub(super) fn check_with_gazetteer(
        &self,
        input: &AppInput,
        sheet: &SheetModule,
        charts: &[(&str, &Value)],
        gazetteer: Option<&Gazetteer>,
    ) -> Vec<G4aOutline> {
        let Some((spec, map)) = sheet
            .chart
            .as_ref()
            .and_then(|c| Some((c, c.map.as_ref()?)))
        else {
            return Vec::new();
        };
        let mut results = Vec::new();
        for (index, layer) in spec.layers.iter().enumerate() {
            let (kind, areas, geometry) = if map.layers.is_empty() {
                (map.kind, &map.areas, map.geometry.as_deref())
            } else if let Some(draw) = map.layers.get(index) {
                (draw.kind, &draw.areas, draw.geometry.as_deref())
            } else {
                results.push(not_checked(
                    layer.plan_layer,
                    "the chart layer has no corresponding map layer",
                ));
                continue;
            };
            if kind != MapKind::Filled {
                continue;
            }
            let context = || {
                if spec.grain.is_none() && spec.layers.len() > 1 {
                    return Err(Unavailable::NotChecked(
                        "multiple map layers have no grain column".into(),
                    ));
                }
                if self.source.is_none() {
                    // Without source fields, only the dedicated outline files identify these levels.
                    match areas.as_slice() {
                        [area] if area == "counties/840.json" => {
                            return Err(outside_scope("county"));
                        }
                        [area] if area == "metros/840.json" => {
                            return Err(outside_scope("metro (CBSA/MSA)"));
                        }
                        _ => {}
                    }
                }
                let (model, packages) = self
                    .source
                    .ok_or("source geographic fields are unavailable")?;
                let plan = sheet
                    .plan
                    .as_ref()
                    .and_then(|p| p.layers.iter().find(|l| l.index == layer.plan_layer))
                    .ok_or("the source marks card is unavailable")?;
                let query = input
                    .query(&sheet.query)
                    .ok_or("the query is unavailable")?;
                let fixture = input
                    .fixture(&sheet.query)
                    .filter(|f| f.missing.is_none())
                    .ok_or("Tableau's captured rows are unavailable")?;
                let fields = Pairing::new(plan, model, query, fixture, geometry)?;
                let rows = fixture_rows(fixture, query, sheet, &BTreeMap::new());
                if spec.grain.as_ref().is_some_and(|key| {
                    layer.grain.is_none()
                        || rows.iter().any(|row| {
                            let grain = row.get(key).and_then(Value::as_u64);
                            grain.is_none()
                                || unique(
                                    spec.layers
                                        .iter()
                                        .filter(|l| l.grain.map(u64::from) == grain),
                                )
                                .is_none()
                        })
                }) {
                    return Err(
                        "captured rows cannot be assigned uniquely to the map's grains".into(),
                    );
                }
                Ok::<_, Unavailable>((fields, rows, packages, transparent_as_written(Some(plan))))
            };
            let (fields, rows, packages, as_written) = match context() {
                Ok(context) => context,
                Err(reason) => {
                    results.push(match reason {
                        Unavailable::Undecided(reason) => unavailable(layer.plan_layer, &reason),
                        Unavailable::NotChecked(reason) => not_checked(layer.plan_layer, &reason),
                    });
                    continue;
                }
            };
            if charts.is_empty() {
                results.push(unavailable(layer.plan_layer, "the map did not render"));
                continue;
            }
            let assets = packages.join("kit").join("geo");
            let outlines = self
                .outlines
                .get_or_init(|| Outlines::read(&assets))
                .as_ref()
                .map_err(|error| {
                    let file = error.path.strip_prefix(&assets).unwrap_or(Path::new(""));
                    let relative = file.to_string_lossy().replace('\\', "/");
                    format!(
                        "the bundled outlines could not be read (geo/{relative}): {}",
                        error.message
                    )
                });
            for &(dashboard, chart) in charts {
                let mut check = if chart["status"] != "rendered" {
                    unavailable(layer.plan_layer, "the map did not render")
                } else {
                    let rows = rows.iter().filter(|row| {
                        spec.grain.as_ref().is_none_or(|key| {
                            row.get(key).and_then(Value::as_u64) == layer.grain.map(u64::from)
                        })
                    });
                    fields.compare(
                        layer.plan_layer,
                        rows,
                        painted(chart, index, as_written),
                        gazetteer,
                        outlines.as_ref().copied().map_err(String::as_str),
                    )
                };
                check.dashboard = Some(dashboard.to_owned());
                results.push(check);
            }
        }
        results
    }
}

enum Unavailable {
    Undecided(String),
    NotChecked(String),
}

fn outside_scope(level: &str) -> Unavailable {
    Unavailable::NotChecked(format!(
        "the {level} level is outside the country and state outline check"
    ))
}

impl From<&str> for Unavailable {
    fn from(reason: &str) -> Self {
        Self::Undecided(reason.to_owned())
    }
}

fn unavailable(layer: u32, reason: &str) -> G4aOutline {
    G4aOutline {
        layer,
        dashboard: None,
        outcome: GateOutcome::NotEvaluable,
        not_checked: false,
        expected: 0,
        unknown: 0,
        rendered: 0,
        matched: 0,
        details: vec![reason.to_owned()],
    }
}

fn not_checked(layer: u32, reason: &str) -> G4aOutline {
    G4aOutline {
        not_checked: true,
        ..unavailable(layer, reason)
    }
}

struct Pairing<'a> {
    level: &'static str,
    place: &'a QueryField,
    parent: Option<(&'a QueryField, &'a Field)>,
    place_field: &'a Field,
    default_country: Option<&'a str>,
    axes: [&'a str; 2],
    keys: Vec<&'a str>,
}

fn unique<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

impl<'a> Pairing<'a> {
    fn new(
        plan: &Layer,
        model: &'a SemanticModel,
        query: &'a QueryModule,
        fixture: &Fixture,
        geometry: Option<&str>,
    ) -> Result<Self, Unavailable> {
        let mut places = BTreeMap::new();
        for field in plan.channels.iter().map(|b| &b.field) {
            if let Some(base) = model.field(&field.field)
                && let Some(role) = base
                    .geographic_role
                    .as_deref()
                    .and_then(Role::from_semantic_role)
                && role.is_place()
            {
                places.insert(&field.instance, (role, base, field.role));
            }
        }
        let dimensions = places
            .values()
            .any(|(_, _, role)| *role == ViewRole::Dimension);
        let finest = places
            .values()
            .filter(|(_, _, role)| !dimensions || *role == ViewRole::Dimension)
            .map(|(role, _, _)| role.fineness())
            .max()
            .ok_or("the source layer names no place")?;
        let mut finest_fields = places.iter().filter(|(_, (role, _, view))| {
            role.fineness() == finest && (!dimensions || *view == ViewRole::Dimension)
        });
        let (place_id, (role, place_field, _)) = finest_fields
            .next()
            .ok_or("the source layer names no place")?;
        let level = match role {
            Role::Country => "country",
            Role::State => "state",
            _ => {
                if *role == Role::Cbsa {
                    return Err(outside_scope("metro (CBSA/MSA)"));
                }
                let label = if finest_fields.any(|(_, (other, _, _))| other != role) {
                    "unsupported geographic".to_owned()
                } else {
                    role.label()
                };
                return Err(outside_scope(&label));
            }
        };
        if finest_fields.next().is_some() {
            return Err("the source layer's geographic field is ambiguous".into());
        }
        let captured = |f: &&QueryField| {
            fixture.columns.iter().filter(|c| **c == f.column).count() == 1
                && !fixture.missing_columns.contains(&f.column)
                && fixture
                    .unjudged
                    .as_ref()
                    .is_none_or(|u| !u.cells.contains_key(&f.column))
        };
        let by_instance =
            |id| unique(query.fields.iter().filter(|f| &f.instance == id)).filter(captured);
        let place = by_instance(*place_id).ok_or("the place column was not uniquely captured")?;
        let mut parents = places.iter().filter(|(_, (r, _, _))| *r == Role::Country);
        let parent = if level == "state" {
            if let Some((id, (_, base, _))) = parents.next() {
                if parents.next().is_some() {
                    return Err("the country field is ambiguous".into());
                }
                Some((
                    by_instance(*id).ok_or("the country column was not uniquely captured")?,
                    *base,
                ))
            } else {
                None
            }
        } else {
            None
        };
        let default_country = model
            .datasources
            .iter()
            .find(|d| d.name == place_field.datasource)
            .and_then(|d| d.default_country.as_deref());
        let coordinate = |name| {
            unique(query.fields.iter().filter(|f| {
                let local = f
                    .tableau_id
                    .rsplit("].[")
                    .next()
                    .unwrap_or(&f.tableau_id)
                    .trim_matches(['[', ']']);
                local.split(':').nth(1).unwrap_or(local) == name
            }))
            .filter(captured)
            .map(|f| f.key.as_str())
        };
        let axes = [
            coordinate("Longitude (generated)"),
            coordinate("Latitude (generated)"),
        ];
        let [Some(x), Some(y)] = axes else {
            return Err("Tableau's generated point was not uniquely captured".into());
        };
        let mut keys = BTreeSet::from([place.key.as_str()]);
        keys.extend(parent.map(|(f, _)| f.key.as_str()));
        for id in &plan.detail {
            // A fill's generated geometry is a value at the place grain, not part of its key.
            if unique(query.fields.iter().filter(|f| &f.instance == id))
                .is_some_and(|f| geometry == Some(f.key.as_str()))
            {
                continue;
            }
            keys.insert(
                &by_instance(id)
                    .ok_or("a field at the layer's grain was not uniquely captured")?
                    .key,
            );
        }
        Ok(Self {
            level,
            place,
            parent,
            place_field,
            default_country,
            axes: [x, y],
            keys: keys.into_iter().collect(),
        })
    }

    fn compare<'r>(
        &self,
        layer: u32,
        rows: impl Iterator<Item = &'r BTreeMap<String, Value>>,
        marks: impl Iterator<Item = (bool, &'r Value)>,
        gazetteer: Option<&Gazetteer>,
        outlines: Result<&Outlines, &str>,
    ) -> G4aOutline {
        let mut check = G4aOutline {
            layer,
            dashboard: None,
            outcome: GateOutcome::Pass,
            not_checked: false,
            expected: 0,
            unknown: 0,
            rendered: 0,
            matched: 0,
            details: Vec::new(),
        };
        let mut wrong = Vec::new();
        let mut undecided = Vec::new();
        let mut expected = BTreeMap::new();
        let mut incomplete = false;
        for row in rows {
            let unknown = row.get(&self.place.key).is_some_and(blank)
                || self.axes.iter().all(|k| row.get(*k) == Some(&Value::Null));
            let captured = if unknown {
                check.unknown += 1;
                Captured::Unknown
            } else {
                check.expected += 1;
                match self.resolve(row, gazetteer, outlines) {
                    Ok(place) => Captured::Known(place),
                    Err(reason) => {
                        remember(&mut undecided, &reason);
                        Captured::Undecided
                    }
                }
            };
            if let Some(key) = self.key(|k| row.get(k)) {
                match expected.entry(key) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(captured);
                    }
                    std::collections::btree_map::Entry::Occupied(mut slot) => {
                        slot.insert(Captured::Ambiguous);
                        remember(&mut undecided, "ambiguous captured mark key");
                    }
                }
            } else {
                incomplete = true;
                remember(&mut undecided, "a captured row has no complete mark key");
            }
        }
        for (shape_mark, datum) in marks {
            check.rendered += 1;
            let key = self.key(|k| datum.get(k));
            match key.as_ref().and_then(|k| expected.get_mut(k)) {
                Some(captured) => match captured {
                    Captured::Known(place) => {
                        match self.verify(place, datum, shape_mark) {
                            Ok(()) => check.matched += 1,
                            Err(reason) => remember(&mut wrong, &reason),
                        }
                        *captured = Captured::Paired;
                    }
                    Captured::Unknown => remember(
                        &mut wrong,
                        "a visible mark was painted for an unknown captured row",
                    ),
                    Captured::Undecided | Captured::Ambiguous => {
                        // Shape can be checked without knowing the expected feature ID or geometry.
                        if let Err(reason) = painted_polygons(datum, shape_mark) {
                            remember(&mut wrong, reason);
                        }
                        // Marks with an ambiguous key may belong to different captured rows.
                        if matches!(captured, Captured::Undecided) {
                            *captured = Captured::Paired;
                        }
                    }
                    Captured::Paired => {
                        remember(&mut wrong, "a visible mark has no unique captured row")
                    }
                },
                None if incomplete => {}
                None => remember(&mut wrong, "a visible mark has no unique captured row"),
            }
        }
        if expected
            .values()
            .any(|row| matches!(row, Captured::Known(_)))
        {
            remember(&mut wrong, "captured rows have no visible mark");
        }
        if check.expected == 0 && check.rendered == 0 {
            if check.unknown == 0 {
                return unavailable(layer, "no captured rows or visible marks at this grain");
            }
            return G4aOutline {
                unknown: check.unknown,
                ..not_checked(layer, "all captured rows are unknown")
            };
        }
        check.outcome = if !wrong.is_empty() {
            GateOutcome::Fail
        } else if !undecided.is_empty() {
            GateOutcome::NotEvaluable
        } else {
            GateOutcome::Pass
        };
        check.details = wrong.into_iter().chain(undecided).take(5).collect();
        check
    }

    fn point(&self, row: &BTreeMap<String, Value>) -> Option<[f64; 2]> {
        let [Some(x), Some(y)] = self.axes.map(|k| row.get(k).and_then(Value::as_f64)) else {
            return None;
        };
        let x = x % 360.0;
        let x = if x > 180.0 {
            x - 360.0
        } else if x < -180.0 {
            x + 360.0
        } else {
            x
        };
        Some([x, y])
    }

    fn key<'r>(&self, get: impl Fn(&str) -> Option<&'r Value>) -> Option<Vec<String>> {
        self.keys
            .iter()
            .map(|k| get(k).map(super::canonical))
            .collect()
    }

    fn resolve<'r>(
        &self,
        row: &BTreeMap<String, Value>,
        gazetteer: Option<&'r Gazetteer>,
        outlines: Result<&'r Outlines, &str>,
    ) -> Result<Known<'r>, String> {
        let gazetteer = gazetteer.ok_or("the bundled gazetteer could not be read")?;
        let name = row
            .get(&self.place.key)
            .and_then(text)
            .ok_or("a captured row's place is not text or a number")?;
        let point = self
            .point(row)
            .ok_or("a captured row has no numeric Tableau point")?;
        let parent = self
            .parent
            .map(|(f, base)| {
                let name = row
                    .get(&f.key)
                    .and_then(text)
                    .filter(|name| !name.trim().is_empty())
                    .ok_or("a captured row has no country")?;
                let name = spelling(gazetteer, "country", base, &name);
                gazetteer
                    .country_id(&name)
                    .map(|_| name)
                    .ok_or("the captured country does not resolve uniquely")
            })
            .transpose()?;
        let default = self
            .default_country
            .filter(|_| parent.is_none() && self.level == "state");
        if default.is_some_and(|name| gazetteer.country_id(name).is_none()) {
            return Err("the source's default country does not resolve uniquely".into());
        }
        let Resolution::Resolved(entry) = gazetteer.resolve_in(
            self.level,
            &spelling(gazetteer, self.level, self.place_field, &name),
            parent.as_deref(),
            default,
        ) else {
            return Err(format!(
                "the captured {} does not resolve uniquely",
                self.level
            ));
        };
        let outline = outlines?
            .get(&entry.id)
            .ok_or_else(|| format!("no bundled outline for {}", entry.id))?;
        Ok(Known {
            id: &entry.id,
            outline,
            point,
        })
    }

    fn verify(&self, place: &Known<'_>, datum: &Value, shape_mark: bool) -> Result<(), String> {
        let polygons = painted_polygons(datum, shape_mark)?;
        let shape = &datum["__rfm_map_shape"];
        if shape["id"] != place.id {
            return Err(format!(
                "expected {} outline {}; painted feature ID was {}",
                self.level, place.id, shape["id"]
            ));
        }
        if place.outline != polygons.as_slice() {
            return Err(format!(
                "the painted geometry differs from bundled outline {}",
                place.id
            ));
        }
        if !polygons.iter().any(|rings| interior(rings, place.point)) {
            return Err(format!(
                "Tableau's captured point is not inside outline {}",
                place.id
            ));
        }
        Ok(())
    }
}

fn painted_polygons(datum: &Value, shape_mark: bool) -> Result<Vec<Rings>, &'static str> {
    let shape = &datum["__rfm_map_shape"];
    if !shape_mark || shape["type"] != "Feature" {
        return Err("the visible mark has no painted outline feature");
    }
    polygons(&shape["geometry"]).ok_or("the painted feature has no polygon geometry")
}

struct Known<'a> {
    id: &'a str,
    outline: &'a [Rings],
    point: [f64; 2],
}

enum Captured<'a> {
    Known(Known<'a>),
    Unknown,
    Undecided,
    Ambiguous,
    Paired,
}

fn remember(reasons: &mut Vec<String>, reason: &str) {
    if reasons.len() < 5 && !reasons.iter().any(|r| r == reason) {
        reasons.push(reason.to_owned());
    }
}

fn blank(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty())
}

fn text(value: &Value) -> Option<std::borrow::Cow<'_, str>> {
    match value {
        Value::String(s) => Some(s.as_str().into()),
        Value::Number(n) => Some(n.to_string().into()),
        _ => None,
    }
}

fn spelling(gazetteer: &Gazetteer, level: &str, field: &Field, member: &str) -> String {
    let member = match_key(member);
    field
        .location_matches
        .iter()
        .rev()
        .find_map(|(name, place)| {
            if match_key(name) != member {
                return None;
            }
            let key = match_key(place);
            (key != member && !gazetteer.spelled(level, place).is_empty()).then_some(key)
        })
        .unwrap_or(member)
}

fn painted(chart: &Value, layer: usize, as_written: bool) -> impl Iterator<Item = (bool, &Value)> {
    let prefix = format!("{}{layer}_", rfm_layer_prefix());
    chart["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |mark| {
            mark["name"]
                .as_str()
                .and_then(|n| n.strip_prefix(&prefix))
                .and_then(|n| n.strip_suffix("_marks"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        })
        .flat_map(move |mark| {
            seen_as_written(
                mark["items"].as_array().map_or(&[], Vec::as_slice),
                as_written,
            )
            .map(move |item| (mark["markType"] == "shape", &item["datum"]))
        })
}

fn polygons(geometry: &Value) -> Option<Vec<Rings>> {
    let polygon = |value: &Value| serde_json::from_value::<Rings>(value.clone()).ok();
    match geometry["type"].as_str()? {
        "Polygon" => Some(vec![polygon(&geometry["coordinates"])?]),
        "MultiPolygon" => geometry["coordinates"]
            .as_array()?
            .iter()
            .map(polygon)
            .collect(),
        _ => None,
    }
}

#[allow(
    clippy::float_cmp,
    reason = "exact point-on-edge test; no distance allowance"
)]
pub(super) fn interior(rings: &Rings, [x, y]: [f64; 2]) -> bool {
    let inside = |ring: &[[f64; 2]]| {
        let mut odd = false;
        if ring.len() < 4 || ring.first() != ring.last() {
            return None;
        }
        for pair in ring.windows(2) {
            let ([a, b], [c, d]) = (pair[0], pair[1]);
            if (x - a) * (d - b) == (y - b) * (c - a)
                && (a.min(c)..=a.max(c)).contains(&x)
                && (b.min(d)..=b.max(d)).contains(&y)
            {
                return None;
            }
            if (b > y) != (d > y) && x < (c - a) * (y - b) / (d - b) + a {
                odd = !odd;
            }
        }
        Some(odd)
    };
    rings.split_first().is_some_and(|(outer, holes)| {
        inside(outer) == Some(true) && holes.iter().all(|hole| inside(hole) == Some(false))
    })
}
