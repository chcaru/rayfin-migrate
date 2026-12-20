#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Scenario steps as worksheet filters, on the synthetic workbook of `rfm-plan`'s variants.

use std::io::Cursor;

use rfm_ir::oracle::{FilterUpdateMode, NativeValue, Step};
use rfm_ir::plan::{FilterPredicate, LodRealization, QueryPlan};
use rfm_ir::semantic::SemanticModel;
use rfm_ir::workbook::Workbook;
use rfm_pipeline::scenario::apply;
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("../../plan/tests/fixtures/lod_variants.twb");

fn load() -> (Workbook, SemanticModel) {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Variants.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    (workbook, model)
}

fn filter(worksheet: &str, field: &str, values: &[&str], exclude: bool) -> Step {
    Step::ApplyCategoricalFilter {
        worksheet: worksheet.into(),
        field: field.into(),
        values: values
            .iter()
            .map(|v| NativeValue::String((*v).into()))
            .collect(),
        mode: FilterUpdateMode::Replace,
        exclude,
    }
}

fn query(
    workbook: &Workbook,
    model: &SemanticModel,
    worksheet: &str,
    deviation: Option<Deviation>,
) -> QueryPlan {
    let options = PlanOptions {
        deviation,
        ..PlanOptions::default()
    };
    let planning = plan(model, &NameMap::synthetic(workbook), &options);
    let sheet = planning
        .plan
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .unwrap();
    sheet
        .query
        .clone()
        .unwrap_or_else(|| panic!("{worksheet} is not planned: {:?}", sheet.blockers))
}

fn strings(predicate: &FilterPredicate) -> String {
    serde_json::to_string(predicate).unwrap()
}

#[test]
fn a_categorical_filter_replaces_the_worksheet_filter_on_the_column() {
    let (workbook, model) = load();
    let sheet = "Exclude Filter On Excluded";
    let before = query(&workbook, &model, sheet, None);
    assert_eq!(before.filters.len(), 1);

    let model = apply(&model, "s", &[filter(sheet, "Channel", &["Retail"], false)]).unwrap();
    let after = query(&workbook, &model, sheet, None);
    assert_eq!(after.filters.len(), 1);
    assert_eq!(after.filters[0].column, before.filters[0].column);
    assert!(matches!(
        after.filters[0].predicate,
        FilterPredicate::In { .. }
    ));
    assert!(strings(&after.filters[0].predicate).contains("Retail"));
    assert!(!strings(&after.filters[0].predicate).contains("Wholesale"));
    // The EXCLUDE still applies the (new) filter on its excluded column again.
    let LodRealization::Query { reapply, .. } = &after.lods[0].realization else {
        panic!("EXCLUDE is computed in the query");
    };
    assert_eq!(reapply, &vec![after.filters[0].filter.clone()]);
}

#[test]
fn a_new_filter_is_added_and_a_cleared_filter_is_gone() {
    let (workbook, model) = load();
    let model = apply(
        &model,
        "s",
        &[
            Step::ActivateSheet {
                sheet: "Equal Grain".into(),
            },
            filter("Equal Grain", "Line", &["Tools"], true),
            Step::ClearFilter {
                worksheet: "Fixed Filter On Fixed Dimension".into(),
                field: "Area".into(),
            },
        ],
    )
    .unwrap();
    let q = query(&workbook, &model, "Equal Grain", None);
    assert_eq!(q.filters.len(), 1);
    assert!(matches!(
        q.filters[0].predicate,
        FilterPredicate::NotIn { .. }
    ));
    // The filter's column is not in the view: no result column stands for it.
    assert_eq!(q.group_by.len(), 1);
    let q = query(&workbook, &model, "Fixed Filter On Fixed Dimension", None);
    assert!(q.filters.is_empty());
}

#[test]
fn steps_that_cannot_be_filters_are_refused() {
    let (_, model) = load();
    let refused = |step: Step| apply(&model, "s", &[step]).unwrap_err();
    assert!(
        refused(filter("Equal Grain", "Fixed Area", &["x"], false))
            .reason
            .contains("calculated")
    );
    assert!(
        refused(filter("Nowhere", "Area", &["x"], false))
            .reason
            .contains("no worksheet")
    );
    assert!(
        refused(filter("Equal Grain", "Nothing", &["x"], false))
            .reason
            .contains("0 columns")
    );
    let mut add = filter("Equal Grain", "Area", &["x"], false);
    if let Step::ApplyCategoricalFilter { mode, .. } = &mut add {
        *mode = FilterUpdateMode::Add;
    }
    assert!(refused(add).reason.contains("update mode"));
    let range = Step::ApplyRangeFilter {
        worksheet: "Equal Grain".into(),
        field: "Area".into(),
        min: None,
        max: None,
        null_option: None,
    };
    assert_eq!(refused(range).op, "applyRangeFilter");
}

#[test]
fn the_teeth_deviations_change_only_the_rule_they_name() {
    let (workbook, model) = load();
    // INCLUDE under a filter on an unrelated column: computed after it (the filter stays in
    // the context), and the deviation removes it.
    let sheet = "Include Filter On Unrelated";
    let removed = |q: &QueryPlan| match &q.lods[0].realization {
        LodRealization::Query {
            remove, reapply, ..
        } => (remove.len(), reapply.len()),
        LodRealization::Column { .. } => panic!("INCLUDE is computed in the query"),
    };
    assert_eq!(removed(&query(&workbook, &model, sheet, None)), (0, 0));
    let deviated = query(
        &workbook,
        &model,
        sheet,
        Some(Deviation::LodIgnoresDimensionFilters),
    );
    assert_eq!(removed(&deviated), (1, 0));

    // EXCLUDE under a filter on its excluded column: the filter is applied again, unless the
    // deviation says removing the grouping removes the filtering.
    let sheet = "Exclude Filter On Excluded";
    assert_eq!(removed(&query(&workbook, &model, sheet, None)), (1, 1));
    let deviated = query(
        &workbook,
        &model,
        sheet,
        Some(Deviation::ExcludeIgnoresFilters),
    );
    assert_eq!(removed(&deviated), (1, 0));
}
