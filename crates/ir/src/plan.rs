//! The data plan: the physical design of each data source and the query plan of each worksheet.
//!
//! The planner (`rfm-plan`) derives this from the semantic IR ([`crate::semantic`]) and the
//! names of the staged Delta tables. It has two parts:
//!
//! - A [`PhysicalDesign`] per data source: the model tables and their columns, each either a
//!   copy of a staged column or a derived column defined by an engine-neutral, typed
//!   expression ([`TypedExpr`]) over staged columns. Derived columns hold every value the data
//!   alone determines and the report uses (date parts, static row-level calculations, static
//!   FIXED level-of-detail values), so that queries group and aggregate physical columns.
//! - A [`WorksheetPlan`] per visible worksheet: either a [`QueryPlan`] (group-by columns,
//!   filters by stage, level-of-detail values, measures, table calculations, the row-existence
//!   rule and the result columns mapped to Tableau's column instances), or the typed reasons
//!   why the worksheet cannot be planned yet ([`Blocker`]).
//!
//! Emitters turn the plan into Spark SQL (derived columns) and DAX (queries); the plan itself
//! names no engine.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::calc::LodKind;
use crate::semantic::{AggregateFunction, DatePart, HighlighterInfo, Stage};
use crate::{DiagnosticCode, NodeId};

/// The data plan of one workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataPlan {
    /// The id of the source workbook.
    pub workbook: NodeId,
    /// The physical design of each data source a planned worksheet uses, or whose staged
    /// columns the finishing columns copy, in the order of the semantic IR's data sources.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub designs: Vec<PhysicalDesign>,
    /// The inputs the worksheets' query modules read, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<PlanInput>,
    /// One plan per visible worksheet, sorted by worksheet id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worksheets: Vec<WorksheetPlan>,
    /// Queries that each answer several worksheets of one dashboard, by dashboard id; within a
    /// dashboard, merged queries before shared copies of one query, each by first member. Every
    /// member keeps its own query in [`DataPlan::worksheets`]; the fused query gives it exactly
    /// the rows its own query gives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fused: Vec<FusedQuery>,
    /// What the app sends for each dashboard, by dashboard id: its queries as statements of as
    /// few `executeDaxQueries` requests as their definitions allow (`docs/spikes/fusion.md`,
    /// "Requests"). Every statement keeps its own query; the request gives it exactly the rows
    /// its own query gives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<DashboardRequests>,
    /// The on-select filter actions whose selection the plan does not apply to some planned
    /// target, by action id: on each such target a selection is a state its module leaves
    /// unserved by name (`unservedAction:<reason>`), never one in which the target is left as
    /// it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unserved_actions: Vec<UnservedAction>,
    /// The on-select filter actions that set a query input, by action id ([`ActionPlan`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionPlan>,
    /// Highlight actions, sorted by action id. They do not set query inputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<HighlightPlan>,
    /// The workbook's highlighter cards, as the semantic model records them; not planned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlighters: Vec<HighlighterInfo>,
}

/// A highlight action and its sources and targets, independent of the workbook's queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlightPlan {
    /// The action's id.
    pub id: NodeId,
    /// The action's caption, as the workbook shows it.
    pub caption: String,
    /// The action's fields, in caption order.
    pub fields: Vec<NodeId>,
    /// Planned sources, sorted by worksheet.
    pub sources: Vec<SelectionSource>,
    /// Planned targets, sorted by worksheet.
    pub targets: Vec<HighlightTarget>,
    /// Why the action, or a part of it, is not wired; empty when all of it is.
    pub refused: Vec<HighlightRefusal>,
}

/// A planned target worksheet of a highlight action, pane by pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlightTarget {
    /// The worksheet.
    pub worksheet: NodeId,
    /// Each drawn pane and what it carries of the action's fields in the target's result.
    pub grains: Vec<SourceGrain>,
}

/// Why a highlight action or one of its targets is not wired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HighlightRefusal {
    /// The construct that is not wired: `activationHover`, `activationMenu` (also for an
    /// action with no activation type written), `activationUnknown`, `highlightAllFields`,
    /// `highlightField` or `highlightTarget`.
    pub construct: String,
    /// The affected worksheet, absent when the refusal is for the action itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<NodeId>,
    /// The reason in words.
    pub reason: String,
}

/// An on-select filter action whose selection the plan does not apply to some of its planned
/// targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnservedAction {
    /// The action.
    pub action: NodeId,
    /// The action's caption, as the workbook shows it.
    pub caption: String,
    /// The worksheets a viewer selects marks on, sorted.
    pub sources: Vec<NodeId>,
    /// The planned targets the selection is not applied to, sorted. Each reads the input
    /// `action:unserved:<target path>/<action path>`, whose state is `all` while nothing is
    /// selected and any other state when marks are.
    pub targets: Vec<NodeId>,
    /// Why.
    pub reason: UnservedActionReason,
    /// The reason in words, with what it is about.
    pub detail: String,
}

/// What a person can do about a construct the tool does not migrate, as the user guide to
/// blockers (`docs/user/blockers.md`) marks it. A construct may carry several.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Remedy {
    /// Give the tool something: an option, or data it lacks.
    Input,
    /// Write it in the generated app.
    ByHand,
    /// The tool may cover it later.
    Wait,
    /// Not migrated today, and no change to the planner alone would migrate it.
    NotSupported,
    /// What to do is not established: report it.
    Ask,
}

impl Remedy {
    /// The mark the user guide shows for it, for example `by hand`.
    #[must_use]
    pub const fn mark(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::ByHand => "by hand",
            Self::Wait => "wait",
            Self::NotSupported => "not supported",
            Self::Ask => "ask",
        }
    }
}

/// Why the plan does not apply an action's selection to a target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum UnservedActionReason {
    /// The action has several sources whose dimensions differ.
    SourcesDiffer,
    /// An action on all fields whose source shows a date part of a column as a dimension.
    DatePart,
    /// An action on all fields whose source shows a truncated date as a dimension.
    DateTrunc,
    /// An action on all fields whose source shows another derivation of a field as a
    /// dimension.
    Derivation,
    /// The action filters on no field: its source has no dimension, or a mapping does not
    /// resolve.
    NoField,
    /// A field the action filters on has no scalar type (generated geometry, a set).
    NoScalarType,
    /// A field the action filters on is not in the target's data sources.
    DifferentSource,
    /// The target's filter for the action is also set by something else (a parameter, a
    /// control, the clock, another action) or at a stage an action input does not take.
    TargetFilter,
    /// The action excludes all values on clearing and the target saved no filter for it.
    Clearing,
    /// The plan has no input for the action on the target for none of the reasons above.
    Unread,
}

impl UnservedActionReason {
    /// The reason as serialized, for example `datePart`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourcesDiffer => "sourcesDiffer",
            Self::DatePart => "datePart",
            Self::DateTrunc => "dateTrunc",
            Self::Derivation => "derivation",
            Self::NoField => "noField",
            Self::NoScalarType => "noScalarType",
            Self::DifferentSource => "differentSource",
            Self::TargetFilter => "targetFilter",
            Self::Clearing => "clearing",
            Self::Unread => "unread",
        }
    }
}

/// An on-select filter action that sets a query input: which marks a viewer selects it on,
/// what each pane of its sources carries of the fields it filters on, and the inputs it sets
/// (`docs/spikes/filters.md`, tenth pass, "The action record"). Whoever turns a selection into
/// states reads it: a mark's tuple is the values of its pane's [`SourceGrain::columns`] in the
/// action's field order; a mark from a pane that does not carry a field
/// ([`SourceGrain::absent`]) is the state `fieldAbsent`, unserved by name
/// (`selectionFieldAbsent`), which is not a null value (`hasNull`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActionPlan {
    /// The action.
    pub id: NodeId,
    /// The action's caption, as the workbook shows it.
    pub caption: String,
    /// The planned worksheets a viewer selects marks on, sorted by worksheet. A source with no
    /// query is not listed: it draws no mark to select.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SelectionSource>,
    /// The inputs it sets, sorted by input.
    pub writes: Vec<ActionWrite>,
}

/// A planned source worksheet of an action, pane by pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SelectionSource {
    /// The worksheet.
    pub worksheet: NodeId,
    /// One per pane Tableau draws marks on, in the pane's order (with several panes, every one
    /// but the first, the marks card for all panes); empty when the plan has no fields for the
    /// action ([`DataPlan::unserved_actions`] says why), so no field is read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grains: Vec<SourceGrain>,
}

/// What one pane of a source carries of the fields an action filters on: every one, each as a
/// result column (`columns`), or not every one (`absent`, and no `columns`). A pane carries a
/// field when one of its dimensions is the field as it is, with no derivation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceGrain {
    /// The pane, as [`crate::semantic::PaneGrain::pane`] numbers it.
    pub pane: usize,
    /// The action's fields in the action's order, each as the source's result column that
    /// carries it; empty when a field is absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<SourceColumn>,
    /// The action's fields the pane does not carry, in the action's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent: Vec<NodeId>,
    /// The pane has no dimension at all (a layer drawing one mark of a constant, such as a
    /// donut's hole): selecting its mark filters nothing in Tableau.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_dimension: bool,
}

/// A field an action filters on, as a source's result column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceColumn {
    /// The field.
    pub field: NodeId,
    /// The result column of the source's query that carries it ([`ResultColumn::name`]).
    pub column: String,
    /// The type of its values.
    pub value_type: ScalarType,
}

/// A filter input an action sets on one target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActionWrite {
    /// The [`PlanInput::Filter`] id: `action:<filter id>`, or `action:unserved:<target
    /// path>/<action path>` for a target the plan does not apply the selection to.
    pub input: String,
    /// The target worksheet.
    pub target: NodeId,
    /// The target's fields the input filters on, in tuple order, matched by position with a
    /// grain's `columns`; empty for an unserved target.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<NodeId>,
    /// The sources whose selection sets the input, for an action whose sources show different
    /// fields (rule A6): a selection on another source returns the input to its clearing
    /// state. Empty when every source's selection sets it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<NodeId>,
    /// The input's state when no mark is selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearing: Option<crate::semantic::ActionClearing>,
}

/// The requests of one dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardRequests {
    /// The dashboard.
    pub dashboard: NodeId,
    /// Its requests, at least one; together they issue every query of the dashboard's planned
    /// worksheets once.
    pub requests: Vec<RequestPlan>,
}

/// One request: several queries sent together, each a statement (`EVALUATE`) of one text, the
/// answer split by statement. In a state, each issuer contributes the statements its module
/// has there, in issuer order, and the request's text is those statements' texts combined
/// (one `DEFINE` of their measures, each statement's variables its own).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestPlan {
    /// The name of the request, unique in the plan (`request-1`, …).
    pub name: String,
    /// What issues its statements, in order: those that can raise an error at query time last.
    pub issuers: Vec<RequestIssuer>,
}

/// What contributes statements to a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum RequestIssuer {
    /// A fused query ([`FusedQuery::name`]): its query in a state it fuses, and each served
    /// member's own query in a state it does not.
    Fused {
        /// The fused query.
        fused: String,
        /// Some statement it contributes can raise an error at query time (a runtime guard).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        may_raise: bool,
    },
    /// A worksheet's own query, in every state its module serves.
    Worksheet {
        /// The worksheet.
        worksheet: NodeId,
        /// Its query can raise an error at query time (a runtime guard).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        may_raise: bool,
    },
    /// A total of a worksheet ([`TotalPlan`]): its query, in every state its module serves.
    /// Never raises: a total whose worksheet query has a guard is left out.
    Total {
        /// The worksheet.
        worksheet: NodeId,
        /// Which of its totals.
        total: TotalKind,
    },
}

impl RequestIssuer {
    /// Whether a statement it contributes can raise an error at query time.
    #[must_use]
    pub fn may_raise(&self) -> bool {
        match self {
            Self::Fused { may_raise, .. } | Self::Worksheet { may_raise, .. } => *may_raise,
            Self::Total { .. } => false,
        }
    }
}

/// One query that answers several worksheets of a dashboard together (fusion): the app sends it
/// once for all of them, and each member takes its rows and columns from the result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FusedQuery {
    /// The name of the query, unique in the plan (`fused-1`, …).
    pub name: String,
    /// The dashboard whose worksheets it answers.
    pub dashboard: NodeId,
    /// The query. Its result columns stand for the first member's column instances; each
    /// member reads its own through [`FusedMember::columns`].
    pub query: QueryPlan,
    /// The worksheets it answers, in the order of [`DataPlan::worksheets`]; at least two.
    pub members: Vec<FusedMember>,
    /// The query over every state of the members' inputs: what the app's fused query module is
    /// built from. Absent when the plan has no query modules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<FusedModule>,
}

/// A fused query over every state of its members' inputs (`docs/spikes/fusion.md`, "Fusion over
/// modules"). For a state, the first variant whose [`FusedVariant::when`] holds applies, as in a
/// [`QueryModule`]; the saved state's variant is first and is [`FusedQuery::query`]. Each member
/// keeps its own [`WorksheetPlan::module`], which serves it wherever the group does not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FusedModule {
    /// Whether every member is fused in every state.
    pub status: FusedStatus,
    /// The inputs any member's module reads, each with its strongest effect there, sorted: a
    /// change of any of them re-queries the group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<ModuleInput>,
    /// The variants, the one serving the saved state first.
    pub variants: Vec<FusedVariant>,
}

/// Whether a fused module fuses its members in every state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FusedStatus {
    /// Every variant is fused, with every member.
    Always,
    /// Some variant is unfused, or leaves out a member its own module does not serve there.
    Partial,
}

/// The states some cases describe, and what the group's members issue in them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "status"
)]
pub enum FusedVariant {
    /// One query for the members listed; a member its own module leaves unserved in these
    /// states is not listed, and shows its unserved state.
    Fused {
        /// The states it serves: any of these cases. Empty for the only variant of a module.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
        /// The query, rendered as a member's template is.
        template: QueryTemplate,
        /// The result's columns.
        result: Vec<ResultColumn>,
        /// The members it answers, at least two: each one's grain and the fused column of each
        /// result column of its own variant in these states.
        members: Vec<FusedMember>,
    },
    /// States in which the members do not share a query: each issues its own module's query.
    Unfused {
        /// The states: any of these cases. Empty for every state no earlier variant serves.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
    },
}

impl FusedVariant {
    /// The states the variant applies to.
    #[must_use]
    pub fn when(&self) -> &[VariantCase] {
        match self {
            Self::Fused { when, .. } | Self::Unfused { when } => when,
        }
    }
}

/// One worksheet a [`FusedQuery`] answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FusedMember {
    /// The worksheet.
    pub worksheet: NodeId,
    /// The worksheet's rows are those whose [`ResultSource::Grain`] column holds this 1-based
    /// position in the fused query's grains. Absent: every row of the result is the worksheet's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<usize>,
    /// For each result column of the worksheet's own query, in its order, the column of the
    /// fused result that holds its values.
    pub columns: Vec<FusedColumn>,
}

/// Where a worksheet's result column is in a fused result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FusedColumn {
    /// The column's name in the worksheet's own result ([`ResultColumn::name`]).
    pub member: String,
    /// The column's name in the fused result.
    pub fused: String,
}

/// The physical design of one data source: what the model holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalDesign {
    /// The data source name (`federated.…`).
    pub datasource: String,
    /// The model tables, sorted by name.
    pub tables: Vec<ModelTable>,
    /// Relationships between the tables, sorted. Empty for a single-table source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relationships: Vec<Relationship>,
}

/// A table of the semantic model, written by the derive step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelTable {
    /// The table's name in the model and in DAX.
    pub name: String,
    /// The staged Delta table the columns are read from.
    pub source_table: String,
    /// The Delta table the derive step writes and the model reads.
    pub delta_table: String,
    /// The columns, copies first, then derived columns, then finishing columns
    /// ([`ModelColumn::finishing`]), each group sorted by model name.
    pub columns: Vec<ModelColumn>,
    /// The data source filters (stage 1), sorted by filter id: the derive step writes only the
    /// staged rows that pass all of them, before any FIXED value is computed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub row_filters: Vec<RowFilter>,
    /// Staged tables in which a row must find an equal key to be written (semi joins), sorted.
    /// No planning rule produces one: only the deliberate deviation that reads a relationship
    /// as an inner join does, to show that a worksheet of one logical table is not restricted
    /// by the tables related to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub semi_joins: Vec<SemiJoin>,
    /// Many-to-one lookups made before this table's row filters and windows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lookups: Vec<Lookup>,
}

/// A semi join of a model table: the staged row is written only when `table` holds a row whose
/// `key` equals the row's `column` (a null key matches nothing).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SemiJoin {
    /// The staged column of the model table's own staged table.
    pub column: String,
    /// The other staged Delta table.
    pub table: String,
    /// The staged column of `table` compared with `column`.
    pub key: String,
}

/// One side of a many-to-one calculation placed on the many side's model table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Lookup {
    /// The staged Delta table looked up.
    pub table: String,
    /// The lookup's reserved SQL name in the many side's row, stable across worksheets.
    pub name: String,
    /// The equalities making up the join key, in order.
    pub keys: Vec<LookupKey>,
    /// The one side's staged columns the calculation reads, sorted.
    pub columns: Vec<String>,
    /// One-side FIXED values computed over its staged rows before lookup or model-date holding.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fixed: BTreeMap<String, TypedExpr>,
    /// Optional per-key values and match count from a second many side of this lookup's table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouped: Option<GroupedLookup>,
    /// The deliberate violation that cyclically shifts the one side's keys.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shift_keys: bool,
}

impl Lookup {
    /// The staged-row alias of a value read by this lookup.
    #[must_use]
    pub fn value_name(&self, column: &str) -> String {
        format!("{}_value_{column}", self.name)
    }

    /// The staged-row alias of a FIXED value computed by the lookup.
    #[must_use]
    pub fn fixed_name(&self, column: &str) -> String {
        format!("{}_fixed_{column}", self.name)
    }

    /// The staged-row alias of the flag saying whether this lookup matched.
    #[must_use]
    pub fn match_name(&self) -> String {
        format!("{}_matched", self.name)
    }

    /// The staged-row alias of a value computed over the grouped many side.
    #[must_use]
    pub fn grouped_value_name(&self, column: &str) -> String {
        format!("{}_{column}", self.name)
    }

    /// Unions the read columns of the same lookup, or returns false for different lookups.
    pub fn merge_columns(&mut self, other: &Self) -> bool {
        if self.name != other.name
            || self.table != other.table
            || self.keys != other.keys
            || self.grouped != other.grouped
            || self.shift_keys != other.shift_keys
            || other
                .fixed
                .iter()
                .any(|(name, expr)| self.fixed.get(name).is_some_and(|prior| prior != expr))
        {
            return false;
        }
        self.columns.extend(other.columns.iter().cloned());
        self.columns.sort();
        self.columns.dedup();
        self.fixed.extend(other.fixed.clone());
        true
    }
}

/// One equality of a lookup: a value from the many row and a staged column of the one side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LookupKey {
    /// The many side's staged column or a row-level expression over its staged columns.
    pub column: TypedExpr,
    /// The one side's staged key column.
    pub key: String,
}

/// One result per key of the opposite many side of a staged lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupedLookup {
    /// The opposite many side's staged Delta table.
    pub table: String,
    /// Its raw key equalities to the lookup's one side.
    pub keys: Vec<GroupedLookupKey>,
    /// Values computed over all staged rows of each key, before model-date holding.
    pub values: BTreeMap<String, TypedExpr>,
    /// The staged-row alias of the number of opposite-side rows per key.
    pub count: String,
}

/// One equality from the lookup's one side to the grouped many side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupedLookupKey {
    /// The raw staged column of the lookup's one side.
    pub bridge: String,
    /// The opposite many side's key expression, over its own staged columns.
    pub value: TypedExpr,
}

/// A data source filter, applied when the model table is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowFilter {
    /// The semantic filter.
    pub filter: NodeId,
    /// The model column tested ([`ModelColumn::name`]); its definition is evaluated on the
    /// staged row.
    pub column: String,
    /// What it keeps; never [`FilterPredicate::All`].
    pub predicate: FilterPredicate,
}

/// A column of a model table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelColumn {
    /// The column's name in the model and in DAX; unique within the table.
    pub name: String,
    /// The column's name in the written Delta table; unique within the table.
    pub delta_name: String,
    /// The value type.
    pub value_type: ScalarType,
    /// How the column is computed.
    pub definition: ColumnDefinition,
    /// The fields and column instances the column stands for, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub represents: Vec<NodeId>,
    /// Whether the column is a finishing column: a hidden copy of a staged column that no
    /// planned query reads, kept so that a blocked worksheet can be finished by hand against
    /// the model ([`WorksheetPlan::finishing`]). Always a [`ColumnDefinition::Copy`], or the
    /// [`ColumnDefinition::Microseconds`] of a staged time stamp the model's date-time rounds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub finishing: bool,
}

/// How a model column is computed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ColumnDefinition {
    /// A staged column, copied as it is.
    Copy {
        /// The staged column's Delta name.
        column: String,
    },
    /// A value computed from staged columns by the derive step. The expression refers to staged
    /// columns only ([`ExprNode::Source`]); FIXED values are window aggregates
    /// ([`ExprNode::Window`]).
    Derived {
        /// The definition.
        expr: TypedExpr,
    },
    /// An integer key standing for a text (or any) key of a relationship (rule R1 of
    /// `docs/spikes/data-model.md`): the position of the row's `column` among the distinct
    /// non-null values of `key` in the staged table `table`, in ascending order from 1; null
    /// when the row's value is null or not among them. Both ends of a relationship number the
    /// same staged values, so equal keys get equal numbers.
    Key {
        /// The staged column of the model table's own staged table.
        column: String,
        /// The staged Delta table whose values are numbered (the one side's).
        table: String,
        /// The staged column of `table` numbered.
        key: String,
    },
    /// An integer key standing for a relationship's key of several parts, or of a calculation
    /// (rule R2.11 of `docs/spikes/data-model.md`): the position of the row's values of
    /// `parts` among the distinct combinations of the non-null values of `keys` in the staged
    /// table `table`, ordered by `keys` in turn, ascending, from 1; null when a part's value
    /// is null or the combination is not among them. Both ends of a relationship number the
    /// same staged combinations, so rows whose parts are equal, part by part, get equal
    /// numbers.
    ComputedKey {
        /// The values compared, one per part of the relationship's condition, over the model
        /// table's own staged columns ([`ExprNode::Source`]).
        parts: Vec<TypedExpr>,
        /// The staged Delta table whose combinations are numbered (the one side's).
        table: String,
        /// The staged columns of `table` numbered, one per part, in the same order.
        keys: Vec<String>,
    },
    /// The position of a text value in the order Tableau gives it: the dense rank of the row's
    /// `column` among the distinct non-null values of that column in the staged table `table`,
    /// ordered by `collation`, from 1. Values equal under the collation are one value and share
    /// a rank; a null value has a null rank. Ordering by the rank orders the text as Tableau
    /// does where the model's own text order differs (`docs/spikes/view-shape.md`, "The rank
    /// column").
    Rank {
        /// The staged text column ranked.
        column: String,
        /// The staged Delta table whose values are ranked (the model table's own).
        table: String,
        /// The Spark collation that orders the values, such as `UNICODE_CI`.
        collation: String,
        /// The members Tableau shows by an alias, each ranked by its alias text instead of
        /// itself: from the member as stored (matched under `collation`) to the alias. Empty
        /// for a rank of the stored text.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        aliases: BTreeMap<String, String>,
    },
    /// A staged time stamp as a whole number: its microseconds since 1970-01-01 00:00:00, null
    /// when it is null. The model's date-time type keeps the time of day in steps of 1/300 s
    /// and rounds a staged value to the nearest step; this column keeps every value exactly,
    /// so that a query counts and compares on it where the rounded value could differ
    /// (`timeOffGrid` of `docs/spikes/data-model.md`). Hidden; the date-time copy is still the
    /// one shown. Values stay below 2^53, exact in JavaScript, until the year 2255.
    Microseconds {
        /// The staged time stamp's Delta name.
        column: String,
    },
    /// A coordinate (or area id) of the geographic member a row names, looked up in a staged
    /// gazetteer (`docs/spikes/maps.md`, "The data path"): the gazetteer's `value` of its one
    /// entry at `level` whose match key is the member's and, when the view holds one, whose
    /// parent's match key is the parent member's. A match key is the text lower-cased and
    /// trimmed; the gazetteer holds one row per spelling (name, code, ASCII name). Null when
    /// the member is null, matches nothing, or matches more than one entry (an ambiguous name),
    /// as Tableau leaves a member it cannot place unknown.
    Geocode {
        /// The staged gazetteer table.
        table: String,
        /// The gazetteer level: `country`, `state`, `city`.
        level: String,
        /// The gazetteer column returned: `latitude`, `longitude` or `area`.
        value: String,
        /// The member, over staged columns.
        member: TypedExpr,
        /// The parent member (the country of a state, the state of a city), when the view has
        /// one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<TypedExpr>,
        /// The gazetteer id of the country the member is looked up in, when the view has no
        /// parent and the data source names a default country ("Edit Locations").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        country: Option<String>,
        /// The members matched by hand to a place ("Edit Locations"), as gazetteer keys: the
        /// member's key to the place's key, looked up in its stead.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        matches: BTreeMap<String, String>,
    },
}

/// A many-to-one relationship between two model tables.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Relationship {
    /// The many side.
    pub from: ColumnRef,
    /// The one side.
    pub to: ColumnRef,
}

/// A column of a model table.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct ColumnRef {
    /// The model table.
    pub table: String,
    /// The model column.
    pub column: String,
}

/// An engine-neutral value type.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ScalarType {
    /// True or false.
    Boolean,
    /// A 64-bit integer.
    Integer,
    /// A double-precision real number.
    Real,
    /// Text.
    String,
    /// A calendar date.
    Date,
    /// A date with a wall-clock time, without a time zone.
    DateTime,
}

impl ScalarType {
    /// Whether the type is a number.
    #[must_use]
    pub const fn is_numeric(self) -> bool {
        matches!(self, Self::Integer | Self::Real)
    }

    /// Whether the type is a date or a date-time.
    #[must_use]
    pub const fn is_temporal(self) -> bool {
        matches!(self, Self::Date | Self::DateTime)
    }
}

/// A typed expression: the node and what it evaluates to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TypedExpr {
    /// The type of the value.
    pub value_type: ScalarType,
    /// Whether the value can be null (Tableau's null, DAX's blank, SQL's `NULL`).
    pub nullable: bool,
    /// The expression.
    pub node: ExprNode,
}

/// A node of a typed expression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ExprNode {
    /// A staged column, by Delta name: only in derived-column definitions.
    Source {
        /// The Delta column name.
        column: String,
    },
    /// A model column: only in query plans.
    Column {
        /// The column.
        column: ColumnRef,
    },
    /// A literal.
    Literal {
        /// The value.
        value: Literal,
    },
    /// A unary operation.
    Unary {
        /// The operator.
        op: UnaryOperator,
        /// The operand.
        operand: Box<TypedExpr>,
    },
    /// A binary operation.
    Binary {
        /// The operator.
        op: BinaryOperator,
        /// The left operand.
        left: Box<TypedExpr>,
        /// The right operand.
        right: Box<TypedExpr>,
    },
    /// A conditional: the first branch whose condition is true; otherwise the default (null
    /// when absent). A null condition counts as false. `CASE` lowers to this.
    If {
        /// The branches, in order.
        branches: Vec<Branch>,
        /// The value when no branch applies.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<Box<TypedExpr>>,
    },
    /// A scalar function call.
    Call {
        /// The function.
        function: ScalarFunction,
        /// The arguments.
        args: Vec<TypedExpr>,
    },
    /// An aggregate over the rows of the current group (a query cell, or a level-of-detail
    /// combination).
    Aggregate {
        /// The aggregation.
        function: AggregateFunction,
        /// The aggregated row-level expression.
        arg: Box<TypedExpr>,
        /// For [`AggregateFunction::Median`] only: Tableau's `PERCENTILE(arg, p)`, the fraction
        /// `p` in [0, 1] as decimal text. `MEDIAN` has none; it is the 0.5 percentile.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        percentile: Option<String>,
    },
    /// An aggregate over a partition of all rows, attached to each row: a FIXED
    /// level-of-detail value computed by the derive step.
    Window {
        /// The aggregation.
        function: AggregateFunction,
        /// The aggregated row-level expression. When it is itself a window (a nested FIXED
        /// value), the aggregation is over the distinct combinations of both partitions, one
        /// value per combination, not over the rows.
        arg: Box<TypedExpr>,
        /// The partition, as row-level expressions; empty for the whole table.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        partition_by: Vec<TypedExpr>,
        /// As [`ExprNode::Aggregate`]'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        percentile: Option<String>,
    },
    /// The value of a level-of-detail expression of the query plan ([`LodValue`]), by name: only
    /// as the argument of an [`ExprNode::Aggregate`], which then aggregates over the distinct
    /// combinations of the combined grain.
    Lod {
        /// The [`LodValue::name`].
        name: String,
    },
    /// A parameter's value in the state the plan is made for: a literal that says where it
    /// comes from. Emitted exactly as [`ExprNode::Literal`]. Also the reading of Tableau's
    /// clock (`TODAY()`, `NOW()`) the plan is made under.
    Parameter {
        /// The parameter's field, or `clock:TODAY` or `clock:NOW`.
        parameter: NodeId,
        /// Its value in this state.
        value: Literal,
    },
    /// The current row's value, in the grouped result, of a measure or of an earlier table
    /// calculation of the query plan, by name: only in [`TableCalcPlan::expr`].
    Cell {
        /// The [`Measure::name`] or [`TableCalcPlan::name`].
        name: String,
    },
}

/// One branch of an [`ExprNode::If`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    /// The condition.
    pub when: TypedExpr,
    /// The value when the condition is true.
    pub then: TypedExpr,
}

/// A literal value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum Literal {
    /// Null.
    Null,
    /// A boolean.
    Boolean {
        /// The value.
        value: bool,
    },
    /// An integer.
    Integer {
        /// The value.
        value: i64,
    },
    /// A real number, as decimal text (kept as text so the plan stays exactly comparable).
    Real {
        /// The value, as written.
        value: String,
    },
    /// Text.
    String {
        /// The value.
        value: String,
    },
    /// A date, `YYYY-MM-DD`.
    Date {
        /// The value.
        value: String,
    },
    /// A date-time, `YYYY-MM-DDTHH:MM:SS`.
    DateTime {
        /// The value.
        value: String,
    },
}

/// A unary operator.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum UnaryOperator {
    /// Arithmetic negation.
    Neg,
    /// Logical negation.
    Not,
}

/// A binary operator.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum BinaryOperator {
    /// Addition.
    Add,
    /// Subtraction of numbers.
    Sub,
    /// Multiplication.
    Mul,
    /// Division; null when the divisor is zero.
    Div,
    /// Equality.
    Eq,
    /// Inequality.
    Ne,
    /// Less than.
    Lt,
    /// Less than or equal.
    Le,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Ge,
    /// Logical and.
    And,
    /// Logical or.
    Or,
}

/// A scalar function of the engine-neutral expression language. Each has one verified mapping
/// per engine in the planner's function table, or none (then it is reported as unsupported for
/// that engine).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "name"
)]
pub enum ScalarFunction {
    /// Absolute value.
    Abs,
    /// Whether the argument is null.
    IsNull,
    /// The first argument, or the second when the first is null (`IFNULL`, and `ZN` with a zero
    /// second argument).
    IfNull,
    /// A part of a date as an integer (`YEAR`, `MONTH`, `DATEPART`).
    DatePart {
        /// The part.
        part: DatePart,
    },
    /// A date truncated to the start of a part (`DATETRUNC`); keeps the argument's type.
    DateTrunc {
        /// The part.
        part: DatePart,
    },
    /// The number of days from the second date to the first, as a real number (Tableau's
    /// date minus date).
    DaysBetween,
    /// The week of the year (`DATEPART('week', d)`, `WEEK(d)`): week 1 holds 1 January and
    /// each week begins on `start`.
    Week {
        /// The first day of the week.
        start: DayOfWeek,
    },
    /// The day of the week, 1 to 7, counted from `start` (`DATEPART('weekday', d)`).
    Weekday {
        /// The first day of the week.
        start: DayOfWeek,
    },
    /// The latest `start` day on or before the date, at midnight (`DATETRUNC('week', d)`);
    /// keeps the argument's type.
    WeekTrunc {
        /// The first day of the week.
        start: DayOfWeek,
    },
    /// The ISO 8601 week of the year (`ISOWEEK`).
    IsoWeek,
    /// The ISO 8601 day of the week, Monday = 1 (`ISOWEEKDAY`).
    IsoWeekday,
    /// The ISO 8601 week-numbering year (`ISOYEAR`).
    IsoYear,
    /// The English name of the month (`DATENAME('month', d)`).
    MonthName,
    /// The English name of the day of the week (`DATENAME('weekday', d)`).
    WeekdayName,
    /// The number of `part` boundaries crossed from the first date to the second
    /// (`DATEDIFF`); weeks begin on `start`.
    DateDiff {
        /// The part.
        part: DatePart,
        /// The first day of the week, for the week part.
        start: DayOfWeek,
    },
    /// The date (second argument) plus an integer number (first argument) of `part`
    /// (`DATEADD`); keeps the date's type.
    DateAdd {
        /// The part.
        part: DatePart,
    },
    /// The first argument rounded to the number of decimals of the second, an integer
    /// literal; halves round away from zero (`ROUND`).
    Round,
    /// The smallest integer not below the argument (`CEILING`).
    Ceiling,
    /// The largest integer not above the argument (`FLOOR`).
    Floor,
    /// -1, 0 or 1 (`SIGN`).
    Sign,
    /// The square root; null for a negative argument (`SQRT`).
    Sqrt,
    /// The square (`SQUARE`).
    Square,
    /// e to the power of the argument (`EXP`).
    Exp,
    /// The natural logarithm; null for an argument not above zero (`LN`).
    Ln,
    /// The logarithm of the first argument to the base of the second (`LOG`).
    Log,
    /// The first argument to the power of the second (`POWER`, `^`).
    Power,
    /// The remainder of integer division, with the sign of the dividend; null for a zero
    /// divisor (`%`).
    Mod,
    /// Integer division, truncated toward zero; null for a zero divisor (`DIV`).
    IntDiv,
    /// π (`PI`).
    Pi,
    /// Degrees to radians (`RADIANS`).
    Radians,
    /// Radians to degrees (`DEGREES`).
    Degrees,
    /// Sine (`SIN`).
    Sin,
    /// Cosine (`COS`).
    Cos,
    /// Tangent (`TAN`).
    Tan,
    /// Cotangent (`COT`).
    Cot,
    /// Arcsine (`ASIN`).
    Asin,
    /// Arccosine (`ACOS`).
    Acos,
    /// Arctangent (`ATAN`).
    Atan,
    /// The angle of the point (second argument, first argument) (`ATAN2(y, x)`).
    Atan2,
    /// The smaller of two values; null when either is null (`MIN(a, b)`).
    Least,
    /// The larger of two values; null when either is null (`MAX(a, b)`).
    Greatest,
    /// The number of characters (`LEN`).
    Len,
    /// The first n characters (`LEFT`).
    Left,
    /// The last n characters (`RIGHT`).
    Right,
    /// The characters from a one-based position, optionally of a length (`MID`).
    Mid,
    /// Upper case (`UPPER`).
    Upper,
    /// Lower case (`LOWER`).
    Lower,
    /// Without leading and trailing spaces (`TRIM`).
    Trim,
    /// Without leading spaces (`LTRIM`).
    LTrim,
    /// Without trailing spaces (`RTRIM`).
    RTrim,
    /// Whether the first text contains the second, case-sensitively (`CONTAINS`).
    Contains,
    /// Whether the first text starts with the second, case-sensitively (`STARTSWITH`).
    StartsWith,
    /// Whether the first text ends with the second, case-sensitively (`ENDSWITH`).
    EndsWith,
    /// The one-based position of the second text in the first, 0 when absent, optionally
    /// from a position (`FIND`).
    Find,
    /// Every occurrence of the second text replaced by the third, case-sensitively
    /// (`REPLACE`).
    Replace,
    /// Text concatenation; null when either is null (`+` of text).
    Concat,
    /// The n-th part of the text split by a delimiter, from the end when n is negative
    /// (`SPLIT`).
    Split,
    /// n spaces (`SPACE`).
    Space,
    /// The code point of the first character (`ASCII`).
    Ascii,
    /// The character of a code point (`CHAR`).
    Char,
    /// Whether the text matches a regular expression anywhere (`REGEXP_MATCH`).
    RegexpMatch,
    /// The first capturing group of the first match (`REGEXP_EXTRACT`).
    RegexpExtract,
    /// Every match replaced (`REGEXP_REPLACE`).
    RegexpReplace,
    /// The value as text (`STR`). With a second argument, a literal 0 or 1, the first is a
    /// rounded real, written with exactly that many decimal places.
    Str,
    /// A real whose every value has at most `places` decimal places (1 to 4) and at most
    /// 15 − `places` digits before the point, as text (`STR`): its shortest decimal, without
    /// trailing zeros, without an exponent, `0` for zero.
    StrPlaces {
        /// The decimal places the values have at most.
        places: u8,
    },
    /// The value as an integer, truncated toward zero (`INT`).
    ToInteger,
    /// The value as a real number (`FLOAT`).
    ToReal,
    /// The date of a date-time (`DATE`).
    ToDate,
    /// The date-time at midnight of a date (`DATETIME`).
    ToDateTime,
    /// Whether the first argument is one of the others, which are non-null literals of its
    /// type: membership in a list of members, such as a set's. Null when the first argument is
    /// null.
    InMembers,
    /// A fiscal year or quarter number (`DATEPART('year' | 'quarter', d)` of a data source whose
    /// fiscal year starts in month `start`, 2 to 12): the fiscal year is numbered by the
    /// calendar year it ends in, and its first quarter begins in month `start`.
    FiscalDatePart {
        /// The part: the year or the quarter.
        part: DatePart,
        /// The first month of the fiscal year, 2 to 12.
        start: u8,
    },
    /// The first day of the fiscal year or quarter holding the date (`DATETRUNC('year' |
    /// 'quarter', d)` of a fiscal data source); keeps the argument's type.
    FiscalDateTrunc {
        /// The part: the year or the quarter.
        part: DatePart,
        /// The first month of the fiscal year, 2 to 12.
        start: u8,
    },
    /// The fiscal week number (`DATEPART('week', d)` of a fiscal data source): week 1 holds
    /// the first day of the fiscal year and each week begins on `week_start`.
    FiscalWeek {
        /// The first month of the fiscal year, 2 to 12.
        start: u8,
        /// The first day of the week.
        week_start: DayOfWeek,
    },
    /// The ISO 8601 quarter (`ISOQUARTER(d)`, `DATEPART('iso-quarter', d)`): ISO weeks 1 to 13
    /// are quarter 1, 14 to 26 quarter 2, 27 to 39 quarter 3, and 40 to 53 quarter 4.
    IsoQuarter,
    /// The date of a year, a month and a day, all integers (`MAKEDATE`): a month or a day
    /// outside its range rolls over into the next or previous month or year; null when the
    /// year is outside 1 to 9999 or the result outside the date range.
    MakeDate,
    /// The date-time on 1 January 1899 at an hour, a minute and a second, all integers
    /// (`MAKETIME`); values outside their range roll over.
    MakeTime,
    /// Text read as a date-time by a pattern (`DATEPARSE(pattern, s)`), as Tableau's extract
    /// engine reads it: the first argument is the pattern, a text literal; null when the text
    /// does not match the pattern or names no valid date and time.
    DateParse {
        /// The locale of the month names the pattern reads; English (United States) when the
        /// pattern reads none.
        #[serde(default, skip_serializing_if = "DateLocale::is_en_us")]
        locale: DateLocale,
    },
    /// The first letter of each word in upper case and the rest in lower case; a word is a run
    /// of letters and digits (`PROPER`).
    Proper,
    /// The one-based position of the n-th occurrence of the second text in the first, where an
    /// occurrence may overlap the previous one, and 0 when there are fewer; the third argument
    /// is an integer literal of 1 or more (`FINDNTH`).
    FindNth,
    /// The n-th capturing group of the first match of a pattern, null when nothing matches; the
    /// pattern and n (1 to the number of groups) are literals (`REGEXP_EXTRACT_NTH`).
    RegexpExtractNth,
}

/// The locale `DATEPARSE` reads month names in: the two whose names differ only in September's
/// abbreviation.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DateLocale {
    /// English (United States): `Sep`.
    #[default]
    EnUs,
    /// English (United Kingdom): `Sept`.
    EnGb,
}

impl DateLocale {
    /// Whether this is English (United States), the default.
    #[must_use]
    pub fn is_en_us(&self) -> bool {
        *self == Self::EnUs
    }
}

/// A day of the week, as the first day of a week.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DayOfWeek {
    /// Sunday.
    Sunday,
    /// Monday.
    Monday,
    /// Tuesday.
    Tuesday,
    /// Wednesday.
    Wednesday,
    /// Thursday.
    Thursday,
    /// Friday.
    Friday,
    /// Saturday.
    Saturday,
}

impl DayOfWeek {
    /// Every day, Sunday first.
    pub const ALL: [Self; 7] = [
        Self::Sunday,
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
    ];

    /// The day's number, Sunday = 1 to Saturday = 7 (Spark's `dayofweek` and DAX's
    /// `WEEKDAY(d, 1)`).
    #[must_use]
    pub const fn number(self) -> u8 {
        match self {
            Self::Sunday => 1,
            Self::Monday => 2,
            Self::Tuesday => 3,
            Self::Wednesday => 4,
            Self::Thursday => 5,
            Self::Friday => 6,
            Self::Saturday => 7,
        }
    }

    /// The day as Tableau names it (`sunday`, … ), case-insensitively.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|d| format!("{d:?}").eq_ignore_ascii_case(name))
    }

    /// The next day.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Sunday => Self::Monday,
            Self::Monday => Self::Tuesday,
            Self::Tuesday => Self::Wednesday,
            Self::Wednesday => Self::Thursday,
            Self::Thursday => Self::Friday,
            Self::Friday => Self::Saturday,
            Self::Saturday => Self::Sunday,
        }
    }
}

/// The plan of one visible worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetPlan {
    /// The worksheet's id.
    pub worksheet: NodeId,
    /// The worksheet's name.
    pub name: String,
    /// The data source the worksheet queries, when it uses exactly one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datasource: Option<String>,
    /// The query plan; absent when something blocks the worksheet, or when it shows nothing in
    /// the state it is planned in ([`WorksheetPlan::nothing`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryPlan>,
    /// Everything that blocks the worksheet, sorted by code then node, then each blocker its
    /// hand-off adds ([`WorksheetPlan::finishing`]). Empty exactly when the query plan or
    /// [`WorksheetPlan::nothing`] is present.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<Blocker>,
    /// Why the worksheet shows nothing in the state it is planned in: no mark, no header and no
    /// axis, whatever the data holds, so no request is sent for it. Present only when the query
    /// plan is absent and nothing blocks the worksheet; the worksheet is planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nothing: Option<ShowsNothing>,
    /// What each parameter the worksheet reads changes in its plan, sorted by parameter; empty
    /// when the worksheet is blocked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<ParameterEffect>,
    /// The worksheet's query over every state of its inputs: what the app's query module is
    /// built from. Present exactly when the query plan is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<QueryModule>,
    /// The worksheet's filter controls, each with the query that lists its members or bounds,
    /// in the order of the query's filters then measure filters; empty when the worksheet is
    /// blocked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<ControlPlan>,
    /// The checks the worksheet's query makes on its own result before it returns a row, in the
    /// order it makes them: where its rows could differ from Tableau's, the query raises an
    /// error with the guard's message instead. Each is a state in which the app shows a message
    /// where Tableau shows a chart. Empty when the query has none or the worksheet is blocked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<RuntimeGuard>,
    /// The totals the view shows, each with its own query or what leaves it out: grand totals
    /// in the order rows, columns, both, then subtotals. Empty when the view shows none or the
    /// worksheet is blocked. Tableau's summary data does not list them, so they are not part
    /// of [`WorksheetPlan::query`] and no G1 compares them; a total left out is not drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub totals: Vec<TotalPlan>,
    /// What the plan answers but not within the performance budget of the capacity it is
    /// planned for (`groupingMembers`: a grouping by more members than the capacity answers
    /// within budget), sorted by construct then node. Each leaves the worksheet planned and
    /// exact; a run reports it beside the gates. Empty when the worksheet is blocked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<PlanWarning>,
    /// The headers sorted by a field whose value per member the plan leaves out of the query
    /// ([`OrderValueLeftOut`]), sorted by header then field. Each leaves the worksheet planned;
    /// empty when the worksheet is blocked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order_values_left_out: Vec<OrderValueLeftOut>,
    /// What finishing the worksheet by hand needs, and where it is in the model: present
    /// exactly when the worksheet is blocked and the plan keeps finishing columns
    /// ([`ModelColumn::finishing`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finishing: Option<Finishing>,
}

/// Why a worksheet shows nothing in the state it is planned in ([`WorksheetPlan::nothing`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShowsNothing {
    /// The reason.
    pub reason: NothingReason,
    /// The filter whose state decides it.
    pub filter: NodeId,
    /// Where that filter's state comes from, as [`QueryFilter::origin`] records it: a
    /// control's for a state a viewer can change.
    #[serde(default, skip_serializing_if = "FilterOrigin::is_workbook")]
    pub origin: FilterOrigin,
}

/// The reason of a [`ShowsNothing`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NothingReason {
    /// The view draws Measure Values and its filter on Measure Names ticks no measure: Tableau
    /// shows no mark, no header and no axis, and its control reads "(None)".
    NoMeasureTicked,
}

impl NothingReason {
    /// The reason as serialized.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoMeasureTicked => "noMeasureTicked",
        }
    }
}

/// The hand-off of a blocked worksheet: everything the worksheet reads, where each piece of
/// data is in the model, and what the planner could not compute. Nothing in it is inferred: the
/// formulas, filters and shelves are the workbook's, as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Finishing {
    /// Whether every column of data the worksheet reads is in the model.
    pub complete: bool,
    /// The columns of data the worksheet reads (through its shelves, filters, actions and the
    /// calculations they depend on), sorted by field id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<FinishingRead>,
    /// The calculations, groups, bins, sets and combined fields it reads, sorted by field id:
    /// none of them is a model column unless [`FinishingDerived::column`] says so.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived: Vec<FinishingDerived>,
    /// The parameters it reads, sorted by field id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<FinishingParameter>,
    /// The relationships between the staged tables it reads whose condition is one equality,
    /// in the data source's order. A relationship of any other condition is not listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<FinishingJoin>,
    /// The filters that apply to it, sorted by filter id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<FinishingFilter>,
    /// Its shelves and cards, in the semantic IR's order of usages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shelves: Vec<FinishingShelf>,
}

/// A column of data a blocked worksheet reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingRead {
    /// The field.
    pub field: NodeId,
    /// Its caption, as Tableau's data pane shows it.
    pub caption: String,
    /// The model column holding its values; absent when the model has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<ColumnRef>,
    /// The model column's value type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_type: Option<ScalarType>,
    /// For a time stamp holding values the model's date-time type rounds (to steps of
    /// 1/300 s): the hidden column of its exact microseconds since 1970-01-01
    /// ([`ColumnDefinition::Microseconds`]), to truncate, count or compare on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact: Option<ColumnRef>,
    /// Why the model has no column for it; absent exactly when [`FinishingRead::column`] is
    /// present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absent: Option<String>,
}

/// A field a blocked worksheet reads that is computed from other fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingDerived {
    /// The field.
    pub field: NodeId,
    /// Its caption.
    pub caption: String,
    /// What kind of field it is.
    pub kind: crate::semantic::FieldKind,
    /// The formula as written, for a calculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    /// The calculation's level, when it is resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<crate::semantic::CalcLevel>,
    /// The saved definition of a group or a numeric bin of one field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouping: Option<crate::semantic::Grouping>,
    /// The saved definition of a set that lists members of one field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<crate::semantic::SetDefinition>,
    /// The fields it is built from, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<NodeId>,
    /// A derived model column that already computes its row value for a planned worksheet,
    /// when there is one. A field that reads a parameter has none: a column stands for it only
    /// at the saved value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<ColumnRef>,
}

/// A parameter a blocked worksheet reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingParameter {
    /// The parameter's field.
    pub field: NodeId,
    /// Its caption.
    pub caption: String,
    /// Its saved value, a Tableau literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// A relationship between two staged tables a blocked worksheet reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingJoin {
    /// The first end's key (of the condition's first equality).
    pub first: FinishingKey,
    /// The second end's key (of the condition's first equality).
    pub second: FinishingKey,
    /// The condition's further equalities, in its order, when its keys have several parts:
    /// rows are related where every equality holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub further: Vec<FinishingEquality>,
    /// Whether the model holds the relationship.
    pub in_model: bool,
}

/// One further equality of a [`FinishingJoin`]'s condition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingEquality {
    /// The first end's part.
    pub first: FinishingKey,
    /// The second end's part.
    pub second: FinishingKey,
}

/// One end of a [`FinishingJoin`], or one part of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingKey {
    /// The key's field; absent when the part is a calculation of its table's fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
    /// Its caption, or the calculation as written in the relationship.
    pub caption: String,
    /// The model column holding it; absent when the model has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<ColumnRef>,
}

/// A filter that applies to a blocked worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingFilter {
    /// The filter.
    pub filter: NodeId,
    /// The filtered field, when it resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
    /// The filtered field's caption.
    pub caption: String,
    /// What it belongs to.
    pub scope: crate::semantic::FilterScope,
    /// When it applies, when that is decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
    /// Marked as a context filter.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub context: bool,
    /// What it keeps in the saved state, as written.
    pub keeps: crate::semantic::FilterKind,
    /// The model tables whose rows already pass it (the derive step applied it), sorted. An
    /// extract filter is applied by the extract itself and lists none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied_in: Vec<String>,
}

/// A field on a blocked worksheet's shelves or cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishingShelf {
    /// Where.
    pub place: crate::semantic::Place,
    /// The field, when it resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
    /// The field's caption.
    pub caption: String,
    /// The column instance as Tableau writes it (`[sum:Sales:qk]`), giving the aggregation or
    /// date part.
    pub instance: String,
}

/// Something a planned worksheet's query does that is exact but not within the performance
/// budget: the viewer waits, but sees Tableau's rows.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanWarning {
    /// The planner's diagnostic code (`PLN…`).
    pub code: DiagnosticCode,
    /// The construct, as a short stable label of the blocker registry (`groupingMembers`).
    pub construct: String,
    /// The node the warning is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    /// What the query does, and what it is measured at.
    pub message: String,
}

/// One total of a view: the view's measures re-aggregated at a coarser grain (never the marks
/// summed), which the app draws as a labelled row or column beside the marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TotalPlan {
    /// Which total.
    pub kind: TotalKind,
    /// The dimension instances the total aggregates across (whose header reads "Grand Total"
    /// and whose tooltip value is `All` in Tableau), in the order of the worksheet query's
    /// grouping.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub across: Vec<NodeId>,
    /// The total's query: the worksheet's query without the grouping by `across`. Its result
    /// columns are the worksheet's result columns less those of `across`, in the same order.
    /// Absent exactly when something leaves the total out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryPlan>,
    /// What leaves the total out (`totals:<reason>`), sorted by construct; empty exactly when
    /// the query is present. They do not block the worksheet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<Blocker>,
    /// The total's query over every state of the worksheet's inputs, variant for variant of
    /// the worksheet's module. Present when the query and the worksheet's module are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<QueryModule>,
}

/// Which total of a view a [`TotalPlan`] is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum TotalKind {
    /// The grand total across the rows shelf's dimensions (`rows total='true'`): a "Grand
    /// Total" row below the row headers.
    Rows,
    /// The grand total across the columns shelf's dimensions: a "Grand Total" column.
    Columns,
    /// Both grand totals: the cell where the total row and the total column cross.
    Both,
    /// The subtotals of the view's subtotalled dimensions; never planned yet.
    Subtotals,
}

impl TotalKind {
    /// The kind's name as the plan writes it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rows => "rows",
            Self::Columns => "columns",
            Self::Both => "both",
            Self::Subtotals => "subtotals",
        }
    }
}

/// A check a query makes on its own result at query time, raising an error rather than
/// returning rows that could differ from Tableau's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeGuard {
    /// What the guard checks.
    pub kind: GuardKind,
    /// What it checks it of: the grouping columns that show missing values, or along which an
    /// area chart the query does not pad is padded (`Table[Column]`, joined by `, `), or the
    /// table calculation's name.
    pub subject: String,
    /// The message of the error the query raises when the check fails, exactly as written in
    /// the query.
    pub message: String,
}

/// What a [`RuntimeGuard`] checks.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum GuardKind {
    /// The view shows missing values ([`QueryPlan::full_ranges`]): the result already holds
    /// every member of the full range, so densifying adds no row.
    FullRange,
    /// A table calculation is sorted by a measure ([`AddressingSort`]): the measure's values
    /// are distinct and not null on the result, so the order of the marks is established.
    CalcSortTies,
    /// A table calculation orders by a text or manual rank column: no row of the result has
    /// a null rank, since the position Tableau gives an unranked member is not established.
    TextRankNull,
    /// A filter compares a run of text by a rank column ([`QueryFilter::order`]): every end of
    /// a run is a member of the column, so it has a rank; where Tableau places an end that is
    /// no member is not established.
    TextRunEnd,
    /// A FIXED `MIN` or `MAX` of text is computed by its binary order
    /// ([`QueryPlan::undecided_extremes`]): no row of the table has its flag set, so every
    /// partition holds at most one distinct non-null value, which is the extreme under any
    /// collation.
    TextExtremeUndecided,
    /// An area chart Tableau pads along an axis the query does not pad
    /// ([`QueryPlan::dense_along`]): every value of the axis in the result already has a row
    /// with every combination of the other grouping columns' values in it, so the padding
    /// adds no row.
    AreaPadding,
    /// A table calculation runs along text with members Tableau shows by aliases
    /// ([`TableCalcPlan::aliased`]), ordered by a rank of the alias text: no two marks of
    /// different members share a rank, as a member and another's equal alias would, whose
    /// order Tableau gives is not established.
    AliasOrder,
    /// A table calculation that depends on positions runs over a domain Tableau completes
    /// ([`TableCalcPlan::completed`]): the result already holds every combination of the
    /// members its columns hold in it, so the completion adds no row.
    DomainCompletion,
}

/// Something a viewer can change that can change a worksheet's query: an input of the
/// workbook, which any number of worksheets' modules read by id: a parameter, a reading of the
/// clock, or a filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum PlanInput {
    /// A parameter's value.
    Parameter {
        /// The input's id, the key of a state and of slots: the parameter's field id, stable
        /// for a workbook.
        id: String,
        /// The parameter's field.
        parameter: NodeId,
        /// The parameter's caption, as the workbook shows it.
        caption: String,
        /// The value's type.
        value_type: ScalarType,
        /// The values a viewer can choose.
        domain: ParameterDomain,
        /// The value in the workbook's saved state.
        default: Literal,
        /// What the saved document does not hold of the domain or the value, and what
        /// [`PlanInput::Parameter::domain`] and [`PlanInput::Parameter::default`] are instead,
        /// or that the saved value is outside the domain; sorted by construct. Empty when both
        /// are read from the document and agree.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unread: Vec<Unread>,
        /// The query whose one value the parameter opens on, for a parameter Tableau opens on
        /// a field's value when the workbook opens (`default-value-field`, the
        /// `parameter:fieldDefault` note): the app runs it when it loads, and a viewer's or a
        /// state's value wins over it. Absent for every other parameter, and for one whose
        /// readers are blocked by `parameter:fieldDefault`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opening: Option<Box<OpeningQuery>>,
    },
    /// A reading of Tableau's clock: `TODAY()` (`clock:TODAY`, a date) or `NOW()`
    /// (`clock:NOW`, a date-time to the second). Any value of its type is a state; in every
    /// state `clock:TODAY` is the date of `clock:NOW`, both read from one clock by whoever
    /// supplies the state (`docs/spikes/functions.md`, "The clock").
    Clock {
        /// `clock:TODAY` or `clock:NOW`.
        id: String,
        /// `date` or `dateTime`.
        value_type: ScalarType,
        /// The reading the plan was made under.
        default: Literal,
        /// When a result computed from a reading stops being the result for the clock now.
        expiry: ClockExpiry,
        /// The IANA time zone of the wall-clock reading, and of the midnight it expires at: the
        /// Tableau site's zone the plan was made under (the zone in brackets after
        /// `migrate plan --as-of`'s instant; `--time-zone` for a run), never the viewer's.
        time_zone: String,
    },
    /// A filter a viewer can change (`docs/spikes/filters.md`, "Filters in query modules"):
    /// its state is a [`FilterPredicate`] of its shape, never `top`.
    Filter {
        /// The input's id, stable for a workbook: `control:<group>` for a control shared by a
        /// filter group, `control:<filter id>` for a control of one worksheet's filter,
        /// `action:<filter id>` for the filter on-select filter actions set on one target.
        id: String,
        /// The filtered field's caption, as the workbook shows it.
        caption: String,
        /// The predicates its state takes, and the slot form that writes them.
        shape: FilterShape,
        /// The type of the values of the state: one per column ([`FilterShape::Tuples`]: in
        /// the tuples' order), one otherwise.
        value_types: Vec<ScalarType>,
        /// What sets it.
        source: FilterSource,
        /// The state in the workbook's saved state, normalised.
        default: FilterPredicate,
    },
}

/// What a filter input's state can be, and the slot form that writes it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum FilterShape {
    /// A member list: `all`, `in`, `notIn` or `empty` ([`SlotForm::Members`]).
    Members,
    /// Tuples of several columns: `all`, `tuples` or `empty` ([`SlotForm::Tuples`]).
    Tuples,
    /// A range of a dimension: `all`, `range`, `in` of null alone or `empty`
    /// ([`SlotForm::Range`]).
    Range,
    /// A range of an aggregate (stage 6): `all`, `range`, `in` of null alone or `empty`
    /// ([`SlotForm::MeasureRange`]).
    MeasureRange,
}

/// What sets a filter input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum FilterSource {
    /// A filter control: one state for every worksheet filter of its group.
    Control {
        /// The filter group (`filter-group`), when the filter is shared.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// The worksheet filters it sets, sorted.
        filters: Vec<NodeId>,
        /// The worksheets of those filters, sorted.
        worksheets: Vec<NodeId>,
    },
    /// The filter that filter actions set on one target worksheet.
    Action {
        /// The actions, sorted.
        actions: Vec<NodeId>,
        /// The target worksheet.
        worksheet: NodeId,
    },
}

/// A filter's use of a filter input in a query plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilterInputUse {
    /// The [`PlanInput::Filter`] id.
    pub id: String,
    /// The input's shape.
    pub shape: FilterShape,
    /// The type of the values of the input's state on this filter: the filtered column's, or
    /// the aggregate's for a measure filter.
    pub value_type: ScalarType,
    /// Whether the input's state in the workbook's saved state keeps every row: the filter's
    /// variable is then numbered after those the saved state's query writes, so that no state
    /// renumbers them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saved_keeps_all: bool,
    /// The columns after the filtered one of a [`FilterShape::Tuples`] input, in the tuples'
    /// order; empty for every other shape.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<InputColumn>,
}

/// A further column of a tuples input, and the type of its values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputColumn {
    /// The column.
    pub column: ColumnRef,
    /// The type of its values.
    pub value_type: ScalarType,
}

/// The value of an input in a state: a parameter's or the clock's [`Literal`], or a filter's
/// [`FilterPredicate`]. Both are tagged by `kind`, with disjoint tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum InputValue {
    /// A parameter's or the clock's value.
    Value(Literal),
    /// A filter's state.
    Filter(FilterPredicate),
}

impl From<Literal> for InputValue {
    fn from(value: Literal) -> Self {
        Self::Value(value)
    }
}

impl From<FilterPredicate> for InputValue {
    fn from(value: FilterPredicate) -> Self {
        Self::Filter(value)
    }
}

impl InputValue {
    /// The literal, for a parameter's or the clock's value.
    #[must_use]
    pub const fn literal(&self) -> Option<&Literal> {
        match self {
            Self::Value(v) => Some(v),
            Self::Filter(_) => None,
        }
    }

    /// The predicate, for a filter's state.
    #[must_use]
    pub const fn predicate(&self) -> Option<&FilterPredicate> {
        match self {
            Self::Value(_) => None,
            Self::Filter(p) => Some(p),
        }
    }
}

/// When a query result that reads the clock expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ClockExpiry {
    /// At the next midnight of the reading's time zone (`TODAY()`).
    Midnight,
    /// On every query (`NOW()`).
    EveryQuery,
}

impl PlanInput {
    /// The input's id.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Parameter { id, .. } | Self::Clock { id, .. } | Self::Filter { id, .. } => id,
        }
    }
}

/// A worksheet's query for every state of its inputs (`docs/interaction.md`, decision 1): the
/// inputs it reads, and its variants, each serving the states its cases describe.
///
/// For a state (a value of every input), the first variant whose [`QueryVariant::when`]
/// holds applies. A served variant's template, with each slot rendered from the state, is the
/// query the planner emits for that state; an unserved variant names what the planner cannot
/// plan there. The saved state is always served, by the first variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueryModule {
    /// Whether every variant is served.
    pub status: ModuleStatus,
    /// The inputs it reads, by [`PlanInput`] id, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<ModuleInput>,
    /// The variants, the one serving the saved state first.
    pub variants: Vec<QueryVariant>,
}

/// Whether a module serves every state of its inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ModuleStatus {
    /// Every variant is served.
    Complete,
    /// Some states are not served; the saved state is.
    Partial,
}

/// An input a module reads, and what it changes in the worksheet's query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModuleInput {
    /// The [`PlanInput`] id.
    pub input: String,
    /// The strongest effect of the input over every served variant.
    pub effect: ParameterEffectKind,
}

/// The states some cases describe, and the worksheet's query in them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "status"
)]
pub enum QueryVariant {
    /// The planner's query in these states, as a template.
    Served {
        /// The states it serves: any of these cases. Empty for the only variant of a module,
        /// which serves every state.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
        /// The query.
        template: QueryTemplate,
        /// The result's columns, as [`QueryPlan::result`].
        result: Vec<ResultColumn>,
    },
    /// States that show nothing and send no query.
    Empty {
        /// The states this answers without a query.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
    },
    /// States the planner cannot plan the worksheet in.
    Unserved {
        /// The states: any of these cases. Empty for every state no earlier variant serves.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
        /// The constructs that block it there, sorted ([`Blocker::construct`]).
        constructs: Vec<String>,
    },
}

impl QueryVariant {
    /// The states the variant applies to.
    #[must_use]
    pub fn when(&self) -> &[VariantCase] {
        match self {
            Self::Served { when, .. } | Self::Empty { when } | Self::Unserved { when, .. } => when,
        }
    }
}

/// A set of states: those that pass every test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VariantCase {
    /// The tests, by input.
    pub tests: Vec<InputTest>,
}

/// A test of one input's value in a state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum InputTest {
    /// The value is one of these (compared as values of the input's type).
    OneOf {
        /// The input.
        input: String,
        /// The values, in the domain's order.
        values: Vec<Literal>,
    },
    /// `value(input) op value` has this outcome, as the planner folds a comparison of a
    /// parameter with a constant: numbers and dates by value; strings with `=` and `<>` only,
    /// exactly equal, or equal only ignoring case ([`CompareOutcome::Undecided`]: the query
    /// compares them), or not equal.
    Compare {
        /// The input.
        input: String,
        /// The comparison.
        op: BinaryOperator,
        /// The constant.
        value: Literal,
        /// The outcome.
        outcome: CompareOutcome,
    },
    /// Whether a filter input's state, normalised, keeps every row (`all`, `notIn []`, a
    /// range with neither bound that keeps null) has this outcome. It depends on the state
    /// alone.
    KeepsAll {
        /// The input.
        input: String,
        /// The outcome.
        outcome: bool,
    },
    /// Whether a filter input's state holds a null member (in a list, a tuple, or as a
    /// bound's absence never counts) has this outcome.
    HasNull {
        /// The input.
        input: String,
        /// The outcome.
        outcome: bool,
    },
    /// Whether a Measure Names input selects no member of its domain.
    IsEmpty {
        /// The input.
        input: String,
        /// The domain's member ids, in domain order.
        members: Vec<String>,
        /// The outcome.
        outcome: bool,
    },
}

/// The outcome of a [`InputTest::Compare`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CompareOutcome {
    /// True.
    True,
    /// False.
    False,
    /// Not decided by the planner: the comparison is left to the query.
    Undecided,
}

/// A query text with slots for the inputs' values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueryTemplate {
    /// The segments, in order.
    pub segments: Vec<TemplateSegment>,
}

/// A part of a query template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum TemplateSegment {
    /// Text written as it is.
    Text {
        /// The text.
        text: String,
    },
    /// An input's value, written in a form.
    Slot {
        /// The input.
        input: String,
        /// The form.
        form: SlotForm,
    },
    /// Segments written only in the states that pass every test, and nothing otherwise: a
    /// filter written as nothing when it keeps every row. Never next to a separator that
    /// would be left alone: a group always sits beside text that is always written.
    Optional {
        /// The tests.
        when: Vec<InputTest>,
        /// The segments.
        segments: Vec<TemplateSegment>,
    },
}

/// How a slot writes its input's value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum SlotForm {
    /// One DAX literal of the input's type: `BLANK()`, `TRUE()`, `FALSE()`, an integer or
    /// decimal (parenthesised when negative), a string in double quotes (a quote doubled),
    /// `DATE(y, m, d)`, or `DATE(y, m, d) + TIME(h, m, s)`.
    Literal,
    /// A member list's filter table over `column` (finished DAX): `TREATAS({v, …}, column)`
    /// for `in` without null; `FILTER(ALL(column), <condition>)` otherwise, the condition
    /// `column IN {…}`, `NOT column IN {…}` or `FALSE()`. Each literal as [`SlotForm::Literal`].
    Members {
        /// The column.
        column: String,
    },
    /// A condition on the Measure Names result column: `column IN {id, …}` or `TRUE()`.
    MemberCondition {
        /// The column, in finished DAX.
        column: String,
        /// The domain's member ids, in domain order.
        members: Vec<String>,
    },
    /// Tuples' filter table over `columns` (finished DAX): `TREATAS({(v, …), …}, c1, c2, …)`,
    /// or `FILTER(ALL(c1), FALSE())` for `empty`.
    Tuples {
        /// The columns, in the tuples' order.
        columns: Vec<String>,
    },
    /// A range's filter table over `column` (finished DAX): `FILTER(ALL(column), <condition>)`,
    /// the condition as [`SlotForm::MeasureRange`] writes it; with `rank`, a range with a text
    /// bound compares the rank of each value and of each bound instead (rule 8 of
    /// `docs/spikes/filters.md`).
    Range {
        /// The column.
        column: String,
        /// The rank column that orders the text as the workbook's declared collation does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rank: Option<RankForm>,
    },
    /// A range's condition on `column` (finished DAX, a measure's helper column): `FALSE()`,
    /// `column IN {BLANK()}`, `NOT ISBLANK(column)`, or the bounds (`column >= min`,
    /// `column <= max`, joined by `&&`) after `NOT ISBLANK(column) && ` or within
    /// `ISBLANK(column) || (…)` when null is kept.
    MeasureRange {
        /// The column.
        column: String,
    },
    /// The guard of a range of text on `column` compared by `rank` (finished DAX, a
    /// condition): `NOT ISBLANK(CALCULATE(MIN(rank.column), REMOVEFILTERS(rank.table),
    /// column == bound))` for each text bound, joined by `&&`; `TRUE()` for a state with no
    /// text bound. The query refuses where it does not hold (rule 8 of
    /// `docs/spikes/filters.md`). Written for the input of a [`SlotForm::Range`] with a rank.
    RankEnds {
        /// The column.
        column: String,
        /// The rank column and its table.
        rank: RankForm,
    },
}

/// How a [`SlotForm::Range`] orders text: the rank column and its table (finished DAX). The
/// form reads a value's rank with every filter but the column's removed, and a bound's as the
/// rank of the member equal to it with every filter removed; a bound that is no member keeps
/// every value on its side, and the query's guard ([`SlotForm::RankEnds`]) refuses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RankForm {
    /// The rank column.
    pub column: String,
    /// The table of the ranked column and of its rank column.
    pub table: String,
}

/// A filter control of a worksheet in the planned state: what it lists, and the query that
/// lists it (its domain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlPlan {
    /// The filter in the planned state ([`QueryFilter::filter`] or [`MeasureFilter::filter`]).
    pub filter: NodeId,
    /// The filtered instance's field id in the oracle capture, as a filter's state reports it.
    pub oracle_field: String,
    /// The [`PlanInput::Filter`] the control sets; absent when the filter is not one a query
    /// module reads (a parameter or the clock sets it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// The filter group the control's filter shares with other worksheets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// What the control lists.
    pub listing: ControlListing,
    /// Which values it lists: as the workbook says, or Tableau's default (`database`) where the
    /// workbook names none (`defaulted`); absent when the domain is blocked before one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<crate::semantic::ControlDomain>,
    /// The workbook names no domain and `domain` is Tableau's default: all values in the data
    /// source. Measured on two drop-downs, one list and two sliders, all of one sample.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub defaulted: bool,
    /// A control that shows the filter is a slider
    /// ([`FilterDrivers::slider`](crate::semantic::FilterDrivers::slider)). What a slider over
    /// relevant members lists is not established, so the domain gate does not judge one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slider: bool,
    /// The query that lists the domain; absent when `blockers` is not empty or `measures` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<DomainQuery>,
    /// The static domain of a wired Measure Names control, in Tableau's listing order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measures: Option<Vec<NamedMember>>,
    /// The domain as a query module over the worksheet's inputs but the control's own, which it
    /// never reads; absent when `query` is, and when the worksheet has no module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<QueryModule>,
    /// Why the domain has no query. A blocked domain does not block the worksheet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<Blocker>,
}

/// What a filter control lists.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ControlListing {
    /// Members of a dimension: the distinct values of the domain query's column, null
    /// included, in ascending order with null first.
    Members,
    /// The bounds of a range: the lowest and highest non-null value of the domain query's
    /// column.
    Range,
}

/// The query that lists a control's domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DomainQuery {
    /// The query: emitted like a worksheet's.
    pub plan: QueryPlan,
    /// The result column ([`ResultColumn::name`]) whose values are the domain.
    pub column: String,
    /// How the query is formed.
    pub form: DomainForm,
}

/// How a domain query is formed from the worksheet's plan.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DomainForm {
    /// The column grouped alone over the model table, under no worksheet filter: the data
    /// source filters apply through the table.
    Database,
    /// The column grouped alone under the worksheet's dimension and context filters but the
    /// control's own.
    Rows,
    /// The worksheet's query without the control's own filter (members), or without its
    /// measure filters (range): the domain is read from the marks.
    Marks,
}

/// The query whose one value a parameter opens on ([`PlanInput::Parameter::opening`]): the
/// field Tableau reads the parameter's value from when the workbook opens, grouped alone over
/// its data source's model table, under no worksheet filter (the data source filters apply
/// through the table). Its result is the parameter's opening value when it is exactly one row
/// with a value that is not null and is in the parameter's domain; any other result opens the
/// parameter on no value, and every query that reads it refuses by `parameter:fieldDefault`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpeningQuery {
    /// The query: emitted like a worksheet's.
    pub plan: QueryPlan,
    /// The result column ([`ResultColumn::name`]) whose value is the opening value.
    pub column: String,
}

/// What one parameter changes in a worksheet's plan. The plan is made for one state of the
/// dashboard; this says how the plan for another value of the parameter differs. Tableau's
/// clock is recorded the same way, as an input with an open domain: `clock:TODAY` and
/// `clock:NOW`, valued at the reading the plan was made under; a result that reads
/// `clock:TODAY` changes when the date does, one that reads `clock:NOW` on every query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParameterEffect {
    /// The parameter's field, or `clock:TODAY` or `clock:NOW`.
    pub parameter: NodeId,
    /// Its value in the state planned.
    pub value: Literal,
    /// The values a viewer can choose.
    pub domain: ParameterDomain,
    /// The strongest effect of any use: [`ParameterEffectKind::Shape`] over
    /// [`ParameterEffectKind::Column`] over [`ParameterEffectKind::Literal`].
    pub effect: ParameterEffectKind,
    /// Where the worksheet reads the parameter, sorted.
    pub uses: Vec<ParameterUse>,
}

/// One place a worksheet reads a parameter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParameterUse {
    /// The part of the plan.
    pub site: ParameterSite,
    /// What another value changes there.
    pub effect: ParameterEffectKind,
}

/// The part of a worksheet's plan a parameter is read in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ParameterSite {
    /// A dimension of the view (a group-by column), by column instance.
    GroupBy {
        /// The column instance.
        instance: NodeId,
    },
    /// A filter.
    Filter {
        /// The semantic filter.
        filter: NodeId,
    },
    /// A measure, with the level-of-detail values it uses, by column instance.
    Measure {
        /// The column instance.
        instance: NodeId,
    },
    /// The parameter itself, shown on the view (a shelf or the marks card) as a column of the
    /// result, by column instance.
    Shown {
        /// The column instance.
        instance: NodeId,
    },
}

/// What another value of a parameter changes in one part of a plan.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ParameterEffectKind {
    /// Only literals: the query text is the same for every value but for the literal.
    Literal,
    /// The physical column: the design has one model column per value of a list domain, named
    /// for the value, and the query reads the one for the current value.
    Column,
    /// The plan's shape: another value can select another branch, column, expression or filter,
    /// or make the worksheet block; the worksheet must be planned again for it.
    Shape,
}

/// The values a viewer can give a parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ParameterDomain {
    /// Any value of the parameter's type.
    Any,
    /// One of these values, in the workbook's order.
    List {
        /// The values.
        values: Vec<Literal>,
    },
    /// A value between the bounds (inclusive), on the step when there is one.
    Range {
        /// The lower bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<Literal>,
        /// The upper bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<Literal>,
        /// The step.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<Literal>,
    },
}

/// What a parameter's saved document does not hold, and what the plan writes instead
/// (`docs/spikes/parameters.md`, "Domains the document does not hold").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Unread {
    /// The construct: `parameter:fieldDomain` (the list or the range's bounds are a field's
    /// values when the workbook opens; the domain is written [`ParameterDomain::Any`]),
    /// `parameter:emptyList` (a list with no members: Tableau offers no other value; the
    /// domain is written as the saved value alone), `parameter:fieldDefault` (the value is a
    /// field's when the workbook opens, which the document does not hold: the app opens on the
    /// value of the input's [`OpeningQuery`] where it has one; otherwise every worksheet that
    /// reads it is blocked by the same construct, and the app's control is a placeholder) or
    /// `parameter:default` (the saved value is outside the domain: every worksheet that reads
    /// it is blocked by the same construct, and the app's control is a placeholder).
    pub construct: String,
    /// The field Tableau reads it from when the workbook opens, as the workbook writes it
    /// (`[data source].[name]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// What is not read, and what the plan writes instead.
    pub message: String,
}

/// A construct that keeps a worksheet from being planned.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Blocker {
    /// The planner's diagnostic code (`PLN…`).
    pub code: DiagnosticCode,
    /// The construct, as a short stable label (`parameter`, `contextFilter`, …).
    pub construct: String,
    /// The node the construct is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    /// What exactly is not supported.
    pub message: String,
}

/// The query that computes one worksheet's data.
///
/// Semantics: the rows of [`QueryPlan::table`] that pass the [`QueryPlan::filters`] are
/// grouped by [`QueryPlan::group_by`]; a group exists when it has at least one row (the
/// row-existence rule), whatever its measures; each measure is evaluated per group; the groups
/// whose measures fail a [`QueryPlan::measure_filters`] entry are removed; table calculations
/// run over the remaining groups; [`QueryPlan::result`] says which output column stands for
/// which column instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueryPlan {
    /// The model table the rows come from.
    pub table: String,
    /// The view's grain as model columns, in the order of the result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_by: Vec<ColumnRef>,
    /// The entries of [`QueryPlan::group_by`] that the query computes instead of reading a
    /// model column, in the order of `group_by`. Their columns name no model column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computed_dimensions: Vec<ComputedDimension>,
    /// The filters, sorted by filter id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<QueryFilter>,
    /// The values the query computes for entries of [`QueryPlan::filters`] instead of reading a
    /// model column, in the order of `filters`: each entry's filter keeps the rows where its
    /// value passes the filter's predicate. Their columns name no model column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computed_filters: Vec<ComputedFilter>,
    /// The filters on aggregated values (stage 6), sorted by filter id: they keep the groups
    /// whose measure passes, after the measures and before the table calculations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measure_filters: Vec<MeasureFilter>,
    /// The Measure Names control on an unpivoted result, wired or refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure_names: Option<MeasureNamesFilter>,
    /// The level-of-detail values the measures use, sorted by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lods: Vec<LodValue>,
    /// The measures, in the order of the result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<Measure>,
    /// Table calculations over the grouped result, in the order of the result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub table_calcs: Vec<TableCalcPlan>,
    /// Manual ranks added to the grouped result before table calculations run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub manual_ranks: Vec<ManualRank>,
    /// Table-calculation filters (stage 8): the rows of the grouped result whose table
    /// calculation passes, after every table calculation is computed. The rows that stay keep
    /// the values computed over all rows; never recomputed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub table_calc_filters: Vec<TableCalcFilter>,
    /// Dimensions that show their full range ("show missing values"). Tableau adds a row for
    /// every member of the range that has no data; the query adds none, and instead refuses
    /// (a query error naming the full range) unless every combination of the result's
    /// grouping columns with every member of each range already has a row, so that the range
    /// adds nothing whatever its bounds and scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub full_ranges: Vec<FullRange>,
    /// The entries of [`QueryPlan::group_by`] along which Tableau pads the view's series (an
    /// area chart's continuous axis, so that its series stack). When not empty, every
    /// combination of a value these columns hold in the grouped result with a combination of
    /// the other grouping columns' values in it has a row, its measures null where no group
    /// has it; a value the grouped result does not hold is not added. Padding comes after the
    /// measure filters and before the table calculations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub padded_along: Vec<ColumnRef>,
    /// The entries of [`QueryPlan::group_by`] along which Tableau pads the view's series where
    /// the query does not pad, because the view also computes something the padding is not
    /// planned beside (a table calculation, a measure filter, a computed dimension, missing
    /// values shown). The query refuses (a query error) unless the padding would add no row:
    /// every value these columns hold in the grouped result has a row with every combination
    /// of the other grouping columns' values in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dense_along: Vec<ColumnRef>,
    /// How a group's existence is decided.
    pub row_existence: RowExistence,
    /// Panes at different grains: when not empty, the result is the union of one grouped
    /// result per entry, each grouped by its own columns (a subset of
    /// [`QueryPlan::group_by`]) with only its own measures; the other grouping columns and
    /// measures are null in its rows, and the [`ResultSource::Grain`] column says which entry
    /// a row belongs to. Empty: one grouped result at [`QueryPlan::group_by`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grains: Vec<GrainSet>,
    /// The output columns, in order.
    pub result: Vec<ResultColumn>,
    /// The sets whose members the query's columns test, sorted by set: their membership is
    /// planned for the saved members (a derived column), which these actions can change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<SetDependency>,
    /// The text columns whose `MIN` or `MAX` a measure or level-of-detail value takes, each
    /// with the rank column ([`ColumnDefinition::Rank`]) that orders it as Tableau does,
    /// sorted by column: the extreme is the text at the extreme rank.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_ranks: Vec<TextRank>,
    /// The flag columns of the FIXED `MIN` and `MAX` of text that the model columns the query
    /// reads compute, sorted: the derive step takes the extreme in binary order, which is
    /// Tableau's under every collation only when the partition's non-null values are all one
    /// text, and sets the flag on each row of a partition whose binary minimum and maximum
    /// differ. The query refuses (a query error) when any row of the table has a flag set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undecided_extremes: Vec<ColumnRef>,
    /// The columns that order a header's members by a field, where the view's own rows do not
    /// give the field's value per member, sorted by instance. Each is a result column that no
    /// comparison with Tableau's summary data reads: the app orders the header by it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order_values: Vec<OrderValue>,
}

/// One member of a Measure Names control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NamedMember {
    /// The member id written in the result and read by the filter slot.
    pub id: String,
    /// The label shown by the control.
    pub label: String,
}

/// The control of the Measure Names column of an unpivoted result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureNamesFilter {
    /// The filter that lists the saved members.
    pub filter: NodeId,
    /// The Measure Names result column, in finished DAX.
    pub column: String,
    /// The control's domain, in its listing order.
    pub members: Vec<NamedMember>,
    /// Whether the query reads the control's state.
    pub wiring: MeasureNamesWiring,
}

impl MeasureNamesFilter {
    /// The domain's member ids, in its listing order.
    #[must_use]
    pub fn member_ids(&self) -> Vec<String> {
        self.members
            .iter()
            .map(|member| member.id.clone())
            .collect()
    }
}

/// How a Measure Names control relates to the worksheet's query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum MeasureNamesWiring {
    /// The query computes the domain and filters it by this input.
    Input {
        /// The filter input the query reads.
        input: FilterInputUse,
        /// The predicate in the planned state: all members or a nonempty list in domain order.
        predicate: FilterPredicate,
    },
    /// The query keeps its saved members and reads no input for this control.
    Refused {
        /// The control-level construct.
        construct: String,
        /// Why the control cannot be wired.
        message: String,
    },
}

impl MeasureNamesWiring {
    /// The query's use of the input and the predicate it holds.
    #[must_use]
    pub const fn input(&self) -> Option<(&FilterInputUse, &FilterPredicate)> {
        match self {
            Self::Input { input, predicate } => Some((input, predicate)),
            Self::Refused { .. } => None,
        }
    }
}

/// A header sorted by a field whose value per member the query returns as a column of its own
/// ([`QueryPlan::order_values`]): the sort's aggregate over the member's rows (with the
/// enclosing headers' members, for a nested sort), under the worksheet's filters, repeated on
/// every row of the member; null where the aggregate is null.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderValue {
    /// The result column's instance, which stands for nothing in the workbook.
    pub instance: NodeId,
    /// The sorted dimension's instance.
    pub header: NodeId,
    /// The instance the header is sorted by.
    pub using: NodeId,
    /// The headers enclosing it on its shelf that the value is computed within, outermost
    /// first: empty unless the sort is nested.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enclosing: Vec<NodeId>,
}

/// A header sorted by a field whose value per member the query does not return as a column of
/// its own ([`OrderValue`]), where the query's rows may not give it either, and why: the app
/// then orders the header by the rows' order wherever their values do not give the order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderValueLeftOut {
    /// The sorted dimension's instance.
    pub header: NodeId,
    /// The instance the header is sorted by.
    pub using: NodeId,
    /// What leaves the value out (`orderValue:<reason>`), on the header.
    pub reason: Blocker,
}

/// A query-local rank for an addressing dimension that uses a manual order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManualRank {
    /// The model column of the grouped dimension, copied or derived.
    pub column: ColumnRef,
    /// The query-local column's name.
    pub name: String,
    /// Members in order of rank, starting at one. Other members have no rank.
    pub members: Vec<Literal>,
}

/// A text column and the rank column that orders it by the workbook's collation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRank {
    /// The text column.
    pub column: ColumnRef,
    /// Its rank: equal for values the collation counts as one, null for a null value.
    pub rank: ColumnRef,
}

/// A set a query depends on, and what can change its members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetDependency {
    /// The set field.
    pub set: NodeId,
    /// The set actions that change its members, sorted; empty when only the workbook does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NodeId>,
}

/// A dimension the query computes: a row-level value that reads a parameter whose values are
/// too many for a model column per value. Its value for a row is [`ComputedDimension::expr`]
/// over the row's values of [`ComputedDimension::reads`], with the parameters' values of the
/// state planned; the rows are grouped by it as by a model column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputedDimension {
    /// The name [`QueryPlan::group_by`] and the result use for it; no model column has it.
    pub column: ColumnRef,
    /// The model columns it reads, none of which depends on a parameter.
    pub reads: Vec<ColumnRef>,
    /// Its value, over the columns of `reads` and parameters' values only.
    pub expr: TypedExpr,
}

/// A filter's value the query computes: a row-level value that reads a parameter whose
/// values are too many for a model column per value. A [`QueryFilter`] on
/// [`ComputedFilter::column`] keeps the rows where [`ComputedFilter::expr`], over the row's
/// values of [`ComputedFilter::reads`] and the parameters' values of the state planned,
/// passes the filter's predicate, as a model column's value would: a condition kept where it
/// is true (a null keeps none), or the value of a filtered field under its members or range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputedFilter {
    /// The name the filter uses for it; no model column has it.
    pub column: ColumnRef,
    /// The model columns it reads, none of which depends on a parameter.
    pub reads: Vec<ColumnRef>,
    /// The value, over the columns of `reads` and parameters' values only.
    pub expr: TypedExpr,
}

/// One grain of a query whose panes are at different grains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GrainSet {
    /// The grouping columns, in the order of [`QueryPlan::group_by`]; may be empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_by: Vec<ColumnRef>,
    /// The measures evaluated at this grain, by name, in the order of [`QueryPlan::measures`].
    /// In a view of layers with table calculations, where every grain has the plan's grouping
    /// and Measure Names names some layer, the layers share one grouping and its table
    /// calculations: each grain then lists what its layer shows, measures and table
    /// calculations (by [`TableCalcPlan::name`]), and the others are null on its rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<String>,
    /// The worksheet's panes drawn at this grain, by pane index in document order, sorted.
    /// The marks card for all panes (index 0) is listed only in a view of one pane, where it
    /// is the pane. Two grains with the same grouping columns and measures are copies:
    /// Tableau lists each mark once per layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<usize>,
    /// The value of Measure Names on this grain's rows, in a view whose layers Measure Names
    /// names: the layer shows Measure Names on its marks card (or every layer does) without
    /// Measure Values on its axis, and is named by the oracle field of its one axis measure.
    /// Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure_names: Option<String>,
    /// Whether this grain is the layer that draws Measure Values on its axis, in a view of
    /// layers ([`GrainSet::measure_names`] or this set on some grain): its rows are unpivoted
    /// over the members, and hold beside them only the measures this layer draws (on its marks
    /// card or on the marks card for all panes); a member's own column, where another layer
    /// draws it, is in [`GrainSet::absent`] here. A grain of such a view that is neither
    /// named nor this layer is an unnamed layer: its rows hold no Measure Names and every
    /// measure of the view (with table calculations, those its [`GrainSet::measures`] lists).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measure_values: bool,
    /// The result columns, by name, that read a grouping column of this grain but whose field
    /// instance none of this grain's panes shows, and on the layer of Measure Values the members'
    /// own columns it does not draw: they are null on this grain's rows. Two fields of a view
    /// can be one physical column (a dimension and a copy of it, or calculations that fold to the
    /// same constant and share a derived column); a result column belongs to its field instance
    /// and the panes that show it, not to the column it reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent: Vec<String>,
    /// The measures of this grain (keys, by name, each in [`GrainSet::measures`]) whose value
    /// on this grain's rows is another measure of [`QueryPlan::measures`] (the value): a result
    /// measure whose expression depends on the grain, as a generated coordinate on the layers
    /// of a map at two levels (each level's own geocode, not an aggregate of the finer one's).
    /// The value is evaluated under the key's name; it is numeric and of the key's type, is
    /// listed in no grain's measures, and no result column reads it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub computed_by: BTreeMap<String, String>,
}

/// A filter of a query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueryFilter {
    /// The semantic filter.
    pub filter: NodeId,
    /// Its order-of-operations stage.
    pub stage: Stage,
    /// The filtered column.
    pub column: ColumnRef,
    /// What it keeps, in the workbook's saved state.
    pub predicate: FilterPredicate,
    /// Whether the viewer can change it through a filter control this worksheet shows; the
    /// predicate is then the default state. A filter sharing the control's group on another
    /// worksheet is set by the same control (its `origin` is `control` and its `input` names
    /// the control) but is not interactive here: the control lists its values on its own
    /// worksheet only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive: bool,
    /// Where the filter's state comes from.
    #[serde(default, skip_serializing_if = "FilterOrigin::is_workbook")]
    pub origin: FilterOrigin,
    /// The parameter whose value is the predicate's one member ([`FilterPredicate::In`] or
    /// [`FilterPredicate::NotIn`] of one value, rule P5) or the one bound of a
    /// [`FilterPredicate::Range`]: a query template writes that member or bound as the
    /// parameter's slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter: Option<NodeId>,
    /// The expression of the clock the predicate's one member or one bound is computed from
    /// (`YEAR(TODAY())`, `DATEADD('day', -30, TODAY())`, `TODAY()` less a day for a strict
    /// `<`): the query writes this expression, the clock in it as its slot, where it would
    /// write the value, which is the expression's value under the plan's reading. The member
    /// or bound is never null, and of the column's type or a date against a date-time column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed: Option<TypedExpr>,
    /// The filter input whose state the predicate is in a query template; absent for a filter
    /// no viewer changes, and for one a parameter or the clock sets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<FilterInputUse>,
    /// The rank column ([`ColumnDefinition::Rank`]) that orders the filtered text column as
    /// the workbook's declared collation does, for a predicate that holds runs of text
    /// ([`ValueSpan`] or a [`FilterPredicate::Range`] with text bounds): the query compares
    /// ranks, not the model's case-insensitive text. Absent for every other predicate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<ColumnRef>,
}

/// Where a filter's state in the planned dashboard state comes from: what a later phase needs
/// to tell which parts of a query a viewer can change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum FilterOrigin {
    /// A filter saved in the workbook that no control or action changes.
    #[default]
    Workbook,
    /// A filter shown as a control: the predicate is the control's saved state.
    Control,
    /// A filter set by filter actions: the predicate is its state with the saved selection
    /// (or none).
    Action {
        /// The actions, sorted.
        actions: Vec<NodeId>,
    },
    /// A filter set by the Viz in Tooltip action of the worksheets whose tooltips show this
    /// one: hovering a mark of a host filters this worksheet to that mark. Planned as the
    /// worksheet shows outside a tooltip, unfiltered.
    Tooltip {
        /// The worksheets whose tooltips show this one, sorted.
        hosts: Vec<NodeId>,
    },
    /// A filter set by a step of an oracle scenario, replacing the worksheet's own.
    Scenario,
}

impl FilterOrigin {
    /// Whether this is [`FilterOrigin::Workbook`].
    #[must_use]
    pub const fn is_workbook(&self) -> bool {
        matches!(self, Self::Workbook)
    }
}

/// A filter on an aggregated value (stage 6): a group of the view is kept when its measure
/// passes the predicate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureFilter {
    /// The semantic filter.
    pub filter: NodeId,
    /// The measure tested ([`Measure::name`]); it need not be a result column.
    pub measure: String,
    /// What it keeps: [`FilterPredicate::Range`], [`FilterPredicate::In`] with only null,
    /// [`FilterPredicate::Empty`] or [`FilterPredicate::All`].
    pub predicate: FilterPredicate,
    /// Whether the viewer can change it through a filter control.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive: bool,
    /// Where the filter's state comes from.
    #[serde(default, skip_serializing_if = "FilterOrigin::is_workbook")]
    pub origin: FilterOrigin,
    /// The filter input whose state the predicate is in a query template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<FilterInputUse>,
}

/// A table-calculation filter (stage 8): keeps the rows of the result whose value of a table
/// calculation, or of a measure the filtered instance computes (a percent of total), passes
/// the predicate. It runs after every table calculation, so it changes no value of a row that
/// stays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TableCalcFilter {
    /// The semantic filter.
    pub filter: NodeId,
    /// The value tested: a [`TableCalcPlan::name`], or a [`Measure::name`] when the filtered
    /// instance's value is a measure, or the name of [`Self::column`]. It need not be a result
    /// column.
    pub calc: String,
    /// The grouping column tested, for hidden members of a dimension: their marks are removed
    /// after every table calculation, and every value is computed with them. Absent when the
    /// value tested is `calc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<ColumnRef>,
    /// What it keeps: [`FilterPredicate::In`], [`FilterPredicate::NotIn`] (null only when
    /// listed), [`FilterPredicate::Range`], [`FilterPredicate::Empty`] or
    /// [`FilterPredicate::All`].
    pub predicate: FilterPredicate,
    /// Whether the viewer can change it through a filter control.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive: bool,
    /// Where the filter's state comes from.
    #[serde(default, skip_serializing_if = "FilterOrigin::is_workbook")]
    pub origin: FilterOrigin,
}

/// A grouping column that shows its full range: an integer date part whose members are
/// `first..=last` whatever the data (the widest range Tableau could add).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FullRange {
    /// The grouping column, one of [`QueryPlan::group_by`].
    pub column: ColumnRef,
    /// The first member.
    pub first: i64,
    /// The last member.
    pub last: i64,
}

/// What a query filter keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum FilterPredicate {
    /// Rows whose value is one of these, or lies in one of `ranges`.
    In {
        /// The values, sorted.
        values: Vec<Literal>,
        /// Runs of members in the column's order, sorted and disjoint; none holds a value of
        /// `values`. A run never holds null.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ranges: Vec<ValueSpan>,
    },
    /// Rows whose value is none of these and lies in none of `ranges`.
    NotIn {
        /// The values, sorted.
        values: Vec<Literal>,
        /// As for [`FilterPredicate::In`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ranges: Vec<ValueSpan>,
    },
    /// Rows whose value lies between the bounds, both inclusive; an absent bound does not
    /// limit. Null fails the bounds, and is kept only with `keepNull`; with neither bound, the
    /// predicate keeps the rows that are not null (and, with `keepNull`, every row).
    Range {
        /// The lower bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<Literal>,
        /// The upper bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<Literal>,
        /// Whether null passes.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_null: bool,
    },
    /// No row.
    Empty,
    /// Rows whose values of the filter's column and of `with`, in that order, form one of
    /// `rows` (with `exclude`, form none of them): what a filter action keeps on a target when
    /// several fields of the selected marks are mapped. Never null: a tuple with a null is not
    /// planned. As a filter input's state, `with` is empty: the slot form carries the columns.
    Tuples {
        /// The columns after the filter's own, in order; non-empty in a query filter.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        with: Vec<ColumnRef>,
        /// The tuples, one value per column (the filter's column first), sorted and distinct.
        rows: Vec<Vec<Literal>>,
        /// Whether the rows whose values form none of `rows` are kept instead.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exclude: bool,
    },
    /// Every row: a filter the viewer can change that, in this state, keeps everything. It is
    /// recorded for its origin; the engines apply nothing for it.
    All,
    /// A top-N filter: the rows whose value is one of the `count` values of the column that
    /// rank first by a measure, descending, where the measure is evaluated per value of the
    /// column over the rows that pass the query filters `within` only. A value with a blank
    /// measure ranks last; values that tie are ranked by the value itself, ascending, so at most
    /// `count` values are kept.
    Top {
        /// N.
        count: u64,
        /// The parameter whose value in this state is N, when a parameter sets it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count_parameter: Option<NodeId>,
        /// The measure that ranks the values: the column instance of a [`Measure`] of the
        /// query ([`Measure::instance`]), which the result need not show.
        by: NodeId,
        /// The query filters the ranking is computed under, sorted: the context filters.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        within: Vec<NodeId>,
    },
}

impl FilterPredicate {
    /// The rows whose value is one of `values`.
    #[must_use]
    pub const fn members(values: Vec<Literal>) -> Self {
        Self::In {
            values,
            ranges: Vec::new(),
        }
    }

    /// The rows whose value is none of `values`.
    #[must_use]
    pub const fn not_members(values: Vec<Literal>) -> Self {
        Self::NotIn {
            values,
            ranges: Vec::new(),
        }
    }

    /// The rows whose values form one of `rows`.
    #[must_use]
    pub const fn tuples(with: Vec<ColumnRef>, rows: Vec<Vec<Literal>>) -> Self {
        Self::Tuples {
            with,
            rows,
            exclude: false,
        }
    }
}

/// A run of members in a column's order, both ends inclusive ([`FilterPredicate::In`]); never
/// holds null.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ValueSpan {
    /// The first member.
    pub min: Literal,
    /// The last member.
    pub max: Literal,
}

/// A level-of-detail value used by the query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LodValue {
    /// The name measures refer to ([`ExprNode::Lod`]); unique in the query.
    pub name: String,
    /// The calculated field holding the expression.
    pub calc: NodeId,
    /// FIXED, INCLUDE or EXCLUDE.
    pub kind: LodKind,
    /// The expression's own dimensions, as model columns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dimensions: Vec<ColumnRef>,
    /// The combined grain minus the view's grain: the columns an aggregate of the value
    /// iterates within a view cell, besides the cell itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub iterate: Vec<ColumnRef>,
    /// How the value is computed.
    pub realization: LodRealization,
}

/// How a level-of-detail value is computed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum LodRealization {
    /// A static FIXED value precomputed in a derived column.
    Column {
        /// The column.
        column: ColumnRef,
    },
    /// Computed in the query: the body aggregated in the context of one combination of the
    /// combined grain, after the filters of stages up to 4, with the grouping of `remove`
    /// removed (EXCLUDE) and the stage-4 filters on those columns applied again.
    Query {
        /// The aggregate body.
        body: TypedExpr,
        /// Grouping columns of the view the expression excludes.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remove: Vec<ColumnRef>,
        /// Filters with an input that keeps every row in the workbook's saved state, whose
        /// column is removed as well, but only in a state where the input does not keep every
        /// row: each is written as its own optional `REMOVEFILTERS` after `remove`, so the
        /// saved state's text is the text without inputs. In filter order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remove_where_filtered: Vec<NodeId>,
        /// The filters re-applied after removing the grouping, sorted.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reapply: Vec<NodeId>,
    },
}

/// A measure of a query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Measure {
    /// The measure's name; unique in the query and distinct from every model column name.
    pub name: String,
    /// The column instance it computes.
    pub instance: NodeId,
    /// The definition: an aggregate-level expression.
    pub expr: TypedExpr,
}

/// A table calculation over the grouped result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TableCalcPlan {
    /// The output name; unique in the query.
    pub name: String,
    /// The column instance it computes.
    pub instance: NodeId,
    /// What it computes.
    pub function: TableCalcFunction,
    /// The value it is computed over: a measure or an earlier table calculation, by name;
    /// empty for a function of the position only ([`TableCalcFunction::Index`],
    /// [`TableCalcFunction::Size`], [`TableCalcFunction::First`],
    /// [`TableCalcFunction::Last`]) and for [`TableCalcFunction::Expression`].
    pub measure: String,
    /// The addressing columns: the order within a partition, ascending.
    pub order_by: Vec<ColumnRef>,
    /// The rank columns ([`ColumnDefinition::Rank`]) among `order_by`, each before the text
    /// column it orders. The query refuses a row whose rank is null: the position Tableau
    /// gives a null text member is not established.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranks: Vec<ColumnRef>,
    /// The text columns among `order_by` whose members Tableau shows by aliases, which its
    /// default order follows: each is ordered by a rank of the alias text
    /// ([`ColumnDefinition::Rank`] with aliases). The query refuses a result where two marks of
    /// different members share that rank (an alias equal to another member's text), whose
    /// order Tableau gives is not established.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliased: Vec<AliasedColumn>,
    /// The partitioning columns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partition_by: Vec<ColumnRef>,
    /// The rows of the partition a window function aggregates, relative to the current one;
    /// absent for the whole partition. Only for the `window*` functions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<WindowFrame>,
    /// The offset from the current row along the addressing order, for
    /// [`TableCalcFunction::Lookup`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// Whether a rank orders the values descending (largest first).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub descending: bool,
    /// The calculation's custom sort: the addressing ordered by a measure's value at the mark
    /// instead of by its columns. Absent for the addressing's own order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<AddressingSort>,
    /// The value of a [`TableCalcFunction::Expression`]: a scalar expression over
    /// [`ExprNode::Cell`]s and literals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<TypedExpr>,
    /// The columns of a domain Tableau completes before this calculation, which depends on
    /// positions: every combination of their members becomes a row that holds no data and
    /// counts for a position. The query has no such rows, so it refuses unless the result
    /// already holds every combination of the members these columns hold in it. Empty: no
    /// completed domain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completed: Vec<ColumnRef>,
}

/// A text column a table calculation's addressing orders by its members' aliases
/// ([`TableCalcPlan::aliased`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AliasedColumn {
    /// The text column.
    pub column: ColumnRef,
    /// The rank of its alias text that orders it ([`ColumnDefinition::Rank`] with aliases).
    pub rank: ColumnRef,
}

/// A table calculation's custom sort ([`TableCalcPlan::sort`]). The query refuses a null
/// value, whose place Tableau's sort decides, and, unless [`Self::ties`] gives their order, two
/// marks of a partition with the same value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddressingSort {
    /// The measure sorted by, by name (a hidden measure of the calculation).
    pub measure: String,
    /// Whether the largest value comes first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub descending: bool,
    /// The order Tableau gives marks with the same value, where it is established: the
    /// addressing's own order (a text addressing by its rank,
    /// [`TableCalcPlan::ranks`]), in this direction. Absent, the query refuses ties.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ties: Option<TieOrder>,
}

/// The direction of the addressing's order among marks with the same sort value
/// ([`AddressingSort::ties`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TieOrder {
    /// The addressing's order, ascending.
    Ascending,
    /// The addressing's order, descending.
    Descending,
}

/// The rows of a partition a window aggregates: from `start` to `end`, inclusive, clipped to
/// the partition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WindowFrame {
    /// The first row.
    pub start: FrameBound,
    /// The last row.
    pub end: FrameBound,
}

/// One end of a [`WindowFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum FrameBound {
    /// The first row of the partition.
    First,
    /// The last row of the partition.
    Last,
    /// The row `offset` rows from the current one (negative: before it).
    Current {
        /// The offset.
        offset: i64,
    },
}

/// A table-calculation function. Every function but [`TableCalcFunction::Expression`] reads
/// the partition in the addressing order; a null value still occupies its row (it counts for
/// positions and offsets), and aggregates skip it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum TableCalcFunction {
    /// The running sum from the first row of the partition to the current one.
    RunningSum,
    /// `WINDOW_SUM`: the sum of the frame's non-null values; null when there are none.
    WindowSum,
    /// `WINDOW_AVG`: the mean of the frame's non-null values.
    WindowAvg,
    /// `WINDOW_MIN`.
    WindowMin,
    /// `WINDOW_MAX`.
    WindowMax,
    /// `WINDOW_COUNT`: the number of non-null values; zero when there are none.
    WindowCount,
    /// `WINDOW_MEDIAN`.
    WindowMedian,
    /// `WINDOW_STDEV`: the sample standard deviation; null for fewer than two values.
    WindowStdev,
    /// `WINDOW_STDEVP`: the population standard deviation.
    WindowStdevp,
    /// `WINDOW_VAR`: the sample variance; null for fewer than two values.
    WindowVar,
    /// `WINDOW_VARP`: the population variance.
    WindowVarp,
    /// `INDEX()`: the row's position in the partition, from 1.
    Index,
    /// `SIZE()`: the number of rows in the partition.
    Size,
    /// `FIRST()`: the offset from the current row to the first (zero or negative).
    First,
    /// `LAST()`: the offset from the current row to the last (zero or positive).
    Last,
    /// `LOOKUP`: the value [`TableCalcPlan::offset`] rows away; null outside the partition.
    Lookup,
    /// `RANK`: competition rank (1, 2, 2, 4) of the non-null values; null for a null value.
    Rank,
    /// `RANK_DENSE`: dense rank (1, 2, 2, 3).
    RankDense,
    /// `RANK_MODIFIED`: modified competition rank (1, 3, 3, 4).
    RankModified,
    /// `RANK_UNIQUE`: ties broken by the addressing order (1, 2, 3, 4).
    RankUnique,
    /// A scalar expression of other cells of the same row ([`TableCalcPlan::expr`]).
    Expression,
}

/// How a query decides that a group exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowExistence {
    /// The rule.
    pub rule: ExistenceRule,
    /// The helper output column that carries the rule (for [`ExistenceRule::Rows`], the
    /// group's row count after the filters). Removed from the result.
    pub column: String,
}

/// When a group of the view exists.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ExistenceRule {
    /// When at least one row passes the filters, whatever its measures: Tableau's rule.
    Rows,
    /// When at least one measure is not null: the default of a grouped DAX query. Not
    /// Tableau's rule; only produced deliberately, to check that the value gate catches it.
    Measures,
}

/// An output column of a query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResultColumn {
    /// The output name.
    pub name: String,
    /// The column instance it stands for.
    pub instance: NodeId,
    /// The instance's field id in the oracle capture (`[data source].[instance name]`).
    pub oracle_field: String,
    /// The value type.
    pub value_type: ScalarType,
    /// Where the value comes from.
    pub source: ResultSource,
}

/// Where a result column's value comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ResultSource {
    /// A grouping column.
    GroupBy {
        /// The column.
        column: ColumnRef,
    },
    /// A measure, by name.
    Measure {
        /// The measure.
        name: String,
    },
    /// A table calculation, by name.
    TableCalc {
        /// The table calculation.
        name: String,
    },
    /// A parameter shown on the view: its value in the state planned, the same on every row.
    /// The query returns it as a constant column; it neither groups nor aggregates.
    Parameter {
        /// The parameter's field.
        parameter: NodeId,
        /// Its value in this state.
        value: Literal,
        /// The view reads the parameter only as the value of a reference line, band or
        /// distribution, never on a shelf or the marks card. Tableau's summary data has a column
        /// for such a parameter in some views and not in others, and no attribute of the
        /// workbook observed so far tells which (`docs/spikes/parameters.md`, P8), so the value
        /// gate compares the column where the summary data has it and leaves it out where it
        /// does not.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reference_line_only: bool,
    },
    /// Measure Names: which member of [`ResultSource::MeasureValues`] the row holds, as the
    /// member's [`MeasureValuesMember::name`], with a Measure Values column; in a view of
    /// layers, on the rows of a named layer that layer's [`GrainSet::measure_names`], on the
    /// rows of the Measure Values layer the member's name, and on an unnamed layer's rows null.
    MeasureNames,
    /// Measure Values: the result is unpivoted, one row per row of the grouped result and
    /// member, in member order; this column holds the member's value and the
    /// [`ResultSource::MeasureNames`] column its name. Every other column repeats.
    MeasureValues {
        /// The members, in the order of the Measure Names filter's members, by instance id.
        members: Vec<MeasureValuesMember>,
    },
    /// The grain of the row: its 1-based position in [`QueryPlan::grains`]. Only in a query
    /// with grains, whose rows it tells apart (a null dimension cannot: it may be a coarser
    /// grain's row or a finer grain's null member). Not a Tableau column: the column's
    /// instance is the worksheet and its oracle field is empty, and the value gate ignores it.
    Grain,
}

/// One member of Measure Values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureValuesMember {
    /// The value of Measure Names in the member's rows: the member instance's field id in the
    /// oracle capture (`[data source].[instance name]`), as Tableau reports it.
    pub name: String,
    /// The member's readable name, for display.
    pub label: String,
    /// The member's column instance.
    pub instance: NodeId,
    /// Where the member's value comes from: a measure or a table calculation.
    pub source: ResultSource,
}
