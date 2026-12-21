//! Filters with their order-of-operations stage.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

use super::{Calc, ResolvedField, Stage};

/// The node kind of a filter that a scenario step sets: the dashboard state after the step,
/// not a filter saved in the workbook.
pub const SCENARIO_FILTER: NodeKind = NodeKind::new("scnfilter");

/// The node kind of the filter an on-select filter action sets on a target that saved none:
/// added by the planner, keeping every row until a selection sets it, so that every target's
/// filter is a filter input of the saved state.
pub const ACTION_FILTER: NodeKind = NodeKind::new("actfilter");

/// A filter: on an extract, a data source or a worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilterInfo {
    /// The source filter's id.
    pub id: NodeId,
    /// What it belongs to.
    pub scope: FilterScope,
    /// The filtered field.
    pub field: ResolvedField,
    /// What it keeps.
    pub kind: FilterKind,
    /// When it applies; absent when it cannot be decided (a diagnostic says why).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
    /// Marked as a context filter.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub context: bool,
    /// Hides the members it removes (`kind='hide'`): their marks go after every table
    /// calculation (stage [`Stage::TableCalcFilter`]), so they still count in a total.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// What can change it.
    pub drivers: FilterDrivers,
    /// Fields named by the filter's condition, top-N expression or count, beyond its own field;
    /// sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<NodeId>,
    /// The worksheet filter's group (`filter-group`): worksheet filters with the same group are
    /// one filter shared by several worksheets, so a change to one is a change to all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// What it keeps in the workbook's saved state, when a state of a filter input has
    /// replaced `kind`; absent when `kind` is the saved state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<FilterKind>,
    /// How the group is defined, for a categorical filter with no selection on a set or group
    /// (the set itself on the Filters shelf, [`FilterKind::Other`] with an empty function);
    /// absent for every other filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_form: Option<GroupForm>,
    /// The condition of a condition filter ([`FilterKind::Condition`]) parsed, its references
    /// to fields of the filter's data source and to parameters resolved, and classified, as a
    /// calculated field's formula is; absent for every other filter and when the filter's data
    /// source is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Box<Calc>>,
}

/// How a `<group>` is defined, as written: what a set or group on the Filters shelf with no
/// selection keeps follows from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupForm {
    /// The root function of the group's definition (`groupfilter@function`: `end` for a top N,
    /// `filter` for a condition, `union`, `except`, `member`, …); absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    /// The dialog that built it (`user:ui-builder`: `filter-group` for a set, `lasso-group`
    /// for marks grouped in a view); absent when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder: Option<String>,
}

/// What a filter belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum FilterScope {
    /// An extract filter: rows not in the extract.
    Extract {
        /// The data source name.
        datasource: String,
    },
    /// A data source filter: applies to every worksheet using the data source.
    DataSource {
        /// The data source name.
        datasource: String,
    },
    /// A worksheet filter.
    Worksheet {
        /// The worksheet's id.
        worksheet: NodeId,
    },
}

/// What a filter keeps, as far as the source IR says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum FilterKind {
    /// A categorical selection of members.
    Members {
        /// Keep all, keep the listed members, or drop them.
        mode: MemberMode,
        /// The members, as written (string members keep their quotes), in document order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        members: Vec<String>,
        /// Runs of members kept or dropped with `members`, each from one member to another in
        /// the field's order, in document order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ranges: Vec<MemberSpan>,
    },
    /// A categorical range of members, from one to another in the field's order.
    MemberRange {
        /// The first member, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        /// The last member, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// A quantitative range.
    Range {
        /// The lower bound, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<String>,
        /// The upper bound, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<String>,
        /// Which values are kept (`in-range`, `all`, `non-null`, …), as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        included_values: Option<String>,
    },
    /// A date range relative to an anchor (by default, today).
    RelativeDate {
        /// The period unit, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        period: Option<String>,
        /// The first period, relative to the anchor.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first: Option<i64>,
        /// The last period, relative to the anchor.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last: Option<i64>,
        /// The anchor date; absent means today.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor: Option<String>,
        /// Whether the dates of the last period after the anchor are kept (`include-future`);
        /// `false` cuts the window at the anchor ("year to date").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_future: Option<bool>,
        /// Whether null dates are kept (`include-null`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_null: Option<bool>,
    },
    /// The top or bottom N members by an expression.
    TopN {
        /// Top or bottom.
        end: TopEnd,
        /// N as written: a number, or a parameter reference.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<String>,
        /// The parameter that sets N.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count_parameter: Option<NodeId>,
        /// The ranking expression, as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// The ranking's direction (`DESC`, `ASC`), as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<String>,
        /// What N counts (`records`), as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        units: Option<String>,
        /// The root function of the selection that is ranked, as written: `level-members` when
        /// every member of the level is ranked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ranked: Option<String>,
    },
    /// Members for which a condition holds.
    Condition {
        /// The condition, as written.
        expression: String,

        /// The root function of the selection the condition is tested on, as written:
        /// `level-members` when it is every member of the level; absent when the selection has
        /// no child or several.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tested: Option<String>,
    },
    /// The rows whose values of `fields` form one of `tuples` (with `exclude`, none of them):
    /// what a filter action keeps on a target when marks of its source are selected (from an
    /// oracle scenario's mark selection), or a selection of marks the workbook saves ("Keep
    /// Only" or "Exclude" on marks).
    Tuples {
        /// The fields, each with the target worksheet's instance of it, in the selection's
        /// column order: for an action, the filter's own field first; for a saved selection,
        /// the levels in the order an exclusion lists them, or a kept selection's first mark.
        fields: Vec<ResolvedField>,
        /// One member per field, as a member is written (strings quoted, `%null%` for null),
        /// one tuple per distinct selected mark, sorted.
        tuples: Vec<Vec<String>>,
        /// Whether the rows whose values form none of `tuples` are kept instead.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exclude: bool,
    },
    /// A selection tree the resolver does not interpret; the root function as written.
    Other {
        /// The root function.
        function: String,
    },
}

/// A run of members of a categorical filter, from one member to another in the field's order,
/// both as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemberSpan {
    /// The first member.
    pub from: String,
    /// The last member.
    pub to: String,
}

/// How a categorical filter treats its members.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum MemberMode {
    /// Every member.
    All,
    /// No member.
    None,
    /// Only the listed members.
    Include,
    /// Every member except the listed ones.
    Exclude,
}

/// The end of a top-N filter.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum TopEnd {
    /// The highest N.
    Top,
    /// The lowest N.
    Bottom,
}

/// What can change a filter at run time. A filter with none of these is static.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilterDrivers {
    /// Parameters it depends on, through its field, condition, count or expression; sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<NodeId>,
    /// Actions that set it, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NodeId>,
    /// Shown as a filter control the viewer can change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub control: bool,
    /// Which values the control lists, as the workbook says: the dashboard zone's `values`,
    /// else the worksheet's filter card's `values`. Absent when neither says it, or with no
    /// control. The filter's `ui-domain` is not read: it is not what the control lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<ControlDomain>,
    /// What a zone or card writes as the control's `values` when `domain` is absent and it is
    /// none of the [`ControlDomain`]s (for example `cascading`): the workbook names a listing
    /// this model does not read, so Tableau's default does not apply. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown_domain: Option<String>,
    /// Every control that shows the filter takes exactly one member and offers no "(All)": a
    /// single-value list (`mode='radiolist'`) with `show-all='false'` on the worksheet's
    /// filter card, and no dashboard zone (whose `show-all` is not read). Every state a viewer
    /// can set then keeps one member. False with no control.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_member: bool,
    /// A control that shows the filter is a slider (`mode='slider'` on a dashboard zone or on
    /// the worksheet's filter card). False with no control.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slider: bool,
}

/// Which values a filter control lists.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ControlDomain {
    /// Every value of the field in the data source (`database`).
    Database,
    /// The values the worksheet's other filters leave (`relevant`).
    Relevant,
    /// The values the context filters leave (`context`).
    Context,
}

impl ControlDomain {
    /// The domain a workbook attribute names (`database`, `relevant`, `context`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "database" => Some(Self::Database),
            "relevant" => Some(Self::Relevant),
            "context" => Some(Self::Context),
            _ => None,
        }
    }
}

impl FilterDrivers {
    /// Whether nothing but the workbook determines the filter.
    #[must_use]
    pub fn is_static(&self) -> bool {
        self.parameters.is_empty() && self.actions.is_empty() && !self.control
    }
}
