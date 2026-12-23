//! Comparison of a source-neutral reference with an app query via G1's table matcher.
//!
//! The caller supplies complete, semantically aligned projections with native cells and no
//! technical columns. The report consumer must handle decoding unknown types, lossless decimal
//! rescaling, decimal/real comparison, exact real keys, total bands and per-measure evidence
//! counts. This matcher refuses real-to-real keys and mixed pairs not listed below rather than
//! applying Tableau coercions or treating distinct native types as interchangeable.

use std::collections::BTreeMap;

use rfm_ir::gates::temporal::{parse_date, parse_date_time};
use rfm_ir::gates::{
    CandidateColumn, CandidateTable, Cell, ColumnMapping, ColumnRule, G1Class, G1Report,
    GateOutcome, Issue, IssueKind, NotEvaluable, NotEvaluableReason, ReportVisualReason, RowCounts,
};
use rfm_ir::oracle::Column;

use crate::gates::g1::{G1Options, OracleTable, compare_tables};

/// The comparison type of native reference cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceType {
    /// A boolean.
    Bool,
    /// Text.
    Text,
    /// A signed 64-bit integer.
    I64,
    /// Fixed decimal, carried as signed scale-4 integer units on both sides.
    Decimal4,
    /// A finite real.
    F64,
    /// A calendar date.
    Date,
    /// A wall-clock date and time.
    DateTime,
}

impl ReferenceType {
    const fn oracle_name(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Text => "string",
            Self::I64 | Self::Decimal4 => "int",
            Self::F64 => "float",
            Self::Date => "date",
            Self::DateTime => "date-time",
        }
    }

    fn accepts(self, cell: &Cell) -> bool {
        match (self, cell) {
            (_, Cell::Null)
            | (Self::Bool, Cell::Boolean(_))
            | (Self::Text, Cell::Text(_))
            | (Self::I64 | Self::Decimal4, Cell::Integer(_)) => true,
            (Self::Date, Cell::Date { date }) => parse_date(date).is_some(),
            (Self::DateTime, Cell::DateTime { date_time }) => parse_date_time(date_time).is_some(),
            (Self::F64, Cell::Real(value)) => value.is_finite(),
            _ => false,
        }
    }
}

/// One reference column, named by its semantic projection rather than a Tableau field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceColumn {
    /// Unique source-neutral column identifier.
    pub id: String,
    /// Comparison type.
    pub value_type: ReferenceType,
    /// Whether this column is a measure rather than a grouping key.
    pub measure: bool,
}

/// Reference data for one comparison at an already-established scope and grain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReferenceTable {
    /// Columns in row order.
    pub columns: Vec<ReferenceColumn>,
    /// Native cells in column order. Decimal4 uses [`Cell::Integer`], not a double.
    pub rows: Vec<Vec<Cell>>,
}

/// The outcome after requiring actual measure evidence for a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceOutcome {
    /// The compared measures matched.
    Matched {
        /// Every compared measure cell was null.
        trivial: bool,
    },
    /// The tables did not match.
    Failed,
    /// The matching budget was spent without a decisive mismatch.
    MatchingUndecided,
    /// G1 could not evaluate the tables.
    NotEvaluable,
    /// Both sides had no rows.
    Empty,
    /// The tables matched, but no measure cell was compared.
    NoCellCompared,
}

impl ReferenceOutcome {
    /// Classify a nonpassing match from its classes. A spent budget, alone or with only
    /// `cellType` (which alone proves no difference), holds the visual. A mismatch the matcher
    /// established still fails. Once the budget is spent, later groups with several real measures
    /// are not decided, so a plain difference there is held too.
    #[must_use]
    pub fn classify_mismatches(classes: &[G1Class]) -> (Self, Vec<ReportVisualReason>) {
        let outcome = Self::mismatch_outcome(classes);
        (outcome, outcome.mismatch_reasons(classes))
    }

    fn mismatch_outcome(classes: &[G1Class]) -> Self {
        if classes.contains(&G1Class::UnresolvedMatching)
            && classes
                .iter()
                .all(|class| matches!(class, G1Class::UnresolvedMatching | G1Class::CellType))
        {
            Self::MatchingUndecided
        } else {
            Self::Failed
        }
    }

    fn mismatch_reasons(self, classes: &[G1Class]) -> Vec<ReportVisualReason> {
        if self == Self::MatchingUndecided {
            return vec![ReportVisualReason::MatchingUndecided];
        }
        let mut classes = classes.to_vec();
        classes.sort_unstable();
        classes.dedup();
        classes
            .into_iter()
            .map(ReportVisualReason::Mismatch)
            .collect()
    }

    /// The reason codes for this outcome and its accompanying matcher report, without any
    /// diagnostic text. For failures, distinct matcher classes are retained in declaration order.
    #[must_use]
    pub fn visual_reasons(self, report: &G1Report) -> Vec<ReportVisualReason> {
        let mut reasons = self.mismatch_reasons(&report.classes);
        let other = match self {
            Self::Empty => Some(ReportVisualReason::BothTablesEmpty),
            Self::NoCellCompared => Some(ReportVisualReason::NoCellCompared),
            Self::NotEvaluable
                if report
                    .not_evaluable
                    .as_ref()
                    .is_some_and(|why| why.reason == NotEvaluableReason::InvalidOracleData) =>
            {
                Some(ReportVisualReason::InvalidReference)
            }
            _ => None,
        };
        if let Some(reason) = other {
            reasons.insert(0, reason);
        }
        reasons
    }
}

impl ReferenceTable {
    /// Compare by semantic column ID and role, using the unchanged G1 matcher. Same native
    /// types match exactly except finite real measures, which use G1's tolerance. A date and
    /// date-time match at midnight; an integer and real match only exactly within ±2^53.
    /// Decimals must already be in scale-4 units on both sides. The returned G1 diagnostics
    /// are not a scorecard payload. For `MatchingUndecided`, the returned `G1Report` retains
    /// `GateOutcome::Fail`; the `Empty` and `NoCellCompared` holds instead set it to not evaluable.
    #[must_use]
    pub fn compare(
        &self,
        scenario: &str,
        visual: &str,
        candidate: &Self,
        options: &G1Options,
    ) -> (ReferenceOutcome, G1Report) {
        let columns = match self.aligned_columns(candidate) {
            Ok(columns) => columns,
            Err((issue, invalid_reference)) => {
                let mut report = G1Report {
                    scenario: scenario.to_owned(),
                    worksheet: visual.to_owned(),
                    outcome: GateOutcome::Fail,
                    not_evaluable: None,
                    classes: vec![G1Class::ColumnMapping],
                    rows: RowCounts {
                        oracle: u64::try_from(self.rows.len()).ok(),
                        candidate: u64::try_from(candidate.rows.len()).ok(),
                        ..RowCounts::default()
                    },
                    columns: Vec::new(),
                    ignored_columns: Vec::new(),
                    issues: vec![issue],
                    notes: Vec::new(),
                    layer_null: Vec::new(),
                    diagnosis: None,
                };
                if invalid_reference {
                    report.outcome = GateOutcome::NotEvaluable;
                    report.classes.clear();
                    report.not_evaluable = Some(NotEvaluable {
                        reason: NotEvaluableReason::InvalidOracleData,
                        message: report.issues[0].message.clone(),
                    });
                    return (ReferenceOutcome::NotEvaluable, report);
                }
                return (ReferenceOutcome::Failed, report);
            }
        };
        let mapping = ColumnMapping::new(
            self.columns
                .iter()
                .map(|column| ColumnRule::new(&column.id, &column.id))
                .collect(),
        );
        let oracle = OracleTable {
            columns,
            rows: self.rows.clone(),
        };
        let app = CandidateTable {
            columns: candidate
                .columns
                .iter()
                .map(|column| CandidateColumn::new(&column.id))
                .collect(),
            rows: candidate.rows.clone(),
        };
        let mut report = compare_tables(scenario, visual, &oracle, &app, &mapping, options);
        if report.outcome == GateOutcome::Pass && self.rows.is_empty() && app.rows.is_empty() {
            hold(&mut report, "both tables have no rows");
            return (ReferenceOutcome::Empty, report);
        }
        let outcome = match report.outcome {
            GateOutcome::Fail => ReferenceOutcome::mismatch_outcome(&report.classes),
            GateOutcome::Pass => {
                let measures: Vec<usize> = self
                    .columns
                    .iter()
                    .zip(&report.columns)
                    .enumerate()
                    .filter(|(_, (column, compared))| column.measure && compared.ignored.is_none())
                    .map(|(index, _)| index)
                    .collect();
                if measures.is_empty() {
                    hold(&mut report, "no measure cell was compared");
                    ReferenceOutcome::NoCellCompared
                } else {
                    ReferenceOutcome::Matched {
                        trivial: self
                            .rows
                            .iter()
                            .all(|row| measures.iter().all(|index| row[*index].is_null())),
                    }
                }
            }
            GateOutcome::NotEvaluable => ReferenceOutcome::NotEvaluable,
        };
        (outcome, report)
    }

    fn aligned_columns(&self, candidate: &Self) -> Result<Vec<Column>, (Issue, bool)> {
        fn index(
            table: &ReferenceTable,
            reference: bool,
        ) -> Result<BTreeMap<&str, usize>, (Issue, bool)> {
            let mut ids = BTreeMap::new();
            for (index, column) in table.columns.iter().enumerate() {
                if ids.insert(column.id.as_str(), index).is_some() {
                    let kind = if reference {
                        IssueKind::AmbiguousOracleColumn
                    } else {
                        IssueKind::DuplicateCandidateColumn
                    };
                    return Err((
                        issue(kind, &column.id, "duplicate column ID".to_owned()),
                        reference,
                    ));
                }
                if table
                    .rows
                    .iter()
                    .filter_map(|row| row.get(index))
                    .any(|cell| !column.value_type.accepts(cell))
                {
                    return Err((
                        issue(
                            IssueKind::TypeConflict,
                            &column.id,
                            format!("cell does not conform to {:?}", column.value_type),
                        ),
                        reference,
                    ));
                }
            }
            Ok(ids)
        }

        let reference_ids = index(self, true)?;
        let app_ids = index(candidate, false)?;
        for column in &candidate.columns {
            if !reference_ids.contains_key(column.id.as_str()) {
                return Err((
                    issue(
                        IssueKind::UnmappedCandidateColumn,
                        &column.id,
                        "candidate column has no reference column".to_owned(),
                    ),
                    false,
                ));
            }
        }
        self.columns.iter().enumerate().map(|(i, reference)| {
            let id = reference.id.as_str();
            let Some(&j) = app_ids.get(id) else {
                return Err((issue(IssueKind::UnknownCandidateColumn, id, "required candidate column is missing".to_owned()), false));
            };
            let app = &candidate.columns[j];
            let left = reference.value_type;
            let right = app.value_type;
            let conflict = |message| (issue(IssueKind::TypeConflict, id, message), false);
            if reference.measure != app.measure {
                return Err(conflict("key and measure roles differ".to_owned()));
            }
            let ty = match (left, right) {
                (ReferenceType::F64, ReferenceType::F64) if !reference.measure => {
                    return Err(conflict("exact real keys are not supported".to_owned()));
                }
                (a, b) if a == b => a,
                (ReferenceType::I64, ReferenceType::F64) | (ReferenceType::F64, ReferenceType::I64) => {
                    let integers = if left == ReferenceType::I64 { (&self.rows, i) } else { (&candidate.rows, j) };
                    if integers.0.iter().filter_map(|row| row.get(integers.1)).any(|cell| {
                        matches!(cell, Cell::Integer(value) if value.unsigned_abs() > (1_u64 << 53))
                    }) {
                        return Err(conflict("mixed real/integer comparison exceeds the exact integer range".to_owned()));
                    }
                    // The G1 integer reader rejects fractional reals and reals outside ±2^53.
                    ReferenceType::I64
                }
                (ReferenceType::Date, ReferenceType::DateTime) | (ReferenceType::DateTime, ReferenceType::Date) => left,
                _ => return Err(conflict(format!("incompatible native types: {left:?} and {right:?}"))),
            };
            Ok(Column {
                field_name: id.to_owned(),
                field_id: Some(id.to_owned()),
                data_type: ty.oracle_name().to_owned(),
            })
        }).collect()
    }
}

fn issue(kind: IssueKind, column: &str, message: String) -> Issue {
    Issue {
        kind,
        column: Some(column.to_owned()),
        message,
    }
}

fn hold(report: &mut G1Report, message: &str) {
    report.outcome = GateOutcome::NotEvaluable;
    report.not_evaluable = Some(NotEvaluable {
        reason: NotEvaluableReason::NoCellCompared,
        message: message.to_owned(),
    });
}
