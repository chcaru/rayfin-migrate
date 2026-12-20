//! Live tests of the oracle harness against Tableau Public.
//!
//! They are ignored by default because they need a Chromium-family browser (found automatically,
//! or named by `RFM_BROWSER`) and network access to `public.tableau.com`. Run them with:
//!
//! ```text
//! cargo test -p rfm-validate --test live -- --ignored --test-threads=1
//! ```
//!
//! The views come from `corpus/manifest.toml`. The tests assert structure and relationships only,
//! never data values or names that belong to the samples, and they write nothing to disk.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use rfm_ir::oracle::{
    AllowableValues, DataCapture, FailureReason, NativeValue, OracleCapture, Scenario,
    ScenarioCapture, SelectionMode, SheetType, Step, SummaryData, VisualSpecCapture,
};
use rfm_validate::oracle::{
    Browser, CaptureRequest, EvidenceRequest, LaunchOptions, OracleError, capture,
    capture_evidence, process_profile_prefix,
};

fn view_url(id: &str) -> String {
    rfm_testkit::corpus::manifest()
        .get(id)
        .unwrap_or_else(|| panic!("no corpus entry `{id}`"))
        .source_page
        .clone()
}

fn request(id: &str) -> CaptureRequest {
    let mut request = CaptureRequest::new(view_url(id));
    request.options.progress = Some(Arc::new(|message: &str| eprintln!("{message}")));
    request
}

fn run(request: &CaptureRequest) -> OracleCapture {
    let started = std::time::Instant::now();
    let capture = capture(request).unwrap_or_else(|e| panic!("capture failed: {e}"));
    eprintln!(
        "capture took {} ms (first interactive {} ms, {} load attempt(s))",
        started.elapsed().as_millis(),
        capture.timings.first_interactive_ms,
        capture.timings.load_attempts
    );
    capture
}

/// Every worksheet's data in visiting order; a failed worksheet fails the test.
fn captured_data(capture: &ScenarioCapture) -> Vec<(&str, &SummaryData)> {
    capture
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.worksheets)
        .map(|worksheet| match &worksheet.data {
            DataCapture::Captured(data) => (worksheet.name.as_str(), data),
            DataCapture::Failed(failure) => {
                panic!("scenario `{}`: worksheet failed: {failure:?}", capture.id)
            }
        })
        .collect()
}

/// The worksheets of `other` whose data differs from the same worksheet in `base`.
fn changed<'a>(base: &ScenarioCapture, other: &'a ScenarioCapture) -> Vec<&'a str> {
    let base = captured_data(base);
    let other = captured_data(other);
    let names = |data: &[(&str, &SummaryData)]| {
        data.iter()
            .map(|(n, _)| (*n).to_owned())
            .collect::<Vec<String>>()
    };
    assert_eq!(
        names(&base),
        names(&other),
        "both scenarios visit the same worksheets"
    );
    base.iter()
        .zip(other)
        .filter(|((_, a), (_, b))| a != b)
        .map(|(_, (name, _))| name)
        .collect()
}

fn assert_well_formed(data: &SummaryData) {
    assert!(!data.columns.is_empty(), "a captured worksheet has columns");
    assert_eq!(u64::try_from(data.rows.len()).unwrap(), data.row_count);
    for row in &data.rows {
        assert_eq!(
            row.len(),
            data.columns.len(),
            "every row has one cell per column"
        );
    }
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn lod_captures_three_worksheets_with_data_and_visual_specs() {
    let capture = run(&request("lod"));

    assert!(capture.failures().is_empty(), "{:?}", capture.failures());
    assert!(capture.visual_spec_failures().is_empty());
    assert_eq!(capture.scenarios.len(), 1);
    let default = &capture.scenarios[0];
    assert!(default.failure.is_none());
    assert!(default.steps.is_empty());
    assert_eq!(default.sheets.len(), capture.source.published_sheets.len());
    assert!(capture.timings.first_interactive_ms > 0);

    let worksheets: Vec<_> = default.sheets.iter().flat_map(|s| &s.worksheets).collect();
    assert_eq!(worksheets.len(), 3);
    for worksheet in worksheets {
        let DataCapture::Captured(data) = &worksheet.data else {
            panic!("worksheet failed: {:?}", worksheet.data);
        };
        assert_well_formed(data);
        assert!(data.row_count > 0);
        let Some(VisualSpecCapture::Captured(spec)) = &worksheet.visual_specification else {
            panic!(
                "visual specification missing: {:?}",
                worksheet.visual_specification
            );
        };
        assert!(!spec.marks.is_empty());
        assert!(usize::try_from(spec.active_marks_index).unwrap() < spec.marks.len());
    }
    for sheet in &default.sheets {
        if sheet.sheet_type == SheetType::Dashboard {
            assert!(sheet.size.is_some());
            let shown: Vec<_> = sheet
                .objects
                .iter()
                .filter_map(|o| o.worksheet.as_deref())
                .collect();
            for worksheet in &sheet.worksheets {
                assert!(
                    shown.contains(&worksheet.name.as_str()),
                    "every worksheet has a zone"
                );
            }
        }
    }
}

/// One scenario per list parameter, setting it to another of its allowed values.
fn parameter_scenarios(capture: &OracleCapture) -> Vec<(Scenario, String, NativeValue)> {
    capture
        .parameters
        .iter()
        .enumerate()
        .filter_map(|(index, parameter)| {
            let AllowableValues::List { values } = &parameter.allowable else {
                return None;
            };
            let other = values.iter().find(|v| v.value != parameter.current.value)?;
            let step = Step::SetParameter {
                name: parameter.name.clone(),
                value: other.value.clone(),
            };
            let scenario = Scenario {
                id: format!("parameter-{index}"),
                steps: vec![step],
            };
            Some((scenario, parameter.name.clone(), other.value.clone()))
        })
        .collect()
}

/// One scenario per worksheet of the initial sheet, selecting the first row's value of its first
/// non-null string column. Some worksheets are not action sources and some values are internal
/// (Tableau's measure names) and select nothing; the test needs one selection that drives others.
fn selection_scenarios(default: &ScenarioCapture) -> Vec<(Scenario, String)> {
    default.sheets[0]
        .worksheets
        .iter()
        .enumerate()
        .filter_map(|(index, worksheet)| {
            let DataCapture::Captured(data) = &worksheet.data else {
                return None;
            };
            let first = data.rows.first()?;
            let column = data.columns.iter().zip(first).position(|(column, cell)| {
                column.data_type == "string" && cell.value != NativeValue::Null
            })?;
            let step = Step::SelectMarks {
                worksheet: worksheet.name.clone(),
                field: data.columns[column].field_name.clone(),
                values: vec![first[column].value.clone()],
                mode: SelectionMode::Replace,
            };
            let scenario = Scenario {
                id: format!("select-{index}"),
                steps: vec![step],
            };
            Some((scenario, worksheet.name.clone()))
        })
        .collect()
}

fn no_steps(id: &str) -> Scenario {
    Scenario {
        id: id.to_owned(),
        steps: Vec::new(),
    }
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn hr_scenarios_change_downstream_data_and_reset_restores_the_default() {
    // A first capture tells which parameters, worksheets and values exist; nothing is hard-coded.
    let mut probe = request("hr");
    probe.options.visual_spec = false;
    let probe = run(&probe);
    assert!(probe.scenarios[0].failure.is_none());

    let parameters = parameter_scenarios(&probe);
    assert!(!parameters.is_empty(), "the sample has list parameters");
    let selections = selection_scenarios(&probe.scenarios[0]);
    assert!(!selections.is_empty());

    let mut scenarios: Vec<Scenario> = parameters.iter().map(|(s, _, _)| s.clone()).collect();
    scenarios.push(no_steps("again-after-parameters"));
    scenarios.extend(selections.iter().map(|(s, _)| s.clone()));
    scenarios.push(no_steps("again-after-selections"));

    let mut request = request("hr");
    request.options.visual_spec = false;
    request.options.sheets = vec![probe.source.initial_sheet.clone()];
    request.scenarios = scenarios;
    let capture = run(&request);

    let default = capture.scenario("default").expect("default scenario");
    assert!(default.failure.is_none());
    assert!(
        default.timings.reset_ms.is_none(),
        "the first scenario needs no reset"
    );
    // Two captures in separate browsers agree on the same view.
    let mut probe_default = probe.scenarios[0].clone();
    probe_default
        .sheets
        .retain(|sheet| sheet.name == probe.source.initial_sheet);
    assert!(
        changed(&probe_default, default).is_empty(),
        "captures are reproducible"
    );

    let mut parameter_changed = 0;
    for (scenario, name, value) in &parameters {
        let result = capture.scenario(&scenario.id).unwrap();
        assert!(result.failure.is_none(), "{:?}", result.failure);
        assert!(result.timings.reset_ms.is_some());
        assert_eq!(result.timings.steps_ms.len(), 1);
        let held = result
            .state
            .parameters
            .iter()
            .find(|p| &p.name == name)
            .unwrap();
        assert_eq!(
            &held.value.value, value,
            "the effective state shows the new value"
        );
        // Every other parameter holds its default: the previous scenario's change was reset.
        for other in result.state.parameters.iter().filter(|p| &p.name != name) {
            let initial = default
                .state
                .parameters
                .iter()
                .find(|p| p.name == other.name)
                .unwrap();
            assert_eq!(other.value, initial.value);
        }
        if !changed(default, result).is_empty() {
            parameter_changed += 1;
        }
    }
    assert!(
        parameter_changed > 0,
        "some parameter drives some worksheet"
    );

    let mut downstream = 0;
    for (scenario, source) in &selections {
        let result = capture.scenario(&scenario.id).unwrap();
        if let Some(failure) = &result.failure {
            assert_eq!(failure.reason, FailureReason::NoMatch, "{failure:?}");
            continue;
        }
        assert!(result.timings.reset_ms.is_some());
        let selected = result
            .state
            .selections
            .iter()
            .find(|s| &s.worksheet == source)
            .unwrap();
        assert!(
            selected.tables.iter().any(|t| !t.rows.is_empty()),
            "the mark is selected"
        );
        if changed(default, result).iter().any(|name| name != source) {
            downstream += 1;
        }
    }
    assert!(
        downstream > 0,
        "selecting a mark on an action source changes another worksheet"
    );

    for id in ["again-after-parameters", "again-after-selections"] {
        let again = capture.scenario(id).unwrap();
        assert!(again.failure.is_none());
        assert!(again.timings.reset_ms.is_some());
        assert_eq!(
            again.state, default.state,
            "the reset restores the default state"
        );
        assert!(
            changed(default, again).is_empty(),
            "the reset restores the default data"
        );
    }
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn story_sheets_fail_closed_as_story_contained() {
    let capture = run(&request("twoeras"));

    let story = capture
        .source
        .published_sheets
        .iter()
        .find(|s| s.sheet_type == SheetType::Story)
        .expect("the sample publishes a story");
    let points: Vec<_> = capture.scenarios[0]
        .sheets
        .iter()
        .filter_map(|sheet| sheet.story_point.as_ref())
        .filter(|point| point.story == story.name)
        .collect();
    assert!(points.len() > 1, "every story point is visited");
    assert!(
        points.windows(2).all(|pair| pair[0].index < pair[1].index),
        "each story point is visited once, in order"
    );

    let failures = capture.failures();
    assert!(
        !failures.is_empty(),
        "story worksheets cannot be read and must not look empty"
    );
    for failure in &failures {
        assert_eq!(
            failure.failure.reason,
            FailureReason::StoryContained,
            "{failure:?}"
        );
        assert!(failure.story_point.is_some());
        assert!(failure.worksheet.is_some());
    }
}

fn is_running(pid: u32) -> bool {
    if cfg!(windows) {
        let filter = format!("PID eq {pid}");
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &filter, "/NH"])
            .output()
            .expect("tasklist");
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .any(|word| word == pid.to_string())
    } else {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

/// The temporary profiles this test process has created and not removed. Only this process's:
/// captures running elsewhere on the machine at the same time have their own, and must not
/// count as left behind by these tests (which run one at a time, `--test-threads=1`).
fn profiles() -> BTreeSet<PathBuf> {
    let prefix = process_profile_prefix();
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path())
        .collect()
}

#[test]
#[ignore = "needs a browser"]
fn the_browser_and_its_profile_go_away_when_the_owner_panics() {
    let (pid, profile) = std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let owner = scope.spawn(move || {
            let browser = Browser::launch(&LaunchOptions::default()).expect("launch");
            tx.send((
                browser.pid().expect("pid"),
                browser.profile_dir().to_owned(),
            ))
            .unwrap();
            panic!("the owner panics while holding the browser");
        });
        let launched = rx.recv().expect("the browser started");
        assert!(owner.join().is_err());
        launched
    });
    assert!(!is_running(pid), "the browser process {pid} was stopped");
    assert!(
        !profile.exists(),
        "the profile {} was removed",
        profile.display()
    );
}

#[test]
#[ignore = "needs a browser"]
fn a_capture_cleans_up_when_the_caller_panics_mid_capture() {
    let before = profiles();
    let mut request = CaptureRequest::new("https://example.invalid/views/Book/View");
    // The progress callback runs on the caller's thread; panicking there unwinds through
    // `capture` right after the browser has started.
    request.options.progress = Some(Arc::new(|message: &str| {
        assert!(!message.starts_with("browser:"), "the caller panics");
    }));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| capture(&request)));
    assert!(result.is_err(), "the panic propagates");
    let left: Vec<_> = profiles().difference(&before).cloned().collect();
    assert!(left.is_empty(), "profiles left behind: {left:?}");
}

/// A stand-in for a Tableau origin that accepts every connection and never answers: the host
/// page's Embedding API script never arrives, so the view never becomes interactive. Needs a
/// browser, not the network.
fn origin_that_never_answers() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        // Holds every connection open; the thread ends with the test process.
        let held: Vec<_> = listener.incoming().map_while(Result::ok).collect();
        drop(held);
    });
    format!("http://{address}/views/Never/Settles")
}

/// Runs `capture` (a data or an evidence capture with a 5 s limit) against a view that never
/// settles, and checks that it ends as a time-out, soon, with the browser and profile gone.
fn times_out(capture: impl FnOnce(rfm_validate::oracle::Progress) -> Result<(), OracleError>) {
    let before = profiles();
    let pid = Arc::new(std::sync::Mutex::new(None::<u32>));
    let seen = Arc::clone(&pid);
    let progress: rfm_validate::oracle::Progress = Arc::new(move |line: &str| {
        eprintln!("{line}");
        if let Some(rest) = line.split("(pid ").nth(1) {
            *seen.lock().unwrap() = rest.trim_end_matches(')').parse().ok();
        }
    });
    let began = std::time::Instant::now();
    let result = capture(progress);
    let took = began.elapsed();
    match result {
        Err(OracleError::TimedOut { limit, during }) => {
            assert_eq!(limit, std::time::Duration::from_secs(5));
            assert!(!during.is_empty(), "the time-out names the last step");
        }
        other => panic!("expected a time-out, got {other:?}"),
    }
    // The limit counts from the call; stopping the browser and removing the profile follow.
    assert!(took < std::time::Duration::from_secs(30), "took {took:?}");
    let pid = pid
        .lock()
        .unwrap()
        .expect("the progress named the browser's process");
    assert!(!is_running(pid), "the browser process {pid} was stopped");
    let left: Vec<_> = profiles().difference(&before).cloned().collect();
    assert!(left.is_empty(), "profiles left behind: {left:?}");
}

#[test]
#[ignore = "needs a browser"]
fn a_capture_of_a_view_that_never_settles_times_out_and_stops_its_browser() {
    let view_url = origin_that_never_answers();
    times_out(|progress| {
        let mut request = CaptureRequest::new(view_url);
        request.options.time_limit = Some(std::time::Duration::from_secs(5));
        request.options.progress = Some(progress);
        capture(&request).map(drop)
    });
}

#[test]
#[ignore = "needs a browser"]
fn an_evidence_capture_of_a_view_that_never_settles_times_out_and_stops_its_browser() {
    let view_url = origin_that_never_answers();
    times_out(|progress| {
        let mut request = EvidenceRequest::new(view_url);
        request.options.time_limit = Some(std::time::Duration::from_secs(5));
        request.options.progress = Some(progress);
        capture_evidence(&request).map(drop)
    });
}
