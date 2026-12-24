use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use rfm_ir::gates::{Cell, G1Class, ReportVisualOutcome as Outcome, ReportVisualReason as Reason};
use rfm_validate::gates::g1::G1Options;
use rfm_validate::reference::ReferenceOutcome;

use super::capture::{
    Column, ColumnRole, MAX_COLUMNS, MAX_ROWS, MAX_TEXT, NativeType, RowRole, SortKey, Status,
    Visual, WindowMode, native_cell,
};

pub(super) mod matching;
mod seam;
#[cfg(test)]
mod seam_tests;
mod window;
use matching::{Comparison, compare};
pub use window::WindowCheck;

/// Identity of a semantic projection, not its result alias or ordinal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection<'a> {
    /// A grouping column.
    Group,
    /// A model measure.
    Measure,
    /// An aggregation of a model column: `SUM`, `AVERAGE`, `MIN`, `MAX`, `COUNTA`,
    /// or `DISTINCTCOUNT` (case-sensitive).
    Aggregate(&'a str),
}

/// Build an unambiguous semantic projection ID. A grouping column, a model measure, and
/// different aggregations of the same column have different IDs.
/// Capture and candidate IDs are limited to 512 UTF-8 bytes.
#[must_use]
pub fn projection_id(table: &str, field: &str, projection: Projection<'_>) -> String {
    let (kind, function) = match projection {
        Projection::Group => ("group", None),
        Projection::Measure => ("measure", None),
        Projection::Aggregate(function) => ("aggregate", Some(function)),
    };
    serde_json::json!([kind, table, field, function]).to_string()
}

/// A checked native projection at displayed grain. The caller must omit technical columns.
#[derive(Clone)]
pub struct NativeTable {
    pub(super) columns: Vec<Column>,
    pub(super) rows: Vec<NativeRow>,
}

/// One native row. A total band is explicit and is never inferred from nulls.
#[derive(Clone)]
pub struct NativeRow {
    /// Detail, subtotal or grand total.
    pub role: RowRole,
    /// Retained key IDs; empty for detail and grand total.
    pub level: BTreeSet<String>,
    /// Cells in column order. Decimal4 uses signed scale-four units in `Cell::Integer`.
    pub cells: Vec<Cell>,
}

impl fmt::Debug for NativeTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeTable")
            .field("column_count", &self.columns.len())
            .field("row_count", &self.rows.len())
            .finish()
    }
}

impl fmt::Debug for NativeRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeRow")
            .field("role", &self.role)
            .field("cell_count", &self.cells.len())
            .finish()
    }
}

/// The caller's independently obtained result for this visual only.
#[derive(Debug, Clone)]
pub enum Candidate {
    /// The app returned a complete native table.
    Complete {
        /// App rows and semantic projection.
        table: NativeTable,
        /// Independent, untruncated full-grain nonblank group count for this visual.
        full_count: Option<usize>,
    },
    /// An independent hold (`UnsupportedType`, `UnsupportedState`, `ClockDependent`,
    /// `RevisionMismatch`, `UnpublishedRevision`, `CompletenessUndecided`, or `QueryNotRun`).
    /// Do not supply a mismatch, a query failure, or a comparison result here.
    Held(Reason),
    /// A refusal, timeout or memory limit on the attested model with an unchanged refresh.
    /// Use `AppQueryRefused`, `QueryTimedOut`, `QueryMemoryLimit`, or
    /// `Mismatch(InvalidCandidate)` when the native table could not be constructed.
    Failed(Reason),
}

/// Counts from one measure's aligned cell pairs, without native values.
#[derive(Debug, Default)]
pub struct MeasureStats {
    /// Number of aligned cell pairs included in these statistics.
    pub compared: usize,
    /// Pairs equal after exact type alignment, including null/null.
    pub identical: usize,
    /// Non-null pairs with different native types.
    pub mixed: usize,
    /// Maximum absolute numeric difference in native value units, if any numeric pair aligned.
    /// Opposite extreme real values can give positive infinity.
    pub largest_difference: Option<f64>,
    /// Only one-to-one pairs established by the alignment, not its diagnostic residuals.
    pub established: MeasureEvidence,
}

/// Card denominators observed at the existing native alignment.
#[derive(Debug, Default)]
pub struct MeasureEvidence {
    /// Pairs with the same key and role.
    pub compared: usize,
    /// Such pairs in the detail band.
    pub detail: usize,
    /// Exactly equal cell pairs, including BLANK/BLANK.
    pub identical: usize,
    /// Pairs with a non-BLANK cell on either side.
    pub non_null: usize,
    /// Non-BLANK pairs with different types.
    pub mixed: usize,
    /// Maximum absolute numeric difference in native value units.
    pub largest_difference: Option<f64>,
}

/// Row coverage of a native statistics comparison. These counts include total bands.
#[derive(Debug, Default)]
pub struct StatisticsCoverage {
    /// Number of aligned row pairs, whether equal or unequal.
    pub paired: usize,
    /// Reference rows with no aligned partner, including unalignable schemas and skipped groups.
    pub omitted_reference: usize,
    /// Candidate rows with no aligned partner, including rows outside a reduced sample.
    pub omitted_candidate: usize,
    /// Omitted reference rows in groups that exceeded the local budget.
    pub budget_reference: usize,
    /// Omitted candidate rows in groups that exceeded the local budget.
    pub budget_candidate: usize,
}

/// A value verdict and non-cell counts. This does not carry any raw data.
#[derive(Debug)]
pub struct VisualComparison {
    /// The visual's value verdict.
    pub outcome: Outcome,
    /// Distinct, stable reasons for a hold or failure.
    pub reasons: Vec<Reason>,
    /// The matched measures were all null.
    pub trivial: bool,
    /// Number of reference rows, when read.
    pub reference_rows: Option<usize>,
    /// Number of complete app rows, when read.
    pub candidate_rows: Option<usize>,
    /// Per-measure statistics for the aligned rows, indexed by semantic projection.
    pub measures: BTreeMap<String, MeasureStats>,
    /// Pairing coverage, if a native statistics comparison was attempted.
    pub statistics_coverage: Option<StatisticsCoverage>,
    /// The completed native alignment and shared matcher reached different verdicts.
    /// The shared verdict is authoritative.
    pub matcher_disagrees: bool,
}

impl VisualComparison {
    pub(super) fn new(outcome: Outcome, reasons: Vec<Reason>) -> Self {
        Self {
            outcome,
            reasons,
            trivial: false,
            reference_rows: None,
            candidate_rows: None,
            measures: BTreeMap::new(),
            statistics_coverage: None,
            matcher_disagrees: false,
        }
    }

    pub(super) fn hold(reason: Reason) -> Self {
        Self::new(Outcome::ProducedNotCompared, vec![reason])
    }

    fn mismatch(class: G1Class) -> Self {
        Self::new(Outcome::ProducedValuesFailed, vec![Reason::Mismatch(class)])
    }
}

impl NativeTable {
    /// Validate the caller's native rows without padding or dropping any cell.
    ///
    /// # Errors
    /// `InvalidCandidate` for an invalid schema, row band, or more than 64 columns or
    /// 20,000 rows; `UnsupportedType` for an unreadable type or cell.
    pub fn new(columns: Vec<Column>, rows: Vec<NativeRow>) -> Result<Self, Reason> {
        let invalid = Reason::Mismatch(G1Class::InvalidCandidate);
        if columns.len() > MAX_COLUMNS || rows.len() > MAX_ROWS {
            return Err(invalid);
        }
        let ids = columns
            .iter()
            .map(|c| c.id.as_str())
            .collect::<BTreeSet<_>>();
        let keys = columns
            .iter()
            .filter(|c| c.role == ColumnRole::Key)
            .map(|c| c.id.as_str())
            .collect::<BTreeSet<_>>();
        if ids.len() != columns.len()
            || ids
                .iter()
                .any(|id| id.is_empty() || id.len() > 512 || id.chars().any(char::is_control))
        {
            return Err(invalid);
        }
        if columns.iter().any(|c| c.ty == NativeType::Unread) {
            return Err(Reason::UnsupportedType);
        }
        for row in &rows {
            let level_ok = match row.role {
                RowRole::Detail | RowRole::GrandTotal => row.level.is_empty(),
                RowRole::Subtotal => {
                    !row.level.is_empty()
                        && row.level.len() < keys.len()
                        && row.level.iter().all(|id| keys.contains(id.as_str()))
                }
            };
            if !level_ok || row.cells.len() != columns.len() {
                return Err(invalid);
            }
            for (column, cell) in columns.iter().zip(&row.cells) {
                if column.role == ColumnRole::Key
                    && row.role != RowRole::Detail
                    && !row.level.contains(&column.id)
                    && !matches!(cell, Cell::Null)
                {
                    return Err(invalid);
                }
                if matching::atom(cell, column.ty).is_none()
                    || matches!(cell, Cell::Text(text) if text.len() > MAX_TEXT)
                {
                    return Err(Reason::UnsupportedType);
                }
            }
        }
        Ok(Self { columns, rows })
    }

    /// Read native values from a captured visual, preserving nulls and total bands.
    ///
    /// This does not attest a candidate: use the independently obtained query result
    /// as the app's input, not a copy of the reference.
    ///
    /// # Errors
    /// When a declared type or native atom cannot be read losslessly.
    pub fn from_capture(visual: &Visual) -> Result<Self, Reason> {
        let visual = &visual.record;
        if visual.columns.iter().any(|c| c.ty == NativeType::Unread) {
            return Err(Reason::UnsupportedType);
        }
        let rows = visual
            .rows
            .iter()
            .map(|r| {
                let cells = visual
                    .columns
                    .iter()
                    .zip(&r.cells)
                    .map(|(c, value)| native_cell(c.ty, value).ok_or(Reason::UnsupportedType))
                    .collect::<Result<_, _>>()?;
                Ok(NativeRow {
                    role: r.role,
                    level: r.level.iter().flatten().cloned().collect(),
                    cells,
                })
            })
            .collect::<Result<_, Reason>>()?;
        Ok(Self {
            columns: visual.columns.clone(),
            rows,
        })
    }

    fn detail_groups(&self) -> usize {
        let has_measures = self.columns.iter().any(|c| c.role == ColumnRole::Measure);
        self.rows
            .iter()
            .filter(|r| r.role == RowRole::Detail)
            .filter_map(|row| {
                let cells = self.columns.iter().zip(&row.cells);
                if has_measures
                    && !cells.clone().any(|(c, cell)| {
                        c.role == ColumnRole::Measure && !matches!(cell, Cell::Null)
                    })
                {
                    return None;
                }
                cells
                    .filter(|(c, _)| c.role == ColumnRole::Key)
                    .map(|(c, value)| matching::atom(value, c.ty))
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<BTreeSet<_>>()
            .len()
    }

    fn bands(&self) -> BTreeMap<(RowRole, &BTreeSet<String>), usize> {
        let mut result = BTreeMap::new();
        for row in &self.rows {
            if row.role != RowRole::Detail {
                *result.entry((row.role, &row.level)).or_default() += 1;
            }
        }
        result
    }
}

/// Rescale a signed decimal exactly to scale-four units; overflow or lost digits return `None`.
#[must_use]
pub fn decimal4_units(unscaled: i128, scale: u8) -> Option<i64> {
    if unscaled == 0 {
        return Some(0);
    }
    let units = if scale <= 4 {
        unscaled.checked_mul(10_i128.pow(u32::from(4 - scale)))?
    } else {
        let divisor = 10_i128.checked_pow(u32::from(scale - 4))?;
        (unscaled % divisor == 0).then_some(unscaled / divisor)?
    };
    i64::try_from(units).ok()
}

pub(super) fn capture_hold(visual: &Visual) -> Option<Reason> {
    match visual.record.status {
        Status::UnknownShape => Some(Reason::UnknownShape),
        Status::Failed => Some(visual.record.reason.unwrap_or(Reason::CaptureFailed)),
        _ if !visual.state_certified => Some(Reason::UnsupportedState),
        _ => None,
    }
}

pub(super) fn known_window(visual: &Visual) -> bool {
    let visual = &visual.record;
    visual.status == Status::Windowed
        || visual.window.as_ref().is_some_and(|w| {
            w.hidden(
                visual
                    .rows
                    .iter()
                    .filter(|r| r.role == RowRole::Detail)
                    .count(),
            )
        })
}

/// Compare one bound visual without interpreting a window, absent evidence or an empty pair
/// as a successful comparison. The caller establishes the model, state and query provenance.
#[must_use]
pub fn compare_visual(visual: Option<&Visual>, candidate: Candidate) -> VisualComparison {
    if let Candidate::Failed(
        reason @ (Reason::AppQueryRefused | Reason::QueryTimedOut | Reason::QueryMemoryLimit),
    ) = candidate
    {
        return VisualComparison::new(Outcome::ProducedValuesFailed, vec![reason]);
    }
    let Some(visual) = visual else {
        return VisualComparison::hold(Reason::NoRecord);
    };
    if let Some(reason) = capture_hold(visual) {
        return VisualComparison::hold(reason);
    }
    let reference = match NativeTable::from_capture(visual) {
        Ok(table) => table,
        Err(reason) => return VisualComparison::hold(reason),
    };
    if let Candidate::Held(
        reason @ (Reason::ClockDependent | Reason::RevisionMismatch | Reason::UnpublishedRevision),
    ) = candidate
    {
        return VisualComparison::hold(reason);
    }
    if known_window(visual) {
        return VisualComparison::hold(Reason::Windowed);
    }
    let visual = &visual.record;
    let (table, full_count) = match candidate {
        Candidate::Held(reason) => return VisualComparison::hold(reason),
        Candidate::Failed(_) => return VisualComparison::mismatch(G1Class::InvalidCandidate),
        Candidate::Complete { table, full_count } => (table, full_count),
    };
    let complete = visual
        .window
        .as_ref()
        .is_some_and(|w| w.mode == WindowMode::Complete);
    let result = if complete && full_count.is_some_and(|count| count != reference.detail_groups()) {
        VisualComparison::hold(Reason::CompletenessUndecided)
    } else if complete {
        judge_tables(&reference, &table)
    } else if let Some(count) = full_count {
        let shown = reference.detail_groups();
        if shown == count {
            judge_tables(&reference, &table)
        } else if shown < count && table.detail_groups() == count {
            let comparison = compare(&reference, &table, true);
            let result = if comparison.classes.contains(&G1Class::ColumnMapping) {
                VisualComparison::mismatch(G1Class::ColumnMapping)
            } else if comparison.mismatches().0 == ReferenceOutcome::MatchingUndecided {
                VisualComparison::hold(Reason::MatchingUndecided)
            } else if comparison.classes.is_empty() {
                VisualComparison::hold(Reason::ReductionPossible)
            } else {
                VisualComparison::hold(Reason::DiffersUnderReduction)
            };
            VisualComparison {
                measures: comparison.measures,
                statistics_coverage: Some(comparison.coverage),
                ..result
            }
        } else {
            VisualComparison::hold(Reason::CompletenessUndecided)
        }
    } else {
        VisualComparison::hold(Reason::CompletenessUndecided)
    };
    VisualComparison {
        reference_rows: Some(reference.rows.len()),
        candidate_rows: Some(table.rows.len()),
        ..result
    }
}

fn judge_tables(a: &NativeTable, b: &NativeTable) -> VisualComparison {
    judge_with(a, b, &G1Options::default())
}

fn judge_with(a: &NativeTable, b: &NativeTable, options: &G1Options) -> VisualComparison {
    match (a.rows.is_empty(), b.rows.is_empty()) {
        (true, true) => return VisualComparison::hold(Reason::BothTablesEmpty),
        (true, false) | (false, true) => return VisualComparison::mismatch(G1Class::RowCount),
        _ => {}
    }
    let comparison = compare(a, b, false);
    let mut result = comparison.verdict();
    if !comparison.classes.contains(&G1Class::ColumnMapping)
        && let Some(mut shared) = seam::judge(a, b, options)
    {
        shared.matcher_disagrees = !comparison.classes.contains(&G1Class::UnresolvedMatching)
            && !shared.reasons.contains(&Reason::MatchingUndecided)
            && (result.outcome != shared.outcome || result.trivial != shared.trivial);
        if shared.outcome == Outcome::ProducedValuesFailed
            && result.outcome == Outcome::ProducedValuesFailed
            && !comparison.classes.contains(&G1Class::UnresolvedMatching)
        {
            shared.reasons = result.reasons;
        }
        result = shared;
    }
    VisualComparison {
        measures: comparison.measures,
        statistics_coverage: Some(comparison.coverage),
        ..result
    }
}

impl Comparison {
    fn mismatches(&self) -> (ReferenceOutcome, Vec<Reason>) {
        ReferenceOutcome::classify_mismatches(&self.classes.iter().copied().collect::<Vec<_>>())
    }

    fn verdict(&self) -> VisualComparison {
        if !self.classes.is_empty() {
            let (outcome, reasons) = self.mismatches();
            if outcome == ReferenceOutcome::MatchingUndecided {
                VisualComparison::new(Outcome::ProducedNotCompared, reasons)
            } else {
                VisualComparison::new(Outcome::ProducedValuesFailed, reasons)
            }
        } else if self.measures.is_empty() {
            VisualComparison::hold(Reason::NoCellCompared)
        } else {
            VisualComparison {
                trivial: !self.nonblank,
                ..VisualComparison::new(Outcome::ProducedValuesMatched, vec![])
            }
        }
    }
}
