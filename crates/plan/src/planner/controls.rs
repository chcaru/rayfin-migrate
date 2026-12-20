//! Filter controls: what each lists (its domain), and the query that lists it.
//!
//! A control is a filter of the planned query the viewer can change
//! ([`QueryFilter::interactive`], [`MeasureFilter::interactive`]); a scenario's step that sets
//! it keeps it a control. Its domain is planned from the worksheet's finished query, so it is
//! planned in the same state, and a blocked domain never blocks the worksheet. The rules, as
//! established against Tableau's `getDomainAsync` (`docs/spikes/filters.md`, filter controls):
//!
//! - **D1, members, all values in the database**: the distinct values of the column over the
//!   model table, under no worksheet filter. Data source filters apply, since the derive step
//!   applies them to the table. Null is a member; "(All)" is not ([`DomainForm::Database`]).
//! - **D2, members, only relevant values**: the distinct values under every filter of the
//!   worksheet but the control's own, through stage 4 ([`DomainForm::Rows`]). Where the
//!   worksheet has a measure filter that removes groups (stage 6), the members are those of the
//!   marks the measure filters keep, so the domain is read from the worksheet's query without
//!   the control's own filter ([`DomainForm::Marks`]); that needs the column grouped by the
//!   view, and blocks otherwise.
//! - **D2c, members of a context filter, only relevant values**: the distinct values under the
//!   other context filters alone (and the data source filters the derive step applies). Tableau
//!   lists a context filter's relevant values over the rows of its context (stage 2), so the
//!   top-N, dimension, action and measure filters of later stages do not narrow it: on a public
//!   workbook, five context controls list every member while the worksheet's dimension filter
//!   keeps no row ([`DomainForm::Rows`]).
//! - **D3, the range of a measure filter**: the lowest and highest value of the measure over
//!   the marks of the view under every dimension, context and action filter, and under no
//!   measure filter, its own included ([`DomainForm::Marks`]). Database and relevant agree.
//!
//! The order of members is ascending with null first: the query orders on its member column
//! alone, and the app lists "(All)" and then the members in that order (Tableau's, measured on
//! seattle's drop-downs).
//!
//! Where the workbook names no domain (no zone's or card's `values`), the control lists
//! Tableau's default, all values in the database (rule D1), and the plan says it was a default
//! ([`ControlPlan::defaulted`]): measured on seattle's drop-downs, where "(All)" and 19 members
//! are listed with 18 relevant, and "(All)" and 12 with 5 relevant. The filter's own
//! `ui-domain` does not name the control's listing: seattle's sliders whose filters say
//! `ui-domain='relevant'`, with no `values` on their zone or card, list every value in the
//! database in every state captured, as does a slider of a second workbook; the sliders that
//! list relevant values say `values='relevant'` on their zone. A zone or
//! card that names a listing this model does not read (`cascading`, `all`) blocks the domain
//! (`filterControl:values`). All values in context, a range on a dimension, a computed
//! dimension, and a worksheet with a top-N filter block the domain by name
//! (`filterControl:<what>`).

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnRef, ControlListing, ControlPlan, DomainForm, DomainQuery, ExistenceRule,
    FilterPredicate, MeasureFilter, MeasureNamesWiring, QueryFilter, QueryPlan, ResultColumn,
    ResultSource, RowExistence, ScalarType, WorksheetPlan,
};
use rfm_ir::semantic::{ControlDomain, FilterKind, SemanticModel, Stage};

use super::design::Design;
use super::options::Deviation;
use super::worksheet::oracle_field;
use crate::blockers as b;

/// The worksheet's controls, in the order of its query's filters then measure filters.
pub(super) fn controls(
    model: &SemanticModel,
    plan: &WorksheetPlan,
    designs: &[Design],
    deviation: Option<Deviation>,
) -> Vec<ControlPlan> {
    let Some(query) = &plan.query else {
        return Vec::new();
    };
    let cx = Cx {
        model,
        query,
        designs,
        deviation,
    };
    let mut out: Vec<ControlPlan> = query
        .filters
        .iter()
        .filter(|f| f.interactive)
        .map(|f| cx.members(f))
        .collect();
    out.extend(
        query
            .measure_filters
            .iter()
            .filter(|m| m.interactive)
            .map(|m| cx.range(m)),
    );
    if let Some(names) = &query.measure_names {
        let mut planned = control(model, &names.filter, ControlListing::Members);
        match &names.wiring {
            MeasureNamesWiring::Input { input, .. } => {
                planned.input = Some(input.id.clone());
                planned.measures = Some(names.members.clone());
            }
            MeasureNamesWiring::Refused { construct, message } => {
                planned.input = None;
                let key = construct.strip_prefix("domainMember:").unwrap_or(construct);
                planned.blockers.push(
                    b::DOMAIN_MEMBER
                        .member(key)
                        .at(Some(&names.filter), message),
                );
            }
        }
        out.push(planned);
    }
    out
}

struct Cx<'a> {
    model: &'a SemanticModel,
    query: &'a QueryPlan,
    designs: &'a [Design],
    deviation: Option<Deviation>,
}

/// A control before its query: the fields every control has.
fn control(model: &SemanticModel, filter: &NodeId, listing: ControlListing) -> ControlPlan {
    let info = model.filter(filter);
    let instance = info
        .and_then(|f| f.field.instance.as_ref())
        .and_then(|id| model.instance(id));
    ControlPlan {
        filter: filter.clone(),
        oracle_field: instance.map(oracle_field).unwrap_or_default(),
        group: info.and_then(|f| f.group.clone()),
        listing,
        domain: info.and_then(|f| f.drivers.domain),
        defaulted: false,
        slider: info.is_some_and(|f| f.drivers.slider),
        input: info
            .and_then(|f| super::filters::filter_input(model, f))
            .map(|(id, _)| id),
        measures: None,
        query: None,
        module: None,
        blockers: Vec::new(),
    }
}

fn blocked(mut control: ControlPlan, what: &str, message: impl Into<String>) -> ControlPlan {
    let node = control.filter.clone();
    control
        .blockers
        .push(b::FILTER_CONTROL.member(what).at(Some(&node), message));
    control
}

/// Why a control shared through a filter group whose filters cannot share one input is refused.
const GROUP_SHAPE: &str = "the filters the control sets through its group cannot share one input: \
                           some are a control's input and others are not, or they take states \
                           of different shapes";

impl Cx<'_> {
    /// Whether the control's filter group cannot share one input
    /// ([`super::filters::group_disagrees`]).
    fn group_disagrees(&self, control: &ControlPlan) -> bool {
        self.model
            .filter(&control.filter)
            .is_some_and(|f| super::filters::group_disagrees(self.model, f))
    }

    /// Rules D1 and D2.
    fn members(&self, filter: &QueryFilter) -> ControlPlan {
        let q = self.query;
        let mut control = control(self.model, &filter.filter, ControlListing::Members);
        if self.group_disagrees(&control) {
            return blocked(control, "groupShape", GROUP_SHAPE);
        }
        let kind = self
            .model
            .filter(&filter.filter)
            .map(|f| f.saved.as_ref().unwrap_or(&f.kind));
        if matches!(kind, Some(FilterKind::Range { .. })) {
            return blocked(
                control,
                "dimensionRange",
                "a range control on a dimension: which bounds it shows is not established",
            );
        }
        if matches!(filter.predicate, FilterPredicate::Top { .. }) {
            return blocked(
                control,
                "topN",
                "a top-N control lists a count, not members",
            );
        }
        if q.computed_dimensions
            .iter()
            .any(|d| d.column == filter.column)
            || q.computed_filters.iter().any(|c| c.column == filter.column)
        {
            return blocked(
                control,
                "computedDimension",
                "the control's column is computed in the query",
            );
        }
        let domain = match control.domain {
            None => {
                let unknown = self
                    .model
                    .filter(&filter.filter)
                    .and_then(|f| f.drivers.unknown_domain.clone());
                if let Some(values) = unknown {
                    return blocked(
                        control,
                        "values",
                        format!(
                            "the workbook says the control lists `{values}`, which is not \
                             established"
                        ),
                    );
                }
                // Tableau's default where the workbook names no domain: all values in the
                // database (measured on seattle's drop-downs).
                control.defaulted = true;
                if self.deviation == Some(Deviation::DefaultDomainRelevant) {
                    ControlDomain::Relevant
                } else {
                    ControlDomain::Database
                }
            }
            Some(ControlDomain::Context) => {
                return blocked(
                    control,
                    "context",
                    "a control listing all values in context is not established",
                );
            }
            Some(d) => d,
        };
        control.domain = Some(domain);
        let database = domain == ControlDomain::Database
            && self.deviation != Some(Deviation::DatabaseDomainFiltered);
        let own = |f: &QueryFilter| {
            f.filter == filter.filter && self.deviation != Some(Deviation::DomainOwnFilterApplied)
        };
        if database {
            return self.finish(
                control,
                self.grouped(filter, Vec::new(), DomainForm::Database),
            );
        }
        // Rule D2c: a context filter's relevant values are those of the rows its context keeps.
        let context = filter.stage == Stage::ContextFilter
            && self.deviation != Some(Deviation::ContextDomainSeesDimensionFilters);
        let sees = |f: &QueryFilter| !own(f) && (!context || f.stage <= Stage::ContextFilter);
        if q.filters
            .iter()
            .any(|f| sees(f) && matches!(f.predicate, FilterPredicate::Top { .. }))
        {
            return blocked(
                control,
                "topN",
                "a relevant domain beside a top-N filter is not established",
            );
        }
        let filters: Vec<QueryFilter> = q.filters.iter().filter(|f| sees(f)).cloned().collect();
        if filters
            .iter()
            .any(|f| q.computed_dimensions.iter().any(|d| d.column == f.column))
        {
            return blocked(
                control,
                "computedDimension",
                "a filter of the worksheet is on a column computed in the query",
            );
        }
        let removes_groups = q
            .measure_filters
            .iter()
            .any(|m| m.predicate != FilterPredicate::All);
        if !removes_groups || context {
            return self.finish(control, self.grouped(filter, filters, DomainForm::Rows));
        }
        // Rule D2 through the marks: the worksheet's query without the control's own filter.
        let Some(column) = q.result.iter().find(
            |r| matches!(&r.source, ResultSource::GroupBy { column } if *column == filter.column),
        ) else {
            return blocked(
                control,
                "marks",
                "a relevant domain under a measure filter, on a column the view does not group \
                 by: whether Tableau reads it from the marks is not established",
            );
        };
        if !q.grains.is_empty() {
            return blocked(
                control,
                "grains",
                "a relevant domain read from marks at several grains",
            );
        }
        let mut plan = q.clone();
        plan.filters = filters;
        let query = DomainQuery {
            plan,
            column: column.name.clone(),
            form: DomainForm::Marks,
        };
        self.finish(control, Some(query))
    }

    /// Rule D3.
    fn range(&self, filter: &MeasureFilter) -> ControlPlan {
        let q = self.query;
        let control = control(self.model, &filter.filter, ControlListing::Range);
        if self.group_disagrees(&control) {
            return blocked(control, "groupShape", GROUP_SHAPE);
        }
        if q.filters
            .iter()
            .any(|f| matches!(f.predicate, FilterPredicate::Top { .. }))
        {
            return blocked(
                control,
                "topN",
                "a range domain beside a top-N filter is not established",
            );
        }
        if !q.grains.is_empty() {
            return blocked(
                control,
                "grains",
                "a range domain over marks at several grains",
            );
        }
        let Some(measure) = q.measures.iter().find(|m| m.name == filter.measure) else {
            return blocked(control, "measure", "the filter's measure is not planned");
        };
        let mut plan = q.clone();
        if self.deviation != Some(Deviation::RangeDomainMeasureFiltered) {
            plan.measure_filters.clear();
        }
        let shown = plan.result.iter().find(
            |r| matches!(&r.source, ResultSource::Measure { name } if *name == filter.measure),
        );
        let column = if let Some(shown) = shown {
            shown.name.clone()
        } else {
            let name = unique(&plan.result, &measure.name);
            let instance = self
                .model
                .filter(&filter.filter)
                .and_then(|f| f.field.instance.clone())
                .unwrap_or_else(|| filter.filter.clone());
            plan.result.push(ResultColumn {
                name: name.clone(),
                instance,
                oracle_field: control.oracle_field.clone(),
                value_type: measure.expr.value_type,
                source: ResultSource::Measure {
                    name: measure.name.clone(),
                },
            });
            name
        };
        self.finish(
            control,
            Some(DomainQuery {
                plan,
                column,
                form: DomainForm::Marks,
            }),
        )
    }

    /// The column grouped alone under `filters`; `None` when its type is not known.
    fn grouped(
        &self,
        filter: &QueryFilter,
        filters: Vec<QueryFilter>,
        form: DomainForm,
    ) -> Option<DomainQuery> {
        let q = self.query;
        let value_type = self.value_type(&filter.column)?;
        let instance = self
            .model
            .filter(&filter.filter)
            .and_then(|f| f.field.instance.clone())
            .unwrap_or_else(|| filter.filter.clone());
        let oracle = self
            .model
            .instance(&instance)
            .map(oracle_field)
            .unwrap_or_default();
        let name = "member".to_owned();
        Some(DomainQuery {
            plan: QueryPlan {
                table: q.table.clone(),
                group_by: vec![filter.column.clone()],
                computed_dimensions: Vec::new(),
                computed_filters: super::param_dimensions::used_computed_filters(
                    q.computed_filters.clone(),
                    &filters,
                ),
                filters,
                measure_filters: Vec::new(),
                measure_names: None,
                lods: Vec::new(),
                measures: Vec::new(),
                table_calcs: Vec::new(),
                table_calc_filters: Vec::new(),
                full_ranges: Vec::new(),
                padded_along: Vec::new(),
                dense_along: Vec::new(),
                row_existence: RowExistence {
                    rule: ExistenceRule::Rows,
                    column: q.row_existence.column.clone(),
                },
                grains: Vec::new(),
                result: vec![ResultColumn {
                    name: name.clone(),
                    instance,
                    oracle_field: oracle,
                    value_type,
                    source: ResultSource::GroupBy {
                        column: filter.column.clone(),
                    },
                }],
                sets: Vec::new(),
                text_ranks: Vec::new(),
                manual_ranks: Vec::new(),
                // The guard is on the whole table: the worksheet's holds for its members.
                undecided_extremes: q.undecided_extremes.clone(),
                order_values: Vec::new(),
            },
            column: name,
            form,
        })
    }

    /// The type of a model column of the worksheet's designs.
    fn value_type(&self, column: &ColumnRef) -> Option<ScalarType> {
        self.designs
            .iter()
            .filter(|d| d.table == column.table)
            .flat_map(|d| &d.columns)
            .find(|c| c.name == column.column)
            .map(|c| c.value_type)
    }

    /// The control with its query, when the query has a form the emitter accepts.
    fn finish(&self, control: ControlPlan, query: Option<DomainQuery>) -> ControlPlan {
        let Some(query) = query else {
            return blocked(
                control,
                "column",
                "the control's column is not a column of the worksheet's model table",
            );
        };
        if let Err(e) = crate::dax::query(&query.plan) {
            return blocked(control, "emit", format!("the domain query: {e}"));
        }
        ControlPlan {
            query: Some(query),
            ..control
        }
    }
}

/// `base`, or `base` with a counter, whichever no result column has.
fn unique(result: &[ResultColumn], base: &str) -> String {
    super::design::unique(base, |n| result.iter().any(|r| r.name == n), " ")
}
