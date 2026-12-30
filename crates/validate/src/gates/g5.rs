//! Gate G5 (speed): the time from navigation to all visuals drawn.
//!
//! [`measure`] opens each dashboard of the app `runs` times cold (a new browser per run) and `runs`
//! times warm (one browser, one unmeasured load, then a new tab per run), and reads the page's
//! stage marks (see `packages/kit/src/timing.ts`): a load ends at the later of the last expected
//! chart's first `drawn` mark and the last of the dashboard's queries' first `settled` mark, from
//! navigation start. It measures one of three targets ([`G5Target`]):
//!
//! - the fixture build in live mode, every query through the harness's validation endpoint (whose
//!   runner decides whether the query goes to `executeQueries` or to the deployed connector);
//! - the production bundle, served from the loopback interface with the deployed app's runtime
//!   configuration and opened with a signed-in user's session, so that the app's own client calls
//!   the deployed connector;
//! - the deployed site in a browser profile a person signed in with.
//!
//! On the last two it also reads the page's navigation and resource timings, to say where the
//! time of a load goes ([`rfm_ir::gates::G5Stage`]). [`idle_load`] takes, from the production
//! bundle, the first load after the connector has been idle: what a user meets after a pause.
//!
//! [`evaluate`] applies the rule to a measurement against Tableau's time for the view: a series
//! measured by the oracle harness ([`TableauTiming`]) when there is one, else the oracle capture's
//! single load.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use rfm_ir::app::{AppInput, DashboardModule, PageShapeError, SheetModule, ZoneRender};
use rfm_ir::gates::{
    G5_LOAD_CEILING_MS, G5_QUERY_BUDGET_MS, G5_RUNS, G5Check, G5CheckKind, G5Dashboard, G5IdleLoad,
    G5Limit, G5LimitReason, G5Query, G5Reference, G5Report, G5Separate, G5Series, G5Stage,
    GateOutcome, RequestPath, TableauTiming,
};
use rfm_ir::oracle::OracleCapture;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::gates::g4::{
    CallStatus, DashboardRender, Extras, LiveCall, LiveEndpoint, QueryRunner, StaticServer,
    dashboard_charts, expected_charts, hidden_by, observe, page_url,
};
use crate::gates::g6::{FRONTEND, read_source_map};
use crate::oracle::cdp::{Cdp, CdpError};
use crate::oracle::{Browser, LaunchOptions};

/// How long a load may take before it counts as not finished.
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// How the error of a load that drew nothing within [`LOAD_TIMEOUT`] begins: such a load is known
/// to have been slower than the timeout.
const TIMED_OUT: &str = "timed out: ";
/// How often a page's marks are read while it loads.
const POLL: Duration = Duration::from_millis(100);
/// Timeout of one DevTools call.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// The local-storage key under which the app's Rayfin client keeps the signed-in session.
const SESSION_KEY: &str = "authSession";
/// The path at which a Rayfin site serves its runtime configuration.
const RUNTIME_CONFIG: &str = "/rayfin.config.json";

/// What to measure.
pub struct G5Options<'a> {
    /// The assembly input the app was generated from.
    pub input: &'a AppInput,
    /// The app's root (its source map says which charts draw with the chart grammar).
    pub app: PathBuf,
    /// What is loaded, and how the app reaches the model.
    pub target: G5Target<'a>,
    /// Runs per series (the rule asks for [`G5_RUNS`]).
    pub runs: u32,
    /// Loads the app with `?requests=off`: every query sent alone instead of each dashboard's
    /// requests.
    pub requests_off: bool,
}

/// What [`measure`] loads.
pub enum G5Target<'a> {
    /// The fixture build (`packages/frontend/dist-fixture`) in live mode, every query through the
    /// validation endpoint.
    Fixture {
        /// Whether the fixture build succeeded.
        built: bool,
        /// The endpoint the app's queries go to.
        endpoint: &'a Arc<LiveEndpoint>,
    },
    /// The production bundle with the deployed app's runtime configuration.
    Bundle(BundleSite),
    /// The deployed site, signed in.
    Site(SignedInSite),
}

/// A production bundle served from the loopback interface as a static host would serve it
/// (hashed assets cacheable, everything else not), with the deployed app's runtime configuration.
/// Each page starts with `session` in local storage, as a returning signed-in user's would: the
/// session is the one thing put into the browser, and it is what the app itself holds there.
pub struct BundleSite {
    /// The production build's output directory (`index.html`, `assets/`).
    pub dist: PathBuf,
    /// The body served at `/rayfin.config.json`.
    pub runtime_config: Vec<u8>,
    /// The value of the app's `authSession` local-storage entry.
    pub session: String,
    /// Runs the request floor through the same connector.
    pub floor: Option<Arc<dyn QueryRunner>>,
    /// The address of a site that already serves this bundle with public asset access, to load
    /// it from there instead of the loopback interface (`dist` and `runtime_config` then go
    /// unused). A protected site cannot be loaded this way: its sign-in gate needs a person.
    pub hosted: Option<String>,
}

impl std::fmt::Debug for BundleSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BundleSite")
            .field("dist", &self.dist)
            .finish_non_exhaustive()
    }
}

/// The deployed site in a visible browser with a kept profile: the first load waits for a person
/// to sign in (once per profile); then cold loads restart the browser with the profile after
/// clearing its HTTP cache (sign-in cookies and storage stay, as for a returning user), and warm
/// loads open new tabs.
pub struct SignedInSite {
    /// The site's address.
    pub url: String,
    /// The profile directory, kept between runs.
    pub profile: PathBuf,
    /// How long to wait for the person to sign in.
    pub sign_in_timeout: Duration,
    /// Runs the request floor through the same connector.
    pub floor: Option<Arc<dyn QueryRunner>>,
    /// Receives one line per step, for the person at the keyboard.
    pub progress: Option<Progress>,
}

/// Receives one line of progress.
pub type Progress = Arc<dyn Fn(&str) + Send + Sync>;

impl std::fmt::Debug for SignedInSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedInSite")
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

/// The raw timings of one measurement, in milliseconds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct G5Measurement {
    /// Why nothing could be measured.
    pub failure: Option<String>,
    /// The dashboards, in the input's order.
    pub dashboards: Vec<DashboardTimes>,
    /// The request floor's samples.
    pub floor: Vec<f64>,
    /// Each query's samples, by query name.
    pub queries: BTreeMap<String, Vec<f64>>,
    /// Each query's runs left out of its samples because they were throttled, by query name.
    pub throttled: BTreeMap<String, u32>,
    /// Costs the loads leave out, timed on their own by the caller.
    pub separate: Vec<G5Separate>,
    /// The first load after the connector was idle, taken by [`idle_load`] before anything else
    /// called the connector.
    pub idle: Option<G5IdleLoad>,
}

/// The load times of one dashboard.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DashboardTimes {
    /// Dashboard name.
    pub dashboard: String,
    /// Cold loads.
    pub cold: Vec<f64>,
    /// Warm loads.
    pub warm: Vec<f64>,
    /// Each stage's end per load, in the order the stages were first seen.
    pub stages: Vec<StageTimes>,
    /// Runs that did not finish.
    pub failures: Vec<String>,
    /// Of those, the cold runs that drew nothing within the load timeout: each known to be slower
    /// than the time waited, in milliseconds.
    pub cold_timeouts: Vec<f64>,
    /// The warm runs that drew nothing within the load timeout.
    pub warm_timeouts: Vec<f64>,
    /// Cold loads left out of `cold` because a query of the load was throttled.
    pub cold_throttled: u32,
    /// Warm loads left out of `warm` for the same reason.
    pub warm_throttled: u32,
}

/// One stage's ends, from navigation start.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StageTimes {
    /// The stage.
    pub stage: String,
    /// In cold loads.
    pub cold: Vec<f64>,
    /// In warm loads.
    pub warm: Vec<f64>,
}

/// One finished load.
#[derive(Debug, Clone, Default, PartialEq)]
struct Load {
    end: f64,
    stages: Vec<(String, f64)>,
    queries: Vec<(String, f64)>,
    /// A query of the load waited for the identity's request rate: the load times the wait.
    throttled: bool,
    /// The queries of the load that were throttled, left out of `queries`.
    throttled_queries: Vec<String>,
}

/// One dashboard to load: where, at what size, and what ends a load.
struct Plan {
    name: String,
    dom_id: String,
    viewport: (i64, i64),
    /// The expected charts, each with the query module its sheet reads.
    charts: BTreeMap<String, String>,
    queries: BTreeSet<String>,
    /// Why the dashboard is not timed, when it is not.
    not_timed: Option<String>,
}

fn plans(options: &G5Options<'_>) -> Result<Vec<Plan>, PageShapeError> {
    let sheets = read_source_map(&options.app)
        .map(|(_, sheets)| sheets)
        .unwrap_or_default();
    let charts = expected_charts(options.input, &sheets);
    options
        .input
        .dashboards
        .iter()
        .map(|dashboard| plan(options.input, dashboard, &charts))
        .collect()
}

/// The switch in the app's address that sends every query alone (the assembler's `REQUESTS_OFF`).
const REQUESTS_OFF: &str = "requests=off";

/// The address of a dashboard: `page` (without a fragment) with the switches `options` ask for
/// added to its query, then `#dom_id`.
fn address(page: &str, options: &G5Options<'_>, dom_id: &str) -> String {
    let mut url = page.to_owned();
    if options.requests_off {
        url.push(if page.contains('?') { '&' } else { '?' });
        url.push_str(REQUESTS_OFF);
    }
    format!("{url}#{dom_id}")
}

/// The first load a user meets after the app has been idle: one cold load (a new browser) of the
/// app's first dashboard from the production bundle, with nothing called before it. `idle_since`
/// is when the connector was last called; the caller makes sure that is long enough ago.
#[must_use]
pub fn idle_load(options: &G5Options<'_>, idle_since: SystemTime) -> G5IdleLoad {
    let plans = plans(options);
    let mut out = G5IdleLoad {
        dashboard: String::new(),
        idle_seconds: 0.0,
        load_ms: None,
        slowest_query_ms: None,
        within_ceiling: None,
        failure: None,
    };
    let result = (|| {
        let plans = plans.map_err(|error| error.to_string())?;
        let timed = plans.iter().find(|p| p.not_timed.is_none());
        out.dashboard = timed.map(|p| p.name.clone()).unwrap_or_default();
        let G5Target::Bundle(site) = &options.target else {
            return Err("an idle load is taken only from the production bundle".to_owned());
        };
        let plan = timed.ok_or(NO_TIMED_DASHBOARD)?;
        let (server, origin, seed) = serve_bundle(site)?;
        let browser = Browser::launch(&LaunchOptions::default()).map_err(|e| e.to_string())?;
        out.idle_seconds = SystemTime::now()
            .duration_since(idle_since)
            .unwrap_or_default()
            .as_secs_f64();
        let url = address(&format!("{origin}/index.html"), options, &plan.dom_id);
        let load = load_marks(browser.cdp(), &url, plan, &origin, LOAD_TIMEOUT, &|tab| {
            tab.call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": seed }),
            )
            .map(|_| ())
        });
        drop(server);
        load
    })();
    match result {
        Ok(load) => {
            out.load_ms = Some(load.end);
            out.slowest_query_ms = load.queries.iter().map(|(_, ms)| *ms).reduce(f64::max);
            out.within_ceiling = Some(load.end <= G5_LOAD_CEILING_MS);
        }
        Err(error) => {
            // Nothing drawn within the timeout is a load known to be over the ceiling.
            if timed_out(&error).is_some() {
                out.within_ceiling = Some(false);
            }
            out.failure = Some(error);
        }
    }
    out
}

/// How long a load whose error is `error` is known to have taken at least, when it timed out.
fn timed_out(error: &str) -> Option<f64> {
    error
        .starts_with(TIMED_OUT)
        .then(|| LOAD_TIMEOUT.as_secs_f64() * 1000.0)
}

/// Serves the production bundle; returns the server, its origin and the session's seed script.
fn serve_bundle(site: &BundleSite) -> Result<(Option<StaticServer>, String, String), String> {
    if let Some(url) = &site.hosted {
        let origin = origin_of(url);
        let seed = seed_script(&origin, &site.session);
        return Ok((None, origin, seed));
    }
    if !site.dist.join("index.html").is_file() {
        return Err(format!(
            "the production build has no index.html in {}",
            site.dist.display()
        ));
    }
    let extras = Extras {
        files: BTreeMap::from([(
            RUNTIME_CONFIG.to_owned(),
            ("application/json", site.runtime_config.clone()),
        )]),
        immutable_assets: true,
        ..Extras::default()
    };
    let server = StaticServer::start_site(&site.dist, extras)
        .map_err(|error| format!("cannot serve the production build: {error}"))?;
    let origin = server.origin();
    let seed = seed_script(&origin, &site.session);
    Ok((Some(server), origin, seed))
}

/// Measures every dashboard of the app.
#[must_use]
pub fn measure(options: &G5Options<'_>) -> G5Measurement {
    let plans = match plans(options) {
        Ok(plans) => plans,
        Err(error) => return failed(error.to_string()),
    };
    match &options.target {
        G5Target::Fixture { built, endpoint } => measure_fixture(options, &plans, *built, endpoint),
        G5Target::Bundle(site) => measure_bundle(options, &plans, site),
        G5Target::Site(site) => measure_site(options, &plans, site),
    }
}

fn plan(
    input: &AppInput,
    dashboard: &DashboardModule,
    charts: &BTreeMap<String, (String, String)>,
) -> Result<Plan, PageShapeError> {
    let size = dashboard.page_spec()?.size;
    let sheets: Vec<&SheetModule> = dashboard
        .zones
        .iter()
        .filter(|zone| hidden_by(dashboard, zone).is_none())
        .filter_map(|zone| match &zone.content {
            ZoneRender::Sheet { sheet, .. } => input
                .sheets
                .iter()
                .find(|s| s.id.as_str() == sheet.as_str()),
            _ => None,
        })
        .collect();
    // A sheet drawn as a placeholder, or whose query has no DAX, never draws its marks, so a load
    // of its dashboard can only time out: such a dashboard is not timed at all.
    let undrawable: Vec<String> = sheets
        .iter()
        .filter_map(|s| {
            if !s.blockers.is_empty() {
                Some(format!("{} is drawn as a placeholder", s.name))
            } else if input
                .queries
                .iter()
                .find(|q| q.name == s.query)
                .is_none_or(|q| q.dax.is_none())
            {
                Some(format!("{} has no generated query", s.name))
            } else {
                None
            }
        })
        .collect();
    let queries = sheets.iter().map(|s| s.query.clone()).collect();
    Ok(Plan {
        name: dashboard.name.clone(),
        dom_id: dashboard.dom_id.clone(),
        viewport: (size.width + 100, size.height + 100),
        charts: dashboard_charts(dashboard, charts)
            .into_iter()
            .map(|(chart, query)| (chart.to_owned(), query.to_owned()))
            .collect(),
        queries,
        not_timed: (!undrawable.is_empty())
            .then(|| format!("{}{NOT_TIMED}{}", dashboard.name, undrawable.join(", "))),
    })
}

/// What a dashboard that is not timed says, after its name.
const NOT_TIMED: &str = " was not timed: it cannot finish drawing, because ";

/// Why there is no idle load when no dashboard can be timed.
const NO_TIMED_DASHBOARD: &str = "the app has no dashboard that can be timed";

/// Whether a dashboard's failure, a limit's message or the idle load's failure says only that a
/// dashboard was not timed because it cannot finish drawing: a fact of the generated app, which
/// measuring again cannot change, not a load that went wrong.
#[must_use]
pub fn says_not_timed(message: &str) -> bool {
    message.contains(NOT_TIMED) || message == NO_TIMED_DASHBOARD
}

/// The times of a dashboard that is not timed.
fn not_timed(plan: &Plan, reason: &str) -> DashboardTimes {
    DashboardTimes {
        dashboard: plan.name.clone(),
        failures: vec![reason.to_owned()],
        ..DashboardTimes::default()
    }
}

fn failed(message: String) -> G5Measurement {
    G5Measurement {
        failure: Some(message),
        ..G5Measurement::default()
    }
}

fn measure_fixture(
    options: &G5Options<'_>,
    plans: &[Plan],
    built: bool,
    endpoint: &Arc<LiveEndpoint>,
) -> G5Measurement {
    if !built {
        return failed("the fixture build did not succeed".into());
    }
    let dist = options.app.join(FRONTEND).join("dist-fixture");
    if !dist.join("fixture.html").is_file() {
        return failed(format!("{FRONTEND}/dist-fixture/fixture.html is missing"));
    }
    let server = match StaticServer::start_with(&dist, Some(endpoint.api())) {
        Ok(server) => server,
        Err(error) => return failed(format!("cannot serve the fixture build: {error}")),
    };
    let origin = server.origin();
    endpoint.take_calls();
    let floor = endpoint.floor(options.runs);
    let launch = || Browser::launch(&LaunchOptions::default()).map_err(|e| e.to_string());
    let dashboards = plans
        .iter()
        .map(|plan| {
            if let Some(reason) = &plan.not_timed {
                return not_timed(plan, reason);
            }
            let fixture = page_url(&origin, &plan.dom_id, true);
            let page = fixture.split_once('#').map_or(fixture.as_str(), |(p, _)| p);
            let url = address(page, options, &plan.dom_id);
            let charts: BTreeMap<&str, &str> = plan
                .charts
                .iter()
                .map(|(c, q)| (c.as_str(), q.as_str()))
                .collect();
            let load = |browser: &Browser, _cold: bool| {
                let mut out = DashboardRender {
                    dom_id: plan.dom_id.clone(),
                    ..DashboardRender::default()
                };
                let before = endpoint.calls().len();
                let marks = observe(
                    browser.cdp(),
                    &url,
                    plan.viewport,
                    &charts,
                    Some(endpoint),
                    &mut out,
                )
                .map_err(|e| e.to_string())?;
                if !out.settled {
                    return Err("did not settle".to_owned());
                }
                let mut load = from_marks(&marks, plan)?;
                load.queries.clear();
                load.throttled_queries.clear();
                // A call the model refused for the rate, or the process held for its quota,
                // times the identity's budget, not the app.
                load.throttled |= endpoint
                    .calls()
                    .iter()
                    .skip(before)
                    .any(|c| c.cost.throttled || c.cost.quota_wait_ms > 0);
                Ok(load)
            };
            series(plan, options.runs, &launch, &load, &mut |_| {}).0
        })
        .collect();
    drop(server);
    let (queries, throttled) = call_samples(query_names(options.input), endpoint.take_calls());
    G5Measurement {
        failure: None,
        dashboards,
        floor,
        queries,
        throttled,
        separate: Vec::new(),
        idle: None,
    }
}

fn measure_bundle(options: &G5Options<'_>, plans: &[Plan], site: &BundleSite) -> G5Measurement {
    let (server, origin, seed) = match serve_bundle(site) {
        Ok(served) => served,
        Err(error) => return failed(error),
    };
    let floor = floor(site.floor.as_deref(), options.runs);
    let launch = || Browser::launch(&LaunchOptions::default()).map_err(|e| e.to_string());
    let dashboards = plans
        .iter()
        .map(|plan| {
            if let Some(reason) = &plan.not_timed {
                return (not_timed(plan, reason), Vec::new());
            }
            let url = address(&format!("{origin}/index.html"), options, &plan.dom_id);
            let load = |browser: &Browser, _cold: bool| {
                load_marks(browser.cdp(), &url, plan, &origin, LOAD_TIMEOUT, &|tab| {
                    tab.call(
                        "Page.addScriptToEvaluateOnNewDocument",
                        json!({ "source": seed }),
                    )
                    .map(|_| ())
                })
            };
            series(plan, options.runs, &launch, &load, &mut |_| {})
        })
        .collect();
    drop(server);
    from_loads(options.input, dashboards, floor)
}

fn measure_site(options: &G5Options<'_>, plans: &[Plan], site: &SignedInSite) -> G5Measurement {
    let say = |message: &str| {
        if let Some(progress) = &site.progress {
            progress(message);
        }
    };
    let launch_options = LaunchOptions {
        headless: false,
        profile: Some(site.profile.clone()),
        ..LaunchOptions::default()
    };
    let launch = || Browser::launch(&launch_options).map_err(|e| e.to_string());
    let origin = origin_of(&site.url);
    let url_for = |plan: &Plan| address(site.url.trim_end_matches('#'), options, &plan.dom_id);
    let Some(first) = plans.iter().find(|p| p.not_timed.is_none()) else {
        return failed("the app has no dashboard that can be timed".into());
    };
    say("opening the deployed site: sign in in the browser window if asked");
    let signed_in = launch().and_then(|browser| {
        load_marks(
            browser.cdp(),
            &url_for(first),
            first,
            &origin,
            site.sign_in_timeout,
            &|_| Ok(()),
        )
    });
    if let Err(error) = signed_in {
        return failed(format!("the site did not draw after sign-in: {error}"));
    }
    say("signed in; measuring");
    let floor = floor(site.floor.as_deref(), options.runs);
    let dashboards = plans
        .iter()
        .map(|plan| {
            if let Some(reason) = &plan.not_timed {
                return (not_timed(plan, reason), Vec::new());
            }
            let url = url_for(plan);
            let load = |browser: &Browser, cold: bool| {
                load_marks(browser.cdp(), &url, plan, &origin, LOAD_TIMEOUT, &|tab| {
                    if cold {
                        tab.call("Network.enable", json!({}))?;
                        tab.call("Network.clearBrowserCache", json!({}))?;
                    }
                    Ok(())
                })
            };
            series(plan, options.runs, &launch, &load, &mut |m| say(m))
        })
        .collect();
    from_loads(options.input, dashboards, floor)
}

/// `runs` cold loads, each in a new browser, then one browser for an unmeasured load and `runs`
/// warm loads.
fn series(
    plan: &Plan,
    runs: u32,
    launch: &dyn Fn() -> Result<Browser, String>,
    load: &dyn Fn(&Browser, bool) -> Result<Load, String>,
    say: &mut dyn FnMut(&str),
) -> (DashboardTimes, Vec<Load>) {
    let mut times = DashboardTimes {
        dashboard: plan.name.clone(),
        ..DashboardTimes::default()
    };
    let mut loads = Vec::new();
    let mut record = |times: &mut DashboardTimes, cold: bool, load: Load| {
        if load.throttled {
            if cold {
                times.cold_throttled += 1;
            } else {
                times.warm_throttled += 1;
            }
            loads.push(load);
            return;
        }
        if cold {
            times.cold.push(load.end);
        } else {
            times.warm.push(load.end);
        }
        for (stage, at) in &load.stages {
            let index = match times.stages.iter().position(|s| s.stage == *stage) {
                Some(index) => index,
                None => {
                    times.stages.push(StageTimes {
                        stage: stage.clone(),
                        ..StageTimes::default()
                    });
                    times.stages.len() - 1
                }
            };
            let entry = &mut times.stages[index];
            if cold {
                entry.cold.push(*at);
            } else {
                entry.warm.push(*at);
            }
        }
        loads.push(load);
    };
    for run in 1..=runs {
        say(&format!("{}: cold load {run} of {runs}", plan.name));
        match launch().and_then(|browser| load(&browser, true)) {
            Ok(done) => record(&mut times, true, done),
            Err(error) => {
                times.cold_timeouts.extend(timed_out(&error));
                times.failures.push(format!("cold {run}: {error}"));
            }
        }
    }
    match launch() {
        Ok(browser) => {
            let _ = load(&browser, false);
            for run in 1..=runs {
                say(&format!("{}: warm load {run} of {runs}", plan.name));
                match load(&browser, false) {
                    Ok(done) => record(&mut times, false, done),
                    Err(error) => {
                        times.warm_timeouts.extend(timed_out(&error));
                        times.failures.push(format!("warm {run}: {error}"));
                    }
                }
            }
        }
        Err(error) => times
            .failures
            .push(format!("warm: cannot start a browser: {error}")),
    }
    (times, loads)
}

fn query_names(input: &AppInput) -> BTreeMap<String, Vec<f64>> {
    input
        .queries
        .iter()
        .map(|q| (q.name.clone(), Vec::new()))
        .collect()
}

/// A measurement whose query times come from the pages' marks (`settled` minus `sent`).
fn from_loads(
    input: &AppInput,
    dashboards: Vec<(DashboardTimes, Vec<Load>)>,
    floor: Vec<f64>,
) -> G5Measurement {
    let mut queries = query_names(input);
    let mut throttled = BTreeMap::new();
    let mut out = Vec::new();
    for (times, loads) in dashboards {
        for load in loads {
            for (query, ms) in load.queries {
                queries.entry(query).or_default().push(ms);
            }
            for query in load.throttled_queries {
                *throttled.entry(query).or_default() += 1;
            }
        }
        out.push(times);
    }
    G5Measurement {
        failure: None,
        dashboards: out,
        floor,
        queries,
        throttled,
        separate: Vec::new(),
        idle: None,
    }
}

/// Each query's samples from the endpoint's calls: an answered call's time less its wait for the
/// process's quota (nothing was in flight); a call the model refused for the rate before answering
/// is left out and counted.
fn call_samples(
    mut queries: BTreeMap<String, Vec<f64>>,
    calls: Vec<LiveCall>,
) -> (BTreeMap<String, Vec<f64>>, BTreeMap<String, u32>) {
    let mut throttled = BTreeMap::new();
    for call in calls {
        if call.cost.throttled || call.status == CallStatus::Throttled {
            *throttled.entry(call.query).or_default() += 1;
        } else if call.result.is_ok() {
            let ms = call.elapsed.as_secs_f64() * 1000.0;
            #[allow(clippy::cast_precision_loss)]
            let waited = call.cost.quota_wait_ms as f64;
            queries
                .entry(call.query)
                .or_default()
                .push((ms - waited).max(0.0));
        }
    }
    (queries, throttled)
}

fn floor(runner: Option<&dyn QueryRunner>, runs: u32) -> Vec<f64> {
    let Some(runner) = runner else {
        return Vec::new();
    };
    (0..runs)
        .filter_map(|_| {
            let started = Instant::now();
            runner
                .run("EVALUATE {1}")
                .ok()
                .map(|_| started.elapsed().as_secs_f64() * 1000.0)
        })
        .collect()
}

/// The script that puts the session into local storage before the app's own scripts run, on the
/// app's origin only and only when the app holds no session yet.
fn seed_script(origin: &str, session: &str) -> String {
    let quote = |s: &str| Value::from(s).to_string();
    format!(
        "if (location.origin === {origin} && localStorage.getItem({key}) === null) \
         localStorage.setItem({key}, {session});",
        origin = quote(origin),
        key = quote(SESSION_KEY),
        session = quote(session),
    )
}

/// The end of a load: the latest of each expected chart's first `drawn` mark and each query's first
/// `settled` mark. Errs with the first chart or query that has no mark.
fn load_time(
    marks: &[(String, f64)],
    charts: &BTreeMap<String, String>,
    queries: &BTreeSet<String>,
) -> Result<f64, String> {
    let mut end: f64 = 0.0;
    for chart in charts.keys() {
        end = end.max(
            first_mark(marks, &format!("rfm:chart:{chart}:drawn"))
                .ok_or(format!("chart {chart}"))?,
        );
    }
    for query in queries {
        end = end.max(
            first_mark(marks, &format!("rfm:query:{query}:settled"))
                .ok_or(format!("query {query}"))?,
        );
    }
    Ok(end)
}

fn first_mark(marks: &[(String, f64)], name: &str) -> Option<f64> {
    marks
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, t)| *t)
        .reduce(f64::min)
}

/// A finished load from its marks: its end, the stages the marks show, and each query's time
/// from `sent` to `settled`.
fn from_marks(marks: &[(String, f64)], plan: &Plan) -> Result<Load, String> {
    let end =
        load_time(marks, &plan.charts, &plan.queries).map_err(|m| format!("no mark for {m}"))?;
    // A load whose query failed drew an error, not the data: it is no load to time.
    let failed: Vec<&str> = plan
        .queries
        .iter()
        .filter(|q| first_mark(marks, &format!("rfm:query:{q}:failed")).is_some())
        .map(String::as_str)
        .collect();
    if !failed.is_empty() {
        return Err(format!("query {} failed", failed.join(", ")));
    }
    let mut stages = Vec::new();
    let sent: Vec<f64> = plan
        .queries
        .iter()
        .filter_map(|q| first_mark(marks, &format!("rfm:query:{q}:sent")))
        .collect();
    if let Some(first) = sent.iter().copied().reduce(f64::min) {
        stages.push(("first query sent".to_owned(), first));
    }
    // A throttled query waited for its retry: the load times the identity's request budget, so it
    // is left out of the series and counted (the stage says where the wait began).
    if let Some(first) = plan
        .queries
        .iter()
        .filter_map(|q| first_mark(marks, &format!("rfm:query:{q}:retry")))
        .reduce(f64::min)
    {
        stages.push(("first query throttled and retried".to_owned(), first));
    }
    let settled = plan
        .queries
        .iter()
        .filter_map(|q| first_mark(marks, &format!("rfm:query:{q}:settled")))
        .reduce(f64::max);
    if let Some(last) = settled {
        stages.push(("last query settled".to_owned(), last));
    }
    let drawn = plan
        .charts
        .keys()
        .filter_map(|c| first_mark(marks, &format!("rfm:chart:{c}:drawn")))
        .reduce(f64::max);
    if let Some(last) = drawn {
        stages.push(("last chart drawn".to_owned(), last));
    }
    let retried = |q: &str| first_mark(marks, &format!("rfm:query:{q}:retry")).is_some();
    let throttled_queries: Vec<String> = plan
        .queries
        .iter()
        .filter(|q| retried(q))
        .cloned()
        .collect();
    let queries = plan
        .queries
        .iter()
        .filter(|q| !retried(q))
        .filter_map(|q| {
            let sent = first_mark(marks, &format!("rfm:query:{q}:sent"))?;
            let settled = first_mark(marks, &format!("rfm:query:{q}:settled"))?;
            Some((q.clone(), settled - sent))
        })
        .collect();
    Ok(Load {
        end,
        stages,
        queries,
        throttled: !throttled_queries.is_empty(),
        throttled_queries,
    })
}

/// What a page reports about its load.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageTimes {
    marks: Vec<(String, f64)>,
    response_end: Option<f64>,
    /// Each resource's address and when it finished, from navigation start.
    resources: Vec<(String, f64)>,
    text: String,
}

const READ_TIMES: &str = r"(() => {
  const marks = performance.getEntriesByType('mark')
    .filter((m) => m.name.startsWith('rfm:'))
    .map((m) => [m.name, m.startTime]);
  const nav = performance.getEntriesByType('navigation')[0];
  const resources = performance.getEntriesByType('resource')
    .map((r) => [r.name, r.startTime + r.duration]);
  const text = document.body ? document.body.innerText.slice(0, 160) : '';
  return { marks, responseEnd: nav ? nav.responseEnd : null, resources, text };
})()";

/// Opens `url` in a new tab (after `setup`), reads its marks until the load ends or `timeout`
/// passes, and returns the load with the stages its navigation and resource timings show.
fn load_marks(
    cdp: &Arc<Cdp>,
    url: &str,
    plan: &Plan,
    origin: &str,
    timeout: Duration,
    setup: &dyn Fn(&Tab) -> Result<(), CdpError>,
) -> Result<Load, String> {
    let tab = Tab::open(cdp).map_err(|e| e.to_string())?;
    let (width, height) = plan.viewport;
    let prepare = || -> Result<(), CdpError> {
        tab.call("Page.enable", json!({}))?;
        tab.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
        )?;
        setup(&tab)?;
        tab.call("Page.navigate", json!({ "url": url }))?;
        Ok(())
    };
    prepare().map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut page = PageTimes::default();
    loop {
        std::thread::sleep(POLL);
        let result = tab.call(
            "Runtime.evaluate",
            json!({ "expression": READ_TIMES, "returnByValue": true }),
        );
        if let Ok(value) = result
            && let Ok(read) = serde_json::from_value::<PageTimes>(value["result"]["value"].clone())
        {
            page = read;
            if load_time(&page.marks, &plan.charts, &plan.queries).is_ok() {
                break;
            }
        }
        if started.elapsed() > timeout {
            let missing = load_time(&page.marks, &plan.charts, &plan.queries)
                .err()
                .unwrap_or_default();
            let text = page.text.split_whitespace().collect::<Vec<_>>().join(" ");
            return Err(format!(
                "{TIMED_OUT}no mark for {missing} after {} s; the page shows: {text:?}",
                timeout.as_secs()
            ));
        }
    }
    let mut load = from_marks(&page.marks, plan)?;
    let mut stages = resource_stages(&page, origin);
    stages.append(&mut load.stages);
    load.stages = stages;
    Ok(load)
}

/// What a request was for, with nothing that identifies the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Request {
    /// A content-hashed asset of the bundle.
    Asset,
    /// Another file of the site, by path.
    SiteFile(String),
    /// A query to the connector (timed by the marks).
    Query,
    /// Another call to the app's API, by path after the service root, identifiers left out.
    Api(String),
    /// Anything else.
    Other,
}

fn classify(url: &str, origin: &str) -> Request {
    let path_of = |rest: &str| rest.split(['?', '#']).next().unwrap_or_default().to_owned();
    if let Some(rest) = url.strip_prefix(origin) {
        let path = path_of(rest);
        return if path.starts_with("/assets/") {
            Request::Asset
        } else {
            Request::SiteFile(redact(&path))
        };
    }
    if url.contains("/connector-invoke/") {
        return Request::Query;
    }
    match url.split_once("/BaaSService") {
        Some((_, rest)) => Request::Api(redact(&path_of(rest))),
        None => Request::Other,
    }
}

/// `scheme://host[:port]` of an address.
fn origin_of(url: &str) -> String {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| start + i);
    url[..end].to_owned()
}

/// A path with every segment that could identify something replaced by `…`.
fn redact(path: &str) -> String {
    let keep = |segment: &str| {
        segment.len() <= 40
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && segment.chars().filter(char::is_ascii_digit).count() < 4
    };
    path.split('/')
        .map(|segment| if keep(segment) { segment } else { "…" })
        .collect::<Vec<_>>()
        .join("/")
}

/// The stages a page's navigation and resource timings show, in order of their ends.
fn resource_stages(page: &PageTimes, origin: &str) -> Vec<(String, f64)> {
    let mut stages: Vec<(String, f64)> = Vec::new();
    if let Some(end) = page.response_end {
        stages.push(("HTML received".to_owned(), end));
    }
    let mut add = |stage: String, end: f64| match stages.iter_mut().find(|(s, _)| *s == stage) {
        Some((_, at)) => *at = at.max(end),
        None => stages.push((stage, end)),
    };
    let mut calls: Vec<f64> = Vec::new();
    for (url, end) in &page.resources {
        match classify(url, origin) {
            Request::Asset => add("scripts and styles received".to_owned(), *end),
            Request::SiteFile(path) => add(format!("{path} received"), *end),
            Request::Api(path) => add(format!("API call {path} done"), *end),
            Request::Query => calls.push(*end),
            Request::Other => add("other requests done".to_owned(), *end),
        }
    }
    // The queries are timed by the marks; their calls are staged by number, so that a series says
    // how many calls a load made (a dashboard's request is one call for several queries).
    calls.sort_by(f64::total_cmp);
    for (i, end) in calls.into_iter().enumerate() {
        add(format!("connector call {} done", i + 1), end);
    }
    stages.sort_by(|a, b| a.1.total_cmp(&b.1));
    stages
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

/// Tableau's time for the view, as the rule compares against it: a series when the oracle
/// harness measured one, else the capture's single load.
fn reference(
    capture: Option<&OracleCapture>,
    tableau: Option<&TableauTiming>,
) -> Option<(String, G5Reference)> {
    if let Some(t) = tableau.filter(|t| t.cold.median_ms.is_some() && !t.sheet.is_empty()) {
        let runs = u32::try_from(t.cold.samples_ms.len()).unwrap_or(u32::MAX);
        return Some((
            t.sheet.clone(),
            G5Reference {
                source: format!(
                    "oracle harness: {} cold and {} warm loads of the published view, {} apart, \
                     taken {}; each from navigation start to Tableau's firstinteractive event",
                    t.cold.samples_ms.len(),
                    t.warm.samples_ms.len(),
                    seconds(t.pause_ms),
                    t.measured_at
                ),
                runs,
                median_ms: t.cold.median_ms.unwrap_or_default(),
                cold: Some(t.cold.clone()),
                warm: Some(t.warm.clone()),
            },
        ));
    }
    capture
        .filter(|c| c.timings.first_interactive_ms > 0)
        .map(|c| {
            (
                c.source.initial_sheet.clone(),
                G5Reference {
                    source:
                        "oracle capture: navigation to Tableau's firstinteractive event, one load"
                            .to_owned(),
                    runs: 1,
                    median_ms: c.timings.first_interactive_ms as f64,
                    cold: None,
                    warm: None,
                },
            )
        })
}

fn seconds(ms: u64) -> String {
    format!("{} s", ms / 1000)
}

/// The median `samples` would have if the `lost` loads that did not finish had been as fast as
/// they could be: nothing for a load that failed, the time waited for one that timed out.
fn best_median(samples: &[f64], lost: usize, timeouts: &[f64]) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut all = samples.to_vec();
    all.extend_from_slice(timeouts);
    all.extend(std::iter::repeat_n(
        0.0,
        lost.saturating_sub(timeouts.len()),
    ));
    G5Series::new(all).median_ms
}

/// One dashboard's measured series, for its checks.
struct Measured<'a> {
    dashboard: &'a str,
    series: &'a G5Series,
    /// Loads of the dashboard that did not finish, cold and warm together.
    lost: usize,
    /// Those of this series that timed out, each with the time waited.
    timeouts: &'a [f64],
}

/// The app's median against Tableau's: a failure when even the best case the lost loads allow
/// is slower; not evaluable when it is not but loads were lost.
fn median_check(
    kind: G5CheckKind,
    m: &Measured<'_>,
    reference: f64,
    binds: bool,
) -> Option<G5Check> {
    let median = m.series.median_ms?;
    let best = best_median(&m.series.samples_ms, m.lost, m.timeouts)?;
    let what = if kind == G5CheckKind::ColdMedian {
        "cold"
    } else {
        "warm"
    };
    let (outcome, message) = if best > reference {
        (
            GateOutcome::Fail,
            format!(
                "the app's {what} median, {median:.0} ms, is slower than Tableau's, \
                 {reference:.0} ms"
            ),
        )
    } else if m.lost > 0 {
        (
            GateOutcome::NotEvaluable,
            format!(
                "{} loads did not finish; the {what} median of those that did is {median:.0} ms \
                 against Tableau's {reference:.0} ms",
                m.lost
            ),
        )
    } else {
        (
            GateOutcome::Pass,
            format!(
                "the app's {what} median, {median:.0} ms, is no slower than Tableau's, \
                 {reference:.0} ms"
            ),
        )
    };
    Some(G5Check {
        dashboard: m.dashboard.to_owned(),
        check: kind,
        outcome,
        binds,
        app_ms: Some(median),
        limit_ms: Some(reference),
        message,
    })
}

/// No warm load over the ceiling: a failure as soon as one finished or timed out over it.
fn ceiling_check(m: &Measured<'_>, binds: bool) -> Option<G5Check> {
    let slowest = m
        .series
        .samples_ms
        .iter()
        .chain(m.timeouts)
        .copied()
        .reduce(f64::max)?;
    let (outcome, message) = if slowest > G5_LOAD_CEILING_MS {
        (
            GateOutcome::Fail,
            format!(
                "a warm load took {}{slowest:.0} ms, over the ceiling of {G5_LOAD_CEILING_MS:.0} ms",
                if m.timeouts.is_empty() {
                    ""
                } else {
                    "at least "
                }
            ),
        )
    } else if m.lost > 0 {
        (
            GateOutcome::NotEvaluable,
            format!(
                "{} loads did not finish; the slowest warm load that did took {slowest:.0} ms",
                m.lost
            ),
        )
    } else {
        (
            GateOutcome::Pass,
            format!(
                "the slowest warm load took {slowest:.0} ms, within the ceiling of \
                 {G5_LOAD_CEILING_MS:.0} ms"
            ),
        )
    };
    Some(G5Check {
        dashboard: m.dashboard.to_owned(),
        check: G5CheckKind::WarmCeiling,
        outcome,
        binds,
        app_ms: Some(slowest),
        limit_ms: Some(G5_LOAD_CEILING_MS),
        message,
    })
}

/// The first load after idling, held to the warm ceiling: an absolute limit, not a comparison
/// with Tableau.
fn idle_check(idle: &G5IdleLoad, binds: bool) -> G5Check {
    let minutes = idle.idle_seconds / 60.0;
    let (outcome, message) = match (idle.within_ceiling, idle.load_ms) {
        (Some(true), Some(ms)) => (
            GateOutcome::Pass,
            format!(
                "after {minutes:.1} idle minutes the load took {ms:.0} ms, within the ceiling of \
                 {G5_LOAD_CEILING_MS:.0} ms"
            ),
        ),
        (Some(false), Some(ms)) => (
            GateOutcome::Fail,
            format!(
                "after {minutes:.1} idle minutes the load took {ms:.0} ms, over the ceiling of \
                 {G5_LOAD_CEILING_MS:.0} ms"
            ),
        ),
        (Some(false), None) => (
            GateOutcome::Fail,
            format!(
                "after {minutes:.1} idle minutes the load drew nothing within the harness's \
                 timeout: {}",
                idle.failure.as_deref().unwrap_or_default()
            ),
        ),
        _ => (
            GateOutcome::NotEvaluable,
            format!(
                "the load after idling did not finish: {}",
                idle.failure.as_deref().unwrap_or("no reason recorded")
            ),
        ),
    };
    G5Check {
        dashboard: idle.dashboard.clone(),
        check: G5CheckKind::IdleLoad,
        outcome,
        binds,
        app_ms: idle.load_ms,
        limit_ms: Some(G5_LOAD_CEILING_MS),
        message,
    }
}

/// The checks of one dashboard: against a series, the cold and warm medians each no slower than
/// Tableau's; against a single load, the cold median (never binding); and the warm ceiling,
/// with or without a reference.
fn checks(
    times: &DashboardTimes,
    cold: &G5Series,
    warm: &G5Series,
    tableau: Option<&G5Reference>,
    path: RequestPath,
) -> Vec<G5Check> {
    let lower_bound = path.is_lower_bound();
    let lost = times.failures.len();
    let measured = |series, timeouts| Measured {
        dashboard: &times.dashboard,
        series,
        lost,
        timeouts,
    };
    let cold_m = measured(cold, &times.cold_timeouts);
    let warm_m = measured(warm, &times.warm_timeouts);
    let mut out = Vec::new();
    if let Some(t) = tableau {
        // Only Tableau timed by the same harness is a comparison that can decide the gate.
        let series = t.cold.is_some();
        let cold_reference = t.cold.as_ref().and_then(|c| c.median_ms);
        out.extend(median_check(
            G5CheckKind::ColdMedian,
            &cold_m,
            cold_reference.unwrap_or(t.median_ms),
            lower_bound && series,
        ));
        if let Some(reference) = t.warm.as_ref().and_then(|w| w.median_ms) {
            out.extend(median_check(
                G5CheckKind::WarmMedian,
                &warm_m,
                reference,
                lower_bound && series,
            ));
        }
    }
    out.extend(ceiling_check(&warm_m, lower_bound));
    out
}

/// What a set of checks concludes: a failure when one fails; a pass when there are checks and
/// all pass.
fn conclude<'a>(checks: impl IntoIterator<Item = &'a G5Check>) -> Option<GateOutcome> {
    let mut any = false;
    let mut all_pass = true;
    for check in checks {
        if check.outcome == GateOutcome::Fail {
            return Some(GateOutcome::Fail);
        }
        any = true;
        all_pass &= check.outcome == GateOutcome::Pass;
    }
    (any && all_pass).then_some(GateOutcome::Pass)
}

/// Applies the rule to a measurement taken on `path`, against Tableau's series when there is one,
/// else the capture's single load. A check that binds and fails makes the gate fail, whatever
/// the limits; with no binding failure the gate passes only when nothing limits it.
#[must_use]
pub fn evaluate(
    app: &str,
    measurement: &G5Measurement,
    capture: Option<&OracleCapture>,
    tableau: Option<&TableauTiming>,
    path: RequestPath,
) -> G5Report {
    let floor = (!measurement.floor.is_empty()).then(|| G5Series::new(measurement.floor.clone()));
    let floor_median = floor.as_ref().and_then(|f| f.median_ms);
    let queries: Vec<G5Query> = measurement
        .queries
        .iter()
        .map(|(query, samples)| {
            let runs = G5Series::new(samples.clone());
            let above_floor_ms = runs
                .median_ms
                .zip(floor_median)
                .map(|(m, f)| (m - f).max(0.0));
            G5Query {
                query: query.clone(),
                runs,
                above_floor_ms,
                within_budget: above_floor_ms.map(|a| a <= G5_QUERY_BUDGET_MS),
                throttled_runs: measurement.throttled.get(query).copied().unwrap_or(0),
            }
        })
        .collect();
    let reference = reference(capture, tableau);
    let (dashboards, checks): (Vec<G5Dashboard>, Vec<Vec<G5Check>>) = measurement
        .dashboards
        .iter()
        .map(|times| {
            let cold = G5Series::new(times.cold.clone());
            let warm = G5Series::new(times.warm.clone());
            let tableau = reference
                .as_ref()
                .filter(|(sheet, _)| *sheet == times.dashboard)
                .map(|(_, r)| r.clone());
            let mut checks = checks(times, &cold, &warm, tableau.as_ref(), path);
            if let Some(idle) = measurement
                .idle
                .as_ref()
                .filter(|i| i.dashboard == times.dashboard)
            {
                checks.push(idle_check(idle, path.is_lower_bound()));
            }
            // Without a reference the ceilings alone are no pass for the dashboard.
            let indicative =
                conclude(&checks).filter(|o| *o == GateOutcome::Fail || tableau.is_some());
            let mut stages: Vec<G5Stage> = times
                .stages
                .iter()
                .map(|s| G5Stage {
                    stage: s.stage.clone(),
                    cold: G5Series::new(s.cold.clone()),
                    warm: G5Series::new(s.warm.clone()),
                })
                .collect();
            stages.sort_by(|a, b| {
                let at = |s: &G5Stage| s.cold.median_ms.or(s.warm.median_ms).unwrap_or_default();
                at(a).total_cmp(&at(b))
            });
            (
                G5Dashboard {
                    dashboard: times.dashboard.clone(),
                    cold,
                    warm,
                    tableau,
                    indicative,
                    stages,
                    failures: times.failures.clone(),
                    throttled_cold: times.cold_throttled,
                    throttled_warm: times.warm_throttled,
                },
                checks,
            )
        })
        .unzip();
    let mut checks: Vec<G5Check> = checks.into_iter().flatten().collect();
    if let Some(idle) = measurement
        .idle
        .as_ref()
        .filter(|i| !dashboards.iter().any(|d| d.dashboard == i.dashboard))
    {
        checks.push(idle_check(idle, path.is_lower_bound()));
    }

    let mut limits = Vec::new();
    match path {
        RequestPath::ValidationEndpoint => limits.push(G5Limit {
            reason: G5LimitReason::NotTheDeployedPath,
            message: "measured through the gate harness's validation endpoint (the tool's client \
                      on the public executeQueries endpoint), not the deployed app's connector"
                .to_owned(),
        }),
        RequestPath::ConnectorViaEndpoint => limits.push(G5Limit {
            reason: G5LimitReason::NotTheDeployedPath,
            message: "the fixture build in live mode; the harness forwarded each query to the \
                      deployed app's connector with a session it holds. The production bundle, the \
                      app's Rayfin client and session handling and the site's hosting were not \
                      exercised"
                .to_owned(),
        }),
        RequestPath::DeployedBundle => limits.push(G5Limit {
            reason: G5LimitReason::HostingNotMeasured,
            message: "the production bundle and the app's own client called the deployed \
                      connector with a signed-in user's session, but the files came from the \
                      loopback interface, not from the deployed site, whose sign-in gate needs a \
                      person; what that leaves out is listed under separate costs"
                .to_owned(),
        }),
        RequestPath::DeployedConnector => {}
    }
    let throttled = throttled_lines(&queries, &dashboards);
    for d in &dashboards {
        for (what, series, excluded) in [
            ("cold", &d.cold, d.throttled_cold),
            ("warm", &d.warm, d.throttled_warm),
        ] {
            if excluded > 0 && series.samples_ms.is_empty() {
                limits.push(G5Limit {
                    reason: G5LimitReason::NoMeasurement,
                    message: format!(
                        "every {what} load of dashboard {} was throttled: not timed",
                        d.dashboard
                    ),
                });
            }
        }
    }
    if let Some(failure) = &measurement.failure {
        limits.push(G5Limit {
            reason: G5LimitReason::NoMeasurement,
            message: failure.clone(),
        });
    } else {
        for d in dashboards.iter().filter(|d| !d.failures.is_empty()) {
            let message = match d.failures.as_slice() {
                [reason] if reason.contains(NOT_TIMED) => reason.clone(),
                failures => format!(
                    "{} of the runs of dashboard {} did not finish",
                    failures.len(),
                    d.dashboard
                ),
            };
            limits.push(G5Limit {
                reason: G5LimitReason::NoMeasurement,
                message,
            });
        }
    }
    if dashboards.iter().all(|d| d.tableau.is_none()) {
        limits.push(G5Limit {
            reason: G5LimitReason::NoReference,
            message: match (capture, tableau) {
                (None, None) => {
                    "no Tableau timing: neither a series nor an oracle capture".to_owned()
                }
                (_, Some(t)) if t.cold.median_ms.is_none() => {
                    format!(
                        "no load of Tableau's series finished: {}",
                        t.failures.join("; ")
                    )
                }
                (Some(c), None) if c.timings.first_interactive_ms == 0 => {
                    "the oracle capture has no load time".to_owned()
                }
                _ => "the view Tableau's time refers to is not a dashboard of the app".to_owned(),
            },
        });
    } else if let Some(t) = dashboards.iter().find_map(|d| d.tableau.as_ref()) {
        let count = |s: &Option<G5Series>| s.as_ref().map_or(0, |s| s.samples_ms.len());
        let (cold, warm) = (count(&t.cold), count(&t.warm));
        let message = if t.cold.is_none() {
            Some(format!(
                "Tableau's time is one load recorded by the oracle capture, not {G5_RUNS} cold and \
                 {G5_RUNS} warm loads timed by the harness"
            ))
        } else if [cold, warm]
            .iter()
            .any(|&n| u32::try_from(n).unwrap_or(u32::MAX) < G5_RUNS)
        {
            Some(format!(
                "Tableau's series has {cold} cold and {warm} warm loads; the rule asks for \
                 {G5_RUNS} of each"
            ))
        } else {
            None
        };
        if let Some(message) = message {
            limits.push(G5Limit {
                reason: G5LimitReason::ReferenceNotComparable,
                message,
            });
        }
    }
    // A measured violation on a path that is a lower bound fails the gate, whatever else is
    // unmeasured; the limits only keep a pass from being a verdict.
    let indicative = match conclude(&checks) {
        Some(GateOutcome::Fail) => Some(GateOutcome::Fail),
        _ if !dashboards.is_empty()
            && dashboards
                .iter()
                .all(|d| d.indicative == Some(GateOutcome::Pass))
            && checks.iter().all(|c| c.outcome == GateOutcome::Pass) =>
        {
            Some(GateOutcome::Pass)
        }
        _ => None,
    };
    let outcome = if checks
        .iter()
        .any(|c| c.binds && c.outcome == GateOutcome::Fail)
    {
        GateOutcome::Fail
    } else if limits.is_empty() && indicative == Some(GateOutcome::Pass) {
        GateOutcome::Pass
    } else {
        GateOutcome::NotEvaluable
    };
    G5Report {
        app: app.to_owned(),
        outcome,
        indicative,
        limits,
        checks,
        path,
        ceiling_ms: G5_LOAD_CEILING_MS,
        budget_ms: G5_QUERY_BUDGET_MS,
        dashboards,
        floor,
        queries,
        separate: measurement.separate.clone(),
        idle: measurement.idle.clone(),
        throttled,
    }
}

/// One line per query or dashboard that had runs left out for throttling:
/// `throttled: N of M warm runs excluded`.
fn throttled_lines(queries: &[G5Query], dashboards: &[G5Dashboard]) -> Vec<String> {
    let line = |subject: String, what: &str, excluded: u32, kept: usize| {
        let of = u32::try_from(kept)
            .unwrap_or(u32::MAX)
            .saturating_add(excluded);
        let tail = if kept == 0 { "; not timed" } else { "" };
        format!("{subject}: throttled: {excluded} of {of} {what}runs excluded{tail}")
    };
    let mut out = Vec::new();
    for d in dashboards {
        if d.throttled_cold > 0 {
            out.push(line(
                format!("dashboard {}", d.dashboard),
                "cold ",
                d.throttled_cold,
                d.cold.samples_ms.len(),
            ));
        }
        if d.throttled_warm > 0 {
            out.push(line(
                format!("dashboard {}", d.dashboard),
                "warm ",
                d.throttled_warm,
                d.warm.samples_ms.len(),
            ));
        }
    }
    for q in queries.iter().filter(|q| q.throttled_runs > 0) {
        out.push(line(
            format!("query {}", q.query),
            "",
            q.throttled_runs,
            q.runs.samples_ms.len(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::g4::CallCost;

    fn measurement(cold: &[f64], warm: &[f64]) -> G5Measurement {
        G5Measurement {
            failure: None,
            dashboards: vec![DashboardTimes {
                dashboard: "Overview".into(),
                cold: cold.to_vec(),
                warm: warm.to_vec(),
                ..DashboardTimes::default()
            }],
            floor: vec![900.0, 1000.0, 1100.0],
            queries: BTreeMap::from([
                ("a".to_owned(), vec![1100.0, 1200.0, 1300.0]),
                ("b".to_owned(), vec![1400.0, 1500.0, 1600.0]),
            ]),
            throttled: BTreeMap::new(),
            separate: Vec::new(),
            idle: None,
        }
    }

    fn capture(ms: u64) -> OracleCapture {
        let mut capture: OracleCapture = serde_json::from_value(serde_json::json!({
            "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
            "source": {
                "viewUrl": "https://example.test/views/x",
                "workbook": "x",
                "initialSheet": "Overview",
                "publishedSheets": [],
                "viewport": { "width": 800, "height": 600 }
            },
            "provenance": rfm_ir::oracle::Provenance::default(),
            "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
            "parameters": [],
            "scenarios": []
        }))
        .unwrap();
        capture.timings.first_interactive_ms = ms;
        capture
    }

    fn tableau(cold: f64, warm: f64, runs: usize) -> TableauTiming {
        TableauTiming {
            view_url: "https://example.test/views/x".into(),
            sheet: "Overview".into(),
            measured_at: "2026-01-01T00:00:00Z".into(),
            browser: "test".into(),
            harness_version: "0".into(),
            end_condition: "firstinteractive".into(),
            pause_ms: 10_000,
            cold: G5Series::new(vec![cold; runs]),
            warm: G5Series::new(vec![warm; runs]),
            failures: Vec::new(),
        }
    }

    fn plan(charts: &[&str], queries: &[&str]) -> Plan {
        Plan {
            name: "Overview".into(),
            dom_id: "overview".into(),
            viewport: (800, 600),
            charts: charts
                .iter()
                .map(|&c| (c.to_owned(), String::new()))
                .collect(),
            queries: queries.iter().map(|&q| q.to_owned()).collect(),
            not_timed: None,
        }
    }

    fn reasons(report: &G5Report) -> Vec<G5LimitReason> {
        report.limits.iter().map(|l| l.reason).collect()
    }

    #[test]
    fn planless_page_supplies_the_g5_viewport() {
        let mut input: AppInput = serde_json::from_str(include_str!(
            "../../../assemble/tests/golden/app-input.json"
        ))
        .unwrap();
        let page = &mut input.dashboards[0];
        page.plan = None;
        page.page = Some(rfm_ir::app::PageSpec {
            kind: rfm_ir::layout::PageKind::Dashboard,
            size: rfm_ir::layout::PixelSize {
                width: 714,
                height: 436,
            },
        });
        let measured = super::plan(&input, &input.dashboards[0], &BTreeMap::new()).unwrap();
        assert_eq!(measured.viewport, (814, 536));
    }

    #[test]
    fn requests_off_is_a_switch_in_the_query_before_the_fragment() {
        let input: AppInput = serde_json::from_str(include_str!(
            "../../../assemble/tests/golden/app-input.json"
        ))
        .unwrap();
        let options = |requests_off| G5Options {
            input: &input,
            app: PathBuf::new(),
            target: G5Target::Site(SignedInSite {
                url: String::new(),
                profile: PathBuf::new(),
                sign_in_timeout: Duration::ZERO,
                floor: None,
                progress: None,
            }),
            runs: 1,
            requests_off,
        };
        let page = "http://127.0.0.1:1/fixture.html?data=live";
        assert_eq!(address(page, &options(false), "d"), format!("{page}#d"));
        assert_eq!(
            address(page, &options(true), "d"),
            format!("{page}&requests=off#d")
        );
        assert_eq!(
            address("https://site/index.html", &options(true), "d"),
            "https://site/index.html?requests=off#d"
        );
    }

    #[test]
    fn a_dashboard_that_cannot_finish_drawing_is_not_timed_and_says_why() {
        let golden = || -> AppInput {
            serde_json::from_str(include_str!(
                "../../../assemble/tests/golden/app-input.json"
            ))
            .unwrap()
        };
        let not_timed = |input: &AppInput| {
            super::plan(input, &input.dashboards[0], &BTreeMap::new())
                .expect("golden page")
                .not_timed
        };
        let mut input = golden();
        input.sheets.iter_mut().for_each(|s| s.blockers.clear());
        assert_eq!(not_timed(&input), None, "every sheet can draw");

        let first = input.sheets[0].name.clone();
        input.sheets[0].blockers.push(rfm_ir::app::Blocker {
            construct: rfm_ir::app::Construct::MeasureValues,
            detail: "Measure Values".into(),
        });
        let reason = not_timed(&input).unwrap();
        assert!(
            reason.contains(&format!("{first} is drawn as a placeholder")),
            "{reason}"
        );

        let sheet = &input.sheets[0].id;
        let page = &mut input.dashboards[0];
        let mut closed = false;
        for zone in &mut page.zones {
            if matches!(&zone.content, ZoneRender::Sheet { sheet: id, .. } if id == sheet) {
                zone.shown_by = Some("panelShown".to_owned());
                closed = true;
            }
        }
        assert!(closed, "the blocked sheet has a zone on the timed page");
        page.toggles.push(rfm_ir::app::ToggleState {
            name: "panelShown".to_owned(),
            button: None,
            follows: Some(rfm_ir::app::FollowedParameter {
                input: "breakdown".to_owned(),
                values: vec![rfm_ir::plan::Literal::String {
                    value: "Segment".to_owned(),
                }],
            }),
            initially_shown: false,
        });
        assert_eq!(
            not_timed(&input),
            None,
            "the blocked sheet is not on the opening page"
        );

        let mut input = golden();
        input.sheets.iter_mut().for_each(|s| s.blockers.clear());
        let sheet = input.sheets[0].clone();
        input
            .queries
            .iter_mut()
            .filter(|q| q.name == sheet.query)
            .for_each(|q| q.dax = None);
        let reason = not_timed(&input).unwrap();
        assert!(
            reason.contains(&format!("{} has no generated query", sheet.name)),
            "{reason}"
        );
        assert!(super::says_not_timed(&reason), "the run settles on it");
        assert!(!super::says_not_timed("cold 3: did not settle"));

        // Not timed is a limit that names the dashboard and the reason, never a lost load.
        let mut m = measurement(&[], &[]);
        m.dashboards[0].failures = vec![format!(
            "Overview{NOT_TIMED}{} has no generated query",
            sheet.name
        )];
        let report = evaluate("app", &m, None, None, RequestPath::ValidationEndpoint);
        assert_eq!(report.outcome, GateOutcome::NotEvaluable);
        assert!(
            report
                .limits
                .iter()
                .any(|l| l.reason == G5LimitReason::NoMeasurement
                    && l.message.starts_with("Overview was not timed")),
            "{:?}",
            report.limits
        );
    }

    #[test]
    fn a_load_whose_query_failed_is_not_timed() {
        let marks = vec![
            ("rfm:query:a:sent".to_owned(), 10.0),
            ("rfm:query:a:failed".to_owned(), 400.0),
            ("rfm:query:a:settled".to_owned(), 400.0),
            ("rfm:chart:c:drawn".to_owned(), 420.0),
        ];
        let error = from_marks(&marks, &plan(&["c"], &["a"])).unwrap_err();
        assert_eq!(error, "query a failed");
    }

    #[test]
    fn a_throttled_query_marks_its_load_throttled_and_is_left_out_of_the_query_times() {
        let marks = vec![
            ("rfm:query:a:sent".to_owned(), 10.0),
            ("rfm:query:a:retry".to_owned(), 300.0),
            ("rfm:query:a:sent".to_owned(), 2300.0),
            ("rfm:query:a:settled".to_owned(), 2700.0),
            ("rfm:query:b:sent".to_owned(), 20.0),
            ("rfm:query:b:settled".to_owned(), 420.0),
            ("rfm:chart:c:drawn".to_owned(), 2750.0),
        ];
        let load = from_marks(&marks, &plan(&["c"], &["a", "b"])).unwrap();
        assert_eq!(load.end, 2750.0);
        assert!(load.throttled);
        assert_eq!(load.throttled_queries, ["a"]);
        assert_eq!(load.queries, [("b".to_owned(), 400.0)]);
        assert_eq!(
            load.stages[1],
            ("first query throttled and retried".to_owned(), 300.0)
        );
    }

    #[test]
    fn an_endpoint_call_is_timed_without_its_quota_wait_and_a_throttled_one_is_counted() {
        let call = |query: &str, ms: u64, cost: CallCost| LiveCall {
            query: query.into(),
            elapsed: Duration::from_millis(ms),
            result: Ok(crate::gates::g4::LiveTable::default()),
            status: CallStatus::Answered,
            cost,
        };
        let names = BTreeMap::from([("a".to_owned(), Vec::new())]);
        let (samples, throttled) = call_samples(
            names,
            vec![
                call("a", 900, CallCost::default()),
                call(
                    "a",
                    1500,
                    CallCost {
                        quota_wait_ms: 600,
                        ..CallCost::default()
                    },
                ),
                call(
                    "a",
                    61_000,
                    CallCost {
                        throttled: true,
                        retry_ms: 60_100,
                        ..CallCost::default()
                    },
                ),
            ],
        );
        assert_eq!(samples["a"], [900.0, 900.0]);
        assert_eq!(throttled, BTreeMap::from([("a".to_owned(), 1)]));
    }

    #[test]
    fn throttled_runs_are_left_out_and_said_and_a_series_of_only_throttled_runs_is_not_timed() {
        let mut app = measurement(&[1500.0; 10], &[1200.0; 8]);
        app.dashboards[0].warm_throttled = 2;
        app.throttled.insert("a".to_owned(), 1);
        let reference = tableau(1600.0, 1300.0, 10);
        let report = evaluate(
            "app",
            &app,
            None,
            Some(&reference),
            RequestPath::DeployedConnector,
        );
        // Judged on the eight warm runs that were not throttled.
        assert_eq!(report.outcome, GateOutcome::Pass);
        assert_eq!(report.dashboards[0].throttled_warm, 2);
        assert_eq!(report.queries[0].throttled_runs, 1);
        assert_eq!(
            report.throttled,
            [
                "dashboard Overview: throttled: 2 of 10 warm runs excluded",
                "query a: throttled: 1 of 4 runs excluded",
            ]
        );

        let mut all = measurement(&[1500.0; 10], &[]);
        all.dashboards[0].warm_throttled = 10;
        let report = evaluate(
            "app",
            &all,
            None,
            Some(&reference),
            RequestPath::DeployedConnector,
        );
        assert_eq!(report.outcome, GateOutcome::NotEvaluable);
        assert_eq!(reasons(&report), [G5LimitReason::NoMeasurement]);
        assert_eq!(
            report.limits[0].message,
            "every warm load of dashboard Overview was throttled: not timed"
        );
        assert_eq!(
            report.throttled,
            ["dashboard Overview: throttled: 10 of 10 warm runs excluded; not timed"]
        );
    }

    #[test]
    fn the_end_of_a_load_is_the_last_first_mark_of_every_chart_and_query() {
        let marks = vec![
            ("rfm:query:a:sent".to_owned(), 10.0),
            ("rfm:query:a:settled".to_owned(), 900.0),
            ("rfm:chart:c:drawn".to_owned(), 950.0),
            ("rfm:chart:c:drawn".to_owned(), 1500.0),
        ];
        let load = from_marks(&marks, &plan(&["c"], &["a"])).unwrap();
        assert_eq!(load.end, 950.0);
        assert_eq!(load.queries, [("a".to_owned(), 890.0)]);
        assert_eq!(
            load.stages,
            [
                ("first query sent".to_owned(), 10.0),
                ("last query settled".to_owned(), 900.0),
                ("last chart drawn".to_owned(), 950.0),
            ]
        );
        assert_eq!(
            from_marks(&marks, &plan(&["c"], &["a", "b"])),
            Err("no mark for query b".to_owned())
        );
    }

    #[test]
    fn requests_are_staged_without_anything_that_identifies_the_environment() {
        let origin = "http://127.0.0.1:5000";
        let api = "https://host.test/v1/tenants/0f1e2d3c-1111-2222-3333-444455556666/workspaces/\
                   aaaa/appbackends/bbbb/BaaSService";
        let page = PageTimes {
            response_end: Some(20.0),
            resources: vec![
                (format!("{origin}/assets/index-1a2b3c.js"), 300.0),
                (format!("{origin}/assets/index-9f8e.css"), 120.0),
                (format!("{origin}/rayfin.config.json?x=1"), 340.0),
                (format!("{api}/api/auth/v1/user"), 500.0),
                (
                    format!("{api}/api/auth/v1/session/5d1c2e3f-0000-1111-2222-333344445555"),
                    520.0,
                ),
                (format!("{api}/connector-invoke/model"), 900.0),
                (format!("{api}/connector-invoke/model"), 700.0),
                ("https://cdn.test/font.woff2".to_owned(), 60.0),
            ],
            ..PageTimes::default()
        };
        let stages = resource_stages(&page, origin);
        let names: Vec<&str> = stages.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(
            names,
            [
                "HTML received",
                "other requests done",
                "scripts and styles received",
                "/rayfin.config.json received",
                "API call /api/auth/v1/user done",
                "API call /api/auth/v1/session/… done",
                "connector call 1 done",
                "connector call 2 done",
            ]
        );
        assert_eq!(stages[6].1, 700.0);
        assert_eq!(stages[2].1, 300.0);
    }

    #[test]
    fn the_session_is_seeded_only_on_the_apps_origin_and_only_once() {
        let script = seed_script("http://127.0.0.1:5000", r#"{"accessToken":"t"}"#);
        assert_eq!(
            script,
            r#"if (location.origin === "http://127.0.0.1:5000" && localStorage.getItem("authSession") === null) localStorage.setItem("authSession", "{\"accessToken\":\"t\"}");"#
        );
    }

    #[test]
    fn against_a_single_load_the_rule_compares_the_cold_median_and_the_warm_ceiling() {
        let fast = evaluate(
            "app",
            &measurement(&[1800.0, 2000.0, 2200.0], &[1200.0, 1300.0, 1400.0]),
            Some(&capture(2500)),
            None,
            RequestPath::ValidationEndpoint,
        );
        assert_eq!(fast.outcome, GateOutcome::NotEvaluable);
        assert_eq!(fast.indicative, Some(GateOutcome::Pass));
        assert_eq!(
            reasons(&fast),
            [
                G5LimitReason::NotTheDeployedPath,
                G5LimitReason::ReferenceNotComparable
            ]
        );
        assert_eq!(fast.floor.as_ref().and_then(|f| f.median_ms), Some(1000.0));
        assert_eq!(fast.queries[0].above_floor_ms, Some(200.0));
        assert_eq!(fast.queries[0].within_budget, Some(true));
        assert_eq!(fast.queries[1].within_budget, Some(false));

        let slow = evaluate(
            "app",
            &measurement(&[2600.0, 2700.0, 2800.0], &[1200.0, 1300.0, 1400.0]),
            Some(&capture(2500)),
            None,
            RequestPath::DeployedConnector,
        );
        assert_eq!(slow.indicative, Some(GateOutcome::Fail));
        // One load recorded by the capture is no comparison that can fail the gate.
        assert_eq!(slow.outcome, GateOutcome::NotEvaluable);
        let cold = &slow.checks[0];
        assert_eq!(
            (cold.check, cold.outcome, cold.binds),
            (G5CheckKind::ColdMedian, GateOutcome::Fail, false)
        );
        let over_ceiling = evaluate(
            "app",
            &measurement(&[1000.0], &[1000.0, 5200.0]),
            Some(&capture(2500)),
            None,
            RequestPath::DeployedConnector,
        );
        assert_eq!(over_ceiling.indicative, Some(GateOutcome::Fail));
        // The ceiling needs no reference: a warm load over it fails the gate.
        assert_eq!(over_ceiling.outcome, GateOutcome::Fail);
        let unreferenced = evaluate(
            "app",
            &measurement(&[1000.0], &[1000.0]),
            None,
            None,
            RequestPath::DeployedConnector,
        );
        assert_eq!(unreferenced.outcome, GateOutcome::NotEvaluable);
        assert_eq!(unreferenced.indicative, None);
        assert_eq!(reasons(&unreferenced), [G5LimitReason::NoReference]);
    }

    #[test]
    fn against_a_series_both_medians_must_be_no_slower_and_only_the_deployed_site_is_a_verdict() {
        let app = measurement(&[1500.0; 10], &[1200.0; 10]);
        let site = evaluate(
            "app",
            &app,
            Some(&capture(9000)),
            Some(&tableau(1600.0, 1300.0, 10)),
            RequestPath::DeployedConnector,
        );
        assert_eq!(site.outcome, GateOutcome::Pass);
        assert!(site.limits.is_empty());
        let reference = site.dashboards[0].tableau.as_ref().unwrap();
        assert_eq!(reference.runs, 10);
        assert_eq!(reference.median_ms, 1600.0);

        let warm_slower = evaluate(
            "app",
            &app,
            None,
            Some(&tableau(1600.0, 1100.0, 10)),
            RequestPath::DeployedConnector,
        );
        assert_eq!(warm_slower.outcome, GateOutcome::Fail);

        let bundle = evaluate(
            "app",
            &app,
            None,
            Some(&tableau(1600.0, 1300.0, 10)),
            RequestPath::DeployedBundle,
        );
        assert_eq!(bundle.outcome, GateOutcome::NotEvaluable);
        assert_eq!(bundle.indicative, Some(GateOutcome::Pass));
        assert_eq!(reasons(&bundle), [G5LimitReason::HostingNotMeasured]);

        // The bundle path leaves out only costs that add time: a median slower than Tableau's
        // there is slower for users too, and fails the gate although hosting is unmeasured.
        let bundle_slower = evaluate(
            "app",
            &app,
            None,
            Some(&tableau(1600.0, 1100.0, 10)),
            RequestPath::DeployedBundle,
        );
        assert_eq!(bundle_slower.outcome, GateOutcome::Fail);
        assert_eq!(reasons(&bundle_slower), [G5LimitReason::HostingNotMeasured]);
        let failing: Vec<G5CheckKind> = bundle_slower
            .checks
            .iter()
            .filter(|c| c.outcome == GateOutcome::Fail)
            .map(|c| c.check)
            .collect();
        assert_eq!(failing, [G5CheckKind::WarmMedian]);
        // Through the validation endpoint the same numbers only indicate.
        let endpoint = evaluate(
            "app",
            &app,
            None,
            Some(&tableau(1600.0, 1100.0, 10)),
            RequestPath::ValidationEndpoint,
        );
        assert_eq!(endpoint.outcome, GateOutcome::NotEvaluable);
        assert_eq!(endpoint.indicative, Some(GateOutcome::Fail));

        let short = evaluate(
            "app",
            &app,
            None,
            Some(&tableau(1600.0, 1300.0, 4)),
            RequestPath::DeployedConnector,
        );
        assert_eq!(reasons(&short), [G5LimitReason::ReferenceNotComparable]);
        assert!(short.limits[0].message.contains("4 cold and 4 warm"));
    }

    #[test]
    fn a_load_after_idling_is_held_to_the_warm_ceiling() {
        let idle = |load_ms: Option<f64>| G5IdleLoad {
            dashboard: "Overview".into(),
            idle_seconds: 400.0,
            load_ms,
            slowest_query_ms: load_ms.map(|l| l - 200.0),
            within_ceiling: load_ms.map(|l| l <= G5_LOAD_CEILING_MS),
            failure: load_ms
                .is_none()
                .then(|| "no mark for query a after 60 s".into()),
        };
        let mut app = measurement(&[1500.0; 10], &[1200.0; 10]);
        let tableau = tableau(1600.0, 1300.0, 10);
        let verdict = |app: &G5Measurement| {
            let report = evaluate(
                "app",
                app,
                None,
                Some(&tableau),
                RequestPath::DeployedConnector,
            );
            (report.outcome, report.idle.is_some())
        };
        app.idle = Some(idle(Some(4800.0)));
        assert_eq!(verdict(&app), (GateOutcome::Pass, true));
        app.idle = Some(idle(Some(10_400.0)));
        assert_eq!(verdict(&app), (GateOutcome::Fail, true));
        // A load that failed for another reason measured nothing.
        app.idle = Some(idle(None));
        assert_eq!(verdict(&app), (GateOutcome::NotEvaluable, true));
        // One that drew nothing within the timeout is known to be over the ceiling.
        let mut timed_out = idle(None);
        timed_out.within_ceiling = Some(false);
        app.idle = Some(timed_out);
        assert_eq!(verdict(&app), (GateOutcome::Fail, true));
        // On the bundle path a slow idle load fails the gate: hosting could only add to it.
        app.idle = Some(idle(Some(14_900.0)));
        let bundle = evaluate(
            "app",
            &app,
            None,
            Some(&tableau),
            RequestPath::DeployedBundle,
        );
        assert_eq!(bundle.outcome, GateOutcome::Fail);
        assert_eq!(bundle.indicative, Some(GateOutcome::Fail));
        assert_eq!(reasons(&bundle), [G5LimitReason::HostingNotMeasured]);
        let check = bundle.checks.last().unwrap();
        assert_eq!(
            (check.dashboard.as_str(), check.check, check.binds),
            ("Overview", G5CheckKind::IdleLoad, true)
        );
        assert_eq!(bundle.dashboards[0].indicative, Some(GateOutcome::Fail));
    }

    #[test]
    fn lost_loads_fail_a_median_only_when_even_the_best_case_is_slower() {
        let tableau = tableau(1600.0, 1300.0, 10);
        let lose = |cold: &[f64], failures: usize, timeouts: &[f64]| {
            let mut app = measurement(cold, &[1000.0; 10]);
            app.dashboards[0].failures = vec!["cold: lost".into(); failures];
            app.dashboards[0].cold_timeouts = timeouts.to_vec();
            let report = evaluate(
                "app",
                &app,
                None,
                Some(&tableau),
                RequestPath::DeployedBundle,
            );
            let cold = report
                .checks
                .iter()
                .find(|c| c.check == G5CheckKind::ColdMedian)
                .unwrap()
                .outcome;
            (cold, report.outcome)
        };
        let fail = GateOutcome::Fail;
        let ne = GateOutcome::NotEvaluable;
        // Seven finished at 1,700 ms; three lost loads at 0 ms would still leave the median
        // at 1,700 ms: slower whatever they were.
        assert_eq!(lose(&[1700.0; 7], 3, &[]), (fail, fail));
        // Five finished at 1,700 ms, five lost: as fast as possible they pull the median to 850.
        assert_eq!(lose(&[1700.0; 5], 5, &[]), (ne, ne));
        // But lost because nothing was drawn in 60 s, they were slower, not faster.
        assert_eq!(lose(&[1700.0; 5], 5, &[60_000.0; 5]), (fail, fail));
        // A warm load that timed out is over the ceiling.
        let mut app = measurement(&[1000.0; 10], &[1000.0; 9]);
        app.dashboards[0].failures = vec!["warm 3: timed out".into()];
        app.dashboards[0].warm_timeouts = vec![60_000.0];
        let report = evaluate(
            "app",
            &app,
            None,
            Some(&tableau),
            RequestPath::DeployedBundle,
        );
        assert_eq!(report.outcome, fail);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.check == G5CheckKind::WarmCeiling
                    && c.outcome == fail
                    && c.message.contains("at least 60000 ms"))
        );
    }
}
