//! Scenarios as semantic-model edits: the dashboard state after a scenario's steps, expressed as
//! the worksheet filters Tableau would hold, so that the planner plans the same view Tableau
//! showed when the oracle captured the scenario.
//!
//! A filter step names a worksheet and a field as Tableau names it: the caption for a field as it
//! is, `SUM(caption)`, `AVG(caption)`, `YEAR(caption)` and so on for an aggregation or a date
//! part, or the instance name (`[avg:Amount:qk]`). When it names a filter the worksheet has, the
//! step changes that filter where it is: same field instance, stage, context flag and drivers,
//! with the scenario's state. A worksheet filter with a `filter-group` is one filter shared by
//! every worksheet holding the same group on the same instance, so the step changes it on all of
//! them, as Tableau does.
//!
//! Supported steps:
//!
//! - activating a sheet: no effect on data;
//! - a categorical filter (replacing the values, keeping or excluding them, or selecting all):
//!   on a member list or member range the worksheet has, its new state; otherwise a new filter on
//!   a column of the data source, on the named worksheet only, which replaces the worksheet's own
//!   filters on the column;
//! - a categorical filter on Measure Names ([`apply_capture_with`] and [`apply_inputs_with`]
//!   only, which have the workbook): the step's values are labels of the list the control
//!   offers, which the workbook gives; replacing, adding, removing or selecting all of them
//!   changes the measures the worksheet's own filter on Measure Names ticks. A state that ticks
//!   no measure is admitted, the filter keeping no member (the planner plans such a worksheet
//!   as showing nothing, as Tableau does); a state that ticks measures is refused until the
//!   control's query form is built, as are a filter shared with another worksheet and a step
//!   that excludes;
//! - a range filter, on a range (a dimension's or an aggregate's) the worksheet has: both bounds
//!   are required, because what Tableau does with an omitted bound is not established; the null
//!   option `nonNullValues` keeps the range without null, `allValues` keeps null too (Tableau's
//!   "include null values"), `nullValues` only null, and no option keeps the filter's own;
//! - a relative-date filter, on a relative date range the worksheet has: its period (years to
//!   days), its range and its anchor, nulls kept as the filter keeps them; a filter anchored at
//!   a date of its own is refused under a step that gives no anchor;
//! - setting a parameter: its value in the state planned, after checking that its domain admits
//!   the value;
//! - clearing a filter: the filter is removed, on every worksheet sharing it;
//! - clearing a worksheet's held selection: its on-select filter actions take their clearing
//!   states except on released targets. An action can keep the last selection. Clearing an
//!   unselected worksheet changes nothing. No parameter action's clearing option is applied;
//! - selecting marks on a worksheet: the marks are the ones the
//!   capture reports selected on it after the scenario's steps, read at the worksheet's last
//!   surviving selection step. In [`apply_capture`], even a superseded selection can
//!   clear its co-sources or release another filter action on a target where both write
//!   the same field. A source released on all its targets loses its selection. A recorded
//!   click selecting a mark can also be replayed unless superseded or it runs a hover
//!   filter or parameter action. Each on-select filter action of the worksheet filters
//!   each target to the marks' tuples of its fields (`FilterKind::Tuples`): the mapped fields,
//!   or, for an action on all fields, the marks' dimensions (`none:` instances or bare
//!   dimensions in the worksheet grain, not measures or Measure Names; a date part or
//!   truncation filters the target's instance of the same derivation, rule A5), each distinct
//!   tuple once. The tuple replaces the filter the action sets on the target, or is a new
//!   filter of the target when the workbook saved none. A dashboard target does not filter
//!   the source worksheet. On a target whose filter the tuple rewrites (it holds no input of
//!   the action), the selection also releases, as the inputs do, each filter of the target
//!   that only other on-select filter actions of other sources set, on a field the selection
//!   filters: the filter is removed, so the target keeps every value of it (not under the
//!   deviation `filters-accumulate`; a stale filter and a plan input are kept). No co-source
//!   is cleared on this path beyond the action's own filter.
//!   Each on-select parameter action of the worksheet sets its parameter to the selected marks'
//!   values of its source field combined by its aggregation (`attr`: the one value they share;
//!   `sum`, `min`, `max`, `count` of the non-null numbers); the value is checked against the
//!   parameter's domain, and, after the steps, against the value the capture reports, so that
//!   every planned capture proves the rule. An action whose source field the marks do not carry
//!   (on no shelf and no marks-card channel of the worksheet) sets nothing. Tableau can drop the
//!   selection once a parameter action has taken it, so the capture may report none: then an
//!   `attr` action on the step's own field takes its one value only for a string field given a
//!   string or a numeric field given a number. Other actions are refused. Two actions setting
//!   one parameter are refused (their order is not established), as is a selection that a later
//!   step clears on a worksheet with parameter actions
//!   (whether Tableau still holds it then is not established). A selection or clearing whose
//!   actions are all parameter actions (or change no data) changes the worksheets only through
//!   parameters.
//! - a selection a parameter action took ([`apply_capture`] only): when the capture records
//!   that the worksheet's last selection step (by value or by click) held no mark and changed
//!   parameters, and the state holds no mark on the worksheet, the step selects nothing and
//!   sets each changed parameter to the value the capture reports, after checking that an
//!   on-select parameter action of the worksheet sets it and that no later step does. No
//!   filter action applies (no mark is held). The evidence is three scenarios on one sample
//!   workbook (one selection by value, two clicks); there a selection by value changed one of
//!   the map's two parameters and a click both, so each is judged on what its own capture
//!   reports.
//!
//! Every other step is a typed refusal, and so are a filter on a calculated field, a range step
//! on a filter that is not a range, a categorical step on a range, a mark selection without the
//! captured selection, on a date part the source worksheet has no instance of, or on a target
//! that does not use the field's data source: a scenario that cannot be expressed is not gated.
//!
//! With the inputs of the saved state's plan ([`apply_inputs`]), a filter step on the filters of
//! a filter input (a control's) sets the input's state instead of rewriting them: what the step
//! keeps, as a predicate of the input's shape. The scenario's model is then the model of its
//! other steps with every input's state written by [`rfm_plan::template::in_state`]'s route
//! ([`rfm_plan::template::with_filters`]), so that the state is the one source of both the plan
//! made under the scenario and a module rendered for it. A step whose state is not one of the
//! input's shape rewrites the filters as before, and the filters are no longer the input's.
//!
//! Likewise a selection on a worksheet whose on-select filter action sets an action input on a
//! target (`action:<filter id>`: one action, one filter) sets that input's state to the selected
//! marks' tuples of the action's fields (members for one field), and clearing the selection sets
//! the state the action's clearing option keeps: whoever sets the state applies the clearing
//! rule, and the module reads only the predicate. A target whose filter is not an input, or a
//! selection whose fields are not the action's, is rewritten as above.

use rfm_ir::NodeId;
use rfm_ir::oracle::{
    DEFAULT_SCENARIO_ID, DatePeriod, DateRange, EffectiveState, FilterUpdateMode, NativeValue,
    OracleCapture, RangeNullOption, ScenarioCapture, SelectionMode, SelectionState, Step,
};
use rfm_ir::plan::{ActionPlan, FilterPredicate, FilterSource, Literal, PlanInput};
use rfm_ir::semantic::{
    ACTION_FILTER, ActionClearing, ActionInfo, ActionType, ColumnInstance, DatePart, FIELD,
    FieldKind, FieldLevel, FilterDrivers, FilterInfo, FilterKind, FilterScope, INSTANCE,
    InstanceDerivation, MeasureDomain, MemberMode, Place, ResolvedField, SCENARIO_FILTER,
    SemanticModel, Stage, ViewRole,
};
use rfm_ir::workbook::reference::unescape_member;
use rfm_ir::workbook::{Activation, DataType, FieldRef, ParamDomainType, Workbook};
use rfm_plan::template::{MeasureNamesState, State, measure_names_state};
use rfm_plan::{Deviation, Driver, measure_names_driver};
use std::collections::{BTreeMap, BTreeSet};

mod replay;
#[cfg(test)]
mod replay_tests;

/// Why a scenario cannot be expressed as worksheet filters.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("step {step} ({op}): {reason}")]
#[non_exhaustive]
pub struct ScenarioError {
    /// The index of the step.
    pub step: usize,
    /// The step's operation.
    pub op: &'static str,
    /// Why.
    pub reason: String,
}

/// The semantic model as it stands after the steps of a scenario.
///
/// # Errors
///
/// [`ScenarioError`] for a step that is not supported or does not name a worksheet and a column
/// of one of its data sources.
pub fn apply(
    model: &SemanticModel,
    scenario: &str,
    steps: &[Step],
) -> Result<SemanticModel, ScenarioError> {
    apply_captured(model, scenario, steps, None, None)
}

/// The semantic model as it stands after the steps of a scenario, with the marks the capture
/// reports selected (`state`) for its selection steps. `deviation` is the planner's deviation.
///
/// # Errors
///
/// [`ScenarioError`] for a step that is not supported or does not name a worksheet and a column
/// of one of its data sources, and for a selection step without `state`.
pub fn apply_captured(
    model: &SemanticModel,
    scenario: &str,
    steps: &[Step],
    state: Option<&EffectiveState>,
    deviation: Option<Deviation>,
) -> Result<SemanticModel, ScenarioError> {
    apply_inputs(model, &[], scenario, steps, state, deviation).map(|a| a.model)
}

/// A scenario as the states it sets for the plan's filter inputs and the model it leaves.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Applied {
    /// The semantic model after the steps, every filter input's state written on its filters.
    pub model: SemanticModel,
    /// Each filter input a step set, by id, with its state (normalised).
    pub state: State,
    /// The index and operation of the last step that changed each filter input.
    pub set_by: BTreeMap<String, (usize, &'static str)>,
    /// The indices of the steps that change what a worksheet computes other than through a
    /// parameter or a filter input's state: a module has no input for them.
    pub rewritten: Vec<usize>,
    /// For each rewritten filter step or mark selection, by step index, the worksheets whose
    /// filters it rewrote (a filter that is not a filter input's, or an action target whose
    /// filter is not an action input). A rewritten step that is not here may change any
    /// worksheet.
    pub rewritten_targets: BTreeMap<usize, Vec<NodeId>>,
}

impl Applied {
    /// The first rewritten step that changes a worksheet `shown` holds: one whose rewritten
    /// worksheets include such a worksheet, or that does not name the worksheets it rewrote.
    /// A step that rewrites only worksheets nothing shows changes nothing shown.
    #[must_use]
    pub fn first_rewrite_of(&self, shown: impl Fn(&NodeId) -> bool) -> Option<usize> {
        self.rewritten.iter().copied().find(|i| {
            self.rewritten_targets
                .get(i)
                .is_none_or(|targets| targets.iter().any(&shown))
        })
    }
}

/// As [`apply_captured`], with `inputs` the inputs of the saved state's plan: a filter step on
/// the filters of one of its filter inputs sets the input's state (see the module's
/// documentation).
///
/// # Errors
///
/// As [`apply_captured`]; when an input's state cannot be written on its filters.
pub fn apply_inputs(
    model: &SemanticModel,
    inputs: &[PlanInput],
    scenario: &str,
    steps: &[Step],
    state: Option<&EffectiveState>,
    deviation: Option<Deviation>,
) -> Result<Applied, ScenarioError> {
    apply_steps(model, inputs, scenario, steps, state, None, deviation, None)
}

/// As [`apply_inputs`], with the workbook the model was resolved from, which a step on Measure
/// Names needs (see the module's documentation).
///
/// # Errors
///
/// As [`apply_inputs`].
pub fn apply_inputs_with(
    model: &SemanticModel,
    workbook: &Workbook,
    inputs: &[PlanInput],
    scenario: &str,
    steps: &[Step],
    state: Option<&EffectiveState>,
    deviation: Option<Deviation>,
) -> Result<Applied, ScenarioError> {
    apply_steps(
        model,
        inputs,
        scenario,
        steps,
        state,
        None,
        deviation,
        Some(workbook),
    )
}

/// The saved action records and sibling scenarios needed to replay a captured selection.
#[derive(Clone, Copy, Debug)]
pub struct CaptureContext<'a> {
    capture: Option<&'a OracleCapture>,
    actions: &'a [ActionPlan],
}

impl<'a> CaptureContext<'a> {
    /// Use the saved plan's `actions` and the enclosing `capture`.
    #[must_use]
    pub const fn new(capture: Option<&'a OracleCapture>, actions: &'a [ActionPlan]) -> Self {
        Self { capture, actions }
    }

    /// Without an enclosing capture or saved actions, use the pre-existing replay rules.
    #[must_use]
    pub const fn none() -> Self {
        Self::new(None, &[])
    }

    fn default_scenario(&self) -> Option<&'a ScenarioCapture> {
        self.capture?
            .scenario(DEFAULT_SCENARIO_ID)
            .filter(|s| s.steps.is_empty())
    }

    /// A failed selection read counts as held. With no default, all holders are unknown,
    /// so clearing any worksheet can apply its filter actions.
    fn default_selection_holders(&self) -> Option<BTreeSet<&'a str>> {
        Some(
            self.default_scenario()?
                .state
                .selections
                .iter()
                .filter(|s| s.failure.is_some() || s.tables.iter().any(|t| !t.rows.is_empty()))
                .map(|s| s.worksheet.as_str())
                .collect(),
        )
    }

    fn prefix(&self, scenario: &ScenarioCapture, index: usize) -> Option<&'a ScenarioCapture> {
        let steps = scenario.steps.get(..=index)?;
        self.capture?
            .scenarios
            .iter()
            .find(|other| other.id != scenario.id && other.steps == steps)
    }
}

/// As [`apply_inputs`], for a captured scenario: its steps under the state it reports, with
/// what the capture records each selection step did ([`ScenarioCapture::taken_by_parameters`]).
/// `context` supplies the selections in the captured default, evidence from exact prefixes,
/// and the saved action records for interaction between filter actions.
///
/// # Errors
///
/// As [`apply_inputs`].
pub fn apply_capture(
    model: &SemanticModel,
    inputs: &[PlanInput],
    capture: &ScenarioCapture,
    context: &CaptureContext<'_>,
    deviation: Option<Deviation>,
) -> Result<Applied, ScenarioError> {
    apply_steps(
        model,
        inputs,
        &capture.id,
        &capture.steps,
        Some(&capture.state),
        Some(Captured {
            scenario: capture,
            context: *context,
        }),
        deviation,
        None,
    )
}

/// As [`apply_capture`], with the workbook the model was resolved from, which a step on Measure
/// Names needs (see the module's documentation).
///
/// # Errors
///
/// As [`apply_capture`].
pub fn apply_capture_with(
    model: &SemanticModel,
    workbook: &Workbook,
    inputs: &[PlanInput],
    capture: &ScenarioCapture,
    context: &CaptureContext<'_>,
    deviation: Option<Deviation>,
) -> Result<Applied, ScenarioError> {
    apply_steps(
        model,
        inputs,
        &capture.id,
        &capture.steps,
        Some(&capture.state),
        Some(Captured {
            scenario: capture,
            context: *context,
        }),
        deviation,
        Some(workbook),
    )
}

struct Captured<'a> {
    scenario: &'a ScenarioCapture,
    context: CaptureContext<'a>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "every public entry point's arguments, each optional"
)]
fn apply_steps(
    model: &SemanticModel,
    inputs: &[PlanInput],
    scenario: &str,
    steps: &[Step],
    state: Option<&EffectiveState>,
    captured: Option<Captured<'_>>,
    deviation: Option<Deviation>,
    workbook: Option<&Workbook>,
) -> Result<Applied, ScenarioError> {
    let (capture, context) = captured.map_or((None, CaptureContext::none()), |c| {
        (Some(c.scenario), c.context)
    });
    let initially_selected = context.default_selection_holders();
    let replay_context =
        (context.capture.is_some() || !context.actions.is_empty()).then_some(&context);
    let mut interactions = match (capture, replay_context) {
        (Some(capture), Some(context)) if !steps.is_empty() => replay::analyze(
            model,
            capture,
            context,
            initially_selected.as_ref(),
            deviation,
        )?,
        _ => Vec::new(),
    }
    .into_iter();
    let mut model = rfm_plan::with_action_filters(model).into_owned();
    let mut inputs_state = State::new();
    let mut rewritten = Vec::new();
    let mut rewritten_targets = BTreeMap::new();
    let mut set_by = BTreeMap::new();
    let mut by_action = BTreeMap::new();
    let mut selections = BTreeMap::new();
    for (index, step) in steps.iter().enumerate() {
        let fail = |reason: String| ScenarioError {
            step: index,
            op: step.op(),
            reason,
        };
        let mut interaction = interactions.next().unwrap_or_default();
        let mut rewrites = interaction.sets_cleared;
        let before = inputs_state.clone();
        inputs_state.append(&mut interaction.clearings);
        inputs_state.append(&mut interaction.releases);
        match step {
            Step::ApplyCategoricalFilter {
                worksheet,
                field,
                values,
                mode,
                exclude,
            } if is_measure_names(field) => {
                let update = MeasureNamesUpdate {
                    worksheet,
                    values,
                    mode: *mode,
                    exclude: *exclude,
                };
                if let Some(target) =
                    measure_names_step(&mut model, workbook, inputs, &mut inputs_state, update)
                        .map_err(&fail)?
                {
                    rewritten_targets.insert(index, vec![target]);
                    rewrites = true;
                }
            }
            Step::ApplyCategoricalFilter {
                worksheet,
                field,
                values,
                mode,
                exclude,
            } => {
                let id = NodeId::root(SCENARIO_FILTER, scenario)
                    .child(SCENARIO_FILTER, &index.to_string());
                let shared = shared_filters(&model, worksheet, field).map_err(&fail)?;
                let numeric = match &shared {
                    Some(held) => numeric_filter(&model, held),
                    None => numeric_field(&model, worksheet, field),
                };
                let kind = if *mode == FilterUpdateMode::All {
                    None
                } else if *mode == FilterUpdateMode::Replace {
                    let members = values
                        .iter()
                        .map(|v| step_member(v, numeric))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(&fail)?;
                    Some(FilterKind::Members {
                        mode: if *exclude {
                            MemberMode::Exclude
                        } else {
                            MemberMode::Include
                        },
                        members,
                        ranges: Vec::new(),
                    })
                } else {
                    return Err(fail(format!("the update mode {mode:?} is not supported")));
                };
                if let Some(shared) = shared {
                    let existing = filter_kind(&model, &shared).map_err(&fail)?;
                    if !matches!(
                        existing,
                        FilterKind::Members { .. } | FilterKind::MemberRange { .. }
                    ) {
                        return Err(fail(format!(
                            "the filter on `{field}` is not categorical: {}",
                            kind_name(&existing)
                        )));
                    }
                    let kind = kind.unwrap_or(FilterKind::Members {
                        mode: MemberMode::All,
                        members: Vec::new(),
                        ranges: Vec::new(),
                    });
                    rewrites = set_held(
                        &mut model,
                        inputs,
                        deviation,
                        &shared,
                        &id,
                        Some(&kind),
                        &mut inputs_state,
                    );
                    if rewrites {
                        rewritten_targets.insert(index, held_worksheets(&model, &shared));
                    }
                } else {
                    let filter = kind.map(|kind| (id, kind));
                    let target = set_filter(&mut model, worksheet, field, filter).map_err(fail)?;
                    rewritten_targets.insert(index, vec![target]);
                    rewrites = true;
                }
            }
            Step::ApplyRangeFilter {
                worksheet,
                field,
                min,
                max,
                null_option,
            } => {
                let shared = shared_filters(&model, worksheet, field)
                    .map_err(&fail)?
                    .ok_or_else(|| fail(format!("`{worksheet}` has no filter on `{field}`")))?;
                let FilterKind::Range {
                    included_values, ..
                } = filter_kind(&model, &shared).map_err(&fail)?
                else {
                    return Err(fail(format!("the filter on `{field}` is not a range")));
                };
                let kind = range_kind(
                    min.as_ref(),
                    max.as_ref(),
                    *null_option,
                    included_values.as_deref(),
                )
                .map_err(&fail)?;
                let id = NodeId::root(SCENARIO_FILTER, scenario)
                    .child(SCENARIO_FILTER, &index.to_string());
                rewrites = set_held(
                    &mut model,
                    inputs,
                    deviation,
                    &shared,
                    &id,
                    Some(&kind),
                    &mut inputs_state,
                );
                if rewrites {
                    rewritten_targets.insert(index, held_worksheets(&model, &shared));
                }
            }
            Step::ClearFilter { worksheet, field } => {
                if let Some(shared) = shared_filters(&model, worksheet, field).map_err(&fail)? {
                    let id = NodeId::root(SCENARIO_FILTER, scenario)
                        .child(SCENARIO_FILTER, &index.to_string());
                    rewrites = set_held(
                        &mut model,
                        inputs,
                        deviation,
                        &shared,
                        &id,
                        None,
                        &mut inputs_state,
                    );
                    if rewrites {
                        rewritten_targets.insert(index, held_worksheets(&model, &shared));
                    }
                } else {
                    let target = set_filter(&mut model, worksheet, field, None).map_err(fail)?;
                    rewritten_targets.insert(index, vec![target]);
                    rewrites = true;
                }
            }
            Step::ClearSelection { worksheet } => {
                let prev = selections.insert(worksheet.as_str(), false);
                let held = interaction.explicit_clear.or(prev).unwrap_or_else(|| {
                    initially_selected
                        .as_ref()
                        .is_none_or(|names| names.contains(worksheet.as_str()))
                });
                if !held {
                    if !model.worksheets.iter().any(|w| w.name == *worksheet) {
                        return Err(fail(format!("there is no worksheet `{worksheet}`")));
                    }
                    continue;
                }
                let id = NodeId::root(SCENARIO_FILTER, scenario)
                    .child(SCENARIO_FILTER, &index.to_string());
                // Parameter-action clearing is not modelled. A later clearing of a selection
                // that sets a parameter is refused at the selection.
                rewrites = clear_selection(
                    &mut model,
                    inputs,
                    deviation,
                    worksheet,
                    &id,
                    &interaction.leave_released,
                    &mut inputs_state,
                )
                .map_err(&fail)?
                    || selection_changes_sets(&model, worksheet);
            }
            Step::SetParameter { name, value } => {
                set_parameter(&mut model, name, value, &mut by_action).map_err(fail)?;
            }
            Step::SelectMarks { worksheet, .. } | Step::SelectByClick { worksheet, .. } => {
                let clicked = matches!(step, Step::SelectByClick { .. });
                let taken = capture.and_then(|c| c.taken_by_parameters(index));
                let next =
                    replay::next_on(steps, index, worksheet, clicked || replay_context.is_some());
                if clicked
                    && (next.is_some()
                        || (replay_context.is_none() && (taken.is_none() || state.is_none())))
                {
                    return Err(fail(replay::click_not_modelled(worksheet)));
                }
                if let Some(next) = next {
                    // A later selection on the worksheet sets every parameter its actions set.
                    // What a later clearing leaves is not established: Tableau can drop a
                    // selection once a parameter action has taken it, and then clearing
                    // assigns nothing (a capture shows it); the capture reports only the end.
                    if matches!(next, Step::ClearSelection { .. })
                        && !parameter_actions(&model, worksheet)
                            .map_err(&fail)?
                            .is_empty()
                    {
                        return Err(fail(format!(
                            "a later step clears this selection on `{worksheet}`, whose \
                             parameter actions it sets; whether Tableau still holds the \
                             selection then, and so applies their clearing, is not established"
                        )));
                    }
                } else if !interaction.skip_marks {
                    let state = interaction.prefix.or(state).ok_or_else(|| {
                        fail(
                            "a mark selection is planned from the marks the capture reports \
                             selected, and there is no captured state"
                                .to_owned(),
                        )
                    })?;
                    // A parameter action took the selection and Tableau holds no mark: the step
                    // is known by what it changed.
                    if let Some(changed) = taken {
                        take_parameters(
                            &mut model,
                            worksheet,
                            changed,
                            state,
                            &steps[index + 1..],
                            &mut by_action,
                        )
                        .map_err(fail)?;
                        rewrites |= selection_changes_sets(&model, worksheet);
                    } else {
                        let id = NodeId::root(SCENARIO_FILTER, scenario)
                            .child(SCENARIO_FILTER, &index.to_string());
                        let targets = select_marks(
                            &mut model,
                            SelectionFilters {
                                inputs,
                                actions: replay_context.map(|context| context.actions),
                                deviation,
                            },
                            worksheet,
                            state,
                            &id,
                            &mut inputs_state,
                        )
                        .map_err(&fail)?;
                        let sets =
                            interaction.sets_cleared || selection_changes_sets(&model, worksheet);
                        rewrites |= !targets.is_empty() || sets;
                        if !targets.is_empty() && !sets {
                            rewritten_targets.insert(index, targets);
                        }
                        let selection = match step {
                            Step::SelectMarks {
                                field,
                                values,
                                mode,
                                ..
                            } => Some(StepSelection {
                                field,
                                values,
                                mode: *mode,
                            }),
                            _ => None,
                        };
                        by_action.extend(
                            select_parameters(&mut model, worksheet, state, selection.as_ref())
                                .map_err(fail)?,
                        );
                    }
                }
                selections.insert(worksheet.as_str(), taken.is_none());
            }
            // Activating a sheet changes what is shown, not what any worksheet computes.
            Step::ActivateSheet { .. } => {}
            // Nothing here presses a button of the app, so the state cannot be claimed.
            Step::PressButton { .. } => {
                return Err(fail(
                    "a button's press is for captures only: a replay cannot make it".to_owned(),
                ));
            }
            Step::ApplyRelativeDateFilter {
                worksheet,
                field,
                period,
                range,
                range_n,
                anchor_date,
            } => {
                let shared = shared_filters(&model, worksheet, field)
                    .map_err(&fail)?
                    .ok_or_else(|| {
                        fail(format!(
                            "`{worksheet}` has no filter of its own on `{field}` (a data-source \
                             filter, or none)"
                        ))
                    })?;
                let existing = filter_kind(&model, &shared).map_err(&fail)?;
                let kind =
                    relative_date_kind(*period, *range, *range_n, anchor_date.as_ref(), &existing)
                        .map_err(&fail)?;
                if deviation != Some(Deviation::RelativeDateStepIgnored) {
                    let id = NodeId::root(SCENARIO_FILTER, scenario)
                        .child(SCENARIO_FILTER, &index.to_string());
                    rewrites = set_held(
                        &mut model,
                        inputs,
                        deviation,
                        &shared,
                        &id,
                        Some(&kind),
                        &mut inputs_state,
                    );
                    if rewrites {
                        rewritten_targets.insert(index, held_worksheets(&model, &shared));
                    }
                }
            }
        }
        if rewrites {
            rewritten.push(index);
        }
        for (input, value) in &inputs_state {
            if before.get(input) != Some(value) {
                set_by.insert(input.clone(), (index, step.op()));
            }
        }
    }
    if let Some(state) = state {
        check_parameters(&model, &by_action, state).map_err(|reason| ScenarioError {
            step: steps.len().saturating_sub(1),
            op: "state",
            reason,
        })?;
    }
    for (input, value) in &inputs_state {
        let Some(predicate) = value.predicate() else {
            continue;
        };
        let (step, op) = set_by.get(input).copied().unwrap_or((0, "state"));
        let one = BTreeMap::from([(input.as_str(), predicate)]);
        rfm_plan::template::with_filters(&mut model, &one).map_err(|reason| ScenarioError {
            step,
            op,
            reason,
        })?;
    }
    Ok(Applied {
        model,
        state: inputs_state,
        set_by,
        rewritten,
        rewritten_targets,
    })
}

/// Sets what the held filters keep (`None`: every row) as the state of their filter input, when
/// they are the filters of one input of `inputs` and the state is one of its shape, and returns
/// false; otherwise replaces them ([`replace`]), dropping any state a step set for their input,
/// and returns true.
fn set_held(
    model: &mut SemanticModel,
    inputs: &[PlanInput],
    deviation: Option<Deviation>,
    held: &[Held],
    id: &NodeId,
    kind: Option<&FilterKind>,
    state: &mut State,
) -> bool {
    if let Some(input) = held_input(model, held) {
        let t = inputs.iter().find_map(|i| match i {
            PlanInput::Filter {
                id, value_types, ..
            } if *id == input => value_types.first().copied(),
            _ => None,
        });
        let first = held.first().and_then(|(_, f)| model.filter(f));
        let set = match (t, first, kind) {
            (Some(_), Some(_), None) => Some(FilterPredicate::All),
            (Some(t), Some(filter), Some(kind)) => {
                rfm_plan::template::kind_state(model, filter, kind, t, deviation).ok()
            }
            _ => None,
        };
        if let Some(predicate) = set {
            state.insert(input, predicate.into());
            return false;
        }
        state.remove(&input);
    }
    replace(model, held, id, kind);
    true
}

/// The filter input whose filters the held filters are, when they are one input's.
fn held_input(model: &SemanticModel, held: &[Held]) -> Option<String> {
    let mut ids = held.iter().map(|(_, f)| {
        model
            .filter(f)
            .and_then(|f| rfm_plan::template::filter_input_id(model, f))
    });
    let first = ids.next()??;
    ids.all(|id| id.as_deref() == Some(first.as_str()))
        .then_some(first)
}

/// The state of `inputs` (a data plan's) in each scenario of `capture`, in the capture's
/// order: the workbook's saved state after the scenario's steps ([`apply_capture`]), each
/// parameter and clock read as the planner reads it ([`rfm_plan::template::state`]), each filter
/// input at the state a step set for it or else its saved state. A scenario with a step that
/// changes what a worksheet `planned` holds computes other than through an input (a filter step
/// on filters that are no input's, or not of its shape; a mark selection on a target without an
/// action input, or one that changes sets; see [`Applied::first_rewrite_of`]), or whose steps
/// cannot be applied, has the reason instead: a worksheet without a planned query shows no rows
/// in the app, whatever the step does to it. What the app's fixtures and gate G3 set the app's
/// inputs to.
#[must_use]
pub fn input_states(
    model: &SemanticModel,
    inputs: &[PlanInput],
    actions: &[ActionPlan],
    capture: &OracleCapture,
    planned: impl Fn(&NodeId) -> bool,
) -> Vec<(String, Result<State, String>)> {
    let context = CaptureContext::new(Some(capture), actions);
    capture
        .scenarios
        .iter()
        .map(|scenario| {
            let state = apply_capture(model, inputs, scenario, &context, None)
            .map_err(|e| e.to_string())
            .and_then(|applied| {
                if let Some((index, step)) = applied
                    .first_rewrite_of(&planned)
                    .and_then(|i| Some((i, scenario.steps.get(i)?)))
                {
                    return Err(format!(
                        "step {index} ({}) changes what a worksheet computes other than through \
                         an input of the app's query modules",
                        step.op()
                    ));
                }
                let mut out = State::new();
                for input in inputs {
                    match input {
                        PlanInput::Filter { id, default, .. } => {
                            let value = applied
                                .state
                                .get(id)
                                .cloned()
                                .unwrap_or_else(|| default.clone().into());
                            out.insert(id.clone(), value);
                        }
                        other => out.extend(rfm_plan::template::state(
                            &applied.model,
                            std::slice::from_ref(other),
                        )?),
                    }
                }
                Ok(out)
            });
            (scenario.id.clone(), state)
        })
        .collect()
}

/// A member as Tableau writes it in a filter: strings quoted, numbers and booleans bare, dates
/// between `#`.
fn member(value: &NativeValue) -> Result<String, String> {
    match value {
        NativeValue::String(s) if !s.contains('"') => Ok(format!("\"{s}\"")),
        NativeValue::Number(n) => Ok(n.to_string()),
        NativeValue::Boolean(b) => Ok(b.to_string()),
        NativeValue::Date { date } => Ok(format!("#{date}#")),
        NativeValue::DateTime { date_time } => Ok(format!("#{}#", date_time.replace('T', " "))),
        other => Err(format!("the value {other:?} cannot be a filter member")),
    }
}

/// A step's value as a member of a filter whose members are numbers when `numeric`: the
/// harness passes values as text, so a number written as text is the number.
fn step_member(value: &NativeValue, numeric: bool) -> Result<String, String> {
    match value {
        NativeValue::String(s) if numeric && s.trim().parse::<f64>().is_ok() => {
            Ok(s.trim().to_owned())
        }
        other => member(other),
    }
}

/// Whether the members of the (first) filter `held` names are numbers: a discrete date part
/// other than month/day/year, or a numeric field as it is.
fn numeric_filter(model: &SemanticModel, held: &[Held]) -> bool {
    held.first()
        .and_then(|(_, id)| model.filter(id))
        .and_then(|f| f.field.instance.as_ref())
        .and_then(|id| model.instance(id))
        .is_some_and(|i| match &i.derivation {
            InstanceDerivation::DatePart { part } => *part != DatePart::Mdy,
            InstanceDerivation::None => i
                .field
                .as_ref()
                .and_then(|id| model.field(id))
                .is_some_and(|f| matches!(f.datatype, Some(DataType::Integer | DataType::Real))),
            _ => false,
        })
}

/// Whether the column a step names on a worksheet without a filter of its own on it is
/// numeric: the filter the step adds is on the column as it is.
fn numeric_field(model: &SemanticModel, worksheet: &str, caption: &str) -> bool {
    let Some(ws) = model.worksheets.iter().find(|w| w.name == worksheet) else {
        return false;
    };
    let candidates: Vec<_> = model
        .fields
        .iter()
        .filter(|f| ws.datasources.contains(&f.datasource))
        .filter(|f| match &f.caption {
            Some(c) => c == caption,
            None => rfm_ir::workbook::reference::unbracket(&f.name) == caption,
        })
        .collect();
    matches!(candidates.as_slice(), [f] if matches!(f.datatype, Some(DataType::Integer | DataType::Real)))
}

#[derive(Clone, Copy)]
enum ParameterOrigin {
    Native,
    ShownText,
}

impl ParameterOrigin {
    fn refusal_suffix(self) -> &'static str {
        match self {
            Self::Native => "",
            Self::ShownText => ", from the step's shown text (an alias differs from the member)",
        }
    }
}

/// Sets the native value of the parameter captioned (or, without a caption, named) `name`.
fn set_parameter(
    model: &mut SemanticModel,
    name: &str,
    value: &NativeValue,
    by_action: &mut BTreeMap<NodeId, ParameterOrigin>,
) -> Result<(), String> {
    let candidates: Vec<usize> = model
        .parameters
        .iter()
        .enumerate()
        .filter(|(_, p)| match &p.caption {
            Some(c) => c == name,
            None => rfm_ir::workbook::reference::unbracket(&p.name) == name,
        })
        .map(|(i, _)| i)
        .collect();
    let [index] = candidates.as_slice() else {
        return Err(if candidates.is_empty() {
            format!("`{name}` names no parameter")
        } else {
            format!("`{name}` names {} parameters", candidates.len())
        });
    };
    let id = set_parameter_at(model, *index, value, ParameterOrigin::Native)?;
    // Keep checking a parameter an action set, but explain the origin of its final value.
    if let Some(origin) = by_action.get_mut(&id) {
        *origin = ParameterOrigin::Native;
    }
    Ok(())
}

/// What opening a parameter on the value Tableau reports it opened on did
/// ([`open_parameters`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Opened {
    /// The parameter's field.
    pub parameter: NodeId,
    /// The parameter's caption (or, without one, its name).
    pub name: String,
    /// The value in the saved document, as a Tableau literal.
    pub saved: Option<String>,
    /// The value Tableau reports the workbook opened on, as Tableau shows it; None when the
    /// capture reports none.
    pub tableau: Option<rfm_ir::oracle::DataValue>,
    /// Why the model could not be given that value; it then keeps the saved one, and every
    /// worksheet that reads the parameter in a state no step sets it in fails G1.
    pub error: Option<String>,
}

/// The model in the state Tableau opens the workbook in: each parameter whose value Tableau
/// reads from a field when it opens (`default-value-field`) holds the value `opened` (the
/// capture's parameters as the view opens) reports, and keeps its field, so that the plan
/// still reads the value with an opening query and a later step's value still wins (a step
/// clears the field). One entry per such parameter, in model order. Under
/// [`Deviation::OpenOnSavedValue`] the model is returned as it is, with no entry: every
/// parameter opens on its saved value.
#[must_use]
pub fn open_parameters(
    model: &SemanticModel,
    opened: &[rfm_ir::oracle::Parameter],
    deviation: Option<Deviation>,
) -> (SemanticModel, Vec<Opened>) {
    let mut model = model.clone();
    if deviation == Some(Deviation::OpenOnSavedValue) {
        return (model, Vec::new());
    }
    let mut out = Vec::new();
    for index in 0..model.parameters.len() {
        let Some(parameter) = model.parameters.get(index) else {
            continue;
        };
        if parameter.value_field.is_none() {
            continue;
        }
        let name = parameter
            .caption
            .clone()
            .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&parameter.name).to_owned());
        let mut entry = Opened {
            parameter: parameter.field.clone(),
            name: name.clone(),
            saved: parameter.value.clone(),
            tableau: None,
            error: None,
        };
        let candidates: Vec<&rfm_ir::oracle::Parameter> =
            opened.iter().filter(|p| p.name == name).collect();
        match candidates.as_slice() {
            [captured] => {
                entry.tableau = Some(captured.current.clone());
                if let Err(e) = set_parameter_kept(
                    &mut model,
                    index,
                    &captured.current.value,
                    ParameterOrigin::Native,
                    true,
                ) {
                    entry.error = Some(format!("Tableau's opening value cannot be set: {e}"));
                }
            }
            [] => {
                entry.error =
                    Some("the capture reports no value the parameter opened on".to_owned());
            }
            more => {
                entry.error = Some(format!(
                    "the capture reports {} parameters of that name",
                    more.len()
                ));
            }
        }
        out.push(entry);
    }
    (model, out)
}

/// Sets the `index`th parameter as a Tableau literal after checking its domain, and returns its
/// field id.
fn set_parameter_at(
    model: &mut SemanticModel,
    index: usize,
    value: &NativeValue,
    origin: ParameterOrigin,
) -> Result<NodeId, String> {
    set_parameter_kept(model, index, value, origin, false)
}

/// Sets the `index`th parameter, as [`set_parameter_at`]; with `keep_field`, the field Tableau
/// opens it on is kept ([`open_parameters`]).
fn set_parameter_kept(
    model: &mut SemanticModel,
    index: usize,
    value: &NativeValue,
    origin: ParameterOrigin,
    keep_field: bool,
) -> Result<NodeId, String> {
    let Some(parameter) = model.parameters.get_mut(index) else {
        return Err(format!("there is no parameter {index}"));
    };
    let name = parameter
        .caption
        .clone()
        .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&parameter.name).to_owned());
    let datatype = parameter
        .datatype
        .clone()
        .ok_or_else(|| format!("the parameter `{name}` has no data type"))?;
    let text = parameter_literal(value, &datatype)?;
    let key = value_key(&text, &datatype)
        .ok_or_else(|| format!("{value:?} is not a value of type {datatype:?}"))?;
    // A domain read from a field when the workbook opens is not in the document: a captured
    // value is Tableau's, and any value of the type is accepted. A list with no members holds
    // only its saved value.
    let saved = parameter
        .value
        .as_deref()
        .and_then(|v| value_key(v, &datatype));
    let suffix = origin.refusal_suffix();
    match parameter.domain_type {
        _ if parameter.domain_field.is_some() => {}
        Some(ParamDomainType::List) if parameter.members.is_empty() => {
            if saved.as_ref() != Some(&key) {
                return Err(format!(
                    "{value:?} is not the saved value of the parameter's list, which has no \
                     members{suffix}"
                ));
            }
        }
        Some(ParamDomainType::List) => {
            if !parameter
                .members
                .iter()
                .any(|m| value_key(m, &datatype).as_ref() == Some(&key))
            {
                return Err(format!(
                    "{value:?} is not a member of the parameter's list{suffix}"
                ));
            }
        }
        Some(ParamDomainType::Range) => {
            let (min, max) = parameter
                .range
                .as_ref()
                .map_or((None, None), |r| (r.min.clone(), r.max.clone()));
            let bound = |b: &Option<String>| match b {
                Some(b) => value_key(b, &datatype)
                    .map(Some)
                    .ok_or_else(|| format!("the bound {b} cannot be read")),
                None => Ok(None),
            };
            let (min, max) = (bound(&min)?, bound(&max)?);
            let below = min.is_some_and(|m| key.cmp_same(&m) == Some(std::cmp::Ordering::Less));
            let above = max.is_some_and(|m| key.cmp_same(&m) == Some(std::cmp::Ordering::Greater));
            if below || above {
                return Err(format!(
                    "{value:?} is outside the parameter's range{suffix}"
                ));
            }
        }
        _ => {}
    }
    parameter.value = Some(text);
    // The state now holds the value the step gives, whatever a field would open it on.
    if !keep_field {
        parameter.value_field = None;
    }
    Ok(parameter.field.clone())
}

/// A native value as a Tableau literal of type `t`: strings quoted as the workbook writes a
/// string parameter's value ([`rfm_plan::template::value_text`]), numbers bare, dates between
/// `#`. A string is accepted for any type when it reads as one.
fn parameter_literal(value: &NativeValue, t: &DataType) -> Result<String, String> {
    let quoted = |s: String| {
        rfm_plan::template::value_text(&rfm_ir::plan::Literal::String { value: s })
            .unwrap_or_default()
    };
    let text = match (value, t) {
        (NativeValue::String(s), DataType::String) => quoted(s.clone()),
        (NativeValue::Number(n), DataType::String) => quoted(n.to_string()),
        (NativeValue::Number(n), DataType::Integer | DataType::Real) => n.to_string(),
        (NativeValue::Boolean(b), DataType::Boolean) => b.to_string(),
        (NativeValue::Date { date }, DataType::Date) => format!("#{date}#"),
        (NativeValue::Date { date }, DataType::DateTime) => format!("#{date} 00:00:00#"),
        (NativeValue::DateTime { date_time }, DataType::DateTime) => {
            format!("#{}#", date_time.replace('T', " "))
        }
        (NativeValue::String(s), DataType::Integer | DataType::Real | DataType::Boolean) => {
            s.trim().to_owned()
        }
        (NativeValue::String(s), DataType::Date | DataType::DateTime) => {
            format!("#{}#", s.trim().replace('T', " "))
        }
        (other, t) => return Err(format!("{other:?} cannot be a value of type {t:?}")),
    };
    Ok(text)
}

/// A parameter value, read from a Tableau literal so that two spellings of one value compare
/// equal.
#[derive(Debug, Clone, PartialEq)]
enum ValueKey {
    Text(String),
    Number(f64),
    Boolean(bool),
    Moment(String),
}

impl ValueKey {
    fn cmp_same(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.partial_cmp(b),
            (Self::Moment(a), Self::Moment(b)) | (Self::Text(a), Self::Text(b)) => Some(a.cmp(b)),
            _ => None,
        }
    }
}

fn value_key(text: &str, t: &DataType) -> Option<ValueKey> {
    let text = text.trim();
    match t {
        DataType::String => rfm_plan::template::string_value(text).map(ValueKey::Text),
        DataType::Integer | DataType::Real => text
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(ValueKey::Number),
        DataType::Boolean => match text.to_ascii_lowercase().as_str() {
            "true" => Some(ValueKey::Boolean(true)),
            "false" => Some(ValueKey::Boolean(false)),
            _ => None,
        },
        DataType::Date | DataType::DateTime => {
            let inner = text.strip_prefix('#')?.strip_suffix('#')?.replace('T', " ");
            let inner = inner.strip_suffix(" 00:00:00").unwrap_or(&inner).to_owned();
            Some(ValueKey::Moment(inner))
        }
        DataType::Spatial | DataType::Table | DataType::Unknown(_) => None,
    }
}

/// Sets (or, with `None`, clears) the worksheet filter on the column captioned `caption`. The
/// result is the worksheet's id.
fn set_filter(
    model: &mut SemanticModel,
    worksheet: &str,
    caption: &str,
    filter: Option<(NodeId, FilterKind)>,
) -> Result<NodeId, String> {
    let ws_index = model
        .worksheets
        .iter()
        .position(|w| w.name == worksheet)
        .ok_or_else(|| format!("there is no worksheet `{worksheet}`"))?;
    let (ws_id, datasources, applied) = model
        .worksheets
        .get(ws_index)
        .map(|w| (w.id.clone(), w.datasources.clone(), w.filters.clone()))
        .ok_or_else(|| format!("there is no worksheet `{worksheet}`"))?;
    let candidates: Vec<_> = model
        .fields
        .iter()
        .filter(|f| datasources.contains(&f.datasource))
        .filter(|f| match &f.caption {
            Some(c) => c == caption,
            None => rfm_ir::workbook::reference::unbracket(&f.name) == caption,
        })
        .collect();
    let [field] = candidates.as_slice() else {
        return Err(format!(
            "`{caption}` names {} columns of the worksheet's data sources",
            candidates.len()
        ));
    };
    if field.calc.is_some() {
        return Err(format!("`{caption}` is a calculated field"));
    }
    let field_id = field.id.clone();
    let datasource = field.datasource.clone();
    let field_name = field.name.clone();

    // The scenario's filter replaces the worksheet's own filters on the field; data source and
    // extract filters stay, as in Tableau.
    let own: Vec<NodeId> = model
        .filters
        .iter()
        .filter(|f| {
            applied.contains(&f.id)
                && f.field.field.as_ref() == Some(&field_id)
                && matches!(&f.scope, FilterScope::Worksheet { worksheet } if *worksheet == ws_id)
        })
        .map(|f| f.id.clone())
        .collect();
    let Some(ws) = model.worksheets.get_mut(ws_index) else {
        return Err(format!("there is no worksheet `{worksheet}`"));
    };
    ws.filters.retain(|id| !own.contains(id));
    let Some((id, kind)) = filter else {
        return Ok(ws_id);
    };

    let field = dimension_instance(model, &ws_id, &datasource, &field_id, &field_name);
    model.filters.push(FilterInfo {
        id: id.clone(),
        scope: FilterScope::Worksheet {
            worksheet: ws_id.clone(),
        },
        field,
        kind,
        stage: Some(Stage::DimensionFilter),
        context: false,
        hidden: false,
        drivers: FilterDrivers::default(),
        references: Vec::new(),
        group: None,
        saved: None,
        group_form: None,
        condition: None,
    });
    model.filters.sort_by(|a, b| a.id.cmp(&b.id));
    if let Some(ws) = model.worksheets.get_mut(ws_index) {
        ws.filters.push(id);
        ws.filters.sort();
        if !ws.reaches.contains(&field_id) {
            ws.reaches.push(field_id);
            ws.reaches.sort();
        }
    }
    Ok(ws_id)
}

/// The target's instance of `level` (a date part or truncation of a field): its own when it
/// declares one, otherwise one implied on it with the name the source worksheet's instance of
/// the same derivation has. `None` when the source has no such instance either.
fn derived_instance(
    model: &mut SemanticModel,
    source: &NodeId,
    target: &NodeId,
    datasource: &str,
    level: &FieldLevel,
) -> Option<ResolvedField> {
    let of = |i: &&ColumnInstance, ws: &NodeId| {
        i.worksheet.as_ref() == Some(ws)
            && i.datasource == datasource
            && i.field.as_ref() == Some(&level.field)
            && i.derivation == level.derivation
    };
    let existing = model.instances.iter().find(|i| of(i, target)).cloned();
    let instance = match existing {
        Some(i) => i,
        None => {
            let from = model.instances.iter().find(|i| of(i, source))?;
            let id = target
                .child(INSTANCE, datasource)
                .child(INSTANCE, &from.name.replace(['[', ']'], ""));
            let implied = ColumnInstance {
                id,
                worksheet: Some(target.clone()),
                declared: false,
                source: None,
                table_calcs: Vec::new(),
                forecast: None,
                total_using: None,
                ..from.clone()
            };
            model.instances.push(implied.clone());
            model.instances.sort_by(|a, b| a.id.cmp(&b.id));
            implied
        }
    };
    Some(ResolvedField {
        reference: FieldRef::new(Some(datasource), &instance.name),
        instance: Some(instance.id),
        field: Some(level.field.clone()),
    })
}

/// The worksheet's dimension instance of a field as it is (`none:`), declared or, when the
/// worksheet has none, implied.
fn dimension_instance(
    model: &mut SemanticModel,
    ws_id: &NodeId,
    datasource: &str,
    field_id: &NodeId,
    field_name: &str,
) -> ResolvedField {
    let unbracketed = rfm_ir::workbook::reference::unbracket(field_name);
    let instance_name = format!("[none:{unbracketed}:nk]");
    let existing = model.instances.iter().find(|i| {
        i.worksheet.as_ref() == Some(ws_id)
            && i.field.as_ref() == Some(field_id)
            && i.derivation == InstanceDerivation::None
    });
    let (instance_id, instance_name) = match existing {
        Some(i) => (i.id.clone(), i.name.clone()),
        None => {
            let id = ws_id
                .child(INSTANCE, datasource)
                .child(INSTANCE, &instance_name.replace(['[', ']'], ""));
            model.instances.push(ColumnInstance {
                id: id.clone(),
                worksheet: Some(ws_id.clone()),
                datasource: datasource.to_owned(),
                name: instance_name.clone(),
                declared: false,
                source: None,
                field: Some(field_id.clone()),
                derivation: InstanceDerivation::None,
                continuous: Some(false),
                role: ViewRole::Dimension,
                table_calcs: Vec::new(),
                forecast: None,
                total_using: None,
            });
            model.instances.sort_by(|a, b| a.id.cmp(&b.id));
            (id, instance_name)
        }
    };
    ResolvedField {
        reference: FieldRef::new(Some(datasource), &instance_name),
        instance: Some(instance_id),
        field: Some(field_id.clone()),
    }
}

struct SelectionFilters<'a> {
    inputs: &'a [PlanInput],
    actions: Option<&'a [ActionPlan]>,
    deviation: Option<Deviation>,
}

fn source_has_hole(record: &ActionPlan, worksheet: &NodeId) -> Option<bool> {
    record
        .sources
        .iter()
        .find(|source| source.worksheet == *worksheet)
        .map(|source| source.grains.iter().any(|grain| grain.no_dimension))
}

fn action_wrote(
    model: &SemanticModel,
    worksheet: &NodeId,
    action: &ActionInfo,
    selection: &SelectionState,
    has_hole: Option<bool>,
) -> Result<bool, String> {
    let mut hole = false;
    let mut dimensional = false;
    for table in selection.tables.iter().filter(|t| !t.rows.is_empty()) {
        let has_dimension = table.columns.iter().any(|column| {
            column
                .field_id
                .as_deref()
                .is_some_and(|id| mark_dimension(model, worksheet, id).is_some())
        });
        dimensional |= has_dimension;
        hole |= !has_dimension;
    }
    match (hole, dimensional) {
        (true, false) if has_hole == Some(true) => Ok(false),
        (true, false) => selected_tuples(model, worksheet, action, selection).map(|_| true),
        (true, true) => Err(format!(
            "a selected mark is from a pane with no dimension, which `{}` cannot filter on \
             (selectionFieldAbsent): what Tableau filters the targets to is not shown",
            action.name
        )),
        _ => Ok(true),
    }
}

/// Filters the targets of the on-select filter actions of `worksheet` to the marks the capture
/// reports selected on it (the module's rule). On a target whose filter is an action input of
/// `inputs` ([`selected_state`]), the selection is the input's state in `out`; on a target the
/// plan does not apply the action's selection to ([`rfm_plan::unserved_action_input`]), the
/// input's state is `empty`, which its module leaves unserved; on any other, it rewrites the
/// target's filters. The result is the targets it rewrote.
fn select_marks(
    model: &mut SemanticModel,
    filters: SelectionFilters<'_>,
    worksheet: &str,
    state: &EffectiveState,
    id: &NodeId,
    out: &mut State,
) -> Result<Vec<NodeId>, String> {
    let SelectionFilters {
        inputs,
        actions: records,
        deviation,
    } = filters;
    let source_filtered = deviation == Some(Deviation::ActionSourceFiltered);
    let mut rewrites = Vec::new();
    let ws_id = model
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .map(|w| w.id.clone())
        .ok_or_else(|| format!("there is no worksheet `{worksheet}`"))?;
    let mut actions: Vec<ActionInfo> = Vec::new();
    for action in &model.actions {
        if action.action_type != ActionType::Filter || !action.sources.contains(&ws_id) {
            continue;
        }
        if fires_on_click(action) {
            actions.push(action.clone());
        }
    }
    if actions.is_empty() {
        return Ok(rewrites);
    }
    let selection = state
        .selections
        .iter()
        .find(|s| s.worksheet == worksheet)
        .ok_or_else(|| format!("{} `{worksheet}`", rfm_ir::oracle::NO_MARK_SELECTED))?;
    if let Some(failure) = &selection.failure {
        return Err(format!(
            "the selection on `{worksheet}` could not be read: {}",
            failure.message
        ));
    }
    for (a, action) in actions.iter().enumerate() {
        if let Some(record) = records.and_then(|records| records.iter().find(|r| r.id == action.id))
            && !action_wrote(
                model,
                &ws_id,
                action,
                selection,
                source_has_hole(record, &ws_id),
            )?
        {
            continue;
        }
        let targets: Vec<NodeId> = action
            .targets
            .iter()
            .filter(|t| source_filtered || !action.dashboard_target || **t != ws_id)
            .cloned()
            .collect();
        // A target the plan does not apply the action's selection to reads it as an input that
        // leaves every selection unserved (`unservedAction`).
        let unserved = |target: &NodeId| {
            let input = rfm_plan::unserved_action_input(target, &action.id);
            (!source_filtered && inputs.iter().any(|i| i.id() == input)).then_some(input)
        };
        let marked = selection.tables.iter().any(|t| !t.rows.is_empty());
        if marked && !targets.is_empty() && targets.iter().all(|t| unserved(t).is_some()) {
            for input in targets.iter().filter_map(unserved) {
                out.insert(input, FilterPredicate::Empty.into());
            }
            continue;
        }
        let (fields, tuples) = selected_tuples(model, &ws_id, action, selection)?;
        for (t, target) in targets.iter().enumerate() {
            if let Some(input) = unserved(target) {
                out.insert(input, FilterPredicate::Empty.into());
                continue;
            }
            let Some(ws_index) = model.worksheets.iter().position(|w| w.id == *target) else {
                continue;
            };
            if !source_filtered
                && let Some(states) =
                    selected_state(model, inputs, action, target, (&fields, &tuples), deviation)?
            {
                for (input, predicate) in states {
                    out.insert(input, predicate.into());
                }
                continue;
            }
            rewrites.push(target.clone());
            let (datasources, applied) = model
                .worksheets
                .get(ws_index)
                .map(|w| (w.datasources.clone(), w.filters.clone()))
                .unwrap_or_default();
            let mut resolved = Vec::new();
            for level in &fields {
                let field_id = &level.field;
                let field = model
                    .field(field_id)
                    .ok_or_else(|| format!("the field {field_id} is not in the model"))?;
                if !datasources.contains(&field.datasource) {
                    return Err(format!(
                        "the target `{target}` of `{}` does not use the data source of {}",
                        action.name, field.name
                    ));
                }
                let (datasource, name) = (field.datasource.clone(), field.name.clone());
                // A date part or truncation filters the target on the same derivation of the
                // field (rule A5), unless the deviation filters the field as it is.
                if level.derivation != InstanceDerivation::None
                    && deviation != Some(Deviation::ActionDatePartIgnored)
                {
                    let derived = derived_instance(model, &ws_id, target, &datasource, level)
                        .ok_or_else(|| {
                            format!(
                                "the selected marks hold a date part or truncation of \
                                 {field_id} for `{}` that `{worksheet}` has no instance of",
                                action.name
                            )
                        })?;
                    resolved.push(derived);
                    continue;
                }
                resolved.push(dimension_instance(
                    model,
                    target,
                    &datasource,
                    field_id,
                    &name,
                ));
            }
            let fields: Vec<NodeId> = fields.iter().map(|l| l.field.clone()).collect();
            let held: Vec<&FilterInfo> = model
                .filters
                .iter()
                .filter(|f| {
                    applied.contains(&f.id)
                        && held_by(f, target)
                        && f.drivers.actions.contains(&action.id)
                })
                .collect();
            let stage = held
                .first()
                .and_then(|f| f.stage)
                .unwrap_or(Stage::DimensionFilter);
            let context = held.first().is_some_and(|f| f.context);
            let held: Vec<NodeId> = held.into_iter().map(|f| f.id.clone()).collect();
            let Some(first) = resolved.first().cloned() else {
                continue;
            };
            let new_id = id.child(SCENARIO_FILTER, &format!("{a}-{t}"));
            model.filters.push(FilterInfo {
                id: new_id.clone(),
                scope: FilterScope::Worksheet {
                    worksheet: target.clone(),
                },
                field: first,
                kind: FilterKind::Tuples {
                    fields: resolved,
                    tuples: tuples.clone(),
                    exclude: false,
                },
                stage: Some(stage),
                context,
                hidden: false,
                drivers: FilterDrivers {
                    actions: vec![action.id.clone()],
                    ..FilterDrivers::default()
                },
                references: Vec::new(),
                group: None,
                saved: None,
                group_form: None,
                condition: None,
            });
            model.filters.sort_by(|x, y| x.id.cmp(&y.id));
            if let Some(ws) = model.worksheets.get_mut(ws_index) {
                ws.filters.retain(|f| !held.contains(f));
                ws.filters.push(new_id);
                ws.filters.sort();
                for field_id in &fields {
                    if !ws.reaches.contains(field_id) {
                        ws.reaches.push(field_id.clone());
                    }
                }
                ws.reaches.sort();
            }
            if deviation != Some(Deviation::FiltersAccumulate) {
                let released = released_on(model, inputs, &ws_id, &action.id, ws_index, &fields);
                if let Some(ws) = model.worksheets.get_mut(ws_index) {
                    ws.filters.retain(|f| !released.contains(f));
                }
            }
        }
    }
    Ok(rewrites)
}

/// Rule K2 on a target a selection rewrites (one without the plan's inputs): every filter on
/// it of another on-select filter action, one the selected worksheet is not a source of, that
/// tests a field of `fields` (the selection's), is released and keeps every row, as the
/// replay releases such a filter's input (`replay.rs`). It is removed from the worksheet: what
/// it keeps then is not its action's clearing but all. A stale filter keeps its saved state,
/// and a filter that is an input of the plan is the replay's.
fn released_on(
    model: &SemanticModel,
    inputs: &[PlanInput],
    source: &NodeId,
    action: &NodeId,
    ws_index: usize,
    fields: &[NodeId],
) -> Vec<NodeId> {
    let Some(ws) = model.worksheets.get(ws_index) else {
        return Vec::new();
    };
    let other = |id: &NodeId| {
        id != action
            && model.actions.iter().any(|g| {
                g.id == *id
                    && g.action_type == ActionType::Filter
                    && fires_on_click(g)
                    && !g.sources.contains(source)
            })
    };
    model
        .filters
        .iter()
        .filter(|f| ws.filters.contains(&f.id) && held_by(f, &ws.id))
        .filter(|f| !f.drivers.actions.is_empty() && f.drivers.actions.iter().all(other))
        .filter(|f| !rfm_plan::template::stale_action_filter(model, f))
        .filter(|f| {
            rfm_plan::template::filter_input_id(model, f).is_none_or(|input| {
                !inputs
                    .iter()
                    .any(|i| matches!(i, PlanInput::Filter { id, .. } if *id == input))
            })
        })
        .filter(|f| {
            let tested: Vec<NodeId> = match &f.kind {
                FilterKind::Tuples { fields, .. } => {
                    fields.iter().filter_map(|r| r.field.clone()).collect()
                }
                _ => f
                    .field
                    .field
                    .as_ref()
                    .and_then(|id| model.field(id))
                    .map(|g| {
                        if g.kind == FieldKind::ActionFilter {
                            g.depends_on.clone()
                        } else {
                            vec![g.id.clone()]
                        }
                    })
                    .unwrap_or_default(),
            };
            tested.iter().any(|t| fields.contains(t))
        })
        .map(|f| f.id.clone())
        .collect()
}

/// The states that the selected marks' `tuples` of `fields` set on the action inputs of
/// `inputs` whose filters `action` holds on `target`: the input whose fields are the
/// selection's (in any order) takes the selection, and every other held filter's input (one per
/// source that shows other fields, rule A6 of `docs/spikes/filters.md`) takes what the action's
/// clearing rule keeps, as a selection on one source replaces one on another. `None` when the
/// target holds no such filter, when no held input or more than one has the selection's
/// fields, or when a held filter is not an input. A stale filter of the action (one left from
/// its earlier fields, beside the current ones) is not held: it keeps its saved state.
///
/// Under [`Deviation::ActionOtherSourcesEmpty`] the other inputs take a selection of no marks.
///
/// # Errors
///
/// A tuple whose members are not values of the input's types, and an input whose clearing rule
/// is not known.
fn selected_state(
    model: &SemanticModel,
    inputs: &[PlanInput],
    action: &ActionInfo,
    target: &NodeId,
    selected: (&[FieldLevel], &[Vec<String>]),
    deviation: Option<Deviation>,
) -> Result<Option<Vec<(String, FilterPredicate)>>, String> {
    let (fields, tuples) = selected;
    let applied = model
        .worksheets
        .iter()
        .find(|w| w.id == *target)
        .map(|w| w.filters.as_slice())
        .unwrap_or_default();
    // A filter left from the action's earlier fields is not one the action sets: the planner
    // reads it at its saved state ([`rfm_plan::template::stale_action_filter`]).
    let held: Vec<&FilterInfo> = model
        .filters
        .iter()
        .filter(|f| {
            applied.contains(&f.id)
                && held_by(f, target)
                && f.drivers.actions.contains(&action.id)
                && !rfm_plan::template::stale_action_filter(model, f)
        })
        .collect();
    let mut chosen = None;
    let mut others = Vec::new();
    for filter in held {
        let Some(input) = rfm_plan::template::filter_input_id(model, filter) else {
            return Ok(None);
        };
        let Some(types) = inputs.iter().find_map(|i| match i {
            PlanInput::Filter {
                id, value_types, ..
            } if *id == input => Some(value_types.as_slice()),
            _ => None,
        }) else {
            return Ok(None);
        };
        let Some(order) = rfm_plan::template::action_input_levels(model, filter) else {
            return Ok(None);
        };
        let at: Option<Vec<usize>> = order
            .iter()
            .map(|level| fields.iter().position(|f| f == level))
            .collect();
        match at {
            Some(at) if at.len() == fields.len() && types.len() == at.len() => {
                if chosen.is_some() {
                    return Ok(None);
                }
                chosen = Some((input, types, at));
            }
            _ => others.push((input, filter)),
        }
    }
    let Some((input, types, at)) = chosen else {
        return Ok(None);
    };
    let reordered: Vec<Vec<String>> = tuples
        .iter()
        .map(|tuple| at.iter().filter_map(|&i| tuple.get(i).cloned()).collect())
        .collect();
    let mut states = vec![(
        input,
        rfm_plan::template::selection_state(types, &reordered)?,
    )];
    for (input, filter) in others {
        let state = if deviation == Some(Deviation::ActionOtherSourcesEmpty) {
            FilterPredicate::Empty
        } else {
            rfm_plan::template::cleared_state(model, filter, deviation)?
        };
        states.push((input, state));
    }
    Ok(Some(states))
}
/// The fields an action filters its targets on, and the selected marks' distinct tuples of
/// their values, as members are written.
fn selected_tuples(
    model: &SemanticModel,
    worksheet: &NodeId,
    action: &ActionInfo,
    selection: &SelectionState,
) -> Result<(Vec<FieldLevel>, Vec<Vec<String>>), String> {
    // (selection field id, target field and its derivation) per filtered field.
    let mut pairs: Vec<(String, FieldLevel)> = Vec::new();
    let tables: Vec<_> = selection
        .tables
        .iter()
        .filter(|t| !t.rows.is_empty())
        .collect();
    if tables.is_empty() {
        return Err(format!("no mark is selected on `{}`", selection.worksheet));
    }
    // Every pane's columns: a pane that does not carry a field another pane does is a mark
    // whose field is absent, not null.
    let columns: Vec<&rfm_ir::oracle::Column> = tables.iter().flat_map(|t| &t.columns).collect();
    if action.all_fields {
        for column in &columns {
            let Some(id) = &column.field_id else {
                continue;
            };
            let Some((field, prefix)) = mark_dimension(model, worksheet, id) else {
                continue;
            };
            if field.path().ends_with('/') || field.path().ends_with("/Measure Names") {
                continue;
            }
            if prefix != "none" {
                // A date part or truncation the source shows: the field under the derivation
                // its instance declares (rule A5). Whether the plan serves it is the target's
                // input to say ([`selected_state`]).
                let level = id
                    .strip_prefix('[')
                    .and_then(|rest| rest.split_once("].["))
                    .and_then(|(datasource, _)| source_level(model, selection, datasource, id))
                    .ok_or_else(|| {
                        format!(
                            "the selected marks' dimension {id} is a date part that is not a \
                             dimension of `{}`",
                            selection.worksheet
                        )
                    })?;
                if !pairs.iter().any(|(seen, _)| seen == id) {
                    pairs.push((id.clone(), level));
                }
                continue;
            }
            if model.field(&field).is_none() {
                return Err(format!("the selected marks' dimension {id} is not a field"));
            }
            if !pairs.iter().any(|(seen, _)| seen == id) {
                pairs.push((id.clone(), as_is(&field)));
            }
        }
    } else {
        for mapping in &action.mappings {
            let target = mapping
                .target
                .field
                .clone()
                .ok_or_else(|| format!("a field of `{}` does not resolve", action.name))?;
            let source = mapping
                .source
                .as_ref()
                .and_then(|s| s.field.clone())
                .unwrap_or_else(|| target.clone());
            let column = columns
                .iter()
                .filter_map(|c| c.field_id.as_ref())
                .find(|id| {
                    model.field(&source).is_some()
                        && mark_dimension(model, worksheet, id)
                            .is_some_and(|(field, prefix)| prefix == "none" && field == source)
                })
                .ok_or_else(|| {
                    format!(
                        "the selected marks have no value of {source}, which `{}` maps",
                        action.name
                    )
                })?;
            pairs.push((column.clone(), as_is(&target)));
        }
    }
    if pairs.is_empty() {
        return Err(format!(
            "the selected marks have no field that `{}` filters on",
            action.name
        ));
    }
    let mut tuples = Vec::new();
    for table in &tables {
        let mut at = Vec::new();
        for (id, _) in &pairs {
            let index = table
                .columns
                .iter()
                .position(|c| c.field_id.as_ref() == Some(id))
                .ok_or_else(|| {
                    format!(
                        "a selected mark is from a pane that does not carry {id}, which `{}` \
                         filters on (selectionFieldAbsent): what Tableau filters the targets \
                         to is not shown",
                        action.name
                    )
                })?;
            at.push(index);
        }
        for row in &table.rows {
            let mut tuple = Vec::new();
            for index in &at {
                let value = row
                    .get(*index)
                    .ok_or_else(|| "a selected mark has fewer values than columns".to_owned())?;
                tuple.push(selected_member(&value.value)?);
            }
            tuples.push(tuple);
        }
    }
    tuples.sort();
    tuples.dedup();
    Ok((pairs.into_iter().map(|(_, f)| f).collect(), tuples))
}

/// `field` as it is.
fn as_is(field: &NodeId) -> FieldLevel {
    FieldLevel {
        field: field.clone(),
        derivation: InstanceDerivation::None,
    }
}

/// The field and derivation of the dimension of the selection's worksheet that the reported
/// field `id` (`[data source].[qr:Date:ok]`) of `datasource` names: `None` when no dimension
/// instance of the worksheet has that name, or its field does not resolve.
fn source_level(
    model: &SemanticModel,
    selection: &SelectionState,
    datasource: &str,
    id: &str,
) -> Option<FieldLevel> {
    let name = id
        .strip_suffix(']')?
        .split_once("].[")
        .map(|(_, instance)| instance)?;
    let worksheet = model
        .worksheets
        .iter()
        .find(|w| w.name == selection.worksheet)?;
    worksheet.grain.dimensions.iter().find_map(|dimension| {
        let instance = model.instance(dimension)?;
        if instance.datasource != datasource
            || rfm_ir::workbook::reference::unbracket(&instance.name) != name
        {
            return None;
        }
        Some(FieldLevel {
            field: instance.field.clone()?,
            derivation: instance.derivation.clone(),
        })
    })
}

/// The derivations of a date field into a part or a truncation, as instance prefixes.
const DATE_DERIVATIONS: &[&str] = &[
    "yr", "qr", "mn", "wk", "dy", "wd", "hr", "mi", "sc", "my", "md", "mdy", "tyr", "tqr", "tmn",
    "twk", "tdy", "thr", "tmi", "tsc", "iyr", "iwk", "iwd",
];

/// A selection column's dimension field and derivation (`none` or a date prefix). Tableau
/// writes some plain dimensions, such as group fields, without an instance prefix.
fn mark_dimension<'a>(
    model: &SemanticModel,
    worksheet: &NodeId,
    id: &'a str,
) -> Option<(NodeId, &'a str)> {
    let (datasource, instance) = id.strip_prefix('[')?.strip_suffix(']')?.split_once("].[")?;
    let field_id = |name| NodeId::root(FIELD, datasource).child(FIELD, name);
    if let Some((prefix, rest)) = instance.split_once(':')
        && (prefix == "none" || DATE_DERIVATIONS.contains(&prefix))
    {
        let name = rest.rsplit_once(':').map_or(rest, |(name, _)| name);
        return Some((field_id(name), prefix));
    }

    let field = field_id(instance);
    model.field(&field)?;
    model
        .worksheet(worksheet)?
        .grain
        .dimensions
        .iter()
        .filter_map(|id| model.instance(id))
        .any(|i| i.derivation == InstanceDerivation::None && i.field.as_ref() == Some(&field))
        .then_some((field, "none"))
}

/// A selected mark's value as a member is written: strings quoted with `"` and `\` escaped
/// by a backslash, numbers and booleans bare, dates between `#`, null as `%null%`.
fn selected_member(value: &NativeValue) -> Result<String, String> {
    match value {
        NativeValue::Null => Ok("%null%".to_owned()),
        NativeValue::String(s) => Ok(format!(
            "\"{}\"",
            s.replace('\\', "\\\\").replace('"', "\\\"")
        )),
        other => member(other),
    }
}

/// One worksheet's filter: the worksheet's index and the filter's id.
type Held = (usize, NodeId);

/// The ids of the worksheets the held filters are on, sorted and once each.
fn held_worksheets(model: &SemanticModel, held: &[Held]) -> Vec<NodeId> {
    let mut ids: Vec<NodeId> = held
        .iter()
        .filter_map(|(i, _)| model.worksheets.get(*i).map(|w| w.id.clone()))
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The worksheet filter a step's field names, with every worksheet filter sharing it (the same
/// `filter-group` on the same instance, applied by another worksheet); `None` when the worksheet
/// has no filter of its own that the field names.
fn shared_filters(
    model: &SemanticModel,
    worksheet: &str,
    field: &str,
) -> Result<Option<Vec<Held>>, String> {
    let (ws_index, ws) = model
        .worksheets
        .iter()
        .enumerate()
        .find(|(_, w)| w.name == worksheet)
        .ok_or_else(|| format!("there is no worksheet `{worksheet}`"))?;
    let named: Vec<&FilterInfo> = model
        .filters
        .iter()
        .filter(|f| ws.filters.contains(&f.id) && held_by(f, &ws.id))
        .filter(|f| names(model, f).iter().any(|n| n == field))
        .collect();
    let named = match named.as_slice() {
        [] => return Ok(None),
        [one] => *one,
        many => {
            return Err(format!(
                "`{field}` names {} filters of the worksheet",
                many.len()
            ));
        }
    };
    let mut held = vec![(ws_index, named.id.clone())];
    if let Some(group) = &named.group {
        for (i, w) in model.worksheets.iter().enumerate() {
            if i == ws_index {
                continue;
            }
            held.extend(
                model
                    .filters
                    .iter()
                    .filter(|f| {
                        w.filters.contains(&f.id)
                            && held_by(f, &w.id)
                            && f.group.as_ref() == Some(group)
                            && f.field.field == named.field.field
                            && f.field.reference.name == named.field.reference.name
                    })
                    .map(|f| (i, f.id.clone())),
            );
        }
    }
    Ok(Some(held))
}

/// Whether a filter is the worksheet's own.
fn held_by(filter: &FilterInfo, worksheet: &NodeId) -> bool {
    matches!(&filter.scope, FilterScope::Worksheet { worksheet: w } if w == worksheet)
}

/// Whether a step's field is Measure Names: as Tableau shows it, or as its instance is named.
fn is_measure_names(field: &str) -> bool {
    matches!(
        field,
        "Measure Names" | ":Measure Names" | "[:Measure Names]"
    )
}

/// The filter step's values are the labels the control shows, not result column ids.
struct MeasureNamesUpdate<'a> {
    worksheet: &'a str,
    values: &'a [NativeValue],
    mode: FilterUpdateMode,
    exclude: bool,
}

/// Sets a wired control's input, without rewriting the model. For an unwired filter, only a
/// state with no measure ticked is admitted: the filter keeps none in place, and the worksheet
/// is returned as rewritten. A step on a driven filter is refused on either path.
fn measure_names_step(
    model: &mut SemanticModel,
    workbook: Option<&Workbook>,
    inputs: &[PlanInput],
    state: &mut State,
    update: MeasureNamesUpdate<'_>,
) -> Result<Option<NodeId>, String> {
    let MeasureNamesUpdate {
        worksheet,
        values,
        mode,
        exclude,
    } = update;
    if exclude {
        return Err("a step on Measure Names that excludes its values is not supported".to_owned());
    }
    let ws = model
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .ok_or_else(|| format!("there is no worksheet `{worksheet}`"))?;
    let on_names = |f: &&FilterInfo| {
        f.field
            .field
            .as_ref()
            .and_then(|id| model.field(id))
            .is_some_and(|field| field.kind == FieldKind::MeasureNames)
    };
    let filters: Vec<&FilterInfo> = model
        .filters
        .iter()
        .filter(|f| ws.filters.contains(&f.id) && held_by(f, &ws.id))
        .filter(on_names)
        .collect();
    let driven = |f: &FilterInfo| match measure_names_driver(f)? {
        Driver::Action => Some("set by a filter action"),
        Driver::Step => Some("added by an earlier step"),
        Driver::Parameter => Some("set by a parameter"),
    };
    let [filter] = filters.as_slice() else {
        let causes: BTreeSet<&str> = filters.iter().filter_map(|f| driven(f)).collect();
        let causes: String = causes
            .into_iter()
            .map(|c| format!("; one is {c}"))
            .collect();
        return Err(format!(
            "`{worksheet}` has {} filters of its own on Measure Names, not one{causes}",
            filters.len()
        ));
    };
    // The evidence is a control a user empties: an action's clearing state or a parameter
    // written into the filter is not shown to empty the view the same way.
    if let Some(cause) = driven(filter) {
        return Err(format!(
            "the filter on Measure Names is {cause}: a step on a filter its control does not \
             alone decide is not established"
        ));
    }
    let shared = filter.group.is_some()
        && model.worksheets.iter().any(|w| {
            w.id != ws.id
                && model.filters.iter().any(|g| {
                    w.filters.contains(&g.id)
                        && held_by(g, &w.id)
                        && g.group == filter.group
                        && g.field.field == filter.field.field
                })
        });
    if shared {
        return Err(
            "the filter on Measure Names is shared with another worksheet: a step on a shared \
             one is not established"
                .to_owned(),
        );
    }
    let id = format!("control:{}", filter.id);
    if let Some(PlanInput::Filter {
        default,
        source:
            FilterSource::Control {
                group: None,
                filters,
                ..
            },
        ..
    }) = rfm_plan::template::input(inputs, &id)
        && filters.len() == 1
        && filters.first() == Some(&filter.id)
    {
        let Some(MeasureDomain::Listed(domain)) =
            model.measure_domain(&filter.id).map(|d| &d.domain)
        else {
            return Err("the wired Measure Names filter has no listed domain".to_owned());
        };
        let domain_ids: Vec<String> = domain.members.iter().map(|m| m.id.clone()).collect();
        let named = measure_names_labels(domain, values)?;
        let predicate = if mode == FilterUpdateMode::All {
            FilterPredicate::All
        } else {
            let current = state
                .get(&id)
                .and_then(|v| v.predicate())
                .unwrap_or(default);
            let ticked: BTreeSet<String> = match measure_names_state(current, &domain_ids) {
                MeasureNamesState::All => domain_ids.iter().cloned().collect(),
                MeasureNamesState::In(ids) => ids.into_iter().collect(),
                MeasureNamesState::Empty => BTreeSet::new(),
            };
            let kept = updated_measure_names(ticked, named, mode, domain_ids.iter().cloned());
            let predicate = FilterPredicate::members(
                kept.into_iter()
                    .map(|value| Literal::String { value })
                    .collect(),
            );
            measure_names_state(&predicate, &domain_ids).predicate()
        };
        state.insert(id, predicate.into());
        return Ok(None);
    }

    let workbook = workbook.ok_or_else(|| {
        "a step on Measure Names needs the workbook, which lists the control's measures".to_owned()
    })?;
    let domain = model
        .measure_names_domain(ws, &filter.id, workbook)
        .map_err(|e| {
            format!(
                "the control's measures are not established (domainMember:{}, `{}`)",
                e.refusal.key(),
                e.subject
            )
        })?;
    let listed: BTreeSet<String> = domain.members.iter().map(|m| m.id.clone()).collect();
    let FilterKind::Members {
        mode: current,
        members,
        ranges,
    } = &filter.kind
    else {
        return Err(format!(
            "the filter on Measure Names is {}",
            kind_name(&filter.kind)
        ));
    };
    if !ranges.is_empty() {
        return Err("the filter on Measure Names ticks runs of measures".to_owned());
    }
    let written: BTreeSet<String> = members.iter().map(|m| unescape_member(m)).collect();
    let ticked: BTreeSet<String> = match current {
        MemberMode::All => listed.clone(),
        MemberMode::None => BTreeSet::new(),
        MemberMode::Include => written,
        MemberMode::Exclude => listed.difference(&written).cloned().collect(),
    };
    let named = measure_names_labels(&domain, values)?;
    let after = updated_measure_names(ticked, named, mode, listed);
    if !after.is_empty() {
        return Err(format!(
            "the step ticks {} of the control's {} measures: a state with measures ticked waits \
             for the control's query form",
            after.len(),
            domain.members.len()
        ));
    }
    let (id, target) = (filter.id.clone(), ws.id.clone());
    if let Some(filter) = model.filters.iter_mut().find(|f| f.id == id) {
        let saved = filter.kind.clone();
        filter.saved.get_or_insert(saved);
        filter.kind = FilterKind::Members {
            mode: MemberMode::None,
            members: Vec::new(),
            ranges: Vec::new(),
        };
    }
    Ok(Some(target))
}

fn measure_names_labels(
    domain: &rfm_ir::semantic::MeasureNamesDomain,
    values: &[NativeValue],
) -> Result<BTreeSet<String>, String> {
    values
        .iter()
        .map(|value| {
            let NativeValue::String(label) = value else {
                return Err(format!("`{value:?}` is not a label of the control"));
            };
            let found: Vec<&str> = domain
                .members
                .iter()
                .filter(|m| m.label == *label)
                .map(|m| m.id.as_str())
                .collect();
            match found.as_slice() {
                [one] => Ok((*one).to_owned()),
                [] => Err(format!("the control lists no measure labelled `{label}`")),
                _ => Err(format!(
                    "the control lists several measures labelled `{label}`"
                )),
            }
        })
        .collect()
}

fn updated_measure_names(
    ticked: BTreeSet<String>,
    named: BTreeSet<String>,
    mode: FilterUpdateMode,
    listed: impl IntoIterator<Item = String>,
) -> BTreeSet<String> {
    match mode {
        FilterUpdateMode::Replace => named,
        FilterUpdateMode::Add => ticked.union(&named).cloned().collect(),
        FilterUpdateMode::Remove => ticked.difference(&named).cloned().collect(),
        FilterUpdateMode::All => listed.into_iter().collect(),
    }
}

/// The names a step may give a filter's field: the instance name, with and without brackets,
/// and the name Tableau shows (`caption`, `SUM(caption)`, `YEAR(caption)`, …) when the instance's
/// derivation has one.
fn names(model: &SemanticModel, filter: &FilterInfo) -> Vec<String> {
    let instance = filter.field.reference.name.as_str();
    let unbracketed = rfm_ir::workbook::reference::unbracket(instance);
    let mut out = vec![instance.to_owned(), unbracketed.to_owned()];
    let Some(field) = filter.field.field.as_ref().and_then(|id| model.field(id)) else {
        return out;
    };
    let caption = field
        .caption
        .clone()
        .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&field.name).to_owned());
    let prefix = unbracketed.split(':').next().unwrap_or_default();
    let function = match prefix {
        "none" => None,
        "sum" => Some("SUM"),
        "avg" => Some("AVG"),
        "min" => Some("MIN"),
        "max" => Some("MAX"),
        "cnt" => Some("CNT"),
        "ctd" => Some("CNTD"),
        "med" => Some("MEDIAN"),
        "attr" => Some("ATTR"),
        "usr" => Some("AGG"),
        "yr" => Some("YEAR"),
        "qr" => Some("QUARTER"),
        "mn" => Some("MONTH"),
        "dy" => Some("DAY"),
        _ => return out,
    };
    out.push(match function {
        Some(f) => format!("{f}({caption})"),
        None => caption,
    });
    out
}

/// The kind of the (first) filter a step names.
fn filter_kind(model: &SemanticModel, held: &[Held]) -> Result<FilterKind, String> {
    held.first()
        .and_then(|(_, id)| model.filters.iter().find(|f| f.id == *id))
        .map(|f| f.kind.clone())
        .ok_or_else(|| "the filter is not in the model".to_owned())
}

/// A filter kind's name, for refusals.
const fn kind_name(kind: &FilterKind) -> &'static str {
    match kind {
        FilterKind::Members { .. } => "a member list",
        FilterKind::MemberRange { .. } => "a member range",
        FilterKind::Range { .. } => "a range",
        FilterKind::RelativeDate { .. } => "a relative date range",
        FilterKind::TopN { .. } => "a top-N filter",
        FilterKind::Condition { .. } => "a condition",
        FilterKind::Tuples { .. } => "a selection of marks",
        FilterKind::Other { .. } => "an uninterpreted filter",
    }
}

/// Replaces the held filters by the scenario's state of them (`None`: removed). Each keeps its
/// instance, stage, context flag, drivers and group under a scenario id.
fn replace(model: &mut SemanticModel, held: &[Held], id: &NodeId, kind: Option<&FilterKind>) {
    for (n, (ws_index, old)) in held.iter().enumerate() {
        let Some(ws) = model.worksheets.get_mut(*ws_index) else {
            continue;
        };
        ws.filters.retain(|f| f != old);
        let Some(kind) = kind else {
            continue;
        };
        let new_id = if held.len() == 1 {
            id.clone()
        } else {
            id.child(SCENARIO_FILTER, &n.to_string())
        };
        ws.filters.push(new_id.clone());
        ws.filters.sort();
        let Some(original) = model.filters.iter().find(|f| f.id == *old) else {
            continue;
        };
        let mut filter = original.clone();
        filter.id = new_id;
        filter.kind = kind.clone();
        model.filters.push(filter);
    }
    model.filters.sort_by(|a, b| a.id.cmp(&b.id));
}

/// The range a range step sets on a range filter whose included values are `current`.
fn range_kind(
    min: Option<&NativeValue>,
    max: Option<&NativeValue>,
    null_option: Option<RangeNullOption>,
    current: Option<&str>,
) -> Result<FilterKind, String> {
    if null_option == Some(RangeNullOption::NullValues) {
        return Ok(FilterKind::Range {
            min: None,
            max: None,
            included_values: Some("null".to_owned()),
        });
    }
    let (Some(min), Some(max)) = (min, max) else {
        return Err("a range step needs both bounds".to_owned());
    };
    let included = match (null_option, current) {
        (Some(RangeNullOption::NonNullValues), _) => "in-range",
        (Some(RangeNullOption::AllValues), _) => "in-range-or-null",
        (None, Some(c @ ("in-range" | "in-range-or-null"))) => c,
        (None, other) => {
            return Err(format!(
                "the filter keeps {other:?}: a range without a null option does not say which \
                 values it keeps"
            ));
        }
        (Some(RangeNullOption::NullValues), _) => "null",
    };
    Ok(FilterKind::Range {
        min: Some(range_bound(min)?),
        max: Some(range_bound(max)?),
        included_values: Some(included.to_owned()),
    })
}

/// A range bound as Tableau writes it: a number, or a date between `#`.
fn range_bound(value: &NativeValue) -> Result<String, String> {
    match value {
        NativeValue::Number(_) | NativeValue::Date { .. } | NativeValue::DateTime { .. } => {
            member(value)
        }
        other => Err(format!("the value {other:?} cannot bound a range")),
    }
}

/// The relative-date filter a relative-date step sets on a filter whose kind is `current`
/// (`docs/spikes/filters.md`, the relative-date step): the step's period, its range as the
/// periods it keeps counted from the anchor's, and its anchor; whether nulls are kept stays as
/// the filter has it, since a step does not say. A filter anchored at a date of its own keeps
/// its window only under a step that gives an anchor: whether Tableau keeps the filter's anchor
/// or counts from today under one that gives none is not established.
fn relative_date_kind(
    period: DatePeriod,
    range: DateRange,
    range_n: Option<i32>,
    anchor_date: Option<&NativeValue>,
    current: &FilterKind,
) -> Result<FilterKind, String> {
    let FilterKind::RelativeDate {
        anchor: saved_anchor,
        include_null,
        ..
    } = current
    else {
        return Err(format!(
            "the filter is not a relative date range: {}",
            kind_name(current)
        ));
    };
    let period = match period {
        DatePeriod::Years => "year",
        DatePeriod::Quarters => "quarter",
        DatePeriod::Months => "month",
        DatePeriod::Weeks => "week",
        DatePeriod::Days => "day",
        DatePeriod::Hours | DatePeriod::Minutes | DatePeriod::Seconds => {
            return Err(format!(
                "a relative date step in {period:?}: a window in hours, minutes or seconds \
                 reads NOW(), which is not planned"
            ));
        }
    };
    let count = || match range_n {
        Some(n) if n >= 1 => Ok(i64::from(n)),
        other => Err(format!(
            "a {range:?} step counts at least one period, not {other:?}"
        )),
    };
    let (first, last, to_date) = match range {
        DateRange::Current => (0, 0, false),
        DateRange::Last => (-1, -1, false),
        DateRange::Next => (1, 1, false),
        DateRange::LastN => (1 - count()?, 0, false),
        DateRange::NextN => (0, count()? - 1, false),
        DateRange::ToDate => (0, 0, true),
    };
    let anchor = match (anchor_date, saved_anchor) {
        (Some(value), _) => Some(step_anchor(value)?),
        (None, None) => None,
        (None, Some(saved)) => {
            return Err(format!(
                "the filter counts from {saved} and the step gives no anchor: whether Tableau \
                 keeps that anchor or counts from today is not established"
            ));
        }
    };
    Ok(FilterKind::RelativeDate {
        period: Some(period.to_owned()),
        first: Some(first),
        last: Some(last),
        anchor,
        include_future: Some(!to_date),
        include_null: *include_null,
    })
}

/// A step's anchor as a date, `YYYY-MM-DD`: a date, or a date and time at midnight.
fn step_anchor(value: &NativeValue) -> Result<String, String> {
    match value {
        NativeValue::Date { date } => Ok(date.clone()),
        NativeValue::DateTime { date_time } => match date_time.split_once('T') {
            Some((date, time)) if time.trim_start_matches(['0', ':', '.']).is_empty() => {
                Ok(date.to_owned())
            }
            _ => Err(format!(
                "the anchor {date_time} is not a date: a time of day is not planned"
            )),
        },
        other => Err(format!("the anchor {other:?} is not a date")),
    }
}

/// Whether selecting or clearing marks on `worksheet` changes what a worksheet computes other
/// than through a parameter or a filter action (which [`select_marks`] and [`clear_selection`]
/// account for target by target): an action of the worksheet that fires on a selection and is
/// none of those nor one that changes no data (a highlight, a URL, a navigation).
fn selection_changes_sets(model: &SemanticModel, worksheet: &str) -> bool {
    let Some(ws_id) = model
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .map(|w| &w.id)
    else {
        return true;
    };
    model.actions.iter().any(|a| {
        a.sources.contains(ws_id)
            && fires_on_click(a)
            && !matches!(
                a.action_type,
                ActionType::Parameter
                    | ActionType::Filter
                    | ActionType::Highlight
                    | ActionType::Url
                    | ActionType::Navigation
            )
    })
}

/// The parameter actions of `worksheet` that fire on a selection.
fn parameter_actions(model: &SemanticModel, worksheet: &str) -> Result<Vec<ActionInfo>, String> {
    let ws_id = model
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .map(|w| w.id.clone())
        .ok_or_else(|| format!("there is no worksheet `{worksheet}`"))?;
    let mut out = Vec::new();
    for action in &model.actions {
        if action.action_type != ActionType::Parameter || !action.sources.contains(&ws_id) {
            continue;
        }
        if fires_on_click(action) {
            out.push(action.clone());
        }
    }
    Ok(out)
}

/// Whether a click, selecting marks or clearing the selection, fires `action`: only an action
/// on select does. One on hover or from the tooltip menu does not; the workbook writes a menu
/// action with no activation type, and a click fired none of the six such actions captured,
/// while the typed actions on the same click fired.
fn fires_on_click(action: &ActionInfo) -> bool {
    action.activation == Some(Activation::Select)
}

/// The index of the parameter an action sets.
fn action_parameter(model: &SemanticModel, action: &ActionInfo) -> Result<usize, String> {
    let id = action
        .parameter
        .as_ref()
        .ok_or_else(|| format!("the parameter `{}` sets does not resolve", action.name))?;
    model
        .parameters
        .iter()
        .position(|p| p.field == *id)
        .ok_or_else(|| {
            format!(
                "the parameter {id} that `{}` sets is not in the model",
                action.name
            )
        })
}

/// The marks a scenario step selects: the field (by caption), its values, and the mode.
struct StepSelection<'a> {
    field: &'a str,
    values: &'a [NativeValue],
    mode: SelectionMode,
}

/// Whether `worksheet`'s marks carry a value of `source`: a use of the field on the rows or
/// columns shelf or on a marks-card channel. A parameter action whose source field the marks
/// do not carry sets nothing when they are selected (a capture shows it).
fn marks_carry(model: &SemanticModel, worksheet: &str, source: &ResolvedField) -> bool {
    let Some(ws) = model.worksheets.iter().find(|w| w.name == worksheet) else {
        return false;
    };
    ws.usages.iter().any(|u| {
        matches!(
            u.place,
            Place::Rows | Place::Columns | Place::Encoding { .. }
        ) && match (&u.field.field, &source.field) {
            (Some(a), Some(b)) => a == b,
            _ => u.field.reference.name == source.reference.name,
        }
    })
}

/// The value an action's `attr` takes from the step's own values, when the capture reports no
/// selection (Tableau drops a selection once a parameter action has taken it): exactly when the
/// action's source field is the step's field, the step replaces the selection, and its values
/// are one string for a string field or one JSON number for a numeric field.
fn step_value(
    model: &SemanticModel,
    action: &ActionInfo,
    step: &StepSelection<'_>,
) -> Result<NativeValue, String> {
    let source = action
        .source_field
        .as_ref()
        .ok_or_else(|| format!("`{}` names no source field", action.name))?;
    let declared = source.field.as_ref().and_then(|f| model.field(f));
    let caption = declared.map(|f| {
        f.caption
            .clone()
            .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&f.name))
    });
    if caption.as_deref() != Some(step.field) {
        return Err(format!(
            "the capture reports no selected mark, and `{}` takes {}, which the step does \
             not select by",
            action.name, source.reference.name
        ));
    }
    if step.mode != SelectionMode::Replace {
        return Err(format!(
            "the capture reports no selected mark, and a selection of mode {:?} leaves \
             marks the step does not name",
            step.mode
        ));
    }
    if !matches!(action.aggregation.as_deref(), None | Some("attr")) {
        return Err(format!(
            "the capture reports no selected mark, and `{}` combines the marks' values, \
             which the step does not give",
            action.name
        ));
    }
    let mut distinct: Vec<&NativeValue> = Vec::new();
    for v in step.values {
        if !distinct.contains(&v) {
            distinct.push(v);
        }
    }
    match distinct.as_slice() {
        [NativeValue::Null] => Err(format!(
            "the step selects a null value of {}",
            source.reference.name
        )),
        [one] => {
            let datatype = declared.and_then(|f| f.datatype.as_ref());
            match (datatype, one) {
                (Some(DataType::String), NativeValue::String(_))
                | (Some(DataType::Integer | DataType::Real), NativeValue::Number(_)) => {
                    Ok((*one).clone())
                }
                _ => {
                    let datatype = datatype.map_or("unknown", DataType::as_xml);
                    Err(format!(
                        "the capture reports no selected mark, and the step's value is the text \
                         Tableau shows for a `{datatype}` field, not its native value"
                    ))
                }
            }
        }
        other => Err(format!(
            "the step selects {} distinct values of {}, and what `attr` sets then is not \
             established",
            other.len(),
            source.reference.name
        )),
    }
}

/// Sets the parameter of each on-select parameter action of `worksheet` from the marks the
/// capture reports selected on it ([`selected_value`]), in the actions' order (by id); returns
/// the parameters set and where their values came from. An action whose source field the marks
/// do not carry sets nothing. When the capture reports no selection, a by-value step supplies
/// the value ([`step_value`]); a click is refused.
fn select_parameters(
    model: &mut SemanticModel,
    worksheet: &str,
    state: &EffectiveState,
    step: Option<&StepSelection<'_>>,
) -> Result<BTreeMap<NodeId, ParameterOrigin>, String> {
    let actions = parameter_actions(model, worksheet)?;
    if actions.is_empty() {
        return Ok(BTreeMap::new());
    }
    let selection = state.selections.iter().find(|s| s.worksheet == worksheet);
    if let Some(failure) = selection.and_then(|s| s.failure.as_ref()) {
        return Err(format!(
            "the selection on `{worksheet}` could not be read: {}",
            failure.message
        ));
    }
    let selection = selection.filter(|s| s.tables.iter().any(|t| !t.rows.is_empty()));
    let mut set = BTreeMap::new();
    for action in &actions {
        let source = action
            .source_field
            .as_ref()
            .ok_or_else(|| format!("`{}` names no source field", action.name))?;
        if !marks_carry(model, worksheet, source) {
            continue;
        }
        let index = action_parameter(model, action)?;
        if let Some(p) = model.parameters.get(index)
            && set.contains_key(&p.field)
        {
            return Err(format!(
                "several parameter actions of `{worksheet}` set {}, and which one Tableau \
                 applies last is not established",
                p.field
            ));
        }
        let (value, origin) = match selection {
            Some(selection) => (
                selected_value(model, action, selection)?,
                ParameterOrigin::Native,
            ),
            None => {
                let step = step
                    .ok_or_else(|| format!("{} `{worksheet}`", rfm_ir::oracle::NO_MARK_SELECTED))?;
                (step_value(model, action, step)?, ParameterOrigin::ShownText)
            }
        };
        let id = set_parameter_at(model, index, &value, origin)
            .map_err(|e| format!("`{}` cannot set its parameter: {e}", action.name))?;
        set.insert(id, origin);
    }
    Ok(set)
}

/// The value a parameter action takes from the selected marks: the values of its source field
/// (the selection's column of the same field instance) over every selected mark, combined by
/// the action's aggregation. `attr` takes the one value every mark has; `sum`, `min`, `max` and
/// `count` combine the non-null numbers. Several distinct values under `attr`, a null, no
/// number to combine and any other aggregation are refused: what Tableau does with them is
/// not established.
fn selected_value(
    model: &SemanticModel,
    action: &ActionInfo,
    selection: &SelectionState,
) -> Result<NativeValue, String> {
    let source = action
        .source_field
        .as_ref()
        .ok_or_else(|| format!("`{}` names no source field", action.name))?;
    let instance = rfm_ir::workbook::reference::unbracket(&source.reference.name);
    let datasource = source
        .field
        .as_ref()
        .and_then(|f| model.field(f))
        .map(|f| f.datasource.as_str());
    let mut values = Vec::new();
    for table in selection.tables.iter().filter(|t| !t.rows.is_empty()) {
        let at = table
            .columns
            .iter()
            .position(|c| {
                c.field_id.as_deref().is_some_and(|id| {
                    id.strip_prefix('[')
                        .and_then(|id| id.strip_suffix(']'))
                        .and_then(|id| id.split_once("].["))
                        .is_some_and(|(ds, name)| {
                            name == instance && datasource.is_none_or(|d| d == ds)
                        })
                })
            })
            .ok_or_else(|| {
                format!(
                    "the selected marks have no value of {}, which `{}` takes",
                    source.reference.name, action.name
                )
            })?;
        for row in &table.rows {
            let value = row
                .get(at)
                .ok_or_else(|| "a selected mark has fewer values than columns".to_owned())?;
            values.push(value.value.clone());
        }
    }
    if values.is_empty() {
        return Err(format!("no mark is selected on `{}`", selection.worksheet));
    }
    let aggregation = action.aggregation.as_deref().unwrap_or("attr");
    match aggregation {
        "attr" => {
            let mut distinct: Vec<&NativeValue> = Vec::new();
            for v in &values {
                if !distinct.contains(&v) {
                    distinct.push(v);
                }
            }
            match distinct.as_slice() {
                [NativeValue::Null] => Err(format!(
                    "the selected marks' value of {} is null",
                    source.reference.name
                )),
                [one] => Ok((*one).clone()),
                many => Err(format!(
                    "the selected marks have {} distinct values of {}, and what `attr` sets \
                     then is not established",
                    many.len(),
                    source.reference.name
                )),
            }
        }
        "sum" | "min" | "max" | "count" => {
            let numbers: Vec<&serde_json::Number> = values
                .iter()
                .filter_map(|v| match v {
                    NativeValue::Number(n) => Some(Ok(n)),
                    NativeValue::Null => None,
                    other => Some(Err(format!(
                        "`{aggregation}` of the selected marks' value {other:?} is not planned"
                    ))),
                })
                .collect::<Result<_, _>>()?;
            if aggregation == "count" {
                return Ok(NativeValue::Number(numbers.len().into()));
            }
            if numbers.is_empty() {
                return Err(format!(
                    "the selected marks have no value of {} to combine",
                    source.reference.name
                ));
            }
            combine(aggregation, &numbers).map(NativeValue::Number)
        }
        other => Err(format!(
            "the aggregation `{other}` of a parameter action is not planned"
        )),
    }
}

/// Numbers combined by `sum`, `min` or `max`: exactly when every one is an integer.
fn combine(
    aggregation: &str,
    numbers: &[&serde_json::Number],
) -> Result<serde_json::Number, String> {
    let integers: Option<Vec<i64>> = numbers.iter().map(|n| n.as_i64()).collect();
    if let Some(integers) = integers {
        let out = match aggregation {
            "sum" => integers
                .iter()
                .try_fold(0_i64, |a, b| a.checked_add(*b))
                .ok_or_else(|| "the sum of the selected marks' values overflows".to_owned())?,
            "min" => integers.iter().copied().min().unwrap_or_default(),
            _ => integers.iter().copied().max().unwrap_or_default(),
        };
        return Ok(out.into());
    }
    let reals: Vec<f64> = numbers
        .iter()
        .map(|n| n.as_f64().ok_or_else(|| format!("{n} is not a number")))
        .collect::<Result<_, _>>()?;
    let out = match aggregation {
        "sum" => reals.iter().sum(),
        "min" => reals.iter().copied().fold(f64::INFINITY, f64::min),
        _ => reals.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    };
    serde_json::Number::from_f64(out).ok_or_else(|| format!("{out} is not a finite number"))
}

/// Sets each parameter a selection step on `worksheet` changed (`changed`, by name, from the
/// capture's record of the step) to the value the capture reports after the scenario, checked
/// against its domain: what a selection does when a parameter action takes it and Tableau holds
/// no mark. Which parameters change, and to what, is read from the capture rather than derived
/// from the actions, because Tableau need not apply every action of the worksheet then (a
/// capture shows a selection through the Embedding API changing one of two, and a click on the
/// same mark both). No filter action applies: no mark is held. Refused when a parameter is not
/// one a parameter action of `worksheet` sets, or a later step sets it, so that the reported
/// value is not the step's.
fn take_parameters(
    model: &mut SemanticModel,
    worksheet: &str,
    changed: &[String],
    state: &EffectiveState,
    later: &[Step],
    by_action: &mut BTreeMap<NodeId, ParameterOrigin>,
) -> Result<(), String> {
    let actions = parameter_actions(model, worksheet)?;
    let mut set = BTreeSet::new();
    for action in &actions {
        let index = action_parameter(model, action)?;
        if let Some(p) = model.parameters.get(index) {
            set.insert(
                p.caption
                    .clone()
                    .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&p.name).to_owned()),
            );
        }
    }
    for name in changed {
        if !set.contains(name) {
            return Err(format!(
                "the capture reports that the selection changed `{name}`, which no parameter \
                 action of `{worksheet}` sets"
            ));
        }
        if later
            .iter()
            .any(|s| matches!(s, Step::SetParameter { name: n, .. } if n == name))
        {
            return Err(format!(
                "a later step sets `{name}`, so the value the capture reports is not the one the \
                 selection on `{worksheet}` set"
            ));
        }
        let captured = state
            .parameters
            .iter()
            .find(|p| p.name == *name)
            .ok_or_else(|| format!("the capture reports no value of the parameter `{name}`"))?;
        set_parameter(model, name, &captured.value.value, by_action)?;
    }
    Ok(())
}

/// Checks that each parameter a parameter action set has the value the capture reports for it
/// after the scenario: the action's rule, proved on every capture planned.
fn check_parameters(
    model: &SemanticModel,
    set: &BTreeMap<NodeId, ParameterOrigin>,
    state: &EffectiveState,
) -> Result<(), String> {
    for (id, origin) in set {
        let Some(parameter) = model.parameters.iter().find(|p| p.field == *id) else {
            continue;
        };
        let name = parameter
            .caption
            .clone()
            .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&parameter.name).to_owned());
        let captured = state
            .parameters
            .iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("the capture reports no value of the parameter `{name}`"))?;
        let datatype = parameter
            .datatype
            .clone()
            .ok_or_else(|| format!("the parameter `{name}` has no data type"))?;
        let planned = parameter
            .value
            .as_deref()
            .and_then(|v| value_key(v, &datatype));
        let reported = parameter_literal(&captured.value.value, &datatype)
            .ok()
            .and_then(|v| value_key(&v, &datatype));
        if planned.is_none() || planned != reported {
            return Err(format!(
                "a parameter action set `{name}` to {}, and Tableau reports {:?}{}",
                parameter.value.as_deref().unwrap_or("no value"),
                captured.value.formatted,
                origin.refusal_suffix()
            ));
        }
    }
    Ok(())
}

/// Clears the selection on a worksheet: every filter its on-select filter actions set goes to
/// all members, which the planner reads through the actions' clearing option, unless the
/// actions keep the last selection. A filter that is an action input of `inputs` is not
/// rewritten: its state in `out` is what the clearing rule keeps
/// ([`rfm_plan::template::cleared_state`]). True when a filter was rewritten.
fn clear_selection(
    model: &mut SemanticModel,
    inputs: &[PlanInput],
    deviation: Option<Deviation>,
    worksheet: &str,
    id: &NodeId,
    leave_released: &BTreeSet<&str>,
    out: &mut State,
) -> Result<bool, String> {
    let ws_id = model
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .map(|w| w.id.clone())
        .ok_or_else(|| format!("there is no worksheet `{worksheet}`"))?;
    let mut set = Vec::new();
    for action in &model.actions {
        if action.action_type != ActionType::Filter || !action.sources.contains(&ws_id) {
            continue;
        }
        if !fires_on_click(action) {
            continue;
        }
        match action.clearing {
            Some(ActionClearing::KeepFiltered) => continue,
            Some(_) => {}
            None => {
                return Err(format!(
                    "the filter action `{}` does not say what clearing the selection does",
                    action.name
                ));
            }
        }
        set.extend(action.filters.iter().cloned());
        set.extend(
            model
                .filters
                .iter()
                .filter(|f| f.drivers.actions.contains(&action.id))
                .map(|f| f.id.clone()),
        );
    }
    set.sort();
    set.dedup();
    let mut held = Vec::new();
    let mut cleared = Vec::new();
    // A stale filter of an action beside its current one keeps its saved state: the action does
    // not set it.
    for filter in model
        .filters
        .iter()
        .filter(|f| set.contains(&f.id) && !rfm_plan::template::stale_action_filter(model, f))
    {
        let input = rfm_plan::template::filter_input_id(model, filter);
        if input
            .as_deref()
            .is_some_and(|id| leave_released.contains(id))
        {
            continue;
        }
        let foreign = filter.drivers.actions.iter().any(|a| {
            model
                .actions
                .iter()
                .find(|x| x.id == *a)
                .is_none_or(|x| !x.sources.contains(&ws_id))
        });
        if foreign {
            return Err(
                "a filter it clears is also set by an action from another worksheet".to_owned(),
            );
        }
        let FilterScope::Worksheet { worksheet: target } = &filter.scope else {
            continue;
        };
        let input = input.filter(|input| {
            inputs
                .iter()
                .any(|i| matches!(i, PlanInput::Filter { id, .. } if id == input))
        });
        if input.is_none() && filter.id.kind() == ACTION_FILTER.as_str() {
            // Added for an action with nothing selected: it keeps every row already.
            continue;
        }
        if let Some(input) = input {
            cleared.push((
                input,
                rfm_plan::template::cleared_state(model, filter, deviation)?,
            ));
            continue;
        }
        if let Some(i) = model
            .worksheets
            .iter()
            .position(|w| w.id == *target && w.filters.contains(&filter.id))
        {
            held.push((i, filter.id.clone()));
        }
    }
    let all = FilterKind::Members {
        mode: MemberMode::All,
        members: Vec::new(),
        ranges: Vec::new(),
    };
    for (input, predicate) in cleared {
        out.insert(input, predicate.into());
    }
    let rewrites = !held.is_empty();
    for (n, one) in held.into_iter().enumerate() {
        replace(
            model,
            &[one],
            &id.child(SCENARIO_FILTER, &n.to_string()),
            Some(&all),
        );
    }
    Ok(rewrites)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::oracle::{DataValue, ParameterValue};
    use serde_json::json;

    fn step_value_model(datatype: DataType, members: &[&str]) -> SemanticModel {
        let source =
            json!({ "reference": { "datasource": "ds", "name": "[F]" }, "field": "fld:ds/F" });
        serde_json::from_value(json!({
            "workbook": "wb:w",
            "datasources": [],
            "fields": [{
                "id": "fld:ds/F", "datasource": "ds", "name": "[F]",
                "kind": "physical", "datatype": datatype, "reachable": true,
            }],
            "instances": [],
            "filters": [],
            "worksheets": [{
                "id": "ws:W", "name": "W", "visibility": { "visible": true },
                "grain": { "complete": true },
                "usages": [{ "place": { "kind": "rows" }, "field": source }],
            }],
            "actions": [{
                "id": "action:choose", "name": "Set choice",
                "actionType": "parameter", "activation": "select", "sources": ["ws:W"],
                "parameter": "fld:Parameters/Choice", "aggregation": "attr",
                "sourceField": source,
            }],
            "parameters": [{
                "field": "fld:Parameters/Choice", "source": "param:Choice", "name": "[Choice]",
                "datatype": datatype, "domainType": "list", "members": members,
            }],
        }))
        .unwrap()
    }

    fn apply_step_value(
        model: &SemanticModel,
        value: NativeValue,
        reported: NativeValue,
    ) -> Result<SemanticModel, ScenarioError> {
        let steps = [Step::SelectMarks {
            worksheet: "W".into(),
            field: "F".into(),
            values: vec![value],
            mode: SelectionMode::Replace,
        }];
        let state = EffectiveState {
            active_sheet: "W".into(),
            story_point: None,
            parameters: vec![ParameterValue {
                name: "Choice".into(),
                value: DataValue::new(reported, "captured"),
            }],
            selections: Vec::new(),
            filters: Vec::new(),
            highlights: None,
        };
        apply_captured(model, "s", &steps, Some(&state), None)
    }

    #[test]
    fn step_values_refuse_a_boolean_source_for_a_parameter() {
        let model = step_value_model(DataType::Boolean, &["true", "false"]);
        let error = apply_step_value(
            &model,
            NativeValue::String("True".into()),
            NativeValue::Boolean(true),
        )
        .unwrap_err();
        assert_eq!(
            error.reason,
            "the capture reports no selected mark, and the step's value is the text Tableau \
             shows for a `boolean` field, not its native value"
        );
    }

    #[test]
    fn step_values_refuse_a_null_step_value_for_a_parameter() {
        let model = step_value_model(DataType::String, &[r#""N""#]);
        let error = apply_step_value(&model, NativeValue::Null, NativeValue::String("N".into()))
            .unwrap_err();
        assert_eq!(error.reason, "the step selects a null value of [F]");
    }

    #[test]
    fn step_values_accept_a_json_integer_for_a_parameter() {
        let model = step_value_model(DataType::Integer, &["11", "12"]);
        let twelve = NativeValue::Number(12.into());
        let applied = apply_step_value(&model, twelve.clone(), twelve).unwrap();
        assert_eq!(applied.parameters[0].value.as_deref(), Some("12"));
    }

    #[test]
    fn step_values_explain_a_parameter_domain_refusal_for_shown_text() {
        let mut model = step_value_model(DataType::String, &[r#""N""#]);
        model.fields[0].aliases.insert("N".into(), "North".into());
        let error = apply_step_value(
            &model,
            NativeValue::String("North".into()),
            NativeValue::String("N".into()),
        )
        .unwrap_err();
        assert_eq!(
            error.reason,
            "`Set choice` cannot set its parameter: String(\"North\") is not a member of the \
             parameter's list, from the step's shown text (an alias differs from the member)"
        );
    }
}
