//! Filters that depend on a parameter (rule P5 of `docs/spikes/parameters.md`).
//!
//! Most need nothing of their own: the filtered field is lowered in the state planned, so a
//! parameter in it is a literal, or decides a branch, like anywhere else, and the filter goes
//! through [`Sheet::filter`]. Two forms are handled here:
//!
//! - a boolean calculation kept at `true`, the way Tableau filters on a parameter: when it is
//!   constant in this state it keeps every row (no filter, or `All` when a viewer can change
//!   the filter itself, as in `filters.rs`) or no row (`Empty`), over the constant column of
//!   the calculation in this state; otherwise each conjunct
//!   is a filter of its own, and a conjunct `row expression = parameter` is a member filter
//!   on a parameter-free column, so that a parameter with many values never needs a column
//!   per value;
//! - a top-N filter whose N is a parameter is not one of them: the parameter's value in this
//!   state is N, a literal (`filters.rs`, rule 5).
//!
//! A member or bound that is exactly a parameter's value is written as its slot. One computed
//! from the clock alone (`YEAR(TODAY())`, `TODAY() - 30`) is written as that expression of the
//! clock's slot ([`QueryFilter::computed`]), so the reading changes a literal and not the form.
//! One computed from a parameter is still a value of this state only (the same form would
//! serve it; not built).

use rfm_ir::NodeId;
use rfm_ir::plan::{
    BinaryOperator, ExprNode, FilterPredicate, Literal, QueryFilter, ScalarFunction, ScalarType,
    TypedExpr,
};
use rfm_ir::semantic::{
    DatePart, FilterInfo, FilterKind, FilterScope, InstanceDerivation, MemberMode, SemanticModel,
    Stage,
};

use super::params::ColumnUse;
use super::worksheet::Sheet;
use crate::expr::{Mark, eval_const, field_label, is_clock, parameters_in};
use crate::literal::{civil_from_days, date, days_from_civil, format_real};

impl Sheet<'_> {
    /// The query filters of a parameter-dependent filter in one of this module's forms;
    /// `None`, with nothing recorded, for any other filter.
    pub(super) fn parameter_filter(&mut self, filter: &FilterInfo) -> Option<Vec<QueryFilter>> {
        if filter.drivers.parameters.is_empty() && !reads_clock(self.model, filter) {
            return None;
        }
        if !matches!(filter.scope, FilterScope::Worksheet { .. })
            || filter.context
            || !filter.drivers.actions.is_empty()
            || filter.stage != Some(Stage::DimensionFilter)
        {
            return None;
        }
        let FilterKind::Members {
            mode: MemberMode::Include,
            members,
            ranges,
        } = &filter.kind
        else {
            return None;
        };
        if !ranges.is_empty() {
            return None;
        }
        if !matches!(members.as_slice(), [m] if m.eq_ignore_ascii_case("true")) {
            return None;
        }
        let model = self.model;
        let instance = filter
            .field
            .instance
            .as_ref()
            .and_then(|id| model.instance(id))?;
        if instance.derivation != InstanceDerivation::None {
            return None;
        }
        let field = instance.field.as_ref().and_then(|id| model.field(id))?;
        let mark = self.lowering.params.mark();
        let Some(row) = self.lowering.field_row(field) else {
            return Some(Vec::new());
        };
        if row.value_type != ScalarType::Boolean {
            return None;
        }
        let label = field_label(field);
        let conjuncts = Conjuncts {
            label: &label,
            tested_label: None,
            represents: &[&instance.id, &field.id],
            stage: Stage::DimensionFilter,
            mark,
            literals: false,
        };
        if let Some(constant) = eval_const(&row) {
            return self.constant_filter(filter, &row, &constant, &conjuncts);
        }
        Some(self.conjunct_filters(filter, row, &conjuncts))
    }

    /// The query filter of `row`, a boolean that is `constant` in this state, kept where it is
    /// true: every row (no filter, or `All` when a viewer can change the filter itself, as in
    /// `filters.rs`) or none (`Empty`), over the constant column of `row` labelled `how.label`.
    /// A parameter read since `how.mark` changes the plan's shape: another value can make it a
    /// filter on rows.
    pub(super) fn constant_filter(
        &mut self,
        filter: &FilterInfo,
        row: &TypedExpr,
        constant: &Literal,
        how: &Conjuncts<'_, '_>,
    ) -> Option<Vec<QueryFilter>> {
        let (label, represents, stage, mark) = (how.label, how.represents, how.stage, how.mark);
        let model = self.model;
        let origin = super::filters::origin(model, filter);
        let read = self.lowering.read_since(mark);
        self.lowering.record_truth(row);
        self.lowering
            .params
            .changes(read, rfm_ir::plan::ParameterEffectKind::Shape);
        let predicate = match constant {
            Literal::Boolean { value: true } => {
                if origin.is_workbook() && !super::filters::controlled(model, filter) {
                    return Some(Vec::new());
                }
                FilterPredicate::All
            }
            _ => FilterPredicate::Empty,
        };
        let part = self.lowering.state_label(mark, label, &[row]);
        let column = self.column(row, &part, represents);
        Some(vec![QueryFilter {
            filter: filter.id.clone(),
            stage,
            column,
            predicate,
            interactive: filter.drivers.control,
            origin,
            parameter: None,
            computed: None,
            input: None,
            order: None,
        }])
    }

    /// The query filters of `row`, a boolean kept where it is true that is not constant in this
    /// state: each conjunct is a filter of its own, and a conjunct `row expression = constant`
    /// (or a comparison of a number or a date with one) is a member or range filter on a
    /// column free of parameters, so that a parameter with many values never needs a column
    /// per value. Any other conjunct is a boolean column kept at `true`.
    pub(super) fn conjunct_filters(
        &mut self,
        filter: &FilterInfo,
        row: TypedExpr,
        how: &Conjuncts<'_, '_>,
    ) -> Vec<QueryFilter> {
        let node = Some(&filter.id);
        let origin = super::filters::origin(self.model, filter);
        let mut conjuncts = Vec::new();
        split_and(row, &mut conjuncts);
        let count = conjuncts.len();
        let mut out = Vec::new();
        for (i, conjunct) in conjuncts.into_iter().enumerate() {
            let mut part = if count == 1 {
                how.label.to_owned()
            } else {
                format!("{} (condition {})", how.label, i + 1)
            };
            let test = member_test(&conjunct, how.literals)
                .or_else(|| range_test(&conjunct, how.literals));
            let (expr, predicate, parameter, computed) = match test {
                Some(test) => {
                    if test.parameter.is_none() && test.computed.is_none() {
                        // The value is computed from a parameter's value (or converted to
                        // the column's type, or moved by a step), so another value can
                        // change it, or the form.
                        let read = parameters_in(&conjunct);
                        self.lowering.record_opaque(read.clone());
                        self.lowering
                            .params
                            .changes(read, rfm_ir::plan::ParameterEffectKind::Shape);
                    }
                    if let Some(label) = how.tested_label {
                        label.clone_into(&mut part);
                    }
                    (test.row, test.predicate, test.parameter, test.computed)
                }
                None => {
                    if let Some(column) = self.computed_filter(&conjunct, &part, how.represents) {
                        out.push(QueryFilter {
                            filter: filter.id.clone(),
                            stage: how.stage,
                            column,
                            predicate: FilterPredicate::members(vec![Literal::Boolean {
                                value: true,
                            }]),
                            interactive: filter.drivers.control,
                            origin: origin.clone(),
                            parameter: None,
                            computed: None,
                            input: None,
                            order: None,
                        });
                        continue;
                    }
                    if !self.per_value(&conjunct, node, ColumnUse::Dimension) {
                        return out;
                    }
                    (
                        conjunct,
                        FilterPredicate::members(vec![Literal::Boolean { value: true }]),
                        None,
                        None,
                    )
                }
            };
            if matches!(&predicate, FilterPredicate::In { values, ranges } if values == &[Literal::Boolean { value: true }] && ranges.is_empty())
            {
                part = self.lowering.state_label(how.mark, &part, &[&expr]);
            }
            let column = self.column(&expr, &part, how.represents);
            out.push(QueryFilter {
                filter: filter.id.clone(),
                stage: how.stage,
                column,
                predicate,
                interactive: filter.drivers.control,
                origin: origin.clone(),
                parameter,
                computed,
                input: None,
                order: None,
            });
        }
        out
    }
}

/// How [`Sheet::conjunct_filters`] plans a condition's conjuncts.
pub(super) struct Conjuncts<'l, 'r> {
    /// The label of a boolean column a conjunct is kept on.
    pub(super) label: &'l str,
    /// The label of the column a member or range test reads; the conjunct's own label when
    /// absent.
    pub(super) tested_label: Option<&'l str>,
    /// What the columns represent.
    pub(super) represents: &'r [&'r NodeId],
    /// The stage of the query filters.
    pub(super) stage: Stage,
    /// Where lowering the condition started, for the parameters it read.
    pub(super) mark: Mark,
    /// Whether a comparison with a literal is a member or range test too, not only one with a
    /// value read from a parameter or the clock.
    pub(super) literals: bool,
}

/// The conjuncts of `e`, left to right. A conjunct `c = TRUE` (or `TRUE = c`) is `c`'s own
/// conjuncts: kept where it is true, it keeps exactly the rows `c` keeps, since a null `c`
/// makes the comparison null as well (rule P6, the comparison with `TRUE`).
pub(super) fn split_and(e: TypedExpr, out: &mut Vec<TypedExpr>) {
    match e.node {
        ExprNode::Binary {
            op: BinaryOperator::And,
            left,
            right,
        } => {
            split_and(*left, out);
            split_and(*right, out);
        }
        ExprNode::Binary {
            op: BinaryOperator::Eq,
            left,
            right,
        } if is_true(&right) && left.value_type == ScalarType::Boolean => split_and(*left, out),
        ExprNode::Binary {
            op: BinaryOperator::Eq,
            left,
            right,
        } if is_true(&left) && right.value_type == ScalarType::Boolean => split_and(*right, out),
        node => out.push(TypedExpr {
            value_type: e.value_type,
            nullable: e.nullable,
            node,
        }),
    }
}

fn is_true(e: &TypedExpr) -> bool {
    matches!(
        e.node,
        ExprNode::Literal {
            value: Literal::Boolean { value: true }
        }
    )
}

/// A conjunct read as a filter of a row expression free of inputs.
struct Test {
    row: TypedExpr,
    predicate: FilterPredicate,
    /// The parameter whose value the one member or bound is exactly.
    parameter: Option<NodeId>,
    /// The expression of the clock the one member or bound is computed from, otherwise.
    computed: Option<TypedExpr>,
}

/// `row = c` or `row <> c`, with `row` free of parameters and `c` a parameter's value (or a
/// constant computed from one) that is not null, as a member filter, with the parameter when
/// `c` is exactly its value, of the column's type, or the expression of the clock `c` is.
/// `<>` only when `row` cannot be null: `NULL <> c` is not true, but a null is none of the
/// values.
fn member_test(e: &TypedExpr, literals: bool) -> Option<Test> {
    let (row, op, constant) = row_and_constant(e, literals)?;
    if !matches!(op, BinaryOperator::Eq | BinaryOperator::Ne) {
        return None;
    }
    if op == BinaryOperator::Ne && row.nullable {
        return None;
    }
    let value = as_type(eval_const(constant)?, row.value_type)?;
    let parameter = bare(constant, &value);
    let computed = parameter
        .is_none()
        .then(|| of_clock(constant, row.value_type, false))
        .flatten();
    let values = vec![value];
    let predicate = if op == BinaryOperator::Eq {
        FilterPredicate::members(values)
    } else {
        FilterPredicate::not_members(values)
    };
    Some(Test {
        row: row.clone(),
        predicate,
        parameter,
        computed,
    })
}

/// `row <= c`, `row >= c` (either way round), and `<` or `>` on an integer or a date, as a
/// range with one inclusive bound: `row < c` is `row <= c - 1`. Null fails a comparison as it
/// fails the range's bound. Text and booleans are left alone (collation; no order). With the
/// parameter or the expression of the clock, as [`member_test`]; a strict bound computed from
/// the clock is that expression moved by the step.
fn range_test(e: &TypedExpr, literals: bool) -> Option<Test> {
    let (row, op, constant) = row_and_constant(e, literals)?;
    let value = match (eval_const(constant)?, row.value_type) {
        // Tableau compares a date with a date-time at the date's midnight.
        (Literal::Date { value }, ScalarType::DateTime) => Literal::DateTime {
            value: format!("{value}T00:00:00"),
        },
        (value, t) => as_type(value, t)?,
    };
    let strict = matches!(op, BinaryOperator::Lt | BinaryOperator::Gt);
    let parameter = if strict { None } else { bare(constant, &value) };
    let step = if op == BinaryOperator::Lt { -1 } else { 1 };
    let computed = parameter
        .is_none()
        .then(|| of_clock(constant, row.value_type, true))
        .flatten()
        .and_then(|c| if strict { stepped(c, step) } else { Some(c) });
    let value = if strict {
        match value {
            Literal::Integer { value } => Literal::Integer {
                value: value.checked_add(step)?,
            },
            Literal::Date { value } => {
                let (y, m, d) = date(&value)?;
                let (y, m, d) = civil_from_days(days_from_civil(i64::from(y), m, d) + step);
                if !(1..=9999).contains(&y) {
                    return None;
                }
                Literal::Date {
                    value: format!("{y:04}-{m:02}-{d:02}"),
                }
            }
            _ => return None,
        }
    } else {
        value
    };
    let (min, max) = match op {
        BinaryOperator::Ge | BinaryOperator::Gt => (Some(value), None),
        BinaryOperator::Le | BinaryOperator::Lt => (None, Some(value)),
        _ => return None,
    };
    Some(Test {
        row: row.clone(),
        predicate: FilterPredicate::Range {
            min,
            max,
            keep_null: false,
        },
        parameter,
        computed,
    })
}

/// `constant` as the expression a filter writes for its one member or bound: when it reads
/// the clock and no parameter, is never null, and is of the column's type `t` (or, as a
/// range's bound, a date against a date-time column, which DAX compares at its midnight).
fn of_clock(constant: &TypedExpr, t: ScalarType, bound: bool) -> Option<TypedExpr> {
    let read = parameters_in(constant);
    if read.is_empty() || !read.iter().all(is_clock) || constant.nullable {
        return None;
    }
    let fits = constant.value_type == t
        || (bound && constant.value_type == ScalarType::Date && t == ScalarType::DateTime);
    fits.then(|| constant.clone())
}

/// `e` moved by `step` units: a day for a date, one for an integer; `None` for another type.
fn stepped(e: TypedExpr, step: i64) -> Option<TypedExpr> {
    let amount = TypedExpr {
        value_type: ScalarType::Integer,
        nullable: false,
        node: ExprNode::Literal {
            value: Literal::Integer { value: step },
        },
    };
    let value_type = e.value_type;
    let node = match value_type {
        ScalarType::Integer => ExprNode::Binary {
            op: BinaryOperator::Add,
            left: Box::new(e),
            right: Box::new(amount),
        },
        ScalarType::Date => ExprNode::Call {
            function: ScalarFunction::DateAdd {
                part: DatePart::Day,
            },
            args: vec![amount, e],
        },
        _ => return None,
    };
    Some(TypedExpr {
        value_type,
        nullable: false,
        node,
    })
}

/// A comparison of a parameter-free row expression with a constant that reads a parameter or
/// the clock, as (row, the operator read with the row on the left, the constant). With
/// `literals`, the constant may also be a literal (or any expression of literals); the row is
/// then the side that is not constant.
fn row_and_constant(
    e: &TypedExpr,
    literals: bool,
) -> Option<(&TypedExpr, BinaryOperator, &TypedExpr)> {
    let ExprNode::Binary { op, left, right } = &e.node else {
        return None;
    };
    let constant_left = literals && eval_const(left).is_some();
    let (row, op, constant) = if parameters_in(left).is_empty() && !constant_left {
        (left, *op, right)
    } else {
        let flipped = match op {
            BinaryOperator::Lt => BinaryOperator::Gt,
            BinaryOperator::Le => BinaryOperator::Ge,
            BinaryOperator::Gt => BinaryOperator::Lt,
            BinaryOperator::Ge => BinaryOperator::Le,
            other => *other,
        };
        (right, flipped, left)
    };
    if !parameters_in(row).is_empty() {
        return None;
    }
    let constant_ok = if literals {
        eval_const(row).is_none() && eval_const(constant).is_some()
    } else {
        !parameters_in(constant).is_empty()
    };
    if !constant_ok {
        return None;
    }
    if !matches!(
        row.value_type,
        ScalarType::Integer | ScalarType::Real | ScalarType::Date | ScalarType::DateTime
    ) && !matches!(op, BinaryOperator::Eq | BinaryOperator::Ne)
    {
        return None;
    }
    Some((row, op, constant))
}

/// The parameter whose value `constant` is, when it is exactly `value`: a bound or member
/// written as the input's slot.
fn bare(constant: &TypedExpr, value: &Literal) -> Option<NodeId> {
    match &constant.node {
        ExprNode::Parameter {
            parameter,
            value: own,
        } if own == value => Some(parameter.clone()),
        _ => None,
    }
}

/// Whether the filtered field is a calculation that reads the clock (`TODAY()`, `NOW()`): the
/// clock is an input like a parameter, but the resolver does not list it as a driver.
pub(super) fn reads_clock(model: &SemanticModel, filter: &FilterInfo) -> bool {
    filter
        .field
        .instance
        .as_ref()
        .and_then(|id| model.instance(id))
        .and_then(|instance| instance.field.as_ref())
        .and_then(|id| model.field(id))
        .and_then(|field| field.calc.as_ref())
        .is_some_and(|calc| calc.volatility.clock)
}

/// `value` as a member of a column of type `t`; `None` for null and for a type the
/// comparison would convert in a way a member list cannot.
fn as_type(value: Literal, t: ScalarType) -> Option<Literal> {
    match (value, t) {
        (Literal::Null, _) => None,
        (v @ Literal::Integer { .. }, ScalarType::Integer)
        | (v @ Literal::Real { .. }, ScalarType::Real)
        | (v @ Literal::Date { .. }, ScalarType::Date)
        | (v @ Literal::DateTime { .. }, ScalarType::DateTime)
        | (v @ Literal::Boolean { .. }, ScalarType::Boolean) => Some(v),
        #[allow(clippy::cast_precision_loss, reason = "a member is compared as a real")]
        (Literal::Integer { value }, ScalarType::Real) => Some(Literal::Real {
            value: format_real(value as f64),
        }),
        (Literal::Real { value }, ScalarType::Integer) => {
            let n: f64 = value.parse().ok()?;
            // An integer column never equals a fraction; no member list says that.
            #[allow(clippy::cast_possible_truncation, reason = "checked to be integral")]
            let i = n as i64;
            #[allow(clippy::cast_precision_loss, reason = "round trip check")]
            ((i as f64) == n).then_some(Literal::Integer { value: i })
        }
        _ => None,
    }
}
