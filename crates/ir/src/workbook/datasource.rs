//! Data sources: connections, relations, columns, calculations, groups and hierarchies.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::style::StyleRule;
use super::worksheet::{Filter, Sort};
use super::{
    Aggregation, CalculationClass, ConnectionClass, DataType, Derivation, FieldRef, FieldType,
    GenericElement, JoinType, KeyValue, OrderingType, ParamDomainType, Pivot, RelationType, Role,
    SortDirection, TableCalcType,
};
use crate::{NodeId, SourceLocation};

/// A data source (`<datasource>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataSource {
    /// Node id (`ds:<name>`).
    pub id: NodeId,
    /// The `<datasource>` element.
    pub location: SourceLocation,
    /// Internal name (`name`), for example `federated.0a1b2c`; fields refer to it.
    pub name: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Whether this is the `Parameters` pseudo data source. Its columns are moved to
    /// [`Workbook::parameters`](super::Workbook::parameters) and [`DataSource::columns`] is
    /// empty.
    pub is_parameters: bool,
    /// Data source format version (`version`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Whether the data source is embedded in the workbook (`inline`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<bool>,
    /// `hasconnection`: `false` for a data source without a live connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_connection: Option<bool>,
    /// The connection (`<connection>`), absent for the `Parameters` data source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<Connection>,
    /// The logical layer (`<object-graph>`): logical tables and their relationships.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_graph: Option<ObjectGraph>,
    /// The extract (`<extract>`), when the data source has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract: Option<Extract>,
    /// Data source filters, in document order.
    pub filters: Vec<Filter>,
    /// Columns, in document order. Includes calculated fields, bins and groups
    /// (`calculation` present) and Tableau-generated fields.
    pub columns: Vec<Column>,
    /// Column instances defined on the data source (for example, the quick table
    /// calculations a calculated field refers to).
    pub column_instances: Vec<ColumnInstance>,
    /// Groups, sets and combined fields (`<group>`).
    pub groups: Vec<Group>,
    /// Hierarchies (`<drill-paths>`).
    pub drill_paths: Vec<DrillPath>,
    /// Folders of the data pane (`<folders-common>`).
    pub folders: Vec<Folder>,
    /// Whether member aliases are enabled (`aliases@enabled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases_enabled: Option<bool>,
    /// First day of the week (`date-options@start-of-week`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_of_week: Option<String>,
    /// First month of the fiscal year (`date-options@fiscal-year-start`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fiscal_year_start: Option<String>,
    /// Geographic role defaults (`semantic-values/semantic-value`), in document order.
    pub semantic_values: Vec<KeyValue>,
    /// Default sort orders of fields (`default-sorts`).
    pub default_sorts: Vec<Sort>,
    /// Order of fields in the data pane (`field-sort-info`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_sort: Option<FieldSortInfo>,
    /// Data source style rules: default colors, shapes and formats of fields.
    pub style: Vec<StyleRule>,
    /// Fields of other data sources this one uses (`datasource-dependencies`), typically
    /// parameters referred to by calculations.
    pub dependencies: Vec<Dependency>,
}

/// A connection (`<connection>`). Credentials are never read: `username`, `password` and
/// similar attributes are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    /// Node id (`conn:<ds>/connection[/<named connection>]`).
    pub id: NodeId,
    /// The `<connection>` element.
    pub location: SourceLocation,
    /// Connector class (`class`).
    pub class: ConnectionClass,
    /// Server host (`server`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Server port (`port`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Database, or the file of a file-based connector (`dbname`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dbname: Option<String>,
    /// Schema (`schema`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Table (`tablename`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tablename: Option<String>,
    /// Directory of a file-based connector (`directory`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    /// File name of a file-based connector (`filename`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// Warehouse (`warehouse`), for cloud warehouses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warehouse: Option<String>,
    /// Named connections of a federated connection, in document order.
    pub named_connections: Vec<NamedConnection>,
    /// The physical layer: the top-level relations of the connection, in document order
    /// (usually one, possibly a join or union tree).
    pub relations: Vec<Relation>,
    /// Column mapping (`cols/map`): field name to qualified remote column.
    pub column_map: Vec<KeyValue>,
    /// Metadata records (`metadata-records/metadata-record`), in document order.
    pub metadata_records: Vec<MetadataRecord>,
}

/// A named connection inside a federated connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NamedConnection {
    /// Name (`name`) that relations refer to in their `connection` attribute.
    pub name: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// The connection.
    pub connection: Connection,
}

/// A relation of the physical layer (`<relation>`): a table, custom SQL, a join or a union.
/// A value object: its location is covered by its connection or logical object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    /// Relation type (`type`).
    #[serde(rename = "type")]
    pub kind: RelationType,
    /// Name (`name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Named connection the relation reads from (`connection`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    /// Qualified table (`table`), for example `[dbo].[Orders]` or `[Sheet1$]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// Join type (`join`), for joins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<JoinType>,
    /// Custom SQL text, verbatim, for `text` relations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql: Option<String>,
    /// Join clauses, in document order.
    pub clauses: Vec<JoinClause>,
    /// The column layout of a text or Excel file (`columns`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<RelationColumns>,
    /// Child relations (the sides of a join, the members of a union), in document order.
    pub children: Vec<Relation>,
}

/// A join clause (`<clause>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JoinClause {
    /// Clause type (`type`), for example `join`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<Expression>,
}

/// An expression tree in Tableau's relational XML (`<expression op='...'>`): an operator with
/// operands, or a leaf whose `op` is a field such as `[Orders].[Region]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Expression {
    /// Operator or leaf operand (`op`), verbatim.
    pub op: String,
    /// Operands, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operands: Vec<Expression>,
}

/// The column layout of a file relation (`<columns>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RelationColumns {
    /// File format settings (`header`, `separator`, `character-set`, `locale`, `gridOrigin`,
    /// `outcome`), by attribute name. Generic.
    pub settings: BTreeMap<String, String>,
    /// The columns, in document order.
    pub columns: Vec<RelationColumn>,
}

/// A column of a file relation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RelationColumn {
    /// Column name (`name`).
    pub name: String,
    /// Data type (`datatype`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datatype: Option<DataType>,
    /// Position in the file (`ordinal`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordinal: Option<String>,
    /// Date parse format (`date-parse-format`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_parse_format: Option<String>,
}

/// A metadata record (`<metadata-record>`): what the connection reports about a remote column.
/// Generic: leaf children are kept as a map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MetadataRecord {
    /// Record class (`class`), for example `column` or `capability`.
    pub class: String,
    /// Children without attributes or children, by tag, with their text (for example
    /// `remote-name`, `local-name`, `parent-name`, `local-type`, `aggregation`).
    pub values: BTreeMap<String, String>,
    /// Other children (`collation`, `attributes` and the like), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<GenericElement>,
}

/// The logical layer of a data source (`<object-graph>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObjectGraph {
    /// Logical tables, in document order.
    pub objects: Vec<LogicalObject>,
    /// Relationships between logical tables, in document order.
    pub relationships: Vec<Relationship>,
}

/// A logical table (`<object>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogicalObject {
    /// Node id (`obj:<ds>/<object id>`).
    pub id: NodeId,
    /// The `<object>` element.
    pub location: SourceLocation,
    /// Object id (`id`), which relationships and `__tableau_internal_object_id__` fields
    /// refer to.
    pub object_id: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Physical definitions by context (`properties`), in document order.
    pub properties: Vec<ObjectProperties>,
}

/// The physical definition of a logical table in one context (`<properties>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObjectProperties {
    /// Context (`context`): empty for the live connection, `extract` for the extract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The relation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<Relation>,
}

/// A relationship between two logical tables (`<relationship>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Relationship {
    /// The matching condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<Expression>,
    /// Object id of the first table (`first-end-point@object-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
    /// Object id of the second table (`second-end-point@object-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<String>,
    /// Settings outside the default relationship and end point shape, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<RelationshipSetting>,
}

/// A relationship or end point attribute, or an extra child element.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RelationshipSetting {
    /// The element the attribute is on, or the extra child's name.
    pub element: String,
    /// The attribute's qualified name, if this is an attribute setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
    /// The attribute's value as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// An extract (`<extract>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Extract {
    /// Node id (`extract:<ds>`).
    pub id: NodeId,
    /// The `<extract>` element.
    pub location: SourceLocation,
    /// Whether the extract is in use (`enabled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Row limit (`count`, `-1` for all) and its unit (`units`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<String>,
    /// Unit of [`Extract::count`] (`units`), for example `records`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    /// Logical object the extract is for (`object-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// `user-specific`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_specific: Option<bool>,
    /// The extract's own connection (normally `hyper`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<Connection>,
    /// Extract filters, in document order.
    pub filters: Vec<Filter>,
}

/// A column (`<column>`), in a data source or in a dependency block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    /// Node id (`col:<owner>/<name>`).
    pub id: NodeId,
    /// The `<column>` element.
    pub location: SourceLocation,
    /// Name (`name`), with brackets, for example `[Sales]` or `[Calculation_123]`.
    pub name: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Data type (`datatype`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datatype: Option<DataType>,
    /// Whether the user changed the data type (`datatype-customized`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datatype_customized: Option<bool>,
    /// Role (`role`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Measurement type (`type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_type: Option<FieldType>,
    /// Default aggregation (`aggregation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregation: Option<Aggregation>,
    /// Where an aggregate's role comes from (`aggregate-role-from`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate_role_from: Option<String>,
    /// Semantic (geographic) role (`semantic-role`), for example `[State].[Name]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_role: Option<String>,
    /// Whether the field is hidden (`hidden`).
    pub hidden: bool,
    /// Default number or date format (`default-format`), verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_format: Option<String>,
    /// Display alias of the current value (`alias`), for parameter columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Current value (`value`) as a Tableau literal, for parameter columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Domain type (`param-domain-type`), for parameter columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param_domain_type: Option<ParamDomainType>,
    /// First month of the fiscal year of a date field (`fiscal-year-start`, the field's
    /// Default Properties > Fiscal Year Start), as written, when the field sets its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fiscal_year_start: Option<String>,
    /// The truncation of a custom date (`user:agg-type` on a column built by the date-bin
    /// builder, `user:ui-builder='date-bin-builder'`), such as `Week-Trunc`: Tableau shows the
    /// field's values as it shows that truncation. Also kept, verbatim, in [`Column::user`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_bin: Option<Derivation>,
    /// Tableau UI hints in the `user:` namespace (`user:auto-column`, `user:base-field` and
    /// so on), by local name. Generic.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub user: BTreeMap<String, String>,
    /// Member aliases (`aliases/alias`), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<KeyValue>,
    /// The calculation, for calculated fields, bins and groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calculation: Option<Calculation>,
    /// List members (`members/member`), for list parameters.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    /// Range (`range`), for range parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<ValueRange>,
    /// How the view's totals aggregate the field (`visual-totals`: `Sum`, `Avg`, …), as
    /// written; absent for automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_totals: Option<String>,
    /// Members matched by hand to a place in "Edit Locations" (`semantic-values/semantic-value`:
    /// the member as a Tableau literal in `key`, the place in `value`), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub semantic_values: Vec<KeyValue>,
    /// For a parameter column, the field whose values its list (or bounds its range) are
    /// read from when the workbook opens (`source-field`, Tableau's "When workbook opens"
    /// option); the document then holds no members (no bounds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_field: Option<FieldRef>,
    /// For a parameter column, the field whose value it takes when the workbook opens
    /// (`default-value-field`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value_field: Option<FieldRef>,
}

impl Column {
    /// The formula of a calculated field (`class='tableau'`), when there is one.
    #[must_use]
    pub fn formula(&self) -> Option<&str> {
        self.calculation
            .as_ref()
            .filter(|calculation| calculation.class == CalculationClass::Tableau)
            .and_then(|calculation| calculation.formula.as_deref())
    }
}

/// A calculation (`<calculation>`): a formula, a bin or a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Calculation {
    /// Class (`class`).
    pub class: CalculationClass,
    /// The formula exactly as written (`formula`), for `tableau` calculations. Not parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    /// Source column (`column`) of a bin or group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// Bin size (`size`), for numeric bins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// Parameter that sets the bin size (`size-parameter`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_parameter: Option<String>,
    /// Bin origin (`peg`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peg: Option<String>,
    /// Decimals (`decimals`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<String>,
    /// `new-bin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_bin: Option<bool>,
    /// Members of a categorical bin (`bin`), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bins: Vec<CategoricalBin>,
    /// The value of a categorical bin for members no `bin` lists (`default`), a Tableau
    /// literal: Tableau's "Include Other". Absent, such a member keeps its own value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Addressing of a table calculation used in the formula (`table-calc@ordering-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_calc: Option<OrderingType>,
}

/// A group of members in a categorical bin (`<bin>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CategoricalBin {
    /// Group value (`value`), a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Name shown for the group (`default-name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_name: Option<String>,
    /// Members (`value` children), Tableau literals in document order.
    pub members: Vec<String>,
}

/// A list member of a parameter (`<member>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// Value (`value`), a Tableau literal.
    pub value: String,
    /// Display alias (`alias`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

/// The range of a range parameter (`<range>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ValueRange {
    /// Minimum (`min`), a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    /// Maximum (`max`), a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    /// Step size (`granularity`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granularity: Option<String>,
}

/// A column instance (`<column-instance>`): a field as used on a shelf, with a derivation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInstance {
    /// Node id (`ci:<owner>/<name>`).
    pub id: NodeId,
    /// The `<column-instance>` element.
    pub location: SourceLocation,
    /// Name (`name`), with brackets, for example `[sum:Sales:qk]`.
    pub name: String,
    /// Base column (`column`), with brackets.
    pub column: String,
    /// Derivation (`derivation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derivation: Option<Derivation>,
    /// Pivot (`pivot`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<Pivot>,
    /// Measurement type (`type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_type: Option<FieldType>,
    /// Forecast base column (`forecast-column-base`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast_column_base: Option<String>,
    /// Forecast column type (`forecast-column-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast_column_type: Option<String>,
    /// Table calculation settings (`table-calc`), in document order. A quick table
    /// calculation has one; a calculated field with nested table calculations has one per
    /// nested calculation, each naming it in [`TableCalc::field`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub table_calcs: Vec<TableCalc>,
    /// How the view's totals aggregate the instance (`visual-totals`), as written; absent for
    /// automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_totals: Option<String>,
}

/// Table calculation settings (`<table-calc>`).
///
/// Partitioning fields are not written by Tableau: they are the view's fields that are not
/// addressing fields, which a later stage derives. Restart-every and level settings are not
/// modelled (no instance in the sample corpus); if present they are reported as unhandled
/// attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TableCalc {
    /// The nested calculation these settings apply to (`field`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldRef>,
    /// Quick table calculation type (`type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calc_type: Option<TableCalcType>,
    /// Addressing (`ordering-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordering_type: Option<OrderingType>,
    /// Field of a "relative to" or ordering setting (`ordering-field`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordering_field: Option<FieldRef>,
    /// Aggregation (`aggregation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregation: Option<String>,
    /// Addressing fields (`order@field`), in order, when [`TableCalc::ordering_type`] is
    /// `Field`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addressing: Vec<FieldRef>,
    /// Custom sort (`sort`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<TableCalcSort>,
    /// The options of a quick table calculation, as written.
    #[serde(default, skip_serializing_if = "QuickOptions::is_empty")]
    pub options: QuickOptions,
}

/// The options of a quick table calculation (`table-calc` attributes and children), as
/// written; the planner reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuickOptions {
    /// What a difference is computed from (`diff-options`, e.g. `Relative`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// The offsets of a relative difference (`address/value`, e.g. `-1` for the previous
    /// mark).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub address: Vec<String>,
    /// The level a difference is computed at (`level-address`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level_address: Option<FieldRef>,
    /// The kind and direction of a rank (`rank-options`, e.g. `Competition,Descending`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<String>,
    /// The first row of a moving calculation, relative to the current one (`from`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The last row of a moving calculation (`to`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The options of a moving calculation (`window-options`, e.g. `IncludeCurrent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
}

impl QuickOptions {
    /// Whether no option is written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The custom sort of a table calculation (`<sort>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TableCalcSort {
    /// Direction (`direction`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<SortDirection>,
    /// Field sorted by (`using`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<FieldRef>,
}

/// A group, set or combined field (`<group>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    /// Node id (`group:<owner>/<name>`).
    pub id: NodeId,
    /// The `<group>` element.
    pub location: SourceLocation,
    /// Name (`name`), with brackets.
    pub name: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// What the group is, derived from its UI hints and shape (see [`GroupKind`]).
    pub kind: GroupKind,
    /// Whether the group is hidden (`hidden`).
    pub hidden: bool,
    /// `name-style`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_style: Option<String>,
    /// Tableau UI hints in the `user:` namespace, by local name. Generic.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub user: BTreeMap<String, String>,
    /// The membership definition (the root `groupfilter`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<super::worksheet::GroupFilter>,
}

/// What a `<group>` is. Derived, in order: `user:ui-builder='filter-group'` is a set;
/// `user:auto-column='sheet_link'` holds the selection of a filter action;
/// `user:auto-column` `include` or `exclude` holds members kept or excluded from the view;
/// a root `crossjoin` is a combined field; anything else is [`GroupKind::Other`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum GroupKind {
    /// A set.
    Set,
    /// The selection of a filter action.
    ActionFilter,
    /// "Keep only" members.
    Inclusions,
    /// "Exclude" members.
    Exclusions,
    /// A combined field.
    CombinedField,
    /// Not recognized.
    Other,
}

/// A hierarchy (`<drill-path>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DrillPath {
    /// Node id (`drill:<ds>/<name>`).
    pub id: NodeId,
    /// The `<drill-path>` element.
    pub location: SourceLocation,
    /// Name (`name`).
    pub name: String,
    /// Levels, top first: field names with brackets.
    pub fields: Vec<String>,
}

/// A folder of the data pane (`<folder>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    /// Name (`name`).
    pub name: String,
    /// Items, in document order.
    pub items: Vec<FolderItem>,
    /// Sub-folders, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<Folder>,
}

/// An item of a folder (`<folder-item>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FolderItem {
    /// Field name (`name`), with brackets.
    pub name: String,
    /// Item type (`type`), for example `field`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// The data pane order of fields (`<field-sort-info>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldSortInfo {
    /// Order type (`field-sort-order-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_type: Option<String>,
    /// Fields in order (`field-sort-custom-order@field`), names without brackets.
    pub fields: Vec<String>,
}

/// The fields of one data source that a sheet, dashboard, data source or action uses
/// (`<datasource-dependencies>`). Columns here are copies of the data source's columns (with
/// formulas), plus the column instances the owner uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dependency {
    /// Node id (`dep:<owner>/<datasource>`).
    pub id: NodeId,
    /// The `<datasource-dependencies>` element.
    pub location: SourceLocation,
    /// Data source name (`datasource`).
    pub datasource: String,
    /// Columns, in document order.
    pub columns: Vec<Column>,
    /// Column instances, in document order.
    pub column_instances: Vec<ColumnInstance>,
    /// Groups, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    /// Style rules local to the dependency (field color maps).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub style: Vec<StyleRule>,
}

/// A data source a sheet uses (`<datasources>/<datasource>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataSourceUse {
    /// Data source name (`name`).
    pub name: String,
    /// Display name (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}
