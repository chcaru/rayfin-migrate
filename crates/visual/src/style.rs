//! Reading the style rules that carry chart settings: axis encodings, formats and the colour,
//! shape and size encodings of marks.

use std::collections::BTreeMap;

use rfm_ir::semantic::Field;
use rfm_ir::visual::{LineFormat, ShelfKind};
use rfm_ir::workbook::style::{Format, StyleEncoding, StyleRule};
use rfm_ir::workbook::text::FormattedText;
use rfm_ir::workbook::worksheet::Pane;
use rfm_ir::workbook::{FieldRef, Workbook, Worksheet};

/// A Measure Values member's worksheet format, falling back to the data source's column format.
#[must_use]
pub fn measure_member_format(
    workbook: &Workbook,
    worksheet: &Worksheet,
    reference: &FieldRef,
    field: Option<&Field>,
) -> Option<String> {
    field_format(&worksheet.style, "cell", "text-format", &reference.to_xml())
        .or_else(|| crate::context::column_format(workbook, field?))
}

/// The worksheet's authored cell format on Measure Values itself, excluding Automatic and totals.
#[must_use]
pub fn measure_values_cell_format(worksheet: &Worksheet, reference: &str) -> Option<String> {
    field_format(&worksheet.style, "cell", "text-format", reference).filter(|format| format != "N")
}

/// Formats of the rules with the given element.
pub(crate) fn formats<'a>(
    rules: &'a [StyleRule],
    element: &'a str,
) -> impl Iterator<Item = &'a Format> + 'a {
    rules
        .iter()
        .filter(move |rule| rule.element == element)
        .flat_map(|rule| rule.formats.iter())
}

/// Encodings of the rules with the given element.
pub(crate) fn encodings<'a>(
    rules: &'a [StyleRule],
    element: &'a str,
) -> impl Iterator<Item = &'a StyleEncoding> + 'a {
    rules
        .iter()
        .filter(move |rule| rule.element == element)
        .flat_map(|rule| rule.encodings.iter())
}

/// The value of a pane's `mark` format without a field, as written.
pub(crate) fn pane_mark(pane: &Pane, attr: &str) -> Option<String> {
    formats(&pane.style, "mark")
        .filter(|format| format.attr == attr && format.field.is_none())
        .find_map(|format| format.value.clone())
}

/// The scope name Tableau writes for a shelf.
pub(crate) const fn scope_name(shelf: ShelfKind) -> &'static str {
    match shelf {
        ShelfKind::Rows => "rows",
        ShelfKind::Columns => "cols",
    }
}

/// Whether an axis format or encoding addresses the axis of `field` (full reference), at the
/// given occurrence on the shelf.
pub(crate) fn addresses_axis(
    field: Option<&str>,
    scope: Option<&str>,
    class: Option<&str>,
    shelf: ShelfKind,
    reference: &str,
    occurrence: u32,
) -> bool {
    field == Some(reference)
        && scope.is_none_or(|scope| scope == scope_name(shelf))
        && class.map_or(0, |class| class.parse::<u32>().unwrap_or(u32::MAX)) == occurrence
}

/// The attributes of every `space` encoding of the worksheet's axis rules for one axis, merged
/// in document order.
pub(crate) fn axis_attributes(
    rules: &[StyleRule],
    shelf: ShelfKind,
    reference: &str,
    occurrence: u32,
) -> BTreeMap<String, String> {
    let mut merged = BTreeMap::new();
    for encoding in encodings(rules, "axis") {
        let attrs = &encoding.attributes;
        if addresses_axis(
            attrs.get("field").map(String::as_str),
            attrs.get("scope").map(String::as_str),
            attrs.get("class").map(String::as_str),
            shelf,
            reference,
            occurrence,
        ) {
            merged.extend(attrs.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    merged
}

/// The value of an axis format for one axis: the value as written, or the formatted text.
pub(crate) fn axis_format(
    rules: &[StyleRule],
    attr: &str,
    shelf: ShelfKind,
    reference: &str,
    occurrence: u32,
) -> Option<String> {
    formats(rules, "axis")
        .filter(|format| format.attr == attr)
        .filter(|format| {
            addresses_axis(
                format.field.as_deref(),
                format.scope.as_deref(),
                format.class.as_deref(),
                shelf,
                reference,
                occurrence,
            )
        })
        .find_map(format_value)
}

/// How the worksheet formats one line of an axis, from the formats of `element`: its color
/// (`color_attr`) and, with `visibility`, its `line-visibility`, `line-pattern-only` and
/// `stroke-size` (0 hides it, otherwise its width).
/// Of the formats that address the axis, one naming its field wins over one naming its shelf,
/// which wins over one for the whole worksheet; the last in document order among equals. `None`
/// where nothing is set.
pub(crate) fn axis_line(
    rules: &[StyleRule],
    element: &str,
    color_attr: &str,
    visibility: bool,
    shelf: ShelfKind,
    reference: &str,
    occurrence: u32,
) -> Option<LineFormat> {
    let value = |attr: &str| {
        formats(rules, element)
            .filter(|format| format.attr == attr)
            .filter_map(|format| {
                let rank = match (format.field.as_deref(), format.scope.as_deref()) {
                    (Some(_), _) => addresses_axis(
                        format.field.as_deref(),
                        format.scope.as_deref(),
                        format.class.as_deref(),
                        shelf,
                        reference,
                        occurrence,
                    )
                    .then_some(2),
                    (None, Some(scope)) => (scope == scope_name(shelf)).then_some(1),
                    (None, None) => Some(0),
                };
                Some((rank?, format.value.clone()?))
            })
            .reduce(|best, next| if next.0 >= best.0 { next } else { best })
            .map(|(_, value)| value)
    };
    let color = value(color_attr);
    let shown = if visibility {
        value("line-visibility")
    } else {
        None
    };
    let size = if visibility {
        value("stroke-size")
    } else {
        None
    };
    let pattern = if visibility {
        value("line-pattern-only")
    } else {
        None
    };
    if shown.as_deref() == Some("off") || size.as_deref() == Some("0") {
        return Some(LineFormat::Hidden);
    }
    let color = match color {
        // `#rrggbbaa`: fully transparent is not drawn; otherwise the color without its alpha.
        Some(c) if c.len() == 9 && c.starts_with('#') => {
            if c[7..].eq_ignore_ascii_case("00") {
                return Some(LineFormat::Hidden);
            }
            Some(c[..7].to_ascii_lowercase())
        }
        Some(c) => Some(c.to_ascii_lowercase()),
        None => None,
    };
    let width = size
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|w| *w != 1);
    // A pattern or width alone does not establish that the line is drawn: it styles one that is.
    (color.is_some() || shown.is_some()).then_some(LineFormat::Drawn {
        color,
        pattern,
        width,
    })
}

/// A format's value as written, or the plain text of its formatted text.
pub(crate) fn format_value(format: &Format) -> Option<String> {
    format
        .text
        .as_ref()
        .map(plain)
        .or_else(|| format.value.clone())
}

/// The value of a format of `element` for a field (full reference), as written. A format of a
/// data class (`total`, `subtotal`) is the totals' only, not the marks'. An empty number format
/// (`text-format` set back to Automatic) sets none: Tableau writes the field in its automatic
/// format, not as blank text.
pub(crate) fn field_format(
    rules: &[StyleRule],
    element: &str,
    attr: &str,
    reference: &str,
) -> Option<String> {
    formats(rules, element)
        .filter(|format| {
            format.attr == attr
                && format.field.as_deref() == Some(reference)
                && format.data_class.is_none()
        })
        .find_map(format_value)
        .filter(|value| !(attr == "text-format" && value.is_empty()))
}

/// Plain text without Tableau's paragraph marks.
pub(crate) fn plain(text: &FormattedText) -> String {
    strip_paragraph_marks(&text.plain_text())
}

/// Removes the `Æ` Tableau writes before each line break.
pub(crate) fn strip_paragraph_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == 'Æ' && matches!(chars.peek(), Some('\n' | '\r') | None) {
            continue;
        }
        out.push(c);
    }
    out
}
