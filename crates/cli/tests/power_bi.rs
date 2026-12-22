//! End-to-end tests of the Power BI inventory command.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Output};

use rfm_testkit::powerbi::{
    ENTRY, FIXTURES, MODEL_SALES, PAGES, REPORT, WRAPPER, base_card_model, card,
    cli_page as project, cli_refused_visual as project_with_refusal,
    cli_sentinels::{
        ANNOTATION_NAME, ANNOTATION_VALUE, EXPRESSION, LITERAL, OPTION, PAGE_FOLDER, PAGE_LABEL,
        PAGE_NAME, REFUSED_FOLDER, REFUSED_KIND, REFUSED_NAME, UNKNOWN_PROPERTY, UNKNOWN_VALUE,
        VISUAL_FOLDER, VISUAL_NAME,
    },
    page, put_page, put_visual, schema,
};
use serde_json::{Value, json};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
}

fn inventory(path: &Path, summary: bool, cwd: Option<&Path>) -> Output {
    let mut command = cli();
    command.args(["power-bi", "inventory"]).arg(path);
    if summary {
        command.arg("--summary");
    }
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.output().expect("cannot run rayfin-migrate")
}

fn report(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert!(output.stdout.ends_with(b"\n"));
    serde_json::from_slice(&output.stdout).expect("stdout must be JSON")
}

#[test]
fn full_output_has_a_deterministic_inventory_shape_for_each_input_form() {
    let tree = project();
    let wrapper = Path::new(WRAPPER);
    let report_folder = tree.root().join(wrapper.parent().unwrap());
    for (path, cwd) in [
        (tree.root(), None),
        (Path::new(ENTRY), Some(tree.root())),
        (
            Path::new(wrapper.file_name().unwrap()),
            Some(report_folder.as_path()),
        ),
    ] {
        let output = inventory(path, false, cwd);
        let full = report(&output);
        let keys: BTreeSet<_> = full
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "source",
                "report",
                "reportStatus",
                "model",
                "pages",
                "openingPage",
                "bookmarks",
                "bookmarkOrder",
                "extensions",
                "excludedParts",
                "coverage",
                "counts",
                "diagnostics",
                "diagnosticCounts",
                "limitRefusals",
            ])
        );
        assert_eq!(output.stdout, inventory(path, false, cwd).stdout);
    }
}

#[test]
fn help_explains_the_sensitivity_of_the_full_output() {
    let output = cli()
        .args(["power-bi", "inventory", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = std::str::from_utf8(&output.stdout)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(help.contains("The complete output is as sensitive as the report."));
    assert!(help.contains("Use --summary for counts and codes that are safe to share."));
}

#[test]
fn app_input_summary_redacts_the_record_but_writes_the_app() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../powerbi/tests/fixtures/p4a_page");
    let scratch = tempfile::tempdir().unwrap();
    let app = scratch.path().join("app-input.json");
    let run = |summary: bool, out: &Path| {
        let mut command = cli();
        command
            .args(["power-bi", "app-input"])
            .arg(&project)
            .arg("--out")
            .arg(out);
        if summary {
            command.arg("--summary");
        }
        command.output().unwrap()
    };
    let full = run(false, &app);
    assert!(
        full.status.success(),
        "{}",
        String::from_utf8_lossy(&full.stderr)
    );
    assert!(String::from_utf8_lossy(&full.stderr).contains("produced, not compared with Power BI"));
    let record: Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(record["format"], "power-bi-record/1");
    assert!(record.get("fixture").is_none());
    assert_eq!(record["openingPage"], "workshop");
    assert_eq!(record["pages"][0]["outcome"], "producedNotCompared");
    let summary_app = scratch.path().join("summary-app-input.json");
    let summarized = run(true, &summary_app);
    assert!(summarized.status.success());
    let summary: Value = serde_json::from_slice(&summarized.stdout).unwrap();
    assert_eq!(summary["outcome"], "producedNotCompared");
    assert_eq!(summary["pages"], 5);
    for name in ["p4a_page", "workshop", "Satin Parcels"] {
        assert!(!String::from_utf8_lossy(&summarized.stdout).contains(name));
    }
    assert_eq!(
        std::fs::read(&app).unwrap(),
        std::fs::read(summary_app).unwrap()
    );
    let original = std::fs::read(&app).unwrap();
    let rejected = run(false, &app);
    assert!(
        !rejected.status.success(),
        "must not overwrite an existing file"
    );
    assert!(rejected.stdout.is_empty());
    let error = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        error.contains("Cannot write app input") && error.contains("os error"),
        "{error}"
    );
    assert_eq!(std::fs::read(&app).unwrap(), original);
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 2);
}

#[test]
fn unpublished_revision_outcome_and_count_are_for_the_whole_report() {
    let tree = base_card_model();
    let mut visual = card();
    visual["$schema"] = json!(schema("visualContainer", "2.14.0"));
    put_visual(&tree, "first", "card-folder", &visual);
    put_page(&tree, "second", &page("second", "Another page"));
    let message = "produced, not compared with Power BI; visual files of this report declare a schema \
                   revision Microsoft had not published and were read as 2.13.0";
    let outcome = "producedFromUnpublishedRevision";
    for (name, summary) in [("full.json", false), ("summary.json", true)] {
        let mut command = cli();
        command
            .args(["power-bi", "app-input"])
            .arg(tree.root())
            .arg("--out")
            .arg(tree.root().join(name));
        if summary {
            command.arg("--summary");
        }
        let output = command.output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim_end(), message);
        let data: Value = serde_json::from_slice(&output.stdout).unwrap();
        if summary {
            assert_eq!(data["unpublishedRevisionFiles"], 1);
            assert_eq!(data["outcome"], outcome);
            assert_eq!(data["message"], message);
        } else {
            assert_eq!(data["unpublishedRevisionFiles"], 1);
            assert_eq!(data["outcome"], outcome);
            let pages = data["pages"].as_array().unwrap();
            assert_eq!(pages.len(), 2);
            assert!(pages.iter().all(|page| page["outcome"] == outcome));
        }
    }
    assert_eq!(
        report(&inventory(tree.root(), true, None))["counts"]["unpublishedRevisionFiles"],
        1
    );
}

#[test]
fn app_input_record_names_unpublished_revision_even_without_produced_pages() {
    let tree = base_card_model();
    let mut hidden = page("first", "Hidden");
    hidden["visibility"] = json!("HiddenInViewMode");
    put_page(&tree, "first", &hidden);
    let mut visual = card();
    visual["$schema"] = json!(schema("visualContainer", "2.14.0"));
    put_visual(&tree, "first", "card-folder", &visual);
    let output = cli()
        .args(["power-bi", "app-input"])
        .arg(tree.root())
        .arg("--out")
        .arg(tree.root().join("app.json"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(data["pages"], json!([]));
    assert_eq!(data["unpublishedRevisionFiles"], 1);
    assert_eq!(data["outcome"], "producedFromUnpublishedRevision");
}

#[test]
fn summary_prints_the_exact_counts_and_codes() {
    let tree = project();
    assert_eq!(
        report(&inventory(tree.root(), true, None)),
        json!({
            "counts": {
                "pages": 1, "visuals": 0, "groups": 0, "bookmarks": 0,
                "measures": 0, "notRead": 1, "external": 0, "undecided": 0
            },
            "coverage": {
                "parts": {"total": 8, "consumed": 5, "generic": 0, "ignored": 0, "unhandled": 3},
                "json": {"total": 30, "consumed": 26, "generic": 0, "ignored": 4, "unhandled": 0},
                "unscanned": 3,
                "ignoredByRule": {
                    "authoringMetadata": 4, "mobileLayout": 0, "editorState": 0,
                    "unusedPayload": 0, "editorOrPanePresentation": 0
                },
                "suppressedDiagnostics": 0
            },
            "diagnostics": {"byCode": {"PBI0001": 3}}
        })
    );
}

#[test]
fn summary_includes_model_counts_without_tmdl_names_paths_or_expressions() {
    let tree = base_card_model();
    let full = report(&inventory(tree.root(), false, None));
    let summary = report(&inventory(tree.root(), true, None));
    assert_eq!(
        summary["coverage"]["tmdl"],
        json!({"total":11, "consumed":11, "generic":1, "ignored":0, "unhandled":0})
    );
    for key in ["modelTables", "modelColumns", "modelMeasures"] {
        assert_eq!(summary["counts"][key], 1);
    }
    let full = full.to_string();
    let summary = summary.to_string();
    for value in ["Example Sales", MODEL_SALES, "SUM(Sales[Quantity])"] {
        assert!(full.contains(value) && !summary.contains(value));
    }
}

#[test]
fn refused_visual_keeps_its_code_and_position_only_in_the_full_inventory() {
    let tree = project_with_refusal();
    let full = report(&inventory(tree.root(), false, None));
    let refused = &full["pages"][0]["visuals"][0];
    assert_eq!(refused["name"], REFUSED_NAME);
    assert_eq!(refused["read"], false);
    assert_eq!(refused["refusedBy"], "PBI0102");
    assert_eq!(
        refused["position"]["document"],
        format!("{PAGES}/{PAGE_FOLDER}/visuals/{REFUSED_FOLDER}/visual.json")
    );
    assert_eq!(refused["position"]["line"], 1);
    assert_eq!(refused["position"]["column"], 1);

    let output = inventory(tree.root(), true, None);
    let summary = report(&output);
    assert_eq!(summary["counts"]["visuals"], 0);
    assert_eq!(summary["counts"]["notRead"], 2);
    assert_eq!(summary["counts"]["undecided"], 0);
    assert_eq!(summary["diagnostics"]["byCode"]["PBI0102"], 1);
    assert_absent(&output, &[REFUSED_NAME, REFUSED_FOLDER, REFUSED_KIND]);
}

#[test]
fn summaries_of_every_fixture_contain_only_known_keys_and_counts() {
    for &(id, build) in FIXTURES {
        let tree = build();
        let sentinels: &[&str] = match id {
            "cli_refused_visual" => &[REFUSED_NAME, REFUSED_FOLDER, REFUSED_KIND],
            "summary_redaction" => {
                check_full_redaction_fixture(&report(&inventory(tree.root(), false, None)));
                &[
                    VISUAL_NAME,
                    VISUAL_FOLDER,
                    LITERAL,
                    OPTION,
                    EXPRESSION,
                    "SummaryDaxExpression",
                    "SummaryExtension",
                    "SummaryEntity",
                    "SummaryMeasure",
                    UNKNOWN_PROPERTY,
                    UNKNOWN_VALUE,
                ]
            }
            _ => &[],
        };
        let output = inventory(tree.root(), true, None);
        assert_summary_shape(&report(&output), "");
        assert_absent(&output, sentinels);
        assert_absent(
            &output,
            &[
                ENTRY,
                "Example.Report",
                "Example.SemanticModel",
                PAGE_NAME,
                PAGE_LABEL,
                PAGE_FOLDER,
                ANNOTATION_NAME,
                ANNOTATION_VALUE,
                "FitToPage",
                tree.root().file_name().unwrap().to_str().unwrap(),
            ],
        );
    }
}

fn check_full_redaction_fixture(full: &Value) {
    let shape = &full["pages"][0]["visuals"][0];
    assert_eq!(shape["name"], VISUAL_NAME);
    assert_eq!(
        shape["content"],
        json!({"kind":"undecided", "value":"shape.tileShape"})
    );
    assert_eq!(shape["formatting"][0]["value"]["value"], LITERAL);
    assert_eq!(full["extensions"][0]["expression"], EXPRESSION);
    assert_eq!(full["reportStatus"]["read"], true);
    assert!(full["reportStatus"].get("refusedBy").is_none());
    assert_eq!(full["diagnosticCounts"]["PBI0101"], 1);
    assert_eq!(full["counts"]["external"], 1);
}

fn assert_summary_shape(value: &Value, section: &str) {
    let keys: &[&str] = match section {
        "" => &["counts", "coverage", "diagnostics"],
        "counts" => &[
            "pages",
            "visuals",
            "groups",
            "bookmarks",
            "measures",
            "notRead",
            "external",
            "undecided",
        ],
        "coverage" => &[
            "parts",
            "json",
            "unscanned",
            "ignoredByRule",
            "suppressedDiagnostics",
        ],
        "parts" | "json" => &["total", "consumed", "generic", "ignored", "unhandled"],
        "ignoredByRule" => &[
            "authoringMetadata",
            "mobileLayout",
            "editorState",
            "unusedPayload",
            "editorOrPanePresentation",
        ],
        "diagnostics" => &["byCode"],
        "byCode" => &[
            "PBI0001", "PBI0002", "PBI0003", "PBI0004", "PBI0005", "PBI0006", "PBI0101", "PBI0102",
            "PBI0103", "PBI0104", "PBI0201", "PBI0301", "PBI0401", "PBI0402", "PBI0403", "PBI0404",
        ],
        _ => {
            assert!(value.as_u64().is_some(), "{section} must hold only a count");
            return;
        }
    };
    let object = value
        .as_object()
        .expect("summary section must be an object");
    if section != "byCode" {
        assert_eq!(object.len(), keys.len(), "summary keys in {section}");
    }
    for (key, item) in object {
        assert!(keys.contains(&key.as_str()), "unknown summary key {key}");
        assert_summary_shape(item, key);
    }
}

fn assert_absent(output: &Output, sentinels: &[&str]) {
    for stream in [&output.stdout, &output.stderr] {
        let text = std::str::from_utf8(stream).unwrap();
        for sentinel in sentinels {
            assert!(
                !text.contains(sentinel),
                "output contains fixture text {sentinel}"
            );
        }
    }
}

#[test]
fn failed_read_reports_a_code_on_stderr_without_input_text() {
    const MALFORMED_TEXT: &str = "SummaryMalformedRoot";
    let tree = project();
    tree.bytes(
        REPORT,
        format!(r#"{{"name":"{MALFORMED_TEXT}","#).as_bytes(),
    );
    let output = inventory(&tree.root().join(ENTRY), true, None);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        b"error: PBI0301: The input part is not valid JSON.\n"
    );
    assert_absent(&output, &[MALFORMED_TEXT, "Example.Report", ENTRY]);
}

#[test]
fn missing_path_is_a_usage_error() {
    let output = cli().args(["power-bi", "inventory"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        std::str::from_utf8(&output.stderr)
            .unwrap()
            .contains("<PATH>")
    );
}
