//! Tableau's load time for a view as a series, for gate G5: the oracle harness loads the view's
//! host page `runs` times cold (a new browser with an empty profile per load) and `runs` times warm
//! (one browser, one unmeasured load, then a new tab per load), one load at a time with a pause
//! before each, and records each load's time from navigation start to Tableau's
//! `firstinteractive` event.
//!
//! It is polite to the server: loads never overlap, a pause comes before every load but the
//! first, and the number of runs is capped at [`MAX_SERIES_RUNS`] per series.

use std::time::{Duration, SystemTime};

use rfm_ir::gates::{G5Series, TableauTiming};
use serde_json::json;

use super::browser::Browser;
use super::host::{HostServer, embedding_api_url, host_page};
use super::payload::{Outcome, WireDescription, decode};
use super::session::{Tab, rfc3339, timeout_ms};
use super::{CaptureOptions, HARNESS_VERSION, OracleError};

/// The most loads per series the harness makes.
pub const MAX_SERIES_RUNS: u32 = 10;

/// The default pause before each load.
pub const SERIES_PAUSE: Duration = Duration::from_secs(10);

/// What ends a load, as recorded in the series.
pub const END_CONDITION: &str = "Tableau's firstinteractive event on the <tableau-viz> element \
     (Embedding API v3: raised once the view's initial render has completed and it accepts \
     interaction), timed from the host page's navigation start";

/// A series to take.
#[derive(Clone)]
pub struct SeriesRequest {
    /// The published view's address.
    pub view_url: String,
    /// Loads per series, capped at [`MAX_SERIES_RUNS`].
    pub runs: u32,
    /// The pause before each load but the first.
    pub pause: Duration,
    /// Browser, viewport, timeouts and progress, as for a capture.
    pub options: CaptureOptions,
}

/// Takes the series. Loads that fail are recorded in [`TableauTiming::failures`]; only a request
/// that cannot start is an error.
///
/// # Errors
///
/// When the view's address is not one the harness can embed or the host page cannot be served.
pub fn load_series(request: &SeriesRequest) -> Result<TableauTiming, OracleError> {
    embedding_api_url(&request.view_url)?;
    let options = &request.options;
    let runs = request.runs.clamp(1, MAX_SERIES_RUNS);
    let server = HostServer::start(host_page(
        &request.view_url,
        options.viewport,
        options.refresh,
    )?)?;
    let page = server.url();
    let mut paused = false;
    let mut pause = || {
        if paused {
            std::thread::sleep(request.pause);
        }
        paused = true;
    };
    let report = |message: &str| {
        if let Some(progress) = &options.progress {
            progress(message);
        }
    };
    let mut timing = TableauTiming {
        view_url: request.view_url.clone(),
        sheet: String::new(),
        measured_at: rfc3339(SystemTime::now()),
        browser: String::new(),
        harness_version: HARNESS_VERSION.to_owned(),
        end_condition: END_CONDITION.to_owned(),
        pause_ms: u64::try_from(request.pause.as_millis()).unwrap_or(u64::MAX),
        cold: G5Series::default(),
        warm: G5Series::default(),
        failures: Vec::new(),
    };

    let mut cold = Vec::new();
    for run in 1..=runs {
        pause();
        report(&format!("Tableau cold load {run} of {runs}"));
        let outcome = Browser::launch(&options.launch).map_err(|e| e.to_string());
        let outcome = outcome.and_then(|browser| {
            timing.browser = format!("{} {}", browser.info().name, browser.info().version);
            load(&browser, &page, options, timing.sheet.is_empty())
        });
        match outcome {
            Ok((ms, sheet)) => {
                cold.push(ms);
                if let Some(sheet) = sheet {
                    timing.sheet = sheet;
                }
            }
            Err(message) => timing.failures.push(format!("cold {run}: {message}")),
        }
    }

    let mut warm = Vec::new();
    match Browser::launch(&options.launch) {
        Ok(browser) => {
            pause();
            report("Tableau warm-up load");
            match load(&browser, &page, options, timing.sheet.is_empty()) {
                Ok((_, Some(sheet))) => timing.sheet = sheet,
                Ok(_) => {}
                Err(message) => timing.failures.push(format!("warm-up: {message}")),
            }
            for run in 1..=runs {
                pause();
                report(&format!("Tableau warm load {run} of {runs}"));
                match load(&browser, &page, options, false) {
                    Ok((ms, _)) => warm.push(ms),
                    Err(message) => timing.failures.push(format!("warm {run}: {message}")),
                }
            }
        }
        Err(error) => timing
            .failures
            .push(format!("warm: cannot start a browser: {error}")),
    }
    timing.cold = G5Series::new(cold);
    timing.warm = G5Series::new(warm);
    Ok(timing)
}

/// One load in a new tab of `browser`: milliseconds from navigation start to `firstinteractive`,
/// and the sheet the view opened on when `describe` is set (read after the timing ends).
fn load(
    browser: &Browser,
    page: &str,
    options: &CaptureOptions,
    describe: bool,
) -> Result<(f64, Option<String>), String> {
    let tab = Tab::open(browser.cdp(), options).map_err(|e| e.to_string())?;
    let timeout = options.load_timeout;
    tab.navigate(page, timeout).map_err(|e| e.to_string())??;
    let args = json!({ "timeoutMs": timeout_ms(timeout) });
    let ms = match tab
        .run("waitReady", args, timeout)
        .map_err(|e| e.to_string())?
    {
        Outcome::Ok { value, .. } => value["firstInteractiveMs"]
            .as_f64()
            .ok_or_else(|| format!("no firstInteractiveMs in {value}"))?,
        Outcome::Failed(failure) => return Err(failure.to_string()),
    };
    if !describe {
        return Ok((ms, None));
    }
    let args = json!({ "timeoutMs": timeout_ms(options.call_timeout) });
    let sheet = match tab
        .run("describe", args, options.call_timeout)
        .map_err(|e| e.to_string())?
    {
        Outcome::Ok { value, .. } => decode::<WireDescription>("describe", value)
            .ok()
            .map(|d| d.active_sheet),
        Outcome::Failed(_) => None,
    };
    Ok((ms, sheet))
}
