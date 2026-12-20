//! The semantic IR: a workbook's meaning after name resolution.
//!
//! The source IR ([`crate::workbook`]) keeps the workbook in Tableau's terms: formulas are text
//! and references are names. The semantic IR is what the resolver makes of it: every field
//! with a stable id and a kind, every calculation parsed and resolved, classified by level,
//! level-of-detail content and volatility through its dependencies, every column instance with
//! a typed derivation, every place a worksheet uses a field, each worksheet's grain, every filter
//! with its order-of-operations [`Stage`], reachability from what a viewer can see, and actions
//! as an interaction graph. The query planner works from this alone.
//!
//! Conventions: identifiers are [`NodeId`]s; every list that reaches output has a deterministic
//! order (lists of ids are sorted by id, lists of nodes by their id or, where the source order
//! means something, in document order as documented).

mod action;
mod field;
mod filter;
mod measure_domain;
mod measure_names;
mod parameter;
mod view;

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::NodeId;

pub use action::{ActionClearing, ActionInfo, ActionMapping, ActionType, ParameterClearing};
pub use action::{HighlightField, HighlighterInfo};
pub use field::{
    BinDefinition, Calc, CalcLevel, CalcStatus, Dependencies, DependencySet, ExprLevel, Field,
    FieldKind, FieldLevel, GroupDefinition, GroupMembers, Grouping, LodSummary, NodeLevel,
    ReferenceForm, ResolvedReference, SetDefinition, Stage, Volatility,
};
pub use filter::{
    ACTION_FILTER, ControlDomain, FilterDrivers, FilterInfo, FilterKind, FilterScope, GroupForm,
    MemberMode, MemberSpan, SCENARIO_FILTER, TopEnd,
};
pub use measure_domain::{
    DomainMember, DomainRefusal, DomainSource, MeasureDomain, MeasureDomainEntry,
    MeasureNamesDomain, UnlistedDomain,
};
pub use measure_names::{
    DrawingOrder, MeasureMembers, MembersSource, NamedLayer, TailOrder, UnlistedMembers,
    UnnamedLayers,
};
pub use parameter::ParameterInfo;
pub use view::{
    AggregateFunction, CalcStage, ColumnInstance, DatePart, Grain, GrandTotals, InstanceDerivation,
    PaneGrain, Place, ResolvedField, TableCalcSetting, Usage, ViewRole, ViewSort, ViewSortKind,
    Visibility, WorksheetSemantics,
};

/// Node kind of a field id: `fld:<data source>/<field name>`.
pub const FIELD: crate::NodeKind = crate::NodeKind::new("fld");
/// Node kind of a column instance id used by a worksheet:
/// `inst:<worksheet>/<data source>/<instance name>`.
pub const INSTANCE: crate::NodeKind = crate::NodeKind::new("inst");
/// Node kind of a column instance declared by a data source itself (used by its filters):
/// `dsinst:<data source>/<instance name>`.
pub const DATASOURCE_INSTANCE: crate::NodeKind = crate::NodeKind::new("dsinst");

/// The semantic IR of one workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SemanticModel {
    /// The id of the source workbook.
    pub workbook: NodeId,
    /// The data sources, in document order, followed by the `Parameters` pseudo data source.
    pub datasources: Vec<DataSourceInfo>,
    /// Every field of every data source, parameters included, sorted by id.
    pub fields: Vec<Field>,
    /// Every column instance, sorted by id.
    pub instances: Vec<ColumnInstance>,
    /// Every filter (extract, data source and worksheet filters), sorted by id.
    pub filters: Vec<FilterInfo>,
    /// Every worksheet, sorted by id.
    pub worksheets: Vec<WorksheetSemantics>,
    /// Every action, sorted by id.
    pub actions: Vec<ActionInfo>,
    /// Every highlighter card, sorted (by `at`, then `card`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlighters: Vec<HighlighterInfo>,
    /// Every parameter's value and domain, sorted by field id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<ParameterInfo>,
    /// The workbook's locale (`locale`), for example `en_US`: the language of the month names
    /// `DATEPARSE` reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// The domains of worksheet filters on Measure Names, sorted by filter id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measure_domains: Vec<MeasureDomainEntry>,
}

impl SemanticModel {
    /// The field with this id.
    #[must_use]
    pub fn field(&self, id: &NodeId) -> Option<&Field> {
        find(&self.fields, id, |field| &field.id)
    }

    /// The column instance with this id.
    #[must_use]
    pub fn instance(&self, id: &NodeId) -> Option<&ColumnInstance> {
        find(&self.instances, id, |instance| &instance.id)
    }

    /// The filter with this id.
    #[must_use]
    pub fn filter(&self, id: &NodeId) -> Option<&FilterInfo> {
        find(&self.filters, id, |filter| &filter.id)
    }

    /// The Measure Names domain entry for this filter.
    #[must_use]
    pub fn measure_domain(&self, filter: &NodeId) -> Option<&MeasureDomainEntry> {
        find(&self.measure_domains, filter, |entry| &entry.filter)
    }

    /// The worksheet with this id.
    #[must_use]
    pub fn worksheet(&self, id: &NodeId) -> Option<&WorksheetSemantics> {
        find(&self.worksheets, id, |worksheet| &worksheet.id)
    }

    /// The value and domain of the parameter whose field has this id.
    #[must_use]
    pub fn parameter(&self, field: &NodeId) -> Option<&ParameterInfo> {
        find(&self.parameters, field, |parameter| &parameter.field)
    }

    /// The value and domain of a parameter, for changing its state.
    pub fn parameter_mut(&mut self, field: &NodeId) -> Option<&mut ParameterInfo> {
        let index = self
            .parameters
            .binary_search_by(|parameter| parameter.field.cmp(field))
            .ok()?;
        self.parameters.get_mut(index)
    }

    /// The calculated fields with their calculation, in id order.
    pub fn calcs(&self) -> impl Iterator<Item = (&Field, &Calc)> {
        self.fields
            .iter()
            .filter_map(|field| field.calc.as_ref().map(|calc| (field, calc)))
    }
}

fn find<'a, T>(items: &'a [T], id: &NodeId, key: impl Fn(&T) -> &NodeId) -> Option<&'a T> {
    items
        .binary_search_by(|item| key(item).cmp(id))
        .ok()
        .and_then(|index| items.get(index))
}

/// A data source, as the semantic IR refers to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataSourceInfo {
    /// The id of the source data source. The `Parameters` pseudo data source gets
    /// `ds:Parameters` when the workbook declares none.
    pub id: NodeId,
    /// The name Tableau uses in references (`federated.…`, or `Parameters`).
    pub name: String,
    /// The display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Whether this is the `Parameters` pseudo data source.
    pub is_parameters: bool,
    /// First day of the week (`date-options@start-of-week`), as written, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_of_week: Option<String>,
    /// First month of the fiscal year (`date-options@fiscal-year-start`), as written, when
    /// set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fiscal_year_start: Option<String>,
    /// The fields that set their own first month of the fiscal year (`column@fiscal-year-start`),
    /// by name, as written.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_fiscal_year_starts: BTreeMap<String, String>,
    /// The fields that set how the view's totals aggregate them (`column@visual-totals`), by
    /// name, as written; a field absent is automatic.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_total_using: BTreeMap<String, String>,
    /// The fields whose default sort (`column` of a sort under the data source) orders their
    /// members other than by their own value, by the name the sort writes (a field's or an
    /// instance's), with the sort: `manual`, or `computed` (by another field).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_default_sorts: BTreeMap<String, String>,
    /// Full field default sorts in document order, resolved in the data source's scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_sorts: Vec<ViewSort>,
    /// The country "Edit Locations" places this source's members in when the view holds no
    /// country (`semantic-values/semantic-value` with key `[Country].[Name]`), unquoted; absent
    /// when unset or `%null%`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_country: Option<String>,
    /// The state (first-level region) "Edit Locations" places this source's counties and cities
    /// in when the view holds no state (`semantic-values/semantic-value` with key
    /// `[State].[Name]`), unquoted; absent when unset or `%null%`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_state: Option<String>,
}
