use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, de};
use sha2::{Digest, Sha256};

use super::finding::Finding;
use crate::number::parse_integer;

/// The oracle's format identifier.
pub const FORMAT: &str = "rayfin-migrate/access-oracle";
/// The current bundle format. The reader also accepts version 1.
pub const VERSION: u32 = 2;

/// A digest serialized as 64 lowercase hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String")]
pub struct Sha256Digest(#[serde(deserialize_with = "Sha256Digest::deserialize_hex")] [u8; 32]);

impl Sha256Digest {
    /// Computes the SHA-256 digest of these bytes.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub(super) fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub(super) fn parse(text: &[u8]) -> Option<Self> {
        if text.len() != 64 {
            return None;
        }
        let digits = text.first_chunk::<64>()?;
        let mut bytes = [0; 32];
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
            *byte = (lower_hex(pair[0])? << 4) | lower_hex(pair[1])?;
        }
        Some(Self(bytes))
    }

    fn from_hex(text: &str) -> Result<Self, &'static str> {
        Self::parse(text.as_bytes()).ok_or("expected a lowercase SHA-256 digest")
    }

    fn deserialize_hex<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::from_hex(&text)
            .map(|digest| digest.0)
            .map_err(de::Error::custom)
    }
}

impl TryFrom<String> for Sha256Digest {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::from_hex(&text)
    }
}

impl From<Sha256Digest> for String {
    fn from(digest: Sha256Digest) -> Self {
        digest.to_string()
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

pub(super) const fn lower_hex(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

macro_rules! ordinal_id {
    ($name:ident, $prefix:literal, $deserialize:literal, $description:literal) => {
        #[doc = $description]
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(into = "String")]
        pub struct $name(#[serde(deserialize_with = $deserialize)] u32);

        impl $name {
            /// One-based position in the oracle's name order.
            #[must_use]
            pub const fn ordinal(self) -> u32 {
                self.0
            }

            fn from_text(text: &str) -> Result<Self, &'static str> {
                let ordinal = text
                    .strip_prefix($prefix)
                    .and_then(parse_integer::<u32>)
                    .filter(|&ordinal| ordinal != 0)
                    .map(Self)
                    .ok_or("expected an ordinal id")?;
                if ordinal.to_string() != text {
                    return Err("expected an ordinal id");
                }
                Ok(ordinal)
            }

            fn deserialize_ordinal<'de, D: Deserializer<'de>>(
                deserializer: D,
            ) -> Result<u32, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::from_text(&text)
                    .map(Self::ordinal)
                    .map_err(de::Error::custom)
            }
        }

        impl TryFrom<String> for $name {
            type Error = &'static str;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                Self::from_text(&text)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.to_string()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}{:04}", $prefix, self.0)
            }
        }
    };
}

ordinal_id!(
    TableId,
    "t",
    "TableId::deserialize_ordinal",
    "An ordinal of the form `t0001`, never an object's name."
);
ordinal_id!(
    QueryId,
    "q",
    "QueryId::deserialize_ordinal",
    "An ordinal of the form `q0001`, never an object's name."
);

/// Identity of a file whose digest and byte length the oracle records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileIdentity {
    /// File length in bytes.
    pub bytes: u64,
    /// SHA-256 of exactly those bytes.
    pub sha256: Sha256Digest,
}

/// Version and process bitness of the engine that supplied the oracle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Engine {
    /// Version as stated by the engine.
    pub version: String,
    /// Bitness of the process that read it.
    pub bits: u32,
}

/// The complete inventory and file index for a version 1 or 2 bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Oracle {
    /// Format identifier.
    pub format: String,
    /// Format version.
    pub version: u32,
    /// Version of the exporter script.
    pub exporter: String,
    /// Engine that read the database.
    pub engine: Engine,
    /// Identity of the original database, which is not part of the bundle.
    pub database: FileIdentity,
    /// Identity of the cleaned template package.
    pub package: FileIdentity,
    /// Local tables, in UTF-16 name order.
    pub tables: Vec<Table>,
    /// Links, never followed by the exporter.
    pub links: Vec<Link>,
    /// Relationships in UTF-16 name order.
    pub relationships: Vec<Relationship>,
    /// Saved queries, in UTF-16 name order.
    pub queries: Vec<Query>,
    /// Names of forms, including hidden ones.
    pub forms: Vec<String>,
    /// Names of reports, including hidden ones.
    pub reports: Vec<String>,
    /// Names of macros, including hidden ones but excluding temporary `~` names.
    pub macros: Vec<String>,
    /// Names of modules, including hidden ones.
    pub modules: Vec<String>,
    /// What the exporter found, skipped and cleaned.
    pub findings: Vec<Finding>,
    /// True for a published oracle; this is the last member on disk.
    pub complete: bool,
}

/// A local Access table and the index of its row data, if exported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Table {
    /// Ordinal assigned in name order.
    pub id: TableId,
    /// Name stated by the engine.
    pub name: String,
    /// Whether Access reports the table as hidden.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub hidden: Option<bool>,
    /// Table validation expression, when nonempty.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub validation_rule: Option<String>,
    /// Fields in the table's own order.
    pub fields: Vec<Field>,
    /// Indexes in UTF-16 name order.
    pub indexes: Vec<Index>,
    /// Indexed rows and hashes, or null when the table could not be exported.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub rows: Option<TableRows>,
}

/// A field as described by the engine, whether or not its values are in the row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Field {
    /// Name as stated by the engine.
    pub name: String,
    /// Integer type code as stated by the engine.
    pub type_code: i32,
    /// Version 1 type, or none if the code has no value representation.
    #[serde(rename = "type", deserialize_with = "Deserialize::deserialize")]
    pub value_type: Option<ValueType>,
    /// Size as reported by the engine.
    pub size: u32,
    /// Whether the field requires a value.
    pub required: bool,
    /// Whether the field permits an empty text.
    pub allow_zero_length: bool,
    /// Whether Access assigns the value.
    pub auto_number: bool,
    /// Precision, for a Decimal only.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub precision: Option<u32>,
    /// Scale, for a Decimal only.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub scale: Option<u32>,
    /// Calculated field expression, when nonempty.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub expression: Option<String>,
    /// Default expression, when nonempty.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub default_value: Option<String>,
    /// Validation expression, when nonempty.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub validation_rule: Option<String>,
    /// Counts for an attachment or multi-value child table.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub complex: Option<ComplexField>,
    /// Whether the field supplies a cell to the canonical row.
    pub in_row: bool,
}

/// The value types with a canonical representation in version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValueType {
    /// Boolean.
    YesNo,
    /// Unsigned 8-bit integer.
    Byte,
    /// Signed 16-bit integer.
    Integer,
    /// Signed 32-bit integer.
    LongInteger,
    /// Signed 64-bit integer.
    LargeNumber,
    /// Fixed-point with four decimal places.
    Currency,
    /// Fixed-point at the field's declared scale.
    Decimal,
    /// IEEE 754 binary32.
    Single,
    /// IEEE 754 binary64.
    Double,
    /// Date and time to the millisecond.
    DateTime,
    /// Text.
    Text,
    /// Long text, including hyperlinks.
    LongText,
    /// GUID.
    Guid,
    /// Binary bytes.
    Binary,
    /// OLE object bytes.
    OleObject,
    /// Variable-length binary bytes.
    VarBinary,
}

impl ValueType {
    /// The version 1 type for a DAO value code, if supported.
    #[must_use]
    pub const fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            1 => Self::YesNo,
            2 => Self::Byte,
            3 => Self::Integer,
            4 => Self::LongInteger,
            5 => Self::Currency,
            6 => Self::Single,
            7 => Self::Double,
            8 => Self::DateTime,
            9 => Self::Binary,
            10 => Self::Text,
            11 => Self::OleObject,
            12 => Self::LongText,
            15 => Self::Guid,
            16 => Self::LargeNumber,
            17 => Self::VarBinary,
            20 => Self::Decimal,
            _ => return None,
        })
    }

    /// Whether non-null cells carry bytes rather than canonical text.
    #[must_use]
    pub const fn is_binary(self) -> bool {
        matches!(self, Self::Binary | Self::OleObject | Self::VarBinary)
    }
}

/// A field whose value is a reference to a hidden child table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComplexField {
    /// Kind of child table.
    pub kind: ComplexKind,
    /// Parent rows with at least one child entry, or null when unreadable.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub parent_rows: Option<u64>,
    /// Total child entries across the parent rows, or null when unreadable.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub entries: Option<u64>,
    /// Version 2 file index for a complete attachment field, never for a multi-value field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<AttachmentPart>,
    /// Why the exporter could not supply a complete attachment part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_failure: Option<AttachmentFailure>,
}

/// A content-free classification of an attachment export failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "camelCase", deny_unknown_fields)]
pub enum AttachmentFailure {
    /// The Access engine failed to read a field.
    EngineError {
        /// Engine error number, not its potentially sensitive message.
        error: i32,
    },
    /// The engine did not supply the required value.
    EmptyHandOver,
    /// The attachment could not be copied or read.
    IoError,
    /// The parent has no supported, stable key.
    UnsupportedKey,
    /// The attachment data exceeds a supported limit.
    AttachmentLimit,
    /// The parent rows were not available to export.
    TableUnavailable,
    /// An attachment name, metadata value or parent key could not be encoded as UTF-8.
    InvalidUnicode,
}

/// One digest-bound attachment payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentPart {
    /// File under the oracle directory, assigned from the table id and field ordinal.
    pub file: String,
    /// The digest of the complete JSON-lines part.
    pub sha256: Sha256Digest,
}

/// The two kinds of complex fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComplexKind {
    /// Attachments, possibly with an indexed payload.
    Attachment,
    /// A multiple-value field, without its child values.
    MultiValue,
}

/// A table index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Index {
    /// Index name.
    pub name: String,
    /// Indexed fields in key order.
    pub fields: Vec<IndexField>,
    /// Whether this is the primary index.
    pub primary: bool,
    /// Whether keys are unique.
    pub unique: bool,
    /// Whether nulls are omitted.
    pub ignore_nulls: bool,
    /// Whether null keys are prohibited.
    pub required: bool,
    /// Whether the engine created the index for a relationship.
    pub foreign: bool,
}

/// A field of an index, with its sort direction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexField {
    /// Name of the indexed field.
    pub name: String,
    /// Whether the field is sorted descending.
    pub descending: bool,
}

/// File index of an exported table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableRows {
    /// Number of rows and therefore lines in each file.
    pub count: u64,
    /// Path of the rows file, relative to `oracle/`.
    pub file: String,
    /// Digest of the rows file.
    pub sha256: Sha256Digest,
    /// Digest of the companion hashes file.
    pub hashes_sha256: Sha256Digest,
}

/// A linked table, identified without disclosing its connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// Name of the link.
    pub name: String,
    /// Kind of connection.
    pub kind: LinkKind,
    /// SHA-256 of the connection's original UTF-16 code units.
    pub digest: Sha256Digest,
}

/// The kind of linked table or pass-through connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkKind {
    /// Access database.
    Access,
    /// ODBC data source.
    Odbc,
    /// Excel file.
    Excel,
    /// Text file.
    Text,
    /// SharePoint list.
    Sharepoint,
    /// Other connection.
    Other,
}

/// The redacted connection of a pass-through query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    /// Kind of connection.
    pub kind: LinkKind,
    /// SHA-256 of the original UTF-16 code units.
    pub digest: Sha256Digest,
}

/// A relationship and its field mapping, as read by the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Relationship {
    /// Name of the relationship.
    pub name: String,
    /// Name of the primary table.
    pub table: String,
    /// Name of the foreign table.
    pub foreign_table: String,
    /// Field pairs in relationship order.
    pub fields: Vec<RelationshipField>,
    /// The engine's attributes bit mask.
    pub attributes: i32,
    /// Whether referential integrity is enforced.
    pub enforced: bool,
    /// Whether updates cascade.
    pub cascade_update: bool,
    /// Whether deletes cascade.
    pub cascade_delete: bool,
}

/// A primary and foreign field of a relationship.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RelationshipField {
    /// Name on the primary table.
    pub name: String,
    /// Name on the foreign table.
    pub foreign_name: String,
}

/// A saved query and the file index of its result, if run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Query {
    /// Ordinal assigned in name order.
    pub id: QueryId,
    /// Name of the query.
    pub name: String,
    /// Whether Access reports the query as hidden.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub hidden: Option<bool>,
    /// Query kind code as stated by the engine.
    pub type_code: i32,
    /// Known kind, or none for an unrecognized code.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub kind: Option<QueryKind>,
    /// The engine's statement, with external source literals redacted.
    pub sql: String,
    /// Parameters in engine order, or null when their metadata is unavailable.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub parameters: Option<Vec<Parameter>>,
    /// Redacted pass-through connection, if any.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub connection: Option<Connection>,
    /// Exported result even when empty, or null when no result was exported.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub result: Option<QueryResult>,
}

/// Query kinds stated by the engine and recognized by this format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueryKind {
    /// Select query.
    Select,
    /// Union of multiple selections.
    Union,
    /// Crosstab query.
    Crosstab,
    /// Append action.
    Append,
    /// Update action.
    Update,
    /// Delete action.
    Delete,
    /// Make-table action.
    MakeTable,
    /// Data-definition statement.
    DataDefinition,
    /// Statement passed through to an external engine.
    PassThrough,
}

/// A saved query's parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Parameter {
    /// Parameter name.
    pub name: String,
    /// Engine type code.
    pub type_code: i32,
    /// Canonical value type, when known.
    #[serde(rename = "type", deserialize_with = "Deserialize::deserialize")]
    pub value_type: Option<ValueType>,
}

/// File index and schema of a query result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryResult {
    /// Columns in result order.
    pub columns: Vec<Column>,
    /// Number of rows in the result.
    pub count: u64,
    /// Path of the rows file, relative to `oracle/`.
    pub file: String,
    /// Digest of the rows file.
    pub sha256: Sha256Digest,
}

/// A result column as stated by the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Column {
    /// Column name.
    pub name: String,
    /// Engine type code.
    pub type_code: i32,
    /// Canonical value type.
    #[serde(rename = "type")]
    pub value_type: ValueType,
    /// Decimal scale, otherwise null.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub scale: Option<u32>,
}
