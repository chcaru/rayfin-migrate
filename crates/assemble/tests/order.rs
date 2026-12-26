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
use rfm_ir::app::{AppInput, HeaderSort, QueryField, QueryFieldType, SortAggregate};
use rfm_ir::plan::DataPlan;
use rfm_ir::visual::Direction;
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

const TWO_GRAINS: &str = "Two Grains Sorted";
const SUM: &str = "[sum:Amount:qk]";

fn pane_order(using: &str, columns: &str, instance: &str, both_arms: bool) -> (DataPlan, AppInput) {
    let fixture = include_str!("../../plan/tests/fixtures/view_order_values.twb");
    let (before, sorted) = fixture
        .split_once("<worksheet name='Two Grains Sorted'>")
        .unwrap();
    let (sorted, after) = sorted.split_once("</worksheet>").unwrap();
    let tip = format!("<tooltip column='[federated.shop].{using}' />");
    let header_only = using == "[usr:Calc_Ratio:qk]";
    let fine = if header_only {
        "<color column='[federated.shop].[:Measure Names]' />"
    } else if using == "[avg:Amount:qk]" || (using == SUM && !both_arms) {
        ""
    } else {
        &tip
    };
    let sorted = sorted
        .replace(
            "direction='DESC' using='[federated.shop].[sum:Amount:qk]'",
            &format!("direction='DESC' using='[federated.shop].{using}'"),
        )
        .replace(
            "</datasource-dependencies>",
            &format!("{columns}{instance}</datasource-dependencies>"),
        )
        .replace(
            "<tooltip column='[federated.shop].[sum:Amount:qk]' />",
            fine,
        );
    let sorted = if header_only {
        sorted
            .replace("<color column='[federated.shop].[none:Channel:nk]' />", "")
            .replace(
                "[federated.shop].[sum:Amount:qk]",
                "[federated.shop].[usr:Calc_Ratio:qk]",
            )
    } else if using == SUM && !both_arms {
        sorted
            .replace("<color column='[federated.shop].[none:Channel:nk]' />", "")
            .replace(
                "</pane>\n        </panes>",
                "<encodings><color column='[federated.shop].[none:Channel:nk]' /></encodings></pane>\n        </panes>",
            )
    } else {
        sorted
    };
    let before = before
            .replacen("<extract count=", &format!("{columns}<extract count="), 1)
            .replacen("<remote-name>Customer</remote-name>", "<remote-name>Customer</remote-name><collation flag='0' name='binary' />", 1)
            .replacen("</metadata-records>", "<metadata-record class='column'><remote-name>Sold On</remote-name><local-name>[Sold On]</local-name><parent-name>[Extract]</parent-name><local-type>date</local-type></metadata-record></metadata-records>", 1)
            .replacen("</datasource>", "<object-graph><objects><object caption='Orders' id='Orders_0A1B2C3D'><properties context=''><relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' /></properties></object></objects></object-graph></datasource>", 1);
    let fixture =
        format!("{before}<worksheet name='Two Grains Sorted'>{sorted}</worksheet>{after}");
    let raw = rfm_tableau::read(
        std::io::Cursor::new(fixture.as_bytes()),
        "Sort.twb",
        &rfm_tableau::Limits::default(),
    )
    .unwrap();
    let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let layout = rfm_layout::plan(&workbook, &model, &rfm_layout::Options::default()).plan;
    let visual = rfm_visual::plan(&workbook, &model, None);
    let planning = plan(
        &model,
        &NameMap::synthetic(&workbook),
        &PlanOptions::default(),
    )
    .plan;
    let data = DataQueries::from_plan(&planning);
    let input = rfm_assemble::build(&rfm_assemble::Inputs {
        workbook: &workbook,
        model: &model,
        layout: &layout,
        visual: &visual,
        capture: None,
        evidence: None,
        assets: &Default::default(),
        data: Some(&data),
        maps: false,
    });
    (planning, input)
}

fn assert_pane_order(
    using: &str,
    columns: &str,
    instance: &str,
    both_arms: bool,
    expected: Option<(Option<SortAggregate>, QueryFieldType)>,
) {
    let (plan, input) = pane_order(using, columns, instance, both_arms);
    let planned = plan
        .worksheets
        .iter()
        .find(|w| w.name == TWO_GRAINS)
        .unwrap();
    let query = planned
        .query
        .as_ref()
        .unwrap_or_else(|| panic!("{using}: {:?}", planned.blockers));
    assert_eq!(query.grains.len(), 2, "{using}");
    let column = query
        .result
        .iter()
        .find(|r| r.oracle_field.ends_with(using))
        .unwrap();
    let rfm_ir::plan::ResultSource::Measure { name } = &column.source else {
        panic!("{using} is not returned as a measure");
    };
    if using == "[usr:Calc_Ratio:qk]" {
        assert!(query.grains.iter().all(|grain| grain.group_by.len() == 1));
        assert_eq!(
            query
                .grains
                .iter()
                .filter(|g| g.measures.contains(name))
                .count(),
            1
        );
    } else {
        for grain in &query.grains {
            assert_eq!(
                grain.measures.contains(name),
                both_arms || grain.group_by.len() > 1,
                "{using}: {:?}",
                grain.group_by
            );
        }
        if using == SUM && !both_arms {
            assert!(!query.grains[0].measures.contains(name));
            assert!(query.grains[1].measures.contains(name));
        }
    }
    if expected.is_none() {
        let [note] = planned.order_values_left_out.as_slice() else {
            panic!("{using}: expected the planner's omission");
        };
        assert_eq!(note.reason.construct, "orderValue:paneGrains", "{using}");
        let sheet = input.sheets.iter().find(|s| s.name == TWO_GRAINS).unwrap();
        let chart = sheet.chart.as_ref().unwrap();
        assert!(
            chart.headers.iter().all(|h| h.sort.is_none()),
            "{using}: unexpected drawn sort"
        );
        assert!(
            input
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "ASM0117"
                    && d.node.as_ref() == Some(&sheet.id)
                    && d.message.contains("rows of several grains do not give")),
            "{using}: missing assembler omission"
        );
        return;
    }
    let (aggregate, field_type) = expected.unwrap();
    let (sort, field, refused) = area_sort(&input, TWO_GRAINS);
    assert!(
        matches!(sort, HeaderSort::Field { aggregate: a, direction: Direction::Descending, .. } if *a == aggregate),
        "{using}: {sort:?}"
    );
    assert!(!refused, "{using}: stale assembler note");
    assert!(
        planned.order_values_left_out.is_empty(),
        "{using}: stale planner note"
    );
    assert!(field.tableau_id.ends_with(using), "{using}: {field:?}");
    assert_eq!(field.value_type, field_type);
}

#[test]
fn sum_returned_on_the_second_arm_orders_the_header() {
    assert_pane_order(SUM, "", "", false, Some((None, QueryFieldType::Number)));
}

#[test]
fn sum_returned_on_both_arms_orders_the_header_without_a_note() {
    assert_pane_order(SUM, "", "", true, Some((None, QueryFieldType::Number)));
}

#[test]
fn tableau_object_id_count_orders_the_header() {
    assert_pane_order(
        "[__tableau_internal_object_id__].[cnt:Orders_0A1B2C3D:qk]",
        "<column caption='Orders' datatype='table' name='[__tableau_internal_object_id__].[Orders_0A1B2C3D]' role='measure' type='quantitative' />",
        "<column-instance column='[__tableau_internal_object_id__].[Orders_0A1B2C3D]' derivation='Count' name='[__tableau_internal_object_id__].[cnt:Orders_0A1B2C3D:qk]' pivot='key' type='quantitative' />",
        false,
        Some((None, QueryFieldType::Number)),
    );
}

#[test]
fn two_grain_average_keeps_both_notes() {
    assert_pane_order("[avg:Amount:qk]", "", "", false, None);
}

#[test]
fn two_grain_distinct_count_keeps_both_notes() {
    assert_pane_order("[ctd:Customer:qk]", "", "", false, None);
}

#[test]
fn ratio_returned_only_on_the_header_grain_keeps_both_notes() {
    assert_pane_order(
        "[usr:Calc_Ratio:qk]",
        "<column datatype='real' name='[Calc_Ratio]' role='measure' type='quantitative'><calculation class='tableau' formula='SUM([Amount]) / COUNT([Amount])' /></column>",
        "<column-instance column='[Calc_Ratio]' derivation='User' name='[usr:Calc_Ratio:qk]' pivot='key' type='quantitative' />",
        false,
        None,
    );
}

fn assert_extremum(derivation: &str, aggregate: SortAggregate, date: bool) {
    let (field, columns, field_type) = if date {
        (
            "Sold On",
            "<column datatype='date' name='[Sold On]' role='dimension' type='ordinal' />",
            QueryFieldType::Date,
        )
    } else {
        ("Customer", "", QueryFieldType::String)
    };
    let using = format!("[{}:{field}:ok]", derivation.to_ascii_lowercase());
    let instance = format!(
        "<column-instance column='[{field}]' derivation='{derivation}' name='{using}' pivot='key' type='ordinal' />"
    );
    assert_pane_order(
        &using,
        columns,
        &instance,
        false,
        Some((Some(aggregate), field_type)),
    );
}

#[test]
fn minimum_orders_headers_by_the_earliest_date() {
    assert_extremum("Min", SortAggregate::Min, true);
}

#[test]
fn minimum_orders_headers_by_the_least_text() {
    assert_extremum("Min", SortAggregate::Min, false);
}

#[test]
fn maximum_orders_headers_by_the_latest_date() {
    assert_extremum("Max", SortAggregate::Max, true);
}

#[test]
fn maximum_orders_headers_by_the_greatest_text() {
    assert_extremum("Max", SortAggregate::Max, false);
}
