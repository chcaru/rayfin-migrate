//! Groups and numeric bins of one field. Both are row-level values the data alone determines,
//! so the planner places them in a derived column, like a row-level calculation.
//!
//! **Group** ([`GroupDefinition`], `calculation class='categorical-bin'`): a row's value is the
//! value of the first group (in document order) that lists the row's value of the grouped field;
//! otherwise the group's `default` when it has one (Tableau's "Include Other"), else the row's
//! own value. `%null%` lists the null member. Members are compared exactly in the derive step.
//! The case-variant rule (`planner/collation.rs`) applies to the derived column like to any
//! other, but it tests only whether the grouped field's values differ in case, not whether a
//! value differs from a member only in case: under a declared English `_S2` without a case
//! level, on an extract, Tableau was observed to put such a value in the member's group, and
//! this plan does not (#28).
//!
//! - A null value no group lists goes to "Other" when the group has it: Tableau lists Null as a
//!   member of the field like any other (assumed; see `docs/spikes/data-model.md`).
//! - An alias renames a group for display only: the value is the group's `value`, which is what
//!   G1 compares.
//! - Members are values of the grouped field; a group's value and its "Other" are values of the
//!   group's own type, which may differ (a string group of an integer age). Anything that cannot
//!   be read as its type blocks. Without "Other", an unlisted value keeps its own value as the
//!   group's type: an integer as text is `STR`'s decimal digits; any other conversion blocks.
//!
//! **Bin** ([`BinDefinition`], `calculation class='bin'`): the bin's value is its index,
//! `FLOOR(x / size)`, an integer (Tableau shows `index × size` as the label, or the alias); null
//! for a null `x`. The size is a positive whole number, written or a parameter's value in the
//! state planned; a peg other than 0, a size that is not a whole number, a size of zero or less
//! and a bin of anything but a number block (`bin`).

use rfm_ir::plan::{
    BinaryOperator, Branch, ExprNode, Literal, ScalarFunction, ScalarType, TypedExpr,
};
use rfm_ir::semantic::{BinDefinition, Field, FieldKind, GroupDefinition, Grouping};

use super::params::scalar_type;
use super::types::typed;
use super::{Lowered, Lowering, Mode};
use crate::blockers as b;
use crate::planner::member_literal;

impl<'a> Lowering<'a> {
    /// A group or a bin used as a value.
    pub(super) fn grouped(&mut self, field: &'a Field, mode: Mode) -> Option<Lowered> {
        let node = Some(&field.id);
        let construct = if field.kind == FieldKind::Bin {
            &b::BIN
        } else {
            &b::GROUP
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
        let (level, grouping) = match (field.kind, &field.grouping) {
            (FieldKind::Group, Some(g @ Grouping::Group(group))) => (&group.level, g),
            (FieldKind::Bin, Some(g @ Grouping::Bin(bin))) => (&bin.level, g),
            _ => {
                return self.block(
                    construct.raise(),
                    node,
                    format!(
                        "{} is a {} whose definition is not one of one field",
                        field.name, construct.name
                    ),
                );
            }
        };
        let model = self.model;
        let Some(level) = model.field(level) else {
            return self.block(
                construct.raise(),
                node,
                format!("the field {} groups does not resolve", field.name),
            );
        };
        let value = self.field(level, Mode::Row { under_aggregate })?;
        let value = self.settle(value, node)?;
        let out = match grouping {
            Grouping::Group(group) => self.group(field, group, value)?,
            Grouping::Bin(bin) => self.bin(field, bin, value, under_aggregate)?,
        };
        Some(Lowered::typed(out))
    }

    fn group(
        &mut self,
        field: &Field,
        group: &GroupDefinition,
        value: TypedExpr,
    ) -> Option<TypedExpr> {
        // Members are values of the grouped field; a group's own value and its "Other" are
        // values of the group's type, which may differ (a group of ages named "26 - 30").
        let t = value.value_type;
        let own = match field.datatype.as_ref().map(scalar_type) {
            None => t,
            Some(Some(own)) => own,
            Some(None) => {
                self.block(
                    b::GROUP.raise(),
                    Some(&field.id),
                    format!("{} has a type a group cannot have", field.name),
                );
                return None;
            }
        };
        // An unlisted value keeps its own value as the group's type: integer to text is `STR`'s
        // (decimal digits, verified for STR); any other conversion is not established.
        let integer_as_text = own == ScalarType::String && t == ScalarType::Integer;
        if own != t && group.other.is_none() && !integer_as_text {
            self.block(
                b::GROUP.raise(),
                Some(&field.id),
                format!(
                    "{} is a {own:?} group of a {t:?} field without \"Other\": an unlisted value \
                     keeps its own value converted to {own:?}, and that conversion's text is not \
                     established",
                    field.name
                ),
            );
            return None;
        }
        let as_own = |value: TypedExpr| {
            if own == t {
                value
            } else {
                typed(
                    own,
                    value.nullable,
                    ExprNode::Call {
                        function: ScalarFunction::Str,
                        args: vec![value],
                    },
                )
            }
        };
        if self.ignore_groups && (own == t || integer_as_text) {
            return Some(as_own(value));
        }
        let unreadable = |this: &mut Self, raw: &str, as_type: ScalarType, what: &str| {
            this.block(
                b::GROUP.raise(),
                Some(&field.id),
                format!(
                    "the {what} {raw} in {} cannot be read as {as_type:?}",
                    field.name
                ),
            );
        };
        let literal = |v: Literal, as_type: ScalarType| {
            typed(
                as_type,
                matches!(v, Literal::Null),
                ExprNode::Literal { value: v },
            )
        };
        let boolean = |node: ExprNode| typed(ScalarType::Boolean, false, node);
        let mut branches = Vec::new();
        for members in &group.groups {
            let Some(then) = member_literal(&members.value, own) else {
                unreadable(self, &members.value, own, "group value");
                return None;
            };
            let mut null_member = false;
            let mut listed = Vec::new();
            for raw in &members.members {
                if raw == "%null%" {
                    null_member = true;
                    continue;
                }
                let Some(member) = member_literal(raw, t) else {
                    unreadable(self, raw, t, "member");
                    return None;
                };
                listed.push(member);
            }
            listed.sort();
            listed.dedup();
            let mut conditions = Vec::new();
            if null_member && value.nullable {
                conditions.push(boolean(ExprNode::Call {
                    function: ScalarFunction::IsNull,
                    args: vec![value.clone()],
                }));
            }
            if !listed.is_empty() {
                let mut args = vec![value.clone()];
                args.extend(listed.into_iter().map(|m| literal(m, t)));
                conditions.push(typed(
                    ScalarType::Boolean,
                    value.nullable,
                    ExprNode::Call {
                        function: ScalarFunction::InMembers,
                        args,
                    },
                ));
            }
            let Some(when) = conditions.into_iter().reduce(|a, c| {
                boolean(ExprNode::Binary {
                    op: BinaryOperator::Or,
                    left: Box::new(a),
                    right: Box::new(c),
                })
            }) else {
                continue;
            };
            branches.push(Branch {
                when,
                then: literal(then, own),
            });
        }
        let otherwise = match &group.other {
            None => as_own(value.clone()),
            Some(raw) => {
                let Some(other) = member_literal(raw, own) else {
                    unreadable(self, raw, own, "\"Other\" value");
                    return None;
                };
                literal(other, own)
            }
        };
        if branches.is_empty() {
            return Some(otherwise);
        }
        let nullable = otherwise.nullable || branches.iter().any(|b| b.then.nullable);
        Some(typed(
            own,
            nullable,
            ExprNode::If {
                branches,
                otherwise: Some(Box::new(otherwise)),
            },
        ))
    }

    fn bin(
        &mut self,
        field: &'a Field,
        bin: &BinDefinition,
        value: TypedExpr,
        under_aggregate: bool,
    ) -> Option<TypedExpr> {
        let node = Some(&field.id);
        if !value.value_type.is_numeric() {
            self.block(
                b::BIN.raise(),
                node,
                format!("{} bins a value of type {:?}", field.name, value.value_type),
            );
            return None;
        }
        if let Some(peg) = &bin.peg
            && peg.parse::<f64>().ok() != Some(0.0)
        {
            self.block(
                b::BIN.raise(),
                node,
                format!("{} starts its bins at {peg}, not 0", field.name),
            );
            return None;
        }
        let size = match (&bin.size_parameter, &bin.size) {
            (Some(parameter), _) => {
                let model = self.model;
                let Some(parameter) = model.field(parameter) else {
                    self.block(
                        b::BIN.raise(),
                        node,
                        format!("the size parameter of {} does not resolve", field.name),
                    );
                    return None;
                };
                let size = self.field(parameter, Mode::Row { under_aggregate })?;
                self.settle(size, node)?
            }
            (None, Some(raw)) => match raw.parse::<f64>() {
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "checked whole and in range"
                )]
                Ok(v) if v.fract() == 0.0 && v.abs() < 9.0e15 => typed(
                    ScalarType::Integer,
                    false,
                    ExprNode::Literal {
                        value: Literal::Integer { value: v as i64 },
                    },
                ),
                _ => typed(
                    ScalarType::Real,
                    false,
                    ExprNode::Literal {
                        value: Literal::Real { value: raw.clone() },
                    },
                ),
            },
            (None, None) => {
                self.block(b::BIN.raise(), node, format!("{} has no size", field.name));
                return None;
            }
        };
        let whole = match &size.node {
            ExprNode::Literal {
                value: Literal::Integer { value },
            }
            | ExprNode::Parameter {
                value: Literal::Integer { value },
                ..
            } => Some(*value),
            ExprNode::Parameter {
                value: Literal::Real { value },
                ..
            } => value
                .parse::<f64>()
                .ok()
                .filter(|v| v.fract() == 0.0 && v.abs() < 9.0e15)
                .map(|v| {
                    #[allow(clippy::cast_possible_truncation, reason = "checked whole")]
                    let v = v as i64;
                    v
                }),
            _ => None,
        };
        if !whole.is_some_and(|v| v > 0) {
            self.block(
                b::BIN.raise(),
                node,
                format!(
                    "the size of {} is not a whole number above zero in the state planned",
                    field.name
                ),
            );
            return None;
        }
        let nullable = value.nullable;
        let quotient = typed(
            ScalarType::Real,
            true,
            ExprNode::Binary {
                op: BinaryOperator::Div,
                left: Box::new(value),
                right: Box::new(size),
            },
        );
        Some(typed(
            ScalarType::Integer,
            nullable,
            ExprNode::Call {
                function: if self.bins_round_up {
                    ScalarFunction::Ceiling
                } else {
                    ScalarFunction::Floor
                },
                args: vec![quotient],
            },
        ))
    }
}
