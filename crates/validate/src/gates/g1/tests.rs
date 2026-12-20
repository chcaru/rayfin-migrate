//! Unit tests: every issue, failure class and not-evaluable reason on small tables.

use std::collections::BTreeMap;

use rfm_ir::gates::{
    BooleanEncoding, CandidateColumn, CandidateTable, Cell, ColumnMapping, ColumnRule,
    G1CaptureReport, G1Class, G1Report, GateOutcome, IgnoredCandidate, IssueKind, LayerNullVerdict,
    NotEvaluableReason, Side, SideCounts, Strength, ValueType,
};
use rfm_ir::oracle::{Column, EvidenceCapture, FailureReason, OracleCapture};
use serde_json::{Value, json};

use super::properties::mirror;
use super::{
    Candidate, G1Options, OracleTable, capture_failures, compare_tables, evaluate,
    evaluate_capture, evaluate_scenario, evaluate_shows_nothing, evaluate_with_evidence,
};

fn oracle(columns: &[(&str, &str)], rows: Vec<Vec<Cell>>) -> OracleTable {
    OracleTable {
        columns: columns
            .iter()
            .map(|(name, data_type)| Column {
                field_name: (*name).to_owned(),
                field_id: Some(format!("[{name}]")),
                data_type: (*data_type).to_owned(),
            })
            .collect(),
        rows,
    }
}

fn text(value: &str) -> Cell {
    Cell::text(value)
}

fn real(value: f64) -> Cell {
    Cell::Real(value)
}

/// Compares `oracle` with candidate `rows` under the identity mapping, adjusted by `adjust`.
fn run_with(
    oracle: &OracleTable,
    rows: Vec<Vec<Cell>>,
    adjust: impl FnOnce(&mut CandidateTable, &mut ColumnMapping),
    options: &G1Options,
) -> G1Report {
    let (mut candidate, mut mapping) = mirror(oracle, rows);
    adjust(&mut candidate, &mut mapping);
    compare_tables("default", "W", oracle, &candidate, &mapping, options)
}

fn run(oracle: &OracleTable, rows: Vec<Vec<Cell>>) -> G1Report {
    run_with(oracle, rows, |_, _| {}, &G1Options::default())
}

fn sales() -> OracleTable {
    oracle(
        &[("region", "string"), ("sales", "float")],
        vec![
            vec![text("east"), real(10.0)],
            vec![text("west"), real(20.0)],
            vec![text("north"), real(30.0)],
        ],
    )
}

#[test]
fn equal_tables_pass_and_report_their_columns() {
    let report = run(
        &sales(),
        vec![
            vec![text("west"), real(20.0)],
            vec![text("east"), real(10.0)],
            vec![text("north"), real(30.0)],
        ],
    );
    assert_eq!(report.outcome, GateOutcome::Pass);
    assert!(report.classes.is_empty() && report.diagnosis.is_none());
    assert_eq!(report.rows.matched, Some(3));
    assert_eq!(report.rows.oracle_only, Some(0));
    let measure = &report.columns[1];
    assert_eq!(measure.compare_as, Some(ValueType::Real));
    assert_eq!(measure.tolerance.unwrap().absolute, 1e-9);
    assert_eq!(report.columns[0].tolerance, None);
}

#[test]
fn empty_tables_pass() {
    let report = run(&oracle(&[("a", "string")], vec![]), vec![]);
    assert_eq!(report.outcome, GateOutcome::Pass);
}

#[test]
fn a_view_without_marks_passes_only_an_empty_candidate() {
    let report = run(&oracle(&[], vec![]), vec![]);
    assert_eq!(report.outcome, GateOutcome::Pass);
    assert_eq!(report.rows.matched, Some(0));
    let report = run(&oracle(&[], vec![]), vec![vec![], vec![]]);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(report.classes, vec![G1Class::RowCount]);
    assert_eq!(report.rows.candidate, Some(2));
}

#[test]
fn per_column_tolerances_are_used_and_reported() {
    let report = run_with(
        &sales(),
        vec![
            vec![text("east"), real(10.4)],
            vec![text("west"), real(20.0)],
            vec![text("north"), real(30.0)],
        ],
        |_, mapping| {
            mapping.columns[1].absolute_tolerance = Some(0.5);
        },
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass);
    assert_eq!(report.columns[1].tolerance.unwrap().absolute, 0.5);
}

fn strength(report: &G1Report) -> Option<(Strength, bool)> {
    report.evidence().map(|e| (e.strength, e.trivial))
}

#[test]
fn a_pass_records_the_spread_of_its_measures_and_its_strength() {
    let report = run(&sales(), sales().rows);
    let spread = report.columns[1].spread.unwrap();
    assert_eq!((spread.distinct.oracle, spread.distinct.candidate), (3, 3));
    assert_eq!(report.columns[0].spread, None, "a text key is no measure");
    assert_eq!(strength(&report), Some((Strength::Varying, false)));

    let shares = |value: f64| {
        oracle(
            &[("region", "string"), ("share", "float")],
            vec![
                vec![text("east"), real(value)],
                vec![text("west"), real(value + 1e-12)],
            ],
        )
    };
    let report = run(&shares(1.0), shares(1.0).rows);
    assert_eq!(report.columns[1].spread.unwrap().distinct.oracle, 1);
    assert_eq!(strength(&report), Some((Strength::Constant, true)));
    let report = run(&shares(7.0), shares(7.0).rows);
    assert_eq!(strength(&report), Some((Strength::Constant, false)));

    let one = oracle(&[("sales", "float")], vec![vec![real(5.0)]]);
    assert_eq!(
        strength(&run(&one, one.rows.clone())),
        Some((Strength::Single, false))
    );
    let keys = oracle(
        &[("region", "string")],
        vec![vec![text("a")], vec![text("b")]],
    );
    assert_eq!(
        strength(&run(&keys, keys.rows.clone())),
        Some((Strength::KeysOnly, false))
    );

    let failed = run(&sales(), vec![vec![text("east"), real(10.0)]]);
    assert_eq!(failed.outcome, GateOutcome::Fail);
    assert!(failed.columns[1].spread.is_some());
    assert_eq!(failed.evidence(), None);
    let mut old = report_of_old_tool(&run(&sales(), sales().rows));
    assert_eq!(
        old.evidence(),
        None,
        "a report before the spread records none"
    );
    old.columns.clear();
    assert_eq!(old.evidence().map(|e| e.strength), Some(Strength::KeysOnly));
}

/// The report as a tool before the spread wrote it.
fn report_of_old_tool(report: &G1Report) -> G1Report {
    let mut old = report.clone();
    for column in &mut old.columns {
        column.spread = None;
    }
    old
}

#[test]
fn an_integer_column_is_a_measure_by_its_derivation() {
    let table = OracleTable {
        columns: [
            ("[ds].[yr:Order Date:ok]", "int"),
            ("[ds].[none:Units:qk]", "int"),
            ("[ds].[sum:Units:qk]", "int"),
            ("[ds].[cnt:Rows:qk]", "int"),
        ]
        .iter()
        .map(|(id, data_type)| Column {
            field_name: (*id).to_owned(),
            field_id: Some((*id).to_owned()),
            data_type: (*data_type).to_owned(),
        })
        .collect(),
        rows: vec![
            vec![
                Cell::Integer(2020),
                Cell::Integer(1),
                Cell::Integer(4),
                Cell::Integer(1),
            ],
            vec![
                Cell::Integer(2021),
                Cell::Integer(2),
                Cell::Integer(4),
                Cell::Integer(1),
            ],
        ],
    };
    let report = run(&table, table.rows.clone());
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    let measures: Vec<bool> = report.columns.iter().map(|c| c.numeric_measure()).collect();
    assert_eq!(measures, [false, false, true, true]);
    assert_eq!(report.columns[0].spread, None);
    assert_eq!(strength(&report), Some((Strength::Constant, false)));
}

fn issue_kinds(report: &G1Report) -> Vec<IssueKind> {
    report.issues.iter().map(|issue| issue.kind).collect()
}

fn assert_issue(report: &G1Report, kind: IssueKind, class: G1Class) {
    assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
    assert!(
        issue_kinds(report).contains(&kind),
        "{kind:?} in {report:#?}"
    );
    assert_eq!(report.classes, vec![class]);
    assert!(report.diagnosis.is_none());
}

fn with_mapping(adjust: impl FnOnce(&mut CandidateTable, &mut ColumnMapping)) -> G1Report {
    let table = sales();
    let rows = table.rows.clone();
    run_with(&table, rows, adjust, &G1Options::default())
}

type Adjust = Box<dyn FnOnce(&mut CandidateTable, &mut ColumnMapping)>;

#[test]
fn every_mapping_issue_fails_before_rows_are_compared() {
    use IssueKind as K;
    let cases: Vec<(K, Adjust)> = vec![
        (
            K::UnknownOracleColumn,
            Box::new(|_, m| m.columns.push(ColumnRule::new("[nothing]", "cregion"))),
        ),
        (
            K::UnmappedOracleColumn,
            Box::new(|c, m| {
                m.columns.pop();
                m.ignore_candidate.push(IgnoredCandidate {
                    column: c.columns[1].name.clone(),
                    reason: "test".into(),
                });
            }),
        ),
        (
            K::DuplicateRule,
            Box::new(|_, m| m.columns.push(ColumnRule::new("[sales]", "csales"))),
        ),
        (
            K::InvalidRule,
            Box::new(|_, m| m.columns[1].ignore = Some("both".into())),
        ),
        (
            K::UnknownCandidateColumn,
            Box::new(|_, m| m.columns[1].candidate = Some("missing".into())),
        ),
        (
            K::UnmappedCandidateColumn,
            Box::new(|c, _| {
                c.columns.push(CandidateColumn::new("extra"));
                c.rows.iter_mut().for_each(|row| row.push(Cell::Null));
            }),
        ),
        (
            K::InvalidTolerance,
            Box::new(|_, m| m.columns[1].relative_tolerance = Some(1.0)),
        ),
        (
            K::InvalidTolerance,
            Box::new(|_, m| m.absolute_tolerance = Some(f64::NAN)),
        ),
        (
            K::TypeConflict,
            Box::new(|c, _| c.columns[1].value_type = Some(ValueType::Text)),
        ),
        (
            K::InvalidOption,
            Box::new(|_, m| m.columns[0].blank_as_zero = true),
        ),
        (
            K::InvalidOption,
            Box::new(|_, m| m.columns[0].absolute_tolerance = Some(1.0)),
        ),
        (
            K::InvalidOption,
            Box::new(|_, m| m.columns[1].boolean_encoding = Some(BooleanEncoding::ZeroOne)),
        ),
    ];
    for (kind, adjust) in cases {
        assert_issue(&with_mapping(adjust), kind, G1Class::ColumnMapping);
    }
}

#[test]
fn a_column_the_summary_data_may_lack_is_compared_only_where_it_is_there() {
    // A constant candidate column, mapped to a parameter's field by a rule that allows the
    // summary data to lack it (a parameter read only by a reference line).
    let with_target = |target: f64| {
        Box::new(move |c: &mut CandidateTable, m: &mut ColumnMapping| {
            c.columns.push(CandidateColumn::new("cgoal"));
            c.rows.iter_mut().for_each(|row| row.push(real(target)));
            let mut rule = ColumnRule::new("[Parameters].[Parameter 1]", "cgoal");
            rule.when_absent = Some("read only by a reference line".into());
            m.columns.push(rule);
        })
    };
    // Absent: the candidate column is left out with the reason, and the rest is compared.
    let report = with_mapping(with_target(100.0));
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(report.ignored_columns.len(), 1);
    assert_eq!(report.ignored_columns[0].side, Side::Candidate);
    assert_eq!(report.ignored_columns[0].column, "cgoal");
    assert!(
        report.ignored_columns[0]
            .reason
            .contains("read only by a reference line"),
        "{report:#?}"
    );
    // Present: compared like any column, so a wrong value fails.
    let mut table = sales();
    table.columns.push(Column {
        field_name: "Goal".to_owned(),
        field_id: Some("[Parameters].[Parameter 1]".to_owned()),
        data_type: "float".to_owned(),
    });
    table.rows.iter_mut().for_each(|row| row.push(real(100.0)));
    let rows: Vec<Vec<Cell>> = sales().rows;
    let compared = |target: f64| {
        let (mut candidate, mut mapping) = mirror(&sales(), rows.clone());
        with_target(target)(&mut candidate, &mut mapping);
        compare_tables(
            "default",
            "W",
            &table,
            &candidate,
            &mapping,
            &G1Options::default(),
        )
    };
    let right = compared(100.0);
    assert_eq!(right.outcome, GateOutcome::Pass, "{right:#?}");
    assert!(right.ignored_columns.is_empty());
    assert_eq!(right.columns[2].candidate.as_deref(), Some("cgoal"));
    assert_eq!(compared(90.0).outcome, GateOutcome::Fail);
    // Without the allowance, the missing column fails the mapping.
    let strict = with_mapping(|c, m| {
        with_target(100.0)(c, m);
        if let Some(rule) = m.columns.last_mut() {
            rule.when_absent = None;
        }
    });
    assert_issue(
        &strict,
        IssueKind::UnknownOracleColumn,
        G1Class::ColumnMapping,
    );
}

/// An order id and the exact sale day as a discrete key (Tableau's `md` derivation), which
/// Tableau's summary data reports as an integer `yyyymmdd`.
fn sold_on(derivation: &str, days: &[i64]) -> OracleTable {
    let mut table = oracle(
        &[("Order Id", "int"), ("Sold On", "int")],
        days.iter()
            .enumerate()
            .map(|(index, day)| {
                vec![
                    Cell::Integer(i64::try_from(index).unwrap()),
                    Cell::Integer(*day),
                ]
            })
            .collect(),
    );
    table.columns[0].field_id = Some("[federated.shop].[none:OrderId:ok]".into());
    table.columns[1].field_id = Some(format!("[federated.shop].[{derivation}:Sold On:ok]"));
    table
}

fn against_dates(table: &OracleTable, dates: &[&str]) -> G1Report {
    let rows = dates
        .iter()
        .enumerate()
        .map(|(index, date)| {
            vec![
                Cell::Integer(i64::try_from(index).unwrap()),
                Cell::date(*date),
            ]
        })
        .collect();
    run_with(
        table,
        rows,
        |c, _| {
            c.columns[0].value_type = Some(ValueType::Integer);
            c.columns[1].value_type = Some(ValueType::Date);
        },
        &G1Options::default(),
    )
}

#[test]
fn an_exact_date_key_reported_as_yyyymmdd_is_compared_with_a_candidate_date() {
    let table = sold_on("md", &[20_211_114, 20_211_115]);
    let report = against_dates(&table, &["2021-11-14", "2021-11-15"]);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(report.columns[1].compare_as, Some(ValueType::Date));
    let report = against_dates(&table, &["2021-11-14", "2021-11-16"]);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert!(report.issues.is_empty(), "{report:#?}");
}

#[test]
fn an_integer_that_names_no_day_or_is_no_exact_date_key_still_fails() {
    // 31 November does not exist: the cell is nonconforming and matches no date.
    let report = against_dates(&sold_on("md", &[20_211_131]), &["2021-12-01"]);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert!(report.classes.contains(&G1Class::CellType), "{report:#?}");
    // Any other integer against a date stays a type conflict.
    let report = against_dates(&sold_on("none", &[20_211_114]), &["2021-11-14"]);
    assert_issue(&report, IssueKind::TypeConflict, G1Class::ColumnMapping);
}

/// One discrete column with Tableau's identifier `oracle_id` and type, mapped by `rule_id`.
fn keyed(oracle_id: &str, data_type: &str, cell: Cell, rule_id: &str) -> G1Report {
    let mut table = oracle(&[("K", data_type)], vec![vec![cell]]);
    table.columns[0].field_id = Some(oracle_id.into());
    run_with(
        &table,
        table.rows.clone(),
        |_, m| m.columns[0].oracle = rule_id.into(),
        &G1Options::default(),
    )
}

#[test]
fn a_discrete_key_code_that_differs_from_tableaus_maps_the_same_column() {
    // A boolean calculation the workbook declares ordinal: Tableau's data names it nominal.
    let report = keyed(
        "[ds].[usr:B:nk]",
        "bool",
        Cell::Boolean(false),
        "[ds].[usr:B:ok]",
    );
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(report.columns[0].oracle, "[ds].[usr:B:nk]");
    // A discrete number the workbook declares nominal: Tableau's data names it ordinal.
    let report = keyed(
        "[ds].[none:N:ok]",
        "int",
        Cell::Integer(3),
        "[ds].[none:N:nk]",
    );
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
}

#[test]
fn another_code_or_another_column_still_fails_the_mapping() {
    for (oracle_id, data_type, cell, rule_id) in [
        // Continuous against discrete: another column instance.
        (
            "[ds].[usr:B:nk]",
            "bool",
            Cell::Boolean(true),
            "[ds].[usr:B:qk]",
        ),
        (
            "[ds].[sum:S:qk]",
            "int",
            Cell::Integer(1),
            "[ds].[sum:S:ok]",
        ),
        // A code that is not the one Tableau gives the type.
        (
            "[ds].[usr:B:ok]",
            "bool",
            Cell::Boolean(true),
            "[ds].[usr:B:nk]",
        ),
        // Another field, or another derivation of the same field.
        (
            "[ds].[usr:B:nk]",
            "bool",
            Cell::Boolean(true),
            "[ds].[usr:C:ok]",
        ),
        ("[ds].[mn:D:ok]", "int", Cell::Integer(1), "[ds].[qr:D:nk]"),
        // Another data source.
        (
            "[ds].[usr:B:nk]",
            "bool",
            Cell::Boolean(true),
            "[other].[usr:B:ok]",
        ),
    ] {
        let report = keyed(oracle_id, data_type, cell, rule_id);
        assert_issue(
            &report,
            IssueKind::UnknownOracleColumn,
            G1Class::ColumnMapping,
        );
    }
}

#[test]
fn an_ignored_rule_with_options_is_an_issue() {
    let table = sales();
    let report = run_with(
        &table,
        table.rows.clone(),
        |c, m| {
            m.columns[1] = ColumnRule::ignored("[sales]", "not migrated");
            m.columns[1].blank_as_zero = true;
            m.ignore_candidate.push(IgnoredCandidate {
                column: c.columns[1].name.clone(),
                reason: "test".into(),
            });
        },
        &G1Options::default(),
    );
    assert_issue(&report, IssueKind::InvalidOption, G1Class::ColumnMapping);
}

#[test]
fn ambiguous_and_unsupported_oracle_columns_are_issues() {
    let mut table = oracle(
        &[("a", "string"), ("b", "spatial")],
        vec![vec![text("x"), text("POINT")]],
    );
    let rows = table.rows.clone();
    let report = run(&table, rows.clone());
    assert_issue(&report, IssueKind::UnsupportedType, G1Class::ColumnMapping);

    table.columns[1].field_id = Some("[a]".into());
    table.columns[1].data_type = "string".into();
    let report = run(&table, rows);
    assert_issue(
        &report,
        IssueKind::AmbiguousOracleColumn,
        G1Class::ColumnMapping,
    );
}

#[test]
fn a_malformed_candidate_is_an_invalid_candidate() {
    let report = with_mapping(|c, _| {
        c.rows[0].pop();
    });
    assert_issue(&report, IssueKind::RaggedRow, G1Class::InvalidCandidate);

    let report = with_mapping(|c, m| {
        c.columns[1].name = "cregion".into();
        m.columns[1].candidate = Some("cregion".into());
    });
    assert!(issue_kinds(&report).contains(&IssueKind::DuplicateCandidateColumn));
    assert!(report.classes.contains(&G1Class::InvalidCandidate));

    let table = sales();
    let options = G1Options {
        max_candidate_rows: 2,
        ..G1Options::default()
    };
    let report = run_with(&table, table.rows.clone(), |_, _| {}, &options);
    assert_issue(&report, IssueKind::TooManyRows, G1Class::InvalidCandidate);
}

#[test]
fn ignored_columns_are_listed_with_their_reasons() {
    let table = sales();
    let rows: Vec<Vec<Cell>> = table
        .rows
        .iter()
        .map(|row| vec![row[0].clone(), text("anything")])
        .collect();
    let report = run_with(
        &table,
        rows,
        |c, m| {
            m.columns[1] = ColumnRule::ignored("[sales]", "a table calculation");
            m.ignore_candidate.push(IgnoredCandidate {
                column: c.columns[1].name.clone(),
                reason: "helper column".into(),
            });
        },
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass);
    assert_eq!(report.ignored_columns.len(), 2);
    assert_eq!(report.ignored_columns[0].side, Side::Oracle);
    assert_eq!(report.ignored_columns[0].reason, "a table calculation");
    assert_eq!(report.ignored_columns[1].side, Side::Candidate);
    assert_eq!(
        report.columns[1].ignored.as_deref(),
        Some("a table calculation")
    );
}

#[test]
fn missing_and_extra_groups_are_reported() {
    let report = run(
        &sales(),
        vec![
            vec![text("east"), real(10.0)],
            vec![text("west"), real(20.0)],
            vec![text("south"), real(30.0)],
        ],
    );
    assert_eq!(
        report.classes,
        vec![G1Class::MissingGroups, G1Class::ExtraGroups]
    );
    let diagnosis = report.diagnosis.unwrap();
    let missing = diagnosis.missing_groups.unwrap();
    assert_eq!((missing.groups, missing.rows), (1, 1));
    assert_eq!(missing.examples[0].key, vec![text("north")]);
    let extra = diagnosis.extra_groups.unwrap();
    assert_eq!(extra.examples[0].key, vec![text("south")]);
    assert_eq!(diagnosis.key_columns, vec!["[region]"]);
    assert_eq!(diagnosis.measure_columns, vec!["[sales]"]);
}

#[test]
fn a_dropped_group_also_fails_the_row_count() {
    let report = run(
        &sales(),
        vec![
            vec![text("east"), real(10.0)],
            vec![text("west"), real(20.0)],
        ],
    );
    assert_eq!(
        report.classes,
        vec![G1Class::RowCount, G1Class::MissingGroups]
    );
    assert_eq!(report.rows.oracle_only, Some(1));
    assert_eq!(report.rows.candidate_only, Some(0));
}

#[test]
fn measure_differences_are_paired_by_key_with_the_largest_differences() {
    let report = run(
        &sales(),
        vec![
            vec![text("east"), real(10.5)],
            vec![text("west"), real(20.0)],
            vec![text("north"), real(33.0)],
        ],
    );
    assert_eq!(report.classes, vec![G1Class::MeasureValues]);
    let measures = report.diagnosis.unwrap().measure_values.unwrap();
    assert_eq!(measures.pairs, 2);
    let column = &measures.columns[0];
    assert_eq!(column.column, "[sales]");
    assert_eq!(column.differing_cells, 2);
    assert_eq!(column.max_absolute_difference, Some(3.0));
    assert_eq!(column.max_relative_difference, Some(3.0 / 33.0));
    assert_eq!(measures.examples[0].key, vec![text("east")]);
    assert_eq!(measures.examples[0].oracle, vec![real(10.0)]);
    assert_eq!(measures.examples[0].candidate, vec![real(10.5)]);
}

#[test]
fn examples_are_capped() {
    let rows: Vec<Vec<Cell>> = (0..20)
        .map(|i| vec![text(&format!("k{i:02}")), real(1.0)])
        .collect();
    let table = oracle(&[("k", "string"), ("v", "float")], rows.clone());
    let changed = rows
        .iter()
        .map(|row| vec![row[0].clone(), real(2.0)])
        .collect();
    let report = run_with(
        &table,
        changed,
        |_, _| {},
        &G1Options {
            example_cap: 3,
            ..G1Options::default()
        },
    );
    let diagnosis = report.diagnosis.unwrap();
    assert_eq!(diagnosis.example_cap, 3);
    let measures = diagnosis.measure_values.unwrap();
    assert_eq!(measures.pairs, 20);
    assert_eq!(measures.examples.len(), 3);
    assert_eq!(measures.examples[0].key, vec![text("k00")]);
}

#[test]
fn a_pure_multiplicity_difference_says_so() {
    let table = oracle(
        &[("k", "string"), ("v", "float")],
        vec![
            vec![text("a"), real(1.0)],
            vec![text("a"), real(1.0)],
            vec![text("b"), real(2.0)],
        ],
    );
    let report = run(
        &table,
        vec![
            vec![text("a"), real(1.0)],
            vec![text("b"), real(2.0)],
            vec![text("b"), real(2.0)],
        ],
    );
    assert_eq!(report.classes, vec![G1Class::Multiplicity]);
    let multiplicity = report.diagnosis.unwrap().multiplicity.unwrap();
    assert_eq!((multiplicity.groups, multiplicity.rows), (2, 2));
    let first = &multiplicity.examples[0];
    assert_eq!(first.key, vec![text("a")]);
    assert_eq!((first.oracle_rows, first.candidate_rows), (2, 1));
    let second = &multiplicity.examples[1];
    assert_eq!((second.oracle_rows, second.candidate_rows), (1, 2));
}

#[test]
fn rows_without_a_counterpart_in_a_shared_group_are_missing_or_extra_rows() {
    let table = oracle(
        &[("k", "string"), ("v", "float")],
        vec![vec![text("a"), real(1.0)], vec![text("a"), real(2.0)]],
    );
    let report = run(&table, vec![vec![text("a"), real(1.0)]]);
    assert_eq!(
        report.classes,
        vec![G1Class::RowCount, G1Class::MissingRows]
    );
    let missing = report.diagnosis.unwrap().missing_rows.unwrap();
    assert_eq!(missing.rows, 1);
    assert_eq!(missing.examples[0].measures, vec![real(2.0)]);

    let report = run(
        &table,
        vec![
            vec![text("a"), real(1.0)],
            vec![text("a"), real(2.0)],
            vec![text("a"), real(3.0)],
        ],
    );
    assert_eq!(report.classes, vec![G1Class::RowCount, G1Class::ExtraRows]);
}

#[test]
fn rows_differing_in_a_key_column_are_missing_and_extra_groups() {
    let table = oracle(
        &[("k", "string"), ("n", "int")],
        vec![
            vec![text("a"), Cell::Integer(1)],
            vec![text("a"), Cell::Integer(2)],
        ],
    );
    let report = run(
        &table,
        vec![
            vec![text("a"), Cell::Integer(1)],
            vec![text("a"), Cell::Integer(3)],
        ],
    );
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        report.classes,
        vec![G1Class::MissingGroups, G1Class::ExtraGroups]
    );
}

#[test]
fn null_against_a_value_in_a_measure_is_null_handling() {
    let report = run(
        &sales(),
        vec![
            vec![text("east"), Cell::Null],
            vec![text("west"), real(20.0)],
            vec![text("north"), real(30.0)],
        ],
    );
    assert_eq!(report.classes, vec![G1Class::NullHandling]);
    let measures = report.diagnosis.unwrap().measure_values.unwrap();
    assert_eq!(measures.columns[0].null_versus_value, 1);
    assert_eq!(measures.columns[0].max_absolute_difference, None);
}

#[test]
fn zero_is_not_null_unless_blank_as_zero_says_so() {
    let table = oracle(
        &[("k", "string"), ("v", "float")],
        vec![vec![text("a"), Cell::Null], vec![text("b"), real(0.0)]],
    );
    let rows = vec![vec![text("a"), real(0.0)], vec![text("b"), Cell::Null]];
    let report = run(&table, rows.clone());
    assert_eq!(report.classes, vec![G1Class::NullHandling]);

    let report = run_with(
        &table,
        rows,
        |_, mapping| mapping.columns[1].blank_as_zero = true,
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert!(report.columns[1].blank_as_zero);
    assert_eq!(
        report.columns[1].blanks_as_zero,
        SideCounts {
            oracle: 1,
            candidate: 1
        }
    );
    assert_eq!(report.notes.len(), 1);
    assert!(report.notes[0].contains("blankAsZero"));
}

#[test]
fn a_null_key_against_an_empty_or_null_text_key_is_a_null_handling_near_miss() {
    let table = oracle(
        &[("k", "string"), ("v", "float")],
        vec![vec![Cell::Null, real(1.0)], vec![text("b"), real(2.0)]],
    );
    for candidate_key in [text(""), text("Null")] {
        let report = run(
            &table,
            vec![
                vec![candidate_key.clone(), real(1.0)],
                vec![text("b"), real(2.0)],
            ],
        );
        assert_eq!(report.classes, vec![G1Class::NullHandling], "{report:#?}");
        let near = report.diagnosis.unwrap().near_misses.unwrap();
        assert_eq!(near.pairs, 1);
        let difference = &near.examples[0].differences[0];
        assert_eq!(difference.hint, G1Class::NullHandling);
        assert_eq!(difference.oracle, Cell::Null);
        assert_eq!(difference.candidate, candidate_key);
    }
}

#[test]
fn case_and_whitespace_differences_are_text_normalization_near_misses() {
    let report = run(
        &sales(),
        vec![
            vec![text("East"), real(10.0)],
            vec![text("west "), real(20.0)],
            vec![text("north"), real(30.0)],
        ],
    );
    assert_eq!(report.classes, vec![G1Class::TextNormalization]);
    let diagnosis = report.diagnosis.unwrap();
    assert!(diagnosis.missing_groups.is_none() && diagnosis.extra_groups.is_none());
    assert_eq!(diagnosis.near_misses.unwrap().pairs, 2);
}

#[test]
fn unicode_forms_are_not_normalized() {
    let table = oracle(&[("k", "string")], vec![vec![text("caf\u{e9}")]]);
    let report = run(&table, vec![vec![text("cafe\u{301}")]]);
    assert_eq!(report.outcome, GateOutcome::Fail);
}

#[test]
fn a_fraction_in_an_integer_column_is_a_cell_type_failure() {
    let table = oracle(
        &[("n", "int")],
        vec![vec![Cell::Integer(3)], vec![Cell::Integer(4)]],
    );
    assert_eq!(
        run(&table, vec![vec![real(3.0)], vec![real(4.0)]]).outcome,
        GateOutcome::Pass
    );
    let report = run(&table, vec![vec![real(3.0)], vec![real(4.000_001)]]);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert!(report.classes.contains(&G1Class::CellType));
    assert_eq!(report.columns[0].nonconforming.candidate, 1);
}

#[test]
fn dates_from_tableau_equal_dax_midnight_date_times() {
    let table = oracle(
        &[("d", "date"), ("t", "date-time")],
        vec![vec![
            Cell::date("2024-02-29"),
            Cell::date_time("2024-02-29T13:45:00.250"),
        ]],
    );
    let report = run(
        &table,
        vec![vec![
            Cell::date_time("2024-02-29T00:00:00"),
            Cell::date_time("2024-02-29T13:45:00.2500001"),
        ]],
    );
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    let report = run(
        &table,
        vec![vec![
            Cell::date_time("2024-02-29T00:00:01"),
            Cell::date_time("2024-02-29T13:45:00.250"),
        ]],
    );
    assert!(report.classes.contains(&G1Class::CellType));
}

#[test]
fn booleans_take_other_encodings_only_when_mapped() {
    let table = oracle(
        &[("b", "bool")],
        vec![vec![Cell::Boolean(true)], vec![Cell::Boolean(false)]],
    );
    let rows = vec![vec![Cell::Integer(1)], vec![Cell::Integer(0)]];
    let report = run(&table, rows.clone());
    assert!(report.classes.contains(&G1Class::CellType));
    let report = run_with(
        &table,
        rows,
        |_, m| m.columns[0].boolean_encoding = Some(BooleanEncoding::ZeroOne),
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass);
    let report = run_with(
        &table,
        vec![vec![text("TRUE")], vec![text("false")]],
        |_, m| m.columns[0].boolean_encoding = Some(BooleanEncoding::Text),
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass);
}

#[test]
fn non_finite_values_equal_only_themselves() {
    let table = oracle(
        &[("k", "string"), ("v", "float")],
        vec![
            vec![text("a"), Cell::real(f64::NAN)],
            vec![text("b"), Cell::real(f64::INFINITY)],
            vec![text("c"), real(-0.0)],
        ],
    );
    let same = vec![
        vec![text("a"), Cell::real(f64::NAN)],
        vec![text("b"), Cell::real(f64::INFINITY)],
        vec![text("c"), real(0.0)],
    ];
    assert_eq!(run(&table, same).outcome, GateOutcome::Pass);
    let report = run(
        &table,
        vec![
            vec![text("a"), real(0.0)],
            vec![text("b"), Cell::real(f64::NEG_INFINITY)],
            vec![text("c"), real(0.0)],
        ],
    );
    assert_eq!(report.classes, vec![G1Class::MeasureValues]);
    let measures = report.diagnosis.unwrap().measure_values.unwrap();
    assert_eq!(measures.columns[0].non_finite, 2);
}

#[test]
fn an_exhausted_matching_budget_is_unresolved_not_a_pass() {
    // Two measures and a crossing that only the exact fallback resolves.
    let table = oracle(
        &[("x", "float"), ("y", "float")],
        vec![vec![real(0.0), real(0.0)], vec![real(0.1), real(1.8)]],
    );
    let rows = vec![vec![real(0.05), real(0.9)], vec![real(0.5), real(-0.5)]];
    let adjust = |_: &mut CandidateTable, m: &mut ColumnMapping| m.absolute_tolerance = Some(1.0);
    let report = run_with(&table, rows.clone(), adjust, &G1Options::default());
    assert_eq!(report.outcome, GateOutcome::Pass);
    let options = G1Options {
        matching_budget: 1,
        ..G1Options::default()
    };
    let report = run_with(&table, rows, adjust, &options);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert!(report.classes.contains(&G1Class::UnresolvedMatching));
    let unresolved = report.diagnosis.unwrap().unresolved.unwrap();
    assert_eq!((unresolved.groups, unresolved.oracle_rows), (1, 2));
}

#[test]
fn a_ragged_oracle_table_is_not_evaluable() {
    let mut table = sales();
    table.rows[1].pop();
    let report = run(&sales(), sales().rows);
    assert_eq!(report.outcome, GateOutcome::Pass);
    let (candidate, mapping) = mirror(&table, sales().rows);
    let report = compare_tables(
        "s",
        "W",
        &table,
        &candidate,
        &mapping,
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::NotEvaluable);
    assert_eq!(
        report.not_evaluable.unwrap().reason,
        NotEvaluableReason::InvalidOracleData
    );
}

// --- Captures -------------------------------------------------------------------------------

fn value(cell: &Value) -> Value {
    json!({"value": cell, "formatted": "shown"})
}

fn captured(rows: &[Vec<Value>]) -> Value {
    json!({
        "status": "captured",
        "columns": [
            {"fieldName": "region", "fieldId": "[region]", "dataType": "string"},
            {"fieldName": "sales", "fieldId": "[sales]", "dataType": "float"}
        ],
        "rowCount": rows.len(),
        "rows": rows.iter().map(|row| row.iter().map(value).collect::<Vec<_>>()).collect::<Vec<_>>(),
    })
}

fn sales_data() -> Value {
    captured(&[
        vec![json!("east"), json!(10)],
        vec![json!(null), json!(0.5)],
    ])
}

fn failed(reason: &str) -> Value {
    json!({"status": "failed", "reason": reason, "message": "it failed"})
}

fn worksheet(name: &str, data: Value) -> Value {
    json!({"name": name, "data": data, "timings": {"readMs": 1}})
}

fn sheet(name: &str, worksheets: Vec<Value>) -> Value {
    json!({"name": name, "sheetType": "dashboard", "worksheets": worksheets, "timings": {}})
}

fn scenario(id: &str, sheets: Vec<Value>) -> Value {
    json!({
        "id": id,
        "steps": [],
        "state": {"activeSheet": "Dash", "parameters": [], "selections": [], "filters": []},
        "sheets": sheets,
        "timings": {"totalMs": 1, "stepsMs": []}
    })
}

fn capture(scenarios: Vec<Value>) -> OracleCapture {
    serde_json::from_value(json!({
        "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
        "source": {
            "viewUrl": "https://example.test/views/Book/Dash",
            "workbook": "Book",
            "initialSheet": "Dash",
            "publishedSheets": [],
            "viewport": {"width": 1, "height": 1}
        },
        "provenance": {
            "capturedAt": "2030-01-01T00:00:00Z",
            "browser": {"name": "b", "version": "1", "userAgent": "u"},
            "harnessVersion": "0",
            "embeddingApi": "https://example.test/api.js"
        },
        "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
        "parameters": [],
        "scenarios": scenarios,
        "diagnostics": []
    }))
    .unwrap()
}

fn sales_candidate() -> Candidate {
    let table: CandidateTable = serde_json::from_value(json!({
        "columns": [{"name": "Region", "type": "text"}, {"name": "Sales"}],
        "rows": [[null, 0.5], ["east", 10.0]]
    }))
    .unwrap();
    let mapping: ColumnMapping = serde_json::from_value(json!({
        "columns": [
            {"oracle": "[region]", "candidate": "Region"},
            {"oracle": "[sales]", "candidate": "Sales"}
        ]
    }))
    .unwrap();
    Candidate { table, mapping }
}

fn reason(report: &G1Report) -> NotEvaluableReason {
    assert_eq!(report.outcome, GateOutcome::NotEvaluable, "{report:#?}");
    report.not_evaluable.as_ref().unwrap().reason
}

#[test]
fn a_worksheet_that_shows_nothing_passes_only_on_a_view_with_nothing_to_draw() {
    let judged = |data: Value| {
        let capture = capture(vec![scenario(
            "default",
            vec![sheet("Dash", vec![worksheet("W", data)])],
        )]);
        evaluate_shows_nothing(&capture, "default", "W", "noMeasureTicked")
    };
    let report = judged(json!({"status": "captured", "columns": [], "rowCount": 0, "rows": []}));
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(
        (report.rows.oracle, report.rows.candidate),
        (Some(0), Some(0))
    );

    let report = judged(sales_data());
    assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
    assert_eq!(
        report.classes,
        vec![G1Class::RowCount, G1Class::MissingRows]
    );
    assert_eq!(report.rows.oracle_only, Some(2));

    // No rows over named columns is a view its data leaves empty: not a confirmation.
    let report = judged(captured(&[]));
    assert_eq!(reason(&report), NotEvaluableReason::EmptyInTableau);

    let report = judged(failed("timeout"));
    assert_eq!(report.outcome, GateOutcome::NotEvaluable, "{report:#?}");
}

#[test]
fn a_capture_worksheet_is_compared_with_its_candidate() {
    let capture = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", sales_data())])],
    )]);
    let options = G1Options::default();
    let report = evaluate(&capture, "default", "W", Some(&sales_candidate()), &options);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    let report = evaluate(&capture, "default", "W", None, &options);
    assert_eq!(reason(&report), NotEvaluableReason::NoCandidate);
    assert_eq!(report.rows.oracle, Some(2));
}

#[test]
fn a_pass_on_no_rows_or_no_compared_column_is_not_evaluable() {
    let options = G1Options::default();
    let empty = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", captured(&[]))])],
    )]);
    let mut nothing = sales_candidate();
    nothing.table.rows.clear();
    let report = evaluate(&empty, "default", "W", Some(&nothing), &options);
    assert_eq!(reason(&report), NotEvaluableReason::EmptyInTableau);
    assert_eq!(
        (report.rows.oracle, report.rows.candidate),
        (Some(0), Some(0))
    );
    assert!(report.classes.is_empty());

    // Rows where Tableau has none are wrong, as before.
    let report = evaluate(&empty, "default", "W", Some(&sales_candidate()), &options);
    assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
    assert!(report.classes.contains(&G1Class::RowCount), "{report:#?}");

    // A view without marks, whose columns Tableau does not name, is empty in Tableau too.
    let unnamed = capture(vec![scenario(
        "default",
        vec![sheet(
            "Dash",
            vec![worksheet(
                "W",
                json!({"status": "captured", "columns": [], "rowCount": 0, "rows": []}),
            )],
        )],
    )]);
    let none = Candidate {
        table: serde_json::from_value(json!({"columns": [], "rows": []})).unwrap(),
        mapping: ColumnMapping::default(),
    };
    let report = evaluate(&unnamed, "default", "W", Some(&none), &options);
    assert_eq!(reason(&report), NotEvaluableReason::EmptyInTableau);

    // Rows that agree in number with every one of Tableau's columns ignored compared nothing.
    let rows = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", sales_data())])],
    )]);
    let ignored: Candidate = Candidate {
        table: serde_json::from_value(json!({"columns": [], "rows": [[], []]})).unwrap(),
        mapping: serde_json::from_value(json!({"columns": [
            {"oracle": "[region]", "ignore": "judged apart"},
            {"oracle": "[sales]", "ignore": "judged apart"}
        ]}))
        .unwrap(),
    };
    let report = evaluate(&rows, "default", "W", Some(&ignored), &options);
    assert_eq!(reason(&report), NotEvaluableReason::NoCellCompared);

    // A key column alone is compared: rows matched on their members are a comparison.
    let mut keys = sales_candidate();
    keys.table.columns.truncate(1);
    for row in &mut keys.table.rows {
        row.truncate(1);
    }
    keys.mapping.columns[1] =
        serde_json::from_value(json!({"oracle": "[sales]", "ignore": "judged apart"})).unwrap();
    let report = evaluate(&rows, "default", "W", Some(&keys), &options);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
}

#[test]
fn every_oracle_problem_is_not_evaluable() {
    let options = G1Options::default();
    let candidate = sales_candidate();
    let check = |capture: &OracleCapture, scenario: &str, expected: NotEvaluableReason| {
        let report = evaluate(capture, scenario, "W", Some(&candidate), &options);
        assert_eq!(reason(&report), expected);
    };
    let good = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", sales_data())])],
    )]);
    check(&good, "other", NotEvaluableReason::ScenarioNotFound);

    let mut failed_scenario = scenario("default", vec![]);
    failed_scenario["failure"] = json!({"reason": "stepFailed", "message": "no effect"});
    check(
        &capture(vec![failed_scenario]),
        "default",
        NotEvaluableReason::ScenarioFailed,
    );

    let elsewhere = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("V", sales_data())])],
    )]);
    check(&elsewhere, "default", NotEvaluableReason::WorksheetNotFound);

    let not_captured = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", failed("timeout"))])],
    )]);
    check(
        &not_captured,
        "default",
        NotEvaluableReason::DataNotCaptured,
    );

    let limited = capture(vec![scenario(
        "default",
        vec![sheet(
            "Dash",
            vec![worksheet("W", failed("rowCountLimited"))],
        )],
    )]);
    check(&limited, "default", NotEvaluableReason::RowLimited);

    let mut capped = sales_data();
    capped["rowLimit"] = json!(2);
    let capped = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", capped)])],
    )]);
    check(&capped, "default", NotEvaluableReason::RowLimited);

    let mut truncated = sales_data();
    truncated["rowCount"] = json!(5);
    let truncated = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", truncated)])],
    )]);
    check(&truncated, "default", NotEvaluableReason::RowLimited);

    let mut ragged = sales_data();
    ragged["rows"][0] = json!([value(&json!("east"))]);
    let ragged = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", ragged)])],
    )]);
    check(&ragged, "default", NotEvaluableReason::InvalidOracleData);

    let other_data = captured(&[
        vec![json!("east"), json!(11)],
        vec![json!(null), json!(0.5)],
    ]);
    let inconsistent = capture(vec![scenario(
        "default",
        vec![
            sheet("Dash", vec![worksheet("W", sales_data())]),
            sheet("Other", vec![worksheet("W", other_data)]),
        ],
    )]);
    check(
        &inconsistent,
        "default",
        NotEvaluableReason::InconsistentVisits,
    );
}

#[test]
fn visits_that_differ_only_by_floating_point_noise_agree_and_others_do_not() {
    // Two visits of one view, numbers from a real capture: Tableau summed in another order on
    // each, so the last bits differ (relative difference up to 3.2e-15) while the formatted
    // values are the same.
    let first = captured(&[
        vec![json!("east"), json!(750_063.340_000_000_2)],
        vec![json!("west"), json!(1_854.623_983_426_821_5)],
    ]);
    let noisy = captured(&[
        vec![json!("west"), json!(1_854.623_983_426_822)],
        vec![json!("east"), json!(750_063.34)],
    ]);
    let visits = |second: Value| {
        capture(vec![scenario(
            "default",
            vec![
                sheet("Dash", vec![worksheet("W", first.clone())]),
                sheet("Other", vec![worksheet("W", second)]),
            ],
        )])
    };
    let candidate: CandidateTable = serde_json::from_value(json!({
        "columns": [{"name": "Region", "type": "text"}, {"name": "Sales"}],
        "rows": [["east", 750_063.34], ["west", 1_854.623_983_426_822]]
    }))
    .unwrap();
    let candidate = Candidate {
        table: candidate,
        mapping: sales_candidate().mapping,
    };
    let report = evaluate(
        &visits(noisy),
        "default",
        "W",
        Some(&candidate),
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");

    // A real difference, even one the formatting hides, is still two different results.
    let different = captured(&[
        vec![json!("east"), json!(750_063.341)],
        vec![json!("west"), json!(1_854.623_983_426_822)],
    ]);
    let report = evaluate(
        &visits(different),
        "default",
        "W",
        Some(&candidate),
        &G1Options::default(),
    );
    assert_eq!(reason(&report), NotEvaluableReason::InconsistentVisits);
}

#[test]
fn several_visits_of_a_worksheet_must_agree_and_failed_ones_are_noted() {
    let reordered = captured(&[
        vec![json!(null), json!(0.5)],
        vec![json!("east"), json!(10)],
    ]);
    let capture = capture(vec![scenario(
        "default",
        vec![
            sheet("Dash", vec![worksheet("W", sales_data())]),
            sheet("Other", vec![worksheet("W", reordered)]),
            sheet("Story", vec![worksheet("W", failed("storyContained"))]),
        ],
    )]);
    let report = evaluate(
        &capture,
        "default",
        "W",
        Some(&sales_candidate()),
        &G1Options::default(),
    );
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(report.notes.len(), 2, "{:?}", report.notes);
    assert!(report.notes[0].contains("tolerated a visit through a story point"));
    assert!(report.notes[1].contains("captured 2 times"));
}

/// A visit through a story point is tolerated exactly when another visit of the worksheet in
/// the scenario has the data; any other failed visit makes the worksheet not evaluable, and only
/// that worksheet.
#[test]
fn only_a_covered_story_point_visit_is_tolerated() {
    let options = G1Options::default();
    let candidates: BTreeMap<(String, String), Candidate> = ["W", "V"]
        .into_iter()
        .map(|w| (("default".to_owned(), w.to_owned()), sales_candidate()))
        .collect();
    let story = |worksheets: Vec<Value>| {
        let mut story = sheet("Dash", worksheets);
        story["storyPoint"] = json!({"story": "Story", "index": 0, "caption": "one"});
        story
    };
    let run = |sheets: Vec<Value>| {
        evaluate_capture(
            &capture(vec![scenario("default", sheets)]),
            &candidates,
            &options,
        )
    };
    let outcomes =
        |result: &G1CaptureReport| -> Vec<(String, GateOutcome, Option<NotEvaluableReason>)> {
            result
                .reports
                .iter()
                .map(|r| {
                    (
                        r.worksheet.clone(),
                        r.outcome,
                        r.not_evaluable.as_ref().map(|n| n.reason),
                    )
                })
                .collect()
        };

    // Covered: both worksheets also have a dashboard visit. The capture passes, and the
    // tolerated visits are listed and noted.
    let covered = run(vec![
        story(vec![
            worksheet("W", failed("storyContained")),
            worksheet("V", failed("storyContained")),
        ]),
        sheet(
            "Dash",
            vec![worksheet("W", sales_data()), worksheet("V", sales_data())],
        ),
    ]);
    assert_eq!(covered.summary.outcome, GateOutcome::Pass, "{covered:#?}");
    assert_eq!(covered.summary.oracle_failures.len(), 2);
    assert!(covered.summary.oracle_failures.iter().all(|f| f.tolerated));
    assert!(
        covered.reports[0].notes[0].contains("story point 0"),
        "{:?}",
        covered.reports[0].notes
    );

    // Not covered: V is shown only by the story point, so it is not evaluable; W still passes.
    let uncovered = run(vec![
        story(vec![
            worksheet("W", failed("storyContained")),
            worksheet("V", failed("storyContained")),
        ]),
        sheet("Dash", vec![worksheet("W", sales_data())]),
    ]);
    assert_eq!(
        outcomes(&uncovered),
        vec![
            ("W".to_owned(), GateOutcome::Pass, None),
            (
                "V".to_owned(),
                GateOutcome::NotEvaluable,
                Some(NotEvaluableReason::DataNotCaptured)
            ),
        ]
    );
    assert_eq!(uncovered.summary.outcome, GateOutcome::NotEvaluable);
    let tolerated: Vec<bool> = uncovered
        .summary
        .oracle_failures
        .iter()
        .map(|f| f.tolerated)
        .collect();
    assert_eq!(tolerated, vec![true, false]);

    // A timeout on one of two visits: the other visit's data is not enough.
    let timeout = run(vec![
        sheet(
            "Dash",
            vec![worksheet("W", sales_data()), worksheet("V", sales_data())],
        ),
        sheet("Other", vec![worksheet("W", failed("timeout"))]),
    ]);
    assert_eq!(
        outcomes(&timeout),
        vec![
            (
                "W".to_owned(),
                GateOutcome::NotEvaluable,
                Some(NotEvaluableReason::DataNotCaptured)
            ),
            ("V".to_owned(), GateOutcome::Pass, None),
        ]
    );
    assert_eq!(timeout.summary.outcome, GateOutcome::NotEvaluable);
    let message = &timeout.reports[0].not_evaluable.as_ref().unwrap().message;
    assert!(
        message.contains("1 other visit(s) were captured"),
        "{message}"
    );

    // A row cap on one of two visits.
    let limited = run(vec![
        sheet(
            "Dash",
            vec![worksheet("W", sales_data()), worksheet("V", sales_data())],
        ),
        sheet("Other", vec![worksheet("W", failed("rowCountLimited"))]),
    ]);
    assert_eq!(
        outcomes(&limited)[0].2,
        Some(NotEvaluableReason::RowLimited)
    );

    // Visits that disagree, with a covered story visit beside them: still inconsistent.
    let other_data = captured(&[
        vec![json!("east"), json!(11)],
        vec![json!(null), json!(0.5)],
    ]);
    let disagree = run(vec![
        story(vec![worksheet("W", failed("storyContained"))]),
        sheet(
            "Dash",
            vec![worksheet("W", sales_data()), worksheet("V", sales_data())],
        ),
        sheet("Other", vec![worksheet("W", other_data)]),
    ]);
    assert_eq!(
        outcomes(&disagree),
        vec![
            (
                "W".to_owned(),
                GateOutcome::NotEvaluable,
                Some(NotEvaluableReason::InconsistentVisits)
            ),
            ("V".to_owned(), GateOutcome::Pass, None),
        ]
    );
}

/// Failures that cannot be attributed to one worksheet make every worksheet of the scenario
/// not evaluable.
#[test]
fn an_unvisited_sheet_or_an_unread_state_makes_the_scenario_not_evaluable() {
    let options = G1Options::default();
    let candidate = sales_candidate();
    let mut unvisited = sheet("Gone", vec![]);
    unvisited["failure"] = json!({"reason": "timeout", "message": "no response"});
    let capture_with_sheet = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", sales_data())]), unvisited],
    )]);
    let report = evaluate(
        &capture_with_sheet,
        "default",
        "W",
        Some(&candidate),
        &options,
    );
    assert_eq!(reason(&report), NotEvaluableReason::SheetNotVisited);

    let mut unread = scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", sales_data())])],
    );
    unread["state"]["filters"] = json!([{
        "worksheet": "V",
        "filters": {"status": "failed", "reason": "apiError", "message": "no filters"}
    }]);
    let capture_with_state = capture(vec![unread]);
    let report = evaluate(
        &capture_with_state,
        "default",
        "W",
        Some(&candidate),
        &options,
    );
    assert_eq!(reason(&report), NotEvaluableReason::StateNotCaptured);
    let failures = capture_failures(&capture_with_state, "default").unwrap();
    assert_eq!(failures.reasons[&FailureReason::ApiError].tolerated, 0);
    assert_eq!(failures.not_evaluable.len(), 1);
    assert_eq!(
        failures.not_evaluable[0].reason,
        NotEvaluableReason::StateNotCaptured
    );
}

#[test]
fn capture_failures_count_each_reason_and_the_worksheets_left_not_evaluable() {
    let mut point = sheet(
        "Dash",
        vec![
            worksheet("W", failed("storyContained")),
            worksheet("V", failed("storyContained")),
        ],
    );
    point["storyPoint"] = json!({"story": "Story", "index": 1, "caption": "two"});
    let capture = capture(vec![
        scenario(
            "default",
            vec![
                point,
                sheet(
                    "Dash",
                    vec![worksheet("W", sales_data()), worksheet("X", sales_data())],
                ),
                sheet("Other", vec![worksheet("X", failed("timeout"))]),
            ],
        ),
        scenario(
            "clean",
            vec![sheet("Dash", vec![worksheet("W", sales_data())])],
        ),
    ]);
    assert_eq!(capture_failures(&capture, "clean"), None);
    let failures = capture_failures(&capture, "default").unwrap();
    let story = failures.reasons[&FailureReason::StoryContained];
    assert_eq!((story.failures, story.tolerated), (2, 1));
    let timeout = failures.reasons[&FailureReason::Timeout];
    assert_eq!((timeout.failures, timeout.tolerated), (1, 0));
    let left: Vec<(&str, NotEvaluableReason)> = failures
        .not_evaluable
        .iter()
        .map(|t| (t.worksheet.as_str(), t.reason))
        .collect();
    assert_eq!(
        left,
        vec![
            ("V", NotEvaluableReason::DataNotCaptured),
            ("X", NotEvaluableReason::DataNotCaptured),
        ]
    );
}

#[test]
fn a_whole_capture_gets_one_report_per_worksheet_and_a_summary() {
    let capture = capture(vec![
        scenario(
            "default",
            vec![sheet(
                "Dash",
                vec![
                    worksheet("W", sales_data()),
                    worksheet("V", sales_data()),
                    worksheet("X", failed("noColumns")),
                ],
            )],
        ),
        scenario(
            "pick",
            vec![sheet("Dash", vec![worksheet("W", sales_data())])],
        ),
    ]);
    let mut wrong = sales_candidate();
    wrong.table.rows[0][1] = real(0.75);
    let candidates: BTreeMap<(String, String), Candidate> = [
        (("default", "W"), sales_candidate()),
        (("default", "V"), wrong),
        (("pick", "W"), sales_candidate()),
        (("pick", "Gone"), sales_candidate()),
        (("missing", "W"), sales_candidate()),
    ]
    .into_iter()
    .map(|((s, w), c)| ((s.to_owned(), w.to_owned()), c))
    .collect();
    let options = G1Options::default();
    let result = evaluate_capture(&capture, &candidates, &options);
    let targets: Vec<(&str, &str, GateOutcome)> = result
        .reports
        .iter()
        .map(|r| (r.scenario.as_str(), r.worksheet.as_str(), r.outcome))
        .collect();
    assert_eq!(
        targets,
        vec![
            ("default", "W", GateOutcome::Pass),
            ("default", "V", GateOutcome::Fail),
            ("default", "X", GateOutcome::NotEvaluable),
            ("pick", "W", GateOutcome::Pass),
            ("pick", "Gone", GateOutcome::NotEvaluable),
            ("missing", "W", GateOutcome::NotEvaluable),
        ]
    );
    let summary = &result.summary;
    assert_eq!(summary.outcome, GateOutcome::Fail);
    assert_eq!(
        (summary.pass, summary.fail, summary.not_evaluable),
        (2, 1, 3)
    );
    assert_eq!(summary.classes.get(&G1Class::MeasureValues), Some(&1));
    let reasons: Vec<NotEvaluableReason> = summary
        .not_evaluable_targets
        .iter()
        .map(|t| t.reason)
        .collect();
    assert_eq!(
        reasons,
        vec![
            NotEvaluableReason::DataNotCaptured,
            NotEvaluableReason::WorksheetNotFound,
            NotEvaluableReason::ScenarioNotFound,
        ]
    );
    assert_eq!(summary.oracle_failures.len(), 1);

    let one_scenario: BTreeMap<String, Candidate> =
        [("W".to_owned(), sales_candidate())].into_iter().collect();
    let reports = evaluate_scenario(&capture, "pick", &one_scenario, &options);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].outcome, GateOutcome::Pass);
}

#[test]
fn a_capture_passes_only_when_everything_passes() {
    let capture = capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet("W", sales_data())])],
    )]);
    let mut candidates = BTreeMap::new();
    let options = G1Options::default();
    assert_eq!(
        evaluate_capture(&capture, &candidates, &options)
            .summary
            .outcome,
        GateOutcome::NotEvaluable
    );
    candidates.insert(("default".to_owned(), "W".to_owned()), sales_candidate());
    assert_eq!(
        evaluate_capture(&capture, &candidates, &options)
            .summary
            .outcome,
        GateOutcome::Pass
    );
    let empty = self::capture(vec![]);
    assert_eq!(
        evaluate_capture(&empty, &BTreeMap::new(), &options)
            .summary
            .outcome,
        GateOutcome::NotEvaluable
    );
}

// --- The layer-null rule --------------------------------------------------------------------

/// Two layers over two weeks: `MAX(When)` is on the card for all layers and Null on every row
/// of the `[py]` layer in the summary data, "Week" on the `[cy]` layer's.
fn layered_capture() -> OracleCapture {
    let cell = |value: Value| json!({"value": value, "formatted": "shown"});
    let rows: Vec<Value> = [
        ("w1", "[py]", None, 5),
        ("w2", "[py]", None, 6),
        ("w1", "[cy]", Some("Week"), 7),
        ("w2", "[cy]", Some("Week"), 8),
    ]
    .into_iter()
    .map(|(week, names, when, value)| {
        json!([
            cell(json!(week)),
            cell(json!(names)),
            cell(json!(when)),
            cell(json!(value))
        ])
    })
    .collect();
    let mut worksheet = worksheet(
        "Trend",
        json!({
            "status": "captured",
            "columns": [
                {"fieldName": "Week", "fieldId": "[ds].[none:Week:nk]", "dataType": "string"},
                {"fieldName": "Measure Names", "fieldId": "[ds].[:Measure Names]",
                 "dataType": "string"},
                {"fieldName": "MAX(When)", "fieldId": "[ds].[max:When:nk]", "dataType": "string"},
                {"fieldName": "SUM(V)", "fieldId": "[ds].[sum:V:qk]", "dataType": "integer"}
            ],
            "rowCount": 4,
            "rows": rows,
        }),
    );
    worksheet["layerNullFields"] = json!([{
        "fieldName": "MAX(When)", "fieldId": "[ds].[max:When:nk]",
        "layer": 0, "layerMeasure": "[py]", "rows": 2
    }]);
    capture(vec![scenario(
        "default",
        vec![sheet("Dash", vec![worksheet])],
    )])
}

#[test]
fn a_capture_says_whether_any_worksheet_has_a_flagged_field() {
    let mut layered = layered_capture();
    assert!(super::layer_null::any_flagged(&layered));
    // Without the listed field and without a visual specification to read it from: none.
    layered.scenarios[0].sheets[0].worksheets[0]
        .layer_null_fields
        .clear();
    assert!(!super::layer_null::any_flagged(&layered));
}

/// Evidence with one hover on the `[py]` layer's mark of week 1 showing `when`.
fn layered_evidence(when: &str) -> EvidenceCapture {
    let value = |field: &str, value: &str| json!({"field": field, "value": {"value": value, "formatted": value}});
    serde_json::from_value(json!({
        "schemaVersion": 3, "viewUrl": "https://example.test/views/Book/Dash",
        "provenance": {
            "capturedAt": "", "browser": {"name": "", "version": "", "userAgent": ""},
            "harnessVersion": "", "embeddingApi": "",
        },
        "viewport": {"width": 1, "height": 1},
        "fonts": {"status": "captured", "value": []},
        "scenarios": [{"id": "default", "totalMs": 0, "sheets": [{
            "name": "Dash", "sheetType": "dashboard", "zones": [],
            "tooltips": {"status": "captured", "value": [{
                "zone": 1, "worksheet": "Trend", "hovered": 1, "shown": 1, "samples": [],
                "hovers": [{
                    "point": {"x": 1.0, "y": 1.0}, "reason": "first", "outcome": "shown",
                    "mark": {"tuple": 1, "pane": [0, 0], "layer": 0, "values": [
                        value("Week", "w1"), value("Measure Names", "[py]"),
                        value("MAX(When)", when), value("SUM(V)", "5")
                    ]}
                }]
            }]}
        }]}],
        "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
    }))
    .unwrap()
}

/// The app's rows: `when` on the `[py]` layer's rows, and `value` for its week 2.
fn layered_candidate(when: Option<&str>, value: f64) -> Candidate {
    let table: CandidateTable = serde_json::from_value(json!({
        "columns": [
            {"name": "Week", "type": "text"}, {"name": "Names", "type": "text"},
            {"name": "When", "type": "text"}, {"name": "V"}
        ],
        "rows": [
            ["w1", "[py]", when, 5.0], ["w2", "[py]", when, value],
            ["w1", "[cy]", "Week", 7.0], ["w2", "[cy]", "Week", 8.0]
        ]
    }))
    .unwrap();
    let mapping: ColumnMapping = serde_json::from_value(json!({
        "columns": [
            {"oracle": "[ds].[none:Week:nk]", "candidate": "Week"},
            {"oracle": "[ds].[:Measure Names]", "candidate": "Names"},
            {"oracle": "[ds].[max:When:nk]", "candidate": "When"},
            {"oracle": "[ds].[sum:V:qk]", "candidate": "V"}
        ]
    }))
    .unwrap();
    Candidate { table, mapping }
}

fn layered(evidence: Option<&EvidenceCapture>, candidate: &Candidate) -> G1Report {
    evaluate_with_evidence(
        &layered_capture(),
        evidence,
        "default",
        "Trend",
        Some(candidate),
        &G1Options::default(),
    )
}

fn verdict(report: &G1Report) -> LayerNullVerdict {
    assert_eq!(report.layer_null.len(), 1, "{report:#?}");
    report.layer_null[0].verdict
}

#[test]
fn a_candidate_that_copies_the_summary_datas_null_passes_as_before() {
    let copied = layered_candidate(None, 6.0);
    let report = layered(None, &copied);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(verdict(&report), LayerNullVerdict::CopiedNull);
    // With hovers showing the value, the pass stands and the note says the app differs there.
    let report = layered(Some(&layered_evidence("Week")), &copied);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(verdict(&report), LayerNullVerdict::CopiedNull);
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("differs from Tableau's view"))
    );
}

#[test]
fn the_listing_layers_value_passes_only_on_a_hover_that_shows_it() {
    let filled = layered_candidate(Some("Week"), 6.0);
    let report = layered(Some(&layered_evidence("Week")), &filled);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    assert_eq!(verdict(&report), LayerNullVerdict::AcceptedOnHover);
    assert_eq!(report.layer_null[0].cells, 2);
    assert_eq!(report.layer_null[0].hovers_agreeing, 1);

    // Without a hover on the layer, equality with the other layer's value proves nothing.
    let report = layered(None, &filled);
    assert_eq!(reason(&report), NotEvaluableReason::LayerNullUnconfirmed);
    assert_eq!(verdict(&report), LayerNullVerdict::NotJudged);
    assert_eq!(report.layer_null[0].candidate_values, 2);

    // A hover that shows another value: the summary data's Null stands, and the app fails.
    let report = layered(Some(&layered_evidence("Other")), &filled);
    assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
    assert_eq!(verdict(&report), LayerNullVerdict::Contradicted);
}

#[test]
fn hovers_of_another_view_confirm_nothing() {
    let mut other = layered_evidence("Week");
    other.view_url = "https://example.test/views/Book/Other".to_owned();
    let report = layered(Some(&other), &layered_candidate(Some("Week"), 6.0));
    assert_eq!(reason(&report), NotEvaluableReason::LayerNullUnconfirmed);
    assert_eq!(verdict(&report), LayerNullVerdict::NotJudged);
    assert_eq!(report.layer_null[0].hovers_agreeing, 0);
}

#[test]
fn a_difference_elsewhere_fails_under_the_rule() {
    // Left out, the unconfirmed cells hide nothing else.
    let report = layered(None, &layered_candidate(Some("Week"), 60.0));
    assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
    assert_eq!(verdict(&report), LayerNullVerdict::NotJudged);
    let report = layered(
        Some(&layered_evidence("Week")),
        &layered_candidate(Some("Week"), 60.0),
    );
    assert_eq!(report.outcome, GateOutcome::Fail, "{report:#?}");
    assert_eq!(verdict(&report), LayerNullVerdict::Unmatched);
}
