//! Multiset matching with tolerance: sorting, grouping, greedy passes and the exact fallback.
//!
//! See the parent module for the algorithm, its correctness argument and its cost.

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::ops::Range;

use rfm_ir::gates::Tolerance;

use super::normalize::Norm;

/// One side's normalized rows: key cells and measure cells, row-major.
#[derive(Debug, Clone, Default)]
pub(super) struct Table {
    pub rows: usize,
    pub key_width: usize,
    pub measure_width: usize,
    pub keys: Vec<Norm>,
    pub measures: Vec<Norm>,
}

impl Table {
    pub(super) fn key(&self, row: usize) -> &[Norm] {
        &self.keys[row * self.key_width..(row + 1) * self.key_width]
    }

    pub(super) fn measures(&self, row: usize) -> &[Norm] {
        &self.measures[row * self.measure_width..(row + 1) * self.measure_width]
    }

    fn value(&self, row: usize, column: usize) -> f64 {
        self.measures(row)[column].real().unwrap_or(f64::NAN)
    }
}

/// What both sides share: the measure columns' tolerances and their matching priority.
#[derive(Debug, Clone, Default)]
pub(super) struct Shape {
    /// One per measure column.
    pub tolerances: Vec<Tolerance>,
    /// Measure columns, most discriminating first.
    pub priority: Vec<usize>,
}

/// A remaining number of candidate comparisons.
#[derive(Debug, Clone, Copy)]
pub(super) struct Budget(pub u64);

impl Budget {
    fn charge(&mut self) -> bool {
        if self.0 == 0 {
            false
        } else {
            self.0 -= 1;
            true
        }
    }
}

/// A key combination that did not match completely. Ranges and leftovers are positions in the
/// sides' sorted orders.
#[derive(Debug, Clone, Default)]
pub(super) struct DirtyGroup {
    pub oracle: Range<usize>,
    pub candidate: Range<usize>,
    /// Oracle rows without a partner, outside unresolved subgroups, in sorted order.
    pub leftover_oracle: Vec<usize>,
    /// Candidate rows without a partner, outside unresolved subgroups, in sorted order.
    pub leftover_candidate: Vec<usize>,
    /// Subgroups whose matching ran out of budget.
    pub unresolved: Vec<(Range<usize>, Range<usize>)>,
}

/// The result of matching two tables.
#[derive(Debug, Clone, Default)]
pub(super) struct Matching {
    pub oracle_order: Vec<usize>,
    pub candidate_order: Vec<usize>,
    pub matched: u64,
    pub dirty: Vec<DirtyGroup>,
}

impl Matching {
    pub(super) fn is_perfect(&self, oracle_rows: usize, candidate_rows: usize) -> bool {
        self.dirty.is_empty() && oracle_rows == candidate_rows && self.matched == count(oracle_rows)
    }
}

pub(super) const fn count(n: usize) -> u64 {
    n as u64
}

/// Matches the rows of two tables with the same columns.
pub(super) fn run(
    oracle: &Table,
    candidate: &Table,
    shape: &Shape,
    scan_limit: usize,
    budget: &mut Budget,
) -> Matching {
    let oracle_order = sort(oracle, shape);
    let candidate_order = sort(candidate, shape);
    let mut matching = Matching::default();
    let (mut i, mut j) = (0, 0);
    while i < oracle_order.len() || j < candidate_order.len() {
        let ordering = if i == oracle_order.len() {
            Ordering::Greater
        } else if j == candidate_order.len() {
            Ordering::Less
        } else {
            oracle
                .key(oracle_order[i])
                .cmp(candidate.key(candidate_order[j]))
        };
        match ordering {
            Ordering::Less => {
                let end = key_run_end(oracle, &oracle_order, i);
                matching.dirty.push(DirtyGroup {
                    oracle: i..end,
                    candidate: j..j,
                    leftover_oracle: (i..end).collect(),
                    ..DirtyGroup::default()
                });
                i = end;
            }
            Ordering::Greater => {
                let end = key_run_end(candidate, &candidate_order, j);
                matching.dirty.push(DirtyGroup {
                    oracle: i..i,
                    candidate: j..end,
                    leftover_candidate: (j..end).collect(),
                    ..DirtyGroup::default()
                });
                j = end;
            }
            Ordering::Equal => {
                let oracle_end = key_run_end(oracle, &oracle_order, i);
                let candidate_end = key_run_end(candidate, &candidate_order, j);
                let sides = Sides {
                    oracle,
                    candidate,
                    oracle_order: &oracle_order,
                    candidate_order: &candidate_order,
                    shape,
                };
                let (matched, group) =
                    sides.match_group(i..oracle_end, j..candidate_end, scan_limit, budget);
                matching.matched += matched;
                if let Some(group) = group {
                    matching.dirty.push(group);
                }
                i = oracle_end;
                j = candidate_end;
            }
        }
    }
    matching.oracle_order = oracle_order;
    matching.candidate_order = candidate_order;
    matching
}

/// Sorts a table's rows by key, measure tags and measure values (most discriminating first),
/// then by row index, so the order is total and deterministic.
fn sort(table: &Table, shape: &Shape) -> Vec<usize> {
    let mut order: Vec<usize> = (0..table.rows).collect();
    order.sort_unstable_by(|&a, &b| {
        table
            .key(a)
            .cmp(table.key(b))
            .then_with(|| cmp_tags(table, a, table, b, &shape.priority))
            .then_with(|| cmp_values(table, a, table, b, &shape.priority))
            .then(a.cmp(&b))
    });
    order
}

fn key_run_end(table: &Table, order: &[usize], start: usize) -> usize {
    let key = table.key(order[start]);
    let mut end = start + 1;
    while end < order.len() && table.key(order[end]) == key {
        end += 1;
    }
    end
}

/// The tag of a measure cell: every finite real shares one tag, any other value is its own.
fn tag_cmp(a: &Norm, b: &Norm) -> Ordering {
    match (a, b) {
        (Norm::Real(_), Norm::Real(_)) => Ordering::Equal,
        (Norm::Real(_), _) => Ordering::Less,
        (_, Norm::Real(_)) => Ordering::Greater,
        _ => a.cmp(b),
    }
}

pub(super) fn cmp_tags(a: &Table, i: usize, b: &Table, j: usize, priority: &[usize]) -> Ordering {
    let (x, y) = (a.measures(i), b.measures(j));
    priority
        .iter()
        .map(|&column| tag_cmp(&x[column], &y[column]))
        .find(|ordering| ordering.is_ne())
        .unwrap_or(Ordering::Equal)
}

fn cmp_values(a: &Table, i: usize, b: &Table, j: usize, priority: &[usize]) -> Ordering {
    let (x, y) = (a.measures(i), b.measures(j));
    priority
        .iter()
        .map(|&column| match (x[column].real(), y[column].real()) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => Ordering::Equal,
        })
        .find(|ordering| ordering.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// The measure columns holding finite reals in a row, in priority order: the columns compared
/// within a tolerance in the row's subgroup.
pub(super) fn finite_columns(table: &Table, row: usize, priority: &[usize]) -> Vec<usize> {
    let cells = table.measures(row);
    priority
        .iter()
        .copied()
        .filter(|&column| cells[column].real().is_some())
        .collect()
}

/// Half-width of a superset of the values a tolerance accepts around `x`.
///
/// For `x > 0` the accepted set is the interval `[min(x - abs, x(1 - rel)), max(x + abs,
/// x / (1 - rel))]` (symmetric for `x < 0`), so `max(abs, rel |x| / (1 - rel))` reaches both
/// ends; the margin covers rounding.
fn reach(x: f64, tolerance: Tolerance) -> f64 {
    let reach = tolerance
        .absolute
        .max(tolerance.relative * x.abs() / (1.0 - tolerance.relative));
    reach * (1.0 + 1e-9) + (x.abs() + reach) * 4.0 * f64::EPSILON
}

/// Whether two rows of the same subgroup are equal: every finite column within its tolerance.
/// The other measure columns are equal by construction of the subgroup.
fn accepts(a: &Table, i: usize, b: &Table, j: usize, finite: &[usize], shape: &Shape) -> bool {
    let (x, y) = (a.measures(i), b.measures(j));
    finite
        .iter()
        .all(|&column| match (x[column].real(), y[column].real()) {
            (Some(x), Some(y)) => shape.tolerances[column].accepts(x, y),
            _ => x[column] == y[column],
        })
}

/// Positions in `range` (of `order`, on `table`) whose measure tags equal those of `row` of
/// `other`. The positions in `range` must be sorted by tag.
pub(super) fn tag_range(
    table: &Table,
    order: &[usize],
    range: Range<usize>,
    other: &Table,
    row: usize,
    priority: &[usize],
) -> Range<usize> {
    let slice = &order[range.clone()];
    let start = slice.partition_point(|&r| cmp_tags(table, r, other, row, priority).is_lt());
    let end = slice.partition_point(|&r| cmp_tags(table, r, other, row, priority).is_le());
    range.start + start..range.start + end
}

/// Counts the rows at positions `range` (one subgroup of `table`) equal to `row` of `other`,
/// examining at most `limit` rows; the flag says whether the limit was reached.
pub(super) fn count_equal(
    table: &Table,
    order: &[usize],
    range: Range<usize>,
    other: &Table,
    row: usize,
    shape: &Shape,
    limit: usize,
) -> (usize, bool) {
    let finite = finite_columns(other, row, &shape.priority);
    let Some(&primary) = finite.first() else {
        return (range.len(), false);
    };
    let x = other.value(row, primary);
    let reach = reach(x, shape.tolerances[primary]);
    let slice = &order[range];
    let start = slice.partition_point(|&r| table.value(r, primary) < x - reach);
    let mut found = 0;
    for (examined, &r) in slice[start..].iter().enumerate() {
        if table.value(r, primary) > x + reach {
            break;
        }
        if examined == limit {
            return (found, true);
        }
        if accepts(table, r, other, row, &finite, shape) {
            found += 1;
        }
    }
    (found, false)
}

/// The two sides being matched.
struct Sides<'a> {
    oracle: &'a Table,
    candidate: &'a Table,
    oracle_order: &'a [usize],
    candidate_order: &'a [usize],
    shape: &'a Shape,
}

impl Sides<'_> {
    /// Matches one key combination; returns the number of pairs and, unless every row is
    /// paired, the group's leftovers.
    fn match_group(
        &self,
        oracle: Range<usize>,
        candidate: Range<usize>,
        scan_limit: usize,
        budget: &mut Budget,
    ) -> (u64, Option<DirtyGroup>) {
        let mut group = DirtyGroup {
            oracle: oracle.clone(),
            candidate: candidate.clone(),
            ..DirtyGroup::default()
        };
        let mut matched = 0;
        let (mut a, mut b) = (oracle.start, candidate.start);
        while a < oracle.end || b < candidate.end {
            let ordering = if a == oracle.end {
                Ordering::Greater
            } else if b == candidate.end {
                Ordering::Less
            } else {
                cmp_tags(
                    self.oracle,
                    self.oracle_order[a],
                    self.candidate,
                    self.candidate_order[b],
                    &self.shape.priority,
                )
            };
            match ordering {
                Ordering::Less => {
                    let end = self.tag_run_end(self.oracle, self.oracle_order, a, oracle.end);
                    group.leftover_oracle.extend(a..end);
                    a = end;
                }
                Ordering::Greater => {
                    let end =
                        self.tag_run_end(self.candidate, self.candidate_order, b, candidate.end);
                    group.leftover_candidate.extend(b..end);
                    b = end;
                }
                Ordering::Equal => {
                    let a_end = self.tag_run_end(self.oracle, self.oracle_order, a, oracle.end);
                    let b_end =
                        self.tag_run_end(self.candidate, self.candidate_order, b, candidate.end);
                    match self.match_subgroup(a..a_end, b..b_end, scan_limit, budget) {
                        Some(sub) => {
                            matched += sub.pairs;
                            group
                                .leftover_oracle
                                .extend(sub.leftover_oracle.iter().map(|k| a + k));
                            group
                                .leftover_candidate
                                .extend(sub.leftover_candidate.iter().map(|k| b + k));
                        }
                        None => group.unresolved.push((a..a_end, b..b_end)),
                    }
                    a = a_end;
                    b = b_end;
                }
            }
        }
        let clean = group.leftover_oracle.is_empty()
            && group.leftover_candidate.is_empty()
            && group.unresolved.is_empty();
        (matched, (!clean).then_some(group))
    }

    fn tag_run_end(&self, table: &Table, order: &[usize], start: usize, limit: usize) -> usize {
        let mut end = start + 1;
        while end < limit
            && cmp_tags(table, order[end], table, order[start], &self.shape.priority).is_eq()
        {
            end += 1;
        }
        end
    }

    /// Matches one subgroup (same key, same measure tags). `None` when the budget ran out.
    fn match_subgroup(
        &self,
        oracle: Range<usize>,
        candidate: Range<usize>,
        scan_limit: usize,
        budget: &mut Budget,
    ) -> Option<SubMatch> {
        let os = &self.oracle_order[oracle];
        let cs = &self.candidate_order[candidate];
        let finite = finite_columns(self.oracle, os[0], &self.shape.priority);
        let sub = Subgroup {
            sides: self,
            os,
            cs,
            finite: &finite,
        };
        let pairs = match finite.len() {
            0 => (0..os.len().min(cs.len())).map(|k| (k, k)).collect(),
            1 => sub.greedy_one_dimension(),
            _ => {
                let pairs = sub.greedy(scan_limit);
                if pairs.len() < os.len().min(cs.len()) {
                    sub.max_flow(&pairs, budget)?
                } else {
                    pairs
                }
            }
        };
        Some(SubMatch::from_pairs(os.len(), cs.len(), &pairs))
    }
}

/// The pairs of one subgroup and its leftovers, as indices into the subgroup.
struct SubMatch {
    pairs: u64,
    leftover_oracle: Vec<usize>,
    leftover_candidate: Vec<usize>,
}

impl SubMatch {
    fn from_pairs(oracle: usize, candidate: usize, pairs: &[(usize, usize)]) -> Self {
        let mut oracle_paired = vec![false; oracle];
        let mut candidate_paired = vec![false; candidate];
        for &(o, c) in pairs {
            oracle_paired[o] = true;
            candidate_paired[c] = true;
        }
        let unpaired = |paired: Vec<bool>| {
            paired
                .iter()
                .enumerate()
                .filter(|(_, paired)| !**paired)
                .map(|(k, _)| k)
                .collect()
        };
        Self {
            pairs: count(pairs.len()),
            leftover_oracle: unpaired(oracle_paired),
            leftover_candidate: unpaired(candidate_paired),
        }
    }
}

/// One subgroup: rows sorted by their primary (first finite) column.
struct Subgroup<'a> {
    sides: &'a Sides<'a>,
    os: &'a [usize],
    cs: &'a [usize],
    finite: &'a [usize],
}

impl Subgroup<'_> {
    fn primary(&self) -> usize {
        self.finite[0]
    }

    fn candidate_values(&self) -> Vec<f64> {
        let primary = self.primary();
        self.cs
            .iter()
            .map(|&row| self.sides.candidate.value(row, primary))
            .collect()
    }

    fn accepts(&self, o: usize, c: usize) -> bool {
        accepts(
            self.sides.oracle,
            self.os[o],
            self.sides.candidate,
            self.cs[c],
            self.finite,
            self.sides.shape,
        )
    }

    /// One tolerance column: each oracle row, in increasing order, takes the smallest free
    /// candidate it accepts. Optimal because the accepted intervals have nondecreasing ends.
    fn greedy_one_dimension(&self) -> Vec<(usize, usize)> {
        let primary = self.primary();
        let tolerance = self.sides.shape.tolerances[primary];
        let values = self.candidate_values();
        let mut free = NextFree::new(values.len());
        let mut pairs = Vec::new();
        for (o, &row) in self.os.iter().enumerate() {
            let x = self.sides.oracle.value(row, primary);
            let start = values.partition_point(|&y| y < x - reach(x, tolerance));
            let mut c = free.find(start);
            while c < values.len() {
                let y = values[c];
                if tolerance.accepts(x, y) {
                    pairs.push((o, c));
                    free.remove(c);
                    break;
                }
                if y < x {
                    // Below this row's interval, hence below every later row's: never usable.
                    free.remove(c);
                    c = free.find(c);
                } else {
                    break;
                }
            }
        }
        pairs
    }

    /// Several tolerance columns: like the one-column pass on the primary column, checking
    /// every column and examining at most `scan_limit` candidates per row.
    fn greedy(&self, scan_limit: usize) -> Vec<(usize, usize)> {
        let primary = self.primary();
        let tolerance = self.sides.shape.tolerances[primary];
        let values = self.candidate_values();
        let mut free = NextFree::new(values.len());
        let mut pairs = Vec::new();
        for (o, &row) in self.os.iter().enumerate() {
            let x = self.sides.oracle.value(row, primary);
            let reach = reach(x, tolerance);
            let start = values.partition_point(|&y| y < x - reach);
            let mut c = free.find(start);
            let mut examined = 0;
            while c < values.len() && values[c] <= x + reach && examined < scan_limit {
                examined += 1;
                if self.accepts(o, c) {
                    pairs.push((o, c));
                    free.remove(c);
                    break;
                }
                c = free.find(c + 1);
            }
        }
        pairs
    }

    /// The exact maximum matching, as a maximum flow between classes of identical rows,
    /// started from the greedy pairs. `None` when the budget runs out.
    fn max_flow(
        &self,
        greedy: &[(usize, usize)],
        budget: &mut Budget,
    ) -> Option<Vec<(usize, usize)>> {
        let sides = self.sides;
        let oracle_types = runs(sides.oracle, self.os);
        let candidate_types = runs(sides.candidate, self.cs);
        let oracle_type_of = type_of(&oracle_types, self.os.len());
        let candidate_type_of = type_of(&candidate_types, self.cs.len());
        let primary = self.primary();
        let tolerance = sides.shape.tolerances[primary];
        let type_values: Vec<f64> = candidate_types
            .iter()
            .map(|run| sides.candidate.value(self.cs[run.start], primary))
            .collect();

        let source = 0;
        let sink = oracle_types.len() + candidate_types.len() + 1;
        let candidate_node = |u: usize| oracle_types.len() + 1 + u;
        let mut graph = FlowGraph::new(sink + 1);
        let mut type_edges: Vec<Vec<(usize, usize)>> = vec![Vec::new(); oracle_types.len()];
        for (t, run) in oracle_types.iter().enumerate() {
            let x = sides.oracle.value(self.os[run.start], primary);
            let reach = reach(x, tolerance);
            let start = type_values.partition_point(|&y| y < x - reach);
            for (u, candidate_run) in candidate_types.iter().enumerate().skip(start) {
                if type_values[u] > x + reach {
                    break;
                }
                if !budget.charge() {
                    return None;
                }
                if self.accepts(run.start, candidate_run.start) {
                    let capacity = count(run.len().min(candidate_run.len()));
                    let edge = graph.add_edge(t + 1, candidate_node(u), capacity);
                    type_edges[t].push((u, edge));
                }
            }
        }
        let source_edges: Vec<usize> = oracle_types
            .iter()
            .enumerate()
            .map(|(t, run)| graph.add_edge(source, t + 1, count(run.len())))
            .collect();
        let sink_edges: Vec<usize> = candidate_types
            .iter()
            .enumerate()
            .map(|(u, run)| graph.add_edge(candidate_node(u), sink, count(run.len())))
            .collect();
        for &(o, c) in greedy {
            let (t, u) = (oracle_type_of[o], candidate_type_of[c]);
            if let Ok(index) = type_edges[t].binary_search_by_key(&u, |&(u, _)| u) {
                let edge = type_edges[t][index].1;
                for edge in [source_edges[t], edge, sink_edges[u]] {
                    graph.push(edge, 1);
                }
            }
        }
        if !graph.max_flow(source, sink, budget) {
            return None;
        }

        let mut next_oracle: Vec<usize> = oracle_types.iter().map(|run| run.start).collect();
        let mut next_candidate: Vec<usize> = candidate_types.iter().map(|run| run.start).collect();
        let mut pairs = Vec::new();
        for (t, edges) in type_edges.iter().enumerate() {
            for &(u, edge) in edges {
                for _ in 0..graph.flow(edge) {
                    pairs.push((next_oracle[t], next_candidate[u]));
                    next_oracle[t] += 1;
                    next_candidate[u] += 1;
                }
            }
        }
        Some(pairs)
    }
}

/// Runs of identical rows (equal measure cells) among sorted rows.
fn runs(table: &Table, rows: &[usize]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (k, &row) in rows.iter().enumerate() {
        match out.last_mut() {
            Some(run) if table.measures(rows[run.start]) == table.measures(row) => run.end = k + 1,
            _ => out.push(k..k + 1),
        }
    }
    out
}

fn type_of(runs: &[Range<usize>], len: usize) -> Vec<usize> {
    let mut out = vec![0; len];
    for (t, run) in runs.iter().enumerate() {
        for slot in &mut out[run.clone()] {
            *slot = t;
        }
    }
    out
}

/// "Next free index at or after i", with path halving.
struct NextFree {
    parent: Vec<usize>,
}

impl NextFree {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..=len).collect(),
        }
    }

    fn find(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            self.parent[index] = self.parent[self.parent[index]];
            index = self.parent[index];
        }
        index
    }

    fn remove(&mut self, index: usize) {
        self.parent[index] = index + 1;
    }
}

/// A flow network for Dinic's algorithm. Edges come in pairs: `e` and its reverse `e ^ 1`.
struct FlowGraph {
    adjacency: Vec<Vec<usize>>,
    to: Vec<usize>,
    capacity: Vec<u64>,
    original: Vec<u64>,
}

impl FlowGraph {
    fn new(nodes: usize) -> Self {
        Self {
            adjacency: vec![Vec::new(); nodes],
            to: Vec::new(),
            capacity: Vec::new(),
            original: Vec::new(),
        }
    }

    fn add_edge(&mut self, from: usize, to: usize, capacity: u64) -> usize {
        let edge = self.to.len();
        self.to.extend([to, from]);
        self.capacity.extend([capacity, 0]);
        self.original.extend([capacity, 0]);
        self.adjacency[from].push(edge);
        self.adjacency[to].push(edge + 1);
        edge
    }

    fn push(&mut self, edge: usize, amount: u64) {
        self.capacity[edge] -= amount;
        self.capacity[edge ^ 1] += amount;
    }

    fn flow(&self, edge: usize) -> u64 {
        self.original[edge] - self.capacity[edge]
    }

    /// Augments to a maximum flow; `false` when the budget runs out. Every edge examined costs
    /// one unit of budget.
    fn max_flow(&mut self, source: usize, sink: usize, budget: &mut Budget) -> bool {
        let nodes = self.adjacency.len();
        loop {
            let mut level = vec![usize::MAX; nodes];
            level[source] = 0;
            let mut queue = VecDeque::from([source]);
            while let Some(node) = queue.pop_front() {
                for &edge in &self.adjacency[node] {
                    if !budget.charge() {
                        return false;
                    }
                    let next = self.to[edge];
                    if self.capacity[edge] > 0 && level[next] == usize::MAX {
                        level[next] = level[node] + 1;
                        queue.push_back(next);
                    }
                }
            }
            if level[sink] == usize::MAX {
                return true;
            }
            let mut cursor = vec![0; nodes];
            loop {
                match self.find_path(source, sink, &mut level, &mut cursor, budget) {
                    Err(()) => return false,
                    Ok(None) => break,
                    Ok(Some(path)) => {
                        let amount = path
                            .iter()
                            .map(|&edge| self.capacity[edge])
                            .min()
                            .unwrap_or(0);
                        for edge in path {
                            self.push(edge, amount);
                        }
                    }
                }
            }
        }
    }

    /// One augmenting path in the level graph, iteratively. `Err` when the budget runs out.
    fn find_path(
        &self,
        source: usize,
        sink: usize,
        level: &mut [usize],
        cursor: &mut [usize],
        budget: &mut Budget,
    ) -> Result<Option<Vec<usize>>, ()> {
        let mut path: Vec<usize> = Vec::new();
        let mut node = source;
        while node != sink {
            let mut advanced = false;
            while cursor[node] < self.adjacency[node].len() {
                if !budget.charge() {
                    return Err(());
                }
                let edge = self.adjacency[node][cursor[node]];
                let next = self.to[edge];
                if self.capacity[edge] > 0 && level[next] == level[node] + 1 {
                    path.push(edge);
                    node = next;
                    advanced = true;
                    break;
                }
                cursor[node] += 1;
            }
            if !advanced {
                level[node] = usize::MAX;
                let Some(edge) = path.pop() else {
                    return Ok(None);
                };
                node = self.to[edge ^ 1];
                cursor[node] += 1;
            }
        }
        Ok(Some(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brute-force maximum bipartite matching (Kuhn's algorithm), for cross-checking.
    pub(crate) fn kuhn(adjacency: &[Vec<usize>], right: usize) -> usize {
        fn augment(
            node: usize,
            adjacency: &[Vec<usize>],
            seen: &mut [bool],
            owner: &mut [Option<usize>],
        ) -> bool {
            for &next in &adjacency[node] {
                if !seen[next] {
                    seen[next] = true;
                    if owner[next].is_none_or(|other| augment(other, adjacency, seen, owner)) {
                        owner[next] = Some(node);
                        return true;
                    }
                }
            }
            false
        }
        let mut owner = vec![None; right];
        (0..adjacency.len())
            .filter(|&node| augment(node, adjacency, &mut vec![false; right], &mut owner))
            .count()
    }

    fn table(rows: &[&[f64]]) -> Table {
        let width = rows.first().map_or(0, |row| row.len());
        Table {
            rows: rows.len(),
            key_width: 0,
            measure_width: width,
            keys: Vec::new(),
            measures: rows
                .iter()
                .flat_map(|row| row.iter().map(|&value| Norm::Real(value)))
                .collect(),
        }
    }

    fn shape(width: usize, absolute: f64) -> Shape {
        Shape {
            tolerances: vec![
                Tolerance {
                    absolute,
                    relative: 0.0
                };
                width
            ],
            priority: (0..width).collect(),
        }
    }

    #[test]
    fn the_flow_fallback_finds_the_matching_the_greedy_pass_misses() {
        // Greedy pairs a1 with b1 (the first acceptable), leaving a2 without a partner;
        // the only perfect matching is a1-b2, a2-b1.
        let oracle = table(&[&[0.0, 0.0], &[0.1, 1.8]]);
        let candidate = table(&[&[0.05, 0.9], &[0.5, -0.5]]);
        let shape = shape(2, 1.0);
        let mut budget = Budget(1_000);
        let matching = run(&oracle, &candidate, &shape, 64, &mut budget);
        assert_eq!(matching.matched, 2);
        assert!(matching.is_perfect(2, 2));
    }

    #[test]
    fn identical_rows_collapse_so_a_large_duplicate_group_stays_cheap() {
        let mut oracle_rows: Vec<&[f64]> = vec![&[1.0, 2.0]; 50_000];
        let mut candidate_rows = oracle_rows.clone();
        oracle_rows.push(&[1.0, 3.0]);
        candidate_rows.push(&[1.0, 4.0]);
        let (oracle, candidate) = (table(&oracle_rows), table(&candidate_rows));
        let mut budget = Budget(1_000);
        let matching = run(&oracle, &candidate, &shape(2, 0.5), 64, &mut budget);
        assert_eq!(matching.matched, 50_000);
        assert_eq!(matching.dirty.len(), 1);
        assert!(matching.dirty[0].unresolved.is_empty());
        assert_eq!(matching.dirty[0].leftover_oracle.len(), 1);
    }

    #[test]
    fn the_budget_bounds_the_fallback() {
        let oracle = table(&[&[0.0, 0.0], &[0.1, 1.8]]);
        let candidate = table(&[&[0.05, 0.9], &[0.5, -0.5]]);
        let mut budget = Budget(1);
        let matching = run(&oracle, &candidate, &shape(2, 1.0), 64, &mut budget);
        assert_eq!(matching.dirty.len(), 1);
        assert_eq!(matching.dirty[0].unresolved.len(), 1);
        assert!(!matching.is_perfect(2, 2));
    }

    #[test]
    fn the_gate_matching_equals_brute_force_on_random_small_groups() {
        let mut random = super::super::properties::SplitMix64::new(7);
        for round in 0..400 {
            let width = 1 + random.below(3);
            let absolute = [0.0, 0.3, 1.0][random.below(3)];
            let rows = |random: &mut super::super::properties::SplitMix64| -> Vec<Vec<f64>> {
                (0..random.below(7))
                    .map(|_| {
                        (0..width)
                            .map(|_| f64::from(u32::try_from(random.below(5)).unwrap()) * 0.4)
                            .collect()
                    })
                    .collect()
            };
            let oracle_rows = rows(&mut random);
            let candidate_rows = rows(&mut random);
            let mut oracle = table(&oracle_rows.iter().map(Vec::as_slice).collect::<Vec<_>>());
            let mut candidate =
                table(&candidate_rows.iter().map(Vec::as_slice).collect::<Vec<_>>());
            oracle.measure_width = width;
            candidate.measure_width = width;
            let shape = shape(width, absolute);
            let adjacency: Vec<Vec<usize>> = oracle_rows
                .iter()
                .map(|a| {
                    (0..candidate_rows.len())
                        .filter(|&j| {
                            a.iter()
                                .zip(&candidate_rows[j])
                                .all(|(&x, &y)| shape.tolerances[0].accepts(x, y))
                        })
                        .collect()
                })
                .collect();
            let expected = kuhn(&adjacency, candidate_rows.len());
            let mut budget = Budget(1_000_000);
            let matching = run(&oracle, &candidate, &shape, 2, &mut budget);
            assert_eq!(
                matching.matched,
                count(expected),
                "round {round}: {oracle_rows:?} vs {candidate_rows:?} at {absolute}"
            );
        }
    }
}
