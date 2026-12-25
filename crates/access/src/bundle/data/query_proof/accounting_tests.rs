use std::cell::{Cell as Counter, RefCell};
use std::io::Write as _;
use std::time::Instant;

use rfm_testkit::access::bundle;

use super::super::super::{ValueType, open};
use super::super::plan;
use super::*;
use crate::number::parse_integer;

thread_local! {
    static PROOF_COLUMNS: RefCell<Option<ColumnCharges>> = const { RefCell::new(None) };
    static EVAL_STEPS: Counter<u64> = const { Counter::new(0) };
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
        stage.push(&row, row_cost(&row), &slots_and_values).unwrap();
    }
    assert_eq!(
        slots_and_values.used().bytes,
        608,
        "heap blocks count UTF-16 bytes and no backing block for NULL"
    );
}

#[test]
fn released_join_bag_preserves_logical_probes() {
    let oracle = open(bundle("query-join-tree").dir()).unwrap().oracle;
    let [a, b] = [oracle.queries[0].id, oracle.queries[1].id];
    let budget = ReadBudget::new(u64::MAX, u64::MAX);
    let mut bags = QueryBags::default();
    bags.joined
        .insert(a, (Bag::new(), ReadBudget::new(bag_bytes(1), u64::MAX)));
    bags.add(a, [&text("1")], Side::Expected, &budget).unwrap();
    bags.add(a, [&text("2")], Side::Actual, &budget).unwrap();
    let (a_bag, reserved) = bags.joined.remove(&a).unwrap();
    assert_eq!(a_bag.len(), 2);
    assert_eq!(reserved.used().bytes, bag_bytes(1));
    let steps = budget.used().steps;
    bags.add(b, [&text("3")], Side::Expected, &budget).unwrap();
    assert_eq!(
        budget.used().steps - steps,
        4,
        "two logically retained hashes still cost two probes"
    );

    let limit = bag_bytes(1) - 1;
    bags.joined
        .insert(a, (Bag::new(), ReadBudget::new(limit, u64::MAX)));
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

pub(super) fn sort(entries: usize) {
    let levels = entries
        .saturating_sub(1)
        .checked_ilog2()
        .map_or(0, |n| n + 1);
    EVAL_STEPS.set(EVAL_STEPS.get() + entries as u64 * (1 + 8 * u64::from(levels)));
}

pub(super) fn search(entries: usize) {
    let bits = entries.checked_ilog2().map_or(0, |n| n + 1);
    EVAL_STEPS.set(EVAL_STEPS.get() + 2 * u64::from(bits));
}

pub(super) fn matched() {
    EVAL_STEPS.set(EVAL_STEPS.get() + 1);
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
        matches!(self.kind, "duplicate" | "disjoint")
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
            .chain((1..self.projected).map(|p| {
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
#[ignore = "local generated scale trial; bypasses the legacy pair cap in the test build only"]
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
    let start = Instant::now();
    for table in &mut oracle.tables[..trial.tables] {
        table.rows.as_mut().unwrap().count = trial.rows as u64;
        let field = table.fields.iter().find(|f| f.in_row).unwrap().clone();
        table.fields = (0..trial.projected)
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
        slots: std::iter::once((0, 1))
            .chain((1..trial.projected).map(|i| (trial.tables - 1, i)))
            .collect(),
        extended: true,
        count_mismatch: false,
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
                    columns.push(&row, row_cost(&row), cap).unwrap();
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
    let mut scratch = 0;
    let mut pre_hashes = 0;
    EVAL_STEPS.set(0);
    assert!(
        evaluate_indexed::<true>(
            &join,
            &plans,
            &pre.iter().collect::<Vec<_>>(),
            count,
            &unlimited(),
            &mut scratch,
            |_, cells| {
                pre_hashes += cells.iter().map(|c| units(c)).sum::<u64>();
                Ok(())
            },
        )
        .unwrap()
    );
    let indexed = EVAL_STEPS.get();
    checkpoint("preflight");
    drop(pre);
    checkpoint("released");

    let id = oracle.queries[0].id;
    let bag_charge = bag_bytes(count);
    let mut bags = QueryBags::default();
    bags.joined
        .insert(id, (Bag::new(), ReadBudget::new(bag_charge, u64::MAX)));
    let old_bag_meter = unlimited();
    let mut expected_hashes = 0;
    for n in (0..trial.rows).filter(|&n| trial.has_key(n) && (trial.kind != "sparse" || n < 1011)) {
        let a = trial.row(0, n, true);
        for r in if trial.duplicate() {
            0..trial.rows
        } else {
            n..n + 1
        } {
            let b = trial.row(trial.tables - 1, r, true);
            let row = std::iter::once(&a[1]).chain(b[1..].iter());
            expected_hashes += row.clone().map(units).sum::<u64>();
            bags.add(id, row, Side::Expected, &old_bag_meter).unwrap();
        }
    }
    checkpoint("expected");
    let column_charge = pre_cap.used().bytes;
    let cache_cap = ReadBudget::new(column_charge, u64::MAX);
    join.reservation = Some(Reservation {
        scratch,
        ..Reservation::default()
    });
    let cache = load(&join, &cache_cap);
    checkpoint("handoff");
    let mut measured_scratch = 0;
    let mut actual_hashes = 0;
    EVAL_STEPS.set(0);
    assert!(
        evaluate_indexed::<true>(
            &join,
            &plans,
            &cache.iter().collect::<Vec<_>>(),
            count,
            &unlimited(),
            &mut measured_scratch,
            |_, cells| {
                actual_hashes += cells.iter().map(|c| units(c)).sum::<u64>();
                bags.add(id, cells.iter().copied(), Side::Actual, &old_bag_meter)
            },
        )
        .unwrap()
    );
    assert_eq!(measured_scratch, scratch);
    assert_eq!(actual_hashes, pre_hashes);
    assert_eq!(EVAL_STEPS.get(), indexed);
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
    let decode = cache
        .iter()
        .map(|col| col.len as u64 + col.columns.iter().flatten().map(units).sum::<u64>())
        .sum::<u64>();
    let eval_steps = decode + indexed + count * trial.projected as u64 + actual_hashes;
    let entries = 2 * count;
    let bag_steps = entries * (2 + entries.min(16 * u64::from(entries.ilog2() + 1)))
        + expected_hashes
        + actual_hashes;
    let scratch = scratch as u64 + 65_536;
    let elapsed = start.elapsed().as_secs_f64();
    checkpoint("compared");
    println!(
        "MEASURE matches={count} evaluator={eval_steps} bag_steps={bag_steps} columns={column_charge} scratch={scratch} bag={bag_charge} total={} elapsed={elapsed:.5}",
        column_charge + scratch + bag_charge
    );
}
