//! Which marks of a viz zone to hover for its tooltips.
//!
//! A worksheet's tooltips take one shape per marks layer and pane (the lines and fields the
//! author wrote for that layer, and a field that is null prints differently), so the plan
//! reaches every layer and pane before it spends the rest of the cap evenly:
//!
//! 1. per layer: its first mark, its first mark with a null (or without one, when the first
//!    holds a null) and its last mark;
//! 2. the first mark of every pane, the k-th pane of each layer before the (k+1)-th of any;
//! 3. marks spread evenly over the rest.
//!
//! Only marks in the zone's visible area are candidates; the others are counted, never hovered.
//! Each mark is hovered where Tableau's hit test answers for it ([`aims`]): a bar inside its
//! segment rather than at its end, a table cell inside its cell rather than at its corner; a
//! mark that marks of a layer drawn above it cover everywhere, or a segment of a stack too short
//! to aim at, is counted as covered, never hovered.

use std::collections::BTreeMap;

use rfm_ir::oracle::{HoverReason, SpecField};

/// A mark of Tableau's scene, as the plan sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PlanMark {
    /// The pane, `[row, column]`.
    pub(super) pane: [u32; 2],
    /// The marks layer, when the mark's values were read.
    pub(super) layer: Option<u32>,
    /// Whether one of its values is null.
    pub(super) has_null: bool,
    /// Whether it is in the zone's visible area.
    pub(super) in_view: bool,
    /// Whether marks drawn over it answer for every point of it ([`aims`]).
    pub(super) covered: bool,
}

/// The marks to hover, by index into `marks`, in order, with why; at most `cap`.
pub(super) fn plan(marks: &[PlanMark], cap: usize) -> Vec<(usize, HoverReason)> {
    let mut chosen: Vec<(usize, HoverReason)> = Vec::new();
    let push = |chosen: &mut Vec<(usize, HoverReason)>, index: Option<usize>, reason| {
        if let Some(index) = index
            && chosen.len() < cap
            && !chosen.iter().any(|(seen, _)| *seen == index)
        {
            chosen.push((index, reason));
        }
    };
    // Layers in order, the marks whose layer is unknown last.
    let mut layers: BTreeMap<(bool, u32), Vec<usize>> = BTreeMap::new();
    for (index, mark) in marks
        .iter()
        .enumerate()
        .filter(|(_, mark)| mark.in_view && !mark.covered)
    {
        let key = mark.layer.map_or((true, 0), |layer| (false, layer));
        layers.entry(key).or_default().push(index);
    }
    for members in layers.values() {
        let first = members.first().copied();
        push(&mut chosen, first, HoverReason::First);
        if members.iter().any(|&index| marks[index].has_null) {
            if first.is_some_and(|index| marks[index].has_null) {
                let clean = members
                    .iter()
                    .copied()
                    .find(|&index| !marks[index].has_null);
                push(&mut chosen, clean, HoverReason::NotNull);
            } else {
                let null = members.iter().copied().find(|&index| marks[index].has_null);
                push(&mut chosen, null, HoverReason::Null);
            }
        }
        push(&mut chosen, members.last().copied(), HoverReason::Last);
    }
    // Every pane's first mark, round robin over the layers.
    let panes: Vec<Vec<usize>> = layers
        .values()
        .map(|members| {
            let mut firsts: BTreeMap<[u32; 2], usize> = BTreeMap::new();
            for &index in members {
                firsts.entry(marks[index].pane).or_insert(index);
            }
            let mut firsts: Vec<usize> = firsts.into_values().collect();
            firsts.sort_unstable();
            firsts
        })
        .collect();
    let rounds = panes.iter().map(Vec::len).max().unwrap_or(0);
    for round in 0..rounds {
        for layer in &panes {
            push(&mut chosen, layer.get(round).copied(), HoverReason::Pane);
        }
    }
    // The rest, spread evenly.
    let rest: Vec<usize> = layers
        .values()
        .flatten()
        .copied()
        .filter(|index| !chosen.iter().any(|(seen, _)| seen == index))
        .collect();
    let wanted = cap.saturating_sub(chosen.len()).min(rest.len());
    for k in 0..wanted {
        let at = if wanted == 1 {
            rest.len() / 2
        } else {
            (k * (rest.len() - 1) + (wanted - 1) / 2) / (wanted - 1)
        };
        push(&mut chosen, rest.get(at).copied(), HoverReason::Spread);
    }
    chosen
}

/// How many marks Tableau's scene places at one point per pane, when those are at least half
/// of the zone's marks: a pane counts when its marks, at least two of at least two tuples, all
/// share one point. The scene gives every slice of a pie the pie's centre, which on a donut is
/// the hole (a mark of another layer, without a tooltip of its own): such positions place no
/// slice. Layers drawn at one point for one tuple (a dual axis of a single value), or a pane
/// of two marks that meet among many placed ones, leave the scene usable. `marks` are
/// `(pane, tuple, x, y)`.
pub(super) fn stacked(marks: &[([u32; 2], u64, f64, f64)]) -> Option<usize> {
    let stacked: usize = stacked_panes(marks).iter().map(|&(n, _, _)| n).sum();
    (stacked > 0 && 2 * stacked >= marks.len()).then_some(stacked)
}

/// The point each pane [`stacked`] counts shares (a pie's centre), in pane order.
pub(super) fn stacked_centres(marks: &[([u32; 2], u64, f64, f64)]) -> Vec<(f64, f64)> {
    stacked_panes(marks)
        .into_iter()
        .map(|(_, x, y)| (x, y))
        .collect()
}

/// Per pane whose marks, at least two of at least two tuples, all share one point: how many
/// marks, and the point.
fn stacked_panes(marks: &[([u32; 2], u64, f64, f64)]) -> Vec<(usize, f64, f64)> {
    let mut panes: BTreeMap<[u32; 2], Vec<(u64, f64, f64)>> = BTreeMap::new();
    for &(pane, tuple, x, y) in marks {
        panes.entry(pane).or_default().push((tuple, x, y));
    }
    panes
        .values()
        .filter(|points| {
            let (t0, x0, y0) = points[0];
            points.len() >= 2
                && points.iter().any(|&(t, _, _)| t != t0)
                && points
                    .iter()
                    .all(|&(_, x, y)| (x - x0).abs() < 0.5 && (y - y0).abs() < 0.5)
        })
        .map(|points| (points.len(), points[0].1, points[0].2))
        .collect()
}

/// Whether `point` lies inside one of `holes` (`(x, y, radius)`, same coordinates), at least
/// a pixel in from its edge, where the anti-aliased rim could belong to a slice.
pub(super) fn in_hole(point: (f64, f64), holes: &[(f64, f64, f64)]) -> bool {
    holes
        .iter()
        .any(|&(x, y, radius)| (point.0 - x).hypot(point.1 - y) <= radius - 1.0)
}

/// A mark's place on screen, as the aim sees it (frame pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placed {
    /// Tableau's scene position of the mark.
    pub(super) x: f64,
    pub(super) y: f64,
    /// Its pane's rectangle, `[x, y, width, height]`, when the scene gave it.
    pub(super) rect: Option<[f64; 4]>,
    /// Its place in the pane as fractions (y counted upwards), when the scene gave it.
    pub(super) at: Option<[f64; 2]>,
    /// The pane, `[row, column]`.
    pub(super) pane: [u32; 2],
    /// The marks layer, when the mark's values were read.
    pub(super) layer: Option<u32>,
    /// Whether the layer draws bars (from Tableau's visual specification).
    pub(super) bar: bool,
    /// Whether the layer draws filled point marks: circles, shapes or squares (from Tableau's
    /// visual specification).
    pub(super) dot: bool,
    /// Whether the bars stand on a continuous axis of bins ([`binned_axis`]).
    pub(super) binned: bool,
}

/// Where a mark's own area is, for telling which mark Tableau's hit test answers for at a point.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Area {
    /// A rectangle `[x0, y0, x1, y1]`: a bar segment or a table cell.
    Rect([f64; 4]),
    /// A point mark (a line's vertex, a text): answers within a few pixels.
    Point(f64, f64),
    /// A filled point mark (a circle, a shape, a square): answers within [`DOT_REACH`].
    Dot(f64, f64),
}

/// How close to a point mark's position its hit test answers, in pixels.
const POINT_REACH: f64 = 2.0;
/// How close to a filled point mark's position its hit test answers over the marks drawn
/// before it, in pixels, kept above what was observed so that a mark is called free only when
/// it surely is. On Tableau Public, hovering each of the 1,470 circles of a public workbook's
/// scatter at its position answered a circle drawn after it whenever one was within 4.5 pixels
/// (1,366 times, always the later one, never one further away); on another public workbook's
/// strip of larger circles, a later circle 5.1 pixels away answered.
const DOT_REACH: f64 = 6.0;
/// How far from a covered filled point mark's position it is aimed instead, in pixels: inside
/// its own reach (the scatter's circles answered for themselves within 4.5 pixels), away from
/// the marks drawn over it.
const DOT_OFFSET: f64 = 2.5;
/// The share of the spacing between neighbouring bars taken as a bar's width, kept below
/// Tableau's widths so that a point is called covered by a bar only when it surely is.
const BAR_SHARE: f64 = 0.7;
/// The shortest segment of a stack that is aimed at, in pixels along the stack. On Tableau
/// Public, hovering the middle of a segment a pixel or two high sometimes answered a
/// neighbouring segment (one sample's stacked bars); taller segments answered for themselves.
/// Segments under a pixel count too: aimed at their scene position, at the stack's bottom,
/// they answered the segment beyond. A layer whose segments are all shorter is still aimed at
/// their middles.
const MIN_SEGMENT: f64 = 4.0;
/// How far past its end a bar's hit test answers, in pixels: its mark label's height. On
/// Tableau Public, a bar drawn over another layer's longer bar answered from about 19 pixels
/// beyond its end (a public workbook's dual-axis bars, scanned pixel by pixel), and a bar under
/// a line from about 18. Whether a bar shows labels is not in the specification, so every bar
/// above another layer's bar is taken to reach this far over it.
const LABEL_REACH: f64 = 20.0;
/// How far past its end a horizontal bar's hit test answers, in pixels: its mark label's width,
/// which grows with the label's text. A horizontal value bar over a longer background bar
/// answered up to 25 pixels beyond its end for a label of three characters (a public workbook,
/// scanned every 3 pixels and identified by clicking), where its hovers had been aimed.
const LABEL_REACH_ACROSS: f64 = 30.0;

/// Where to hover each mark so that Tableau's hit test answers for that mark and no other, or
/// `None` when no point of it does (it is covered). What the hit test does was established by
/// hovering Tableau Public views point by point:
///
/// - A bar's scene position is its end (the top edge of a vertical bar, of each segment of a
///   stack); hovering it answers the segment beyond it. A segment reaches from its end to the
///   next segment's end towards the baseline, the last to the pane's bottom (left for
///   horizontal bars): it is aimed at the middle of that, then at a quarter and three quarters.
///   A segment of a stack shorter than [`MIN_SEGMENT`] is not aimed at, unless no mark of its
///   layer could be otherwise.
/// - A vertical bar on a continuous axis of bins (a histogram) is placed at its bin's upper
///   edge and drawn centred on the bin's middle, half the spacing between bins to the left of
///   its position; hovering its position answers the bar to its right where that one is as
///   tall. It is aimed half a spacing to the left.
/// - A table cell or a square of a grid (a layer whose marks all sit at corners of their panes)
///   is placed at its cell's bottom-right corner, attributed to the pane down and right of it;
///   hovering it answers that pane's cell. It is aimed at the middle of the pane-sized
///   rectangle up and left of its position.
/// - Where marks of two layers cover a point (a line over bars on a dual axis), the mark of the
///   layer drawn on top answers: in Tableau's default order the later layer (observed on two
///   samples' dual axes and on a public workbook's line over bars, where the line answered
///   inside the bars), unless the author moved marks to the front, which the specification
///   does not tell. One exception is inferred: a layer of bars that a later layer's bars would
///   hide wholly (a value bar over a longer background bar) is taken to be drawn above them, as
///   its author meant it to be seen; on a public workbook it answered there.
/// - A bar covered at its middle and quarters is aimed at the middle of the longest stretch of
///   it no layer above covers, when that is at least [`MIN_SEGMENT`] long. A bar of a layer
///   above covers [`LABEL_REACH`] past its end as well ([`LABEL_REACH_ACROSS`] for a horizontal
///   bar), where its label answers.
/// - Bars reaching past their pane's edge are drawn cut at it and aimed inside it.
/// - Of the filled point marks of one layer (circles, shapes, squares), the one drawn later in
///   the scene's order answers where they overlap. A filled mark with a later one within
///   [`DOT_REACH`] of its position is aimed [`DOT_OFFSET`] away from it in the first of eight
///   directions that no later mark reaches, and is covered when none is free.
/// - Any other mark is aimed at its position.
pub(super) fn aims(marks: &[Placed]) -> Vec<Option<(f64, f64)>> {
    let mut areas: Vec<Area> = marks
        .iter()
        .map(|mark| {
            if mark.dot {
                Area::Dot(mark.x, mark.y)
            } else {
                Area::Point(mark.x, mark.y)
            }
        })
        .collect();
    let mut candidates: Vec<Vec<(f64, f64)>> = marks
        .iter()
        .map(|mark| {
            let mut points = vec![(mark.x, mark.y)];
            if mark.dot {
                points.extend((0..8).map(|k| {
                    let angle = f64::from(k) * std::f64::consts::FRAC_PI_4;
                    (
                        mark.x + DOT_OFFSET * angle.cos(),
                        mark.y + DOT_OFFSET * angle.sin(),
                    )
                }));
            }
            points
        })
        .collect();
    // For a bar segment, whether it runs vertically.
    let mut vertical_bar: Vec<Option<bool>> = vec![None; marks.len()];
    let mut layers: BTreeMap<Option<u32>, Vec<usize>> = BTreeMap::new();
    for (index, mark) in marks.iter().enumerate() {
        layers.entry(mark.layer).or_default().push(index);
    }
    // Segments too short to aim at reliably, aimed at only when nothing else of their layer is.
    let mut cramped: Vec<Vec<(f64, f64)>> = vec![Vec::new(); marks.len()];
    for members in layers.values() {
        if let Some(cells) = corner_cells(marks, members) {
            for (index, cell) in cells {
                areas[index] = Area::Rect(cell);
                candidates[index] = vec![((cell[0] + cell[2]) / 2.0, (cell[1] + cell[3]) / 2.0)];
            }
        } else if marks[members[0]].bar {
            for (index, segment, vertical, short) in bar_segments(marks, members) {
                areas[index] = Area::Rect(segment);
                vertical_bar[index] = Some(vertical);
                candidates[index] = [0.5, 0.25, 0.75]
                    .iter()
                    .map(|share| {
                        if vertical {
                            let y = segment[1] + share * (segment[3] - segment[1]);
                            ((segment[0] + segment[2]) / 2.0, y)
                        } else {
                            let x = segment[0] + share * (segment[2] - segment[0]);
                            (x, (segment[1] + segment[3]) / 2.0)
                        }
                    })
                    .collect();
                if short {
                    cramped[index] = std::mem::take(&mut candidates[index]);
                }
            }
        }
    }
    let rank = drawing_order(marks, &layers, &areas);
    let above = |index: usize, other: usize| {
        other != index
            && match (marks[other].layer, marks[index].layer) {
                (Some(a), Some(b)) if a != b => rank[&a] > rank[&b],
                (a, b) => {
                    a == b
                        && other > index
                        && matches!(areas[index], Area::Dot(..))
                        && matches!(areas[other], Area::Dot(..))
                }
            }
    };
    // What a layer drawn above blocks of a bar below it: its bars reach past their ends by
    // their labels' size ([`LABEL_REACH`], [`LABEL_REACH_ACROSS`]).
    let blocking = |index: usize, other: usize| match (areas[other], vertical_bar[other]) {
        (Area::Rect([x0, y0, x1, y1]), Some(vertical)) if vertical_bar[index].is_some() => {
            Area::Rect(if vertical {
                [x0, y0 - LABEL_REACH, x1, y1]
            } else {
                [x0, y0, x1 + LABEL_REACH_ACROSS, y1]
            })
        }
        (area, _) => area,
    };
    let free = |index: usize, (x, y): (f64, f64)| {
        !(0..marks.len()).any(|other| above(index, other) && covers(blocking(index, other), x, y))
    };
    let aim = |index: usize, candidates: &[(f64, f64)]| {
        candidates
            .iter()
            .copied()
            .find(|&point| free(index, point))
            .or_else(|| {
                let (Area::Rect(segment), Some(vertical)) = (areas[index], vertical_bar[index])
                else {
                    return None;
                };
                if candidates.is_empty() {
                    return None;
                }
                let blockers: Vec<[f64; 4]> = (0..marks.len())
                    .filter(|&other| above(index, other))
                    .filter_map(|other| match blocking(index, other) {
                        Area::Rect(rect) => Some(rect),
                        Area::Point(..) | Area::Dot(..) => None,
                    })
                    .collect();
                free_stretch(segment, vertical, &blockers).filter(|&point| free(index, point))
            })
    };
    let mut aimed: Vec<Option<(f64, f64)>> = (0..marks.len())
        .map(|index| aim(index, &candidates[index]))
        .collect();
    for members in layers.values() {
        if members.iter().all(|&index| aimed[index].is_none()) {
            for &index in members {
                aimed[index] = aim(index, &cramped[index]);
            }
        }
    }
    aimed
}

/// How far apart, in pixels, two marks' positions may be across a bar's length and still be
/// taken to share its column (or row): the marks of one category share their axis position.
const SAME_LINE: f64 = 1.0;

/// Takes back the aim of every mark another mark's bar could cover, for a worksheet whose
/// visual specification Tableau could not give, where nothing says which marks are bars. A
/// bar's position is its end and the bar reaches back from it towards its axis, so a mark is
/// left aimed only when no other mark of its pane is placed above it in its column, where a
/// vertical bar would cover it, or right of it in its row, where a horizontal one would. Only
/// the direction in which more of the pane's lines hold several marks is looked at (both on a
/// tie), and marks at their panes' corners (a table's cells, aimed inside them) are left alone.
/// Observed on a sample whose specification fails (a stack of two segments, one of them empty,
/// behind a line on a dual axis): hovering the empty segment's position and the line's vertices
/// inside the bars answered the bars; the marks standing highest answered for themselves. Bars
/// of negative values, which reach up to their axis, are not modelled.
pub(super) fn cover_unknown_kinds(marks: &[Placed], aims: &mut [Option<(f64, f64)>]) {
    let corner = |mark: &Placed| mark.at.is_some_and(|[x, y]| is_corner(x) && is_corner(y));
    // Panes are told apart by their rectangles where the scene gave them: the layers of a dual
    // axis share a rectangle on screen but the scene numbers their panes apart.
    let mut panes: BTreeMap<([u64; 4], [u32; 2]), Vec<usize>> = BTreeMap::new();
    for (index, mark) in marks.iter().enumerate() {
        if !corner(mark) {
            let key = match mark.rect {
                Some(rect) => (rect.map(|edge| edge.round().to_bits()), [0, 0]),
                None => ([0; 4], mark.pane),
            };
            panes.entry(key).or_default().push(index);
        }
    }
    for members in panes.values() {
        // Lines (columns or rows) holding more than one mark.
        let shared = |along: fn(&Placed) -> f64| {
            let mut values: Vec<f64> = members.iter().map(|&index| along(&marks[index])).collect();
            values.sort_by(f64::total_cmp);
            let mut lines = 0;
            let mut run = 1;
            for pair in values.windows(2) {
                if pair[1] - pair[0] <= SAME_LINE {
                    run += 1;
                } else {
                    lines += usize::from(run > 1);
                    run = 1;
                }
            }
            lines + usize::from(run > 1)
        };
        let (columns, rows) = (shared(|mark| mark.x), shared(|mark| mark.y));
        let shadowed: Vec<usize> = members
            .iter()
            .copied()
            .filter(|&index| {
                let mark = &marks[index];
                members.iter().any(|&other| {
                    let by = &marks[other];
                    other != index
                        && ((columns >= rows
                            && (by.x - mark.x).abs() <= SAME_LINE
                            && by.y < mark.y - SAME_LINE)
                            || (rows >= columns
                                && (by.y - mark.y).abs() <= SAME_LINE
                                && by.x > mark.x + SAME_LINE))
                })
            })
            .collect();
        for index in shadowed {
            aims[index] = None;
        }
    }
}

fn covers(area: Area, x: f64, y: f64) -> bool {
    match area {
        Area::Rect([x0, y0, x1, y1]) => x >= x0 && x <= x1 && y >= y0 && y <= y1,
        Area::Point(px, py) => (x - px).hypot(y - py) <= POINT_REACH,
        Area::Dot(px, py) => (x - px).hypot(y - py) <= DOT_REACH,
    }
}

/// Each layer's rank in the drawing order, higher drawn above ([`aims`]): its number, raised
/// above every later layer of bars whose segments would hide all of its own.
fn drawing_order(
    marks: &[Placed],
    layers: &BTreeMap<Option<u32>, Vec<usize>>,
    areas: &[Area],
) -> BTreeMap<u32, f64> {
    let segments = |members: &[usize]| -> Vec<[f64; 4]> {
        members
            .iter()
            .filter(|&&index| marks[index].bar)
            .filter_map(|&index| match areas[index] {
                Area::Rect(rect) => Some(rect),
                Area::Point(..) | Area::Dot(..) => None,
            })
            .collect()
    };
    let inside = |[x0, y0, x1, y1]: [f64; 4], [ox0, oy0, ox1, oy1]: [f64; 4]| {
        const SLACK: f64 = 0.5;
        let within =
            x0 >= ox0 - SLACK && y0 >= oy0 - SLACK && x1 <= ox1 + SLACK && y1 <= oy1 + SLACK;
        // Bars drawn alike on both layers (a measure doubled for its labels) are not hidden on
        // purpose: the default order stands.
        let same = (x0 - ox0).abs() <= SLACK
            && (y0 - oy0).abs() <= SLACK
            && (x1 - ox1).abs() <= SLACK
            && (y1 - oy1).abs() <= SLACK;
        within && !same
    };
    let numbered: Vec<(u32, Vec<[f64; 4]>)> = layers
        .iter()
        .filter_map(|(layer, members)| layer.map(|layer| (layer, segments(members))))
        .collect();
    let mut rank: BTreeMap<u32, f64> = numbered
        .iter()
        .map(|(layer, _)| (*layer, f64::from(*layer)))
        .collect();
    for (k, (layer, own)) in numbered.iter().enumerate() {
        for (later, theirs) in &numbered[k + 1..] {
            let hidden = !own.is_empty()
                && own
                    .iter()
                    .all(|&segment| theirs.iter().any(|&other| inside(segment, other)));
            if hidden {
                let raised = rank[later] + 0.5;
                rank.insert(*layer, rank[layer].max(raised));
            }
        }
    }
    rank
}

/// The middle of the longest stretch along a bar segment's centre line that none of `blockers`
/// covers, when it is at least [`MIN_SEGMENT`] long.
fn free_stretch(segment: [f64; 4], vertical: bool, blockers: &[[f64; 4]]) -> Option<(f64, f64)> {
    let [x0, y0, x1, y1] = segment;
    let (across, start, end) = if vertical {
        ((x0 + x1) / 2.0, y0, y1)
    } else {
        ((y0 + y1) / 2.0, x0, x1)
    };
    let mut cuts: Vec<(f64, f64)> = blockers
        .iter()
        .filter_map(|&[bx0, by0, bx1, by1]| {
            let (lo, hi, a0, a1) = if vertical {
                (by0, by1, bx0, bx1)
            } else {
                (bx0, bx1, by0, by1)
            };
            (across >= a0 && across <= a1 && hi > start && lo < end).then_some((lo, hi))
        })
        .collect();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut best: Option<(f64, f64)> = None;
    let mut from = start;
    for (lo, hi) in cuts.into_iter().chain(std::iter::once((end, end))) {
        if lo - from > best.map_or(0.0, |(a, b)| b - a) {
            best = Some((from, lo));
        }
        from = from.max(hi);
    }
    let (a, b) = best.filter(|(a, b)| b - a >= MIN_SEGMENT)?;
    let middle = (a + b) / 2.0;
    Some(if vertical {
        (across, middle)
    } else {
        (middle, across)
    })
}

fn is_corner(value: f64) -> bool {
    value.abs() < 1e-6 || (value - 1.0).abs() < 1e-6
}

/// The cells of a layer whose marks all sit at corners of their panes (a text table, a grid of
/// squares): each the pane-sized rectangle up and left of the mark's position.
fn corner_cells(marks: &[Placed], members: &[usize]) -> Option<Vec<(usize, [f64; 4])>> {
    if members.len() < 2 {
        return None;
    }
    members
        .iter()
        .map(|&index| {
            let mark = &marks[index];
            let [ax, ay] = mark.at?;
            let [_, _, w, h] = mark.rect?;
            (is_corner(ax) && is_corner(ay) && w > 0.0 && h > 0.0)
                .then_some((index, [mark.x - w, mark.y - h, mark.x, mark.y]))
        })
        .collect()
}

/// Whether a layer's bars lie horizontally: every mark centred across its pane's rows, not all
/// centred across its columns.
fn horizontal(marks: &[Placed], members: &[usize]) -> bool {
    let centre = |v: f64| (v - 0.5).abs() < 1e-6;
    members
        .iter()
        .all(|&index| marks[index].at.is_some_and(|[_, ay]| centre(ay)))
        && !members
            .iter()
            .all(|&index| marks[index].at.is_some_and(|[ax, _]| centre(ax)))
}

/// How far a layer's Gantt bars' lengths per unit of size may spread (largest over smallest)
/// within a stack for a direction to fit them ([`ends_at_positions`]).
const GANTT_SPREAD: f64 = 1.1;

/// Whether a layer of Gantt bars draws each bar back from its scene position to the previous
/// bar's, as stacked bars do, so that [`aims`] can treat them as bars. A Gantt bar's scene
/// position is one end and its size the length, in either direction; the scene does not say
/// which. On a public workbook's stacked Gantt bars (a running total less each size), scanned
/// pixel by pixel, each answered from the previous bar's position up to its own, and at its own
/// position the bar beyond. The direction is told by the sizes (`sizes`, one per mark): in
/// every stack of three or more, the gaps between consecutive positions are proportional to
/// the sizes of the bars that end there (within [`GANTT_SPREAD`]), and not as well to those
/// that start there. Without such a stack, or when both fit, no.
pub(super) fn ends_at_positions(
    marks: &[Placed],
    sizes: &[Option<f64>],
    members: &[usize],
) -> bool {
    let horizontal = horizontal(marks, members);
    let band = |index: usize| {
        if horizontal {
            marks[index].y
        } else {
            marks[index].x
        }
    };
    let mut panes: BTreeMap<[u32; 2], Vec<usize>> = BTreeMap::new();
    for &index in members {
        panes.entry(marks[index].pane).or_default().push(index);
    }
    let mut stacks: Vec<Vec<usize>> = Vec::new();
    for bars in panes.values() {
        let mut places: Vec<f64> = bars.iter().map(|&index| band(index)).collect();
        places.sort_by(f64::total_cmp);
        places.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        for place in places {
            stacks.push(
                bars.iter()
                    .copied()
                    .filter(|&index| (band(index) - place).abs() < 0.5)
                    .collect(),
            );
        }
    }
    let spread = |ratios: &[f64]| {
        let (lo, hi) = ratios
            .iter()
            .fold((f64::INFINITY, 0.0_f64), |(lo, hi), &r| {
                (lo.min(r), hi.max(r))
            });
        hi / lo
    };
    let mut judged = false;
    let mut told_apart = false;
    for stack in &mut stacks {
        if stack.len() < 3 {
            continue;
        }
        // Along the value axis, smallest value first.
        let along = |index: usize| {
            if horizontal {
                marks[index].x
            } else {
                -marks[index].y
            }
        };
        stack.sort_by(|&a, &b| along(a).total_cmp(&along(b)));
        let Some(size): Option<Vec<f64>> = stack
            .iter()
            .map(|&index| sizes.get(index).copied().flatten().filter(|s| *s > 0.0))
            .collect()
        else {
            return false;
        };
        let gaps: Vec<f64> = stack
            .windows(2)
            .map(|pair| along(pair[1]) - along(pair[0]))
            .collect();
        if gaps.iter().any(|&gap| gap <= 0.0) {
            return false;
        }
        let back: Vec<f64> = gaps.iter().zip(&size[1..]).map(|(g, s)| g / s).collect();
        let forward: Vec<f64> = gaps.iter().zip(&size).map(|(g, s)| g / s).collect();
        let (back, forward) = (spread(&back), spread(&forward));
        if back > GANTT_SPREAD {
            return false;
        }
        judged = true;
        told_apart |= forward > GANTT_SPREAD;
    }
    judged && told_apart
}

/// The segments of a layer of bars, `(mark, [x0, y0, x1, y1], vertical, short)`. The bars of a
/// pane at one place along the band axis are a stack; each reaches from its end to the next end
/// towards the baseline (the pane's bottom, or its left for horizontal bars). A segment of a
/// stack of several shorter than [`MIN_SEGMENT`], down to none at all, is `short`. Vertical
/// bars on an axis of bins are centred half the spacing between bins before their positions.
/// A bar reaching past the pane's edge is cut at it. Lone bars
/// whose segment would be empty (a negative value, a baseline that is not the pane's edge) are
/// left out and aimed at their position.
fn bar_segments(marks: &[Placed], members: &[usize]) -> Vec<(usize, [f64; 4], bool, bool)> {
    let horizontal = horizontal(marks, members);
    let mut panes: BTreeMap<[u32; 2], Vec<usize>> = BTreeMap::new();
    for &index in members {
        if marks[index].rect.is_some() {
            panes.entry(marks[index].pane).or_default().push(index);
        }
    }
    let mut segments = Vec::new();
    for bars in panes.values() {
        let Some([px, py, pw, ph]) = marks[bars[0]].rect else {
            continue;
        };
        // Along the band axis (x for vertical bars), the distinct places, for the bars' width.
        let band = |index: usize| {
            if horizontal {
                marks[index].y
            } else {
                marks[index].x
            }
        };
        let mut places: Vec<f64> = bars.iter().map(|&index| band(index)).collect();
        places.sort_by(f64::total_cmp);
        places.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        let gap = places
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .fold(if horizontal { ph } else { pw }, f64::min);
        let half = (BAR_SHARE * gap / 2.0).max(1.0);
        // A histogram's bars are centred half a bin before their positions.
        let shift = if !horizontal && places.len() > 1 && bars.iter().all(|&i| marks[i].binned) {
            gap / 2.0
        } else {
            0.0
        };
        for &place in &places {
            let mut stack: Vec<usize> = bars
                .iter()
                .copied()
                .filter(|&index| (band(index) - place).abs() < 0.5)
                .collect();
            let several = stack.len() > 1;
            if horizontal {
                // Ends from the right, the baseline at the pane's left.
                stack.sort_by(|&a, &b| marks[b].x.total_cmp(&marks[a].x));
                for (k, &index) in stack.iter().enumerate() {
                    let start = stack.get(k + 1).map_or(px, |&next| marks[next].x);
                    let length = marks[index].x - start;
                    if length >= 1.0 || (several && length >= 0.0) {
                        let tip = marks[index].x.min(px + pw);
                        if tip < start {
                            continue;
                        }
                        let seg = [start, place - half, tip, place + half];
                        segments.push((index, seg, false, several && length < MIN_SEGMENT));
                    }
                }
            } else {
                // Ends from the top, the baseline at the pane's bottom.
                stack.sort_by(|&a, &b| marks[a].y.total_cmp(&marks[b].y));
                for (k, &index) in stack.iter().enumerate() {
                    let end = stack.get(k + 1).map_or(py + ph, |&next| marks[next].y);
                    let length = end - marks[index].y;
                    if length >= 1.0 || (several && length >= 0.0) {
                        let tip = marks[index].y.max(py);
                        if tip > end {
                            continue;
                        }
                        let centre = place - shift;
                        let seg = [centre - half, tip, centre + half, end];
                        segments.push((index, seg, true, several && length < MIN_SEGMENT));
                    }
                }
            }
        }
    }
    segments
}

/// The primitive types of filled point marks, whose overlaps [`aims`] resolves by the scene's
/// order.
pub(super) const DOT_KINDS: &[&str] = &["circle", "shape", "square"];

/// The most layers whose cards are matched to them in every order; more are matched in reverse
/// only.
const MAX_MATCHED_LAYERS: usize = 4;

/// Which marks layers draw bars, from Tableau's visual specification: `cards` are its marks
/// specifications in order, each `(primitive type, fields encoded on it)`, and `layers` the
/// fields of each layer's marks as the selection reports them. One card types every layer;
/// with several, the first is the card for all layers and the others belong one to each layer,
/// in an order the specification does not state: the last card was the first layer's on two
/// samples' dual axes, the first card on two public workbooks'.
///
/// Which card is which layer's is told by the fields: a field encoded on one layer's card alone
/// must be among that layer's fields or no other layer's. Every assignment of cards to layers
/// that fits is considered, and a layer is typed by the cards they give it where they agree.
/// A layer they disagree on (nothing tells the cards apart), or with none fitting, is typed as
/// not a bar, which aims at its marks' own positions.
pub(super) fn bar_layers(
    cards: &[(String, Vec<String>)],
    layers: &BTreeMap<u32, Vec<String>>,
) -> BTreeMap<u32, bool> {
    kind_layers(cards, layers, &["bar"])
}

/// Which marks layers draw marks of one of `kinds`, matched to cards as [`bar_layers`] does.
pub(super) fn kind_layers(
    cards: &[(String, Vec<String>)],
    layers: &BTreeMap<u32, Vec<String>>,
    kinds: &[&str],
) -> BTreeMap<u32, bool> {
    let uniform = uniform_kind(cards, kinds);
    let fallback = || {
        layers
            .keys()
            .map(|&layer| (layer, uniform.unwrap_or(false)))
            .collect()
    };
    if cards.len() < 2 || uniform.is_some() {
        return fallback();
    }
    let per_layer = &cards[1..];
    let n = per_layer.len();
    let ids: Vec<u32> = layers.keys().copied().collect();
    if ids.len() != n || ids.iter().enumerate().any(|(i, &id)| count_u32(i) != id) {
        return fallback();
    }
    let shared = &cards[0].1;
    // `assignment[k]` is the layer of card `k + 1`.
    let fits = |assignment: &[usize]| {
        per_layer
            .iter()
            .zip(assignment)
            .all(|((_, fields), &layer)| {
                let layer = count_u32(layer);
                fields
                    .iter()
                    .filter(|field| !shared.contains(field))
                    .all(|field| {
                        layers[&layer].contains(field)
                            || !layers
                                .iter()
                                .any(|(&other, columns)| other != layer && columns.contains(field))
                    })
            })
    };
    let fitting: Vec<Vec<usize>> = if n <= MAX_MATCHED_LAYERS {
        permutations(n).into_iter().filter(|a| fits(a)).collect()
    } else {
        std::iter::once((0..n).rev().collect::<Vec<_>>())
            .filter(|a| fits(a))
            .collect()
    };
    let bar_of = |assignment: &[usize], layer: usize| {
        let k = assignment.iter().position(|&l| l == layer).unwrap_or(0);
        kinds.contains(&per_layer[k].0.as_str())
    };
    (0..n)
        .map(|layer| {
            let bar = !fitting.is_empty() && fitting.iter().all(|a| bar_of(a, layer));
            (count_u32(layer), bar)
        })
        .collect()
}

/// Every order of `0..n`.
fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut out = Vec::new();
    for rest in permutations(n - 1) {
        for at in 0..=rest.len() {
            let mut order = rest.clone();
            order.insert(at, n - 1);
            out.push(order);
        }
    }
    out
}

fn count_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Whether every layer draws bars, when the cards say so for all layers alike: one card, or
/// layer cards (all but the first) of one type. `None` when they differ or there are none.
pub(super) fn uniform_bar(cards: &[(String, Vec<String>)]) -> Option<bool> {
    uniform_kind(cards, &["bar"])
}

/// Whether every layer draws marks of one of `kinds`, as [`uniform_bar`] tells it for bars.
pub(super) fn uniform_kind(cards: &[(String, Vec<String>)], kinds: &[&str]) -> Option<bool> {
    let per_layer = if cards.len() > 1 { &cards[1..] } else { cards };
    let (kind, _) = per_layer.first()?;
    per_layer
        .iter()
        .all(|(other, _)| other == kind)
        .then_some(kinds.contains(&kind.as_str()))
}

/// Whether a shelf's fields put a continuous axis of bins under the bars: a continuous,
/// unaggregated numeric dimension (Tableau's bins on a continuous axis; dates on one have a
/// date type or a date part as their aggregation and are not bins). Observed by hovering
/// across the histograms of two Tableau Public workbooks (bars as wide as a bin, and wider):
/// each bar's scene position is its bin's upper edge, and the bar is drawn centred on the
/// bin's middle at whatever width its author set.
pub(super) fn binned_axis(fields: &[SpecField]) -> bool {
    fields.iter().any(|field| {
        field.role.as_deref() == Some("dimension")
            && field.column_type.as_deref() == Some("continuous")
            && field.aggregation.as_deref() == Some("none")
            && matches!(field.data_type.as_deref(), Some("int" | "float" | "real"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(pane: [u32; 2], layer: Option<u32>, has_null: bool) -> PlanMark {
        PlanMark {
            pane,
            layer,
            has_null,
            in_view: true,
            covered: false,
        }
    }

    #[test]
    fn every_layer_gets_its_first_null_and_last_mark_before_anything_else() {
        let mut marks: Vec<PlanMark> = (0..10).map(|_| mark([0, 0], Some(0), false)).collect();
        marks[4].has_null = true;
        marks.extend((0..10).map(|_| mark([0, 0], Some(1), false)));
        let plan = plan(&marks, 6);
        assert_eq!(
            plan,
            vec![
                (0, HoverReason::First),
                (4, HoverReason::Null),
                (9, HoverReason::Last),
                (10, HoverReason::First),
                (19, HoverReason::Last),
                (11, HoverReason::Spread),
            ]
        );
    }

    #[test]
    fn a_layer_starting_with_a_null_gets_a_mark_without_one() {
        let mut marks: Vec<PlanMark> = (0..4).map(|_| mark([0, 0], Some(0), true)).collect();
        marks[2].has_null = false;
        assert_eq!(
            plan(&marks, 3),
            vec![
                (0, HoverReason::First),
                (2, HoverReason::NotNull),
                (3, HoverReason::Last),
            ]
        );
    }

    #[test]
    fn every_pane_is_reached_before_marks_are_spread() {
        // One layer over three panes of four marks each.
        let marks: Vec<PlanMark> = (0..12).map(|i| mark([i / 4, 0], Some(0), false)).collect();
        let plan = plan(&marks, 5);
        assert_eq!(
            plan,
            vec![
                (0, HoverReason::First),
                (11, HoverReason::Last),
                (4, HoverReason::Pane),
                (8, HoverReason::Pane),
                (6, HoverReason::Spread),
            ]
        );
    }

    #[test]
    fn marks_out_of_view_are_never_planned_and_the_cap_holds() {
        let mut marks: Vec<PlanMark> = (0..100).map(|_| mark([0, 0], None, false)).collect();
        for mark in &mut marks[..50] {
            mark.in_view = false;
        }
        let plan = plan(&marks, 12);
        assert_eq!(plan.len(), 12);
        assert!(plan.iter().all(|(index, _)| *index >= 50));
        assert_eq!(plan[0], (50, HoverReason::First));
        assert_eq!(plan[1], (99, HoverReason::Last));
        let mut indexes: Vec<usize> = plan.iter().map(|(index, _)| *index).collect();
        indexes.dedup();
        assert_eq!(indexes.len(), 12);
    }

    #[test]
    fn a_pane_whose_marks_share_one_point_is_stacked() {
        // A donut: three slices and the hole, all at the centre; a bar beside it in its own pane.
        let mut marks: Vec<([u32; 2], u64, f64, f64)> =
            (0..4).map(|tuple| ([0, 0], tuple, 100.0, 80.0)).collect();
        marks[2].2 = 100.2;
        marks.push(([0, 1], 9, 300.0, 80.0));
        assert_eq!(stacked(&marks), Some(4));
        // Two layers of a line drawn at the same points, two layers of one value, or one mark
        // alone: placed.
        let line: Vec<([u32; 2], u64, f64, f64)> = (0..6u32)
            .map(|i| ([0, 0], u64::from(i / 2), f64::from(i / 2) * 40.0, 50.0))
            .collect();
        assert_eq!(stacked(&line), None);
        assert_eq!(
            stacked(&[([0, 0], 1, 5.0, 5.0), ([0, 0], 1, 5.0, 5.0)]),
            None
        );
        assert_eq!(stacked(&[([0, 0], 1, 1.0, 1.0)]), None);
        // A line of 34 marks, and a pane of two that meet: placed.
        let mut meet: Vec<([u32; 2], u64, f64, f64)> = (0..34u32)
            .map(|i| ([0, 0], u64::from(i), f64::from(i) * 10.0, 50.0))
            .collect();
        meet.extend([([0, 1], 40, 7.0, 7.0), ([0, 1], 41, 7.0, 7.0)]);
        assert_eq!(stacked(&meet), None);
    }

    #[test]
    fn a_stacked_pane_gives_its_pies_centre_and_a_hover_in_its_hole_is_marked() {
        let mut marks: Vec<([u32; 2], u64, f64, f64)> = (0..3)
            .map(|tuple| ([0, 0], tuple, 100.0, 80.0))
            .chain((3..5).map(|tuple| ([0, 1], tuple, 300.0, 80.0)))
            .collect();
        marks.push(([1, 0], 9, 50.0, 50.0));
        assert_eq!(stacked_centres(&marks), vec![(100.0, 80.0), (300.0, 80.0)]);
        let holes = [(100.0, 80.0, 12.0), (300.0, 80.0, 12.0)];
        assert!(in_hole((100.0, 80.0), &holes));
        assert!(in_hole((307.0, 87.0), &holes));
        // On the hole's rim, on a slice, or between the pies: not in a hole.
        assert!(!in_hole((111.5, 80.0), &holes));
        assert!(!in_hole((100.0, 100.0), &holes));
        assert!(!in_hole((200.0, 80.0), &holes));
        assert!(!in_hole((100.0, 80.0), &[]));
    }

    #[test]
    fn fewer_marks_than_the_cap_are_all_hovered() {
        let marks: Vec<PlanMark> = (0..3).map(|_| mark([0, 0], Some(0), false)).collect();
        let mut planned: Vec<usize> = plan(&marks, 12).into_iter().map(|(i, _)| i).collect();
        planned.sort_unstable();
        assert_eq!(planned, vec![0, 1, 2]);
    }

    #[test]
    fn covered_marks_are_never_planned() {
        let mut marks: Vec<PlanMark> = (0..3).map(|_| mark([0, 0], Some(0), false)).collect();
        marks[0].covered = true;
        assert_eq!(
            plan(&marks, 12),
            vec![(1, HoverReason::First), (2, HoverReason::Last)]
        );
    }

    /// A pane of the size of hr's monthly panes: 39 wide, 167 high, at the frame's origin.
    const PANE: [f64; 4] = [0.0, 0.0, 39.0, 167.0];

    fn placed(pane: [u32; 2], layer: u32, bar: bool, at: [f64; 2], rect: [f64; 4]) -> Placed {
        Placed {
            x: rect[0] + at[0] * rect[2],
            y: rect[1] + (1.0 - at[1]) * rect[3],
            rect: Some(rect),
            at: Some(at),
            pane,
            layer: Some(layer),
            bar,
            dot: false,
            binned: false,
        }
    }

    #[test]
    fn a_filled_mark_under_a_later_one_is_aimed_away_from_it() {
        // Circles of one layer at y 100, 104 and 104 (the last two coinciding), and one at 120.
        let rect = [0.0, 0.0, 50.0, 200.0];
        let mut dots: Vec<Placed> = [100.0, 104.0, 104.0, 120.0]
            .iter()
            .map(|&y| placed([0, 0], 0, false, [0.5, 1.0 - y / 200.0], rect))
            .collect();
        for dot in &mut dots {
            dot.dot = true;
        }
        let aimed = aims(&dots);
        // The first is aimed off its position, where the second no longer reaches.
        let (x, y) = aimed[0].expect("aimed");
        assert!(
            (x - 25.0).hypot(y - 100.0) <= DOT_OFFSET + 1e-9,
            "{aimed:?}"
        );
        assert!((x - 25.0).hypot(y - 104.0) > DOT_REACH, "{aimed:?}");
        // The second lies wholly under the third, drawn after it; the last two answer at their
        // positions.
        assert_eq!(aimed[1], None);
        assert_eq!(aimed[2], Some((25.0, 104.0)));
        assert_eq!(aimed[3], Some((25.0, 120.0)));
        // Point marks that are not filled are aimed at their positions.
        for dot in &mut dots {
            dot.dot = false;
        }
        assert_eq!(aims(&dots)[1], Some((25.0, 104.0)));
    }

    #[test]
    fn without_a_specification_only_marks_no_bar_could_cover_are_aimed() {
        // Three months 40 pixels apart, each with a line's vertex, an empty segment at the
        // baseline and a bar's end (one month's vertex above its bar), as on a sample whose
        // specification fails; the empty segments share a row. The scene numbers the line's
        // pane and the bars' pane apart although they share the rectangle. A last mark, in a
        // pane below, is not covered by the marks above its pane.
        let rect = [0.0, 0.0, 120.0, 200.0];
        let at = |pane: u32, x: f64, y: f64| {
            placed([pane, 0], pane, false, [x / 120.0, 1.0 - y / 200.0], rect)
        };
        let mut marks = vec![
            at(0, 20.0, 150.0),
            at(1, 20.0, 190.0),
            at(1, 20.0, 100.0),
            at(0, 60.0, 50.0),
            at(1, 60.0, 190.0),
            at(1, 60.0, 120.0),
            at(0, 100.0, 160.0),
            at(1, 100.0, 190.0),
            at(1, 100.0, 60.0),
        ];
        marks.push(placed(
            [2, 0],
            0,
            false,
            [20.0 / 120.0, 0.5],
            [0.0, 200.0, 120.0, 200.0],
        ));
        let mut aimed = aims(&marks);
        assert!(aimed.iter().all(Option::is_some));
        cover_unknown_kinds(&marks, &mut aimed);
        let free: Vec<usize> = (0..marks.len()).filter(|&i| aimed[i].is_some()).collect();
        assert_eq!(free, vec![2, 3, 8, 9], "{aimed:?}");
        assert_eq!(aimed[3], Some((60.0, 50.0)));
    }

    #[test]
    fn a_histogram_bar_is_aimed_half_a_bin_before_its_position() {
        // Bins 30 pixels apart, each bar placed at its bin's upper edge: x 30 and 60 in a pane
        // 300 wide. The second bar is taller, so the first one's position is inside it.
        let rect = [0.0, 0.0, 300.0, 100.0];
        let mut bars = vec![
            placed([0, 0], 0, true, [0.1, 0.5], rect),
            placed([0, 0], 0, true, [0.2, 0.8], rect),
        ];
        assert_eq!(aims(&bars), vec![Some((30.0, 75.0)), Some((60.0, 60.0))]);
        for bar in &mut bars {
            bar.binned = true;
        }
        assert_eq!(aims(&bars), vec![Some((15.0, 75.0)), Some((45.0, 60.0))]);
        // A lone bar gives no spacing: it stays at its position.
        assert_eq!(aims(&bars[1..]), vec![Some((60.0, 60.0))]);
        // Bins are continuous unaggregated numbers; a continuous date is not a bin.
        let field = |aggregation: &str, data_type: &str| SpecField {
            name: "F".to_owned(),
            field_id: None,
            aggregation: Some(aggregation.to_owned()),
            role: Some("dimension".to_owned()),
            column_type: Some("continuous".to_owned()),
            data_type: Some(data_type.to_owned()),
            calculated: None,
            number_format: None,
        };
        assert!(binned_axis(&[field("none", "int")]));
        assert!(!binned_axis(&[field("none", "date")]));
        assert!(!binned_axis(&[field("trunc-month", "date-time")]));
    }

    #[test]
    fn a_stacked_segment_is_aimed_between_its_end_and_the_next() {
        // Three segments stacked in one band: ends at y 10, 20 and 60 from the top; the pane's
        // bottom is the baseline at 167.
        let marks: Vec<Placed> = [1.0 - 10.0 / 167.0, 1.0 - 20.0 / 167.0, 1.0 - 60.0 / 167.0]
            .iter()
            .map(|&ay| placed([0, 0], 0, true, [0.5, ay], PANE))
            .collect();
        let aims = aims(&marks);
        let near = |got: Option<(f64, f64)>, want: (f64, f64)| {
            let got = got.expect("aimed");
            assert!(
                (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-6,
                "{got:?}"
            );
        };
        near(aims[0], (19.5, 15.0));
        near(aims[1], (19.5, 40.0));
        near(aims[2], (19.5, 113.5));
    }

    #[test]
    fn a_short_segment_of_a_stack_is_not_aimed_at_unless_nothing_else_is() {
        // Ends at y 10, 58, 60 and 60.4: the second segment is 2 pixels high and the third
        // under half a pixel, between taller ones.
        let ay = |y: f64| 1.0 - y / 167.0;
        let stack: Vec<Placed> = [10.0, 58.0, 60.0, 60.4]
            .iter()
            .map(|&y| placed([0, 0], 0, true, [0.5, ay(y)], PANE))
            .collect();
        let aims = aims(&stack);
        assert!(aims[0].is_some() && aims[3].is_some(), "{aims:?}");
        assert_eq!((aims[1], aims[2]), (None, None));
        let at_y = |got: Option<(f64, f64)>, want: f64| {
            let got = got.expect("aimed");
            assert!((got.1 - want).abs() < 1e-6, "{got:?}");
        };
        // A lone short bar is aimed at: nothing borders it.
        let lone = placed([0, 0], 0, true, [0.5, ay(165.0)], PANE);
        at_y(super::aims(&[lone])[0], 166.0);
        // When every segment of the layer is short, they are aimed at their middles.
        let thin: Vec<Placed> = [163.0, 165.0]
            .iter()
            .map(|&y| placed([0, 0], 0, true, [0.5, ay(y)], PANE))
            .collect();
        let thin = super::aims(&thin);
        at_y(thin[0], 164.0);
        at_y(thin[1], 166.0);
    }

    #[test]
    fn a_horizontal_bar_is_aimed_between_the_pane_left_and_its_end() {
        let rect = [100.0, 0.0, 200.0, 20.0];
        let marks = vec![placed([0, 0], 0, true, [0.4, 0.5], rect)];
        assert_eq!(aims(&marks), vec![Some((140.0, 10.0))]);
    }

    #[test]
    fn a_table_cell_is_aimed_up_and_left_of_its_corner() {
        // Cells of 100 by 20 placed at the bottom-right corner, attributed to the next pane.
        let marks = vec![
            placed([1, 1], 0, false, [0.0, 1.0], [100.0, 20.0, 100.0, 20.0]),
            placed([1, 2], 0, false, [1.0, 1.0], [200.0, 20.0, 100.0, 20.0]),
        ];
        assert_eq!(aims(&marks), vec![Some((50.0, 10.0)), Some((250.0, 10.0))]);
        // One mark alone at a corner is a point, not a cell.
        assert_eq!(aims(&marks[..1]), vec![Some((100.0, 20.0))]);
    }

    #[test]
    fn a_later_layer_answers_where_it_covers_an_earlier_one() {
        // Layer 0 a line vertex inside layer 1's bar (hr's dual axis): covered.
        let line_inside = placed([0, 0], 0, false, [0.5, 0.5], PANE);
        let bar = placed([1, 0], 1, true, [0.5, 0.8], PANE);
        assert_eq!(aims(&[line_inside, bar])[0], None);
        // A vertex above the bar's end is its own.
        let line_above = placed([0, 0], 0, false, [0.5, 0.9], PANE);
        assert_eq!(
            aims(&[line_above, bar])[0],
            Some((line_above.x, line_above.y))
        );
        // Layer 0 a bar with layer 1's line vertex at its middle (kpi's dual axis): the bar is
        // aimed at a quarter instead.
        let bar0 = placed([0, 0], 0, true, [0.5, 0.8], PANE);
        let mid = 33.4 + (167.0 - 33.4) / 2.0;
        let vertex = placed([1, 0], 1, false, [0.5, 1.0 - mid / 167.0], PANE);
        let aimed = aims(&[bar0, vertex])[0].expect("aimed");
        assert!(
            (aimed.1 - (33.4 + 0.25 * (167.0 - 33.4))).abs() < 1e-6,
            "{aimed:?}"
        );
    }

    #[test]
    fn a_bar_a_later_layer_would_hide_is_drawn_on_top_and_the_one_behind_aimed_where_it_shows() {
        // Horizontal bars from the pane's left (x 0): layer 0 to x 160 inside layer 1's to x 200
        // (a value bar over a background bar). Layer 0 answers; layer 1 where it shows, past the
        // front bar's label.
        let rect = [0.0, 0.0, 300.0, 20.0];
        let front = placed([0, 0], 0, true, [160.0 / 300.0, 0.5], rect);
        let back = placed([0, 0], 1, true, [200.0 / 300.0, 0.5], rect);
        assert_eq!(
            aims(&[front, back]),
            vec![Some((80.0, 10.0)), Some((195.0, 10.0))]
        );
        // Longer than the later layer's bar: the default order, the later layer on top.
        let longer = placed([0, 0], 0, true, [250.0 / 300.0, 0.5], rect);
        assert_eq!(
            aims(&[longer, back]),
            vec![Some((240.0, 10.0)), Some((100.0, 10.0))]
        );
        // The same bar on both layers: the default order, the earlier one covered.
        let same = placed([0, 0], 0, true, [200.0 / 300.0, 0.5], rect);
        assert_eq!(aims(&[same, back]), vec![None, Some((100.0, 10.0))]);
        // A bar reaching past the pane is cut at its edge.
        let long = placed([0, 0], 0, true, [400.0 / 300.0, 0.5], rect);
        assert_eq!(aims(&[long]), vec![Some((150.0, 10.0))]);
    }

    #[test]
    fn gantt_bars_are_bars_when_the_gaps_follow_the_sizes_of_the_bars_ending_there() {
        // A stack of horizontal Gantt bars at x 67.5, 145.1, 269.5 and 392.4 from the pane's
        // left (a public workbook's, probed): the gaps follow the sizes of the bars that end
        // there, not of those that start there.
        let rect = [0.0, 0.0, 413.0, 23.0];
        let at = |x: f64| placed([0, 0], 0, false, [x / 413.0, 0.5], rect);
        let marks: Vec<Placed> = [67.5, 145.1, 269.5, 392.4].iter().map(|&x| at(x)).collect();
        let members = [0, 1, 2, 3];
        let sizes = [Some(212.0), Some(244.0), Some(391.0), Some(387.0)];
        assert!(ends_at_positions(&marks, &sizes, &members));
        // Sizes that fit the bars starting there instead: not taken for bars.
        let forward = [Some(244.0), Some(391.0), Some(387.0), Some(100.0)];
        assert!(!ends_at_positions(&marks, &forward, &members));
        // Equal sizes fit both directions, and a stack of two tells nothing.
        let even: Vec<Placed> = [50.0, 100.0, 150.0].iter().map(|&x| at(x)).collect();
        assert!(!ends_at_positions(&even, &[Some(1.0); 3], &[0, 1, 2]));
        assert!(!ends_at_positions(&marks, &sizes, &[0, 1]));
        // Taken for bars, each is aimed between the previous position and its own.
        let mut bars = marks;
        for bar in &mut bars {
            bar.bar = true;
        }
        let aimed = aims(&bars);
        let x = |k: usize| aimed[k].expect("aimed").0;
        assert!(
            (x(0) - 33.75).abs() < 1e-6 && (x(1) - 106.3).abs() < 1e-6,
            "{aimed:?}"
        );
    }

    #[test]
    fn bar_layers_match_cards_to_layers_by_their_fields() {
        let card = |kind: &str, fields: &[&str]| {
            (
                kind.to_owned(),
                fields.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>(),
            )
        };
        let layers: BTreeMap<u32, Vec<String>> = [
            (0, vec!["MONTH(D)".to_owned(), "AGG(PY)".to_owned()]),
            (
                1,
                vec![
                    "MONTH(D)".to_owned(),
                    "Colour".to_owned(),
                    "AGG(CY)".to_owned(),
                ],
            ),
        ]
        .into_iter()
        .collect();
        let typed = |a: bool, b: bool| [(0, a), (1, b)].into_iter().collect();
        // hr: All, bars coloured (the second layer's), line; and the cards in the other order.
        let cards = [
            card("bar", &[]),
            card("bar", &["Colour"]),
            card("line", &[]),
        ];
        assert_eq!(bar_layers(&cards, &layers), typed(false, true));
        let cards = [
            card("bar", &[]),
            card("line", &[]),
            card("bar", &["Colour"]),
        ];
        assert_eq!(bar_layers(&cards, &layers), typed(false, true));
        // Nothing tells the cards apart: no layer is typed a bar.
        let cards = [card("circle", &[]), card("bar", &[]), card("line", &[])];
        assert_eq!(bar_layers(&cards, &layers), typed(false, false));
        // A field on a card that only another layer has rules every assignment out.
        let cards = [
            card("bar", &[]),
            card("bar", &["AGG(CY)", "AGG(PY)"]),
            card("line", &[]),
        ];
        assert_eq!(bar_layers(&cards, &layers), typed(false, false));
        // One type for every layer, and a single card.
        let cards = [card("line", &[]), card("bar", &[]), card("bar", &[])];
        assert_eq!(bar_layers(&cards, &layers), typed(true, true));
        assert_eq!(uniform_bar(&cards), Some(true));
        assert_eq!(uniform_bar(&[card("square", &[])]), Some(false));
        assert_eq!(uniform_bar(&[]), None);
    }
}
