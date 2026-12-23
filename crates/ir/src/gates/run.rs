//! The scorecard of a whole run (`rayfin-migrate run`): from a workbook to a gated, deployed and
//! source-controlled app. One JSON document per run; the scorecard page is generated from it
//! alone. It holds no environment identifier, URL of a deployment, user name, token or absolute
//! path: artifact paths are relative to the run's output directory.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DataMode, Evidence, G1Class, G5IdleLoad, G5Series, GateOutcome};

/// Version of the [`RunScorecard`] format. 2: the run's [`RunResult`], its failed checks and the
/// accepted deviations that matched them. 3: a stale accepted deviation (its check passed) fails
/// the run; one whose check was not made is listed as unused; the branch read is the remote's
/// when the fleet has one. 4: the prints a stale verdict is found by: each worksheet's query
/// ([`WorksheetScore::query_print`]) and the model's derive program
/// ([`RunScorecard::model_print`]), as a census of the run's tool plans them. 5: each
/// worksheet's tooltip line ([`WorksheetScore::tooltips`]), the gates left unevaluated for want
/// of an input the user can give ([`RunScorecard::unevaluated`]) and the result
/// [`RunResult::PassedNotFullyEvaluated`]; an earlier scorecard has its tooltips unrecorded and
/// its unevaluated gates derived from its G4c cards. 6: the domain gate ([`GateId::Domains`]):
/// each worksheet's filter controls ([`WorksheetScore::domains`]), a failing control failing the
/// run and a capture without domains leaving the gate unevaluated; an earlier scorecard has its
/// controls unrecorded.
/// 7: the digest of each gate's rules the run judged with ([`RunScorecard::rules`]); an earlier
/// scorecard has them unrecorded, and a verdict read from it is judged under unknown rules.
/// 8: unpaired tooltip samples are counted separately and no longer counted as compared.
/// 9: a report source, its evidence status, `rulesPrint` and a result for an incomplete
/// comparison. An earlier report card without `rulesPrint` is refused: its rules are unknown.
/// Main's previous version 9 reader accepts this form but drops `reasons` and `rulesPrint`.
/// No comparator is registered and no report card was published, so this has no effect.
/// Adding a reason does not raise the version: a reader of this form that does not know the
/// new code refuses the whole card.
pub const RUN_SCORECARD_VERSION: u32 = 9;

/// The scorecard of one run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(transform = refuse_both_sources)]
pub struct RunScorecard {
    /// Version of this format: [`RUN_SCORECARD_VERSION`].
    pub version: u32,
    /// The tool that ran.
    pub tool: ToolIdentity,
    /// The TypeScript packages the run generated and built the app with; absent in a scorecard
    /// written before they were recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<PackagesIdentity>,
    /// The source, tagged by its `workbook` or `report` field.
    #[serde(flatten)]
    pub source: ScorecardSource,
    /// When the oracle's data capture the run gated against was taken (RFC 3339), when it had
    /// one: the instant a worksheet that reads the clock is planned at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at: Option<String>,
    /// The generated app, when the run got that far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppSummary>,
    /// Whether the run passed outright: every visible worksheet is planned, emitted without a
    /// placeholder, and passes every gate that could be evaluated, every step ran, and no gate
    /// was left unevaluated for want of an input the user can give. False when a failure was
    /// accepted as a deviation or a gate is in [`Self::unevaluated`]: see [`Self::result`].
    pub passed: bool,
    /// The run's result: passed, passed with accepted deviations, passed but not fully
    /// evaluated, not fully compared, or failed.
    pub result: RunResult,
    /// Whether the run was fixture-only: the data planned offline, no Fabric reached, and G0,
    /// G1, the domains and every live gate not run. Such a run's result is always failed; only
    /// its fixture gates are read, to compare two builds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixture_only: bool,
    /// What a fixture-only run's offline plan was made on; absent when the run was not
    /// fixture-only or its data was not planned, and in a scorecard written before it was
    /// recorded (which planned on synthetic names).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixture_plan: Option<FixturePlan>,
    /// The gates on how the app looks or behaves that this run could not evaluate for want of an
    /// input the user can give, each with what to supply. Recorded whatever the result; when
    /// nothing failed in a Tableau run, they make the result [`RunResult::PassedNotFullyEvaluated`].
    /// A report also lists the gates not run when it is [`RunResult::NotFullyCompared`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unevaluated: Vec<Unevaluated>,
    /// Why it did not pass, in plain sentences, without the failures accepted as deviations;
    /// empty unless the result is failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
    /// Every check that failed at a gate, by the identifier an accepted deviation names it with,
    /// and whether one accepted it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_checks: Vec<FailedCheck>,
    /// The accepted deviations read for the app, when a fleet checkout was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_deviations: Option<AcceptedDeviations>,
    /// Tokens spent by language models: always zero, the run is deterministic.
    pub tokens: u64,
    /// One entry per gate and data mode, in a fixed order.
    pub gates: Vec<GateCard>,
    /// Per dashboard of the app.
    pub dashboards: Vec<DashboardScore>,
    /// Per visible worksheet, in the workbook's order.
    pub worksheets: Vec<WorksheetScore>,
    /// The print of the model's derive program in the plan a census of this tool would make of
    /// the workbook (16 hex digits, `none` without a table; `rfm_run::judged`): what main's
    /// census is compared with to tell whether a worksheet's verdict is stale. Absent when that
    /// plan could not be made or read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_print: Option<String>,
    /// The digest of each gate's rules this run judged with, by gate (`rfm_run::rules`: a
    /// SHA-256 of the gate's own source files, made when the tool was built): what a truth row
    /// read from this scorecard says it was judged under. Empty in a scorecard written before
    /// they were recorded.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, String>,
    /// A stated deviation of the data: per model column, the dates the semantic model cannot
    /// hold (before 1899-12-30 or after 9999-12-31), written as null with their rows kept. A
    /// worksheet that shows such a value fails G1 on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unheld_dates: Vec<UnheldDates>,
    /// G5, as far as it could be measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<SpeedSummary>,
    /// The deploy, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deploy: Option<DeploySummary>,
    /// Landing in a fleet checkout, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet: Option<FleetSummary>,
    /// The workspace items this run created, deleted and left: what the workbook occupies of
    /// the workspace's 1,000 items.
    #[serde(default)]
    pub items: WorkspaceItems,
    /// Every step, in the order it ran, with its status and time.
    pub steps: Vec<StepScore>,
    /// Constructs drawn as placeholders, with their count.
    pub placeholders: BTreeMap<String, usize>,
    /// What the drawn sheets leave out, by construct, with the sheets that leave it out: counted
    /// with the placeholders for completeness (an app with one is not complete).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub omissions: BTreeMap<String, usize>,
    /// Whether the workbook is wholly migrated ([`crate::reach`]), when the run planned the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated: Option<crate::reach::Migrated>,
    /// Diagnostics of the assembly, by code, with their count.
    pub diagnostics: BTreeMap<String, usize>,
    /// Artifacts by name, as paths relative to the output directory with `/` separators.
    pub artifacts: BTreeMap<String, String>,
}

/// What a fixture-only run's data was planned on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", tag = "basis")]
pub enum FixturePlan {
    /// Synthetic table and column names and no statistics: the rules that read statistics are
    /// off, so a worksheet one of them blocks on Fabric may be planned, and its names differ.
    Synthetic,
    /// The names, types and statistics of the staged copy an earlier run on Fabric left, with
    /// the rules that read statistics on: what the data path plans on.
    #[serde(rename_all = "camelCase")]
    StagedCopy {
        /// The copy's staging run, which its statistics are of.
        staging_run: String,
        /// The statistics program that computed them: this build's (a copy otherwise is
        /// refused), as the first 12 hex digits of its key.
        statistics_program: String,
    },
}

/// The dates of one model column the model cannot hold, written as null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnheldDates {
    /// The model table.
    pub table: String,
    /// The column.
    pub column: String,
    /// How many values were written as null.
    pub count: u64,
}

/// The tool that ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolIdentity {
    /// The tool's version.
    pub version: String,
    /// The commit the tool was built from, with `-dirty` when its sources differed from it;
    /// `unknown` when not known.
    pub commit: String,
}

/// The TypeScript packages (`kit` and `assembler`) a run used: read when the run starts, from
/// the checkout `RFM_PACKAGES_DIR` names or else the one the tool was built in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PackagesIdentity {
    /// The commit of the checkout they were read from, with `-dirty` when its tree had changes;
    /// `unknown` when not known. It differs from the tool's when the checkout moved after the
    /// build or the packages are pinned elsewhere.
    pub commit: String,
    /// The kit's source hash (its build's `dist.source.json`).
    pub kit: String,
    /// The assembler's source hash.
    pub assembler: String,
}

/// The source workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookIdentity {
    /// The file name.
    pub file: String,
    /// SHA-256 of the file, in lowercase hex.
    pub sha256: String,
    /// The published view the oracle captured.
    pub view_url: String,
    /// SHA-256 of the oracle's data capture the run was given; absent when it had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_sha256: Option<String>,
    /// The data capture's path, with the home directory as `~`; absent when it had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<String>,
    /// SHA-256 of the oracle's rendered view (the evidence) the run was given; absent when it had
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_sha256: Option<String>,
    /// The rendered view's path, with the home directory as `~`; absent when it had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// When the view is a corpus sample's: its files against the sample's pins
    /// (`corpus/captures.lock.toml` of the tool's source).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<crate::pins::SamplePins>,
}

fn refuse_both_sources(schema: &mut schemars::Schema) {
    // The source is flattened; test key presence without constraining the other card fields.
    schema.insert(
        "not".to_owned(),
        serde_json::json!({"required": ["workbook", "report"]}),
    );
}

/// Exactly one source identity. The Tableau variant retains the legacy JSON shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ScorecardSource {
    /// The Tableau workbook and its published view.
    Tableau {
        /// Identity and provenance of the workbook.
        workbook: Box<WorkbookIdentity>,
    },
    /// A report comparison, with no Tableau view.
    Report {
        /// Identity and comparison coverage of the report.
        report: ReportScore,
    },
}

impl<'de> Deserialize<'de> for ScorecardSource {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;

        fn present<'de, D: serde::Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<serde_json::Value>, D::Error> {
            serde_json::Value::deserialize(deserializer).map(Some)
        }

        #[derive(Deserialize)]
        struct SourceFields {
            #[serde(default, deserialize_with = "present")]
            workbook: Option<serde_json::Value>,
            #[serde(default, deserialize_with = "present")]
            report: Option<serde_json::Value>,
        }

        // Check key presence before decoding either payload, even when a value is null.
        let fields = SourceFields::deserialize(deserializer)?;
        match (fields.workbook, fields.report) {
            (Some(workbook), None) => serde_json::from_value(workbook)
                .map(|workbook| Self::Tableau { workbook })
                .map_err(D::Error::custom),
            (None, Some(report)) => serde_json::from_value(report)
                .map(|report| Self::Report { report })
                .map_err(D::Error::custom),
            (Some(_), Some(_)) => Err(D::Error::custom(
                "scorecard has both `workbook` and `report`",
            )),
            (None, None) => Err(D::Error::custom(
                "scorecard has neither `workbook` nor `report`",
            )),
        }
    }
}

impl ScorecardSource {
    /// The source's file name.
    #[must_use]
    pub fn file(&self) -> &str {
        match self {
            Self::Tableau { workbook } => &workbook.file,
            Self::Report { report } => &report.file,
        }
    }

    /// The Tableau identity, if this is a workbook.
    #[must_use]
    pub fn workbook(&self) -> Option<&WorkbookIdentity> {
        match self {
            Self::Tableau { workbook } => Some(workbook),
            Self::Report { .. } => None,
        }
    }
}

/// A report's comparison evidence, without captured values or query text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportScore {
    /// The source file name.
    pub file: String,
    /// Whether there was a usable capture record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_status: Option<ReportEvidenceStatus>,
    /// SHA-256 of the report comparison's own rules, including the registered source rules,
    /// in 64 lowercase hexadecimal digits.
    #[serde(deserialize_with = "read_report_rules_print")]
    #[schemars(length(min = 64, max = 64), regex(pattern = "^[0-9a-f]{64}$"))]
    pub rules_print: String,
    /// One outcome per in-scope visual, including visuals that were not produced.
    pub visuals: Vec<ReportVisual>,
}

fn read_report_rules_print<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let print = String::deserialize(deserializer)?;
    if print.len() == 64
        && print
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(print)
    } else {
        Err(serde::de::Error::custom(
            "`rulesPrint` must be 64 lowercase hexadecimal digits",
        ))
    }
}

/// The status of a report's reference evidence, not the result of its app query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportEvidenceStatus {
    /// The comparison had a usable capture record.
    Available,
    /// No record was given.
    Missing,
    /// The given record could not be used.
    Invalid,
}

/// A comparison result for one in-scope visual.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportVisual {
    /// The source comparator's visual identifier, qualified within the report.
    pub id: String,
    /// The visual's value-comparison outcome.
    pub outcome: ReportVisualOutcome,
    /// Reason codes, never source values or query text. Always present, even when empty.
    /// Codes are unique and in [`ReportVisualReason`] declaration order, with every matcher
    /// class after the other reasons, in [`G1Class`] declaration order.
    #[serde(deserialize_with = "read_report_visual_reasons")]
    #[schemars(with = "std::collections::BTreeSet<ReportVisualReason>")]
    pub reasons: Vec<ReportVisualReason>,
}

fn read_report_visual_reasons<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ReportVisualReason>, D::Error> {
    let reasons = Vec::deserialize(deserializer)?;
    if reasons.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(serde::de::Error::custom(
            "visual reasons must be unique and in declaration order",
        ));
    }
    Ok(reasons)
}

/// Why a report visual was not produced, not compared or failed its value comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportVisualReason {
    /// Conversion refused the visual and emitted a placeholder.
    Refused,
    /// The model refused the app's query.
    AppQueryRefused,
    /// The app's query exceeded its time limit.
    QueryTimedOut,
    /// The app's query exceeded its memory limit.
    QueryMemoryLimit,
    /// Sign-in, throttling or network conditions prevented running the query.
    QueryNotRun,
    /// No capture record was supplied for the visual.
    NoRecord,
    /// The visual's reference capture failed.
    CaptureFailed,
    /// The reference table was malformed or contained invalid native cells.
    InvalidReference,
    /// The visual lacks a binding to the reference.
    Unbound,
    /// The reference result cannot be identified uniquely.
    AmbiguousResult,
    /// The result shape cannot be established.
    UnknownShape,
    /// The visual's state cannot be compared.
    UnsupportedState,
    /// The comparison does not support a required native type.
    UnsupportedType,
    /// The visual depends on the clock.
    ClockDependent,
    /// The result and the app do not refer to the same model revision.
    RevisionMismatch,
    /// The expected model revision has not been published.
    UnpublishedRevision,
    /// The result is a window of the rows, not a complete result.
    Windowed,
    /// Reduction may have removed rows.
    ReductionPossible,
    /// The results differ under reduction, without a proof of a genuine mismatch.
    DiffersUnderReduction,
    /// The completeness of the result cannot be established.
    CompletenessUndecided,
    /// Neither the reference table nor the candidate table had any rows.
    BothTablesEmpty,
    /// No measure cell was compared.
    NoCellCompared,
    /// The shared runner withheld a reported match because capture evidence was unusable.
    NoUsableEvidence,
    /// The matching budget was spent without a decisive mismatch.
    MatchingUndecided,
    /// The shared table matcher classified a mismatch.
    #[serde(untagged)]
    Mismatch(G1Class),
}

impl<'de> Deserialize<'de> for ReportVisualReason {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(&String::deserialize(deserializer)?)
    }
}

macro_rules! report_reason_codes {
    ($($variant:ident => $code:literal),+ $(,)?) => {
        impl ReportVisualReason {
            /// The reason's wire code, without any native values or query text.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $code,)+
                    Self::Mismatch(class) => class.as_str(),
                }
            }

            fn from_code<E: serde::de::Error>(code: &str) -> Result<Self, E> {
                match code {
                    $($code => Ok(Self::$variant),)+
                    _ => G1Class::deserialize(serde::de::value::StrDeserializer::<E>::new(code))
                        .map(Self::Mismatch)
                        .map_err(|_| E::custom(format_args!("unknown visual reason code {code:?}"))),
                }
            }
        }
    };
}

report_reason_codes! {
    Refused => "refused",
    AppQueryRefused => "appQueryRefused",
    QueryTimedOut => "queryTimedOut",
    QueryMemoryLimit => "queryMemoryLimit",
    QueryNotRun => "queryNotRun",
    NoRecord => "noRecord",
    CaptureFailed => "captureFailed",
    InvalidReference => "invalidReference",
    Unbound => "unbound",
    AmbiguousResult => "ambiguousResult",
    UnknownShape => "unknownShape",
    UnsupportedState => "unsupportedState",
    UnsupportedType => "unsupportedType",
    ClockDependent => "clockDependent",
    RevisionMismatch => "revisionMismatch",
    UnpublishedRevision => "unpublishedRevision",
    Windowed => "windowed",
    ReductionPossible => "reductionPossible",
    DiffersUnderReduction => "differsUnderReduction",
    CompletenessUndecided => "completenessUndecided",
    BothTablesEmpty => "bothTablesEmpty",
    NoCellCompared => "noCellCompared",
    NoUsableEvidence => "noUsableEvidence",
    MatchingUndecided => "matchingUndecided",
}

impl std::fmt::Display for ReportVisualReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The value-comparison outcome of one visual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportVisualOutcome {
    /// The visual was not produced.
    NotProduced,
    /// The produced visual's values were not compared.
    ProducedNotCompared,
    /// The produced visual's values were matched.
    ProducedValuesMatched,
    /// The produced visual's values differed, or its app query failed.
    ProducedValuesFailed,
}

/// The run's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RunResult {
    /// Everything passed: no check failed and no step failed.
    Passed,
    /// Every failure is a check a named person accepted as a deviation, with a reason; nothing
    /// else failed. Not a pass.
    PassedWithAcceptedDeviations,
    /// Nothing failed (or every failure was accepted), but a gate on how the app looks or
    /// behaves was not evaluated for want of an input the user can give
    /// ([`RunScorecard::unevaluated`] names each and what to supply). Not a pass.
    PassedNotFullyEvaluated,
    /// A report had no failure, but had no in-scope visuals or did not match all of them.
    NotFullyCompared,
    /// Something failed that nobody accepted, or a step failed.
    Failed,
}

impl RunResult {
    /// The result as the scorecard writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::PassedWithAcceptedDeviations => "passed with accepted deviations",
            Self::PassedNotFullyEvaluated => "passed, not fully evaluated",
            Self::NotFullyCompared => "not fully compared",
            Self::Failed => "failed",
        }
    }
}

/// A gate a run could not evaluate for want of an input the user can give.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Unevaluated {
    /// The gate.
    pub gate: GateId,
    /// The data mode, for the gates that have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DataMode>,
    /// Why it was not evaluated: `noEvidence` (no rendered view of Tableau was given),
    /// `evidenceUnreadable` (the one given could not be read, or its scenario failed) or
    /// `noScenario` (the app reads an input and the capture records no scenario that changes
    /// one).
    pub cause: String,
    /// What to supply for the next run to evaluate it, for people.
    pub supply: String,
}

/// One check that failed at a gate. `gate`, `mode`, `subject` and `check` are its identifier: an
/// accepted deviation names a check by exactly these four.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FailedCheck {
    /// The gate.
    pub gate: GateId,
    /// The data mode, for G4a, G4b and G3 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DataMode>,
    /// What was checked: a worksheet (G1, G4a, a partial module), `dashboard/zone` (G4b), a
    /// dashboard (G4b's console, G5), a query (the live-data check, the connector, a module's
    /// conformance), `scenario/worksheet` or `scenario/dashboard` (G3), `app` (G6) or `session`
    /// (the connector's session exchange).
    pub subject: String,
    /// Which check: G4a's disagreement kind or `data`; G4b's issue kind or `console`; G1's
    /// `values`; the live-data check's field, `rows` or `error`; G5's check (`coldMedian`,
    /// `warmMedian`, `warmCeiling`, `idleLoad`); G6's step; the connector's `rows` or `exchange`;
    /// G3's check (`text`, `drawn`, `refused`, `values`, `silent`, `unserved`, `scenario`); the
    /// modules gate's `module:<case>` for each unserved case of a partial module, or
    /// `conformance`.
    pub check: String,
    /// What failed, for humans.
    pub message: String,
    /// The accepted deviation that covers it, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<Acceptance>,
}

/// Who accepted a failed check as a deviation, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Acceptance {
    /// Why the failure is accepted.
    pub reason: String,
    /// The person who accepted it.
    pub accepted_by: String,
}

/// The accepted deviations of the app, as read from the fleet: the file people write and the
/// tool only reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedDeviations {
    /// The file, relative to the fleet's root.
    pub file: String,
    /// The branch it was read from: `<remote>/main` as the remote reported it when the fleet has
    /// a remote, else the local `main`; never the working tree.
    pub source: String,
    /// The commit of that branch, when the branch exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Entries in the file (none when it is absent).
    pub entries: usize,
    /// Failed checks the file accepted.
    pub matched: usize,
    /// Entries whose check this run made and passed: no longer needed. They accept nothing, and
    /// the run fails until a person removes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale: Vec<DeviationEntry>,
    /// Entries that match no failed check of this run, whose check this run did not make or
    /// cannot tell passed (not run, not evaluable, or the subject failed other checks). They
    /// accept nothing; the run does not fail on them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unused: Vec<DeviationEntry>,
    /// Entries that are not valid (a gate that cannot be accepted, no reason, no name). They
    /// accept nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invalid: Vec<InvalidDeviation>,
    /// Why the file could not be read; the run fails then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// An entry of the accepted-deviations file, as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviationEntry {
    /// The gate, as written.
    pub gate: String,
    /// The data mode, as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The subject.
    pub subject: String,
    /// The check.
    pub check: String,
    /// The cause, for an entry that accepts a worksheet's unserved states by the construct
    /// serving them needs (then `check` is empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// The reason.
    pub reason: String,
    /// Who accepted it.
    pub accepted_by: String,
}

/// An entry that is not valid, by its position in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InvalidDeviation {
    /// The entry's position, from 1.
    pub entry: usize,
    /// What is wrong with it.
    pub message: String,
}

/// The generated app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppSummary {
    /// The app's title.
    pub title: String,
    /// The npm package and directory name of the app.
    pub package: String,
    /// The semantic model the app queries, by name.
    pub model: String,
    /// The lakehouse the model reads, by name.
    pub lakehouse: String,
    /// Sheets per library layer (`grammar`, `composite`, `placeholder`).
    pub layers: BTreeMap<String, usize>,
}

/// A gate.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum GateId {
    /// G0: the staged data equal the extract.
    G0,
    /// G1: each worksheet query returns Tableau's rows.
    G1,
    /// G2: the app's formats write Tableau's summary data as Tableau did.
    G2,
    /// G6: the app's code health.
    G6,
    /// G4b: render and layout.
    G4b,
    /// G4a: chart bindings and the data bound to marks.
    G4a,
    /// G4c: rendered fidelity, what each zone shows against Tableau's rendered view.
    G4c,
    /// The live-data check: each query module's fields read Tableau's values from the live
    /// result.
    LiveData,
    /// G5: speed.
    G5,
    /// The deployed connector path returns the validation endpoint's rows for each query.
    Connector,
    /// G3: after a captured interaction, the app sends the planner's query for the new state and
    /// draws Tableau's rows.
    G3,
    /// The app's query modules: each complete (a partial module fails one check per unserved
    /// case), and each answering as the plan's module in every conformance state.
    Modules,
    /// The domain gate: each filter control lists the values Tableau's control shows. It judges
    /// the values the control's domain query returns, counted in filter controls; what the app's
    /// control draws is G4c's (`controlMembers`, `controlValue`).
    Domains,
}

impl GateId {
    /// The gate's display name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::G0 => "G0",
            Self::G1 => "G1",
            Self::G2 => "G2",
            Self::G6 => "G6",
            Self::G4b => "G4b",
            Self::G4a => "G4a",
            Self::G4c => "G4c",
            Self::LiveData => "Live data",
            Self::G5 => "G5",
            Self::Connector => "Deployed connector",
            Self::G3 => "G3",
            Self::Modules => "Modules",
            Self::Domains => "Domains",
        }
    }
}

/// One gate in one data mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateCard {
    /// The gate.
    pub gate: GateId,
    /// The data mode, for the gates on a rendered app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DataMode>,
    /// The outcome; absent when the gate did not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<GateOutcome>,
    /// Why the gate did not run or could not be evaluated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Items passed over items checked (worksheets, dashboards, queries or steps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passing: Option<Tally>,
    /// Failed checks of this gate that an accepted deviation covers, over its failed checks;
    /// absent when none failed. They are failures, never counted as passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<Tally>,
    /// The report, relative to the output directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// For the gates on a rendered app: how much of a pass was actually checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
}

/// What a gate on a rendered app checked and what it could not, counted by kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// G4b: zones with no issue but a check that could not be made; they do not pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked_zones: Option<usize>,
    /// G3: scenarios that pass over scenarios driven on a dashboard (each scenario once per
    /// dashboard it is on); the scenarios left at the saved state are in `not_evaluable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenarios: Option<Tally>,
    /// The modules gate: states in which the app's module answers as the plan's over states
    /// checked, every filter and parameter state the planner checks included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub states: Option<Tally>,
    /// Checks not made, by reason (`dataNotCaptured`, `notAChart`, …): G4a's worksheets and
    /// layers' data, G4b's dashboards and zone checks, the live-data check's queries and fields.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub not_evaluable: BTreeMap<String, usize>,
    /// Issues found, by kind: G4b's zone issues (`rectangle`, `headers`, …) and G4a's
    /// disagreements (`channelField`, …).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub issues: BTreeMap<String, usize>,
}

/// Items that pass over items checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    /// Items that pass.
    pub pass: usize,
    /// Items checked.
    pub of: usize,
}

/// One dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardScore {
    /// The dashboard name.
    pub dashboard: String,
    /// The zones the app draws.
    pub zones: usize,
    /// Labels of zones drawn as placeholders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placeholders: Vec<String>,
    /// G4b in fixture mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4b_fixture: Option<GateOutcome>,
    /// G4b in live mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4b_live: Option<GateOutcome>,
    /// G4c (rendered fidelity against Tableau's rendered view) in fixture mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4c_fixture: Option<GateOutcome>,
    /// G4c in live mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4c_live: Option<GateOutcome>,
    /// G4b's zones with a check that could not be made, by data mode; absent when none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unchecked_zones: BTreeMap<String, u32>,
    /// G4b's header issues (fields, order, visibility, bands or spans of a chart's headers), by
    /// data mode; absent when none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub header_issues: BTreeMap<String, usize>,
}

/// One visible worksheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetScore {
    /// The worksheet name.
    pub worksheet: String,
    /// Whether the data path planned a query for it.
    pub planned: bool,
    /// What keeps it from being planned; when it is planned, what its run found in the result
    /// that holds it back (`geocode:unplacedMembers`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<String>,
    /// For a blocked worksheet whose plan keeps its hand-off: whether the model holds every
    /// column of data it reads, so that its query can be written against the model (its
    /// remainder document, `queries/<query>.remainder.md`, names them). Absent when it is
    /// planned or the plan keeps no hand-off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_complete: Option<bool>,
    /// What its planned query answers over the capacity's budget (`groupingMembers`), one line
    /// each: the worksheet is migrated, slower than measured within budget.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// The component that draws it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// The library layer it is drawn with (`grammar`, `composite`, `placeholder`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// The app's query module for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// The print of its query and of the fused queries it is a member of, in the plan a census
    /// of this tool would make of the workbook (16 hex digits; `none` when nothing was planned;
    /// `rfm_run::judged`). Absent when that plan could not be made or read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_print: Option<String>,
    /// Whether the query module carries generated DAX (false: the placeholder that fails).
    pub dax: bool,
    /// The result's row count, from the data path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// The data path's median warm query time, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_ms: Option<u64>,
    /// G1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g1: Option<GateOutcome>,
    /// Why G1 did not pass, in one word, as its check names it: `queryError` (Fabric answered
    /// the query with an error), the failure's class (`queryTimedOut`, `refused`), the reason G1
    /// could not judge (`worksheetNotFound`, …) or the failure classes joined with `+`. Absent
    /// when it passed or no query was planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g1_cause: Option<String>,
    /// What G1 or the query said beside [`Self::g1_cause`], in one line: G1's message when it
    /// could not judge, the row counts (and the first issue) when it failed, Fabric's error when
    /// the query was refused, the guard's message or the time limit when the query did not
    /// answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g1_detail: Option<String>,
    /// How the fused query that serves this worksheet in the app failed, when it did, as its
    /// own query's would be named (`queryMemoryLimit`, `queryTimedOut`, `queryError`). The
    /// worksheet's own G1 is unchanged; its verdict takes this class when its own G1 passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fused_failure: Option<String>,
    /// The fused query's name and message: `` `fused-1`: … ``.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fused_detail: Option<String>,
    /// The strength of G1's pass ([`super::G1Report::evidence`]): the strongest of the saved
    /// state's and of each live filter scenario whose rows G3 judged with G1 and found right.
    /// Absent when G1 did not pass, and on a scorecard that predates it (not recorded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g1_evidence: Option<Evidence>,
    /// Whether the worksheet reads Tableau's clock (`TODAY()` or `NOW()`, a relative-date filter):
    /// its plan reads the capture's instant, or a use of the clock blocks it. Its rows depend on
    /// when the capture was taken ([`RunScorecard::captured_at`]) and in what zone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_clock: bool,
    /// G4a in fixture mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4a_fixture: Option<GateOutcome>,
    /// G4a in live mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4a_live: Option<GateOutcome>,
    /// Fixture G4a's painted-outline checks, for filled layers only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub painted_outlines_fixture: Vec<super::G4aOutline>,
    /// Live G4a's painted-outline checks, for filled layers only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub painted_outlines_live: Vec<super::G4aOutline>,
    /// The live-data check of its query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_data: Option<GateOutcome>,
    /// Fields whose live column does not carry Tableau's values, with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_mismatches: Vec<String>,
    /// Whether its query module serves every state of its inputs; absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<crate::plan::ModuleStatus>,
    /// The checks a partial module leaves unserved (`module:<case>`), each a failed check of the
    /// modules gate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unserved: Vec<String>,
    /// The unserved checks by the construct serving them needs (`actionFilter`,
    /// `parameter:variants`, a planner blocker): the cause by which a person may accept them. A
    /// check that needs two constructs is under each.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unserved_causes: BTreeMap<String, Vec<String>>,
    /// What the drawn sheet leaves out, by construct (`totals`): the app is not complete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omissions: Vec<String>,
    /// Whether the app's module answers as the plan's in every conformance state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conformance: Option<GateOutcome>,
    /// The module was changed by hand: it differs from what the assembler writes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed_by_hand: bool,
    /// G3 in fixture mode, over every scenario that sets an input of the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g3_fixture: Option<GateOutcome>,
    /// G3 in live mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g3_live: Option<GateOutcome>,
    /// Its tooltips, against what Tableau showed on hover; absent when the app has no module for
    /// it (or the scorecard predates the line, version 3 and earlier). Not evaluated
    /// (`notOnDashboard`) when no zone of the app's dashboards draws it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltips: Option<SheetTooltips>,
    /// Its filter controls, by the domain gate: what each lists against what Tableau shows;
    /// absent when it has no control the data path ran (or the scorecard predates the line,
    /// version 5 and earlier). A workbook with a failing control fails; G1 is not changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domains: Option<SheetDomains>,
}

/// A worksheet's filter controls by the domain gate (`rfm_pipeline::domains`): each control's
/// listed values compared with Tableau's, counted by the rule that decided the comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetDomains {
    /// Fail when a control fails; pass when one passes and none fails; not evaluable otherwise.
    pub outcome: GateOutcome,
    /// The controls compared, by the rule that decided: `a`, what the control shows on its
    /// worksheet's page in Tableau's rendered view; `b`, a slider over relevant values the view
    /// does not show (not evaluable); `c`, the domain Tableau's API returns.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, DomainCounts>,
    /// The controls not compared, by cause, one of a closed set of camelCase words:
    /// `controlPairingAmbiguous` (the page does not name one control for it),
    /// `filtersNotCaptured` (the capture holds no filters of its worksheet: Tableau's API reads
    /// those of the sheet a scenario shows), `domainsNotCaptured` (the capture was taken
    /// with `--no-domains`, or before domains were read by default), `blocked` (no domain
    /// query is planned), `error` (its query or comparison failed), `notEvaluable` (the gate
    /// named no reason). A relevant slider the view does not show (`relevantSliderUnmeasured`)
    /// is counted under rule `b` instead.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub not_judged: BTreeMap<String, usize>,
    /// Each failing control, one line: its field and what it lists against what Tableau shows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
    /// The fields of the controls that passed, so that a deviation accepted for one control is
    /// known stale by that control alone, not by its worksheet's other controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passed: Vec<String>,
}

impl SheetDomains {
    /// The compared controls' outcomes over every rule.
    #[must_use]
    pub fn counts(&self) -> DomainCounts {
        self.rules
            .values()
            .fold(DomainCounts::default(), |sum, c| sum.plus(*c))
    }

    /// Every control: compared or not.
    #[must_use]
    pub fn controls(&self) -> usize {
        self.counts().total() + self.not_judged.values().sum::<usize>()
    }
}

/// Filter controls by the domain gate's outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DomainCounts {
    /// Controls whose values are Tableau's.
    pub pass: usize,
    /// Controls whose values differ from Tableau's.
    pub fail: usize,
    /// Controls compared but not evaluable.
    pub not_evaluable: usize,
}

impl DomainCounts {
    /// The sum of the two.
    #[must_use]
    pub const fn plus(self, other: Self) -> Self {
        Self {
            pass: self.pass + other.pass,
            fail: self.fail + other.fail,
            not_evaluable: self.not_evaluable + other.not_evaluable,
        }
    }

    /// The controls counted.
    #[must_use]
    pub const fn total(self) -> usize {
        self.pass + self.fail + self.not_evaluable
    }
}

/// A worksheet's tooltips as a whole, by G4c's tooltip comparison in every data mode and every
/// zone that draws it: the worst of them, with each mode's own line.
///
/// A worksheet whose tooltips were never compared is never counted as agreeing: it is
/// [`TooltipsStatus::NotEvaluated`], with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetTooltips {
    /// The worst mode's line (live on a tie).
    #[serde(flatten)]
    pub line: TooltipsLine,
    /// G4c's subjects (`dashboard/zone`) of the zones that draw the worksheet: what an accepted
    /// tooltip deviation names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<String>,
    /// In fixture mode, when G4c ran in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixture: Option<TooltipsLine>,
    /// In live mode, when G4c ran in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<TooltipsLine>,
}

/// A worksheet's tooltips in one data mode, over the zones that draw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooltipsLine {
    /// The worst zone's status.
    pub status: TooltipsStatus,
    /// Distinct tooltips Tableau showed on the marks its capture hovered, compared with the
    /// app's, excluding unpaired samples.
    pub compared: u32,
    /// Of those, the tooltips the app shows.
    pub agreeing: u32,
    /// Of those, the tooltips that differ.
    pub differing: u32,
    /// Shown samples with no tie to an app mark or tooltip.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub unpaired: u32,
    /// Of the unpaired samples, marks in the app's rows but outside its visible window.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub outside_window: u32,
    /// Marks Tableau's capture hovered.
    pub hovered: u32,
    /// Why nothing was compared, when the status is not evaluated: `noEvidence`, `hoverMissed`,
    /// `notDrawn` (no chart of the grammar), `noRender`, `throttled`, `unanswered`,
    /// `dataNotCaptured`, `notRun`, `notOnDashboard`, `unpaired`, `queryNotRun`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The first difference, or why nothing was compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

const fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// A worksheet's tooltips, as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TooltipsStatus {
    /// At least one tooltip compared, and every one agrees.
    Agreeing,
    /// The workbook shows no tooltip, and the app shows none on the marks hovered: a pass.
    SwitchedOff,
    /// Nothing compared: never counted as agreeing.
    NotEvaluated,
    /// A compared tooltip differs, or the app shows tooltips the workbook hides.
    Differing,
    /// Tableau showed a tooltip on a mark it hovered and the app shows none for the worksheet:
    /// a failure of its own, never passed.
    AppShowsNone,
}

impl TooltipsStatus {
    /// As the scorecard names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agreeing => "agreeing",
            Self::SwitchedOff => "switchedOff",
            Self::NotEvaluated => "notEvaluated",
            Self::Differing => "differing",
            Self::AppShowsNone => "appShowsNone",
        }
    }

    /// Whether the tooltips pass: agreeing, or switched off on both sides.
    #[must_use]
    pub const fn passes(self) -> bool {
        matches!(self, Self::Agreeing | Self::SwitchedOff)
    }

    /// Whether the tooltips fail: compared and differing, or shown by Tableau and none by the
    /// app.
    #[must_use]
    pub const fn fails(self) -> bool {
        matches!(self, Self::Differing | Self::AppShowsNone)
    }

    /// How bad: the app showing none, then differing, then not evaluated, then the two that
    /// pass.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Agreeing | Self::SwitchedOff => 0,
            Self::NotEvaluated => 1,
            Self::Differing => 2,
            Self::AppShowsNone => 3,
        }
    }
}

impl SheetTooltips {
    /// The worksheet's tooltip outcome in one word, the chart-fidelity gate's: `agreeing`,
    /// `switchedOff`, `differing`, `appShowsNone`, or, when nothing was compared, why
    /// (`noEvidence`, `hoverMissed`, `notDrawn`, `noRender`, …).
    #[must_use]
    pub fn outcome(&self) -> String {
        match self.line.status {
            TooltipsStatus::NotEvaluated => self
                .line
                .reason
                .clone()
                .unwrap_or_else(|| "notEvaluated".to_owned()),
            status => status.as_str().to_owned(),
        }
    }

    /// The cause by which a worksheet's tooltips keep it from passing: its
    /// [outcome](Self::outcome) unless the tooltips pass, then `None`.
    #[must_use]
    pub fn cause(&self) -> Option<String> {
        (!self.line.status.passes()).then(|| self.outcome())
    }
}

/// G5 in short; the full report is an artifact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeedSummary {
    /// Which request path the app's queries took.
    pub path: String,
    /// What the numbers do and do not show.
    pub limits: Vec<String>,
    /// The rule applied to the numbers as if they were final.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indicative: Option<GateOutcome>,
    /// Per dashboard.
    pub dashboards: Vec<SpeedDashboard>,
    /// The median of the request floor, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_ms: Option<f64>,
    /// Per query: median time and time above the floor, in milliseconds.
    pub queries: Vec<SpeedQuery>,
    /// Costs the measured load leaves out, each timed on its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub separate: Vec<SpeedSeparate>,
    /// The first load after the deployed connector was idle, on this path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<G5IdleLoad>,
    /// What throttling left out of the series, one line per query or dashboard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub throttled: Vec<String>,
    /// Every request path measured in this run, nearest to the deployed app last; the summary
    /// above is the last one's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<SpeedPath>,
}

/// A cost a G5 measurement leaves out of the load, in short.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeedSeparate {
    /// What was timed.
    pub what: String,
    /// Its median, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_ms: Option<f64>,
    /// When a load would pay it.
    pub note: String,
}

/// One request path G5 measured, in short.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeedPath {
    /// The request path.
    pub path: String,
    /// The full report, relative to the output directory.
    pub report: String,
    /// The gate's outcome on this path.
    pub outcome: GateOutcome,
    /// The rule applied to this path's numbers as if they were final.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indicative: Option<GateOutcome>,
    /// The median of the request floor on this path, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_ms: Option<f64>,
    /// Per dashboard.
    pub dashboards: Vec<SpeedDashboard>,
    /// The first load after the deployed connector was idle, on this path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<G5IdleLoad>,
}

/// A series' spread, in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeedTail {
    /// The fastest sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_ms: Option<f64>,
    /// The median.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_ms: Option<f64>,
    /// The 90th percentile, by nearest rank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p90_ms: Option<f64>,
    /// The slowest sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<f64>,
}

impl From<&G5Series> for SpeedTail {
    fn from(series: &G5Series) -> Self {
        Self {
            min_ms: series.min_ms,
            median_ms: series.median_ms,
            p90_ms: series.p90_ms,
            max_ms: series.max_ms,
        }
    }
}

/// G5 for one dashboard, in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeedDashboard {
    /// The dashboard.
    pub dashboard: String,
    /// Runs per series.
    pub runs: usize,
    /// Median of the cold loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold_median_ms: Option<f64>,
    /// Median of the warm loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_median_ms: Option<f64>,
    /// Slowest warm load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_max_ms: Option<f64>,
    /// Tableau's time for the same view, and how it was measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_ms: Option<f64>,
    /// Tableau's warm median, when Tableau was timed as a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_warm_ms: Option<f64>,
    /// The app's cold loads: fastest, median, 90th percentile and slowest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold: Option<SpeedTail>,
    /// The app's warm loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm: Option<SpeedTail>,
    /// Tableau's cold loads, when Tableau was timed as a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_cold: Option<SpeedTail>,
    /// Tableau's warm loads, when Tableau was timed as a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_warm: Option<SpeedTail>,
}

/// G5 for one query, in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeedQuery {
    /// The query module.
    pub query: String,
    /// The median time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_ms: Option<f64>,
    /// The median above the request floor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above_floor_ms: Option<f64>,
}

/// The deploy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeploySummary {
    /// Whether the app is deployed.
    pub outcome: GateOutcome,
    /// Why not, when it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The item name of the app.
    pub item: String,
    /// The items the deploy creates or updates, as `<type> <name>`.
    pub items: Vec<String>,
    /// Seconds the deploy took.
    pub seconds: f64,
    /// The app's files the deploy added or changed, all restored afterwards.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restored: Vec<String>,
    /// Whether the deployed connector path returns the validation endpoint's rows for each
    /// query; not evaluable without a token for that path.
    pub connector: GateCard,
    /// The first connector call after the deploy, in milliseconds: what the first user after a
    /// deployment meets. Carried from the deploy that measured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_call_ms: Option<f64>,
}

/// The workspace items of one run, each as `<type> <name>`. A workspace holds at most 1,000
/// items, so what a migrated workbook leaves is what bounds a wave (`docs/architecture.md`,
/// "The workspace's 1,000 items").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceItems {
    /// The items this run created.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created: Vec<String>,
    /// The items this run created and deleted before it ended: the job notebooks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<String>,
    /// The workbook's own items in the workspace when the run ended, whether this run created
    /// them or an earlier one: its semantic model; its app's backend and function when
    /// deployed; a job notebook left behind. The lakehouse, which every workbook of a scope
    /// shares, is not counted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
    /// Why an item that is normally deleted was left, by item.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reasons: BTreeMap<String, String>,
}

impl WorkspaceItems {
    /// Records an item this run created.
    pub fn created(&mut self, item: String) {
        if !self.created.contains(&item) {
            self.created.push(item);
        }
    }

    /// Records an item of the workbook's that is in the workspace at the end.
    pub fn left(&mut self, item: String) {
        if !self.left.contains(&item) {
            self.left.push(item);
        }
    }

    /// Records a job notebook: created or reused, then deleted or left for `reason`.
    pub fn notebook(&mut self, name: &str, created: bool, left: Option<&str>) {
        let item = format!("Notebook {name}");
        if created {
            self.created(item.clone());
        }
        match left {
            None => {
                if !self.deleted.contains(&item) {
                    self.deleted.push(item);
                }
            }
            Some(reason) => {
                self.reasons.insert(item.clone(), reason.to_owned());
                self.left(item);
            }
        }
    }

    /// Adds another record's items.
    pub fn extend(&mut self, other: &Self) {
        for item in &other.created {
            self.created(item.clone());
        }
        for item in &other.deleted {
            if !self.deleted.contains(item) {
                self.deleted.push(item.clone());
            }
        }
        for item in &other.left {
            self.left(item.clone());
        }
        self.reasons.extend(other.reasons.clone());
    }
}

/// Landing in a fleet checkout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetSummary {
    /// The branch the app was committed on.
    pub branch: String,
    /// The commit, when one was made or found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The app's directory in the fleet.
    pub app_dir: String,
    /// The catalog entry in the fleet.
    pub catalog: String,
    /// The fleet's own checks in the checkout, by step (`install`, `typecheck`, `lint`, `test`,
    /// `build`, `conflicts`).
    pub checks: BTreeMap<String, GateOutcome>,
    /// Which apps the checks covered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<CheckScope>,
    /// How the generated output was combined with the app on `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regeneration: Option<Regeneration>,
    /// Whether the landing changed the fleet's copy of the component library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryChange>,
    /// The gates run again on the app as it lands, when hand edits kept by the merge make it differ
    /// from the tool's untouched output (on which the run's gates ran).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landed: Option<LandedGates>,
}

/// The gates on the app as it lands in the fleet, merged with hand edits: G6, and G4b and G4a on
/// fixtures, which need nothing but the app and the capture. Reported next to the gates on the
/// tool's untouched output, not in place of them: a person who changed a chart on purpose fails
/// G4a against Tableau, and that is a deviation to accept, not a defect of the tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LandedGates {
    /// The gates on the landed app; a gate not run says why.
    pub gates: Vec<GateCard>,
    /// The gates whose outcome on the landed app differs from that on the tool's output, by name
    /// (`G4a (fixture)`): changed by hand, through the files in
    /// [`Regeneration::changed_by_hand`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differ: Vec<String>,
    /// The checks that failed on the landed app, named as on the tool's output. A G4 check an
    /// accepted deviation covers is marked so, for display: a G4 failure here never fails the
    /// run. A G6 check is never marked: G6 on the landed app is the fleet's own check of what a
    /// person edited, and no deviation accepts it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_checks: Vec<FailedCheck>,
}

/// Which apps a landing's checks covered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", tag = "scope")]
pub enum CheckScope {
    /// The landed app only: nothing shared changed.
    App {
        /// The app's slug.
        app: String,
    },
    /// Every app in the fleet.
    All {
        /// Why: what shared changed.
        reason: String,
    },
}

/// How a landing combined the tool's new output with the app on `main`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Regeneration {
    /// The merge.
    pub method: crate::catalog::MergeMethod,
    /// The tree id of the new untouched output, recorded as the catalog entry's baseline.
    pub baseline: String,
    /// The baseline the merge started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_baseline: Option<String>,
    /// Whether the landed app differs from the untouched output: hand edits were kept.
    pub hand_edits: bool,
    /// The files of the landed app that differ from the tool's untouched output, relative to the
    /// app's directory: hand edits the merge kept and files in conflict. The tool's own
    /// `migration/` is not listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_by_hand: Vec<String>,
    /// The files where the hand edits and the tool's changes conflict, for a person or an agent
    /// to resolve on the branch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<MergeConflict>,
}

/// One file where a hand edit and the tool's change conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeConflict {
    /// The file, relative to the app's directory.
    pub path: String,
    /// The kind of conflict.
    pub kind: ConflictKind,
}

/// The kind of a merge conflict.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ConflictKind {
    /// Both changed the same lines; the file holds conflict markers.
    Content,
    /// Both changed a file that is not text; the file holds the version on `main`.
    Binary,
    /// A file the tool generates for the first time was also added by hand, differently; the file
    /// holds conflict markers.
    AddAdd,
    /// The tool no longer generates a file that was edited by hand; the file holds the hand-edited
    /// version between conflict markers.
    ModifyDelete,
    /// A file deleted by hand was changed by the tool; the file holds the tool's version between
    /// conflict markers.
    DeleteModify,
    /// Any other conflict git reports (renames, a file against a directory).
    Other,
}

impl ConflictKind {
    /// The kind as serialized.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::Binary => "binary",
            Self::AddAdd => "addAdd",
            Self::ModifyDelete => "modifyDelete",
            Self::DeleteModify => "deleteModify",
            Self::Other => "other",
        }
    }
}

/// The fleet's copy of the component library, before and after a landing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LibraryChange {
    /// Whether the landing changed it.
    pub changed: bool,
    /// The tool commit the copy on `main` was built from, when it records one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The tool commit of the copy the app was built and gated with.
    pub to: String,
    /// The other apps in the fleet that use the library: not re-gated by this landing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected: Vec<String>,
}

/// One step of the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StepScore {
    /// The step.
    pub step: String,
    /// What happened.
    pub status: StepStatus,
    /// Wall-clock seconds, including the check that decided to skip.
    pub seconds: f64,
    /// Why it was skipped, did not run or failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// For a step that renders the app, where its time went, page by page, in the order read.
    /// Empty for every other step, for a skipped one, and in a scorecard written before this
    /// was recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<PageTime>,
    /// For a step whose result this run took from an earlier run (`run --carry-from`) instead
    /// of running it: that run and the key both had. `None` for every other step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried: Option<CarriedStep>,
}

/// Where a step's result was carried from: an earlier run in which the step settled with the
/// same key, that is, on the same generated app, kit, packages, evaluator and inputs, and whose
/// installed dependencies were the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CarriedStep {
    /// The earlier run's output directory, with local paths scrubbed.
    pub from: String,
    /// The step's key in both runs (a SHA-256).
    pub key: String,
    /// The key of the installed dependencies in both runs (a SHA-256).
    pub deps: String,
}

/// The time one page of the app took to render and read, in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PageTime {
    /// The dashboard or worksheet tab.
    pub page: String,
    /// Everything, attempts discarded before the last one included.
    pub seconds: f64,
    /// Opening the page until its load event.
    pub load_seconds: f64,
    /// From the load until the page settled, or until the wait for it gave up.
    pub settle_seconds: f64,
    /// How many times the page was read while it was waited for.
    pub reads: u32,
    /// Reading the evidence and screenshots from the page once settled.
    pub read_seconds: f64,
    /// Whether it settled before the wait gave up.
    pub settled: bool,
    /// How many times it was opened (more than one when an attempt stalled and was discarded).
    pub attempts: u32,
    /// How busy the machine was while the page was waited for, when it could be measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuLoad>,
}

/// How busy the machine's processors were over a period, in percent of all of them, sampled
/// once a second.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CpuLoad {
    /// The mean of the samples.
    pub mean: f64,
    /// The highest sample.
    pub max: f64,
    /// How many samples were taken.
    pub samples: u32,
}

impl std::fmt::Display for CpuLoad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "machine CPU mean {:.0}%, max {:.0}% over {} s",
            self.mean, self.max, self.samples
        )
    }
}

/// What happened to a step.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    /// It ran and completed.
    Ran,
    /// Its inputs had not changed; its earlier result was used.
    Skipped,
    /// It was not requested, or a step it needs did not complete.
    NotRun,
    /// It ran and failed.
    Failed,
}
