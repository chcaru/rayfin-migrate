//! G4b's check of a continuous color legend: its range and its colors (unless the library's
//! default ramp stands in for Tableau's own) against the workbook's ramp over Tableau's values,
//! by the rule `docs/spikes/assembler.md` states (written here independently of the library's
//! implementation).

use rfm_ir::app::Ramp;
use serde_json::Value;

/// A color may be off by one per channel: both sides round when they interpolate.
const CHANNEL_TOLERANCE: i32 = 1;

/// What differs between the legend's ramp, as the probe reports it, and the workbook's; `None`
/// when they agree.
pub(super) fn check(ramp: &Ramp, values: &[f64], shown: &Value) -> Option<String> {
    if shown.is_null() {
        return Some("the legend draws no ramp".to_owned());
    }
    let (data_min, data_max) = values
        .iter()
        .filter(|v| v.is_finite())
        .fold(None, |acc: Option<(f64, f64)>, &v| {
            Some(acc.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
        })
        .unwrap_or((0.0, 0.0));
    let min = ramp.min.unwrap_or(data_min);
    let max = ramp.max.unwrap_or(data_max);
    let (Some(shown_min), Some(shown_max)) = (shown["min"].as_f64(), shown["max"].as_f64()) else {
        return Some("the probe reports the legend's ramp without a range".to_owned());
    };
    if !close(shown_min, min) || !close(shown_max, max) {
        return Some(format!(
            "the legend's ramp runs from {shown_min} to {shown_max}, but the workbook's runs from {min} to {max}"
        ));
    }
    // The library's default ramp, drawn where the workbook's is Tableau's own, is a stated
    // deviation: only its range is the workbook's.
    if ramp.colors.is_empty() {
        return None;
    }
    let shown_stops: Vec<(f64, [i32; 3])> = shown["stops"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some((s["value"].as_f64()?, rgb(s["color"].as_str()?)?)))
        .collect();
    if shown_stops.is_empty() {
        return Some("the legend's ramp has no colors".to_owned());
    }
    // A ramp the assembly input cannot describe fails rather than passes unchecked.
    let Some(stops) = stops(ramp, min, max) else {
        return Some(format!(
            "the scale's ramp [{}] is not two or more hex colors",
            ramp.colors.join(", ")
        ));
    };
    let (lo, hi) = (stops[0].0, stops[stops.len() - 1].0);
    let expected = |v: f64| -> [i32; 3] {
        let at = match ramp.steps {
            None => v,
            Some(steps) => {
                let n = f64::from(steps);
                let at = if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
                let k = (n * at).floor().clamp(0.0, n - 1.0);
                step_value(&stops, ramp.diverging, k, n)
            }
        };
        color_at(&stops, at).unwrap_or(stops[0].1)
    };
    let mut samples = vec![min, max];
    match ramp.steps {
        None => samples.extend(stops.iter().map(|s| s.0).filter(|v| *v > min && *v < max)),
        Some(steps) => {
            let n = f64::from(steps);
            samples.extend(
                (0..steps)
                    .map(|k| lo + (hi - lo) * (f64::from(k) + 0.5) / n)
                    .filter(|v| *v > min && *v < max),
            );
        }
    }
    for v in samples {
        let want = expected(v);
        let got = if close(v, min) {
            shown_stops[0].1
        } else if close(v, max) {
            shown_stops[shown_stops.len() - 1].1
        } else {
            color_at(&shown_stops, v).unwrap_or(shown_stops[0].1)
        };
        if want
            .iter()
            .zip(got)
            .any(|(w, g)| (w - g).abs() > CHANNEL_TOLERANCE)
        {
            return Some(format!(
                "at {v} the legend shows {} but the workbook's ramp gives {}",
                hex(got),
                hex(want)
            ));
        }
    }
    None
}

/// The workbook's ramp over its whole range: a sequential ramp spreads its colors evenly from
/// `min` to `max`; a diverging one puts its middle color at the center and each half over the
/// distance to its own end with the full range, else both over the farther of the two. The
/// center is as written; unwritten, 0 when the range reaches both sides of 0, else the middle
/// of the range.
fn stops(ramp: &Ramp, min: f64, max: f64) -> Option<Vec<(f64, [i32; 3])>> {
    let colors = ramp
        .colors
        .iter()
        .map(|c| rgb(c))
        .collect::<Option<Vec<_>>>()?;
    let last = f64::from(u32::try_from(colors.len().checked_sub(1)?).ok()?);
    if last == 0.0 {
        return None;
    }
    Some(if ramp.diverging {
        let center = ramp.center.unwrap_or(if min <= 0.0 && max >= 0.0 {
            0.0
        } else {
            f64::midpoint(min, max)
        });
        let span = (center - min).max(max - center);
        let (below, above) = if ramp.full_range {
            (center - min, max - center)
        } else {
            (span, span)
        };
        let half = last / 2.0;
        colors
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let i = f64::from(u32::try_from(i).unwrap_or(u32::MAX));
                let side = if i <= half { below } else { above };
                (center + side * (i - half) / half, c)
            })
            .collect()
    } else {
        colors
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let i = f64::from(u32::try_from(i).unwrap_or(u32::MAX));
                (min + (max - min) * i / last, c)
            })
            .collect()
    })
}

/// The value whose color step `k` of `n` takes. A sequential ramp's steps are evenly spaced from
/// end to end. A diverging ramp's steps are spaced on each side of the center: each side has
/// `n / 2` steps, the outermost at the end of the ramp, and an odd `n` has its middle step at
/// the center (measured on rendered views: four steps take the ramp at 0, 1/4, 3/4 and 1).
fn step_value(stops: &[(f64, [i32; 3])], diverging: bool, k: f64, n: f64) -> f64 {
    let position = if diverging && n >= 2.0 {
        let side = (n / 2.0).floor();
        if k < side {
            0.5 - 0.5 * (side - k) / side
        } else if k >= n - side {
            0.5 + 0.5 * (k - (n - side) + 1.0) / side
        } else {
            0.5
        }
    } else {
        k / (n - 1.0)
    };
    // The ramp's stops are evenly spaced in color, so a position along the ramp is an index
    // between them.
    let last = stops.len().saturating_sub(1);
    let index = |j: usize| f64::from(u32::try_from(j).unwrap_or(u32::MAX));
    let at = position * index(last);
    let i = (1..=last).take_while(|j| index(*j) <= at).count().min(last);
    let (a, b) = (stops[i].0, stops[(i + 1).min(last)].0);
    a + (b - a) * (at - index(i)).max(0.0)
}

/// The color at a value, interpolated in RGB between stops; clamped at the ends.
fn color_at(stops: &[(f64, [i32; 3])], v: f64) -> Option<[i32; 3]> {
    let first = stops.first()?;
    if v <= first.0 {
        return Some(first.1);
    }
    for pair in stops.windows(2) {
        let [(a, ca), (b, cb)] = [pair[0], pair[1]];
        if v > b {
            continue;
        }
        let t = if b > a { (v - a) / (b - a) } else { 1.0 };
        let mut out = [0; 3];
        for (o, (x, y)) in out.iter_mut().zip(ca.iter().zip(cb)) {
            // Channels are 0 to 255, so the rounded value fits.
            #[allow(clippy::cast_possible_truncation)]
            {
                *o = (f64::from(*x) + f64::from(y - x) * t).round() as i32;
            }
        }
        return Some(out);
    }
    stops.last().map(|s| s.1)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

fn rgb(color: &str) -> Option<[i32; 3]> {
    let hex = color.strip_prefix('#')?;
    let full: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_owned(),
        _ => return None,
    };
    let channel = |i: usize| i32::from_str_radix(full.get(i..i + 2)?, 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

fn hex(c: [i32; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}
