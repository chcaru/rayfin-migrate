//! Formatted text: runs and the references embedded in them.

use rfm_ir::workbook::text::{
    FormattedText, TextReference, TextReferenceTarget, TextRun, field_reference_at,
};
use roxmltree::Node;

use super::cx::{self, Cx};

/// Reads the `formatted-text` child of `parent`, if any.
pub(crate) fn child<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
) -> Option<FormattedText> {
    let node = cx.child(parent, "formatted-text")?;
    Some(formatted_text(cx, node))
}

/// Reads a `formatted-text` element.
pub(crate) fn formatted_text<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> FormattedText {
    cx.take(node);
    let runs: Vec<TextRun> = cx
        .children(node, "run")
        .into_iter()
        .map(|run| TextRun {
            text: cx::text(run),
            bold: cx.bool(run, "bold"),
            italic: cx.bool(run, "italic"),
            underline: cx.bool(run, "underline"),
            font_name: cx.string(run, "fontname"),
            font_size: cx.string(run, "fontsize"),
            font_color: cx.string(run, "fontcolor"),
            font_alignment: cx.string(run, "fontalignment"),
            hyperlink: cx.string(run, "hyperlink"),
            auto_url: cx.bool(run, "auto-url"),
        })
        .collect();
    let references = references(&runs);
    FormattedText { runs, references }
}

/// Finds `<...>` references in the concatenated text of the runs.
///
/// `<` followed by a bracketed reference list and `>` is a field; `<` followed by non-empty text
/// that does not start with whitespace and holds no `<`, `>` or line break, then `>`, is a
/// placeholder (`<Sheet Name>`); any other `<` is literal text.
pub(crate) fn references(runs: &[TextRun]) -> Vec<TextReference> {
    let mut text = String::new();
    let mut run_ends = Vec::with_capacity(runs.len());
    for run in runs {
        text.push_str(&run.text);
        run_ends.push(text.len());
    }
    let run_at = |offset: usize| run_ends.partition_point(|&end| end <= offset);
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(found) = text.get(i..).and_then(|rest| rest.find('<')) {
        let start = i + found;
        let target = reference_at(&text, bytes, start);
        match target {
            Some((target, end)) => {
                out.push(TextReference {
                    target,
                    start,
                    end,
                    first_run: run_at(start),
                    last_run: run_at(end - 1),
                });
                i = end;
            }
            None => i = start + 1,
        }
    }
    out
}

fn reference_at(text: &str, bytes: &[u8], start: usize) -> Option<(TextReferenceTarget, usize)> {
    if bytes.get(start + 1) == Some(&b'[') {
        let (field, end) = field_reference_at(text, start)?;
        return Some((TextReferenceTarget::Field { field }, end));
    }
    let body_start = start + 1;
    let rest = text.get(body_start..)?;
    let close = rest.find(['>', '<', '\n', '\r'])?;
    let name = rest.get(..close)?;
    if !rest[close..].starts_with('>') || name.is_empty() || name.starts_with(char::is_whitespace) {
        return None;
    }
    let name = name.to_owned();
    Some((
        TextReferenceTarget::Placeholder { name },
        body_start + close + 1,
    ))
}

#[cfg(test)]
mod tests {
    use rfm_ir::workbook::FieldRef;

    use super::*;

    fn run(text: &str) -> TextRun {
        TextRun {
            text: text.to_owned(),
            bold: None,
            italic: None,
            underline: None,
            font_name: None,
            font_size: None,
            font_color: None,
            font_alignment: None,
            hyperlink: None,
            auto_url: None,
        }
    }

    #[test]
    fn finds_fields_and_placeholders_across_runs() {
        let runs = [
            run("Sales: <[ds].[sum:"),
            run("Sales:qk]>"),
            run(" on <Sheet Name>"),
        ];
        let found = references(&runs);
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0].target,
            TextReferenceTarget::Field {
                field: FieldRef::new(Some("ds"), "[sum:Sales:qk]")
            }
        );
        assert_eq!((found[0].first_run, found[0].last_run), (0, 1));
        assert_eq!(
            found[1].target,
            TextReferenceTarget::Placeholder {
                name: "Sheet Name".to_owned()
            }
        );
        let text: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(&text[found[1].start..found[1].end], "<Sheet Name>");
    }

    #[test]
    fn a_field_name_with_angle_brackets_is_read_undoubled() {
        let runs = [run("Growth: <[ds].[usr:Change 3-->>4:qk]> of <Sheet Name>")];
        let found = references(&runs);
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0].target,
            TextReferenceTarget::Field {
                field: FieldRef::new(Some("ds"), "[usr:Change 3-->4:qk]")
            }
        );
        assert_eq!(&runs[0].text[found[0].end..found[1].start], " of ");
    }

    #[test]
    fn stray_angle_brackets_are_literal() {
        assert!(references(&[run("a < b and c > d")]).is_empty());
        assert!(references(&[run("x <> y"), run("<[unterminated")]).is_empty());
        assert!(references(&[run("<\n>")]).is_empty());
    }
}
