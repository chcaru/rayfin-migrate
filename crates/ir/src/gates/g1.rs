//! Reports of gate G1: do the migrated app's values equal Tableau's?

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{BooleanEncoding, Cell, GateOutcome, Tolerance, ValueType};
use crate::oracle::FailureReason;

/// The result of gate G1 for one worksheet in one scenario.
///
/// Every list in the report has a deterministic order and every example list is capped (see
/// [`Diagnosis::example_cap`]), so two runs over the same inputs produce the same JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G1Report {
    /// Scenario id.
    pub scenario: String,
    /// Worksheet name.
    pub worksheet: String,
    /// Pass, fail, or not evaluable.
    pub outcome: GateOutcome,
    /// Why the worksheet could not be evaluated; present exactly when the outcome is
    /// [`GateOutcome::NotEvaluable`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<NotEvaluable>,
    /// The classes of the failure, sorted; empty unless the outcome is [`GateOutcome::Fail`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<G1Class>,
    /// Row counts.
    pub rows: RowCounts,
    /// The oracle's columns, in oracle order, and how each was compared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<ColumnReport>,
    /// Columns left out of the comparison, oracle side first, each in its table's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored_columns: Vec<IgnoredColumn>,
    /// Problems with the mapping or the candidate that prevented the row comparison.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
    /// Facts worth knowing that do not affect the outcome (for example an oracle visit skipped
    /// because another visit of the same worksheet was captured).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Columns the summary data leaves Null on one marks layer while Tableau shows a value
    /// there, and how their cells on that layer were judged (see [`LayerNullCells`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layer_null: Vec<LayerNullCells>,
    /// How the tables differ; present when rows were compared and the outcome is a fail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis: Option<Diagnosis>,
}

/// Why a worksheet could not be evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotEvaluable {
    /// Machine-readable reason.
    pub reason: NotEvaluableReason,
    /// Details, for humans.
    pub message: String,
}

/// Machine-readable reason of a [`NotEvaluable`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum NotEvaluableReason {
    /// The capture has no scenario with this id.
    ScenarioNotFound,
    /// The scenario itself failed, so none of its data describes the intended state.
    ScenarioFailed,
    /// A sheet of the scenario could not be visited, so the capture cannot say which worksheets
    /// it shows or what they showed there.
    SheetNotVisited,
    /// The scenario's effective state (the filters or selections of a worksheet) could not be
    /// read. Filters and selections can act on several worksheets, so no worksheet of the
    /// scenario is known to show the intended state.
    StateNotCaptured,
    /// No sheet of the scenario contains a worksheet with this name.
    WorksheetNotFound,
    /// The worksheet's summary data was not captured (oracle diagnostic `ORC0005`): no visit
    /// of it was captured, or a visit failed for a reason other than `storyContained`.
    DataNotCaptured,
    /// The summary data was read with a row cap or is incomplete, so it must not be used.
    RowLimited,
    /// The worksheet was captured more than once in the scenario with different data.
    InconsistentVisits,
    /// The oracle's data is malformed (for example a row without one value per column).
    InvalidOracleData,
    /// No candidate table was supplied for the worksheet.
    NoCandidate,
    /// The worksheet reads Tableau's clock (`TODAY()`, `NOW()`) and what it shows differs
    /// between the time zones Tableau may have read it in, which are not decided: no pass or
    /// fail may rest on one of them.
    ClockZoneUndecided,
    /// The worksheet reads Tableau's clock (`TODAY()`, `NOW()`), fails at the capture's time, and
    /// what it shows differs between the capture's time and a window before it: Tableau may serve
    /// a view computed that long before the capture (Tableau serves cached views), and its query
    /// planned at the start of that window could not be judged. A pass
    /// at the capture's time is a pass; so is a pass at the window's start, recorded as such; a
    /// fail at both is a fail; a worksheet whose plan is the same over the window is judged.
    ClockStale,
    /// Tableau's summary data for the worksheet has no rows (a button, an indicator, a view its
    /// saved state filters to nothing) and the candidate has none either: the rows agree on
    /// nothing, so no value was shown right. A candidate with rows there fails (`rowCount`).
    EmptyInTableau,
    /// The rows agree but no column was compared: every one of Tableau's columns is ignored by
    /// the mapping (a map's generated coordinates, judged apart), so no value was shown right.
    NoCellCompared,
    /// Every judged cell matches, but the candidate holds values in a column the summary data
    /// leaves Null on one marks layer, and no hover on that layer shows what Tableau draws there
    /// (see [`LayerNullVerdict::NotJudged`]).
    LayerNullUnconfirmed,
    /// A filter control's domain (the domain gate, not G1): a slider over members whose
    /// workbook names relevant values. Tableau's stops were seen listing every value of the data
    /// where the relevant domain the capture holds is smaller (one dashboard), so a comparison
    /// with that domain says nothing of what the slider shows.
    RelevantSliderUnmeasured,
    /// A filter control's domain (the domain gate, not G1): the control could not be paired
    /// with one control of its worksheet's page in the evidence (two cards over the same field,
    /// or the paired control is of another mode), so no shown values are attributed to it.
    ControlPairingAmbiguous,
    /// A filter control's domain (the domain gate, not G1): the capture holds no filters of the
    /// control's worksheet in the scenario. Tableau's API reads the filters of the worksheets on
    /// the sheet it shows, so a worksheet of another dashboard, or one published only as a page
    /// of its own, has none unless a scenario shows its sheet.
    FiltersNotCaptured,
}

impl NotEvaluableReason {
    /// The reason as serialized, for example `rowLimited`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ScenarioNotFound => "scenarioNotFound",
            Self::ScenarioFailed => "scenarioFailed",
            Self::SheetNotVisited => "sheetNotVisited",
            Self::StateNotCaptured => "stateNotCaptured",
            Self::WorksheetNotFound => "worksheetNotFound",
            Self::DataNotCaptured => "dataNotCaptured",
            Self::RowLimited => "rowLimited",
            Self::InconsistentVisits => "inconsistentVisits",
            Self::InvalidOracleData => "invalidOracleData",
            Self::NoCandidate => "noCandidate",
            Self::ClockZoneUndecided => "clockZoneUndecided",
            Self::ClockStale => "clockStale",
            Self::EmptyInTableau => "emptyInTableau",
            Self::NoCellCompared => "noCellCompared",
            Self::LayerNullUnconfirmed => "layerNullUnconfirmed",
            Self::RelevantSliderUnmeasured => "relevantSliderUnmeasured",
            Self::ControlPairingAmbiguous => "controlPairingAmbiguous",
            Self::FiltersNotCaptured => "filtersNotCaptured",
        }
    }
}

/// A column of the summary data that is Null on every row of one marks layer although its field
/// is on the marks card for all layers and filled on another layer's rows
/// (`rfm_ir::oracle::LayerNullField`), and how G1 judged the candidate's cells there.
///
/// Tableau's hover on a mark of that layer shows the field's value; on every case observed, the
/// value the other layer's row holds for the same mark. So an oracle Null there is matched by a
/// candidate value only when hovers on the layer confirm it: the candidate must then hold, on
/// every row of the layer, the listing layer's value for the same mark, and the cells are
/// counted as accepted on the hover's evidence. Without such a hover, a candidate value there is
/// not judged; a candidate Null equals the summary data's Null as always.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerNullCells {
    /// The oracle column, as in [`ColumnReport::oracle`].
    pub column: String,
    /// The marks layer whose rows hold Null, in the order of the measures on the shelf.
    pub layer: u32,
    /// The identifier of that layer's measure, as the `Measure Names` column names it.
    pub layer_measure: String,
    /// The layer's rows (all Null in this column).
    pub cells: u64,
    /// The layer's rows for which another layer's row of the same mark holds a value.
    pub listed: u64,
    /// Hovers on the layer whose mark shows the listing layer's value for the field.
    pub hovers_agreeing: u64,
    /// Hovers on the layer whose mark shows another value for the field, or a mark no row of
    /// the layer has.
    pub hovers_disagreeing: u64,
    /// Candidate cells on the layer that held a value.
    pub candidate_values: u64,
    /// How the cells were judged.
    pub verdict: LayerNullVerdict,
}

/// How G1 judged the cells of a [`LayerNullCells`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum LayerNullVerdict {
    /// The candidate holds Null on the layer, as the summary data does.
    CopiedNull,
    /// The candidate holds the listing layer's values on the layer, and hovers on the layer show
    /// those values: accepted on the hover's evidence.
    AcceptedOnHover,
    /// The candidate holds values on the layer and no hover on the layer shows the field: those
    /// cells are not judged.
    NotJudged,
    /// Hovers on the layer show values other than the listing layer's: the rule does not hold
    /// here, and the cells are compared as they are (Null equals only Null).
    Contradicted,
    /// The row comparison failed while the candidate holds values on the layer and hovers
    /// confirm the rule: the rows were compared with the summary data's Null and with the
    /// listing layer's values in these cells, and the report shows the comparison that matched
    /// more rows (its notes say when that is the listing layer's).
    Unmatched,
}

impl std::fmt::Display for NotEvaluableReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Row counts of a comparison. Counts that were not determined are absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowCounts {
    /// Rows in the oracle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle: Option<u64>,
    /// Rows in the candidate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<u64>,
    /// Rows paired one to one between the two sides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched: Option<u64>,
    /// Oracle rows without a partner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle_only: Option<u64>,
    /// Candidate rows without a partner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_only: Option<u64>,
}

/// How one oracle column was compared.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColumnReport {
    /// The oracle column's field identifier, or its field name when it has none.
    pub oracle: String,
    /// The oracle column's field name (caption).
    pub oracle_name: String,
    /// Tableau's data type, verbatim.
    pub oracle_type: String,
    /// The candidate column, when mapped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
    /// The candidate column's declared type, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_type: Option<ValueType>,
    /// The type the values were compared as; absent for ignored or unusable columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_as: Option<ValueType>,
    /// Whether `compareAs` was forced by the mapping rather than taken from the oracle.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forced: bool,
    /// Whether the column is compared exactly (key) or within a tolerance (measure).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<ColumnRole>,
    /// The tolerance, for real columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<Tolerance>,
    /// Whether missing values were read as zero.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blank_as_zero: bool,
    /// The boolean encoding the candidate was allowed to use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boolean_encoding: Option<BooleanEncoding>,
    /// Why the column was ignored, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored: Option<String>,
    /// Cells whose value does not fit `compareAs` (for example a real in an integer column);
    /// they are compared as they are, so they only match an identical cell.
    #[serde(default, skip_serializing_if = "SideCounts::is_zero")]
    pub nonconforming: SideCounts,
    /// Missing values read as zero because of `blankAsZero`.
    #[serde(default, skip_serializing_if = "SideCounts::is_zero")]
    pub blanks_as_zero: SideCounts,
    /// For a compared numeric measure, when rows were compared: how many values it takes on
    /// each side ([`G1Report::evidence`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread: Option<Spread>,
}

/// How many values a compared numeric measure column ([`ColumnReport::numeric_measure`]) takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Spread {
    /// Distinct values on each side, after normalization; reals within the column's tolerance of
    /// one another count as one, and a missing value counts as one.
    pub distinct: SideCounts,
    /// Whether Tableau's side holds one value and it is 0, 1, 100 or missing: the values a
    /// share, a percent of total or a count of one cell takes whether or not it is computed
    /// right.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trivial: bool,
}

/// How much a G1 pass shows, weakest first: a pass stays a pass whatever its strength.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Strength {
    /// No numeric measure was compared: the rows agree on their keys (and texts) only.
    KeysOnly,
    /// One row: every measure is one number, which a wrong calculation can still equal.
    Single,
    /// Two or more rows and every numeric measure takes one value on Tableau's side: the
    /// grouping is shown right, a measure that would vary under another calculation is not.
    Constant,
    /// Two or more rows and at least one numeric measure takes more than one value.
    Varying,
}

impl Strength {
    /// The strength as serialized, for example `keysOnly`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeysOnly => "keysOnly",
            Self::Single => "single",
            Self::Constant => "constant",
            Self::Varying => "varying",
        }
    }
}

impl std::fmt::Display for Strength {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The strength of a G1 pass ([`G1Report::evidence`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    /// The strength.
    pub strength: Strength,
    /// On [`Strength::Constant`] only: every constant is 0, 1, 100 or missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trivial: bool,
}

impl Evidence {
    /// The stronger of two pieces of evidence (a constant other than 0, 1, 100 or missing is
    /// stronger than one of them); the first when they are equal.
    #[must_use]
    pub fn strongest(self, other: Self) -> Self {
        let rank = |e: Self| (e.strength, !e.trivial);
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// The derivations of a field identifier that do not aggregate: the column is a dimension.
const DIMENSION_DERIVATIONS: [&str; 26] = [
    "none", "io", "yr", "qr", "mn", "wk", "wd", "dy", "hr", "mi", "sc", "md", "my", "mdy", "tyr",
    "tqr", "tmn", "twk", "tdy", "thr", "tmi", "tsc", "iyr", "iqr", "iwk", "iwd",
];

impl ColumnReport {
    /// Whether the column is a compared numeric measure ([`Spread`]): compared as a real, or as
    /// an integer when its field identifier's derivation (`sum` in `[ds].[sum:Sales:qk]`) is
    /// neither absent nor one of a dimension.
    #[must_use]
    pub fn numeric_measure(&self) -> bool {
        if self.ignored.is_some() {
            return false;
        }
        match self.compare_as {
            Some(ValueType::Real) => true,
            Some(ValueType::Integer) => {
                let field = self.oracle.rsplit("].[").next().unwrap_or_default();
                let field = field.strip_prefix('[').unwrap_or(field);
                field.split_once(':').is_some_and(|(derivation, _)| {
                    !derivation.is_empty() && !DIMENSION_DERIVATIONS.contains(&derivation)
                })
            }
            _ => false,
        }
    }
}

impl G1Report {
    /// The strength of a pass, from its row count and the spread of its numeric measures; none
    /// when the worksheet did not pass, or when the report predates the spread (a numeric
    /// measure was compared and records none).
    #[must_use]
    pub fn evidence(&self) -> Option<Evidence> {
        if self.outcome != GateOutcome::Pass {
            return None;
        }
        let mut spreads = Vec::new();
        for column in self.columns.iter().filter(|c| c.numeric_measure()) {
            spreads.push(column.spread?);
        }
        let (strength, trivial) = if spreads.is_empty() {
            (Strength::KeysOnly, false)
        } else if self.rows.oracle.unwrap_or(0) <= 1 {
            (Strength::Single, false)
        } else if spreads.iter().any(|s| s.distinct.oracle > 1) {
            (Strength::Varying, false)
        } else {
            (Strength::Constant, spreads.iter().all(|s| s.trivial))
        };
        Some(Evidence { strength, trivial })
    }
}

/// Whether a column is compared exactly or within a tolerance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ColumnRole {
    /// Compared exactly; rows are grouped by these columns.
    Key,
    /// A real column compared within a tolerance.
    Measure,
}

/// A count per side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SideCounts {
    /// On the oracle side.
    pub oracle: u64,
    /// On the candidate side.
    pub candidate: u64,
}

impl SideCounts {
    /// Whether both counts are zero.
    #[must_use]
    pub const fn is_zero(&self) -> bool {
        self.oracle == 0 && self.candidate == 0
    }
}

/// A side of the comparison.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    /// Tableau's data.
    Oracle,
    /// The migrated app's data.
    Candidate,
}

/// A column left out of the comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredColumn {
    /// Which table the column belongs to.
    pub side: Side,
    /// The column: the oracle's field identifier (or name) or the candidate's column name.
    pub column: String,
    /// Why it is left out, as the mapping states.
    pub reason: String,
}

/// A problem with the mapping or the candidate. Any issue fails the gate before rows are
/// compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// Machine-readable kind.
    pub kind: IssueKind,
    /// The column concerned, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// Details, for humans.
    pub message: String,
}

/// Machine-readable kind of an [`Issue`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum IssueKind {
    /// A rule names an oracle column that does not exist.
    UnknownOracleColumn,
    /// A rule names an oracle column that more than one column matches.
    AmbiguousOracleColumn,
    /// An oracle column has no rule.
    UnmappedOracleColumn,
    /// Two rules name the same oracle column, or two oracle columns map to the same candidate
    /// column.
    DuplicateRule,
    /// A rule sets both or neither of `candidate` and `ignore`.
    InvalidRule,
    /// A rule names a candidate column that does not exist.
    UnknownCandidateColumn,
    /// A candidate column is neither mapped nor ignored.
    UnmappedCandidateColumn,
    /// A tolerance is negative, not finite, or (relative) not below 1.
    InvalidTolerance,
    /// The oracle column's type cannot be compared (for example `spatial`) and the rule does not
    /// force one.
    UnsupportedType,
    /// The candidate column's declared type cannot hold the compared type.
    TypeConflict,
    /// An option does not apply to the column's type (for example `blankAsZero` on text).
    InvalidOption,
    /// Two candidate columns have the same name.
    DuplicateCandidateColumn,
    /// A candidate row does not have one cell per column.
    RaggedRow,
    /// The candidate has more rows than the gate accepts.
    TooManyRows,
}

/// The classes of a G1 failure. Recurring classes are what the project turns into transpiler
/// rules.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum G1Class {
    /// The mapping does not account for every column on both sides, or is invalid.
    ColumnMapping,
    /// The candidate table is malformed.
    InvalidCandidate,
    /// The two sides have different numbers of rows.
    RowCount,
    /// Key combinations that only the oracle has.
    MissingGroups,
    /// Key combinations that only the candidate has.
    ExtraGroups,
    /// Within a shared key combination, oracle rows without a partner that are not explained as
    /// measure differences or multiplicity.
    MissingRows,
    /// Within a shared key combination, candidate rows without a partner that are not explained
    /// as measure differences or multiplicity.
    ExtraRows,
    /// The same row appears a different number of times on the two sides.
    Multiplicity,
    /// Rows that agree on their keys differ in a measure beyond its tolerance.
    MeasureValues,
    /// A missing value on one side faces a value on the other (including blank-like values such
    /// as zero, the empty string or the text `Null`).
    NullHandling,
    /// Keys that differ only in letter case or surrounding white space.
    TextNormalization,
    /// Cells did not fit their column's type and the gate failed.
    CellType,
    /// The matching did not finish within its budget, so the gate cannot prove equality.
    UnresolvedMatching,
    /// A generated coordinate fails the geographic rule (experimental, behind the maps switch):
    /// one side places a member the other leaves unknown, or Tableau's point lies beyond the
    /// margin of the app's outline or point.
    GeographicPosition,
}

impl G1Class {
    /// The class as serialized, for example `measureValues`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ColumnMapping => "columnMapping",
            Self::InvalidCandidate => "invalidCandidate",
            Self::RowCount => "rowCount",
            Self::MissingGroups => "missingGroups",
            Self::ExtraGroups => "extraGroups",
            Self::MissingRows => "missingRows",
            Self::ExtraRows => "extraRows",
            Self::Multiplicity => "multiplicity",
            Self::MeasureValues => "measureValues",
            Self::NullHandling => "nullHandling",
            Self::TextNormalization => "textNormalization",
            Self::CellType => "cellType",
            Self::UnresolvedMatching => "unresolvedMatching",
            Self::GeographicPosition => "geographicPosition",
        }
    }
}

impl std::fmt::Display for G1Class {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How the two tables differ. Rows are described by their key cells (the values of the key
/// columns, in `keyColumns` order) and measure cells (`measureColumns` order), normalized as
/// compared. Every section counts everything and shows at most `exampleCap` examples, the first
/// in key order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    /// The key columns, by oracle identifier.
    pub key_columns: Vec<String>,
    /// The measure columns, by oracle identifier.
    pub measure_columns: Vec<String>,
    /// The maximum number of examples in each section.
    pub example_cap: u64,
    /// Key combinations only in the oracle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_groups: Option<GroupSet>,
    /// Key combinations only in the candidate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_groups: Option<GroupSet>,
    /// Missing and extra key combinations that pair up when compared loosely (blank-like values
    /// equal, text equal after trimming and case folding), with the cells that differ. Groups
    /// listed here are not listed under `missingGroups` or `extraGroups`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_misses: Option<NearMisses>,
    /// Rows that agree on their keys and differ in measures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure_values: Option<MeasureDiffs>,
    /// Rows present on both sides a different number of times.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplicity: Option<MultiplicityDiffs>,
    /// Unexplained oracle rows in shared key combinations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_rows: Option<RowSet>,
    /// Unexplained candidate rows in shared key combinations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_rows: Option<RowSet>,
    /// Key combinations whose matching did not finish within the budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved: Option<Unresolved>,
}

/// A set of key combinations present on one side only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupSet {
    /// Number of key combinations.
    pub groups: u64,
    /// Number of rows in them.
    pub rows: u64,
    /// The first key combinations.
    pub examples: Vec<GroupExample>,
}

/// A key combination and its number of rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupExample {
    /// The key cells.
    pub key: Vec<Cell>,
    /// Rows with this key.
    pub rows: u64,
}

/// Missing and extra key combinations that pair up loosely.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NearMisses {
    /// Number of pairs.
    pub pairs: u64,
    /// The first pairs.
    pub examples: Vec<NearMiss>,
}

/// An oracle key combination and the candidate one it nearly equals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NearMiss {
    /// The oracle's key cells.
    pub oracle_key: Vec<Cell>,
    /// The candidate's key cells.
    pub candidate_key: Vec<Cell>,
    /// Oracle rows with this key.
    pub oracle_rows: u64,
    /// Candidate rows with this key.
    pub candidate_rows: u64,
    /// The key cells that differ.
    pub differences: Vec<CellDifference>,
}

/// One differing cell of a [`NearMiss`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CellDifference {
    /// The column, by oracle identifier.
    pub column: String,
    /// What the difference looks like: [`G1Class::NullHandling`] or
    /// [`G1Class::TextNormalization`].
    pub hint: G1Class,
    /// The oracle's cell.
    pub oracle: Cell,
    /// The candidate's cell.
    pub candidate: Cell,
}

/// Measure differences between rows that agree on their keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureDiffs {
    /// Number of row pairs that differ.
    pub pairs: u64,
    /// Per measure column, in `measureColumns` order; columns without differences are left out.
    pub columns: Vec<MeasureColumnDiff>,
    /// The first pairs.
    pub examples: Vec<RowPair>,
}

/// The differences in one measure column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureColumnDiff {
    /// The column, by oracle identifier.
    pub column: String,
    /// Pairs whose cells in this column differ.
    pub differing_cells: u64,
    /// The largest absolute difference between two finite values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_absolute_difference: Option<f64>,
    /// The largest relative difference between two finite values, `|a - b| / max(|a|, |b|)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_relative_difference: Option<f64>,
    /// Pairs where one cell is missing and the other is not.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub null_versus_value: u64,
    /// Pairs where a cell is not finite (NaN or an infinity) and the cells differ.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub non_finite: u64,
}

/// A row of each side that agree on their keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowPair {
    /// The shared key cells.
    pub key: Vec<Cell>,
    /// The oracle's measure cells.
    pub oracle: Vec<Cell>,
    /// The candidate's measure cells.
    pub candidate: Vec<Cell>,
}

/// Rows present on both sides a different number of times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MultiplicityDiffs {
    /// Number of distinct rows concerned.
    pub groups: u64,
    /// Number of surplus rows, on either side.
    pub rows: u64,
    /// The first rows.
    pub examples: Vec<MultiplicityExample>,
}

/// A row and how many times each side has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MultiplicityExample {
    /// The key cells.
    pub key: Vec<Cell>,
    /// The measure cells (the oracle's when both sides have the row).
    pub measures: Vec<Cell>,
    /// Times the oracle has the row.
    pub oracle_rows: u64,
    /// Times the candidate has the row.
    pub candidate_rows: u64,
}

/// Unexplained rows on one side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowSet {
    /// Number of rows.
    pub rows: u64,
    /// The first rows.
    pub examples: Vec<RowExample>,
}

/// A row, split into key and measure cells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowExample {
    /// The key cells.
    pub key: Vec<Cell>,
    /// The measure cells.
    pub measures: Vec<Cell>,
}

/// Key combinations whose matching ran out of budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Unresolved {
    /// Number of key combinations.
    pub groups: u64,
    /// Oracle rows in them.
    pub oracle_rows: u64,
    /// Candidate rows in them.
    pub candidate_rows: u64,
    /// The budget, in candidate comparisons per worksheet.
    pub matching_budget: u64,
}

/// G1 over a whole capture: one report per (scenario, worksheet) and a summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G1CaptureReport {
    /// Totals and everything that kept the capture from passing.
    pub summary: G1Summary,
    /// The reports, in capture order (scenarios, then worksheets by first appearance), followed
    /// by reports for candidates that name no captured worksheet, sorted.
    pub reports: Vec<G1Report>,
}

/// Totals of a [`G1CaptureReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G1Summary {
    /// [`GateOutcome::Fail`] when any report fails; otherwise
    /// [`GateOutcome::NotEvaluable`] when any report is not evaluable, the capture lists a
    /// failure G1 does not tolerate (see [`OracleFailure::tolerated`]), or there is nothing to
    /// evaluate; otherwise [`GateOutcome::Pass`].
    pub outcome: GateOutcome,
    /// Reports that pass.
    pub pass: u64,
    /// Reports that fail.
    pub fail: u64,
    /// Reports that are not evaluable.
    pub not_evaluable: u64,
    /// Number of failing reports per class.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub classes: BTreeMap<G1Class, u64>,
    /// The reports that are not evaluable, in report order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_evaluable_targets: Vec<TargetRef>,
    /// Every failure the capture records (see `OracleCapture::failures`), in capture order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oracle_failures: Vec<OracleFailure>,
}

/// A (scenario, worksheet) that could not be evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TargetRef {
    /// Scenario id.
    pub scenario: String,
    /// Worksheet name.
    pub worksheet: String,
    /// Why it could not be evaluated.
    pub reason: NotEvaluableReason,
}

/// A failure recorded in the capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OracleFailure {
    /// Scenario id.
    pub scenario: String,
    /// Sheet name, unless the scenario itself failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// Story point index, when the sheet was visited through a story point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story_point: Option<u32>,
    /// Worksheet name, when a worksheet failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// The capture's reason.
    pub reason: FailureReason,
    /// The capture's message.
    pub message: String,
    /// G1 tolerates the failure: a visit of a worksheet through a story point (`storyContained`,
    /// a limit of Tableau's Embedding API, not missing data) when another visit of the same
    /// worksheet in the same scenario was captured. Every other failure makes the worksheets it
    /// concerns not evaluable.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tolerated: bool,
}

/// The failures a capture records in one scenario, and what G1 makes of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptureFailures {
    /// Per reason, how many failures the scenario records and how many of them G1 tolerated.
    pub reasons: BTreeMap<FailureReason, FailureTally>,
    /// The worksheets of the scenario that the failures leave not evaluable, with the reason,
    /// sorted by worksheet name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_evaluable: Vec<TargetRef>,
}

/// How many failures of one reason a scenario records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FailureTally {
    /// Failures recorded.
    pub failures: u64,
    /// Of those, the ones G1 tolerated.
    pub tolerated: u64,
}

const fn is_zero(value: &u64) -> bool {
    *value == 0
}
