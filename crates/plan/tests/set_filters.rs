#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! A set on the Filters shelf (rule 10 of `planner/filters.rs`), over a synthetic workbook
//! (`fixtures/set_filters.twb`): a list of members, an exclusive list with the null member, all
//! members, no member, as a context filter, changed by a set action, shown as an In/Out control,
//! and the sets and groups that must block (a top-N set, a condition set, marks selected in a
//! view, a combined field). Every name and value in the fixture is invented.

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{DataPlan, FilterOrigin, FilterPredicate, QueryFilter, QueryPlan};
use rfm_ir::semantic::Stage;
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/set_filters.twb");

fn plan_with(deviation: Option<Deviation>) -> DataPlan {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Sets.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(
        &resolution.model,
        &names,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
    )
    .plan
}

fn query<'p>(plan: &'p DataPlan, name: &str) -> &'p QueryPlan {
    let w = plan
        .worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"));
    w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
}

/// The one filter of a worksheet's query.
fn only_filter<'p>(plan: &'p DataPlan, name: &str) -> &'p QueryFilter {
    let filters = &query(plan, name).filters;
    assert_eq!(filters.len(), 1, "{name}: {filters:?}");
    &filters[0]
}

fn dax(plan: &DataPlan, name: &str) -> String {
    rfm_plan::dax::query(query(plan, name)).unwrap()
}

#[test]
fn only_a_list_of_members_of_one_field_plans_and_the_rest_block_by_name() {
    let plan = plan_with(None);
    let blocked: Vec<(&str, Vec<&str>)> = plan
        .worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            (
                w.name.as_str(),
                w.blockers.iter().map(|b| b.construct.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        blocked,
        [
            ("Combined Group", vec!["selectionFilter:group"]),
            ("Condition Set", vec!["selectionFilter:conditionSet"]),
            ("Picked Marks", vec!["selectionFilter:markGroup"]),
            ("Set Shown As Control", vec!["selectionFilter:setControl"]),
            ("Top Set", vec!["selectionFilter:topNSet"]),
        ]
    );
    assert_eq!(plan.worksheets.len(), 11);
}

#[test]
fn a_set_keeps_the_rows_in_it_as_a_dimension_filter_on_its_field() {
    let plan = plan_with(None);
    let set_in = only_filter(&plan, "Set In");
    assert_eq!(set_in.stage, Stage::DimensionFilter);
    assert_eq!(set_in.origin, FilterOrigin::Workbook);
    assert!(!set_in.interactive && set_in.input.is_none());
    assert!(matches!(set_in.predicate, FilterPredicate::In { .. }));
    let text = dax(&plan, "Set In");
    assert!(
        text.contains("TREATAS({\"A1\", \"A2\"}, 'Shop'[Area])"),
        "{text}"
    );
    // An exclusive list removes its members, the null member among them; any other null is In.
    assert!(matches!(
        only_filter(&plan, "Set Out").predicate,
        FilterPredicate::NotIn { .. }
    ));
    let text = dax(&plan, "Set Out");
    assert!(
        text.contains("NOT 'Shop'[Area] IN {BLANK(), \"A3\"}"),
        "{text}"
    );
    // All members keep every row: nothing is in the query. No member keeps no row.
    assert!(query(&plan, "Set All").filters.is_empty());
    assert!(matches!(
        only_filter(&plan, "Set Empty").predicate,
        FilterPredicate::Empty
    ));
}

#[test]
fn a_set_marked_as_context_is_a_context_filter() {
    let plan = plan_with(None);
    let context = only_filter(&plan, "Set Context");
    assert_eq!(context.stage, Stage::ContextFilter);
    assert_eq!(context.predicate, only_filter(&plan, "Set In").predicate);
    let ignored = plan_with(Some(Deviation::ContextFilterIgnored));
    assert!(query(&ignored, "Set Context").filters.is_empty());
    assert_eq!(
        only_filter(&ignored, "Set In"),
        only_filter(&plan, "Set In")
    );
}

#[test]
fn the_set_read_is_recorded_with_the_set_actions_that_change_it() {
    let plan = plan_with(None);
    for name in ["Set In", "Set Acted", "Set Context"] {
        let sets = &query(&plan, name).sets;
        assert_eq!(sets.len(), 1, "{name}: {sets:?}");
        assert_eq!(sets[0].set.as_str(), "fld:federated.shop/Area Set");
        let actions: Vec<&str> = sets[0].actions.iter().map(|a| a.as_str()).collect();
        assert_eq!(actions, ["action:Action1_SET"], "{name}");
    }
    let sets = &query(&plan, "Set Out").sets;
    assert_eq!(sets.len(), 1);
    assert!(sets[0].actions.is_empty());
    // The query is planned for the saved members, whatever the action may set later.
    assert_eq!(
        only_filter(&plan, "Set Acted").predicate,
        only_filter(&plan, "Set In").predicate
    );
}

/// The deliberate violation keeps the rows Out of the set, and changes nothing else.
#[test]
fn inverting_a_set_filter_changes_only_the_set_filters() {
    let plan = plan_with(None);
    let inverted = plan_with(Some(Deviation::SetFilterInverted));
    let changed: Vec<&str> = plan
        .worksheets
        .iter()
        .zip(&inverted.worksheets)
        .filter(|(a, b)| a != b)
        .map(|(a, _)| a.name.as_str())
        .collect();
    assert_eq!(
        changed,
        [
            "Set Acted",
            "Set All",
            "Set Context",
            "Set Empty",
            "Set In",
            "Set Out"
        ]
    );
    assert!(matches!(
        only_filter(&inverted, "Set In").predicate,
        FilterPredicate::NotIn { .. }
    ));
    assert!(matches!(
        only_filter(&inverted, "Set Out").predicate,
        FilterPredicate::In { .. }
    ));
    assert!(matches!(
        only_filter(&inverted, "Set All").predicate,
        FilterPredicate::Empty
    ));
    assert!(query(&inverted, "Set Empty").filters.is_empty());
}

#[test]
fn the_emitted_forms_are_stable() {
    let plan = plan_with(None);
    let mut out = String::new();
    for w in &plan.worksheets {
        if w.query.is_some() {
            let _ = writeln!(out, "-- {}\n{}", w.name, dax(&plan, &w.name));
        }
    }
    insta::assert_snapshot!("set_filters", out);
}
