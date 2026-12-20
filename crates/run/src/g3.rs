//! G3 in live mode: what the app drew after a captured interaction, judged with G1. The runner
//! keeps each result by text ([`ModelRunner::recording`]); for the text the app sent, the
//! worksheet's saved query plan takes the result columns of the variant that serves the
//! scenario's state, and G1 compares the result with Tableau's rows for the scenario.
//!
//! `rayfin-migrate assemble --live-model` judges the same way with its own recorder
//! (`crates/cli/src/g3.rs`).

use rfm_ir::oracle::OracleCapture;
use rfm_ir::plan::{DataPlan, QueryVariant};
use rfm_plan::template::State;
use rfm_validate::gates::g1::{self, G1Options};
use rfm_validate::gates::g3::Judged;

use crate::runner::ModelRunner;

/// G1 on what the app drew in live mode: `(scenario, worksheet, text)` → outcome and message.
pub fn values_judge<'a>(
    plan: &'a DataPlan,
    states: &'a [(String, Result<State, String>)],
    capture: &'a OracleCapture,
    runner: &'a ModelRunner,
) -> impl Fn(&str, &str, &str) -> Judged + Sync + 'a {
    move |scenario, worksheet, text| {
        judge(plan, states, capture, runner, scenario, worksheet, text)
            .unwrap_or_else(|reason| Judged::not_evaluable(&reason))
    }
}

fn judge(
    plan: &DataPlan,
    states: &[(String, Result<State, String>)],
    capture: &OracleCapture,
    runner: &ModelRunner,
    scenario: &str,
    worksheet: &str,
    text: &str,
) -> Result<Judged, String> {
    let w = plan
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .ok_or("the data plan has no such worksheet")?;
    let (Some(query), Some(module)) = (&w.query, &w.module) else {
        return Err("the data plan has no query module for the worksheet".to_owned());
    };
    let state = states
        .iter()
        .find(|(s, _)| s == scenario)
        .and_then(|(_, s)| s.as_ref().ok())
        .ok_or("the scenario's state is not known")?;
    let Some(QueryVariant::Served { result, .. }) = rfm_plan::template::select(module, state)
    else {
        return Err("no served variant applies to the state".to_owned());
    };
    let mut query = query.clone();
    query.result.clone_from(result);
    let dax = runner
        .result(text)
        .ok_or("the endpoint did not run the text")??;
    if dax.at_row_limit {
        return Err("the result reached the service's row limit".to_owned());
    }
    let candidate = rfm_pipeline::candidate(&query, &dax).map_err(|e| e.to_string())?;
    let report = g1::evaluate(
        capture,
        scenario,
        worksheet,
        Some(&candidate),
        &G1Options::default(),
    );
    Ok(Judged::of(&report))
}
