//! Charts with a query and charts from captured rows alone, counted apart.
//!
//! The picture gates (G4a, G4b, G4c) judge both kinds alike on fixtures, and the finished app shows
//! a notice in place of each chart of the second kind. So a report that prints their counts prints
//! these lines beside them. Nothing here moves an outcome.

use std::collections::BTreeMap;

use rfm_ir::gates::{GateId, RunScorecard, WorksheetScore};
use serde::Serialize;

use crate::fixture::{gate_name, outcome_word};

/// The app's query for the chart is written: the finished app asks the model for its rows.
pub const WITH_QUERY: &str = "with a query";
/// The query is not written: a run on fixtures draws the chart from the captured rows, when the
/// capture holds them, and the finished app shows a notice in its place.
pub const CAPTURED_ROWS_ALONE: &str = "from captured rows alone";
/// The scorecard does not hold what tells the two apart, or not the chart's places.
pub const NOT_SAID: &str = "of a kind not said";

/// What a worksheet's chart is drawn from; `None` when the app draws none (a placeholder, or a
/// worksheet that is not in the app). `dax` says whether the app's query is written; `module` is
/// the plan's and does not.
#[must_use]
pub fn kind(w: &WorksheetScore) -> Option<&'static str> {
    w.component.as_ref()?;
    match (w.layer.as_deref(), &w.tooltips) {
        (Some("placeholder"), _) => None,
        (Some(_), Some(_)) if w.dax => Some(WITH_QUERY),
        (Some(_), Some(_)) => Some(CAPTURED_ROWS_ALONE),
        _ => Some(NOT_SAID),
    }
}

/// The charts of one scorecard or of a batch's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Charts {
    /// Per kind, the charts by G4a's outcome on fixtures.
    pub kinds: BTreeMap<&'static str, BTreeMap<String, usize>>,
    /// Per picture gate (`g4c/fixture`), the failed checks in the places of charts from captured
    /// rows alone. A legend has a place of its own and is not counted.
    pub failed: BTreeMap<String, usize>,
}

impl Charts {
    /// Adds a scorecard's charts.
    pub fn add(&mut self, card: &RunScorecard) {
        for w in &card.worksheets {
            let Some(kind) = kind(w) else { continue };
            let outcome = outcome_word(w.g4a_fixture).to_owned();
            let outcomes = self.kinds.entry(kind).or_default();
            *outcomes.entry(outcome).or_default() += 1;
            if kind != CAPTURED_ROWS_ALONE {
                continue;
            }
            for c in &card.failed_checks {
                let in_its_place = match c.gate {
                    GateId::G4a => c.subject == w.worksheet,
                    GateId::G4b | GateId::G4c => {
                        w.tooltips.iter().any(|t| t.zones.contains(&c.subject))
                    }
                    _ => false,
                };
                if in_its_place {
                    *self.failed.entry(gate_name(c.gate, c.mode)).or_default() += 1;
                }
            }
        }
    }

    /// One line per kind; none at all when no chart was counted.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for kind in [WITH_QUERY, CAPTURED_ROWS_ALONE, NOT_SAID] {
            let Some(outcomes) = self.kinds.get(kind) else {
                if kind != NOT_SAID && !self.kinds.is_empty() {
                    lines.push(format!("charts {kind}: 0"));
                }
                continue;
            };
            let n: usize = outcomes.values().sum();
            let outcomes = counts(outcomes.iter().rev());
            let mut line = format!("charts {kind}: {n} (G4a on fixtures: {outcomes})");
            if kind == CAPTURED_ROWS_ALONE {
                line += "; failed checks in their places: ";
                line += &counts(self.failed.iter());
                line += "; the finished app shows a notice in place of each";
            }
            lines.push(line);
        }
        lines
    }
}

fn counts<'a>(of: impl Iterator<Item = (&'a String, &'a usize)>) -> String {
    let said: Vec<String> = of.map(|(word, n)| format!("{word} {n}")).collect();
    if said.is_empty() {
        return "none".to_owned();
    }
    said.join(", ")
}
