//! Web Mercator as Tableau draws a map: fitting it to the marks, and inverting it.
//!
//! A mark at longitude λ and latitude φ (radians) is drawn at `x = a + k·λ`,
//! `y = b − k·M(φ)`, where `M(φ) = ln tan(π/4 + φ/2)` and `k` is the scale in pixels per
//! radian. Given pairs of (place, position) the three numbers follow by least squares in closed
//! form. Given the places and the positions as two sets with no pairing (a worksheet's summary
//! data names no mark), the sets' means and spreads give a first fit, each mark takes the
//! nearest place under it, and the fit is refined on those pairs until they stop changing.

use std::collections::HashSet;
use std::f64::consts::{FRAC_PI_4, PI};

/// Places closer to a pole than this are not projected (Web Mercator stops at about 85.05°).
const MAX_LATITUDE: f64 = 85.0;

/// Positions closer than this, in pixels, are one position when the sets are compared.
const SAME_POSITION: f64 = 0.05;

/// Rounds of nearest-place pairing and refitting at most.
const ROUNDS: usize = 10;

/// A fitted projection, in the pixels the positions were given in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Fit {
    /// Pixels per radian.
    pub(crate) scale: f64,
    /// Where longitude 0 is.
    pub(crate) origin_x: f64,
    /// Where the equator is.
    pub(crate) origin_y: f64,
}

impl Fit {
    /// Where the place `[lon, lat]` (degrees) is drawn.
    pub(crate) fn project(&self, [lon, lat]: [f64; 2]) -> [f64; 2] {
        [
            self.origin_x + self.scale * lon.to_radians(),
            self.origin_y - self.scale * mercator(lat),
        ]
    }

    /// The place `[lon, lat]` (degrees) drawn at `[x, y]`.
    pub(crate) fn invert(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let lon = (x - self.origin_x) / self.scale;
        let lat = 2.0 * ((self.origin_y - y) / self.scale).exp().atan() - PI / 2.0;
        [lon.to_degrees(), lat.to_degrees()]
    }

    /// The web map zoom level of the scale, for tiles of 256 pixels.
    pub(crate) fn zoom(&self) -> f64 {
        (self.scale * 2.0 * PI / 256.0).log2()
    }

    /// The width of the whole world (360° of longitude), in pixels.
    pub(crate) fn world(&self) -> f64 {
        self.scale * 2.0 * PI
    }

    /// The distance between where `place` is drawn and `position`.
    pub(crate) fn residual(&self, place: [f64; 2], position: [f64; 2]) -> f64 {
        let [x, y] = self.project(place);
        (x - position[0]).hypot(y - position[1])
    }
}

/// The Mercator ordinate of a latitude in degrees.
fn mercator(lat: f64) -> f64 {
    (FRAC_PI_4 + lat.to_radians() / 2.0).tan().ln()
}

/// Whether a place can be projected: finite, a longitude within ±180° and a latitude within
/// [`MAX_LATITUDE`].
pub(crate) fn projectable([lon, lat]: [f64; 2]) -> bool {
    lon.is_finite() && lat.is_finite() && lon.abs() <= 180.0 && lat.abs() <= MAX_LATITUDE
}

/// The projection that places each `(place, position)` pair best (least squares). Fails when
/// the places are fewer than two distinct ones.
pub(crate) fn fit_pairs(pairs: &[([f64; 2], [f64; 2])]) -> Result<Fit, String> {
    let distinct = distinct_places(pairs.iter().map(|(place, _)| *place));
    if distinct < 2 {
        return Err(format!(
            "{distinct} distinct place(s): a projection needs two"
        ));
    }
    let n = pairs.len() as f64;
    let (mut lambda, mut m, mut x, mut y) = (0.0, 0.0, 0.0, 0.0);
    for ([lon, lat], [px, py]) in pairs {
        lambda += lon.to_radians();
        m += mercator(*lat);
        x += px;
        y += py;
    }
    let (lambda, m, x, y) = (lambda / n, m / n, x / n, y / n);
    let (mut numerator, mut denominator) = (0.0, 0.0);
    for ([lon, lat], [px, py]) in pairs {
        let u = lon.to_radians() - lambda;
        let v = mercator(*lat) - m;
        numerator += u * (px - x) - v * (py - y);
        denominator += u * u + v * v;
    }
    let scale = numerator / denominator;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(format!(
            "the positions do not follow the places (a scale of {scale:.3} px per radian)"
        ));
    }
    Ok(Fit {
        scale,
        origin_x: x - scale * lambda,
        origin_y: y + scale * m,
    })
}

/// Pairs each of `positions` with one of `places` and fits the projection to the pairs: from
/// `seed` when given, else from the two sets' means and spreads. Returns the fit and, per
/// position, the index of its place.
pub(crate) fn register(
    places: &[[f64; 2]],
    positions: &[[f64; 2]],
    seed: Option<Fit>,
) -> Result<(Fit, Vec<usize>), String> {
    if positions.is_empty() {
        return Err("no marks to place".to_owned());
    }
    let mut fit = match seed {
        Some(fit) => fit,
        None => spread_fit(places, positions)?,
    };
    let mut paired: Vec<usize> = Vec::new();
    for _ in 0..ROUNDS {
        let next = nearest(&fit, places, positions);
        if next == paired {
            break;
        }
        paired = next;
        let pairs: Vec<([f64; 2], [f64; 2])> = paired
            .iter()
            .zip(positions)
            .map(|(&place, &position)| (places[place], position))
            .collect();
        fit = fit_pairs(&pairs)?;
    }
    Ok((fit, paired))
}

/// The projection that gives the positions the places' means and spreads: the scale from the
/// spreads along each axis (averaged), the origin from the means. Each set is taken as its
/// distinct members, so a place drawn by several marks (two layers of a dual axis) counts once
/// on both sides.
fn spread_fit(places: &[[f64; 2]], positions: &[[f64; 2]]) -> Result<Fit, String> {
    let mut seen = HashSet::new();
    let places: Vec<[f64; 2]> = places
        .iter()
        .filter(|[lon, lat]| seen.insert((lon.to_bits(), lat.to_bits())))
        .map(|&[lon, lat]| [lon.to_radians(), mercator(lat)])
        .collect();
    let mut seen = HashSet::new();
    let positions: Vec<[f64; 2]> = positions
        .iter()
        .filter(|[x, y]| {
            #[allow(clippy::cast_possible_truncation)]
            let key = (
                (x / SAME_POSITION).round() as i64,
                (y / SAME_POSITION).round() as i64,
            );
            seen.insert(key)
        })
        .copied()
        .collect();
    if places.len() < 2 || positions.len() < 2 {
        return Err(format!(
            "{} distinct place(s) and {} distinct mark position(s): a projection needs two of each",
            places.len(),
            positions.len()
        ));
    }
    let (place_mean, place_spread) = moments(&places);
    let (position_mean, position_spread) = moments(&positions);
    let along = |axis: usize| {
        (place_spread[axis] > 0.0).then(|| position_spread[axis] / place_spread[axis])
    };
    let scale = match (along(0), along(1)) {
        (Some(x), Some(y)) => (x + y) / 2.0,
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => return Err("every place is the same".to_owned()),
    };
    if !scale.is_finite() || scale <= 0.0 {
        return Err("the marks are all at one position".to_owned());
    }
    Ok(Fit {
        scale,
        origin_x: position_mean[0] - scale * place_mean[0],
        origin_y: position_mean[1] + scale * place_mean[1],
    })
}

/// Per axis, the mean and the standard deviation.
fn moments(points: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    let n = points.len() as f64;
    let mut mean = [0.0; 2];
    for point in points {
        mean[0] += point[0] / n;
        mean[1] += point[1] / n;
    }
    let mut spread = [0.0; 2];
    for point in points {
        spread[0] += (point[0] - mean[0]).powi(2) / n;
        spread[1] += (point[1] - mean[1]).powi(2) / n;
    }
    (mean, [spread[0].sqrt(), spread[1].sqrt()])
}

/// Per position, the index of the place drawn nearest to it.
fn nearest(fit: &Fit, places: &[[f64; 2]], positions: &[[f64; 2]]) -> Vec<usize> {
    let drawn: Vec<[f64; 2]> = places.iter().map(|&place| fit.project(place)).collect();
    positions
        .iter()
        .map(|[x, y]| {
            drawn
                .iter()
                .enumerate()
                .map(|(index, [px, py])| (index, (px - x).powi(2) + (py - y).powi(2)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(0, |(index, _)| index)
        })
        .collect()
}

fn distinct_places(places: impl Iterator<Item = [f64; 2]>) -> usize {
    places
        .map(|[lon, lat]| (lon.to_bits(), lat.to_bits()))
        .collect::<HashSet<_>>()
        .len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRUTH: Fit = Fit {
        scale: 2000.0,
        origin_x: 3900.0,
        origin_y: 1500.0,
    };

    fn places() -> Vec<[f64; 2]> {
        vec![
            [-107.5, 43.0],
            [-122.4, 37.8],
            [-74.0, 40.7],
            [-87.6, 41.9],
            [-95.4, 29.8],
            [-80.2, 25.8],
            [-104.9, 39.7],
            [-71.1, 42.4],
        ]
    }

    #[test]
    fn a_fit_on_pairs_recovers_the_projection_and_inverts_it() {
        let pairs: Vec<_> = places()
            .into_iter()
            .map(|place| (place, TRUTH.project(place)))
            .collect();
        let fit = fit_pairs(&pairs).unwrap();
        assert!((fit.scale - TRUTH.scale).abs() < 1e-6);
        assert!((fit.origin_x - TRUTH.origin_x).abs() < 1e-6);
        assert!((fit.origin_y - TRUTH.origin_y).abs() < 1e-6);
        let [lon, lat] = fit.invert(fit.project([-122.4, 37.8]));
        assert!((lon + 122.4).abs() < 1e-9 && (lat - 37.8).abs() < 1e-9);
        assert!(fit_pairs(&pairs[..1]).unwrap_err().contains("1 distinct"));
    }

    #[test]
    fn unpaired_sets_register_with_each_mark_on_its_own_place() {
        let places = places();
        // Marks in another order, a place drawn twice (two layers), each a little off.
        let mut positions = Vec::new();
        let mut expected = Vec::new();
        for (index, place) in places.iter().enumerate().rev() {
            let [x, y] = TRUTH.project(*place);
            positions.push([x + 0.3, y - 0.2]);
            expected.push(index);
            if index == 2 {
                positions.push([x, y]);
                expected.push(index);
            }
        }
        let (fit, paired) = register(&places, &positions, None).unwrap();
        assert_eq!(paired, expected);
        let worst = paired
            .iter()
            .zip(&positions)
            .map(|(&place, &position)| fit.residual(places[place], position))
            .fold(0.0, f64::max);
        assert!(worst < 0.5, "{worst}");
    }

    #[test]
    fn sets_that_are_not_the_same_places_leave_a_large_residual() {
        let places = places();
        let positions: Vec<[f64; 2]> = places
            .iter()
            .enumerate()
            .map(|(index, place)| {
                let [x, y] = TRUTH.project(*place);
                // Every other mark moved far: these are not the places drawn.
                if index % 2 == 0 {
                    [x + 40.0, y]
                } else {
                    [x, y]
                }
            })
            .collect();
        let (fit, paired) = register(&places, &positions, None).unwrap();
        let worst = paired
            .iter()
            .zip(&positions)
            .map(|(&place, &position)| fit.residual(places[place], position))
            .fold(0.0, f64::max);
        assert!(worst > 3.0, "{worst}");
    }

    #[test]
    fn one_place_or_one_position_places_nothing() {
        let one = [[-107.5, 43.0]];
        let positions = [TRUTH.project(one[0]), [10.0, 10.0]];
        assert!(register(&one, &positions, None).is_err());
        let places = places();
        let same = [[5.0, 5.0], [5.0, 5.01]];
        assert!(register(&places, &same, None).is_err());
        assert!(!projectable([0.0, 89.0]));
        assert!(projectable([-180.0, -85.0]));
    }
}
