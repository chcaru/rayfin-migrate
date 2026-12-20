//! The serializable description of a semantic model's physical design.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The physical design of a Direct Lake semantic model: tables, columns and relationships.
///
/// There is deliberately no way to express measures, calculated columns or calculated tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelSpec {
    /// The display name of the semantic model item. TMDL itself always names the model
    /// `Model`; this name is used when the item is created.
    pub name: String,
    /// The model culture, for example `en-US`. Also used as the source query culture.
    pub culture: String,
    /// The model's collation (a Windows collation name such as `Latin1_General_CS_AS`), which
    /// decides how text is compared, grouped and stored; set only when the model is created.
    /// Absent: the service's default, which ignores case and respects accents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collation: Option<String>,
    /// The Lakehouse every table reads from.
    pub source: DirectLakeSource,
    /// The tables, in the order they are listed in the model.
    pub tables: Vec<TableSpec>,
    /// Relationships between tables, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relationships: Vec<RelationshipSpec>,
}

/// Where Direct Lake reads the Delta tables: a Lakehouse addressed through OneLake
/// (Direct Lake on OneLake), with no dependency on the SQL analytics endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirectLakeSource {
    /// The workspace id that holds the Lakehouse.
    pub workspace_id: String,
    /// The Lakehouse item id.
    pub lakehouse_id: String,
}

/// A model table bound to one Delta table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableSpec {
    /// The model name of the table.
    pub name: String,
    /// The name of the Delta table in the Lakehouse.
    pub entity_name: String,
    /// The Lakehouse schema of the Delta table, for schema-enabled Lakehouses (for example
    /// `dbo`). Absent for Lakehouses without schemas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_name: Option<String>,
    /// The columns, in order.
    pub columns: Vec<ColumnSpec>,
}

/// A model column bound to a Delta column. Its summarize-by is always `none`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ColumnSpec {
    /// The model name of the column.
    pub name: String,
    /// The name of the Delta column.
    pub source_column: String,
    /// The model data type.
    pub data_type: DataType,
    /// The format string, for example `#,0.00`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_string: Option<String>,
    /// Whether the column is hidden from report authors.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_hidden: bool,
    /// The model name of another column of the same table that this column sorts by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_by_column: Option<String>,
    /// The display folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_folder: Option<String>,
    /// The data category, for example `City` or `WebUrl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_category: Option<String>,
}

/// A model column data type, named as in TMDL.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DataType {
    /// Text.
    String,
    /// 64-bit signed integer.
    Int64,
    /// IEEE 754 double.
    Double,
    /// Fixed decimal number: four decimal places, stored as a scaled 64-bit integer.
    Decimal,
    /// Date and time, without time zone.
    DateTime,
    /// True or false.
    Boolean,
    /// Binary data. Not supported by Direct Lake; rejected by validation.
    Binary,
}

impl DataType {
    /// The TMDL keyword of the type.
    #[must_use]
    pub fn tmdl(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Int64 => "int64",
            Self::Double => "double",
            Self::Decimal => "decimal",
            Self::DateTime => "dateTime",
            Self::Boolean => "boolean",
            Self::Binary => "binary",
        }
    }
}

/// A relationship between two columns, filtering in one direction (from the `to` side to the
/// `from` side). Every relationship is active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RelationshipSpec {
    /// The table on the many side (for many-to-one).
    pub from_table: String,
    /// The column of `from_table`.
    pub from_column: String,
    /// The table on the one side (for many-to-one).
    pub to_table: String,
    /// The column of `to_table`.
    pub to_column: String,
    /// The cardinality.
    pub cardinality: Cardinality,
}

/// The cardinality of a relationship, read from the `from` side to the `to` side.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Cardinality {
    /// Many rows of `from` per row of `to`.
    ManyToOne,
    /// At most one row on each side.
    OneToOne,
    /// Many rows on both sides.
    ManyToMany,
}
