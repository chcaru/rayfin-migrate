//! The guard that no field on the view is lost.
//!
//! Every field instance on the rows and columns shelves and on every marks-card channel of
//! every pane is a column of Tableau's summary data, so a plan that answers for the worksheet
//! must return it. The guard runs at the end of planning a worksheet that nothing else blocks,
//! and blocks it (`lostField:<role>`) for every instance on the view that is neither a column
//! of the result nor a member of its Measure Values. A worksheet some other blocker stops has
//! no query, so nothing of it can be dropped silently; the guard does not add to its blockers.
//!
//! The places a field can hold that are not on the view are not checked, each for a reason:
//! the axis field of a pane and the fields labelling marks (`label-data`) name a field that is
//! on a shelf or channel already; a reference inside label, tooltip, title, caption or
//! annotation text, a reference line, a filter, the dimension a sort orders, a full-range field,
//! a subtotal and a table calculation's settings are not columns of the summary data. A measure
//! the view is sorted by and does not show is one where rule S1 of `docs/spikes/data-model.md`
//! says Tableau lists it (a data source of one logical table, neither Measure Names nor Measure
//! Values on the view), so such a measure that the result would not return blocks
//! (`lostField:sortMeasure`). `docs/spikes/view-shape.md`, "The lost-field guard",
//! says what the captures show.

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::plan::{Blocker, QueryPlan, ResultSource};
use rfm_ir::semantic::{Place, SemanticModel, ViewRole, WorksheetSemantics};

use crate::blockers as b;

/// The blockers for the instances on the view that `query` would not return. `sort_listed`:
/// whether Tableau's summary data lists a measure the view is only sorted by (rule S1); when it
/// does not, the result need not return one.
pub(super) fn lost_fields(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    query: &QueryPlan,
    sort_listed: bool,
) -> Vec<Blocker> {
    let mut returned: BTreeSet<&NodeId> = BTreeSet::new();
    for column in &query.result {
        returned.insert(&column.instance);
        if let ResultSource::MeasureValues { members } = &column.source {
            returned.extend(members.iter().map(|m| &m.instance));
        }
    }
    let on_view = |u: &&rfm_ir::semantic::Usage| {
        matches!(
            u.place,
            Place::Rows | Place::Columns | Place::Encoding { .. }
        )
    };
    let shown: BTreeSet<&NodeId> = ws
        .usages
        .iter()
        .filter(on_view)
        .filter_map(|u| u.field.instance.as_ref())
        .collect();
    let mut blockers = Vec::new();
    let mut seen: BTreeSet<&NodeId> = BTreeSet::new();
    for usage in &ws.usages {
        if let Place::Sort { .. } = usage.place {
            // A measure the view is sorted by is a column of the summary data, when rule S1
            // says Tableau lists it, even when it is not on the view.
            if sort_listed
                && let Some(id) = &usage.field.instance
                && model
                    .instance(id)
                    .is_some_and(|i| i.role == ViewRole::Measure)
                && !returned.contains(id)
                && !shown.contains(id)
                && seen.insert(id)
            {
                blockers.push(b::LOST_FIELD.member("sortMeasure").at(
                    Some(id),
                    format!(
                        "the view is sorted by {}, a column of Tableau's summary data that the \
                         result would not return",
                        usage.field.reference.name
                    ),
                ));
            }
            continue;
        }
        if !on_view(&usage) {
            continue;
        }
        let reference = &usage.field.reference;
        let Some(id) = &usage.field.instance else {
            blockers.push(b::LOST_FIELD.member("unresolved").at(
                None,
                format!(
                    "{} on the view has no column instance, so the plan cannot return it",
                    reference.name
                ),
            ));
            continue;
        };
        if returned.contains(id) || !seen.insert(id) {
            continue;
        }
        let role = match model.instance(id).map(|i| i.role) {
            Some(ViewRole::Dimension) => "dimension",
            Some(ViewRole::Measure) => "measure",
            Some(ViewRole::Parameter) => "parameter",
            None => "unknown",
        };
        blockers.push(b::LOST_FIELD.member(role).at(
            Some(id),
            format!(
                "{} is on the view but would not be a column of the result",
                reference.name
            ),
        ));
    }
    blockers
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rfm_ir::NodeId;
    use rfm_ir::plan::QueryPlan;
    use rfm_ir::semantic::{Place, SemanticModel, ViewRole, WorksheetSemantics};

    use super::lost_fields;
    use crate::{NameMap, PlanOptions, plan};

    const FIXTURE: &str = include_str!("../../tests/fixtures/view_calc_params.twb");

    /// The model, and the semantics and the query of a worksheet that plans with a dimension
    /// on Rows, a measure on Columns and a parameter on the marks card.
    fn planned() -> (SemanticModel, WorksheetSemantics, QueryPlan) {
        let xml = FIXTURE.replace("\r\n", "\n");
        let raw = rfm_tableau::read(
            Cursor::new(xml.as_bytes()),
            "CalcParams.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let names = NameMap::synthetic(&workbook);
        let planning = plan(&model, &names, &PlanOptions::default());
        let ws = model
            .worksheets
            .iter()
            .find(|w| w.name == "Parameter Shown")
            .unwrap()
            .clone();
        let query = planning
            .plan
            .worksheets
            .iter()
            .find(|w| w.name == "Parameter Shown")
            .and_then(|w| w.query.clone())
            .unwrap();
        (model, ws, query)
    }

    fn instance_with_role(model: &SemanticModel, query: &QueryPlan, role: ViewRole) -> NodeId {
        query
            .result
            .iter()
            .map(|c| &c.instance)
            .find(|id| model.instance(id).is_some_and(|i| i.role == role))
            .unwrap()
            .clone()
    }

    fn constructs(blockers: &[rfm_ir::plan::Blocker]) -> Vec<(&str, Option<&NodeId>)> {
        blockers
            .iter()
            .map(|b| (b.construct.as_str(), b.node.as_ref()))
            .collect()
    }

    #[test]
    fn a_planned_worksheet_loses_nothing() {
        let (model, ws, query) = planned();
        assert!(lost_fields(&model, &ws, &query, true).is_empty());
    }

    #[test]
    fn a_field_on_the_view_that_the_result_lacks_blocks_by_its_role() {
        let (model, ws, query) = planned();
        for (role, construct) in [
            (ViewRole::Dimension, "lostField:dimension"),
            (ViewRole::Measure, "lostField:measure"),
            (ViewRole::Parameter, "lostField:parameter"),
        ] {
            let id = instance_with_role(&model, &query, role);
            let mut lossy = query.clone();
            lossy.result.retain(|c| c.instance != id);
            assert_eq!(
                constructs(&lost_fields(&model, &ws, &lossy, true)),
                [(construct, Some(&id))],
                "{construct}"
            );
        }
    }

    #[test]
    fn an_instance_the_model_does_not_know_blocks_as_unknown() {
        let (model, mut ws, query) = planned();
        let stranger = ws.id.clone();
        let usage = ws
            .usages
            .iter_mut()
            .find(|u| u.place == Place::Rows)
            .unwrap();
        usage.field.instance = Some(stranger.clone());
        assert_eq!(
            constructs(&lost_fields(&model, &ws, &query, true)),
            [("lostField:unknown", Some(&stranger))]
        );
    }

    #[test]
    fn a_reference_on_the_view_with_no_instance_blocks_as_unresolved() {
        let (model, mut ws, query) = planned();
        let usage = ws
            .usages
            .iter_mut()
            .find(|u| u.place == Place::Columns)
            .unwrap();
        usage.field.instance = None;
        assert_eq!(
            constructs(&lost_fields(&model, &ws, &query, true)),
            [("lostField:unresolved", None)]
        );
    }

    #[test]
    fn a_measure_the_view_is_sorted_by_and_the_result_lacks_blocks() {
        let (model, mut ws, query) = planned();
        let id = instance_with_role(&model, &query, ViewRole::Measure);
        // The measure leaves the shelf and only sorts the view.
        let sort = ws.id.clone();
        for usage in &mut ws.usages {
            if usage.field.instance.as_ref() == Some(&id) {
                usage.place = Place::Sort { sort: sort.clone() };
            }
        }
        let mut lossy = query.clone();
        lossy.result.retain(|c| c.instance != id);
        assert_eq!(
            constructs(&lost_fields(&model, &ws, &lossy, true)),
            [("lostField:sortMeasure", Some(&id))]
        );
        // Returned, it is not lost.
        assert!(lost_fields(&model, &ws, &query, true).is_empty());
        // Where Tableau does not list it (rule S1), the result need not return it.
        assert!(lost_fields(&model, &ws, &lossy, false).is_empty());
    }
}
