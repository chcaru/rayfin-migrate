//! Fields, calculations and their classification.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::calc::{Expr, LodKind};
use crate::workbook::{Aggregation, DataType, FieldType, Role};
use crate::{NodeId, Span};

/// A field of a data source: a physical column, a calculation, a group, a bin, a set, a
/// generated field or a parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    /// Stable id: `fld:<data source>/<name>`, where the name loses its outer brackets when it is
    /// a single bracketed identifier (`[Sales]` gives `fld:ds/Sales`) and is kept as written
    /// otherwise.
    pub id: NodeId,
    /// The data source name (`Parameters` for parameters).
    pub datasource: String,
    /// The name as Tableau writes it in references, with brackets.
    pub name: String,
    /// The display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// What kind of field this is.
    pub kind: FieldKind,
    /// The data type as Tableau declares it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datatype: Option<DataType>,
    /// The role as Tableau declares it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Continuous (`quantitative`) or discrete (`nominal`, `ordinal`), as declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_type: Option<FieldType>,
    /// The default aggregation, as declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregation: Option<Aggregation>,
    /// Hidden from the data pane.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The source IR node that declares the field (column, group, parameter or the connection
    /// holding the metadata record); absent for fields Tableau generates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<NodeId>,
    /// Declared only in a sheet's or action's dependency block, not by the data source: an
    /// ad-hoc calculation typed on a shelf, or a copy kept by a sheet. [`Field::source`] then
    /// names the declaring sheet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
    /// Fields this one is built from, sorted: for a calculation, its resolved references; for a
    /// bin, its base column and size parameter; for a group or set, the fields its definition
    /// names (members, condition, top-N count and expression).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<NodeId>,
    /// The calculation, for a calculated field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calc: Option<Calc>,
    /// The members, for a set whose saved definition is a list of members of one field; absent
    /// for every other set (a condition, a top N, a range, several fields) and every other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<SetDefinition>,
    /// The definition, for a group of members of one field or a numeric bin of one field;
    /// absent for every other kind, and for a bin of an expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouping: Option<Grouping>,
    /// Whether a visible worksheet reaches this field (see [`super::WorksheetSemantics`]).
    pub reachable: bool,
    /// The worksheets that reach this field, visible or not, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reached_by: Vec<NodeId>,
    /// The geographic role (`column@semantic-role`, for example `[State].[Name]`), for a column
    /// Tableau can place on a map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geographic_role: Option<String>,
    /// The members matched by hand to a place in "Edit Locations" (the column's
    /// `<semantic-values>`), from member to place, both unquoted.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub location_matches: BTreeMap<String, String>,
    /// The geographic field a custom territory is built from (`column@aggregate-role-from`, as
    /// written): each member of this field is a group of members of that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub territory_from: Option<String>,
    /// The member aliases that differ from their member, from the member as its text shows
    /// without an alias (a string unquoted, anything else as written, `%null%` for the null
    /// member) to the alias. Empty when the data source turns aliases off.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub aliases: BTreeMap<String, String>,
    /// For a filter action's generated field (`[Action (...)]`), the levels its definition
    /// filters on, in document order: each a field and the derivation of it that the level's
    /// name gives (`[qr:Date:ok]` is the quarter of `[Date]`; a plain name is the field as it
    /// is). Empty for every other field, and when a level does not resolve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<FieldLevel>,
}

/// A level of a filter action's generated field ([`Field::levels`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldLevel {
    /// The field.
    pub field: NodeId,
    /// What the level does to it.
    pub derivation: super::InstanceDerivation,
}

/// A set defined by a list of members of one field, as saved: a row is in the set when its value
/// of [`SetDefinition::level`] is selected by [`SetDefinition::mode`] and
/// [`SetDefinition::members`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetDefinition {
    /// The field whose members the set lists.
    pub level: NodeId,
    /// `include`: the members listed; `exclude`: every member but those listed; `all`: every
    /// member; `none`: no member.
    pub mode: super::MemberMode,
    /// The members, as written (string members keep their quotes, `%null%` is the null member),
    /// in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
}

/// A group or a numeric bin of one field, as saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Grouping {
    /// A group of members (`calculation class='categorical-bin'`).
    Group(GroupDefinition),
    /// A numeric bin (`calculation class='bin'`) of a field.
    Bin(BinDefinition),
}

/// A group of members of one field: a row's value is the value of the first group listing the
/// row's value of [`GroupDefinition::level`]; otherwise [`GroupDefinition::other`] when set
/// (Tableau's "Include Other"), else the row's own value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupDefinition {
    /// The field whose members are grouped.
    pub level: NodeId,
    /// The groups, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupMembers>,
    /// The value of every member no group lists (`default`), a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
}

/// One group of a [`GroupDefinition`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupMembers {
    /// The group's value, a Tableau literal.
    pub value: String,
    /// The members, as written (string members keep their quotes, `%null%` is the null member),
    /// in document order.
    pub members: Vec<String>,
}

/// A numeric bin of one field, as saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BinDefinition {
    /// The field binned (the `formula` when it names one field).
    pub level: NodeId,
    /// The bin size (`size`), a number as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// The parameter that sets the size (`size-parameter`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_parameter: Option<NodeId>,
    /// The origin (`peg`), a number as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peg: Option<String>,
}

/// What kind of field a [`Field`] is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum FieldKind {
    /// A column of the data, declared by a `<column>` element or only by the connection's
    /// metadata records.
    Physical,
    /// A calculated field (`calculation class='tableau'`).
    Calculated,
    /// A numeric bin (`calculation class='bin'`).
    Bin,
    /// A group of members (`calculation class='categorical-bin'`).
    Group,
    /// A set (a `<group>` built by a set dialog).
    Set,
    /// A combined field (a `<group>` crossing several fields).
    CombinedField,
    /// The group Tableau creates for a filter action.
    ActionFilter,
    /// A set of marks kept by "Keep only".
    Inclusions,
    /// A set of marks removed by "Exclude".
    Exclusions,
    /// Any other `<group>`.
    OtherGroup,
    /// A parameter.
    Parameter,
    /// `[:Measure Names]`.
    MeasureNames,
    /// `[Multiple Values]` or `[:Measure Values]`.
    MeasureValues,
    /// `[Latitude (generated)]`.
    GeneratedLatitude,
    /// `[Longitude (generated)]`.
    GeneratedLongitude,
    /// `[Geometry (generated)]`.
    GeneratedGeometry,
    /// The forecast indicator Tableau generates when a view shows a forecast (`Actual` or
    /// `Estimate`), named by an instance whose forecast column type is `forecast-indicator`.
    ForecastIndicator,
    /// The row count of a logical table (data type `table`), also known as "Number of Records".
    TableCount,
}

impl FieldKind {
    /// Whether Tableau generates the field rather than any declaration.
    #[must_use]
    pub const fn is_generated(self) -> bool {
        matches!(
            self,
            Self::MeasureNames
                | Self::MeasureValues
                | Self::GeneratedLatitude
                | Self::GeneratedLongitude
                | Self::GeneratedGeometry
        )
    }
}

/// A calculated field's formula, resolved and classified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Calc {
    /// The formula as written.
    pub formula: String,
    /// The syntax tree. Spans are byte offsets into [`Calc::formula`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<Expr>,
    /// Whether every part of the calculation could be resolved and classified.
    pub status: CalcStatus,
    /// Every reference node of the tree with what it resolves to, sorted by span. The tree is
    /// the shared [`Expr`] type; to find what a field or parameter node means, look up its span
    /// here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ResolvedReference>,
    /// The functions called, by canonical name, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<String>,
    /// Direct and transitive dependencies.
    pub dependencies: Dependencies,
    /// The calculation's level, computed through its dependencies. Absent when unresolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<CalcLevel>,
    /// Level-of-detail expressions in the calculation and everything it depends on.
    pub lod: LodSummary,
    /// What besides the data the result depends on, transitively.
    pub volatility: Volatility,
    /// The level of every expression node, sorted by span (outermost first on equal starts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_levels: Vec<NodeLevel>,
    /// The order-of-operations stage at which the calculation is evaluated. Absent when
    /// unresolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
}

/// Whether a calculation is usable.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum CalcStatus {
    /// Parsed, every reference and function resolved, levels consistent.
    Resolved,
    /// Something failed (syntax, a reference, a function, a cycle, or a dependency that is not
    /// resolved); a diagnostic says what. Nothing is guessed.
    Unresolved,
    /// Every reference and function resolved, but Tableau would reject the formula: it mixes
    /// aggregate and non-aggregate operands, nests aggregates, or gives a table calculation a
    /// row-level argument. A diagnostic says where. No level or stage is assigned.
    Invalid,
}

/// One reference node of a calculation and its target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedReference {
    /// The span of the reference node in the formula.
    pub span: Span,
    /// The reference as written.
    pub raw: String,
    /// How it is written.
    pub form: ReferenceForm,
    /// The field or parameter it names; absent when it does not resolve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NodeId>,
    /// Resolved through a field's caption rather than its name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_caption: bool,
}

/// How a reference is written.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ReferenceForm {
    /// `[Name]`.
    Bracketed,
    /// A bare identifier.
    Bare,
    /// `[Data source].[Name]`.
    Qualified,
    /// `[Parameters].[Name]`.
    Parameter,
}

/// Direct and transitive dependencies of a calculation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dependencies {
    /// What the formula names itself.
    pub direct: DependencySet,
    /// Everything reached through calculations, groups, sets and bins, the direct ones
    /// included.
    pub transitive: DependencySet,
}

/// A set of field ids, split by kind. Each list is sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DependencySet {
    /// Fields that are neither calculations nor parameters.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<NodeId>,
    /// Calculated fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calcs: Vec<NodeId>,
    /// Parameters.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<NodeId>,
}

/// The level of a calculation as a whole.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum CalcLevel {
    /// One value per row (constants included); a level-of-detail expression's result is
    /// row-level.
    RowLevel,
    /// An aggregate, with no level-of-detail expression in its closure.
    Aggregate,
    /// An aggregate with a level-of-detail expression somewhere in its closure.
    AggregateWithLod,
    /// A table calculation: computed over the aggregated result.
    TableCalc,
}

/// The level of one expression node.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ExprLevel {
    /// Independent of the rows: literals, parameters and expressions of them.
    Constant,
    /// Per row.
    Row,
    /// Per group of rows.
    Aggregate,
    /// Over the aggregated result.
    TableCalc,
}

/// The level of one expression node, by its span.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeLevel {
    /// The node's span.
    pub span: Span,
    /// The node's level; absent when the node mixes levels Tableau would reject, or contains such
    /// a node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<ExprLevel>,
}

/// Level-of-detail expressions in a calculation's closure.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LodSummary {
    /// Whether the formula or anything it depends on contains a level-of-detail expression.
    pub in_closure: bool,
    /// Whether the formula itself contains one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    /// The kinds that occur in the closure, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<LodKind>,
    /// The deepest nesting of level-of-detail expressions, counting through referenced
    /// calculations: 0 for none, 1 for one, 2 when one sits inside another.
    pub depth: u32,
}

/// What besides the data a calculation's result depends on. The flags are independent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Volatility {
    /// Parameters, transitively, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<NodeId>,
    /// Depends on the clock (`TODAY`, `NOW`, …).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clock: bool,
    /// Depends on the viewer (`USERNAME`, `ISMEMBEROF`, …).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub user: bool,
}

impl Volatility {
    /// Whether the data alone determines the result.
    #[must_use]
    pub fn is_static(&self) -> bool {
        self.parameters.is_empty() && !self.clock && !self.user
    }
}

/// A step of Tableau's order of operations. The derived order is the evaluation order; the
/// numbered steps are those of the order-of-operations table in the architecture document.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    /// Row-level calculation: evaluated per row, wherever the row is used.
    Row,
    /// 1: extract and data source filters.
    DataSourceFilter,
    /// 2: context filters.
    ContextFilter,
    /// 3: FIXED level-of-detail expressions, top-N and conditional filters.
    FixedAndTopN,
    /// 4: dimension filters, including filter actions and filter controls.
    DimensionFilter,
    /// 5: INCLUDE and EXCLUDE level-of-detail expressions.
    IncludeExclude,
    /// Aggregation to the view's grain (between steps 5 and 6).
    Aggregate,
    /// 6: measure filters.
    MeasureFilter,
    /// 7: table calculations.
    TableCalc,
    /// 8: table-calculation filters.
    TableCalcFilter,
}

impl Stage {
    /// The step number in the order-of-operations table, for numbered steps.
    #[must_use]
    pub const fn number(self) -> Option<u8> {
        match self {
            Self::Row | Self::Aggregate => None,
            Self::DataSourceFilter => Some(1),
            Self::ContextFilter => Some(2),
            Self::FixedAndTopN => Some(3),
            Self::DimensionFilter => Some(4),
            Self::IncludeExclude => Some(5),
            Self::MeasureFilter => Some(6),
            Self::TableCalc => Some(7),
            Self::TableCalcFilter => Some(8),
        }
    }
}
