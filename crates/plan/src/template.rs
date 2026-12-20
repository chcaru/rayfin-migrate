//! Query modules read by state: which variant of a worksheet's module serves a state of its
//! inputs, the query it renders, and the states a module is checked under.
//!
//! A *state* gives each input of a module a value, keyed by the input's id
//! ([`PlanInput::id`]). [`select`] picks the variant that applies to it and [`render`] writes
//! its query, or names why it has none; both follow the contract of [`QueryModule`]. The planner builds a module by planning
//! the worksheet under each state that can change its query (`planner/variants.rs`); the
//! [`conformance_states`] are the states a module is then checked under, against the planner
//! itself.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::plan::{
    BinaryOperator, CompareOutcome, DataPlan, FilterPredicate, FilterShape, FilterSource,
    FusedMember, FusedModule, FusedVariant, InputTest, InputValue, Literal, ModuleInput,
    ModuleStatus, ParameterDomain, ParameterEffectKind, PlanInput, QueryModule, QueryTemplate,
    QueryVariant, ScalarType, SlotForm, TemplateSegment, VariantCase,
};
use rfm_ir::semantic::{MeasureDomain, SemanticModel};
use serde::Serialize;

use crate::dax::{self, DaxError};
use crate::expr::{clock_id, compare, parse_value, scalar_type};
use crate::literal::format_real;
use crate::names::NameMap;
use crate::planner::{Clock, Experiments, PlanOptions};

/// A value for each input, by input id: a parameter's or the clock's literal, a filter's
/// predicate.
pub type State = BTreeMap<String, InputValue>;

/// The most values a filter input's state holds and is still served (a tuple counts each of
/// its values): above it the state is unserved, as `filterSize`, because the query's text
/// grows with it (`docs/spikes/filters.md`, "Slot forms").
pub const MAX_FILTER_VALUES: usize = 10_000;

/// The most values a generated string list holds ([`many_value`]): its index is written in
/// five digits.
pub const MAX_MANY_STRINGS: usize = 100_000;

/// The most values of one domain enumerated one by one.
pub const MAX_ENUMERATED: usize = 256;

/// A value as a Tableau literal, the text a parameter's value is recorded as: a string in
/// double quotes (a backslash and a double quote escaped by a backslash, as the workbook writes
/// them), a number, `true` or `false`, `#YYYY-MM-DD#`, `#YYYY-MM-DD HH:MM:SS#`. `None` for null,
/// which no parameter holds.
#[must_use]
pub fn value_text(value: &Literal) -> Option<String> {
    Some(match value {
        Literal::Null => return None,
        Literal::Boolean { value } => value.to_string(),
        Literal::Integer { value } => value.to_string(),
        Literal::Real { value } => value.clone(),
        Literal::String { value } => {
            format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
        }
        Literal::Date { value } => format!("#{value}#"),
        Literal::DateTime { value } => format!("#{}#", value.replacen('T', " ", 1)),
    })
}

/// The text of a string parameter's value, member or bound as the workbook writes it and
/// [`value_text`] writes it; `None` when it is not one.
#[must_use]
pub fn string_value(text: &str) -> Option<String> {
    match parse_value(text, rfm_ir::plan::ScalarType::String)? {
        Literal::String { value } => Some(value),
        _ => None,
    }
}

/// `model` in `state`: each parameter the state names set to the state's value.
///
/// # Errors
///
/// When the state names an input that is not a parameter of the model, or a value is not one
/// of the parameter's type.
pub fn with_state(model: &SemanticModel, state: &State) -> Result<SemanticModel, String> {
    let mut out = model.clone();
    for (input, value) in state {
        let parameter = out
            .parameters
            .iter_mut()
            .find(|p| p.field.as_str() == input)
            .ok_or_else(|| format!("{input} is not a parameter"))?;
        let value = value
            .literal()
            .ok_or_else(|| format!("{input}: a parameter's value is a literal"))?;
        let t = parameter
            .datatype
            .as_ref()
            .and_then(scalar_type)
            .ok_or_else(|| format!("{input} has no plan type"))?;
        let text =
            value_text(value).ok_or_else(|| format!("{input}: a parameter is never null"))?;
        if parse_value(&text, t).as_ref() != Some(value) {
            return Err(format!("{input}: {text} is not a value of type {t:?}"));
        }
        parameter.value = Some(text);
    }
    Ok(out)
}

/// `model` and `options` in `state`: each parameter the state names set as [`with_state`]
/// sets it, each filter input's state written on every filter it sets ([`with_filters`]), and
/// the clock set to the reading the state gives `clock:NOW`, or else to the date it gives
/// `clock:TODAY` at the time of day of the options' reading (midnight without one).
///
/// # Errors
///
/// As [`with_state`] and [`with_filters`]; when a reading is not a value of its input's type,
/// or the state's `clock:TODAY` is not the date of its `clock:NOW`.
pub fn in_state(
    model: &SemanticModel,
    options: &PlanOptions,
    state: &State,
) -> Result<(SemanticModel, PlanOptions), String> {
    crate::work::count(|w| w.states_entered += 1);
    let (today_id, now_id) = (clock_id("TODAY"), clock_id("NOW"));
    let mut parameters = State::new();
    let mut filters = BTreeMap::new();
    for (id, value) in state {
        match value {
            InputValue::Filter(p) => {
                filters.insert(id.as_str(), p);
            }
            InputValue::Value(_) => {
                parameters.insert(id.clone(), value.clone());
            }
        }
    }
    let bad = |id: &rfm_ir::NodeId| format!("{id}: not a reading of its type");
    let today = parameters
        .remove(today_id.as_str())
        .map(|v| v.literal().cloned().ok_or_else(|| bad(&today_id)))
        .transpose()?;
    let now = parameters
        .remove(now_id.as_str())
        .map(|v| v.literal().cloned().ok_or_else(|| bad(&now_id)))
        .transpose()?;
    let reading = match (&now, &today) {
        (Some(n @ Literal::DateTime { .. }), _) => {
            Some(Clock::from_literal(n).ok_or_else(|| bad(&now_id))?)
        }
        (Some(_), _) => return Err(bad(&now_id)),
        (None, Some(d @ Literal::Date { .. })) => {
            let day = Clock::from_literal(d).ok_or_else(|| bad(&today_id))?;
            Some(options.reading().map_or(day, |r| r.on(day)))
        }
        (None, Some(_)) => return Err(bad(&today_id)),
        (None, None) => None,
    };
    let mut options = *options;
    if let Some(reading) = reading {
        if let Some(d) = &today
            && *d
                != (Literal::Date {
                    value: reading.date(),
                })
        {
            return Err(format!("{today_id} is not the date of {now_id}"));
        }
        options = options.reading_at(reading);
    }
    let model = crate::with_action_filters(model);
    let mut out = with_state(&model, &parameters)?;
    with_filters(&mut out, &filters)?;
    Ok((out, options))
}

/// A model and options put in a state ([`in_state`]), or why they cannot be.
pub type InState = Result<(SemanticModel, PlanOptions), String>;

/// A model put in states ([`in_state`]), each state entered once while it is among the last
/// [`Entered::KEPT`] entered: the worksheets of a workbook share most of their inputs' states (a
/// filter control shared by every worksheet of a data source gives each the same states), and
/// entering a state copies the model.
pub struct Entered<'m> {
    model: &'m SemanticModel,
    options: PlanOptions,
    kept: std::cell::RefCell<std::collections::VecDeque<(State, std::rc::Rc<InState>)>>,
}

impl<'m> Entered<'m> {
    /// The most states kept: more than one worksheet's module is built under
    /// (`planner/variants.rs`), so that the next worksheet with the same inputs finds them.
    pub const KEPT: usize = 64;

    /// `model` under `options`, in no state yet.
    #[must_use]
    pub fn new(model: &'m SemanticModel, options: &PlanOptions) -> Self {
        Self {
            model,
            options: *options,
            kept: std::cell::RefCell::default(),
        }
    }

    /// The model, in no state.
    #[must_use]
    pub fn model(&self) -> &'m SemanticModel {
        self.model
    }

    /// The model in `state`, as [`in_state`] gives it.
    pub fn get(&self, state: &State) -> std::rc::Rc<InState> {
        if let Some((_, hit)) = self.kept.borrow().iter().find(|(s, _)| s == state) {
            return std::rc::Rc::clone(hit);
        }
        let entered = std::rc::Rc::new(in_state(self.model, &self.options, state));
        let mut kept = self.kept.borrow_mut();
        if kept.len() == Self::KEPT {
            kept.pop_front();
        }
        kept.push_back((state.clone(), std::rc::Rc::clone(&entered)));
        entered
    }
}

/// Each filter input's state in `filters` written on every filter of `model` it sets, as the
/// filter kind that keeps what the state keeps; the filter's saved kind kept
/// ([`rfm_ir::semantic::FilterInfo::saved`]), so that the filter reads the same input in every
/// state. The state is normalised first ([`dax::normalised`]).
///
/// # Errors
///
/// When a state names no filter input of the model, does not normalise, or is not one of the
/// input's shape.
pub fn with_filters(
    model: &mut SemanticModel,
    filters: &BTreeMap<&str, &FilterPredicate>,
) -> Result<(), String> {
    let mut written = BTreeSet::new();
    let mut kinds = Vec::new();
    let mut asked = crate::planner::FilterInputs::new(model);
    for (k, filter) in model.filters.iter().enumerate() {
        if !filters
            .keys()
            .any(|id| crate::planner::could_set(filter, id))
        {
            continue;
        }
        let Some((id, shape)) = asked.of(filter) else {
            continue;
        };
        let Some(state) = filters.get(id.as_str()) else {
            continue;
        };
        let state = if let Some(members) = measure_names_input_members(model, &filter.id, &id) {
            match state {
                FilterPredicate::All | FilterPredicate::Empty => {}
                FilterPredicate::In { ranges, .. } | FilterPredicate::NotIn { ranges, .. }
                    if ranges.is_empty() => {}
                _ => return Err(format!("{id}: a Measure Names input only takes member ids")),
            }
            let ids = match measure_names_state(state, &members) {
                MeasureNamesState::All => members,
                MeasureNamesState::In(ids) => ids,
                MeasureNamesState::Empty => Vec::new(),
            };
            if ids.is_empty() {
                FilterPredicate::Empty
            } else {
                FilterPredicate::members(
                    ids.into_iter()
                        .map(|value| Literal::String { value })
                        .collect(),
                )
            }
        } else {
            dax::normalised(state).map_err(|reason| format!("{id}: {reason}"))?
        };
        let kind = crate::planner::state_kind(shape, &state).map_err(|r| format!("{id}: {r}"))?;
        kinds.push((k, kind));
        written.insert(id);
    }
    if let Some(id) = filters
        .keys()
        .find(|id| !written.contains(**id) && !crate::planner::is_unserved_action_input(id))
    {
        return Err(format!("{id} is not a filter input of the workbook"));
    }
    for (k, kind) in kinds {
        if let Some(filter) = model.filters.get_mut(k) {
            let saved = std::mem::replace(&mut filter.kind, kind);
            filter.saved.get_or_insert(saved);
        }
    }
    Ok(())
}

fn measure_names_input_members(
    model: &SemanticModel,
    filter: &NodeId,
    id: &str,
) -> Option<Vec<String>> {
    if id.strip_prefix("control:") != Some(filter.as_str()) {
        return None;
    }
    let MeasureDomain::Listed(domain) = &model.measure_domain(filter)?.domain else {
        return None;
    };
    Some(
        domain
            .members
            .iter()
            .map(|member| member.id.clone())
            .collect(),
    )
}

/// The input `id` of `inputs` (a plan's).
#[must_use]
pub fn input<'a>(inputs: &'a [PlanInput], id: &str) -> Option<&'a PlanInput> {
    inputs.iter().find(|i| i.id() == id)
}

/// The inputs of `module`, from `inputs` (its plan's).
///
/// # Errors
///
/// When the module reads an input the plan does not have.
pub fn module_inputs<'a>(
    inputs: &'a [PlanInput],
    module: &QueryModule,
) -> Result<Vec<&'a PlanInput>, String> {
    module
        .inputs
        .iter()
        .map(|m| {
            input(inputs, &m.input)
                .ok_or_else(|| format!("{} is not an input of the plan", m.input))
        })
        .collect()
}

/// The state of `model` for the inputs of `module` (described by `inputs`, its plan's): each
/// parameter's recorded value, and the clock's reading the plan was made under.
///
/// # Errors
///
/// When an input is not one of the plan's, or its value cannot be read.
pub fn state_of(
    model: &SemanticModel,
    inputs: &[PlanInput],
    module: &QueryModule,
) -> Result<State, String> {
    let inputs: Vec<PlanInput> = module_inputs(inputs, module)?
        .into_iter()
        .cloned()
        .collect();
    state(model, &inputs)
}

/// The state of `model` for every input of `inputs`: each parameter's recorded value, and each
/// clock's reading the plan was made under.
///
/// # Errors
///
/// When an input's value cannot be read.
pub fn state(model: &SemanticModel, inputs: &[PlanInput]) -> Result<State, String> {
    let mut out = State::new();
    for input in inputs {
        let (id, parameter, value_type) = match input {
            PlanInput::Parameter {
                id,
                parameter,
                value_type,
                ..
            } => (id, parameter, value_type),
            PlanInput::Clock { id, default, .. } => {
                out.insert(id.clone(), default.clone().into());
                continue;
            }
            PlanInput::Filter {
                id,
                value_types,
                source,
                ..
            } => {
                out.insert(
                    id.clone(),
                    filter_state(model, id, value_types, source)?.into(),
                );
                continue;
            }
        };
        let value = model
            .parameter(parameter)
            .and_then(|p| p.value.as_deref())
            .and_then(|v| parse_value(v, *value_type))
            .ok_or_else(|| format!("{id} has no value of type {value_type:?}"))?;
        out.insert(id.clone(), value.into());
    }
    Ok(out)
}

/// The state of a filter input in `model`: what the first filter it sets keeps, normalised.
fn filter_state(
    model: &SemanticModel,
    id: &str,
    value_types: &[ScalarType],
    source: &FilterSource,
) -> Result<FilterPredicate, String> {
    let FilterSource::Control { filters, .. } = source else {
        return action_state(model, id, value_types);
    };
    let filter = filters
        .first()
        .and_then(|f| model.filter(f))
        .ok_or_else(|| format!("{id} sets no filter of the model"))?;
    if let Some(members) = measure_names_input_members(model, &filter.id, id) {
        return measure_names_kind_state(&filter.kind, &members)
            .map(MeasureNamesState::predicate)
            .ok_or_else(|| format!("{id} has no Measure Names member state"));
    }
    let t = *value_types
        .first()
        .ok_or_else(|| format!("{id} has no value type"))?;
    let keeps = crate::planner::kind_keeps(model, filter, &filter.kind, t, None)
        .map_err(|(_, message)| format!("{id}: {message}"))?;
    dax::normalised(&keeps.unwrap_or(FilterPredicate::All)).map_err(|r| format!("{id}: {r}"))
}

/// The state of the action input `id` in `model` (with its action filters,
/// [`crate::with_action_filters`]): the state written on its filter, or else what its action's
/// clearing rule keeps in the saved state. The input of a selection the plan does not apply
/// ([`crate::is_unserved_action_input`]) sets no filter: `all`, the state with no selection.
fn action_state(
    model: &SemanticModel,
    id: &str,
    value_types: &[ScalarType],
) -> Result<FilterPredicate, String> {
    if crate::planner::is_unserved_action_input(id) {
        return Ok(FilterPredicate::All);
    }
    let model = crate::with_action_filters(model);
    let filter = model
        .filters
        .iter()
        .find(|f| {
            crate::planner::could_set(f, id)
                && crate::planner::filter_input(&model, f).is_some_and(|(i, _)| i == id)
        })
        .ok_or_else(|| format!("{id} sets no filter of the model"))?;
    let keeps = if filter.saved.is_some() {
        Some(crate::planner::written_keeps(&filter.kind, value_types)?)
    } else {
        crate::planner::clearing_keeps(&model, filter, None)
            .map_err(|(_, m)| format!("{id}: {m}"))?
    };
    dax::normalised(&keeps.unwrap_or(FilterPredicate::All)).map_err(|r| format!("{id}: {r}"))
}

/// As [`state_of`], with each filter input's state taken from `filters` (a scenario's, which
/// sets them) or else its default, never read from the model.
///
/// # Errors
///
/// As [`state_of`] for parameters and the clock; when a state in `filters` is not a filter's.
pub fn state_with(
    model: &SemanticModel,
    inputs: &[PlanInput],
    module: &QueryModule,
    filters: &State,
) -> Result<State, String> {
    let mut out = State::new();
    for input in module_inputs(inputs, module)? {
        let PlanInput::Filter { id, default, .. } = input else {
            continue;
        };
        let state = match filters.get(id) {
            Some(InputValue::Filter(p)) => p.clone(),
            Some(InputValue::Value(_)) => {
                return Err(format!("{id}: a filter's state is a predicate"));
            }
            None => default.clone(),
        };
        out.insert(id.clone(), state.into());
    }
    let mut others = module.clone();
    others.inputs.retain(|m| !out.contains_key(&m.input));
    out.extend(state_of(model, inputs, &others)?);
    Ok(out)
}

/// Each filter input of `inputs` at its state in the workbook's saved state.
#[must_use]
pub fn filter_defaults(inputs: &[PlanInput]) -> State {
    inputs
        .iter()
        .filter_map(|i| match i {
            PlanInput::Filter { id, default, .. } => Some((id.clone(), default.clone().into())),
            PlanInput::Parameter { .. } | PlanInput::Clock { .. } => None,
        })
        .collect()
}

/// The id of the filter input that sets `filter` of `model`, when one does (a filter control's
/// filter, as the planner reads it).
#[must_use]
pub fn filter_input_id(
    model: &SemanticModel,
    filter: &rfm_ir::semantic::FilterInfo,
) -> Option<String> {
    crate::planner::filter_input(model, filter).map(|(id, _)| id)
}

/// The fields of the action input that sets `filter` of `model` (with its action filters,
/// [`crate::with_action_filters`]), in the order of the input's tuples: `None` when no action
/// input sets it.
#[must_use]
pub fn action_input_fields(
    model: &SemanticModel,
    filter: &rfm_ir::semantic::FilterInfo,
) -> Option<Vec<rfm_ir::NodeId>> {
    crate::planner::action_input(model, filter)
        .map(|(_, fields)| fields.iter().map(|f| f.id.clone()).collect())
}

/// The fields of the action input that sets `filter` of `model`, as
/// [`action_input_fields`], each with the derivation of it that the action's tuples hold: the
/// field as it is, or the date part or truncation an action on all fields filters on.
#[must_use]
pub fn action_input_levels(
    model: &SemanticModel,
    filter: &rfm_ir::semantic::FilterInfo,
) -> Option<Vec<rfm_ir::semantic::FieldLevel>> {
    crate::planner::action_input(model, filter).map(|(_, fields)| {
        fields
            .iter()
            .map(|f| rfm_ir::semantic::FieldLevel {
                field: f.id.clone(),
                derivation: f.derivation.clone(),
            })
            .collect()
    })
}

/// Whether `filter` of `model` is on a generated action field left from an earlier version of
/// an action it names, built from other fields than the action's now, on a target that also
/// holds the action's current field: the planner reads it at its saved state, as a filter no
/// selection sets (`docs/spikes/filters.md`, ninth pass).
#[must_use]
pub fn stale_action_filter(model: &SemanticModel, filter: &rfm_ir::semantic::FilterInfo) -> bool {
    crate::planner::stale_action_filter(model, filter)
}

/// The state of an action input over values of `value_types` (one per field, in the input's
/// order) that keeps the selected marks' `tuples` (members as a filter writes them, `%null%`
/// for null; one per field, in the same order), normalised: `in` of the members for one field,
/// `tuples` for several, `empty` for no mark.
///
/// # Errors
///
/// A tuple of another width, and a member that is not a value of its type.
pub fn selection_state(
    value_types: &[ScalarType],
    tuples: &[Vec<String>],
) -> Result<FilterPredicate, String> {
    let kind = if value_types.len() == 1 {
        let mut members = Vec::new();
        for tuple in tuples {
            let [member] = tuple.as_slice() else {
                return Err("a tuple of another width than the action's fields".to_owned());
            };
            members.push(member.clone());
        }
        rfm_ir::semantic::FilterKind::Members {
            mode: rfm_ir::semantic::MemberMode::Include,
            members,
            ranges: Vec::new(),
        }
    } else {
        rfm_ir::semantic::FilterKind::Tuples {
            fields: Vec::new(),
            tuples: tuples.to_vec(),
            exclude: false,
        }
    };
    crate::planner::written_keeps(&kind, value_types)
}

/// The state of the action input that sets `filter` of `model` once the selection on the
/// action's source is cleared: what the action's clearing rule keeps (show all values:
/// [`FilterPredicate::All`]; exclude all values: [`FilterPredicate::Empty`]), as the saved state
/// reads it under `deviation`.
///
/// # Errors
///
/// A filter no action input sets, and an action whose clearing rule is not known.
pub fn cleared_state(
    model: &SemanticModel,
    filter: &rfm_ir::semantic::FilterInfo,
    deviation: Option<crate::Deviation>,
) -> Result<FilterPredicate, String> {
    if crate::planner::action_input(model, filter).is_none() {
        return Err(format!("{} is not set by an action input", filter.id));
    }
    let mut cleared = filter.clone();
    cleared.kind = rfm_ir::semantic::FilterKind::Members {
        mode: rfm_ir::semantic::MemberMode::All,
        members: Vec::new(),
        ranges: Vec::new(),
    };
    cleared.saved = None;
    let keeps = crate::planner::clearing_keeps(model, &cleared, deviation)
        .map_err(|(_, m)| format!("{}: {m}", filter.id))?;
    Ok(keeps.unwrap_or(FilterPredicate::All))
}

/// What `kind`, written on `filter` of `model`, keeps over values of type `t`, as the state of
/// the filter input that sets the filter: normalised, [`FilterPredicate::All`] when it keeps
/// every row.
///
/// # Errors
///
/// When the filter is not set by an input, or the kind is not one the input's shape takes.
pub fn kind_state(
    model: &SemanticModel,
    filter: &rfm_ir::semantic::FilterInfo,
    kind: &rfm_ir::semantic::FilterKind,
    t: ScalarType,
    deviation: Option<crate::Deviation>,
) -> Result<FilterPredicate, String> {
    let (id, shape) = crate::planner::filter_input(model, filter)
        .ok_or_else(|| format!("{} is not set by a filter input", filter.id))?;
    let keeps = crate::planner::kind_keeps(model, filter, kind, t, deviation)
        .map_err(|(_, message)| format!("{id}: {message}"))?;
    let state = dax::normalised(&keeps.unwrap_or(FilterPredicate::All))
        .map_err(|r| format!("{id}: {r}"))?;
    crate::planner::state_kind(shape, &state).map_err(|r| format!("{id}: {r}"))?;
    Ok(state)
}

/// A Measure Names selection, in the control's domain order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeasureNamesState {
    /// Every member is selected.
    All,
    /// A nonempty proper subset of the domain is selected.
    In(Vec<String>),
    /// No member is selected.
    Empty,
}

impl MeasureNamesState {
    /// The canonical input predicate for the selection.
    #[must_use]
    pub fn predicate(self) -> FilterPredicate {
        match self {
            Self::All => FilterPredicate::All,
            Self::Empty => FilterPredicate::Empty,
            Self::In(ids) => FilterPredicate::members(
                ids.into_iter()
                    .map(|value| Literal::String { value })
                    .collect(),
            ),
        }
    }
}

/// Normalises a Measure Names selection against the domain's ids, in domain order.
#[must_use]
pub fn measure_names_state(state: &FilterPredicate, members: &[String]) -> MeasureNamesState {
    let (values, include) = match state {
        FilterPredicate::All => return MeasureNamesState::All,
        FilterPredicate::In { values, ranges } if ranges.is_empty() => (values, true),
        FilterPredicate::NotIn { values, ranges } if ranges.is_empty() => (values, false),
        _ => return MeasureNamesState::Empty,
    };
    if !include && values.is_empty() {
        return MeasureNamesState::All;
    }
    let ids: BTreeSet<&str> = values
        .iter()
        .filter_map(|value| match value {
            Literal::String { value } => Some(value.as_str()),
            _ => None,
        })
        .collect();
    let selected: Vec<String> = members
        .iter()
        .filter(|id| ids.contains(id.as_str()) == include)
        .cloned()
        .collect();
    if selected.is_empty() {
        MeasureNamesState::Empty
    } else if selected.len() == members.len() {
        MeasureNamesState::All
    } else {
        MeasureNamesState::In(selected)
    }
}

/// The state a Measure Names filter kind holds. Its member strings are Tableau field ids.
pub(crate) fn measure_names_kind_state(
    kind: &rfm_ir::semantic::FilterKind,
    domain: &[String],
) -> Option<MeasureNamesState> {
    use rfm_ir::semantic::{FilterKind, MemberMode};
    use rfm_ir::workbook::reference::unescape_member;

    let FilterKind::Members {
        mode,
        members,
        ranges,
    } = kind
    else {
        return None;
    };
    if !ranges.is_empty() {
        return None;
    }
    let values = || {
        members
            .iter()
            .map(|member| Literal::String {
                value: unescape_member(member),
            })
            .collect()
    };
    let state = match mode {
        MemberMode::All => FilterPredicate::All,
        MemberMode::None => FilterPredicate::Empty,
        MemberMode::Include => FilterPredicate::members(values()),
        MemberMode::Exclude => FilterPredicate::not_members(values()),
    };
    Some(measure_names_state(&state, domain))
}

/// Whether `state` passes `test`; a state without a value for the test's input, or with a
/// value of the other kind, does not. A filter's state is tested normalised.
#[must_use]
pub fn holds(test: &InputTest, state: &State) -> bool {
    let literal = |input: &String| state.get(input).and_then(InputValue::literal);
    let predicate = |input: &String| {
        state
            .get(input)
            .and_then(InputValue::predicate)
            .and_then(|p| dax::normalised(p).ok())
    };
    match test {
        InputTest::OneOf { input, values } => literal(input).is_some_and(|v| values.contains(v)),
        InputTest::Compare {
            input,
            op,
            value,
            outcome,
        } => literal(input).is_some_and(|v| {
            let got = match compare(*op, v, value) {
                Some(Literal::Boolean { value: true }) => CompareOutcome::True,
                Some(Literal::Boolean { value: false }) => CompareOutcome::False,
                _ => CompareOutcome::Undecided,
            };
            got == *outcome
        }),
        InputTest::KeepsAll { input, outcome } => {
            predicate(input).is_some_and(|p| dax::keeps_all(&p) == *outcome)
        }
        InputTest::HasNull { input, outcome } => {
            predicate(input).is_some_and(|p| dax::has_null(&p) == *outcome)
        }
        InputTest::IsEmpty {
            input,
            members,
            outcome,
        } => state
            .get(input)
            .and_then(InputValue::predicate)
            .is_some_and(|p| {
                (measure_names_state(p, members) == MeasureNamesState::Empty) == *outcome
            }),
    }
}

/// The variant of `module` that applies to `state`: the first one with no case, or with a
/// case whose every test holds. `None` when none applies.
#[must_use]
pub fn select<'m>(module: &'m QueryModule, state: &State) -> Option<&'m QueryVariant> {
    module.variants.iter().find(|v| {
        v.when().is_empty()
            || v.when()
                .iter()
                .any(|case| case.tests.iter().all(|t| holds(t, state)))
    })
}

/// What a module has for a state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rendering {
    /// The query.
    Query(String),
    /// The state is answered without a query and draws nothing.
    Empty,
    /// No query: the state is unserved, for these constructs.
    Unserved(Vec<String>),
}

/// The construct of a filter input's state with more than [`MAX_FILTER_VALUES`] values.
pub const FILTER_SIZE: &str = "filterSize";

/// The family of the constructs of a selection the plan does not apply to a target
/// (`unservedAction:<reason>`, [`rfm_ir::plan::DataPlan::unserved_actions`]): unserved whatever
/// the planner does in the state, which plans the target as if nothing were selected.
pub const UNSERVED_ACTION_FAMILY: &str = "unservedAction:";

/// The number of values of a filter input's state, after checking it is a state of the
/// input: it normalises, the input's shape takes it, and each value is null or of the input's
/// type (a whole-number column's range can have a fractional bound).
///
/// # Errors
///
/// [`DaxError::Template`] when the state is not one of the input.
pub fn filter_state_size(
    id: &str,
    shape: FilterShape,
    value_types: &[ScalarType],
    state: &FilterPredicate,
) -> Result<usize, DaxError> {
    let bad = |reason: String| DaxError::Template {
        reason: format!("{id}: {reason}"),
    };
    let state = dax::normalised(state).map_err(bad)?;
    if !dax::shape_takes(shape, &state) {
        return Err(bad(format!(
            "the input's shape {shape:?} does not take the state"
        )));
    }
    let of_type = |v: &Literal, t: ScalarType| {
        matches!(
            (v, t),
            (Literal::Null, _)
                | (Literal::Boolean { .. }, ScalarType::Boolean)
                | (Literal::Integer { .. }, ScalarType::Integer)
                | (Literal::Real { .. }, ScalarType::Real)
                | (Literal::String { .. }, ScalarType::String)
                | (Literal::Date { .. }, ScalarType::Date)
                | (Literal::DateTime { .. }, ScalarType::DateTime)
        )
    };
    let one = |v: &Literal| -> Result<(), DaxError> {
        let t = *value_types
            .first()
            .ok_or_else(|| bad("the input has no value type".to_owned()))?;
        if of_type(v, t) {
            Ok(())
        } else {
            Err(bad(format!("a value not of type {t:?}")))
        }
    };
    Ok(match &state {
        FilterPredicate::All | FilterPredicate::Empty => 0,
        FilterPredicate::In { ranges, .. } | FilterPredicate::NotIn { ranges, .. }
            if !ranges.is_empty() =>
        {
            return Err(bad("ranges of members".to_owned()));
        }
        FilterPredicate::In { values, .. } | FilterPredicate::NotIn { values, .. } => {
            values.iter().try_for_each(one)?;
            values.len()
        }
        FilterPredicate::Range { min, max, .. } => {
            for v in min.iter().chain(max) {
                let fractional = value_types.first() == Some(&ScalarType::Integer)
                    && matches!(v, Literal::Real { .. });
                if !fractional {
                    one(v)?;
                }
            }
            usize::from(min.is_some()) + usize::from(max.is_some())
        }
        FilterPredicate::Tuples { rows, .. } => {
            for row in rows {
                if row.len() != value_types.len()
                    || !row.iter().zip(value_types).all(|(v, t)| of_type(v, *t))
                {
                    return Err(bad("a tuple not of the input's types".to_owned()));
                }
            }
            rows.len() * value_types.len()
        }
        FilterPredicate::Top { .. } => {
            return Err(bad("a filter input's state is never top".to_owned()));
        }
    })
}

/// The query of `module` (whose inputs `inputs`, its plan's, describe) in `state`: its
/// variant's template with each slot written from the state, or the constructs that leave the
/// state unserved.
///
/// # Errors
///
/// [`DaxError::Template`] when the module reads an input the plan does not have, the state
/// has no value for an input, or a value that is not of the input's type in the plan's form
/// (the form [`value_text`] reads back to the same value: a real such as `0.0`, not `0`), or
/// when no variant applies to the state; as [`dax::render`] otherwise.
pub fn render(
    inputs: &[PlanInput],
    module: &QueryModule,
    state: &State,
) -> Result<Rendering, DaxError> {
    let inputs = module_inputs(inputs, module).map_err(|reason| DaxError::Template { reason })?;
    if past_size(&inputs, state)? {
        return Ok(Rendering::Unserved(vec![FILTER_SIZE.to_owned()]));
    }
    match select(module, state) {
        Some(QueryVariant::Served { template, .. }) => {
            dax::render(template, state).map(Rendering::Query)
        }
        Some(QueryVariant::Empty { .. }) => Ok(Rendering::Empty),
        Some(QueryVariant::Unserved { constructs, .. }) => {
            Ok(Rendering::Unserved(constructs.clone()))
        }
        None => Err(DaxError::Template {
            reason: "no variant applies to the state".to_owned(),
        }),
    }
}

/// The variant of a fused module that applies to `state`, as [`select`].
#[must_use]
pub fn select_fused<'m>(module: &'m FusedModule, state: &State) -> Option<&'m FusedVariant> {
    module.variants.iter().find(|v| {
        v.when().is_empty()
            || v.when()
                .iter()
                .any(|case| case.tests.iter().all(|t| holds(t, state)))
    })
}

/// What a fused module has for a state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FusedRendering<'m> {
    /// One query, for these members (each with its grain and column mapping).
    Query {
        /// The query.
        text: String,
        /// The members it answers.
        members: &'m [FusedMember],
    },
    /// No shared query: each member issues its own module's query.
    Unfused,
}

/// The query of a fused module in `state`, as [`render`] for a worksheet's module.
///
/// # Errors
///
/// As [`render`].
pub fn render_fused<'m>(
    inputs: &[PlanInput],
    module: &'m FusedModule,
    state: &State,
) -> Result<FusedRendering<'m>, DaxError> {
    let described = module
        .inputs
        .iter()
        .map(|m| {
            input(inputs, &m.input).ok_or_else(|| DaxError::Template {
                reason: format!("{} is not an input of the plan", m.input),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Past the filter size limit every member's own module is unserved: none is fused.
    if past_size(&described, state)? {
        return Ok(FusedRendering::Unfused);
    }
    match select_fused(module, state) {
        Some(FusedVariant::Fused {
            template, members, ..
        }) => Ok(FusedRendering::Query {
            text: dax::render(template, state)?,
            members,
        }),
        Some(FusedVariant::Unfused { .. }) => Ok(FusedRendering::Unfused),
        None => Err(DaxError::Template {
            reason: "no variant applies to the state".to_owned(),
        }),
    }
}

/// Whether a filter input of `inputs` has a state in `state` past [`MAX_FILTER_VALUES`], after
/// checking that `state` has a value of each input's type in the plan's form: what [`render`]
/// checks before any variant (the state is then unserved, [`FILTER_SIZE`]).
///
/// # Errors
///
/// [`DaxError::Template`] when `state` has no value of an input's type.
pub fn past_size(inputs: &[&PlanInput], state: &State) -> Result<bool, DaxError> {
    let mut too_large = false;
    for input in inputs {
        let (id, value_type) = match input {
            PlanInput::Parameter { id, value_type, .. }
            | PlanInput::Clock { id, value_type, .. } => (id, value_type),
            PlanInput::Filter {
                id,
                shape,
                value_types,
                ..
            } => {
                let state = state
                    .get(id)
                    .and_then(InputValue::predicate)
                    .ok_or_else(|| DaxError::Template {
                        reason: format!("the state has no filter state for {id}"),
                    })?;
                too_large |= filter_state_size(id, *shape, value_types, state)? > MAX_FILTER_VALUES;
                continue;
            }
        };
        let well_formed = state
            .get(id)
            .and_then(InputValue::literal)
            .is_some_and(|v| {
                value_text(v)
                    .and_then(|text| parse_value(&text, *value_type))
                    .as_ref()
                    == Some(v)
            });
        if !well_formed {
            return Err(DaxError::Template {
                reason: format!("the state has no value of type {value_type:?} for {id}"),
            });
        }
    }
    Ok(too_large)
}

/// `module` (whose inputs `inputs`, its plan's, describe) with the inputs `fixed` has a value
/// for fixed at that value: the module over its other inputs. A variant none of whose cases
/// holds for the fixed values is removed, and so is every variant after one that then applies
/// to every state; the tests of the fixed inputs are dropped from the cases left; an optional
/// group whose tests of the fixed inputs fail is removed, one whose every test is of a fixed
/// input is written in place; each slot of a fixed input is written as its text. For every
/// state of the other inputs, [`render`] of the result is [`render`] of `module` in that state
/// with `fixed`'s values added. Fixing no input gives `module` unchanged. What the app reads
/// a module through while an input is not one of the app's (a filter input), and what fusing
/// two worksheets' modules needs.
///
/// # Errors
///
/// [`DaxError::Template`] when the module reads an input the plan does not have, or a fixed
/// value is not one of its input (as [`render`] refuses it); as [`dax::render`] for a slot of
/// a fixed input.
pub fn specialise(
    inputs: &[PlanInput],
    module: &QueryModule,
    fixed: &State,
) -> Result<QueryModule, DaxError> {
    let described =
        module_inputs(inputs, module).map_err(|reason| DaxError::Template { reason })?;
    let pinned: Vec<&PlanInput> = described
        .into_iter()
        .filter(|i| fixed.contains_key(i.id()))
        .collect();
    if pinned.is_empty() {
        return Ok(module.clone());
    }
    let mut values = State::new();
    for input in &pinned {
        let id = input.id();
        let mut value = fixed.get(id).cloned().ok_or_else(|| DaxError::Template {
            reason: format!("the state has no value for {id}"),
        })?;
        if let InputValue::Filter(p) = &mut value {
            *p = dax::normalised(p).map_err(|reason| DaxError::Template {
                reason: format!("{id}: {reason}"),
            })?;
        }
        values.insert(id.to_owned(), value);
    }
    let rest: Vec<ModuleInput> = module
        .inputs
        .iter()
        .filter(|m| !values.contains_key(&m.input))
        .cloned()
        .collect();
    if past_size(&pinned, &values)? {
        return Ok(QueryModule {
            status: ModuleStatus::Partial,
            inputs: rest,
            variants: vec![QueryVariant::Unserved {
                when: Vec::new(),
                constructs: vec![FILTER_SIZE.to_owned()],
            }],
        });
    }
    // `Some(outcome)` for a test of a fixed input, `None` for one of another input.
    let fixed_outcome = |t: &InputTest| {
        values
            .contains_key(test_input(t))
            .then(|| holds(t, &values))
    };
    let mut variants = Vec::new();
    for variant in &module.variants {
        let when = if variant.when().is_empty() {
            Vec::new()
        } else {
            let mut cases: Vec<VariantCase> = Vec::new();
            let mut every = false;
            for case in variant.when() {
                if case.tests.iter().any(|t| fixed_outcome(t) == Some(false)) {
                    continue;
                }
                let tests: Vec<InputTest> = case
                    .tests
                    .iter()
                    .filter(|t| fixed_outcome(t).is_none())
                    .cloned()
                    .collect();
                every |= tests.is_empty();
                let case = VariantCase { tests };
                if !cases.contains(&case) {
                    cases.push(case);
                }
            }
            if cases.is_empty() {
                continue;
            }
            if every { Vec::new() } else { cases }
        };
        let always = when.is_empty();
        variants.push(match variant {
            QueryVariant::Served {
                template, result, ..
            } => {
                let mut segments = Vec::new();
                specialise_segments(&template.segments, &values, &mut segments)?;
                QueryVariant::Served {
                    when,
                    template: QueryTemplate { segments },
                    result: result.clone(),
                }
            }
            QueryVariant::Empty { .. } => QueryVariant::Empty { when },
            QueryVariant::Unserved { constructs, .. } => QueryVariant::Unserved {
                when,
                constructs: constructs.clone(),
            },
        });
        if always {
            break;
        }
    }
    let status = if variants
        .iter()
        .all(|v| !matches!(v, QueryVariant::Unserved { .. }))
    {
        ModuleStatus::Complete
    } else {
        ModuleStatus::Partial
    };
    Ok(QueryModule {
        status,
        inputs: rest,
        variants,
    })
}

/// `template` with the filter inputs of `fixed` (normalised) written, as [`specialise`] writes
/// a served variant's.
///
/// # Errors
///
/// As [`specialise`], for a slot of a fixed input.
pub(crate) fn specialise_template(
    template: &QueryTemplate,
    fixed: &State,
) -> Result<QueryTemplate, DaxError> {
    let mut values = State::new();
    for (id, value) in fixed {
        let mut value = value.clone();
        if let InputValue::Filter(p) = &mut value {
            *p = dax::normalised(p).map_err(|reason| DaxError::Template {
                reason: format!("{id}: {reason}"),
            })?;
        }
        values.insert(id.clone(), value);
    }
    let mut segments = Vec::new();
    specialise_segments(&template.segments, &values, &mut segments)?;
    Ok(QueryTemplate { segments })
}

/// The input a test reads.
pub(crate) fn test_input(test: &InputTest) -> &str {
    match test {
        InputTest::OneOf { input, .. }
        | InputTest::Compare { input, .. }
        | InputTest::KeepsAll { input, .. }
        | InputTest::HasNull { input, .. }
        | InputTest::IsEmpty { input, .. } => input,
    }
}

/// `segments` with the inputs of `fixed` (normalised) written, appended to `out`, adjacent texts
/// joined ([`specialise`]).
fn specialise_segments(
    segments: &[TemplateSegment],
    fixed: &State,
    out: &mut Vec<TemplateSegment>,
) -> Result<(), DaxError> {
    fn push_text(out: &mut Vec<TemplateSegment>, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(TemplateSegment::Text { text: last }) = out.last_mut() {
            last.push_str(text);
        } else {
            out.push(TemplateSegment::Text {
                text: text.to_owned(),
            });
        }
    }
    for segment in segments {
        match segment {
            TemplateSegment::Text { text } => push_text(out, text),
            TemplateSegment::Slot { input, form } => match fixed.get(input) {
                Some(value) => push_text(out, &dax::slot_text(input, form, value)?),
                None => out.push(segment.clone()),
            },
            TemplateSegment::Optional { when, segments } => {
                let pinned = |t: &&InputTest| fixed.contains_key(test_input(t));
                if !when.iter().filter(pinned).all(|t| holds(t, fixed)) {
                    continue;
                }
                let rest: Vec<InputTest> = when.iter().filter(|t| !pinned(t)).cloned().collect();
                if rest.is_empty() {
                    specialise_segments(segments, fixed, out)?;
                } else {
                    let mut inner = Vec::new();
                    specialise_segments(segments, fixed, &mut inner)?;
                    if !inner.is_empty() {
                        out.push(TemplateSegment::Optional {
                            when: rest,
                            segments: inner,
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

/// The states a fused module is checked under: [`conformance_states`] of the module read as a
/// worksheet's ([`fused_as_module`]), and [`with_selection_pairs`]: the states where the
/// group's rule changes ([`crate::fused_under`]).
#[must_use]
pub fn fused_conformance_states(
    inputs: &[PlanInput],
    module: &FusedModule,
) -> Vec<(String, State)> {
    let mut out = conformance_states(inputs, &fused_as_module(module));
    with_selection_pairs(inputs, &module.inputs, &mut out);
    out
}

/// `out` (states whose first is the saved one) with each pair of the actions of `reads`
/// selected at once, the first 64 pairs: each action's inputs set alike on the other side of
/// their saved state. A fused group fuses under at most one action's selection.
pub fn with_selection_pairs(
    inputs: &[PlanInput],
    reads: &[ModuleInput],
    out: &mut Vec<(String, State)>,
) {
    let Some(saved) = out.first().map(|(_, s)| s.clone()) else {
        return;
    };
    let mut classes: Vec<Vec<&str>> = Vec::new();
    for m in reads {
        let is_action = matches!(
            input(inputs, &m.input),
            Some(PlanInput::Filter {
                source: FilterSource::Action { .. },
                ..
            })
        );
        if !is_action || classes.iter().flatten().any(|id| *id == m.input) {
            continue;
        }
        let mut class: Vec<&str> = selection_partners(inputs, &m.input)
            .into_iter()
            .filter(|p| saved.contains_key(*p))
            .collect();
        class.push(m.input.as_str());
        class.sort_unstable();
        classes.push(class);
    }
    let flipped = |id: &str| match input(inputs, id) {
        Some(PlanInput::Filter { default, .. }) if dax::keeps_all(default) => {
            Some(InputValue::from(FilterPredicate::Empty))
        }
        Some(PlanInput::Filter { .. }) => Some(InputValue::from(FilterPredicate::All)),
        _ => None,
    };
    let pairs = classes
        .iter()
        .enumerate()
        .flat_map(|(i, a)| classes[i + 1..].iter().map(move |b| (a, b)))
        .take(64);
    for (a, b) in pairs {
        let mut state = saved.clone();
        for id in a.iter().chain(b.iter()) {
            if let Some(v) = flipped(id) {
                state.insert((*id).to_owned(), v);
            }
        }
        if !out.iter().any(|(_, s)| *s == state) {
            out.push((format!("{} and {} selected", a[0], b[0]), state));
        }
    }
}

/// A fused module read as a worksheet's: a fused variant served, an unfused one not. What
/// [`state_of`] and [`conformance_states`] read of it.
#[must_use]
pub fn fused_as_module(module: &FusedModule) -> QueryModule {
    QueryModule {
        status: rfm_ir::plan::ModuleStatus::Partial,
        inputs: module.inputs.clone(),
        variants: module
            .variants
            .iter()
            .map(|v| match v {
                FusedVariant::Fused {
                    when,
                    template,
                    result,
                    ..
                } => QueryVariant::Served {
                    when: when.clone(),
                    template: template.clone(),
                    result: result.clone(),
                },
                FusedVariant::Unfused { when } => QueryVariant::Unserved {
                    when: when.clone(),
                    constructs: Vec::new(),
                },
            })
            .collect(),
    }
}

/// States `module` does not serve, named as a run checks them: one case of an unserved
/// variant, the check's name and the constructs that leave its states unserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnservedCheck {
    /// `module:` and the case: its tests joined by ` and `, each as `<input id> in {<values>}`
    /// or `<input id> <op> <value> is <outcome>`, values as [`value_text`] writes them;
    /// `module:otherwise` for a variant without a case. Stable for a workbook: it depends on
    /// input ids and values, not on the variant's position or on captions.
    pub check: String,
    /// The constructs, as the variant names them.
    pub constructs: Vec<String>,
}

/// The states of `module` unserved by size, one check per filter input it reads (of
/// `inputs`, its plan's): `module:<input> size`, for the states with more than
/// [`MAX_FILTER_VALUES`] values ([`FILTER_SIZE`]).
#[must_use]
pub fn size_checks(inputs: &[PlanInput], module: &QueryModule) -> Vec<UnservedCheck> {
    module
        .inputs
        .iter()
        .filter(|m| matches!(input(inputs, &m.input), Some(PlanInput::Filter { .. })))
        .map(|m| UnservedCheck {
            check: format!("module:{} size", m.input),
            constructs: vec![FILTER_SIZE.to_owned()],
        })
        .collect()
}

/// The name of one case of a variant as a check: `module:` and its tests joined by ` and `;
/// `module:otherwise` for a variant without a case.
#[must_use]
pub fn check_name(case: Option<&VariantCase>) -> String {
    fn value(v: &Literal) -> String {
        value_text(v).unwrap_or_else(|| "null".to_owned())
    }
    fn test(t: &InputTest) -> String {
        match t {
            InputTest::OneOf { input, values } => {
                let values: Vec<String> = values.iter().map(value).collect();
                format!("{input} in {{{}}}", values.join(", "))
            }
            InputTest::Compare {
                input,
                op,
                value: constant,
                outcome,
            } => {
                let op = match op {
                    BinaryOperator::Eq => "=".to_owned(),
                    BinaryOperator::Ne => "<>".to_owned(),
                    BinaryOperator::Lt => "<".to_owned(),
                    BinaryOperator::Le => "<=".to_owned(),
                    BinaryOperator::Gt => ">".to_owned(),
                    BinaryOperator::Ge => ">=".to_owned(),
                    other => format!("{other:?}"),
                };
                let outcome = match outcome {
                    CompareOutcome::True => "true",
                    CompareOutcome::False => "false",
                    CompareOutcome::Undecided => "undecided",
                };
                format!("{input} {op} {} is {outcome}", value(constant))
            }
            InputTest::KeepsAll { input, outcome } => format!("{input} keeps all is {outcome}"),
            InputTest::HasNull { input, outcome } => format!("{input} has null is {outcome}"),
            InputTest::IsEmpty { input, outcome, .. } => format!("{input} is empty is {outcome}"),
        }
    }
    let case = case.map_or_else(
        || "otherwise".to_owned(),
        |case| {
            case.tests
                .iter()
                .map(test)
                .collect::<Vec<_>>()
                .join(" and ")
        },
    );
    format!("module:{case}")
}

/// The unserved cases of `module`, one check each, in the module's order. With the
/// worksheet's name as the subject (as G1 names a worksheet), each is the identifier an
/// accepted deviation can name.
#[must_use]
pub fn unserved_checks(module: &QueryModule) -> Vec<UnservedCheck> {
    module
        .variants
        .iter()
        .flat_map(|v| match v {
            QueryVariant::Unserved { when, constructs } => {
                let names: Vec<String> = if when.is_empty() {
                    vec![check_name(None)]
                } else {
                    when.iter().map(|case| check_name(Some(case))).collect()
                };
                names
                    .into_iter()
                    .map(|check| UnservedCheck {
                        check,
                        constructs: constructs.clone(),
                    })
                    .collect()
            }
            QueryVariant::Served { .. } | QueryVariant::Empty { .. } => Vec::new(),
        })
        .collect()
}

/// The check that leaves `state` unserved: of the variant [`select`] picks, when it is an
/// unserved one, its first case that holds (`module:otherwise` for a variant without a
/// case). `None` when the state is served or no variant applies. What an app shows, and a
/// gate names, for an unserved state.
#[must_use]
pub fn unserved_check(module: &QueryModule, state: &State) -> Option<UnservedCheck> {
    let QueryVariant::Unserved { when, constructs } = select(module, state)? else {
        return None;
    };
    let case = when
        .iter()
        .find(|case| case.tests.iter().all(|t| holds(t, state)));
    Some(UnservedCheck {
        check: check_name(case),
        constructs: constructs.clone(),
    })
}

/// Every value of a finite domain of type `t`, in the domain's order: a list's values, a
/// boolean's two, a stepped numeric range's values; `None` for an open domain or one of more
/// than [`MAX_ENUMERATED`] values.
#[must_use]
pub fn finite_values(domain: &ParameterDomain, t: ScalarType) -> Option<Vec<Literal>> {
    let out = match domain {
        ParameterDomain::List { values } => values.clone(),
        ParameterDomain::Any if t == ScalarType::Boolean => vec![
            Literal::Boolean { value: true },
            Literal::Boolean { value: false },
        ],
        ParameterDomain::Range {
            min: Some(Literal::Integer { value: lo }),
            max: Some(Literal::Integer { value: hi }),
            step: Some(Literal::Integer { value: s }),
        } if *s > 0 && hi >= lo => {
            let n = usize::try_from((hi - lo) / s).ok()?.checked_add(1)?;
            if n > MAX_ENUMERATED {
                return None;
            }
            (0..n)
                .filter_map(|i| {
                    let i = i64::try_from(i).ok()?;
                    Some(Literal::Integer {
                        value: lo.checked_add(i.checked_mul(*s)?)?,
                    })
                })
                .collect()
        }
        ParameterDomain::Range {
            min: Some(Literal::Real { value: lo }),
            max: Some(Literal::Real { value: hi }),
            step: Some(Literal::Real { value: s }),
        } => {
            let (lo, hi, s) = (
                lo.parse::<f64>().ok()?,
                hi.parse::<f64>().ok()?,
                s.parse::<f64>().ok()?,
            );
            if s <= 0.0 || hi < lo {
                return None;
            }
            let n = ((hi - lo) / s).floor() + 1.0;
            if !n.is_finite() || n > 256.0 {
                return None;
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "checked: finite, positive and at most 256"
            )]
            let n = n as u32;
            (0..n)
                .map(|i| Literal::Real {
                    value: format_real(f64::from(i).mul_add(s, lo)),
                })
                .collect()
        }
        _ => return None,
    };
    (out.len() <= MAX_ENUMERATED).then_some(out)
}

/// Values of type `t` on each side of each comparison with `constants`: for every way the
/// comparisons of a value with the constants can come out, one value that comes out that way.
///
/// Numbers and dates are ordered: each constant, and the next value below and above it (one
/// for an integer, one day for a date, one second for a date-time) or, for a real, the
/// midpoint between neighbours and one beyond the ends; any value lies at a constant or in
/// an interval between neighbours, where every comparison has one outcome. Text is compared
/// only for equality: each constant, the constant with its case changed (equal only ignoring
/// case), and a value equal to none. The values are kept within `domain`, whose bounds are
/// added.
#[must_use]
pub fn witnesses(constants: &[Literal], t: ScalarType, domain: &ParameterDomain) -> Vec<Literal> {
    let mut out: Vec<Literal> = Vec::new();
    let mut push = |v: Literal| {
        if !out.contains(&v) {
            out.push(v);
        }
    };
    match t {
        ScalarType::Integer => {
            for c in constants {
                let Some(c) = number(c) else { continue };
                let (lo, hi) = (c.floor(), c.ceil());
                for v in [lo - 1.0, lo, hi, hi + 1.0] {
                    if v.abs() < 9.0e15 {
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "checked: integral and in range"
                        )]
                        push(Literal::Integer { value: v as i64 });
                    }
                }
            }
        }
        ScalarType::Real => {
            let mut values: Vec<f64> = constants.iter().filter_map(number).collect();
            values.sort_by(f64::total_cmp);
            values.dedup();
            if let (Some(first), Some(last)) = (values.first(), values.last()) {
                push(real(first - 1.0));
                push(real(last + 1.0));
            }
            for pair in values.windows(2) {
                if let [a, b] = pair {
                    push(real(a.midpoint(*b)));
                }
            }
            for v in values {
                push(real(v));
            }
        }
        ScalarType::Date => {
            for c in constants {
                if let Literal::Date { value } = c {
                    for d in [-1, 0, 1] {
                        if let Some(value) = shift_date(value, d) {
                            push(Literal::Date { value });
                        }
                    }
                }
            }
        }
        ScalarType::DateTime => {
            for c in constants {
                if let Literal::DateTime { value } = c {
                    for s in [-1, 0, 1] {
                        if let Some(value) = shift_date_time(value, s) {
                            push(Literal::DateTime { value });
                        }
                    }
                }
            }
        }
        ScalarType::String => {
            let texts: Vec<&str> = constants
                .iter()
                .filter_map(|c| match c {
                    Literal::String { value } => Some(value.as_str()),
                    _ => None,
                })
                .collect();
            for c in &texts {
                push(Literal::String {
                    value: (*c).to_owned(),
                });
                let swapped: String = c
                    .chars()
                    .map(|ch| {
                        if ch.is_lowercase() {
                            ch.to_uppercase().collect::<String>()
                        } else {
                            ch.to_lowercase().collect::<String>()
                        }
                    })
                    .collect();
                if swapped != *c && swapped.to_lowercase() == c.to_lowercase() {
                    push(Literal::String { value: swapped });
                }
            }
            let mut other = String::new();
            while texts
                .iter()
                .any(|c| c.to_lowercase() == other.to_lowercase())
            {
                other.push('x');
            }
            push(Literal::String { value: other });
        }
        ScalarType::Boolean => {
            push(Literal::Boolean { value: true });
            push(Literal::Boolean { value: false });
        }
    }
    within(out, domain)
}

/// `values` without those outside a range domain's bounds, with the bounds added; a list
/// domain keeps only its own values.
fn within(values: Vec<Literal>, domain: &ParameterDomain) -> Vec<Literal> {
    match domain {
        ParameterDomain::Any => values,
        ParameterDomain::List { values: members } => {
            values.into_iter().filter(|v| members.contains(v)).collect()
        }
        ParameterDomain::Range { min, max, .. } => {
            let inside = |v: &Literal| {
                let above = min.as_ref().is_none_or(|m| {
                    matches!(
                        compare(rfm_ir::plan::BinaryOperator::Ge, v, m),
                        Some(Literal::Boolean { value: true })
                    )
                });
                let below = max.as_ref().is_none_or(|m| {
                    matches!(
                        compare(rfm_ir::plan::BinaryOperator::Le, v, m),
                        Some(Literal::Boolean { value: true })
                    )
                });
                above && below
            };
            let mut out: Vec<Literal> = values.into_iter().filter(inside).collect();
            for bound in [min, max].into_iter().flatten() {
                if !out.contains(bound) {
                    out.push(bound.clone());
                }
            }
            out
        }
    }
}

/// Values of type `t` at the edges of how a literal is written: a string with a quote, a line
/// break, nothing, non-ASCII letters; negative, zero and large numbers; dates at a year's and
/// a leap month's end; both booleans. Kept within `domain` as [`witnesses`] are.
#[must_use]
pub fn edge_values(t: ScalarType, domain: &ParameterDomain) -> Vec<Literal> {
    let s = |v: &str| Literal::String {
        value: v.to_owned(),
    };
    let out = match t {
        ScalarType::String => vec![
            s("it's \"quoted\""),
            s("two\nlines"),
            s(""),
            s("Zürich – ✓"),
            s(" padded "),
        ],
        ScalarType::Integer => [-7, 0, 1, 2_147_483_648]
            .into_iter()
            .map(|value| Literal::Integer { value })
            .collect(),
        ScalarType::Real => ["-2.5", "0.0", "0.125", "123456.75"]
            .into_iter()
            .map(|v| Literal::Real {
                value: v.to_owned(),
            })
            .collect(),
        ScalarType::Date => ["1999-12-31", "2000-01-01", "2024-02-29"]
            .into_iter()
            .map(|v| Literal::Date {
                value: v.to_owned(),
            })
            .collect(),
        ScalarType::DateTime => ["1999-12-31T23:59:59", "2000-01-01T00:00:00"]
            .into_iter()
            .map(|v| Literal::DateTime {
                value: v.to_owned(),
            })
            .collect(),
        ScalarType::Boolean => vec![
            Literal::Boolean { value: true },
            Literal::Boolean { value: false },
        ],
    };
    within(out, domain)
}

/// A value and the text a slot of form `literal` writes for it: what an app's encoder of
/// values must reproduce byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteralForm {
    /// The value, as the plan writes it.
    pub value: Literal,
    /// The text; `None` when the value is refused.
    pub dax: Option<String>,
    /// Why the value is refused: not in the plan's one form for its type, or with no DAX
    /// literal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// Each type's awkward values and null, with the text a slot writes for each
/// ([`LiteralForm`]): the [`edge_values`] of every type and values at the limits of the forms
/// (the smallest integer, a real written with an exponent, a negative zero, a date before
/// 1900, a real not in the plan's form), and the readings of the clock a module is checked at
/// ([`clock_values`]).
#[must_use]
pub fn literal_forms() -> Vec<LiteralForm> {
    let types = [
        ScalarType::Boolean,
        ScalarType::Integer,
        ScalarType::Real,
        ScalarType::String,
        ScalarType::Date,
        ScalarType::DateTime,
    ];
    let mut values = vec![Literal::Null];
    for t in types {
        values.extend(edge_values(t, &ParameterDomain::Any));
    }
    let real = |v: &str| Literal::Real {
        value: v.to_owned(),
    };
    let s = |v: &str| Literal::String {
        value: v.to_owned(),
    };
    values.extend([
        Literal::Integer { value: i64::MIN },
        Literal::Integer { value: i64::MAX },
        real("1e-7"),
        real("1e21"),
        real("-0.0"),
        real("0"),
        real("1.50"),
        s("--"),
        s("tab\there"),
        s("back\\slash"),
        Literal::Date {
            value: "1899-12-31".to_owned(),
        },
        Literal::Date {
            value: "9999-12-31".to_owned(),
        },
        Literal::DateTime {
            value: "2024-02-29T12:30:05".to_owned(),
        },
    ]);
    // The readings of the clock a module is checked at (`clock_values`).
    values.extend(
        clock_values(
            ScalarType::DateTime,
            &Literal::DateTime {
                value: "2024-02-29T12:30:05".to_owned(),
            },
        )
        .into_iter()
        .chain(clock_values(
            ScalarType::Date,
            &Literal::Date {
                value: "2024-02-29".to_owned(),
            },
        ))
        .filter(|v| !values.contains(v))
        .collect::<Vec<_>>(),
    );
    let type_of = |v: &Literal| match v {
        Literal::Null => None,
        Literal::Boolean { .. } => Some(ScalarType::Boolean),
        Literal::Integer { .. } => Some(ScalarType::Integer),
        Literal::Real { .. } => Some(ScalarType::Real),
        Literal::String { .. } => Some(ScalarType::String),
        Literal::Date { .. } => Some(ScalarType::Date),
        Literal::DateTime { .. } => Some(ScalarType::DateTime),
    };
    let slot = rfm_ir::plan::QueryTemplate {
        segments: vec![rfm_ir::plan::TemplateSegment::Slot {
            input: "value".to_owned(),
            form: rfm_ir::plan::SlotForm::Literal,
        }],
    };
    values
        .into_iter()
        .map(|value| {
            let canonical = type_of(&value).is_none_or(|t| {
                value_text(&value)
                    .and_then(|text| parse_value(&text, t))
                    .as_ref()
                    == Some(&value)
            });
            let written = if canonical {
                dax::render(
                    &slot,
                    &State::from([("value".to_owned(), value.clone().into())]),
                )
                .map_err(|e| e.to_string())
            } else {
                Err("not in the plan's form for its type".to_owned())
            };
            match written {
                Ok(text) => LiteralForm {
                    value,
                    dax: Some(text),
                    refused: None,
                },
                Err(why) => LiteralForm {
                    value,
                    dax: None,
                    refused: Some(why),
                },
            }
        })
        .collect()
}

/// A filter slot's form, a state as whoever sets it may write it (unsorted, duplicated), the
/// state as the renderer normalises it, and the text the form writes for it: what an app's
/// renderer of filter slots must reproduce byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterForm {
    /// The form, its column references finished DAX.
    pub form: SlotForm,
    /// The state as set.
    pub state: FilterPredicate,
    /// The state normalised ([`dax::normalised`]); `None` when normalisation refuses it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalised: Option<FilterPredicate>,
    /// The text; `None` when the state is refused.
    pub dax: Option<String>,
    /// Why the state is refused: it does not normalise, it keeps every row, or the form's shape
    /// does not take it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// Each filter slot form over the states that test a renderer's normalisation and text
/// ([`FilterForm`]): the order of values (strings by UTF-8 bytes, where code-point order and
/// UTF-16 order disagree, and case; reals by their decimal text; negative integers; dates and
/// date-times; null first), duplicates, `in []` and `notIn []`, every kind of range, tuples,
/// and the states each form refuses.
#[must_use]
pub fn filter_forms() -> Vec<FilterForm> {
    let s = |v: &str| Literal::String {
        value: v.to_owned(),
    };
    let r = |v: &str| Literal::Real {
        value: v.to_owned(),
    };
    let i = |value: i64| Literal::Integer { value };
    let d = |v: &str| Literal::Date {
        value: v.to_owned(),
    };
    let t = |v: &str| Literal::DateTime {
        value: v.to_owned(),
    };
    let b = |value: bool| Literal::Boolean { value };
    let null = Literal::Null;
    let in_ = FilterPredicate::members;
    let not_in = FilterPredicate::not_members;
    let range = |min: Option<Literal>, max: Option<Literal>, keep_null| FilterPredicate::Range {
        min,
        max,
        keep_null,
    };
    let members = |column: &str| SlotForm::Members {
        column: column.to_owned(),
    };
    let text = members("'Shop'[Area]");
    let real_column = members("'Shop'[Rate]");
    let mut rows: Vec<(SlotForm, FilterPredicate)> = vec![
        (text.clone(), FilterPredicate::All),
        (text.clone(), FilterPredicate::Empty),
        (text.clone(), in_(vec![])),
        (text.clone(), not_in(vec![])),
        (text.clone(), in_(vec![s("North")])),
        (text.clone(), in_(vec![s("\u{1F600}"), s("\u{FF5E}")])),
        (text.clone(), in_(vec![s("a"), s("A"), s("b"), s("B")])),
        (
            text.clone(),
            in_(vec![s("South"), s("North"), s("South"), s("North")]),
        ),
        (text.clone(), in_(vec![s("North"), null.clone()])),
        (text.clone(), in_(vec![null.clone()])),
        (text.clone(), in_(vec![null.clone(), null.clone()])),
        (text.clone(), not_in(vec![s("South"), s("North")])),
        (text.clone(), not_in(vec![s("North"), null.clone()])),
        (text.clone(), not_in(vec![null.clone()])),
        (text.clone(), in_(vec![s("O'Hara \"x\""), s("--"), s("")])),
        (
            real_column.clone(),
            in_(vec![r("10.0"), r("9.5"), r("-1.0")]),
        ),
        (real_column.clone(), in_(vec![r("1.50")])),
        (real_column.clone(), in_(vec![r("10")])),
        (
            members("'Shop'[Units]"),
            in_(vec![i(3), i(-10), i(-2), i(3)]),
        ),
        (members("'Shop'[Open]"), in_(vec![b(true), b(false)])),
        (
            members("'Shop'[Sold On]"),
            in_(vec![d("2024-02-29"), d("2000-01-01"), d("2023-12-31")]),
        ),
        (members("'Shop'[Sold On]"), in_(vec![d("1899-12-31")])),
        (
            members("'Shop'[Sold At]"),
            in_(vec![t("2024-02-29T12:30:05"), t("2024-02-29T00:00:00")]),
        ),
    ];
    for (column, lo, hi) in [
        ("'Shop'[Amount]", r("-1.0"), r("9.5")),
        ("'Shop'[Units]", i(-10), i(3)),
        ("'Shop'[Sold On]", d("2023-12-31"), d("2024-02-29")),
        (
            "'Shop'[Sold At]",
            t("2024-02-29T00:00:00"),
            t("2024-02-29T12:30:05"),
        ),
        ("'Shop'[Area]", s("A"), s("M")),
    ] {
        let form = SlotForm::Range {
            column: column.to_owned(),
            rank: None,
        };
        for keep_null in [false, true] {
            rows.push((
                form.clone(),
                range(Some(lo.clone()), Some(hi.clone()), keep_null),
            ));
            rows.push((form.clone(), range(None, Some(hi.clone()), keep_null)));
            rows.push((form.clone(), range(Some(lo.clone()), None, keep_null)));
        }
        rows.push((
            form.clone(),
            range(Some(lo.clone()), Some(lo.clone()), false),
        ));
        rows.push((form, range(Some(hi.clone()), Some(lo), false)));
    }
    let amount = SlotForm::Range {
        column: "'Shop'[Amount]".to_owned(),
        rank: None,
    };
    rows.extend([
        // A range's bounds compare by value, not by the text that orders a list's values.
        (
            amount.clone(),
            range(Some(r("9.5")), Some(r("10.0")), false),
        ),
        (
            amount.clone(),
            range(Some(r("10.0")), Some(r("9.5")), false),
        ),
        (amount.clone(), range(None, None, false)),
        (amount.clone(), range(None, None, true)),
        (amount.clone(), in_(vec![null.clone()])),
        (amount.clone(), FilterPredicate::Empty),
        (amount.clone(), in_(vec![r("1.0")])),
        (amount, range(Some(r("1.50")), None, false)),
    ]);
    // A range of text by a rank column: the bounds compare by rank; a state with no text bound
    // writes the form without a rank.
    let ranked = SlotForm::Range {
        column: "'Shop'[Area]".to_owned(),
        rank: Some(rfm_ir::plan::RankForm {
            column: "'Shop'[Area (rank)]".to_owned(),
            table: "'Shop'".to_owned(),
        }),
    };
    rows.extend([
        (
            ranked.clone(),
            range(Some(s("Calls")), Some(s("Escalations")), false),
        ),
        (
            ranked.clone(),
            range(Some(s("O'Hara \"x\"")), Some(s("O'Hara \"x\"")), true),
        ),
        (ranked.clone(), range(None, Some(s("M")), true)),
        (ranked.clone(), range(Some(s("A")), None, false)),
        (ranked.clone(), range(Some(s("b")), Some(s("B")), false)),
        (ranked.clone(), range(None, None, false)),
        (ranked.clone(), in_(vec![null.clone()])),
        (ranked.clone(), FilterPredicate::Empty),
        (ranked, FilterPredicate::All),
    ]);
    // The guard of the same range: every text bound has a rank; `TRUE()` with no text bound.
    let ends = SlotForm::RankEnds {
        column: "'Shop'[Area]".to_owned(),
        rank: rfm_ir::plan::RankForm {
            column: "'Shop'[Area (rank)]".to_owned(),
            table: "'Shop'".to_owned(),
        },
    };
    rows.extend([
        (
            ends.clone(),
            range(Some(s("Calls")), Some(s("Escalations")), false),
        ),
        (
            ends.clone(),
            range(Some(s("O'Hara \"x\"")), Some(s("O'Hara \"x\"")), true),
        ),
        (ends.clone(), range(None, Some(s("M")), true)),
        (ends.clone(), range(None, None, false)),
        (ends.clone(), in_(vec![null.clone()])),
        (ends.clone(), FilterPredicate::Empty),
        (ends, FilterPredicate::All),
    ]);
    let measure = SlotForm::MeasureRange {
        column: "[@m1]".to_owned(),
    };
    rows.extend([
        (
            measure.clone(),
            range(Some(r("10.0")), Some(r("90.0")), false),
        ),
        (
            measure.clone(),
            range(Some(r("10.0")), Some(r("90.0")), true),
        ),
        (measure.clone(), range(None, Some(r("-1.0")), false)),
        (measure.clone(), range(Some(r("-1.0")), None, true)),
        (measure.clone(), range(None, None, false)),
        (measure.clone(), range(None, None, true)),
        (measure.clone(), in_(vec![null.clone()])),
        (measure.clone(), FilterPredicate::Empty),
        (measure, FilterPredicate::All),
    ]);
    let tuples = SlotForm::Tuples {
        columns: vec!["'Shop'[Area]".to_owned(), "'Shop'[Units]".to_owned()],
    };
    let tuple = |rows: Vec<Vec<Literal>>| FilterPredicate::tuples(Vec::new(), rows);
    rows.extend([
        (tuples.clone(), tuple(vec![vec![s("North"), i(1)]])),
        (
            tuples.clone(),
            tuple(vec![
                vec![s("South"), i(1)],
                vec![s("North"), i(2)],
                vec![s("North"), i(-1)],
                vec![s("South"), i(1)],
            ]),
        ),
        (tuples.clone(), tuple(vec![])),
        (tuples.clone(), FilterPredicate::Empty),
        (tuples.clone(), tuple(vec![vec![s("North"), null.clone()]])),
        (tuples.clone(), tuple(vec![vec![s("North")]])),
        (tuples, in_(vec![s("North")])),
        (
            SlotForm::Tuples {
                columns: vec!["'Shop'[Area]".to_owned()],
            },
            tuple(vec![vec![s("South")], vec![s("North")]]),
        ),
    ]);
    let ids = ["B", "A\"q", "C,d", "E", "D"];
    let condition = SlotForm::MemberCondition {
        column: "[Measure Names]".to_owned(),
        members: ids.map(str::to_owned).into(),
    };
    rows.extend([
        (condition.clone(), FilterPredicate::All),
        (condition.clone(), FilterPredicate::Empty),
        (condition.clone(), in_(vec![s("C,d"), s("A\"q")])),
        (condition.clone(), not_in(vec![s("B"), s("E")])),
        (condition.clone(), not_in(vec![])),
        (condition.clone(), in_(vec![])),
        (condition.clone(), in_(vec![s("outside")])),
        (condition.clone(), in_(ids.map(s).into())),
        (condition.clone(), not_in(ids.map(s).into())),
        (
            condition,
            not_in(ids.into_iter().chain(["outside"]).map(s).collect()),
        ),
    ]);
    rows.into_iter()
        .map(|(form, state)| {
            let normalised = dax::normalised(&state);
            let written = normalised
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|p| dax::form_text(&form, p, "state").map_err(|e| e.to_string()));
            let (dax, refused) = match written {
                Ok(text) => (Some(text), None),
                Err(why) => (None, Some(why)),
            };
            FilterForm {
                form,
                state,
                normalised: normalised.ok(),
                dax,
                refused,
            }
        })
        .collect()
}

/// The states a worksheet's module is checked under, each with a label: the saved state; for
/// each input, every value of a finite domain of at most 16 values (else its first and last),
/// its type's [`edge_values`] for an open or range domain, and the [`witnesses`] of the
/// comparisons its variants test, each with the other inputs at their saved values; and every
/// combination of the values of the inputs that select variants, when there are at most 64.
/// A clock input takes the [`clock_values`] and its witnesses, and every state reads one
/// clock: `clock:TODAY` the date of `clock:NOW` when both are inputs. A state that sets an
/// action input sets its [`selection_partners`] the module reads alike, as one selection does:
/// a fused query's or a request's module reads the inputs of several targets of one action.
///
/// An input the plan's `inputs` do not describe is left out.
#[must_use]
pub fn conformance_states(inputs: &[PlanInput], module: &QueryModule) -> Vec<(String, State)> {
    let described: Vec<(&PlanInput, ParameterEffectKind)> = module
        .inputs
        .iter()
        .filter_map(|m| input(inputs, &m.input).map(|i| (i, m.effect)))
        .collect();
    let saved: State = described
        .iter()
        .map(|(i, _)| match i {
            PlanInput::Parameter { id, default, .. } | PlanInput::Clock { id, default, .. } => {
                (id.clone(), default.clone().into())
            }
            PlanInput::Filter { id, default, .. } => (id.clone(), default.clone().into()),
        })
        .collect();
    let mut out: Vec<(String, State)> = vec![("saved".to_owned(), saved.clone())];
    let mut push = |label: String, mut state: State| {
        selected_alike(inputs, &saved, &mut state);
        if one_clock(&state) && !out.iter().any(|(_, s)| *s == state) {
            out.push((label, state));
        }
    };
    let mut selecting: Vec<(String, Vec<InputValue>)> = Vec::new();
    let mut filters: Vec<(String, FilterPredicate)> = Vec::new();
    for (input, effect) in described {
        let mut values: Vec<Literal> = Vec::new();
        let (id, value_type, domain) = match input {
            PlanInput::Parameter {
                id,
                value_type,
                domain,
                ..
            } => {
                match &finite_values(domain, *value_type) {
                    Some(all) if all.len() <= 16 => values.extend(all.iter().cloned()),
                    Some(all) => values.extend(all.first().into_iter().chain(all.last()).cloned()),
                    None => values.extend(edge_values(*value_type, domain)),
                }
                (id, value_type, domain)
            }
            PlanInput::Clock {
                id,
                value_type,
                default,
                ..
            } => {
                values.extend(clock_values(*value_type, default));
                (id, value_type, &ParameterDomain::Any)
            }
            PlanInput::Filter {
                id,
                shape,
                value_types,
                default,
                source,
                ..
            } => {
                // An action input's state is what a selection gives: never an exclusion.
                let action = matches!(source, FilterSource::Action { .. });
                for (label, v) in filter_values(*shape, value_types, default) {
                    if action && matches!(v, FilterPredicate::NotIn { .. }) {
                        continue;
                    }
                    let mut state = saved.clone();
                    state.insert(id.clone(), v.into());
                    push(format!("{id} {label}"), state);
                }
                let fewer = if action && dax::keeps_all(default) {
                    FilterPredicate::Empty
                } else {
                    keeps_fewer(*shape, default)
                };
                if effect != ParameterEffectKind::Literal {
                    let mut flips = vec![InputValue::from(default.clone())];
                    for v in [FilterPredicate::All, fewer.clone()] {
                        if !flips.contains(&v.clone().into()) {
                            flips.push(v.into());
                        }
                    }
                    selecting.push((id.clone(), flips));
                }
                filters.push((id.clone(), fewer));
                continue;
            }
        };
        let constants: Vec<Literal> = module
            .variants
            .iter()
            .flat_map(QueryVariant::when)
            .flat_map(|c| &c.tests)
            .filter_map(|t| match t {
                InputTest::Compare { input, value, .. } if input == id => Some(value.clone()),
                _ => None,
            })
            .collect();
        if !constants.is_empty() {
            for w in witnesses(&constants, *value_type, domain) {
                if !values.contains(&w) {
                    values.push(w);
                }
            }
        }
        for v in &values {
            let mut state = saved.clone();
            state.insert(id.clone(), v.clone().into());
            align_clock(&mut state, id);
            push(
                format!("{id} = {}", value_text(v).unwrap_or_default()),
                state,
            );
        }
        if effect != ParameterEffectKind::Literal {
            selecting.push((id.clone(), values.into_iter().map(Into::into).collect()));
        }
    }
    // Where every filter input keeps every row, where each alone keeps fewer, and where none
    // does: the states whose optional groups leave out each separator in turn.
    if !filters.is_empty() {
        let mut all = saved.clone();
        let mut none = saved.clone();
        for (id, fewer) in &filters {
            all.insert(id.clone(), FilterPredicate::All.into());
            none.insert(id.clone(), fewer.clone().into());
        }
        push("every filter input keeps all".to_owned(), all.clone());
        for (id, fewer) in &filters {
            let mut state = all.clone();
            state.insert(id.clone(), fewer.clone().into());
            push(format!("only {id} keeps fewer"), state);
        }
        push("no filter input keeps all".to_owned(), none);
    }
    let combinations = selecting
        .iter()
        .try_fold(1usize, |n, (_, v)| n.checked_mul(v.len().max(1)));
    if selecting.len() > 1 && combinations.is_some_and(|n| n <= 64) {
        for state in product(&saved, &selecting) {
            let label = selecting
                .iter()
                .map(|(id, _)| {
                    format!(
                        "{id} = {}",
                        state.get(id).map(input_text).unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            push(label, state);
        }
    }
    out
}

/// The other action inputs of `inputs` that one selection sets alike with `id`: the inputs of
/// the same filter actions on their other targets, of the same shape and value types. A
/// selection in a source sets the input of every target of the action to the same state, and
/// clearing it does too (the clearing rule is the action's); a target's saved state is its own.
/// Empty when `id` is not an action input.
#[must_use]
pub fn selection_partners<'a>(inputs: &'a [PlanInput], id: &str) -> Vec<&'a str> {
    let Some(PlanInput::Filter {
        shape,
        value_types,
        source: FilterSource::Action { actions, .. },
        ..
    }) = input(inputs, id)
    else {
        return Vec::new();
    };
    inputs
        .iter()
        .filter_map(|i| match i {
            PlanInput::Filter {
                id: other,
                shape: s,
                value_types: v,
                source: FilterSource::Action { actions: a, .. },
                ..
            } if other != id && a == actions && s == shape && v == value_types => {
                Some(other.as_str())
            }
            _ => None,
        })
        .collect()
}

/// `state` as one selection gives it: each action input that `state` sets other than `saved`
/// sets its [`selection_partners`] among `state`'s inputs alike (in id order, the first set
/// wins). A state that sets one target's input and not its partners' is no state of the app.
fn selected_alike(inputs: &[PlanInput], saved: &State, state: &mut State) {
    let changed: Vec<(String, InputValue)> = state
        .iter()
        .filter(|(id, v)| saved.get(*id) != Some(*v))
        .map(|(id, v)| (id.clone(), v.clone()))
        .collect();
    let mut set: BTreeSet<String> = BTreeSet::new();
    for (id, value) in changed {
        if !set.insert(id.clone()) {
            continue;
        }
        for partner in selection_partners(inputs, &id) {
            if state.contains_key(partner) && set.insert(partner.to_owned()) {
                state.insert(partner.to_owned(), value.clone());
            }
        }
    }
}

/// A value of a state as a label reads it: a literal as [`value_text`] writes it (`null` for
/// null), a filter's state as its kind and values.
#[must_use]
pub fn input_text(value: &InputValue) -> String {
    let one = |v: &Literal| value_text(v).unwrap_or_else(|| "null".to_owned());
    let list = |values: &[Literal]| values.iter().map(one).collect::<Vec<_>>().join(", ");
    let spans = |ranges: &[rfm_ir::plan::ValueSpan]| -> String {
        ranges
            .iter()
            .map(|s| format!(" or [{}, {}]", one(&s.min), one(&s.max)))
            .collect()
    };
    match value {
        InputValue::Value(v) => one(v),
        InputValue::Filter(p) => match p {
            FilterPredicate::All => "all".to_owned(),
            FilterPredicate::Empty => "empty".to_owned(),
            FilterPredicate::In { values, ranges } => {
                format!("in {{{}}}{}", list(values), spans(ranges))
            }
            FilterPredicate::NotIn { values, ranges } => {
                format!("not in {{{}}}{}", list(values), spans(ranges))
            }
            FilterPredicate::Range {
                min,
                max,
                keep_null,
            } => format!(
                "range [{}, {}]{}",
                min.as_ref().map_or_else(|| "open".to_owned(), one),
                max.as_ref().map_or_else(|| "open".to_owned(), one),
                if *keep_null { " or null" } else { "" }
            ),
            FilterPredicate::Tuples { rows, exclude, .. } => {
                let rows: Vec<String> = rows.iter().map(|r| format!("({})", list(r))).collect();
                let not = if *exclude { "not " } else { "" };
                format!("{not}tuples {{{}}}", rows.join(", "))
            }
            FilterPredicate::Top { .. } => "top".to_owned(),
        },
    }
}

/// A state of a filter input of `shape` that keeps fewer than every row: its saved state
/// `default` when that does, else every value but null (a member list) or every value that is
/// not null (a range).
#[must_use]
pub fn keeps_fewer(shape: FilterShape, default: &FilterPredicate) -> FilterPredicate {
    if !dax::keeps_all(default) {
        return default.clone();
    }
    match shape {
        FilterShape::Members => FilterPredicate::not_members(vec![Literal::Null]),
        FilterShape::Tuples => FilterPredicate::Empty,
        FilterShape::Range | FilterShape::MeasureRange => FilterPredicate::Range {
            min: None,
            max: None,
            keep_null: false,
        },
    }
}

/// The states a filter input of `shape` (over values of `value_types`, saved at `default`) is
/// checked in, each with a label: `all` and `empty`; for a member list one member, several,
/// an exclusion, null alone, among others and excluded, a list unsorted and with duplicates
/// (written as its sorted form), and one of more than [`MAX_FILTER_VALUES`] values; for a range
/// each end open and closed, with null kept and not, and null alone; for tuples one tuple,
/// several, a tuple with a null alone and among others, a list unsorted and with duplicates,
/// and one past the size limit. Members are the saved
/// state's values and the type's [`edge_values`].
#[must_use]
pub fn filter_values(
    shape: FilterShape,
    value_types: &[ScalarType],
    default: &FilterPredicate,
) -> Vec<(String, FilterPredicate)> {
    let Some(&t) = value_types.first() else {
        return Vec::new();
    };
    let mut members: Vec<Literal> = match default {
        FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges } => {
            let mut members = values.clone();
            for span in ranges {
                members.extend([span.min.clone(), span.max.clone()]);
            }
            members
        }
        FilterPredicate::Range { min, max, .. } => min.iter().chain(max).cloned().collect(),
        _ => Vec::new(),
    };
    for v in edge_values(t, &ParameterDomain::Any) {
        if !members.contains(&v) {
            members.push(v);
        }
    }
    members.retain(|v| *v != Literal::Null);
    let null = Literal::Null;
    let mut out = vec![
        ("all".to_owned(), FilterPredicate::All),
        ("empty".to_owned(), FilterPredicate::Empty),
    ];
    let in_ = FilterPredicate::members;
    match shape {
        FilterShape::Members => {
            let Some(first) = members.first().cloned() else {
                return out;
            };
            let several: Vec<Literal> = members.iter().take(3).cloned().collect();
            out.push(("one member".to_owned(), in_(vec![first.clone()])));
            out.push(("several members".to_owned(), in_(several.clone())));
            out.push((
                "an exclusion".to_owned(),
                FilterPredicate::not_members(vec![first.clone()]),
            ));
            out.push(("null alone".to_owned(), in_(vec![null.clone()])));
            out.push((
                "null among others".to_owned(),
                in_(vec![first.clone(), null.clone()]),
            ));
            out.push((
                "null excluded".to_owned(),
                FilterPredicate::not_members(vec![null]),
            ));
            let mut unsorted: Vec<Literal> = several.iter().rev().cloned().collect();
            unsorted.extend(several.iter().cloned());
            out.push(("unsorted, with duplicates".to_owned(), in_(unsorted)));
            let many = many_values(t, MAX_FILTER_VALUES + 1);
            if many.len() > MAX_FILTER_VALUES {
                out.push(("past the size limit".to_owned(), in_(many)));
            }
        }
        FilterShape::Range | FilterShape::MeasureRange => {
            out.push(("null alone".to_owned(), in_(vec![null])));
            let pair = members.iter().enumerate().find_map(|(k, a)| {
                members[k + 1..]
                    .iter()
                    .find_map(|b| match dax::exceeds(a, b) {
                        Ok(false) => Some((a.clone(), b.clone())),
                        Ok(true) => Some((b.clone(), a.clone())),
                        Err(_) => None,
                    })
            });
            let range =
                |min: Option<Literal>, max: Option<Literal>, keep_null| FilterPredicate::Range {
                    min,
                    max,
                    keep_null,
                };
            out.push(("not null".to_owned(), range(None, None, false)));
            if let Some((lo, hi)) = pair {
                for keep_null in [false, true] {
                    let tail = if keep_null { ", null kept" } else { "" };
                    out.push((
                        format!("closed{tail}"),
                        range(Some(lo.clone()), Some(hi.clone()), keep_null),
                    ));
                    out.push((
                        format!("open below{tail}"),
                        range(None, Some(hi.clone()), keep_null),
                    ));
                    out.push((
                        format!("open above{tail}"),
                        range(Some(lo.clone()), None, keep_null),
                    ));
                }
                out.push((
                    "one value".to_owned(),
                    range(Some(lo.clone()), Some(lo), false),
                ));
            }
        }
        FilterShape::Tuples => {
            let columns: Vec<Vec<Literal>> = value_types
                .iter()
                .map(|t| {
                    let mut values = edge_values(*t, &ParameterDomain::Any);
                    values.retain(|v| *v != Literal::Null);
                    values
                })
                .collect();
            let row = |k: usize| -> Option<Vec<Literal>> {
                columns
                    .iter()
                    .map(|c| c.get(k % c.len().max(1)).cloned())
                    .collect()
            };
            let tuples = |rows: Vec<Vec<Literal>>| FilterPredicate::tuples(Vec::new(), rows);
            let Some(first) = row(0) else {
                return out;
            };
            let several: Vec<Vec<Literal>> = (0..3).filter_map(row).collect();
            out.push(("one tuple".to_owned(), tuples(vec![first.clone()])));
            out.push(("several tuples".to_owned(), tuples(several.clone())));
            let mut with_null = first.clone();
            if let Some(last) = with_null.last_mut() {
                *last = null.clone();
            }
            out.push((
                "null in a tuple".to_owned(),
                tuples(vec![with_null.clone()]),
            ));
            out.push((
                "null in a tuple among others".to_owned(),
                tuples(vec![first, with_null]),
            ));
            let mut unsorted: Vec<Vec<Literal>> = several.iter().rev().cloned().collect();
            unsorted.extend(several.iter().cloned());
            out.push(("unsorted, with duplicates".to_owned(), tuples(unsorted)));
            let many: Vec<Vec<Literal>> = many_values(t, MAX_FILTER_VALUES + 1)
                .into_iter()
                .map(|v| {
                    let mut r = vec![v];
                    r.extend(columns.iter().skip(1).filter_map(|c| c.first().cloned()));
                    r
                })
                .filter(|r| r.len() == value_types.len())
                .collect();
            if many.len() > MAX_FILTER_VALUES {
                out.push(("past the size limit".to_owned(), tuples(many)));
            }
        }
    }
    out
}

/// `n` distinct values of type `t`, sorted: the generator [`many_value`] from the type's
/// [`many_origin`] (none for a boolean, which has two).
fn many_values(t: ScalarType, n: usize) -> Vec<Literal> {
    let Some(from) = many_origin(t) else {
        return Vec::new();
    };
    (0..n).map_while(|i| many_value(&from, i)).collect()
}

/// Where the generated values of a type start (`docs/spikes/filters.md`, the state past the
/// size limit): `0`, `"0"`, `"v"`, `2000-01-01` and `2000-01-01T00:00:00`; none for a boolean.
#[must_use]
pub fn many_origin(t: ScalarType) -> Option<Literal> {
    Some(match t {
        ScalarType::Boolean => return None,
        ScalarType::Integer => Literal::Integer { value: 0 },
        ScalarType::Real => Literal::Real {
            value: "0".to_owned(),
        },
        ScalarType::String => Literal::String {
            value: "v".to_owned(),
        },
        ScalarType::Date => Literal::Date {
            value: "2000-01-01".to_owned(),
        },
        ScalarType::DateTime => Literal::DateTime {
            value: "2000-01-01T00:00:00".to_owned(),
        },
    })
}

/// The generated value `i` from `from`, as the conformance file's `many` is expanded in both
/// languages: an integer `from + i`; a real `from + i + 0.5`; a string `from` followed by `i` in
/// five digits (none from 100,000); a date `from` plus `i` days; a date-time `from` plus `i` days.
#[must_use]
pub fn many_value(from: &Literal, i: usize) -> Option<Literal> {
    let n = i64::try_from(i).ok()?;
    Some(match from {
        Literal::Integer { value } => Literal::Integer {
            value: value.checked_add(n)?,
        },
        #[expect(clippy::cast_precision_loss, reason = "small whole numbers")]
        Literal::Real { value } => real(crate::literal::real(value)? + n as f64 + 0.5),
        Literal::String { value } if i < MAX_MANY_STRINGS => Literal::String {
            value: format!("{value}{i:05}"),
        },
        Literal::Date { value } => Literal::Date {
            value: shift_date(value, n)?,
        },
        Literal::DateTime { value } => Literal::DateTime {
            value: shift_date_time(value, n.checked_mul(86_400)?)?,
        },
        _ => return None,
    })
}

/// The readings of the clock a module is checked at, for an input of type `t` saved at
/// `default`: the saved day and the days either side of it, a year's last day and the next
/// year's first, the leap day and the days either side of it (`date`); midnight and the last
/// second of the saved day, of a year's end and of the leap day (`dateTime`).
#[must_use]
pub fn clock_values(t: ScalarType, default: &Literal) -> Vec<Literal> {
    let day = match default {
        Literal::Date { value } => value.clone(),
        Literal::DateTime { value } => value
            .split_once('T')
            .map_or_else(String::new, |(d, _)| d.to_owned()),
        _ => String::new(),
    };
    let mut out = vec![default.clone()];
    match t {
        ScalarType::Date => {
            let mut days: Vec<String> = [-1, 1]
                .into_iter()
                .filter_map(|d| shift_date(&day, d))
                .collect();
            days.extend(
                [
                    "1999-12-31",
                    "2000-01-01",
                    "2024-02-28",
                    "2024-02-29",
                    "2024-03-01",
                ]
                .map(str::to_owned),
            );
            out.extend(days.into_iter().map(|value| Literal::Date { value }));
        }
        ScalarType::DateTime => {
            out.extend(
                [
                    format!("{day}T00:00:00"),
                    format!("{day}T23:59:59"),
                    "1999-12-31T23:59:59".to_owned(),
                    "2000-01-01T00:00:00".to_owned(),
                    "2024-02-29T00:00:00".to_owned(),
                    "2024-02-29T23:59:59".to_owned(),
                ]
                .into_iter()
                .filter(|v| v.len() == 19)
                .map(|value| Literal::DateTime { value }),
            );
        }
        _ => {}
    }
    let mut seen = Vec::new();
    out.retain(|v| {
        let new = !seen.contains(v);
        seen.push(v.clone());
        new
    });
    out
}

/// `state` reading one clock after its input `changed` was set: `clock:TODAY` the date of
/// `clock:NOW`, or `clock:NOW` moved to the day of `clock:TODAY` at the same time of day.
fn align_clock(state: &mut State, changed: &str) {
    let (today, now) = (clock_id("TODAY"), clock_id("NOW"));
    let (today, now) = (today.as_str(), now.as_str());
    let (Some(Literal::Date { value: day }), Some(Literal::DateTime { value: at })) = (
        state.get(today).and_then(InputValue::literal).cloned(),
        state.get(now).and_then(InputValue::literal).cloned(),
    ) else {
        return;
    };
    let Some((at_day, time)) = at.split_once('T') else {
        return;
    };
    if changed == now {
        state.insert(
            today.to_owned(),
            Literal::Date {
                value: at_day.to_owned(),
            }
            .into(),
        );
    } else if changed == today {
        state.insert(
            now.to_owned(),
            Literal::DateTime {
                value: format!("{day}T{time}"),
            }
            .into(),
        );
    }
}

/// Whether `state` reads one clock: no `clock:TODAY` other than the date of its `clock:NOW`.
pub(crate) fn one_clock(state: &State) -> bool {
    let (today, now) = (clock_id("TODAY"), clock_id("NOW"));
    match (
        state.get(today.as_str()).and_then(InputValue::literal),
        state.get(now.as_str()).and_then(InputValue::literal),
    ) {
        (Some(Literal::Date { value: day }), Some(Literal::DateTime { value: at })) => {
            at.split_once('T').is_some_and(|(d, _)| d == day)
        }
        _ => true,
    }
}

/// The first separator a query's text leaves alone, as the text around it: a comma before a
/// closing parenthesis (`,)`), after an opening one (`(,`), or `&&` before a closing one;
/// whitespace between them is ignored. `None` for a text with none.
#[must_use]
pub fn separator_fault(text: &str) -> Option<&'static str> {
    let next = |rest: &str| rest.trim_start().chars().next();
    for (at, c) in text.char_indices() {
        let rest = &text[at + c.len_utf8()..];
        match c {
            ',' if next(rest) == Some(')') => return Some(",)"),
            '(' if next(rest) == Some(',') => return Some("(,"),
            '&' if rest.starts_with('&') && next(&rest[1..]) == Some(')') => return Some("&& )"),
            _ => {}
        }
    }
    None
}

/// One state of a worksheet's module checked against the planner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConformanceCase {
    /// The worksheet.
    pub worksheet: NodeId,
    /// What the state is ([`conformance_states`]), or the scenario it was captured in.
    pub label: String,
    /// The state.
    pub state: State,
    /// The planner's query for the worksheet in this state; `None` when it is blocked there, or
    /// when it is not asked: a state the module leaves unserved past the size limit
    /// ([`FILTER_SIZE`]), which agrees whatever the planner does (`blocked` is then `None` too).
    pub query: Option<String>,
    /// The constructs that block the planner in this state, sorted; `None` when it is not
    /// blocked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Vec<String>>,
    /// The worksheet shows nothing in this state of a wired Measure Names input.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub planned_empty: bool,
    /// The module's query for the state ([`render`]); `None` when it has none.
    pub rendered: Option<String>,
    /// The module answers the state without a query.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rendered_empty: bool,
    /// The constructs the module names for the state when it leaves it unserved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unserved: Option<Vec<String>>,
    /// Why the module has neither a query nor an unserved variant for the state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl ConformanceCase {
    /// Whether the module agrees with the planner: the same text, with no separator left
    /// alone ([`separator_fault`]); or no text from either, the module naming the constructs
    /// the planner is blocked by; or a state the module leaves unserved because it cannot
    /// serve every state (`parameter:variants`), because serving it would collide with a name
    /// of the model (`nameCollision`), or because a filter state is past the size limit
    /// (`filterSize`), or because the plan does not apply an action's selection to the
    /// worksheet (`unservedAction:<reason>`), whatever the planner does.
    #[must_use]
    pub fn agrees(&self) -> bool {
        if self.planned_empty || self.rendered_empty {
            return self.planned_empty && self.rendered_empty && self.problem.is_none();
        }
        match (&self.rendered, &self.unserved) {
            (Some(text), None) => {
                self.query.as_ref() == Some(text) && separator_fault(text).is_none()
            }
            (None, Some(constructs)) => {
                let module_level = |c: &String| {
                    c == "parameter:variants"
                        || c == "nameCollision"
                        || c == FILTER_SIZE
                        || c.starts_with(UNSERVED_ACTION_FAMILY)
                };
                // A null in a selected mark (`actionFilter`): unserved whatever the planner
                // does (`docs/spikes/filters.md`, sixth pass).
                let selected_null = constructs.iter().all(|c| c == "actionFilter")
                    && self.state.iter().any(|(id, v)| {
                        id.starts_with("action:") && v.predicate().is_some_and(dax::has_null)
                    });
                if constructs.iter().all(module_level) || selected_null {
                    true
                } else {
                    self.query.is_none() && self.blocked.as_ref() == Some(constructs)
                }
            }
            _ => false,
        }
    }
}

/// Each planned worksheet's module of `plan` checked in each of its [`conformance_states`],
/// and in each of `extra` (states named by label, such as captured scenarios; only the inputs
/// of the module are read): the planner's query for the state (the worksheet planned in the
/// state against the plan's designs, [`crate::plan_under`]) next to the module's.
///
/// Bounded ([`bounded_states`]): the states past the bounds are not checked and are counted in
/// [`Conformance::excess`].
#[must_use]
pub fn conformance(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    extra: &[(String, State)],
) -> Conformance {
    let (options, experiments) = rules;
    let (modules, excess) = bounded_states(plan, extra, StateBounds::default());
    let replanner = crate::planner::Replanner::new(model, names, plan);
    let entered = Entered::new(model, options);
    let mut cases: Vec<_> = modules
        .into_iter()
        .flat_map(|(sheet, module, states)| {
            states
                .into_iter()
                .map(move |(label, state)| Some((sheet, module, label, state)))
        })
        .collect();
    let order = state_order(cases.iter().flatten().map(|c| &c.3));
    let mut out: Vec<Option<ConformanceCase>> = cases.iter().map(|_| None).collect();
    for i in order {
        let Some((sheet, module, label, state)) = cases[i].take() else {
            continue;
        };
        let rendering = render(&plan.inputs, module, &state);
        // Past the size limit the module is unserved whatever the planner does
        // (`ConformanceCase::agrees`): the planner is not asked.
        let past_limit =
            matches!(&rendering, Ok(Rendering::Unserved(c)) if c.iter().all(|c| c == FILTER_SIZE));
        let planned =
            (!past_limit)
                .then(|| entered.get(&state))
                .and_then(|planned| {
                    planned.as_ref().as_ref().ok().and_then(|(m, o)| {
                        replanner.plan(m, names, o, experiments, &sheet.worksheet)
                    })
                });
        let query = planned
            .as_ref()
            .and_then(|p| p.query.as_ref())
            .and_then(|q| dax::query_with(q, options.deviation).ok());
        let planned_empty = planned
            .as_ref()
            .and_then(|p| p.nothing.as_ref())
            .is_some_and(|nothing| {
                sheet
                    .query
                    .as_ref()
                    .and_then(|q| q.measure_names.as_ref())
                    .is_some_and(|f| f.filter == nothing.filter && f.wiring.input().is_some())
            });
        let blocked = planned
            .as_ref()
            .filter(|p| p.query.is_none() && !planned_empty)
            .map(crate::planner::unserved_constructs);
        let (rendered, unserved, problem, rendered_empty) = match rendering {
            Ok(Rendering::Query(text)) => (Some(text), None, None, false),
            Ok(Rendering::Empty) => (None, None, None, true),
            Ok(Rendering::Unserved(constructs)) => (None, Some(constructs), None, false),
            Err(e) => (None, None, Some(e.to_string()), false),
        };
        out[i] = Some(ConformanceCase {
            worksheet: sheet.worksheet.clone(),
            label,
            state,
            query,
            blocked,
            planned_empty,
            rendered,
            rendered_empty,
            unserved,
            problem,
        });
    }
    Conformance {
        cases: out.into_iter().flatten().collect(),
        excess,
    }
}

/// The order to check cases in, given their states: each state's cases together, in the order
/// the states first appear, so that a model entered in a state ([`Entered`]) serves all of its
/// cases before the next state is entered. A workbook's modules share most of their states.
pub(crate) fn state_order<'s>(states: impl IntoIterator<Item = &'s State>) -> Vec<usize> {
    let mut first = std::collections::HashMap::new();
    let ranks: Vec<usize> = states
        .into_iter()
        .map(|s| {
            let next = first.len();
            *first.entry(format!("{s:?}")).or_insert(next)
        })
        .collect();
    let mut order: Vec<usize> = (0..ranks.len()).collect();
    order.sort_by_key(|&i| ranks[i]);
    order
}

/// The most conformance states of one module.
pub const MAX_MODULE_STATES: usize = 256;

/// The most conformance states of one workbook; past it each module keeps an equal share, and
/// at least [`MIN_MODULE_STATES`].
pub const MAX_WORKBOOK_STATES: usize = 2048;

/// The fewest conformance states a module keeps when a workbook's are past
/// [`MAX_WORKBOOK_STATES`].
pub const MIN_MODULE_STATES: usize = 32;

/// The bounds on conformance states ([`bounded_states`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateBounds {
    /// The most states of one module.
    pub module: usize,
    /// The most states of one workbook, past which each module keeps an equal share.
    pub workbook: usize,
    /// The fewest states a module keeps when the workbook's are past `workbook`.
    pub min_module: usize,
}

impl Default for StateBounds {
    fn default() -> Self {
        Self {
            module: MAX_MODULE_STATES,
            workbook: MAX_WORKBOOK_STATES,
            min_module: MIN_MODULE_STATES,
        }
    }
}

/// The states of each planned worksheet's module that [`conformance`] checks, and those it
/// leaves out. Each module's [`conformance_states`], in order, then `extra`, with two bounds:
///
/// - A state in which a filter input holds more than [`MAX_FILTER_VALUES`] values is checked
///   once per input, on the first module that reads it: the size limit is the renderer's, before
///   any variant, so it is the same for every module.
/// - A module keeps at most `bounds.module` of its own states ([`MAX_MODULE_STATES`]), and
///   when the workbook's would be more than `bounds.workbook` ([`MAX_WORKBOOK_STATES`]), at
///   most an equal share of them (at least `bounds.min_module`, [`MIN_MODULE_STATES`]). The
///   states kept are the saved state and those past the size limit (checked nowhere else, so
///   kept past the bound),
///   then one state of each input alone in turn, the states that set several inputs (the
///   separator states, the combinations) taking their turn as one more input
///   ([`kept_in_turn`]), so that every input keeps states; they stay in their order.
///   The states of `extra` (captured scenarios) are always kept.
#[must_use]
pub fn bounded_states<'p>(
    plan: &'p DataPlan,
    extra: &[(String, State)],
    bounds: StateBounds,
) -> (Vec<ModuleStates<'p>>, Vec<ExcessStates>) {
    let units: Vec<(&rfm_ir::plan::WorksheetPlan, &QueryModule)> = plan
        .worksheets
        .iter()
        .filter_map(|s| s.module.as_ref().map(|m| (s, m)))
        .collect();
    let lists = units
        .iter()
        .map(|(_, m)| conformance_states(&plan.inputs, m))
        .collect();
    let (states, left) = bound(lists, extra, bounds, ("worksheet", "a module"));
    let excess = left
        .into_iter()
        .map(|(i, states, reason)| ExcessStates {
            worksheet: units[i].0.worksheet.clone(),
            states,
            reason,
        })
        .collect();
    let modules = units
        .into_iter()
        .zip(states)
        .map(|((sheet, module), states)| (sheet, module, states))
        .collect();
    (modules, excess)
}

/// One unit's conformance states, each with its label.
pub(crate) type LabelledStates = Vec<(String, State)>;

/// The rules of [`bounded_states`] over the conformance states of several units (worksheets'
/// modules, fused queries' modules, requests), each list in its unit's order, the saved state
/// first: the states kept of each, then `extra` over its saved state; and each unit's states
/// left out, by its index, with the reason (`unit` names an earlier unit, `bounded` a unit in
/// the bound's reason).
pub(crate) fn bound(
    lists: Vec<LabelledStates>,
    extra: &[(String, State)],
    bounds: StateBounds,
    (unit, bounded): (&str, &str),
) -> (Vec<LabelledStates>, Vec<(usize, usize, String)>) {
    let mut units: Vec<LabelledStates> = Vec::with_capacity(lists.len());
    let mut excess = Vec::new();
    let mut size_checked: BTreeSet<String> = BTreeSet::new();
    for (i, list) in lists.into_iter().enumerate() {
        let mut states = Vec::new();
        let mut repeated = 0;
        for (label, state) in list {
            let big: Vec<&String> = state
                .iter()
                .filter(|(_, v)| {
                    v.predicate()
                        .is_some_and(|p| values_held(p) > MAX_FILTER_VALUES)
                })
                .map(|(id, _)| id)
                .collect();
            if !big.is_empty() && big.iter().all(|id| size_checked.contains(*id)) {
                repeated += 1;
                continue;
            }
            for id in big {
                size_checked.insert(id.clone());
            }
            states.push((label, state));
        }
        if repeated > 0 {
            excess.push((
                i,
                repeated,
                format!("the filter size limit is checked once per input, on an earlier {unit}"),
            ));
        }
        units.push(states);
    }
    let total: usize = units.iter().map(Vec::len).sum();
    let share = if total > bounds.workbook {
        (bounds.workbook / units.len().max(1)).max(bounds.min_module)
    } else {
        bounds.module
    }
    .min(bounds.module);
    for (i, states) in units.iter_mut().enumerate() {
        if states.len() > share {
            let before = states.len();
            *states = kept_in_turn(std::mem::take(states), share);
            excess.push((
                i,
                before - states.len(),
                format!("past the bound of {share} states {bounded} (of {total} in the workbook)"),
            ));
        }
        let saved = states.first().map(|(_, s)| s.clone()).unwrap_or_default();
        for (label, state) in extra {
            let mut own = saved.clone();
            for (id, value) in state {
                if own.contains_key(id) {
                    own.insert(id.clone(), value.clone());
                }
            }
            states.push((label.clone(), own));
        }
    }
    (units, excess)
}

/// The first `keep` of a module's conformance `states` (the saved state first) taken in turn:
/// the saved state and the states past the size limit (all of them, past `keep` if need be),
/// then the first state that sets only the
/// first input, the first that sets only the second, and so on, the states that set several
/// inputs as one more input; then each one's second; in their order.
fn kept_in_turn(states: Vec<(String, State)>, keep: usize) -> Vec<(String, State)> {
    let Some((_, saved)) = states.first() else {
        return states;
    };
    let mut groups: Vec<Option<&String>> = Vec::new();
    let mut place: Vec<(usize, usize)> = Vec::with_capacity(states.len());
    let mut sizes: Vec<usize> = Vec::new();
    for (i, (_, state)) in states.iter().enumerate() {
        if i == 0 {
            place.push((0, 0));
            continue;
        }
        let changed: Vec<&String> = state
            .iter()
            .filter(|(id, v)| saved.get(*id) != Some(*v))
            .map(|(id, _)| id)
            .collect();
        let key = match changed.as_slice() {
            [one] => Some(*one),
            _ => None,
        };
        let group = groups.iter().position(|g| *g == key).unwrap_or_else(|| {
            groups.push(key);
            sizes.push(0);
            groups.len() - 1
        });
        place.push((sizes[group], group));
        sizes[group] += 1;
    }
    // The saved state and a state past the size limit (checked on this module alone) first.
    let first = |i: usize| {
        i == 0
            || states[i].1.values().any(|v| {
                v.predicate()
                    .is_some_and(|p| values_held(p) > MAX_FILTER_VALUES)
            })
    };
    let mut order: Vec<usize> = (0..states.len()).collect();
    order.sort_by_key(|&i| (usize::from(!first(i)), place[i]));
    let keep = keep.max((0..states.len()).filter(|&i| first(i)).count());
    let mut kept: Vec<usize> = order.into_iter().take(keep).collect();
    kept.sort_unstable();
    let mut states: Vec<Option<(String, State)>> = states.into_iter().map(Some).collect();
    kept.into_iter().filter_map(|i| states[i].take()).collect()
}

/// A planned worksheet, its module, and the states it is checked in.
pub type ModuleStates<'p> = (
    &'p rfm_ir::plan::WorksheetPlan,
    &'p QueryModule,
    Vec<(String, State)>,
);

/// The values a filter state holds, as written (a tuple counts each of its values).
fn values_held(state: &FilterPredicate) -> usize {
    match state {
        FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges } => {
            values.len() + 2 * ranges.len()
        }
        FilterPredicate::Tuples { rows, .. } => rows.iter().map(Vec::len).sum(),
        FilterPredicate::All
        | FilterPredicate::Empty
        | FilterPredicate::Range { .. }
        | FilterPredicate::Top { .. } => 0,
    }
}

/// A workbook's conformance: the states checked, and those left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conformance {
    /// Each state checked.
    pub cases: Vec<ConformanceCase>,
    /// The states not checked, by worksheet, and why.
    pub excess: Vec<ExcessStates>,
}

/// States of a worksheet's module that [`conformance`] does not check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExcessStates {
    /// The worksheet.
    pub worksheet: NodeId,
    /// How many.
    pub states: usize,
    /// Why.
    pub reason: String,
}

/// One state of a fused query's module checked against the planner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FusedConformanceCase {
    /// The fused query ([`rfm_ir::plan::FusedQuery::name`]).
    pub fused: String,
    /// What the state is ([`fused_conformance_states`]), or the scenario it was captured in.
    pub label: String,
    /// The state.
    pub state: State,
    /// The planner's fused query for the state ([`crate::fused_under`]); `None` when the
    /// members are not fused there.
    pub query: Option<String>,
    /// The members the planner's query answers, with their grains and columns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<FusedMember>>,
    /// The module's query for the state ([`render_fused`]); `None` when it is unfused.
    pub rendered: Option<String>,
    /// The members the module's variant answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_members: Option<Vec<FusedMember>>,
    /// Why neither the planner nor the module could be read for the state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl FusedConformanceCase {
    /// Whether the module agrees with the planner: the same text for the same members, each
    /// with the same grain and columns; or both unfused.
    #[must_use]
    pub fn agrees(&self) -> bool {
        self.problem.is_none()
            && self.query == self.rendered
            && self.members == self.rendered_members
    }
}

/// States of a fused query's module or of a request that its conformance does not check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupExcess {
    /// The fused query or the request, by name.
    pub name: String,
    /// How many.
    pub states: usize,
    /// Why.
    pub reason: String,
}

/// Each fused query's module of `plan` checked in each of its [`fused_conformance_states`] and
/// each of `extra`, as [`conformance`] checks the worksheets' modules: the planner's fused
/// query for the state ([`crate::fused_under`]) next to the module's. Bounded as the
/// worksheets' modules are ([`bounded_states`]), the fused modules of the workbook taken
/// together: the states past the bounds are not checked, and are returned beside the cases.
#[must_use]
pub fn fused_conformance(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    extra: &[(String, State)],
) -> (Vec<FusedConformanceCase>, Vec<GroupExcess>) {
    let replanner = crate::planner::Replanner::new(model, names, plan);
    let entered = Entered::new(model, rules.0);
    fused_conformance_with(
        &Checking::new(names, rules, plan, &replanner, &entered),
        extra,
    )
}

/// What the fused and the request checks of one plan share: its designs restored once, the
/// model entered in each state once, and each fused query's planner made once (its bounds are
/// read by building its module: [`crate::FusedUnder`]).
pub(crate) struct Checking<'a> {
    pub(crate) names: &'a NameMap,
    pub(crate) rules: (&'a PlanOptions, &'a Experiments),
    pub(crate) plan: &'a DataPlan,
    pub(crate) replanner: &'a crate::planner::Replanner,
    pub(crate) entered: &'a Entered<'a>,
    planners: std::cell::RefCell<BTreeMap<String, std::rc::Rc<crate::FusedUnder<'a>>>>,
}

impl<'a> Checking<'a> {
    pub(crate) fn new(
        names: &'a NameMap,
        rules: (&'a PlanOptions, &'a Experiments),
        plan: &'a DataPlan,
        replanner: &'a crate::planner::Replanner,
        entered: &'a Entered<'a>,
    ) -> Self {
        Self {
            names,
            rules,
            plan,
            replanner,
            entered,
            planners: std::cell::RefCell::default(),
        }
    }

    /// The planner of `fused`, a fused query of the plan, made on first use.
    pub(crate) fn fused(
        &self,
        fused: &'a rfm_ir::plan::FusedQuery,
    ) -> std::rc::Rc<crate::FusedUnder<'a>> {
        if let Some(p) = self.planners.borrow().get(&fused.name) {
            return std::rc::Rc::clone(p);
        }
        let planner = std::rc::Rc::new(crate::FusedUnder::sharing(
            self.entered,
            self.names,
            self.rules,
            self.plan,
            self.replanner,
            fused,
        ));
        self.planners
            .borrow_mut()
            .insert(fused.name.clone(), std::rc::Rc::clone(&planner));
        planner
    }
}

/// [`fused_conformance`] with what it shares with the request check.
pub(crate) fn fused_conformance_with(
    checking: &Checking<'_>,
    extra: &[(String, State)],
) -> (Vec<FusedConformanceCase>, Vec<GroupExcess>) {
    let plan = checking.plan;
    let (options, _) = checking.rules;
    let groups: Vec<(&rfm_ir::plan::FusedQuery, &FusedModule)> = plan
        .fused
        .iter()
        .filter_map(|f| f.module.as_ref().map(|m| (f, m)))
        .collect();
    let lists = groups
        .iter()
        .map(|(_, m)| fused_conformance_states(&plan.inputs, m))
        .collect();
    let (lists, left) = bound(
        lists,
        extra,
        StateBounds::default(),
        ("fused query", "a fused module"),
    );
    let excess = left
        .into_iter()
        .map(|(i, states, reason)| GroupExcess {
            name: groups[i].0.name.clone(),
            states,
            reason,
        })
        .collect();
    let mut cases: Vec<_> = groups
        .into_iter()
        .zip(lists)
        .flat_map(|((fused, module), states)| {
            states
                .into_iter()
                .map(move |(label, state)| Some((fused, module, label, state)))
        })
        .collect();
    let order = state_order(cases.iter().flatten().map(|c| &c.3));
    let mut out: Vec<Option<FusedConformanceCase>> = cases.iter().map(|_| None).collect();
    for i in order {
        let Some((fused, module, label, state)) = cases[i].take() else {
            continue;
        };
        let mut problem = None;
        let (query, members) = match checking.fused(fused).query_in(checking.entered, &state) {
            Ok(Some(q)) => match dax::query_with(&q.query, options.deviation) {
                Ok(text) => (Some(text), Some(q.members)),
                Err(e) => {
                    problem = Some(e.to_string());
                    (None, None)
                }
            },
            Ok(None) => (None, None),
            Err(e) => {
                problem = Some(e);
                (None, None)
            }
        };
        let (rendered, rendered_members) = match render_fused(&plan.inputs, module, &state) {
            Ok(FusedRendering::Query { text, members }) => (Some(text), Some(members.to_vec())),
            Ok(FusedRendering::Unfused) => (None, None),
            Err(e) => {
                problem.get_or_insert(e.to_string());
                (None, None)
            }
        };
        out[i] = Some(FusedConformanceCase {
            fused: fused.name.clone(),
            label,
            state,
            query,
            members,
            rendered,
            rendered_members,
            problem,
        });
    }
    (out.into_iter().flatten().collect(), excess)
}

/// Every combination of `inputs`' values, each over `base`, in order (the last input
/// varying fastest).
#[must_use]
pub fn product(base: &State, inputs: &[(String, Vec<InputValue>)]) -> Vec<State> {
    let mut out = vec![base.clone()];
    for (id, values) in inputs {
        let mut next = Vec::with_capacity(out.len() * values.len().max(1));
        for state in &out {
            for v in values {
                let mut s = state.clone();
                s.insert(id.clone(), v.clone());
                next.push(s);
            }
        }
        if !values.is_empty() {
            out = next;
        }
    }
    out
}

fn number(v: &Literal) -> Option<f64> {
    match v {
        #[expect(clippy::cast_precision_loss, reason = "witnesses only need to be near")]
        Literal::Integer { value } => Some(*value as f64),
        Literal::Real { value } => value.parse().ok(),
        _ => None,
    }
}

fn real(v: f64) -> Literal {
    Literal::Real {
        value: format_real(v),
    }
}

/// A `YYYY-MM-DD` date moved by `days`.
fn shift_date(value: &str, days: i64) -> Option<String> {
    let mut parts = value.splitn(3, '-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    let (y, m, d) = civil(days_from_civil(y, m, d) + days);
    (1..=9999)
        .contains(&y)
        .then(|| format!("{y:04}-{m:02}-{d:02}"))
}

/// A `YYYY-MM-DDTHH:MM:SS` date-time moved by `seconds`.
fn shift_date_time(value: &str, seconds: i64) -> Option<String> {
    let (day, clock) = value.split_once('T')?;
    let mut parts = clock.splitn(3, ':');
    let h: i64 = parts.next()?.parse().ok()?;
    let mi: i64 = parts.next()?.parse().ok()?;
    let s: i64 = parts.next()?.parse().ok()?;
    let total = h * 3600 + mi * 60 + s + seconds;
    let (days, rest) = (total.div_euclid(86_400), total.rem_euclid(86_400));
    let day = shift_date(day, days)?;
    Some(format!(
        "{day}T{:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    ))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a count of days since 1970-01-01.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_text_reads_back() {
        let values = [
            (
                ScalarType::String,
                Literal::String {
                    value: "it's \"q\"\nx \\ 5% #1".to_owned(),
                },
            ),
            (ScalarType::Integer, Literal::Integer { value: -3 }),
            (
                ScalarType::Real,
                Literal::Real {
                    value: "-2.5".to_owned(),
                },
            ),
            (ScalarType::Boolean, Literal::Boolean { value: false }),
            (
                ScalarType::Date,
                Literal::Date {
                    value: "2000-02-29".to_owned(),
                },
            ),
            (
                ScalarType::DateTime,
                Literal::DateTime {
                    value: "1999-12-31T23:59:59".to_owned(),
                },
            ),
        ];
        for (t, v) in values {
            let text = value_text(&v).unwrap();
            assert_eq!(parse_value(&text, t), Some(v), "{text}");
        }
    }

    #[test]
    fn dates_shift_across_years_and_leap_days() {
        assert_eq!(shift_date("1999-12-31", 1).as_deref(), Some("2000-01-01"));
        assert_eq!(shift_date("2024-03-01", -1).as_deref(), Some("2024-02-29"));
        assert_eq!(
            shift_date_time("1999-12-31T23:59:59", 1).as_deref(),
            Some("2000-01-01T00:00:00")
        );
    }

    #[test]
    fn witnesses_hit_every_interval() {
        let c = |v| Literal::Integer { value: v };
        let w = witnesses(&[c(10), c(20)], ScalarType::Integer, &ParameterDomain::Any);
        // Below 10, 10, between, 20, above 20: every outcome of `p > 10` and `p > 20` that
        // can occur, and only those.
        for v in [9, 10, 11, 19, 20, 21] {
            assert!(w.contains(&c(v)), "{v}");
        }
        let bounded = witnesses(
            &[c(10)],
            ScalarType::Integer,
            &ParameterDomain::Range {
                min: Some(c(10)),
                max: Some(c(12)),
                step: None,
            },
        );
        assert!(!bounded.contains(&c(9)));
        assert!(bounded.contains(&c(12)));
        let s = |v: &str| Literal::String {
            value: v.to_owned(),
        };
        let w = witnesses(
            &[s("Year"), s("x")],
            ScalarType::String,
            &ParameterDomain::Any,
        );
        assert!(w.contains(&s("yEAR")));
        assert!(w.contains(&s("X")));
        // A value equal to neither, even ignoring case.
        assert!(w.contains(&s("")));
    }
}
