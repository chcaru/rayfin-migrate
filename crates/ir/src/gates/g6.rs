//! Reports of gate G6: is the generated app's code healthy?

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::GateOutcome;

/// The result of gate G6 for one generated app.
///
/// The report holds no timings and no absolute paths, so two runs over the same app produce the
/// same JSON. Messages are the tools' own, with paths relative to the app root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G6Report {
    /// The app's package name.
    pub app: String,
    /// Pass when every step passes; not evaluable when a step could not run (for example the
    /// toolchain is missing); otherwise fail.
    pub outcome: GateOutcome,
    /// The steps, in the order they ran.
    pub steps: Vec<G6Step>,
    /// Every sheet of the app with the library layer it landed on, in workbook order.
    pub sheets: Vec<SheetLayer>,
}

/// One step of gate G6.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G6Step {
    /// Which step.
    pub step: G6StepKind,
    /// Pass when the step ran and reported no error and no warning.
    pub outcome: GateOutcome,
    /// The process exit code, when the step ran a process that exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Errors, one per finding, as the tool reported them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// Warnings, one per finding. A warning fails the step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Messages known not to concern the generated code, with the reason they are tolerated
    /// (for example a bundle-size advisory about the template's own dependencies).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advisories: Vec<Advisory>,
    /// What was run again, and why: test files whose worker the runner could not start, or with
    /// a test that ran out of time (its own time-out, or a page not drawn by its ceiling), run a
    /// second time one at a time and judged by that run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retried: Vec<String>,
    /// Test files in which the app threw rather than failed an assertion, each as
    /// `file: message`: on import (the file failed as a whole and no test of it ran), or while
    /// React rendered a component. A page that throws on load is named before what it causes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threw: Vec<String>,
    /// Why the step could not judge the app, when its outcome is not evaluable for a reason that
    /// is the machine's, not the app's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<G6NotEvaluable>,
}

/// Why a G6 step could not judge the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G6NotEvaluable {
    /// The reason, by name.
    pub reason: G6NotEvaluableReason,
    /// The runner's own words.
    pub message: String,
}

/// The reasons a G6 step is not evaluable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum G6NotEvaluableReason {
    /// The test runner could not start a worker for some test files, also when run again one at
    /// a time: no test body ran, so nothing about the app was judged.
    TestRunnerDidNotStart,
    /// A render test waited the whole of its ceiling for its page to finish drawing and the page
    /// had not: on a loaded machine that is time, not a wrong drawing, so nothing about the app
    /// was judged. A sheet that drew wrong or whose query failed still fails the step.
    PageDidNotFinishDrawing,
}

/// A tolerated tool message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Advisory {
    /// The message.
    pub message: String,
    /// Why it does not fail the gate.
    pub reason: String,
}

/// The steps of gate G6.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum G6StepKind {
    /// The app type-checks (`npm run typecheck`).
    Typecheck,
    /// The app lints (`npm run lint`).
    Lint,
    /// The generated files are formatted as the app's formatter configuration says.
    Format,
    /// The generated tests pass (`npm test`).
    Test,
    /// The production build succeeds (`npm run build`).
    Build,
    /// The fixture build succeeds (`npm run build:fixture`).
    FixtureBuild,
    /// The production bundle holds no fixture code or data.
    ProductionBundle,
}

/// A sheet and the component library layer that draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetLayer {
    /// Worksheet name.
    pub sheet: String,
    /// The generated component.
    pub component: String,
    /// The layer.
    pub layer: LibraryLayer,
    /// The composite, when the layer is a composite (for example `KpiCard`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composite: Option<String>,
    /// The composite draws the sheet as a chart of the grammar (for example `ValueCard`): the
    /// gates check that chart as they check the grammar's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grammar: bool,
}

impl SheetLayer {
    /// Whether the sheet is drawn as a chart of the grammar, directly or by a composite built on it.
    #[must_use]
    pub fn draws_chart(&self) -> bool {
        self.layer == LibraryLayer::Grammar
            || (self.layer == LibraryLayer::Composite && self.grammar)
    }
}

/// The layers of the component library a sheet can land on.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum LibraryLayer {
    /// A composite component whose matcher fits (for example a KPI card).
    Composite,
    /// The chart grammar.
    Grammar,
    /// A visible placeholder naming what the library cannot yet express.
    Placeholder,
}
