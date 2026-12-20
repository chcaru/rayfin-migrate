//! Opening values: a parameter Tableau opens on a field's value when the workbook opens
//! (`default-value-field`) is planned with an opening query ([`rfm_ir::plan::OpeningQuery`]),
//! which the app runs when it loads.
//!
//! The run plans every state with each such parameter at the value Tableau reports it opened
//! on ([`crate::scenario::open_parameters`]), then runs each opening query against the model
//! and compares its one value with Tableau's. A parameter whose opening query gives no row,
//! more than one, a null, or a value that is not Tableau's would open the app on another value
//! than Tableau's: every worksheet that reads it fails G1 in each state where it still opens on
//! its field ([`SheetFailure::OpeningValue`]), whatever its own rows. A state in which a step
//! sets the parameter is not affected: the step's value wins over the opening value.

use rfm_ir::NodeId;
use rfm_ir::gates::{Cell, GateOutcome};
use rfm_ir::plan::{OpeningQuery, PlanInput, QueryPlan};
use serde::Serialize;

use super::{Planned, QueryTimings, Run, SheetFailure};
use crate::candidate;
use crate::scenario::Opened;
use rfm_fabric::dax::{DaxValue, ExecuteQueriesTransport};

/// One parameter's opening value.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct OpeningScore {
    /// The parameter's caption (or, without one, its name).
    pub parameter: String,
    /// The value in the saved document, as a Tableau literal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<String>,
    /// The value Tableau reports the workbook opened on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tableau: Option<Cell>,
    /// The same, as Tableau shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tableau_formatted: Option<String>,
    /// The value the model's opening query returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Cell>,
    /// The opening query's timings: the query the app runs once when it loads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryTimings>,
    /// Pass when the model's value is Tableau's.
    pub outcome: GateOutcome,
    /// Why it failed, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The parameter's field.
    #[serde(skip)]
    pub(super) field: NodeId,
}

impl OpeningScore {
    /// Whether the model opens the parameter on Tableau's value.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.outcome == GateOutcome::Pass
    }
}

/// The opening query of `parameter` in `plan`, when it has one.
fn opening_of<'p>(
    plan: &'p rfm_ir::plan::DataPlan,
    parameter: &NodeId,
) -> Option<&'p OpeningQuery> {
    plan.inputs.iter().find_map(|input| match input {
        PlanInput::Parameter {
            parameter: p,
            opening: Some(opening),
            ..
        } if *p == *parameter => Some(&**opening),
        _ => None,
    })
}

/// The one value of an opening query's result, in the column `column`.
///
/// # Errors
///
/// Why the result does not give one value that is not null: no row, more than one, a null, or
/// no such column.
pub fn opening_value(
    query: &QueryPlan,
    column: &str,
    names: &[&str],
    rows: &[Vec<DaxValue>],
) -> Result<Cell, String> {
    if rows.len() != 1 {
        return Err(format!(
            "the opening query returned {} rows, not one",
            rows.len()
        ));
    }
    let candidate = candidate::candidate_from(query, names, rows).map_err(|e| e.to_string())?;
    let index = candidate
        .table
        .columns
        .iter()
        .position(|c| c.name == column)
        .ok_or_else(|| format!("the opening query has no column `{column}`"))?;
    let cell = candidate
        .table
        .rows
        .first()
        .and_then(|row| row.get(index))
        .cloned()
        .ok_or_else(|| "the opening query's row has no value".to_owned())?;
    if cell.is_null() {
        return Err("the opening query returned a blank".to_owned());
    }
    Ok(cell)
}

/// Whether two values are the same value of a parameter: equal, or the same number as an
/// integer and a real, or the same day as a date and a date-time at midnight.
#[must_use]
pub fn same_value(a: &Cell, b: &Cell) -> bool {
    let day = |c: &Cell| match c {
        Cell::Date { date } => Some(date.clone()),
        Cell::DateTime { date_time } => {
            let (date, time) = date_time.split_once('T')?;
            time.trim_start_matches("00:00:00")
                .trim_start_matches('.')
                .chars()
                .all(|c| c == '0')
                .then(|| date.to_owned())
        }
        _ => None,
    };
    let number = |c: &Cell| match c {
        #[allow(clippy::cast_precision_loss)]
        Cell::Integer(i) => Some(*i as f64),
        Cell::Real(r) => Some(*r),
        _ => None,
    };
    if a == b {
        return true;
    }
    if let (Some(x), Some(y)) = (number(a), number(b)) {
        return x == y;
    }
    matches!((day(a), day(b)), (Some(x), Some(y)) if x == y)
}

/// Fails, in `score`, every planned worksheet of `planned` that reads a parameter whose opening
/// failed and that still opens on its field in the state (its input has an opening query).
/// Returns whether one was failed.
pub(super) fn fail_readers(
    planned: &Planned,
    worksheets: &mut [super::SheetScore],
    openings: &[OpeningScore],
) -> bool {
    let mut failed = false;
    for opening in openings.iter().filter(|o| !o.passed()) {
        if opening_of(&planned.plan, &opening.field).is_none() {
            continue;
        }
        let message = format!(
            "the parameter `{}` does not open on Tableau's value: {}",
            opening.parameter,
            opening.error.as_deref().unwrap_or("")
        );
        for sheet in planned
            .plan
            .worksheets
            .iter()
            .filter(|w| w.query.is_some())
            .filter(|w| w.parameters.iter().any(|p| p.parameter == opening.field))
        {
            for score in worksheets.iter_mut().filter(|s| s.name == sheet.name) {
                if score.failure.is_none() {
                    score.fail(SheetFailure::OpeningValue {
                        parameter: opening.parameter.clone(),
                        message: message.clone(),
                    });
                    failed = true;
                }
            }
        }
    }
    failed
}

impl Run<'_> {
    /// Runs the opening query of every parameter in `opened` that one of `planned` has, and
    /// compares its value with Tableau's opening value.
    pub(super) fn query_openings(
        &mut self,
        transport: &ExecuteQueriesTransport,
        planned: &[Planned],
        opened: &[Opened],
    ) -> Vec<OpeningScore> {
        let mut scores = Vec::new();
        for entry in opened {
            let Some((planned, opening)) = planned
                .iter()
                .find_map(|p| opening_of(&p.plan, &entry.parameter).map(|o| (p, o)))
            else {
                continue;
            };
            let tableau = entry.tableau.as_ref().map(|v| Cell::from(&v.value));
            let mut score = OpeningScore {
                parameter: entry.name.clone(),
                saved: entry.saved.clone(),
                tableau: tableau.clone(),
                tableau_formatted: entry.tableau.as_ref().map(|v| v.formatted.clone()),
                model: None,
                query: None,
                outcome: GateOutcome::Fail,
                error: entry.error.clone(),
                field: entry.parameter.clone(),
            };
            let result = candidate::dax_query(&opening.plan, self.options.deviation)
                .map_err(|e| e.to_string())
                .and_then(|dax| {
                    let label = format!("opening of {}", entry.name);
                    self.run_query(transport, planned, &dax, &label).map_err(
                        |failure| match failure {
                            super::QueryFailure::Error(error) => error,
                            super::QueryFailure::TimedOut(failure) => failure.message(),
                        },
                    )
                });
            match result {
                Ok((result, timings)) => {
                    score.query = Some(timings);
                    let names: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
                    match opening_value(&opening.plan, &opening.column, &names, &result.rows) {
                        Ok(value) => {
                            let agrees = tableau.as_ref().is_some_and(|t| same_value(&value, t));
                            if score.error.is_none() && !agrees {
                                score.error = Some(format!(
                                    "the model opens it on {value:?}, and Tableau on {}",
                                    score.tableau_formatted.as_deref().unwrap_or("no value")
                                ));
                            }
                            if score.error.is_none() {
                                score.outcome = GateOutcome::Pass;
                            }
                            score.model = Some(value);
                        }
                        Err(error) => {
                            score.error.get_or_insert(error);
                        }
                    }
                }
                Err(error) => {
                    score.error.get_or_insert(error);
                }
            }
            if let Some(error) = &score.error {
                self.say(&format!("opening of {}: {error}", entry.name));
            }
            scores.push(score);
        }
        scores
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_is_the_same_value_as_a_date_time_at_midnight_only() {
        assert!(same_value(
            &Cell::date("2021-12-01"),
            &Cell::date_time("2021-12-01T00:00:00")
        ));
        assert!(same_value(
            &Cell::date_time("2021-12-01T00:00:00.000"),
            &Cell::date("2021-12-01")
        ));
        assert!(!same_value(
            &Cell::date("2021-12-01"),
            &Cell::date_time("2021-12-01T00:00:01")
        ));
        assert!(!same_value(
            &Cell::date("2021-12-01"),
            &Cell::date("2021-09-01")
        ));
        assert!(same_value(&Cell::Integer(3), &Cell::Real(3.0)));
        assert!(!same_value(&Cell::text("3"), &Cell::Integer(3)));
    }
}
