//! The seam between the data path and the app: per worksheet, the DAX the data path planned and,
//! for every column instance, the name of the result column that carries it.
//!
//! The builder matches a query module's fields to result columns through the column instance
//! both sides stand for, never by display name or position. [`DataQueries::from_plan`] is the
//! only place that reads the data path's plan; everything else sees [`DataQueries`].
//!
//! Inputs and modules: a planned query that reads inputs (parameters, the clock, filters a viewer
//! changes) carries the data plan's module in [`PlannedQuery::module`], as the planner wrote it,
//! its variants' result columns named as the service names them, by column instance;
//! [`DataQueries::inputs`] lists the plan's inputs.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::app::QueryFieldType;
use rfm_ir::plan::{
    ActionPlan, ColumnDefinition, ControlListing, ControlPlan, DashboardRequests, DataPlan,
    DomainForm, FusedVariant, HighlightPlan, MeasureValuesMember, ModuleInput, ModuleStatus,
    NamedMember, OrderValue, PlanInput, QueryPlan, QueryTemplate, QueryVariant, ResultSource,
    ScalarType, TemplateSegment, TotalKind, TotalPlan, UnservedAction, VariantCase,
};
use rfm_ir::semantic::ControlDomain;
use rfm_plan::template::State;

/// The queries the data path planned for a workbook's worksheets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataQueries {
    sheets: BTreeMap<NodeId, SheetData>,
    /// Per planned worksheet, the geocoded city columns its query reads (model table, Delta
    /// column): those a GeoNames city may place.
    cities: BTreeMap<NodeId, BTreeSet<(String, String)>>,
    /// Per geocoded column (model table, Delta column), the distinct members a GeoNames city
    /// placed when the data path staged them (`None`: not counted); `None` until the data path
    /// has run.
    geonames: Option<BTreeMap<(String, String), Option<u64>>>,
    inputs: Vec<PlanInput>,
    states: Vec<(String, Result<State, String>)>,
    fused: Vec<PlannedFused>,
    requests: Vec<DashboardRequests>,
    unserved_actions: Vec<UnservedAction>,
    domains: BTreeMap<(NodeId, NodeId), Result<PlannedDomain, Vec<String>>>,
    measure_controls: BTreeMap<(NodeId, NodeId), PlannedMeasureControl>,
    actions: Vec<ActionPlan>,
    highlights: Vec<HighlightPlan>,
}

/// A Measure Names control, which never lists members with a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedMeasureControl {
    /// The static members in the control's order.
    Members(Vec<NamedMember>),
    /// Why the control could not be wired.
    Refused {
        /// The `domainMember:*` key.
        construct: String,
        /// The planner's reason.
        message: String,
    },
}

/// The query that lists a filter control's members: the data plan's [`ControlPlan`] for one
/// worksheet's filter, with its text emitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedDomain {
    /// Which values the control lists: as the workbook says, or Tableau's default.
    pub domain: Option<ControlDomain>,
    /// The workbook names no domain and `domain` is Tableau's default
    /// ([`ControlPlan::defaulted`]).
    pub defaulted: bool,
    /// How the query is formed.
    pub form: DomainForm,
    /// The filtered instance's field id in the oracle capture.
    pub oracle_field: String,
    /// The column instance the members are values of.
    pub instance: NodeId,
    /// The result column that carries the members, as the service names it.
    pub column: ResultColumn,
    /// The query's text in the planned state.
    pub dax: String,
    /// The query in every state of the other filters it reads, when it reads any.
    pub module: Option<PlannedModule>,
}

/// A query that answers several worksheets of a dashboard together: the data plan's
/// [`rfm_ir::plan::FusedQuery`] as a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFused {
    /// Its name in the plan (`fused-1`, …).
    pub name: String,
    /// The dashboard.
    pub dashboard: NodeId,
    /// Its members, in the plan's order.
    pub members: Vec<NodeId>,
    /// The inputs any member reads; empty when none does.
    pub inputs: Vec<ModuleInput>,
    /// The plan's variants; one fused variant over the static text when no member reads an
    /// input.
    pub variants: Vec<FusedVariant>,
}

/// What the data path planned for one worksheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SheetData {
    /// A query that can be sent.
    Planned(PlannedQuery),
    /// No query: why, in the data path's words.
    Unplanned {
        /// The reasons, one line each.
        reasons: Vec<String>,
        /// The worksheet's remainder document ([`rfm_plan::remainder::render`]), when the plan
        /// keeps its hand-off.
        remainder: Option<String>,
    },
}

/// A planned query of one worksheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedQuery {
    /// The DAX text, as the data path runs it for gate G1.
    pub dax: String,
    /// The result columns, by the column instance each stands for.
    pub columns: BTreeMap<NodeId, ResultColumn>,
    /// The query in every state of the inputs it reads, when it reads any.
    pub module: Option<PlannedModule>,
    /// The grains, when the panes are at different grains: the result's grain column says which
    /// a row is at (1 for the first). Empty: one grain.
    pub grains: Vec<Grain>,
    /// The values that order a header's members, which the query returns as columns of their
    /// own ([`OrderValue`]).
    pub order_values: Vec<OrderValue>,
    /// The grand totals the data plan queries, in its order: the totals whose query can be
    /// emitted.
    pub totals: Vec<PlannedTotal>,
    /// The Measure Values members in drawing order, only when the Measure Names input is wired.
    pub measure_members: Option<Vec<MeasureValuesMember>>,
}

/// The query of a grand total of a worksheet (the data plan's [`rfm_ir::plan::TotalPlan`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedTotal {
    /// Which total: rows, columns or both.
    pub kind: TotalKind,
    /// The worksheet's column instances it aggregates across, in the worksheet query's order.
    pub across: Vec<NodeId>,
    /// The DAX text, as the data path runs it.
    pub dax: String,
    /// The result columns, by the column instance each stands for: the worksheet's less those
    /// of `across`.
    pub columns: BTreeMap<NodeId, ResultColumn>,
    /// The query in every state of the inputs it reads, when it reads any.
    pub module: Option<PlannedModule>,
}

/// A planned query that reads inputs: the data plan's module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedModule {
    /// Whether every state is served.
    pub status: ModuleStatus,
    /// The inputs it reads, sorted.
    pub inputs: Vec<ModuleInput>,
    /// The variants, in the plan's order.
    pub variants: Vec<PlannedVariant>,
}

/// A variant of a [`PlannedModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedVariant {
    /// The planner's query in these states.
    Served {
        /// Any of these cases; empty for every state.
        when: Vec<VariantCase>,
        /// The query.
        template: QueryTemplate,
        /// The result column of each column instance, as the service names it.
        columns: BTreeMap<NodeId, String>,
    },
    /// States that show no rows without issuing a query.
    Empty {
        /// Any of these cases; empty for every state.
        when: Vec<VariantCase>,
    },
    /// States the planner cannot plan the worksheet in: one case of the plan's unserved
    /// variant (none: every state no earlier variant serves).
    Unserved {
        /// The case.
        when: Option<VariantCase>,
        /// The check that names it (`module:<case>`).
        check: String,
        /// The constructs that block the planner there.
        constructs: Vec<String>,
    },
}

impl PlannedModule {
    /// The data plan's module, its variants' result columns named as the service names them,
    /// and each unserved variant split into one per case, each naming its check.
    #[must_use]
    pub fn from_plan(module: &rfm_ir::plan::QueryModule) -> Self {
        let mut variants = Vec::new();
        for variant in &module.variants {
            match variant {
                QueryVariant::Served {
                    when,
                    template,
                    result,
                } => variants.push(PlannedVariant::Served {
                    when: when.clone(),
                    template: template.clone(),
                    columns: result
                        .iter()
                        .map(|c| (c.instance.clone(), rfm_plan::dax::result_name(c)))
                        .collect(),
                }),
                QueryVariant::Empty { when } => {
                    variants.push(PlannedVariant::Empty { when: when.clone() })
                }
                QueryVariant::Unserved { when, constructs } => {
                    let cases: Vec<Option<&VariantCase>> = if when.is_empty() {
                        vec![None]
                    } else {
                        when.iter().map(Some).collect()
                    };
                    for case in cases {
                        variants.push(PlannedVariant::Unserved {
                            when: case.cloned(),
                            check: rfm_plan::template::check_name(case),
                            constructs: constructs.clone(),
                        });
                    }
                }
            }
        }
        Self {
            status: module.status,
            inputs: module.inputs.clone(),
            variants,
        }
    }
}

/// One grain of a query whose panes are at different grains, by result column name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grain {
    /// The worksheet's panes drawn at this grain, by pane index (the marks card for all panes,
    /// index 0, is never one).
    pub panes: Vec<usize>,
    /// The result columns the grain groups by.
    pub group_by: Vec<String>,
    /// The result columns of the measures evaluated at this grain.
    pub measures: Vec<String>,
    /// The result column of `Measure Names` and the value the grain's rows hold in it, when the
    /// query names the grain so (a layer of Measure Names).
    pub named: Option<(String, String)>,
}

impl PlannedQuery {
    /// The grain of a pane, 1-based, when the query has grains and one draws the pane.
    #[must_use]
    pub fn grain_of(&self, pane: usize) -> Option<u32> {
        let index = self.grains.iter().position(|g| g.panes.contains(&pane))?;
        u32::try_from(index + 1).ok()
    }
}

/// One result column of a planned query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultColumn {
    /// The name the result carries it under (`[name]`).
    pub name: String,
    /// Its type, in the app's terms.
    pub value_type: QueryFieldType,
}

impl DataQueries {
    /// No worksheet planned.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a worksheet's planned query.
    pub fn insert_planned(&mut self, worksheet: NodeId, query: PlannedQuery) {
        self.sheets.insert(worksheet, SheetData::Planned(query));
    }

    /// Records that a worksheet has no query, with the reasons.
    pub fn insert_unplanned(&mut self, worksheet: NodeId, reasons: Vec<String>) {
        self.sheets.insert(
            worksheet,
            SheetData::Unplanned {
                reasons,
                remainder: None,
            },
        );
    }

    /// The remainder document of a worksheet without a query, when the plan keeps one.
    #[must_use]
    pub fn remainder(&self, worksheet: &NodeId) -> Option<&str> {
        match self.sheets.get(worksheet)? {
            SheetData::Unplanned { remainder, .. } => remainder.as_deref(),
            SheetData::Planned(_) => None,
        }
    }

    /// What was planned for a worksheet; `None` when the data plan does not cover it.
    #[must_use]
    pub fn get(&self, worksheet: &NodeId) -> Option<&SheetData> {
        self.sheets.get(worksheet)
    }

    /// Whether a query was planned for a worksheet: the app shows its rows.
    #[must_use]
    pub fn planned(&self, worksheet: &NodeId) -> bool {
        matches!(self.sheets.get(worksheet), Some(SheetData::Planned(_)))
    }

    /// The inputs the modules read, in the data plan's order.
    #[must_use]
    pub fn inputs(&self) -> &[PlanInput] {
        &self.inputs
    }

    /// Sets the inputs the modules read.
    pub fn set_inputs(&mut self, inputs: Vec<PlanInput>) {
        self.inputs = inputs;
    }

    /// The state of the inputs in each scenario of the capture, in its order, or why a scenario
    /// has none; empty when not given.
    pub fn states(&self) -> &[(String, Result<State, String>)] {
        &self.states
    }

    /// Sets the inputs' state in each scenario of the capture (computed by the data path:
    /// `rfm_pipeline::scenario::input_states`).
    pub fn set_states(&mut self, states: Vec<(String, Result<State, String>)>) {
        self.states = states;
    }

    /// The fused queries, in the data plan's order.
    #[must_use]
    pub fn fused(&self) -> &[PlannedFused] {
        &self.fused
    }

    /// What an app may send for each dashboard: the data plan's requests, the statements of
    /// totals ([`rfm_ir::plan::RequestIssuer::Total`]) among them; the app issues a total only
    /// where its sheet draws it. A request left with no issuer is dropped, and a dashboard left
    /// with no request. The rule is [`rfm_plan::requests::sendable_requests`], which the
    /// conformance cases read too.
    #[must_use]
    pub fn requests(&self) -> &[DashboardRequests] {
        &self.requests
    }

    /// Records a fused query.
    pub fn push_fused(&mut self, fused: PlannedFused) {
        self.fused.push(fused);
    }

    /// The filter actions whose selection the data plan does not apply to some planned targets
    /// ([`DataPlan::unserved_actions`]).
    #[must_use]
    pub fn unserved_actions(&self) -> &[UnservedAction] {
        &self.unserved_actions
    }

    /// Sets the filter actions whose selection the data plan does not apply to some targets.
    pub fn set_unserved_actions(&mut self, unserved: Vec<UnservedAction>) {
        self.unserved_actions = unserved;
    }

    /// Sets, per geocoded column (model table, Delta column), how many distinct members a
    /// GeoNames city placed when the data path staged them (`None`: not counted), as its derive
    /// step reported (`rfm_pipeline::run::GeocodedColumn`).
    pub fn set_geonames(
        &mut self,
        counts: impl IntoIterator<Item = ((String, String), Option<u64>)>,
    ) {
        self.geonames = Some(counts.into_iter().collect());
    }

    /// How many distinct members of the staged data that a worksheet's query reads a GeoNames
    /// city places (CC BY 4.0: its map shows the credit). Every member the app can show, under
    /// any filter, is among them. `Some(0)` for a planned query that reads no geocoded city;
    /// `None` when not known: the worksheet is not planned, or the data path has not counted a
    /// column it reads.
    #[must_use]
    pub fn placed_by_geonames(&self, worksheet: &NodeId) -> Option<u64> {
        let cities = self.cities.get(worksheet)?;
        if cities.is_empty() {
            return Some(0);
        }
        let counts = self.geonames.as_ref()?;
        cities
            .iter()
            .map(|c| counts.get(c).copied().flatten())
            .sum()
    }

    /// The query that lists the members of a worksheet's filter control, or why the data plan
    /// has none; `None` when the plan has no member control of that filter on that worksheet.
    #[must_use]
    pub fn domain(
        &self,
        worksheet: &NodeId,
        filter: &NodeId,
    ) -> Option<&Result<PlannedDomain, Vec<String>>> {
        self.domains.get(&(worksheet.clone(), filter.clone()))
    }

    /// Records the query that lists the members of a worksheet's filter control, or why there is
    /// none.
    pub fn insert_domain(
        &mut self,
        worksheet: NodeId,
        filter: NodeId,
        domain: Result<PlannedDomain, Vec<String>>,
    ) {
        self.domains.insert((worksheet, filter), domain);
    }

    /// The static list or refusal of this worksheet's Measure Names control.
    #[must_use]
    pub fn measure_control(
        &self,
        worksheet: &NodeId,
        filter: &NodeId,
    ) -> Option<&PlannedMeasureControl> {
        self.measure_controls
            .get(&(worksheet.clone(), filter.clone()))
    }

    /// The on-select filter actions that set a query input ([`DataPlan::actions`]).
    #[must_use]
    pub fn actions(&self) -> &[ActionPlan] {
        &self.actions
    }

    /// The highlight actions and their refusals ([`DataPlan::highlights`]).
    #[must_use]
    pub fn highlights(&self) -> &[HighlightPlan] {
        &self.highlights
    }

    /// Sets the on-select filter actions that set a query input.
    pub fn set_actions(&mut self, actions: Vec<ActionPlan>) {
        self.actions = actions;
    }

    /// The queries of a data plan, as `migrate data` writes it (`plan.json`): the DAX text is
    /// emitted exactly as the data path emits it for gate G1, and each result column is named
    /// as the service names it. A worksheet whose module reads inputs keeps it.
    #[must_use]
    pub fn from_plan(plan: &DataPlan) -> Self {
        let mut out = Self::new();
        out.inputs.clone_from(&plan.inputs);
        out.requests = rfm_plan::requests::sendable_requests(&plan.requests);
        out.unserved_actions.clone_from(&plan.unserved_actions);
        let cities = geocoded_cities(plan);
        out.actions.clone_from(&plan.actions);
        out.highlights.clone_from(&plan.highlights);
        for worksheet in &plan.worksheets {
            for control in &worksheet.controls {
                let measures = control
                    .measures
                    .as_ref()
                    .map(|members| PlannedMeasureControl::Members(members.clone()))
                    .or_else(|| {
                        let blocker = control
                            .blockers
                            .iter()
                            .find(|b| b.construct.starts_with("domainMember:"))?;
                        Some(PlannedMeasureControl::Refused {
                            construct: blocker.construct.clone(),
                            message: blocker.message.clone(),
                        })
                    });
                if let Some(measures) = measures {
                    out.measure_controls.insert(
                        (worksheet.worksheet.clone(), control.filter.clone()),
                        measures,
                    );
                    continue;
                }
                if control.listing != ControlListing::Members {
                    continue;
                }
                out.domains.insert(
                    (worksheet.worksheet.clone(), control.filter.clone()),
                    planned_domain(control),
                );
            }
            let Some(query) = &worksheet.query else {
                let mut reasons: Vec<String> = worksheet
                    .blockers
                    .iter()
                    .map(|b| format!("{} {}: {}", b.code, b.construct, b.message))
                    .collect();
                if let Some(nothing) = &worksheet.nothing {
                    reasons.push(format!(
                        "shows nothing in this state ({}): no request is sent",
                        nothing.reason.as_str()
                    ));
                }
                if reasons.is_empty() {
                    reasons.push("the data path planned no query".to_owned());
                }
                out.sheets.insert(
                    worksheet.worksheet.clone(),
                    SheetData::Unplanned {
                        reasons,
                        remainder: rfm_plan::remainder::render(worksheet),
                    },
                );
                continue;
            };
            let dax = match rfm_plan::dax::query(query) {
                Ok(text) => text,
                Err(error) => {
                    out.insert_unplanned(
                        worksheet.worksheet.clone(),
                        vec![format!("cannot emit the query: {error}")],
                    );
                    continue;
                }
            };
            let mut columns = BTreeMap::new();
            let mut ambiguous = Vec::new();
            for column in &query.result {
                let entry = ResultColumn {
                    name: rfm_plan::dax::result_name(column),
                    value_type: field_type(column.value_type),
                };
                if let Some(previous) = columns.insert(column.instance.clone(), entry) {
                    ambiguous.push(format!(
                        "column instance `{}` is carried by two result columns, {} and [{}]",
                        column.instance, previous.name, column.name
                    ));
                }
            }
            if ambiguous.is_empty() {
                out.cities
                    .insert(worksheet.worksheet.clone(), reads(query, &cities));
                let reads_inputs = worksheet
                    .module
                    .as_ref()
                    .is_some_and(|m| !m.inputs.is_empty());
                out.insert_planned(
                    worksheet.worksheet.clone(),
                    PlannedQuery {
                        dax,
                        columns,
                        module: worksheet
                            .module
                            .as_ref()
                            .filter(|m| !m.inputs.is_empty())
                            .map(PlannedModule::from_plan),
                        grains: grains(query),
                        order_values: query.order_values.clone(),
                        totals: worksheet
                            .totals
                            .iter()
                            .filter_map(|t| planned_total(t, reads_inputs))
                            .collect(),
                        measure_members: query
                            .measure_names
                            .as_ref()
                            .and_then(|names| names.wiring.input())
                            .map(|_| {
                                query
                                    .result
                                    .iter()
                                    .find_map(|column| {
                                        if let ResultSource::MeasureValues { members, .. } =
                                            &column.source
                                        {
                                            Some(members.clone())
                                        } else {
                                            None
                                        }
                                    })
                                    .unwrap_or_default()
                            }),
                    },
                );
            } else {
                out.insert_unplanned(worksheet.worksheet.clone(), ambiguous);
            }
        }
        for fused in &plan.fused {
            let (inputs, variants) = match &fused.module {
                Some(module) if !module.inputs.is_empty() => {
                    (module.inputs.clone(), module.variants.clone())
                }
                // As each member without inputs: the saved state's text in every state.
                _ => match rfm_plan::dax::query(&fused.query) {
                    Ok(text) => (
                        Vec::new(),
                        vec![FusedVariant::Fused {
                            when: Vec::new(),
                            template: QueryTemplate {
                                segments: vec![TemplateSegment::Text { text }],
                            },
                            result: fused.query.result.clone(),
                            members: fused.members.clone(),
                        }],
                    ),
                    // Its members send their own queries: the builder reports the group as
                    // not fused.
                    Err(_) => (Vec::new(), Vec::new()),
                },
            };
            out.fused.push(PlannedFused {
                name: fused.name.clone(),
                dashboard: fused.dashboard.clone(),
                members: fused.members.iter().map(|m| m.worksheet.clone()).collect(),
                inputs,
                variants,
            });
        }
        out
    }
}

/// A query's grains, their grouping columns and measures named as the result names them.
fn grains(query: &QueryPlan) -> Vec<Grain> {
    let name_of = |wanted: &dyn Fn(&ResultSource) -> bool| {
        query
            .result
            .iter()
            .find(|c| wanted(&c.source))
            .map(rfm_plan::dax::result_name)
    };
    query
        .grains
        .iter()
        .map(|grain| Grain {
            panes: grain.panes.clone(),
            group_by: grain
                .group_by
                .iter()
                .filter_map(|column| {
                    name_of(&|s| matches!(s, ResultSource::GroupBy { column: c } if c == column))
                })
                .collect(),
            measures: grain
                .measures
                .iter()
                .filter_map(|name| {
                    name_of(&|s| matches!(s, ResultSource::Measure { name: n } if n == name))
                })
                .collect(),
            named: grain.measure_names.as_ref().and_then(|value| {
                Some((
                    name_of(&|s| matches!(s, ResultSource::MeasureNames))?,
                    value.clone(),
                ))
            }),
        })
        .collect()
}

/// A grand total's query as the app sends it: one the data plan issues (it has a query, and a
/// served state when it reads inputs) whose text can be emitted, the subtotals never. Its module
/// is kept when the worksheet's reads inputs.
fn planned_total(total: &TotalPlan, reads_inputs: bool) -> Option<PlannedTotal> {
    if total.kind == TotalKind::Subtotals || !total.blockers.is_empty() {
        return None;
    }
    let query = total.query.as_ref()?;
    let served = |m: &rfm_ir::plan::QueryModule| {
        m.variants
            .iter()
            .any(|v| matches!(v, QueryVariant::Served { .. }))
    };
    if total.module.as_ref().is_some_and(|m| !served(m)) {
        return None;
    }
    let dax = rfm_plan::dax::query(query).ok()?;
    let mut columns = BTreeMap::new();
    for column in &query.result {
        let entry = ResultColumn {
            name: rfm_plan::dax::result_name(column),
            value_type: field_type(column.value_type),
        };
        if columns.insert(column.instance.clone(), entry).is_some() {
            return None;
        }
    }
    Some(PlannedTotal {
        kind: total.kind,
        across: total.across.clone(),
        dax,
        columns,
        module: total
            .module
            .as_ref()
            .filter(|_| reads_inputs)
            .map(PlannedModule::from_plan),
    })
}

/// A member control's domain query as the app sends it, or why it has none: the plan's
/// blockers, a text that cannot be emitted, or a result without the listed column.
fn planned_domain(control: &ControlPlan) -> Result<PlannedDomain, Vec<String>> {
    let Some(query) = &control.query else {
        let mut reasons: Vec<String> = control
            .blockers
            .iter()
            .map(|b| format!("{} {}: {}", b.code, b.construct, b.message))
            .collect();
        if reasons.is_empty() {
            reasons.push("the data path planned no domain query".to_owned());
        }
        return Err(reasons);
    };
    let dax = rfm_plan::dax::query(&query.plan)
        .map_err(|error| vec![format!("cannot emit the domain query: {error}")])?;
    let column = query
        .plan
        .result
        .iter()
        .find(|c| c.name == query.column)
        .ok_or_else(|| {
            vec![format!(
                "the domain query has no result column `{}`",
                query.column
            )]
        })?;
    Ok(PlannedDomain {
        domain: control.domain,
        defaulted: control.defaulted,
        form: query.form,
        oracle_field: control.oracle_field.clone(),
        instance: column.instance.clone(),
        column: ResultColumn {
            name: rfm_plan::dax::result_name(column),
            value_type: field_type(column.value_type),
        },
        dax,
        module: control
            .module
            .as_ref()
            .filter(|m| !m.inputs.is_empty())
            .map(PlannedModule::from_plan),
    })
}

/// The app's type of a planned type.
pub(crate) const fn field_type(value_type: ScalarType) -> QueryFieldType {
    match value_type {
        ScalarType::Integer | ScalarType::Real => QueryFieldType::Number,
        ScalarType::Date | ScalarType::DateTime => QueryFieldType::Date,
        ScalarType::String | ScalarType::Boolean => QueryFieldType::String,
    }
}

/// The model's geocoded city columns, by the reference a query makes to one (model table, model
/// column), each as the derive step names it (model table, Delta column).
fn geocoded_cities(plan: &DataPlan) -> BTreeMap<(String, String), (String, String)> {
    plan.designs
        .iter()
        .flat_map(|d| &d.tables)
        .flat_map(|t| {
            t.columns.iter().filter_map(|c| match &c.definition {
                ColumnDefinition::Geocode { level, .. } if level == "city" => Some((
                    (t.name.clone(), c.name.clone()),
                    (t.name.clone(), c.delta_name.clone()),
                )),
                _ => None,
            })
        })
        .collect()
}

/// The geocoded city columns (`cities`) a query reads, as the derive step names them.
fn reads(
    query: &QueryPlan,
    cities: &BTreeMap<(String, String), (String, String)>,
) -> BTreeSet<(String, String)> {
    fn walk(
        value: &serde_json::Value,
        cities: &BTreeMap<(String, String), (String, String)>,
        out: &mut BTreeSet<(String, String)>,
    ) {
        match value {
            serde_json::Value::Object(map) => {
                // A column reference ([`rfm_ir::plan::ColumnRef`]), wherever the query makes one.
                if let (Some(serde_json::Value::String(t)), Some(serde_json::Value::String(c))) =
                    (map.get("table"), map.get("column"))
                    && let Some(city) = cities.get(&(t.clone(), c.clone()))
                {
                    out.insert(city.clone());
                }
                for v in map.values() {
                    walk(v, cities, out);
                }
            }
            serde_json::Value::Array(items) => {
                for v in items {
                    walk(v, cities, out);
                }
            }
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    if !cities.is_empty()
        && let Ok(value) = serde_json::to_value(query)
    {
        walk(&value, cities, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test helpers may panic")]

    use super::*;
    use rfm_ir::plan::RequestIssuer;

    /// A request keeps the statements of totals beside its other issuers (an app leaves out
    /// those it does not draw), and a request with no issuer is dropped with its dashboard.
    #[test]
    fn an_app_may_send_the_statements_of_totals() {
        let plan: DataPlan = serde_json::from_value(serde_json::json!({
            "workbook": "workbook:wb",
            "requests": [
                {
                    "dashboard": "dashboard:d1",
                    "requests": [{
                        "name": "request-1",
                        "issuers": [
                            {"kind": "worksheet", "worksheet": "worksheet:w1"},
                            {"kind": "total", "worksheet": "worksheet:w1", "total": "rows"},
                            {"kind": "fused", "fused": "fused-1"},
                            {"kind": "total", "worksheet": "worksheet:w2", "total": "both"}
                        ]
                    }]
                },
                {
                    "dashboard": "dashboard:d2",
                    "requests": [{
                        "name": "request-2",
                        "issuers": [{"kind": "total", "worksheet": "worksheet:w3", "total": "columns"}]
                    }]
                },
                {
                    "dashboard": "dashboard:d3",
                    "requests": [{"name": "request-3", "issuers": []}]
                }
            ]
        }))
        .unwrap();
        let data = DataQueries::from_plan(&plan);
        let sent: Vec<(&str, &str, &RequestIssuer)> = data
            .requests()
            .iter()
            .flat_map(|d| {
                d.requests.iter().flat_map(move |r| {
                    r.issuers
                        .iter()
                        .map(move |i| (d.dashboard.as_str(), r.name.as_str(), i))
                })
            })
            .collect();
        assert_eq!(sent.len(), 5, "{sent:?}");
        let totals = sent
            .iter()
            .filter(|(_, _, i)| matches!(i, RequestIssuer::Total { .. }))
            .count();
        assert_eq!(totals, 3, "{sent:?}");
        assert!(
            sent.iter().all(|(d, _, _)| *d != "dashboard:d3"),
            "{sent:?}"
        );
    }
}
