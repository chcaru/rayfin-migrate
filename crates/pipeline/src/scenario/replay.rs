use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::oracle::{EffectiveState, ScenarioCapture, SelectionState, Step};
use rfm_ir::plan::{ActionPlan, ActionWrite, FilterPredicate};
use rfm_ir::semantic::{ActionClearing, ActionInfo, ActionType, SemanticModel, WorksheetSemantics};
use rfm_ir::workbook::Activation;
use rfm_ir::workbook::kind::DASHBOARD;
use rfm_plan::{Deviation, template::State};

use super::{
    CaptureContext, ScenarioError, action_wrote, fires_on_click, parameter_actions,
    selection_changes_sets, source_has_hole,
};

#[derive(Default)]
pub(super) struct SelectionStep<'a> {
    pub(super) clearings: State,
    pub(super) releases: State,
    pub(super) skip_marks: bool,
    pub(super) sets_cleared: bool,
    pub(super) prefix: Option<&'a EffectiveState>,
    pub(super) explicit_clear: Option<bool>,
    pub(super) leave_released: BTreeSet<&'a str>,
}

#[derive(Clone, Copy)]
struct Held {
    step: Option<usize>,
    activation: usize,
}

type FilterAction<'a> = (&'a ActionInfo, Option<&'a ActionPlan>);

struct Timeline<'a> {
    model: &'a SemanticModel,
    scenario: &'a ScenarioCapture,
    context: CaptureContext<'a>,
    deviation: Option<Deviation>,
    dashboard: NodeId,
    activation: usize,
    held: BTreeMap<&'a str, Held>,
    released: BTreeSet<(&'a NodeId, &'a NodeId)>,
    steps: Vec<SelectionStep<'a>>,
}

/// Establishes which selections survive before replay reads their captured final marks.
pub(super) fn analyze<'a>(
    model: &'a SemanticModel,
    scenario: &'a ScenarioCapture,
    context: &CaptureContext<'a>,
    initially_selected: Option<&BTreeSet<&str>>,
    deviation: Option<Deviation>,
) -> Result<Vec<SelectionStep<'a>>, ScenarioError> {
    let active = if scenario
        .steps
        .iter()
        .any(|s| matches!(s, Step::ActivateSheet { .. }))
    {
        context.default_scenario().map_or_else(
            || {
                context
                    .capture
                    .map_or("", |capture| capture.source.initial_sheet.as_str())
            },
            |default| default.state.active_sheet.as_str(),
        )
    } else {
        scenario.state.active_sheet.as_str()
    };
    let mut timeline = Timeline {
        model,
        scenario,
        context: *context,
        deviation,
        dashboard: NodeId::root(DASHBOARD, active),
        activation: 0,
        held: model
            .worksheets
            .iter()
            .filter(|ws| initially_selected.is_none_or(|names| names.contains(ws.name.as_str())))
            .map(|ws| {
                (
                    ws.name.as_str(),
                    Held {
                        step: None,
                        activation: 0,
                    },
                )
            })
            .collect(),
        released: BTreeSet::new(),
        steps: (0..scenario.steps.len())
            .map(|_| SelectionStep::default())
            .collect(),
    };
    for (index, step) in scenario.steps.iter().enumerate() {
        match step {
            Step::ActivateSheet { sheet } => {
                timeline.dashboard = NodeId::root(DASHBOARD, sheet);
                timeline.activation += 1;
            }
            Step::SelectMarks { worksheet, .. } | Step::SelectByClick { worksheet, .. } => {
                timeline
                    .select(index, worksheet, matches!(step, Step::SelectByClick { .. }))
                    .map_err(|reason| ScenarioError {
                        step: index,
                        op: step.op(),
                        reason,
                    })?;
            }
            Step::ClearSelection { worksheet } => timeline.clear(index, worksheet),
            _ => {}
        }
    }
    Ok(timeline.steps)
}

pub(super) fn next_on<'a>(
    steps: &'a [Step],
    index: usize,
    worksheet: &str,
    include_clicks: bool,
) -> Option<&'a Step> {
    steps[index + 1..].iter().find(|step| match step {
        Step::SelectMarks { worksheet: w, .. } | Step::ClearSelection { worksheet: w } => {
            w == worksheet
        }
        Step::SelectByClick { worksheet: w, .. } => include_clicks && w == worksheet,
        _ => false,
    })
}

pub(super) fn click_not_modelled(worksheet: &str) -> String {
    format!(
        "a selection by click on `{worksheet}` is not modelled: its selected mark is known only from the capture"
    )
}

fn action_name(action: &ActionInfo) -> &str {
    action.caption.as_deref().unwrap_or(&action.name)
}

fn on_select_filter(action: &ActionInfo) -> bool {
    action.action_type == ActionType::Filter && fires_on_click(action)
}

fn releases(f: &ActionWrite, g: &ActionWrite) -> bool {
    f.target == g.target && f.fields.iter().any(|field| g.fields.contains(field))
}

fn may_write_target(action: &ActionInfo, source: &NodeId, target: &NodeId) -> bool {
    (!action.dashboard_target || target != source) && action.targets.contains(target)
}

fn marked<'a>(state: &'a EffectiveState, sheet: &str) -> Option<&'a SelectionState> {
    state.selections.iter().find(|s| {
        s.worksheet == sheet && s.failure.is_none() && s.tables.iter().any(|t| !t.rows.is_empty())
    })
}

#[derive(Clone, Copy)]
enum ClearedBy {
    CoSource,
    Released,
}

impl<'a> Timeline<'a> {
    fn worksheet(&self, name: &str) -> Option<&'a WorksheetSemantics> {
        self.model.worksheets.iter().find(|ws| ws.name == name)
    }

    fn is_released(&self, action: &NodeId, write: &ActionWrite) -> bool {
        !write.fields.is_empty() && self.released.contains(&(action, &write.target))
    }

    fn sourced_by(&self, ws: &NodeId) -> Vec<FilterAction<'a>> {
        self.model
            .actions
            .iter()
            .filter(|f| on_select_filter(f) && f.sources.contains(ws))
            .map(|f| {
                (
                    f,
                    self.context.actions.iter().find(|record| record.id == f.id),
                )
            })
            .collect()
    }

    fn select(&mut self, index: usize, name: &'a str, clicked: bool) -> Result<(), String> {
        let next = next_on(&self.scenario.steps, index, name, true);
        if clicked && next.is_some() {
            return Err(click_not_modelled(name));
        }
        let Some(ws) = self.worksheet(name) else {
            return Err(format!("there is no worksheet `{name}`"));
        };
        if matches!(next, Some(Step::ClearSelection { .. }))
            && !parameter_actions(self.model, name)?.is_empty()
        {
            return Err(format!(
                "a later step clears this selection on `{name}`, whose parameter actions it sets; \
                 whether Tableau still holds the selection then, and so applies their clearing, is not established"
            ));
        }
        let own = self.sourced_by(&ws.id);
        if self.scenario.taken_by_parameters(index).is_some() {
            self.check_taken(ws, &own)?;
            self.held.remove(name);
            return Ok(());
        }
        if clicked {
            self.check_click(index, ws)?;
        }
        let prefix = self.context.prefix(self.scenario, index);
        let prefix_marks = prefix.and_then(|s| marked(&s.state, name));
        if !clicked
            && next.is_some()
            && let Some(prefix) = prefix
            && prefix_marks.is_none()
        {
            if let Some(failure) = prefix.failure.as_ref().or_else(|| {
                prefix
                    .state
                    .selections
                    .iter()
                    .find(|s| s.worksheet == name)
                    .and_then(|s| s.failure.as_ref())
            }) {
                return Err(format!(
                    "the selection on `{name}` could not be read: {}",
                    failure.message
                ));
            }
            return Err(format!("the step on `{name}` selected no mark in Tableau"));
        }
        // A later peer clearing proves that these final marks cannot be the selection being
        // cleared. When final marks are absent, only the step's exact prefix can supply them.
        let final_marks = next
            .is_none()
            .then(|| marked(&self.scenario.state, name))
            .flatten();
        let marks = final_marks.or(prefix_marks);
        let mut running = Vec::new();
        for (f, record) in own {
            if let Some(record) = record {
                let grains = source_has_hole(record, &ws.id);
                if grains != Some(false) && marks.is_none() {
                    let caption = action_name(f);
                    return Err(if grains.is_none() {
                        format!(
                            "`{name}` is not planned, so whether it draws a pane with no dimension for `{caption}`, and so whether `{caption}` filtered, is not recorded"
                        )
                    } else {
                        format!(
                            "the step on `{name}` selected a mark, and `{name}` draws a pane with no dimension for `{caption}`: whether the mark was that pane's, and so whether `{caption}` filtered, is not recorded"
                        )
                    });
                }
                if let Some(marks) = marks
                    && !action_wrote(self.model, &ws.id, f, marks, grains)?
                {
                    continue;
                }
            }
            running.push((f, record));
        }
        self.apply_effects(index, ws, &running)?;
        self.held.insert(
            name,
            Held {
                step: Some(index),
                activation: self.activation,
            },
        );
        Ok(())
    }

    fn check_taken(&self, ws: &WorksheetSemantics, own: &[FilterAction<'_>]) -> Result<(), String> {
        for other in self
            .held
            .keys()
            .filter_map(|&name| self.worksheet(name))
            .filter(|other| other.id != ws.id)
        {
            if own.iter().any(|(f, record)| {
                f.sources.contains(&other.id)
                    || self.sourced_by(&other.id).iter().any(|(g, candidate)| {
                        !g.sources.contains(&ws.id)
                            && candidate.is_some_and(|g| {
                                g.writes.iter().any(|to| match record {
                                    Some(f) => f.writes.iter().any(|from| releases(from, to)),
                                    None => {
                                        !to.fields.is_empty()
                                            && may_write_target(f, &ws.id, &to.target)
                                    }
                                })
                            })
                    })
            }) {
                return Err(format!(
                    "a parameter action took the selection on `{}`, which would clear or release the selection on `{}`",
                    ws.name, other.name
                ));
            }
        }
        Ok(())
    }

    fn check_click(&self, index: usize, ws: &WorksheetSemantics) -> Result<(), String> {
        let name = &ws.name;
        if self
            .scenario
            .step_effects
            .iter()
            .find(|e| usize::try_from(e.step).ok() == Some(index))
            .is_none_or(|effect| effect.selected_marks == 0)
        {
            return Err(format!(
                "whether the click on `{name}` selected a mark is not recorded"
            ));
        }
        if let Some(action) = self.model.actions.iter().find(|a| {
            a.activation == Some(Activation::Hover)
                && a.sources.contains(&ws.id)
                && matches!(a.action_type, ActionType::Filter | ActionType::Parameter)
        }) {
            return Err(format!(
                "a click on `{name}` rests the pointer on a mark, which runs the hover action `{}`; hover actions are not modelled",
                action_name(action)
            ));
        }
        Ok(())
    }

    fn apply_effects(
        &mut self,
        index: usize,
        ws: &WorksheetSemantics,
        running: &[FilterAction<'a>],
    ) -> Result<(), String> {
        let others: Vec<_> = self
            .held
            .iter()
            .filter_map(|(&name, &held)| {
                let other = self.worksheet(name)?;
                (other.id != ws.id).then_some((other, held))
            })
            .collect();
        let mut cleared = BTreeMap::new();
        for (other, held) in &others {
            if running.iter().any(|(f, _)| f.sources.contains(&other.id)) {
                self.check_scope(ws, other, *held)?;
                cleared.insert(other.name.as_str(), ClearedBy::CoSource);
            }
        }
        let mut new_releases = State::new();
        for g in self
            .model
            .actions
            .iter()
            .filter(|g| on_select_filter(g) && !g.sources.contains(&ws.id))
        {
            let Some(record) = self.context.actions.iter().find(|r| r.id == g.id) else {
                continue;
            };
            let sources: Vec<_> = others
                .iter()
                .filter(|(other, _)| g.sources.contains(&other.id))
                .collect();
            for to in &record.writes {
                if !sources.is_empty()
                    && !to.fields.is_empty()
                    && let Some((f, _)) = running.iter().find(|(f, record)| {
                        record.is_none() && may_write_target(f, &ws.id, &to.target)
                    })
                {
                    let target = self
                        .model
                        .worksheet(&to.target)
                        .map_or(to.target.as_str(), |w| w.name.as_str());
                    return Err(format!(
                        "a selection on `{}` runs `{}`, which is not planned, on `{target}`, where `{}` filters: whether it releases `{}` is not modelled",
                        ws.name,
                        action_name(f),
                        action_name(g),
                        action_name(g)
                    ));
                }
                if running
                    .iter()
                    .filter_map(|(_, f)| *f)
                    .any(|f| f.writes.iter().any(|from| releases(from, to)))
                {
                    for (other, held) in &sources {
                        self.check_scope(ws, other, *held)?;
                    }
                    self.released.insert((&record.id, &to.target));
                    new_releases.insert(to.input.clone(), FilterPredicate::All.into());
                }
            }
        }
        for f in running.iter().filter_map(|(_, f)| *f) {
            self.released.retain(|(id, _)| **id != f.id);
        }
        if running.iter().any(|(_, f)| f.is_some()) {
            for (other, held) in &others {
                let filters: Vec<_> = self
                    .sourced_by(&other.id)
                    .into_iter()
                    .filter_map(|(_, f)| f)
                    .collect();
                if !filters.is_empty()
                    && filters.iter().all(|f| {
                        !f.writes.is_empty() && f.writes.iter().all(|w| self.is_released(&f.id, w))
                    })
                {
                    self.check_scope(ws, other, *held)?;
                    cleared
                        .entry(other.name.as_str())
                        .or_insert(ClearedBy::Released);
                }
            }
        }
        // The deviation still follows the observed lifetimes to find the marks Tableau
        // dropped. Only the normal replay writes the clearing and release states.
        if self.deviation != Some(Deviation::FiltersAccumulate) {
            self.steps[index].releases = new_releases;
        }
        self.clear_peers(index, ws, cleared)?;
        Ok(())
    }

    fn check_scope(
        &self,
        current: &WorksheetSemantics,
        other: &WorksheetSemantics,
        held: Held,
    ) -> Result<(), String> {
        if self.activation != held.activation {
            return Err(format!(
                "an ActivateSheet lies between the selections on `{}` and `{}`",
                other.name, current.name
            ));
        }
        if ![other, current]
            .into_iter()
            .all(|sheet| sheet.visibility.dashboards.contains(&self.dashboard))
        {
            return Err(format!(
                "`{}` and `{}` are not both worksheet zones of the captured active dashboard",
                other.name, current.name
            ));
        }
        Ok(())
    }

    fn clear_peers(
        &mut self,
        index: usize,
        current: &WorksheetSemantics,
        cleared: BTreeMap<&'a str, ClearedBy>,
    ) -> Result<(), String> {
        let mut actions_cleared = BTreeSet::new();
        for (name, why) in cleared {
            let Some(held) = self.held.remove(name) else {
                continue;
            };
            let last = held
                .step
                .filter(|&step| next_on(&self.scenario.steps, step, name, true).is_none());
            if !parameter_actions(self.model, name)?.is_empty() {
                return Err(format!(
                    "a selection on `{}` clears `{name}`, which is a source of a parameter action: whether Tableau then keeps the parameter's value is not established",
                    current.name
                ));
            }
            if next_on(&self.scenario.steps, index, name, true).is_none()
                && marked(&self.scenario.state, name).is_some()
            {
                return Err(match why {
                    ClearedBy::CoSource => format!(
                        "the capture holds a selection on `{name}` after a selection on `{}`, which shares a filter action with it and so clears it",
                        current.name
                    ),
                    ClearedBy::Released => format!(
                        "the capture holds a selection on `{name}`, whose filter actions a selection on `{}` releases on every target",
                        current.name
                    ),
                });
            }
            if let Some(step) = last {
                if self.deviation == Some(Deviation::FiltersAccumulate) {
                    let prefix = self
                        .context
                        .prefix(self.scenario, step)
                        .filter(|prefix| marked(&prefix.state, name).is_some())
                        .ok_or_else(|| {
                            format!(
                                "filters-accumulate needs the selection on `{name}` from the exact prefix ending at step {step}"
                            )
                        })?;
                    self.steps[step].prefix = Some(&prefix.state);
                } else {
                    self.steps[step].skip_marks = true;
                }
            }
            let Some(sheet) = self.worksheet(name) else {
                continue;
            };
            let filters = self.sourced_by(&sheet.id);
            let placement = match why {
                // Replay K1 at the older selection's index so the co-source's tuple wins.
                ClearedBy::CoSource => last.unwrap_or(index),
                ClearedBy::Released => index,
            };
            for (action, record) in filters {
                let Some(record) = record else { continue };
                actions_cleared.insert(&record.id);
                if self.deviation == Some(Deviation::FiltersAccumulate) {
                    continue;
                }
                for w in &record.writes {
                    if self.is_released(&record.id, w) {
                        continue;
                    }
                    let invert = self.deviation == Some(Deviation::ActionClearingInverted);
                    let value = match (w.clearing, invert) {
                        (Some(ActionClearing::ShowAll), false)
                        | (Some(ActionClearing::ExcludeAll), true) => FilterPredicate::All,
                        (Some(ActionClearing::ExcludeAll), false)
                        | (Some(ActionClearing::ShowAll), true) => FilterPredicate::Empty,
                        (Some(ActionClearing::KeepFiltered), _) => continue,
                        (None, _) => {
                            return Err(format!(
                                "the filter action `{}` does not say what clearing the selection does",
                                action_name(action)
                            ));
                        }
                    };
                    self.steps[placement]
                        .clearings
                        .insert(w.input.clone(), value.into());
                }
            }
            if self.deviation != Some(Deviation::FiltersAccumulate) {
                self.steps[placement].sets_cleared |= selection_changes_sets(self.model, name);
            }
        }
        self.released
            .retain(|(action, _)| !actions_cleared.contains(action));
        Ok(())
    }

    fn clear(&mut self, index: usize, worksheet: &str) {
        if self.held.remove(worksheet).is_none() {
            if self.deviation != Some(Deviation::FiltersAccumulate) {
                self.steps[index].explicit_clear = Some(false);
            }
            return;
        }
        let Some(sheet) = self.worksheet(worksheet) else {
            return;
        };
        if self.deviation != Some(Deviation::FiltersAccumulate) {
            self.steps[index].explicit_clear = Some(true);
        }
        for (_, f) in self.sourced_by(&sheet.id) {
            let Some(f) = f else { continue };
            if self.deviation != Some(Deviation::FiltersAccumulate) {
                for write in &f.writes {
                    if self.is_released(&f.id, write) {
                        self.steps[index]
                            .leave_released
                            .insert(write.input.as_str());
                    }
                }
            }
            self.released.retain(|(action, _)| **action != f.id);
        }
    }
}
