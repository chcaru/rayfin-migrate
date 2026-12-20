//! Tests of `rayfin-migrate oracle capture`. The checks that need no browser run by default; the
//! live one is ignored (it needs a browser and network access to Tableau Public) and runs with
//! `cargo test -p rayfin-migrate --test oracle -- --ignored`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::process::{Command, Output};

use rfm_testkit::Fixture;
use serde_json::Value;

fn oracle_capture(args: &[&str], browser: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"));
    command.args(["oracle", "capture"]).args(args);
    if let Some(browser) = browser {
        command.env("RFM_BROWSER", browser);
    }
    command.output().expect("cannot run rayfin-migrate")
}

fn assert_fails_closed(output: &Output, expected: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(output.stdout.is_empty(), "nothing on stdout on failure");
    assert!(stderr.contains("error:"), "stderr: {stderr}");
    assert!(stderr.contains(expected), "stderr: {stderr}");
}

#[test]
fn rejects_a_url_that_is_not_http() {
    let output = oracle_capture(&["ftp://example.invalid/views/Book/View"], None);
    assert_fails_closed(&output, "http");
}

#[test]
fn reports_a_missing_browser() {
    let missing = Fixture::new("placeholder.txt", b"");
    let browser = missing.dir().join("no-such-browser.exe");
    let output = oracle_capture(
        &["https://example.invalid/views/Book/View"],
        Some(browser.to_str().unwrap()),
    );
    assert_fails_closed(&output, "RFM_BROWSER");
}

#[test]
fn rejects_an_invalid_scenarios_file() {
    for (contents, expected) in [
        (&b"{ not json"[..], "scenarios.json"),
        (
            br#"{"scenarios": [{"id": "x", "steps": [{"op": "fly"}]}]}"#,
            "scenarios.json",
        ),
        (
            br#"{"scenarios": [{"id": "a", "steps": []}, {"id": "a", "steps": []}]}"#,
            "twice",
        ),
    ] {
        let file = Fixture::new("scenarios.json", contents);
        let output = oracle_capture(
            &[
                "https://example.invalid/views/Book/View",
                "--scenarios",
                file.path().to_str().unwrap(),
            ],
            None,
        );
        assert_fails_closed(&output, expected);
    }
}

#[test]
fn needs_a_view_url() {
    let output = oracle_capture(&[], None);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

fn story_view() -> String {
    rfm_testkit::corpus::manifest()
        .get("twoeras")
        .expect("corpus entry")
        .source_page
        .clone()
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn story_capture_fails_closed_unless_partial_results_are_allowed() {
    let url = story_view();

    let output = oracle_capture(&[&url], None);
    assert_fails_closed(&output, "storyContained");

    let dir = Fixture::new("placeholder.txt", b"");
    let out = dir.dir().join("capture.json");
    let output = oracle_capture(
        &[&url, "--allow-partial", "--out", out.to_str().unwrap()],
        None,
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let summary: Value = serde_json::from_slice(&output.stdout).expect("summary JSON");
    assert!(summary["failures"].as_u64().unwrap() > 0);
    assert_eq!(
        summary["failures"], summary["worksheets"],
        "every worksheet failed"
    );

    let capture: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    let worksheets: Vec<&Value> = capture["scenarios"][0]["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|sheet| sheet["worksheets"].as_array().unwrap())
        .collect();
    assert!(!worksheets.is_empty());
    for worksheet in worksheets {
        assert_eq!(
            worksheet["data"]["status"], "failed",
            "{}",
            worksheet["data"]
        );
        assert_eq!(worksheet["data"]["reason"], "storyContained");
    }
}
