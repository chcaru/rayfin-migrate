//! Bounds from staging's counts, and the rules that block a query form above the size it is
//! measured within budget at (`docs/spikes/scale.md`).
//!
//! Staging records, for the staged copy, its rows and each column's distinct values. A set of
//! grain columns has at most the product of their distinct values (a null counting as one)
//! combinations, and never more than the table's rows. Filters can only lower that. A derived
//! column that reads no staged column (a literal, a parameter's value) has one value. Without
//! counts for a column (an offline plan, any other derived column: staging counts the staged
//! copy, not what derive computes from it) there is no bound and nothing is blocked: the plan
//! is what it would be without these rules.
//!
//! - [`Sheet::check_computed_combinations`]: a computed dimension (rule P7) lists the distinct
//!   combinations of the columns it reads in the query; past the limit that table outgrows the
//!   capacity's per-query memory (`computedDimensionCombinations`).
//! - [`Sheet::check_grouping_members`]: a query groups by more members than the capacity answers
//!   within budget (a warning) or at all (refused), by [`GroupingLimits`](crate::GroupingLimits)
//!   (`groupingMembers`).
//! - `check_quadratic_windows` in `table_calcs.rs` uses the same bounds.

use rfm_ir::NodeId;
use rfm_ir::calc::LodKind;
use rfm_ir::plan::{
    ColumnDefinition, ColumnRef, ExprNode, FilterPredicate, LodRealization, QueryFilter, QueryPlan,
    TypedExpr,
};

use super::worksheet::Sheet;
use crate::blockers as b;

/// The most distinct combinations of the columns a computed dimension reads that its form is
/// measured within budget at. Measured on the scale fixture (Area by customer): 50,000
/// combinations at 10M rows, 0.26 s over the request floor; about 400,000 at 1M rows, 0.61 s
/// over; about 5M at 10M rows, refused by the 1 GB per-query memory limit of an F8 capacity.
pub(crate) const MAX_COMPUTED_COMBINATIONS: u64 = 1_000_000;

impl Sheet<'_> {
    /// The rows of the worksheet's model table's staged copy, when staging counted them.
    pub(super) fn table_rows(&self) -> Option<u64> {
        let relation = &self.design.relation;
        self.lowering
            .binding()
            .tables
            .iter()
            .find(|t| &t.relation == relation)
            .and_then(|t| t.row_count)
    }

    /// The distinct values of a model column, a null counting as one: those staging counted for
    /// a copy of a staged column, and one for a derived column that reads no staged column (a
    /// literal or a parameter's value, however computed), which holds the same value on every
    /// row. A column of a related table is a copy of its staged column under a marked name
    /// while the worksheet is planned against the root (`relationships.rs`), and counts as that
    /// column.
    pub(super) fn column_values(&self, c: &ColumnRef) -> Option<u64> {
        let design = &self.design;
        if c.table != design.table {
            return None;
        }
        let column = design.columns.iter().find(|m| m.name == c.column)?;
        let column = match &column.definition {
            ColumnDefinition::Copy { column } => column,
            ColumnDefinition::Derived { expr } if is_constant(expr) => return Some(1),
            _ => return None,
        };
        let bound = self
            .lowering
            .binding()
            .fields
            .values()
            .find(|f| f.relation == design.relation && &f.delta_name == column)?;
        Some(bound.distinct_count? + u64::from(bound.nullable))
    }

    /// The product of the distinct values of `columns`, not capped by the rows; `None` when one
    /// of them has no count. One for no columns.
    pub(super) fn values_product(&self, columns: &[&ColumnRef]) -> Option<u64> {
        columns.iter().try_fold(1_u64, |n, c| {
            Some(n.saturating_mul(self.column_values(c)?.max(1)))
        })
    }

    /// Blocks a computed dimension whose read columns can have more distinct combinations
    /// than [`MAX_COMPUTED_COMBINATIONS`].
    pub(super) fn check_computed_combinations(&mut self, query: &QueryPlan) {
        let mut reads: Vec<&ColumnRef> = Vec::new();
        for d in &query.computed_dimensions {
            for r in &d.reads {
                if !reads.contains(&r) {
                    reads.push(r);
                }
            }
        }
        if reads.is_empty() {
            return;
        }
        let Some(mut combinations) = self.values_product(&reads) else {
            return;
        };
        if let Some(rows) = self.table_rows() {
            combinations = combinations.min(rows);
        }
        if combinations <= MAX_COMPUTED_COMBINATIONS {
            return;
        }
        self.block(
            b::COMPUTED_DIMENSION_COMBINATIONS.raise(),
            None,
            format!(
                "a computed dimension lists the distinct combinations of the columns it reads \
                 in the query: up to {combinations} here, and the form is measured within the \
                 per-query memory limit up to {MAX_COMPUTED_COMBINATIONS}"
            ),
        );
    }

    /// Blocks a computed filter condition (rule P9) written over the distinct combinations of
    /// the columns it reads when they can be more than [`MAX_COMPUTED_COMBINATIONS`].
    pub(super) fn check_computed_filters(&mut self, query: &QueryPlan) {
        for c in &query.computed_filters {
            let reads: Vec<&ColumnRef> = c.reads.iter().collect();
            let Some(mut combinations) = self.values_product(&reads) else {
                continue;
            };
            if let Some(rows) = self.table_rows() {
                combinations = combinations.min(rows);
            }
            if combinations <= MAX_COMPUTED_COMBINATIONS {
                continue;
            }
            self.block(
                b::COMPUTED_DIMENSION_COMBINATIONS.raise(),
                None,
                format!(
                    "a computed filter condition is evaluated over the distinct combinations of \
                     the columns it reads: up to {combinations} here, and the form is measured \
                     within the per-query memory limit up to {MAX_COMPUTED_COMBINATIONS}"
                ),
            );
            return;
        }
    }

    /// Refuses a worksheet whose query groups by at least
    /// [`GroupingLimits::refuse`](crate::GroupingLimits::refuse) members, and warns when it can
    /// group by more than [`GroupingLimits::warn`](crate::GroupingLimits::warn)
    /// (`groupingMembers`); the limits are the capacity's ([`super::PlanOptions::grouping`]).
    ///
    /// A query groups by the view's grain, by the column of each top-N filter (which ranks
    /// every member of its column, under its context filters only) and by the grain of each
    /// level of detail it computes. Each grouping is bounded from staging's counts two ways:
    ///
    /// - at most the product of its columns' values (a filter keeping listed members or the
    ///   top N narrowing its column to those), never more than the table's rows; a computed
    ///   dimension counts as the columns it reads. It decides the warning: the query can be
    ///   that large in the state planned.
    /// - at least the values of its largest counted column, when no filter applies to the
    ///   grouping: then every member is a group. It decides the refusal, so that a worksheet is
    ///   refused only where its query is as large as one measured to fail; a bound from a
    ///   product of several columns is never evidence of that.
    ///
    /// A control's list of members (a domain query) groups by one column and is left out.
    pub(super) fn check_grouping_members(&mut self, query: &QueryPlan) {
        let limits = self.options.grouping;
        let ranked: Vec<&ColumnRef> = self.ranks.values().collect();
        let mut warned: Option<(u64, String, Option<NodeId>)> = None;
        for g in groupings(query, &ranked) {
            let (at_least, at_most) = self.grouping_bounds(query, &g);
            let columns = g
                .members
                .iter()
                .map(|m| m.column.column.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if let Some(n) = at_least
                && n >= limits.refuse
            {
                self.block(
                    b::GROUPING_MEMBERS.raise(),
                    g.node,
                    format!(
                        "{} groups by every member of {columns}: at least {n} groups here, and \
                         a grouping by {} or more is measured to fail for the capacity's \
                         per-query memory",
                        g.what, limits.refuse
                    ),
                );
                return;
            }
            let (n, bound) = match (at_most, at_least) {
                (Some(n), _) => (n, "up to"),
                (None, Some(n)) => (n, "at least"),
                (None, None) => continue,
            };
            if n > limits.warn && warned.as_ref().is_none_or(|(w, ..)| n > *w) {
                warned = Some((
                    n,
                    format!(
                        "{} groups by {columns}: {bound} {n} groups here, more than the {} the \
                         capacity is measured to answer within budget at; the query answers, \
                         slower",
                        g.what, limits.warn
                    ),
                    g.node.cloned(),
                ));
            }
        }
        if let Some((_, message, node)) = warned {
            self.warnings
                .push(b::GROUPING_MEMBERS.raise().warn(node.as_ref(), message));
        }
    }

    /// The least and the most groups of `g` from staging's counts; `None` where nothing is
    /// known.
    fn grouping_bounds(&self, query: &QueryPlan, g: &Grouping<'_>) -> (Option<u64>, Option<u64>) {
        let applying: Vec<&QueryFilter> = query
            .filters
            .iter()
            .filter(|f| g.applies(f) && !matches!(f.predicate, FilterPredicate::All))
            .collect();
        let narrowed = |c: &ColumnRef| -> Option<u64> {
            applying
                .iter()
                .filter(|f| &f.column == c)
                .filter_map(|f| match &f.predicate {
                    // A range keeps members not counted here, and an excluded list bounds nothing.
                    FilterPredicate::In { values, ranges } if ranges.is_empty() => {
                        Some(values.len() as u64)
                    }
                    FilterPredicate::Top { count, .. } => Some(*count),
                    FilterPredicate::Tuples {
                        rows,
                        exclude: false,
                        ..
                    } => Some(rows.len() as u64),
                    FilterPredicate::Empty => Some(0),
                    _ => None,
                })
                .min()
        };
        let at_most = g.members.iter().try_fold(1_u64, |n, m| {
            let values = match (self.column_values(m.column), narrowed(m.column)) {
                (Some(v), Some(k)) => v.min(k),
                (v, k) => v.or(k)?,
            };
            Some(n.saturating_mul(values.max(1)))
        });
        let rows = self.table_rows();
        let at_most = match (at_most, rows) {
            (Some(n), Some(r)) => Some(n.min(r)),
            (n, _) => n,
        };
        let at_least = if applying.is_empty() {
            g.members
                .iter()
                .filter(|m| m.exact)
                .filter_map(|m| self.column_values(m.column))
                .max()
                .map(|n| rows.map_or(n, |r| n.min(r)))
        } else {
            None
        };
        (at_least, at_most)
    }
}

/// Whether a derived column's definition reads no staged column: every row holds its one value.
/// A FIXED window over a constant has one partition, so one value too.
fn is_constant(expr: &TypedExpr) -> bool {
    let mut reads = false;
    crate::functions::visit(expr, &mut |e| {
        reads |= matches!(
            e.node,
            ExprNode::Source { .. }
                | ExprNode::Column { .. }
                | ExprNode::Aggregate { .. }
                | ExprNode::Lod { .. }
                | ExprNode::Cell { .. }
        );
    });
    !reads
}

/// A grouping a query computes, as model columns.
struct Grouping<'q> {
    /// What groups, for the message.
    what: &'static str,
    /// The node it is about: the top-N filter or the level-of-detail calculation.
    node: Option<&'q NodeId>,
    members: Vec<Member<'q>>,
    /// The filters that apply to it: `None` for every query filter, or the context filters of
    /// a top-N filter's ranking.
    within: Option<&'q [NodeId]>,
}

impl Grouping<'_> {
    fn applies(&self, f: &QueryFilter) -> bool {
        self.within.is_none_or(|w| w.contains(&f.filter))
    }
}

/// A column a grouping is bounded by.
struct Member<'q> {
    column: &'q ColumnRef,
    /// Whether its members are the grouping's members: false for a column a computed
    /// dimension reads, whose values bound the dimension's from above only.
    exact: bool,
}

/// The groupings of `query`: its grain, each top-N filter's column, and each level of detail
/// computed in the query that groups by more than the grain. Rank columns are left out: each
/// has as many values as the text it ranks, which is in the grain.
fn groupings<'q>(query: &'q QueryPlan, ranked: &[&ColumnRef]) -> Vec<Grouping<'q>> {
    let members = |columns: &mut dyn Iterator<Item = &'q ColumnRef>| {
        let mut out: Vec<Member<'q>> = Vec::new();
        for c in columns {
            if ranked.contains(&c) {
                continue;
            }
            let computed = query.computed_dimensions.iter().find(|d| &d.column == c);
            let reads: Vec<Member<'q>> = match computed {
                Some(d) => d
                    .reads
                    .iter()
                    .map(|r| Member {
                        column: r,
                        exact: false,
                    })
                    .collect(),
                None => vec![Member {
                    column: c,
                    exact: true,
                }],
            };
            for m in reads {
                match out.iter_mut().find(|o| o.column == m.column) {
                    Some(o) => o.exact |= m.exact,
                    None => out.push(m),
                }
            }
        }
        out
    };
    let mut all = vec![Grouping {
        what: "the view",
        node: None,
        members: members(&mut query.group_by.iter()),
        within: None,
    }];
    for f in &query.filters {
        if let FilterPredicate::Top { within, .. } = &f.predicate {
            all.push(Grouping {
                what: "a top-N filter's ranking",
                node: Some(&f.filter),
                members: members(&mut std::iter::once(&f.column)),
                within: Some(within),
            });
        }
    }
    for lod in &query.lods {
        if !matches!(lod.realization, LodRealization::Query { .. }) {
            continue;
        }
        let mut columns: Box<dyn Iterator<Item = &'q ColumnRef>> = match lod.kind {
            LodKind::Fixed => Box::new(lod.dimensions.iter()),
            LodKind::Include => Box::new(
                query
                    .group_by
                    .iter()
                    .chain(&lod.iterate)
                    .chain(&lod.dimensions),
            ),
            LodKind::Exclude | LodKind::Table => continue,
        };
        all.push(Grouping {
            what: "a level of detail computed in the query",
            node: Some(&lod.calc),
            members: members(&mut columns),
            within: None,
        });
    }
    all
}
