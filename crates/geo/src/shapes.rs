//! The outlines a filled map draws: Natural Earth polygons, simplified for the app.
//!
//! A ring is simplified with Douglas–Peucker at a tolerance in degrees, then its coordinates are
//! rounded to a grid of the same order; a part smaller than the tolerance is dropped, except the
//! largest part of a feature, which is always kept so that every area draws. Rings are wound as
//! the projection of the map component (d3-geo, under Vega) reads them: an outer ring clockwise
//! and a hole anticlockwise, the reverse of GeoJSON's convention; a ring wound the other way would
//! fill the rest of the globe.

/// A ring: closed, `(longitude, latitude)` in degrees.
pub type Ring = Vec<(f64, f64)>;

/// A polygon: its outer ring, then its holes.
pub type Polygon = Vec<Ring>;

/// The perpendicular distance from `p` to the segment `a`–`b`, in degrees on the plane.
fn distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    if length == 0.0 {
        return (p.0 - a.0).hypot(p.1 - a.1);
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0);
    (p.0 - (a.0 + t * dx)).hypot(p.1 - (a.1 + t * dy))
}

/// Douglas–Peucker over an open line, keeping both ends.
fn douglas_peucker(points: &[(f64, f64)], tolerance: f64, keep: &mut [bool]) {
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((first, last)) = stack.pop() {
        if last <= first + 1 {
            continue;
        }
        let (mut index, mut furthest) = (first, 0.0);
        for (i, p) in points.iter().enumerate().take(last).skip(first + 1) {
            let d = distance(*p, points[first], points[last]);
            if d > furthest {
                furthest = d;
                index = i;
            }
        }
        if furthest > tolerance {
            keep[index] = true;
            stack.push((first, index));
            stack.push((index, last));
        }
    }
}

/// The signed area of a ring, in square degrees.
#[must_use]
pub fn area(ring: &[(f64, f64)]) -> f64 {
    ring.windows(2)
        .map(|w| w[0].0 * w[1].1 - w[1].0 * w[0].1)
        .sum::<f64>()
        / 2.0
}

/// `ring` wound clockwise (`true`) or anticlockwise on the plane of longitude and latitude.
fn wound(mut ring: Ring, clockwise: bool) -> Ring {
    if (area(&ring) < 0.0) != clockwise {
        ring.reverse();
    }
    ring
}

/// A ring simplified at `tolerance` and rounded to `digits` decimals; `None` when fewer than
/// three distinct points remain.
#[must_use]
pub fn simplify_ring(ring: &[(f64, f64)], tolerance: f64, digits: i32) -> Option<Ring> {
    if ring.len() < 4 {
        return None;
    }
    // The ring is split at its point furthest from the first, so that both halves are lines.
    let split = ring
        .iter()
        .enumerate()
        .max_by(|a, b| {
            distance(*a.1, ring[0], ring[0]).total_cmp(&distance(*b.1, ring[0], ring[0]))
        })
        .map_or(0, |(i, _)| i);
    let mut keep = vec![false; ring.len()];
    keep[0] = true;
    keep[split] = true;
    keep[ring.len() - 1] = true;
    douglas_peucker(&ring[..=split], tolerance, &mut keep[..=split]);
    douglas_peucker(&ring[split..], tolerance, &mut keep[split..]);
    let scale = 10f64.powi(digits);
    let round = |v: f64| (v * scale).round() / scale;
    let mut out: Ring = Vec::new();
    for (p, kept) in ring.iter().zip(keep) {
        let p = (round(p.0), round(p.1));
        if kept && out.last() != Some(&p) {
            out.push(p);
        }
    }
    if out.first() != out.last()
        && let Some(first) = out.first().copied()
    {
        out.push(first);
    }
    (out.len() >= 4).then_some(out)
}

/// A feature's polygons simplified: each ring as [`simplify_ring`] makes it, holes dropped
/// when they vanish, parts whose outer ring is under `tolerance` squared dropped unless it is
/// the largest part.
#[must_use]
pub fn simplify(polygons: &[Polygon], tolerance: f64, digits: i32) -> Vec<Polygon> {
    let largest = polygons
        .iter()
        .enumerate()
        .max_by(|a, b| {
            let size = |p: &Polygon| p.first().map_or(0.0, |r| area(r).abs());
            size(a.1).total_cmp(&size(b.1))
        })
        .map(|(i, _)| i);
    let mut out = Vec::new();
    for (i, polygon) in polygons.iter().enumerate() {
        let Some(outer) = polygon.first() else {
            continue;
        };
        if Some(i) != largest && area(outer).abs() < tolerance * tolerance {
            continue;
        }
        let tolerance_here = if Some(i) == largest {
            tolerance.min(area(outer).abs().sqrt() / 4.0)
        } else {
            tolerance
        };
        let Some(outer) = simplify_ring(outer, tolerance_here, digits) else {
            continue;
        };
        let mut rings = vec![wound(outer, true)];
        for hole in &polygon[1..] {
            if area(hole).abs() >= tolerance * tolerance
                && let Some(hole) = simplify_ring(hole, tolerance, digits)
            {
                rings.push(wound(hole, false));
            }
        }
        out.push(rings);
    }
    out
}

/// Features' polygons simplified as [`simplify`] does, with the borders neighbours share
/// simplified once for both: every ring is cut into arcs where the features its edges belong to
/// change (Natural Earth's neighbours share their vertices exactly), and an arc is simplified
/// with its ends fixed, at the smallest tolerance of the rings that hold it, so that two
/// neighbours' outlines meet on the same vertices. Simplified apart, neighbours' borders drift up
/// to the tolerance from each other and leave slivers of gap and overlap between them; joined
/// (a territory of several areas), those slivers would draw as lines inside the joined shape.
#[must_use]
pub fn simplify_shared(
    features: &[Vec<Polygon>],
    tolerance: f64,
    digits: i32,
) -> Vec<Vec<Polygon>> {
    use std::collections::{BTreeMap, BTreeSet};
    type Point = (i64, i64);
    #[allow(clippy::cast_possible_truncation)]
    let key = |p: (f64, f64)| -> Point { ((p.0 * 1e6).round() as i64, (p.1 * 1e6).round() as i64) };
    let edge = |a: Point, b: Point| if a < b { (a, b) } else { (b, a) };

    // The rings kept, with the tolerance [`simplify`] gives each.
    struct Kept<'a> {
        feature: usize,
        polygon: usize,
        hole: bool,
        ring: &'a [(f64, f64)],
        tolerance: f64,
    }
    let mut kept: Vec<Kept> = Vec::new();
    for (feature, polygons) in features.iter().enumerate() {
        let largest = polygons
            .iter()
            .enumerate()
            .max_by(|a, b| {
                let size = |p: &Polygon| p.first().map_or(0.0, |r| area(r).abs());
                size(a.1).total_cmp(&size(b.1))
            })
            .map(|(i, _)| i);
        for (i, polygon) in polygons.iter().enumerate() {
            let Some(outer) = polygon.first() else {
                continue;
            };
            if outer.len() < 4 || (Some(i) != largest && area(outer).abs() < tolerance * tolerance)
            {
                continue;
            }
            let here = if Some(i) == largest {
                tolerance.min(area(outer).abs().sqrt() / 4.0)
            } else {
                tolerance
            };
            kept.push(Kept {
                feature,
                polygon: i,
                hole: false,
                ring: outer,
                tolerance: here,
            });
            for hole in &polygon[1..] {
                if hole.len() >= 4 && area(hole).abs() >= tolerance * tolerance {
                    kept.push(Kept {
                        feature,
                        polygon: i,
                        hole: true,
                        ring: hole,
                        tolerance,
                    });
                }
            }
        }
    }

    let mut owners: BTreeMap<(Point, Point), BTreeSet<usize>> = BTreeMap::new();
    for k in &kept {
        for w in k.ring.windows(2) {
            let (a, b) = (key(w[0]), key(w[1]));
            if a != b {
                owners.entry(edge(a, b)).or_default().insert(k.feature);
            }
        }
    }

    // Each ring as its arcs: the points of a run of edges with one set of owners, ends included.
    // A ring with no change of owners is one closed arc, rotated to start at its least point so
    // that a neighbour holding the same ring (an enclave) cuts it at the same place.
    let arcs_of = |ring: &[(f64, f64)]| -> Vec<Vec<(f64, f64)>> {
        let mut points: Vec<(f64, f64)> = Vec::with_capacity(ring.len());
        for p in &ring[..ring.len() - 1] {
            if points.last().map(|q| key(*q)) != Some(key(*p)) {
                points.push(*p);
            }
        }
        while points.len() > 1 && key(points[0]) == key(points[points.len() - 1]) {
            points.pop();
        }
        let n = points.len();
        if n < 3 {
            return Vec::new();
        }
        let label = |i: usize| owners.get(&edge(key(points[i]), key(points[(i + 1) % n])));
        let cuts: Vec<usize> = (0..n)
            .filter(|&i| label(i) != label((i + n - 1) % n))
            .collect();
        if cuts.is_empty() {
            let start = (0..n).min_by_key(|&i| key(points[i])).unwrap_or(0);
            let mut arc: Vec<(f64, f64)> = (0..=n).map(|k| points[(start + k) % n]).collect();
            // One direction for both holders of the ring.
            if key(arc[1]) > key(arc[n - 1]) {
                arc.reverse();
            }
            return vec![arc];
        }
        cuts.iter()
            .enumerate()
            .map(|(c, &from)| {
                let to = cuts[(c + 1) % cuts.len()];
                let length = if to > from { to - from } else { to + n - from };
                (0..=length).map(|k| points[(from + k) % n]).collect()
            })
            .collect()
    };
    // An arc's key is its points in one direction, whichever of the two orders less.
    let arc_key = |arc: &[(f64, f64)]| -> (Vec<Point>, bool) {
        let forward: Vec<Point> = arc.iter().map(|p| key(*p)).collect();
        let backward: Vec<Point> = forward.iter().rev().copied().collect();
        if backward < forward {
            (backward, true)
        } else {
            (forward, false)
        }
    };

    let rings_arcs: Vec<Vec<Vec<(f64, f64)>>> = kept.iter().map(|k| arcs_of(k.ring)).collect();
    let mut arc_tolerance: BTreeMap<Vec<Point>, f64> = BTreeMap::new();
    for (k, arcs) in kept.iter().zip(&rings_arcs) {
        for arc in arcs {
            let t = arc_tolerance.entry(arc_key(arc).0).or_insert(k.tolerance);
            *t = t.min(k.tolerance);
        }
    }
    let scale = 10f64.powi(digits);
    let round = |v: f64| (v * scale).round() / scale;
    let mut simplified: BTreeMap<Vec<Point>, Vec<(f64, f64)>> = BTreeMap::new();
    let mut simplify_arc = |arc: &[(f64, f64)]| -> Vec<(f64, f64)> {
        let (canonical, reversed) = arc_key(arc);
        let line = simplified.entry(canonical.clone()).or_insert_with(|| {
            let mut points: Vec<(f64, f64)> = arc.to_vec();
            if reversed {
                points.reverse();
            }
            let t = arc_tolerance[&canonical];
            let mut keep = vec![false; points.len()];
            keep[0] = true;
            keep[points.len() - 1] = true;
            if key(points[0]) == key(points[points.len() - 1]) {
                // A closed arc keeps its point furthest from its start too, as a ring does.
                let far = (1..points.len() - 1)
                    .max_by(|&a, &b| {
                        distance(points[a], points[0], points[0])
                            .total_cmp(&distance(points[b], points[0], points[0]))
                    })
                    .unwrap_or(0);
                keep[far] = true;
                douglas_peucker(&points[..=far], t, &mut keep[..=far]);
                douglas_peucker(&points[far..], t, &mut keep[far..]);
            } else {
                douglas_peucker(&points, t, &mut keep);
            }
            points
                .iter()
                .zip(keep)
                .filter(|(_, k)| *k)
                .map(|(p, _)| (round(p.0), round(p.1)))
                .collect()
        });
        let mut line = line.clone();
        if reversed {
            line.reverse();
        }
        line
    };

    let mut out: Vec<Vec<Polygon>> = vec![Vec::new(); features.len()];
    let mut part: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (k, arcs) in kept.iter().zip(&rings_arcs) {
        let mut ring: Ring = Vec::new();
        for arc in arcs {
            for p in simplify_arc(arc) {
                if ring.last() != Some(&p) {
                    ring.push(p);
                }
            }
        }
        if ring.first() != ring.last()
            && let Some(first) = ring.first().copied()
        {
            ring.push(first);
        }
        let distinct: BTreeSet<Point> = ring.iter().map(|p| key(*p)).collect();
        // A ring whose arcs all straighten onto one line is drawn as it is alone.
        let ring = if distinct.len() >= 3 && area(&ring) != 0.0 {
            Some(ring)
        } else {
            simplify_ring(k.ring, k.tolerance, digits)
        };
        let Some(ring) = ring else {
            continue;
        };
        if k.hole {
            if let Some(&index) = part.get(&(k.feature, k.polygon)) {
                out[k.feature][index].push(wound(ring, false));
            }
        } else {
            part.insert((k.feature, k.polygon), out[k.feature].len());
            out[k.feature].push(vec![wound(ring, true)]);
        }
    }
    out
}

/// An open line simplified at `tolerance` and rounded to `digits` decimals, both ends kept;
/// `None` when fewer than two distinct points remain.
#[must_use]
pub fn simplify_line(line: &[(f64, f64)], tolerance: f64, digits: i32) -> Option<Vec<(f64, f64)>> {
    if line.len() < 2 {
        return None;
    }
    let mut keep = vec![false; line.len()];
    keep[0] = true;
    keep[line.len() - 1] = true;
    douglas_peucker(line, tolerance, &mut keep);
    let scale = 10f64.powi(digits);
    let round = |v: f64| (v * scale).round() / scale;
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (p, kept) in line.iter().zip(keep) {
        let p = (round(p.0), round(p.1));
        if kept && out.last() != Some(&p) {
            out.push(p);
        }
    }
    (out.len() >= 2).then_some(out)
}

/// The borders between features: the edges that two different features' rings share (Natural
/// Earth's neighbours share their vertices exactly), chained into lines, in a stable order. An
/// edge of one feature alone (a coast) is no border.
#[must_use]
pub fn shared_edges(features: &[Vec<Polygon>]) -> Vec<Vec<(f64, f64)>> {
    use std::collections::{BTreeMap, BTreeSet};
    type Point = (i64, i64);
    // Micro-degrees: vertices equal to six decimals are one vertex.
    #[allow(clippy::cast_possible_truncation)]
    let key = |p: (f64, f64)| -> Point { ((p.0 * 1e6).round() as i64, (p.1 * 1e6).round() as i64) };
    let mut owner: BTreeMap<(Point, Point), usize> = BTreeMap::new();
    let mut shared: BTreeSet<(Point, Point)> = BTreeSet::new();
    for (index, polygons) in features.iter().enumerate() {
        for ring in polygons.iter().flatten() {
            for w in ring.windows(2) {
                let (a, b) = (key(w[0]), key(w[1]));
                if a == b {
                    continue;
                }
                let edge = if a < b { (a, b) } else { (b, a) };
                match owner.get(&edge) {
                    Some(&first) if first != index => {
                        shared.insert(edge);
                    }
                    Some(_) => {}
                    None => {
                        owner.insert(edge, index);
                    }
                }
            }
        }
    }
    let mut next: BTreeMap<Point, BTreeSet<Point>> = BTreeMap::new();
    for &(a, b) in &shared {
        next.entry(a).or_default().insert(b);
        next.entry(b).or_default().insert(a);
    }
    let degree: BTreeMap<Point, usize> = next.iter().map(|(p, n)| (*p, n.len())).collect();
    let mut lines = Vec::new();
    let mut walk = |start: Point, next: &mut BTreeMap<Point, BTreeSet<Point>>| {
        let mut line = vec![start];
        let mut at = start;
        while let Some(&to) = next.get(&at).and_then(|n| n.iter().next()) {
            for (from, other) in [(at, to), (to, at)] {
                if let Some(n) = next.get_mut(&from) {
                    n.remove(&other);
                }
            }
            line.push(to);
            at = to;
            // A line ends where borders meet, so that it is simplified with its ends fixed.
            if degree.get(&at) != Some(&2) {
                break;
            }
        }
        if line.len() >= 2 {
            #[allow(clippy::cast_precision_loss)]
            lines.push(
                line.into_iter()
                    .map(|(x, y)| (x as f64 / 1e6, y as f64 / 1e6))
                    .collect::<Vec<_>>(),
            );
        }
    };
    // Lines from their ends and junctions first, then the closed loops left (an enclave's border).
    let ends: Vec<Point> = degree
        .iter()
        .filter(|(_, d)| **d != 2)
        .map(|(p, _)| *p)
        .collect();
    for start in ends {
        while next.get(&start).is_some_and(|n| !n.is_empty()) {
            walk(start, &mut next);
        }
    }
    while let Some(start) = next.iter().find(|(_, n)| !n.is_empty()).map(|(p, _)| *p) {
        walk(start, &mut next);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_share_one_border_and_coasts_are_none() {
        // Two squares side by side share the edge x = 1; a third, apart, shares nothing.
        let left = vec![square(0.0, 0.0, 1.0)];
        let right = vec![square(1.0, 0.0, 1.0)];
        let island = vec![square(5.0, 5.0, 1.0)];
        let lines = shared_edges(&[vec![left], vec![right], vec![island]]);
        assert_eq!(lines.len(), 1);
        let mut line = lines[0].clone();
        line.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(line, vec![(1.0, 0.0), (1.0, 1.0)]);
    }

    #[test]
    fn borders_are_chained_into_lines_that_end_where_borders_meet() {
        // Three squares meeting at (1, 1): three borders, each from the junction to the outside.
        let a = vec![vec![
            (0.0, 0.0),
            (1.0, 0.0),
            (1.0, 0.5),
            (1.0, 1.0),
            (0.0, 1.0),
            (0.0, 0.0),
        ]];
        let b = vec![vec![
            (1.0, 0.0),
            (2.0, 0.0),
            (2.0, 1.0),
            (1.0, 1.0),
            (1.0, 0.5),
            (1.0, 0.0),
        ]];
        let c = vec![vec![
            (0.0, 1.0),
            (1.0, 1.0),
            (2.0, 1.0),
            (2.0, 2.0),
            (0.0, 2.0),
            (0.0, 1.0),
        ]];
        let lines = shared_edges(&[vec![a], vec![b], vec![c]]);
        assert_eq!(lines.len(), 3);
        let x1 = lines.iter().find(|l| l.iter().all(|p| p.0 == 1.0)).unwrap();
        assert_eq!(
            x1.len(),
            3,
            "the border at x = 1 is one line of its three vertices"
        );
        assert_eq!(simplify_line(x1, 0.1, 2).unwrap().len(), 2);
    }

    #[test]
    fn neighbours_simplified_together_meet_on_the_same_vertices() {
        // Two areas share a wiggly border along x = 1 (each wiggle under the tolerance but their
        // sum over it), each ring starting elsewhere, as Natural Earth's do.
        let border: Vec<(f64, f64)> = (0..=20)
            .map(|i| (1.0 + 0.04 * f64::from(i % 3) - 0.04, f64::from(i) / 20.0))
            .collect();
        let mut left = vec![(0.0, 1.0), (0.0, 0.0)];
        left.extend(border.iter().copied());
        left.push((0.0, 1.0));
        let mut right: Vec<(f64, f64)> = border.iter().rev().copied().collect();
        right.extend([(2.0, 0.0), (2.0, 1.0)]);
        right.rotate_left(7);
        right.push(right[0]);
        let features = vec![vec![vec![left]], vec![vec![right]]];
        let shared = simplify_shared(&features, 0.05, 3);
        let on_border = |polygons: &[Polygon]| -> Vec<(i64, i64)> {
            let mut points: Vec<(i64, i64)> = polygons[0][0]
                .iter()
                .filter(|p| p.0 > 0.5 && p.0 < 1.5)
                .map(|p| ((p.0 * 1e3).round() as i64, (p.1 * 1e3).round() as i64))
                .collect();
            points.sort_unstable();
            points.dedup();
            points
        };
        assert!(on_border(&shared[0]).len() >= 2);
        assert_eq!(on_border(&shared[0]), on_border(&shared[1]));
        // Each outline is still closed and wound as the map reads it.
        for f in &shared {
            assert_eq!(f[0][0].first(), f[0][0].last());
            assert!(area(&f[0][0]) < 0.0);
        }
    }

    #[test]
    fn an_enclave_and_its_hole_are_simplified_alike() {
        let mut enclave: Ring = (0..40)
            .map(|i| {
                let a = f64::from(i) / 40.0 * std::f64::consts::TAU;
                (
                    5.0 + a.cos() * (1.0 + 0.01 * f64::from(i % 2)),
                    5.0 + a.sin(),
                )
            })
            .collect();
        enclave.push(enclave[0]);
        let mut hole = enclave.clone();
        hole.pop();
        hole.rotate_left(13);
        hole.reverse();
        hole.push(hole[0]);
        let features = vec![
            vec![vec![square(0.0, 0.0, 10.0), hole]],
            vec![vec![enclave]],
        ];
        let shared = simplify_shared(&features, 0.05, 3);
        let points = |ring: &Ring| {
            let mut p: Vec<(i64, i64)> = ring
                .iter()
                .map(|p| ((p.0 * 1e3).round() as i64, (p.1 * 1e3).round() as i64))
                .collect();
            p.sort_unstable();
            p.dedup();
            p
        };
        assert_eq!(shared[0][0].len(), 2, "the outer ring and its hole");
        assert_eq!(points(&shared[0][0][1]), points(&shared[1][0][0]));
    }

    fn square(x: f64, y: f64, size: f64) -> Ring {
        vec![
            (x, y),
            (x + size, y),
            (x + size, y + size),
            (x, y + size),
            (x, y),
        ]
    }

    #[test]
    fn a_ring_keeps_its_corners_and_loses_points_within_the_tolerance() {
        let mut ring = vec![(0.0, 0.0)];
        for i in 1..10 {
            ring.push((f64::from(i), 0.001 * f64::from(i % 2)));
        }
        ring.extend([(10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)]);
        let simplified = simplify_ring(&ring, 0.01, 3).unwrap();
        assert_eq!(
            simplified,
            vec![
                (0.0, 0.0),
                (10.0, 0.0),
                (10.0, 10.0),
                (0.0, 10.0),
                (0.0, 0.0)
            ]
        );
    }

    #[test]
    fn outer_rings_are_wound_clockwise_and_holes_anticlockwise() {
        let outer = square(0.0, 0.0, 10.0);
        let mut hole = square(4.0, 4.0, 2.0);
        hole.reverse();
        for polygon in [vec![outer.clone(), hole.clone()], {
            let mut o = outer.clone();
            o.reverse();
            let mut h = hole.clone();
            h.reverse();
            vec![o, h]
        }] {
            let simplified = simplify(&[polygon], 0.01, 3);
            assert!(area(&simplified[0][0]) < 0.0);
            assert!(area(&simplified[0][1]) > 0.0);
        }
    }

    #[test]
    fn small_parts_are_dropped_but_the_largest_is_always_kept() {
        let tiny = square(0.0, 0.0, 0.001);
        let polygons = vec![vec![tiny.clone()], vec![square(5.0, 5.0, 0.002)]];
        let out = simplify(&polygons, 0.1, 4);
        assert_eq!(out.len(), 1, "only the largest part remains");
        assert_eq!(out[0][0].len(), 5);
        assert_eq!(out[0][0][0], (5.0, 5.0));
    }
}
