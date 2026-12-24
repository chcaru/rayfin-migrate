//! A typed, blocking client for the public Microsoft Fabric REST APIs and OneLake, and the
//! staging of Tableau extracts into Delta tables (architecture section 5, decision D5).
//!
//! - [`http`]: authenticated requests with retries on throttling and transient failures.
//! - [`capacity`]: refusals for lack of capacity, and a bounded wait through them.
//! - [`fabric`]: items, lakehouses, item definitions, long-running operations and jobs.
//! - [`onelake`]: files through OneLake's ADLS Gen2-compatible endpoint.
//! - [`notebook`]: the generated staging notebook (copy and G0 statistics).
//! - [`g0`]: the staging result document and the G0 parity verdict.
//! - [`stage`]: the end-to-end staging run.
//! - [`livy`]: a Spark session in which a run's programs run without notebook jobs.
//! - [`powerbi`]: the Power BI REST API: semantic model refresh and `executeQueries`.
//! - [`dax`]: DAX queries behind a transport trait, with typed results.
//! - [`arrow`]: reading the Arrow IPC streams `executeDaxQueries` answers.
//! - [`dax_requests`]: several `EVALUATE` statements in one request, split by statement.
//! - [`model`]: deploying a TMDL semantic model and building one over a staging run.
//! - [`redact`]: replacing ids in reported text.
//! - [`environment`]: the workspace and the tokens of the developer environment.
//!
//! All I/O is blocking. Tokens come from a [`auth::TokenProvider`]; none is ever printed.

pub mod arrow;
pub mod attestation;
pub mod auth;
pub mod bind;
pub mod capacity;
pub mod dax;
pub mod dax_requests;
pub mod encoding;
pub mod environment;
mod error;
pub mod fabric;
pub mod g0;
pub mod http;
pub mod inventory;
pub mod livy;
mod lz4;
pub mod marker;
pub mod model;
pub mod notebook;
pub mod onelake;
pub mod powerbi;
pub mod quota;
pub mod redact;
pub mod stage;
pub mod statistics;

#[cfg(test)]
mod testing;

pub use auth::{AccessToken, Audience, AzureCliTokenProvider, EnvTokenProvider, TokenProvider};
pub use error::{ApiError, Error, JobSettlement, JobWaitFailure, ServiceError, ServiceErrorDetail};
pub use fabric::{
    FabricClient, Item, ItemDefinition, JobInstance, Lakehouse, LakehouseProperties,
    LakehouseTable, PollPolicy, RecoverableItem, Removal, TableLayout,
};
pub use http::{HttpClient, RetryPolicy, RetryWait};
pub use onelake::OneLakeClient;
pub use powerbi::PowerBiClient;
pub use redact::Redactor;
