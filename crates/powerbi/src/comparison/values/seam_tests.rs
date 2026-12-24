use rfm_ir::gates::Cell;

use super::{
    Column, G1Class, G1Options, NativeRow, NativeTable, NativeType, Outcome, Reason, RowRole,
    judge_with, matching, seam,
};

fn native(types: &[NativeType], rows: Vec<Vec<Cell>>) -> NativeTable {
    let columns = types
        .iter()
        .enumerate()
        .map(|(i, &ty)| Column {
            id: format!("m{i}"),
            ty,
            role: super::ColumnRole::Measure,
        })
        .collect();
    let rows = rows
        .into_iter()
        .map(|cells| NativeRow {
            role: RowRole::Detail,
            level: Default::default(),
            cells,
        })
        .collect();
    NativeTable::new(columns, rows).unwrap()
}

#[test]
fn shared_cases_agree_with_the_statistics_pairing() {
    use Cell::{Boolean, Integer, Null, Real};
    use NativeType::{Bool, Date, DateTime, Decimal4, F64, I64, Text};
    let a_date = Cell::Date {
        date: "2026-01-01".to_owned(),
    };
    let time = |time| Cell::DateTime {
        date_time: format!("2026-01-01T{time}"),
    };
    let text = |s: &str| Cell::Text(s.to_owned());
    for (a_type, b_type, a, b, pass) in [
        (Bool, Bool, Boolean(true), Boolean(true), true),
        (Bool, Bool, Boolean(false), Boolean(true), false),
        (Text, Text, text("One"), text("one"), false),
        (I64, I64, Integer(8), Integer(8), true),
        (I64, F64, Integer(8), Real(8.0), true),
        (F64, I64, Real(8.1), Integer(8), false),
        (
            I64,
            F64,
            Integer(9_007_199_254_740_993),
            Real(9_007_199_254_740_992.0),
            false,
        ),
        (Decimal4, Decimal4, Integer(10000), Integer(10001), false),
        (Date, DateTime, a_date.clone(), time("00:00:00.000"), true),
        (DateTime, Date, time("00:00:00.001"), a_date, false),
        (F64, F64, Real(0.0), Real(5e-10), true),
        (F64, F64, Real(1_000_000.0), Real(1_000_000.000_5), true),
        (F64, F64, Real(1_000_000.0), Real(1_000_000.005), false),
        (I64, I64, Null, Null, true),
        (I64, I64, Null, Integer(0), false),
    ] {
        let a = native(&[a_type], vec![vec![a]]);
        let b = native(&[b_type], vec![vec![b]]);
        let via_seam = seam::judge(&a, &b, &G1Options::default()).unwrap();
        let statistics = matching::compare(&a, &b, false);
        assert_eq!(
            via_seam.outcome == Outcome::ProducedValuesMatched,
            pass,
            "{a_type:?}/{b_type:?}"
        );
        assert_eq!(statistics.classes.is_empty(), pass, "{a_type:?}/{b_type:?}");
    }
    let a = native(&[F64], vec![vec![Real(0.0)], vec![Real(-0.75e-9)]]);
    let mut b = native(&[F64], vec![vec![Real(-0.25e-9)], vec![Real(0.75e-9)]]);
    for pass in [true, false] {
        assert_eq!(matching::compare(&a, &b, false).classes.is_empty(), pass);
        assert_eq!(
            seam::judge(&a, &b, &G1Options::default()).unwrap().outcome
                == Outcome::ProducedValuesMatched,
            pass
        );
        b.rows.pop();
    }
}

#[test]
fn shared_and_native_verdicts_agree_with_keys_bands_and_two_measures() {
    use Cell::{Integer, Null, Real, Text};
    use NativeType::{Decimal4, F64, I64};
    let rows = |key: Cell| {
        vec![
            (
                RowRole::Detail,
                vec![key.clone(), Text("x".into()), Real(1.0), Integer(1)],
            ),
            (
                RowRole::Detail,
                vec![key.clone(), Text("x".into()), Real(2.0), Integer(2)],
            ),
            (RowRole::Subtotal, vec![key, Null, Real(3.0), Integer(3)]),
            (RowRole::GrandTotal, vec![Null, Null, Real(3.0), Integer(3)]),
        ]
    };
    let table = |ty, rows: Vec<(RowRole, Vec<Cell>)>| {
        let mut table = native(&[ty, NativeType::Text, F64, I64], Vec::new());
        table.columns[0].role = super::ColumnRole::Key;
        table.columns[1].role = super::ColumnRole::Key;
        table.rows = rows
            .into_iter()
            .map(|(role, cells)| NativeRow {
                role,
                level: if role == RowRole::Subtotal {
                    ["m0".to_owned()].into()
                } else {
                    Default::default()
                },
                cells,
            })
            .collect();
        table
    };
    for (a_type, key_a, b_type, key_b) in [
        (
            NativeType::Text,
            Text("one".into()),
            NativeType::Text,
            Text("one".into()),
        ),
        (F64, Real(1.5), F64, Real(1.5)),
        (Decimal4, Integer(15_000), F64, Real(1.5)),
    ] {
        let a = table(a_type, rows(key_a));
        let b = table(b_type, rows(key_b));
        for case in ["equal", "missing", "extra", "total", "second", "trivial"] {
            let (mut a, mut b) = (a.clone(), b.clone());
            b.rows.swap(0, 1);
            let expected = match case {
                "missing" => {
                    b.rows.pop();
                    &[G1Class::RowCount, G1Class::MissingGroups][..]
                }
                "extra" => {
                    a.rows.pop();
                    &[G1Class::RowCount, G1Class::ExtraGroups]
                }
                "total" => {
                    b.rows[3].cells[2] = Real(3.2);
                    &[G1Class::MeasureValues]
                }
                "second" => {
                    b.rows[2].cells[3] = Integer(17);
                    &[G1Class::MeasureValues]
                }
                "trivial" => {
                    for row in a.rows.iter_mut().chain(&mut b.rows) {
                        row.cells[2..].fill(Null);
                    }
                    &[]
                }
                _ => &[],
            };
            let options = G1Options::default();
            let own = matching::compare(&a, &b, false).verdict();
            let raw = seam::judge(&a, &b, &options).unwrap();
            let merged = judge_with(&a, &b, &options);
            for stats in merged.measures.values() {
                let evidence = &stats.established;
                let paired = if matches!(case, "missing" | "extra") {
                    3
                } else {
                    4
                };
                assert_eq!(evidence.detail, 2, "{case}");
                assert_eq!(evidence.compared, paired, "{case}");
                assert_eq!(
                    evidence.non_null,
                    if case == "trivial" { 0 } else { paired }
                );
            }
            assert!(!merged.matcher_disagrees);
            assert_eq!(
                (own.outcome, own.trivial),
                (raw.outcome, raw.trivial),
                "{a_type:?}/{b_type:?} {case}"
            );
            assert_eq!(
                (merged.outcome, merged.reasons.as_slice(), merged.trivial),
                (own.outcome, own.reasons.as_slice(), own.trivial),
                "{a_type:?}/{b_type:?} {case}"
            );
            assert_eq!(
                merged
                    .reasons
                    .into_iter()
                    .collect::<std::collections::BTreeSet<_>>(),
                expected.iter().copied().map(Reason::Mismatch).collect(),
                "{a_type:?}/{b_type:?} {case}"
            );
            assert_eq!(merged.trivial, case == "trivial");
        }
    }
}

#[test]
fn exhausted_shared_budget_is_a_hold_even_if_statistics_pair_rows() {
    use Cell::Real;
    let a = native(
        &[NativeType::F64; 2],
        vec![
            vec![Real(0.0), Real(0.0)],
            vec![Real(1e-10), Real(-7.5e-10)],
        ],
    );
    let b = native(
        &[NativeType::F64; 2],
        vec![
            vec![Real(2e-10), Real(-2.5e-10)],
            vec![Real(3e-10), Real(7.5e-10)],
        ],
    );
    assert!(matching::compare(&a, &b, false).classes.is_empty());
    let options = G1Options {
        matching_budget: 0,
        scan_limit: 0,
        ..G1Options::default()
    };
    let result = judge_with(&a, &b, &options);
    assert_eq!(result.outcome, Outcome::ProducedNotCompared);
    assert_eq!(result.reasons, [Reason::MatchingUndecided]);
}

#[test]
fn established_counts_exclude_duplicate_and_incompatible_residuals() {
    let keyed = |values: &[&str]| {
        let mut table = native(
            &[NativeType::I64, NativeType::Text],
            values
                .iter()
                .map(|v| vec![Cell::Integer(1), Cell::Text((*v).into())])
                .collect(),
        );
        table.columns[0].role = super::ColumnRole::Key;
        table
    };
    for (left, right, expected, class) in [
        (
            &["A", "A", "B"][..],
            &["A", "B", "B"][..],
            2,
            G1Class::Multiplicity,
        ),
        (&["A", "A"][..], &["A", "B"][..], 1, G1Class::MeasureValues),
    ] {
        let result = judge_with(&keyed(left), &keyed(right), &G1Options::default());
        assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
        assert_eq!(result.reasons, [Reason::Mismatch(class)]);
        let pairs = &result.measures["m1"].established;
        assert_eq!(
            (
                pairs.compared,
                pairs.detail,
                pairs.identical,
                pairs.non_null
            ),
            (expected, expected, expected, expected),
            "{left:?} vs {right:?}"
        );
    }
}

#[test]
fn shared_match_reports_rows_omitted_from_locally_budgeted_statistics() {
    use Cell::Real;
    let rows = |first: [f64; 2], second: [f64; 2]| {
        std::iter::repeat_n(first, 200)
            .chain(std::iter::repeat_n(second, 201))
            .map(|pair| pair.into_iter().map(Real).collect())
            .collect()
    };
    let a = native(&[NativeType::F64; 2], rows([1e-10, -7.5e-10], [0.0, 0.0]));
    let b = native(
        &[NativeType::F64; 2],
        rows([2e-10, -2.5e-10], [3e-10, 7.5e-10]),
    );
    let result = judge_with(&a, &b, &G1Options::default());
    assert_eq!(result.outcome, Outcome::ProducedValuesMatched);
    assert_eq!(result.measures["m0"].compared, 0);
    let coverage = result.statistics_coverage.unwrap();
    assert_eq!(
        (
            coverage.paired,
            coverage.omitted_reference,
            coverage.omitted_candidate
        ),
        (0, 401, 401)
    );
    assert_eq!(
        (coverage.budget_reference, coverage.budget_candidate),
        (401, 401)
    );
}
