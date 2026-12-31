//! Gate G3: G1 after an interaction (a parameter, the clock or a filter set), on what the app actually sent
//! (`docs/interaction.md`, decision 4).
//!
//! The app's fixture build is opened per dashboard in a headless browser with the state probe
//! (`globalThis.__rfmState`, `packages/kit/src/state/probe.ts`). Once the dashboard has drawn, for
//! each captured scenario the harness sets the inputs the scenario changes through the app's own
//! store (`__rfmState.set`), waits until the page is quiet and every query it issued has drawn or
//! failed, and reads the events: per sheet, the texts it issued, the results it drew and whether it
//! showed an unserved state. A scenario that ends with marks selected ([`G3Click`]) is driven as a
//! person would: the inputs the selections do not write are set through the store, then the marks
//! Tableau reports selected are clicked on their charts (Shift for each mark after the first), so
//! the app's generated actions (`state/actions.ts`) set the inputs. Then it clears those charts'
//! selections, resets the inputs and goes on with the next scenario. What
//! each sheet must do ([`G3Case`]) is computed by the caller from the app's modules and the
//! scenario's state (`rfm_assemble::module::g3_cases`); the checks are [`judge`]:
//!
//! - a sheet whose module reads a changed input issues the planner's text for the state, and draws
//!   its result; in live mode, its rows are Tableau's by G1's rules ([`ValuesJudge`]); in fixture
//!   mode the app is answered with Tableau's rows only for exactly the planner's text, so a drawn
//!   result is Tableau's by construction and any other text fails to draw; when the planner's text
//!   refuses in the state (one of its guards, `ERROR(…)`, fired), the sheet fails as G1 fails it,
//!   with the guard's message, under its own check (`refused`) that a named person may accept;
//! - a state its module answers with no rows shows an empty answer and issues nothing;
//! - a state its module leaves unserved shows as unserved and issues nothing;
//! - any other sheet issues nothing (a cached re-issue counts: it re-rendered for an input it
//!   does not read).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rfm_ir::NodeId;
use rfm_ir::app::{AppInput, ZoneRender};
use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, DataMode, Evidence, G1Report, G3Check, G3Clicked,
    G3Expected, G3Finding, G3NotScenario, G3Report, G3Scenario, G3Sheet, GateOutcome, temporal,
};
use rfm_ir::oracle::Failure;
use rfm_ir::plan::{InputValue, Literal, PlanInput};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::gates::g4::{Api, Extras, LIVE_ENDPOINT, QueryRunner, StaticServer, page_url};
use crate::gates::g6::FRONTEND;
use crate::oracle::cdp::{Cdp, CdpError};
use crate::oracle::{Browser, LaunchOptions};

const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(150);
/// How long the page must log no new query event before it is read: well above the app's
/// settling delay (`SETTLE_MS` in the kit's `useQuery`, 200 ms).
const QUIET: Duration = Duration::from_millis(800);

/// One captured scenario, as the gate drives the app into it.
#[derive(Debug, Clone, PartialEq)]
pub struct G3Case {
    /// The scenario's id in the capture.
    pub scenario: String,
    /// The capture's failure when a step was refused by the Embedding API (`apiError`) or matched
    /// no mark (`noMatch`): not a scenario, never driven or judged, and reported apart
    /// ([`G3Report::not_scenarios`]).
    pub refused: Option<Failure>,
    /// Why the inputs' state in the scenario is not known (it changes something that is not an
    /// input, or its steps cannot be applied): the scenario is then not evaluable.
    pub unknown: Option<String>,
    /// The inputs the scenario changes from the saved state, by input id, with their values: a
    /// literal for a parameter or the clock, a predicate for a filter.
    pub set: BTreeMap<String, InputValue>,
    /// What each query must do, by query name; a query not named must issue nothing.
    pub expected: BTreeMap<String, G3Expected>,
    /// The mark selections the scenario ends with, made in the app by clicking the marks Tableau
    /// reports selected, in the order of the scenario's last selection step on each worksheet.
    /// The store does not set the inputs a click sets ([`G3Click::sets`]); it sets the others
    /// first. Empty: the store sets every input.
    pub clicks: Vec<G3Click>,
    /// The highlighting recorded on the dashboard where Tableau's state was read.
    pub highlights: Option<G3Highlights>,
}

/// A selection the gate makes by clicking marks of a chart: the marks Tableau reports selected on
/// a worksheet after a scenario's steps.
#[derive(Debug, Clone, PartialEq)]
pub struct G3Click {
    /// The worksheet.
    pub worksheet: String,
    /// The sheet's chart id in the page (`data-rfm-chart`).
    pub chart: String,
    /// The marks, each by the values of the dimensions Tableau reports for it, by field key of
    /// the sheet's query (dates as Tableau writes them). The first is clicked alone, which
    /// replaces any selection, and each other with Shift, which adds it.
    pub marks: Vec<BTreeMap<String, Value>>,
    /// Each field's value type (`string`, `number` or `date`), which the marks are matched by.
    pub types: BTreeMap<String, String>,
    /// The inputs the click sets through the app's actions (`state/actions.ts`), by id.
    pub sets: BTreeSet<String>,
}

/// The highlighting a scenario ends with on the dashboard Tableau's capture was read on.
#[derive(Debug, Clone, PartialEq)]
pub struct G3Highlights {
    /// The dashboard's name (`active_sheet` in the capture).
    pub dashboard: String,
    /// One per chart judged or not evaluable, in chart-id order.
    pub charts: Vec<G3Highlight>,
}

/// What Tableau highlights on one chart.
#[derive(Debug, Clone, PartialEq)]
pub struct G3Highlight {
    /// The worksheet.
    pub worksheet: String,
    /// The chart id in the page (`data-rfm-chart`).
    pub chart: String,
    /// What the probe's row highlights must show, or why they cannot be judged.
    pub expect: G3HighlightExpect,
}

/// The expected highlight state of a chart.
#[derive(Debug, Clone, PartialEq)]
pub enum G3HighlightExpect {
    /// The chart is dimmed, with the pane's tuples undimmed.
    Tuples {
        /// Tableau's tuples by pane.
        panes: Vec<G3HighlightPane>,
        /// The type of each key (`string`, `number` or `date`).
        types: BTreeMap<String, String>,
        /// How many highlighted marks Tableau draws in no pane for a null on a continuous axis:
        /// not compared, and reported apart.
        null_axis: u32,
    },
    /// The chart is not dimmed.
    None,
    /// Tableau highlights marks that no active app action accounts for.
    Unexplained {
        /// The number of distinct captured tuples.
        tuples: usize,
    },
    /// Not judged, and why.
    NotEvaluable(String),
}

/// Tableau's highlight tuples at one pane's dimensional grain.
#[derive(Debug, Clone, PartialEq)]
pub struct G3HighlightPane {
    /// The target query's field keys, sorted.
    pub keys: Vec<String>,
    /// The distinct tuples, in the order Tableau reported them.
    pub tuples: Vec<BTreeMap<String, Value>>,
}

/// Judges the rows the app drew for a text in live mode: `(scenario, worksheet, text)` → the
/// outcome of G1 on the result the endpoint returned for that text, with a message and the
/// strength of a pass.
pub type ValuesJudge<'a> = dyn Fn(&str, &str, &str) -> Judged + Sync + 'a;

/// What a [`ValuesJudge`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Judged {
    /// G1's outcome on the rows the app drew.
    pub outcome: GateOutcome,
    /// What G1 said, in one line.
    pub message: String,
    /// The strength of a pass ([`G1Report::evidence`]).
    pub evidence: Option<Evidence>,
}

impl Judged {
    /// The judgement of a G1 report: its outcome, its row counts with its issues and notes, and
    /// the strength of a pass.
    #[must_use]
    pub fn of(report: &G1Report) -> Self {
        let mut issues: Vec<&str> = report.issues.iter().map(|i| i.message.as_str()).collect();
        if let Some(reason) = &report.not_evaluable {
            issues.insert(0, reason.message.as_str());
        }
        issues.extend(report.notes.iter().map(String::as_str));
        Self {
            outcome: report.outcome,
            message: format!(
                "G1 {}: {} candidate and {} Tableau rows{}{}",
                report.outcome.as_str(),
                report.rows.candidate.unwrap_or(0),
                report.rows.oracle.unwrap_or(0),
                if issues.is_empty() { "" } else { "; " },
                issues.join("; ")
            ),
            evidence: report.evidence(),
        }
    }

    /// G1 could not run, for `reason`.
    #[must_use]
    pub fn not_evaluable(reason: &str) -> Self {
        Self {
            outcome: GateOutcome::NotEvaluable,
            message: format!("G1 not evaluable: {reason}"),
            evidence: None,
        }
    }
}

/// What gate G3 runs on.
pub struct G3Options<'a> {
    /// The assembly input the app was generated from.
    pub input: &'a AppInput,
    /// The app's root; its fixture build is `packages/frontend/dist-fixture`.
    pub app: PathBuf,
    /// Whether the fixture build succeeded.
    pub built: bool,
    /// The captured scenarios.
    pub cases: &'a [G3Case],
    /// Live mode: the runner the validation endpoint runs the app's queries with.
    pub live: Option<Arc<dyn QueryRunner>>,
    /// Live mode: G1 on what the app drew.
    pub values: Option<&'a ValuesJudge<'a>>,
}

impl std::fmt::Debug for G3Options<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("G3Options")
            .field("app", &self.app)
            .field("built", &self.built)
            .field("cases", &self.cases)
            .field("live", &self.live.is_some())
            .finish_non_exhaustive()
    }
}

/// One query event the state probe logged.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum ProbeEvent {
    /// The sheet asked for a text.
    Issued {
        /// The query.
        name: String,
        /// The text.
        text: String,
        /// From the session's cache.
        #[serde(default)]
        cached: bool,
    },
    /// The sheet drew the result of a text.
    Drawn {
        /// The query.
        name: String,
        /// The text.
        text: String,
    },
    /// The query failed.
    Failed {
        /// The query.
        name: String,
        /// The text.
        text: String,
        /// Why.
        message: String,
        /// The kit knew the failure for a refusal (a guard's `ERROR(…)`, as the connector's
        /// answer reports it); the validation endpoint's answer does not say, and G3 then reads
        /// the message for one of the text's guards.
        #[serde(default)]
        refused: bool,
    },
    /// The sheet answered with no rows and issued no query.
    Empty {
        /// The query.
        name: String,
    },
    /// The sheet showed that its state is unserved.
    Unserved {
        /// The query.
        name: String,
        /// The constructs.
        #[serde(default)]
        constructs: Vec<String>,
    },
}

impl ProbeEvent {
    fn name(&self) -> &str {
        match self {
            Self::Issued { name, .. }
            | Self::Drawn { name, .. }
            | Self::Failed { name, .. }
            | Self::Empty { name }
            | Self::Unserved { name, .. } => name,
        }
    }
}

/// Runs gate G3 on a built app.
#[must_use]
pub fn run(options: &G3Options<'_>) -> G3Report {
    let mode = if options.live.is_some() {
        DataMode::Live
    } else {
        DataMode::Fixture
    };
    let not_evaluable = |reason, message: String| G3Report {
        app: options.input.app.package.clone(),
        mode,
        outcome: GateOutcome::NotEvaluable,
        not_evaluable: Some(AppNotEvaluable { reason, message }),
        scenarios: Vec::new(),
        at_saved_state: at_saved_state(options.cases),
        not_scenarios: not_scenarios(options.cases),
    };
    let pages = options
        .input
        .dashboards
        .iter()
        .map(|dashboard| dashboard.page_spec().map(|page| (dashboard, page)))
        .collect::<Result<Vec<_>, _>>();
    let pages = match pages {
        Ok(pages) => pages,
        Err(error) => return not_evaluable(AppNotEvaluableReason::NoRender, error.to_string()),
    };
    if !options.cases.iter().any(driven) {
        // A scenario whose state is not known changes inputs the gate cannot name: say why.
        let unknown: Vec<G3Scenario> = options
            .input
            .dashboards
            .iter()
            .flat_map(|d| {
                options
                    .cases
                    .iter()
                    .filter(|c| c.unknown.is_some())
                    .map(|c| judge(c, &d.name, &[], Ok(Observed::default()), None))
            })
            .collect();
        let message = if unknown.is_empty() {
            "no captured scenario changes an input of the app"
        } else {
            "no captured scenario changes an input of the app in a state that is known: see each \
             scenario"
        };
        let mut report = not_evaluable(AppNotEvaluableReason::NoReference, message.to_owned());
        report.scenarios = unknown;
        return report;
    }
    if !options.built {
        return not_evaluable(
            AppNotEvaluableReason::NoRender,
            "the fixture build did not succeed".to_owned(),
        );
    }
    let dist = options.app.join(FRONTEND).join("dist-fixture");
    let api = match &options.live {
        Some(runner) => match allowed_texts(&options.app, options.cases) {
            Ok(allowed) => Some(endpoint(allowed, Arc::clone(runner))),
            Err(message) => return not_evaluable(AppNotEvaluableReason::NoRender, message),
        },
        None => None,
    };
    let server = match StaticServer::start_site(
        &dist,
        Extras {
            api,
            ..Extras::default()
        },
    ) {
        Ok(server) => server,
        Err(error) => {
            return not_evaluable(
                AppNotEvaluableReason::NoRender,
                format!("cannot serve the fixture build: {error}"),
            );
        }
    };
    let browser = match Browser::launch(&LaunchOptions::default()) {
        Ok(browser) => browser,
        Err(error) => {
            return not_evaluable(
                AppNotEvaluableReason::NoRender,
                format!("cannot start a browser: {error}"),
            );
        }
    };
    let timeout = if options.live.is_some() {
        Duration::from_secs(300)
    } else {
        Duration::from_secs(30)
    };
    let origin = server.origin();
    let mut scenarios = Vec::new();
    for (dashboard, page) in pages {
        let sheets = dashboard_sheets(options.input, dashboard);
        let charts = dashboard_charts(options.input, dashboard);
        // Drive on dashboards that show the sources, including the captured dashboard so a
        // source that is missing there is reported rather than silently skipping the check.
        let cases: Vec<&G3Case> = options
            .cases
            .iter()
            .filter(|c| {
                c.clicks.iter().all(|k| charts.contains(&k.chart))
                    || c.highlights
                        .as_ref()
                        .is_some_and(|h| h.dashboard == dashboard.name)
            })
            .collect();
        let url = page_url(&origin, &dashboard.dom_id, options.live.is_some());
        let size = page.size;
        let viewport = (size.width + 100, size.height + 100);
        let observed = drive(
            browser.cdp(),
            &url,
            viewport,
            &cases,
            timeout,
            options.live.is_some(),
        );
        for (case, (observation, settled)) in cases.into_iter().zip(observed) {
            if !driven(case) && case.unknown.is_none() {
                continue;
            }
            let mut scenario = judge(case, &dashboard.name, &sheets, observation, options.values);
            scenario.settle_ms = settled.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
            scenarios.push(scenario);
        }
    }
    drop(browser);
    drop(server);
    let outcome = combine(scenarios.iter().map(|s| s.outcome));
    G3Report {
        app: options.input.app.package.clone(),
        mode,
        outcome,
        not_evaluable: (outcome == GateOutcome::NotEvaluable).then(|| AppNotEvaluable {
            reason: AppNotEvaluableReason::NoReference,
            message: "no scenario could be checked on any sheet".to_owned(),
        }),
        scenarios,
        at_saved_state: at_saved_state(options.cases),
        not_scenarios: not_scenarios(options.cases),
    }
}

/// A scenario with changed inputs or recorded highlights has a state to judge.
#[must_use]
pub fn driven(case: &G3Case) -> bool {
    !case.set.is_empty() || case.highlights.is_some()
}

/// The ids of applied scenarios whose saved state needs no separate check.
fn at_saved_state(cases: &[G3Case]) -> Vec<String> {
    cases
        .iter()
        .filter(|c| !driven(c) && c.unknown.is_none() && c.refused.is_none())
        .map(|c| c.scenario.clone())
        .collect()
}

/// The captured scenarios a refused step leaves without a state: never driven, counted apart.
fn not_scenarios(cases: &[G3Case]) -> Vec<G3NotScenario> {
    cases
        .iter()
        .filter_map(|c| {
            let refused = c.refused.as_ref()?;
            Some(G3NotScenario {
                scenario: c.scenario.clone(),
                cause: refused.reason,
                step: refused.step.unwrap_or_default(),
                message: refused.message.clone(),
            })
        })
        .collect()
}

/// A sheet of a dashboard, as the gate checks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardSheet {
    /// The worksheet's name.
    pub worksheet: String,
    /// Its query module.
    pub query: String,
    /// Whether it is a placeholder (blocked; it issues no query).
    pub placeholder: bool,
    /// Whether its query was not planned (its module fails when run, whatever the state).
    pub unplanned: bool,
    /// The values that show it, one entry per zone a parameter shows; `None` when a zone shows it
    /// at every value. Empty when only a press of a show/hide button shows it.
    pub shown_when: Option<Vec<ShownWhen>>,
}

/// The values of a parameter that show a zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownWhen {
    /// The parameter's input id.
    pub input: String,
    /// Its value when the dashboard opens.
    pub saved: Literal,
    /// The values that show the zone.
    pub values: Vec<Literal>,
}

impl DashboardSheet {
    /// Whether the page shows the sheet with the inputs at `set`, the others at their saved values.
    fn shown(&self, set: &BTreeMap<String, InputValue>) -> bool {
        let holds = |w: &ShownWhen| {
            let value = set.get(&w.input).and_then(InputValue::literal);
            w.values.contains(value.unwrap_or(&w.saved))
        };
        self.shown_when
            .as_ref()
            .is_none_or(|when| when.iter().any(holds))
    }
}

/// The values that show `sheet` on the dashboard, as [`DashboardSheet::shown_when`] holds them.
fn shown_when(
    input: &AppInput,
    dashboard: &rfm_ir::app::DashboardModule,
    sheet: &NodeId,
) -> Option<Vec<ShownWhen>> {
    let mut out = Vec::new();
    for zone in &dashboard.zones {
        if !matches!(&zone.content, ZoneRender::Sheet { sheet: id, .. } if id == sheet) {
            continue;
        }
        let name = zone.shown_by.as_ref()?;
        let state = dashboard.toggles.iter().find(|t| t.name == *name)?;
        let Some(follows) = &state.follows else {
            // No judged scenario presses a button, so the zone stays as it opens.
            if state.initially_shown {
                return None;
            }
            continue;
        };
        let parameter = input.inputs.iter().find(|p| p.key == follows.input)?;
        let PlanInput::Parameter { id, default, .. } = &parameter.input else {
            return None;
        };
        out.push(ShownWhen {
            input: id.clone(),
            saved: default.clone(),
            values: follows.values.clone(),
        });
    }
    Some(out)
}

fn dashboard_sheets(
    input: &AppInput,
    dashboard: &rfm_ir::app::DashboardModule,
) -> Vec<DashboardSheet> {
    let mut seen = BTreeSet::new();
    dashboard
        .zones
        .iter()
        .filter_map(|zone| match &zone.content {
            ZoneRender::Sheet { sheet, .. } => Some(sheet),
            _ => None,
        })
        .filter(|sheet| seen.insert((*sheet).clone()))
        .filter_map(|id| input.sheets.iter().find(|s| s.id == *id))
        .map(|sheet| DashboardSheet {
            worksheet: sheet.name.clone(),
            query: sheet.query.clone(),
            placeholder: !sheet.blockers.is_empty(),
            unplanned: input
                .queries
                .iter()
                .find(|q| q.name == sheet.query)
                .is_none_or(|q| q.dax.is_none()),
            shown_when: shown_when(input, dashboard, &sheet.id),
        })
        .collect()
}

/// The chart ids of the sheets a dashboard shows.
fn dashboard_charts(
    input: &AppInput,
    dashboard: &rfm_ir::app::DashboardModule,
) -> BTreeSet<String> {
    dashboard
        .zones
        .iter()
        .filter_map(|zone| match &zone.content {
            ZoneRender::Sheet { sheet, .. } => input.sheets.iter().find(|s| s.id == *sheet),
            _ => None,
        })
        .map(|sheet| sheet.dom_id.clone())
        .collect()
}

/// What the page logged for one scenario, or why it could not be driven into it.
pub type Observation = Result<Observed, Undriven>;

/// The probe's events and, when read from version 2, the charts' highlight state.
#[derive(Debug, Default)]
pub struct Observed {
    /// What the app sent and drew.
    pub events: Vec<ProbeEvent>,
    /// What the charts keep undimmed.
    pub highlights: Option<Vec<ChartHighlight>>,
}

/// The probe's highlight state for one chart.
#[derive(Debug, Deserialize)]
pub struct ChartHighlight {
    /// The chart id in the page.
    pub chart: String,
    /// Whether the chart dims marks outside these rows.
    pub dimmed: bool,
    /// The undimmed rows, with query-field keys.
    pub rows: Vec<BTreeMap<String, Value>>,
}

/// Why a scenario could not be driven into its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undriven {
    /// The app failed: the scenario fails.
    Failed(String),
    /// The scenario cannot be driven in this mode, through no fault of the app: in fixture mode a
    /// chart to click draws no marks, since the app is answered only with Tableau's rows for a
    /// captured state and the capture has none for the sheet in the state before the click.
    NotEvaluable(String),
}

impl From<String> for Undriven {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Opens the dashboard and drives it through every case; one observation per case, in order, with
/// the time the app took to answer it when it was driven to its end.
fn drive(
    cdp: &Arc<Cdp>,
    url: &str,
    viewport: (i64, i64),
    cases: &[&G3Case],
    timeout: Duration,
    live: bool,
) -> Vec<(Observation, Option<Duration>)> {
    let opened = Tab::open(cdp).and_then(|tab| {
        tab.call("Page.enable", json!({}))?;
        tab.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": viewport.0, "height": viewport.1, "deviceScaleFactor": 1, "mobile": false }),
        )?;
        tab.call("Page.navigate", json!({ "url": url }))?;
        Ok(tab)
    });
    let tab = match opened {
        Ok(tab) => tab,
        Err(error) => {
            return cases
                .iter()
                .map(|_| (Err(Undriven::Failed(error.to_string())), None))
                .collect();
        }
    };
    if let Err(error) = settle(&tab, timeout) {
        let message = format!("the dashboard did not open: {error}");
        return cases
            .iter()
            .map(|_| (Err(Undriven::Failed(message.clone())), None))
            .collect();
    }
    cases
        .iter()
        .map(|case| {
            if !driven(case) {
                return (Ok(Observed::default()), None);
            }
            let observed = apply(&tab, case, timeout, live);
            // Back to the saved state for the next scenario, whatever happened: the selections
            // cleared (a chart keeps its own), then the inputs.
            let reset = case
                .clicks
                .iter()
                .try_for_each(|click| unselect(&tab, &click.chart))
                .and_then(|()| evaluate(&tab, "globalThis.__rfmState.reset()"))
                .and_then(|_| settle(&tab, timeout))
                .and_then(|_| evaluate(&tab, "globalThis.__rfmState.clear()").map(|_| ()));
            match (observed, reset) {
                (Ok((observed, settled)), Ok(())) => (Ok(observed), Some(settled)),
                (Err(error), _) => (Err(error), None),
                (Ok(_), Err(error)) => (
                    Err(Undriven::Failed(format!(
                        "the inputs could not be reset: {error}"
                    ))),
                    None,
                ),
            }
        })
        .collect()
}

/// Sets a case's inputs, clicks its marks, waits until the page is quiet and returns what it observed
/// with the time the app took to answer (the waits' busy time, summed).
/// The inputs the store sets are set first and the page settles before the clicks, so that the
/// clicked charts are drawn for those inputs; it settles again after each click, since a click
/// may filter the next chart to click.
fn apply(
    tab: &Tab,
    case: &G3Case,
    timeout: Duration,
    live: bool,
) -> Result<(Observed, Duration), Undriven> {
    evaluate(tab, "globalThis.__rfmState.clear()")?;
    let clicked: BTreeSet<&String> = case.clicks.iter().flat_map(|c| &c.sets).collect();
    for (id, value) in case.set.iter().filter(|(id, _)| !clicked.contains(id)) {
        let id = serde_json::to_string(id).map_err(|e| e.to_string())?;
        let value = serde_json::to_string(value).map_err(|e| e.to_string())?;
        evaluate(tab, &format!("globalThis.__rfmState.set({id}, {value})"))?;
    }
    let mut settled = Duration::ZERO;
    if !case.clicks.is_empty() {
        settled += settle(tab, timeout)?;
    }
    for click in &case.clicks {
        select(tab, click, live)?;
        settled += settle(tab, timeout)?;
    }
    if case.clicks.is_empty() {
        settled += settle(tab, timeout)?;
    }
    let events = serde_json::from_value(evaluate(tab, "globalThis.__rfmState.events()")?)
        .map_err(|e| Undriven::Failed(format!("the probe's events cannot be read: {e}")))?;
    let highlights = if case.highlights.is_some() {
        read_highlights(tab)?
    } else {
        None
    };
    Ok((Observed { events, highlights }, settled))
}

fn read_highlights(tab: &Tab) -> Result<Option<Vec<ChartHighlight>>, Undriven> {
    let version = evaluate(tab, "globalThis.__rfmState.version")?;
    match version.as_u64() {
        Some(1) => Ok(None),
        Some(2) => serde_json::from_value(evaluate(tab, "globalThis.__rfmState.highlights()")?)
            .map(Some)
            .map_err(|e| Undriven::Failed(format!("the probe's highlights cannot be read: {e}"))),
        _ => Err(Undriven::Failed(format!(
            "unexpected state probe version: {version}"
        ))),
    }
}

/// Finds a mark of a chart by the values of its fields, scrolls it into view and returns a point
/// of the viewport where a click selects it: `(chart, mark, types) => { x, y } | { error }`. A
/// mark is an item of one of the chart's layers (`rfm_layer_<i>_<n>_marks`, the probe's naming),
/// read from the SVG element Vega binds it to. The point is searched on a grid over the mark's box,
/// centre first (an arc of a donut misses its box's centre), where the mark itself is on top or an
/// item drawing the same row is (a click selects the row the item draws). `empty` says the chart
/// draws no marks at all.
const LOCATE: &str = r"((chart, mark, types) => {
  const root = document.querySelector('[data-rfm-chart=' + JSON.stringify(chart) + ']');
  if (!root) return { error: 'the chart is not on the page' };
  const norm = (v, t) => {
    if (v === null || v === undefined) return null;
    if (t === 'date') {
      if (v instanceof Date) return v.getTime();
      if (typeof v === 'number') return v;
      const s = String(v).replace(' ', 'T');
      return Date.parse(/(Z|[+-]\d\d:\d\d)$/.test(s) ? s : s.length <= 10 ? s + 'T00:00:00Z' : s + 'Z');
    }
    if (t === 'number') return typeof v === 'number' ? v : Number(v);
    return String(v);
  };
  const same = (a, b) =>
    typeof a === 'number' && typeof b === 'number' ? Math.abs(a - b) <= 1e-9 * Math.max(1, Math.abs(a), Math.abs(b)) : a === b;
  const LAYER = /^rfm_layer_\d+_\d+_marks$/;
  const itemOf = (el) => {
    const item = el ? el.__data__ : null;
    return item && item.datum && item.mark && LAYER.test(item.mark.name || '') ? item : null;
  };
  const keys = Object.keys(mark);
  const drawn = [...root.querySelectorAll('svg *')].filter((el) => itemOf(el) !== null);
  if (drawn.length === 0) return { error: 'the chart draws no marks', empty: true };
  const found = drawn.filter((el) => {
    const item = itemOf(el);
    return keys.every((k) => k in item.datum && same(norm(item.datum[k], types[k]), norm(mark[k], types[k])));
  });
  if (found.length === 0) return { error: 'no mark drawn has ' + JSON.stringify(mark) };
  // A click on any item that draws the same row selects it (the chart reads the row's index).
  const rowOf = (data) => (data && data.datum ? data.datum.__rfm_row : undefined);
  const steps = [0.5, 0.375, 0.625, 0.25, 0.75, 0.125, 0.875, 0.0625, 0.9375];
  let cover = null;
  for (const el of found) {
    el.scrollIntoView({ block: 'center', inline: 'center' });
    const r = el.getBoundingClientRect();
    const row = rowOf(el.__data__);
    // A grid over the mark's box, centre first: an arc or a thin line covers little of its box.
    for (const fy of steps) {
      for (const fx of steps) {
        const x = r.left + r.width * fx;
        const y = r.top + r.height * fy;
        const at = document.elementFromPoint(x, y);
        if (!at) continue;
        if (at === el || at.__data__ === el.__data__) return { x, y };
        if (row !== undefined && root.contains(at) && rowOf(at.__data__) === row) return { x, y };
        if (cover === null && fx === 0.5 && fy === 0.5) {
          cover = at.tagName + (at.__data__ && at.__data__.mark ? ' of ' + (at.__data__.mark.name || at.__data__.mark.marktype) : '');
        }
      }
    }
  }
  return { error: 'every mark that has ' + JSON.stringify(mark) + ' is covered' + (cover ? ' (at its centre: ' + cover + ')' : '') };
})";

/// Makes a click's selection: clicks its first mark, then each other with Shift. In fixture mode a
/// chart that draws no marks is [`Undriven::NotEvaluable`]: Tableau selected marks of it, so it
/// had rows, and the fixture build has none for it in this state.
fn select(tab: &Tab, click: &G3Click, live: bool) -> Result<(), Undriven> {
    const SHIFT: u8 = 8;
    let types = serde_json::to_string(&click.types).map_err(|e| e.to_string())?;
    let chart = serde_json::to_string(&click.chart).map_err(|e| e.to_string())?;
    for (index, mark) in click.marks.iter().enumerate() {
        let values = serde_json::to_string(mark).map_err(|e| e.to_string())?;
        let point = evaluate(tab, &format!("{LOCATE}({chart}, {values}, {types})"))?;
        let at = point["x"].as_f64().zip(point["y"].as_f64());
        let Some((x, y)) = at else {
            let why = point["error"].as_str().unwrap_or("no point was found");
            if !live && point["empty"].as_bool() == Some(true) {
                return Err(Undriven::NotEvaluable(format!(
                    "cannot click the marks Tableau selected on `{}`: {why}; the fixture build \
                     has no rows of it in the state before the click (the capture does not show \
                     the sheet in that state)",
                    click.worksheet
                )));
            }
            return Err(Undriven::Failed(format!(
                "cannot click a mark Tableau selected on `{}`: {why}",
                click.worksheet
            )));
        };
        let modifiers = if index == 0 { 0 } else { SHIFT };
        for (kind, button, buttons, count) in [
            ("mouseMoved", "none", 0, 0),
            ("mousePressed", "left", 1, 1),
            ("mouseReleased", "left", 0, 1),
        ] {
            tab.call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": kind, "x": x, "y": y, "modifiers": modifiers,
                    "button": button, "buttons": buttons, "clickCount": count,
                }),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Clears a chart's selection as a viewer does from the keyboard (Escape on the chart).
fn unselect(tab: &Tab, chart: &str) -> Result<(), String> {
    let chart = serde_json::to_string(chart).map_err(|e| e.to_string())?;
    evaluate(
        tab,
        &format!(
            "document.querySelector('[data-rfm-chart=' + JSON.stringify({chart}) + ']')\
             ?.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Escape', bubbles: true }}))"
        ),
    )
    .map(|_| ())
}

/// Waits until the state probe exists, no query event was logged for [`QUIET`] and every text
/// issued has drawn or failed. Returns its busy time: from its start to the last query event it
/// saw (the time of its first read when none came), the quiet period not counted.
fn settle(tab: &Tab, timeout: Duration) -> Result<Duration, String> {
    const READ: &str = r"(() => {
  const probe = globalThis.__rfmState;
  if (!probe) return null;
  const events = probe.events();
  const open = new Map();
  for (const e of events) {
    const key = e.name + '\n' + (e.text ?? '');
    if (e.event === 'issued') open.set(key, (open.get(key) ?? 0) + 1);
    else if ((e.event === 'drawn' || e.event === 'failed') && open.get(key)) open.set(key, open.get(key) - 1);
  }
  const waiting = [...open].filter(([, n]) => n > 0).map(([key]) => key.split('\n')[0]);
  return { count: events.length, pending: waiting.length > 0, waiting: [...new Set(waiting)] };
})()";
    let started = Instant::now();
    let mut last: Option<(u64, Instant)> = None;
    let mut waiting = Vec::new();
    loop {
        let read = evaluate(tab, READ)?;
        if let Some(names) = read["waiting"].as_array() {
            waiting = names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        if let (Some(count), Some(pending)) = (read["count"].as_u64(), read["pending"].as_bool()) {
            let since = match last {
                Some((previous, at)) if previous == count => at,
                _ => Instant::now(),
            };
            last = Some((count, since));
            if !pending && since.elapsed() >= QUIET && started.elapsed() >= QUIET {
                return Ok(since.saturating_duration_since(started));
            }
        }
        if started.elapsed() > timeout {
            let on = if waiting.is_empty() {
                String::new()
            } else {
                format!(" (no answer to: {})", waiting.join(", "))
            };
            return Err(format!(
                "the page did not settle within {} s{on}",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(POLL);
    }
}

fn evaluate(tab: &Tab, expression: &str) -> Result<Value, String> {
    let result = tab
        .call(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )
        .map_err(|e| e.to_string())?;
    if let Some(exception) = result.get("exceptionDetails") {
        let text = exception["exception"]["description"]
            .as_str()
            .or_else(|| exception["text"].as_str())
            .unwrap_or("exception");
        return Err(format!("`{expression}` threw: {text}"));
    }
    Ok(result["result"]["value"].clone())
}

/// The checks of one scenario on one dashboard, from what the page logged.
#[must_use]
pub fn judge(
    case: &G3Case,
    dashboard: &str,
    sheets: &[DashboardSheet],
    observation: Observation,
    values: Option<&ValuesJudge<'_>>,
) -> G3Scenario {
    let mut scenario = G3Scenario {
        scenario: case.scenario.clone(),
        dashboard: dashboard.to_owned(),
        changed: case.set.keys().cloned().collect(),
        clicked: case
            .clicks
            .iter()
            .map(|c| G3Clicked {
                worksheet: c.worksheet.clone(),
                marks: c.marks.len(),
            })
            .collect(),
        outcome: GateOutcome::NotEvaluable,
        failure: None,
        settle_ms: None,
        sheets: Vec::new(),
    };
    if let Some(reason) = &case.unknown {
        scenario.failure = Some(format!("the inputs' state is not known: {reason}"));
        return scenario;
    }
    let only_a_press = |s: &DashboardSheet| s.shown_when.as_ref().is_some_and(Vec::is_empty);
    if let Some(click) = case.clicks.iter().find(|c| {
        sheets
            .iter()
            .any(|s| s.worksheet == c.worksheet && only_a_press(s))
    }) {
        scenario.failure = Some(format!(
            "`{}` was clicked, and here only a show/hide button that no scenario presses opens it",
            click.worksheet
        ));
        return scenario;
    }
    let Observed { events, highlights } = match observation {
        Ok(observed) => observed,
        Err(Undriven::Failed(error)) => {
            scenario.outcome = GateOutcome::Fail;
            scenario.failure = Some(error);
            return scenario;
        }
        Err(Undriven::NotEvaluable(reason)) => {
            scenario.failure = Some(reason);
            return scenario;
        }
    };
    let expected_highlights = case
        .highlights
        .as_ref()
        .filter(|h| h.dashboard == dashboard);
    if let Some(missing) = expected_highlights.and_then(|h| {
        h.charts
            .iter()
            .find(|chart| !sheets.iter().any(|s| s.worksheet == chart.worksheet))
    }) {
        scenario.outcome = GateOutcome::Fail;
        scenario.failure = Some(format!(
            "highlight chart `{}` has no worksheet on dashboard `{dashboard}`",
            missing.worksheet
        ));
        return scenario;
    }
    for sheet in sheets {
        let own: Vec<&ProbeEvent> = events.iter().filter(|e| e.name() == sheet.query).collect();
        let expected = if sheet.placeholder {
            G3Expected::NotRun {
                reason: "the sheet is a placeholder and issues no query".to_owned(),
            }
        } else if sheet.unplanned {
            G3Expected::NotRun {
                reason: "the sheet has no planned query: it shows no rows in any state".to_owned(),
            }
        } else if !sheet.shown(&case.set) {
            G3Expected::NotRun {
                reason: "the sheet is not on the page in this state".to_owned(),
            }
        } else if let Some(expected) = case.expected.get(&sheet.query) {
            expected.clone()
        } else if sheet.shown(&BTreeMap::new()) {
            G3Expected::Silent
        } else {
            G3Expected::NotRun {
                reason: "the scenario puts the sheet on the page and changes no input it reads"
                    .to_owned(),
            }
        };
        let mut judged = judge_sheet(&case.scenario, sheet, expected, &own, values);
        if let Some(chart) = expected_highlights
            .and_then(|h| h.charts.iter().find(|c| c.worksheet == sheet.worksheet))
        {
            judge_highlight(&case.scenario, chart, highlights.as_deref(), &mut judged);
        }
        scenario.sheets.push(judged);
    }
    scenario.outcome = combine(scenario.sheets.iter().map(|s| s.outcome));
    scenario
}

fn judge_sheet(
    scenario: &str,
    sheet: &DashboardSheet,
    expected: G3Expected,
    events: &[&ProbeEvent],
    values: Option<&ValuesJudge<'_>>,
) -> G3Sheet {
    let issued: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            ProbeEvent::Issued { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    let cached = events
        .iter()
        .any(|e| matches!(e, ProbeEvent::Issued { cached: true, .. }));
    let unserved = events
        .iter()
        .any(|e| matches!(e, ProbeEvent::Unserved { .. }));
    let empty = events.iter().any(|e| matches!(e, ProbeEvent::Empty { .. }));
    let mut findings = Vec::new();
    let mut checked_values = None;
    let mut values_reason = None;
    let mut values_evidence = None;
    let mut finding = |check, message: String| findings.push(G3Finding { check, message });
    match &expected {
        G3Expected::NotRun { .. } => {}
        G3Expected::Silent => {
            if !issued.is_empty() {
                finding(
                    G3Check::Silent,
                    format!(
                        "its module reads no input the scenario changes, but it issued {} \
                         quer{}{}",
                        issued.len(),
                        if issued.len() == 1 { "y" } else { "ies" },
                        if cached {
                            " (from the session's cache)"
                        } else {
                            ""
                        }
                    ),
                );
            } else if unserved {
                finding(
                    G3Check::Silent,
                    "its module reads no input the scenario changes, but it showed an unserved \
                     state"
                        .to_owned(),
                );
            } else if empty {
                finding(
                    G3Check::Silent,
                    "its module reads no input the scenario changes, but it showed an empty answer"
                        .to_owned(),
                );
            }
        }
        G3Expected::Empty => {
            if !issued.is_empty() {
                finding(
                    G3Check::Text,
                    "the state has no rows, but the sheet issued a query".to_owned(),
                );
            } else if !empty || unserved {
                finding(
                    G3Check::Drawn,
                    "the sheet did not show an empty answer".to_owned(),
                );
            }
        }
        G3Expected::Unserved { constructs } => {
            if !issued.is_empty() {
                finding(
                    G3Check::Unserved,
                    format!(
                        "the state is unserved ({}), but it issued {} quer{}",
                        constructs.join(", "),
                        issued.len(),
                        if issued.len() == 1 { "y" } else { "ies" }
                    ),
                );
            } else if !unserved {
                finding(
                    G3Check::Unserved,
                    format!(
                        "the state is unserved ({}), but the sheet did not show it",
                        constructs.join(", ")
                    ),
                );
            }
        }
        G3Expected::Query { text } => match issued.last() {
            None => finding(
                G3Check::Text,
                if unserved {
                    "it showed an unserved state instead of issuing the planner's query".to_owned()
                } else if empty {
                    "it showed an empty answer instead of issuing the planner's query".to_owned()
                } else {
                    "it issued nothing: its module does not follow an input the scenario changes"
                        .to_owned()
                },
            ),
            Some(last) if last != text => {
                finding(G3Check::Text, difference(text, last));
            }
            Some(_) => {
                let failed = events.iter().rev().find_map(|e| match e {
                    ProbeEvent::Failed {
                        text: t,
                        message,
                        refused,
                        ..
                    } if t == text => Some((message, *refused)),
                    _ => None,
                });
                let drawn = events
                    .iter()
                    .any(|e| matches!(e, ProbeEvent::Drawn { text: t, .. } if t == text));
                let refusal = failed.and_then(|(message, refused)| {
                    let guards = guards(text);
                    let fired = guards.iter().find(|g| message.contains(g.as_str()));
                    match (fired, refused) {
                        (Some(guard), _) => Some(guard.clone()),
                        (None, true) => Some(message.clone()),
                        (None, false) => None,
                    }
                });
                if let (false, Some(guard)) = (drawn, refusal) {
                    finding(
                        G3Check::Refused,
                        format!("the planner's query refused in this state: {guard}"),
                    );
                } else if !drawn {
                    let failed = failed.map(|(message, _)| message);
                    finding(
                        G3Check::Drawn,
                        failed.map_or_else(
                            || "it issued the planner's query but drew no result".to_owned(),
                            |message| format!("the planner's query failed: {message}"),
                        ),
                    );
                } else if let Some(judge) = values {
                    let judged = judge(scenario, &sheet.worksheet, text);
                    checked_values = Some(judged.outcome);
                    values_evidence = judged.evidence;
                    match judged.outcome {
                        GateOutcome::Fail => finding(G3Check::Values, judged.message),
                        GateOutcome::NotEvaluable => values_reason = Some(judged.message),
                        GateOutcome::Pass => {}
                    }
                }
            }
        },
    }
    let outcome = if matches!(expected, G3Expected::NotRun { .. }) {
        GateOutcome::NotEvaluable
    } else if findings.is_empty() {
        GateOutcome::Pass
    } else {
        GateOutcome::Fail
    };
    G3Sheet {
        worksheet: sheet.worksheet.clone(),
        query: sheet.query.clone(),
        affected: matches!(
            expected,
            G3Expected::Query { .. } | G3Expected::Empty | G3Expected::Unserved { .. }
        ),
        expected,
        outcome,
        issued,
        values: checked_values,
        values_reason,
        values_evidence,
        highlight: None,
        highlight_reason: None,
        highlight_null_axis: None,
        findings,
    }
}

fn judge_highlight(
    scenario: &str,
    chart: &G3Highlight,
    reported: Option<&[ChartHighlight]>,
    sheet: &mut G3Sheet,
) {
    let actual = reported.and_then(|r| r.iter().find(|state| state.chart == chart.chart));
    // A sheet without a planned query draws no marks on live data, so its highlight is judged
    // in neither mode: the fixture build's captured rows are not the app's.
    let not_run = match &sheet.expected {
        G3Expected::NotRun { reason } => Some(reason.clone()),
        _ => None,
    };
    let unavailable = match (&chart.expect, reported, actual) {
        _ if not_run.is_some() => not_run.as_deref(),
        (G3HighlightExpect::NotEvaluable(reason), _, _) => Some(reason.as_str()),
        (_, None, _) => Some("the app's probe is version 1"),
        (_, Some(_), None) => Some("the app reports no highlight state for the chart"),
        _ => None,
    };
    if let Some(reason) = unavailable {
        sheet.highlight = Some(GateOutcome::NotEvaluable);
        sheet.highlight_reason = Some(reason.to_owned());
        return;
    }
    let Some(actual) = actual else { return };
    if let G3HighlightExpect::Tuples { null_axis, .. } = &chart.expect {
        sheet.highlight_null_axis = (*null_axis > 0).then_some(*null_axis);
    }
    let at = format!("chart `{}` in scenario `{scenario}`", chart.worksheet);
    let difference = match &chart.expect {
        G3HighlightExpect::None => actual
            .dimmed
            .then(|| format!("the {at} is dimmed, but Tableau leaves it undimmed")),
        G3HighlightExpect::Tuples {
            panes,
            types,
            null_axis,
        } => highlight_difference(actual, panes, types).map(|difference| {
            let apart = if *null_axis > 0 {
                format!(
                    " ({null_axis} highlighted marks Tableau draws in no pane, for a null on an \
                     axis, are not compared)"
                )
            } else {
                String::new()
            };
            format!("the {at}: {difference}{apart}")
        }),
        G3HighlightExpect::Unexplained { tuples } => {
            let dimming = if actual.dimmed {
                "; the chart is dimmed"
            } else {
                ""
            };
            Some(format!(
                "Tableau highlights {tuples} tuples on the chart; the app draws no highlight ({at}){dimming}"
            ))
        }
        G3HighlightExpect::NotEvaluable(_) => return,
    };
    if let Some(message) = difference {
        sheet.highlight = Some(GateOutcome::Fail);
        sheet.outcome = GateOutcome::Fail;
        sheet.findings.push(G3Finding {
            check: G3Check::Highlight,
            message,
        });
    } else {
        sheet.highlight = Some(GateOutcome::Pass);
    }
}

fn highlight_difference(
    actual: &ChartHighlight,
    panes: &[G3HighlightPane],
    types: &BTreeMap<String, String>,
) -> Option<String> {
    let mut counts = Vec::new();
    let mut missing = Vec::new();
    let mut extra = Vec::new();
    for pane in panes {
        let app = distinct_highlight_rows(
            actual.rows.iter().filter_map(|row| {
                pane.keys
                    .iter()
                    .map(|k| Some((k.clone(), row.get(k)?.clone())))
                    .collect::<Option<_>>()
            }),
            types,
        );
        let tableau = distinct_highlight_rows(pane.tuples.iter().cloned(), types);
        counts.push(format!(
            "[{}]: {} app, {} Tableau",
            pane.keys.join(", "),
            app.len(),
            tableau.len()
        ));
        missing.extend(
            tableau
                .iter()
                .filter(|tuple| !app.iter().any(|row| same_highlight_row(tuple, row, types)))
                .take(3 - missing.len())
                .cloned(),
        );
        extra.extend(
            app.iter()
                .filter(|row| {
                    !tableau
                        .iter()
                        .any(|tuple| same_highlight_row(tuple, row, types))
                })
                .take(3 - extra.len())
                .cloned(),
        );
    }
    if actual.dimmed && missing.is_empty() && extra.is_empty() {
        return None;
    }
    let dimming = if actual.dimmed {
        ""
    } else {
        "the chart is not dimmed; "
    };
    Some(format!(
        "{dimming}{}; missing {}; extra {}",
        counts.join("; "),
        json!(missing),
        json!(extra)
    ))
}

fn distinct_highlight_rows(
    rows: impl Iterator<Item = BTreeMap<String, Value>>,
    types: &BTreeMap<String, String>,
) -> Vec<BTreeMap<String, Value>> {
    let mut distinct = Vec::new();
    for row in rows {
        if !distinct
            .iter()
            .any(|other| same_highlight_row(&row, other, types))
        {
            distinct.push(row);
        }
    }
    distinct
}

fn same_highlight_row(
    a: &BTreeMap<String, Value>,
    b: &BTreeMap<String, Value>,
    types: &BTreeMap<String, String>,
) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((ka, a), (kb, b))| {
            ka == kb && same_highlight_value(a, b, types.get(ka).map_or("string", String::as_str))
        })
}

fn same_highlight_value(a: &Value, b: &Value, kind: &str) -> bool {
    if a.is_null() || b.is_null() {
        return a.is_null() && b.is_null();
    }
    match kind {
        "date" => highlight_instant(a)
            .zip(highlight_instant(b))
            .is_some_and(|(a, b)| a.partial_cmp(&b).is_some_and(std::cmp::Ordering::is_eq)),
        "number" => highlight_number(a)
            .zip(highlight_number(b))
            .is_some_and(|(a, b)| (a - b).abs() <= 1e-9 * 1.0_f64.max(a.abs()).max(b.abs())),
        _ => highlight_text(a) == highlight_text(b),
    }
}

fn highlight_text(value: &Value) -> Cow<'_, str> {
    value
        .as_str()
        .map_or_else(|| Cow::Owned(value.to_string()), Cow::Borrowed)
}

fn highlight_number(value: &Value) -> Option<f64> {
    if let Some(boolean) = value.as_bool() {
        return Some(f64::from(u8::from(boolean)));
    }
    value
        .as_f64()
        .or_else(|| {
            let text = value.as_str()?.trim();
            if text.is_empty() {
                return Some(0.0);
            }
            text.parse().ok()
        })
        .filter(|n| n.is_finite())
}

fn highlight_instant(value: &Value) -> Option<f64> {
    if let Some(epoch) = value.as_f64() {
        return Some(epoch);
    }
    let text = value.as_str()?;
    if let Some(days) = temporal::parse_date(text) {
        return Some((days * temporal::MS_PER_DAY) as f64);
    }
    let mut wall_clock = text;
    let mut offset = 0;
    if let Some(split) = text.len().checked_sub(6)
        && let Some(suffix) = text.get(split..)
        && (suffix.starts_with('+') || suffix.starts_with('-'))
    {
        let (hours, minutes) = suffix.get(1..)?.split_once(':')?;
        if hours.len() != 2
            || minutes.len() != 2
            || !hours
                .bytes()
                .chain(minutes.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        if hours > 23 || minutes > 59 {
            return None;
        }
        let sign = if suffix.starts_with('-') { -1 } else { 1 };
        offset = sign * (hours * 60 + minutes) * 60_000;
        wall_clock = text.get(..split)?;
    }
    let civil = temporal::parse_date_time(wall_clock)?;
    let elapsed = i64::try_from(civil.nanos / 1_000_000).ok()?;
    Some((civil.days * temporal::MS_PER_DAY + elapsed - offset) as f64)
}

/// The messages of a text's guards: each `ERROR("…")` it writes, unescaped (DAX doubles a quote).
fn guards(text: &str) -> Vec<String> {
    const OPEN: &str = "ERROR(\"";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(OPEN) {
        rest = &rest[at + OPEN.len()..];
        let mut message = String::new();
        let mut chars = rest.char_indices().peekable();
        let mut end = None;
        while let Some((i, c)) = chars.next() {
            if c == '"' {
                if chars.peek().is_some_and(|(_, n)| *n == '"') {
                    chars.next();
                    message.push('"');
                } else {
                    end = Some(i + 1);
                    break;
                }
            } else {
                message.push(c);
            }
        }
        let Some(end) = end else { break };
        rest = &rest[end..];
        if !message.is_empty() && !out.contains(&message) {
            out.push(message);
        }
    }
    out
}

/// Names the first position where the issued text differs from the planner's.
fn difference(expected: &str, got: &str) -> String {
    let position = expected
        .char_indices()
        .zip(got.chars())
        .find(|((_, a), b)| a != b)
        .map_or_else(|| expected.len().min(got.len()), |((i, _), _)| i);
    let excerpt = |text: &str| -> String {
        let at = text
            .get(..position.min(text.len()))
            .map_or(0, |s| s.chars().count());
        text.chars()
            .skip(at.saturating_sub(20))
            .take(60)
            .collect::<String>()
            .replace('\n', "\\n")
    };
    format!(
        "it issued a text other than the planner's: first difference at byte {position}: \
         expected `…{}…`, issued `…{}…`",
        excerpt(expected),
        excerpt(got)
    )
}

fn combine(outcomes: impl Iterator<Item = GateOutcome>) -> GateOutcome {
    let mut combined = GateOutcome::NotEvaluable;
    for outcome in outcomes {
        match outcome {
            GateOutcome::Fail => return GateOutcome::Fail,
            GateOutcome::Pass => combined = GateOutcome::Pass,
            GateOutcome::NotEvaluable => {}
        }
    }
    combined
}

/// Per query name, the SHA-256 of every text the app may send: its `.dax` file (the saved state)
/// and the planner's text in each scenario.
fn allowed_texts(
    app: &Path,
    cases: &[G3Case],
) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let dir = app.join(FRONTEND).join("src/queries");
    let mut allowed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let entries = std::fs::read_dir(&dir)
        .map_err(|e| format!("cannot read the app's queries in {FRONTEND}/src/queries: {e}"))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("dax") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let text = std::fs::read(&path).map_err(|e| e.to_string())?;
        allowed
            .entry(name.to_owned())
            .or_default()
            .insert(sha256(&text));
    }
    for case in cases {
        for (name, expected) in &case.expected {
            if let G3Expected::Query { text } = expected {
                allowed
                    .entry(name.clone())
                    .or_default()
                    .insert(sha256(text.as_bytes()));
            }
        }
    }
    Ok(allowed)
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    name: String,
    dax: String,
}

/// The validation endpoint of live mode, as G4's ([`crate::gates::g4::LiveEndpoint`]) but
/// accepting, per query, every text the gate expects the app to send: the page holds no token and
/// the endpoint runs nothing but the app's saved queries and the planner's texts of the captured
/// scenarios. Any other text is refused (and fails to draw).
fn endpoint(allowed: BTreeMap<String, BTreeSet<String>>, runner: Arc<dyn QueryRunner>) -> Api {
    Api {
        path: LIVE_ENDPOINT,
        handle: Arc::new(move |request_origin, origin, body| {
            const TEXT: &str = "text/plain; charset=utf-8";
            if request_origin.is_some_and(|o| o != origin) {
                return (403, TEXT, b"cross-origin request".to_vec());
            }
            let Ok(request) = serde_json::from_slice::<Request>(body) else {
                return (400, TEXT, b"expected {\"name\", \"dax\"}".to_vec());
            };
            let Some(texts) = allowed.get(&request.name) else {
                return (403, TEXT, b"not a query of this app".to_vec());
            };
            if !texts.contains(&sha256(request.dax.as_bytes())) {
                return (
                    403,
                    TEXT,
                    format!(
                        "the text of query {} is neither the app's nor the planner's in a \
                         captured scenario",
                        request.name
                    )
                    .into_bytes(),
                );
            }
            match runner.run(&request.dax) {
                Ok(table) => (
                    200,
                    "application/json",
                    table.to_json().to_string().into_bytes(),
                ),
                Err(message) => (502, TEXT, message.into_bytes()),
            }
        }),
    }
}

/// A tab attached through a flattened DevTools session; closed on drop.
struct Tab {
    cdp: Arc<Cdp>,
    target: String,
    session: String,
}

impl Tab {
    fn open(cdp: &Arc<Cdp>) -> Result<Self, CdpError> {
        let created = cdp.call(
            None,
            "Target.createTarget",
            json!({ "url": "about:blank" }),
            CALL_TIMEOUT,
        )?;
        let mut tab = Self {
            cdp: Arc::clone(cdp),
            target: created["targetId"].as_str().unwrap_or_default().to_owned(),
            session: String::new(),
        };
        let attached = cdp.call(
            None,
            "Target.attachToTarget",
            json!({ "targetId": tab.target, "flatten": true }),
            CALL_TIMEOUT,
        )?;
        attached["sessionId"]
            .as_str()
            .unwrap_or_default()
            .clone_into(&mut tab.session);
        Ok(tab)
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.cdp
            .call(Some(&self.session), method, params, CALL_TIMEOUT)
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.cdp.call(
            None,
            "Target.closeTarget",
            json!({ "targetId": self.target }),
            Duration::from_secs(5),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(query: &str) -> DashboardSheet {
        DashboardSheet {
            worksheet: format!("Sheet {query}"),
            query: query.to_owned(),
            placeholder: false,
            unplanned: false,
            shown_when: None,
        }
    }

    /// A sheet on the page while `p` is `value`; the page opens with `p` at 1.
    fn at(query: &str, value: i64) -> DashboardSheet {
        DashboardSheet {
            shown_when: Some(vec![ShownWhen {
                input: "p".to_owned(),
                saved: Literal::Integer { value: 1 },
                values: vec![Literal::Integer { value }],
            }]),
            ..sheet(query)
        }
    }

    #[test]
    fn a_sheet_that_takes_turns_is_judged_in_the_states_that_show_it() {
        // `p` goes from 1 to 2: `a` leaves the page, `b` and `c` come onto it, `d` stays.
        let case = case(&[("a", query("EVALUATE a")), ("b", query("EVALUATE b"))]);
        let sheets = [at("a", 1), at("b", 2), at("c", 2), sheet("d")];
        let events = vec![
            issued("b", "EVALUATE b"),
            drawn("b", "EVALUATE b"),
            issued("c", "EVALUATE c"),
            drawn("c", "EVALUATE c"),
        ];
        let judged = judge(&case, "D", &sheets, observed(events, None), None);
        assert_eq!(judged.outcome, GateOutcome::Pass, "{judged:?}");
        assert_eq!(checks(&judged), []);
        // A page that does not follow the value: the sheet it should show asks for nothing.
        let judged = judge(&case, "D", &sheets, observed(Vec::new(), None), None);
        assert_eq!(checks(&judged), [("b".to_owned(), G3Check::Text)]);
        // An expected highlight state, here none, of the chart that left the page is not judged.
        let case = with_highlights(case, vec![chart("a", G3HighlightExpect::None)]);
        let judged = judge(&case, "D", &sheets, observed(Vec::new(), None), None);
        assert_eq!(judged.sheets[0].highlight, Some(GateOutcome::NotEvaluable));
        let G3Expected::NotRun { reason } = &judged.sheets[0].expected else {
            panic!("{judged:?}");
        };
        assert_eq!(judged.sheets[0].highlight_reason.as_ref(), Some(reason));
    }

    fn visibility_input() -> AppInput {
        serde_json::from_str(include_str!(
            "../../../assemble/tests/golden/app-input.json"
        ))
        .unwrap()
    }

    fn region_sheet(input: &AppInput) -> DashboardSheet {
        dashboard_sheets(input, &input.dashboards[0])
            .into_iter()
            .find(|s| s.worksheet == "Sales by Region")
            .unwrap()
    }

    fn button_shows_region(input: &mut AppInput) {
        let page = &mut input.dashboards[0];
        let zone = page
            .zones
            .iter_mut()
            .find(|z| z.dom_id == "sales-by-region")
            .unwrap();
        zone.shown_by = Some("regionPressed".to_owned());
        page.toggles.push(rfm_ir::app::ToggleState {
            name: "regionPressed".to_owned(),
            button: Some(NodeId::parse("zone:Overview/show-region").unwrap()),
            follows: None,
            initially_shown: false,
        });
    }

    #[test]
    fn the_values_that_show_a_sheet_are_read_from_its_zones() {
        use rfm_ir::app::{FollowedParameter, ToggleState};

        let mut input = visibility_input();
        assert_eq!(region_sheet(&input).shown_when, None);

        let text = |value: &str| Literal::String {
            value: value.to_owned(),
        };
        let state = |name: &str, value: &str| ToggleState {
            name: name.to_owned(),
            button: None,
            follows: Some(FollowedParameter {
                input: "breakdown".to_owned(),
                values: vec![text(value)],
            }),
            initially_shown: value == "Region",
        };
        let page = &mut input.dashboards[0];
        page.toggles = vec![state("first", "Region"), state("second", "Segment")];
        let zone = page
            .zones
            .iter_mut()
            .find(|z| z.dom_id == "sales-by-region")
            .unwrap();
        zone.shown_by = Some("second".to_owned());
        let mut other = zone.clone();
        let when = |value: &str| ShownWhen {
            input: "fld:Parameters/Parameter 1".to_owned(),
            saved: text("Region"),
            values: vec![text(value)],
        };
        let closed = region_sheet(&input);
        assert_eq!(closed.shown_when, Some(vec![when("Segment")]));
        let set = |value: &str| {
            BTreeMap::from([("fld:Parameters/Parameter 1".to_owned(), text(value).into())])
        };
        assert!(!closed.shown(&BTreeMap::new()) && closed.shown(&set("Segment")));

        // A second zone of the page shows it at the other value: one of the two is always there.
        other.shown_by = Some("first".to_owned());
        input.dashboards[0].zones.push(other.clone());
        let either = region_sheet(&input);
        assert_eq!(
            either.shown_when,
            Some(vec![when("Segment"), when("Region")])
        );
        assert!(either.shown(&set("Region")) && either.shown(&set("Segment")));

        // The second zone shows it at every value.
        input.dashboards[0].zones.last_mut().unwrap().shown_by = None;
        assert_eq!(region_sheet(&input).shown_when, None);

        input.dashboards[0].zones.pop();
        button_shows_region(&mut input);
        let press = region_sheet(&input);
        assert_eq!(press.shown_when, Some(vec![]));
        assert!(!press.shown(&BTreeMap::new()) && !press.shown(&set("Segment")));

        other.shown_by = Some("second".to_owned());
        input.dashboards[0].zones.push(other);
        assert_eq!(region_sheet(&input).shown_when, Some(vec![when("Segment")]));
        input.dashboards[0]
            .toggles
            .last_mut()
            .unwrap()
            .initially_shown = true;
        assert_eq!(region_sheet(&input).shown_when, None);
    }

    #[test]
    fn a_chart_only_a_button_opens_is_not_judged_when_its_input_changes() {
        let mut input = visibility_input();
        button_shows_region(&mut input);
        let sheet = region_sheet(&input);
        let case = case(&[(&sheet.query, query("EVALUATE 2"))]);
        let judged = judge(&case, "D", &[sheet], observed(Vec::new(), None), None);
        assert!(matches!(
            &judged.sheets[0].expected,
            G3Expected::NotRun { reason } if reason == "the sheet is not on the page in this state"
        ));
        assert_eq!(judged.outcome, GateOutcome::NotEvaluable);
    }

    #[test]
    fn a_click_on_a_chart_only_a_button_opens_is_not_judged() {
        let mut input = visibility_input();
        button_shows_region(&mut input);
        let sheets = dashboard_sheets(&input, &input.dashboards[0]);
        let mut case = case(&[]);
        case.clicks = vec![G3Click {
            worksheet: "Sales by Region".to_owned(),
            chart: "sales-by-region".to_owned(),
            ..clicked("region")
        }];
        // The page has no such chart until the button is pressed, so the click cannot be made.
        let missing = || Err(Undriven::Failed("the chart is not on the page".to_owned()));
        let judged = judge(&case, "Overview", &sheets, missing(), None);
        assert_eq!(judged.outcome, GateOutcome::NotEvaluable, "{judged:?}");
        assert!(judged.failure.unwrap().contains("show/hide button"));
        // The same failure on a chart that is on the page stays a failure.
        case.clicks[0].worksheet = "Totals".to_owned();
        let judged = judge(&case, "Overview", &sheets, missing(), None);
        assert_eq!(judged.outcome, GateOutcome::Fail);
        // So it does on a chart that a parameter's value opens.
        let turned = DashboardSheet {
            worksheet: "Totals".to_owned(),
            ..at("totals", 2)
        };
        let judged = judge(&case, "Overview", &[turned], missing(), None);
        assert_eq!(judged.outcome, GateOutcome::Fail);
    }

    fn case(expected: &[(&str, G3Expected)]) -> G3Case {
        G3Case {
            scenario: "s1".to_owned(),
            refused: None,
            unknown: None,
            set: BTreeMap::from([("p".to_owned(), Literal::Integer { value: 2 }.into())]),
            expected: expected
                .iter()
                .map(|(n, e)| ((*n).to_owned(), e.clone()))
                .collect(),
            clicks: Vec::new(),
            highlights: None,
        }
    }

    fn issued(name: &str, text: &str) -> ProbeEvent {
        ProbeEvent::Issued {
            name: name.to_owned(),
            text: text.to_owned(),
            cached: false,
        }
    }

    fn drawn(name: &str, text: &str) -> ProbeEvent {
        ProbeEvent::Drawn {
            name: name.to_owned(),
            text: text.to_owned(),
        }
    }

    fn checks(scenario: &G3Scenario) -> Vec<(String, G3Check)> {
        scenario
            .sheets
            .iter()
            .flat_map(|s| s.findings.iter().map(|f| (s.query.clone(), f.check)))
            .collect()
    }

    fn query(text: &str) -> G3Expected {
        G3Expected::Query {
            text: text.to_owned(),
        }
    }

    #[test]
    fn an_affected_sheet_passes_with_the_planners_text_drawn_and_the_others_silent() {
        let case = case(&[("a", query("EVALUATE 2"))]);
        let events = vec![issued("a", "EVALUATE 2"), drawn("a", "EVALUATE 2")];
        let judged = judge(
            &case,
            "D",
            &[sheet("a"), sheet("b")],
            observed(events, None),
            None,
        );
        assert_eq!(judged.outcome, GateOutcome::Pass);
        assert!(judged.sheets[0].affected && !judged.sheets[1].affected);
    }

    #[test]
    fn another_text_an_ignored_input_and_an_unread_input_each_fail_and_are_named() {
        let case = case(&[("a", query("EVALUATE 2")), ("c", query("EVALUATE 3"))]);
        let events = vec![
            issued("a", "EVALUATE 1"),
            ProbeEvent::Failed {
                name: "a".to_owned(),
                text: "EVALUATE 1".to_owned(),
                message: "no fixture for query a in this state".to_owned(),
                refused: false,
            },
            ProbeEvent::Issued {
                name: "b".to_owned(),
                text: "EVALUATE 0".to_owned(),
                cached: true,
            },
            drawn("b", "EVALUATE 0"),
        ];
        let judged = judge(
            &case,
            "D",
            &[sheet("a"), sheet("b"), sheet("c")],
            observed(events, None),
            None,
        );
        assert_eq!(judged.outcome, GateOutcome::Fail);
        assert_eq!(
            checks(&judged),
            [
                ("a".to_owned(), G3Check::Text),
                ("b".to_owned(), G3Check::Silent),
                ("c".to_owned(), G3Check::Text),
            ]
        );
        assert!(
            judged.sheets[0].findings[0]
                .message
                .contains("first difference at byte 9"),
            "{:?}",
            judged.sheets[0].findings
        );
    }

    #[test]
    fn an_empty_answer_is_distinct_from_silence_and_a_query() {
        let case = case(&[
            ("a", G3Expected::Empty),
            ("b", G3Expected::Empty),
            ("c", G3Expected::Empty),
        ]);
        let events = vec![
            ProbeEvent::Empty {
                name: "a".to_owned(),
            },
            issued("c", "EVALUATE 1"),
        ];
        let judged = judge(
            &case,
            "D",
            &[sheet("a"), sheet("b"), sheet("c")],
            observed(events, None),
            None,
        );
        assert!(judged.sheets[0].affected);
        assert_eq!(
            checks(&judged),
            [
                ("b".to_owned(), G3Check::Drawn),
                ("c".to_owned(), G3Check::Text)
            ]
        );
    }

    #[test]
    fn an_unserved_state_must_show_and_issue_nothing() {
        let unserved = G3Expected::Unserved {
            constructs: vec!["parameter:variants".to_owned()],
        };
        let case = case(&[("a", unserved.clone()), ("b", unserved)]);
        let events = vec![
            ProbeEvent::Unserved {
                name: "a".to_owned(),
                constructs: vec!["parameter:variants".to_owned()],
            },
            issued("b", "EVALUATE 1"),
            drawn("b", "EVALUATE 1"),
        ];
        let judged = judge(
            &case,
            "D",
            &[sheet("a"), sheet("b")],
            observed(events, None),
            None,
        );
        assert_eq!(checks(&judged), [("b".to_owned(), G3Check::Unserved)]);
    }

    #[test]
    fn a_refusal_of_the_planners_text_fails_with_the_guards_message_any_other_failure_as_drawn() {
        let guarded =
            r#"VAR g = IF(c, TRUE(), ERROR("the view shows ""missing"" values")) EVALUATE 2"#;
        let case = case(&[
            ("a", query(guarded)),
            ("b", query(guarded)),
            ("c", query(guarded)),
        ]);
        let failed = |name: &str, message: &str, refused: bool| ProbeEvent::Failed {
            name: name.to_owned(),
            text: guarded.to_owned(),
            message: message.to_owned(),
            refused,
        };
        let events = vec![
            // The validation endpoint: the engine's message, which carries the guard's.
            issued("a", guarded),
            failed(
                "a",
                r#"live query a: 502 Query (5, 45) the view shows "missing" values"#,
                false,
            ),
            // The deployed connector: the kit knew it for a refusal.
            issued("b", guarded),
            failed(
                "b",
                "This view cannot be shown for the current data: other",
                true,
            ),
            // Any other failure of the same text is the app's.
            issued("c", guarded),
            failed("c", "live query c: 502 the capacity is paused", false),
        ];
        let sheets = [sheet("a"), sheet("b"), sheet("c")];
        let judged = judge(&case, "D", &sheets, observed(events, None), None);
        assert_eq!(
            checks(&judged),
            [
                ("a".to_owned(), G3Check::Refused),
                ("b".to_owned(), G3Check::Refused),
                ("c".to_owned(), G3Check::Drawn),
            ]
        );
        assert_eq!(
            judged.sheets[0].findings[0].message,
            r#"the planner's query refused in this state: the view shows "missing" values"#
        );
        assert!(
            judged.sheets[1].findings[0]
                .message
                .ends_with("current data: other")
        );
        assert_eq!(judged.outcome, GateOutcome::Fail);
    }

    #[test]
    fn values_are_judged_on_a_drawn_text_in_live_mode() {
        let case = case(&[("a", query("EVALUATE 2"))]);
        let events = vec![issued("a", "EVALUATE 2"), drawn("a", "EVALUATE 2")];
        let values = |scenario: &str, worksheet: &str, text: &str| {
            assert_eq!((scenario, worksheet, text), ("s1", "Sheet a", "EVALUATE 2"));
            Judged {
                outcome: GateOutcome::Fail,
                message: "2 rows differ".to_owned(),
                evidence: None,
            }
        };
        let judged = judge(
            &case,
            "D",
            &[sheet("a")],
            observed(events.clone(), None),
            Some(&values),
        );
        assert_eq!(checks(&judged), [("a".to_owned(), G3Check::Values)]);
        assert_eq!(judged.sheets[0].values, Some(GateOutcome::Fail));
        assert_eq!(judged.sheets[0].values_evidence, None);
        let varying = Evidence {
            strength: rfm_ir::gates::Strength::Varying,
            trivial: false,
        };
        let values = |_: &str, _: &str, _: &str| Judged {
            outcome: GateOutcome::Pass,
            message: "G1 pass".to_owned(),
            evidence: Some(varying),
        };
        let judged = judge(
            &case,
            "D",
            &[sheet("a")],
            observed(events, None),
            Some(&values),
        );
        assert_eq!(judged.sheets[0].values, Some(GateOutcome::Pass));
        assert_eq!(judged.sheets[0].values_evidence, Some(varying));
    }

    #[test]
    fn a_placeholder_is_not_run_and_an_unknown_state_is_not_evaluable() {
        let mut placeholder = sheet("a");
        placeholder.placeholder = true;
        let judged = judge(
            &case(&[("a", query("x"))]),
            "D",
            &[placeholder],
            observed(vec![], None),
            None,
        );
        assert_eq!(judged.outcome, GateOutcome::NotEvaluable);
        // A sheet without a planned query shows no rows whatever the state: not a silent pass.
        let mut unplanned = sheet("a");
        unplanned.unplanned = true;
        let judged = judge(&case(&[]), "D", &[unplanned], observed(vec![], None), None);
        assert_eq!(judged.outcome, GateOutcome::NotEvaluable);
        let mut unknown = case(&[]);
        unknown.unknown = Some("a filter step".to_owned());
        let judged = judge(&unknown, "D", &[sheet("a")], observed(vec![], None), None);
        assert_eq!(judged.outcome, GateOutcome::NotEvaluable);
        assert!(judged.failure.is_some());
    }

    #[test]
    fn a_click_the_fixture_cannot_support_is_not_evaluable_and_a_failed_click_fails() {
        let clicked = case(&[("a", query("x"))]);
        let why = "cannot click the marks Tableau selected on `a`: the chart draws no marks";
        let judged = judge(
            &clicked,
            "D",
            &[sheet("a")],
            Err(Undriven::NotEvaluable(why.to_owned())),
            None,
        );
        assert_eq!(judged.outcome, GateOutcome::NotEvaluable);
        assert_eq!(judged.failure.as_deref(), Some(why));
        let judged = judge(
            &clicked,
            "D",
            &[sheet("a")],
            Err(Undriven::Failed("no mark drawn has {}".to_owned())),
            None,
        );
        assert_eq!(judged.outcome, GateOutcome::Fail);
    }

    fn with_highlights(mut case: G3Case, charts: Vec<G3Highlight>) -> G3Case {
        case.highlights = Some(G3Highlights {
            dashboard: "D".into(),
            charts,
        });
        case
    }

    fn chart(name: &str, expect: G3HighlightExpect) -> G3Highlight {
        G3Highlight {
            worksheet: sheet(name).worksheet,
            chart: name.into(),
            expect,
        }
    }

    fn rows(value: Value) -> Vec<BTreeMap<String, Value>> {
        serde_json::from_value(value).unwrap()
    }

    fn pane(key: &str, tuples: Value) -> G3HighlightPane {
        G3HighlightPane {
            keys: vec![key.into()],
            tuples: rows(tuples),
        }
    }

    fn tuples(panes: Vec<G3HighlightPane>) -> G3HighlightExpect {
        G3HighlightExpect::Tuples {
            panes,
            types: BTreeMap::new(),
            null_axis: 0,
        }
    }

    fn reported(chart: &str, dimmed: bool, value: Value) -> ChartHighlight {
        ChartHighlight {
            chart: chart.into(),
            dimmed,
            rows: rows(value),
        }
    }

    fn observed(events: Vec<ProbeEvent>, highlights: Option<Vec<ChartHighlight>>) -> Observation {
        Ok(Observed { events, highlights })
    }

    fn judge_highlights(
        case: &G3Case,
        sheets: &[DashboardSheet],
        charts: Vec<ChartHighlight>,
    ) -> G3Scenario {
        judge(case, "D", sheets, observed(vec![], Some(charts)), None)
    }

    fn clicked(name: &str) -> G3Click {
        G3Click {
            worksheet: sheet(name).worksheet,
            chart: name.into(),
            marks: rows(json!([{"x": "red"}])),
            types: BTreeMap::new(),
            sets: BTreeSet::new(),
        }
    }

    #[test]
    fn a_highlight_is_judged_by_tuples_per_pane_and_must_dim() {
        let case = with_highlights(
            case(&[]),
            vec![chart(
                "a",
                tuples(vec![
                    pane("x", json!([{"x": "red"}])),
                    pane("y", json!([{"y": 2}])),
                ]),
            )],
        );
        let sheets = [sheet("a")];
        let matched = json!([{"x": "red", "other": 1}, {"y": 2}, {"x": "red"}]);
        let passed = judge_highlights(&case, &sheets, vec![reported("a", true, matched.clone())]);
        assert_eq!(passed.sheets[0].highlight, Some(GateOutcome::Pass));
        let not_dimmed = judge_highlights(&case, &sheets, vec![reported("a", false, matched)]);
        assert_eq!(checks(&not_dimmed), [("a".to_owned(), G3Check::Highlight)]);
        let added = judge_highlights(
            &case,
            &sheets,
            vec![reported(
                "a",
                true,
                json!([{"x": "red"}, {"x": "blue"}, {"y": 2}]),
            )],
        );
        assert_eq!(added.outcome, GateOutcome::Fail);
        assert!(
            added.sheets[0].findings[0]
                .message
                .contains(r#"extra [{"x":"blue"}]"#)
        );
    }

    #[test]
    fn marks_tableau_draws_in_no_pane_are_counted_apart_and_not_compared() {
        let expect = G3HighlightExpect::Tuples {
            panes: vec![pane("x", json!([{"x": "red"}]))],
            types: BTreeMap::new(),
            null_axis: 38,
        };
        let case = with_highlights(case(&[]), vec![chart("a", expect)]);
        let sheets = [sheet("a")];
        let drawn = judge_highlights(
            &case,
            &sheets,
            vec![reported("a", true, json!([{"x": "red"}]))],
        );
        assert_eq!(drawn.sheets[0].highlight, Some(GateOutcome::Pass));
        assert_eq!(drawn.sheets[0].highlight_null_axis, Some(38));
        let extra = judge_highlights(
            &case,
            &sheets,
            vec![reported("a", true, json!([{"x": "red"}, {"x": "blue"}]))],
        );
        assert_eq!(extra.sheets[0].highlight, Some(GateOutcome::Fail));
        assert_eq!(extra.sheets[0].highlight_null_axis, Some(38));
        assert!(
            extra.sheets[0].findings[0]
                .message
                .contains("38 highlighted marks Tableau draws in no pane"),
            "{:?}",
            extra.sheets[0].findings
        );
    }

    #[test]
    fn a_chart_nothing_highlights_must_not_be_dimmed() {
        let case = with_highlights(case(&[]), vec![chart("a", G3HighlightExpect::None)]);
        for (dimmed, outcome) in [(true, GateOutcome::Fail), (false, GateOutcome::Pass)] {
            let judged =
                judge_highlights(&case, &[sheet("a")], vec![reported("a", dimmed, json!([]))]);
            assert_eq!(judged.sheets[0].highlight, Some(outcome));
            assert_eq!(judged.sheets[0].outcome, outcome);
        }
    }

    #[test]
    fn a_self_highlight_is_judged_on_selection_and_highlight() {
        let mut case = with_highlights(
            case(&[]),
            vec![chart(
                "a",
                tuples(vec![pane("x", json!([{"x": "red"}, {"x": "blue"}]))]),
            )],
        );
        case.clicks.push(clicked("a"));
        let sheets = [sheet("a")];
        let union = judge_highlights(
            &case,
            &sheets,
            vec![reported("a", true, json!([{"x": "blue"}, {"x": "red"}]))],
        );
        assert_eq!(union.sheets[0].highlight, Some(GateOutcome::Pass));
        let selection = judge_highlights(
            &case,
            &sheets,
            vec![reported("a", true, json!([{"x": "red"}]))],
        );
        assert_eq!(checks(&selection), [("a".to_owned(), G3Check::Highlight)]);
    }

    #[test]
    fn a_wrong_highlight_field_fails_with_counts_and_tuples_from_both_sides() {
        let case = with_highlights(
            case(&[]),
            vec![chart(
                "a",
                tuples(vec![pane("x", json!([{"x": "red"}, {"x": "blue"}]))]),
            )],
        );
        let judged = judge_highlights(
            &case,
            &[sheet("a")],
            vec![reported("a", true, json!([{"x": "green"}]))],
        );
        assert_eq!(checks(&judged), [("a".to_owned(), G3Check::Highlight)]);
        let message = &judged.sheets[0].findings[0].message;
        assert!(message.contains("1 app, 2 Tableau"), "{message}");
        assert!(
            message.contains(r#"missing [{"x":"red"},{"x":"blue"}]"#),
            "{message}"
        );
        assert!(message.contains(r#"extra [{"x":"green"}]"#), "{message}");
    }

    #[test]
    fn a_retargeted_highlight_fails_on_both_charts() {
        let case = with_highlights(
            case(&[]),
            vec![
                chart("a", tuples(vec![pane("x", json!([{"x": "red"}]))])),
                chart("b", G3HighlightExpect::None),
            ],
        );
        let judged = judge_highlights(
            &case,
            &[sheet("a"), sheet("b")],
            vec![
                reported("a", false, json!([])),
                reported("b", true, json!([{"x": "red"}])),
            ],
        );
        assert_eq!(
            checks(&judged),
            [
                ("a".to_owned(), G3Check::Highlight),
                ("b".to_owned(), G3Check::Highlight)
            ]
        );
        assert!(judged.sheets[0].findings[0].message.contains("not dimmed"));
        assert!(judged.sheets[1].findings[0].message.contains("is dimmed"));
    }

    #[test]
    fn removing_a_self_highlight_names_the_missing_tuples_beyond_the_selection() {
        let mut case = with_highlights(
            case(&[]),
            vec![chart(
                "a",
                tuples(vec![pane(
                    "x",
                    json!([{"x": "red"}, {"x": "blue"}, {"x": "green"}]),
                )]),
            )],
        );
        case.clicks.push(clicked("a"));
        let judged = judge_highlights(
            &case,
            &[sheet("a")],
            vec![reported("a", true, json!([{"x": "red"}]))],
        );
        let message = &judged.sheets[0].findings[0].message;
        assert!(message.contains("1 app, 3 Tableau"), "{message}");
        assert!(
            message.contains(r#"missing [{"x":"blue"},{"x":"green"}]"#),
            "{message}"
        );
    }

    #[test]
    fn a_highlight_tableau_draws_and_the_app_does_not_fails_with_its_own_message() {
        let case = with_highlights(
            case(&[]),
            vec![chart("a", G3HighlightExpect::Unexplained { tuples: 3 })],
        );
        for dimmed in [false, true] {
            let judged =
                judge_highlights(&case, &[sheet("a")], vec![reported("a", dimmed, json!([]))]);
            assert_eq!(judged.sheets[0].highlight, Some(GateOutcome::Fail));
            let message = &judged.sheets[0].findings[0].message;
            assert!(message.starts_with(
                "Tableau highlights 3 tuples on the chart; the app draws no highlight"
            ));
            assert_eq!(message.ends_with("; the chart is dimmed"), dimmed);
        }
    }

    #[test]
    fn a_cleared_case_with_highlights_is_driven_and_judged_none() {
        let mut case = with_highlights(case(&[]), vec![chart("a", G3HighlightExpect::None)]);
        case.set.clear();
        assert!(driven(&case));
        let judged = judge_highlights(&case, &[sheet("a")], vec![reported("a", false, json!([]))]);
        assert_eq!(judged.sheets[0].highlight, Some(GateOutcome::Pass));
        assert_eq!(judged.sheets[0].expected, G3Expected::Silent);
    }

    #[test]
    fn a_not_evaluable_highlight_keeps_the_sheet_outcome() {
        let why = "nothing matched";
        let case = with_highlights(
            case(&[("a", query("EVALUATE 2"))]),
            vec![chart("a", G3HighlightExpect::NotEvaluable(why.into()))],
        );
        let values = |_: &str, _: &str, _: &str| Judged {
            outcome: GateOutcome::NotEvaluable,
            message: "no comparable rows".into(),
            evidence: None,
        };
        let judged = judge(
            &case,
            "D",
            &[sheet("a")],
            observed(
                vec![issued("a", "EVALUATE 2"), drawn("a", "EVALUATE 2")],
                Some(vec![]),
            ),
            Some(&values),
        );
        let a = &judged.sheets[0];
        assert_eq!(a.highlight, Some(GateOutcome::NotEvaluable));
        assert_eq!(a.highlight_reason.as_deref(), Some(why));
        assert_eq!(a.values, Some(GateOutcome::NotEvaluable));
        assert_eq!(a.outcome, GateOutcome::Pass);
        assert!(a.findings.is_empty());
    }

    #[test]
    fn version_1_probe_is_not_evaluable() {
        let case = with_highlights(case(&[]), vec![chart("a", G3HighlightExpect::None)]);
        let judged = judge(&case, "D", &[sheet("a")], observed(vec![], None), None);
        assert_eq!(judged.sheets[0].highlight, Some(GateOutcome::NotEvaluable));
        assert_eq!(
            judged.sheets[0].highlight_reason.as_deref(),
            Some("the app's probe is version 1")
        );
    }

    #[test]
    fn a_chart_missing_from_the_probe_is_not_evaluable() {
        let case = with_highlights(
            case(&[]),
            vec![chart("a", G3HighlightExpect::Unexplained { tuples: 1 })],
        );
        let judged = judge_highlights(&case, &[sheet("a")], vec![reported("b", false, json!([]))]);
        assert_eq!(judged.sheets[0].highlight, Some(GateOutcome::NotEvaluable));
        assert_eq!(
            judged.sheets[0].highlight_reason.as_deref(),
            Some("the app reports no highlight state for the chart")
        );
    }

    fn unplanned(name: &str) -> DashboardSheet {
        DashboardSheet {
            unplanned: true,
            ..sheet(name)
        }
    }

    #[test]
    fn an_unplanned_chart_the_fixture_build_draws_is_not_judged_on_highlight() {
        // The fixture build draws the captured rows and reports a highlight state for the chart.
        for expect in [
            G3HighlightExpect::Unexplained { tuples: 8 },
            G3HighlightExpect::None,
        ] {
            let case = with_highlights(case(&[]), vec![chart("a", expect)]);
            let judged = judge_highlights(
                &case,
                &[unplanned("a")],
                vec![reported("a", false, json!([]))],
            );
            let a = &judged.sheets[0];
            assert_eq!(a.highlight, Some(GateOutcome::NotEvaluable));
            assert_eq!(
                a.highlight_reason.as_deref(),
                Some("the sheet has no planned query: it shows no rows in any state")
            );
            assert_eq!(a.outcome, GateOutcome::NotEvaluable);
            assert!(a.findings.is_empty());
        }
    }

    #[test]
    fn an_unplanned_chart_the_live_app_reports_nothing_for_is_not_judged_on_highlight() {
        let case = with_highlights(
            case(&[]),
            vec![chart("a", G3HighlightExpect::Unexplained { tuples: 8 })],
        );
        let judged = judge_highlights(&case, &[unplanned("a")], vec![]);
        let a = &judged.sheets[0];
        assert_eq!(a.highlight, Some(GateOutcome::NotEvaluable));
        assert_eq!(
            a.highlight_reason.as_deref(),
            Some("the sheet has no planned query: it shows no rows in any state")
        );
        assert_eq!(a.outcome, GateOutcome::NotEvaluable);
    }

    #[test]
    fn highlights_are_judged_only_on_the_captured_dashboard() {
        let case = with_highlights(case(&[]), vec![chart("a", G3HighlightExpect::None)]);
        let judged = judge(
            &case,
            "Other",
            &[sheet("a")],
            observed(vec![], Some(vec![reported("a", true, json!([]))])),
            None,
        );
        assert_eq!(judged.sheets[0].highlight, None);
        assert_eq!(judged.outcome, GateOutcome::Pass);
    }

    #[test]
    fn a_highlight_without_its_dashboard_sheet_is_reported_as_a_scenario_failure() {
        let case = with_highlights(case(&[]), vec![chart("a", G3HighlightExpect::None)]);
        let judged = judge_highlights(&case, &[sheet("b")], vec![]);
        assert_eq!(judged.outcome, GateOutcome::Fail);
        assert!(
            judged
                .failure
                .as_deref()
                .is_some_and(|why| why.contains("Sheet a"))
        );
    }

    #[test]
    fn a_highlight_only_case_is_driven_and_its_sheets_must_be_silent() {
        let mut case = with_highlights(case(&[]), vec![chart("b", G3HighlightExpect::None)]);
        case.set.clear();
        case.clicks.push(clicked("a"));
        assert!(driven(&case));
        assert!(at_saved_state(std::slice::from_ref(&case)).is_empty());
        let judged = judge(
            &case,
            "D",
            &[sheet("a"), sheet("b")],
            observed(
                vec![issued("a", "EVALUATE 1")],
                Some(vec![reported("b", false, json!([]))]),
            ),
            None,
        );
        assert_eq!(checks(&judged), [("a".to_owned(), G3Check::Silent)]);
    }

    #[test]
    fn highlight_values_compare_as_dates_numbers_text_and_null() {
        let midnight = json!(1_706_659_200_000_i64);
        assert!(same_highlight_value(
            &json!("2024-01-31"),
            &midnight,
            "date"
        ));
        let afternoon = json!(1_706_708_700_000_i64);
        for form in [
            "2024-01-31 13:45:00",
            "2024-01-31T13:45:00Z",
            "2024-01-31T08:45:00-05:00",
        ] {
            assert!(
                same_highlight_value(&json!(form), &afternoon, "date"),
                "{form}"
            );
        }
        assert!(!same_highlight_value(&midnight, &afternoon, "date"));
        assert!(same_highlight_value(
            &json!(100.0),
            &json!(100.000_000_05),
            "number"
        ));
        assert!(!same_highlight_value(
            &json!(100.0),
            &json!(100.000_000_2),
            "number"
        ));
        assert!(same_highlight_value(
            &json!(false),
            &json!("false"),
            "string"
        ));
        assert!(same_highlight_value(&Value::Null, &Value::Null, "string"));
        assert!(!same_highlight_value(&Value::Null, &json!(""), "string"));
    }
}
