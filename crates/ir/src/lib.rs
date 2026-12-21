//! Shared, serializable contracts of rayfin-migrate.
//!
//! Every stage of the pipeline exchanges data through the types in this crate. Every type here
//! serializes to JSON with `camelCase` field names and publishes a JSON Schema (see
//! [`json_schema`]) from which TypeScript consumers generate their input types.
//!
//! Conventions shared by all types in this crate:
//!
//! - Optional fields are omitted from JSON when absent, rather than written as `null`.
//! - Collections that reach output have a deterministic order.
//! - Identifiers ([`NodeId`]), diagnostic codes ([`DiagnosticCode`]) and the names of a source's
//!   documents ([`DocumentPath`]) serialize as plain strings and are validated when
//!   deserialized.

mod diagnostic;
mod id;
mod location;
mod schema;

pub mod app;
pub mod calc;
pub mod catalog;
pub mod coverage;
pub mod data_app;
pub mod form_gates;
pub mod gates;
pub mod layout;
pub mod names;
pub mod oracle;
pub mod organize;
pub mod pins;
pub mod plan;
pub mod reach;
pub mod reference;
pub mod semantic;
pub mod source;
pub mod visual;
pub mod workbook;

pub use diagnostic::{
    Diagnostic, DiagnosticCode, DiagnosticCodeError, Diagnostics, Severity, SeverityCounts,
    SupportLevel,
};
pub use id::{NodeId, NodeIdError, NodeKind};
pub use location::{DocumentPath, DocumentPathError, SourceLocation, Span};
pub use schema::json_schema;
