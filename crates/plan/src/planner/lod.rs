//! Level-of-detail values: where each is computed (a model column, or the query at its own
//! grain with the filters it ignores and reapplies), the dynamic-FIXED check, and model
//! columns for the row-level parts of measures.

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::calc::LodKind;
use rfm_ir::plan::{
    BinaryOperator, ColumnDefinition, ColumnRef, ExprNode, FilterPredicate, Literal,
    LodRealization, LodValue, QueryFilter, ScalarFunction, ScalarType, TypedExpr, UnaryOperator,
};
use rfm_ir::semantic::{AggregateFunction, InstanceDerivation, Stage};

use super::design::unique;
use super::options::Deviation;
use super::worksheet::{Dimension, Sheet};
use crate::blockers as b;
use crate::dax::is_reserved_column;
use crate::expr::{field_label, to_window, typed};
use crate::sql::has_window;

impl<'a> Sheet<'a> {
    /// Blocks a FIXED expression lowered to a window, in a dimension or a filter, on a sheet
    /// with a context filter that, in the planned state, removes rows, unless the context
    /// filters can be computed over (rule L7, [`Self::context_rows`]): the value is computed
    /// after that filter, and a dimension or filter computed per query is not an approved form.
    /// Elsewhere such a value is computed in the query (see [`Self::lod_values`] and
    /// [`Self::columnize`]). A data source filter does not block: the derive step applies it
    /// before it computes any FIXED value.
    ///
    /// `early_windows` says whether a FIXED window was lowered before the context filters were
    /// known (a dimension's or a filter's); `rows` is what they keep, when computable. The first
    /// pass then asks for a second ([`Sheet::replan`]), which lowers every window over `rows`.
    pub(super) fn check_dynamic_fixed(
        &mut self,
        filters: &[QueryFilter],
        early_windows: bool,
        rows: Result<TypedExpr, &'static str>,
    ) {
        if !early_windows {
            return;
        }
        let reason = match (rows, &self.context_rows) {
            (Ok(rows), Some(preset)) if rows == *preset => return,
            (Ok(rows), None) => {
                self.replan = Some(rows);
                return;
            }
            (Ok(_), Some(_)) => "differs between the two passes",
            (Err(reason), _) => reason,
        };
        for filter in filters {
            if filter.stage == Stage::ContextFilter && filter.predicate != FilterPredicate::All {
                self.block(
                    b::DYNAMIC_FIXED.raise(),
                    Some(&filter.filter),
                    format!(
                        "a FIXED expression in a dimension or filter is computed after this \
                         context filter; it is a model column only over context filters fixed \
                         in the workbook (rule L7), and one of them {reason}"
                    ),
                );
            }
        }
    }

    /// Rule L7: the rows the context filters keep, as a condition on the staged row, when each
    /// context filter that removes rows is fixed in the workbook (no control, action, scenario,
    /// parameter, clock or filter input sets it) and keeps a member list or a range of a column
    /// of this model table that is not itself a FIXED value. A FIXED value computed after them
    /// is then a model column: a window over the rows that pass, null on the others (which the
    /// same filters remove from the query). Otherwise the reason, as a clause on one of the
    /// filters. Under the deviation `fixed-ignores-context-filters`, `TRUE`: the windows keep
    /// every row.
    pub(super) fn context_rows(&self, filters: &[QueryFilter]) -> Result<TypedExpr, &'static str> {
        let mut conditions: Vec<TypedExpr> = Vec::new();
        for f in filters
            .iter()
            .filter(|f| f.stage == Stage::ContextFilter && f.predicate != FilterPredicate::All)
        {
            let reason = if f.interactive || f.input.is_some() {
                Some("is set by a control a viewer can change")
            } else if !f.origin.is_workbook() {
                Some("is set by an action, a tooltip or a scenario")
            } else if f.parameter.is_some() {
                Some("is set by a parameter")
            } else if f.computed.is_some() {
                Some("is relative to the clock")
            } else if f.column.table != self.design.table {
                Some("tests another table")
            } else if f.order.is_some() {
                Some("compares text by a collation the derive step does not apply")
            } else {
                None
            };
            if let Some(reason) = reason {
                return Err(reason);
            }
            let Some(column) = self
                .design
                .columns
                .iter()
                .find(|c| c.name == f.column.column)
            else {
                return Err("tests a column the model table does not have");
            };
            let value = match &column.definition {
                ColumnDefinition::Copy { column: staged } => typed(
                    column.value_type,
                    true,
                    ExprNode::Source {
                        column: staged.clone(),
                    },
                ),
                ColumnDefinition::Derived { expr } if !has_window(expr) => expr.clone(),
                _ => return Err("tests a FIXED value or a key"),
            };
            conditions
                .push(keeps(&value, &f.predicate).ok_or("keeps neither members nor a range")?);
        }
        if self.options.deviation == Some(Deviation::FixedIgnoresContextFilters) {
            return Ok(boolean(true));
        }
        conditions
            .into_iter()
            .reduce(|a, b| binary(BinaryOperator::And, a, b))
            .ok_or("removes no rows")
    }

    /// Places every level-of-detail value the measures use.
    pub(super) fn lod_values(
        &mut self,
        group_by: &[ColumnRef],
        filters: &[QueryFilter],
        dimensions: &[Dimension],
    ) -> Vec<LodValue> {
        let requests = self.lowering.lods.clone();
        let mut out: Vec<LodValue> = Vec::new();
        let mut taken: BTreeSet<String> = self
            .design
            .columns
            .iter()
            .map(|c| c.name.to_ascii_lowercase())
            .collect();
        for request in requests {
            let mut dims: Vec<ColumnRef> = Vec::new();
            let mut columns: Vec<ColumnRef> = Vec::new();
            for (i, (field_id, expr)) in request.dimensions.iter().enumerate() {
                let column = match field_id {
                    Some(field_id) => {
                        let label = self
                            .model
                            .field(field_id)
                            .map_or_else(|| field_id.to_string(), field_label);
                        self.column(expr, &label, &[field_id])
                    }
                    None => {
                        let label = format!("{} (dimension {})", request.label, i + 1);
                        self.column(expr, &label, &[&request.calc])
                    }
                };
                if !dims.contains(&column) {
                    dims.push(column.clone());
                }
                columns.push(column);
            }
            let mut iterate: Vec<ColumnRef> = dims
                .iter()
                .filter(|d| !group_by.contains(d))
                .cloned()
                .collect();
            let name = unique(
                &format!("{} (lod)", request.label),
                |n| taken.contains(&n.to_ascii_lowercase()) || is_reserved_column(n),
                " ",
            );
            taken.insert(name.to_ascii_lowercase());
            let realization = match request.kind {
                LodKind::Fixed | LodKind::Table
                    if self.lowering.dynamic_fixed || request.lowered.is_some() =>
                {
                    self.dynamic_fixed(&request, &dims, group_by, filters)
                }
                LodKind::Fixed | LodKind::Table => {
                    let partition: Vec<TypedExpr> = if self.lowering.drop_fixed_partition {
                        Vec::new()
                    } else {
                        request.dimensions.iter().map(|(_, e)| e.clone()).collect()
                    };
                    let windowed = to_window(request.body.clone(), &partition);
                    let column = self.column(&windowed, &request.label, &[&request.calc]);
                    LodRealization::Column { column }
                }
                LodKind::Include => {
                    if self.options.deviation == Some(Deviation::IncludeAtViewGrain) {
                        iterate.clear();
                    }
                    let computed = self.lowering.params.computed_filters.clone();
                    let mut remove = Vec::new();
                    if self.options.deviation == Some(Deviation::LodIgnoresDimensionFilters) {
                        unfilter(&mut remove, &mut Vec::new(), filters, &computed, group_by);
                    }
                    let body = self.columnize(request.body.clone(), &request.label, false);
                    LodRealization::Query {
                        body,
                        remove,
                        remove_where_filtered: Vec::new(),
                        reapply: Vec::new(),
                    }
                }
                LodKind::Exclude => {
                    iterate.clear();
                    let mut remove: Vec<ColumnRef> = Vec::new();
                    for ((field_id, _), column) in request.dimensions.iter().zip(&columns) {
                        if group_by.contains(column) {
                            if !remove.contains(column) {
                                remove.push(column.clone());
                            }
                            continue;
                        }
                        let derived_in_view = dimensions.iter().any(|d| {
                            self.model.instance(&d.instance).is_some_and(|i| {
                                field_id.is_some()
                                    && i.field.as_ref() == field_id.as_ref()
                                    && i.derivation != InstanceDerivation::None
                            })
                        });
                        if derived_in_view {
                            self.block(
                                b::EXCLUDE_DERIVED_DIMENSION.raise(),
                                Some(&request.calc),
                                "the EXCLUDE names a field the view uses only through a date \
                                 part or truncation",
                            );
                        }
                    }
                    let computed = self.lowering.params.computed_filters.clone();
                    let mut reapply: Vec<NodeId> = filters
                        .iter()
                        .filter(|f| {
                            matches!(f.stage, Stage::DimensionFilter | Stage::ContextFilter)
                                && varies(f)
                                && crate::dax::filtered_model_columns(f, &computed)
                                    .iter()
                                    .any(|c| remove.contains(c))
                        })
                        .map(|f| f.filter.clone())
                        .collect();
                    match self.options.deviation {
                        Some(Deviation::ExcludeKeepsGrouping) => {
                            remove.clear();
                            reapply.clear();
                        }
                        Some(Deviation::ExcludeIgnoresFilters) => reapply.clear(),
                        Some(Deviation::LodIgnoresDimensionFilters) => {
                            unfilter(&mut remove, &mut reapply, filters, &computed, group_by);
                        }
                        _ => {}
                    }
                    reapply.sort();
                    let body = self.columnize(request.body.clone(), &request.label, false);
                    LodRealization::Query {
                        body,
                        remove,
                        remove_where_filtered: Vec::new(),
                        reapply,
                    }
                }
            };
            out.push(LodValue {
                name,
                calc: request.calc.clone(),
                kind: if request.kind == LodKind::Table {
                    LodKind::Fixed
                } else {
                    request.kind
                },
                dimensions: dims,
                iterate,
                realization,
            });
        }
        out
    }

    /// A FIXED value under a context filter that removes rows (rule L5 of
    /// `docs/spikes/data-model.md`), or one whose body holds a parameter in the query-time form
    /// of rule P6 (`docs/spikes/parameters.md`), which no model column can hold for every value:
    /// computed in the query at its own grain, with every filter of the query removed but those
    /// on its dimensions, and the data source and context filters reapplied, since FIXED is
    /// computed after them and before the others. On its
    /// dimensions the cell's own value is kept, and a filter there only decides which
    /// combinations are visible, not their values.
    fn dynamic_fixed(
        &mut self,
        request: &crate::expr::LodRequest,
        dims: &[ColumnRef],
        group_by: &[ColumnRef],
        filters: &[QueryFilter],
    ) -> LodRealization {
        let mut remove: Vec<ColumnRef> = Vec::new();
        // A computed filter condition (rule P9) is removed through the model columns it reads.
        let computed = self.lowering.params.computed_filters.clone();
        let filtered = filters
            .iter()
            .filter(|f| varies(f) && !kept_when_saved(f))
            .flat_map(|f| crate::dax::filtered_model_columns(f, &computed));
        for column in group_by.iter().chain(filtered) {
            if !dims.contains(column) && !remove.contains(column) {
                remove.push(column.clone());
            }
        }
        // A filter input that keeps every row in the saved state removes its column only where
        // it filters, so the saved state's text is the one without inputs.
        let remove_where_filtered: Vec<NodeId> = filters
            .iter()
            .filter(|f| {
                kept_when_saved(f) && !dims.contains(&f.column) && !remove.contains(&f.column)
            })
            .map(|f| f.filter.clone())
            .collect();
        let mut reapply: Vec<NodeId> = filters
            .iter()
            .filter(|f| {
                matches!(f.stage, Stage::DataSourceFilter | Stage::ContextFilter)
                    && varies(f)
                    && (crate::dax::filtered_model_columns(f, &computed)
                        .iter()
                        .any(|c| remove.contains(c))
                        || remove_where_filtered.contains(&f.filter))
            })
            .map(|f| f.filter.clone())
            .collect();
        if self.options.deviation == Some(Deviation::FixedIgnoresContextFilters) {
            reapply.clear();
        }
        reapply.sort();
        let body = self.columnize(request.body.clone(), &request.label, false);
        LodRealization::Query {
            body,
            remove,
            remove_where_filtered,
            reapply,
        }
    }

    /// Replaces every aggregate's row-level argument by a model column computing it.
    /// `per_mark` is whether a `SUM` of a value that reads no field is taken once per mark
    /// (rule M3); it is not for the body of a level-of-detail value, whose grain is not a mark.
    pub(super) fn columnize(&mut self, expr: TypedExpr, label: &str, per_mark: bool) -> TypedExpr {
        let mut counter = 0usize;
        self.columnize_inner(expr, label, per_mark, &mut counter)
    }

    pub(super) fn columnize_inner(
        &mut self,
        expr: TypedExpr,
        label: &str,
        per_mark: bool,
        counter: &mut usize,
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
                if let Some(constant) =
                    super::measures::constant_aggregate(function, &arg, per_mark)
                {
                    return constant;
                }
                // A level-of-detail value, or an argument already over model columns (P6, or an
                // extreme over one column).
                let arg = if matches!(arg.node, ExprNode::Lod { .. } | ExprNode::Column { .. })
                    || crate::expr::query_time_aggregate(function, &arg)
                {
                    arg
                } else if holds_lod(&arg) {
                    Box::new(self.conditional_argument(*arg, function, label, counter))
                } else {
                    *counter += 1;
                    let arg_label = if *counter == 1 {
                        format!("{label} (value)")
                    } else {
                        format!("{label} (value {counter})")
                    };
                    let column = self.column(&arg, &arg_label, &[]);
                    Box::new(typed(
                        arg.value_type,
                        arg.nullable,
                        ExprNode::Column { column },
                    ))
                };
                ExprNode::Aggregate {
                    function,
                    arg,
                    percentile,
                }
            }
            ExprNode::Unary { op, operand } => ExprNode::Unary {
                op,
                operand: Box::new(self.columnize_inner(*operand, label, per_mark, counter)),
            },
            ExprNode::Binary { op, left, right } => {
                let left = self.columnize_inner(*left, label, per_mark, counter);
                let right = self.columnize_inner(*right, label, per_mark, counter);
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
                    let when = self.columnize_inner(b.when, label, per_mark, counter);
                    let then = self.columnize_inner(b.then, label, per_mark, counter);
                    out.push(rfm_ir::plan::Branch { when, then });
                }
                let otherwise =
                    otherwise.map(|o| Box::new(self.columnize_inner(*o, label, per_mark, counter)));
                ExprNode::If {
                    branches: out,
                    otherwise,
                }
            }
            ExprNode::Call { function, args } => ExprNode::Call {
                function,
                args: args
                    .into_iter()
                    .map(|a| self.columnize_inner(a, label, per_mark, counter))
                    .collect(),
            },
            other => other,
        };
        typed(value_type, nullable, node)
    }

    /// The argument of `AGG(IF c THEN x END)` where `c` compares row values with a value the
    /// query computes (rule L5): `x` becomes a model column and every staged column `c` reads
    /// becomes the model column copying it, so the aggregate is emitted as `AGG(x)` over the
    /// rows of the cell where `c` holds. Any other shape blocks: the value cannot be a column,
    /// and a row-by-row evaluation is not an approved form.
    fn conditional_argument(
        &mut self,
        arg: TypedExpr,
        function: AggregateFunction,
        label: &str,
        counter: &mut usize,
    ) -> TypedExpr {
        let TypedExpr {
            value_type,
            nullable,
            node,
        } = arg;
        let shape = match node {
            ExprNode::If {
                mut branches,
                otherwise,
            } if branches.len() == 1
                && otherwise.as_deref().is_none_or(|o| {
                    matches!(
                        o.node,
                        ExprNode::Literal {
                            value: Literal::Null
                        }
                    )
                })
                && !holds_lod(&branches[0].then)
                && CONDITIONAL_AGGREGATES.contains(&function) =>
            {
                let branch = branches.remove(0);
                Ok((branch.when, branch.then))
            }
            other => Err(other),
        };
        let (when, then) = match shape {
            Ok(parts) => parts,
            Err(node) => {
                self.block(
                    b::DYNAMIC_FIXED.raise(),
                    None,
                    "a FIXED value computed after a context filter is used in an aggregate's \
                     argument other than as the condition of IF c THEN x END under SUM, AVG, \
                     MIN, MAX, COUNT or COUNTD",
                );
                return typed(value_type, nullable, node);
            }
        };
        let when = self.model_columns(when);
        let mut columns = Vec::new();
        row_columns(&when, &mut columns);
        if columns.is_empty() || columns.len() > MAX_CONDITION_COLUMNS {
            self.block(
                b::DYNAMIC_FIXED.raise(),
                None,
                format!(
                    "the condition comparing rows with a FIXED value computed after a context \
                     filter reads {} columns; the approved form filters 1 to \
                     {MAX_CONDITION_COLUMNS}",
                    columns.len()
                ),
            );
        }
        *counter += 1;
        let then_label = if *counter == 1 {
            format!("{label} (value)")
        } else {
            format!("{label} (value {counter})")
        };
        let column = self.column(&then, &then_label, &[]);
        let then = typed(then.value_type, then.nullable, ExprNode::Column { column });
        typed(
            value_type,
            nullable,
            ExprNode::If {
                branches: vec![rfm_ir::plan::Branch { when, then }],
                otherwise: None,
            },
        )
    }

    /// `expr` with every staged column replaced by the model column copying it.
    fn model_columns(&mut self, expr: TypedExpr) -> TypedExpr {
        let TypedExpr {
            value_type,
            nullable,
            node,
        } = expr;
        let node = match node {
            ExprNode::Source { column } => {
                let label = column.clone();
                let source = typed(value_type, nullable, ExprNode::Source { column });
                ExprNode::Column {
                    column: self.column(&source, &label, &[]),
                }
            }
            ExprNode::Unary { op, operand } => ExprNode::Unary {
                op,
                operand: Box::new(self.model_columns(*operand)),
            },
            ExprNode::Binary { op, left, right } => {
                let left = self.model_columns(*left);
                let right = self.model_columns(*right);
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
                    let when = self.model_columns(b.when);
                    let then = self.model_columns(b.then);
                    out.push(rfm_ir::plan::Branch { when, then });
                }
                ExprNode::If {
                    branches: out,
                    otherwise: otherwise.map(|o| Box::new(self.model_columns(*o))),
                }
            }
            ExprNode::Call { function, args } => ExprNode::Call {
                function,
                args: args.into_iter().map(|a| self.model_columns(a)).collect(),
            },
            other => other,
        };
        typed(value_type, nullable, node)
    }
}

/// The aggregates for which `AGG(IF c THEN x END)` is `AGG(x)` over the rows where `c` holds:
/// those that skip nulls and read nothing else of the rows. A row where `c` is null or false
/// gives null in Tableau and is not in the filtered rows in DAX. ATTR is one: the value when
/// every non-null value is the same, so null when no row is left, as an empty `CALCULATE` is.
pub(super) const CONDITIONAL_AGGREGATES: [AggregateFunction; 7] = [
    AggregateFunction::Sum,
    AggregateFunction::Avg,
    AggregateFunction::Min,
    AggregateFunction::Max,
    AggregateFunction::Count,
    AggregateFunction::CountD,
    AggregateFunction::Attribute,
];

/// The most columns the condition of a conditional aggregate may read: the approved form
/// filters the distinct combinations of those columns (`FILTER(ALL(…), c)`), never the table.
pub(super) const MAX_CONDITION_COLUMNS: usize = 2;

/// Whether `expr` holds a level-of-detail value.
pub(super) fn holds_lod(expr: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        found |= matches!(e.node, ExprNode::Lod { .. });
    });
    found
}

/// The distinct model columns `expr` reads.
fn row_columns(expr: &TypedExpr, out: &mut Vec<ColumnRef>) {
    crate::functions::visit(expr, &mut |e| {
        if let ExprNode::Column { column } = &e.node
            && !out.contains(column)
        {
            out.push(column.clone());
        }
    });
}

/// Whether a filter can remove rows in some state: it removes rows in the planned state, or a
/// filter input sets it. A query-time level-of-detail value removes and reapplies such a filter
/// in every state; the template writes the filter only in the states where it removes rows.
pub(crate) fn varies(f: &QueryFilter) -> bool {
    f.predicate != FilterPredicate::All || f.input.is_some()
}

/// Whether a filter is set by an input that keeps every row in the workbook's saved state.
fn kept_when_saved(f: &QueryFilter) -> bool {
    f.input.as_ref().is_some_and(|i| i.saved_keeps_all)
}

/// Whether a context filter removes rows in the planned state: then a FIXED value is computed
/// after it, in the query.
pub(super) fn context_removes_rows(filters: &[QueryFilter]) -> bool {
    filters
        .iter()
        .any(|f| f.stage == Stage::ContextFilter && f.predicate != FilterPredicate::All)
}

/// What `predicate` keeps of the row value `x`, as a condition that is true or false (never
/// null) on every row, as the derive step's data source filters test it: a member list or a
/// range; `None` for any other predicate.
fn keeps(x: &TypedExpr, predicate: &FilterPredicate) -> Option<TypedExpr> {
    let is_null = || {
        typed(
            ScalarType::Boolean,
            false,
            ExprNode::Call {
                function: ScalarFunction::IsNull,
                args: vec![x.clone()],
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
    let compare = |op: BinaryOperator, v: &Literal| {
        binary(
            op,
            x.clone(),
            typed(x.value_type, false, ExprNode::Literal { value: v.clone() }),
        )
    };
    Some(match predicate {
        FilterPredicate::Empty => boolean(false),
        FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges }
            if ranges.is_empty() =>
        {
            let keep = matches!(predicate, FilterPredicate::In { .. });
            let null = values.contains(&Literal::Null);
            let any = values
                .iter()
                .filter(|v| **v != Literal::Null)
                .map(|v| compare(BinaryOperator::Eq, v))
                .reduce(|a, b| binary(BinaryOperator::Or, a, b));
            match (keep, null, any) {
                (true, true, None) => is_null(),
                (true, true, Some(a)) => binary(BinaryOperator::Or, is_null(), a),
                (true, false, Some(a)) => binary(BinaryOperator::And, not(is_null()), a),
                (true, false, None) => boolean(false),
                (false, true, None) => not(is_null()),
                (false, true, Some(a)) => binary(BinaryOperator::And, not(is_null()), not(a)),
                (false, false, Some(a)) => binary(BinaryOperator::Or, is_null(), not(a)),
                (false, false, None) => boolean(true),
            }
        }
        FilterPredicate::Range {
            min,
            max,
            keep_null,
        } => {
            let bounds = min
                .iter()
                .map(|v| compare(BinaryOperator::Ge, v))
                .chain(max.iter().map(|v| compare(BinaryOperator::Le, v)))
                .reduce(|a, b| binary(BinaryOperator::And, a, b));
            match (bounds, *keep_null) {
                (None, true) => boolean(true),
                (None, false) => not(is_null()),
                (Some(b), true) => binary(BinaryOperator::Or, is_null(), b),
                (Some(b), false) => binary(BinaryOperator::And, not(is_null()), b),
            }
        }
        _ => return None,
    })
}

fn boolean(value: bool) -> TypedExpr {
    typed(
        ScalarType::Boolean,
        false,
        ExprNode::Literal {
            value: Literal::Boolean { value },
        },
    )
}

fn binary(op: BinaryOperator, left: TypedExpr, right: TypedExpr) -> TypedExpr {
    let nullable = left.nullable || right.nullable;
    typed(
        ScalarType::Boolean,
        nullable,
        ExprNode::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        },
    )
}

/// Replaces the lowering's placeholder names (`#i`) by the placed values' names.
pub(super) fn rename_lods(expr: TypedExpr, names: &[String]) -> TypedExpr {
    let TypedExpr {
        value_type,
        nullable,
        node,
    } = expr;
    let node = match node {
        ExprNode::Lod { name } => {
            let renamed = name
                .strip_prefix('#')
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| names.get(i))
                .cloned()
                .unwrap_or(name);
            ExprNode::Lod { name: renamed }
        }
        ExprNode::Aggregate {
            function,
            arg,
            percentile,
        } => ExprNode::Aggregate {
            function,
            arg: Box::new(rename_lods(*arg, names)),
            percentile,
        },
        ExprNode::Unary { op, operand } => ExprNode::Unary {
            op,
            operand: Box::new(rename_lods(*operand, names)),
        },
        ExprNode::Binary { op, left, right } => ExprNode::Binary {
            op,
            left: Box::new(rename_lods(*left, names)),
            right: Box::new(rename_lods(*right, names)),
        },
        ExprNode::If {
            branches,
            otherwise,
        } => ExprNode::If {
            branches: branches
                .into_iter()
                .map(|b| rfm_ir::plan::Branch {
                    when: rename_lods(b.when, names),
                    then: rename_lods(b.then, names),
                })
                .collect(),
            otherwise: otherwise.map(|o| Box::new(rename_lods(*o, names))),
        },
        ExprNode::Call { function, args } => ExprNode::Call {
            function,
            args: args.into_iter().map(|a| rename_lods(a, names)).collect(),
        },
        other => other,
    };
    typed(value_type, nullable, node)
}

/// The [`Deviation::LodIgnoresDimensionFilters`] form of a query-time level-of-detail value:
/// every dimension filter on a column that is not a grouping column of the view is removed, and
/// no filter is reapplied.
pub(super) fn unfilter(
    remove: &mut Vec<ColumnRef>,
    reapply: &mut Vec<NodeId>,
    filters: &[QueryFilter],
    computed: &[rfm_ir::plan::ComputedFilter],
    group_by: &[ColumnRef],
) {
    reapply.clear();
    for f in filters {
        if f.stage == Stage::DimensionFilter && varies(f) {
            let columns = match computed.iter().find(|c| c.column == f.column) {
                Some(c) => c.reads.iter().collect(),
                None => vec![&f.column],
            };
            for column in columns {
                if !group_by.contains(column) && !remove.contains(column) {
                    remove.push(column.clone());
                }
            }
        }
    }
}
