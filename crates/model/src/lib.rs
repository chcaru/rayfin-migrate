//! The physical design of a Direct Lake semantic model and its deterministic TMDL writer.
//!
//! A [`ModelSpec`] describes tables bound to Delta tables in a Lakehouse (Direct Lake on
//! OneLake), their columns and the relationships between them. Per decision D3 of the
//! architecture, a model holds tables, columns and relationships only: measures are
//! query-scoped `DEFINE MEASURE` statements, so this crate has no type that could express a
//! measure, a calculated column or a calculated table.
//!
//! [`ModelSpec::validate`] reports every problem of a spec as a typed [`SpecIssue`];
//! [`write_tmdl`] turns a valid spec into the definition parts Fabric expects for a
//! `SemanticModel` item in TMDL format, and [`write_tmdl_dir`] writes them to a folder.
//! Output is a pure function of the spec: stable ordering, LF line endings, and lineage tags
//! and relationship names derived from object names (see [`lineage_tag`]).

mod spec;
mod tmdl;
mod validate;

pub use spec::{
    Cardinality, ColumnSpec, DataType, DirectLakeSource, ModelSpec, RelationshipSpec, TableSpec,
};
pub use tmdl::{
    COMPATIBILITY_LEVEL, DefinitionFile, EXPRESSION_NAME, lineage_tag, quote_name, quote_text,
    relationship_name, table_file_name, write_tmdl, write_tmdl_dir,
};
pub use validate::{SpecIssue, ValidationError};

/// Errors of this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The spec is not valid; every issue is listed.
    #[error(transparent)]
    Invalid(#[from] ValidationError),
    /// The output directory exists, is not empty and does not look like an earlier output of
    /// this writer (it has no `definition.pbism`), so it is left untouched.
    #[error("output directory {path} is not empty and holds no earlier model definition")]
    UnexpectedOutputDirectory {
        /// The directory.
        path: String,
    },
    /// A file system operation failed.
    #[error("{operation} {path}: {source}")]
    Io {
        /// What was being done.
        operation: &'static str,
        /// The path involved.
        path: String,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}
