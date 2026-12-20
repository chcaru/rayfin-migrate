//! Style rules, formats, encodings and color palettes (generic, see `rfm_ir::workbook::style`).

use rfm_ir::workbook::KeyValue;
use rfm_ir::workbook::style::{
    ColorPalette, EncodingMap, Format, StyleEncoding, StyleRule, StyleTheme, WorkbookStyle,
};
use roxmltree::Node;

use super::cx::{self, Cx};
use super::text;

/// Reads the style rules of the `style` child of `parent`.
pub(crate) fn style_child<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
) -> Vec<StyleRule> {
    let mut rules = Vec::new();
    for style in cx.children(parent, "style") {
        rules.extend(style_rules(cx, style));
    }
    rules
}

/// Reads the `style-rule` children of a `style` element.
pub(crate) fn style_rules<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    style: Node<'a, 'input>,
) -> Vec<StyleRule> {
    cx.take(style);
    cx.children(style, "style-rule")
        .into_iter()
        .map(|rule| StyleRule {
            element: cx.string(rule, "element").unwrap_or_default(),
            formats: formats(cx, rule),
            encodings: cx
                .children(rule, "encoding")
                .into_iter()
                .map(|encoding| style_encoding(cx, encoding))
                .collect(),
        })
        .collect()
}

/// Reads the `format` children of an element.
pub(crate) fn formats<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
) -> Vec<Format> {
    cx.children(parent, "format")
        .into_iter()
        .map(|format| Format {
            attr: cx.string(format, "attr").unwrap_or_default(),
            value: cx.string(format, "value"),
            field: cx.string(format, "field"),
            scope: cx.string(format, "scope"),
            class: cx.string(format, "class"),
            data_class: cx.string(format, "data-class"),
            format_id: cx.string(format, "id"),
            text: text::child(cx, format),
        })
        .collect()
}

fn style_encoding<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>) -> StyleEncoding {
    let attributes = cx.all_attrs(node);
    let mut maps = Vec::new();
    for child in cx::elements(node) {
        let priority = match cx::local(child) {
            "map" => false,
            "map-pri" => true,
            _ => continue,
        };
        cx.take(child);
        let buckets = cx.child_texts(child, "bucket");
        let multi_buckets = cx
            .children(child, "multibucket")
            .into_iter()
            .map(|multi| cx.child_texts(multi, "bucket"))
            .collect();
        maps.push(EncodingMap {
            to: cx.string(child, "to").unwrap_or_default(),
            priority,
            buckets,
            multi_buckets,
        });
    }
    let palette = cx
        .child(node, "color-palette")
        .map(|palette| color_palette(cx, palette));
    StyleEncoding {
        attributes,
        maps,
        palette,
    }
}

/// Reads a `color-palette` element.
pub(crate) fn color_palette<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> ColorPalette {
    cx.take(node);
    ColorPalette {
        name: cx.string(node, "name"),
        palette_type: cx.string(node, "type"),
        custom: cx.bool(node, "custom"),
        colors: cx.child_texts(node, "color"),
    }
}

/// Reads the workbook-level style: `style`, `style-theme` and `preferences`.
pub(crate) fn workbook_style<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    workbook: Node<'a, 'input>,
) -> WorkbookStyle {
    let rules = style_child(cx, workbook);
    let theme = cx.child(workbook, "style-theme").map(|theme| StyleTheme {
        name: cx.string(theme, "name"),
        value: cx.string(theme, "value"),
    });
    let mut color_palettes = Vec::new();
    let mut preferences = Vec::new();
    for node in cx.children(workbook, "preferences") {
        color_palettes.extend(
            cx.children(node, "color-palette")
                .into_iter()
                .map(|palette| color_palette(cx, palette)),
        );
        for preference in cx.children(node, "preference") {
            preferences.push(KeyValue {
                key: cx.string(preference, "name").unwrap_or_default(),
                value: cx.string(preference, "value").unwrap_or_default(),
            });
        }
    }
    WorkbookStyle {
        rules,
        theme,
        color_palettes,
        preferences,
    }
}
