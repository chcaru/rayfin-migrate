//! The errors of the pipeline.

use std::path::PathBuf;

/// Why a pipeline run could not complete. A run that completes with failing worksheets is not
/// an error: its scorecard says what failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PipelineError {
    /// The workbook cannot be opened.
    #[error("cannot open the workbook {}: {source}", path.display())]
    Open {
        /// The workbook path.
        path: PathBuf,
        /// The cause.
        source: rfm_tableau::Error,
    },
    /// The workbook cannot be extracted.
    #[error("cannot extract the workbook {}: {source}", path.display())]
    Extract {
        /// The workbook path.
        path: PathBuf,
        /// The cause.
        source: rfm_tableau::ExtractError,
    },
    /// A file cannot be read or written.
    #[error("{operation} {}: {source}", path.display())]
    Io {
        /// What was being done.
        operation: &'static str,
        /// The file.
        path: PathBuf,
        /// The cause.
        source: std::io::Error,
    },
    /// A file is not the JSON document expected.
    #[error("{} is not {what}: {source}", path.display())]
    Json {
        /// The file.
        path: PathBuf,
        /// What it should hold.
        what: &'static str,
        /// The cause.
        source: serde_json::Error,
    },
    /// The oracle capture failed.
    #[error("the oracle capture failed: {0}")]
    Capture(#[from] rfm_validate::oracle::OracleError),

    /// Staging or the derive step could not run.
    #[error("{0}")]
    Stage(#[from] rfm_fabric::stage::StageError),
    /// Staging ran but G0 does not pass, or its result cannot be read.
    #[error("staging: {0}")]
    Staging(String),
    /// The staged copy is not current and the run may not stage
    /// ([`crate::MigrateOptions::allow_staging`]).
    #[error("the staged copy `{staging_id}` is not current ({reason}) and this run may not stage")]
    NotStaged {
        /// The staging id.
        staging_id: String,
        /// Why staging would run.
        reason: String,
    },
    /// The derive step ran but did not write every table.
    #[error("the derive step failed: {0}")]
    Derive(String),
    /// No worksheet is planned in any scenario, so there is no model to build or query to run;
    /// each scenario's plan and diagnostics say what blocks them.
    #[error("no worksheet is planned, so there is no model to build")]
    NothingPlanned,
    /// The plan cannot be emitted (a bug: the planner validates what it emits).
    #[error("cannot emit the plan: {0}")]
    Emit(String),
    /// The model cannot be built from the plan.
    #[error("cannot build the model: {0}")]
    Spec(#[from] crate::spec::SpecError),
    /// The model definition is invalid.
    #[error("invalid model: {0}")]
    Model(#[from] rfm_model::Error),
    /// Deploying or refreshing the model failed.
    #[error("{0}")]
    Deploy(#[from] rfm_fabric::model::ModelError),
    /// A Fabric call failed.
    #[error("{step}: {source}")]
    Fabric {
        /// What was being done.
        step: String,
        /// The cause.
        source: rfm_fabric::Error,
    },
    /// The scenario to gate against cannot be expressed as worksheet filters.
    #[error("scenario `{id}`: {source}")]
    Scenario {
        /// The scenario id.
        id: String,
        /// The cause.
        source: crate::scenario::ScenarioError,
    },
    /// An option is not acceptable.
    #[error("invalid option: {0}")]
    InvalidOption(String),
    /// A value a key is computed over cannot be serialized (a bug).
    #[error("cannot compute the key of {what}: {source}")]
    Key {
        /// What the key is over.
        what: &'static str,
        /// The cause.
        source: serde_json::Error,
    },
}

impl PipelineError {
    pub(crate) fn io(
        operation: &'static str,
        path: impl Into<PathBuf>,
    ) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io {
            operation,
            path,
            source,
        }
    }

    pub(crate) fn fabric(step: &str) -> impl FnOnce(rfm_fabric::Error) -> Self {
        let step = step.to_owned();
        move |source| Self::Fabric { step, source }
    }
}
