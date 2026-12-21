use std::collections::BTreeSet;

use rfm_ir::plan::{
    BinaryOperator, Branch, ColumnDefinition, ColumnRef, ExprNode, FilterOrigin, FilterPredicate,
    Literal, LodRealization, QueryFilter, QueryPlan, ScalarFunction, ScalarType, TypedExpr,
    UnaryOperator,
};
use rfm_ir::semantic::{AggregateFunction, FieldKind, SemanticModel, Stage};
use rfm_ir::{NodeId, NodeKind};

use crate::expr::{aggregate_node, query_time_sum_zero, typed};
use crate::planner::design::Design;
use crate::planner::param_aggregates::{split_sum_default, sum_default};
use crate::planner::relationships::Refusal;

/// Inspect the entire Tableau argument, including a test before DAX splits it into a filter.
pub(in crate::planner) fn join_has_native_measure(
    model: &SemanticModel,
    design: &Design,
    query: &QueryPlan,
    join_columns: &BTreeSet<String>,
) -> Result<bool, Refusal> {
    let mut native = false;
    let mut count = false;
    let mut defaulted_sum = false;
    let mut unsupported = None;
    let mut parts: Vec<_> = query.measures.iter().map(|m| &m.expr).collect();
    for measure in &query.measures {
        native |= model
            .instance(&measure.instance)
            .and_then(|i| model.field(i.field.as_ref()?))
            .is_some_and(|field| field.kind == FieldKind::TableCount);
    }
    for lod in &query.lods {
        let joins = match &lod.realization {
            LodRealization::Column { column } => is_join(column, &design.table, join_columns),
            LodRealization::Query { body, .. } if model.instance(&lod.calc).is_some() => {
                parts.push(body);
                false
            }
            LodRealization::Query { body, .. } => reads_join(body, &design.table, join_columns),
        };
        if joins {
            return Err(Refusal::member(
                "joinInsideLod",
                format!(
                    "the level-of-detail expression `{}` reads a join calculation",
                    lod.name
                ),
            ));
        }
    }
    for part in parts {
        crate::functions::visit(part, &mut |value| {
            if let ExprNode::Aggregate { function, arg, .. } = &value.node {
                if reads_join(arg, &design.table, join_columns) {
                    use AggregateFunction as A;
                    match function {
                        A::Sum => defaulted_sum |= query_time_sum_zero(arg).is_some(),
                        A::Avg | A::Min | A::Max | A::Attribute => {}
                        A::Count | A::CountD => count = true,
                        other => unsupported = Some(*other),
                    }
                } else {
                    native |= reads_table(arg, design, query);
                }
            }
        });
    }
    if let Some(function) = unsupported {
        return Err(Refusal::member(
            "joinGrainAggregate",
            format!(
                "{} of a join calculation is not planned",
                super::aggregate_name(function)
            ),
        ));
    }
    if native && count {
        return Err(Refusal::member(
            "joinGrainAggregate",
            "a COUNT or COUNTD of a join calculation shares a worksheet with a native measure",
        ));
    }
    if native && defaulted_sum {
        return Err(Refusal::member(
            "joinGrainAggregate",
            "a SUM of a join calculation with a zero otherwise shares a worksheet with a native measure",
        ));
    }
    Ok(native)
}

fn reads_table(expr: &TypedExpr, design: &Design, query: &QueryPlan) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| match &e.node {
        ExprNode::Column { column } => {
            found |= column.table != design.table
                || design.columns.iter().any(|c| {
                    c.name == column.column
                        && match &c.definition {
                            ColumnDefinition::Derived { expr } => !crate::expr::reads_no_row(expr),
                            _ => true,
                        }
                });
        }
        ExprNode::Lod { name } => {
            found |= query.lods.iter().any(|lod| &lod.name == name);
        }
        _ => {}
    });
    found
}

fn is_join(column: &ColumnRef, table: &str, columns: &BTreeSet<String>) -> bool {
    column.table == table && columns.contains(&column.column)
}

pub(in crate::planner) fn reads_join(
    expr: &TypedExpr,
    table: &str,
    columns: &BTreeSet<String>,
) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        if let ExprNode::Column { column } = &e.node {
            found |= is_join(column, table, columns);
        }
    });
    found
}

pub(in crate::planner) struct JoinAggregateInput<'a> {
    pub(in crate::planner) model: &'a SemanticModel,
    pub(in crate::planner) columns: &'a BTreeSet<String>,
    pub(in crate::planner) weight: TypedExpr,
    pub(in crate::planner) joined: TypedExpr,
    pub(in crate::planner) only_joined: bool,
    pub(in crate::planner) ignore_weight: bool,
    pub(in crate::planner) worksheet: &'a NodeId,
}

pub(in crate::planner) fn lower_join_measures(
    design: &mut Design,
    query: &mut QueryPlan,
    join: JoinAggregateInput<'_>,
) -> Result<(), Refusal> {
    let mut lower = Weighted {
        weight: design.late_column(&join.weight, "Join weight"),
        joined: design.late_column(&join.joined, "Joined rows"),
        staged_weight: join.weight,
        staged_joined: join.joined,
        ignore_weight: join.ignore_weight,
        design,
    };
    for measure in &mut query.measures {
        lower.rewrite(&mut measure.expr, join.columns)?;
    }
    for lod in &mut query.lods {
        if let LodRealization::Query { body, .. } = &mut lod.realization
            && join.model.instance(&lod.calc).is_some()
        {
            lower.rewrite(body, join.columns)?;
        }
    }
    if join.only_joined {
        query.filters.push(QueryFilter {
            filter: join.worksheet.child(NodeKind::new("jfilter"), "joined"),
            stage: Stage::DimensionFilter,
            column: lower.joined,
            predicate: FilterPredicate::In {
                values: vec![Literal::Boolean { value: true }],
                ranges: Vec::new(),
            },
            interactive: false,
            origin: FilterOrigin::Workbook,
            parameter: None,
            computed: None,
            input: None,
            order: None,
        });
        query.filters.sort_by(|a, b| a.filter.cmp(&b.filter));
    }
    Ok(())
}

struct Weighted<'a> {
    design: &'a mut Design,
    weight: ColumnRef,
    joined: ColumnRef,
    staged_weight: TypedExpr,
    staged_joined: TypedExpr,
    ignore_weight: bool,
}

impl Weighted<'_> {
    fn rewrite(&mut self, expr: &mut TypedExpr, columns: &BTreeSet<String>) -> Result<(), Refusal> {
        match &mut expr.node {
            ExprNode::Aggregate { function, arg, .. } => {
                if reads_join(arg, &self.design.table, columns) {
                    *expr = if *function == AggregateFunction::Sum
                        && let Some((arg, zero)) = split_sum_default(arg)
                    {
                        let sum = self.aggregate(*function, &arg)?;
                        self.present(sum_default(sum, zero))
                    } else {
                        self.aggregate(*function, arg)?
                    };
                }
            }
            ExprNode::Unary { operand, .. } => self.rewrite(operand, columns)?,
            ExprNode::Binary { left, right, .. } => {
                self.rewrite(left, columns)?;
                self.rewrite(right, columns)?;
            }
            ExprNode::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    self.rewrite(&mut branch.when, columns)?;
                    self.rewrite(&mut branch.then, columns)?;
                }
                if let Some(otherwise) = otherwise {
                    self.rewrite(otherwise, columns)?;
                }
            }
            ExprNode::Call { args, .. } => {
                for arg in args {
                    self.rewrite(arg, columns)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn aggregate(&mut self, f: AggregateFunction, arg: &TypedExpr) -> Result<TypedExpr, Refusal> {
        use AggregateFunction as A;
        let joined = typed(
            ScalarType::Boolean,
            false,
            ExprNode::Column {
                column: self.joined.clone(),
            },
        );
        let (payload, condition) = if let ExprNode::If {
            branches,
            otherwise: None,
        } = &arg.node
            && let [branch] = branches.as_slice()
        {
            (&branch.then, Some(branch.when.clone()))
        } else {
            (arg, None)
        };
        let over = |f, value: TypedExpr, condition: Option<TypedExpr>| {
            aggregate_node(
                f,
                condition.map_or_else(|| value.clone(), |c| guard(c, value.clone())),
            )
        };
        let with_joined = || {
            let when = condition.clone().map_or_else(
                || joined.clone(),
                |test| {
                    binary(
                        BinaryOperator::And,
                        test,
                        joined.clone(),
                        ScalarType::Boolean,
                    )
                },
            );
            over(f, payload.clone(), Some(when))
        };
        let result = match f {
            A::CountD => self.present(with_joined()),
            A::Min | A::Max | A::Attribute => with_joined(),
            A::Sum | A::Count | A::Avg => {
                let raw = self.staged(payload)?;
                let weight = if self.ignore_weight {
                    integer(1)
                } else {
                    self.staged_weight.clone()
                };
                let mut sum = || {
                    let product = binary(
                        BinaryOperator::Mul,
                        raw.clone(),
                        weight.clone(),
                        raw.value_type,
                    );
                    let value =
                        self.summand(guard(self.staged_joined.clone(), product), "Weighted value");
                    over(A::Sum, value, condition.clone())
                };
                if f == A::Sum {
                    return Ok(sum());
                }
                let sum = (f == A::Avg).then(&mut sum);
                let is_null = typed(
                    ScalarType::Boolean,
                    false,
                    ExprNode::Call {
                        function: ScalarFunction::IsNull,
                        args: vec![raw],
                    },
                );
                let nonnull = typed(
                    ScalarType::Boolean,
                    false,
                    ExprNode::Unary {
                        op: UnaryOperator::Not,
                        operand: Box::new(is_null),
                    },
                );
                let test = binary(
                    BinaryOperator::And,
                    self.staged_joined.clone(),
                    nonnull,
                    ScalarType::Boolean,
                );
                let n = self.summand(guard(test, weight), "Weighted non-null count");
                let n = over(A::Sum, n, condition);
                if let Some(sum) = sum {
                    binary(BinaryOperator::Div, sum, n, ScalarType::Real)
                } else {
                    self.present(typed(
                        ScalarType::Integer,
                        false,
                        ExprNode::Call {
                            function: ScalarFunction::IfNull,
                            args: vec![n, integer(0)],
                        },
                    ))
                }
            }
            _ => {
                return Err(Refusal::member(
                    "joinGrainAggregate",
                    "this aggregate of a join calculation is not planned",
                ));
            }
        };
        Ok(result)
    }

    fn present(&self, value: TypedExpr) -> TypedExpr {
        let weight = typed(
            ScalarType::Integer,
            false,
            ExprNode::Column {
                column: self.weight.clone(),
            },
        );
        let w = aggregate_node(AggregateFunction::Sum, weight);
        guard(
            binary(BinaryOperator::Gt, w, integer(0), ScalarType::Boolean),
            value,
        )
    }

    fn staged(&self, value: &TypedExpr) -> Result<TypedExpr, Refusal> {
        let ExprNode::Column { column } = &value.node else {
            return Err("a weighted aggregate's value is not a model column".into());
        };
        let definition = self
            .design
            .columns
            .iter()
            .find(|c| self.design.table == column.table && c.name == column.column)
            .map(|c| &c.definition);
        match definition {
            Some(ColumnDefinition::Copy { column }) => Ok(typed(
                value.value_type,
                value.nullable,
                ExprNode::Source {
                    column: column.clone(),
                },
            )),
            Some(ColumnDefinition::Derived { expr }) => Ok(expr.clone()),
            _ => Err("a weighted aggregate's value has no staged definition".into()),
        }
    }

    fn summand(&mut self, value: TypedExpr, label: &str) -> TypedExpr {
        let column = self.design.late_column(&value, label);
        typed(
            value.value_type,
            value.nullable,
            ExprNode::Column { column },
        )
    }
}

fn integer(value: i64) -> TypedExpr {
    typed(
        ScalarType::Integer,
        false,
        ExprNode::Literal {
            value: Literal::Integer { value },
        },
    )
}

fn guard(when: TypedExpr, then: TypedExpr) -> TypedExpr {
    typed(
        then.value_type,
        true,
        ExprNode::If {
            branches: vec![Branch { when, then }],
            otherwise: None,
        },
    )
}

fn binary(op: BinaryOperator, left: TypedExpr, right: TypedExpr, ty: ScalarType) -> TypedExpr {
    let nullable = left.nullable || right.nullable || op == BinaryOperator::Div;
    typed(
        ty,
        nullable,
        ExprNode::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        },
    )
}
