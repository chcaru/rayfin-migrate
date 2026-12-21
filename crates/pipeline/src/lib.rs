//! The data path, end to end: from a packaged Tableau workbook to DAX queries on a Direct Lake
//! semantic model whose results gate G1 compares with what Tableau shows.
//!
//! - [`offline`] runs the stages that need no service: extract, resolve and plan, and reports per
//!   worksheet whether it was planned or what blocks it (the corpus report).
//! - [`spec`] builds the semantic model ([`rfm_model::ModelSpec`]) from a physical design.
//! - [`candidate`] turns a DAX result into the candidate table G1 compares, with the column
//!   mapping taken from the query plan.
//! - [`run`] orchestrates the live pipeline (`migrate data`): capture, stage, derive, plan, deploy,
//!   query, gate; it writes every artifact to an output directory and returns a scorecard. It skips
//!   staging, the derive step and the deployment when their products in Fabric are current, as
//!   decided from content hashes recorded with them, and reuses the query results of an earlier run
//!   into the same directory when the queries and the model's contents are unchanged.
//! - [`output`] is what a run hands to a program that builds on it (`rayfin-migrate run`): the
//!   scorecard, each scenario's plan and the key of its result, the model, and the named artifacts.
//! - [`scenario`] expresses an oracle scenario's filter steps as worksheet filters, so that a
//!   worksheet can be planned and gated in the state Tableau showed after the steps.

pub mod binding;
pub mod candidate;
pub mod content;
mod designs;
pub mod domains;
mod error;
mod freshness;
pub mod fusion;
pub mod geo;
pub mod offline;
pub mod output;
mod readiness;
mod reuse;
pub mod run;
pub mod scenario;
pub mod spec;
pub mod staged_copy;
pub mod totals;

pub use candidate::{CandidateError, candidate, dax_query};
pub use error::PipelineError;
pub use offline::{
    BlockerLine, CENSUS_AS_OF, Loaded, PlanReport, SheetStatus, UnservedCount, UnservedLine,
    counted_relationships, load, plan_report, staged_tables, with_key_counts, with_statistics,
    write_offline,
};
pub use output::{MigrateError, Migrated, ScenarioData, artifact};
pub use run::{
    Clients, MigrateOptions, PlannedOnCopy, ScenarioScore, Scorecard, Templates, UnheldDates,
    migrate_data, plan_on_staged_copy,
};
pub use scenario::ScenarioError;
pub use spec::{SpecError, spec_from_plan};
pub use staged_copy::{STAGED_COPY_FILE, StagedCopy, staging_key};
