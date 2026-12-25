use super::super::super::open;
use super::super::plan;
use super::*;
use rfm_testkit::access::bundle;

// The evaluator at 56ba61bb, with the physical identity exposed to the test.
fn evaluate_nested(
    join: &query::Join,
    plans: &[&TablePlan<'_>],
    rows: &[&[Row]],
    count: u64,
    budget: &ReadBudget,
    mut add: impl FnMut([usize; 5], &[&Cell]) -> Result<(), Error>,
) -> Result<bool, Error> {
    let slot = |s: usize, i: usize| {
        plans[s].table.fields[..i]
            .iter()
            .filter(|f| f.in_row)
            .count()
    };
    let slots: Vec<_> = join.slots.iter().map(|&(s, i)| (s, slot(s, i))).collect();
    for (plan, rows) in plans.iter().zip(rows) {
        if plan
            .table
            .rows
            .as_ref()
            .is_none_or(|r| r.count != rows.len() as u64)
        {
            return Ok(false);
        }
        if join.extended {
            budget
                .charge(rows.iter().map(|row| row_cost(row)).sum())
                .map_err(BundleError::from)?;
        }
    }
    budget
        .charge((rows[0].len() * size_of::<[usize; 5]>()) as u64)
        .map_err(BundleError::from)?;
    let mut left: Vec<_> = (0..rows[0].len()).map(|i| [i, 0, 0, 0, 0]).collect();
    let mut line = Vec::new();
    for (n, &[(a, i), (b, j)]) in join.edges.iter().enumerate() {
        let candidate = left.len() * rows[b].len();
        if candidate > 4096 {
            return Err(
                BundleError::Budget(rfm_bounded::budget::Spent::Steps { limit: 4096 }).into(),
            );
        }
        budget
            .step(128 * candidate as u64)
            .map_err(BundleError::from)?;
        let (i, j) = (slot(a, i), slot(b, j));
        let final_edge = n + 1 == join.edges.len();
        let mut next = Vec::new();
        let mut hits = 0;
        for identity in &left {
            let key = &rows[a][identity[a]][i];
            if *key == Cell::Null {
                continue;
            }
            for (r, row) in rows[b].iter().enumerate() {
                if key != &row[j] {
                    continue;
                }
                let mut occurrence = *identity;
                occurrence[b] = r;
                if final_edge {
                    if hits == count {
                        return Ok(false);
                    }
                    hits += 1;
                    line.clear();
                    line.extend(slots.iter().map(|&(s, i)| &rows[s][occurrence[s]][i]));
                    budget
                        .step(line.iter().map(|c| 64 + cell_bytes(c) as u64).sum())
                        .map_err(BundleError::from)?;
                    add(occurrence, &line)?;
                } else {
                    budget.record::<[usize; 5]>().map_err(BundleError::from)?;
                    next.push(occurrence);
                }
            }
        }
        if final_edge {
            return Ok(hits == count);
        }
        left = next;
    }
    Ok(false)
}

fn integer(value: i32) -> Cell {
    Cell::Text(value.to_string().encode_utf16().collect())
}

#[derive(Debug, PartialEq, Eq)]
struct Run {
    matched: Result<bool, String>,
    output: Vec<([usize; 5], Row)>,
    bytes: u64,
    steps: u64,
    pair_limit: bool,
}

fn observe(
    indexed: bool,
    join: &query::Join,
    plans: &[&TablePlan<'_>],
    rows: &[&[Row]],
    count: u64,
) -> Run {
    let budget = evaluation_budget();
    let mut output = Vec::new();
    let add = |id, cells: &[&Cell]| {
        output.push((id, cells.iter().map(|&cell| cell.clone()).collect()));
        Ok(())
    };
    let matched = if indexed {
        let staged = stage(join, plans, rows);
        evaluate_indexed::<false>(
            join,
            plans,
            &staged.iter().collect::<Vec<_>>(),
            count,
            &budget,
            &mut 0,
            add,
        )
    } else {
        evaluate_nested(join, plans, rows, count, &budget, add)
    };
    let pair_limit = matches!(
        matched,
        Err(Error::Bundle(BundleError::Budget(
            rfm_bounded::budget::Spent::Steps { limit: 4096 }
        )))
    );
    let used = budget.used();
    Run {
        matched: matched.map_err(|error| error.to_string()),
        output,
        bytes: used.bytes,
        steps: used.steps,
        pair_limit,
    }
}

fn stage(join: &query::Join, plans: &[&TablePlan<'_>], full: &[&[Row]]) -> Vec<StagedRows> {
    selections(join, plans)
        .into_iter()
        .zip(full)
        .map(|(fields, full)| {
            let mut staged = StagedRows {
                fields,
                ..StagedRows::default()
            };
            let budget = ReadBudget::new(u64::MAX, u64::MAX);
            staged.allocate(full.len() as u64, &budget).unwrap();
            for row in *full {
                staged.push(row, row_cost(row), &budget).unwrap();
            }
            staged
        })
        .collect()
}

pub(super) fn evaluate_full(
    join: &query::Join,
    plans: &[&TablePlan<'_>],
    rows: &[&[Row]],
    count: u64,
    budget: &ReadBudget,
    add: impl FnMut(&[&Cell]) -> Result<(), Error>,
) -> Result<bool, Error> {
    let staged = stage(join, plans, rows);
    evaluate(
        join,
        plans,
        &staged.iter().collect::<Vec<_>>(),
        count,
        budget,
        add,
    )
}

#[test]
fn shared_stage_prunes_unused_cells_without_discounting_whole_rows() {
    let source = bundle("query-join-tree");
    let mut oracle = open(source.dir()).unwrap().oracle;
    for table in &mut oracle.tables[..2] {
        table.rows.as_mut().unwrap().count = 1;
    }
    let plans = plan::plan(&oracle);
    let pair = [&plans[&oracle.tables[0].id], &plans[&oracle.tables[1].id]];
    let tables: Vec<_> = pair.iter().map(|plan| plan.table.id).collect();
    let join = |field| query::Join {
        tables: tables.clone(),
        edges: vec![[(0, 1), (1, 1)]],
        slots: vec![(0, field)],
        extended: true,
        count_mismatch: false,
        reservation: None,
    };
    let (a, b) = (join(0), join(3));
    let mut stage = BTreeMap::new();
    for join in [&a, &b] {
        select_join(&mut stage, join, &pair);
    }
    let wide = Cell::Text(vec![u16::from(b'x'); 65_536]);
    let left = [integer(8), integer(7), wide.clone(), integer(9)];
    let right = [wide, integer(7)];
    let storage = ReadBudget::new(u64::MAX, u64::MAX);
    for (&table, row) in tables.iter().zip([left.as_slice(), right.as_slice()]) {
        let cache = stage.get_mut(&table).unwrap();
        cache.allocate(1, &storage).unwrap();
        cache.push(row, row_cost(row), &storage).unwrap();
    }
    assert_eq!(
        stage[&tables[0]].columns,
        [vec![integer(8)], vec![integer(7)], vec![integer(9)]]
    );
    assert_eq!(stage[&tables[1]].columns, [vec![integer(7)]]);
    let rows = [&stage[&tables[0]], &stage[&tables[1]]];
    for (join, value) in [(&a, 8), (&b, 9)] {
        let budget = evaluation_budget();
        let mut actual = Vec::new();
        assert!(
            evaluate(join, &pair, &rows, 1, &budget, |cells| {
                actual.push(cells[0].clone());
                Ok(())
            })
            .unwrap()
        );
        assert_eq!(actual, [integer(value)]);
        assert_eq!(
            budget.used().bytes,
            row_cost(&left) + row_cost(&right) + size_of::<[usize; 5]>() as u64
        );
    }
}

#[test]
fn staged_columns_reserve_the_verified_row_count_on_first_insert() {
    let mut staged = StagedRows {
        fields: BTreeSet::from([0, 2]),
        ..StagedRows::default()
    };
    let row = [integer(1), integer(2), integer(3)];
    let budget = ReadBudget::new(u64::MAX, u64::MAX);
    staged.allocate(17, &budget).unwrap();
    staged.push(&row, row_cost(&row), &budget).unwrap();
    assert!(
        matches!(&staged.columns[..], [left, right] if left.capacity() >= 17 && right.capacity() >= 17),
        "each retained column must reserve the verified count on first insert"
    );
}

#[test]
fn scratch_cap_includes_the_old_identity_buffer_at_growth() {
    let source = bundle("query-join-tree");
    let mut oracle = open(source.dir()).unwrap().oracle;
    let full: Vec<_> = oracle.tables[..3]
        .iter_mut()
        .zip([3, 2, 1])
        .map(|(table, count)| {
            table.rows.as_mut().unwrap().count = count as u64;
            vec![vec![integer(1); table.fields.iter().filter(|f| f.in_row).count()]; count]
        })
        .collect();
    let by_id = plan::plan(&oracle);
    let plans: Vec<_> = oracle.tables[..3].iter().map(|t| &by_id[&t.id]).collect();
    let mut join = query::Join {
        tables: plans.iter().map(|plan| plan.table.id).collect(),
        edges: vec![[(0, 1), (1, 1)], [(1, 1), (2, 1)]],
        slots: vec![(0, 0)],
        extended: true,
        count_mismatch: false,
        reservation: Some(Reservation {
            scratch: 656,
            ..Reservation::default()
        }),
    };
    let full: Vec<_> = full.iter().map(Vec::as_slice).collect();
    let staged = stage(&join, &plans, &full);
    let staged: Vec<_> = staged.iter().collect();
    let run = |join: &query::Join| {
        let mut peak = 0;
        let result = evaluate_indexed::<false>(
            join,
            &plans,
            &staged,
            6,
            &evaluation_budget(),
            &mut peak,
            |_, _| Ok(()),
        );
        (result, peak)
    };
    let (result, peak) = run(&join);
    assert!(
        result.unwrap(),
        "the exact scratch cap admits all six matches"
    );
    assert_eq!(peak, 656, "scratch peak includes the old identity buffer");
    join.reservation.as_mut().unwrap().scratch = 655;
    let (result, _) = run(&join);
    assert!(
        matches!(
            result,
            Err(Error::Bundle(BundleError::Budget(
                rfm_bounded::budget::Spent::Bytes { limit: 655 }
            )))
        ),
        "scratch cap one byte short must refuse: {result:?}"
    );
}

#[test]
fn indexed_join_matches_generated_nested_rows_and_charges() {
    const SEEDS: [u64; 4] = [1, 0xcafe, 0x5eed_2026, 0xe7d0_cf72_1e04_dbf6];
    const KEYS: [Option<i32>; 8] = [
        None,
        Some(i32::MIN),
        Some(-1),
        Some(0),
        Some(1),
        Some(1),
        Some(7),
        Some(i32::MAX),
    ];
    let source = bundle("query-join-tree");
    let mut oracle = open(source.dir()).unwrap().oracle;
    let (mut cases, mut comparisons, mut nonempty, mut null_skips, mut pair_limits) =
        (0, 0, 0, 0, 0);
    for seed in SEEDS {
        let mut state = seed;
        let mut draw = |n: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 32) as usize % n
        };
        for case in 0..128 {
            let mode = case % 16;
            let tables = if mode < 4 { 5 } else { 2 + draw(4) };
            let mut rows = Vec::new();
            let mut slots: Vec<Vec<usize>> = Vec::new();
            for (t, table) in oracle.tables.iter_mut().take(tables).enumerate() {
                let fields: Vec<_> = table
                    .fields
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| f.in_row.then_some(i))
                    .collect();
                let size = match mode {
                    0 if t == 0 => 0,
                    1 if t == tables - 1 => 0,
                    2 if t == 2 => 0,
                    3 => 12,
                    4 => 4,
                    _ => draw(13),
                };
                table.rows.as_mut().unwrap().count = size as u64;
                rows.push(
                    (0..size)
                        .map(|r| {
                            let mut row = vec![Cell::Null; fields.len()];
                            for key in &mut row[..2] {
                                *key = match mode {
                                    3 => integer(1),
                                    4 if r == 1 => Cell::Null,
                                    4 => integer(1),
                                    _ => KEYS[draw(KEYS.len())].map_or(Cell::Null, integer),
                                };
                            }
                            row[2] = Cell::Text((t * 16 + r).to_string().encode_utf16().collect());
                            row
                        })
                        .collect::<Vec<_>>(),
                );
                slots.push(fields);
            }
            let plans = plan::plan(&oracle);
            let plans: Vec<_> = oracle.tables[..tables]
                .iter()
                .map(|t| &plans[&t.id])
                .collect();
            let edges = (1..tables)
                .map(|right| {
                    let left = if mode == 4 { right - 1 } else { draw(right) };
                    [(left, slots[left][draw(2)]), (right, slots[right][draw(2)])]
                })
                .collect();
            let join = query::Join {
                tables: plans.iter().map(|plan| plan.table.id).collect(),
                edges,
                slots: (0..1 + draw(8))
                    .map(|_| {
                        let t = draw(tables);
                        (t, slots[t][draw(3)])
                    })
                    .collect(),
                extended: tables > 2 || case % 2 == 0,
                count_mismatch: false,
                reservation: None,
            };
            let rows: Vec<_> = rows.iter().map(Vec::as_slice).collect();
            let full = observe(false, &join, &plans, &rows, u64::MAX);
            let total = full.output.len() as u64;
            cases += 1;
            nonempty += usize::from(total > 0);
            pair_limits += usize::from(full.pair_limit);
            null_skips += usize::from(join.edges[0].iter().all(|&(table, field)| {
                let slot = plans[table].table.fields[..field]
                    .iter()
                    .filter(|f| f.in_row)
                    .count();
                rows[table].iter().any(|row| row[slot] == Cell::Null)
            }));
            for count in [total, total.saturating_sub(1), total + 1] {
                let old = observe(false, &join, &plans, &rows, count);
                let new = observe(true, &join, &plans, &rows, count);
                assert_eq!(
                    old, new,
                    "seed {seed:#x}, case {case}, tables {tables}, DAO count {count}"
                );
                comparisons += 1;
            }
        }
    }
    assert!(nonempty > 0 && null_skips > 0 && pair_limits > 0);
    eprintln!(
        "{cases} cases, {comparisons} comparisons; {nonempty} nonempty, \
         {null_skips} with NULL on both sides of the first edge, {pair_limits} at the pair limit; \
         seeds {SEEDS:x?}; 2–5 tables, 0–12 rows per table"
    );
}

#[test]
fn indexed_join_distinguishes_full_keys_and_orders_large_equal_ranges() {
    const KEYS: [Option<i32>; 7] = [
        None,
        Some(-12),
        Some(-1),
        Some(1),
        Some(1),
        Some(10),
        Some(12),
    ];
    let source = bundle("query-join-tree");
    let mut oracle = open(source.dir()).unwrap().oracle;
    for table in &mut oracle.tables[..2] {
        table.rows.as_mut().unwrap().count = 64;
    }
    let plans = plan::plan(&oracle);
    let plans = [&plans[&oracle.tables[0].id], &plans[&oracle.tables[1].id]];
    let rows = |side: usize| {
        (0..64)
            .map(|r| {
                let text = Cell::Text(format!("{side}:{r}").encode_utf16().collect());
                let key = KEYS[(side + 1) * r % KEYS.len()].map_or(Cell::Null, integer);
                vec![text, key]
            })
            .collect::<Vec<_>>()
    };
    let (left, right) = (rows(0), rows(1));
    let rows = [left.as_slice(), right.as_slice()];
    let join = query::Join {
        tables: plans.iter().map(|plan| plan.table.id).collect(),
        edges: vec![[(0, 1), (1, 1)]],
        slots: vec![(0, 0), (1, 0)],
        extended: true,
        count_mismatch: false,
        reservation: None,
    };
    let total = observe(false, &join, &plans, &rows, u64::MAX).output.len() as u64;
    assert_eq!(total, 648);
    for count in [total, total - 1, total + 1] {
        let old = observe(false, &join, &plans, &rows, count);
        let new = observe(true, &join, &plans, &rows, count);
        assert_eq!(old.matched, new.matched, "DAO count {count}: verdict");
        assert_eq!(
            old.output.len(),
            new.output.len(),
            "DAO count {count}: rows"
        );
        for (r, (old, new)) in old.output.iter().zip(&new.output).enumerate() {
            assert_eq!(old, new, "DAO count {count}: ordered occurrence {r}");
        }
        assert_eq!((old.bytes, old.steps), (new.bytes, new.steps));
    }
}

#[test]
fn indexed_join_rejects_an_unreachable_binary_key() {
    assert_eq!(
        index_key(&Cell::Binary(vec![1])).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
