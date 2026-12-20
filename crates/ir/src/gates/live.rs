//! Live mode of the gates on a generated app: the app's fixture build, opened with `?data=live`,
//! sends each query to a validation endpoint that the gate harness serves and that runs it on the
//! deployed semantic model. G4a and G4b then judge what the app drew from live data, and
//! [`LiveDataReport`] says, per query and field, whether the live result carries Tableau's values
//! in the column the app's query module reads them from.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AppNotEvaluable, GateOutcome};

/// Where the rendered app's query results came from.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DataMode {
    /// The rows Tableau showed, recorded as the app's fixtures.
    Fixture,
    /// The generated DAX run on the deployed model through the gate harness's validation endpoint.
    Live,
}

impl DataMode {
    /// The mode as serialized.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fixture => "fixture",
            Self::Live => "live",
        }
    }
}

/// The live-data check of every query of a generated app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveDataReport {
    /// The app's package name.
    pub app: String,
    /// Pass when every query passes; fail when any fails; otherwise not evaluable.
    pub outcome: GateOutcome,
    /// Why nothing could be evaluated; present exactly when the outcome is not evaluable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// The queries, in the assembly input's order.
    pub queries: Vec<LiveQuery>,
    /// Every call the app made to the validation endpoint, in the order they were answered,
    /// then those still unanswered when the calls were read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<LiveCallRecord>,
}

/// One call the app made to the validation endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveCallRecord {
    /// The query module's name.
    pub query: String,
    /// How the call ended.
    pub status: LiveCallStatus,
    /// Seconds the model took (so far, when unanswered), to a tenth.
    pub seconds: f64,
    /// Why the call has no result: the model's error as the endpoint answered it (HTTP 502), the
    /// throttling, or how long it had waited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// How a call to the validation endpoint ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LiveCallStatus {
    /// The model answered with a result.
    Answered,
    /// The model answered with an error.
    Failed,
    /// The model refused the call for the caller's request rate until retrying ran out.
    Throttled,
    /// No answer had come when the calls were read.
    Unanswered,
}

/// One query as the app sent it to the validation endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveQuery {
    /// The query module's name.
    pub query: String,
    /// Pass when the query ran and every field's values equal Tableau's.
    pub outcome: GateOutcome,
    /// Why the query could not be checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Why the query failed to run, as the endpoint reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Rows the model returned.
    pub rows: u64,
    /// Rows Tableau showed.
    pub expected_rows: u64,
    /// One entry per field of the query module.
    pub fields: Vec<LiveField>,
}

/// One field of a query module against the live result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveField {
    /// The field's key in the query module.
    pub field: String,
    /// The result column the module reads it from.
    pub column: String,
    /// Pass when the column exists and its values, as a multiset, equal Tableau's values of the
    /// field; not evaluable when Tableau's rows do not carry the field.
    pub outcome: GateOutcome,
    /// What differs, for humans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
