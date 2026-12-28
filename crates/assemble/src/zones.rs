//! Dashboard zones: frames, formatted text and placeholder labels.

use rfm_ir::app::{Paragraph, Run, TextAlign, ValueAlias, ZoneFrame};
use rfm_ir::layout::Decoration;
use rfm_ir::workbook::reference::unbracket;
use rfm_ir::workbook::style::StyleRule;
use rfm_ir::workbook::text::{TextReferenceTarget, TextRun, field_reference_at};
use rfm_ir::workbook::{FieldRef, FormattedText};

/// The frame of a zone, from its decoration.
#[must_use]
pub fn frame(decoration: &Decoration) -> ZoneFrame {
    ZoneFrame {
        margin: decoration.margin,
        border: decoration.border.clone().filter(|b| b.width > 0),
        padding: decoration.padding,
        background: decoration
            .background
            .as_deref()
            .map(str::to_ascii_lowercase),
    }
}

/// Whether a frame draws anything by itself (a background or a border).
#[must_use]
pub fn frame_draws(frame: &ZoneFrame) -> bool {
    frame.background.is_some() || frame.border.is_some()
}

/// A value shown in text: a parameter's or a filter's (the app input that holds it, its saved
/// value, and the labels Tableau shows instead of values), or a field of the view's.
#[derive(Debug, Clone, PartialEq)]
pub struct InputText {
    /// The input's key in the app, or the query field's key when `field`; empty for a value no
    /// viewer can change, which is `text` as it stands.
    pub key: String,
    /// The saved value's alias, else the value as the workbook writes it ([`Run::input`]).
    pub text: String,
    /// The aliases of the input's values.
    pub aliases: Vec<ValueAlias>,
    /// Whether `key` is a field of the sheet's query: the run shows its value across the rows.
    pub field: bool,
}

/// Formatted text as paragraphs of styled runs.
///
/// Tableau stores a run of only whitespace with a leading `Æ` (its marker for literal
/// whitespace); the marker is dropped. Consecutive runs in one style are one run, since Tableau
/// may split a placeholder over several (`<`, `Sheet Name`, `>`). Line breaks inside runs end
/// paragraphs; a paragraph's alignment is that of its first run with text: the alignment of a
/// run that only ends the paragraph is not the paragraph's (Tableau draws it as the next
/// line's). Placeholders are replaced by `replace` when it knows them, and each field `input`
/// knows (a parameter's `<[Parameters].[P]>`, or a field of the view or of a filter in a
/// worksheet's title) is a run that shows the current value of its app input or query field. Any
/// other field is left out, since Tableau never shows the reference; any other placeholder is
/// kept as written; the second value says whether there was either.
#[must_use]
pub fn paragraphs(
    text: &FormattedText,
    replace: &dyn Fn(&str) -> Option<String>,
    input: &dyn Fn(&FieldRef) -> Option<InputText>,
) -> (Vec<Paragraph>, bool) {
    let dynamic = text.references.iter().any(|r| match &r.target {
        TextReferenceTarget::Field { field } => input(field).is_none(),
        TextReferenceTarget::Placeholder { name } => replace(name).is_none(),
    });
    let mut out: Vec<Paragraph> = Vec::new();
    let mut current = Paragraph {
        align: None,
        runs: Vec::new(),
    };
    for (run, raw) in merged(&text.runs) {
        let align = alignment(run);
        for segment in segments(&raw, replace, input) {
            let text = match segment {
                Segment::Input(value) => {
                    if current.align.is_none() {
                        current.align = align;
                    }
                    let run = styled(run, &value.text);
                    current.runs.push(if value.field {
                        Run {
                            field: Some(value.key),
                            ..run
                        }
                    } else {
                        Run {
                            input: Some(value.key),
                            aliases: value.aliases,
                            ..run
                        }
                    });
                    continue;
                }
                Segment::Text(text) => text,
            };
            let mut pieces = text.split('\n').peekable();
            while let Some(piece) = pieces.next() {
                if !piece.is_empty() {
                    current.runs.push(styled(run, piece));
                }
                if current.align.is_none() && !piece.is_empty() {
                    current.align = align;
                }
                if pieces.peek().is_some() {
                    out.push(std::mem::replace(
                        &mut current,
                        Paragraph {
                            align: None,
                            runs: Vec::new(),
                        },
                    ));
                }
            }
        }
    }
    if !current.runs.is_empty() {
        out.push(current);
    }
    (out, dynamic)
}

/// The runs' texts with literal whitespace read, consecutive runs in one style joined.
fn merged(runs: &[TextRun]) -> Vec<(&TextRun, String)> {
    let style = |run: &TextRun| TextRun {
        text: String::new(),
        ..run.clone()
    };
    let mut out: Vec<(&TextRun, String)> = Vec::new();
    for run in runs {
        let text = literal_whitespace(&run.text);
        match out.last_mut() {
            Some((last, joined)) if style(last) == style(run) => joined.push_str(text),
            _ => out.push((run, text.to_owned())),
        }
    }
    out
}

enum Segment {
    Text(String),
    Input(InputText),
}

/// Text with the placeholders `replace` knows replaced, split where a field `input` knows is.
fn segments(
    text: &str,
    replace: &dyn Fn(&str) -> Option<String>,
    input: &dyn Fn(&FieldRef) -> Option<InputText>,
) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut current = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        if let Some((field, end)) = field_reference_at(rest, start) {
            current.push_str(&rest[..start]);
            match input(&field) {
                Some(value) if value.key.is_empty() => current.push_str(&value.text),
                Some(value) => {
                    if !current.is_empty() {
                        out.push(Segment::Text(std::mem::take(&mut current)));
                    }
                    out.push(Segment::Input(value));
                }
                None => {}
            }
            rest = &rest[end..];
            continue;
        }
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        let name = &rest[start + 1..start + end];
        current.push_str(&rest[..start]);
        match replace(name) {
            Some(value) => current.push_str(&value),
            None => current.push_str(&rest[start..=start + end]),
        }
        rest = &rest[start + end + 1..];
    }
    current.push_str(rest);
    if !current.is_empty() {
        out.push(Segment::Text(current));
    }
    out
}

/// `Æ` followed only by whitespace is Tableau's literal whitespace: the whitespace alone.
fn literal_whitespace(text: &str) -> &str {
    match text.strip_prefix('Æ') {
        Some(rest) if !rest.is_empty() && rest.chars().all(char::is_whitespace) => rest,
        _ => text,
    }
}

fn alignment(run: &TextRun) -> Option<TextAlign> {
    match run.font_alignment.as_deref()? {
        "0" | "left" => Some(TextAlign::Left),
        "1" | "center" => Some(TextAlign::Center),
        "2" | "right" => Some(TextAlign::Right),
        _ => None,
    }
}

fn font_size(run: &TextRun) -> Option<f64> {
    run.font_size
        .as_deref()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| *s > 0.0)
}

/// The font family and color of the workbook's `all` style rule (Format Workbook, Fonts, All),
/// when it sets them; the color in lower case.
#[must_use]
pub fn workbook_font(rules: &[StyleRule]) -> (Option<String>, Option<String>) {
    let setting = |attr: &str| {
        rules
            .iter()
            .filter(|r| r.element == "all")
            .flat_map(|r| &r.formats)
            .filter(|f| f.attr == attr && f.field.is_none() && f.scope.is_none())
            .find_map(|f| f.value.clone())
    };
    (
        setting("font-family"),
        setting("color").map(|c| c.to_ascii_lowercase()),
    )
}

/// The font a sheet's tooltip text starts from where the text leaves it unset: the sheet's
/// `tooltip` style rule (Format, Tooltip), else the workbook's (Format Workbook, Fonts, Tooltip),
/// else the workbook's `all` rule for the family and color, else the style theme's (`clean`:
/// `Arial`, `#000000`; `modern`: `Tahoma`, `#000000`, as the rendered views of the workbooks
/// that use them show it; the default theme's are the library's). Family, size in points, color
/// in lower case.
#[must_use]
pub fn tooltip_font(
    workbook: &[StyleRule],
    sheet: &[StyleRule],
    theme: Option<&str>,
) -> (Option<String>, Option<f64>, Option<String>) {
    let setting = |rules: &[StyleRule], attr: &str| {
        rules
            .iter()
            .filter(|r| r.element == "tooltip")
            .flat_map(|r| &r.formats)
            .filter(|f| f.attr == attr && f.field.is_none() && f.scope.is_none())
            .find_map(|f| f.value.clone())
    };
    let tooltip = |attr: &str| setting(sheet, attr).or_else(|| setting(workbook, attr));
    let (all_family, all_color) = workbook_font(workbook);
    let (theme_family, theme_color) = match theme {
        Some("clean") => (Some("Arial"), Some("#000000")),
        Some("modern") => (Some("Tahoma"), Some("#000000")),
        _ => (None, None),
    };
    (
        tooltip("font-family")
            .or(all_family)
            .or_else(|| theme_family.map(str::to_owned)),
        tooltip("font-size")
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|s| *s > 0.0),
        tooltip("color")
            .map(|c| c.to_ascii_lowercase())
            .or(all_color)
            .or_else(|| theme_color.map(str::to_owned)),
    )
}

/// Fills the font and color a run leaves unset from the workbook's `all` style rule (Format
/// Workbook, Fonts, All: Tableau's setting for every font in the workbook), when it has them.
pub fn apply_workbook_font(paragraphs: &mut [Paragraph], rules: &[StyleRule]) {
    let (family, color) = workbook_font(rules);
    for run in paragraphs.iter_mut().flat_map(|p| &mut p.runs) {
        if run.font_family.is_none() {
            run.font_family.clone_from(&family);
        }
        if run.color.is_none() {
            run.color.clone_from(&color);
        }
    }
}

/// Text with the workbook's `title` style rule (Format Workbook, Fonts, Worksheet Titles) set on
/// the runs that leave its settings unset: size, weight, family and color. A worksheet title takes
/// it over its style theme's defaults; the workbook's `all` rule yields to it.
#[must_use]
pub fn apply_title_rule(text: &FormattedText, rules: &[StyleRule]) -> FormattedText {
    let setting = |attr: &str| {
        rules
            .iter()
            .filter(|r| r.element == "title")
            .flat_map(|r| &r.formats)
            .filter(|f| f.attr == attr && f.field.is_none() && f.scope.is_none())
            .find_map(|f| f.value.clone())
    };
    let size = setting("font-size");
    let bold = setting("font-weight").map(|w| w == "bold");
    let family = setting("font-family");
    let color = setting("color");
    let mut out = text.clone();
    for run in &mut out.runs {
        if run.font_size.is_none() {
            run.font_size.clone_from(&size);
        }
        if run.bold.is_none() {
            run.bold = bold;
        }
        if run.font_name.is_none() {
            run.font_name.clone_from(&family);
        }
        if run.font_color.is_none() {
            run.font_color.clone_from(&color);
        }
    }
    out
}

/// The kinds of text whose defaults differ in Tableau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    /// A worksheet's title on a dashboard.
    WorksheetTitle,
    /// A dashboard's title.
    DashboardTitle,
    /// A text object.
    Text,
    /// A legend's title.
    LegendTitle,
}

impl TextKind {
    /// What the library draws for a property a run leaves unset (`TEXT_DEFAULTS` in the kit's
    /// `text.tsx`): a worksheet title's or a text object's style in Tableau's default theme, as
    /// its rendered views show it (see `docs/spikes/oracle-evidence.md`). The dashboard title is
    /// a text block: its own defaults are set on its runs ([`theme_text`]). Family, size in
    /// points, color.
    #[must_use]
    pub fn library_default(self) -> (&'static str, f64, &'static str) {
        match self {
            Self::WorksheetTitle => ("Tableau Book", 15.0, "#333333"),
            Self::DashboardTitle | Self::Text => ("Tableau Book", 9.0, "#666666"),
            Self::LegendTitle => ("Tableau Medium", 9.0, "#333333"),
        }
    }
}

/// Tableau's default style for a kind of text in a workbook's style theme where it differs from
/// the default theme, as far as the rendered views show it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ThemeText {
    /// The theme's family, set on runs that leave it unset.
    pub family: Option<&'static str>,
    /// The theme's weight, set on runs that leave it unset.
    pub bold: Option<bool>,
    /// The theme's size in points, set on runs that leave it unset.
    pub size: Option<f64>,
    /// The theme's color, set on runs that leave it unset.
    pub color: Option<&'static str>,
    /// The theme's alignment (`fontalignment`: `1` center), set on runs that leave it unset.
    pub align: Option<&'static str>,
    /// The theme's size is not established: the library's (the default theme's) stands in.
    pub unknown_size: bool,
    /// The theme's color is not established.
    pub unknown_color: bool,
    /// The theme's family is not established.
    pub unknown_family: bool,
}

impl ThemeText {
    /// Nothing established: every default the library stands in with is counted.
    pub const UNKNOWN: Self = Self {
        family: None,
        bold: None,
        size: None,
        color: None,
        align: None,
        unknown_size: true,
        unknown_color: true,
        unknown_family: true,
    };
}

/// Tableau's defaults for `kind` in the style theme `theme` (`<style-theme name>`; absent: the
/// default theme, whose defaults are the library's but for the dashboard title's: 18 pt Tableau
/// Regular, `#333333`). `None` for a theme whose defaults are not established. The `clean` and
/// `modern` themes' are read from the rendered views of the workbooks that use them, on the titles
/// that leave the setting unset (Tableau draws a size in points at 4/3 px, rounded):
/// - `clean`: worksheet titles in bold `Trebuchet MS`, `#555555`, 16 px (12 pt), left; dashboard
///   titles in bold `Trebuchet MS`, `#555555`, 24 px (18 pt), centered; text objects in `Arial`;
///   legend titles in bold `Arial`, `#555555`, 12 px (9 pt, the default theme's size).
/// - `modern`: worksheet titles in `Georgia`, `#000000`, 15 px (11 pt), centered; dashboard titles
///   in `Georgia`, `#4e79a7`, 24 px (18 pt), centered.
#[must_use]
pub fn theme_text(theme: Option<&str>, kind: TextKind) -> Option<ThemeText> {
    match theme {
        None if kind == TextKind::DashboardTitle => Some(ThemeText {
            family: Some("Tableau Regular"),
            size: Some(18.0),
            color: Some("#333333"),
            ..ThemeText::default()
        }),
        None => Some(ThemeText::default()),
        Some("clean") => Some(match kind {
            TextKind::WorksheetTitle => ThemeText {
                family: Some("Trebuchet MS"),
                bold: Some(true),
                size: Some(12.0),
                color: Some("#555555"),
                ..ThemeText::default()
            },
            TextKind::Text => ThemeText {
                family: Some("Arial"),
                unknown_size: true,
                unknown_color: true,
                ..ThemeText::default()
            },
            TextKind::LegendTitle => ThemeText {
                family: Some("Arial"),
                bold: Some(true),
                color: Some("#555555"),
                ..ThemeText::default()
            },
            TextKind::DashboardTitle => ThemeText {
                family: Some("Trebuchet MS"),
                bold: Some(true),
                size: Some(18.0),
                color: Some("#555555"),
                align: Some("1"),
                ..ThemeText::default()
            },
        }),
        Some("modern") => Some(match kind {
            TextKind::WorksheetTitle => ThemeText {
                family: Some("Georgia"),
                size: Some(11.0),
                color: Some("#000000"),
                align: Some("1"),
                ..ThemeText::default()
            },
            TextKind::DashboardTitle => ThemeText {
                family: Some("Georgia"),
                size: Some(18.0),
                color: Some("#4e79a7"),
                align: Some("1"),
                ..ThemeText::default()
            },
            TextKind::Text | TextKind::LegendTitle => ThemeText::UNKNOWN,
        }),
        Some(_) => None,
    }
}

/// Text with the theme's defaults set on the runs that leave them unset, except where the
/// workbook's `all` style rule sets the family or color (it overrides the theme).
#[must_use]
pub fn apply_theme(text: &FormattedText, theme: &ThemeText, rules: &[StyleRule]) -> FormattedText {
    let (family, color) = workbook_font(rules);
    let mut out = text.clone();
    for run in &mut out.runs {
        if run.font_name.is_none() && family.is_none() {
            run.font_name = theme.family.map(str::to_owned);
        }
        if run.bold.is_none() {
            run.bold = theme.bold;
        }
        if run.font_size.is_none() {
            run.font_size = theme.size.map(|s| s.to_string());
        }
        if run.font_color.is_none() && color.is_none() {
            run.font_color = theme.color.map(str::to_owned);
        }
        if run.font_alignment.is_none() {
            run.font_alignment = theme.align.map(str::to_owned);
        }
    }
    out
}

/// The library's defaults that runs with visible text take where the workbook leaves a property
/// unset and Tableau's default for it in the workbook's theme is not established, described for a
/// diagnostic.
#[must_use]
pub fn base_style_taken(
    paragraphs: &[Paragraph],
    kind: TextKind,
    theme: &ThemeText,
) -> Vec<String> {
    let runs: Vec<&Run> = paragraphs
        .iter()
        .flat_map(|p| &p.runs)
        .filter(|r| !r.text.trim().is_empty())
        .collect();
    let (family, size, color) = kind.library_default();
    let mut out = Vec::new();
    if theme.unknown_size && runs.iter().any(|r| r.font_size.is_none()) {
        out.push(format!("its font size ({size} pt)"));
    }
    if theme.unknown_color && runs.iter().any(|r| r.color.is_none()) {
        out.push(format!("its color ({color})"));
    }
    if theme.unknown_family && runs.iter().any(|r| r.font_family.is_none()) {
        out.push(format!("its font ({family})"));
    }
    out
}
/// The text settings [`paragraphs`] cannot read and so leaves out, described for a diagnostic.
#[must_use]
pub fn unread_settings(text: &FormattedText) -> Vec<String> {
    let mut out = Vec::new();
    for run in &text.runs {
        if let Some(align) = run.font_alignment.as_deref()
            && alignment(run).is_none()
        {
            out.push(format!("the alignment `{align}`"));
        }
        if let Some(size) = run.font_size.as_deref()
            && font_size(run).is_none()
        {
            out.push(format!("the font size `{size}`"));
        }
        if let Some(link) = run.hyperlink.as_deref() {
            out.push(format!("the link `{link}`"));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn styled(run: &TextRun, text: &str) -> Run {
    Run {
        text: text.to_owned(),
        bold: run.bold == Some(true),
        italic: run.italic == Some(true),
        underline: run.underline == Some(true),
        font_family: run.font_name.clone(),
        font_size: font_size(run),
        color: run.font_color.as_deref().map(str::to_ascii_lowercase),
        ..Run::default()
    }
}

/// A field reference as a reader names it: `[ds].[none:Region:nk]` → `Region`.
#[must_use]
pub fn field_label(reference: &FieldRef) -> String {
    let name = unbracket(&reference.name);
    let mut parts = name.split(':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(middle), Some(_), None) if !middle.is_empty() => middle.to_owned(),
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::workbook::text::TextReference;

    fn run(text: &str) -> TextRun {
        TextRun {
            text: text.to_owned(),
            ..TextRun::default()
        }
    }

    #[test]
    fn splits_paragraphs_and_drops_whitespace_markers() {
        let mut first = run("Title");
        first.bold = Some(true);
        first.font_size = Some("16".into());
        let mut centered = run("Note");
        centered.font_alignment = Some("1".into());
        let text = FormattedText {
            runs: vec![
                first,
                run("Æ\n"),
                run("Æ  "),
                run("Æ\n"),
                centered,
                run("Æ\n"),
            ],
            references: Vec::new(),
        };
        let (paragraphs, dynamic) = paragraphs(&text, &|_| None, &|_| None);
        assert!(!dynamic);
        assert_eq!(paragraphs.len(), 3);
        assert_eq!(paragraphs[0].runs[0].text, "Title");
        assert!(paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].runs[0].font_size, Some(16.0));
        assert_eq!(paragraphs[1].runs[0].text, "  ");
        assert_eq!(paragraphs[2].align, Some(TextAlign::Center));
        assert_eq!(paragraphs[2].runs[0].text, "Note");
    }

    #[test]
    fn replaces_known_placeholders() {
        let text = FormattedText {
            runs: vec![run("<Sheet Name> for <Region>")],
            references: Vec::new(),
        };
        let (paragraphs, _) = paragraphs(
            &text,
            &|name| (name == "Sheet Name").then(|| "Sales".to_owned()),
            &|_| None,
        );
        assert_eq!(paragraphs[0].runs[0].text, "Sales for <Region>");
    }

    #[test]
    fn a_placeholder_split_over_runs_of_one_style_is_replaced() {
        let text = FormattedText {
            runs: vec![run("<"), run("Sheet Name"), run(">")],
            references: Vec::new(),
        };
        let (paragraphs, _) = paragraphs(
            &text,
            &|name| (name == "Sheet Name").then(|| "Sales".to_owned()),
            &|_| None,
        );
        assert_eq!(paragraphs[0].runs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "Sales");
    }

    #[test]
    fn a_parameter_is_a_run_of_its_input_and_not_dynamic() {
        let period = FieldRef::new(Some("Parameters"), "[Period]");
        let text = FormattedText {
            runs: vec![run("vs prior year, <[Parameters].[Period]>.")],
            references: vec![TextReference {
                target: TextReferenceTarget::Field {
                    field: period.clone(),
                },
                start: 15,
                end: 39,
                first_run: 0,
                last_run: 0,
            }],
        };
        let input = |field: &FieldRef| {
            (*field == period).then(|| InputText {
                key: "period".to_owned(),
                text: "YTD".to_owned(),
                aliases: Vec::new(),
                field: false,
            })
        };
        let (shown, dynamic) = paragraphs(&text, &|_| None, &input);
        assert!(!dynamic);
        let runs: Vec<(&str, Option<&str>)> = shown[0]
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.input.as_deref()))
            .collect();
        assert_eq!(
            runs,
            [
                ("vs prior year, ", None),
                ("YTD", Some("period")),
                (".", None)
            ]
        );
        let (shown, dynamic) = paragraphs(&text, &|_| None, &|_| None);
        assert!(dynamic);
        assert_eq!(
            shown[0]
                .runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>(),
            "vs prior year, ."
        );
    }

    #[test]
    fn a_field_whose_name_holds_an_angle_bracket_is_a_run_of_its_value() {
        let growth = FieldRef::new(Some("ds"), "[usr:Change 3-->4:qk]");
        let text = FormattedText {
            runs: vec![run("Growth: <[ds].[usr:Change 3-->>4:qk]>")],
            references: Vec::new(),
        };
        let input = |field: &FieldRef| {
            (*field == growth).then(|| InputText {
                key: "change34".to_owned(),
                text: "+101%".to_owned(),
                aliases: Vec::new(),
                field: true,
            })
        };
        let (shown, _) = paragraphs(&text, &|_| None, &input);
        let runs: Vec<(&str, Option<&str>)> = shown[0]
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.field.as_deref()))
            .collect();
        assert_eq!(runs, [("Growth: ", None), ("+101%", Some("change34"))]);
    }

    #[test]
    fn labels_field_references() {
        let reference = FieldRef::new(Some("ds"), "[none:Region:nk]");
        assert_eq!(field_label(&reference), "Region");
        assert_eq!(
            field_label(&FieldRef::new(Some("Parameters"), "[Top N]")),
            "Top N"
        );
    }

    #[test]
    fn the_workbook_font_fills_what_runs_leave_unset_and_the_rest_is_counted() {
        let mut sized = run("Sales");
        sized.font_size = Some("12".into());
        sized.font_color = Some("#AA0000".into());
        let text = FormattedText {
            runs: vec![sized, run("Æ\n"), run("by region")],
            references: Vec::new(),
        };
        let (mut paragraphs, _) = paragraphs(&text, &|_| None, &|_| None);
        // In the default theme the library's defaults are Tableau's; in a theme whose defaults
        // are not established, each one taken is counted.
        let default = theme_text(None, TextKind::Text).unwrap();
        assert!(base_style_taken(&paragraphs, TextKind::Text, &default).is_empty());
        assert_eq!(theme_text(Some("unheard-of"), TextKind::Text), None);
        assert_eq!(
            base_style_taken(&paragraphs, TextKind::Text, &ThemeText::UNKNOWN),
            [
                "its font size (9 pt)",
                "its color (#666666)",
                "its font (Tableau Book)"
            ]
        );
        let all = StyleRule {
            element: "all".into(),
            formats: ["font-family", "color"]
                .into_iter()
                .zip(["Georgia", "#0000FF"])
                .map(|(attr, value)| rfm_ir::workbook::style::Format {
                    attr: attr.into(),
                    value: Some(value.into()),
                    field: None,
                    scope: None,
                    class: None,
                    data_class: None,
                    format_id: None,
                    text: None,
                })
                .collect(),
            encodings: Vec::new(),
        };
        apply_workbook_font(&mut paragraphs, &[all]);
        assert_eq!(paragraphs[0].runs[0].color.as_deref(), Some("#aa0000"));
        assert_eq!(paragraphs[1].runs[0].color.as_deref(), Some("#0000ff"));
        assert_eq!(
            paragraphs[1].runs[0].font_family.as_deref(),
            Some("Georgia")
        );
        assert_eq!(
            base_style_taken(&paragraphs, TextKind::Text, &ThemeText::UNKNOWN),
            ["its font size (9 pt)"]
        );
    }

    #[test]
    fn a_tooltip_rule_sets_the_tooltip_font_the_sheet_over_the_workbook() {
        let rule = |element: &str, settings: &[(&str, &str)]| StyleRule {
            element: element.into(),
            formats: settings
                .iter()
                .map(|(attr, value)| rfm_ir::workbook::style::Format {
                    attr: (*attr).into(),
                    value: Some((*value).into()),
                    field: None,
                    scope: None,
                    class: None,
                    data_class: None,
                    format_id: None,
                    text: None,
                })
                .collect(),
            encodings: Vec::new(),
        };
        let workbook = [
            rule("all", &[("font-family", "Georgia"), ("color", "#0000FF")]),
            rule("tooltip", &[("font-size", "9")]),
        ];
        assert_eq!(
            tooltip_font(&workbook, &[], None),
            (Some("Georgia".into()), Some(9.0), Some("#0000ff".into()))
        );
        let sheet = [rule(
            "tooltip",
            &[("font-family", "Verdana"), ("font-size", "11")],
        )];
        assert_eq!(
            tooltip_font(&workbook, &sheet, Some("modern")),
            (Some("Verdana".into()), Some(11.0), Some("#0000ff".into()))
        );
        assert_eq!(tooltip_font(&[], &[], None), (None, None, None));
        // The theme's font stands in only where no rule sets one.
        assert_eq!(
            tooltip_font(&[], &[], Some("modern")),
            (Some("Tahoma".into()), None, Some("#000000".into()))
        );
        assert_eq!(
            tooltip_font(&[], &[], Some("clean")),
            (Some("Arial".into()), None, Some("#000000".into()))
        );
    }

    #[test]
    fn a_run_that_only_ends_a_paragraph_does_not_align_it() {
        let mut ending = run("Æ\n");
        ending.font_alignment = Some("2".into());
        let mut tags = run("#tags");
        tags.font_alignment = Some("2".into());
        let text = FormattedText {
            runs: vec![run("Body"), ending, tags],
            references: Vec::new(),
        };
        let (paragraphs, _) = paragraphs(&text, &|_| None, &|_| None);
        assert_eq!(
            paragraphs.iter().map(|p| p.align).collect::<Vec<_>>(),
            [None, Some(TextAlign::Right)]
        );
    }

    #[test]
    fn the_clean_theme_sets_what_runs_leave_unset_unless_the_workbook_does() {
        let mut sized = run("Sales");
        sized.font_size = Some("11".into());
        let mut light = run(" by region");
        light.bold = Some(false);
        light.font_color = Some("#AA0000".into());
        let text = FormattedText {
            runs: vec![sized, light],
            references: Vec::new(),
        };
        let theme = theme_text(Some("clean"), TextKind::WorksheetTitle).unwrap();
        let (paragraphs, _) = paragraphs(&apply_theme(&text, &theme, &[]), &|_| None, &|_| None);
        let runs = &paragraphs[0].runs;
        assert_eq!(
            runs.iter()
                .map(|r| (r.bold, r.font_family.as_deref(), r.color.as_deref()))
                .collect::<Vec<_>>(),
            [
                (true, Some("Trebuchet MS"), Some("#555555")),
                (false, Some("Trebuchet MS"), Some("#aa0000"))
            ]
        );
        assert_eq!(
            runs.iter().map(|r| r.font_size).collect::<Vec<_>>(),
            [Some(11.0), Some(12.0)]
        );
        assert!(base_style_taken(&paragraphs, TextKind::WorksheetTitle, &theme).is_empty());
    }

    #[test]
    fn a_title_takes_the_workbook_title_rule_over_its_theme_and_its_own_settings_over_both() {
        let rule = |element: &str, settings: &[(&str, &str)]| StyleRule {
            element: element.into(),
            formats: settings
                .iter()
                .map(|(attr, value)| rfm_ir::workbook::style::Format {
                    attr: (*attr).into(),
                    value: Some((*value).into()),
                    field: None,
                    scope: None,
                    class: None,
                    data_class: None,
                    format_id: None,
                    text: None,
                })
                .collect(),
            encodings: Vec::new(),
        };
        let rules = [
            rule("title", &[("font-weight", "bold"), ("font-size", "16")]),
            rule("all", &[("font-family", "Arial"), ("color", "#1B1B1B")]),
        ];
        let mut sized = run("Sales");
        sized.font_size = Some("10".into());
        let text = FormattedText {
            runs: vec![sized, run(" by region")],
            references: Vec::new(),
        };
        let titled = apply_title_rule(&text, &rules);
        for theme in [None, Some("clean"), Some("modern")] {
            let themed = apply_theme(
                &titled,
                &theme_text(theme, TextKind::WorksheetTitle).unwrap(),
                &rules,
            );
            let (mut paragraphs, _) = paragraphs(&themed, &|_| None, &|_| None);
            apply_workbook_font(&mut paragraphs, &rules);
            assert_eq!(
                paragraphs[0]
                    .runs
                    .iter()
                    .map(|r| (
                        r.font_size,
                        r.bold,
                        r.font_family.as_deref(),
                        r.color.as_deref()
                    ))
                    .collect::<Vec<_>>(),
                [
                    (Some(10.0), true, Some("Arial"), Some("#1b1b1b")),
                    (Some(16.0), true, Some("Arial"), Some("#1b1b1b"))
                ],
                "{theme:?}"
            );
        }
        // A rule on a field or another element is not the worksheet titles' rule.
        let other = [rule("dash-title", &[("font-size", "20")])];
        assert_eq!(apply_title_rule(&text, &other), text);
    }

    #[test]
    fn the_modern_and_clean_themes_size_and_center_their_titles() {
        let text = FormattedText {
            runs: vec![run("Sales")],
            references: Vec::new(),
        };
        let drawn = |theme: Option<&str>, kind: TextKind| {
            let themed = apply_theme(&text, &theme_text(theme, kind).unwrap(), &[]);
            let (paragraphs, _) = paragraphs(&themed, &|_| None, &|_| None);
            let run = &paragraphs[0].runs[0];
            (
                run.font_family.clone(),
                run.font_size,
                run.bold,
                run.color.clone(),
                paragraphs[0].align,
            )
        };
        let center = Some(TextAlign::Center);
        assert_eq!(
            drawn(Some("modern"), TextKind::WorksheetTitle),
            (
                Some("Georgia".into()),
                Some(11.0),
                false,
                Some("#000000".into()),
                center
            )
        );
        assert_eq!(
            drawn(Some("modern"), TextKind::DashboardTitle),
            (
                Some("Georgia".into()),
                Some(18.0),
                false,
                Some("#4e79a7".into()),
                center
            )
        );
        assert_eq!(
            drawn(Some("clean"), TextKind::DashboardTitle),
            (
                Some("Trebuchet MS".into()),
                Some(18.0),
                true,
                Some("#555555".into()),
                center
            )
        );
        assert_eq!(
            drawn(Some("clean"), TextKind::WorksheetTitle),
            (
                Some("Trebuchet MS".into()),
                Some(12.0),
                true,
                Some("#555555".into()),
                None
            )
        );
        // A run's own alignment holds over the theme's.
        let mut left = run("Sales");
        left.font_alignment = Some("0".into());
        let themed = apply_theme(
            &FormattedText {
                runs: vec![left],
                references: Vec::new(),
            },
            &theme_text(Some("modern"), TextKind::WorksheetTitle).unwrap(),
            &[],
        );
        let (paragraphs, _) = paragraphs(&themed, &|_| None, &|_| None);
        assert_eq!(paragraphs[0].align, Some(TextAlign::Left));
    }
}
