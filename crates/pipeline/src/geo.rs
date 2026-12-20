//! Gate G1 on a map's query (experimental, behind the maps switch): the generated latitude and
//! longitude are left out of the row comparison and judged apart by the geographic rule
//! (`rfm_validate::gates::g1::geo`, `docs/spikes/maps.md`), member by member, against Tableau's
//! own coordinates in its summary data. A query without a generated coordinate is judged by
//! [`g1::evaluate`] alone, unchanged.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use rfm_geo::gazetteer::{Gazetteer, Resolution};
use rfm_geo::outlines::Outlines;
use rfm_ir::gates::{Cell, ColumnRule, G1Class, G1Report, GateOutcome, IgnoredCandidate};
use rfm_ir::oracle::{EvidenceCapture, OracleCapture};
use rfm_ir::plan::{ColumnRef, ExprNode, Literal, QueryPlan, ResultSource, ScalarType};
use rfm_validate::gates::g1::geo::{self, GeoMember, GeoReport, GeoRule, Placed, Verdict};
use rfm_validate::gates::g1::{self, Candidate, G1Options, OracleTable};

/// A generated field of Tableau's geographic database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Generated {
    Latitude,
    Longitude,
    Geometry,
}

/// The generated field a field identifier or name stands for: `[ds].[Latitude (generated)]`,
/// `Latitude (generated)`, `[ds].[avg:Latitude (generated):qk]`.
fn generated(field: &str) -> Option<Generated> {
    let local = field.rsplit("].[").next().unwrap_or(field);
    let local = local.trim_start_matches('[').trim_end_matches(']');
    let parts: Vec<&str> = local.split(':').collect();
    let name = if parts.len() == 3 { parts[1] } else { local };
    match name {
        "Latitude (generated)" => Some(Generated::Latitude),
        "Longitude (generated)" => Some(Generated::Longitude),
        "Geometry (generated)" => Some(Generated::Geometry),
        _ => None,
    }
}

const IGNORED: &str = "a generated coordinate: Tableau's point and the app's gazetteer's point \
                       differ by design, so it is judged apart by the geographic rule";

const SPATIAL: &str = "a spatial value (a point a calculation builds): the marks it places are \
                       judged by their generated coordinates";

/// The relative tolerance of a coordinate a calculation builds (`MAKEPOINT`): Tableau keeps a
/// point's coordinates as single-precision numbers (0.6 comes back as 0.600000028849655), a
/// relative error up to 6e-8.
const POINT_RELATIVE_TOLERANCE: f64 = 1e-6;

/// The generated field result column `i` stands for, when the plan places it from the
/// gazetteer: an area always; a coordinate when its measure (or grouping) reads the gazetteer's
/// column of that name. A coordinate a calculation builds with `MAKEPOINT` reads the data or
/// literals (`planner/makepoint.rs`) and is compared as any other value.
fn geocoded(query: &QueryPlan, i: usize) -> Option<Generated> {
    let r = &query.result[i];
    let g = generated(&r.oracle_field)?;
    if g == Generated::Geometry {
        return Some(g);
    }
    let gazetteer_column = |column: &ColumnRef| {
        column.column.starts_with("Latitude (generated)")
            || column.column.starts_with("Longitude (generated)")
    };
    let from_gazetteer = match &r.source {
        ResultSource::GroupBy { column } => gazetteer_column(column),
        ResultSource::Measure { name } => query
            .measures
            .iter()
            .find(|m| &m.name == name)
            .is_none_or(|m| match &m.expr.node {
                ExprNode::Aggregate { arg, .. } => {
                    matches!(&arg.node, ExprNode::Column { column } if gazetteer_column(column))
                }
                _ => false,
            }),
        _ => true,
    };
    from_gazetteer.then_some(g)
}

/// The candidate columns and oracle columns of a query whose marks a calculation's point places
/// (`MAKEPOINT`): the point itself is left out on both sides (Tableau lists it as a spatial
/// value; the plan carries it as a null text), and the generated coordinates, data here, are
/// mapped to Tableau's generated columns and compared with the single-precision tolerance.
fn points(query: &QueryPlan, candidate: &mut Candidate, oracle: Option<&OracleTable>) {
    let mut built = false;
    for (i, r) in query.result.iter().enumerate() {
        let Some(g) = generated(&r.oracle_field) else {
            continue;
        };
        if geocoded(query, i).is_some() {
            continue;
        }
        built = true;
        let tableau = oracle.and_then(|o| {
            o.columns.iter().find_map(|c| {
                let id = c.field_id.clone().unwrap_or_else(|| c.field_name.clone());
                (generated(&id).or_else(|| generated(&c.field_name)) == Some(g)).then_some(id)
            })
        });
        if let Some(id) = tableau {
            candidate.mapping.columns.retain(|rule| {
                rule.candidate.as_deref() != Some(r.name.as_str()) && rule.oracle != id
            });
            candidate
                .mapping
                .columns
                .push(ColumnRule::new(id, r.name.clone()));
        }
        for rule in &mut candidate.mapping.columns {
            if rule.candidate.as_deref() == Some(r.name.as_str())
                && rule.relative_tolerance.is_none()
            {
                rule.relative_tolerance = Some(POINT_RELATIVE_TOLERANCE);
            }
        }
    }
    if !built {
        return;
    }
    // The point's own measure: a null text (`Sheet::point_value`).
    for r in &query.result {
        let ResultSource::Measure { name } = &r.source else {
            continue;
        };
        let null_text = query.measures.iter().any(|m| {
            &m.name == name
                && m.expr.value_type == ScalarType::String
                && matches!(
                    &m.expr.node,
                    ExprNode::Literal {
                        value: Literal::Null
                    }
                )
        });
        if !null_text {
            continue;
        }
        candidate
            .mapping
            .columns
            .retain(|rule| rule.candidate.as_deref() != Some(r.name.as_str()));
        candidate.mapping.ignore_candidate.push(IgnoredCandidate {
            column: r.name.clone(),
            reason: SPATIAL.to_owned(),
        });
    }
    let Some(oracle) = oracle else {
        return;
    };
    for column in &oracle.columns {
        let id = column
            .field_id
            .clone()
            .unwrap_or_else(|| column.field_name.clone());
        if !column.data_type.eq_ignore_ascii_case("spatial") || generated(&id).is_some() {
            continue;
        }
        let mut dropped: Vec<String> = Vec::new();
        candidate.mapping.columns.retain(|rule| {
            if rule.oracle == id {
                dropped.extend(rule.candidate.clone());
                false
            } else {
                true
            }
        });
        for name in dropped {
            candidate.mapping.ignore_candidate.push(IgnoredCandidate {
                column: name,
                reason: SPATIAL.to_owned(),
            });
        }
        candidate
            .mapping
            .columns
            .push(ColumnRule::ignored(id, SPATIAL));
    }
}

/// G1 on a planned query's candidate, with the geographic rule when the query places marks at
/// generated coordinates: the report, and the geographic report when the rule ran. The
/// evidence beside the capture, when there is one, decides the layer-null rule
/// ([`g1::evaluate_with_evidence`]).
#[must_use]
pub fn evaluate(
    (capture, evidence): (&OracleCapture, Option<&EvidenceCapture>),
    scenario: &str,
    worksheet: &str,
    query: &QueryPlan,
    candidate: Candidate,
) -> (G1Report, Option<GeoReport>) {
    let geo_columns: Vec<(usize, Generated)> = (0..query.result.len())
        .filter_map(|i| geocoded(query, i).map(|g| (i, g)))
        .collect();
    let built = query
        .result
        .iter()
        .enumerate()
        .any(|(i, r)| generated(&r.oracle_field).is_some() && geocoded(query, i).is_none());
    if geo_columns.is_empty() {
        let mut candidate = candidate;
        if built {
            let oracle = g1::oracle_data(capture, scenario, worksheet).ok();
            points(query, &mut candidate, oracle.as_ref().map(|o| &o.table));
        }
        let report = g1::evaluate_with_evidence(
            capture,
            evidence,
            scenario,
            worksheet,
            Some(&candidate),
            &G1Options::default(),
        );
        return (report, None);
    }
    let oracle = g1::oracle_data(capture, scenario, worksheet).ok();
    let mut candidate = candidate;
    for &(i, _) in &geo_columns {
        let name = &query.result[i].name;
        candidate
            .mapping
            .columns
            .retain(|rule| rule.candidate.as_deref() != Some(name.as_str()));
        candidate.mapping.ignore_candidate.push(IgnoredCandidate {
            column: name.clone(),
            reason: IGNORED.to_owned(),
        });
    }
    if let Some(oracle) = &oracle {
        for column in &oracle.table.columns {
            let id = column
                .field_id
                .clone()
                .unwrap_or_else(|| column.field_name.clone());
            let is_generated = generated(&id)
                .or_else(|| generated(&column.field_name))
                .is_some();
            if is_generated && !candidate.mapping.columns.iter().any(|r| r.oracle == id) {
                candidate
                    .mapping
                    .columns
                    .push(ColumnRule::ignored(id, IGNORED));
            }
        }
    }
    let mut report = g1::evaluate_with_evidence(
        capture,
        evidence,
        scenario,
        worksheet,
        Some(&candidate),
        &G1Options::default(),
    );
    let Some(oracle) = oracle else {
        return (report, None);
    };
    let members = match members(query, &geo_columns, &candidate, &oracle.table) {
        Ok(members) => members,
        Err(reason) => {
            report.notes.push(format!(
                "geographic rule (experimental maps) not applied: {reason}"
            ));
            return (report, None);
        }
    };
    let Some(outlines) = outlines() else {
        // An area is judged by its outline; a verdict must not depend on where the command runs.
        report.notes.push(
            "geographic rule (experimental maps) not applied: the kit's outlines \
             (packages/kit/geo) were not found; set RFM_PACKAGES_DIR"
                .to_owned(),
        );
        return (report, None);
    };
    let outlines = Some(outlines);
    let outside = |id: &str, latitude: f64, longitude: f64| {
        outlines
            .and_then(|o| o.get(id))
            .map(|polygons| geo::outside_polygons_km(polygons, latitude, longitude))
    };
    let geo = geo::check(&members, true, GeoRule::default(), &outside);
    fold(&mut report, &geo);
    (report, Some(geo))
}

/// The geographic report's outcome in G1's: a note always, and a failure of class
/// [`G1Class::GeographicPosition`] when the rule fails on a report that otherwise passes or
/// fails.
fn fold(report: &mut G1Report, geo: &GeoReport) {
    let differently = Differently::of(geo);
    let mut note = format!(
        "geographic rule (experimental maps): {} marks, {} placed by both, {} within the margin \
         ({} by outline within {} km, the rest within {} km), {} placed by Tableau only ({} \
         ambiguous by name), {} placed by us and unknown to Tableau, {} unknown to both",
        geo.members,
        geo.resolved,
        geo.within,
        geo.by_outline,
        geo.rule.area_margin_km,
        geo.rule.point_margin_km,
        differently.tableau_only.len(),
        differently.ambiguous,
        differently.app_only.len(),
        geo.unknown,
    );
    // Each member placed by one side only, by name: neither is a difference a viewer can miss.
    if !differently.app_only.is_empty() {
        note.push_str(&format!(
            "; placed by us, unknown to Tableau: {}",
            differently.app_only.join("; ")
        ));
    }
    if !differently.tableau_only.is_empty() {
        note.push_str(&format!(
            "; placed by Tableau, unknown to us: {}",
            differently.tableau_only.join("; ")
        ));
    }
    report.notes.push(note);
    if geo.outcome == GateOutcome::Fail && report.outcome != GateOutcome::NotEvaluable {
        report.outcome = GateOutcome::Fail;
        if !report.classes.contains(&G1Class::GeographicPosition) {
            report.classes.push(G1Class::GeographicPosition);
            report.classes.sort();
        }
    }
}

/// The members of the view as both sides place them, paired by the texts of the candidate's
/// text dimensions (each matched to Tableau's column of the same field).
fn members(
    query: &QueryPlan,
    geo_columns: &[(usize, Generated)],
    candidate: &Candidate,
    oracle: &OracleTable,
) -> Result<Vec<GeoMember>, String> {
    let find = |g: Generated| geo_columns.iter().find(|(_, x)| *x == g).map(|(i, _)| *i);
    let (Some(lat), Some(lon)) = (find(Generated::Latitude), find(Generated::Longitude)) else {
        return Err("the query has no generated latitude and longitude".to_owned());
    };
    let area = find(Generated::Geometry);
    let oracle_index = |field: &str| {
        oracle
            .columns
            .iter()
            .position(|c| c.field_id.as_deref() == Some(field))
            .or_else(|| oracle.columns.iter().position(|c| c.field_name == field))
    };
    let oracle_generated = |g: Generated| {
        oracle.columns.iter().position(|c| {
            generated(c.field_id.as_deref().unwrap_or_default()) == Some(g)
                || generated(&c.field_name) == Some(g)
        })
    };
    let (Some(o_lat), Some(o_lon)) = (
        oracle_generated(Generated::Latitude),
        oracle_generated(Generated::Longitude),
    ) else {
        return Err("Tableau's summary data has no generated latitude and longitude".to_owned());
    };
    let mut keys: Vec<(usize, usize)> = Vec::new();
    for (i, r) in query.result.iter().enumerate() {
        if matches!(r.source, ResultSource::GroupBy { .. })
            && r.value_type == ScalarType::String
            && generated(&r.oracle_field).is_none()
        {
            let Some(o) = oracle_index(&r.oracle_field) else {
                return Err(format!("Tableau has no column for `{}`", r.name));
            };
            keys.push((i, o));
        }
    }
    if keys.is_empty() {
        return Err("the view has no text member to pair the two sides by".to_owned());
    }
    let text = |cell: Option<&Cell>| match cell {
        Some(Cell::Text(s)) => s.clone(),
        Some(Cell::Null) | None => String::new(),
        Some(other) => format!("{other:?}"),
    };
    let real = |cell: Option<&Cell>| match cell {
        Some(Cell::Real(v)) => Some(*v),
        #[allow(clippy::cast_precision_loss, reason = "a coordinate")]
        Some(Cell::Integer(v)) => Some(*v as f64),
        _ => None,
    };
    let mut tableau: BTreeMap<Vec<String>, Option<(f64, f64)>> = BTreeMap::new();
    for row in &oracle.rows {
        let key: Vec<String> = keys.iter().map(|&(_, o)| text(row.get(o))).collect();
        let point = real(row.get(o_lat)).zip(real(row.get(o_lon)));
        let entry = tableau.entry(key).or_insert(point);
        if entry.is_none() {
            *entry = point;
        }
    }
    let gazetteer = gazetteer();
    let mut app: BTreeMap<Vec<String>, Option<Placed>> = BTreeMap::new();
    for row in &candidate.table.rows {
        let key: Vec<String> = keys.iter().map(|&(c, _)| text(row.get(c))).collect();
        let placed = real(row.get(lat))
            .zip(real(row.get(lon)))
            .map(|(latitude, longitude)| {
                let area = area
                    .and_then(|a| match row.get(a) {
                        Some(Cell::Text(id)) if !id.is_empty() => Some(id.clone()),
                        _ => None,
                    })
                    .or_else(|| area_of(gazetteer, &key, latitude, longitude));
                Placed {
                    latitude,
                    longitude,
                    area,
                    source: source_of(gazetteer, &key, latitude, longitude),
                }
            });
        let entry = app.entry(key).or_insert(None);
        if entry.is_none() {
            *entry = placed;
        }
    }
    let mut all: Vec<&Vec<String>> = tableau.keys().chain(app.keys()).collect();
    all.sort();
    all.dedup();
    Ok(all
        .into_iter()
        .map(|key| GeoMember {
            member: key.clone(),
            tableau: tableau.get(key).copied().flatten(),
            app: app.get(key).cloned().flatten(),
        })
        .collect())
}

/// The gazetteer source of the entry one of the member's texts spells whose point is exactly the
/// app's: which source resolved the member.
fn source_of(
    gazetteer: Option<&Gazetteer>,
    key: &[String],
    latitude: f64,
    longitude: f64,
) -> Option<String> {
    let gazetteer = gazetteer?;
    ["postal", "city", "county", "cbsa", "state", "country"]
        .iter()
        .find_map(|level| {
            key.iter().find_map(|text| {
                gazetteer
                    .spelled(level, text)
                    .into_iter()
                    .find(|e| {
                        (e.latitude - latitude).abs() < 1e-6
                            && (e.longitude - longitude).abs() < 1e-6
                    })
                    .map(|e| e.source.to_owned())
            })
        })
}

/// The area a symbol map's member stands for: the country, region, metro area or county one of
/// the member's texts spells whose point is exactly the app's, so that Tableau's point is judged
/// against its outline as on a filled map.
fn area_of(
    gazetteer: Option<&Gazetteer>,
    key: &[String],
    latitude: f64,
    longitude: f64,
) -> Option<String> {
    let gazetteer = gazetteer?;
    ["country", "state", "cbsa", "county"]
        .iter()
        .find_map(|level| {
            key.iter().find_map(|text| {
                gazetteer
                    .spelled(level, text)
                    .into_iter()
                    .find(|e| {
                        (e.latitude - latitude).abs() < 1e-6
                            && (e.longitude - longitude).abs() < 1e-6
                    })
                    .map(|e| e.id.clone())
            })
        })
}

/// A map's marks that name a place and have no coordinates: the app's "N unknown".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unplaced {
    /// The marks with a place (a row whose text dimensions are not all null).
    pub marks: usize,
    /// Those with a null generated coordinate.
    pub unplaced: usize,
    /// The first few of them, their texts joined with ` / `, and
    /// ` (ambiguous: N places of the name)` when the gazetteer holds several places it may name.
    pub first: Vec<String>,
    /// Of the unplaced marks, those the gazetteer leaves ambiguous: several places of the name,
    /// of which it takes none.
    pub ambiguous: usize,
}

impl Unplaced {
    /// Whether the map is held back without Tableau's own points: any mark with a place that the
    /// gazetteer does not place. Without a capture nothing tells a place Tableau leaves unknown
    /// too from one it places and we miss, so every unplaced mark is a refusal by name, never a
    /// missing mark on a map called ready.
    #[must_use]
    pub fn holds(&self) -> bool {
        self.unplaced > 0
    }

    /// The blocker's message: the counts, the first few marks, the ambiguous names, and why it is
    /// not ready.
    #[must_use]
    pub fn message(&self) -> String {
        let more = self.unplaced.saturating_sub(self.first.len());
        let mut first = self.first.join("; ");
        if more > 0 {
            first.push_str(&format!(" and {more} more"));
        }
        let ambiguous = if self.ambiguous > 0 {
            format!(" ({} of them ambiguous by name)", self.ambiguous)
        } else {
            String::new()
        };
        format!(
            "{} of {} marks with a place have no generated coordinates: the gazetteer does not \
             place {first}{ambiguous}, and Tableau may place them",
            self.unplaced, self.marks
        )
    }
}

/// How many of a map's marks name a place and have no coordinates, from its query's rows (in the
/// order of `query.result`). None when the query places no mark at a generated coordinate. A
/// mark is unplaced when its generated latitude or longitude is null (a filled map without them:
/// its geometry), whatever level each layer's place is at.
#[must_use]
pub fn unplaced(query: &QueryPlan, rows: &[Vec<Cell>]) -> Option<Unplaced> {
    unplaced_in(query, rows, gazetteer())
}

/// [`unplaced`], with the gazetteer that tells an ambiguous name.
#[must_use]
pub fn unplaced_in(
    query: &QueryPlan,
    rows: &[Vec<Cell>],
    gazetteer: Option<&Gazetteer>,
) -> Option<Unplaced> {
    const FIRST: usize = 3;
    fn text(cell: Option<&Cell>) -> Option<&str> {
        match cell {
            Some(Cell::Text(s)) if !s.is_empty() => Some(s.as_str()),
            _ => None,
        }
    }
    let find = |g: Generated| (0..query.result.len()).find(|&i| geocoded(query, i) == Some(g));
    let coordinates: Vec<usize> = match (
        find(Generated::Latitude),
        find(Generated::Longitude),
        find(Generated::Geometry),
    ) {
        (Some(lat), Some(lon), _) => vec![lat, lon],
        (_, _, Some(geometry)) => vec![geometry],
        _ => return None,
    };
    let places: Vec<usize> = query
        .result
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            matches!(r.source, ResultSource::GroupBy { .. })
                && r.value_type == ScalarType::String
                && generated(&r.oracle_field).is_none()
        })
        .map(|(i, _)| i)
        .collect();
    let placed = |cell: Option<&Cell>| match cell {
        Some(Cell::Real(v)) => v.is_finite(),
        Some(Cell::Integer(_)) => true,
        Some(Cell::Text(s)) => !s.is_empty(),
        _ => false,
    };
    let mut out = Unplaced {
        marks: 0,
        unplaced: 0,
        first: Vec::new(),
        ambiguous: 0,
    };
    for row in rows {
        let texts: Vec<&str> = places.iter().filter_map(|&i| text(row.get(i))).collect();
        if texts.is_empty() {
            continue;
        }
        out.marks += 1;
        if !coordinates.iter().all(|&i| placed(row.get(i))) {
            out.unplaced += 1;
            let member: Vec<String> = texts.iter().map(|t| (*t).to_owned()).collect();
            let ambiguous = gazetteer.and_then(|g| ambiguity(g, &member));
            if ambiguous.is_some() {
                out.ambiguous += 1;
            }
            if out.first.len() < FIRST {
                let mut name = texts.join(" / ");
                if let Some(n) = ambiguous {
                    name.push_str(&format!(" (ambiguous: {n} places of the name)"));
                }
                out.first.push(name);
            }
        }
    }
    Some(out)
}

/// The members a map's two sides place differently, by the geographic report: those Tableau
/// places and we do not, and those we place and Tableau leaves unknown (its "N unknown").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Differently {
    /// Placed by Tableau, unknown to us: each member's texts joined with ` / `, and
    /// ` (ambiguous: N places of the name)` when the gazetteer holds several places it may name.
    pub tableau_only: Vec<String>,
    /// Of [`Differently::tableau_only`], those the gazetteer leaves ambiguous: several places
    /// of the name, of which it takes none.
    pub ambiguous: usize,
    /// Placed by us, unknown to Tableau.
    pub app_only: Vec<String>,
    /// Unknown to both: Tableau's "N unknown", which the app shows alike.
    pub both_unknown: usize,
}

impl Differently {
    /// The members each side places alone, in the report's order.
    #[must_use]
    pub fn of(geo: &GeoReport) -> Self {
        Self::of_in(geo, gazetteer())
    }

    /// [`Differently::of`], with the gazetteer that tells an ambiguous name.
    #[must_use]
    pub fn of_in(geo: &GeoReport, gazetteer: Option<&Gazetteer>) -> Self {
        let name = |member: &[String]| {
            member
                .iter()
                .filter(|t| !t.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" / ")
        };
        let mut out = Self {
            both_unknown: geo.unknown,
            ..Self::default()
        };
        for f in &geo.findings {
            match f.verdict {
                Verdict::AppUnknown => {
                    let mut text = name(&f.member);
                    if let Some(n) = gazetteer.and_then(|g| ambiguity(g, &f.member)) {
                        text.push_str(&format!(" (ambiguous: {n} places of the name)"));
                        out.ambiguous += 1;
                    }
                    out.tableau_only.push(text);
                }
                Verdict::TableauUnknown => out.app_only.push(name(&f.member)),
                _ => {}
            }
        }
        out
    }

    /// Whether the two sides place different sets of members.
    #[must_use]
    pub fn differs(&self) -> bool {
        !self.tableau_only.is_empty() || !self.app_only.is_empty()
    }

    /// The blocker's message: the counts each way and the first few members of each.
    #[must_use]
    pub fn message(&self) -> String {
        const FIRST: usize = 3;
        let first = |members: &[String]| {
            let mut text = members
                .iter()
                .take(FIRST)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ");
            if members.len() > FIRST {
                text.push_str(&format!(" and {} more", members.len() - FIRST));
            }
            text
        };
        let mut parts = Vec::new();
        if !self.tableau_only.is_empty() {
            let ambiguous = if self.ambiguous > 0 {
                format!(", {} of them ambiguous by name", self.ambiguous)
            } else {
                String::new()
            };
            parts.push(format!(
                "{} placed by Tableau and not by us ({}){ambiguous}",
                self.tableau_only.len(),
                first(&self.tableau_only)
            ));
        }
        if !self.app_only.is_empty() {
            parts.push(format!(
                "{} placed by us and unknown to Tableau ({})",
                self.app_only.len(),
                first(&self.app_only)
            ));
        }
        format!(
            "the two sides place different members: {}; {} unknown to both",
            parts.join(", "),
            self.both_unknown
        )
    }
}

/// Why a map is held back at run (`geocode:unplacedMembers`), or `None`. With Tableau's own
/// points (`geo`, the geographic rule's report), when the two sides place different sets of
/// members, either way; without them, when any of its marks with a place is not placed by us
/// (`unplaced`). A member neither side places is Tableau's "N unknown", which the app shows
/// alike: never a hold when the capture says so.
#[must_use]
pub fn held(unplaced: Option<&Unplaced>, geo: Option<&GeoReport>) -> Option<String> {
    match geo {
        Some(geo) if geo.outcome != GateOutcome::NotEvaluable => {
            let differently = Differently::of(geo);
            differently.differs().then(|| differently.message())
        }
        _ => unplaced.filter(|u| u.holds()).map(Unplaced::message),
    }
}

/// How many places a member's name may be when the gazetteer leaves it ambiguous: a text of the
/// member that no level resolves to one place, read within each of the member's other texts as
/// its parent (a city within its state; a member of one text alone), that some level reads as
/// several places. The member's texts come in the query's order, not finest first, so each is
/// tried: a coarser text (its state, its country) resolves and is not the name left unknown.
/// `None` when no unresolved text is ambiguous.
fn ambiguity(gazetteer: &Gazetteer, member: &[String]) -> Option<usize> {
    let texts: Vec<&str> = member
        .iter()
        .map(String::as_str)
        .filter(|t| !t.is_empty())
        .collect();
    texts.iter().enumerate().find_map(|(i, text)| {
        let parents: Vec<Option<&str>> = if texts.len() == 1 {
            vec![None]
        } else {
            texts
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, p)| Some(*p))
                .collect()
        };
        let readings: Vec<Resolution<'_>> =
            ["city", "county", "cbsa", "state", "postal", "country"]
                .iter()
                .flat_map(|level| {
                    parents
                        .iter()
                        .map(|parent| gazetteer.resolve(level, text, *parent))
                        .collect::<Vec<_>>()
                })
                .collect();
        if readings
            .iter()
            .any(|r| matches!(r, Resolution::Resolved(_)))
        {
            return None;
        }
        readings.into_iter().find_map(|r| match r {
            Resolution::Ambiguous(n) => Some(n),
            _ => None,
        })
    })
}
fn gazetteer() -> Option<&'static Gazetteer> {
    static GAZETTEER: OnceLock<Option<Gazetteer>> = OnceLock::new();
    GAZETTEER.get_or_init(|| Gazetteer::bundled().ok()).as_ref()
}

/// The kit's outlines (`packages/kit/geo`): under `RFM_PACKAGES_DIR` when it is set (as
/// `assemble` finds the kit), else the source tree the command was built from, else found from
/// the executable's directory or the working directory.
fn outlines() -> Option<&'static Outlines> {
    static OUTLINES: OnceLock<Option<Outlines>> = OnceLock::new();
    OUTLINES
        .get_or_init(|| {
            let packages = std::env::var_os("RFM_PACKAGES_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages")
                });
            let dir = packages.join("kit").join("geo");
            if dir.join("countries.json").is_file() {
                return Outlines::read(&dir).ok();
            }
            let starts: Vec<PathBuf> = [
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(PathBuf::from)),
                std::env::current_dir().ok(),
            ]
            .into_iter()
            .flatten()
            .collect();
            starts
                .iter()
                .find_map(|s| Outlines::locate(s))
                .and_then(|dir| Outlines::read(&dir).ok())
        })
        .as_ref()
}

#[cfg(test)]
mod tests {
    use super::{Generated, evaluate, gazetteer, generated, held, unplaced, unplaced_in};
    use crate::candidate::candidate_from;
    use rfm_fabric::dax::DaxValue;
    use rfm_ir::gates::{Cell, G1Class, GateOutcome};
    use rfm_ir::oracle::OracleCapture;
    use rfm_ir::plan::{
        ColumnRef, ExistenceRule, QueryPlan, ResultColumn, ResultSource, RowExistence, ScalarType,
    };
    use serde_json::{Value, json};

    fn plan() -> QueryPlan {
        let column = |name: &str, field: &str, value_type, source| ResultColumn {
            name: name.to_owned(),
            instance: rfm_ir::NodeId::parse("ci:x").unwrap(),
            oracle_field: field.to_owned(),
            value_type,
            source,
        };
        let measure = |name: &str| ResultSource::Measure {
            name: name.to_owned(),
        };
        let country = ColumnRef {
            table: "T".to_owned(),
            column: "Country".to_owned(),
        };
        QueryPlan {
            table: "T".to_owned(),
            group_by: vec![country.clone()],
            computed_dimensions: Vec::new(),
            computed_filters: Vec::new(),
            filters: Vec::new(),
            measure_filters: Vec::new(),
            lods: Vec::new(),
            measures: Vec::new(),
            table_calcs: Vec::new(),
            table_calc_filters: Vec::new(),
            measure_names: None,
            full_ranges: Vec::new(),
            padded_along: Vec::new(),
            dense_along: Vec::new(),
            row_existence: RowExistence {
                rule: ExistenceRule::Rows,
                column: "@rows".to_owned(),
            },
            grains: Vec::new(),
            result: vec![
                column(
                    "Country",
                    "[ds].[none:Country:nk]",
                    ScalarType::String,
                    ResultSource::GroupBy { column: country },
                ),
                column(
                    "Lat",
                    "[ds].[avg:Latitude (generated):qk]",
                    ScalarType::Real,
                    measure("Lat"),
                ),
                column(
                    "Lon",
                    "[ds].[avg:Longitude (generated):qk]",
                    ScalarType::Real,
                    measure("Lon"),
                ),
                column(
                    "Sales",
                    "[ds].[sum:Sales:qk]",
                    ScalarType::Real,
                    measure("Sales"),
                ),
            ],
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        }
    }

    /// A member of Tableau's summary data: its text, its point (`None`: null coordinates), a value.
    type Row<'a> = (&'a str, Option<(f64, f64)>, f64);

    /// Tableau's summary data of a symbol map of countries, with its own points.
    fn capture(rows: &[(&str, f64, f64, f64)]) -> OracleCapture {
        let rows: Vec<Row<'_>> = rows
            .iter()
            .map(|&(c, lat, lon, s)| (c, Some((lat, lon)), s))
            .collect();
        capture_of(&rows)
    }

    /// As [`capture`], with a member Tableau leaves unknown (`None`: null coordinates).
    fn capture_of(rows: &[Row<'_>]) -> OracleCapture {
        let cell = |v: Value| json!({"value": v, "formatted": "shown"});
        let rows: Vec<Value> = rows
            .iter()
            .map(|(c, point, s)| {
                let (lat, lon) =
                    point.map_or((Value::Null, Value::Null), |(a, o)| (json!(a), json!(o)));
                json!([
                    cell(json!(c)),
                    cell(json!(lat)),
                    cell(json!(lon)),
                    cell(json!(s))
                ])
            })
            .collect();
        capture_with(
            &json!([
                {"fieldName": "Country", "fieldId": "[ds].[none:Country:nk]", "dataType": "string"},
                {"fieldName": "Latitude (generated)", "fieldId": "[ds].[Latitude (generated)]", "dataType": "float"},
                {"fieldName": "Longitude (generated)", "fieldId": "[ds].[Longitude (generated)]", "dataType": "float"},
                {"fieldName": "Sales", "fieldId": "[ds].[sum:Sales:qk]", "dataType": "float"}
            ]),
            &rows,
        )
    }

    /// Tableau's summary data of worksheet `Map`: `columns` and `rows` as captured.
    fn capture_with(columns: &Value, rows: &[Value]) -> OracleCapture {
        serde_json::from_value(json!({
            "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
            "source": {
                "viewUrl": "https://example.test/views/Book/Dash",
                "workbook": "Book",
                "initialSheet": "Dash",
                "publishedSheets": [],
                "viewport": {"width": 1, "height": 1}
            },
            "provenance": {
                "capturedAt": "2030-01-01T00:00:00Z",
                "browser": {"name": "b", "version": "1", "userAgent": "u"},
                "harnessVersion": "0",
                "embeddingApi": "https://example.test/api.js"
            },
            "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
            "parameters": [],
            "scenarios": [{
                "id": "default",
                "steps": [],
                "state": {"activeSheet": "Dash", "parameters": [], "selections": [], "filters": []},
                "sheets": [{
                    "name": "Dash",
                    "sheetType": "dashboard",
                    "timings": {},
                    "worksheets": [{
                        "name": "Map",
                        "timings": {"readMs": 1},
                        "data": {
                            "status": "captured",
                            "columns": columns,
                            "rowCount": rows.len(),
                            "rows": rows
                        }
                    }]
                }],
                "timings": {"totalMs": 1, "stepsMs": []}
            }],
            "diagnostics": []
        }))
        .unwrap()
    }

    /// The app's rows: each country at the gazetteer's point.
    fn app(countries: &[(&str, f64)]) -> Vec<Vec<DaxValue>> {
        let gazetteer = gazetteer().unwrap();
        countries
            .iter()
            .map(|(c, s)| {
                let e = gazetteer.spelled("country", c).into_iter().next().unwrap();
                vec![
                    DaxValue::String((*c).to_owned()),
                    DaxValue::Double(e.latitude),
                    DaxValue::Double(e.longitude),
                    DaxValue::Double(*s),
                ]
            })
            .collect()
    }

    const NAMES: [&str; 4] = ["[Country]", "[Lat]", "[Lon]", "[Sales]"];

    #[test]
    fn a_point_inside_the_outline_passes_and_one_outside_fails_as_geographic() {
        let plan = plan();
        let rows = app(&[("France", 3.0), ("Japan", 4.0)]);
        // Tableau's points: Paris and Tokyo, inside each outline but far from its centroid.
        let inside = capture(&[("France", 48.86, 2.35, 3.0), ("Japan", 35.68, 139.69, 4.0)]);
        let candidate = candidate_from(&plan, &NAMES, &rows).unwrap();
        let (report, geo) = evaluate((&inside, None), "default", "Map", &plan, candidate);
        assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
        let geo = geo.unwrap();
        assert_eq!(
            (geo.members, geo.resolved, geo.within),
            (2, 2, 2),
            "{geo:#?}"
        );
        assert_eq!(geo.sources.get("naturalEarth"), Some(&2), "{geo:#?}");
        // Japan placed in the middle of the Pacific by Tableau: beyond the margin.
        let outside = capture(&[("France", 48.86, 2.35, 3.0), ("Japan", 20.0, -160.0, 4.0)]);
        let candidate = candidate_from(&plan, &NAMES, &rows).unwrap();
        let (report, _) = evaluate((&outside, None), "default", "Map", &plan, candidate);
        assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
        assert_eq!(report.classes, vec![G1Class::GeographicPosition]);
    }

    #[test]
    fn members_placed_by_one_side_only_are_named_each_way_and_hold_the_map() {
        let plan = plan();
        // We place France, Japan and Chile; Tableau places France and Peru, and not Japan or Chile.
        let mut rows = app(&[("France", 3.0), ("Japan", 4.0), ("Chile", 1.0)]);
        rows.push(vec![
            DaxValue::String("Peru".to_owned()),
            DaxValue::Blank,
            DaxValue::Blank,
            DaxValue::Double(2.0),
        ]);
        let tableau = capture_of(&[
            ("France", Some((48.86, 2.35)), 3.0),
            ("Japan", None, 4.0),
            ("Chile", None, 1.0),
            ("Peru", Some((-9.2, -75.0)), 2.0),
        ]);
        let candidate = candidate_from(&plan, &NAMES, &rows).unwrap();
        let (report, geo) = evaluate((&tableau, None), "default", "Map", &plan, candidate);
        assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
        let note = report
            .notes
            .iter()
            .find(|n| n.starts_with("geographic rule"))
            .unwrap();
        assert!(
            note.contains(
                "1 placed by Tableau only (0 ambiguous by name), 2 placed by us and unknown to Tableau"
            )
                && note.contains("placed by us, unknown to Tableau: Chile; Japan")
                && note.contains("placed by Tableau, unknown to us: Peru"),
            "{note}"
        );
        let held = held(None, geo.as_ref()).unwrap();
        assert!(
            held.contains("1 placed by Tableau and not by us (Peru)")
                && held.contains("2 placed by us and unknown to Tableau (Chile; Japan)"),
            "{held}"
        );
    }

    #[test]
    fn a_member_we_leave_unknown_because_its_name_is_several_places_is_named_ambiguous() {
        use super::Differently;
        use rfm_geo::gazetteer::{Entry, Gazetteer, match_key, source};
        use rfm_validate::gates::g1::geo::{GeoFinding, GeoReport, GeoRule, Verdict};
        let entry = |level: &str, id: &str, parent: &str, name: &str| Entry {
            level: level.to_owned(),
            id: id.to_owned(),
            source: source::USGS_GNIS,
            parent: parent.to_owned(),
            latitude: 40.0,
            longitude: -100.0,
            spellings: [match_key(name)].into(),
        };
        let g = Gazetteer::new(vec![
            entry("country", "840", "", "Usland"),
            entry("state", "US-XA", "840", "Xland"),
            entry("city", "G1", "US-XA", "Twin"),
            entry("city", "G2", "US-XA", "Twin"),
        ]);
        let finding = |member: &[&str]| GeoFinding {
            member: member.iter().map(|t| (*t).to_owned()).collect(),
            verdict: Verdict::AppUnknown,
            distance_km: None,
            outside_km: None,
            source: None,
        };
        let geo = GeoReport {
            outcome: GateOutcome::Fail,
            rule: GeoRule::default(),
            members: 2,
            resolved: 0,
            within: 0,
            parity_failures: 2,
            unknown: 0,
            by_outline: 0,
            sources: std::collections::BTreeMap::new(),
            findings: vec![finding(&["Twin", "Xland"]), finding(&["Nowhere", "Xland"])],
        };
        let differently = Differently::of_in(&geo, Some(&g));
        assert_eq!(differently.ambiguous, 1);
        assert_eq!(
            differently.tableau_only,
            [
                "Twin / Xland (ambiguous: 2 places of the name)",
                "Nowhere / Xland"
            ]
        );
        // A query lists the coarser places first as often as not: the state and the country
        // resolve, so the city is the name left ambiguous; a country alone is never a city.
        let coarse_first = GeoReport {
            findings: vec![
                finding(&["Xland", "Usland", "Twin"]),
                finding(&["Xland", "Usland", "Nowhere"]),
                finding(&["Usland"]),
            ],
            ..geo.clone()
        };
        let reordered = Differently::of_in(&coarse_first, Some(&g));
        assert_eq!(reordered.ambiguous, 1);
        assert_eq!(
            reordered.tableau_only[0],
            "Xland / Usland / Twin (ambiguous: 2 places of the name)"
        );
        assert!(
            differently
                .message()
                .starts_with("the two sides place different members: 2 placed by Tableau and not by us (Twin / Xland (ambiguous: 2 places of the name); Nowhere / Xland), 1 of them ambiguous by name"),
            "{}",
            differently.message()
        );
    }
    #[test]
    fn a_member_tableau_leaves_unknown_too_does_not_hold_the_map_and_without_a_capture_it_does() {
        let plan = plan();
        let mut rows = app(&[("France", 3.0)]);
        rows.push(vec![
            DaxValue::String("Atlantis".to_owned()),
            DaxValue::Blank,
            DaxValue::Blank,
            DaxValue::Double(2.0),
        ]);
        let tableau = capture_of(&[
            ("France", Some((48.86, 2.35)), 3.0),
            ("Atlantis", None, 2.0),
        ]);
        let candidate = candidate_from(&plan, &NAMES, &rows).unwrap();
        let unplaced_marks = unplaced(&plan, &candidate.table.rows).unwrap();
        let (report, geo) = evaluate((&tableau, None), "default", "Map", &plan, candidate);
        assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
        // Half the marks unplaced: Tableau's own "1 unknown", so not held with the capture...
        assert_eq!(held(Some(&unplaced_marks), geo.as_ref()), None);
        // ...and held without it, where nothing tells its unknown from our miss.
        assert!(held(Some(&unplaced_marks), None).is_some());
    }

    #[test]
    fn a_measure_still_fails_as_a_measure() {
        let plan = plan();
        let rows = app(&[("France", 3.0)]);
        let tableau = capture(&[("France", 48.86, 2.35, 5.0)]);
        let candidate = candidate_from(&plan, &NAMES, &rows).unwrap();
        let (report, _) = evaluate((&tableau, None), "default", "Map", &plan, candidate);
        assert_eq!(report.outcome, GateOutcome::Fail);
        assert!(
            !report.classes.contains(&G1Class::GeographicPosition),
            "{report:#?}"
        );
    }

    /// A map whose marks a `MAKEPOINT` places: its coordinates are the data's own, compared as
    /// values (within Tableau's single precision), not placed by the gazetteer; the point itself
    /// is left out on both sides.
    #[test]
    fn a_built_points_coordinates_are_compared_as_values_and_the_point_is_left_out() {
        use rfm_ir::plan::{ExprNode, Literal, Measure, TypedExpr};
        use rfm_ir::semantic::AggregateFunction;

        let mut plan = plan();
        let typed = |value_type, node| TypedExpr {
            value_type,
            nullable: true,
            node,
        };
        let avg = |column: &str| {
            typed(
                ScalarType::Real,
                ExprNode::Aggregate {
                    function: AggregateFunction::Avg,
                    arg: Box::new(typed(
                        ScalarType::Real,
                        ExprNode::Column {
                            column: ColumnRef {
                                table: "T".to_owned(),
                                column: column.to_owned(),
                            },
                        },
                    )),
                    percentile: None,
                },
            )
        };
        let measure = |name: &str, expr| Measure {
            name: name.to_owned(),
            instance: rfm_ir::NodeId::parse("ci:x").unwrap(),
            expr,
        };
        plan.measures = vec![
            measure("Lat", avg("Stop Lat")),
            measure("Lon", avg("Stop Lon")),
            measure(
                "Sales",
                typed(
                    ScalarType::String,
                    ExprNode::Literal {
                        value: Literal::Null,
                    },
                ),
            ),
        ];
        plan.result[3].oracle_field = "[ds].[usr:Calc_Point:nk]".to_owned();
        plan.result[3].value_type = ScalarType::String;
        let rows = vec![vec![
            DaxValue::String("Stop A".to_owned()),
            DaxValue::Double(0.6),
            DaxValue::Double(-1.25),
            DaxValue::Blank,
        ]];
        let names = ["[Country]", "[Lat]", "[Lon]", "[Sales]"];
        let tableau = |lat: f64| {
            let cell = |v: Value| json!({"value": v, "formatted": "shown"});
            capture_with(
                &json!([
                    {"fieldName": "Country", "fieldId": "[ds].[none:Country:nk]", "dataType": "string"},
                    {"fieldName": "Latitude (generated)", "fieldId": "[ds].[Latitude (generated)]", "dataType": "float"},
                    {"fieldName": "Longitude (generated)", "fieldId": "[ds].[Longitude (generated)]", "dataType": "float"},
                    {"fieldName": "COLLECT(Point)", "fieldId": "[ds].[usr:Calc_Point:nk]", "dataType": "spatial"}
                ]),
                &[json!([
                    cell(json!("Stop A")),
                    cell(json!(lat)),
                    cell(json!(-1.25)),
                    cell(json!("POINT (-1.25 0.6)"))
                ])],
            )
        };
        // Tableau's single-precision 0.6.
        let candidate = candidate_from(&plan, &names, &rows).unwrap();
        let (report, geo) = evaluate(
            (&tableau(0.600_000_028_849_655), None),
            "default",
            "Map",
            &plan,
            candidate,
        );
        assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
        assert!(geo.is_none(), "{geo:#?}");
        // A point a thousandth of a degree away fails as a value.
        let candidate = candidate_from(&plan, &names, &rows).unwrap();
        let (report, _) = evaluate((&tableau(0.601), None), "default", "Map", &plan, candidate);
        assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
        assert!(
            !report.classes.contains(&G1Class::GeographicPosition),
            "{report:#?}"
        );
        // No mark of it is the gazetteer's: none is held as unplaced.
        assert!(unplaced_in(&plan, &cells(&[(Some("Stop A"), None)]), None).is_none());
    }

    #[test]
    fn generated_fields_by_id_name_or_instance() {
        assert_eq!(
            generated("[ds].[Latitude (generated)]"),
            Some(Generated::Latitude)
        );
        assert_eq!(
            generated("Longitude (generated)"),
            Some(Generated::Longitude)
        );
        assert_eq!(
            generated("[federated.x].[avg:Latitude (generated):qk]"),
            Some(Generated::Latitude)
        );
        assert_eq!(
            generated("[ds].[Geometry (generated)]"),
            Some(Generated::Geometry)
        );
        assert_eq!(generated("[ds].[none:Country:nk]"), None);
    }

    fn cells(rows: &[(Option<&str>, Option<f64>)]) -> Vec<Vec<Cell>> {
        rows.iter()
            .map(|(place, point)| {
                let coordinate = point.map_or(Cell::Null, Cell::Real);
                vec![
                    place.map_or(Cell::Null, |p| Cell::Text(p.to_owned())),
                    coordinate.clone(),
                    coordinate,
                    Cell::Real(1.0),
                ]
            })
            .collect()
    }

    #[test]
    fn any_unplaced_mark_holds_the_map_without_a_capture() {
        let plan = plan();
        let all = unplaced(
            &plan,
            &cells(&[(Some("A"), Some(1.0)), (Some("B"), Some(2.0))]),
        )
        .unwrap();
        assert_eq!((all.marks, all.unplaced), (2, 0));
        assert!(!all.holds());
        // A null place is Tableau's null member, not an unplaced one.
        let rows = cells(&[(Some("A"), Some(1.0)), (None, None), (Some("B"), None)]);
        let some = unplaced_in(&plan, &rows, None).unwrap();
        assert_eq!((some.marks, some.unplaced), (2, 1));
        assert_eq!(some.first, vec!["B".to_owned()]);
        assert!(some.holds());
        assert!(
            some.message().starts_with("1 of 2 marks with a place"),
            "{}",
            some.message()
        );
        let many = |marks: usize, unplaced: usize| {
            let rows: Vec<(Option<&str>, Option<f64>)> = (0..marks)
                .map(|i| (Some("P"), (i >= unplaced).then_some(1.0)))
                .collect();
            unplaced_in(&plan, &cells(&rows), None).unwrap()
        };
        let city_map = many(201, 28);
        assert!(city_map.holds());
        assert!(
            city_map.message().contains("and 25 more"),
            "{}",
            city_map.message()
        );
        // Below one in a hundred too: 3 of 472 is three missing marks on a map called ready.
        assert!(many(472, 3).holds());
        assert!(many(100, 1).holds());
        assert!(!many(100, 0).holds());
    }

    #[test]
    fn an_unplaced_mark_whose_name_is_several_places_is_named_ambiguous() {
        use rfm_geo::gazetteer::{Entry, Gazetteer, match_key, source};
        let entry = |level: &str, id: &str, parent: &str, name: &str| Entry {
            level: level.to_owned(),
            id: id.to_owned(),
            source: source::US_CENSUS,
            parent: parent.to_owned(),
            latitude: 40.0,
            longitude: -100.0,
            spellings: [match_key(name)].into(),
        };
        let g = Gazetteer::new(vec![
            entry("country", "840", "", "Usland"),
            entry("state", "US-XA", "840", "Xland"),
            entry("state", "US-XB", "840", "Yland"),
            entry("city", "G1", "US-XA", "Twin"),
            entry("city", "G2", "US-XB", "Twin"),
        ]);
        let rows = cells(&[(Some("Twin"), None), (Some("Nowhere"), None)]);
        let counted = unplaced_in(&plan(), &rows, Some(&g)).unwrap();
        assert_eq!((counted.unplaced, counted.ambiguous), (2, 1));
        assert_eq!(
            counted.first,
            ["Twin (ambiguous: 2 places of the name)", "Nowhere"]
        );
        assert!(
            counted.message().contains(
                "Twin (ambiguous: 2 places of the name); Nowhere (1 of them ambiguous by name)"
            ),
            "{}",
            counted.message()
        );
    }

    #[test]
    fn a_query_without_generated_coordinates_has_no_unplaced_count() {
        let mut plan = plan();
        plan.result.retain(|r| generated(&r.oracle_field).is_none());
        assert_eq!(unplaced(&plan, &[]), None);
    }

    #[test]
    fn each_layer_counts_by_its_own_place() {
        // State and city on one map: a state's row has no city and its own point.
        let mut plan = plan();
        let city = ColumnRef {
            table: "T".to_owned(),
            column: "City".to_owned(),
        };
        let mut column = plan.result[0].clone();
        column.name = "City".to_owned();
        column.oracle_field = "[ds].[none:City:nk]".to_owned();
        column.source = ResultSource::GroupBy { column: city };
        plan.result.push(column);
        let row = |state: &str, city: Option<&str>, point: Option<f64>| {
            let coordinate = point.map_or(Cell::Null, Cell::Real);
            vec![
                Cell::Text(state.to_owned()),
                coordinate.clone(),
                coordinate,
                Cell::Real(1.0),
                city.map_or(Cell::Null, |c| Cell::Text(c.to_owned())),
            ]
        };
        let rows = vec![
            row("S", None, Some(1.0)),
            row("S", Some("C1"), Some(1.0)),
            row("S", Some("C2"), None),
        ];
        let counted = unplaced(&plan, &rows).unwrap();
        assert_eq!((counted.marks, counted.unplaced), (3, 1));
        assert_eq!(counted.first, vec!["S / C2".to_owned()]);
    }
}
