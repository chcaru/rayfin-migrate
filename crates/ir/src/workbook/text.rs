//! Formatted text: titles, captions, tooltips, labels, text zones and annotations.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::FieldRef;

/// Formatted text (`<formatted-text>`): runs of text with font attributes, and the references
/// embedded in the text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormattedText {
    /// Runs, in document order, verbatim (including the `Æ` character Tableau uses as a
    /// paragraph mark and the line breaks).
    pub runs: Vec<TextRun>,
    /// References embedded in the text (`<[ds].[field]>`, `<Sheet Name>` and the like), in
    /// order. They are found in the concatenation of the runs, because Tableau may split a
    /// reference across runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<TextReference>,
}

impl FormattedText {
    /// The text of all runs, concatenated.
    #[must_use]
    pub fn plain_text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }
}

/// The field reference written at byte `start` of formatted text, if one is: `<`, a bracketed
/// list such as `[ds].[sum:Sales:qk]`, and `>`; with the offset just after the `>`.
///
/// Inside the reference Tableau writes each `<` and `>` of a name twice (`[Sales >> 0]` names the
/// field `[Sales > 0]`), and each `]` twice as everywhere a name is bracketed.
#[must_use]
pub fn field_reference_at(text: &str, start: usize) -> Option<(FieldRef, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'<') {
        return None;
    }
    let body = start + 1;
    let end = bracketed_end(bytes, body)?;
    if bytes.get(end) != Some(&b'>') {
        return None;
    }
    let written = text.get(body..end)?;
    let field = FieldRef::parse(&written.replace(">>", ">").replace("<<", "<"))?;
    Some((field, end + 1))
}

/// The end of a bracketed list `[a].[b]` starting at `start`.
fn bracketed_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    loop {
        if bytes.get(i) != Some(&b'[') {
            return None;
        }
        i += 1;
        loop {
            match bytes.get(i)? {
                b']' if bytes.get(i + 1) == Some(&b']') => i += 2,
                b']' => {
                    i += 1;
                    break;
                }
                _ => i += 1,
            }
        }
        if bytes.get(i) == Some(&b'.') {
            i += 1;
        } else {
            return Some(i);
        }
    }
}

/// A run of formatted text (`<run>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRun {
    /// The text, verbatim.
    pub text: String,
    /// `bold`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    /// `italic`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    /// `underline`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline: Option<bool>,
    /// Font family (`fontname`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_name: Option<String>,
    /// Font size in points (`fontsize`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<String>,
    /// Color (`fontcolor`), for example `#333333`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_color: Option<String>,
    /// Alignment (`fontalignment`): `0` left, `1` center, `2` right.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_alignment: Option<String>,
    /// Link target (`hyperlink`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hyperlink: Option<String>,
    /// Whether URLs in the text become links (`auto-url`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_url: Option<bool>,
}

/// A reference embedded in formatted text, between `<` and `>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextReference {
    /// What is referenced.
    pub target: TextReferenceTarget,
    /// Byte offset of the `<` in [`FormattedText::plain_text`].
    pub start: usize,
    /// Byte offset just after the `>` in [`FormattedText::plain_text`].
    pub end: usize,
    /// Index of the run that holds the `<`.
    pub first_run: usize,
    /// Index of the run that holds the `>`.
    pub last_run: usize,
}

/// The target of a [`TextReference`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum TextReferenceTarget {
    /// A field or parameter: `<[ds].[sum:Sales:qk]>` or `<[Parameters].[P1]>`.
    Field {
        /// The field.
        field: FieldRef,
    },
    /// A placeholder Tableau fills in: `<Sheet Name>`, `<Page Name>`, `<Full Name>` and the
    /// like, by name as written.
    Placeholder {
        /// The placeholder name, for example `Sheet Name`.
        name: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_reads_doubled_angle_brackets_as_one() {
        let text =
            "Growth: <[ds].[usr:Change 3-->>4:qk]>, <[ds].[usr:Sales << 0:qk]> and <[ds].[x]]y]>";
        let first = text.find('<').unwrap();
        let (field, end) = field_reference_at(text, first).unwrap();
        assert_eq!(field, FieldRef::new(Some("ds"), "[usr:Change 3-->4:qk]"));
        assert_eq!(&text[end..end + 2], ", ");
        let second = end + 2;
        let (field, end) = field_reference_at(text, second).unwrap();
        assert_eq!(field, FieldRef::new(Some("ds"), "[usr:Sales < 0:qk]"));
        let third = text[end..].find('<').unwrap() + end;
        let (field, end) = field_reference_at(text, third).unwrap();
        assert_eq!(field, FieldRef::new(Some("ds"), "[x]]y]"));
        assert_eq!(end, text.len());
    }

    #[test]
    fn anything_else_is_no_field_reference() {
        assert!(field_reference_at("<Sheet Name>", 0).is_none());
        assert!(field_reference_at("<[unterminated", 0).is_none());
        assert!(field_reference_at("<[a] b>", 0).is_none());
        assert!(field_reference_at("x <[a]>", 0).is_none());
    }
}
