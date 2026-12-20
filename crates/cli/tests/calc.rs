//! End-to-end tests of `rayfin-migrate calc parse`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::process::{Command, Output};

use rfm_testkit::Fixture;
use serde_json::{Value, json};

fn rayfin_migrate(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(args)
        .output()
        .expect("cannot run rayfin-migrate")
}

fn json_of(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("stdout must be JSON")
}

#[test]
fn parse_prints_the_tree_references_features_and_diagnostics() {
    let output = rayfin_migrate(&[
        "calc",
        "parse",
        "if SUM([Sales]) > [Parameters].[Goal] then {fixed [Region] : sum([Sales])} end // note",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = json_of(&output);
    assert_eq!(report["ok"], json!(true));
    assert_eq!(report["expr"]["type"], json!("if"));
    assert_eq!(
        report["canonical"],
        json!("IF SUM([Sales]) > [Parameters].[Goal] THEN {FIXED [Region] : sum([Sales])} END")
    );
    assert_eq!(
        report["references"],
        json!([
            {"type": "field", "name": "Sales", "span": {"start": 7, "end": 14}},
            {"type": "parameter", "name": "Goal", "span": {"start": 18, "end": 37}},
            {"type": "field", "name": "Region", "span": {"start": 50, "end": 58}},
        ])
    );
    assert_eq!(report["features"]["aggregate"], json!(true));
    assert_eq!(report["features"]["lodKinds"], json!(["fixed"]));
    assert_eq!(report["features"]["functions"], json!(["SUM"]));
    assert_eq!(report["comments"][0]["text"], json!("// note"));
    assert_eq!(report["diagnostics"], json!([]));
}

#[test]
fn a_formula_with_errors_prints_json_and_exits_with_1() {
    let output = rayfin_migrate(&["calc", "parse", "1 +"]);
    assert_eq!(output.status.code(), Some(1));
    let report = json_of(&output);
    assert_eq!(report["ok"], json!(false));
    assert_eq!(report["diagnostics"][0]["code"], json!("CALC0010"));
    assert_eq!(
        report["diagnostics"][0]["location"]["span"],
        json!({"start": 3, "end": 3})
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with("error: the formula has 1 error"),
        "{stderr}"
    );

    // Warnings alone do not fail the command.
    let output = rayfin_migrate(&["calc", "parse", "MYSTERY([a])"]);
    assert!(output.status.success());
    assert_eq!(
        json_of(&output)["diagnostics"][0]["code"],
        json!("CALC0030")
    );
}

#[test]
fn parse_reads_a_file_and_accepts_a_leading_minus() {
    let fixture = Fixture::new("formula.txt", "\u{feff}-[a]\r\n+ 1".as_bytes());
    let output = rayfin_migrate(&["calc", "parse", "--file", fixture.path().to_str().unwrap()]);
    assert!(output.status.success());
    let report = json_of(&output);
    assert_eq!(report["formula"], json!("-[a]\r\n+ 1"));
    assert_eq!(report["canonical"], json!("-[a] + 1"));

    let output = rayfin_migrate(&["calc", "parse", "-1"]);
    assert!(output.status.success());
    assert_eq!(json_of(&output)["canonical"], json!("-1"));

    let fixture = Fixture::new("bad.txt", &[0xFF, 0xFE, 0x00]);
    let output = rayfin_migrate(&["calc", "parse", "--file", fixture.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("is not UTF-8 text"));
}

#[test]
fn parse_needs_exactly_one_formula() {
    for args in [
        &["calc", "parse"][..],
        &["calc", "parse", "1", "--file", "x.txt"][..],
    ] {
        let output = rayfin_migrate(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn deeply_nested_formulas_do_not_overflow_the_stack() {
    let n = rfm_calc::MAX_DEPTH - 1;
    let formula = format!("{}1{}", "IF [a] THEN ".repeat(n), " END".repeat(n));
    let output = rayfin_migrate(&["calc", "parse", &formula]);
    assert!(output.status.success());
    let too_deep = format!("({formula})");
    let output = rayfin_migrate(&["calc", "parse", &too_deep]);
    assert_eq!(output.status.code(), Some(1));
    // The JSON nests deeper than serde_json reads by default (128 levels), so search the text.
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("\"code\": \"CALC0020\""));
}
