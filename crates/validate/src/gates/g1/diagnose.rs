//! Diagnosis of a failed comparison: what differs, bounded and in a deterministic order.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rfm_ir::gates::{
    Cell, CellDifference, Diagnosis, G1Class, GroupExample, GroupSet, MeasureColumnDiff,
    MeasureDiffs, MultiplicityDiffs, MultiplicityExample, NearMiss, NearMisses, RowExample,
    RowPair, RowSet, Unresolved,
};

use super::matching::{self, DirtyGroup, Matching, Shape, Table, count};
use super::normalize::Norm;

/// Rows examined at most when counting an example's occurrences.
const COUNT_LIMIT: usize = 100_000;

/// What the diagnosis works on.
pub(super) struct Context<'a> {
    pub oracle: &'a Table,
    pub candidate: &'a Table,
    pub shape: &'a Shape,
    pub key_columns: Vec<String>,
    pub measure_columns: Vec<String>,
    pub example_cap: usize,
    pub scan_limit: usize,
    pub matching_budget: u64,
}

/// A side's view for the diagnosis.
#[derive(Clone, Copy)]
struct View<'a> {
    table: &'a Table,
    order: &'a [usize],
}

impl View<'_> {
    fn row(&self, position: usize) -> usize {
        self.order[position]
    }

    fn key_cells(&self, position: usize) -> Vec<Cell> {
        cells(self.table.key(self.row(position)))
    }

    fn measure_cells(&self, position: usize) -> Vec<Cell> {
        cells(self.table.measures(self.row(position)))
    }
}

fn cells(norms: &[Norm]) -> Vec<Cell> {
    norms.iter().map(Norm::to_cell).collect()
}

/// A missing or extra key combination.
struct LoneGroup {
    key: Vec<Norm>,
    first: usize,
    rows: usize,
}

pub(super) fn diagnose(
    context: &Context<'_>,
    matching: &Matching,
) -> (Diagnosis, BTreeSet<G1Class>) {
    let oracle = View {
        table: context.oracle,
        order: &matching.oracle_order,
    };
    let candidate = View {
        table: context.candidate,
        order: &matching.candidate_order,
    };
    let cap = context.example_cap;
    let mut classes = BTreeSet::new();
    let mut diagnosis = Diagnosis {
        key_columns: context.key_columns.clone(),
        measure_columns: context.measure_columns.clone(),
        example_cap: count(cap),
        missing_groups: None,
        extra_groups: None,
        near_misses: None,
        measure_values: None,
        multiplicity: None,
        missing_rows: None,
        extra_rows: None,
        unresolved: None,
    };

    let mut missing = Vec::new();
    let mut extra = Vec::new();
    let mut measures = MeasureAccumulator::new(context);
    let mut multiplicity = MultiplicityAccumulator::default();
    let mut missing_rows = RowAccumulator::default();
    let mut extra_rows = RowAccumulator::default();
    let mut unresolved = Unresolved {
        groups: 0,
        oracle_rows: 0,
        candidate_rows: 0,
        matching_budget: context.matching_budget,
    };

    for group in &matching.dirty {
        if group.candidate.is_empty() {
            missing.push(LoneGroup {
                key: context.oracle.key(oracle.row(group.oracle.start)).to_vec(),
                first: group.oracle.start,
                rows: group.oracle.len(),
            });
            continue;
        }
        if group.oracle.is_empty() {
            extra.push(LoneGroup {
                key: context
                    .candidate
                    .key(candidate.row(group.candidate.start))
                    .to_vec(),
                first: group.candidate.start,
                rows: group.candidate.len(),
            });
            continue;
        }
        if !group.unresolved.is_empty() {
            unresolved.groups += 1;
            for (o, c) in &group.unresolved {
                unresolved.oracle_rows += count(o.len());
                unresolved.candidate_rows += count(c.len());
            }
        }
        let paired = group
            .leftover_oracle
            .len()
            .min(group.leftover_candidate.len());
        let mut lone_oracle: Vec<usize> = group.leftover_oracle[paired..].to_vec();
        let mut lone_candidate: Vec<usize> = group.leftover_candidate[paired..].to_vec();
        for (&o, &c) in group.leftover_oracle.iter().zip(&group.leftover_candidate) {
            if !measures.add(oracle, o, candidate, c) {
                // Not explainable as a measure difference: report the rows on their own.
                lone_oracle.push(o);
                lone_candidate.push(c);
            }
        }
        lone_oracle.sort_unstable();
        lone_candidate.sort_unstable();
        let lone = Lone {
            context,
            group,
            oracle,
            candidate,
        };
        lone.classify(&lone_oracle, true, &mut multiplicity, &mut missing_rows);
        lone.classify(&lone_candidate, false, &mut multiplicity, &mut extra_rows);
    }

    let pairs = near_misses(
        &mut missing,
        &mut extra,
        oracle,
        candidate,
        context,
        &mut classes,
    );
    if !pairs.is_empty() {
        diagnosis.near_misses = Some(NearMisses {
            pairs: count(pairs.len()),
            examples: pairs.into_iter().take(cap).collect(),
        });
    }
    if !missing.is_empty() {
        classes.insert(G1Class::MissingGroups);
        diagnosis.missing_groups = Some(group_set(&missing, oracle, cap));
    }
    if !extra.is_empty() {
        classes.insert(G1Class::ExtraGroups);
        diagnosis.extra_groups = Some(group_set(&extra, candidate, cap));
    }
    diagnosis.measure_values = measures.finish(&mut classes);
    if multiplicity.rows > 0 {
        classes.insert(G1Class::Multiplicity);
        diagnosis.multiplicity = Some(MultiplicityDiffs {
            groups: multiplicity.groups,
            rows: multiplicity.rows,
            examples: multiplicity.examples,
        });
    }
    if missing_rows.rows > 0 {
        classes.insert(G1Class::MissingRows);
        diagnosis.missing_rows = Some(missing_rows.finish());
    }
    if extra_rows.rows > 0 {
        classes.insert(G1Class::ExtraRows);
        diagnosis.extra_rows = Some(extra_rows.finish());
    }
    if unresolved.groups > 0 {
        classes.insert(G1Class::UnresolvedMatching);
        diagnosis.unresolved = Some(unresolved);
    }
    (diagnosis, classes)
}

fn group_set(groups: &[LoneGroup], view: View<'_>, cap: usize) -> GroupSet {
    GroupSet {
        groups: count(groups.len()),
        rows: groups.iter().map(|group| count(group.rows)).sum(),
        examples: groups
            .iter()
            .take(cap)
            .map(|group| GroupExample {
                key: view.key_cells(group.first),
                rows: count(group.rows),
            })
            .collect(),
    }
}

/// The loose form of a key cell: blank-like values are one value, text is trimmed and folded.
fn relaxed(norm: &Norm) -> Norm {
    match norm {
        _ if norm.is_blank_like() => Norm::Null,
        Norm::Text(text) => Norm::Text(text.trim().to_lowercase()),
        other => other.clone(),
    }
}

/// Pairs missing and extra key combinations that are equal in their loose form, and removes
/// the paired ones from both lists.
fn near_misses(
    missing: &mut Vec<LoneGroup>,
    extra: &mut Vec<LoneGroup>,
    oracle: View<'_>,
    candidate: View<'_>,
    context: &Context<'_>,
    classes: &mut BTreeSet<G1Class>,
) -> Vec<NearMiss> {
    if missing.is_empty() || extra.is_empty() {
        return Vec::new();
    }
    let mut by_relaxed: BTreeMap<Vec<Norm>, VecDeque<usize>> = BTreeMap::new();
    for (index, group) in extra.iter().enumerate() {
        by_relaxed
            .entry(group.key.iter().map(relaxed).collect())
            .or_default()
            .push_back(index);
    }
    let mut paired_extra = vec![false; extra.len()];
    let mut paired_missing = vec![false; missing.len()];
    let mut out = Vec::new();
    for (index, group) in missing.iter().enumerate() {
        let relaxed_key: Vec<Norm> = group.key.iter().map(relaxed).collect();
        let Some(other) = by_relaxed
            .get_mut(&relaxed_key)
            .and_then(VecDeque::pop_front)
        else {
            continue;
        };
        paired_missing[index] = true;
        paired_extra[other] = true;
        let other_group = &extra[other];
        let differences = group
            .key
            .iter()
            .zip(&other_group.key)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(column, (a, b))| {
                let hint = if a.is_blank_like() && b.is_blank_like() {
                    G1Class::NullHandling
                } else {
                    G1Class::TextNormalization
                };
                classes.insert(hint);
                CellDifference {
                    column: context.key_columns[column].clone(),
                    hint,
                    oracle: a.to_cell(),
                    candidate: b.to_cell(),
                }
            })
            .collect();
        out.push(NearMiss {
            oracle_key: oracle.key_cells(group.first),
            candidate_key: candidate.key_cells(other_group.first),
            oracle_rows: count(group.rows),
            candidate_rows: count(other_group.rows),
            differences,
        });
    }
    retain_unpaired(missing, &paired_missing);
    retain_unpaired(extra, &paired_extra);
    out
}

fn retain_unpaired(groups: &mut Vec<LoneGroup>, paired: &[bool]) {
    let mut index = 0;
    groups.retain(|_| {
        let keep = !paired[index];
        index += 1;
        keep
    });
}

/// Measure differences between leftover rows that share a key.
struct MeasureAccumulator<'a> {
    context: &'a Context<'a>,
    pairs: u64,
    columns: Vec<MeasureColumnDiff>,
    examples: Vec<RowPair>,
    values: bool,
    nulls: bool,
}

impl<'a> MeasureAccumulator<'a> {
    fn new(context: &'a Context<'a>) -> Self {
        Self {
            context,
            pairs: 0,
            columns: context
                .measure_columns
                .iter()
                .map(|column| MeasureColumnDiff {
                    column: column.clone(),
                    differing_cells: 0,
                    max_absolute_difference: None,
                    max_relative_difference: None,
                    null_versus_value: 0,
                    non_finite: 0,
                })
                .collect(),
            examples: Vec::new(),
            values: false,
            nulls: false,
        }
    }

    /// Records a pair; `false` when its measures do not differ (so it is not a measure pair).
    fn add(&mut self, oracle: View<'_>, o: usize, candidate: View<'_>, c: usize) -> bool {
        let a = oracle.table.measures(oracle.row(o));
        let b = candidate.table.measures(candidate.row(c));
        let mut differs = false;
        for (column, (x, y)) in a.iter().zip(b).enumerate() {
            let diff = &mut self.columns[column];
            match (x.real(), y.real()) {
                (Some(x), Some(y)) => {
                    if self.context.shape.tolerances[column].accepts(x, y) {
                        continue;
                    }
                    let absolute = (x - y).abs();
                    let relative = absolute / x.abs().max(y.abs());
                    raise(&mut diff.max_absolute_difference, absolute);
                    raise(&mut diff.max_relative_difference, relative);
                    self.values = true;
                }
                _ if x == y => continue,
                _ if x.is_null() != y.is_null() => {
                    diff.null_versus_value += 1;
                    self.nulls = true;
                }
                _ if x.is_non_finite() || y.is_non_finite() => {
                    diff.non_finite += 1;
                    self.values = true;
                }
                _ => self.values = true,
            }
            diff.differing_cells += 1;
            differs = true;
        }
        if differs {
            self.pairs += 1;
            if self.examples.len() < self.context.example_cap {
                self.examples.push(RowPair {
                    key: oracle.key_cells(o),
                    oracle: cells(a),
                    candidate: cells(b),
                });
            }
        }
        differs
    }

    fn finish(self, classes: &mut BTreeSet<G1Class>) -> Option<MeasureDiffs> {
        if self.pairs == 0 {
            return None;
        }
        if self.values {
            classes.insert(G1Class::MeasureValues);
        }
        if self.nulls {
            classes.insert(G1Class::NullHandling);
        }
        Some(MeasureDiffs {
            pairs: self.pairs,
            columns: self
                .columns
                .into_iter()
                .filter(|column| column.differing_cells > 0)
                .collect(),
            examples: self.examples,
        })
    }
}

fn raise(slot: &mut Option<f64>, value: f64) {
    if value.is_finite() && slot.is_none_or(|current| value > current) {
        *slot = Some(value);
    }
}

#[derive(Default)]
struct MultiplicityAccumulator {
    groups: u64,
    rows: u64,
    examples: Vec<MultiplicityExample>,
}

#[derive(Default)]
struct RowAccumulator {
    rows: u64,
    examples: Vec<RowExample>,
}

impl RowAccumulator {
    fn finish(self) -> RowSet {
        RowSet {
            rows: self.rows,
            examples: self.examples,
        }
    }
}

/// Leftover rows of one group that have no counterpart to pair with.
struct Lone<'a> {
    context: &'a Context<'a>,
    group: &'a DirtyGroup,
    oracle: View<'a>,
    candidate: View<'a>,
}

impl Lone<'_> {
    /// Sorts lone rows of one side into multiplicity (the other side has the row, fewer times)
    /// and unexplained rows.
    fn classify(
        &self,
        positions: &[usize],
        oracle_side: bool,
        multiplicity: &mut MultiplicityAccumulator,
        unexplained: &mut RowAccumulator,
    ) {
        let (own, other) = if oracle_side {
            (self.oracle, self.candidate)
        } else {
            (self.candidate, self.oracle)
        };
        let (own_range, other_range) = if oracle_side {
            (self.group.oracle.clone(), self.group.candidate.clone())
        } else {
            (self.group.candidate.clone(), self.group.oracle.clone())
        };
        let shape = self.context.shape;
        let cap = self.context.example_cap;
        let mut previous: Option<usize> = None;
        for &position in positions {
            let row = own.row(position);
            let other_tags = matching::tag_range(
                other.table,
                other.order,
                other_range.clone(),
                own.table,
                row,
                &shape.priority,
            );
            let (found, _) = matching::count_equal(
                other.table,
                other.order,
                other_tags.clone(),
                own.table,
                row,
                shape,
                self.context.scan_limit,
            );
            if found == 0 {
                unexplained.rows += 1;
                if unexplained.examples.len() < cap {
                    unexplained.examples.push(RowExample {
                        key: own.key_cells(position),
                        measures: own.measure_cells(position),
                    });
                }
                continue;
            }
            multiplicity.rows += 1;
            let same_as_previous = previous.is_some_and(|previous| {
                own.table.measures(own.row(previous)) == own.table.measures(row)
            });
            previous = Some(position);
            if same_as_previous {
                continue;
            }
            multiplicity.groups += 1;
            if multiplicity.examples.len() < cap {
                let own_tags = matching::tag_range(
                    own.table,
                    own.order,
                    own_range.clone(),
                    own.table,
                    row,
                    &shape.priority,
                );
                let (own_count, _) = matching::count_equal(
                    own.table,
                    own.order,
                    own_tags,
                    own.table,
                    row,
                    shape,
                    COUNT_LIMIT,
                );
                let (other_count, _) = matching::count_equal(
                    other.table,
                    other.order,
                    other_tags,
                    own.table,
                    row,
                    shape,
                    COUNT_LIMIT,
                );
                let (oracle_rows, candidate_rows) = if oracle_side {
                    (own_count, other_count)
                } else {
                    (other_count, own_count)
                };
                multiplicity.examples.push(MultiplicityExample {
                    key: own.key_cells(position),
                    measures: own.measure_cells(position),
                    oracle_rows: count(oracle_rows),
                    candidate_rows: count(candidate_rows),
                });
            }
        }
    }
}
