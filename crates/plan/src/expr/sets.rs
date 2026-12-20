//! Sets. A set saved as a list of members of one field ([`SetDefinition`]) is, row by row,
//! whether the row's value of that field is a member: true (In) or false (Out), never null. In
//! one state of the dashboard the data alone determines it, so it is a row-level expression,
//! which the planner places in a derived column.
//!
//! - `include` keeps the listed members, `exclude` every member but the listed ones, `all` every
//!   member, `none` none. `%null%` is the null member: a row whose value is null is In exactly
//!   when the set selects the null member (listed for `include`, not listed for `exclude`).
//! - `[field] IN [set]` is the set's membership when the value is the set's field itself. Another
//!   value blocks (`inSet`): Tableau tests it against the set's members, and a value that is
//!   not a member of the field is not covered by the saved list.
//! - A set used as a field of the view (its In/Out members on a shelf or a filter) blocks
//!   (`set`), and so do sets of any other definition (a condition, a top N, several fields) and
//!   the sets "Keep only" and "Exclude" create.
//!
//! A set action changes the set's members; the planner plans the saved state, and the worksheet
//! records which sets it read ([`Lowering::sets`]) for the provenance of its plan.

use rfm_ir::calc::Expr;
use rfm_ir::plan::{
    Branch, ExprNode, Literal, ScalarFunction, ScalarType, TypedExpr, UnaryOperator,
};
use rfm_ir::semantic::{Field, FieldKind, MemberMode, SetDefinition};

use super::types::typed;
use super::{Lowered, Lowering, Mode, Scope};
use crate::blockers as b;
use crate::planner::member_literal;

impl<'a> Lowering<'a> {
    /// A set used as a value.
    pub(super) fn set_value(&mut self, field: &'a Field, mode: Mode) -> Option<Lowered> {
        let node = Some(&field.id);
        if field.kind != FieldKind::Set {
            return self.block(
                b::SET.raise(),
                node,
                format!(
                    "{} is a set of marks kept or excluded in the view",
                    field.name
                ),
            );
        }
        let Some(set) = field.set.as_ref() else {
            return self.block(
                b::SET.raise(),
                node,
                format!(
                    "{} is a set whose definition is not a list of members of one field",
                    field.name
                ),
            );
        };
        let Mode::Row { under_aggregate } = mode else {
            return self.block(
                b::ROW_VALUE_IN_AGGREGATE.raise(),
                node,
                format!(
                    "{} is used unaggregated in an aggregate expression",
                    field.name
                ),
            );
        };
        if self.depth == 0 {
            return self.block(
                b::SET.raise(),
                node,
                format!(
                    "{} is used as a field of the view (In/Out), which is not planned yet",
                    field.name
                ),
            );
        }
        let value = self.set_level(field, set, under_aggregate)?;
        self.membership(field, set, value).map(Lowered::typed)
    }

    /// `value IN target` where the target is not a list.
    pub(super) fn in_set(
        &mut self,
        value: &Expr,
        target: &Expr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let set_field = match target {
            Expr::Field(f) => self.reference(f.span, scope)?,
            Expr::Qualified(q) => self.reference(q.span, scope)?,
            _ => {
                return self.block(
                    b::IN_SET.raise(),
                    node,
                    "IN against an expression that is not a set",
                );
            }
        };
        let Some(set) = set_field
            .set
            .as_ref()
            .filter(|_| set_field.kind == FieldKind::Set)
        else {
            return self.block(
                b::IN_SET.raise(),
                node,
                format!(
                    "IN against {}, which is not a set of a list of members of one field",
                    set_field.name
                ),
            );
        };
        let Mode::Row { under_aggregate } = mode else {
            return self.block(
                b::IN_SET.raise(),
                node,
                "IN against a set in an aggregate expression",
            );
        };
        let value = self.expr(value, scope, mode)?;
        let value = self.settle(value, node)?;
        let level = self.set_level(set_field, set, under_aggregate)?;
        if value != level {
            return self.block(
                b::IN_SET.raise(),
                node,
                format!(
                    "IN against {} with a value other than the set's field",
                    set_field.name
                ),
            );
        }
        self.membership(set_field, set, level).map(Lowered::typed)
    }

    /// The row-level value of the set's field.
    fn set_level(
        &mut self,
        set_field: &Field,
        set: &SetDefinition,
        under_aggregate: bool,
    ) -> Option<TypedExpr> {
        let model = self.model;
        let Some(level) = model.field(&set.level) else {
            self.block(
                b::SET.raise(),
                Some(&set_field.id),
                format!("the field of {} does not resolve", set_field.name),
            );
            return None;
        };
        let value = self.field(level, Mode::Row { under_aggregate })?;
        self.settle(value, Some(&set_field.id))
    }

    /// Whether `value` (the set's field) is a member of the set: never null.
    fn membership(
        &mut self,
        set_field: &Field,
        set: &SetDefinition,
        value: TypedExpr,
    ) -> Option<TypedExpr> {
        self.sets.insert(set_field.id.clone());
        let t = value.value_type;
        let mut null_member = false;
        let mut members = Vec::new();
        for raw in &set.members {
            if raw == "%null%" {
                null_member = true;
                continue;
            }
            let Some(member) = member_literal(raw, t) else {
                self.block(
                    b::SET.raise(),
                    Some(&set_field.id),
                    format!(
                        "the member {raw} of {} cannot be read as {t:?}",
                        set_field.name
                    ),
                );
                return None;
            };
            members.push(member);
        }
        members.sort();
        members.dedup();
        let boolean = |v: bool| {
            typed(
                ScalarType::Boolean,
                false,
                ExprNode::Literal {
                    value: Literal::Boolean { value: v },
                },
            )
        };
        let not = |e: TypedExpr| {
            typed(
                ScalarType::Boolean,
                e.nullable,
                ExprNode::Unary {
                    op: UnaryOperator::Not,
                    operand: Box::new(e),
                },
            )
        };
        let include = match set.mode {
            MemberMode::All => return Some(self.invert(boolean(true))),
            MemberMode::None => return Some(self.invert(boolean(false))),
            MemberMode::Include => true,
            MemberMode::Exclude => false,
        };
        let non_null = if members.is_empty() {
            boolean(!include)
        } else {
            let mut args = vec![value.clone()];
            args.extend(
                members
                    .into_iter()
                    .map(|m| typed(t, false, ExprNode::Literal { value: m })),
            );
            let listed = typed(
                ScalarType::Boolean,
                false,
                ExprNode::Call {
                    function: ScalarFunction::InMembers,
                    args,
                },
            );
            if include { listed } else { not(listed) }
        };
        let out = if value.nullable {
            typed(
                ScalarType::Boolean,
                false,
                ExprNode::If {
                    branches: vec![Branch {
                        when: typed(
                            ScalarType::Boolean,
                            false,
                            ExprNode::Call {
                                function: ScalarFunction::IsNull,
                                args: vec![value],
                            },
                        ),
                        then: boolean(include == null_member),
                    }],
                    otherwise: Some(Box::new(non_null)),
                },
            )
        } else {
            non_null
        };
        Some(self.invert(out))
    }

    /// The membership as planned: inverted under the deliberate violation.
    fn invert(&self, membership: TypedExpr) -> TypedExpr {
        if !self.invert_sets {
            return membership;
        }
        typed(
            ScalarType::Boolean,
            false,
            ExprNode::Unary {
                op: UnaryOperator::Not,
                operand: Box::new(membership),
            },
        )
    }
}
