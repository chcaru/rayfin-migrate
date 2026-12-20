//! Rule R2 of `docs/spikes/data-model.md` (an experiment, off unless
//! [`Experiments::relationships`](super::options::Experiments) asks for it): a worksheet that
//! reads several logical tables of one relationship tree, with every measure reading one of
//! them (the root), is planned across model relationships. R1, one relationship between two
//! tables, is its smallest case.
//!
//! The model keeps the source's tree: one model table per logical table, and for each edge of
//! the tree a many-to-one, single-direction relationship from the table nearer the root (the
//! many side) to the table further from it (the one side), on integer keys the derive step
//! computes from the one side's staged key values ([`ColumnDefinition::Key`]). Nothing is
//! joined: a dimension or filter of a related table filters the root through the chain of
//! relationships at query time, and the row-existence rule counts the root's rows.
//!
//! The worksheet is planned against the root's table with the fields of every other table of
//! the tree bound to it under staged names marked with the table's index ([`mark`]). The design
//! is then split: a column that reads only names of one mark moves to that table's design, with
//! the mark removed, and every reference of the query follows it ([`retarget`]). What R2 does
//! not cover is refused with the reason, and the worksheet stays blocked (`multipleTables`):
//!
//! - a relationship that is not one equality of two fields (composite keys, inequalities,
//!   calculations), or two relationships between one pair of tables;
//! - a measure that reads a table other than the root, or no measure reading the root (a view
//!   of dimensions alone, which Tableau resolves as an inner join);
//! - a column, level-of-detail value or computed dimension that reads a related table together
//!   with another, or a level-of-detail value or windowed column over a related table;
//! - a data source filter on a related table;
//! - a one side whose key is not unique, keys of different types, or a text key with values
//!   that differ only in case, when the staged copy's statistics say so.
//!
//! Not established against Tableau, and the reason R2 is an experiment: what Tableau shows for
//! root rows that match no related row, null keys, related rows that match none, and a one side
//! whose key is not unique (`docs/spikes/data-model.md`, "Relationships").

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rfm_ir::plan::{
    ColumnDefinition, ColumnRef, ExprNode, ParameterEffect, PlanWarning, QueryPlan, Relationship,
    ScalarType, SemiJoin, TypedExpr, WorksheetPlan,
};
use rfm_ir::semantic::{SemanticModel, WorksheetSemantics};

use super::design::Design;
use super::options::{Deviation, Experiments, PlanOptions};
use super::worksheet::{Designs, Outcome, plan_sheet, restrict};
use crate::expr::Fold;
use crate::names::{BoundRelationship, NameMap, RelationshipKey, SourceBinding};

/// The prefix of the mark of a related table's staged column while the worksheet is planned
/// against the root. Staged Delta names are slugs, which never start with an underscore.
const MARK: &str = "__rfm_t";

/// The mark of the related table numbered `index` (from 1; the root is 0 and is unmarked).
fn mark(index: usize) -> String {
    format!("{MARK}{index}__")
}

/// The index of the table a marked staged name belongs to, and the name without its mark.
fn split_mark(name: &str) -> Option<(usize, &str)> {
    let rest = name.strip_prefix(MARK)?;
    let (digits, own) = rest.split_once("__")?;
    Some((digits.parse().ok()?, own))
}

/// What planning across relationships needs of the worksheet's planning.
pub(super) struct Across<'a> {
    pub(super) model: &'a SemanticModel,
    pub(super) names: &'a NameMap,
    pub(super) options: &'a PlanOptions,
    pub(super) experiments: &'a Experiments,
    pub(super) ws: &'a WorksheetSemantics,
    pub(super) designs: &'a Designs,
    pub(super) datasource: &'a str,
    pub(super) binding: &'a SourceBinding,
}

/// One edge of the tree, oriented away from the root.
struct Edge<'b> {
    /// The key of the table nearer the root: the relationship's many side.
    many: &'b RelationshipKey,
    /// The key of the table further from it: the one side.
    one: &'b RelationshipKey,
}

/// The tables a worksheet reads, connected through the relationship tree from a root.
struct Tree<'b> {
    /// The root's relation: the table every measure reads.
    root: &'b str,
    /// The other tables, nearest first; table `i` of the tree is `tables[i - 1]`.
    tables: Vec<&'b str>,
    /// One edge per table of `tables`, in the same order: the edge to its parent.
    edges: Vec<Edge<'b>>,
}

impl Tree<'_> {
    fn index(&self, relation: &str) -> Option<usize> {
        if relation == self.root {
            return Some(0);
        }
        self.tables
            .iter()
            .position(|t| *t == relation)
            .map(|i| i + 1)
    }
}

impl Across<'_> {
    /// The worksheet planned across the relationships that connect the logical tables
    /// `relations`, with one design per table of the tree.
    ///
    /// # Errors
    ///
    /// Why R2 does not apply, for the `multipleTables` blocker's message.
    pub(super) fn plan(
        &self,
        relations: &[&str],
        counted: &BTreeSet<&str>,
        mut plan: WorksheetPlan,
        reads: BTreeSet<String>,
    ) -> Result<Outcome, String> {
        // The root is the table the measures read; try each. A count of a logical table's rows
        // (rule R2.10) is a count of the root's rows, so only the counted table can be the root.
        if counted.len() > 1 {
            let captions: Vec<&str> = counted.iter().map(|r| self.caption(r)).collect();
            return Err(format!(
                "the worksheet counts the rows of several tables ({})",
                captions.join(", ")
            ));
        }
        let mut reasons = Vec::new();
        for root in relations {
            if let Some(table) = counted.first()
                && table != root
            {
                reasons.push(format!(
                    "the count of `{}`'s rows is planned only with `{}` as the root",
                    self.caption(table),
                    self.caption(table)
                ));
                continue;
            }
            match self
                .tree(root, relations)
                .and_then(|tree| self.orient(&tree))
            {
                Ok(Oriented {
                    query,
                    designs,
                    folds,
                    parameters,
                    warnings,
                }) => {
                    // The record of what the worksheet's parameters change, as plan_sheet
                    // keeps it: the query module's inputs are read from it.
                    plan.parameters = parameters;
                    plan.warnings = warnings;
                    plan.guards = crate::dax::runtime_guards(&query);
                    plan.query = Some(query);
                    plan.blockers.clear();
                    return Ok(Outcome {
                        plan,
                        designs,
                        reads,
                        folds,
                    });
                }
                Err(reason) => reasons.push(reason),
            }
        }
        reasons.sort();
        reasons.dedup();
        Err(reasons.join("; "))
    }

    fn caption<'s>(&'s self, relation: &'s str) -> &'s str {
        self.binding
            .tables
            .iter()
            .find(|t| t.relation == relation)
            .and_then(|t| t.logical_table.as_deref())
            .unwrap_or(relation)
    }

    /// The smallest subtree of the relationship tree, rooted at `root`, that holds every table
    /// of `relations`.
    fn tree<'s>(&'s self, root: &'s str, relations: &[&'s str]) -> Result<Tree<'s>, String> {
        let mut pairs: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for r in &self.binding.relationships {
            let (a, b) = (r.first.relation.as_str(), r.second.relation.as_str());
            *pairs.entry((a.min(b), a.max(b))).or_default() += 1;
        }
        if let Some(((a, b), n)) = pairs.iter().find(|(_, n)| **n > 1) {
            return Err(format!(
                "{n} relationships join `{}` and `{}`",
                self.caption(a),
                self.caption(b)
            ));
        }
        // Breadth first from the root: each reached table's edge to its parent.
        let mut parent: BTreeMap<&str, Edge<'s>> = BTreeMap::new();
        let mut order = Vec::new();
        let mut queue = VecDeque::from([root]);
        let mut seen = BTreeSet::from([root]);
        while let Some(at) = queue.pop_front() {
            for r in &self.binding.relationships {
                let BoundRelationship { first, second } = r;
                let (near, far) = if first.relation == at {
                    (first, second)
                } else if second.relation == at {
                    (second, first)
                } else {
                    continue;
                };
                if seen.insert(far.relation.as_str()) {
                    parent.insert(
                        far.relation.as_str(),
                        Edge {
                            many: near,
                            one: far,
                        },
                    );
                    order.push(far.relation.as_str());
                    queue.push_back(far.relation.as_str());
                }
            }
        }
        let mut needed = BTreeSet::new();
        for relation in relations {
            if *relation == root {
                continue;
            }
            if !seen.contains(relation) {
                return Err(format!(
                    "no relationship of one equality connects `{}` to `{}`",
                    self.caption(relation),
                    self.caption(root)
                ));
            }
            let mut at = *relation;
            while at != root && needed.insert(at) {
                at = parent[at].many.relation.as_str();
            }
        }
        let mut tables = Vec::new();
        let mut edges = Vec::new();
        for table in order.into_iter().filter(|t| needed.contains(t)) {
            if let Some(edge) = parent.remove(table) {
                tables.push(table);
                edges.push(edge);
            }
        }
        Ok(Tree {
            root,
            tables,
            edges,
        })
    }

    /// Why an edge's keys cannot carry a many-to-one relationship, when the staged copy's
    /// statistics show it.
    fn check_keys(&self, edge: &Edge) -> Result<(), String> {
        let field = |k: &RelationshipKey| self.binding.fields.get(&k.field);
        let (Some(many), Some(one)) = (field(edge.many), field(edge.one)) else {
            return Err("a relationship's key is not staged".to_owned());
        };
        if many.value_type != one.value_type || many.value_type.is_none() {
            return Err(format!(
                "the keys {} and {} have different types",
                edge.many.field, edge.one.field
            ));
        }
        if many.has_case_variants() == Some(true) || one.has_case_variants() == Some(true) {
            return Err(format!(
                "the text key {} or {} holds values that differ only in case, which the \
                 derive step's binary match and Tableau's collation would relate differently",
                edge.many.field, edge.one.field
            ));
        }
        let live = self.binding.statistics_command.is_some();
        // R2.6: the derive step's match is binary; whether Tableau's ignores trailing spaces is
        // not established, so a text key that has any is not related.
        if many.value_type == Some(ScalarType::String) {
            for (key, column) in [(edge.many, many), (edge.one, one)] {
                match column.trailing_space_count {
                    Some(n) if n > 0 => {
                        return Err(format!(
                            "the text key {} holds {n} values that end in white space, which \
                             Tableau may relate to the same values without it (R2.6)",
                            key.field
                        ));
                    }
                    None if live => {
                        return Err(format!(
                            "whether the text key {} holds values that end in white space is \
                             not known: the staged copy's statistics do not count it (R2.6)",
                            key.field
                        ));
                    }
                    _ => {}
                }
            }
        }
        // R2.5: a null key on the one side would be a real member that the many side's null and
        // unmatched keys (null integer keys) relate to; Tableau relates no null key.
        if let Some(nulls) = one.null_count.filter(|n| *n > 0) {
            return Err(format!(
                "the key {} of `{}` holds {nulls} nulls, which the model would relate to the \
                 rows of `{}` whose key is null or matches nothing (R2.5)",
                edge.one.field,
                self.caption(&edge.one.relation),
                self.caption(&edge.many.relation)
            ));
        }
        let rows = self
            .binding
            .tables
            .iter()
            .find(|t| t.relation == edge.one.relation)
            .and_then(|t| t.row_count);
        match (one.distinct_count, rows) {
            (Some(distinct), Some(rows)) if distinct != rows => Err(format!(
                "the key {} of `{}` is not unique ({distinct} distinct values on {rows} rows, \
                 nulls not counted): a many-to-many relationship is not planned",
                edge.one.field,
                self.caption(&edge.one.relation)
            )),
            (None, _) | (_, None) if live => Err(format!(
                "whether the key {} of `{}` is unique is not known: the staged copy's \
                 statistics do not count it",
                edge.one.field,
                self.caption(&edge.one.relation)
            )),
            _ => Ok(()),
        }
    }

    /// The worksheet planned with `tree.root` as the root, with the conditions on parameters
    /// its plan depends on.
    fn orient(&self, tree: &Tree) -> Result<Oriented, String> {
        for edge in &tree.edges {
            self.check_keys(edge)?;
        }
        let names = marked(self.names, self.datasource, self.binding, tree);
        let outcome = plan_sheet(
            self.model,
            &names,
            self.options,
            &Experiments {
                relationships: false,
                ..*self.experiments
            },
            self.ws,
            self.designs,
        );
        let (Some(mut query), [design]) = (outcome.plan.query, outcome.designs.as_slice()) else {
            let first = outcome.plan.blockers.first().map(|b| b.message.clone());
            return Err(first.unwrap_or_else(|| "it does not plan".to_owned()));
        };
        let mut root = design.clone();
        let mut related: Vec<Design> = Vec::new();
        for relation in &tree.tables {
            let existing = self
                .designs
                .get(&(self.datasource.to_owned(), (*relation).to_owned()))
                .cloned();
            let design = match existing {
                Some(d) => d,
                None => Design::new(
                    self.model,
                    self.datasource,
                    &restrict(self.names, self.datasource, self.binding, relation).sources
                        [self.datasource],
                )
                .ok_or_else(|| {
                    format!(
                        "the related table `{}` is not staged",
                        self.caption(relation)
                    )
                })?,
            };
            related.push(design);
        }

        // Move every column that reads only one related table to that table's design.
        let mut moved: BTreeMap<String, ColumnRef> = BTreeMap::new();
        let mut kept = Vec::new();
        for column in std::mem::take(&mut root.columns) {
            let target = match &column.definition {
                ColumnDefinition::Copy { column: source } => split_mark(source).map(|(i, own)| {
                    (
                        i,
                        ColumnDefinition::Copy {
                            column: own.to_owned(),
                        },
                    )
                }),
                ColumnDefinition::Microseconds { column: source } => {
                    split_mark(source).map(|(i, own)| {
                        (
                            i,
                            ColumnDefinition::Microseconds {
                                column: own.to_owned(),
                            },
                        )
                    })
                }
                ColumnDefinition::Derived { expr } => {
                    let marks: BTreeSet<Option<usize>> = sources(expr)
                        .iter()
                        .map(|s| split_mark(s).map(|(i, _)| i))
                        .collect();
                    match marks.iter().copied().collect::<Vec<_>>().as_slice() {
                        [Some(i)] => {
                            if has_window(expr) {
                                return Err(format!(
                                    "the column `{}` aggregates the related table `{}`",
                                    column.name,
                                    related[i - 1].table
                                ));
                            }
                            let mut expr = expr.clone();
                            unmark(&mut expr);
                            Some((*i, ColumnDefinition::Derived { expr }))
                        }
                        [] | [None] => None,
                        _ => {
                            return Err(format!(
                                "the column `{}` reads several tables",
                                column.name
                            ));
                        }
                    }
                }
                ColumnDefinition::Rank { column: source, .. } if split_mark(source).is_some() => {
                    // The rank is computed over the staged rows of the root, which do not hold
                    // the related table's column; ordering by it there is not established.
                    return Err(format!(
                        "the column `{}` ranks the text of a related table",
                        column.name
                    ));
                }
                ColumnDefinition::Key { .. }
                | ColumnDefinition::Rank { .. }
                | ColumnDefinition::Geocode { .. } => None,
            };
            match target {
                Some((i, definition)) => {
                    let represents: Vec<&rfm_ir::NodeId> = column.represents.iter().collect();
                    let to = related[i - 1].adopt(
                        definition,
                        column.value_type,
                        &column.name,
                        &represents,
                    );
                    moved.insert(column.name.clone(), to);
                }
                None => kept.push(column),
            }
        }
        root.columns = kept;
        if root
            .row_filters
            .iter()
            .any(|f| moved.contains_key(&f.column))
        {
            return Err("a data source filter reads a related table".to_owned());
        }
        if !root.semi_joins.is_empty()
            && self.options.deviation != Some(Deviation::RelationshipAsInnerJoin)
        {
            return Err("a semi join is planned on the root".to_owned());
        }

        // Every measure reads the root, and none reads a related table.
        let mut reads_root = false;
        for measure in &query.measures {
            let mut reads_related = false;
            crate::functions::visit(&measure.expr, &mut |e| {
                if let ExprNode::Column { column } = &e.node
                    && column.table == root.table
                {
                    if moved.contains_key(&column.column) {
                        reads_related = true;
                    } else {
                        reads_root = true;
                    }
                }
            });
            if reads_related {
                return Err(format!(
                    "the measure `{}` reads a table related to `{}`",
                    measure.name, root.table
                ));
            }
        }
        if !reads_root {
            return Err(format!("no measure reads `{}`", root.table));
        }
        let reads_moved = |value: &serde_json::Value| {
            let mut found = false;
            visit_refs(value, &mut |c| {
                found |= c.table == root.table && moved.contains_key(&c.column);
            });
            found
        };
        for lod in &query.lods {
            if reads_moved(&serde_json::to_value(lod).map_err(|e| e.to_string())?) {
                return Err(format!(
                    "the level-of-detail value `{}` reads a related table",
                    lod.name
                ));
            }
        }
        for d in &query.computed_dimensions {
            if reads_moved(&serde_json::to_value(d).map_err(|e| e.to_string())?) {
                return Err(format!(
                    "the computed dimension `{}` reads a related table",
                    d.column.column
                ));
            }
        }
        query = retarget(&query, &root.table, &moved)?;

        // One relationship per edge, on integer keys numbered from the one side's values.
        for (i, edge) in tree.edges.iter().enumerate() {
            let label = format!("{} Key", related[i].table);
            let to = related[i].key_column(
                &edge.one.delta_name,
                &edge.one.delta_table,
                &edge.one.delta_name,
                &label,
            );
            // Breadth-first order puts a parent before its children, so its index is known.
            let many = match tree.index(&edge.many.relation) {
                Some(0) => &mut root,
                Some(parent) => &mut related[parent - 1],
                None => return Err("a relationship leaves the tree".to_owned()),
            };
            let from = many.key_column(
                &edge.many.delta_name,
                &edge.one.delta_table,
                &edge.one.delta_name,
                &label,
            );
            many.relationships.push(Relationship { from, to });
            many.relationships.sort();
            many.relationships.dedup();
            if self.options.deviation == Some(Deviation::RelationshipAsInnerJoin) {
                // What an inner join does to the many side: its rows with no match go.
                let join = SemiJoin {
                    column: edge.many.delta_name.clone(),
                    table: edge.one.delta_table.clone(),
                    key: edge.one.delta_name.clone(),
                };
                if !many.semi_joins.contains(&join) {
                    many.semi_joins.push(join);
                    many.semi_joins.sort();
                }
            }
        }

        crate::dax::query(&query).map_err(|e| e.to_string())?;
        let mut designs = vec![root];
        designs.extend(related);
        for d in &designs {
            crate::sql::derive_sql_with(&d.clone().finish(), self.options.deviation)
                .map_err(|e| e.to_string())?;
        }
        Ok(Oriented {
            query,
            designs,
            folds: outcome.folds,
            parameters: outcome.plan.parameters,
            warnings: outcome.plan.warnings,
        })
    }
}

/// A worksheet planned across a relationship tree.
struct Oriented {
    query: QueryPlan,
    /// The root's design first, then each related table's.
    designs: Vec<Design>,
    folds: Vec<Fold>,
    parameters: Vec<ParameterEffect>,
    /// What the plan answers over budget (`groupingMembers`), bounded while the worksheet is
    /// planned against the root, where every table's columns hold their staged counts.
    warnings: Vec<PlanWarning>,
}

/// The name map with `datasource` bound to the root's staged table, holding its own fields and
/// those of the tree's other tables under marked staged names.
fn marked(names: &NameMap, datasource: &str, binding: &SourceBinding, tree: &Tree) -> NameMap {
    let mut binding = binding.clone();
    binding.tables.retain(|t| t.relation == tree.root);
    binding
        .fields
        .retain(|_, c| tree.index(&c.relation).is_some());
    for column in binding.fields.values_mut() {
        if let Some(i) = tree.index(&column.relation).filter(|i| *i > 0) {
            column.relation = tree.root.to_owned();
            column.delta_name = format!("{}{}", mark(i), column.delta_name);
        }
    }
    binding.relationships.clear();
    let mut names = names.clone();
    names.sources.insert(datasource.to_owned(), binding);
    names
}

/// Every column reference in a serialised plan part: an object of exactly the two fields of a
/// [`ColumnRef`].
pub(super) fn visit_refs(value: &serde_json::Value, f: &mut impl FnMut(&ColumnRef)) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(c) = as_ref(map) {
                f(&c);
                return;
            }
            map.values().for_each(|v| visit_refs(v, f));
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| visit_refs(v, f)),
        _ => {}
    }
}

fn as_ref(map: &serde_json::Map<String, serde_json::Value>) -> Option<ColumnRef> {
    if map.len() != 2 {
        return None;
    }
    Some(ColumnRef {
        table: map.get("table")?.as_str()?.to_owned(),
        column: map.get("column")?.as_str()?.to_owned(),
    })
}

/// The query with every reference to a moved column of `table` replaced by the column it moved
/// to. The rewrite goes through the plan's serialised form so that it reaches every
/// [`ColumnRef`] the query holds, in whatever part of the plan another rule adds one.
fn retarget(
    query: &QueryPlan,
    table: &str,
    moved: &BTreeMap<String, ColumnRef>,
) -> Result<QueryPlan, String> {
    fn walk(value: &mut serde_json::Value, table: &str, moved: &BTreeMap<String, ColumnRef>) {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(c) = as_ref(map) {
                    if c.table == table
                        && let Some(to) = moved.get(&c.column)
                    {
                        map.insert("table".to_owned(), to.table.clone().into());
                        map.insert("column".to_owned(), to.column.clone().into());
                    }
                    return;
                }
                map.values_mut().for_each(|v| walk(v, table, moved));
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(|v| walk(v, table, moved)),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(query).map_err(|e| e.to_string())?;
    walk(&mut value, table, moved);
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// The staged columns a row-level expression reads.
fn sources(expr: &TypedExpr) -> Vec<String> {
    let mut out = Vec::new();
    crate::functions::visit(expr, &mut |e| {
        if let ExprNode::Source { column } = &e.node {
            out.push(column.clone());
        }
    });
    out
}

fn has_window(expr: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        found |= matches!(e.node, ExprNode::Window { .. });
    });
    found
}

/// Removes the marks from the staged columns an expression reads.
fn unmark(expr: &mut TypedExpr) {
    match &mut expr.node {
        ExprNode::Source { column } => {
            if let Some((_, own)) = split_mark(column) {
                *column = own.to_owned();
            }
        }
        ExprNode::Column { .. }
        | ExprNode::Literal { .. }
        | ExprNode::Lod { .. }
        | ExprNode::Parameter { .. }
        | ExprNode::Cell { .. } => {}
        ExprNode::Unary { operand, .. } => unmark(operand),
        ExprNode::Binary { left, right, .. } => {
            unmark(left);
            unmark(right);
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                unmark(&mut branch.when);
                unmark(&mut branch.then);
            }
            if let Some(otherwise) = otherwise {
                unmark(otherwise);
            }
        }
        ExprNode::Call { args, .. } => args.iter_mut().for_each(unmark),
        ExprNode::Aggregate { arg, .. } => unmark(arg),
        ExprNode::Window {
            arg, partition_by, ..
        } => {
            unmark(arg);
            partition_by.iter_mut().for_each(unmark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_round_trip() {
        assert_eq!(
            split_mark(&format!("{}amount", mark(12))),
            Some((12, "amount"))
        );
        assert_eq!(split_mark("amount"), None);
        assert_eq!(split_mark("__rfm_tx__amount"), None);
    }
}
