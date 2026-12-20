//! Fields the summary data leaves Null on one marks layer while Tableau shows them
//! ([`LayerNullField`]).
//!
//! A worksheet with measures on a dual (or shared) axis has one marks layer per measure, and its
//! summary data one row per mark per layer, the `Measure Names` column naming the layer's
//! measure by field id. On Tableau Public, a field on the marks card for all layers came out
//! Null on every row of one layer while filled on the other's, and hovering a mark of the Null
//! layer showed the field's value in both the mark's values and the tooltip. This module finds
//! such fields from the capture alone: the hover is what confirms them.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::oracle::{LayerNullField, NativeValue, SummaryData, VisualSpecification};

/// The field id suffix of Tableau's `Measure Names` pseudo-field.
const MEASURE_NAMES_ID: &str = "[:Measure Names]";

/// The fields of a worksheet that the summary data leaves Null on every row of one marks layer
/// although they are on the marks card for all layers and filled on another layer's rows, in
/// column then layer order.
///
/// None when the worksheet has a single marks card, no shelf with several measures, or no
/// `Measure Names` column naming them. Rows whose `Measure Names` is itself Null belong to the
/// one layer no row names, when there is exactly one (Tableau leaves it Null on some views).
#[must_use]
pub fn layer_null_fields(data: &SummaryData, spec: &VisualSpecification) -> Vec<LayerNullField> {
    let [all, _, ..] = spec.marks.as_slice() else {
        return Vec::new();
    };
    let on_all: BTreeSet<&str> = all
        .encodings
        .iter()
        .filter_map(|encoding| encoding.field.as_ref()?.field_id.as_deref())
        .collect();
    let Some(measures) = [&spec.row_fields, &spec.column_fields]
        .into_iter()
        .map(|shelf| {
            shelf
                .iter()
                // A discrete measure (a parameter, say) draws headers, not an axis with a layer.
                .filter(|field| {
                    field.role.as_deref() == Some("measure")
                        && field.column_type.as_deref() != Some("discrete")
                })
                .filter_map(|field| field.field_id.as_deref())
                .collect::<Vec<&str>>()
        })
        .find(|measures| measures.len() > 1)
    else {
        return Vec::new();
    };
    let Some(names) = data.columns.iter().position(|column| {
        column
            .field_id
            .as_deref()
            .map_or(column.field_name == "Measure Names", |id| {
                id.ends_with(MEASURE_NAMES_ID)
            })
    }) else {
        return Vec::new();
    };
    let mut layers: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    let mut unnamed = Vec::new();
    for (index, row) in data.rows.iter().enumerate() {
        match row.get(names).map(|cell| &cell.value) {
            Some(NativeValue::String(id)) => {
                if let Some(layer) = measures.iter().position(|measure| measure == id) {
                    layers
                        .entry(u32::try_from(layer).unwrap_or(u32::MAX))
                        .or_default()
                        .push(index);
                }
            }
            Some(NativeValue::Null) => unnamed.push(index),
            _ => {}
        }
    }
    let missing: Vec<u32> = (0..measures.len())
        .filter_map(|layer| u32::try_from(layer).ok())
        .filter(|layer| !layers.contains_key(layer))
        .collect();
    if let ([layer], false) = (missing.as_slice(), unnamed.is_empty()) {
        layers.insert(*layer, unnamed);
    }
    if layers.len() < 2 {
        return Vec::new();
    }
    let null = |row: usize, column: usize| {
        data.rows[row]
            .get(column)
            .is_none_or(|cell| cell.value.is_null())
    };
    let mut out = Vec::new();
    for (column, field) in data.columns.iter().enumerate() {
        if column == names
            || !field
                .field_id
                .as_deref()
                .is_some_and(|id| on_all.contains(id))
        {
            continue;
        }
        for (&layer, rows) in &layers {
            let filled_elsewhere = layers
                .iter()
                .filter(|(other, _)| **other != layer)
                .any(|(_, rows)| rows.iter().any(|&row| !null(row, column)));
            if filled_elsewhere && rows.iter().all(|&row| null(row, column)) {
                out.push(LayerNullField {
                    field_name: field.field_name.clone(),
                    field_id: field.field_id.clone(),
                    layer,
                    layer_measure: measures[layer as usize].to_owned(),
                    rows: rows.len() as u64,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{Column, DataValue, Encoding, MarksSpecification, SpecField};

    use super::*;

    fn field(name: &str, id: &str, role: &str) -> SpecField {
        SpecField {
            name: name.into(),
            field_id: Some(id.into()),
            aggregation: None,
            role: Some(role.into()),
            column_type: None,
            data_type: None,
            calculated: None,
            number_format: None,
        }
    }

    fn card(kind: &str, fields: &[SpecField]) -> MarksSpecification {
        MarksSpecification {
            primitive_type: kind.into(),
            encodings: fields
                .iter()
                .map(|field| Encoding {
                    channel: "detail".into(),
                    field: Some(field.clone()),
                })
                .collect(),
        }
    }

    fn column(name: &str, id: &str) -> Column {
        Column {
            field_name: name.into(),
            field_id: Some(id.into()),
            data_type: "string".into(),
        }
    }

    fn text(value: Option<&str>) -> DataValue {
        value.map_or_else(
            || DataValue::new(NativeValue::Null, "Null"),
            |value| DataValue::new(NativeValue::String(value.into()), value),
        )
    }

    /// Two layers (bars `[py]`, a line `[cy]`), weeks on columns, `[when]` on the card for all
    /// layers and `[tip]` on the line's card only; `rows` are `(measure names, when, tip)`.
    fn worksheet(
        rows: &[(Option<&str>, Option<&str>, Option<&str>)],
    ) -> (SummaryData, VisualSpecification) {
        let py = field("SUM(PY)", "[py]", "measure");
        let cy = field("SUM(CY)", "[cy]", "measure");
        let names = field("Measure Names", "[ds].[:Measure Names]", "dimension");
        let when = field("MAX(When)", "[when]", "dimension");
        let tip = field("MAX(Tip)", "[tip]", "measure");
        let spec = VisualSpecification {
            row_fields: vec![py, cy],
            column_fields: vec![field("Week", "[week]", "dimension")],
            active_marks_index: 0,
            marks: vec![
                card("line", &[names, when.clone()]),
                card("line", &[when.clone(), tip]),
                card("bar", &[when]),
            ],
        };
        let data = SummaryData {
            columns: vec![
                column("Measure Names", "[ds].[:Measure Names]"),
                column("MAX(When)", "[when]"),
                column("MAX(Tip)", "[tip]"),
            ],
            row_count: rows.len() as u64,
            rows: rows
                .iter()
                .map(|&(names, when, tip)| vec![text(names), text(when), text(tip)])
                .collect(),
            row_limit: None,
        };
        (data, spec)
    }

    #[test]
    fn a_field_on_the_all_card_null_on_one_layer_and_filled_on_the_other_is_reported() {
        let (data, spec) = worksheet(&[
            (Some("[py]"), None, None),
            (Some("[py]"), None, None),
            (Some("[cy]"), Some("w1"), Some("t1")),
            (Some("[cy]"), Some("w2"), None),
        ]);
        // `[tip]` is Null on the bars' rows too, but it is on the line's card only: not reported.
        assert_eq!(
            layer_null_fields(&data, &spec),
            vec![LayerNullField {
                field_name: "MAX(When)".into(),
                field_id: Some("[when]".into()),
                layer: 0,
                layer_measure: "[py]".into(),
                rows: 2,
            }]
        );
    }

    #[test]
    fn a_field_null_on_every_row_or_filled_on_both_layers_is_not_reported() {
        let (data, spec) =
            worksheet(&[(Some("[py]"), None, None), (Some("[cy]"), None, Some("t1"))]);
        assert_eq!(layer_null_fields(&data, &spec), Vec::new());
        let (data, spec) = worksheet(&[
            (Some("[py]"), Some("w1"), None),
            (Some("[cy]"), None, None),
            (Some("[cy]"), Some("w2"), None),
        ]);
        assert_eq!(layer_null_fields(&data, &spec), Vec::new());
    }

    #[test]
    fn rows_without_measure_names_belong_to_the_one_layer_no_row_names() {
        let (data, spec) = worksheet(&[(None, None, None), (Some("[cy]"), Some("w1"), None)]);
        let found = layer_null_fields(&data, &spec);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].layer, found[0].rows), (0, 1));
    }

    #[test]
    fn a_discrete_measure_on_the_shelf_is_not_a_layer() {
        let (data, mut spec) =
            worksheet(&[(Some("[py]"), None, None), (Some("[cy]"), Some("w1"), None)]);
        let mut header = field("Pick", "[Parameters].[Pick]", "measure");
        header.column_type = Some("discrete".into());
        spec.row_fields.insert(0, header);
        let found = layer_null_fields(&data, &spec);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].layer, found[0].layer_measure.as_str()),
            (0, "[py]")
        );
    }

    #[test]
    fn a_single_marks_card_has_no_layers_to_compare() {
        let (data, mut spec) =
            worksheet(&[(Some("[py]"), None, None), (Some("[cy]"), Some("w1"), None)]);
        spec.marks.truncate(1);
        assert_eq!(layer_null_fields(&data, &spec), Vec::new());
    }
}
