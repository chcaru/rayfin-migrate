use rfm_ir::SourceLocation;
use serde::Serialize;

use super::Disposition;
use crate::{List, Text};

/// Catalog read from the model selected by the report's local binding.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    /// Status of the model's required root parts, independent of the report.
    #[serde(flatten)]
    pub status: Disposition,
    /// Database identity and compatibility, when its part is selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<ModelDatabase>,
    /// Model identity and settings, when its part is selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<ModelDefinition>,
    /// Tables in declared reference order, followed by unlisted tables in ordinal name order.
    pub tables: List<ModelTable>,
    /// Relationships in ordinal name order.
    #[serde(skip_serializing_if = "List::is_empty")]
    pub relationships: List<ModelRelationship>,
    /// Declared model context, with bodies omitted.
    #[serde(skip_serializing_if = "List::is_empty")]
    pub context: List<ModelContext>,
}

/// Database metadata declared in `database.tmdl`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDatabase {
    /// Read status of the declaration.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared database name; a TMDL database need not have one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// Declared tabular compatibility level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compatibility_level: Option<u64>,
}

/// Model metadata declared in `model.tmdl`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDefinition {
    /// Read status of the declaration.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared model name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// Declared model culture, without a fallback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub culture: Option<Text>,
    /// Declared default storage mode, not an inferred partition mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<Text>,
    /// Authored table references in order.
    pub table_order: List<ModelTableRef>,
}

/// A table order entry from `ref table`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTableRef {
    /// Read status of the order entry.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared target, unescaped.
    pub name: Text,
}

/// A declared model table and its scoped field catalog.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTable {
    /// Read status of the table.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared table name, never inferred from the file name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// Declared visibility flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip)]
    pub(crate) calculation_group: bool,
    /// Columns in ordinal name order within the table.
    pub columns: List<ModelColumn>,
    /// Measures in ordinal name order within the table.
    pub measures: List<ModelMeasure>,
    /// Hierarchies in ordinal name order, with authored level order.
    #[serde(skip_serializing_if = "List::is_empty")]
    pub hierarchies: List<ModelHierarchy>,
    /// Partitions in ordinal name order, without sources.
    #[serde(skip_serializing_if = "List::is_empty")]
    pub partitions: List<ModelPartition>,
}

/// A declared model column.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelColumn {
    /// Read status of the column.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared name within its table.
    pub name: Text,
    /// Calculated-column DAX, retained without parsing or execution.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<Text>,
    /// Declared data type, not inferred.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_type: Option<Text>,
    /// Declared visibility flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip)]
    pub(crate) keep_unique_rows: bool,
    #[serde(skip)]
    pub(crate) field_parameter: bool,
    /// Declared data category.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_category: Option<Text>,
    /// Explicit default aggregation, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summarize_by: Option<Text>,
    /// Declared sort column name within the table.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_by_column: Option<Text>,
    /// Static format string, without interpretation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_string: Option<Text>,
}

/// A model measure, separate from measures in the report extension.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMeasure {
    /// Read status of the measure.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared name within its table.
    pub name: Text,
    /// DAX text, retained without parsing or execution.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<Text>,
    /// Declared data type, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_type: Option<Text>,
    /// Declared visibility flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Static format string, without interpretation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_string: Option<Text>,
    /// The producer cannot read a number format chosen by an expression.
    #[serde(skip)]
    pub(crate) has_dynamic_format: bool,
}

/// A named drill hierarchy within a table.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelHierarchy {
    /// Read status, including whether the declared levels can be used.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared hierarchy name.
    pub name: Text,
    /// Declared visibility flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Levels in declaration order.
    pub levels: List<ModelLevel>,
}

/// One level of a drill hierarchy.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelLevel {
    /// Read status of the level and its column binding.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared level name.
    pub name: Text,
    /// Declared column, qualified by its table if specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<ModelColumnRef>,
}

/// A column reference in the model topology.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelColumnRef {
    /// Explicit table qualifier, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Text>,
    /// Declared column name.
    pub column: Text,
    /// Source of the reference.
    pub position: SourceLocation,
}

/// A saved relationship, without inferred cardinality, direction or active state.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRelationship {
    /// Read status of the relationship and its endpoints.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared relationship name.
    pub name: Text,
    /// Source end of the relationship.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_column: Option<ModelColumnRef>,
    /// Target end of the relationship.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_column: Option<ModelColumnRef>,
    /// Explicit cardinality of the source end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_cardinality: Option<Text>,
    /// Explicit cardinality of the target end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_cardinality: Option<Text>,
    /// Explicit active flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// Explicit cross-filter direction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cross_filtering_behavior: Option<Text>,
}

/// Partition identity and explicitly declared storage mode.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPartition {
    /// Read status of the partition header.
    #[serde(flatten)]
    pub status: Disposition,
    /// Declared partition name.
    pub name: Text,
    /// Declared partition mode, without inheriting the model's mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Text>,
}

/// A header from a model context file, with no policy, source, or translation body.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelContext {
    /// Read status of the declaration.
    #[serde(flatten)]
    pub status: Disposition,
    /// The declaration's kind.
    pub kind: ModelContextKind,
    /// Declared object name.
    pub name: Text,
    /// Number of table filter declarations on a role, not their predicates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_filters: Option<u64>,
    #[serde(skip)]
    pub(crate) qna_only: bool,
}

/// Headers in separate model definition files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelContextKind {
    /// A declared role.
    Role,
    /// A declared culture.
    Culture,
    /// A declared perspective.
    Perspective,
    /// A named expression.
    Expression,
    /// A data source.
    DataSource,
}
