use std::cell::RefCell;
use std::io::Write as _;
use std::time::Instant;

use rfm_testkit::access::bundle;

use super::super::super::{ValueType, open};
use super::super::plan;
use super::*;
use crate::number::parse_integer;

thread_local! {
    static SHORTEN_EVALUATOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn shorten_evaluator(run: impl FnOnce()) {
    SHORTEN_EVALUATOR.with(|active| {
        assert!(!active.replace(true));
        run();
        active.set(false);
    });
}

pub(super) fn apply_evaluator_fault(work: &mut EvalWork) {
    if SHORTEN_EVALUATOR.get() {
        work.step_limit = work.step_limit.map(|n| n - 1);
    }
}
thread_local! {
    static LOCAL_CAPS: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
    static PREFLIGHT_RESULT: RefCell<Option<Vec<(u64, u64)>>> = const { RefCell::new(None) };
    static PREFLIGHT_READS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

pub(in super::super) fn with_preflight_reads<T>(bytes: u64, run: impl FnOnce() -> T) -> T {
    assert!(PREFLIGHT_READS.replace(Some(bytes)).is_none());
    let result = run();
    PREFLIGHT_READS.set(None);
    result
}

pub(in super::super) fn limit_preflight_reads(pool: &mut JoinPool) {
    if let Some(bytes) = PREFLIGHT_READS.get() {
        pool.read = PREFLIGHT_BYTES - bytes;
    }
}

pub(super) fn local_caps(bytes: u64, steps: u64) -> (u64, u64) {
    LOCAL_CAPS.get().unwrap_or((bytes, steps))
}

pub(super) fn capture_preflight(r: &Reservation) {
    PREFLIGHT_RESULT.with_borrow_mut(|results| {
        if let Some(results) = results {
            let bytes = r.columns.values().sum::<u64>()
                + r.bag_bytes
                + r.eval.scratch as u64
                + DECODE_BYTES;
            results.push((bytes, r.eval.steps));
        }
    });
}

thread_local! {
    static PROOF_COLUMNS: RefCell<Option<ColumnCharges>> = const { RefCell::new(None) };
}

pub(super) fn inspect_proof(rows: &BTreeMap<TableId, StagedRows>) {
    PROOF_COLUMNS.with_borrow_mut(|capture| {
        if let Some(charges) = capture {
            for (&table, staged) in rows {
                for (&field, &bytes) in staged.fields.iter().zip(&staged.charged) {
                    charges.insert((table, field), bytes);
                }
            }
        }
    });
}

pub(super) fn proof_columns<T>(run: impl FnOnce() -> T) -> (T, ColumnCharges) {
    PROOF_COLUMNS.replace(Some(BTreeMap::new()));
    let result = run();
    (result, PROOF_COLUMNS.take().unwrap())
}

fn two_columns() -> StagedRows {
    StagedRows {
        fields: BTreeSet::from([1, 3]),
        ..StagedRows::default()
    }
}

#[test]
fn column_slot_charge_precedes_allocation() {
    let mut stage = two_columns();
    let budget = ReadBudget::new(191, u64::MAX);
    assert!(stage.allocate(3, &budget).is_err());
    assert!(
        stage.columns.is_empty(),
        "refused slots must not be allocated"
    );
}

#[test]
fn exact_column_budget_counts_slots_and_owned_blocks() {
    let mut stage = two_columns();
    let budget = ReadBudget::new(192, u64::MAX);
    stage.allocate(3, &budget).unwrap();
    assert_eq!(budget.used().bytes, 192, "all column slots are charged");
    let slots_and_values = ReadBudget::new(32 + 48 + 528, u64::MAX);
    for (a, b) in [
        (text(""), Cell::Null),
        (Cell::Null, Cell::Text(vec![0; 16])),
        (Cell::Text(vec![0; 255]), Cell::Null),
    ] {
        let row = [Cell::Null, a, Cell::Null, b];
        stage.push(&row, &slots_and_values).unwrap();
    }
    assert_eq!(
        slots_and_values.used().bytes,
        608,
        "heap blocks count UTF-16 bytes and no backing block for NULL"
    );
}

#[test]
fn released_join_bag_leaves_one_table_probes_local() {
    let oracle = open(bundle("query-join-tree").dir()).unwrap().oracle;
    let [a, b] = [oracle.queries[0].id, oracle.queries[1].id];
    let budget = ReadBudget::new(u64::MAX, u64::MAX);
    let mut bags = QueryBags::default();
    bags.joined.insert(a, empty_join_bag(bag_bytes(1)));
    bags.add(a, [&text("1")], Side::Expected, &budget).unwrap();
    bags.add(a, [&text("2")], Side::Actual, &budget).unwrap();
    let (a_bag, reserved) = bags.joined.remove(&a).unwrap();
    assert_eq!(a_bag.len(), 2);
    assert_eq!(reserved.used().bytes, bag_bytes(1));
    let steps = budget.used().steps;
    bags.add(b, [&text("3")], Side::Expected, &budget).unwrap();
    assert_eq!(
        budget.used().steps - steps,
        2,
        "released join hashes do not charge the one-table bag"
    );

    let limit = bag_bytes(1) - 1;
    bags.joined.insert(a, empty_join_bag(limit));
    bags.add(a, [&text("1")], Side::Expected, &budget).unwrap();
    let result = bags.add(a, [&text("2")], Side::Actual, &budget);
    assert!(
        matches!(
            result,
            Err(Error::Bundle(BundleError::Budget(
                rfm_bounded::budget::Spent::Bytes { limit: found }
            ))) if found == limit
        ),
        "bag cap one byte short must refuse the second entry: {result:?}"
    );
}

fn empty_join_bag(limit: u64) -> (Bag, ReadBudget) {
    (Bag::new(), ReadBudget::new(limit, u64::MAX))
}

#[test]
fn join_bag_does_not_spend_the_one_table_budget() {
    let oracle = open(bundle("query-join-tree").dir()).unwrap().oracle;
    let id = oracle.queries[0].id;
    let budget = ReadBudget::new(u64::MAX, 1);
    let mut bags = QueryBags::default();
    bags.joined.insert(id, empty_join_bag(bag_bytes(1)));
    bags.add(id, [&text("1")], Side::Expected, &budget).unwrap();
    let (bag, cap) = &bags.joined[&id];
    assert!(
        bag.len() == 1 && cap.used().bytes > 0 && budget.used().steps == 0,
        "joined rows spend their reserved bytes, not the one-table budget"
    );
}

#[test]
fn one_table_probe_counts_only_its_own_entries() {
    let oracle = open(bundle("query-join-tree").dir()).unwrap().oracle;
    let [a, b, c] = std::array::from_fn(|i| oracle.queries[i].id);
    let mut bags = QueryBags::default();
    for id in [a, b] {
        bags.joined.insert(id, empty_join_bag(bag_bytes(2)));
    }
    let setup = ReadBudget::new(u64::MAX, u64::MAX);
    for id in [a, b, c] {
        bags.add(id, [&text("same")], Side::Expected, &setup)
            .unwrap();
    }
    bags.add(a, [&text("different")], Side::Expected, &setup)
        .unwrap();
    assert_eq!(
        [
            bags.joined[&a].0.len(),
            bags.joined[&b].0.len(),
            bags.single.len()
        ],
        [2, 1, 1]
    );
    let exact = ReadBudget::new(u64::MAX, 3);
    let result = bags.add(c, [&text("same")], Side::Actual, &exact);
    assert!(result.is_ok(), "own entry fits three steps: {result:?}");
    assert_eq!(exact.used().steps, 3);
    let short = ReadBudget::new(u64::MAX, 2);
    let result = bags.add(c, [&text("same")], Side::Actual, &short);
    assert!(
        matches!(
            result,
            Err(Error::Bundle(BundleError::Budget(
                rfm_bounded::budget::Spent::Steps { limit: 2 }
            )))
        ),
        "two steps cannot pay for the own-entry probe: {result:?}"
    );
}

#[test]
fn rejected_preflight_keeps_spent_steps_and_reads_not_reservations() {
    use super::super::super::inspect;
    use super::super::{ReadBoundary, plan, write_project_with};
    use PreflightFailure::Limit;

    let source = bundle("query-join-tree");
    let inspected = inspect(source.dir()).unwrap();
    let plans = plan::plan(&inspected.bundle.oracle);
    let scratch = rfm_testkit::Fixture::new("sentinel", b"");
    let report = write_project_with(
        source.dir(),
        &scratch.dir().join("project"),
        |boundary, staged| {
            if boundary != ReadBoundary::Queries {
                return;
            }
            let spool = staged.parent().unwrap();
            let views = query::admit_at(
                &inspected.bundle,
                &plans,
                &bundle_budget(source.dir()),
                spool,
            )
            .0;
            let view = &views[&inspected.bundle.oracle.queries[1].id];
            let join = view.join.as_ref().unwrap();
            let reservation = join.reservation.as_ref().unwrap();
            let count = view.query.result.as_ref().unwrap().count;
            let sources = view_plans(view, &plans);
            let staged_bytes: u64 = join
                .tables
                .iter()
                .map(|t| fs::metadata(spool.join(t.to_string())).unwrap().len())
                .sum();
            let bytes = reservation.columns.values().sum::<u64>()
                + reservation.bag_bytes
                + reservation.eval.scratch as u64
                + DECODE_BYTES;
            let run = |pool: &mut JoinPool| preflight(join, &sources, spool, count, pool);
            let mut exact = JoinPool {
                bytes: SHARED_BYTES - bytes,
                read: PREFLIGHT_BYTES - staged_bytes,
                steps: SHARED_STEPS - reservation.eval.steps,
                ..JoinPool::default()
            };
            assert!(
                matches!(run(&mut exact), Ok(Some(_))),
                "all shared limits fit exactly"
            );
            assert_eq!((exact.steps, exact.read), (SHARED_STEPS, PREFLIGHT_BYTES));

            let mut held = JoinPool {
                columns: reservation.columns.clone(),
                scratch: reservation.eval.scratch as u64,
                bytes: SHARED_BYTES
                    - reservation.bag_bytes
                    - reservation.eval.scratch as u64
                    - DECODE_BYTES,
                ..JoinPool::default()
            };
            assert!(
                matches!(run(&mut held), Ok(Some(_))),
                "columns already held are not charged again"
            );

            let mut short = JoinPool {
                steps: SHARED_STEPS - reservation.eval.steps + 1,
                ..JoinPool::default()
            };
            assert!(
                matches!(run(&mut short), Err(Limit("joinShared"))),
                "one fewer shared step refuses alone"
            );
            assert!(
                short.steps < SHARED_STEPS
                    && short.steps > SHARED_STEPS - reservation.eval.steps + 1,
                "spent steps remain, but the rejected charge does not"
            );
            assert_eq!(short.read, staged_bytes);
            assert!(short.columns.is_empty() && short.bytes == 0 && short.scratch == 0);

            let mut size = JoinPool {
                bytes: SHARED_BYTES - bytes + 1,
                ..JoinPool::default()
            };
            assert!(
                matches!(run(&mut size), Err(Limit("joinShared"))),
                "one fewer shared byte refuses alone"
            );
            assert_eq!(
                (size.steps, size.read),
                (reservation.eval.steps, staged_bytes)
            );
            assert!(
                size.columns.is_empty()
                    && size.bytes == SHARED_BYTES - bytes + 1
                    && size.scratch == 0
            );

            let mut read = JoinPool {
                read: PREFLIGHT_BYTES - staged_bytes + 1,
                ..JoinPool::default()
            };
            assert!(
                matches!(run(&mut read), Err(Limit("joinShared"))),
                "one fewer staged byte refuses alone"
            );
            let last = fs::metadata(spool.join(join.tables.last().unwrap().to_string()))
                .unwrap()
                .len();
            assert_eq!(read.read, PREFLIGHT_BYTES + 1 - last);
            assert!(read.columns.is_empty() && read.steps == 0);

            let mut mismatch = JoinPool::default();
            assert!(matches!(
                preflight(join, &sources, spool, count + 1, &mut mismatch),
                Ok(None)
            ));
            assert_eq!(
                (mismatch.steps, mismatch.read),
                (reservation.eval.steps, staged_bytes)
            );
            assert!(mismatch.columns.is_empty() && mismatch.bytes == 0 && mismatch.scratch == 0);
        },
    )
    .unwrap();
    assert!(report.published && !report.query_proof_failed());
}

#[test]
fn local_size_and_step_caps_exact_fit_and_one_short_through_proof() {
    use super::super::write_project;

    let source = bundle("query-join-tree");
    let out = rfm_testkit::Fixture::new("sentinel", b"");
    PREFLIGHT_RESULT.replace(Some(Vec::new()));
    let baseline = write_project(source.dir(), out.dir().join("baseline")).unwrap();
    assert!(baseline.published && !baseline.query_proof_failed());
    let receipts = PREFLIGHT_RESULT.take().unwrap();
    let bytes = receipts.iter().map(|r| r.0).max().unwrap();
    let steps = receipts.iter().map(|r| r.1).max().unwrap();
    let run = |slug, caps| {
        LOCAL_CAPS.replace(Some(caps));
        let report = write_project(source.dir(), out.dir().join(slug));
        LOCAL_CAPS.set(None);
        report.unwrap()
    };
    let query_states = |r: super::super::Report| {
        r.queries
            .into_iter()
            .filter(|q| q.live.is_some())
            .map(|q| q.id)
            .collect::<BTreeSet<_>>()
    };
    let baseline = query_states(baseline);
    assert!(!baseline.is_empty());
    let exact = run("local-exact", (bytes, steps));
    assert!(exact.published && !exact.query_proof_failed());
    assert_eq!(query_states(exact), baseline, "local exact fit proves");
    for (slug, caps) in [
        ("local-bytes-short", (bytes - 1, steps)),
        ("local-steps-short", (bytes, steps - 1)),
    ] {
        let short = run(slug, caps);
        assert!(short.published && !short.query_proof_failed());
        let lost: BTreeSet<_> = short
            .queries
            .iter()
            .filter(|q| q.reasons.iter().any(|issue| issue.cause == "joinSize"))
            .map(|q| q.id)
            .collect();
        assert!(!lost.is_empty(), "local one-short must refuse: {slug}");
        assert_eq!(
            query_states(short),
            &baseline - &lost,
            "only the join that crossed the local cap is withheld"
        );
    }
}

fn text(value: &str) -> Cell {
    Cell::Text(value.encode_utf16().collect())
}

fn units(cell: &Cell) -> u64 {
    (9 + cell_bytes(cell)).div_ceil(64) as u64
}

#[derive(Clone, Copy)]
struct Trial<'a> {
    rows: usize,
    tables: usize,
    projected: usize,
    kind: &'a str,
}

impl Trial<'_> {
    fn duplicate(self) -> bool {
        matches!(self.kind, "balanced" | "duplicate" | "disjoint")
    }

    fn left_width(self) -> usize {
        if self.kind == "balanced" {
            self.projected / 2
        } else {
            1
        }
    }

    fn has_key(self, n: usize) -> bool {
        self.duplicate() || self.kind == "complete" || !n.is_multiple_of(97)
    }

    fn row(self, table: usize, n: usize, expected: bool) -> Row {
        let key = if !self.has_key(n) {
            Cell::Null
        } else {
            let key = if self.duplicate() {
                1
            } else if self.kind == "sparse" && table > 0 && n >= 1011 {
                n + self.rows
            } else {
                n
            };
            text(&key.to_string())
        };
        let offset = usize::from(self.kind == "disjoint" && expected && table == 0) * self.rows;
        std::iter::once(key)
            .chain((1..=self.projected - self.left_width()).map(|p| {
                if self.kind == "long" {
                    let mut value: Vec<_> = format!("{table}:{p}:{n}").encode_utf16().collect();
                    value.resize(255, u16::from(b'x'));
                    Cell::Text(value)
                } else if p == 1 {
                    text(&(table * 10_000_000 + n + offset).to_string())
                } else {
                    text(&format!("{:06}", (n + 11 * table + p) % 1_000_000))
                }
            }))
            .collect()
    }

    fn matches(self) -> usize {
        if self.duplicate() {
            self.rows * self.rows
        } else if self.kind == "sparse" {
            1_000
        } else {
            (0..self.rows).filter(|&n| self.has_key(n)).count()
        }
    }
}

fn checkpoint(label: &str) {
    println!("PHASE {label}");
    std::io::stdout().flush().unwrap();
    assert_ne!(std::io::stdin().read_line(&mut String::new()).unwrap(), 0);
}

#[test]
#[ignore = "local generated scale trial; uses unbounded shapes for measurement only"]
fn measure_accounting_ii_a2() {
    let case = std::env::var("RFM_MEASURE_JOIN_II_A2").unwrap();
    if case == "empty" {
        checkpoint("empty");
        println!("MEASURE empty");
        return;
    }
    let dimensions: Vec<_> = case.split(',').collect();
    let [rows, tables, projected, kind] = dimensions[..] else {
        panic!("expected rows,tables,projected,shape");
    };
    let trial = Trial {
        rows: parse_integer(rows).unwrap(),
        tables: parse_integer(tables).unwrap(),
        projected: parse_integer(projected).unwrap(),
        kind,
    };
    let source = bundle("query-join-tree");
    let mut oracle = open(source.dir()).unwrap().oracle;
    checkpoint("setup");
    if let Some(length) = kind.strip_prefix("control") {
        let length: usize = parse_integer(length).unwrap();
        let cap = ReadBudget::new(u64::MAX, u64::MAX);
        let mut row = vec![Cell::Text(vec![u16::from(b'x'); length]); 11];
        let mut held = Vec::new();
        for _ in 0..trial.tables {
            let mut columns = StagedRows {
                fields: (0..row.len()).collect(),
                ..StagedRows::default()
            };
            columns.allocate(trial.rows as u64, &cap).unwrap();
            for n in 0..trial.rows {
                row[0] = if trial.has_key(n) {
                    text(&n.to_string())
                } else {
                    Cell::Null
                };
                columns.push(&row, &cap).unwrap();
            }
            held.push(columns);
        }
        checkpoint("input");
        println!("MEASURE control charge={}", cap.used().bytes);
        std::hint::black_box(held);
        return;
    }
    let start = Instant::now();
    for table in &mut oracle.tables[..trial.tables] {
        table.rows.as_mut().unwrap().count = trial.rows as u64;
        let field = table.fields.iter().find(|f| f.in_row).unwrap().clone();
        table.fields = (0..=trial.projected - trial.left_width())
            .map(|column| {
                let mut field = field.clone();
                field.name = format!("C{column}");
                field.required = false;
                let width = if trial.kind == "long" { 255 } else { 6 };
                (field.value_type, field.type_code, field.size) =
                    if column < 2 && !(column == 1 && trial.kind == "long") {
                        (Some(ValueType::LongInteger), 4, 4)
                    } else {
                        (Some(ValueType::Text), 10, width)
                    };
                field
            })
            .collect();
    }
    let plans = plan::plan(&oracle);
    let plans: Vec<_> = oracle.tables[..trial.tables]
        .iter()
        .map(|t| &plans[&t.id])
        .collect();
    let mut join = query::Join {
        tables: plans.iter().map(|p| p.table.id).collect(),
        edges: (1..trial.tables).map(|t| [(0, 0), (t, 0)]).collect(),
        slots: (1..=trial.left_width())
            .map(|i| (0, i))
            .chain((1..=trial.projected - trial.left_width()).map(|i| (trial.tables - 1, i)))
            .collect(),
        reservation: None,
    };
    let load = |join: &query::Join, cap: &ReadBudget| -> Vec<_> {
        selections(join, &plans)
            .into_iter()
            .enumerate()
            .map(|(t, fields)| {
                let mut columns = StagedRows {
                    fields,
                    ..StagedRows::default()
                };
                columns.allocate(trial.rows as u64, cap).unwrap();
                for r in 0..trial.rows {
                    let n = (r + trial.rows / 3 * t) % trial.rows;
                    let row = trial.row(t, n, false);
                    columns.push(&row, cap).unwrap();
                }
                columns
            })
            .collect()
    };
    let count = trial.matches() as u64;
    let unlimited = || ReadBudget::new(u64::MAX, u64::MAX);
    let pre_cap = unlimited();
    let pre = load(&join, &pre_cap);
    checkpoint("input");
    let mut pre_work = EvalWork::default();
    let mut pre_hashes = 0;
    assert!(
        evaluate_indexed(
            &join,
            &plans,
            &pre.iter().collect::<Vec<_>>(),
            count,
            (usize::MAX, u64::MAX),
            &mut pre_work,
            |_, cells| {
                pre_hashes += cells.iter().map(|c| units(c)).sum::<u64>();
                Ok(())
            },
        )
        .unwrap()
    );
    checkpoint("preflight");
    drop(pre);
    checkpoint("released");

    let id = oracle.queries[0].id;
    let bag_charge = bag_bytes(count);
    let mut bags = QueryBags::default();
    bags.joined.insert(id, empty_join_bag(bag_charge));
    let bag_budget = unlimited();
    let mut expected_hashes = 0;
    for n in (0..trial.rows).filter(|&n| trial.has_key(n) && (trial.kind != "sparse" || n < 1011)) {
        let a = trial.row(0, n, true);
        for r in if trial.duplicate() {
            0..trial.rows
        } else {
            n..n + 1
        } {
            let b = trial.row(trial.tables - 1, r, true);
            let row = a[1..=trial.left_width()].iter().chain(b[1..].iter());
            expected_hashes += row.clone().map(units).sum::<u64>();
            bags.add(id, row, Side::Expected, &bag_budget).unwrap();
        }
    }
    checkpoint("expected");
    let column_charge = pre_cap.used().bytes;
    let cache_cap = ReadBudget::new(column_charge, u64::MAX);
    let scratch = pre_work.scratch;
    join.reservation = Some(Reservation {
        eval: pre_work,
        ..Reservation::default()
    });
    let cache = load(&join, &cache_cap);
    checkpoint("handoff");
    let mut actual_work = EvalWork {
        step_limit: Some(join.reservation.as_ref().unwrap().eval.steps),
        ..EvalWork::default()
    };
    let mut actual_hashes = 0;
    assert!(
        evaluate_indexed(
            &join,
            &plans,
            &cache.iter().collect::<Vec<_>>(),
            count,
            (scratch, u64::MAX),
            &mut actual_work,
            |_, cells| {
                actual_hashes += cells.iter().map(|c| units(c)).sum::<u64>();
                bags.add(id, cells.iter().copied(), Side::Actual, &bag_budget)
            },
        )
        .unwrap()
    );
    assert_eq!(actual_work.scratch, scratch);
    assert_eq!(actual_hashes, pre_hashes);
    assert_eq!(cache_cap.used().bytes, column_charge);
    let (bag, cap) = &bags.joined[&id];
    if trial.kind == "disjoint" {
        assert_eq!(bag.len() as u64, 2 * count);
        assert!(bag.values().all(|n| n.expected != n.actual));
        assert_eq!(cap.used().bytes, bag_charge);
    } else {
        assert_eq!(bag.len() as u64, count);
        assert!(bag.values().all(|n| n.expected == 1 && n.actual == 1));
    }
    let eval_steps = join.reservation.as_ref().unwrap().eval.steps;
    let entries = 2 * count;
    let bag_steps = entries * (2 + entries.min(16 * u64::from(entries.ilog2() + 1)))
        + expected_hashes
        + actual_hashes;
    assert_eq!(actual_work.steps, eval_steps);
    let scratch = scratch as u64 + 65_536;
    let elapsed = start.elapsed().as_secs_f64();
    checkpoint("compared");
    println!(
        "MEASURE matches={count} evaluator={eval_steps} bag_steps={bag_steps} columns={column_charge} scratch={scratch} bag={bag_charge} total={} elapsed={elapsed:.5}",
        column_charge + scratch + bag_charge
    );
}
