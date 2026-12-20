//! Tooltips: the text a viewer sees on hover, with its line structure and styled runs.
//!
//! [`compare_tooltips`] takes the tooltips Tableau showed on a sample of a worksheet's marks
//! and the tooltips the app produces for **every** row of the same worksheet (the caller
//! renders them from the app's tooltip template and the worksheet's data, or reads them by
//! hovering; either way, all of them). Tableau's samples cannot be tied to a row by position
//! (marks are on a canvas and the API gives no positions), so each sample is tied by its text:
//!
//! - each sample's lines, whitespace-normalised with spacer lines dropped, must equal the
//!   lines of at least one app tooltip; a sample with no counterpart is a [`DifferenceKind::Tooltip`];
//! - for the best counterpart (fewest style differences), the styles are compared as for
//!   titles ([`super::text`]): this is what checks Tableau's default tooltip, whose field
//!   labels, order and value formats are not in the workbook;
//! - the command buttons (`Keep Only`, `Exclude`, …) must be the same, in order.
//!
//! No samples (no hovered mark showed a tooltip, or tooltips are off) compares nothing: see
//! [`score_tooltips`]. A sample with an embedded viz (Viz in Tooltip) is compared on its text
//! only.
//!
//! [`score_tooltips`] also counts, for the tooltip gate's number per worksheet: of the
//! tooltips compared, how many agree exactly (no difference, the same command buttons), and how
//! much of the app's tooltips the hover covered.
//!
//! Tableau's hover reads whatever tooltip shows at a point of the zone, which is the tooltip of
//! a zone drawn over it where one is (a transparent sheet floating over a tile, say).
//! [`score_tooltips_under`] takes the tooltips of the zones the app draws over this one as
//! well: a sample that none of the zone's own tooltips has, and one of those has, agrees.

use std::collections::BTreeSet;

use rfm_ir::gates::{
    RowWindow, RowWindowBy, TOOLTIP_LINE_VERSION, TooltipCoverage, TooltipDifference,
    TooltipDifferenceKind, TooltipLine, TooltipReason, TooltipStatus, TooltipTies, TooltipUnpaired,
    TooltipUnpairedReason,
};
use rfm_ir::oracle::{HoveredMark, TextLine, ZoneTooltips, plain_lines};
use rfm_ir::visual::TooltipMode;
use serde_json::Value;

use super::text::compare_lines;
use super::{Difference, DifferenceKind, NotEvaluableReason, Outcome, Tolerances, normalize_space};

/// One tooltip the app shows.
#[derive(Debug, Clone, PartialEq)]
pub struct AppTooltip {
    /// Its lines with styled runs, as the evidence reader would read them.
    pub lines: Vec<TextLine>,
    /// Its command buttons, in order.
    pub actions: Vec<String>,
}

/// Compares Tableau's sampled tooltips of one zone with all of the app's tooltips for the
/// same worksheet.
#[must_use]
pub fn compare_tooltips(
    expected: &ZoneTooltips,
    app: &[AppTooltip],
    tolerances: &Tolerances,
) -> Outcome {
    let head = LineHead {
        dashboard: String::new(),
        zone: String::new(),
        zone_id: Some(expected.zone),
        worksheet: expected.worksheet.clone().unwrap_or_default(),
        tableau_shows: TooltipMode::Responsive,
        silent_layers: BTreeSet::new(),
    };
    score_tooltips(&head, expected, app, tolerances).0
}

/// A tooltip's lines with each line break inside a run made a line of its own: Tableau's page
/// may write two lines as one block with a break (`rows` 2), the app as two.
fn break_lines(lines: &[TextLine]) -> Vec<TextLine> {
    let mut out = Vec::new();
    for line in lines {
        if !line.runs.iter().any(|run| run.text.contains('\n')) {
            out.push(line.clone());
            continue;
        }
        let empty = || TextLine {
            align: line.align.clone(),
            runs: Vec::new(),
            rows: None,
        };
        let mut current = empty();
        for run in &line.runs {
            for (index, part) in run.text.split('\n').enumerate() {
                if index > 0 {
                    out.push(std::mem::replace(&mut current, empty()));
                }
                if !part.is_empty() {
                    let mut piece = run.clone();
                    part.clone_into(&mut piece.text);
                    current.runs.push(piece);
                }
            }
        }
        out.push(current);
    }
    out
}

/// A tooltip's shape: its lines, each as its runs' weights. Tooltips of one layer and pane share
/// it; another layer, or a null that drops a run, makes another.
fn shape(lines: &[TextLine]) -> Vec<Vec<u16>> {
    lines
        .iter()
        .map(|line| line.runs.iter().map(|run| run.font_weight).collect())
        .collect()
}

/// Where a tooltip line belongs, as the caller knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineHead {
    /// The dashboard.
    pub dashboard: String,
    /// The zone's DOM id.
    pub zone: String,
    /// Tableau's zone id.
    pub zone_id: Option<i64>,
    /// The worksheet the zone draws.
    pub worksheet: String,
    /// When the workbook shows the worksheet's tooltips.
    pub tableau_shows: TooltipMode,
    /// Chart layers the plan says show no tooltip.
    pub silent_layers: BTreeSet<u32>,
}

/// How Tableau's evidence capture chooses the marks it hovers: one point per connected blob of
/// painted canvas (light greys skipped), largest first, up to its budget.
pub const HOVER_RULE: &str = "largestBlobs";

/// A line of a zone whose tooltips were not compared.
#[must_use]
pub fn unscored(head: &LineHead, reason: TooltipReason, detail: impl Into<String>) -> TooltipLine {
    TooltipLine {
        version: TOOLTIP_LINE_VERSION,
        dashboard: head.dashboard.clone(),
        zone: head.zone.clone(),
        zone_id: head.zone_id,
        worksheet: head.worksheet.clone(),
        tableau_shows: head.tableau_shows,
        status: TooltipStatus::NotEvaluated,
        compared: 0,
        agreeing: 0,
        differing: 0,
        unpaired: 0,
        unpaired_by: Default::default(),
        unpaired_samples: Vec::new(),
        coverage: TooltipCoverage {
            hovered: 0,
            points: 0,
            of: 0,
            rule: HOVER_RULE.to_owned(),
        },
        app_shows_none: false,
        app_empty: Vec::new(),
        reason: Some(reason),
        detail: Some(detail.into()),
        shapes: 0,
        shapes_seen: 0,
        ties: TooltipTies::default(),
        differences: Vec::new(),
    }
}

/// [`compare_tooltips`], with the zone's line of the tooltip gate.
///
/// - The workbook hides the worksheet's tooltips: switched off (a pass) when the app shows none,
///   whatever Tableau's hover saw there (a tooltip seen is another zone's, floating over this
///   one); differing (`shownWhereHidden`) when it shows any.
/// - Tableau showed tooltips: each is compared, and agrees when it adds no difference; a
///   differing one is classed by [`classify`]. The app showing none is `hiddenWhereShown`.
/// - Tableau showed none on the marks it hovered (or hovered none) where the workbook shows
///   tooltips: the hover missed, and nothing is judged.
#[must_use]
pub fn score_tooltips(
    head: &LineHead,
    expected: &ZoneTooltips,
    app: &[AppTooltip],
    tolerances: &Tolerances,
) -> (Outcome, TooltipLine) {
    score_tooltips_under(head, expected, app, &[], tolerances)
}

/// [`score_tooltips`], with `over` the tooltips of the zones the app draws over this one, each
/// with its zone's id: a sample that no tooltip of the zone's own has is looked for among them,
/// since a viewer's pointer (and Tableau's hover) at that point reaches the zone on top.
#[must_use]
pub fn score_tooltips_under(
    head: &LineHead,
    expected: &ZoneTooltips,
    app: &[AppTooltip],
    over: &[(String, AppTooltip)],
    tolerances: &Tolerances,
) -> (Outcome, TooltipLine) {
    score_tooltips_marked(head, expected, app, None, over, None, Some(&[]), tolerances)
}

/// One mark the app draws, as its evidence lists it: its layer, its row's values, the index in
/// the zone's tooltips of the tooltip a pointer on it shows, and whether a pointer reaches it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppMark {
    /// The chart's layer that draws it.
    pub layer: u32,
    /// Its row's values (the chart's own fields).
    pub values: Vec<serde_json::Value>,
    /// The index of its tooltip among the zone's; `None` when it shows none.
    pub tooltip: Option<usize>,
    /// Whether the page's element at its centre is the chart's; `None` when not tried.
    pub reach: Option<bool>,
    /// Its centre, in CSS pixels in the frame of the zone's plot rectangle; `None` when the
    /// evidence does not state it.
    pub x: Option<f64>,
    /// See [`Self::x`].
    pub y: Option<f64>,
    /// On a map, a point's radius in CSS pixels without its stroke.
    pub r: Option<f64>,
    /// On a map, the latitude a point was placed at, in degrees.
    pub lat: Option<f64>,
    /// See [`Self::lat`].
    pub lon: Option<f64>,
}

/// The marks the app draws in a zone, as its evidence lists them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppMarks {
    /// The marks, in drawing order.
    pub marks: Vec<AppMark>,
    /// False when the chart draws more marks than are listed.
    pub complete: bool,
}

/// How a sample is tied to the app's tooltips.
enum Tie<'a> {
    /// To the tooltips (indices into the zone's) of the app's marks with the hovered mark's
    /// values; empty when those marks show none. `mark` writes the hovered values; `quiet_layers`
    /// lists the layers of tied marks that show no tooltip.
    Mark {
        pool: Vec<usize>,
        mark: String,
        quiet_layers: BTreeSet<u32>,
        row: usize,
    },
    /// By text: no mark the app draws has the hovered values.
    NoSuchMark(&'a HoveredMark),
    /// By text: the app's marks with those values lie under something else.
    Covered,
    /// By text: Tableau's tooltip contradicts the values its hover aimed at ([`misaimed`]).
    Misaimed,
}

/// Whether the app's value `got` is Tableau's value `want`: the same number (to a millionth,
/// relatively), text, truth value or date, or text equal to Tableau's formatted value (the
/// caption of a `Measure Names` member, say).
fn same_value(want: &rfm_ir::oracle::DataValue, got: &serde_json::Value) -> bool {
    use rfm_ir::oracle::NativeValue;
    let text = got.as_str().map(str::trim);
    let formatted = want.formatted.trim();
    if !formatted.is_empty() && text == Some(formatted) {
        return true;
    }
    // A date as ISO 8601, a space for the `T`, without a zone or fractional seconds.
    let iso = |s: &str| -> String {
        let s = s.trim().trim_end_matches('Z').replacen(' ', "T", 1);
        match s.find('.') {
            Some(at) if at >= 19 => s[..at].to_owned(),
            _ => s,
        }
    };
    match &want.value {
        NativeValue::Null | NativeValue::NonFinite { .. } => false,
        NativeValue::Boolean(b) => {
            got.as_bool() == Some(*b)
                || text.is_some_and(|s| s.eq_ignore_ascii_case(if *b { "true" } else { "false" }))
        }
        NativeValue::Number(n) => match (n.as_f64(), got.as_f64()) {
            (Some(a), Some(b)) => (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0),
            _ => false,
        },
        NativeValue::String(s) => text == Some(s.trim()),
        NativeValue::Date { date } => text.is_some_and(|g| {
            let g = iso(g);
            g == *date || g == format!("{date}T00:00:00")
        }),
        NativeValue::DateTime { date_time } => text.is_some_and(|g| {
            let (g, want) = (iso(g), iso(date_time));
            g == want || want.strip_suffix("T00:00:00") == Some(g.as_str())
        }),
    }
}

/// Whether a hovered value is one a tie can use: not null.
fn usable(value: &rfm_ir::oracle::MarkValue) -> bool {
    !matches!(
        value.value.value,
        rfm_ir::oracle::NativeValue::Null | rfm_ir::oracle::NativeValue::NonFinite { .. }
    )
}

/// The fields of Tableau's hovered marks that the app's marks hold: a field whose value, on some
/// hover, is a value of some mark the app draws. Tableau's marks carry fields the app does not
/// query (a calculation on Detail that only drives an action, say); a tie is made on the others.
fn known_fields(expected: &ZoneTooltips, marks: &AppMarks) -> BTreeSet<String> {
    let mut known = BTreeSet::new();
    for value in expected
        .hovers
        .iter()
        .filter_map(|h| h.mark.as_ref())
        .flat_map(|m| &m.values)
        .filter(|v| usable(v))
    {
        if known.contains(&value.field) {
            continue;
        }
        if marks
            .marks
            .iter()
            .any(|m| m.values.iter().any(|got| same_value(&value.value, got)))
        {
            known.insert(value.field.clone());
        }
    }
    known
}

/// Ties one hovered mark to the app's marks that have its values (on the known fields).
fn tie_mark<'a>(
    hovered: &'a HoveredMark,
    marks: &AppMarks,
    known: &BTreeSet<String>,
) -> Option<Tie<'a>> {
    let wanted: Vec<_> = hovered
        .values
        .iter()
        .filter(|v| usable(v) && known.contains(&v.field))
        .collect();
    if wanted.is_empty() {
        return None;
    }
    // The marks with the most of the hovered values; all of them, or a majority (two at least) when
    // Tableau's mark carries a number the app's has not (a constant on a dual axis, say, that
    // equals some other mark's value by chance). Every text, date and truth value must be held.
    let held = |m: &AppMark, v: &&rfm_ir::oracle::MarkValue| {
        m.values.iter().any(|got| same_value(&v.value, got))
    };
    let counts: Vec<usize> = marks
        .marks
        .iter()
        .map(|m| {
            let dimensions = wanted.iter().all(|v| {
                matches!(v.value.value, rfm_ir::oracle::NativeValue::Number(_)) || held(m, v)
            });
            if dimensions {
                wanted.iter().filter(|v| held(m, v)).count()
            } else {
                0
            }
        })
        .collect();
    let best = counts.iter().copied().max().unwrap_or(0);
    if best == 0 || (best < wanted.len() && (best < 2 || best * 2 <= wanted.len())) {
        return Some(Tie::NoSuchMark(hovered));
    }
    let reached: Vec<(usize, &AppMark)> = marks
        .marks
        .iter()
        .enumerate()
        .zip(counts)
        .filter_map(|((i, m), count)| (count == best && m.reach != Some(false)).then_some((i, m)))
        .collect();
    let Some(&(row, first)) = reached.first() else {
        return Some(Tie::Covered);
    };
    let pool: BTreeSet<usize> = reached.iter().filter_map(|(_, m)| m.tooltip).collect();
    let quiet_layers = reached
        .iter()
        .filter_map(|(_, m)| m.tooltip.is_none().then_some(m.layer))
        .collect();
    let mark = hovered
        .values
        .iter()
        .map(|v| {
            let missing = usable(v) && known.contains(&v.field) && !held(first, &v);
            format!(
                "{} = {}{}",
                v.field,
                v.value.formatted,
                if missing {
                    " (not on the app's mark)"
                } else {
                    ""
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some(Tie::Mark {
        pool: pool.into_iter().collect(),
        mark,
        quiet_layers,
        row,
    })
}

/// Whether Tableau's own tooltip contradicts the values of the mark its hover aimed at, so that
/// the tooltip shown is another mark's (two marks at the point, or an aim off by a cell): a
/// `Label: value` line whose label is a hovered field's name (outer aggregation removed) and whose
/// value is another text, or another number at the precision written (or as a percent).
fn misaimed(hovered: &rfm_ir::oracle::HoveredMark, sample: &[TextLine]) -> bool {
    let lines = text_lines(sample);
    let base = |field: &str| -> String {
        let field = field.trim();
        match (field.find('('), field.strip_suffix(')')) {
            (Some(at), Some(inner))
                if at > 0 && field[..at].chars().all(|c| c.is_ascii_alphabetic()) =>
            {
                inner[at + 1..].trim().to_owned()
            }
            _ => field.to_owned(),
        }
    };
    hovered.values.iter().filter(|v| usable(v)).any(|v| {
        let names = [v.field.trim().to_owned(), base(&v.field)];
        let want = v.value.formatted.trim();
        lines.iter().any(|line| {
            let (Some(name), got) = label(line) else {
                return false;
            };
            if !names.iter().any(|n| n.eq_ignore_ascii_case(name.trim())) {
                return false;
            }
            let got = got.trim();
            let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            if got.is_empty() || squash(got) == squash(want) {
                return false;
            }
            match (number(want), number(got)) {
                (Some((a, _)), Some((b, step))) => {
                    let near = |x: f64| (x - b).abs() <= step / 2.0 + 1e-9 * b.abs().max(1.0);
                    !(near(a) || near(-a) || near(a * 100.0))
                }
                (None, None) => true,
                _ => false,
            }
        })
    })
}

/// The numbers a tooltip writes, word by word, with the size of each one's last digit.
fn written_numbers(lines: &[String]) -> Vec<(f64, f64)> {
    lines
        .iter()
        .flat_map(|line| line.split_whitespace())
        .filter_map(|word| number(word.trim_end_matches([',', ';', ':'])))
        .collect()
}

/// Whether Tableau's tooltip writes numbers but none of the hovered mark's, while each of the
/// app's tooltips at the mark tied writes one of them: Tableau showed the tooltip of another mark
/// at the point (a stacked segment, a mark of the other axis), which no label tells
/// ([`misaimed`]). A field the app writes in place of the one Tableau writes is not taken for
/// this: Tableau's tooltip fields are the hovered mark's, so Tableau writes one of its numbers.
fn outnumbered(
    hovered: &rfm_ir::oracle::HoveredMark,
    sample: &[TextLine],
    tied: &[&AppTooltip],
) -> bool {
    let wanted: Vec<f64> = hovered
        .values
        .iter()
        .filter(|v| usable(v))
        .filter_map(|v| match &v.value.value {
            rfm_ir::oracle::NativeValue::Number(n) => n.as_f64(),
            _ => None,
        })
        .collect();
    let writes_one = |written: &[(f64, f64)]| {
        wanted.iter().any(|&a| {
            written.iter().any(|&(b, step)| {
                let near = |x: f64| (x - b).abs() <= step / 2.0 + 1e-9 * b.abs().max(1.0);
                near(a) || near(-a) || near(a * 100.0)
            })
        })
    };
    let tableau = written_numbers(&text_lines(sample));
    !wanted.is_empty()
        && !tableau.is_empty()
        && !writes_one(&tableau)
        && !tied.is_empty()
        && tied
            .iter()
            .all(|t| writes_one(&written_numbers(&text_lines(&t.lines))))
}

/// The tooltips of the app's marks on a layer above the tied ones that hold one of the hovered
/// members (a text, date or truth value) and show Tableau's text, when no tied mark shows it:
/// Tableau's hover reports a mark of a lower layer (a map's filled areas) and shows the tooltip of
/// the mark drawn over it at the point (that layer's symbol for the same member). `None` when a
/// tied mark shows Tableau's text, or no mark above does.
fn upper_layer(
    hovered: &rfm_ir::oracle::HoveredMark,
    sample: &[TextLine],
    marks: &AppMarks,
    app: &[AppTooltip],
    pool: &[usize],
) -> Option<Vec<usize>> {
    let text = text_lines(sample);
    let shows = |i: usize| app.get(i).is_some_and(|t| text_lines(&t.lines) == text);
    if pool.iter().any(|&i| shows(i)) {
        return None;
    }
    let tied = marks
        .marks
        .iter()
        .filter(|m| m.tooltip.is_some_and(|i| pool.contains(&i)))
        .map(|m| m.layer)
        .min()?;
    let members: Vec<_> = hovered
        .values
        .iter()
        .filter(|v| usable(v) && !matches!(v.value.value, rfm_ir::oracle::NativeValue::Number(_)))
        .collect();
    let upper: BTreeSet<usize> = marks
        .marks
        .iter()
        .filter(|m| m.layer > tied && m.reach != Some(false))
        .filter(|m| {
            members
                .iter()
                .any(|v| m.values.iter().any(|got| same_value(&v.value, got)))
        })
        .filter_map(|m| m.tooltip.filter(|&i| shows(i)))
        .collect();
    (!upper.is_empty()).then(|| upper.into_iter().collect())
}

/// Ties Tableau's sample `index` to the app's marks: by the first of its hovers whose mark the
/// app draws and whose values Tableau's tooltip does not contradict ([`misaimed`],
/// [`outnumbered`]); else why none could be (`None`: no hover of it recorded usable values). A
/// tie to marks none of which shows Tableau's text moves to the marks over them that do
/// ([`upper_layer`]).
fn tie_sample<'a>(
    expected: &'a ZoneTooltips,
    index: usize,
    sample: &[TextLine],
    marks: &AppMarks,
    app: &[AppTooltip],
    known: &BTreeSet<String>,
) -> Option<Tie<'a>> {
    let mut fallback = None;
    for hover in &expected.hovers {
        if hover.sample.and_then(|s| usize::try_from(s).ok()) != Some(index)
            || hover.outcome != rfm_ir::oracle::HoverOutcome::Shown
        {
            continue;
        }
        let Some(hovered) = &hover.mark else { continue };
        if misaimed(hovered, sample) {
            fallback.get_or_insert(Tie::Misaimed);
            continue;
        }
        match tie_mark(hovered, marks, known) {
            Some(Tie::Mark { pool, .. })
                if outnumbered(
                    hovered,
                    sample,
                    &pool.iter().filter_map(|&i| app.get(i)).collect::<Vec<_>>(),
                ) =>
            {
                fallback.get_or_insert(Tie::Misaimed);
            }
            Some(Tie::Mark {
                pool,
                mark,
                quiet_layers,
                row,
            }) => {
                let pool = upper_layer(hovered, sample, marks, app, &pool).unwrap_or(pool);
                return Some(Tie::Mark {
                    pool,
                    mark,
                    quiet_layers,
                    row,
                });
            }
            Some(Tie::Covered) => fallback = Some(Tie::Covered),
            Some(tie @ Tie::NoSuchMark(_)) if matches!(fallback, None | Some(Tie::Misaimed)) => {
                fallback = Some(tie);
            }
            _ => {}
        }
    }
    fallback
}

struct QueryMarks<'a> {
    rows: Option<&'a [Vec<Value>]>,
    // Most samples tie without needing the full query result. Build its mark index only on demand.
    marked: Option<(AppMarks, BTreeSet<String>)>,
}

impl QueryMarks<'_> {
    fn unpaired(
        &mut self,
        tie: Option<&Tie<'_>>,
        expected: &ZoneTooltips,
        sample: u32,
        window: Option<RowWindow>,
    ) -> Option<TooltipUnpaired> {
        use TooltipUnpairedReason as Reason;
        let (reason, mark, detail) = match (self.rows, tie?) {
            (None, Tie::Misaimed | Tie::NoSuchMark(_)) => (
                Reason::QueryNotRun,
                None,
                "the worksheet's query did not answer with rows".to_owned(),
            ),
            (_, Tie::Misaimed) => (
                Reason::Misaimed,
                None,
                "Tableau's tooltip contradicts the values its hover recorded".to_owned(),
            ),
            (Some(rows), Tie::NoSuchMark(hovered)) => {
                let (marks, known) = self.marked.get_or_insert_with(|| {
                    let marks = AppMarks {
                        marks: rows
                            .iter()
                            .map(|row| AppMark {
                                values: row.clone(),
                                ..AppMark::default()
                            })
                            .collect(),
                        complete: true,
                    };
                    let known = known_fields(expected, &marks);
                    (marks, known)
                });
                if let Some(Tie::Mark { row, mark, .. }) = tie_mark(hovered, marks, known) {
                    let window = window?;
                    let by = match window.by {
                        RowWindowBy::Rows => "rows",
                        RowWindowBy::Headers => "headers",
                    };
                    (
                        Reason::OutsideWindow,
                        Some(mark),
                        format!(
                            "row {} of {} of the app's rows; the app shows {}–{} of {} (by {by})",
                            row + 1,
                            rows.len(),
                            window.first.saturating_add(1),
                            window.first.saturating_add(window.shown),
                            window.total,
                        ),
                    )
                } else {
                    (
                        Reason::NoSuchMark,
                        None,
                        "the app's query rows do not hold the hovered values".to_owned(),
                    )
                }
            }
            _ => return None,
        };
        Some(TooltipUnpaired {
            sample,
            reason,
            mark,
            detail,
        })
    }
}

/// [`score_tooltips_under`], with the marks the app draws in the zone: a sample whose hovered
/// mark the app draws (the same values) is compared with that mark's tooltip only, and a mark
/// Tableau hovered without a tooltip is compared with the app's mark there, which must show none
/// either. Without marks, or for a sample whose hover recorded no values, samples are tied by
/// text ([`TooltipTies`](rfm_ir::gates::TooltipTies)). When a mark cannot be found or the hover
/// was misaimed and the text does not match, the rows and visible window can explain why the
/// sample is unpaired. `rows` is `None` when the live query did not answer with rows.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the window and rows are independent zone evidence"
)]
pub fn score_tooltips_marked(
    head: &LineHead,
    expected: &ZoneTooltips,
    app: &[AppTooltip],
    marks: Option<&AppMarks>,
    over: &[(String, AppTooltip)],
    window: Option<RowWindow>,
    rows: Option<&[Vec<Value>]>,
    tolerances: &Tolerances,
) -> (Outcome, TooltipLine) {
    let broken = |t: &AppTooltip| AppTooltip {
        lines: break_lines(&t.lines),
        ..t.clone()
    };
    let app: Vec<AppTooltip> = app.iter().map(broken).collect();
    let app = app.as_slice();
    let over: Vec<(String, AppTooltip)> = over
        .iter()
        .map(|(zone, t)| (zone.clone(), broken(t)))
        .collect();
    let over_tooltips: Vec<AppTooltip> = over.iter().map(|(_, t)| t.clone()).collect();
    let sample_lines: Vec<Vec<TextLine>> = expected
        .samples
        .iter()
        .map(|s| break_lines(&s.lines))
        .collect();
    let shapes: BTreeSet<_> = app.iter().map(|t| shape(&t.lines)).collect();
    let mut line = unscored(head, TooltipReason::HoverMissed, String::new());
    line.reason = None;
    line.detail = None;
    line.coverage.hovered = u32::try_from(expected.samples.len()).unwrap_or(u32::MAX);
    line.coverage.points = expected.hovered;
    line.coverage.of = u32::try_from(app.len()).unwrap_or(u32::MAX);
    line.app_shows_none = app.is_empty();
    line.shapes = u32::try_from(shapes.len()).unwrap_or(u32::MAX);
    // Hovers that showed nothing prove that Tableau shows no tooltip only when they landed on
    // marks: the workbook's switch alone is what the app was made from, not what Tableau drew.
    let unproven = expected.samples.is_empty() && expected.tooltips_off() != Some(true);
    if head.tableau_shows == TooltipMode::None && !(unproven && app.is_empty()) {
        if app.is_empty() {
            line.status = TooltipStatus::SwitchedOff;
            if !expected.samples.is_empty() {
                // Tableau shows no tooltip for the worksheet: what the hover saw belongs to
                // another zone over this one (a floating sheet with its own tooltip).
                line.detail = Some(format!(
                    "the workbook hides the tooltips; the {} Tableau's hover showed belong to a \
                     zone over this one",
                    expected.samples.len()
                ));
            }
            return (Outcome::Pass, line);
        }
        let first = plain_app(&app[0]);
        line.status = TooltipStatus::Differing;
        line.detail = Some(format!(
            "the workbook hides the tooltips, the app shows {} (first: {first:?})",
            app.len()
        ));
        line.differences.push(TooltipDifference {
            sample: 0,
            kind: TooltipDifferenceKind::ShownWhereHidden,
            expected: String::new(),
            actual: first.clone(),
            mark: None,
        });
        let outcome = Outcome::Fail(vec![
            Difference::new(
                DifferenceKind::Tooltip,
                format!("zone {}", expected.zone),
                "(no tooltip: the workbook switches them off)",
                first,
            )
            .sides(false, true),
        ]);
        return (outcome, line);
    }
    let known = marks.map(|m| known_fields(expected, m)).unwrap_or_default();
    // Hovers that showed nothing, each on a mark the app draws, are judged mark by mark below:
    // one layer of a worksheet can have an empty tooltip while another layer's marks show one.
    let by_mark = !app.is_empty()
        && marks.is_some_and(|m| {
            let mut hidden = expected
                .hovers
                .iter()
                .filter(|h| h.outcome == rfm_ir::oracle::HoverOutcome::NoTooltip)
                .peekable();
            hidden.peek().is_some()
                && hidden.all(|h| {
                    h.mark
                        .as_ref()
                        .and_then(|hovered| tie_mark(hovered, m, &known))
                        .is_some_and(|tie| matches!(tie, Tie::Mark { .. }))
                })
        });
    if expected.samples.is_empty() && expected.tooltips_off() == Some(true) && !by_mark {
        // Hovers landed on marks and none showed a tooltip: Tableau shows none there, and the
        // app must show none either.
        if app.is_empty() {
            line.status = TooltipStatus::SwitchedOff;
            line.detail = Some(format!(
                "no tooltip on the marks Tableau hovered ({} point(s)), and none in the app",
                expected.hovered
            ));
            return (Outcome::Pass, line);
        }
        let first = plain_app(&app[0]);
        line.status = TooltipStatus::Differing;
        line.detail = Some(format!(
            "Tableau showed no tooltip on the marks it hovered, the app shows {} (first: \
             {first:?})",
            app.len()
        ));
        line.differences.push(TooltipDifference {
            sample: 0,
            kind: TooltipDifferenceKind::ShownWhereHidden,
            expected: String::new(),
            actual: first.clone(),
            mark: None,
        });
        let outcome = Outcome::Fail(vec![
            Difference::new(
                DifferenceKind::Tooltip,
                format!("zone {}", expected.zone),
                format!("(no tooltip on the {} mark(s) hovered)", expected.hovered),
                format!("{} tooltip(s)", app.len()),
            )
            .sides(false, true),
        ]);
        return (outcome, line);
    }
    if expected.samples.is_empty() && !by_mark {
        let message = if expected.hovered == 0 {
            "Tableau's capture hovered no mark".to_owned()
        } else if expected.hovers.is_empty() {
            format!(
                "none of the {} hover(s) in Tableau showed a tooltip, and the capture does not \
                 record whether they landed on marks (capture it again)",
                expected.hovered
            )
        } else if app.is_empty() {
            format!(
                "none of the {} hover(s) in Tableau landed on a mark, and the app shows no \
                 tooltip",
                expected.hovered
            )
        } else {
            format!(
                "none of the {} hover(s) in Tableau landed on a mark, where the app shows {}",
                expected.hovered,
                app.len()
            )
        };
        line.reason = Some(TooltipReason::HoverMissed);
        line.detail = Some(message.clone());
        return (
            Outcome::not_evaluable(NotEvaluableReason::EvidenceInsufficient, message),
            line,
        );
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut covering = BTreeSet::new();
    let mut via_over = 0_u32;
    let window = window.filter(|w| w.shown < w.total && marks.is_some_and(|m| m.complete));
    let mut query = QueryMarks { rows, marked: None };
    let matching = |lines: &[TextLine], pool: &[AppTooltip]| {
        pool.iter()
            .enumerate()
            .filter_map(|(at, tooltip)| {
                let differences = compare_lines(lines, &tooltip.lines, tolerances);
                let text_matches = !differences.iter().any(|d| d.kind == DifferenceKind::Text);
                text_matches.then_some((at, differences))
            })
            .min_by_key(|(_, differences)| differences.len())
    };
    for (index, sample) in expected.samples.iter().enumerate() {
        let lines = &sample_lines[index];
        let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let before = out.len();
        let at = format!("zone {} sample {}", expected.zone, index + 1);
        let tie = marks.and_then(|m| tie_sample(expected, index, lines, m, app, &known));
        let tied = match &tie {
            Some(Tie::Mark { pool, .. }) => {
                line.ties.mark += 1;
                let pool: Vec<AppTooltip> =
                    pool.iter().filter_map(|&i| app.get(i).cloned()).collect();
                Some(pool)
            }
            Some(Tie::NoSuchMark(_)) => {
                line.ties.no_such_mark += 1;
                None
            }
            Some(Tie::Covered) => {
                line.ties.covered += 1;
                None
            }
            Some(Tie::Misaimed) => {
                line.ties.misaimed += 1;
                None
            }
            None => {
                line.ties.text += 1;
                None
            }
        };
        let best = if let Some(pool) = &tied {
            matching(lines, pool).map(|(i, differences)| {
                seen.insert(shape(&pool[i].lines));
                (pool[i].clone(), differences)
            })
        } else {
            match matching(lines, app) {
                Some((i, differences)) => {
                    seen.insert(shape(&app[i].lines));
                    Some((app[i].clone(), differences))
                }
                None => matching(lines, &over_tooltips).map(|(i, differences)| {
                    covering.insert(over[i].0.clone());
                    via_over += 1;
                    (over[i].1.clone(), differences)
                }),
            }
        };
        if best.is_none()
            && let Some(sample) = query.unpaired(tie.as_ref(), expected, number, window)
        {
            line.unpaired += 1;
            line.unpaired_by.record(sample.reason);
            line.unpaired_samples.push(sample);
            continue;
        }
        line.compared += 1;
        let mark = match tie {
            Some(Tie::Mark { mark, .. }) => Some(mark),
            _ => None,
        };
        let expected_text = plain_lines(lines);
        let Some((tooltip, differences)) = best else {
            let pool = match &tied {
                Some(pool) => pool.as_slice(),
                None if app.is_empty() => over_tooltips.as_slice(),
                None => app,
            };
            let (kind, closest) = classify(lines, pool);
            let actual = match (&tied, pool.is_empty()) {
                (Some(_), true) => "(the app's mark with these values shows no tooltip)".to_owned(),
                (Some(_), false) => {
                    format!("{closest}\n(the app's tooltip at the mark with these values)")
                }
                (None, true) => "(the app shows no tooltip)".to_owned(),
                (None, false) => format!(
                    "{closest}\n(the nearest of the app's {} tooltips; none has this text)",
                    pool.len()
                ),
            };
            line.differences.push(TooltipDifference {
                sample: number,
                kind,
                expected: expected_text.clone(),
                actual: closest,
                mark: mark.clone(),
            });
            let app_shows = !pool.is_empty();
            out.push(
                Difference::new(DifferenceKind::Tooltip, at, expected_text, actual)
                    .sides(true, app_shows),
            );
            continue;
        };
        let styled = !differences.is_empty();
        for mut difference in differences {
            difference.at = format!("{at}, {}", difference.at);
            out.push(difference);
        }
        let actions = |actions: &[String]| -> Vec<String> {
            actions
                .iter()
                .map(|action| normalize_space(action))
                .collect()
        };
        let (want, got) = (actions(&sample.actions), actions(&tooltip.actions));
        if want != got {
            out.push(Difference::new(
                DifferenceKind::TooltipActions,
                at,
                want.join(" | "),
                got.join(" | "),
            ));
        }
        if out.len() == before {
            line.agreeing += 1;
        } else {
            line.differences.push(TooltipDifference {
                sample: number,
                kind: if styled {
                    TooltipDifferenceKind::Style
                } else {
                    TooltipDifferenceKind::Actions
                },
                expected: expected_text,
                actual: plain_app(&tooltip),
                mark,
            });
        }
    }
    // Marks Tableau hovered that showed no tooltip: the app's mark with the same values must
    // show none either (one of them, when marks of several layers have those values: Tableau's
    // hover may have been on the quiet one). Unless the app's tooltip there writes the very labels
    // Tableau wrote on another mark of the same layer: a label is the template's own text, so
    // Tableau's tooltip cannot be blank on that mark, and its hover missed it.
    let labels = |lines: &[String]| -> BTreeSet<String> {
        lines
            .iter()
            .filter_map(|l| label(l).0.map(str::to_owned))
            .collect()
    };
    let shown_labels: Vec<(u32, BTreeSet<String>)> = expected
        .hovers
        .iter()
        .filter_map(|h| {
            let layer = h.mark.as_ref()?.layer?;
            let lines = sample_lines.get(usize::try_from(h.sample?).ok()?)?;
            let set = labels(&text_lines(lines));
            (!set.is_empty()).then_some((layer, set))
        })
        .collect();
    let mut missed = 0_u32;
    if let Some(marks) = marks {
        for hover in &expected.hovers {
            if hover.outcome != rfm_ir::oracle::HoverOutcome::NoTooltip {
                continue;
            }
            let Some(Tie::Mark {
                pool,
                mark,
                quiet_layers,
                ..
            }) = hover
                .mark
                .as_ref()
                .and_then(|hovered| tie_mark(hovered, marks, &known))
            else {
                continue;
            };
            let shown = pool
                .first()
                .and_then(|&i| app.get(i))
                .filter(|_| quiet_layers.is_empty());
            let layer = hover.mark.as_ref().and_then(|m| m.layer);
            if let (Some(t), Some(layer)) = (shown, layer) {
                let written = labels(&text_lines(&t.lines));
                if shown_labels
                    .iter()
                    .any(|(l, s)| *l == layer && *s == written)
                {
                    missed += 1;
                    continue;
                }
            }
            if shown.is_none()
                && head.tableau_shows != TooltipMode::None
                && head.silent_layers.is_disjoint(&quiet_layers)
            {
                missed += 1;
                continue;
            }
            line.compared += 1;
            line.ties.mark += 1;
            let Some(shown) = shown else {
                line.agreeing += 1;
                continue;
            };
            let actual = plain_app(shown);
            line.differences.push(TooltipDifference {
                sample: 0,
                kind: TooltipDifferenceKind::ShownWhereHidden,
                expected: String::new(),
                actual: actual.clone(),
                mark: Some(mark.clone()),
            });
            out.push(
                Difference::new(
                    DifferenceKind::Tooltip,
                    format!(
                        "zone {}, the mark {}",
                        expected.zone,
                        mark.replace('\n', ", ")
                    ),
                    "(no tooltip: Tableau shows none on this mark)",
                    actual,
                )
                .sides(false, true),
            );
        }
    }
    line.differing = line.compared - line.agreeing;
    line.shapes_seen = u32::try_from(seen.len()).unwrap_or(u32::MAX);
    let shows_none = app.is_empty() && over.is_empty();
    line.app_shows_none = shows_none;
    let missed_note = || {
        format!(
            "{missed} hover(s) showed no tooltip on marks expected to show one: taken as missed, \
             not compared"
        )
    };
    if line.compared == 0 && (line.unpaired > 0 || missed > 0) {
        let (reason, note) = if line.unpaired > 0 {
            let note = format!(
                "none of the {} shown samples could be paired with the app by mark or text",
                line.unpaired
            );
            let note = if missed > 0 {
                format!("{note}; {}", missed_note())
            } else {
                note
            };
            (TooltipReason::Unpaired, note)
        } else {
            (TooltipReason::HoverMissed, missed_note())
        };
        line.reason = Some(reason);
        line.detail = Some(note.clone());
        return (
            Outcome::not_evaluable(NotEvaluableReason::EvidenceInsufficient, note),
            line,
        );
    }
    line.status = if line.differing == 0 {
        TooltipStatus::Agreeing
    } else if shows_none {
        TooltipStatus::AppShowsNone
    } else {
        TooltipStatus::Differing
    };
    line.detail = if shows_none {
        Some(format!(
            "the app shows no tooltip on any mark, where Tableau showed {} on the marks it hovered",
            line.compared
        ))
    } else if let Some(d) = line.differences.first() {
        Some(format!(
            "{}: Tableau {:?}, the app {:?}",
            kind_name(d.kind),
            d.expected,
            d.actual
        ))
    } else if via_over > 0 {
        Some(format!(
            "{via_over} of the {} tooltip(s) Tableau's hover showed here are those of {}, drawn \
             over this zone, and the app shows them there",
            line.compared,
            covering.into_iter().collect::<Vec<_>>().join(", ")
        ))
    } else {
        None
    };
    if missed > 0 {
        let note = missed_note();
        line.detail = Some(match line.detail.take() {
            Some(detail) => format!("{detail}; {note}"),
            None => note,
        });
    }
    (Outcome::from_differences(out), line)
}

fn kind_name(kind: TooltipDifferenceKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// A tooltip's text lines, whitespace-normalised (the cells of a default tooltip's line apart
/// by a space), spacer lines dropped.
fn text_lines(lines: &[TextLine]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let mut text = String::new();
            let mut cell = None;
            for run in &line.runs {
                if run.cell.is_some() && cell.is_some() && run.cell != cell {
                    text.push(' ');
                }
                cell = run.cell.or(cell);
                text.push_str(&run.text);
            }
            normalize_space(&text.replace('\t', " "))
        })
        .filter(|text| !text.is_empty())
        .collect()
}

fn plain_app(tooltip: &AppTooltip) -> String {
    text_lines(&tooltip.lines).join("\n")
}

/// A `Label: value` line's label and value; a line of other text has no label.
fn label(line: &str) -> (Option<&str>, &str) {
    match line.find(": ") {
        Some(at) if at > 0 && at <= 80 => (Some(&line[..at]), &line[at + 2..]),
        _ => (None, line),
    }
}

/// A number as written (`$1,204.5`, `71%`, `$0.7M`), with the size of its last digit; `None`
/// for other text.
fn number(text: &str) -> Option<(f64, f64)> {
    let mut s: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, ',' | '$' | '%' | '€' | '£' | ' ' | '(' | ')'))
        .collect();
    let scale = match s.chars().last() {
        Some('K') => 1e3,
        Some('M') => 1e6,
        Some('B') => 1e9,
        _ => 1.0,
    };
    if scale > 1.0 {
        s.pop();
    }
    let value: f64 = s.parse().ok()?;
    let decimals = s.find('.').map_or(0, |at| s.len() - at - 1);
    let step = 10f64.powi(-i32::try_from(decimals).ok()?) * scale;
    Some((value * scale, step))
}

/// What differs between a Tableau tooltip no app tooltip matches in text and the app's
/// closest tooltip (the most lines in common), with that tooltip's text.
fn classify(sample: &[TextLine], app: &[AppTooltip]) -> (TooltipDifferenceKind, String) {
    let want = text_lines(sample);
    let closest = app.iter().max_by_key(|tooltip| {
        let got = text_lines(&tooltip.lines);
        let common = want.iter().filter(|line| got.contains(line)).count();
        let apart = want.len().abs_diff(got.len());
        (common * 10).saturating_sub(apart)
    });
    let Some(closest) = closest else {
        return (TooltipDifferenceKind::HiddenWhereShown, String::new());
    };
    let got = text_lines(&closest.lines);
    // Lines without a label are an edited template's text: they must be the same, and the
    // labelled lines are then compared as fields.
    let (want_text, want_fields): (Vec<&String>, Vec<&String>) =
        want.iter().partition(|line| label(line).0.is_none());
    let (got_text, got_fields): (Vec<&String>, Vec<&String>) =
        got.iter().partition(|line| label(line).0.is_none());
    let labels = |lines: &[&String]| -> Vec<String> {
        lines
            .iter()
            .filter_map(|line| label(line).0.map(str::to_owned))
            .collect()
    };
    let (want_labels, got_labels) = (labels(&want_fields), labels(&got_fields));
    let kind = if want_text != got_text {
        TooltipDifferenceKind::Text
    } else {
        let set = |labels: &[String]| -> BTreeSet<String> { labels.iter().cloned().collect() };
        if set(&want_labels) != set(&got_labels) || want_labels.len() != got_labels.len() {
            TooltipDifferenceKind::FieldName
        } else if want_labels != got_labels {
            TooltipDifferenceKind::Order
        } else {
            let formats_only = want_fields.iter().zip(&got_fields).all(|(w, g)| {
                let (wv, gv) = (label(w).1, label(g).1);
                wv == gv
                    || match (number(wv), number(gv)) {
                        (Some((a, sa)), Some((b, sb))) => (a - b).abs() <= sa.max(sb) / 2.0,
                        _ => false,
                    }
            });
            if formats_only {
                TooltipDifferenceKind::Format
            } else {
                TooltipDifferenceKind::Value
            }
        }
    };
    (kind, got.join("\n"))
}
#[cfg(test)]
mod tests {
    use rfm_ir::gates::TooltipTotals;
    use rfm_ir::oracle::{Point, TextRun, TooltipSample};
    use serde_json::json;

    use super::*;

    fn run(text: &str, weight: u16, cell: Option<u32>) -> TextRun {
        TextRun {
            text: text.to_owned(),
            font_family: "Sans".to_owned(),
            font_size_px: 12.0,
            font_weight: weight,
            italic: false,
            underline: false,
            color: "#333333".to_owned(),
            cell,
        }
    }

    /// A default-style tooltip line: a label cell and a bold value cell.
    fn row(label: &str, value: &str) -> TextLine {
        TextLine {
            align: Some("left".to_owned()),
            runs: vec![run(label, 400, Some(0)), run(value, 700, Some(1))],
            rows: None,
        }
    }

    fn spacer() -> TextLine {
        TextLine {
            align: None,
            runs: vec![run(" ", 400, None)],
            rows: None,
        }
    }

    fn zone(samples: Vec<TooltipSample>) -> ZoneTooltips {
        ZoneTooltips {
            zone: 12,
            worksheet: Some("Sheet A".to_owned()),
            hovered: 3,
            shown: u32::try_from(samples.len()).unwrap(),
            samples,
            total_cells: Vec::new(),
            plan: None,
            hovers: Vec::new(),
            map: None,
        }
    }

    fn sample(lines: Vec<TextLine>, actions: &[&str]) -> TooltipSample {
        TooltipSample {
            point: Point { x: 10.0, y: 20.0 },
            lines,
            actions: actions.iter().map(|action| (*action).to_owned()).collect(),
            embedded_viz: false,
            command_buttons: None,
            rect: None,
            viz: None,
        }
    }

    fn app(category: &str, amount: &str, weight: u16) -> AppTooltip {
        AppTooltip {
            lines: vec![
                TextLine {
                    align: Some("left".to_owned()),
                    runs: vec![run("Category: ", 400, None), run(category, weight, None)],
                    rows: None,
                },
                TextLine {
                    align: Some("left".to_owned()),
                    runs: vec![run("Amount: ", 400, None), run(amount, weight, None)],
                    rows: None,
                },
            ],
            actions: vec!["Keep Only".to_owned(), "Exclude".to_owned()],
        }
    }

    fn tableau() -> ZoneTooltips {
        zone(vec![
            sample(
                vec![
                    row("Category:", "Widgets"),
                    spacer(),
                    row("Amount:", "1,204"),
                ],
                &["Keep Only", "Exclude"],
            ),
            sample(
                vec![row("Category:", "Gadgets"), row("Amount:", "877")],
                &["Keep Only", "Exclude"],
            ),
        ])
    }

    #[test]
    fn samples_match_app_tooltips_by_text() {
        let tooltips = [
            app("Gizmos", "15", 700),
            app("Gadgets", "877", 700),
            app("Widgets", "1,204", 700),
        ];
        assert!(compare_tooltips(&tableau(), &tooltips, &Tolerances::default()).is_pass());
    }

    #[test]
    fn missing_text_styles_and_actions_are_reported() {
        let mut gadgets = app("Gadgets", "877", 400);
        gadgets.actions.pop();
        let tooltips = [app("Widgets", "1204", 700), gadgets];
        let outcome = compare_tooltips(&tableau(), &tooltips, &Tolerances::default());
        let kinds: Vec<_> = outcome.differences().iter().map(|d| d.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DifferenceKind::Tooltip,
                DifferenceKind::FontWeight,
                DifferenceKind::FontWeight,
                DifferenceKind::TooltipActions,
            ]
        );
        assert_eq!(
            outcome.differences()[0].expected,
            "Category:\tWidgets\n \nAmount:\t1,204"
        );
        assert!(
            outcome.differences()[1]
                .at
                .starts_with("zone 12 sample 2, line 1")
        );
    }

    fn head(shows: TooltipMode) -> LineHead {
        LineHead {
            dashboard: "Board".to_owned(),
            zone: "z1".to_owned(),
            zone_id: Some(12),
            worksheet: "Sheet A".to_owned(),
            tableau_shows: shows,
            silent_layers: BTreeSet::new(),
        }
    }

    fn score(tooltips: &[AppTooltip]) -> (Outcome, TooltipLine) {
        score_tooltips(
            &head(TooltipMode::Responsive),
            &tableau(),
            tooltips,
            &Tolerances::default(),
        )
    }

    /// The tooltip gate's teeth: a field dropped, a value in another format, a label changed,
    /// a value changed, the fields reordered and a style changed each make the sample disagree
    /// and the zone differ, with the kind of difference named.
    #[test]
    fn the_line_counts_tooltips_that_agree_exactly() {
        let right = [app("Gadgets", "877", 700), app("Widgets", "1,204", 700)];
        let (outcome, line) = score(&right);
        assert!(outcome.is_pass());
        assert_eq!(
            (line.status, line.compared, line.agreeing, line.differing),
            (TooltipStatus::Agreeing, 2, 2, 0)
        );
        assert_eq!(
            (
                line.coverage.hovered,
                line.coverage.points,
                line.coverage.of,
                line.shapes,
                line.shapes_seen
            ),
            (2, 3, 2, 1, 1)
        );
        assert!(line.reason.is_none() && line.differences.is_empty());

        let mut dropped = app("Widgets", "1,204", 700);
        dropped.lines.pop();
        let mut label = app("Widgets", "1,204", 700);
        label.lines[1].runs[0].text = "Total: ".to_owned();
        let mut order = app("Widgets", "1,204", 700);
        order.lines.reverse();
        let cases = [
            (dropped, TooltipDifferenceKind::FieldName),
            (app("Widgets", "1204", 700), TooltipDifferenceKind::Format),
            (app("Widgets", "1.2K", 700), TooltipDifferenceKind::Format),
            (app("Widgets", "1,240", 700), TooltipDifferenceKind::Value),
            (label, TooltipDifferenceKind::FieldName),
            (order, TooltipDifferenceKind::Order),
            (app("Widgets", "1,204", 400), TooltipDifferenceKind::Style),
        ];
        for (wrong, kind) in cases {
            let (outcome, line) = score(&[app("Gadgets", "877", 700), wrong]);
            assert!(!outcome.is_pass());
            assert_eq!(
                (line.status, line.compared, line.agreeing, line.differing),
                (TooltipStatus::Differing, 2, 1, 1)
            );
            assert_eq!(line.differences.len(), 1);
            assert_eq!(
                (line.differences[0].sample, line.differences[0].kind),
                (1, kind)
            );
            assert!(line.detail.is_some());
        }
        // The app showing no tooltip at all is its own outcome, a failure, not "differs".
        let (outcome, line) = score(&[]);
        assert!(!outcome.is_pass());
        assert_eq!(
            (line.status, line.app_shows_none, line.agreeing),
            (TooltipStatus::AppShowsNone, true, 0)
        );
        assert_eq!(
            line.differences[0].kind,
            TooltipDifferenceKind::HiddenWhereShown
        );
        let mut totals = rfm_ir::gates::TooltipTotals::default();
        totals.add(&line);
        assert_eq!((totals.app_shows_none, totals.differing), (1, 0));
    }

    #[test]
    fn nothing_compared_is_never_agreement() {
        let mut none = zone(Vec::new());
        let responsive = head(TooltipMode::Responsive);
        // Tableau showed nothing on the marks it hovered where the workbook shows tooltips:
        // the hover missed, whatever the app shows, and nothing is judged.
        for tooltips in [vec![app("Gadgets", "877", 700)], Vec::new()] {
            let (outcome, line) =
                score_tooltips(&responsive, &none, &tooltips, &Tolerances::default());
            assert!(matches!(outcome, Outcome::NotEvaluable(_)));
            assert_eq!(
                (line.status, line.reason, line.compared),
                (
                    TooltipStatus::NotEvaluated,
                    Some(TooltipReason::HoverMissed),
                    0
                )
            );
        }
        none.hovered = 0;
        assert!(matches!(
            score_tooltips(&responsive, &none, &[], &Tolerances::default()).0,
            Outcome::NotEvaluable(_)
        ));
    }

    /// Switched off passes only when the app shows none either, and Tableau's hovers landed on
    /// marks and showed none.
    #[test]
    fn switched_off_needs_the_app_to_show_none() {
        let off = head(TooltipMode::None);
        let mut landed = zone(Vec::new());
        landed.hovers = vec![hover(
            None,
            rfm_ir::oracle::HoverOutcome::NoTooltip,
            Vec::new(),
        )];
        let (outcome, line) = score_tooltips(&off, &landed, &[], &Tolerances::default());
        assert!(outcome.is_pass());
        assert_eq!(
            (line.status, line.app_shows_none),
            (TooltipStatus::SwitchedOff, true)
        );
        let (outcome, line) = score_tooltips(&off, &zone(Vec::new()), &[], &Tolerances::default());
        assert!(matches!(outcome, Outcome::NotEvaluable(_)), "{outcome:?}");
        assert_eq!(line.reason, Some(TooltipReason::HoverMissed));
        let (outcome, line) = score_tooltips(
            &off,
            &zone(Vec::new()),
            &[app("Gadgets", "877", 700)],
            &Tolerances::default(),
        );
        assert!(!outcome.is_pass());
        assert_eq!(line.status, TooltipStatus::Differing);
        assert_eq!(
            line.differences[0].kind,
            TooltipDifferenceKind::ShownWhereHidden
        );
        // A tooltip Tableau's hover saw over a worksheet whose tooltips are off is another
        // zone's, floating over it: the worksheet's own tooltips are still switched off.
        let (outcome, line) = score_tooltips(&off, &tableau(), &[], &Tolerances::default());
        assert!(outcome.is_pass());
        assert_eq!(
            (line.status, line.compared),
            (TooltipStatus::SwitchedOff, 0)
        );
    }

    /// Tableau's hover reads the tooltip of a zone floating over this one where one is: the
    /// app's tooltips of that zone count, and the zone shows a tooltip there.
    #[test]
    fn a_tooltip_of_a_zone_drawn_over_this_one_is_what_shows_here() {
        let responsive = head(TooltipMode::Responsive);
        let over = |tooltips: Vec<AppTooltip>| -> Vec<(String, AppTooltip)> {
            tooltips.into_iter().map(|t| ("z2".to_owned(), t)).collect()
        };
        let both = over(vec![
            app("Gadgets", "877", 700),
            app("Widgets", "1,204", 700),
        ]);
        let (outcome, line) =
            score_tooltips_under(&responsive, &tableau(), &[], &both, &Tolerances::default());
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!(
            (line.status, line.app_shows_none, line.agreeing),
            (TooltipStatus::Agreeing, false, 2)
        );
        assert!(line.detail.as_deref().is_some_and(|d| d.contains("z2")));
        // Another text over the zone: the app shows a tooltip there, and it differs.
        let other = over(vec![
            app("Gadgets", "877", 700),
            app("Widgets", "1,240", 700),
        ]);
        let (outcome, line) =
            score_tooltips_under(&responsive, &tableau(), &[], &other, &Tolerances::default());
        assert!(!outcome.is_pass());
        assert_eq!(
            (line.status, line.app_shows_none, line.agreeing),
            (TooltipStatus::Differing, false, 1)
        );
        assert_eq!(line.differences[0].kind, TooltipDifferenceKind::Value);
    }

    /// Tableau's page may write two lines as one block with a break; the app writes two lines.
    #[test]
    fn a_break_inside_a_line_is_a_line() {
        let block = TextLine {
            align: Some("left".to_owned()),
            runs: vec![run("First line\nsecond line", 400, None)],
            rows: Some(2),
        };
        let line = |text: &str| TextLine {
            align: Some("left".to_owned()),
            runs: vec![run(text, 400, None)],
            rows: None,
        };
        let shown = zone(vec![sample(vec![block], &[])]);
        let tooltip = AppTooltip {
            lines: vec![line("First line"), line("second line")],
            actions: Vec::new(),
        };
        let (outcome, scored) = score_tooltips(
            &head(TooltipMode::Responsive),
            &shown,
            &[tooltip],
            &Tolerances::default(),
        );
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!(scored.status, TooltipStatus::Agreeing);
    }
    fn text_value(field: &str, text: &str) -> rfm_ir::oracle::MarkValue {
        rfm_ir::oracle::MarkValue {
            field: field.to_owned(),
            value: rfm_ir::oracle::DataValue::new(
                rfm_ir::oracle::NativeValue::String(text.to_owned()),
                text,
            ),
        }
    }

    fn number_value(field: &str, n: i64, formatted: &str) -> rfm_ir::oracle::MarkValue {
        rfm_ir::oracle::MarkValue {
            field: field.to_owned(),
            value: rfm_ir::oracle::DataValue::new(
                rfm_ir::oracle::NativeValue::Number(n.into()),
                formatted,
            ),
        }
    }

    fn hover(
        sample: Option<u32>,
        outcome: rfm_ir::oracle::HoverOutcome,
        values: Vec<rfm_ir::oracle::MarkValue>,
    ) -> rfm_ir::oracle::TooltipHover {
        rfm_ir::oracle::TooltipHover {
            point: Point { x: 10.0, y: 20.0 },
            reason: rfm_ir::oracle::HoverReason::Spread,
            mark: Some(rfm_ir::oracle::HoveredMark {
                tuple: 1,
                pane: [0, 0],
                layer: Some(0),
                values,
            }),
            outcome,
            cursor: None,
            covered_by: None,
            sample,
            in_hole: false,
        }
    }

    /// Tableau's two samples, each with the hover that showed it (the hovered mark's values).
    fn hovered() -> ZoneTooltips {
        use rfm_ir::oracle::HoverOutcome::Shown;
        let mut zone = tableau();
        zone.hovers = vec![
            hover(
                Some(0),
                Shown,
                vec![
                    text_value("Category", "Widgets"),
                    number_value("SUM(Amount)", 1204, "1,204"),
                ],
            ),
            hover(
                Some(1),
                Shown,
                vec![
                    text_value("Category", "Gadgets"),
                    number_value("SUM(Amount)", 877, "877"),
                ],
            ),
        ];
        zone
    }

    fn mark(category: &str, amount: i64, tooltip: Option<usize>) -> AppMark {
        AppMark {
            layer: 0,
            values: vec![
                serde_json::json!(category),
                serde_json::json!(amount),
                serde_json::json!("not a hovered field"),
            ],
            tooltip,
            reach: Some(true),
            ..AppMark::default()
        }
    }

    fn marks(marks: Vec<AppMark>) -> AppMarks {
        AppMarks {
            marks,
            complete: true,
        }
    }

    fn scored_marked(zone: &ZoneTooltips, marks: &AppMarks) -> (Outcome, TooltipLine) {
        scored_on_layers(zone, marks, BTreeSet::new())
    }

    fn scored_on_layers(
        zone: &ZoneTooltips,
        marks: &AppMarks,
        silent_layers: BTreeSet<u32>,
    ) -> (Outcome, TooltipLine) {
        let tooltips = [app("Widgets", "1,204", 700), app("Gadgets", "877", 700)];
        score_tooltips_marked(
            &LineHead {
                silent_layers,
                ..head(TooltipMode::Responsive)
            },
            zone,
            &tooltips,
            Some(marks),
            &[],
            None,
            Some(&[]),
            &Tolerances::default(),
        )
    }

    const WINDOW: RowWindow = RowWindow {
        by: RowWindowBy::Rows,
        first: 0,
        shown: 1,
        total: 2,
    };

    fn query_rows() -> [Vec<Value>; 2] {
        [
            vec![json!("Gadgets"), json!(877)],
            vec![json!("Widgets"), json!(1204)],
        ]
    }

    fn drawn_gadgets() -> AppMarks {
        marks(vec![mark("Gadgets", 877, Some(0))])
    }

    fn windowed_score(
        zone: &ZoneTooltips,
        drawn: &AppMarks,
        window: Option<RowWindow>,
        rows: Option<&[Vec<Value>]>,
    ) -> (Outcome, TooltipLine) {
        score_tooltips_marked(
            &head(TooltipMode::Responsive),
            zone,
            &[app("Gadgets", "877", 700)],
            Some(drawn),
            &[],
            window,
            rows,
            &Tolerances::default(),
        )
    }

    #[test]
    fn unpaired_row_outside_the_window_is_not_compared() {
        let (outcome, line) = windowed_score(
            &hovered(),
            &drawn_gadgets(),
            Some(WINDOW),
            Some(&query_rows()),
        );
        assert_eq!((line.compared, line.agreeing, line.differing), (1, 1, 0));
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.ties.mark, line.ties.no_such_mark), (1, 1));
        let got = serde_json::to_value(line).unwrap();
        assert_eq!(got["unpaired"], 1);
        assert_eq!(got["unpairedBy"]["outsideWindow"], 1);
        assert_eq!(got["unpairedSamples"][0]["sample"], 1);
    }

    #[test]
    fn unpaired_row_the_query_does_not_hold_has_no_such_mark() {
        let (outcome, line) = windowed_score(
            &hovered(),
            &drawn_gadgets(),
            Some(WINDOW),
            Some(&query_rows()[..1]),
        );
        assert!(outcome.is_pass(), "{outcome:?}");
        let got = serde_json::to_value(line).unwrap();
        assert_eq!(got["unpaired"], 1);
        assert_eq!(got["unpairedBy"]["noSuchMark"], 1);
        assert_eq!(got["unpairedSamples"][0]["reason"], "noSuchMark");
    }

    #[test]
    fn unpaired_misaimed_sample_is_not_a_difference() {
        let mut zone = hovered();
        zone.hovers[0].mark = zone.hovers[1].mark.clone();
        let (outcome, line) =
            windowed_score(&zone, &drawn_gadgets(), Some(WINDOW), Some(&query_rows()));
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!(line.ties.misaimed, 1);
        let got = serde_json::to_value(line).unwrap();
        assert_eq!(got["unpaired"], 1);
        assert_eq!(got["unpairedBy"]["misaimed"], 1);
    }

    #[test]
    fn unpaired_query_not_run_takes_precedence() {
        let (outcome, line) = windowed_score(&hovered(), &drawn_gadgets(), Some(WINDOW), None);
        assert!(outcome.is_pass(), "{outcome:?}");
        let got = serde_json::to_value(line).unwrap();
        assert_eq!(got["unpaired"], 1);
        assert_eq!(got["unpairedBy"]["queryNotRun"], 1);
        assert_eq!(got["unpairedSamples"][0]["reason"], "queryNotRun");
    }

    #[test]
    fn unpaired_only_line_is_not_evaluable() {
        let mut zone = hovered();
        zone.samples[1] = sample(vec![row("Category:", "Other")], &[]);
        let (outcome, line) =
            windowed_score(&zone, &drawn_gadgets(), Some(WINDOW), Some(&query_rows()));
        assert!(matches!(outcome, Outcome::NotEvaluable(_)), "{outcome:?}");
        assert_eq!(line.status, TooltipStatus::NotEvaluated);
        assert_eq!((line.compared, line.agreeing, line.differing), (0, 0, 0));
        let got = serde_json::to_value(line).unwrap();
        assert_eq!(got["unpaired"], 2);
        assert_eq!(got["reason"], "unpaired");
    }

    #[test]
    fn unpaired_guard_row_held_without_a_window_still_differs() {
        let (outcome, line) =
            windowed_score(&hovered(), &drawn_gadgets(), None, Some(&query_rows()));
        assert!(matches!(outcome, Outcome::Fail(_)), "{outcome:?}");
        assert_eq!((line.compared, line.differing), (2, 1));
        assert_eq!(line.ties.no_such_mark, 1);
        assert!(
            serde_json::to_value(line)
                .unwrap()
                .get("unpaired")
                .is_none()
        );
    }

    #[test]
    fn unpaired_guard_covered_mark_without_matching_text_still_differs() {
        let mut drawn = drawn_gadgets();
        drawn.marks.push(AppMark {
            reach: Some(false),
            ..mark("Widgets", 1204, Some(0))
        });
        let (outcome, line) = windowed_score(&hovered(), &drawn, Some(WINDOW), Some(&query_rows()));
        assert!(matches!(outcome, Outcome::Fail(_)), "{outcome:?}");
        assert_eq!((line.compared, line.differing), (2, 1));
        assert_eq!(line.ties.covered, 1);
        assert!(
            serde_json::to_value(line)
                .unwrap()
                .get("unpaired")
                .is_none()
        );
    }

    #[test]
    fn unpaired_totals_sum_each_reason_across_lines() {
        let line = |unpaired: u32, reasons: Value| {
            let mut l = serde_json::to_value(unscored(
                &head(TooltipMode::Responsive),
                TooltipReason::HoverMissed,
                "",
            ))
            .unwrap();
            l["unpaired"] = json!(unpaired);
            l["unpairedBy"] = reasons;
            serde_json::from_value(l).unwrap()
        };
        let mut totals = TooltipTotals::default();
        totals.add(&line(3, json!({"queryNotRun": 1, "outsideWindow": 2})));
        totals.add(&line(
            4,
            json!({"misaimed": 1, "outsideWindow": 1, "noSuchMark": 2}),
        ));
        let got = serde_json::to_value(totals).unwrap();
        assert_eq!(got["marksUnpaired"], 7);
        assert_eq!(
            got["unpairedBy"],
            json!({"queryNotRun": 1, "misaimed": 1, "outsideWindow": 3, "noSuchMark": 2})
        );
    }

    #[test]
    fn a_sample_is_compared_with_the_tooltip_of_the_mark_hovered() {
        let right = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Gadgets", 877, Some(1)),
        ]);
        let (outcome, line) = scored_marked(&hovered(), &right);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!(line.ties.mark, 2);
        assert_eq!(line.ties.text, 0);

        // The Widgets mark shows the Gadgets tooltip: the text exists in the zone, but not on
        // the mark Tableau hovered.
        let swapped = marks(vec![
            mark("Widgets", 1204, Some(1)),
            mark("Gadgets", 877, Some(0)),
        ]);
        let (outcome, line) = scored_marked(&hovered(), &swapped);
        assert!(!outcome.is_pass());
        assert_eq!(line.differing, 2);
        assert_eq!(line.status, TooltipStatus::Differing);
        let first = &line.differences[0];
        assert_eq!(first.sample, 1);
        assert_eq!(
            first.mark.as_deref(),
            Some("Category = Widgets\nSUM(Amount) = 1,204")
        );
        assert!(first.actual.contains("Gadgets"), "{first:?}");
    }

    #[test]
    fn a_mark_the_app_does_not_draw_falls_back_to_text() {
        let mut zone = hovered();
        // Widgets with a number of a field Tableau's tooltip does not write, held by another mark
        // of the app: no mark ties.
        zone.hovers[0] = hover(
            Some(0),
            rfm_ir::oracle::HoverOutcome::Shown,
            vec![
                text_value("Category", "Widgets"),
                number_value("SUM(Units)", 877, "877"),
                text_value("Highlight Off", "x"),
            ],
        );
        let drawn = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Gadgets", 877, Some(1)),
        ]);
        let (outcome, line) = scored_marked(&zone, &drawn);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.ties.mark, line.ties.no_such_mark), (1, 1));
    }

    #[test]
    fn a_covered_mark_falls_back_to_text() {
        let mut covered = mark("Widgets", 1204, Some(1));
        covered.reach = Some(false);
        let drawn = marks(vec![covered, mark("Gadgets", 877, Some(1))]);
        let (outcome, line) = scored_marked(&hovered(), &drawn);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.ties.mark, line.ties.covered), (1, 1));
    }

    #[test]
    fn a_hover_whose_aim_tableaus_tooltip_contradicts_is_tied_by_text() {
        use rfm_ir::oracle::HoverOutcome::Shown;
        let drawn = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Gadgets", 877, Some(1)),
        ]);
        // The hover of Widgets' sample aimed at the Gadgets mark: Tableau's own tooltip says
        // Widgets, so the aim is not the mark shown, and tying it would compare Widgets' sample
        // with the Gadgets mark's tooltip.
        let mut zone = hovered();
        zone.hovers[0].mark = hovered().hovers[1].mark.clone();
        let (outcome, line) = scored_marked(&zone, &drawn);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.ties.mark, line.ties.misaimed), (1, 1));

        // A second hover of the same sample that aimed right is the one tied.
        zone.hovers.push(hover(
            Some(0),
            Shown,
            vec![
                text_value("Category", "Widgets"),
                number_value("SUM(Amount)", 1204, "1,204"),
            ],
        ));
        let (_, line) = scored_marked(&zone, &drawn);
        assert_eq!((line.ties.mark, line.ties.misaimed), (2, 0));

        // A number written to fewer digits, or as a percent, does not contradict the aim.
        let mut rounded = hovered();
        rounded.hovers[0] = hover(
            Some(0),
            Shown,
            vec![
                text_value("Category", "Widgets"),
                number_value("SUM(Amount)", 1204, "1204.4"),
            ],
        );
        let (_, line) = scored_marked(&rounded, &drawn);
        assert_eq!((line.ties.mark, line.ties.misaimed), (2, 0));

        // Nor does the same text with its spaces run together differently.
        let spaced = hover(Some(0), Shown, vec![text_value("Title", "Stock  Control")]);
        let lines = vec![row("Title:", "Stock Control")];
        assert!(!misaimed(spaced.mark.as_ref().unwrap(), &lines));
        let lines = vec![row("Title:", "Stock Counts")];
        assert!(misaimed(spaced.mark.as_ref().unwrap(), &lines));
    }

    #[test]
    fn a_hover_on_a_lower_layer_shows_the_tooltip_of_the_mark_over_it() {
        use rfm_ir::oracle::HoverOutcome::Shown;
        // Two layers: areas by region and category, and over them a symbol per category. Tableau's
        // hover reports the area and shows the symbol's tooltip.
        let mut zone = zone(vec![sample(vec![row("Name:", "Widgets")], &[])]);
        zone.hovers = vec![hover(
            Some(0),
            Shown,
            vec![
                text_value("Region", "North"),
                text_value("Category", "Widgets"),
                number_value("Latitude (generated)", 43, "43.00"),
            ],
        )];
        let tip = |label: &str| AppTooltip {
            lines: vec![row(label, "Widgets")],
            actions: Vec::new(),
        };
        let tooltips = [tip("Category:"), tip("Name:")];
        let at = |layer: u32, region: serde_json::Value, tooltip: usize, reach: bool| AppMark {
            layer,
            values: vec![region, serde_json::json!("Widgets")],
            tooltip: Some(tooltip),
            reach: Some(reach),
            ..AppMark::default()
        };
        let score = |drawn: Vec<AppMark>| {
            score_tooltips_marked(
                &head(TooltipMode::Responsive),
                &zone,
                &tooltips,
                Some(&marks(drawn)),
                &[],
                None,
                Some(&[]),
                &Tolerances::default(),
            )
        };
        let area = at(0, serde_json::json!("North"), 0, true);
        let (outcome, line) = score(vec![area.clone(), at(1, serde_json::Value::Null, 1, true)]);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.ties.mark, line.agreeing), (1, 1));

        // Not a mark no pointer reaches, nor one of the same layer.
        for other in [
            at(1, serde_json::Value::Null, 1, false),
            at(0, serde_json::Value::Null, 1, true),
        ] {
            let (outcome, line) = score(vec![area.clone(), other]);
            assert!(!outcome.is_pass());
            assert_eq!(line.differing, 1);
        }
    }

    #[test]
    fn a_tooltip_without_the_hovered_marks_numbers_is_another_marks() {
        use rfm_ir::oracle::HoverOutcome::Shown;
        // Two segments of Widgets stacked: the hover aimed at the 877 segment, Tableau showed the
        // 1,204 one's tooltip, and no label names the hovered field.
        let drawn = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Widgets", 877, Some(1)),
            mark("Gadgets", 877, Some(1)),
        ]);
        let mut zone = hovered();
        zone.hovers[0] = hover(
            Some(0),
            Shown,
            vec![
                text_value("Category", "Widgets"),
                number_value("AGG(Users)", 877, "877"),
            ],
        );
        let (outcome, line) = scored_marked(&zone, &drawn);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.ties.mark, line.ties.misaimed), (1, 1));

        // Tableau writing one of the hovered numbers is the mark's own tooltip, compared with
        // the app's at that mark.
        zone.hovers[0] = hover(
            Some(0),
            Shown,
            vec![
                text_value("Category", "Widgets"),
                number_value("AGG(Users)", 1204, "1,204"),
            ],
        );
        let swapped = marks(vec![
            mark("Widgets", 1204, Some(1)),
            mark("Gadgets", 877, Some(0)),
        ]);
        let (outcome, line) = scored_marked(&zone, &swapped);
        assert!(!outcome.is_pass());
        assert_eq!((line.ties.mark, line.ties.misaimed), (2, 0));
    }

    #[test]
    fn a_number_the_app_does_not_hold_leaves_the_tie_to_the_majority() {
        use rfm_ir::oracle::HoverOutcome::Shown;
        let drawn = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Gadgets", 877, Some(1)),
        ]);
        // A constant Tableau's mark carries that the Gadgets mark holds by chance.
        let mut zone = hovered();
        zone.hovers[0] = hover(
            Some(0),
            Shown,
            vec![
                text_value("Category", "Widgets"),
                number_value("SUM(Amount)", 1204, "1,204"),
                number_value("AGG(Axis)", 877, "877"),
            ],
        );
        let (outcome, line) = scored_marked(&zone, &drawn);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.ties.mark, line.ties.no_such_mark), (2, 0));

        // A text value no mark holds with the others is no tie, however many numbers agree.
        zone.hovers[0] = hover(
            Some(0),
            Shown,
            vec![
                text_value("Region", "Gadgets"),
                number_value("AGG(A)", 1204, "1,204"),
                number_value("AGG(B)", 1204, "1,204"),
                number_value("AGG(C)", 1204, "1,204"),
            ],
        );
        let (_, line) = scored_marked(&zone, &drawn);
        assert_eq!((line.ties.mark, line.ties.no_such_mark), (1, 1));
    }

    #[test]
    fn the_app_mark_hovered_showing_no_tooltip_is_hidden_where_shown() {
        let drawn = marks(vec![
            mark("Widgets", 1204, None),
            mark("Gadgets", 877, Some(1)),
        ]);
        let (outcome, line) = scored_marked(&hovered(), &drawn);
        assert!(!outcome.is_pass());
        assert_eq!(line.differing, 1);
        assert_eq!(
            line.differences[0].kind,
            TooltipDifferenceKind::HiddenWhereShown
        );
        assert!(
            outcome.differences()[0].actual.contains("shows no tooltip"),
            "{outcome:?}"
        );
    }

    #[test]
    fn a_mark_tableau_shows_no_tooltip_on_must_show_none_in_the_app() {
        let mut zone = hovered();
        let mut quiet_layer = hover(
            None,
            rfm_ir::oracle::HoverOutcome::NoTooltip,
            vec![
                text_value("Category", "Gizmos"),
                number_value("SUM(Amount)", 15, "15"),
            ],
        );
        // Another layer than the samples': its template may be empty.
        quiet_layer.mark.as_mut().unwrap().layer = Some(1);
        zone.hovers.push(quiet_layer);
        let gizmos = |tooltip| AppMark {
            layer: 1,
            ..mark("Gizmos", 15, tooltip)
        };
        let quiet = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Gadgets", 877, Some(1)),
            gizmos(None),
        ]);
        let (outcome, line) = scored_on_layers(&zone, &quiet, BTreeSet::from([1]));
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.compared, line.agreeing, line.ties.mark), (3, 3, 3));

        let loud = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Gadgets", 877, Some(1)),
            gizmos(Some(0)),
        ]);
        let (outcome, line) = scored_on_layers(&zone, &loud, BTreeSet::from([1]));
        assert!(!outcome.is_pass());
        assert_eq!(line.differing, 1);
        assert_eq!(
            line.differences[0].kind,
            TooltipDifferenceKind::ShownWhereHidden
        );
    }

    #[test]
    fn no_tooltip_on_a_mark_whose_layer_wrote_these_labels_is_a_missed_hover() {
        let mut zone = hovered();
        zone.hovers.push(hover(
            None,
            rfm_ir::oracle::HoverOutcome::NoTooltip,
            vec![
                text_value("Category", "Gizmos"),
                number_value("SUM(Amount)", 15, "15"),
            ],
        ));
        let drawn = marks(vec![
            mark("Widgets", 1204, Some(0)),
            mark("Gadgets", 877, Some(1)),
            mark("Gizmos", 15, Some(0)),
        ]);
        let (outcome, line) = scored_marked(&zone, &drawn);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.compared, line.agreeing), (2, 2));
        assert!(
            line.detail.as_deref().is_some_and(|d| d.contains("missed")),
            "{line:?}"
        );
    }

    #[test]
    fn hovers_without_a_tooltip_on_a_quiet_layer_are_judged_mark_by_mark() {
        use rfm_ir::oracle::HoverOutcome::NoTooltip;
        let mut zone = zone(Vec::new());
        zone.hovers = vec![
            hover(
                None,
                NoTooltip,
                vec![
                    text_value("Category", "Widgets"),
                    number_value("SUM(Amount)", 1204, "1,204"),
                ],
            ),
            hover(
                None,
                NoTooltip,
                vec![
                    text_value("Category", "Gadgets"),
                    number_value("SUM(Amount)", 877, "877"),
                ],
            ),
        ];
        // The hovered marks are a layer with an empty tooltip; another layer's marks show one.
        let other_layer = AppMark {
            layer: 2,
            ..mark("Gizmos", 15, Some(0))
        };
        let score = |marks| scored_on_layers(&zone, marks, BTreeSet::from([0, 1]));
        let quiet = marks(vec![
            mark("Widgets", 1204, None),
            mark("Gadgets", 877, None),
            other_layer.clone(),
        ]);
        let (outcome, line) = score(&quiet);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!(line.status, TooltipStatus::Agreeing);
        assert_eq!((line.compared, line.agreeing, line.ties.mark), (2, 2, 2));

        let loud = marks(vec![
            mark("Widgets", 1204, None),
            mark("Gadgets", 877, Some(1)),
            other_layer.clone(),
        ]);
        let (outcome, line) = score(&loud);
        assert!(!outcome.is_pass());
        assert_eq!((line.compared, line.differing), (2, 1));
        assert!(line.differences[0].mark.is_some(), "{line:?}");

        // Marks of two layers with the hovered values, one of them quiet: the hover may have been
        // on the quiet one.
        let mut layered = mark("Gadgets", 877, None);
        layered.layer = 1;
        let both = marks(vec![
            mark("Widgets", 1204, None),
            mark("Gadgets", 877, Some(1)),
            layered,
            other_layer,
        ]);
        let (outcome, line) = score(&both);
        assert!(outcome.is_pass(), "{outcome:?}");
        assert_eq!((line.compared, line.agreeing), (2, 2));
    }

    #[test]
    fn values_compare_by_native_value_or_formatted_text() {
        use rfm_ir::oracle::{DataValue, NativeValue};
        let date = DataValue::new(
            NativeValue::Date {
                date: "2016-03-01".to_owned(),
            },
            "March 2016",
        );
        assert!(same_value(&date, &serde_json::json!("2016-03-01T00:00:00")));
        assert!(same_value(&date, &serde_json::json!("2016-03-01")));
        assert!(!same_value(&date, &serde_json::json!("2016-04-01")));
        // A Measure Names member: native is the column's key, the app holds its caption.
        let name = DataValue::new(
            NativeValue::String("[ds].[sum:Amount:qk]".to_owned()),
            "SUM(Amount)",
        );
        assert!(same_value(&name, &serde_json::json!("SUM(Amount)")));
        let n = DataValue::new(
            NativeValue::Number(serde_json::Number::from_f64(0.1).unwrap()),
            "10%",
        );
        assert!(same_value(&n, &serde_json::json!(0.100_000_000_01)));
        assert!(!same_value(&n, &serde_json::json!(0.11)));
        assert!(!same_value(
            &DataValue::new(NativeValue::Null, ""),
            &serde_json::Value::Null
        ));
    }
}
