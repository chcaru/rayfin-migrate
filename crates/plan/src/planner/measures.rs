//! Measures: the aggregate of a field as the view aggregates it, a calculation that
//! aggregates itself, and the readable name of each.

pub(super) mod join_grain;

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnDefinition, ExprNode, FilterInputUse, FilterShape, Literal, MeasureNamesFilter,
    MeasureNamesWiring, MeasureValuesMember, NamedMember, ParameterSite, ResultColumn,
    ResultSource, ScalarFunction, ScalarType, TypedExpr,
};
use rfm_ir::semantic::{
    ACTION_FILTER, AggregateFunction, CalcLevel, ColumnInstance, FieldKind, FilterInfo, FilterKind,
    FilterScope, InstanceDerivation, MeasureDomain, MeasureMembers, MemberMode, MembersSource,
    Place, SCENARIO_FILTER, TailOrder, ViewRole,
};

use super::filters::{controlled, filter_input};
use super::grain::PaneSet;
use super::lod::holds_lod;
use super::makepoint;
use super::options::Deviation;
use super::params::ColumnUse;
use super::table_calcs::Quick;
use super::worksheet::{PendingMeasure, Sheet, oracle_field};
use crate::blockers as b;
use crate::expr::{Mark, aggregate_node, exact_lod, field_label, reads_no_row, typed};
use crate::functions::{self, Engine};
use crate::template::{MeasureNamesState, measure_names_kind_state};

/// What sets a Measure Names filter other than its own control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    /// A filter action.
    Action,
    /// An input added by a scenario step.
    Step,
    /// A parameter.
    Parameter,
}

/// Why a Measure Names filter's state is not decided by its control alone.
#[must_use]
pub fn measure_names_driver(filter: &FilterInfo) -> Option<Driver> {
    if filter.id.kind() == ACTION_FILTER.as_str() || !filter.drivers.actions.is_empty() {
        Some(Driver::Action)
    } else if filter.id.kind() == SCENARIO_FILTER.as_str() {
        Some(Driver::Step)
    } else if !filter.drivers.parameters.is_empty() {
        Some(Driver::Parameter)
    } else {
        None
    }
}

impl<'a> Sheet<'a> {
    /// The view's measures, then the extra arms of the Measure Names control; a measure that
    /// blocks is left out.
    pub(super) fn measures(&mut self, extra: &[NodeId]) -> Vec<PendingMeasure> {
        let ws = self.ws;
        let model = self.model;
        let mut measures = Vec::new();
        for id in ws.measures.iter().chain(extra) {
            let Some(instance) = model.instance(id) else {
                self.block(
                    b::UNRESOLVED_INSTANCE.raise(),
                    Some(id),
                    "a measure has no column instance",
                );
                continue;
            };
            self.lowering.params.at(ParameterSite::Measure {
                instance: instance.id.clone(),
            });
            if let Some(m) = self.measure(instance) {
                measures.push(m);
            }
        }
        measures
    }

    /// `function` of a row-level value `arg` (a field's, or an argument of a calculation's): the
    /// aggregate of the model column computing it, of its parameter-dependent form, or of the
    /// constant it is. `None` (with a blocker) when its parameters' values cannot be planned.
    pub(super) fn aggregate_of_row_value(
        &mut self,
        function: AggregateFunction,
        arg: TypedExpr,
        label: &str,
        represents: &[&NodeId],
        node: Option<&NodeId>,
        mark: Mark,
    ) -> Option<TypedExpr> {
        if let Some(q) = self.query_time_argument(&arg, label, represents) {
            return Some(aggregate_node(function, q));
        }
        if let Some(e) = self.large_domain_aggregate(function, &arg, label, represents) {
            return Some(e);
        }
        let constant =
            constant_aggregate(function, &arg, self.lowering.constants_per_mark).is_some();
        if !constant && !self.per_value(&arg, node, ColumnUse::InAggregate) {
            return None;
        }
        let label = self.lowering.state_label(mark, label, &[&arg]);
        // An argument holding a value computed in the query is not a column: it is planned as a
        // conditional aggregate (`lod.rs`); a constant one is no column at all
        // (`constant_aggregate`).
        if !holds_lod(&arg) && !constant {
            self.column(&arg, &label, represents);
        }
        Some(aggregate_node(function, arg))
    }

    pub(super) fn measure(&mut self, instance: &'a ColumnInstance) -> Option<PendingMeasure> {
        let model = self.model;
        let Some(field) = instance.field.as_ref().and_then(|id| model.field(id)) else {
            self.block(
                b::UNRESOLVED_FIELD.raise(),
                Some(&instance.id),
                format!("{} does not resolve to a field", instance.name),
            );
            return None;
        };
        if instance.role != ViewRole::Measure {
            self.block(
                b::MEASURE_ROLE.member(format_args!("{:?}", instance.role)),
                Some(&instance.id),
                "a measure instance does not act as a measure",
            );
            return None;
        }
        let node = Some(&instance.id);
        let mark = self.lowering.params.mark();
        let lods_from = self.lowering.lods.len();
        let is_table_calc = field.calc.as_ref().and_then(|c| c.level) == Some(CalcLevel::TableCalc);
        if is_table_calc && instance.derivation == InstanceDerivation::UserAggregate {
            let (expr, mut calc) = self.table_calc_field(instance, field)?;
            // P6 for the aggregates the calculation reads as query measures: its own
            // expression and its hidden measures. A total's body is computed per partition, as
            // a level-of-detail body is, and keeps P3.
            let label = field_label(field);
            let expr = self.query_time_measure(expr, &label, &[&field.id]);
            calc.hidden = std::mem::take(&mut calc.hidden)
                .into_iter()
                .map(|h| self.query_time_measure(h, &label, &[&field.id]))
                .collect();
            // The aggregates a window or a total reads are hidden measures and total bodies,
            // not part of `expr`: each gets the same per-value check as any other measure.
            let mut parts: Vec<&TypedExpr> = vec![&expr];
            parts.extend(&calc.hidden);
            parts.extend(calc.totals.iter().map(|t| &t.body));
            let mut ok = true;
            for part in &parts {
                ok &= self.per_value_measure(part, lods_from, node);
            }
            if !ok {
                return None;
            }
            let state = self.measure_state(mark, &parts);
            return Some(PendingMeasure {
                instance: instance.id.clone(),
                oracle_field: oracle_field(instance),
                name: field_label(field),
                state,
                expr,
                running_sum: None,
                calc: Some(calc),
            });
        }
        if self.lowering.maps {
            let generated = matches!(
                field.kind,
                FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude
            );
            if generated || makepoint::builds_point(model, field) {
                match self.sheet_point() {
                    Some(Ok(point)) if generated => {
                        return self.point_measure(instance, field, point);
                    }
                    Some(Ok(_)) => return self.point_value(instance, field),
                    Some(Err(refusal)) => {
                        self.refuse_point(&refusal, instance);
                        return None;
                    }
                    None => {}
                }
            }
        }
        if self.lowering.maps
            && matches!(
                field.kind,
                FieldKind::GeneratedLatitude
                    | FieldKind::GeneratedLongitude
                    | FieldKind::GeneratedGeometry
            )
            && self.has_places()
        {
            return self.geocode_measure(instance, field);
        }
        let quick = self.table_calc(instance);
        if matches!(
            field.kind,
            FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude
        ) {
            self.block(
                b::GENERATED.member(format_args!("{:?}", field.kind)),
                Some(&instance.id),
                format!(
                    "{} is a coordinate Tableau geocodes from its own geographic database; it is \
                     not in the data, so it is not reproduced",
                    instance.name
                ),
            );
            return None;
        }
        let (expr, name) = match &instance.derivation {
            InstanceDerivation::Aggregate { function } if field.kind == FieldKind::TableCount => {
                if *function != AggregateFunction::Count {
                    self.block(
                        b::GENERATED.member(format_args!("{:?}", field.kind)),
                        Some(&instance.id),
                        format!(
                            "{} aggregates the table's count of rows with {function:?}; only \
                             COUNT is planned",
                            instance.name
                        ),
                    );
                    return None;
                }
                // Every row has an object id, so its count is the number of rows. The field is
                // read: which logical table it counts decides the table the query is planned on.
                self.lowering.reads.insert(field.name.clone());
                let one = typed(
                    ScalarType::Integer,
                    false,
                    ExprNode::Literal {
                        value: Literal::Integer { value: 1 },
                    },
                );
                (
                    Some(aggregate_node(*function, one)),
                    format!("{}({})", aggregate_name(*function), field_label(field)),
                )
            }
            InstanceDerivation::Aggregate { function } => {
                let label = field_label(field);
                let expr = if exact_lod(field).is_some() {
                    self.lowering
                        .aggregate_of_field(*function, field)
                        .filter(|e| self.per_value_measure(e, lods_from, node))
                } else if let Some(value) = self.lowering.aggregate_of_decided_lod(*function, field)
                {
                    value.filter(|e| self.per_value_measure(e, lods_from, node))
                } else {
                    match self.lowering.field_under_aggregate(field) {
                        Some(arg) if self.lowering.exclude_inside(&arg) => self
                            .lowering
                            .exclude_aggregate(*function, &arg, node)
                            .flatten()
                            .and_then(|e| {
                                let e = self.query_time_measure(e, &label, &[&field.id]);
                                self.per_value_measure(&e, lods_from, node).then_some(e)
                            }),
                        Some(arg) => self.aggregate_of_row_value(
                            *function,
                            arg,
                            &label,
                            &[&field.id],
                            node,
                            mark,
                        ),
                        None => None,
                    }
                };
                (expr, format!("{}({label})", aggregate_name(*function)))
            }
            InstanceDerivation::UserAggregate => {
                let label = field_label(field);
                let expr = self.lowering.field_aggregate(field).and_then(|e| {
                    let e = self.query_time_measure(e, &label, &[&field.id]);
                    self.per_value_measure(&e, lods_from, node).then_some(e)
                });
                (expr, label)
            }
            other => {
                let raise = match other {
                    InstanceDerivation::None => b::DISAGGREGATED_MEASURE.raise(),
                    other => b::MEASURE_DERIVATION.member(other.family()),
                };
                self.block(
                    raise,
                    Some(&instance.id),
                    format!("{} is a measure without an aggregation", instance.name),
                );
                return None;
            }
        };
        let expr = expr?;
        let state = self.measure_state(mark, &[&expr]);
        let (expr, name, running_sum, calc) = match quick? {
            None => (expr, name, None, None),
            Some(Quick::RunningSum(rs)) => (expr, name, Some(rs), None),
            Some(Quick::PctTotal {
                addressing,
                partition,
            }) => {
                let (expr, calc) = Self::pct_total(expr, addressing, partition);
                (expr, format!("% of Total {name}"), None, Some(calc))
            }
            Some(Quick::Formula {
                formula,
                addressing,
                partition,
                sort,
            }) => {
                let (expr, calc) =
                    self.quick_formula(expr, formula, addressing, partition, sort, instance)?;
                (expr, formula.name(&name), None, Some(calc))
            }
        };
        Some(PendingMeasure {
            instance: instance.id.clone(),
            oracle_field: oracle_field(instance),
            name,
            state,
            expr,
            running_sum,
            calc,
        })
    }
}

/// Measure Names and Measure Values on the view: the result is unpivoted over the members.
pub(super) struct Unpivot {
    names: NodeId,
    values: NodeId,
    /// The Measure Names filter that lists the members; it selects measures, not rows.
    pub(super) filter: NodeId,
    /// The member instances, in drawing order when wired, otherwise in the filter's order.
    members: Vec<NodeId>,
    /// The control of the Measure Names filter, when it has one.
    wiring: Option<MeasureNamesWiring>,
    /// The measures on the marks cards carried on every member's row, as their own columns:
    /// those beside Measure Values, and members that are also on the cards.
    pub(super) carried: Vec<NodeId>,
}

impl Unpivot {
    /// The new measures the data plan computes without adding worksheet usages.
    pub(super) fn additional_measures(&self, saved: &[NodeId]) -> Vec<NodeId> {
        if self
            .wiring
            .as_ref()
            .and_then(MeasureNamesWiring::input)
            .is_none()
        {
            return Vec::new();
        }
        self.members
            .iter()
            .filter(|id| !saved.contains(id))
            .cloned()
            .collect()
    }

    /// The members folded into Measure Values: those that keep no column of their own at one
    /// grain (the carried members keep theirs).
    pub(super) fn folded(&self) -> Vec<NodeId> {
        self.members
            .iter()
            .filter(|m| !self.carried.contains(m))
            .cloned()
            .collect()
    }
}

impl<'a> Sheet<'a> {
    /// Measure Names and Measure Values, when both are on the view and the members are given
    /// by one Measure Names filter that keeps the listed members; any other use blocks.
    /// `panes` are the view's pane sets when its panes are at different grains.
    pub(super) fn unpivot(
        &mut self,
        filter_ids: &[NodeId],
        panes: Option<&[PaneSet]>,
    ) -> Option<Unpivot> {
        let model = self.model;
        let ws = self.ws;
        let kind_of = |id: Option<&NodeId>| {
            id.and_then(|id| model.instance(id))
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .map(|f| f.kind)
        };
        let on_view = |kind: FieldKind| {
            let ids: BTreeSet<&NodeId> = ws
                .usages
                .iter()
                .filter(|u| {
                    matches!(
                        u.place,
                        Place::Rows | Place::Columns | Place::Encoding { .. }
                    ) && kind_of(u.field.instance.as_ref()) == Some(kind)
                })
                .filter_map(|u| u.field.instance.as_ref())
                .collect();
            ids.into_iter().cloned().collect::<Vec<_>>()
        };
        let names = on_view(FieldKind::MeasureNames);
        let values = on_view(FieldKind::MeasureValues);
        let (names, values) = match (names.as_slice(), values.as_slice()) {
            ([], []) => return None,
            ([n], [v]) => (n.clone(), v.clone()),
            (n, []) => {
                // Planned as one grain per layer (`name_layers`), or blocked there.
                if panes.is_some_and(|sets| sets.iter().any(|s| s.name.is_some()))
                    || self
                        .blockers
                        .iter()
                        .any(|x| b::MEASURE_NAMES.matches(&x.construct))
                {
                    return None;
                }
                self.block(
                    b::MEASURE_NAMES.raise(),
                    n.first(),
                    "Measure Names is on the view without Measure Values, other than on the \
                     marks cards of a view whose layers each draw one axis measure",
                );
                return None;
            }
            ([], v) => {
                self.block(
                    b::MEASURE_VALUES.raise(),
                    v.first(),
                    "Measure Values is on the view without Measure Names",
                );
                return None;
            }
            (n, _) => {
                self.block(
                    b::MEASURE_VALUES.raise(),
                    n.first(),
                    "Measure Names or Measure Values is on the view more than once",
                );
                return None;
            }
        };
        let filters: Vec<&FilterInfo> = filter_ids
            .iter()
            .filter_map(|id| model.filter(id))
            .filter(|f| {
                f.field
                    .field
                    .as_ref()
                    .and_then(|id| model.field(id))
                    .is_some_and(|f| f.kind == FieldKind::MeasureNames)
            })
            .collect();
        let [filter] = filters.as_slice() else {
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(&values),
                "the members of Measure Values are not listed by exactly one Measure Names \
                 filter",
            );
            return None;
        };
        let keeps_listed = matches!(
            filter.kind,
            FilterKind::Members {
                mode: MemberMode::Include,
                ..
            }
        );
        if !keeps_listed || filter.context || !matches!(filter.scope, FilterScope::Worksheet { .. })
        {
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(&filter.id),
                "the Measure Names filter does not simply keep the listed measures",
            );
            return None;
        }
        // The one rule for the members (`SemanticModel::measure_members`), which the app's
        // drawing reads too; the order does not matter to the rows.
        let mut members: Vec<NodeId> = match model.measure_members(ws, &[]) {
            Ok(MeasureMembers {
                source: MembersSource::Filter { filter: f },
                members,
            }) if f == filter.id => members
                .into_iter()
                .filter(|id| {
                    model
                        .instance(id)
                        .is_some_and(|i| i.role == ViewRole::Measure)
                })
                .collect(),
            _ => Vec::new(),
        };
        if members.is_empty() {
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(&filter.id),
                "Measure Values has no members",
            );
            return None;
        }
        // Across grains, a measure drawn only at grains that do not draw Measure Values has rows
        // of its own, on which Measure Names and Measure Values are empty. In a view of layers,
        // the other layers draw it.
        let layers = panes.is_some_and(|sets| sets.iter().any(|s| s.values));
        let apart = |m: &NodeId| {
            layers
                || panes.is_some_and(|sets| {
                    sets.windows(2).any(|w| w[0].dimensions != w[1].dimensions)
                        && sets
                            .iter()
                            .all(|s| !(s.measures.contains(m) && s.measures.contains(&values)))
                })
        };
        // At one grain, a measure on the marks cards of the view's one layer is carried on every
        // member's row, as its own column (`view-shape.md`, "A measure beside Measure Values").
        let one_layer =
            panes.is_none() && ws.grain.panes.iter().filter(|p| p.pane != 0).count() <= 1;
        let on_cards = |m: &NodeId| {
            ws.usages.iter().all(|u| {
                u.field.instance.as_ref() != Some(m)
                    || !matches!(u.place, Place::Rows | Place::Columns | Place::Axis { .. })
            })
        };
        let mut carried = Vec::new();
        for m in ws
            .measures
            .iter()
            .filter(|m| !members.contains(m) && !apart(m))
        {
            if one_layer && on_cards(m) {
                carried.push(m.clone());
                continue;
            }
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(m),
                "a measure that is not a member of Measure Values is on the view with it, other \
                 than on the marks cards of a view of one layer at one grain",
            );
            return None;
        }
        // A member that is also on the marks cards is carried the same way: Tableau reports it
        // as its own column too, on every member's row.
        if one_layer {
            carried.extend(
                members
                    .iter()
                    .filter(|m| {
                        ws.usages.iter().any(|u| {
                            u.field.instance.as_ref() == Some(*m)
                                && matches!(u.place, Place::Encoding { .. })
                        })
                    })
                    .cloned(),
            );
        }
        let wiring = self.measure_names_wiring(filter, &mut members, &carried, panes);
        Some(Unpivot {
            names,
            values,
            filter: filter.id.clone(),
            members,
            wiring,
            carried,
        })
    }

    /// Checks the control's admissions in refusal order, replacing the saved members only
    /// when every extra arm can be planned and the drawing order is known.
    fn measure_names_wiring(
        &mut self,
        filter: &FilterInfo,
        members: &mut Vec<NodeId>,
        carried: &[NodeId],
        panes: Option<&[PaneSet]>,
    ) -> Option<MeasureNamesWiring> {
        let model = self.model;
        if !controlled(model, filter) {
            return None;
        }
        let refuse = |key: &str, message: String| {
            Some(MeasureNamesWiring::Refused {
                construct: b::DOMAIN_MEMBER.member(key).name().to_owned(),
                message,
            })
        };
        if let Some(driver) = measure_names_driver(filter) {
            let reason = match driver {
                Driver::Action => "set by a filter action",
                Driver::Step => "added by a scenario step",
                Driver::Parameter => "set by a parameter",
            };
            return refuse("driven", format!("the Measure Names filter is {reason}"));
        }
        let Some(entry) = model.measure_domain(&filter.id) else {
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(&filter.id),
                "the Measure Names control has no resolved domain entry",
            );
            return None;
        };
        let domain = match &entry.domain {
            MeasureDomain::Listed(domain) => domain,
            MeasureDomain::Unlisted(error) => {
                return refuse(
                    error.refusal.key(),
                    format!("the domain is not established for `{}`", error.subject),
                );
            }
        };
        let Some(order) = &entry.order else {
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(&filter.id),
                "the listed Measure Names domain has no drawing order",
            );
            return None;
        };
        if panes.is_some() || !carried.is_empty() {
            return refuse(
                "layout",
                "the view has several grains, layers or a carried measure".into(),
            );
        }
        if filter.group.is_some() {
            return refuse(
                "shared",
                "the Measure Names filter has a filter group".into(),
            );
        }
        let Some((id, FilterShape::Members)) = filter_input(model, filter) else {
            return None;
        };
        if domain.members.len() > 27 {
            return refuse(
                "bound",
                format!(
                    "the domain has {} members; the bound is 27",
                    domain.members.len()
                ),
            );
        }
        let mut trial = self.clone();
        let mut ordered = Vec::with_capacity(domain.members.len());
        for member in &order.members {
            if domain
                .members
                .iter()
                .any(|m| m.id == *member && m.field.is_none())
            {
                return refuse(
                    "arm",
                    format!("`{member}` cannot plan as a measure (unresolvedField)"),
                );
            }
            let instance = model.instances.iter().find(|instance| {
                instance.worksheet.as_ref() == Some(&self.ws.id)
                    && oracle_field(instance) == *member
            });
            let Some(instance) = instance else {
                return refuse(
                    "arm",
                    format!("`{member}` cannot plan as a measure (unresolvedInstance)"),
                );
            };
            if !members.contains(&instance.id)
                && let Err(construct) = trial.trial_measure_names_arm(instance)
            {
                return refuse(
                    "arm",
                    format!("`{member}` cannot plan as a measure ({construct})"),
                );
            }
            ordered.push(instance.id.clone());
        }
        if !order.saved_agrees {
            return refuse(
                "order",
                "the domain would change the saved drawing order".into(),
            );
        }
        if matches!(order.tail, TailOrder::Differs | TailOrder::HasCount) {
            return refuse(
                "unlistedOrder",
                "the manual sort does not establish the order of its unlisted members".into(),
            );
        }
        let ids: Vec<String> = domain
            .members
            .iter()
            .map(|member| member.id.clone())
            .collect();
        let Some(state @ (MeasureNamesState::All | MeasureNamesState::In(_))) =
            measure_names_kind_state(&filter.kind, &ids)
        else {
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(&filter.id),
                "a wired Measure Names query has no selected domain member",
            );
            return None;
        };
        let saved_keeps_all = filter.saved.as_ref().map_or_else(
            || state == MeasureNamesState::All,
            |saved| measure_names_kind_state(saved, &ids) == Some(MeasureNamesState::All),
        );
        *members = ordered;
        Some(MeasureNamesWiring::Input {
            input: FilterInputUse {
                id,
                shape: FilterShape::Members,
                value_type: ScalarType::String,
                with: Vec::new(),
                saved_keeps_all,
            },
            predicate: state.predicate(),
        })
    }

    fn trial_measure_names_arm(&mut self, instance: &'a ColumnInstance) -> Result<(), String> {
        let blockers = self.blockers.len();
        let lowering_blockers = self.lowering.blockers.len();
        let columns = self.design.columns.len();
        self.lowering.params.at(ParameterSite::Measure {
            instance: instance.id.clone(),
        });
        let measure = self.measure(instance);
        if let Some(blocker) = self
            .blockers
            .get(blockers)
            .or_else(|| self.lowering.blockers.get(lowering_blockers))
        {
            return Err(blocker.construct.clone());
        }
        let Some(measure) = measure.filter(|m| m.expr.value_type.is_numeric()) else {
            return Err(b::MEASURE_VALUES.raise().name().to_owned());
        };
        if let Some(key) = functions::unsupported(&measure.expr, Engine::Dax)
            .into_iter()
            .next()
            .or_else(|| functions::result_restriction(&measure.expr, Engine::Dax))
        {
            return Err(b::DAX.member(key).name().to_owned());
        }
        if let Some(key) = self
            .design
            .columns
            .iter()
            .skip(columns)
            .find_map(|column| match &column.definition {
                ColumnDefinition::Derived { expr } => functions::unsupported(expr, Engine::Spark)
                    .into_iter()
                    .next(),
                _ => None,
            })
        {
            return Err(b::SPARK.member(key).name().to_owned());
        }
        if let Err(error) = crate::sql::derive_sql(&self.design.clone().finish()) {
            return Err(b::SPARK
                .member(error.unsupported_key().unwrap_or("emit"))
                .name()
                .to_owned());
        }
        Ok(())
    }

    /// The control and its predicate, against the finished unpivoted column.
    pub(super) fn planned_measure_names(
        &self,
        unpivot: &Unpivot,
        result: &[ResultColumn],
    ) -> Option<MeasureNamesFilter> {
        let wiring = unpivot.wiring.as_ref()?;
        let column = result
            .iter()
            .find(|c| c.source == ResultSource::MeasureNames)?;
        let members = self
            .model
            .measure_domain(&unpivot.filter)
            .and_then(|entry| {
                let MeasureDomain::Listed(domain) = &entry.domain else {
                    return None;
                };
                Some(
                    domain
                        .members
                        .iter()
                        .map(|member| NamedMember {
                            id: member.id.clone(),
                            label: member.label.clone(),
                        })
                        .collect(),
                )
            })
            .unwrap_or_default();
        Some(MeasureNamesFilter {
            filter: unpivot.filter.clone(),
            column: format!("[{}]", crate::dax::escape_name(&column.name)),
            members,
            wiring: wiring.clone(),
        })
    }

    /// Under [`Deviation::CarriedMeasureOwnRows`], a view whose measures beside Measure Values
    /// would be carried on the members' rows, planned instead as two layers at the view's grain:
    /// the members' rows, and rows of their own for the other measures.
    pub(super) fn carried_as_layer(&self) -> Option<Vec<PaneSet>> {
        if self.options.deviation != Some(Deviation::CarriedMeasureOwnRows) {
            return None;
        }
        let model = self.model;
        let ws = self.ws;
        let kind = |id: &NodeId| {
            model
                .instance(id)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .map(|f| f.kind)
        };
        let values: Vec<NodeId> = ws
            .usages
            .iter()
            .filter_map(|u| u.field.instance.clone())
            .filter(|id| kind(id) == Some(FieldKind::MeasureValues))
            .collect();
        let members = model.measure_members(ws, &[]).ok()?.members;
        let others: BTreeSet<NodeId> = ws
            .measures
            .iter()
            .filter(|m| !members.contains(m))
            .cloned()
            .collect();
        if values.is_empty() || others.is_empty() {
            return None;
        }
        // Only the views the rule carries the other measures on.
        let one_layer = ws.grain.panes.iter().filter(|p| p.pane != 0).count() <= 1;
        let on_cards = others.iter().all(|m| {
            ws.usages.iter().all(|u| {
                u.field.instance.as_ref() != Some(m)
                    || !matches!(u.place, Place::Rows | Place::Columns | Place::Axis { .. })
            })
        });
        if !one_layer || !on_cards {
            return None;
        }
        let dimensions: BTreeSet<NodeId> = ws.grain.dimensions.iter().cloned().collect();
        Some(vec![
            PaneSet {
                dimensions: dimensions.clone(),
                measures: members.into_iter().chain(values).collect(),
                panes: vec![1],
                name: None,
                values: true,
            },
            PaneSet {
                dimensions,
                measures: others,
                panes: vec![2],
                name: None,
                values: false,
            },
        ])
    }

    /// Blocks a measure carried on the members' rows that is a table calculation: Measure
    /// Names is then a dimension of the view the calculation could address. A member is
    /// computed as a member, whatever else it is carried as.
    pub(super) fn check_carried(&mut self, unpivot: &Unpivot, measures: &[PendingMeasure]) {
        if let Some(m) = measures.iter().find(|m| {
            unpivot.carried.contains(&m.instance)
                && !unpivot.members.contains(&m.instance)
                && (m.calc.is_some() || m.running_sum.is_some())
        }) {
            let id = m.instance.clone();
            self.block(
                b::MEASURE_VALUES.raise(),
                Some(&id),
                "a table calculation beside Measure Values: whether it addresses Measure Names \
                 is not established",
            );
        }
    }

    /// The result with the members' columns replaced by Measure Names and Measure Values; the
    /// members in `keep` (in a view of layers, those another layer draws) keep their own
    /// columns as well, as that layer's rows fill them.
    pub(super) fn unpivot_result(
        &mut self,
        unpivot: &Unpivot,
        result: Vec<ResultColumn>,
        keep: &BTreeSet<NodeId>,
    ) -> Vec<ResultColumn> {
        let model = self.model;
        let mut columns = Vec::new();
        let mut rest = Vec::new();
        for c in result {
            if unpivot.members.contains(&c.instance) {
                if keep.contains(&c.instance) {
                    rest.push(c.clone());
                }
                columns.push(c);
            } else {
                rest.push(c);
            }
        }
        let mut members = Vec::new();
        for id in &unpivot.members {
            let Some(at) = columns.iter().position(|c| c.instance == *id) else {
                // The member blocked; its blocker says why.
                continue;
            };
            let column = columns.swap_remove(at);
            if !column.value_type.is_numeric() {
                self.block(
                    b::MEASURE_VALUES.raise(),
                    Some(id),
                    "a member of Measure Values is not a number",
                );
            }
            members.push(MeasureValuesMember {
                name: column.oracle_field,
                label: column.name,
                instance: column.instance,
                source: column.source,
            });
        }
        let mut result = rest;
        if members.is_empty() {
            // Every member blocked; their blockers say why.
            return result;
        }
        let free = |base: &str, result: &[ResultColumn]| {
            let mut name = base.to_owned();
            let mut k = 2;
            while result.iter().any(|c| c.name == name) {
                name = format!("{base} ({k})");
                k += 1;
            }
            name
        };
        let oracle = |id: &NodeId| model.instance(id).map(oracle_field).unwrap_or_default();
        let name = free("Measure Names", &result);
        result.push(ResultColumn {
            name,
            instance: unpivot.names.clone(),
            oracle_field: oracle(&unpivot.names),
            value_type: ScalarType::String,
            source: ResultSource::MeasureNames,
        });
        let name = free("Measure Values", &result);
        result.push(ResultColumn {
            name,
            instance: unpivot.values.clone(),
            oracle_field: oracle(&unpivot.values),
            value_type: ScalarType::Real,
            source: ResultSource::MeasureValues { members },
        });
        result
    }

    /// Adds the Measure Names column of a view planned as layers of Measure Names, after the
    /// grouping columns: on each row, the layer's name ([`rfm_ir::plan::GrainSet::measure_names`]).
    pub(super) fn names_column(&self, names: &NodeId, result: &mut Vec<ResultColumn>) {
        let model = self.model;
        let mut name = "Measure Names".to_owned();
        let mut k = 2;
        while result.iter().any(|c| c.name == name) {
            name = format!("Measure Names ({k})");
            k += 1;
        }
        let at = result
            .iter()
            .rposition(|c| matches!(c.source, ResultSource::GroupBy { .. }))
            .map_or(0, |i| i + 1);
        result.insert(
            at,
            ResultColumn {
                name,
                instance: names.clone(),
                oracle_field: model.instance(names).map(oracle_field).unwrap_or_default(),
                value_type: ScalarType::String,
                source: ResultSource::MeasureNames,
            },
        );
    }
}

/// Rule M1 (`docs/spikes/data-model.md`): `MIN`, `MAX`, `ATTR`, `AVG` or `MEDIAN` of a value
/// that reads no row (literals and parameters, through operators and scalar functions) is that
/// value, in every group that has a row: every row holds the same value, and an aggregate
/// that ignores how many rows hold it returns it (null for null). As a real number for `AVG`
/// and `MEDIAN` of an integer. Whether the group exists is the query's row rule, as for any
/// measure. `SUM`, `COUNT`, `COUNTD` and the deviations depend on the number of rows and are
/// not folded, except `SUM` when the value is taken once per mark (`per_mark`, rule M3: a data
/// source of several logical tables, where a value that reads no field belongs to no table).
pub(super) fn constant_aggregate(
    function: AggregateFunction,
    arg: &TypedExpr,
    per_mark: bool,
) -> Option<TypedExpr> {
    if !folds_constant(function, per_mark) || !reads_no_row(arg) {
        return None;
    }
    let value_type = aggregate_node(function, arg.clone()).value_type;
    if value_type == arg.value_type {
        return Some(arg.clone());
    }
    (arg.value_type == ScalarType::Integer && value_type == ScalarType::Real).then(|| {
        typed(
            ScalarType::Real,
            arg.nullable,
            ExprNode::Call {
                function: ScalarFunction::ToReal,
                args: vec![arg.clone()],
            },
        )
    })
}

/// Whether rules M1 and M3 fold `function` of a value that reads no row: the aggregations that
/// do not depend on how many rows hold the value, and `SUM` when the value is taken once per
/// mark.
pub(super) const fn folds_constant(function: AggregateFunction, per_mark: bool) -> bool {
    matches!(
        function,
        AggregateFunction::Min
            | AggregateFunction::Max
            | AggregateFunction::Attribute
            | AggregateFunction::Avg
            | AggregateFunction::Median
    ) || (per_mark && matches!(function, AggregateFunction::Sum))
}

pub(super) const fn aggregate_name(function: AggregateFunction) -> &'static str {
    match function {
        AggregateFunction::Sum => "SUM",
        AggregateFunction::Avg => "AVG",
        AggregateFunction::Min => "MIN",
        AggregateFunction::Max => "MAX",
        AggregateFunction::Count => "COUNT",
        AggregateFunction::CountD => "COUNTD",
        AggregateFunction::Median => "MEDIAN",
        AggregateFunction::Attribute => "ATTR",
        AggregateFunction::Collect => "COLLECT",
        AggregateFunction::Stdev => "STDEV",
        AggregateFunction::StdevP => "STDEVP",
        AggregateFunction::Var => "VAR",
        AggregateFunction::VarP => "VARP",
    }
}

/// The Tableau name of an aggregate node: `PERCENTILE` for the median node that carries a
/// fraction, [`aggregate_name`] otherwise.
pub(super) const fn aggregate_label(
    function: AggregateFunction,
    percentile: Option<&str>,
) -> &'static str {
    match (function, percentile) {
        (AggregateFunction::Median, Some(_)) => "PERCENTILE",
        _ => aggregate_name(function),
    }
}
