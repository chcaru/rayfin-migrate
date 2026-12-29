//! Lower the five supported shapes to the existing planless chart grammar.

use rfm_ir::app::{
    ChartSpec, ColorSpec, FieldUseSpec, LayerSpec, QueryFieldRole, QueryFieldType, ShelfItem,
    TableauFormatPrecision,
};

use super::query::{Aggregate, By, Field, Ready};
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
        Shape::Treemap => "tile",
    });
    match shape {
        Shape::Card => layer.label.push(field(VALUE, true)),
        Shape::Treemap => {
            let group = field(&group_alias(0), false);
            layer.size = Some(field(VALUE, true));
            layer.label.push(group.clone());
            layer.tooltip.extend([group, field(VALUE, true)]);
            layer.label_color = Some(owned("#ffffff"));
            layer.border = Some(owned("#ffffff"));
        }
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
        label_side: None,
        tooltip: vec![],
        tooltip_text: None,
        detail: vec![],
        path: None,
        angle: None,
        stack: None,
        opacity: None,
        blank_shape: false,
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
    pub(super) format: Option<&'a str>,
    pub(super) precision: Option<TableauFormatPrecision>,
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
                group.format,
                Some(precision(group.field.data_type, None)),
            )
        })
        .collect();
    fields.push(result(
        owned(VALUE),
        query.value.label,
        QueryFieldType::Number,
        Measure,
        query.value.format,
        Some(precision(
            query.value.field.data_type,
            query.value.aggregate,
        )),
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
                None,
                None,
            ));
        }
    }
    fields
}

pub(super) fn is_extra(query: &Ready<'_>, field: Field<'_>) -> bool {
    !query.groups.iter().any(|group| group.field == field)
}

fn result<'a>(
    key: String,
    name: &'a str,
    kind: QueryFieldType,
    role: QueryFieldRole,
    format: Option<&'a str>,
    precision: Option<TableauFormatPrecision>,
) -> ResultField<'a> {
    ResultField {
        key,
        name,
        kind,
        role,
        format,
        precision,
    }
}

fn precision(data_type: Option<&str>, aggregate: Option<Aggregate>) -> TableauFormatPrecision {
    use TableauFormatPrecision::{Double, Fixed, Whole};

    if matches!(aggregate, Some(Aggregate::Count | Aggregate::CountDistinct)) {
        return Whole;
    }
    let data_type = data_type.unwrap_or_default();
    if data_type.eq_ignore_ascii_case("double")
        || (data_type.eq_ignore_ascii_case("int64") && aggregate == Some(Aggregate::Average))
    {
        Double
    } else if data_type.eq_ignore_ascii_case("decimal") {
        Fixed
    } else {
        Whole
    }
}

fn field_type(field: Field<'_>) -> QueryFieldType {
    match field.data_type {
        Some(value) if super::query::numeric(value) => QueryFieldType::Number,
        Some(value) if value.eq_ignore_ascii_case("dateTime") => QueryFieldType::Date,
        _ => QueryFieldType::String,
    }
}

#[cfg(test)]
mod tests {
    use super::{Aggregate::*, TableauFormatPrecision::*, precision};

    #[test]
    fn pattern_precision_follows_the_result_type() {
        for (ty, aggregate, expected) in [
            (Some("double"), None, Double),
            (Some("double"), Some(Max), Double),
            (Some("double"), Some(CountDistinct), Whole),
            (Some("int64"), Some(Average), Double),
            (Some("int64"), Some(Sum), Whole),
            (Some("DECIMAL"), Some(Average), Fixed),
            (None, None, Whole),
            (Some("variant"), None, Whole),
        ] {
            assert_eq!(precision(ty, aggregate), expected, "{ty:?} {aggregate:?}");
        }
    }
}
