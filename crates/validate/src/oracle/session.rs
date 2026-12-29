//! The capture flow: one tab, one view, every scenario.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rfm_ir::oracle::{
    CaptureClock, CaptureSource, CaptureTimings, DataCapture, EffectiveState, Failure,
    FailureReason, FilterCapture, HighlightCapture, ORACLE_SCHEMA_VERSION, OracleCapture,
    Provenance, PublishedSheet, Scenario, ScenarioCapture, ScenarioTimings, SheetCapture,
    SheetTimings, SheetType, Step, StepEffect, StoryPointRef, VisualSpecCapture, WorksheetCapture,
    WorksheetFilters, WorksheetTimings,
};
use rfm_ir::{Diagnostic, Diagnostics};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::browser::Browser;
use super::cdp::{Cdp, CdpError};
use super::evidence::Frame;
use super::highlights;
use super::host::{HostServer, embedding_api_url, host_page, loads_fresh};
use super::limit::{LastStep, within_limit};
use super::payload::{self, Envelope, Findings, Outcome, WireDescription, WireLayout};
use super::scenario::normalize;
use super::{CaptureOptions, CaptureRequest, HARNESS_VERSION, OracleError, codes};

/// Extra time the DevTools call gets over the page script's own timeout, so the page script's
/// more precise failure wins.
const MARGIN: Duration = Duration::from_secs(10);

/// A function expression evaluated in the view's frame: the text of an error Tableau shows in
/// place of the view, or null.
pub(super) const VIEW_ERROR_JS: &str = include_str!("assets/view-error.js");

/// Captures a view in a new headless browser, which is closed (and its profile deleted)
/// before returning.
///
/// # Errors
///
/// Returns an error when the request is invalid, the browser cannot be started, the view does
/// not load or a call the whole capture depends on fails. Failures limited to part of the view
/// are recorded in the capture instead; see [`OracleCapture::failures`].
pub fn capture(request: &CaptureRequest) -> Result<OracleCapture, OracleError> {
    let started = Instant::now();
    // Reject a bad request before starting a browser.
    embedding_api_url(&request.view_url)?;
    normalize(&request.scenarios)?;
    let last_step = LastStep::default();
    let request = CaptureRequest {
        options: last_step.wrap(&request.options),
        ..request.clone()
    };
    report(&request.options, "launching the browser");
    let browser = Browser::launch(&request.options.launch)?;
    report(&request.options, &browser_line(&browser));
    within_limit(
        request.options.time_limit,
        started,
        &last_step,
        || browser.terminate(),
        || capture_in(&browser, &request),
    )
}

/// The progress line naming the browser that was started, and its process.
pub(crate) fn browser_line(browser: &Browser) -> String {
    let info = browser.info();
    match browser.pid() {
        Some(pid) => format!("browser: {} {} (pid {pid})", info.name, info.version),
        None => format!("browser: {} {}", info.name, info.version),
    }
}

/// Captures a view in a new tab of a running browser. The tab is closed before returning.
///
/// Several captures may run at the same time against one browser, from different threads.
///
/// # Errors
///
/// As [`capture`], except for starting the browser.
pub fn capture_in(
    browser: &Browser,
    request: &CaptureRequest,
) -> Result<OracleCapture, OracleError> {
    let started = Instant::now();
    let started_at = SystemTime::now();
    let options = &request.options;
    let scenarios = normalize(&request.scenarios)?;
    let api = embedding_api_url(&request.view_url)?;
    let server = HostServer::start(host_page(
        &request.view_url,
        options.viewport,
        options.refresh,
    )?)?;
    let tab = Tab::open(browser.cdp(), options)?;
    let mut session = Session {
        tab,
        options,
        page_url: server.url(),
        diagnostics: Diagnostics::new(),
        findings: Findings::default(),
    };

    report(options, &format!("loading {}", request.view_url));
    let (first_interactive_ms, load_attempts) = session.load()?;
    report(
        options,
        &format!("interactive after {first_interactive_ms} ms"),
    );
    let description = session.describe()?;
    let targets = session.targets(&description.published)?;
    let baseline = match session.read_state()? {
        Ok(state) => state,
        Err(failure) => {
            return Err(OracleError::Tableau {
                action: "reading the initial state".into(),
                failure,
            });
        }
    };
    if let Some(cap) = options.max_rows {
        session.diagnostics.push(Diagnostic::warning(
            codes::ROW_CAP,
            format!("worksheets were read up to {cap} rows; the data must not be used by gates"),
        ));
    }

    let mut captures = Vec::with_capacity(scenarios.len());
    for (index, scenario) in scenarios.iter().enumerate() {
        report(options, &format!("scenario `{}`", scenario.id));
        captures.push(session.scenario(scenario, index == 0, &baseline, &targets)?);
    }
    session.finish_findings();
    let clock = session.tab.clock()?;

    Ok(OracleCapture {
        schema_version: ORACLE_SCHEMA_VERSION,
        source: CaptureSource {
            view_url: request.view_url.clone(),
            workbook: description.workbook,
            initial_sheet: description.initial_sheet,
            published_sheets: description.published,
            viewport: options.viewport,
            workbook_sheets: Vec::new(),
        },
        provenance: Provenance {
            captured_at: rfc3339(started_at),
            browser: browser.info().clone(),
            harness_version: HARNESS_VERSION.to_owned(),
            embedding_api: api,
            clock: Some(clock),
            refreshed: Some(loads_fresh(&request.view_url, options.refresh)),
            views: Vec::new(),
        },
        timings: CaptureTimings {
            first_interactive_ms,
            load_attempts,
            total_ms: millis(started.elapsed()),
        },
        parameters: description.parameters,
        scenarios: captures,
        diagnostics: session.diagnostics,
        evidence: None,
    })
}

fn report(options: &CaptureOptions, message: &str) {
    if let Some(progress) = &options.progress {
        progress(message);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "durations of a capture are far below u64::MAX milliseconds"
)]
pub(super) fn millis(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

pub(super) fn timeout_ms(duration: Duration) -> u64 {
    millis(duration).max(1)
}

/// What `describe` found, decoded.
pub(super) struct Description {
    pub(super) workbook: String,
    pub(super) initial_sheet: String,
    pub(super) published: Vec<PublishedSheet>,
    pub(super) parameters: Vec<rfm_ir::oracle::Parameter>,
}

/// What applying a scenario's steps did.
pub(super) struct Applied {
    /// How long Tableau took for each applied step.
    pub(super) steps_ms: Vec<u64>,
    /// What each applied selection step did.
    pub(super) effects: Vec<StepEffect>,
    /// The step that failed, when one did; the steps after it were not applied.
    pub(super) failure: Option<Failure>,
}

/// The highlight reader's result on a dashboard, not yet decoded.
pub(super) struct HighlightsRead {
    /// The dashboard read.
    dashboard: String,
    /// Its worksheet zones: `(dashboard object id, worksheet)`.
    worksheets: Vec<(i64, String)>,
    /// The reader's result, or why it could not run.
    read: Result<Value, Failure>,
}

impl HighlightsRead {
    /// Decodes the read. A cell that holds only displayed text decodes through a worksheet's
    /// summary data from `sheets` only when it was read in the same state: on this dashboard,
    /// captured without activating it again (so without showing another sheet in between).
    pub(super) fn decode(self, sheets: &[SheetCapture]) -> Vec<HighlightCapture> {
        let same_state = sheets.iter().find(|sheet| {
            sheet.name == self.dashboard
                && sheet.sheet_type == SheetType::Dashboard
                && sheet.story_point.is_none()
                && sheet.view.is_none()
                && sheet.failure.is_none()
                && sheet.timings.activate_ms.is_none()
        });
        highlights::decode(&self.worksheets, self.read, |worksheet| {
            same_state?
                .worksheets
                .iter()
                .find(|w| w.name == worksheet)?
                .data
                .captured()
        })
    }
}

/// One loaded view in one tab, shared by the data capture and the evidence capture.
pub(super) struct Session<'a> {
    pub(super) tab: Tab,
    pub(super) options: &'a CaptureOptions,
    pub(super) page_url: String,
    pub(super) diagnostics: Diagnostics,
    pub(super) findings: Findings,
}

impl Session<'_> {
    pub(super) fn progress(&self, message: &str) {
        report(self.options, message);
    }

    /// Runs a page script function whose failure is fatal and decodes its value.
    fn require<T: DeserializeOwned>(
        &self,
        function: &str,
        args: Value,
        timeout: Duration,
        action: &str,
    ) -> Result<(T, u64), OracleError> {
        match self.tab.run(function, args, timeout)? {
            Outcome::Ok { value, ms } => {
                let value =
                    payload::decode(function, value).map_err(|message| OracleError::Payload {
                        function: function.to_owned(),
                        message,
                    })?;
                Ok((value, ms))
            }
            Outcome::Failed(failure) => Err(OracleError::Tableau {
                action: action.to_owned(),
                failure,
            }),
        }
    }

    // ---- loading -------------------------------------------------------------------------------

    /// Loads the host page until the view is interactive, reloading up to `load_retries` times.
    pub(super) fn load(&mut self) -> Result<(u64, u32), OracleError> {
        let attempts = self.options.load_retries.saturating_add(1);
        let mut last = String::new();
        for attempt in 1..=attempts {
            if attempt > 1 {
                self.diagnostics.push(Diagnostic::warning(
                    codes::LOAD_RETRIED,
                    format!("load attempt {} failed ({last}); reloading", attempt - 1),
                ));
                self.progress(&format!("reloading ({last})"));
            }
            match self.load_once()? {
                Ok(first_interactive_ms) => return Ok((first_interactive_ms, attempt)),
                Err(message) => last = message,
            }
        }
        Err(OracleError::LoadFailed {
            attempts,
            message: last,
        })
    }

    fn load_once(&self) -> Result<Result<u64, String>, OracleError> {
        let timeout = self.options.load_timeout;
        if let Err(message) = self.tab.navigate(&self.page_url, timeout)? {
            return Ok(Err(message));
        }
        let args = json!({ "timeoutMs": timeout_ms(timeout) });
        Ok(match self.tab.run("waitReady", args, timeout)? {
            Outcome::Ok { value, .. } => match value["firstInteractiveMs"].as_u64() {
                Some(ms) => Ok(ms),
                None => {
                    return Err(OracleError::Payload {
                        function: "waitReady".into(),
                        message: format!("no firstInteractiveMs in {value}"),
                    });
                }
            },
            Outcome::Failed(failure) => Err(failure.to_string()),
        })
    }

    // ---- the workbook --------------------------------------------------------------------------

    pub(super) fn describe(&mut self) -> Result<Description, OracleError> {
        let args = json!({ "timeoutMs": timeout_ms(self.options.call_timeout) });
        let (wire, _): (WireDescription, _) = self.require(
            "describe",
            args,
            self.options.call_timeout,
            "describing the workbook",
        )?;
        let payload_error = |message| OracleError::Payload {
            function: "describe".into(),
            message,
        };
        Ok(Description {
            published: payload::published(wire.published).map_err(payload_error)?,
            parameters: payload::parameters(wire.parameters, &mut self.findings)
                .map_err(payload_error)?,
            workbook: wire.workbook,
            initial_sheet: wire.active_sheet,
        })
    }

    /// The published sheets to visit, in published order.
    pub(super) fn targets(
        &mut self,
        published: &[PublishedSheet],
    ) -> Result<Vec<PublishedSheet>, OracleError> {
        let requested = &self.options.sheets;
        if let Some(unknown) = requested
            .iter()
            .find(|name| !published.iter().any(|sheet| &sheet.name == *name))
        {
            let available: Vec<&str> = published.iter().map(|sheet| sheet.name.as_str()).collect();
            return Err(OracleError::InvalidRequest(format!(
                "the view has no published sheet `{unknown}` (it has: {})",
                available.join(", ")
            )));
        }
        let mut out = Vec::new();
        for sheet in published {
            if requested.is_empty() {
                if sheet.hidden {
                    self.diagnostics.push(Diagnostic::info(
                        codes::HIDDEN_SHEET_SKIPPED,
                        format!("hidden published sheet `{}` skipped", sheet.name),
                    ));
                    continue;
                }
            } else if !requested.contains(&sheet.name) {
                continue;
            }
            out.push(sheet.clone());
        }
        Ok(out)
    }

    pub(super) fn read_state(&self) -> Result<Result<EffectiveState, Failure>, OracleError> {
        let args = json!({
            "timeoutMs": timeout_ms(self.options.call_timeout),
            "deadlineMs": timeout_ms(self.options.read_deadline),
            "domains": self.options.domains,
        });
        // The page keeps to the deadline; its last call may start just before it.
        let wait = self.options.read_deadline + self.options.call_timeout;
        Ok(match self.tab.run("state", args, wait)? {
            Outcome::Ok { value, .. } => match payload::state(value) {
                Ok(state) => Ok(state),
                Err(message) => Err(Failure::new(FailureReason::InvalidResult, message)),
            },
            Outcome::Failed(failure) => Err(failure),
        })
    }

    /// Reads the filters of those of `worksheets` (on screen) that `filters` has no entry for,
    /// with their domains when asked, and adds them in worksheet order. A failed read records
    /// its failure for each of them, so a worksheet visited is never silently without filters.
    fn add_filters(
        &self,
        worksheets: &[String],
        filters: &mut Vec<WorksheetFilters>,
    ) -> Result<(), OracleError> {
        let known: BTreeSet<&str> = filters.iter().map(|f| f.worksheet.as_str()).collect();
        let missing: Vec<&String> = worksheets
            .iter()
            .filter(|name| !known.contains(name.as_str()))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let args = json!({
            "timeoutMs": timeout_ms(self.options.call_timeout),
            "deadlineMs": timeout_ms(self.options.read_deadline),
            "domains": self.options.domains,
            "skip": known,
        });
        let wait = self.options.read_deadline + self.options.call_timeout;
        let read = match self.tab.run("sheetFilters", args, wait)? {
            Outcome::Ok { value, .. } => payload::sheet_filters(value)
                .map_err(|message| Failure::new(FailureReason::InvalidResult, message)),
            Outcome::Failed(failure) => Err(failure),
        };
        match read {
            Ok(read) => filters.extend(read),
            Err(failure) => filters.extend(missing.into_iter().map(|name| WorksheetFilters {
                worksheet: name.clone(),
                filters: FilterCapture::Failed(Failure {
                    message: format!("reading the filters: {}", failure.message),
                    ..failure.clone()
                }),
            })),
        }
        filters.sort_by(|a, b| a.worksheet.cmp(&b.worksheet));
        Ok(())
    }

    // ---- scenarios -----------------------------------------------------------------------------

    fn scenario(
        &mut self,
        scenario: &Scenario,
        first: bool,
        baseline: &EffectiveState,
        targets: &[PublishedSheet],
    ) -> Result<ScenarioCapture, OracleError> {
        let started = Instant::now();
        let mut settled = Duration::ZERO;
        let mut failure = None;
        let mut reset_ms = None;
        if !first {
            match self.reset(baseline)? {
                Ok(ms) => reset_ms = Some(ms),
                Err(reset_failure) => failure = Some(reset_failure),
            }
        }
        let mut steps_ms = Vec::new();
        let mut step_effects = Vec::new();
        if failure.is_none() {
            let applied = self.apply_steps(scenario)?;
            steps_ms = applied.steps_ms;
            step_effects = applied.effects;
            failure = applied.failure;
            if failure.is_none() && !scenario.steps.is_empty() {
                std::thread::sleep(self.options.settle);
                settled = self.options.settle;
            }
        }
        // The first scenario without steps is the state just read as the baseline.
        let mut state = if first && scenario.steps.is_empty() {
            baseline.clone()
        } else {
            match self.read_state()? {
                Ok(state) => state,
                Err(state_failure) => {
                    failure.get_or_insert(Failure {
                        message: format!("reading the state: {}", state_failure.message),
                        ..state_failure
                    });
                    EffectiveState::default()
                }
            }
        };
        // A scenario that did not reach its state is not captured: its data would be mistaken
        // for the requested state.
        let sheets = if failure.is_none() {
            // Before the visit, which can show other sheets; decoded after it, because a cell
            // that holds only displayed text decodes through the summary data the visit reads.
            let highlights = self.read_highlights()?;
            let sheets = self.visit(targets, &state.active_sheet, &mut state.filters)?;
            state.highlights = highlights.map(|read| read.decode(&sheets));
            sheets
        } else {
            Vec::new()
        };
        Ok(ScenarioCapture {
            id: scenario.id.clone(),
            steps: scenario.steps.clone(),
            failure,
            step_effects,
            state,
            sheets,
            timings: ScenarioTimings {
                reset_ms,
                steps_ms,
                total_ms: millis(started.elapsed().saturating_sub(settled)),
            },
        })
    }

    /// Applies a scenario's steps in order, stopping at the first that fails: how long Tableau
    /// took for each applied step, what each applied selection step did, and the failure.
    pub(super) fn apply_steps(&self, scenario: &Scenario) -> Result<Applied, OracleError> {
        let mut steps_ms = Vec::with_capacity(scenario.steps.len());
        let mut effects = Vec::new();
        for (index, step) in scenario.steps.iter().enumerate() {
            self.progress(&format!("  step {index}: {}", step.op()));
            let outcome = if let Step::SelectByClick { worksheet, mark } = step {
                match self.select_by_click(worksheet, mark)? {
                    Ok(clicked) => Outcome::Ok {
                        value: json!({
                            "applyMs": clicked.ms,
                            "selectedMarks": clicked.selected_marks,
                            "parametersChanged": clicked.parameters_changed,
                            "tables": clicked.tables,
                        }),
                        ms: clicked.ms,
                    },
                    Err(failure) => Outcome::Failed(failure),
                }
            } else if let Step::PressButton {
                button,
                zone,
                shown,
            } = step
            {
                match self.press_button(*button, *zone, *shown)? {
                    Ok(ms) => Outcome::Ok {
                        value: Value::Null,
                        ms,
                    },
                    Err(failure) => Outcome::Failed(failure),
                }
            } else {
                let args = json!({
                    "step": step,
                    "timeoutMs": timeout_ms(self.options.activation_timeout),
                });
                self.tab
                    .run("applyStep", args, self.options.activation_timeout * 3)?
            };
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            match outcome {
                Outcome::Ok { value, ms } => {
                    steps_ms.push(value["applyMs"].as_u64().unwrap_or(ms));
                    effects.extend(step_effect(index, step, &value));
                }
                Outcome::Failed(step_failure) => {
                    let failure = Failure {
                        message: format!("{}: {}", step.op(), step_failure.message),
                        ..step_failure.at_step(index)
                    };
                    return Ok(Applied {
                        steps_ms,
                        effects,
                        failure: Some(failure),
                    });
                }
            }
        }
        Ok(Applied {
            steps_ms,
            effects,
            failure: None,
        })
    }

    /// Restores the original state and verifies it; reloads the view when the reset did not
    /// take effect.
    pub(super) fn reset(
        &mut self,
        baseline: &EffectiveState,
    ) -> Result<Result<u64, Failure>, OracleError> {
        let started = Instant::now();
        self.progress("  resetting");
        let args = json!({
            "sheet": baseline.active_sheet,
            "timeoutMs": timeout_ms(self.options.activation_timeout),
        });
        let mut problem = match self
            .tab
            .run("reset", args, self.options.activation_timeout * 2)?
        {
            Outcome::Ok { .. } => self.verify(baseline)?,
            Outcome::Failed(failure) => Some(failure.to_string()),
        };
        // The state compared above does not say which zones a press left shown.
        if self.tab.pressed.get() {
            problem.get_or_insert_with(|| "a button was pressed since it was loaded".to_owned());
        }
        if let Some(why) = &problem {
            self.diagnostics.push(Diagnostic::warning(
                codes::RESET_RELOADED,
                format!("resetting the view did not restore it ({why}); reloading"),
            ));
            self.progress(&format!("  reset incomplete ({why}); reloading"));
            problem = match self.load() {
                Ok(_) => self.verify_reloaded(baseline)?,
                Err(OracleError::LoadFailed { message, .. }) => Some(message),
                Err(error) => return Err(error),
            };
        }
        Ok(match problem {
            None => Ok(millis(started.elapsed())),
            Some(why) => Err(Failure::new(FailureReason::ResetFailed, why)),
        })
    }

    fn verify(&self, baseline: &EffectiveState) -> Result<Option<String>, OracleError> {
        Ok(match self.read_state()? {
            Ok(state) => state_difference(baseline, &state),
            Err(failure) => Some(format!("cannot read the state: {failure}")),
        })
    }

    /// As [`Self::verify`], on a view just reloaded: a fresh load is the saved view, whatever
    /// marks it restores as selected, and Tableau Public restores some saved selections on one
    /// load and not on the next. Only selections may then differ from the baseline, never the
    /// sheet, the parameters or the filters (which hold what an action filters); the worksheets
    /// whose selections differ are recorded (`ORC0009`). The scenario's state, read after its
    /// steps, records the selections in effect.
    fn verify_reloaded(
        &mut self,
        baseline: &EffectiveState,
    ) -> Result<Option<String>, OracleError> {
        let state = match self.read_state()? {
            Ok(state) => state,
            Err(failure) => return Ok(Some(format!("cannot read the state: {failure}"))),
        };
        Ok(match reload_difference(baseline, &state) {
            Ok(varied) => {
                if !varied.is_empty() {
                    self.diagnostics.push(Diagnostic::warning(
                        codes::SAVED_SELECTIONS_VARIED,
                        format!(
                            "the reloaded view restored other saved selections than the first \
                             load on {varied:?}; its sheet, parameters and filters match"
                        ),
                    ));
                }
                None
            }
            Err(why) => Some(why),
        })
    }

    // ---- sheets --------------------------------------------------------------------------------

    /// Captures each target sheet, adding the filters of the worksheets it shows to `filters`
    /// (the scenario's effective state) where they are not there yet. The `active` sheet is
    /// visited first, before any other is shown, so that it is read in the scenario's own state
    /// (its highlights' displayed text decodes through that reading); the captures keep the
    /// targets' order.
    fn visit(
        &mut self,
        targets: &[PublishedSheet],
        active: &str,
        filters: &mut Vec<WorksheetFilters>,
    ) -> Result<Vec<SheetCapture>, OracleError> {
        let mut order: Vec<usize> = (0..targets.len()).collect();
        order.sort_by_key(|&i| targets[i].name != active);
        let mut visited = Vec::with_capacity(targets.len());
        for i in order {
            let captures = self.visit_one(&targets[i], filters)?;
            visited.push((i, captures));
        }
        visited.sort_by_key(|(i, _)| *i);
        Ok(visited
            .into_iter()
            .flat_map(|(_, captures)| captures)
            .collect())
    }

    /// Captures one target sheet (a story: each of its points).
    fn visit_one(
        &mut self,
        sheet: &PublishedSheet,
        filters: &mut Vec<WorksheetFilters>,
    ) -> Result<Vec<SheetCapture>, OracleError> {
        self.progress(&format!("  sheet `{}`", sheet.name));
        let args = json!({
            "name": sheet.name,
            "timeoutMs": timeout_ms(self.options.activation_timeout),
        });
        let activate_ms =
            match self
                .tab
                .run("activateSheet", args, self.options.activation_timeout)?
            {
                Outcome::Ok { value, ms } => {
                    value["changed"].as_bool().unwrap_or(true).then_some(ms)
                }
                Outcome::Failed(failure) => {
                    return Ok(vec![failed_sheet(
                        &sheet.name,
                        sheet.sheet_type,
                        None,
                        failure,
                    )]);
                }
            };
        let mut out = Vec::new();
        if sheet.sheet_type == SheetType::Story {
            self.visit_story(sheet, activate_ms, &mut out, filters)?;
        } else {
            out.push(self.capture_shown(
                &sheet.name,
                sheet.sheet_type,
                None,
                activate_ms,
                filters,
            )?);
        }
        Ok(out)
    }

    /// The marks Tableau highlights on the active dashboard, from its model in the view's frame,
    /// to be decoded once the sheets are read; `None` when the active sheet is not a dashboard
    /// shown directly, or its layout could not be read (the worksheets are then unknown).
    pub(super) fn read_highlights(&self) -> Result<Option<HighlightsRead>, OracleError> {
        let Ok(layout) = self.layout()? else {
            return Ok(None);
        };
        let Some(sheet) = layout.sheet.filter(|sheet| sheet.sheet_type == "dashboard") else {
            return Ok(None);
        };
        if layout.story.is_some() {
            return Ok(None);
        }
        let (_, objects) = sheet.layout();
        let worksheets: Vec<(i64, String)> = objects
            .into_iter()
            // A filter control or a legend names the worksheet it belongs to, but is not its zone.
            .filter(|object| object.object_type == "worksheet")
            .filter_map(|object| object.worksheet.map(|worksheet| (object.id, worksheet)))
            .collect();
        let read = if worksheets.is_empty() {
            Ok(Value::Null)
        } else {
            let zones: Vec<i64> = worksheets.iter().map(|(zone, _)| *zone).collect();
            Frame::attach_bare(&self.tab).and_then(|frame| {
                let expression = format!(
                    "({})({})",
                    highlights::HIGHLIGHTS_JS,
                    json!({ "zones": zones })
                );
                frame.evaluate(&expression, self.options.call_timeout)
            })
        };
        Ok(Some(HighlightsRead {
            dashboard: sheet.name,
            worksheets,
            read,
        }))
    }

    pub(super) fn layout(&self) -> Result<Result<WireLayout, Failure>, OracleError> {
        Ok(
            match self
                .tab
                .run("layout", json!({}), self.options.call_timeout)?
            {
                Outcome::Ok { value, .. } => payload::decode("layout", value)
                    .map_err(|message| Failure::new(FailureReason::InvalidResult, message)),
                Outcome::Failed(failure) => Err(failure),
            },
        )
    }

    fn visit_story(
        &mut self,
        story: &PublishedSheet,
        activate_ms: Option<u64>,
        out: &mut Vec<SheetCapture>,
        filters: &mut Vec<WorksheetFilters>,
    ) -> Result<(), OracleError> {
        let points = match self.layout()? {
            Ok(WireLayout {
                story: Some(info), ..
            }) => info,
            Ok(_) => {
                let failure = Failure::new(
                    FailureReason::InvalidResult,
                    "the story has no story points",
                );
                out.push(failed_sheet(&story.name, story.sheet_type, None, failure));
                return Ok(());
            }
            Err(failure) => {
                out.push(failed_sheet(&story.name, story.sheet_type, None, failure));
                return Ok(());
            }
        };
        for point in points.points {
            self.progress(&format!("    story point {}", point.index));
            let reference = StoryPointRef {
                story: points.name.clone(),
                index: point.index,
                caption: point.caption,
            };
            let args = json!({
                "index": point.index,
                "timeoutMs": timeout_ms(self.options.activation_timeout),
            });
            let point_ms =
                match self
                    .tab
                    .run("activateStoryPoint", args, self.options.activation_timeout)?
                {
                    Outcome::Ok { ms, .. } => ms,
                    Outcome::Failed(failure) => {
                        out.push(failed_sheet(
                            &story.name,
                            story.sheet_type,
                            Some(reference),
                            failure,
                        ));
                        continue;
                    }
                };
            // The first point's time includes activating the story itself.
            let ms = if point.index == 0 {
                activate_ms.unwrap_or_default() + point_ms
            } else {
                point_ms
            };
            out.push(self.capture_shown(
                &story.name,
                story.sheet_type,
                Some(reference),
                Some(ms),
                filters,
            )?);
        }
        Ok(())
    }

    /// Captures the sheet on screen: its layout and its worksheets, and adds the filters of
    /// those worksheets to `filters` where they are not there yet.
    fn capture_shown(
        &mut self,
        name: &str,
        sheet_type: SheetType,
        story_point: Option<StoryPointRef>,
        activate_ms: Option<u64>,
        filters: &mut Vec<WorksheetFilters>,
    ) -> Result<SheetCapture, OracleError> {
        let shown = match self.layout()? {
            Ok(WireLayout {
                sheet: Some(sheet), ..
            }) => sheet,
            Ok(_) => {
                let failure = Failure::new(FailureReason::InvalidResult, "no sheet is shown");
                return Ok(failed_sheet(name, sheet_type, story_point, failure));
            }
            Err(failure) => return Ok(failed_sheet(name, sheet_type, story_point, failure)),
        };
        let shown_type =
            payload::sheet_type(&shown.sheet_type).map_err(|message| OracleError::Payload {
                function: "layout".into(),
                message,
            })?;
        let (size, objects) = shown.layout();
        let mut worksheets = Vec::with_capacity(shown.worksheets.len());
        for worksheet in &shown.worksheets {
            worksheets.push(self.worksheet(worksheet)?);
        }
        self.fail_empty_under_view_error(&mut worksheets);
        self.add_filters(&shown.worksheets, filters)?;
        Ok(SheetCapture {
            name: shown.name,
            sheet_type: shown_type,
            view: None,
            story_point,
            failure: None,
            size,
            objects,
            worksheets,
            timings: SheetTimings { activate_ms },
        })
    }

    /// Fails the worksheets read without rows when Tableau shows an error in place of the sheet.
    /// Tableau then reads a worksheet whose data source failed exactly as one without marks, so
    /// an empty read is trusted only once the view's frame is seen to show no error; when that
    /// cannot be checked, the empty reads fail with the reason it could not.
    fn fail_empty_under_view_error(&self, worksheets: &mut [WorksheetCapture]) {
        let empty = |worksheet: &WorksheetCapture| {
            worksheet
                .data
                .captured()
                .is_some_and(|data| data.row_count == 0)
        };
        if !worksheets.iter().any(empty) {
            return;
        }
        let failure = match Frame::attach_bare(&self.tab).and_then(|frame| {
            frame.evaluate(&format!("({VIEW_ERROR_JS})()"), self.options.call_timeout)
        }) {
            Ok(Value::String(text)) => Failure::new(
                FailureReason::ViewError,
                format!("Tableau shows an error in place of the sheet: {text}"),
            ),
            Ok(Value::Null) => return,
            Ok(other) => Failure::new(
                FailureReason::InvalidResult,
                format!("checking for an error shown in place of the sheet returned {other}"),
            ),
            Err(failure) => Failure::new(
                failure.reason,
                format!(
                    "no rows, and whether Tableau shows an error in place of the sheet could \
                     not be checked: {}",
                    failure.message
                ),
            ),
        };
        for worksheet in worksheets.iter_mut().filter(|worksheet| empty(worksheet)) {
            worksheet.data = DataCapture::Failed(failure.clone());
        }
    }

    fn worksheet(&mut self, name: &str) -> Result<WorksheetCapture, OracleError> {
        self.progress(&format!("    worksheet `{name}`"));
        let options = self.options;
        let args = json!({
            "worksheet": name,
            "maxRows": options.max_rows,
            "pageRows": options.page_rows,
            "timeoutMs": timeout_ms(options.call_timeout),
            "deadlineMs": timeout_ms(options.read_deadline),
        });
        let (data, read_ms) = match self.tab.run(
            "readWorksheet",
            args,
            options.read_deadline + options.call_timeout,
        )? {
            Outcome::Ok { value, ms } => (payload::worksheet_data(value, options.max_rows), ms),
            Outcome::Failed(failure) => (DataCapture::Failed(failure), 0),
        };
        let mut visual_spec_ms = None;
        let visual_specification = if options.visual_spec {
            let args = json!({ "worksheet": name, "timeoutMs": timeout_ms(options.call_timeout) });
            Some(
                match self.tab.run("visualSpec", args, options.call_timeout)? {
                    Outcome::Ok { value, ms } => {
                        visual_spec_ms = Some(ms);
                        match payload::visual_spec(value, &mut self.findings) {
                            Ok(spec) => VisualSpecCapture::Captured(spec),
                            Err(message) => VisualSpecCapture::Failed(Failure::new(
                                FailureReason::InvalidResult,
                                message,
                            )),
                        }
                    }
                    Outcome::Failed(failure) => VisualSpecCapture::Failed(failure),
                },
            )
        } else {
            None
        };
        let layer_null_fields = match (data.captured(), visual_specification.as_ref()) {
            (Some(data), Some(VisualSpecCapture::Captured(spec))) => {
                super::layers::layer_null_fields(data, spec)
            }
            _ => Vec::new(),
        };
        if !layer_null_fields.is_empty() {
            let entry = self
                .findings
                .layer_null_fields
                .entry(name.to_owned())
                .or_default();
            for field in &layer_null_fields {
                entry.insert(format!("`{}` (layer {})", field.field_name, field.layer));
            }
        }
        Ok(WorksheetCapture {
            name: name.to_owned(),
            data,
            visual_specification,
            layer_null_fields,
            timings: WorksheetTimings {
                read_ms,
                visual_spec_ms,
            },
        })
    }

    /// Turns what decoding noticed into diagnostics.
    fn finish_findings(&mut self) {
        let findings = std::mem::take(&mut self.findings);
        if !findings.unknown_format_keys.is_empty() {
            let keys: Vec<String> = findings.unknown_format_keys.into_iter().collect();
            self.diagnostics.push(Diagnostic::info(
                codes::UNKNOWN_FORMAT_KEYS,
                format!("number format keys not captured: {}", keys.join(", ")),
            ));
        }
        if !findings.unknown_allowable_types.is_empty() {
            let kinds: Vec<String> = findings.unknown_allowable_types.into_iter().collect();
            self.diagnostics.push(Diagnostic::warning(
                codes::UNKNOWN_ALLOWABLE,
                format!(
                    "parameters with unknown allowable-values types ({}) were captured as `all`",
                    kinds.join(", ")
                ),
            ));
        }
        if !findings.layer_null_fields.is_empty() {
            let worksheets: Vec<String> = findings
                .layer_null_fields
                .into_iter()
                .map(|(worksheet, fields)| {
                    let fields: Vec<String> = fields.into_iter().collect();
                    format!("`{worksheet}`: {}", fields.join(", "))
                })
                .collect();
            self.diagnostics.push(Diagnostic::info(
                codes::LAYER_NULL_FIELDS,
                format!(
                    "the summary data leaves fields on the marks card for all layers Null on \
                     every row of one layer while another layer holds them (Tableau's tooltip \
                     on that layer may show them): {}",
                    worksheets.join("; ")
                ),
            ));
        }
    }
}

/// What a step reported doing, when it is a selection that reports it (`applyStep` returns
/// `selectedMarks`, `parametersChanged` and the selected marks' `tables` for `selectMarks`, and
/// a click step the same for `selectByClick`).
fn step_effect(index: u32, step: &Step, value: &Value) -> Option<StepEffect> {
    let selection = match step {
        Step::SelectMarks { worksheet, .. } | Step::SelectByClick { worksheet, .. } => value
            .get("tables")
            .filter(|tables| !tables.is_null())
            .map(|tables| payload::step_selection(worksheet, tables.clone())),
        _ => None,
    };
    Some(StepEffect {
        step: index,
        selected_marks: value["selectedMarks"].as_u64()?,
        parameters_changed: value["parametersChanged"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect(),
        selection,
    })
}
fn failed_sheet(
    name: &str,
    sheet_type: SheetType,
    story_point: Option<StoryPointRef>,
    failure: Failure,
) -> SheetCapture {
    SheetCapture {
        name: name.to_owned(),
        sheet_type,
        view: None,
        story_point,
        failure: Some(failure),
        size: None,
        objects: Vec::new(),
        worksheets: Vec::new(),
        timings: SheetTimings::default(),
    }
}

/// The first way `actual` differs from `expected`, for humans; `None` when equal.
pub(crate) fn state_difference(
    expected: &EffectiveState,
    actual: &EffectiveState,
) -> Option<String> {
    if expected.active_sheet != actual.active_sheet {
        return Some(format!(
            "the active sheet is `{}`, expected `{}`",
            actual.active_sheet, expected.active_sheet
        ));
    }
    if expected.story_point != actual.story_point {
        return Some(format!(
            "the story point is {:?}, expected {:?}",
            actual.story_point, expected.story_point
        ));
    }
    for parameter in &expected.parameters {
        match actual.parameters.iter().find(|p| p.name == parameter.name) {
            None => return Some(format!("parameter `{}` is missing", parameter.name)),
            Some(found) if found.value != parameter.value => {
                return Some(format!(
                    "parameter `{}` holds `{}`, expected `{}`",
                    parameter.name, found.value.formatted, parameter.value.formatted
                ));
            }
            Some(_) => {}
        }
    }
    if actual.parameters.len() != expected.parameters.len() {
        return Some("the parameters differ".into());
    }
    if actual.selections != expected.selections {
        let worksheets = |state: &EffectiveState| -> Vec<String> {
            state
                .selections
                .iter()
                .map(|s| s.worksheet.clone())
                .collect()
        };
        return Some(format!(
            "marks are selected on {:?}, expected {:?}",
            worksheets(actual),
            worksheets(expected)
        ));
    }
    if let Some(differs) = expected
        .filters
        .iter()
        .zip(&actual.filters)
        .find(|(e, a)| e != a)
        .map(|(e, _)| e.worksheet.clone())
    {
        return Some(format!("the filters of worksheet `{differs}` differ"));
    }
    if actual.filters.len() != expected.filters.len() {
        return Some("the filtered worksheets differ".into());
    }
    None
}

/// How a freshly reloaded view's state differs from the baseline: the worksheets whose selections
/// differ (in either state), or the first other difference, which a reload must not have.
pub(crate) fn reload_difference(
    baseline: &EffectiveState,
    reloaded: &EffectiveState,
) -> Result<Vec<String>, String> {
    fn of<'a>(state: &'a EffectiveState, name: &str) -> Option<&'a rfm_ir::oracle::SelectionState> {
        state.selections.iter().find(|s| s.worksheet == name)
    }
    let mut relaxed = reloaded.clone();
    relaxed.selections.clone_from(&baseline.selections);
    if let Some(why) = state_difference(baseline, &relaxed) {
        return Err(why);
    }
    let mut varied: Vec<String> = Vec::new();
    for selection in baseline.selections.iter().chain(&reloaded.selections) {
        let name = &selection.worksheet;
        if of(baseline, name) != of(reloaded, name) && !varied.contains(name) {
            varied.push(name.clone());
        }
    }
    Ok(varied)
}

// ---- the tab -------------------------------------------------------------------------------------

/// A browser tab attached through a flattened DevTools session. Closed on drop.
pub(super) struct Tab {
    cdp: Arc<Cdp>,
    target_id: String,
    session_id: String,
    call_timeout: Duration,
    /// Keeps a forced time zone on every frame the page attaches, when one is forced.
    zone: Option<ZoneWatch>,
    /// Whether a button was pressed in the page since it was last loaded.
    pub(super) pressed: Cell<bool>,
}

/// Forces a time zone on each frame the page attaches, before the frame runs a script: the page
/// auto-attaches its frames paused (`waitForDebuggerOnStart`), and this thread sets the zone on
/// each one, then lets it run. A frame whose zone cannot be set is recorded, and the capture
/// fails ([`Tab::clock`]).
struct ZoneWatch {
    zone: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Frames whose zone could not be set, and the sessions of those whose zone was set.
    seen: Arc<Mutex<FrameZones>>,
}

#[derive(Default)]
struct FrameZones {
    failures: Vec<String>,
    frames: Vec<String>,
}

const TIME_ZONE_JS: &str = "Intl.DateTimeFormat().resolvedOptions().timeZone";

impl ZoneWatch {
    /// Starts watching the page's attached frames; call before turning auto-attach on.
    fn start(cdp: &Arc<Cdp>, page: &str, zone: &str, timeout: Duration) -> Self {
        let attached = cdp.subscribe(Some(page), "Target.attachedToTarget");
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(FrameZones::default()));
        let thread = {
            let (cdp, stop, seen, zone) = (
                Arc::clone(cdp),
                Arc::clone(&stop),
                Arc::clone(&seen),
                zone.to_owned(),
            );
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let waited = Instant::now();
                    let Some(event) = attached.next(Duration::from_millis(200)) else {
                        // A closed connection returns at once: do not spin until the stop.
                        if waited.elapsed() < Duration::from_millis(100) {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        continue;
                    };
                    let Some(child) = event["sessionId"].as_str() else {
                        continue;
                    };
                    let kind = event["targetInfo"]["type"].as_str().unwrap_or_default();
                    let forced = cdp.call(
                        Some(child),
                        "Emulation.setTimezoneOverride",
                        json!({ "timezoneId": zone }),
                        timeout,
                    );
                    let frame = matches!(kind, "iframe" | "page");
                    // Frames of one site share a renderer process, whose zone another session may
                    // already have set: the zone the frame reports below settles it.
                    let shared = matches!(&forced, Err(error) if error.to_string().contains("already in effect"));
                    if let Err(error) = &forced
                        && frame
                        && !shared
                    {
                        let url = event["targetInfo"]["url"].as_str().unwrap_or_default();
                        lock(&seen).failures.push(format!("{kind} {url}: {error}"));
                    }
                    if frame && (forced.is_ok() || shared) {
                        lock(&seen).frames.push(child.to_owned());
                    }
                    if event["waitingForDebugger"] == true {
                        let _ = cdp.call(
                            Some(child),
                            "Runtime.runIfWaitingForDebugger",
                            json!({}),
                            timeout,
                        );
                    }
                }
            })
        };
        Self {
            zone: zone.to_owned(),
            stop,
            thread: Some(thread),
            seen,
        }
    }
}

impl Drop for ZoneWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Tab {
    pub(super) fn open(cdp: &Arc<Cdp>, options: &CaptureOptions) -> Result<Self, OracleError> {
        let timeout = options.call_timeout;
        let created = cdp.call(
            None,
            "Target.createTarget",
            json!({ "url": "about:blank" }),
            timeout,
        )?;
        let target_id = string_field(&created, "targetId", "Target.createTarget")?;
        // From here on, dropping the tab closes the target.
        let mut tab = Self {
            cdp: Arc::clone(cdp),
            target_id,
            session_id: String::new(),
            call_timeout: timeout,
            zone: None,
            pressed: Cell::new(false),
        };
        let attached = cdp.call(
            None,
            "Target.attachToTarget",
            json!({ "targetId": tab.target_id, "flatten": true }),
            timeout,
        )?;
        tab.session_id = string_field(&attached, "sessionId", "Target.attachToTarget")?;
        tab.call("Page.enable", json!({}), timeout)?;
        tab.call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": options.viewport.width + 100,
                "height": options.viewport.height + 100,
                "deviceScaleFactor": options.device_scale_factor,
                "mobile": false,
            }),
            timeout,
        )?;
        if let Some(zone) = &options.time_zone {
            tab.call(
                "Emulation.setTimezoneOverride",
                json!({ "timezoneId": zone }),
                timeout,
            )
            .map_err(|error| OracleError::TimeZone(format!("`{zone}`: {error}")))?;
            tab.zone = Some(ZoneWatch::start(cdp, &tab.session_id, zone, timeout));
            tab.call(
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
                timeout,
            )?;
        }
        Ok(tab)
    }

    /// Whether frames the page attaches start paused, waiting for their zone to be forced.
    pub(super) const fn pauses_new_frames(&self) -> bool {
        self.zone.is_some()
    }

    /// The clock the page runs on. With a forced zone, fails when a frame's zone could not be
    /// set or a frame reports another zone than the page.
    pub(super) fn clock(&self) -> Result<CaptureClock, OracleError> {
        let reported = self.call(
            "Runtime.evaluate",
            json!({ "expression": TIME_ZONE_JS, "returnByValue": true }),
            self.call_timeout,
        )?;
        let time_zone = reported["result"]["value"]
            .as_str()
            .ok_or_else(|| OracleError::Payload {
                function: TIME_ZONE_JS.to_owned(),
                message: format!("not a string: {}", reported["result"]),
            })?
            .to_owned();
        if let Some(watch) = &self.zone {
            let (failures, frames) = {
                let seen = lock(&watch.seen);
                (seen.failures.clone(), seen.frames.clone())
            };
            if !failures.is_empty() {
                return Err(OracleError::TimeZone(format!(
                    "`{}` on {}",
                    watch.zone,
                    failures.join("; ")
                )));
            }
            // Asked here, not as each frame attaches: a frame runs once its zone is set, and a
            // frame that has gone since (its session closed) has nothing left to say.
            let reported: BTreeSet<String> = frames
                .iter()
                .filter_map(|frame| {
                    let reply = self
                        .cdp
                        .call(
                            Some(frame),
                            "Runtime.evaluate",
                            json!({ "expression": TIME_ZONE_JS, "returnByValue": true }),
                            self.call_timeout,
                        )
                        .ok()?;
                    reply["result"]["value"].as_str().map(str::to_owned)
                })
                .collect();
            if reported.is_empty() {
                return Err(OracleError::TimeZone(format!(
                    "`{}`: no frame of the view reported its zone",
                    watch.zone
                )));
            }
            if let Some(other) = reported.iter().find(|z| **z != time_zone) {
                return Err(OracleError::TimeZone(format!(
                    "`{}`: the page reports {time_zone} and a frame {other}",
                    watch.zone
                )));
            }
        }
        Ok(CaptureClock {
            time_zone,
            forced: self.zone.is_some(),
        })
    }

    /// The DevTools connection.
    pub(super) const fn cdp(&self) -> &Arc<Cdp> {
        &self.cdp
    }

    /// The page's flattened session id.
    pub(super) fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(super) fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        self.cdp
            .call(Some(&self.session_id), method, params, timeout)
    }

    /// Navigates and waits for the load event. The inner error is a retryable load failure.
    pub(super) fn navigate(
        &self,
        url: &str,
        timeout: Duration,
    ) -> Result<Result<(), String>, OracleError> {
        self.pressed.set(false);
        let loaded = self
            .cdp
            .subscribe(Some(&self.session_id), "Page.loadEventFired");
        let result = self.call("Page.navigate", json!({ "url": url }), timeout)?;
        if let Some(error) = result["errorText"].as_str().filter(|e| !e.is_empty()) {
            return Ok(Err(format!("navigation failed: {error}")));
        }
        Ok(match loaded.next(timeout) {
            Some(_) => Ok(()),
            None => Err(format!(
                "the host page did not load within {} s",
                timeout.as_secs()
            )),
        })
    }

    /// Calls `window.rfmOracle.run(function, args)`. A DevTools timeout is a recorded
    /// `timeout` failure; anything else that goes wrong with the page script is fatal.
    pub(super) fn run(
        &self,
        function: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Outcome, OracleError> {
        let expression = format!("window.rfmOracle.run({}, {args})", json!(function));
        let params = json!({
            "expression": expression,
            "awaitPromise": true,
            "returnByValue": true,
        });
        let result = match self.call("Runtime.evaluate", params, timeout + MARGIN) {
            Ok(result) => result,
            Err(CdpError::Timeout { after, .. }) => {
                return Ok(Outcome::Failed(Failure::new(
                    FailureReason::Timeout,
                    format!(
                        "`{function}` did not return within {} ms",
                        after.as_millis()
                    ),
                )));
            }
            Err(error) => return Err(error.into()),
        };
        if let Some(exception) = result.get("exceptionDetails") {
            let description = exception["exception"]["description"]
                .as_str()
                .or_else(|| exception["text"].as_str())
                .unwrap_or("unknown exception");
            return Err(OracleError::PageScript(format!(
                "`{function}`: {description}"
            )));
        }
        let envelope: Envelope = serde_json::from_value(result["result"]["value"].clone())
            .map_err(|error| OracleError::Payload {
                function: function.to_owned(),
                message: error.to_string(),
            })?;
        Ok(envelope.into_outcome())
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.cdp.call(
            None,
            "Target.closeTarget",
            json!({ "targetId": self.target_id }),
            self.call_timeout.min(Duration::from_secs(5)),
        );
    }
}

fn string_field(value: &Value, field: &str, method: &str) -> Result<String, OracleError> {
    value[field]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| OracleError::BrowserStart(format!("`{method}` returned no {field}")))
}

/// Formats a time as RFC 3339 in UTC, to the second.
pub(super) fn rfc3339(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let days = i64::try_from(seconds / 86_400).unwrap_or_default();
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{
        ClickTarget, DataValue, FilterCapture, NativeValue, ParameterValue, Point, SelectionMode,
        SelectionState,
    };

    use super::*;

    #[test]
    fn formats_rfc3339() {
        assert_eq!(rfc3339(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        let leap_day = UNIX_EPOCH + Duration::from_secs(951_782_400 + 3_723);
        assert_eq!(rfc3339(leap_day), "2000-02-29T01:02:03Z");
        let later = UNIX_EPOCH + Duration::from_secs(4_102_444_799);
        assert_eq!(rfc3339(later), "2099-12-31T23:59:59Z");
    }

    #[test]
    fn a_selection_records_whether_it_selected_or_changed_a_parameter() {
        let step = Step::SelectMarks {
            worksheet: "W".into(),
            field: "F".into(),
            values: vec![],
            mode: SelectionMode::Replace,
        };
        let taken_by_an_action = json!({
            "applyMs": 40, "selectedMarks": 0, "parametersChanged": ["P"], "tables": []
        });
        assert_eq!(
            step_effect(2, &step, &taken_by_an_action),
            Some(StepEffect {
                step: 2,
                selected_marks: 0,
                parameters_changed: vec!["P".into()],
                selection: Some(SelectionState {
                    worksheet: "W".into(),
                    tables: vec![],
                    failure: None,
                }),
            })
        );
        let selected = json!({ "applyMs": 40, "selectedMarks": 3, "parametersChanged": [] });
        assert_eq!(
            step_effect(0, &step, &selected).map(|e| e.selected_marks),
            Some(3)
        );
        assert_eq!(step_effect(0, &step, &json!({ "applyMs": 40 })), None);
    }

    #[test]
    fn a_selection_step_records_the_marks_it_selected() {
        let click = Step::SelectByClick {
            worksheet: "LargeClosed".into(),
            mark: ClickTarget::Point(Point { x: 1.0, y: 2.0 }),
        };
        let clicked = json!({
            "applyMs": 40, "selectedMarks": 1, "parametersChanged": [],
            "tables": [{
                "columns": [{ "fieldName": "Stage", "fieldId": "[ds].[none:Stage:nk]", "dataType": "string" }],
                "rows": [[["Closed Won", "Closed Won"]]],
            }],
        });
        let selection = step_effect(1, &click, &clicked)
            .and_then(|effect| effect.selection)
            .expect("a selection");
        assert_eq!(selection.worksheet, "LargeClosed");
        assert_eq!(selection.failure, None);
        assert_eq!(selection.tables.len(), 1);
        assert_eq!(selection.tables[0].columns[0].field_name, "Stage");
        assert_eq!(
            selection.tables[0].rows,
            vec![vec![DataValue::new(
                NativeValue::String("Closed Won".into()),
                "Closed Won"
            )]]
        );
        // A payload that cannot be decoded is the selection's failure, never no selection.
        let garbled = json!({ "applyMs": 40, "selectedMarks": 1, "tables": [{ "rows": 3 }] });
        let selection = step_effect(1, &click, &garbled)
            .and_then(|effect| effect.selection)
            .expect("a selection");
        assert!(selection.tables.is_empty());
        assert_eq!(
            selection.failure.map(|failure| failure.reason),
            Some(FailureReason::InvalidResult)
        );
    }

    fn state() -> EffectiveState {
        EffectiveState {
            active_sheet: "Board".into(),
            story_point: None,
            parameters: vec![ParameterValue {
                name: "P".into(),
                value: DataValue::new(NativeValue::Number(1.into()), "1"),
            }],
            selections: Vec::new(),
            filters: vec![rfm_ir::oracle::WorksheetFilters {
                worksheet: "W".into(),
                filters: FilterCapture::Captured {
                    filters: Vec::new(),
                },
            }],
            highlights: None,
        }
    }

    #[test]
    fn state_differences_are_found() {
        let expected = state();
        assert_eq!(state_difference(&expected, &state()), None);

        let mut sheet = state();
        sheet.active_sheet = "Other".into();
        assert!(
            state_difference(&expected, &sheet)
                .unwrap()
                .contains("active sheet")
        );

        let mut parameter = state();
        parameter.parameters[0].value = DataValue::new(NativeValue::Number(2.into()), "2");
        assert!(
            state_difference(&expected, &parameter)
                .unwrap()
                .contains("holds `2`")
        );

        let mut selection = state();
        selection.selections.push(SelectionState {
            worksheet: "W".into(),
            tables: Vec::new(),
            failure: None,
        });
        assert!(
            state_difference(&expected, &selection)
                .unwrap()
                .contains("selected")
        );

        let mut filters = state();
        filters.filters[0].filters =
            FilterCapture::Failed(Failure::new(FailureReason::Timeout, "slow"));
        assert!(
            state_difference(&expected, &filters)
                .unwrap()
                .contains("`W`")
        );

        let mut point = state();
        point.story_point = Some(2);
        assert!(
            state_difference(&expected, &point)
                .unwrap()
                .contains("story point")
        );
    }

    fn selected(worksheet: &str) -> SelectionState {
        SelectionState {
            worksheet: worksheet.into(),
            tables: Vec::new(),
            failure: None,
        }
    }

    #[test]
    fn a_reload_may_restore_other_saved_selections_but_nothing_else() {
        let mut baseline = state();
        baseline.selections = vec![selected("Sparkline (2)"), selected("Kpi")];
        // A later load restores one saved selection fewer and one more, as on the project
        // management dashboard.
        let mut reloaded = state();
        reloaded.selections = vec![selected("Kpi"), selected("Kpi (5)")];
        assert_eq!(
            reload_difference(&baseline, &reloaded),
            Ok(vec!["Sparkline (2)".to_owned(), "Kpi (5)".to_owned()])
        );
        assert_eq!(
            reload_difference(&baseline, &baseline.clone()),
            Ok(Vec::new())
        );

        // A filter that differs is never a load's variation: an action's filter is held there.
        let mut filtered = reloaded.clone();
        filtered.filters[0].filters =
            FilterCapture::Failed(Failure::new(FailureReason::Timeout, "slow"));
        assert!(
            reload_difference(&baseline, &filtered)
                .unwrap_err()
                .contains("`W`")
        );
        let mut parameter = reloaded;
        parameter.parameters[0].value = DataValue::new(NativeValue::Number(2.into()), "2");
        assert!(
            reload_difference(&baseline, &parameter)
                .unwrap_err()
                .contains("holds `2`")
        );
    }
}
