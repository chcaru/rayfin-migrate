//! Gate G1, values: the candidate's rows equal Tableau's summary data as a multiset.
//!
//! For every worksheet and scenario, the oracle holds the summary data Tableau computed (see
//! [`rfm_ir::oracle`]); the migrated app's query for the worksheet produces a
//! [`CandidateTable`]. A [`ColumnMapping`] says which oracle column is which candidate column.
//! G1 passes when the two tables hold the same rows the same number of times, with every
//! exact column equal and every real column within its tolerance. Otherwise it fails with a
//! [`G1Report`] that says how the tables differ, precisely enough to act on without rerunning
//! anything. A worksheet whose oracle data is missing or partial is never passed: it is
//! [`GateOutcome::NotEvaluable`].
//!
//! # Columns
//!
//! Every oracle column needs a rule in the mapping: mapped to one candidate column, or ignored
//! with a stated reason. Every candidate column must be mapped or listed as ignored. Anything
//! else (an unknown, unmapped, duplicated or ambiguous column, an invalid tolerance or option,
//! a declared candidate type that cannot hold the compared type) is an [`Issue`] and fails the
//! gate with class `columnMapping` before rows are compared; a malformed candidate (duplicate
//! column names, ragged rows, too many rows) fails with `invalidCandidate`. Ignored columns are
//! listed in the report.
//!
//! A column is compared as the rule's `compareAs`, or else as the oracle column's Tableau type
//! (`string` → text, `int` → integer, `float` → real, `bool` → boolean, `date` → date,
//! `date-time` → date-time). Real columns are *measures*, compared within a tolerance; all other
//! columns are *keys*, compared exactly. Tableau's `spatial` type has no comparison and must be
//! ignored or forced.
//!
//! # Normalization
//!
//! Only native values are compared, never Tableau's formatted strings. Each cell is normalized
//! for its column's comparison type; a cell that does not fit the type is kept as it is, counted
//! as *nonconforming* in the column's report, and only equals an identical cell (a failure that
//! involves such cells carries the class `cellType`).
//!
//! | Case | Rule | Why |
//! |---|---|---|
//! | Date column; oracle `{"date": …}` or `{"dateTime": "…T00:00:00"}`; candidate date or date-time at midnight | equal when the calendar days are equal | The harness turns Tableau's JavaScript dates (instants at UTC midnight) back into wall-clock text, so a date arrives as a date or a midnight date-time. A DAX date is a date-time at midnight. |
//! | Date column; date-time with a time of day | nonconforming | A time of day in a date column is a real difference, not a representation. |
//! | Date-time column | dates read as midnight; date-times compared to the millisecond, fractions rounded half up | Tableau's dates carry milliseconds; DAX date-times carry more. Both are wall-clock values, so no zone is applied (a trailing `Z` is accepted and read as the same wall-clock time). |
//! | Candidate text in a date or date-time column | read as a date or date-time only when the candidate column declares that type | A text column that happens to look like dates is still text. |
//! | Oracle `int` column of an exact date used as a discrete key (derivation `md`, month/day/year) against a candidate column that declares a date or date-time, with no `compareAs` | compared as a date: the integer is read as `yyyymmdd`; an integer that names no day is nonconforming | Tableau's summary data reports that pill as an integer in that form; the app returns the date. Every other integer against a date stays a type conflict. |
//! | Integer column; real with an integral value within ±2^53 | equal to that integer | A DAX result does not always tell integers from reals. |
//! | Integer column; real with a fraction (or beyond ±2^53) | nonconforming, never rounded | Rounding would hide a real difference. |
//! | Real column; integer | read as a real | Same reason, in the other direction. |
//! | Real column | equal when `a == b`, `abs(a - b) <= absolute` or `abs(a - b) <= relative * max(abs(a), abs(b))`; defaults 1e-9 each, per column in the mapping | Floating-point aggregation order differs between engines; the relative form is symmetric. |
//! | Null (Tableau null, DAX blank) | equals only null, in every column type | The text `Null` that Tableau displays for nulls is never compared: only the native value is. |
//! | Empty string | is text, distinct from null | Tableau and DAX both distinguish them; conflating them would hide a null-handling bug. |
//! | Zero and null | distinct, unless the rule sets `blankAsZero` (integer and real columns): then a null on either side reads as 0, and the report counts those cells and notes it | DAX measures often return blank where Tableau shows 0 or the reverse; that must be a stated decision, not a default. |
//! | NaN, +∞, −∞ | each equals only itself (NaN equals NaN); never within a tolerance of anything | They are values Tableau reports (`{"nonFinite": …}`); a NaN on both sides is the same result. |
//! | Negative zero | equals zero | IEEE 754 equality; no engine reliably distinguishes them. |
//! | Boolean column | `true`/`false` only; with `booleanEncoding: zeroOne` also 0 and 1, with `booleanEncoding: text` also the text `true` and `false` in any ASCII case | A boolean measure may come back as a number or text, but only when the mapping says so. |
//! | Text | exact: no trimming, no case folding, no Unicode normalization | Tableau and DAX return the stored string; normalizing would hide differences a user sees (for example two spellings that render the same but sort and group apart). Collation-driven differences (VertiPaq is case-insensitive by default) surface as failures with the class `textNormalization`. |
//!
//! # Matching
//!
//! The comparison is a multiset equality with tolerance: two rows match when every key column
//! is equal and every measure is within its tolerance, and the gate passes when the rows can be
//! paired one to one. Tolerance makes "equal" non-transitive, so this is a bipartite matching
//! problem, not a hash lookup. The algorithm:
//!
//! 1. **Sort** both sides by key cells, then by measure *tags* (every finite real has the same
//!    tag; null, NaN, ±∞ and other values are their own tag), then by measure values with the
//!    most discriminating measure (most distinct oracle values) first, then by row index.
//! 2. **Merge** the two sorted sides into *groups* (equal keys) and, within a group, into
//!    *subgroups* (equal tags). Rows in different subgroups can never match; a group present on
//!    one side only is missing or extra.
//! 3. **Match each subgroup.** Let `F` be its measures holding finite reals.
//!    - `F` empty: every row is identical; `min(o, c)` pairs.
//!    - One column: each oracle row, in increasing order, takes the smallest free candidate it
//!      accepts. The values a tolerance accepts around `x` form an interval whose two ends are
//!      nondecreasing in `x` (for `x > 0`, `[min(x - abs, x(1 - rel)), max(x + abs,
//!      x / (1 - rel))]`), so this greedy pass is optimal by the standard exchange argument;
//!      candidates below the current interval are discarded for good.
//!    - Several columns: a greedy pass on the first column of `F`, checking every column and
//!      examining at most `scan_limit` candidates per row. If it pairs fewer than `min(o, c)`
//!      rows, the **exact fallback** collapses identical rows into classes and computes a
//!      maximum flow (Dinic's algorithm) between oracle and candidate classes, warm-started from
//!      the greedy pairs; this is the maximum bipartite matching.
//! 4. **Decide.** The gate passes exactly when no rows are left over and both sides have the
//!    same number of rows.
//!
//! Correctness: every pair the algorithm reports satisfies the comparison rule, so a pass is a
//! certificate of equality. A deficit is only accepted after an exact maximum matching (the
//! one-column greedy pass or the flow), so the gate never fails a table that can be matched,
//! except that floating-point evaluation at the exact edge of a tolerance could in theory make
//! the one-column argument fail; that can only turn a pass into a fail, never the reverse.
//!
//! Cost, for `N` rows per side, `C` compared columns and `R` measures: sorting is
//! `O(N log N · C)`; subgroups with zero or one tolerance column cost `O(N log N)` (binary
//! searches) plus near-linear free-list operations; the multi-column greedy pass is at most
//! `O(N · scan_limit · R)`. The exact fallback runs only on subgroups with a deficit; every
//! candidate comparison and every edge it examines is charged to a per-worksheet budget
//! ([`G1Options::matching_budget`], default 50 million). When the budget runs out the subgroup
//! is *unresolved* and the gate fails with class `unresolvedMatching` rather than going
//! quadratic: that happens only for large subgroups with several tolerance columns, a deficit,
//! and many distinct rows all within tolerance of one another.
//!
//! # Diagnosis
//!
//! A failing report has a [`Diagnosis`], bounded by [`G1Options::example_cap`] examples per
//! section (the first in key order) and fully deterministic:
//!
//! - groups only in the oracle (`missingGroups`) or only in the candidate (`extraGroups`);
//! - *near misses*: missing and extra groups whose keys are equal once blank-like values (null,
//!   empty text, the texts `Null` and `%null%`, zero, `false`, NaN, ±∞) are made equal and text is
//!   trimmed and lower-cased, reported cell by cell with the hint `nullHandling` or
//!   `textNormalization`;
//! - within a shared group, leftover rows of both sides are paired in sorted order and their
//!   measures compared (`measureValues`, or `nullHandling` when a null faces a value), with per
//!   column the number of differing cells and the largest absolute and relative difference;
//! - leftover rows of one side that the other side also has are a multiplicity difference
//!   (`multiplicity`); the rest are `missingRows` or `extraRows`;
//! - `rowCount` when the row counts differ, `cellType` when nonconforming cells were seen, and
//!   `unresolvedMatching` for subgroups the budget did not cover.
//!
//! # The layer-null rule
//!
//! On a worksheet with several measures on one axis shelf, a field on the marks card for all
//! layers can be Null on every row of one layer in the summary data while Tableau's hover on a
//! mark of that layer shows the value the other layer's row holds for the same mark (the
//! capture's `layerNullFields`). [`evaluate_with_evidence`] judges such cells by the evidence's
//! hovers: when at least one hover on the layer shows the field and every one shows the
//! listing layer's value, the candidate may hold the listing layer's value on every row of the
//! layer (accepted on the hover's evidence, counted in [`G1Report::layer_null`]); when no hover
//! there shows the field, candidate values in those cells are left out and a worksheet whose
//! judged cells all match is not evaluable (`layerNullUnconfirmed`), never passed; when a hover
//! shows another value, the cells are compared as the summary data has them. A candidate Null
//! equals the summary data's Null in every case.

mod diagnose;
pub mod geo;
pub mod layer_null;
mod matching;
mod normalize;
mod plan;

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::gates::{
    CandidateTable, CaptureFailures, Cell, ColumnMapping, G1CaptureReport, G1Class, G1Report,
    G1Summary, GateOutcome, Issue, IssueKind, LayerNullVerdict, NotEvaluable, NotEvaluableReason,
    OracleFailure, RowCounts, SideCounts, Spread, TargetRef, Tolerance,
};
use rfm_ir::oracle::{
    Column, DataCapture, DataValue, EvidenceCapture, Failure, FailureLocation, FailureReason,
    FilterCapture, NativeValue, OracleCapture, ScenarioCapture, SheetCapture, SummaryData,
};

use self::layer_null::Status;
use self::matching::{Budget, Shape, Table, count};
use self::normalize::{Fit, Norm};
use self::plan::Spec;

/// Limits of a G1 comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct G1Options {
    /// The maximum number of examples in each diagnosis section.
    pub example_cap: usize,
    /// The maximum number of candidate rows accepted; more is an `invalidCandidate` failure.
    pub max_candidate_rows: usize,
    /// Candidate comparisons and flow edges the exact matching may examine per worksheet.
    pub matching_budget: u64,
    /// Candidates the multi-column greedy pass examines per oracle row.
    pub scan_limit: usize,
}

impl Default for G1Options {
    fn default() -> Self {
        Self {
            example_cap: 5,
            max_candidate_rows: 10_000_000,
            matching_budget: 50_000_000,
            scan_limit: 64,
        }
    }
}

/// The candidate side of one worksheet: its table and the mapping to the oracle's columns.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The candidate's rows.
    pub table: CandidateTable,
    /// The column correspondence.
    pub mapping: ColumnMapping,
}

/// The oracle side of one worksheet, as compared.
#[derive(Debug, Clone, PartialEq)]
pub struct OracleTable {
    /// Tableau's columns.
    pub columns: Vec<Column>,
    /// The rows' native values.
    pub rows: Vec<Vec<Cell>>,
}

/// The oracle data of one worksheet in one scenario, with notes on how it was chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct OracleData {
    /// The data.
    pub table: OracleTable,
    /// Visits of the worksheet that were skipped or merged.
    pub notes: Vec<String>,
}

/// The summary data of one worksheet in one scenario as captured, with notes on how it was chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct OracleSummary<'c> {
    /// The data of the first captured visit; every captured visit holds the same.
    pub data: &'c SummaryData,
    /// Visits of the worksheet that were skipped or merged.
    pub notes: Vec<String>,
}

/// Reads a worksheet's summary data from a capture for G1, as a table of comparable cells (see
/// [`oracle_summary`] for the rule).
///
/// # Errors
///
/// As [`oracle_summary`].
pub fn oracle_data(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
) -> Result<OracleData, NotEvaluable> {
    let OracleSummary { data, notes } = oracle_summary(capture, scenario, worksheet)?;
    Ok(OracleData {
        table: OracleTable {
            columns: data.columns.clone(),
            rows: data
                .rows
                .iter()
                .map(|row| row.iter().map(|value| Cell::from(&value.value)).collect())
                .collect(),
        },
        notes,
    })
}

/// Whether a capture holds a worksheet's summary data in a scenario, and which: the one rule for
/// whether Tableau's rows are known, shared by G1 and by everything that compares with them (the
/// generated app's fixtures and the render gates).
///
/// The rule fails closed per worksheet, not per capture. The worksheet may be visited several
/// times in a scenario (for example on a dashboard and on a story point). It is evaluable when
/// at least one visit was captured, the captured visits agree, and no visit failed for a reason
/// other than `storyContained`: a visit through a story point is a limit of Tableau's
/// Embedding API, not missing data, and is tolerated with a note exactly when another visit
/// has the data (see [`tolerated`]). Any other failed visit makes the worksheet not evaluable.
/// A sheet of the scenario that could not be visited, or an effective state that could not be
/// read, makes every worksheet of the scenario not evaluable, because the capture cannot say
/// which worksheets they concern.
///
/// # Errors
///
/// [`NotEvaluable`] when the scenario or worksheet is missing, the scenario failed, a sheet
/// could not be visited, the state could not be read, a visit failed other than through a story
/// point, no visit was captured, the data is row-limited or truncated, the visits disagree, or
/// the data is malformed.
pub fn oracle_summary<'c>(
    capture: &'c OracleCapture,
    scenario: &str,
    worksheet: &str,
) -> Result<OracleSummary<'c>, NotEvaluable> {
    let not_evaluable = |reason, message: String| NotEvaluable { reason, message };
    let Some(scenario_capture) = capture.scenario(scenario) else {
        return Err(not_evaluable(
            NotEvaluableReason::ScenarioNotFound,
            format!("the capture has no scenario `{scenario}`"),
        ));
    };
    if let Some(failure) = &scenario_capture.failure {
        return Err(not_evaluable(
            NotEvaluableReason::ScenarioFailed,
            format!("the scenario failed: {failure}"),
        ));
    }
    if let Some((place, failure)) = scenario_capture.sheets.iter().find_map(|sheet| {
        sheet
            .failure
            .as_ref()
            .map(|failure| (place(sheet), failure))
    }) {
        return Err(not_evaluable(
            NotEvaluableReason::SheetNotVisited,
            format!(
                "{place} could not be visited ({failure}), so it is unknown which worksheets it shows"
            ),
        ));
    }
    let state_failures: Vec<String> = state_failures(scenario_capture)
        .map(|(on, failure)| format!("worksheet `{on}`: {failure}"))
        .collect();
    if !state_failures.is_empty() {
        return Err(not_evaluable(
            NotEvaluableReason::StateNotCaptured,
            format!(
                "the scenario's filters or selections could not be read ({}); they can act on \
                 several worksheets, so no worksheet is known to show the intended state",
                state_failures.join("; ")
            ),
        ));
    }
    let mut captured: Vec<(String, &SummaryData)> = Vec::new();
    let mut failed = Vec::new();
    for sheet in &scenario_capture.sheets {
        let place = place(sheet);
        for visit in sheet.worksheets.iter().filter(|w| w.name == worksheet) {
            match &visit.data {
                DataCapture::Captured(data) => captured.push((place.clone(), data)),
                DataCapture::Failed(failure) => failed.push((place.clone(), failure)),
            }
        }
    }
    if captured.is_empty() && failed.is_empty() {
        return Err(not_evaluable(
            NotEvaluableReason::WorksheetNotFound,
            format!("no sheet of scenario `{scenario}` shows worksheet `{worksheet}`"),
        ));
    }
    let failures: Vec<String> = failed
        .iter()
        .map(|(place, failure)| format!("{place}: {failure}"))
        .collect();
    if captured.is_empty() {
        let limited = failed
            .iter()
            .any(|(_, failure)| failure.reason == FailureReason::RowCountLimited);
        let reason = if limited {
            NotEvaluableReason::RowLimited
        } else {
            NotEvaluableReason::DataNotCaptured
        };
        return Err(not_evaluable(
            reason,
            format!(
                "the summary data was not captured (ORC0005): {}",
                failures.join("; ")
            ),
        ));
    }
    let (story, other): (Vec<_>, Vec<_>) = failed
        .iter()
        .partition(|(_, failure)| failure.reason == FailureReason::StoryContained);
    if !other.is_empty() {
        let limited = other
            .iter()
            .any(|(_, failure)| failure.reason == FailureReason::RowCountLimited);
        let reason = if limited {
            NotEvaluableReason::RowLimited
        } else {
            NotEvaluableReason::DataNotCaptured
        };
        let failures: Vec<String> = other
            .iter()
            .map(|(place, failure)| format!("{place}: {failure}"))
            .collect();
        return Err(not_evaluable(
            reason,
            format!(
                "a visit of the worksheet failed, so it is not evaluable although {} other visit(s) \
                 were captured: {}",
                captured.len(),
                failures.join("; ")
            ),
        ));
    }
    for (place, data) in &captured {
        if data.row_limit.is_some() || data.is_truncated() {
            return Err(not_evaluable(
                NotEvaluableReason::RowLimited,
                format!(
                    "{place}: the summary data was read with a row cap ({} of {} rows), so it must not be used",
                    data.rows.len(),
                    data.row_count
                ),
            ));
        }
        if count(data.rows.len()) > data.row_count
            || data.rows.iter().any(|row| row.len() != data.columns.len())
        {
            return Err(not_evaluable(
                NotEvaluableReason::InvalidOracleData,
                format!("{place}: the rows do not match the reported row count or column count"),
            ));
        }
    }
    let (first_place, first) = &captured[0];
    for (place, data) in &captured[1..] {
        if !same_data(first, data) {
            return Err(not_evaluable(
                NotEvaluableReason::InconsistentVisits,
                format!("{first_place} and {place} captured different data for the worksheet"),
            ));
        }
    }
    let mut notes: Vec<String> = story
        .iter()
        .map(|(place, failure)| {
            format!(
                "tolerated a visit through a story point, which Tableau's Embedding API cannot \
                 read, because another visit has the data: {place}: {failure}"
            )
        })
        .collect();
    if captured.len() > 1 {
        notes.push(format!(
            "the worksheet was captured {} times with the same data",
            captured.len()
        ));
    }
    Ok(OracleSummary {
        data: captured[0].1,
        notes,
    })
}

fn place(sheet: &SheetCapture) -> String {
    sheet.story_point.as_ref().map_or_else(
        || format!("sheet `{}`", sheet.name),
        |point| format!("sheet `{}` (story point {})", sheet.name, point.index),
    )
}

/// The worksheets whose selections or filters could not be read, with the failure.
fn state_failures(scenario: &ScenarioCapture) -> impl Iterator<Item = (&str, &Failure)> {
    let selections = scenario
        .state
        .selections
        .iter()
        .filter_map(|s| s.failure.as_ref().map(|f| (s.worksheet.as_str(), f)));
    let filters = scenario
        .state
        .filters
        .iter()
        .filter_map(|f| match &f.filters {
            FilterCapture::Failed(failure) => Some((f.worksheet.as_str(), failure)),
            FilterCapture::Captured { .. } => None,
        });
    selections.chain(filters)
}

/// Whether G1 tolerates a failure the capture records: a visit of a worksheet through a story
/// point (`storyContained`, a limit of Tableau's Embedding API, not missing data) when another
/// visit of the same worksheet in the same scenario was captured. Every other failure makes the
/// worksheets it concerns not evaluable (see [`oracle_data`]).
#[must_use]
pub fn tolerated(capture: &OracleCapture, location: &FailureLocation<'_>) -> bool {
    let (Some(_), Some(worksheet)) = (location.sheet, location.worksheet) else {
        return false;
    };
    location.failure.reason == FailureReason::StoryContained
        && capture.scenario(location.scenario).is_some_and(|scenario| {
            scenario
                .sheets
                .iter()
                .flat_map(|sheet| &sheet.worksheets)
                .any(|visit| visit.name == worksheet && visit.data.captured().is_some())
        })
}

/// The failures a capture records in one scenario, how many G1 tolerated, and the worksheets of
/// the scenario they leave not evaluable. `None` when the scenario records no failure.
#[must_use]
pub fn capture_failures(capture: &OracleCapture, scenario: &str) -> Option<CaptureFailures> {
    let locations: Vec<FailureLocation<'_>> = capture
        .failures()
        .into_iter()
        .filter(|location| location.scenario == scenario)
        .collect();
    if locations.is_empty() {
        return None;
    }
    let mut result = CaptureFailures::default();
    let mut blocking: BTreeSet<&str> = BTreeSet::new();
    for location in &locations {
        let tally = result.reasons.entry(location.failure.reason).or_default();
        tally.failures += 1;
        if tolerated(capture, location) {
            tally.tolerated += 1;
        } else if let Some(worksheet) = location.worksheet {
            blocking.insert(worksheet);
        }
    }
    let worksheets: BTreeSet<&str> = capture
        .scenario(scenario)
        .into_iter()
        .flat_map(|s| s.sheets.iter().flat_map(|sheet| &sheet.worksheets))
        .map(|visit| visit.name.as_str())
        .collect();
    for worksheet in worksheets {
        let Err(not_evaluable) = oracle_data(capture, scenario, worksheet) else {
            continue;
        };
        let by_failures = matches!(
            not_evaluable.reason,
            NotEvaluableReason::ScenarioFailed
                | NotEvaluableReason::SheetNotVisited
                | NotEvaluableReason::StateNotCaptured
                | NotEvaluableReason::DataNotCaptured
        ) || blocking.contains(worksheet);
        if by_failures {
            result.not_evaluable.push(TargetRef {
                scenario: scenario.to_owned(),
                worksheet: worksheet.to_owned(),
                reason: not_evaluable.reason,
            });
        }
    }
    Some(result)
}

/// Whether two visits of a worksheet captured the same data: the same columns and, in the same
/// order or another, the same rows. Cells agree when their formatted strings are equal and their
/// native values are equal, numbers within G1's default tolerance: Tableau's floating-point
/// aggregation can differ in the last bits between two visits of the same view (a relative
/// difference of a few 1e-15, the same formatted value), and that is not different data.
fn same_data(a: &SummaryData, b: &SummaryData) -> bool {
    if a.columns != b.columns || a.rows.len() != b.rows.len() {
        return false;
    }
    if a.rows == b.rows {
        return true;
    }
    let tolerance = Tolerance::default();
    let agree = |x: &[&Vec<DataValue>], y: &[&Vec<DataValue>]| {
        x.iter().zip(y).all(|(r, s)| same_row(r, s, tolerance))
    };
    let (in_order_a, in_order_b): (Vec<_>, Vec<_>) =
        (a.rows.iter().collect(), b.rows.iter().collect());
    agree(&in_order_a, &in_order_b) || agree(&visit_order(a), &visit_order(b))
}

/// The rows of a visit in an order that does not depend on the order Tableau returned them in nor
/// on noise in their numbers: by everything but the numbers, then by the numbers.
fn visit_order(data: &SummaryData) -> Vec<&Vec<DataValue>> {
    let key = |row: &Vec<DataValue>| {
        let mut text = Vec::with_capacity(row.len());
        let mut numbers = Vec::new();
        for cell in row {
            match &cell.value {
                NativeValue::Number(number) => {
                    text.push(cell.formatted.clone());
                    numbers.push(number.as_f64().unwrap_or(f64::NAN));
                }
                other => text.push(format!(
                    "{}\u{1f}{}",
                    serde_json::to_string(other).unwrap_or_default(),
                    cell.formatted
                )),
            }
        }
        (text, numbers)
    };
    let mut rows: Vec<_> = data.rows.iter().map(|row| (key(row), row)).collect();
    rows.sort_by(|((text_a, numbers_a), _), ((text_b, numbers_b), _)| {
        text_a.cmp(text_b).then_with(|| {
            numbers_a
                .iter()
                .zip(numbers_b)
                .map(|(x, y)| x.total_cmp(y))
                .find(|order| order.is_ne())
                .unwrap_or_else(|| numbers_a.len().cmp(&numbers_b.len()))
        })
    });
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Whether two rows of two visits agree cell for cell ([`same_data`]).
fn same_row(a: &[DataValue], b: &[DataValue], tolerance: Tolerance) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.formatted == y.formatted
                && match (&x.value, &y.value) {
                    (NativeValue::Number(p), NativeValue::Number(q)) => {
                        match (p.as_f64(), q.as_f64()) {
                            (Some(p), Some(q)) => tolerance.accepts(p, q),
                            _ => p == q,
                        }
                    }
                    (p, q) => p == q,
                }
        })
}

/// Compares a candidate table with an oracle table.
#[must_use]
pub fn compare_tables(
    scenario: &str,
    worksheet: &str,
    oracle: &OracleTable,
    candidate: &CandidateTable,
    mapping: &ColumnMapping,
    options: &G1Options,
) -> G1Report {
    let (oracle_rows, candidate_rows) = (oracle.rows.len(), candidate.rows.len());
    let mut report = empty_report(scenario, worksheet, GateOutcome::Fail);
    report.rows.oracle = Some(count(oracle_rows));
    report.rows.candidate = Some(count(candidate_rows));
    // Tableau names no column of a view without marks (the capture records it only when its
    // reader counts no rows): there is nothing to map, and the candidate must be empty too.
    if oracle.columns.is_empty() && oracle_rows == 0 {
        if candidate_rows == 0 {
            report.outcome = GateOutcome::Pass;
            report.rows.matched = Some(0);
            report.notes.push(
                "Tableau shows no marks and names no columns; the candidate has no rows".to_owned(),
            );
        } else {
            report.classes = vec![G1Class::RowCount];
            report.rows.candidate_only = Some(count(candidate_rows));
            report.notes.push(format!(
                "Tableau shows no marks; the candidate has {candidate_rows} row(s)"
            ));
        }
        return report;
    }
    if let Some(row) = oracle
        .rows
        .iter()
        .position(|row| row.len() != oracle.columns.len())
    {
        report.outcome = GateOutcome::NotEvaluable;
        report.not_evaluable = Some(NotEvaluable {
            reason: NotEvaluableReason::InvalidOracleData,
            message: format!("oracle row {row} does not have one value per column"),
        });
        return report;
    }

    let plan = plan::build(&oracle.columns, candidate, mapping, options);
    report.columns = plan.columns;
    report.ignored_columns = plan.ignored;
    if !plan.issues.is_empty() {
        report.classes = issue_classes(&plan.issues);
        report.issues = plan.issues;
        return report;
    }

    let (keys, measures): (Vec<&Spec>, Vec<&Spec>) =
        plan.specs.iter().partition(|spec| spec.tolerance.is_none());
    let mut fits = vec![SideCounts::default(); plan.specs.len() * 2];
    let ordered: Vec<&Spec> = keys.iter().chain(&measures).copied().collect();
    let oracle_table = normalize_side(&oracle.rows, &ordered, keys.len(), true, &mut fits);
    let candidate_table = normalize_side(&candidate.rows, &ordered, keys.len(), false, &mut fits);
    let mut nonconforming = false;
    for (spec, (nonconforming_cells, blanks)) in
        ordered.iter().zip(fits.chunks(2).map(|c| (c[0], c[1])))
    {
        let column = &mut report.columns[spec.oracle_index];
        column.nonconforming = nonconforming_cells;
        column.blanks_as_zero = blanks;
        nonconforming |= !nonconforming_cells.is_zero();
        if !blanks.is_zero() {
            report.notes.push(format!(
                "column `{}`: {} oracle and {} candidate missing values were read as zero (blankAsZero)",
                spec.id, blanks.oracle, blanks.candidate
            ));
        }
    }
    for (position, spec) in ordered.iter().enumerate() {
        let column = &mut report.columns[spec.oracle_index];
        if column.numeric_measure() {
            column.spread = Some(spread(
                &oracle_table,
                &candidate_table,
                position,
                spec.tolerance,
            ));
        }
    }
    let shape = Shape {
        tolerances: measures.iter().filter_map(|spec| spec.tolerance).collect(),
        priority: priority(&oracle_table),
    };
    let mut budget = Budget(options.matching_budget);
    let matching = matching::run(
        &oracle_table,
        &candidate_table,
        &shape,
        options.scan_limit.max(1),
        &mut budget,
    );
    report.rows = RowCounts {
        oracle: Some(count(oracle_rows)),
        candidate: Some(count(candidate_rows)),
        matched: Some(matching.matched),
        oracle_only: Some(count(oracle_rows) - matching.matched),
        candidate_only: Some(count(candidate_rows) - matching.matched),
    };
    if matching.is_perfect(oracle_rows, candidate_rows) {
        report.outcome = GateOutcome::Pass;
        return report;
    }
    let context = diagnose::Context {
        oracle: &oracle_table,
        candidate: &candidate_table,
        shape: &shape,
        key_columns: keys.iter().map(|spec| spec.id.clone()).collect(),
        measure_columns: measures.iter().map(|spec| spec.id.clone()).collect(),
        example_cap: options.example_cap,
        scan_limit: options.scan_limit.max(1),
        matching_budget: options.matching_budget,
    };
    let (diagnosis, mut classes) = diagnose::diagnose(&context, &matching);
    if oracle_rows != candidate_rows {
        classes.insert(G1Class::RowCount);
    }
    if nonconforming {
        classes.insert(G1Class::CellType);
    }
    report.classes = classes.into_iter().collect();
    report.diagnosis = Some(diagnosis);
    report
}

/// Normalizes one side's rows into key and measure cells. `fits` holds, per spec in `ordered`
/// order, two counters: nonconforming cells and blanks read as zero.
fn normalize_side(
    rows: &[Vec<Cell>],
    ordered: &[&Spec],
    key_width: usize,
    oracle_side: bool,
    fits: &mut [SideCounts],
) -> Table {
    let measure_width = ordered.len() - key_width;
    let mut table = Table {
        rows: rows.len(),
        key_width,
        measure_width,
        keys: Vec::with_capacity(rows.len() * key_width),
        measures: Vec::with_capacity(rows.len() * measure_width),
    };
    for row in rows {
        for (position, spec) in ordered.iter().enumerate() {
            let (index, read) = if oracle_side {
                (spec.oracle_index, spec.oracle_read)
            } else {
                (spec.candidate_index, spec.candidate_read)
            };
            let (norm, fit) = normalize::normalize(&row[index], read);
            let slot = match fit {
                Fit::Conforming => None,
                Fit::Nonconforming => Some(&mut fits[position * 2]),
                Fit::BlankAsZero => Some(&mut fits[position * 2 + 1]),
            };
            if let Some(slot) = slot {
                if oracle_side {
                    slot.oracle += 1;
                } else {
                    slot.candidate += 1;
                }
            }
            if position < key_width {
                table.keys.push(norm);
            } else {
                table.measures.push(norm);
            }
        }
    }
    table
}

/// How many values the column at `position` of the compared columns takes on each side; reals
/// within the column's tolerance of the last value counted are one value.
fn spread(
    oracle: &Table,
    candidate: &Table,
    position: usize,
    tolerance: Option<Tolerance>,
) -> Spread {
    let same = |a: &Norm, b: &Norm| match (a, b, tolerance) {
        (Norm::Real(a), Norm::Real(b), Some(tolerance)) => tolerance.accepts(*a, *b),
        _ => a == b,
    };
    let values = |table: &Table| -> Vec<Norm> {
        let mut values: Vec<Norm> = (0..table.rows)
            .map(|row| {
                if position < table.key_width {
                    table.key(row)[position].clone()
                } else {
                    table.measures(row)[position - table.key_width].clone()
                }
            })
            .collect();
        values.sort_unstable();
        values.dedup_by(|value, kept| same(kept, value));
        values
    };
    let (theirs, ours) = (values(oracle), values(candidate));
    let trivial = match theirs.as_slice() {
        [Norm::Null] => true,
        [Norm::Int(value)] => matches!(value, 0 | 1 | 100),
        [value @ Norm::Real(_)] => [0.0, 1.0, 100.0]
            .iter()
            .any(|constant| same(value, &Norm::Real(*constant))),
        _ => false,
    };
    Spread {
        distinct: SideCounts {
            oracle: count(theirs.len()),
            candidate: count(ours.len()),
        },
        trivial,
    }
}

/// Measure columns by decreasing number of distinct oracle values, then in column order.
fn priority(oracle: &Table) -> Vec<usize> {
    let distinct: Vec<usize> = (0..oracle.measure_width)
        .map(|column| {
            let mut values: Vec<f64> = (0..oracle.rows)
                .filter_map(|row| oracle.measures(row)[column].real())
                .collect();
            values.sort_unstable_by(f64::total_cmp);
            values.dedup();
            values.len()
        })
        .collect();
    let mut order: Vec<usize> = (0..oracle.measure_width).collect();
    order.sort_by_key(|&column| (std::cmp::Reverse(distinct[column]), column));
    order
}

fn issue_classes(issues: &[Issue]) -> Vec<G1Class> {
    let classes: BTreeSet<G1Class> = issues
        .iter()
        .map(|issue| match issue.kind {
            IssueKind::DuplicateCandidateColumn | IssueKind::RaggedRow | IssueKind::TooManyRows => {
                G1Class::InvalidCandidate
            }
            _ => G1Class::ColumnMapping,
        })
        .collect();
    classes.into_iter().collect()
}

fn empty_report(scenario: &str, worksheet: &str, outcome: GateOutcome) -> G1Report {
    G1Report {
        scenario: scenario.to_owned(),
        worksheet: worksheet.to_owned(),
        outcome,
        not_evaluable: None,
        classes: Vec::new(),
        rows: RowCounts::default(),
        columns: Vec::new(),
        ignored_columns: Vec::new(),
        issues: Vec::new(),
        notes: Vec::new(),
        layer_null: Vec::new(),
        diagnosis: None,
    }
}

fn not_evaluable_report(
    scenario: &str,
    worksheet: &str,
    not_evaluable: NotEvaluable,
    rows: RowCounts,
    notes: Vec<String>,
) -> G1Report {
    G1Report {
        not_evaluable: Some(not_evaluable),
        rows,
        notes,
        ..empty_report(scenario, worksheet, GateOutcome::NotEvaluable)
    }
}

/// Runs G1 for one worksheet of one scenario. Without a candidate the worksheet is not
/// evaluable (`noCandidate`); a problem with the oracle data takes precedence.
///
/// Without evidence, no hover confirms the layer-null rule (see [`evaluate_with_evidence`]).
#[must_use]
pub fn evaluate(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
    candidate: Option<&Candidate>,
    options: &G1Options,
) -> G1Report {
    evaluate_with_evidence(capture, None, scenario, worksheet, candidate, options)
}

/// [`evaluate`], with Tableau's rendered view of the same scenarios: its hovers decide the
/// layer-null rule (a column the summary data leaves Null on one marks layer while Tableau's
/// hovers there show the listing layer's value; `docs/validation.md`, "The layer-null rule").
#[must_use]
pub fn evaluate_with_evidence(
    capture: &OracleCapture,
    evidence: Option<&EvidenceCapture>,
    scenario: &str,
    worksheet: &str,
    candidate: Option<&Candidate>,
    options: &G1Options,
) -> G1Report {
    let candidate_rows = candidate.map(|candidate| count(candidate.table.rows.len()));
    let summary = match oracle_summary(capture, scenario, worksheet) {
        Ok(summary) => summary,
        Err(not_evaluable) => {
            return not_evaluable_report(
                scenario,
                worksheet,
                not_evaluable,
                RowCounts {
                    candidate: candidate_rows,
                    ..RowCounts::default()
                },
                Vec::new(),
            );
        }
    };
    let table = OracleTable {
        columns: summary.data.columns.clone(),
        rows: summary
            .data
            .rows
            .iter()
            .map(|row| row.iter().map(|value| Cell::from(&value.value)).collect())
            .collect(),
    };
    let Some(candidate) = candidate else {
        return not_evaluable_report(
            scenario,
            worksheet,
            NotEvaluable {
                reason: NotEvaluableReason::NoCandidate,
                message: "no candidate table was supplied for the worksheet".to_owned(),
            },
            RowCounts {
                oracle: Some(count(table.rows.len())),
                ..RowCounts::default()
            },
            summary.notes,
        );
    };
    let fields = layer_null::fields(capture, evidence, scenario, worksheet, summary.data);
    let mut report = if fields.is_empty() {
        compare_tables(
            scenario,
            worksheet,
            &table,
            &candidate.table,
            &candidate.mapping,
            options,
        )
    } else {
        compare_layered(scenario, worksheet, &table, candidate, &fields, options)
    };
    let mut notes = summary.notes;
    notes.append(&mut report.notes);
    report.notes = notes;
    hold_vacuous(&mut report, table.rows.is_empty());
    report
}

/// Runs G1 for a worksheet the plan shows nothing for in this scenario's state
/// (`WorksheetPlan::nothing`): no request is sent, and the candidate is no rows and no columns.
/// Tableau's data with no rows and no columns is that shape, the one Tableau gives a view with
/// nothing to draw (unlike a view its data leaves empty, whose columns stay): the worksheet
/// passes, judged. Tableau's rows fail it (the rows the candidate lacks). No rows under columns
/// is not that shape: not evaluable (`emptyInTableau`), as any empty view is. `reason` says why
/// the plan shows nothing.
#[must_use]
pub fn evaluate_shows_nothing(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
    reason: &str,
) -> G1Report {
    let summary = match oracle_summary(capture, scenario, worksheet) {
        Ok(summary) => summary,
        Err(not_evaluable) => {
            return not_evaluable_report(
                scenario,
                worksheet,
                not_evaluable,
                RowCounts {
                    candidate: Some(0),
                    ..RowCounts::default()
                },
                Vec::new(),
            );
        }
    };
    let oracle_rows = count(summary.data.rows.len());
    let rows = RowCounts {
        oracle: Some(oracle_rows),
        candidate: Some(0),
        matched: Some(0),
        oracle_only: Some(oracle_rows),
        candidate_only: Some(0),
    };
    let mut notes = summary.notes;
    if oracle_rows > 0 {
        notes.push(format!(
            "the plan shows nothing in this state ({reason}) and sends no request, but Tableau's \
             data has {oracle_rows} row(s)"
        ));
        return G1Report {
            rows,
            notes,
            classes: vec![G1Class::RowCount, G1Class::MissingRows],
            ..empty_report(scenario, worksheet, GateOutcome::Fail)
        };
    }
    if !summary.data.columns.is_empty() {
        return not_evaluable_report(
            scenario,
            worksheet,
            NotEvaluable {
                reason: NotEvaluableReason::EmptyInTableau,
                message: format!(
                    "the plan shows nothing in this state ({reason}); Tableau's data has no rows \
                     but {} column(s), the shape of a view its data leaves empty, not of a view \
                     with nothing to draw, so the state is not confirmed",
                    summary.data.columns.len()
                ),
            },
            rows,
            notes,
        );
    }
    notes.push(format!(
        "the plan shows nothing in this state ({reason}) and sends no request; Tableau's data has \
         no rows and no columns, the shape it gives a view with nothing to draw"
    ));
    G1Report {
        rows,
        notes,
        ..empty_report(scenario, worksheet, GateOutcome::Pass)
    }
}

/// [`compare_tables`] under the layer-null rule (see `layer_null`): the candidate's cells of an
/// unconfirmed field are left out; the oracle is compared as it is and, when hovers confirm a
/// field, with the listing layer's values in its cells.
fn compare_layered(
    scenario: &str,
    worksheet: &str,
    table: &OracleTable,
    candidate: &Candidate,
    fields: &[layer_null::Field],
    options: &G1Options,
) -> G1Report {
    let (values, blanked) =
        layer_null::candidate_values(&candidate.table, &candidate.mapping, &table.columns, fields);
    let candidate_table = blanked.as_ref().unwrap_or(&candidate.table);
    let compare = |oracle: &OracleTable| {
        compare_tables(
            scenario,
            worksheet,
            oracle,
            candidate_table,
            &candidate.mapping,
            options,
        )
    };
    let as_is = compare(table);
    let (mut report, listed) = match layer_null::with_listed(table, fields) {
        Some(listed) if as_is.outcome == GateOutcome::Fail => {
            let other = compare(&listed);
            let matched = |report: &G1Report| report.rows.matched.unwrap_or(0);
            if other.outcome == GateOutcome::Pass
                || (other.outcome == GateOutcome::Fail && matched(&other) > matched(&as_is))
            {
                (other, true)
            } else {
                (as_is, false)
            }
        }
        _ => (as_is, false),
    };
    let passed = report.outcome == GateOutcome::Pass;
    let mut not_judged = Vec::new();
    for (field, &values) in fields.iter().zip(&values) {
        let column = layer_null_name(&table.columns, field);
        let verdict = match field.status() {
            Status::Contradicted => {
                report.notes.push(format!(
                    "column `{column}`, layer {}: {} hover(s) on the layer show a value other \
                     than the listing layer's, so the layer-null rule does not hold here and its \
                     cells are compared as the summary data has them",
                    field.layer, field.disagreeing
                ));
                LayerNullVerdict::Contradicted
            }
            _ if values == 0 => {
                if field.status() == Status::Confirmed {
                    report.notes.push(format!(
                        "column `{column}`, layer {}: the candidate holds Null where the summary \
                         data does, while {} hover(s) on the layer show the listing layer's \
                         value: what the app shows there differs from Tableau's view",
                        field.layer, field.agreeing
                    ));
                }
                LayerNullVerdict::CopiedNull
            }
            Status::Unconfirmed => {
                not_judged.push(field);
                report.notes.push(format!(
                    "column `{column}`, layer {}: the candidate holds {values} value(s) where the \
                     summary data has Null, and no hover on the layer shows the field; those \
                     cells are not judged",
                    field.layer
                ));
                LayerNullVerdict::NotJudged
            }
            Status::Confirmed if passed && listed => {
                report.notes.push(format!(
                    "column `{column}`, layer {}: {} cell(s) where the summary data has Null were \
                     accepted on the hover's evidence ({} hover(s) on the layer show the listing \
                     layer's value)",
                    field.layer,
                    field.rows.len(),
                    field.agreeing
                ));
                LayerNullVerdict::AcceptedOnHover
            }
            Status::Confirmed if passed => LayerNullVerdict::CopiedNull,
            Status::Confirmed => {
                if listed {
                    report.notes.push(format!(
                        "column `{column}`, layer {}: the diagnosis compares the layer's cells \
                         with the listing layer's values, which {} hover(s) on the layer show",
                        field.layer, field.agreeing
                    ));
                }
                LayerNullVerdict::Unmatched
            }
        };
        report
            .layer_null
            .push(field.cells(&table.columns, values, verdict));
    }
    if passed && !not_judged.is_empty() {
        report.outcome = GateOutcome::NotEvaluable;
        report.not_evaluable = Some(layer_null::unconfirmed(&table.columns, &not_judged));
    }
    report
}

fn layer_null_name<'c>(columns: &'c [Column], field: &layer_null::Field) -> &'c str {
    plan::oracle_id(&columns[field.column])
}

/// A pass that compared no value made not evaluable: Tableau's data has no rows
/// (`emptyInTableau`), or none of its columns was compared (`noCellCompared`). A failure stands:
/// rows where Tableau has none, or a column the candidate lacks, are wrong whatever the rows.
fn hold_vacuous(report: &mut G1Report, oracle_empty: bool) {
    if report.outcome != GateOutcome::Pass {
        return;
    }
    let not_evaluable = if oracle_empty {
        NotEvaluable {
            reason: NotEvaluableReason::EmptyInTableau,
            message: "Tableau's summary data for the worksheet has no rows and the candidate has \
                      none: the rows agree on nothing, so no value is known to be right"
                .to_owned(),
        }
    } else if report.columns.iter().all(|c| c.ignored.is_some()) {
        NotEvaluable {
            reason: NotEvaluableReason::NoCellCompared,
            message: "the rows agree in number but every one of Tableau's columns is ignored, so \
                      no value was compared"
                .to_owned(),
        }
    } else {
        return;
    };
    report.outcome = GateOutcome::NotEvaluable;
    report.not_evaluable = Some(not_evaluable);
}

/// Runs G1 for every worksheet of one scenario: one report per worksheet the scenario shows,
/// in order of first appearance, then one per candidate naming a worksheet the scenario does
/// not show (sorted by name; not evaluable).
#[must_use]
pub fn evaluate_scenario(
    capture: &OracleCapture,
    scenario: &str,
    candidates: &BTreeMap<String, Candidate>,
    options: &G1Options,
) -> Vec<G1Report> {
    let lookup: BTreeMap<&str, &Candidate> = candidates
        .iter()
        .map(|(worksheet, candidate)| (worksheet.as_str(), candidate))
        .collect();
    scenario_reports(capture, scenario, &lookup, options)
}

fn scenario_reports(
    capture: &OracleCapture,
    scenario: &str,
    candidates: &BTreeMap<&str, &Candidate>,
    options: &G1Options,
) -> Vec<G1Report> {
    let mut worksheets: Vec<&str> = Vec::new();
    if let Some(scenario_capture) = capture.scenario(scenario) {
        for sheet in &scenario_capture.sheets {
            for worksheet in &sheet.worksheets {
                if !worksheets.contains(&worksheet.name.as_str()) {
                    worksheets.push(&worksheet.name);
                }
            }
        }
    }
    let mut reports: Vec<G1Report> = worksheets
        .iter()
        .map(|worksheet| {
            evaluate(
                capture,
                scenario,
                worksheet,
                candidates.get(worksheet).copied(),
                options,
            )
        })
        .collect();
    for (worksheet, candidate) in candidates {
        if !worksheets.contains(worksheet) {
            reports.push(evaluate(
                capture,
                scenario,
                worksheet,
                Some(candidate),
                options,
            ));
        }
    }
    reports
}

/// Runs G1 over a whole capture. `candidates` is keyed by (scenario id, worksheet name).
///
/// Every worksheet of every scenario gets a report; one without a candidate is not evaluable
/// (`noCandidate`) and listed in the summary. Candidates for scenarios or worksheets the
/// capture does not have are reported as not evaluable after the others, sorted. The summary's
/// outcome is `fail` when any report fails; otherwise `notEvaluable` when any report is not
/// evaluable, the capture records a failure G1 does not tolerate (see [`tolerated`]), or there
/// is nothing to evaluate; otherwise `pass`.
#[must_use]
pub fn evaluate_capture(
    capture: &OracleCapture,
    candidates: &BTreeMap<(String, String), Candidate>,
    options: &G1Options,
) -> G1CaptureReport {
    let mut reports = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for scenario in &capture.scenarios {
        if seen.contains(&scenario.id.as_str()) {
            continue;
        }
        seen.push(&scenario.id);
        let lookup: BTreeMap<&str, &Candidate> = candidates
            .iter()
            .filter(|((id, _), _)| *id == scenario.id)
            .map(|((_, worksheet), candidate)| (worksheet.as_str(), candidate))
            .collect();
        reports.extend(scenario_reports(capture, &scenario.id, &lookup, options));
    }
    for ((scenario, worksheet), candidate) in candidates {
        if !seen.contains(&scenario.as_str()) {
            reports.push(evaluate(
                capture,
                scenario,
                worksheet,
                Some(candidate),
                options,
            ));
        }
    }
    G1CaptureReport {
        summary: summarize(capture, &reports),
        reports,
    }
}

fn summarize(capture: &OracleCapture, reports: &[G1Report]) -> G1Summary {
    let mut summary = G1Summary {
        outcome: GateOutcome::Pass,
        pass: 0,
        fail: 0,
        not_evaluable: 0,
        classes: BTreeMap::new(),
        not_evaluable_targets: Vec::new(),
        oracle_failures: capture
            .failures()
            .into_iter()
            .map(|location| OracleFailure {
                scenario: location.scenario.to_owned(),
                sheet: location.sheet.map(str::to_owned),
                story_point: location.story_point,
                worksheet: location.worksheet.map(str::to_owned),
                reason: location.failure.reason,
                message: location.failure.message.clone(),
                tolerated: tolerated(capture, &location),
            })
            .collect(),
    };
    for report in reports {
        match report.outcome {
            GateOutcome::Pass => summary.pass += 1,
            GateOutcome::Fail => {
                summary.fail += 1;
                for class in &report.classes {
                    *summary.classes.entry(*class).or_default() += 1;
                }
            }
            GateOutcome::NotEvaluable => {
                summary.not_evaluable += 1;
                if let Some(not_evaluable) = &report.not_evaluable {
                    summary.not_evaluable_targets.push(TargetRef {
                        scenario: report.scenario.clone(),
                        worksheet: report.worksheet.clone(),
                        reason: not_evaluable.reason,
                    });
                }
            }
        }
    }
    summary.outcome = if summary.fail > 0 {
        GateOutcome::Fail
    } else if summary.not_evaluable > 0
        || summary.oracle_failures.iter().any(|f| !f.tolerated)
        || reports.is_empty()
    {
        GateOutcome::NotEvaluable
    } else {
        GateOutcome::Pass
    };
    summary
}
