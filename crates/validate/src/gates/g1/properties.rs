//! Property tests on seeded synthetic tables, and the performance check.

use std::time::Instant;

use rfm_ir::gates::{
    CandidateColumn, CandidateTable, Cell, ColumnMapping, ColumnRule, G1Class, G1Report,
    GateOutcome, ValueType,
};
use rfm_ir::oracle::Column;

use super::{G1Options, OracleTable, compare_tables};

/// A small deterministic generator (SplitMix64), so tests need no dependency.
pub(super) struct SplitMix64(u64);

impl SplitMix64 {
    pub(super) const fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(super) const fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n` (`n > 0`).
    pub(super) fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next_u64() % u64::try_from(n).unwrap()).unwrap()
    }

    /// A number in `[0, 1)`.
    pub(super) fn unit(&mut self) -> f64 {
        f64::from(u32::try_from(self.next_u64() >> 40).unwrap()) / f64::from(1_u32 << 24)
    }

    pub(super) fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

/// The candidate cell for an oracle cell as a DAX result carries it: dates as midnight
/// date-times and whole numbers as reals.
pub(super) fn dax_like(cell: &Cell) -> Cell {
    match cell {
        Cell::Date { date } => Cell::date_time(format!("{date}T00:00:00")),
        #[allow(clippy::cast_precision_loss, reason = "test values are small")]
        Cell::Integer(value) => Cell::Real(*value as f64),
        other => other.clone(),
    }
}

/// A candidate table and identity mapping for an oracle table, rows as given.
pub(super) fn mirror(
    oracle: &OracleTable,
    rows: Vec<Vec<Cell>>,
) -> (CandidateTable, ColumnMapping) {
    let columns = oracle
        .columns
        .iter()
        .map(|column| CandidateColumn::new(format!("c{}", column.field_name)))
        .collect();
    let mapping = ColumnMapping::new(
        oracle
            .columns
            .iter()
            .map(|column| {
                ColumnRule::new(
                    column
                        .field_id
                        .clone()
                        .unwrap_or_else(|| column.field_name.clone()),
                    format!("c{}", column.field_name),
                )
            })
            .collect(),
    );
    (CandidateTable { columns, rows }, mapping)
}

fn column(name: &str, data_type: &str) -> Column {
    Column {
        field_name: name.to_owned(),
        field_id: Some(format!("[{name}]")),
        data_type: data_type.to_owned(),
    }
}

/// Shape of a synthetic table.
struct Spec {
    rows: usize,
    text_keys: usize,
    measures: usize,
    /// Distinct values per text key.
    cardinality: usize,
    /// Distinct values of each measure (a grid far wider than the tolerance).
    measure_values: usize,
}

/// A synthetic table: text keys, an integer key, a date key and real measures. Values sit on
/// a coarse grid, so rows equal within tolerance are identical.
fn synthetic(random: &mut SplitMix64, spec: &Spec) -> OracleTable {
    let mut columns: Vec<Column> = (0..spec.text_keys)
        .map(|i| column(&format!("k{i}"), "string"))
        .collect();
    columns.push(column("n", "int"));
    columns.push(column("d", "date"));
    columns.extend((0..spec.measures).map(|i| column(&format!("m{i}"), "float")));
    let rows = (0..spec.rows)
        .map(|_| {
            let mut row: Vec<Cell> = (0..spec.text_keys)
                .map(|_| Cell::text(format!("v{}", random.below(spec.cardinality))))
                .collect();
            row.push(Cell::Integer(i64::try_from(random.below(4)).unwrap()));
            row.push(Cell::date(format!("2024-01-{:02}", 1 + random.below(3))));
            row.extend((0..spec.measures).map(|_| {
                let step = random.below(spec.measure_values);
                if step == 0 {
                    Cell::Null
                } else {
                    Cell::Real(f64::from(u32::try_from(step).unwrap()) * 1.25 - 40.0)
                }
            }));
            row
        })
        .collect();
    OracleTable { columns, rows }
}

const SMALL: Spec = Spec {
    rows: 60,
    text_keys: 2,
    measures: 2,
    cardinality: 3,
    measure_values: 4,
};

fn shuffled_candidate(random: &mut SplitMix64, oracle: &OracleTable) -> Vec<Vec<Cell>> {
    let mut rows: Vec<Vec<Cell>> = oracle
        .rows
        .iter()
        .map(|row| row.iter().map(dax_like).collect())
        .collect();
    random.shuffle(&mut rows);
    rows
}

fn compare(oracle: &OracleTable, rows: Vec<Vec<Cell>>) -> G1Report {
    let (candidate, mapping) = mirror(oracle, rows);
    compare_tables(
        "default",
        "W",
        oracle,
        &candidate,
        &mapping,
        &G1Options::default(),
    )
}

fn first_measure(oracle: &OracleTable) -> usize {
    oracle
        .columns
        .iter()
        .position(|column| column.data_type == "float")
        .unwrap()
}

#[test]
fn any_permutation_of_the_rows_passes() {
    let mut random = SplitMix64::new(1);
    for _ in 0..50 {
        let oracle = synthetic(&mut random, &SMALL);
        let rows = shuffled_candidate(&mut random, &oracle);
        let report = compare(&oracle, rows);
        assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
        assert_eq!(report.rows.matched, Some(60));
    }
}

#[test]
fn a_perturbation_within_the_tolerance_passes_and_beyond_it_fails() {
    let mut random = SplitMix64::new(2);
    for _ in 0..50 {
        let oracle = synthetic(&mut random, &SMALL);
        let mut rows = shuffled_candidate(&mut random, &oracle);
        let column = first_measure(&oracle) + random.below(2);
        let Some(row) = (0..rows.len()).find(|&r| matches!(rows[r][column], Cell::Real(_))) else {
            continue;
        };
        let Cell::Real(value) = rows[row][column] else {
            unreachable!()
        };
        // Within: below the absolute tolerance (the relative one is then smaller still).
        let sign: f64 = if random.below(2) == 0 { 1.0 } else { -1.0 };
        rows[row][column] = Cell::Real(sign.mul_add(0.9e-9, value));
        assert_eq!(compare(&oracle, rows.clone()).outcome, GateOutcome::Pass);
        // Beyond both tolerances.
        let delta = 3e-9_f64.max(value.abs() * 3e-9);
        rows[row][column] = Cell::Real(sign.mul_add(delta, value));
        let report = compare(&oracle, rows);
        assert_eq!(report.outcome, GateOutcome::Fail);
        assert_eq!(report.classes, vec![G1Class::MeasureValues]);
        let diagnosis = report.diagnosis.unwrap();
        let measures = diagnosis.measure_values.unwrap();
        assert_eq!(measures.pairs, 1);
        assert_eq!(measures.columns.len(), 1);
        assert_eq!(measures.columns[0].differing_cells, 1);
        let found = measures.columns[0].max_absolute_difference.unwrap();
        assert!((found - delta).abs() < 1e-12, "{found} vs {delta}");
    }
}

/// The class a duplicated or dropped row must produce, from the oracle's rows.
fn expected_class(oracle: &OracleTable, row: usize, dropped: bool) -> G1Class {
    let target = &oracle.rows[row];
    let identical = oracle.rows.iter().filter(|other| *other == target).count();
    let key_width = first_measure(oracle);
    let same_key = oracle
        .rows
        .iter()
        .filter(|other| other[..key_width] == target[..key_width])
        .count();
    match (dropped, identical, same_key) {
        (false, _, _) => G1Class::Multiplicity,
        (true, 2.., _) => G1Class::Multiplicity,
        (true, 1, 1) => G1Class::MissingGroups,
        (true, _, _) => G1Class::MissingRows,
    }
}

#[test]
fn duplicating_or_dropping_a_row_fails_with_the_right_class() {
    let mut random = SplitMix64::new(3);
    let mut seen = std::collections::BTreeSet::new();
    for round in 0..120 {
        let oracle = synthetic(&mut random, &SMALL);
        let mut rows: Vec<Vec<Cell>> = oracle
            .rows
            .iter()
            .map(|row| row.iter().map(dax_like).collect())
            .collect();
        let row = random.below(rows.len());
        let dropped = round % 2 == 0;
        if dropped {
            rows.remove(row);
        } else {
            rows.push(rows[row].clone());
        }
        random.shuffle(&mut rows);
        let expected = expected_class(&oracle, row, dropped);
        seen.insert(expected);
        let report = compare(&oracle, rows);
        assert_eq!(report.outcome, GateOutcome::Fail);
        assert_eq!(
            report.classes,
            vec![G1Class::RowCount, expected]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>(),
            "round {round}"
        );
        let counts = report.rows;
        assert_eq!(counts.matched, Some(if dropped { 59 } else { 60 }));
        assert_eq!(counts.oracle_only, Some(u64::from(dropped)));
        assert_eq!(counts.candidate_only, Some(u64::from(!dropped)));
    }
    assert_eq!(
        seen.len(),
        3,
        "the generator must cover every class: {seen:?}"
    );
}

#[test]
fn the_report_is_identical_across_runs_and_row_orders() {
    let mut random = SplitMix64::new(4);
    for _ in 0..30 {
        let oracle = synthetic(&mut random, &SMALL);
        let mut rows = shuffled_candidate(&mut random, &oracle);
        for _ in 0..3 {
            let row = random.below(rows.len());
            let column = random.below(rows[row].len());
            rows[row][column] = Cell::text("changed");
        }
        rows.truncate(55);
        let first = serde_json::to_string(&compare(&oracle, rows.clone())).unwrap();
        assert_eq!(
            first,
            serde_json::to_string(&compare(&oracle, rows.clone())).unwrap()
        );
        random.shuffle(&mut rows);
        assert_eq!(
            first,
            serde_json::to_string(&compare(&oracle, rows)).unwrap()
        );
    }
}

/// One text key, two real measures, and rows packed closer than the tolerance, so that many
/// candidates accept each oracle row and taking the first acceptable one goes wrong.
fn dense(random: &mut SplitMix64, rows: usize, tolerance: f64) -> (OracleTable, Vec<Vec<Cell>>) {
    let columns = vec![
        column("k", "string"),
        column("x", "float"),
        column("y", "float"),
    ];
    let mut oracle_rows = Vec::new();
    let mut candidate_rows = Vec::new();
    for i in 0..rows {
        let x = f64::from(u32::try_from(i).unwrap()) * 0.45 * tolerance;
        let y = random.unit() * 4.0 * tolerance;
        oracle_rows.push(vec![Cell::text("g"), Cell::Real(x), Cell::Real(y)]);
        // Just under the tolerance from the partner, often just over from its neighbours.
        let dx = (random.unit() * 2.0 - 1.0) * 0.99 * tolerance;
        let dy = (random.unit() * 2.0 - 1.0) * 0.99 * tolerance;
        candidate_rows.push(vec![
            Cell::text("g"),
            Cell::Real(x + dx),
            Cell::Real(y + dy),
        ]);
    }
    random.shuffle(&mut candidate_rows);
    (
        OracleTable {
            columns,
            rows: oracle_rows,
        },
        candidate_rows,
    )
}

#[test]
fn adversarial_groups_where_greedy_fails_still_pass() {
    let mut random = SplitMix64::new(5);
    let mapping_tolerance = |random: &mut SplitMix64, rows: usize, budget: u64| {
        let (oracle, candidate_rows) = dense(random, rows, 1.0);
        let (candidate, mut mapping) = mirror(&oracle, candidate_rows);
        mapping.absolute_tolerance = Some(1.0);
        mapping.relative_tolerance = Some(0.0);
        let options = G1Options {
            matching_budget: budget,
            ..G1Options::default()
        };
        compare_tables("default", "W", &oracle, &candidate, &mapping, &options)
    };
    let mut greedy_failed = 0;
    for rows in [2, 3, 5, 8, 20, 200, 2_000] {
        for _ in 0..10 {
            let mut replay = SplitMix64::new(random.next_u64());
            let mut again = SplitMix64::new(replay.0);
            let report = mapping_tolerance(&mut replay, rows, 50_000_000);
            assert_eq!(
                report.outcome,
                GateOutcome::Pass,
                "{rows} rows: {report:#?}"
            );
            // Without a budget only the greedy pass runs: count the cases it could not settle.
            let greedy_only = mapping_tolerance(&mut again, rows, 0);
            if greedy_only.classes.contains(&G1Class::UnresolvedMatching) {
                greedy_failed += 1;
            }
        }
    }
    assert!(
        greedy_failed > 10,
        "the cases must defeat the greedy pass: {greedy_failed}"
    );
}

#[test]
fn reals_spaced_around_the_tolerance_match_exactly_in_one_column() {
    // Oracle i·0.999, candidate i·0.999 + 0.9995: each candidate is within tolerance of its
    // partner and of the next oracle row, so only the shifted pairing is perfect.
    let columns = vec![column("x", "float")];
    let oracle_rows: Vec<Vec<Cell>> = (0..1_000)
        .map(|i| vec![Cell::Real(f64::from(i) * 0.999)])
        .collect();
    let mut candidate_rows: Vec<Vec<Cell>> = (0..1_000)
        .map(|i| vec![Cell::Real(f64::from(i).mul_add(0.999, 0.9995))])
        .collect();
    let oracle = OracleTable {
        columns,
        rows: oracle_rows,
    };
    let mut random = SplitMix64::new(6);
    random.shuffle(&mut candidate_rows);
    let (candidate, mut mapping) = mirror(&oracle, candidate_rows.clone());
    mapping.absolute_tolerance = Some(1.0);
    let options = G1Options::default();
    let report = compare_tables("default", "W", &oracle, &candidate, &mapping, &options);
    assert_eq!(report.outcome, GateOutcome::Pass);
    // Just over: no pairing exists for the first oracle row.
    candidate_rows.iter_mut().for_each(|row| {
        let Cell::Real(value) = row[0] else {
            unreachable!()
        };
        row[0] = Cell::Real(value + 0.001);
    });
    let (candidate, _) = mirror(&oracle, candidate_rows);
    let report = compare_tables("default", "W", &oracle, &candidate, &mapping, &options);
    assert_eq!(report.outcome, GateOutcome::Fail);
}

const PERFORMANCE: Spec = Spec {
    rows: 200_000,
    text_keys: 3,
    measures: 3,
    cardinality: 40,
    measure_values: 1_000,
};

/// 200,000 rows by 8 columns (3 text keys, an integer key, a date key, 3 real measures). Run
/// with `cargo test --release -p rfm-validate g1_performance -- --ignored --nocapture`.
#[test]
#[ignore = "slow in debug builds; run in release to measure"]
fn g1_performance_on_200_000_rows_by_8_columns() {
    let mut random = SplitMix64::new(8);
    let oracle = synthetic(&mut random, &PERFORMANCE);
    let rows = shuffled_candidate(&mut random, &oracle);
    let (candidate, mapping) = mirror(&oracle, rows.clone());
    let options = G1Options::default();
    let start = Instant::now();
    let report = compare_tables("default", "W", &oracle, &candidate, &mapping, &options);
    let passing = start.elapsed();
    assert_eq!(report.outcome, GateOutcome::Pass);

    let mut rows = rows;
    let measure = first_measure(&oracle);
    for row in (0..rows.len()).step_by(200) {
        if let Cell::Real(value) = rows[row][measure] {
            rows[row][measure] = Cell::Real(value + 0.5);
        }
    }
    rows.truncate(199_000);
    let (candidate, _) = mirror(&oracle, rows);
    let start = Instant::now();
    let report = compare_tables("default", "W", &oracle, &candidate, &mapping, &options);
    let failing = start.elapsed();
    assert_eq!(report.outcome, GateOutcome::Fail);
    println!(
        "G1 on 200000 x 8: pass in {:.3} s, fail with diagnosis in {:.3} s",
        passing.as_secs_f64(),
        failing.as_secs_f64()
    );
    assert!(passing.as_secs() < 10 && failing.as_secs() < 10);
}

#[test]
fn typed_candidate_columns_are_accepted() {
    let oracle = synthetic(&mut SplitMix64::new(9), &SMALL);
    let rows = shuffled_candidate(&mut SplitMix64::new(10), &oracle);
    let (mut candidate, mapping) = mirror(&oracle, rows);
    for (column, oracle_column) in candidate.columns.iter_mut().zip(&oracle.columns) {
        column.value_type = match oracle_column.data_type.as_str() {
            "string" => Some(ValueType::Text),
            "int" | "float" => Some(ValueType::Real),
            _ => Some(ValueType::DateTime),
        };
    }
    let report = compare_tables(
        "default",
        "W",
        &oracle,
        &candidate,
        &mapping,
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
}
