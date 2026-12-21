//! Reports of the text, binding and layout checks for form pages.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gates::GateOutcome;

/// Outcomes counted separately from the reasons a check was not judged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormCounts {
    /// Checks made and passed.
    pub pass: usize,
    /// Checks made and failed.
    pub fail: usize,
    /// Checks not made for one of the recorded reasons.
    pub not_judged: usize,
    /// Counts for each named reason.
    pub reasons: BTreeMap<FormNotJudged, usize>,
}

/// Why a form, item or property was not judged.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum FormNotJudged {
    /// The engine could not read the entity or a dependency of this item.
    EngineEntityUnavailable,
    /// The source reader could not establish the observation.
    SourceReaderLimit,
    /// The reference records that the value is set by a finishing slot.
    ValueSlot,
    /// Only the data app input identifies a finishing slot for the value.
    InputValueSlot,
    /// The source uses a default datasheet size rather than a written size.
    DatasheetDefault,
    /// The datasheet has no records on which to measure a written height.
    NoRenderedRows,
    /// The reference records a hidden control with no rendered app element to inspect.
    HiddenControl,
    /// A stated sort term is missing from the recorded row values.
    OrderTermNotRecorded,
    /// A repeated record's native identity was not available.
    RecordIdentityUnavailable,
    /// More than one occurrence of an identity prevents a single match.
    RecordIdentityAmbiguous,
    /// An observed identity has no matching record in the rendered app.
    /// Reported only as a failure, never as a not-judged reason.
    RecordIdentityUnpaired,
}

/// Where the check or finding occurred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormCheckAt {
    /// The page or embedded form under test.
    pub page: String,
    /// The observed scenario's identifier.
    pub scenario: String,
    /// The control, if the check is not on the page itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// The recorded position, if the control is drawn once per record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<u32>,
}

/// One comparison with its independent reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormCheck {
    /// Item checked.
    pub at: FormCheckAt,
    /// Property checked.
    pub property: String,
    /// Whether the checked property agrees with the reference.
    pub outcome: GateOutcome,
    /// Independent observation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<Value>,
    /// Observation from the app or its binding input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed: Option<Value>,
    /// Named reason, only for a not-evaluable outcome.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_judged: Option<FormNotJudged>,
}

impl FormCounts {
    /// Count a set of comparisons; a not-evaluable result cannot increase the pass count.
    #[must_use]
    pub fn of(checks: &[FormCheck]) -> Self {
        let mut out = Self::default();
        for check in checks {
            match check.outcome {
                GateOutcome::Pass => out.pass += 1,
                GateOutcome::Fail => out.fail += 1,
                GateOutcome::NotEvaluable => match check.not_judged {
                    Some(reason) => {
                        *out.reasons.entry(reason).or_default() += 1;
                        out.not_judged += 1;
                    }
                    None => out.fail += 1,
                },
            }
        }
        out
    }
}

/// A difference that does not change the gate outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormFinding {
    /// Item where the difference was found.
    pub at: FormCheckAt,
    /// Reason the difference is reported separately.
    pub reason: FormFindingKind,
}

/// Machine-readable differences reported apart from pass and fail.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum FormFindingKind {
    /// Exactly the same rows are present, but in a different order.
    RowOrder,
    /// The source reported the record set writable but the app has no supported write route.
    UpdatabilityLoss,
    /// The app shows the text without the bound control's rich-text formatting.
    RichTextFormatting,
}

/// One read scenario's page requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormReadCost {
    /// Page and scenario driven.
    pub at: FormCheckAt,
    /// Pages the form requested from its reader, excluding count and aggregate calls.
    pub pages: u64,
}

/// G2: shown text against the reference, including repeated details.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormG2Report {
    /// All outcomes counted.
    pub counts: FormCounts,
    /// Individual comparisons.
    pub checks: Vec<FormCheck>,
}

/// G4a: view, permissions, bindings and rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormG4aReport {
    /// All outcomes counted.
    pub counts: FormCounts,
    /// Individual comparisons.
    pub checks: Vec<FormCheck>,
    /// Differences that do not change the gate outcome.
    pub findings: Vec<FormFinding>,
    /// Number of page reads for each driven scenario.
    pub reads: Vec<FormReadCost>,
}

/// G4b: measured form rectangles and datasheet dimensions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormG4bReport {
    /// Approved tolerance in CSS pixels, for each edge.
    pub tolerance_px: f64,
    /// All outcomes counted.
    pub counts: FormCounts,
    /// Individual comparisons.
    pub checks: Vec<FormCheck>,
    /// Window sizes supplied to the app, not counted as comparisons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<FormWindowCondition>,
    /// The largest measured absolute difference of one edge, when any edge was measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_edge_error_px: Option<f64>,
}

/// A window size supplied while opening a form for a scenario.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormWindowCondition {
    /// The page and scenario being checked.
    pub at: FormCheckAt,
    /// The app form ID to which the size was supplied.
    pub form: String,
    /// Width supplied to the driver, in twips.
    pub width_twips: i64,
    /// Height supplied to the driver, in twips.
    pub height_twips: i64,
}

/// Read gate reports for a form app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FormGateReports {
    /// Text.
    pub g2: FormG2Report,
    /// Bindings.
    pub g4a: FormG4aReport,
    /// Geometry.
    pub g4b: FormG4bReport,
}
