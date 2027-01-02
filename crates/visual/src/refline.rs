//! Reference lines and bands.

use rfm_ir::visual::{
    Feature, ReferenceAggregate, ReferenceLinePlan, ReferenceScope, ReferenceStyle, ReferenceValue,
    VisualPlans,
};
use rfm_ir::workbook::style::StyleRule;
use rfm_ir::workbook::worksheet::ReferenceLine;
use rfm_ir::workbook::{ReferenceLineFormula, ReferenceLineScope, Worksheet};
use rfm_ir::{Diagnostic, DiagnosticCode, NodeId, SupportLevel};

use crate::codes;
use crate::context::Cx;
use crate::style;

pub(crate) fn plan_reference_lines(cx: &mut Cx<'_>) -> Vec<ReferenceLinePlan> {
    let ws = cx.ws;
    let mut out = Vec::new();
    for (index, pane) in ws.panes.iter().enumerate() {
        for line in &pane.reference_lines {
            cx.use_feature(Feature::ReferenceLines);
            match plan_line(cx, line) {
                Ok(value) => {
                    let band_with = line.paired_id.as_ref().and_then(|paired| {
                        pane.reference_lines
                            .iter()
                            .find(|other| other.line_id.as_ref() == Some(paired))
                            .map(|other| other.id.clone())
                    });
                    let axis = line.axis.as_ref().and_then(|a| cx.lookup(a));
                    out.push(ReferenceLinePlan {
                        id: line.id.clone(),
                        layer: u32::try_from(index).unwrap_or(u32::MAX),
                        axis,
                        value,
                        scope: scope(line.scope.as_ref()),
                        band_with,
                        label: line.label_type.clone(),
                        tooltip: line.tooltip.clone(),
                        tooltip_type: line.tooltip_type.clone(),
                        style: reference_style(&ws.style, "refline", line.line_id.as_deref()),
                        band_style: line
                            .line_id
                            .as_deref()
                            .map(|id| reference_style(&ws.style, "refband", Some(id)))
                            .filter(|_| line.paired_id.is_some())
                            .unwrap_or_default(),
                    });
                }
                Err(reason) => cx.report(
                    Feature::ReferenceLines,
                    SupportLevel::Approximate,
                    Diagnostic::warning(
                        codes::UNSUPPORTED_REFERENCE_LINE,
                        format!("a reference line is left out: {reason}"),
                    )
                    .with_node(line.id.clone()),
                ),
            }
        }
    }
    out
}

fn scope(scope: Option<&ReferenceLineScope>) -> ReferenceScope {
    match scope {
        Some(ReferenceLineScope::PerTable) => ReferenceScope::Table,
        Some(ReferenceLineScope::PerCell) => ReferenceScope::Cell,
        _ => ReferenceScope::Pane,
    }
}

fn plan_line(cx: &Cx<'_>, line: &ReferenceLine) -> Result<ReferenceValue, String> {
    if line.box_plot.is_some() {
        return Err("it is a box plot".to_owned());
    }
    let Some(formula) = &line.formula else {
        return Err("it has no formula".to_owned());
    };
    let function = match formula {
        ReferenceLineFormula::Constant => {
            if let Some(field) = line.value_field.as_ref().filter(|f| f.is_parameter()) {
                return cx
                    .lookup(field)
                    .map(|field| ReferenceValue::Parameter { field })
                    .ok_or_else(|| format!("parameter {} does not resolve", field.to_xml()));
            }
            return line
                .value
                .clone()
                .map(|value| ReferenceValue::Constant { value })
                .ok_or_else(|| "a constant line has no value".to_owned());
        }
        ReferenceLineFormula::Average => ReferenceAggregate::Average,
        ReferenceLineFormula::Median => ReferenceAggregate::Median,
        ReferenceLineFormula::Min => ReferenceAggregate::Min,
        ReferenceLineFormula::Max => ReferenceAggregate::Max,
        ReferenceLineFormula::Sum => ReferenceAggregate::Sum,
        ReferenceLineFormula::Total => ReferenceAggregate::Total,
        ReferenceLineFormula::Unknown(other) => {
            return Err(format!("formula {other} is outside the known vocabulary"));
        }
    };
    let reference = line
        .value_field
        .as_ref()
        .or(line.axis.as_ref())
        .ok_or_else(|| "it names no field".to_owned())?;
    cx.lookup(reference)
        .map(|field| ReferenceValue::Aggregate { function, field })
        .ok_or_else(|| format!("field {} does not resolve", reference.to_xml()))
}

/// A reference line of a worksheet that its plan leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostLine {
    /// Which line it is, with its formula as the workbook writes it, or that it is a box plot.
    pub detail: String,
    /// The workbook turns off both its stroke and its label: no line can be said to be missing.
    pub scale_only: bool,
}

/// The reference lines of `ws` that `plans` leaves out, in the workbook's order. A diagnostic
/// names its line by the node.
#[must_use]
pub fn lost_reference_lines(plans: &VisualPlans, ws: &Worksheet) -> Vec<LostLine> {
    let left_out = |code: &DiagnosticCode, node: &NodeId| {
        let mut diagnostics = plans.diagnostics.iter();
        diagnostics.any(|d| d.code == *code && d.node.as_ref() == Some(node))
    };
    let mut out = Vec::new();
    for (pane, card) in ws.panes.iter().enumerate() {
        for (index, line) in card.reference_lines.iter().enumerate() {
            if !left_out(&codes::UNSUPPORTED_REFERENCE_LINE, &line.id) {
                continue;
            }
            if line.box_plot.is_some() {
                // Tableau shows it whatever the styles of a line or a band say: its box and
                // whiskers have a style of their own.
                out.push(LostLine {
                    detail: format!(
                        "box plot (reference line {} of pane {}), which is not planned",
                        index + 1,
                        pane + 1
                    ),
                    scale_only: false,
                });
                continue;
            }
            let formula = line.formula.as_ref();
            // Tableau keys the strokes of a distribution by the band, those of a line by the line.
            let visible = |element: &str| {
                reference_style(&ws.style, element, line.line_id.as_deref()).line_visible
            };
            let by_band = line.paired_id.is_some()
                || matches!(formula, None | Some(ReferenceLineFormula::Unknown(_)));
            let band = by_band.then(|| visible("refband")).flatten();
            let stroke = band.or_else(|| visible("refline"));
            out.push(LostLine {
                detail: format!(
                    "reference line {} of pane {} ({}), which is not planned",
                    index + 1,
                    pane + 1,
                    formula.map_or("no formula", ReferenceLineFormula::as_xml)
                ),
                scale_only: stroke == Some(false) && line.label_type.as_deref() == Some("none"),
            });
        }
    }
    out
}

/// The format of a reference line or band: the worksheet's `element` rules without an id, then
/// those with `id`, later values overriding earlier ones. For a band (`refband`), only the rules
/// with the id count: Tableau keys a band's format by one of its edges.
fn reference_style(rules: &[StyleRule], element: &str, id: Option<&str>) -> ReferenceStyle {
    let mut out = ReferenceStyle::default();
    let general = (element == "refline")
        .then(|| style::formats(rules, element).filter(|f| f.format_id.is_none()))
        .into_iter()
        .flatten();
    let own = style::formats(rules, element)
        .filter(|f| f.format_id.is_some() && f.format_id.as_deref() == id);
    for format in general.chain(own) {
        let Some(value) = style::format_value(format) else {
            continue;
        };
        match format.attr.as_str() {
            "stroke-color" => out.stroke_color = Some(value),
            "stroke-size" => out.stroke_size = Some(value),
            "line-pattern-only" => out.pattern = Some(value),
            "line-visibility" => out.line_visible = Some(value != "off"),
            "fill-color" => out.fill = Some(value),
            "fill-above" => out.fill_above = Some(value),
            "fill-below" => out.fill_below = Some(value),
            other => {
                out.other.insert(other.to_owned(), value);
            }
        }
    }
    out
}
