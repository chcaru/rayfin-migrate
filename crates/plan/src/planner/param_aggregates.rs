//! A parameter inside a measure's aggregate (rule P6 of `docs/spikes/parameters.md`): computed
//! in the query, with the parameter's value as a literal, over columns the data alone
//! determines.
//!
//! An argument `IF c THEN v` (no `ELSE`, or `ELSE NULL`) whose value `v` reads no parameter is
//! the aggregate of `v` over the rows where `c` is true. Each conjunct of `c` becomes a filter
//! of the aggregate on a parameter-free model column:
//!
//! - the conjuncts that read no parameter, together, a boolean column kept where it is true;
//! - each conjunct `row op constant` (or `constant op row`), where `row` reads no parameter
//!   and `constant` is made of parameters' values and literals, a column for `row` kept where
//!   the comparison is true.
//!
//! The emitter writes `CALCULATE(aggregate of v, KEEPFILTERS(filter), …)`: each filter is a
//! `TREATAS` of one value or a `FILTER` over the distinct values of one column, never over the
//! table's rows, and `KEEPFILTERS` intersects it with the view's own filters and grouping on
//! the same column. A row is kept exactly when every conjunct is true, so a null conjunct drops
//! it, as Tableau's `IF` does.
//!
//! Where rule P3 cannot plan the argument (its parameters take more than
//! [`MAX_COLUMN_VALUES`] values together, or an open set), the argument is first rewritten
//! into that form where the rewrite keeps every row's value, null included
//! ([`Sheet::large_domain_aggregate`]):
//!
//! - a nested `IF a THEN IF b THEN v END END` is `IF a AND b THEN v END`;
//! - `IF c THEN x END op IF c THEN y END`, the same `c`, `op` one of `+ - * /`, is
//!   `IF c THEN x op y END`;
//! - `SUM(IF c THEN v ELSE 0 END)` with a `v` that cannot be null is
//!   `IFNULL(SUM(IF c THEN v END), 0)`;
//! - `SUM` or `AVG` of `x * k`, `k * x`, `x / k` or `-x`, where `k` has one value for every
//!   row, is that aggregate of `x` times `k`, divided by `k` or negated, `x` planned by the
//!   forms above or as a plain column ([`Sheet::factored_aggregate`]).
//!
//! Over such a domain a conjunct whose row side reads a parameter is also taken where every
//! value in it that varies by row is one expression that reads no parameter, as in
//! `YEAR(DATEADD('day', p, [d])) = y`: a column for that expression, and the conjunct over it
//! kept where it is true, as a `FILTER` over the column's distinct values. Each row with the
//! same value of the column has the same conjunct, so the rows kept are those Tableau keeps, a
//! null conjunct dropping its rows.
//!
//! Over such a domain `MIN`, `MAX` or `ATTR` of a true-or-false argument whose every value that
//! varies by row is one expression reading no parameter, as in `MAX([p] = [c])`, is that
//! aggregate over the distinct values of a column for the expression, the argument computed per
//! value ([`Sheet::extreme_over_one_value`]): none of these aggregates counts rows, so it is the
//! one over the rows, and a null comparison (a null value of the column) is ignored, as Tableau
//! ignores it.
//!
//! Where P3 can plan it, it keeps P3, so that a query P3 writes today is written as it was.
//!
//! Any other argument that reads a parameter (a value that reads one, a conjunct whose row
//! side reads one and two row values, an `OR`, an `ELSE` with a value) keeps rule P3: a column
//! per value when the domain is small, blocked otherwise. The body of a level-of-detail value takes the same
//! forms where P3 cannot plan it ([`Sheet::query_time_body`]), and is then computed in the
//! query, a FIXED value included: the filters of `CALCULATE` are applied inside the context the
//! value is computed in, its own grain. Over a small domain the body keeps P3. Level-of-detail
//! dimensions and FIXED windows keep P3: they are row values, where a filter in `CALCULATE`
//! would transition the row context.

use rfm_ir::NodeId;
use rfm_ir::plan::{
    BinaryOperator, Branch, ColumnRef, ExprNode, Literal, LodRealization, QueryPlan,
    ScalarFunction, ScalarType, TypedExpr, UnaryOperator,
};
use rfm_ir::semantic::AggregateFunction;

use super::options::Deviation;
use super::param_filters::split_and;
use super::relationships::visit_mut;
use super::worksheet::Sheet;
use crate::expr::{
    MAX_COLUMN_VALUES, aggregate_node, is_constant, literal_zero, parameters_in,
    query_time_sum_zero, typed,
};

pub(super) fn split_sum_default(arg: &TypedExpr) -> Option<(TypedExpr, TypedExpr)> {
    let zero = query_time_sum_zero(arg)?.clone();
    let mut arg = arg.clone();
    if let ExprNode::If { otherwise, .. } = &mut arg.node {
        *otherwise = None;
    }
    Some((arg, zero))
}

pub(super) fn sum_default(sum: TypedExpr, zero: TypedExpr) -> TypedExpr {
    typed(
        sum.value_type,
        false,
        ExprNode::Call {
            function: ScalarFunction::IfNull,
            args: vec![sum, zero],
        },
    )
}

/// Finish the P6 SUMs that did not become weighted aggregates.
pub(super) fn lower_measure_defaults(query: &mut QueryPlan) {
    let mut lower = |expr: &mut TypedExpr| {
        if let ExprNode::Aggregate {
            function: AggregateFunction::Sum,
            arg,
            ..
        } = &expr.node
            && let Some((arg, zero)) = split_sum_default(arg)
        {
            *expr = sum_default(aggregate_node(AggregateFunction::Sum, arg), zero);
        }
        Ok::<(), std::convert::Infallible>(())
    };
    for expr in
        query
            .measures
            .iter_mut()
            .map(|m| &mut m.expr)
            .chain(
                query
                    .lods
                    .iter_mut()
                    .filter_map(|l| match &mut l.realization {
                        LodRealization::Query { body, .. } => Some(body),
                        _ => None,
                    }),
            )
    {
        let Ok(()) = visit_mut(expr, &mut lower);
    }
}

/// A conjunct of the argument's condition that reads a parameter.
enum Test {
    /// A comparison of a row side that reads no parameter with a constant.
    Operand {
        /// The conjunct, with its row side replaced by the model column when it is built.
        expr: TypedExpr,
        /// The row side: `true` when it is the left operand.
        row_left: bool,
    },
    /// A conjunct whose every value that varies by row is `row`, which reads no parameter
    /// (over a large domain only).
    Over {
        /// The conjunct, with `row` replaced by the model column when it is built.
        expr: TypedExpr,
        /// The one row value.
        row: TypedExpr,
    },
}

impl Sheet<'_> {
    /// P6: `arg`, an aggregate's argument in a measure, rewritten into the query-time form over
    /// model columns ([`crate::expr::query_time_parts`]), creating those columns; `None`, with
    /// nothing created, when `arg` reads no parameter or is not of the form.
    pub(super) fn query_time_argument(
        &mut self,
        arg: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<TypedExpr> {
        if parameters_in(arg).is_empty() {
            return None;
        }
        let ExprNode::If {
            branches,
            otherwise,
        } = &arg.node
        else {
            return None;
        };
        let null_otherwise = otherwise.as_ref().is_none_or(|o| {
            matches!(
                o.node,
                ExprNode::Literal {
                    value: Literal::Null
                }
            )
        });
        let ([branch], true) = (branches.as_slice(), null_otherwise) else {
            return None;
        };
        if !parameters_in(&branch.then).is_empty() {
            return None;
        }
        let mut conjuncts = Vec::new();
        split_and(branch.when.clone(), &mut conjuncts);
        let large = self
            .lowering
            .value_count(&parameters_in(arg))
            .is_none_or(|n| n > MAX_COLUMN_VALUES);
        let mut fixed: Vec<TypedExpr> = Vec::new();
        let mut tests: Vec<Test> = Vec::new();
        for c in conjuncts {
            if parameters_in(&c).is_empty() {
                fixed.push(c);
                continue;
            }
            if let Some(test) = operand_test(&c) {
                tests.push(test);
                continue;
            }
            if !large {
                return None;
            }
            let row = one_row_value(&c)?;
            tests.push(Test::Over { expr: c, row });
        }
        let dropped = self.options.deviation == Some(Deviation::ParameterConditionDropped);
        let mut parts: Vec<TypedExpr> = Vec::new();
        if let Some(flag) = conjunction(fixed) {
            let column = self.part_column(&flag, &format!("{label} (condition)"), represents);
            parts.push(typed(
                ScalarType::Boolean,
                flag.nullable,
                ExprNode::Column { column },
            ));
        }
        if !dropped {
            for (i, test) in tests.into_iter().enumerate() {
                parts.push(self.column_test(test, label, i + 1, represents));
            }
        }
        let Some(when) = conjunction(parts) else {
            // Only under the deviation, with nothing left to filter on: the plain argument,
            // made a model column as any other.
            return Some(branch.then.clone());
        };
        let then = &branch.then;
        let column = self.part_column(then, &format!("{label} (value)"), represents);
        let value = typed(then.value_type, then.nullable, ExprNode::Column { column });
        Some(typed(
            arg.value_type,
            arg.nullable,
            ExprNode::If {
                branches: vec![Branch { when, then: value }],
                otherwise: None,
            },
        ))
    }

    /// P6 over a measure: every aggregate in `expr` whose argument reads a parameter and is of
    /// the form, rewritten by [`Sheet::query_time_argument`]; the rest as it is.
    pub(super) fn query_time_measure(
        &mut self,
        expr: TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> TypedExpr {
        self.query_time_rewrite(expr, label, represents, false)
    }

    /// P6 over the body of a level-of-detail value: as [`Sheet::query_time_measure`], but only
    /// for the aggregates rule P3 cannot plan (their parameters take more than
    /// [`MAX_COLUMN_VALUES`] values together, or an open set). Over a small domain the body
    /// keeps P3, a column per value, so that a query P3 writes today is written as it was.
    pub(super) fn query_time_body(
        &mut self,
        expr: TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> TypedExpr {
        self.query_time_rewrite(expr, label, represents, true)
    }

    fn query_time_rewrite(
        &mut self,
        expr: TypedExpr,
        label: &str,
        represents: &[&NodeId],
        large_only: bool,
    ) -> TypedExpr {
        let TypedExpr {
            value_type,
            nullable,
            node,
        } = expr;
        let node = match node {
            ExprNode::Aggregate {
                function,
                arg,
                percentile,
            } => {
                let small = large_only && {
                    let parameters = parameters_in(&arg);
                    parameters.is_empty()
                        || self
                            .lowering
                            .value_count(&parameters)
                            .is_some_and(|n| n <= MAX_COLUMN_VALUES)
                };
                let rewritten = if small {
                    None
                } else {
                    self.query_time_argument(&arg, label, represents)
                };
                let arg = match rewritten {
                    Some(rewritten) => Box::new(rewritten),
                    None => {
                        if percentile.is_none()
                            && let Some(e) =
                                self.large_domain_aggregate(function, &arg, label, represents)
                        {
                            return e;
                        }
                        arg
                    }
                };
                ExprNode::Aggregate {
                    function,
                    arg,
                    percentile,
                }
            }
            ExprNode::Unary { op, operand } => ExprNode::Unary {
                op,
                operand: Box::new(self.query_time_rewrite(*operand, label, represents, large_only)),
            },
            ExprNode::Binary { op, left, right } => {
                let left = self.query_time_rewrite(*left, label, represents, large_only);
                let right = self.query_time_rewrite(*right, label, represents, large_only);
                ExprNode::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                }
            }
            ExprNode::If {
                branches,
                otherwise,
            } => {
                let mut out = Vec::new();
                for b in branches {
                    let when = self.query_time_rewrite(b.when, label, represents, large_only);
                    let then = self.query_time_rewrite(b.then, label, represents, large_only);
                    out.push(Branch { when, then });
                }
                let otherwise = otherwise
                    .map(|o| Box::new(self.query_time_rewrite(*o, label, represents, large_only)));
                ExprNode::If {
                    branches: out,
                    otherwise,
                }
            }
            ExprNode::Call { function, args } => ExprNode::Call {
                function,
                args: args
                    .into_iter()
                    .map(|a| self.query_time_rewrite(a, label, represents, large_only))
                    .collect(),
            },
            other => other,
        };
        typed(value_type, nullable, node)
    }

    /// P6 where rule P3 cannot plan `function(arg)` (its parameters take more than
    /// [`MAX_COLUMN_VALUES`] values together): the aggregate in the query-time form after the
    /// rewrites of the module's head, each of which keeps every row's value, null included;
    /// `None`, with nothing created, where P3 can plan it or no rewrite reaches the form.
    pub(super) fn large_domain_aggregate(
        &mut self,
        function: AggregateFunction,
        arg: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<TypedExpr> {
        let parameters = parameters_in(arg);
        if parameters.is_empty()
            || self
                .lowering
                .value_count(&parameters)
                .is_some_and(|n| n <= MAX_COLUMN_VALUES)
        {
            return None;
        }
        let normal = normalized(arg);
        if normal != *arg
            && let Some(q) = self.query_time_argument(&normal, label, represents)
        {
            return Some(aggregate_node(function, q));
        }
        self.zero_else_sum(function, arg, label, represents)
            .or_else(|| self.factored_aggregate(function, arg, label, represents))
            .or_else(|| self.extreme_over_one_value(function, arg, label, represents))
    }

    /// `MIN`, `MAX` or `ATTR` of `arg`, a true-or-false expression whose every value that
    /// varies by row is one expression reading no parameter ([`one_row_value`]), as in
    /// `MAX(p = [c])`: that expression a model column, and the aggregate of `arg` over it
    /// ([`crate::expr::extreme_over_one_column`]). Rows with the same value of the column have
    /// the same `arg`, null included, and none of these aggregates counts rows, so the result
    /// is the one over the rows. Only a true-or-false argument is taken, the form measured
    /// (`docs/spikes/parameters.md`); an extreme of a number of the parameter stays refused.
    fn extreme_over_one_value(
        &mut self,
        function: AggregateFunction,
        arg: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<TypedExpr> {
        if !matches!(
            function,
            AggregateFunction::Min | AggregateFunction::Max | AggregateFunction::Attribute
        ) || arg.value_type != ScalarType::Boolean
        {
            return None;
        }
        let row = one_row_value(arg)?;
        let column = self.part_column(&row, &format!("{label} (operand)"), represents);
        let with = typed(row.value_type, row.nullable, ExprNode::Column { column });
        Some(aggregate_node(function, replaced(arg, &row, &with)))
    }

    /// `SUM` or `AVG` of `x * k`, `k * x`, `x / k` or `-x`, where `k` has one value for every
    /// row ([`is_constant`]): that aggregate of `x`, then times `k`, divided by `k` or negated.
    /// A row where `x` is null is null on both sides and left out of both aggregates; a null
    /// `k` makes every row null, and so the aggregate, on both sides. A divisor is taken only
    /// where it is a literal or one parameter's value under the state, a number ([`divisor`]).
    /// `x` is planned by P6, by the rewrites, by another factor, or as a plain model
    /// column when it reads no parameter. `None`, with nothing created, for any other
    /// aggregate or shape.
    fn factored_aggregate(
        &mut self,
        function: AggregateFunction,
        arg: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<TypedExpr> {
        if !matches!(function, AggregateFunction::Sum | AggregateFunction::Avg) {
            return None;
        }
        let varying = |e: &TypedExpr| !is_constant(e);
        let (x, outer): (&TypedExpr, Box<dyn FnOnce(TypedExpr) -> ExprNode>) = match &arg.node {
            ExprNode::Unary {
                op: UnaryOperator::Neg,
                operand,
            } => (
                operand,
                Box::new(|a| ExprNode::Unary {
                    op: UnaryOperator::Neg,
                    operand: Box::new(a),
                }),
            ),
            ExprNode::Binary {
                op: BinaryOperator::Mul,
                left,
                right,
            } if varying(left) && is_constant(right) => {
                let k = (**right).clone();
                (
                    left,
                    Box::new(move |a| ExprNode::Binary {
                        op: BinaryOperator::Mul,
                        left: Box::new(a),
                        right: Box::new(k),
                    }),
                )
            }
            ExprNode::Binary {
                op: BinaryOperator::Mul,
                left,
                right,
            } if is_constant(left) && varying(right) => {
                let k = (**left).clone();
                (
                    right,
                    Box::new(move |a| ExprNode::Binary {
                        op: BinaryOperator::Mul,
                        left: Box::new(k),
                        right: Box::new(a),
                    }),
                )
            }
            ExprNode::Binary {
                op: BinaryOperator::Div,
                left,
                right,
            } if varying(left) && divisor(right) => {
                let k = (**right).clone();
                (
                    left,
                    Box::new(move |a| ExprNode::Binary {
                        op: BinaryOperator::Div,
                        left: Box::new(a),
                        right: Box::new(k),
                    }),
                )
            }
            _ => return None,
        };
        let inner = self.factor(function, x, label, represents)?;
        if self.options.deviation == Some(Deviation::FactorDropped) {
            return Some(inner);
        }
        let value_type = aggregate_node(function, arg.clone()).value_type;
        Some(typed(value_type, true, outer(inner)))
    }

    /// `function(x)` for a factor of [`Sheet::factored_aggregate`]: a plain model column when
    /// `x` reads no parameter (and no level-of-detail value or window), else the forms of
    /// [`Sheet::large_domain_aggregate`] without its test of the domain, which the whole
    /// argument has passed.
    fn factor(
        &mut self,
        function: AggregateFunction,
        x: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<TypedExpr> {
        if parameters_in(x).is_empty() {
            let mut computed = false;
            crate::functions::visit(x, &mut |e| {
                computed |= matches!(
                    e.node,
                    ExprNode::Lod { .. } | ExprNode::Window { .. } | ExprNode::Aggregate { .. }
                );
            });
            if computed {
                return None;
            }
            let column = self.part_column(x, &format!("{label} (value)"), represents);
            let value = typed(x.value_type, x.nullable, ExprNode::Column { column });
            return Some(aggregate_node(function, value));
        }
        if let Some(q) = self.query_time_argument(x, label, represents) {
            return Some(aggregate_node(function, q));
        }
        let normal = normalized(x);
        if normal != *x
            && let Some(q) = self.query_time_argument(&normal, label, represents)
        {
            return Some(aggregate_node(function, q));
        }
        self.zero_else_sum(function, x, label, represents)
            .or_else(|| self.factored_aggregate(function, x, label, represents))
    }

    /// `SUM(IF c THEN v ELSE 0 END)`, `v` free of parameters and never null, as
    /// `IFNULL(SUM(IF c THEN v END), 0)`. Every row of a cell gives `v` or 0, never null, so
    /// the cell's sum is the sum of `v` over the rows where `c` is true, or 0 where there are
    /// none; a row where `c` is null takes the `ELSE`, as it is not kept by the condition. A
    /// cell with no rows is no group either way: the measure is never blank, as a count is.
    fn zero_else_sum(
        &mut self,
        function: AggregateFunction,
        arg: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> Option<TypedExpr> {
        if function != AggregateFunction::Sum {
            return None;
        }
        let ExprNode::If {
            branches,
            otherwise: Some(zero),
        } = &arg.node
        else {
            return None;
        };
        let [branch] = branches.as_slice() else {
            return None;
        };
        if !literal_zero(zero) || branch.then.nullable || !parameters_in(&branch.then).is_empty() {
            return None;
        }
        let conditioned = normalized(&typed(
            arg.value_type,
            true,
            ExprNode::If {
                branches: vec![branch.clone()],
                otherwise: None,
            },
        ));
        let mut q = self.query_time_argument(&conditioned, label, represents)?;
        // Keep the ELSE on the argument until the join grain is known; an authored
        // IFNULL outside SUM is a different expression.
        if self.defer_measure_defaults
            && let ExprNode::If { otherwise, .. } = &mut q.node
        {
            *otherwise = Some(zero.clone());
            return Some(aggregate_node(function, q));
        }
        Some(sum_default(aggregate_node(function, q), (**zero).clone()))
    }

    /// The model column computing `e`: `e` itself where it already is one. A measure P6 has
    /// rewritten can be rewritten again (a table calculation's sort measure is lowered as a
    /// measure, then again as the calculation's hidden measure); its parts are then model
    /// columns, and a derived column over a model column has no Spark form. Reusing them makes
    /// the rewrite of a rewritten measure that measure.
    fn part_column(&mut self, e: &TypedExpr, label: &str, represents: &[&NodeId]) -> ColumnRef {
        if let ExprNode::Column { column } = &e.node {
            return column.clone();
        }
        self.column(e, label, represents)
    }

    /// The conjunct of `test` with its row value replaced by a model column computing it.
    fn column_test(
        &mut self,
        test: Test,
        label: &str,
        index: usize,
        represents: &[&NodeId],
    ) -> TypedExpr {
        let (expr, row_left) = match test {
            Test::Operand { expr, row_left } => (expr, row_left),
            Test::Over { expr, row } => {
                let column =
                    self.part_column(&row, &format!("{label} (operand {index})"), represents);
                let with = typed(row.value_type, row.nullable, ExprNode::Column { column });
                return replaced(&expr, &row, &with);
            }
        };
        let TypedExpr {
            value_type,
            nullable,
            node,
        } = expr;
        let ExprNode::Binary { op, left, right } = node else {
            return typed(value_type, nullable, node);
        };
        let (row, constant) = if row_left {
            (left, right)
        } else {
            (right, left)
        };
        let column = self.part_column(&row, &format!("{label} (operand {index})"), represents);
        let row = Box::new(typed(
            row.value_type,
            row.nullable,
            ExprNode::Column { column },
        ));
        let (left, right) = if row_left {
            (row, constant)
        } else {
            (constant, row)
        };
        typed(value_type, nullable, ExprNode::Binary { op, left, right })
    }
}

/// `c` as a [`Test::Operand`]: a comparison of a row side that reads no parameter with a
/// constant ([`is_constant`]).
fn operand_test(c: &TypedExpr) -> Option<Test> {
    let ExprNode::Binary { op, left, right } = &c.node else {
        return None;
    };
    if !matches!(
        op,
        BinaryOperator::Eq
            | BinaryOperator::Ne
            | BinaryOperator::Lt
            | BinaryOperator::Le
            | BinaryOperator::Gt
            | BinaryOperator::Ge
    ) {
        return None;
    }
    let row_side = |row: &TypedExpr, other: &TypedExpr| {
        parameters_in(row).is_empty() && !is_constant(row) && is_constant(other)
    };
    let row_left = if row_side(left, right) {
        true
    } else if row_side(right, left) {
        false
    } else {
        return None;
    };
    Some(Test::Operand {
        expr: c.clone(),
        row_left,
    })
}

/// The one value of `c` that varies by row, for a [`Test::Over`]: every largest
/// sub-expression of `c` that reads no parameter and is not constant is the same expression,
/// computed from the row's columns alone (no level-of-detail value, aggregate or window).
/// `None` where there is none or there are two.
fn one_row_value(c: &TypedExpr) -> Option<TypedExpr> {
    fn walk<'e>(e: &'e TypedExpr, out: &mut Vec<&'e TypedExpr>) -> bool {
        if parameters_in(e).is_empty() {
            if is_constant(e) {
                return true;
            }
            let mut computed = false;
            crate::functions::visit(e, &mut |x| {
                computed |= matches!(
                    x.node,
                    ExprNode::Lod { .. }
                        | ExprNode::Aggregate { .. }
                        | ExprNode::Window { .. }
                        | ExprNode::Cell { .. }
                );
            });
            out.push(e);
            return !computed;
        }
        match &e.node {
            ExprNode::Parameter { .. } | ExprNode::Literal { .. } => true,
            ExprNode::Unary { operand, .. } => walk(operand, out),
            ExprNode::Binary { left, right, .. } => walk(left, out) && walk(right, out),
            ExprNode::If {
                branches,
                otherwise,
            } => {
                branches
                    .iter()
                    .all(|b| walk(&b.when, out) && walk(&b.then, out))
                    && otherwise.as_ref().is_none_or(|o| walk(o, out))
            }
            ExprNode::Call { args, .. } => args.iter().all(|a| walk(a, out)),
            _ => false,
        }
    }
    let mut rows = Vec::new();
    if !walk(c, &mut rows) {
        return None;
    }
    let (first, rest) = rows.split_first()?;
    rest.iter().all(|r| r == first).then(|| (*first).clone())
}

/// `e` with every occurrence of `part` replaced by `with`.
fn replaced(e: &TypedExpr, part: &TypedExpr, with: &TypedExpr) -> TypedExpr {
    if e == part {
        return with.clone();
    }
    let node = match &e.node {
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op: *op,
            operand: Box::new(replaced(operand, part, with)),
        },
        ExprNode::Binary { op, left, right } => ExprNode::Binary {
            op: *op,
            left: Box::new(replaced(left, part, with)),
            right: Box::new(replaced(right, part, with)),
        },
        ExprNode::If {
            branches,
            otherwise,
        } => ExprNode::If {
            branches: branches
                .iter()
                .map(|b| Branch {
                    when: replaced(&b.when, part, with),
                    then: replaced(&b.then, part, with),
                })
                .collect(),
            otherwise: otherwise
                .as_ref()
                .map(|o| Box::new(replaced(o, part, with))),
        },
        ExprNode::Call { function, args } => ExprNode::Call {
            function: *function,
            args: args.iter().map(|a| replaced(a, part, with)).collect(),
        },
        other => other.clone(),
    };
    typed(e.value_type, e.nullable, node)
}

/// `IF c THEN v END` (no `ELSE`, or `ELSE NULL`, one branch): `c` and `v`.
fn null_else_branch(e: &TypedExpr) -> Option<(&TypedExpr, &TypedExpr)> {
    let ExprNode::If {
        branches,
        otherwise,
    } = &e.node
    else {
        return None;
    };
    let null_otherwise = otherwise.as_ref().is_none_or(|o| {
        matches!(
            o.node,
            ExprNode::Literal {
                value: Literal::Null
            }
        )
    });
    match (branches.as_slice(), null_otherwise) {
        ([branch], true) => Some((&branch.when, &branch.then)),
        _ => None,
    }
}

/// `e` with two rewrites applied bottom up, each keeping every row's value:
///
/// - `IF a THEN IF b THEN v END END` is `IF a AND b THEN v END`: where `a` or `b` is false or
///   null neither takes a branch, and both are null;
/// - `IF c THEN x END op IF c THEN y END` (`op` one of `+ - * /`) is `IF c THEN x op y END`:
///   where `c` is false or null both operands are null, and so is the result.
fn normalized(e: &TypedExpr) -> TypedExpr {
    match &e.node {
        ExprNode::If { .. } => {
            let Some((when, then)) = null_else_branch(e) else {
                return e.clone();
            };
            let then = normalized(then);
            let branch = match null_else_branch(&then) {
                Some((inner, value)) => Branch {
                    when: and(when.clone(), inner.clone()),
                    then: value.clone(),
                },
                None => Branch {
                    when: when.clone(),
                    then,
                },
            };
            typed(
                e.value_type,
                e.nullable,
                ExprNode::If {
                    branches: vec![branch],
                    otherwise: None,
                },
            )
        }
        ExprNode::Binary {
            op:
                op @ (BinaryOperator::Add
                | BinaryOperator::Sub
                | BinaryOperator::Mul
                | BinaryOperator::Div),
            left,
            right,
        } => {
            let left = normalized(left);
            let right = normalized(right);
            if let (Some((c, x)), Some((d, y))) =
                (null_else_branch(&left), null_else_branch(&right))
                && c == d
            {
                let value = typed(
                    e.value_type,
                    x.nullable || y.nullable || *op == BinaryOperator::Div,
                    ExprNode::Binary {
                        op: *op,
                        left: Box::new(x.clone()),
                        right: Box::new(y.clone()),
                    },
                );
                return typed(
                    e.value_type,
                    true,
                    ExprNode::If {
                        branches: vec![Branch {
                            when: c.clone(),
                            then: value,
                        }],
                        otherwise: None,
                    },
                );
            }
            typed(
                e.value_type,
                e.nullable,
                ExprNode::Binary {
                    op: *op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            )
        }
        _ => e.clone(),
    }
}

/// Whether `k` is a literal or one parameter's value, a finite number: the divisor
/// [`Sheet::factored_aggregate`] takes. Zero included: the quotient is `DIVIDE`, blank for a
/// zero divisor, where Tableau's `x / 0` is null in every row and so is the aggregate. That
/// zero state is not verified against Tableau. A divisor computed from parameters is not
/// evaluated, and a null one is not taken.
fn divisor(k: &TypedExpr) -> bool {
    let (ExprNode::Literal { value } | ExprNode::Parameter { value, .. }) = &k.node else {
        return false;
    };
    match value {
        Literal::Integer { .. } => true,
        Literal::Real { value } => value.parse::<f64>().is_ok_and(f64::is_finite),
        _ => false,
    }
}

/// `a AND b`.
fn and(a: TypedExpr, b: TypedExpr) -> TypedExpr {
    let nullable = a.nullable || b.nullable;
    typed(
        ScalarType::Boolean,
        nullable,
        ExprNode::Binary {
            op: BinaryOperator::And,
            left: Box::new(a),
            right: Box::new(b),
        },
    )
}

/// `a AND b AND …` of `parts`, left to right; `None` when there are none.
fn conjunction(parts: Vec<TypedExpr>) -> Option<TypedExpr> {
    parts.into_iter().reduce(and)
}
