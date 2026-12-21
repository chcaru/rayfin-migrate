//! Lowering of Tableau calculations to the plan's typed, engine-neutral expressions.
//!
//! Two modes. *Row* mode yields a row-level expression over staged columns
//! ([`ExprNode::Source`]): row-level calculations are inlined, and a static FIXED expression
//! becomes window aggregates ([`ExprNode::Window`]) partitioned by its dimensions, because the
//! data alone determines it. *Aggregate* mode yields an expression over aggregates
//! ([`ExprNode::Aggregate`]) of row-level expressions; an aggregate whose argument is exactly a
//! level-of-detail expression becomes an aggregate of [`ExprNode::Lod`] and the expression is
//! recorded as a [`LodRequest`], to be placed at its own grain by the planner.
//!
//! Every construct without a verified mapping (see [`crate::functions`]) is reported as a
//! [`Blocker`] named by the registry ([`crate::blockers`]); lowering continues past a blocker
//! so that one pass reports them all.
//!
//! | Module | Owns |
//! |---|---|
//! | this one | the lowering state, fields, references, literals; dispatch over the syntax tree |
//! | `types` | node constructors and type rules: aggregate result types, coercion |
//! | `operators` | unary and binary operators, `IN` lists, `IF`, `CASE` and their typing |
//! | `calls` | the function rules: one entry per Tableau function the translator lowers |
//! | `lod` | level-of-detail expressions: requests, dimensions, FIXED windows |
//! | `sets` | sets saved as lists of members: membership, `IN` a set |
//! | `groups` | groups of members and numeric bins of one field |

mod calls;
mod groups;
mod lod;
mod operators;
mod params;
mod sets;
mod statistics;
mod table_calcs;
mod types;

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::calc::{Expr, LodKind, NumberKind};
use rfm_ir::plan::{
    Blocker, Branch, ExprNode, Literal, ScalarFunction, ScalarType, TypedExpr, UnaryOperator,
};
use rfm_ir::semantic::{
    AggregateFunction, Calc, CalcLevel, CalcStatus, DatePart, ExprLevel, Field, FieldKind,
    SemanticModel,
};

use crate::Deviation;
use crate::blockers::{self as b, Raise};
use crate::literal::format_real;
use crate::names::SourceBinding;
use types::{call_node, literal};

pub use calls::{Support, support};
pub(crate) use lod::{exact_lod, to_window};
pub(crate) use params::{
    Fold, MAX_COLUMN_VALUES, Mark, ParameterUses, QueryTimeTest, clock_id, compare, eval_const,
    extreme_over_one_column, field_default_message, input_family, is_clock, is_constant,
    literal_zero, opening_field, parameter_domain, parameters_in, parse_value,
    query_time_aggregate, query_time_parts, query_time_sum_zero, refused_default, scalar_type,
    unread,
};
pub(crate) use table_calcs::{TableCalcRequest, order_dependent, position_dependent, request_cell};
pub(crate) use types::{DateSettings, aggregate_node, date_node, typed};
const MAX_DEPTH: usize = 64;

/// A level-of-detail expression met in aggregate mode, as the argument of an aggregate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LodRequest {
    /// The calculated field holding the expression (or holding the calculation it is inlined
    /// in).
    pub calc: NodeId,
    /// A readable base name.
    pub label: String,
    /// The kind.
    pub kind: LodKind,
    /// The dimensions: the field (none for a dimension that is an expression) and its row-level
    /// expression.
    pub dimensions: Vec<(Option<NodeId>, TypedExpr)>,
    /// The body, in aggregate mode.
    pub body: TypedExpr,
    /// The value's type (the body's).
    pub value_type: ScalarType,
    /// The name without the state, for a body whose parameters are only literals of the
    /// query (rule P6); `label` names the state when the body holds a parameter's value.
    pub literal_label: String,
    /// The body as lowered, where rule P6 rewrote `body` into the query-time form; the value
    /// is then computed in the query, never in a model column.
    pub lowered: Option<TypedExpr>,
}

/// A lowered expression; `untyped_null` marks a bare `NULL` literal whose type comes from its
/// context.
#[derive(Debug, Clone)]
pub(crate) struct Lowered {
    pub expr: TypedExpr,
    pub untyped_null: bool,
}

impl Lowered {
    fn typed(expr: TypedExpr) -> Self {
        Self {
            expr,
            untyped_null: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Row {
        under_aggregate: bool,
    },
    Aggregate,
    /// A table calculation: aggregates, and table-calculation functions over them.
    TableCalc,
}

enum LiveEvidence {
    HyperObserved,
    HyperAssumed,
    IcuDocumented,
}

#[derive(Clone, Copy)]
struct Scope<'a> {
    field: &'a Field,
    calc: &'a Calc,
}

/// The lowering state for one worksheet.
#[derive(Clone)]
pub(crate) struct Lowering<'a> {
    model: &'a SemanticModel,
    binding: &'a SourceBinding,
    pub blockers: Vec<Blocker>,
    pub lods: Vec<LodRequest>,
    /// Static FIXED calculations lowered to windows (for the dynamic-FIXED check).
    pub fixed_windows: Vec<NodeId>,
    /// Compute FIXED windows over the whole table, ignoring their dimensions: a deliberate
    /// violation for checking the value gate.
    pub drop_fixed_partition: bool,
    /// Compute a nested FIXED value's inner window apart from the same window met elsewhere in
    /// the expression, so that the two are summed separately: a deliberate violation for
    /// checking the value gate.
    pub nested_value_recomputed: bool,
    /// A context filter removes rows in the planned state, so a table-scoped FIXED value met
    /// in a row-level expression is computed in the query (an `ExprNode::Lod` node in the
    /// expression) instead of as a window: see `planner/lod.rs`.
    pub dynamic_fixed: bool,
    /// Under [`Self::dynamic_fixed`], the rows the context filters keep, as a condition on the
    /// staged row, when every one of them is fixed in the workbook (rule L7 of
    /// `docs/spikes/data-model.md`): a FIXED value with dimensions in a row-level expression is
    /// then a window over those rows only.
    pub context_rows: Option<TypedExpr>,
    /// The data source's date settings (week date parts, fiscal year).
    pub dates: DateSettings,
    /// The parameters read, where, and what another value changes.
    pub params: ParameterUses,
    /// The physical fields read, by name: which staged tables the worksheet needs.
    pub reads: BTreeSet<String>,
    /// The sets read, for the provenance of the plan.
    pub sets: BTreeSet<NodeId>,
    /// Invert set membership: a deliberate violation for checking the value gate.
    pub invert_sets: bool,
    /// The table-calculation function calls met in table-calculation mode, in the order they
    /// can be computed (arguments first).
    pub table_calcs: Vec<TableCalcRequest>,
    /// Order true before false in MIN and MAX of a boolean: a deliberate violation for
    /// checking the value gate.
    pub reverse_boolean_order: bool,
    /// Read a group as the value it groups: a deliberate violation for checking the value gate.
    pub ignore_groups: bool,
    /// Round a bin's index up: a deliberate violation for checking the value gate.
    pub bins_round_up: bool,
    /// Change the clock used for `MAKEDATETIME` time parts: a deliberate violation for G1.
    pub make_datetime_deviation: Option<Deviation>,
    /// Change how a FIXED value nested in a row expression of another level-of-detail
    /// body, or an EXCLUDE value inside a larger expression (rule L-X), is computed: a
    /// deliberate violation for G1.
    pub nested_lod_deviation: Option<Deviation>,
    /// Generated map coordinates are looked up in the gazetteer by the planner
    /// (`planner/geocode.rs`) rather than blocking: a generated geometry met in an expression
    /// still blocks.
    pub maps: bool,
    /// Whether an aggregate of a value that reads no field is taken once per mark rather than
    /// over rows: in a data source of several logical tables (rule M3), such a value belongs
    /// to no table.
    pub constants_per_mark: bool,
    /// Lowering the field a parameter opens on, for its opening query (`planner/opening.rs`):
    /// a FIXED or table-scoped expression with no dimension whose body is `MIN`, `MAX` or
    /// `ATTR` of one value over the whole table is that value.
    pub opening: bool,
    depth: usize,
    in_lod_body: bool,
    in_lod_dimension: bool,
    outer_dimensions: Vec<TypedExpr>,
    /// Lowering the body of a FIXED or table-scoped expression that is not itself nested: a
    /// FIXED expression that is exactly an aggregate's argument there is a nested FIXED (rule
    /// L6 of `docs/spikes/data-model.md`).
    in_fixed_body: bool,
}

impl<'a> Lowering<'a> {
    pub(crate) const fn new(model: &'a SemanticModel, binding: &'a SourceBinding) -> Self {
        Self {
            model,
            binding,
            blockers: Vec::new(),
            lods: Vec::new(),
            fixed_windows: Vec::new(),
            drop_fixed_partition: false,
            nested_value_recomputed: false,
            dynamic_fixed: false,
            context_rows: None,
            dates: DateSettings::DEFAULT,
            params: ParameterUses::new(),
            reads: BTreeSet::new(),
            sets: BTreeSet::new(),
            invert_sets: false,
            table_calcs: Vec::new(),
            reverse_boolean_order: false,
            ignore_groups: false,
            bins_round_up: false,
            make_datetime_deviation: None,
            nested_lod_deviation: None,
            maps: false,
            constants_per_mark: false,
            opening: false,
            depth: 0,
            in_lod_body: false,
            in_lod_dimension: false,
            outer_dimensions: Vec::new(),
            in_fixed_body: false,
        }
    }

    /// The staged tables and columns the worksheet's data source is bound to.
    pub(crate) const fn binding(&self) -> &'a SourceBinding {
        self.binding
    }

    /// A lowering with this one's model, binding and settings (date settings, the clock, the
    /// context rows, every deliberate violation) and none of what it has recorded: another
    /// field lowered by it gives what this worksheet would ask for that field.
    pub(crate) fn sibling(&self) -> Self {
        let mut out = Self::new(self.model, self.binding);
        out.drop_fixed_partition = self.drop_fixed_partition;
        out.nested_value_recomputed = self.nested_value_recomputed;
        out.dynamic_fixed = self.dynamic_fixed;
        out.context_rows.clone_from(&self.context_rows);
        out.dates = self.dates;
        out.params.other_value = self.params.other_value;
        out.params.other_branch = self.params.other_branch;
        out.params.clock = self.params.clock;
        out.invert_sets = self.invert_sets;
        out.reverse_boolean_order = self.reverse_boolean_order;
        out.ignore_groups = self.ignore_groups;
        out.bins_round_up = self.bins_round_up;
        out.make_datetime_deviation = self.make_datetime_deviation;
        out.nested_lod_deviation = self.nested_lod_deviation;
        out.maps = self.maps;
        out.constants_per_mark = self.constants_per_mark;
        out.opening = self.opening;
        out
    }

    /// The value of every parameter of the model: with [`Lowering::settings_key`], what
    /// [`Lowering::sibling`]'s lowerings depend on beside the fields' formulas.
    pub(crate) fn state_key(&self) -> String {
        let parameters: Vec<(&NodeId, Option<&String>)> = self
            .model
            .parameters
            .iter()
            .map(|p| (&p.field, p.value.as_ref()))
            .collect();
        format!("{parameters:?}")
    }

    /// The settings [`Lowering::sibling`] copies, and the model's number of fields.
    pub(crate) fn settings_key(&self) -> String {
        format!(
            "{:?}|{:?}|{:?}|{}|{}",
            (
                (
                    self.drop_fixed_partition,
                    self.dynamic_fixed,
                    self.params.other_value,
                    self.params.other_branch,
                    self.invert_sets,
                    self.reverse_boolean_order,
                ),
                (
                    self.nested_value_recomputed,
                    self.ignore_groups,
                    self.bins_round_up,
                    (self.make_datetime_deviation, self.nested_lod_deviation),
                    self.maps,
                    self.constants_per_mark,
                    self.opening,
                ),
            ),
            self.dates,
            self.params.clock,
            self.model.fields.len(),
            self.context_rows
                .as_ref()
                .map(|e| serde_json::to_string(e).unwrap_or_default())
                .unwrap_or_default(),
        )
    }

    fn block(
        &mut self,
        raise: Raise,
        node: Option<&NodeId>,
        message: impl Into<String>,
    ) -> Option<Lowered> {
        self.blockers.push(raise.at(node, message));
        None
    }

    /// Refuses `what` on a data source Tableau does not read from a Hyper file
    /// ([`SourceBinding::reads_hyper_file`]), as the member `member` of `function`.
    fn off_hyper(
        &mut self,
        member: &str,
        node: Option<&NodeId>,
        what: &str,
        evidence: LiveEvidence,
    ) -> Option<Lowered> {
        let evidence = match evidence {
            LiveEvidence::HyperObserved => {
                "the mapping follows Hyper's results, which were not observed on such a data source"
            }
            LiveEvidence::HyperAssumed => {
                "the mapping assumes Hyper's results, which were not observed on any data source"
            }
            LiveEvidence::IcuDocumented => {
                "the mapping assumes ICU's regular expressions, as Tableau documents for its \
                 extracts; Tableau's results were not observed on any data source"
            }
        };
        self.block(
            b::FUNCTION.member(member),
            node,
            format!("{what} on a data source Tableau does not read from a Hyper file: {evidence}"),
        )
    }

    /// The date settings of a date part of `field` on a shelf: the data source's, with the
    /// field's own fiscal year start when it sets one.
    pub(crate) fn dates_of(&self, field: &Field) -> DateSettings {
        let info = self
            .model
            .datasources
            .iter()
            .find(|d| d.name == field.datasource);
        self.dates.for_field(info, &field.name)
    }

    /// The row-level value of a field.
    pub(crate) fn field_row(&mut self, field: &'a Field) -> Option<TypedExpr> {
        let lowered = self.field(
            field,
            Mode::Row {
                under_aggregate: false,
            },
        )?;
        self.settle(lowered, Some(&field.id))
    }

    /// The row-level value of `calc`, a formula that is not a field of the model (a condition
    /// filter's condition), read in the scope of `field`: what it refers to is resolved by
    /// `calc`'s own references, and a blocker is raised at `field`.
    pub(crate) fn calc_row(&mut self, field: &'a Field, calc: &'a Calc) -> Option<TypedExpr> {
        let expr = calc.expr.as_ref()?;
        let lowered = self.expr(
            expr,
            Scope { field, calc },
            Mode::Row {
                under_aggregate: false,
            },
        )?;
        self.settle(lowered, Some(&field.id))
    }

    /// The value is not `MAKEDATETIME(d, t)`: only its hour, minute and second agree, and only
    /// a time date part may read it. `None` means the shelf's field does not have this form.
    pub(crate) fn make_datetime_clock(&mut self, field: &'a Field) -> Option<Option<TypedExpr>> {
        if field.kind != FieldKind::Calculated {
            return None;
        }
        let calc = field.calc.as_ref()?;
        if calc.status != CalcStatus::Resolved || calc.level != Some(CalcLevel::RowLevel) {
            return None;
        }
        let Expr::Call(call) = calc.expr.as_ref()? else {
            return None;
        };
        let [date_arg, time_arg] = call.args.as_slice() else {
            return None;
        };
        if !call
            .function
            .as_ref()
            .is_some_and(|f| f.name == "MAKEDATETIME")
        {
            return None;
        }
        let node = Some(&field.id);
        if self.depth >= MAX_DEPTH {
            self.block(b::CALC_DEPTH.raise(), node, "calculations nest too deeply");
            return Some(None);
        }
        let scope = Scope { field, calc };
        let mode = Mode::Row {
            under_aggregate: false,
        };
        self.depth += 1;
        let d = self.expr(date_arg, scope, mode);
        let t = self.expr(time_arg, scope, mode);
        self.depth -= 1;
        let (Some(d), Some(t)) = (d, t) else {
            return Some(None);
        };
        let (Some(d), Some(t)) = (self.settle(d, node), self.settle(t, node)) else {
            return Some(None);
        };
        if d.value_type != ScalarType::Date {
            self.block(
                b::FUNCTION.member("MAKEDATETIME(date argument not a date)"),
                node,
                format!(
                    "MAKEDATETIME's first argument is a {:?}; only a date is planned: a \
                     date-time's own clock would change the time parts",
                    d.value_type
                ),
            );
            return Some(None);
        }
        if t.value_type != ScalarType::DateTime {
            self.block(
                b::FUNCTION.member("MAKEDATETIME(time argument not a date-time)"),
                node,
                format!(
                    "MAKEDATETIME's second argument is a {:?}; only a date-time is planned: \
                     Tableau reads text by locale and formats neither engine knows",
                    t.value_type
                ),
            );
            return Some(None);
        }
        let mut date_arg = date_arg;
        while let Expr::Paren(paren) = date_arg {
            date_arg = &paren.inner;
        }
        let bound_date = match (&d.node, date_arg) {
            (ExprNode::Source { .. }, Expr::Field(_) | Expr::Qualified(_)) => self
                .reference(date_arg.span(), scope)
                .filter(|f| f.kind == FieldKind::Physical)
                .and_then(|f| self.binding.fields.get(&f.name)),
            _ => None,
        };
        let null_reason = match bound_date.and_then(|c| c.null_count) {
            Some(n) if n > 0 => Some(format!(
                "the date argument holds {n} nulls; what MAKEDATETIME returns for a null date \
                 is not observed"
            )),
            None if self.binding.statistics_command.is_some()
                || (bound_date.is_none() && d.nullable) =>
            {
                Some(
                    "whether the date argument holds nulls is not known; what MAKEDATETIME \
                     returns for a null date is not observed"
                        .to_owned(),
                )
            }
            _ => None,
        };
        if let Some(reason) = null_reason {
            self.block(b::FUNCTION.member("MAKEDATETIME(null date)"), node, reason);
            return Some(None);
        }
        let then = match self.make_datetime_deviation {
            Some(Deviation::MakeDateTimeClockOfDate) => call_node(
                ScalarType::DateTime,
                d.nullable,
                ScalarFunction::ToDateTime,
                vec![d.clone()],
            ),
            Some(Deviation::MakeDateTimeHourShifted) => call_node(
                ScalarType::DateTime,
                t.nullable,
                ScalarFunction::DateAdd {
                    part: DatePart::Hour,
                },
                vec![
                    literal(ScalarType::Integer, Literal::Integer { value: 1 }).expr,
                    t,
                ],
            ),
            _ => t,
        };
        let is_null = call_node(ScalarType::Boolean, false, ScalarFunction::IsNull, vec![d]);
        let when = typed(
            ScalarType::Boolean,
            false,
            ExprNode::Unary {
                op: UnaryOperator::Not,
                operand: Box::new(is_null),
            },
        );
        Some(Some(typed(
            ScalarType::DateTime,
            true,
            ExprNode::If {
                branches: vec![Branch { when, then }],
                otherwise: None,
            },
        )))
    }

    /// The row-level value of a field that an aggregate will consume.
    pub(crate) fn field_under_aggregate(&mut self, field: &'a Field) -> Option<TypedExpr> {
        let lowered = self.field(
            field,
            Mode::Row {
                under_aggregate: true,
            },
        )?;
        self.settle(lowered, Some(&field.id))
    }

    /// The row-level value of `arg`, an argument of `field`'s calculation, that an aggregate
    /// will consume: a coordinate of a `MAKEPOINT` the calculation builds, lowered on its own
    /// (`planner/makepoint.rs`), since the call it sits in has no value of its own here.
    pub(crate) fn argument_under_aggregate(
        &mut self,
        field: &'a Field,
        arg: &'a Expr,
    ) -> Option<TypedExpr> {
        let calc = field.calc.as_ref()?;
        if self.depth >= MAX_DEPTH {
            self.block(
                b::CALC_DEPTH.raise(),
                Some(&field.id),
                "calculations nest too deeply",
            );
            return None;
        }
        self.depth += 1;
        let lowered = self.expr(
            arg,
            Scope { field, calc },
            Mode::Row {
                under_aggregate: true,
            },
        );
        self.depth -= 1;
        self.settle(lowered?, Some(&field.id))
    }

    /// The aggregate-level value of `arg`, an argument of `field`'s aggregate calculation: a
    /// coordinate of a `MAKEPOINT` over aggregates, which is the coordinate of each mark itself.
    pub(crate) fn argument_aggregate(
        &mut self,
        field: &'a Field,
        arg: &'a Expr,
    ) -> Option<TypedExpr> {
        let calc = field.calc.as_ref()?;
        if self.depth >= MAX_DEPTH {
            self.block(
                b::CALC_DEPTH.raise(),
                Some(&field.id),
                "calculations nest too deeply",
            );
            return None;
        }
        self.depth += 1;
        let lowered = self.expr(arg, Scope { field, calc }, Mode::Aggregate);
        self.depth -= 1;
        self.settle(lowered?, Some(&field.id))
    }

    /// The aggregate-level value of a calculated field that aggregates itself.
    pub(crate) fn field_aggregate(&mut self, field: &'a Field) -> Option<TypedExpr> {
        let lowered = self.field(field, Mode::Aggregate)?;
        self.settle(lowered, Some(&field.id))
    }

    /// The value of a table-calculation field: an expression over aggregates and the cells of
    /// the [`Lowering::table_calcs`] it adds.
    pub(crate) fn field_table_calc(&mut self, field: &'a Field) -> Option<TypedExpr> {
        let lowered = self.field(field, Mode::TableCalc)?;
        self.settle(lowered, Some(&field.id))
    }

    /// `function(field)` as a view aggregates it; an aggregate of a level-of-detail value when
    /// the field is exactly a level-of-detail expression.
    pub(crate) fn aggregate_of_field(
        &mut self,
        function: AggregateFunction,
        field: &'a Field,
    ) -> Option<TypedExpr> {
        if let Some((calc, Expr::Lod(lod))) = exact_lod(field) {
            let scope = Scope { field, calc };
            let value = self.lod_request(lod, scope)?;
            return Some(aggregate_node(function, value));
        }
        let arg = self.field_under_aggregate(field)?;
        Some(aggregate_node(function, arg))
    }

    /// `function(field)` when the field is a conditional that parameters decide, in this
    /// state, down to a level-of-detail expression: an aggregate of that value at its own grain
    /// ([`Lowering::decided_lod_argument`]). `None`, with nothing recorded, when they do not.
    pub(crate) fn aggregate_of_decided_lod(
        &mut self,
        function: AggregateFunction,
        field: &'a Field,
    ) -> Option<Option<TypedExpr>> {
        let calc = field.calc.as_ref()?;
        let expr = calc.expr.as_ref()?;
        let value = self.decided_lod_argument(expr, Scope { field, calc })?;
        Some(value.map(|v| aggregate_node(function, v)))
    }

    fn settle(&mut self, lowered: Lowered, node: Option<&NodeId>) -> Option<TypedExpr> {
        if lowered.untyped_null {
            self.block(
                b::UNTYPED_NULL.raise(),
                node,
                "the expression is a bare NULL whose type cannot be inferred",
            );
            return None;
        }
        if is_time_of_day(&lowered.expr) {
            self.block(
                b::FUNCTION.member("MAKETIME(value)"),
                node,
                "the value is a MAKETIME date-time on 1 January 1899, which the semantic \
                 model cannot return (its range starts on 30 December 1899)",
            );
            return None;
        }
        Some(lowered.expr)
    }

    fn field(&mut self, field: &'a Field, mode: Mode) -> Option<Lowered> {
        match field.kind {
            FieldKind::Physical => {
                if matches!(mode, Mode::Aggregate | Mode::TableCalc) {
                    return self.block(
                        b::ROW_VALUE_IN_AGGREGATE.raise(),
                        Some(&field.id),
                        format!(
                            "{} is used unaggregated in an aggregate expression",
                            field.name
                        ),
                    );
                }
                self.reads.insert(field.name.clone());
                let Some(bound) = self.binding.fields.get(&field.name) else {
                    return self.block(
                        b::UNSTAGED_COLUMN.raise(),
                        Some(&field.id),
                        format!("{} has no staged column", field.name),
                    );
                };
                if bound.time_of_day {
                    return self.block(
                        b::COLUMN_TYPE.member("time"),
                        Some(&field.id),
                        format!(
                            "{} is a time of day, which Tableau reads as a date-time on 30 \
                             December 1899 and staging stores as its text",
                            field.name
                        ),
                    );
                }
                let Some(value_type) = bound.value_type else {
                    return self.block(
                        b::COLUMN_TYPE.member(&bound.delta_type),
                        Some(&field.id),
                        format!("{} is staged as {}", field.name, bound.delta_type),
                    );
                };
                Some(Lowered::typed(typed(
                    value_type,
                    bound.nullable,
                    ExprNode::Source {
                        column: bound.delta_name.clone(),
                    },
                )))
            }
            FieldKind::Calculated => {
                let Some(calc) = field.calc.as_ref() else {
                    return self.block(
                        b::UNRESOLVED_CALC.raise(),
                        Some(&field.id),
                        "the calculated field has no calculation",
                    );
                };
                let Some(expr) = calc
                    .expr
                    .as_ref()
                    .filter(|_| calc.status == CalcStatus::Resolved)
                else {
                    return self.block(
                        b::UNRESOLVED_CALC.raise(),
                        Some(&field.id),
                        "the calculation is unresolved or invalid",
                    );
                };
                let table_calc = calc.level == Some(CalcLevel::TableCalc);
                if table_calc && mode != Mode::TableCalc {
                    return self.block(
                        b::TABLE_CALC_FIELD.raise(),
                        Some(&field.id),
                        "the calculation is a table calculation",
                    );
                }
                if self.depth >= MAX_DEPTH {
                    return self.block(
                        b::CALC_DEPTH.raise(),
                        Some(&field.id),
                        "calculations nest too deeply",
                    );
                }
                let is_aggregate = matches!(
                    calc.level,
                    Some(CalcLevel::Aggregate | CalcLevel::AggregateWithLod)
                );
                let mode = match mode {
                    Mode::Row { .. } if is_aggregate => {
                        return self.block(
                            b::AGGREGATE_IN_ROW_EXPRESSION.raise(),
                            Some(&field.id),
                            "an aggregate calculation is used where a row-level value is needed",
                        );
                    }
                    Mode::TableCalc if table_calc => Mode::TableCalc,
                    Mode::TableCalc if is_aggregate => Mode::Aggregate,
                    // A calculation of literals and parameters only is row-level by its class
                    // but has no rows: Tableau accepts it beside an aggregate, as a literal.
                    m @ (Mode::Aggregate | Mode::TableCalc) if is_constant_calc(calc, expr) => m,
                    Mode::Aggregate | Mode::TableCalc if !is_aggregate => {
                        return self.block(
                            b::ROW_VALUE_IN_AGGREGATE.raise(),
                            Some(&field.id),
                            "a row-level calculation is used unaggregated in an aggregate \
                             expression",
                        );
                    }
                    other => other,
                };
                self.depth += 1;
                let pv = if mode == Mode::TableCalc && table_calc {
                    self.previous_value(expr, Scope { field, calc })
                } else {
                    None
                };
                let out = match pv {
                    Some(result) => result,
                    None => self.expr(expr, Scope { field, calc }, mode),
                };
                self.depth -= 1;
                out
            }
            FieldKind::Parameter => self.parameter(field),
            FieldKind::MeasureNames | FieldKind::MeasureValues => self.block(
                if field.kind == FieldKind::MeasureNames {
                    b::MEASURE_NAMES.raise()
                } else {
                    b::MEASURE_VALUES.raise()
                },
                Some(&field.id),
                "Measure Names or Measure Values is used as a value (in a filter or a \
                 calculation) outside a view that unpivots the measures, which is not planned",
            ),
            FieldKind::Bin | FieldKind::Group => self.grouped(field, mode),
            FieldKind::OtherGroup => self.grouping(field, &b::GROUP),
            FieldKind::Set | FieldKind::Inclusions | FieldKind::Exclusions => {
                self.set_value(field, mode)
            }
            FieldKind::CombinedField => self.grouping(field, &b::COMBINED_FIELD),
            FieldKind::ActionFilter => self.grouping(field, &b::ACTION_FILTER_FIELD),
            FieldKind::GeneratedLatitude
            | FieldKind::GeneratedLongitude
            | FieldKind::GeneratedGeometry => self.block(
                b::GENERATED.member(format_args!("{:?}", field.kind)),
                Some(&field.id),
                format!(
                    "{} is generated map geometry Tableau derives from its own geographic \
                     database; it is not in the data, so it is not reproduced",
                    field.name
                ),
            ),
            FieldKind::ForecastIndicator => self.block(
                b::GENERATED.member(format_args!("{:?}", field.kind)),
                Some(&field.id),
                "the forecast indicator marks values of a model Tableau fits to the data; a \
                 forecast is not reproduced",
            ),
            FieldKind::TableCount => self.block(
                b::GENERATED.member(format_args!("{:?}", field.kind)),
                Some(&field.id),
                "the table's count of rows is planned only as a measure counted by the view",
            ),
        }
    }

    fn grouping(&mut self, field: &Field, construct: &b::Construct) -> Option<Lowered> {
        self.block(
            construct.raise(),
            Some(&field.id),
            format!(
                "{} is a {}, which is not planned yet",
                field.name, construct.name
            ),
        )
    }

    /// Whether `e`, parentheses aside, names a field whose own fiscal year start differs from
    /// the one these date settings hold: a date part of it in a calculation reads one of the
    /// two, and which is not known.
    fn names_field_apart(&self, e: &Expr, scope: Scope<'a>) -> bool {
        let mut e = e;
        while let Expr::Paren(p) = e {
            e = &p.inner;
        }
        let span = match e {
            Expr::Field(f) => f.span,
            Expr::Qualified(q) => q.span,
            _ => return false,
        };
        let model = self.model;
        let Some(field) = scope
            .calc
            .references
            .iter()
            .find(|r| r.span == span)
            .and_then(|r| r.target.as_ref())
            .and_then(|id| model.field(id))
        else {
            return false;
        };
        model
            .datasources
            .iter()
            .find(|d| d.name == field.datasource)
            .and_then(|d| d.field_fiscal_year_starts.get(&field.name))
            .is_some_and(|own| types::FiscalStart::parse(Some(own)) != self.dates.fiscal)
    }

    fn reference(&mut self, span: rfm_ir::Span, scope: Scope<'a>) -> Option<&'a Field> {
        let model = self.model;
        let target = scope
            .calc
            .references
            .iter()
            .find(|r| r.span == span)
            .and_then(|r| r.target.as_ref());
        let Some(field) = target.and_then(|id| model.field(id)) else {
            self.block(
                b::UNRESOLVED_REFERENCE.raise(),
                Some(&scope.field.id),
                "a reference in the calculation does not resolve",
            );
            return None;
        };
        Some(field)
    }

    #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
    fn expr(&mut self, e: &Expr, scope: Scope<'a>, mode: Mode) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        match e {
            Expr::Paren(p) => self.expr(&p.inner, scope, mode),
            Expr::Number(n) => match n.kind {
                NumberKind::Integer => match n.as_i64() {
                    Some(value) => Some(literal(ScalarType::Integer, Literal::Integer { value })),
                    None => self.block(
                        b::LITERAL.member("integer"),
                        node,
                        format!("integer literal {} is out of range", n.raw),
                    ),
                },
                NumberKind::Real => match n.as_f64() {
                    Some(v) if v.is_finite() => Some(literal(
                        ScalarType::Real,
                        Literal::Real {
                            value: format_real(v),
                        },
                    )),
                    _ => self.block(
                        b::LITERAL.member("real"),
                        node,
                        format!("real literal {} cannot be read", n.raw),
                    ),
                },
            },
            Expr::String(s) => Some(literal(
                ScalarType::String,
                Literal::String {
                    value: s.value.clone(),
                },
            )),
            Expr::Boolean(b) => Some(literal(
                ScalarType::Boolean,
                Literal::Boolean { value: b.value },
            )),
            Expr::Null(_) => Some(Lowered {
                expr: typed(
                    ScalarType::Real,
                    true,
                    ExprNode::Literal {
                        value: Literal::Null,
                    },
                ),
                untyped_null: true,
            }),
            Expr::Date(d) => match d.value {
                Some(v) => Some(match v.time {
                    None => literal(
                        ScalarType::Date,
                        Literal::Date {
                            value: format!("{:04}-{:02}-{:02}", v.year, v.month, v.day),
                        },
                    ),
                    Some(t) => literal(
                        ScalarType::DateTime,
                        Literal::DateTime {
                            value: format!(
                                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                                v.year, v.month, v.day, t.hour, t.minute, t.second
                            ),
                        },
                    ),
                }),
                None => self.block(
                    b::LITERAL.member("date"),
                    node,
                    format!("date literal {} has no locale-independent reading", d.raw),
                ),
            },
            Expr::Field(f) => {
                let field = self.reference(f.span, scope)?;
                self.field(field, mode)
            }
            Expr::Qualified(q) => {
                let field = self.reference(q.span, scope)?;
                self.field(field, mode)
            }
            Expr::Parameter(p) => {
                let field = self.reference(p.span, scope)?;
                self.field(field, mode)
            }
            Expr::Unary(u) => {
                let operand = self.expr(&u.operand, scope, mode)?;
                self.unary(u.op, operand, node)
            }
            Expr::Binary(b) => {
                let mark = self.params.mark();
                let left = self.expr(&b.left, scope, mode);
                let right = self.expr(&b.right, scope, mode);
                let read = self.read_since(mark);
                self.binary_in_state(b.op.normalized(), left?, right?, &read, node)
            }
            Expr::In(i) => self.in_expr(i, scope, mode),
            Expr::If(i) => self.if_expr(i, scope, mode),
            Expr::Case(c) => self.case_expr(c, scope, mode),
            Expr::Call(call) => self.call(call, scope, mode),
            Expr::Lod(lod) => self.lod_in_expression(lod, scope, mode),
            Expr::Invalid(_) => self.block(
                b::INVALID_EXPRESSION.raise(),
                node,
                "the calculation has a syntax error",
            ),
        }
    }
}

/// Whether a field's value can be a `MAKETIME` result: the call itself, or a conditional or
/// `IFNULL` that passes one through. A `MAKETIME` inside another function (a date part, a
/// `DATEDIFF`) is not the value.
fn is_time_of_day(expr: &TypedExpr) -> bool {
    match &expr.node {
        ExprNode::Call {
            function: ScalarFunction::MakeTime,
            ..
        } => true,
        ExprNode::Call {
            function: ScalarFunction::IfNull,
            args,
        } => args.iter().any(is_time_of_day),
        ExprNode::If {
            branches,
            otherwise,
        } => {
            branches.iter().any(|b| is_time_of_day(&b.then))
                || otherwise.as_deref().is_some_and(is_time_of_day)
        }
        _ => false,
    }
}

/// Whether a calculation's formula is of constant level: literals and parameters only, no row.
/// The resolver classes such a calculation row-level but records the root node as constant.
fn is_constant_calc(calc: &Calc, expr: &Expr) -> bool {
    let span = expr.span();
    calc.node_levels
        .iter()
        .find(|n| n.span == span)
        .is_some_and(|n| n.level == Some(ExprLevel::Constant))
}

/// Whether an expression reads nothing of a row: no column, aggregate or level-of-detail value
/// (literals and parameters, through operators and scalar functions).
pub(crate) fn reads_no_row(expr: &TypedExpr) -> bool {
    let mut constant = true;
    crate::functions::visit(expr, &mut |e| {
        if matches!(
            e.node,
            ExprNode::Source { .. }
                | ExprNode::Column { .. }
                | ExprNode::Aggregate { .. }
                | ExprNode::Window { .. }
                | ExprNode::Lod { .. }
        ) {
            constant = false;
        }
    });
    constant
}

/// A readable label for a field: its caption, else its name without brackets.
pub(crate) fn field_label(field: &Field) -> String {
    field.caption.clone().unwrap_or_else(|| {
        field
            .name
            .strip_prefix('[')
            .and_then(|n| n.strip_suffix(']'))
            .unwrap_or(&field.name)
            .to_owned()
    })
}
