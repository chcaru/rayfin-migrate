//! The engine check: each engine must have a verified form, in the function table
//! ([`crate::functions`]), for everything it is given: Spark for the derived design columns,
//! DAX for the measures and query-time level-of-detail values.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::plan::{
    BinaryOperator, Blocker, Branch, ColumnDefinition, ColumnRef, ExprNode, Literal,
    LodRealization, LodValue, Measure, QueryPlan, ResultColumn, ResultSource, ScalarType,
    TableCalcPlan, TextRank, TypedExpr,
};
use rfm_ir::semantic::AggregateFunction;

use super::design::Design;
use super::worksheet::{Sheet, fixed_only};
use crate::blockers as b;
use crate::functions::{self, Engine};
use crate::names::spark_collation;
use crate::sql::{self, NestingRefusal};

type FixedNesting = (Option<&'static str>, Option<NestingRefusal>);

fn fixed_nesting_refusals(
    design: &Design,
    context_rows: Option<&TypedExpr>,
) -> BTreeSet<FixedNesting> {
    let mut refused = BTreeSet::new();
    for column in &design.columns {
        let ColumnDefinition::Derived { expr } = &column.definition else {
            continue;
        };
        functions::visit(expr, &mut |e| {
            let ExprNode::Window {
                function,
                arg,
                partition_by,
                percentile,
            } = &e.node
            else {
                return;
            };
            let reason = if let Some(inner) = sql::per_combination(*function, arg) {
                // The deliberate violation changes emission, not which arguments are allowed.
                if !inner.is_empty() || !partition_by.is_empty() {
                    return;
                }
                Some(NestingRefusal::NoDimension)
            } else {
                sql::nesting_refusal(*function, arg)
            };
            if reason.is_some() || fixed_only(*function, arg, design, context_rows).is_some() {
                // The same unsupported third level may feed several outer aggregates.
                let label = (reason != Some(NestingRefusal::ThreeLevels))
                    .then(|| super::measures::aggregate_label(*function, percentile.as_deref()));
                refused.insert((label, reason));
            }
        });
    }
    refused
}

fn fixed_nesting_blocker((function, reason): FixedNesting) -> Blocker {
    let why = match reason {
        Some(NestingRefusal::NotNested) => {
            "whose FIXED values' dimensions are not nested (rule L6w)"
        }
        Some(NestingRefusal::ThreeLevels) => {
            "that reads a FIXED value nested three levels deep (rule L6/L6w)"
        }
        Some(NestingRefusal::NoDimension) => "whose FIXED values have no dimension (rule L6w)",
        Some(NestingRefusal::Parameter) => "that reads a parameter beside FIXED values (rule L6w)",
        Some(NestingRefusal::Lookup) => {
            "whose FIXED values read a value looked up through a relationship (rule L6w)"
        }
        None => {
            "that reads fields only through FIXED values, in the body of another \
             level-of-detail expression: Tableau takes such a value once per combination \
             of their dimensions, not once per row (rule L10)"
        }
    };
    let message = match function {
        Some(function) => format!("{function} of a row value {why}"),
        None => format!("a row value {why}"),
    };
    b::FIXED_GRAIN_AGGREGATE.raise().at(None, message)
}

pub(super) fn lookup_fixed_nesting_blockers(design: &Design) -> Vec<Blocker> {
    if design.lookups.is_empty() {
        return Vec::new();
    }
    fixed_nesting_refusals(design, None)
        .into_iter()
        .filter(|(_, reason)| *reason == Some(NestingRefusal::Lookup))
        .map(fixed_nesting_blocker)
        .collect()
}

impl<'a> Sheet<'a> {
    pub(super) fn check_engines(
        &mut self,
        measures: &[Measure],
        lods: &[LodValue],
        table_calcs: &[TableCalcPlan],
        result: &[ResultColumn],
    ) {
        let mut spark: BTreeSet<&'static str> = BTreeSet::new();
        for column in &self.design.columns {
            if let ColumnDefinition::Derived { expr } = &column.definition {
                spark.extend(functions::unsupported(expr, Engine::Spark));
            }
        }
        self.check_fixed_nesting();
        let mut dax: BTreeSet<&'static str> = BTreeSet::new();
        for m in measures {
            dax.extend(functions::unsupported(&m.expr, Engine::Dax));
            dax.extend(functions::result_restriction(&m.expr, Engine::Dax));
            functions::visit(&m.expr, &mut |e| {
                if let ExprNode::Aggregate { function, arg, .. } = &e.node
                    && let ExprNode::Lod { name } = &arg.node
                {
                    let lod = lods.iter().find(|l| &l.name == name);
                    let iterates = lod.is_some_and(|l| !l.iterate.is_empty());
                    if iterates && *function == AggregateFunction::CountD {
                        dax.insert("AGG COUNTD (level of detail)");
                    }
                }
            });
        }
        for lod in lods {
            if let LodRealization::Query { body, .. } = &lod.realization {
                dax.extend(functions::unsupported(body, Engine::Dax));
            }
        }
        for key in dax_table_calc_results(table_calcs, result) {
            dax.insert(key);
        }
        for key in spark {
            self.block(
                b::SPARK.member(key),
                None,
                format!("{key} has no verified Spark SQL form"),
            );
        }
        for key in dax {
            self.block(
                b::DAX.member(key),
                None,
                format!("{key} has no verified DAX form"),
            );
        }
    }

    fn check_fixed_nesting(&mut self) {
        for refusal in fixed_nesting_refusals(&self.design, self.context_rows.as_ref()) {
            self.spark_nesting_refused |= matches!(
                refusal.1,
                Some(
                    NestingRefusal::ThreeLevels
                        | NestingRefusal::NoDimension
                        | NestingRefusal::Lookup
                )
            );
            self.blockers.push(fixed_nesting_blocker(refusal));
        }
    }

    /// The rank of each text column whose `MIN` or `MAX` a measure or a query-time
    /// level-of-detail value takes ([`QueryPlan::text_ranks`](rfm_ir::plan::QueryPlan)), added
    /// to the design; blocks, as `dax:AGG MIN (text)` or `dax:AGG MAX (text)`, an extreme of a
    /// text that no rank orders.
    pub(super) fn text_extremes(
        &mut self,
        measures: &[Measure],
        lods: &[LodValue],
    ) -> Vec<TextRank> {
        let mut found: Vec<(AggregateFunction, TypedExpr)> = Vec::new();
        let bodies = lods.iter().filter_map(|l| match &l.realization {
            LodRealization::Query { body, .. } => Some(body),
            LodRealization::Column { .. } => None,
        });
        for expr in measures.iter().map(|m| &m.expr).chain(bodies) {
            functions::visit(expr, &mut |e| {
                if let ExprNode::Aggregate { function, arg, .. } = &e.node
                    && matches!(function, AggregateFunction::Min | AggregateFunction::Max)
                    && arg.value_type == ScalarType::String
                {
                    found.push((*function, (**arg).clone()));
                }
            });
        }
        let mut ranks: Vec<TextRank> = Vec::new();
        for (function, arg) in found {
            let key = functions::text_extreme_key(function);
            let column = match &arg.node {
                ExprNode::Lod { name } => {
                    // Constant over the cell: the extreme is the value, whatever the order.
                    if lods.iter().any(|l| &l.name == name && l.iterate.is_empty()) {
                        continue;
                    }
                    None
                }
                _ => extreme_column(&arg),
            };
            let Some(column) = column else {
                self.block(
                    b::DAX.member(key),
                    None,
                    format!(
                        "{key} follows the collation's order, which only a staged column's rank \
                         gives, and its argument is not one"
                    ),
                );
                continue;
            };
            match self.text_rank_of(column) {
                Ok(rank) => {
                    let entry = TextRank {
                        column: column.clone(),
                        rank,
                    };
                    if !ranks.contains(&entry) {
                        ranks.push(entry);
                    }
                }
                Err(reason) => self.block(
                    b::DAX.member(key),
                    None,
                    format!("{key} follows the collation's order, and {reason}"),
                ),
            }
        }
        ranks.sort();
        ranks
    }

    /// The rank column of the model column `column` when it copies a staged text column of the
    /// worksheet's table under a declared collation with a Spark equivalent; else why not.
    fn text_rank_of(&mut self, column: &ColumnRef) -> Result<ColumnRef, String> {
        if column.table != self.design.table {
            return Err(format!(
                "{} is a column of another table than the worksheet's, which no rank orders",
                column.column
            ));
        }
        let delta = self
            .design
            .columns
            .iter()
            .find(|c| c.name == column.column)
            .and_then(|c| match &c.definition {
                ColumnDefinition::Copy { column } => Some(column.clone()),
                _ => None,
            })
            .ok_or_else(|| format!("the text of {} is computed, not staged", column.column))?;
        let binding = self.lowering.binding();
        let relation = &self.design.relation;
        let declared = binding
            .fields
            .values()
            .find(|f| &f.relation == relation && f.delta_name == delta)
            .and_then(|f| f.collation.clone());
        match declared.as_deref().map(|c| (c, spark_collation(c))) {
            Some((_, Some(collation))) => {
                Ok(self.design.rank_column(&delta, collation, BTreeMap::new()))
            }
            Some((declared, None)) => Err(format!(
                "{} is compared by the collation {declared}, which no Spark collation orders as \
                 Tableau does",
                column.column
            )),
            None => Err(format!(
                "{} has a collation the workbook does not declare",
                column.column
            )),
        }
    }

    /// The flag column of each FIXED `MIN` or `MAX` of text that a model column the query reads
    /// computes ([`QueryPlan::undecided_extremes`](rfm_ir::plan::QueryPlan)), added to the
    /// design, sorted (`WINDOW MAX (text)`).
    pub(super) fn undecided_extremes(&mut self, query: &QueryPlan) -> Vec<ColumnRef> {
        let read = read_columns(query, &self.design.table);
        let mut flags: Vec<(String, TypedExpr)> = Vec::new();
        for column in &self.design.columns {
            let ColumnDefinition::Derived { expr } = &column.definition else {
                continue;
            };
            if read.as_ref().is_some_and(|r| !r.contains(&column.name)) {
                continue;
            }
            functions::visit(expr, &mut |e| {
                if let Some(flag) = undecided_flag(e)
                    && !flags.iter().any(|(_, f)| *f == flag)
                {
                    flags.push((column.name.clone(), flag));
                }
            });
        }
        let mut out: Vec<ColumnRef> = flags
            .into_iter()
            .map(|(name, flag)| self.column(&flag, &format!("{name} (undecided)"), &[]))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// An emitter's refusal of the planned query (`family` is [`b::DAX`] or [`b::SPARK`]).
    /// A refusal for a key the engine check has already raised for this sheet is the same
    /// cause and is not reported again; any other refusal is one the engine check did not
    /// predict, raised as `<family>:emit`.
    pub(super) fn emit_refused(
        &mut self,
        family: &b::Construct,
        key: Option<&str>,
        message: String,
    ) {
        let raised = key.is_some_and(|key| {
            let construct = format!("{}:{key}", family.name);
            self.blockers.iter().any(|x| x.construct == construct)
        });
        if !raised {
            self.block(family.member("emit"), None, message);
        }
    }
}

/// The flag of a FIXED `MIN` or `MAX` of text (`e`, a window): true on the rows of a partition
/// whose binary minimum and maximum differ, false otherwise (a partition of nulls compares
/// null, which falls to `ELSE`).
pub(crate) fn undecided_flag(e: &TypedExpr) -> Option<TypedExpr> {
    let ExprNode::Window {
        function: AggregateFunction::Min | AggregateFunction::Max,
        arg,
        partition_by,
        percentile: None,
    } = &e.node
    else {
        return None;
    };
    if arg.value_type != ScalarType::String {
        return None;
    }
    let window = |function| TypedExpr {
        value_type: ScalarType::String,
        nullable: true,
        node: ExprNode::Window {
            function,
            arg: arg.clone(),
            partition_by: partition_by.clone(),
            percentile: None,
        },
    };
    let boolean = |value| TypedExpr {
        value_type: ScalarType::Boolean,
        nullable: false,
        node: ExprNode::Literal {
            value: Literal::Boolean { value },
        },
    };
    Some(TypedExpr {
        value_type: ScalarType::Boolean,
        nullable: false,
        node: ExprNode::If {
            branches: vec![Branch {
                when: TypedExpr {
                    value_type: ScalarType::Boolean,
                    nullable: true,
                    node: ExprNode::Binary {
                        op: BinaryOperator::Ne,
                        left: Box::new(window(AggregateFunction::Min)),
                        right: Box::new(window(AggregateFunction::Max)),
                    },
                },
                then: boolean(true),
            }],
            otherwise: Some(Box::new(boolean(false))),
        },
    })
}

/// The names of the columns of `table` that `query` reads anywhere (any `{table, column}` in
/// its JSON form); `None`, meaning every column, if it cannot be written as JSON.
fn read_columns(query: &QueryPlan, table: &str) -> Option<BTreeSet<String>> {
    fn walk(v: &serde_json::Value, table: &str, out: &mut BTreeSet<String>) {
        match v {
            serde_json::Value::Object(map) => {
                if let (Some(serde_json::Value::String(t)), Some(serde_json::Value::String(c))) =
                    (map.get("table"), map.get("column"))
                    && t == table
                {
                    out.insert(c.clone());
                }
                for value in map.values() {
                    walk(value, table, out);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item, table, out);
                }
            }
            _ => {}
        }
    }
    let value = serde_json::to_value(query).ok()?;
    let mut out = BTreeSet::new();
    walk(&value, table, &mut out);
    Some(out)
}

/// The column whose values an aggregate of `arg` takes, in the forms the DAX emitter writes:
/// the column itself, or `IF c THEN column` with no other branch.
fn extreme_column(arg: &TypedExpr) -> Option<&ColumnRef> {
    if let Some((value, _)) = crate::expr::query_time_parts(arg) {
        return Some(value);
    }
    match &arg.node {
        ExprNode::Column { column } => Some(column),
        ExprNode::If {
            branches,
            otherwise: None,
        } => match branches.as_slice() {
            [branch] => match &branch.then.node {
                ExprNode::Column { column } => Some(column),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// The restrictions on the values a query returns, for the table calculations that are result
/// columns: an expression's boolean that can be null has no DAX value (a table-calculation
/// filter reads its null from the operands instead, so a calculation only filtered on is free).
fn dax_table_calc_results(
    table_calcs: &[TableCalcPlan],
    result: &[ResultColumn],
) -> BTreeSet<&'static str> {
    let mut out = BTreeSet::new();
    let sources = result.iter().flat_map(|c| match &c.source {
        ResultSource::MeasureValues { members } => members.iter().map(|m| &m.source).collect(),
        other => vec![other],
    });
    for source in sources {
        let ResultSource::TableCalc { name } = source else {
            continue;
        };
        if let Some(expr) = table_calcs
            .iter()
            .find(|c| &c.name == name)
            .and_then(|c| c.expr.as_ref())
        {
            out.extend(functions::result_restriction(expr, Engine::Dax));
        }
    }
    out
}
