//! A synthetic source-neutral reference through the shared G1 matcher.

use rfm_ir::gates::{Cell, G1Report};
use rfm_validate::gates::g1::G1Options;
use rfm_validate::reference::{ReferenceColumn, ReferenceOutcome, ReferenceTable, ReferenceType};

fn amount(reference: Vec<Cell>, candidate: Vec<Cell>, measure: bool) -> ReferenceOutcome {
    let table = |cells: Vec<Cell>| ReferenceTable {
        columns: vec![ReferenceColumn {
            id: "amount".into(),
            value_type: ReferenceType::Decimal4,
            measure,
        }],
        rows: cells.into_iter().map(|value| vec![value]).collect(),
    };
    table(reference)
        .compare("saved", "toy", &table(candidate), &G1Options::default())
        .0
}

#[test]
fn decimal4_scaled_units_are_exact_and_unordered() {
    let a = Cell::Integer(9_007_199_254_740_992);
    let b = Cell::Integer(9_007_199_254_740_993);
    assert_eq!(
        amount(vec![a.clone(), b.clone()], vec![b.clone(), a.clone()], true),
        ReferenceOutcome::Matched { trivial: false }
    );
    assert_eq!(amount(vec![a], vec![b], true), ReferenceOutcome::Failed);
}

#[test]
fn no_evidence_does_not_match_and_null_evidence_is_trivial() {
    assert_eq!(amount(vec![], vec![], true), ReferenceOutcome::Empty);
    assert_eq!(
        amount(vec![Cell::Integer(1)], vec![], true),
        ReferenceOutcome::Failed
    );
    assert_eq!(
        amount(vec![Cell::Integer(1)], vec![Cell::Integer(1)], false),
        ReferenceOutcome::NoCellCompared
    );
    assert_eq!(
        amount(vec![Cell::Null], vec![Cell::Null], true),
        ReferenceOutcome::Matched { trivial: true }
    );
}

fn compare(
    left: ReferenceType,
    right: ReferenceType,
    measure: bool,
    rows: Option<(Cell, Cell)>,
    include_candidate: bool,
) -> ReferenceOutcome {
    compare_with_details(left, right, measure, rows, include_candidate).0
}

fn compare_with_details(
    left: ReferenceType,
    right: ReferenceType,
    measure: bool,
    rows: Option<(Cell, Cell)>,
    include_candidate: bool,
) -> (ReferenceOutcome, G1Report) {
    let reference = ReferenceTable {
        columns: vec![
            ReferenceColumn {
                id: "subject".into(),
                value_type: left,
                measure,
            },
            ReferenceColumn {
                id: "amount".into(),
                value_type: ReferenceType::I64,
                measure: true,
            },
        ],
        rows: rows
            .as_ref()
            .map(|(a, _)| vec![a.clone(), Cell::Integer(1)])
            .into_iter()
            .collect(),
    };
    let mut columns = vec![reference.columns[1].clone()];
    if include_candidate {
        columns.insert(
            0,
            ReferenceColumn {
                value_type: right,
                ..reference.columns[0].clone()
            },
        );
    }
    let candidate = ReferenceTable {
        columns,
        rows: rows
            .map(|(_, b)| vec![b, Cell::Integer(1)])
            .into_iter()
            .collect(),
    };
    reference.compare("saved", "toy", &candidate, &G1Options::default())
}

#[test]
fn real_keys_never_use_measure_tolerance() {
    let (outcome, report) = compare_with_details(
        ReferenceType::F64,
        ReferenceType::F64,
        false,
        Some((Cell::Real(1.0), Cell::Real(1.0 + 5e-10))),
        true,
    );
    assert_eq!(
        outcome,
        ReferenceOutcome::Failed,
        "distinct real grouping keys must not match"
    );
    assert_eq!(report.issues[0].column.as_deref(), Some("subject"));
}

#[test]
fn a_real_does_not_tolerate_a_different_large_integer() {
    assert_eq!(
        compare(
            ReferenceType::F64,
            ReferenceType::I64,
            true,
            Some((Cell::Real(1_000_000_001.0), Cell::Integer(1_000_000_002))),
            true
        ),
        ReferenceOutcome::Failed,
        "mixed real/integer cells must not match approximately"
    );
}

#[test]
fn integer_and_scaled_decimal_units_are_not_the_same_type() {
    let (outcome, report) = compare_with_details(
        ReferenceType::I64,
        ReferenceType::Decimal4,
        true,
        Some((Cell::Integer(120_000), Cell::Integer(120_000))),
        true,
    );
    assert_eq!(
        outcome,
        ReferenceOutcome::Failed,
        "identical stored units do not make a decimal an integer"
    );
    assert_eq!(report.issues[0].column.as_deref(), Some("subject"));
}

#[test]
fn empty_rows_do_not_hide_missing_or_wrong_columns() {
    for (right, include) in [(ReferenceType::Text, true), (ReferenceType::I64, false)] {
        let (outcome, report) =
            compare_with_details(ReferenceType::I64, right, true, None, include);
        assert_eq!(
            outcome,
            ReferenceOutcome::Failed,
            "empty comparison with {right:?}, column present={include}"
        );
        assert_eq!(report.issues[0].column.as_deref(), Some("subject"));
    }
}

#[test]
fn mixed_numeric_pairs_match_only_with_an_exact_integer_in_range() {
    use ReferenceType::{F64, I64};
    let exact = 1_i64 << 53;
    for (real, integer, expected) in [
        (
            9_007_199_254_740_992.0,
            exact,
            ReferenceOutcome::Matched { trivial: false },
        ),
        (9_007_199_254_740_992.0, exact + 1, ReferenceOutcome::Failed),
        (1.25, 1, ReferenceOutcome::Failed),
    ] {
        let a = Cell::Real(real);
        let b = Cell::Integer(integer);
        assert_eq!(
            compare(F64, I64, true, Some((a.clone(), b.clone())), true),
            expected
        );
        assert_eq!(compare(I64, F64, true, Some((b, a)), true), expected);
    }
}

#[test]
fn a_calendar_date_matches_only_at_midnight() {
    use ReferenceType::{Date, DateTime};
    for (wall, expected) in [
        (
            "2026-01-01T00:00:00",
            ReferenceOutcome::Matched { trivial: false },
        ),
        ("2026-01-01T00:00:00.001", ReferenceOutcome::Failed),
    ] {
        let a = Cell::Date {
            date: "2026-01-01".into(),
        };
        let b = Cell::DateTime {
            date_time: wall.into(),
        };
        assert_eq!(
            compare(Date, DateTime, false, Some((a.clone(), b.clone())), true),
            expected
        );
        assert_eq!(compare(DateTime, Date, false, Some((b, a)), true), expected);
    }
}

#[test]
fn a_non_finite_reference_is_invalid_evidence() {
    let (outcome, report) = compare_with_details(
        ReferenceType::F64,
        ReferenceType::F64,
        true,
        Some((Cell::Real(f64::NAN), Cell::Real(f64::NAN))),
        true,
    );
    assert_eq!(outcome, ReferenceOutcome::NotEvaluable);
    assert_eq!(report.issues[0].column.as_deref(), Some("subject"));
}

#[test]
fn every_native_type_has_a_match_and_a_mismatch() {
    use ReferenceType::{Bool, Date, DateTime, Decimal4, F64, I64, Text};
    let date = |day: &str| Cell::Date { date: day.into() };
    let time = |wall: &str| Cell::DateTime {
        date_time: wall.into(),
    };
    for (ty, value, different) in [
        (Bool, Cell::Boolean(true), Cell::Boolean(false)),
        (Text, Cell::Text("x".into()), Cell::Text("X".into())),
        (
            I64,
            Cell::Integer(9_007_199_254_740_992),
            Cell::Integer(9_007_199_254_740_993),
        ),
        (Decimal4, Cell::Integer(120_000), Cell::Integer(120_001)),
        (F64, Cell::Real(1.0), Cell::Real(1.0001)),
        (Date, date("2026-01-01"), date("2026-01-02")),
        (
            DateTime,
            time("2026-01-01T10:00:00.001"),
            time("2026-01-01T10:00:00.002"),
        ),
    ] {
        assert_eq!(
            compare(ty, ty, true, Some((value.clone(), value.clone())), true),
            ReferenceOutcome::Matched { trivial: false },
            "{ty:?}"
        );
        assert_eq!(
            compare(ty, ty, true, Some((value, different)), true),
            ReferenceOutcome::Failed,
            "{ty:?}"
        );
    }
    assert_eq!(
        compare(
            Text,
            Text,
            false,
            Some((Cell::Text("x".into()), Cell::Text("X".into()))),
            true
        ),
        ReferenceOutcome::Failed,
        "an exact key and an equal measure still fail on a key difference"
    );
}
