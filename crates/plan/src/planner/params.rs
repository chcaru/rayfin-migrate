//! Parameters in the planner (rules P3 and P4 of `docs/spikes/parameters.md`): a design
//! column whose definition holds a parameter's value is one column per value, allowed when
//! the parameters it holds take few values together; a parameter outside every aggregate's
//! argument stays a literal of the query. And the record of what each parameter changes.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::plan::{ExprNode, ParameterEffect, ParameterEffectKind, ParameterUse, TypedExpr};

use super::lod::holds_lod;
use super::worksheet::Sheet;
use crate::blockers as b;
use crate::expr::{Lowering, MAX_COLUMN_VALUES, Mark, input_family, parameters_in};

/// What a design column computes: a group-by or filter value, an aggregate's argument, or the
/// argument of an aggregate inside a FIXED window or a level-of-detail body that holds one
/// (rule L6), which no query-time form computes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ColumnUse {
    Dimension,
    InAggregate,
    InWindow,
}

impl Sheet<'_> {
    /// P3: whether a design column defined by `expr` can be planned in this state. Without a
    /// parameter's value in it, always. With one, when the parameters it holds take at most
    /// [`MAX_COLUMN_VALUES`] values together: one column per value, each written at staging;
    /// recorded as [`ParameterEffectKind::Column`]. Otherwise it blocks: an open or large
    /// domain needs a form computed per query, which is not approved yet.
    pub(super) fn per_value(
        &mut self,
        expr: &TypedExpr,
        node: Option<&NodeId>,
        column_use: ColumnUse,
    ) -> bool {
        let parameters = parameters_in(expr);
        if parameters.is_empty() {
            return true;
        }
        match self.lowering.value_count(&parameters) {
            Some(n) if n <= MAX_COLUMN_VALUES => {
                self.lowering
                    .params
                    .changes(parameters, ParameterEffectKind::Column);
                true
            }
            count => {
                let what = match column_use {
                    ColumnUse::Dimension => "a row-level value",
                    ColumnUse::InAggregate | ColumnUse::InWindow => "the argument of an aggregate",
                };
                let values = count.map_or_else(
                    || "an open set of values".to_owned(),
                    |n| format!("{n} values"),
                );
                let family = input_family(&parameters);
                let (member, message) = if family == &b::CLOCK {
                    let member = match column_use {
                        ColumnUse::Dimension => "computedDimension",
                        ColumnUse::InAggregate | ColumnUse::InWindow => "rowExpressionInAggregate",
                    };
                    (
                        member,
                        format!(
                            "{what} reads the clock, which a staged column cannot hold (rule D5), \
                             in a place the query-time forms do not cover"
                        ),
                    )
                } else {
                    let (member, why) = match column_use {
                        ColumnUse::Dimension => ("computedDimension", ""),
                        ColumnUse::InWindow => (
                            "lodPlacement",
                            "; it is computed in a FIXED window, which waits for level-of-detail \
                             placement",
                        ),
                        ColumnUse::InAggregate
                            if holds_lod(expr) || crate::sql::has_window(expr) =>
                        {
                            (
                                "lodPlacement",
                                "; it reads a level-of-detail value, which waits for \
                                 level-of-detail placement",
                            )
                        }
                        ColumnUse::InAggregate => (
                            "rowIterator",
                            "; no query-time form covers it, and an iterator over the table's \
                             rows is not built, by decision on its cost",
                        ),
                    };
                    (
                        member,
                        format!(
                            "{what} depends on parameters that take {values} together; at most \
                             {MAX_COLUMN_VALUES} are precomputed as columns{why}"
                        ),
                    )
                };
                self.block(family.member(member), node, message);
                false
            }
        }
    }

    /// P3 for a measure: every aggregate's argument and FIXED window in `expr`, and the
    /// dimensions and body of each level-of-detail request from index `lods_from` on.
    pub(super) fn per_value_measure(
        &mut self,
        expr: &TypedExpr,
        lods_from: usize,
        node: Option<&NodeId>,
    ) -> bool {
        self.query_time_lods(lods_from);
        let mut columns: Vec<(TypedExpr, ColumnUse)> = Vec::new();
        row_level_sites(expr, self.lowering.constants_per_mark, &mut columns);
        for request in self.lowering.lods.get(lods_from..).unwrap_or_default() {
            for (_, d) in &request.dimensions {
                columns.push((d.clone(), ColumnUse::Dimension));
            }
            let from = columns.len();
            row_level_sites(
                &request.body,
                self.lowering.constants_per_mark,
                &mut columns,
            );
            // A body holding a FIXED window is not rewritten (`query_time_lods`), so each of its
            // aggregates waits for the window.
            if crate::sql::has_window(&request.body) {
                for (_, column_use) in columns.iter_mut().skip(from) {
                    if *column_use == ColumnUse::InAggregate {
                        *column_use = ColumnUse::InWindow;
                    }
                }
            }
        }
        let mut ok = true;
        for (column, column_use) in &columns {
            ok &= self.per_value(column, node, *column_use);
        }
        ok
    }

    /// P6 inside the body of each level-of-detail value from index `lods_from` on, where P3
    /// cannot plan an aggregate of it ([`Sheet::query_time_body`]). A rewritten body is
    /// computed in the query, FIXED included ([`Sheet::lod_values`]); it is named without the
    /// state unless a column per value is left in it. A body holding a FIXED window (rule L6)
    /// is not rewritten: a window is not computed in the query.
    fn query_time_lods(&mut self, lods_from: usize) {
        for i in lods_from..self.lowering.lods.len() {
            let Some(request) = self.lowering.lods.get(i) else {
                break;
            };
            if request.lowered.is_some() || crate::sql::has_window(&request.body) {
                continue;
            }
            let (body, label, calc) = (
                request.body.clone(),
                request.literal_label.clone(),
                request.calc.clone(),
            );
            let rewritten = self.query_time_body(body.clone(), &label, &[&calc]);
            if rewritten == body {
                continue;
            }
            let mut left = Vec::new();
            row_level_sites(&rewritten, self.lowering.constants_per_mark, &mut left);
            let per_value = left.iter().any(|(e, _)| !parameters_in(e).is_empty());
            if let Some(request) = self.lowering.lods.get_mut(i) {
                if !per_value {
                    request.label = label;
                }
                request.body = rewritten;
                request.lowered = Some(body);
            }
        }
    }

    /// The state a measure's design columns are named after: empty, or ` (Caption = value, …)`
    /// when one of them holds a parameter's value or its lowering since `mark` folded a
    /// condition on one. `parts` are the measure's expression and, for a table calculation,
    /// its hidden measures and the bodies of its totals.
    pub(super) fn measure_state(&self, mark: Mark, parts: &[&TypedExpr]) -> String {
        let mut columns = Vec::new();
        for part in parts {
            row_level_sites(part, self.lowering.constants_per_mark, &mut columns);
        }
        let definitions: Vec<&TypedExpr> = columns.iter().map(|(e, _)| e).collect();
        self.lowering.state_label(mark, "", &definitions)
    }
}

/// The row-level expressions of `expr` that become design columns: aggregate arguments and
/// FIXED windows (argument and partition).
fn row_level_sites(expr: &TypedExpr, per_mark: bool, out: &mut Vec<(TypedExpr, ColumnUse)>) {
    match &expr.node {
        ExprNode::Aggregate { function, arg, .. } => {
            // An argument in the query-time form of P6 is over parameter-free model columns;
            // an aggregate rule M1 folds to its constant argument is no column at all, so a
            // parameter in it is a literal of the query.
            if !crate::expr::query_time_aggregate(*function, arg)
                && super::measures::constant_aggregate(*function, arg, per_mark).is_none()
            {
                out.push(((**arg).clone(), ColumnUse::InAggregate));
            }
        }
        ExprNode::Window {
            arg, partition_by, ..
        } => {
            out.push(((**arg).clone(), ColumnUse::InWindow));
            for p in partition_by {
                out.push((p.clone(), ColumnUse::Dimension));
            }
        }
        ExprNode::Unary { operand, .. } => row_level_sites(operand, per_mark, out),
        ExprNode::Binary { left, right, .. } => {
            row_level_sites(left, per_mark, out);
            row_level_sites(right, per_mark, out);
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            for b in branches {
                row_level_sites(&b.when, per_mark, out);
                row_level_sites(&b.then, per_mark, out);
            }
            if let Some(o) = otherwise {
                row_level_sites(o, per_mark, out);
            }
        }
        ExprNode::Call { args, .. } => {
            for a in args {
                row_level_sites(a, per_mark, out);
            }
        }
        ExprNode::Source { .. }
        | ExprNode::Column { .. }
        | ExprNode::Literal { .. }
        | ExprNode::Lod { .. }
        | ExprNode::Parameter { .. }
        | ExprNode::Cell { .. } => {}
    }
}

/// The record of what each parameter the worksheet read changes, sorted by parameter.
pub(super) fn parameter_effects(lowering: &Lowering<'_>) -> Vec<ParameterEffect> {
    let values = lowering.params.values();
    let mut uses: BTreeMap<NodeId, BTreeSet<ParameterUse>> = BTreeMap::new();
    for ((parameter, site), effect) in lowering.params.uses() {
        uses.entry(parameter)
            .or_default()
            .insert(ParameterUse { site, effect });
    }
    let mut out = Vec::new();
    for (parameter, value) in values {
        let Some(domain) = lowering.parameter_domain(&parameter) else {
            continue;
        };
        let uses: Vec<ParameterUse> = uses
            .remove(&parameter)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let effect = uses
            .iter()
            .map(|u| u.effect)
            .max()
            .unwrap_or(ParameterEffectKind::Literal);
        out.push(ParameterEffect {
            parameter,
            value,
            domain,
            effect,
            uses,
        });
    }
    out
}
