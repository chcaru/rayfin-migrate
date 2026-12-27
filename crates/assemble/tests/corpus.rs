//! The builder over the sample corpus. Asserts counts only: nothing derived from a corpus workbook
//! is written to any committed file.
//!
//! Every sample is built offline and, when its oracle capture is present
//! (`rfm_testkit::corpus::capture`), with the capture, which also gives the app its fixtures.
//! The counts pin what the assembler can draw; a change in them should be deliberate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeMap;
use std::path::Path;

use rfm_ir::app::{AppInput, ColorSpec, Construct, LayerSpec, ZoneRender};
use rfm_ir::oracle::OracleCapture;

/// What a sample's app holds: dashboards, worksheets, zones that draw something, worksheets drawn
/// as placeholders, placeholders by blocking construct (a worksheet counts once per construct
/// that blocks it, a zone once), and fixtures whose rows Tableau's capture does not hold, in
/// full (missing) or for some columns.
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    dashboards: usize,
    sheets: usize,
    zones: usize,
    blocked_sheets: usize,
    placeholders: BTreeMap<&'static str, usize>,
    unknown_fixtures: usize,
    partial_fixtures: usize,
}

fn counts(input: &AppInput) -> Counts {
    let mut placeholders: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut blocked_sheets = 0;
    for sheet in &input.sheets {
        let mut constructs: Vec<Construct> = sheet.blockers.iter().map(|b| b.construct).collect();
        if sheet.chart.is_none() && constructs.is_empty() {
            constructs.push(Construct::Sheet);
        }
        constructs.sort();
        constructs.dedup();
        if !constructs.is_empty() {
            blocked_sheets += 1;
        }
        for construct in constructs {
            *placeholders.entry(construct.as_str()).or_default() += 1;
        }
    }
    for zone in input.dashboards.iter().flat_map(|d| &d.zones) {
        if let Some((construct, _)) = zone.content.unfinished() {
            *placeholders.entry(construct.as_str()).or_default() += 1;
        }
    }
    Counts {
        dashboards: input.dashboards.len(),
        sheets: input.sheets.len(),
        zones: input.dashboards.iter().map(|d| d.zones.len()).sum(),
        blocked_sheets,
        placeholders,
        unknown_fixtures: input
            .fixtures
            .iter()
            .filter(|f| f.missing.is_some())
            .count(),
        partial_fixtures: input
            .fixtures
            .iter()
            .filter(|f| f.missing.is_none() && !f.missing_columns.is_empty())
            .count(),
    }
}

/// Expected counts per sample, with its capture.
///
/// - lod, window: everything is drawn;
/// - drill: a mark and maps; 11 of its zones open hidden behind a show/hide button
///   and are drawn under its state;
/// - hr: parameter controls (zones);
/// - kpi: Measure Names on colour without Measure Values, and parameter and filter controls;
/// - seattle: filter controls and images that are not packaged;
/// - crunch, twoeras: maps, forecasts, legends of those, and filter and parameter controls.
///
/// A worksheet published as a tab of its own is a page too, counted with the dashboards: crunch
/// has five, seattle eleven (with their filter cards and a legend), drill one.
///
/// The last pair counts fixtures: twoeras is published only as a story, through which Tableau
/// returns no rows, so none of its fixtures is known; crunch's one worksheet that is only a tab is
/// not in the capture, which shows its dashboards; drill has a field that is not a column of the
/// captured data.
fn expected(id: &str) -> Option<Counts> {
    let c = |dashboards,
             sheets,
             zones,
             blocked_sheets,
             placeholders: &[(&'static str, usize)],
             (unknown_fixtures, partial_fixtures)| Counts {
        dashboards,
        sheets,
        zones,
        blocked_sheets,
        placeholders: placeholders.iter().copied().collect(),
        unknown_fixtures,
        partial_fixtures,
    };
    Some(match id {
        "lod" => c(1, 3, 21, 0, &[], (0, 0)),
        "window" => c(1, 4, 21, 0, &[], (0, 0)),
        "crunch" => c(9, 5, 22, 1, &[("legend", 4), ("sheet", 1)], (1, 0)),
        "drill" => c(2, 23, 54, 2, &[("mark", 1), ("sheet", 2)], (0, 1)),
        "hr" => c(4, 35, 105, 0, &[], (0, 0)),
        "kpi" => c(5, 27, 84, 0, &[("filterControl", 3)], (0, 0)),
        "seattle" => c(
            13,
            11,
            103,
            0,
            &[("filterControl", 59), ("image", 4)],
            (0, 0),
        ),
        "twoeras" => c(4, 8, 19, 1, &[("filterControl", 4), ("sheet", 1)], (8, 0)),
        _ => return None,
    })
}

fn capture(id: &str) -> Option<OracleCapture> {
    let path = rfm_testkit::corpus::capture(id)?;
    let bytes = std::fs::read(&path).expect("a capture must be readable");
    Some(serde_json::from_slice(&bytes).expect("a capture must parse"))
}

fn build(path: &Path, capture: Option<&OracleCapture>) -> AppInput {
    let prepared = rfm_assemble::stages::prepare(path, capture).unwrap();
    rfm_assemble::build(&prepared.inputs(capture))
}

/// Every query a sheet reads exists, and with a capture every query has its fixture.
fn check_references(id: &str, input: &AppInput, with_capture: bool, failures: &mut Vec<String>) {
    for sheet in &input.sheets {
        if input.query(&sheet.query).is_none() {
            failures.push(format!("{id}: a sheet reads a missing query"));
        }
    }
    if with_capture {
        let missing = input
            .queries
            .iter()
            .filter(|q| input.fixture(&q.name).is_none())
            .count();
        if missing > 0 {
            failures.push(format!("{id}: {missing} queries without a fixture"));
        }
    }
}

#[test]
fn corpus_builds_with_the_expected_counts() {
    let mut failures = Vec::new();
    for (id, path) in rfm_testkit::corpus::all() {
        let offline = build(&path, None);
        check_references(&id, &offline, false, &mut failures);
        assert_eq!(
            serde_json::to_string(&offline).unwrap(),
            serde_json::to_string(&build(&path, None)).unwrap(),
            "{id}: the builder is not deterministic"
        );
        let Some(capture) = capture(&id) else {
            continue;
        };
        let input = build(&path, Some(&capture));
        check_references(&id, &input, true, &mut failures);
        let actual = counts(&input);
        eprintln!("{id}: {actual:?}");
        match expected(&id) {
            Some(expected) if expected == actual => {}
            Some(expected) => {
                failures.push(format!("{id}: expected {expected:?}, built {actual:?}"));
            }
            None => failures.push(format!("{id}: no expected counts")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A legend zone imports its scale from a module of its own, which the sheet imports too: a scale
/// declared inside the sheet's module, a combination's among them, is not exported to the legend.
#[test]
fn every_legend_reads_a_shared_scale() {
    let mut shown = 0;
    for (id, path) in rfm_testkit::corpus::all() {
        let input = build(&path, capture(&id).as_ref());
        for zone in input.dashboards.iter().flat_map(|d| &d.zones) {
            let ZoneRender::Legend { scale, .. } = &zone.content else {
                continue;
            };
            let scale = input.scales.iter().find(|s| &s.name == scale).unwrap();
            let sheet = input.sheets.iter().find(|s| s.id == scale.sheet).unwrap();
            assert_ne!(
                scale.file, sheet.file,
                "{id}: {} is the sheet's own",
                scale.name
            );
            shown += usize::from(!scale.combination.is_empty());
        }
    }
    if rfm_testkit::corpus::workbook("crunch").is_some() {
        assert!(shown > 0, "no legend of a combination in the corpus");
    }
}

/// A donut is two pies in one pane, a ring coloured by a field and a hole in one colour above it,
/// each at the size the workbook fixes: drawn at the default size, the hole covers the ring.
#[test]
fn donuts_draw_their_hole_inside_their_ring() {
    let Some(path) = rfm_testkit::corpus::workbook("hr") else {
        return;
    };
    let input = build(&path, capture("hr").as_ref());
    let donuts: Vec<(f64, f64)> = input
        .sheets
        .iter()
        .filter_map(|sheet| {
            let pies: Vec<_> = sheet
                .chart
                .as_ref()?
                .layers
                .iter()
                .filter(|layer| layer.mark == "pie")
                .collect();
            let fixed = |layer: &&&LayerSpec| matches!(layer.color, Some(ColorSpec::Fixed { .. }));
            let ring = pies.iter().find(|layer| !fixed(layer))?;
            let hole = pies.iter().find(fixed)?;
            Some((ring.pie_diameter?, hole.pie_diameter?))
        })
        .collect();
    assert_eq!(donuts.len(), 4, "{donuts:?}");
    for (ring, hole) in donuts {
        assert!(hole < ring && ring <= 1.0, "ring {ring}, hole {hole}");
    }
}

/// A circle of one size takes half the mark size as its share of the band of a discrete axis
/// (kpi's dot charts, mark size 0.8896); circles drawn with other marks take none (window's with
/// lines, hr's with Gantt bars and text).
#[test]
fn circles_of_one_size_take_a_band_only_beside_a_discrete_axis() {
    let circles = |id: &str, alone: bool| -> Option<Vec<Option<f64>>> {
        let path = rfm_testkit::corpus::workbook(id)?;
        let input = build(&path, capture(id).as_ref());
        Some(
            input
                .sheets
                .iter()
                .filter_map(|s| s.chart.as_ref())
                .filter(|c| c.layers.iter().all(|l| l.mark == "circle") == alone)
                .flat_map(|c| &c.layers)
                .filter(|l| l.mark == "circle" && l.size.is_none())
                .map(|l| l.band)
                .collect(),
        )
    };
    if let Some(kpi) = circles("kpi", true) {
        let banded: Vec<_> = kpi.iter().flatten().collect();
        assert!(banded.len() >= 4, "{kpi:?}");
        assert!(
            banded.iter().all(|b| (**b - 0.4448).abs() < 1e-9),
            "{kpi:?}"
        );
    }
    for (id, alone) in [("window", false), ("hr", false)] {
        if let Some(found) = circles(id, alone) {
            assert!(
                !found.is_empty() && found.iter().all(Option::is_none),
                "{id}: {found:?}"
            );
        }
    }
}

fn gantt_input(slider: Option<&str>, sized: bool, continuous_across: bool) -> AppInput {
    let source = include_str!("../../plan/tests/fixtures/view_order_values.twb")
        .replace("<mark class='Bar' />", "<mark class='GanttBar' />");
    let source = if let Some(slider) = slider {
        source.replacen(
            "<mark class='GanttBar' />",
            &format!(
                "<mark class='GanttBar' /><style><style-rule element='mark'>\
                 <format attr='size' value='{slider}' /></style-rule></style>"
            ),
            1,
        )
    } else {
        source
    };
    let source = if sized {
        source.replacen(
            "<encodings>",
            "<encodings><size column='[federated.shop].[avg:Amount:qk]' />",
            1,
        )
    } else {
        source
    };
    let source = if continuous_across {
        source.replacen(
            "<rows total='true'>[federated.shop].[none:Area:nk]</rows>",
            "<rows>[federated.shop].[avg:Amount:qk]</rows>",
            1,
        )
    } else {
        source
    };
    let raw = rfm_tableau::read(
        std::io::Cursor::new(source.as_bytes()),
        "Tick.twb",
        &rfm_tableau::Limits::default(),
    )
    .unwrap();
    let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let layout = rfm_layout::plan(&workbook, &model, &rfm_layout::Options::default()).plan;
    let visual = rfm_visual::plan(&workbook, &model, None);
    rfm_assemble::build(&rfm_assemble::Inputs {
        workbook: &workbook,
        model: &model,
        layout: &layout,
        visual: &visual,
        capture: None,
        evidence: None,
        assets: &Default::default(),
        data: None,
        maps: false,
    })
}

#[test]
fn a_gantt_tick_carries_its_written_or_default_share() {
    for (slider, sized, continuous_across, expected) in [
        (Some("1.2"), false, false, Some(0.6)),
        (None, false, false, Some(0.75)),
        (Some("0.01"), false, false, Some(0.05)),
        (Some("3"), false, false, Some(1.0)),
        (Some("1.2"), true, false, None),
        (Some("1.2"), false, true, None),
    ] {
        let input = gantt_input(slider, sized, continuous_across);
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Count Over Finer Rows")
            .unwrap();
        let layer = &sheet.chart.as_ref().unwrap().layers[0];
        assert_eq!(layer.mark, "gantt");
        assert_eq!(layer.size.is_some(), sized);
        let omitted = input.diagnostics.iter().any(|d| {
            d.node.as_ref() == Some(&sheet.id) && d.message.contains("the mark size `1.2`")
        });
        if !sized {
            assert_eq!(omitted, continuous_across, "mark size omission");
        }
        assert_eq!(layer.band, expected, "carried mark size");
    }
}

/// Tableau's clean theme draws a light grey line round every pane (seattle, the one sample with
/// it); its default theme draws none (hr).
#[test]
fn the_clean_theme_borders_every_pane() {
    for (id, bordered) in [("seattle", true), ("hr", false)] {
        let Some(path) = rfm_testkit::corpus::workbook(id) else {
            continue;
        };
        let input = build(&path, capture(id).as_ref());
        let charts: Vec<_> = input
            .sheets
            .iter()
            .filter_map(|s| s.chart.as_ref())
            .collect();
        assert!(!charts.is_empty(), "{id}: no chart");
        for chart in charts {
            let expected = bordered.then_some("#d7d7d7");
            assert_eq!(chart.pane_border.as_deref(), expected, "{id}");
        }
    }
}
