//! A synthetic source-neutral reference through the shared G1 matcher.

use rfm_ir::gates::ReportVisualReason::{
    BothTablesEmpty, InvalidReference, Mismatch, NoCellCompared,
};
use rfm_ir::gates::{
    CandidateColumn, CandidateTable, Cell, ColumnMapping, ColumnRule, G1Class, G1Report,
    GateOutcome, IssueKind,
};
use rfm_ir::oracle::Column;
use rfm_validate::gates::g1::{G1Options, OracleTable, compare_tables};
use rfm_validate::reference::{ReferenceColumn, ReferenceOutcome, ReferenceTable, ReferenceType};

fn amount(
    reference: Vec<Cell>,
    candidate: Vec<Cell>,
    measure: bool,
) -> (ReferenceOutcome, G1Report) {
    let table = |cells: Vec<Cell>| ReferenceTable {
        columns: vec![ReferenceColumn {
            id: "amount".into(),
            value_type: ReferenceType::Decimal4,
            measure,
        }],
        rows: cells.into_iter().map(|value| vec![value]).collect(),
    };
    table(reference).compare("saved", "toy", &table(candidate), &G1Options::default())
}

#[test]
fn decimal4_scaled_units_are_exact_and_unordered() {
    let a = Cell::Integer(9_007_199_254_740_992);
    let b = Cell::Integer(9_007_199_254_740_993);
    assert_eq!(
        amount(vec![a.clone(), b.clone()], vec![b.clone(), a.clone()], true).0,
        ReferenceOutcome::Matched { trivial: false }
    );
    assert_eq!(amount(vec![a], vec![b], true).0, ReferenceOutcome::Failed);
}

#[test]
fn spent_budget_holds_report_but_still_fails_tableau_g1() {
    let rows = |pairs: [[f64; 2]; 2]| {
        pairs
            .into_iter()
            .map(|pair| pair.into_iter().map(|x| Cell::Real(x * 1e-9)).collect())
            .collect::<Vec<_>>()
    };
    // The first candidate can pair with either row, the second only with the first.
    let expected = rows([[0.0, 0.0], [0.1, 1.8]]);
    let actual = rows([[0.05, 0.9], [0.5, -0.5]]);
    let ids = ["x", "y"];
    let options = G1Options {
        matching_budget: 1,
        ..G1Options::default()
    };
    let tableau = compare_tables(
        "saved",
        "toy",
        &OracleTable {
            columns: ids
                .map(|id| Column {
                    field_name: id.into(),
                    field_id: Some(id.into()),
                    data_type: "float".into(),
                })
                .to_vec(),
            rows: expected.clone(),
        },
        &CandidateTable {
            columns: ids.map(CandidateColumn::new).to_vec(),
            rows: actual.clone(),
        },
        &ColumnMapping::new(ids.map(|id| ColumnRule::new(id, id)).to_vec()),
        &options,
    );
    assert_eq!(tableau.outcome, GateOutcome::Fail);
    assert_eq!(tableau.classes, [G1Class::UnresolvedMatching]);

    let table = |rows| ReferenceTable {
        columns: ids
            .map(|id| ReferenceColumn {
                id: id.into(),
                value_type: ReferenceType::F64,
                measure: true,
            })
            .to_vec(),
        rows,
    };
    let reference = table(expected);
    let candidate = table(actual);
    assert_eq!(
        reference
            .compare("saved", "toy", &candidate, &G1Options::default())
            .0,
        ReferenceOutcome::Matched { trivial: false }
    );
    let (outcome, report) = reference.compare("saved", "toy", &candidate, &options);
    assert!(
        !matches!(
            outcome,
            ReferenceOutcome::Failed | ReferenceOutcome::Matched { .. }
        ),
        "a report with only budget exhaustion must be held, got {outcome:?}"
    );
    assert_eq!(
        outcome
            .visual_reasons(&report)
            .iter()
            .map(|reason| reason.as_str())
            .collect::<Vec<_>>(),
        ["matchingUndecided"]
    );
}

#[test]
fn report_mismatch_classes_distinguish_inconclusive_and_decisive_results() {
    use G1Class::{CellType, RowCount, UnresolvedMatching};
    use rfm_ir::gates::ReportVisualReason::MatchingUndecided;

    for classes in [vec![UnresolvedMatching], vec![UnresolvedMatching, CellType]] {
        assert_eq!(
            ReferenceOutcome::classify_mismatches(&classes),
            (ReferenceOutcome::MatchingUndecided, vec![MatchingUndecided])
        );
    }
    assert_eq!(
        ReferenceOutcome::classify_mismatches(&[UnresolvedMatching, RowCount, CellType]),
        (
            ReferenceOutcome::Failed,
            vec![
                Mismatch(RowCount),
                Mismatch(CellType),
                Mismatch(UnresolvedMatching)
            ]
        )
    );
    assert_eq!(
        ReferenceOutcome::classify_mismatches(&[CellType]),
        (ReferenceOutcome::Failed, vec![Mismatch(CellType)])
    );
}

#[test]
fn no_evidence_does_not_match_and_null_evidence_is_trivial() {
    let (outcome, report) = amount(vec![], vec![], true);
    assert_eq!(outcome, ReferenceOutcome::Empty);
    assert_eq!(outcome.visual_reasons(&report), [BothTablesEmpty]);
    assert_eq!(
        amount(vec![Cell::Integer(1)], vec![], true).0,
        ReferenceOutcome::Failed
    );
    let (outcome, report) = amount(vec![Cell::Integer(1)], vec![Cell::Integer(1)], false);
    assert_eq!(outcome, ReferenceOutcome::NoCellCompared);
    assert_eq!(outcome.visual_reasons(&report), [NoCellCompared]);
    assert_eq!(
        amount(vec![Cell::Null], vec![Cell::Null], true).0,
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
fn unreadable_calendar_values_do_not_match() {
    for (ty, invalid, valid) in [
        (
            ReferenceType::Date,
            Cell::Date {
                date: "2024-02-30".into(),
            },
            Cell::Date {
                date: "2024-02-29".into(),
            },
        ),
        (
            ReferenceType::DateTime,
            Cell::DateTime {
                date_time: "2024-02-29T24:00:00".into(),
            },
            Cell::DateTime {
                date_time: "2024-02-29T00:00:00".into(),
            },
        ),
    ] {
        for (left, right, expected) in [
            (
                invalid.clone(),
                invalid.clone(),
                ReferenceOutcome::NotEvaluable,
            ),
            (valid, invalid, ReferenceOutcome::Failed),
        ] {
            let (outcome, report) = compare_with_details(ty, ty, false, Some((left, right)), true);
            assert_eq!(outcome, expected, "{ty:?}");
            assert_eq!(report.issues[0].kind, IssueKind::TypeConflict);
            assert_eq!(report.issues[0].column.as_deref(), Some("subject"));
            if expected == ReferenceOutcome::NotEvaluable {
                assert_eq!(outcome.visual_reasons(&report), [InvalidReference]);
            }
        }
    }
}

#[test]
fn duplicate_rows_compare_with_their_multiplicity() {
    let table = |values: &[i64]| ReferenceTable {
        columns: vec![ReferenceColumn {
            id: "amount".into(),
            value_type: ReferenceType::I64,
            measure: true,
        }],
        rows: values.iter().map(|&v| vec![Cell::Integer(v)]).collect(),
    };
    let reference = table(&[1, 1, 2]);
    let compare =
        |values: &[i64]| reference.compare("saved", "toy", &table(values), &G1Options::default());
    assert_eq!(
        compare(&[2, 1, 1]).0,
        ReferenceOutcome::Matched { trivial: false }
    );
    let (outcome, report) = compare(&[1, 2, 2]);
    assert_eq!(outcome, ReferenceOutcome::Failed);
    assert!(report.classes.contains(&G1Class::Multiplicity));
    let mut report = report;
    report.classes = vec![
        G1Class::MeasureValues,
        G1Class::RowCount,
        G1Class::MeasureValues,
        G1Class::Multiplicity,
    ];
    assert_eq!(
        outcome.visual_reasons(&report),
        [
            Mismatch(G1Class::RowCount),
            Mismatch(G1Class::Multiplicity),
            Mismatch(G1Class::MeasureValues),
        ]
    );
}

#[test]
fn null_does_not_match_zero_or_empty_text() {
    for (ty, value) in [
        (ReferenceType::I64, Cell::Integer(0)),
        (ReferenceType::Text, Cell::Text(String::new())),
    ] {
        let (outcome, report) = compare_with_details(ty, ty, true, Some((Cell::Null, value)), true);
        assert_eq!(outcome, ReferenceOutcome::Failed, "{ty:?}");
        assert!(report.classes.contains(&G1Class::NullHandling), "{ty:?}");
    }
}

#[test]
fn duplicate_extra_and_wrong_role_columns_are_diagnosed() {
    let column = |id: &str, measure| ReferenceColumn {
        id: id.into(),
        value_type: ReferenceType::I64,
        measure,
    };
    let compare = |columns, candidate| {
        ReferenceTable {
            columns,
            rows: vec![],
        }
        .compare(
            "saved",
            "toy",
            &ReferenceTable {
                columns: candidate,
                rows: vec![],
            },
            &G1Options::default(),
        )
    };
    let amount = column("amount", true);
    for (columns, candidate, outcome, kind, id) in [
        (
            vec![amount.clone(), amount.clone()],
            vec![amount.clone()],
            ReferenceOutcome::NotEvaluable,
            IssueKind::AmbiguousOracleColumn,
            "amount",
        ),
        (
            vec![amount.clone()],
            vec![amount.clone(), amount.clone()],
            ReferenceOutcome::Failed,
            IssueKind::DuplicateCandidateColumn,
            "amount",
        ),
        (
            vec![amount.clone()],
            vec![amount.clone(), column("extra", false)],
            ReferenceOutcome::Failed,
            IssueKind::UnmappedCandidateColumn,
            "extra",
        ),
        (
            vec![amount],
            vec![column("amount", false)],
            ReferenceOutcome::Failed,
            IssueKind::TypeConflict,
            "amount",
        ),
    ] {
        let (actual, report) = compare(columns, candidate);
        assert_eq!(actual, outcome, "{kind:?}");
        assert_eq!(report.issues[0].kind, kind);
        assert_eq!(report.issues[0].column.as_deref(), Some(id));
        if kind == IssueKind::DuplicateCandidateColumn {
            assert_eq!(report.classes, [G1Class::ColumnMapping]);
        }
    }
}

#[test]
fn a_fixed_decimal_and_a_real_are_not_directly_comparable() {
    let (outcome, report) = compare_with_details(
        ReferenceType::Decimal4,
        ReferenceType::F64,
        true,
        Some((Cell::Integer(10_000), Cell::Real(1.0))),
        true,
    );
    assert_eq!(outcome, ReferenceOutcome::Failed);
    assert_eq!(report.classes, [G1Class::ColumnMapping]);
    assert_eq!(report.issues[0].kind, IssueKind::TypeConflict);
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
