//! The fleet catalog: one entry per source workbook (`catalog/<slug>.yaml` in a fleet
//! repository), and the decisions taken on repeated patterns (`patterns/decisions/*.yaml`).
//!
//! The catalog is read by tools and people outside this repository, so its shape is a contract
//! with a published JSON Schema, like the other types in this crate. The file format is YAML,
//! written by [`yaml::to_string`] deterministically (field order as declared here, maps sorted,
//! strings quoted) and read by [`yaml::from_str`].
//!
//! An entry holds names, digests and outcomes only: no workspace, item or tenant identifier, no
//! deployment address, no secret.

pub mod yaml;

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::gates::{DataMode, GateId, GateOutcome, ToolIdentity};

pub use yaml::YamlError;

/// Version of the catalog entry format. Version 1 (fleet v0) was YAML text with gates keyed by
/// display labels and the digest of the workbook file's bytes; version 2 required the content
/// digest; version 3 had no `notFullyEvaluated` verdict. All are read and upgraded
/// ([`parse_entry`], [`upgrade`]).
pub const CATALOG_VERSION: u32 = 4;

/// Version of the pattern decision format.
pub const DECISION_VERSION: u32 = 1;

/// The catalog entry of one source workbook and the app migrated from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    /// The format's version, [`CATALOG_VERSION`].
    pub version: u32,
    /// Present when the entry was upgraded from an earlier format (by `fleet upgrade`) rather
    /// than written by a migration: what it was, and what the earlier format did not record. The
    /// next migration of the workbook writes a full entry without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgraded: Option<Upgraded>,
    /// The app's slug: its directory under `apps/` and this file's name.
    pub slug: String,
    /// The app's title.
    pub title: String,
    /// Where the app is in its lifecycle.
    pub state: LifecycleState,
    /// Whether the run that produced this entry passed every gate it ran.
    pub verdict: Verdict,
    /// The source workbook.
    pub source: CatalogSource,
    /// What generated the app, and its untouched output.
    pub generation: Generation,
    /// The data the app reads, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<CatalogData>,
    /// The gates, by identifier and data mode, in the order the run reports them.
    #[serde(default)]
    pub gates: Vec<CatalogGate>,
    /// The gates a `validated` entry requires that the run did not evaluate (neither passed nor
    /// failed), when the verdict is [`Verdict::NotFullyEvaluated`]; see [`CatalogEntry::settle`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_evaluated: Vec<GateRef>,
    /// How much of the workbook the app supports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<Support>,
    /// The structural fingerprints of the app's worksheets and calculations.
    pub fingerprints: Fingerprints,
}

/// The lifecycle of a source workbook and its app (architecture, section 10). The tool writes
/// `profiled`, `generated` and `validated`; the later states are set by review, deployment and
/// ownership, outside the tool.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum LifecycleState {
    /// The workbook is known to exist.
    Discovered,
    /// The workbook was read and fingerprinted; no app was generated.
    Profiled,
    /// An app was generated and landed; it did not pass every gate, or what landed is not the
    /// generated output alone (hand edits were merged, or conflicts await resolution).
    Generated,
    /// The generated app passed every gate that ran (or every remaining failure is an accepted
    /// deviation, and the verdict says so), and landed as generated.
    Validated,
    /// A person accepted the app (its pull request merged after review).
    Accepted,
    /// The app is deployed for its users.
    Published,
    /// The app's owners maintain it; regeneration is by their request.
    Owned,
    /// The app is retired.
    Retired,
}

/// The overall result of the run that wrote the entry.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// Every gate that ran passed, and every step completed.
    Pass,
    /// Every remaining failure is a check a named person accepted as a deviation, with a
    /// reason (`apps/<slug>/accepted-deviations.yaml` on `main`); nothing else failed.
    PassWithAcceptedDeviations,
    /// Nothing failed, but a gate was not evaluated in the run (`notEvaluated` lists them): one
    /// of [`REQUIRED_GATES`], a gate the app's previous entry evaluated (the deployed path, once
    /// the app has been deployed), or a gate on how the app looks or behaves that the run could
    /// not evaluate for want of an input the user can give (the run's result is then `passed,
    /// not fully evaluated`). Not a pass.
    NotFullyEvaluated,
    /// A gate failed or could not be evaluated, or a step failed: the app needs repair.
    NotPassing,
    /// No gate ran (a profiled entry).
    NotRun,
}

/// The source workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSource {
    /// The workbook's file name.
    pub workbook: String,
    /// The digest of the workbook's content (`rfm_tableau::content_sha256`): the same for two
    /// downloads of the same workbook, unlike the digest of the file's bytes. Absent only on an
    /// entry upgraded from format 1, which did not record it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    /// The digest of the workbook file's bytes, as format 1 recorded it: on upgraded entries
    /// only. Two downloads of the same workbook differ here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_sha256: Option<String>,
    /// The published view's address on Tableau, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
}

/// What generated the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Generation {
    /// The tool.
    pub tool: ToolIdentity,
    /// The component library the app was built and gated with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryIdentity>,
    /// The git tree id of the tool's untouched output for the app (its files at the tree's root,
    /// the scorecard left out): the base of the next regeneration's merge. The tree is kept on
    /// the fleet's `generated/<slug>` branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    /// How the output was combined with the app on `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<MergeRecord>,
}

/// A component library build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LibraryIdentity {
    /// The package name.
    pub package: String,
    /// The package version.
    pub version: String,
    /// The tool commit the library was built from.
    pub commit: String,
}

/// How a regeneration was combined with the app on `main`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeRecord {
    /// The merge.
    pub method: MergeMethod,
    /// The baseline the merge started from (three-way merges).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_baseline: Option<String>,
}

/// How the output reached the branch.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum MergeMethod {
    /// The first generation: no app on `main`.
    First,
    /// Merged three ways from the previous baseline.
    ThreeWay,
    /// Merged two ways (an empty base): the app on `main` had no recorded baseline.
    TwoWay,
}

/// A gate in a data mode, without an outcome.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct GateRef {
    /// The gate.
    pub gate: GateId,
    /// The data mode, for the gates that have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DataMode>,
}

impl GateRef {
    /// The gate and its mode as people read them, for example `G4b (fixture)`.
    #[must_use]
    pub fn label(&self) -> String {
        match self.mode {
            Some(mode) => format!("{} ({})", self.gate.label(), mode.as_str()),
            None => self.gate.label().to_owned(),
        }
    }
}

/// The gates every `validated` entry must have evaluated (passed or failed) in the run that wrote
/// it: the offline gates that a run with a capture evaluates.
pub const REQUIRED_GATES: [GateRef; 5] = [
    GateRef {
        gate: GateId::G0,
        mode: None,
    },
    GateRef {
        gate: GateId::G1,
        mode: None,
    },
    GateRef {
        gate: GateId::G6,
        mode: None,
    },
    GateRef {
        gate: GateId::G4b,
        mode: Some(DataMode::Fixture),
    },
    GateRef {
        gate: GateId::G4a,
        mode: Some(DataMode::Fixture),
    },
];

/// The gates a pass requires that `evaluated` lacks: [`REQUIRED_GATES`], then every gate
/// `previous` (the app's entry on `main`, when there is one) evaluated, in that order. The one
/// rule for the catalog's verdict ([`CatalogEntry::settle`]) and the run's result, so that the
/// two cannot disagree.
#[must_use]
pub fn not_evaluated(evaluated: &[GateRef], previous: Option<&CatalogEntry>) -> Vec<GateRef> {
    let mut required: Vec<GateRef> = REQUIRED_GATES.to_vec();
    for gate in previous.map(CatalogEntry::evaluated).unwrap_or_default() {
        if !required.contains(&gate) {
            required.push(gate);
        }
    }
    required.retain(|gate| !evaluated.contains(gate));
    required
}

impl CatalogOutcome {
    /// The gate was evaluated: it passed or failed.
    #[must_use]
    pub const fn evaluated(self) -> bool {
        matches!(self, Self::Pass | Self::Fail)
    }
}

impl CatalogEntry {
    /// The gates this entry evaluated (passed or failed), in its order.
    #[must_use]
    pub fn evaluated(&self) -> Vec<GateRef> {
        self.gates
            .iter()
            .filter(|g| g.outcome.evaluated())
            .map(|g| GateRef {
                gate: g.gate,
                mode: g.mode,
            })
            .collect()
    }

    /// Applies the rule for gates that were not evaluated. An entry whose verdict is a pass
    /// (`pass` or `passWithAcceptedDeviations`) but which did not evaluate every gate of
    /// [`REQUIRED_GATES`] and every gate `previous` evaluated (`previous`: the app's entry on
    /// `main`, when there is one) becomes `notFullyEvaluated`, listing those gates in
    /// `notEvaluated`, and its state `validated` becomes `generated`. Any other verdict is kept
    /// and `notEvaluated` left empty: a failure says more than a gap. Idempotent; applying it
    /// again with a `previous` can only add gates.
    pub fn settle(&mut self, previous: Option<&Self>) {
        if !matches!(
            self.verdict,
            Verdict::Pass | Verdict::PassWithAcceptedDeviations | Verdict::NotFullyEvaluated
        ) {
            self.not_evaluated.clear();
            return;
        }
        for gate in not_evaluated(&self.evaluated(), previous) {
            if !self.not_evaluated.contains(&gate) {
                self.not_evaluated.push(gate);
            }
        }
        if !self.not_evaluated.is_empty() {
            self.verdict = Verdict::NotFullyEvaluated;
            if self.state == LifecycleState::Validated {
                self.state = LifecycleState::Generated;
            }
        }
    }
}

/// The data the app reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogData {
    /// The semantic model's name.
    pub model: String,
    /// The lakehouse's name.
    pub lakehouse: String,
}

/// One gate in one data mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogGate {
    /// The gate.
    pub gate: GateId,
    /// The data mode, for the gates that have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DataMode>,
    /// The outcome.
    pub outcome: CatalogOutcome,
}

/// The outcome of a gate, or that it did not run.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum CatalogOutcome {
    /// Passed.
    Pass,
    /// Failed.
    Fail,
    /// Could not be evaluated. Never a pass.
    NotEvaluable,
    /// Did not run.
    NotRun,
}

impl From<Option<GateOutcome>> for CatalogOutcome {
    fn from(outcome: Option<GateOutcome>) -> Self {
        match outcome {
            Some(GateOutcome::Pass) => Self::Pass,
            Some(GateOutcome::Fail) => Self::Fail,
            Some(GateOutcome::NotEvaluable) => Self::NotEvaluable,
            None => Self::NotRun,
        }
    }
}

/// How much of the workbook the app supports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Support {
    /// Worksheets in the app.
    pub worksheets: usize,
    /// Worksheets planned.
    pub planned: usize,
    /// Worksheets with a query.
    pub with_query: usize,
    /// Worksheets drawn as a chart rather than a placeholder.
    pub drawn: usize,
    /// Dashboards.
    pub dashboards: usize,
    /// Worksheets per library layer.
    #[serde(default)]
    pub layers: BTreeMap<String, usize>,
    /// Placeholders per reason.
    #[serde(default)]
    pub placeholders: BTreeMap<String, usize>,
    /// Worksheets the tool handles today: planned, with a query, and drawn without a drawing
    /// blocker. Written by profiling (`fleet organize`), which plans and draws offline; absent
    /// from entries a run wrote, whose gates say more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<usize>,
    /// Blocked worksheets by `<lane> <construct>`, the lane `data` (planning) or `drawing`, as
    /// the portfolio counts them. Written by profiling.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blockers: BTreeMap<String, usize>,
}

/// The structural fingerprints of an app (architecture, section 11).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprints {
    /// The fingerprint scheme: fingerprints of different schemes are not comparable.
    pub scheme: u32,
    /// The version of the vocabulary the texts were written in: what the tool that wrote them
    /// draws and plans, which moves with the tool even when the scheme does not. Texts of
    /// different vocabularies are not comparable; 0 for an entry written before vocabularies were
    /// versioned.
    #[serde(default)]
    pub vocabulary: u32,
    /// One per worksheet, in worksheet order.
    #[serde(default)]
    pub worksheets: Vec<WorksheetFingerprint>,
    /// One per calculation, in calculation order.
    #[serde(default)]
    pub calcs: Vec<CalcFingerprint>,
    /// The fingerprints of the other levels (workbook, data source, zone group, dashboard, asset
    /// and style), by kind, in the order they were computed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<PatternFingerprint>,
}

/// The fingerprint of an item at a level other than worksheet and calculation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PatternFingerprint {
    /// The level.
    pub kind: PatternKind,
    /// The item: a data source's or a dashboard's name, a zone group's dashboard and zone, an
    /// image's file name, a color scale's name, or `fonts`.
    pub item: String,
    /// The fingerprint.
    pub fingerprint: String,
    /// The canonical text it is the digest of.
    pub text: String,
}

/// The fingerprints of one worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetFingerprint {
    /// The worksheet's name.
    pub worksheet: String,
    /// The structural fingerprint: marks, encodings and field roles, without names.
    pub structural: String,
    /// The canonical text it is the digest of.
    pub structural_text: String,
    /// The coarse fingerprint: marks and channel kinds only.
    pub coarse: String,
    /// The canonical text it is the digest of.
    pub coarse_text: String,
    /// The library composite that draws the worksheet in the generated app, when one does;
    /// absent when the chart grammar or a placeholder draws it, and on profiled entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
}

/// The fingerprint of one calculation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CalcFingerprint {
    /// The calculation's caption.
    pub calc: String,
    /// The template fingerprint: the expression with field names and literals abstracted.
    pub template: String,
    /// The canonical template it is the digest of.
    pub template_text: String,
}

/// What an entry upgraded from an earlier format did not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Upgraded {
    /// The format version the entry was written in.
    pub from_version: u32,
    /// The fields the earlier format did not record, as paths in this format
    /// (`generation.baseline`, `source.contentSha256`; `gates["<label>"]` for a gate the earlier
    /// entry named in a way this format cannot read): absent, or filled with a stated default,
    /// until the workbook is migrated again.
    #[serde(default)]
    pub missing: Vec<String>,
}

/// A catalog entry as found in a fleet: current, or of an earlier format and upgraded on reading.
#[derive(Debug, Clone, PartialEq)]
pub enum StoredEntry {
    /// An entry of the current format.
    Current(Box<CatalogEntry>),
    /// An entry of an earlier format, upgraded on reading; its `upgraded` says from which format
    /// and what is missing.
    Older(Box<CatalogEntry>),
}

impl StoredEntry {
    /// The entry, in the current format.
    #[must_use]
    pub fn entry(&self) -> &CatalogEntry {
        match self {
            Self::Current(entry) | Self::Older(entry) => entry,
        }
    }

    /// The entry, in the current format.
    #[must_use]
    pub fn into_entry(self) -> CatalogEntry {
        match self {
            Self::Current(entry) | Self::Older(entry) => *entry,
        }
    }

    /// The app's slug.
    #[must_use]
    pub fn slug(&self) -> &str {
        &self.entry().slug
    }

    /// The fingerprints, when the entry has them.
    #[must_use]
    pub fn fingerprints(&self) -> Option<&Fingerprints> {
        let entry = self.entry();
        let missing = entry
            .upgraded
            .as_ref()
            .is_some_and(|u| u.missing.iter().any(|m| m == "fingerprints"));
        (!missing).then_some(&entry.fingerprints)
    }

    /// The recorded baseline tree id, when there is one.
    #[must_use]
    pub fn baseline(&self) -> Option<&str> {
        self.entry().generation.baseline.as_deref()
    }
}

/// A catalog file that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// Not YAML of the catalog's subset, or not of the entry's shape.
    #[error("{0}")]
    Yaml(#[from] YamlError),
    /// Written by a later version of the tool.
    #[error(
        "catalog format version {0} is newer than this tool's ({CATALOG_VERSION}): update rayfin-migrate"
    )]
    Newer(u32),
    /// No `version` field.
    #[error("not a catalog entry: no `version`")]
    NoVersion,
    /// An entry of an earlier format without what any entry must have.
    #[error("a catalog entry of format {version} without `{field}`")]
    Incomplete {
        /// The entry's format version.
        version: u32,
        /// The field.
        field: &'static str,
    },
}

/// The header comment of a catalog file.
pub const ENTRY_HEADER: &str = "The catalog entry of one source workbook, written by rayfin-migrate (see catalog/README.md).\nThe tool rewrites it on every migration; `state` after `validated` is set by people.";

impl CatalogEntry {
    /// The entry as YAML.
    ///
    /// # Errors
    ///
    /// Never for this type in practice; the error is that of serialization.
    pub fn to_yaml(&self) -> Result<String, YamlError> {
        yaml::to_string(self, ENTRY_HEADER)
    }
}

/// Reads a catalog file of any known format version, upgrading an earlier one ([`upgrade`]).
///
/// # Errors
///
/// When the text is not a catalog entry, or is of a later format version.
pub fn parse_entry(text: &str) -> Result<StoredEntry, CatalogError> {
    let value = yaml::to_value(text)?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or(CatalogError::NoVersion)?;
    let version = u32::try_from(version).map_err(|_| CatalogError::Newer(u32::MAX))?;
    if version > CATALOG_VERSION {
        return Err(CatalogError::Newer(version));
    }
    if version < CATALOG_VERSION {
        return Ok(StoredEntry::Older(Box::new(upgrade(value, version)?)));
    }
    let entry = serde_json::from_value(value).map_err(YamlError::from)?;
    Ok(StoredEntry::Current(Box::new(entry)))
}

/// The gates of the run scorecard, whose display labels format 1 used as keys, in the run's
/// order.
const LABELLED_GATES: [GateId; 8] = [
    GateId::G0,
    GateId::G1,
    GateId::G6,
    GateId::G4b,
    GateId::G4a,
    GateId::LiveData,
    GateId::G5,
    GateId::Connector,
];

/// Upgrades an entry of format `version` (1, 2 or 3) to the current format, recording in
/// `upgraded` what the earlier format did not have.
///
/// Formats 2 and 3 are subsets of format 4: nothing is missing. Their verdict is settled again
/// by the rule for gates not evaluated ([`CatalogEntry::settle`]) with [`REQUIRED_GATES`] only:
/// which gates an earlier run of the app evaluated is not known from one entry, so a pass that
/// evaluated every required gate stays a pass until the next migration compares it with
/// `main`. Format 1 is mapped field by field: gates keyed by display label (`"G4b (fixture)"`)
/// become gates by identifier and mode; `tool` becomes `generation.tool`; the digest of the
/// file's bytes is kept as `source.fileSha256`. It has no content digest, library, baseline or
/// merge record: those are listed as missing. It has no state and no verdict either; they are
/// derived from its gates as a run counts them (`validated` and `pass` when no gate failed, else
/// `generated` and `notPassing`: a gate that was not run or not evaluable, such as G5 without a
/// deployed site, is not a failure), since the run's other failures were not recorded, and then
/// settled by the rule for gates not evaluated as for formats 2 and 3. Format 1 predates
/// accepted deviations, so its verdict is never `passWithAcceptedDeviations`: a failure a person
/// accepts since reads `notPassing` until the next migration, which reads the accepted
/// deviations from `main` and settles the verdict again. A format-2 entry keeps the verdict it
/// has, that one included.
///
/// # Errors
///
/// When the entry has no slug, or a field present has the wrong shape.
pub fn upgrade(value: serde_json::Value, version: u32) -> Result<CatalogEntry, CatalogError> {
    use serde_json::Value;
    if version >= 2 {
        let mut entry: CatalogEntry = serde_json::from_value(value).map_err(YamlError::from)?;
        entry.version = CATALOG_VERSION;
        entry.upgraded = Some(Upgraded {
            from_version: version,
            missing: Vec::new(),
        });
        entry.settle(None);
        return Ok(entry);
    }
    let mut missing = Vec::new();
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let slug = text(value.get("slug")).ok_or(CatalogError::Incomplete {
        version,
        field: "slug",
    })?;
    let title = text(value.get("title")).unwrap_or_else(|| {
        missing.push("title".to_owned());
        slug.clone()
    });
    let source = value.get("source");
    let workbook = text(source.and_then(|s| s.get("workbook"))).unwrap_or_else(|| {
        missing.push("source.workbook".to_owned());
        String::new()
    });
    missing.push("source.contentSha256".to_owned());
    let tool = match value.get("tool") {
        Some(tool) => serde_json::from_value(tool.clone()).map_err(YamlError::from)?,
        None => {
            missing.push("generation.tool".to_owned());
            ToolIdentity {
                version: "unknown".to_owned(),
                commit: "unknown".to_owned(),
            }
        }
    };
    missing.extend(
        [
            "generation.library",
            "generation.baseline",
            "generation.merge",
        ]
        .map(str::to_owned),
    );
    let data = value
        .get("data")
        .map(|d| serde_json::from_value(d.clone()))
        .transpose()
        .map_err(YamlError::from)?;
    let mut gates = Vec::new();
    if let Some(map) = value.get("gates").and_then(Value::as_object) {
        for (label, outcome) in map {
            let gate = legacy_gate(label);
            let outcome = serde_json::from_value::<CatalogOutcome>(outcome.clone()).ok();
            match (gate, outcome) {
                (Some((gate, mode)), Some(outcome)) => gates.push(CatalogGate {
                    gate,
                    mode,
                    outcome,
                }),
                _ => missing.push(format!("gates[{label:?}]")),
            }
        }
    }
    gates.sort_by_key(|g| {
        (
            LABELLED_GATES.iter().position(|id| *id == g.gate),
            g.mode.map(|m| m == DataMode::Live),
        )
    });
    let verdict = if gates.is_empty() {
        Verdict::NotRun
    } else if gates.iter().any(|g| g.outcome == CatalogOutcome::Fail) {
        Verdict::NotPassing
    } else {
        Verdict::Pass
    };
    let support = value
        .get("support")
        .map(|s| serde_json::from_value(s.clone()))
        .transpose()
        .map_err(YamlError::from)?;
    let fingerprints = match value.get("fingerprints") {
        Some(f) => serde_json::from_value(f.clone()).map_err(YamlError::from)?,
        None => {
            missing.push("fingerprints".to_owned());
            Fingerprints::default()
        }
    };
    let mut entry = CatalogEntry {
        version: CATALOG_VERSION,
        upgraded: Some(Upgraded {
            from_version: version,
            missing,
        }),
        slug,
        title,
        state: if verdict == Verdict::Pass {
            LifecycleState::Validated
        } else {
            LifecycleState::Generated
        },
        verdict,
        source: CatalogSource {
            workbook,
            content_sha256: None,
            file_sha256: text(source.and_then(|s| s.get("sha256"))),
            view: text(source.and_then(|s| s.get("view"))),
        },
        generation: Generation {
            tool,
            library: None,
            baseline: None,
            merge: None,
        },
        data,
        gates,
        not_evaluated: Vec::new(),
        support,
        fingerprints,
    };
    entry.settle(None);
    Ok(entry)
}

/// A gate of format 1: `<label>` or `<label> (<mode>)`.
fn legacy_gate(label: &str) -> Option<(GateId, Option<DataMode>)> {
    let (name, mode) = match label.strip_suffix(')').and_then(|l| l.rsplit_once(" (")) {
        Some((name, mode)) => {
            let mode = match mode {
                "fixture" => DataMode::Fixture,
                "live" => DataMode::Live,
                _ => return None,
            };
            (name, Some(mode))
        }
        None => (label, None),
    };
    let gate = LABELLED_GATES.into_iter().find(|g| g.label() == name)?;
    Some((gate, mode))
}

/// What a fingerprint describes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum PatternKind {
    /// A worksheet's structural fingerprint.
    Structural,
    /// A worksheet's coarse fingerprint.
    Coarse,
    /// A calculation's template fingerprint.
    Calc,
    /// A workbook's content: two entries with one are the same workbook.
    Workbook,
    /// A data source: connection class, relation shape and column schema, without names.
    DataSource,
    /// A sub-tree of a dashboard's tiled layout with two or more leaves, sheets by their coarse
    /// fingerprint.
    ZoneGroup,
    /// A dashboard's layout skeleton: containers and leaf kinds.
    Dashboard,
    /// An image's content, or an app's palettes or font families.
    Style,
}

impl PatternKind {
    /// Every kind, in the order of the levels of architecture section 11.
    pub const ALL: [Self; 8] = [
        Self::Workbook,
        Self::DataSource,
        Self::Dashboard,
        Self::ZoneGroup,
        Self::Structural,
        Self::Coarse,
        Self::Calc,
        Self::Style,
    ];

    /// The kind as serialized.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Structural => "structural",
            Self::Coarse => "coarse",
            Self::Calc => "calc",
            Self::Workbook => "workbook",
            Self::DataSource => "dataSource",
            Self::ZoneGroup => "zoneGroup",
            Self::Dashboard => "dashboard",
            Self::Style => "style",
        }
    }
}

/// A decision on a cluster of repeated implementations (architecture, section 11), kept in the
/// fleet as `patterns/decisions/<kind>-<fingerprint>.yaml`. A promoted or rejected cluster is not
/// proposed again; a deferred one is proposed again when it reaches `until` instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PatternDecision {
    /// The format's version, [`DECISION_VERSION`].
    pub version: u32,
    /// The kind of fingerprint.
    pub kind: PatternKind,
    /// The fingerprint (its digest, as in the catalog).
    pub fingerprint: String,
    /// The decision.
    pub decision: Decision,
    /// Why, for the people who read it later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What was decided.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum Decision {
    /// Promoted into a shared component.
    Promoted {
        /// The component.
        component: String,
        /// The library version that first has it.
        version: String,
    },
    /// Not worth sharing.
    Rejected {
        /// Why.
        reason: String,
    },
    /// Not now: proposed again when the cluster reaches `until` instances.
    Deferred {
        /// The instance count at which to propose it again.
        until: usize,
    },
}

impl PatternDecision {
    /// Whether the decision still holds for a cluster of `instances` instances: promoted and
    /// rejected clusters stay decided; deferred ones until they reach their count.
    #[must_use]
    pub const fn holds(&self, instances: usize) -> bool {
        match self.decision {
            Decision::Promoted { .. } | Decision::Rejected { .. } => true,
            Decision::Deferred { until } => instances < until,
        }
    }

    /// The file name of the decision.
    #[must_use]
    pub fn file_name(&self) -> String {
        format!("{}-{}.yaml", self.kind.as_str(), self.fingerprint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> CatalogEntry {
        CatalogEntry {
            version: CATALOG_VERSION,
            slug: "orders".to_owned(),
            title: "Orders".to_owned(),
            state: LifecycleState::Validated,
            verdict: Verdict::Pass,
            upgraded: None,
            source: CatalogSource {
                workbook: "orders.twbx".to_owned(),
                content_sha256: Some("ab".repeat(32)),
                file_sha256: None,
                view: Some("https://example.com/views/orders".to_owned()),
            },
            generation: Generation {
                tool: ToolIdentity {
                    version: "0.1.0".to_owned(),
                    commit: "c0ffee".to_owned(),
                },
                library: Some(LibraryIdentity {
                    package: "@rayfin-migrate/kit".to_owned(),
                    version: "0.0.0".to_owned(),
                    commit: "c0ffee".to_owned(),
                }),
                baseline: Some("4b825dc642cb6eb9a060e54bf8d69288fbee4904".to_owned()),
                merge: Some(MergeRecord {
                    method: MergeMethod::First,
                    previous_baseline: None,
                }),
            },
            data: Some(CatalogData {
                model: "Orders".to_owned(),
                lakehouse: "staging".to_owned(),
            }),
            gates: REQUIRED_GATES
                .iter()
                .map(|g| CatalogGate {
                    gate: g.gate,
                    mode: g.mode,
                    outcome: CatalogOutcome::Pass,
                })
                .chain([CatalogGate {
                    gate: GateId::G5,
                    mode: None,
                    outcome: CatalogOutcome::NotRun,
                }])
                .collect(),
            not_evaluated: Vec::new(),
            support: Some(Support {
                worksheets: 1,
                planned: 1,
                with_query: 1,
                drawn: 1,
                dashboards: 1,
                layers: BTreeMap::from([("bar".to_owned(), 1)]),
                placeholders: BTreeMap::new(),
                ready: None,
                blockers: BTreeMap::new(),
            }),
            fingerprints: Fingerprints {
                scheme: 1,
                vocabulary: 1,
                worksheets: Vec::new(),
                calcs: vec![CalcFingerprint {
                    calc: "Profit ratio".to_owned(),
                    template: "0123".to_owned(),
                    template_text: "DIV(SUM(f),SUM(f))".to_owned(),
                }],
                patterns: Vec::new(),
            },
        }
    }

    #[test]
    fn an_entry_round_trips_through_yaml_with_stable_keys() {
        let text = entry().to_yaml().unwrap();
        assert!(
            text.contains("\n  - gate: \"g4b\"\n    mode: \"fixture\"\n    outcome: \"pass\"\n")
        );
        assert!(text.contains("\nstate: \"validated\"\n"));
        assert!(!text.contains('\r'));
        assert_eq!(text, entry().to_yaml().unwrap());
        assert_eq!(
            parse_entry(&text).unwrap(),
            StoredEntry::Current(Box::new(entry()))
        );
    }

    #[test]
    fn a_fleet_v0_entry_is_upgraded_and_says_what_it_lacks() {
        let v1 = "# old\nversion: 1\nslug: \"orders\"\ntitle: \"Orders\"\nsource:\n  workbook: \"orders.twbx\"\n  sha256: \"00\"\ntool:\n  version: \"0.1.0\"\n  commit: \"c0ffee\"\ngates:\n  \"G0\": pass\n  \"G4b (fixture)\": pass\n  \"G4a (fixture)\": pass\n  \"G5 (live)\": notEvaluable\n  \"Deployed connector\": pass\n  \"Odd gate\": pass\nsupport:\n  worksheets: 1\n  planned: 1\n  withQuery: 1\n  drawn: 1\n  dashboards: 1\n  layers:\n    \"grammar\": 1\n  placeholders: {}\nfingerprints:\n  scheme: 1\n  worksheets:\n    - worksheet: \"S\"\n      structural: \"a\"\n      structuralText: \"t\"\n      coarse: \"b\"\n      coarseText: \"u\"\n  calcs: []\n";
        let stored = parse_entry(v1).unwrap();
        assert!(matches!(stored, StoredEntry::Older(_)));
        assert_eq!(stored.slug(), "orders");
        assert_eq!(stored.baseline(), None);
        assert_eq!(stored.fingerprints().unwrap().worksheets[0].coarse, "b");
        let entry = stored.into_entry();
        assert_eq!(entry.version, CATALOG_VERSION);
        let order: Vec<_> = entry.gates.iter().map(|g| (g.gate, g.mode)).collect();
        assert_eq!(
            order,
            [
                (GateId::G0, None),
                (GateId::G4b, Some(DataMode::Fixture)),
                (GateId::G4a, Some(DataMode::Fixture)),
                (GateId::G5, Some(DataMode::Live)),
                (GateId::Connector, None),
            ]
        );
        // G5 not evaluable is not a failure, as the run counts it; a failed gate is. G1 and G6
        // were not recorded, so the entry is not fully evaluated.
        assert_eq!(entry.verdict, Verdict::NotFullyEvaluated);
        assert_eq!(entry.state, LifecycleState::Generated);
        assert_eq!(
            entry.not_evaluated,
            [
                GateRef {
                    gate: GateId::G1,
                    mode: None
                },
                GateRef {
                    gate: GateId::G6,
                    mode: None
                }
            ]
        );
        let failed = parse_entry(&v1.replace("\"G0\": pass", "\"G0\": fail"))
            .unwrap()
            .into_entry();
        assert_eq!(failed.verdict, Verdict::NotPassing);
        assert_eq!(failed.state, LifecycleState::Generated);
        assert!(failed.not_evaluated.is_empty());
        assert_eq!(entry.source.file_sha256.as_deref(), Some("00"));
        assert_eq!(entry.source.content_sha256, None);
        assert_eq!(entry.generation.tool.commit, "c0ffee");
        assert_eq!(entry.support.as_ref().unwrap().layers["grammar"], 1);
        let upgraded = entry.upgraded.clone().unwrap();
        assert_eq!(upgraded.from_version, 1);
        for field in [
            "source.contentSha256",
            "generation.baseline",
            "generation.library",
            "gates[\"Odd gate\"]",
        ] {
            assert!(upgraded.missing.iter().any(|m| m == field), "{field}");
        }
        // Written in the current format, it reads back as current, unchanged.
        let text = entry.to_yaml().unwrap();
        assert!(text.contains("\nupgraded:\n  fromVersion: 1\n"), "{text}");
        assert_eq!(
            parse_entry(&text).unwrap(),
            StoredEntry::Current(Box::new(entry))
        );
    }

    #[test]
    fn a_format_2_entry_is_upgraded_with_nothing_missing() {
        let mut v2 = entry();
        v2.version = 2;
        let upgraded = parse_entry(&v2.to_yaml().unwrap()).unwrap().into_entry();
        assert_eq!(upgraded.version, CATALOG_VERSION);
        assert_eq!(
            upgraded.upgraded,
            Some(Upgraded {
                from_version: 2,
                missing: Vec::new()
            })
        );
        assert_eq!(
            CatalogEntry {
                upgraded: None,
                ..upgraded
            },
            entry()
        );
    }
    #[test]
    fn a_format_2_verdict_of_accepted_deviations_is_kept() {
        let mut v2 = entry();
        v2.version = 2;
        v2.verdict = Verdict::PassWithAcceptedDeviations;
        let text = v2.to_yaml().unwrap();
        assert!(
            text.contains("verdict: \"passWithAcceptedDeviations\""),
            "{text}"
        );
        let upgraded = parse_entry(&text).unwrap().into_entry();
        assert_eq!(upgraded.verdict, Verdict::PassWithAcceptedDeviations);
        assert_eq!(upgraded.state, v2.state);
    }

    #[test]
    fn a_pass_that_left_a_gate_unevaluated_is_not_validated() {
        let full = entry();
        let mut settled = full.clone();
        settled.settle(None);
        assert_eq!(settled, full);

        // The previous entry evaluated G5 (it failed on a deployed run); this run did not.
        let mut previous = entry();
        previous.gates.last_mut().unwrap().outcome = CatalogOutcome::Fail;
        let mut again = entry();
        again.settle(Some(&previous));
        assert_eq!(again.verdict, Verdict::NotFullyEvaluated);
        assert_eq!(again.state, LifecycleState::Generated);
        let g5 = GateRef {
            gate: GateId::G5,
            mode: None,
        };
        assert_eq!(again.not_evaluated, [g5]);
        let once = again.clone();
        again.settle(Some(&previous));
        assert_eq!(again, once);
        assert!(
            again
                .to_yaml()
                .unwrap()
                .contains("verdict: \"notFullyEvaluated\"")
        );

        // A required gate not evaluable; with accepted deviations the same rule applies.
        let mut no_g4a = entry();
        no_g4a.verdict = Verdict::PassWithAcceptedDeviations;
        no_g4a.gates[4].outcome = CatalogOutcome::NotEvaluable;
        no_g4a.settle(None);
        assert_eq!(no_g4a.verdict, Verdict::NotFullyEvaluated);
        assert_eq!(no_g4a.not_evaluated, [REQUIRED_GATES[4]]);

        // A failure is kept as it is: it says more than a gap.
        let mut failing = entry();
        failing.verdict = Verdict::NotPassing;
        failing.state = LifecycleState::Generated;
        failing.settle(Some(&previous));
        assert_eq!(failing.verdict, Verdict::NotPassing);
        assert!(failing.not_evaluated.is_empty());

        // A state set by people is kept.
        let mut accepted = entry();
        accepted.state = LifecycleState::Accepted;
        accepted.settle(Some(&previous));
        assert_eq!(accepted.state, LifecycleState::Accepted);
    }

    #[test]
    fn a_format_3_pass_is_settled_with_the_required_gates_only() {
        let mut v3 = entry();
        v3.version = 3;
        let kept = parse_entry(&v3.to_yaml().unwrap()).unwrap().into_entry();
        assert_eq!(kept.verdict, Verdict::Pass);
        v3.gates.retain(|g| g.gate != GateId::G6);
        let gap = parse_entry(&v3.to_yaml().unwrap()).unwrap().into_entry();
        assert_eq!(gap.verdict, Verdict::NotFullyEvaluated);
        assert_eq!(gap.not_evaluated, [REQUIRED_GATES[2]]);
    }

    #[test]
    fn a_format_1_entry_without_a_slug_is_refused() {
        assert!(matches!(
            parse_entry("version: 1\ntitle: \"x\"\n"),
            Err(CatalogError::Incomplete { field: "slug", .. })
        ));
    }

    #[test]
    fn a_newer_entry_is_refused() {
        let error = parse_entry("version: 9\nslug: \"x\"\n").unwrap_err();
        assert!(matches!(error, CatalogError::Newer(9)));
    }

    #[test]
    fn a_deferred_decision_lapses_at_its_count() {
        let decision = PatternDecision {
            version: DECISION_VERSION,
            kind: PatternKind::Coarse,
            fingerprint: "ab".to_owned(),
            decision: Decision::Deferred { until: 5 },
            note: None,
        };
        assert!(decision.holds(4));
        assert!(!decision.holds(5));
        let text = yaml::to_string(&decision, "").unwrap();
        assert_eq!(
            text,
            "version: 1\nkind: \"coarse\"\nfingerprint: \"ab\"\ndecision:\n  outcome: \"deferred\"\n  until: 5\n"
        );
        assert_eq!(yaml::from_str::<PatternDecision>(&text).unwrap(), decision);
        assert_eq!(decision.file_name(), "coarse-ab.yaml");
    }
}
