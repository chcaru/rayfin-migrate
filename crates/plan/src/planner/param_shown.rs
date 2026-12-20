//! A parameter shown on the view (rule P8 of `docs/spikes/parameters.md`).
//!
//! A parameter placed on the rows or columns shelf or on a channel of the marks card, or read as
//! the value of a reference line, band or distribution, neither splits the marks nor
//! aggregates: Tableau's summary data gives it a column of its own, whose
//! value is the parameter's value in the state shown, the same on every row (the native value,
//! never the display alias). So it is a result column of its own, computed by the query as a
//! constant, after the rows are grouped: it changes neither the grain nor the row existence,
//! and the result is not ordered by it. Another value of the parameter changes only that
//! literal (effect `literal` at a [`ParameterSite::Shown`] site).
//!
//! A parameter read only by a reference line, band or distribution is marked so
//! (`referenceLineOnly`): Tableau's summary data has its column in some views and not in others,
//! and the value gate compares it only where the summary data has it.

use std::collections::BTreeSet;

use rfm_ir::plan::{ExprNode, ParameterSite, ResultColumn, ResultSource};
use rfm_ir::semantic::{Place, ViewRole};

use super::design::unique;
use super::options::Deviation;
use super::worksheet::{Sheet, oracle_field};
use crate::blockers as b;
use crate::expr::field_label;

impl Sheet<'_> {
    /// Appends a result column for each parameter on a shelf, the marks card or a reference
    /// line, band or distribution, once per column instance, in the order the worksheet first
    /// uses them.
    pub(super) fn shown_parameters(&mut self, result: &mut Vec<ResultColumn>) {
        let ws = self.ws;
        let model = self.model;
        let mut seen = BTreeSet::new();
        let on_view: BTreeSet<&_> = ws
            .usages
            .iter()
            .filter(|u| {
                matches!(
                    u.place,
                    Place::Rows | Place::Columns | Place::Encoding { .. }
                )
            })
            .filter_map(|u| u.field.instance.as_ref())
            .collect();
        for usage in &ws.usages {
            if !matches!(
                usage.place,
                Place::Rows | Place::Columns | Place::Encoding { .. } | Place::ReferenceLine { .. }
            ) {
                continue;
            }
            let Some(id) = &usage.field.instance else {
                continue;
            };
            let Some(instance) = model.instance(id) else {
                continue;
            };
            if instance.role != ViewRole::Parameter || !seen.insert(id) {
                continue;
            }
            let node = Some(&instance.id);
            let Some(field) = instance.field.as_ref().and_then(|f| model.field(f)) else {
                self.block(
                    b::UNRESOLVED_FIELD.raise(),
                    node,
                    format!("{} does not resolve to a field", instance.name),
                );
                continue;
            };
            self.lowering.params.at(ParameterSite::Shown {
                instance: instance.id.clone(),
            });
            let state_value = self.lowering.params.other_value;
            if self.options.deviation == Some(Deviation::ParameterShownOtherValue) {
                self.lowering.params.other_value = true;
            }
            let lowered = self.lowering.parameter(field);
            self.lowering.params.other_value = state_value;
            let Some(lowered) = lowered else { continue };
            let ExprNode::Parameter { parameter, value } = lowered.expr.node else {
                self.block(
                    b::PARAMETER.member("shown"),
                    node,
                    "the parameter's value did not lower to a literal",
                );
                continue;
            };
            let name = unique(
                &field_label(field),
                |n| result.iter().any(|r| r.name.eq_ignore_ascii_case(n)),
                " ",
            );
            result.push(ResultColumn {
                name,
                instance: instance.id.clone(),
                oracle_field: oracle_field(instance),
                value_type: lowered.expr.value_type,
                source: ResultSource::Parameter {
                    parameter,
                    value,
                    reference_line_only: !on_view.contains(id),
                },
            });
        }
    }
}
