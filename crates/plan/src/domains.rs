//! The filter controls' domain modules checked against the planner, state by state.
//!
//! Each control's domain module ([`rfm_ir::plan::ControlPlan::module`]) is rendered in every
//! state its worksheet's module is checked in ([`template::bounded_states`]), its own input's
//! states among them, and compared with the domain query the planner plans in that state. A
//! module that agrees in every state, its own input's included, reads its own input nowhere.

use rfm_ir::NodeId;
use rfm_ir::plan::{DataPlan, QueryModule};
use rfm_ir::semantic::SemanticModel;
use serde::Serialize;

use crate::dax;
use crate::names::NameMap;
use crate::planner::{Experiments, PlanOptions, plan_under};
use crate::template::{self, Rendering, State, StateBounds};

/// One state of a control's domain module checked against the planner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainCase {
    /// The worksheet.
    pub worksheet: NodeId,
    /// The control's filter.
    pub filter: NodeId,
    /// What the state is ([`template::conformance_states`]).
    pub label: String,
    /// The state.
    pub state: State,
    /// The planner's domain query in this state; `None` when it has none there (the worksheet
    /// or the domain is blocked).
    pub query: Option<String>,
    /// The module's query for the state; `None` when it has none.
    pub rendered: Option<String>,
    /// An empty variant answered the state without a request.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub empty: bool,
    /// The constructs the module names for the state when it leaves it unserved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unserved: Option<Vec<String>>,
    /// Why the module has neither a query nor an unserved variant for the state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The module is one fixed query that reads no input (a database domain).
    pub fixed: bool,
}

impl DomainCase {
    /// Whether the module agrees with the planner: the same text; or a fixed query where the
    /// planner has none (a database domain does not depend on the worksheet's state); or no
    /// text from the module, the planner having none either or the module leaving the state
    /// unserved for a reason of the module's own (as [`template::ConformanceCase::agrees`]:
    /// `parameter:variants`, `nameCollision`, `filterSize`, a null in a selected mark), or
    /// because the domain depends on the control's own input (`filterControl:ownInput`).
    #[must_use]
    pub fn agrees(&self) -> bool {
        if self.empty {
            return self.query.is_none() && self.problem.is_none();
        }
        match (&self.rendered, &self.unserved) {
            (Some(text), None) => {
                self.query.as_ref() == Some(text) || (self.query.is_none() && self.fixed)
            }
            (None, Some(constructs)) => {
                let module_level = |c: &String| {
                    matches!(
                        c.as_str(),
                        "parameter:variants"
                            | "nameCollision"
                            | template::FILTER_SIZE
                            | "actionFilter"
                            | "filterControl:ownInput"
                    ) || c.starts_with(template::UNSERVED_ACTION_FAMILY)
                };
                self.query.is_none() || constructs.iter().all(module_level)
            }
            _ => false,
        }
    }
}

/// Every control's domain module of `plan` checked in each state its worksheet's module is
/// checked in (bounded as [`template::conformance`]).
#[must_use]
pub fn conformance(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
) -> Vec<DomainCase> {
    let (options, experiments) = rules;
    let (modules, _) = template::bounded_states(plan, &[], StateBounds::default());
    let mut out = Vec::new();
    for (sheet, _, states) in modules {
        let controls: Vec<(&NodeId, &QueryModule)> = sheet
            .controls
            .iter()
            .filter_map(|c| c.module.as_ref().map(|m| (&c.filter, m)))
            .collect();
        if controls.is_empty() {
            continue;
        }
        for (label, state) in states {
            let renderings: Vec<Result<Rendering, _>> = controls
                .iter()
                .map(|(_, module)| template::render(&plan.inputs, module, &state))
                .collect();
            // Past the size limit in every control the planner is not asked (see
            // `template::conformance`).
            let past_limit = renderings.iter().all(|r| {
                matches!(r, Ok(Rendering::Unserved(c)) if c.iter().all(|c| c == template::FILTER_SIZE))
            });
            let planned = (!past_limit)
                .then(|| template::in_state(model, options, &state).ok())
                .flatten()
                .and_then(|(m, o)| plan_under(&m, names, &o, experiments, plan, &sheet.worksheet));
            for ((filter, module), rendering) in controls.iter().zip(renderings) {
                let query = planned
                    .as_ref()
                    .filter(|p| p.query.is_some())
                    .and_then(|p| p.controls.iter().find(|c| &c.filter == *filter))
                    .and_then(|c| c.query.as_ref())
                    .and_then(|q| dax::query_with(&q.plan, options.deviation).ok());
                let (rendered, unserved, problem, empty) = match rendering {
                    Ok(Rendering::Query(text)) => (Some(text), None, None, false),
                    Ok(Rendering::Empty) => (None, None, None, true),
                    Ok(Rendering::Unserved(constructs)) => (None, Some(constructs), None, false),
                    Err(e) => (None, None, Some(e.to_string()), false),
                };
                out.push(DomainCase {
                    worksheet: sheet.worksheet.clone(),
                    filter: (*filter).clone(),
                    label: label.clone(),
                    state: state.clone(),
                    query,
                    rendered,
                    empty,
                    unserved,
                    problem,
                    fixed: module.inputs.is_empty() && module.variants.len() == 1,
                });
            }
        }
    }
    out
}
