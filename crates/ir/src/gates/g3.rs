//! Gate G3 for parameters: G1 after an interaction, on what the app actually sent.
//!
//! For each captured scenario the gate opens each dashboard of the built app, sets the scenario's
//! inputs through the app's own state functions (the state probe, `__rfmState`) and reads, per
//! sheet, the query texts it issued and the results it drew. A sheet whose module reads a changed
//! input must issue the planner's query for the scenario's state, and draw its result, whose rows
//! must be Tableau's by G1's rules (live mode; in fixture mode the app is answered with Tableau's
//! rows for exactly that text); a state its module leaves unserved must show as unserved and issue
//! nothing. A sheet whose module reads no changed input must issue nothing.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AppNotEvaluable, DataMode, Evidence, GateOutcome};
use crate::oracle::FailureReason;

/// The report of gate G3 for one generated app, in one data mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G3Report {
    /// The app's package name.
    pub app: String,
    /// Where the app's results came from.
    pub mode: DataMode,
    /// Fail when any sheet fails in any scenario; pass when every sheet checked passes; not
    /// evaluable when nothing was checked.
    pub outcome: GateOutcome,
    /// Why nothing was checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Each scenario on each dashboard, in the capture's order.
    #[serde(default)]
    pub scenarios: Vec<G3Scenario>,
    /// The scenarios whose steps leave every input at its saved state (a filter set and then
    /// cleared, say): there is no interaction to drive, and the saved state is G1's and G4's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at_saved_state: Vec<String>,
    /// The captured scenarios that are not scenarios: a step that the Embedding API refused
    /// (`apiError`) or that matched no mark (`noMatch`), as the capture records it. A scenario is
    /// a user action Tableau accepted and whose resulting state was read; these are neither, so
    /// they are never judged, and are counted here with their cause rather than dropped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_scenarios: Vec<G3NotScenario>,
}

/// A captured scenario that is not a scenario (see [`G3Report::not_scenarios`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G3NotScenario {
    /// The scenario's id in the capture.
    pub scenario: String,
    /// The capture's reason: `apiError` or `noMatch`.
    pub cause: FailureReason,
    /// The step that failed, from 0.
    pub step: u32,
    /// What Tableau or the harness said.
    pub message: String,
}

impl G3Report {
    /// The failed checks: subject `<scenario>/<worksheet>` and check [`G3Check::as_str`] (or
    /// `scenario` with subject `<scenario>/<dashboard>` when the app could not be driven into the
    /// scenario), with a message. The smallest hook for a run's scorecard.
    pub fn failures(&self) -> impl Iterator<Item = (String, &'static str, String)> + '_ {
        self.scenarios.iter().flat_map(|s| {
            let failed = s.outcome == GateOutcome::Fail;
            let applied = s.failure.as_ref().filter(|_| failed).map(|failure| {
                (
                    format!("{}/{}", s.scenario, s.dashboard),
                    "scenario",
                    failure.clone(),
                )
            });
            applied
                .into_iter()
                .chain(s.sheets.iter().flat_map(move |sheet| {
                    sheet.findings.iter().map(move |f| {
                        (
                            format!("{}/{}", s.scenario, sheet.worksheet),
                            f.check.as_str(),
                            f.message.clone(),
                        )
                    })
                }))
        })
    }
}

/// One scenario on one dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G3Scenario {
    /// The scenario's id in the capture.
    pub scenario: String,
    /// The dashboard.
    pub dashboard: String,
    /// The inputs the scenario sets to a value other than the saved one, by id.
    pub changed: Vec<String>,
    /// The selections the harness made by clicking marks on their charts, in order, so that the
    /// app's own actions set the inputs they write. Empty when the store set every input.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clicked: Vec<G3Clicked>,
    /// The scenario's outcome on this dashboard.
    pub outcome: GateOutcome,
    /// Why the app could not be driven into the scenario (a failure), or why the scenario's state
    /// is not known (not evaluable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// How long the app took to answer the scenario, in milliseconds: summed over the waits after
    /// its inputs were set and after each click, each from its start to the last query event the
    /// page logged before it was quiet (the quiet period the gate then waits is not counted). A
    /// measurement, not part of the outcome; absent when the scenario was not driven to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle_ms: Option<u64>,
    /// Each sheet of the dashboard.
    #[serde(default)]
    pub sheets: Vec<G3Sheet>,
}

/// A selection gate G3 made by clicking marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G3Clicked {
    /// The worksheet whose marks were clicked.
    pub worksheet: String,
    /// How many marks were clicked (Shift held for each after the first).
    pub marks: usize,
}

/// One sheet in one scenario.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G3Sheet {
    /// The worksheet's name.
    pub worksheet: String,
    /// The sheet's query module.
    pub query: String,
    /// Whether its module reads an input the scenario changes.
    pub affected: bool,
    /// What it must do.
    pub expected: G3Expected,
    /// The sheet's outcome.
    pub outcome: GateOutcome,
    /// The texts it issued after the change, in order (an unaffected sheet's, which must be none,
    /// included).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issued: Vec<String>,
    /// Whether the rows it drew are Tableau's by G1's rules (live mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<GateOutcome>,
    /// Why G1 could not judge the rows (when [`Self::values`] is `notEvaluable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values_reason: Option<String>,
    /// The strength of G1's pass on the rows (when [`Self::values`] is `pass`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values_evidence: Option<Evidence>,
    /// Whether the chart keeps the same marks undimmed as Tableau.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<GateOutcome>,
    /// Why the highlighting could not be judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight_reason: Option<String>,
    /// How many marks Tableau lists as highlighted on the chart and draws in no pane, for a null
    /// on a continuous axis: counted apart and left out of the comparison, which is of drawn
    /// marks only. Absent when there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight_null_axis: Option<u32>,
    /// What failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<G3Finding>,
}

/// What a sheet must do after the change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum G3Expected {
    /// Issue this text (the planner's query in the scenario's state) and draw its result.
    Query {
        /// The text.
        text: String,
    },
    /// Show an empty result without issuing a query.
    Empty,
    /// Show that the state is unserved and issue nothing.
    Unserved {
        /// The constructs serving it needs.
        constructs: Vec<String>,
    },
    /// Issue nothing: its module reads no changed input.
    Silent,
    /// Not checked: the sheet is a placeholder and issues no query.
    NotRun {
        /// Why.
        reason: String,
    },
}

/// One failed check of a sheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G3Finding {
    /// The check.
    pub check: G3Check,
    /// What happened, for humans.
    pub message: String,
}

/// The checks of gate G3 on a sheet.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum G3Check {
    /// An affected sheet issued no text, or a text other than the planner's (the first difference
    /// is named).
    Text,
    /// An affected sheet issued the planner's text but did not draw its result (the query failed,
    /// or the result was never drawn).
    Drawn,
    /// An affected sheet issued the planner's text and the query refused in this state: one of
    /// the text's guards (`ERROR(…)`) fired, as G1 fails it, with the guard's message. Unlike
    /// [`Self::Drawn`] it is not a defect of the app, and a named person may accept it.
    Refused,
    /// The rows drawn are not Tableau's by G1's rules.
    Values,
    /// A sheet whose module reads no changed input issued a query.
    Silent,
    /// An unserved state did not show as unserved, or issued a query.
    Unserved,
    /// The chart's highlighting is not Tableau's.
    Highlight,
}

impl G3Check {
    /// The check's name, as in a failed check and an accepted deviation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Drawn => "drawn",
            Self::Refused => "refused",
            Self::Values => "values",
            Self::Silent => "silent",
            Self::Unserved => "unserved",
            Self::Highlight => "highlight",
        }
    }
}
