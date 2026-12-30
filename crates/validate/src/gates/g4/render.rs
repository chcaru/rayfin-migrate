//! Rendering a built app in a headless browser and reading what it drew.
//!
//! The app's fixture build is served from 127.0.0.1 and each dashboard is opened in its own tab
//! (`fixture.html#<dashboard id>`) with a viewport 100 px larger than the dashboard, so that the
//! page's padding never squeezes it. If the links above still push its foot out, the viewport is
//! made longer for the screenshots alone. The harness waits until every chart the app draws has
//! rendered or failed, the fonts are loaded and the zones have stopped moving, then reads the
//! probe snapshot (`__rfmProbe.snapshot({ seen: true })`, see `packages/kit/src/probe.ts`: every
//! drawn item says whether a viewer can see it), every zone's
//! rectangle relative to the dashboard and its text, and every error and warning the page logged.
//! When asked, it then reads the rendered-view evidence (`__rfmProbe.evidence()`, the shapes
//! Tableau's evidence reader produces) and takes screenshots of the dashboard element at scale 1:
//! one as shown, and one with only what the charts paint as marks (`__rfmProbe.isolateMarks`),
//! which is what Tableau's mark colours are counted on.
//!
//! In live mode ([`render_with`] with a [`LiveEndpoint`]) the same build is opened as
//! `fixture.html?data=live#<dashboard id>` and the server also answers the app's queries at
//! [`LIVE_ENDPOINT`](super::live::LIVE_ENDPOINT).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rfm_ir::app::{AppInput, ZoneRender};
use rfm_ir::gates::{CpuLoad, PixelRect, SheetLayer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::live::LiveEndpoint;
use super::load::CpuMeter;
use super::serve::StaticServer;
use crate::gates::g6::{FRONTEND, read_source_map};
use crate::oracle::cdp::{Cdp, CdpError, Subscription};
use crate::oracle::{Browser, LaunchOptions};

/// How long a dashboard may take to settle.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a live dashboard may take to settle while the endpoint is still running a query for
/// it: past the client's own limit of a query, every attempt and throttling pause included
/// (`rfm_fabric::dax::DEFAULT_QUERY_LIMIT`, 120 s).
const LIVE_SETTLE_TIMEOUT: Duration = Duration::from_secs(150);
/// The longest a live dashboard is waited for, however steadily its queries are answered.
const LIVE_SETTLE_CAP: Duration = Duration::from_secs(300);
/// How long a settle wait lasts before the machine's load is measured.
const METER_AFTER: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(150);
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// How many times a dashboard is read again after a DevTools command got no answer.
const RENDER_RETRIES: usize = 1;

/// What to render.
#[derive(Debug, Clone)]
pub struct RenderOptions<'a> {
    /// The assembly input the app was generated from.
    pub input: &'a AppInput,
    /// The app's root; its fixture build is `packages/frontend/dist-fixture`.
    pub app: PathBuf,
    /// Whether the fixture build succeeded; when not, nothing is rendered.
    pub built: bool,
    /// Whether to read each dashboard's rendered-view evidence, with the screenshot its mark
    /// colours are counted on ([`DashboardRender::evidence`], [`DashboardRender::marks`]).
    pub evidence: bool,
    /// Whether to take a screenshot of each dashboard ([`DashboardRender::screenshot`]).
    pub screenshot: bool,
}

/// What the browser showed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Render {
    /// Why nothing could be rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The library layer each sheet landed on, from the app's source map.
    pub sheets: Vec<SheetLayer>,
    /// One entry per dashboard, in the input's order.
    pub dashboards: Vec<DashboardRender>,
}

/// One dashboard as the browser showed it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardRender {
    /// Dashboard name.
    pub dashboard: String,
    /// The dashboard element's id.
    pub dom_id: String,
    /// Why the dashboard could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Whether everything settled before the timeout.
    pub settled: bool,
    /// Whether the page's queries were sent to the live endpoint (`?data=live`) rather than
    /// answered from fixtures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
    /// Queries a component asked for and had not drawn or failed when the page was read, by
    /// name (once per component waiting).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
    /// What else kept the page from settling when it was last read: its fonts' status, expected
    /// charts absent from the snapshot, zones that moved since the read before. Empty once settled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsettled: Vec<String>,
    /// The probe snapshot. Once the page has settled it is read with `seen` (probe version 12):
    /// each drawn item then says whether a viewer can see it, and the gates do not count one that
    /// cannot.
    pub snapshot: Value,
    /// Why the settled page's snapshot could not be read with `seen` (the probe threw): its items
    /// are judged as drawn, as with a probe that does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_failure: Option<String>,
    /// The zones by DOM id.
    pub zones: BTreeMap<String, RenderedZone>,
    /// Errors and warnings the page logged, in order, with the server's origin removed.
    pub console: Vec<String>,
    /// The first exception the page did not catch while it loaded and was read, when any: a page
    /// that threw (its line is in `console` too). A dashboard whose page threw shows less than it
    /// should, and its missing zones follow from this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threw: Option<String>,
    /// The queries whose last outcome on the page was a failure (the state probe's `failed`
    /// events), in the order they first ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<FailedQuery>,
    /// The rendered-view evidence (see `packages/kit/src/probe.ts`), when asked for and read;
    /// null otherwise.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub evidence: Value,
    /// Why the evidence or a screenshot asked for could not be taken.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_failures: Vec<String>,
    /// Why an earlier attempt to read this dashboard was discarded and the page opened again
    /// (a DevTools command that got no answer, as on a saturated machine).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retried: Vec<String>,
    /// Where the time to read this dashboard went.
    #[serde(default)]
    pub timing: RenderTiming,
    /// A PNG of the dashboard element as shown, at scale 1.
    #[serde(skip)]
    pub screenshot: Option<Vec<u8>>,
    /// A PNG of the same rectangle showing only what the charts paint as marks, on a transparent
    /// background.
    #[serde(skip)]
    pub marks: Option<Vec<u8>>,
}

/// Where the time to read one dashboard went, in milliseconds. The phases are those of the last
/// attempt; `total_ms` includes the attempts discarded before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderTiming {
    /// Opening a tab and navigating until the page's load event (or the wait for it ended).
    pub load_ms: u64,
    /// From the load until the page settled, or until the settle wait gave up.
    pub settle_ms: u64,
    /// How many times the page was read while waiting for it to settle.
    pub reads: u32,
    /// Taking the evidence and screenshots from the settled page.
    pub read_ms: u64,
    /// Everything, from the first attempt's tab to the console drained.
    pub total_ms: u64,
    /// How long the page had made no progress when the settle wait ended. On live data progress
    /// is the endpoint receiving or answering a call, or fewer queries pending on the page; on
    /// fixtures there is none, and this is the whole wait.
    #[serde(default)]
    pub stalled_ms: u64,
    /// Whether the settle wait ended at its overall cap (300 s) while the page was
    /// still making progress.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub capped: bool,
    /// How busy the machine was during the settle wait, measured once it had lasted 5 s; absent for a page that settled sooner or where it cannot be measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuLoad>,
}

/// A query that failed on the page (the state probe's `failed` event).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedQuery {
    /// The query module's name.
    pub name: String,
    /// The error the sheet shows.
    pub message: String,
    /// One of the query's guards (DAX's `ERROR(…)`) refused it in this state.
    #[serde(default)]
    pub refused: bool,
}

/// One zone element as rendered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderedZone {
    /// Its rectangle relative to the dashboard element.
    pub rect: PixelRect,
    /// Its text content.
    pub text: String,
    /// It holds an "unsupported" placeholder.
    pub placeholder: bool,
}

/// Renders every dashboard of the app in fixture mode.
#[must_use]
pub fn render(options: &RenderOptions<'_>) -> Render {
    render_with(options, None)
}

/// Renders every dashboard of the app, in live mode when `live` is given: every query goes to the
/// endpoint, which runs it on the model.
#[must_use]
pub fn render_with(options: &RenderOptions<'_>, live: Option<&Arc<LiveEndpoint>>) -> Render {
    let pages = options
        .input
        .dashboards
        .iter()
        .map(|dashboard| dashboard.page_spec().map(|page| (dashboard, page)))
        .collect::<Result<Vec<_>, _>>();
    let pages = match pages {
        Ok(pages) => pages,
        Err(error) => {
            return Render {
                failure: Some(error.to_string()),
                ..Render::default()
            };
        }
    };
    if !options.built {
        return Render {
            failure: Some("the fixture build did not succeed".into()),
            ..Render::default()
        };
    }
    let dist = options.app.join(FRONTEND).join("dist-fixture");
    if !dist.join("fixture.html").is_file() {
        return Render {
            failure: Some(format!("{FRONTEND}/dist-fixture/fixture.html is missing")),
            ..Render::default()
        };
    }
    let sheets = read_source_map(&options.app)
        .map(|(_, sheets)| sheets)
        .unwrap_or_default();
    let charts = expected_charts(options.input, &sheets);
    let server = match StaticServer::start_with(&dist, live.map(LiveEndpoint::api)) {
        Ok(server) => server,
        Err(error) => {
            return Render {
                failure: Some(format!("cannot serve the fixture build: {error}")),
                ..Render::default()
            };
        }
    };
    let browser = match Browser::launch(&LaunchOptions::default()) {
        Ok(browser) => browser,
        Err(error) => {
            return Render {
                failure: Some(format!("cannot start a browser: {error}")),
                ..Render::default()
            };
        }
    };
    let origin = server.origin();
    let dashboards = pages
        .into_iter()
        .map(|(dashboard, page)| {
            let size = page.size;
            let expected = dashboard_charts(dashboard, &charts);
            let fresh = || DashboardRender {
                dashboard: dashboard.name.clone(),
                dom_id: dashboard.dom_id.clone(),
                live: live.is_some(),
                ..DashboardRender::default()
            };
            let url = page_url(&origin, &dashboard.dom_id, live.is_some());
            let viewport = (size.width + 100, size.height + 100);
            let take = Take {
                evidence: options.evidence,
                screenshot: options.screenshot,
            };
            let mut retried = Vec::new();
            let began = Instant::now();
            let mut out = loop {
                let mut out = fresh();
                match observe_with(
                    browser.cdp(),
                    &url,
                    viewport,
                    &expected,
                    live.map(|e| &**e),
                    take,
                    &mut out,
                ) {
                    Ok(_) => break out,
                    // One more attempt in a new tab: a command the browser did not answer is a
                    // stall of the machine, not a property of the page.
                    Err(error @ CdpError::Timeout { .. }) if retried.len() < RENDER_RETRIES => {
                        retried.push(error.to_string());
                    }
                    Err(error) => {
                        out.failure = Some(error.to_string());
                        break out;
                    }
                }
            };
            out.retried = retried;
            out.timing.total_ms = millis(began);
            for line in &mut out.console {
                *line = line.replace(&origin, "");
            }
            out
        })
        .collect();
    drop(browser);
    drop(server);
    Render {
        failure: None,
        sheets,
        dashboards,
    }
}

/// The page that shows one dashboard, in fixture or live mode.
pub(crate) fn page_url(origin: &str, dom_id: &str, live: bool) -> String {
    let query = if live { "?data=live" } else { "" };
    format!("{origin}/fixture.html{query}#{dom_id}")
}

/// The chart ids a dashboard's sheet zones draw with the chart grammar when it opens, each with the
/// query module its sheet reads.
pub(crate) fn dashboard_charts<'a>(
    dashboard: &rfm_ir::app::DashboardModule,
    charts: &'a BTreeMap<String, (String, String)>,
) -> BTreeMap<&'a str, &'a str> {
    dashboard
        .zones
        .iter()
        .filter(|zone| super::hidden_by(dashboard, zone).is_none())
        .filter_map(|zone| match &zone.content {
            ZoneRender::Sheet { sheet, .. } => charts.get(sheet.as_str()),
            _ => None,
        })
        .map(|(chart, query)| (chart.as_str(), query.as_str()))
        .collect()
}

/// The chart ids of the sheets drawn with the chart grammar (directly or by a composite built on
/// it), each with the query module its sheet reads, by sheet id.
pub(crate) fn expected_charts(
    input: &AppInput,
    sheets: &[SheetLayer],
) -> BTreeMap<String, (String, String)> {
    let charted: BTreeSet<&str> = sheets
        .iter()
        .filter(|s| s.draws_chart())
        .map(|s| s.sheet.as_str())
        .collect();
    input
        .sheets
        .iter()
        .filter(|sheet| charted.contains(sheet.name.as_str()))
        .map(|sheet| {
            (
                sheet.id.as_str().to_owned(),
                (sheet.dom_id.clone(), sheet.query.clone()),
            )
        })
        .collect()
}

/// Reads the page; the expression returns `null` until the probe and the dashboard exist.
const READ_PAGE: &str = r"(() => {
  const probe = globalThis.__rfmProbe;
  const dashboard = document.querySelector(`[data-rfm-dashboard='${DOM_ID}']`);
  if (!probe || !dashboard) return null;
  const origin = dashboard.getBoundingClientRect();
  const zones = {};
  for (const element of dashboard.querySelectorAll('[data-rfm-zone]')) {
    const r = element.getBoundingClientRect();
    zones[element.getAttribute('data-rfm-zone')] = {
      rect: { x: r.left - origin.left, y: r.top - origin.top, width: r.width, height: r.height },
      text: element.textContent ?? '',
      placeholder: element.querySelector('[data-rfm-unsupported]') !== null,
    };
  }
  const marks = performance.getEntriesByType('mark')
    .filter((m) => m.name.startsWith('rfm:'))
    .map((m) => [m.name, m.startTime]);
  // Queries a component asked for and has not drawn or failed yet (the state probe's log; a
  // legend runs its sheet's query itself, so charts alone do not say the page is complete).
  // A query whose last outcome is a failure is a sheet error. One that failed, was not served or
  // is not written yet has ended: its sheet shows that instead of a chart.
  const open = new Map();
  const last = new Map();
  for (const e of globalThis.__rfmState?.events() ?? []) {
    const key = `${e.name}\n${e.text}`;
    if (e.event === 'issued') open.set(key, (open.get(key) ?? 0) + 1);
    else if (e.event === 'drawn' || e.event === 'failed') {
      open.set(key, (open.get(key) ?? 0) - 1);
      last.set(e.name, e);
    } else if (e.event === 'unserved' || e.event === 'unwritten') last.set(e.name, e);
  }
  const pending = [...open].filter(([, n]) => n > 0).map(([k]) => k.split('\n')[0]);
  const failed = [...last.values()]
    .filter((e) => e.event === 'failed')
    .map((e) => ({ name: e.name, message: String(e.message ?? ''), refused: e.refused === true }));
  const ended = [...last.values()]
    .filter((e) => e.event === 'failed' || e.event === 'unserved' || e.event === 'unwritten')
    .map((e) => e.name);
  return { snapshot: probe.snapshot(), zones, fonts: document.fonts.status, marks, pending, failed, ended };
})()";

/// Reads the snapshot once more, saying of each drawn item whether a viewer can see it
/// (`snapshot({ seen: true })`, probe version 12). `null` from a probe that does not know it.
const READ_SEEN: &str = r"(() => {
  const probe = globalThis.__rfmProbe;
  if (!probe) return null;
  const snapshot = probe.snapshot({ seen: true });
  return snapshot && snapshot.seen === true ? snapshot : null;
})()";

#[derive(Debug, Deserialize)]
struct Page {
    snapshot: Value,
    zones: BTreeMap<String, RenderedZone>,
    fonts: String,
    #[serde(default)]
    marks: Vec<(String, f64)>,
    #[serde(default)]
    pending: Vec<String>,
    #[serde(default)]
    failed: Vec<FailedQuery>,
    /// The queries whose last outcome was a failure, a refusal to serve or no text to send: final
    /// until the state changes, which issues them again.
    #[serde(default)]
    ended: Vec<String>,
}

/// What to take from a settled page besides the snapshot.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Take {
    evidence: bool,
    screenshot: bool,
}

/// Opens `url` in a new tab and reads the page until it settles (or the timeout passes). Returns
/// the page's stage marks (`rfm:…`, milliseconds from navigation start) as last read. With `live`,
/// a page whose endpoint is still answering is waited for longer.
pub(crate) fn observe(
    cdp: &Arc<Cdp>,
    url: &str,
    viewport: (i64, i64),
    charts: &BTreeMap<&str, &str>,
    live: Option<&LiveEndpoint>,
    out: &mut DashboardRender,
) -> Result<Vec<(String, f64)>, CdpError> {
    observe_with(cdp, url, viewport, charts, live, Take::default(), out)
}

/// [`observe`], then takes the evidence and screenshots asked for.
fn observe_with(
    cdp: &Arc<Cdp>,
    url: &str,
    (width, height): (i64, i64),
    charts: &BTreeMap<&str, &str>,
    live: Option<&LiveEndpoint>,
    take: Take,
    out: &mut DashboardRender,
) -> Result<Vec<(String, f64)>, CdpError> {
    let mut marks = Vec::new();
    let opened = Instant::now();
    let tab = Tab::open(cdp)?;
    let console = tab
        .cdp
        .subscribe(Some(&tab.session), "Runtime.consoleAPICalled");
    let exceptions = tab
        .cdp
        .subscribe(Some(&tab.session), "Runtime.exceptionThrown");
    let log = tab.cdp.subscribe(Some(&tab.session), "Log.entryAdded");
    let loaded = tab.cdp.subscribe(Some(&tab.session), "Page.loadEventFired");
    for method in ["Page.enable", "Runtime.enable", "Log.enable"] {
        tab.call(method, json!({}))?;
    }
    tab.call(
        "Emulation.setDeviceMetricsOverride",
        json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
    )?;
    tab.call("Page.navigate", json!({ "url": url }))?;
    let _ = loaded.next(SETTLE_TIMEOUT);
    out.timing.load_ms = millis(opened);

    let expression = READ_PAGE.replace("${DOM_ID}", &out.dom_id.replace('\'', "\\'"));
    let started = Instant::now();
    let mut wait = SettleWait::default();
    let mut meter = None;
    let mut previous: Option<BTreeMap<String, RenderedZone>> = None;
    loop {
        out.timing.reads += 1;
        let result = tab.call(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )?;
        let page = serde_json::from_value::<Option<Page>>(result["result"]["value"].clone())
            .ok()
            .flatten();
        if let Some(page) = page {
            let settled = page.fonts == "loaded"
                && charts_settled(&page.snapshot, charts, &page.ended)
                && page.pending.is_empty()
                && previous.as_ref() == Some(&page.zones);
            out.unsettled = if settled {
                Vec::new()
            } else {
                unsettled_by(&page, charts, previous.as_ref())
            };
            out.snapshot = page.snapshot;
            marks = page.marks;
            out.pending = page.pending;
            out.failed = page.failed;
            previous = Some(page.zones.clone());
            out.zones = page.zones;
            if settled {
                out.settled = true;
                break;
            }
        }
        let elapsed = started.elapsed();
        if meter.is_none() && elapsed > METER_AFTER {
            meter = Some(CpuMeter::start());
        }
        let progress = live.map(|e| (e.activity(), out.pending.len()));
        let answering = live.is_some_and(LiveEndpoint::answering);
        if let Some(stop) = wait.after(elapsed, progress, answering) {
            out.timing.capped = stop == Stop::Capped;
            break;
        }
        std::thread::sleep(POLL);
    }
    out.timing.settle_ms = millis(started);
    out.timing.stalled_ms = u64::try_from(
        started
            .elapsed()
            .saturating_sub(wait.last_progress)
            .as_millis(),
    )
    .unwrap_or(u64::MAX);
    out.timing.cpu = meter.and_then(CpuMeter::finish);
    if out.settled {
        read_seen(&tab, out)?;
    }
    if take.evidence || take.screenshot {
        let reading = Instant::now();
        capture(&tab, take, out)?;
        out.timing.read_ms = millis(reading);
    }
    out.threw = drain(&console, &exceptions, &log, &mut out.console);
    out.timing.total_ms = millis(opened);
    Ok(marks)
}

fn millis(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Why a settle wait ended without the page settling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// Nothing progressed for the settle limit.
    Stalled,
    /// The overall cap passed.
    Capped,
}

/// When to stop waiting for a page to settle. The limit runs from the page's last progress: on
/// live data the endpoint receiving or answering a call, or fewer queries pending on the page,
/// so that a page whose queries are queued in the browser behind slow ones is waited for while
/// they move, up to [`LIVE_SETTLE_CAP`] overall. On fixtures nothing counts as progress, and the
/// limit runs from the start. The limit is [`SETTLE_TIMEOUT`], or [`LIVE_SETTLE_TIMEOUT`] while
/// the endpoint has a call with the model (an answer known to be coming: throttled, or a slow
/// model).
#[derive(Debug, Default)]
struct SettleWait {
    /// When the page last progressed, from the start of the wait.
    last_progress: Duration,
    /// The endpoint's activity and the page's pending queries at the last read.
    seen: Option<(u64, usize)>,
}

impl SettleWait {
    /// After a read `elapsed` into the wait, with the endpoint's activity and the page's pending
    /// queries (none on fixtures), and whether the endpoint has a call with the model: whether to
    /// stop.
    fn after(
        &mut self,
        elapsed: Duration,
        progress: Option<(u64, usize)>,
        answering: bool,
    ) -> Option<Stop> {
        if let Some((activity, pending)) = progress {
            let moved = self
                .seen
                .is_none_or(|(was, waiting)| activity != was || pending < waiting);
            if moved {
                self.last_progress = elapsed;
            }
            self.seen = Some((activity, pending));
        }
        let limit = if answering {
            LIVE_SETTLE_TIMEOUT
        } else {
            SETTLE_TIMEOUT
        };
        if elapsed.saturating_sub(self.last_progress) > limit {
            Some(Stop::Stalled)
        } else if elapsed > LIVE_SETTLE_CAP {
            Some(Stop::Capped)
        } else {
            None
        }
    }
}

/// Replaces the settled page's snapshot with one that says of each item whether it can be seen
/// (only the drawn items' `hidden` and the snapshot's `seen` are new: the page has settled). A
/// probe that does not know it leaves the snapshot as read; one that throws is recorded in
/// [`DashboardRender::seen_failure`]. Only a closed connection is an error.
fn read_seen(tab: &Tab, out: &mut DashboardRender) -> Result<(), CdpError> {
    let result = tab.call(
        "Runtime.evaluate",
        json!({ "expression": READ_SEEN, "returnByValue": true }),
    )?;
    if let Some(details) = result.get("exceptionDetails") {
        out.seen_failure = Some(
            details["exception"]["description"]
                .as_str()
                .or_else(|| details["text"].as_str())
                .unwrap_or("the probe threw")
                .to_owned(),
        );
        return Ok(());
    }
    let snapshot = &result["result"]["value"];
    if snapshot["seen"] == Value::Bool(true) {
        out.snapshot = snapshot.clone();
    }
    Ok(())
}

/// Reads the evidence and takes the screenshots `take` asks for from a settled page. A failure
/// is recorded in [`DashboardRender::evidence_failures`]; only a closed connection is an error.
/// It may leave the viewport longer, so nothing reads the page's layout after it.
fn capture(tab: &Tab, take: Take, out: &mut DashboardRender) -> Result<(), CdpError> {
    let selector = format!("[data-rfm-dashboard='{}']", out.dom_id.replace('\'', "\\'"));
    let selector_js = serde_json::to_string(&selector).unwrap_or_default();
    let evaluate = |expression: String| -> Result<Result<Value, String>, CdpError> {
        let result = tab.call(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )?;
        Ok(match result.get("exceptionDetails") {
            Some(details) => Err(details["exception"]["description"]
                .as_str()
                .or_else(|| details["text"].as_str())
                .unwrap_or("exception")
                .to_owned()),
            None => Ok(result["result"]["value"].clone()),
        })
    };
    if take.evidence {
        match evaluate(format!("globalThis.__rfmProbe.evidence({selector_js})"))? {
            Ok(value) if value.is_object() => out.evidence = value,
            Ok(_) => out
                .evidence_failures
                .push("the probe has no rendered-view evidence (version 6 or later)".into()),
            Err(message) => out
                .evidence_failures
                .push(format!("reading the evidence failed: {message}")),
        }
    }
    // The dashboard in the viewport, the row it ends at, and the viewport's size.
    let placed = || -> Result<Option<(PixelRect, i64, i64, i64)>, CdpError> {
        let read = evaluate(format!(
            "(() => {{ const r = document.querySelector({selector_js})?.getBoundingClientRect(); \
             return r ? [{{ x: r.left, y: r.top, width: r.width, height: r.height }}, \
             Math.ceil(r.bottom), innerWidth, innerHeight] : null; }})()"
        ))?;
        Ok(read.ok().and_then(|r| serde_json::from_value(r).ok()))
    };
    let mut at = placed()?;
    // Nothing below the viewport is painted. The viewport is made to end at the dashboard's foot,
    // not at the page's: the app's padding below keeps the page scrolling, so nothing moves.
    if let Some((_, foot, width, height)) = at
        && foot > height
    {
        tab.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": width, "height": foot, "deviceScaleFactor": 1, "mobile": false }),
        )?;
        at = placed()?;
    }
    let Some((rect, foot, _, height)) = at else {
        out.evidence_failures
            .push("the dashboard element is not in the page".into());
        return Ok(());
    };
    if foot > height {
        out.evidence_failures
            .push("the dashboard does not fit the viewport".into());
        return Ok(());
    }
    if take.screenshot {
        match screenshot(tab, rect)? {
            Ok(png) => out.screenshot = Some(png),
            Err(message) => out.evidence_failures.push(message),
        }
    }
    if take.evidence {
        if let Err(message) = evaluate("globalThis.__rfmProbe.isolateMarks(true)".into())? {
            out.evidence_failures
                .push(format!("isolating the marks failed: {message}"));
            return Ok(());
        }
        // The page is transparent once isolated; the browser paints white behind it unless told
        // otherwise, and that white would count as the marks' colour.
        tab.call(
            "Emulation.setDefaultBackgroundColorOverride",
            json!({ "color": { "r": 0, "g": 0, "b": 0, "a": 0 } }),
        )?;
        // Without two animation frames here, the pictures of two runs of one page could differ by a
        // few pixels. The timer ends the wait on a page that draws no frame.
        tab.call(
            "Runtime.evaluate",
            json!({
                "expression": "new Promise(resolve => { \
                    const timer = setTimeout(() => resolve(false), 500); \
                    requestAnimationFrame(() => requestAnimationFrame(() => { \
                        clearTimeout(timer); resolve(true); \
                    })); })",
                "awaitPromise": true, "returnByValue": true
            }),
        )?;
        let shot = screenshot(tab, rect)?;
        tab.call("Emulation.setDefaultBackgroundColorOverride", json!({}))?;
        evaluate("globalThis.__rfmProbe.isolateMarks(false)".into())?.ok();
        match shot {
            Ok(png) => out.marks = Some(png),
            Err(message) => out.evidence_failures.push(message),
        }
    }
    Ok(())
}

/// How many screenshots to take, at most, until two in a row are identical.
const SCREENSHOT_ATTEMPTS: usize = 5;

/// A PNG of `rect` (viewport coordinates) at scale 1, once two in a row are identical.
fn screenshot(tab: &Tab, rect: PixelRect) -> Result<Result<Vec<u8>, String>, CdpError> {
    let params = json!({
        "format": "png",
        "clip": { "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height, "scale": 1 },
        "captureBeyondViewport": false,
    });
    let mut previous: Option<Vec<u8>> = None;
    for attempt in 0..SCREENSHOT_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(POLL);
        }
        let result = match tab.call("Page.captureScreenshot", params.clone()) {
            Ok(result) => result,
            Err(error @ CdpError::Closed(_)) => return Err(error),
            Err(error) => return Ok(Err(format!("the screenshot failed: {error}"))),
        };
        let Some(bytes) = result["data"]
            .as_str()
            .and_then(crate::oracle::decode_base64)
        else {
            return Ok(Err("the screenshot is not base64".into()));
        };
        if previous.as_ref() == Some(&bytes) {
            return Ok(Ok(bytes));
        }
        previous = Some(bytes);
    }
    Ok(Err(format!(
        "the dashboard kept changing: no two of {SCREENSHOT_ATTEMPTS} screenshots in a row were identical"
    )))
}

/// What keeps a page from settling besides pending charts and queries: its fonts, the expected
/// charts the snapshot does not have although their queries have not ended, and zones that moved
/// since the read before.
fn unsettled_by(
    page: &Page,
    expected: &BTreeMap<&str, &str>,
    previous: Option<&BTreeMap<String, RenderedZone>>,
) -> Vec<String> {
    let mut why = Vec::new();
    if page.fonts != "loaded" {
        why.push(format!("its fonts were {}", page.fonts));
    }
    let present: BTreeSet<&str> = page.snapshot["charts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["id"].as_str())
        .collect();
    let absent: Vec<&str> = expected
        .iter()
        .filter(|(chart, query)| {
            !present.contains(*chart) && !page.ended.iter().any(|e| e == *query)
        })
        .map(|(&chart, _)| chart)
        .collect();
    if !absent.is_empty() {
        why.push(format!("charts {} were not on the page", absent.join(", ")));
    }
    if previous != Some(&page.zones) {
        why.push("its zones were still moving".to_owned());
    }
    why
}

/// Every expected chart is in the snapshot or its query has ended (its sheet shows the failure or
/// the refusal to serve instead, which is final), and no chart is pending.
fn charts_settled(snapshot: &Value, expected: &BTreeMap<&str, &str>, ended: &[String]) -> bool {
    let charts = snapshot["charts"].as_array().map_or(&[][..], Vec::as_slice);
    let present: BTreeSet<&str> = charts.iter().filter_map(|c| c["id"].as_str()).collect();
    expected
        .iter()
        .all(|(chart, query)| present.contains(chart) || ended.iter().any(|e| e == query))
        && charts.iter().all(|c| c["status"] != "pending")
}

/// Appends the page's errors and warnings to `out` in the order logged; returns the first
/// uncaught exception's text, when the page threw.
fn drain(
    console: &Subscription,
    exceptions: &Subscription,
    log: &Subscription,
    out: &mut Vec<String>,
) -> Option<String> {
    let mut entries: Vec<(f64, String)> = Vec::new();
    let mut threw: Option<(f64, String)> = None;
    while let Some(event) = console.next(Duration::ZERO) {
        let level = event["type"].as_str().unwrap_or_default();
        let level = match level {
            "error" | "assert" => "error",
            "warning" | "warn" => "warning",
            _ => continue,
        };
        let text: Vec<String> = event["args"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|arg| {
                arg["value"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| arg["description"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| arg["value"].to_string())
            })
            .collect();
        entries.push((
            event["timestamp"].as_f64().unwrap_or_default(),
            format!("console {level}: {}", text.join(" ")),
        ));
    }
    while let Some(event) = exceptions.next(Duration::ZERO) {
        let details = &event["exceptionDetails"];
        let text = details["exception"]["description"]
            .as_str()
            .or_else(|| details["text"].as_str())
            .unwrap_or("exception");
        let at = event["timestamp"].as_f64().unwrap_or_default();
        if threw.as_ref().is_none_or(|(first, _)| at < *first) {
            threw = Some((at, text.to_owned()));
        }
        entries.push((at, format!("uncaught exception: {text}")));
    }
    while let Some(event) = log.next(Duration::ZERO) {
        let entry = &event["entry"];
        let level = entry["level"].as_str().unwrap_or_default();
        if level != "error" && level != "warning" {
            continue;
        }
        let mut text = format!(
            "{} {level}: {}",
            entry["source"].as_str().unwrap_or("log"),
            entry["text"].as_str().unwrap_or_default()
        );
        if let Some(url) = entry["url"].as_str().filter(|u| !u.is_empty()) {
            text.push_str(&format!(" ({url})"));
        }
        entries.push((entry["timestamp"].as_f64().unwrap_or_default(), text));
    }
    entries.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.extend(entries.into_iter().map(|(_, text)| text));
    threw.map(|(_, text)| text)
}

/// A tab attached through a flattened DevTools session; closed on drop.
pub(crate) struct Tab {
    cdp: Arc<Cdp>,
    target: String,
    session: String,
}

impl Tab {
    pub(crate) fn open(cdp: &Arc<Cdp>) -> Result<Self, CdpError> {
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

    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.cdp
            .call(Some(&self.session), method, params, CALL_TIMEOUT)
    }

    pub(crate) fn navigate(&self, url: &str, viewport: (u32, u32)) -> Result<(), CdpError> {
        let loaded = self
            .cdp
            .subscribe(Some(&self.session), "Page.loadEventFired");
        self.call("Page.enable", json!({}))?;
        self.call("Runtime.enable", json!({}))?;
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": viewport.0, "height": viewport.1, "deviceScaleFactor": 1, "mobile": false }),
        )?;
        self.call("Page.navigate", json!({ "url": url }))?;
        let _ = loaded.next(SETTLE_TIMEOUT);
        Ok(())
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
    use crate::gates::evidence::similarity::Image;

    #[test]
    fn marks_capture_waits_after_isolation_and_background_override() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            let picture = |data| ("Page.captureScreenshot", "", false, json!({ "data": data }));
            let mut backgrounds = [
                json!({ "color": { "r": 0, "g": 0, "b": 0, "a": 0 } }),
                json!({}),
            ]
            .into_iter();
            for (method, expression, await_promise, result) in [
                (
                    "Runtime.evaluate",
                    ".evidence(",
                    false,
                    json!({ "result": { "value": {} } }),
                ),
                (
                    "Runtime.evaluate",
                    "getBoundingClientRect",
                    false,
                    json!({ "result": { "value": [{ "x": 0, "y": 0, "width": 2, "height": 2 }, 2, 2, 2] } }),
                ),
                picture("AA=="),
                picture("AA=="),
                ("Runtime.evaluate", "isolateMarks(true)", false, json!({})),
                (
                    "Emulation.setDefaultBackgroundColorOverride",
                    "",
                    false,
                    json!({}),
                ),
                (
                    "Runtime.evaluate",
                    "resolve(false), 500); requestAnimationFrame(() => requestAnimationFrame(",
                    true,
                    json!({ "result": { "value": true } }),
                ),
                picture("AQ=="),
                picture("AQ=="),
                (
                    "Emulation.setDefaultBackgroundColorOverride",
                    "",
                    false,
                    json!({}),
                ),
                ("Runtime.evaluate", "isolateMarks(false)", false, json!({})),
                ("Target.closeTarget", "", false, json!({})),
            ] {
                let message = socket.read().unwrap();
                let request: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                assert_eq!(
                    request["method"], method,
                    "expected {method} ({expression}) next, got {request}"
                );
                let params = &request["params"];
                assert!(
                    params["expression"]
                        .as_str()
                        .unwrap_or("")
                        .contains(expression),
                    "expected {expression} in {request}"
                );
                assert_eq!(
                    params["awaitPromise"].as_bool().unwrap_or(false),
                    await_promise,
                    "{request}"
                );
                if method == "Emulation.setDefaultBackgroundColorOverride" {
                    assert_eq!(*params, backgrounds.next().unwrap());
                }
                socket
                    .send(tungstenite::Message::text(
                        json!({ "id": request["id"], "result": result }).to_string(),
                    ))
                    .unwrap();
            }
        });
        let cdp = Arc::new(
            Cdp::connect(&format!("ws://{addr}/devtools/browser/fake"), CALL_TIMEOUT).unwrap(),
        );
        let tab = Tab {
            cdp,
            target: "t".into(),
            session: "s".into(),
        };
        let mut out = DashboardRender {
            dom_id: "d".into(),
            ..DashboardRender::default()
        };
        let result = capture(
            &tab,
            Take {
                evidence: true,
                screenshot: true,
            },
            &mut out,
        );
        drop(tab);
        peer.join().unwrap();
        result.unwrap();
        assert!(out.evidence_failures.is_empty());
        assert_eq!(out.screenshot.as_deref(), Some([0].as_slice()));
        assert_eq!(out.marks.as_deref(), Some([1].as_slice()));
    }

    const PICTURE_PAGE: &str = r"<!doctype html><meta charset='utf-8'>
<link rel='icon' href='data:,'>
<style>
html, body { margin: 0; }
main { box-sizing: border-box; min-height: 100vh; display: flex; flex-direction: column;
       align-items: center; gap: 16px; padding: 24px; overflow: auto; }
header { width: 300px; height: 20px; background: magenta; }
.tall header { height: 160px; }
.moves header { height: calc(361px - 100vh); }
.moves main::after, .scrolls main::after { content: ''; flex: none; height: 200px; }
#dashboard { position: relative; flex: none; width: 300px; height: 200px; background: white; }
.growing #dashboard { height: calc(100vh - 59px); }
.stripe { position: absolute; left: 7px; top: 1px; bottom: 1px; width: 1px; background: black; }
.top, .bottom { position: absolute; left: 0; right: 0; height: 1px; }
.top { top: 0; background: red; }
.bottom { bottom: 0; background: blue; }
.isolated #dashboard, .isolated header { background: transparent; }
.isolated .bottom { background: lime; }
</style>
<main><header></header><div id='dashboard' data-rfm-dashboard='d'>
<div class='top'></div><div class='stripe'></div><div class='bottom'></div>
</div></main>
<script>
const html = document.documentElement;
html.classList.add(location.hash.slice(1));
const initialWidth = html.clientWidth;
addEventListener('resize', () => {
  if (html.clientWidth !== initialWidth) console.warn('the scroll bar moved');
  if (['#fits', '#scrolls'].includes(location.hash)) console.warn('a fitting page was resized');
});
globalThis.__rfmProbe = {
  snapshot: (o) => (o?.seen ? { seen: true, height: innerHeight } : {}),
  evidence: () => ({ height: innerHeight }),
  isolateMarks: (on) => html.classList.toggle('isolated', on),
};
</script>";

    fn capture_page(fragment: &str) -> DashboardRender {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), PICTURE_PAGE).unwrap();
        let server = StaticServer::start(dir.path()).unwrap();
        let browser = Browser::launch(&LaunchOptions::default()).expect("a browser");
        let mut out = DashboardRender {
            dom_id: "d".into(),
            ..DashboardRender::default()
        };
        observe_with(
            browser.cdp(),
            &format!("{}/index.html#{fragment}", server.origin()),
            (400, 300),
            &BTreeMap::new(),
            None,
            Take {
                evidence: true,
                screenshot: true,
            },
            &mut out,
        )
        .unwrap();
        assert!(out.settled);
        out
    }

    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn capture_paints_every_row_of_both_pictures() {
        // `moves` ends one row below the viewport, and stands one row higher in the longer one.
        for page in ["tall", "moves"] {
            let out = capture_page(page);
            assert!(
                out.evidence_failures.is_empty(),
                "{page}: {:?}",
                out.evidence_failures
            );
            assert!(out.console.is_empty(), "{page}: {:?}", out.console);
            for (png, bottom, background) in [
                (out.screenshot.as_deref(), [0, 0, 255, 255], [255; 4]),
                (out.marks.as_deref(), [0, 255, 0, 255], [0; 4]),
            ] {
                let image = Image::decode_png(png.expect("a dashboard picture")).unwrap();
                assert_eq!((image.width, image.height), (300, 200));
                for y in 0..image.height {
                    for x in 0..image.width {
                        let expected = match (x, y) {
                            (_, 0) => [255, 0, 0, 255],
                            (_, 199) => bottom,
                            (7, _) => [0, 0, 0, 255],
                            _ => background,
                        };
                        assert_eq!(image.pixel(x, y), expected, "{page}: column {x}, row {y}");
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn capture_reads_evidence_and_cover_in_the_original_viewport() {
        let out = capture_page("tall");
        assert_eq!(out.evidence["height"], 300);
        assert_eq!(out.snapshot["height"], 300);
    }

    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn capture_does_not_resize_when_the_dashboard_fits() {
        // `scrolls` has content below a dashboard that fits.
        for page in ["fits", "scrolls"] {
            let out = capture_page(page);
            assert!(out.console.is_empty(), "{page}: {:?}", out.console);
            assert!(out.screenshot.is_some(), "{page}");
            assert!(out.marks.is_some(), "{page}");
        }
    }

    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn capture_takes_no_picture_of_a_dashboard_that_never_fits() {
        // `growing` ends one row below the viewport, however long it is made.
        let out = capture_page("growing");
        assert!(out.screenshot.is_none() && out.marks.is_none());
        assert_eq!(
            out.evidence_failures,
            ["the dashboard does not fit the viewport"]
        );
    }

    /// A page whose chart draws at once and whose legend's copy of the query answers 1.5 s later,
    /// as a legend running its sheet's query itself does on a slow or throttled model.
    const LATE_LEGEND: &str = r"<!doctype html><html><body><div data-rfm-dashboard='d'>
<div data-rfm-zone='legend-1' id='legend'></div></div><script>
const log = [];
let seq = 0;
const note = (e) => log.push({ ...e, seq: ++seq });
globalThis.__rfmState = { events: () => [...log] };
globalThis.__rfmProbe = { snapshot: () => ({ charts: [{ id: 'c', status: 'rendered' }],
  legend: document.getElementById('legend').textContent }) };
note({ event: 'issued', name: 'q', text: 'EVALUATE T', cached: false });
note({ event: 'issued', name: 'q', text: 'EVALUATE T', cached: false });
note({ event: 'drawn', name: 'q', text: 'EVALUATE T', table: { columns: [], rows: [] } });
if (!location.hash.includes('never')) setTimeout(() => {
  document.getElementById('legend').textContent = '261 to 482';
  note({ event: 'drawn', name: 'q', text: 'EVALUATE T', table: { columns: [], rows: [] } });
}, 1500);
</script></body></html>";

    fn read(fragment: &str) -> DashboardRender {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), LATE_LEGEND).unwrap();
        let server = StaticServer::start(dir.path()).unwrap();
        let browser = Browser::launch(&LaunchOptions::default()).expect("a browser");
        let mut out = DashboardRender {
            dom_id: "d".into(),
            ..DashboardRender::default()
        };
        let url = format!("{}/index.html#{fragment}", server.origin());
        observe(
            browser.cdp(),
            &url,
            (400, 300),
            &BTreeMap::from([("c", "q")]),
            None,
            &mut out,
        )
        .unwrap();
        out
    }

    #[test]
    fn what_kept_a_page_from_settling_is_named() {
        let page = |fonts: &str, charts: Value| Page {
            snapshot: json!({ "charts": charts }),
            zones: BTreeMap::new(),
            fonts: fonts.to_owned(),
            marks: Vec::new(),
            pending: Vec::new(),
            failed: Vec::new(),
            ended: Vec::new(),
        };
        let expected = BTreeMap::from([("a", "qa"), ("b", "qb")]);
        let first = page("loading", json!([{ "id": "a", "status": "rendered" }]));
        assert_eq!(
            unsettled_by(&first, &expected, None),
            [
                "its fonts were loading",
                "charts b were not on the page",
                "its zones were still moving"
            ]
        );
        let drawn = page("loaded", json!([{ "id": "a" }, { "id": "b" }]));
        assert!(unsettled_by(&drawn, &expected, Some(&BTreeMap::new())).is_empty());
    }

    #[test]
    fn a_chart_whose_query_failed_or_was_not_served_does_not_keep_the_page_waiting() {
        let expected = BTreeMap::from([("a", "qa"), ("b", "qb"), ("c", "qc")]);
        let snapshot = json!({ "charts": [{ "id": "a", "status": "rendered" }] });
        let ended = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
        assert!(charts_settled(&snapshot, &expected, &ended(&["qb", "qc"])));
        assert!(!charts_settled(&snapshot, &expected, &ended(&["qb"])));
        let page = Page {
            snapshot,
            zones: BTreeMap::new(),
            fonts: "loaded".to_owned(),
            marks: Vec::new(),
            pending: Vec::new(),
            failed: Vec::new(),
            ended: ended(&["qb"]),
        };
        assert_eq!(
            unsettled_by(&page, &expected, Some(&BTreeMap::new())),
            ["charts c were not on the page"]
        );
    }

    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn a_page_that_threw_and_a_query_whose_last_outcome_is_a_failure_are_named() {
        const THROWS: &str = r"<!doctype html><html><body><div data-rfm-dashboard='d'></div><script>
const log = [];
let seq = 0;
const note = (e) => log.push({ ...e, seq: ++seq });
globalThis.__rfmState = { events: () => [...log] };
globalThis.__rfmProbe = { snapshot: () => ({ charts: [{ id: 'c', status: 'rendered' }] }) };
note({ event: 'issued', name: 'a', text: 'EVALUATE A', cached: false });
note({ event: 'failed', name: 'a', text: 'EVALUATE A', message: 'busy', refused: false });
note({ event: 'issued', name: 'a', text: 'EVALUATE A', cached: false });
note({ event: 'drawn', name: 'a', text: 'EVALUATE A', table: { columns: [], rows: [] } });
note({ event: 'issued', name: 'b', text: 'EVALUATE B', cached: false });
note({ event: 'failed', name: 'b', text: 'EVALUATE B', message: 'refused', refused: true });
setTimeout(() => { throw new Error('a refused default'); }, 0);
</script></body></html>";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), THROWS).unwrap();
        let server = StaticServer::start(dir.path()).unwrap();
        let browser = Browser::launch(&LaunchOptions::default()).expect("a browser");
        let mut out = DashboardRender {
            dom_id: "d".into(),
            ..DashboardRender::default()
        };
        let url = format!("{}/index.html", server.origin());
        // Chart `e` is never drawn: its sheet shows the failure of query `b` instead.
        observe(
            browser.cdp(),
            &url,
            (400, 300),
            &BTreeMap::from([("c", "a"), ("e", "b")]),
            None,
            &mut out,
        )
        .unwrap();
        assert!(out.settled);
        assert!(
            out.threw
                .as_deref()
                .is_some_and(|t| t.contains("a refused default"))
        );
        assert_eq!(
            out.failed,
            [FailedQuery {
                name: "b".into(),
                message: "refused".into(),
                refused: true
            }]
        );
    }

    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn the_page_is_read_only_after_every_query_a_component_asked_for_has_answered() {
        let late = read("late");
        assert!(late.settled);
        assert!(late.pending.is_empty());
        assert_eq!(late.snapshot["legend"], "261 to 482");
        assert_eq!(late.zones["legend-1"].text, "261 to 482");
        // The wait for the late answer is the settle phase's, read by read, and inside the total.
        assert!(late.timing.settle_ms >= 1_400, "{:?}", late.timing);
        assert!(late.timing.reads > 1, "{:?}", late.timing);
        assert!(
            late.timing.total_ms >= late.timing.load_ms + late.timing.settle_ms,
            "{:?}",
            late.timing
        );
        let never = read("never");
        assert!(!never.settled);
        assert_eq!(never.pending, ["q"]);
        assert!(u128::from(never.timing.settle_ms) >= SETTLE_TIMEOUT.as_millis());
    }

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn on_fixtures_the_settle_limit_runs_from_the_start() {
        let mut wait = SettleWait::default();
        assert_eq!(wait.after(S(29), None, false), None);
        assert_eq!(wait.after(S(31), None, false), Some(Stop::Stalled));
    }

    #[test]
    fn on_live_data_the_settle_limit_runs_from_the_last_progress() {
        let mut wait = SettleWait::default();
        assert_eq!(wait.after(S(0), Some((0, 15)), false), None);
        // Calls received and answered, or fewer queries pending, keep the page waited for.
        assert_eq!(wait.after(S(25), Some((4, 15)), false), None);
        assert_eq!(wait.after(S(50), Some((4, 11)), false), None);
        assert_eq!(wait.after(S(79), Some((4, 12)), false), None);
        // More pending, or the same activity, is no progress.
        assert_eq!(wait.after(S(81), Some((4, 12)), false), Some(Stop::Stalled));
        assert_eq!(wait.last_progress, S(50));
        // A call with the model is waited for longer.
        let mut slow = SettleWait::default();
        assert_eq!(slow.after(S(0), Some((1, 1)), true), None);
        assert_eq!(slow.after(S(140), Some((1, 1)), true), None);
        assert_eq!(slow.after(S(140), Some((1, 1)), false), Some(Stop::Stalled));
    }

    #[test]
    fn a_live_page_that_keeps_progressing_is_capped() {
        let mut wait = SettleWait::default();
        let mut stop = None;
        for second in 0..=400 {
            stop = wait.after(S(second), Some((second, 1)), false);
            if stop.is_some() {
                assert_eq!(second, 301);
                break;
            }
        }
        assert_eq!(stop, Some(Stop::Capped));
    }
}
