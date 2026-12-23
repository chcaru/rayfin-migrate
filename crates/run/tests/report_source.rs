//! An unregistered report source exercising shared dispatch and scorecard settlement.

use std::path::Path;

use rfm_ir::gates::{
    ReportEvidenceStatus, ReportVisual, ReportVisualOutcome, RunResult, ScorecardSource,
    ToolIdentity,
};
use rfm_pipeline::run::source::{ReportCapture, ReportInput, SourceRun};
use rfm_run::{ReportComparison, run_source};

#[test]
fn report_callback_distinguishes_uncompared_failed_and_g1_only() {
    use ReportEvidenceStatus::{Available, Invalid, Missing};
    use ReportVisualOutcome::{ProducedNotCompared, ProducedValuesFailed, ProducedValuesMatched};
    let dir = tempfile::tempdir().unwrap();
    for (status, outcomes, result) in [
        (Missing, vec![], RunResult::NotFullyCompared),
        (Available, vec![], RunResult::NotFullyCompared),
        (
            Invalid,
            vec![ProducedNotCompared],
            RunResult::NotFullyCompared,
        ),
        (
            Invalid,
            vec![ProducedValuesMatched],
            RunResult::NotFullyCompared,
        ),
        (
            Available,
            vec![ProducedValuesMatched, ProducedNotCompared],
            RunResult::NotFullyCompared,
        ),
        (
            Available,
            vec![ProducedValuesMatched],
            RunResult::PassedNotFullyEvaluated,
        ),
        (Missing, vec![ProducedValuesFailed], RunResult::Failed),
    ] {
        let input = ReportInput {
            file: Path::new("toy.report"),
            capture: if status == Missing {
                ReportCapture::Missing
            } else {
                ReportCapture::File(Path::new("toy.capture"))
            },
            out: dir.path(),
            tool: ToolIdentity {
                version: "0".into(),
                commit: "test".into(),
            },
        };
        let finished = run_source(
            SourceRun::Report(input),
            |input| {
                assert_eq!(input.file, Path::new("toy.report"));
                assert_eq!(input.capture == ReportCapture::Missing, status == Missing);
                Ok(ReportComparison {
                    evidence_status: Some(status),
                    visuals: outcomes
                        .into_iter()
                        .enumerate()
                        .map(|(i, outcome)| ReportVisual {
                            id: format!("toy-{i}"),
                            outcome,
                            reason: None,
                        })
                        .collect(),
                })
            },
            &mut |_| {},
        )
        .unwrap();
        let card = finished.scorecard;
        assert_eq!(card.result, result);
        assert!(!card.passed);
        assert!(!card.unevaluated.is_empty());
        let json = std::fs::read_to_string(dir.path().join("scorecard.json")).unwrap();
        assert!(!json.contains("\"workbook\""));
        assert!(!json.contains("\"viewUrl\""));
        let html = std::fs::read_to_string(dir.path().join("scorecard.html")).unwrap();
        assert!(!html.contains("Tableau view"));
    }
}

#[test]
fn report_page_has_only_report_sections_and_keeps_not_produced_visible() {
    let dir = tempfile::tempdir().unwrap();
    run_report(
        dir.path(),
        ReportCapture::File(Path::new("toy.capture")),
        Some(ReportEvidenceStatus::Available),
        &[ReportVisualOutcome::NotProduced],
    );
    let html = std::fs::read_to_string(dir.path().join("scorecard.html")).unwrap();
    assert!(
        html.contains("NotProduced"),
        "the placeholder's outcome must be visible"
    );
    for text in [
        "Placeholders by construct",
        "No placeholder.",
        "Not measured.",
        "Not landed.",
    ] {
        assert!(
            !html.contains(text),
            "unexpected Tableau section or text: {text}"
        );
    }
}

#[test]
fn report_without_capture_overrides_available_and_does_not_match() {
    let dir = tempfile::tempdir().unwrap();
    let card = run_report(
        dir.path(),
        ReportCapture::Missing,
        Some(ReportEvidenceStatus::Available),
        &[ReportVisualOutcome::ProducedValuesMatched],
    );
    let ScorecardSource::Report { report } = card.source else {
        panic!("expected report scorecard");
    };
    assert_eq!(report.evidence_status, Some(ReportEvidenceStatus::Missing));
    assert_eq!(
        report.visuals[0].outcome,
        ReportVisualOutcome::ProducedNotCompared
    );
    assert_eq!(card.result, RunResult::NotFullyCompared);
    assert!(!card.passed);
}

#[test]
fn missing_status_and_not_produced_each_keep_a_report_from_matching() {
    use ReportVisualOutcome::{NotProduced, ProducedValuesMatched};
    let dir = tempfile::tempdir().unwrap();
    for (status, visuals) in [
        (None, vec![ProducedValuesMatched]),
        (
            Some(ReportEvidenceStatus::Available),
            vec![ProducedValuesMatched, NotProduced],
        ),
    ] {
        let card = run_report(
            dir.path(),
            ReportCapture::File(Path::new("toy.capture")),
            status,
            &visuals,
        );
        assert_eq!(
            card.result,
            RunResult::NotFullyCompared,
            "{status:?}, {visuals:?}"
        );
        assert!(!card.passed);
    }
}

#[test]
fn failed_callback_leaves_marker_and_does_not_publish_scorecards() {
    let dir = tempfile::tempdir().unwrap();
    let result = run_source(
        SourceRun::Report(report_input(dir.path(), ReportCapture::Missing)),
        |input| {
            assert!(
                input.out.join("run.unfinished").is_file(),
                "mark before comparing"
            );
            Err(rfm_run::Error::Step("synthetic comparison failure".into()))
        },
        &mut |_| {},
    );
    assert!(
        matches!(result, Err(rfm_run::Error::Step(message)) if message == "synthetic comparison failure")
    );
    assert!(
        dir.path().join("run.unfinished").is_file(),
        "do not clear on failure"
    );
    assert!(!dir.path().join("scorecard.json").exists());
    assert!(!dir.path().join("scorecard.html").exists());
}

#[test]
fn report_replaces_a_stale_provisional_scorecard() {
    let dir = tempfile::tempdir().unwrap();
    let provisional = dir.path().join("scorecard.provisional.json");
    std::fs::write(&provisional, "{}").unwrap();
    run_report(dir.path(), ReportCapture::Missing, None, &[]);
    assert!(
        !provisional.exists(),
        "stale provisional scorecard still marks the run unfinished"
    );
}

fn report_input<'a>(out: &'a Path, capture: ReportCapture<'a>) -> ReportInput<'a> {
    ReportInput {
        file: Path::new("toy.report"),
        capture,
        out,
        tool: ToolIdentity {
            version: "0".into(),
            commit: "test".into(),
        },
    }
}

fn run_report(
    out: &Path,
    capture: ReportCapture<'_>,
    evidence_status: Option<ReportEvidenceStatus>,
    outcomes: &[ReportVisualOutcome],
) -> rfm_ir::gates::RunScorecard {
    run_source(
        SourceRun::Report(report_input(out, capture)),
        |_| {
            Ok(ReportComparison {
                evidence_status,
                visuals: outcomes
                    .iter()
                    .enumerate()
                    .map(|(i, &outcome)| ReportVisual {
                        id: format!("toy-{i}"),
                        outcome,
                        reason: None,
                    })
                    .collect(),
            })
        },
        &mut |_| {},
    )
    .map(|finished| finished.scorecard)
    .unwrap_or_else(|error| panic!("{error}"))
}
