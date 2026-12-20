//! Conformance in the app gates: the generated app's own query modules, as they are on disk, run
//! through the library's renderer in every state the planner checks its modules under
//! (`conformance.json`), each compared with the plan's module for that state.
//!
//! A module that differs from what the assembler writes was changed by hand. It is still run and
//! a difference in it still fails the check, as a chart changed by hand fails G4a: the report
//! marks it [`ModuleConformance::changed_by_hand`], so that the difference is read as the
//! developer's deliberate change, to accept as a deviation, rather than a defect of the tool.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AppNotEvaluable, GateOutcome};
use crate::plan::InputValue;

/// The check name of a module's conformance, for a failed check and an accepted deviation; the
/// subject is the query's name.
pub const MODULE_CONFORMANCE_CHECK: &str = "conformance";

/// Conformance of every query module of a generated app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModuleConformanceReport {
    /// Pass when every module checked answers as the plan's module in every state; fail when one
    /// differs or cannot be run; not evaluable when nothing could be checked.
    pub outcome: GateOutcome,
    /// The states of the modules checked.
    pub states: usize,
    /// Of which the app's module answers as the plan's.
    pub agree: usize,
    /// The states of the modules not checked ([`ModuleConformance::not_run`]).
    pub not_run: usize,
    /// The states left out of every module ([`ModuleConformance::left_out`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left_out: usize,
    /// Why nothing was checked, when the outcome is not evaluable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Each module, by query name.
    #[serde(default)]
    pub modules: Vec<ModuleConformance>,
}

impl ModuleConformanceReport {
    /// The outcome of a report whose modules are known.
    #[must_use]
    pub fn outcome_of(states: usize, agree: usize, modules: &[ModuleConformance]) -> GateOutcome {
        if modules.iter().any(|m| m.failure.is_some()) || agree < states {
            GateOutcome::Fail
        } else if states == 0 {
            GateOutcome::NotEvaluable
        } else {
            GateOutcome::Pass
        }
    }

    /// The modules that fail: the subject (the query's name) and a message for each, under the
    /// check [`MODULE_CONFORMANCE_CHECK`].
    pub fn failures(&self) -> impl Iterator<Item = (&str, String)> {
        self.modules.iter().filter_map(|m| {
            let by_hand = if m.changed_by_hand {
                " (changed by hand)"
            } else {
                ""
            };
            if let Some(failure) = &m.failure {
                return Some((m.query.as_str(), format!("{failure}{by_hand}")));
            }
            let first = m.differences.first()?;
            Some((
                m.query.as_str(),
                format!(
                    "{} of {} states differ from the plan's module{by_hand}, the first `{}`",
                    m.states - m.agree,
                    m.states,
                    first.label
                ),
            ))
        })
    }
}

/// One query module of the app, or one fused query or request module: a fused module is checked
/// by its query and the members it answers in each state (`fused` in `conformance.json`), a
/// request by its text and the statements it issues (`requests`); where a fused module is
/// unfused, or a request issues nothing, its answer is [`ModuleAnswer::Unserved`] with no
/// construct.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModuleConformance {
    /// The module's name (its file under `queries/`): a query's, a fused query's or a request's.
    pub query: String,
    /// The worksheet; for a fused query or a request, its dashboard.
    pub worksheet: String,
    /// The module's file, relative to the app: `packages/frontend/src/queries/<name>.ts`, or
    /// `<name>.dax` there for a query that reads no input.
    pub file: String,
    /// The file differs from what the assembler writes for the app's input.
    pub changed_by_hand: bool,
    /// The states the planner checks the worksheet's module under.
    pub states: usize,
    /// Of which the app's module answers as the plan's.
    pub agree: usize,
    /// The states where it does not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<StateDifference>,
    /// Why the module could not be run at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Why the module is not checked: the app has no sheet for the worksheet (hidden, shown only
    /// in a tooltip) or its sheet is a placeholder; either issues no query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_run: Option<String>,
    /// The planner's states for the worksheet that are not in `conformance.json` (past the
    /// planner's bounds, its `excess`), and why (not among [`ModuleConformance::states`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out: Option<LeftOut>,
}

/// States of a module left out of the check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    /// How many.
    pub states: usize,
    /// Why, in the planner's words (`rfm_plan::template::ExcessStates::reason`; several joined
    /// by `; `).
    pub reason: String,
}

const fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A state where the app's module and the plan's answer differently.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StateDifference {
    /// The state's label in `conformance.json`.
    pub label: String,
    /// The state: a value per input id (a literal, or a filter input's predicate).
    pub state: BTreeMap<String, InputValue>,
    /// The plan's module's answer.
    pub expected: ModuleAnswer,
    /// The app's module's answer.
    pub got: ModuleAnswer,
    /// For two texts, the offset of the first character that differs, in UTF-16 code units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
}

/// What a module gives for a state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ModuleAnswer {
    /// A query text.
    Query {
        /// The text.
        text: String,
    },
    /// An answered state with no rows and no query text.
    Empty,
    /// The state is unserved.
    Unserved {
        /// The module's check that left it unserved (`module:<case>`); the plan's side has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<String>,
        /// The constructs that serving it needs.
        constructs: Vec<String>,
    },
    /// The module threw, or the plan has no answer.
    Error {
        /// What went wrong.
        message: String,
    },
}
