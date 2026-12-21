//! Fusion: one query for several worksheets of a dashboard (lever 1 of `docs/performance.md`,
//! rules in `docs/spikes/fusion.md`).
//!
//! Worksheets of one dashboard that read the same table under the same filters and inputs are
//! answered by one query. The query is a union of grains: one grouped result per distinct
//! grouping of the members, each with the measures of the members at that grain, and a member
//! reads the rows of its grain. Members at the same grouping share a grain only when the
//! measures one of them lacks are blank on a group with no rows (F2), so that no measure adds a
//! group to a member that its own query does not have; otherwise each has its own grain. When
//! every member shares one grain, the query has no grains and every member reads every row.
//!
//! The rules, each named where it is applied:
//! - F1: a member is a planned query of plain groups, measures and parameters (no table
//!   calculations, grains, measure or top filters, densification or computed dimensions).
//! - F2: members at one grouping share a grain only through measures blank on no rows.
//! - F3: filters are the same when they keep the same rows in every state of the dashboard.
//! - F4: worksheets that F1 excludes share one query when their query text and inputs are equal.
//! - F5: a member whose measures need the guard on groups with rows is not fused with one whose
//!   measures the guard would change.
//! - F6: merged members have equal runtime guard sets: an error stops their whole statement.
//!
//! Every member keeps its own query: G1 gates it, and a developer can take a worksheet out of
//! its group ([`unfuse`]) without changing what the others receive.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnRef, DataPlan, ExistenceRule, ExprNode, FilterOrigin, FilterPredicate, FusedColumn,
    FusedMember, FusedQuery, GrainSet, GuardKind, LodRealization, LodValue, Measure, QueryFilter,
    QueryPlan, ResultColumn, ResultSource, ScalarType, TypedExpr, WorksheetPlan,
};
use rfm_ir::semantic::{AggregateFunction, SemanticModel};

use super::design::{Design, unique};
use super::options::{Deviation, PlanOptions};
use super::result::name_collision;
use super::table_calcs::map_expr;
use crate::expr::typed;

/// The fused queries of a plan's dashboards, by dashboard id; within a dashboard, the merged
/// queries (rules F1 to F3, F5 and F6) before the shared copies (F4), each by first member. Named
/// `fused-1`, `fused-2`, … in that order.
pub(super) fn fuse(
    model: &SemanticModel,
    worksheets: &[WorksheetPlan],
    designs: &BTreeMap<(String, String), Design>,
    options: &PlanOptions,
) -> Vec<FusedQuery> {
    let mut dashboards: BTreeMap<&NodeId, Vec<usize>> = BTreeMap::new();
    for (i, plan) in worksheets.iter().enumerate() {
        let Some(ws) = model.worksheets.iter().find(|w| w.id == plan.worksheet) else {
            continue;
        };
        for d in &ws.visibility.dashboards {
            dashboards.entry(d).or_default().push(i);
        }
    }
    let mut out = Vec::new();
    for (dashboard, members) in dashboards {
        let mut groups: Vec<Vec<(usize, Key)>> = Vec::new();
        let mut copies: Vec<Vec<(usize, Copy)>> = Vec::new();
        for i in members {
            let Some(key) = Key::of(model, &worksheets[i]) else {
                if let Some(copy) = Copy::of(model, &worksheets[i], options) {
                    match copies.iter_mut().find(|g| g[0].1.same(&copy)) {
                        Some(g) => g.push((i, copy)),
                        None => copies.push(vec![(i, copy)]),
                    }
                }
                continue;
            };
            // The first group the member fuses with whose query can still be written with it:
            // one member that cannot be written with the others leaves them fused.
            let design = |i: usize| {
                let q = worksheets[i].query.as_ref()?;
                designs.values().find(|d| {
                    worksheets[i].datasource.as_deref() == Some(d.datasource.as_str())
                        && d.table == q.table
                })
            };
            match groups.iter_mut().find(|g| {
                g[0].1.fuses_with(&key, options)
                    && g.iter().all(|(_, k)| k.guard.with(key.guard))
                    && design(g[0].0).is_some_and(|d| {
                        let plans: Vec<(&WorksheetPlan, &Key)> = g
                            .iter()
                            .map(|(j, k)| (&worksheets[*j], k))
                            .chain(std::iter::once((&worksheets[i], &key)))
                            .collect();
                        merge(dashboard, &plans, d, options).is_some()
                    })
            }) {
                Some(g) => g.push((i, key)),
                None => groups.push(vec![(i, key)]),
            }
        }
        for group in groups {
            if group.len() < 2 {
                continue;
            }
            let plans: Vec<(&WorksheetPlan, &Key)> =
                group.iter().map(|(i, k)| (&worksheets[*i], k)).collect();
            let Some(first) = plans[0].0.query.as_ref() else {
                continue;
            };
            let design = designs.values().find(|d| {
                plans[0].0.datasource.as_deref() == Some(d.datasource.as_str())
                    && d.table == first.table
            });
            let Some(design) = design else {
                continue;
            };
            if let Some(fused) = merge(dashboard, &plans, design, options) {
                out.push(fused);
            }
        }
        for group in copies {
            let plans: Vec<&WorksheetPlan> = group.iter().map(|(i, _)| &worksheets[*i]).collect();
            if let Some(fused) = share(dashboard, &plans) {
                out.push(fused);
            }
        }
    }
    for (k, fused) in out.iter_mut().enumerate() {
        fused.name = format!("fused-{}", k + 1);
    }
    out
}

/// The one fused query of exactly `plans` (worksheets of `dashboard`, in plan order), by the
/// rules of [`fuse`]: merged when every one has a key that fuses with the first's (F1 to F3, F6)
/// and the empty-group guards agree (F5), shared when every one is a copy of the first (F4).
/// Returns `None` when they cannot all share one query. The query is that of [`fuse`] for the
/// same worksheets.
pub(super) fn group(
    model: &SemanticModel,
    dashboard: &NodeId,
    plans: &[&WorksheetPlan],
    designs: &BTreeMap<(String, String), Design>,
    options: &PlanOptions,
) -> Option<FusedQuery> {
    if plans.len() < 2 {
        return None;
    }
    let keys: Option<Vec<Key>> = plans.iter().map(|p| Key::of(model, p)).collect();
    if let Some(keys) = keys {
        let first = &keys[0];
        let fuses = keys.iter().enumerate().all(|(i, k)| {
            first.fuses_with(k, options) && keys[..i].iter().all(|o| o.guard.with(k.guard))
        });
        if !fuses {
            return None;
        }
        let query = plans[0].query.as_ref()?;
        let design = designs.values().find(|d| {
            plans[0].datasource.as_deref() == Some(d.datasource.as_str()) && d.table == query.table
        })?;
        let pairs: Vec<(&WorksheetPlan, &Key)> = plans.iter().copied().zip(&keys).collect();
        return merge(dashboard, &pairs, design, options);
    }
    if plans.iter().any(|p| Key::of(model, p).is_some()) {
        return None;
    }
    let copies: Option<Vec<Copy>> = plans.iter().map(|p| Copy::of(model, p, options)).collect();
    let copies = copies?;
    if !copies.iter().all(|c| copies[0].same(c)) {
        return None;
    }
    share(dashboard, plans)
}

/// Takes `worksheet` out of every fused query of `plan`, and drops the queries left with fewer
/// than two members. The query of a group it leaves is unchanged: the other members' rows and
/// columns are where they were. In a group's module, a fused variant left with fewer than two
/// members becomes unfused: its remaining member issues its own query there. The requests are
/// planned again over the same dashboards (`crate::requests::plan_requests`), each one the
/// combiner refuses in the saved state of `model` split (`crate::requests::split_refused`).
pub fn unfuse(model: &SemanticModel, plan: &mut DataPlan, worksheet: &NodeId) {
    let dashboards = crate::requests::request_dashboards(plan);
    for fused in &mut plan.fused {
        fused.members.retain(|m| &m.worksheet != worksheet);
        if let Some(module) = &mut fused.module {
            super::fused_modules::unfuse(module, worksheet);
        }
    }
    plan.fused.retain(|f| f.members.len() >= 2);
    let requests = crate::requests::plan_requests(plan, &dashboards);
    plan.requests = crate::requests::split_refused(model, plan, requests);
}

/// What members of one fused query must share: the rows they group (table, filters, sets,
/// existence rule) and the inputs that change them (parameters, and the
/// filters a viewer or an action changes), and the runtime guards that can refuse the statement.
#[derive(Debug, PartialEq, Eq)]
struct Key {
    datasource: Option<String>,
    table: String,
    existence: (ExistenceRule, String),
    sets: Vec<NodeId>,
    parameters: Vec<NodeId>,
    filters: Vec<Filter>,
    guard: Guard,
    guards: BTreeSet<(GuardKind, String)>,
}

/// What a worksheet's measures need of the guard that keeps only groups with rows, which the
/// emitter applies to every grain of a query when one of its measures reads no row (rule M1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guard {
    /// A measure reads no row: the worksheet's own query is guarded.
    Needs,
    /// Every measure is blank on a group with no rows (F2): the guard removes no row of its own.
    Neutral,
    /// A measure is not blank on a group with no rows and the own query is not guarded: the
    /// guard could remove a row it has.
    Exposed,
}

impl Guard {
    fn of(q: &QueryPlan) -> Self {
        if q.measures
            .iter()
            .any(|m| crate::expr::reads_no_row(&m.expr))
        {
            Self::Needs
        } else if q.measures.iter().all(|m| row_bound(&m.expr)) {
            Self::Neutral
        } else {
            Self::Exposed
        }
    }

    /// Whether two worksheets can share a query: the guard one needs never removes a row the
    /// other has (rule F5).
    fn with(self, other: Self) -> bool {
        !matches!(
            (self, other),
            (Self::Needs, Self::Exposed) | (Self::Exposed, Self::Needs)
        )
    }
}

/// A query filter and the worksheet filter group of its semantic filter.
#[derive(Debug, PartialEq, Eq)]
struct Filter {
    query: QueryFilter,
    group: Option<String>,
}

impl Key {
    /// The key of a worksheet that can be fused: planned, one grain, no measure filters, top-N
    /// filters, table calculations, full ranges, computed dimensions or filters, or Measure Names, and
    /// Tableau's existence rule. None otherwise.
    fn of(model: &SemanticModel, plan: &WorksheetPlan) -> Option<Self> {
        let q = plan.query.as_ref()?;
        let simple = q.grains.is_empty()
            && q.table_calcs.is_empty()
            && q.table_calc_filters.is_empty()
            && q.measure_filters.is_empty()
            && q.full_ranges.is_empty()
            && q.padded_along.is_empty()
            && q.dense_along.is_empty()
            && q.computed_dimensions.is_empty()
            && q.computed_filters.is_empty()
            && q.row_existence.rule == ExistenceRule::Rows
            && !q
                .filters
                .iter()
                .any(|f| matches!(f.predicate, FilterPredicate::Top { .. }))
            && q.result.iter().all(|c| {
                matches!(
                    c.source,
                    ResultSource::GroupBy { .. }
                        | ResultSource::Measure { .. }
                        | ResultSource::Parameter { .. }
                )
            });
        if !simple {
            return None;
        }
        Some(Self {
            datasource: plan.datasource.clone(),
            table: q.table.clone(),
            existence: (q.row_existence.rule, q.row_existence.column.clone()),
            sets: q.sets.iter().map(|s| s.set.clone()).collect(),
            parameters: plan
                .parameters
                .iter()
                .map(|p| p.parameter.clone())
                .collect(),
            filters: filters_of(model, q),
            guard: Guard::of(q),
            guards: crate::dax::runtime_guards(q)
                .into_iter()
                .map(|guard| (guard.kind, guard.subject))
                .collect(),
        })
    }

    /// Whether a worksheet with key `other` can share a query with one with this key.
    fn fuses_with(&self, other: &Self, options: &PlanOptions) -> bool {
        let filters = options.deviation == Some(Deviation::FusionIgnoresFilters)
            || filter_map(&other.filters, &self.filters).is_some();
        self.datasource == other.datasource
            && self.table == other.table
            && self.existence == other.existence
            && self.sets == other.sets
            && self.parameters == other.parameters
            && self.guards == other.guards
            && filters
    }
}

/// The query filters of `q` with the filter groups of their semantic filters.
fn filters_of(model: &SemanticModel, q: &QueryPlan) -> Vec<Filter> {
    q.filters
        .iter()
        .map(|f| Filter {
            query: f.clone(),
            group: group_of(model, &f.filter),
        })
        .collect()
}

/// The worksheet filter group of a semantic filter.
fn group_of(model: &SemanticModel, filter: &NodeId) -> Option<String> {
    model
        .filters
        .iter()
        .find(|s| &s.id == filter)
        .and_then(|s| s.group.clone())
}

/// A worksheet that cannot be merged with others (rule F1) but can share a query with one whose
/// query text is the same (rule F4): its text and its inputs.
struct Copy {
    text: String,
    parameters: Vec<NodeId>,
    filters: Vec<Filter>,
    /// The measure and table-calculation filters, in the query's order, as inputs.
    later: Vec<Input>,
}

/// Where a measure or table-calculation filter's state comes from; the same text already
/// gives two copies the same predicate.
#[derive(Debug, PartialEq, Eq)]
struct Input {
    filter: NodeId,
    interactive: bool,
    origin: FilterOrigin,
    group: Option<String>,
}

impl Input {
    fn new(
        model: &SemanticModel,
        filter: &NodeId,
        interactive: bool,
        origin: &FilterOrigin,
    ) -> Self {
        Self {
            filter: filter.clone(),
            interactive,
            origin: origin.clone(),
            group: group_of(model, filter),
        }
    }

    /// The same state in every state of the dashboard, as in rule F3.
    fn same(&self, other: &Self) -> bool {
        let control = self.interactive || matches!(self.origin, FilterOrigin::Control);
        self.interactive == other.interactive
            && self.origin == other.origin
            && (!control
                || self.filter == other.filter
                || (self.group.is_some() && self.group == other.group))
    }
}

impl Copy {
    fn of(model: &SemanticModel, plan: &WorksheetPlan, options: &PlanOptions) -> Option<Self> {
        let q = plan.query.as_ref()?;
        if q.measure_names
            .as_ref()
            .and_then(|f| f.wiring.input())
            .is_some()
        {
            return None;
        }
        let measures = q
            .measure_filters
            .iter()
            .map(|f| Input::new(model, &f.filter, f.interactive, &f.origin));
        let calcs = q
            .table_calc_filters
            .iter()
            .map(|f| Input::new(model, &f.filter, f.interactive, &f.origin));
        Some(Self {
            text: crate::dax::query_with(q, options.deviation).ok()?,
            parameters: plan
                .parameters
                .iter()
                .map(|p| p.parameter.clone())
                .collect(),
            filters: filters_of(model, q),
            later: measures.chain(calcs).collect(),
        })
    }

    /// The same text reads the same rows; the same inputs change them alike.
    fn same(&self, other: &Self) -> bool {
        self.text == other.text
            && self.parameters == other.parameters
            && filter_map(&other.filters, &self.filters).is_some()
            && self.later.len() == other.later.len()
            && self.later.iter().zip(&other.later).all(|(a, b)| a.same(b))
    }
}

/// One query for worksheets whose queries are the same text (rule F4): the first's query, and
/// each member's result columns by position, which the same text names alike.
fn share(dashboard: &NodeId, plans: &[&WorksheetPlan]) -> Option<FusedQuery> {
    if plans.len() < 2 {
        return None;
    }
    let query = plans[0].query.clone()?;
    let mut members = Vec::new();
    for plan in plans {
        let q = plan.query.as_ref()?;
        if q.result.len() != query.result.len() {
            return None;
        }
        members.push(FusedMember {
            worksheet: plan.worksheet.clone(),
            grain: None,
            columns: q
                .result
                .iter()
                .zip(&query.result)
                .map(|(m, f)| FusedColumn {
                    member: m.name.clone(),
                    fused: f.name.clone(),
                })
                .collect(),
        });
    }
    Some(FusedQuery {
        name: String::new(),
        dashboard: dashboard.clone(),
        query,
        members,
        module: None,
    })
}

/// Whether two filters keep the same rows in every state of the dashboard (rule F3): the same
/// stage, column, predicate and origin, and, for a filter a viewer changes through a control,
/// the same control: the same filter, or worksheet filters of one filter group. A filter saved
/// in the workbook is the same whatever its id; one set by actions, by a tooltip or by a
/// scenario step is set by them for every worksheet they target alike (an action input of each
/// target, which one selection sets alike: [`crate::template::selection_partners`]), so not
/// the same as one planned at its state.
fn same_filter(a: &Filter, b: &Filter) -> bool {
    let (qa, qb) = (&a.query, &b.query);
    let alike = qa.stage == qb.stage
        && qa.column == qb.column
        && qa.predicate == qb.predicate
        && qa.interactive == qb.interactive
        && qa.origin == qb.origin
        && qa.input.is_some() == qb.input.is_some();
    let control = qa.interactive || matches!(qa.origin, FilterOrigin::Control);
    alike && (!control || qa.filter == qb.filter || (a.group.is_some() && a.group == b.group))
}

/// The id in `to` of each filter of `from`, when the two lists hold the same filters. An action
/// input that keeps every row in this state is left out of both: its group is not written, and
/// the states in which a selection reaches the members differently are the fused module's
/// (`fused_modules`, unfused there).
fn filter_map(from: &[Filter], to: &[Filter]) -> Option<BTreeMap<NodeId, NodeId>> {
    let live = |f: &&Filter| {
        !(f.query.input.is_some()
            && matches!(f.query.origin, FilterOrigin::Action { .. })
            && crate::dax::keeps_all(&f.query.predicate))
    };
    let from: Vec<&Filter> = from.iter().filter(live).collect();
    let to: Vec<&Filter> = to.iter().filter(live).collect();
    if from.len() != to.len() {
        return None;
    }
    let mut used = vec![false; to.len()];
    let mut out = BTreeMap::new();
    for f in from {
        let k = (0..to.len()).find(|&k| !used[k] && same_filter(f, to[k]))?;
        used[k] = true;
        out.insert(f.query.filter.clone(), to[k].query.filter.clone());
    }
    Some(out)
}

/// Rule F2: a measure that is blank on a group with no rows, so it never adds a group to a
/// grouped result: a sum, average, minimum, maximum, median or variance of a row-level value
/// read from the group's rows, not a count (zero on no rows), not a boolean (its extremes are
/// not written as plain aggregates) and with no level-of-detail value (computed in another
/// context).
fn row_bound(expr: &TypedExpr) -> bool {
    let ExprNode::Aggregate { function, arg, .. } = &expr.node else {
        return false;
    };
    let plain = matches!(
        function,
        AggregateFunction::Sum
            | AggregateFunction::Avg
            | AggregateFunction::Min
            | AggregateFunction::Max
            | AggregateFunction::Median
            | AggregateFunction::Stdev
            | AggregateFunction::StdevP
            | AggregateFunction::Var
            | AggregateFunction::VarP
    );
    plain
        && expr.value_type != ScalarType::Boolean
        && !crate::expr::reads_no_row(expr)
        && !reads_lod(arg)
}

fn reads_lod(expr: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        if matches!(e.node, ExprNode::Lod { .. }) {
            found = true;
        }
    });
    found
}

/// `expr` with its level-of-detail references renamed by `names`.
fn rename_lods(expr: TypedExpr, names: &BTreeMap<String, String>) -> TypedExpr {
    map_expr(expr, &mut |n| match &n.node {
        ExprNode::Lod { name } => match names.get(name) {
            Some(to) => typed(n.value_type, n.nullable, ExprNode::Lod { name: to.clone() }),
            None => n,
        },
        _ => n,
    })
}

/// The level-of-detail values and measures of a fused query, with names unique in it and
/// distinct from the model's columns.
struct Defined<'d> {
    design: &'d Design,
    lods: Vec<LodValue>,
    measures: Vec<Measure>,
}

impl Defined<'_> {
    fn taken(&self, name: &str) -> bool {
        self.design.name_taken(name)
            || self.lods.iter().any(|l| l.name.eq_ignore_ascii_case(name))
            || self
                .measures
                .iter()
                .any(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// Adds a member's level-of-detail values and measures; returns the fused name of each of
    /// its measures. A value or measure equal to one already defined is shared.
    fn add(
        &mut self,
        q: &QueryPlan,
        filters: &BTreeMap<NodeId, NodeId>,
    ) -> BTreeMap<String, String> {
        let mut lod_names: BTreeMap<String, String> = BTreeMap::new();
        let mut pending = Vec::new();
        for lod in &q.lods {
            let mut lod = lod.clone();
            if let LodRealization::Query {
                reapply,
                remove_where_filtered,
                ..
            } = &mut lod.realization
            {
                for id in reapply.iter_mut().chain(remove_where_filtered.iter_mut()) {
                    if let Some(to) = filters.get(id) {
                        id.clone_from(to);
                    }
                }
                reapply.sort();
            }
            let nested = match &lod.realization {
                LodRealization::Query { body, .. } => reads_lod(body),
                LodRealization::Column { .. } => false,
            };
            if !nested {
                // The same value whatever its name and the field instance it was written for.
                let anonymous = |l: &LodValue| LodValue {
                    name: String::new(),
                    calc: lod.calc.clone(),
                    ..l.clone()
                };
                let unnamed = anonymous(&lod);
                if let Some(same) = self.lods.iter().find(|l| anonymous(l) == unnamed) {
                    lod_names.insert(lod.name.clone(), same.name.clone());
                    continue;
                }
            }
            let name = unique(
                &lod.name,
                |n| {
                    self.taken(n)
                        || pending
                            .iter()
                            .any(|p: &LodValue| p.name.eq_ignore_ascii_case(n))
                },
                " ",
            );
            lod_names.insert(lod.name.clone(), name.clone());
            lod.name = name;
            pending.push(lod);
        }
        for mut lod in pending {
            if let LodRealization::Query { body, .. } = &mut lod.realization {
                *body = rename_lods(body.clone(), &lod_names);
            }
            self.lods.push(lod);
        }
        let mut names = BTreeMap::new();
        for m in &q.measures {
            let expr = rename_lods(m.expr.clone(), &lod_names);
            if let Some(same) = self.measures.iter().find(|f| f.expr == expr) {
                names.insert(m.name.clone(), same.name.clone());
                continue;
            }
            let name = unique(&m.name, |n| self.taken(n), " ");
            names.insert(m.name.clone(), name.clone());
            self.measures.push(Measure {
                name,
                instance: m.instance.clone(),
                expr,
            });
        }
        names
    }

    fn row_bound(&self, name: &str) -> bool {
        self.measures
            .iter()
            .find(|m| m.name == name)
            .is_some_and(|m| row_bound(&m.expr))
    }
}

/// One grain of a fused query being built: a grouping, and the members drawn at it.
struct Grain {
    columns: BTreeSet<ColumnRef>,
    group_by: Vec<ColumnRef>,
    members: Vec<BTreeSet<String>>,
    indices: Vec<usize>,
}

impl Grain {
    /// Whether a member with these measures can share the grain: every measure some member
    /// of it lacks is row-bound (F2), so no member gains a group its own query does not have.
    fn admits(&self, measures: &BTreeSet<String>, defined: &Defined<'_>) -> bool {
        let mut all: BTreeSet<&String> = measures.iter().collect();
        for m in &self.members {
            all.extend(m.iter());
        }
        all.into_iter().all(|name| {
            let everywhere =
                measures.contains(name) && self.members.iter().all(|m| m.contains(name));
            everywhere || defined.row_bound(name)
        })
    }

    fn measures(&self) -> BTreeSet<&String> {
        self.members.iter().flat_map(|m| m.iter()).collect()
    }
}

/// The fused query of `plans` (one key, at least two), or none when it cannot be written.
#[allow(
    clippy::too_many_lines,
    reason = "one pass: definitions, grains, result, check"
)]
fn merge(
    dashboard: &NodeId,
    plans: &[(&WorksheetPlan, &Key)],
    design: &Design,
    options: &PlanOptions,
) -> Option<FusedQuery> {
    let (first_plan, first_key) = plans[0];
    let first = first_plan.query.as_ref()?;
    let mut defined = Defined {
        design,
        lods: Vec::new(),
        measures: Vec::new(),
    };
    let mut renames = Vec::new();
    let mut grains: Vec<Grain> = Vec::new();
    for (i, (plan, key)) in plans.iter().enumerate() {
        let q = plan.query.as_ref()?;
        let filters = filter_map(&key.filters, &first_key.filters).unwrap_or_default();
        let names = defined.add(q, &filters);
        let measures: BTreeSet<String> = names.values().cloned().collect();
        let columns: BTreeSet<ColumnRef> = q.group_by.iter().cloned().collect();
        let at = grains
            .iter()
            .position(|g| g.columns == columns && g.admits(&measures, &defined));
        match at {
            Some(k) => {
                grains[k].members.push(measures);
                grains[k].indices.push(i);
            }
            None => grains.push(Grain {
                columns,
                group_by: q.group_by.clone(),
                members: vec![measures],
                indices: vec![i],
            }),
        }
        renames.push(names);
    }
    let multi = grains.len() > 1;
    let mut group_by = Vec::new();
    for (plan, _) in plans {
        for c in &plan.query.as_ref()?.group_by {
            if !group_by.contains(c) {
                group_by.push(c.clone());
            }
        }
    }
    if !multi {
        group_by.clone_from(&grains[0].group_by);
    }

    // Result columns: the grouping columns in order, then each member's measures and
    // parameters, each source once.
    let mut result: Vec<ResultColumn> = Vec::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut push = |result: &mut Vec<ResultColumn>, base: &str, c: &ResultColumn, source| {
        let name = unique(base, |n| taken.contains(&n.to_ascii_lowercase()), " ");
        taken.insert(name.to_ascii_lowercase());
        result.push(ResultColumn {
            name: name.clone(),
            instance: c.instance.clone(),
            oracle_field: c.oracle_field.clone(),
            value_type: c.value_type,
            source,
        });
        name
    };
    for column in &group_by {
        let found = plans.iter().find_map(|(p, _)| {
            p.query.as_ref().and_then(|q| {
                q.result.iter().find(
                    |c| matches!(&c.source, ResultSource::GroupBy { column: g } if g == column),
                )
            })
        });
        match found {
            Some(c) => {
                push(&mut result, &c.name, c, c.source.clone());
            }
            // A grain without the column pads it with a typed blank, which needs its type.
            None if multi => return None,
            None => {}
        }
    }
    let mut members = Vec::new();
    for (i, (plan, _)) in plans.iter().enumerate() {
        let q = plan.query.as_ref()?;
        let mut columns = Vec::new();
        for c in &q.result {
            let source = match &c.source {
                ResultSource::Measure { name } => ResultSource::Measure {
                    name: renames[i].get(name)?.clone(),
                },
                other => other.clone(),
            };
            let fused = match result.iter().find(|r| r.source == source) {
                Some(r) => r.name.clone(),
                None => {
                    let base = match &source {
                        ResultSource::Measure { name } => name.clone(),
                        _ => c.name.clone(),
                    };
                    push(&mut result, &base, c, source)
                }
            };
            columns.push(FusedColumn {
                member: c.name.clone(),
                fused,
            });
        }
        let grain = grains.iter().position(|g| g.indices.contains(&i));
        let grain = if multi && options.deviation != Some(Deviation::FusionGrainIgnored) {
            grain.map(|k| k + 1)
        } else {
            None
        };
        members.push(FusedMember {
            worksheet: plan.worksheet.clone(),
            grain,
            columns,
        });
    }
    let grain_sets = if multi {
        let name = unique("@grain", |n| taken.contains(&n.to_ascii_lowercase()), " ");
        result.push(ResultColumn {
            name,
            instance: dashboard.clone(),
            oracle_field: String::new(),
            value_type: ScalarType::Integer,
            source: ResultSource::Grain,
        });
        grains
            .iter()
            .map(|g| {
                let measures = g.measures();
                GrainSet {
                    group_by: group_by
                        .iter()
                        .filter(|c| g.columns.contains(*c))
                        .cloned()
                        .collect(),
                    measures: defined
                        .measures
                        .iter()
                        .filter(|m| measures.contains(&m.name))
                        .map(|m| m.name.clone())
                        .collect(),
                    panes: Vec::new(),
                    measure_names: None,
                    measure_values: false,
                    absent: Vec::new(),
                    computed_by: BTreeMap::new(),
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut lods = defined.lods;
    lods.sort_by(|a, b| a.name.cmp(&b.name));
    let mut text_ranks = Vec::new();
    for (plan, _) in plans {
        text_ranks.extend(plan.query.as_ref()?.text_ranks.iter().cloned());
    }
    text_ranks.sort();
    text_ranks.dedup();
    let mut undecided_extremes = Vec::new();
    for (plan, _) in plans {
        undecided_extremes.extend(plan.query.as_ref()?.undecided_extremes.iter().cloned());
    }
    undecided_extremes.sort();
    undecided_extremes.dedup();
    let mut order_values = Vec::new();
    for (plan, _) in plans {
        order_values.extend(plan.query.as_ref()?.order_values.iter().cloned());
    }
    order_values.sort();
    order_values.dedup();
    let query = QueryPlan {
        table: first.table.clone(),
        group_by,
        computed_dimensions: Vec::new(),
        computed_filters: Vec::new(),
        filters: first.filters.clone(),
        measure_filters: Vec::new(),
        measure_names: None,
        lods,
        measures: defined.measures,
        table_calcs: Vec::new(),
        table_calc_filters: Vec::new(),
        full_ranges: Vec::new(),
        padded_along: Vec::new(),
        dense_along: Vec::new(),
        row_existence: first.row_existence.clone(),
        grains: grain_sets,
        result,
        sets: first.sets.clone(),
        text_ranks,
        manual_ranks: Vec::new(),
        undecided_extremes,
        order_values,
    };
    // The query must be one the emitter writes and the model's names allow; else no fusion.
    if crate::dax::query_with(&query, options.deviation).is_err()
        || name_collision(&query, design).is_some()
    {
        return None;
    }
    Some(FusedQuery {
        name: String::new(),
        dashboard: dashboard.clone(),
        query,
        members,
        module: None,
    })
}
