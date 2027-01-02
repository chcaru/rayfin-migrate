//! Worksheets: shelves, panes, encodings, filters, sorts and analytics.

use rfm_ir::NodeId;
use rfm_ir::workbook::worksheet::{
    Annotation, BoxPlot, Encoding, Pane, ReferenceLine, Shelf, Worksheet,
};
use rfm_ir::workbook::{
    EncodingChannel, MarkClass, ReferenceLineFormula, ReferenceLineScope, kind,
};
use roxmltree::Node;

use super::codes;
use super::cx::{self, Cx};
use super::{fields, shelf, style, text};

/// Reads a `worksheet` element.
pub(crate) fn worksheet<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> Option<Worksheet> {
    cx.take(node);
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let id = cx.unique(NodeId::root(kind::WORKSHEET, &name), node);
    let (title, caption) = layout_options(cx, node);
    let uuid = simple_id(cx, node);

    let mut datasources = Vec::new();
    let mut dependencies = Vec::new();
    let mut aggregate_measures = None;
    let mut filters = Vec::new();
    let mut slices = Vec::new();
    let mut sorts = Vec::new();
    let mut map_sources = Vec::new();
    let mut rows = Shelf {
        text: String::new(),
        expr: None,
        total: None,
        include_empty: None,
    };
    let mut cols = rows.clone();
    let mut panes = Vec::new();
    let mut customization_axis = None;
    let mut show_full_range = Vec::new();
    let mut subtotals = Vec::new();
    let mut annotations = Vec::new();
    let mut forecast = None;
    let mut tooltip_mode = None;
    let mut table_style = Vec::new();

    if let Some(table) = cx.child(node, "table") {
        if let Some(view) = cx.child(table, "view") {
            datasources = fields::datasource_uses(cx, view);
            dependencies = fields::dependencies(cx, view, &id);
            aggregate_measures = cx
                .child(view, "aggregation")
                .and_then(|aggregation| cx.bool(aggregation, "value"));
            filters = fields::filters(cx, view, &id);
            for container in cx.children(view, "slices") {
                slices.extend(fields::column_texts(cx, container));
            }
            sorts = fields::sorts(cx, view, &id);
            for container in cx.children(view, "mapsources") {
                for source in cx.children(container, "mapsource") {
                    map_sources.extend(cx.string(source, "name"));
                }
            }
        }
        rows = self::shelf(cx, table, "rows");
        cols = self::shelf(cx, table, "cols");
        if let Some(container) = cx.child(table, "panes") {
            customization_axis = cx.string(container, "customization-axis");
            for (position, pane) in cx.children(container, "pane").into_iter().enumerate() {
                panes.push(self::pane(cx, pane, &id, position));
            }
        }
        for container in cx.children(table, "show-full-range") {
            show_full_range.extend(fields::column_texts(cx, container));
        }
        for container in cx.children(table, "subtotals") {
            subtotals.extend(fields::column_texts(cx, container));
        }
        for container in cx.children(table, "annotations") {
            for annotation in cx.children(container, "annotation") {
                annotations.push(self::annotation(cx, annotation, &id, annotations.len()));
            }
        }
        forecast = cx
            .child(table, "forecast-specification")
            .map(|forecast| cx.all_attrs(forecast));
        tooltip_mode = cx
            .child(table, "tooltip-style")
            .and_then(|style| cx.string(style, "tooltip-mode"));
        table_style = style::style_child(cx, table);
    } else {
        cx.missing(node, "table");
    }
    Some(Worksheet {
        location: cx.location(node),
        id,
        name,
        uuid,
        title,
        caption,
        datasources,
        dependencies,
        aggregate_measures,
        filters,
        slices,
        sorts,
        map_sources,
        rows,
        cols,
        panes,
        customization_axis,
        show_full_range,
        subtotals,
        annotations,
        forecast,
        tooltip_mode,
        style: table_style,
    })
}

/// Reads `layout-options/title` and `layout-options/caption`.
pub(crate) fn layout_options<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> (
    Option<rfm_ir::workbook::FormattedText>,
    Option<rfm_ir::workbook::FormattedText>,
) {
    let Some(options) = cx.child(node, "layout-options") else {
        return (None, None);
    };
    let title = cx
        .child(options, "title")
        .and_then(|title| text::child(cx, title));
    let caption = cx
        .child(options, "caption")
        .and_then(|caption| text::child(cx, caption));
    (title, caption)
}

/// Reads `simple-id@uuid`.
pub(crate) fn simple_id<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> Option<String> {
    cx.child(node, "simple-id")
        .and_then(|simple_id| cx.string(simple_id, "uuid"))
}

fn shelf<'a, 'input>(cx: &mut Cx<'a, 'input>, table: Node<'a, 'input>, tag: &str) -> Shelf {
    let Some(node) = cx.child(table, tag) else {
        return Shelf {
            text: String::new(),
            expr: None,
            total: None,
            include_empty: None,
        };
    };
    let text = cx::text(node);
    let expr = match shelf::parse(&text, cx.max_depth) {
        Ok(expr) => expr,
        Err(error) => {
            cx.warn(
                codes::SHELF_SYNTAX,
                format!("the {tag} shelf {text:?} does not parse: {}", error.0),
                node,
            );
            None
        }
    };
    let total = cx.bool(node, "total");
    let include_empty = cx.bool(node, "include-empty");
    Shelf {
        text,
        expr,
        total,
        include_empty,
    }
}

fn pane<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    worksheet: &NodeId,
    position: usize,
) -> Pane {
    cx.take(node);
    let pane_id = cx.string(node, "id");
    let id = cx.unique(
        worksheet.child(kind::PANE, &(position + 1).to_string()),
        node,
    );
    let mark = match cx.child(node, "mark") {
        Some(mark) => cx
            .vocab(mark, "class", MarkClass::from_xml, MarkClass::is_unknown)
            .unwrap_or_else(|| {
                cx.missing(mark, "class");
                MarkClass::Unknown(String::new())
            }),
        None => {
            cx.missing(node, "mark");
            MarkClass::Unknown(String::new())
        }
    };
    let breakdown = cx
        .child(node, "view")
        .and_then(|view| cx.child(view, "breakdown"))
        .and_then(|breakdown| cx.string(breakdown, "value"));
    let mut encodings = Vec::new();
    for container in cx.children(node, "encodings") {
        for (index, encoding) in cx::elements(container).enumerate() {
            cx.take(encoding);
            let channel = EncodingChannel::from_xml(cx::local(encoding));
            if channel.is_unknown() {
                cx.warn(
                    codes::UNKNOWN_VALUE,
                    format!("encoding channel <{}> is not known", cx::local(encoding)),
                    encoding,
                );
            }
            let Some(field) = fields::field_attr(cx, encoding, "column") else {
                if cx.attr(encoding, "column").is_none() {
                    cx.missing(encoding, "column");
                }
                continue;
            };
            let id = cx.unique(
                id.child(
                    kind::ENCODING,
                    &format!("{}/{}", channel.as_xml(), index + 1),
                ),
                encoding,
            );
            encodings.push(Encoding {
                location: cx.location(encoding),
                id,
                channel,
                field,
            });
        }
    }
    let label_data = cx
        .children(node, "label-data")
        .into_iter()
        .filter_map(|label| fields::field_attr(cx, label, "column"))
        .collect();
    let label = cx
        .child(node, "customized-label")
        .and_then(|label| text::child(cx, label));
    let (tooltip, tooltip_show_buttons) = match cx.child(node, "customized-tooltip") {
        Some(tooltip) => (text::child(cx, tooltip), cx.bool(tooltip, "show-buttons")),
        None => (None, None),
    };
    let reference_lines = cx
        .children(node, "reference-line")
        .into_iter()
        .enumerate()
        .map(|(index, line)| reference_line(cx, line, &id, index))
        .collect();
    let mark_sizing = cx
        .child(node, "mark-sizing")
        .map(|sizing| cx.all_attrs(sizing));
    let drop_lines = cx
        .child(node, "dropline")
        .map(|drop_line| cx.all_attrs(drop_line));
    let trend_line = cx
        .child(node, "trend-line")
        .map(|trend_line| cx.all_attrs(trend_line));
    let style = style::style_child(cx, node);
    Pane {
        location: cx.location(node),
        id,
        pane_id,
        x_axis: fields::field_attr(cx, node, "x-axis-name"),
        x_index: cx.string(node, "x-index"),
        y_axis: fields::field_attr(cx, node, "y-axis-name"),
        y_index: cx.string(node, "y-index"),
        selection_relaxation: cx.string(node, "selection-relaxation-option"),
        generated_title: cx.string(node, "generated-title"),
        mark,
        mark_sizing,
        breakdown,
        encodings,
        label_data,
        label,
        tooltip,
        tooltip_show_buttons,
        reference_lines,
        drop_lines,
        trend_line,
        style,
    }
}

fn reference_line<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    pane: &NodeId,
    index: usize,
) -> ReferenceLine {
    cx.take(node);
    let id = cx.unique(
        pane.child(kind::REFERENCE_LINE, &(index + 1).to_string()),
        node,
    );
    ReferenceLine {
        location: cx.location(node),
        id,
        line_id: cx.string(node, "id"),
        formula: cx.vocab(
            node,
            "formula",
            ReferenceLineFormula::from_xml,
            ReferenceLineFormula::is_unknown,
        ),
        box_plot: box_plot(cx, node),
        scope: cx.vocab(
            node,
            "scope",
            ReferenceLineScope::from_xml,
            ReferenceLineScope::is_unknown,
        ),
        axis: fields::field_attr(cx, node, "axis-column"),
        value_field: fields::field_attr(cx, node, "value-column"),
        value: cx.string(node, "value"),
        paired_id: cx.string(node, "paired-id"),
        label_type: cx.string(node, "label-type"),
        tooltip_type: cx.string(node, "tooltip-type"),
        tooltip: cx.string(node, "tooltip"),
        probability: cx.string(node, "probability"),
        symmetric: cx.bool(node, "symmetric"),
        z_order: cx.string(node, "z-order"),
        instant_analytics: cx.bool(node, "enable-instant-analytics"),
    }
}

/// The box plot a `reference-line` element stands for: either attribute, with any value, makes it
/// one.
fn box_plot<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>) -> Option<BoxPlot> {
    let whisker_type = cx.string(node, "boxplot-whisker-type");
    let mark_exclusion = cx.string(node, "boxplot-mark-exclusion");
    (whisker_type.is_some() || mark_exclusion.is_some()).then_some(BoxPlot {
        whisker_type,
        mark_exclusion,
    })
}

fn annotation<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    worksheet: &NodeId,
    index: usize,
) -> Annotation {
    cx.take(node);
    let id = cx.unique(
        worksheet.child(kind::ANNOTATION, &(index + 1).to_string()),
        node,
    );
    let body = cx
        .child(node, "body")
        .and_then(|body| Some((cx.string(body, "x")?, cx.string(body, "y")?)));
    let text = text::child(cx, node);
    let point = cx.child(node, "point").map(|point| cx.generic(point, 0));
    Annotation {
        location: cx.location(node),
        id,
        class: cx.string(node, "class"),
        annotation_id: cx.string(node, "id"),
        mark_position: cx.string(node, "mark-position"),
        pullback: cx.string(node, "pullback"),
        text_width: cx.string(node, "text-width"),
        body,
        text,
        point,
    }
}
