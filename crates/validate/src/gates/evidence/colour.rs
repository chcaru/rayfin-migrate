//! Mark colours, guide colours, and the shape of what each colour paints.
//!
//! Both sides are read the same way: a screenshot of the panes in which everything but the
//! marks layer is hidden, on a transparent background (Tableau: the canvases of `tab-tvView`;
//! the app: its marks surface), counted by [`histogram`] over the panes' rectangle.
//!
//! [`histogram`] counts the pixels at least half opaque ([`MIN_ALPHA`]; a screenshot stores
//! straight alpha, so an anti-aliased edge keeps its colour), groups near colours into
//! clusters (each exact colour joins the nearest cluster seed within [`JOIN_DELTA_E`], seeds
//! taken most frequent first, so a cluster is named by its most frequent exact colour), and
//! sorts each cluster into one of two classes:
//!
//! - **guides**: neutral clusters (CIE L\*a\*b\* chroma below [`NEUTRAL_CHROMA`]) that are thin
//!   (at least [`THIN_SHARE`] of their pixels have a local thickness of at most [`THIN`]
//!   pixels: gridlines, zero lines, dividers, axis rules, reference lines, the strokes of mark
//!   labels) or light and spanning the panes (L\* at least [`LIGHT`] and as wide or as tall as
//!   [`SPAN`] of the panes: reference bands, banding, a pane fill);
//! - **marks**: everything else.
//!
//! A pixel's local thickness is the shorter of its horizontal and vertical runs within its
//! cluster (used to tell strokes from areas, and point markers from the line they sit on); its
//! ink thickness weighs each pixel of those runs by its opacity, counting the anti-aliasing
//! fringe ([`FRINGE_ALPHA`]) too. [`MarkGeometry`] reports a cluster's stroke: the lower quartile of
//! its ink thicknesses ([`STROKE_PERCENTILE`]: a bar's width, a line's width) and, for line-like
//! clusters, how many blobs are at least 2 px thicker than the stroke and about as large as a
//! disc that wide (point markers). It reports the same shape read with the median as the
//! stroke too, and a difference in shape stands only where both readings find it.
//!
//! The comparisons ([`compare_mark_colours`], [`compare_guide_colours`],
//! [`compare_mark_geometry`]) take Tableau's [`MarkColours`] and the app's. A cluster is
//! *significant* on its side when it holds at least [`SIGNIFICANT`] of its class's pixels (and
//! at least [`MIN_SIGNIFICANT_PIXELS`]) and is not a blend of two larger clusters of its side
//! ([`BLEND_DELTA_E`]: where marks overlap); it is *present* on the other side when a cluster
//! of either class (a classification can flip on a borderline grey) holding at least
//! [`PRESENT`] of its class is within [`Tolerances::mark_colour_delta_e`], or, where the
//! other side's exact colours are at hand ([`compare_zone_colours`] with [`Painted`]), when that
//! side paints it: at least [`PAINTED_MIN_PIXELS`] exact pixels within [`PAINTED_DELTA_E`],
//! holding [`PRESENT`] of its page (a cluster is named after its most frequent member, so the
//! same shades in other proportions can name a cluster differently). A legacy Tableau
//! histogram ([`ColourSource::CanvasOpaque`], opaque canvas pixels only) is not evaluable, and
//! so is a Tableau zone whose coverage is partial or none: only a zone whose panes were counted
//! whole passes or fails.
//!
//! White is the page. Tableau fills many panes with opaque white, so its marks screenshot has
//! a white cluster the size of the panes where the app's transparent surface has none. Near
//! white (within [`PAGE_DELTA_E`] of `#ffffff`) never joins a cluster of another colour, so
//! a light gridline is not absorbed into the fill. The comparisons and the geometry leave
//! near-white clusters out and renormalise the other clusters' shares. As a result, a white
//! mark on a non-white dashboard is not compared.

use std::collections::HashMap;

use rfm_ir::oracle::{
    ColourCluster, ColourCount, ColourCoverage, ColourSource, CoverageStatus, MarkColours,
    MarkGeometry, Rect, StrokeReading,
};

use rfm_ir::gates::{ColourSide, EvidenceCheckKind, PaintedColour};

use super::similarity::Image;
use super::{Difference, DifferenceKind, NotEvaluableReason, Outcome, Rgb, Tolerances};

/// The share of its class's pixels from which a cluster is significant.
pub const SIGNIFICANT: f64 = 0.02;
/// The share of its class's pixels from which a cluster is present.
pub const PRESENT: f64 = 0.005;
/// The fewest pixels a significant cluster holds: below it, a cluster is noise however large
/// its share of a nearly empty class.
pub const MIN_SIGNIFICANT_PIXELS: u64 = 20;
/// How many clusters each list keeps.
pub const MAX_COLOURS: usize = 24;
/// The least alpha counted: half opaque. Fainter pixels are anti-aliasing fringes whose colour,
/// after the screenshot un-premultiplies it, is rounded too coarsely to cluster.
pub const MIN_ALPHA: u8 = 128;
/// How far (CIE76 ΔE) an exact colour may be from a cluster's seed to join it. Anti-aliasing
/// and blending shift a stroke's colour by a few units (`#f47068` beside `#f47464` and `#f57465`:
/// ΔE 3.9 and 3.4; a rarer fringe pixel such as `#f67b63`, ΔE 7.9, makes a cluster of its own far
/// below significance); Tableau's palettes keep their colours far further apart (the closest pair
/// of the default ten is ΔE 26).
pub const JOIN_DELTA_E: f64 = 6.0;
/// The chroma below which a colour is neutral (a grey). Tableau's greys are exactly neutral;
/// the greyest palette colour (`#bab0ac`) has a chroma of about 4.
pub const NEUTRAL_CHROMA: f64 = 2.5;
/// The local thickness, in pixels, at or below which a pixel is part of a thin stroke.
pub const THIN: u32 = 2;
/// The share of thin pixels from which a cluster is a stroke.
pub const THIN_SHARE: f64 = 0.75;
/// The lightness (L\*) from which a neutral cluster spanning the panes is a band or a fill.
pub const LIGHT: f64 = 80.0;
/// The share of the panes' width or height a band spans.
pub const SPAN: f64 = 0.9;
/// The fewest pixels for which a cluster's geometry is measured.
pub const GEOMETRY_MIN_PIXELS: u64 = 50;
/// The largest stroke thickness of a line-like cluster, in pixels.
pub const LINE_LIKE: f64 = 4.0;
/// The fewest pixels of a point marker's thick core, whatever its floor.
pub const MARKER_MIN_PIXELS: usize = 4;
/// The fewest markers counted as "markers drawn" (the other side then must draw some).
pub const MARKERS_MIN: u32 = 3;
/// Markers differ when one side draws at least [`MARKERS_MIN`] and the other fewer than this
/// share as many. A plain line's joins leave thick blobs that count as markers (7 on a line of
/// 56 points; 14 on a line of 49 once the library drew lines nearer Tableau's 3 px, which
/// passed a quarter), while the same markers drawn by two renderers are counted within a
/// factor of two (overlapping markers merge differently).
///
/// The share must stay above 0.29 and below 0.5. A line whose markers were made invisible
/// reads 49 against 14 (0.29) and must fail; it passed at 0.25. Tableau's 4 markers against
/// the app's 1 (median reading 0) must fail too, and they also pass at 0.25. The same markers
/// on two renderers read as low as 7 against 4 (0.57) and must pass. The test
/// `geometry_differences_have_teeth_and_tolerate_a_pixel` holds both ends.
pub const MARKER_SHARE: f64 = 0.4;
/// Thicknesses (of bars and other wide marks) within this many pixels match.
pub const THICKNESS_PX: f64 = 1.0;
/// Thicknesses (of bars and other wide marks) within this share of the larger one match.
pub const THICKNESS_SHARE: f64 = 0.25;
/// Line widths match when the wider is less than this many times the narrower.
pub const LINE_RATIO: f64 = 1.5;
/// The least alpha of an anti-aliasing fringe pixel that is weighed into a line's width.
pub const FRINGE_ALPHA: u8 = 32;
/// How far (ΔE) a fringe pixel's colour may be from its cluster's seed: wider than
/// [`JOIN_DELTA_E`], because a faint pixel's straight colour is rounded coarsely.
pub const FRINGE_DELTA_E: f64 = 12.0;
/// How far (ΔE) a small cluster may be from a mix of two larger clusters of its side to be
/// their blend (where two marks overlap, or a line crosses a rule) rather than a colour of its
/// own.
pub const BLEND_DELTA_E: f64 = 3.0;
/// The largest share of its class a blend holds.
pub const BLEND_SHARE: f64 = 0.1;
/// How near (ΔE) to white a cluster is the page's white: invisible on the page, it is left out
/// of the comparisons, and the shares of its class are taken without it (a pane that Tableau
/// fills with white and the app leaves to the page looks the same to a viewer).
pub const PAGE_DELTA_E: f64 = 3.0;
/// How near (ΔE) to a colour the exact pixels of the other side may be for that side to paint
/// it although its nearest cluster is named after another shade. Clusters are named after their
/// most frequent member, so two sides painting the same two greys (`#d9d9d9` and `#cbcbcb`,
/// ΔE 5.01 apart) in other proportions name their one cluster differently, and by names alone
/// each side's grey is absent from the other. On the eight samples, this test (with
/// [`PAINTED_MIN_PIXELS`]) changes one colour check, from fail to pass, and no pass; it is the
/// colour tolerance ([`Tolerances::mark_colour_delta_e`]) applied to exact colours.
pub const PAINTED_DELTA_E: f64 = 5.0;
/// The fewest exact pixels within [`PAINTED_DELTA_E`] that count as painting a colour, besides
/// [`PRESENT`] of the page's pixels: the same floor as a significant cluster's
/// ([`MIN_SIGNIFICANT_PIXELS`]). On the samples, two colours otherwise counted present rested on
/// 10 and 12 near pixels (0.55 % and 0.63 % of their zones): too few to stand on.
pub const PAINTED_MIN_PIXELS: u64 = 20;

/// The percentile of a colour's per-pixel thicknesses taken as its stroke: low, because where
/// two strokes of a dense line touch, their runs join and measure the pair, and whether they
/// touch turns on a sub-pixel of anti-aliasing (one render merged a zigzag line's neighbouring
/// strokes into a 6 px median where the next measured its 3 px), while a run is never shorter
/// than the stroke it crosses.
pub const STROKE_PERCENTILE: f64 = 0.25;
const UNLABELLED: u32 = u32::MAX;

/// Compares the mark colours of a zone in Tableau with the app's.
#[must_use]
pub fn compare_mark_colours(
    expected: &MarkColours,
    actual: &MarkColours,
    tolerances: &Tolerances,
) -> Outcome {
    compare_class(
        expected,
        actual,
        PaintedSides::default(),
        tolerances,
        Class::Marks,
    )
    .0
}

/// Compares the guide colours (gridlines, zero lines, dividers, reference lines and bands,
/// mark labels) of a zone in Tableau with the app's. The app's histogram must be taken over its
/// panes alone, as Tableau's is: axis rules and ticks drawn outside the panes are guides too.
#[must_use]
pub fn compare_guide_colours(
    expected: &MarkColours,
    actual: &MarkColours,
    tolerances: &Tolerances,
) -> Outcome {
    compare_class(
        expected,
        actual,
        PaintedSides::default(),
        tolerances,
        Class::Guides,
    )
    .0
}

/// Compares the shape of each significant mark colour Tableau paints with the app's cluster of
/// the same colour: the stroke thickness (a bar's width, a line's width; see
/// [`STROKE_PERCENTILE`]) within [`THICKNESS_PX`] or [`THICKNESS_SHARE`], and, between two
/// lines, point markers drawn on one side and not the other (markers are counted on line-like
/// clusters only, so a wider cluster's zero is not a count). Colours absent from the app are left to [`compare_mark_colours`].
///
/// A difference stands only where the lower-quartile reading and the median reading
/// ([`MarkGeometry::median`]) both find it, when both sides carry the median (the gate counts
/// Tableau's colours again from the marks screenshot, so both do): on the samples, six
/// zones within tenths of a pixel of a threshold crossed it in one direction or the other when
/// the statistic moved. A zone whose palettes differ (its mark colour check finds a difference)
/// is not evaluable: a colour paired with its nearest need not paint the same marks.
#[must_use]
pub fn compare_mark_geometry(
    expected: &MarkColours,
    actual: &MarkColours,
    tolerances: &Tolerances,
) -> Outcome {
    compare_geometry(
        expected,
        actual,
        PaintedSides::default(),
        tolerances,
        Drawn::Marks,
    )
}

/// [`compare_mark_geometry`] for panes that hold only text: a worksheet whose marks are all
/// text, or whose one pane (no rows, no columns) holds labelled marks. What a colour paints
/// there is letters, so a line-like stroke that differs is the text's weight (a bold font
/// against a regular one, [`DifferenceKind::TextWeight`]), and the blobs that would count as
/// point markers are parts of letters, so markers are not compared.
#[must_use]
pub fn compare_text_geometry(
    expected: &MarkColours,
    actual: &MarkColours,
    tolerances: &Tolerances,
) -> Outcome {
    compare_geometry(
        expected,
        actual,
        PaintedSides::default(),
        tolerances,
        Drawn::Text,
    )
}

/// What a zone's panes draw, for the names of its shape differences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drawn {
    Marks,
    Text,
}

fn compare_geometry(
    expected: &MarkColours,
    actual: &MarkColours,
    painted: PaintedSides<'_>,
    tolerances: &Tolerances,
    drawn: Drawn,
) -> Outcome {
    if let Err(outcome) = directions(expected, actual) {
        return outcome;
    }
    let (palette, _) = compare_class(expected, actual, painted, tolerances, Class::Marks);
    if !palette.differences().is_empty() {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            format!(
                "zone {}: the palettes differ (see the mark colours), so a colour paired with \
                 its nearest need not paint the same marks",
                expected.zone
            ),
        );
    }
    let mut out = Vec::new();
    let mut compared = 0;
    let (expected_marks, actual_marks) = (on_page(&expected.marks), on_page(&actual.marks));
    for want in significant(&expected_marks) {
        let (Some(colour), Some(a)) = (Rgb::parse(&want.color), want.geometry) else {
            continue;
        };
        let by_name = nearest(colour, &actual_marks, tolerances.mark_colour_delta_e);
        // A colour present only by the app's exact pixels pairs with the cluster holding most.
        let by_pixels = || {
            let cluster = painted.app?.near(colour).1?.hex();
            actual_marks
                .iter()
                .find(|c| c.color == cluster && c.share >= PRESENT)
        };
        let Some((got, b)) = by_name
            .or_else(by_pixels)
            .and_then(|got| Some((got, got.geometry?)))
        else {
            continue;
        };
        compared += 1;
        let quartile = (reading(&a), reading(&b));
        let median = a.median.zip(b.median);
        let line = is_line(quartile.0, quartile.1);
        let at = |what: &str, also: Option<String>| {
            let also = also
                .map(|also| format!("; median reading {also}"))
                .unwrap_or_default();
            format!(
                "zone {}: {what} of {} (app {}{also})",
                expected.zone, want.color, got.color
            )
        };
        if stroke_differs(quartile.0, quartile.1)
            && median.is_none_or(|(x, y)| stroke_differs(x, y))
        {
            let (kind, what) = match (line, drawn) {
                (true, Drawn::Text) => (DifferenceKind::TextWeight, "text weight"),
                (true, Drawn::Marks) => (DifferenceKind::LineWidth, "line width"),
                (false, _) => (DifferenceKind::MarkThickness, "thickness"),
            };
            out.push(Difference::new(
                kind,
                at(
                    what,
                    median.map(|(x, y)| {
                        format!("{:.1} px against {:.1} px", x.thickness, y.thickness)
                    }),
                ),
                format!("{:.1} px", a.thickness),
                format!("{:.1} px", b.thickness),
            ));
        }
        if line
            && drawn == Drawn::Marks
            && markers_differ(quartile.0, quartile.1)
            && median.is_none_or(|(x, y)| markers_differ(x, y))
        {
            out.push(
                Difference::new(
                    DifferenceKind::Markers,
                    at(
                        "point markers",
                        median.map(|(x, y)| format!("{} against {}", x.markers, y.markers)),
                    ),
                    a.markers.to_string(),
                    b.markers.to_string(),
                )
                // Markers are drawn on the side with many of them, and not on the other.
                .sides(a.markers > b.markers, b.markers > a.markers),
            );
        }
    }
    if compared == 0 {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            format!(
                "zone {}: no mark colour with a measured shape on both sides",
                expected.zone
            ),
        );
    }
    Outcome::from_differences(out)
}

/// A geometry's lower-quartile reading.
fn reading(geometry: &MarkGeometry) -> StrokeReading {
    StrokeReading {
        thickness: geometry.thickness,
        markers: geometry.markers,
    }
}

/// Whether two strokes are both line-like.
fn is_line(a: StrokeReading, b: StrokeReading) -> bool {
    a.thickness <= LINE_LIKE && b.thickness <= LINE_LIKE
}

/// Whether two strokes differ: by [`LINE_RATIO`] between lines, else by more than
/// [`THICKNESS_PX`] and [`THICKNESS_SHARE`] of the wider.
fn stroke_differs(a: StrokeReading, b: StrokeReading) -> bool {
    let (wide, narrow) = (a.thickness.max(b.thickness), a.thickness.min(b.thickness));
    if is_line(a, b) {
        narrow <= 0.0 || wide / narrow >= LINE_RATIO
    } else {
        wide - narrow > THICKNESS_PX && wide - narrow > THICKNESS_SHARE * wide
    }
}

/// Whether point markers are drawn on one line and not the other: at least [`MARKERS_MIN`] on
/// one side and fewer than [`MARKER_SHARE`] of them on the other.
fn markers_differ(a: StrokeReading, b: StrokeReading) -> bool {
    let (many, few) = (a.markers.max(b.markers), a.markers.min(b.markers));
    many >= MARKERS_MIN && f64::from(few) < MARKER_SHARE * f64::from(many)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Marks,
    Guides,
}

impl Class {
    fn of(self, colours: &MarkColours) -> &[ColourCluster] {
        match self {
            Self::Marks => &colours.marks,
            Self::Guides => &colours.guides,
        }
    }
}

/// Whether each direction can be judged: (Tableau's colours must be in the app, the app's
/// colours must be in Tableau); or why nothing can. A Tableau zone not counted whole is not
/// evaluable: a colour missing from a partial count is not evidence of a wrong palette, and a
/// pass on what was counted would say more than the evidence does. An app zone counted in
/// part is still judged in the direction its part supports.
fn directions(expected: &MarkColours, actual: &MarkColours) -> Result<(bool, bool), Outcome> {
    let insufficient = |message: String| {
        Err(Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            message,
        ))
    };
    if expected.source == ColourSource::CanvasOpaque {
        return insufficient(format!(
            "zone {}: Tableau's colours were counted on fully opaque canvas pixels only, which \
             misses anti-aliased marks; recapture the evidence",
            expected.zone
        ));
    }
    if actual.source == ColourSource::CanvasOpaque {
        return insufficient(format!(
            "zone {}: the app's colours were not counted on a screenshot",
            expected.zone
        ));
    }
    let status = |colours: &MarkColours| {
        colours
            .coverage
            .as_ref()
            .map_or(CoverageStatus::Complete, |coverage| coverage.status)
    };
    let (theirs, ours) = (status(expected), status(actual));
    if theirs == CoverageStatus::None {
        let reasons = expected
            .coverage
            .as_ref()
            .map(|coverage| coverage.reasons.join("; "))
            .unwrap_or_default();
        return Err(Outcome::not_evaluable(
            NotEvaluableReason::EvidenceMissing,
            format!(
                "zone {}: Tableau's panes could not be counted: {reasons}",
                expected.zone
            ),
        ));
    }
    if ours == CoverageStatus::None {
        return insufficient(format!(
            "zone {}: the app's panes could not be counted",
            expected.zone
        ));
    }
    if theirs == CoverageStatus::Partial {
        let reasons = expected
            .coverage
            .as_ref()
            .map(|coverage| coverage.reasons.join("; "))
            .unwrap_or_default();
        return insufficient(format!(
            "zone {}: Tableau's panes were not counted whole: {reasons}",
            expected.zone
        ));
    }
    if expected.opaque_pixels == 0 {
        return insufficient(format!(
            "zone {}: Tableau's panes paint nothing",
            expected.zone
        ));
    }
    Ok((ours == CoverageStatus::Complete, true))
}

fn compare_class(
    expected: &MarkColours,
    actual: &MarkColours,
    painted: PaintedSides<'_>,
    tolerances: &Tolerances,
    class: Class,
) -> (Outcome, Vec<PaintedColour>) {
    let (missing, extra) = match directions(expected, actual) {
        Ok(found) => found,
        Err(outcome) => return (outcome, Vec::new()),
    };
    let kind = match class {
        Class::Marks => DifferenceKind::MarkColour,
        Class::Guides => DifferenceKind::GuideColour,
    };
    let what = match class {
        Class::Marks => "mark colour",
        Class::Guides => "guide colour",
    };
    let tolerance = tolerances.mark_colour_delta_e;
    let mut out = Vec::new();
    let mut matched = Vec::new();
    let mut check =
        |from: &MarkColours, to: &MarkColours, to_painted: Option<&Painted>, tableau_side: bool| {
            let present: Vec<ColourCluster> = on_page(&to.marks)
                .into_iter()
                .chain(on_page(&to.guides))
                .collect();
            for cluster in significant(&on_page(class.of(from))) {
                let Some(colour) = Rgb::parse(&cluster.color) else {
                    continue;
                };
                if is_blend(cluster, colour, from) {
                    continue;
                }
                let found = present
                    .iter()
                    .filter(|other| other.share >= PRESENT)
                    .filter_map(|other| Some(Rgb::parse(&other.color)?.delta_e(colour)))
                    .fold(f64::INFINITY, f64::min);
                if found <= tolerance {
                    continue;
                }
                if let Some(painted) = to_painted.filter(|p| p.paints(colour)) {
                    let (pixels, page_share, holder, exact) = painted.matched(colour);
                    matched.push(PaintedColour {
                        side: if tableau_side {
                            ColourSide::Tableau
                        } else {
                            ColourSide::App
                        },
                        check: match class {
                            Class::Marks => EvidenceCheckKind::MarkColours,
                            Class::Guides => EvidenceCheckKind::GuideColours,
                        },
                        color: cluster.color.clone(),
                        share: cluster.share,
                        nearest_delta_e: found.is_finite().then_some(found),
                        pixels,
                        page_share,
                        cluster: holder.map(Rgb::hex),
                        exact,
                    });
                    continue;
                }
                let shown = format!("{} ({:.1} %)", cluster.color, cluster.share * 100.0);
                let nearest = if found.is_finite() {
                    format!("(absent; nearest ΔE {found:.1})")
                } else {
                    "(absent)".to_owned()
                };
                out.push(if tableau_side {
                    Difference::new(
                        kind,
                        format!("zone {}: {what} missing from the app", expected.zone),
                        shown,
                        nearest,
                    )
                    .sides(true, false)
                } else {
                    Difference::new(
                        kind,
                        format!("zone {}: {what} not in Tableau", expected.zone),
                        nearest,
                        shown,
                    )
                    .sides(false, true)
                });
            }
        };
    if missing {
        check(expected, actual, painted.app, true);
    }
    if extra {
        check(actual, expected, painted.tableau, false);
    }
    (Outcome::from_differences(out), matched)
}

/// A class's clusters without the page's white ([`PAGE_DELTA_E`]), their shares taken over
/// what remains.
fn on_page(clusters: &[ColourCluster]) -> Vec<ColourCluster> {
    let white = Rgb(255, 255, 255);
    let visible: Vec<&ColourCluster> = clusters
        .iter()
        .filter(|cluster| {
            Rgb::parse(&cluster.color).is_none_or(|c| c.delta_e(white) > PAGE_DELTA_E)
        })
        .collect();
    let total: f64 = visible.iter().map(|cluster| cluster.share).sum();
    visible
        .into_iter()
        .map(|cluster| ColourCluster {
            share: if total > 0.0 {
                cluster.share / total
            } else {
                0.0
            },
            ..cluster.clone()
        })
        .collect()
}

/// The significant clusters of a class.
fn significant(clusters: &[ColourCluster]) -> impl Iterator<Item = &ColourCluster> {
    clusters
        .iter()
        .filter(|cluster| cluster.share >= SIGNIFICANT && cluster.pixels >= MIN_SIGNIFICANT_PIXELS)
}

/// Whether a small cluster is a mix of two larger clusters of the same side (of either class):
/// what a canvas paints where two marks overlap, composited in sRGB.
fn is_blend(cluster: &ColourCluster, colour: Rgb, side: &MarkColours) -> bool {
    if cluster.share > BLEND_SHARE {
        return false;
    }
    let parents: Vec<Rgb> = side
        .marks
        .iter()
        .chain(&side.guides)
        .filter(|other| other.pixels > cluster.pixels && other.color != cluster.color)
        .filter_map(|other| Rgb::parse(&other.color))
        .collect();
    let channels = |c: Rgb| [f64::from(c.0), f64::from(c.1), f64::from(c.2)];
    let c = channels(colour);
    parents.iter().enumerate().any(|(index, &a)| {
        parents[index + 1..].iter().any(|&b| {
            let (a, b) = (channels(a), channels(b));
            let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let length = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if length == 0.0 {
                return false;
            }
            let t = ((c[0] - a[0]) * d[0] + (c[1] - a[1]) * d[1] + (c[2] - a[2]) * d[2]) / length;
            if !(0.05..=0.95).contains(&t) {
                return false;
            }
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a mix of two colours stays within 0..=255"
            )]
            let mix = |k: usize| (a[k] + t * d[k]).round() as u8;
            Rgb(mix(0), mix(1), mix(2)).delta_e(colour) <= BLEND_DELTA_E
        })
    })
}

/// The present cluster nearest to `colour` within `tolerance`.
fn nearest(colour: Rgb, clusters: &[ColourCluster], tolerance: f64) -> Option<&ColourCluster> {
    clusters
        .iter()
        .filter(|cluster| cluster.share >= PRESENT)
        .filter_map(|cluster| Some((cluster, Rgb::parse(&cluster.color)?.delta_e(colour))))
        .filter(|(_, distance)| *distance <= tolerance)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(cluster, _)| cluster)
}

/// The colours a crop of a marks screenshot paints, clustered and classed (see the module
/// documentation). `rect` is in the image's pixels; the result has complete coverage, which
/// the caller lowers when it knows that part of the panes was not on screen.
#[must_use]
pub fn histogram(image: &Image, zone: i64, rect: &Rect) -> MarkColours {
    let mut out = MarkColours {
        zone,
        opaque_pixels: 0,
        colours: Vec::new(),
        source: ColourSource::Screenshot,
        plot: Some(*rect),
        coverage: Some(ColourCoverage::complete()),
        marks: Vec::new(),
        guides: Vec::new(),
    };
    let Some((x0, y0, x1, y1)) = image.clip(rect) else {
        return out;
    };
    let (width, height) = (x1 - x0, y1 - y0);
    let Seeded {
        seeds, cluster_of, ..
    } = seed(image, (x0, y0, x1, y1));

    let mut labels = vec![UNLABELLED; width * height];
    let mut alphas = vec![0_u8; width * height];
    for y in 0..height {
        for x in 0..width {
            let [r, g, b, a] = image.pixel(x0 + x, y0 + y);
            if a >= MIN_ALPHA {
                labels[y * width + x] = cluster_of[&Rgb(r, g, b)];
                alphas[y * width + x] = a;
            }
        }
    }
    let thickness = local_thickness(&labels, width, height);

    // Fringe pixels join their cluster for the ink measure only (they are not counted).
    let mut inked = labels.clone();
    let mut ink = vec![0_f32; width * height];
    let mut fringe_of: HashMap<Rgb, u32> = HashMap::new();
    for y in 0..height {
        for x in 0..width {
            let at = y * width + x;
            let [r, g, b, a] = image.pixel(x0 + x, y0 + y);
            if a < FRINGE_ALPHA {
                continue;
            }
            ink[at] = f32::from(a) / 255.0;
            if a >= MIN_ALPHA {
                continue;
            }
            let colour = Rgb(r, g, b);
            let label = *fringe_of.entry(colour).or_insert_with(|| {
                let lab = colour.lab();
                seeds
                    .iter()
                    .enumerate()
                    .map(|(index, (_, seed))| (index, distance(seed, &lab)))
                    .filter(|(_, d)| *d <= FRINGE_DELTA_E)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .and_then(|(index, _)| u32::try_from(index).ok())
                    .unwrap_or(UNLABELLED)
            });
            inked[at] = label;
        }
    }
    let ink_thickness = ink_thickness(&inked, &ink, width, height);

    let mut stats: Vec<Stats> = (0..seeds.len()).map(|_| Stats::new()).collect();
    for (index, &label) in labels.iter().enumerate() {
        if label == UNLABELLED {
            continue;
        }
        let (x, y) = (index % width, index / width);
        stats[label as usize].add(x, y, alphas[index], thickness[index], ink_thickness[index]);
    }
    let marker_floor = |at: f64| -> Vec<u32> {
        stats
            .iter()
            .map(|s| {
                let stroke = s.stroke_thickness(at);
                if s.pixels >= GEOMETRY_MIN_PIXELS && f64::from(stroke) <= LINE_LIKE {
                    stroke + 2
                } else {
                    u32::MAX
                }
            })
            .collect()
    };
    let markers = count_markers(
        &labels,
        &thickness,
        width,
        height,
        &marker_floor(STROKE_PERCENTILE),
    );
    let median_markers = count_markers(&labels, &thickness, width, height, &marker_floor(0.5));

    let total: u64 = stats.iter().map(|s| s.pixels).sum();
    out.opaque_pixels = total;
    let mut all: Vec<(bool, ColourCluster)> = Vec::new();
    for (index, s) in stats.iter().enumerate() {
        let (colour, lab) = seeds[index];
        let chroma = lab[1].hypot(lab[2]);
        let thin = ratio(s.thin, s.pixels) >= THIN_SHARE;
        let spans = to_f64(s.x1 - s.x0) >= SPAN * to_f64(width)
            || to_f64(s.y1 - s.y0) >= SPAN * to_f64(height);
        let guide = chroma < NEUTRAL_CHROMA && (thin || (lab[0] >= LIGHT && spans));
        let geometry = (s.pixels >= GEOMETRY_MIN_PIXELS).then(|| MarkGeometry {
            thickness: s.stroke_ink(STROKE_PERCENTILE),
            markers: markers[index],
            median: Some(StrokeReading {
                thickness: s.stroke_ink(0.5),
                markers: median_markers[index],
            }),
        });
        all.push((
            guide,
            ColourCluster {
                color: colour.hex(),
                pixels: s.pixels,
                share: 0.0,
                opacity: round3(f64::from(s.alpha_percentile(0.9)) / 255.0),
                geometry,
            },
        ));
    }
    all.sort_by(|a, b| b.1.pixels.cmp(&a.1.pixels).then(a.1.color.cmp(&b.1.color)));
    out.colours = all
        .iter()
        .take(MAX_COLOURS)
        .map(|(_, cluster)| ColourCount {
            color: cluster.color.clone(),
            pixels: cluster.pixels,
        })
        .collect();
    for guide in [false, true] {
        let class_total: u64 = all
            .iter()
            .filter(|(g, _)| *g == guide)
            .map(|(_, c)| c.pixels)
            .sum();
        let kept: Vec<ColourCluster> = all
            .iter()
            .filter(|(g, _)| *g == guide)
            .map(|(_, cluster)| ColourCluster {
                share: round4(ratio(cluster.pixels, class_total)),
                ..cluster.clone()
            })
            .filter(|cluster| cluster.share >= 0.001)
            .take(MAX_COLOURS)
            .collect();
        if guide {
            out.guides = kept;
        } else {
            out.marks = kept;
        }
    }
    out
}

/// A crop's exact colours (pixels at least [`MIN_ALPHA`] opaque), most frequent first, and the
/// cluster seeds they join, as [`histogram`] groups them.
struct Seeded {
    exact: Vec<(Rgb, u64)>,
    seeds: Vec<(Rgb, [f64; 3])>,
    cluster_of: HashMap<Rgb, u32>,
}

fn seed(image: &Image, (x0, y0, x1, y1): (usize, usize, usize, usize)) -> Seeded {
    let mut exact: HashMap<Rgb, u64> = HashMap::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let [r, g, b, a] = image.pixel(x, y);
            if a >= MIN_ALPHA {
                *exact.entry(Rgb(r, g, b)).or_default() += 1;
            }
        }
    }
    let mut exact: Vec<(Rgb, u64)> = exact.into_iter().collect();
    exact.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut seeds: Vec<(Rgb, [f64; 3])> = Vec::new();
    let mut cluster_of: HashMap<Rgb, u32> = HashMap::with_capacity(exact.len());
    // The page's white never absorbs a light grey (a faint gridline), nor joins one.
    let white = Rgb(255, 255, 255).lab();
    let page = |lab: &[f64; 3]| distance(lab, &white) <= PAGE_DELTA_E;
    for (colour, _) in &exact {
        let lab = colour.lab();
        let nearest = seeds
            .iter()
            .enumerate()
            .filter(|(_, (_, seed))| page(seed) == page(&lab))
            .map(|(index, (_, seed))| (index, distance(seed, &lab)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let index = match nearest {
            Some((index, d)) if d <= JOIN_DELTA_E => index,
            _ => {
                seeds.push((*colour, lab));
                seeds.len() - 1
            }
        };
        cluster_of.insert(*colour, u32::try_from(index).unwrap_or(UNLABELLED));
    }
    Seeded {
        exact,
        seeds,
        cluster_of,
    }
}

/// The exact colours a crop of a marks screenshot paints, counted as [`histogram`] counts them
/// (the page's white left out), each with the cluster it joins: what the comparisons consult
/// when a colour's cluster on the other side is named after a neighbouring shade (see
/// [`PAINTED_DELTA_E`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Painted {
    /// Each exact colour on the page, its pixels and its cluster's name.
    colours: Vec<(Rgb, u64, Rgb)>,
    /// The pixels of every exact colour on the page.
    on_page: u64,
}

impl Painted {
    /// The exact colours of `rect` (in the image's pixels).
    #[must_use]
    pub fn of(image: &Image, rect: &Rect) -> Self {
        let Some(clip) = image.clip(rect) else {
            return Self::default();
        };
        let Seeded {
            exact,
            seeds,
            cluster_of,
        } = seed(image, clip);
        let white = Rgb(255, 255, 255);
        let colours: Vec<(Rgb, u64, Rgb)> = exact
            .into_iter()
            .filter(|(colour, _)| colour.delta_e(white) > PAGE_DELTA_E)
            .filter_map(|(colour, pixels)| {
                let seed = seeds.get(*cluster_of.get(&colour)? as usize)?.0;
                Some((colour, pixels, seed))
            })
            .collect();
        let on_page = colours.iter().map(|(_, pixels, _)| pixels).sum();
        Self { colours, on_page }
    }

    /// The pixels of the exact colours within [`PAINTED_DELTA_E`] of `colour`, and the cluster
    /// holding most of them.
    fn near(&self, colour: Rgb) -> (u64, Option<Rgb>) {
        let mut by_cluster: Vec<(Rgb, u64)> = Vec::new();
        for (_, pixels, cluster) in self.exact_near(colour) {
            match by_cluster.iter_mut().find(|(c, _)| *c == cluster) {
                Some((_, total)) => *total += pixels,
                None => by_cluster.push((cluster, pixels)),
            }
        }
        let total = by_cluster.iter().map(|(_, pixels)| pixels).sum();
        let most = by_cluster
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map(|(cluster, _)| cluster);
        (total, most)
    }

    /// The exact colours within [`PAINTED_DELTA_E`] of `colour`, with their pixels and
    /// clusters, most pixels first.
    fn exact_near(&self, colour: Rgb) -> Vec<(Rgb, u64, Rgb)> {
        let mut near: Vec<(Rgb, u64, Rgb)> = self
            .colours
            .iter()
            .filter(|(exact, ..)| exact.delta_e(colour) <= PAINTED_DELTA_E)
            .copied()
            .collect();
        near.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        near
    }

    /// Whether the crop paints `colour`: at least [`PAINTED_MIN_PIXELS`] pixels within
    /// [`PAINTED_DELTA_E`], holding at least [`PRESENT`] of the page's pixels.
    fn paints(&self, colour: Rgb) -> bool {
        let (pixels, _) = self.near(colour);
        pixels >= PAINTED_MIN_PIXELS && ratio(pixels, self.on_page) >= PRESENT
    }

    /// What [`Self::paints`] found for `colour`, for the report: the pixels, their share of the
    /// page, the cluster holding most, and the exact colours (at most five).
    fn matched(&self, colour: Rgb) -> (u64, f64, Option<Rgb>, Vec<ColourCount>) {
        let (pixels, cluster) = self.near(colour);
        let exact = self
            .exact_near(colour)
            .into_iter()
            .take(5)
            .map(|(exact, pixels, _)| ColourCount {
                color: exact.hex(),
                pixels,
            })
            .collect();
        (pixels, ratio(pixels, self.on_page), cluster, exact)
    }
}

/// Each side's exact colours ([`Painted`]), where its marks screenshot is at hand. A side
/// without them is compared by its clusters' names alone.
#[derive(Debug, Clone, Copy, Default)]
pub struct PaintedSides<'a> {
    /// Tableau's exact colours, consulted for the app's colours.
    pub tableau: Option<&'a Painted>,
    /// The app's exact colours, consulted for Tableau's colours.
    pub app: Option<&'a Painted>,
}

/// A zone's three colour comparisons, and the colours they counted present by the other side's
/// exact pixels alone.
#[derive(Debug, Clone)]
pub struct ZoneColours {
    /// Mark colours, guide colours, and the shapes of the marks, in that order.
    pub checks: [Outcome; 3],
    /// The colours present only because the other side paints them ([`Painted`]).
    pub painted: Vec<PaintedColour>,
}

/// A zone's three colour comparisons: mark colours, guide colours, and the shapes of the marks
/// ([`compare_text_geometry`] when `text`), with each side's exact colours consulted as well as
/// its clusters' names.
#[must_use]
pub fn compare_zone_colours(
    expected: &MarkColours,
    actual: &MarkColours,
    painted: PaintedSides<'_>,
    tolerances: &Tolerances,
    text: bool,
) -> ZoneColours {
    let (marks, mut matched) = compare_class(expected, actual, painted, tolerances, Class::Marks);
    let (guides, by_guides) = compare_class(expected, actual, painted, tolerances, Class::Guides);
    matched.extend(by_guides);
    let geometry = compare_geometry(
        expected,
        actual,
        painted,
        tolerances,
        if text { Drawn::Text } else { Drawn::Marks },
    );
    ZoneColours {
        checks: [marks, guides, geometry],
        painted: matched,
    }
}

/// Per-cluster tallies.
struct Stats {
    pixels: u64,
    thin: u64,
    alphas: [u64; 256],
    thickness: Vec<u64>,
    /// Ink thickness in tenths of a pixel.
    ink: Vec<u64>,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Stats {
    fn new() -> Self {
        Self {
            pixels: 0,
            thin: 0,
            alphas: [0; 256],
            thickness: vec![0; 257],
            ink: vec![0; INK_BUCKETS + 1],
            x0: usize::MAX,
            y0: usize::MAX,
            x1: 0,
            y1: 0,
        }
    }

    fn add(&mut self, x: usize, y: usize, alpha: u8, thickness: u32, ink: f32) {
        self.pixels += 1;
        self.alphas[usize::from(alpha)] += 1;
        self.thickness[(thickness as usize).min(256)] += 1;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative thickness in tenths of a pixel, capped"
        )]
        let bucket = ((ink * 10.0).round() as usize).min(INK_BUCKETS);
        self.ink[bucket] += 1;
        if thickness <= THIN {
            self.thin += 1;
        }
        self.x0 = self.x0.min(x);
        self.y0 = self.y0.min(y);
        self.x1 = self.x1.max(x + 1);
        self.y1 = self.y1.max(y + 1);
    }

    /// The stroke read at a percentile of the local thicknesses, in whole pixels.
    fn stroke_thickness(&self, at: f64) -> u32 {
        percentile(&self.thickness, self.pixels, at)
    }

    /// The stroke read at a percentile of the ink thicknesses, in pixels to a tenth.
    fn stroke_ink(&self, at: f64) -> f64 {
        f64::from(percentile(&self.ink, self.pixels, at)) / 10.0
    }

    fn alpha_percentile(&self, at: f64) -> u32 {
        percentile(&self.alphas, self.pixels, at)
    }
}

/// The value at `at` (0 to 1) of a histogram indexed by value; the upper value at a tie.
fn percentile(histogram: &[u64], total: u64, at: f64) -> u32 {
    if total == 0 {
        return 0;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "pixel counts are far below 2^52 and the rank is within them"
    )]
    let rank = ((total as f64) * at).floor() as u64;
    let mut seen = 0;
    for (value, count) in histogram.iter().enumerate() {
        seen += count;
        if seen > rank {
            return u32::try_from(value).unwrap_or(u32::MAX);
        }
    }
    u32::try_from(histogram.len().saturating_sub(1)).unwrap_or(u32::MAX)
}

/// Each labelled pixel's local thickness: the shorter of its horizontal and vertical runs of
/// the same label; 0 for unlabelled pixels.
fn local_thickness(labels: &[u32], width: usize, height: usize) -> Vec<u32> {
    let mut horizontal = vec![0_u32; labels.len()];
    for y in 0..height {
        let row = y * width;
        let mut start = 0;
        while start < width {
            let label = labels[row + start];
            let mut end = start + 1;
            while end < width && labels[row + end] == label {
                end += 1;
            }
            if label != UNLABELLED {
                let run = u32::try_from(end - start).unwrap_or(u32::MAX);
                horizontal[row + start..row + end].fill(run);
            }
            start = end;
        }
    }
    let mut out = horizontal;
    for x in 0..width {
        let mut start = 0;
        while start < height {
            let label = labels[start * width + x];
            let mut end = start + 1;
            while end < height && labels[end * width + x] == label {
                end += 1;
            }
            if label != UNLABELLED {
                let run = u32::try_from(end - start).unwrap_or(u32::MAX);
                for y in start..end {
                    let at = y * width + x;
                    out[at] = out[at].min(run);
                }
            }
            start = end;
        }
    }
    out
}

/// The largest ink thickness tallied, in tenths of a pixel.
const INK_BUCKETS: usize = 2560;

/// Each pixel's ink thickness: the shorter of its horizontal and vertical runs of the same
/// label, each weighed by the pixels' opacity, so that a one-pixel line anti-aliased over two
/// rows measures one pixel, not two. Unlabelled pixels measure 0.
fn ink_thickness(labels: &[u32], ink: &[f32], width: usize, height: usize) -> Vec<f32> {
    let mut horizontal = vec![0_f32; labels.len()];
    for y in 0..height {
        let row = y * width;
        let mut start = 0;
        while start < width {
            let label = labels[row + start];
            let mut end = start + 1;
            while end < width && labels[row + end] == label {
                end += 1;
            }
            if label != UNLABELLED {
                let run: f32 = ink[row + start..row + end].iter().sum();
                horizontal[row + start..row + end].fill(run);
            }
            start = end;
        }
    }
    let mut out = horizontal;
    for x in 0..width {
        let mut start = 0;
        while start < height {
            let label = labels[start * width + x];
            let mut end = start + 1;
            while end < height && labels[end * width + x] == label {
                end += 1;
            }
            if label != UNLABELLED {
                let run: f32 = (start..end).map(|y| ink[y * width + x]).sum();
                for y in start..end {
                    let at = y * width + x;
                    out[at] = out[at].min(run);
                }
            }
            start = end;
        }
    }
    out
}

/// Per label, the blobs (4-connected, same label) of pixels at least as thick as the label's
/// floor and at least [`MARKER_MIN_PIXELS`] large.
fn count_markers(
    labels: &[u32],
    thickness: &[u32],
    width: usize,
    height: usize,
    floor: &[u32],
) -> Vec<u32> {
    let mut counts = vec![0_u32; floor.len()];
    let thick = |at: usize| {
        let label = labels[at];
        label != UNLABELLED && thickness[at] >= floor[label as usize]
    };
    let mut seen = vec![false; labels.len()];
    let mut stack = Vec::new();
    for start in 0..labels.len() {
        if seen[start] || !thick(start) {
            continue;
        }
        let label = labels[start];
        seen[start] = true;
        stack.push(start);
        let mut size = 0;
        while let Some(at) = stack.pop() {
            size += 1;
            let (x, y) = (at % width, at / width);
            let mut visit = |next: usize| {
                if !seen[next] && labels[next] == label && thick(next) {
                    seen[next] = true;
                    stack.push(next);
                }
            };
            if x > 0 {
                visit(at - 1);
            }
            if x + 1 < width {
                visit(at + 1);
            }
            if y > 0 {
                visit(at - width);
            }
            if y + 1 < height {
                visit(at + width);
            }
        }
        if size >= marker_min_pixels(floor[label as usize]) {
            counts[label as usize] += 1;
        }
    }
    counts
}

/// The fewest pixels of a marker's core for a line whose markers are at least `floor` thick: half
/// a square of that side (a disc that wide has about 0.8 of it). Where the strokes of a dense
/// line meet, their joins pass the floor in small wedges, a few pixels each, that another
/// render of the same line draws otherwise.
fn marker_min_pixels(floor: u32) -> usize {
    let side = usize::try_from(floor).unwrap_or(usize::MAX);
    MARKER_MIN_PIXELS.max(side.saturating_mul(side) / 2)
}

fn distance(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[allow(
    clippy::cast_precision_loss,
    reason = "pixel counts are far below 2^52"
)]
fn ratio(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 / whole as f64
    }
}

#[allow(clippy::cast_precision_loss, reason = "image sides are small")]
const fn to_f64(value: usize) -> f64 {
    value as f64
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn round4(value: f64) -> f64 {
    (value * 10000.0).round() / 10000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A transparent canvas to paint rectangles on.
    struct Canvas(Image);

    impl Canvas {
        fn new(width: usize, height: usize) -> Self {
            Self(Image {
                width,
                height,
                rgba: vec![0; width * height * 4],
            })
        }

        fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, colour: [u8; 4]) -> &mut Self {
            for yy in y..y + h {
                for xx in x..x + w {
                    let at = (yy * self.0.width + xx) * 4;
                    self.0.rgba[at..at + 4].copy_from_slice(&colour);
                }
            }
            self
        }

        fn histogram(&self) -> MarkColours {
            histogram(&self.0, 7, &self.0.rect())
        }
    }

    const BLUE: [u8; 4] = [0x4e, 0x79, 0xa7, 255];
    const ORANGE: [u8; 4] = [0xf2, 0x8e, 0x2b, 255];
    const TEAL: [u8; 4] = [0x16, 0x97, 0xa6, 255];
    const GRID: [u8; 4] = [0xd9, 0xd9, 0xd9, 255];
    const LABEL: [u8; 4] = [0x33, 0x33, 0x33, 255];

    /// Two bars, a gridline, a light band and a few label strokes.
    fn bars(bar: [u8; 4], width: usize) -> Canvas {
        let mut canvas = Canvas::new(200, 100);
        canvas
            .fill(0, 0, 200, 20, [0xf0, 0xf0, 0xf0, 255])
            .fill(0, 50, 200, 1, GRID)
            .fill(30, 30, width, 70, bar)
            .fill(120, 60, width, 40, bar);
        for k in 0..6 {
            canvas.fill(80 + 3 * k, 25, 1, 7, LABEL);
        }
        canvas
    }

    #[test]
    fn histogram_separates_marks_from_guides() {
        let colours = bars(BLUE, 20).histogram();
        assert_eq!(colours.source, ColourSource::Screenshot);
        assert_eq!(colours.marks.len(), 1);
        assert_eq!(colours.marks[0].color, "#4e79a7");
        assert!((colours.marks[0].share - 1.0).abs() < 1e-9);
        assert_eq!(colours.marks[0].geometry.unwrap().thickness, 20.0);
        let guides: Vec<&str> = colours.guides.iter().map(|c| c.color.as_str()).collect();
        assert_eq!(guides, ["#f0f0f0", "#d9d9d9", "#333333"]);
        assert_eq!(
            colours.opaque_pixels,
            colours.colours.iter().map(|c| c.pixels).sum::<u64>()
        );
    }

    #[test]
    fn near_colours_join_one_cluster_and_faint_pixels_are_ignored() {
        let mut canvas = Canvas::new(100, 10);
        canvas
            .fill(0, 0, 60, 10, [0xf4, 0x70, 0x68, 255])
            .fill(60, 0, 20, 10, [0xf4, 0x74, 0x64, 200])
            .fill(80, 0, 10, 10, [0xf5, 0x74, 0x65, 255])
            .fill(90, 0, 10, 10, [0x00, 0x00, 0xff, 60]);
        let colours = canvas.histogram();
        assert_eq!(colours.opaque_pixels, 900);
        assert_eq!(colours.marks.len(), 1);
        assert_eq!(colours.marks[0].color, "#f47068");
        assert_eq!(colours.marks[0].pixels, 900);
    }

    #[test]
    fn an_anti_aliased_line_is_counted_with_its_colour() {
        // A diagonal line whose pixels are mostly partly transparent, as a canvas draws it.
        let mut canvas = Canvas::new(100, 100);
        for x in 0..100 {
            canvas.fill(x, x / 2, 1, 2, [0x16, 0x97, 0xa6, 180]);
        }
        let colours = canvas.histogram();
        assert_eq!(colours.marks[0].color, "#1697a6");
        assert!(colours.marks[0].opacity < 0.75);
    }

    fn pass(outcome: &Outcome) -> bool {
        outcome.is_pass()
    }

    #[test]
    fn the_same_marks_pass_and_a_wrong_palette_fails_under_matching_greys() {
        let tolerances = Tolerances::default();
        let tableau = bars(BLUE, 20).histogram();
        assert!(pass(&compare_mark_colours(
            &tableau,
            &bars(BLUE, 20).histogram(),
            &tolerances
        )));
        let wrong = bars(ORANGE, 20).histogram();
        let outcome = compare_mark_colours(&tableau, &wrong, &tolerances);
        let kinds: Vec<_> = outcome
            .differences()
            .iter()
            .map(|d| (d.kind, d.at.clone()))
            .collect();
        assert_eq!(kinds.len(), 2, "{kinds:?}");
        assert!(kinds[0].1.contains("missing from the app"));
        assert!(kinds[1].1.contains("not in Tableau"));
        // The guides are the same, so the guide check passes.
        assert!(pass(&compare_guide_colours(&tableau, &wrong, &tolerances)));
    }

    #[test]
    fn a_white_pane_fill_is_the_page_and_does_not_dilute_the_guides() {
        let tolerances = Tolerances::default();
        let app = bars(BLUE, 20).histogram();
        // Tableau fills the whole pane with white under the same marks and guides.
        let mut tableau = Canvas::new(200, 100);
        tableau.fill(0, 0, 200, 100, [255, 255, 255, 255]);
        let mut with_fill = bars(BLUE, 20);
        for (at, pixel) in with_fill.0.rgba.chunks_exact(4).enumerate() {
            if pixel[3] > 0 {
                tableau.0.rgba[at * 4..at * 4 + 4].copy_from_slice(pixel);
            }
        }
        let tableau = tableau.histogram();
        assert!(
            tableau
                .guides
                .iter()
                .any(|c| c.color == "#ffffff" && c.share > 0.5)
        );
        assert!(pass(&compare_guide_colours(&tableau, &app, &tolerances)));
        assert!(pass(&compare_mark_colours(&tableau, &app, &tolerances)));
        // A gridline the app lacks is still a difference under the fill.
        with_fill = Canvas::new(200, 100);
        with_fill
            .fill(0, 0, 200, 20, [0xf0, 0xf0, 0xf0, 255])
            .fill(30, 30, 20, 70, BLUE)
            .fill(120, 60, 20, 40, BLUE);
        for k in 0..6 {
            with_fill.fill(80 + 3 * k, 25, 1, 7, LABEL);
        }
        let outcome = compare_guide_colours(&tableau, &with_fill.histogram(), &tolerances);
        assert_eq!(outcome.differences().len(), 1, "{outcome:?}");
    }

    #[test]
    fn a_missing_gridline_is_a_guide_difference() {
        let tolerances = Tolerances::default();
        let tableau = bars(BLUE, 20).histogram();
        let mut app = Canvas::new(200, 100);
        app.fill(0, 0, 200, 20, [0xf0, 0xf0, 0xf0, 255])
            .fill(30, 30, 20, 70, BLUE)
            .fill(120, 60, 20, 40, BLUE);
        for k in 0..6 {
            app.fill(80 + 3 * k, 25, 1, 7, LABEL);
        }
        let outcome = compare_guide_colours(&tableau, &app.histogram(), &tolerances);
        assert_eq!(outcome.differences().len(), 1, "{outcome:?}");
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::GuideColour);
        assert!(outcome.differences()[0].expected.starts_with("#d9d9d9"));
        assert!(pass(&compare_mark_colours(
            &tableau,
            &app.histogram(),
            &tolerances
        )));
    }

    #[test]
    fn legacy_and_uncounted_tableau_zones_are_not_evaluable() {
        let tolerances = Tolerances::default();
        let app = bars(BLUE, 20).histogram();
        let mut legacy = app.clone();
        legacy.source = ColourSource::CanvasOpaque;
        assert!(matches!(
            compare_mark_colours(&legacy, &app, &tolerances),
            Outcome::NotEvaluable(_)
        ));
        let mut tiles = app.clone();
        tiles.coverage = Some(ColourCoverage {
            status: CoverageStatus::None,
            reasons: vec!["image tiles".to_owned()],
        });
        let Outcome::NotEvaluable(why) = compare_mark_colours(&tiles, &app, &tolerances) else {
            panic!("expected not evaluable");
        };
        assert_eq!(why.reason, NotEvaluableReason::EvidenceMissing);
    }

    #[test]
    fn a_partial_tableau_zone_is_not_evaluable_and_a_partial_app_zone_is_judged_one_way() {
        let tolerances = Tolerances::default();
        let mut tableau = bars(BLUE, 20).histogram();
        tableau.coverage = Some(ColourCoverage {
            status: CoverageStatus::Partial,
            reasons: vec!["the panes scroll".to_owned()],
        });
        // Not even a colour Tableau paints and the app does not fails: the count is not whole.
        for app in [bars(BLUE, 20), bars(ORANGE, 20)] {
            for outcome in [
                compare_mark_colours(&tableau, &app.histogram(), &tolerances),
                compare_guide_colours(&tableau, &app.histogram(), &tolerances),
                compare_mark_geometry(&tableau, &app.histogram(), &tolerances),
            ] {
                let Outcome::NotEvaluable(why) = outcome else {
                    panic!("expected not evaluable");
                };
                assert_eq!(why.reason, NotEvaluableReason::EvidenceInsufficient);
                assert!(why.message.contains("the panes scroll"));
            }
        }
        let tableau = bars(BLUE, 20).histogram();
        let mut both = bars(BLUE, 20);
        both.fill(160, 30, 20, 70, TEAL);
        let mut app = both.histogram();
        app.coverage = Some(ColourCoverage {
            status: CoverageStatus::Partial,
            reasons: vec!["a surface was not read".to_owned()],
        });
        // What the app counted must be in Tableau; what it may not have counted is not judged.
        assert_eq!(
            compare_mark_colours(&tableau, &app, &tolerances)
                .differences()
                .len(),
            1
        );
        let mut orange = bars(ORANGE, 20).histogram();
        orange.coverage = app.coverage.clone();
        assert_eq!(
            compare_mark_colours(&tableau, &orange, &tolerances)
                .differences()
                .len(),
            1
        );
    }

    fn line(width: usize, markers: bool) -> Canvas {
        marked_line(width, if markers { 5 } else { 0 })
    }

    fn marked_line(width: usize, markers: usize) -> Canvas {
        let mut canvas = Canvas::new(300, 100);
        canvas.fill(0, 50, 300, width, TEAL);
        let step = 300 / markers.max(1);
        for k in 0..markers {
            canvas.fill(step / 2 + step * k, 47, 7, 7, TEAL);
        }
        canvas
    }

    #[test]
    fn geometry_measures_bars_lines_and_markers() {
        let bars = bars(BLUE, 20).histogram();
        assert_eq!(bars.marks[0].geometry.unwrap().markers, 0);
        let plain = line(2, false).histogram().marks[0].geometry.unwrap();
        assert_eq!((plain.thickness, plain.markers), (2.0, 0));
        let marked = line(2, true).histogram().marks[0].geometry.unwrap();
        assert_eq!((marked.thickness, marked.markers), (2.0, 5));
        // A hairline with small round dots, as Tableau draws them (the core is 3 by 3).
        let mut dotted = Canvas::new(300, 100);
        dotted.fill(0, 50, 300, 1, TEAL);
        for k in 0..4 {
            let x = 30 + 70 * k;
            dotted
                .fill(x + 1, 47, 3, 1, TEAL)
                .fill(x, 48, 5, 3, TEAL)
                .fill(x + 1, 51, 3, 1, TEAL);
        }
        let dots = dotted.histogram().marks[0].geometry.unwrap();
        assert_eq!((dots.thickness, dots.markers), (1.0, 4));
        let hairline = line(1, false).histogram().marks[0].geometry.unwrap();
        assert_eq!((hairline.thickness, hairline.markers), (1.0, 0));
    }

    #[test]
    fn geometry_differences_have_teeth_and_tolerate_a_pixel() {
        let tolerances = Tolerances::default();
        let narrow = bars(BLUE, 20).histogram();
        assert!(pass(&compare_mark_geometry(
            &narrow,
            &bars(BLUE, 21).histogram(),
            &tolerances
        )));
        let outcome = compare_mark_geometry(&narrow, &bars(BLUE, 34).histogram(), &tolerances);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::MarkThickness);

        let thin = line(2, true).histogram();
        let outcome = compare_mark_geometry(&thin, &line(4, true).histogram(), &tolerances);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::LineWidth);
        let outcome = compare_mark_geometry(&thin, &line(2, false).histogram(), &tolerances);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::Markers);
        assert!(pass(&compare_mark_geometry(
            &thin,
            &line(2, true).histogram(),
            &tolerances
        )));
        // A few thick blobs where a plain line joins are not the markers that were dropped;
        // markers counted somewhat differently (merged where they overlap) are the same markers.
        let many = marked_line(2, 8).histogram();
        let outcome = compare_mark_geometry(&many, &marked_line(2, 1).histogram(), &tolerances);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::Markers);
        assert!(pass(&compare_mark_geometry(
            &many,
            &marked_line(2, 5).histogram(),
            &tolerances
        )));
        // The joins of a sharper line leave more blobs (14 against 49 markers in a generated
        // app): still markers dropped.
        let outcome = compare_mark_geometry(
            &marked_line(2, 10).histogram(),
            &marked_line(2, 3).histogram(),
            &tolerances,
        );
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::Markers);
    }

    #[test]
    fn strokes_in_panes_of_text_are_its_weight_and_make_no_markers() {
        let tolerances = Tolerances::default();
        let thin = line(2, true).histogram();
        let outcome = compare_text_geometry(&thin, &line(4, true).histogram(), &tolerances);
        assert_eq!(outcome.differences().len(), 1);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::TextWeight);
        assert!(outcome.differences()[0].at.contains("text weight"));
        // Blobs in letters are not markers: one side's blobs and the other's none still pass.
        assert!(pass(&compare_text_geometry(
            &thin,
            &line(2, false).histogram(),
            &tolerances
        )));
        // A stroke wider than a line is not a letter's: still a thickness.
        let outcome = compare_text_geometry(
            &bars(BLUE, 20).histogram(),
            &bars(BLUE, 34).histogram(),
            &tolerances,
        );
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::MarkThickness);
    }

    #[test]
    fn a_shape_difference_stands_only_where_both_readings_find_it() {
        let tolerances = Tolerances::default();
        let tableau = bars(BLUE, 20).histogram();
        let measured = tableau.marks[0].geometry.unwrap();
        assert_eq!(measured.median.map(|m| m.thickness), Some(20.0));
        let app_with = |thickness: f64, median: Option<f64>| {
            let mut app = tableau.clone();
            app.marks[0].geometry = Some(MarkGeometry {
                thickness,
                markers: 0,
                median: median.map(|thickness| StrokeReading {
                    thickness,
                    markers: 0,
                }),
            });
            app
        };
        // The lower quartile crosses the threshold and the median does not: no difference.
        assert!(pass(&compare_mark_geometry(
            &tableau,
            &app_with(30.0, Some(20.5)),
            &tolerances
        )));
        // Both cross it: a difference, the median named beside it.
        let outcome = compare_mark_geometry(&tableau, &app_with(30.0, Some(31.0)), &tolerances);
        let difference = &outcome.differences()[0];
        assert_eq!(difference.kind, DifferenceKind::MarkThickness);
        assert_eq!(difference.actual, "30.0 px");
        assert!(
            difference
                .at
                .contains("median reading 20.0 px against 31.0 px")
        );
        // Evidence without the median reading is judged on the lower quartile alone.
        let outcome = compare_mark_geometry(&tableau, &app_with(30.0, None), &tolerances);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::MarkThickness);
        // Markers: the same rule.
        let thin = line(2, true).histogram();
        let mut plain = line(2, false).histogram();
        let mut only_quartile = plain.marks[0].geometry.unwrap();
        only_quartile.median = Some(StrokeReading {
            thickness: 2.0,
            markers: 5,
        });
        plain.marks[0].geometry = Some(only_quartile);
        assert!(pass(&compare_mark_geometry(&thin, &plain, &tolerances)));
    }

    #[test]
    fn geometry_is_not_judged_where_the_palettes_differ() {
        let tolerances = Tolerances::default();
        // The app paints Tableau's blue thinner and an orange Tableau does not paint: the blue
        // pair need not be the same marks.
        let tableau = bars(BLUE, 20).histogram();
        let mut app = bars(BLUE, 34);
        app.fill(160, 30, 20, 70, ORANGE);
        let Outcome::NotEvaluable(why) =
            compare_mark_geometry(&tableau, &app.histogram(), &tolerances)
        else {
            panic!("expected not evaluable");
        };
        assert_eq!(why.reason, NotEvaluableReason::EvidenceInsufficient);
        assert!(why.message.contains("palettes differ"), "{}", why.message);
        // The same thicker blue alone is a difference.
        let outcome = compare_mark_geometry(&tableau, &bars(BLUE, 34).histogram(), &tolerances);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::MarkThickness);
    }

    #[test]
    fn ink_thickness_reads_anti_aliased_lines_and_has_teeth_on_a_doubled_one() {
        let tolerances = Tolerances::default();
        // A one-pixel line drawn on a pixel row, and the same line drawn across two rows at
        // half opacity: the same width, read about equally.
        let crisp = line(1, false).histogram();
        let mut split = Canvas::new(300, 100);
        split.fill(0, 50, 300, 2, [0x16, 0x97, 0xa6, 140]);
        let split = split.histogram();
        let width = split.marks[0].geometry.unwrap().thickness;
        assert!((width - 1.1).abs() < 0.05, "{width}");
        assert!(pass(&compare_mark_geometry(&crisp, &split, &tolerances)));
        // A line twice as wide, with the same faint fringe either side.
        let mut double = Canvas::new(300, 100);
        double
            .fill(0, 49, 300, 1, [0x16, 0x97, 0xa6, 100])
            .fill(0, 50, 300, 2, TEAL)
            .fill(0, 52, 300, 1, [0x16, 0x97, 0xa6, 100]);
        let double = double.histogram();
        let width = double.marks[0].geometry.unwrap().thickness;
        assert!((width - 2.8).abs() < 0.05, "{width}");
        let outcome = compare_mark_geometry(&split, &double, &tolerances);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::LineWidth);
        assert_eq!(outcome.differences()[0].expected, "1.1 px");
    }

    #[test]
    fn where_two_marks_overlap_the_mix_is_not_a_colour_of_its_own() {
        let tolerances = Tolerances::default();
        // Two translucent-looking areas whose overlap paints their mix, as Tableau does.
        let mut tableau = Canvas::new(200, 100);
        tableau
            .fill(0, 0, 100, 100, BLUE)
            .fill(100, 0, 100, 100, ORANGE)
            .fill(95, 0, 10, 40, [0xa0, 0x84, 0x69, 255]);
        let tableau = tableau.histogram();
        assert_eq!(tableau.marks.len(), 3, "{:?}", tableau.marks);
        let mut app = Canvas::new(200, 100);
        app.fill(0, 0, 100, 100, BLUE)
            .fill(100, 0, 100, 100, ORANGE);
        assert!(pass(&compare_mark_colours(
            &tableau,
            &app.histogram(),
            &tolerances
        )));
        // A small third colour that is not between the two is still a difference.
        let mut other = Canvas::new(200, 100);
        other
            .fill(0, 0, 100, 100, BLUE)
            .fill(100, 0, 100, 100, ORANGE)
            .fill(95, 0, 10, 40, TEAL);
        let outcome = compare_mark_colours(&other.histogram(), &app.histogram(), &tolerances);
        assert_eq!(outcome.differences().len(), 1, "{outcome:?}");
    }

    #[test]
    fn histogram_of_an_empty_crop_paints_nothing() {
        let canvas = Canvas::new(10, 10);
        let colours = canvas.histogram();
        assert_eq!(colours.opaque_pixels, 0);
        assert!(matches!(
            compare_mark_colours(&colours, &colours, &Tolerances::default()),
            Outcome::NotEvaluable(_)
        ));
    }

    /// The zone's three colour comparisons, each side's exact colours consulted.
    fn painted_outcomes(tableau: &Canvas, app: &Canvas) -> ZoneColours {
        let (theirs, ours) = (
            Painted::of(&tableau.0, &tableau.0.rect()),
            Painted::of(&app.0, &app.0.rect()),
        );
        compare_zone_colours(
            &tableau.histogram(),
            &app.histogram(),
            PaintedSides {
                tableau: Some(&theirs),
                app: Some(&ours),
            },
            &Tolerances::default(),
            false,
        )
    }

    #[test]
    fn the_same_two_greys_in_other_proportions_are_present_on_both_sides() {
        const LIGHT_GREY: [u8; 4] = [0xd9, 0xd9, 0xd9, 255];
        const DARK_GREY: [u8; 4] = [0xcb, 0xcb, 0xcb, 255];
        let distance = Rgb(0xd9, 0xd9, 0xd9).delta_e(Rgb(0xcb, 0xcb, 0xcb));
        assert!(
            distance > PAINTED_DELTA_E && distance < JOIN_DELTA_E,
            "{distance}"
        );
        // Gridlines one pixel high, four pixels apart; each side paints both greys, Tableau
        // mostly the light one and the app mostly the dark one.
        let greys = |light: usize, dark: usize| {
            let mut canvas = Canvas::new(200, 100);
            canvas.fill(150, 10, 20, 80, BLUE);
            for k in 0..light {
                canvas.fill(0, 4 * k, 140, 1, LIGHT_GREY);
            }
            for k in light..light + dark {
                canvas.fill(0, 4 * k, 140, 1, DARK_GREY);
            }
            canvas
        };
        let (tableau, app) = (greys(14, 8), greys(2, 6));
        assert_eq!(tableau.histogram().guides[0].color, "#d9d9d9");
        assert_eq!(app.histogram().guides[0].color, "#cbcbcb");
        // By the clusters' names alone, each side's grey is missing from the other.
        let by_name = compare_guide_colours(
            &tableau.histogram(),
            &app.histogram(),
            &Tolerances::default(),
        );
        assert_eq!(by_name.differences().len(), 2, "{by_name:?}");
        let [marks, guides, geometry] = painted_outcomes(&tableau, &app).checks;
        assert!(pass(&marks), "{marks:?}");
        assert!(pass(&guides), "{guides:?}");
        assert!(pass(&geometry), "{geometry:?}");
        // The report names the exact pixels that matched, on each side.
        let painted = painted_outcomes(&tableau, &app).painted;
        let found: Vec<_> = painted
            .iter()
            .map(|p| {
                (
                    p.side,
                    p.color.as_str(),
                    p.pixels,
                    p.cluster.as_deref(),
                    p.exact.first().map(|e| e.color.as_str()),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (
                    ColourSide::Tableau,
                    "#d9d9d9",
                    280,
                    Some("#cbcbcb"),
                    Some("#d9d9d9")
                ),
                (
                    ColourSide::App,
                    "#cbcbcb",
                    1120,
                    Some("#d9d9d9"),
                    Some("#cbcbcb")
                ),
            ],
            "{painted:?}"
        );
        assert!(
            painted
                .iter()
                .all(|p| p.check == EvidenceCheckKind::GuideColours)
        );
    }

    #[test]
    fn a_few_near_pixels_inside_another_shade_do_not_make_a_colour_present() {
        // The app paints another blue, beyond the tolerance from Tableau's but near enough to
        // gather a few pixels of Tableau's exact blue into its cluster.
        const OTHER_BLUE: [u8; 4] = [0x4e, 0x79, 0xb0, 255];
        let distance = Rgb(0x4e, 0x79, 0xa7).delta_e(Rgb(0x4e, 0x79, 0xb0));
        assert!(
            distance > PAINTED_DELTA_E && distance < JOIN_DELTA_E,
            "{distance}"
        );
        let app = |exact: usize| {
            let mut canvas = Canvas::new(200, 100);
            canvas.fill(30, 30, 20, 70, OTHER_BLUE);
            canvas.fill(120, 0, 1, exact, BLUE);
            canvas
        };
        let tableau = bars(BLUE, 20);
        let few = app(PAINTED_MIN_PIXELS as usize - 5);
        assert_eq!(few.histogram().marks[0].color, "#4e79b0");
        assert_eq!(few.histogram().marks.len(), 1);
        let below = painted_outcomes(&tableau, &few);
        assert!(below.painted.is_empty(), "{:?}", below.painted);
        let [marks, ..] = below.checks;
        assert!(
            marks
                .differences()
                .iter()
                .any(|d| d.at.contains("missing from the app") && d.expected.starts_with("#4e79a7")),
            "{marks:?}"
        );
        // From the floor up, the same exact blue is painted.
        let enough = app(PAINTED_MIN_PIXELS as usize);
        let at_floor = painted_outcomes(&tableau, &enough);
        assert_eq!(
            at_floor
                .painted
                .iter()
                .map(|p| (p.side, p.color.as_str(), p.pixels))
                .collect::<Vec<_>>(),
            [(ColourSide::Tableau, "#4e79a7", PAINTED_MIN_PIXELS)]
        );
        let [marks, ..] = at_floor.checks;
        assert!(
            !marks
                .differences()
                .iter()
                .any(|d| d.at.contains("missing from the app")),
            "{marks:?}"
        );
    }
}
