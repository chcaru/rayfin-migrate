//! A dimension of the view whose value still reads parameters that take more values together
//! than a column per value allows (rule P7 of `docs/spikes/parameters.md`): a computed
//! dimension, grouped by in the query.
//!
//! The value is rewritten over model columns: each largest part of it that reads no parameter
//! and is not constant becomes a model column written at staging (a year or a month of a date,
//! not the date), and what is left combines those columns with the parameters' values of the
//! state. The emitter evaluates it once per distinct combination of the columns it reads and
//! groups the rows by the combinations that give each value (architecture section 6,
//! "Computed dimensions"). Another value of the parameter changes only that literal, so the
//! effect recorded is [`ParameterEffectKind::Literal`].
//!
//! It blocks where the form is not established: a boolean value that can be null (DAX has no
//! null boolean to group by), a value over a level-of-detail value or a window, and a
//! worksheet with a level-of-detail value or a table calculation, which address the view's
//! dimensions as model columns.

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnRef, ComputedDimension, ComputedFilter, ExprNode, LodValue, ParameterEffectKind,
    ParameterSite, QueryFilter, ScalarType, TableCalcPlan, TypedExpr,
};

use super::params::ColumnUse;
use super::worksheet::Sheet;
use crate::expr::{MAX_COLUMN_VALUES, Mark, input_family, is_constant, parameters_in, typed};

impl Sheet<'_> {
    /// The column a dimension-like instance's value `expr` is read from: a model column when
    /// `expr` reads no parameter or a column per value can hold it (P3), a computed dimension
    /// when the instance is a dimension of the view and it cannot (P7). `None`, with the
    /// blocker recorded, otherwise.
    pub(super) fn dimension_column(
        &mut self,
        expr: &TypedExpr,
        label: &str,
        mark: Mark,
        instance: &NodeId,
        represents: &[&NodeId],
    ) -> Option<ColumnRef> {
        let parameters = parameters_in(expr);
        let grouped = matches!(
            self.lowering.params.site(),
            Some(ParameterSite::GroupBy { instance: i }) if i == instance
        );
        let per_value = self
            .lowering
            .value_count(&parameters)
            .is_some_and(|n| n <= MAX_COLUMN_VALUES);
        if parameters.is_empty() || per_value || !grouped {
            if !self.per_value(expr, Some(instance), ColumnUse::Dimension) {
                return None;
            }
            let label = self.lowering.state_label(mark, label, &[expr]);
            return Some(self.column(expr, &label, represents));
        }
        self.computed_dimension(expr, label, instance, represents)
    }

    fn computed_dimension(
        &mut self,
        expr: &TypedExpr,
        label: &str,
        instance: &NodeId,
        represents: &[&NodeId],
    ) -> Option<ColumnRef> {
        let member = input_family(&parameters_in(expr)).member("computedDimension");
        if expr.value_type == ScalarType::Boolean && expr.nullable {
            self.block(
                member,
                Some(instance),
                "a computed dimension's boolean value can be null, which DAX cannot group by",
            );
            return None;
        }
        let mut reads = Vec::new();
        let Some(value) = self.over_columns(expr, label, represents, &mut reads) else {
            self.block(
                member,
                Some(instance),
                "a computed dimension reads a level-of-detail value, an aggregate or a window \
                 that depends on a parameter",
            );
            return None;
        };
        let parameters = parameters_in(expr);
        self.lowering
            .params
            .changes(parameters, ParameterEffectKind::Literal);
        if let Some(same) = self
            .lowering
            .params
            .computed
            .iter()
            .find(|c| c.expr == value)
        {
            return Some(same.column.clone());
        }
        let name = super::design::clean_name(&format!("{label} (computed)"), "Column");
        let params = &self.lowering.params;
        let name = super::design::unique(
            &name,
            |n| {
                self.design.name_taken(n)
                    || params
                        .computed
                        .iter()
                        .any(|c| c.column.column.eq_ignore_ascii_case(n))
                    || params
                        .computed_filters
                        .iter()
                        .any(|c| c.column.column.eq_ignore_ascii_case(n))
            },
            " ",
        );
        let column = ColumnRef {
            table: self.design.table.clone(),
            column: name,
        };
        self.lowering.params.computed.push(ComputedDimension {
            column: column.clone(),
            reads,
            expr: value,
        });
        Some(column)
    }

    /// P9: the column of a filter's conjunct `expr`, a row-level boolean that reads parameters
    /// whose values are too many for a column per value (or are not listed), computed in the
    /// query: `expr` rewritten over parameter-free model columns, kept where it is true. `None`,
    /// with nothing recorded, when its parameters take few enough values for P3, or a part
    /// that reads a parameter is not row-level.
    pub(super) fn computed_filter(
        &mut self,
        expr: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<ColumnRef> {
        if expr.value_type != ScalarType::Boolean {
            return None;
        }
        self.filtered_value(expr, label, represents)
    }

    /// P9 for a member or range filter on a value: the column of the filtered field's value
    /// `expr`, of any type, when it reads parameters whose values are too many for a column per
    /// value (or are not listed), computed in the query as [`Sheet::computed_filter`] computes a
    /// condition; the filter's predicate is tested on it there. `None`, with nothing recorded,
    /// as for [`Sheet::computed_filter`].
    pub(super) fn filtered_value(
        &mut self,
        expr: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<ColumnRef> {
        let parameters = parameters_in(expr);
        let per_value = self
            .lowering
            .value_count(&parameters)
            .is_some_and(|n| n <= MAX_COLUMN_VALUES);
        if parameters.is_empty() || per_value {
            return None;
        }
        let mut reads = Vec::new();
        let value = self.over_columns(expr, label, represents, &mut reads)?;
        if reads.is_empty() {
            return None;
        }
        self.lowering
            .params
            .changes(parameters, ParameterEffectKind::Literal);
        if let Some(same) = self
            .lowering
            .params
            .computed_filters
            .iter()
            .find(|c| c.expr == value)
        {
            return Some(same.column.clone());
        }
        let name = super::design::clean_name(&format!("{label} (computed)"), "Column");
        let params = &self.lowering.params;
        let name = super::design::unique(
            &name,
            |n| {
                self.design.name_taken(n)
                    || params
                        .computed
                        .iter()
                        .any(|c| c.column.column.eq_ignore_ascii_case(n))
                    || params
                        .computed_filters
                        .iter()
                        .any(|c| c.column.column.eq_ignore_ascii_case(n))
            },
            " ",
        );
        let column = ColumnRef {
            table: self.design.table.clone(),
            column: name,
        };
        self.lowering.params.computed_filters.push(ComputedFilter {
            column: column.clone(),
            reads,
            expr: value,
        });
        Some(column)
    }

    /// `e` with each largest part that reads no parameter and is not constant replaced by a
    /// model column computing it, added to `reads`; `None` when a part that reads a parameter
    /// is not row-level.
    fn over_columns(
        &mut self,
        e: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
        reads: &mut Vec<ColumnRef>,
    ) -> Option<TypedExpr> {
        if is_constant(e) {
            return Some(e.clone());
        }
        if parameters_in(e).is_empty() {
            if has_query_value(e) {
                return None;
            }
            let input = format!("{label} (input {})", reads.len() + 1);
            let column = self.column(e, &input, represents);
            if !reads.contains(&column) {
                reads.push(column.clone());
            }
            return Some(typed(e.value_type, e.nullable, ExprNode::Column { column }));
        }
        let node = match &e.node {
            ExprNode::Unary { op, operand } => ExprNode::Unary {
                op: *op,
                operand: Box::new(self.over_columns(operand, label, represents, reads)?),
            },
            ExprNode::Binary { op, left, right } => ExprNode::Binary {
                op: *op,
                left: Box::new(self.over_columns(left, label, represents, reads)?),
                right: Box::new(self.over_columns(right, label, represents, reads)?),
            },
            ExprNode::If {
                branches,
                otherwise,
            } => {
                let mut out = Vec::new();
                for b in branches {
                    out.push(rfm_ir::plan::Branch {
                        when: self.over_columns(&b.when, label, represents, reads)?,
                        then: self.over_columns(&b.then, label, represents, reads)?,
                    });
                }
                let otherwise = match otherwise {
                    Some(o) => Some(Box::new(self.over_columns(o, label, represents, reads)?)),
                    None => None,
                };
                ExprNode::If {
                    branches: out,
                    otherwise,
                }
            }
            ExprNode::Call { function, args } => {
                let mut out = Vec::new();
                for a in args {
                    out.push(self.over_columns(a, label, represents, reads)?);
                }
                ExprNode::Call {
                    function: *function,
                    args: out,
                }
            }
            _ => return None,
        };
        Some(typed(e.value_type, e.nullable, node))
    }

    /// P7: a computed dimension blocks a worksheet that also has a level-of-detail value or a
    /// table calculation, whose forms address the view's dimensions as model columns, or
    /// panes at different grains, whose union does not carry the combinations it is grouped
    /// through. Over panes at different grains, computed dimensions that read no model column
    /// (only literals, parameters and the clock) are admitted: under a state each is one value,
    /// the same in every grain, and groups nothing.
    pub(super) fn check_computed_dimensions(
        &mut self,
        lods: &[LodValue],
        calcs: &[TableCalcPlan],
        grains: bool,
    ) {
        let computed = &self.lowering.params.computed;
        if computed.is_empty()
            || (lods.is_empty()
                && calcs.is_empty()
                && (!grains || computed.iter().all(|c| c.reads.is_empty())))
        {
            return;
        }
        let with = if !lods.is_empty() {
            "a level-of-detail value"
        } else if !calcs.is_empty() {
            "a table calculation"
        } else {
            "panes at different grains"
        };
        let inputs = self
            .lowering
            .params
            .computed
            .iter()
            .flat_map(|c| parameters_in(&c.expr))
            .collect();
        self.block(
            input_family(&inputs).member("computedDimension"),
            None,
            format!("a computed dimension on a worksheet with {with} is not established"),
        );
        // The worksheet is blocked; without them the emitter does not report the same cause
        // a second time.
        self.lowering.params.computed.clear();
    }
}

/// The computed filter conditions some filter of `filters` reads, in the order of `filters`,
/// each once.
pub(super) fn used_computed_filters(
    computed: Vec<ComputedFilter>,
    filters: &[QueryFilter],
) -> Vec<ComputedFilter> {
    let mut out: Vec<ComputedFilter> = Vec::new();
    for f in filters {
        if out.iter().any(|c| c.column == f.column) {
            continue;
        }
        if let Some(c) = computed.iter().find(|c| c.column == f.column) {
            out.push(c.clone());
        }
    }
    out
}

/// Whether `e` holds a value computed in the query rather than per row of the table.
fn has_query_value(e: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(e, &mut |x| {
        if matches!(x.node, ExprNode::Lod { .. } | ExprNode::Aggregate { .. }) {
            found = true;
        }
    });
    found
}
