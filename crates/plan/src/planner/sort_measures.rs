//! A measure the view is sorted by and does not show (rule S1 of `docs/spikes/data-model.md`).
//!
//! Tableau's summary data lists such a measure as a column if and only if the data source is not a
//! model of several logical tables and neither Measure Names nor Measure Values is on the view
//! (the captures of 103 public worksheets in 34 workbooks and the `hr` sample, with no
//! exception). Where it is listed, the planner adds the measure as a measure of the query, at the
//! view's grain, as the instance aggregates it, a result column like any shown measure; where it
//! is not, the result has no column for it and the lost-field guard does not ask for one. Only a
//! view of one grain: on panes at different grains, which pane's rows carry a listed sort
//! measure is not established, so the guard blocks there (`lostField:sortMeasure`). The view's
//! sort itself is not planned: G1 compares rows as a multiset. Switched off
//! ([`super::options::Experiments::sort_measures`]), every sort-by measure the result would not
//! return blocks, as before the rule.

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::plan::{ExprNode, ParameterSite, TypedExpr, UnaryOperator};
use rfm_ir::semantic::{FieldKind, Place, ViewRole};

use super::grain::PaneSet;
use super::options::Deviation;
use super::worksheet::{PendingMeasure, Sheet};

impl<'a> Sheet<'a> {
    /// Whether Tableau's summary data lists a measure the view is only sorted by (rule S1).
    pub(super) fn sort_measure_listed(&self) -> bool {
        !self.several_tables && !self.names_on_view()
    }

    /// Whether Tableau's summary data lists a measure the view is only sorted by, in a view
    /// whose panes are at different grains: as rule S1, with Measure Names held by every set
    /// in place of on the view (the captures of 42 public worksheets of several grains with no
    /// exception: 19 listed, 22 on several logical tables and 1 with Measure Names in every
    /// pane not).
    pub(super) fn sort_measure_listed_across(&self, sets: &[PaneSet]) -> bool {
        !self.several_tables && sets.iter().any(|s| !self.names_in(s))
    }

    /// Whether a set of panes shows Measure Names or Measure Values, as rule S1 asks of the view:
    /// it is the layer of Measure Values, or draws Measure Values, or Measure Names or Measure
    /// Values is on a shelf (every pane), on the marks card of all panes, or on the marks card
    /// of one of its panes. A pane's grain leaves Measure Names out of its dimensions, so they
    /// are read from the view's usages.
    pub(super) fn names_in(&self, set: &PaneSet) -> bool {
        let model = self.model;
        let names_or_values = |id: &NodeId| {
            model
                .instance(id)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .is_some_and(|f| {
                    matches!(f.kind, FieldKind::MeasureNames | FieldKind::MeasureValues)
                })
        };
        set.values
            || set.measures.iter().any(names_or_values)
            || self.ws.usages.iter().any(|u| {
                u.field.instance.as_ref().is_some_and(names_or_values)
                    && match u.place {
                        Place::Rows | Place::Columns => true,
                        Place::Encoding { pane, .. } => pane == 0 || set.panes.contains(&pane),
                        _ => false,
                    }
            })
    }

    /// Appends to `measures` each measure the view is sorted by that it does not show, once, in
    /// the order of the sorts.
    pub(super) fn sort_measures(&mut self, measures: &mut Vec<PendingMeasure>) {
        let ws = self.ws;
        let model = self.model;
        let mut taken: BTreeSet<NodeId> = ws.measures.iter().cloned().collect();
        taken.extend(measures.iter().map(|m| m.instance.clone()));
        for usage in &ws.usages {
            if !matches!(usage.place, Place::Sort { .. }) {
                continue;
            }
            let Some(instance) = usage
                .field
                .instance
                .as_ref()
                .and_then(|id| model.instance(id))
            else {
                continue;
            };
            if instance.role != ViewRole::Measure || !taken.insert(instance.id.clone()) {
                continue;
            }
            self.lowering.params.at(ParameterSite::Measure {
                instance: instance.id.clone(),
            });
            if let Some(mut m) = self.measure(instance) {
                if self.options.deviation == Some(Deviation::SortMeasureNegated) {
                    m.expr = TypedExpr {
                        value_type: m.expr.value_type,
                        nullable: m.expr.nullable,
                        node: ExprNode::Unary {
                            op: UnaryOperator::Neg,
                            operand: Box::new(m.expr.clone()),
                        },
                    };
                }
                measures.push(m);
            }
        }
    }
}
