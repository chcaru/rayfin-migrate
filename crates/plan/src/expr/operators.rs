//! Operators and conditionals: unary and binary operators, `IN` lists, `IF`, `CASE`, and the
//! typing rules each follows (three-valued logic, numeric widening, date arithmetic).

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::calc::{BinaryOp, Expr, InTarget, UnaryOp};
use rfm_ir::plan::{
    BinaryOperator, Branch, ExprNode, Literal, ScalarFunction, ScalarType, TypedExpr, UnaryOperator,
};

use super::calls::{integer_literal, rounded_digits};
use super::params::Test;
use super::types::{coerce, retype, type_name, typed};
use super::{Lowered, Lowering, Mode, Scope};
use crate::blockers as b;
use crate::codes;
impl<'a> Lowering<'a> {
    pub(super) fn in_expr(
        &mut self,
        i: &rfm_ir::calc::InExpr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let list = match &i.target {
            InTarget::List(list) => list,
            InTarget::Expr(target) => return self.in_set(&i.value, target, scope, mode),
        };
        let mark = self.params.mark();
        let value = self.expr(&i.value, scope, mode)?;
        let read = self.read_since(mark);
        self.in_list(value, &read, &list.items, scope, mode, node)
    }

    pub(super) fn if_expr(
        &mut self,
        i: &rfm_ir::calc::IfExpr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let arms: Vec<(Test<'_>, &Expr)> = i
            .branches
            .iter()
            .map(|b| (Test::Condition(&b.condition), &b.then))
            .collect();
        self.conditional_in_state(&arms, i.otherwise.as_deref(), scope, mode)
    }

    pub(super) fn case_expr(
        &mut self,
        c: &rfm_ir::calc::CaseExpr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let mark = self.params.mark();
        let subject = self.expr(&c.subject, scope, mode)?;
        let read = self.read_since(mark);
        let arms: Vec<(Test<'_>, &Expr)> = c
            .arms
            .iter()
            .map(|arm| {
                (
                    Test::Case {
                        subject: &subject,
                        test: &arm.test,
                        read: &read,
                    },
                    &arm.result,
                )
            })
            .collect();
        self.conditional_in_state(&arms, c.otherwise.as_deref(), scope, mode)
    }

    /// `value IN (items…)` as `value = item OR …`; `read` holds the parameters read to lower
    /// `value`, so that a test a parameter decides is folded (P2).
    pub(super) fn in_list(
        &mut self,
        value: Lowered,
        read: &BTreeSet<NodeId>,
        items: &[Expr],
        scope: Scope<'a>,
        mode: Mode,
        node: Option<&NodeId>,
    ) -> Option<Lowered> {
        let mut all = read.clone();
        let mut out: Option<Lowered> = None;
        for item in items {
            let mark = self.params.mark();
            let item = self.expr(item, scope, mode)?;
            let mut read = read.clone();
            read.extend(self.read_since(mark));
            all.extend(read.iter().cloned());
            let test = self.binary_in_state(BinaryOp::Eq, value.clone(), item, &read, node)?;
            out = Some(match out {
                None => test,
                Some(prev) => self.binary_in_state(BinaryOp::Or, prev, test, &all, node)?,
            });
        }
        if out.is_none() {
            return self.block(b::OPERATOR.member("IN ()"), node, "empty IN list");
        }
        out
    }
    pub(super) fn unary(
        &mut self,
        op: UnaryOp,
        operand: Lowered,
        node: Option<&NodeId>,
    ) -> Option<Lowered> {
        let (want, plan_op) = match op {
            UnaryOp::Neg => (None, UnaryOperator::Neg),
            UnaryOp::Not => (Some(ScalarType::Boolean), UnaryOperator::Not),
        };
        let operand = if operand.untyped_null {
            retype(operand, want.unwrap_or(ScalarType::Real))
        } else {
            operand.expr
        };
        let ok = match want {
            Some(t) => operand.value_type == t,
            None => operand.value_type.is_numeric(),
        };
        if !ok {
            return self.block(
                b::OPERATOR.member(op.symbol()).code(codes::TYPE_MISMATCH),
                node,
                format!("{} applied to {:?}", op.symbol(), operand.value_type),
            );
        }
        Some(Lowered::typed(typed(
            operand.value_type,
            operand.nullable,
            ExprNode::Unary {
                op: plan_op,
                operand: Box::new(operand),
            },
        )))
    }

    pub(super) fn binary(
        &mut self,
        op: BinaryOp,
        left: Lowered,
        right: Lowered,
        node: Option<&NodeId>,
    ) -> Option<Lowered> {
        let (left, right) = match (left.untyped_null, right.untyped_null) {
            (true, true) => {
                return self.block(b::UNTYPED_NULL.raise(), node, "both operands are NULL");
            }
            (true, false) => (retype(left, right.expr.value_type), right.expr),
            (false, true) => {
                let t = left.expr.value_type;
                (left.expr, retype(right, t))
            }
            (false, false) => (left.expr, right.expr),
        };
        let (lt, rt) = (left.value_type, right.value_type);
        let nullable = left.nullable || right.nullable;
        let mk = |value_type: ScalarType, nullable: bool, op: BinaryOperator, l, r| {
            Some(Lowered::typed(typed(
                value_type,
                nullable,
                ExprNode::Binary {
                    op,
                    left: Box::new(l),
                    right: Box::new(r),
                },
            )))
        };
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                let plan_op = match op {
                    BinaryOp::Add => BinaryOperator::Add,
                    BinaryOp::Sub => BinaryOperator::Sub,
                    _ => BinaryOperator::Mul,
                };
                if lt.is_numeric() && rt.is_numeric() {
                    let t = if lt == ScalarType::Integer && rt == ScalarType::Integer {
                        ScalarType::Integer
                    } else {
                        ScalarType::Real
                    };
                    return mk(t, nullable, plan_op, left, right);
                }
                if op == BinaryOp::Add && lt == ScalarType::String && rt == ScalarType::String {
                    return Some(Lowered::typed(typed(
                        ScalarType::String,
                        nullable,
                        ExprNode::Call {
                            function: ScalarFunction::Concat,
                            args: vec![left, right],
                        },
                    )));
                }
                // A number of days added to or taken from a date (Tableau's documentation of
                // `+` and `-`): `DATEADD('day', ±n, d)`, the date's type kept.
                let days = match (op, lt, rt) {
                    (BinaryOp::Add | BinaryOp::Sub, d, ScalarType::Integer) if d.is_temporal() => {
                        Some((right.clone(), left.clone()))
                    }
                    (BinaryOp::Add, ScalarType::Integer, d) if d.is_temporal() => {
                        Some((left.clone(), right.clone()))
                    }
                    _ => None,
                };
                if let Some((n, d)) = days {
                    let n = match (op, &n.node) {
                        (BinaryOp::Add, _) => n,
                        (
                            _,
                            ExprNode::Literal {
                                value: Literal::Integer { value },
                            },
                        ) if value.checked_neg().is_some() => typed(
                            ScalarType::Integer,
                            false,
                            ExprNode::Literal {
                                value: Literal::Integer { value: -value },
                            },
                        ),
                        _ => typed(
                            ScalarType::Integer,
                            n.nullable,
                            ExprNode::Unary {
                                op: UnaryOperator::Neg,
                                operand: Box::new(n),
                            },
                        ),
                    };
                    return Some(Lowered::typed(typed(
                        d.value_type,
                        nullable,
                        ExprNode::Call {
                            function: ScalarFunction::DateAdd {
                                part: rfm_ir::semantic::DatePart::Day,
                            },
                            args: vec![n, d],
                        },
                    )));
                }
                if op == BinaryOp::Sub && lt == ScalarType::Date && rt == ScalarType::Date {
                    return Some(Lowered::typed(typed(
                        ScalarType::Real,
                        nullable,
                        ExprNode::Call {
                            function: ScalarFunction::DaysBetween,
                            args: vec![left, right],
                        },
                    )));
                }
                self.block(
                    b::OPERATOR.member(format_args!(
                        "{} ({}, {})",
                        op.symbol(),
                        type_name(lt),
                        type_name(rt)
                    )),
                    node,
                    format!(
                        "{} on {lt:?} and {rt:?} has no verified mapping",
                        op.symbol()
                    ),
                )
            }
            BinaryOp::Div => {
                if lt.is_numeric() && rt.is_numeric() {
                    return mk(ScalarType::Real, true, BinaryOperator::Div, left, right);
                }
                self.block(
                    b::OPERATOR.member("/").code(codes::TYPE_MISMATCH),
                    node,
                    format!("/ on {lt:?} and {rt:?}"),
                )
            }
            // Remainders of integers, and of a real that is whole by construction: Tableau's %
            // of other reals is not stated.
            BinaryOp::Mod | BinaryOp::Pow => {
                let (left, lt) = if op == BinaryOp::Mod
                    && lt == ScalarType::Real
                    && rt == ScalarType::Integer
                    && whole_real(&left)
                {
                    (whole_integer(left), ScalarType::Integer)
                } else {
                    (left, lt)
                };
                let (ok, t, function) = if op == BinaryOp::Mod {
                    let ints = lt == ScalarType::Integer && rt == ScalarType::Integer;
                    (ints, ScalarType::Integer, ScalarFunction::Mod)
                } else {
                    let numbers = lt.is_numeric() && rt.is_numeric();
                    (numbers, ScalarType::Real, ScalarFunction::Power)
                };
                if ok {
                    return Some(Lowered::typed(typed(
                        t,
                        true,
                        ExprNode::Call {
                            function,
                            args: vec![left, right],
                        },
                    )));
                }
                self.block(
                    b::OPERATOR.member(op.symbol()).code(codes::TYPE_MISMATCH),
                    node,
                    format!("{} on {lt:?} and {rt:?}", op.symbol()),
                )
            }
            BinaryOp::And | BinaryOp::Or => {
                if lt != ScalarType::Boolean || rt != ScalarType::Boolean {
                    return self.block(
                        b::OPERATOR.member(op.symbol()).code(codes::TYPE_MISMATCH),
                        node,
                        format!("{} on {lt:?} and {rt:?}", op.symbol()),
                    );
                }
                let plan_op = if op == BinaryOp::And {
                    BinaryOperator::And
                } else {
                    BinaryOperator::Or
                };
                mk(ScalarType::Boolean, nullable, plan_op, left, right)
            }
            BinaryOp::Eq
            | BinaryOp::EqEq
            | BinaryOp::Ne
            | BinaryOp::LtGt
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge => {
                let plan_op = match op {
                    BinaryOp::Ne | BinaryOp::LtGt => BinaryOperator::Ne,
                    BinaryOp::Lt => BinaryOperator::Lt,
                    BinaryOp::Le => BinaryOperator::Le,
                    BinaryOp::Gt => BinaryOperator::Gt,
                    BinaryOp::Ge => BinaryOperator::Ge,
                    _ => BinaryOperator::Eq,
                };
                // The plan compares text exactly (case-sensitive). How Tableau compares text
                // with `=` under a collation that ignores case was not observed; under a declared
                // English `_S2` without a case level, on an extract, its group membership was
                // observed to ignore case (#28).
                // Text order follows the column's collation.
                if lt == ScalarType::String
                    && rt == ScalarType::String
                    && !matches!(plan_op, BinaryOperator::Eq | BinaryOperator::Ne)
                {
                    return self.block(
                        b::OPERATOR.member("compare (string)"),
                        node,
                        "text comparison follows the column's collation and has no verified \
                         mapping",
                    );
                }
                // A date compared with a date-time is the date-time at its midnight (`DATETIME`).
                let midnight = |e: TypedExpr| {
                    typed(
                        ScalarType::DateTime,
                        e.nullable,
                        ExprNode::Call {
                            function: ScalarFunction::ToDateTime,
                            args: vec![e],
                        },
                    )
                };
                let (left, right) = match (lt, rt) {
                    (ScalarType::DateTime, ScalarType::Date) => (left, midnight(right)),
                    (ScalarType::Date, ScalarType::DateTime) => (midnight(left), right),
                    _ => (left, right),
                };
                let (lt, rt) = (left.value_type, right.value_type);
                let comparable = (lt.is_numeric() && rt.is_numeric()) || lt == rt;
                if !comparable {
                    return self.block(
                        b::OPERATOR
                            .member(format_args!(
                                "compare ({}, {})",
                                type_name(lt),
                                type_name(rt)
                            ))
                            .code(codes::TYPE_MISMATCH),
                        node,
                        format!("comparison of {lt:?} with {rt:?}"),
                    );
                }
                mk(ScalarType::Boolean, nullable, plan_op, left, right)
            }
        }
    }

    pub(super) fn conditional(
        &mut self,
        branches: Vec<(Lowered, Lowered)>,
        otherwise: Option<Lowered>,
        node: Option<&NodeId>,
    ) -> Option<Lowered> {
        let mut result_type: Option<ScalarType> = None;
        let mut results: Vec<&Lowered> = branches.iter().map(|(_, t)| t).collect();
        if let Some(o) = &otherwise {
            results.push(o);
        }
        for r in results.iter().filter(|r| !r.untyped_null) {
            let t = r.expr.value_type;
            result_type = match result_type {
                None => Some(t),
                Some(prev) if prev == t => Some(t),
                Some(prev) if prev.is_numeric() && t.is_numeric() => Some(ScalarType::Real),
                Some(prev) => {
                    return self.block(
                        b::IF_BRANCH_TYPES.raise(),
                        node,
                        format!("IF branches return {prev:?} and {t:?}"),
                    );
                }
            };
        }
        let Some(result_type) = result_type else {
            return Some(Lowered {
                expr: typed(
                    ScalarType::Real,
                    true,
                    ExprNode::Literal {
                        value: Literal::Null,
                    },
                ),
                untyped_null: true,
            });
        };
        let mut nullable = otherwise.is_none();
        let mut plan_branches = Vec::new();
        for (when, then) in branches {
            let when = if when.untyped_null {
                retype(when, ScalarType::Boolean)
            } else {
                when.expr
            };
            if when.value_type != ScalarType::Boolean {
                return self.block(
                    b::IF_CONDITION.raise(),
                    node,
                    "an IF condition is not boolean",
                );
            }
            let then = coerce(then, result_type);
            nullable |= then.nullable;
            plan_branches.push(Branch { when, then });
        }
        let otherwise = otherwise.map(|o| {
            let o = coerce(o, result_type);
            nullable |= o.nullable;
            Box::new(o)
        });
        Some(Lowered::typed(typed(
            result_type,
            nullable,
            ExprNode::If {
                branches: plan_branches,
                otherwise,
            },
        )))
    }
}

/// Whether a real is a whole number by construction, and exactly so in binary floating point:
/// `ROUND(x)` and `ROUND(x, d)` for `d` of 0 or less, and `ROUND(x, 1) * 10` in either order
/// (a tenth rounded to the nearest double and multiplied by 10 rounds back to the whole number,
/// below 2^52). Tableau's % of such a value is the remainder of that whole number.
fn whole_real(e: &TypedExpr) -> bool {
    if rounded_digits(e).is_some_and(|d| d <= 0) {
        return true;
    }
    match &e.node {
        ExprNode::Binary {
            op: BinaryOperator::Mul,
            left,
            right,
        } => [(left, right), (right, left)].iter().any(|(r, k)| {
            rounded_digits(r) == Some(1)
                && k.value_type == ScalarType::Integer
                && integer_literal(k) == Some(10)
        }),
        _ => false,
    }
}

/// A whole real as an integer. The product form is rounded to the nearest whole number first,
/// so that neither engine's last bit of rounding error can truncate it to the one below.
fn whole_integer(e: TypedExpr) -> TypedExpr {
    let nullable = e.nullable;
    let rounded = if rounded_digits(&e).is_some_and(|d| d <= 0) {
        e
    } else {
        typed(
            ScalarType::Real,
            nullable,
            ExprNode::Call {
                function: ScalarFunction::Round,
                args: vec![e],
            },
        )
    };
    typed(
        ScalarType::Integer,
        nullable,
        ExprNode::Call {
            function: ScalarFunction::ToInteger,
            args: vec![rounded],
        },
    )
}
