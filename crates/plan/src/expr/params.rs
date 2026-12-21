//! Parameters: the value a parameter has in the state planned, the folding of what that value
//! decides, and the record of where each parameter is read and what another value changes.
//!
//! A worksheet is planned for one state of the dashboard, in which every parameter has a value
//! ([`rfm_ir::semantic::ParameterInfo::value`]). A reference to a parameter lowers to an
//! [`ExprNode::Parameter`]: a typed literal that says where it comes from (rule P1). A
//! comparison whose operands are all constant and involve a parameter is evaluated here
//! ([`eval_const`]), and a conditional whose condition is such a constant keeps only the branch
//! the state selects (rule P2, in `operators`). What remains is either a literal in the query
//! (effect [`ParameterEffectKind::Literal`]), a physical column per value (effect
//! [`ParameterEffectKind::Column`], rule P3, checked by the planner), or a plan whose shape
//! depends on the value (effect [`ParameterEffectKind::Shape`]).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rfm_ir::calc::{BinaryOp, CaseTest, Expr, InTarget, LodKind};
use rfm_ir::plan::{
    BinaryOperator, Branch, ColumnRef, ComputedDimension, ComputedFilter, ExprNode, Literal,
    ParameterDomain, ParameterEffectKind, ParameterSite, ScalarFunction, ScalarType, TypedExpr,
    UnaryOperator, Unread,
};
use rfm_ir::semantic::{
    AggregateFunction, CalcStatus, DatePart, Field, ParameterInfo, SemanticModel,
};
use rfm_ir::workbook::{DataType, ParamDomainType};
use rfm_ir::{NodeId, NodeKind};

use super::lod::strip_parens;
use super::types::{coerce, typed};
use super::{Lowered, Lowering, Mode, Scope, field_label};
use crate::blockers as b;
use crate::literal::{civil_from_days, date, days_from_civil, format_real, real, time};
use crate::planner::Clock;

/// The kind of the identifiers that stand for Tableau's clock where a parameter's would:
/// `clock:TODAY` and `clock:NOW`.
const CLOCK: NodeKind = NodeKind::new("clock");

/// The identifier of a reading of Tableau's clock: `TODAY` or `NOW`, as `clock:TODAY`.
pub(crate) fn clock_id(name: &str) -> NodeId {
    NodeId::root(CLOCK, name)
}

/// Whether `id` stands for Tableau's clock rather than a parameter.
pub(crate) fn is_clock(id: &NodeId) -> bool {
    id.kind() == CLOCK.as_str()
}

/// The family of a blocker about a use of `inputs` the planner has no rule for: `clock` when
/// they are only Tableau's clock, `parameter` otherwise.
pub(crate) fn input_family(inputs: &BTreeSet<NodeId>) -> &'static b::Construct {
    if !inputs.is_empty() && inputs.iter().all(is_clock) {
        &b::CLOCK
    } else {
        &b::PARAMETER
    }
}

/// The most values a set of parameters may take together for an expression over them to be
/// staged as one physical column per value (rule P3).
pub(crate) const MAX_COLUMN_VALUES: u64 = 16;

/// The longest value text a design column's state suffix spells out; a longer one is cut and
/// followed by a hash of the whole value.
const MAX_SUFFIX_VALUE: usize = 32;

/// One read of a parameter's value.
#[derive(Debug, Clone)]
struct Read {
    parameter: NodeId,
    value: Literal,
    site: Option<ParameterSite>,
}

/// A condition on parameters' values that the plan depends on in this state: one the lowering
/// decided (folded), or a comparison of a parameter with a constant that it left to the query
/// because the two strings are equal only ignoring case. Query modules enumerate an open
/// domain by these (`planner/variants.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fold {
    /// `parameter op value`: the parameter itself compared with a constant free of parameters.
    Compare {
        /// The parameter.
        parameter: NodeId,
        /// The comparison, with the parameter on the left.
        op: BinaryOperator,
        /// The constant.
        value: Literal,
    },
    /// Any other condition on these parameters.
    Opaque {
        /// The parameters.
        parameters: BTreeSet<NodeId>,
    },
}

/// Where a worksheet reads parameters, and what another value changes there.
#[derive(Debug, Clone, Default)]
pub(crate) struct ParameterUses {
    reads: Vec<Read>,
    effects: Vec<(NodeId, Option<ParameterSite>, ParameterEffectKind)>,
    folds: Vec<Fold>,
    site: Option<ParameterSite>,
    /// Plan each parameter with another value of its domain than the state's: a deliberate
    /// violation for checking the value gate (rule P1).
    pub other_value: bool,
    /// Take the other branch of a condition the state decides: a deliberate violation for
    /// checking the value gate (rule P2).
    pub other_branch: bool,
    /// The worksheet's computed dimensions (rule P7), in the order of the view's dimensions.
    pub computed: Vec<ComputedDimension>,
    /// The worksheet's computed filter conditions (rule P9), in the order they are planned.
    pub computed_filters: Vec<ComputedFilter>,
    /// The reading of Tableau's clock the plan is made under; without one, `TODAY()` and
    /// `NOW()` block.
    pub clock: Option<Clock>,
}

/// A position in the log of reads, for [`ParameterUses::since`] and probes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    reads: usize,
    effects: usize,
    folds: usize,
}

impl ParameterUses {
    pub(crate) const fn new() -> Self {
        Self {
            reads: Vec::new(),
            effects: Vec::new(),
            folds: Vec::new(),
            site: None,
            other_value: false,
            other_branch: false,
            computed: Vec::new(),
            computed_filters: Vec::new(),
            clock: None,
        }
    }

    /// The part of the plan the reads are in now.
    pub(crate) const fn site(&self) -> Option<&ParameterSite> {
        self.site.as_ref()
    }

    /// Sets the part of the plan that the following reads are in.
    pub(crate) fn at(&mut self, site: ParameterSite) {
        self.site = Some(site);
    }

    /// The current position in the log.
    pub(crate) const fn mark(&self) -> Mark {
        Mark {
            reads: self.reads.len(),
            effects: self.effects.len(),
            folds: self.folds.len(),
        }
    }

    /// The distinct parameters read since `mark`, with their values, sorted by parameter.
    pub(crate) fn since(&self, mark: Mark) -> BTreeMap<NodeId, Literal> {
        self.reads
            .get(mark.reads..)
            .unwrap_or_default()
            .iter()
            .map(|r| (r.parameter.clone(), r.value.clone()))
            .collect()
    }

    /// Whether a condition was decided by a parameter's value since `mark`.
    pub(crate) fn folded_since(&self, mark: Mark) -> bool {
        self.effects
            .get(mark.effects..)
            .unwrap_or_default()
            .iter()
            .any(|(_, _, k)| *k == ParameterEffectKind::Shape)
    }

    /// Forgets everything recorded since `mark` (the reads of a branch the state does not
    /// take, lowered only for its type).
    pub(crate) fn rewind(&mut self, mark: Mark) {
        self.reads.truncate(mark.reads);
        self.effects.truncate(mark.effects);
        self.folds.truncate(mark.folds);
    }

    /// The conditions on parameters the plan depends on, in the order met, without repeats.
    pub(crate) fn folds(&self) -> Vec<Fold> {
        let mut out: Vec<Fold> = Vec::new();
        for f in &self.folds {
            if !out.contains(f) {
                out.push(f.clone());
            }
        }
        out
    }

    fn read(&mut self, parameter: NodeId, value: Literal) {
        self.reads.push(Read {
            parameter,
            value,
            site: self.site.clone(),
        });
    }

    /// Records that another value of each of `parameters` changes the current site by `kind`.
    pub(crate) fn changes(
        &mut self,
        parameters: impl IntoIterator<Item = NodeId>,
        kind: ParameterEffectKind,
    ) {
        for p in parameters {
            self.effects.push((p, self.site.clone(), kind));
        }
    }

    /// Every (parameter, site) read, with the strongest effect recorded there.
    pub(crate) fn uses(&self) -> BTreeMap<(NodeId, ParameterSite), ParameterEffectKind> {
        let mut out: BTreeMap<(NodeId, ParameterSite), ParameterEffectKind> = BTreeMap::new();
        let reads = self
            .reads
            .iter()
            .map(|r| (&r.parameter, &r.site, ParameterEffectKind::Literal));
        let effects = self.effects.iter().map(|(p, s, k)| (p, s, *k));
        for (p, site, kind) in reads.chain(effects) {
            let Some(site) = site else { continue };
            let entry = out
                .entry((p.clone(), site.clone()))
                .or_insert(ParameterEffectKind::Literal);
            *entry = (*entry).max(kind);
        }
        out
    }

    /// The value of every parameter read, by parameter.
    pub(crate) fn values(&self) -> BTreeMap<NodeId, Literal> {
        self.reads
            .iter()
            .map(|r| (r.parameter.clone(), r.value.clone()))
            .collect()
    }
}

impl<'a> Lowering<'a> {
    /// A parameter's value in this state, as a typed literal that names the parameter (P1).
    pub(crate) fn parameter(&mut self, field: &'a Field) -> Option<Lowered> {
        let node = Some(&field.id);
        let Some(info) = self.model.parameter(&field.id) else {
            return self.block(
                b::PARAMETER.member("value"),
                node,
                "the parameter has no recorded value",
            );
        };
        if let Some(source) = &info.value_field
            && let Err(why) = opening_field(self.model, info)
        {
            return self.block(
                b::PARAMETER.member("fieldDefault"),
                node,
                format!("{} ({why})", field_default_message(&source.to_xml())),
            );
        }
        let Some(t) = info.datatype.as_ref().and_then(scalar_type) else {
            return self.block(
                b::PARAMETER.member("type"),
                node,
                format!("the parameter's type {:?} has no plan type", info.datatype),
            );
        };
        let text = if self.params.other_value {
            other_value(info, t)
        } else {
            info.value.clone()
        };
        let Some(value) = text.as_deref().and_then(|v| parse_value(v, t)) else {
            let message = if t == ScalarType::String {
                "the parameter's value is not a quoted string as Tableau writes one (a backslash \
                 escapes only a double quote, `#`, `%` or a backslash)"
            } else {
                "the parameter's value cannot be read as a value of its type"
            };
            return self.block(b::PARAMETER.member("value"), node, message);
        };
        let Some(domain) = domain(info, t) else {
            return self.block(
                b::PARAMETER.member("domain"),
                node,
                "a member or bound of the parameter's domain cannot be read as a value of its type",
            );
        };
        if outside(&domain, &value) {
            return self.block(
                b::PARAMETER.member("default"),
                node,
                "the parameter's value is not in its domain (a list's member or within its \
                 range's bounds), so no control state of the app holds it",
            );
        }
        self.params.read(field.id.clone(), value.clone());
        Some(Lowered::typed(typed(
            t,
            matches!(value, Literal::Null),
            ExprNode::Parameter {
                parameter: field.id.clone(),
                value,
            },
        )))
    }

    /// `TODAY()` or `NOW()`: the reading of Tableau's clock the plan is made under, as a typed
    /// literal that says where it comes from, like a parameter's value in the state planned
    /// (rule P1) with an open domain (`docs/spikes/functions.md`, "The clock").
    pub(crate) fn clock(&mut self, name: &str, node: Option<&NodeId>) -> Option<Lowered> {
        let Some(clock) = self.params.clock else {
            return self.block(
                b::CLOCK.member("asOf"),
                node,
                format!(
                    "{name}() reads the clock, and the plan is made without a reading of it (a \
                     run reads the capture's instant in the zone of `--time-zone`; `migrate plan \
                     --as-of <instant>[<zone>]` takes one)"
                ),
            );
        };
        let (t, value) = if name == "NOW" {
            let value = clock.date_time();
            (ScalarType::DateTime, Literal::DateTime { value })
        } else {
            let value = clock.date();
            (ScalarType::Date, Literal::Date { value })
        };
        let id = clock_id(name);
        self.params.read(id.clone(), value.clone());
        Some(Lowered::typed(typed(
            t,
            false,
            ExprNode::Parameter {
                parameter: id,
                value,
            },
        )))
    }

    /// A label for a design column defined by `definitions`, lowered since `mark`: the label
    /// itself, unless a definition holds a parameter's value or the lowering folded a
    /// condition on one; then followed by the state, `(Caption = value, …)`, so that the
    /// column planned under another state has another name.
    pub(crate) fn state_label(
        &self,
        mark: Mark,
        label: &str,
        definitions: &[&TypedExpr],
    ) -> String {
        let holds = definitions.iter().any(|d| !parameters_in(d).is_empty());
        if !holds && !self.params.folded_since(mark) {
            return label.to_owned();
        }
        let read = self.params.since(mark);
        if read.is_empty() {
            return label.to_owned();
        }
        let mut out = format!("{label} (");
        for (i, (parameter, value)) in read.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let name = if is_clock(parameter) {
                format!("{}()", parameter.path())
            } else {
                self.model
                    .field(parameter)
                    .map_or_else(|| parameter.to_string(), field_label)
            };
            let _ = write!(
                out,
                "{} = {}",
                label_safe(&name).trim(),
                suffix_value(value)
            );
        }
        out.push(')');
        out
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            blockers: self.blockers.len(),
            lods: self.lods.len(),
            windows: self.fixed_windows.len(),
            params: self.params.mark(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.blockers.truncate(s.blockers);
        self.lods.truncate(s.lods);
        self.fixed_windows.truncate(s.windows);
        self.params.rewind(s.params);
    }

    /// Runs `f` and forgets everything it recorded: blockers, level-of-detail requests, FIXED
    /// windows and parameter reads. For a branch the state does not take, lowered only for the
    /// type it contributes to its conditional.
    pub(super) fn probe<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let s = self.snapshot();
        let out = f(self);
        self.restore(s);
        out
    }

    /// Records the comparison `left op right` of constants, at least one of which reads a
    /// parameter, as a condition the plan depends on.
    fn record_comparison(&mut self, op: BinaryOperator, left: &TypedExpr, right: &TypedExpr) {
        let flipped = match op {
            BinaryOperator::Lt => BinaryOperator::Gt,
            BinaryOperator::Le => BinaryOperator::Ge,
            BinaryOperator::Gt => BinaryOperator::Lt,
            BinaryOperator::Ge => BinaryOperator::Le,
            other => other,
        };
        let constant = |e: &TypedExpr| {
            if parameters_in(e).is_empty() {
                eval_const(e)
            } else {
                None
            }
        };
        let fold = match (&left.node, &right.node, constant(left), constant(right)) {
            (ExprNode::Parameter { parameter, .. }, _, _, Some(value)) => Fold::Compare {
                parameter: parameter.clone(),
                op,
                value,
            },
            (_, ExprNode::Parameter { parameter, .. }, Some(value), _) => Fold::Compare {
                parameter: parameter.clone(),
                op: flipped,
                value,
            },
            _ => {
                if let Some(folds) =
                    clock_steps(op, left, right).or_else(|| clock_steps(flipped, right, left))
                {
                    self.params.folds.extend(folds);
                    return;
                }
                let mut parameters = parameters_in(left);
                parameters.extend(parameters_in(right));
                if parameters.is_empty() {
                    return;
                }
                Fold::Opaque { parameters }
            }
        };
        self.params.folds.push(fold);
    }

    /// Records the constant condition `cond`, decided in this state, as a condition the plan
    /// depends on: nothing for a literal (the fold that made it one is recorded), `p = TRUE`
    /// for a boolean parameter itself, else a condition on the parameters it reads.
    pub(crate) fn record_truth(&mut self, cond: &TypedExpr) {
        let fold = match &cond.node {
            ExprNode::Literal { .. } => return,
            ExprNode::Parameter { parameter, .. } if cond.value_type == ScalarType::Boolean => {
                Fold::Compare {
                    parameter: parameter.clone(),
                    op: BinaryOperator::Eq,
                    value: Literal::Boolean { value: true },
                }
            }
            _ => {
                let parameters = parameters_in(cond);
                if parameters.is_empty() {
                    return;
                }
                Fold::Opaque { parameters }
            }
        };
        self.params.folds.push(fold);
    }

    /// Records that the plan depends on `parameters` in a way no comparison describes.
    pub(crate) fn record_opaque(&mut self, parameters: BTreeSet<NodeId>) {
        if !parameters.is_empty() {
            self.params.folds.push(Fold::Opaque { parameters });
        }
    }

    /// Records that `parameters` decided the plan's shape.
    fn decided(&mut self, parameters: &BTreeSet<NodeId>) {
        self.params
            .changes(parameters.iter().cloned(), ParameterEffectKind::Shape);
    }

    /// The parameters read since `mark`.
    pub(crate) fn read_since(&self, mark: Mark) -> BTreeSet<NodeId> {
        self.params.since(mark).into_keys().collect()
    }

    /// P2: `left op right` evaluated now, when both operands are constant and a parameter is
    /// among them or among `read`, the parameters read to lower them; else the operator as
    /// [`Lowering::binary`] builds it. `x AND c` and `x OR c` with a constant `c` that decides
    /// or drops out simplify.
    pub(super) fn binary_in_state(
        &mut self,
        op: BinaryOp,
        left: Lowered,
        right: Lowered,
        read: &BTreeSet<NodeId>,
        node: Option<&NodeId>,
    ) -> Option<Lowered> {
        let mut involved = read.clone();
        involved.extend(parameters_in(&left.expr));
        involved.extend(parameters_in(&right.expr));
        if involved.is_empty() || left.untyped_null || right.untyped_null {
            return self.binary(op, left, right, node);
        }
        let plan_op = match op {
            BinaryOp::And => Some(BinaryOperator::And),
            BinaryOp::Or => Some(BinaryOperator::Or),
            BinaryOp::Eq | BinaryOp::EqEq => Some(BinaryOperator::Eq),
            BinaryOp::Ne | BinaryOp::LtGt => Some(BinaryOperator::Ne),
            BinaryOp::Lt => Some(BinaryOperator::Lt),
            BinaryOp::Le => Some(BinaryOperator::Le),
            BinaryOp::Gt => Some(BinaryOperator::Gt),
            BinaryOp::Ge => Some(BinaryOperator::Ge),
            _ => None,
        };
        let Some(plan_op) = plan_op else {
            return self.binary(op, left, right, node);
        };
        let (l, r) = (eval_const(&left.expr), eval_const(&right.expr));
        let value = match (&l, &r) {
            (Some(l), Some(r)) => match plan_op {
                BinaryOperator::And | BinaryOperator::Or => logic(plan_op, l, r),
                _ => {
                    // Recorded even when not decided: the query then compares the two.
                    self.record_comparison(plan_op, &left.expr, &right.expr);
                    compare(plan_op, l, r)
                }
            },
            _ => None,
        };
        if let Some(value) = value {
            if matches!(plan_op, BinaryOperator::And | BinaryOperator::Or) {
                self.record_truth(&left.expr);
                self.record_truth(&right.expr);
            }
            self.decided(&involved);
            let nullable = matches!(value, Literal::Null);
            return Some(Lowered::typed(typed(
                ScalarType::Boolean,
                nullable,
                ExprNode::Literal { value },
            )));
        }
        if matches!(plan_op, BinaryOperator::And | BinaryOperator::Or) {
            let booleans = left.expr.value_type == ScalarType::Boolean
                && right.expr.value_type == ScalarType::Boolean;
            let (constant, other) = match (&l, &r) {
                (Some(c), None) => (c.clone(), &right),
                (None, Some(c)) => (c.clone(), &left),
                _ => return self.binary(op, left, right, node),
            };
            let decides = matches!(
                (plan_op, &constant),
                (BinaryOperator::And, Literal::Boolean { value: false })
                    | (BinaryOperator::Or, Literal::Boolean { value: true })
            );
            let drops = matches!(
                (plan_op, &constant),
                (BinaryOperator::And, Literal::Boolean { value: true })
                    | (BinaryOperator::Or, Literal::Boolean { value: false })
            );
            if booleans && (decides || drops) {
                let constant_side = if l.is_some() { &left.expr } else { &right.expr };
                self.record_truth(constant_side);
                self.decided(&involved);
                if decides {
                    return Some(Lowered::typed(typed(
                        ScalarType::Boolean,
                        false,
                        ExprNode::Literal { value: constant },
                    )));
                }
                return Some(other.clone());
            }
        }
        self.binary(op, left, right, node)
    }

    /// P2: a conditional (`IF` or `CASE`) whose conditions a parameter's value can decide.
    /// Conditions are lowered in order; one that is constant in this state and reads a
    /// parameter is decided now: true takes its branch and ends the chain, false or null drops
    /// it. A branch not taken is lowered only for its type ([`Lowering::probe`]). Without any
    /// decided condition this is exactly [`Lowering::conditional`] over all branches.
    pub(super) fn conditional_in_state(
        &mut self,
        arms: &[(Test<'_>, &Expr)],
        otherwise: Option<&Expr>,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let mut live: Vec<(Lowered, Lowered)> = Vec::new();
        let mut dead: Vec<Lowered> = Vec::new();
        let mut taken: Option<Option<Lowered>> = None;
        let mut folded = false;
        let mut ok = true;
        for (test, then) in arms {
            if taken.is_some() {
                if let Some(t) = self.probe(|l| l.expr(then, scope, mode)) {
                    dead.push(t);
                }
                continue;
            }
            let mark = self.params.mark();
            let when = self.test(test, scope, mode, node);
            let mut involved = self.read_since(mark);
            if let Test::Case { read, .. } = test {
                involved.extend(read.iter().cloned());
            }
            if let Some(w) = &when {
                involved.extend(parameters_in(&w.expr));
            }
            let decided = when
                .as_ref()
                .filter(|_| !involved.is_empty())
                .and_then(|w| match eval_const(&w.expr) {
                    Some(Literal::Boolean { value }) => Some(Some(value)),
                    Some(Literal::Null) => Some(None),
                    _ => None,
                });
            match decided {
                Some(truth) => {
                    folded = true;
                    if let Some(w) = &when {
                        self.record_truth(&w.expr);
                    }
                    self.decided(&involved);
                    let truth = if self.params.other_branch {
                        truth.map(|t| !t)
                    } else {
                        truth
                    };
                    if truth == Some(true) {
                        taken = Some(self.expr(then, scope, mode));
                    } else if let Some(t) = self.probe(|l| l.expr(then, scope, mode)) {
                        dead.push(t);
                    }
                }
                None => {
                    let then = self.expr(then, scope, mode);
                    match (when, then) {
                        (Some(w), Some(t)) => live.push((w, t)),
                        _ => ok = false,
                    }
                }
            }
        }
        let otherwise = match taken {
            Some(chosen) => {
                if let Some(o) = otherwise
                    && let Some(t) = self.probe(|l| l.expr(o, scope, mode))
                {
                    dead.push(t);
                }
                Some(chosen?)
            }
            None => match otherwise.map(|o| self.expr(o, scope, mode)) {
                Some(Some(o)) => Some(o),
                Some(None) => {
                    ok = false;
                    None
                }
                None => None,
            },
        };
        if !ok {
            return None;
        }
        if !folded {
            return self.conditional(live, otherwise, node);
        }
        let result = if live.is_empty() {
            otherwise.unwrap_or_else(untyped_null)
        } else {
            self.conditional(live, otherwise, node)?
        };
        // The conditional's type is decided by every branch, taken or not.
        let mut t = (!result.untyped_null).then_some(result.expr.value_type);
        for d in dead.iter().filter(|d| !d.untyped_null) {
            let u = d.expr.value_type;
            t = match t {
                None => Some(u),
                Some(prev) if prev == u => Some(u),
                Some(prev) if prev.is_numeric() && u.is_numeric() => Some(ScalarType::Real),
                Some(prev) => {
                    return self.block(
                        b::IF_BRANCH_TYPES.raise(),
                        node,
                        format!("IF branches return {prev:?} and {u:?}"),
                    );
                }
            };
        }
        Some(match t {
            Some(t) if result.untyped_null || result.expr.value_type != t => {
                Lowered::typed(coerce(result, t))
            }
            _ => result,
        })
    }

    /// P2 for an aggregate's argument that is not exactly a level-of-detail expression: a
    /// conditional (`IF` or `CASE`, perhaps through calculations) whose tests parameters decide
    /// in this state, down to a branch that is exactly a level-of-detail expression, is that
    /// expression's value, which the planner places at its own grain as it does the expression
    /// alone. Tableau aggregates the branch at its grain, not once per row: a sum of a FIXED
    /// value chosen by a parameter is the value, not the value times the rows. `None`, with
    /// nothing recorded, unless such a conditional decides the argument.
    pub(super) fn decided_lod_argument(
        &mut self,
        arg: &Expr,
        scope: Scope<'a>,
    ) -> Option<Option<TypedExpr>> {
        let s = self.snapshot();
        let out = self.decided_lod(arg, scope, false);
        if out.is_none() {
            self.restore(s);
        }
        out
    }

    fn decided_lod(
        &mut self,
        arg: &Expr,
        scope: Scope<'a>,
        folded: bool,
    ) -> Option<Option<TypedExpr>> {
        let mode = Mode::Row {
            under_aggregate: true,
        };
        let node = Some(&scope.field.id);
        match strip_parens(arg) {
            Expr::Lod(lod) if folded => Some(self.lod_request(lod, scope)),
            Expr::Field(f) => {
                let field = self.reference_quiet(f.span, scope)?;
                let calc = field.calc.as_ref()?;
                if calc.status != CalcStatus::Resolved {
                    return None;
                }
                self.decided_lod(calc.expr.as_ref()?, Scope { field, calc }, folded)
            }
            Expr::If(i) => {
                for branch in &i.branches {
                    let mark = self.params.mark();
                    let when = self.expr(&branch.condition, scope, mode)?;
                    let mut involved = self.read_since(mark);
                    involved.extend(parameters_in(&when.expr));
                    match self.decide(&when.expr, &involved)? {
                        Some(true) => return self.decided_lod(&branch.then, scope, true),
                        _ => continue,
                    }
                }
                self.decided_lod(i.otherwise.as_deref()?, scope, true)
            }
            Expr::Case(c) => {
                let mark = self.params.mark();
                let subject = self.expr(&c.subject, scope, mode)?;
                let read = self.read_since(mark);
                for arm in &c.arms {
                    let mark = self.params.mark();
                    let test = Test::Case {
                        subject: &subject,
                        test: &arm.test,
                        read: &read,
                    };
                    let when = self.test(&test, scope, mode, node)?;
                    let mut involved = self.read_since(mark);
                    involved.extend(read.iter().cloned());
                    involved.extend(parameters_in(&when.expr));
                    match self.decide(&when.expr, &involved)? {
                        Some(true) => return self.decided_lod(&arm.result, scope, true),
                        _ => continue,
                    }
                }
                self.decided_lod(c.otherwise.as_deref()?, scope, true)
            }
            _ => None,
        }
    }

    /// A test that `involved` parameters decide in this state: its truth (`None` for null),
    /// recorded as a condition the plan's shape depends on, as [`Self::conditional_in_state`]
    /// records it. `None` when the test is not constant or reads no parameter.
    fn decide(&mut self, when: &TypedExpr, involved: &BTreeSet<NodeId>) -> Option<Option<bool>> {
        if involved.is_empty() {
            return None;
        }
        let truth = match eval_const(when)? {
            Literal::Boolean { value } => Some(value),
            Literal::Null => None,
            _ => return None,
        };
        self.record_truth(when);
        self.decided(involved);
        Some(if self.params.other_branch {
            truth.map(|t| !t)
        } else {
            truth
        })
    }

    fn test(
        &mut self,
        test: &Test<'_>,
        scope: Scope<'a>,
        mode: Mode,
        node: Option<&NodeId>,
    ) -> Option<Lowered> {
        match test {
            Test::Condition(c) => self.expr(c, scope, mode),
            Test::Case {
                subject,
                test,
                read,
            } => {
                let mark = self.params.mark();
                match test {
                    CaseTest::Value(v) => {
                        let v = self.expr(v, scope, mode)?;
                        let mut read = (*read).clone();
                        read.extend(self.read_since(mark));
                        self.binary_in_state(BinaryOp::Eq, (*subject).clone(), v, &read, node)
                    }
                    CaseTest::In(InTarget::List(list)) => {
                        self.in_list((*subject).clone(), read, &list.items, scope, mode, node)
                    }
                    CaseTest::In(InTarget::Expr(_)) => self.block(
                        b::IN_SET.raise(),
                        node,
                        "IN against a set or combined field is not planned yet",
                    ),
                }
            }
        }
    }

    /// P2: the date part of `DATEPART` or `DATETRUNC` given as an expression that is a constant
    /// string in this state (a parameter); `None`, with nothing recorded, otherwise.
    pub(super) fn constant_part(
        &mut self,
        arg: Option<&Expr>,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<String> {
        let arg = arg?;
        let s = self.snapshot();
        let lowered = self.expr(arg, scope, mode);
        let bare = match lowered.as_ref().map(|v| &v.expr.node) {
            Some(ExprNode::Parameter { parameter, .. }) => Some(parameter.clone()),
            _ => None,
        };
        let text = lowered
            .filter(|_| !self.params.since(s.params).is_empty())
            .and_then(|v| match eval_const(&v.expr) {
                Some(Literal::String { value }) => Some(value),
                _ => None,
            });
        match text {
            Some(text) => {
                let read = self.read_since(s.params);
                match bare {
                    // The part is the parameter's value itself: the plan depends on which
                    // value it is.
                    Some(parameter) => self.params.folds.push(Fold::Compare {
                        parameter,
                        op: BinaryOperator::Eq,
                        value: Literal::String {
                            value: text.clone(),
                        },
                    }),
                    None => self.record_opaque(read.clone()),
                }
                self.decided(&read);
                Some(text)
            }
            None => {
                self.restore(s);
                None
            }
        }
    }

    /// P2: `IIF(c, t, e, u)` when `c` is constant in this state: the argument it selects,
    /// typed as the whole call.
    pub(super) fn iif_in_state(
        &mut self,
        mark: Mark,
        cond: &TypedExpr,
        chosen: [Lowered; 3],
        typed_as: ScalarType,
    ) -> Option<Lowered> {
        let mut involved = self.read_since(mark);
        involved.extend(parameters_in(cond));
        if involved.is_empty() {
            return None;
        }
        let truth = match eval_const(cond)? {
            Literal::Boolean { value } => Some(value),
            Literal::Null => None,
            _ => return None,
        };
        self.record_truth(cond);
        self.decided(&involved);
        let truth = if self.params.other_branch {
            truth.map(|t| !t)
        } else {
            truth
        };
        let [t, e, u] = chosen;
        let pick = match truth {
            Some(true) => t,
            Some(false) => e,
            None => u,
        };
        Some(Lowered::typed(coerce(pick, typed_as)))
    }
}

/// The test of one branch of a conditional being lowered.
pub(super) enum Test<'e> {
    /// An `IF` or `ELSEIF` condition.
    Condition(&'e Expr),
    /// A `CASE` arm's test of the subject.
    Case {
        /// The lowered subject.
        subject: &'e Lowered,
        /// The test.
        test: &'e CaseTest,
        /// The parameters read to lower the subject.
        read: &'e BTreeSet<NodeId>,
    },
}

#[derive(Clone, Copy)]
struct Snapshot {
    blockers: usize,
    lods: usize,
    windows: usize,
    params: Mark,
}

fn untyped_null() -> Lowered {
    Lowered {
        expr: typed(
            ScalarType::Real,
            true,
            ExprNode::Literal {
                value: Literal::Null,
            },
        ),
        untyped_null: true,
    }
}

impl Lowering<'_> {
    /// The domain of a parameter, read with its type; `None` when it has no record, its type
    /// has no plan type or a bound or member cannot be read.
    pub(crate) fn parameter_domain(&self, parameter: &NodeId) -> Option<ParameterDomain> {
        parameter_domain(self.model, parameter)
    }

    /// How many values the parameters in `expr` can take together, when that is bounded. A
    /// list read from a field that the document saved no member of counts its saved value
    /// alone: the values the field holds when the workbook opens are not in the document, so
    /// the saved state's column is planned and the module leaves every other state unserved.
    /// A range read from a field with no bound saved stays open, so the forms computed per
    /// query (P7, P9), which serve each of its values, are taken where they apply.
    pub(crate) fn value_count(&self, parameters: &BTreeSet<NodeId>) -> Option<u64> {
        let mut total: u64 = 1;
        for p in parameters {
            let info = self.model.parameter(p)?;
            let t = info.datatype.as_ref().and_then(scalar_type)?;
            let unlisted = info.domain_field.is_some()
                && matches!(info.domain_type, Some(ParamDomainType::List))
                && field_domain(info, t).is_none();
            let n = if unlisted {
                1
            } else {
                domain_size(&domain(info, t)?, t)?
            };
            total = total.checked_mul(n)?;
        }
        Some(total)
    }
}

/// The parameters an expression reads.
pub(crate) fn parameters_in(expr: &TypedExpr) -> BTreeSet<NodeId> {
    let mut out = BTreeSet::new();
    crate::functions::visit(expr, &mut |e| {
        if let ExprNode::Parameter { parameter, .. } = &e.node {
            out.insert(parameter.clone());
        }
    });
    out
}

/// Whether `e` has one value for every row: literals and parameters' values combined by
/// operators and functions, without any column or aggregate.
pub(crate) fn is_constant(e: &TypedExpr) -> bool {
    let mut constant = true;
    crate::functions::visit(e, &mut |x| {
        if matches!(
            x.node,
            ExprNode::Source { .. }
                | ExprNode::Column { .. }
                | ExprNode::Lod { .. }
                | ExprNode::Aggregate { .. }
                | ExprNode::Window { .. }
        ) {
            constant = false;
        }
    });
    constant
}

/// One conjunct of an aggregate's argument in the query-time form of rule P6.
#[derive(Debug, Clone, Copy)]
pub(crate) enum QueryTimeTest<'e> {
    /// A boolean model column, kept where it is true.
    Flag(&'e ColumnRef),
    /// A model column compared with a constant, kept where the comparison is true.
    Compare {
        /// The model column.
        column: &'e ColumnRef,
        /// The model column's type.
        column_type: ScalarType,
        /// The comparison itself, with the model column as one operand.
        test: &'e TypedExpr,
        /// The other operand.
        constant: &'e TypedExpr,
    },
    /// A condition that reads one model column and parameters' values, and nothing else that
    /// varies by row, kept where it is true: the condition is the same for every row with the
    /// same value of the column.
    Over {
        /// The model column.
        column: &'e ColumnRef,
        /// The condition.
        test: &'e TypedExpr,
    },
}

/// An aggregate's argument in the query-time form of rule P6, as the emitters read it:
/// `IF c THEN v` (with no `ELSE`, or `ELSE NULL`) where `v` is a model column and `c` a
/// conjunction of [`QueryTimeTest`]s. The value column and the conjuncts, left to right;
/// `None` for any other argument. A conjunct over one column that reads no parameter is not
/// a test: such an argument is the planner's, not P6's.
pub(crate) fn query_time_parts(arg: &TypedExpr) -> Option<(&ColumnRef, Vec<QueryTimeTest<'_>>)> {
    let ExprNode::If {
        branches,
        otherwise,
    } = &arg.node
    else {
        return None;
    };
    if otherwise.as_ref().is_some_and(|o| {
        !matches!(
            o.node,
            ExprNode::Literal {
                value: Literal::Null
            }
        )
    }) {
        return None;
    }
    query_time_branch(branches)
}

fn query_time_branch(branches: &[Branch]) -> Option<(&ColumnRef, Vec<QueryTimeTest<'_>>)> {
    let [branch] = branches else { return None };
    let ExprNode::Column { column } = &branch.then.node else {
        return None;
    };
    let mut tests = Vec::new();
    query_time_tests(&branch.when, &mut tests)?;
    Some((column, tests))
}

pub(crate) fn literal_zero(expr: &TypedExpr) -> bool {
    match &expr.node {
        ExprNode::Literal {
            value: Literal::Integer { value },
        } => *value == 0,
        ExprNode::Literal {
            value: Literal::Real { value },
        } => value.parse::<f64>().is_ok_and(|v| v == 0.0),
        _ => false,
    }
}

/// A P6 SUM argument that still carries the zero ELSE while its join grain is decided.
pub(crate) fn query_time_sum_zero(arg: &TypedExpr) -> Option<&TypedExpr> {
    let ExprNode::If {
        branches,
        otherwise: Some(zero),
    } = &arg.node
    else {
        return None;
    };
    if !literal_zero(zero) || branches.first()?.then.nullable {
        return None;
    }
    query_time_branch(branches)?;
    Some(zero)
}

/// `function(arg)` in a query-time form over model columns, as the emitters read it: P6
/// ([`query_time_parts`]) or an extreme over one column ([`extreme_over_one_column`]).
pub(crate) fn query_time_aggregate(function: AggregateFunction, arg: &TypedExpr) -> bool {
    query_time_parts(arg).is_some()
        || (function == AggregateFunction::Sum && query_time_sum_zero(arg).is_some())
        || extreme_over_one_column(function, arg).is_some()
}

/// `MIN`, `MAX` or `ATTR` of `arg`, a true-or-false expression (a comparison) that reads a
/// parameter and reads exactly one model column, with no other value that varies by row: the
/// model column. Each of these aggregates ignores how many rows share a value, so it is the
/// same over the distinct values of the column, `arg` computed once per value. `None` for any
/// other aggregate or argument: an extreme of a number or a date of the parameter (`MIN(x * p)`)
/// is not taken here.
pub(crate) fn extreme_over_one_column(
    function: AggregateFunction,
    arg: &TypedExpr,
) -> Option<&ColumnRef> {
    if !matches!(
        function,
        AggregateFunction::Min | AggregateFunction::Max | AggregateFunction::Attribute
    ) || arg.value_type != ScalarType::Boolean
        || matches!(arg.node, ExprNode::Column { .. })
        || parameters_in(arg).is_empty()
    {
        return None;
    }
    let mut column: Option<&ColumnRef> = None;
    if !single_column(arg, &mut column) {
        return None;
    }
    column
}

fn query_time_tests<'e>(e: &'e TypedExpr, out: &mut Vec<QueryTimeTest<'e>>) -> Option<()> {
    match &e.node {
        ExprNode::Binary {
            op: BinaryOperator::And,
            left,
            right,
        } => {
            query_time_tests(left, out)?;
            query_time_tests(right, out)
        }
        ExprNode::Column { column } if e.value_type == ScalarType::Boolean => {
            out.push(QueryTimeTest::Flag(column));
            Some(())
        }
        ExprNode::Binary {
            op:
                BinaryOperator::Eq
                | BinaryOperator::Ne
                | BinaryOperator::Lt
                | BinaryOperator::Le
                | BinaryOperator::Gt
                | BinaryOperator::Ge,
            left,
            right,
        } => {
            let (row, constant) = match (&left.node, &right.node) {
                (ExprNode::Column { .. }, _) if is_constant(right) => (&**left, &**right),
                (_, ExprNode::Column { .. }) if is_constant(left) => (&**right, &**left),
                _ => return over_one_column(e, out),
            };
            let ExprNode::Column { column } = &row.node else {
                return over_one_column(e, out);
            };
            out.push(QueryTimeTest::Compare {
                column,
                column_type: row.value_type,
                test: e,
                constant,
            });
            Some(())
        }
        _ => over_one_column(e, out),
    }
}

/// [`QueryTimeTest::Over`]: `e` a boolean that reads a parameter and exactly one model column,
/// and no other value that varies by row.
fn over_one_column<'e>(e: &'e TypedExpr, out: &mut Vec<QueryTimeTest<'e>>) -> Option<()> {
    if e.value_type != ScalarType::Boolean || parameters_in(e).is_empty() {
        return None;
    }
    let mut column: Option<&ColumnRef> = None;
    if !single_column(e, &mut column) {
        return None;
    }
    out.push(QueryTimeTest::Over {
        column: column?,
        test: e,
    });
    Some(())
}

/// Whether every value of `e` that varies by row is the model column `column` (set to the
/// first met), with no field, level-of-detail value, aggregate, window or cell.
fn single_column<'e>(e: &'e TypedExpr, column: &mut Option<&'e ColumnRef>) -> bool {
    match &e.node {
        ExprNode::Column { column: c } => match column {
            None => {
                *column = Some(c);
                true
            }
            Some(seen) => *seen == c,
        },
        ExprNode::Literal { .. } | ExprNode::Parameter { .. } => true,
        ExprNode::Unary { operand, .. } => single_column(operand, column),
        ExprNode::Binary { left, right, .. } => {
            single_column(left, column) && single_column(right, column)
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            branches
                .iter()
                .all(|b| single_column(&b.when, column) && single_column(&b.then, column))
                && otherwise.as_ref().is_none_or(|o| single_column(o, column))
        }
        ExprNode::Call { args, .. } => args.iter().all(|a| single_column(a, column)),
        _ => false,
    }
}

/// The plan type of a parameter's data type.
pub(crate) const fn scalar_type(t: &DataType) -> Option<ScalarType> {
    match t {
        DataType::String => Some(ScalarType::String),
        DataType::Integer => Some(ScalarType::Integer),
        DataType::Real => Some(ScalarType::Real),
        DataType::Date => Some(ScalarType::Date),
        DataType::DateTime => Some(ScalarType::DateTime),
        DataType::Boolean => Some(ScalarType::Boolean),
        DataType::Spatial | DataType::Table | DataType::Unknown(_) => None,
    }
}

/// Reads a Tableau literal as a value of type `t`: a string in double or single quotes (a
/// doubled quote stands for one), a number, `true` or `false`, a date or date-time between
/// `#` signs. `None` for anything else.
pub(crate) fn parse_value(text: &str, t: ScalarType) -> Option<Literal> {
    let text = text.trim();
    match t {
        ScalarType::String => unquote(text).map(|value| Literal::String { value }),
        ScalarType::Integer => {
            let value = match text.parse::<i64>() {
                Ok(v) => v,
                Err(_) => {
                    let v = tableau_real(text)?;
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "checked: integral and in range"
                    )]
                    let i = v as i64;
                    #[expect(clippy::cast_precision_loss, reason = "a round-trip check")]
                    let exact = v.fract() == 0.0 && (i as f64) == v && v.abs() < 9.0e15;
                    if !exact {
                        return None;
                    }
                    i
                }
            };
            Some(Literal::Integer { value })
        }
        ScalarType::Real => {
            let v = tableau_real(text)?;
            Some(Literal::Real {
                value: format_real(v),
            })
        }
        ScalarType::Boolean => match text.to_ascii_lowercase().as_str() {
            "true" => Some(Literal::Boolean { value: true }),
            "false" => Some(Literal::Boolean { value: false }),
            _ => None,
        },
        ScalarType::Date => {
            let inner = text.strip_prefix('#')?.strip_suffix('#')?.trim();
            let (day, clock) = split_date_time(inner);
            if clock.is_some_and(|c| c != "00:00:00") {
                return None;
            }
            date(day)?;
            Some(Literal::Date {
                value: day.to_owned(),
            })
        }
        ScalarType::DateTime => {
            let inner = text.strip_prefix('#')?.strip_suffix('#')?.trim();
            let (day, clock) = split_date_time(inner);
            let clock = clock.unwrap_or("00:00:00");
            date(day)?;
            time(clock)?;
            Some(Literal::DateTime {
                value: format!("{day}T{clock}"),
            })
        }
    }
}

fn split_date_time(text: &str) -> (&str, Option<&str>) {
    match text.split_once([' ', 'T']) {
        Some((d, t)) => (d, Some(t.trim())),
        None => (text, None),
    }
}

/// A number as Tableau writes one: the plan's form ([`real`]), and also with a leading `+`, a
/// point and no digits after it (`5.`, how a workbook saves every real parameter's value and
/// members) or no digits before it (`.5`). Nothing else is read.
fn tableau_real(text: &str) -> Option<f64> {
    let (sign, unsigned) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    if unsigned.starts_with(['+', '-']) {
        return None;
    }
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e.strip_prefix('+').unwrap_or(e))),
        None => (unsigned, None),
    };
    let mantissa = mantissa.strip_suffix('.').unwrap_or(mantissa);
    let zero = if mantissa.starts_with('.') { "0" } else { "" };
    let exponent = exponent.map(|e| format!("e{e}")).unwrap_or_default();
    real(&format!("{sign}{zero}{mantissa}{exponent}"))
}

/// The text of a string parameter's value, member or bound. In double quotes it is written as a
/// filter member is (a double quote, `#`, `%` and a backslash escaped by a backslash; any other
/// escape or an unescaped double quote is refused): the census's string parameters write `\"`,
/// `\#` and `\%` and never a doubled quote. In single quotes, a doubled quote stands for one.
fn unquote(text: &str) -> Option<String> {
    if let Some(inner) = text.strip_prefix('"') {
        return crate::planner::unescape_member(inner.strip_suffix('"')?);
    }
    let quote = text.chars().next().filter(|c| *c == '\'')?;
    let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == quote && chars.next_if_eq(&quote).is_none() {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

/// The domain of `parameter` in `model`, read with its type; `None` when it has no record, its
/// type has no plan type or a bound or member cannot be read.
pub(crate) fn parameter_domain(
    model: &SemanticModel,
    parameter: &NodeId,
) -> Option<ParameterDomain> {
    if is_clock(parameter) {
        return Some(ParameterDomain::Any);
    }
    let info = model.parameter(parameter)?;
    let t = info.datatype.as_ref().and_then(scalar_type)?;
    domain(info, t)
}

/// The domain of a parameter of type `t`. A list or range read from a field when the workbook
/// opens (`parameter:fieldDomain`) is the members or bounds the document saved from that field,
/// with the saved value added to a list that lacks it (the control holds it), or any value of
/// the type when the document saved none; a list with no members and no field is its value
/// alone, the only one Tableau offers (`parameter:emptyList`).
fn domain(info: &ParameterInfo, t: ScalarType) -> Option<ParameterDomain> {
    if info.domain_field.is_some() {
        return Some(field_domain(info, t).unwrap_or(ParameterDomain::Any));
    }
    written_domain(info, t)
}

/// The domain the document saved for a parameter whose list or range is read from a field: its
/// members, with the saved value added when they lack it, or its bounds; `None` when it saved
/// none of them or one cannot be read.
fn field_domain(info: &ParameterInfo, t: ScalarType) -> Option<ParameterDomain> {
    let held = match info.domain_type {
        Some(ParamDomainType::List) => !info.members.is_empty(),
        Some(ParamDomainType::Range) => info
            .range
            .as_ref()
            .is_some_and(|r| r.min.is_some() || r.max.is_some()),
        _ => false,
    };
    if !held {
        return None;
    }
    let mut domain = written_domain(info, t)?;
    let saved = info.value.as_deref().and_then(|v| parse_value(v, t));
    if let Some(saved) = saved
        && outside(&domain, &saved)
    {
        match &mut domain {
            ParameterDomain::List { values } => values.push(saved),
            _ => return None,
        }
    }
    Some(domain)
}

/// The domain as the document writes it.
fn written_domain(info: &ParameterInfo, t: ScalarType) -> Option<ParameterDomain> {
    match &info.domain_type {
        None | Some(ParamDomainType::All) => Some(ParameterDomain::Any),
        Some(ParamDomainType::List) if info.members.is_empty() => {
            let value = parse_value(info.value.as_deref()?, t)?;
            Some(ParameterDomain::List {
                values: vec![value],
            })
        }
        Some(ParamDomainType::List) => {
            let values = info
                .members
                .iter()
                .map(|m| parse_value(m, t))
                .collect::<Option<Vec<_>>>()?;
            Some(ParameterDomain::List { values })
        }
        Some(ParamDomainType::Range) => {
            let range = info.range.as_ref();
            let bound = |b: Option<&String>| -> Option<Option<Literal>> {
                b.map_or(Some(None), |text| parse_value(text, t).map(Some))
            };
            let min = bound(range.and_then(|r| r.min.as_ref()))?;
            let max = bound(range.and_then(|r| r.max.as_ref()))?;
            let step_type = if t == ScalarType::Real {
                ScalarType::Real
            } else {
                ScalarType::Integer
            };
            let step = match range.and_then(|r| r.granularity.as_ref()) {
                None => None,
                Some(text) => Some(parse_value(text, step_type)?),
            };
            Some(ParameterDomain::Range { min, max, step })
        }
        Some(ParamDomainType::Unknown(_)) => None,
    }
}

/// Whether `value` is certainly outside `domain`: unequal to every member of a list, or beyond
/// a bound of a range. A comparison the planner cannot decide (text equal ignoring case, values
/// of two types) counts as inside.
fn outside(domain: &ParameterDomain, value: &Literal) -> bool {
    let holds =
        |op, l: &Literal, r: &Literal| compare(op, l, r) == Some(Literal::Boolean { value: true });
    match domain {
        ParameterDomain::Any => false,
        ParameterDomain::List { values } => values.iter().all(|v| {
            compare(BinaryOperator::Eq, value, v) == Some(Literal::Boolean { value: false })
        }),
        ParameterDomain::Range { min, max, .. } => {
            min.as_ref()
                .is_some_and(|m| holds(BinaryOperator::Lt, value, m))
                || max
                    .as_ref()
                    .is_some_and(|m| holds(BinaryOperator::Gt, value, m))
        }
    }
}

/// What `info`'s saved document does not hold of its domain or value, and what the plan writes
/// instead, sorted by construct. `opened` says the plan has a query for the value Tableau opens
/// the parameter on ([`rfm_ir::plan::OpeningQuery`]).
pub(crate) fn unread(info: &ParameterInfo, opened: bool) -> Vec<Unread> {
    let mut out = Vec::new();
    let what = match info.domain_type {
        Some(ParamDomainType::Range) => "range's bounds",
        _ => "list",
    };
    if let Some(field) = &info.domain_field {
        let saved = info
            .datatype
            .as_ref()
            .and_then(scalar_type)
            .and_then(|t| field_domain(info, t));
        let instead = if saved.is_some() {
            format!(
                "the domain is written as the {what} the document saved from it, which is \
                 Tableau's while the data is unchanged"
            )
        } else {
            "the document holds none of them, so the domain is written as any value of its type"
                .to_owned()
        };
        out.push(Unread {
            construct: b::PARAMETER.member("fieldDomain").name().to_owned(),
            field: Some(field.to_xml()),
            message: format!(
                "the parameter's {what} is read from the values of {} when the workbook opens; \
                 {instead}",
                field.to_xml()
            ),
        });
    } else if info.domain_type == Some(ParamDomainType::List) && info.members.is_empty() {
        out.push(Unread {
            construct: b::PARAMETER.member("emptyList").name().to_owned(),
            field: None,
            message: "the parameter's list has no members, so Tableau offers no value but the \
                      saved one; the domain is written as that value alone"
                .to_owned(),
        });
    }
    if let Some(field) = &info.value_field {
        out.push(Unread {
            construct: b::PARAMETER.member("fieldDefault").name().to_owned(),
            field: Some(field.to_xml()),
            message: if opened {
                opened_message(&field.to_xml())
            } else {
                field_default_message(&field.to_xml())
            },
        });
    }
    out.sort_by(|a, b| a.construct.cmp(&b.construct));
    out
}

/// Why a parameter whose value Tableau reads from `field` when the workbook opens
/// (`parameter:fieldDefault`) blocks every worksheet that reads it, when the plan has no query
/// that reads that value ([`opening_field`]): the value saved need not be the one Tableau opens
/// on, and the document does not hold that one.
pub(crate) fn field_default_message(field: &str) -> String {
    format!(
        "the parameter opens on the value of {field} when the workbook opens, which the document \
         does not hold; the value saved can be another, so a plan under the saved state is not \
         known to be Tableau's, and every worksheet that reads the parameter is blocked"
    )
}

/// The note of a parameter the app opens on the value of the query that reads it from `field`
/// ([`rfm_ir::plan::OpeningQuery`]).
fn opened_message(field: &str) -> String {
    format!(
        "the parameter opens on the value of {field} when the workbook opens, which the document \
         does not hold; the app opens it on the value its opening query reads from the model, \
         and the plan is made under the value given (the saved one unless the state gives \
         Tableau's)"
    )
}

/// The field whose value a parameter opens on (`default-value-field`), when the plan can read
/// that value with a query of one row: a resolved calculation of one data source that is a
/// FIXED with no dimension or a level-of-detail expression of the whole table (`{MAX([d])}`),
/// or a constant, and that reads no parameter, no clock and no viewer. Otherwise why not, in
/// words; the parameter's readers are then blocked (`parameter:fieldDefault`).
///
/// # Errors
///
/// Why the value cannot be read with such a query.
pub(crate) fn opening_field<'m>(
    model: &'m SemanticModel,
    info: &ParameterInfo,
) -> Result<&'m Field, &'static str> {
    let Some(source) = &info.value_field else {
        return Err("the parameter does not open on a field");
    };
    let field = model
        .fields
        .iter()
        .find(|f| Some(&f.datasource) == source.datasource.as_ref() && f.name == source.name)
        .ok_or("the field does not resolve")?;
    let calc = field.calc.as_ref().ok_or(
        "the field is not a calculation; a query of one row for a column's value is not \
         established",
    )?;
    if calc.status != CalcStatus::Resolved {
        return Err("the field's calculation is not resolved");
    }
    if !calc.volatility.is_static() || !calc.dependencies.transitive.parameters.is_empty() {
        return Err(
            "the field reads a parameter, the clock or the viewer, so its value when the \
             workbook opens is not the model's",
        );
    }
    let expr = calc
        .expr
        .as_ref()
        .ok_or("the field's calculation has no syntax tree")?;
    let whole_table = match strip_parens(expr) {
        Expr::Lod(lod) => {
            matches!(lod.kind, LodKind::Fixed | LodKind::Table) && lod.dimensions.is_empty()
        }
        _ => calc.references.is_empty() && calc.functions.is_empty(),
    };
    if !whole_table {
        return Err(
            "the field is not a FIXED with no dimension, a level-of-detail expression of the \
             whole table or a constant; an aggregate or a row-level value is not read by a \
             query of one row",
        );
    }
    if calc.lod.depth > 1 && !nested_whole_table(calc, expr) {
        return Err(
            "the field nests a level-of-detail expression in another other than as MIN, MAX or \
             ATTR of a value of FIXED expressions with no dimension; an opening query of it is \
             not planned (nestedLod)",
        );
    }
    Ok(field)
}

/// Whether a field that nests level-of-detail expressions is one whose opening query can read
/// it (`docs/spikes/parameters.md`, "The opening value"): every level-of-detail expression in
/// it is a FIXED or table-scoped one with no dimension, and the outer one's body is `MIN`,
/// `MAX` or `ATTR` of one argument. The planner checks the argument further (that it is one value over
/// the whole table), through referenced calculations too.
fn nested_whole_table(calc: &rfm_ir::semantic::Calc, expr: &Expr) -> bool {
    fn whole_table(e: &Expr) -> bool {
        let here = match e {
            Expr::Lod(lod) => {
                matches!(lod.kind, LodKind::Fixed | LodKind::Table) && lod.dimensions.is_empty()
            }
            _ => true,
        };
        here && e.children().into_iter().all(whole_table)
    }
    if !calc
        .lod
        .kinds
        .iter()
        .all(|k| matches!(k, LodKind::Fixed | LodKind::Table))
    {
        return false;
    }
    let Expr::Lod(lod) = strip_parens(expr) else {
        return false;
    };
    let extreme = match strip_parens(&lod.body) {
        Expr::Call(call) => {
            call.args.len() == 1
                && call.function.as_ref().is_some_and(|f| {
                    f.aggregate && matches!(f.name.as_str(), "MIN" | "MAX" | "ATTR")
                })
        }
        _ => false,
    };
    extreme && whole_table(expr)
}

/// The note for a saved value outside its own domain (`parameter:default`): every worksheet
/// that reads the value is blocked by the same construct, and the app's control for it is a
/// placeholder that says why.
pub(crate) fn refused_default(domain: &ParameterDomain, value: &Literal) -> Option<Unread> {
    outside(domain, value).then(|| Unread {
        construct: b::PARAMETER.member("default").name().to_owned(),
        field: None,
        message: "the parameter's saved value is not in its domain (a list's member or within \
                  its range's bounds), so no control state of the app holds it"
            .to_owned(),
    })
}

/// How many values a domain has, when it is a list, a bounded numeric range with a step, or
/// any value of a boolean.
fn domain_size(domain: &ParameterDomain, t: ScalarType) -> Option<u64> {
    match domain {
        ParameterDomain::Any => (t == ScalarType::Boolean).then_some(2),
        ParameterDomain::List { values } => u64::try_from(values.len()).ok(),
        ParameterDomain::Range {
            min: Some(min),
            max: Some(max),
            step: Some(step),
        } => match (min, max, step) {
            (
                Literal::Integer { value: lo },
                Literal::Integer { value: hi },
                Literal::Integer { value: s },
            ) if *s > 0 && hi >= lo => {
                let span = u64::try_from(hi.checked_sub(*lo)?).ok()?;
                Some(span / u64::try_from(*s).ok()? + 1)
            }
            (
                Literal::Real { value: lo },
                Literal::Real { value: hi },
                Literal::Real { value: s },
            ) => {
                let (lo, hi, s) = (real(lo)?, real(hi)?, real(s)?);
                if s <= 0.0 || hi < lo {
                    return None;
                }
                let n = ((hi - lo) / s).floor() + 1.0;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked: finite, positive and small"
                )]
                (n.is_finite() && n < 1.0e9).then_some(n as u64)
            }
            _ => None,
        },
        ParameterDomain::Range { .. } => None,
    }
}

/// For the deliberate violation of P1: the first value of the domain other than the state's
/// (a list's members in order, a range's bounds), as Tableau literal text.
fn other_value(info: &ParameterInfo, t: ScalarType) -> Option<String> {
    let current = info.value.as_deref().and_then(|v| parse_value(v, t));
    let mut candidates: Vec<String> = info.members.clone();
    if let Some(r) = &info.range {
        candidates.extend(r.min.iter().cloned());
        candidates.extend(r.max.iter().cloned());
    }
    if t == ScalarType::Boolean {
        candidates.extend(["true".to_owned(), "false".to_owned()]);
    }
    candidates
        .into_iter()
        .find(|c| parse_value(c, t).is_some_and(|v| Some(&v) != current.as_ref()))
        .or_else(|| match current.as_ref()? {
            // An open numeric domain: the next number.
            Literal::Integer { value } => value.checked_add(1).map(|v| v.to_string()),
            Literal::Real { value } => value
                .parse::<f64>()
                .ok()
                .map(|v| crate::literal::format_real(v + 1.0)),
            _ => None,
        })
        .or_else(|| info.value.clone())
}

/// A value as a column name spells it: short plain text as is; text that is long or holds a
/// character [`label_safe`] removes is cut, cleaned and followed by a hash of the value, so
/// that two values never share a name.
fn suffix_value(value: &Literal) -> String {
    let text = match value {
        Literal::Null => "null".to_owned(),
        Literal::Boolean { value } => value.to_string(),
        Literal::Integer { value } => value.to_string(),
        Literal::Real { value }
        | Literal::String { value }
        | Literal::Date { value }
        | Literal::DateTime { value } => value.clone(),
    };
    let safe = label_safe(&text);
    let long = text.chars().count() > MAX_SUFFIX_VALUE;
    if !long && safe == text {
        return text;
    }
    let head: String = safe.chars().take(MAX_SUFFIX_VALUE).collect();
    let cut = if long { "…" } else { "" };
    format!("{head}{cut} {:08x}", fnv1a(text.as_bytes()))
}

/// Text for a model column's name without quotes, brackets, backticks or control characters:
/// a parameter's caption and a string parameter's value are untrusted text, and a name
/// should not need escaping wherever it is written.
fn label_safe(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\'' | '`' | '[' | ']'))
        .collect()
}

/// The 32-bit FNV-1a hash: stable across platforms and releases.
fn fnv1a(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in bytes {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// The value of an expression made only of literals, parameters, comparisons and logic, when
/// the planner can evaluate it exactly; `None` otherwise (the expression is then left to the
/// engine).
pub(crate) fn eval_const(e: &TypedExpr) -> Option<Literal> {
    match &e.node {
        ExprNode::Literal { value } | ExprNode::Parameter { value, .. } => Some(value.clone()),
        ExprNode::Unary { op, operand } => {
            let v = eval_const(operand)?;
            match (op, v) {
                (_, Literal::Null) => Some(Literal::Null),
                (UnaryOperator::Not, Literal::Boolean { value }) => {
                    Some(Literal::Boolean { value: !value })
                }
                (UnaryOperator::Neg, Literal::Integer { value }) => Some(Literal::Integer {
                    value: value.checked_neg()?,
                }),
                _ => None,
            }
        }
        ExprNode::Binary { op, left, right } => {
            let (l, r) = (eval_const(left)?, eval_const(right)?);
            match op {
                BinaryOperator::And | BinaryOperator::Or => logic(*op, &l, &r),
                _ => compare(*op, &l, &r),
            }
        }
        ExprNode::Call { function, args } if is_date_fold(*function) => {
            let values = args.iter().map(eval_const).collect::<Option<Vec<_>>>()?;
            if values.contains(&Literal::Null) {
                return Some(Literal::Null);
            }
            fold_date(*function, &values)
        }
        _ => None,
    }
}

/// Whether [`fold_date`] can evaluate `function`: the date functions whose value does not
/// depend on the data source's date settings (no week, no fiscal year), and the truncations
/// to a week and to a fiscal year or quarter, which carry their settings.
fn is_date_fold(function: ScalarFunction) -> bool {
    match function {
        ScalarFunction::DatePart { part } => {
            !matches!(part, DatePart::Week | DatePart::Weekday | DatePart::Mdy)
        }
        ScalarFunction::DateTrunc { part } => !matches!(
            part,
            DatePart::Week | DatePart::Weekday | DatePart::My | DatePart::Mdy
        ),
        ScalarFunction::WeekTrunc { .. } => true,
        ScalarFunction::FiscalDateTrunc { part, .. } => {
            matches!(part, DatePart::Year | DatePart::Quarter)
        }
        ScalarFunction::DateAdd { part } => matches!(
            part,
            DatePart::Year | DatePart::Quarter | DatePart::Month | DatePart::Week | DatePart::Day
        ),
        _ => false,
    }
}

/// A date function of constants, computed as both emitters compute it (the rows `DATEPART`,
/// `DATETRUNC` and `DATEADD` of the function table): so that a condition on the clock, such as
/// `YEAR([d]) = YEAR(TODAY())`, is a comparison with a literal. `None` when the planner leaves
/// it to the engine: a time part of a date, a date outside years 1 to 9999.
fn fold_date(function: ScalarFunction, args: &[Literal]) -> Option<Literal> {
    let at = |d: &Literal, (y, m, day): (i64, i64, i64), clock: Option<&str>| {
        if !(1..=9999).contains(&y) {
            return None;
        }
        let ymd = format!("{y:04}-{m:02}-{day:02}");
        Some(match d {
            Literal::Date { .. } => Literal::Date { value: ymd },
            _ => Literal::DateTime {
                value: format!("{ymd}T{}", clock.unwrap_or("00:00:00")),
            },
        })
    };
    match (function, args) {
        (ScalarFunction::DatePart { part }, [d]) => {
            let (y, m, day, clock) = instant(d)?;
            let value = match part {
                DatePart::Year => y,
                DatePart::Quarter => (m - 1) / 3 + 1,
                DatePart::Month => m,
                DatePart::My => y * 100 + m,
                DatePart::Day => day,
                DatePart::Hour | DatePart::Minute | DatePart::Second => {
                    let (h, mi, s) = time(clock?)?;
                    i64::from(match part {
                        DatePart::Hour => h,
                        DatePart::Minute => mi,
                        _ => s,
                    })
                }
                _ => return None,
            };
            Some(Literal::Integer { value })
        }
        (ScalarFunction::DateTrunc { part }, [d]) => {
            let (y, m, day, clock) = instant(d)?;
            let ymd = match part {
                DatePart::Year => (y, 1, 1),
                DatePart::Quarter => (y, (m - 1) / 3 * 3 + 1, 1),
                DatePart::Month => (y, m, 1),
                DatePart::Day => (y, m, day),
                DatePart::Hour | DatePart::Minute | DatePart::Second => {
                    let (h, mi, s) = time(clock?)?;
                    let t = match part {
                        DatePart::Hour => format!("{h:02}:00:00"),
                        DatePart::Minute => format!("{h:02}:{mi:02}:00"),
                        _ => format!("{h:02}:{mi:02}:{s:02}"),
                    };
                    return at(d, (y, m, day), Some(&t));
                }
                _ => return None,
            };
            at(d, ymd, None)
        }
        // The latest `start` day on or before the date; 1970-01-01 was a Thursday.
        (ScalarFunction::WeekTrunc { start }, [d]) => {
            let (y, m, day, _) = instant(d)?;
            let n = days_from_civil(y, u32::try_from(m).ok()?, u32::try_from(day).ok()?);
            let back = (n + 4 - i64::from(start.number() - 1)).rem_euclid(7);
            at(d, civil_from_days(n - back), None)
        }
        // The first day of the fiscal year or quarter: the latest month `start` (or a month a
        // multiple of 3 from it) on or before the date's month.
        (ScalarFunction::FiscalDateTrunc { part, start }, [d]) => {
            let (y, m, _, _) = instant(d)?;
            let span = if part == DatePart::Year { 12 } else { 3 };
            let back = (m - i64::from(start)).rem_euclid(span);
            let index = y * 12 + (m - 1) - back;
            at(d, (index.div_euclid(12), index.rem_euclid(12) + 1, 1), None)
        }
        (ScalarFunction::DateAdd { part }, [Literal::Integer { value: n }, d]) => {
            let (y, m, day, clock) = instant(d)?;
            let months = match part {
                DatePart::Year => n.checked_mul(12)?,
                DatePart::Quarter => n.checked_mul(3)?,
                DatePart::Month => *n,
                DatePart::Week | DatePart::Day => {
                    let days = if part == DatePart::Week {
                        n.checked_mul(7)?
                    } else {
                        *n
                    };
                    let from = days_from_civil(y, u32::try_from(m).ok()?, u32::try_from(day).ok()?);
                    return at(d, civil_from_days(from.checked_add(days)?), clock);
                }
                _ => return None,
            };
            // EDATE and add_months: the same day of the target month, or its last day.
            let index = y.checked_mul(12)?.checked_add(m - 1)?.checked_add(months)?;
            let (ty, tm) = (index.div_euclid(12), index.rem_euclid(12) + 1);
            let last = (1..=31)
                .rev()
                .find(|d| date(&format!("{ty:04}-{tm:02}-{d:02}")).is_some())?;
            at(d, (ty, tm, day.min(last)), clock)
        }
        _ => None,
    }
}

/// The year, month, day and time (`HH:MM:SS`, for a date-time) of a date or date-time literal.
fn instant(d: &Literal) -> Option<(i64, i64, i64, Option<&str>)> {
    let (ymd, clock) = match d {
        Literal::Date { value } => (value.as_str(), None),
        Literal::DateTime { value } => {
            let (ymd, clock) = value.split_once('T')?;
            (ymd, Some(clock))
        }
        _ => return None,
    };
    let (y, m, day) = date(ymd)?;
    Some((i64::from(y), i64::from(m), i64::from(day), clock))
}

/// `f(clock) op k`, with `f` a step function of a reading of the clock that never decreases
/// (`YEAR`, `DATETRUNC` to a year, quarter, month or day) and `k` a constant free of inputs, as
/// comparisons of the reading itself, so that a module enumerates the readings by them as it
/// does an open parameter's (`planner/variants.rs`): with `lo` the first reading at which `f`
/// reaches `k` and `hi` the first at which it passes `k`, `f(c) >= k` is `c >= lo`,
/// `f(c) > k` is `c >= hi`, `f(c) = k` is both `c >= lo` and `c < hi`. `None` for any other
/// condition, which stays opaque: a part that does not grow with the date (`MONTH`, `DAY`,
/// `WEEKDAY`), a parameter (the same rule would hold; not needed yet), a bound outside years 1
/// to 9999.
fn clock_steps(op: BinaryOperator, f: &TypedExpr, k: &TypedExpr) -> Option<Vec<Fold>> {
    let ExprNode::Call { function, args } = &f.node else {
        return None;
    };
    let [arg] = args.as_slice() else {
        return None;
    };
    let ExprNode::Parameter { parameter, value } = &arg.node else {
        return None;
    };
    if !is_clock(parameter) || !parameters_in(k).is_empty() {
        return None;
    }
    let k = eval_const(k)?;
    let midnight = |day: String| match value {
        Literal::Date { .. } => Literal::Date { value: day },
        _ => Literal::DateTime {
            value: format!("{day}T00:00:00"),
        },
    };
    let (lo, hi) = match *function {
        ScalarFunction::DatePart {
            part: DatePart::Year,
        } => {
            let Literal::Integer { value: y } = k else {
                return None;
            };
            if !(1..=9998).contains(&y) {
                return None;
            }
            (
                midnight(format!("{y:04}-01-01")),
                midnight(format!("{:04}-01-01", y + 1)),
            )
        }
        ScalarFunction::DateTrunc {
            part: part @ (DatePart::Year | DatePart::Quarter | DatePart::Month | DatePart::Day),
        } => {
            if std::mem::discriminant(&k) != std::mem::discriminant(value) {
                return None;
            }
            let start = fold_date(ScalarFunction::DateTrunc { part }, std::slice::from_ref(&k))?;
            let next = fold_date(
                ScalarFunction::DateAdd { part },
                &[Literal::Integer { value: 1 }, start.clone()],
            )?;
            (if start == k { k } else { next.clone() }, next)
        }
        _ => return None,
    };
    let fold = |op, value| Fold::Compare {
        parameter: parameter.clone(),
        op,
        value,
    };
    Some(match op {
        BinaryOperator::Eq | BinaryOperator::Ne => {
            vec![fold(BinaryOperator::Ge, lo), fold(BinaryOperator::Lt, hi)]
        }
        BinaryOperator::Lt => vec![fold(BinaryOperator::Lt, lo)],
        BinaryOperator::Le => vec![fold(BinaryOperator::Lt, hi)],
        BinaryOperator::Gt => vec![fold(BinaryOperator::Ge, hi)],
        BinaryOperator::Ge => vec![fold(BinaryOperator::Ge, lo)],
        _ => return None,
    })
}

/// Three-valued `AND` and `OR`.
fn logic(op: BinaryOperator, l: &Literal, r: &Literal) -> Option<Literal> {
    let truth = |v: &Literal| match v {
        Literal::Boolean { value } => Some(Some(*value)),
        Literal::Null => Some(None),
        _ => None,
    };
    let (l, r) = (truth(l)?, truth(r)?);
    let out = if op == BinaryOperator::And {
        match (l, r) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        }
    } else {
        match (l, r) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        }
    };
    Some(out.map_or(Literal::Null, |value| Literal::Boolean { value }))
}

/// A comparison of two constants. Text is compared only for equality, and only when the
/// answer does not depend on case: equal bytes are equal, and values that differ even ignoring
/// case are unequal; values equal only ignoring case are left unevaluated.
pub(crate) fn compare(op: BinaryOperator, l: &Literal, r: &Literal) -> Option<Literal> {
    if matches!(l, Literal::Null) || matches!(r, Literal::Null) {
        return Some(Literal::Null);
    }
    let ordering = match (l, r) {
        (Literal::Integer { value: a }, Literal::Integer { value: b }) => a.cmp(b),
        (
            Literal::Integer { .. } | Literal::Real { .. },
            Literal::Integer { .. } | Literal::Real { .. },
        ) => number(l)?.partial_cmp(&number(r)?)?,
        (Literal::Boolean { value: a }, Literal::Boolean { value: b }) => {
            if !matches!(op, BinaryOperator::Eq | BinaryOperator::Ne) {
                return None;
            }
            a.cmp(b)
        }
        (Literal::Date { value: a }, Literal::Date { value: b })
        | (Literal::DateTime { value: a }, Literal::DateTime { value: b }) => a.cmp(b),
        (Literal::String { value: a }, Literal::String { value: b }) => {
            if !matches!(op, BinaryOperator::Eq | BinaryOperator::Ne) {
                return None;
            }
            if a == b {
                Ordering::Equal
            } else if a.to_lowercase() == b.to_lowercase() {
                return None;
            } else {
                Ordering::Less
            }
        }
        _ => return None,
    };
    let value = match op {
        BinaryOperator::Eq => ordering == Ordering::Equal,
        BinaryOperator::Ne => ordering != Ordering::Equal,
        BinaryOperator::Lt => ordering == Ordering::Less,
        BinaryOperator::Le => ordering != Ordering::Greater,
        BinaryOperator::Gt => ordering == Ordering::Greater,
        BinaryOperator::Ge => ordering != Ordering::Less,
        _ => return None,
    };
    Some(Literal::Boolean { value })
}

fn number(v: &Literal) -> Option<f64> {
    match v {
        #[expect(
            clippy::cast_precision_loss,
            reason = "Tableau compares numbers as reals"
        )]
        Literal::Integer { value } => Some(*value as f64),
        Literal::Real { value } => real(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_year_folding_keeps_the_year_and_month_but_not_the_day_or_time() {
        let function = ScalarFunction::DatePart { part: DatePart::My };
        let fold = |value| {
            eval_const(&super::super::types::call_node(
                ScalarType::Integer,
                true,
                function,
                vec![typed(
                    ScalarType::DateTime,
                    true,
                    ExprNode::Literal { value },
                )],
            ))
        };
        for (raw, expected) in [
            ("2197-12-01T00:00:00", 219712),
            ("2197-12-31T23:59:59", 219712),
            ("2198-01-01T00:00:00", 219801),
        ] {
            assert_eq!(
                fold(Literal::DateTime {
                    value: raw.to_owned()
                }),
                Some(Literal::Integer { value: expected }),
            );
        }
        assert_eq!(fold(Literal::Null), Some(Literal::Null));
    }

    #[test]
    fn values_are_read_by_type() {
        let s = |v: &str| parse_value(v, ScalarType::String);
        // As the workbook writes a string parameter: escapes by a backslash, as a filter member.
        assert_eq!(
            s(r#""a \"b\" ]c -134\% \#1 \\""#),
            Some(Literal::String {
                value: r#"a "b" ]c -134% #1 \"#.to_owned()
            })
        );
        assert_eq!(s(r#""a ""b""""#), None);
        assert_eq!(s(r#""a\nb""#), None);
        assert_eq!(s(r#""a\""#), None);
        assert_eq!(
            s("'it''s'"),
            Some(Literal::String {
                value: "it's".to_owned()
            })
        );
        assert_eq!(s("\"a\"b\""), None);
        assert_eq!(s("bare"), None);
        assert_eq!(
            parse_value("5.0", ScalarType::Integer),
            Some(Literal::Integer { value: 5 })
        );
        assert_eq!(parse_value("5.5", ScalarType::Integer), None);
        assert_eq!(
            parse_value("-0.25", ScalarType::Real),
            Some(Literal::Real {
                value: "-0.25".to_owned()
            })
        );
        assert_eq!(
            parse_value("5", ScalarType::Real),
            Some(Literal::Real {
                value: "5.0".to_owned()
            })
        );
        assert_eq!(parse_value("nan", ScalarType::Real), None);
        // Tableau saves a real parameter's value and members with a bare point.
        let r = |v: &str| {
            Some(Literal::Real {
                value: v.to_owned(),
            })
        };
        assert_eq!(parse_value("1000000.", ScalarType::Real), r("1000000.0"));
        assert_eq!(parse_value("-.5", ScalarType::Real), r("-0.5"));
        assert_eq!(parse_value("2.e3", ScalarType::Real), r("2000.0"));
        assert_eq!(
            parse_value("5.", ScalarType::Integer),
            Some(Literal::Integer { value: 5 })
        );
        for bad in [".", "-", "+-5", "5..", "1,5", "5.e"] {
            assert_eq!(parse_value(bad, ScalarType::Real), None, "{bad}");
        }
        assert_eq!(
            parse_value("#2024-02-29#", ScalarType::Date),
            Some(Literal::Date {
                value: "2024-02-29".to_owned()
            })
        );
        assert_eq!(parse_value("#2023-02-29#", ScalarType::Date), None);
        assert_eq!(
            parse_value("#2024-01-02 03:04:05#", ScalarType::DateTime),
            Some(Literal::DateTime {
                value: "2024-01-02T03:04:05".to_owned()
            })
        );
        assert_eq!(
            parse_value("TRUE", ScalarType::Boolean),
            Some(Literal::Boolean { value: true })
        );
    }

    #[test]
    fn text_compares_only_when_case_cannot_matter() {
        let t = |v: &str| Literal::String {
            value: v.to_owned(),
        };
        let yes = Some(Literal::Boolean { value: true });
        let no = Some(Literal::Boolean { value: false });
        assert_eq!(compare(BinaryOperator::Eq, &t("a"), &t("a")), yes);
        assert_eq!(compare(BinaryOperator::Eq, &t("a"), &t("b")), no);
        assert_eq!(compare(BinaryOperator::Ne, &t("a"), &t("b")), yes);
        assert_eq!(compare(BinaryOperator::Eq, &t("a"), &t("A")), None);
        assert_eq!(compare(BinaryOperator::Lt, &t("a"), &t("b")), None);
        assert_eq!(
            compare(BinaryOperator::Eq, &Literal::Null, &t("a")),
            Some(Literal::Null)
        );
    }

    #[test]
    fn numbers_compare_across_integer_and_real() {
        let i = Literal::Integer { value: 2 };
        let r = Literal::Real {
            value: "2.0".to_owned(),
        };
        assert_eq!(
            compare(BinaryOperator::Eq, &i, &r),
            Some(Literal::Boolean { value: true })
        );
        assert_eq!(
            compare(BinaryOperator::Lt, &i, &Literal::Integer { value: 3 }),
            Some(Literal::Boolean { value: true })
        );
    }

    #[test]
    fn long_suffix_values_are_cut_and_hashed() {
        let long = Literal::String {
            value: "x".repeat(40),
        };
        let s = suffix_value(&long);
        assert!(s.starts_with(&"x".repeat(32)));
        assert_ne!(
            s,
            suffix_value(&Literal::String {
                value: "x".repeat(41)
            })
        );
    }

    #[test]
    fn hostile_suffix_values_are_cleaned_and_hashed() {
        let hostile = Literal::String {
            value: "a\"b]'); x\n`y".to_owned(),
        };
        let s = suffix_value(&hostile);
        assert!(s.starts_with("ab); xy "), "{s}");
        assert!(!s.contains(['"', '\'', '`', '[', ']', '\n']), "{s}");
        assert_ne!(
            s,
            suffix_value(&Literal::String {
                value: "ab); xy".to_owned()
            })
        );
    }

    #[test]
    fn domain_sizes() {
        let int = |value| Literal::Integer { value };
        let range = ParameterDomain::Range {
            min: Some(int(5)),
            max: Some(int(20)),
            step: Some(int(5)),
        };
        assert_eq!(domain_size(&range, ScalarType::Integer), Some(4));
        assert_eq!(
            domain_size(&ParameterDomain::Any, ScalarType::Boolean),
            Some(2)
        );
        assert_eq!(domain_size(&ParameterDomain::Any, ScalarType::String), None);
    }
}
