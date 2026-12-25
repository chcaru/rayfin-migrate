//! Table calculations: the quick table calculations on a measure (a running sum, percent of
//! total) and calculated fields that are table calculations; how each is addressed and
//! partitioned; and their plans.
//!
//! The rules ([record](../../../../docs/spikes/view-shape.md)):
//!
//! - A table calculation runs over the grouped result (stage 7), one row per mark. Its
//!   addressing is the dimensions it computes along, in order; its partition is every other
//!   dimension of the grain. Together they are the grain, so the addressing order is total
//!   within a partition when every addressing column has a verified order.
//! - Table (across) addresses the dimensions on the Columns shelf; Table (down) those on the
//!   Rows shelf; specific dimensions address the dimensions listed, in the listed order. An
//!   empty addressing makes every mark its own partition.
//! - A function whose value depends on the order (running and framed window functions,
//!   `INDEX`, `FIRST`, `LAST`, `LOOKUP`, `RANK_UNIQUE`) needs a verified addressing order: the
//!   natural order, an applicable collation rank, or a supported view or default sort.
//!   Whole-partition aggregates, `SIZE`, `RANK`, `RANK_DENSE`, `RANK_MODIFIED` and `TOTAL`
//!   do not depend on it.
//! - `TOTAL(agg)` and percent of total recompute the aggregate over the whole partition: the
//!   EXCLUDE form, with the addressing columns removed from the filter context and the context
//!   and dimension filters on them reapplied; a top-N filter on them blocks.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::calc::{Expr, FieldRef, QualifiedRef};
use rfm_ir::plan::{
    AddressingSort, AliasedColumn, BinaryOperator, ColumnDefinition, ColumnRef, ExprNode,
    FrameBound, Literal, ManualRank, ModelColumn, QueryPlan, ScalarFunction, ScalarType,
    TableCalcFunction, TableCalcPlan, TieOrder, TypedExpr, WindowFrame,
};
use rfm_ir::semantic::{
    AggregateFunction, CalcLevel, ColumnInstance, ExprLevel, Field, FieldKind, Grouping,
    InstanceDerivation, Place, SemanticModel, TableCalcSetting, ViewRole, ViewSort, ViewSortKind,
};
use rfm_ir::workbook::{DataType, MarkClass, OrderingType, SortDirection, TableCalcType};

use super::filters::member_literal;
use super::options::Deviation;
use super::worksheet::{Dimension, RunningSum, Sheet};
use crate::blockers as b;
use crate::expr::{TableCalcRequest, order_dependent, position_dependent, request_cell, typed};
use crate::names::spark_collation;

/// The quick table calculation of a measure instance.
pub(super) enum Quick {
    /// A running sum.
    RunningSum(RunningSum),
    /// Percent of total: the addressing (the scope of the total) and the partition.
    PctTotal {
        addressing: Vec<NodeId>,
        partition: Vec<NodeId>,
    },
    /// A quick calculation planned as the table calculation Tableau's calculation editor
    /// shows for it.
    Formula {
        formula: Formula,
        addressing: Vec<NodeId>,
        partition: Vec<NodeId>,
        sort: Option<MeasureSort>,
    },
}

/// The quick calculations that are one table calculation of the measure `m`, as Tableau
/// writes them when a quick calculation is opened in the calculation editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Formula {
    /// Difference: `ZN(m) - LOOKUP(ZN(m), offset)`.
    Difference { offset: i64 },
    /// Percent difference: `(ZN(m) - LOOKUP(ZN(m), offset)) / ABS(LOOKUP(ZN(m), offset))`.
    PctDiff { offset: i64 },
    /// Moving calculation: `WINDOW_<agg>(m, from, to)`.
    Moving {
        function: TableCalcFunction,
        from: i64,
        to: i64,
    },
    /// Rank: `RANK*(m, direction)`.
    Rank {
        function: TableCalcFunction,
        descending: bool,
    },
}

impl Formula {
    /// The quick calculation `quick` with its written options, or why it is not planned.
    fn of(quick: &TableCalcType, setting: &TableCalcSetting) -> Result<Self, String> {
        let o = &setting.options;
        let int = |v: Option<&String>, what: &str| {
            v.and_then(|v| v.trim().parse::<i64>().ok())
                .ok_or_else(|| format!("its {what} is not a whole number"))
        };
        match quick {
            TableCalcType::Difference | TableCalcType::PctDiff => {
                if o.diff.as_deref() != Some("Relative") {
                    return Err(format!(
                        "it is computed from '{}', not relative to another mark",
                        o.diff.as_deref().unwrap_or("")
                    ));
                }
                if o.level_address.is_some() {
                    return Err("it is computed at a level of its addressing".to_owned());
                }
                let [address] = o.address.as_slice() else {
                    return Err("it is relative to several marks".to_owned());
                };
                let offset = int(Some(address), "offset")?;
                Ok(if *quick == TableCalcType::Difference {
                    Self::Difference { offset }
                } else {
                    Self::PctDiff { offset }
                })
            }
            TableCalcType::WindowTotal => {
                use TableCalcFunction as F;
                if o.window.as_deref() != Some("IncludeCurrent") {
                    return Err(format!(
                        "its window options are '{}'",
                        o.window.as_deref().unwrap_or("")
                    ));
                }
                let function = match setting.aggregation.as_deref().unwrap_or("") {
                    a if a.eq_ignore_ascii_case("sum") => F::WindowSum,
                    a if a.eq_ignore_ascii_case("avg") => F::WindowAvg,
                    a if a.eq_ignore_ascii_case("min") => F::WindowMin,
                    a if a.eq_ignore_ascii_case("max") => F::WindowMax,
                    a => return Err(format!("it aggregates with '{a}'")),
                };
                let (from, to) = (int(o.from.as_ref(), "start")?, int(o.to.as_ref(), "end")?);
                if from > to {
                    return Err("its window ends before it starts".to_owned());
                }
                Ok(Self::Moving { function, from, to })
            }
            TableCalcType::Rank => {
                use TableCalcFunction as F;
                let mut function = None;
                let mut descending = None;
                for part in o.rank.as_deref().unwrap_or("").split(',') {
                    match part.trim() {
                        "Competition" => function = Some(F::Rank),
                        "Dense" => function = Some(F::RankDense),
                        "Modified" => function = Some(F::RankModified),
                        "Unique" => function = Some(F::RankUnique),
                        "Descending" => descending = Some(true),
                        "Ascending" => descending = Some(false),
                        other => return Err(format!("its rank option '{other}' is not known")),
                    }
                }
                match (function, descending) {
                    (Some(function), Some(descending)) => Ok(Self::Rank {
                        function,
                        descending,
                    }),
                    _ => Err("its rank options are incomplete".to_owned()),
                }
            }
            other => Err(format!("{} has no rule yet", other.as_xml())),
        }
    }

    /// The function of the calculation's one table-calculation step.
    const fn function(self) -> TableCalcFunction {
        match self {
            Self::Difference { .. } | Self::PctDiff { .. } => TableCalcFunction::Lookup,
            Self::Moving { function, .. } | Self::Rank { function, .. } => function,
        }
    }

    /// The step's frame, for a moving calculation.
    const fn frame(self) -> Option<WindowFrame> {
        match self {
            Self::Moving { from, to, .. } => Some(WindowFrame {
                start: FrameBound::Current { offset: from },
                end: FrameBound::Current { offset: to },
            }),
            _ => None,
        }
    }

    /// The step as a request, for the predicates on order and positions.
    fn request(self, field: NodeId) -> TableCalcRequest {
        TableCalcRequest {
            field,
            name: "",
            function: Some(self.function()),
            arg: None,
            frame: self.frame(),
            offset: match self {
                Self::Difference { offset } | Self::PctDiff { offset } => Some(offset),
                _ => None,
            },
            descending: matches!(
                self,
                Self::Rank {
                    descending: true,
                    ..
                }
            ),
        }
    }

    /// The column's name, after the measure's.
    pub(super) fn name(self, measure: &str) -> String {
        match self {
            Self::Difference { .. } => format!("Difference in {measure}"),
            Self::PctDiff { .. } => format!("% Difference in {measure}"),
            Self::Moving { .. } => format!("Moving {measure}"),
            Self::Rank { .. } => format!("Rank of {measure}"),
        }
    }
}

/// The table calculation of a measure instance, before names are given. Placeholders: `m:<k>`
/// for the `k`th hidden measure, `t:<k>` for the `k`th step, and a level-of-detail node named
/// `%<k>` for the `k`th total.
#[derive(Default)]
pub(super) struct PendingCalc {
    /// Query measures the calculation reads that are not result columns.
    pub(super) hidden: Vec<TypedExpr>,
    /// Aggregates recomputed at a different grouping for a total or sort.
    pub(super) totals: Vec<PendingTotal>,
    /// Totals requested for a sort, whose unsupported forms keep the sort's refusal.
    pub(super) sort_totals: BTreeMap<usize, ExcludeSort>,
    /// Table calculations over the grouped result, each after the cells it reads.
    pub(super) steps: Vec<PendingStep>,
    /// The step whose value is the instance's; `None` when the instance's value is the
    /// measure's own expression (a calculation of aggregates and totals only).
    pub(super) output: Option<String>,
    /// The type of the instance's value.
    pub(super) value_type: Option<ScalarType>,
}

/// An aggregate recomputed at the partition (a total) or at the addressing (a field sort).
pub(super) struct PendingTotal {
    pub(super) body: TypedExpr,
    pub(super) addressing: Vec<NodeId>,
    pub(super) partition: Vec<NodeId>,
}

/// A table calculation over the grouped result: its plan without names or columns, the
/// dimension instances it addresses and is partitioned by, and those of the domain Tableau
/// completes before it ([`Sheet::completed_domain`]).
pub(super) struct PendingStep {
    pub(super) plan: TableCalcPlan,
    pub(super) addressing: Vec<NodeId>,
    pub(super) partition: Vec<NodeId>,
    pub(super) completed: Vec<NodeId>,
}

/// A custom sort of a calculation's addressing: the measure instance sorted by, and the order
/// of marks with the same value where Tableau's is established ([`AddressingSort::ties`]).
pub(super) struct MeasureSort {
    using: NodeId,
    descending: bool,
    ties: Option<TieOrder>,
    exclude: Option<ExcludeSort>,
}

enum SortBy {
    Measure(MeasureSort),
    Manual,
}

/// A field sort whose aggregate is at the addressing rather than the mark.
pub(super) struct ExcludeSort {
    addressing: NodeId,
    by_default: bool,
}

struct AddressingSorts<'a> {
    sorts: Vec<&'a ViewSort>,
    sorted: bool,
    by_default: bool,
}

const SORT_WITHIN_PARTITIONS: &str = "the view sorts the addressing within partitions, and \
    the level the sort's measure is aggregated at is not established";
const DEFAULT_SORT_CONFLICT: &str = "the view sorts in data source order a field that has a \
    default sort; which of the two Tableau follows is not established";
const DEFAULT_SORT_OTHER_INSTANCE: &str = "it is written on another version of the field \
    than the one the view uses (another date part or derivation), and whether Tableau \
    applies it to this one is not established";

fn sort_reason(message: &str, by_default: bool) -> String {
    if by_default {
        format!("the field's default sort: {message}")
    } else {
        message.to_owned()
    }
}

/// Whether a view sort changes its dimension's order: a sort in data source order ascending
/// is the order the dimension has without a sort, Tableau's default.
fn reorders(sort: &ViewSort) -> bool {
    sort.kind != ViewSortKind::Natural || sort.direction == Some(SortDirection::Descending)
}

/// The order Tableau gives marks with the same value under a view's sort of the addressing,
/// as observed on public workbooks (`docs/spikes/view-shape.md`, "Ties under a view sort"): a
/// computed sort (a sort by a field) keeps the dimension's ascending order among ties in
/// either direction; a shelf sort descending reverses the whole order, ties included. A shelf
/// sort ascending is not observed, and its ties stay refused.
fn view_sort_ties(kind: ViewSortKind, descending: bool) -> Option<TieOrder> {
    match (kind, descending) {
        (ViewSortKind::Computed, _) => Some(TieOrder::Ascending),
        (ViewSortKind::Shelf, true) => Some(TieOrder::Descending),
        (ViewSortKind::Shelf, false)
        | (ViewSortKind::Manual | ViewSortKind::Alphabetic | ViewSortKind::Natural, _) => None,
    }
}

/// A sort as `function` reads it: `RANK_UNIQUE` breaks ties of its own value by an order
/// whose relation to the view's tie order is not observed, so its sort's ties stay refused.
fn unique_rank_ties(mut sort: AddressingSort, function: TableCalcFunction) -> AddressingSort {
    if function == TableCalcFunction::RankUnique {
        sort.ties = None;
    }
    sort
}

/// What a table-calculation request's cell stands for once the request is placed.
enum Resolved {
    /// An expression of aggregates (a `TOTAL`).
    Expr(TypedExpr),
    /// A step's cell.
    Cell(String),
}

pub(super) fn hidden_name(k: usize) -> String {
    format!("m:{k}")
}

pub(super) fn step_name(k: usize) -> String {
    format!("t:{k}")
}

pub(super) fn total_name(k: usize) -> String {
    format!("%{k}")
}

fn total_value(k: usize, value_type: ScalarType) -> TypedExpr {
    typed(
        value_type,
        true,
        ExprNode::Aggregate {
            function: AggregateFunction::Sum,
            arg: Box::new(typed(
                value_type,
                true,
                ExprNode::Lod {
                    name: total_name(k),
                },
            )),
            percentile: None,
        },
    )
}

/// Whether column instance `group` is an instance of a group of the field `of` is an
/// instance of.
fn is_group_of(model: &SemanticModel, group: &NodeId, of: &NodeId) -> bool {
    let field_of = |id: &NodeId| model.instance(id).and_then(|i| i.field.as_ref());
    let (Some(g), Some(base)) = (field_of(group).and_then(|f| model.field(f)), field_of(of)) else {
        return false;
    };
    matches!(&g.grouping, Some(Grouping::Group(def)) if g.kind == FieldKind::Group && &def.level == base)
}

/// Whether column instances `a` and `b` read one field by one derivation, so have the same
/// members (a continuous and a discrete instance of a field, say).
fn same_field(model: &SemanticModel, a: &NodeId, b: &NodeId) -> bool {
    match (model.instance(a), model.instance(b)) {
        (Some(a), Some(b)) => match (&a.field, &b.field) {
            (Some(fa), Some(fb)) => {
                a.derivation == b.derivation && copied_field(model, fa) == copied_field(model, fb)
            }
            _ => false,
        },
        _ => false,
    }
}

/// The field a calculation copies: through calculations whose whole formula is a reference to
/// another field (in parentheses or not), the last field reached. Such a copy has the same
/// value in every row as the field it names, so its instance has the same members.
fn copied_field<'m>(model: &'m SemanticModel, id: &'m NodeId) -> &'m NodeId {
    const DEPTH: usize = 16;
    let mut id = id;
    for _ in 0..DEPTH {
        let Some(calc) = model.field(id).and_then(|f| f.calc.as_ref()) else {
            break;
        };
        let Some(mut expr) = calc.expr.as_ref() else {
            break;
        };
        while let Expr::Paren(p) = expr {
            expr = &p.inner;
        }
        let span = match expr {
            Expr::Field(FieldRef { span, .. }) | Expr::Qualified(QualifiedRef { span, .. }) => {
                *span
            }
            _ => break,
        };
        let Some(target) = calc
            .references
            .iter()
            .find(|r| r.span == span)
            .and_then(|r| r.target.as_ref())
            .filter(|t| {
                model
                    .field(t)
                    .is_some_and(|f| f.kind != FieldKind::Parameter)
            })
        else {
            break;
        };
        id = target;
    }
    id
}

/// Whether a dimension instance is of a calculation whose formula is of constant level
/// (literals and parameters only, through other calculations): one value in every row.
fn is_constant_dimension(model: &SemanticModel, id: &NodeId) -> bool {
    let Some(calc) = model
        .instance(id)
        .and_then(|i| i.field.as_ref())
        .and_then(|f| model.field(f))
        .and_then(|f| f.calc.as_ref())
    else {
        return false;
    };
    let Some(expr) = &calc.expr else {
        return false;
    };
    let span = expr.span();
    calc.node_levels
        .iter()
        .find(|n| n.span == span)
        .is_some_and(|n| n.level == Some(ExprLevel::Constant))
}

impl PendingCalc {
    fn hidden(&mut self, expr: TypedExpr) -> String {
        if let Some(k) = self.hidden.iter().position(|h| *h == expr) {
            return hidden_name(k);
        }
        self.hidden.push(expr);
        hidden_name(self.hidden.len() - 1)
    }

    fn step(&mut self, step: PendingStep) -> String {
        self.steps.push(step);
        step_name(self.steps.len() - 1)
    }

    /// The cell holding `value`: a step's or a hidden measure's, or a new expression step.
    fn cell(&mut self, value: TypedExpr, instance: &NodeId) -> String {
        if let ExprNode::Cell { name } = &value.node {
            return name.clone();
        }
        if !has_cell(&value) {
            return self.hidden(value);
        }
        let expr = self.cellify(value);
        self.step(PendingStep {
            plan: TableCalcPlan {
                name: String::new(),
                instance: instance.clone(),
                function: TableCalcFunction::Expression,
                measure: String::new(),
                order_by: Vec::new(),
                ranks: Vec::new(),
                aliased: Vec::new(),
                partition_by: Vec::new(),
                frame: None,
                offset: None,
                descending: false,
                sort: None,
                expr: Some(expr),
                completed: Vec::new(),
            },
            addressing: Vec::new(),
            partition: Vec::new(),
            completed: Vec::new(),
        })
    }

    /// `e` with every largest subexpression of aggregates replaced by a hidden measure's cell:
    /// an aggregate cannot be evaluated over the grouped result, whose rows have lost the
    /// query's filters.
    fn cellify(&mut self, e: TypedExpr) -> TypedExpr {
        if !has_cell(&e) {
            if !has_aggregate(&e) {
                return e;
            }
            let (value_type, nullable) = (e.value_type, e.nullable);
            let name = self.hidden(e);
            return typed(value_type, nullable, ExprNode::Cell { name });
        }
        let TypedExpr {
            value_type,
            nullable,
            node,
        } = e;
        let node = match node {
            ExprNode::Unary { op, operand } => ExprNode::Unary {
                op,
                operand: Box::new(self.cellify(*operand)),
            },
            ExprNode::Binary { op, left, right } => ExprNode::Binary {
                op,
                left: Box::new(self.cellify(*left)),
                right: Box::new(self.cellify(*right)),
            },
            ExprNode::If {
                branches,
                otherwise,
            } => ExprNode::If {
                branches: branches
                    .into_iter()
                    .map(|b| rfm_ir::plan::Branch {
                        when: self.cellify(b.when),
                        then: self.cellify(b.then),
                    })
                    .collect(),
                otherwise: otherwise.map(|o| Box::new(self.cellify(*o))),
            },
            ExprNode::Call { function, args } => ExprNode::Call {
                function,
                args: args.into_iter().map(|a| self.cellify(a)).collect(),
            },
            other => other,
        };
        typed(value_type, nullable, node)
    }
}

/// Whether `e` reads a table-calculation cell.
pub(super) fn has_cell(e: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(e, &mut |n| {
        found |= matches!(n.node, ExprNode::Cell { .. });
    });
    found
}

fn has_aggregate(e: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(e, &mut |n| {
        found |= matches!(
            n.node,
            ExprNode::Aggregate { .. } | ExprNode::Lod { .. } | ExprNode::Window { .. }
        );
    });
    found
}

/// `e` with `f` applied to every node, children first.
pub(super) fn map_expr(e: TypedExpr, f: &mut impl FnMut(TypedExpr) -> TypedExpr) -> TypedExpr {
    let TypedExpr {
        value_type,
        nullable,
        node,
    } = e;
    let node = match node {
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op,
            operand: Box::new(map_expr(*operand, f)),
        },
        ExprNode::Binary { op, left, right } => {
            let left = map_expr(*left, f);
            let right = map_expr(*right, f);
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
                let when = map_expr(b.when, f);
                let then = map_expr(b.then, f);
                out.push(rfm_ir::plan::Branch { when, then });
            }
            ExprNode::If {
                branches: out,
                otherwise: otherwise.map(|o| Box::new(map_expr(*o, f))),
            }
        }
        ExprNode::Call { function, args } => ExprNode::Call {
            function,
            args: args.into_iter().map(|a| map_expr(a, f)).collect(),
        },
        ExprNode::Aggregate {
            function,
            arg,
            percentile,
        } => ExprNode::Aggregate {
            function,
            arg: Box::new(map_expr(*arg, f)),
            percentile,
        },
        other => other,
    };
    f(typed(value_type, nullable, node))
}

/// `e` with the cells of the requests from `start` on replaced by what they resolve to.
fn substitute(e: TypedExpr, resolved: &[Resolved], start: usize) -> TypedExpr {
    map_expr(e, &mut |n| {
        let ExprNode::Cell { name } = &n.node else {
            return n;
        };
        let index = (start..start + resolved.len()).find(|i| *name == request_cell(*i));
        match index.map(|i| &resolved[i - start]) {
            Some(Resolved::Expr(e)) => e.clone(),
            Some(Resolved::Cell(cell)) => typed(
                n.value_type,
                n.nullable,
                ExprNode::Cell { name: cell.clone() },
            ),
            None => n,
        }
    })
}

/// The model columns of dimension instances, each once, in order.
pub(super) fn columns_of(dimensions: &[Dimension], ids: &[NodeId]) -> Vec<ColumnRef> {
    let mut out: Vec<ColumnRef> = Vec::new();
    for id in ids {
        if let Some(d) = dimensions.iter().find(|d| &d.instance == id)
            && !out.contains(&d.column)
        {
            out.push(d.column.clone());
        }
    }
    out
}

/// The bound at the other end of a reversed order.
const fn mirror(bound: FrameBound) -> FrameBound {
    match bound {
        FrameBound::First => FrameBound::Last,
        FrameBound::Last => FrameBound::First,
        FrameBound::Current { offset } => FrameBound::Current { offset: -offset },
    }
}

impl<'a> Sheet<'a> {
    /// The quick table calculation a measure instance asks for: `Some(None)` when it has
    /// none, `None` when it has one that is not planned.
    pub(super) fn table_calc(&mut self, instance: &ColumnInstance) -> Option<Option<Quick>> {
        let node = Some(&instance.id);
        let settings: Vec<_> = instance
            .table_calcs
            .iter()
            .filter(|t| t.quick.is_some())
            .collect();
        let [setting] = settings.as_slice() else {
            if settings.is_empty() {
                return Some(None);
            }
            self.block(
                b::STACKED_TABLE_CALCS.raise(),
                node,
                "several quick table calculations on one instance",
            );
            return None;
        };
        let quick = setting.quick.clone()?;
        let sum = setting
            .aggregation
            .as_deref()
            .is_none_or(|a| a.eq_ignore_ascii_case("sum"));
        match quick {
            TableCalcType::CumTotal if sum => {
                let (order_by, partition_by, sort) = self.addressing(instance, setting, true)?;
                if sort.is_some() {
                    self.block(
                        b::TABLE_CALC_SORT.raise(),
                        node,
                        "a quick running total with a custom sort is not planned yet",
                    );
                    return None;
                }
                Some(Some(Quick::RunningSum(RunningSum {
                    order_by,
                    partition_by,
                })))
            }
            TableCalcType::PctTotal => {
                let (addressing, partition, _) = self.addressing(instance, setting, false)?;
                Some(Some(Quick::PctTotal {
                    addressing,
                    partition,
                }))
            }
            TableCalcType::Difference
            | TableCalcType::PctDiff
            | TableCalcType::WindowTotal
            | TableCalcType::Rank => {
                let formula = match Formula::of(&quick, setting) {
                    Ok(formula) => formula,
                    Err(why) => {
                        self.block(
                            b::QUICK_TABLE_CALC.member(quick.as_xml()),
                            node,
                            format!(
                                "quick table calculation {} is not planned: {why}",
                                quick.as_xml()
                            ),
                        );
                        return None;
                    }
                };
                let request = formula.request(instance.id.clone());
                let (addressing, partition, sort) =
                    self.addressing(instance, setting, order_dependent(&request))?;
                Some(Some(Quick::Formula {
                    formula,
                    addressing,
                    partition,
                    sort,
                }))
            }
            other => {
                self.block(
                    b::QUICK_TABLE_CALC.member(other.as_xml()),
                    node,
                    format!(
                        "quick table calculation {} is not planned yet",
                        other.as_xml()
                    ),
                );
                None
            }
        }
    }

    /// Percent of total: the measure divided by its total over the addressing.
    pub(super) fn pct_total(
        expr: TypedExpr,
        addressing: Vec<NodeId>,
        partition: Vec<NodeId>,
    ) -> (TypedExpr, PendingCalc) {
        let total = total_value(0, expr.value_type);
        let calc = PendingCalc {
            totals: vec![PendingTotal {
                body: expr.clone(),
                addressing,
                partition,
            }],
            value_type: Some(ScalarType::Real),
            ..PendingCalc::default()
        };
        let value = typed(
            ScalarType::Real,
            true,
            ExprNode::Binary {
                op: BinaryOperator::Div,
                left: Box::new(expr),
                right: Box::new(total),
            },
        );
        (value, calc)
    }

    /// A quick calculation of the measure `expr` planned as its formula: the value and the
    /// calculation that computes it.
    pub(super) fn quick_formula(
        &mut self,
        expr: TypedExpr,
        formula: Formula,
        addressing: Vec<NodeId>,
        partition: Vec<NodeId>,
        sort: Option<MeasureSort>,
        instance: &ColumnInstance,
    ) -> Option<(TypedExpr, PendingCalc)> {
        let mut calc = PendingCalc::default();
        let sort = match sort {
            Some(by) => Some(self.sort_cell(by, &mut calc, instance, &partition)?),
            None => None,
        };
        let value_type = expr.value_type;
        let zero = |t: ScalarType| {
            typed(
                t,
                false,
                ExprNode::Literal {
                    value: if t == ScalarType::Integer {
                        Literal::Integer { value: 0 }
                    } else {
                        Literal::Real {
                            value: "0".to_owned(),
                        }
                    },
                },
            )
        };
        // The differences read `ZN(m)`, so a mark without a value counts as zero, and a mark
        // with no previous mark in its partition has no difference.
        let argument = match formula {
            Formula::Difference { .. } | Formula::PctDiff { .. } => typed(
                value_type,
                false,
                ExprNode::Call {
                    function: ScalarFunction::IfNull,
                    args: vec![expr, zero(value_type)],
                },
            ),
            _ => expr,
        };
        let measure = calc.cell(argument.clone(), &instance.id);
        let step_type = match formula {
            Formula::Rank { .. } => ScalarType::Integer,
            Formula::Moving {
                function: TableCalcFunction::WindowAvg,
                ..
            } => ScalarType::Real,
            _ => value_type,
        };
        let request = formula.request(instance.id.clone());
        let completed = if position_dependent(&request) {
            self.completed_domain(&addressing, &partition)
        } else {
            Vec::new()
        };
        let step = calc.step(PendingStep {
            plan: TableCalcPlan {
                name: String::new(),
                instance: instance.id.clone(),
                function: formula.function(),
                measure,
                order_by: Vec::new(),
                ranks: Vec::new(),
                aliased: Vec::new(),
                partition_by: Vec::new(),
                frame: request.frame,
                offset: request.offset,
                descending: request.descending,
                sort: sort.map(|s| unique_rank_ties(s, formula.function())),
                expr: None,
                completed: Vec::new(),
            },
            addressing,
            partition,
            completed,
        });
        let cell = typed(step_type, true, ExprNode::Cell { name: step });
        let value = match formula {
            Formula::Difference { .. } | Formula::PctDiff { .. } => {
                let difference = typed(
                    value_type,
                    true,
                    ExprNode::Binary {
                        op: BinaryOperator::Sub,
                        left: Box::new(argument),
                        right: Box::new(cell.clone()),
                    },
                );
                if matches!(formula, Formula::Difference { .. }) {
                    difference
                } else {
                    let magnitude = typed(
                        value_type,
                        true,
                        ExprNode::Call {
                            function: ScalarFunction::Abs,
                            args: vec![cell],
                        },
                    );
                    typed(
                        ScalarType::Real,
                        true,
                        ExprNode::Binary {
                            op: BinaryOperator::Div,
                            left: Box::new(difference),
                            right: Box::new(magnitude),
                        },
                    )
                }
            }
            _ => cell,
        };
        calc.value_type = Some(value.value_type);
        calc.output = Some(calc.cell(value.clone(), &instance.id));
        Some((value, calc))
    }

    /// A calculated field that is a table calculation: the measure expression and the
    /// calculation that computes the instance's value.
    pub(super) fn table_calc_field(
        &mut self,
        instance: &'a ColumnInstance,
        field: &'a Field,
    ) -> Option<(TypedExpr, PendingCalc)> {
        if instance.has_quick_table_calc() {
            self.block(
                b::STACKED_TABLE_CALCS.raise(),
                Some(&instance.id),
                "a quick table calculation on a table-calculation field",
            );
            return None;
        }
        let start = self.lowering.table_calcs.len();
        let expr = self.lowering.field_table_calc(field)?;
        let requests: Vec<TableCalcRequest> = self.lowering.table_calcs[start..].to_vec();
        let mut calc = PendingCalc::default();
        let mut resolved: Vec<Resolved> = Vec::new();
        let mut ok = true;
        for request in &requests {
            let Some(setting) = self.setting(instance, &request.field) else {
                ok = false;
                resolved.push(Resolved::Cell(String::new()));
                continue;
            };
            let Some((addressing, partition, sort)) =
                self.addressing(instance, setting, order_dependent(request))
            else {
                ok = false;
                resolved.push(Resolved::Cell(String::new()));
                continue;
            };
            let completed = if position_dependent(request) {
                self.completed_domain(&addressing, &partition)
            } else {
                Vec::new()
            };
            let sort = match sort {
                None => None,
                Some(by) => {
                    let Some(sort) = self.sort_cell(by, &mut calc, instance, &partition) else {
                        ok = false;
                        resolved.push(Resolved::Cell(String::new()));
                        continue;
                    };
                    Some(sort)
                }
            };
            let arg = request.arg.clone().map(|a| substitute(a, &resolved, start));
            let next = match (request.function, arg) {
                (None, Some(arg)) if addressing.is_empty() => Resolved::Expr(arg),
                (None, Some(arg)) => {
                    let k = calc.totals.len();
                    let value_type = arg.value_type;
                    calc.totals.push(PendingTotal {
                        body: arg,
                        addressing,
                        partition,
                    });
                    Resolved::Expr(typed(
                        value_type,
                        true,
                        ExprNode::Aggregate {
                            function: AggregateFunction::Sum,
                            arg: Box::new(typed(
                                value_type,
                                true,
                                ExprNode::Lod {
                                    name: total_name(k),
                                },
                            )),
                            percentile: None,
                        },
                    ))
                }
                (None, None) => {
                    ok = false;
                    Resolved::Cell(String::new())
                }
                (Some(function), arg) => {
                    let measure = arg.map_or_else(String::new, |a| calc.cell(a, &instance.id));
                    Resolved::Cell(calc.step(PendingStep {
                        plan: TableCalcPlan {
                            name: String::new(),
                            instance: instance.id.clone(),
                            function,
                            measure,
                            order_by: Vec::new(),
                            ranks: Vec::new(),
                            aliased: Vec::new(),
                            partition_by: Vec::new(),
                            frame: request.frame.clone(),
                            offset: request.offset,
                            descending: request.descending,
                            sort: sort.map(|s| unique_rank_ties(s, function)),
                            expr: None,
                            completed: Vec::new(),
                        },
                        addressing,
                        partition,
                        completed,
                    }))
                }
            };
            resolved.push(next);
        }
        if !ok {
            return None;
        }
        let expr = substitute(expr, &resolved, start);
        calc.value_type = Some(expr.value_type);
        if has_cell(&expr) {
            calc.output = Some(calc.cell(expr.clone(), &instance.id));
        }
        Some((expr, calc))
    }

    /// The compute-using setting of the table-calculation field `field` on `instance`.
    fn setting(
        &mut self,
        instance: &'a ColumnInstance,
        field: &NodeId,
    ) -> Option<&'a TableCalcSetting> {
        let own = instance.field.as_ref() == Some(field);
        let found = instance.table_calcs.iter().find(|s| {
            s.quick.is_none()
                && match s.field.as_ref().and_then(|f| f.field.as_ref()) {
                    Some(f) => f == field,
                    None => own,
                }
        });
        if found.is_none() {
            self.block(
                b::TABLE_CALC_ORDERING.member("default"),
                Some(&instance.id),
                "a table calculation has no compute-using setting, and Tableau's default \
                 addressing is not established",
            );
        }
        found
    }

    /// The addressing and the partition of a table calculation, as dimension instances of the
    /// grain; `ordered` when its value depends on the order of the addressing, which must
    /// then have a verified mapping.
    pub(super) fn addressing(
        &mut self,
        instance: &ColumnInstance,
        setting: &TableCalcSetting,
        ordered: bool,
    ) -> Option<(Vec<NodeId>, Vec<NodeId>, Option<MeasureSort>)> {
        let node = Some(&instance.id);
        // "At the level" of one of several addressing fields changes which marks a calculation
        // runs across; how Tableau computes it is not established, and planning it as the
        // deepest level gives wrong values (a public flow diagram's two running positions came
        // out equal).
        if setting.options.level_address.is_some() {
            self.block(
                b::TABLE_CALC_ORDERING.member("atLevel"),
                node,
                "a table calculation is computed at a level of its addressing, which is not \
                 planned",
            );
            return None;
        }
        let ws = self.ws;
        let model = self.model;
        let grain = self.grain_in_usage_order();
        let on_shelf = |shelf: Place| -> Vec<NodeId> {
            let mut out: Vec<NodeId> = Vec::new();
            for usage in &ws.usages {
                if usage.place != shelf {
                    continue;
                }
                if let Some(id) = &usage.field.instance
                    && grain.contains(&id)
                    && !out.contains(id)
                {
                    out.push(id.clone());
                }
            }
            out
        };
        // The marks-card dimensions of the panes that draw the calculation.
        let drawn: Vec<usize> = ws
            .usages
            .iter()
            .filter(|u| u.field.instance.as_ref() == Some(&instance.id))
            .filter_map(|u| match u.place {
                Place::Encoding { pane, .. } | Place::Axis { pane } => Some(pane),
                _ => None,
            })
            .collect();
        let in_drawn = |g: &NodeId| {
            drawn.is_empty()
                || ws
                    .grain
                    .panes
                    .iter()
                    .any(|p| drawn.contains(&p.pane) && p.dimensions.contains(g))
        };
        let addressing = match &setting.ordering {
            Some(o @ (OrderingType::Rows | OrderingType::Columns)) => {
                let (along, across) = if *o == OrderingType::Rows {
                    (on_shelf(Place::Columns), on_shelf(Place::Rows))
                } else {
                    (on_shelf(Place::Rows), on_shelf(Place::Columns))
                };
                let marks: Vec<NodeId> = grain
                    .iter()
                    .filter(|g| !along.contains(g) && !across.contains(g) && in_drawn(g))
                    .map(|g| (*g).clone())
                    .collect();
                // Marks-card dimensions partition a calculation along a shelf that has
                // dimensions, and are its addressing when that shelf has none, whether or not
                // the other shelf has any: Tableau computes across the marks of each cell. A
                // marks-card dimension whose group runs along the shelf is addressed with its
                // group: Tableau computes across the members of each group's marks. Along a
                // shelf with dimensions, a percent of total on stacking marks addresses the
                // other marks-card dimensions (each stacked segment's share of the table); any
                // other calculation on marks that do not stack partitions by them; the two
                // other combinations are not established.
                if along.is_empty() {
                    if self.options.deviation == Some(Deviation::MarksCardPartitions) {
                        along
                    } else {
                        marks
                    }
                } else {
                    let mut out = along;
                    let (bases, rest): (Vec<NodeId>, Vec<NodeId>) = marks
                        .into_iter()
                        .partition(|m| out.iter().any(|a| is_group_of(model, a, m)));
                    if self.options.deviation != Some(Deviation::GroupBasePartitions) {
                        out.extend(bases);
                    }
                    // A marks-card dimension that cannot split a mark asks nothing. One of
                    // literals and parameters has one member under the planned state:
                    // partitioning by it and addressing it give the same values. An instance
                    // of a shelf dimension's field by the same derivation, or of a calculation
                    // that only copies that field, has that dimension's members, and goes where
                    // that dimension goes (a percent of total on a line, coloured by its own
                    // axis field: G1 on a public survey; on shapes with a copy of the shelf's
                    // dimension on detail: G1 on a public hospital dashboard).
                    let (same, rest): (Vec<NodeId>, Vec<NodeId>) = rest
                        .into_iter()
                        .filter(|m| {
                            !is_constant_dimension(model, m)
                                && !across.iter().any(|s| same_field(model, s, m))
                        })
                        .partition(|m| out.iter().any(|s| same_field(model, s, m)));
                    out.extend(same);
                    if !rest.is_empty() {
                        let percent = setting.quick == Some(TableCalcType::PctTotal);
                        match (percent, self.marks_stack(&drawn)) {
                            (true, Some(true)) => {
                                if self.options.deviation != Some(Deviation::MarksCardPartitions) {
                                    out.extend(rest);
                                }
                            }
                            (false, Some(false)) => {}
                            (_, stacks) => {
                                let marks = match stacks {
                                    Some(true) => "stacking marks",
                                    Some(false) => "marks that do not stack",
                                    None => "marks whose type is not established",
                                };
                                let calc = if percent {
                                    "a percent of total"
                                } else {
                                    "a table calculation other than a percent of total"
                                };
                                self.block(
                                    b::TABLE_CALC_ORDERING.member("marksCard"),
                                    node,
                                    format!(
                                        "{calc} along a shelf with dimensions, on {marks} split \
                                         by a marks-card dimension: whether Tableau partitions \
                                         by that dimension or addresses it is not established"
                                    ),
                                );
                                return None;
                            }
                        }
                    }
                    out
                }
            }
            Some(OrderingType::Field) => {
                let listed: Vec<_> = if setting.addressing.is_empty() {
                    setting.ordering_field.iter().collect()
                } else {
                    setting.addressing.iter().collect()
                };
                let mut out: Vec<NodeId> = Vec::new();
                for r in listed {
                    // Measure Names is never a dimension of the grain, so an addressing that
                    // names it is refused here, before it would read as outside the grain.
                    if r.field
                        .as_ref()
                        .and_then(|f| model.field(f))
                        .is_some_and(|f| f.kind == FieldKind::MeasureNames)
                    {
                        self.block(
                            b::TABLE_CALC_ORDERING.member("measureNames"),
                            node,
                            "a table calculation computes along Measure Names",
                        );
                        return None;
                    }
                    // An addressing field names a field, or a column instance of one; a
                    // field stands for the one dimension of the view that is an instance of it.
                    let by_field = || {
                        let field = r.field.as_ref()?;
                        let mut of_field = grain.iter().filter(|id| {
                            model.instance(id).and_then(|i| i.field.as_ref()) == Some(field)
                        });
                        match (of_field.next(), of_field.next()) {
                            (Some(id), None) => Some(*id),
                            _ => None,
                        }
                    };
                    match r
                        .instance
                        .as_ref()
                        .filter(|id| grain.contains(id))
                        .or_else(by_field)
                    {
                        Some(id) => {
                            if !out.contains(id) {
                                out.push(id.clone());
                            }
                        }
                        None => {
                            let computed = r
                                .field
                                .as_ref()
                                .and_then(|id| model.field(id))
                                .and_then(|f| f.calc.as_ref())
                                .and_then(|c| c.level)
                                == Some(CalcLevel::TableCalc);
                            let (member, message) = if computed {
                                (
                                    "computedDimension",
                                    "a table calculation addresses another table calculation, \
                                     which is not a dimension: there is no column to partition \
                                     or order by",
                                )
                            } else {
                                (
                                    "outsideGrain",
                                    "a table calculation addresses a field that is not a \
                                     dimension of the view",
                                )
                            };
                            self.block(b::TABLE_CALC_ORDERING.member(member), node, message);
                            return None;
                        }
                    }
                }
                out
            }
            // Cell: each cell of the table, which the shelves' dimensions (continuous ones
            // included) make, is a partition; the calculation runs across the marks of the cell,
            // its marks-card dimensions (a public line chart's percent of total, coloured by two
            // dimensions over a continuous year: G1 against Tableau).
            Some(OrderingType::CellInPane) => {
                let (rows, columns) = (on_shelf(Place::Rows), on_shelf(Place::Columns));
                grain
                    .iter()
                    .filter(|g| !rows.contains(g) && !columns.contains(g) && in_drawn(g))
                    .map(|g| (*g).clone())
                    .collect()
            }
            other => {
                let name = other.as_ref().map_or("default", |o| o.as_xml()).to_owned();
                self.block(
                    b::TABLE_CALC_ORDERING.member(&name),
                    node,
                    format!("computing along '{name}' is not planned yet"),
                );
                return None;
            }
        };
        let measure_names = |id: &NodeId| {
            model
                .instance(id)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .is_some_and(|f| f.kind == FieldKind::MeasureNames)
        };
        if addressing.iter().any(measure_names) {
            self.block(
                b::TABLE_CALC_ORDERING.member("measureNames"),
                node,
                "a table calculation computes along Measure Names",
            );
            return None;
        }
        // A discrete aggregate on a shelf before a dimension the calculation addresses, other
        // than a table calculation's own headers, makes outer headers of its values, and
        // Tableau orders the marks by them, ascending, before the dimensions inside them (an
        // `INDEX()` filter under a discrete aggregate on columns: G1 against Tableau on a public
        // workbook). After the addressed dimensions, or on the other shelf, it orders nothing
        // the calculation runs along (a table calculation down rows of dimensions that end in
        // discrete aggregates: G1 against Tableau on a public workbook).
        let discrete = |id: &NodeId| {
            !self.table_calc_measure(id)
                && model
                    .instance(id)
                    .is_some_and(|i| i.role == ViewRole::Measure && i.continuous == Some(false))
        };
        let mut outer: Vec<NodeId> = Vec::new();
        for place in [Place::Rows, Place::Columns] {
            let mut before: Vec<&NodeId> = Vec::new();
            for id in ws
                .usages
                .iter()
                .filter(|u| u.place == place)
                .filter_map(|u| u.field.instance.as_ref())
            {
                if addressing.contains(id) {
                    for d in before.drain(..) {
                        if !outer.contains(d) {
                            outer.push(d.clone());
                        }
                    }
                } else if discrete(id) {
                    before.push(id);
                }
            }
        }
        if self.options.deviation == Some(Deviation::DiscreteAggregateIgnored) {
            outer.clear();
        }
        // Measure Names in the partition needs nothing: every calculation is computed per
        // measure before the measures are stacked.
        let partition: Vec<NodeId> = grain
            .into_iter()
            .filter(|g| !addressing.contains(g) && !measure_names(g))
            .cloned()
            .collect();
        // Addressing a group while its own field partitions leaves one member per partition:
        // every partition is one group, whatever the calculation. Whether Tableau computes that
        // is not established.
        if self.options.deviation != Some(Deviation::GroupBasePartitions)
            && addressing
                .iter()
                .any(|a| partition.iter().any(|p| is_group_of(model, a, p)))
        {
            self.block(
                b::TABLE_CALC_ORDERING.member("groupBase"),
                node,
                "a table calculation computes along a group while the field it groups \
                 partitions it",
            );
            return None;
        }
        let sort = if ordered {
            let unpartitioned = partition.iter().all(|p| is_constant_dimension(model, p));
            self.check_order(setting, &addressing, &partition, unpartitioned, node)?
        } else {
            None
        };
        let sort = match outer.as_slice() {
            [] => sort,
            outer => self.discrete_order(outer, &addressing, &partition, ordered, sort, node)?,
        };
        Some((addressing, partition, sort))
    }

    /// The order a table calculation runs in inside the headers of the discrete aggregates
    /// `outer`: Tableau orders the marks by the aggregate's values, ascending, and the marks of
    /// one header by the addressing (four captured worksheets of a public workbook, in two
    /// states each: the mark at position n of that order is Tableau's on all eight). It is
    /// planned as the calculation's own sort, whose guard refuses a null value, where one
    /// aggregate precedes the one dimension the calculation runs along and nothing else orders
    /// or partitions it; how the headers partition a calculation, or combine with a sort, is
    /// not established.
    fn discrete_order(
        &mut self,
        outer: &[NodeId],
        addressing: &[NodeId],
        partition: &[NodeId],
        ordered: bool,
        sort: Option<MeasureSort>,
        node: Option<&NodeId>,
    ) -> Option<Option<MeasureSort>> {
        let why = match (outer, addressing) {
            _ if !partition.is_empty() => Some("the calculation is partitioned"),
            ([_], [_])
                if sort.is_some()
                    || ordered
                        && addressing
                            .iter()
                            .any(|id| self.manual_ranks.contains_key(id)) =>
            {
                Some("the view or the calculation also sorts the addressing")
            }
            ([using], [_]) if self.view_sorted(using) => {
                Some("the view sorts the aggregate's headers")
            }
            ([_], [_]) => None,
            ([_], _) => Some("the calculation runs along several dimensions"),
            _ => Some("several discrete aggregates precede the addressing"),
        };
        if let Some(why) = why {
            let id = &outer[0];
            self.block(
                b::TABLE_CALC_ORDERING.member("discreteAggregate"),
                node,
                format!(
                    "a table calculation along a dimension inside the headers of a discrete \
                     aggregate ('{id}'), and {why}: how the headers partition or order the \
                     calculation then is not established"
                ),
            );
            return None;
        }
        if !ordered {
            return Some(None);
        }
        let id = &addressing[0];
        let text = self.plain_text(id);
        let ties = (!((self.aliased(id) && !text) || (text && self.rank_text(id).is_err())))
            .then_some(TieOrder::Ascending);
        Some(Some(MeasureSort {
            using: outer[0].clone(),
            descending: false,
            ties,
            exclude: None,
        }))
    }

    /// Whether the marks of `panes` (every pane when empty) stack: a bar, an area or a pie
    /// splits into a segment per member of a marks-card dimension. `None` when the panes
    /// disagree or a type is not known. An `Automatic` mark is the type Tableau chooses
    /// (`crates/visual/src/infer.rs`, whose rule this follows without a dual axis's own axes).
    fn marks_stack(&self, panes: &[usize]) -> Option<bool> {
        let mut out = None;
        for pane in &self.ws.grain.panes {
            if !panes.is_empty() && !panes.contains(&pane.pane) {
                continue;
            }
            let stacks = match pane.mark.as_ref()? {
                MarkClass::Bar | MarkClass::Area | MarkClass::Pie => true,
                MarkClass::Automatic => self.automatic_is_bar()?,
                MarkClass::Unknown(_) => return None,
                _ => false,
            };
            if out.is_some_and(|o| o != stacks) {
                return None;
            }
            out = Some(stacks);
        }
        out
    }

    /// Whether Tableau draws an `Automatic` mark of this worksheet as a bar: not a map, some
    /// continuous field on the shelves but not on both, no continuous date dimension across a
    /// continuous measure, and no date as the innermost header. `None` when an instance on the
    /// shelves is not known.
    pub(super) fn automatic_is_bar(&self) -> Option<bool> {
        let model = self.model;
        let entries = |shelf: &Place| -> Option<Vec<&ColumnInstance>> {
            self.ws
                .usages
                .iter()
                .filter(|u| &u.place == shelf)
                .map(|u| model.instance(u.field.instance.as_ref()?))
                .collect()
        };
        let (rows, columns) = (entries(&Place::Rows)?, entries(&Place::Columns)?);
        let field = |i: &ColumnInstance| i.field.as_ref().and_then(|f| model.field(f));
        let dated = |i: &ColumnInstance| {
            matches!(
                i.derivation,
                InstanceDerivation::DatePart { .. } | InstanceDerivation::DateTrunc { .. }
            ) || field(i)
                .is_some_and(|f| matches!(f.datatype, Some(DataType::Date | DataType::DateTime)))
        };
        // Measure Values is always continuous; its instance carries no type of its own.
        let continuous = |i: &&ColumnInstance| {
            i.continuous == Some(true)
                || field(i).is_some_and(|f| f.kind == FieldKind::MeasureValues)
        };
        if rows.iter().chain(&columns).any(|i| {
            field(i).is_some_and(|f| {
                matches!(
                    f.kind,
                    FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude
                )
            })
        }) {
            return Some(false);
        }
        let (r, c) = (rows.iter().any(continuous), columns.iter().any(continuous));
        if !r && !c {
            return Some(false);
        }
        let date_axis = |shelf: &[&ColumnInstance], other: &[&ColumnInstance]| {
            shelf
                .iter()
                .any(|i| continuous(i) && i.role == ViewRole::Dimension && dated(i))
                && other
                    .iter()
                    .any(|i| continuous(i) && i.role == ViewRole::Measure)
        };
        if date_axis(&rows, &columns) || date_axis(&columns, &rows) {
            return Some(false);
        }
        if r && c {
            return Some(false);
        }
        let headers = if r { &columns } else { &rows };
        let innermost = headers.iter().rev().find(|i| !continuous(i));
        Some(!innermost.is_some_and(|i| dated(i)))
    }

    /// The dimensions of the domain Tableau completes before a calculation that depends on
    /// positions; empty when it completes none. Tableau completes the domain of the discrete
    /// dimensions on rows and columns and of the addressing before a table calculation: every
    /// combination of their members becomes a row, holding no data, that counts for a position
    /// and is absent from the summary data (`docs/spikes/view-shape.md`, H-dens). A constant
    /// partition dimension adds no member to this grid. With every remaining dimension
    /// completed and at least two of them, the combinations that have no data would shift
    /// positions; the query has no such rows, so it checks that the result holds every
    /// combination of its members (guard `DomainCompletion`) and refuses otherwise.
    fn completed_domain(&self, addressing: &[NodeId], partition: &[NodeId]) -> Vec<NodeId> {
        let ws = self.ws;
        let model = self.model;
        let on_shelves = |id: &NodeId| {
            ws.usages.iter().any(|u| {
                matches!(u.place, Place::Rows | Place::Columns)
                    && u.field.instance.as_ref() == Some(id)
            }) && model
                .instance(id)
                .is_some_and(|i| i.continuous != Some(true))
        };
        let partition: Vec<&NodeId> = partition
            .iter()
            .filter(|p| !is_constant_dimension(model, p))
            .collect();
        let completed = addressing.len() + partition.len() >= 2
            && !addressing.is_empty()
            && partition.iter().all(|p| on_shelves(p));
        if !completed {
            return Vec::new();
        }
        let mut domain: Vec<NodeId> = Vec::new();
        for id in addressing.iter().chain(partition) {
            if !domain.contains(id) {
                domain.push(id.clone());
            }
        }
        domain
    }

    /// Whether the addressing's order has a verified mapping. Registers needed member ranks
    /// and returns the custom measure sort, if any.
    fn check_order(
        &mut self,
        setting: &TableCalcSetting,
        addressing: &[NodeId],
        partition: &[NodeId],
        unpartitioned: bool,
        node: Option<&NodeId>,
    ) -> Option<Option<MeasureSort>> {
        let mut sort = None;
        if setting.sort_direction.is_some() || setting.sort_using.is_some() {
            let using = setting.sort_using.as_ref().and_then(|u| u.instance.clone());
            match (using, setting.sort_direction.as_ref()) {
                // With every dimension of the view addressed, the measure's value at the
                // addressing is its value at the mark, whichever level Tableau sorts at.
                (Some(using), Some(direction)) if unpartitioned => {
                    // The order of ties under a calculation's own sort is not observed.
                    sort = Some(MeasureSort {
                        using,
                        descending: *direction == SortDirection::Descending,
                        ties: None,
                        exclude: None,
                    });
                }
                (Some(_), Some(_)) => {
                    self.block(
                        b::TABLE_CALC_SORT.raise(),
                        node,
                        "the table calculation's addressing is sorted within partitions, and \
                         the level the sort's measure is aggregated at is not established",
                    );
                    return None;
                }
                _ => {
                    self.block(
                        b::TABLE_CALC_SORT.raise(),
                        node,
                        "the table calculation's addressing is sorted, by no measure",
                    );
                    return None;
                }
            }
        }
        for id in addressing {
            let sorts = self.addressing_sorts(id)?;
            let text = self.plain_text(id);
            if sorts.sorted {
                if sort.is_none() {
                    let SortBy::Measure(mut by) =
                        self.view_sort(sorts, addressing, partition, unpartitioned, id)?
                    else {
                        continue;
                    };
                    // Ties follow the addressing's order: a text one only by its rank (of the
                    // alias text where its members have aliases), and without one the query
                    // refuses ties as before.
                    if by.ties.is_some()
                        && ((self.aliased(id) && !text) || (text && self.rank_text(id).is_err()))
                    {
                        by.ties = None;
                    }
                    sort = Some(by);
                    continue;
                }
                self.block(
                    b::TABLE_CALC_SORT.raise(),
                    Some(id),
                    sort_reason(
                        "the view sorts a dimension the table calculation addresses, and \
                         whether the calculation's own sort replaces the view's is not \
                         established",
                        sorts.by_default,
                    ),
                );
                return None;
            }
            // With a custom sort, the addressing's own order would only break ties, and the
            // query refuses ties.
            if sort.is_none()
                && self.aliased(id)
                && let Some(why) = self.alias_order_unplanned(id, text)
            {
                self.block(
                    b::TABLE_CALC_TEXT_ORDER.member("alias"),
                    Some(id),
                    format!(
                        "the table calculation runs along a dimension whose members have \
                         aliases, and Tableau orders such a dimension by the alias text: {why}"
                    ),
                );
                return None;
            }
            if text && sort.is_none() && !self.text_rank(id) {
                return None;
            }
        }
        Some(sort)
    }

    /// Why a table calculation cannot be planned along the dimension `id` whose members have
    /// aliases, or None where a rank of the alias text orders it ([`Self::rank_text`] gives
    /// it), or where no rank applies, which [`Self::text_rank`] blocks by its own name. Tableau
    /// orders such a dimension by the alias text; how it orders aliases among members that
    /// are not text, and two members that share an alias, is not established.
    fn alias_order_unplanned(&mut self, id: &NodeId, text: bool) -> Option<String> {
        if !text {
            return Some(
                "the members are not text, and how Tableau orders their aliases among them is \
                 not established"
                    .to_owned(),
            );
        }
        let aliases = self.alias_pairs(id);
        for (i, (_, alias)) in aliases.iter().enumerate() {
            if aliases[i + 1..]
                .iter()
                .any(|(_, other)| other.to_lowercase() == alias.to_lowercase())
            {
                return Some(
                    "two members share an alias, and the order Tableau gives them is not \
                     established"
                        .to_owned(),
                );
            }
        }
        None
    }

    /// The members of the dimension `id` and their aliases, where they differ, but for the
    /// null member's: a null member is refused by its rank's guard.
    fn alias_pairs(&self, id: &NodeId) -> Vec<(String, String)> {
        self.model
            .instance(id)
            .and_then(|i| i.field.as_ref())
            .and_then(|f| self.model.field(f))
            .map(|f| {
                f.aliases
                    .iter()
                    .filter(|(member, _)| member.as_str() != "%null%")
                    .map(|(member, alias)| (member.clone(), alias.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether the dimension `id` is ordered by a rank of its alias text: aliased, and not
    /// under the deviation that orders it by the stored text.
    fn alias_ranked(&self, id: &NodeId) -> bool {
        self.aliased(id) && self.options.deviation != Some(Deviation::AliasOrderIgnored)
    }

    /// The text columns of the dimensions `ids` that a calculation without a custom sort
    /// orders by a rank of their alias text ([`TableCalcPlan::aliased`]), in the order of
    /// `ids`.
    fn aliased_columns(&self, dimensions: &[Dimension], ids: &[NodeId]) -> Vec<AliasedColumn> {
        let mut out = Vec::new();
        for id in ids {
            if !self.alias_ranked(id) {
                continue;
            }
            let (Some(column), Some(rank)) = (
                dimensions
                    .iter()
                    .find(|d| &d.instance == id)
                    .map(|d| d.column.clone()),
                self.ranks.get(id),
            ) else {
                continue;
            };
            let aliased = AliasedColumn {
                column,
                rank: rank.clone(),
            };
            if !out.contains(&aliased) {
                out.push(aliased);
            }
        }
        out
    }

    /// Whether the dimension `id` shows its members by aliases that differ from them: its
    /// default order is then the alias text's ([`Field::aliases`]). Measure Names and the
    /// fields Tableau generates order otherwise.
    fn aliased(&self, id: &NodeId) -> bool {
        let Some(instance) = self.model.instance(id) else {
            return false;
        };
        matches!(instance.derivation, InstanceDerivation::None)
            && instance
                .field
                .as_ref()
                .and_then(|f| self.model.field(f))
                .is_some_and(|f| !f.aliases.is_empty() && !f.kind.is_generated())
    }

    /// Orders the text dimension `id` by a rank column ([`ColumnDefinition::Rank`]): the
    /// staged column it copies, ranked by the Spark collation that orders as the workbook's
    /// declared collation does ([`spark_collation`]). Blocks, and returns false, where no rank
    /// applies: a calculated text, an undeclared collation or one with no Spark equivalent.
    fn text_rank(&mut self, id: &NodeId) -> bool {
        match self.rank_text(id) {
            Ok(()) => true,
            Err((member, message)) => {
                self.block(b::TABLE_CALC_TEXT_ORDER.member(member), Some(id), message);
                false
            }
        }
    }

    /// [`Self::text_rank`] without the blocker: the member of `tableCalcTextOrder` and the
    /// message where no rank applies.
    fn rank_text(&mut self, id: &NodeId) -> Result<(), (&'static str, String)> {
        if self.ranks.contains_key(id) {
            return Ok(());
        }
        let represents: Vec<&ModelColumn> = self
            .design
            .columns
            .iter()
            .filter(|c| c.represents.contains(id))
            .collect();
        let staged = represents
            .iter()
            .find_map(|c| match &c.definition {
                ColumnDefinition::Copy { column } => Some(Ok(column.clone())),
                _ => None,
            })
            .or_else(|| represents.first().map(|c| Err(c.name.clone())));
        let (member, message) = match staged {
            Some(Ok(delta)) => {
                let binding = self.lowering.binding();
                let relation = &self.design.relation;
                let declared = binding
                    .fields
                    .values()
                    .find(|f| &f.relation == relation && f.delta_name == delta)
                    .and_then(|f| f.collation.clone());
                match declared.as_deref().map(|c| (c, spark_collation(c))) {
                    Some((_, Some(collation))) => {
                        let aliases = if self.alias_ranked(id) {
                            self.alias_pairs(id).into_iter().collect()
                        } else {
                            BTreeMap::new()
                        };
                        let rank = self.design.rank_column(&delta, collation, aliases);
                        self.ranks.insert(id.clone(), rank);
                        return Ok(());
                    }
                    Some((declared, None)) => (
                        "collation",
                        format!(
                            "ordering by text follows the collation {declared}, which no \
                             Spark collation orders as Tableau does"
                        ),
                    ),
                    None => (
                        "undeclared",
                        "ordering by text follows a collation the workbook does not declare"
                            .to_owned(),
                    ),
                }
            }
            Some(Err(name)) => (
                "calculation",
                format!(
                    "ordering by text follows a collation, and the text of {name} is computed, \
                     not staged"
                ),
            ),
            None => (
                "calculation",
                "ordering by text follows a collation, and the text is not a staged column"
                    .to_owned(),
            ),
        };
        Err((member, message))
    }

    /// The columns of the dimensions `ids`, each text column a rank orders ([`Self::ranks`])
    /// preceded by its rank, and those ranks.
    fn ranked_columns(
        &self,
        dimensions: &[Dimension],
        ids: &[NodeId],
        manual: bool,
    ) -> (Vec<ColumnRef>, Vec<ColumnRef>) {
        let mut out: Vec<ColumnRef> = Vec::new();
        let mut ranks: Vec<ColumnRef> = Vec::new();
        for column in columns_of(dimensions, ids) {
            let rank = dimensions
                .iter()
                .filter(|d| d.column == column && ids.contains(&d.instance))
                .find_map(|d| {
                    if manual && let Some(rank) = self.manual_ranks.get(&d.instance) {
                        Some(ColumnRef {
                            table: String::new(),
                            column: rank.name.clone(),
                        })
                    } else {
                        self.ranks.get(&d.instance).cloned()
                    }
                });
            if let Some(rank) = rank
                && !out.contains(&rank)
            {
                out.push(rank.clone());
                ranks.push(rank);
            }
            out.push(column);
        }
        (out, ranks)
    }

    /// Whether a sort of the view other than the dimension's own order names the instance
    /// `id`, as the field sorted or (through its usage) the one sorted by.
    fn view_sorted(&self, id: &NodeId) -> bool {
        let ws = self.ws;
        ws.sorts
            .iter()
            .any(|s| reorders(s) && s.field.as_ref() == Some(id))
            || ws.usages.iter().any(|u| match &u.place {
                Place::Sort { sort } => {
                    u.field.instance.as_ref() == Some(id)
                        && ws.sorts.iter().find(|s| s.id == *sort).is_none_or(reorders)
                }
                _ => false,
            })
    }

    fn default_sort(
        &self,
        id: &NodeId,
        accepts: impl Fn(&ViewSort, bool) -> bool,
    ) -> Option<&'a ViewSort> {
        let instance = self.model.instance(id)?;
        let field = self.model.field(instance.field.as_ref()?)?;
        let source = self
            .model
            .datasources
            .iter()
            .find(|ds| ds.name == instance.datasource)?;
        source.default_sorts.iter().find(|sort| {
            sort.field
                .as_ref()
                .and_then(|id| self.model.instance(id))
                .is_some_and(|target| {
                    target.field == instance.field
                        && accepts(
                            sort,
                            target.name == field.name || target.derivation == instance.derivation,
                        )
                })
        })
    }

    fn addressing_sorts(&mut self, id: &NodeId) -> Option<AddressingSorts<'a>> {
        let ws = self.ws;
        let view = ws.sorts.iter().filter(|s| s.field.as_ref() == Some(id));
        let no_view_sort = || {
            view.clone().next().is_none()
                && !ws.usages.iter().any(|u| {
                    matches!(u.place, Place::Sort { .. }) && u.field.instance.as_ref() == Some(id)
                })
        };
        if self
            .default_sort(id, |sort, matches| !matches && reorders(sort))
            .is_some()
            && no_view_sort()
        {
            self.block(
                b::TABLE_CALC_SORT.raise(),
                Some(id),
                sort_reason(DEFAULT_SORT_OTHER_INSTANCE, true),
            );
            return None;
        }
        let default = self
            .default_sort(id, |_, matches| matches)
            .filter(|s| reorders(s));
        if let Some(default) = default {
            if view.clone().any(|sort| !reorders(sort)) {
                self.block(b::TABLE_CALC_SORT.raise(), Some(id), DEFAULT_SORT_CONFLICT);
                return None;
            }
            if no_view_sort() {
                return Some(AddressingSorts {
                    sorts: vec![default],
                    sorted: true,
                    by_default: true,
                });
            }
        }
        Some(AddressingSorts {
            sorts: view.filter(|s| reorders(s)).collect(),
            sorted: self.view_sorted(id),
            by_default: false,
        })
    }

    /// Whether the instance `id` shows a text field's own values.
    fn plain_text(&self, id: &NodeId) -> bool {
        let instance = self.model.instance(id);
        instance
            .and_then(|i| i.field.as_ref())
            .and_then(|f| self.model.field(f))
            .is_some_and(|f| f.datatype.as_ref().is_some_and(|t| t.as_xml() == "string"))
            && matches!(
                instance.map(|i| &i.derivation),
                Some(InstanceDerivation::None)
            )
    }

    /// The order a view sort gives the dimension a calculation addresses. Tableau runs a
    /// calculation along the view's order of its addressing ("without any sorting with regard
    /// to value" means the calculation adds no order of its own), so a view sort by a measure
    /// is the calculation's order. The sort key is read at the mark for a nested shelf sort
    /// and across partitions for a non-nested field sort; they agree over the whole grain.
    fn view_sort(
        &mut self,
        sorts: AddressingSorts<'a>,
        addressing: &[NodeId],
        partition: &[NodeId],
        unpartitioned: bool,
        id: &NodeId,
    ) -> Option<SortBy> {
        let message = match sorts.sorts.as_slice() {
            [sort] => match (sort.kind, &sort.using, &sort.direction) {
                (ViewSortKind::Manual, _, _) => {
                    match self.manual_rank(id, sort, sorts.by_default) {
                        Ok(()) => return Some(SortBy::Manual),
                        Err(message) => message,
                    }
                }
                // A text dimension's default order is the collation's, but an alphabetic sort
                // descending runs a calculation from the last member (a captured public
                // workbook: a running sum along an alphabetic sort descending starts at the
                // last member), and how an alphabetic sort orders members that are not text,
                // or have aliases, is not established.
                (ViewSortKind::Alphabetic, _, _) => {
                    "the view sorts the addressing alphabetically, which is not planned yet"
                }
                // Ascending, it is the order without a sort ([`reorders`]).
                (ViewSortKind::Natural, _, _) => {
                    "the view sorts the addressing in data source order, descending, which is \
                     not planned yet"
                }
                (_, Some(using), Some(direction))
                    if addressing.len() == 1
                        && (unpartitioned
                            || sort.kind == ViewSortKind::Shelf
                                && sort.innermost == Some(true)
                                && self.nested_sort_partition(id, partition)) =>
                {
                    let descending = *direction == SortDirection::Descending;
                    return Some(SortBy::Measure(MeasureSort {
                        using: using.clone(),
                        descending,
                        ties: view_sort_ties(sort.kind, descending),
                        exclude: None,
                    }));
                }
                (ViewSortKind::Computed | ViewSortKind::Shelf, Some(using), Some(direction))
                    if addressing.len() == 1
                        && (sort.kind == ViewSortKind::Computed
                            || sort.innermost != Some(true)) =>
                {
                    let descending = *direction == SortDirection::Descending;
                    return Some(SortBy::Measure(MeasureSort {
                        using: using.clone(),
                        descending,
                        ties: view_sort_ties(sort.kind, descending),
                        exclude: Some(ExcludeSort {
                            addressing: id.clone(),
                            by_default: sorts.by_default,
                        }),
                    }));
                }
                (_, Some(_), Some(_)) if unpartitioned => {
                    "the view sorts one of several dimensions the table calculation addresses, \
                     and the order of the others within it is not established"
                }
                (_, Some(_), Some(_)) => SORT_WITHIN_PARTITIONS,
                _ => "the view sorts the addressing by no measure, or in no direction",
            },
            _ => "a sort changes the order the table calculation runs in",
        };
        self.block(
            b::TABLE_CALC_SORT.raise(),
            Some(id),
            sort_reason(message, sorts.by_default),
        );
        None
    }

    fn manual_rank(
        &mut self,
        id: &NodeId,
        sort: &ViewSort,
        by_default: bool,
    ) -> Result<(), &'static str> {
        if self.manual_ranks.contains_key(id) {
            return Ok(());
        }
        let column = self
            .design
            .columns
            .iter()
            .find(|c| c.represents.contains(id))
            .ok_or("a manual order on a dimension the model holds no column for")?;
        let mut raw = sort.members.iter().collect::<Vec<_>>();
        if by_default && self.options.deviation == Some(Deviation::DefaultSortIgnored) {
            raw.sort_unstable();
        }
        let mut members = Vec::new();
        let mut spellings = BTreeSet::new();
        for raw in raw {
            let member = if raw == "%null%" {
                Literal::Null
            } else {
                member_literal(raw, column.value_type).ok_or(
                    "a manual order lists a member the planner cannot read as the field's type",
                )?
            };
            if let Literal::String { value } = &member
                && !spellings.insert(value.to_lowercase())
            {
                return Err("a manual order lists two members that differ only in case");
            }
            members.push(member);
        }
        let rank = ManualRank {
            column: self.design.column_ref(&column.name),
            name: format!("@w{}manual", self.manual_ranks.len() + 1),
            members,
        };
        self.manual_ranks.insert(id.clone(), rank);
        Ok(())
    }

    fn nested_sort_partition(&self, id: &NodeId, partition: &[NodeId]) -> bool {
        let mut shelves = self.ws.usages.iter().filter(|u| {
            matches!(u.place, Place::Rows | Place::Columns) && u.field.instance.as_ref() == Some(id)
        });
        let Some(shelf) = shelves.next() else {
            return false;
        };
        if shelves.next().is_some() {
            return false;
        }
        let outer: Vec<_> = self
            .ws
            .usages
            .iter()
            .filter(|u| u.place == shelf.place)
            .filter_map(|u| u.field.instance.as_ref())
            .take_while(|field| *field != id)
            .collect();
        partition.iter().all(|p| {
            is_constant_dimension(self.model, p)
                || outer.contains(&p)
                    && !self.ws.usages.iter().any(|u| {
                        u.field.instance.as_ref() == Some(p)
                            && u.place != shelf.place
                            && matches!(
                                u.place,
                                Place::Rows | Place::Columns | Place::Encoding { .. }
                            )
                    })
        })
    }

    pub(super) fn refuse_exclude_sort(&mut self, sort: &ExcludeSort) {
        self.block(
            b::TABLE_CALC_SORT.raise(),
            Some(&sort.addressing),
            sort_reason(SORT_WITHIN_PARTITIONS, sort.by_default),
        );
    }

    /// The hidden measure a custom sort orders by: a plain measure, never a table calculation.
    fn sort_cell(
        &mut self,
        by: MeasureSort,
        calc: &mut PendingCalc,
        instance: &ColumnInstance,
        partition: &[NodeId],
    ) -> Option<AddressingSort> {
        let model = self.model;
        let Some(using) = model.instance(&by.using) else {
            self.block(
                b::UNRESOLVED_INSTANCE.raise(),
                Some(&by.using),
                "a table calculation's sort has no column instance",
            );
            return None;
        };
        let before = self.blockers.len();
        let lower_before = self.lowering.blockers.len();
        let Some(measure) = self.measure(using) else {
            if let Some(exclude) = &by.exclude {
                self.blockers.truncate(before);
                self.lowering.blockers.truncate(lower_before);
                self.refuse_exclude_sort(exclude);
            }
            return None;
        };
        if measure.calc.is_some() || measure.running_sum.is_some() {
            if let Some(exclude) = &by.exclude {
                self.blockers.truncate(before);
                self.lowering.blockers.truncate(lower_before);
                self.refuse_exclude_sort(exclude);
            } else {
                self.block(
                    b::TABLE_CALC_SORT.raise(),
                    Some(&by.using),
                    "a table calculation's addressing is sorted by a table calculation",
                );
            }
            return None;
        }
        let expr = if let Some(exclude) = by.exclude
            && self.options.deviation != Some(Deviation::ComputedSortAtMark)
        {
            let k = calc.totals.len();
            let value_type = measure.expr.value_type;
            calc.totals.push(PendingTotal {
                body: measure.expr,
                addressing: vec![exclude.addressing.clone()],
                partition: partition.to_vec(),
            });
            calc.sort_totals.insert(k, exclude);
            total_value(k, value_type)
        } else {
            measure.expr
        };
        Some(AddressingSort {
            measure: calc.cell(expr, &instance.id),
            descending: by.descending,
            ties: by.ties,
        })
    }

    /// The plan of the running sum `name` of the measure `measure`: ordered along the
    /// addressing dimensions and partitioned by the others.
    pub(super) fn running_sum_plan(
        &self,
        rs: &RunningSum,
        dimensions: &[Dimension],
        name: String,
        instance: NodeId,
        measure: String,
    ) -> TableCalcPlan {
        let (order_by, ranks) = self.ranked_columns(dimensions, &rs.order_by, true);
        let aliased = self.aliased_columns(dimensions, &rs.order_by);
        let mut partition_by: Vec<ColumnRef> = self
            .ranked_columns(dimensions, &rs.partition_by, false)
            .0
            .into_iter()
            .filter(|c| !order_by.contains(c))
            .collect();
        if self.options.deviation == Some(Deviation::RunningSumUnpartitioned) {
            partition_by.clear();
        }
        let mut plan = TableCalcPlan {
            name,
            instance,
            function: TableCalcFunction::RunningSum,
            measure,
            order_by,
            ranks,
            aliased,
            partition_by,
            frame: None,
            offset: None,
            descending: false,
            sort: None,
            expr: None,
            completed: Vec::new(),
        };
        self.deviate(&mut plan);
        plan
    }

    /// Blocks a table calculation that the emitter writes as a window from one end of its
    /// partition to the current row, computed row by row, when its partitions can hold more rows
    /// than that form is measured within budget at ([`crate::dax::running::quadratic`]).
    ///
    /// The bound is from staging's counts: the rows of a partition are at most the product of
    /// the distinct values (a null counting as one) of the grain columns it runs along, and of
    /// the table's rows; the cost is the sum over partitions of their rows squared, at most the
    /// rows of the largest partition times the rows of the result. Filters can only lower it.
    /// Without counts for those columns there is no bound, and nothing is blocked: an offline
    /// plan, a derived column.
    pub(super) fn check_quadratic_windows(&mut self, query: &QueryPlan) {
        let rows = self.table_rows();
        let product = |columns: &[&ColumnRef]| self.values_product(columns);
        // A rank column has no counts of its own; its dimension already bounds the rows.
        let ranked: Vec<&ColumnRef> = self.ranks.values().collect();
        let counted = |c: &&ColumnRef| !c.table.is_empty() && !ranked.contains(c);
        let mut found = Vec::new();
        for calc in &query.table_calcs {
            let Some(q) = crate::dax::running::quadratic(query, calc) else {
                continue;
            };
            let mut along: Vec<&ColumnRef> = calc.order_by.iter().filter(counted).collect();
            along.extend(query.group_by.iter().filter(|c| {
                counted(c) && !calc.order_by.contains(c) && !calc.partition_by.contains(c)
            }));
            let Some(mut largest) = product(&along) else {
                continue;
            };
            if let Some(r) = rows {
                largest = largest.min(r);
            }
            let partition: Vec<&ColumnRef> = calc.partition_by.iter().filter(counted).collect();
            let result = match (product(&partition), rows) {
                (Some(p), Some(r)) => p.saturating_mul(largest).min(r),
                (Some(p), None) => p.saturating_mul(largest),
                (None, Some(r)) => r,
                (None, None) => continue,
            };
            if largest.saturating_mul(result) > q.limit * q.limit {
                found.push((calc.instance.clone(), q, largest));
            }
        }
        for (instance, q, largest) in found {
            self.block(
                b::TABLE_CALC_QUADRATIC_WINDOW.raise(),
                Some(&instance),
                format!(
                    "{} over a window from one end of its partition to the current row is \
                     computed row by row, at a cost that grows with the square of the rows: a \
                     partition can hold up to {largest} rows here, and the form is measured \
                     within budget up to {}",
                    q.what, q.limit
                ),
            );
        }
    }

    /// The plan of a step, with its columns; `names` renames the placeholders it reads.
    pub(super) fn step_plan(
        &self,
        step: PendingStep,
        dimensions: &[Dimension],
        rename: &impl Fn(&str) -> Option<String>,
    ) -> TableCalcPlan {
        let mut plan = step.plan;
        if let Some(name) = rename(&plan.measure) {
            plan.measure = name;
        }
        if let Some(sort) = plan.sort.as_mut()
            && let Some(name) = rename(&sort.measure)
        {
            sort.measure = name;
        }
        plan.expr = plan.expr.map(|e| {
            map_expr(e, &mut |n| match &n.node {
                ExprNode::Cell { name } => match rename(name) {
                    Some(name) => typed(n.value_type, n.nullable, ExprNode::Cell { name }),
                    None => n,
                },
                _ => n,
            })
        });
        (plan.order_by, plan.ranks) = self.ranked_columns(dimensions, &step.addressing, true);
        // Under a sort, only a rank that breaks its ties is on the dimension.
        plan.aliased = self.aliased_columns(dimensions, &step.addressing);
        plan.partition_by = self
            .ranked_columns(dimensions, &step.partition, false)
            .0
            .into_iter()
            .filter(|c| !plan.order_by.contains(c))
            .collect();
        if self.options.deviation == Some(Deviation::TableCalcUnpartitioned) {
            plan.partition_by.clear();
        }
        plan.completed = columns_of(dimensions, &step.completed);
        self.deviate(&mut plan);
        plan
    }

    /// The deliberate violations of the order and the frame.
    fn deviate(&self, plan: &mut TableCalcPlan) {
        use TableCalcFunction as F;
        if plan.order_by.is_empty() {
            return;
        }
        match self.options.deviation {
            // A custom sort is reversed by its direction.
            Some(Deviation::TableCalcReversed) if plan.sort.is_some() => {
                if let Some(sort) = &mut plan.sort {
                    sort.descending = !sort.descending;
                }
            }
            Some(Deviation::TableCalcReversed) => match plan.function {
                F::RunningSum => {
                    plan.function = F::WindowSum;
                    plan.frame = Some(WindowFrame {
                        start: FrameBound::Current { offset: 0 },
                        end: FrameBound::Last,
                    });
                }
                F::Rank | F::RankDense | F::RankModified | F::RankUnique => {
                    plan.descending = !plan.descending;
                }
                F::Lookup => plan.offset = plan.offset.map(|o| -o),
                _ => {
                    if let Some(frame) = &mut plan.frame {
                        *frame = WindowFrame {
                            start: mirror(frame.end),
                            end: mirror(frame.start),
                        };
                    }
                }
            },
            Some(Deviation::TableCalcFrameOffByOne) => match plan.function {
                F::RunningSum => {
                    plan.function = F::WindowSum;
                    plan.frame = Some(WindowFrame {
                        start: FrameBound::First,
                        end: FrameBound::Current { offset: 1 },
                    });
                }
                F::Lookup => plan.offset = plan.offset.map(|o| o + 1),
                _ => {
                    if let Some(frame) = &mut plan.frame
                        && let FrameBound::Current { offset } = frame.end
                    {
                        frame.end = FrameBound::Current { offset: offset + 1 };
                    }
                }
            },
            Some(Deviation::TableCalcWholeWindowRunning)
                if plan.frame.is_none()
                    && matches!(
                        plan.function,
                        F::WindowSum
                            | F::WindowAvg
                            | F::WindowMin
                            | F::WindowMax
                            | F::WindowMedian
                            | F::WindowCount
                            | F::WindowStdev
                            | F::WindowStdevp
                            | F::WindowVar
                            | F::WindowVarp
                    ) =>
            {
                plan.frame = Some(WindowFrame {
                    start: FrameBound::First,
                    end: FrameBound::Current { offset: 0 },
                });
            }
            _ => {}
        }
    }
}
