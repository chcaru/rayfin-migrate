//! Gate contracts: the inputs and reports of the validation gates.
//!
//! The gates themselves live in `rfm-validate`; this module holds what crosses process and
//! language boundaries, so that the CLI, the scorecard and other tools share one definition:
//!
//! - [`GateOutcome`], the three-valued result every gate reports;
//! - [`Cell`] and [`ValueType`], the neutral value model the gates compare;
//! - [`CandidateTable`], the migrated side's result of one worksheet query, in a JSON form that
//!   can be written by hand or by another tool;
//! - [`ColumnMapping`], which oracle column corresponds to which candidate column, and how each
//!   is compared;
//! - [`G1Report`] and [`G1CaptureReport`], the reports of gate G1 (values);
//! - [`G2Report`], gate G2 (formats): the app's formats against Tableau's summary data;
//! - [`G3Report`], gate G3 for parameters: G1 after an interaction, on what the app sent;
//! - [`G4aReport`], [`G4bReport`], [`G4cReport`] and [`G6Report`], the reports of the gates on a
//!   generated app;
//! - [`LiveDataReport`] and [`DataMode`], the live mode of the gates on a generated app;
//! - [`ModuleConformanceReport`], conformance in the app gates: the app's query modules against the
//!   plan's in every conformance state;
//! - [`G5Report`], the report of gate G5 (speed);
//! - [`RunScorecard`], the scorecard of a whole run, including [`ReportScore`] for reports.
//!
//! [`temporal`] parses and formats the ISO 8601 dates and date-times that cells carry.

mod candidate;
mod cell;
mod g1;
mod g2;
mod g3;
mod g4;
mod g5;
mod g6;
mod live;
mod mapping;
mod modules;
mod report;
mod run;
pub mod temporal;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use candidate::{CandidateColumn, CandidateTable};
pub use cell::{Cell, CellError, ValueType};
pub use g1::{
    CaptureFailures, CellDifference, ColumnReport, ColumnRole, Diagnosis, Evidence, FailureTally,
    G1CaptureReport, G1Class, G1Report, G1Summary, GroupExample, GroupSet, IgnoredColumn, Issue,
    IssueKind, LayerNullCells, LayerNullVerdict, MeasureColumnDiff, MeasureDiffs,
    MultiplicityDiffs, MultiplicityExample, NearMiss, NearMisses, NotEvaluable, NotEvaluableReason,
    OracleFailure, RowCounts, RowExample, RowPair, RowSet, Side, SideCounts, Spread, Strength,
    TargetRef, Unresolved,
};
pub use g2::{
    G2_FORMAT_CHECK, G2Difference, G2Field, G2MarkField, G2MarkSource, G2Report, G2Source,
    G2Worksheet,
};
pub use g3::{
    G3Check, G3Clicked, G3Expected, G3Finding, G3NotScenario, G3Report, G3Scenario, G3Sheet,
};
pub use g4::{
    AppNotEvaluable, AppNotEvaluableReason, AppTooltipsEmpty, ColourHistogram, ColourSide,
    DifferenceDirection, EvidenceCheck, EvidenceCheckKind, EvidenceCount, EvidenceDifference,
    EvidenceStatus, EvidenceSummary, G4aDisagreement, G4aDisagreementKind, G4aLayerData,
    G4aOutline, G4aReferenceData, G4aReport, G4aTotalData, G4aWorksheet, G4bCounts, G4bDashboard,
    G4bIssue, G4bIssueKind, G4bReport, G4bUnchecked, G4bZone, G4cDashboard, G4cReport, G4cZone,
    MarkColourEvidence, PaintedColour, PixelRect, RowWindow, RowWindowBy, Similarity,
    SimilarityZoneKind, TOOLTIP_LINE_VERSION, TooltipCoverage, TooltipDifference,
    TooltipDifferenceKind, TooltipLine, TooltipReason, TooltipStatus, TooltipTies, TooltipTotals,
    TooltipUnpaired, TooltipUnpairedCounts, TooltipUnpairedReason, ZoneSimilarity,
};
pub use g5::{
    G5_LOAD_CEILING_MS, G5_QUERY_BUDGET_MS, G5_RUNS, G5Check, G5CheckKind, G5Dashboard, G5IdleLoad,
    G5Limit, G5LimitReason, G5Query, G5Reference, G5Report, G5Separate, G5Series, G5Stage,
    RequestPath, TableauTiming,
};
pub use g6::{
    Advisory, G6NotEvaluable, G6NotEvaluableReason, G6Report, G6Step, G6StepKind, LibraryLayer,
    SheetLayer,
};
pub use live::{DataMode, LiveCallRecord, LiveCallStatus, LiveDataReport, LiveField, LiveQuery};
pub use mapping::{
    BooleanEncoding, ColumnMapping, ColumnRule, DEFAULT_ABSOLUTE_TOLERANCE,
    DEFAULT_RELATIVE_TOLERANCE, IgnoredCandidate, Tolerance,
};
pub use modules::{
    LeftOut, MODULE_CONFORMANCE_CHECK, ModuleAnswer, ModuleConformance, ModuleConformanceReport,
    StateDifference,
};
pub use report::{
    ReportCardError, ReportCoverage, ReportExclusion, ReportExclusionReason, ReportMatchEvidence,
    ReportMeasure, ReportMissingReason, ReportOutcome, ReportPage, ReportPageInput, ReportRollup,
    ReportScope, ReportScore, ReportVisual, ReportVisualRollup, ReportWindowCheck,
    report_matching_undecided, report_source_digest,
};
pub use run::{
    Acceptance, AcceptedDeviations, AppSummary, CarriedStep, CheckScope, ConflictKind, Coverage,
    CpuLoad, DashboardScore, DeploySummary, DeviationEntry, DomainCounts, FailedCheck, FixturePlan,
    FleetSummary, GateCard, GateId, InvalidDeviation, LandedGates, LibraryChange, MergeConflict,
    PackagesIdentity, PageTime, RUN_SCORECARD_VERSION, Regeneration, ReportEvidenceStatus,
    ReportVisualOutcome, ReportVisualReason, RunResult, RunScorecard, ScorecardSource,
    SheetDomains, SheetTooltips, SpeedDashboard, SpeedPath, SpeedQuery, SpeedSeparate,
    SpeedSummary, SpeedTail, StepScore, StepStatus, Tally, ToolIdentity, TooltipsLine,
    TooltipsStatus, Unevaluated, UnheldDates, WorkbookIdentity, WorksheetScore, WorkspaceItems,
};

/// The result of a gate for one item.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum GateOutcome {
    /// The item was checked and meets the gate.
    Pass,
    /// The item was checked and does not meet the gate.
    Fail,
    /// The item could not be checked: the reference is missing or unusable, or there is nothing
    /// to compare against. Never a pass.
    NotEvaluable,
}

impl GateOutcome {
    /// The outcome as serialized, for example `notEvaluable`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::NotEvaluable => "notEvaluable",
        }
    }
}

impl std::fmt::Display for GateOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
