//! Filters: which filters the planner supports, at which stage of the order of operations,
//! what each keeps as a predicate over typed literals, and where its state comes from.
//!
//! A worksheet is planned for one state of the dashboard (the saved state, or the state after
//! an oracle scenario's steps), so every filter is planned as what it keeps in that state, and
//! [`FilterOrigin`] records whether a viewer can change it. The rules, by stage:
//!
//! 1. **Data source filters** (stage 1) remove rows before anything is computed, FIXED values
//!    included. They become [`RowFilter`]s of the model table: the derive step writes only the
//!    staged rows that pass them, and its `WHERE` runs before the `SELECT`'s windows. A data
//!    source filter on an aggregate, on a FIXED value or on a run of text members, alone or in
//!    a list (Spark compares bytes, not Tableau's collation), blocks (`datasourceFilter`).
//! 2. **Context filters** (stage 2) remove rows before FIXED values and top-N filters. Without
//!    either, they act as dimension filters and are planned as query filters at their stage; a
//!    FIXED value they change is the model lane's `dynamicFixed`. A context filter on an
//!    aggregate blocks (`contextFilter`).
//! 3. **Dimension filters** (stage 4) are query filters: a column predicate in
//!    `SUMMARIZECOLUMNS`.
//! 4. **Measure filters** (stage 6) keep the groups of the view whose aggregate passes, after
//!    the measures and before table calculations: [`MeasureFilter`]s over a measure of the
//!    query, which is planned (and left out of the result) when the view does not show it.
//! 5. **Top-N filters** (stage 3, or stage 2 when marked as context) keep the values of a
//!    dimension that rank first by an aggregate, computed per value over the rows that pass the
//!    data source and context filters only, not the dimension filters (`FilterPredicate::Top`;
//!    its measure is planned like a measure filter's). The bottom end, any order but
//!    descending, a selection that is not every member, a count that is not a positive whole
//!    number, a ranking the worksheet has no measure instance of, a context top-N filter beside
//!    another context filter, a field whose members have aliases (ties break by the alias
//!    text), and a level-of-detail value computed in the query block
//!    (`topNFilter:<what>`). N set by a parameter is the parameter's value in this state, and so
//!    is a parameter the ranking measure reads.
//! 6. **Table-calculation filters** (stage 8) keep the rows of the result whose table
//!    calculation passes, after every table calculation: [`TableCalcFilter`]s over a table
//!    calculation (or the measure of a percent of total) of the query, planned like a measure
//!    filter's value and left out of the result when the view does not show it. The rows that
//!    stay keep the values computed over all rows. A member list is allowed here: it lists
//!    values of the calculation (`true`, an index).
//! 7. **Hidden members** (`kind='hide'`, "Hide" on a header) remove marks, not rows: Tableau
//!    applies them after every table calculation, so a percent of total, a total and a
//!    level-of-detail value still count the hidden members (shown on a public workbook: a
//!    percent of total over a dimension with hidden members is below 100% in Tableau, where a
//!    dimension filter would make it 100%). A hidden dimension member is a [`TableCalcFilter`] on its
//!    grouping column ([`TableCalcFilter::column`]), out of every other filter's reach. The
//!    member list is literal: a parameter that the field reads moves rows between members and
//!    a card on the field belongs to the field's categorical filter (it lists no hidden
//!    member), so neither sets it. One set by an action, a tooltip or a control of its own, or
//!    on a column the query does not group by, blocks (`tableCalcFilter`). Hidden members of a
//!    calculation or an aggregate are a table-calculation filter as in rule 6.
//! 8. **Runs of members** (a member range, or `range` children of a member list's `union` or
//!    `except`) are the members from one end to the other in the order the field shows them; a
//!    query compares values, so a run is planned only where the field's order is its values':
//!    a worksheet's sort of any kind leaves it so (shown on public workbooks); a default sort
//!    of the data source by hand or by another field, or ends out of order, block
//!    (`memberRangeFilter:order`; a boolean `memberRangeFilter:type`; a missing end
//!    `memberRangeFilter:bounds`). A list's runs are closed ranges of the list's
//!    predicate (`In`/`NotIn` with `ranges`), in one canonical form: values sorted and
//!    distinct, runs other than text sorted and merged, a value inside a run dropped; text runs
//!    are only sorted (the planner has no collation to merge them by). A run a viewer can
//!    change through a control blocks until the app reads runs (`memberFilterStage:ranges`).
//!    Text compares under the column's declared collation, as Tableau's engine does, never the
//!    model's case-insensitive order: the query compares a staged rank column
//!    ([`QueryFilter::order`]), and a range control's slot carries the rank column, so every
//!    state the app renders compares ranks too. A text that is computed or not staged in the
//!    worksheet's table (`memberRangeFilter:calculation`), an undeclared collation
//!    (`:undeclared`), one with no Spark equivalent (`:collation`), one whose comparison of a
//!    run no capture has measured (`:unmeasured`: every collation but binary, so far) and
//!    hidden members in a text run (`:hidden`) block.
//! 9. **Saved selections of marks** ("Keep Only" or "Exclude" on marks of several
//!    dimensions, saved as a filter on an `Exclusions (…)` group with no action setting it)
//!    keep, or remove, the rows whose values form one of the marks' tuples over the worksheet's
//!    own instances of the levels: `Tuples` (with `exclude` for "Exclude"), never one list per
//!    field. A null in a mark blocks (`nullMember`): how Tableau compares it is not shown.
//! 10. **A set on the Filters shelf** (a categorical filter on the set with no selection) keeps
//!     the rows In the set. Tableau applies it at stage 3, beside top-N filters and FIXED
//!     values; neither of those sees it (each is computed over the rows the data source and
//!     context filters keep), and membership is a row's value of the set's field, so it keeps
//!     the same rows as a dimension filter at stage 4 listing the set's members: it is planned
//!     as one, at [`Stage::DimensionFilter`] (or [`Stage::ContextFilter`] when marked as
//!     context), on the set's field, with the set's mode and members read as a member list.
//!     The set is recorded among the sets the query reads, with the set actions that change
//!     its members ([`rfm_ir::plan::SetDependency`]): the query is planned for the saved
//!     members. Only a set saved as a list of members of one field is planned; a top-N set
//!     (`selectionFilter:topNSet`), a condition set (`:conditionSet`), any other set
//!     (`:set`), a group of marks selected in a view (`:markGroup`), a filter action's group
//!     (`:actionGroup`) and any other group (`:group`) block, and so do a set shown as an
//!     In/Out control (`:setControl`) and one in a data source filter (`:dataSource`).
//! 11. **Condition filters** (the Condition tab of a categorical filter) keep the members of
//!     the field for which the condition is true; null or false drops the member. Tableau
//!     applies them at stage 3, beside top-N filters and FIXED values, which do not see them.
//!     A condition that reads only the filtered field and parameters is a function of the
//!     member, so it keeps the same rows as a row filter: it is planned as one, at
//!     [`Stage::DimensionFilter`] (or [`Stage::ContextFilter`] when marked as context, or a
//!     [`RowFilter`] in a data source filter), each conjunct a member or range test of the
//!     field when it compares the field with a constant, or a boolean column kept at `true`
//!     otherwise. A parameter is its value in this state. Planned by
//!     [`Sheet::condition_filter`] (`conditions.rs`), which names each form it refuses
//!     (`conditionFilter:<form>`).
//!
//! What a filter keeps ([`FilterPredicate`]):
//!
//! - **Members**: all members keep every row (no predicate); none keep no row (`Empty`); a list
//!   keeps (`In`) or removes (`NotIn`) its members, `%null%` being the null member, and its
//!   runs of members (rule 8).
//! - **Member ranges** (a categorical range in the field's order, rule 8) and **ranges** keep
//!   the values between the bounds, both inclusive (`Range`); null fails a range unless the
//!   filter's included values say `in-range-or-null`. `non-null` keeps every value that is not
//!   null, `null` only null, `all` everything.
//! - **Saved selections of marks** keep or remove tuples (rule 9).
//! - **Action filters** keep what the saved state says: a saved selection of none keeps no row;
//!   with no saved selection, what the action does when the selection is cleared
//!   ([`ActionClearing`]): show all values (no predicate) or exclude all values (`Empty`). A
//!   saved selection of members blocks (`actionFilter`): the semantic IR does not say which
//!   derivation of the source field the members are values of.
//! - **Viz in Tooltip filters** (rule 6): a worksheet shown in another's tooltip carries a
//!   filter on a generated action field that no workbook action sets; hovering a mark of a
//!   host filters it to that mark. Outside a tooltip, and in every planned state, it keeps
//!   every row: `All`, with origin [`FilterOrigin::Tooltip`] naming the hosts. A saved
//!   selection of members blocks as for action filters.
//!
//! A filter that keeps every row and that a viewer can change (a control, an action, a
//! scenario's step) is kept with the predicate `All`, for its origin; the engines apply
//! nothing for it. Uninterpreted selections block; relative-date filters are planned by
//! [`Sheet::relative_date_filter`] (`relative_date.rs`) and condition filters by rule 11.
//!
//! A filter that depends on a parameter is first offered to [`Sheet::parameter_filter`]
//! (`param_filters.rs`); when that does not take it, the parameter in its field is a literal in
//! this state and the filter is planned here like any other.
//!
//! Each filter is checked in a fixed order (scope, drivers, stage, kind, origin, scope-specific
//! rules, column, predicate); the first rule that does not hold blocks the filter.

use std::collections::BTreeMap;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnDefinition, ColumnRef, ExprNode, FilterInputUse, FilterOrigin, FilterPredicate,
    FilterShape, InputColumn, Literal, LodRealization, LodValue, MeasureFilter,
    ParameterEffectKind, ParameterSite, QueryFilter, ResultColumn, ResultSource, RowFilter,
    ScalarType, TableCalcFilter, TypedExpr, ValueSpan,
};
use rfm_ir::semantic::{
    ACTION_FILTER, CalcLevel, ColumnInstance, DatePart, Field, FieldKind, FilterInfo, FilterKind,
    FilterScope, InstanceDerivation, MemberMode, MemberSpan, Place, ResolvedField, SCENARIO_FILTER,
    SemanticModel, Stage, TopEnd, ViewRole,
};

use super::options::Deviation;
use super::params::ColumnUse;
use super::worksheet::{PendingMeasure, Sheet};
use crate::blockers as b;
use crate::dax;
use crate::expr::field_label;
use crate::literal::{self, format_real};
use crate::names::spark_collation;

/// The one Spark collation under which Tableau's comparison of a run of text is measured: two
/// public workbooks with captures, both declared binary (`docs/spikes/filters.md`, thirteenth
/// pass). A run under it compares a staged rank column.
const MEASURED_RUN_COLLATION: &str = "UTF8_BINARY";
/// The Spark collations whose order of distinct members agrees in kind with the model's
/// comparison of text (case-insensitive, accent-sensitive): a run under them compares the text as
/// the model does, as before the rank column. `UNICODE_CI` ignores case as the model does;
/// `UNICODE` (ICU tertiary) weighs letters as `UNICODE_CI` does and case only between values
/// equal otherwise, and a column holding such values is refused for itself (`caseVariants`). A
/// member at a run's end that ICU and the model would place differently (punctuation, accents)
/// is not measured.
const MODEL_KIND_RUN_COLLATIONS: &[&str] = &["UNICODE_CI", "UNICODE"];
/// A measure filter (stage 6) or a table-calculation filter (stage 8) before its value is
/// planned, or the measure a top-N filter ranks by (`ranks`), which is planned like a measure
/// filter's but filters nothing itself.
pub(super) struct PendingMeasureFilter<'a> {
    filter: &'a FilterInfo,
    stage: Stage,
    origin: FilterOrigin,
    ranks: Option<&'a ColumnInstance>,
}

/// A measure or table-calculation filter whose value is planned, by the column instance that
/// computes it.
pub(super) struct PlannedMeasureFilter {
    filter: NodeId,
    instance: NodeId,
    stage: Stage,
    predicate: FilterPredicate,
    interactive: bool,
    origin: FilterOrigin,
    input: Option<FilterInputUse>,
}

/// A measure or table-calculation filter over the finished query.
pub(super) enum FinishedFilter {
    /// Stage 6.
    Measure(MeasureFilter),
    /// Stage 8.
    TableCalc(TableCalcFilter),
}

impl PlannedMeasureFilter {
    pub(super) fn removes_marks(&self) -> bool {
        self.stage == Stage::MeasureFilter
            && (self.predicate != FilterPredicate::All || self.input.is_some())
    }

    /// The filter over the finished value of its instance: the result column of that instance,
    /// looked up before the columns planned only for a filter are removed. `Err` names the
    /// filter when its instance has no such column.
    pub(super) fn finish(self, result: &[ResultColumn]) -> Result<FinishedFilter, NodeId> {
        let source = result
            .iter()
            .find(|c| c.instance == self.instance)
            .map(|c| &c.source);
        match (self.stage, source) {
            (
                Stage::TableCalcFilter,
                Some(ResultSource::Measure { name } | ResultSource::TableCalc { name }),
            ) => Ok(FinishedFilter::TableCalc(TableCalcFilter {
                filter: self.filter,
                calc: name.clone(),
                column: None,
                predicate: self.predicate,
                interactive: self.interactive,
                origin: self.origin,
            })),
            (Stage::MeasureFilter, Some(ResultSource::Measure { name })) => {
                Ok(FinishedFilter::Measure(MeasureFilter {
                    filter: self.filter,
                    measure: name.clone(),
                    predicate: self.predicate,
                    interactive: self.interactive,
                    origin: self.origin,
                    input: self.input,
                }))
            }
            _ => Err(self.filter),
        }
    }
}

/// What a filter keeps in the planned state: nothing to apply, or a predicate.
type Keeps = Option<FilterPredicate>;

impl<'a> Sheet<'a> {
    /// The worksheet's filters, sorted and each once.
    pub(super) fn filter_ids(&self) -> Vec<NodeId> {
        let mut filter_ids = self.ws.filters.clone();
        filter_ids.sort();
        filter_ids.dedup();
        filter_ids
    }

    /// The query filters, in the order of `filter_ids`, and the measure filters still to plan;
    /// a filter that blocks is left out. Data source filters go to the design.
    pub(super) fn filters(
        &mut self,
        filter_ids: &[NodeId],
    ) -> (Vec<QueryFilter>, Vec<PendingMeasureFilter<'a>>) {
        let model = self.model;
        let mut filters = Vec::new();
        let mut measure_filters = Vec::new();
        for id in filter_ids {
            let Some(filter) = model.filter(id) else {
                continue;
            };
            self.lowering
                .params
                .at(ParameterSite::Filter { filter: id.clone() });
            if let Some(parts) = self.parameter_filter(filter) {
                if self.options.deviation != Some(Deviation::ParameterFilterDropped) {
                    filters.extend(parts);
                }
                continue;
            }
            if let Some(parts) = self.relative_date_filter(filter) {
                filters.extend(parts);
                continue;
            }
            if let Some(parts) = self.condition_filter(filter) {
                filters.extend(parts);
                continue;
            }
            match self.filter(filter) {
                Some(Planned::Query(f)) => filters.push(f),
                Some(Planned::Measure(f)) => measure_filters.push(f),
                Some(Planned::Top(f, by)) => {
                    filters.push(f);
                    measure_filters.push(by);
                }
                None => {}
            }
        }
        self.rank_within(&mut filters);
        (filters, measure_filters)
    }

    /// Rule 5: what each top-N filter ranks under, the context filters that remove rows. A
    /// top-N filter that is itself a context filter is ranked alone: beside another context
    /// filter that removes rows, it blocks, since which of them applies first is not
    /// established.
    fn rank_within(&mut self, filters: &mut Vec<QueryFilter>) {
        // A filter input can remove rows in another state, so it ranks under the top-N filter
        // in every state: the template writes it only in the states where it does.
        let removes = |f: &QueryFilter, stage: Stage| {
            f.stage == stage
                && !matches!(f.predicate, FilterPredicate::Top { .. })
                && super::lod::varies(f)
        };
        let context: Vec<NodeId> = filters
            .iter()
            .filter(|f| removes(f, Stage::ContextFilter))
            .map(|f| f.filter.clone())
            .collect();
        let mut within = context.clone();
        if self.options.deviation == Some(Deviation::TopNAfterDimensionFilters) {
            within.extend(
                filters
                    .iter()
                    .filter(|f| removes(f, Stage::DimensionFilter))
                    .map(|f| f.filter.clone()),
            );
        }
        within.sort();
        within.dedup();
        let mut blocked = Vec::new();
        for f in filters.iter_mut() {
            let FilterPredicate::Top { within: w, .. } = &mut f.predicate else {
                continue;
            };
            if f.stage == Stage::ContextFilter && !context.is_empty() {
                blocked.push(f.filter.clone());
                continue;
            }
            w.clone_from(&within);
        }
        for id in &blocked {
            self.block(
                b::TOP_N_FILTER.member("context"),
                Some(id),
                "a top-N context filter beside another context filter that removes rows",
            );
        }
        filters.retain(|f| !blocked.contains(&f.filter));
    }

    /// Rule 5: a top-N filter keeps the values of a dimension that rank first by a measure of
    /// the view, computed after the context filters and before the dimension filters. Only the
    /// top end, ranked descending over every member of the level, by an aggregate the worksheet
    /// has an instance of, with N a positive literal or a parameter's value, is planned; the
    /// rest blocks (`topNFilter:<what>`).
    fn top_n(&mut self, filter: &'a FilterInfo, stage: Stage) -> Option<Planned<'a>> {
        let node = Some(&filter.id);
        let FilterKind::TopN {
            end,
            count,
            count_parameter,
            by,
            direction,
            units,
            ranked,
        } = &filter.kind
        else {
            return None;
        };
        let refuse = |what: &str| -> Option<(&'static str, String)> {
            Some(match what {
                "scope" => ("datasource", "a data source top-N filter".to_owned()),
                "action" => ("action", "a top-N filter set by an action".to_owned()),
                "bottom" => ("bottom", "a bottom-N filter".to_owned()),
                "direction" => (
                    "direction",
                    format!("a top-N filter ranked {}, not descending", shown(direction)),
                ),
                "units" => ("units", format!("a top-N filter counting {}", shown(units))),
                "selection" => (
                    "selection",
                    format!(
                        "a top-N filter over a {} selection, not every member",
                        shown(ranked)
                    ),
                ),
                _ => ("stage", format!("a top-N filter at stage {stage:?}")),
            })
        };
        let problem = if !matches!(filter.scope, FilterScope::Worksheet { .. }) {
            refuse("scope")
        } else if !filter.drivers.actions.is_empty() {
            refuse("action")
        } else if *end != TopEnd::Top {
            refuse("bottom")
        } else if !direction
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case("DESC"))
        {
            refuse("direction")
        } else if !units
            .as_deref()
            .is_none_or(|u| u.eq_ignore_ascii_case("records"))
        {
            refuse("units")
        } else if ranked.as_deref() != Some("level-members") {
            refuse("selection")
        } else if !matches!(stage, Stage::FixedAndTopN | Stage::ContextFilter) {
            refuse("stage")
        } else {
            None
        };
        if let Some((member, message)) = problem {
            self.block(b::TOP_N_FILTER.member(member), node, message);
            return None;
        }
        let count = self.top_count(filter, count.as_deref(), count_parameter.as_ref())?;
        let model = self.model;
        let Some(instance) = filter
            .field
            .instance
            .as_ref()
            .and_then(|id| model.instance(id))
        else {
            self.block(
                b::UNRESOLVED_FILTER_FIELD.raise(),
                node,
                "the filtered field has no column instance",
            );
            return None;
        };
        if is_aggregate(instance) {
            self.block(
                b::TOP_N_FILTER.member("aggregate"),
                node,
                "a top-N filter on an aggregate",
            );
            return None;
        }
        let (column, _) = self.instance_column(instance)?;
        // Ties at the N-th place are broken by the field's order, which for members with
        // aliases is the alias text's, by a collation not established.
        if matches!(instance.derivation, InstanceDerivation::None)
            && instance
                .field
                .as_ref()
                .and_then(|f| model.field(f))
                .is_some_and(|f| !f.aliases.is_empty() && !f.kind.is_generated())
        {
            self.block(
                b::TOP_N_FILTER.member("alias"),
                node,
                "a top-N filter on a field whose members have aliases: Tableau breaks ties by \
                 the alias text, by a collation not established",
            );
            return None;
        }
        let Some(ranking) = self.ranking_instance(filter, by.as_deref(), count_parameter.as_ref())
        else {
            self.block(
                b::TOP_N_FILTER.member("by"),
                node,
                format!(
                    "the top-N ranking {} is not an aggregate the worksheet has a measure \
                     instance of",
                    shown(by)
                ),
            );
            return None;
        };
        let origin = origin(self.model, filter);
        Some(Planned::Top(
            QueryFilter {
                filter: filter.id.clone(),
                stage,
                column,
                predicate: FilterPredicate::Top {
                    count,
                    count_parameter: count_parameter.clone(),
                    by: ranking.id.clone(),
                    within: Vec::new(),
                },
                interactive: filter.drivers.control,
                origin: origin.clone(),
                parameter: None,
                computed: None,
                input: None,
                order: None,
            },
            PendingMeasureFilter {
                filter,
                stage,
                origin,
                ranks: Some(ranking),
            },
        ))
    }

    /// N of a top-N filter: a positive whole number, as written or as the parameter's value in
    /// this state.
    fn top_count(
        &mut self,
        filter: &FilterInfo,
        written: Option<&str>,
        parameter: Option<&NodeId>,
    ) -> Option<u64> {
        let model = self.model;
        let value = match parameter {
            Some(p) => {
                let field = model.field(p)?;
                let lowered = self.lowering.parameter(field)?;
                match lowered.expr.node {
                    rfm_ir::plan::ExprNode::Parameter {
                        value: Literal::Integer { value },
                        ..
                    } => u64::try_from(value).ok(),
                    rfm_ir::plan::ExprNode::Parameter {
                        value: Literal::Real { value },
                        ..
                    } => literal::real(&value)
                        .filter(|v| v.fract() == 0.0 && *v >= 0.0 && *v < 1e15)
                        .and_then(|v| format!("{v:.0}").parse().ok()),
                    _ => None,
                }
            }
            None => written.and_then(|w| w.trim().parse::<u64>().ok()),
        };
        match value {
            Some(n) if n > 0 => Some(n),
            _ => {
                self.block(
                    b::TOP_N_FILTER.member("count"),
                    Some(&filter.id),
                    format!(
                        "a top-N count {} that is not a positive whole number",
                        written.unwrap_or("set by a parameter")
                    ),
                );
                None
            }
        }
    }

    /// The measure instance of the worksheet a top-N filter ranks by: `AGG([field])` or a
    /// calculation that aggregates itself, `[calc]`.
    fn ranking_instance(
        &self,
        filter: &FilterInfo,
        by: Option<&str>,
        count_parameter: Option<&NodeId>,
    ) -> Option<&'a ColumnInstance> {
        let model = self.model;
        let by = by?.trim();
        let (function, inner) = if by.starts_with('[') {
            (None, by)
        } else {
            let (f, rest) = by.split_once('(')?;
            (Some(f.trim()), rest.strip_suffix(')')?.trim())
        };
        if !(inner.starts_with('[') && inner.ends_with(']')) {
            return None;
        }
        let named: Vec<&NodeId> = filter
            .references
            .iter()
            .filter(|r| Some(*r) != count_parameter)
            .collect();
        let field = match named.as_slice() {
            [one] => *one,
            [] => filter.field.field.as_ref()?,
            _ => return None,
        };
        let mut candidates = model.instances.iter().filter(|i| {
            i.worksheet.as_ref() == Some(&self.ws.id)
                && i.field.as_ref() == Some(field)
                && i.role == ViewRole::Measure
                && i.table_calcs.is_empty()
                && i.forecast.is_none()
                && match (&i.derivation, function) {
                    (InstanceDerivation::Aggregate { function: f }, Some(name)) => {
                        super::measures::aggregate_name(*f).eq_ignore_ascii_case(name)
                    }
                    (InstanceDerivation::UserAggregate, None) => true,
                    _ => false,
                }
        });
        let first = candidates.next()?;
        Some(first)
    }

    fn filter(&mut self, filter: &'a FilterInfo) -> Option<Planned<'a>> {
        let node = Some(&filter.id);
        if let FilterScope::Extract { .. } = filter.scope {
            return None;
        }
        let Some(stage) = filter.stage else {
            self.block(
                b::UNDECIDED_FILTER.raise(),
                node,
                "the filter's stage is undecided",
            );
            return None;
        };
        match &filter.kind {
            FilterKind::Members { .. }
            | FilterKind::MemberRange { .. }
            | FilterKind::Range { .. }
            | FilterKind::Tuples { .. } => {}
            FilterKind::TopN { .. } => return self.top_n(filter, stage),
            FilterKind::Condition { .. } => {
                // A guard no workbook reaches: `conditions.rs` plans or blocks each one first.
                self.block(
                    b::CONDITION_FILTER.member("form"),
                    node,
                    "a condition filter outside the rule of conditions.rs",
                );
                return None;
            }
            FilterKind::RelativeDate { .. } => {
                // Planned by `relative_date.rs` before this rule is reached.
                self.block(
                    b::RELATIVE_DATE_FILTER.member("form"),
                    node,
                    "a relative-date filter outside the rule of relative_date.rs",
                );
                return None;
            }
            FilterKind::Other { function }
                if function.is_empty() && filter.group_form.is_some() =>
            {
                return self.set_filter(filter, stage);
            }
            FilterKind::Other { function } => {
                self.block(
                    b::SELECTION_FILTER.member(function),
                    node,
                    format!("a '{function}' selection is not interpreted"),
                );
                return None;
            }
        }
        let origin = origin(self.model, filter);
        if let FilterScope::DataSource { .. } = filter.scope {
            self.datasource_filter(filter);
            return None;
        }
        if filter.hidden && stage == Stage::TableCalcFilter {
            let instance = filter
                .field
                .instance
                .as_ref()
                .and_then(|id| self.model.instance(id));
            if let Some(instance) = instance
                && !is_aggregate(instance)
                && instance.table_calcs.is_empty()
                && !instance.has_quick_table_calc()
            {
                return self.hidden(filter, instance, origin);
            }
        }
        if matches!(stage, Stage::MeasureFilter | Stage::TableCalcFilter) {
            return Some(Planned::Measure(PendingMeasureFilter {
                filter,
                stage,
                origin,
                ranks: None,
            }));
        }
        if !matches!(stage, Stage::DimensionFilter | Stage::ContextFilter) {
            self.block(
                b::MEMBER_FILTER_STAGE.member(format_args!("{stage:?}")),
                node,
                format!("a filter at stage {stage:?} is not planned"),
            );
            return None;
        }
        let model = self.model;
        let instance = filter
            .field
            .instance
            .as_ref()
            .and_then(|id| model.instance(id));
        if stage == Stage::ContextFilter {
            if instance.is_some_and(is_aggregate) {
                self.block(
                    b::CONTEXT_FILTER.raise(),
                    node,
                    "a context filter on an aggregate is not planned",
                );
                return None;
            }
            if self.options.deviation == Some(Deviation::ContextFilterIgnored) {
                return None;
            }
        }
        let tooltip = self.tooltip_hosts(filter);
        let mut input = None;
        let (keeps, column) =
            if let Some((action, fields)) = super::actions::action_input(model, filter) {
                if filter.id.kind() == ACTION_FILTER.as_str()
                    && super::actions::holds_stale(model, self.ws, action, &fields)
                {
                    self.block(
                        b::STALE_ACTION_FIELD.raise(),
                        node,
                        format!(
                            "the target holds a generated field of the action {} built from other \
                         fields than the action's",
                            action.id
                        ),
                    );
                    return None;
                }
                let (keeps, column, used) = self.action_input_filter(filter, &fields)?;
                input = Some(used);
                (keeps, column)
            } else if let FilterKind::Tuples {
                fields,
                tuples,
                exclude,
            } = &filter.kind
            {
                self.selection(filter, fields, tuples, *exclude)?
            } else if filter.drivers.actions.is_empty() && tooltip.is_none() {
                if unlinked_action_filter_keeps_all(model, filter) {
                    return None;
                }
                let Some(instance) = instance else {
                    self.block(
                        b::UNRESOLVED_FILTER_FIELD.raise(),
                        node,
                        "the filtered field has no column instance",
                    );
                    return None;
                };
                let column = self.filtered_column(instance)?;
                let keeps = self.keeps(filter, column.1)?;
                input = input_use(model, filter, column.1, &keeps, self.options.deviation);
                if input.is_some() && has_ranges(filter) {
                    self.block(
                        b::MEMBER_FILTER_STAGE.member("ranges"),
                        node,
                        "a control's member list with runs of members: the app's control does \
                         not take runs yet",
                    );
                    return None;
                }
                (keeps, column.0)
            } else {
                let keeps = self.action_keeps(filter)?;
                let emptied = tooltip.is_some()
                    && self.options.deviation == Some(Deviation::TooltipFilterEmpty);
                if keeps.is_none() && !emptied && !built_from_one_field(model, filter) {
                    // Keeps every row, so it is not in Tableau's query: no column is needed.
                    return None;
                }
                let nothing = emptied || matches!(keeps, Some(FilterPredicate::Empty));
                (keeps, self.action_column(filter, nothing)?)
            };
        let origin = match tooltip {
            Some(hosts) => FilterOrigin::Tooltip { hosts },
            None => origin,
        };
        let keeps = if matches!(origin, FilterOrigin::Tooltip { .. })
            && self.options.deviation == Some(Deviation::TooltipFilterEmpty)
        {
            Some(FilterPredicate::Empty)
        } else {
            keeps
        };
        let predicate = match keeps {
            Some(p) => p,
            None if origin.is_workbook() && !controlled(self.model, filter) => return None,
            None => FilterPredicate::All,
        };
        let order = if dax::has_text_runs(&predicate) {
            let refused = match self.text_order(&column, &predicate) {
                Ok(None) => Ok(None),
                Ok(Some(_))
                    if input
                        .as_ref()
                        .is_some_and(|i| i.shape != FilterShape::Range) =>
                {
                    Err(None)
                }
                Ok(Some((delta, collation))) => Ok(Some(self.design.rank_column(
                    &delta,
                    collation,
                    BTreeMap::new(),
                ))),
                Err(refusal) => Err(Some(refusal)),
            };
            match refused {
                Ok(rank) => rank,
                Err(None) => {
                    self.block(
                        b::MEMBER_FILTER_STAGE.member("ranges"),
                        node,
                        "a control's member list with runs of members: the app's control does \
                         not take runs yet",
                    );
                    return None;
                }
                Err(Some((member, message))) => {
                    self.block(b::MEMBER_RANGE_FILTER.member(member), node, message);
                    return None;
                }
            }
        } else {
            None
        };
        Some(Planned::Query(QueryFilter {
            filter: filter.id.clone(),
            stage,
            column,
            predicate,
            interactive: filter.drivers.control,
            origin,
            parameter: None,
            computed: None,
            input,
            order,
        }))
    }

    /// Rule 8 for text: how a run of text on `column` compares. Under a binary collation, by
    /// the rank column that orders the staged text as Tableau does ([`ColumnDefinition::Rank`]
    /// of the Delta column, under the [`spark_collation`] returned), compared instead of the
    /// model's case-insensitive text (`Some`): two captures measured that Tableau compares such
    /// a run by code point. Under a collation that agrees in kind with the model's comparison
    /// ([`MODEL_KIND_RUN_COLLATIONS`]), the text itself as the model compares it (`None`): the
    /// listed order of such a column is measured, and a member at a run's end that the two
    /// orders would place differently (punctuation, accents) is the one gap, not measured. The
    /// member of `memberRangeFilter` and the message otherwise: a text that is computed (unless
    /// every value it can take is a literal that each order places on the same side of every
    /// end: [`closed_text_agrees`]) or not a column of the worksheet's table (`calculation`), an
    /// undeclared collation (`undeclared`), one with no Spark equivalent (`collation`), or an
    /// accent-insensitive one, whose comparison of a run differs in kind from the model's and no
    /// capture has measured (`unmeasured`).
    fn text_order(
        &self,
        column: &ColumnRef,
        predicate: &FilterPredicate,
    ) -> Result<Option<(String, &'static str)>, (&'static str, String)> {
        let staged = (column.table == self.design.table)
            .then(|| self.design.columns.iter().find(|c| c.name == column.column))
            .flatten()
            .map(|c| match &c.definition {
                ColumnDefinition::Copy { column } => Ok(column.clone()),
                ColumnDefinition::Derived { expr } => Err(Some(expr)),
                _ => Err(None),
            });
        let delta = match staged {
            Some(Ok(delta)) => delta,
            Some(Err(Some(expr))) if closed_text_agrees(expr, predicate) => return Ok(None),
            Some(Err(_)) => {
                return Err((
                    "calculation",
                    format!(
                        "a run of text compares by a collation, and the text of {} is \
                         computed, not staged",
                        column.column
                    ),
                ));
            }
            None => {
                return Err((
                    "calculation",
                    format!(
                        "a run of text compares by a collation, and {} is not a staged column \
                         of the worksheet's table",
                        column.column
                    ),
                ));
            }
        };
        let binding = self.lowering.binding();
        let relation = &self.design.relation;
        let declared = binding
            .fields
            .values()
            .find(|f| &f.relation == relation && f.delta_name == delta)
            .and_then(|f| f.collation.clone());
        match declared.as_deref().map(|c| (c, spark_collation(c))) {
            Some((_, Some(collation))) if collation == MEASURED_RUN_COLLATION => {
                Ok(Some((delta, collation)))
            }
            Some((_, Some(collation))) if MODEL_KIND_RUN_COLLATIONS.contains(&collation) => {
                Ok(None)
            }
            Some((declared, Some(_))) => Err((
                "unmeasured",
                format!(
                    "a run of text compares by the collation {declared}, which differs in kind \
                     from the model's comparison, and how Tableau compares a run under it is not \
                     measured yet"
                ),
            )),
            Some((declared, None)) => Err((
                "collation",
                format!(
                    "a run of text compares by the collation {declared}, which no Spark \
                     collation orders as Tableau does"
                ),
            )),
            None => Err((
                "undeclared",
                "a run of text compares by a collation the workbook does not declare".to_owned(),
            )),
        }
    }

    /// Rule 7: hidden members of a dimension, planned as a query filter at stage 8 that the
    /// worksheet turns into a [`TableCalcFilter`] on its grouping column.
    fn hidden(
        &mut self,
        filter: &'a FilterInfo,
        instance: &'a ColumnInstance,
        origin: FilterOrigin,
    ) -> Option<Planned<'a>> {
        let node = Some(&filter.id);
        // The members are a literal list: a parameter the field reads changes which rows
        // fall in a member, not which members are hidden; and a card on the field is the
        // card of the field's categorical filter, which lists no hidden member.
        let carded = card_elsewhere(self.model, filter);
        let origin = if carded && matches!(origin, FilterOrigin::Control) {
            FilterOrigin::Workbook
        } else {
            origin
        };
        let driven = !filter.drivers.actions.is_empty()
            || (filter.drivers.control && !carded)
            || !origin.is_workbook()
            || self.tooltip_hosts(filter).is_some()
            || matches!(filter.kind, FilterKind::Tuples { .. });
        if driven {
            self.block(
                b::TABLE_CALC_FILTER.raise(),
                node,
                "hidden members set by an action, a tooltip or a control",
            );
            return None;
        }
        let (column, value_type) = self.instance_column(instance)?;
        let keeps = self.keeps(filter, value_type)?;
        if self.options.deviation == Some(Deviation::TableCalcFilterIgnored) {
            return None;
        }
        let predicate = keeps?;
        if dax::has_text_runs(&predicate) {
            // The marks are compared after the query, as the model compares text: right only
            // where the declared collation agrees with it in kind.
            match self.text_order(&column, &predicate) {
                Ok(None) => {}
                Ok(Some(_)) => {
                    self.block(
                        b::MEMBER_RANGE_FILTER.member("hidden"),
                        node,
                        "hidden members in a run of text: the marks are compared after the \
                         query, as the model compares text, not by the declared collation",
                    );
                    return None;
                }
                Err((member, message)) => {
                    self.block(b::MEMBER_RANGE_FILTER.member(member), node, message);
                    return None;
                }
            }
        }
        Some(Planned::Query(QueryFilter {
            filter: filter.id.clone(),
            stage: Stage::TableCalcFilter,
            column,
            predicate,
            interactive: false,
            origin,
            parameter: None,
            computed: None,
            input: None,
            order: None,
        }))
    }

    /// Rule 1: a data source filter becomes a row filter of the model table.
    fn datasource_filter(&mut self, filter: &FilterInfo) {
        let node = Some(&filter.id);
        let model = self.model;
        let Some(instance) = filter
            .field
            .instance
            .as_ref()
            .and_then(|id| model.instance(id))
        else {
            self.block(
                b::UNRESOLVED_FILTER_FIELD.raise(),
                node,
                "the filtered field has no column instance",
            );
            return;
        };
        if is_aggregate(instance) {
            self.block(
                b::DATASOURCE_FILTER.raise(),
                node,
                "a data source filter on an aggregate is not planned",
            );
            return;
        }
        if !filter.drivers.actions.is_empty() {
            self.block(
                b::ACTION_FILTER.raise(),
                node,
                "a data source filter set by an action",
            );
            return;
        }
        let Some((column, value_type)) = self.instance_column(instance) else {
            return;
        };
        let Some(keeps) = self.keeps(filter, value_type) else {
            return;
        };
        let Some(predicate) = keeps else {
            return;
        };
        let text_range = match &predicate {
            FilterPredicate::Range { .. } => true,
            FilterPredicate::In { ranges, .. } | FilterPredicate::NotIn { ranges, .. } => {
                !ranges.is_empty()
            }
            _ => false,
        };
        if value_type == ScalarType::String && text_range {
            self.block(
                b::DATASOURCE_FILTER.raise(),
                node,
                "a text range in a data source filter: Spark compares bytes, not Tableau's \
                 collation",
            );
            return;
        }
        let windowed = self.design.columns.iter().any(|c| {
            c.name == column.column
                && matches!(&c.definition, rfm_ir::plan::ColumnDefinition::Derived { expr }
                    if crate::sql::has_window(expr))
        });
        if windowed {
            self.block(
                b::DATASOURCE_FILTER.raise(),
                node,
                "a data source filter on a FIXED value is not planned",
            );
            return;
        }
        if self.options.deviation == Some(Deviation::DatasourceFilterIgnored) {
            return;
        }
        let rows = &mut self.design.row_filters;
        if rows.iter().any(|r| r.filter == filter.id) {
            return;
        }
        rows.push(RowFilter {
            filter: filter.id.clone(),
            column: column.column,
            predicate,
        });
        rows.sort_by(|a, b| a.filter.cmp(&b.filter));
    }

    /// Rules 4 and 6: plans the value each measure or table-calculation filter tests, reusing a
    /// measure of the view with the same instance and otherwise appending one (which the result
    /// leaves out). A table-calculation filter's value is planned at its own filter site, so a
    /// parameter it reads is recorded there. The measure a top-N filter ranks by (rule 5) is
    /// planned the same way.
    pub(super) fn measure_filters(
        &mut self,
        pending: Vec<PendingMeasureFilter<'a>>,
        measures: &mut Vec<PendingMeasure>,
    ) -> Vec<PlannedMeasureFilter> {
        let model = self.model;
        let before = self.lowering.params.site().cloned();
        let mut out = Vec::new();
        for PendingMeasureFilter {
            filter,
            stage,
            origin,
            ranks,
        } in pending
        {
            let node = Some(&filter.id);
            if let Some(instance) = ranks {
                self.ranking_measure(filter, instance, measures);
                continue;
            }
            let table_calc = stage == Stage::TableCalcFilter;
            if !filter.drivers.actions.is_empty() {
                let (raise, message) = if table_calc {
                    (
                        b::TABLE_CALC_FILTER.raise(),
                        "a table-calculation filter set by an action",
                    )
                } else {
                    (
                        b::ACTION_FILTER.raise(),
                        "a measure filter set by an action",
                    )
                };
                self.block(raise, node, message);
                continue;
            }
            let Some(instance) = filter
                .field
                .instance
                .as_ref()
                .and_then(|id| model.instance(id))
            else {
                self.block(
                    b::UNRESOLVED_FILTER_FIELD.raise(),
                    node,
                    "the filtered field has no column instance",
                );
                continue;
            };
            // The parameters the tested measure reads are read at the filter: another value
            // changes which rows the filter keeps (as N does for a top-N filter).
            self.lowering.params.at(ParameterSite::Filter {
                filter: filter.id.clone(),
            });
            let index = match measures.iter().position(|m| m.instance == instance.id) {
                Some(i) => {
                    self.read_at_filter(&instance.id);
                    i
                }
                None => {
                    if table_calc {
                        self.lowering.params.at(ParameterSite::Filter {
                            filter: filter.id.clone(),
                        });
                    }
                    let Some(m) = self.measure(instance) else {
                        continue;
                    };
                    measures.push(m);
                    measures.len() - 1
                }
            };
            let Some(measure) = measures.get(index) else {
                continue;
            };
            if !table_calc && measure.running_sum.is_some() {
                self.block(
                    b::MEASURE_FILTER.raise(),
                    node,
                    "a measure filter on a running sum",
                );
                continue;
            }
            if !table_calc && has_ranges(filter) {
                self.block(
                    b::MEASURE_FILTER.raise(),
                    node,
                    "a member list on an aggregate is not planned",
                );
                continue;
            }
            let value_type = measure.expr.value_type;
            let Some(keeps) = self.keeps(filter, value_type) else {
                continue;
            };
            let input = if table_calc {
                None
            } else {
                input_use(model, filter, value_type, &keeps, self.options.deviation)
            };
            if input.is_some() && has_ranges(filter) {
                self.block(
                    b::MEMBER_FILTER_STAGE.member("ranges"),
                    node,
                    "a control's member list with runs of members: the app's control does not \
                     take runs yet",
                );
                continue;
            }
            let predicate = match keeps {
                None => FilterPredicate::All,
                Some(p @ (FilterPredicate::Range { .. } | FilterPredicate::Empty)) => p,
                Some(FilterPredicate::In { values, ranges })
                    if values == [Literal::Null] && ranges.is_empty() =>
                {
                    FilterPredicate::In { values, ranges }
                }
                // A table calculation's value is filtered like a column's: a member list keeps
                // or removes the listed values.
                Some(p @ (FilterPredicate::In { .. } | FilterPredicate::NotIn { .. }))
                    if table_calc =>
                {
                    p
                }
                Some(_) => {
                    self.block(
                        b::MEASURE_FILTER.raise(),
                        node,
                        "a member list on an aggregate is not planned",
                    );
                    continue;
                }
            };
            let ignored = if table_calc {
                Deviation::TableCalcFilterIgnored
            } else {
                Deviation::MeasureFilterIgnored
            };
            if self.options.deviation == Some(ignored) {
                continue;
            }
            if predicate == FilterPredicate::All
                && origin.is_workbook()
                && !controlled(self.model, filter)
            {
                continue;
            }
            out.push(PlannedMeasureFilter {
                filter: filter.id.clone(),
                instance: instance.id.clone(),
                stage,
                predicate,
                interactive: filter.drivers.control,
                origin,
                input,
            });
        }
        // What is planned after the measure filters reads where it did before them.
        if let Some(site) = before {
            self.lowering.params.at(site);
        }
        out
    }

    /// Records at the current (filter) site every parameter that the view's measure on
    /// `instance` reads, with the effect recorded there.
    fn read_at_filter(&mut self, instance: &NodeId) {
        let site = ParameterSite::Measure {
            instance: instance.clone(),
        };
        let read: Vec<(NodeId, ParameterEffectKind)> = self
            .lowering
            .params
            .uses()
            .into_iter()
            .filter(|((_, s), _)| *s == site)
            .map(|((p, _), k)| (p, k))
            .collect();
        for (p, kind) in read {
            self.lowering.params.changes([p], kind);
        }
    }

    /// Plans the measure a top-N filter ranks by, reusing a measure of the view with the same
    /// instance and otherwise appending one (which the result leaves out), and blocks a ranking
    /// of a kind rule 5 does not cover ([`Self::unranked_kind`]).
    fn ranking_measure(
        &mut self,
        filter: &FilterInfo,
        instance: &'a ColumnInstance,
        measures: &mut Vec<PendingMeasure>,
    ) {
        // Whether or not the table calculation itself plans, the ranking by it blocks.
        let model = self.model;
        let table_calc = instance
            .field
            .as_ref()
            .and_then(|id| model.field(id))
            .and_then(|f| f.calc.as_ref())
            .and_then(|c| c.level)
            == Some(CalcLevel::TableCalc);
        if table_calc {
            self.block(
                b::TOP_N_FILTER.member("by"),
                Some(&filter.id),
                "a top-N filter ranked by a table calculation",
            );
            return;
        }
        let found = measures.iter().position(|m| m.instance == instance.id);
        let appended = found.is_none();
        let at = if let Some(at) = found {
            at
        } else {
            self.lowering.params.at(ParameterSite::Measure {
                instance: instance.id.clone(),
            });
            let Some(m) = self.measure(instance) else {
                return;
            };
            measures.push(m);
            measures.len() - 1
        };
        let Some(m) = measures.get(at) else {
            return;
        };
        if let Some(kind) = self.unranked_kind(m) {
            self.block(
                b::TOP_N_FILTER.member("by"),
                Some(&filter.id),
                format!("a top-N filter ranked by {kind}"),
            );
            return;
        }
        // A parameter the ranking reads is a value of the state planned, as everywhere else
        // in the measure: the measure ranks with it. Another value changes which members rank
        // first, so it is read at the filter too.
        let site = ParameterSite::Measure {
            instance: instance.id.clone(),
        };
        let reads_parameter = self.lowering.params.uses().keys().any(|(_, s)| *s == site);
        if !reads_parameter {
            return;
        }
        self.lowering.params.at(ParameterSite::Filter {
            filter: filter.id.clone(),
        });
        self.read_at_filter(&instance.id);
        if self.options.deviation == Some(Deviation::TopNRankedAtOtherValue) {
            self.rank_at_other_value(instance, measures, appended.then_some(at));
        }
    }

    /// For the deliberate violation of rule 5's ranking under the state: the ranking measure
    /// read at another value of each parameter. A measure planned for this ranking alone
    /// (`own`) is replaced; a measure the view shows or another filter reads is kept, and a copy
    /// under an instance of its own is appended, which [`Self::check_top_n`] ranks by and the
    /// result leaves out. What the other value reads is not recorded.
    fn rank_at_other_value(
        &mut self,
        instance: &'a ColumnInstance,
        measures: &mut Vec<PendingMeasure>,
        own: Option<usize>,
    ) {
        let mark = self.lowering.params.mark();
        let state_value = self.lowering.params.other_value;
        self.lowering.params.other_value = true;
        let copy = self.measure(instance);
        self.lowering.params.other_value = state_value;
        self.lowering.params.rewind(mark);
        let Some(mut copy) = copy else {
            return;
        };
        // The other value is written as text, not as the parameter's slot, which holds the
        // state's value.
        copy.expr = super::table_calcs::map_expr(copy.expr, &mut |e| match e.node {
            ExprNode::Parameter { value, .. } => TypedExpr {
                node: ExprNode::Literal { value },
                ..e
            },
            _ => e,
        });
        if let Some(m) = own.and_then(|at| measures.get_mut(at)) {
            m.expr = copy.expr;
            return;
        }
        copy.instance = ranked_at_other_value(&instance.id);
        let base = format!("{} ranked", copy.name);
        let mut name = base.clone();
        let mut k = 2_usize;
        while measures.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
            name = format!("{base} {k}");
            k += 1;
        }
        copy.name = name;
        measures.push(copy);
    }

    /// What makes a ranking measure one rule 5 does not plan, if anything. The rule ranks by
    /// the measure's value per member of the filtered dimension, evaluated as the query's own
    /// measure under that one grouping; that holds for an aggregate of row-level values,
    /// including one that reads a parameter, whose value is the state's in the ranking as in
    /// the view. A table calculation is computed over the view's partitions, not per member; a
    /// level-of-detail value is placed for the view's grain, not the ranking's; a true-or-false
    /// value and a member of Measure Values have no proof against Tableau yet.
    fn unranked_kind(&self, m: &PendingMeasure) -> Option<&'static str> {
        if m.calc.is_some() || m.running_sum.is_some() {
            Some("a table calculation")
        } else if holds_lod_value(&m.expr) {
            Some("a level-of-detail value")
        } else if m.expr.value_type == ScalarType::Boolean {
            Some("a true-or-false value")
        } else if self.measure_values_member(&m.instance) {
            Some("a member of Measure Values")
        } else {
            None
        }
    }

    /// Whether `instance` is a member of the Measure Values the view shows: listed by a filter
    /// on Measure Names, with Measure Values on a shelf.
    fn measure_values_member(&self, instance: &NodeId) -> bool {
        let model = self.model;
        let kind = |id: Option<&NodeId>| {
            id.and_then(|i| model.instance(i))
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .map(|f| f.kind)
        };
        let shown = self.ws.usages.iter().any(|u| {
            matches!(
                u.place,
                Place::Rows | Place::Columns | Place::Encoding { .. }
            ) && kind(u.field.instance.as_ref()) == Some(FieldKind::MeasureValues)
        });
        shown
            && self.ws.usages.iter().any(|u| {
                u.field.instance.as_ref() == Some(instance)
                    && matches!(&u.place, Place::Filter { filter } if model
                        .filter(filter)
                        .and_then(|f| f.field.field.as_ref())
                        .and_then(|id| model.field(id))
                        .is_some_and(|f| f.kind == FieldKind::MeasureNames))
            })
    }

    /// Blocks a top-N filter in a worksheet with a level-of-detail value computed in the query:
    /// INCLUDE and EXCLUDE values reapply the dimension and context filters only, so the rows a
    /// top-N filter removes would still count in them (`topNFilter:lod`). A top-N filter whose
    /// ranking measure did not plan is left out: the measure's own blocker says why.
    pub(super) fn check_top_n(
        &mut self,
        filters: &mut Vec<QueryFilter>,
        measures: &[PendingMeasure],
        lods: &[LodValue],
    ) {
        if self.options.deviation == Some(Deviation::TopNRankedAtOtherValue) {
            for f in filters.iter_mut() {
                if let FilterPredicate::Top { by, .. } = &mut f.predicate {
                    let copy = ranked_at_other_value(by);
                    if measures.iter().any(|m| m.instance == copy) {
                        *by = copy;
                    }
                }
            }
        }
        let unranked: Vec<NodeId> = filters
            .iter()
            .filter(|f| {
                matches!(&f.predicate, FilterPredicate::Top { by, .. }
                    if !measures.iter().any(|m| m.instance == *by))
            })
            .map(|f| f.filter.clone())
            .collect();
        if !unranked.is_empty() {
            if self.blockers.is_empty() {
                for id in &unranked {
                    self.block(
                        b::TOP_N_FILTER.member("by"),
                        Some(id),
                        "the measure a top-N filter ranks by is not planned",
                    );
                }
            }
            filters.retain(|f| !unranked.contains(&f.filter));
        }
        let in_query = lods
            .iter()
            .any(|l| matches!(l.realization, LodRealization::Query { .. }));
        if !in_query {
            return;
        }
        for f in filters {
            if matches!(f.predicate, FilterPredicate::Top { .. }) {
                self.block(
                    b::TOP_N_FILTER.member("lod"),
                    Some(&f.filter),
                    "a top-N filter beside a level-of-detail value computed in the query",
                );
            }
        }
    }

    /// What a filter (not an action filter) keeps, over values of type `t`; `None` when it
    /// blocks.
    fn keeps(&mut self, filter: &FilterInfo, t: ScalarType) -> Option<Keeps> {
        match kind_keeps(self.model, filter, &filter.kind, t, self.options.deviation) {
            Ok(keeps) => Some(keeps),
            Err((raise, message)) => {
                self.block(raise, Some(&filter.id), message);
                None
            }
        }
    }

    /// A member of a member list, read as a value of type `t` ([`read_member`]).
    fn member(&mut self, filter: &FilterInfo, raw: &str, t: ScalarType) -> Option<Literal> {
        match read_member(self.model, filter, raw, t) {
            Ok(v) => Some(v),
            Err((raise, message)) => {
                self.block(raise, Some(&filter.id), message);
                None
            }
        }
    }

    /// Rule 6: the worksheets whose tooltips show this one, when the filter is the generated
    /// filter of their Viz in Tooltip action (an action filter field no workbook action sets);
    /// `None` otherwise.
    fn tooltip_hosts(&self, filter: &FilterInfo) -> Option<Vec<NodeId>> {
        if !filter.drivers.actions.is_empty() {
            return None;
        }
        let field = filter
            .field
            .field
            .as_ref()
            .and_then(|id| self.model.field(id))?;
        if field.kind != FieldKind::ActionFilter || self.ws.visibility.tooltips.is_empty() {
            return None;
        }
        let mut hosts = self.ws.visibility.tooltips.clone();
        hosts.sort();
        hosts.dedup();
        Some(hosts)
    }

    /// What an action filter keeps in the planned state ([`super::actions::clearing_keeps`]).
    fn action_keeps(&mut self, filter: &FilterInfo) -> Option<Keeps> {
        match super::actions::clearing_keeps(self.model, filter, self.options.deviation) {
            Ok(keeps) => Some(keeps),
            Err((raise, message)) => {
                self.block(raise, Some(&filter.id), message);
                None
            }
        }
    }

    /// The filter an action input sets (`actions.rs`): its columns (the action's fields, each as
    /// it is or as the date part or truncation the action filters on, the first tested, the
    /// others after it in a tuple), what it keeps in this state (what the clearing rule gives in
    /// the saved state, the state written otherwise) and its
    /// use of the input.
    fn action_input_filter(
        &mut self,
        filter: &FilterInfo,
        fields: &[super::actions::ActionField<'a>],
    ) -> Option<(Keeps, ColumnRef, FilterInputUse)> {
        let model = self.model;
        let deviation = self.options.deviation;
        let node = Some(&filter.id);
        let (id, shape) = super::actions::action_input_id(model, filter)?;
        let mut columns = Vec::new();
        // Named as a dimension's column is (`param_dimensions.rs`): a field that reads a
        // parameter is one column per value, labelled with the value.
        // A date part or truncation the action filters on (an action on all fields whose source
        // shows it) is computed as the target's dimension of it would be.
        for base in fields {
            let mark = self.lowering.params.mark();
            let (row, label) = if base.derivation == InstanceDerivation::None {
                let row = self.lowering.field_row(base.field)?;
                (row, field_label(base.field))
            } else if deviation == Some(Deviation::ActionDatePartIgnored) {
                // The field as it is, over the derivation's values: a selection keeps no row.
                let (derived, _) = self.date_row(base.field, &base.derivation, node)?;
                let mut row = self.lowering.field_row(base.field)?;
                row.value_type = derived.value_type;
                (row, field_label(base.field))
            } else {
                self.date_row(base.field, &base.derivation, node)?
            };
            if !self.per_value(&row, node, ColumnUse::Dimension) {
                return None;
            }
            let label = self.lowering.state_label(mark, &label, &[&row]);
            columns.push((self.column(&row, &label, &[&base.id]), row.value_type));
        }
        let types: Vec<ScalarType> = columns.iter().map(|(_, t)| *t).collect();
        let keeps = if filter.saved.is_none() {
            self.action_keeps(filter)?
        } else {
            match super::actions::written_keeps(&filter.kind, &types) {
                Ok(p) if dax::keeps_all(&p) => None,
                Ok(p) => Some(p),
                Err(message) => {
                    self.block(b::ACTION_FILTER.raise(), node, message);
                    return None;
                }
            }
        };
        let saved_keeps_all = match &filter.saved {
            Some(saved) => {
                let mut at_saved = filter.clone();
                at_saved.kind = saved.clone();
                at_saved.saved = None;
                super::actions::clearing_keeps(model, &at_saved, deviation)
                    .is_ok_and(|k| k.is_none())
            }
            None => keeps.is_none(),
        };
        let mut columns = columns.into_iter();
        let (column, value_type) = columns.next()?;
        let with: Vec<InputColumn> = columns
            .map(|(column, value_type)| InputColumn { column, value_type })
            .collect();
        let keeps = keeps.map(|p| match p {
            FilterPredicate::Tuples { rows, exclude, .. } => FilterPredicate::Tuples {
                with: with.iter().map(|c| c.column.clone()).collect(),
                rows,
                exclude,
            },
            p => p,
        });
        Some((
            keeps,
            column,
            FilterInputUse {
                id,
                shape,
                value_type,
                saved_keeps_all,
                with,
            },
        ))
    }

    /// Rule 7: what a filter action keeps on a target when marks of its source are selected
    /// (a scenario's selection): the rows whose values of the mapped fields form one of the
    /// selected marks' tuples, each field read as the target worksheet's dimension. One field
    /// is a member list (`In`); several are `Tuples`, never one list per field. A null in a
    /// selected mark blocks: what Tableau keeps for it is not established.
    ///
    /// Rule 9: a selection of marks the workbook saves ("Keep Only" or "Exclude" on marks of
    /// several dimensions, no action setting it) is planned the same way over the worksheet's
    /// own instances of the selection's levels; an exclusion keeps the rows whose values form
    /// none of the tuples (`NotIn` for one field, `Tuples` with `exclude` for several). Its
    /// refusals are `selectionFilter:tuples`, and a null in a mark `nullMember`.
    fn selection(
        &mut self,
        filter: &FilterInfo,
        fields: &[ResolvedField],
        tuples: &[Vec<String>],
        exclude: bool,
    ) -> Option<(Keeps, ColumnRef)> {
        let model = self.model;
        let node = Some(&filter.id);
        let saved = filter.drivers.actions.is_empty();
        let refuse = || {
            if saved {
                b::SELECTION_FILTER.member("tuples")
            } else {
                b::ACTION_FILTER.raise()
            }
        };
        if fields.is_empty() {
            self.block(refuse(), node, "a selection that filters on no field");
            return None;
        }
        let mut columns = Vec::new();
        for field in fields {
            let Some(instance) = field.instance.as_ref().and_then(|id| model.instance(id)) else {
                self.block(
                    refuse(),
                    node,
                    "a field of the selection has no instance on the target",
                );
                return None;
            };
            columns.push(self.instance_column(instance)?);
        }
        let mut rows = Vec::new();
        for tuple in tuples {
            if tuple.len() != columns.len() {
                self.block(
                    refuse(),
                    node,
                    "a selected mark without a value for every field",
                );
                return None;
            }
            let mut row = Vec::new();
            for (raw, (_, t)) in tuple.iter().zip(&columns) {
                if raw == "%null%" {
                    let raise = if saved {
                        b::NULL_MEMBER.raise()
                    } else {
                        b::ACTION_FILTER.raise()
                    };
                    self.block(
                        raise,
                        node,
                        "a selected mark with a null value: what the filter keeps for it is not \
                         established",
                    );
                    return None;
                }
                row.push(self.member(filter, raw, *t)?);
            }
            rows.push(row);
        }
        let deviation = if saved { None } else { self.options.deviation };
        if deviation == Some(Deviation::ActionFieldsFirstOnly) {
            rows = rows
                .into_iter()
                .map(|r| r.into_iter().take(1).collect())
                .collect();
            columns.truncate(1);
        }
        if deviation == Some(Deviation::ActionTuplesIndependent) {
            let mut lists: Vec<Vec<Literal>> = vec![Vec::new(); columns.len()];
            for row in &rows {
                for (list, v) in lists.iter_mut().zip(row) {
                    list.push(v.clone());
                }
            }
            let mut product: Vec<Vec<Literal>> = vec![Vec::new()];
            for mut list in lists {
                list.sort();
                list.dedup();
                product = product
                    .iter()
                    .flat_map(|p| {
                        list.iter().map(move |v| {
                            let mut p = p.clone();
                            p.push(v.clone());
                            p
                        })
                    })
                    .collect();
            }
            rows = product;
        }
        rows.sort();
        rows.dedup();
        let mut columns = columns.into_iter().map(|(c, _)| c);
        let column = columns.next()?;
        let with: Vec<ColumnRef> = columns.collect();
        let predicate = match (rows.is_empty(), with.is_empty(), exclude) {
            (true, _, false) => FilterPredicate::Empty,
            (true, _, true) => return Some((None, column)),
            (false, true, false) => FilterPredicate::members(rows.into_iter().flatten().collect()),
            (false, true, true) => {
                FilterPredicate::not_members(rows.into_iter().flatten().collect())
            }
            (false, false, _) => FilterPredicate::Tuples {
                with,
                rows,
                exclude,
            },
        };
        Some((Some(predicate), column))
    }

    /// The column an action filter tests: the row value of the one field its generated field
    /// is built from. A filter that keeps no row (`nothing`) tests no value, so the first of
    /// several fields serves.
    fn action_column(&mut self, filter: &FilterInfo, nothing: bool) -> Option<ColumnRef> {
        let model = self.model;
        let node = Some(&filter.id);
        let generated = filter.field.field.as_ref().and_then(|id| model.field(id));
        let base = match generated {
            Some(f) if f.kind == FieldKind::ActionFilter => match f.depends_on.as_slice() {
                [one] => model.field(one),
                [first, _, ..] if nothing => model.field(first),
                _ => None,
            },
            _ => None,
        };
        let Some(base) = base else {
            self.block(
                b::ACTION_FILTER.raise(),
                node,
                "an action filter's field is not built from exactly one field",
            );
            return None;
        };
        let row = self.lowering.field_row(base)?;
        Some(self.column(&row, &field_label(base), &[&base.id]))
    }

    /// Rule 10: a set on the Filters shelf, planned as a dimension filter listing the set's
    /// members on the set's field.
    fn set_filter(&mut self, filter: &'a FilterInfo, stage: Stage) -> Option<Planned<'a>> {
        let node = Some(&filter.id);
        let model = self.model;
        let Some(set) = filter.field.field.as_ref().and_then(|id| model.field(id)) else {
            self.block(
                b::UNRESOLVED_FILTER_FIELD.raise(),
                node,
                "the filtered set does not resolve to a field",
            );
            return None;
        };
        let form = filter.group_form.as_ref();
        let function = form.and_then(|f| f.function.as_deref());
        let builder = form.and_then(|f| f.builder.as_deref());
        let refusal = match (set.kind, set.set.as_ref()) {
            // Members selected in a view: refused whatever form they are saved in, until proven.
            _ if builder == Some("lasso-group") => Some((
                "markGroup",
                "a group of marks selected in a view on the Filters shelf",
            )),
            (FieldKind::Set, Some(_)) => None,
            (FieldKind::Set, None) => Some(match function {
                Some("end") => ("topNSet", "a top-N set on the Filters shelf"),
                Some("filter") => ("conditionSet", "a condition set on the Filters shelf"),
                _ => (
                    "set",
                    "a set on the Filters shelf whose definition is not a list of members of one \
                     field",
                ),
            }),
            (FieldKind::Inclusions | FieldKind::Exclusions, _) => Some((
                "markGroup",
                "a group of marks selected in a view on the Filters shelf",
            )),
            (FieldKind::ActionFilter, _) => Some((
                "actionGroup",
                "a filter action's group on the Filters shelf with no selection",
            )),
            _ => Some(("group", "a group on the Filters shelf with no selection")),
        };
        let refusal = refusal.or_else(|| {
            if matches!(filter.scope, FilterScope::DataSource { .. }) {
                Some(("dataSource", "a set in a data source filter"))
            } else if controlled(model, filter) {
                Some((
                    "setControl",
                    "a set on the Filters shelf shown as an In/Out control",
                ))
            } else {
                None
            }
        });
        if let Some((member, message)) = refusal {
            self.block(
                b::SELECTION_FILTER.member(member),
                node,
                format!("{message} ({})", set.name),
            );
            return None;
        }
        let definition = set.set.as_ref()?;
        let stage = match stage {
            Stage::ContextFilter => Stage::ContextFilter,
            Stage::FixedAndTopN => Stage::DimensionFilter,
            other => {
                self.block(
                    b::MEMBER_FILTER_STAGE.member(format_args!("{other:?}")),
                    node,
                    format!("a set filter at stage {other:?} is not planned"),
                );
                return None;
            }
        };
        if stage == Stage::ContextFilter
            && self.options.deviation == Some(Deviation::ContextFilterIgnored)
        {
            return None;
        }
        let Some(level) = model.field(&definition.level) else {
            self.block(
                b::UNRESOLVED_FILTER_FIELD.raise(),
                node,
                format!("the field of the set {} does not resolve", set.name),
            );
            return None;
        };
        let row = self.lowering.field_row(level)?;
        let value_type = row.value_type;
        let column = self.column(&row, &field_label(level), &[&level.id]);
        let mode = if self.options.deviation == Some(Deviation::SetFilterInverted) {
            match definition.mode {
                MemberMode::Include => MemberMode::Exclude,
                MemberMode::Exclude => MemberMode::Include,
                MemberMode::All => MemberMode::None,
                MemberMode::None => MemberMode::All,
            }
        } else {
            definition.mode
        };
        let members = FilterKind::Members {
            mode,
            members: definition.members.clone(),
            ranges: Vec::new(),
        };
        let keeps = match kind_keeps(model, filter, &members, value_type, self.options.deviation) {
            Ok(keeps) => keeps,
            Err((raise, message)) => {
                self.block(raise, node, message);
                return None;
            }
        };
        self.lowering.sets.insert(set.id.clone());
        // Keeps every row: not in Tableau's query.
        let predicate = keeps?;
        Some(Planned::Query(QueryFilter {
            filter: filter.id.clone(),
            stage,
            column,
            predicate,
            interactive: false,
            origin: FilterOrigin::Workbook,
            parameter: None,
            computed: None,
            input: None,
            order: None,
        }))
    }
}

/// One planned filter.
enum Planned<'a> {
    Query(QueryFilter),
    Measure(PendingMeasureFilter<'a>),
    /// A top-N filter, and the measure it ranks by.
    Top(QueryFilter, PendingMeasureFilter<'a>),
}

/// An optional attribute of a filter as written, for a message.
fn shown(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("(absent)")
}

/// The instance of the copy of a ranking measure that the deliberate violation
/// [`Deviation::TopNRankedAtOtherValue`] ranks by.
fn ranked_at_other_value(instance: &NodeId) -> NodeId {
    const RANKED: rfm_ir::NodeKind = rfm_ir::NodeKind::new("ranked");
    instance.child(RANKED, "at another value")
}

/// Whether an instance aggregates its field.
fn is_aggregate(instance: &ColumnInstance) -> bool {
    instance.role == ViewRole::Measure
        || matches!(
            instance.derivation,
            InstanceDerivation::Aggregate { .. } | InstanceDerivation::UserAggregate
        )
}

/// The generated field of a filter action, when the filter is on one.
fn action_field<'m>(model: &'m SemanticModel, filter: &FilterInfo) -> Option<&'m Field> {
    filter
        .field
        .field
        .as_ref()
        .and_then(|id| model.field(id))
        .filter(|f| f.kind == FieldKind::ActionFilter)
}

/// Whether a filter is on a filter action's generated field built from exactly one field.
fn built_from_one_field(model: &SemanticModel, filter: &FilterInfo) -> bool {
    action_field(model, filter).is_some_and(|f| f.depends_on.len() == 1)
}

/// Whether a filter on a filter action's generated field that records no action (no
/// `ui-action-filter`) keeps every member: it keeps every row, so it is not in Tableau's query,
/// and the action reaches the target through its own input (`actions::with_action_filters`).
fn unlinked_action_filter_keeps_all(model: &SemanticModel, filter: &FilterInfo) -> bool {
    action_field(model, filter).is_some()
        && matches!(
            filter.kind,
            FilterKind::Members {
                mode: MemberMode::All,
                ..
            }
        )
        && !controlled(model, filter)
}

/// Where a filter's state comes from.
pub(super) fn origin(model: &SemanticModel, filter: &FilterInfo) -> FilterOrigin {
    if filter.id.kind() == SCENARIO_FILTER.as_str() {
        FilterOrigin::Scenario
    } else if !filter.drivers.actions.is_empty() {
        let mut actions = filter.drivers.actions.clone();
        actions.sort();
        actions.dedup();
        FilterOrigin::Action { actions }
    } else if controlled(model, filter) {
        FilterOrigin::Control
    } else {
        FilterOrigin::Workbook
    }
}

/// Whether a hidden-members filter's control is the card of another, not hidden, filter of the
/// same worksheet on the same field instance (the resolver gives a control to every filter on
/// the card's field).
fn card_elsewhere(model: &SemanticModel, filter: &FilterInfo) -> bool {
    model.filters.iter().any(|other| {
        other.id != filter.id
            && !other.hidden
            && other.scope == filter.scope
            && other.field.field == filter.field.field
            && other.field.reference.name == filter.field.reference.name
            && controlled(model, other)
    })
}

/// Whether a viewer sets a worksheet filter through a filter control: the control's own filter,
/// or a filter sharing its filter group (on the same field instance, held by another worksheet),
/// which the control sets as well.
pub(crate) fn controlled(model: &SemanticModel, filter: &FilterInfo) -> bool {
    filter.drivers.control
        || filter.group.as_ref().is_some_and(|group| {
            crate::work::count(|w| w.filter_scans += 1);
            model.filters.iter().any(|other| {
                other.drivers.control
                    && other.group.as_ref() == Some(group)
                    && matches!(other.scope, FilterScope::Worksheet { .. })
                    && other.field.field == filter.field.field
                    && other.field.reference.name == filter.field.reference.name
            })
        })
}

/// The filter input that sets a worksheet filter, by its id, and the input's shape: the filter
/// one on-select filter action sets on a target (`actions.rs`), or a filter
/// control's filter (one input per control, shared through its filter group) that no action,
/// parameter or clock also sets, whose kind is a member list or a range. `None` for every other
/// filter: a viewer cannot change what it keeps in a query's text.
///
/// The kind read is the saved one ([`FilterInfo::saved`]) when a scenario rewrote it, so that
/// the input is the same in every state.
///
/// A control shared through a filter group is one input only when every worksheet filter of the
/// group it sets is that input with the same shape ([`group_disagrees`]); otherwise none of
/// them is, and the control is refused (`filterControl:groupShape`).
pub(crate) fn filter_input(
    model: &SemanticModel,
    filter: &FilterInfo,
) -> Option<(String, FilterShape)> {
    FilterInputs::new(model).of(filter)
}

/// [`filter_input`] for many filters of one model, each filter group's members looked up once:
/// asking every member of a group shared by many worksheets would otherwise pass over the
/// model's filters once per member for its control and once more for its group's agreement.
pub(crate) struct FilterInputs<'m> {
    model: &'m SemanticModel,
    groups: BTreeMap<(String, Option<NodeId>, String), GroupFacts>,
}

/// What a filter group's members on one field instance share.
#[derive(Clone, Copy)]
struct GroupFacts {
    /// One of them is a filter control's own filter, so each is [`controlled`].
    controlled: bool,
    /// [`group_disagrees`].
    disagrees: bool,
}

impl<'m> FilterInputs<'m> {
    pub(crate) fn new(model: &'m SemanticModel) -> Self {
        Self {
            model,
            groups: BTreeMap::new(),
        }
    }

    /// [`filter_input`] of `filter`, a filter of the model.
    pub(crate) fn of(&mut self, filter: &FilterInfo) -> Option<(String, FilterShape)> {
        crate::work::count(|w| w.filters_tested += 1);
        if let Some(action) = super::actions::action_input_id(self.model, filter) {
            return Some(action);
        }
        let facts = filter.group.as_ref().map(|group| {
            let key = (
                group.clone(),
                filter.field.field.clone(),
                filter.field.reference.name.clone(),
            );
            let model = self.model;
            *self
                .groups
                .entry(key)
                .or_insert_with(|| group_facts(model, filter))
        });
        let controlled = filter.drivers.control || facts.is_some_and(|f| f.controlled);
        let input = control_input_of(self.model, filter, controlled)?;
        if facts.is_some_and(|f| f.disagrees) {
            return None;
        }
        Some(input)
    }
}

/// Whether [`filter_input`] could give `filter` the input `id`: the only ids it gives a filter
/// are `action:<the filter's id>` and `control:<its group, or else its id>`. A cheap test that
/// spares a scan of a model's filters for one input the full test on every other filter, whose
/// cost grows with the filters of the model (each looks for its group's other filters).
pub(crate) fn could_set(filter: &FilterInfo, id: &str) -> bool {
    if let Some(rest) = id.strip_prefix("action:") {
        return rest == filter.id.as_str();
    }
    id.strip_prefix("control:")
        .is_some_and(|rest| match &filter.group {
            Some(group) => rest == group,
            None => rest == filter.id.as_str(),
        })
}

/// Whether `filter` belongs to a filter group whose control sets worksheet filters that cannot
/// share one input: some of them are a control's input ([`control_input_of`]) and others are not
/// (set by an action, a parameter or the clock as well, or of a kind a viewer cannot change in a
/// query's text), or two take states of different shapes (a member list and a range, or a
/// dimension's range and a measure's). A group none of whose filters is an input agrees: it has
/// no input to share, and each filter is planned at its state. The value types cannot differ: the
/// filters of one control have the same field and instance. A filter a scenario added is not the
/// workbook's and is not counted.
pub(crate) fn group_disagrees(model: &SemanticModel, filter: &FilterInfo) -> bool {
    filter.group.is_some() && group_facts(model, filter).disagrees
}

/// The facts of the filter group of `filter` (one that has a group) on its field instance, in
/// one pass over the model's filters: the members share the group and the field instance, so
/// whether each is [`controlled`] is its own control flag or the group's having a control.
fn group_facts(model: &SemanticModel, filter: &FilterInfo) -> GroupFacts {
    crate::work::count(|w| w.filter_scans += 1);
    let in_group: Vec<&FilterInfo> = model
        .filters
        .iter()
        .filter(|other| {
            other.group.is_some()
                && other.group == filter.group
                && matches!(other.scope, FilterScope::Worksheet { .. })
                && other.field.field == filter.field.field
                && other.field.reference.name == filter.field.reference.name
        })
        .collect();
    let group_controlled = in_group.iter().any(|other| other.drivers.control);
    let members = in_group.into_iter().filter(|other| {
        other.id.kind() != SCENARIO_FILTER.as_str() && (other.drivers.control || group_controlled)
    });
    let mut shapes =
        members.map(|other| control_input_of(model, other, true).map(|(_, shape)| shape));
    let disagrees = match shapes.next() {
        Some(first) => shapes.any(|shape| shape != first),
        None => false,
    };
    GroupFacts {
        controlled: group_controlled,
        disagrees,
    }
}

/// [`filter_input`] for a control's filter, before its group is checked, given whether the
/// filter is [`controlled`].
fn control_input_of(
    model: &SemanticModel,
    filter: &FilterInfo,
    controlled: bool,
) -> Option<(String, FilterShape)> {
    control_input(model, filter, controlled).ok()
}

/// Why a worksheet filter has no filter input ([`filter_input`]): a viewer cannot change what it
/// keeps in a query's text, so a control that shows it is drawn but sets nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoFilterInput {
    /// A data source or extract filter: the derive step applies it, not a query.
    NotWorksheet,
    /// A filter a scenario added, not the workbook's.
    Scenario,
    /// The planner ties no filter control to it or a filter of its group. Said of a filter
    /// whose control is drawn, this means the drawn control and the planner matched different
    /// filters: a disagreement to chase, not a cause.
    NotControlled,
    /// An action sets it as well.
    Action,
    /// A parameter sets it as well.
    Parameter,
    /// It reads the clock.
    Clock,
    /// It is an action's own filter that the plan does not serve: an action's filter on its
    /// own field that the plan serves takes the action's input first.
    ActionField,
    /// Its kind is not a member list or a range: `topN`, `condition`, `tuples`, `otherKind`,
    /// or `relativeDate` (which the assembler never draws as a control, so it is never said
    /// of a drawn one).
    Kind(&'static str),
    /// Its stage is undecided.
    StageUndecided,
    /// No control sets a filter of this stage and shape: a list of members (`range` false) or
    /// a range (`range` true) at `stage`.
    Stage {
        /// The filter's stage.
        stage: Stage,
        /// Whether it is a range.
        range: bool,
    },
    /// Its control sets, through its filter group, filters that cannot share one input
    /// ([`group_disagrees`]).
    GroupShape,
}

impl NoFilterInput {
    /// A short stable label: the reason's name.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::NotWorksheet => "dataSourceFilter",
            Self::Scenario => "scenarioFilter",
            Self::NotControlled => "controlNotMatched",
            Self::Action => "actionSets",
            Self::Parameter => "parameterSets",
            Self::Clock => "clock",
            Self::ActionField => "actionField",
            Self::Kind(kind) => kind,
            Self::StageUndecided => "stageUndecided",
            Self::Stage { stage, .. } => match stage {
                Stage::Row => "stage:row",
                Stage::DataSourceFilter => "stage:dataSourceFilter",
                Stage::ContextFilter => "stage:contextFilter",
                Stage::FixedAndTopN => "stage:fixedAndTopN",
                Stage::DimensionFilter => "stage:dimensionFilter",
                Stage::IncludeExclude => "stage:includeExclude",
                Stage::Aggregate => "stage:aggregate",
                Stage::MeasureFilter => "stage:measureFilter",
                Stage::TableCalc => "stage:tableCalc",
                Stage::TableCalcFilter => "stage:tableCalcFilter",
            },
            Self::GroupShape => "groupShape",
        }
    }

    /// The reason in words.
    #[must_use]
    pub fn message(self) -> String {
        match self {
            Self::NotWorksheet => "a data source filter is applied when the data is staged".into(),
            Self::Scenario => "the filter is a scenario's, not the workbook's".into(),
            Self::NotControlled => {
                "the planner ties no filter control to the filter or its group".into()
            }
            Self::Action => "an action sets the filter as well".into(),
            Self::Parameter => "a parameter sets the filter as well".into(),
            Self::Clock => "the filter reads the clock".into(),
            Self::ActionField => {
                "the filter is an action's own filter, which the plan does not serve".into()
            }
            Self::Kind(_) => "the filter is not a list or a range of members or values".into(),
            Self::StageUndecided => "the filter's stage is undecided".into(),
            Self::Stage { range, .. } => format!(
                "no control sets {} at the filter's stage ({})",
                if range {
                    "a range"
                } else {
                    "a list of members"
                },
                self.key().trim_start_matches("stage:")
            ),
            Self::GroupShape => {
                "the filters the control sets through its group cannot share one input".into()
            }
        }
    }
}

/// Why [`filter_input`] gives `filter`, a filter of the model, no input; `None` when it gives
/// one.
#[must_use]
pub fn no_filter_input(model: &SemanticModel, filter: &FilterInfo) -> Option<NoFilterInput> {
    if filter_input(model, filter).is_some() {
        return None;
    }
    let controlled =
        filter.drivers.control || (filter.group.is_some() && group_facts(model, filter).controlled);
    // The only other way to no input: the group's filters disagree.
    Some(
        control_input(model, filter, controlled)
            .err()
            .unwrap_or(NoFilterInput::GroupShape),
    )
}

/// [`control_input_of`], or why the filter has no input.
fn control_input(
    model: &SemanticModel,
    filter: &FilterInfo,
    controlled: bool,
) -> Result<(String, FilterShape), NoFilterInput> {
    if !matches!(filter.scope, FilterScope::Worksheet { .. }) {
        return Err(NoFilterInput::NotWorksheet);
    }
    if filter.id.kind() == SCENARIO_FILTER.as_str() {
        return Err(NoFilterInput::Scenario);
    }
    if !controlled {
        return Err(NoFilterInput::NotControlled);
    }
    if !filter.drivers.actions.is_empty() {
        return Err(NoFilterInput::Action);
    }
    if !filter.drivers.parameters.is_empty() {
        return Err(NoFilterInput::Parameter);
    }
    if super::param_filters::reads_clock(model, filter) {
        return Err(NoFilterInput::Clock);
    }
    let action_field = filter
        .field
        .field
        .as_ref()
        .and_then(|id| model.field(id))
        .is_some_and(|f| f.kind == FieldKind::ActionFilter);
    if action_field {
        return Err(NoFilterInput::ActionField);
    }
    let range = match filter.saved.as_ref().unwrap_or(&filter.kind) {
        FilterKind::Members { .. } => false,
        FilterKind::MemberRange { .. } | FilterKind::Range { .. } => true,
        FilterKind::RelativeDate { .. } => return Err(NoFilterInput::Kind("relativeDate")),
        FilterKind::TopN { .. } => return Err(NoFilterInput::Kind("topN")),
        FilterKind::Condition { .. } => return Err(NoFilterInput::Kind("condition")),
        FilterKind::Tuples { .. } => return Err(NoFilterInput::Kind("tuples")),
        FilterKind::Other { .. } => return Err(NoFilterInput::Kind("otherKind")),
    };
    let shape = match (filter.stage.ok_or(NoFilterInput::StageUndecided)?, range) {
        (Stage::DimensionFilter | Stage::ContextFilter, false) => FilterShape::Members,
        (Stage::DimensionFilter | Stage::ContextFilter, true) => FilterShape::Range,
        (Stage::MeasureFilter, true) => FilterShape::MeasureRange,
        (stage, range) => return Err(NoFilterInput::Stage { stage, range }),
    };
    let id = match &filter.group {
        Some(group) => format!("control:{group}"),
        None => format!("control:{}", filter.id),
    };
    Ok((id, shape))
}

/// A filter's use of its input ([`filter_input`]), with whether the saved state keeps every
/// row: read from the saved kind when a scenario rewrote the filter, else from what the filter
/// keeps in this state (`keeps`).
fn input_use(
    model: &SemanticModel,
    filter: &FilterInfo,
    t: ScalarType,
    keeps: &Keeps,
    deviation: Option<Deviation>,
) -> Option<FilterInputUse> {
    let (id, shape) = filter_input(model, filter)?;
    let saved_keeps_all = match &filter.saved {
        Some(saved) => kind_keeps(model, filter, saved, t, deviation).is_ok_and(|k| k.is_none()),
        None => keeps.is_none(),
    };
    Some(FilterInputUse {
        id,
        shape,
        value_type: t,
        saved_keeps_all,
        with: Vec::new(),
    })
}

/// Why a filter's kind has no predicate: the blocker and its message.
pub(crate) type Refusal = (crate::blockers::Raise, String);

/// What a filter kind keeps, over values of type `t`: [`Sheet::keeps`] for the filter's own
/// kind, and the state of a filter input read from the kind a scenario wrote.
pub(crate) fn kind_keeps(
    model: &SemanticModel,
    filter: &FilterInfo,
    kind: &FilterKind,
    t: ScalarType,
    deviation: Option<Deviation>,
) -> Result<Keeps, Refusal> {
    let bound = |raw: &Option<String>| -> Result<Option<Literal>, Refusal> {
        raw.as_deref()
            .map(|raw| read_bound(model, filter, raw, t))
            .transpose()
    };
    match kind {
        FilterKind::Members {
            mode,
            members,
            ranges,
        } => {
            let include = match mode {
                MemberMode::All => return Ok(None),
                MemberMode::None => return Ok(Some(FilterPredicate::Empty)),
                MemberMode::Include => true,
                MemberMode::Exclude => false,
            };
            let mut values = Vec::new();
            for raw in members {
                if raw == "%null%" {
                    if deviation != Some(Deviation::NullMemberIgnored) {
                        values.push(Literal::Null);
                    }
                    continue;
                }
                values.push(read_member(model, filter, raw, t)?);
            }
            let spans = member_spans(model, filter, ranges, t)?;
            Ok(dax::member_predicate(include, values, spans))
        }
        FilterKind::MemberRange { from, to } => {
            if from.is_none() && to.is_none() {
                return Err((
                    b::MEMBER_RANGE_FILTER.member("bounds"),
                    "a member range without bounds".to_owned(),
                ));
            }
            let (min, max) = (bound(from)?, bound(to)?);
            in_natural_order(model, filter, t, min.as_ref().zip(max.as_ref()))?;
            Ok(range(min, max, false, deviation))
        }
        FilterKind::Range {
            min,
            max,
            included_values,
        } => {
            let keep_null = match included_values.as_deref() {
                Some("in-range") => false,
                Some("in-range-or-null") => true,
                Some("non-null") => return Ok(range(None, None, false, deviation)),
                Some("null") => {
                    return Ok(Some(FilterPredicate::members(vec![Literal::Null])));
                }
                Some("all") => return Ok(None),
                other => {
                    return Err((
                        b::RANGE_FILTER.raise(),
                        format!("the included values {other:?} are not recognized"),
                    ));
                }
            };
            Ok(range(bound(min)?, bound(max)?, keep_null, deviation))
        }
        FilterKind::TopN { .. }
        | FilterKind::Condition { .. }
        | FilterKind::RelativeDate { .. }
        | FilterKind::Tuples { .. }
        | FilterKind::Other { .. } => Err((
            b::MEMBER_FILTER_STAGE.member("kind"),
            "the filter's kind has no predicate".to_owned(),
        )),
    }
}

/// The runs of members of a member list ([`FilterKind::Members::ranges`]), read as values of
/// type `t`: each end as a member, on a field in its natural order ([`in_natural_order`]).
fn member_spans(
    model: &SemanticModel,
    filter: &FilterInfo,
    ranges: &[MemberSpan],
    t: ScalarType,
) -> Result<Vec<ValueSpan>, Refusal> {
    let mut spans = Vec::new();
    for span in ranges {
        let min = read_bound(model, filter, &span.from, t)?;
        let max = read_bound(model, filter, &span.to, t)?;
        in_natural_order(model, filter, t, Some((&min, &max)))?;
        spans.push(ValueSpan { min, max });
    }
    Ok(spans)
}

/// Rule 8: a run of members (`range` in a member list, or a member range) is the members from
/// one end to the other in the field's order, and a query compares values; the two agree when
/// the field's order is its values' own. A worksheet's sort, by hand, by a measure or from the
/// toolbar, does not change that order (shown on three public workbooks, one of each). Refused
/// (`memberRangeFilter:order`) where no evidence says the order is the values': the data
/// source sorts the field by default by hand or by another field, or the ends are out of
/// order; a boolean has no order of its values (`memberRangeFilter:type`). Text is in the order
/// of its own values under the column's declared collation, which is how Tableau compares it
/// (Hyper under that collation: a binary column compares code points, so `CSAT` sorts before
/// `Calls`; shown on two public workbooks), not the model's case-insensitive order: the query
/// compares a rank column ([`QueryFilter::order`], `Sheet::text_order`).
pub(crate) fn in_natural_order(
    model: &SemanticModel,
    filter: &FilterInfo,
    t: ScalarType,
    ends: Option<(&Literal, &Literal)>,
) -> Result<(), Refusal> {
    let order = |why: &str| {
        Err((
            b::MEMBER_RANGE_FILTER.member("order"),
            format!("a run of members on a field {why}"),
        ))
    };
    if t == ScalarType::Boolean {
        return Err((
            b::MEMBER_RANGE_FILTER.member("type"),
            "a run of members of a boolean".to_owned(),
        ));
    }
    if let Some((lo, hi)) = ends
        && t != ScalarType::String
        && dax::exceeds(lo, hi).unwrap_or(true)
    {
        return order("whose ends are out of order");
    }
    let base = filter.field.field.as_ref().and_then(|id| model.field(id));
    let instance = filter
        .field
        .instance
        .as_ref()
        .and_then(|id| model.instance(id));
    if let Some(base) = base {
        let names_base = |key: &str| {
            let inner = key.trim_start_matches('[').trim_end_matches(']');
            let named = match inner.split(':').collect::<Vec<_>>().as_slice() {
                [_, name, _] => *name,
                _ => inner,
            };
            named == base.name.trim_start_matches('[').trim_end_matches(']')
        };
        let sorted = model
            .datasources
            .iter()
            .filter(|d| d.name == base.datasource)
            .flat_map(|d| d.field_default_sorts.keys())
            .any(|key| names_base(key) || instance.is_some_and(|i| i.name == *key));
        if sorted {
            return order("that its data source sorts by hand or by another field");
        }
    }
    Ok(())
}

/// Whether a filter's member list holds runs of members.
fn has_ranges(filter: &FilterInfo) -> bool {
    [Some(&filter.kind), filter.saved.as_ref()]
        .into_iter()
        .flatten()
        .any(|k| matches!(k, FilterKind::Members { ranges, .. } if !ranges.is_empty()))
}

/// A member of a member list, read as a value of type `t`. The composite date parts
/// use their calendar keys (`yyyymm` or `yyyymmdd`).
pub(crate) fn read_member(
    model: &SemanticModel,
    filter: &FilterInfo,
    raw: &str,
    t: ScalarType,
) -> Result<Literal, Refusal> {
    if t == ScalarType::Integer && raw != "%null%" && is_date_part(model, filter, DatePart::My) {
        if let Some(v) = my_member(raw) {
            return Ok(v);
        }
    } else if let Some(v) = member_literal(raw, t) {
        return Ok(v);
    }
    if t == ScalarType::Date
        && is_date_part(model, filter, DatePart::Mdy)
        && let Some(v) = mdy_member(raw)
    {
        return Ok(v);
    }
    let raise = if t == ScalarType::String && has_escape(raw) {
        b::QUOTED_MEMBER.raise()
    } else {
        b::FILTER_MEMBER.raise()
    };
    Err((raise, format!("member {raw} cannot be read as {t:?}")))
}

fn is_date_part(model: &SemanticModel, filter: &FilterInfo, wanted: DatePart) -> bool {
    filter
        .field
        .instance
        .as_ref()
        .and_then(|id| model.instance(id))
        .is_some_and(|i| {
            matches!(
                i.derivation,
                InstanceDerivation::DatePart { part } | InstanceDerivation::DateTrunc { part }
                    if part == wanted
            )
        })
}

/// A bound of a range: a member read as a value of type `t`, an integer column's bound
/// also as a real (a range on a whole-number aggregate can have a fractional bound).
fn read_bound(
    model: &SemanticModel,
    filter: &FilterInfo,
    raw: &str,
    t: ScalarType,
) -> Result<Literal, Refusal> {
    if raw == "%null%" {
        return Err((b::FILTER_MEMBER.raise(), "a range bound is null".to_owned()));
    }
    if t == ScalarType::Integer
        && !is_date_part(model, filter, DatePart::My)
        && member_literal(raw, t).is_none()
        && let Some(v) = member_literal(raw, ScalarType::Real)
    {
        return Ok(v);
    }
    read_member(model, filter, raw, t)
}

/// A range predicate, with the range deviations applied; a range that keeps every row is no
/// predicate.
fn range(
    min: Option<Literal>,
    max: Option<Literal>,
    keep_null: bool,
    deviation: Option<Deviation>,
) -> Keeps {
    let (min, max) = if deviation == Some(Deviation::RangeBoundsExclusive) {
        (min.map(|v| nudge(v, true)), max.map(|v| nudge(v, false)))
    } else {
        (min, max)
    };
    let keep_null = keep_null || deviation == Some(Deviation::RangeKeepsNull);
    if min.is_none() && max.is_none() && keep_null {
        return None;
    }
    Some(FilterPredicate::Range {
        min,
        max,
        keep_null,
    })
}

/// The next value after (`up`) or before a bound, for [`Deviation::RangeBoundsExclusive`]:
/// an integer by one, a real to the adjacent double, a date by a day, a date-time by a second.
/// Text is left as it is.
fn nudge(value: Literal, up: bool) -> Literal {
    let step: i64 = if up { 1 } else { -1 };
    match value {
        Literal::Integer { value } => Literal::Integer {
            value: value.saturating_add(step),
        },
        Literal::Real { value: text } => match literal::real(&text) {
            Some(v) => Literal::Real {
                value: format_real(adjacent(v, up)),
            },
            None => Literal::Real { value: text },
        },
        Literal::Date { value: text } => match literal::date(&text) {
            Some((y, m, d)) => {
                let (y, m, d) = civil(days(y, m, d) + step);
                Literal::Date {
                    value: format!("{y:04}-{m:02}-{d:02}"),
                }
            }
            None => Literal::Date { value: text },
        },
        Literal::DateTime { value: text } => match literal::date_time(&text) {
            Some(((y, m, d), (hh, mm, ss))) => {
                let seconds = (days(y, m, d) * 86_400) + i64::from(hh * 3600 + mm * 60 + ss) + step;
                let (y, m, d) = civil(seconds.div_euclid(86_400));
                let s = seconds.rem_euclid(86_400);
                Literal::DateTime {
                    value: format!(
                        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
                        s / 3600,
                        s % 3600 / 60,
                        s % 60
                    ),
                }
            }
            None => Literal::DateTime { value: text },
        },
        other => other,
    }
}

/// The adjacent finite double above (`up`) or below `v`.
fn adjacent(v: f64, up: bool) -> f64 {
    if v == 0.0 {
        let tiny = f64::from_bits(1);
        return if up { tiny } else { -tiny };
    }
    let bits = v.to_bits();
    let away = (v > 0.0) == up;
    let next = f64::from_bits(if away { bits + 1 } else { bits - 1 });
    if next.is_finite() { next } else { v }
}

/// Days since 1970-01-01 of a calendar date.
fn days(y: u32, m: u32, d: u32) -> i64 {
    let (y, m, d) = (i64::from(y), i64::from(m), i64::from(d));
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The calendar date of a day number since 1970-01-01.
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Whether a string member (`"…"`) has a double quote or a backslash inside; when
/// [`member_literal`] refuses such a member, its escaping is not the one Tableau writes.
fn has_escape(raw: &str) -> bool {
    raw.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .is_some_and(|inner| inner.contains(['"', '\\']))
}

/// An exact month/year key, not just any integer.
fn my_member(raw: &str) -> Option<Literal> {
    if raw.len() != 6 || !raw.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let value: i64 = raw.parse().ok()?;
    (value >= 100 && (1..=12).contains(&(value % 100))).then_some(Literal::Integer { value })
}

/// A month/day/year member, written `yyyymmdd`, as a date.
fn mdy_member(raw: &str) -> Option<Literal> {
    if raw.len() != 8 || !raw.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let date = format!("{}-{}-{}", raw.get(..4)?, raw.get(4..6)?, raw.get(6..)?);
    literal::date(&date)?;
    Some(Literal::Date { value: date })
}

/// A value as a filter member, the text [`member_literal`] reads back as the value: a string in
/// double quotes with `"`, `#`, `%` and a backslash escaped by a backslash, a number, `true` or
/// `false`, `#yyyy-mm-dd#`, `#yyyy-mm-dd hh:mm:ss#`, and `%null%`.
pub(crate) fn member_text(value: &Literal) -> String {
    match value {
        Literal::Null => "%null%".to_owned(),
        Literal::Boolean { value } => value.to_string(),
        Literal::Integer { value } => value.to_string(),
        Literal::Real { value } => value.clone(),
        Literal::String { value } => {
            let mut out = String::with_capacity(value.len() + 2);
            out.push('"');
            for c in value.chars() {
                if matches!(c, '"' | '#' | '%' | '\\') {
                    out.push('\\');
                }
                out.push(c);
            }
            out.push('"');
            out
        }
        Literal::Date { value } => format!("#{value}#"),
        Literal::DateTime { value } => format!("#{}#", value.replacen('T', " ", 1)),
    }
}

/// The filter kind that keeps what a filter input of `shape` keeps in `state`: the kind a
/// state writes on each filter the input sets ([`kind_keeps`] reads it back).
///
/// # Errors
///
/// A state the shape does not take.
pub(crate) fn state_kind(
    shape: FilterShape,
    state: &FilterPredicate,
) -> Result<FilterKind, String> {
    let members = |mode: MemberMode, values: &[Literal]| FilterKind::Members {
        mode,
        members: values.iter().map(member_text).collect(),
        ranges: Vec::new(),
    };
    let range = |min: Option<String>, max: Option<String>, included: &str| FilterKind::Range {
        min,
        max,
        included_values: Some(included.to_owned()),
    };
    Ok(match (shape, state) {
        (_, FilterPredicate::Empty) => members(MemberMode::None, &[]),
        (FilterShape::Members | FilterShape::Tuples, FilterPredicate::All) => {
            members(MemberMode::All, &[])
        }
        (
            FilterShape::Tuples,
            FilterPredicate::Tuples {
                rows,
                exclude: false,
                ..
            },
        ) => FilterKind::Tuples {
            fields: Vec::new(),
            tuples: rows
                .iter()
                .map(|row| row.iter().map(member_text).collect())
                .collect(),
            exclude: false,
        },
        (FilterShape::Members, FilterPredicate::In { values, ranges }) if ranges.is_empty() => {
            members(MemberMode::Include, values)
        }
        (FilterShape::Members, FilterPredicate::NotIn { values, ranges }) if ranges.is_empty() => {
            members(MemberMode::Exclude, values)
        }
        (FilterShape::Range | FilterShape::MeasureRange, FilterPredicate::All) => {
            range(None, None, "all")
        }
        (
            FilterShape::Range | FilterShape::MeasureRange,
            FilterPredicate::In { values, ranges },
        ) if *values == [Literal::Null] && ranges.is_empty() => range(None, None, "null"),
        (
            FilterShape::Range | FilterShape::MeasureRange,
            FilterPredicate::Range {
                min: None,
                max: None,
                keep_null: false,
            },
        ) => range(None, None, "non-null"),
        (
            FilterShape::Range | FilterShape::MeasureRange,
            FilterPredicate::Range {
                min,
                max,
                keep_null,
            },
        ) => range(
            min.as_ref().map(member_text),
            max.as_ref().map(member_text),
            if *keep_null {
                "in-range-or-null"
            } else {
                "in-range"
            },
        ),
        (shape, state) => {
            return Err(format!(
                "a filter input of shape {shape:?} has no state {state:?}"
            ));
        }
    })
}

/// A filter member, as Tableau writes it, read as a value of type `t`.
pub(crate) fn member_literal(raw: &str, t: ScalarType) -> Option<Literal> {
    if raw == "%null%" {
        return None;
    }
    match t {
        ScalarType::String => {
            let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
            Some(Literal::String {
                value: unescape_member(inner)?,
            })
        }
        ScalarType::Integer => raw
            .parse::<i64>()
            .ok()
            .map(|value| Literal::Integer { value }),
        ScalarType::Real => {
            raw.parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(|v| Literal::Real {
                    value: format_real(v),
                })
        }
        ScalarType::Boolean => match raw.to_ascii_lowercase().as_str() {
            "true" => Some(Literal::Boolean { value: true }),
            "false" => Some(Literal::Boolean { value: false }),
            _ => None,
        },
        ScalarType::Date => {
            let inner = raw.strip_prefix('#')?.strip_suffix('#')?;
            let date = inner.split(' ').next()?;
            let rest = inner.get(date.len()..).unwrap_or_default().trim();
            if !(rest.is_empty() || rest == "00:00:00") || literal::date(date).is_none() {
                return None;
            }
            Some(Literal::Date {
                value: date.to_owned(),
            })
        }
        ScalarType::DateTime => {
            let inner = raw.strip_prefix('#')?.strip_suffix('#')?;
            let (date, time) = inner.split_once(' ').unwrap_or((inner, "00:00:00"));
            if literal::date(date).is_none() || literal::time(time).is_none() {
                return None;
            }
            Some(Literal::DateTime {
                value: format!("{date}T{time}"),
            })
        }
    }
}

/// The text of a string member between its quotes. Tableau writes a double quote, `#`, `%` and
/// a backslash in a member as the character after a backslash (`\"`, `\#`, `\%`, `\\`); any
/// other escape, a trailing backslash or a double quote that is not escaped is refused. A
/// string parameter's value and members are written the same way.
pub(crate) fn unescape_member(inner: &str) -> Option<String> {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                e @ ('"' | '#' | '%' | '\\') => out.push(e),
                _ => return None,
            },
            '"' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// Whether `expr` reads a level-of-detail value: one computed in the query, or a FIXED value
/// lowered to a window over the rows.
fn holds_lod_value(expr: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        found |= matches!(e.node, ExprNode::Lod { .. } | ExprNode::Window { .. });
    });
    found
}

/// Whether a computed text compares in a run as the model compares it whatever Tableau's
/// collation for it: every value `expr` can take is a literal (a group's labels: a conditional
/// whose branches and default are literals), every literal and every end of the runs in
/// `predicate` is plain (ASCII letters, digits and spaces), and a comparison by code point and
/// one without case place each value on the same side of each end. Where the two agree, so does
/// ICU's root order at any strength, which weighs such text as the comparison without case and
/// case only between values equal otherwise.
fn closed_text_agrees(expr: &TypedExpr, predicate: &FilterPredicate) -> bool {
    fn plain(s: &str) -> bool {
        s.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ')
    }
    fn literal(e: &TypedExpr) -> Option<&str> {
        match &e.node {
            ExprNode::Literal {
                value: Literal::String { value },
            } => Some(value),
            _ => None,
        }
    }
    let values: Option<Vec<&str>> = match &expr.node {
        ExprNode::If {
            branches,
            otherwise,
        } => branches
            .iter()
            .map(|b| literal(&b.then))
            .chain(otherwise.iter().map(|o| literal(o)))
            .collect(),
        _ => literal(expr).map(|v| vec![v]),
    };
    let Some(values) = values else {
        return false;
    };
    let ends: Option<Vec<&str>> = match predicate {
        FilterPredicate::Range { min, max, .. } => {
            min.iter().chain(max.iter()).map(text_end).collect()
        }
        FilterPredicate::In { ranges, .. } | FilterPredicate::NotIn { ranges, .. } => ranges
            .iter()
            .flat_map(|span| [&span.min, &span.max])
            .map(text_end)
            .collect(),
        _ => None,
    };
    let Some(ends) = ends else {
        return false;
    };
    values.iter().chain(&ends).all(|v| plain(v))
        && values.iter().all(|v| {
            ends.iter()
                .all(|e| v.cmp(e) == v.to_ascii_lowercase().cmp(&e.to_ascii_lowercase()))
        })
}

/// The text of an end of a run; `None` for an end of another type.
fn text_end(end: &Literal) -> Option<&str> {
    match end {
        Literal::String { value } => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_members_are_unescaped_by_backslash() {
        let text = |v: &str| {
            Some(Literal::String {
                value: v.to_owned(),
            })
        };
        assert_eq!(
            member_literal(r#""12\" North""#, ScalarType::String),
            text("12\" North")
        );
        assert_eq!(
            member_literal(r#""\"\#1 \% \\""#, ScalarType::String),
            text("\"#1 % \\")
        );
        for raw in [
            r#""say ""hi""""#,
            r#""back\slash""#,
            r#""12" North""#,
            r#""trailing\""#,
        ] {
            assert_eq!(member_literal(raw, ScalarType::String), None, "{raw}");
            assert!(has_escape(raw), "{raw}");
        }
    }

    #[test]
    fn members_are_read_by_type() {
        assert_eq!(
            member_literal("\"East\"", ScalarType::String),
            Some(Literal::String {
                value: "East".to_owned()
            })
        );
        assert_eq!(
            member_literal("2021", ScalarType::Integer),
            Some(Literal::Integer { value: 2021 })
        );
        assert_eq!(
            member_literal("#2021-03-04#", ScalarType::Date),
            Some(Literal::Date {
                value: "2021-03-04".to_owned()
            })
        );
        assert_eq!(member_literal("%null%", ScalarType::String), None);
        assert_eq!(member_literal("East", ScalarType::String), None);
        assert_eq!(
            member_literal("#2021-03-04 10:00:00#", ScalarType::Date),
            None
        );
    }

    #[test]
    fn month_day_year_members_are_dates() {
        assert_eq!(
            mdy_member("20240229"),
            Some(Literal::Date {
                value: "2024-02-29".to_owned()
            })
        );
        for raw in ["20230229", "2024022", "202402290", "2024-02-2", "+2024022"] {
            assert_eq!(mdy_member(raw), None, "{raw}");
        }
    }

    #[test]
    fn month_year_members_are_whole_month_keys() {
        assert_eq!(
            my_member("219712"),
            Some(Literal::Integer { value: 219712 })
        );
        for raw in [
            "219700",
            "219713",
            "000001",
            "12",
            "21971201",
            "#2197-12-01#",
            "219712.0",
        ] {
            assert_eq!(my_member(raw), None, "{raw}");
        }
    }

    #[test]
    fn exclusive_bounds_move_to_the_adjacent_value() {
        let date = |v: &str| Literal::Date {
            value: v.to_owned(),
        };
        let dt = |v: &str| Literal::DateTime {
            value: v.to_owned(),
        };
        let real = |v: &str| Literal::Real {
            value: v.to_owned(),
        };
        assert_eq!(
            nudge(Literal::Integer { value: 2010 }, true),
            Literal::Integer { value: 2011 }
        );
        assert_eq!(nudge(date("2020-02-28"), true), date("2020-02-29"));
        assert_eq!(nudge(date("2021-01-01"), false), date("2020-12-31"));
        assert_eq!(
            nudge(dt("2023-12-31T23:59:59"), true),
            dt("2024-01-01T00:00:00")
        );
        assert_eq!(nudge(real("1.0"), true), real("1.0000000000000002"));
        assert_eq!(nudge(real("1.0"), false), real("0.9999999999999999"));
        assert_eq!(nudge(real("-1.0"), true), real("-0.9999999999999999"));
        let text = Literal::String {
            value: "M".to_owned(),
        };
        assert_eq!(nudge(text.clone(), true), text);
    }

    #[test]
    fn members_that_are_not_calendar_values_block() {
        for raw in ["#2021-02-30#", "#2021-13-01#", "#0000-01-01#"] {
            assert_eq!(member_literal(raw, ScalarType::Date), None, "{raw}");
        }
        for raw in ["#2021-01-01 24:00:00#", "#2021-01-01 10:61:00#"] {
            assert_eq!(member_literal(raw, ScalarType::DateTime), None, "{raw}");
        }
        assert_eq!(
            member_literal("#2021-01-01#", ScalarType::DateTime),
            Some(Literal::DateTime {
                value: "2021-01-01T00:00:00".to_owned()
            })
        );
        assert_eq!(member_literal("NaN", ScalarType::Real), None);
        assert_eq!(
            member_literal("1e-7", ScalarType::Real),
            Some(Literal::Real {
                value: "1e-7".to_owned()
            })
        );
    }
}
