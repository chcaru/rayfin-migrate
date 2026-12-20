//! What a run of the data path hands to a program that builds on it, such as
//! `rayfin-migrate run`: everything it needs without knowing the layout of the output directory.
//!
//! The artifacts are named; the names in [`artifact`] are the contract, the paths behind them
//! are not. Only artifacts that this run wrote, or verified and reused, are listed: a step that
//! was skipped because its product in Fabric is current writes no report, and a file an earlier
//! run left in the same directory is not listed in its place.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use rfm_ir::gates::{GateOutcome, WorkspaceItems};
use rfm_ir::plan::DataPlan;

use crate::PipelineError;
use crate::run::{ScenarioScore, Scorecard};

/// The names of a run's artifacts, each a path relative to the output directory.
pub mod artifact {
    /// The oracle capture, when the run captured it or reused one in the output directory (not
    /// when it was given; see [`super::Migrated::capture`]).
    pub const CAPTURE: &str = "capture";
    /// The staging report, when staging ran.
    pub const STAGE: &str = "stage";
    /// The G0 verdict on the staged copy, whether staging ran or was skipped as current.
    pub const G0: &str = "g0";
    /// The bind report, when the bind program ran (a bound run).
    pub const BIND: &str = "bind";
    /// The G0b verdict on a binding's tables, in a bound run, whether the bind program ran or
    /// its result was current.
    pub const G0B: &str = "g0b";
    /// The statistics report, when the statistics program ran.
    pub const STATISTICS: &str = "statistics";
    /// The staged copy the run planned on: its staging result and statistics as the lakehouse
    /// holds them ([`crate::StagedCopy`]), whether staging and the statistics ran or were
    /// skipped as current; what `run --fixture-only --statistics` plans on.
    pub const STAGED_COPY: &str = "stagedCopy";
    /// The merged physical design the model tables and the model are built from.
    pub const DESIGN: &str = "design";
    /// The Spark SQL of every model table (a directory).
    pub const SQL: &str = "sql";
    /// The derive report, when the derive step ran.
    pub const DERIVE: &str = "derive";
    /// The model's TMDL, with identifiers redacted (a directory).
    pub const TMDL: &str = "tmdl";
    /// The deployment report, when the model was deployed.
    pub const DEPLOY: &str = "deploy";
    /// The refresh report, when the model was refreshed without a deployment.
    pub const REFRESH: &str = "refresh";
    /// The run's scorecard.
    pub const SCORECARD: &str = "scorecard";
    /// The source of every job notebook that ran, ids replaced by placeholders (a directory):
    /// the notebooks themselves are deleted when their jobs end.
    pub const NOTEBOOKS: &str = "notebooks";

    /// A scenario's data plan.
    pub const PLAN: &str = "plan";
    /// A scenario's planner diagnostics.
    pub const DIAGNOSTICS: &str = "diagnostics";
    /// The saved state's conformance states: each module's states with the planner's query for
    /// each, as `migrate plan` writes them (the default scenario only).
    pub const CONFORMANCE: &str = "conformance";
    /// A scenario's DAX queries, with the key and timings of each run (a directory).
    pub const QUERIES: &str = "queries";
    /// A scenario's query results (a directory).
    pub const RESULTS: &str = "results";
    /// A scenario's G1 reports (a directory).
    pub const G1: &str = "g1";
    /// A scenario's filter-control domains, with `--domains`: per worksheet its controls'
    /// reports, and each control's DAX, key, timings and result (a directory).
    pub const DOMAINS: &str = "domains";
}

/// What a completed run produced.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Migrated {
    /// The scorecard, as written to [`artifact::SCORECARD`].
    pub scorecard: Scorecard,
    /// The semantic model's item id. Never written to an artifact.
    pub model_item_id: String,
    /// The oracle capture the worksheets were gated against.
    pub capture: PathBuf,
    /// Per scenario, in the order of the scorecard's.
    pub scenarios: Vec<ScenarioData>,
    /// The run's artifacts outside the scenarios, by name ([`artifact`]).
    pub artifacts: BTreeMap<String, String>,
}

impl Migrated {
    /// A scenario's score and data, by scenario id.
    #[must_use]
    pub fn scenario(&self, id: &str) -> Option<(&ScenarioScore, &ScenarioData)> {
        let data = self.scenarios.iter().find(|s| s.scenario == id)?;
        let score = self.scorecard.scenarios.iter().find(|s| s.scenario == id)?;
        Some((score, data))
    }
}

/// One scenario's plan and the key of its result.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ScenarioData {
    /// The oracle scenario.
    pub scenario: String,
    /// The data plan the worksheets were queried with, and an app should be built from.
    pub plan: DataPlan,
    /// One value that changes exactly when the plan, the queries or the model's contents
    /// change (see `reuse`): equal keys mean equal query results.
    pub key: String,
    /// The scenario's artifacts, by name ([`artifact`]).
    pub artifacts: BTreeMap<String, String>,
}

/// A run that could not complete, with what it established before it stopped.
#[derive(Debug)]
#[non_exhaustive]
pub struct MigrateError {
    /// Why it stopped.
    pub error: Box<PipelineError>,
    /// G0, when staging was evaluated before the run stopped.
    pub g0: Option<GateOutcome>,
    /// The artifacts written before it stopped, by name ([`artifact`]).
    pub artifacts: BTreeMap<String, String>,
    /// The workspace items created, deleted and left before it stopped.
    pub items: Box<WorkspaceItems>,
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for MigrateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error.source()
    }
}
