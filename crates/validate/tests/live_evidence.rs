//! Live tests of the evidence capture against Tableau Public.
//!
//! Ignored by default: they need a Chromium-family browser (found automatically, or named by
//! `RFM_BROWSER`) and network access to `public.tableau.com`. Run them with:
//!
//! ```text
//! cargo test -p rfm-validate --test live_evidence -- --ignored --test-threads=1
//! ```
//!
//! The views come from `corpus/manifest.toml`. The tests assert structure and relationships only,
//! never text, values or names that belong to the samples. Screenshots go to a temporary
//! directory that is deleted when the test ends.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::sync::Arc;

use rfm_ir::oracle::{ColourSource, CoverageStatus, EvidenceCapture, Rect, SheetEvidence};
use rfm_validate::gates::evidence::axes::compare_axes;
use rfm_validate::gates::evidence::colour::{
    compare_guide_colours, compare_mark_colours, compare_mark_geometry,
};
use rfm_validate::gates::evidence::similarity::{Image, ZoneKind, ZonePair, picture, score};
use rfm_validate::gates::evidence::text::compare_text;
use rfm_validate::gates::evidence::tooltip::{AppTooltip, compare_tooltips};
use rfm_validate::gates::evidence::{Outcome, Tolerances};
use rfm_validate::oracle::{
    EvidenceRequest, ScreenshotTarget, capture_evidence, recount_mark_colours,
};

fn request(id: &str, dir: &std::path::Path) -> EvidenceRequest {
    let url = rfm_testkit::corpus::manifest()
        .get(id)
        .unwrap_or_else(|| panic!("no corpus entry `{id}`"))
        .source_page
        .clone();
    let mut request = EvidenceRequest::new(url);
    request.options.progress = Some(Arc::new(|message: &str| eprintln!("{message}")));
    request.evidence.screenshots = Some(ScreenshotTarget {
        dir: dir.to_path_buf(),
        reference_prefix: String::new(),
    });
    request
}

fn run(request: &EvidenceRequest) -> EvidenceCapture {
    let started = std::time::Instant::now();
    let evidence = capture_evidence(request).unwrap_or_else(|e| panic!("capture failed: {e}"));
    eprintln!(
        "evidence took {} ms (first interactive {} ms, {} load attempt(s))",
        started.elapsed().as_millis(),
        evidence.timings.first_interactive_ms,
        evidence.timings.load_attempts
    );
    for failure in evidence.failures() {
        eprintln!("failure: {failure}");
    }
    evidence
}

/// The sheet's screenshot exists, decodes, and has the size recorded for it.
fn assert_screenshot(sheet: &SheetEvidence, dir: &std::path::Path) {
    let shot = sheet
        .screenshot
        .as_ref()
        .and_then(|s| s.captured())
        .expect("a screenshot");
    let image = Image::decode_png(&std::fs::read(dir.join(&shot.file)).unwrap()).unwrap();
    assert_eq!(
        (image.width, image.height),
        (shot.width as usize, shot.height as usize)
    );
    let bounds = sheet.bounds.expect("bounds");
    assert!((f64::from(shot.width) - bounds.width).abs() <= 2.0);
    assert!((f64::from(shot.height) - bounds.height).abs() <= 2.0);
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn a_dashboard_yields_styled_text_tooltips_colours_and_a_screenshot() {
    let dir = tempfile::tempdir().unwrap();
    let evidence = run(&request("window", dir.path()));
    assert!(
        evidence.failures().is_empty(),
        "the capture fails closed on any failure"
    );
    assert!(!evidence.fonts.captured().expect("fonts").is_empty());
    let sheet = &evidence.scenarios[0].sheets[0];
    assert!(!sheet.zones.is_empty());
    assert_screenshot(sheet, dir.path());

    let texts = sheet
        .texts
        .as_ref()
        .and_then(|t| t.captured())
        .expect("texts");
    let runs: Vec<_> = texts
        .iter()
        .flat_map(|block| &block.lines)
        .flat_map(|line| &line.runs)
        .collect();
    assert!(!runs.is_empty());
    for run in &runs {
        assert!(run.font_size_px > 0.0 && run.color.starts_with('#') && run.color.len() == 7);
        assert!(!run.font_family.is_empty());
    }
    for block in texts {
        assert!(
            sheet.zone(block.zone).is_some(),
            "every block is in a known zone"
        );
        assert!(compare_text(block, block, &Tolerances::default()).is_pass());
    }

    let colours = sheet
        .mark_colours
        .as_ref()
        .and_then(|c| c.captured())
        .expect("mark colours");
    assert!(colours.iter().any(|zone| zone.opaque_pixels > 0));

    let tooltips = sheet
        .tooltips
        .as_ref()
        .and_then(|t| t.captured())
        .expect("tooltips");
    assert!(tooltips.iter().any(|zone| !zone.samples.is_empty()));
    for zone in tooltips {
        assert!(zone.shown <= zone.hovered);
        assert!(zone.samples.len() <= zone.shown as usize);
        // Each sample finds itself among the zone's tooltips: the comparison ties by text.
        let app: Vec<AppTooltip> = zone
            .samples
            .iter()
            .map(|sample| AppTooltip {
                lines: sample.lines.clone(),
                actions: sample.actions.clone(),
            })
            .collect();
        let outcome = compare_tooltips(zone, &app, &Tolerances::default());
        assert!(
            outcome.is_pass()
                || (zone.samples.is_empty() && matches!(outcome, Outcome::NotEvaluable(_)))
        );
    }
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn a_dashboard_yields_complete_mark_colours_per_axis_ticks_and_a_scorable_screenshot() {
    let dir = tempfile::tempdir().unwrap();
    let evidence = run(&request("lod", dir.path()));
    assert!(evidence.failures().is_empty());
    let sheet = &evidence.scenarios[0].sheets[0];
    assert_screenshot(sheet, dir.path());
    let tolerances = Tolerances::default();

    // Mark colours: read from a screenshot of the panes, coverage stated, marks apart from
    // guides, and recounting the stored screenshot gives the same histogram.
    let colours = sheet
        .mark_colours
        .as_ref()
        .and_then(|c| c.captured())
        .expect("mark colours");
    assert!(
        sheet
            .marks_screenshot
            .as_ref()
            .and_then(|s| s.captured())
            .is_some()
    );
    let charts = sheet.zones.iter().filter(|z| z.kind == "viz").count();
    assert_eq!(colours.len(), charts, "one histogram per chart zone");
    for zone in colours {
        assert_eq!(zone.source, ColourSource::Screenshot);
        let coverage = zone.coverage.as_ref().expect("coverage is stated");
        if coverage.status == CoverageStatus::Complete {
            assert!(!zone.marks.is_empty(), "a complete zone has marks");
            assert!(compare_mark_colours(zone, zone, &tolerances).is_pass());
        } else {
            assert!(!coverage.reasons.is_empty(), "an incomplete zone says why");
        }
        for outcome in [
            compare_guide_colours(zone, zone, &tolerances),
            compare_mark_geometry(zone, zone, &tolerances),
        ] {
            assert!(outcome.is_pass() || matches!(outcome, Outcome::NotEvaluable(_)));
        }
    }
    let mut recounted = evidence.clone();
    assert!(recount_mark_colours(&mut recounted, dir.path()).unwrap() > 0);
    assert_eq!(
        recounted.scenarios[0].sheets[0].mark_colours, sheet.mark_colours,
        "the histogram is a function of the stored screenshot"
    );

    // Axes: one entry per axis drawn, with its rectangle and its ticks in screen order; field
    // labels looked for everywhere.
    let axes = sheet
        .axes
        .as_ref()
        .and_then(|a| a.captured())
        .expect("axes");
    assert!(
        axes.iter()
            .any(|zone| zone.axes.iter().any(|axis| axis.ticks.len() >= 2))
    );
    for zone in axes {
        assert!(zone.per_axis() && zone.field_labels_read);
        assert!(compare_axes(zone, zone).is_pass());
    }
    let texts = sheet
        .texts
        .as_ref()
        .and_then(|t| t.captured())
        .expect("texts");
    assert!(
        texts
            .iter()
            .flat_map(|block| &block.lines)
            .any(|line| line.rows.is_some_and(|rows| rows >= 1))
    );

    // The screenshot scores 1 against itself on every zone, and the reviewer picture renders.
    let shot = sheet
        .screenshot
        .as_ref()
        .and_then(|s| s.captured())
        .unwrap();
    let image = Image::decode_png(&std::fs::read(dir.path().join(&shot.file)).unwrap()).unwrap();
    let origin = sheet.bounds.unwrap();
    let pairs: Vec<ZonePair> = sheet
        .zones
        .iter()
        .filter_map(|zone| {
            let rect = Rect {
                x: zone.rect.x - origin.x,
                y: zone.rect.y - origin.y,
                ..zone.rect
            };
            Some(ZonePair {
                name: zone.id.to_string(),
                tableau: rect,
                app: rect,
                kind: ZoneKind::of(&zone.kind)?,
                marks_only: false,
            })
        })
        .collect();
    assert!(!pairs.is_empty());
    let report = score(&image, &image, &pairs);
    assert!(
        report
            .zones
            .iter()
            .all(|zone| zone.score.is_none_or(|s| s > 0.999))
    );
    let picture = picture(&image, &image, &pairs, &report);
    assert!(!picture.encode_png().unwrap().is_empty());
}

#[test]
#[ignore = "needs a browser and network access to Tableau Public"]
fn story_points_are_each_read_while_active() {
    let dir = tempfile::tempdir().unwrap();
    let evidence = run(&request("twoeras", dir.path()));
    assert!(evidence.failures().is_empty());
    let points: Vec<_> = evidence.scenarios[0]
        .sheets
        .iter()
        .filter_map(|sheet| sheet.story_point.as_ref().map(|point| (point.index, sheet)))
        .collect();
    assert!(points.len() >= 2, "a story yields one sheet per point");
    let indexes: Vec<u32> = points.iter().map(|(index, _)| *index).collect();
    let expected: Vec<u32> = (0..u32::try_from(points.len()).unwrap()).collect();
    assert_eq!(indexes, expected, "points in order, each once");
    for (_, sheet) in &points {
        assert_screenshot(sheet, dir.path());
        assert!(sheet.texts.as_ref().and_then(|t| t.captured()).is_some());
    }
    let hashes: std::collections::BTreeSet<_> = points
        .iter()
        .filter_map(|(_, sheet)| sheet.screenshot.as_ref()?.captured().map(|s| &s.sha256))
        .collect();
    assert!(hashes.len() > 1, "story points render differently");
}
