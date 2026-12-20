//! Live self-check: G1 on real Tableau captures against themselves.
//!
//! Ignored by default because it needs a Chromium-family browser and network access to Tableau
//! Public. Run with:
//!
//! ```text
//! cargo test -p rfm-validate --lib live_tests -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! It captures one small corpus sample, turns each worksheet's own data into a candidate table
//! the way a DAX result would carry it (dates as midnight date-times, numbers as reals, rows in
//! a shuffled order), and asserts that G1 passes, then that seeded perturbations fail with the
//! expected classification. It prints only counts and type names, and writes nothing to disk.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::gates::{
    CandidateColumn, CandidateTable, Cell, ColumnMapping, ColumnRule, G1Class, GateOutcome,
};
use rfm_ir::oracle::{DataCapture, OracleCapture};

use super::plan::oracle_id;
use super::properties::{SplitMix64, dax_like};
use super::{Candidate, G1Options, evaluate, evaluate_capture, oracle_data};

fn capture(id: &str) -> OracleCapture {
    let url = rfm_testkit::corpus::manifest()
        .get(id)
        .unwrap_or_else(|| panic!("no corpus entry `{id}`"))
        .source_page
        .clone();
    let mut request = crate::oracle::CaptureRequest::new(url);
    request.options.visual_spec = false;
    crate::oracle::capture(&request).unwrap_or_else(|e| panic!("capture failed: {e}"))
}

fn kind(cell: &Cell) -> &'static str {
    match cell {
        Cell::Null => "null",
        Cell::Boolean(_) => "boolean",
        Cell::Integer(_) => "integer",
        Cell::Real(_) => "real",
        Cell::Text(_) => "text",
        Cell::Date { .. } => "date",
        Cell::DateTime { .. } => "dateTime",
        Cell::NonFinite { .. } => "nonFinite",
    }
}

/// The candidate for a worksheet: its own oracle data as a DAX result would carry it.
fn self_candidate(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
    seed: u64,
) -> Option<Candidate> {
    let data = oracle_data(capture, scenario, worksheet).ok()?;
    let ids: Vec<&str> = data.table.columns.iter().map(oracle_id).collect();
    let unique: BTreeSet<&str> = ids.iter().copied().collect();
    if unique.len() != ids.len() {
        eprintln!("{scenario}/{worksheet}: duplicate column identifiers; skipped");
        return None;
    }
    let names: Vec<String> = (0..ids.len()).map(|index| format!("c{index}")).collect();
    let mut rows: Vec<Vec<Cell>> = data
        .table
        .rows
        .iter()
        .map(|row| row.iter().map(dax_like).collect())
        .collect();
    SplitMix64::new(seed).shuffle(&mut rows);
    Some(Candidate {
        table: CandidateTable {
            columns: names.iter().map(CandidateColumn::new).collect(),
            rows,
        },
        mapping: ColumnMapping::new(
            ids.iter()
                .zip(&names)
                .map(|(id, name)| ColumnRule::new(*id, name))
                .collect(),
        ),
    })
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn g1_passes_real_captures_against_themselves_and_fails_perturbations() {
    let capture = capture("lod");
    let mut candidates = BTreeMap::new();
    let mut types: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
    for scenario in &capture.scenarios {
        for sheet in &scenario.sheets {
            for worksheet in &sheet.worksheets {
                if let DataCapture::Captured(data) = &worksheet.data {
                    for row in &data.rows {
                        for (column, value) in data.columns.iter().zip(row) {
                            types
                                .entry(column.data_type.clone())
                                .or_default()
                                .insert(kind(&Cell::from(&value.value)));
                        }
                    }
                }
                let key = (scenario.id.clone(), worksheet.name.clone());
                if !candidates.contains_key(&key)
                    && let Some(candidate) =
                        self_candidate(&capture, &scenario.id, &worksheet.name, 11)
                {
                    candidates.insert(key, candidate);
                }
            }
        }
    }
    eprintln!("Tableau type -> native value kinds seen: {types:?}");

    let options = G1Options::default();
    let result = evaluate_capture(&capture, &candidates, &options);
    for report in &result.reports {
        eprintln!(
            "{} rows, {} columns: {}",
            report.rows.oracle.unwrap_or_default(),
            report.columns.len(),
            report.outcome
        );
        assert_ne!(report.outcome, GateOutcome::Fail, "{report:#?}");
    }
    assert!(result.summary.pass > 0, "{:#?}", result.summary);
    assert_eq!(result.summary.fail, 0);

    let mut random = SplitMix64::new(12);
    let mut perturbed = 0;
    for ((scenario, worksheet), candidate) in &candidates {
        let rows = &candidate.table.rows;
        if rows.len() < 2 {
            continue;
        }
        // A measure cell moved well beyond the tolerance.
        let reals: Vec<(usize, usize)> = (0..rows.len())
            .flat_map(|row| (0..rows[row].len()).map(move |column| (row, column)))
            .filter(|&(row, column)| {
                matches!(rows[row][column], Cell::Real(_))
                    && oracle_float(&capture, scenario, worksheet, column)
            })
            .collect();
        if !reals.is_empty() {
            let (row, column) = reals[random.below(reals.len())];
            let mut changed = candidate.clone();
            let Cell::Real(value) = changed.table.rows[row][column] else {
                unreachable!()
            };
            changed.table.rows[row][column] = Cell::Real(value.mul_add(1.01, 1.0));
            let report = evaluate(&capture, scenario, worksheet, Some(&changed), &options);
            assert_eq!(report.outcome, GateOutcome::Fail);
            assert_eq!(report.classes, vec![G1Class::MeasureValues], "{report:#?}");
            perturbed += 1;
        }
        // A dropped row.
        let mut dropped = candidate.clone();
        dropped.table.rows.remove(random.below(rows.len()));
        let report = evaluate(&capture, scenario, worksheet, Some(&dropped), &options);
        assert_eq!(report.outcome, GateOutcome::Fail);
        assert!(report.classes.contains(&G1Class::RowCount), "{report:#?}");
        assert!(
            [
                G1Class::MissingGroups,
                G1Class::MissingRows,
                G1Class::Multiplicity
            ]
            .iter()
            .any(|class| report.classes.contains(class)),
            "{report:#?}"
        );
        // A duplicated row.
        let mut duplicated = candidate.clone();
        let row = duplicated.table.rows[random.below(rows.len())].clone();
        duplicated.table.rows.push(row);
        let report = evaluate(&capture, scenario, worksheet, Some(&duplicated), &options);
        assert_eq!(
            report.classes,
            vec![G1Class::RowCount, G1Class::Multiplicity],
            "{report:#?}"
        );
    }
    assert!(perturbed > 0, "the sample has measure columns");
}

fn oracle_float(capture: &OracleCapture, scenario: &str, worksheet: &str, column: usize) -> bool {
    oracle_data(capture, scenario, worksheet)
        .is_ok_and(|data| data.table.columns[column].data_type == "float")
}
