//! Fusion over modules (`docs/spikes/fusion.md`, "Fusion over modules"): a fused query for
//! every state of its members' inputs, as the app issues it.
//!
//! A fused query is planned for the saved state ([`super::fusion`]). Its module is built
//! after the plan, from the members' own modules: the group's inputs are the union of the
//! members' inputs, and the states it is planned under are every combination of the candidate
//! values of the inputs that select among some member's variants (a finite domain's values;
//! for an open one, a value on each side of each comparison some member's variants test).
//! In each state:
//!
//! - the members *served* are those whose own module renders, for the state, the query the
//!   planner makes for them there ([`super::plan_under`]); a member its module leaves
//!   unserved shows that, whatever the group does;
//! - when at least two members are served and all of them share one query by the rules of the
//!   saved state ([`super::fusion::group`]: F1 to F6, on the members' plans in that state),
//!   the state is *fused*: that query serves the members served;
//! - otherwise it is *unfused*: every member issues its own module's query.
//!
//! States with the same fused query and member mappings share a variant; the unfused states
//! share one, last. Each variant's cases are tests of the selecting inputs, as a member
//! module's are; when a member module serves its saved state alone, an open input's cases
//! also test equality with its saved value, since that member is unserved at any other.
//! When the states cannot be enumerated (an open domain without a tested comparison, more
//! than 256 states, two states the tests do not separate), the module fuses the saved
//! state's values and leaves every other state unfused; above 16 fused variants, the saved
//! state's stays fused and the others are unfused. Unfused is always safe: fusion never
//! leaves a state unserved that a member's own module serves. A selection that holds a null
//! (a member's `hasNull` test) leaves the members unserved, so every fused case also tests
//! that no such input holds one, and those states are unfused. A group fuses under at most
//! one action's selection: a state that sets two actions' inputs on the other side of their
//! saved states is unfused, for the planner as for the module, whose states are each action's
//! selection alone.

use std::{borrow::Cow, collections::BTreeMap};

use rfm_ir::plan::{
    BinaryOperator, CompareOutcome, DataPlan, FilterPredicate, FilterSource, FusedModule,
    FusedQuery, FusedStatus, FusedVariant, InputTest, InputValue, Literal, ModuleInput,
    ParameterDomain, PlanInput, QueryModule, QueryTemplate, QueryVariant, VariantCase,
};
use rfm_ir::semantic::SemanticModel;

use super::fusion;
use super::options::{Experiments, PlanOptions};
use super::variants::{MAX_VARIANTS, Selecting, merge, restore};
use super::worksheet::{Designs, plan_worksheet};
use crate::dax;
use crate::expr::compare;
use crate::names::NameMap;
use crate::template::{self, Rendering, State, finite_values, keeps_fewer, product, witnesses};

/// The most states a fused group is planned under to build its module.
const MAX_STATES: usize = 256;

/// Each fused query of `plan` given its module, built against the plan's own designs.
pub(super) fn add(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &mut DataPlan,
) {
    if plan.fused.is_empty() {
        return;
    }
    let designs = restore(model, names, plan);
    // The fused queries of a workbook share most of their states: each is entered once.
    let entered = template::Entered::new(model, rules.0);
    let modules: Vec<Option<FusedModule>> = plan
        .fused
        .iter()
        .map(|fused| {
            let view = member_view(plan, fused, rules.1);
            build(&entered, names, rules, &view, &designs, fused)
                .map(|(module, _)| unfused_at_nulls(&view, fused, module))
        })
        .collect();
    for (fused, module) in plan.fused.iter_mut().zip(modules) {
        fused.module = module;
    }
}

/// The fused query the planner makes for the members of `fused` in `state` (each input `state`
/// names set to its value, the others at their saved values), planned against `plan`'s
/// designs: `Ok(None)` when the state is unfused. What the group's module must render.
///
/// A state the group's bounds leave unfused is unfused here too, whatever its members' plans
/// share: when the states cannot be enumerated, every state but the saved one; above
/// [`MAX_VARIANTS`] fused variants, the states of the variants past it. The bounds are the
/// planner's decision, as the rules of fusion are; a module checked against this is checked
/// for rendering them, not exempted from them. For many states of one group, [`FusedUnder`]
/// reads the bounds once.
///
/// # Errors
///
/// When the state names an input that is not a parameter of the model, or a value of the
/// wrong type.
pub fn fused_under(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    fused: &FusedQuery,
    state: &State,
) -> Result<Option<FusedQuery>, String> {
    FusedUnder::new(model, names, rules, plan, fused).query(state)
}

/// The planner's fused queries for one fused query in any state ([`fused_under`]), its designs
/// and its module's bounds read once.
pub struct FusedUnder<'a> {
    model: &'a SemanticModel,
    names: &'a NameMap,
    rules: (&'a PlanOptions, &'a Experiments),
    plan: Cow<'a, DataPlan>,
    fused: &'a FusedQuery,
    designs: std::borrow::Cow<'a, Designs>,
    /// The names decided for derived columns, shared with the designs' planning pass.
    naming: super::naming::Scope,
    bounds: Bounds,
}

impl<'a> FusedUnder<'a> {
    /// The planner of `fused`, a fused query of `plan`.
    #[must_use]
    pub fn new(
        model: &'a SemanticModel,
        names: &'a NameMap,
        rules: (&'a PlanOptions, &'a Experiments),
        plan: &'a DataPlan,
        fused: &'a FusedQuery,
    ) -> Self {
        let naming = super::naming::Scope::current_or_new();
        let designs = naming.enter(|| restore(model, names, plan));
        Self::with_designs(
            &template::Entered::new(model, rules.0),
            names,
            rules,
            plan,
            (std::borrow::Cow::Owned(designs), naming),
            fused,
        )
    }

    /// [`FusedUnder::new`] against the designs a [`super::Replanner`] restored and the states
    /// `entered` holds, both shared by every fused query a check reads.
    pub(crate) fn sharing(
        entered: &template::Entered<'a>,
        names: &'a NameMap,
        rules: (&'a PlanOptions, &'a Experiments),
        plan: &'a DataPlan,
        replanner: &'a super::Replanner,
        fused: &'a FusedQuery,
    ) -> Self {
        let designs = std::borrow::Cow::Borrowed(replanner.designs());
        let naming = replanner.naming().clone();
        Self::with_designs(entered, names, rules, plan, (designs, naming), fused)
    }

    fn with_designs(
        entered: &template::Entered<'a>,
        names: &'a NameMap,
        rules: (&'a PlanOptions, &'a Experiments),
        plan: &'a DataPlan,
        (designs, naming): (std::borrow::Cow<'a, Designs>, super::naming::Scope),
        fused: &'a FusedQuery,
    ) -> Self {
        crate::work::count(|w| w.fused_planners += 1);
        let plan = member_view(plan, fused, rules.1);
        let bounds = naming
            .enter(|| build(entered, names, rules, &plan, &designs, fused))
            .map(|(_, bounds)| bounds)
            .unwrap_or_default();
        Self {
            model: entered.model(),
            names,
            rules,
            plan,
            fused,
            designs,
            naming,
            bounds,
        }
    }

    /// The fused query for `state`, as [`fused_under`].
    ///
    /// # Errors
    ///
    /// As [`fused_under`].
    pub fn query(&self, state: &State) -> Result<Option<FusedQuery>, String> {
        self.query_in(&template::Entered::new(self.model, self.rules.0), state)
    }

    /// [`FusedUnder::query`], the model entered in each state once by `entered`, an
    /// [`template::Entered`] of this query's model.
    pub(crate) fn query_in(
        &self,
        entered: &template::Entered<'_>,
        state: &State,
    ) -> Result<Option<FusedQuery>, String> {
        let mut full = saved_state(
            &self.plan,
            &member_inputs(&self.plan, self.fused).unwrap_or_default(),
        );
        for (id, value) in state {
            full.insert(id.clone(), value.clone());
        }
        if let Some(tests) = &self.bounds.saved_only
            && !tests.iter().all(|t| template::holds(t, &full))
        {
            return Ok(None);
        }
        let query = self.naming.enter(|| {
            in_state(
                entered,
                self.names,
                self.rules,
                &self.plan,
                &self.designs,
                self.fused,
                &full,
            )
        })?;
        if let Some(q) = &query
            && !self.bounds.demoted.is_empty()
        {
            let (options, _) = self.rules;
            let (template, _) =
                dax::query_template_with(&q.query, options.deviation).map_err(|e| e.to_string())?;
            let template = without_kept_actions(template.clone(), &self.bounds.classes, &full)
                .unwrap_or(template);
            let variant = FusedVariant::Fused {
                when: Vec::new(),
                template,
                result: q.query.result.clone(),
                members: q.members.clone(),
            };
            if self.bounds.demoted.contains(&variant) {
                return Ok(None);
            }
        }
        Ok(query)
    }
}

/// Fusion uses the flag-off module of a member expanded by the experiment. Keep the actual
/// worksheet module for requests, so the member can still query on its own.
fn member_view<'p>(
    plan: &'p DataPlan,
    fused: &FusedQuery,
    experiments: &Experiments,
) -> Cow<'p, DataPlan> {
    let mut view = Cow::Borrowed(plan);
    if !experiments.partial_bound {
        return view;
    }
    let bound = crate::blockers::PARAMETER
        .member("variants")
        .name()
        .to_owned();
    for (sheet, module) in members(plan, fused) {
        let mut served = module
            .variants
            .iter()
            .enumerate()
            .filter_map(|(i, v)| matches!(v, QueryVariant::Served { .. }).then_some(i))
            .skip(1)
            .peekable();
        if served.peek().is_none() || !module.variants.iter().any(|v| {
            matches!(v, QueryVariant::Unserved { constructs, .. } if constructs.contains(&bound))
        }) {
            continue;
        }
        if let Some(member) = view
            .to_mut()
            .worksheets
            .iter_mut()
            .find(|w| w.worksheet == sheet.worksheet)
            .and_then(|w| w.module.as_mut())
        {
            for i in served {
                member.variants[i] = QueryVariant::Unserved {
                    when: member.variants[i].when().to_vec(),
                    constructs: vec![bound.clone()],
                };
            }
        }
    }
    view
}

/// What a fused module leaves unfused by its bounds alone, in states its members' plans share
/// a query: part of the planner's decision ([`fused_under`]).
#[derive(Debug, Clone, Default)]
struct Bounds {
    /// The saved state's tests, when the states cannot be enumerated and the module fuses the
    /// saved state's values alone.
    saved_only: Option<Vec<InputTest>>,
    /// The fused variants past [`MAX_VARIANTS`], each without cases.
    demoted: Vec<FusedVariant>,
    /// The action classes of the group's inputs, whose kept selections the variants' templates
    /// leave out ([`without_kept_actions`]).
    classes: Vec<Vec<String>>,
}

/// The module of `fused` and its bounds; `None` when a member has no module.
fn build(
    entered: &template::Entered<'_>,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    designs: &Designs,
    fused: &FusedQuery,
) -> Option<(FusedModule, Bounds)> {
    let (options, _) = rules;
    let inputs = member_inputs(plan, fused)?;
    let classes = action_classes(plan, &inputs);
    let base = saved_state(plan, &inputs);
    let (template, _) = dax::query_template_with(&fused.query, options.deviation).ok()?;
    let template = without_kept_actions(template, &classes, &base)?;
    let saved_variant = |when: Vec<VariantCase>| FusedVariant::Fused {
        when,
        template: template.clone(),
        result: fused.query.result.clone(),
        members: fused.members.clone(),
    };
    let selecting_ids: Vec<&ModuleInput> = inputs
        .iter()
        .filter(|i| {
            i.effect != rfm_ir::plan::ParameterEffectKind::Literal
                && !classes.iter().flatten().any(|id| *id == i.input)
        })
        .collect();
    if selecting_ids.is_empty() && classes.is_empty() {
        return Some((
            FusedModule {
                status: FusedStatus::Always,
                inputs,
                variants: vec![saved_variant(Vec::new())],
            },
            Bounds::default(),
        ));
    }
    let saved_only = || {
        let tests: Vec<InputTest> = selecting_ids
            .iter()
            .map(|i| i.input.as_str())
            .chain(classes.iter().flatten().map(String::as_str))
            .filter_map(|id| {
                base.get(id).map(|v| match v {
                    InputValue::Filter(p) => InputTest::KeepsAll {
                        input: id.to_owned(),
                        outcome: dax::keeps_all(p),
                    },
                    InputValue::Value(l) => InputTest::OneOf {
                        input: id.to_owned(),
                        values: vec![l.clone()],
                    },
                })
            })
            .collect();
        (
            FusedModule {
                status: FusedStatus::Partial,
                inputs: inputs.clone(),
                variants: vec![
                    saved_variant(vec![VariantCase {
                        tests: tests.clone(),
                    }]),
                    FusedVariant::Unfused { when: Vec::new() },
                ],
            },
            Bounds {
                saved_only: Some(tests),
                demoted: Vec::new(),
                classes: Vec::new(),
            },
        )
    };
    // A member module that serves its saved state alone (`parameter:variants`) is unserved in
    // every other state, so the group's cases must tell the saved value of an open input from
    // the others: a test of equality with it.
    let variants_construct = crate::blockers::PARAMETER
        .member("variants")
        .name()
        .to_owned();
    let saved_alone = members(plan, fused).iter().any(|(_, m)| {
        m.variants.iter().any(|v| match v {
            rfm_ir::plan::QueryVariant::Unserved { constructs, .. } => {
                constructs.contains(&variants_construct)
            }
            rfm_ir::plan::QueryVariant::Served { .. }
            | rfm_ir::plan::QueryVariant::Empty { .. } => false,
        })
    });
    let mut selecting: Selecting = Vec::new();
    let mut atoms: BTreeMap<String, Vec<(BinaryOperator, Literal)>> = BTreeMap::new();
    for input in &selecting_ids {
        // The clock is an open domain: it selects only through the comparisons tested.
        let (value_type, domain, default) = match template::input(&plan.inputs, &input.input) {
            Some(PlanInput::Parameter {
                value_type,
                domain,
                default,
                ..
            }) => (value_type, domain, default),
            Some(PlanInput::Clock {
                value_type,
                default,
                ..
            }) => (value_type, &ParameterDomain::Any, default),
            // A filter input selects only through whether it keeps every row (as a member's
            // module tests it): at its saved state and at the other side of that.
            Some(PlanInput::Filter { shape, default, .. }) => {
                let flip = if dax::keeps_all(default) {
                    keeps_fewer(*shape, default)
                } else {
                    FilterPredicate::All
                };
                selecting.push((
                    input.input.clone(),
                    vec![default.clone().into(), flip.into()],
                ));
                continue;
            }
            None => return Some(saved_only()),
        };
        let mut tested: Vec<(BinaryOperator, Literal)> = tested(plan, fused, &input.input);
        if saved_alone && !tested.contains(&(BinaryOperator::Eq, default.clone())) {
            tested.push((BinaryOperator::Eq, default.clone()));
        }
        let mut values = if let Some(values) = finite_values(domain, *value_type) {
            values
        } else {
            if tested.is_empty() {
                return Some(saved_only());
            }
            let constants: Vec<Literal> = tested.iter().map(|(_, c)| c.clone()).collect();
            atoms.insert(input.input.clone(), tested);
            witnesses(&constants, *value_type, domain)
        };
        if !values.contains(default) {
            values.insert(0, default.clone());
        }
        selecting.push((
            input.input.clone(),
            values.into_iter().map(InputValue::from).collect(),
        ));
    }
    let count = selecting
        .iter()
        .try_fold(classes.len() + 2, |n, (_, v)| n.checked_mul(v.len().max(1)));
    if count.is_none_or(|n| n > MAX_STATES) {
        return Some(saved_only());
    }
    // Each distinct outcome, the saved state's first, with its cases.
    let mut entries: Vec<(Option<FusedVariant>, Vec<Vec<InputTest>>)> = Vec::new();
    let mut states = product(&base, &selecting);
    if let Some(i) = states.iter().position(|s| *s == base) {
        let saved = states.remove(i);
        states.insert(0, saved);
    }
    // A state reads one clock: `clock:TODAY` the date of `clock:NOW`.
    states.retain(template::one_clock);
    // Each with no selection, then with each action's selection alone (its inputs set alike).
    // Several at once are unfused ([`selections_changed`]): the last variant's.
    let flip = |state: &State, class: &[String]| {
        let mut selected = state.clone();
        for id in class {
            if let Some(value) = flipped(plan, id) {
                selected.insert(id.clone(), value);
            }
        }
        selected
    };
    let states: Vec<State> = states
        .into_iter()
        .flat_map(|state| {
            let mut out = vec![state.clone()];
            out.extend(classes.iter().map(|class| flip(&state, class)));
            out
        })
        .collect();
    for state in states {
        let outcome = if state == base {
            Some(saved_variant(Vec::new()))
        } else {
            match in_state(entered, names, rules, plan, designs, fused, &state) {
                Ok(Some(q)) => dax::query_template_with(&q.query, options.deviation)
                    .ok()
                    .and_then(|(template, _)| without_kept_actions(template, &classes, &state))
                    .map(|template| FusedVariant::Fused {
                        when: Vec::new(),
                        template,
                        result: q.query.result,
                        members: q.members,
                    }),
                Ok(None) => None,
                Err(_) => return Some(saved_only()),
            }
        };
        let mut case = case_of(&state, &selecting, &atoms);
        case.extend(kept(&classes, &state));
        if entries
            .iter()
            .any(|(o, cases)| *o != outcome && cases.contains(&case))
        {
            return Some(saved_only());
        }
        match entries.iter().position(|(o, _)| *o == outcome) {
            Some(i) => {
                if !entries[i].1.contains(&case) {
                    entries[i].1.push(case);
                }
            }
            None => entries.push((outcome, vec![case])),
        }
    }
    // Above the bound, only the saved state's variant is fused.
    let mut fused_count = 0;
    let mut demoted = Vec::new();
    for (outcome, _) in &mut entries {
        if outcome.is_some() {
            fused_count += 1;
            if fused_count > MAX_VARIANTS {
                demoted.extend(outcome.take());
            }
        }
    }
    let many = entries.len() > 1 || !classes.is_empty();
    let mut variants = Vec::new();
    let mut unfused: Vec<Vec<InputTest>> = Vec::new();
    for (outcome, cases) in entries {
        match outcome {
            Some(FusedVariant::Fused {
                template,
                result,
                members,
                ..
            }) => {
                let when = if many {
                    merge(cases, &selecting)
                        .into_iter()
                        .map(|tests| VariantCase { tests })
                        .collect()
                } else {
                    Vec::new()
                };
                variants.push(FusedVariant::Fused {
                    when,
                    template,
                    result,
                    members,
                });
            }
            Some(FusedVariant::Unfused { .. }) | None => unfused.extend(cases),
        }
    }
    if !classes.is_empty() {
        // Selections of several actions at once: unfused, as the planner leaves them.
        variants.push(FusedVariant::Unfused { when: Vec::new() });
    } else if !unfused.is_empty() {
        variants.push(FusedVariant::Unfused {
            when: merge(unfused, &selecting)
                .into_iter()
                .map(|tests| VariantCase { tests })
                .collect(),
        });
    }
    Some((
        FusedModule {
            status: status(&variants),
            inputs,
            variants,
        },
        Bounds {
            saved_only: None,
            demoted,
            classes,
        },
    ))
}

/// The action inputs among `inputs`, each with the partners one selection sets alike
/// ([`template::selection_partners`]): one class per action, its ids sorted.
fn action_classes(plan: &DataPlan, inputs: &[ModuleInput]) -> Vec<Vec<String>> {
    let mut classes: Vec<Vec<String>> = Vec::new();
    for i in inputs {
        let is_action = matches!(
            template::input(&plan.inputs, &i.input),
            Some(PlanInput::Filter {
                source: FilterSource::Action { .. },
                ..
            })
        );
        if !is_action || classes.iter().flatten().any(|id| *id == i.input) {
            continue;
        }
        let mut class: Vec<String> = template::selection_partners(&plan.inputs, &i.input)
            .into_iter()
            .filter(|p| inputs.iter().any(|m| m.input == *p))
            .map(str::to_owned)
            .collect();
        class.push(i.input.clone());
        class.sort();
        classes.push(class);
    }
    classes
}

/// How many actions of the group's member inputs `state` sets on the other side of their saved
/// state (an input that keeps every row where it saved a selection, or the reverse). The group
/// fuses under at most one: its module enumerates each action's selection alone, and states of
/// several at once are unfused on both sides of its contract.
fn selections_changed(plan: &DataPlan, fused: &FusedQuery, state: &State) -> usize {
    let Some(inputs) = member_inputs(plan, fused) else {
        return 0;
    };
    let keeps_all = |value: Option<&InputValue>| match value {
        Some(InputValue::Filter(p)) => Some(dax::normalised(p).is_ok_and(|p| dax::keeps_all(&p))),
        _ => None,
    };
    action_classes(plan, &inputs)
        .iter()
        .filter(|class| {
            class.iter().any(|id| {
                let saved = match template::input(&plan.inputs, id) {
                    Some(PlanInput::Filter { default, .. }) => Some(dax::keeps_all(default)),
                    _ => None,
                };
                let now = keeps_all(state.get(id));
                now.is_some() && saved.is_some() && now != saved
            })
        })
        .count()
}

/// The other side of an action input's saved state: a selection when it saved none (one
/// that holds no null, which a member's module leaves unserved: [`unfused_at_nulls`]), none
/// when it saved one.
fn flipped(plan: &DataPlan, id: &str) -> Option<InputValue> {
    let Some(PlanInput::Filter { default, .. }) = template::input(&plan.inputs, id) else {
        return None;
    };
    Some(
        if dax::keeps_all(default) {
            FilterPredicate::Empty
        } else {
            FilterPredicate::All
        }
        .into(),
    )
}

/// Whether each action input of `classes` keeps every row in `state`.
fn kept(classes: &[Vec<String>], state: &State) -> Vec<InputTest> {
    classes
        .iter()
        .flatten()
        .filter_map(|id| match state.get(id) {
            Some(InputValue::Filter(p)) => Some(InputTest::KeepsAll {
                input: id.clone(),
                outcome: dax::normalised(p).is_ok_and(|p| dax::keeps_all(&p)),
            }),
            _ => None,
        })
        .collect()
}

/// `template` without the groups of the action inputs of `classes` that keep every row in
/// `state`: they are not written there, and a variant whose cases test that they keep every
/// row reads the same text whatever decides their columns. `template` as it is when there
/// are none.
fn without_kept_actions(
    template: QueryTemplate,
    classes: &[Vec<String>],
    state: &State,
) -> Option<QueryTemplate> {
    if classes.is_empty() {
        return Some(template);
    }
    let fixed: State = classes
        .iter()
        .flatten()
        .filter_map(|id| match state.get(id) {
            Some(v @ InputValue::Filter(p))
                if dax::normalised(p).is_ok_and(|p| dax::keeps_all(&p)) =>
            {
                Some((id.clone(), v.clone()))
            }
            _ => None,
        })
        .collect();
    template::specialise_template(&template, &fixed).ok()
}

/// `module` unfused in every state where a selection holds a null (`hasNull`, an action input
/// a member's module tests): the member's module leaves such a state unserved, and every member
/// of the group reads that action's inputs alike (rule F3, [`template::selection_partners`]),
/// so no two members are served there ([`in_state`]). Each fused case also tests that no
/// such input holds a null.
fn unfused_at_nulls(plan: &DataPlan, fused: &FusedQuery, mut module: FusedModule) -> FusedModule {
    let mut tested: Vec<String> = Vec::new();
    for (_, m) in members(plan, fused) {
        for test in m
            .variants
            .iter()
            .flat_map(rfm_ir::plan::QueryVariant::when)
            .flat_map(|c| &c.tests)
        {
            if let InputTest::HasNull { input, .. } = test
                && !tested.contains(input)
            {
                tested.push(input.clone());
            }
        }
    }
    if tested.is_empty() {
        return module;
    }
    let none: Vec<InputTest> = tested
        .iter()
        .map(|input| InputTest::HasNull {
            input: input.clone(),
            outcome: false,
        })
        .collect();
    for variant in &mut module.variants {
        if let FusedVariant::Fused { when, .. } = variant {
            if when.is_empty() {
                when.push(VariantCase {
                    tests: none.clone(),
                });
            } else {
                for case in when.iter_mut() {
                    case.tests.extend(none.iter().cloned());
                }
            }
        }
    }
    let nulls = tested.into_iter().map(|input| VariantCase {
        tests: vec![InputTest::HasNull {
            input,
            outcome: true,
        }],
    });
    match module.variants.last_mut() {
        Some(FusedVariant::Unfused { when }) if when.is_empty() => {}
        Some(FusedVariant::Unfused { when }) => when.extend(nulls),
        _ => module.variants.push(FusedVariant::Unfused {
            when: nulls.collect(),
        }),
    }
    module.status = status(&module.variants);
    module
}

/// Whether every variant fuses every member of the first.
fn status(variants: &[FusedVariant]) -> FusedStatus {
    let first = variants.iter().find_map(|v| match v {
        FusedVariant::Fused { members, .. } => Some(members),
        FusedVariant::Unfused { .. } => None,
    });
    let always = variants.iter().all(|v| match v {
        FusedVariant::Fused { members, .. } => first.is_some_and(|f| {
            f.len() == members.len()
                && f.iter()
                    .zip(members)
                    .all(|(a, b)| a.worksheet == b.worksheet)
        }),
        FusedVariant::Unfused { .. } => false,
    });
    if always {
        FusedStatus::Always
    } else {
        FusedStatus::Partial
    }
}

/// `module` without `worksheet`: a fused variant left with fewer than two members is unfused.
pub(super) fn unfuse(module: &mut FusedModule, worksheet: &rfm_ir::NodeId) {
    for variant in &mut module.variants {
        if let FusedVariant::Fused { when, members, .. } = variant {
            members.retain(|m| &m.worksheet != worksheet);
            if members.len() < 2 {
                *variant = FusedVariant::Unfused {
                    when: std::mem::take(when),
                };
            }
        }
    }
    module.status = status(&module.variants);
}

/// Each member's plan and module, in the group's order.
fn members<'p>(
    plan: &'p DataPlan,
    fused: &FusedQuery,
) -> Vec<(&'p rfm_ir::plan::WorksheetPlan, &'p QueryModule)> {
    fused
        .members
        .iter()
        .filter_map(|m| {
            let sheet = plan
                .worksheets
                .iter()
                .find(|w| w.worksheet == m.worksheet)?;
            Some((sheet, sheet.module.as_ref()?))
        })
        .collect()
}

/// The inputs of the members' modules, each with its strongest effect, sorted; `None` when a
/// member has no module.
fn member_inputs(plan: &DataPlan, fused: &FusedQuery) -> Option<Vec<ModuleInput>> {
    let members = members(plan, fused);
    if members.len() != fused.members.len() {
        return None;
    }
    let mut out: BTreeMap<String, rfm_ir::plan::ParameterEffectKind> = BTreeMap::new();
    for input in members.iter().flat_map(|(_, m)| &m.inputs) {
        let effect = out.entry(input.input.clone()).or_insert(input.effect);
        *effect = (*effect).max(input.effect);
    }
    Some(
        out.into_iter()
            .map(|(input, effect)| ModuleInput { input, effect })
            .collect(),
    )
}

/// Each input at its saved value.
fn saved_state(plan: &DataPlan, inputs: &[ModuleInput]) -> State {
    inputs
        .iter()
        .filter_map(|i| {
            let value: InputValue = match template::input(&plan.inputs, &i.input)? {
                PlanInput::Parameter { default, .. } | PlanInput::Clock { default, .. } => {
                    default.clone().into()
                }
                PlanInput::Filter { default, .. } => default.clone().into(),
            };
            Some((i.input.clone(), value))
        })
        .collect()
}

/// The comparisons of `input` the members' variants test, in the order met.
fn tested(plan: &DataPlan, fused: &FusedQuery, input: &str) -> Vec<(BinaryOperator, Literal)> {
    let mut out: Vec<(BinaryOperator, Literal)> = Vec::new();
    for (_, module) in members(plan, fused) {
        for test in module
            .variants
            .iter()
            .flat_map(rfm_ir::plan::QueryVariant::when)
            .flat_map(|c| &c.tests)
        {
            if let InputTest::Compare {
                input: i,
                op,
                value,
                ..
            } = test
                && i == input
                && !out.contains(&(*op, value.clone()))
            {
                out.push((*op, value.clone()));
            }
        }
    }
    out
}

/// The tests `state` passes: per selecting input, its value, or the outcome of each tested
/// comparison of an open one.
fn case_of(
    state: &State,
    selecting: &Selecting,
    atoms: &BTreeMap<String, Vec<(BinaryOperator, Literal)>>,
) -> Vec<InputTest> {
    selecting
        .iter()
        .flat_map(|(id, _)| {
            let value = match state.get(id) {
                Some(InputValue::Filter(p)) => {
                    let p = dax::normalised(p).unwrap_or_else(|_| p.clone());
                    return vec![InputTest::KeepsAll {
                        input: id.clone(),
                        outcome: dax::keeps_all(&p),
                    }];
                }
                Some(InputValue::Value(l)) => l.clone(),
                None => Literal::Null,
            };
            match atoms.get(id) {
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

/// The group's query in `state` (every member input given a value): the members served, fused
/// by the saved state's rules, or `None` (unfused).
fn in_state(
    entered: &template::Entered<'_>,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    designs: &Designs,
    fused: &FusedQuery,
    state: &State,
) -> Result<Option<FusedQuery>, String> {
    let (_, experiments) = rules;
    if selections_changed(plan, fused, state) > 1 {
        return Ok(None);
    }
    let entered = entered.get(state);
    let (in_state, options) = entered.as_ref().as_ref().map_err(Clone::clone)?;
    let mut served = Vec::new();
    for (sheet, module) in members(plan, fused) {
        let Some(ws) = in_state.worksheets.iter().find(|w| w.id == sheet.worksheet) else {
            continue;
        };
        let planned = plan_worksheet(in_state, names, options, experiments, ws, designs).plan;
        let text = planned
            .query
            .as_ref()
            .and_then(|q| dax::query_with(q, options.deviation).ok());
        let rendered = template::render(&plan.inputs, module, state).map_err(|e| e.to_string())?;
        if let (Some(text), Rendering::Query(rendered)) = (text, rendered)
            && text == rendered
        {
            served.push(planned);
        }
    }
    let plans: Vec<&rfm_ir::plan::WorksheetPlan> = served.iter().collect();
    Ok(
        fusion::group(in_state, &fused.dashboard, &plans, designs, options).map(|mut q| {
            q.name.clone_from(&fused.name);
            q
        }),
    )
}
