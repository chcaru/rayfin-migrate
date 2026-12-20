//! Gate G1 for generated coordinates (`docs/spikes/maps.md`, "Gate G1 for a generated
//! coordinate"; experimental, behind the maps switch).
//!
//! Tableau places a member of a geographic role at a point of its own database; the app places it
//! from an open gazetteer. The two points can never be equal, so a generated latitude and
//! longitude are not compared as values in the row comparison (the mapping ignores them, and
//! the geographic member itself is compared exactly as any dimension). This check compares them
//! apart, member by member:
//!
//! | Case | Rule | Why |
//! |---|---|---|
//! | Tableau resolves the member, the app does not (or the reverse) | fail (`parity`) | An unknown member is not drawn and is counted in the corner: the two views would differ. |
//! | Neither resolves it | pass, counted as unknown on both sides | Tableau's "N unknown" is reproduced. |
//! | Area role (country, state or province, county, postal code), the app holds the area's outline | pass when Tableau's point is inside the outline or within [`GeoRule::area_margin_km`] of it | Tableau places an area at a point of its choosing inside it, not at its centroid; the margin covers small islands and coastlines a simplified outline misses. |
//! | Area role without an outline, or point role (city, airport) | pass when the two points are within [`GeoRule::point_margin_km`] | A point role is one place; the distance between two gazetteers' points for it is what is measured. |
//!
//! The geometry Tableau generates for a filled map is ignored: it is not in Tableau's summary
//! data, and the app draws its own outlines.

use serde::{Deserialize, Serialize};

use rfm_ir::gates::GateOutcome;

/// The margins of the rule, in kilometres.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoRule {
    /// How far outside its outline Tableau's point of an area may lie.
    pub area_margin_km: f64,
    /// How far apart the two points of a point role may lie.
    pub point_margin_km: f64,
}

impl Default for GeoRule {
    fn default() -> Self {
        Self {
            area_margin_km: 25.0,
            point_margin_km: 50.0,
        }
    }
}

/// How the app places a member.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Placed {
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
    /// The gazetteer's area id, when the member is an area whose outline the app holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// The gazetteer source that resolved the member (`naturalEarth`, `usCensus`, `geonames`,
    /// `alias`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// One member of a geographic role as both sides place it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoMember {
    /// The member, with the coarser members that place it (city, state, country), as the view
    /// holds them.
    pub member: Vec<String>,
    /// Tableau's generated latitude and longitude; `None` when Tableau marks the member unknown.
    pub tableau: Option<(f64, f64)>,
    /// The app's; `None` when the gazetteer does not resolve the member.
    pub app: Option<Placed>,
}

/// How one member fares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// Within the rule's margin.
    Within,
    /// Both sides resolve it, beyond the margin.
    Beyond,
    /// Tableau resolves it, the app does not.
    AppUnknown,
    /// The app resolves it, Tableau does not.
    TableauUnknown,
    /// Neither resolves it.
    BothUnknown,
}

/// One member's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoFinding {
    /// The member and its coarser members.
    pub member: Vec<String>,
    /// How it fares.
    pub verdict: Verdict,
    /// Kilometres between the two points, when both resolve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_km: Option<f64>,
    /// Kilometres from Tableau's point to the app's outline (0 inside), when the app has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside_km: Option<f64>,
    /// The gazetteer source that resolved the app's point, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// The result over a worksheet's members.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoReport {
    /// Pass when every member is within its margin and parity holds both ways.
    pub outcome: GateOutcome,
    /// The margins applied.
    pub rule: GeoRule,
    /// Members compared.
    pub members: usize,
    /// Members both sides resolve.
    pub resolved: usize,
    /// Members within the margin.
    pub within: usize,
    /// Members only one side resolves.
    pub parity_failures: usize,
    /// Members neither side resolves.
    pub unknown: usize,
    /// Members judged by their outline (the others by distance).
    pub by_outline: usize,
    /// Members the app resolves, by the gazetteer source that resolved them.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sources: std::collections::BTreeMap<String, usize>,
    /// Every member that does not pass, and every member judged, in input order.
    pub findings: Vec<GeoFinding>,
}

const EARTH_RADIUS_KM: f64 = 6_371.008_8;

/// The great-circle distance between two points, in kilometres.
#[must_use]
pub fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, lo1) = (a.0.to_radians(), a.1.to_radians());
    let (la2, lo2) = (b.0.to_radians(), b.1.to_radians());
    let h = ((la2 - la1) / 2.0).sin().powi(2)
        + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * h.sqrt().min(1.0).asin()
}

/// Checks every member. `outside_km(area, latitude, longitude)` is how far the point lies outside
/// the outline of the area (0 inside), or `None` when the app holds no outline for it; `area`
/// says whether the role is an area role.
#[must_use]
pub fn check(
    members: &[GeoMember],
    area: bool,
    rule: GeoRule,
    outside_km: &dyn Fn(&str, f64, f64) -> Option<f64>,
) -> GeoReport {
    let mut report = GeoReport {
        outcome: GateOutcome::Pass,
        rule,
        members: members.len(),
        resolved: 0,
        within: 0,
        parity_failures: 0,
        unknown: 0,
        by_outline: 0,
        sources: std::collections::BTreeMap::new(),
        findings: Vec::new(),
    };
    for m in members {
        let mut finding = GeoFinding {
            member: m.member.clone(),
            verdict: Verdict::BothUnknown,
            distance_km: None,
            outside_km: None,
            source: m.app.as_ref().and_then(|p| p.source.clone()),
        };
        if let Some(source) = &finding.source {
            *report.sources.entry(source.clone()).or_default() += 1;
        }
        match (&m.tableau, &m.app) {
            (None, None) => report.unknown += 1,
            (Some(_), None) => {
                finding.verdict = Verdict::AppUnknown;
                report.parity_failures += 1;
            }
            (None, Some(_)) => {
                finding.verdict = Verdict::TableauUnknown;
                report.parity_failures += 1;
            }
            (Some(t), Some(p)) => {
                report.resolved += 1;
                let distance = distance_km(*t, (p.latitude, p.longitude));
                finding.distance_km = Some(round(distance));
                let outside = if area {
                    p.area.as_deref().and_then(|a| outside_km(a, t.0, t.1))
                } else {
                    None
                };
                let ok = match outside {
                    Some(km) => {
                        report.by_outline += 1;
                        finding.outside_km = Some(round(km));
                        km <= rule.area_margin_km
                    }
                    None => distance <= rule.point_margin_km,
                };
                finding.verdict = if ok { Verdict::Within } else { Verdict::Beyond };
                if ok {
                    report.within += 1;
                }
            }
        }
        report.findings.push(finding);
    }
    if report.resolved + report.parity_failures + report.unknown == 0 {
        report.outcome = GateOutcome::NotEvaluable;
    } else if report.parity_failures > 0 || report.within < report.resolved {
        report.outcome = GateOutcome::Fail;
    }
    report
}

fn round(km: f64) -> f64 {
    (km * 1000.0).round() / 1000.0
}

/// A ring of `[longitude, latitude]` points, as GeoJSON writes it.
pub type Ring = [Vec<[f64; 2]>];

/// How far a point lies outside a polygon given as rings (the first the outer boundary, the rest
/// holes), in kilometres: 0 inside. Distances are measured on a local equirectangular plane
/// around the point, which is accurate to well under a kilometre at the margins the rule uses.
#[must_use]
pub fn outside_polygon_km(rings: &Ring, latitude: f64, longitude: f64) -> f64 {
    let Some(outer) = rings.first() else {
        return f64::INFINITY;
    };
    let inside = contains(outer, latitude, longitude)
        && !rings[1..].iter().any(|h| contains(h, latitude, longitude));
    if inside {
        return 0.0;
    }
    let k = latitude.to_radians().cos();
    let plane = |p: &[f64; 2]| {
        let mut dx = p[0] - longitude;
        if dx > 180.0 {
            dx -= 360.0;
        } else if dx < -180.0 {
            dx += 360.0;
        }
        (
            dx.to_radians() * k * EARTH_RADIUS_KM,
            (p[1] - latitude).to_radians() * EARTH_RADIUS_KM,
        )
    };
    let mut best = f64::INFINITY;
    for ring in rings {
        for pair in ring.windows(2) {
            let (a, b) = (plane(&pair[0]), plane(&pair[1]));
            best = best.min(segment_distance(a, b));
        }
    }
    best
}

/// [`outside_polygon_km`] over the polygons of an area: the least.
#[must_use]
pub fn outside_polygons_km(polygons: &[Vec<Vec<[f64; 2]>>], latitude: f64, longitude: f64) -> f64 {
    polygons
        .iter()
        .map(|p| outside_polygon_km(p, latitude, longitude))
        .fold(f64::INFINITY, f64::min)
}

/// Distance from the origin to the segment `a`–`b`.
fn segment_distance(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len == 0.0 {
        0.0
    } else {
        (-(a.0 * dx + a.1 * dy) / len).clamp(0.0, 1.0)
    };
    (a.0 + t * dx).hypot(a.1 + t * dy)
}

/// Even-odd point in ring.
fn contains(ring: &[[f64; 2]], latitude: f64, longitude: f64) -> bool {
    let mut inside = false;
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (ring[i][0], ring[i][1]);
        let (xj, yj) = (ring[j][0], ring[j][1]);
        if (yi > latitude) != (yj > latitude)
            && longitude < (xj - xi) * (latitude - yi) / (yj - yi) + xi
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Vec<Vec<[f64; 2]>> {
        vec![vec![
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
            [0.0, 0.0],
        ]]
    }

    fn member(name: &str, tableau: Option<(f64, f64)>, app: Option<(f64, f64)>) -> GeoMember {
        GeoMember {
            member: vec![name.to_owned()],
            tableau,
            app: app.map(|(latitude, longitude)| Placed {
                source: None,
                latitude,
                longitude,
                area: Some("SQ".to_owned()),
            }),
        }
    }

    #[test]
    fn an_area_passes_inside_its_outline_or_within_the_margin() {
        let rings = square();
        let outside = |_: &str, la: f64, lo: f64| Some(outside_polygon_km(&rings, la, lo));
        let members = [
            // Far from the app's point, but inside the outline: Tableau's point of choice.
            member("inside", Some((0.9, 0.9)), Some((0.1, 0.1))),
            // 0.1° (11 km) east of the outline.
            member("near", Some((0.5, 1.1)), Some((0.5, 0.5))),
            // 0.5° (56 km) east.
            member("far", Some((0.5, 1.5)), Some((0.5, 0.5))),
            member("unknown", None, None),
            member("parity", Some((0.5, 0.5)), None),
        ];
        let report = check(&members, true, GeoRule::default(), &outside);
        let verdicts: Vec<_> = report.findings.iter().map(|f| f.verdict).collect();
        assert_eq!(
            verdicts,
            [
                Verdict::Within,
                Verdict::Within,
                Verdict::Beyond,
                Verdict::BothUnknown,
                Verdict::AppUnknown
            ]
        );
        assert_eq!(
            (
                report.resolved,
                report.within,
                report.parity_failures,
                report.unknown
            ),
            (3, 2, 1, 1)
        );
        assert_eq!(report.outcome, GateOutcome::Fail);
        let near = report.findings[1].outside_km.unwrap();
        assert!((near - 11.1).abs() < 0.2, "{near}");
    }

    #[test]
    fn a_point_role_is_judged_by_distance() {
        let none = |_: &str, _: f64, _: f64| None;
        let members = [
            member("a", Some((47.6062, -122.3321)), Some((47.6097, -122.3331))),
            member("b", Some((47.0, -122.0)), Some((48.0, -122.0))),
        ];
        let report = check(&members, false, GeoRule::default(), &none);
        assert_eq!(report.within, 1);
        let far = report.findings[1].distance_km.unwrap();
        assert!((far - 111.2).abs() < 0.2, "{far}");
        let unknown_only = check(&[member("x", None, None)], false, GeoRule::default(), &none);
        assert_eq!(unknown_only.outcome, GateOutcome::Pass);
        assert_eq!(
            check(&[], false, GeoRule::default(), &none).outcome,
            GateOutcome::NotEvaluable
        );
    }
}
