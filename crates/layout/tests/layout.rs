//! The layout planner on a synthetic workbook (`fixtures/layout.twb`), with rectangles worked
//! out by hand from the rules in the crate documentation.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeMap;
use std::path::Path;

use rfm_ir::NodeId;
use rfm_ir::layout::{
    DashboardPlan, GeometrySource, PageKind, PixelSize, Rect, SizeBasis, ZoneContent, ZoneKind,
    ZonePlan,
};
use rfm_ir::oracle::OracleCapture;
use rfm_ir::semantic::SemanticModel;
use rfm_ir::workbook::Workbook;
use rfm_layout::{Options, Planning, compare, plan};
use rfm_tableau::{ExtractOptions, extract_with, open};

/// Stack size for resolving.
const STACK_BYTES: usize = 16 << 20;

fn load() -> (Workbook, SemanticModel) {
    load_fixture("layout.twb")
}

fn load_fixture(name: &str) -> (Workbook, SemanticModel) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let raw = open(&path).unwrap();
    let workbook = extract_with(&raw, &ExtractOptions::default())
        .unwrap()
        .workbook;
    let model = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, || rfm_resolve::resolve(&workbook).model)
            .unwrap()
            .join()
            .unwrap()
    });
    (workbook, model)
}

fn planning(options: &Options) -> Planning {
    let (workbook, model) = load();
    plan(&workbook, &model, options)
}

fn dashboard<'a>(planning: &'a Planning, name: &str) -> &'a DashboardPlan {
    planning
        .plan
        .dashboards
        .iter()
        .find(|dashboard| dashboard.name == name)
        .unwrap()
}

fn zone(dashboard: &DashboardPlan, zone_id: i64) -> &ZonePlan {
    dashboard
        .zones
        .iter()
        .find(|zone| zone.zone_id == Some(zone_id))
        .unwrap()
}

const fn rect(x: i64, y: i64, width: i64, height: i64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn codes(planning: &Planning) -> BTreeMap<String, usize> {
    let mut codes = BTreeMap::new();
    for diagnostic in planning.diagnostics.iter() {
        *codes
            .entry(diagnostic.code.as_str().to_owned())
            .or_default() += 1;
    }
    codes
}

fn worksheet(name: &str) -> NodeId {
    NodeId::root(rfm_ir::workbook::kind::WORKSHEET, name)
}

#[test]
fn fixed_dashboard_places_nested_containers_from_stored_units_rounding_half_up() {
    let planning = planning(&Options::default());
    let nested = dashboard(&planning, "Nested");
    assert_eq!(
        nested.size,
        PixelSize {
            width: 1001,
            height: 801
        }
    );
    assert_eq!(nested.size_basis, SizeBasis::Authored);
    let expected = [
        (1, ZoneKind::TiledContainer, rect(0, 0, 1001, 801)),
        // 50000 units of 801 pixels is 400.5: rounded half up.
        (2, ZoneKind::HorizontalContainer, rect(0, 0, 1001, 401)),
        (3, ZoneKind::Worksheet, rect(0, 0, 200, 401)),
        (4, ZoneKind::VerticalContainer, rect(200, 0, 801, 401)),
        (5, ZoneKind::Worksheet, rect(200, 0, 801, 200)),
        (6, ZoneKind::Text, rect(200, 200, 801, 201)),
        (7, ZoneKind::Blank, rect(0, 401, 1001, 400)),
        (8, ZoneKind::Text, rect(100, 80, 300, 160)),
        (9, ZoneKind::Blank, rect(501, 481, 100, 80)),
        (10, ZoneKind::ShowHideButton, rect(801, 0, 100, 40)),
        (11, ZoneKind::VerticalContainer, rect(601, 0, 200, 240)),
    ];
    for (zone_id, kind, outer) in expected {
        let planned = zone(nested, zone_id);
        assert_eq!(
            (&planned.kind, planned.outer),
            (&kind, outer),
            "zone {zone_id}"
        );
        assert_eq!(planned.geometry, GeometrySource::Stored, "zone {zone_id}");
    }
    // Parents, drawing order and floating.
    assert_eq!(zone(nested, 5).parent.as_ref(), Some(&zone(nested, 4).id));
    assert_eq!(zone(nested, 1).parent, None);
    for (index, planned) in nested.zones.iter().enumerate() {
        assert_eq!(planned.z as usize, index);
    }
    assert!(!zone(nested, 3).floating);
    assert!(zone(nested, 8).floating);
    assert!(
        zone(nested, 12).floating,
        "children of a floating container float"
    );
    assert!(
        zone(nested, 8).z > zone(nested, 7).z,
        "floating zones draw above tiled ones"
    );
}

#[test]
fn margin_border_and_padding_shrink_the_inner_rectangle() {
    let planning = planning(&Options::default());
    let blank = zone(dashboard(&planning, "Nested"), 7);
    // 4 margin + 2 border + 6 padding on every side.
    assert_eq!(blank.inner, rect(12, 413, 977, 376));
    let decoration = &blank.decoration;
    assert_eq!(decoration.margin.left, 4);
    assert_eq!(decoration.padding.bottom, 6);
    assert_eq!(
        decoration.border.as_ref().map(|border| border.width),
        Some(2)
    );
    assert_eq!(decoration.background.as_deref(), Some("#f0f0f0"));
    let plain = zone(dashboard(&planning, "Nested"), 6);
    assert_eq!(plain.inner, plain.outer);
    assert!(plain.decoration.border.is_none());
}

#[test]
fn drop_down_filters_in_a_vertical_container_grow_to_their_natural_height() {
    let planning = planning(&Options::default());
    let nested = dashboard(&planning, "Nested");
    // Stored at 48 pixels each; a single-value drop-down needs 49 + 8 of margin, a
    // multiple-value one 44 + 8, and the second moves down by the first one's growth.
    assert_eq!(zone(nested, 12).outer, rect(601, 0, 200, 57));
    assert_eq!(zone(nested, 13).outer, rect(601, 57, 200, 52));
    assert_eq!(zone(nested, 12).geometry, GeometrySource::Estimated);
}

#[test]
fn hidden_zones_and_show_hide_buttons_are_linked() {
    let planning = planning(&Options::default());
    let nested = dashboard(&planning, "Nested");
    let hidden = zone(nested, 9);
    let button = zone(nested, 10);
    assert!(!hidden.visibility.initially_visible);
    assert_eq!(hidden.visibility.toggled_by, vec![button.id.clone()]);
    assert!(zone(nested, 8).visibility.initially_visible);
    match &button.content {
        Some(ZoneContent::Button {
            toggles, caption, ..
        }) => {
            assert_eq!(toggles, &vec![hidden.id.clone()]);
            assert_eq!(caption.as_deref(), Some("Show"));
        }
        other => panic!("unexpected button content {other:?}"),
    }
}

#[test]
fn worksheet_zones_resolve_and_carry_their_title() {
    let planning = planning(&Options::default());
    let nested = dashboard(&planning, "Nested");
    let map = zone(nested, 3);
    assert_eq!(
        map.content,
        Some(ZoneContent::Worksheet {
            worksheet: worksheet("Map")
        })
    );
    let title = map.title.as_ref().unwrap();
    assert!(title.shown);
    // Default 15 pixel font: round(15 × 1.25) + 8.
    assert_eq!(title.estimated_height, 27);
    let detail = zone(nested, 5).title.as_ref().unwrap();
    assert!(!detail.shown);
    assert_eq!(detail.estimated_height, 0);
    assert!(!zone(nested, 5).caption.as_ref().unwrap().shown);
}

#[test]
fn every_zone_kind_is_typed_and_its_content_resolved() {
    let planning = planning(&Options::default());
    let kinds = dashboard(&planning, "Kinds");
    let expected = [
        (11, ZoneKind::Text),
        (12, ZoneKind::DashboardTitle),
        (13, ZoneKind::Image),
        (14, ZoneKind::WebPage),
        (15, ZoneKind::Blank),
        (16, ZoneKind::FilterControl),
        (17, ZoneKind::ParameterControl),
        (18, ZoneKind::ColorLegend),
        (19, ZoneKind::SizeLegend),
        (20, ZoneKind::ShapeLegend),
        (21, ZoneKind::MapLegend),
        (22, ZoneKind::HighlightControl),
        (23, ZoneKind::NavigationButton),
        (24, ZoneKind::DownloadButton),
        (25, ZoneKind::Extension),
        (26, ZoneKind::Unknown("mystery".to_owned())),
        (27, ZoneKind::Worksheet),
    ];
    for (zone_id, kind) in expected {
        assert_eq!(zone(kinds, zone_id).kind, kind, "zone {zone_id}");
    }
    assert_eq!(zone(kinds, 16).outer, rect(500, 0, 100, 100));
    match &zone(kinds, 16).content {
        Some(ZoneContent::Field {
            field,
            worksheet: shown_on,
            mode,
            ..
        }) => {
            assert!(field.is_some(), "filter field resolves");
            assert_eq!(shown_on.as_ref(), Some(&worksheet("Map")));
            assert_eq!(mode.as_deref(), Some("dropdown"));
        }
        other => panic!("unexpected filter content {other:?}"),
    }
    match &zone(kinds, 17).content {
        Some(ZoneContent::Parameter { parameter, .. }) => assert!(parameter.is_some()),
        other => panic!("unexpected parameter content {other:?}"),
    }
    match &zone(kinds, 13).content {
        Some(ZoneContent::Image { asset, scaled, .. }) => {
            assert_eq!(asset, &None);
            assert!(*scaled);
        }
        other => panic!("unexpected image content {other:?}"),
    }
    match &zone(kinds, 14).content {
        Some(ZoneContent::WebPage { url }) => {
            assert_eq!(url.as_deref(), Some("https://example.com/"));
        }
        other => panic!("unexpected web page content {other:?}"),
    }
    assert_eq!(
        zone(kinds, 27).content,
        None,
        "the missing worksheet is not invented"
    );
    let codes = codes(&planning);
    assert_eq!(codes.get("LAY0201"), Some(&1), "unknown kind: {codes:?}");
    assert_eq!(
        codes.get("LAY0202"),
        Some(&1),
        "missing worksheet: {codes:?}"
    );
    assert_eq!(codes.get("LAY0204"), Some(&1), "missing image: {codes:?}");
    assert_eq!(
        codes.get("LAY0203"),
        None,
        "every field resolves: {codes:?}"
    );
}

#[test]
fn device_layouts_and_stories_are_recorded_not_planned() {
    let planning = planning(&Options::default());
    let nested = dashboard(&planning, "Nested");
    assert_eq!(nested.device_layouts.len(), 1);
    let codes = codes(&planning);
    assert_eq!(codes.get("LAY0001"), Some(&1));
    assert_eq!(codes.get("LAY0002"), Some(&1));
    assert!(
        planning
            .plan
            .dashboards
            .iter()
            .all(|dashboard| dashboard.name != "Story")
    );
}

#[test]
fn automatic_dashboard_without_a_target_is_planned_at_the_default_size() {
    let planning = planning(&Options::default());
    let auto = dashboard(&planning, "Auto");
    assert_eq!(auto.size, rfm_layout::DEFAULT_SIZE);
    assert_eq!(auto.size_basis, SizeBasis::Default);
    assert_eq!(codes(&planning).get("LAY0102"), Some(&2));
}

#[test]
fn automatic_dashboard_is_solved_at_its_target_size() {
    let options = Options {
        target: Some(PixelSize {
            width: 1000,
            height: 600,
        }),
        ..Options::default()
    };
    let planning = planning(&options);
    let auto = dashboard(&planning, "Auto");
    assert_eq!(
        auto.size,
        PixelSize {
            width: 1000,
            height: 600
        }
    );
    assert_eq!(auto.size_basis, SizeBasis::Target);
    let expected = [
        (2, rect(0, 0, 1000, 300)),
        // Fixed 150 plus 4 + 4 of margin.
        (3, rect(0, 0, 158, 300)),
        // The other 842 pixels shared 30000 : 50000.
        (4, rect(158, 0, 316, 300)),
        (5, rect(474, 0, 526, 300)),
        (6, rect(0, 300, 1000, 300)),
        // A partly filled container: stored extents scaled by the dashboard's height.
        (7, rect(0, 300, 1000, 60)),
        // 24 pixels stored, raised to 44 + 8.
        (8, rect(0, 360, 1000, 52)),
        // Floating: scaled with the dashboard.
        (9, rect(500, 300, 200, 120)),
    ];
    for (zone_id, outer) in expected {
        assert_eq!(zone(auto, zone_id).outer, outer, "zone {zone_id}");
    }
    assert_eq!(zone(auto, 3).inner, rect(4, 4, 150, 292));
    assert_eq!(zone(auto, 4).geometry, GeometrySource::Solved);
    assert_eq!(zone(auto, 8).geometry, GeometrySource::Estimated);
    assert_eq!(zone(auto, 9).geometry, GeometrySource::Estimated);
    let codes = codes(&planning);
    for code in ["LAY0101", "LAY0105", "LAY0106", "LAY0107"] {
        assert!(codes.contains_key(code), "{code} in {codes:?}");
    }
}

#[test]
fn solved_rectangles_tile_exactly_at_odd_sizes() {
    for (width, height) in [(999, 599), (1001, 601), (333, 777)] {
        let target = PixelSize { width, height };
        let planning = planning(&Options {
            targets: BTreeMap::from([(
                NodeId::root(rfm_ir::workbook::kind::DASHBOARD, "Auto"),
                target,
            )]),
            ..Options::default()
        });
        let auto = dashboard(&planning, "Auto");
        assert_eq!(auto.size, target);
        let row: Vec<Rect> = [3, 4, 5].map(|zone_id| zone(auto, zone_id).outer).to_vec();
        assert_eq!(row[0].x, 0);
        assert_eq!(row[0].right(), row[1].x);
        assert_eq!(row[1].right(), row[2].x);
        assert_eq!(row[2].right(), width, "{width}x{height}");
        assert_eq!(zone(auto, 2).outer.bottom(), zone(auto, 6).outer.y);
        assert_eq!(zone(auto, 6).outer.bottom(), height);
    }
}

#[test]
fn range_dashboard_is_clamped_to_its_range() {
    let planning = planning(&Options {
        target: Some(PixelSize {
            width: 1500,
            height: 500,
        }),
        ..Options::default()
    });
    let ranged = dashboard(&planning, "Ranged");
    assert_eq!(
        ranged.size,
        PixelSize {
            width: 1200,
            height: 600
        }
    );
    assert_eq!(zone(ranged, 2).outer, rect(0, 0, 1200, 600));
    // Fixed-size dashboards ignore the target.
    assert_eq!(
        dashboard(&planning, "Nested").size,
        PixelSize {
            width: 1001,
            height: 801
        }
    );
}

#[test]
fn comparison_counts_edge_differences_and_unmatched_objects() {
    let planning = planning(&Options::default());
    let nested = dashboard(&planning, "Nested");
    let mut objects = Vec::new();
    for planned in &nested.zones {
        let zone_id = planned.zone_id.unwrap();
        if zone_id == 6 {
            continue;
        }
        let shift = if zone_id == 8 { 3 } else { 0 };
        objects.push(serde_json::json!({
            "id": zone_id,
            "objectType": "blank",
            "name": "",
            "position": { "x": planned.outer.x + shift, "y": planned.outer.y },
            "size": { "width": planned.outer.width, "height": planned.outer.height },
            "floating": planned.floating,
            "visible": planned.visibility.initially_visible,
        }));
    }
    objects.push(serde_json::json!({
        "id": 99,
        "objectType": "text",
        "name": "",
        "position": { "x": 0, "y": 0 },
        "size": { "width": 1, "height": 1 },
        "floating": true,
        "visible": true,
    }));
    let capture: OracleCapture = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1,
        "source": {
            "viewUrl": "https://example.com/views/synthetic",
            "workbook": "synthetic",
            "initialSheet": "Nested",
            "publishedSheets": [],
            "viewport": { "width": 1200, "height": 900 },
        },
        "provenance": {
            "capturedAt": "2000-01-01T00:00:00Z",
            "browser": { "name": "test", "version": "0", "userAgent": "test" },
            "harnessVersion": "0",
            "embeddingApi": "test",
        },
        "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
        "parameters": [],
        "scenarios": [{
            "id": "initial",
            "state": { "activeSheet": "Nested", "parameters": [] },
            "sheets": [{
                "name": "Nested",
                "sheetType": "dashboard",
                "objects": objects,
                "worksheets": [],
                "timings": {},
            }],
            "timings": { "totalMs": 0 },
        }],
    }))
    .unwrap();
    let comparison = compare(&planning.plan, &capture);
    let nested = comparison
        .dashboards
        .iter()
        .find(|dashboard| dashboard.dashboard == nested.id)
        .unwrap();
    let counts = &nested.counts;
    assert_eq!(counts.planned, 13);
    assert_eq!(counts.objects, 13);
    assert_eq!(counts.matched, 12);
    assert_eq!(counts.within_0px, 11);
    assert_eq!(counts.worse, 1);
    assert_eq!(counts.visibility_mismatches, 0);
    assert_eq!(counts.plan_only.values().sum::<usize>(), 1);
    assert_eq!(
        counts.capture_only,
        BTreeMap::from([("text".to_owned(), 1)])
    );
    assert_eq!(nested.edge_differences.get(&3), Some(&1));
    assert_eq!(nested.residuals.len(), 1);
    // The other dashboards are not in the capture.
    assert_eq!(comparison.not_captured.len(), 3);
}

/// Plans `fixtures/tabs.twb`: the tab `Trend` at 1000x600, with four regions in its data.
fn tabs() -> Planning {
    let (workbook, model) = load_fixture("tabs.twb");
    let trend = worksheet("Trend");
    let options = Options {
        targets: BTreeMap::from([(
            trend.clone(),
            PixelSize {
                width: 1000,
                height: 600,
            },
        )]),
        members: BTreeMap::from([(
            trend,
            BTreeMap::from([("[federated.syn].[none:Region:nk]".to_owned(), 4)]),
        )]),
        ..Options::default()
    };
    plan(&workbook, &model, &options)
}

#[test]
fn worksheet_tabs_are_pages_after_the_dashboards_in_tab_order() {
    let planning = tabs();
    let pages: Vec<_> = planning
        .plan
        .dashboards
        .iter()
        .map(|page| (page.name.as_str(), page.page, page.id.clone()))
        .collect();
    // `Inner`'s tab is hidden: it is not a page.
    assert_eq!(
        pages,
        [
            ("Trend", PageKind::Worksheet, worksheet("Trend")),
            ("Plain", PageKind::Worksheet, worksheet("Plain")),
        ]
    );
}

#[test]
fn a_worksheet_tab_draws_its_legends_and_controls_in_columns_beside_the_view() {
    let planning = tabs();
    let trend = dashboard(&planning, "Trend");
    assert_eq!(trend.size_basis, SizeBasis::Target);
    let kinds: Vec<_> = trend.zones.iter().map(|z| z.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            ZoneKind::TiledContainer,
            ZoneKind::Worksheet,
            ZoneKind::VerticalContainer,
            ZoneKind::FilterControl,
            ZoneKind::VerticalContainer,
            ZoneKind::ColorLegend,
            ZoneKind::ParameterControl,
            ZoneKind::Unknown("currpage".to_owned()),
            ZoneKind::SizeLegend,
        ]
    );
    assert_eq!(zone(trend, 1).outer, rect(0, 0, 1000, 600));
    let view = zone(trend, 2);
    // The left strip has the default size (160), the right one 248: columns 165 and 253 wide.
    assert_eq!(view.outer, rect(165, 0, 582, 600));
    assert!(view.title.as_ref().unwrap().shown);
    assert!(!view.caption.as_ref().unwrap().shown);
    assert_eq!(
        view.content,
        Some(ZoneContent::Worksheet {
            worksheet: worksheet("Trend")
        })
    );
    assert_eq!(zone(trend, 3).outer, rect(0, 0, 165, 600));
    // A list of four regions and "(All)": 16 + 19 * 5.
    assert_eq!(zone(trend, 4).outer, rect(0, 0, 165, 111));
    assert_eq!(zone(trend, 5).outer, rect(747, 0, 253, 600));
    // Four regions: 29 + 19 * 4; three parameter members: 16 + 19 * 3; the page player 133; the
    // size legend moved from the top edge, its count unknown: 43 + 16 * 5.
    assert_eq!(zone(trend, 6).outer, rect(747, 0, 253, 105));
    assert_eq!(zone(trend, 7).outer, rect(747, 105, 253, 73));
    assert_eq!(zone(trend, 8).outer, rect(747, 178, 253, 133));
    assert_eq!(zone(trend, 9).outer, rect(747, 311, 253, 123));
    for card in 4..=9 {
        let expected = if card == 5 {
            GeometrySource::Solved
        } else {
            GeometrySource::Estimated
        };
        assert_eq!(zone(trend, card).geometry, expected, "zone {card}");
    }
    let Some(ZoneContent::Field {
        field,
        worksheet: on,
        ..
    }) = &zone(trend, 6).content
    else {
        panic!("the colour legend shows a field");
    };
    assert!(field.is_some());
    assert_eq!(on.as_ref(), Some(&worksheet("Trend")));
    assert!(matches!(
        &zone(trend, 7).content,
        Some(ZoneContent::Parameter {
            parameter: Some(_),
            ..
        })
    ));
    assert_eq!(zone(trend, 4).parent, Some(zone(trend, 3).id.clone()));
    assert_eq!(zone(trend, 9).parent, Some(zone(trend, 5).id.clone()));
}

#[test]
fn a_worksheet_tab_reports_cards_it_moves_estimates_or_does_not_draw() {
    let planning = tabs();
    let codes = codes(&planning);
    // The summary card.
    assert_eq!(codes.get("LAY0003"), Some(&1));
    // The page player: its room kept, not interpreted.
    assert_eq!(codes.get("LAY0201"), Some(&1));
    // One diagnostic for Trend's six cards, which names the one count assumed.
    assert_eq!(codes.get("LAY0110"), Some(&1));
    let estimated = planning
        .diagnostics
        .iter()
        .find(|d| d.code.as_str() == "LAY0110")
        .unwrap();
    assert!(estimated.message.contains("1 with a member count"));
    // The size legend on the top edge.
    assert_eq!(codes.get("LAY0111"), Some(&1));
    // Plain has no target.
    assert_eq!(codes.get("LAY0102"), Some(&1));
}

#[test]
fn a_worksheet_tab_without_cards_gives_the_view_the_whole_page() {
    let planning = tabs();
    let plain = dashboard(&planning, "Plain");
    assert_eq!(plain.size, rfm_layout::DEFAULT_SIZE);
    assert_eq!(plain.zones.len(), 2);
    let full = rect(
        0,
        0,
        rfm_layout::DEFAULT_SIZE.width,
        rfm_layout::DEFAULT_SIZE.height,
    );
    assert_eq!(zone(plain, 2).outer, full);
    assert!(!zone(plain, 2).title.as_ref().unwrap().shown);
}

#[test]
fn a_capture_gives_tab_sizes_and_member_counts() {
    let planning = tabs();
    let value = |v: &str| serde_json::json!({ "value": v, "formatted": v });
    let capture: OracleCapture = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1,
        "source": {
            "viewUrl": "https://example.com/views/synthetic",
            "workbook": "synthetic",
            "initialSheet": "Trend",
            "publishedSheets": [
                { "name": "Trend", "sheetType": "worksheet" },
            ],
            "viewport": { "width": 1200, "height": 900 },
        },
        "provenance": {
            "capturedAt": "2000-01-01T00:00:00Z",
            "browser": { "name": "test", "version": "0", "userAgent": "test" },
            "harnessVersion": "0",
            "embeddingApi": "test",
        },
        "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
        "parameters": [],
        "scenarios": [{
            "id": "initial",
            "state": { "activeSheet": "Trend", "parameters": [] },
            "sheets": [{
                "name": "Trend",
                "sheetType": "worksheet",
                "objects": [],
                "worksheets": [{
                    "name": "Trend",
                    "data": {
                        "status": "captured",
                        "columns": [
                            {
                                "fieldName": "Region",
                                "fieldId": "[federated.syn].[none:Region:nk]",
                                "dataType": "string",
                            },
                        ],
                        "rowCount": 3,
                        "rows": [[value("East")], [value("West")], [value("East")]],
                    },
                    "timings": { "readMs": 0 },
                }],
                "timings": {},
            }],
            "timings": { "totalMs": 0 },
        }],
    }))
    .unwrap();
    // Only the published tab has a size: the viewport less Tableau's toolbar.
    assert_eq!(
        compare::rendered_sizes(&planning.plan, &capture),
        BTreeMap::from([(
            worksheet("Trend"),
            PixelSize {
                width: 1200,
                height: 900 - compare::TOOLBAR_HEIGHT,
            }
        )])
    );
    assert_eq!(
        compare::members(&capture),
        BTreeMap::from([(
            worksheet("Trend"),
            BTreeMap::from([("[federated.syn].[none:Region:nk]".to_owned(), 2)])
        )])
    );
    // A tab is not compared against the capture's dashboard objects.
    let comparison = compare(&planning.plan, &capture);
    assert!(comparison.dashboards.is_empty());
    assert!(comparison.not_captured.is_empty());
}
