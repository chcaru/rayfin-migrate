//! Text: titles, text objects and their styled runs.
//!
//! [`compare_text`] takes one [`TextBlock`] Tableau rendered and the block the app renders for
//! the same zone and role. The text must be equal line by line after whitespace normalisation
//! (runs of spaces, tabs and no-break spaces become one space; lines are trimmed; empty lines,
//! which Tableau uses as spacers, are dropped). Only when the text is equal are the styles
//! compared, character by character on the normalised text, so a difference is reported on
//! the exact characters it affects: size (within [`Tolerances::font_size_px`]), weight (by
//! hundreds), italic, underline, colour (within [`Tolerances::colour_delta_e`]), family (only
//! with [`Tolerances::font_family`]) and each line's alignment (`start` is `left`, `end` is
//! `right`; a side that does not report it is not compared).

use rfm_ir::oracle::{TextBlock, TextLine, TextRun};

use super::{Difference, DifferenceKind, Outcome, Tolerances, colours_match};

/// Compares a block of text Tableau rendered with the app's.
#[must_use]
pub fn compare_text(expected: &TextBlock, actual: &TextBlock, tolerances: &Tolerances) -> Outcome {
    if expected.shown != actual.shown {
        let shown = |shown: bool| if shown { "shown" } else { "hidden" };
        return Outcome::Fail(vec![
            Difference::new(
                DifferenceKind::Visibility,
                "block",
                shown(expected.shown),
                shown(actual.shown),
            )
            .sides(expected.shown, actual.shown),
        ]);
    }
    if !expected.shown {
        return Outcome::Pass;
    }
    Outcome::from_differences(compare_lines(&expected.lines, &actual.lines, tolerances))
}

/// Compares lines of styled text (also used for tooltips).
pub(crate) fn compare_lines(
    expected: &[TextLine],
    actual: &[TextLine],
    tolerances: &Tolerances,
) -> Vec<Difference> {
    let expected = normalize(expected);
    let actual = normalize(actual);
    let text = |lines: &[Line<'_>]| -> Vec<String> {
        lines
            .iter()
            .map(|line| line.chars.iter().map(|(c, _)| *c).collect())
            .collect()
    };
    let (expected_text, actual_text) = (text(&expected), text(&actual));
    if expected_text != actual_text {
        let index = expected_text
            .iter()
            .zip(&actual_text)
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| expected_text.len().min(actual_text.len()));
        let line = |lines: &[String]| {
            lines
                .get(index)
                .cloned()
                .unwrap_or_else(|| "(no line)".to_owned())
        };
        return vec![
            Difference::new(
                DifferenceKind::Text,
                format!(
                    "line {} ({} line(s) against {})",
                    index + 1,
                    expected_text.len(),
                    actual_text.len()
                ),
                line(&expected_text),
                line(&actual_text),
            )
            // The first differing line may exist on one side only.
            .sides(index < expected_text.len(), index < actual_text.len()),
        ];
    }
    let mut out = Vec::new();
    for (index, (want, got)) in expected.iter().zip(&actual).enumerate() {
        if let (Some(a), Some(b)) = (want.align, got.align)
            && a != b
        {
            out.push(Difference::new(
                DifferenceKind::Alignment,
                format!("line {}", index + 1),
                a,
                b,
            ));
        }
        if let (Some(a), Some(b)) = (want.rows, got.rows)
            && a != b
        {
            out.push(Difference::new(
                DifferenceKind::Wrap,
                format!("line {}", index + 1),
                rows(a),
                rows(b),
            ));
        }
        compare_styles(index, want, got, tolerances, &mut out);
    }
    out
}

/// A line after normalisation: its characters, each with the run that styles it.
struct Line<'a> {
    align: Option<&'static str>,
    rows: Option<u32>,
    chars: Vec<(char, &'a TextRun)>,
}

fn normalize(lines: &[TextLine]) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    for line in lines {
        let mut chars: Vec<(char, &TextRun)> = Vec::new();
        for (index, run) in line.runs.iter().enumerate() {
            // Table cells (tooltips) are separated by a space.
            let new_cell = index > 0 && run.cell.is_some() && run.cell != line.runs[index - 1].cell;
            if new_cell && chars.last().is_some_and(|(c, _)| *c != ' ') {
                chars.push((' ', run));
            }
            for c in run.text.chars() {
                let c = if c.is_whitespace() || c == '\u{a0}' {
                    ' '
                } else {
                    c
                };
                if c == ' ' && chars.last().is_none_or(|(last, _)| *last == ' ') {
                    continue;
                }
                chars.push((c, run));
            }
        }
        while chars.last().is_some_and(|(c, _)| *c == ' ') {
            chars.pop();
        }
        if chars.is_empty() {
            continue;
        }
        out.push(Line {
            align: line.align.as_deref().and_then(alignment),
            rows: line.rows.filter(|rows| *rows > 0),
            chars,
        });
    }
    out
}

fn rows(rows: u32) -> String {
    if rows == 1 {
        "1 row".to_owned()
    } else {
        format!("{rows} rows (wrapped)")
    }
}

fn alignment(align: &str) -> Option<&'static str> {
    match align.trim().to_ascii_lowercase().as_str() {
        "left" | "start" => Some("left"),
        "right" | "end" => Some("right"),
        "center" => Some("center"),
        "justify" => Some("justify"),
        _ => None,
    }
}

/// One style attribute's value on a character, for comparison and reporting.
fn attributes(run: &TextRun, tolerances: &Tolerances) -> Vec<(DifferenceKind, String)> {
    let mut out = vec![
        (DifferenceKind::FontSize, format!("{}px", run.font_size_px)),
        (
            DifferenceKind::FontWeight,
            ((u32::from(run.font_weight) + 50) / 100 * 100).to_string(),
        ),
        (DifferenceKind::Italic, run.italic.to_string()),
        (DifferenceKind::Underline, run.underline.to_string()),
        (DifferenceKind::TextColour, run.color.clone()),
    ];
    if tolerances.font_family {
        out.push((DifferenceKind::FontFamily, run.font_family.clone()));
    }
    out
}

fn attribute_matches(
    kind: DifferenceKind,
    want: &TextRun,
    got: &TextRun,
    expected: &str,
    actual: &str,
    tolerances: &Tolerances,
) -> bool {
    match kind {
        DifferenceKind::FontSize => {
            (want.font_size_px - got.font_size_px).abs() <= tolerances.font_size_px
        }
        DifferenceKind::TextColour => {
            colours_match(&want.color, &got.color, tolerances.colour_delta_e)
        }
        DifferenceKind::FontFamily => want
            .font_family
            .trim()
            .eq_ignore_ascii_case(got.font_family.trim()),
        _ => expected == actual,
    }
}

/// Reports style differences on spans of consecutive characters that differ the same way.
fn compare_styles(
    line: usize,
    want: &Line<'_>,
    got: &Line<'_>,
    tolerances: &Tolerances,
    out: &mut Vec<Difference>,
) {
    // (kind, expected, actual) -> current span (first, last character index).
    let mut open: Vec<(DifferenceKind, String, String, usize, usize)> = Vec::new();
    let flush = |span: (DifferenceKind, String, String, usize, usize),
                 out: &mut Vec<Difference>| {
        let (kind, expected, actual, first, last) = span;
        let snippet: String = want.chars[first..=last].iter().map(|(c, _)| *c).collect();
        out.push(Difference::new(
            kind,
            format!(
                "line {}, characters {}-{} \"{snippet}\"",
                line + 1,
                first + 1,
                last + 1
            ),
            expected,
            actual,
        ));
    };
    for (index, ((c, want_run), (_, got_run))) in want.chars.iter().zip(&got.chars).enumerate() {
        if *c == ' ' {
            continue;
        }
        let actual_attributes = attributes(got_run, tolerances);
        for ((kind, expected), (_, actual)) in attributes(want_run, tolerances)
            .into_iter()
            .zip(actual_attributes)
        {
            let matches =
                attribute_matches(kind, want_run, got_run, &expected, &actual, tolerances);
            let position = open.iter().position(|span| span.0 == kind);
            match (matches, position) {
                (true, Some(position)) => flush(open.remove(position), out),
                (false, Some(position))
                    if open[position].1 == expected && open[position].2 == actual =>
                {
                    open[position].4 = index;
                }
                (false, Some(position)) => {
                    flush(open.remove(position), out);
                    open.push((kind, expected, actual, index, index));
                }
                (false, None) => open.push((kind, expected, actual, index, index)),
                (true, None) => {}
            }
        }
    }
    for span in open {
        flush(span, out);
    }
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::TextRole;

    use super::*;

    fn run(text: &str, size: f64, weight: u16, color: &str) -> TextRun {
        TextRun {
            text: text.to_owned(),
            font_family: "Sans".to_owned(),
            font_size_px: size,
            font_weight: weight,
            italic: false,
            underline: false,
            color: color.to_owned(),
            cell: None,
        }
    }

    fn line(align: &str, runs: Vec<TextRun>) -> TextLine {
        TextLine {
            align: Some(align.to_owned()),
            runs,
            rows: None,
        }
    }

    fn block(lines: Vec<TextLine>) -> TextBlock {
        TextBlock {
            zone: 1,
            role: TextRole::Text,
            shown: true,
            rect: None,
            lines,
        }
    }

    fn sample() -> TextBlock {
        block(vec![
            line(
                "left",
                vec![
                    run("Quarterly ", 16.0, 700, "#1f77b4"),
                    run("Revenue", 16.0, 400, "#333333"),
                ],
            ),
            line("left", vec![run("\u{a0} ", 4.0, 400, "#333333")]),
            line("center", vec![run("by  region", 12.0, 400, "#666666")]),
        ])
    }

    #[test]
    fn identical_text_passes_despite_spacing_and_run_boundaries() {
        let mut app = block(vec![
            line(
                "start",
                vec![
                    run("Quarterly", 16.0, 700, "#1f77b4"),
                    run(" ", 16.0, 400, "#333333"),
                    run("Revenue ", 16.2, 400, "#343434"),
                ],
            ),
            line("center", vec![run("by region", 12.0, 400, "#666666")]),
        ]);
        assert_eq!(
            compare_text(&sample(), &app, &Tolerances::default()),
            Outcome::Pass
        );
        app.lines[1].runs[0].text = "by area".to_owned();
        let outcome = compare_text(&sample(), &app, &Tolerances::default());
        let differences = outcome.differences();
        assert_eq!(differences.len(), 1);
        assert_eq!(differences[0].kind, DifferenceKind::Text);
        assert_eq!(differences[0].expected, "by region");
        assert_eq!(differences[0].actual, "by area");
    }

    #[test]
    fn style_differences_name_the_characters() {
        let app = block(vec![
            line(
                "left",
                vec![
                    run("Quarterly ", 13.33, 400, "#1f77b4"),
                    run("Revenue", 16.0, 400, "#333333"),
                ],
            ),
            line("right", vec![run("by region", 12.0, 400, "#666666")]),
        ]);
        let outcome = compare_text(&sample(), &app, &Tolerances::default());
        let kinds: Vec<_> = outcome
            .differences()
            .iter()
            .map(|d| (d.kind, d.at.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (
                    DifferenceKind::FontSize,
                    "line 1, characters 1-9 \"Quarterly\""
                ),
                (
                    DifferenceKind::FontWeight,
                    "line 1, characters 1-9 \"Quarterly\""
                ),
                (DifferenceKind::Alignment, "line 2"),
            ]
        );
        assert_eq!(outcome.differences()[1].expected, "700");
        assert_eq!(outcome.differences()[1].actual, "400");
    }

    #[test]
    fn colour_and_family_follow_the_tolerances() {
        let mut app = sample();
        app.lines[0].runs[1].color = "#555555".to_owned();
        app.lines[0].runs[1].font_family = "Serif".to_owned();
        let outcome = compare_text(&sample(), &app, &Tolerances::default());
        assert_eq!(outcome.differences().len(), 1);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::TextColour);
        let strict = Tolerances {
            font_family: true,
            ..Tolerances::default()
        };
        let outcome = compare_text(&sample(), &app, &strict);
        assert!(
            outcome
                .differences()
                .iter()
                .any(|d| d.kind == DifferenceKind::FontFamily)
        );
    }

    #[test]
    fn visibility_is_compared_first() {
        let mut hidden = sample();
        hidden.shown = false;
        let outcome = compare_text(&sample(), &hidden, &Tolerances::default());
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::Visibility);
        let mut other = block(Vec::new());
        other.shown = false;
        assert!(compare_text(&hidden, &other, &Tolerances::default()).is_pass());
    }

    #[test]
    fn a_line_that_wraps_on_one_side_only_differs() {
        let mut tableau = sample();
        tableau.lines[0].rows = Some(1);
        let mut app = sample();
        app.lines[0].rows = Some(2);
        let outcome = compare_text(&tableau, &app, &Tolerances::default());
        assert_eq!(outcome.differences().len(), 1);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::Wrap);
        assert_eq!(outcome.differences()[0].actual, "2 rows (wrapped)");
        // A side that did not count rows is not compared.
        app.lines[0].rows = None;
        assert!(compare_text(&tableau, &app, &Tolerances::default()).is_pass());
    }

    #[test]
    fn table_cells_are_joined_by_one_space() {
        let cells = |label: &str, value: &str| {
            let mut a = run(label, 12.0, 400, "#333333");
            a.cell = Some(0);
            let mut gap = run("\u{a0}", 12.0, 400, "#000000");
            gap.cell = Some(1);
            let mut b = run(value, 12.0, 700, "#333333");
            b.cell = Some(2);
            vec![a, gap, b]
        };
        let tableau = block(vec![line("start", cells("Amount:", "1,234"))]);
        let app = block(vec![line(
            "left",
            vec![
                run("Amount: ", 12.0, 400, "#333333"),
                run("1,234", 12.0, 700, "#333333"),
            ],
        )]);
        assert!(compare_text(&tableau, &app, &Tolerances::default()).is_pass());
    }
}
