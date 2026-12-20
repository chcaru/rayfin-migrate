//! A header sorted by a field the view draws nowhere (`plan/tests/fixtures/view_order_values.twb`):
//! the app orders it by the query's column for that field, or by the value the planner returns
//! per member ([`rfm_ir::plan::OrderValue`]) where the field's aggregate over the rows the view
//! draws does not give it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::path::PathBuf;

use rfm_assemble::data::DataQueries;
use rfm_ir::app::{AppInput, HeaderSort, QueryField, SortAggregate};
use rfm_plan::{NameMap, PlanOptions, plan};

fn assemble() -> AppInput {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../plan/tests/fixtures/view_order_values.twb");
    let prepared = rfm_assemble::stages::prepare(&file, None).unwrap();
    let names = NameMap::synthetic(&prepared.workbook);
    let planning = plan(&prepared.model, &names, &PlanOptions::default());
    let data = DataQueries::from_plan(&planning.plan);
    rfm_assemble::build(&prepared.inputs(None).with_data(&data))
}

/// The sort of the sheet's header of `Area`, the query field it orders by, and whether a note
/// says the sheet's member order needs a value the query does not give.
fn area_sort<'a>(input: &'a AppInput, name: &str) -> (&'a HeaderSort, &'a QueryField, bool) {
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no sheet {name}"));
    let query = input.query(&sheet.query).expect("the sheet's query");
    let chart = sheet.chart.as_ref().expect("drawn");
    let (sort, field) = chart
        .headers
        .iter()
        .find_map(|h| {
            let header = query.fields.iter().find(|f| f.key == h.field)?;
            if !header.column.contains("Area") {
                return None;
            }
            let sort = h.sort.as_ref()?;
            let HeaderSort::Field { field, .. } = sort else {
                return None;
            };
            Some((sort, query.fields.iter().find(|f| &f.key == field)?))
        })
        .unwrap_or_else(|| panic!("{name}: Area is not sorted by a query field"));
    let refused = input
        .diagnostics
        .iter()
        .any(|d| d.code.as_str() == "ASM0117" && d.node.as_ref() == Some(&sheet.id));
    (sort, field, refused)
}

#[test]
fn a_header_is_ordered_by_a_returned_field_the_view_does_not_draw() {
    let input = assemble();
    let (sort, field, refused) = area_sort(&input, "Average Not Returned");
    assert!(
        matches!(
            sort,
            HeaderSort::Field {
                aggregate: None,
                ..
            }
        ),
        "{sort:?}"
    );
    assert_eq!(field.tableau_id, "[federated.shop].[avg:Amount:qk]");
    assert!(!refused);
}

#[test]
fn a_header_over_finer_rows_is_ordered_by_its_value_per_member() {
    let input = assemble();
    for (name, nested) in [
        ("Count Over Finer Rows", false),
        ("Nested Within Channel", true),
    ] {
        let (sort, field, refused) = area_sort(&input, name);
        // The value repeats on every row of a member: their maximum is it.
        assert!(
            matches!(sort, HeaderSort::Field { aggregate: Some(SortAggregate::Max), nested: n, .. } if *n == nested),
            "{name}: {sort:?}"
        );
        assert_eq!(field.tableau_id, "", "{name}");
        assert!(field.column.ends_with("(order)]"), "{name}: {field:?}");
        assert!(!refused, "{name}");
    }
}
