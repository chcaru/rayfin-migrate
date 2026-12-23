//! An unregistered report source exercising shared dispatch and scorecard settlement.
#![allow(clippy::unwrap_used, reason = "synthetic report fixtures")]

use std::{fs, path::Path};

use rfm_ir::gates::{
    G1Class, ReportCoverage, ReportEvidenceStatus, ReportExclusion, ReportExclusionReason,
    ReportMatchEvidence, ReportMeasure, ReportMissingReason, ReportOutcome, ReportPageInput,
    ReportScope, ReportScore, ReportVisual, ReportVisualOutcome, ReportVisualReason,
    ReportWindowCheck, RunResult, RunScorecard, ScorecardSource, ToolIdentity,
    report_source_digest,
};
use rfm_pipeline::run::source::{ReportCapture, ReportInput, SourceRun};
use rfm_run::{Error, Finished, ReportComparison, run_source};
use rfm_validate::reference::ReferenceOutcome;

const SOURCE_RULES: &[(&str, &[u8])] = &[(
    "crates/run/tests/report_source.rs",
    include_bytes!("report_source.rs"),
)];
const STAMP: &str = "2026-01-15T12:00:00.12345678910-08:00";
const DEFINITION: &[u8] = b"empty\nmain: container, label, v\nprivate: hidden";

fn scope(id: &str, in_scope: bool) -> ReportScope {
    ReportScope {
        id: id.into(),
        in_scope,
    }
}

fn comparison() -> ReportComparison {
    // The declarations are handwritten; the stand-in hashes but does not parse the definition.
    let page = |id, visual_scope, exclusions| ReportPageInput {
        id,
        visual_scope,
        exclusions,
        coverage: ReportCoverage::Present,
        missing_reason: None,
    };
    let exclusion = |id, kind, reason| ReportExclusion { id, kind, reason };
    ReportComparison {
        kind: "toy".into(),
        source_digest: report_source_digest(&[("toy.report", DEFINITION)]).unwrap(),
        evidence_status: ReportEvidenceStatus::Available,
        captured_at: Some(STAMP.into()),
        page_scope: vec![
            scope("empty", true),
            scope("main", true),
            scope("private", false),
        ],
        pages: vec![
            page("empty".into(), vec![], vec![]),
            page(
                "main".into(),
                vec![
                    scope("container", false),
                    scope("label", false),
                    scope("v", true),
                ],
                vec![
                    exclusion(
                        "container".into(),
                        "group".into(),
                        ReportExclusionReason::Container,
                    ),
                    exclusion(
                        "label".into(),
                        "textBox".into(),
                        ReportExclusionReason::NonData,
                    ),
                ],
            ),
        ],
        excluded_pages: vec![exclusion(
            "private".into(),
            "page".into(),
            ReportExclusionReason::Hidden,
        )],
        visuals: vec![ReportVisual {
            id: "v".into(),
            page_id: "main".into(),
            outcome: ReportVisualOutcome::ProducedValuesMatched,
            reasons: vec![],
            refusal_code: None,
            window_check: None,
            evidence: Some(ReportMatchEvidence::Substantive),
            capture_rows: Some(1),
            candidate_rows: Some(1),
            independent_count: Some(1),
            measure_ids: vec!["m".into()],
            measures: vec![ReportMeasure {
                column: "m".into(),
                compared_cells: 2,
                compared_detail_cells: 1,
                identical_cells: 2,
                non_null_cells: 2,
                mixed_type_cells: 0,
                max_absolute_difference: Some(0.0),
            }],
        }],
    }
}

fn input<'a>(out: &'a Path, capture: ReportCapture<'a>) -> ReportInput<'a> {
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
    supplied: Option<&[u8]>,
    comparison: ReportComparison,
) -> Result<Finished, Error> {
    let path = out.join("toy.capture");
    let capture = supplied.map_or(ReportCapture::Missing, |bytes| {
        fs::write(&path, bytes).unwrap();
        ReportCapture::File(&path)
    });
    run_source(
        SourceRun::Report(input(out, capture)),
        |input, capture| {
            assert!(input.out.join("run.unfinished").is_file());
            assert_eq!(capture, supplied);
            Ok(comparison)
        },
        SOURCE_RULES,
        &mut |_| {},
    )
}

fn read_report(
    out: &Path,
    supplied: Option<&[u8]>,
    comparison: ReportComparison,
) -> (RunScorecard, Box<ReportScore>, String) {
    let finished = run_report(out, supplied, comparison).unwrap();
    assert!(!out.join("run.unfinished").exists());
    let bytes = fs::read(out.join("scorecard.json")).unwrap();
    let card: RunScorecard = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(card, finished.scorecard);
    let ScorecardSource::Report { report } = &card.source else {
        panic!("expected report")
    };
    assert!(!card.passed);
    assert!(!card.unevaluated.is_empty());
    (
        card.clone(),
        report.clone(),
        fs::read_to_string(out.join("scorecard.html")).unwrap(),
    )
}

fn unjudge(visual: &mut ReportVisual, outcome: ReportVisualOutcome, reason: ReportVisualReason) {
    visual.outcome = outcome;
    visual.reasons = vec![reason];
    visual.evidence = None;
    visual.measures[0] = ReportMeasure {
        column: "m".into(),
        ..ReportMeasure::default()
    };
}

#[test]
fn report_page_has_only_report_sections_and_keeps_not_produced_visible() {
    let dir = tempfile::tempdir().unwrap();
    for supplied in [Some(b"capture".as_slice()), None] {
        let mut report = comparison();
        unjudge(
            &mut report.visuals[0],
            ReportVisualOutcome::NotProduced,
            ReportVisualReason::Refused,
        );
        report.visuals[0].refusal_code = Some("toy:UnsupportedVisible".into());
        let (card, report, html) = read_report(dir.path(), supplied, report);
        assert_eq!(card.result, RunResult::NotFullyCompared);
        assert_eq!(report.rollup.visuals.not_produced_visuals, 1);
        assert_eq!(report.rollup.visuals.expected_visuals, 1);
        assert_eq!(report.rollup.visuals.excluded_visuals, 2);
        for text in [
            "NotProduced (refused)",
            "toy:UnsupportedVisible",
            "Page coverage",
            "Excluded page: private",
            "Excluded visual: label",
            "Excluded visual: container",
            "excluded pages: &quot;private&quot;",
            "gates not run:",
        ] {
            assert!(html.contains(text), "report HTML omits {text:?}");
        }
        for text in [
            "Tableau view",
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
}

#[test]
fn present_empty_pages_do_not_block_but_missing_pages_and_zero_scope_do() {
    let dir = tempfile::tempdir().unwrap();
    let (card, report, html) = read_report(dir.path(), Some(b"capture"), comparison());
    assert_eq!(card.result, RunResult::PassedNotFullyEvaluated);
    assert_eq!(card.captured_at.as_deref(), Some(STAMP));
    assert_eq!(
        (
            report.rollup.expected_pages,
            report.rollup.compared_pages,
            report.rollup.missing_pages,
            report.rollup.excluded_pages
        ),
        (2, 1, 0, 1)
    );
    assert_eq!(report.rollup.visuals.substantive_matches, 1);
    assert!(html.contains("All 1 in-scope visuals matched substantively"));
    assert_eq!(report.source_digest, rfm_run::util::sha256(DEFINITION));
    assert!(
        html.contains("<p>Detail rows: capture 1, candidate 1; independent group count 1.</p>")
    );
    assert!(html.contains("<th>Measure</th><th>Compared</th><th>Detail</th>"));
    assert!(html.contains(
        "<tr><td>m</td><td>2</td><td>1</td><td>2</td><td>2</td><td>0</td><td>0</td></tr>"
    ));
    let expected_files = [
        "crates/ir/src/gates/report.rs",
        "crates/run/src/score.rs",
        "crates/validate/src/reference.rs",
        SOURCE_RULES[0].0,
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(
        report.rules_print,
        rfm_run::rules::rules_digest(&root, &expected_files).unwrap()
    );

    let mut comparison = comparison();
    comparison.pages[0].coverage = ReportCoverage::Missing;
    comparison.pages[0].missing_reason = Some(ReportMissingReason::Unbound);
    let (card, report, html) = read_report(dir.path(), Some(b"capture"), comparison);
    assert_eq!(card.result, RunResult::NotFullyCompared);
    assert_eq!(
        report.rollup.visuals.outcome,
        ReportOutcome::ProducedValuesPartiallyCompared
    );
    assert_eq!(report.rollup.missing_pages, 1);
    assert!(html.contains("Missing (Unbound)"));
    assert!(html.contains("The report was not fully compared"));

    let mut zero = self::comparison();
    zero.pages.clear();
    zero.visuals.clear();
    zero.page_scope.retain(|p| !p.in_scope);
    let (card, report, _) = read_report(dir.path(), Some(b"capture"), zero);
    assert_eq!(card.result, RunResult::NotFullyCompared);
    assert_eq!(
        (report.rollup.expected_pages, report.rollup.excluded_pages),
        (0, 1)
    );
    assert_eq!(
        report.rollup.visuals.outcome,
        ReportOutcome::ProducedNotCompared
    );
}

#[test]
fn report_runner_settles_mixed_outcomes_on_two_pages() {
    use ReportOutcome::{
        ProducedValuesFailed as Failed, ProducedValuesMatched as Matched,
        ProducedValuesPartiallyCompared as Partial,
    };
    use ReportVisualOutcome::{NotProduced, ProducedNotCompared, ProducedValuesFailed};
    let dir = tempfile::tempdir().unwrap();
    for (mode, outcome, result, compared, substantive, all_null, failed, refused) in [
        ("held", Partial, RunResult::NotFullyCompared, 1, 1, 0, 0, 0),
        (
            "refused",
            Partial,
            RunResult::NotFullyCompared,
            1,
            1,
            0,
            0,
            1,
        ),
        ("failed", Failed, RunResult::Failed, 2, 1, 0, 1, 0),
        (
            "substantive",
            Matched,
            RunResult::PassedNotFullyEvaluated,
            2,
            2,
            0,
            0,
            0,
        ),
        (
            "all-null",
            Partial,
            RunResult::NotFullyCompared,
            2,
            1,
            1,
            0,
            0,
        ),
    ] {
        let mut report = comparison();
        let mut second = report.visuals[0].clone();
        second.id = "w".into();
        let mut third = report.visuals[0].clone();
        third.id = "x".into();
        third.page_id = "empty".into();
        report.pages[0].visual_scope.push(scope("x", true));
        report.pages[1].visual_scope.push(scope("w", true));
        match mode {
            "held" => unjudge(
                &mut second,
                ProducedNotCompared,
                ReportVisualReason::QueryNotRun,
            ),
            "refused" => {
                unjudge(&mut second, NotProduced, ReportVisualReason::Refused);
                second.refusal_code = Some("toy:UnsupportedVisible".into());
            }
            "failed" => {
                second.outcome = ProducedValuesFailed;
                second.reasons = vec![ReportVisualReason::Mismatch(G1Class::CellType)];
                second.evidence = None;
            }
            "all-null" => {
                second.evidence = Some(ReportMatchEvidence::AllNull);
                second.measures[0].non_null_cells = 0;
            }
            _ => {}
        }
        report.visuals.extend([second, third]);
        let (card, report, _) = read_report(dir.path(), Some(b"capture"), report);
        assert_eq!(card.result, result, "{mode}");
        if failed != 0 {
            assert_eq!(card.failures, ["\"w\": cellType"]);
        }
        assert_eq!(report.rollup.compared_pages, 2);
        let other = &report.pages[0].rollup;
        assert_eq!(
            (
                other.outcome,
                other.expected_visuals,
                other.substantive_matches
            ),
            (Matched, 1, 1)
        );
        for (tally, plus) in [(&report.pages[1].rollup, 0), (&report.rollup.visuals, 1)] {
            assert_eq!(
                (
                    tally.outcome,
                    tally.expected_visuals,
                    tally.compared_visuals,
                    tally.substantive_matches,
                    tally.all_null_matches,
                    tally.failed_visuals,
                    tally.not_produced_visuals
                ),
                (
                    outcome,
                    2 + plus,
                    compared + plus,
                    substantive + plus,
                    all_null,
                    failed,
                    refused
                ),
                "{mode}"
            );
        }
    }
}

#[test]
fn unavailable_evidence_withholds_match_and_keeps_zero_stubs() {
    let dir = tempfile::tempdir().unwrap();
    for (supplied, status, reason) in [
        (
            None,
            ReportEvidenceStatus::Missing,
            ReportMissingReason::NoRecord,
        ),
        (
            Some(b"invalid".as_slice()),
            ReportEvidenceStatus::Invalid,
            ReportMissingReason::NoUsableEvidence,
        ),
        (
            Some(b"capture".as_slice()),
            ReportEvidenceStatus::Available,
            ReportMissingReason::CaptureFailed,
        ),
    ] {
        let mut comparison = comparison();
        if status == ReportEvidenceStatus::Invalid {
            comparison.evidence_status = status;
            comparison.captured_at = None;
        }
        if status == ReportEvidenceStatus::Available {
            comparison.pages[1].coverage = ReportCoverage::Missing;
            comparison.pages[1].missing_reason = Some(reason);
        }
        let (card, report, _) = read_report(dir.path(), supplied, comparison);
        assert_eq!(card.result, RunResult::NotFullyCompared);
        assert_eq!(
            card.captured_at.is_some(),
            status == ReportEvidenceStatus::Available
        );
        assert_eq!(report.evidence_status, status);
        assert_eq!(report.capture_digest, supplied.map(rfm_run::util::sha256));
        assert_eq!(report.pages[1].input.missing_reason, Some(reason));
        if status != ReportEvidenceStatus::Available {
            assert_eq!(report.pages[0].input.missing_reason, Some(reason));
        }
        let v = &report.visuals[0];
        assert_eq!(v.outcome, ReportVisualOutcome::ProducedNotCompared);
        assert_eq!(v.reasons, [ReportVisualReason::NoUsableEvidence]);
        assert_eq!(
            (
                v.evidence,
                v.capture_rows,
                v.candidate_rows,
                v.independent_count
            ),
            (None, None, None, None)
        );
        assert_eq!(
            v.measures,
            [ReportMeasure {
                column: "m".into(),
                ..ReportMeasure::default()
            }]
        );
    }
}

#[test]
fn report_writer_clears_window_evidence_on_unusable_pages() {
    let dir = tempfile::tempdir().unwrap();
    for (supplied, status) in [
        (None, ReportEvidenceStatus::Missing),
        (Some(b"invalid".as_slice()), ReportEvidenceStatus::Invalid),
        (Some(b"capture".as_slice()), ReportEvidenceStatus::Available),
    ] {
        for claimed_match in [false, true] {
            let mut comparison = comparison();
            comparison.evidence_status = status;
            comparison.pages[1].coverage = ReportCoverage::Missing;
            comparison.pages[1].missing_reason = Some(ReportMissingReason::Unbound);
            let visual = &mut comparison.visuals[0];
            if !claimed_match {
                visual.outcome = ReportVisualOutcome::ProducedNotCompared;
                visual.reasons = vec![ReportVisualReason::Windowed];
                visual.evidence = None;
            }
            visual.window_check = Some(ReportWindowCheck::Matched);
            let (card, report, html) = read_report(dir.path(), supplied, comparison);
            let visual = &report.visuals[0];
            assert_eq!(card.result, RunResult::NotFullyCompared);
            assert_eq!(visual.reasons, [ReportVisualReason::NoUsableEvidence]);
            assert_eq!(visual.capture_rows, None);
            assert_eq!(visual.candidate_rows, None);
            assert_eq!(visual.independent_count, None);
            assert_eq!(visual.window_check, None);
            assert_eq!(visual.measures[0].compared_cells, 0);
            assert!(!html.contains("Window check"));
        }
    }
}

#[test]
fn report_writer_refuses_inconsistent_key_only_counts_on_usable_pages() {
    for (capture, candidate, independent) in [
        (Some(5), Some(3), None),
        (Some(5), Some(5), Some(3)),
        (None, Some(5), Some(3)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut comparison = comparison();
        let visual = &mut comparison.visuals[0];
        visual.measure_ids.clear();
        visual.measures.clear();
        visual.capture_rows = capture;
        visual.candidate_rows = candidate;
        visual.independent_count = independent;
        let Err(Error::ReportCard(error)) = run_report(dir.path(), Some(b"capture"), comparison)
        else {
            panic!("contradictory key-only match was not refused");
        };
        assert_eq!(
            error.to_string(),
            "invalid report card: a claimed key-only match has unequal row counts (visual \"v\")"
        );
        assert!(dir.path().join("run.unfinished").is_file());
        assert!(!dir.path().join("scorecard.json").exists());
        assert!(!dir.path().join("scorecard.html").exists());
    }
}

#[test]
fn report_writer_withholds_inconsistent_key_only_counts_on_unusable_pages() {
    for (supplied, status) in [
        (None, ReportEvidenceStatus::Missing),
        (Some(b"invalid".as_slice()), ReportEvidenceStatus::Invalid),
        (Some(b"capture".as_slice()), ReportEvidenceStatus::Available),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut comparison = comparison();
        comparison.evidence_status = status;
        if status == ReportEvidenceStatus::Available {
            comparison.pages[1].coverage = ReportCoverage::Missing;
            comparison.pages[1].missing_reason = Some(ReportMissingReason::Unbound);
        }
        let visual = &mut comparison.visuals[0];
        visual.measure_ids.clear();
        visual.measures.clear();
        visual.candidate_rows = Some(3);
        let (card, report, _) = read_report(dir.path(), supplied, comparison);
        let visual = &report.visuals[0];
        assert_eq!(card.result, RunResult::NotFullyCompared);
        assert_eq!(visual.reasons, [ReportVisualReason::NoUsableEvidence]);
        assert_eq!(
            (
                visual.capture_rows,
                visual.candidate_rows,
                visual.independent_count
            ),
            (None, None, None)
        );
    }
}

#[test]
fn all_null_window_key_only_and_incomplete_statistics_are_not_substantive_matches() {
    use ReportVisualReason::{MatchingUndecided, NoCellCompared, Windowed};
    let dir = tempfile::tempdir().unwrap();
    for mode in ["all-null", "window", "key-only", "budget"] {
        let mut comparison = comparison();
        let v = &mut comparison.visuals[0];
        let expected = match mode {
            "all-null" => {
                v.evidence = Some(ReportMatchEvidence::AllNull);
                v.measures[0].non_null_cells = 0;
                None
            }
            "window" => {
                unjudge(v, ReportVisualOutcome::ProducedNotCompared, Windowed);
                v.window_check = Some(ReportWindowCheck::Matched);
                Some(Windowed)
            }
            "key-only" => {
                v.measure_ids.clear();
                v.measures.clear();
                Some(NoCellCompared)
            }
            _ => {
                let two_measures = || {
                    let mut comparison = self::comparison();
                    let v = &mut comparison.visuals[0];
                    let mut second = v.measures[0].clone();
                    second.column = "n".into();
                    v.measure_ids.push(second.column.clone());
                    v.measures.push(second);
                    comparison
                };
                let (matched, _, matched_html) =
                    read_report(dir.path(), Some(b"capture"), two_measures());
                assert_eq!(matched.result, RunResult::PassedNotFullyEvaluated);
                assert!(matched_html.contains(": Substantive"));
                let mut forged = serde_json::to_value(matched).unwrap();
                forged["report"]["visuals"][0]["measures"][0]["comparedDetailCells"] = 0.into();
                let error = serde_json::from_value::<RunScorecard>(forged).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "invalid report card: visual outcome, reasons or measured evidence are inconsistent (visual \"v\")"
                );
                comparison = two_measures();
                comparison.visuals[0].measures[0].compared_detail_cells = 0;
                Some(MatchingUndecided)
            }
        };
        let (card, report, html) = read_report(dir.path(), Some(b"capture"), comparison);
        assert_eq!(card.result, RunResult::NotFullyCompared, "{mode}");
        assert_eq!(
            report.visuals[0].reasons,
            expected.into_iter().collect::<Vec<_>>(),
            "{mode}"
        );
        assert_eq!(
            report.rollup.visuals.all_null_matches,
            u64::from(mode == "all-null")
        );
        assert_eq!(
            report.rollup.visuals.outcome,
            if mode == "all-null" {
                ReportOutcome::ProducedValuesPartiallyCompared
            } else {
                ReportOutcome::ProducedNotCompared
            }
        );
        if mode == "window" {
            assert!(html.contains("Window check (not a value verdict): Matched"));
        }
        if mode == "all-null" {
            assert!(html.contains(": AllNull"));
        }
    }
}

#[test]
fn decisive_matcher_failure_counts_pairs_but_query_failure_does_not() {
    use ReportVisualReason::{AppQueryRefused, QueryMemoryLimit, QueryNotRun, QueryTimedOut};
    let dir = tempfile::tempdir().unwrap();
    let mut compared = comparison();
    let (outcome, reasons) = ReferenceOutcome::classify_mismatches(&[G1Class::CellType]);
    assert_eq!(outcome, ReferenceOutcome::Failed);
    let v = &mut compared.visuals[0];
    v.outcome = ReportVisualOutcome::ProducedValuesFailed;
    v.evidence = None;
    v.reasons = reasons;
    v.measures[0].mixed_type_cells = 1;
    v.measures[0].identical_cells = 1;
    let (card, report, html) = read_report(dir.path(), Some(b"capture"), compared);
    assert_eq!(card.result, RunResult::Failed);
    assert_eq!(card.failures, ["\"v\": cellType"]);
    assert_eq!(report.rollup.visuals.failed_visuals, 1);
    assert!(html.contains("ProducedValuesFailed (cellType)"));
    assert_eq!(report.rollup.compared_pages, 1);
    assert_eq!(report.rollup.visuals.compared_visuals, 1);
    assert_eq!(report.visuals[0].measures[0].mixed_type_cells, 1);
    assert_eq!(report.visuals[0].measures[0].compared_cells, 2);
    assert_eq!(report.visuals[0].measures[0].compared_detail_cells, 1);
    for capture in [None, Some(b"capture".as_slice())] {
        for reason in [
            AppQueryRefused,
            QueryMemoryLimit,
            QueryTimedOut,
            QueryNotRun,
        ] {
            let mut comparison = comparison();
            let failed = reason != QueryNotRun;
            unjudge(
                &mut comparison.visuals[0],
                if failed {
                    ReportVisualOutcome::ProducedValuesFailed
                } else {
                    ReportVisualOutcome::ProducedNotCompared
                },
                reason,
            );
            let (card, report, html) = read_report(dir.path(), capture, comparison);
            assert_eq!(
                card.result,
                if failed {
                    RunResult::Failed
                } else {
                    RunResult::NotFullyCompared
                }
            );
            assert_eq!(report.rollup.compared_pages, 0);
            assert_eq!(report.rollup.visuals.failed_visuals, u64::from(failed));
            let outcome = if failed {
                "ProducedValuesFailed"
            } else {
                "ProducedNotCompared"
            };
            assert!(html.contains(&format!("{outcome} ({})", reason.as_str())));
            assert!(html.contains("excluded pages: &quot;private&quot;"));
        }
    }
}

#[test]
fn writer_validates_before_rendering_even_on_missing_evidence() {
    const DIFFERENCE: &str = "maximum absolute difference must be measured, finite and nonnegative (measure \"m\", visual \"v\")";
    const VISUALS: &str = "visual inventory does not match the ordered, report-wide declaration";
    for (what, reason) in [
        ("nan", DIFFERENCE),
        ("infinity", DIFFERENCE),
        ("negative", DIFFERENCE),
        (
            "repeated",
            &format!("{VISUALS} (visual \"label\", page \"main\")"),
        ),
        (
            "dropped",
            &format!("{VISUALS} (visual \"v\", page \"main\")"),
        ),
        (
            "mislinked",
            &format!("{VISUALS} (visual \"v\", page \"empty\")"),
        ),
        (
            "digest",
            "`sourceDigest` must be 64 lowercase hexadecimal digits",
        ),
        (
            "status",
            "capture digest disagrees with evidence status or is not SHA-256",
        ),
        (
            "window",
            "a claimed match has reasons, a window check or a refusal (visual \"v\")",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut comparison = comparison();
        match what {
            "nan" => comparison.visuals[0].measures[0].max_absolute_difference = Some(f64::NAN),
            "infinity" => {
                comparison.visuals[0].measures[0].max_absolute_difference = Some(f64::INFINITY)
            }
            "negative" => comparison.visuals[0].measures[0].max_absolute_difference = Some(-1.0),
            "repeated" => {
                let exclusion = comparison.pages[1].exclusions[1].clone();
                comparison.pages[0]
                    .visual_scope
                    .push(scope(&exclusion.id, false));
                comparison.pages[0].exclusions.push(exclusion);
            }
            "dropped" => comparison.visuals.clear(),
            "mislinked" => comparison.visuals[0].page_id = "empty".into(),
            "digest" => comparison.source_digest = "forged".into(),
            "window" => comparison.visuals[0].window_check = Some(ReportWindowCheck::Matched),
            _ => comparison.evidence_status = ReportEvidenceStatus::Missing,
        }
        let supplied = matches!(what, "status" | "window").then_some(b"capture".as_slice());
        let Err(Error::ReportCard(error)) = run_report(dir.path(), supplied, comparison) else {
            panic!("{what} was not refused by report card validation");
        };
        assert_eq!(
            error.to_string(),
            format!("invalid report card: {reason}"),
            "{what}"
        );
        assert!(dir.path().join("run.unfinished").is_file());
        assert!(!dir.path().join("scorecard.json").exists());
        assert!(!dir.path().join("scorecard.html").exists());
    }
}

#[test]
fn unreadable_supplied_capture_is_not_missing() {
    let dir = tempfile::tempdir().unwrap();
    let mut called = false;
    let capture = dir.path().join("unreadable.capture");
    let error = run_source(
        SourceRun::Report(input(dir.path(), ReportCapture::File(&capture))),
        |_, _| {
            called = true;
            Err(Error::Step(
                "callback must not see unreadable evidence".into(),
            ))
        },
        SOURCE_RULES,
        &mut |_| {},
    );
    assert!(
        !called,
        "an unreadable supplied capture reached the comparator"
    );
    assert!(error.err().unwrap().to_string().contains("report capture"));
    assert!(dir.path().join("run.unfinished").is_file());
    assert!(!dir.path().join("scorecard.json").exists());
    assert!(!dir.path().join("scorecard.html").exists());
}

#[test]
fn report_without_own_rule_files_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let result = run_source(
        SourceRun::Report(input(dir.path(), ReportCapture::Missing)),
        |_, _| panic!("the comparator must not run"),
        &[],
        &mut |_| {},
    );
    assert!(matches!(result, Err(Error::Usage(message)) if message.contains("rule files")));
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn failed_callback_leaves_marker_and_does_not_publish_scorecards() {
    let dir = tempfile::tempdir().unwrap();
    let result = run_source(
        SourceRun::Report(input(dir.path(), ReportCapture::Missing)),
        |input, _| {
            assert!(
                input.out.join("run.unfinished").is_file(),
                "mark before comparing"
            );
            Err(Error::Step("synthetic comparison failure".into()))
        },
        SOURCE_RULES,
        &mut |_| {},
    );
    assert!(
        matches!(result, Err(Error::Step(message)) if message == "synthetic comparison failure")
    );
    assert!(dir.path().join("run.unfinished").is_file());
    assert!(!dir.path().join("scorecard.json").exists());
    assert!(!dir.path().join("scorecard.html").exists());
}

#[test]
fn report_replaces_a_stale_provisional_scorecard() {
    let dir = tempfile::tempdir().unwrap();
    let provisional = dir.path().join("scorecard.provisional.json");
    fs::write(&provisional, "{}").unwrap();
    run_report(dir.path(), None, comparison()).unwrap();
    assert!(
        !provisional.exists(),
        "stale provisional scorecard still marks the run unfinished"
    );
}
