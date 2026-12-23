//! The validation endpoint's query runner: the generated DAX run on the deployed model with the
//! tool's own client (`executeQueries`).

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use rfm_fabric::dax::{
    DaxError, DaxQuery, DaxResult, DaxTransport as _, DaxValue, ExecuteQueriesTransport,
};
use rfm_fabric::{PowerBiClient, Redactor};
use rfm_validate::gates::g4::{CallCost, LiveTable, QueryRunner, RunFailure};
use serde_json::Value;

/// Runs queries on one semantic model.
pub struct ModelRunner {
    transport: ExecuteQueriesTransport,
    redactor: Redactor,
    /// Every result by query text, when recording (G3 judges what the app drew with them).
    recorded: Option<Mutex<BTreeMap<String, Result<DaxResult, String>>>>,
}

impl ModelRunner {
    /// A runner for the model `dataset` in `workspace`.
    pub fn new(client: PowerBiClient, workspace: &str, dataset: &str) -> Self {
        let mut redactor = Redactor::new();
        redactor.add(workspace, "<workspace-id>");
        redactor.add(dataset, "<model-id>");
        Self {
            transport: ExecuteQueriesTransport::new(client, workspace, dataset),
            redactor,
            recorded: None,
        }
    }

    /// The runner, keeping every result by query text ([`ModelRunner::result`]).
    #[must_use]
    pub fn recording(mut self) -> Self {
        self.recorded = Some(Mutex::new(BTreeMap::new()));
        self
    }

    /// The last result of `text`, when this runner records and ran it.
    pub fn result(&self, text: &str) -> Option<Result<DaxResult, String>> {
        self.recorded
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(text)
            .cloned()
    }
}

impl QueryRunner for ModelRunner {
    fn run(&self, dax: &str) -> Result<LiveTable, String> {
        self.run_call(dax).map_err(|f| f.message)
    }

    fn run_call(&self, dax: &str) -> Result<LiveTable, RunFailure> {
        self.run_costed(dax).0
    }

    fn run_costed(&self, dax: &str) -> (Result<LiveTable, RunFailure>, CallCost) {
        let result = self.transport.execute(&DaxQuery::new(dax)).map_err(|e| {
            // The client retries a 429 until its retries or its time limit run out; a 429 that
            // comes back is the identity's request limit, not the query.
            let throttled = matches!(&e, DaxError::Service(s) if s.status() == Some(429));
            RunFailure {
                message: e.redacted(&self.redactor).to_string(),
                throttled,
            }
        });
        if let Some(recorded) = &self.recorded {
            recorded
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    dax.to_owned(),
                    match &result {
                        Ok(table) => Ok(table.clone()),
                        Err(failure) => Err(failure.message.clone()),
                    },
                );
        }
        let result = match result {
            Ok(result) => result,
            Err(failure) => {
                let cost = CallCost {
                    throttled: failure.throttled,
                    ..CallCost::default()
                };
                return (Err(failure), cost);
            }
        };
        let cost = CallCost {
            throttled: result.request.throttled(),
            retry_ms: result.request.retry_ms(),
            quota_wait_ms: result.request.quota_wait_ms,
        };
        if result.at_row_limit {
            return (
                Err(RunFailure {
                    message: "the result reached the service's row limit".to_owned(),
                    throttled: false,
                }),
                cost,
            );
        }
        let table = live_table(result);
        (Ok(table), cost)
    }
}

/// A result as the app reads it from the connector: numbers as numbers, dates as text. Every
/// runner that answers an app in a gate answers with this.
#[must_use]
pub fn live_table(result: DaxResult) -> LiveTable {
    LiveTable {
        columns: result.columns.into_iter().map(|c| c.name).collect(),
        rows: result
            .rows
            .into_iter()
            .map(|row| row.into_iter().map(json_value).collect())
            .collect(),
    }
}

/// A result value as the app reads it from the connector: numbers as numbers, dates as text.
pub(crate) fn json_value(value: DaxValue) -> Value {
    match value {
        DaxValue::Blank => Value::Null,
        DaxValue::Boolean(b) => Value::Bool(b),
        DaxValue::Int64(n) => Value::from(n),
        DaxValue::Double(x) => serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number),
        DaxValue::Decimal(text) => text
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or(Value::String(text), Value::Number),
        DaxValue::DateTime(text) | DaxValue::String(text) => Value::String(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_take_the_apps_json_shape() {
        assert_eq!(json_value(DaxValue::Blank), Value::Null);
        assert_eq!(
            json_value(DaxValue::Decimal("12.50".into())),
            serde_json::json!(12.5)
        );
        assert_eq!(
            json_value(DaxValue::DateTime("2024-01-01T00:00:00".into())),
            serde_json::json!("2024-01-01T00:00:00")
        );
        assert_eq!(json_value(DaxValue::Int64(3)), serde_json::json!(3));
    }
}
