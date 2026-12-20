//! Level-of-detail expressions: an aggregate of a level-of-detail value becomes a request the
//! planner places at its own grain; a static FIXED expression in a row-level context becomes
//! window aggregates over its dimensions.

use rfm_ir::NodeId;
use rfm_ir::calc::{Expr, LodKind};
use rfm_ir::plan::{BinaryOperator, Branch, ExprNode, TypedExpr, UnaryOperator};
use rfm_ir::semantic::{AggregateFunction, Calc, CalcStatus, Field};

use super::types::{aggregate_node, aggregate_type, typed};
use super::{LodRequest, Lowered, Lowering, Mode, Scope, field_label};
use crate::{Deviation, blockers as b};
impl<'a> Lowering<'a> {
    /// When `arg` is exactly a level-of-detail expression (inline, or a reference to a
    /// calculation that is one), or a conditional parameters decide down to one
    /// ([`Lowering::decided_lod_argument`]), records it and returns its value node.
    pub(super) fn lod_argument(
        &mut self,
        arg: &Expr,
        scope: Scope<'a>,
    ) -> Option<Option<TypedExpr>> {
        let arg = strip_parens(arg);
        match arg {
            Expr::Lod(lod) => Some(self.lod_request(lod, scope)),
            Expr::Field(f) => {
                let field = self.reference_quiet(f.span, scope)?;
                match exact_lod(field) {
                    Some((calc, Expr::Lod(lod))) => {
                        Some(self.lod_request(lod, Scope { field, calc }))
                    }
                    _ => self.decided_lod_argument(arg, scope),
                }
            }
            Expr::If(_) | Expr::Case(_) => self.decided_lod_argument(arg, scope),
            _ => None,
        }
    }

    pub(super) fn reference_quiet(
        &self,
        span: rfm_ir::Span,
        scope: Scope<'a>,
    ) -> Option<&'a Field> {
        let model = self.model;
        scope
            .calc
            .references
            .iter()
            .find(|r| r.span == span)
            .and_then(|r| r.target.as_ref())
            .and_then(|id| model.field(id))
    }

    pub(super) fn lod_request(
        &mut self,
        lod: &rfm_ir::calc::LodExpr,
        scope: Scope<'a>,
    ) -> Option<TypedExpr> {
        let node = Some(&scope.field.id);
        if self.in_lod_body {
            if self.in_fixed_body && matches!(lod.kind, LodKind::Fixed | LodKind::Table) {
                return self.nested_fixed(lod, scope);
            }
            self.block(
                b::NESTED_LOD.raise(),
                node,
                "nested level-of-detail expressions other than a FIXED expression aggregated \
                 directly in the body of another FIXED expression",
            );
            return None;
        }
        let mark = self.params.mark();
        let dimensions = self.lod_dimensions(lod, scope)?;
        let outer = std::mem::replace(
            &mut self.outer_dimensions,
            dimensions.iter().map(|(_, e)| e.clone()).collect(),
        );
        self.in_lod_body = true;
        self.in_fixed_body = kind_is_fixed(lod.kind);
        let body = self.expr(&lod.body, scope, Mode::Aggregate);
        self.outer_dimensions = outer;
        self.in_lod_body = false;
        self.in_fixed_body = false;
        let body = self.settle(body?, node)?;
        let kind = if lod.kind == LodKind::Table {
            LodKind::Fixed
        } else {
            lod.kind
        };
        let existing = self.lods.iter().position(|r| {
            r.calc == scope.field.id
                && r.kind == kind
                && r.lowered.as_ref().unwrap_or(&r.body) == &body
                && r.dimensions == dimensions
        });
        let index = match existing {
            Some(i) => i,
            None => {
                let mut definitions: Vec<&TypedExpr> = dimensions.iter().map(|(_, e)| e).collect();
                let literal_label = self.state_label(mark, &field_label(scope.field), &definitions);
                definitions.push(&body);
                let label = self.state_label(mark, &field_label(scope.field), &definitions);
                self.lods.push(LodRequest {
                    calc: scope.field.id.clone(),
                    label,
                    kind,
                    dimensions,
                    value_type: body.value_type,
                    body,
                    literal_label,
                    lowered: None,
                });
                self.lods.len() - 1
            }
        };
        let request = &self.lods[index];
        Some(typed(
            request.value_type,
            true,
            ExprNode::Lod {
                name: format!("#{index}"),
            },
        ))
    }

    pub(super) fn lod_dimensions(
        &mut self,
        lod: &rfm_ir::calc::LodExpr,
        scope: Scope<'a>,
    ) -> Option<Vec<(Option<NodeId>, TypedExpr)>> {
        let node = Some(&scope.field.id);
        let row = Mode::Row {
            under_aggregate: false,
        };
        let mut dims = Vec::new();
        let mut ok = true;
        for dim in &lod.dimensions {
            let saved = (self.in_lod_body, self.in_lod_dimension);
            self.in_lod_body = true;
            self.in_lod_dimension = true;
            let (id, value) = match strip_parens(dim) {
                Expr::Field(f) => self
                    .reference(f.span, scope)
                    .map(|field| (Some(field.id.clone()), self.field(field, row))),
                Expr::Qualified(q) => self
                    .reference(q.span, scope)
                    .map(|field| (Some(field.id.clone()), self.field(field, row))),
                // A FIXED expression groups the rows by the value of each dimension, whatever
                // computes it; INCLUDE and EXCLUDE name the view's dimensions, so an
                // expression there has no evidence yet.
                other if matches!(lod.kind, LodKind::Fixed | LodKind::Table) => {
                    Some((None, self.expr(other, scope, row)))
                }
                _ => {
                    self.block(
                        b::LOD_DIMENSION_EXPRESSION.raise(),
                        node,
                        "an INCLUDE or EXCLUDE dimension is an expression",
                    );
                    None
                }
            }
            .unzip();
            (self.in_lod_body, self.in_lod_dimension) = saved;
            let Some(id) = id else {
                ok = false;
                continue;
            };
            match value.flatten().and_then(|v| self.settle(v, node)) {
                Some(v) => dims.push((id, v)),
                None => ok = false,
            }
        }
        ok.then_some(dims)
    }

    pub(super) fn lod_in_expression(
        &mut self,
        lod: &rfm_ir::calc::LodExpr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let fixed = matches!(lod.kind, LodKind::Fixed | LodKind::Table);
        if self.in_lod_body {
            // Rule L10 of `docs/spikes/data-model.md`: a FIXED inside a row expression
            // in another body keeps its own grain.
            if matches!(mode, Mode::Row { .. })
                && fixed
                && !self.in_lod_dimension
                && (!self.dynamic_fixed || self.context_rows.is_some())
            {
                let saved = (self.in_lod_body, self.in_fixed_body);
                let value = self.fixed_window(lod, scope);
                (self.in_lod_body, self.in_fixed_body) = saved;
                return value.map(|v| Lowered::typed(self.nested_lod_deviated(v)));
            }
            return self.block(
                b::NESTED_LOD.raise(),
                node,
                "nested level-of-detail expressions",
            );
        }
        match mode {
            Mode::Row { .. } if fixed && self.dynamic_fixed => {
                if !lod.dimensions.is_empty() {
                    // Rule L7: under context filters fixed in the workbook, a window over the
                    // rows they keep.
                    if self.context_rows.is_some() {
                        return self.fixed_window(lod, scope).map(Lowered::typed);
                    }
                    return self.block(
                        b::DYNAMIC_FIXED.raise(),
                        node,
                        "a FIXED expression with dimensions inside a row-level expression is \
                         computed after a context filter that a viewer can change or that is not \
                         a condition on the table's rows, and a value per row at its grain is \
                         not an approved query form",
                    );
                }
                // One value for the whole table under the context filters: a variable of the
                // query, compared with the row's columns where it is aggregated.
                self.lod_request(lod, scope).map(Lowered::typed)
            }
            Mode::Row { .. } if fixed => self.fixed_window(lod, scope).map(Lowered::typed),
            // Rule L-X: the aggregate around it rewrites it (`exclude_aggregate`) or blocks.
            Mode::Row {
                under_aggregate: true,
            } if lod.kind == LodKind::Exclude => self.lod_request(lod, scope).map(Lowered::typed),
            _ => self.block(
                b::LOD_IN_EXPRESSION.member(lod_kind_name(lod.kind)),
                node,
                "a level-of-detail expression inside a larger expression is planned only for a \
                 FIXED or table-scoped expression used as a row value",
            ),
        }
    }

    /// Rule L-X: `function` of `arg`, a row-level value that holds the value of an EXCLUDE
    /// expression, as an expression of aggregates that the query forms already compute. An
    /// EXCLUDE value has one combination per mark (`planner/lod.rs`), so it is constant over the
    /// rows of a mark:
    /// - an expression of EXCLUDE values, literals and parameters alone is one value per mark,
    ///   which AVG, MIN, MAX and ATTR all return: each value is read per mark. SUM of it is
    ///   refused: it is the value or the value times the mark's rows, by whether Tableau takes
    ///   it once per mark or joins it to every row, and no capture has decided that;
    /// - SUM or AVG of `x * e`, `e * x` or `x / e`, with `e` such an expression and `x` free of
    ///   level-of-detail values, is `AGG(x) * e` or `AGG(x) / e`: linear in `x`, with the same
    ///   nulls (a null or zero `e` makes every row's product or quotient null, and the
    ///   aggregate's too).
    ///
    /// `None` when `arg` holds no EXCLUDE value inside a larger expression; otherwise the rewritten aggregate, or nothing
    /// with the shape blocked.
    pub(crate) fn exclude_aggregate(
        &mut self,
        function: AggregateFunction,
        arg: &TypedExpr,
        node: Option<&NodeId>,
    ) -> Option<Option<TypedExpr>> {
        if !self.exclude_inside(arg) {
            return None;
        }
        let rewritten = if self.excludes_only(arg) {
            matches!(
                function,
                AggregateFunction::Avg
                    | AggregateFunction::Min
                    | AggregateFunction::Max
                    | AggregateFunction::Attribute
            )
            .then(|| self.mark_value(function, arg))
        } else if matches!(function, AggregateFunction::Sum | AggregateFunction::Avg) {
            self.scaled(function, arg)
        } else {
            None
        };
        Some(match rewritten {
            Some(e) => Some(TypedExpr {
                value_type: aggregate_type(function, arg.value_type),
                nullable: true,
                node: e.node,
            }),
            None => {
                self.refuse_exclude(node);
                None
            }
        })
    }

    /// Blocks an EXCLUDE value in an aggregate's argument outside rule L-X.
    pub(super) fn refuse_exclude(&mut self, node: Option<&NodeId>) {
        self.block(
            b::LOD_IN_EXPRESSION.member(lod_kind_name(LodKind::Exclude)),
            node,
            "an EXCLUDE expression inside a larger expression is planned only in an expression of \
             EXCLUDE values alone under AVG, MIN, MAX or ATTR (not SUM: whether Tableau takes \
             it once per mark or once per row is not established), or as a factor or divisor \
             of a row value under SUM or AVG (rule L-X)",
        );
    }

    /// Whether `e` holds the value of an EXCLUDE expression inside a larger expression: an
    /// argument that is a level-of-detail value alone is the existing form (`planner/lod.rs`).
    pub(crate) fn exclude_inside(&self, e: &TypedExpr) -> bool {
        !matches!(e.node, ExprNode::Lod { .. }) && self.holds_exclude(e)
    }

    /// Whether `e` holds the value of an EXCLUDE expression.
    pub(crate) fn holds_exclude(&self, e: &TypedExpr) -> bool {
        let mut found = false;
        crate::functions::visit(e, &mut |n| {
            found |= matches!(&n.node, ExprNode::Lod { name } if self.is_exclude(name));
        });
        found
    }

    fn is_exclude(&self, name: &str) -> bool {
        name.strip_prefix('#')
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| self.lods.get(i))
            .is_some_and(|r| r.kind == LodKind::Exclude)
    }

    /// Whether `e` reads nothing but EXCLUDE values, literals and parameters: one value per mark.
    fn excludes_only(&self, e: &TypedExpr) -> bool {
        match &e.node {
            ExprNode::Lod { name } => self.is_exclude(name),
            ExprNode::Literal { .. } | ExprNode::Parameter { .. } => true,
            ExprNode::Unary { operand, .. } => self.excludes_only(operand),
            ExprNode::Binary { left, right, .. } => {
                self.excludes_only(left) && self.excludes_only(right)
            }
            ExprNode::If {
                branches,
                otherwise,
            } => {
                branches
                    .iter()
                    .all(|b| self.excludes_only(&b.when) && self.excludes_only(&b.then))
                    && otherwise.as_deref().is_none_or(|o| self.excludes_only(o))
            }
            ExprNode::Call { args, .. } => args.iter().all(|a| self.excludes_only(a)),
            ExprNode::Source { .. }
            | ExprNode::Column { .. }
            | ExprNode::Aggregate { .. }
            | ExprNode::Window { .. }
            | ExprNode::Cell { .. } => false,
        }
    }

    /// `function(e)` for SUM or AVG, where `e` is a row value scaled by EXCLUDE values (rule
    /// L-X); `None` for any other shape.
    fn scaled(&self, function: AggregateFunction, e: &TypedExpr) -> Option<TypedExpr> {
        if !holds_lod(e) {
            return Some(aggregate_node(function, e.clone()));
        }
        let node = match &e.node {
            ExprNode::Binary { op, left, right }
                if matches!(op, BinaryOperator::Mul | BinaryOperator::Div)
                    && self.excludes_only(right)
                    && self.holds_exclude(right) =>
            {
                ExprNode::Binary {
                    op: *op,
                    left: Box::new(self.scaled(function, left)?),
                    right: Box::new(self.mark_value(function, right)),
                }
            }
            ExprNode::Binary {
                op: BinaryOperator::Mul,
                left,
                right,
            } if self.excludes_only(left) && self.holds_exclude(left) => ExprNode::Binary {
                op: BinaryOperator::Mul,
                left: Box::new(self.mark_value(function, left)),
                right: Box::new(self.scaled(function, right)?),
            },
            ExprNode::Unary {
                op: UnaryOperator::Neg,
                operand,
            } => ExprNode::Unary {
                op: UnaryOperator::Neg,
                operand: Box::new(self.scaled(function, operand)?),
            },
            _ => return None,
        };
        Some(typed(e.value_type, true, node))
    }

    /// `e`, an expression of EXCLUDE values read inside `function`, as its value per mark
    /// (rule L-X). Under the `exclude-summed-per-row` deviation, SUM reads it summed over the
    /// mark's rows instead, as if the value were a row value repeated on each row.
    fn mark_value(&self, function: AggregateFunction, e: &TypedExpr) -> TypedExpr {
        let value = per_mark(e.clone());
        if function != AggregateFunction::Sum
            || self.nested_lod_deviation != Some(Deviation::ExcludeSummedPerRow)
        {
            return value;
        }
        let rows = aggregate_node(
            AggregateFunction::Count,
            typed(
                rfm_ir::plan::ScalarType::Integer,
                false,
                ExprNode::Literal {
                    value: rfm_ir::plan::Literal::Integer { value: 1 },
                },
            ),
        );
        typed(
            value.value_type,
            true,
            ExprNode::Binary {
                op: BinaryOperator::Mul,
                left: Box::new(value),
                right: Box::new(rows),
            },
        )
    }

    /// A FIXED or table-scoped expression as a row value: its aggregates as windows over its
    /// dimensions.
    fn fixed_window(&mut self, lod: &rfm_ir::calc::LodExpr, scope: Scope<'a>) -> Option<TypedExpr> {
        let node = Some(&scope.field.id);
        if self.opening
            && lod.dimensions.is_empty()
            && let Some(value) = self.opening_extreme(lod, scope)
        {
            return value;
        }
        let dimensions = self.lod_dimensions(lod, scope)?;
        let outer = std::mem::replace(
            &mut self.outer_dimensions,
            dimensions.iter().map(|(_, e)| e.clone()).collect(),
        );
        self.in_lod_body = true;
        self.in_fixed_body = true;
        let body = self.expr(&lod.body, scope, Mode::Aggregate);
        self.outer_dimensions = outer;
        self.in_lod_body = false;
        self.in_fixed_body = false;
        let body = self.settle(body?, node)?;
        let partition: Vec<TypedExpr> = if self.drop_fixed_partition {
            Vec::new()
        } else {
            dimensions.into_iter().map(|(_, e)| e).collect()
        };
        let windowed = to_window(body, &partition);
        if !self.fixed_windows.contains(&scope.field.id) {
            self.fixed_windows.push(scope.field.id.clone());
        }
        Some(match &self.context_rows {
            Some(rows) => within(windowed, rows),
            None => windowed,
        })
    }

    fn nested_lod_deviated(&self, value: TypedExpr) -> TypedExpr {
        match self.nested_lod_deviation {
            Some(Deviation::NestedFixedRowValue) => unwindowed(value),
            Some(Deviation::NestedFixedInOuterPartition) => {
                self.outer_dimensions.iter().fold(value, partitioned_once)
            }
            _ => value,
        }
    }
}

impl<'a> Lowering<'a> {
    /// In an opening query ([`Lowering::opening`]), a FIXED or table-scoped expression with no
    /// dimension whose body is `MIN`, `MAX` or `ATTR` of an argument that reads a
    /// level-of-detail value: when the argument is one value over the whole table (it reads the
    /// rows only through FIXED or table-scoped expressions with no dimension, see
    /// [`one_value_over_table`]), that argument, since the extreme of one value over the rows is
    /// that value, and with no row there is no group either way. It blocks (`nestedLod`) when
    /// the argument is not one such value. `None` when the body is not such an aggregate, or
    /// its argument reads no level-of-detail value: the expression is then a window as any.
    fn opening_extreme(
        &mut self,
        lod: &rfm_ir::calc::LodExpr,
        scope: Scope<'a>,
    ) -> Option<Option<TypedExpr>> {
        let Expr::Call(call) = strip_parens(&lod.body) else {
            return None;
        };
        let [arg] = call.args.as_slice() else {
            return None;
        };
        let function = call.function.as_ref()?;
        if !(function.aggregate && matches!(function.name.as_str(), "MIN" | "MAX" | "ATTR")) {
            return None;
        }
        let row = Mode::Row {
            under_aggregate: false,
        };
        let reads_lod = self.probe(|l| {
            l.expr(arg, scope, row)
                .is_some_and(|v| reads_window(&v.expr))
        });
        if !reads_lod {
            return None;
        }
        let node = Some(&scope.field.id);
        let value = self.expr(arg, scope, row);
        let Some(value) = value.and_then(|v| self.settle(v, node)) else {
            return Some(None);
        };
        if !one_value_over_table(&value) {
            self.block(
                b::NESTED_LOD.raise(),
                node,
                "the value a parameter opens on aggregates a value that is not one value over \
                 the whole table (it reads a column outside a FIXED expression with no \
                 dimension, or one with dimensions), so its opening query is not planned",
            );
            return Some(None);
        }
        if !self.fixed_windows.contains(&scope.field.id) {
            self.fixed_windows.push(scope.field.id.clone());
        }
        Some(Some(value))
    }

    /// A FIXED expression aggregated directly in the body of another FIXED expression (rule L6
    /// of `docs/spikes/data-model.md`): its value is a row value at its own grain, a window
    /// over its dimensions, and the enclosing aggregate becomes a window whose argument is that
    /// window. The value is static, so a physical column; under a context filter that removes
    /// rows it would change with the filter, so it blocks.
    fn nested_fixed(&mut self, lod: &rfm_ir::calc::LodExpr, scope: Scope<'a>) -> Option<TypedExpr> {
        let node = Some(&scope.field.id);
        if self.dynamic_fixed {
            self.block(
                b::DYNAMIC_FIXED.raise(),
                node,
                "a nested FIXED expression is computed after a context filter, so it cannot be \
                 a precomputed column, and its grain is not an approved query form",
            );
            return None;
        }
        let dimensions = self.lod_dimensions(lod, scope)?;
        self.in_fixed_body = false;
        let body = self.expr(&lod.body, scope, Mode::Aggregate);
        self.in_fixed_body = true;
        let body = self.settle(body?, node)?;
        let partition: Vec<TypedExpr> = if self.drop_fixed_partition {
            Vec::new()
        } else {
            dimensions.into_iter().map(|(_, e)| e).collect()
        };
        let mut window = to_window(body, &partition);
        if self.nested_value_recomputed {
            // The inner window's argument behind an always-true condition: the same sum, but no
            // longer the expression met elsewhere, so that one is computed again.
            if let ExprNode::Window { arg, .. } = &mut window.node {
                let inner = (**arg).clone();
                **arg = typed(
                    inner.value_type,
                    true,
                    ExprNode::If {
                        branches: vec![Branch {
                            when: typed(
                                rfm_ir::plan::ScalarType::Boolean,
                                false,
                                ExprNode::Literal {
                                    value: rfm_ir::plan::Literal::Boolean { value: true },
                                },
                            ),
                            then: inner,
                        }],
                        otherwise: None,
                    },
                );
            }
        }
        Some(window)
    }
}

/// Whether `e` reads a window (a FIXED value as a row value).
fn reads_window(e: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(e, &mut |n| {
        found |= matches!(n.node, ExprNode::Window { .. });
    });
    found
}

/// Whether `e` is one value over the whole table: literals, and windows with no partition (FIXED
/// values with no dimension), through operators, conditionals and scalar functions; no column
/// outside such a window, no aggregate, parameter or cell.
fn one_value_over_table(e: &TypedExpr) -> bool {
    match &e.node {
        ExprNode::Window { partition_by, .. } => partition_by.is_empty(),
        ExprNode::Literal { .. } => true,
        ExprNode::Unary { operand, .. } => one_value_over_table(operand),
        ExprNode::Binary { left, right, .. } => {
            one_value_over_table(left) && one_value_over_table(right)
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            branches
                .iter()
                .all(|b| one_value_over_table(&b.when) && one_value_over_table(&b.then))
                && otherwise.as_deref().is_none_or(one_value_over_table)
        }
        ExprNode::Call { args, .. } => args.iter().all(one_value_over_table),
        ExprNode::Source { .. }
        | ExprNode::Column { .. }
        | ExprNode::Aggregate { .. }
        | ExprNode::Lod { .. }
        | ExprNode::Parameter { .. }
        | ExprNode::Cell { .. } => false,
    }
}

const fn kind_is_fixed(kind: LodKind) -> bool {
    matches!(kind, LodKind::Fixed | LodKind::Table)
}

/// Whether `e` holds any level-of-detail value.
fn holds_lod(e: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(e, &mut |n| found |= matches!(n.node, ExprNode::Lod { .. }));
    found
}

/// `e`, an expression of level-of-detail values with one combination per mark, with each value
/// read per mark (rule L-X): `MIN` of it, which is the value itself (`dax.rs`, `lod_aggregate`).
fn per_mark(e: TypedExpr) -> TypedExpr {
    let TypedExpr {
        value_type,
        nullable,
        node,
    } = e;
    let node = match node {
        ExprNode::Lod { name } => {
            return aggregate_node(
                AggregateFunction::Min,
                typed(value_type, nullable, ExprNode::Lod { name }),
            );
        }
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op,
            operand: Box::new(per_mark(*operand)),
        },
        ExprNode::Binary { op, left, right } => ExprNode::Binary {
            op,
            left: Box::new(per_mark(*left)),
            right: Box::new(per_mark(*right)),
        },
        ExprNode::If {
            branches,
            otherwise,
        } => ExprNode::If {
            branches: branches
                .into_iter()
                .map(|b| Branch {
                    when: per_mark(b.when),
                    then: per_mark(b.then),
                })
                .collect(),
            otherwise: otherwise.map(|o| Box::new(per_mark(*o))),
        },
        ExprNode::Call { function, args } => ExprNode::Call {
            function,
            args: args.into_iter().map(per_mark).collect(),
        },
        other => other,
    };
    typed(value_type, nullable, node)
}

/// The calculation and expression of a field that is exactly a level-of-detail expression.
pub(crate) fn exact_lod(field: &Field) -> Option<(&Calc, &Expr)> {
    let calc = field.calc.as_ref()?;
    if calc.status != CalcStatus::Resolved {
        return None;
    }
    let expr = strip_parens(calc.expr.as_ref()?);
    matches!(expr, Expr::Lod(_)).then_some((calc, expr))
}

pub(super) fn strip_parens(e: &Expr) -> &Expr {
    match e {
        Expr::Paren(p) => strip_parens(&p.inner),
        other => other,
    }
}

pub(crate) const fn lod_kind_name(kind: LodKind) -> &'static str {
    match kind {
        LodKind::Fixed => "fixed",
        LodKind::Include => "include",
        LodKind::Exclude => "exclude",
        LodKind::Table => "table",
    }
}

/// `expr` with every window computed over the rows where `rows` holds, and null on the other
/// rows (rule L7 of `docs/spikes/data-model.md`): each window's partition gains `rows`, and the
/// value is kept where `rows` is true. A condition that is the literal `TRUE` changes nothing.
pub(crate) fn within(expr: TypedExpr, rows: &TypedExpr) -> TypedExpr {
    if matches!(
        rows.node,
        ExprNode::Literal {
            value: rfm_ir::plan::Literal::Boolean { value: true }
        }
    ) || !crate::sql::has_window(&expr)
    {
        return expr;
    }
    let value_type = expr.value_type;
    typed(
        value_type,
        true,
        ExprNode::If {
            branches: vec![Branch {
                when: rows.clone(),
                then: partitioned(expr, rows),
            }],
            otherwise: None,
        },
    )
}

/// `e` with `rows` added to the partition of every window in it, nested ones included.
fn partitioned(e: TypedExpr, rows: &TypedExpr) -> TypedExpr {
    let TypedExpr {
        value_type,
        nullable,
        node,
    } = e;
    let node = match node {
        ExprNode::Window {
            function,
            arg,
            mut partition_by,
            percentile,
        } => {
            partition_by.push(rows.clone());
            ExprNode::Window {
                function,
                arg: Box::new(partitioned(*arg, rows)),
                partition_by,
                percentile,
            }
        }
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op,
            operand: Box::new(partitioned(*operand, rows)),
        },
        ExprNode::Binary { op, left, right } => ExprNode::Binary {
            op,
            left: Box::new(partitioned(*left, rows)),
            right: Box::new(partitioned(*right, rows)),
        },
        ExprNode::If {
            branches,
            otherwise,
        } => ExprNode::If {
            branches: branches
                .into_iter()
                .map(|b| Branch {
                    when: partitioned(b.when, rows),
                    then: partitioned(b.then, rows),
                })
                .collect(),
            otherwise: otherwise.map(|o| Box::new(partitioned(*o, rows))),
        },
        ExprNode::Call { function, args } => ExprNode::Call {
            function,
            args: args.into_iter().map(|a| partitioned(a, rows)).collect(),
        },
        other => other,
    };
    TypedExpr {
        value_type,
        nullable,
        node,
    }
}

fn partitioned_once(e: TypedExpr, dimension: &TypedExpr) -> TypedExpr {
    let TypedExpr {
        value_type,
        nullable,
        node,
    } = e;
    let node = match node {
        ExprNode::Window {
            function,
            arg,
            mut partition_by,
            percentile,
        } => {
            if !partition_by.contains(dimension) {
                partition_by.push(dimension.clone());
            }
            ExprNode::Window {
                function,
                arg: Box::new(partitioned_once(*arg, dimension)),
                partition_by,
                percentile,
            }
        }
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op,
            operand: Box::new(partitioned_once(*operand, dimension)),
        },
        ExprNode::Binary { op, left, right } => ExprNode::Binary {
            op,
            left: Box::new(partitioned_once(*left, dimension)),
            right: Box::new(partitioned_once(*right, dimension)),
        },
        ExprNode::If {
            branches,
            otherwise,
        } => ExprNode::If {
            branches: branches
                .into_iter()
                .map(|b| Branch {
                    when: partitioned_once(b.when, dimension),
                    then: partitioned_once(b.then, dimension),
                })
                .collect(),
            otherwise: otherwise.map(|o| Box::new(partitioned_once(*o, dimension))),
        },
        ExprNode::Call { function, args } => ExprNode::Call {
            function,
            args: args
                .into_iter()
                .map(|a| partitioned_once(a, dimension))
                .collect(),
        },
        other => other,
    };
    TypedExpr {
        value_type,
        nullable,
        node,
    }
}

fn unwindowed(e: TypedExpr) -> TypedExpr {
    let TypedExpr {
        value_type,
        nullable,
        node,
    } = e;
    let node = match node {
        ExprNode::Window { arg, .. } => return unwindowed(*arg),
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op,
            operand: Box::new(unwindowed(*operand)),
        },
        ExprNode::Binary { op, left, right } => ExprNode::Binary {
            op,
            left: Box::new(unwindowed(*left)),
            right: Box::new(unwindowed(*right)),
        },
        ExprNode::If {
            branches,
            otherwise,
        } => ExprNode::If {
            branches: branches
                .into_iter()
                .map(|b| Branch {
                    when: unwindowed(b.when),
                    then: unwindowed(b.then),
                })
                .collect(),
            otherwise: otherwise.map(|o| Box::new(unwindowed(*o))),
        },
        ExprNode::Call { function, args } => ExprNode::Call {
            function,
            args: args.into_iter().map(unwindowed).collect(),
        },
        other => other,
    };
    TypedExpr {
        value_type,
        nullable,
        node,
    }
}

/// Replaces every aggregate in `body` by the same aggregate as a window over `partition`.
pub(crate) fn to_window(body: TypedExpr, partition: &[TypedExpr]) -> TypedExpr {
    let TypedExpr {
        value_type,
        nullable,
        node,
    } = body;
    let node = match node {
        ExprNode::Aggregate {
            function,
            arg,
            percentile,
        } => ExprNode::Window {
            function,
            arg,
            partition_by: partition.to_vec(),
            percentile,
        },
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op,
            operand: Box::new(to_window(*operand, partition)),
        },
        ExprNode::Binary { op, left, right } => ExprNode::Binary {
            op,
            left: Box::new(to_window(*left, partition)),
            right: Box::new(to_window(*right, partition)),
        },
        ExprNode::If {
            branches,
            otherwise,
        } => ExprNode::If {
            branches: branches
                .into_iter()
                .map(|b| Branch {
                    when: to_window(b.when, partition),
                    then: to_window(b.then, partition),
                })
                .collect(),
            otherwise: otherwise.map(|o| Box::new(to_window(*o, partition))),
        },
        ExprNode::Call { function, args } => ExprNode::Call {
            function,
            args: args.into_iter().map(|a| to_window(a, partition)).collect(),
        },
        other => other,
    };
    TypedExpr {
        value_type,
        nullable,
        node,
    }
}
