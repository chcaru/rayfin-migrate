//! A worksheet's query module (`docs/interaction.md`, decision 1): its query over every state
//! of its inputs, as one template per distinct query text, and the states it cannot serve.
//!
//! A module never changes the worksheet's plan: the plan is that of the saved state, planned
//! as if no other state existed, and the module is built after it. Its first variant serves
//! the saved state, by construction.
//!
//! A worksheet whose parameters only appear as literals (effect `literal`, no folded
//! condition) has one variant: the template of its plan, which serves every state. Otherwise
//! the parameters that select among texts are those with effect `shape` or `column`, or with a
//! condition the lowering recorded ([`Fold`]); the worksheet is planned under every
//! combination of their candidate values:
//!
//! - a finite domain (a list, a boolean, a stepped numeric range of at most 256 values): each
//!   value;
//! - an open domain: a value on each side of each comparison of the parameter with a constant
//!   the plan depends on ([`template::witnesses`]), so every truth assignment of those
//!   comparisons that some value produces is planned, and none that no value produces;
//!   dependent comparisons (`p > 10`, `p > 20`) need no special case.
//!
//! The planning repeats until the selecting parameters and their candidates settle (a value
//! can reach a branch that reads another parameter). States whose template and result columns
//! are equal share a served variant; states the planner blocks share an unserved variant per
//! set of constructs. A variant's cases are the states it serves, as tests of each selecting
//! input (a set of values for a finite domain, the outcome of each comparison for an open
//! one), merged where they differ in one input's values.
//!
//! When the states cannot be enumerated (a condition other than a comparison with a constant
//! over an open domain, a shape that changes over an open domain without a recorded
//! condition, more than 256 states, selecting parameters that do not settle, two states the
//! recorded conditions do not separate), the module serves the saved state's values alone and
//! leaves every other state unserved (`parameter:variants`). Above 16 served variants, the
//! saved state's variant stays served and the others are unserved (`parameter:variants`).
//! `--experimental-partial-bound` (off by default) instead keeps the first 16 texts: the
//! saved one, then those with fewer changed selecting inputs in their nearest state, with
//! ties in selecting input and value order.
//! The model keeps the union of the designs of the served states.
//!
//! A filter input (a filter control, `PlanInput::Filter`) never selects a variant by its
//! shape or its values: its slot writes every state that keeps fewer rows, in the form of its
//! shape, inside optional groups tested by `keepsAll`. It selects only where the planner's
//! decision depends on whether the filter keeps every row (a context filter under a FIXED
//! value: the staged column, or the value computed in the query with the context filters
//! reapplied). Such inputs are found by flipping each input's `keepsAll` from three states
//! (`States::selecting_filters`), and each selecting input is tested by
//! [`InputTest::KeepsAll`]; the states combine with the parameters' as one more selecting
//! input each.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ClockExpiry, CompareOutcome, DataPlan, FilterInputUse, FilterPredicate, FilterShape,
    FilterSource, InputTest, InputValue, Literal, MeasureNamesFilter, ModuleInput, ModuleStatus,
    NothingReason, OpeningQuery, ParameterDomain, ParameterEffectKind, PlanInput, QueryModule,
    QueryPlan, QueryTemplate, QueryVariant, ResultColumn, ScalarType, Unread, VariantCase,
    WorksheetPlan,
};
use rfm_ir::semantic::{FilterScope, ParameterInfo, SemanticModel, WorksheetSemantics};

use super::design::Design;
use super::options::{Clock, Deviation, Experiments, PlanOptions, Zone};
use super::worksheet::{Designs, deferred_inputs, plan_worksheet};
use crate::blockers as b;
use crate::dax;
use crate::expr::{
    Fold, clock_id, compare, field_label, is_clock, parameter_domain, parse_value, refused_default,
    scalar_type, unread,
};
use crate::names::NameMap;
use crate::template::{self, Entered, State, finite_values, keeps_fewer, product, witnesses};

/// The most query texts one worksheet's module serves.
pub(super) const MAX_VARIANTS: usize = 16;
/// The most states a worksheet is planned under to build its module.
const MAX_STATES: usize = 256;
/// The most rounds of finding the selecting parameters.
const MAX_ROUNDS: usize = 4;

/// A worksheet's module, and the designs its states keep.
pub(super) struct Built {
    pub(super) module: QueryModule,
    /// The designs of every state, to replace those of the plan so far.
    pub(super) designs: Vec<Design>,
    /// For each served variant but the first, by index, one query plan it serves.
    pub(super) queries: Vec<(usize, QueryPlan)>,
}

/// A worksheet planned in one state of its selecting inputs (the others at their saved
/// values).
struct StatePlan {
    state: State,
    plan: WorksheetPlan,
    folds: Vec<Fold>,
}

/// A selecting input: its id and the values it is planned under.
pub(super) type Selecting = Vec<(String, Vec<InputValue>)>;

/// Why a module's states cannot be enumerated: the inputs it names.
struct Unenumerable {
    inputs: BTreeSet<String>,
}

impl Unenumerable {
    fn of<'a>(inputs: impl IntoIterator<Item = &'a String>) -> Self {
        Self {
            inputs: inputs.into_iter().cloned().collect(),
        }
    }
}

/// What a variant does in its states.
#[derive(Clone, PartialEq, Eq)]
enum Outcome {
    Served {
        template: QueryTemplate,
        result: Vec<ResultColumn>,
    },
    Empty,
    Unserved {
        constructs: Vec<String>,
    },
}

/// The construct of the states a module leaves unserved because it cannot serve them all.
fn variants_construct() -> String {
    b::PARAMETER.member("variants").name().to_owned()
}

/// The module of `ws`, planned in the saved state as `saved` (with `folds` and its designs
/// `own`), over `designs` (the plan's designs so far), under `rules` (the options and the
/// experiments). `None` when the saved state has no query, or
/// its query has no text.
#[expect(
    clippy::too_many_arguments,
    reason = "one worksheet's planning inputs and its saved outcome"
)]
pub(super) fn build(
    entered: &Entered<'_>,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    ws: &WorksheetSemantics,
    saved: &WorksheetPlan,
    folds: Vec<Fold>,
    own: Vec<Design>,
    designs: &Designs,
) -> Option<Built> {
    let mut built = build_states(entered, names, rules, ws, saved, folds, own, designs)?;
    unserve_null_selections(&mut built.module);
    if let Some((names, input)) = measure_names_use(saved) {
        let members = names.member_ids();
        let when = vec![VariantCase {
            tests: vec![InputTest::IsEmpty {
                input: input.id.clone(),
                members,
                outcome: true,
            }],
        }];
        let head = if rules.0.deviation == Some(Deviation::NothingTickedKeepsLast) {
            let query = saved.query.as_ref()?;
            let (template, _) = dax::query_template_with(query, rules.0.deviation).ok()?;
            let default = saved_measure_names(entered.model(), names)?;
            let state = [(input.id.clone(), default.into())].into_iter().collect();
            QueryVariant::Served {
                when,
                template: template::specialise_template(&template, &state).ok()?,
                result: query.result.clone(),
            }
        } else {
            QueryVariant::Empty { when }
        };
        built.module.variants.insert(0, head);
        for (index, _) in &mut built.queries {
            *index += 1;
        }
    }
    Some(built)
}

/// `module` with every state of an action input that holds a null unserved (`actionFilter`):
/// each served variant's cases gain the test that no action input holds one, and an unserved
/// variant before every other unserved one takes the states that do. A selected mark with a
/// null is not served (`docs/spikes/filters.md`, sixth pass, "A null in a selected mark").
fn unserve_null_selections(module: &mut QueryModule) {
    let actions: Vec<String> = module
        .inputs
        .iter()
        .map(|i| &i.input)
        .filter(|id| id.starts_with("action:"))
        .cloned()
        .collect();
    if actions.is_empty() {
        return;
    }
    let no_null: Vec<InputTest> = actions
        .iter()
        .map(|input| InputTest::HasNull {
            input: input.clone(),
            outcome: false,
        })
        .collect();
    let mut served = Vec::new();
    let mut unserved = vec![QueryVariant::Unserved {
        when: actions
            .iter()
            .map(|input| VariantCase {
                tests: vec![InputTest::HasNull {
                    input: input.clone(),
                    outcome: true,
                }],
            })
            .collect(),
        constructs: vec![b::ACTION_FILTER.raise().name().to_owned()],
    }];
    for variant in std::mem::take(&mut module.variants) {
        match variant {
            v @ QueryVariant::Empty { .. } => served.push(v),
            QueryVariant::Served {
                mut when,
                template,
                result,
            } => {
                if when.is_empty() {
                    when.push(VariantCase { tests: Vec::new() });
                }
                for case in &mut when {
                    case.tests.extend(no_null.iter().cloned());
                }
                served.push(QueryVariant::Served {
                    when,
                    template,
                    result,
                });
            }
            v @ QueryVariant::Unserved { .. } => unserved.push(v),
        }
    }
    served.extend(unserved);
    module.variants = served;
    module.status = status(&module.variants);
}

/// [`build`] before a null in a selected mark is unserved.
#[expect(
    clippy::too_many_arguments,
    reason = "one worksheet's planning inputs and its saved outcome"
)]
fn build_states(
    entered: &Entered<'_>,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    ws: &WorksheetSemantics,
    saved: &WorksheetPlan,
    folds: Vec<Fold>,
    own: Vec<Design>,
    designs: &Designs,
) -> Option<Built> {
    let (options, experiments) = rules;
    let model = entered.model();
    let query = saved.query.as_ref()?;
    let (template, _) = dax::query_template_with(query, options.deviation).ok()?;
    let mut filters = filter_defaults(model, saved);
    let mut deferred = BTreeSet::new();
    // An action input the saved plan leaves out keeps every row there.
    for input in deferred_inputs(model, saved, options.deviation) {
        filters
            .entry(input.id.clone())
            .or_insert((input.shape, FilterPredicate::All));
        deferred.insert(input.id);
    }
    let defaults = Defaults {
        parameters: parameter_defaults(model, options),
        filters,
        deferred,
        measure_names: measure_names_use(saved).map(|(f, i)| (f.filter.clone(), i.id.clone())),
    };
    let parameter_deviation = matches!(
        options.deviation,
        Some(Deviation::ParameterOtherValue | Deviation::ParameterOtherBranch)
    );
    let parameters_select = saved
        .parameters
        .iter()
        .any(|p| p.effect != ParameterEffectKind::Literal)
        || !folds.is_empty();
    // The module of the saved plan alone, which serves every state: no input selects.
    let single = || Built {
        module: QueryModule {
            status: ModuleStatus::Complete,
            inputs: inputs(std::slice::from_ref(saved), &[], &defaults),
            variants: vec![QueryVariant::Served {
                when: Vec::new(),
                template: template.clone(),
                result: query.result.clone(),
            }],
        },
        designs: own.clone(),
        queries: Vec::new(),
    };
    // Under a deliberate violation of a parameter rule every state reads the violated value,
    // so the module is the saved plan's alone.
    if parameter_deviation || (!parameters_select && defaults.filters.is_empty()) {
        return Some(single());
    }
    let only_saved = |why: &Unenumerable| Built {
        module: saved_only(saved, &folds, &template, why, &defaults),
        designs: own.clone(),
        queries: Vec::new(),
    };
    let mut states = States {
        entered,
        names,
        options,
        experiments,
        ws,
        defaults: &defaults,
        local: designs.clone(),
        touched: BTreeSet::new(),
        plans: vec![StatePlan {
            state: State::new(),
            plan: saved.clone(),
            folds: folds.clone(),
        }],
    };
    for design in &own {
        states.touched.insert(design.key());
        states.local.insert(design.key(), design.clone());
    }
    let filters = match states.selecting_filters() {
        Ok(filters) => filters,
        Err(why) => return Some(only_saved(&why)),
    };
    if !parameters_select && filters.is_empty() {
        return Some(single());
    }
    let mut selecting: Selecting = Vec::new();
    let mut settled = false;
    for _ in 0..MAX_ROUNDS {
        let mut next = match selecting_inputs(&states.plans, &defaults) {
            Ok(next) => next,
            Err(why) => return Some(only_saved(&why)),
        };
        next.extend(filters.iter().cloned());
        next.sort_by(|a, b| a.0.cmp(&b.0));
        if next == selecting && !next.is_empty() {
            settled = true;
            break;
        }
        selecting = next;
        let count = selecting
            .iter()
            .try_fold(1usize, |n, (_, v)| n.checked_mul(v.len().max(1)));
        if count.is_none_or(|n| n > MAX_STATES) {
            return Some(only_saved(&Unenumerable::of(
                selecting.iter().map(|(id, _)| id),
            )));
        }
        for state in product(&State::new(), &selecting) {
            if states.plan(&state).is_err() {
                return Some(only_saved(&Unenumerable::of(state.keys())));
            }
        }
    }
    if !settled {
        return Some(only_saved(&Unenumerable::of(
            selecting.iter().map(|(id, _)| id),
        )));
    }
    let (module, queries) = match module(
        &states.plans,
        &defaults,
        &selecting,
        options.deviation,
        &State::new(),
        experiments.partial_bound,
    ) {
        Ok(built) => built,
        Err(why) => return Some(only_saved(&why)),
    };
    let (module, queries) = at_saved_selections(
        &states.plans,
        &defaults,
        &selecting,
        options.deviation,
        (module, queries),
        (&template, &query.result),
    );
    let designs = states
        .touched
        .iter()
        .filter_map(|key| states.local.get(key).cloned())
        .collect();
    Some(Built {
        module,
        designs,
        queries,
    })
}

/// The worksheet planned in states of its inputs, against designs that gain each state's.
struct States<'a> {
    /// The model, entered in each state planned.
    entered: &'a Entered<'a>,
    names: &'a NameMap,
    options: &'a PlanOptions,
    experiments: &'a Experiments,
    ws: &'a WorksheetSemantics,
    defaults: &'a Defaults,
    /// The designs so far, with those of every state planned.
    local: Designs,
    /// The keys of the designs a state planned reads.
    touched: BTreeSet<(String, String)>,
    /// The states planned, the saved state first.
    plans: Vec<StatePlan>,
}

impl States<'_> {
    /// The index of the plan of `state` in [`Self::plans`], planned unless a state with the
    /// same values is. An error when the state cannot be written on the model.
    fn plan(&mut self, state: &State) -> Result<usize, ()> {
        if let Some(i) = self
            .plans
            .iter()
            .position(|p| same_state(&p.state, state, self.defaults))
        {
            return Ok(i);
        }
        let entered = self.entered.get(state);
        let Ok((in_state, in_options)) = entered.as_ref() else {
            return Err(());
        };
        let outcome = plan_worksheet(
            in_state,
            self.names,
            in_options,
            self.experiments,
            self.ws,
            &self.local,
        );
        for design in outcome.designs {
            self.touched.insert(design.key());
            self.local.insert(design.key(), design);
        }
        self.plans.push(StatePlan {
            state: state.clone(),
            plan: outcome.plan,
            folds: outcome.folds,
        });
        Ok(self.plans.len() - 1)
    }

    /// The filter inputs that select among the worksheet's texts, each with the two states it
    /// is planned under (its saved state first, then one that keeps every row or one that
    /// keeps fewer, whichever the saved state is not).
    ///
    /// A filter's slot writes any state of its input, so a filter input selects only through
    /// what the planner decides from whether the filter keeps every row (a context filter
    /// under a FIXED value). The worksheet is planned with each input's keeping every row and
    /// keeping fewer flipped, one at a time, from three states: the saved one, every input
    /// keeping every row, and none; an input selects when a flip changes the text. When those
    /// three states differ but no flip does, the inputs select only together and the states
    /// are not enumerated. The module then tests each selecting input by
    /// [`InputTest::KeepsAll`], and two states with the same outcomes and another text leave
    /// the module serving the saved state alone.
    fn selecting_filters(&mut self) -> Result<Selecting, Unenumerable> {
        let defaults = self.defaults;
        let filters: Vec<_> = defaults
            .filters
            .iter()
            .filter(|(id, _)| {
                defaults
                    .measure_names
                    .as_ref()
                    .is_none_or(|(_, names)| *id != names)
            })
            .collect();
        let all_ids = || Unenumerable::of(filters.iter().map(|(id, _)| *id));
        let deviation = self.options.deviation;
        let other = |shape: FilterShape, default: &FilterPredicate, now: &FilterPredicate| {
            if dax::keeps_all(now) {
                keeps_fewer(shape, default)
            } else {
                FilterPredicate::All
            }
        };
        let base_states: [State; 3] = [
            State::new(),
            filters
                .iter()
                .map(|(id, _)| *id)
                .map(|id| (id.clone(), FilterPredicate::All.into()))
                .collect(),
            filters
                .iter()
                .map(|&(id, (shape, default))| (id.clone(), keeps_fewer(*shape, default).into()))
                .collect(),
        ];
        let saved = outcome(&self.plans[0].plan, deviation, defaults);
        let mut selects: BTreeSet<&String> = BTreeSet::new();
        let mut differs = false;
        for base in &base_states {
            let at = self.plan(base).map_err(|()| all_ids())?;
            let here = outcome(&self.plans[at].plan, deviation, defaults);
            differs |= here != saved;
            for &(id, (shape, default)) in &filters {
                let now = base
                    .get(id)
                    .and_then(InputValue::predicate)
                    .unwrap_or(default);
                let mut state = base.clone();
                state.insert(id.clone(), other(*shape, default, now).into());
                let at = self.plan(&state).map_err(|()| all_ids())?;
                if outcome(&self.plans[at].plan, deviation, defaults) != here {
                    selects.insert(id);
                }
            }
        }
        if differs && selects.is_empty() {
            return Err(all_ids());
        }
        Ok(selects
            .into_iter()
            .filter_map(|id| {
                let (shape, default) = defaults.filters.get(id)?;
                Some((
                    id.clone(),
                    vec![
                        default.clone().into(),
                        other(*shape, default, default).into(),
                    ],
                ))
            })
            .collect())
    }
}

/// What the planner does in a state: the template and result columns of its query, or the
/// constructs that block it.
fn outcome(plan: &WorksheetPlan, deviation: Option<Deviation>, defaults: &Defaults) -> Outcome {
    match &plan.query {
        Some(query) => match dax::query_template_with(query, deviation) {
            Ok((template, _)) => Outcome::Served {
                template,
                result: query.result.clone(),
            },
            Err(_) => Outcome::Unserved {
                constructs: vec![b::DAX.member("emit").name().to_owned()],
            },
        },
        None if plan.nothing.as_ref().is_some_and(|nothing| {
            defaults
                .measure_names
                .as_ref()
                .is_some_and(|(filter, _)| *filter == nothing.filter)
        }) =>
        {
            Outcome::Empty
        }
        None => Outcome::Unserved {
            constructs: unserved_constructs(plan),
        },
    }
}

/// The constructs a state planned without a query is unserved by, sorted: the plan's
/// blockers, and for a state in which the worksheet shows nothing ([`WorksheetPlan::nothing`])
/// the construct that names it when no wired Measure Names variant serves it
/// (`filterControl:nothingTicked`).
/// Never empty: an unserved state names what leaves it unserved.
pub(crate) fn unserved_constructs(plan: &WorksheetPlan) -> Vec<String> {
    let mut constructs: BTreeSet<String> =
        plan.blockers.iter().map(|b| b.construct.clone()).collect();
    if let Some(nothing) = &plan.nothing {
        let member = match nothing.reason {
            NothingReason::NoMeasureTicked => "nothingTicked",
        };
        constructs.insert(b::FILTER_CONTROL.member(member).name().to_owned());
    }
    debug_assert!(
        !constructs.is_empty(),
        "{}: a state without a query names no construct",
        plan.name
    );
    constructs.into_iter().collect()
}

/// The module that serves the saved state alone: its template, for the saved value of each
/// input `why` names and each input that selects in the saved plan; every other state is
/// unserved (`parameter:variants`).
fn saved_only(
    saved: &WorksheetPlan,
    folds: &[Fold],
    template: &QueryTemplate,
    why: &Unenumerable,
    defaults: &Defaults,
) -> QueryModule {
    let mut ids: BTreeSet<String> = why.inputs.clone();
    for p in &saved.parameters {
        if p.effect != ParameterEffectKind::Literal || folds.iter().any(|f| reads(f, &p.parameter))
        {
            ids.insert(p.parameter.as_str().to_owned());
        }
    }
    let tests: Vec<InputTest> = ids
        .iter()
        .filter_map(|id| {
            if let Some((_, default)) = defaults.filters.get(id) {
                return Some(InputTest::KeepsAll {
                    input: id.clone(),
                    outcome: dax::keeps_all(default),
                });
            }
            defaults
                .parameters
                .get(id)
                .map(|(_, _, value)| InputTest::OneOf {
                    input: id.clone(),
                    values: vec![value.clone()],
                })
        })
        .collect();
    let selecting: Vec<String> = tests
        .iter()
        .filter_map(|t| match t {
            InputTest::OneOf { input, .. } | InputTest::KeepsAll { input, .. } => {
                Some(input.clone())
            }
            InputTest::Compare { .. } | InputTest::HasNull { .. } | InputTest::IsEmpty { .. } => {
                None
            }
        })
        .collect();
    let query_result = saved
        .query
        .as_ref()
        .map(|q| q.result.clone())
        .unwrap_or_default();
    QueryModule {
        status: ModuleStatus::Partial,
        inputs: inputs(std::slice::from_ref(saved), &selecting, defaults),
        variants: vec![
            QueryVariant::Served {
                when: if tests.is_empty() {
                    Vec::new()
                } else {
                    vec![VariantCase { tests }]
                },
                template: template.clone(),
                result: query_result,
            },
            QueryVariant::Unserved {
                when: Vec::new(),
                constructs: vec![variants_construct()],
            },
        ],
    }
}

/// `module` with the served variants at `indexes` unserved with `construct`.
pub(super) fn unserve(module: &mut QueryModule, indexes: &[usize], construct: &str) {
    let variants = std::mem::take(&mut module.variants);
    let entries = variants
        .into_iter()
        .enumerate()
        .map(|(i, v)| match v {
            QueryVariant::Served { when, .. } if indexes.contains(&i) => (
                Outcome::Unserved {
                    constructs: vec![construct.to_owned()],
                },
                when,
            ),
            QueryVariant::Served {
                when,
                template,
                result,
            } => (Outcome::Served { template, result }, when),
            QueryVariant::Empty { when } => (Outcome::Empty, when),
            QueryVariant::Unserved { when, constructs } => (Outcome::Unserved { constructs }, when),
        })
        .collect();
    module.variants = finish(entries);
    module.status = status(&module.variants);
}

/// The variants of `entries`, the served ones first and in order, then the unserved ones,
/// those with the same constructs together.
fn finish(entries: Vec<(Outcome, Vec<VariantCase>)>) -> Vec<QueryVariant> {
    let mut served = Vec::new();
    let mut unserved: Vec<(Vec<String>, Vec<VariantCase>)> = Vec::new();
    for (outcome, when) in entries {
        match outcome {
            Outcome::Served { template, result } => served.push(QueryVariant::Served {
                when,
                template,
                result,
            }),
            Outcome::Empty => served.push(QueryVariant::Empty { when }),
            Outcome::Unserved { constructs } => {
                debug_assert!(!constructs.is_empty(), "an unserved variant names nothing");
                match unserved.iter_mut().find(|(c, _)| *c == constructs) {
                    Some((_, cases)) => cases.extend(when),
                    None => unserved.push((constructs, when)),
                }
            }
        }
    }
    served.extend(
        unserved
            .into_iter()
            .map(|(constructs, when)| QueryVariant::Unserved { when, constructs }),
    );
    served
}

fn status(variants: &[QueryVariant]) -> ModuleStatus {
    if variants
        .iter()
        .any(|v| matches!(v, QueryVariant::Unserved { .. }))
    {
        ModuleStatus::Partial
    } else {
        ModuleStatus::Complete
    }
}

/// The worksheet `worksheet` planned in `model`'s state against the designs of `plan`, the
/// plan of the same workbook: the planner's own query for a state, which the worksheet's
/// module must render, with its controls. `None` when the worksheet is not one of `model`'s.
#[must_use]
pub fn plan_under(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    plan: &DataPlan,
    worksheet: &NodeId,
) -> Option<WorksheetPlan> {
    Replanner::new(model, names, plan).plan(model, names, options, experiments, worksheet)
}

/// A finished plan's designs restored once ([`restore`]), against which worksheets are planned
/// again in other states ([`plan_under`]) without restoring them for each. The designs do not
/// depend on the state: a state sets parameters, filters and the clock, which no design reads.
pub(crate) struct Replanner {
    designs: Designs,
    /// The names decided for derived columns, shared by every state replanned and with the
    /// planning pass that makes this replanner, if any.
    naming: super::naming::Scope,
}

impl Replanner {
    pub(crate) fn new(model: &SemanticModel, names: &NameMap, plan: &DataPlan) -> Self {
        let naming = super::naming::Scope::current_or_new();
        Self {
            designs: naming.enter(|| restore(model, names, plan)),
            naming,
        }
    }

    /// [`plan_under`] against the restored designs: the worksheet planned through
    /// [`plan_worksheet`] in `model`'s state (with its action filters), with its controls.
    pub(crate) fn plan(
        &self,
        model: &SemanticModel,
        names: &NameMap,
        options: &PlanOptions,
        experiments: &Experiments,
        worksheet: &NodeId,
    ) -> Option<WorksheetPlan> {
        let augmented = super::actions::with_action_filters(model);
        let model: &SemanticModel = &augmented;
        let ws = model.worksheets.iter().find(|w| &w.id == worksheet)?;
        crate::work::count(|w| w.sheets_replanned += 1);
        let mut outcome = self
            .naming
            .enter(|| plan_worksheet(model, names, options, experiments, ws, &self.designs));
        outcome.plan.controls =
            super::controls::controls(model, &outcome.plan, &outcome.designs, options.deviation);
        Some(outcome.plan)
    }

    pub(super) fn designs(&self) -> &Designs {
        &self.designs
    }

    /// The names decided for derived columns while replanning: every planning against
    /// [`Replanner::designs`] enters it.
    pub(super) fn naming(&self) -> &super::naming::Scope {
        &self.naming
    }
}

/// The designs of a finished plan, as the planner holds them while planning: without its
/// finishing columns ([`rfm_ir::plan::ModelColumn::finishing`]), which no query reads, and so
/// without a table that holds only those.
pub(super) fn restore(model: &SemanticModel, names: &NameMap, plan: &DataPlan) -> Designs {
    crate::work::count(|w| w.designs_restored += 1);
    let mut out = Designs::new();
    for physical in &plan.designs {
        let Some(binding) = names.sources.get(&physical.datasource) else {
            continue;
        };
        for table in &physical.tables {
            if table.columns.iter().all(|c| c.finishing) {
                continue;
            }
            let Some(bound) = binding
                .tables
                .iter()
                .find(|t| t.delta_table == table.source_table)
            else {
                continue;
            };
            let mut one = binding.clone();
            one.tables.retain(|t| t.relation == bound.relation);
            one.fields.retain(|_, c| c.relation == bound.relation);
            let Some(mut design) = Design::new(model, &physical.datasource, &one) else {
                continue;
            };
            design.table.clone_from(&table.name);
            design.columns = table
                .columns
                .iter()
                .filter(|c| !c.finishing)
                .cloned()
                .collect();
            design.row_filters.clone_from(&table.row_filters);
            design.semi_joins.clone_from(&table.semi_joins);
            design.lookups.clone_from(&table.lookups);
            design.relationships = physical
                .relationships
                .iter()
                .filter(|r| r.from.table == table.name)
                .cloned()
                .collect();
            out.insert(design.key(), design);
        }
    }
    out
}

/// Every parameter's saved value, and the reading of the clock the worksheets read, by input
/// id.
fn parameter_defaults(model: &SemanticModel, options: &PlanOptions) -> ParameterDefaults {
    let mut out: ParameterDefaults = model
        .parameters
        .iter()
        .filter_map(|p| {
            let t = p.datatype.as_ref().and_then(scalar_type)?;
            let value = parse_value(p.value.as_deref()?, t)?;
            Some((p.field.as_str().to_owned(), (p.field.clone(), t, value)))
        })
        .collect();
    if let Some(reading) = options.reading() {
        for (name, t, value) in [
            (
                "TODAY",
                ScalarType::Date,
                Literal::Date {
                    value: reading.date(),
                },
            ),
            (
                "NOW",
                ScalarType::DateTime,
                Literal::DateTime {
                    value: reading.date_time(),
                },
            ),
        ] {
            let id = clock_id(name);
            out.insert(id.as_str().to_owned(), (id, t, value));
        }
    }
    out
}

/// Each parameter's and clock reading's field, type and saved value, by input id.
type ParameterDefaults = BTreeMap<String, (NodeId, ScalarType, Literal)>;

/// The value of every input a worksheet's states can set, in the state its plan was made in.
struct Defaults {
    parameters: ParameterDefaults,
    /// Each filter input the plan reads: its shape and its state, normalised.
    filters: BTreeMap<String, (FilterShape, FilterPredicate)>,
    /// The action inputs of `filters` the plan leaves out ([`deferred_inputs`]).
    deferred: BTreeSet<String>,
    /// The filter and input that select no query when its domain selection is empty.
    measure_names: Option<(NodeId, String)>,
}

impl Defaults {
    fn value(&self, id: &str) -> Option<InputValue> {
        match self.parameters.get(id) {
            Some((_, _, value)) => Some(value.clone().into()),
            None => self.filters.get(id).map(|(_, state)| state.clone().into()),
        }
    }
}

/// Each filter's use of a filter input in `plan`'s query, with what the filter keeps in the
/// planned state.
fn filter_uses(plan: &WorksheetPlan) -> Vec<(&FilterInputUse, &FilterPredicate)> {
    let Some(query) = &plan.query else {
        return Vec::new();
    };
    query
        .filters
        .iter()
        .filter_map(|f| f.input.as_ref().map(|i| (i, &f.predicate)))
        .chain(
            query
                .measure_filters
                .iter()
                .filter_map(|f| f.input.as_ref().map(|i| (i, &f.predicate))),
        )
        .chain(query.measure_names.as_ref().and_then(|f| f.wiring.input()))
        .collect()
}

fn measure_names_use(plan: &WorksheetPlan) -> Option<(&MeasureNamesFilter, &FilterInputUse)> {
    let names = plan.query.as_ref()?.measure_names.as_ref()?;
    Some((names, names.wiring.input()?.0))
}

fn saved_measure_names(
    model: &SemanticModel,
    names: &MeasureNamesFilter,
) -> Option<FilterPredicate> {
    let filter = model.filter(&names.filter)?;
    template::measure_names_kind_state(
        filter.saved.as_ref().unwrap_or(&filter.kind),
        &names.member_ids(),
    )
    .map(template::MeasureNamesState::predicate)
}

fn filter_default(
    model: &SemanticModel,
    plan: &WorksheetPlan,
    input: &FilterInputUse,
    keeps: &FilterPredicate,
) -> FilterPredicate {
    if let Some((names, use_)) = measure_names_use(plan)
        && use_.id == input.id
        && let Some(default) = saved_measure_names(model, names)
    {
        return default;
    }
    dax::normalised(keeps).unwrap_or_else(|_| keeps.clone())
}

/// The state of each filter input `plan` reads, normalised, by id: what its first filter
/// keeps, or the model's saved selection for Measure Names.
fn filter_defaults(
    model: &SemanticModel,
    plan: &WorksheetPlan,
) -> BTreeMap<String, (FilterShape, FilterPredicate)> {
    let mut out = BTreeMap::new();
    for (input, keeps) in filter_uses(plan) {
        out.entry(input.id.clone())
            .or_insert_with(|| (input.shape, filter_default(model, plan, input, keeps)));
    }
    out
}

/// Whether two states give every input the same value, an input a state does not name being
/// at its saved value.
fn same_state(a: &State, b: &State, defaults: &Defaults) -> bool {
    let value = |s: &State, id: &String| s.get(id).cloned().or_else(|| defaults.value(id));
    a.keys()
        .chain(b.keys())
        .all(|id| value(a, id) == value(b, id))
}
/// The parameters that select among the worksheet's texts in the states planned so far, with
/// the values to plan each under, sorted by id.
fn selecting_inputs(plans: &[StatePlan], defaults: &Defaults) -> Result<Selecting, Unenumerable> {
    let mut domains: BTreeMap<String, ParameterDomain> = BTreeMap::new();
    for p in plans.iter().flat_map(|p| &p.plan.parameters) {
        let id = p.parameter.as_str().to_owned();
        let folded = plans
            .iter()
            .flat_map(|s| &s.folds)
            .any(|f| reads(f, &p.parameter));
        if p.effect != ParameterEffectKind::Literal || folded {
            domains.entry(id).or_insert_with(|| p.domain.clone());
        }
    }
    let mut out = Selecting::new();
    for (id, domain) in domains {
        let Some((parameter, t, default)) = defaults.parameters.get(&id) else {
            return Err(Unenumerable::of([&id]));
        };
        let mut values = if let Some(values) = finite_values(&domain, *t) {
            values
        } else {
            let folds: Vec<&Fold> = plans
                .iter()
                .flat_map(|s| &s.folds)
                .filter(|f| reads(f, parameter))
                .collect();
            // A condition other than a comparison with a constant, over an open domain.
            if folds.iter().any(|f| matches!(f, Fold::Opaque { .. })) {
                return Err(Unenumerable::of([&id]));
            }
            let constants: Vec<Literal> = folds
                .iter()
                .filter_map(|f| match f {
                    Fold::Compare { value, .. } => Some(value.clone()),
                    Fold::Opaque { .. } => None,
                })
                .collect();
            // A shape that changes over an open domain without a recorded condition.
            if constants.is_empty() {
                return Err(Unenumerable::of([&id]));
            }
            witnesses(&constants, *t, &domain)
        };
        if !values.contains(default) {
            values.insert(0, default.clone());
        }
        out.push((id, values.into_iter().map(InputValue::from).collect()));
    }
    Ok(out)
}

fn reads(fold: &Fold, parameter: &NodeId) -> bool {
    match fold {
        Fold::Compare { parameter: p, .. } => p == parameter,
        Fold::Opaque { parameters } => parameters.contains(parameter),
    }
}

/// The module of the states planned, with one query plan of each served variant but the
/// first.
fn module(
    plans: &[StatePlan],
    defaults: &Defaults,
    selecting: &Selecting,
    deviation: Option<Deviation>,
    neutral: &State,
    partial_bound: bool,
) -> Result<(QueryModule, Vec<(usize, QueryPlan)>), Unenumerable> {
    let not_separated = || Unenumerable::of(selecting.iter().map(|(id, _)| id));
    // The comparisons each open input's cases test, in the order met.
    let mut atoms: BTreeMap<&str, Vec<(rfm_ir::plan::BinaryOperator, Literal)>> = BTreeMap::new();
    for (id, _) in selecting {
        let Some((parameter, t, _)) = defaults.parameters.get(id) else {
            continue;
        };
        if finite_values(&domain_of(plans, parameter), *t).is_some() {
            continue;
        }
        let list = atoms.entry(id.as_str()).or_default();
        for f in plans.iter().flat_map(|p| &p.folds) {
            if let Fold::Compare {
                parameter: p,
                op,
                value,
            } = f
                && p == parameter
                && !list.contains(&(*op, value.clone()))
            {
                list.push((*op, value.clone()));
            }
        }
    }
    // Each distinct outcome, the saved state's first, with its cases and a query plan.
    let mut entries: Vec<(Outcome, Vec<Vec<InputTest>>, Option<QueryPlan>)> = Vec::new();
    // The entry of each state planned.
    let mut entry_of: Vec<usize> = Vec::new();
    for p in plans {
        let outcome = match (outcome(&p.plan, deviation, defaults), neutral.is_empty()) {
            (Outcome::Served { template, result }, false) => Outcome::Served {
                template: template::specialise_template(&template, neutral)
                    .map_err(|_| not_separated())?,
                result,
            },
            (outcome, _) => outcome,
        };
        let case = case_of(p, defaults, selecting, &atoms);
        if entries
            .iter()
            .any(|(o, cases, _)| *o != outcome && cases.contains(&case))
        {
            return Err(not_separated());
        }
        match entries.iter().position(|(o, _, _)| *o == outcome) {
            Some(i) => {
                if !entries[i].1.contains(&case) {
                    entries[i].1.push(case);
                }
                entry_of.push(i);
            }
            None => {
                entry_of.push(entries.len());
                entries.push((outcome, vec![case], p.plan.query.clone()));
            }
        }
    }
    let served = entries
        .iter()
        .filter(|(o, _, _)| matches!(o, Outcome::Served { .. }))
        .count();
    let ranks = (served > MAX_VARIANTS && partial_bound).then(|| {
        let order = nearest_entries(plans, &entry_of, defaults, selecting, entries.len());
        let mut ranks = vec![MAX_VARIANTS; entries.len()];
        for (rank, i) in order
            .into_iter()
            .filter(|&i| matches!(entries[i].0, Outcome::Served { .. }))
            .take(MAX_VARIANTS)
            .enumerate()
        {
            ranks[i] = rank;
        }
        ranks
    });
    if served > MAX_VARIANTS {
        for (i, (outcome, _, query)) in entries.iter_mut().enumerate().skip(1) {
            if !matches!(outcome, Outcome::Unserved { .. })
                && ranks.as_ref().is_none_or(|ranks| ranks[i] == MAX_VARIANTS)
            {
                *outcome = Outcome::Unserved {
                    constructs: vec![variants_construct()],
                };
                *query = None;
            }
        }
    }
    let effects: Vec<WorksheetPlan> = plans
        .iter()
        .zip(&entry_of)
        .filter(|(_, i)| matches!(entries[**i].0, Outcome::Served { .. }))
        .map(|(p, _)| p.plan.clone())
        .collect();
    // Keep each entry's cases and plan together; order only after using the original indexes.
    if let Some(ranks) = ranks {
        let mut ranked: Vec<_> = ranks.into_iter().zip(entries).collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        entries = ranked.into_iter().map(|(_, entry)| entry).collect();
    }
    let selecting_ids: Vec<String> = selecting.iter().map(|(id, _)| id.clone()).collect();
    let module_inputs = inputs(&effects, &selecting_ids, defaults);
    let many = entries.len() > 1;
    let mut queries = Vec::new();
    let mut variants: Vec<(Outcome, Vec<VariantCase>)> = Vec::new();
    // The served variants come first, in order: the index of one is the count before it.
    let mut served = 0;
    for (outcome, cases, query) in entries {
        let when = if many {
            merge(cases, selecting)
                .into_iter()
                .map(|tests| VariantCase { tests })
                .collect()
        } else {
            Vec::new()
        };
        if matches!(outcome, Outcome::Served { .. }) {
            if let Some(query) = query
                && served > 0
            {
                queries.push((served, query));
            }
            served += 1;
        }
        variants.push((outcome, when));
    }
    let variants = finish(variants);
    Ok((
        QueryModule {
            status: status(&variants),
            inputs: module_inputs,
            variants,
        },
        queries,
    ))
}

/// The saved entry first, then each entry by its nearest state's changed inputs and values.
fn nearest_entries(
    plans: &[StatePlan],
    entry_of: &[usize],
    defaults: &Defaults,
    selecting: &Selecting,
    count: usize,
) -> Vec<usize> {
    let saved: Vec<_> = selecting.iter().map(|(id, _)| defaults.value(id)).collect();
    let mut nearest = vec![None; count];
    for (p, &entry) in plans.iter().zip(entry_of) {
        let changes: Vec<_> = selecting
            .iter()
            .zip(&saved)
            .enumerate()
            .filter_map(|(i, ((id, values), saved))| {
                let value = p.state.get(id)?;
                (Some(value) != saved.as_ref()).then(|| {
                    // A witness from an earlier round may no longer be in the final list.
                    let value = values.iter().position(|v| v == value).unwrap_or(usize::MAX);
                    (i, value)
                })
            })
            .collect();
        let key = (changes.len(), changes);
        if nearest[entry].as_ref().is_none_or(|best| key < *best) {
            nearest[entry] = Some(key);
        }
    }
    let mut order: Vec<_> = (0..count).collect();
    order.sort_by_key(|&i| (i != 0, &nearest[i]));
    order
}

/// `built`, or, when it is past the bound and the worksheet reads action inputs that do not
/// select, the module that serves every state of the
/// selecting inputs while no action keeps fewer rows, and a selection at the selecting inputs'
/// saved values alone. An action on a field whose values a parameter decides reads one column
/// per value of the parameter, so each value would be a variant of its own; with no selection
/// the action's filter writes no text, and the variants are those of the worksheet without it.
/// Every other state stays unserved (`parameter:variants`).
fn at_saved_selections(
    plans: &[StatePlan],
    defaults: &Defaults,
    selecting: &Selecting,
    deviation: Option<Deviation>,
    built: (QueryModule, Vec<(usize, QueryPlan)>),
    saved: (&QueryTemplate, &[ResultColumn]),
) -> (QueryModule, Vec<(usize, QueryPlan)>) {
    let past_bound = |m: &QueryModule| {
        m.variants.iter().any(|v| {
            matches!(v, QueryVariant::Unserved { constructs, .. } if *constructs == [variants_construct()])
        })
    };
    let actions: Vec<&String> = defaults
        .filters
        .keys()
        .filter(|id| id.starts_with("action:") && !selecting.iter().any(|(s, _)| s == *id))
        .collect();
    if actions.is_empty() || !past_bound(&built.0) {
        return built;
    }
    let neutral: State = actions
        .iter()
        .map(|id| ((*id).clone(), FilterPredicate::All.into()))
        .collect();
    let Ok((neutral_module, queries)) =
        module(plans, defaults, selecting, deviation, &neutral, false)
    else {
        return built;
    };
    let served = neutral_module
        .variants
        .iter()
        .filter(|v| matches!(v, QueryVariant::Served { .. }))
        .count();
    if past_bound(&neutral_module) || served >= MAX_VARIANTS {
        return built;
    }
    let keeps_all: Vec<InputTest> = actions
        .iter()
        .map(|id| InputTest::KeepsAll {
            input: (*id).clone(),
            outcome: true,
        })
        .collect();
    let at_saved: Vec<InputTest> = selecting
        .iter()
        .filter_map(|(id, _)| {
            if let Some((_, default)) = defaults.filters.get(id) {
                return Some(InputTest::KeepsAll {
                    input: id.clone(),
                    outcome: dax::keeps_all(default),
                });
            }
            defaults
                .parameters
                .get(id)
                .map(|(_, _, value)| InputTest::OneOf {
                    input: id.clone(),
                    values: vec![value.clone()],
                })
        })
        .collect();
    let mut variants = Vec::new();
    let mut rest = Vec::new();
    for variant in neutral_module.variants {
        match variant {
            QueryVariant::Served {
                mut when,
                template,
                result,
            } => {
                if when.is_empty() {
                    when.push(VariantCase { tests: Vec::new() });
                }
                for case in &mut when {
                    case.tests.extend(keeps_all.iter().cloned());
                }
                variants.push(QueryVariant::Served {
                    when,
                    template,
                    result,
                });
            }
            QueryVariant::Unserved {
                mut when,
                constructs,
            } => {
                if when.is_empty() {
                    when.push(VariantCase { tests: Vec::new() });
                }
                for case in &mut when {
                    case.tests.extend(keeps_all.iter().cloned());
                }
                rest.push(QueryVariant::Unserved { when, constructs });
            }
            v @ QueryVariant::Empty { .. } => variants.push(v),
        }
    }
    variants.push(QueryVariant::Served {
        when: vec![VariantCase { tests: at_saved }],
        template: saved.0.clone(),
        result: saved.1.to_vec(),
    });
    variants.extend(rest);
    variants.push(QueryVariant::Unserved {
        when: Vec::new(),
        constructs: vec![variants_construct()],
    });
    (
        QueryModule {
            status: status(&variants),
            inputs: neutral_module.inputs,
            variants,
        },
        queries,
    )
}

/// The tests a state planned passes: for each selecting input, its value (a finite domain),
/// the outcome of each comparison its plans fold (an open one), or whether it keeps every row
/// (a filter input).
fn case_of(
    p: &StatePlan,
    defaults: &Defaults,
    selecting: &Selecting,
    atoms: &BTreeMap<&str, Vec<(rfm_ir::plan::BinaryOperator, Literal)>>,
) -> Vec<InputTest> {
    selecting
        .iter()
        .flat_map(|(id, _)| {
            let state = p.state.get(id).cloned().or_else(|| defaults.value(id));
            if let Some(InputValue::Filter(state)) = &state {
                let state = dax::normalised(state).unwrap_or_else(|_| state.clone());
                return vec![InputTest::KeepsAll {
                    input: id.clone(),
                    outcome: dax::keeps_all(&state),
                }];
            }
            let value = state
                .and_then(|v| v.literal().cloned())
                .unwrap_or(Literal::Null);
            match atoms.get(id.as_str()) {
                None => vec![InputTest::OneOf {
                    input: id.clone(),
                    values: vec![value],
                }],
                Some(list) => list
                    .iter()
                    .map(|(op, c)| InputTest::Compare {
                        input: id.clone(),
                        op: *op,
                        value: c.clone(),
                        outcome: match compare(*op, &value, c) {
                            Some(Literal::Boolean { value: true }) => CompareOutcome::True,
                            Some(Literal::Boolean { value: false }) => CompareOutcome::False,
                            _ => CompareOutcome::Undecided,
                        },
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The domain a plan records for `parameter`.
fn domain_of(plans: &[StatePlan], parameter: &NodeId) -> ParameterDomain {
    plans
        .iter()
        .flat_map(|p| &p.plan.parameters)
        .find(|p| &p.parameter == parameter)
        .map_or(ParameterDomain::Any, |p| p.domain.clone())
}

/// Cases merged where they differ only in the values of one input's [`InputTest::OneOf`],
/// the values kept in the order the input is planned under, or only in the outcome of one
/// input's [`InputTest::KeepsAll`], the test then dropped; equal cases are kept once.
pub(super) fn merge(mut cases: Vec<Vec<InputTest>>, selecting: &Selecting) -> Vec<Vec<InputTest>> {
    let order = |input: &str, v: &Literal| {
        selecting
            .iter()
            .find(|(id, _)| id == input)
            .and_then(|(_, values)| values.iter().position(|x| x.literal() == Some(v)))
            .unwrap_or(usize::MAX)
    };
    loop {
        let mut merged = false;
        'search: for i in 0..cases.len() {
            for j in (i + 1)..cases.len() {
                let (a, b) = (&cases[i], &cases[j]);
                if a.len() != b.len() {
                    continue;
                }
                let differ: Vec<usize> = (0..a.len()).filter(|k| a[*k] != b[*k]).collect();
                if differ.is_empty() {
                    cases.remove(j);
                    merged = true;
                    break 'search;
                }
                let [k] = differ.as_slice() else { continue };
                if let (
                    InputTest::KeepsAll { input, outcome },
                    InputTest::KeepsAll {
                        input: other,
                        outcome: other_outcome,
                    },
                ) = (&a[*k], &b[*k])
                    && input == other
                    && outcome != other_outcome
                {
                    let k = *k;
                    cases[i].remove(k);
                    cases.remove(j);
                    merged = true;
                    break 'search;
                }
                let (
                    InputTest::OneOf { input, values: va },
                    InputTest::OneOf {
                        input: other,
                        values: vb,
                    },
                ) = (&a[*k], &b[*k])
                else {
                    continue;
                };
                if input != other {
                    continue;
                }
                let mut values = va.clone();
                for v in vb {
                    if !values.contains(v) {
                        values.push(v.clone());
                    }
                }
                values.sort_by_key(|v| order(input, v));
                let test = InputTest::OneOf {
                    input: input.clone(),
                    values,
                };
                let k = *k;
                cases[i][k] = test;
                cases.remove(j);
                merged = true;
                break 'search;
            }
        }
        if !merged {
            return cases;
        }
    }
}

/// A module's inputs: every parameter a served state's plan reads, with its strongest effect
/// there, every filter input it reads (`literal`: its slot writes any state), and every input
/// that selects among its variants (at least `shape`).
fn inputs(plans: &[WorksheetPlan], selecting: &[String], defaults: &Defaults) -> Vec<ModuleInput> {
    let mut out: BTreeMap<String, ParameterEffectKind> = BTreeMap::new();
    for p in plans.iter().flat_map(|p| &p.parameters) {
        let id = p.parameter.as_str().to_owned();
        if !defaults.parameters.contains_key(&id) {
            continue;
        }
        let effect = out.entry(id).or_insert(p.effect);
        *effect = (*effect).max(p.effect);
    }
    for (input, _) in plans.iter().flat_map(filter_uses) {
        out.entry(input.id.clone())
            .or_insert(ParameterEffectKind::Literal);
    }
    // An action input the saved plan leaves out is not in its text, which a state that keeps
    // fewer rows changes: `shape`, whether or not it was found to select.
    for id in &defaults.deferred {
        let effect = out.entry(id.clone()).or_insert(ParameterEffectKind::Shape);
        if *effect == ParameterEffectKind::Literal {
            *effect = ParameterEffectKind::Shape;
        }
    }
    // An input that selects among variants changes more than a literal: a column per value
    // stays `column`, anything else is `shape`.
    for id in selecting {
        if defaults.parameters.contains_key(id) || defaults.filters.contains_key(id) {
            let effect = out.entry(id.clone()).or_insert(ParameterEffectKind::Shape);
            if *effect == ParameterEffectKind::Literal {
                *effect = ParameterEffectKind::Shape;
            }
        }
    }
    out.into_iter()
        .map(|(input, effect)| ModuleInput { input, effect })
        .collect()
}

/// The input of a parameter as [`plan_inputs`] makes it, for a parameter the app shows (a control
/// or a text) whether or not a query reads it; `None` for a clock reading, or when its type or
/// saved value cannot be read.
#[must_use]
pub fn parameter_input(model: &SemanticModel, parameter: &NodeId) -> Option<PlanInput> {
    if is_clock(parameter) {
        return None;
    }
    let info = model.parameter(parameter)?;
    let value_type = info.datatype.as_ref().and_then(scalar_type)?;
    let default = parse_value(info.value.as_deref()?, value_type)?;
    let domain = parameter_domain(model, parameter).unwrap_or(ParameterDomain::Any);
    Some(PlanInput::Parameter {
        caption: caption(model, parameter.as_str()),
        id: parameter.as_str().to_owned(),
        parameter: parameter.clone(),
        value_type,
        unread: notes(info, &domain, &default, false),
        domain,
        default,
        opening: None,
    })
}

/// What the plan cannot take from a parameter's saved document as it is ([`unread`]), and a
/// saved value outside `domain` ([`refused_default`]), sorted by construct. `opened` says the
/// plan has the parameter's opening query.
fn notes(
    info: &ParameterInfo,
    domain: &ParameterDomain,
    default: &Literal,
    opened: bool,
) -> Vec<Unread> {
    let mut out = unread(info, opened);
    out.extend(refused_default(domain, default));
    out.sort_by(|a, b| a.construct.cmp(&b.construct));
    out
}

/// The inputs the planned worksheets and their modules read, sorted by id: each parameter with
/// its caption, type, domain and saved value, each reading of the clock with its type, the
/// reading planned under and its expiry, and each filter input with its caption, shape, value
/// type, the filters it sets and its saved state. The same with and without modules but for
/// the parameters only another state of a worksheet reads. A parameter in `openings` opens on
/// the value of its query there.
pub(super) fn plan_inputs(
    model: &SemanticModel,
    options: &PlanOptions,
    worksheets: &[WorksheetPlan],
    openings: &BTreeMap<NodeId, OpeningQuery>,
) -> Vec<PlanInput> {
    let defaults = parameter_defaults(model, options);
    let mut filters = filter_plan_inputs(model, options, worksheets);
    let ids: BTreeSet<&str> = worksheets
        .iter()
        .flat_map(|w| w.parameters.iter().map(|p| p.parameter.as_str()))
        .chain(
            worksheets
                .iter()
                .filter_map(|w| w.module.as_ref())
                .flat_map(|m| &m.inputs)
                .map(|i| i.input.as_str()),
        )
        .chain(filters.keys().map(String::as_str))
        .collect();
    let ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
    ids.into_iter()
        .filter_map(|id| {
            if let Some(input) = filters.remove(&id) {
                return Some(input);
            }
            let (parameter, value_type, default) = defaults.get(&id)?;
            if is_clock(parameter) {
                return Some(PlanInput::Clock {
                    id,
                    value_type: *value_type,
                    default: default.clone(),
                    expiry: if *value_type == ScalarType::Date {
                        ClockExpiry::Midnight
                    } else {
                        ClockExpiry::EveryQuery
                    },
                    time_zone: options
                        .reading()
                        .map_or(Zone::UTC, Clock::zone)
                        .name()
                        .to_owned(),
                });
            }
            let domain = worksheets
                .iter()
                .flat_map(|w| &w.parameters)
                .find(|p| &p.parameter == parameter)
                .map(|p| p.domain.clone())
                .or_else(|| parameter_domain(model, parameter))
                .unwrap_or(ParameterDomain::Any);
            let opening = openings.get(parameter).cloned().map(Box::new);
            let unread = model
                .parameter(parameter)
                .map(|info| notes(info, &domain, default, opening.is_some()))
                .unwrap_or_default();
            Some(PlanInput::Parameter {
                caption: caption(model, &id),
                id,
                parameter: parameter.clone(),
                value_type: *value_type,
                domain,
                default: default.clone(),
                unread,
                opening,
            })
        })
        .collect()
}

/// Each filter input a planned worksheet's query reads, by id: its shape and value type as the
/// first query that reads it uses it, its state there, and every filter of the model it sets.
/// Then each action input a planned worksheet leaves out ([`deferred_inputs`]): its fields'
/// value types as declared, and `all`.
fn filter_plan_inputs(
    model: &SemanticModel,
    options: &PlanOptions,
    worksheets: &[WorksheetPlan],
) -> BTreeMap<String, PlanInput> {
    let read = worksheets
        .iter()
        .flat_map(|plan| filter_uses(plan).into_iter().map(move |used| (plan, used)))
        .map(|(plan, (input, keeps))| {
            let mut value_types = vec![input.value_type];
            value_types.extend(input.with.iter().map(|c| c.value_type));
            let default = filter_default(model, plan, input, keeps);
            (input.id.clone(), input.shape, value_types, default)
        });
    let deferred = worksheets
        .iter()
        .flat_map(|w| deferred_inputs(model, w, options.deviation))
        .map(|d| (d.id, d.shape, d.value_types, FilterPredicate::All));
    let mut out = BTreeMap::new();
    let mut asked = super::filters::FilterInputs::new(model);
    for (id, shape, value_types, default) in read.chain(deferred) {
        if out.contains_key(&id) {
            continue;
        }
        let mut filters: BTreeSet<NodeId> = BTreeSet::new();
        let mut sheets: BTreeSet<NodeId> = BTreeSet::new();
        let mut group = None;
        let mut field = None;
        let mut action = None;
        for filter in &model.filters {
            if !super::filters::could_set(filter, &id)
                || asked.of(filter).is_none_or(|(i, _)| i != id)
            {
                continue;
            }
            filters.insert(filter.id.clone());
            if let FilterScope::Worksheet { worksheet } = &filter.scope {
                sheets.insert(worksheet.clone());
            }
            group = group.or_else(|| filter.group.clone());
            field = field.or_else(|| filter.field.field.clone());
            action = action.or_else(|| super::actions::action_input(model, filter).map(|(a, _)| a));
        }
        let source = match (action, sheets.first()) {
            (Some(action), Some(worksheet)) => FilterSource::Action {
                actions: vec![action.id.clone()],
                worksheet: worksheet.clone(),
            },
            _ => FilterSource::Control {
                group,
                filters: filters.into_iter().collect(),
                worksheets: sheets.into_iter().collect(),
            },
        };
        let caption = match action {
            Some(a) => a.caption.clone().unwrap_or_else(|| a.name.clone()),
            None => field.map_or_else(|| id.clone(), |f| caption(model, f.as_str())),
        };
        out.insert(
            id.clone(),
            PlanInput::Filter {
                id,
                caption,
                shape,
                value_types,
                source,
                default,
            },
        );
    }
    out
}
fn caption(model: &SemanticModel, id: &str) -> String {
    model
        .fields
        .iter()
        .find(|f| f.id.as_str() == id)
        .map_or_else(|| id.to_owned(), field_label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::plan::{FilterOrigin, ShowsNothing};

    #[test]
    fn a_state_that_shows_nothing_is_unserved_by_name() {
        let filter = NodeId::parse("filter:W/1").expect("an id");
        let plan = WorksheetPlan {
            worksheet: NodeId::parse("worksheet:W").expect("an id"),
            name: "W".to_owned(),
            datasource: Some("d".to_owned()),
            query: None,
            blockers: Vec::new(),
            nothing: Some(ShowsNothing {
                reason: NothingReason::NoMeasureTicked,
                filter,
                origin: FilterOrigin::Control,
            }),
            parameters: Vec::new(),
            module: None,
            controls: Vec::new(),
            guards: Vec::new(),
            totals: Vec::new(),
            warnings: Vec::new(),
            order_values_left_out: Vec::new(),
            finishing: None,
        };
        let defaults = Defaults {
            parameters: BTreeMap::new(),
            filters: BTreeMap::new(),
            deferred: BTreeSet::new(),
            measure_names: None,
        };
        assert!(matches!(
            outcome(&plan, None, &defaults),
            Outcome::Unserved { constructs } if constructs == ["filterControl:nothingTicked"]
        ));
    }
}
