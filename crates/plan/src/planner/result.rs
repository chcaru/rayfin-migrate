//! Result columns: the names of measures and table calculations in the query, and the
//! mapping of each result column to the Tableau column instance (and oracle field) it stands
//! for. Dimensions come first, in the view's order, then measures, then table calculations.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::calc::LodKind;
use rfm_ir::plan::{
    ExprNode, FilterPredicate, LodRealization, LodValue, Measure, QueryFilter, QueryPlan,
    ResultColumn, ResultSource, ScalarType, TableCalcPlan, TypedExpr,
};
use rfm_ir::semantic::Stage;

use super::design::{Design, unique};
use super::lod::rename_lods;
use super::options::Deviation;
use super::table_calcs::{columns_of, hidden_name, map_expr, step_name, total_name};
use super::worksheet::{Dimension, PendingMeasure, Sheet};
use crate::blockers as b;
use crate::dax::is_reserved_column;
use crate::expr::typed;
use crate::functions::{self, Engine};

/// The finished measures, table calculations and result columns of a query.
pub(super) struct Finished {
    pub(super) measures: Vec<Measure>,
    pub(super) table_calcs: Vec<TableCalcPlan>,
    pub(super) result: Vec<ResultColumn>,
}

/// Names taken in the query, compared without case.
struct Taken(BTreeSet<String>);

impl Taken {
    fn take(&mut self, base: &str, also: impl Fn(&str) -> bool) -> String {
        let name = unique(
            base,
            |n| self.0.contains(&n.to_ascii_lowercase()) || is_reserved_column(n) || also(n),
            " ",
        );
        self.0.insert(name.to_ascii_lowercase());
        name
    }
}

/// `expr` with the placeholders of its totals (`%<k>`) replaced by their names.
fn rename_totals(expr: TypedExpr, totals: &[String]) -> TypedExpr {
    map_expr(expr, &mut |n| match &n.node {
        ExprNode::Lod { name } => match (0..totals.len()).find(|k| *name == total_name(*k)) {
            Some(k) => typed(
                n.value_type,
                n.nullable,
                ExprNode::Lod {
                    name: totals[k].clone(),
                },
            ),
            None => n,
        },
        _ => n,
    })
}

impl<'a> Sheet<'a> {
    /// The result column that tells a row's grain in a query with grains: named `@grain` (or
    /// a variant unique among the result's names), standing for the worksheet itself, with no
    /// oracle field.
    pub(super) fn grain_column(&self, result: &[ResultColumn]) -> ResultColumn {
        let taken: BTreeSet<String> = result.iter().map(|c| c.name.to_ascii_lowercase()).collect();
        ResultColumn {
            name: unique("@grain", |n| taken.contains(&n.to_ascii_lowercase()), " "),
            instance: self.ws.id.clone(),
            oracle_field: String::new(),
            value_type: ScalarType::Integer,
            source: ResultSource::Grain,
        }
    }

    /// Names the measures (unique among the design's columns, the level-of-detail values and
    /// the table), places the totals of table calculations as query-time values, refers them
    /// to model columns and placed values, and lists the result columns.
    #[allow(
        clippy::too_many_lines,
        reason = "one pass over the measures, in order"
    )]
    pub(super) fn finish(
        &mut self,
        dimensions: &[Dimension],
        measures: Vec<PendingMeasure>,
        lods: &mut Vec<LodValue>,
        filters: &[QueryFilter],
        measure_filter_removes_marks: bool,
    ) -> Finished {
        let names: Vec<String> = lods.iter().map(|l| l.name.clone()).collect();
        let mut used = Taken(
            self.design
                .columns
                .iter()
                .map(|c| c.name.to_ascii_lowercase())
                .chain(names.iter().map(|n| n.to_ascii_lowercase()))
                .collect(),
        );
        used.0.insert(self.design.table.to_ascii_lowercase());

        // Totals remove the addressing, field sorts remove the partition. Both reapply
        // context and dimension filters on the removed columns, but cannot reapply a top N.
        let dropped = self.options.deviation == Some(Deviation::TotalKeepsDimensionFiltersOnly);
        let early = |f: &QueryFilter, drop_context| {
            !matches!(f.predicate, FilterPredicate::Top { .. })
                && if drop_context {
                    f.stage == Stage::DimensionFilter
                } else {
                    matches!(f.stage, Stage::ContextFilter | Stage::DimensionFilter)
                }
        };
        let measure_filtered = filters.iter().any(|f| f.stage == Stage::MeasureFilter);
        let mut total_names: Vec<Vec<String>> = Vec::new();
        for m in &measures {
            let mut mine = Vec::new();
            let Some(calc) = &m.calc else {
                total_names.push(mine);
                continue;
            };
            if calc.totals.len() > calc.sort_totals.len() && measure_filtered {
                self.block(
                    b::TABLE_CALC_AFTER_MEASURE_FILTER.raise(),
                    Some(&m.instance),
                    "a total in a view with a measure filter",
                );
            }
            for (k, t) in calc.totals.iter().enumerate() {
                let sort = calc.sort_totals.get(&k);
                let name = used.take(&format!("{} (total)", m.name), |_| false);
                let scope = if sort.is_some()
                    || self.options.deviation == Some(Deviation::PctTotalWrongScope)
                {
                    &t.partition
                } else {
                    &t.addressing
                };
                let remove = columns_of(dimensions, scope);
                // A filter on several columns (tuples) is partly removed with any of them.
                let computed = self.lowering.params.computed_filters.clone();
                let on_removed = |f: &QueryFilter| {
                    crate::dax::filtered_model_columns(f, &computed)
                        .iter()
                        .any(|c| remove.contains(c))
                };
                if let Some(sort) = sort {
                    let addressing = columns_of(dimensions, &t.addressing);
                    if measure_filter_removes_marks
                        || measure_filtered
                        || addressing.iter().any(|c| remove.contains(c))
                        || self
                            .lowering
                            .params
                            .computed
                            .iter()
                            .any(|d| remove.contains(&d.column) || addressing.contains(&d.column))
                        || filters.iter().any(|f| {
                            matches!(f.predicate, FilterPredicate::Top { .. }) && on_removed(f)
                        })
                    {
                        self.refuse_exclude_sort(sort);
                    }
                } else if !dropped {
                    for f in filters.iter().filter(|f| {
                        matches!(f.predicate, FilterPredicate::Top { .. }) && on_removed(f)
                    }) {
                        self.block(
                            b::TOP_N_FILTER.member("total"),
                            Some(&f.filter),
                            "a top-N filter on a column a total of a table calculation removes",
                        );
                    }
                }
                let mut reapply: Vec<_> = filters
                    .iter()
                    .filter(|f| early(f, dropped && sort.is_none()) && on_removed(f))
                    .map(|f| f.filter.clone())
                    .collect();
                reapply.sort();
                // A filter on several columns that stays partly in place makes the query keep
                // the view's other filters only on the values that occur with the cell's
                // member of the removed column: no form that undoes that is approved yet. A
                // filter that keeps every row applies nothing, so it takes no part.
                let applies = |f: &QueryFilter| f.predicate != FilterPredicate::All;
                let partly_kept = |f: &QueryFilter| {
                    let columns = crate::dax::filtered_model_columns(f, &computed);
                    columns.len() > 1 && !columns.iter().all(|c| remove.contains(c))
                };
                if !dropped
                    && let Some(tuple) = filters
                        .iter()
                        .find(|f| applies(f) && reapply.contains(&f.filter) && partly_kept(f))
                    && filters
                        .iter()
                        .any(|f| applies(f) && !reapply.contains(&f.filter))
                {
                    self.block(
                        b::TABLE_CALC_TOTAL_TUPLE.raise(),
                        Some(&tuple.filter),
                        "a total that removes one column of a filter on several columns, in a \
                         view with other filters",
                    );
                }
                let body = rename_lods(t.body.clone(), &names);
                let body = self.columnize(
                    body,
                    &format!("{name}{}", m.state),
                    self.lowering.constants_per_mark,
                );
                lods.push(LodValue {
                    name: name.clone(),
                    calc: m.instance.clone(),
                    kind: LodKind::Exclude,
                    dimensions: remove.clone(),
                    iterate: Vec::new(),
                    realization: LodRealization::Query {
                        body,
                        remove,
                        remove_where_filtered: Vec::new(),
                        reapply,
                    },
                });
                mine.push(name);
            }
            total_names.push(mine);
        }

        let mut final_measures = Vec::new();
        let mut table_calcs = Vec::new();
        let mut result = Vec::new();
        let mut output_names: BTreeSet<String> = BTreeSet::new();
        for d in dimensions {
            let name = unique(
                &d.column.column,
                |n| output_names.contains(&n.to_ascii_lowercase()),
                " ",
            );
            output_names.insert(name.to_ascii_lowercase());
            result.push(ResultColumn {
                name,
                instance: d.instance.clone(),
                oracle_field: d.oracle_field.clone(),
                value_type: d.value_type,
                source: ResultSource::GroupBy {
                    column: d.column.clone(),
                },
            });
        }
        let mut calc_results = Vec::new();
        for (m, totals) in measures.into_iter().zip(total_names) {
            let calc = m.calc;
            let output = calc.as_ref().and_then(|c| c.output.clone());
            let mut renamed: BTreeMap<String, String> = BTreeMap::new();
            if let Some(calc) = &calc {
                for (k, hidden) in calc.hidden.iter().enumerate() {
                    let name = used.take(&format!("{} (part {})", m.name, k + 1), |_| false);
                    let expr = rename_totals(rename_lods(hidden.clone(), &names), &totals);
                    let expr = self.columnize(
                        expr,
                        &format!("{name}{}", m.state),
                        self.lowering.constants_per_mark,
                    );
                    final_measures.push(Measure {
                        name: name.clone(),
                        instance: m.instance.clone(),
                        expr,
                    });
                    renamed.insert(hidden_name(k), name);
                }
            }
            if output.is_none() {
                let name = used.take(&m.name, |_| false);
                let expr = rename_totals(rename_lods(m.expr, &names), &totals);
                let expr = self.columnize(
                    expr,
                    &format!("{name}{}", m.state),
                    self.lowering.constants_per_mark,
                );
                let value_type = expr.value_type;
                final_measures.push(Measure {
                    name: name.clone(),
                    instance: m.instance.clone(),
                    expr,
                });
                match m.running_sum {
                    None => {
                        let out = unique(
                            &name,
                            |n| output_names.contains(&n.to_ascii_lowercase()),
                            " ",
                        );
                        output_names.insert(out.to_ascii_lowercase());
                        result.push(ResultColumn {
                            name: out,
                            instance: m.instance,
                            oracle_field: m.oracle_field,
                            value_type,
                            source: ResultSource::Measure { name },
                        });
                    }
                    Some(rs) => {
                        let calc_name = used.take(&format!("Running Sum of {name}"), |n| {
                            output_names.contains(&n.to_ascii_lowercase())
                        });
                        output_names.insert(calc_name.to_ascii_lowercase());
                        table_calcs.push(self.running_sum_plan(
                            &rs,
                            dimensions,
                            calc_name.clone(),
                            m.instance.clone(),
                            name,
                        ));
                        calc_results.push(ResultColumn {
                            name: calc_name.clone(),
                            instance: m.instance,
                            oracle_field: m.oracle_field,
                            value_type,
                            source: ResultSource::TableCalc { name: calc_name },
                        });
                    }
                }
                continue;
            }
            let Some(calc) = calc else {
                continue;
            };
            let last = calc.steps.len().saturating_sub(1);
            for k in 0..calc.steps.len() {
                let base = if k == last {
                    m.name.clone()
                } else {
                    format!("{} (step {})", m.name, k + 1)
                };
                let name = used.take(&base, |n| output_names.contains(&n.to_ascii_lowercase()));
                renamed.insert(step_name(k), name);
            }
            for (k, step) in calc.steps.into_iter().enumerate() {
                let mut plan = self.step_plan(step, dimensions, &|n: &str| renamed.get(n).cloned());
                plan.name = renamed.get(&step_name(k)).cloned().unwrap_or_default();
                if let Some(expr) = &plan.expr {
                    for key in functions::unsupported(expr, Engine::Dax) {
                        self.block(
                            b::DAX.member(key),
                            Some(&m.instance),
                            format!("{key} has no verified DAX form"),
                        );
                    }
                }
                table_calcs.push(plan);
            }
            if let Some(name) = output.and_then(|o| renamed.get(&o).cloned()) {
                output_names.insert(name.to_ascii_lowercase());
                calc_results.push(ResultColumn {
                    name: name.clone(),
                    instance: m.instance,
                    oracle_field: m.oracle_field,
                    value_type: calc.value_type.unwrap_or(m.expr.value_type),
                    source: ResultSource::TableCalc { name },
                });
            }
        }
        result.extend(calc_results);
        Finished {
            measures: final_measures,
            table_calcs,
            result,
        }
    }
}
/// The first name the query defines (a measure, or a level-of-detail value computed in the
/// query) that the final design also gives a model column, or a table name the query's
/// variables could clash with.
pub(super) fn name_collision(query: &QueryPlan, design: &Design) -> Option<String> {
    if crate::dax::is_reserved_table(&query.table) {
        return Some(format!(
            "the table name {} is reserved for the query's variables",
            query.table
        ));
    }
    let defined = query
        .lods
        .iter()
        .filter(|l| matches!(l.realization, LodRealization::Query { .. }))
        .map(|l| &l.name)
        .chain(query.measures.iter().map(|m| &m.name));
    for name in defined {
        if design.name_taken(name) {
            return Some(format!("{name} is also the name of a model column"));
        }
    }
    None
}
