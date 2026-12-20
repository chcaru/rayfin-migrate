//! Text templates: titles, labels and tooltips with their field references resolved.

use rfm_ir::visual::{Feature, TemplatePart, TextStyle, TextTemplate};
use rfm_ir::workbook::text::{FormattedText, TextReferenceTarget, TextRun};
use rfm_ir::{Diagnostic, NodeId, SupportLevel};

use crate::codes;
use crate::context::Cx;
use crate::style::strip_paragraph_marks;

fn run_style(run: &TextRun) -> TextStyle {
    TextStyle {
        bold: run.bold,
        italic: run.italic,
        underline: run.underline,
        font_name: run.font_name.clone(),
        font_size: run.font_size.clone(),
        color: run.font_color.clone(),
        alignment: run.font_alignment.clone(),
    }
}

/// The template of formatted text. A field reference that does not resolve is kept as literal
/// text and reported against `feature`.
pub(crate) fn template(
    cx: &mut Cx<'_>,
    text: &FormattedText,
    feature: Feature,
    node: &NodeId,
) -> TextTemplate {
    let plain = text.plain_text();
    let mut bounds = Vec::with_capacity(text.runs.len());
    let mut offset = 0;
    for run in &text.runs {
        bounds.push((offset, offset + run.text.len()));
        offset += run.text.len();
    }
    let mut parts = Vec::new();
    let mut cursor = 0;
    let mut references: Vec<_> = text.references.iter().collect();
    references.sort_by_key(|r| r.start);
    for reference in references {
        if reference.start < cursor || reference.end > plain.len() {
            continue;
        }
        literal(&mut parts, text, &bounds, &plain, cursor, reference.start);
        let style = text
            .runs
            .get(reference.first_run)
            .map(run_style)
            .unwrap_or_default();
        match &reference.target {
            TextReferenceTarget::Field { field } => match cx.lookup(field) {
                Some(found) => parts.push(TemplatePart::Field {
                    field: found,
                    style,
                }),
                None => {
                    cx.report(
                        feature,
                        SupportLevel::Approximate,
                        Diagnostic::warning(
                            codes::UNRESOLVED_TEMPLATE_FIELD,
                            format!(
                                "field {} in the text does not resolve and is kept as text",
                                field.to_xml()
                            ),
                        )
                        .with_node(node.clone()),
                    );
                    push_text(
                        &mut parts,
                        plain
                            .get(reference.start..reference.end)
                            .unwrap_or_default(),
                        style,
                    );
                }
            },
            TextReferenceTarget::Placeholder { name } => parts.push(TemplatePart::Placeholder {
                name: name.clone(),
                style,
            }),
        }
        cursor = reference.end;
    }
    literal(&mut parts, text, &bounds, &plain, cursor, plain.len());
    TextTemplate { parts }
}

/// Pushes the literal text between two byte offsets, one part per run it spans.
fn literal(
    parts: &mut Vec<TemplatePart>,
    text: &FormattedText,
    bounds: &[(usize, usize)],
    plain: &str,
    from: usize,
    to: usize,
) {
    for (run, &(start, end)) in text.runs.iter().zip(bounds) {
        let (start, end) = (start.max(from), end.min(to));
        if start >= end {
            continue;
        }
        if let Some(slice) = plain.get(start..end) {
            push_text(parts, slice, run_style(run));
        }
    }
}

fn push_text(parts: &mut Vec<TemplatePart>, text: &str, style: TextStyle) {
    // `Æ` followed only by whitespace is Tableau's literal whitespace: the whitespace alone.
    let text = match text.strip_prefix('Æ') {
        Some(rest) if !rest.is_empty() && rest.chars().all(char::is_whitespace) => rest,
        _ => text,
    };
    let text = strip_paragraph_marks(text);
    if text.is_empty() {
        return;
    }
    if let Some(TemplatePart::Text {
        text: previous,
        style: previous_style,
    }) = parts.last_mut()
        && *previous_style == style
    {
        previous.push_str(&text);
        return;
    }
    parts.push(TemplatePart::Text { text, style });
}
