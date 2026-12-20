//! Axes and headers: what Tableau writes along a viz's edges.
//!
//! Headers and field labels are data (the members and names of the discrete fields on the
//! shelves), so they are compared exactly, side by side, in order. Axis titles are compared
//! exactly per side.
//!
//! Axes are compared **per axis**: on each side, the axes in order along the side (top to
//! bottom for left and right axes, left to right for top and bottom ones), and each axis's tick
//! labels in screen order. The app must draw as many axes on each side as Tableau
//! ([`DifferenceKind::AxisCount`]; an axis Tableau draws once for several panes is one axis)
//! and each axis's tick labels must equal Tableau's, after whitespace normalisation
//! ([`DifferenceKind::AxisTicks`]): the same ticks, the same format, the same order. Tableau's
//! capture places each axis by its rectangle; the app's axes are taken in the order given, or
//! by rectangle when they have one. Where an axis's ticks differ and its length differs too
//! (by more than 2 px and 2% of Tableau's), a [`DifferenceKind::AxisLength`] beside the tick
//! difference says so: Tableau chooses its ticks for the length it has, so such a tick
//! difference may follow from the layout rather than from the axis. A length difference alone,
//! with the same ticks, is not reported here.
//!
//! A map has no axes: its scale is what places the marks. A map on one side and not on the other
//! is a difference ([`DifferenceKind::MapScale`]). The scale itself (the ground metres per pixel
//! at the map's centre, Tableau's from its scale bar, the app's as its probe reports it) is
//! calibrating: it is measured and stated in the zone's note, and counts toward no outcome until
//! a tolerance is approved from a measured distribution ([`MAP_SCALE_TOLERANCE`] is the proposed
//! one). Where the app does not report its scale, Tableau shows no scale bar, or Tableau states
//! its scale's accuracy over the map as coarser than the tolerance (a continent or the world,
//! where a Mercator scale varies with latitude), the scale is not measured. With nothing else to
//! compare the zone is then not evaluable. A capture older than [`MAP_SCHEMA_VERSION`] did not
//! record maps at all: there, a zone with no map in Tableau's capture is a zone whose map is
//! unknown, never a zone Tableau drew without one ([`compare_axes_in`]).
//!
//! Not evaluable: a zone Tableau drew as server-rendered image tiles (nothing is readable), and
//! the tick part of a capture made before axes were read one by one (one entry per side, ticks
//! concatenated in DOM order); headers, titles and field labels are still compared then, and a
//! difference among them still fails. In such an older capture a side with no field labels was
//! not necessarily read (the corner was not), so only the sides it reports are compared.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::oracle::{Axis, HeaderGroup, VizAxes};

use super::{Difference, DifferenceKind, NotEvaluableReason, Outcome, normalize_space};

/// The first evidence schema whose viz zones record whether Tableau drew a map
/// ([`VizAxes::map`]); in an older capture the field is absent whatever the zone shows.
pub const MAP_SCHEMA_VERSION: u32 = 3;

/// Compares the axes, axis titles, headers and field labels of one viz zone, from a capture
/// that records maps.
#[must_use]
pub fn compare_axes(expected: &VizAxes, actual: &VizAxes) -> Outcome {
    compare_axes_in(expected, actual, true)
}

/// [`compare_axes`] for a capture that may predate maps: `maps_read` is whether its schema
/// records them ([`MAP_SCHEMA_VERSION`]). When it does not, a zone Tableau's capture shows no
/// map in is compared without the map: the app's map is neither a difference nor a pass, and a
/// zone with nothing else to compare is not evaluable.
#[must_use]
pub fn compare_axes_in(expected: &VizAxes, actual: &VizAxes, maps_read: bool) -> Outcome {
    if expected.image_tiles {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceMissing,
            format!(
                "Tableau drew zone {} as server-rendered image tiles: its axes and headers \
                 cannot be read",
                expected.zone
            ),
        );
    }
    let mut differences = Vec::new();
    let map_unknown = !maps_read && expected.map.is_none();
    let mut calibrating = None;
    let map_compared =
        !map_unknown && compare_map(expected, actual, &mut differences, &mut calibrating);
    if !map_compared
        && expected.axes.iter().all(|axis| axis.ticks.is_empty())
        && expected.titles.is_empty()
        && expected.headers.iter().all(|group| group.labels.is_empty())
        && expected
            .field_labels
            .iter()
            .all(|group| group.labels.is_empty())
    {
        let calibrated = calibrating.is_some() && !(map_unknown && actual.map.is_some());
        let message = if map_unknown && actual.map.is_some() {
            format!(
                "the evidence capture was taken before maps were recorded (schema below \
                 {MAP_SCHEMA_VERSION}): whether Tableau draws a map in zone {} is unknown, and \
                 it shows no axis, header or field label; recapture the evidence \
                 (`rayfin-migrate oracle evidence <view URL> --tooltips 12 --out <file>`) to \
                 compare the map",
                expected.zone
            )
        } else if let Some(note) = calibrating {
            format!(
                "zone {} is a map, and it shows no axis, header or field label; {note}",
                expected.zone
            )
        } else if expected.map.is_some() {
            format!(
                "zone {} is a map whose scale Tableau does not show (or states too coarsely \
                 to compare), and it shows no axis, header or field label",
                expected.zone
            )
        } else {
            format!(
                "Tableau shows no axis, header or field label in zone {}",
                expected.zone
            )
        };
        let reason = if calibrated {
            NotEvaluableReason::Calibrating
        } else {
            NotEvaluableReason::EvidenceInsufficient
        };
        return Outcome::not_evaluable(reason, message);
    }
    compare_groups(
        DifferenceKind::Header,
        "headers",
        &expected.headers,
        &actual.headers,
        None,
        &mut differences,
    );
    let read_sides: Option<BTreeSet<&str>> = (!expected.field_labels_read).then(|| {
        expected
            .field_labels
            .iter()
            .filter(|group| !group.labels.is_empty())
            .map(|group| group.position.as_str())
            .collect()
    });
    compare_groups(
        DifferenceKind::FieldLabel,
        "field labels",
        &expected.field_labels,
        &actual.field_labels,
        read_sides.as_ref(),
        &mut differences,
    );

    let titles = |axes: &VizAxes| -> BTreeMap<String, BTreeSet<String>> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for title in &axes.titles {
            out.entry(title.position.clone())
                .or_default()
                .insert(normalize_space(&title.text));
        }
        out
    };
    let (want, got) = (titles(expected), titles(actual));
    for side in want.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
        let (w, g) = (want.get(side), got.get(side));
        if w != g {
            differences.push(
                Difference::new(
                    DifferenceKind::AxisTitle,
                    format!("{side} axis title"),
                    join(w),
                    join(g),
                )
                .sides(w.is_some(), g.is_some()),
            );
        }
    }

    let has_ticks = expected.axes.iter().any(|axis| !axis.ticks.is_empty());
    let ticks_comparable = expected.per_axis();
    if ticks_comparable {
        compare_ticks(expected, actual, &mut differences);
    }
    if differences.is_empty() && has_ticks && !ticks_comparable {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            format!(
                "zone {}: Tableau's axes were captured per side, not per axis; recapture the \
                 evidence to compare tick labels",
                expected.zone
            ),
        );
    }
    Outcome::from_differences(differences)
}

/// The largest relative difference between two maps' scales (ground metres per pixel). Tableau
/// fits a map to its marks at a continuous zoom, and its scale bar is exact to about a pixel of
/// a 100–200 px bar (≤ 1%); 10% is a map whose width shows a tenth more or less of the world,
/// which a viewer sees beside Tableau's, and is well inside a zoom step (a factor of 2).
pub const MAP_SCALE_TOLERANCE: f64 = 0.10;

/// Compares the maps of a zone; whether there was a map to compare (one side's map against the
/// other's absence). Where both draw one and Tableau shows its scale, the two scales are
/// measured into `calibrating` and not compared (see the module's note).
fn compare_map(
    expected: &VizAxes,
    actual: &VizAxes,
    differences: &mut Vec<Difference>,
    calibrating: &mut Option<String>,
) -> bool {
    let describe = |map: Option<&rfm_ir::oracle::MapView>| match map {
        None => "(no map)".to_owned(),
        Some(map) => map.metres_per_pixel().map_or_else(
            || "a map (scale not reported)".to_owned(),
            |m| format!("{m:.0} m per px"),
        ),
    };
    match (expected.map.as_ref(), actual.map.as_ref()) {
        (None, None) => false,
        (Some(_), None) | (None, Some(_)) => {
            differences.push(
                Difference::new(
                    DifferenceKind::MapScale,
                    "map".to_owned(),
                    describe(expected.map.as_ref()),
                    describe(actual.map.as_ref()),
                )
                .sides(expected.map.is_some(), actual.map.is_some()),
            );
            true
        }
        (Some(want), Some(got)) => match (want.metres_per_pixel(), got.metres_per_pixel()) {
            _ if want
                .scale
                .as_ref()
                .and_then(rfm_ir::oracle::MapScale::relative_accuracy)
                .is_some_and(|accuracy| accuracy > MAP_SCALE_TOLERANCE) =>
            {
                false
            }
            // Calibrating: the tolerance is not yet approved from a measured distribution, so
            // the scales are measured and stated, never a pass or a difference.
            (Some(w), Some(g)) => {
                *calibrating = Some(format!(
                    "calibrating: Tableau's map scale is {}, the app's {} ({:+.1}%); the scale \
                     counts toward no outcome until its tolerance is approved",
                    describe(Some(want)),
                    describe(Some(got)),
                    (g - w) / w * 100.0
                ));
                false
            }
            (Some(_), None) => {
                *calibrating = Some(format!(
                    "calibrating: Tableau's map scale is {}, and the app states none; the scale \
                     counts toward no outcome until its tolerance is approved",
                    describe(Some(want))
                ));
                false
            }
            (None, _) => false,
        },
    }
}

/// One axis on a side: its normalised ticks and its length along its direction.
struct SideAxis {
    ticks: Vec<String>,
    length: Option<f64>,
}

/// Two axes whose lengths differ by more than this many pixels and [`LENGTH_TOLERANCE`] of
/// Tableau's span another pane: a tick difference between them may follow from the length.
const LENGTH_TOLERANCE_PX: f64 = 2.0;
/// See [`LENGTH_TOLERANCE_PX`].
const LENGTH_TOLERANCE: f64 = 0.02;

/// The axes of each side, in order along the side, with normalised ticks.
fn axes_by_side(axes: &[Axis]) -> BTreeMap<String, Vec<SideAxis>> {
    let mut sides: BTreeMap<String, Vec<(usize, &Axis)>> = BTreeMap::new();
    for (index, axis) in axes.iter().enumerate() {
        if !axis.ticks.is_empty() {
            sides
                .entry(axis.position.clone())
                .or_default()
                .push((index, axis));
        }
    }
    sides
        .into_iter()
        .map(|(side, mut list)| {
            let vertical = side == "left" || side == "right";
            if list.iter().all(|(_, axis)| axis.rect.is_some()) {
                let along = |axis: &Axis| {
                    axis.rect
                        .map_or(0.0, |rect| if vertical { rect.y } else { rect.x })
                };
                list.sort_by(|a, b| along(a.1).total_cmp(&along(b.1)).then(a.0.cmp(&b.0)));
            }
            let axes = list
                .into_iter()
                .map(|(_, axis)| SideAxis {
                    ticks: axis
                        .ticks
                        .iter()
                        .map(|tick| normalize_space(tick))
                        .collect(),
                    length: axis.extent(),
                })
                .collect();
            (side, axes)
        })
        .collect()
}

fn compare_ticks(expected: &VizAxes, actual: &VizAxes, differences: &mut Vec<Difference>) {
    let (want, got) = (axes_by_side(&expected.axes), axes_by_side(&actual.axes));
    let summary = |axes: Option<&Vec<SideAxis>>| match axes {
        None => "(no axis)".to_owned(),
        Some(axes) => axes
            .iter()
            .map(|axis| format!("[{}]", axis.ticks.join(" | ")))
            .collect::<Vec<_>>()
            .join(" "),
    };
    for side in want.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
        let (w, g) = (want.get(side), got.get(side));
        let (count_w, count_g) = (w.map_or(0, Vec::len), g.map_or(0, Vec::len));
        if count_w != count_g {
            differences.push(
                Difference::new(
                    DifferenceKind::AxisCount,
                    format!("{side} axes"),
                    format!("{count_w}: {}", summary(w)),
                    format!("{count_g}: {}", summary(g)),
                )
                .sides(count_w > 0, count_g > 0),
            );
            continue;
        }
        let (Some(w), Some(g)) = (w, g) else {
            continue;
        };
        for (index, (w, g)) in w.iter().zip(g).enumerate() {
            if w.ticks != g.ticks {
                let at = format!("{side} axis {} of {count_w}", index + 1);
                if let (Some(want), Some(got)) = (w.length, g.length)
                    && (want - got).abs() > LENGTH_TOLERANCE_PX.max(want * LENGTH_TOLERANCE)
                {
                    differences.push(Difference::new(
                        DifferenceKind::AxisLength,
                        at.clone(),
                        format!("{want:.0} px"),
                        format!("{got:.0} px"),
                    ));
                }
                differences.push(Difference::new(
                    DifferenceKind::AxisTicks,
                    at,
                    w.ticks.join(" | "),
                    g.ticks.join(" | "),
                ));
            }
        }
    }
}

fn compare_groups(
    kind: DifferenceKind,
    what: &str,
    expected: &[HeaderGroup],
    actual: &[HeaderGroup],
    only: Option<&BTreeSet<&str>>,
    differences: &mut Vec<Difference>,
) {
    let by_side = |groups: &[HeaderGroup]| -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for group in groups {
            out.entry(group.position.clone())
                .or_default()
                .extend(group.labels.iter().map(|label| normalize_space(label)));
        }
        out.retain(|side, labels| {
            !labels.is_empty() && only.is_none_or(|sides| sides.contains(side.as_str()))
        });
        out
    };
    let (want, got) = (by_side(expected), by_side(actual));
    // A scrolling table lists every row header; Tableau lists those in its own view, the first rows
    // at the page's load. Its list is then each level's first labels in turn. How many rows each
    // side holds is G4a's row window to judge, not this list.
    let windows: BTreeMap<&str, Vec<&[String]>> = actual
        .iter()
        .filter(|group| {
            actual
                .iter()
                .filter(|g| g.position == group.position)
                .count()
                == 1
        })
        .filter_map(|group| {
            let labels = got.get(&group.position)?;
            let mut at = 0;
            let slices = group
                .levels
                .as_ref()?
                .iter()
                .map(|&n| {
                    at += n;
                    labels.get(at - n..at)
                })
                .collect::<Option<Vec<_>>>()?;
            (at == labels.len()).then_some((group.position.as_str(), slices))
        })
        .collect();
    for side in want.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
        let (w, g) = (want.get(side), got.get(side));
        let in_view = kind == DifferenceKind::Header
            && w.zip(windows.get(side.as_str()))
                .is_some_and(|(w, levels)| first_rows_of(w, levels));
        if w != g && !in_view {
            differences.push(
                Difference::new(
                    kind,
                    format!("{side} {what}"),
                    w.map_or_else(|| "(none)".to_owned(), |labels| labels.join(" | ")),
                    g.map_or_else(|| "(none)".to_owned(), |labels| labels.join(" | ")),
                )
                .sides(w.is_some(), g.is_some()),
            );
        }
    }
}

/// Whether `listed` is each of `levels`' first labels in turn, at least one of each: the headers of
/// a table's first rows, as many as a view holds.
fn first_rows_of(listed: &[String], levels: &[&[String]]) -> bool {
    let mut ends = BTreeSet::from([0]);
    for level in levels {
        ends = ends
            .iter()
            .flat_map(|&start| {
                listed
                    .iter()
                    .skip(start)
                    .zip(level.iter())
                    .take_while(|(a, b)| a == b)
                    .enumerate()
                    .map(move |(i, _)| start + i + 1)
            })
            .collect();
    }
    ends.contains(&listed.len())
}

fn join(set: Option<&BTreeSet<String>>) -> String {
    set.map_or_else(
        || "(none)".to_owned(),
        |set| set.iter().cloned().collect::<Vec<_>>().join(" | "),
    )
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{AxisTitle, Rect};

    use super::*;

    fn axis(position: &str, ticks: &[&str], at: Option<f64>) -> Axis {
        Axis {
            position: position.into(),
            ticks: ticks.iter().map(|&t| t.to_owned()).collect(),
            rect: at.map(|y| Rect {
                x: 0.0,
                y,
                width: 30.0,
                height: 90.0,
            }),
            length: None,
        }
    }

    fn viz(axes: Vec<Axis>, headers: &[&str]) -> VizAxes {
        VizAxes {
            zone: 7,
            axes,
            titles: vec![AxisTitle {
                position: "left".into(),
                text: "Amount".into(),
            }],
            headers: vec![HeaderGroup {
                position: "top".into(),
                labels: headers.iter().map(|&h| h.to_owned()).collect(),
                levels: None,
            }],
            field_labels_read: true,
            ..VizAxes::default()
        }
    }

    fn kinds(outcome: &Outcome) -> Vec<DifferenceKind> {
        outcome.differences().iter().map(|d| d.kind).collect()
    }

    const TICKS: [&str; 4] = ["300K", "200K", "100K", "0K"];

    #[test]
    fn the_same_axes_pass_whatever_the_order_of_the_app_list() {
        let tableau = viz(
            vec![
                axis("left", &TICKS, Some(10.0)),
                axis("left", &["2", "1"], Some(110.0)),
            ],
            &["North", "South"],
        );
        let app = viz(
            vec![
                axis("left", &["2", "1"], Some(110.0)),
                axis("left", &TICKS, Some(10.0)),
            ],
            &["North", "South"],
        );
        assert_eq!(compare_axes(&tableau, &app), Outcome::Pass);
        // Without rectangles, the app's list order is its screen order.
        let unplaced = viz(
            vec![axis("left", &TICKS, None), axis("left", &["2", "1"], None)],
            &["North", "South"],
        );
        assert_eq!(compare_axes(&tableau, &unplaced), Outcome::Pass);
    }

    #[test]
    fn other_ticks_within_the_same_range_fail() {
        let tableau = viz(vec![axis("bottom", &["0", "200", "400"], Some(0.0))], &[]);
        let app = viz(
            vec![axis("bottom", &["0", "100", "200", "300", "400"], None)],
            &[],
        );
        assert_eq!(
            kinds(&compare_axes(&tableau, &app)),
            [DifferenceKind::AxisTicks]
        );
        let formatted = viz(vec![axis("bottom", &["0", "200.0", "400.0"], None)], &[]);
        assert_eq!(
            kinds(&compare_axes(&tableau, &formatted)),
            [DifferenceKind::AxisTicks]
        );
    }

    #[test]
    fn a_tick_difference_on_an_axis_of_another_length_says_so() {
        // Tableau's left axis spans its 90 px pane (its rectangle); the app reports its length.
        let tableau = viz(vec![axis("left", &["200", "100", "0"], Some(0.0))], &[]);
        let sized = |length: f64, ticks: &[&str]| {
            viz(
                vec![Axis {
                    length: Some(length),
                    ..axis("left", ticks, None)
                }],
                &[],
            )
        };
        let shorter = compare_axes(&tableau, &sized(60.0, &["200", "0"]));
        assert_eq!(
            kinds(&shorter),
            [DifferenceKind::AxisLength, DifferenceKind::AxisTicks]
        );
        let length = &shorter.differences()[0];
        assert_eq!(
            (
                length.at.as_str(),
                length.expected.as_str(),
                length.actual.as_str()
            ),
            ("left axis 1 of 1", "90 px", "60 px")
        );
        // Within 2 px the length is the same: the tick difference is the axis's own.
        assert_eq!(
            kinds(&compare_axes(&tableau, &sized(88.5, &["200", "0"]))),
            [DifferenceKind::AxisTicks]
        );
        // The same ticks on another length are not an axis difference.
        assert_eq!(
            compare_axes(&tableau, &sized(60.0, &["200", "100", "0"])),
            Outcome::Pass
        );
    }

    #[test]
    fn a_totals_row_tableau_draws_and_the_app_does_not_fails_on_its_header() {
        // Tableau reads a totals row's label as a header beside the members' headers; its cells
        // are drawn on the canvas, so the header is what the evidence holds of it.
        let side = |labels: &[&str]| VizAxes {
            headers: vec![HeaderGroup {
                position: "left".into(),
                labels: labels.iter().map(|&l| l.to_owned()).collect(),
                levels: None,
            }],
            ..viz(vec![], &[])
        };
        let tableau = side(&["North", "South", "Grand Total"]);
        let outcome = compare_axes(&tableau, &side(&["North", "South"]));
        assert_eq!(kinds(&outcome), [DifferenceKind::Header]);
        assert_eq!(
            outcome.differences()[0].expected,
            "North | South | Grand Total"
        );
        assert_eq!(compare_axes(&tableau, &tableau.clone()), Outcome::Pass);
    }

    #[test]
    fn a_scrolling_tables_headers_compare_with_the_rows_in_tableaus_view() {
        let side = |labels: &[&str], levels: Option<Vec<usize>>| VizAxes {
            headers: vec![HeaderGroup {
                position: "left".into(),
                labels: labels.iter().map(|&l| l.to_owned()).collect(),
                levels,
            }],
            ..viz(vec![], &[])
        };
        // Every row of the app's table, two levels: regions merged, then three cities.
        let app = side(
            &["East", "West", "Boston", "Miami", "Denver"],
            Some(vec![2, 3]),
        );
        // Tableau's view holds the first two rows, or all three.
        for in_view in [
            &["East", "Boston", "Miami"][..],
            &["East", "West", "Boston", "Miami", "Denver"],
        ] {
            assert_eq!(compare_axes(&side(in_view, None), &app), Outcome::Pass);
        }
        // Another order within the view, a row the app lacks, or a level missing, differs.
        for differs in [
            &["East", "Miami", "Boston"][..],
            &["East", "Boston", "Tampa"],
            &["Boston", "Miami"],
        ] {
            assert_eq!(
                kinds(&compare_axes(&side(differs, None), &app)),
                [DifferenceKind::Header]
            );
        }
        // Without the levels a window of the app's list is a difference, as before.
        let unlevelled = side(&["East", "West", "Boston", "Miami", "Denver"], None);
        assert_eq!(
            kinds(&compare_axes(
                &side(&["East", "Boston", "Miami"], None),
                &unlevelled
            )),
            [DifferenceKind::Header]
        );
    }

    #[test]
    fn an_axis_drawn_once_for_several_panes_is_one_axis() {
        let tableau = viz(vec![axis("left", &["250K", "150K", "50K"], Some(0.0))], &[]);
        let app = viz(
            vec![
                axis("left", &["200K", "100K", "0K"], None),
                axis("left", &["200K", "100K", "0K"], None),
                axis("left", &["200K", "100K", "0K"], None),
            ],
            &[],
        );
        let outcome = compare_axes(&tableau, &app);
        assert_eq!(kinds(&outcome), [DifferenceKind::AxisCount]);
        assert!(outcome.differences()[0].expected.starts_with("1: [250K"));
        let missing = viz(Vec::new(), &[]);
        assert_eq!(
            kinds(&compare_axes(&tableau, &missing)),
            [DifferenceKind::AxisCount]
        );
    }

    #[test]
    fn headers_titles_and_field_labels_have_teeth() {
        let tableau = viz(vec![axis("left", &TICKS, Some(0.0))], &["North", "South"]);
        let swapped = viz(vec![axis("left", &TICKS, None)], &["South", "North"]);
        assert_eq!(
            kinds(&compare_axes(&tableau, &swapped)),
            [DifferenceKind::Header]
        );
        let mut untitled = tableau.clone();
        untitled.titles.clear();
        assert_eq!(
            kinds(&compare_axes(&tableau, &untitled)),
            [DifferenceKind::AxisTitle]
        );
        let mut labelled = tableau.clone();
        labelled.field_labels.push(HeaderGroup {
            position: "left".into(),
            labels: vec!["Region".into()],
            levels: None,
        });
        assert_eq!(
            kinds(&compare_axes(&tableau, &labelled)),
            [DifferenceKind::FieldLabel]
        );
    }

    #[test]
    fn older_captures_compare_what_they_read_and_say_what_they_did_not() {
        let mut legacy = viz(vec![axis("left", &TICKS, None)], &["North", "South"]);
        legacy.field_labels_read = false;
        let mut app = viz(
            vec![axis("left", &["0K", "300K"], None)],
            &["North", "South"],
        );
        app.field_labels.push(HeaderGroup {
            position: "left".into(),
            labels: vec!["Region".into()],
            levels: None,
        });
        let Outcome::NotEvaluable(why) = compare_axes(&legacy, &app) else {
            panic!("expected not evaluable");
        };
        assert!(why.message.contains("recapture"));
        app.headers[0].labels.reverse();
        assert_eq!(
            kinds(&compare_axes(&legacy, &app)),
            [DifferenceKind::Header]
        );
    }

    #[test]
    fn nothing_to_compare_is_not_evaluable() {
        let empty = VizAxes {
            zone: 3,
            ..VizAxes::default()
        };
        assert!(matches!(
            compare_axes(&empty, &empty),
            Outcome::NotEvaluable(_)
        ));
        let tiles = VizAxes {
            image_tiles: true,
            ..viz(vec![axis("left", &TICKS, Some(0.0))], &[])
        };
        let Outcome::NotEvaluable(why) = compare_axes(&tiles, &tiles) else {
            panic!("expected not evaluable");
        };
        assert_eq!(why.reason, NotEvaluableReason::EvidenceMissing);
    }

    fn map(scale: Option<(&str, f64)>, metres_per_pixel: Option<f64>) -> VizAxes {
        VizAxes {
            zone: 4,
            map: Some(rfm_ir::oracle::MapView {
                basemap: true,
                scale: scale.map(|(readout, length)| rfm_ir::oracle::MapScale {
                    readout: readout.into(),
                    length,
                    accuracy: None,
                }),
                metres_per_pixel,
                extent: None,
                projection: None,
            }),
            ..VizAxes::default()
        }
    }

    #[test]
    fn a_maps_scale_is_read_from_its_scale_bar() {
        let per_px = |readout: &str, length: f64| {
            map(Some((readout, length)), None)
                .map
                .unwrap()
                .metres_per_pixel()
        };
        assert!((per_px("~3000 mi", 160.0).unwrap() - 30_175.2).abs() < 0.1);
        assert!((per_px("1,000\u{a0}km", 100.0).unwrap() - 10_000.0).abs() < 1e-9);
        assert!((per_px("500 ft", 50.0).unwrap() - 3.048).abs() < 1e-9);
        assert_eq!(per_px("~3000 leagues", 160.0), None);
        assert_eq!(per_px("~3000 mi", 0.0), None);
    }

    #[test]
    fn a_maps_scale_is_measured_while_calibrating_and_a_missing_map_differs() {
        let tableau = map(Some(("~3000 mi", 160.0)), None);
        let calibrating = |app: &VizAxes| match compare_axes(&tableau, app) {
            Outcome::NotEvaluable(why) if why.reason == NotEvaluableReason::Calibrating => {
                why.message
            }
            other => panic!("expected calibrating, got {other:?}"),
        };
        // Close or far, the scale is stated and judged by neither.
        let close = map(None, Some(30_175.2 * 1.08));
        assert!(
            calibrating(&close).contains("calibrating"),
            "{}",
            calibrating(&close)
        );
        assert!(calibrating(&close).contains("+8.0%"));
        let zoomed_out = map(None, Some(30_175.2 * 2.0));
        assert!(calibrating(&zoomed_out).contains("+100.0%"));
        assert!(calibrating(&map(None, None)).contains("the app states none"));
        // A chart where Tableau draws a map, and a map where it draws none, still differ.
        let none = VizAxes {
            zone: 4,
            ..VizAxes::default()
        };
        assert_eq!(
            kinds(&compare_axes(&tableau, &none)),
            [DifferenceKind::MapScale]
        );
        assert_eq!(
            kinds(&compare_axes(
                &viz(vec![axis("left", &TICKS, Some(0.0))], &[]),
                &close
            ))
            .first(),
            Some(&DifferenceKind::MapScale)
        );
        // A world map's scale, coarse over the map by Tableau's own account, is not measured.
        let mut world = tableau.clone();
        world.map.as_mut().unwrap().scale.as_mut().unwrap().accuracy = Some("±10000 mi".into());
        assert!(matches!(
            compare_axes(&world, &zoomed_out),
            Outcome::NotEvaluable(why) if !why.message.contains("calibrating")
        ));
        // Where Tableau's scale is unknown, neither side's is measured.
        assert!(matches!(
            compare_axes(&map(None, None), &close),
            Outcome::NotEvaluable(why) if !why.message.contains("calibrating")
        ));
    }

    #[test]
    fn a_capture_older_than_maps_leaves_the_apps_map_unknown() {
        let unrecorded = VizAxes {
            zone: 4,
            ..VizAxes::default()
        };
        let app = map(None, Some(30_000.0));
        let Outcome::NotEvaluable(why) = compare_axes_in(&unrecorded, &app, false) else {
            panic!("expected not evaluable");
        };
        assert!(
            why.message.contains("before maps were recorded")
                && why
                    .message
                    .contains("oracle evidence <view URL> --tooltips"),
            "{}",
            why.message
        );
        // What the older capture does show is still compared, without the map.
        let headed = viz(vec![axis("left", &TICKS, Some(0.0))], &[]);
        let mut drawn = headed.clone();
        drawn.map = app.map.clone();
        assert_eq!(compare_axes_in(&headed, &drawn, false), Outcome::Pass);
        // A capture that records maps still says the map is extra.
        assert_eq!(
            kinds(&compare_axes_in(&unrecorded, &app, true)),
            [DifferenceKind::MapScale]
        );
    }
}
