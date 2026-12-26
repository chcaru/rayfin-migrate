//! Budgeted reader output types. Construction stays in the reader modules.

#![deny(clippy::disallowed_types)]

use rfm_ir::coverage::{Counts, Coverage};
use rfm_ir::{DiagnosticCode, Diagnostics, DocumentPath, SeverityCounts};
use serde::Serialize;

use crate::statement::ExpressionClause;
use crate::{DiagnosticKey, PartKind};
use rfm_bounded::budget::{BudgetUsed, Kept, KeptList, KeptMap};

/// A template package as read from its file: its parts, by name. No part's content is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    /// Facts about the source file.
    pub source: SourceInfo,
    /// Every file entry of the archive, sorted by name. Directory entries are not parts.
    pub parts: KeptList<Part>,
}

/// Facts about the file a package was read from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    /// File name, without any directory.
    pub file_name: Kept,
    /// Lowercase hexadecimal SHA-256 of the whole file as read.
    pub sha256: Kept,
    /// Size of the file in bytes.
    pub bytes: u64,
}

/// One part of a template package.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    /// Path as stored in the archive, with `/` separators.
    #[serde(serialize_with = "crate::serialize_document_path")]
    pub name: DocumentPath,
    /// Uncompressed size in bytes, as declared by the archive.
    pub size: u64,
    /// What the part holds.
    pub kind: PartKind,
}

/// What was read from the package, including diagnostics about refusals and omissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryRead {
    /// File identity and parts, even if some parts could not be read.
    pub package: Package,
    /// Format stated by the template, if any.
    pub template_format: Option<u8>,
    /// The objects in the readable parts.
    pub inventory: Inventory,
    /// What was read, kept generically, ignored by rule, or unhandled.
    pub coverage: InventoryCoverage,
    /// Findings in the shared canonical order.
    pub diagnostics: Diagnostics,
    /// Counts by code, including findings not listed individually.
    pub diagnostic_counts_by_code: KeptMap<DiagnosticKey, usize>,
    /// Counts by severity, including findings not listed individually.
    pub diagnostic_counts_by_severity: SeverityCounts,
}

/// What was read, kept generically, ignored by rule, or unhandled.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct InventoryCoverage {
    /// Coverage of all successfully parsed XML parts.
    pub xml: XmlCoverage,
    /// Coverage of all successfully parsed queries, forms, reports and macros.
    pub text: TextCoverage,
}

/// Shared XML coverage with a count of the contributing parts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlCoverage {
    /// Number of XML parts parsed, including parts ignored by rule.
    pub parts: u64,
    /// Coverage over those parts, with each path prefixed by its part kind.
    pub coverage: Coverage,
}

/// Coverage of the block text parts; plain-text modules do not use this grammar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextCoverage {
    /// Number of block text parts parsed.
    pub parts: u64,
    /// Typed blocks.
    pub blocks: u64,
    /// Unnamed blocks.
    pub anonymous_blocks: u64,
    /// Value blocks containing binary data, including empty ones.
    pub binary_blocks: u64,
    /// Binary or empty value blocks used by the inventory.
    pub read_binary_blocks: u64,
    /// Binary or empty value blocks that were neither used nor ignored by rule.
    pub unhandled_binary_blocks: u64,
    /// Value blocks containing a tree.
    pub embedded_blocks: u64,
    /// Lines holding binary data.
    pub hex_lines: u64,
    /// Lines joined to a preceding quoted property.
    pub continuation_lines: u64,
    /// Unparsed lines after a code-behind marker.
    pub code_lines: u64,
    /// Blocks that were neither represented nor ignored by rule.
    pub unhandled_blocks: u64,
    /// Scalar properties by class. Kept uninterpreted properties are generic and consumed.
    pub properties: Counts,
    /// Ignore rules that matched scalar properties, sorted by rule.
    pub ignored: KeptList<IgnoredText>,
    /// Ignore rules that matched binary or empty value blocks, sorted by rule.
    pub ignored_binary: KeptList<IgnoredText>,
    /// Unhandled blocks and properties by path, with an overflow row if needed.
    pub unhandled: KeptList<UnhandledText>,
}

/// An ignore rule for a text property or binary value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IgnoredText {
    /// Property name matched by the rule.
    pub rule: Kept,
    /// Why the reader does not use this property.
    pub reason: Kept,
    /// Number of matches: scalar properties in `ignored`, binary values in `ignoredBinary`.
    pub occurrences: u64,
}

/// Unhandled text at a block path, or totals for paths beyond the row limit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnhandledText {
    /// Part kind followed by block labels, or absent in the overflow row.
    #[serde(skip_serializing_if = "KeptList::is_empty")]
    pub path: KeptList<Kept>,
    /// Number of unhandled blocks at this path.
    pub blocks: u64,
    /// Number of unhandled properties directly in blocks at this path.
    pub properties: u64,
    /// Of `properties`, the number in blocks the inventory read.
    pub properties_in_read_blocks: u64,
    /// The counts include gaps below the last label.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub path_truncated: bool,
    /// This row holds the counts from all paths beyond the row limit.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub overflow: bool,
}

/// The objects of one Access database as held by a template package.
///
/// The complete output is as sensitive as the database. Structured connections are omitted,
/// but retained free text can hold credentials or other sensitive material.
///
/// The shape of this output is not yet a contract: it can change between merges while this
/// source is in progress.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    /// The package-wide retention and work charged by this read, not written to JSON.
    #[serde(skip)]
    pub budget_used: BudgetUsed,
    /// Counts of the objects and their contents.
    pub counts: InventoryCounts,
    /// Tables, read entries by name, then unread entries by position.
    pub tables: KeptList<InventoryEntry<Table>>,
    /// Relationships, by name.
    pub relationships: KeptList<Relationship>,
    /// Queries, read entries by name, then unread entries by position.
    pub queries: KeptList<InventoryEntry<Query>>,
    #[serde(skip)]
    pub(crate) form_query_evidence: KeptMap<Kept, FormQueryEvidence>,
    /// Forms, read entries by name, then unread entries by position.
    pub forms: KeptList<InventoryEntry<Design>>,
    /// Reports, read entries by name, then unread entries by position.
    pub reports: KeptList<InventoryEntry<Report>>,
    /// Macros, read entries by name, then unread entries by position.
    pub macros: KeptList<InventoryEntry<Macro>>,
    /// Modules, read entries by name, then unread entries by position.
    pub modules: KeptList<InventoryEntry<Module>>,
    #[serde(skip)]
    pub(crate) vba_functions: KeptMap<Kept, bool>,
    /// Data macros, read entries by table name, then unread entries by position.
    pub data_macros: KeptList<InventoryEntry<DataMacro>>,
    /// Linked tables, read entries by name, then unread entries by position.
    pub linked_tables: KeptList<InventoryEntry<LinkedTable>>,
    /// What the navigation pane names.
    pub navigation_pane: NavigationPane,
    /// Shared pictures whose names resolve to a single resource, in case-folded name order.
    #[serde(skip_serializing_if = "KeptList::is_empty")]
    pub resources: KeptList<Resource>,
}

/// An object that was read or whose refusal is recorded in its own list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum InventoryEntry<T> {
    /// The object as read from the package.
    Read(T),
    /// An object the reader could not read.
    NotRead(NotRead),
}

impl<T> InventoryEntry<T> {
    /// Returns the object if it was read.
    #[must_use]
    pub fn as_read(&self) -> Option<&T> {
        match self {
            Self::Read(object) => Some(object),
            Self::NotRead(_) => None,
        }
    }

    pub(crate) fn as_read_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Read(object) => Some(object),
            Self::NotRead(_) => None,
        }
    }
}

/// Why an object could not be read, and where it was listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotRead {
    read: bool,
    /// The diagnostic code that accounts for the refusal.
    pub refused_by: DiagnosticKey,
    /// The metadata name, when available and within the limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Kept>,
    /// Zero-based ordinal within the kind: by part name, then by navigation XML order.
    pub position: usize,
}

impl NotRead {
    pub(crate) fn new(refused_by: DiagnosticCode, name: Option<Kept>, position: usize) -> Self {
        Self {
            read: false,
            refused_by: DiagnosticKey::new(refused_by),
            name,
            position,
        }
    }
}

/// The inventory lists that hold objects which may not have been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InventoryKind {
    /// Tables.
    Tables,
    /// Linked tables.
    LinkedTables,
    /// Data macros.
    DataMacros,
    /// Queries.
    Queries,
    /// Forms.
    Forms,
    /// Reports.
    Reports,
    /// Macros.
    Macros,
    /// Modules.
    Modules,
}

impl InventoryKind {
    pub(crate) const COUNT: usize = Self::Modules as usize + 1;

    pub(crate) const fn for_part(kind: PartKind) -> Option<Self> {
        Some(match kind {
            PartKind::Table => Self::Tables,
            PartKind::LinkedTable => Self::LinkedTables,
            PartKind::DataMacro => Self::DataMacros,
            PartKind::Query => Self::Queries,
            PartKind::Form => Self::Forms,
            PartKind::Report => Self::Reports,
            PartKind::Macro => Self::Macros,
            PartKind::Module => Self::Modules,
            _ => return None,
        })
    }
}

/// Counts of the inventory contents, not counts of the archive's parts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryCounts {
    /// Tables with readable schemas.
    pub tables: usize,
    /// Tables with a readable rows part, including parts with zero rows.
    pub tables_with_rows: usize,
    /// Linked tables.
    pub linked_tables: usize,
    /// Data macro parts associated with inventoried tables.
    pub data_macros: usize,
    /// Queries that were read.
    pub queries: usize,
    /// Queries with SQL in the package.
    pub queries_sql_in_package: usize,
    /// Queries whose SQL must come from the engine.
    pub queries_sql_from_engine: usize,
    /// Forms that were read.
    pub forms: usize,
    /// Reports that were read.
    pub reports: usize,
    /// Macros that were read.
    pub macros: usize,
    /// Modules that were read.
    pub modules: usize,
    /// Relationships, counting each multi-column relationship once.
    pub relationships: usize,
    /// Table fields, excluding nested sub-fields.
    pub fields: usize,
    /// Table indexes.
    pub indexes: usize,
    /// Sum of row counts.
    pub rows: u64,
    /// Controls on forms and reports, including nested controls.
    pub controls: usize,
    /// Event handlers on forms, reports, their sections and their controls.
    pub event_handlers: usize,
    /// Event handlers that run embedded macros.
    pub embedded_macros: usize,
    /// Objects flagged as reading an external source.
    pub reads_external_source: usize,
    /// Objects whose external source status could not be determined.
    pub external_source_undecided: usize,
    /// Unread objects by list, omitting kinds with no refusals.
    pub not_read: KeptMap<InventoryKind, usize>,
}

/// Whether the object's statements or connection name an external source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalSource {
    /// The object is known to read an external source.
    External,
    /// The object has no identified external source or unresolved statement.
    Local,
    /// There is not enough information to decide. Treat this as blocking migration.
    Undecided,
}

/// A table with its schema and, when available, the number of rows saved with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    /// Name from metadata.
    pub name: Kept,
    /// Number of rows, absent when there is no readable rows part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// Fields in document order.
    pub fields: KeptList<Field>,
    /// Indexes in document order.
    pub indexes: KeptList<Index>,
    /// Table properties in document order, excluding GUIDs assigned by Access.
    pub properties: KeptList<DesignProperty>,
}

/// A table field, or a sub-field of a complex field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    /// Field name decoded from its XML spelling.
    pub name: Kept,
    /// Access type as written, when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_type: Option<Kept>,
    /// SQL type as written, when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql_type: Option<Kept>,
    /// Access complex type as written, when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complex_type: Option<Kept>,
    /// Expression of a calculated field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<Kept>,
    /// XML Schema type or the base of its restriction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xsd_type: Option<Kept>,
    /// Maximum length when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u64>,
    /// Total number of digits when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_digits: Option<u64>,
    /// Fractional digits when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fraction_digits: Option<u64>,
    /// Whether Access marks the field as non-nullable.
    pub required: bool,
    /// Whether Access assigns unique numbers automatically.
    pub auto_number: bool,
    /// Whether Access marks the field as a hyperlink.
    pub hyperlink: bool,
    /// Fields nested under a complex field.
    #[serde(skip_serializing_if = "KeptList::is_empty")]
    pub sub_fields: KeptList<Field>,
    /// Field properties in document order, excluding GUIDs assigned by Access.
    pub properties: KeptList<DesignProperty>,
}

/// A table index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    /// Index name.
    pub name: Kept,
    /// Key fields in index order.
    pub fields: KeptList<IndexField>,
    /// Whether this index is the primary key.
    pub primary: bool,
    /// Whether the keys must be unique.
    pub unique: bool,
}

/// A field in an index key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexField {
    /// Decoded field name.
    pub name: Kept,
    /// Whether this key field sorts in descending order.
    pub descending: bool,
}

/// One relationship, possibly made up of several column pairs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relationship {
    /// Relationship name.
    pub name: Kept,
    /// Referenced table.
    #[serde(skip_serializing_if = "Kept::is_empty")]
    pub table: Kept,
    /// Table that references `table`.
    #[serde(skip_serializing_if = "Kept::is_empty")]
    pub foreign_table: Kept,
    /// Column pairs in ordinal order.
    pub fields: KeptList<RelationshipField>,
    /// Access's relationship flags.
    pub flags: i64,
    /// Whether the engine enforces referential integrity.
    pub enforced: bool,
    /// Whether updates cascade to the referencing table.
    pub cascade_update: bool,
    /// Whether deletes cascade to the referencing table.
    pub cascade_delete: bool,
}

/// One pair of columns in a relationship.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelationshipField {
    /// Column in the referenced table.
    #[serde(skip_serializing_if = "Kept::is_empty")]
    pub column: Kept,
    /// Column in the referencing table.
    #[serde(skip_serializing_if = "Kept::is_empty")]
    pub foreign_column: Kept,
}

/// A link to a table whose schema and rows are not in the package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedTable {
    /// Local name from metadata.
    pub name: Kept,
    /// Linked table's name in the other data source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreign_name: Option<Kept>,
    /// Whether the link names a data source; the data source text is never kept.
    pub has_data_source: bool,
    /// Linked tables read from an external source.
    pub external_source: ExternalSource,
}

/// Events handled by a table's data macros.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataMacro {
    /// The table owning the data macro part.
    pub table: Kept,
    /// Event names in document order.
    pub events: KeptList<Kept>,
}

/// Names from the navigation pane, including objects without inventory entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NavigationPane {
    /// Number of rows that name objects.
    pub objects_named: usize,
    /// Number of rows that name system objects.
    pub system_objects: usize,
    /// Named modules and non-system objects of a known kind without a part.
    pub named_with_no_part: KeptList<NamedObject>,
    /// Named objects with a type code this reader does not know.
    pub type_codes_not_known: KeptList<UnknownObjectType>,
}

/// An object named in the navigation pane without a corresponding inventory entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedObject {
    /// The name as written.
    pub name: Kept,
    /// Object kind indicated by the type code.
    pub kind: PartKind,
}

/// A navigation pane object with an unknown Access type code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnknownObjectType {
    /// The name as written.
    pub name: Kept,
    /// The unrecognized Access type code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_code: Option<i64>,
    /// A module part with the same name was found, even if its body was refused.
    #[serde(skip)]
    pub has_matching_part: bool,
}

/// A saved query. Full JSON includes the decoded SQL with connection text removed.
/// The summary omits SQL. The separate connection string is never kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    /// Name from metadata.
    pub name: Kept,
    /// How Access stored the query in the template.
    pub held_as: HeldAs,
    /// Where the SQL statement comes from.
    pub sql_source: SqlSource,
    /// SQL from the engine or, for package-only reads, the decoded part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql: Option<Kept>,
    /// Select design retained from a query without stored SQL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design: Option<QueryDesign>,
    /// Uppercase first word after the optional parameter declarations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_keyword: Option<Kept>,
    /// Whether the stored SQL starts with a parameters clause.
    pub declares_parameters: bool,
    /// Whether the query states a nonempty connection string.
    pub has_connection_string: bool,
    /// Whether the query names an external source.
    pub external_source: ExternalSource,
    #[serde(skip)]
    pub(crate) saved_filter: bool,
    #[serde(skip)]
    pub(crate) saved_sort: Option<Kept>,
}

/// The representation of a query in a template package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HeldAs {
    /// The SQL statement.
    Sql,
    /// The query designer's tree.
    DesignTree,
    /// Neither a SQL property nor a query designer operation.
    Other,
}

/// Where the reader or a later slice must get the query's SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SqlSource {
    /// The package contains the SQL.
    Package,
    /// The SQL must come from the database engine.
    Engine,
}

/// The structural fields of a saved select query.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryDesign {
    /// The stated option flags.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<i64>,
    /// Table and query names in input order.
    pub inputs: KeptList<Kept>,
    /// Column expressions and aliases in output order.
    pub columns: KeptList<QueryColumn>,
    /// Joins in document order.
    pub joins: KeptList<QueryJoin>,
    /// The `Where` expression, when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<Kept>,
    /// Grouping expressions in document order.
    pub group_by: KeptList<Kept>,
    /// Ordering expressions, in precedence order.
    pub order: KeptList<QueryOrder>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FormQueryEvidence {
    pub(crate) blockers: u8,
    pub(crate) other_expressions: KeptList<FormQueryExpression>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormQueryExpression {
    pub(crate) clause: ExpressionClause,
    pub(crate) value: Kept,
}

/// One output column of a saved select query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueryColumn {
    /// The select expression.
    pub expression: Kept,
    /// The column's alias, when stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<Kept>,
}

/// One join in a saved select query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueryJoin {
    /// The left input.
    pub left: Kept,
    /// The right input.
    pub right: Kept,
    /// The join expression.
    pub expression: Kept,
    /// The join flag as written.
    pub flag: i64,
}

/// One ordering term of a saved select query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueryOrder {
    /// The expression to order by.
    pub expression: Kept,
    /// Whether its flag states descending order.
    pub descending: bool,
}

/// A named resource read through a shared-picture relationship.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    /// The name from the relationship's sidecar.
    pub name: Kept,
    /// The actual target part.
    #[serde(serialize_with = "crate::serialize_document_path")]
    pub part: DocumentPath,
    /// The media type identified by the binary signature.
    pub media_type: ResourceMediaType,
    /// The decoded number of bytes.
    pub size: u64,
    /// The lowercase SHA-256 of those bytes.
    pub sha256: Kept,
    /// The original bytes encoded in base64.
    pub base64: Kept,
    #[serde(skip)]
    pub(crate) case_key: Kept,
}

/// Media types recognised for shared pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ResourceMediaType {
    /// A PNG signature.
    #[serde(rename = "image/png")]
    Png,
    /// A JPEG signature.
    #[serde(rename = "image/jpeg")]
    Jpeg,
    /// A GIF signature.
    #[serde(rename = "image/gif")]
    Gif,
    /// A BMP signature.
    #[serde(rename = "image/bmp")]
    Bmp,
    /// An unrecognised signature. The bytes are still kept.
    #[serde(rename = "unrecognised")]
    Unrecognised,
}

/// Inventory fields common to forms and reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Design {
    /// Name from metadata.
    pub name: Kept,
    pub(crate) document: Kept,
    /// Record source property, if stated.
    pub record_source: Option<Kept>,
    /// Caption property, if stated.
    pub caption: Option<Kept>,
    /// Whether there are lines of code after the code-behind marker.
    pub has_code: bool,
    /// Control defaults in document order.
    pub control_defaults: KeptList<ControlDefault>,
    /// Sections in document order.
    pub sections: KeptList<Section>,
    /// Controls in document order, with children immediately after their parent.
    pub controls: KeptList<Control>,
    /// The design's handlers, then each section's handlers followed by its controls' handlers.
    pub events: KeptList<Event>,
    /// Whether the record source or a table/query row source names an external source.
    pub external_source: ExternalSource,
    /// Preamble and design properties kept without interpretation, in document order.
    pub properties: KeptList<DesignProperty>,
}

impl Design {
    /// The package-relative document used for diagnostic locations.
    #[must_use]
    pub fn document(&self) -> &str {
        self.document.as_str()
    }
}

/// One control-default block from a form or report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ControlDefault {
    /// Control kind stated by the block.
    pub kind: Kept,
    /// Properties kept without interpretation, in document order.
    #[serde(skip_serializing_if = "KeptList::is_empty")]
    pub properties: KeptList<DesignProperty>,
}

/// One property retained as text without interpreting its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesignProperty {
    /// Property name as stated by the part.
    pub name: Kept,
    /// Text after decoding and joining continuations.
    pub text: Kept,
}

/// A report's common design inventory and its group levels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Sections, controls, events and the common design properties.
    pub design: Design,
    /// Report group levels in document order.
    pub group_levels: KeptList<GroupLevel>,
}

/// A report's grouping level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupLevel {
    /// Grouping field or expression.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control_source: Option<Kept>,
    /// Whether the level states a group header.
    pub group_header: bool,
    /// Whether the level states a group footer.
    pub group_footer: bool,
    /// Properties kept without interpretation, in document order.
    #[serde(skip_serializing_if = "KeptList::is_empty")]
    pub properties: KeptList<DesignProperty>,
}

/// A form or report section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    /// Section block type from the part.
    #[serde(rename = "type")]
    pub kind: Kept,
    /// Section name.
    pub name: Kept,
    /// Properties kept without interpretation, in document order.
    #[serde(skip_serializing_if = "KeptList::is_empty")]
    pub properties: KeptList<DesignProperty>,
}

/// A named control in a form or report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    /// Index in the design's sections, even for nested controls.
    pub section: usize,
    /// The control's block type, as written.
    #[serde(rename = "type")]
    pub kind: Kept,
    /// The control's name.
    pub name: Kept,
    #[serde(skip)]
    pub(crate) has_picture_data: bool,
    /// Index of the immediate parent in the design's controls, when nested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    /// Binding or expression of the control.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control_source: Option<Kept>,
    /// Source of the control's list of rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_source: Option<Kept>,
    /// The object hosted by the control.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_object: Option<Kept>,
    /// Linked fields of a child object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_child_fields: Option<Kept>,
    /// Linked fields of the parent object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_master_fields: Option<Kept>,
    /// Left position in twips.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<i64>,
    /// Top position in twips.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<i64>,
    /// Width in twips.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Height in twips.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Properties kept without interpretation, in document order.
    #[serde(skip_serializing_if = "KeptList::is_empty")]
    pub properties: KeptList<DesignProperty>,
}

/// An event of a design, section or control.
///
/// The rule for a named macro or expression comes from observation: every property named
/// `On`, `Before` or `After` followed by a capital letter in the measured packages is an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Section or control that owns the event, or absent for the design itself.
    pub on: Option<EventOwner>,
    /// Access property name of the event.
    pub event: Kept,
    /// What handles the event.
    pub handler: EventHandler,
}

/// An event's owner within the same form or report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EventOwner {
    /// Index in the design's sections.
    Section(usize),
    /// Index in the design's controls.
    Control(usize),
}

/// The handler stated for an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventHandler {
    /// Code behind the form or report.
    Code,
    /// An embedded macro.
    EmbeddedMacro {
        /// The macro's actions in document order, or empty when no action block is present.
        actions: KeptList<Kept>,
        /// Steps and their named arguments from a supported XML design.
        steps: KeptList<MacroStep>,
    },
    /// An Access expression.
    Expression {
        /// The expression as written, including its initial `=`.
        expression: Kept,
    },
    /// A named macro.
    Macro {
        /// The macro name.
        name: Kept,
    },
}

/// One step in an embedded macro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MacroStep {
    /// The action's name.
    pub action: Kept,
    /// Named arguments in document order.
    pub arguments: KeptList<MacroArgument>,
    /// The condition of the enclosing `If`, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<Kept>,
}

/// A named argument in an embedded macro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MacroArgument {
    /// The argument's name.
    pub name: Kept,
    /// The argument as written, after XML decoding.
    pub value: Kept,
}

/// A saved macro's inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Macro {
    /// Name from metadata.
    pub name: Kept,
    /// Action properties in document order.
    pub actions: KeptList<Kept>,
}

/// A saved module's inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Module {
    /// Name from metadata.
    pub name: Kept,
    /// Number of source lines, excluding trailing line breaks.
    pub lines: usize,
}
