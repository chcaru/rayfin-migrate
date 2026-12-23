//! Report-only inventory, comparison evidence and verdict.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    G1Class, RUN_SCORECARD_VERSION, ReportEvidenceStatus, ReportVisualOutcome, ReportVisualReason,
    RunResult, RunScorecard, ScorecardSource,
};

/// A report's comparison evidence, without captured values or query text.
/// A report card requires version 9, `passed: false`, nonempty `unevaluated` and empty `gates`,
/// `worksheets` and `dashboards`. The derived `failedChecks` is empty and `acceptedDeviations`
/// is absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportScore {
    /// The source file or project name.
    pub file: String,
    /// Stable source kind.
    pub kind: String,
    /// SHA-256 of the source definition.
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub source_digest: String,
    /// SHA-256 of the supplied capture, even when it is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "String", regex(pattern = "^[0-9a-f]{64}$"))]
    pub capture_digest: Option<String>,
    /// Whether usable evidence was supplied.
    pub evidence_status: ReportEvidenceStatus,
    /// SHA-256 of the rules used to compare and judge this report.
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub rules_print: String,
    /// Source-declared pages, including exclusions, in bytewise ID order.
    pub page_scope: Vec<ReportScope>,
    /// In-scope pages in bytewise ID order.
    pub pages: Vec<ReportPage>,
    /// Excluded pages in bytewise ID order; their only allowed reason is `hidden`.
    pub excluded_pages: Vec<ReportExclusion>,
    /// One outcome per in-scope visual, in bytewise ID order.
    pub visuals: Vec<ReportVisual>,
    /// The verdict and counts derived from the declarations and outcomes.
    pub rollup: ReportRollup,
}

/// A source-declared page or visual, independently of captured evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportScope {
    /// A nonempty ID unique in its report's page or visual namespace.
    pub id: String,
    /// Whether this item is expected to be compared.
    pub in_scope: bool,
}

/// A page or visual intentionally out of scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportExclusion {
    /// The source-declared ID.
    pub id: String,
    /// The type name in the source.
    pub kind: String,
    /// Why the item is out of scope.
    pub reason: ReportExclusionReason,
}

/// Why an item is not expected to be compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportExclusionReason {
    /// A hidden page or visual.
    Hidden,
    /// A visual with no data, such as a label.
    NonData,
    /// A container whose children are declared separately.
    Container,
}

/// The source declaration and evidence coverage of one in-scope page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportPageInput {
    /// The source-declared page ID.
    pub id: String,
    /// Whether the page has usable capture coverage.
    pub coverage: ReportCoverage,
    /// Required exactly when coverage is missing.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "ReportMissingReason")]
    pub missing_reason: Option<ReportMissingReason>,
    /// All the page's visual declarations, in bytewise ID order.
    pub visual_scope: Vec<ReportScope>,
    /// Out-of-scope visuals, in bytewise ID order.
    pub exclusions: Vec<ReportExclusion>,
}

/// An in-scope page and its derived verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportPage {
    /// Source declaration and coverage.
    #[serde(flatten)]
    pub input: ReportPageInput,
    /// Counts and verdict of this page's in-scope visuals.
    pub rollup: ReportVisualRollup,
}

/// Capture coverage of an in-scope page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportCoverage {
    /// Page evidence is present, even when the page is empty.
    Present,
    /// No usable evidence for this page.
    Missing,
}

/// Why an in-scope page lacks usable evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportMissingReason {
    /// No capture record.
    NoRecord,
    /// The page could not be captured.
    CaptureFailed,
    /// Evidence could not be bound to the page.
    Unbound,
    /// The capture was unusable.
    NoUsableEvidence,
}

/// One in-scope visual's comparison result and aggregate evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportVisual {
    /// The visual's report-wide source ID.
    pub id: String,
    /// Its in-scope page.
    pub page_id: String,
    /// The visual's value-comparison outcome.
    pub outcome: ReportVisualOutcome,
    /// Always present, even when empty. Codes are unique and in [`ReportVisualReason`]
    /// declaration order, with matcher classes last, in [`G1Class`] declaration order.
    #[schemars(with = "BTreeSet<ReportVisualReason>")]
    pub reasons: Vec<ReportVisualReason>,
    /// Original source refusal code, present exactly on `notProduced`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(
        with = "String",
        regex(pattern = "^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$")
    )]
    pub refusal_code: Option<String>,
    /// Window diagnostic, present exactly with the `windowed` hold; not a value verdict.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "ReportWindowCheck")]
    pub window_check: Option<ReportWindowCheck>,
    /// Whether a match establishes agreement on any non-null cells; present exactly on matches.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "ReportMatchEvidence")]
    pub evidence: Option<ReportMatchEvidence>,
    /// Detail rows in the capture; excludes totals.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "u64")]
    pub capture_rows: Option<u64>,
    /// Detail rows in the candidate; excludes totals.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "u64")]
    pub candidate_rows: Option<u64>,
    /// Full group count measured independently, where known.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "u64")]
    pub independent_count: Option<u64>,
    /// Source-declared compared non-key columns, including text, in bytewise ID order.
    pub measure_ids: Vec<String>,
    /// Evidence or a zero-count stub per declared measure, in bytewise column order.
    pub measures: Vec<ReportMeasure>,
}

/// Whether spent matching budget, possibly alongside a type error, prevented an established
/// difference. A `cellType` without `unresolvedMatching` is decisive.
#[must_use]
pub fn report_matching_undecided(classes: &[G1Class]) -> bool {
    classes.contains(&G1Class::UnresolvedMatching)
        && classes
            .iter()
            .all(|class| matches!(class, G1Class::UnresolvedMatching | G1Class::CellType))
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// The outcome of checking a captured window, independent of the value verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportWindowCheck {
    /// The window agreed.
    Matched,
    /// The window differed.
    Mismatched,
    /// The window was not compared.
    NotCompared,
}

/// The evidence a visual's match establishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportMatchEvidence {
    /// At least one compared cell was non-null on either side; does not prove variation.
    Substantive,
    /// All compared cells were null on both sides.
    AllNull,
}

/// Aggregate comparison counts for one non-key column. Only established one-to-one pairs
/// with the same key and detail or total role count, never unresolved or unpaired rows.
/// One row per side at a key is a pair even if the values differ; with several, only the
/// matcher's pairs count.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportMeasure {
    /// Column ID.
    pub column: String,
    /// Compared pairs, including certified totals.
    pub compared_cells: u64,
    /// Compared detail pairs only.
    pub compared_detail_cells: u64,
    /// Exactly equal pairs, without tolerance.
    pub identical_cells: u64,
    /// Pairs with at least one non-null cell.
    pub non_null_cells: u64,
    /// Pairs with two non-null cells of different native types.
    pub mixed_type_cells: u64,
    /// Largest measured absolute difference, finite and nonnegative.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "f64", range(min = 0))]
    pub max_absolute_difference: Option<f64>,
}

/// Derived value verdict for a page or report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportOutcome {
    /// No visual matched and none failed.
    #[default]
    ProducedNotCompared,
    /// At least one visual matched, but the result is incomplete.
    ProducedValuesPartiallyCompared,
    /// Nonempty scope, every in-scope visual matched substantively, and no missing page.
    ProducedValuesMatched,
    /// At least one value or app-query failure.
    ProducedValuesFailed,
}

/// Counts and verdict over the visuals of a page or report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportVisualRollup {
    /// Value verdict.
    pub outcome: ReportOutcome,
    /// In-scope visuals.
    pub expected_visuals: u64,
    /// Visuals matched or failed by the matcher; excludes app-query failures.
    pub compared_visuals: u64,
    /// Matches with any non-null evidence.
    pub substantive_matches: u64,
    /// Matches of exclusively null values.
    pub all_null_matches: u64,
    /// Matcher or app-query failures.
    pub failed_visuals: u64,
    /// Conversion refusals.
    pub not_produced_visuals: u64,
    /// Out-of-scope visuals on in-scope pages.
    pub excluded_visuals: u64,
}

/// Report-wide visual and page counts and verdict.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportRollup {
    /// Counts and verdict across all in-scope pages.
    #[serde(flatten)]
    pub visuals: ReportVisualRollup,
    /// In-scope pages, including empty and missing ones.
    pub expected_pages: u64,
    /// Pages with at least one compared visual.
    pub compared_pages: u64,
    /// In-scope pages missing evidence.
    pub missing_pages: u64,
    /// Out-of-scope pages.
    pub excluded_pages: u64,
}

/// A report card or its definition does not satisfy the shared contract.
#[derive(Debug, thiserror::Error)]
#[error("invalid report card: {reason}{subject}")]
pub struct ReportCardError {
    reason: &'static str,
    subject: String,
}

impl ReportCardError {
    fn new(reason: &'static str) -> Self {
        Self {
            reason,
            subject: String::new(),
        }
    }

    fn at(mut self, kind: &str, id: &str) -> Self {
        if self.subject.is_empty() {
            self.subject.push_str(" (");
        } else {
            self.subject.pop();
            self.subject.push_str(", ");
        }
        let _ = write!(self.subject, "{kind} {id:?})");
        self
    }
}

/// SHA-256 of one exact source definition, or of bytewise-ordered relative paths and exact
/// bodies with length framing (`rfm-report-definition 1\n`, then big-endian `u64` lengths).
///
/// # Errors
///
/// The definition has no files, repeats a relative path, or uses a noncanonical path.
pub fn report_source_digest(files: &[(&str, &[u8])]) -> Result<String, ReportCardError> {
    if files.is_empty() {
        return Err(ReportCardError::new("source definition has no files"));
    }
    let mut files = files.to_vec();
    files.sort_unstable_by_key(|&(path, _)| path);
    if out_of_order(files.iter().map(|&(path, _)| path)).is_some()
        || files.iter().any(|&(path, _)| {
            path.contains('\\')
                || path.as_bytes().get(1) == Some(&b':')
                || path.split('/').any(|p| matches!(p, "" | "." | ".."))
        })
    {
        return Err(ReportCardError::new(
            "invalid or repeated source definition path",
        ));
    }
    if let [(_, bytes)] = files.as_slice() {
        return Ok(hex(&Sha256::digest(bytes)));
    }
    let mut hash = Sha256::new();
    hash.update(b"rfm-report-definition 1\n");
    for (path, body) in files {
        hash.update((path.len() as u64).to_be_bytes());
        hash.update(path.as_bytes());
        hash.update((body.len() as u64).to_be_bytes());
        hash.update(body);
    }
    Ok(hex(&hash.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

impl RunScorecard {
    /// Clear measurements on unusable pages, withhold matches with unusable evidence or
    /// incomplete statistics, then derive the report verdict and counts. This does not alter
    /// a Tableau card.
    ///
    /// # Errors
    ///
    /// The source comparator supplied inconsistent inventory, coverage or evidence.
    pub fn settle_report(&mut self) -> Result<(), ReportCardError> {
        let ScorecardSource::Report { report } = &mut self.source else {
            return Ok(());
        };
        if report.evidence_status == ReportEvidenceStatus::Missing {
            self.captured_at = None;
        }
        let mut missing = BTreeSet::new();
        for page in &mut report.pages {
            if let Some(reason) = forced_missing(report.evidence_status) {
                page.input.coverage = ReportCoverage::Missing;
                page.input.missing_reason = Some(reason);
            }
            if page.input.coverage == ReportCoverage::Missing {
                missing.insert(page.input.id.as_str());
            }
        }
        for visual in &mut report.visuals {
            visual
                .check_measures()
                .and_then(|()| visual.check_reason_order())
                .map_err(|error| error.at("visual", &visual.id))?;
            let matched = visual.outcome == ReportVisualOutcome::ProducedValuesMatched;
            let unavailable = missing.contains(visual.page_id.as_str())
                || report.evidence_status != ReportEvidenceStatus::Available;
            if matched
                && (!visual.reasons.is_empty()
                    || (!unavailable && visual.window_check.is_some())
                    || visual.refusal_code.is_some())
            {
                return Err(ReportCardError::new(
                    "a claimed match has reasons, a window check or a refusal",
                )
                .at("visual", &visual.id));
            }
            if unavailable {
                visual.clear_unusable_evidence();
                continue;
            }
            if !matched {
                continue;
            }
            if visual.measures.is_empty() {
                if visual.row_counts_disagree() {
                    return Err(ReportCardError::new(
                        "a claimed key-only match has unequal row counts",
                    )
                    .at("visual", &visual.id));
                }
                visual.withhold(ReportVisualReason::NoCellCompared);
            } else if visual.detail_rows().is_some_and(|rows| {
                visual
                    .measures
                    .iter()
                    .any(|m| m.compared_detail_cells < rows)
            }) {
                visual.withhold(ReportVisualReason::MatchingUndecided);
            }
        }
        let verdict = self.derive_report()?;
        if let (Some(verdict), ScorecardSource::Report { report }) = (verdict, &mut self.source) {
            for (page, rollup) in report.pages.iter_mut().zip(verdict.pages) {
                page.rollup = rollup;
            }
            report.rollup = verdict.rollup;
            self.result = verdict.result;
            self.failures = verdict.failures;
        }
        Ok(())
    }

    pub(super) fn validate_report(&self) -> Result<(), ReportCardError> {
        let (Some(verdict), ScorecardSource::Report { report }) =
            (self.derive_report()?, &self.source)
        else {
            return Ok(());
        };
        if verdict.result != self.result
            || verdict.failures != self.failures
            || verdict.rollup != report.rollup
        {
            return Err(ReportCardError::new(
                "roll-up, result or failures disagree with evidence",
            ));
        }
        for (page, rollup) in report.pages.iter().zip(&verdict.pages) {
            if &page.rollup != rollup {
                return Err(ReportCardError::new(
                    "roll-up, result or failures disagree with evidence",
                )
                .at("page", &page.input.id));
            }
        }
        Ok(())
    }

    fn derive_report(&self) -> Result<Option<ReportVerdict>, ReportCardError> {
        let ScorecardSource::Report { report } = &self.source else {
            return Ok(None);
        };
        if self.version != RUN_SCORECARD_VERSION {
            return Err(ReportCardError::new("unsupported report scorecard version"));
        }
        if self.passed
            || self.unevaluated.is_empty()
            || !self.worksheets.is_empty()
            || !self.dashboards.is_empty()
            || !self.gates.is_empty()
        {
            return Err(ReportCardError::new(
                "report claims a pass or has inconsistent gate coverage",
            ));
        }
        // A report compares visuals, not gates: its derived failed checks are always empty.
        if !self.failed_checks.is_empty() {
            return Err(ReportCardError::new(
                "failed checks disagree with report evidence",
            ));
        }
        if self.accepted_deviations.is_some() {
            return Err(ReportCardError::new(
                "a report cannot carry accepted deviations",
            ));
        }
        report.check_provenance(self.captured_at.as_deref())?;
        report.derive().map(Some)
    }
}

struct ReportVerdict {
    result: RunResult,
    failures: Vec<String>,
    pages: Vec<ReportVisualRollup>,
    rollup: ReportRollup,
}

impl ReportScore {
    fn check_provenance(&self, stamp: Option<&str>) -> Result<(), ReportCardError> {
        if self.file.is_empty() || self.kind.is_empty() {
            return Err(ReportCardError::new("empty report file or kind"));
        }
        for (digest, message) in [
            (
                &self.rules_print,
                "`rulesPrint` must be 64 lowercase hexadecimal digits",
            ),
            (
                &self.source_digest,
                "`sourceDigest` must be 64 lowercase hexadecimal digits",
            ),
        ] {
            if !valid_digest(digest) {
                return Err(ReportCardError::new(message));
            }
        }
        let missing = self.evidence_status == ReportEvidenceStatus::Missing;
        if (missing && self.capture_digest.is_some())
            || (!missing && !self.capture_digest.as_deref().is_some_and(valid_digest))
        {
            return Err(ReportCardError::new(
                "capture digest disagrees with evidence status or is not SHA-256",
            ));
        }
        if (missing && stamp.is_some())
            || (self.evidence_status == ReportEvidenceStatus::Available && stamp.is_none())
            || stamp.is_some_and(|s| !valid_timestamp(s))
        {
            return Err(ReportCardError::new(
                "capturedAt must be RFC 3339 and agree with evidence status",
            ));
        }
        Ok(())
    }

    fn derive(&self) -> Result<ReportVerdict, ReportCardError> {
        if let Some(id) = partition_problem(
            &self.page_scope,
            self.pages.iter().map(|p| p.input.id.as_str()),
            &self.excluded_pages,
        )
        .or_else(|| {
            self.excluded_pages
                .iter()
                .find_map(|p| (p.reason != ReportExclusionReason::Hidden).then_some(p.id.as_str()))
        }) {
            return Err(page_inventory_error().at("page", id));
        }
        if let Some(id) = out_of_order(self.visuals.iter().map(|v| v.id.as_str())) {
            return Err(page_inventory_error().at("visual", id));
        }
        let mut by_page: BTreeMap<&str, Vec<_>> = BTreeMap::new();
        for visual in &self.visuals {
            by_page.entry(&visual.page_id).or_default().push(visual);
        }
        let mut visual_ids = BTreeSet::new();
        let mut failures = BTreeMap::new();
        let mut pages = Vec::with_capacity(self.pages.len());
        let mut rollup = ReportRollup {
            expected_pages: self.pages.len() as u64,
            excluded_pages: self.excluded_pages.len() as u64,
            ..ReportRollup::default()
        };
        for page in &self.pages {
            let page = &page.input;
            let present = page.coverage == ReportCoverage::Present;
            if present == page.missing_reason.is_some()
                || forced_missing(self.evidence_status)
                    .is_some_and(|reason| page.missing_reason != Some(reason))
            {
                return Err(ReportCardError::new(
                    "page coverage and missing reason disagree with evidence",
                )
                .at("page", &page.id));
            }
            let visuals = by_page.remove(page.id.as_str()).unwrap_or_default();
            if let Some(id) = partition_problem(
                &page.visual_scope,
                visuals.iter().map(|v| v.id.as_str()),
                &page.exclusions,
            )
            .or_else(|| {
                page.visual_scope.iter().find_map(|scope| {
                    (!visual_ids.insert(scope.id.as_str())).then_some(scope.id.as_str())
                })
            }) {
                return Err(ReportCardError::new(
                    "visual inventory does not match the ordered, report-wide declaration",
                )
                .at("visual", id)
                .at("page", &page.id));
            }
            let mut tally = ReportVisualRollup {
                expected_visuals: page.visual_scope.iter().filter(|s| s.in_scope).count() as u64,
                excluded_visuals: page.exclusions.len() as u64,
                ..ReportVisualRollup::default()
            };
            for visual in visuals {
                let matcher_failed = visual
                    .validate(present)
                    .map_err(|error| error.at("visual", &visual.id))?;
                tally.compared_visuals += u64::from(matcher_failed || visual.evidence.is_some());
                match visual.evidence {
                    Some(ReportMatchEvidence::Substantive) => tally.substantive_matches += 1,
                    Some(ReportMatchEvidence::AllNull) => tally.all_null_matches += 1,
                    None => (),
                }
                match visual.outcome {
                    ReportVisualOutcome::ProducedValuesFailed => {
                        tally.failed_visuals += 1;
                        let reasons = visual
                            .reasons
                            .iter()
                            .map(|r| r.as_str())
                            .collect::<Vec<_>>();
                        failures.insert(
                            &visual.id,
                            format!("{:?}: {}", visual.id, reasons.join(", ")),
                        );
                    }
                    ReportVisualOutcome::NotProduced => tally.not_produced_visuals += 1,
                    _ => (),
                }
            }
            tally.outcome = tally.outcome(!present);
            rollup.compared_pages += u64::from(tally.compared_visuals > 0);
            rollup.missing_pages += u64::from(!present);
            rollup.visuals.add(&tally);
            pages.push(tally);
        }
        if let Some(visual) = by_page.values().flatten().next() {
            return Err(
                ReportCardError::new("visual is linked to a page outside the declaration")
                    .at("visual", &visual.id)
                    .at("page", &visual.page_id),
            );
        }
        rollup.visuals.outcome = rollup.visuals.outcome(rollup.missing_pages > 0);
        let result = match rollup.visuals.outcome {
            ReportOutcome::ProducedValuesFailed => RunResult::Failed,
            ReportOutcome::ProducedValuesMatched => RunResult::PassedNotFullyEvaluated,
            _ => RunResult::NotFullyCompared,
        };
        Ok(ReportVerdict {
            result,
            failures: failures.into_values().collect(),
            pages,
            rollup,
        })
    }
}

fn page_inventory_error() -> ReportCardError {
    ReportCardError::new("page or visual inventory does not match the ordered declaration")
}

fn partition_problem<'a>(
    scope: &'a [ReportScope],
    present: impl Iterator<Item = &'a str>,
    excluded: &'a [ReportExclusion],
) -> Option<&'a str> {
    let declared = |in_scope| {
        scope
            .iter()
            .filter(move |s| s.in_scope == in_scope)
            .map(|s| s.id.as_str())
    };
    out_of_order(scope.iter().map(|s| s.id.as_str()))
        .or_else(|| first_difference(declared(true), present))
        .or_else(|| first_difference(declared(false), excluded.iter().map(|e| e.id.as_str())))
        .or_else(|| {
            excluded
                .iter()
                .find_map(|e| e.kind.is_empty().then_some(e.id.as_str()))
        })
}

fn first_difference<'a>(
    mut declared: impl Iterator<Item = &'a str>,
    mut actual: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    declared
        .find_map(|expected| match actual.next() {
            Some(id) if expected == id => None,
            Some(id) => Some(expected.min(id)),
            None => Some(expected),
        })
        .or_else(|| actual.next())
}

fn out_of_order<'a>(mut ids: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut previous = "";
    ids.find(|&id| {
        let invalid = previous >= id;
        previous = id;
        invalid
    })
}

fn forced_missing(status: ReportEvidenceStatus) -> Option<ReportMissingReason> {
    match status {
        ReportEvidenceStatus::Available => None,
        ReportEvidenceStatus::Missing => Some(ReportMissingReason::NoRecord),
        ReportEvidenceStatus::Invalid => Some(ReportMissingReason::NoUsableEvidence),
    }
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_timestamp(stamp: &str) -> bool {
    let Some((date, offset)) = stamp.split_at_checked(19) else {
        return false;
    };
    if !date.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        10 => matches!(b, b'T' | b't'),
        13 | 16 => b == b':',
        _ => b.is_ascii_digit(),
    }) {
        return false;
    }
    if super::temporal::parse_date(&date[..10]).is_none()
        || &date[11..13] > "23"
        || &date[14..16] > "59"
        || &date[17..19] > "60"
    {
        return false;
    }
    let offset = if let Some(fraction) = offset.strip_prefix('.') {
        let end = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if end == 0 {
            return false;
        }
        &fraction[end..]
    } else {
        offset
    };
    matches!(
        offset.as_bytes(),
        [b'Z' | b'z']
            | [
                b'+' | b'-',
                b'0'..=b'2',
                b'0'..=b'9',
                b':',
                b'0'..=b'5',
                b'0'..=b'9'
            ]
    ) && offset
        .as_bytes()
        .get(1..3)
        .is_none_or(|hours| hours <= b"23")
}

fn decisive(reasons: &[ReportVisualReason]) -> bool {
    let classes = reasons
        .iter()
        .filter_map(|r| match r {
            ReportVisualReason::Mismatch(class) => Some(*class),
            _ => None,
        })
        .collect::<Vec<_>>();
    !classes.is_empty() && classes.len() == reasons.len() && !report_matching_undecided(&classes)
}

impl ReportVisual {
    fn clear_unusable_evidence(&mut self) {
        self.capture_rows = None;
        self.candidate_rows = None;
        self.independent_count = None;
        self.window_check = None;
        if self.outcome == ReportVisualOutcome::ProducedValuesMatched {
            self.withhold(ReportVisualReason::NoUsableEvidence);
        } else {
            if self.outcome == ReportVisualOutcome::ProducedNotCompared
                && let Ok(index) = self.reasons.binary_search(&ReportVisualReason::Windowed)
            {
                self.reasons.remove(index);
                let reason = ReportVisualReason::NoUsableEvidence;
                if let Err(index) = self.reasons.binary_search(&reason) {
                    self.reasons.insert(index, reason);
                }
            }
            self.clear_measurements();
        }
    }

    fn withhold(&mut self, reason: ReportVisualReason) {
        self.outcome = ReportVisualOutcome::ProducedNotCompared;
        self.reasons = vec![reason];
        self.evidence = None;
        self.window_check = None;
        self.clear_measurements();
    }

    fn clear_measurements(&mut self) {
        for measure in &mut self.measures {
            *measure = ReportMeasure {
                column: std::mem::take(&mut measure.column),
                ..ReportMeasure::default()
            };
        }
    }

    fn row_counts_disagree(&self) -> bool {
        let mut counts = [
            self.capture_rows,
            self.candidate_rows,
            self.independent_count,
        ]
        .into_iter()
        .flatten();
        counts
            .next()
            .is_some_and(|first| counts.any(|count| count != first))
    }

    fn detail_rows(&self) -> Option<u64> {
        self.capture_rows.filter(|&rows| {
            rows > 0
                && self.candidate_rows == Some(rows)
                && self.independent_count.is_none_or(|count| count == rows)
        })
    }

    fn check_measures(&self) -> Result<(), ReportCardError> {
        if let Some(id) = out_of_order(self.measure_ids.iter().map(String::as_str)).or_else(|| {
            first_difference(
                self.measure_ids.iter().map(String::as_str),
                self.measures.iter().map(|m| m.column.as_str()),
            )
        }) {
            return Err(
                ReportCardError::new("measures do not match the ordered declaration")
                    .at("measure", id),
            );
        }
        for m in &self.measures {
            if m.compared_detail_cells > m.compared_cells
                || m.identical_cells > m.compared_cells
                || m.non_null_cells > m.compared_cells
                || m.mixed_type_cells > m.non_null_cells
                || [self.capture_rows, self.candidate_rows]
                    .into_iter()
                    .flatten()
                    .any(|rows| m.compared_detail_cells > rows)
            {
                return Err(
                    ReportCardError::new("measure counts exceed their denominators")
                        .at("measure", &m.column),
                );
            }
            if m.compared_cells - m.identical_cells > m.non_null_cells {
                return Err(
                    ReportCardError::new("non-identical cells exceed non-null cells")
                        .at("measure", &m.column),
                );
            }
            if m.max_absolute_difference
                .is_some_and(|d| !d.is_finite() || d < 0.0 || m.compared_cells == 0)
            {
                return Err(ReportCardError::new(
                    "maximum absolute difference must be measured, finite and nonnegative",
                )
                .at("measure", &m.column));
            }
            if m.compared_cells == m.identical_cells
                && m.max_absolute_difference.is_some_and(|d| d > 0.0)
            {
                return Err(ReportCardError::new(
                    "maximum absolute difference is positive but all cells are identical",
                )
                .at("measure", &m.column));
            }
        }
        Ok(())
    }

    fn check_reason_order(&self) -> Result<(), ReportCardError> {
        if self.reasons.windows(2).any(|p| p[0] >= p[1]) {
            return Err(ReportCardError::new(
                "visual reasons must be unique and in declaration order",
            ));
        }
        Ok(())
    }

    fn validate(&self, usable: bool) -> Result<bool, ReportCardError> {
        use ReportVisualOutcome::*;
        use ReportVisualReason::*;

        self.check_measures()?;
        self.check_reason_order()?;
        if !usable
            && (self.capture_rows.is_some()
                || self.candidate_rows.is_some()
                || self.independent_count.is_some()
                || self.window_check.is_some())
        {
            return Err(ReportCardError::new(
                "unusable evidence cannot carry row counts or a window check",
            ));
        }
        if self.window_check.is_some() != self.reasons.contains(&Windowed)
            || self.refusal_code.is_some() != (self.outcome == NotProduced)
            || self.evidence.is_some() != (self.outcome == ProducedValuesMatched)
        {
            return Err(ReportCardError::new(
                "inconsistent window check, refusal code or match evidence",
            ));
        }
        let reasons = self.reasons.as_slice();
        let query_failed = matches!(
            reasons,
            [AppQueryRefused | QueryTimedOut | QueryMemoryLimit]
        );
        let matcher_failed = self.outcome == ProducedValuesFailed && !query_failed;
        let valid = match self.outcome {
            NotProduced => {
                reasons == [Refused] && self.refusal_code.as_deref().is_some_and(valid_refusal)
            }
            ProducedNotCompared => {
                !reasons.is_empty()
                    && reasons.iter().all(|r| {
                        !matches!(
                            r,
                            Refused
                                | AppQueryRefused
                                | QueryTimedOut
                                | QueryMemoryLimit
                                | Mismatch(_)
                        )
                    })
            }
            ProducedValuesFailed if matcher_failed => usable && decisive(reasons),
            ProducedValuesFailed => query_failed,
            ProducedValuesMatched => {
                let evidence = if self.measures.iter().any(|m| m.non_null_cells > 0) {
                    ReportMatchEvidence::Substantive
                } else {
                    ReportMatchEvidence::AllNull
                };
                usable
                    && reasons.is_empty()
                    && self.evidence == Some(evidence)
                    && !self.measures.is_empty()
                    && self.detail_rows().is_some_and(|rows| {
                        self.measures
                            .iter()
                            .all(|m| m.compared_detail_cells == rows)
                    })
            }
        };
        if !valid {
            return Err(ReportCardError::new(
                "visual outcome, reasons or measured evidence are inconsistent",
            ));
        }
        if !matcher_failed
            && self.evidence.is_none()
            && let Some(measure) = self.measures.iter().find(|m| m.compared_cells != 0)
        {
            return Err(
                ReportCardError::new("unjudged measures must be zero-count stubs")
                    .at("measure", &measure.column),
            );
        }
        Ok(matcher_failed)
    }
}

fn valid_refusal(code: &str) -> bool {
    code.len() <= 128
        && code
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

impl ReportVisualRollup {
    fn add(&mut self, other: &Self) {
        self.expected_visuals += other.expected_visuals;
        self.compared_visuals += other.compared_visuals;
        self.substantive_matches += other.substantive_matches;
        self.all_null_matches += other.all_null_matches;
        self.failed_visuals += other.failed_visuals;
        self.not_produced_visuals += other.not_produced_visuals;
        self.excluded_visuals += other.excluded_visuals;
    }

    fn outcome(&self, missing_page: bool) -> ReportOutcome {
        if self.failed_visuals > 0 {
            ReportOutcome::ProducedValuesFailed
        } else if !missing_page
            && self.expected_visuals > 0
            && self.substantive_matches == self.expected_visuals
        {
            ReportOutcome::ProducedValuesMatched
        } else if self.substantive_matches > 0 || self.all_null_matches > 0 {
            ReportOutcome::ProducedValuesPartiallyCompared
        } else {
            ReportOutcome::ProducedNotCompared
        }
    }
}
