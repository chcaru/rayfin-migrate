//! Report of gate G5 (speed): the time from navigation to all visuals drawn, for the generated app
//! and for Tableau, and each query's time above the request floor.
//!
//! The rule (see `docs/validation.md`): measured by the same harness on both sides, 10 runs each,
//! cold and warm; pass when the app's cold and warm medians are no slower than Tableau's and its
//! warm load never exceeds the ceiling. Each query's time above the floor is reported against a
//! budget.
//!
//! The rule is applied as named checks ([`G5Check`]), each of which a reviewer can accept as a
//! recorded deviation. A measured violation is a failure whatever else is unmeasured: on a path
//! whose loads can only be slower for a user ([`RequestPath::is_lower_bound`]), a check that
//! fails makes the gate fail, even when the path or the reference keeps a pass from being a
//! verdict. The outcome is not evaluable only when nothing binding failed and something is still
//! unmeasured, with every [`G5Limit`] listed; [`G5Report::indicative`] says what the rule would
//! conclude on these numbers. What a path leaves out of the load but could be timed on its own is
//! in [`G5Report::separate`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::GateOutcome;

/// The ceiling on a warm load, in milliseconds.
pub const G5_LOAD_CEILING_MS: f64 = 5_000.0;

/// The default budget for a query's time above the request floor, in milliseconds.
pub const G5_QUERY_BUDGET_MS: f64 = 300.0;

/// The runs per series the rule asks for.
pub const G5_RUNS: u32 = 10;

/// How the measured app reached the semantic model.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum RequestPath {
    /// The gate harness's validation endpoint: the fixture build in live mode, each query run by
    /// the tool's own client on the public `executeQueries` endpoint.
    ValidationEndpoint,
    /// The fixture build in live mode; the validation endpoint forwards each of the app's queries
    /// to the deployed app's semantic-model connector with a session the harness holds.
    ConnectorViaEndpoint,
    /// The app's production bundle served from the loopback interface with the deployed app's
    /// runtime configuration, opened with the session a signed-in user would have: the app's own
    /// client calls the deployed connector across origins. Static hosting is not exercised.
    DeployedBundle,
    /// The deployed site, as its users reach it, in a browser a person signed in to.
    DeployedConnector,
}

impl RequestPath {
    /// Whether a load on this path can only be faster than what a user of the deployed app gets,
    /// so that a load that breaks the rule here breaks it for users too. The production bundle
    /// leaves out only costs that add time (the site's hosting and sign-in gate); the paths
    /// through the validation endpoint run another build and another client, which may be
    /// slower or faster than the deployed app's.
    #[must_use]
    pub const fn is_lower_bound(self) -> bool {
        matches!(self, Self::DeployedBundle | Self::DeployedConnector)
    }
}

/// One check of the rule, on one dashboard: what a recorded deviation names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Check {
    /// The dashboard.
    pub dashboard: String,
    /// The check.
    pub check: G5CheckKind,
    /// What the rule concludes on these numbers.
    pub outcome: GateOutcome,
    /// Whether the check decides the gate: on a path that is a lower bound, ceilings always, and
    /// medians against Tableau timed by the same harness. A check that does not bind is reported
    /// but only indicates.
    pub binds: bool,
    /// The app's number the check compares, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_ms: Option<f64>,
    /// What it is compared with: Tableau's median or the ceiling, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_ms: Option<f64>,
    /// The comparison, for humans.
    pub message: String,
}

/// The checks of the rule.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum G5CheckKind {
    /// The app's cold median is no slower than Tableau's.
    ColdMedian,
    /// The app's warm median is no slower than Tableau's.
    WarmMedian,
    /// No warm load exceeds the ceiling.
    WarmCeiling,
    /// The first load after the connector was idle does not exceed the ceiling.
    IdleLoad,
}

impl G5CheckKind {
    /// The check's name as reports and recorded deviations write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ColdMedian => "coldMedian",
            Self::WarmMedian => "warmMedian",
            Self::WarmCeiling => "warmCeiling",
            Self::IdleLoad => "idleLoad",
        }
    }
}

/// The report of gate G5 for one generated app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Report {
    /// The app's package name.
    pub app: String,
    /// The gate's outcome: a failure when a check that binds fails; a pass when every check
    /// passes and nothing limits the measurement; otherwise not evaluable.
    pub outcome: GateOutcome,
    /// What the rule concludes on these numbers, ignoring the limits; absent when nothing could
    /// be measured or there is no Tableau reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indicative: Option<GateOutcome>,
    /// What the measurement leaves out, each with its reason: why a pass is not a verdict.
    pub limits: Vec<G5Limit>,
    /// Every check of the rule, per dashboard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<G5Check>,
    /// How the app reached the model.
    pub path: RequestPath,
    /// The ceiling on a warm load.
    pub ceiling_ms: f64,
    /// The budget for a query's time above the floor.
    pub budget_ms: f64,
    /// The view Tableau's timing refers to and the app's dashboard measured for it.
    pub dashboards: Vec<G5Dashboard>,
    /// The request floor: a trivial query (`EVALUATE {1}`) through the same client, end to end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<G5Series>,
    /// Every query of the app, as the endpoint timed it.
    pub queries: Vec<G5Query>,
    /// Costs the measured load leaves out, each timed on its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub separate: Vec<G5Separate>,
    /// The first load after the app's connector has been idle for a while: what a user meets who
    /// opens the app after a pause. Held to the warm ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<G5IdleLoad>,
    /// What throttling left out, one line per query or dashboard (`throttled: N of M warm runs
    /// excluded`): the series above are judged on the runs that were not throttled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub throttled: Vec<String>,
}

const fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The first load after the deployed connector has been idle: one sample per run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5IdleLoad {
    /// The dashboard loaded.
    pub dashboard: String,
    /// How long nothing had called the connector before the load, in seconds.
    pub idle_seconds: f64,
    /// From navigation to all visuals drawn, when the load finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_ms: Option<f64>,
    /// The slowest query of the load, from sent to settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slowest_query_ms: Option<f64>,
    /// Whether the load was within the warm ceiling: false too when it drew nothing within the
    /// harness's load timeout; absent when that is not known (the load failed otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within_ceiling: Option<bool>,
    /// Why the load did not finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// A cost a G5 measurement leaves out of the load, timed on its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Separate {
    /// What was timed, for example `session exchange`.
    pub what: String,
    /// Its samples, in milliseconds.
    pub runs: G5Series,
    /// When a load would pay it, and how it was timed.
    pub note: String,
}

/// One limit on what a G5 measurement shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Limit {
    /// Machine-readable reason.
    pub reason: G5LimitReason,
    /// Details, for humans.
    pub message: String,
}

/// Machine-readable reasons a G5 measurement is not a verdict.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum G5LimitReason {
    /// The app reached the model through another path than the deployed connector.
    NotTheDeployedPath,
    /// The app's own bundle and client reached the deployed connector, but its files were not
    /// served by the deployed site.
    HostingNotMeasured,
    /// Tableau's time was not measured by the same harness, or with fewer runs.
    ReferenceNotComparable,
    /// No Tableau timing for the view.
    NoReference,
    /// The app could not be built, served or rendered, or a run did not finish.
    NoMeasurement,
}

/// One dashboard (view) measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Dashboard {
    /// Dashboard name.
    pub dashboard: String,
    /// Cold loads: a new browser with an empty profile per run (on the deployed paths, holding
    /// only the signed-in user's session).
    pub cold: G5Series,
    /// Warm loads: repeated navigations in one browser after one unmeasured load.
    pub warm: G5Series,
    /// Tableau's time for the same view, when the capture has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau: Option<G5Reference>,
    /// What the rule concludes for this dashboard on these numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indicative: Option<GateOutcome>,
    /// Where the time of a load goes, when the path exposes it: each stage's time from
    /// navigation start, cold and warm.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<G5Stage>,
    /// Runs that did not finish, with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
    /// Cold loads left out of the series because a query of the load was throttled by the
    /// harness's identity (on the validation endpoint), not by anything the app did.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub throttled_cold: u32,
    /// Warm loads left out of the series for the same reason.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub throttled_warm: u32,
}

/// One stage of a load: when it ended, from navigation start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Stage {
    /// The stage, for example `first query sent`.
    pub stage: String,
    /// Its end in each cold load, in milliseconds from navigation start.
    pub cold: G5Series,
    /// Its end in each warm load.
    pub warm: G5Series,
}

/// Tableau's load time for a view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Reference {
    /// Where the number comes from.
    pub source: String,
    /// Cold runs behind it.
    pub runs: u32,
    /// From navigation to Tableau's `firstinteractive` event: the cold median when more than one
    /// run.
    pub median_ms: f64,
    /// Cold loads, when Tableau was timed as a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold: Option<G5Series>,
    /// Warm loads, when Tableau was timed as a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm: Option<G5Series>,
}

/// Tableau's load times for a published view, measured by the oracle harness as G5 measures the
/// app: cold loads in a new browser with an empty profile each, warm loads in one browser after
/// one unmeasured load, one at a time with a pause between loads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TableauTiming {
    /// The view's address.
    pub view_url: String,
    /// The sheet the view opens on.
    pub sheet: String,
    /// When the series was taken (RFC 3339, UTC).
    pub measured_at: String,
    /// Browser name and version.
    pub browser: String,
    /// The oracle harness's version.
    pub harness_version: String,
    /// What ends a load.
    pub end_condition: String,
    /// The pause between loads, in milliseconds.
    pub pause_ms: u64,
    /// Cold loads, in milliseconds.
    pub cold: G5Series,
    /// Warm loads, in milliseconds.
    pub warm: G5Series,
    /// Loads that did not finish, with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
}

/// A series of timings, in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Series {
    /// The samples in run order.
    pub samples_ms: Vec<f64>,
    /// Their median.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_ms: Option<f64>,
    /// Their minimum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_ms: Option<f64>,
    /// Their 90th percentile by nearest rank: the smallest sample at least 90% of the samples do
    /// not exceed (of 10 samples, the 9th smallest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p90_ms: Option<f64>,
    /// Their maximum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<f64>,
}

impl G5Series {
    /// A series with its median, minimum, 90th percentile and maximum.
    #[must_use]
    pub fn new(samples_ms: Vec<f64>) -> Self {
        let mut sorted = samples_ms.clone();
        sorted.sort_by(f64::total_cmp);
        let n = sorted.len();
        let median_ms = match n {
            0 => None,
            n if n % 2 == 1 => Some(sorted[n / 2]),
            n => Some(f64::midpoint(sorted[n / 2 - 1], sorted[n / 2])),
        };
        // Nearest rank: ceil(0.9 n), 1-based.
        let p90_ms = (n > 0).then(|| sorted[(n * 9).div_ceil(10) - 1]);
        Self {
            min_ms: sorted.first().copied(),
            p90_ms,
            max_ms: sorted.last().copied(),
            median_ms,
            samples_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_has_its_tail_by_nearest_rank() {
        let s = G5Series::new(vec![
            793.0, 1027.0, 732.0, 824.0, 3965.0, 869.0, 861.0, 774.0, 805.0, 1834.0,
        ]);
        assert_eq!(s.min_ms, Some(732.0));
        assert_eq!(s.median_ms, Some(842.5));
        assert_eq!(s.p90_ms, Some(1834.0));
        assert_eq!(s.max_ms, Some(3965.0));
        let one = G5Series::new(vec![5.0]);
        assert_eq!(
            (one.min_ms, one.p90_ms, one.max_ms),
            (Some(5.0), Some(5.0), Some(5.0))
        );
        assert_eq!(G5Series::new(Vec::new()).p90_ms, None);
    }
}

/// One query's time, as the endpoint measured it, against the budget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G5Query {
    /// The query module's name.
    pub query: String,
    /// Every run of the query, end to end through the tool's client, in milliseconds.
    pub runs: G5Series,
    /// The median minus the floor's median, never below zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above_floor_ms: Option<f64>,
    /// Whether the time above the floor is within the budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within_budget: Option<bool>,
    /// Runs left out of `runs` because the model refused them for the identity's request rate
    /// before answering: a throttled run times the wait, not the query. A query all of whose runs
    /// were throttled is not timed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub throttled_runs: u32,
}
