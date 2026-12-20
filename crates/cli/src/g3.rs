//! Gate G3 in `assemble`: the app driven into each captured scenario through its own state
//! ([`rfm_validate::gates::g3`]). Fixture mode runs whenever there are a data plan and a capture;
//! live mode (`--live-model`) runs the app's queries on a deployed model through the validation
//! endpoint, keeps each result by text, and judges what the app drew with G1, the worksheet's
//! saved query plan taking the result columns of the variant that serves the scenario's state.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use anyhow::Context as _;
use rfm_fabric::dax::{DaxQuery, DaxResult, DaxTransport as _, ExecuteQueriesTransport};
use rfm_fabric::{FabricClient, HttpClient, PowerBiClient, Redactor, model};
use rfm_ir::oracle::OracleCapture;
use rfm_ir::plan::DataPlan;
use rfm_plan::template::State;
use rfm_validate::gates::g4::{LiveTable, QueryRunner};

/// Runs the app's queries on one semantic model and keeps every result by text.
pub(crate) struct Recorder {
    transport: ExecuteQueriesTransport,
    redactor: Redactor,
    results: Mutex<BTreeMap<String, Result<DaxResult, String>>>,
}

impl Recorder {
    /// A recorder on the model `model` (a name or an id) of the workspace (`--workspace`, or the
    /// environment's).
    pub(crate) fn connect(workspace: Option<&str>, model: &str) -> anyhow::Result<Self> {
        let workspace_id = crate::fabric::resolve_workspace(workspace)?;
        let mut redactor = crate::fabric::workspace_redactor(&workspace_id);
        let http = HttpClient::new(crate::fabric::token_provider()?);
        let model_id = if is_guid(model) {
            model.to_owned()
        } else {
            FabricClient::new(http.clone())
                .find_item(&workspace_id, model::SEMANTIC_MODEL, model)
                .map_err(|e| redactor.error(e))?
                .with_context(|| format!("there is no semantic model named `{model}`"))?
                .id
        };
        redactor.add(&model_id, "<model-id>");
        Ok(Self {
            transport: ExecuteQueriesTransport::new(
                PowerBiClient::new(http),
                &workspace_id,
                &model_id,
            ),
            redactor,
            results: Mutex::new(BTreeMap::new()),
        })
    }

    /// The result of `text`, when it was run.
    fn result(&self, text: &str) -> Option<Result<DaxResult, String>> {
        self.results
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(text)
            .cloned()
    }

    /// Milliseconds a trivial query takes: whether the capacity is throttled.
    pub(crate) fn floor(&self) -> Option<u128> {
        let started = std::time::Instant::now();
        self.transport
            .execute(&DaxQuery::new("EVALUATE {1}"))
            .ok()
            .map(|_| started.elapsed().as_millis())
    }
}

impl QueryRunner for Recorder {
    fn run(&self, dax: &str) -> Result<LiveTable, String> {
        let result = self
            .transport
            .execute(&DaxQuery::new(dax))
            .map_err(|e| e.redacted(&self.redactor).to_string())
            .and_then(|result| {
                if result.at_row_limit {
                    Err("the result reached the service's row limit".to_owned())
                } else {
                    Ok(result)
                }
            });
        self.results
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(dax.to_owned(), result.clone());
        // As `rfm_run::runner::ModelRunner` answers the app.
        Ok(rfm_run::runner::live_table(result?))
    }
}

fn is_guid(text: &str) -> bool {
    text.len() == 36
        && text.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// G1 on what the app drew in live mode, on the results the recorder kept: the pipeline's one
/// values judge ([`rfm_pipeline::candidate::values_judge`]).
pub(crate) fn values_judge<'a>(
    plan: &'a DataPlan,
    states: &'a [(String, Result<State, String>)],
    capture: &'a OracleCapture,
    recorder: &'a Recorder,
) -> impl Fn(&str, &str, &str) -> rfm_validate::gates::g3::Judged + Sync + 'a {
    rfm_pipeline::candidate::values_judge(plan, states, capture, |text| recorder.result(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_named_or_given_by_id() {
        assert!(is_guid("00000000-0000-0000-0000-000000000000"));
        assert!(!is_guid("rfm_slice_model_pp_kpi"));
    }
}
