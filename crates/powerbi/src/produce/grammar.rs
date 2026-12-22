//! Lower the four supported shapes to the existing planless chart grammar.

use rfm_ir::app::{
    ChartSpec, ColorSpec, FieldUseSpec, LayerSpec, QueryFieldRole, QueryFieldType, ShelfItem,
};

use super::query::{By, Field, Ready};
use super::{Shape, owned};

pub(super) const VALUE: &str = "value0";

pub(super) fn group_alias(index: usize) -> String {
    format!("group{index}")
}

pub(super) fn sort_alias(index: usize) -> String {
    format!("sort{index}")
}

pub(super) fn chart(shape: Shape, query: &Ready<'_>) -> ChartSpec {
    let mut chart = ChartSpec {
        title: None,
        rows: vec![],
        columns: vec![],
        layers: vec![],
        axes: vec![],
        headers: vec![],
        references: vec![],
        dividers: vec![],
        measure_values: None,
        grain: None,
        background: None,
        pane_border: None,
        map: None,
    };
    let mut layer = layer(match shape {
        Shape::Card => "text",
        Shape::Bar | Shape::Column => "bar",
        Shape::Line => "line",
    });
    match shape {
        Shape::Card => layer.label.push(field(VALUE, true)),
        Shape::Bar | Shape::Column | Shape::Line => {
            let group = group_alias(0);
            let category = discrete(&group);
            let axis = ShelfItem::Continuous {
                field: owned(VALUE),
            };
            (chart.rows, chart.columns) = if shape == Shape::Bar {
                (vec![category], vec![axis])
            } else {
                (vec![axis], vec![category])
            };
            layer.measure = Some(owned(VALUE));
            layer.tooltip.push(field(&group, false));
            if shape == Shape::Line {
                if query.groups.len() == 2 {
                    let series = group_alias(1);
                    layer.tooltip.push(field(&series, false));
                    layer.color = Some(ColorSpec::Field {
                        field: series,
                        continuous: false,
                    });
                }
                layer.markers = true;
            }
            layer.tooltip.push(field(VALUE, true));
        }
    }
    chart.layers.push(layer);
    chart
}

fn discrete(name: &str) -> ShelfItem {
    ShelfItem::Discrete { field: owned(name) }
}

fn field(name: &str, continuous: bool) -> FieldUseSpec {
    FieldUseSpec {
        field: owned(name),
        continuous,
    }
}

fn layer(mark: &str) -> LayerSpec {
    LayerSpec {
        plan_layer: 0,
        mark: owned(mark),
        measure: None,
        color: None,
        size: None,
        shape: None,
        label: vec![],
        labels_hidden: false,
        label_text: None,
        label_color: None,
        label_font_size: None,
        label_font_family: None,
        label_bold: None,
        label_marks: None,
        tooltip: vec![],
        tooltip_text: None,
        detail: vec![],
        path: None,
        angle: None,
        stack: None,
        opacity: None,
        grain: None,
        line_width: None,
        band: None,
        pie_diameter: None,
        markers: false,
        border: None,
    }
}

pub(super) struct ResultField<'a> {
    pub(super) key: String,
    pub(super) name: &'a str,
    pub(super) kind: QueryFieldType,
    pub(super) role: QueryFieldRole,
}

pub(super) fn fields<'a>(query: &Ready<'a>) -> Vec<ResultField<'a>> {
    use QueryFieldRole::{Dimension, Measure};
    let mut fields: Vec<_> = query
        .groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            result(
                group_alias(index),
                group.label,
                field_type(group.field),
                Dimension,
            )
        })
        .collect();
    fields.push(result(
        owned(VALUE),
        query.value.label,
        QueryFieldType::Number,
        Measure,
    ));
    for (index, order) in query.order.iter().enumerate() {
        if let By::Column(field) = order.by
            && is_extra(query, field)
        {
            fields.push(result(
                sort_alias(index),
                "Order",
                field_type(field),
                Dimension,
            ));
        }
    }
    fields
}

pub(super) fn is_extra(query: &Ready<'_>, field: Field<'_>) -> bool {
    !query.groups.iter().any(|group| group.field == field)
}

fn result(key: String, name: &str, kind: QueryFieldType, role: QueryFieldRole) -> ResultField<'_> {
    ResultField {
        key,
        name,
        kind,
        role,
    }
}

fn field_type(field: Field<'_>) -> QueryFieldType {
    match field.data_type {
        Some(value) if super::query::numeric(value) => QueryFieldType::Number,
        Some(value) if value.eq_ignore_ascii_case("dateTime") => QueryFieldType::Date,
        _ => QueryFieldType::String,
    }
}
