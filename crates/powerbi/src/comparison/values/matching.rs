use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rfm_ir::gates::{
    Cell, G1Class, Tolerance,
    temporal::{MS_PER_DAY, parse_date},
};

use super::{
    ColumnRole, MeasureStats, NativeRow, NativeTable, NativeType, RowRole, StatisticsCoverage,
};
use crate::comparison::capture::wall_clock;

// Bound both building compatible duplicate pairs and walking their matching graph.
const MATCHING_BUDGET: usize = 160_000;
const SIGN: u64 = 1 << 63;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Atom<'a> {
    Null,
    Flag(bool),
    Text(&'a str),
    Int(i64),
    Fixed(i64),
    Real(u64),
    Time(i64),
}

fn real(n: f64) -> Atom<'static> {
    let bits = if n == 0.0 { 0 } else { n.to_bits() };
    Atom::Real(if bits & SIGN == 0 { bits ^ SIGN } else { !bits })
}

fn real_value(key: u64) -> f64 {
    f64::from_bits(if key & SIGN == 0 { !key } else { key ^ SIGN })
}

pub(super) fn atom(cell: &Cell, ty: NativeType) -> Option<Atom<'_>> {
    use NativeType as N;
    Some(match (ty, cell) {
        (N::Unread, _) => return None,
        (_, Cell::Null) => Atom::Null,
        (N::Bool, Cell::Boolean(v)) => Atom::Flag(*v),
        (N::Text, Cell::Text(v)) => Atom::Text(v),
        (N::I64, Cell::Integer(v)) => Atom::Int(*v),
        (N::Decimal4, Cell::Integer(v)) => Atom::Fixed(*v),
        (N::F64, Cell::Real(v)) if v.is_finite() => real(*v),
        (N::Date, Cell::Date { date }) => Atom::Time(parse_date(date)?.checked_mul(MS_PER_DAY)?),
        (N::DateTime, Cell::DateTime { date_time }) => Atom::Time(wall_clock(date_time)?.millis()),
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub(in crate::comparison) enum Pair {
    Exact,
    IntegerReal,
    RealMeasure,
    DecimalRealKey,
}

impl Pair {
    pub(in crate::comparison) fn new(a: NativeType, b: NativeType, key: bool) -> Option<Self> {
        use NativeType as N;
        Some(match (a, b) {
            (N::F64, N::F64) if !key => Self::RealMeasure,
            (x, y) if x == y => Self::Exact,
            (N::Date, N::DateTime) | (N::DateTime, N::Date) => Self::Exact,
            (N::I64, N::F64) | (N::F64, N::I64) => Self::IntegerReal,
            (N::Decimal4, N::F64) | (N::F64, N::Decimal4) if key => Self::DecimalRealKey,
            (N::Decimal4, N::F64) | (N::F64, N::Decimal4) => Self::RealMeasure,
            _ => return None,
        })
    }

    fn normalize(self, atom: Atom<'_>) -> Option<Atom<'_>> {
        const LIMIT: i64 = 1 << 53;
        match (self, atom) {
            (Self::IntegerReal, Atom::Int(n)) if n.unsigned_abs() > LIMIT.unsigned_abs() => None,
            (Self::IntegerReal, Atom::Real(v)) => {
                let n = real_value(v);
                (n.abs() <= LIMIT as f64 && n.fract() == 0.0).then_some(Atom::Int(n as i64))
            }
            (Self::DecimalRealKey, Atom::Fixed(n)) => exact_decimal(n).map(real),
            _ => Some(atom),
        }
    }

    fn accepts(self, a: Atom<'_>, b: Atom<'_>) -> bool {
        if a == b {
            return true;
        }
        if matches!(self, Self::RealMeasure)
            && let (Some(delta), Some(lhs), Some(rhs)) = (difference(a, b), number(a), number(b))
        {
            return within_tolerance(delta, lhs, rhs);
        }
        false
    }
}

fn within_tolerance(delta: f64, lhs: f64, rhs: f64) -> bool {
    let tolerance = Tolerance::default();
    delta <= tolerance.absolute || delta <= tolerance.relative * lhs.abs().max(rhs.abs())
}

pub(super) fn sort_tied(
    a: Atom<'_>,
    b: Atom<'_>,
    reference: NativeType,
    candidate: NativeType,
    key: bool,
) -> bool {
    a == b
        || (matches!(
            Pair::new(reference, candidate, key),
            Some(Pair::RealMeasure)
        ) && Pair::RealMeasure.accepts(a, b))
}

pub(super) fn exact_decimal(units: i64) -> Option<f64> {
    // Scale four is 625 * 16. A binary real must cancel the entire odd factor.
    let numerator = units / 625;
    let binary = numerator as f64;
    (units % 625 == 0 && binary as i64 == numerator).then_some(binary / 16.0)
}

fn number(atom: Atom<'_>) -> Option<f64> {
    match atom {
        Atom::Int(v) => Some(v as f64),
        Atom::Fixed(v) => Some(v as f64 / 10_000.0),
        Atom::Real(v) => Some(real_value(v)),
        _ => None,
    }
}

fn difference(a: Atom<'_>, b: Atom<'_>) -> Option<f64> {
    match (a, b) {
        (Atom::Int(a), Atom::Int(b)) => Some(a.abs_diff(b) as f64),
        (Atom::Fixed(a), Atom::Fixed(b)) => Some(a.abs_diff(b) as f64 / 10_000.0),
        (Atom::Fixed(d), Atom::Real(r)) | (Atom::Real(r), Atom::Fixed(d)) => {
            let r = real_value(r);
            // Both pieces of the integer are exact in binary64. Fusing the multiplication
            // preserves the small difference even when d / 10000 rounds to r.
            let high = d & !0xffff;
            let delta = r.mul_add(10_000.0, -(high as f64));
            Some(if delta.is_finite() {
                (delta - (d - high) as f64).abs() / 10_000.0
            } else {
                (r - d as f64 / 10_000.0).abs()
            })
        }
        _ => number(a).zip(number(b)).map(|(a, b)| (a - b).abs()),
    }
}

fn stats(a: Atom<'_>, b: Atom<'_>, mixed: bool, role: Option<RowRole>, result: &mut MeasureStats) {
    let identical = match (a, b) {
        (Atom::Fixed(d), Atom::Real(r)) | (Atom::Real(r), Atom::Fixed(d)) => {
            exact_decimal(d) == Some(real_value(r))
        }
        _ => a == b,
    };
    result.compared += 1;
    result.identical += usize::from(identical);
    let mixed = usize::from(mixed && a != Atom::Null && b != Atom::Null);
    result.mixed += mixed;
    let difference = difference(a, b);
    if let Some(difference) = difference {
        result.largest_difference = Some(result.largest_difference.unwrap_or(0.0).max(difference));
    }
    if let Some(role) = role {
        let pair = &mut result.established;
        pair.compared += 1;
        pair.detail += usize::from(role == RowRole::Detail);
        pair.identical += usize::from(identical);
        pair.non_null += usize::from(a != Atom::Null || b != Atom::Null);
        pair.mixed += mixed;
        if let Some(difference) = difference {
            pair.largest_difference = Some(pair.largest_difference.unwrap_or(0.0).max(difference));
        }
    }
}

struct AlignedColumn<'a> {
    id: &'a str,
    index: [usize; 2],
    ty: [NativeType; 2],
    key: bool,
    pair: Pair,
}

fn columns<'a>(a: &'a NativeTable, b: &NativeTable) -> Result<Vec<AlignedColumn<'a>>, G1Class> {
    if a.columns.len() != b.columns.len() {
        return Err(G1Class::ColumnMapping);
    }
    a.columns
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let (j, b) = b
                .columns
                .iter()
                .enumerate()
                .find(|(_, b)| a.id == b.id)
                .ok_or(G1Class::ColumnMapping)?;
            if a.role != b.role {
                return Err(G1Class::ColumnMapping);
            }
            let key = a.role == ColumnRole::Key;
            Ok(AlignedColumn {
                id: &a.id,
                index: [i, j],
                ty: [a.ty, b.ty],
                key,
                pair: Pair::new(a.ty, b.ty, key).ok_or(G1Class::ColumnMapping)?,
            })
        })
        .collect()
}

type Groups<'a> = BTreeMap<(RowRole, &'a BTreeSet<String>, Vec<Atom<'a>>), Vec<Vec<Atom<'a>>>>;

fn groups<'a>(
    columns: &[AlignedColumn<'_>],
    rows: &'a [NativeRow],
    side: usize,
    invalid_pair: &mut bool,
) -> Result<Groups<'a>, G1Class> {
    let mut groups = Groups::new();
    for row in rows {
        let mut keys = Vec::new();
        let mut measures = Vec::new();
        for column in columns {
            let native = row
                .cells
                .get(column.index[side])
                .and_then(|cell| atom(cell, column.ty[side]))
                .ok_or(G1Class::CellType)?;
            let value = column.pair.normalize(native).unwrap_or_else(|| {
                *invalid_pair = true;
                native
            });
            if column.key {
                keys.push(value);
            } else {
                measures.push(value);
            }
        }
        groups
            .entry((row.role, &row.level, keys))
            .or_default()
            .push(measures);
    }
    for rows in groups.values_mut() {
        rows.sort_unstable();
    }
    Ok(groups)
}

#[derive(Default)]
pub(super) struct Comparison {
    pub classes: BTreeSet<G1Class>,
    pub measures: BTreeMap<String, MeasureStats>,
    pub nonblank: bool,
    pub coverage: StatisticsCoverage,
}

impl Comparison {
    fn bad(class: G1Class, a: &NativeTable, b: &NativeTable) -> Self {
        Self {
            classes: BTreeSet::from([class]),
            coverage: StatisticsCoverage {
                omitted_reference: a.rows.len(),
                omitted_candidate: b.rows.len(),
                ..StatisticsCoverage::default()
            },
            ..Self::default()
        }
    }

    fn record(
        &mut self,
        columns: &[&AlignedColumn<'_>],
        a: &[Atom<'_>],
        b: &[Atom<'_>],
        role: Option<RowRole>,
    ) {
        self.coverage.paired += 1;
        for ((column, &a), &b) in columns.iter().zip(a).zip(b) {
            self.nonblank |= a != Atom::Null || b != Atom::Null;
            stats(
                a,
                b,
                column.ty[0] != column.ty[1],
                role,
                self.measures.entry(column.id.to_owned()).or_default(),
            );
        }
    }
}

pub(super) fn compare(a: &NativeTable, b: &NativeTable, subset: bool) -> Comparison {
    let columns = match columns(a, b) {
        Ok(columns) => columns,
        Err(class) => return Comparison::bad(class, a, b),
    };
    let mut invalid_pair = false;
    let mut invalid_candidate = false;
    let (a_groups, mut b_groups) = match (
        groups(&columns, &a.rows, 0, &mut invalid_pair),
        groups(&columns, &b.rows, 1, &mut invalid_candidate),
    ) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(class), _) | (_, Err(class)) => return Comparison::bad(class, a, b),
    };
    let measures: Vec<_> = columns.iter().filter(|c| !c.key).collect();
    let mut result = Comparison {
        measures: measures
            .iter()
            .map(|c| (c.id.to_owned(), MeasureStats::default()))
            .collect(),
        ..Comparison::default()
    };
    let mut budget = MATCHING_BUDGET;
    if !subset && a.rows.len() != b.rows.len() {
        result.classes.insert(G1Class::RowCount);
    }
    for (key, a) in a_groups {
        let Some(b) = b_groups.remove(&key) else {
            result.classes.insert(G1Class::MissingGroups);
            continue;
        };
        if compare_group(&mut result, &measures, &a, &b, key.0, subset, &mut budget).is_none() {
            result.coverage.budget_reference += a.len();
            result.coverage.budget_candidate += b.len();
            result.classes.insert(G1Class::UnresolvedMatching);
        }
    }
    if !subset && !b_groups.is_empty() {
        result.classes.insert(G1Class::ExtraGroups);
    }
    if invalid_pair || (!subset && invalid_candidate) {
        result.classes.insert(G1Class::CellType);
    }
    result.coverage.omitted_reference = a.rows.len() - result.coverage.paired;
    result.coverage.omitted_candidate = b.rows.len() - result.coverage.paired;
    result
}

fn row_matches(a: &[Atom<'_>], b: &[Atom<'_>], columns: &[&AlignedColumn<'_>]) -> bool {
    a.iter()
        .zip(b)
        .zip(columns)
        .all(|((&l, &r), c)| c.pair.accepts(l, r))
}

fn compare_group(
    result: &mut Comparison,
    columns: &[&AlignedColumn<'_>],
    a: &[Vec<Atom<'_>>],
    b: &[Vec<Atom<'_>>],
    role: RowRole,
    subset: bool,
    budget: &mut usize,
) -> Option<()> {
    let exact = !columns.iter().any(|c| matches!(c.pair, Pair::RealMeasure));
    let singleton = a.len() == 1 && b.len() == 1;
    let mut compatible = None;
    let (ap, bp) = if (a.len() == b.len() || (subset && a.len() <= b.len()))
        && a.iter().zip(b).all(|(a, b)| row_matches(a, b, columns))
    {
        for (a, b) in a.iter().zip(b) {
            result.record(columns, a, b, Some(role));
        }
        return Some(());
    } else if singleton {
        (vec![None], vec![None])
    } else if exact {
        exact_pairs(a, b)
    } else {
        *budget = budget.checked_sub(
            a.len()
                .checked_mul(b.len())?
                .checked_mul(columns.len().max(1))?,
        )?;
        let edges: Vec<Vec<usize>> = a
            .iter()
            .map(|left| {
                b.iter()
                    .enumerate()
                    .filter(|(_, right)| row_matches(left, right, columns))
                    .map(|(i, _)| i)
                    .collect()
            })
            .collect();
        let pairs = matching(&edges, b.len(), budget)?;
        let mut right_compatible = vec![false; b.len()];
        for &j in edges.iter().flatten() {
            right_compatible[j] = true;
        }
        compatible = Some((
            edges
                .iter()
                .map(|edge| !edge.is_empty())
                .collect::<Vec<_>>(),
            right_compatible,
        ));
        pairs
    };
    let mut left = Vec::new();
    let mut right = Vec::new();
    for (i, (row, other)) in a.iter().zip(ap).enumerate() {
        if let Some(i) = other {
            result.record(columns, row, &b[i], Some(role));
        } else {
            left.push((
                row,
                compatible
                    .as_ref()
                    .map_or_else(|| b.binary_search(row).is_ok(), |(a, _)| a[i]),
            ));
        }
    }
    for (i, (row, other)) in b.iter().zip(bp).enumerate() {
        if other.is_none() {
            right.push((
                row,
                compatible
                    .as_ref()
                    .map_or_else(|| a.binary_search(row).is_ok(), |(_, b)| b[i]),
            ));
        }
    }
    if !left.is_empty() || (!subset && !right.is_empty()) {
        for &(_, duplicates) in left.iter().skip(right.len()) {
            result.classes.insert(if duplicates {
                G1Class::Multiplicity
            } else {
                G1Class::MissingRows
            });
        }
        if !subset {
            for &(_, duplicates) in right.iter().skip(left.len()) {
                result.classes.insert(if duplicates {
                    G1Class::Multiplicity
                } else {
                    G1Class::ExtraRows
                });
            }
        }
        for ((a, duplicated_a), (b, duplicated_b)) in left.into_iter().zip(right) {
            if duplicated_a && duplicated_b {
                result.classes.insert(G1Class::Multiplicity);
                result.record(columns, a, b, None);
                continue;
            }
            for ((column, &a), &b) in columns.iter().zip(a).zip(b) {
                if column.pair.normalize(a).is_none() || column.pair.normalize(b).is_none() {
                    result.classes.insert(G1Class::CellType);
                } else if !column.pair.accepts(a, b) {
                    result
                        .classes
                        .insert(if a == Atom::Null || b == Atom::Null {
                            G1Class::NullHandling
                        } else {
                            G1Class::MeasureValues
                        });
                }
            }
            result.record(columns, a, b, singleton.then_some(role));
        }
    }
    Some(())
}

type Partners = (Vec<Option<usize>>, Vec<Option<usize>>);

fn exact_pairs(a: &[Vec<Atom<'_>>], b: &[Vec<Atom<'_>>]) -> Partners {
    let (mut ap, mut bp) = (vec![None; a.len()], vec![None; b.len()]);
    let (mut i, mut j) = (0, 0);
    while let (Some(a), Some(b)) = (a.get(i), b.get(j)) {
        match a.cmp(b) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                ap[i] = Some(j);
                bp[j] = Some(i);
                i += 1;
                j += 1;
            }
        }
    }
    (ap, bp)
}

fn matching(edges: &[Vec<usize>], choices: usize, budget: &mut usize) -> Option<Partners> {
    let mut to_left = vec![None; choices];
    let mut to_right = vec![None; edges.len()];
    let mut visited = vec![None; choices];
    for start in 0..edges.len() {
        let mut pending = VecDeque::from([start]);
        let mut end = None;
        'search: while let Some(left) = pending.pop_front() {
            *budget = budget.checked_sub(edges[left].len())?;
            for &right in &edges[left] {
                if visited[right].is_some_and(|(round, _)| round == start) {
                    continue;
                }
                visited[right] = Some((start, left));
                if let Some(next) = to_left[right] {
                    pending.push_back(next);
                } else {
                    end = Some(right);
                    break 'search;
                }
            }
        }
        while let Some(right) = end {
            let (_, left) = visited[right]?;
            to_left[right] = Some(left);
            end = to_right[left].replace(right);
        }
    }
    Some((to_right, to_left))
}
