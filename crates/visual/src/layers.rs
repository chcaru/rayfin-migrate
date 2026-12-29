//! Layers: one per marks card, with mark type, channels, detail, stacking, labels, tooltips and
//! colour, shape and size assignments.

use rfm_ir::oracle::VisualSpecification;
use rfm_ir::semantic::{FieldKind, ViewRole};
use rfm_ir::visual::{
    Channel, ChannelBinding, ColorCombination, ColorPlan, ColorScheme, CombinationAssignment,
    Feature, FieldUse, LabelMarks, LabelPlan, LabelScope, LabelSide, LabelStyle, Layer, LayerAxis,
    MarkSource, MarkType, MemberAssignment, ShapePlan, ShelfKind, SizePlan, SizeScale, Stacking,
    StackingSource, TooltipPlan, ValueFormat,
};
use rfm_ir::workbook::style::{EncodingMap, StyleEncoding, StyleRule};
use rfm_ir::workbook::worksheet::Pane;
use rfm_ir::workbook::{EncodingChannel, FieldRef, MarkClass};
use rfm_ir::{Diagnostic, DiagnosticCode, NodeId, SupportLevel};

use crate::codes;
use crate::context::Cx;
use crate::infer::infer;
use crate::report;
use crate::style;
use crate::table::Table;
use crate::text::template;

const FIELD_SCOPED_LABEL_FONT: DiagnosticCode = DiagnosticCode::from_static("VIS0702");
const LABEL_MARKS: DiagnosticCode = DiagnosticCode::from_static("VIS0703");
const LABEL_SIDE: DiagnosticCode = DiagnosticCode::from_static("VIS0704");

/// Plans every marks card of the worksheet.
pub(crate) fn plan_layers(
    cx: &mut Cx<'_>,
    table: &Table,
    report: Option<&VisualSpecification>,
) -> Vec<Layer> {
    let ws = cx.ws;
    cx.use_feature(Feature::Marks);
    report_field_label_font(cx, &ws.style, &ws.id);
    let reported = report.filter(|r| r.marks.len() == ws.panes.len());
    if report.is_some()
        && reported.is_none()
        && ws.panes.iter().any(|p| p.mark == MarkClass::Automatic)
    {
        cx.report(
            Feature::Marks,
            SupportLevel::Approximate,
            Diagnostic::warning(
                codes::REPORT_CARD_COUNT,
                format!(
                    "the report has {} marks cards and the workbook {}; automatic marks are \
                     inferred",
                    report.map_or(0, |r| r.marks.len()),
                    ws.panes.len()
                ),
            )
            .with_node(ws.id.clone()),
        );
    }
    let mut layers = Vec::with_capacity(ws.panes.len());
    for (index, pane) in ws.panes.iter().enumerate() {
        let reported_type = reported
            .and_then(|r| r.marks.get(index))
            .map(|m| m.primitive_type.as_str());
        layers.push(plan_layer(cx, table, index, pane, reported_type));
    }
    layers
}

fn plan_layer(
    cx: &mut Cx<'_>,
    table: &Table,
    index: usize,
    pane: &Pane,
    reported: Option<&str>,
) -> Layer {
    let ws = cx.ws;
    let axis = layer_axis(cx, table, pane);
    let channels = channels(cx, pane);
    let inferred = infer(cx, table, axis.as_ref(), &channels);
    let (mark, mark_source, inferred_mark) = resolve_mark(cx, pane, &pane.id, inferred, reported);

    let mut detail: Vec<NodeId> = Vec::new();
    let dimensions = table
        .all()
        .map(|e| &e.field)
        .chain(channels.iter().map(|c| &c.field))
        .filter(|f| f.role == ViewRole::Dimension);
    for field in dimensions {
        if !detail.contains(&field.instance) {
            detail.push(field.instance.clone());
        }
    }

    let stacking = stacking(cx, table, pane, mark, axis.as_ref(), &channels);

    let labels_on = style::pane_mark(pane, "mark-labels-show").as_deref() == Some("true");
    // Tableau draws these only while a mark is selected or highlighted.
    let on_demand = (labels_on && mark != MarkType::Text)
        .then(|| style::pane_mark(pane, "mark-labels-mode"))
        .flatten()
        .and_then(|mode| match mode.as_str() {
            "selection" => Some("selected"),
            "highlight" => Some("highlighted"),
            _ => None,
        });
    let labels_shown = mark == MarkType::Text || (labels_on && on_demand.is_none());
    report_field_label_font(cx, &pane.style, &pane.id);
    let label_template = pane
        .label
        .as_ref()
        .map(|text| template(cx, text, Feature::Labels, &pane.id));
    let label = LabelPlan {
        shown: labels_shown,
        template: label_template,
        color: label_color(&ws.style, pane, mark),
        style: labels_shown.then(|| label_style(&ws.style, pane)).flatten(),
        marks: (labels_shown && mark != MarkType::Text)
            .then(|| label_marks(cx, table, pane, &channels))
            .flatten(),
        side: (labels_shown && matches!(mark, MarkType::Circle | MarkType::Shape))
            .then(|| label_side(cx, table, pane))
            .flatten(),
    };
    if label.shown || label.template.is_some() {
        cx.use_feature(Feature::Labels);
    }
    if let Some(which) = on_demand {
        let what = format!("labels on the {which} marks are not carried: the card draws no labels");
        cx.report(
            Feature::Labels,
            SupportLevel::Approximate,
            Diagnostic::info(LABEL_MARKS, what).with_node(pane.id.clone()),
        );
    }

    let tooltip = if ws.tooltip_mode.as_deref() == Some("none") {
        Some(TooltipPlan {
            shown: false,
            template: None,
        })
    } else {
        pane.tooltip.as_ref().map(|text| TooltipPlan {
            shown: true,
            template: Some(template(cx, text, Feature::Tooltips, &pane.id)),
        })
    };
    if tooltip.is_some() {
        cx.use_feature(Feature::Tooltips);
    }

    let color = color(cx, pane, &channels);
    let shape = shape(cx, pane, &channels);
    let size = size(cx, pane, &channels);
    let value_formats = value_formats(cx, table, pane, &channels);

    if pane.drop_lines.is_some() {
        left_out(
            cx,
            Feature::DropLines,
            codes::DROP_LINES,
            "drop lines",
            &pane.id,
        );
    }
    if pane.trend_line.is_some() {
        left_out(
            cx,
            Feature::TrendLines,
            codes::TREND_LINE,
            "a trend line",
            &pane.id,
        );
    }

    Layer {
        index: u32::try_from(index).unwrap_or(u32::MAX),
        pane: pane.id.clone(),
        axis,
        mark,
        mark_source,
        inferred_mark,
        channels,
        detail,
        stacking,
        label,
        tooltip,
        color,
        shape,
        size,
        value_formats,
        markers: style::pane_mark(pane, "mark-markers-mode"),
        border: (style::pane_mark(pane, "has-stroke").as_deref() == Some("true"))
            .then(|| style::pane_mark(pane, "stroke-color"))
            .flatten(),
    }
}

/// Which marks a shown label is drawn on, from the pane's "Marks to label"; `None` where every
/// mark is labelled. A choice the plan does not reproduce is reported, and every mark is labelled.
fn label_marks(
    cx: &mut Cx<'_>,
    table: &Table,
    pane: &Pane,
    channels: &[ChannelBinding],
) -> Option<LabelMarks> {
    let mode = style::pane_mark(pane, "mark-labels-mode")?;
    let on = |attr: &str| style::pane_mark(pane, attr).as_deref() != Some("false");
    let refused = match mode.as_str() {
        "all" => return None,
        "line-ends" => {
            return Some(LabelMarks::LineEnds {
                first: on("mark-labels-line-first"),
                last: on("mark-labels-line-last"),
            });
        }
        "range" => {
            let scope = style::pane_mark(pane, "mark-labels-range-scope");
            let scope = match scope.as_deref() {
                None | Some("" | "pane") => Some(LabelScope::Pane),
                Some("cell") => Some(LabelScope::Cell),
                Some("table") => Some(LabelScope::Table),
                Some(_) => None,
            };
            let written =
                style::pane_mark(pane, "mark-labels-range-field").filter(|f| !f.is_empty());
            let field = written.as_deref().map(|written| {
                FieldRef::parse(written)
                    .and_then(|reference| cx.lookup(&reference))
                    .filter(|f| {
                        table.all().any(|e| e.field.instance == f.instance)
                            || channels.iter().any(|c| c.field.instance == f.instance)
                    })
            });
            match (scope, field) {
                (Some(scope), None) => {
                    return Some(range(on, scope, None));
                }
                (Some(scope), Some(Some(field))) => {
                    return Some(range(on, scope, Some(field)));
                }
                (None, _) => format!(
                    "the range over each {}",
                    style::pane_mark(pane, "mark-labels-range-scope").unwrap_or_default()
                ),
                (Some(_), Some(None)) => format!(
                    "the range of {}, a field the view does not hold",
                    written.unwrap_or_default()
                ),
            }
        }
        other => format!("the {other} marks"),
    };
    cx.report(
        Feature::Labels,
        SupportLevel::Approximate,
        Diagnostic::info(
            LABEL_MARKS,
            format!("labels on {refused} are not planned: every mark is labelled"),
        )
        .with_node(pane.id.clone()),
    );
    None
}

fn range(on: impl Fn(&str) -> bool, scope: LabelScope, field: Option<FieldUse>) -> LabelMarks {
    LabelMarks::Range {
        min: on("mark-labels-range-min"),
        max: on("mark-labels-range-max"),
        scope,
        field,
    }
}

/// Reports a feature that is left out of the plan.
pub(crate) fn left_out(
    cx: &mut Cx<'_>,
    feature: Feature,
    code: rfm_ir::DiagnosticCode,
    what: &str,
    node: &NodeId,
) {
    cx.report(
        feature,
        SupportLevel::Approximate,
        Diagnostic::info(code, format!("{what} is not planned and is left out"))
            .with_node(node.clone()),
    );
}

fn report_field_label_font(cx: &mut Cx<'_>, rules: &[StyleRule], node: &NodeId) {
    if style::formats(rules, "datalabel").any(|format| {
        format.field.is_some()
            && format.value.is_some()
            && matches!(
                format.attr.as_str(),
                "font-size" | "font-family" | "font-weight"
            )
    }) {
        left_out(
            cx,
            Feature::Labels,
            FIELD_SCOPED_LABEL_FONT,
            "a font written for one field's label",
            node,
        );
    }
}

fn label_format(rules: &[StyleRule], pane: &Pane, element: &str, attr: &str) -> Option<String> {
    let last = |rules: &[StyleRule]| {
        style::formats(rules, element)
            .filter(|f| f.attr == attr && f.field.is_none())
            .filter_map(|f| f.value.as_ref())
            .last()
            .cloned()
    };
    last(&pane.style).or_else(|| last(rules))
}

/// The side of its mark the author puts a point's label on; `None` for Tableau's automatic side.
/// A label set above or below its mark is reported; a map places its own labels.
fn label_side(cx: &mut Cx<'_>, table: &Table, pane: &Pane) -> Option<LabelSide> {
    let value = |attr| label_format(&[], pane, "cell", attr);
    if matches!(value("vertical-align").as_deref(), Some("top" | "bottom")) {
        let on_map = table.all().any(|e| {
            matches!(
                cx.kind(&e.field),
                Some(FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude)
            )
        });
        if !on_map {
            left_out(
                cx,
                Feature::Labels,
                LABEL_SIDE,
                "a label's place above or below its mark, with any side set for it,",
                &pane.id,
            );
        }
        return None;
    }
    match value("text-align").as_deref() {
        Some("left") => Some(LabelSide::Left),
        Some("center") => Some(LabelSide::Center),
        Some("right") => Some(LabelSide::Right),
        _ => None,
    }
}

/// The colour the worksheet gives a layer's labels, the pane's rule over the worksheet's: the
/// `datalabel` colour where its colour mode is the author's (`user`); for a text mark otherwise
/// the pane text's (`cell`) colour. `None` for Tableau's automatic colour (and for `match`,
/// the mark's own colour, which the plan does not carry).
fn label_color(rules: &[StyleRule], pane: &Pane, mark: MarkType) -> Option<String> {
    let value = |element, attr| label_format(rules, pane, element, attr);
    let opaque = |c: String| {
        let c = c.to_ascii_lowercase();
        match c.len() {
            7 if c.starts_with('#') => Some(c),
            9 if c.starts_with('#') && !c.ends_with("00") => Some(c[..7].to_owned()),
            _ => None,
        }
    };
    if value("datalabel", "color-mode").as_deref() == Some("user")
        && let Some(color) = value("datalabel", "color").and_then(opaque)
    {
        return Some(color);
    }
    (mark == MarkType::Text)
        .then(|| value("cell", "color").and_then(opaque))
        .flatten()
}

fn label_style(rules: &[StyleRule], pane: &Pane) -> Option<LabelStyle> {
    let value = |attr| label_format(rules, pane, "datalabel", attr);
    let font = LabelStyle {
        font_size: value("font-size"),
        font_family: value("font-family"),
        font_weight: value("font-weight"),
    };
    (font != LabelStyle::default()).then_some(font)
}

fn layer_axis(cx: &mut Cx<'_>, table: &Table, pane: &Pane) -> Option<LayerAxis> {
    let (shelf, reference, index) = match (&pane.y_axis, &pane.x_axis) {
        (Some(y), _) => (ShelfKind::Rows, y, pane.y_index.as_deref()),
        (None, Some(x)) => (ShelfKind::Columns, x, pane.x_index.as_deref()),
        (None, None) => return None,
    };
    let occurrence = index.map_or(Some(0), |i| i.parse::<u32>().ok());
    let found =
        occurrence.and_then(|occurrence| table.locate(shelf, &reference.to_xml(), occurrence));
    if found.is_none() {
        cx.report(
            Feature::Table,
            SupportLevel::Approximate,
            Diagnostic::warning(
                codes::UNMATCHED_AXIS,
                format!(
                    "the marks card names axis {} on {}, which is not there; it is treated as \
                     the card for every axis",
                    reference.to_xml(),
                    style::scope_name(shelf)
                ),
            )
            .with_node(pane.id.clone()),
        );
    }
    found
}

fn channel_of(channel: &EncodingChannel) -> Option<Channel> {
    Some(match channel {
        EncodingChannel::Color => Channel::Color,
        EncodingChannel::Size => Channel::Size,
        EncodingChannel::Shape => Channel::Shape,
        EncodingChannel::Text => Channel::Label,
        EncodingChannel::Tooltip => Channel::Tooltip,
        EncodingChannel::Lod => Channel::Detail,
        EncodingChannel::Path => Channel::Path,
        EncodingChannel::Angle => Channel::Angle,
        EncodingChannel::Geometry => Channel::Geometry,
        EncodingChannel::Unknown(_) => return None,
    })
}

fn channels(cx: &mut Cx<'_>, pane: &Pane) -> Vec<ChannelBinding> {
    let mut out = Vec::new();
    for encoding in &pane.encodings {
        cx.use_feature(Feature::Channels);
        let Some(channel) = channel_of(&encoding.channel) else {
            cx.report(
                Feature::Channels,
                SupportLevel::Approximate,
                Diagnostic::warning(
                    codes::UNKNOWN_CHANNEL,
                    format!(
                        "channel {} is outside the known vocabulary; its field is left out",
                        encoding.channel.as_xml()
                    ),
                )
                .with_node(encoding.id.clone()),
            );
            continue;
        };
        if let Some(field) = cx.require(&encoding.field, Feature::Channels, &encoding.id) {
            out.push(ChannelBinding { channel, field });
        }
    }
    out
}

fn mark_of(class: &MarkClass) -> Option<Option<MarkType>> {
    Some(match class {
        MarkClass::Automatic => None,
        MarkClass::Bar => Some(MarkType::Bar),
        MarkClass::Line => Some(MarkType::Line),
        MarkClass::Area => Some(MarkType::Area),
        MarkClass::Square => Some(MarkType::Square),
        MarkClass::Circle => Some(MarkType::Circle),
        MarkClass::Shape => Some(MarkType::Shape),
        MarkClass::Text => Some(MarkType::Text),
        MarkClass::Multipolygon => Some(MarkType::FilledMap),
        MarkClass::Pie => Some(MarkType::Pie),
        MarkClass::GanttBar => Some(MarkType::Gantt),
        MarkClass::Polygon => Some(MarkType::Polygon),
        MarkClass::Density => Some(MarkType::Density),
        MarkClass::Unknown(_) => return None,
    })
}

fn resolve_mark(
    cx: &mut Cx<'_>,
    pane: &Pane,
    node: &NodeId,
    inferred: MarkType,
    reported: Option<&str>,
) -> (MarkType, MarkSource, Option<MarkType>) {
    let (mark, source, inferred_mark) = match mark_of(&pane.mark) {
        None => {
            cx.report(
                Feature::Marks,
                SupportLevel::Unsupported,
                Diagnostic::error(
                    codes::UNKNOWN_MARK,
                    format!(
                        "mark type {} is outside the known vocabulary",
                        pane.mark.as_xml()
                    ),
                )
                .with_node(node.clone()),
            );
            (inferred, MarkSource::Inferred, Some(inferred))
        }
        Some(Some(mark)) => (mark, MarkSource::Workbook, None),
        Some(None) => match reported {
            Some(name) => match report::mark_from_report(name) {
                Some(mark) => (mark, MarkSource::Report, Some(inferred)),
                None => {
                    cx.report(
                        Feature::Marks,
                        SupportLevel::Approximate,
                        Diagnostic::warning(
                            codes::UNKNOWN_REPORTED_MARK,
                            format!(
                                "the report names mark type {name}, outside the known \
                                 vocabulary; the rule gives {}",
                                inferred.as_str()
                            ),
                        )
                        .with_node(node.clone()),
                    );
                    (inferred, MarkSource::Inferred, Some(inferred))
                }
            },
            None => {
                cx.report(
                    Feature::Marks,
                    SupportLevel::Approximate,
                    Diagnostic::info(
                        codes::INFERRED_MARK,
                        format!(
                            "the mark type is automatic; the rule gives {}",
                            inferred.as_str()
                        ),
                    )
                    .with_node(node.clone()),
                );
                (inferred, MarkSource::Inferred, Some(inferred))
            }
        },
    };
    if mark == MarkType::Density {
        cx.report(
            Feature::Marks,
            SupportLevel::Unsupported,
            Diagnostic::error(
                codes::UNSUPPORTED_MARK,
                format!("mark type {} cannot be planned yet", mark.as_str()),
            )
            .with_node(node.clone()),
        );
    }
    (mark, source, inferred_mark)
}

fn stacking(
    cx: &mut Cx<'_>,
    table: &Table,
    pane: &Pane,
    mark: MarkType,
    axis: Option<&LayerAxis>,
    channels: &[ChannelBinding],
) -> Stacking {
    let ws = cx.ws;
    let written = style::pane_mark(pane, "stack-marks").or_else(|| {
        style::formats(&ws.style, "pane")
            .chain(style::formats(&ws.style, "mark"))
            .filter(|f| f.attr == "stack-marks" && f.field.is_none())
            .find_map(|f| f.value.clone())
    });
    if let Some(value) = written {
        cx.use_feature(Feature::Stacking);
        return Stacking {
            stacked: matches!(value.as_str(), "on" | "true"),
            source: StackingSource::Workbook,
        };
    }
    let measure_axis = match axis {
        Some(axis) => table
            .entries(axis.shelf)
            .iter()
            .any(|e| e.axis == Some((axis.slot, axis.axis)) && e.field.role == ViewRole::Measure),
        None => table
            .all()
            .any(|e| e.axis.is_some() && e.field.role == ViewRole::Measure),
    };
    let split = channels
        .iter()
        .any(|c| c.field.role == ViewRole::Dimension && c.channel != Channel::Path);
    let stacked = matches!(mark, MarkType::Bar | MarkType::Area) && measure_axis && split;
    if stacked {
        cx.use_feature(Feature::Stacking);
    }
    Stacking {
        stacked,
        source: StackingSource::Rule,
    }
}

/// The worksheet's `mark` encodings for a field (full reference) and attribute.
fn worksheet_encodings<'a>(
    cx: &Cx<'a>,
    attrs: &'a [&'a str],
    reference: &'a str,
) -> impl Iterator<Item = &'a StyleEncoding> + 'a {
    style::encodings(&cx.ws.style, "mark").filter(move |e| {
        e.attributes
            .get("attr")
            .is_some_and(|a| attrs.contains(&a.as_str()))
            && e.attributes.get("field").map(String::as_str) == Some(reference)
    })
}

/// The data source's `mark` encodings for a field, matched on the instance name.
fn datasource_encodings<'a>(
    cx: &Cx<'a>,
    attr: &'a str,
    field: &FieldUse,
) -> Vec<&'a StyleEncoding> {
    let Some(instance) = cx.instance(field) else {
        return Vec::new();
    };
    let Some(datasource) = cx
        .workbook
        .datasources
        .iter()
        .find(|ds| ds.name == instance.datasource)
    else {
        return Vec::new();
    };
    let name = instance.name.clone();
    style::encodings(&datasource.style, "mark")
        .filter(|e| {
            e.attributes.get("attr").map(String::as_str) == Some(attr)
                && e.attributes.get("field") == Some(&name)
        })
        .collect()
}

fn assignments(
    cx: &mut Cx<'_>,
    feature: Feature,
    maps: &[EncodingMap],
    node: &NodeId,
) -> Vec<MemberAssignment> {
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for map in maps {
        match (map.buckets.as_slice(), map.multi_buckets.is_empty()) {
            ([member], true) => out.push(MemberAssignment {
                member: member.clone(),
                value: map.to.clone(),
            }),
            _ => skipped += 1,
        }
    }
    if skipped > 0 {
        cx.report(
            feature,
            SupportLevel::Approximate,
            Diagnostic::warning(
                codes::MULTI_MEMBER_ASSIGNMENT,
                format!("{skipped} assignments to combinations of members are left out"),
            )
            .with_node(node.clone()),
        );
    }
    out
}

fn unknown_style(cx: &mut Cx<'_>, feature: Feature, kind: &str, node: &NodeId) {
    cx.report(
        feature,
        SupportLevel::Approximate,
        Diagnostic::warning(
            codes::UNKNOWN_ENCODING_STYLE,
            format!("encoding of kind {kind} is outside the known vocabulary and left out"),
        )
        .with_node(node.clone()),
    );
}

fn first(channels: &[ChannelBinding], channel: Channel) -> Option<(usize, &ChannelBinding)> {
    channels
        .iter()
        .enumerate()
        .find(|(_, c)| c.channel == channel)
}

fn color(cx: &mut Cx<'_>, pane: &Pane, channels: &[ChannelBinding]) -> Option<ColorPlan> {
    let default = style::pane_mark(pane, "mark-color");
    let opacity = style::pane_mark(pane, "mark-transparency");
    let field = first(channels, Channel::Color).map(|(_, c)| c.field.clone());
    let mut scheme = None;
    if let Some(field) = &field {
        let reference = reference_of(cx, pane, Channel::Color);
        let attrs: &[&str] = &["color"];
        let written: Vec<&StyleEncoding> = reference
            .as_deref()
            .map(|r| worksheet_encodings(cx, attrs, r).collect())
            .unwrap_or_default();
        let candidates = if written.is_empty() {
            datasource_encodings(cx, "color", field)
        } else {
            written
        };
        if let Some(encoding) = candidates.last() {
            scheme = color_scheme(cx, encoding, &pane.id);
        }
    }
    if default.is_none() && opacity.is_none() && field.is_none() {
        return None;
    }
    cx.use_feature(Feature::Colors);
    let combination = color_combination(cx, pane, channels);
    Some(ColorPlan {
        default,
        field,
        scheme,
        opacity,
        combination,
    })
}

/// Several fields on colour: the workbook's palette for their combination, written where a
/// single field's is, with the fields' names joined by a newline and an assignment per tuple of
/// members (`multibucket`). The palette's order of the fields is the order of the tuples.
fn color_combination(
    cx: &mut Cx<'_>,
    pane: &Pane,
    channels: &[ChannelBinding],
) -> Option<ColorCombination> {
    let fields: Vec<&FieldUse> = channels
        .iter()
        .filter(|c| c.channel == Channel::Color)
        .map(|c| &c.field)
        .collect();
    if fields.len() < 2 {
        return None;
    }
    let references: Vec<String> = pane
        .encodings
        .iter()
        .filter(|e| channel_of(&e.channel) == Some(Channel::Color))
        .filter(|e| cx.lookup(&e.field).is_some())
        .map(|e| e.field.to_xml())
        .collect();
    let names: Vec<Option<String>> = fields
        .iter()
        .map(|f| cx.instance(f).map(|i| i.name.clone()))
        .collect();
    let datasource = fields
        .first()
        .and_then(|f| cx.instance(f))
        .map(|i| i.datasource.clone());
    // The fields in the palette's order, as indices into `fields`.
    let order_of = |written: &str, keys: &[Option<String>]| -> Option<Vec<usize>> {
        let parts: Vec<&str> = written.split('\n').collect();
        if parts.len() != keys.len() {
            return None;
        }
        let order: Option<Vec<usize>> = parts
            .iter()
            .map(|p| keys.iter().position(|k| k.as_deref() == Some(*p)))
            .collect();
        order.filter(|o| {
            let mut seen = o.clone();
            seen.sort_unstable();
            seen.dedup();
            seen.len() == o.len()
        })
    };
    let worksheet_keys: Vec<Option<String>> = (0..fields.len())
        .map(|i| references.get(i).cloned())
        .collect();
    let written = style::encodings(&cx.ws.style, "mark")
        .filter(|e| e.attributes.get("attr").map(String::as_str) == Some("color"))
        .filter_map(|e| Some((e, order_of(e.attributes.get("field")?, &worksheet_keys)?)))
        .last();
    let from_datasource = || {
        let ds = cx
            .workbook
            .datasources
            .iter()
            .find(|ds| Some(&ds.name) == datasource.as_ref())?;
        style::encodings(&ds.style, "mark")
            .filter(|e| e.attributes.get("attr").map(String::as_str) == Some("color"))
            .filter_map(|e| Some((e, order_of(e.attributes.get("field")?, &names)?)))
            .last()
    };
    let Some((encoding, order)) = written.or_else(from_datasource) else {
        return Some(ColorCombination {
            fields: fields.into_iter().cloned().collect(),
            palette: None,
            assignments: Vec::new(),
        });
    };
    if encoding.attributes.get("type").map(String::as_str) != Some("palette") {
        let kind = encoding
            .attributes
            .get("type")
            .cloned()
            .unwrap_or_else(|| "(none)".to_owned());
        unknown_style(cx, Feature::Colors, &kind, &pane.id);
    }
    let mut assignments = Vec::new();
    let mut skipped = 0usize;
    for map in &encoding.maps {
        for tuple in &map.multi_buckets {
            if tuple.len() == order.len() {
                assignments.push(CombinationAssignment {
                    members: tuple.clone(),
                    value: map.to.clone(),
                });
            } else {
                skipped += 1;
            }
        }
        skipped += map.buckets.len();
    }
    if skipped > 0 {
        cx.report(
            Feature::Colors,
            SupportLevel::Approximate,
            Diagnostic::warning(
                codes::MULTI_MEMBER_ASSIGNMENT,
                format!("{skipped} assignments of the colour combination do not name one member per field and are left out"),
            )
            .with_node(pane.id.clone()),
        );
    }
    Some(ColorCombination {
        fields: order.iter().map(|&i| fields[i].clone()).collect(),
        palette: encoding.attributes.get("palette").cloned(),
        assignments,
    })
}

fn color_scheme(cx: &mut Cx<'_>, encoding: &StyleEncoding, node: &NodeId) -> Option<ColorScheme> {
    let attrs = &encoding.attributes;
    let get = |key: &str| attrs.get(key).cloned();
    match attrs.get("type").map(String::as_str) {
        Some("palette") => Some(ColorScheme::Categorical {
            palette: get("palette"),
            assignments: assignments(cx, Feature::Colors, &encoding.maps, node),
        }),
        Some("interpolated") => Some(ColorScheme::Ramp {
            palette: get("palette"),
            colors: Vec::new(),
            diverging: None,
            steps: attrs.get("num-steps").and_then(|s| s.parse().ok()),
            reversed: attrs.get("reverse").is_some_and(|v| v == "true"),
            min: get("min"),
            max: get("max"),
            center: get("center"),
            full_range: attrs.get("symmetric").is_some_and(|v| v == "false"),
            include_totals: attrs.get("include-totals").is_some_and(|v| v == "true"),
        }),
        Some("custom-interpolated") => {
            let palette = encoding.palette.as_ref();
            Some(ColorScheme::Ramp {
                palette: None,
                colors: palette.map(|p| p.colors.clone()).unwrap_or_default(),
                diverging: palette
                    .and_then(|p| p.palette_type.as_deref())
                    .map(|t| t.contains("diverging")),
                steps: attrs.get("num-steps").and_then(|s| s.parse().ok()),
                reversed: attrs.get("reverse").is_some_and(|v| v == "true"),
                min: get("min"),
                max: get("max"),
                center: get("center"),
                full_range: attrs.get("symmetric").is_some_and(|v| v == "false"),
                include_totals: attrs.get("include-totals").is_some_and(|v| v == "true"),
            })
        }
        other => {
            let kind = other.unwrap_or("(none)").to_owned();
            unknown_style(cx, Feature::Colors, &kind, node);
            None
        }
    }
}

/// The reference as written of the first field on a channel of the pane.
fn reference_of(cx: &Cx<'_>, pane: &Pane, channel: Channel) -> Option<String> {
    pane.encodings
        .iter()
        .filter(|e| channel_of(&e.channel) == Some(channel))
        .find(|e| cx.lookup(&e.field).is_some())
        .map(|e| e.field.to_xml())
}

fn shape(cx: &mut Cx<'_>, pane: &Pane, channels: &[ChannelBinding]) -> Option<ShapePlan> {
    let default = style::pane_mark(pane, "shape");
    let field = first(channels, Channel::Shape).map(|(_, c)| c.field.clone());
    let mut out = Vec::new();
    if let Some(field) = &field {
        let reference = reference_of(cx, pane, Channel::Shape);
        let attrs: &[&str] = &["shape"];
        let written: Vec<&StyleEncoding> = reference
            .as_deref()
            .map(|r| worksheet_encodings(cx, attrs, r).collect())
            .unwrap_or_default();
        let candidates = if written.is_empty() {
            datasource_encodings(cx, "shape", field)
        } else {
            written
        };
        if let Some(encoding) = candidates.last() {
            match encoding.attributes.get("type").map(String::as_str) {
                Some("shape" | "palette") => {
                    out = assignments(cx, Feature::Shapes, &encoding.maps, &pane.id);
                }
                other => {
                    let kind = other.unwrap_or("(none)").to_owned();
                    unknown_style(cx, Feature::Shapes, &kind, &pane.id);
                }
            }
        }
    }
    if default.is_none() && field.is_none() {
        return None;
    }
    cx.use_feature(Feature::Shapes);
    Some(ShapePlan {
        default,
        field,
        assignments: out,
    })
}

fn size(cx: &mut Cx<'_>, pane: &Pane, channels: &[ChannelBinding]) -> Option<SizePlan> {
    let default = style::pane_mark(pane, "size");
    let field = first(channels, Channel::Size).map(|(_, c)| c.field.clone());
    let mut scale = None;
    if let Some(reference) = field
        .as_ref()
        .and_then(|_| reference_of(cx, pane, Channel::Size))
    {
        let attrs: &[&str] = &["size", "size-bar"];
        let found: Vec<&StyleEncoding> = worksheet_encodings(cx, attrs, &reference).collect();
        if let Some(encoding) = found.last() {
            let a = &encoding.attributes;
            let get = |key: &str| a.get(key).cloned();
            match a.get("type").map(String::as_str) {
                Some("quantsize" | "rangesize" | "centersize") => {
                    scale = Some(SizeScale {
                        min_size: get("min-size"),
                        max_size: get("max-size"),
                        min: get("min"),
                        max: get("max"),
                        mode: get("type"),
                        bar_width: a.get("attr").is_some_and(|v| v == "size-bar"),
                    });
                }
                other => {
                    let kind = other.unwrap_or("(none)").to_owned();
                    unknown_style(cx, Feature::Sizes, &kind, &pane.id);
                }
            }
        }
    }
    if default.is_none() && field.is_none() {
        return None;
    }
    cx.use_feature(Feature::Sizes);
    Some(SizePlan {
        default,
        field,
        scale,
    })
}

/// The format of each field on the marks card, as the marks' labels and tooltips write it: the
/// worksheet's cell format for the field, else its column's default format. Tableau writes a
/// field on Tooltip, Color or Size in its tooltip in that format, as it writes a label. A field
/// on rows or columns is listed too where its cell format is not the one its axis or header
/// writes (the column's), unless the worksheet sets its label format: then a tooltip writes the
/// label format, as Tableau's hover was seen to (a measure with a currency cell format and a
/// standard label format showed the standard one). That holds for a field on rows or columns that
/// is on the marks card as well: hovered on 9 worksheets of 5 workbooks, each such field with a
/// label format and another cell format was written in the label format, none in the cell one
/// (a field on the marks card alone was written in its cell format on 9 worksheets of 6).
fn value_formats(
    cx: &Cx<'_>,
    table: &Table,
    pane: &Pane,
    channels: &[ChannelBinding],
) -> Vec<ValueFormat> {
    let mut out: Vec<ValueFormat> = Vec::new();
    for encoding in &pane.encodings {
        let Some(channel) = channel_of(&encoding.channel) else {
            continue;
        };
        let Some(field) = channels
            .iter()
            .filter(|c| c.channel == channel)
            .map(|c| &c.field)
            .find(|f| Some(*f) == cx.lookup(&encoding.field).as_ref())
        else {
            continue;
        };
        if cx.kind(field) == Some(FieldKind::MeasureNames) {
            continue;
        }
        let labelled = cx.kind(field) != Some(FieldKind::MeasureValues)
            && table.all().any(|entry| {
                entry.field.instance == field.instance
                    && style::field_format(&cx.ws.style, "label", "text-format", &entry.reference)
                        .is_some()
            });
        if labelled {
            continue;
        }
        let format = style::field_format(
            &cx.ws.style,
            "cell",
            "text-format",
            &encoding.field.to_xml(),
        )
        .or_else(|| cx.column_format(field));
        if let Some(format) = format
            && !out.iter().any(|v| v.instance == field.instance)
        {
            out.push(ValueFormat {
                instance: field.instance.clone(),
                format,
            });
        }
    }
    for entry in table.all() {
        let field = &entry.field;
        if matches!(
            cx.kind(field),
            Some(FieldKind::MeasureNames | FieldKind::MeasureValues)
        ) || out.iter().any(|v| v.instance == field.instance)
        {
            continue;
        }
        let label = style::field_format(&cx.ws.style, "label", "text-format", &entry.reference);
        if label.is_some() {
            continue;
        }
        let shelf = cx.column_format(field);
        let cell = style::field_format(&cx.ws.style, "cell", "text-format", &entry.reference)
            .or_else(|| cx.column_format(field));
        if let Some(format) = cell
            && Some(&format) != shelf.as_ref()
        {
            out.push(ValueFormat {
                instance: field.instance.clone(),
                format,
            });
        }
    }
    out.sort_by(|a, b| a.instance.cmp(&b.instance));
    out
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rfm_ir::visual::{LabelMarks, LabelScope, LabelSide, TemplatePart};
    use rfm_ir::{Diagnostics, Severity, SupportLevel};
    use rfm_tableau::{Limits, extract, read};

    use super::{FIELD_SCOPED_LABEL_FONT, LABEL_MARKS, LABEL_SIDE, Layer};

    const BASE_FONT_RULE: &str = "\
        <style-rule element='datalabel'>\
            <format attr='font-size' value='11'/>\
            <format attr='font-family' value='Verdana'/>\
            <format attr='font-weight' value='normal'/>\
        </style-rule>";

    fn label_layer(rules: &str, runs: &str) -> Result<Layer, Box<dyn std::error::Error>> {
        plan_label_layer(rules, "", "Text", runs).map(|(layer, _)| layer)
    }

    fn plan_label_layer(
        rules: &str,
        pane_rules: &str,
        mark: &str,
        runs: &str,
    ) -> Result<(Layer, Diagnostics), Box<dyn std::error::Error>> {
        let label = if runs.is_empty() {
            String::new()
        } else {
            format!("<customized-label><formatted-text>{runs}</formatted-text></customized-label>")
        };
        let pane = format!("<pane><mark class='{mark}'/><style>{pane_rules}</style>{label}</pane>");
        let (layers, diagnostics) = plan_label_panes(rules, &pane)?;
        layers
            .into_iter()
            .next()
            .map(|layer| (layer, diagnostics))
            .ok_or_else(|| "expected a planned layer".into())
    }

    fn plan_label_panes(
        rules: &str,
        panes: &str,
    ) -> Result<(Vec<Layer>, Diagnostics), Box<dyn std::error::Error>> {
        plan_label_panes_on(rules, panes, false)
    }

    fn plan_label_panes_on(
        rules: &str,
        panes: &str,
        map: bool,
    ) -> Result<(Vec<Layer>, Diagnostics), Box<dyn std::error::Error>> {
        let datasource = if map { "<datasource name='ds'/>" } else { "" };
        let view = if map {
            "<datasources><datasource name='ds'/></datasources>"
        } else {
            ""
        };
        let (rows, cols) = if map {
            (
                "[ds].[Latitude (generated)]",
                "[ds].[Longitude (generated)]",
            )
        } else {
            ("", "")
        };
        let xml = format!(
            "<workbook version='18.1'><datasources>{datasource}</datasources>\
            <worksheets><worksheet name='Signal Card'>\
                <table><view>{view}</view><style>{rules}</style><panes>{panes}</panes>\
                <rows>{rows}</rows><cols>{cols}</cols></table>\
            </worksheet></worksheets><dashboards><dashboard name='Signal Board'><zones>\
                <zone id='1' type-v2='layout-basic'><zone id='2' name='Signal Card'/></zone>\
            </zones></dashboard></dashboards></workbook>"
        );
        let raw = read(
            Cursor::new(xml.as_bytes()),
            "Signal.twb",
            &Limits::default(),
        )?;
        let workbook = extract(&raw)?.workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let plans = crate::plan(&workbook, &model, None);
        let layers = plans
            .worksheets
            .into_iter()
            .flat_map(|sheet| sheet.layers)
            .collect();
        Ok((layers, plans.diagnostics))
    }

    fn point_label_card(mark: &str, show: &str, mode: &str, cell: &str) -> String {
        format!(
            "<pane><mark class='{mark}'/><style>\
                <style-rule element='mark'>\
                    <format attr='mark-labels-show' value='{show}'/>\
                    <format attr='mark-labels-mode' value='{mode}'/>\
                </style-rule><style-rule element='cell'>{cell}</style-rule>\
            </style></pane>"
        )
    }

    #[test]
    fn side_belongs_to_each_shown_point_card() {
        let card = |mark, side: Option<&str>| {
            let cell = side.map_or_else(String::new, |side| {
                format!("<format attr='text-align' value='{side}'/>")
            });
            point_label_card(mark, "true", "all", &cell)
        };
        let sides = [
            (Some("left"), Some(LabelSide::Left)),
            (Some("center"), Some(LabelSide::Center)),
            (Some("right"), Some(LabelSide::Right)),
            (Some("auto"), None),
            (None, None),
            (Some("unknown"), None),
        ];
        for mark in ["Circle", "Shape"] {
            let panes: String = sides.iter().map(|(side, _)| card(mark, *side)).collect();
            let (layers, diagnostics) = plan_label_panes("", &panes).unwrap();
            assert_eq!(
                layers.iter().map(|l| l.label.side).collect::<Vec<_>>(),
                sides.map(|(_, side)| side)
            );
            assert!(!diagnostics.iter().any(|d| d.code == LABEL_SIDE));
        }
    }

    #[test]
    fn side_reads_the_last_fieldless_format_on_the_card_only() {
        let rules =
            "<style-rule element='cell'><format attr='text-align' value='left'/></style-rule>";
        let formats = "\
            <format attr='text-align' value='left'/>\
            <format attr='text-align' value='right'/>\
            <format attr='text-align' value='center' field='[Tone]'/>";
        let panes = point_label_card("Circle", "true", "all", formats)
            + &point_label_card("Shape", "true", "all", "")
            + &point_label_card(
                "Circle",
                "true",
                "all",
                &format!("{formats}<format attr='text-align' value='auto'/>"),
            );
        let (layers, diagnostics) = plan_label_panes(rules, &panes).unwrap();
        assert_eq!(
            layers.iter().map(|l| l.label.side).collect::<Vec<_>>(),
            [Some(LabelSide::Right), None, None]
        );
        assert!(!diagnostics.iter().any(|d| d.code == LABEL_SIDE));
    }

    #[test]
    fn vertical_point_labels_are_reported_on_the_card_except_on_generated_coordinates() {
        for vertical in ["top", "bottom"] {
            let pane = point_label_card(
                "Circle",
                "true",
                "all",
                &format!(
                    "<format attr='text-align' value='center'/>\
                    <format attr='vertical-align' value='{vertical}'/>"
                ),
            );
            for map in [false, true] {
                let (layers, diagnostics) = plan_label_panes_on("", &pane, map).unwrap();
                let layer = &layers[0];
                assert!(layer.label.side.is_none());
                let nodes: Vec<_> = diagnostics
                    .iter()
                    .filter(|d| d.code == LABEL_SIDE)
                    .map(|d| d.node.as_ref())
                    .collect();
                let expected: Vec<_> = if map { vec![] } else { vec![Some(&layer.pane)] };
                assert_eq!(nodes, expected, "{vertical}, map={map}");
            }
        }
    }

    #[test]
    fn non_point_hidden_and_on_demand_labels_have_no_side_or_side_finding() {
        for (mark, show, mode) in [
            ("Circle", "false", "all"),
            ("Circle", "true", "selection"),
            ("Shape", "true", "highlight"),
            ("Bar", "true", "all"),
            ("Text", "true", "all"),
        ] {
            for vertical in ["center", "top"] {
                let pane = point_label_card(
                    mark,
                    show,
                    mode,
                    &format!(
                        "<format attr='text-align' value='left'/>\
                        <format attr='vertical-align' value='{vertical}'/>"
                    ),
                );
                let (layers, diagnostics) = plan_label_panes("", &pane).unwrap();
                assert!(layers[0].label.side.is_none(), "{mark} {show} {mode}");
                assert!(!diagnostics.iter().any(|d| d.code == LABEL_SIDE));
                assert_eq!(
                    diagnostics.iter().filter(|d| d.code == LABEL_MARKS).count(),
                    usize::from(matches!(mode, "selection" | "highlight"))
                );
            }
        }
    }

    #[test]
    fn every_card_with_a_vertical_label_is_reported_even_without_a_side() {
        let top = "<format attr='vertical-align' value='top'/>";
        let panes = point_label_card("Circle", "true", "all", top)
            + &point_label_card("Shape", "true", "range", top);
        let (layers, diagnostics) = plan_label_panes("", &panes).unwrap();
        let nodes: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == LABEL_SIDE)
            .filter_map(|d| d.node.as_ref())
            .collect();
        assert_eq!(nodes, [&layers[0].pane, &layers[1].pane]);
    }

    #[test]
    fn a_centred_or_automatic_height_keeps_the_side_and_a_height_alone_is_reported() {
        for mark in ["Circle", "Shape"] {
            for (vertical, side, findings) in [
                ("center", Some(LabelSide::Left), 0),
                ("auto", Some(LabelSide::Left), 0),
                ("top", None, 1),
                ("bottom", None, 1),
            ] {
                let height = format!("<format attr='vertical-align' value='{vertical}'/>");
                let left = format!("<format attr='text-align' value='left'/>{height}");
                for (cell, side) in [(&left, side), (&height, None)] {
                    let pane = point_label_card(mark, "true", "all", cell);
                    let (layers, diagnostics) = plan_label_panes("", &pane).unwrap();
                    assert_eq!(layers[0].label.side, side, "{mark} {cell}");
                    let count = diagnostics.iter().filter(|d| d.code == LABEL_SIDE).count();
                    assert_eq!(count, findings, "{mark} {cell}");
                }
            }
        }
    }

    #[test]
    fn hiding_one_point_cards_labels_keeps_the_other_cards_side() {
        let side = |value: &str| format!("<format attr='text-align' value='{value}'/>");
        for mode in ["selection", "highlight"] {
            let panes = point_label_card("Circle", "true", mode, &side("right"))
                + &point_label_card("Circle", "true", "all", &side("center"));
            let (layers, diagnostics) = plan_label_panes("", &panes).unwrap();
            assert_eq!(
                layers
                    .iter()
                    .map(|l| (l.label.shown, l.label.side))
                    .collect::<Vec<_>>(),
                [(false, None), (true, Some(LabelSide::Center))],
                "{mode}"
            );
            let nodes: Vec<_> = diagnostics
                .iter()
                .filter(|d| d.code == LABEL_MARKS)
                .filter_map(|d| d.node.as_ref())
                .collect();
            assert_eq!(nodes, [&layers[0].pane], "{mode}");
            assert!(!diagnostics.iter().any(|d| d.code == LABEL_SIDE));
        }
    }

    #[test]
    fn unstyled_label_runs_have_the_worksheet_base_font() {
        let layer = label_layer(BASE_FONT_RULE, "<run>Signal</run>").unwrap();
        let base = layer.label.style.unwrap();
        assert_eq!(base.font_size.as_deref(), Some("11"));
        assert_eq!(base.font_family.as_deref(), Some("Verdana"));
        assert_eq!(base.font_weight.as_deref(), Some("normal"));
        assert!(matches!(
            &layer.label.template.unwrap().parts[..],
            [TemplatePart::Text { style, .. }] if style.is_plain()
        ));
    }

    #[test]
    fn label_run_keeps_its_font_and_bold_override() {
        let layer = label_layer(
            BASE_FONT_RULE,
            "<run bold='true' fontname='Georgia'>Signal</run>",
        )
        .unwrap();
        let base = layer.label.style.unwrap();
        assert_eq!(base.font_size.as_deref(), Some("11"));
        assert_eq!(base.font_family.as_deref(), Some("Verdana"));
        assert_eq!(base.font_weight.as_deref(), Some("normal"));
        assert!(matches!(
            &layer.label.template.unwrap().parts[..],
            [TemplatePart::Text { style, .. }]
                if style.font_size.is_none()
                    && style.font_name.as_deref() == Some("Georgia")
                    && style.bold == Some(true)
        ));
    }

    #[test]
    fn label_without_a_datalabel_rule_keeps_the_existing_style() {
        let layer = label_layer(
            "<style-rule element='cell'><format attr='color' value='#112233'/>\
                <format attr='font-size' value='8'/></style-rule>",
            "<run>Signal</run>",
        )
        .unwrap();
        assert_eq!(layer.label.color.as_deref(), Some("#112233"));
        assert!(matches!(
            &layer.label.template.unwrap().parts[..],
            [TemplatePart::Text { style, .. }] if style.is_plain()
        ));
    }

    #[test]
    fn a_label_without_any_style_rules_has_no_base_font() {
        let layer = label_layer("", "<run>Signal</run>").unwrap();
        assert!(layer.label.style.is_none());
    }

    #[test]
    fn a_label_rule_with_only_size_preserves_just_that_attribute() {
        let layer = label_layer(
            "<style-rule element='datalabel'><format attr='font-size' value='11.5'/></style-rule>",
            "<run>Signal</run>",
        )
        .unwrap();
        let base = layer.label.style.unwrap();
        assert_eq!(base.font_size.as_deref(), Some("11.5"));
        assert!(base.font_family.is_none());
        assert!(base.font_weight.is_none());
    }

    #[test]
    fn a_colour_only_label_rule_has_no_base_font() {
        let layer = label_layer(
            "<style-rule element='datalabel'><format attr='color-mode' value='user'/>\
                <format attr='color' value='#445566'/></style-rule>",
            "<run>Signal</run>",
        )
        .unwrap();
        assert_eq!(layer.label.color.as_deref(), Some("#445566"));
        assert!(layer.label.style.is_none());
    }

    #[test]
    fn pane_font_size_overrides_size_but_keeps_the_worksheet_family() {
        let (layer, _) = plan_label_layer(
            BASE_FONT_RULE,
            "<style-rule element='datalabel'><format attr='font-size' value='16'/></style-rule>",
            "Text",
            "<run>Signal</run>",
        )
        .unwrap();
        let base = layer.label.style.unwrap();
        assert_eq!(base.font_size.as_deref(), Some("16"));
        assert_eq!(base.font_family.as_deref(), Some("Verdana"));
        assert_eq!(base.font_weight.as_deref(), Some("normal"));
    }

    #[test]
    fn field_scoped_fonts_are_reported_without_changing_the_base_font() {
        let (layer, diagnostics) = plan_label_layer(
            &format!(
                "{BASE_FONT_RULE}<style-rule element='datalabel'>\
                    <format attr='font-family' field='[Tone]' value='Georgia'/></style-rule>"
            ),
            "<style-rule element='datalabel'>\
                <format attr='font-size' field='[Tone]' value='24'/></style-rule>",
            "Text",
            "<run>Signal</run>",
        )
        .unwrap();
        let base = layer.label.style.unwrap();
        assert_eq!(base.font_size.as_deref(), Some("11"));
        assert_eq!(base.font_family.as_deref(), Some("Verdana"));
        let reported: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == FIELD_SCOPED_LABEL_FONT)
            .collect();
        assert_eq!(reported.len(), 2);
        assert!(reported.iter().all(|d| {
            d.support == Some(SupportLevel::Approximate)
                && d.message.contains("a font written for one field's label")
        }));
    }

    #[test]
    fn a_hidden_label_has_no_base_font() {
        let (layer, _) =
            plan_label_layer(BASE_FONT_RULE, "", "Square", "<run>Signal</run>").unwrap();
        assert!(!layer.label.shown);
        assert!(layer.label.style.is_none());
    }

    /// The layer and the label-marks diagnostics of a pane with `mark` showing labels under
    /// `formats` (Tableau's "Marks to label").
    fn label_marks(mark: &str, formats: &str) -> (Layer, Vec<String>) {
        let (layer, diagnostics) = plan_label_layer(
            "",
            &format!(
                "<style-rule element='mark'>\
                    <format attr='mark-labels-show' value='true'/>{formats}</style-rule>"
            ),
            mark,
            "<run>Signal</run>",
        )
        .unwrap();
        let reported = diagnostics
            .iter()
            .filter(|d| d.code == LABEL_MARKS)
            .map(|d| d.message.clone())
            .collect();
        (layer, reported)
    }

    #[test]
    fn line_ends_label_the_ends_the_pane_keeps() {
        let (layer, reported) = label_marks(
            "Line",
            "<format attr='mark-labels-mode' value='line-ends'/>\
                <format attr='mark-labels-line-first' value='false'/>",
        );
        assert_eq!(
            layer.label.marks,
            Some(LabelMarks::LineEnds {
                first: false,
                last: true
            })
        );
        assert!(reported.is_empty());
    }

    #[test]
    fn a_range_labels_its_extremes_over_its_scope_of_the_drawn_measure() {
        for (scope, planned) in [
            ("", LabelScope::Pane),
            (
                "<format attr='mark-labels-range-scope' value='cell'/>",
                LabelScope::Cell,
            ),
            (
                "<format attr='mark-labels-range-scope' value='table'/>",
                LabelScope::Table,
            ),
        ] {
            let (layer, reported) = label_marks(
                "Bar",
                &format!(
                    "<format attr='mark-labels-mode' value='range'/>\
                        <format attr='mark-labels-range-min' value='false'/>{scope}"
                ),
            );
            assert_eq!(
                layer.label.marks,
                Some(LabelMarks::Range {
                    min: false,
                    max: true,
                    scope: planned,
                    field: None
                })
            );
            assert!(reported.is_empty());
        }
    }

    #[test]
    fn every_mark_is_labelled_where_tableau_says_so_or_draws_text() {
        for (mark, mode) in [("Bar", "all"), ("Text", "range")] {
            let (layer, reported) = label_marks(
                mark,
                &format!("<format attr='mark-labels-mode' value='{mode}'/>"),
            );
            assert!(layer.label.shown);
            assert_eq!(layer.label.marks, None, "{mark} {mode}");
            assert!(reported.is_empty());
        }
        let (layer, reported) = label_marks("Bar", "");
        assert!(layer.label.shown);
        assert!(layer.label.marks.is_none());
        assert!(reported.is_empty());
        let (layer, _) = plan_label_layer(
            "",
            "<style-rule element='mark'>\
                <format attr='mark-labels-mode' value='line-ends'/></style-rule>",
            "Line",
            "<run>Signal</run>",
        )
        .unwrap();
        assert_eq!(layer.label.marks, None, "labels not shown");
    }

    #[test]
    fn marks_to_label_the_plan_cannot_reproduce_are_reported_and_label_every_mark() {
        for (formats, what) in [
            (
                "<format attr='mark-labels-mode' value='most-recent'/>",
                "the most-recent marks",
            ),
            (
                "<format attr='mark-labels-mode' value='range'/>\
                    <format attr='mark-labels-range-scope' value='multi-mark'/>",
                "the range over each multi-mark",
            ),
            (
                "<format attr='mark-labels-mode' value='range'/>\
                    <format attr='mark-labels-range-field' value='[none:Absent:nk]'/>",
                "the range of [none:Absent:nk], a field the view does not hold",
            ),
        ] {
            let (layer, reported) = label_marks("Line", formats);
            assert!(layer.label.shown, "{what}");
            assert_eq!(layer.label.marks, None, "{what}");
            assert_eq!(
                reported,
                [format!(
                    "labels on {what} are not planned: every mark is labelled"
                )]
            );
        }
    }

    #[test]
    fn selected_or_highlighted_mark_labels_are_hidden_and_reported_on_the_pane() {
        for (mode, which, mark) in [
            ("selection", "selected", "Line"),
            ("highlight", "highlighted", "Circle"),
        ] {
            for runs in ["<run>Signal</run>", ""] {
                let (layer, diagnostics) = plan_label_layer(
                    BASE_FONT_RULE,
                    &format!(
                        "<style-rule element='mark'>\
                            <format attr='mark-labels-show' value='true'/>\
                            <format attr='mark-labels-mode' value='{mode}'/>\
                        </style-rule>"
                    ),
                    mark,
                    runs,
                )
                .unwrap();
                assert!(!layer.label.shown, "{mode}");
                assert!(layer.label.marks.is_none());
                assert!(layer.label.style.is_none());
                if runs.is_empty() {
                    assert!(layer.label.template.is_none());
                } else {
                    assert!(matches!(
                        &layer.label.template.unwrap().parts[..],
                        [TemplatePart::Text { text, .. }] if text == "Signal"
                    ));
                }
                let findings: Vec<_> = diagnostics
                    .iter()
                    .filter(|d| d.code == LABEL_MARKS)
                    .collect();
                assert_eq!(findings.len(), 1, "{mode}, {runs:?}: {findings:?}");
                let finding = findings[0];
                assert_eq!(finding.node.as_ref(), Some(&layer.pane));
                assert_eq!(finding.severity, Severity::Info);
                assert_eq!(finding.support, Some(SupportLevel::Approximate));
                assert_eq!(
                    finding.message,
                    format!(
                        "labels on the {which} marks are not carried: the card draws no labels"
                    )
                );
            }
        }
    }

    #[test]
    fn on_demand_modes_do_not_apply_to_text_off_labels_or_a_field_rule() {
        for mode in ["selection", "highlight"] {
            for (mark, show, field, shown) in [
                ("Text", "true", "", true),
                ("Automatic", "true", "", true),
                ("Line", "false", "", false),
                ("Line", "", "", false),
                ("Line", "true", " field='[Tone]'", true),
            ] {
                let (layer, diagnostics) = plan_label_layer(
                    BASE_FONT_RULE,
                    &format!(
                        "<style-rule element='mark'>\
                            <format attr='mark-labels-show' value='{show}'/>\
                            <format attr='mark-labels-mode'{field} value='{mode}'/>\
                        </style-rule>"
                    ),
                    mark,
                    "<run>Signal</run>",
                )
                .unwrap();
                assert_eq!(layer.label.shown, shown, "{mode} {mark} {show} {field}");
                assert!(layer.label.marks.is_none());
                assert!(!diagnostics.iter().any(|d| d.code == LABEL_MARKS));
            }
        }
    }

    #[test]
    fn each_card_with_on_demand_labels_reports_on_its_own_pane() {
        let pane = |id: u8| {
            format!(
                "<pane id='{id}'><mark class='Line'/><style><style-rule element='mark'>\
                    <format attr='mark-labels-show' value='true'/>\
                    <format attr='mark-labels-mode' value='highlight'/>\
                </style-rule></style></pane>"
            )
        };
        let (layers, diagnostics) = plan_label_panes("", &(pane(1) + &pane(2))).unwrap();
        assert!(layers.iter().all(|layer| !layer.label.shown));
        let nodes: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == LABEL_MARKS)
            .filter_map(|d| d.node.as_ref())
            .collect();
        assert_eq!(nodes, [&layers[0].pane, &layers[1].pane]);
    }

    #[test]
    fn hiding_one_cards_on_demand_labels_keeps_the_other_cards_labels() {
        let (layers, diagnostics) = plan_label_panes(
            "",
            "<pane id='1'><mark class='Line'/><style><style-rule element='mark'>\
                <format attr='mark-labels-show' value='true'/>\
                <format attr='mark-labels-mode' value='selection'/>\
            </style-rule></style></pane>\
            <pane id='2'><mark class='Circle'/><style><style-rule element='mark'>\
                <format attr='mark-labels-show' value='true'/>\
                <format attr='mark-labels-mode' value='all'/>\
            </style-rule></style></pane>",
        )
        .unwrap();
        assert_eq!(layers.len(), 2);
        assert!(!layers[0].label.shown);
        assert!(layers[1].label.shown);
        let nodes: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == LABEL_MARKS)
            .filter_map(|d| d.node.as_ref())
            .collect();
        assert_eq!(nodes, [&layers[0].pane]);
    }
}
