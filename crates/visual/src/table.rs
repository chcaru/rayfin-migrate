//! The table structure: headers and axes from the shelves, the pane grid and Measure Names and
//! Values.

use std::collections::BTreeMap;

use rfm_ir::semantic::{
    AggregateFunction, DatePart, FieldKind, InstanceDerivation, MembersSource, Place,
    UnlistedMembers, UnnamedLayers, Usage,
};
use rfm_ir::visual::{
    AxisLines, AxisPlan, AxisRange, AxisScale, AxisSlot, AxisTitle, Dividers, DualAxis, Feature,
    FieldUse, HeaderLevel, LayerAxis, MeasureFold, PaneCell, PaneGrid, RangeScope, ShelfKind,
    ShelfPlan, TickSpacing, ValueFormat,
};
use rfm_ir::workbook::style::StyleRule;
use rfm_ir::workbook::worksheet::Shelf;
use rfm_ir::{Diagnostic, SupportLevel};

use crate::codes;
use crate::context::Cx;
use crate::style;

/// A field on a shelf, where it lands.
#[derive(Debug, Clone)]
pub(crate) struct ShelfEntry {
    /// The field.
    pub field: FieldUse,
    /// Its reference as written.
    pub reference: String,
    /// How many times the same reference occurs before it on the shelf.
    pub occurrence: u32,
    /// The axis it makes, as (slot, axis), when continuous.
    pub axis: Option<(u32, u32)>,
}

/// The shelves as planned, with the bookkeeping later stages need.
pub(crate) struct Table {
    pub rows: Vec<ShelfEntry>,
    pub columns: Vec<ShelfEntry>,
    pub plan_rows: ShelfPlan,
    pub plan_columns: ShelfPlan,
    pub measure_fold: Option<MeasureFold>,
}

impl Table {
    pub fn entries(&self, shelf: ShelfKind) -> &[ShelfEntry] {
        match shelf {
            ShelfKind::Rows => &self.rows,
            ShelfKind::Columns => &self.columns,
        }
    }

    pub fn shelf(&self, shelf: ShelfKind) -> &ShelfPlan {
        match shelf {
            ShelfKind::Rows => &self.plan_rows,
            ShelfKind::Columns => &self.plan_columns,
        }
    }

    /// The axis a pane's marks card names: its field reference and occurrence on the shelf.
    pub fn locate(&self, shelf: ShelfKind, reference: &str, occurrence: u32) -> Option<LayerAxis> {
        self.entries(shelf)
            .iter()
            .find(|e| e.reference == reference && e.occurrence == occurrence)
            .and_then(|e| e.axis)
            .map(|(slot, axis)| LayerAxis { shelf, slot, axis })
    }

    /// Every field on both shelves, rows first.
    pub fn all(&self) -> impl Iterator<Item = &ShelfEntry> {
        self.rows.iter().chain(&self.columns)
    }
}

const KNOWN_AXIS_ATTRIBUTES: &[&str] = &[
    "attr",
    "class",
    "domain-expand",
    "field",
    "field-type",
    "fold",
    "major-origin",
    "major-show",
    "major-spacing",
    "major-units",
    "max",
    "min",
    "minor-origin",
    "minor-show",
    "minor-spacing",
    "minor-units",
    "projection",
    "range-type",
    "reverse",
    "scale",
    "scope",
    "synchronized",
    "type",
];

pub(crate) fn plan_table(cx: &mut Cx<'_>) -> Table {
    let rows = plan_shelf(cx, &cx.ws.rows, ShelfKind::Rows);
    let columns = plan_shelf(cx, &cx.ws.cols, ShelfKind::Columns);
    let mut table = Table {
        rows: rows.0,
        columns: columns.0,
        plan_rows: rows.1,
        plan_columns: columns.1,
        measure_fold: None,
    };
    table.measure_fold = measure_fold(cx, &table);
    table
}

/// How the worksheet formats a shelf's dividers: the lines between header groups across the panes
/// (`table-div`), the line between the headers and the panes (`header-div`), and how many header
/// levels are divided (`div-level`, for the shelf's scope).
fn dividers(rules: &[StyleRule], kind: ShelfKind) -> Dividers {
    let line = |element| style::axis_line(rules, element, "stroke-color", true, kind, "", 0);
    Dividers {
        pane: line("table-div"),
        header: line("header-div"),
        level: style::formats(rules, "table-div")
            .filter(|format| {
                format.attr == "div-level"
                    && format.field.is_none()
                    && format.scope.as_deref() == Some(style::scope_name(kind))
            })
            .filter_map(|format| format.value.as_deref()?.parse().ok())
            .last(),
    }
}

/// The worksheet's `table` background colour, in lower case; absent when unset, white (Tableau's
/// default) or not a `#rrggbb` or `#rrggbbaa` colour.
pub(crate) fn background(rules: &[StyleRule]) -> Option<String> {
    let value = style::formats(rules, "table")
        .filter(|format| {
            format.attr == "background-color" && format.field.is_none() && format.scope.is_none()
        })
        .filter_map(|format| format.value.as_deref())
        .last()?
        .to_ascii_lowercase();
    let hex = value.strip_prefix('#')?;
    let colour = matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    (colour && !matches!(hex, "ffffff" | "ffffffff")).then_some(value)
}

fn plan_shelf(cx: &mut Cx<'_>, shelf: &Shelf, kind: ShelfKind) -> (Vec<ShelfEntry>, ShelfPlan) {
    let mut entries = Vec::new();
    let mut plan = ShelfPlan {
        field_labels_hidden: style::formats(&cx.ws.style, "worksheet").any(|format| {
            format.attr == "display-field-labels"
                && format.scope.as_deref() == Some(style::scope_name(kind))
                && format.value.as_deref() == Some("false")
        }),
        dividers: dividers(&cx.ws.style, kind),
        ..ShelfPlan::default()
    };
    let Some(expr) = &shelf.expr else {
        if !shelf.text.trim().is_empty() {
            cx.report(
                Feature::Table,
                SupportLevel::Unsupported,
                Diagnostic::error(
                    codes::UNPARSED_SHELF,
                    format!("the {} shelf does not parse", style::scope_name(kind)),
                )
                .with_node(cx.ws.id.clone()),
            );
        }
        return (entries, plan);
    };
    let mut seen: BTreeMap<String, u32> = BTreeMap::new();
    for reference in expr.fields() {
        let xml = reference.to_xml();
        let counter = seen.entry(xml.clone()).or_insert(0);
        let occurrence = *counter;
        *counter += 1;
        let node = cx.ws.id.clone();
        let Some(mut field) = cx.require(reference, Feature::Table, &node) else {
            continue;
        };
        // Parameters on a shelf keep their discrete headers.
        if cx.kind(&field) == Some(FieldKind::Parameter) {
            field.continuous = false;
        }
        let mut entry = ShelfEntry {
            field: field.clone(),
            reference: xml.clone(),
            occurrence,
            axis: None,
        };
        if field.continuous {
            cx.use_feature(Feature::Axes);
            let attrs = style::axis_attributes(&cx.ws.style, kind, &xml, occurrence);
            for key in attrs.keys() {
                if !KNOWN_AXIS_ATTRIBUTES.contains(&key.as_str()) {
                    unknown_axis_setting(cx, &format!("attribute {key}"));
                }
            }
            let axis = axis_plan(cx, &field, kind, &xml, occurrence, &attrs);
            let fold = attrs.get("fold").is_some_and(|v| v == "true");
            match plan.slots.last_mut() {
                Some(slot) if fold && slot.axes.len() == 1 => {
                    slot.axes.push(axis);
                    slot.dual = Some(DualAxis {
                        synchronized: attrs.get("synchronized").is_some_and(|v| v == "true"),
                        primary_on_top: style::formats(&cx.ws.style, "axis").any(|f| {
                            f.attr == "render-fold-reversed"
                                && f.field.is_none()
                                && f.value.as_deref() == Some("true")
                        }),
                    });
                    entry.axis = Some((slot.index, 1));
                }
                _ => {
                    if fold {
                        cx.report(
                            Feature::Axes,
                            SupportLevel::Approximate,
                            Diagnostic::warning(
                                codes::UNMATCHED_DUAL_AXIS,
                                format!(
                                    "the {} axis at position {} is set to fold onto no axis",
                                    style::scope_name(kind),
                                    plan.slots.len()
                                ),
                            )
                            .with_node(cx.ws.id.clone()),
                        );
                    }
                    let index = u32::try_from(plan.slots.len()).unwrap_or(u32::MAX);
                    plan.slots.push(AxisSlot {
                        index,
                        axes: vec![axis],
                        dual: None,
                    });
                    entry.axis = Some((index, 0));
                }
            }
        } else {
            cx.use_feature(Feature::Headers);
            let visible = style::field_format(&cx.ws.style, "label", "display", &xml)
                .is_none_or(|v| v != "false");
            let format = style::field_format(&cx.ws.style, "label", "text-format", &xml)
                .or_else(|| cx.column_format(&field));
            let band = |attr: &str| {
                style::field_format(&cx.ws.style, "header", attr, &xml)
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .filter(|&px| px > 0)
            };
            let (height, width) = match kind {
                ShelfKind::Columns => (band("height"), None),
                ShelfKind::Rows => (None, band("width")),
            };
            plan.headers.push(HeaderLevel {
                field,
                visible,
                format,
                height,
                width,
            });
        }
        entries.push(entry);
    }
    (entries, plan)
}

fn unknown_axis_setting(cx: &mut Cx<'_>, what: &str) {
    cx.report(
        Feature::Axes,
        SupportLevel::Approximate,
        Diagnostic::warning(
            codes::UNKNOWN_AXIS_SETTING,
            format!("axis setting {what} is outside the known vocabulary and ignored"),
        )
        .with_node(cx.ws.id.clone()),
    );
}

fn axis_plan(
    cx: &mut Cx<'_>,
    field: &FieldUse,
    kind: ShelfKind,
    xml: &str,
    occurrence: u32,
    attrs: &BTreeMap<String, String>,
) -> AxisPlan {
    let rules = &cx.ws.style;
    let format = |attr: &str| style::axis_format(rules, attr, kind, xml, occurrence);
    let title = AxisTitle {
        authored: format("title"),
        default: default_title(cx, field),
        subtitle: format("subtitle"),
    };
    let visible = format("display").is_none_or(|v| v != "false");
    let get = |key: &str| attrs.get(key).cloned();
    let mut range_scope = RangeScope::Shared;
    let include_zero = attrs.get("domain-expand").is_none_or(|v| v != "false");
    let range = match attrs.get("range-type").map(String::as_str) {
        None | Some("automatic" | "uniform") => AxisRange::Automatic { include_zero },
        Some("independent") => {
            range_scope = RangeScope::Independent;
            AxisRange::Automatic { include_zero }
        }
        Some("fixed") => match (get("min"), get("max")) {
            (Some(min), Some(max)) => AxisRange::Fixed { min, max },
            (Some(min), None) => AxisRange::FixedMin { min },
            (None, Some(max)) => AxisRange::FixedMax { max },
            (None, None) => AxisRange::Automatic { include_zero },
        },
        Some("fixedmin") => get("min").map_or(AxisRange::Automatic { include_zero }, |min| {
            AxisRange::FixedMin { min }
        }),
        Some("fixedmax") => get("max").map_or(AxisRange::Automatic { include_zero }, |max| {
            AxisRange::FixedMax { max }
        }),
        Some(other) => {
            let other = other.to_owned();
            unknown_axis_setting(cx, &format!("range type {other}"));
            AxisRange::Automatic { include_zero }
        }
    };
    let scale = match attrs.get("scale").map(String::as_str) {
        None | Some("linear") => AxisScale::Linear,
        Some("log") => AxisScale::Logarithmic,
        Some(other) => {
            let other = other.to_owned();
            unknown_axis_setting(cx, &format!("scale {other}"));
            AxisScale::Linear
        }
    };
    let ticks = TickSpacing {
        major_spacing: get("major-spacing"),
        major_origin: get("major-origin"),
        major_units: get("major-units"),
        major_visible: attrs.get("major-show").map(|v| v == "true"),
        minor_spacing: get("minor-spacing"),
        minor_origin: get("minor-origin"),
        minor_units: get("minor-units"),
        minor_visible: attrs.get("minor-show").map(|v| v == "true"),
    };
    let has_ticks = ticks != TickSpacing::default();
    AxisPlan {
        field: field.clone(),
        title,
        visible,
        range,
        range_scope,
        reversed: attrs.get("reverse").is_some_and(|v| v == "true"),
        scale,
        tick_format: style::field_format(&cx.ws.style, "label", "text-format", xml)
            .or_else(|| cx.column_format(field)),
        ticks: has_ticks.then_some(ticks),
        lines: AxisLines {
            ruler: style::axis_line(rules, "axis", "stroke-color", true, kind, xml, occurrence),
            ticks: style::axis_line(rules, "axis", "tick-color", false, kind, xml, occurrence),
            grid: style::axis_line(
                rules,
                "gridline",
                "stroke-color",
                true,
                kind,
                xml,
                occurrence,
            ),
            zero: style::axis_line(
                rules,
                "zeroline",
                "stroke-color",
                true,
                kind,
                xml,
                occurrence,
            ),
        },
        // Tableau sizes the band to the stored value exactly, title included (measured on 50 axes
        // of public workbooks and the samples that store one; see docs/spikes/chart-fidelity.md).
        size: format(match kind {
            ShelfKind::Columns => "height",
            ShelfKind::Rows => "width",
        })
        .and_then(|v| v.parse().ok())
        .filter(|&px: &u32| px > 0),
    }
}

/// The title Tableau derives for an axis from its field.
pub(crate) fn default_title(cx: &Cx<'_>, field: &FieldUse) -> String {
    if cx.kind(field) == Some(FieldKind::MeasureValues) {
        return "Value".to_owned();
    }
    let name = cx.display_name(field);
    let Some(instance) = cx.instance(field) else {
        return name;
    };
    match &instance.derivation {
        InstanceDerivation::Aggregate { function } => match function {
            AggregateFunction::Avg => format!("Avg. {name}"),
            AggregateFunction::Min => format!("Min. {name}"),
            AggregateFunction::Max => format!("Max. {name}"),
            AggregateFunction::Median => format!("Median {name}"),
            AggregateFunction::Count => format!("Count of {name}"),
            AggregateFunction::CountD => format!("Distinct count of {name}"),
            AggregateFunction::Stdev => format!("Std. dev. of {name}"),
            AggregateFunction::StdevP => format!("Std. dev. (pop.) of {name}"),
            AggregateFunction::Var => format!("Variance of {name}"),
            AggregateFunction::VarP => format!("Variance (pop.) of {name}"),
            _ => name,
        },
        InstanceDerivation::DateTrunc { part } | InstanceDerivation::DatePart { part } => {
            format!("{} of {name}", part_name(*part))
        }
        _ => name,
    }
}

const fn part_name(part: DatePart) -> &'static str {
    match part {
        DatePart::Year => "Year",
        DatePart::Quarter => "Quarter",
        DatePart::Month => "Month",
        DatePart::My => "Month / Year",
        DatePart::Week => "Week",
        DatePart::Weekday => "Weekday",
        DatePart::Day | DatePart::Mdy => "Day",
        DatePart::Hour => "Hour",
        DatePart::Minute => "Minute",
        DatePart::Second => "Second",
        #[allow(unreachable_patterns, reason = "the date part vocabulary may grow")]
        _ => "Date",
    }
}

/// The measures Measure Names and Values fold, from the Measure Names filter.
fn measure_fold(cx: &mut Cx<'_>, table: &Table) -> Option<MeasureFold> {
    let mut names = None;
    let mut values = None;
    let in_view = table
        .all()
        .map(|e| e.field.clone())
        .chain(channel_fields(cx));
    for field in in_view {
        match cx.kind(&field) {
            Some(FieldKind::MeasureNames) if names.is_none() => names = Some(field),
            Some(FieldKind::MeasureValues) if values.is_none() => values = Some(field),
            _ => {}
        }
    }
    if names.is_none() && values.is_none() {
        return None;
    }
    cx.use_feature(Feature::MeasureFold);
    let listed = match cx.model.measure_members(cx.sem, &cx.ws.sorts) {
        Ok(listed) => listed,
        Err(why) => {
            let message = match why {
                UnlistedMembers::NoFilter => "Measure Names or Values is in the view without a filter that lists its measures".to_owned(),
                UnlistedMembers::Layers(why) => {
                    let why = match why {
                        UnnamedLayers::AxisMeasures { pane } => {
                            format!("layer {pane} has no axis measure or several")
                        }
                        UnnamedLayers::SharedMeasure { .. } => {
                            "two layers draw the same axis measure".to_owned()
                        }
                        UnnamedLayers::OneLayer => "the view has one layer".to_owned(),
                    };
                    format!(
                        "Measure Names is in the view without Measure Values, and what names its marks is not established: {why}"
                    )
                }
            };
            cx.report(
                Feature::MeasureFold,
                SupportLevel::Approximate,
                Diagnostic::warning(codes::MEASURE_FOLD_MEMBERS, message)
                    .with_node(cx.ws.id.clone()),
            );
            return Some(MeasureFold {
                measures: Vec::new(),
                names,
                values,
                formats: Vec::new(),
            });
        }
    };
    let mut measures = Vec::new();
    let mut formats = Vec::new();
    for member in &listed.members {
        // The reference that lists the member: in the filter, or its first use.
        let at_source = |u: &&Usage| match &listed.source {
            MembersSource::Filter { filter } => {
                matches!(&u.place, Place::Filter { filter: f } if f == filter)
            }
            MembersSource::Layers => true,
        };
        let Some(reference) = cx
            .sem
            .usages
            .iter()
            .filter(|u| u.field.instance.as_ref() == Some(member))
            .find(at_source)
            .map(|u| u.field.reference.clone())
        else {
            continue;
        };
        let Some(field) = cx.lookup(&reference) else {
            continue;
        };
        if measures.contains(&field) {
            continue;
        }
        let format = style::measure_member_format(cx.workbook, cx.ws, &reference, cx.field(&field));
        if let Some(format) = format {
            formats.push(ValueFormat {
                instance: field.instance.clone(),
                format,
            });
        }
        measures.push(field);
    }
    formats.sort_by(|a: &ValueFormat, b| a.instance.cmp(&b.instance));
    Some(MeasureFold {
        measures,
        names,
        values,
        formats,
    })
}

/// Fields on the channels of every pane, resolved, in document order.
fn channel_fields(cx: &Cx<'_>) -> Vec<FieldUse> {
    cx.ws
        .panes
        .iter()
        .flat_map(|pane| pane.encodings.iter())
        .filter_map(|encoding| cx.lookup(&encoding.field))
        .collect()
}

/// The grid of panes and the layers each cell draws.
pub(crate) fn grid(table: &Table, layer_axes: &[Option<LayerAxis>]) -> PaneGrid {
    let row_slots = &table.plan_rows.slots;
    let column_slots = &table.plan_columns.slots;
    let rows = u32::try_from(row_slots.len().max(1)).unwrap_or(u32::MAX);
    let columns = u32::try_from(column_slots.len().max(1)).unwrap_or(u32::MAX);
    let all_cards: Vec<u32> = layer_axes
        .iter()
        .enumerate()
        .filter(|(_, axis)| axis.is_none())
        .filter_map(|(i, _)| u32::try_from(i).ok())
        .collect();
    let fallback = all_cards.first().copied().unwrap_or(0);
    let mut cells = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            let row_slot = row_slots.get(row as usize).map(|s| s.index);
            let column_slot = column_slots.get(column as usize).map(|s| s.index);
            let mut layers = Vec::new();
            for (shelf, slot) in [
                (ShelfKind::Rows, row_slot),
                (ShelfKind::Columns, column_slot),
            ] {
                let Some(slot) = slot else { continue };
                let targeted = layer_axes
                    .iter()
                    .flatten()
                    .any(|a| a.shelf == shelf && a.slot == slot);
                if !targeted {
                    continue;
                }
                let plan = table.shelf(shelf).slots.get(slot as usize);
                let count = plan.map_or(1, |p| p.axes.len());
                let mut slot_layers = Vec::new();
                for axis in 0..count {
                    let axis = u32::try_from(axis).unwrap_or(u32::MAX);
                    let card = layer_axes
                        .iter()
                        .position(|a| a.as_ref() == Some(&LayerAxis { shelf, slot, axis }))
                        .and_then(|i| u32::try_from(i).ok())
                        .unwrap_or(fallback);
                    slot_layers.push(card);
                }
                if plan
                    .and_then(|p| p.dual.as_ref())
                    .is_some_and(|d| d.primary_on_top)
                {
                    slot_layers.reverse();
                }
                for card in slot_layers {
                    if !layers.contains(&card) {
                        layers.push(card);
                    }
                }
            }
            if layers.is_empty() {
                if all_cards.is_empty() {
                    if !layer_axes.is_empty() {
                        layers.push(0);
                    }
                } else {
                    layers.extend(all_cards.iter().copied());
                }
            }
            cells.push(PaneCell {
                row,
                column,
                row_slot,
                column_slot,
                layers,
            });
        }
    }
    PaneGrid {
        rows,
        columns,
        cells,
    }
}
