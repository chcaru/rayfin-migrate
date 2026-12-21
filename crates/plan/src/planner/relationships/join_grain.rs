//! R3's A → U ← B calculation: preserve A's rows and count the join's copies in the derive.

use rfm_ir::NodeId;
use rfm_ir::calc::{Expr, LodKind};
use rfm_ir::plan::{ColumnRef, GroupedLookup, GroupedLookupKey, Literal, QueryPlan};
use rfm_ir::semantic::{Calc, CalcLevel, FilterKind, FilterScope};

use super::{
    Across, BTreeMap, BTreeSet, BinaryOperator, Branch, ColumnDefinition, Design, Deviation, Edge,
    ExprNode, Lookup, ModelColumn, Refusal, ScalarFunction, ScalarType, Tree, TypedExpr,
    one_side_window, retarget, source, sources, split_mark, table_marks, unmark, visit_mut,
    visit_refs,
};
use crate::expr::{DateSettings, Lowering, typed};
use crate::planner::measures::join_grain::{
    JoinAggregateInput, join_has_native_measure, lower_join_measures, reads_join,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Path {
    bridge: usize,
    other: usize,
}

impl Path {
    fn to(tree: &Tree, other: usize) -> Option<Self> {
        let mut edges = tree.path(other);
        let (_, Some(bridge), None) = (edges.next()?, edges.next(), edges.next()) else {
            return None;
        };
        Some(Self {
            bridge: bridge + 1,
            other,
        })
    }

    fn edges<'a, 't>(self, tree: &'a Tree<'t>) -> (&'a Edge<'t>, Edge<'t>) {
        let forward = &tree.edges[self.bridge - 1];
        let other = &tree.edges[self.other - 1];
        let reverse = Edge {
            many: other.one,
            one: other.many,
            relationship: other.relationship,
        };
        (forward, reverse)
    }
}

pub(super) struct JoinGrain {
    path: Path,
    pub(super) lookup: Lookup,
    /// The marked column's row value with B's per-key inputs, including the case of absent B.
    pub(super) values: BTreeMap<String, TypedExpr>,
}

impl JoinGrain {
    pub(super) fn other_edge(&self) -> usize {
        self.path.other - 1
    }

    pub(super) fn bridge_edge(&self) -> usize {
        self.path.bridge - 1
    }

    pub(super) fn weight(&self) -> TypedExpr {
        let count = count_name(&self.lookup.name);
        typed(
            ScalarType::Integer,
            false,
            ExprNode::Call {
                function: ScalarFunction::IfNull,
                args: vec![source(ScalarType::Integer, true, &count), zero()],
            },
        )
    }

    pub(super) fn joined(&self) -> TypedExpr {
        binary(
            BinaryOperator::Gt,
            self.weight(),
            zero(),
            ScalarType::Boolean,
        )
    }

    pub(super) fn register(&self, root: &mut Design) -> Result<(), Refusal> {
        if let Some(prior) = root.lookups.iter_mut().find(|l| l.name == self.lookup.name) {
            if !prior.merge_columns(&self.lookup) {
                return Err("a grouped lookup has different definitions in two worksheets".into());
            }
        } else {
            root.lookups.push(self.lookup.clone());
            root.lookups.sort_by(|a, b| a.name.cmp(&b.name));
        }
        Ok(())
    }

    pub(super) fn check_staged_rows(&self, related: &[Design]) -> Result<(), Refusal> {
        if [self.bridge_edge(), self.other_edge()]
            .iter()
            .any(|&i| !related[i].row_filters.is_empty() || !related[i].semi_joins.is_empty())
        {
            return Err(Refusal::member(
                "joinDataSourceFilter",
                "a data source filter restricts the bridge or the other many side",
            ));
        }
        Ok(())
    }

    pub(super) fn check_lod_dimensions(
        &self,
        query: &QueryPlan,
        columns: &[ModelColumn],
    ) -> Result<(), Refusal> {
        for lod in &query.lods {
            if lod.dimensions.iter().any(|d| {
                d.table == query.table
                    && columns.iter().any(|c| {
                        if c.name != d.column {
                            return false;
                        }
                        match &c.definition {
                            ColumnDefinition::Copy { column }
                            | ColumnDefinition::Microseconds { column } => {
                                split_mark(column).is_some_and(|(i, _)| i == self.path.other)
                            }
                            ColumnDefinition::Derived { expr } => {
                                table_marks(expr) == BTreeSet::from([Some(self.path.other)])
                            }
                            _ => false,
                        }
                    })
            }) {
                return Err(Refusal::member(
                    "joinDimensionOfOther",
                    format!(
                        "the level-of-detail expression `{}` groups by the other many side",
                        lod.name
                    ),
                ));
            }
        }
        Ok(())
    }
}

impl Across<'_> {
    /// An unlisted sort measure is absent from the query, but its saved sort still uses J.
    pub(in crate::planner) fn hidden_join_sort(
        &self,
        root: &str,
        design: &Design,
        query: &QueryPlan,
    ) -> Option<Refusal> {
        if self.ws.sorts.is_empty()
            || !join_has_native_measure(self.model, design, query, &BTreeSet::new()).ok()?
        {
            return None;
        }
        self.ws
            .sorts
            .iter()
            .filter_map(|s| self.model.instance(s.using.as_ref()?)?.field.as_ref())
            .any(|id| {
                self.field_reaches(id, |read| {
                    let tables = self.field_relations(read);
                    tables.len() == 2
                        && tables.contains(root)
                        && tables.iter().filter(|&&other| other != root).any(|&other| {
                            self.field_join(read, root, other).is_some()
                                || self.field_join(read, other, root).is_some()
                        })
                })
            })
            .then(join_dimension_with_native)
    }

    pub(super) fn check_native_join_view(
        &self,
        design: &Design,
        query: &QueryPlan,
        columns: &BTreeSet<String>,
    ) -> Result<(), Refusal> {
        let is_join = |c: &ColumnRef| c.table == design.table && columns.contains(&c.column);
        let fields: BTreeSet<_> = design
            .columns
            .iter()
            .filter(|c| columns.contains(&c.name))
            .flat_map(|c| &c.represents)
            .collect();
        let from_join = |instance: &NodeId| {
            self.model
                .instance(instance)
                .and_then(|i| i.field.as_ref())
                .is_some_and(|id| self.field_reaches(id, |read| fields.contains(read)))
                || query
                    .measures
                    .iter()
                    .any(|m| &m.instance == instance && reads_join(&m.expr, &design.table, columns))
        };
        if query.group_by.iter().any(is_join)
            || query
                .computed_dimensions
                .iter()
                .any(|d| d.reads.iter().any(is_join))
            || query.lods.iter().any(|l| l.dimensions.iter().any(is_join))
            || self
                .ws
                .sorts
                .iter()
                .flat_map(|s| s.field.iter().chain(&s.using))
                .any(from_join)
            || query.table_calcs.iter().any(|calc| {
                calc.order_by.iter().any(is_join)
                    || calc.sort.as_ref().is_some_and(|sort| {
                        query.measures.iter().any(|m| {
                            m.name == sort.measure && reads_join(&m.expr, &design.table, columns)
                        })
                    })
            })
        {
            return Err(join_dimension_with_native());
        }
        Ok(())
    }

    pub(super) fn lower_join_query(
        &self,
        root: &mut Design,
        query: &mut QueryPlan,
        join: &JoinGrain,
        moved: &BTreeMap<String, ColumnRef>,
        native: bool,
    ) -> Result<(), Refusal> {
        let columns: BTreeSet<_> = join
            .values
            .keys()
            .map(|name| moved[name].column.clone())
            .collect();
        let mut used_in_filter = BTreeSet::new();
        if native {
            let mut inspect = |c: &ColumnRef| {
                if c.table == root.table && columns.contains(&c.column) {
                    used_in_filter.insert(c.column.clone());
                }
            };
            for value in [
                serde_json::to_value(&query.filters),
                serde_json::to_value(&query.computed_filters),
            ] {
                visit_refs(&value.map_err(|e| e.to_string())?, &mut inspect);
            }
        }
        let drop_unjoined = !used_in_filter.is_empty()
            && self.options.deviation == Some(Deviation::JoinFilterDropsUnjoined);
        if !used_in_filter.is_empty() && !drop_unjoined {
            let mut filter_columns = BTreeMap::new();
            for (before, expr) in &join.values {
                let name = &moved[before].column;
                if used_in_filter.contains(name) {
                    filter_columns.insert(
                        name.clone(),
                        root.late_column(expr, &format!("{name} (filter value)")),
                    );
                }
            }
            // Only the filter uses the value with B absent. The J measure still skips w = 0.
            let filters = retarget(query, &root.table, &filter_columns)?;
            query.filters = filters.filters;
            query.computed_filters = filters.computed_filters;
        }
        lower_join_measures(
            root,
            query,
            JoinAggregateInput {
                model: self.model,
                columns: &columns,
                weight: join.weight(),
                joined: join.joined(),
                only_joined: !native || drop_unjoined,
                ignore_weight: self.options.deviation == Some(Deviation::JoinCalcAsLookup),
                worksheet: &self.ws.id,
            },
        )
    }

    pub(super) fn join_grain(
        &self,
        tree: &Tree,
        columns: &[ModelColumn],
    ) -> Result<Option<JoinGrain>, Refusal> {
        let mut path = None;
        let mut candidates = Vec::new();
        for column in columns {
            let ColumnDefinition::Derived { expr } = &column.definition else {
                continue;
            };
            let Some(found) = join_path(tree, expr, &column.name)? else {
                continue;
            };
            let (forward, reverse) = found.edges(tree);
            if self.known_chain(forward, &reverse) {
                continue;
            }
            if path.is_some_and(|p| p != found) {
                return Ok(None);
            }
            path = Some(found);
            candidates.push((column, expr));
        }
        let Some(path) = path else { return Ok(None) };
        let (forward, reverse) = path.edges(tree);
        let bridge = forward.one.relation.as_str();
        let other = reverse.many.relation.as_str();
        let keys_a = self.check_keys(forward, true)?;
        let keys_b = self.check_keys(&reverse, true)?;
        for (column, expr) in &candidates {
            if outside_windows(expr).contains(&Some(path.other)) {
                return Err(join_row_value(&column.name));
            }
        }
        self.join_view_refusal(tree.root, bridge, other)?;
        for edge in [forward, &reverse] {
            for key in [edge.many, edge.one] {
                if self.counts(key)?.is_some_and(|c| c.null_keys > 0) {
                    return Err(Refusal::member(
                        "joinNullKey",
                        format!(
                            "the join key {} of `{}` has nulls",
                            key.describe(),
                            self.caption(&key.relation)
                        ),
                    ));
                }
            }
            self.check_lookup_uniqueness(edge)?;
        }
        for key in [forward.many, reverse.many] {
            if self.counts(key)?.is_some_and(|c| c.unmatched > 0) {
                return Err(Refusal::member(
                    "joinUnmatched",
                    format!(
                        "the join key {} of `{}` has rows with no match in `{}`",
                        key.describe(),
                        self.caption(&key.relation),
                        self.caption(bridge)
                    ),
                ));
            }
        }
        // Per-edge counts cannot tell if an unmatched bridge row carries other-side rows.
        if self.counts(forward.one)?.is_some_and(|c| c.unmatched > 0) {
            return Err(Refusal::member(
                "joinUnmatched",
                format!(
                    "the join key {} of `{}` has rows with no match in `{}`; rows of `{}` \
                     at those keys would be left out, and the statistics do not say whether \
                     any are present",
                    forward.one.describe(),
                    self.caption(bridge),
                    self.caption(tree.root),
                    self.caption(other)
                ),
            ));
        }
        let mut lookup = self.lookup(forward, &keys_a, Vec::new())?;
        // A grouped lookup and a plain lookup of the bridge can coexist on the same A row.
        let keys: Vec<GroupedLookupKey> = self
            .lookup(&reverse, &keys_b, Vec::new())?
            .keys
            .into_iter()
            .map(|pair| GroupedLookupKey {
                bridge: pair.key,
                value: pair.column,
            })
            .collect();
        let mut values = BTreeMap::new();
        let mut fixed = BTreeMap::new();
        for (column, expr) in candidates {
            let mut value = expr.clone();
            visit_mut(&mut value, &mut |e| {
                let ExprNode::Window {
                    arg, partition_by, ..
                } = &e.node
                else {
                    return Ok(());
                };
                if one_side_window(e) != Some(path.other) {
                    if !table_marks(arg).contains(&Some(path.other))
                        && partition_by
                            .iter()
                            .any(|d| table_marks(d).contains(&Some(path.other)))
                    {
                        return Err(Refusal::member(
                            "joinDimensionOfOther",
                            format!(
                                "a level-of-detail dimension of `{}` reads the other many side",
                                column.name
                            ),
                        ));
                    }
                    let marks = table_marks(e);
                    return Err(
                        if marks.contains(&None) && marks.contains(&Some(path.other)) {
                            join_inside_lod(&column.name)
                        } else {
                            Refusal::member(
                                "joinLodOfOwn",
                                format!(
                                    "the join calculation `{}` contains a FIXED of the root table",
                                    column.name
                                ),
                            )
                        },
                    );
                }
                let mut definition = e.clone();
                unmark(&mut definition);
                let mut exact = true;
                crate::functions::visit(&definition, &mut |v| {
                    if let ExprNode::Window { partition_by, .. } = &v.node {
                        exact &= partition_by.len() == keys.len()
                            && keys.iter().all(|k| partition_by.contains(&k.value))
                            && partition_by
                                .iter()
                                .all(|p| keys.iter().any(|k| &k.value == p));
                    }
                });
                if !exact {
                    return Err(join_row_value(&column.name));
                }
                let name = format!("__rfm_fixed_{}", super::definition_digest(&definition)?);
                e.node = ExprNode::Source {
                    column: name.clone(),
                };
                e.nullable = true;
                if fixed
                    .insert(name, definition.clone())
                    .is_some_and(|old| old != definition)
                {
                    return Err("different grouped lookup values have the same digest".into());
                }
                Ok(())
            })?;
            if sources(&value).iter().any(|s| split_mark(s).is_some()) {
                return Err(join_row_value(&column.name));
            }
            values.insert(column.name.clone(), value);
        }
        let mut grouped = GroupedLookup {
            table: reverse.many.delta_table.clone(),
            keys,
            values: fixed,
            count: String::new(),
        };
        lookup.name = format!(
            "__rfm_join_{}",
            super::definition_digest(&(&lookup, &grouped))?
        );
        for value in values.values_mut() {
            super::remap_sources(value, &|column| {
                grouped
                    .values
                    .contains_key(column)
                    .then(|| lookup.grouped_value_name(column))
            });
        }
        grouped.count = count_name(&lookup.name);
        lookup.grouped = Some(grouped);
        Ok(Some(JoinGrain {
            path,
            lookup,
            values,
        }))
    }

    pub(super) fn reversed_join(
        &self,
        tree: &Tree,
        expr: &TypedExpr,
        marks: &BTreeSet<Option<usize>>,
    ) -> bool {
        marks.len() == 2
            && marks.contains(&None)
            && marks.iter().flatten().any(|&i| {
                Path::to(tree, i).is_some_and(|path| {
                    let (forward, reverse) = path.edges(tree);
                    reverse_inputs(expr, path) && !self.known_chain(forward, &reverse)
                })
            })
    }

    fn known_chain(&self, a: &Edge<'_>, b: &Edge<'_>) -> bool {
        // A proven A → U → B (or the reverse) belongs to the existing fan-out rule.
        let counts = |key: &super::RelationshipKey| key.counts.zip(self.rows(key));
        let unique =
            |key| counts(key).is_some_and(|(c, rows)| c.distinct == rows && c.null_keys == 0);
        let repeated = |key| {
            counts(key).is_some_and(|(c, rows)| c.distinct < rows.saturating_sub(c.null_keys))
        };
        [(a, b), (b, a)]
            .into_iter()
            .any(|(a, b)| repeated(a.many) && unique(a.one) && repeated(b.one) && unique(b.many))
    }

    fn join_view_refusal(&self, root: &str, bridge: &str, other: &str) -> Result<(), Refusal> {
        for filter in self
            .ws
            .filters
            .iter()
            .filter_map(|id| self.model.filter(id))
        {
            if filter.context {
                return Err(Refusal::member(
                    "joinContextFilter",
                    "a context filter changes the rows of the join",
                ));
            }
            let mut fields: Vec<&NodeId> = filter
                .field
                .field
                .iter()
                .chain(&filter.references)
                .collect();
            if let FilterKind::Tuples { fields: levels, .. } = &filter.kind {
                fields.extend(levels.iter().filter_map(|f| f.field.as_ref()));
            }
            for field in fields {
                let reads = self.field_relations(field);
                match filter.scope {
                    FilterScope::DataSource { .. }
                        if reads.contains(bridge) || reads.contains(other) =>
                    {
                        return Err(Refusal::member(
                            "joinDataSourceFilter",
                            format!(
                                "the data source filter {} reads the bridge or the other many side",
                                filter.id
                            ),
                        ));
                    }
                    FilterScope::Worksheet { .. }
                        if reads.contains(other) && !reads.contains(root) =>
                    {
                        return Err(Refusal::member(
                            "joinFilterOnOther",
                            format!(
                                "the worksheet filter {} reads the other many side",
                                filter.id
                            ),
                        ));
                    }
                    _ => {}
                }
            }
        }
        if self
            .ws
            .grain
            .dimensions
            .iter()
            .filter_map(|id| self.model.instance(id)?.field.as_ref())
            .any(|field| {
                let reads = self.field_relations(field);
                reads.len() == 1 && reads.contains(other)
            })
        {
            return Err(Refusal::member(
                "joinDimensionOfOther",
                format!(
                    "the view groups by a dimension from `{}`",
                    self.caption(other)
                ),
            ));
        }
        Ok(())
    }

    /// Only recognizes named J refusals when an earlier lowering blocker prevented a
    /// physical candidate, e.g. a join read inside an unsupported nested LOD.
    pub(in crate::planner) fn blocked_join_grain(&self) -> Option<Refusal> {
        if self.ws.measures.is_empty() {
            return None;
        }
        for field in self
            .ws
            .calcs
            .iter()
            .filter_map(|c| self.model.field(&c.calc))
        {
            let Some(calc) = &field.calc else { continue };
            if calc.level != Some(CalcLevel::RowLevel) || !calc.lod.in_closure {
                continue;
            }
            let reads: Vec<_> = self.field_relations(&field.id).into_iter().collect();
            let [a, b] = reads.as_slice() else {
                continue;
            };
            let Some(body) = &calc.expr else { continue };
            let raw = self.direct_relations(calc, body);
            let (root, other) = if raw.contains(b) && !raw.contains(a) {
                (b, a)
            } else {
                (a, b)
            };
            let Ok(tree) = self.tree(root, &[root, other]) else {
                continue;
            };
            let Some(path) = tree.index(other).and_then(|i| Path::to(&tree, i)) else {
                continue;
            };
            let (forward, reverse) = path.edges(&tree);
            if self.known_chain(forward, &reverse)
                || [forward, &reverse]
                    .iter()
                    .any(|edge| self.check_one_side_parts(edge, |_| Ok(())).is_err())
            {
                continue;
            }
            if self.native_join_partition(calc, body, root, other)
                || self.native_join_partition(calc, body, other, root)
            {
                return Some(join_dimension_with_native());
            }
            if self.mixed_lod(calc, body) {
                return Some(join_inside_lod(&field.name));
            }
            if calc
                .lod
                .kinds
                .iter()
                .any(|k| matches!(k, LodKind::Include | LodKind::Exclude))
            {
                return Some(join_row_value(&field.name));
            }
            if let Err(reason) = self.join_view_refusal(root, &reverse.one.relation, other) {
                return Some(reason);
            }
        }
        None
    }

    fn native_join_partition(&self, calc: &Calc, expr: &Expr, root: &str, other: &str) -> bool {
        if let Expr::Lod(lod) = expr
            && references_in(calc, &lod.body)
                .flat_map(|id| self.field_relations(id))
                .collect::<BTreeSet<_>>()
                == BTreeSet::from([root])
            && lod.dimensions.iter().any(|d| {
                references_in(calc, d).any(|id| {
                    self.field_reaches(id, |read| self.field_join(read, root, other).is_some())
                })
            })
        {
            return true;
        }
        expr.children()
            .into_iter()
            .any(|child| self.native_join_partition(calc, child, root, other))
    }

    fn field_reaches(&self, id: &NodeId, mut matches: impl FnMut(&NodeId) -> bool) -> bool {
        let mut todo = vec![id];
        let mut seen = BTreeSet::new();
        while let Some(id) = todo.pop() {
            if seen.insert(id) {
                if matches(id) {
                    return true;
                }
                if let Some(field) = self.model.field(id) {
                    todo.extend(&field.depends_on);
                }
            }
        }
        false
    }

    fn field_join(&self, id: &NodeId, root: &str, other: &str) -> Option<JoinGrain> {
        let field = self.model.field(id)?;
        let calc = field.calc.as_ref()?;
        if !calc.lod.in_closure || self.field_relations(id) != BTreeSet::from([root, other]) {
            return None;
        }
        let tree = self.tree(root, &[root, other]).ok()?;
        let names = super::marked(self.names, self.datasource, self.binding, &tree);
        let mut lower = Lowering::new(self.model, names.sources.get(self.datasource)?);
        lower.params.clock = self.options.reading();
        if let Some(info) = self
            .model
            .datasources
            .iter()
            .find(|d| d.name == self.datasource)
        {
            lower.dates = DateSettings::of(info);
        }
        let candidate = |expr: &TypedExpr| {
            self.join_grain(
                &tree,
                &[ModelColumn {
                    name: field.name.clone(),
                    delta_name: String::new(),
                    value_type: expr.value_type,
                    definition: ColumnDefinition::Derived { expr: expr.clone() },
                    represents: Vec::new(),
                    finishing: false,
                }],
            )
            .ok()
            .flatten()
        };
        match calc.level? {
            CalcLevel::RowLevel => candidate(&lower.field_under_aggregate(field)?),
            CalcLevel::Aggregate | CalcLevel::AggregateWithLod => {
                let mut join = None;
                let expr = lower.field_aggregate(field)?;
                crate::functions::visit(&expr, &mut |value| {
                    if join.is_none()
                        && let ExprNode::Aggregate { arg, .. } = &value.node
                    {
                        join = candidate(arg);
                    }
                });
                join
            }
            CalcLevel::TableCalc => None,
        }
    }

    fn mixed_lod(&self, calc: &Calc, expr: &Expr) -> bool {
        if let Expr::Lod(lod) = expr {
            let reads: BTreeSet<_> = references_in(calc, &lod.body)
                .flat_map(|id| self.field_relations(id))
                .collect();
            if reads.len() > 1 {
                return true;
            }
        }
        expr.children()
            .into_iter()
            .any(|child| self.mixed_lod(calc, child))
    }

    fn direct_relations(&self, calc: &Calc, expr: &Expr) -> BTreeSet<&str> {
        if matches!(expr, Expr::Lod(_)) {
            return BTreeSet::new();
        }
        if let Some(id) = calc
            .references
            .iter()
            .find(|r| r.span == expr.span())
            .and_then(|r| r.target.as_ref())
        {
            return self.field_relations(id);
        }
        expr.children()
            .into_iter()
            .flat_map(|child| self.direct_relations(calc, child))
            .collect()
    }

    fn field_relations(&self, id: &NodeId) -> BTreeSet<&str> {
        let mut todo = vec![id];
        let mut seen = BTreeSet::new();
        let mut reads = BTreeSet::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(field) = self.model.field(id) else {
                continue;
            };
            if field.datasource != self.datasource {
                continue;
            }
            if let Some(column) = self.binding.fields.get(&field.name) {
                reads.insert(column.relation.as_str());
            } else if let Some(relation) = self.binding.counted_relation(&field.name).flatten() {
                reads.insert(relation);
            } else {
                todo.extend(&field.depends_on);
            }
        }
        reads
    }
}

fn references_in<'a>(calc: &'a Calc, expr: &Expr) -> impl Iterator<Item = &'a NodeId> + use<'a> {
    let span = expr.span();
    calc.references
        .iter()
        .filter(move |r| r.span.start >= span.start && r.span.end <= span.end)
        .filter_map(|r| r.target.as_ref())
}

fn join_dimension_with_native() -> Refusal {
    Refusal::member(
        "joinDimensionWithNative",
        "a dimension or sort reads a join calculation beside a native measure",
    )
}

fn join_path(tree: &Tree, expr: &TypedExpr, column: &str) -> Result<Option<Path>, Refusal> {
    let marks = table_marks(expr);
    if !marks.contains(&None) {
        return Ok(None);
    }
    let mut paths = BTreeMap::new();
    for path in marks.iter().flatten().filter_map(|&i| Path::to(tree, i)) {
        if paths.insert(path.bridge, path).is_some() {
            return Err(Refusal::member(
                "joinThreeTables",
                format!("the calculation `{column}` reads a third many side"),
            ));
        }
    }
    let Some(&path) = paths.values().next().filter(|_| marks.len() == 2) else {
        return Ok(None);
    };
    // In the reverse orientation, a key FIXED on the proposed root is the only
    // root read, while the other table supplies the rows. Leave that orientation alone.
    Ok((!reverse_inputs(expr, path)).then_some(path))
}

fn reverse_inputs(expr: &TypedExpr, path: Path) -> bool {
    let raw = outside_windows(expr);
    !raw.contains(&None) && raw.contains(&Some(path.other))
}

fn outside_windows(expr: &TypedExpr) -> BTreeSet<Option<usize>> {
    let mut expr = expr.clone();
    let Ok(()) = visit_mut::<std::convert::Infallible>(&mut expr, &mut |e| {
        if matches!(e.node, ExprNode::Window { .. }) {
            e.node = ExprNode::Literal {
                value: Literal::Null,
            };
        }
        Ok(())
    });
    table_marks(&expr)
}

fn join_row_value(column: &str) -> Refusal {
    Refusal::member(
        "joinRowValue",
        format!("the join calculation `{column}` reads an other-side value not FIXED on its key"),
    )
}

fn join_inside_lod(column: &str) -> Refusal {
    Refusal::member(
        "joinInsideLod",
        format!("the level-of-detail expression `{column}` reads a join calculation"),
    )
}

fn count_name(lookup: &str) -> String {
    format!("{lookup}_count")
}

pub(super) fn guarded(when: TypedExpr, then: TypedExpr) -> TypedExpr {
    typed(
        then.value_type,
        true,
        ExprNode::If {
            branches: vec![Branch { when, then }],
            otherwise: None,
        },
    )
}

fn zero() -> TypedExpr {
    typed(
        ScalarType::Integer,
        false,
        ExprNode::Literal {
            value: Literal::Integer { value: 0 },
        },
    )
}

fn binary(
    op: BinaryOperator,
    left: TypedExpr,
    right: TypedExpr,
    value_type: ScalarType,
) -> TypedExpr {
    typed(
        value_type,
        left.nullable || right.nullable,
        ExprNode::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        },
    )
}
