//! G4a and G4b over the synthetic golden workbook's assembly input and capture, with observations
//! written by hand as the browser harness would report them.

use rfm_ir::gates::{
    AppTooltipsEmpty, EvidenceCheckKind, EvidenceStatus, G4cReport, TooltipLine, TooltipReason,
    TooltipStatus,
};

use rfm_ir::oracle::{
    CustomShape, Evidence, EvidenceCapture, Failure, FailureReason, HeaderLocation, HeaderOrder,
    OrderLevel, OrderMember, OrderSide, ZoneOrder, ZoneShapes,
};
use rfm_ir::visual::{
    LabelPlan, LabelStyle, TemplatePart, TextStyle, TextTemplate, TooltipMode, TooltipPlan,
};
use serde_json::json;

use super::*;

/// The golden's parameter sheet, which these observations do not draw (nor the parameter's
/// controls): gate G3 covers what it sends in each state of its parameter, and these tests the
/// charts they were written for.
const PARAMETER_SHEET: &str = "Sales by Breakdown";

/// Tabs these observations do not draw: the golden app's own render tests cover them.
const OWN_TABS: [&str; 4] = ["Sales Mix", "Profit Grid", "Segment Shapes", "Packing Card"];

fn own_tab(name: &Value) -> bool {
    OWN_TABS.iter().any(|tab| name == tab)
}

fn retain(value: &mut Value, keep: impl Fn(&Value) -> bool) {
    if let Some(items) = value.as_array_mut() {
        items.retain(keep);
    }
}

fn input() -> AppInput {
    let mut input: Value = serde_json::from_str(include_str!(
        "../../../../assemble/tests/golden/app-input.json"
    ))
    .expect("golden assembly input");
    let sheet = format!("ws:{PARAMETER_SHEET}");
    let query = input["sheets"]
        .as_array()
        .and_then(|s| s.iter().find(|s| s["name"] == PARAMETER_SHEET))
        .map(|s| s["query"].clone());
    if let Some(object) = input.as_object_mut() {
        object.remove("inputs");
    }
    retain(&mut input["sheets"], |s| {
        s["name"] != PARAMETER_SHEET && !own_tab(&s["name"])
    });
    retain(&mut input["queries"], |q| {
        Some(&q["name"]) != query.as_ref()
            && !matches!(
                q["name"].as_str(),
                Some("sales-mix" | "profit-grid" | "segment-shapes")
            )
    });
    retain(&mut input["fixtures"], |f| {
        Some(&f["query"]) != query.as_ref()
            && !matches!(
                f["query"].as_str(),
                Some("sales-mix" | "profit-grid" | "segment-shapes")
            )
    });
    retain(&mut input["dashboards"], |d| !own_tab(&d["name"]));
    for dashboard in input["dashboards"].as_array_mut().into_iter().flatten() {
        retain(&mut dashboard["zones"], |z| {
            z["content"]["sheet"] != *sheet && z["content"]["kind"] != "parameterControl"
        });
    }
    serde_json::from_value(input).expect("golden assembly input")
}

fn capture() -> OracleCapture {
    let mut capture: Value = serde_json::from_str(include_str!(
        "../../../../assemble/tests/golden/capture.json"
    ))
    .expect("golden capture");
    capture["parameters"] = json!([]);
    retain(&mut capture["scenarios"], |s| s["steps"] == json!([]));
    retain(&mut capture["source"]["publishedSheets"], |s| {
        !own_tab(&s["name"])
    });
    for scenario in capture["scenarios"].as_array_mut().into_iter().flatten() {
        scenario["state"]["parameters"] = json!([]);
        retain(&mut scenario["sheets"], |s| !own_tab(&s["name"]));
        for sheet in scenario["sheets"].as_array_mut().into_iter().flatten() {
            if let Some(worksheets) = sheet.get_mut("worksheets") {
                retain(worksheets, |w| w["name"] != PARAMETER_SHEET);
            }
            // A worksheet's own sheet has no objects (the key is absent, not empty).
            if let Some(objects) = sheet.get_mut("objects") {
                retain(objects, |o| o["worksheet"] != PARAMETER_SHEET);
            }
        }
    }
    serde_json::from_value(capture).expect("golden capture")
}

/// The golden app without its placeholder zone (and Tableau without the object it stands for).
fn without_placeholder(input: &mut AppInput, capture: &mut OracleCapture) {
    input.dashboards[0]
        .zones
        .retain(|z| !matches!(z.content, ZoneRender::Placeholder { .. }));
    for sheet in &mut capture.scenarios[0].sheets {
        sheet.objects.retain(|o| o.object_type != "web-page");
    }
}

const fn rect(x: f64, y: f64, width: f64, height: f64) -> PixelRect {
    PixelRect {
        x,
        y,
        width,
        height,
    }
}

fn zone(rect: PixelRect, text: &str) -> RenderedZone {
    RenderedZone {
        rect,
        text: text.to_owned(),
        placeholder: false,
    }
}

fn binding(channel: &str, field: &str, kind: &str) -> Value {
    json!({ "channel": channel, "field": field, "kind": kind })
}

fn shelf(field: &str, kind: &str, role: &str) -> Value {
    json!({ "field": field, "kind": kind, "role": role, "dualAxis": null })
}

/// A header level as the probe reports it: `members` in header order, each spanning one cell unless
/// `spans` gives its last cell.
fn header_level(field: &str, members: &[&str], spans: &[usize]) -> Value {
    let mut start = 0;
    let members: Vec<Value> = members
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let end = spans.get(i).copied().unwrap_or(start);
            let member = json!({ "value": m, "label": m, "start": start, "end": end });
            start = end + 1;
            member
        })
        .collect();
    json!({ "field": field, "visible": true, "members": members })
}

fn sales_by_region() -> Value {
    let rows = [
        ("Central", 501_240.25),
        ("East", 678_781.5),
        ("South", 391_721.75),
        ("West", 725_458.0),
    ];
    let items: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(i, (region, sales))| {
            json!({ "datum": { "region": region, "sales": sales, "__rfm_row": i }, "bounds": null })
        })
        .collect();
    // The table's average, minimum and maximum of sales, drawn once (the chart has one pane).
    let average = json!({ "datum": { "__rfm_ref_line_0_0": 574_300.375 }, "bounds": null });
    let band = json!({
        "datum": { "__rfm_ref_band_0_0": 391_721.75, "__rfm_ref_band_0_1": 725_458.0 },
        "bounds": null,
    });
    json!({
        "id": "sales-by-region",
        "status": "rendered",
        "error": null,
        "warnings": [],
        "zone": "sales-by-region",
        "layers": [
            { "name": "rfm_layer_0_2_marks", "markType": "rect", "items": items },
            { "name": "rfm_layer_0_2_label_marks", "markType": "text", "items": items },
            { "name": "rfm_ref_band_0_0_marks", "markType": "rect", "items": [band.clone()] },
            { "name": "rfm_ref_band_0_0_from_marks", "markType": "rule", "items": [band.clone()] },
            { "name": "rfm_ref_band_0_0_to_marks", "markType": "rule", "items": [band] },
            { "name": "rfm_ref_line_0_1_marks", "markType": "rule", "items": [average] },
        ],
        "grammar": {
            "rows": [shelf("region", "discrete", "dimension")],
            "columns": [shelf("sales", "continuous", "measure")],
            "layers": [{ "mark": "bar", "measure": null, "stack": "on", "encodings": [] }],
            "panes": [{
                "row": 0,
                "column": 0,
                "x": binding("x", "sales", "continuous"),
                "y": binding("y", "region", "discrete"),
                "marks": [{
                    "layer": 0,
                    "mark": "bar",
                    "secondary": false,
                    "encodings": [
                        binding("x", "sales", "continuous"),
                        binding("y", "region", "discrete"),
                    ],
                }],
            }],
            "references": [
                {
                    "kind": "line",
                    "axis": "sales",
                    "scope": "table",
                    "values": [{ "field": "sales", "value": null, "aggregate": "average" }],
                    "mark": "rfm_ref_line_0",
                    "stroke": { "color": "#555555", "opacity": 1, "width": 2, "pattern": "dotted" },
                    "fill": null,
                },
                {
                    "kind": "band",
                    "axis": "sales",
                    "scope": "table",
                    "values": [
                        { "field": "sales", "value": null, "aggregate": "minimum" },
                        { "field": "sales", "value": null, "aggregate": "maximum" },
                    ],
                    "mark": "rfm_ref_band_0",
                    "stroke": { "color": "#898989", "opacity": 1, "width": 1, "pattern": "dashed" },
                    "fill": { "color": "#e6e6e6", "opacity": 1 },
                },
            ],
            "selectBy": [],
            "headers": { "rows": [], "columns": [] },
        },
        "scales": [
            { "name": "x", "type": "linear", "domain": [0, 800_000] },
            { "name": "y", "type": "band", "domain": ["Central", "East", "South", "West"] },
        ],
        "axes": [
            { "scale": "x", "title": "Sales", "labels": ["0", "200K", "400K", "600K", "800K"] },
            { "scale": "y", "title": null, "labels": ["Central", "East", "South", "West"] },
        ],
    })
}

/// The line chart as the browser draws it: one scenegraph mark per series, dates as instants.
fn monthly_sales(input: &AppInput) -> Value {
    let fixture = input.fixture("monthly-sales").expect("fixture");
    let items: Vec<Value> = fixture
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let month = format!("{}.000Z", row[1].as_str().expect("month"));
            json!({
                "datum": { "sales": row[0], "orderDateMonth": month, "segment": row[2], "__rfm_row": i },
                "bounds": null,
            })
        })
        .collect();
    let color = binding("color", "segment", "discrete");
    let style = |bold: bool, color: &str| {
        json!({ "bold": bold.then_some(true), "italic": null, "underline": null, "fontFamily": null,
            "fontSize": null, "color": color, "align": null })
    };
    let (base, label, value) = (
        style(false, "#333333"),
        style(false, "#787878"),
        style(true, "#333333"),
    );
    json!({
        "id": "monthly-sales",
        "status": "rendered",
        "error": null,
        "warnings": [],
        "zone": "monthly-sales",
        "layers": [
            { "name": "rfm_layer_0_5_marks", "markType": "line", "items": items[..6] },
            { "name": "rfm_layer_0_5_marks", "markType": "line", "items": items[6..] },
        ],
        "grammar": {
            "rows": [shelf("sales", "continuous", "measure")],
            "columns": [shelf("orderDateMonth", "continuous", "dimension")],
            "layers": [{
                "mark": "line",
                "measure": null,
                "stack": "off",
                "encodings": [color],
                "tooltip": [
                    { "field": "segment" }, "\n", "Month: ", { "field": "orderDateMonth" },
                    "\n", "Sales: ", { "field": "sales" },
                ],
                "tooltipStyles": [
                    style(true, "#1f3a5f"), base, label.clone(), base, base, label, value,
                ],
            }],
            "panes": [{
                "row": 0,
                "column": 0,
                "x": binding("x", "orderDateMonth", "continuous"),
                "y": binding("y", "sales", "continuous"),
                "marks": [{
                    "layer": 0,
                    "mark": "line",
                    "secondary": false,
                    "encodings": [
                        binding("x", "orderDateMonth", "continuous"),
                        binding("y", "sales", "continuous"),
                        color,
                    ],
                }],
            }],
            "references": [],
            "selectBy": [],
            "headers": { "rows": [], "columns": [] },
        },
    })
}

/// What a faithful render of the golden app (without its placeholder) reports.
fn faithful(input: &AppInput) -> Render {
    let zones = [
        ("image-4", zone(rect(0.0, 0.0, 100.0, 84.0), "")),
        (
            "text-5",
            zone(
                rect(100.0, 0.0, 900.0, 84.0),
                "Orders overview\nSales and profit by region, segment and month. All figures are invented.",
            ),
        ),
        ("totals", zone(rect(0.0, 84.0, 340.0, 140.0), "Sales $2.3M")),
        ("sales-by-region", zone(rect(0.0, 224.0, 340.0, 476.0), "")),
        ("monthly-sales", zone(rect(340.0, 84.0, 500.0, 616.0), "")),
        (
            "legend-12",
            zone(rect(840.0, 84.0, 160.0, 210.0), "Segment"),
        ),
    ];
    let legend = segment_legend();
    Render {
        failure: None,
        sheets: [
            ("Totals", LibraryLayer::Composite),
            ("Sales by Region", LibraryLayer::Grammar),
            ("Monthly Sales", LibraryLayer::Grammar),
            ("Segment Summary", LibraryLayer::Grammar),
        ]
        .iter()
        .map(|(sheet, layer)| SheetLayer {
            sheet: (*sheet).to_owned(),
            component: String::new(),
            layer: *layer,
            composite: None,
            grammar: false,
        })
        .collect(),
        dashboards: vec![
            DashboardRender {
                dashboard: "Overview".to_owned(),
                dom_id: "overview".to_owned(),
                failure: None,
                settled: true,
                pending: Vec::new(),
                snapshot: json!({
                    "version": 3,
                    "charts": [sales_by_region(), monthly_sales(input)],
                    "components": [
                        { "kind": "kpi", "id": "totals", "zone": "totals", "content": {} },
                        { "kind": "color-legend", "id": "legend-12", "zone": "legend-12", "content": { "entries": legend } },
                        { "kind": "text", "id": "text-5", "zone": "text-5", "content": {} },
                        { "kind": "image", "id": "image-4", "zone": "image-4", "content": {} },
                    ],
                }),
                zones: zones
                    .into_iter()
                    .map(|(id, zone)| (id.to_owned(), zone))
                    .collect(),
                console: Vec::new(),
                ..DashboardRender::default()
            },
            details(),
            monthly_sales_tab(input),
        ],
    }
}

/// The legend of the segments, as the probe reads it.
fn segment_legend() -> Vec<Value> {
    ["Consumer", "Corporate", "Home Office"]
        .iter()
        .map(|v| json!({ "value": v, "label": v }))
        .collect()
}

/// The tab of Monthly Sales: the view with its title, and its colour legend docked on the right.
fn monthly_sales_tab(input: &AppInput) -> DashboardRender {
    let mut chart = monthly_sales(input);
    chart["title"] = json!({ "text": "Monthly Sales", "runs": [{ "text": "Monthly Sales", "bold": false,
        "italic": false, "underline": false, "fontFamily": null, "fontSize": null, "color": null }] });
    let zones = [
        ("monthly-sales", zone(rect(0.0, 0.0, 835.0, 673.0), "")),
        ("legend-4", zone(rect(835.0, 0.0, 165.0, 86.0), "Segment")),
    ];
    DashboardRender {
        dashboard: "Monthly Sales".to_owned(),
        dom_id: "monthly-sales-tab".to_owned(),
        failure: None,
        settled: true,
        pending: Vec::new(),
        snapshot: json!({
            "version": 3,
            "charts": [chart],
            "components": [
                { "kind": "color-legend", "id": "legend-4", "zone": "legend-4", "content": { "entries": segment_legend() } },
            ],
        }),
        zones: zones
            .into_iter()
            .map(|(id, zone)| (id.to_owned(), zone))
            .collect(),
        console: Vec::new(),
        ..DashboardRender::default()
    }
}

/// The zones of a worksheet tab as Tableau's evidence numbers and names them: its own ids (the
/// page's plus ten, so that a test pairing them by id would fail), its kinds and the planned
/// rectangles.
fn tab_zones(page: &DashboardModule) -> Vec<Value> {
    page.plan
        .as_ref()
        .unwrap()
        .zones
        .iter()
        .filter_map(|z| {
            let kind = match z.kind {
                rfm_ir::layout::ZoneKind::TiledContainer => "layout-basic",
                rfm_ir::layout::ZoneKind::Worksheet => "viz",
                rfm_ir::layout::ZoneKind::VerticalContainer => "layout-flow",
                rfm_ir::layout::ZoneKind::ColorLegend => "color",
                _ => return None,
            };
            let r = &z.outer;
            Some(json!({ "id": z.zone_id? + 10, "kind": kind,
                         "rect": { "x": r.x, "y": r.y, "width": r.width, "height": r.height } }))
        })
        .collect()
}

/// An evidence capture of `sheets`.
fn evidence_capture(sheets: Vec<Value>) -> EvidenceCapture {
    serde_json::from_value(json!({
        "schemaVersion": 2,
        "viewUrl": "https://tableau.example/views/Orders/Overview",
        "provenance": { "capturedAt": "", "browser": { "name": "", "version": "", "userAgent": "" },
                        "harnessVersion": "", "embeddingApi": "" },
        "viewport": { "width": 1000, "height": 800 },
        "fonts": { "status": "captured", "value": [] },
        "scenarios": [{ "id": "default", "sheets": sheets, "totalMs": 0 }],
        "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
    }))
    .expect("evidence capture")
}

/// Tableau's view of the golden's worksheet tab, as G4b reads it: its zones only (none when the
/// test took the tab out).
fn tab_view(input: &AppInput) -> TableauView {
    let Some(tab) = input
        .dashboards
        .iter()
        .find(|d| d.dom_id == "monthly-sales-tab")
    else {
        return TableauView::absent();
    };
    view(evidence_capture(vec![json!({
        "name": tab.name,
        "sheetType": "worksheet",
        "zones": tab_zones(tab),
    })]))
}

#[test]
fn a_worksheet_tab_is_planned_at_the_window_tableau_drew_it_in() {
    let rect = |height: f64| json!({ "x": 0.0, "y": 0.0, "width": 1600.0, "height": height });
    let mut capture = evidence_capture(vec![
        json!({ "name": "Tall", "sheetType": "worksheet", "bounds": rect(4523.0) }),
        json!({ "name": "Board", "sheetType": "dashboard", "bounds": rect(900.0) }),
        json!({ "name": "Pointed", "sheetType": "worksheet", "bounds": rect(700.0),
                "storyPoint": { "story": "Story", "index": 0, "caption": "One" } }),
        // A story point that was also read at its own address: the tab is compared with that.
        json!({ "name": "Both", "sheetType": "worksheet", "bounds": rect(700.0),
                "storyPoint": { "story": "Story", "index": 1, "caption": "Two" } }),
        json!({ "name": "Both", "sheetType": "worksheet", "view": "both", "bounds": rect(650.0) }),
        json!({ "name": "Unbounded", "sheetType": "worksheet" }),
        json!({ "name": "Unbounded", "sheetType": "worksheet", "view": "bounded",
                "bounds": rect(600.0) }),
        json!({ "name": "Own", "sheetType": "worksheet", "view": "own",
                "bounds": { "x": 11.0, "y": 9.0, "width": 1599.6, "height": 1072.6 },
                "zones": [{ "id": 1, "kind": "viz", "rect": rect(700.0) }] }),
        // Two sheets of one name: the gates compare the tab with the first.
        json!({ "name": "Tall", "sheetType": "worksheet", "view": "tall", "bounds": rect(800.0) }),
        json!({ "name": "Failed", "sheetType": "worksheet", "view": "failed", "bounds": rect(650.0),
                "failure": { "reason": "timeout", "message": "no response" } }),
        json!({ "name": "Failed", "sheetType": "worksheet", "view": "again", "bounds": rect(600.0) }),
        json!({ "name": "Thin", "sheetType": "worksheet",
                "bounds": { "x": 0.0, "y": 0.0, "width": 0.49, "height": 1073.0 } }),
        json!({ "name": "Short", "sheetType": "worksheet", "bounds": rect(-1.0) }),
        json!({ "name": "DefaultSize", "sheetType": "worksheet", "view": "default-size",
                "bounds": { "x": 0.0, "y": 0.0, "width": 1000.2, "height": 800.2 } }),
        // The gates find a sheet by its exact name.
        json!({ "name": "own", "sheetType": "worksheet", "view": "lower", "bounds": rect(500.0) }),
    ]);
    let mut later = evidence_capture(vec![
        json!({ "name": "Later", "sheetType": "worksheet", "bounds": rect(600.0) }),
    ])
    .scenarios
    .remove(0);
    later.id = "later".into();
    capture.scenarios.push(later);
    let sizes = view(capture.clone()).tab_sizes();
    let sizes: Vec<_> = sizes
        .iter()
        .map(|(name, size)| (name.as_str(), size.width, size.height))
        .collect();
    assert_eq!(
        sizes,
        [
            ("Both", 1600, 650),
            ("DefaultSize", 1000, 800),
            ("Own", 1600, 1073),
            ("Tall", 1600, 4523),
            ("own", 1600, 500),
        ]
    );
    capture.scenarios[0].failure = capture.scenarios[0]
        .sheets
        .iter()
        .find_map(|sheet| sheet.failure.clone());
    assert!(view(capture).tab_sizes().is_empty());
    assert!(TableauView::absent().tab_sizes().is_empty());
}

/// The text table of Measure Values: one text mark per segment and measure, the measures as the
/// columns' band axis, titled by their names.
fn segment_summary() -> Value {
    let rows = [
        ("Consumer", "Sales", 1_161_401.25),
        ("Consumer", "Profit", 134_119.25),
        ("Corporate", "Sales", 706_146.5),
        ("Corporate", "Profit", 91_979.0),
        ("Home Office", "Sales", 429_653.75),
        ("Home Office", "Profit", 60_299.0),
    ];
    let items: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(i, (segment, measure, value))| {
            json!({
                "datum": { "segment": segment, MEASURE_NAMES: measure, MEASURE_VALUES: value, "__rfm_row": i },
                "bounds": null,
            })
        })
        .collect();
    let label = binding("label", MEASURE_VALUES, "continuous");
    let run = json!({ "text": "Segment Summary", "bold": false, "italic": false, "underline": false,
                      "fontFamily": null, "fontSize": null, "color": null });
    json!({
        "id": "segment-summary",
        "status": "rendered",
        "error": null,
        "warnings": [],
        "zone": "segment-summary",
        "title": { "text": "Segment Summary", "runs": [run] },
        "layers": [{ "name": "rfm_layer_0_7_marks", "markType": "text", "items": items }],
        "grammar": {
            "rows": [shelf("segment", "discrete", "dimension")],
            "columns": [shelf(MEASURE_NAMES, "discrete", "dimension")],
            "layers": [{
                "mark": "text",
                "measure": null,
                "stack": "off",
                "encodings": [label],
                "label": [{ "field": MEASURE_VALUES }],
            }],
            "panes": [{
                "row": 0,
                "column": 0,
                "x": binding("x", MEASURE_NAMES, "discrete"),
                "y": binding("y", "segment", "discrete"),
                "marks": [{
                    "layer": 0,
                    "mark": "text",
                    "secondary": false,
                    "encodings": [
                        binding("x", MEASURE_NAMES, "discrete"),
                        binding("y", "segment", "discrete"),
                        label,
                    ],
                }],
            }],
            "references": [],
            "selectBy": [],
            "headers": { "rows": [], "columns": [] },
        },
        "scales": [
            { "name": "x", "type": "band", "domain": ["Sales", "Profit"] },
            { "name": "y", "type": "band", "domain": ["Consumer", "Corporate", "Home Office"] },
        ],
        "axes": [
            { "scale": "x", "title": null, "labels": ["Sales", "Profit"] },
            { "scale": "y", "title": null, "labels": ["Consumer", "Corporate", "Home Office"] },
        ],
    })
}

/// The second dashboard: a navigation button, a show/hide button whose notes open hidden, and a
/// text table of Measure Values.
fn details() -> DashboardRender {
    let zones = [
        (
            "text-2",
            zone(
                rect(0.0, 0.0, 600.0, 400.0),
                "About these figures\nAs of 2/19/2026",
            ),
        ),
        (
            "button-3",
            zone(rect(12.0, 344.0, 180.0, 40.0), "Back to the overview"),
        ),
        (
            "button-4",
            zone(rect(468.0, 8.0, 120.0, 40.0), "Show notes"),
        ),
        (
            "segment-summary",
            zone(rect(216.0, 200.0, 360.0, 136.0), ""),
        ),
    ];
    DashboardRender {
        dashboard: "Details".to_owned(),
        dom_id: "details".to_owned(),
        failure: None,
        settled: true,
        pending: Vec::new(),
        snapshot: json!({
            "version": 4,
            "charts": [segment_summary()],
            "components": [
                { "kind": "text", "id": "text-2", "zone": "text-2", "content": {} },
                { "kind": "button", "id": "button-3", "zone": "button-3", "content": { "action": "navigate", "target": "overview", "shown": null } },
                { "kind": "button", "id": "button-4", "zone": "button-4", "content": { "action": "toggle", "target": null, "shown": false } },
            ],
        }),
        zones: zones
            .into_iter()
            .map(|(id, zone)| (id.to_owned(), zone))
            .collect(),
        console: Vec::new(),
        ..DashboardRender::default()
    }
}

fn setup() -> (AppInput, OracleCapture, Render) {
    let mut input = input();
    let mut capture = capture();
    without_placeholder(&mut input, &mut capture);
    let render = faithful(&input);
    (input, capture, render)
}

fn issues(report: &G4bReport) -> Vec<(String, G4bIssueKind)> {
    report
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter())
        .flat_map(|z| z.issues.iter().map(|i| (z.zone.clone(), i.kind)))
        .collect()
}

#[test]
fn g4b_passes_a_faithful_render() {
    let (input, capture, render) = setup();
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    let counts = &report.dashboards[0].counts;
    assert_eq!((counts.drawn, counts.compared, counts.passing), (6, 6, 6));
    assert_eq!(counts.undrawn_objects, 6, "the layout containers");
    let counts = &report.dashboards[1].counts;
    assert_eq!(
        (counts.drawn, counts.compared, counts.passing, counts.hidden),
        (4, 4, 4, 1)
    );
    assert_eq!(
        counts.undrawn_objects, 2,
        "the layout and the hidden container"
    );
    let tab = &report.dashboards[2];
    assert_eq!(tab.dashboard, "Monthly Sales");
    let counts = &tab.counts;
    assert_eq!((counts.drawn, counts.compared, counts.passing), (2, 2, 2));
    assert_eq!(
        counts.undrawn_objects, 2,
        "the page and the column of cards"
    );
}

#[test]
fn planless_pages_and_sheets_are_not_evaluable_in_g4() {
    let (mut input, capture, render, tableau) = evidence_setup();
    input.dashboards.truncate(1);
    let page = &mut input.dashboards[0];
    page.page = Some(page.page_spec().unwrap());
    page.plan = None;
    for sheet in &mut input.sheets {
        sheet.plan = None;
    }
    input.check_pages().unwrap();
    let view = view(tableau);
    let a = g4a(&input, Some(&capture), &render);
    let b = g4b(&input, Some(&capture), &view, &render);
    let c = g4c(&input, &render, &view);
    for (outcome, why) in [
        (a.outcome, a.not_evaluable),
        (b.outcome, b.not_evaluable),
        (c.outcome, c.not_evaluable),
    ] {
        assert_eq!(outcome, GateOutcome::NotEvaluable);
        assert_eq!(why.unwrap().reason, AppNotEvaluableReason::NoLayoutPlan);
    }
    assert!(
        a.worksheets
            .iter()
            .all(|w| w.outcome == GateOutcome::NotEvaluable)
    );
    assert!(a.worksheets.iter().any(|w| {
        w.not_evaluable
            .as_ref()
            .is_some_and(|why| why.reason == AppNotEvaluableReason::NoLayoutPlan)
    }));
    assert_eq!(b.dashboards[0].counts.passing, 0);
    assert!(c.dashboards[0].zones.is_empty());
}

#[test]
fn planless_page_without_a_capture_reports_no_reference() {
    let (mut input, _, render, tableau) = evidence_setup();
    input.dashboards.truncate(1);
    let page = &mut input.dashboards[0];
    page.page = Some(page.page_spec().unwrap());
    page.plan = None;
    let report = g4b(&input, None, &view(tableau), &render);
    assert_eq!(
        report.dashboards[0].not_evaluable.as_ref().unwrap().reason,
        AppNotEvaluableReason::NoReference
    );
}

#[test]
fn g4b_prefers_a_later_zones_evidence_gap_to_a_missing_plan() {
    let (mut input, capture, render) = line_chart_not_captured();
    input
        .sheets
        .iter_mut()
        .find(|sheet| sheet.name == "Sales by Region")
        .unwrap()
        .plan = None;
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    let dashboard = &report.dashboards[0];
    assert_eq!(dashboard.outcome, GateOutcome::NotEvaluable);
    let reasons: Vec<_> = dashboard
        .zones
        .iter()
        .filter_map(|zone| zone.unchecked.first().map(|why| why.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            AppNotEvaluableReason::NoLayoutPlan,
            AppNotEvaluableReason::DataNotCaptured,
        ]
    );
    assert_eq!(
        dashboard.not_evaluable.as_ref().unwrap().reason,
        AppNotEvaluableReason::DataNotCaptured
    );
}

#[test]
fn g4c_names_the_missing_plan_only_for_a_tab_with_evidence() {
    let (mut input, _, render, mut tableau) = evidence_setup();
    let index = input
        .dashboards
        .iter()
        .position(|page| tabs::is_tab(page) == Ok(true))
        .unwrap();
    let page = &mut input.dashboards[index];
    page.page = Some(page.page_spec().unwrap());
    page.plan = None;
    let name = page.name.clone();

    let report = g4c(&input, &render, &view(tableau.clone()));
    let why = report.dashboards[index].not_evaluable.as_ref().unwrap();
    assert_eq!(why.reason, AppNotEvaluableReason::NoLayoutPlan, "{why:?}");
    assert!(why.message.contains("has no layout plan"));

    tableau.scenarios[0]
        .sheets
        .retain(|sheet| sheet.name != name);
    let report = g4c(&input, &render, &view(tableau));
    let why = report.dashboards[index].not_evaluable.as_ref().unwrap();
    assert_eq!(why.reason, AppNotEvaluableReason::EvidenceMissing);
    assert!(why.message.contains("does not show the worksheet"));
}

#[test]
fn planned_dashboard_reports_planless_sheet_checks_and_tooltips() {
    let (mut input, capture, render, tableau) = evidence_setup();
    input.dashboards.truncate(1);
    for sheet in &mut input.sheets {
        sheet.plan = None;
    }
    let view = view(tableau);
    let b = g4b(&input, Some(&capture), &view, &render);
    assert!(b.dashboards[0].zones.iter().any(|zone| {
        zone.zone == "sales-by-region"
            && zone.unchecked.iter().any(|why| {
                why.check == G4bIssueKind::Headers
                    && why.reason == AppNotEvaluableReason::NoLayoutPlan
            })
    }));

    let c = g4c(&input, &render, &view);
    let zone = g4c_zone(&c, "sales-by-region");
    for kind in [
        EvidenceCheckKind::Axes,
        EvidenceCheckKind::Tooltips,
        EvidenceCheckKind::MarkColours,
        EvidenceCheckKind::GuideColours,
        EvidenceCheckKind::MarkGeometry,
    ] {
        let check = zone
            .checks
            .iter()
            .find(|check| check.check == kind)
            .unwrap();
        assert_eq!(check.outcome, GateOutcome::NotEvaluable, "{kind:?}");
        assert_eq!(
            check.not_evaluable.as_ref().unwrap().reason,
            AppNotEvaluableReason::NoLayoutPlan,
            "{kind:?}"
        );
        let count = c
            .evidence
            .checks
            .iter()
            .find(|count| count.check == kind)
            .unwrap();
        assert_eq!((count.pass, count.fail, count.not_evaluable), (0, 0, 3));
    }
    for (zone, worksheet) in [("sales-by-region", "Sales by Region"), ("totals", "Totals")] {
        let line = c
            .tooltips
            .iter()
            .find(|line| line.zone == zone)
            .unwrap_or_else(|| panic!("missing tooltip line for {zone}"));
        assert_eq!(line.worksheet, worksheet);
        assert_eq!(line.status, TooltipStatus::NotEvaluated);
        assert_eq!(serde_json::to_value(line.reason).unwrap(), "noLayoutPlan");
    }
    assert_eq!(c.tooltips.len(), 3);
    let tally = c.evidence.tooltips.unwrap();
    assert_eq!((tally.not_evaluated, tally.marks_compared), (3, 0));
}

#[test]
fn a_failed_render_is_reported_even_when_a_plan_is_missing() {
    let (mut input, capture, mut render, tableau) = evidence_setup();
    input.dashboards.truncate(2);
    let page = &mut input.dashboards[0];
    page.page = Some(page.page_spec().unwrap());
    page.plan = None;
    for sheet in &mut input.sheets {
        sheet.plan = None;
    }
    let view = view(tableau);
    let app_failed = Render {
        failure: Some("the browser failed to start".to_owned()),
        ..Render::default()
    };
    let a = g4a(&input, Some(&capture), &app_failed);
    let b = g4b(&input, Some(&capture), &view, &app_failed);
    let c = g4c(&input, &app_failed, &view);

    render.dashboards[0].failure = Some("the page did not open".to_owned());
    let page_b = g4b(&input, Some(&capture), &view, &render);
    let page_c = g4c(&input, &render, &view);

    use AppNotEvaluableReason::NoRender;
    let why = |reason: Option<&AppNotEvaluable>| {
        let reason = reason.expect("a render failure makes the result not evaluable");
        (reason.reason, reason.message.clone())
    };
    let app = (NoRender, "the browser failed to start".to_owned());
    let page = (NoRender, "the page did not open".to_owned());
    assert_eq!(
        [
            ("G4a app", why(a.not_evaluable.as_ref())),
            ("G4b app", why(b.not_evaluable.as_ref())),
            ("G4c app", why(c.not_evaluable.as_ref())),
            ("G4b page", why(page_b.dashboards[0].not_evaluable.as_ref())),
            ("G4c page", why(page_c.dashboards[0].not_evaluable.as_ref())),
        ],
        [
            ("G4a app", app.clone()),
            ("G4b app", app.clone()),
            ("G4c app", app),
            ("G4b page", page.clone()),
            ("G4c page", page),
        ]
    );

    render.dashboards[0].failure = None;
    render.dashboards[1].failure = Some("the second page did not open".to_owned());
    let b = g4b(&input, Some(&capture), &view, &render);
    let c = g4c(&input, &render, &view);
    for (report, first) in [
        (b.not_evaluable, b.dashboards[0].not_evaluable.as_ref()),
        (c.not_evaluable, c.dashboards[0].not_evaluable.as_ref()),
    ] {
        assert_eq!(why(first).0, AppNotEvaluableReason::NoLayoutPlan);
        assert_eq!(
            why(report.as_ref()),
            (NoRender, "the second page did not open".to_owned())
        );
    }
}

#[test]
fn g4b_compares_a_worksheet_tab_with_the_published_worksheets_zones() {
    let (input, capture, mut render) = setup();
    render.dashboards[2]
        .zones
        .get_mut("legend-4")
        .expect("zone")
        .rect
        .y += 3.0;
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        issues(&report),
        vec![("legend-4".to_owned(), G4bIssueKind::Rectangle)]
    );
    assert_eq!(report.dashboards[2].zones[0].zone_id, Some(4));

    // The oracle capture holds no worksheet's objects: without Tableau's view of the worksheet, its
    // tab is not judged, and the dashboards still are.
    let report = g4b(&input, Some(&capture), &TableauView::absent(), &render);
    assert_eq!(report.outcome, GateOutcome::NotEvaluable);
    let tab = &report.dashboards[2];
    let why = tab.not_evaluable.as_ref().expect("not evaluable");
    assert_eq!(why.reason, AppNotEvaluableReason::NoReference);
    assert!(why.message.contains("worksheet"), "{}", why.message);
    assert_eq!(report.dashboards[0].outcome, GateOutcome::Pass);
}

#[test]
fn g4b_expects_a_title_only_where_the_zone_shows_one() {
    // Overview hides Monthly Sales' title, and its tab shows it.
    let (input, capture, mut render) = setup();
    let title = render.dashboards[2].snapshot["charts"][0]["title"].take();
    chart(&mut render, "monthly-sales")["title"] = title;
    let issues = title_issues(&input, &capture, &render);
    assert_eq!(issues.len(), 2, "{issues:#?}");
}

#[test]
fn a_page_read_before_it_settled_is_not_judged_and_names_what_was_pending() {
    let (input, capture, mut render) = setup();
    let overview = &mut render.dashboards[0];
    overview.settled = false;
    overview.snapshot["charts"][0]["status"] = json!("pending");
    // A legend whose entries were read before its query answered would otherwise fail.
    overview.snapshot["components"][1]["content"]["entries"] = json!([]);
    let pending = overview.snapshot["charts"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    let dashboard = &report.dashboards[0];
    assert_eq!(dashboard.outcome, GateOutcome::NotEvaluable);
    assert!(dashboard.zones.is_empty());
    let why = dashboard.not_evaluable.as_ref().expect("why");
    assert!(why.message.contains(&pending), "{}", why.message);
    assert_eq!(report.dashboards[1].outcome, GateOutcome::Pass);
}

#[test]
fn an_unsettled_page_names_the_queries_it_waited_for_and_its_retries() {
    let (input, capture, mut render) = setup();
    let overview = &mut render.dashboards[0];
    overview.settled = false;
    overview.pending = vec!["q-late".to_owned()];
    overview.retried = vec!["timeout: Runtime.evaluate".to_owned()];
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    let why = report.dashboards[0].not_evaluable.as_ref().expect("why");
    assert!(why.message.contains("q-late"), "{}", why.message);
    assert!(
        why.message
            .contains("1 time(s) first: timeout: Runtime.evaluate"),
        "{}",
        why.message
    );
}

fn button<'a>(render: &'a mut Render, id: &str) -> &'a mut Value {
    render.dashboards[1].snapshot["components"]
        .as_array_mut()
        .expect("components")
        .iter_mut()
        .find(|c| c["id"] == id)
        .expect("button")
}

#[test]
fn g4b_names_a_button_that_goes_elsewhere_or_is_not_drawn() {
    let (input, capture, mut render) = setup();
    button(&mut render, "button-3")["content"]["target"] = json!("details");
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        issues(&report),
        vec![("button-3".to_owned(), G4bIssueKind::Button)]
    );
    let message = &report.dashboards[1].zones[0].issues[0].message;
    assert!(
        message.contains("#details") && message.contains("\"Overview\""),
        "{message}"
    );

    let (input, capture, mut render) = setup();
    button(&mut render, "button-3")["kind"] = json!("text");
    assert_eq!(
        issues(&g4b(&input, Some(&capture), &tab_view(&input), &render)),
        vec![("button-3".to_owned(), G4bIssueKind::Button)]
    );
}

#[test]
fn g4b_names_a_show_hide_button_that_opens_in_the_wrong_state() {
    let (input, capture, mut render) = setup();
    button(&mut render, "button-4")["content"]["shown"] = json!(true);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        issues(&report),
        vec![("button-4".to_owned(), G4bIssueKind::Button)]
    );
}

#[test]
fn g4b_names_a_hidden_zone_that_is_drawn_or_that_tableau_shows() {
    let (input, mut capture, mut render) = setup();
    render.dashboards[1].zones.insert(
        "text-6".to_owned(),
        zone(
            rect(120.0, 80.0, 360.0, 240.0),
            "Every figure in this workbook is invented.",
        ),
    );
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        issues(&report),
        vec![("text-6".to_owned(), G4bIssueKind::Visibility)]
    );

    render.dashboards[1].zones.remove("text-6");
    for object in &mut capture.scenarios[0].sheets[1].objects {
        if object.id == 6 {
            object.visible = true;
        }
    }
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(
        issues(&report),
        vec![("text-6".to_owned(), G4bIssueKind::Visibility)]
    );
    let message = &report.dashboards[1].zones[0].issues[0].message;
    assert!(message.contains("notesShown"), "{message}");
}

#[test]
fn g4b_names_a_zone_three_pixels_off() {
    let (input, capture, mut render) = setup();
    render.dashboards[0]
        .zones
        .get_mut("monthly-sales")
        .expect("zone")
        .rect
        .x += 3.0;
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        issues(&report),
        vec![("monthly-sales".to_owned(), G4bIssueKind::Rectangle)]
    );
    let message = &report.dashboards[0].zones[0].issues[0].message;
    assert!(message.contains("left +3.0 px"), "{message}");
}

#[test]
fn g4b_tolerates_two_pixels() {
    let (input, capture, mut render) = setup();
    render.dashboards[0]
        .zones
        .get_mut("monthly-sales")
        .expect("zone")
        .rect
        .width -= 2.0;
    assert_eq!(
        g4b(&input, Some(&capture), &tab_view(&input), &render).outcome,
        GateOutcome::Pass
    );
}

#[test]
fn g4b_checks_legend_entries_text_and_console() {
    let (input, capture, mut render) = setup();
    let dashboard = &mut render.dashboards[0];
    dashboard.snapshot["components"][1]["content"]["entries"]
        .as_array_mut()
        .expect("entries")
        .pop();
    dashboard.zones.get_mut("text-5").expect("zone").text = "Orders overview".to_owned();
    dashboard.console.push("error: boom".to_owned());
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        issues(&report),
        vec![
            ("text-5".to_owned(), G4bIssueKind::Text),
            ("legend-12".to_owned(), G4bIssueKind::LegendEntries),
        ]
    );
    assert_eq!(report.dashboards[0].console, vec!["error: boom".to_owned()]);
}

#[test]
fn g4b_judges_the_text_around_a_parameter_value_and_not_its_format() {
    fn text(render: &mut Render) -> &mut String {
        let details = render
            .dashboards
            .iter_mut()
            .find(|d| d.dom_id == "details")
            .expect("details");
        &mut details.zones.get_mut("text-2").expect("zone").text
    }
    let (input, capture, mut render) = setup();
    // The input's text is the value as the workbook writes it (ISO); the app draws its own label.
    *text(&mut render) = "About these figures\nAs of February 19, 2026".to_owned();
    assert_eq!(
        issues(&g4b(&input, Some(&capture), &tab_view(&input), &render)),
        vec![]
    );
    // The text around the value is judged, and so is its place: before, after or absent fails.
    for wrong in ["As at 2/19/2026", "2/19/2026 As of", "As of"] {
        *text(&mut render) = format!("About these figures\n{wrong}");
        assert_eq!(
            issues(&g4b(&input, Some(&capture), &tab_view(&input), &render)),
            vec![("text-2".to_owned(), G4bIssueKind::Text)],
            "{wrong}"
        );
    }
}

/// The golden app without its worksheet tab, whose legend shows the same scale as Overview's: for
/// the tests that change the scale and judge one legend.
fn without_tab(input: &mut AppInput, render: &mut Render) {
    input.dashboards.retain(|d| d.dom_id != "monthly-sales-tab");
    render
        .dashboards
        .retain(|d| d.dom_id != "monthly-sales-tab");
}

/// The legend's entries drawn in `colors`, in entry order.
fn legend_colors(render: &mut Render, colors: &[&str]) {
    let entries = render.dashboards[0].snapshot["components"][1]["content"]["entries"]
        .as_array_mut()
        .expect("entries");
    for (entry, color) in entries.iter_mut().zip(colors) {
        entry["color"] = json!(color);
    }
}

#[test]
fn g4b_checks_legend_colors_against_the_workbook_assignments_and_palette() {
    let (mut input, capture, mut render) = setup();
    without_tab(&mut input, &mut render);
    let scale = &mut input.scales[0];
    scale.palette = vec!["#111111".to_owned(), "#222222".to_owned()];
    scale.assign = [("Corporate".to_owned(), "#ff0000".to_owned())].into();
    legend_colors(&mut render, &["#111111", "#FF0000", "#222222"]);
    assert_eq!(
        g4b(&input, Some(&capture), &tab_view(&input), &render).outcome,
        GateOutcome::Pass
    );
    // The palette's colors go to the unassigned members in order: the third entry takes the second.
    legend_colors(&mut render, &["#111111", "#ff0000", "#111111"]);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(
        issues(&report),
        [("legend-12".to_owned(), G4bIssueKind::LegendEntries)]
    );
    let message = &report.dashboards[0].zones[0].issues[0].message;
    assert!(
        message.contains("Home Office") && message.contains("#222222"),
        "{message}"
    );
}

/// The golden legend's scale as a diverging ramp on sales from -10 to 30 around 0, and the legend
/// drawn with `stops`.
fn ramp_legend(stops: Value) -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = setup();
    without_tab(&mut input, &mut render);
    let scale = &mut input.scales[0];
    scale.field = "sales".to_owned();
    scale.ramp = Some(rfm_ir::app::Ramp {
        diverging: true,
        colors: vec!["#ff0000".into(), "#ffffff".into(), "#0000ff".into()],
        min: Some(-10.0),
        max: Some(30.0),
        center: None,
        full_range: false,
        steps: None,
    });
    let legend = &mut render.dashboards[0].snapshot["components"][1]["content"];
    legend["entries"] = json!([]);
    legend["ramp"] = if stops.is_null() {
        Value::Null
    } else {
        json!({ "min": -10.0, "max": 30.0, "minLabel": "-10", "maxLabel": "30", "stops": stops })
    };
    (input, capture, render)
}

fn ramp_issues(stops: Value) -> Vec<String> {
    let (input, capture, render) = ramp_legend(stops);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    report
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter())
        .flat_map(|z| z.issues.iter())
        .map(|i| {
            assert_eq!(i.kind, G4bIssueKind::LegendRamp, "{}", i.message);
            i.message.clone()
        })
        .collect()
}

#[test]
fn g4b_passes_a_ramp_legend_drawn_as_the_workbook_defines_it() {
    // Symmetric around 0 out to 30: -10 is a third of the way from the center to red.
    let faithful = json!([
        { "value": -10.0, "color": "#ffaaaa" },
        { "value": 0.0, "color": "#ffffff" },
        { "value": 30.0, "color": "#0000ff" },
    ]);
    assert_eq!(ramp_issues(faithful), Vec::<String>::new());
}

#[test]
fn g4b_centers_an_unwritten_diverging_ramp_on_the_middle_of_a_range_that_does_not_reach_zero() {
    let (mut input, capture, mut render) = ramp_legend(json!([
        { "value": 10.0, "color": "#ff0000" },
        { "value": 20.0, "color": "#ffffff" },
        { "value": 30.0, "color": "#0000ff" },
    ]));
    if let Some(ramp) = input.scales[0].ramp.as_mut() {
        ramp.min = Some(10.0);
    }
    render.dashboards[0].snapshot["components"][1]["content"]["ramp"]["min"] = json!(10.0);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    let issues: Vec<&str> = report
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter())
        .flat_map(|z| z.issues.iter())
        .map(|i| i.message.as_str())
        .collect();
    assert_eq!(issues, Vec::<&str>::new());
}

#[test]
fn g4b_names_a_ramp_legend_with_the_wrong_range_colors_or_none() {
    // Each half spread to its own end (Tableau's full color range, which the workbook does not set).
    let full_range = json!([
        { "value": -10.0, "color": "#ff0000" },
        { "value": 0.0, "color": "#ffffff" },
        { "value": 30.0, "color": "#0000ff" },
    ]);
    let [message] = &ramp_issues(full_range)[..] else {
        panic!("one issue")
    };
    assert!(
        message.contains("#ff0000") && message.contains("#ffaaaa"),
        "{message}"
    );
    let reversed = json!([
        { "value": -10.0, "color": "#aaaaff" },
        { "value": 0.0, "color": "#ffffff" },
        { "value": 30.0, "color": "#ff0000" },
    ]);
    assert_eq!(ramp_issues(reversed).len(), 1);
    assert_eq!(ramp_issues(Value::Null), ["the legend draws no ramp"]);
    let (input, capture, mut render) = ramp_legend(json!([
        { "value": -10.0, "color": "#ffaaaa" },
        { "value": 30.0, "color": "#0000ff" },
    ]));
    render.dashboards[0].snapshot["components"][1]["content"]["ramp"]["max"] = json!(40.0);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert!(
        report.dashboards[0].zones[0].issues[0]
            .message
            .contains("runs from -10 to 40"),
        "{:?}",
        report.dashboards[0].zones[0].issues
    );
}

#[test]
fn g4b_judges_each_step_of_a_stepped_ramp_legend() {
    let (mut input, capture, mut render) = ramp_legend(Value::Null);
    let ramp = input.scales[0].ramp.as_mut().expect("ramp");
    ramp.diverging = false;
    ramp.colors = vec!["#000000".into(), "#ffffff".into()];
    ramp.min = Some(0.0);
    ramp.max = Some(1.0);
    ramp.steps = Some(3);
    let content = &mut render.dashboards[0].snapshot["components"][1]["content"];
    let stepped = |middle: &str| {
        json!({ "min": 0.0, "max": 1.0, "minLabel": "0", "maxLabel": "1", "stops": [
            { "value": 0.0, "color": "#000000" }, { "value": 1.0 / 3.0, "color": "#000000" },
            { "value": 1.0 / 3.0, "color": middle }, { "value": 2.0 / 3.0, "color": middle },
            { "value": 2.0 / 3.0, "color": "#ffffff" }, { "value": 1.0, "color": "#ffffff" },
        ] })
    };
    content["ramp"] = stepped("#808080");
    assert_eq!(
        g4b(&input, Some(&capture), &tab_view(&input), &render).outcome,
        GateOutcome::Pass
    );
    render.dashboards[0].snapshot["components"][1]["content"]["ramp"] = stepped("#606060");
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(
        issues(&report),
        [("legend-12".to_owned(), G4bIssueKind::LegendRamp)]
    );
}
#[test]
fn g4b_reports_chart_errors_placeholders_and_missing_zones() {
    let input = input();
    let capture = capture();
    let mut render = faithful(&input);
    let dashboard = &mut render.dashboards[0];
    dashboard.snapshot["charts"][0]["status"] = json!("error");
    dashboard.snapshot["charts"][0]["error"] = json!("bad spec");
    dashboard.snapshot["charts"][1]["warnings"] = json!(["scale domain is empty"]);
    dashboard.zones.remove("image-4");
    dashboard.zones.insert(
        "object-13".to_owned(),
        RenderedZone {
            placeholder: true,
            ..zone(rect(840.0, 294.0, 160.0, 406.0), "Web page")
        },
    );
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(
        issues(&report),
        vec![
            ("image-4".to_owned(), G4bIssueKind::Missing),
            ("sales-by-region".to_owned(), G4bIssueKind::RenderError),
            ("monthly-sales".to_owned(), G4bIssueKind::RenderWarning),
            ("object-13".to_owned(), G4bIssueKind::Placeholder),
        ]
    );
    let zone = |id: &str| {
        report.dashboards[0]
            .zones
            .iter()
            .find(|z| z.zone == id)
            .expect("zone")
    };
    let blocker = input.dashboards[0]
        .zones
        .iter()
        .find_map(|z| z.content.unfinished())
        .map(|(construct, _)| construct)
        .expect("the golden app has a placeholder");
    assert_eq!(zone("object-13").issues[0].blocked_by, [blocker]);
    assert_eq!(zone("object-13").worksheet, None);
    let chart = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.dom_id == "sales-by-region")
        .and_then(|z| match &z.content {
            ZoneRender::Sheet { sheet, .. } => input.sheets.iter().find(|s| &s.id == sheet),
            _ => None,
        })
        .expect("the zone shows a sheet");
    assert_eq!(
        zone("sales-by-region").worksheet.as_ref(),
        Some(&chart.name)
    );
    assert!(zone("sales-by-region").issues[0].blocked_by.is_empty());
}

#[test]
fn g4b_names_a_page_that_threw_and_a_sheet_whose_query_failed() {
    let (input, capture, mut render) = setup();
    let faithful = render.clone();
    render.dashboards[0].threw = Some("Error: a refused default".to_owned());
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    let dashboard = &report.dashboards[0];
    assert_eq!(dashboard.outcome, GateOutcome::Fail);
    assert_eq!(dashboard.threw.as_deref(), Some("Error: a refused default"));
    assert!(issues(&report).is_empty(), "{:?}", issues(&report));

    let mut render = faithful;
    let dashboard = &mut render.dashboards[0];
    dashboard.snapshot["charts"][0]["status"] = json!("error");
    dashboard.snapshot["charts"][0]["error"] = json!("the guard refused");
    dashboard.failed = vec![FailedQuery {
        name: "sales-by-region".to_owned(),
        message: "the guard refused".to_owned(),
        refused: true,
    }];
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    // The chart showing the query's error is not a second issue.
    assert_eq!(
        issues(&report),
        [("sales-by-region".to_owned(), G4bIssueKind::QueryFailed)]
    );
    assert!(
        report.dashboards[0].zones[0].issues[0]
            .message
            .contains("was refused by its guard")
    );
}

#[test]
fn a_query_not_written_is_not_planned_on_live_data_not_a_failure() {
    let (mut input, capture, mut render) = setup();
    for query in &mut input.queries {
        let written = query.name != "sales-by-region";
        query.dax = written.then(|| "EVALUATE {1}".to_owned());
    }
    let dashboard = &mut render.dashboards[0];
    dashboard.live = true;
    let charts = dashboard.snapshot["charts"].as_array_mut().unwrap();
    charts.retain(|c| c["id"] != "sales-by-region");
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert!(issues(&report).is_empty(), "{:?}", issues(&report));
    let unchecked: Vec<_> = report.dashboards[0]
        .zones
        .iter()
        .flat_map(|z| &z.unchecked)
        .map(|u| (u.check, u.reason))
        .collect();
    assert_eq!(
        unchecked,
        [(G4bIssueKind::NotRendered, AppNotEvaluableReason::NotPlanned)]
    );
    let a = g4a(&input, Some(&capture), &render);
    let sheet = a
        .worksheets
        .iter()
        .find(|w| w.chart == "sales-by-region")
        .unwrap();
    assert_eq!(
        sheet.not_evaluable.as_ref().map(|n| n.reason),
        Some(AppNotEvaluableReason::NotPlanned)
    );
}

#[test]
fn a_planned_query_failing_on_live_data_is_read_again_not_judged() {
    let (mut input, capture, mut render) = setup();
    for query in &mut input.queries {
        query.dax.get_or_insert_with(|| "EVALUATE {1}".to_owned());
    }
    let dashboard = &mut render.dashboards[0];
    dashboard.live = true;
    let chart = dashboard.snapshot["charts"]
        .as_array_mut()
        .unwrap()
        .iter()
        .position(|c| c["id"] == "sales-by-region")
        .unwrap();
    dashboard.snapshot["charts"]
        .as_array_mut()
        .unwrap()
        .remove(chart);
    dashboard.failed = vec![FailedQuery {
        name: "sales-by-region".to_owned(),
        message: "live query sales-by-region: 502 HTTP 429".to_owned(),
        refused: false,
    }];
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert!(issues(&report).is_empty(), "{:?}", issues(&report));
    let unchecked: Vec<_> = report.dashboards[0]
        .zones
        .iter()
        .flat_map(|z| &z.unchecked)
        .map(|u| (u.check, u.reason))
        .collect();
    assert_eq!(
        unchecked,
        [(
            G4bIssueKind::QueryFailed,
            AppNotEvaluableReason::QueryFailed
        )]
    );
    let a = g4a(&input, Some(&capture), &render);
    let sheet = a
        .worksheets
        .iter()
        .find(|w| w.chart == "sales-by-region")
        .unwrap();
    assert_eq!(
        sheet.not_evaluable.as_ref().map(|n| n.reason),
        Some(AppNotEvaluableReason::QueryFailed)
    );

    // On a page that did not settle, the chart is not judged either, and the message says how
    // long it was waited for.
    render.dashboards[0].failed.clear();
    render.dashboards[0].settled = false;
    render.dashboards[0].pending = vec!["sales-by-region".to_owned()];
    render.dashboards[0].timing.settle_ms = 61_000;
    render.dashboards[0].timing.stalled_ms = 30_000;
    let a = g4a(&input, Some(&capture), &render);
    let why = a
        .worksheets
        .iter()
        .find(|w| w.chart == "sales-by-region")
        .and_then(|w| w.not_evaluable.clone())
        .unwrap();
    assert_eq!(why.reason, AppNotEvaluableReason::NotSettled);
    assert!(
        why.message.ends_with(
            "waited 61 s over 0 reads, 30 s without progress; machine load not measured"
        ),
        "{}",
        why.message
    );
    let b = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(
        b.dashboards[0].not_evaluable.as_ref().map(|n| n.reason),
        Some(AppNotEvaluableReason::NotSettled)
    );
}

#[test]
fn g4b_is_not_evaluable_without_a_render_or_a_reference() {
    let (input, _, render) = setup();
    let failed = Render {
        failure: Some("cannot start a browser".to_owned()),
        ..Render::default()
    };
    let report = g4b(&input, None, &TableauView::absent(), &failed);
    assert_eq!(report.outcome, GateOutcome::NotEvaluable);
    assert_eq!(
        report.not_evaluable.map(|n| n.reason),
        Some(AppNotEvaluableReason::NoRender)
    );
    let report = g4b(&input, None, &TableauView::absent(), &render);
    assert_eq!(report.outcome, GateOutcome::NotEvaluable);
    assert_eq!(
        report.not_evaluable.map(|n| n.reason),
        Some(AppNotEvaluableReason::NoReference)
    );
}

fn worksheet<'a>(report: &'a G4aReport, name: &str) -> &'a G4aWorksheet {
    report
        .worksheets
        .iter()
        .find(|w| w.worksheet == name)
        .expect("worksheet")
}

#[test]
fn g4a_passes_a_faithful_render() {
    let (input, capture, render) = setup();
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
    let totals = worksheet(&report, "Totals");
    assert_eq!(
        totals.not_evaluable.as_ref().map(|n| n.reason),
        Some(AppNotEvaluableReason::NotAChart)
    );
    let lines = worksheet(&report, "Monthly Sales");
    assert_eq!((lines.data[0].expected, lines.data[0].rendered), (18, 18));
}

#[test]
fn opening_picture_checks_leave_out_a_closed_chart() {
    use rfm_ir::app::{FollowedParameter, ToggleState};
    use rfm_ir::plan::Literal;

    let (mut input, capture, mut render, tableau) = evidence_setup();
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let dom_id = sheet.dom_id.clone();
    let charts = BTreeMap::from([(
        sheet.id.as_str().to_owned(),
        (dom_id.clone(), sheet.query.clone()),
    )]);
    let page = &mut input.dashboards[0];
    let zone = page.zones.iter_mut().find(|z| z.dom_id == dom_id).unwrap();
    zone.shown_by = Some("regionShown".to_owned());
    page.toggles.push(ToggleState {
        name: "regionShown".to_owned(),
        button: None,
        follows: Some(FollowedParameter {
            input: "breakdown".to_owned(),
            values: vec![Literal::String {
                value: "Segment".to_owned(),
            }],
        }),
        initially_shown: false,
    });
    retain(&mut render.dashboards[0].snapshot["charts"], |c| {
        c["id"] != dom_id
    });
    render.dashboards[0].zones.remove(&dom_id);

    let a = g4a(&input, Some(&capture), &render);
    assert_eq!(a.outcome, GateOutcome::Pass, "{a:#?}");
    let closed = worksheet(&a, "Sales by Region");
    assert_eq!(
        closed.not_evaluable.as_ref().unwrap().reason,
        AppNotEvaluableReason::NoReference
    );
    let tableau = view(tableau);
    let c = g4c(&input, &render, &tableau);
    assert!(!c.dashboards[0].zones.iter().any(|z| z.zone == dom_id));
    assert!(!dashboard_charts(&input.dashboards[0], &charts).contains_key(dom_id.as_str()));

    // At opening, a chart behind a button is equally absent.
    let mut by_button = input.clone();
    let state = by_button.dashboards[0].toggles.last_mut().unwrap();
    state.follows = None;
    state.button = Some(NodeId::parse("zone:Overview/show-region").unwrap());
    let c = g4c(&by_button, &render, &tableau);
    assert!(!c.dashboards[0].zones.iter().any(|z| z.zone == dom_id));

    input.dashboards[0]
        .toggles
        .last_mut()
        .unwrap()
        .initially_shown = true;
    let a = g4a(&input, Some(&capture), &render);
    assert_eq!(a.outcome, GateOutcome::NotEvaluable);
    let missing = worksheet(&a, "Sales by Region")
        .not_evaluable
        .as_ref()
        .unwrap();
    assert_eq!(missing.reason, AppNotEvaluableReason::NoRender);
    let b = g4b(&input, Some(&capture), &tableau, &render);
    assert!(
        b.dashboards[0].zones.iter().any(|z| {
            z.zone == dom_id && z.issues.iter().any(|i| i.kind == G4bIssueKind::Missing)
        })
    );
    assert!(dashboard_charts(&input.dashboards[0], &charts).contains_key(dom_id.as_str()));
}

#[test]
fn opening_picture_checks_keep_a_text_row_closed_by_a_button_only() {
    use rfm_ir::app::{FollowedParameter, ToggleState};

    let (mut input, _, mut render, tableau) = evidence_setup();
    let page = &mut input.dashboards[0];
    let zone = page
        .zones
        .iter_mut()
        .find(|z| matches!(z.content, ZoneRender::Text { .. }))
        .unwrap();
    let dom_id = zone.dom_id.clone();
    zone.shown_by = Some("notesShown".to_owned());
    page.toggles.push(ToggleState {
        name: "notesShown".to_owned(),
        button: Some(NodeId::parse("zone:Overview/show-notes").unwrap()),
        follows: None,
        initially_shown: false,
    });
    render.dashboards[0].zones.remove(&dom_id);
    retain(&mut render.dashboards[0].evidence["texts"], |t| {
        t["zone"] != dom_id
    });
    let tableau = view(tableau);
    let c = g4c(&input, &render, &tableau);
    assert!(c.dashboards[0].zones.iter().any(|z| z.zone == dom_id));

    // Closed by a parameter's value, the same row is left out.
    let state = input.dashboards[0].toggles.last_mut().unwrap();
    state.button = None;
    state.follows = Some(FollowedParameter {
        input: "breakdown".to_owned(),
        values: Vec::new(),
    });
    let c = g4c(&input, &render, &tableau);
    assert!(!c.dashboards[0].zones.iter().any(|z| z.zone == dom_id));
}

/// The text table of Measure Values with a row total: its query, Tableau's total cells as shown
/// (the dollars rounded) as its fixture, or none known, and one total mark per measure drawing
/// `drawn` (sales, profit).
fn with_row_total(
    input: &mut AppInput,
    render: &mut Render,
    shown: Option<[f64; 2]>,
    drawn: [f64; 2],
) {
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Segment Summary")
        .expect("sheet");
    let mut query = input
        .queries
        .iter()
        .find(|q| q.name == sheet.query)
        .expect("query")
        .clone();
    query.name = "segment-summary-total-rows".to_owned();
    query.fields.retain(|f| f.key != "segment");
    let sales = "[federated.golden].[sum:Sales:qk]";
    let profit = "[federated.golden].[sum:Profit:qk]";
    input.fixtures.push(Fixture {
        query: query.name.clone(),
        scenario: None,
        dax: None,
        columns: vec!["[Measure Names]".to_owned(), "[Measure Values]".to_owned()],
        rows: shown.map_or_else(Vec::new, |[s, p]| {
            vec![vec![json!(profit), json!(p)], vec![json!(sales), json!(s)]]
        }),
        missing: shown.is_none().then(|| rfm_ir::gates::NotEvaluable {
            reason: rfm_ir::gates::NotEvaluableReason::DataNotCaptured,
            message: "the evidence holds no total cell of the worksheet".to_owned(),
        }),
        missing_columns: Vec::new(),
        unjudged: None,
    });
    sheet.totals = vec![rfm_ir::app::SheetTotal {
        kind: rfm_ir::plan::TotalKind::Rows,
        across: vec!["segment".to_owned()],
        label: "Grand Total".to_owned(),
        query,
    }];
    let items: Vec<Value> = [("Sales", drawn[0]), ("Profit", drawn[1])]
        .iter()
        .map(|(measure, value)| {
            json!({
                "datum": { "segment": totals::TOTAL_MEMBER, MEASURE_NAMES: measure,
                           MEASURE_VALUES: value, "__rfm_total": "Grand Total" },
                "bounds": null,
            })
        })
        .collect();
    render.dashboards[1].snapshot["charts"][0]["layers"]
        .as_array_mut()
        .expect("layers")
        .push(json!({ "name": "rfm_layer_0_7_total_marks", "markType": "text", "items": items }));
}

#[test]
fn g4a_judges_a_drawn_total_against_the_total_cells_tableau_shows() {
    let (mut input, capture, mut render) = setup();
    // The model's full precision agrees with the whole dollars Tableau writes.
    with_row_total(
        &mut input,
        &mut render,
        Some([2_297_202.0, 286_397.0]),
        [2_297_201.6, 286_397.25],
    );
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Segment Summary");
    assert_eq!(sheet.outcome, GateOutcome::Pass, "{sheet:#?}");
    assert_eq!(
        sheet.data[0].expected, 6,
        "the total marks are not the sheet's"
    );
    let total = &sheet.totals[0];
    assert_eq!((total.expected, total.rendered), (2, 2));
}

fn row_total_items(render: &mut Render) -> &mut Vec<Value> {
    render.dashboards[1].snapshot["charts"][0]["layers"]
        .as_array_mut()
        .expect("layers")
        .last_mut()
        .expect("total layer")["items"]
        .as_array_mut()
        .expect("total marks")
}

fn with_blank_profit_total(input: &mut AppInput, render: &mut Render) {
    with_row_total(
        input,
        render,
        Some([2_297_202.0, 286_397.0]),
        [2_297_201.6, 286_397.25],
    );
    input
        .fixtures
        .last_mut()
        .expect("total fixture")
        .rows
        .remove(0);
    row_total_items(render)[1]["datum"][MEASURE_VALUES] = Value::Null;
}

#[test]
fn g4a_leaves_a_drawn_total_cell_with_no_value_out_of_the_match() {
    let (mut input, capture, mut render) = setup();
    with_blank_profit_total(&mut input, &mut render);
    let report = g4a(&input, Some(&capture), &render);
    let total = &worksheet(&report, "Segment Summary").totals[0];
    assert_eq!(total.outcome, GateOutcome::Pass, "{total:#?}");
    assert!(total.extra.is_empty());
    assert_eq!((total.expected, total.rendered), (1, 1));
}

#[test]
fn g4a_keeps_a_blank_total_under_a_column_tableau_does_not_draw_as_extra() {
    let (mut input, capture, mut render) = setup();
    with_row_total(
        &mut input,
        &mut render,
        Some([2_297_202.0, 286_397.0]),
        [2_297_201.6, 286_397.25],
    );
    row_total_items(&mut render).push(json!({
        "datum": { "segment": totals::TOTAL_MEMBER, MEASURE_NAMES: "Quantity",
                   MEASURE_VALUES: null, "__rfm_total": "Grand Total" },
        "bounds": null,
    }));
    let report = g4a(&input, Some(&capture), &render);
    let total = &worksheet(&report, "Segment Summary").totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail, "{total:#?}");
    assert!(total.missing.is_empty());
    assert_eq!(
        total.extra,
        [vec![
            json!(totals::TOTAL_MEMBER),
            json!("Quantity"),
            Value::Null
        ]]
    );
}

#[test]
fn g4a_keeps_a_blank_total_with_two_measures_as_extra() {
    use rfm_ir::app::QueryFieldRole;
    let (mut input, capture, mut render) = setup();
    with_blank_profit_total(&mut input, &mut render);
    let query = &mut input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Segment Summary")
        .expect("sheet")
        .totals[0]
        .query;
    let mut second = query
        .fields
        .iter()
        .find(|f| f.role == QueryFieldRole::Measure)
        .expect("measure")
        .clone();
    second.key = "quantity".to_owned();
    second.column = "[Quantity]".to_owned();
    query.fields.push(second);
    row_total_items(&mut render)[1]["datum"]["quantity"] = json!(5);
    render.dashboards[1].snapshot["charts"][0]["grammar"]["panes"][0]["marks"][0]["encodings"]
        .as_array_mut()
        .expect("encodings")
        .push(binding("detail", "quantity", "continuous"));
    let report = g4a(&input, Some(&capture), &render);
    let total = &worksheet(&report, "Segment Summary").totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail, "{total:#?}");
    assert_eq!(
        total.extra,
        [vec![
            json!(totals::TOTAL_MEMBER),
            json!("Profit"),
            Value::Null,
            json!(5)
        ]]
    );
}

#[test]
fn g4a_keeps_a_total_without_a_measure_value_key_as_extra() {
    let (mut input, capture, mut render) = setup();
    with_blank_profit_total(&mut input, &mut render);
    row_total_items(&mut render)[1]["datum"]
        .as_object_mut()
        .expect("datum")
        .remove(MEASURE_VALUES);
    let report = g4a(&input, Some(&capture), &render);
    let total = &worksheet(&report, "Segment Summary").totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail, "{total:#?}");
    assert_eq!(
        total.extra,
        [vec![
            json!(totals::TOTAL_MEMBER),
            json!("Profit"),
            Value::Null
        ]]
    );
}

#[test]
fn g4a_matches_a_blank_total_when_the_reference_contains_a_blank() {
    let (mut input, capture, mut render) = setup();
    with_row_total(
        &mut input,
        &mut render,
        Some([2_297_202.0, 286_397.0]),
        [2_297_201.6, 286_397.25],
    );
    input.fixtures.last_mut().expect("total fixture").rows[0][1] = Value::Null;
    row_total_items(&mut render)[1]["datum"][MEASURE_VALUES] = Value::Null;
    let report = g4a(&input, Some(&capture), &render);
    let total = &worksheet(&report, "Segment Summary").totals[0];
    assert_eq!(total.outcome, GateOutcome::Pass, "{total:#?}");
    assert_eq!((total.expected, total.rendered), (2, 2));
}

#[test]
fn g4a_fails_a_drawn_total_cell_with_no_value_where_tableau_shows_one() {
    let (mut input, capture, mut render) = setup();
    with_row_total(
        &mut input,
        &mut render,
        Some([2_297_202.0, 286_397.0]),
        [2_297_201.6, 286_397.25],
    );
    row_total_items(&mut render)[1]["datum"][MEASURE_VALUES] = Value::Null;
    let report = g4a(&input, Some(&capture), &render);
    let total = &worksheet(&report, "Segment Summary").totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail);
    assert_eq!(
        total.missing,
        [vec![
            json!(totals::TOTAL_MEMBER),
            json!("Profit"),
            json!(286_397.0)
        ]],
    );
    assert!(
        total.extra.is_empty(),
        "the blank point is not extra: {total:#?}"
    );
}

#[test]
fn g4a_fails_a_total_that_keeps_only_the_dimension_filters() {
    let (mut input, capture, mut render) = setup();
    // Without the date filter the totals take in every order: what is drawn is not what
    // Tableau shows.
    with_row_total(
        &mut input,
        &mut render,
        Some([2_297_202.0, 286_397.0]),
        [2_326_534.4, 292_296.8],
    );
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Segment Summary");
    assert_eq!(sheet.outcome, GateOutcome::Fail, "{sheet:#?}");
    let total = &sheet.totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail);
    assert_eq!((total.missing.len(), total.extra.len()), (2, 2));
}

#[test]
fn g4a_counts_a_total_whose_cells_are_not_known_as_not_judged() {
    let (mut input, capture, mut render) = setup();
    with_row_total(&mut input, &mut render, None, [2_297_201.6, 286_397.25]);
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Segment Summary");
    assert_eq!(sheet.outcome, GateOutcome::NotEvaluable, "{sheet:#?}");
    let why = sheet.not_evaluable.as_ref().expect("why");
    assert_eq!(why.reason, AppNotEvaluableReason::DataNotCaptured);
    assert!(
        why.message.contains("total was not judged"),
        "{}",
        why.message
    );
    assert_eq!(sheet.totals[0].outcome, GateOutcome::NotEvaluable);
}

#[test]
fn g4a_names_a_wrong_field_mark_and_shelf() {
    let (input, capture, mut render) = setup();
    let charts = &mut render.dashboards[0].snapshot["charts"];
    charts[1]["grammar"]["layers"][0]["encodings"][0]["field"] = json!("sales");
    charts[0]["grammar"]["layers"][0]["mark"] = json!("circle");
    charts[0]["grammar"]["rows"][0]["kind"] = json!("continuous");
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let kinds = |name| {
        worksheet(&report, name)
            .disagreements
            .iter()
            .map(|d| (d.kind, d.channel.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds("Sales by Region"),
        vec![
            (G4aDisagreementKind::RowFields, None),
            (G4aDisagreementKind::MarkType, None),
        ]
    );
    assert_eq!(
        kinds("Monthly Sales"),
        vec![(G4aDisagreementKind::ChannelField, Some("color".to_owned()))]
    );
    let field = &worksheet(&report, "Monthly Sales").disagreements[0];
    assert_eq!(
        field.tableau.as_deref(),
        Some("[federated.golden].[none:Segment:nk](d)")
    );
    assert_eq!(
        field.rendered.as_deref(),
        Some("[federated.golden].[sum:Sales:qk](d)")
    );
}

#[test]
fn g4a_checks_each_field_of_a_color_combination() {
    let (input, mut capture, mut render) = setup();
    let sheet = capture.scenarios[0]
        .sheets
        .iter_mut()
        .flat_map(|s| s.worksheets.iter_mut())
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    let Some(VisualSpecCapture::Captured(spec)) = &mut sheet.visual_specification else {
        panic!("the golden capture describes the sheet");
    };
    let mut month = spec.marks[0].encodings[0].clone();
    let field = month.field.as_mut().unwrap();
    field.field_id = Some("[federated.golden].[tmn:Order Date:qk]".to_owned());
    field.column_type = Some("discrete".to_owned());
    spec.marks[0].encodings.push(month);

    let encodings =
        &mut render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0]["encodings"];
    encodings
        .as_array_mut()
        .unwrap()
        .push(binding("color", "orderDateMonth", "discrete"));
    let report = g4a(&input, Some(&capture), &render);
    assert!(
        worksheet(&report, "Monthly Sales").disagreements.is_empty(),
        "both fields drawn: {report:#?}"
    );

    // A combination drawn as its first field alone.
    let encodings =
        &mut render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0]["encodings"];
    encodings.as_array_mut().unwrap().pop();
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let missing = &worksheet(&report, "Monthly Sales").disagreements;
    assert_eq!(
        missing
            .iter()
            .map(|d| (d.kind, d.channel.as_deref(), d.tableau.as_deref()))
            .collect::<Vec<_>>(),
        [(
            G4aDisagreementKind::MissingChannel,
            Some("color"),
            Some("[federated.golden].[tmn:Order Date:qk](d)")
        )]
    );
}

#[test]
fn g4a_checks_the_label_text_against_the_workbook() {
    use rfm_ir::visual::{
        Channel, ChannelBinding, LabelPlan, TemplatePart, TextStyle, TextTemplate,
    };
    let (mut input, capture, mut render) = setup();
    let sheet = input
        .sheets
        .iter()
        .position(|s| s.name == "Monthly Sales")
        .unwrap();
    let query = input
        .queries
        .iter()
        .find(|q| q.name == input.sheets[sheet].query)
        .unwrap();
    let sales = query.fields.iter().find(|f| f.key == "sales").unwrap();
    let instance = sales.instance.as_str().to_owned();
    let field = input.sheets[sheet].plan.as_ref().unwrap().layers[0]
        .channels
        .first()
        .map(|c| c.field.clone())
        .unwrap();
    let sales_use = rfm_ir::visual::FieldUse {
        instance: sales.instance.clone(),
        continuous: true,
        ..field
    };
    let total = TextTemplate {
        parts: vec![
            TemplatePart::Text {
                text: "Total: ".to_owned(),
                style: TextStyle::default(),
            },
            TemplatePart::Field {
                field: sales_use.clone(),
                style: TextStyle::default(),
            },
        ],
    };
    input.sheets[sheet].plan.as_mut().unwrap().layers[0].label = LabelPlan {
        shown: true,
        template: Some(total.clone()),
        color: None,
        style: None,
        marks: None,
        side: None,
    };
    fn layer(render: &mut Render) -> &mut Value {
        &mut render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0]
    }
    let label = |input: &rfm_ir::app::AppInput, render: &Render| {
        worksheet(&g4a(input, Some(&capture), render), "Monthly Sales")
            .disagreements
            .iter()
            .map(|d| (d.kind, d.tableau.clone(), d.rendered.clone()))
            .collect::<Vec<_>>()
    };
    layer(&mut render)["label"] = json!(["Total: ", { "field": "sales" }]);
    assert_eq!(label(&input, &render), [], "drawn as written");

    // Drawn as written, but where no viewer sees it: every label item is transparent or under
    // an element that is not the kit's (the probe's `hidden`, read with `seen`).
    let labels = |hidden: &[Value]| {
        json!({ "name": "rfm_layer_0_5_label_marks", "markType": "text", "items": hidden
            .iter()
            .map(|h| json!({ "datum": {}, "bounds": null, "hidden": h }))
            .collect::<Vec<_>>() })
    };
    let drawn = |render: &mut Render, hidden: &[Value]| {
        let layers = render.dashboards[0].snapshot["charts"][1]["layers"]
            .as_array_mut()
            .unwrap();
        layers.retain(|l| l["name"] != "rfm_layer_0_5_label_marks");
        layers.push(labels(hidden));
    };
    drawn(
        &mut render,
        &[json!("transparent"), json!("covered"), json!("covered")],
    );
    assert_eq!(
        label(&input, &render),
        [(
            G4aDisagreementKind::LabelText,
            Some(format!("\"Total: \"<{instance}>")),
            Some(
                "label drawn but not seen: all 3 of its items are hidden (2 covered, 1 \
                 transparent)"
                    .to_owned()
            )
        )]
    );
    // The labels of a mark the workbook draws transparent still show in Tableau: drawn
    // transparent, they are still not shown.
    let color = input.sheets[sheet].plan.as_mut().unwrap().layers[0]
        .color
        .replace(serde_json::from_value(json!({ "opacity": "0" })).unwrap());
    drawn(&mut render, &[json!("transparent")]);
    assert!(
        label(&input, &render)
            .iter()
            .any(
                |(kind, _, rendered)| *kind == G4aDisagreementKind::LabelText
                    && rendered.as_deref().is_some_and(|r| r.contains("not seen"))
            ),
        "a transparent label of a transparent mark"
    );
    input.sheets[sheet].plan.as_mut().unwrap().layers[0].color = color;
    // One item seen (or a snapshot that does not say) is a label shown.
    drawn(&mut render, &[json!("covered"), Value::Null]);
    assert_eq!(label(&input, &render), [], "one label item seen");
    render.dashboards[0].snapshot["charts"][1]["layers"]
        .as_array_mut()
        .unwrap()
        .retain(|l| l["name"] != "rfm_layer_0_5_label_marks");

    // The label not drawn.
    layer(&mut render)["label"] = Value::Null;
    assert_eq!(
        label(&input, &render),
        [(
            G4aDisagreementKind::LabelText,
            Some(format!("\"Total: \"<{instance}>")),
            Some("no label".to_owned())
        )]
    );
    // A shown label with an empty template: Tableau draws nothing, and neither does the app.
    let written = input.sheets[sheet].plan.as_mut().unwrap().layers[0]
        .label
        .template
        .replace(TextTemplate { parts: Vec::new() });
    assert_eq!(label(&input, &render), [], "an empty template");
    // The app writing that label as no text draws none either.
    layer(&mut render)["label"] = json!([""]);
    assert_eq!(
        label(&input, &render),
        [],
        "an empty template drawn as no text"
    );
    layer(&mut render)["label"] = Value::Null;
    input.sheets[sheet].plan.as_mut().unwrap().layers[0]
        .label
        .template = written;

    // A label drawn where the workbook hides it.
    input.sheets[sheet].plan.as_mut().unwrap().layers[0]
        .label
        .shown = false;
    layer(&mut render)["label"] = json!(["Total: ", { "field": "sales" }]);
    assert_eq!(
        label(&input, &render),
        [(
            G4aDisagreementKind::LabelText,
            Some("no label".to_owned()),
            Some(format!("\"Total: \"<{instance}>"))
        )]
    );

    // Without a template, Tableau shows the label fields, one per line.
    input.sheets[sheet].plan.as_mut().unwrap().layers[0].label = LabelPlan {
        shown: true,
        template: None,
        color: None,
        style: None,
        marks: None,
        side: None,
    };
    input.sheets[sheet].plan.as_mut().unwrap().layers[0]
        .channels
        .push(ChannelBinding {
            channel: Channel::Label,
            field: sales_use,
        });
    assert_eq!(label(&input, &render)[0].0, G4aDisagreementKind::LabelText);
    layer(&mut render)["label"] = json!([{ "field": "sales" }]);
    assert!(
        label(&input, &render)
            .iter()
            .all(|d| d.0 != G4aDisagreementKind::LabelText),
        "the default text"
    );

    // A template the app cannot draw (one of Tableau's own values): drawn the library's way,
    // under an assembler diagnostic, and not compared.
    let mut own = total;
    own.parts.push(TemplatePart::Placeholder {
        name: "Sheet Name".to_owned(),
        style: TextStyle::default(),
    });
    input.sheets[sheet].plan.as_mut().unwrap().layers[0]
        .label
        .template = Some(own);
    assert!(
        label(&input, &render)
            .iter()
            .all(|d| d.0 != G4aDisagreementKind::LabelText)
    );
}

#[test]
fn g4a_checks_the_tooltip_text_against_the_workbook() {
    use rfm_ir::visual::{TemplatePart, TextStyle, TextTemplate, TooltipPlan};
    let (mut input, capture, mut render) = setup();
    let sheet = input
        .sheets
        .iter()
        .position(|s| s.name == "Monthly Sales")
        .unwrap();
    let query = input
        .queries
        .iter()
        .find(|q| q.name == input.sheets[sheet].query)
        .unwrap();
    let sales = query.fields.iter().find(|f| f.key == "sales").unwrap();
    let field = input.sheets[sheet].plan.as_ref().unwrap().layers[0]
        .channels
        .first()
        .map(|c| c.field.clone())
        .unwrap();
    let sales_use = rfm_ir::visual::FieldUse {
        instance: sales.instance.clone(),
        continuous: true,
        ..field
    };
    let bold = TextStyle {
        bold: Some(true),
        ..TextStyle::default()
    };
    input.sheets[sheet].plan.as_mut().unwrap().layers[0].tooltip = Some(TooltipPlan {
        shown: true,
        template: Some(TextTemplate {
            parts: vec![
                TemplatePart::Text {
                    text: "Sales: ".to_owned(),
                    style: TextStyle::default(),
                },
                TemplatePart::Field {
                    field: sales_use,
                    style: bold,
                },
            ],
        }),
    });
    fn layer(render: &mut Render) -> &mut Value {
        &mut render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0]
    }
    layer(&mut render)["tooltip"] = json!(["Sales: ", { "field": "sales" }]);
    layer(&mut render)["tooltipStyles"] = Value::Null;
    let report = g4a(&input, Some(&capture), &render);
    assert!(
        worksheet(&report, "Monthly Sales").disagreements.is_empty(),
        "a probe without styles: the text only: {report:#?}"
    );
    let plain = json!({ "bold": null, "italic": null, "underline": null, "fontFamily": null,
        "fontSize": null, "color": "#333333", "align": null });
    let bold_drawn = json!({ "bold": true, "italic": null, "underline": null, "fontFamily": null,
        "fontSize": null, "color": "#333333", "align": null });
    layer(&mut render)["tooltipStyles"] = json!([plain, bold_drawn]);
    let report = g4a(&input, Some(&capture), &render);
    assert!(
        worksheet(&report, "Monthly Sales").disagreements.is_empty(),
        "drawn as written, in its styles; a color the template leaves unset is not compared: {report:#?}"
    );

    let text = |report: &G4aReport| {
        worksheet(report, "Monthly Sales")
            .disagreements
            .iter()
            .map(|d| (d.kind, d.tableau.clone(), d.rendered.clone()))
            .collect::<Vec<_>>()
    };
    let instance = sales.instance.as_str().to_owned();
    // The value drawn plain where the template makes it bold.
    layer(&mut render)["tooltipStyles"] = json!([plain, plain]);
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        text(&report),
        [(
            G4aDisagreementKind::TooltipText,
            Some(format!("<{instance}>: bold")),
            Some(format!("<{instance}>: #333333"))
        )]
    );
    // A color the template sets, drawn in another.
    let mut red = input.sheets[sheet].plan.as_ref().unwrap().layers[0]
        .tooltip
        .clone()
        .unwrap();
    if let Some(TemplatePart::Text { style, .. }) =
        red.template.as_mut().and_then(|t| t.parts.first_mut())
    {
        style.color = Some("#FF0000".to_owned());
    }
    let styled = input.sheets[sheet].plan.as_mut().unwrap().layers[0]
        .tooltip
        .replace(red);
    layer(&mut render)["tooltipStyles"] = json!([plain, bold_drawn]);
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(
        text(&report),
        [(
            G4aDisagreementKind::TooltipText,
            Some("S: #ff0000".to_owned()),
            Some("S: #333333".to_owned())
        )]
    );
    input.sheets[sheet].plan.as_mut().unwrap().layers[0].tooltip = styled;

    // A field of the template not drawn.
    layer(&mut render)["tooltip"] = json!(["Sales: "]);
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        text(&report),
        [(
            G4aDisagreementKind::TooltipText,
            Some(format!("\"Sales: \"<{instance}>")),
            Some("\"Sales: \"".to_owned())
        )]
    );

    // The library's default text where the workbook's is drawable.
    layer(&mut render)["tooltip"] = json!(["Sales: ", { "field": "sales" }, "\nRegion: "]);
    assert_eq!(
        g4a(&input, Some(&capture), &render).outcome,
        GateOutcome::Fail
    );

    // A tooltip shown where the workbook hides it.
    input.sheets[sheet].plan.as_mut().unwrap().layers[0].tooltip = Some(TooltipPlan {
        shown: false,
        template: None,
    });
    layer(&mut render)["tooltip"] = json!(["Sales: ", { "field": "sales" }]);
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(
        text(&report),
        [(
            G4aDisagreementKind::TooltipText,
            Some("no tooltip".to_owned()),
            Some(format!("\"Sales: \"<{instance}>"))
        )]
    );
    layer(&mut render)["tooltip"] = Value::Null;
    let report = g4a(&input, Some(&capture), &render);
    assert!(worksheet(&report, "Monthly Sales").disagreements.is_empty());
}

fn label_style_plan(input: &mut AppInput) -> &mut LabelPlan {
    &mut input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Monthly Sales")
        .unwrap()
        .plan
        .as_mut()
        .unwrap()
        .layers[0]
        .label
}

fn label_style_layer(render: &mut Render) -> &mut Value {
    &mut render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0]
}

fn label_styles_fixture(style: TextStyle) -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = setup();
    *label_style_plan(&mut input) = LabelPlan {
        shown: true,
        template: Some(TextTemplate {
            parts: vec![TemplatePart::Text {
                text: "Batch ready".to_owned(),
                style,
            }],
        }),
        color: None,
        style: None,
        marks: None,
        side: None,
    };
    label_style_layer(&mut render)["label"] = json!(["Batch ready"]);
    (input, capture, render)
}

fn assert_label_style_disagreement(report: &G4aReport, planned: &str, declared: &str) {
    let disagreements = &worksheet(report, "Monthly Sales").disagreements;
    assert_eq!(disagreements.len(), 1, "{disagreements:#?}");
    let d = &disagreements[0];
    assert_eq!(d.kind, G4aDisagreementKind::LabelText);
    assert_eq!(d.channel.as_deref(), Some("label style"));
    assert_eq!(d.tableau.as_deref(), Some(planned));
    assert_eq!(d.rendered.as_deref(), Some(declared));
}

#[test]
fn g4a_skips_unavailable_label_style_evidence() {
    let (input, capture, mut render) = label_styles_fixture(TextStyle {
        bold: Some(true),
        ..TextStyle::default()
    });
    let report = g4a(&input, Some(&capture), &render);
    assert!(worksheet(&report, "Monthly Sales").disagreements.is_empty());

    label_style_layer(&mut render)["labelStyles"] = json!([]);
    let report = g4a(&input, Some(&capture), &render);
    assert!(worksheet(&report, "Monthly Sales").disagreements.is_empty());
}

#[test]
fn g4a_reports_one_label_style_disagreement_only_when_the_text_agrees() {
    let (input, capture, mut render) = label_styles_fixture(TextStyle::default());
    label_style_layer(&mut render)["labelStyles"] = json!([{ "bold": true }]);
    let report = g4a(&input, Some(&capture), &render);
    assert_label_style_disagreement(&report, "B: plain", "B: bold");

    label_style_layer(&mut render)["label"] = json!(["Batch moved"]);
    let report = g4a(&input, Some(&capture), &render);
    let differences = &worksheet(&report, "Monthly Sales").disagreements;
    assert_eq!(differences.len(), 1, "{differences:#?}");
    assert_eq!(differences[0].channel.as_deref(), Some("label"));

    label_style_layer(&mut render)["label"] = json!(["Batch ready"]);
    render.dashboards[0].snapshot["charts"][1]["layers"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name": "rfm_layer_0_5_label_marks", "markType": "text",
            "items": [{ "datum": {}, "bounds": null, "hidden": "covered" }]
        }));
    let report = g4a(&input, Some(&capture), &render);
    let differences = &worksheet(&report, "Monthly Sales").disagreements;
    assert_eq!(differences.len(), 1, "{differences:#?}");
    assert_eq!(differences[0].channel.as_deref(), Some("label"));
}

#[test]
fn g4a_inherits_a_label_base_without_overriding_the_run() {
    let (mut input, capture, mut render) = label_styles_fixture(TextStyle::default());
    let plan = label_style_plan(&mut input);
    plan.style = Some(LabelStyle {
        font_size: Some(" 11 ".to_owned()),
        font_family: Some("Verdana".to_owned()),
        font_weight: Some("600".to_owned()),
    });
    plan.color = Some("#287758".to_owned());
    plan.template.as_mut().unwrap().parts = vec![
        TemplatePart::Text {
            text: "Batch ".to_owned(),
            style: TextStyle::default(),
        },
        TemplatePart::Text {
            text: "ready".to_owned(),
            style: TextStyle {
                bold: Some(false),
                font_size: Some("18".to_owned()),
                ..TextStyle::default()
            },
        },
    ];
    let layer = label_style_layer(&mut render);
    layer["label"] = json!(["Batch ", "ready"]);
    layer["labelStyles"] = json!([null, { "bold": false, "fontSize": 18 }]);
    layer["labelBase"] =
        json!({ "bold": true, "fontFamily": "Verdana", "fontSize": 11, "color": "#287758" });
    let report = g4a(&input, Some(&capture), &render);
    let disagreements = &worksheet(&report, "Monthly Sales").disagreements;
    assert!(disagreements.is_empty(), "{disagreements:#?}");

    label_style_layer(&mut render)["labelBase"]["fontSize"] = json!(12);
    let report = g4a(&input, Some(&capture), &render);
    assert_label_style_disagreement(
        &report,
        "B: bold, font Verdana, 11 pt, #287758",
        "B: bold, font Verdana, 12 pt, #287758",
    );
}

#[test]
fn g4a_reports_missing_label_underline() {
    let (input, capture, mut render) = label_styles_fixture(TextStyle {
        underline: Some(true),
        ..TextStyle::default()
    });
    label_style_layer(&mut render)["labelStyles"] = json!([null]);
    let report = g4a(&input, Some(&capture), &render);
    assert_label_style_disagreement(&report, "B: underline", "B: plain");
}

#[test]
fn g4a_does_not_compare_alignment_for_a_one_line_label() {
    let (input, capture, mut render) = label_styles_fixture(TextStyle {
        alignment: Some("0".to_owned()),
        ..TextStyle::default()
    });
    let layer = label_style_layer(&mut render);
    layer["labelStyles"] = json!([null]);
    layer["labelBase"] = json!({ "bold": null });
    let report = g4a(&input, Some(&capture), &render);
    let disagreements = &worksheet(&report, "Monthly Sales").disagreements;
    assert!(disagreements.is_empty(), "{disagreements:#?}");
}

#[test]
fn g4a_reports_missing_label_alignment_between_visible_lines() {
    let (mut input, capture, mut render) = label_styles_fixture(TextStyle::default());
    let plan = label_style_plan(&mut input);
    plan.template.as_mut().unwrap().parts = ["A", "\n", "B"]
        .into_iter()
        .map(|text| TemplatePart::Text {
            text: text.to_owned(),
            style: TextStyle {
                alignment: Some("0".to_owned()),
                ..TextStyle::default()
            },
        })
        .collect();
    let layer = label_style_layer(&mut render);
    layer["label"] = json!(["A", "\n", "B"]);
    layer["labelStyles"] = json!([null, null, null]);
    let report = g4a(&input, Some(&capture), &render);
    assert_label_style_disagreement(&report, "A: aligned left", "A: plain");
}

/// The capture as if Tableau had failed to describe every worksheet.
fn without_descriptions(capture: &mut OracleCapture) {
    for sheet in capture.scenarios[0]
        .sheets
        .iter_mut()
        .flat_map(|s| s.worksheets.iter_mut())
    {
        sheet.visual_specification = Some(VisualSpecCapture::Failed(rfm_ir::oracle::Failure::new(
            rfm_ir::oracle::FailureReason::ApiError,
            "no description",
        )));
    }
}

#[test]
fn g4a_keeps_the_failed_reference_for_a_planless_sheet() {
    let (mut input, mut capture, render) = setup();
    without_descriptions(&mut capture);
    let name = "Sales by Region";
    input
        .sheets
        .iter_mut()
        .find(|sheet| sheet.name == name)
        .unwrap()
        .plan = None;
    let report = g4a(&input, Some(&capture), &render);
    let why = worksheet(&report, name).not_evaluable.as_ref().unwrap();
    assert_eq!(why.reason, AppNotEvaluableReason::ReferenceFailed);
    assert!(why.message.contains("no description"), "{why:?}");
    assert!(why.message.contains("has no layout plan"), "{why:?}");
}

#[test]
fn g4a_falls_back_to_the_workbook_but_never_passes_on_it() {
    let (input, mut capture, mut render) = setup();
    without_descriptions(&mut capture);
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(report.outcome, GateOutcome::NotEvaluable, "{report:#?}");
    for name in ["Sales by Region", "Monthly Sales"] {
        let sheet = worksheet(&report, name);
        assert_eq!(sheet.outcome, GateOutcome::NotEvaluable);
        assert!(sheet.disagreements.is_empty(), "{sheet:#?}");
        assert_eq!(
            sheet.not_evaluable.as_ref().map(|n| n.reason),
            Some(AppNotEvaluableReason::ReferenceFailed)
        );
        assert!(
            sheet
                .fallback
                .as_deref()
                .is_some_and(|f| f.contains("no description"))
        );
        assert!(sheet.data.iter().all(|d| d.outcome == GateOutcome::Pass));
    }

    // The same breaks as with Tableau's description, named the same way against the plan.
    let charts = &mut render.dashboards[0].snapshot["charts"];
    charts[1]["grammar"]["layers"][0]["encodings"][0]["field"] = json!("sales");
    charts[0]["grammar"]["layers"][0]["mark"] = json!("circle");
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let mark = &worksheet(&report, "Sales by Region").disagreements;
    assert_eq!(
        mark.iter().map(|d| d.kind).collect::<Vec<_>>(),
        [G4aDisagreementKind::MarkType]
    );
    let field = &worksheet(&report, "Monthly Sales").disagreements[0];
    assert_eq!(
        (field.kind, field.tableau.as_deref()),
        (
            G4aDisagreementKind::ChannelField,
            Some("[federated.golden].[none:Segment:nk](d)")
        )
    );

    // A point drawn at another value fails: the rows are Tableau's own.
    let (input, mut capture, mut render) = setup();
    without_descriptions(&mut capture);
    render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"][0]["datum"]["sales"] =
        json!(1.5);
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Sales by Region");
    assert_eq!(sheet.outcome, GateOutcome::Fail);
    assert_eq!(sheet.data[0].outcome, GateOutcome::Fail);
}

#[test]
fn rendered_outline_compares_marks_but_not_generated_coordinate_numbers() {
    let (mut input, capture, mut render) = setup();
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let query = sheet.query.clone();
    let module = input.queries.iter_mut().find(|q| q.name == query).unwrap();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == query)
        .unwrap();
    let chart = &mut render.dashboards[0].snapshot["charts"][0];
    let mark = &mut chart["grammar"]["panes"][0]["marks"][0];
    mark["mark"] = json!("map");
    mark["encodings"] = json!([
        binding("x", "longitude", "continuous"),
        binding("y", "latitude", "continuous"),
        binding("color", "sales", "continuous"),
    ]);
    let original_rows = fixture.rows.clone();
    fixture.rows = (0..22)
        .map(|i| original_rows[i % original_rows.len()].clone())
        .collect();
    let original_items = chart["layers"][0]["items"].as_array().unwrap().clone();
    chart["layers"][0]["items"] = json!(
        (0..21)
            .map(|i| original_items[i % original_items.len()].clone())
            .collect::<Vec<_>>()
    );
    for (key, centroid) in [("latitude", 40.0), ("longitude", -90.0)] {
        let mut field = module.fields[0].clone();
        field.key = key.into();
        field.column = key.into();
        field.value_type = rfm_ir::app::QueryFieldType::Number;
        module.fields.push(field);
        fixture.columns.push(key.into());
        for (i, row) in fixture.rows.iter_mut().enumerate() {
            row.push(if i == 21 {
                Value::Null
            } else {
                json!(centroid)
            });
        }
        for item in chart["layers"][0]["items"].as_array_mut().unwrap() {
            item["datum"][key] = json!(centroid + 1.0);
        }
    }
    let hold = BTreeMap::from([(
        query.clone(),
        GeneratedCoordinates {
            axes: [
                ("latitude".into(), "[geo].[lat]".into()),
                ("longitude".into(), "[geo].[lon]".into()),
            ],
        },
    )]);
    let compare = |input: &AppInput,
                   render: &Render,
                   holds: &BTreeMap<String, GeneratedCoordinates>| {
        let report = g4a_with_coordinates(input, Some(&capture), render, &BTreeMap::new(), holds);
        worksheet(&report, "Sales by Region").data[0].clone()
    };
    assert_eq!(
        compare(&input, &render, &BTreeMap::new()).outcome,
        GateOutcome::Fail
    );
    let checked = compare(&input, &render, &hold);
    assert_eq!(checked.outcome, GateOutcome::NotEvaluable, "{checked:?}");
    let reason = checked.not_evaluable.unwrap();
    assert_eq!(
        reason.reason,
        AppNotEvaluableReason::GeneratedCoordinateNotCompared
    );
    for detail in ["[geo].[lat]", "[geo].[lon]", "21 marks matched"] {
        assert!(reason.message.contains(detail), "{}", reason.message);
    }
    for (case, edit) in [
        (
            "wrong business value",
            (|items: &mut Vec<Value>| items[0]["datum"]["sales"] = json!(123))
                as fn(&mut Vec<Value>),
        ),
        ("missing mark", |items| {
            items.pop();
        }),
        ("extra mark", |items| {
            items.push(items[0].clone());
        }),
        ("one-sided null", |items| {
            items[0]["datum"]["latitude"] = Value::Null;
        }),
    ] {
        let mut changed = render.clone();
        edit(
            changed.dashboards[0].snapshot["charts"][0]["layers"][0]["items"]
                .as_array_mut()
                .unwrap(),
        );
        let checked = compare(&input, &changed, &hold);
        assert_eq!(checked.outcome, GateOutcome::Fail, "{case}");
        if case == "wrong business value" {
            assert!(
                checked.extra.len() == 1 && checked.extra[0].contains(&json!(123)),
                "coordinate-only differences hide the wrong business value: {checked:?}"
            );
            assert_eq!(
                checked.not_evaluable.map(|why| why.reason),
                Some(AppNotEvaluableReason::GeneratedCoordinateNotCompared)
            );
            let held = BTreeMap::from([(query.clone(), ("rowLimited".into(), "reference".into()))]);
            let report = g4a_with_coordinates(&input, Some(&capture), &changed, &held, &hold);
            let sheet = worksheet(&report, "Sales by Region");
            assert_eq!(sheet.outcome, GateOutcome::NotEvaluable, "{sheet:?}");
            let why = sheet.not_evaluable.as_ref().unwrap();
            assert_eq!(why.reason, AppNotEvaluableReason::ReferenceUndecided);
            assert!(
                why.message
                    .contains("G1 does not judge these rows (rowLimited: reference)")
            );
            assert_eq!(
                sheet.data[0].not_evaluable.as_ref().unwrap().reason,
                AppNotEvaluableReason::GeneratedCoordinateNotCompared
            );
        }
    }
}

#[test]
fn painted_outline_rejects_bad_rendered_evidence() {
    let feature = |file: &str, id: &str| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/kit/geo")
            .join(file);
        let shapes: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        shapes["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == id)
            .unwrap()
            .clone()
    };
    let france = feature("countries.json", "250");
    let germany = feature("countries.json", "276");
    let argentina = feature("countries.json", "032");
    let britain = feature("countries.json", "826");
    let arg_state = feature("regions/032.json", "AR-Z");
    let bol_state = feature("regions/068.json", "BO-S");
    let mut failures = Vec::new();
    for (state, case, expected, why) in [
        (false, "correct country fills", "pass", ""),
        (false, "coordinate-held correct outline", "pass", ""),
        (
            false,
            "coordinate-held swapped outlines",
            "fail",
            "expected country outline 250",
        ),
        (false, "uncaptured generated geometry", "pass", ""),
        (true, "correct qualified state fills", "pass", ""),
        (true, "default country", "pass", ""),
        (false, "normalized longitude", "pass", ""),
        (false, "unknown place", "pass", ""),
        (false, "unknown point", "pass", ""),
        (false, "unknown witness shape", "pass", ""),
        (true, "unknown state and country", "pass", ""),
        (
            true,
            "mark for unknown state and country",
            "fail",
            "a visible mark was painted for an unknown captured row",
        ),
        (
            false,
            "all unknown",
            "notEvaluable",
            "all captured rows are unknown",
        ),
        (
            false,
            "one null axis",
            "notEvaluable",
            "no numeric Tableau point",
        ),
        (
            false,
            "non-text place",
            "notEvaluable",
            "place is not text or a number",
        ),
        (false, "numeric place", "pass", ""),
        (
            false,
            "mark for unknown row",
            "fail",
            "a visible mark was painted for an unknown captured row",
        ),
        (
            false,
            "features swapped without changing rows",
            "fail",
            "expected country outline 250",
        ),
        (
            false,
            "held outline failure",
            "fail",
            "expected country outline 250",
        ),
        (
            true,
            "country painted for a state",
            "fail",
            "expected state outline AR-Z",
        ),
        (
            true,
            "same state name under different parents swapped",
            "fail",
            "expected state outline AR-Z",
        ),
        (
            false,
            "correct ID on other geometry containing the point",
            "fail",
            "the painted geometry differs from bundled outline 250",
        ),
        (
            false,
            "centroid outside correct outline",
            "fail",
            "Tableau's captured point is not inside outline 250",
        ),
        (false, "known member dropped", "fail", "no visible mark"),
        (false, "mark hidden", "fail", "no visible mark"),
        (false, "written transparent", "pass", ""),
        (
            false,
            "shape datum lost",
            "fail",
            "no painted outline feature",
        ),
        (
            false,
            "point fallback",
            "fail",
            "no painted outline feature",
        ),
        (
            false,
            "ambiguous captured row",
            "notEvaluable",
            "ambiguous captured mark key",
        ),
        (
            false,
            "wrong outranks duplicate",
            "fail",
            "expected country outline 276",
        ),
        (false, "extra mark", "fail", "no unique captured row"),
        (
            false,
            "unresolved place",
            "notEvaluable",
            "the captured country does not resolve uniquely",
        ),
        (
            false,
            "unresolved unpainted",
            "notEvaluable",
            "the captured country does not resolve uniquely",
        ),
        (
            false,
            "point fallback for unresolved place",
            "fail",
            "no painted outline feature",
        ),
        (
            false,
            "duplicate mark for unresolved place",
            "fail",
            "no unique captured row",
        ),
        (
            false,
            "no bundled outline",
            "notEvaluable",
            "no bundled outline for 336",
        ),
        (
            false,
            "wrong outranks unresolved",
            "fail",
            "expected country outline 276",
        ),
        (
            true,
            "bad default country",
            "notEvaluable",
            "the source's default country does not resolve uniquely",
        ),
        (
            true,
            "unresolved parent",
            "notEvaluable",
            "the captured country does not resolve uniquely",
        ),
        (
            false,
            "missing geography",
            "notEvaluable",
            "source geographic fields are unavailable",
        ),
        (false, "unreadable outlines", "notEvaluable", "geo/regions"),
        (false, "unsupported county", "notEvaluable", "county"),
        (false, "unsupported metro", "notEvaluable", "metro"),
        (
            false,
            "unsupported county without model",
            "notEvaluable",
            "county",
        ),
        (
            false,
            "unsupported metro without model",
            "notEvaluable",
            "metro",
        ),
        (false, "unsupported county tie", "notEvaluable", "county"),
        (false, "missing grain column", "notEvaluable", "multiple"),
        (false, "two grains", "pass", ""),
        (
            false,
            "unknown grain",
            "notEvaluable",
            "cannot be assigned uniquely",
        ),
        (
            false,
            "duplicate grains",
            "notEvaluable",
            "cannot be assigned uniquely",
        ),
        (
            false,
            "missing marks card",
            "notEvaluable",
            "source marks card is unavailable",
        ),
        (
            false,
            "missing query",
            "notEvaluable",
            "query is unavailable",
        ),
        (
            false,
            "missing fixture",
            "notEvaluable",
            "captured rows are unavailable",
        ),
        (
            false,
            "no place field",
            "notEvaluable",
            "source layer names no place",
        ),
        (
            false,
            "ambiguous place field",
            "notEvaluable",
            "geographic field is ambiguous",
        ),
        (
            true,
            "ambiguous parent field",
            "notEvaluable",
            "country field is ambiguous",
        ),
        (
            false,
            "missing place column",
            "notEvaluable",
            "place column was not uniquely captured",
        ),
        (
            true,
            "missing country column",
            "notEvaluable",
            "country column was not uniquely captured",
        ),
        (
            true,
            "blank parent",
            "notEvaluable",
            "captured row has no country",
        ),
        (
            false,
            "missing coordinate column",
            "notEvaluable",
            "generated point was not uniquely captured",
        ),
        (
            false,
            "missing detail column",
            "notEvaluable",
            "field at the layer's grain was not uniquely captured",
        ),
        (
            false,
            "uncaptured ordinary detail",
            "notEvaluable",
            "field at the layer's grain was not uniquely captured",
        ),
        (false, "null detail", "pass", ""),
        (
            false,
            "empty grain",
            "notEvaluable",
            "no captured rows or visible marks",
        ),
        (false, "undrawn map", "notEvaluable", "map did not render"),
        (false, "not a feature", "fail", "no painted outline feature"),
        (false, "not a polygon", "fail", "no polygon geometry"),
        (
            false,
            "missing layer",
            "notEvaluable",
            "no corresponding map layer",
        ),
        (false, "hand match not in gazetteer", "pass", ""),
        (false, "honour valid hand match", "pass", ""),
        (true, "country alias", "pass", ""),
        (false, "same sheet on two dashboards", "pass", ""),
    ] {
        let (mut input, mut capture, mut render) = setup();
        let coordinate_held = case.starts_with("coordinate-held");
        let verdict = matches!(
            case,
            "correct country fills"
                | "unknown witness shape"
                | "features swapped without changing rows"
                | "held outline failure"
                | "unreadable outlines"
        ) || case.starts_with("unsupported");
        let usual_marks = render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"]
            .as_array()
            .unwrap()
            .clone();
        let sheet = input
            .sheets
            .iter_mut()
            .find(|s| s.name == "Sales by Region")
            .unwrap();
        let query = sheet.query.clone();
        let use_default = matches!(case, "default country" | "bad default country");
        let areas = if case.starts_with("unsupported county") {
            vec!["counties/840.json"]
        } else if case.starts_with("unsupported metro") {
            vec!["metros/840.json"]
        } else {
            vec!["countries.json"]
        };
        sheet.chart.as_mut().unwrap().map = Some(
            serde_json::from_value(json!({
                "kind": "filled", "location": "place",
                "latitude": "latitude", "longitude": "longitude", "areas": areas
            }))
            .unwrap(),
        );
        let module = input.queries.iter_mut().find(|q| q.name == query).unwrap();
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == query)
            .unwrap();
        let usual_columns = fixture.columns.clone();
        let usual_rows = fixture.rows.clone();
        fixture.columns.clear();
        let fields = if state && !use_default {
            vec![("place", "State"), ("parent", "Country")]
        } else if use_default {
            vec![("place", "State")]
        } else if case.starts_with("unsupported county") {
            vec![("place", "County")]
        } else if case.starts_with("unsupported metro") {
            vec![("place", "CBSA")]
        } else {
            vec![("place", "Country")]
        };
        let sheet_plan = sheet.plan.as_mut().unwrap();
        if coordinate_held {
            sheet_plan.reference_lines.clear();
        }
        let plan = &mut sheet_plan.layers[0];
        plan.channels.clear();
        plan.detail.clear();
        if case == "written transparent" {
            plan.color = Some(serde_json::from_value(json!({"opacity":"0"})).unwrap());
        }
        let mut bases = Vec::new();
        for (key, name) in fields.iter().copied().chain([
            ("latitude", "Latitude (generated)"),
            ("longitude", "Longitude (generated)"),
        ]) {
            let mut field = module.fields[0].clone();
            field.key = key.into();
            field.column = key.into();
            field.tableau_id = format!("[geo].[{name}]");
            field.instance = NodeId::parse(&format!("inst:geo/{key}")).unwrap();
            if matches!(key, "place" | "parent") {
                let id = format!("fld:geo/{key}");
                plan.detail.push(field.instance.clone());
                plan.channels.push(rfm_ir::visual::ChannelBinding {
                    channel: rfm_ir::visual::Channel::Detail,
                    field: rfm_ir::visual::FieldUse {
                        field: NodeId::parse(&id).unwrap(),
                        instance: field.instance.clone(),
                        continuous: false,
                        role: rfm_ir::semantic::ViewRole::Dimension,
                    },
                });
                bases.push(json!({
                    "id": id, "datasource": "geo", "name": name, "kind": "physical",
                    "reachable": true, "geographicRole": name,
                }));
            }
            fixture.columns.push(key.into());
            module.fields.push(field);
        }
        let (rows, mut shapes) = if use_default {
            (
                vec![
                    vec![json!("Santa Cruz"), json!(-48.8), json!(-69.9)],
                    vec![json!("Santa Cruz"), json!(-48.8), json!(-69.9)],
                ],
                vec![&arg_state],
            )
        } else if state {
            (
                vec![
                    vec![
                        json!("Santa Cruz"),
                        json!("Argentina"),
                        json!(-48.8),
                        json!(-69.9),
                    ],
                    vec![
                        json!("Santa Cruz"),
                        json!("Bolivia"),
                        json!(-17.2),
                        json!(-61.5),
                    ],
                ],
                vec![&arg_state, &bol_state],
            )
        } else {
            (
                vec![
                    vec![json!("France"), json!(46.6), json!(2.4)],
                    vec![json!("Germany"), json!(51.1), json!(10.4)],
                ],
                vec![&france, &germany],
            )
        };
        fixture.rows = rows;
        if verdict {
            fixture.rows.extend([
                vec![json!("Argentina"), json!(-34.6), json!(-58.4)],
                vec![json!("United Kingdom"), json!(51.5), json!(-0.1)],
            ]);
            shapes.extend([&argentina, &britain]);
        }
        if matches!(
            case,
            "ambiguous place field" | "ambiguous parent field" | "unsupported county tie"
        ) {
            let copied = usize::from(case == "ambiguous parent field");
            let mut binding = plan.channels[copied].clone();
            binding.field.field = NodeId::parse("fld:geo/other").unwrap();
            binding.field.instance = NodeId::parse("inst:geo/other").unwrap();
            let mut base = bases[copied].clone();
            base["id"] = json!("fld:geo/other");
            bases.push(base);
            plan.channels.push(binding);
        }
        if case == "no place field" {
            plan.channels.clear();
        }
        if matches!(
            case,
            "missing detail column"
                | "null detail"
                | "uncaptured ordinary detail"
                | "uncaptured generated geometry"
        ) {
            let detail = NodeId::parse("inst:geo/detail").unwrap();
            plan.detail.push(detail.clone());
            if case != "missing detail column" {
                let mut field = module.fields[0].clone();
                field.instance = detail;
                field.key = "detail".into();
                field.column = "detail".into();
                if case == "uncaptured generated geometry" {
                    field.tableau_id = "[geo].[Geometry (generated)]".into();
                    sheet.chart.as_mut().unwrap().map.as_mut().unwrap().geometry =
                        Some("detail".into());
                }
                if case != "null detail" {
                    fixture.missing_columns.push("detail".into());
                }
                fixture.columns.push("detail".into());
                module.fields.push(field);
                for row in &mut fixture.rows {
                    row.push(Value::Null);
                }
            }
        }
        let duplicate_layer = matches!(
            case,
            "missing grain column"
                | "two grains"
                | "missing layer"
                | "unknown grain"
                | "duplicate grains"
        );
        if duplicate_layer {
            let spec = sheet.chart.as_mut().unwrap();
            spec.layers.push(spec.layers[0].clone());
            if matches!(case, "two grains" | "unknown grain" | "duplicate grains") {
                spec.grain = Some("grain".into());
                spec.layers[0].grain = Some(1);
                spec.layers[1].grain = Some(2);
                fixture.columns.push("grain".into());
                let mut field = module.fields[0].clone();
                field.key = "grain".into();
                field.column = "grain".into();
                field.tableau_id = "[geo].[grain]".into();
                field.instance = NodeId::parse("inst:geo/grain").unwrap();
                module.fields.push(field);
                fixture.rows[0].push(json!(1));
                fixture.rows[1].push(json!(2));
                if case == "unknown grain" {
                    fixture.rows[0][3] = json!(3);
                } else if case == "duplicate grains" {
                    spec.layers[1].grain = Some(1);
                }
            } else if case == "missing layer" {
                let map = spec.map.as_mut().unwrap();
                map.layers = serde_json::from_value(json!([{
                    "kind": "filled", "location": "place",
                    "latitude": "latitude", "longitude": "longitude"
                }]))
                .unwrap();
            }
        }
        if use_default {
            fixture.rows.truncate(1);
        }
        match case {
            "centroid outside correct outline" => fixture.rows[0][2] = json!(30.0),
            "normalized longitude" => fixture.rows[0][2] = json!(362.4),
            "unresolved place"
            | "unresolved unpainted"
            | "point fallback for unresolved place"
            | "duplicate mark for unresolved place"
            | "wrong outranks unresolved" => {
                fixture.rows[0][0] = json!("No such country");
            }
            "unresolved parent" => fixture.rows[0][1] = json!("No such country"),
            "blank parent" => fixture.rows[0][1] = Value::Null,
            "country alias" => fixture.rows[0][1] = json!("ARG"),
            "no bundled outline" => fixture.rows[0][0] = json!("Vatican City"),
            "one null axis" => fixture.rows[0][2] = Value::Null,
            "non-text place" => fixture.rows[0][0] = json!(true),
            "honour valid hand match" | "numeric place" => {
                let member = if case == "numeric place" {
                    json!(250)
                } else {
                    json!("invented member")
                };
                let key = member
                    .as_str()
                    .map_or_else(|| member.to_string(), str::to_owned);
                fixture.rows[0][0] = member;
                bases[0]["locationMatches"] = json!({ (key): "FRA" });
            }
            "hand match not in gazetteer" => {
                bases[0]["locationMatches"] = json!({"France":"invented hand match"});
            }
            _ => {}
        }
        fixture.columns.extend(usual_columns);
        for (row, old_row) in fixture.rows.iter_mut().zip(usual_rows) {
            row.extend(old_row);
        }
        if matches!(
            case,
            "unknown place" | "unknown point" | "unknown witness shape" | "mark for unknown row"
        ) {
            let mut row = fixture.rows[0].clone();
            row[0] = json!("Unknown place");
            if case != "unknown point" {
                row[0] = Value::Null;
            }
            if case != "unknown place" {
                row[1] = Value::Null;
                row[2] = Value::Null;
            }
            if case == "unknown witness shape" {
                let column = &module
                    .fields
                    .iter()
                    .find(|f| f.key == "sales")
                    .unwrap()
                    .column;
                let position = fixture.columns.iter().position(|c| c == column).unwrap();
                row[position] = Value::Null;
            }
            fixture.rows.push(row);
        }
        if matches!(
            case,
            "unknown state and country" | "mark for unknown state and country"
        ) {
            fixture.rows.push(vec![Value::Null; 4]);
        }
        if case == "point fallback for unresolved place" {
            fixture.rows.truncate(1);
        }
        if case == "all unknown" {
            for row in &mut fixture.rows {
                row[1] = Value::Null;
                row[2] = Value::Null;
            }
        }
        let mut items: Vec<Value> = fixture
            .rows
            .iter()
            .zip(shapes.iter().copied().chain(match case {
                "mark for unknown row" => Some(&france),
                "mark for unknown state and country" => Some(&arg_state),
                _ => None,
            }))
            .enumerate()
            .map(|(i, (row, shape))| {
                let mut datum: serde_json::Map<String, Value> = fixture
                    .columns
                    .iter()
                    .cloned()
                    .zip(row.iter().cloned())
                    .collect();
                if verdict {
                    datum.extend(usual_marks[i]["datum"].as_object().unwrap().clone());
                }
                datum.insert("__rfm_map_shape".into(), shape.clone());
                json!({ "datum": datum })
            })
            .collect();
        let mut mark_type = "shape";
        match case {
            "features swapped without changing rows"
            | "held outline failure"
            | "coordinate-held swapped outlines"
            | "same state name under different parents swapped" => {
                items[0]["datum"]["__rfm_map_shape"] = shapes[1].clone();
                items[1]["datum"]["__rfm_map_shape"] = shapes[0].clone();
            }
            "country painted for a state" => {
                items[0]["datum"]["__rfm_map_shape"] = argentina.clone();
            }
            "correct ID on other geometry containing the point" => {
                items[0]["datum"]["__rfm_map_shape"]["geometry"] = json!({
                    "type": "Polygon",
                    "coordinates": [[[-30,20],[-30,60],[30,60],[30,20],[-30,20]]]
                });
            }
            "known member dropped" => {
                items.pop();
            }
            "mark hidden" | "written transparent" => items[0]["hidden"] = json!("transparent"),
            "shape datum lost" => {
                items[0]["datum"]
                    .as_object_mut()
                    .unwrap()
                    .remove("__rfm_map_shape");
            }
            "point fallback" | "point fallback for unresolved place" => mark_type = "symbol",
            "ambiguous captured row" | "wrong outranks duplicate" => {
                fixture.rows.push(fixture.rows[0].clone());
                if case == "wrong outranks duplicate" {
                    items[1]["datum"]["__rfm_map_shape"] = france.clone();
                } else {
                    items.push(items[0].clone());
                }
            }
            "extra mark" | "duplicate mark for unresolved place" => items.push(items[0].clone()),
            "unresolved unpainted" => {
                items.remove(0);
            }
            "no bundled outline" => items[0]["datum"]["__rfm_map_shape"]["id"] = json!("336"),
            "all unknown" | "empty grain" => items.clear(),
            "not a feature" => items[0]["datum"]["__rfm_map_shape"]["type"] = json!("Collection"),
            "not a polygon" => {
                items[0]["datum"]["__rfm_map_shape"]["geometry"]["type"] = json!("Point")
            }
            "wrong outranks unresolved" => items[1]["datum"]["__rfm_map_shape"] = france.clone(),
            _ => {}
        }
        match case {
            "empty grain" => fixture.rows.clear(),
            "missing place column" => fixture.missing_columns.push("place".into()),
            "missing country column" => fixture.missing_columns.push("parent".into()),
            "missing coordinate column" => fixture.missing_columns.push("latitude".into()),
            "missing marks card" => sheet.plan = None,
            "missing fixture" => input.fixtures.retain(|f| f.query != query),
            "missing query" => input.queries.retain(|q| q.name != query),
            _ => {}
        }
        let chart = &mut render.dashboards[0].snapshot["charts"][0];
        chart["layers"][0]["markType"] = json!(mark_type);
        if coordinate_held {
            let source = capture
                .scenarios
                .iter_mut()
                .flat_map(|s| &mut s.sheets)
                .flat_map(|s| &mut s.worksheets)
                .find(|w| w.name == "Sales by Region")
                .unwrap();
            source.visual_specification = Some(VisualSpecCapture::Captured(
                serde_json::from_value(json!({
                    "rowFields": [{"name": "[geo].[Latitude (generated)]", "columnType": "continuous"}],
                    "columnFields": [{"name": "[geo].[Longitude (generated)]", "columnType": "continuous"}],
                    "activeMarksIndex": 0,
                    "marks": [{"primitiveType": "map", "encodings": [{
                        "channel": "detail", "field": {"name": "[geo].[Country]"}
                    }]}],
                }))
                .unwrap(),
            ));
            let x = binding("x", "longitude", "continuous");
            let y = binding("y", "latitude", "continuous");
            let place = binding("detail", "place", "discrete");
            chart["grammar"] = json!({
                "rows": [shelf("latitude", "continuous", "measure")],
                "columns": [shelf("longitude", "continuous", "measure")],
                "layers": [{"mark": "map", "encodings": [place.clone()]}],
                "panes": [{"row": 0, "column": 0, "x": x.clone(), "y": y.clone(),
                    "marks": [{"layer": 0, "mark": "map", "encodings": [x, y, place]}],
                }],
                "references": [],
            });
            chart["layers"].as_array_mut().unwrap().truncate(1);
            for item in &mut items {
                let lat = &mut item["datum"]["latitude"];
                *lat = json!(lat.as_f64().unwrap() + 1.0);
            }
        }
        if case == "undrawn map" {
            chart["status"] = json!("unrendered");
        }
        if case == "two grains" {
            let mut second = chart["layers"][0].clone();
            second["name"] = json!(format!("{}1_0_marks", rfm_layer_prefix()));
            second["items"] = json!([items.pop().unwrap()]);
            chart["layers"].as_array_mut().unwrap().push(second);
        }
        chart["layers"][0]["items"] = json!(items);
        if case == "same sheet on two dashboards" {
            let mut other = render.dashboards[0].clone();
            other.dashboard = "Second dashboard".into();
            render.dashboards.push(other);
        }
        bases.sort_by_key(|field| field["id"].as_str().unwrap().to_owned());
        let default = if case == "bad default country" {
            "No such country"
        } else {
            "Argentina"
        };
        let model = serde_json::from_value(json!({
            "workbook": input.workbook, "datasources": if use_default {
                json!([{"id":"ds:geo","name":"geo","defaultCountry":default,"isParameters":false}])
            } else { json!([]) }, "fields": bases,
            "instances": [], "filters": [], "worksheets": [], "actions": [],
        }))
        .unwrap();
        let mut packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
        if case == "unreadable outlines" {
            packages.push("not-a-packages-directory");
        }
        let input_without_fill = {
            let mut other = input.clone();
            other
                .sheets
                .iter_mut()
                .find(|s| s.query == query)
                .unwrap()
                .chart
                .as_mut()
                .unwrap()
                .map = None;
            other
        };
        let base_sheet = g4a(&input_without_fill, Some(&capture), &render);
        if case == "correct country fills" {
            assert_eq!(
                serde_json::to_value(g4a_with_geography(
                    &input_without_fill,
                    Some(&capture),
                    &render,
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                    Some((&model, packages.as_path())),
                ))
                .unwrap(),
                serde_json::to_value(&base_sheet).unwrap(),
                "a non-fill must be unchanged and have no paintedOutlines",
            );
            assert!(
                worksheet(&base_sheet, "Sales by Region")
                    .painted_outlines
                    .is_empty()
            );
            let sheet = input.sheets.iter().find(|s| s.query == query).unwrap();
            let no_gazetteer = rfm_geo::gazetteer::Gazetteer::parse("header\nnot a record").ok();
            assert!(no_gazetteer.is_none());
            let unavailable = super::outline::Reference::new(Some((&model, packages.as_path())))
                .check_with_gazetteer(
                    &input,
                    sheet,
                    &[("Overview", &render.dashboards[0].snapshot["charts"][0])],
                    no_gazetteer.as_ref(),
                );
            assert_eq!(unavailable[0].outcome, GateOutcome::NotEvaluable);
            assert!(!unavailable[0].not_checked);
            assert_eq!(
                unavailable[0].details,
                ["the bundled gazetteer could not be read"]
            );
        }
        let held = if case == "held outline failure" {
            BTreeMap::from([(query.clone(), ("rowLimited".into(), "reference".into()))])
        } else {
            BTreeMap::new()
        };
        let coordinates = if coordinate_held {
            BTreeMap::from([(
                query.clone(),
                GeneratedCoordinates {
                    axes: [
                        ("latitude".into(), "[geo].[lat]".into()),
                        ("longitude".into(), "[geo].[lon]".into()),
                    ],
                },
            )])
        } else {
            BTreeMap::new()
        };
        let report = g4a_with_geography(
            &input,
            Some(&capture),
            &render,
            &held,
            &coordinates,
            (case != "missing geography" && !case.ends_with("without model"))
                .then_some((&model, packages.as_path())),
        );
        let observed = serde_json::to_value(worksheet(&report, "Sales by Region")).unwrap();
        if coordinate_held
            && (observed["outcome"] != "notEvaluable"
                || observed["notEvaluable"]["reason"] != "generatedCoordinateNotCompared")
        {
            failures.push(format!(
                "{case}: expected the coordinate hold, found {observed}"
            ));
        }
        let check = &observed["paintedOutlines"][usize::from(case == "missing layer")];
        if check["outcome"] != expected || !check["details"].to_string().contains(why) {
            failures.push(format!(
                "{case}: expected {expected} ({why}), found {check}"
            ));
        }
        if matches!(
            case,
            "unknown place"
                | "unknown point"
                | "unknown witness shape"
                | "unknown state and country"
                | "mark for unknown state and country"
        ) && check["unknown"] != 1
        {
            failures.push(format!("{case}: expected one unknown, found {check}"));
        }
        if case == "unknown witness shape"
            && (check["expected"] != 4 || check["rendered"] != 4 || check["matched"] != 4)
        {
            failures.push(format!(
                "{case}: expected five captured rows and four verified marks, found {check}"
            ));
        }
        if case == "unknown state and country"
            && (check["expected"] != 2 || check["rendered"] != 2 || check["matched"] != 2)
        {
            failures.push(format!(
                "{case}: expected three captured rows and two verified marks, found {check}"
            ));
        }
        if case == "two grains" && observed["paintedOutlines"][1]["matched"] != 1 {
            failures.push(format!(
                "{case}: expected both grains matched, found {observed}"
            ));
        }
        if case == "same sheet on two dashboards"
            && (check["dashboard"] != "Overview"
                || observed["paintedOutlines"][1]["dashboard"] != "Second dashboard")
        {
            failures.push(format!(
                "{case}: expected distinct dashboard names, found {observed}"
            ));
        }
        let not_checked = case.starts_with("unsupported")
            || matches!(
                case,
                "missing grain column" | "missing layer" | "all unknown"
            );
        if (check["notChecked"] == true) != not_checked {
            failures.push(format!("{case}: expected not checked, found {check}"));
        }
        if verdict {
            let wanted = if not_checked {
                "pass"
            } else if case == "held outline failure" {
                "notEvaluable"
            } else {
                expected
            };
            if worksheet(&base_sheet, "Sales by Region").outcome != GateOutcome::Pass
                || observed["outcome"] != wanted
            {
                failures.push(format!("{case}: baseline should pass and fill should {wanted}, found {:?} and {observed}", worksheet(&base_sheet, "Sales by Region")));
            }
            if case == "unreadable outlines"
                && observed["notEvaluable"]["reason"] != "paintedOutlineUndecided"
            {
                failures.push(format!("{case}: wrong sheet reason: {observed}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn painted_outline_requires_interior_not_hole_or_boundary() {
    let rings = vec![
        vec![[0., 0.], [8., 0.], [8., 8.], [0., 8.], [0., 0.]],
        vec![[2., 2.], [6., 2.], [6., 6.], [2., 6.], [2., 2.]],
    ];
    let interior = |x, y| outline::interior(&rings, [x, y]);
    assert!(interior(1., 1.), "inside the shell");
    assert!(!interior(4., 4.), "inside a hole");
    assert!(!interior(2., 4.), "on the hole boundary");
    assert!(!interior(0., 4.), "on the outer boundary");
}

#[test]
fn g4a_compares_the_points_bound_to_marks() {
    let (input, capture, mut render) = setup();
    let items = render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"]
        .as_array_mut()
        .expect("items");
    items.pop();
    items[0]["datum"]["sales"] = json!(1.5);
    let report = g4a(&input, Some(&capture), &render);
    let data = &worksheet(&report, "Sales by Region").data[0];
    assert_eq!(data.outcome, GateOutcome::Fail);
    assert_eq!((data.expected, data.rendered), (4, 3));
    assert_eq!(data.fields, vec!["region".to_owned(), "sales".to_owned()]);
    assert_eq!(
        data.missing,
        vec![
            vec![json!("Central"), json!(501_240.25)],
            vec![json!("West"), json!(725_458)],
        ]
    );
    assert_eq!(data.extra, vec![vec![json!("Central"), json!(1.5)]]);
}

#[test]
fn g4a_holds_a_worksheet_whose_rows_g1_does_not_judge_unless_its_binding_differs() {
    let (input, capture, mut render) = setup();
    let query = |name: &str| {
        input
            .sheets
            .iter()
            .find(|s| s.name == name)
            .expect("sheet")
            .query
            .clone()
    };
    let held: BTreeMap<String, (String, String)> = ["Sales by Region", "Monthly Sales"]
        .into_iter()
        .map(|name| {
            (
                query(name),
                ("clockStale".to_owned(), "the plan differs".to_owned()),
            )
        })
        .collect();
    let report = g4a_with(&input, Some(&capture), &render, &held);
    let sheet = worksheet(&report, "Sales by Region");
    assert_eq!(
        sheet.outcome,
        GateOutcome::NotEvaluable,
        "a pass is held too"
    );
    let why = sheet.not_evaluable.as_ref().expect("a reason");
    assert_eq!(why.reason, AppNotEvaluableReason::ReferenceUndecided);
    assert!(
        why.message.contains("clockStale: the plan differs"),
        "{why:?}"
    );

    // Points that differ from Tableau's rows: held, with what was found.
    render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"]
        .as_array_mut()
        .expect("items")
        .pop();
    // A channel bound to another field does not rest on rows: it still fails.
    render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0]["encodings"][0]["field"] =
        json!("sales");
    let report = g4a_with(&input, Some(&capture), &render, &held);
    let sheet = worksheet(&report, "Sales by Region");
    assert_eq!(sheet.outcome, GateOutcome::NotEvaluable);
    assert_eq!(sheet.data[0].outcome, GateOutcome::Fail, "kept as found");
    let message = &sheet.not_evaluable.as_ref().expect("a reason").message;
    assert!(
        message.contains("binds 3 points of 4 expected"),
        "{message}"
    );
    assert_eq!(
        worksheet(&report, "Monthly Sales").outcome,
        GateOutcome::Fail
    );
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(
        g4a(&input, Some(&capture), &render).outcome,
        GateOutcome::Fail
    );
}

#[test]
fn g4a_names_each_side_past_two_pixels_inside_the_zone_frame() {
    let (mut input, capture, mut render) = setup();
    let zone = input.dashboards[0]
        .zones
        .iter_mut()
        .find(|z| z.dom_id == "sales-by-region")
        .unwrap();
    zone.frame = serde_json::from_value(json!({
        "margin": { "left": 4, "top": 0, "right": 8, "bottom": 0 },
        "padding": { "left": 5, "top": 0, "right": 12, "bottom": 0 },
        "border": { "style": "solid", "width": 2 },
    }))
    .unwrap();
    // Inner x=[11,318]; the pane is deliberately too tall.
    for (x, width, expected) in [
        (9.0, 311.0, &[][..]),
        (8.0, 310.0, &["left"][..]),
        (11.0, 310.0, &["right"][..]),
        (8.0, 313.0, &["left", "right"][..]),
    ] {
        render.dashboards[0].evidence = json!({ "plots": [zone_plot(x, width)] });
        let report = g4a(&input, Some(&capture), &render);
        let sheet = worksheet(&report, "Sales by Region");
        let found: Vec<&str> = sheet
            .disagreements
            .iter()
            .map(|d| {
                assert_eq!(d.kind, G4aDisagreementKind::ChartOutsideZone);
                assert!(d.tableau.is_none());
                d.rendered.as_deref().unwrap()
            })
            .collect();
        assert_eq!(
            found,
            expected
                .iter()
                .map(|side| format!(
                    "3 px past the {side} edge of zone sales-by-region (307 px inside) on Overview"
                ))
                .collect::<Vec<_>>()
        );
        let outcome = if expected.is_empty() {
            GateOutcome::Pass
        } else {
            GateOutcome::Fail
        };
        assert_eq!(sheet.outcome, outcome);
        assert_eq!(report.outcome, outcome);
        assert!(sheet.not_evaluable.is_none());
        assert_eq!(
            (
                sheet.data[0].outcome,
                sheet.data[0].expected,
                sheet.data[0].rendered
            ),
            (GateOutcome::Pass, 4, 4)
        );
    }
}

fn zone_plot(x: f64, width: f64) -> Value {
    json!({
        "chart": "sales-by-region",
        "zone": "sales-by-region",
        "rect": rect(x, 220.0, width, 600.0),
    })
}

#[test]
fn g4a_names_the_wide_second_placement_even_where_g1_holds() {
    let (mut input, capture, mut render) = setup();
    let mut second = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.dom_id == "sales-by-region")
        .unwrap()
        .clone();
    second.dom_id = "narrow-placement".into();
    second.rect.width = 100;
    input.dashboards[1].zones.push(second);
    let mut wide = zone_plot(0.0, 103.0);
    wide["zone"] = json!("narrow-placement");
    render.dashboards[0].evidence = json!({ "plots": [zone_plot(0.0, 340.0)] });
    render.dashboards[1].evidence = json!({ "plots": [wide] });
    let held = BTreeMap::from([(
        "sales-by-region".to_owned(),
        ("clockStale".to_owned(), "the plan differs".to_owned()),
    )]);
    let report = g4a_with(&input, Some(&capture), &render, &held);
    let sheet = worksheet(&report, "Sales by Region");
    assert_eq!(report.outcome, GateOutcome::Fail);
    assert_eq!(sheet.outcome, GateOutcome::Fail);
    assert!(sheet.not_evaluable.is_none());
    assert_eq!(sheet.disagreements.len(), 1);
    assert_eq!(
        sheet.disagreements[0].kind,
        G4aDisagreementKind::ChartOutsideZone
    );
    assert_eq!(
        sheet.disagreements[0].rendered.as_deref(),
        Some("3 px past the right edge of zone narrow-placement (100 px inside) on Details")
    );
}

#[test]
fn g4a_fails_a_chart_outside_its_zone_whatever_it_found_before() {
    let (input, capture, mut render) = line_chart_not_captured();
    let before = g4a(&input, Some(&capture), &render);
    let lines = worksheet(&before, "Monthly Sales");
    assert_eq!(lines.outcome, GateOutcome::NotEvaluable);
    assert!(lines.not_evaluable.is_some());
    // The zone's room is x=[340,840].
    render.dashboards[0].evidence = json!({ "plots": [{
        "chart": "monthly-sales",
        "zone": "monthly-sales",
        "rect": rect(340.0, 84.0, 510.0, 600.0),
    }] });
    let after = g4a(&input, Some(&capture), &render);
    let lines = worksheet(&after, "Monthly Sales");
    assert_eq!(lines.outcome, GateOutcome::Fail);
    assert!(lines.not_evaluable.is_none());
    assert_eq!(after.outcome, GateOutcome::Fail);

    let (input, capture, mut render) = setup();
    render.dashboards[0].snapshot["charts"][0]["grammar"]["layers"][0]["mark"] = json!("circle");
    let before = worksheet(&g4a(&input, Some(&capture), &render), "Sales by Region").clone();
    assert_eq!(before.outcome, GateOutcome::Fail);
    assert!(!before.disagreements.is_empty());
    render.dashboards[0].evidence = json!({ "plots": [zone_plot(0.0, 350.0)] });
    let after = worksheet(&g4a(&input, Some(&capture), &render), "Sales by Region").clone();
    assert_eq!(after.outcome, GateOutcome::Fail);
    let (last, others) = after.disagreements.split_last().unwrap();
    assert_eq!(others, before.disagreements);
    assert_eq!(last.kind, G4aDisagreementKind::ChartOutsideZone);
}

#[test]
fn g4a_measures_every_placement_in_the_zone_of_its_own_page() {
    let (mut input, capture, mut render) = setup();
    let mut second = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.dom_id == "sales-by-region")
        .unwrap()
        .clone();
    second.rect.width = 100;
    input.dashboards[1].zones.push(second);
    for (first, second, expected) in [
        (340.0, 100.0, &[][..]),
        // Just past the tolerance; the evidence is in hundredths of a pixel.
        (342.01, 102.0, &["Overview"][..]),
        (342.0, 102.01, &["Details"][..]),
        (350.0, 110.0, &["Overview", "Details"][..]),
    ] {
        render.dashboards[0].evidence = json!({ "plots": [zone_plot(0.0, first)] });
        render.dashboards[1].evidence = json!({ "plots": [zone_plot(0.0, second)] });
        let report = g4a(&input, Some(&capture), &render);
        let found: Vec<&str> = worksheet(&report, "Sales by Region")
            .disagreements
            .iter()
            .map(|d| {
                d.rendered
                    .as_deref()
                    .unwrap()
                    .rsplit_once(" on ")
                    .unwrap()
                    .1
            })
            .collect();
        assert_eq!(found, expected, "{first} and {second}");
    }
}

#[test]
fn g4a_judges_a_zone_with_two_pixels_of_room_inside_its_frame() {
    let (mut input, capture, mut render) = setup();
    let zone = input.dashboards[0]
        .zones
        .iter()
        .position(|z| z.dom_id == "sales-by-region")
        .unwrap();
    input.dashboards[0].zones[zone].frame = serde_json::from_value(json!({
        "margin": { "left": 0, "top": 3, "right": 0, "bottom": 4 },
        "padding": { "left": 0, "top": 5, "right": 0, "bottom": 6 },
        "border": { "style": "solid", "width": 2 },
    }))
    .unwrap();
    // The frame takes 22 px of the height and 4 of the width.
    for (width, height, judged) in [
        (340, 23, false),
        (340, 24, true),
        (5, 476, false),
        (6, 476, true),
    ] {
        input.dashboards[0].zones[zone].rect.width = width;
        input.dashboards[0].zones[zone].rect.height = height;
        render.dashboards[0].evidence = json!({ "plots": [zone_plot(2.0, 400.0)] });
        let report = g4a(&input, Some(&capture), &render);
        let sheet = worksheet(&report, "Sales by Region");
        let named = sheet
            .disagreements
            .iter()
            .any(|d| d.kind == G4aDisagreementKind::ChartOutsideZone);
        assert_eq!(named, judged, "{width} x {height}");
    }
}

#[test]
fn g4a_does_not_judge_collapsed_or_unmeasured_placements() {
    let (mut input, capture, mut render) = setup();
    let zone = input.dashboards[0]
        .zones
        .iter()
        .position(|z| z.dom_id == "sales-by-region")
        .unwrap();
    let box_ = input.dashboards[0].zones[zone].rect;
    let mut other_chart = zone_plot(-10.0, 365.0);
    other_chart["chart"] = json!("not-this-chart");
    let mut other_zone = zone_plot(-10.0, 365.0);
    other_zone["zone"] = json!("not-this-zone");
    let mut unreadable = zone_plot(-10.0, 365.0);
    unreadable["rect"]["width"] = Value::Null;
    for (width, height, evidence) in [
        (
            1,
            box_.height,
            json!({ "plots": [zone_plot(-10.0, 365.0)] }),
        ),
        (box_.width, 1, json!({ "plots": [zone_plot(-10.0, 365.0)] })),
        (box_.width, box_.height, Value::Null),
        (
            box_.width,
            box_.height,
            json!({ "plots": [other_chart, other_zone, unreadable] }),
        ),
    ] {
        input.dashboards[0].zones[zone].rect.width = width;
        input.dashboards[0].zones[zone].rect.height = height;
        render.dashboards[0].evidence = Value::Null;
        let baseline = g4a(&input, Some(&capture), &render);
        render.dashboards[0].evidence = evidence;
        let report = g4a(&input, Some(&capture), &render);
        let sheet = worksheet(&report, "Sales by Region");
        let before = worksheet(&baseline, "Sales by Region");
        assert_eq!(sheet.disagreements.len(), before.disagreements.len());
        assert_eq!(sheet.outcome, before.outcome);
    }
}

#[test]
fn g4a_leaves_a_map_that_fills_its_zone_unchanged() {
    let (mut input, capture, mut render) = setup();
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "sales-by-region")
        .unwrap();
    as_map(sheet);
    let zone = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.dom_id == "sales-by-region")
        .unwrap();
    let before = g4a(&input, Some(&capture), &render);
    render.dashboards[0].evidence = json!({ "plots": [{
        "chart": "sales-by-region",
        "zone": zone.dom_id,
        "rect": zone.rect,
    }] });
    let after = g4a(&input, Some(&capture), &render);
    assert_eq!(
        serde_json::to_value(worksheet(&after, "Sales by Region")).unwrap(),
        serde_json::to_value(worksheet(&before, "Sales by Region")).unwrap()
    );
}

#[test]
fn missing_app_evidence_is_silent_in_g4a_and_named_in_g4c() {
    let (input, capture, mut render, tableau) = evidence_setup();
    render.dashboards[0].evidence = Value::Null;
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Sales by Region");
    assert_eq!(sheet.outcome, GateOutcome::Pass);
    assert!(sheet.disagreements.is_empty());

    let report = g4c(&input, &render, &view(tableau));
    let why = report.dashboards[0].not_evaluable.as_ref().unwrap();
    assert_eq!(why.reason, AppNotEvaluableReason::NoRender);
    assert_eq!(why.message, "the app's rendered-view evidence was not read");
}

#[test]
fn g4a_does_not_count_a_mark_no_viewer_sees_as_drawn() {
    let (input, capture, mut render) = setup();
    render.dashboards[0].evidence = json!({ "plots": [zone_plot(0.0, 340.0)] });
    let marks = &mut render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"];
    marks[0]["hidden"] = Value::Null;
    marks[1]["hidden"] = Value::Null;
    let report = g4a(&input, Some(&capture), &render);
    let data = &worksheet(&report, "Sales by Region").data[0];
    assert_eq!(
        (data.outcome, data.rendered, data.hidden),
        (GateOutcome::Pass, 4, 0),
        "a snapshot that says every mark is seen"
    );

    // The app's own element over a bar, or a bar made transparent: the point is not drawn.
    let marks = &mut render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"];
    marks[0]["hidden"] = json!("covered");
    marks[3]["hidden"] = json!("transparent");
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Sales by Region");
    assert!(sheet.disagreements.is_empty());
    let data = &sheet.data[0];
    assert_eq!(data.outcome, GateOutcome::Fail);
    assert_eq!((data.expected, data.rendered, data.hidden), (4, 2, 2));
    assert_eq!(
        data.missing,
        vec![
            vec![json!("Central"), json!(501_240.25)],
            vec![json!("West"), json!(725_458)],
        ]
    );
    assert!(data.extra.is_empty());

    // A card the workbook itself draws fully transparent (opacity 0, as for labels placed with
    // no mark showing): its transparent marks are drawn as written; a covered one is still not.
    let mut input = input;
    let sheet = input
        .sheets
        .iter()
        .position(|s| s.name == "Sales by Region")
        .unwrap();
    for card in &mut input.sheets[sheet].plan.as_mut().unwrap().layers {
        card.color = Some(serde_json::from_value(json!({ "opacity": "0" })).unwrap());
    }
    let report = g4a(&input, Some(&capture), &render);
    let data = &worksheet(&report, "Sales by Region").data[0];
    assert_eq!((data.expected, data.rendered, data.hidden), (4, 3, 1));
    assert_eq!(
        data.missing,
        vec![vec![json!("Central"), json!(501_240.25)]]
    );

    // An image with no visible pixels excuses only the transparent mark, not the covered one.
    let mut blank = input.clone();
    for card in &mut blank.sheets[sheet].plan.as_mut().unwrap().layers {
        card.color = None;
    }
    let counts = |input: &AppInput| {
        let report = g4a(input, Some(&capture), &render);
        let data = &worksheet(&report, "Sales by Region").data[0];
        (data.expected, data.rendered, data.hidden)
    };
    assert_eq!(counts(&blank), (4, 2, 2));
    for layer in &mut blank.sheets[sheet].chart.as_mut().unwrap().layers {
        layer.blank_shape = true;
    }
    assert_eq!(counts(&blank), (4, 3, 1));
    // Only its own card: a blank image on another card of the chart excuses nothing here.
    let chart = blank.sheets[sheet].chart.as_mut().unwrap();
    let mut other = chart.layers[0].clone();
    other.plan_layer = 1;
    chart.layers[0].blank_shape = false;
    chart.layers.push(other);
    assert_eq!(counts(&blank), (4, 2, 2));
    // Nor when the second card draws the marks and the first one's image is blank.
    let chart = blank.sheets[sheet].chart.as_mut().unwrap();
    chart.layers.swap(0, 1);
    let mut second = render.clone();
    let drawn = &mut second.dashboards[0].snapshot["charts"][0];
    drawn["layers"][0]["name"] = json!("rfm_layer_1_2_marks");
    drawn["grammar"]["panes"][0]["marks"][0]["layer"] = json!(1);
    let card = drawn["grammar"]["layers"][0].clone();
    drawn["grammar"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(card);
    let report = g4a(&blank, Some(&capture), &second);
    let data = &worksheet(&report, "Sales by Region").data[1];
    assert_eq!((data.expected, data.rendered, data.hidden), (4, 2, 2));

    // A mark the probe judges by a label drawn wholly outside the chart: hidden, even on a card
    // drawn transparent as written (only "transparent" is exempt).
    render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"][3]["hidden"] =
        json!("clipped");
    let report = g4a(&input, Some(&capture), &render);
    let data = &worksheet(&report, "Sales by Region").data[0];
    assert_eq!((data.expected, data.rendered, data.hidden), (4, 2, 2));
}

#[test]
fn g4a_counts_only_bars_with_extent_or_an_intentionally_empty_length() {
    let cases = [
        ("no thickness", "rect", [50., 0.], 20., false, false, true),
        (
            "zero value but no thickness",
            "rect",
            [0., 0.],
            0.,
            false,
            false,
            true,
        ),
        (
            "zero value length",
            "rect",
            [0., 4.],
            0.,
            false,
            false,
            false,
        ),
        (
            "lost nonzero length",
            "rect",
            [0., 4.],
            20.,
            false,
            false,
            true,
        ),
        (
            "zero Gantt duration",
            "rect",
            [0., 4.],
            20.,
            true,
            false,
            false,
        ),
        (
            "authored transparent",
            "rect",
            [0., 0.],
            20.,
            false,
            true,
            false,
        ),
        ("symbol", "symbol", [0., 0.], 20., false, false, false),
        ("line", "line", [0., 0.], 20., false, false, false),
        ("text", "text", [0., 0.], 20., false, false, false),
        (
            "fractional extent",
            "rect",
            [0.01, 4.],
            20.,
            false,
            false,
            false,
        ),
    ];
    for (case, mark, [width, height], value, zero_duration, transparent, hidden) in cases {
        let (mut input, capture, mut render) = setup();
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "sales-by-region")
            .unwrap();
        let sales = fixture
            .columns
            .iter()
            .position(|c| c == "[SUM(Sales)]")
            .unwrap();
        fixture.rows[0][sales] = json!(value);
        // A numeric zero on the discrete axis is a category, not a length.
        fixture.rows[0][0] = json!(0);
        if zero_duration {
            let query = input
                .queries
                .iter_mut()
                .find(|q| q.name == fixture.query)
                .unwrap();
            let mut duration = query
                .fields
                .iter()
                .find(|f| f.key == "sales")
                .unwrap()
                .clone();
            duration.key = "duration".to_owned();
            duration.column = "duration".to_owned();
            query.fields.push(duration);
            fixture.columns.push("duration".to_owned());
            for row in &mut fixture.rows {
                row.push(json!(0));
            }
        }
        if transparent {
            input
                .sheets
                .iter_mut()
                .find(|s| s.name == "Sales by Region")
                .unwrap()
                .plan
                .as_mut()
                .unwrap()
                .layers[0]
                .color = Some(serde_json::from_value(json!({ "opacity": "0" })).unwrap());
        }
        let chart = &mut render.dashboards[0].snapshot["charts"][0];
        let layer = &mut chart["layers"][0];
        layer["markType"] = json!(mark);
        layer["items"][0]["datum"]["sales"] = json!(value);
        layer["items"][0]["datum"]["region"] = json!(0);
        layer["items"][0]["bounds"] = json!({ "width": width, "height": height });
        if transparent {
            layer["items"][0]["hidden"] = json!("transparent");
        }
        if zero_duration {
            for item in layer["items"].as_array_mut().unwrap() {
                item["datum"]["duration"] = json!(0);
            }
            chart["grammar"]["panes"][0]["marks"][0]["encodings"]
                .as_array_mut()
                .unwrap()
                .push(binding("size", "duration", "continuous"));
        }
        let report = g4a(&input, Some(&capture), &render);
        let data = &worksheet(&report, "Sales by Region").data[0];
        let count = u64::from(hidden);
        assert_eq!(
            (data.expected, data.rendered, data.hidden),
            (4, 4 - count, count),
            "{case}"
        );
        assert_eq!(
            data.outcome,
            if hidden {
                GateOutcome::Fail
            } else {
                GateOutcome::Pass
            },
            "{case}"
        );
    }
}

#[test]
fn g4a_judges_extent_on_either_axis_and_leaves_an_unjudged_layer_unjudged() {
    // The first `lost` bars of four at `value`, with these bounds: what is drawn and hidden.
    let count = |axis: &str,
                 value: f64,
                 [width, height]: [f64; 2],
                 size: Option<f64>,
                 lost: usize,
                 known: bool| {
        let (mut input, capture, mut render) = setup();
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "sales-by-region")
            .unwrap();
        let sales = "[SUM(Sales)]";
        let column = fixture.columns.iter().position(|c| c == sales).unwrap();
        let chart = &mut render.dashboards[0].snapshot["charts"][0];
        for i in 0..lost {
            fixture.rows[i][column] = json!(value);
            let item = &mut chart["layers"][0]["items"][i];
            item["datum"]["sales"] = json!(value);
            item["bounds"] = json!({ "width": width, "height": height });
        }
        if !known {
            fixture.missing_columns.push(sales.to_owned());
        }
        let encodings = &mut chart["grammar"]["panes"][0]["marks"][0]["encodings"];
        if axis == "y" {
            *encodings = json!([
                binding("x", "region", "discrete"),
                binding("y", "sales", "continuous"),
            ]);
        }
        if let Some(size) = size {
            let query = input
                .queries
                .iter_mut()
                .find(|q| q.name == fixture.query)
                .unwrap();
            let mut field = query
                .fields
                .iter()
                .find(|f| f.key == "sales")
                .unwrap()
                .clone();
            field.key = "duration".to_owned();
            field.column = "duration".to_owned();
            query.fields.push(field);
            fixture.columns.push("duration".to_owned());
            for row in &mut fixture.rows {
                row.push(json!(size));
            }
            encodings
                .as_array_mut()
                .unwrap()
                .push(binding("size", "duration", "continuous"));
            for item in chart["layers"][0]["items"].as_array_mut().unwrap() {
                item["datum"]["duration"] = json!(size);
            }
        }
        let report = g4a(&input, Some(&capture), &render);
        let data = &worksheet(&report, "Sales by Region").data[0];
        (data.rendered, data.hidden, data.outcome)
    };
    let (seen, hidden) = ((4, 0, GateOutcome::Pass), (3, 1, GateOutcome::Fail));
    for (case, axis, value, bounds, size, expected) in [
        ("a column of a zero value", "y", 0., [4., 0.], None, seen),
        (
            "a column that lost its length",
            "y",
            20.,
            [4., 0.],
            None,
            hidden,
        ),
        (
            "a bar below zero that lost its length",
            "x",
            -20.,
            [0., 4.],
            None,
            hidden,
        ),
        (
            "a zero column with no thickness",
            "y",
            0.,
            [0., 0.],
            None,
            hidden,
        ),
        ("under half a pixel", "x", 20., [0.4, 4.], None, seen),
        (
            "under half a pixel by nothing",
            "x",
            20.,
            [0.4, 0.],
            None,
            hidden,
        ),
        (
            "a Gantt mark of no duration on a column",
            "y",
            20.,
            [4., 0.],
            Some(0.),
            seen,
        ),
        // Its start is zero and its length is not: the start's axis alone may be empty.
        (
            "a Gantt mark at zero by nothing",
            "x",
            0.,
            [0.4, 0.],
            Some(0.02),
            hidden,
        ),
        (
            "a Gantt mark that lost its length",
            "x",
            20.,
            [0., 4.],
            Some(0.02),
            hidden,
        ),
    ] {
        assert_eq!(
            count(axis, value, bounds, size, 1, true),
            expected,
            "{case}"
        );
    }
    // No bar has thickness: none is drawn.
    assert_eq!(
        count("x", 20., [50., 0.], None, 4, true),
        (0, 4, GateOutcome::Fail)
    );
    // The capture lacks the bars' values: a hidden bar is counted, and nothing is judged.
    assert_eq!(
        count("x", 20., [50., 0.], None, 1, false),
        (3, 1, GateOutcome::NotEvaluable)
    );
}

#[test]
fn g4a_does_not_count_a_reference_no_viewer_sees_as_drawn() {
    let (input, capture, mut render) = setup();
    let layers = render.dashboards[0].snapshot["charts"][0]["layers"]
        .as_array_mut()
        .unwrap();
    let line = layers
        .iter_mut()
        .find(|l| l["name"] == "rfm_ref_line_0_1_marks")
        .unwrap();
    line["items"][0]["hidden"] = json!("transparent");
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Sales by Region");
    let average = sheet
        .references
        .iter()
        .find(|r| r.rendered == 0)
        .expect("the hidden line is not drawn");
    assert_eq!((average.outcome, average.expected), (GateOutcome::Fail, 1));
    let name = average.reference.clone();

    // The workbook's own line is transparent (a stroke whose alpha is 0, written as Tableau
    // writes a line kept only to stretch the axis): the transparent line is drawn as written.
    let mut input = input;
    let sheet = input
        .sheets
        .iter()
        .position(|s| s.name == "Sales by Region")
        .unwrap();
    for line in &mut input.sheets[sheet].plan.as_mut().unwrap().reference_lines {
        line.style.stroke_color = Some("#00000000".to_owned());
    }
    let report = g4a(&input, Some(&capture), &render);
    let sheet = worksheet(&report, "Sales by Region");
    let line = sheet
        .references
        .iter()
        .find(|r| r.reference == name)
        .unwrap();
    assert_eq!((line.outcome, line.rendered), (GateOutcome::Pass, 1));
}

/// Lines of the region chart's zone outside its rows: its axis's two.
const REGION_CHROME: i64 = 2;

/// The region chart's zone (unframed) made to hold `held` rows of a table.
fn hold(input: &mut AppInput, held: i64) {
    let zone = input
        .dashboards
        .iter_mut()
        .flat_map(|d| d.zones.iter_mut())
        .find(|z| z.dom_id == "sales-by-region")
        .expect("zone");
    zone.rect.height = held * DEFAULT_ROW_HEIGHT + REGION_CHROME * HEADER_LINE_HEIGHT;
}

/// The region chart as a scrolling table under `window`, its zone holding two rows, drawing the
/// marks of only the regions `drawn`; `edit` changes the assembly input first.
fn windowed(window: Value, drawn: &[&str], edit: impl FnOnce(&mut AppInput)) -> G4aWorksheet {
    let (mut input, capture, mut render) = setup();
    hold(&mut input, 2);
    edit(&mut input);
    let chart = chart(&mut render, "sales-by-region");
    for layer in chart["layers"].as_array_mut().expect("layers") {
        if let Some(items) = layer["items"].as_array_mut() {
            items.retain(|item| {
                item["datum"]["region"]
                    .as_str()
                    .is_none_or(|r| drawn.contains(&r))
            });
        }
    }
    chart["window"] = window;
    let report = g4a(&input, Some(&capture), &render);
    worksheet(&report, "Sales by Region").clone()
}

/// The window disagreements of a worksheet, as (what, Tableau, rendered).
fn window_disagreements(sheet: &G4aWorksheet) -> Vec<(String, String, String)> {
    sheet
        .disagreements
        .iter()
        .filter(|d| d.kind == G4aDisagreementKind::RowWindow)
        .map(|d| {
            (
                d.channel.clone().unwrap_or_default(),
                d.tableau.clone().unwrap_or_default(),
                d.rendered.clone().unwrap_or_default(),
            )
        })
        .collect()
}

const FIRST_TWO: [&str; 2] = ["Central", "East"];

#[test]
fn g4a_orders_a_numeric_row_header_by_value_not_by_tableaus_row_order() {
    // Tableau's rows run newest first within each outer member, and the first outer member
    // holds only the last inner one.
    let rows: Vec<BTreeMap<String, Value>> = [(1, 4), (2, 4), (2, 3), (2, 2), (2, 1)]
        .iter()
        .map(|(outer, inner)| {
            BTreeMap::from([
                ("outer".to_owned(), json!(outer)),
                ("inner".to_owned(), json!(inner)),
            ])
        })
        .collect();
    let values =
        |order: [i64; 4]| -> Vec<String> { order.iter().map(|n| canonical(&json!(n))).collect() };
    assert_eq!(numeric_members(&rows, "inner", None), values([1, 2, 3, 4]));
    let descending = rfm_ir::visual::Ordering::DataSource {
        direction: rfm_ir::visual::Direction::Descending,
    };
    assert_eq!(
        numeric_members(&rows, "inner", Some(&descending)),
        values([4, 3, 2, 1])
    );

    let mut text = rows.clone();
    text[0].insert("inner".to_owned(), json!("four"));
    assert!(numeric_members(&text, "inner", None).is_empty());
    let mut empty = rows;
    empty[0].insert("inner".to_owned(), Value::Null);
    assert_eq!(numeric_members(&empty, "inner", None), values([1, 2, 3, 4]));
}

#[test]
fn g4a_compares_the_rows_a_scrolling_table_shows_in_view() {
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    let sheet = windowed(window.clone(), &FIRST_TWO, |_| {});
    let data = &sheet.data[0];
    assert_eq!(sheet.outcome, GateOutcome::Pass, "{sheet:#?}");
    assert_eq!((data.expected, data.rendered), (2, 2));
    assert_eq!(
        data.window,
        Some(serde_json::from_value(window).expect("window"))
    );

    let sheet = windowed(Value::Null, &FIRST_TWO, |_| {});
    assert_eq!(sheet.data[0].outcome, GateOutcome::Fail);
    assert_eq!(sheet.data[0].window, None);
}

#[test]
fn g4a_takes_the_rows_in_view_from_tableaus_rows_not_from_the_marks_drawn() {
    // Two other rows than the first two: Tableau's first two are missing.
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    let sheet = windowed(window, &["South", "West"], |_| {});
    let data = &sheet.data[0];
    assert_eq!(data.outcome, GateOutcome::Fail, "{sheet:#?}");
    assert_eq!(data.missing.len(), 2);
    assert_eq!(data.extra.len(), 2);

    // No row at all, saying so: the zone holds two.
    let window = json!({ "by": "headers", "first": 0, "shown": 0, "total": 4 });
    let sheet = windowed(window, &[], |_| {});
    assert_eq!(sheet.outcome, GateOutcome::Fail);
    assert_eq!(
        window_disagreements(&sheet),
        vec![(
            "shown".to_owned(),
            "2 (the rows the zone's height holds, within one)".to_owned(),
            "0".to_owned()
        )]
    );
    assert_eq!(sheet.data[0].missing.len(), 2);
}

#[test]
fn g4a_reads_the_rows_in_view_in_the_sheets_order() {
    let order = |input: &mut AppInput| {
        let spec = input
            .sheets
            .iter_mut()
            .find(|s| s.name == "Sales by Region")
            .and_then(|s| s.chart.as_mut())
            .expect("chart");
        spec.headers.push(rfm_ir::app::HeaderSpec {
            field: "region".to_owned(),
            hidden: false,
            order: Some(vec![json!("West"), json!("South")]),
            order_last: None,
            sort: None,
            field_label: None,
            field_label_hidden: false,
            height: None,
            width: None,
        });
    };
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    let sheet = windowed(window.clone(), &["South", "West"], order);
    assert_eq!(sheet.outcome, GateOutcome::Pass, "{sheet:#?}");
    let sheet = windowed(window, &FIRST_TWO, order);
    assert_eq!(sheet.data[0].outcome, GateOutcome::Fail);
}

#[test]
fn g4a_reads_the_rows_in_view_with_the_others_before_the_last_members() {
    let order = |input: &mut AppInput| {
        let spec = input
            .sheets
            .iter_mut()
            .find(|s| s.name == "Sales by Region")
            .and_then(|s| s.chart.as_mut())
            .expect("chart");
        spec.headers.push(rfm_ir::app::HeaderSpec {
            field: "region".to_owned(),
            hidden: false,
            order: None,
            order_last: Some(FIRST_TWO.iter().map(|r| json!(r)).collect()),
            sort: None,
            field_label: None,
            field_label_hidden: false,
            height: None,
            width: None,
        });
    };
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    let sheet = windowed(window.clone(), &["South", "West"], order);
    assert_eq!(sheet.outcome, GateOutcome::Pass, "{sheet:#?}");
    let sheet = windowed(window, &FIRST_TWO, order);
    assert_eq!(sheet.data[0].outcome, GateOutcome::Fail);
}

#[test]
fn g4a_does_not_judge_rows_in_view_in_an_order_it_cannot_reproduce() {
    let by_sales = |input: &mut AppInput| {
        let sheet = input
            .sheets
            .iter_mut()
            .find(|s| s.name == "Sales by Region")
            .expect("sheet");
        let plan = sheet.plan.as_mut().unwrap();
        let sales = plan.table.columns.slots[0].axes[0].field.clone();
        plan.orders[0].order = rfm_ir::visual::Ordering::ByField {
            direction: rfm_ir::visual::Direction::Descending,
            using: sales,
            nested: false,
            toolbar: false,
        };
    };
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    let data = &windowed(window, &FIRST_TWO, by_sales).data[0];
    assert_eq!(data.outcome, GateOutcome::NotEvaluable, "{data:#?}");
    let message = &data.not_evaluable.as_ref().expect("reason").message;
    assert!(message.contains("by another field"), "{message}");
}

/// The region chart as a scrolling table under `window` in a zone holding `held` rows, drawing
/// the regions `drawn` and a total of `kind` taken `across`, whose fixture rows are Tableau's
/// total cells (`None` for the row total's region) and whose marks draw the cells `drawn_totals`.
fn region_total(
    window: Value,
    held: i64,
    drawn: &[&str],
    kind: rfm_ir::plan::TotalKind,
    across: &str,
    cells: &[(Option<&str>, f64)],
    drawn_totals: &[(Option<&str>, impl serde::Serialize)],
) -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = setup();
    hold(&mut input, held);
    let main = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet")
        .query
        .clone();
    let mut query = input
        .queries
        .iter()
        .find(|q| q.name == main)
        .expect("query")
        .clone();
    query.name = "sales-by-region-total".to_owned();
    let mut fixture = input.fixture(&main).expect("fixture").clone();
    fixture.query.clone_from(&query.name);
    fixture.rows = cells
        .iter()
        .map(|(region, value)| vec![region.map_or(Value::Null, |r| json!(r)), json!(value)])
        .collect();
    input.fixtures.push(fixture);
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet");
    sheet.totals = vec![rfm_ir::app::SheetTotal {
        kind,
        across: vec![across.to_owned()],
        label: "Grand Total".to_owned(),
        query,
    }];
    let chart = chart(&mut render, "sales-by-region");
    for layer in chart["layers"].as_array_mut().expect("layers") {
        if let Some(items) = layer["items"].as_array_mut() {
            items.retain(|item| {
                item["datum"]["region"]
                    .as_str()
                    .is_none_or(|r| drawn.contains(&r))
            });
        }
    }
    let items: Vec<Value> = drawn_totals
        .iter()
        .map(|(region, value)| {
            let mut datum = json!({ "sales": value, "__rfm_total": "Grand Total" });
            datum["region"] = json!(region.unwrap_or(totals::TOTAL_MEMBER));
            datum[across] = json!(totals::TOTAL_MEMBER);
            json!({ "datum": datum, "bounds": null })
        })
        .collect();
    chart["layers"]
        .as_array_mut()
        .expect("layers")
        .push(json!({ "name": "rfm_layer_0_7_total_marks", "markType": "bar", "items": items }));
    chart["window"] = window;
    (input, capture, render)
}

fn windowed_total(
    window: Value,
    held: i64,
    drawn: &[&str],
    kind: rfm_ir::plan::TotalKind,
    across: &str,
    cells: &[(Option<&str>, f64)],
    drawn_totals: &[(Option<&str>, impl serde::Serialize)],
) -> G4aWorksheet {
    let (input, capture, render) =
        region_total(window, held, drawn, kind, across, cells, drawn_totals);
    let report = g4a(&input, Some(&capture), &render);
    worksheet(&report, "Sales by Region").clone()
}

#[test]
fn g4a_judges_a_scrolling_tables_totals_on_the_rows_in_view() {
    use rfm_ir::plan::TotalKind;
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    // A total across a field off the rows is drawn for each row header in view, as the kit does:
    // Tableau's cells for the two rows below the window are not expected on load.
    let cells = [
        (Some("Central"), 10.0),
        (Some("East"), 20.0),
        (Some("South"), 30.0),
        (Some("West"), 40.0),
    ];
    let sheet = windowed_total(
        window.clone(),
        2,
        &FIRST_TWO,
        TotalKind::Columns,
        "segment",
        &cells,
        &cells[..2],
    );
    let total = &sheet.totals[0];
    assert_eq!(total.outcome, GateOutcome::Pass, "{sheet:#?}");
    assert_eq!((total.expected, total.rendered), (2, 2));
    // A cell drawn wrong in view still fails (beyond half a unit of the shown 20).
    let sheet = windowed_total(
        window.clone(),
        2,
        &FIRST_TWO,
        TotalKind::Columns,
        "segment",
        &cells,
        &[(Some("Central"), 10.0), (Some("East"), 27.0)],
    );
    assert_eq!(sheet.totals[0].outcome, GateOutcome::Fail);

    // A total across the rows is drawn below the last row: not in view on load, so not judged.
    let grand = [(None, 100.0)];
    let sheet = windowed_total(
        window.clone(),
        2,
        &FIRST_TWO,
        TotalKind::Rows,
        "region",
        &grand,
        &[] as &[(Option<&str>, f64)],
    );
    let total = &sheet.totals[0];
    assert_eq!(total.outcome, GateOutcome::NotEvaluable, "{sheet:#?}");
    let message = &total.not_evaluable.as_ref().expect("reason").message;
    assert!(message.contains("2 of its 4 row headers"), "{message}");
    // Drawn in a window that does not hold the last row, it is a fault.
    let sheet = windowed_total(
        window,
        2,
        &FIRST_TWO,
        TotalKind::Rows,
        "region",
        &grand,
        &grand,
    );
    assert_eq!(sheet.totals[0].outcome, GateOutcome::Fail);
    // In a zone that holds every row, it is judged.
    let all = json!({ "by": "headers", "first": 0, "shown": 4, "total": 4 });
    let sheet = windowed_total(
        all,
        20,
        &["Central", "East", "South", "West"],
        TotalKind::Rows,
        "region",
        &grand,
        &grand,
    );
    assert_eq!(sheet.totals[0].outcome, GateOutcome::Pass, "{sheet:#?}");
}

#[test]
fn g4a_keeps_a_blank_total_on_a_row_tableau_does_not_draw_as_extra() {
    let sheet = windowed_total(
        json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 }),
        2,
        &FIRST_TWO,
        rfm_ir::plan::TotalKind::Columns,
        "segment",
        &[(Some("Central"), 10.0)],
        &[
            (Some("Central"), Some(10.0)),
            (Some("East"), None),
            (Some("South"), None),
            (Some("North"), None),
        ],
    );
    assert_eq!(sheet.data[0].outcome, GateOutcome::Pass, "{sheet:#?}");
    let total = &sheet.totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail);
    assert!(total.missing.is_empty());
    assert_eq!(
        total.extra,
        [
            vec![json!("South"), Value::Null],
            vec![json!("North"), Value::Null]
        ],
        "{total:#?}"
    );
}

#[test]
fn g4a_confirms_blank_totals_against_detail_rows_without_a_window() {
    let sheet = windowed_total(
        Value::Null,
        20,
        &["Central", "East", "South", "West"],
        rfm_ir::plan::TotalKind::Columns,
        "segment",
        &[(Some("Central"), 10.0)],
        &[
            (Some("Central"), Some(10.0)),
            (Some("East"), None),
            (Some("North"), None),
        ],
    );
    assert_eq!(sheet.data[0].outcome, GateOutcome::Pass, "{sheet:#?}");
    let total = &sheet.totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail);
    assert!(total.missing.is_empty());
    assert_eq!(
        total.extra,
        [vec![json!("North"), Value::Null]],
        "{total:#?}"
    );
}

#[test]
fn g4a_keeps_a_number_where_tableau_shows_a_blank_total_as_extra() {
    let all = ["Central", "East", "South", "West"];
    let sheet = windowed_total(
        json!({ "by": "headers", "first": 0, "shown": 4, "total": 4 }),
        20,
        &all,
        rfm_ir::plan::TotalKind::Columns,
        "segment",
        &[(Some("Central"), 10.0)],
        &[
            (Some("Central"), Some(10.0)),
            (Some("East"), Some(5.0)),
            (Some("South"), Some(0.0)),
            (Some("West"), None),
        ],
    );
    let total = &sheet.totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail);
    assert!(total.missing.is_empty());
    assert_eq!(
        total.extra,
        [
            vec![json!("East"), json!(5.0)],
            vec![json!("South"), json!(0.0)]
        ],
        "{total:#?}"
    );
}

#[test]
fn g4a_keeps_a_blank_total_when_its_detail_row_key_was_not_captured_as_extra() {
    let (mut input, capture, mut render) = region_total(
        Value::Null,
        20,
        &["Central", "East", "South", "West"],
        rfm_ir::plan::TotalKind::Columns,
        "segment",
        &[(Some("Central"), 10.0)],
        &[(Some("Central"), Some(10.0)), (Some("East"), None)],
    );
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "sales-by-region")
        .expect("detail fixture");
    fixture.missing_columns.push(fixture.columns[0].clone());
    for row in &mut fixture.rows {
        row[0] = Value::Null;
    }
    chart(&mut render, "sales-by-region")["layers"]
        .as_array_mut()
        .expect("layers")
        .last_mut()
        .expect("total layer")["items"][1]["datum"]["region"] = Value::Null;
    let report = g4a(&input, Some(&capture), &render);
    let total = &worksheet(&report, "Sales by Region").totals[0];
    assert_eq!(total.outcome, GateOutcome::Fail, "{total:#?}");
    assert_eq!(total.extra, [vec![Value::Null, Value::Null]]);
}

#[test]
fn g4a_checks_a_scrolling_tables_window_against_tableaus_rows_and_its_zone() {
    let window = json!({ "by": "headers", "first": 1, "shown": 2, "total": 5 });
    let sheet = windowed(window, &FIRST_TWO, |_| {});
    assert_eq!(
        window_disagreements(&sheet),
        vec![
            ("total".to_owned(), "4".to_owned(), "5".to_owned()),
            ("first".to_owned(), "0".to_owned(), "1".to_owned()),
        ]
    );

    // A zone that holds all four rows shows them all; one row short is taken as estimated.
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    let sheet = windowed(window, &FIRST_TWO, |input| hold(input, 20));
    assert_eq!(
        window_disagreements(&sheet),
        vec![(
            "shown".to_owned(),
            "4 (the rows the zone's height holds, within one)".to_owned(),
            "2".to_owned()
        )]
    );
    assert_eq!(sheet.data[0].missing.len(), 2);
    let window = json!({ "by": "headers", "first": 0, "shown": 2, "total": 4 });
    let sheet = windowed(window, &FIRST_TWO, |input| hold(input, 3));
    assert_eq!(sheet.outcome, GateOutcome::Pass, "{sheet:#?}");
}

fn check_partial_row_window(height: i64, row_height: Option<u32>, axis: bool, expected: u64) {
    let mut input = input();
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    for column_axis in sheet
        .plan
        .as_mut()
        .unwrap()
        .table
        .columns
        .slots
        .iter_mut()
        .flat_map(|s| &mut s.axes)
    {
        column_axis.visible = axis;
    }
    if let Some(row_height) = row_height {
        let mut serialized = serde_json::to_value(&*sheet).unwrap();
        serialized["rowHeight"] = json!(row_height);
        *sheet = serde_json::from_value(serialized).unwrap();
    }
    input.dashboards[0]
        .zones
        .iter_mut()
        .find(|z| z.dom_id == "sales-by-region")
        .unwrap()
        .rect
        .height = height;

    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let query = input
        .queries
        .iter()
        .find(|q| q.name == sheet.query)
        .unwrap();
    let rows: Vec<_> = (0..24)
        .map(|i| BTreeMap::from([("region".to_owned(), json!(format!("Region {i:02}")))]))
        .collect();
    let grammar = &sales_by_region()["grammar"];
    let compare = |shown| {
        let window = RowWindow {
            by: RowWindowBy::Headers,
            first: 0,
            shown,
            total: 24,
        };
        let mut disagreements = Vec::new();
        let visible = window_rows(
            &input,
            &PlannedSheet {
                module: sheet,
                plan: sheet.plan.as_ref().unwrap(),
            },
            query,
            grammar,
            window,
            &rows,
            &mut disagreements,
        )
        .unwrap();
        (visible.into_iter().filter(|&v| v).count(), disagreements)
    };
    assert_eq!(compare(expected), (expected as usize, Vec::new()));
    assert_eq!(
        compare(21),
        (
            expected as usize,
            vec![row_window(
                "shown",
                format!("{expected} (the rows the zone's height holds, within one)"),
                21,
            )],
        ),
    );
}

#[test]
fn g4a_holds_the_partial_row_at_the_workbooks_row_height() {
    check_partial_row_window(461, Some(89), false, 6);
}

#[test]
fn g4a_holds_the_partial_row_at_the_default_row_height() {
    check_partial_row_window(497, None, true, 23);
}

/// The region chart over `regions` of Tableau's rows (more than the mark budget), drawing the
/// rows `drawn` in the query's order under `window`. Not a scrolling table: the assembler gives
/// a mark budget only to a chart that is not one.
fn budgeted(regions: usize, drawn: std::ops::Range<usize>, window: Value) -> G4aWorksheet {
    let (mut input, capture, mut render) = setup();
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet");
    sheet.scrolls_rows = false;
    let sheet = &*sheet;
    let query = input
        .queries
        .iter()
        .find(|q| q.name == sheet.query)
        .expect("query")
        .clone();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == query.name && f.scenario.is_none())
        .expect("fixture");
    let column = |key: &str| {
        let name = &query
            .fields
            .iter()
            .find(|f| f.key == key)
            .expect("field")
            .column;
        fixture
            .columns
            .iter()
            .position(|c| c == name)
            .expect("column")
    };
    let (region, sales) = (column("region"), column("sales"));
    let template = fixture.rows[0].clone();
    let name = |i: usize| format!("Region {i:06}");
    fixture.rows = (0..regions)
        .map(|i| {
            let mut row = template.clone();
            row[region] = json!(name(i));
            row[sales] = json!(i);
            row
        })
        .collect();
    let chart = chart(&mut render, "sales-by-region");
    let marks = chart["layers"]
        .as_array_mut()
        .expect("layers")
        .iter_mut()
        .find(|l| l["name"].as_str().is_some_and(|n| n.ends_with("_marks")))
        .expect("marks");
    let item = marks["items"][0].clone();
    marks["items"] = drawn
        .map(|i| {
            let mut item = item.clone();
            item["datum"]["region"] = json!(name(i));
            item["datum"]["sales"] = json!(i);
            item
        })
        .collect();
    chart["window"] = window;
    let report = g4a(&input, Some(&capture), &render);
    worksheet(&report, "Sales by Region").clone()
}

#[test]
fn g4a_compares_the_first_rows_within_the_mark_budget() {
    let budget = rfm_ir::app::MARK_BUDGET;
    let total = budget + 5;
    let window = json!({ "by": "rows", "first": 0, "shown": budget, "total": total });
    let sheet = budgeted(total, 0..budget, window.clone());
    let data = &sheet.data[0];
    assert_eq!(data.outcome, GateOutcome::Pass, "{:?}", sheet.disagreements);
    assert_eq!(data.expected, u64::try_from(budget).expect("budget"));

    // The budget's rows are the query's first: as many others drawn in their place fail.
    let sheet = budgeted(total, 5..total, window);
    assert_eq!(sheet.data[0].outcome, GateOutcome::Fail);

    // A prefix shorter than the budget allows, or a total other than Tableau's, is named.
    let window = json!({ "by": "rows", "first": 0, "shown": 3, "total": 4 });
    let sheet = budgeted(total, 0..3, window);
    assert_eq!(
        window_disagreements(&sheet),
        vec![
            ("total".to_owned(), total.to_string(), "4".to_owned()),
            (
                "shown".to_owned(),
                format!("{budget} (the first rows within the mark budget)"),
                "3".to_owned()
            ),
        ]
    );
    assert_eq!(sheet.data[0].outcome, GateOutcome::Fail);
}

#[test]
fn g4a_checks_that_a_chart_reporting_no_window_may_draw_all_its_rows() {
    let all = ["Central", "East", "South", "West"];
    let scrolls = |input: &mut AppInput| {
        let sheet = input
            .sheets
            .iter_mut()
            .find(|s| s.name == "Sales by Region")
            .expect("sheet");
        sheet.scrolls_rows = true;
    };
    // A scrolling table that draws all four rows in a zone that holds two has not scrolled.
    let sheet = windowed(Value::Null, &all, scrolls);
    assert_eq!(
        window_disagreements(&sheet),
        vec![(
            "shown".to_owned(),
            "2 (the rows the zone's height holds, within one)".to_owned(),
            "4".to_owned()
        )]
    );
    assert_eq!(sheet.outcome, GateOutcome::Fail);
    let sheet = windowed(Value::Null, &all, |input| {
        scrolls(input);
        hold(input, 3);
    });
    assert_eq!(sheet.outcome, GateOutcome::Pass, "{sheet:#?}");

    // A chart over the mark budget that draws every row has not kept to it.
    let budget = rfm_ir::app::MARK_BUDGET;
    let total = budget + 5;
    let sheet = budgeted(total, 0..total, Value::Null);
    assert_eq!(
        window_disagreements(&sheet),
        vec![(
            "shown".to_owned(),
            format!("{budget} (the first rows within the mark budget)"),
            total.to_string()
        )]
    );
    assert_eq!(sheet.outcome, GateOutcome::Fail);
}

#[test]
fn g4a_compares_reference_lines_and_bands_with_the_workbook() {
    let (input, capture, render) = setup();
    let report = g4a(&input, Some(&capture), &render);
    let bars = worksheet(&report, "Sales by Region");
    let checked: Vec<_> = bars
        .references
        .iter()
        .map(|r| (r.reference.as_str(), r.outcome, r.expected, r.rendered))
        .collect();
    assert_eq!(
        checked,
        vec![
            ("line 0", GateOutcome::Pass, 1, 1),
            ("band 0", GateOutcome::Pass, 1, 1),
        ]
    );
}

/// The disagreements of the bar chart about references, as (reference, Tableau, rendered).
fn reference_disagreements(render: &Render) -> Vec<(String, String, String)> {
    let (input, capture, _) = setup();
    let report = g4a(&input, Some(&capture), render);
    let bars = worksheet(&report, "Sales by Region");
    assert_eq!(bars.outcome, GateOutcome::Fail, "{bars:#?}");
    bars.disagreements
        .iter()
        .filter(|d| d.kind == G4aDisagreementKind::Reference)
        .map(|d| {
            (
                d.reference.clone().unwrap_or_default(),
                d.tableau.clone().unwrap_or_default(),
                d.rendered.clone().unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn g4a_names_a_reference_with_the_wrong_aggregate_or_scope() {
    let (_, _, mut render) = setup();
    let references = &mut render.dashboards[0].snapshot["charts"][0]["grammar"]["references"];
    references[0]["values"][0]["aggregate"] = json!("sum");
    references[1]["scope"] = json!("pane");
    let sales = "[federated.golden].[sum:Sales:qk]";
    assert_eq!(
        reference_disagreements(&render),
        vec![
            (
                "band 0".to_owned(),
                format!("on {sales} per table from minimum({sales}) to maximum({sales})"),
                format!("on {sales} per pane from minimum({sales}) to maximum({sales})"),
            ),
            (
                "line 0".to_owned(),
                format!("on {sales} per table at average({sales})"),
                format!("on {sales} per table at sum({sales})"),
            ),
        ]
    );
}

#[test]
fn g4a_names_a_missing_reference_and_a_wrong_style() {
    let (_, _, mut render) = setup();
    let references = &mut render.dashboards[0].snapshot["charts"][0]["grammar"]["references"];
    references[0]["stroke"]["pattern"] = json!("solid");
    references.as_array_mut().expect("references").pop();
    let found = reference_disagreements(&render);
    let names: Vec<&str> = found.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(names, vec!["band 0", "line 0"], "{found:#?}");
    assert_eq!(found[0].2, "none");
    assert_eq!(found[1].1, "line dotted #555555 width 2");
    assert!(
        found[1].2.starts_with("line solid #555555"),
        "{}",
        found[1].2
    );
}

#[test]
fn g4a_fails_a_reference_drawn_at_the_wrong_value() {
    let (input, capture, mut render) = setup();
    let layers = &mut render.dashboards[0].snapshot["charts"][0]["layers"];
    let line = layers
        .as_array_mut()
        .expect("layers")
        .iter_mut()
        .find(|l| l["name"] == "rfm_ref_line_0_1_marks")
        .expect("line");
    line["items"][0]["datum"]["__rfm_ref_line_0_0"] = json!(574_300.0);
    let report = g4a(&input, Some(&capture), &render);
    let bars = worksheet(&report, "Sales by Region");
    assert_eq!(bars.outcome, GateOutcome::Fail);
    let line = &bars.references[0];
    assert_eq!(
        (line.reference.as_str(), line.outcome),
        ("line 0", GateOutcome::Fail)
    );
    assert_eq!(line.fields, vec!["value".to_owned()]);
    assert_eq!(line.missing, vec![vec![json!(574_300.375)]]);
    assert_eq!(line.extra, vec![vec![json!(574_300.0)]]);
}

#[test]
fn g4a_counts_the_pieces_of_one_reference_line_across_nested_cells_once() {
    let (input, capture, mut render) = setup();
    let drawn = |render: &mut Render, pieces: &[(f64, f64)]| {
        let layers = render.dashboards[0].snapshot["charts"][0]["layers"]
            .as_array_mut()
            .unwrap();
        let line = layers
            .iter_mut()
            .find(|l| l["name"] == "rfm_ref_line_0_1_marks")
            .unwrap();
        let datum = line["items"][0]["datum"].clone();
        // A vertical rule 2 px wide, its rectangle reaching 1 px past each end of its cell.
        line["items"] = pieces
            .iter()
            .map(|&(y, height)| {
                json!({ "datum": datum, "bounds": { "x": 300.0, "y": y, "width": 2.0, "height": height } })
            })
            .collect();
    };
    let average = |render: &Render| {
        let report = g4a(&input, Some(&capture), render);
        let line = worksheet(&report, "Sales by Region").references[0].clone();
        (line.outcome, line.expected, line.rendered)
    };

    // One pane over three flush cells: three pieces, end to end, are one line.
    drawn(&mut render, &[(99.0, 22.0), (119.0, 22.0), (139.0, 22.0)]);
    assert_eq!(average(&render), (GateOutcome::Pass, 1, 1));

    // The same piece drawn twice in one place is two lines, and so are two pieces apart.
    drawn(&mut render, &[(99.0, 22.0), (99.0, 22.0)]);
    assert_eq!(average(&render), (GateOutcome::Fail, 1, 2));
    drawn(&mut render, &[(99.0, 22.0), (140.0, 22.0)]);
    assert_eq!(average(&render), (GateOutcome::Fail, 1, 2));
}

#[test]
fn g4a_judges_a_reference_at_a_date_parameter_at_the_parameter_s_saved_value() {
    let (mut input, capture, mut render) = setup();
    input.inputs.push(
        serde_json::from_value(json!({
            "key": "asOf",
            "input": {
                "kind": "parameter",
                "id": "fld:Parameters/As Of",
                "parameter": "fld:Parameters/As Of",
                "caption": "As Of",
                "valueType": "date",
                "domain": { "kind": "any" },
                "default": { "kind": "date", "value": "2024-01-31" },
            },
        }))
        .expect("parameter input"),
    );
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet");
    let line = sheet
        .plan
        .as_mut()
        .unwrap()
        .reference_lines
        .iter_mut()
        .find(|l| l.band_with.is_none())
        .expect("line");
    line.value = serde_json::from_value(json!({
        "kind": "aggregate",
        "function": "min",
        "field": {
            "instance": "inst:Sales by Region/Parameters/As Of",
            "field": "fld:Parameters/As Of",
            "continuous": false,
            "role": "parameter",
        },
    }))
    .expect("reference value");
    let chart = &mut render.dashboards[0].snapshot["charts"][0];
    chart["grammar"]["references"][0]["values"] = json!([{ "value": "2024-01-31T00:00:00.000Z" }]);
    let drawn = |chart: &mut Value, at: f64| {
        let layer = chart["layers"]
            .as_array_mut()
            .expect("layers")
            .iter_mut()
            .find(|l| l["name"] == "rfm_ref_line_0_1_marks")
            .expect("line");
        layer["items"][0]["datum"]["__rfm_ref_line_0_0"] = json!(at);
    };
    // The grammar holds the parameter's date as an instant, which the line is drawn at in
    // milliseconds.
    drawn(chart, 1_706_659_200_000.0);
    let report = g4a(&input, Some(&capture), &render);
    let bars = worksheet(&report, "Sales by Region");
    let line = &bars.references[0];
    assert!(
        bars.disagreements
            .iter()
            .all(|d| d.kind != G4aDisagreementKind::Reference),
        "{bars:#?}"
    );
    assert_eq!(
        (line.outcome, line.expected, line.rendered),
        (GateOutcome::Pass, 1, 1),
        "{line:#?}"
    );

    // Drawn a day late, it fails.
    drawn(
        &mut render.dashboards[0].snapshot["charts"][0],
        1_706_745_600_000.0,
    );
    let report = g4a(&input, Some(&capture), &render);
    let line = &worksheet(&report, "Sales by Region").references[0];
    assert_eq!(line.outcome, GateOutcome::Fail);
    assert_eq!(line.extra, vec![vec![json!("2024-02-01T00:00:00")]]);
}

#[test]
fn g4a_does_not_take_the_saved_value_of_a_parameter_that_opens_on_a_field_s_value() {
    let (mut input, capture, mut render) = setup();
    input.inputs.push(
        serde_json::from_value(json!({
            "key": "asOf",
            "input": {
                "kind": "parameter",
                "id": "fld:Parameters/As Of",
                "parameter": "fld:Parameters/As Of",
                "caption": "As Of",
                "valueType": "date",
                "domain": { "kind": "any" },
                "default": { "kind": "date", "value": "2024-01-31" },
                "unread": [{
                    "construct": "parameter:fieldDefault",
                    "field": "[shop].[Latest]",
                    "message": "the parameter opens on a field's value",
                }],
            },
        }))
        .expect("parameter input"),
    );
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet");
    let line = sheet
        .plan
        .as_mut()
        .unwrap()
        .reference_lines
        .iter_mut()
        .find(|l| l.band_with.is_none())
        .expect("line");
    line.value = serde_json::from_value(json!({
        "kind": "parameter",
        "field": {
            "instance": "inst:Sales by Region/Parameters/As Of",
            "field": "fld:Parameters/As Of",
            "continuous": false,
            "role": "parameter",
        },
    }))
    .expect("reference value");
    let chart = &mut render.dashboards[0].snapshot["charts"][0];
    chart["grammar"]["references"][0]["values"] = json!([{ "value": "2024-01-31T00:00:00.000Z" }]);
    // Drawn at the saved value, which need not be the value Tableau opens on.
    let report = g4a(&input, Some(&capture), &render);
    let bars = worksheet(&report, "Sales by Region");
    assert!(
        bars.disagreements
            .iter()
            .any(|d| d.kind == G4aDisagreementKind::Reference
                && d.tableau
                    .as_deref()
                    .is_some_and(|t| t.contains("parameter("))),
        "{bars:#?}"
    );
}

#[test]
fn g4a_does_not_compare_reference_values_whose_field_was_not_captured() {
    let (mut input, capture, render) = setup();
    let query = input
        .queries
        .iter()
        .find(|q| q.name == "sales-by-region")
        .expect("query");
    let column = query
        .fields
        .iter()
        .find(|f| f.key == "sales")
        .expect("sales")
        .column
        .clone();
    input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "sales-by-region")
        .expect("fixture")
        .missing_columns
        .push(column);
    let report = g4a(&input, Some(&capture), &render);
    let bars = worksheet(&report, "Sales by Region");
    assert_eq!(bars.outcome, GateOutcome::NotEvaluable, "{bars:#?}");
    assert!(
        bars.references
            .iter()
            .all(|r| r.outcome == GateOutcome::NotEvaluable && r.not_evaluable.is_some())
    );
}

/// The golden app as if Tableau's rows of the line chart had not been captured: the fixture is
/// empty and says why, and the app draws nothing from it.
fn line_chart_not_captured() -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = setup();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .expect("fixture");
    fixture.rows.clear();
    fixture.missing = Some(rfm_ir::gates::NotEvaluable {
        reason: rfm_ir::gates::NotEvaluableReason::DataNotCaptured,
        message: "a story sheet returns no summary data".to_owned(),
    });
    let snapshot = &mut render.dashboards[0].snapshot;
    snapshot["charts"][1]["layers"] = json!([]);
    snapshot["components"][1]["content"]["entries"] = json!([]);
    let tab = &mut render.dashboards[2].snapshot;
    tab["charts"][0]["layers"] = json!([]);
    tab["components"][0]["content"]["entries"] = json!([]);
    (input, capture, render)
}

/// The golden app as if Tableau had drawn no marks: the rows were captured and there are none.
fn line_chart_empty() -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = line_chart_not_captured();
    input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .expect("fixture")
        .missing = None;
    render.dashboards[0].snapshot["components"][1]["content"]["entries"] = json!([]);
    (input, capture, render)
}

#[test]
fn g4a_never_passes_points_it_could_not_compare() {
    let (input, capture, render) = line_chart_not_captured();
    let report = g4a(&input, Some(&capture), &render);
    let lines = worksheet(&report, "Monthly Sales");
    assert_eq!(lines.outcome, GateOutcome::NotEvaluable, "{lines:#?}");
    assert!(lines.data.is_empty(), "no points were compared");
    let why = lines.not_evaluable.as_ref().expect("reason");
    assert_eq!(why.reason, AppNotEvaluableReason::DataNotCaptured);
    assert!(
        why.message.contains("shelves, marks and channels agree")
            && why
                .message
                .contains("points bound to marks were not compared"),
        "{}",
        why.message
    );
    assert_eq!(report.outcome, GateOutcome::NotEvaluable);
}

#[test]
fn g4a_still_fails_wrong_bindings_when_the_points_are_unknown() {
    let (input, capture, mut render) = line_chart_not_captured();
    render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0]["mark"] = json!("bar");
    let report = g4a(&input, Some(&capture), &render);
    assert_eq!(
        worksheet(&report, "Monthly Sales").outcome,
        GateOutcome::Fail
    );
    assert_eq!(report.outcome, GateOutcome::Fail);
}

#[test]
fn g4a_passes_a_worksheet_that_tableau_drew_empty() {
    let (input, capture, render) = line_chart_empty();
    let report = g4a(&input, Some(&capture), &render);
    let lines = worksheet(&report, "Monthly Sales");
    assert_eq!(lines.outcome, GateOutcome::Pass, "{lines:#?}");
    assert_eq!((lines.data[0].expected, lines.data[0].rendered), (0, 0));
    assert_eq!(report.outcome, GateOutcome::Pass);
}

fn segment_summary_items(render: &mut Render) -> &mut Vec<Value> {
    render.dashboards[1].snapshot["charts"][0]["layers"][0]["items"]
        .as_array_mut()
        .expect("items")
}

#[test]
fn g4a_names_measure_values_drawn_under_the_wrong_member() {
    let (input, capture, mut render) = setup();
    let items = segment_summary_items(&mut render);
    items[0]["datum"][MEASURE_NAMES] = json!("Profit");
    items[1]["datum"][MEASURE_NAMES] = json!("Sales");
    let report = g4a(&input, Some(&capture), &render);
    let data = &worksheet(&report, "Segment Summary").data[0];
    assert_eq!(data.outcome, GateOutcome::Fail, "{data:#?}");
    assert_eq!(
        data.fields,
        ["segment", MEASURE_NAMES, MEASURE_VALUES].map(str::to_owned)
    );
    assert_eq!((data.missing.len(), data.extra.len()), (2, 2), "{data:#?}");
    assert!(
        data.extra
            .iter()
            .all(|row| !data.missing.contains(row) && row[0] == json!("Consumer")),
        "{data:#?}"
    );
}

#[test]
fn g4a_does_not_compare_measure_names_the_capture_does_not_title() {
    let (input, mut capture, render) = setup();
    let sheet = &mut capture.scenarios[0].sheets[1].worksheets[0];
    assert_eq!(sheet.name, "Segment Summary");
    let rfm_ir::oracle::DataCapture::Captured(data) = &mut sheet.data else {
        panic!("data");
    };
    data.columns[0].field_id = Some("[federated.golden].[Other]".to_owned());
    let report = g4a(&input, Some(&capture), &render);
    let summary = worksheet(&report, "Segment Summary");
    assert_eq!(summary.outcome, GateOutcome::NotEvaluable, "{summary:#?}");
    assert!(
        summary.data[0]
            .not_evaluable
            .as_ref()
            .is_some_and(|n| n.message.contains(MEASURE_NAMES)),
        "{summary:#?}"
    );
}

/// The line chart's query with a grain column, every row at `grains` (1 for the line's).
fn with_grain(input: &mut AppInput, grains: &[Option<u32>]) {
    let query = input
        .queries
        .iter_mut()
        .find(|q| q.name == "monthly-sales")
        .expect("query");
    let mut field = query.fields[0].clone();
    field.key = "grain".to_owned();
    field.tableau_id = String::new();
    field.column = "[@grain]".to_owned();
    field.title = "Grain".to_owned();
    query.fields.push(field);
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .expect("fixture");
    fixture.columns.push("[@grain]".to_owned());
    for (row, grain) in fixture.rows.iter_mut().zip(grains.iter().cycle()) {
        row.push(json!(grain));
    }
    let chart = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Monthly Sales")
        .and_then(|s| s.chart.as_mut())
        .expect("chart");
    chart.grain = Some("grain".to_owned());
    chart.layers[0].grain = Some(1);
}

fn line_data(input: &AppInput, capture: &OracleCapture, render: &Render) -> G4aLayerData {
    worksheet(&g4a(input, Some(capture), render), "Monthly Sales").data[0].clone()
}

fn rounding_line_rows(input: &mut AppInput) -> &mut Vec<Vec<Value>> {
    &mut input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .unwrap()
        .rows
}

fn rounding_line_marks(render: &mut Render) -> &mut Vec<Value> {
    chart(render, "monthly-sales")["layers"][0]["items"]
        .as_array_mut()
        .unwrap()
}

fn rounding_sales(expected: f64, drawn: f64) -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = setup();
    rounding_line_rows(&mut input)[0][0] = json!(expected);
    rounding_line_marks(&mut render)[0]["datum"]["sales"] = json!(drawn);
    (input, capture, render)
}

const ROUNDING_BELOW: f64 = 1_234_567.890_499_998;
const ROUNDING_ABOVE: f64 = 1_234_567.890_500_002;

#[test]
fn rounding_keeps_real_value_and_whole_count_disagreements() {
    for (want, got) in [
        (1.234_567_891, 1.234_567_881),
        (1_000_000_001.0, 1_000_000_002.0),
    ] {
        let (input, capture, render) = rounding_sales(want, got);
        let data = line_data(&input, &capture, &render);
        assert_eq!(data.outcome, GateOutcome::Fail, "{want} / {got}");
        assert_eq!((data.missing.len(), data.extra.len()), (1, 1));
    }
}

#[test]
fn rounding_keeps_missing_extra_and_replaced_points() {
    for operation in ["missing", "extra", "replaced"] {
        let (mut input, capture, mut render) = rounding_sales(ROUNDING_BELOW, ROUNDING_ABOVE);
        let rows = rounding_line_rows(&mut input);
        rows[1][0] = json!(ROUNDING_BELOW + 1.0);
        rows[1][1] = rows[0][1].clone();
        rows[1][2] = rows[0][2].clone();
        let marks = rounding_line_marks(&mut render);
        marks[1]["datum"] = marks[0]["datum"].clone();
        marks[1]["datum"]["sales"] = json!(ROUNDING_ABOVE + 1.0);
        match operation {
            "missing" => {
                marks.remove(1);
            }
            "extra" => marks.push(marks[0].clone()),
            _ => marks[1] = marks[0].clone(),
        }
        assert_eq!(
            line_data(&input, &capture, &render).outcome,
            GateOutcome::Fail,
            "{operation}"
        );
    }
}

#[test]
fn rounding_keeps_key_text_date_null_and_numeric_dimension_disagreements() {
    for (field, got) in [
        ("segment", json!("Another member")),
        ("segment", json!("17")),
        ("orderDateMonth", json!("2025-02-03T00:00:00.000Z")),
        ("segment", Value::Null),
        ("orderDateMonth", json!(ROUNDING_ABOVE)),
    ] {
        let (mut input, capture, mut render) = rounding_sales(ROUNDING_BELOW, ROUNDING_ABOVE);
        if got.is_number() {
            rounding_line_rows(&mut input)[0][1] = json!(ROUNDING_BELOW);
            input
                .queries
                .iter_mut()
                .find(|q| q.name == "monthly-sales")
                .unwrap()
                .fields
                .iter_mut()
                .find(|f| f.key == field)
                .unwrap()
                .value_type = QueryFieldType::Number;
        }
        rounding_line_marks(&mut render)[0]["datum"][field] = got.clone();
        assert_eq!(
            line_data(&input, &capture, &render).outcome,
            GateOutcome::Fail,
            "{field}: {got}"
        );
    }
}

#[test]
fn rounding_clears_three_sum_edges() {
    let edges = [
        (ROUNDING_BELOW, ROUNDING_ABOVE),
        (42_345_678.924_999_99, 42_345_678.925_000_01),
        (274_567_890.149_999_9, 274_567_890.150_000_1),
    ];
    let outcomes: Vec<_> = edges
        .map(|(want, got)| {
            let (input, capture, render) = rounding_sales(want, got);
            line_data(&input, &capture, &render).outcome
        })
        .into();
    assert_eq!(outcomes, vec![GateOutcome::Pass; 3]);
}

#[test]
fn rounding_clears_running_sum_without_real_and_a_sum_near_zero() {
    let outcomes = [(ROUNDING_BELOW, ROUNDING_ABOVE), (0.0, 1e-16)].map(|(want, got)| {
        let (mut input, capture, render) = rounding_sales(want, got);
        let sales = input
            .queries
            .iter_mut()
            .find(|q| q.name == "monthly-sales")
            .unwrap()
            .fields
            .iter_mut()
            .find(|f| f.key == "sales")
            .unwrap();
        sales.real = false;
        line_data(&input, &capture, &render).outcome
    });
    assert_eq!(outcomes, [GateOutcome::Pass; 2]);
}

#[test]
fn rounding_clears_derived_measure_values() {
    let (mut input, capture, mut render) = setup();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "segment-summary")
        .unwrap();
    fixture.rows[0][2] = json!(ROUNDING_BELOW);
    segment_summary_items(&mut render)
        .iter_mut()
        .find(|mark| {
            mark["datum"]["segment"] == "Consumer" && mark["datum"][MEASURE_NAMES] == "Profit"
        })
        .unwrap()["datum"][MEASURE_VALUES] = json!(ROUNDING_ABOVE);
    let report = g4a(&input, Some(&capture), &render);
    let layer = &worksheet(&report, "Segment Summary").data[0];
    assert_eq!(layer.outcome, GateOutcome::Pass, "{layer:#?}");
}

#[test]
fn rounding_pairs_whole_bags_without_cancelling_an_equal_point() {
    let (mut input, capture, mut render) = setup();
    let query = input
        .queries
        .iter_mut()
        .find(|q| q.name == "monthly-sales")
        .unwrap();
    let mut second = query
        .fields
        .iter()
        .find(|f| f.key == "sales")
        .unwrap()
        .clone();
    second.key = "second".to_owned();
    second.column = "[Second]".to_owned();
    query.fields.push(second);
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .unwrap();
    fixture.columns.push("[Second]".to_owned());
    for row in &mut fixture.rows {
        row.push(json!(1));
    }
    fixture.rows[1][1] = fixture.rows[0][1].clone();
    fixture.rows[1][2] = fixture.rows[0][2].clone();
    let a = (1.0 + 7.5e-10, 1.0 + 7e-10);
    let c = (1.0 + 1.5e-9, 1.0 + 1.4e-9);
    (fixture.rows[0][0], fixture.rows[0][3]) = (json!(a.0), json!(a.1));
    fixture.rows[1][0] = json!(1);
    let encodings =
        &mut chart(&mut render, "monthly-sales")["grammar"]["panes"][0]["marks"][0]["encodings"];
    encodings
        .as_array_mut()
        .unwrap()
        .push(binding("size", "second", "continuous"));
    let layers = chart(&mut render, "monthly-sales")["layers"]
        .as_array_mut()
        .unwrap();
    for layer in &mut *layers {
        for item in layer["items"].as_array_mut().unwrap() {
            item["datum"]["second"] = json!(1);
        }
    }
    let marks = rounding_line_marks(&mut render);
    marks[1]["datum"] = marks[0]["datum"].clone();
    marks[0]["datum"]["sales"] = json!(a.0);
    marks[0]["datum"]["second"] = json!(a.1);
    marks[1]["datum"]["sales"] = json!(c.0);
    marks[1]["datum"]["second"] = json!(c.1);
    let data = line_data(&input, &capture, &render);
    assert_eq!(data.outcome, GateOutcome::Pass, "{data:#?}");
}

#[test]
fn rounding_preserves_passing_buckets_and_failed_samples() {
    let (input, capture, render) = rounding_sales(1_000_000_000.1, 1_000_000_000.4);
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::Pass
    );
    let (mut input, capture, mut render) = rounding_sales(ROUNDING_BELOW, ROUNDING_ABOVE);
    rounding_line_rows(&mut input)[1][0] = json!(7.125);
    rounding_line_marks(&mut render)[1]["datum"]["sales"] = json!(8.125);
    let data = line_data(&input, &capture, &render);
    assert_eq!(data.outcome, GateOutcome::Fail);
    for (points, values) in [
        (data.missing, [ROUNDING_BELOW, 7.125]),
        (data.extra, [ROUNDING_ABOVE, 8.125]),
    ] {
        assert_eq!(points.len(), 2);
        assert!(
            values
                .iter()
                .all(|v| points.iter().any(|p| p.contains(&json!(v))))
        );
    }
}

#[test]
fn rounding_reference_values_observe_the_same_bound() {
    let (mut input, capture, mut render) = setup();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "sales-by-region")
        .unwrap();
    let sales = input
        .queries
        .iter()
        .find(|q| q.name == fixture.query)
        .unwrap()
        .fields
        .iter()
        .find(|f| f.key == "sales")
        .unwrap();
    let i = fixture
        .columns
        .iter()
        .position(|c| *c == sales.column)
        .unwrap();
    for row in &mut fixture.rows {
        row[i] = json!(31_625.440_874_999_99);
    }
    let line = chart(&mut render, "sales-by-region")["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["name"] == "rfm_ref_line_0_1_marks")
        .unwrap();
    line["items"][0]["datum"]["__rfm_ref_line_0_0"] = json!(31_625.440_875_000_01);
    let check = |r: &Render| {
        worksheet(&g4a(&input, Some(&capture), r), "Sales by Region").references[0].outcome
    };
    let near = check(&render);
    let line = chart(&mut render, "sales-by-region")["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["name"] == "rfm_ref_line_0_1_marks")
        .unwrap();
    line["items"][0]["datum"]["__rfm_ref_line_0_0"] = json!(31_625.440_875 * (1.0 + 1e-8));
    assert_eq!(check(&render), GateOutcome::Fail);
    assert_eq!(near, GateOutcome::Pass);
}

#[test]
fn g4a_compares_a_layer_with_the_rows_of_its_grain_only() {
    let (mut input, capture, render) = setup();
    with_grain(&mut input, &[Some(1)]);
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::Pass
    );

    // A row of another grain drawn by the line.
    let (mut input, capture, render) = setup();
    with_grain(
        &mut input,
        &[Some(1), Some(1), Some(1), Some(1), Some(1), Some(2)],
    );
    let rows = input.fixture("monthly-sales").expect("fixture").rows.len();
    let data = line_data(&input, &capture, &render);
    assert_eq!(data.outcome, GateOutcome::Fail, "{data:#?}");
    assert_eq!(
        (data.expected, data.rendered, data.extra.len()),
        (rows as u64 - rows as u64 / 6, rows as u64, rows / 6)
    );
}

#[test]
fn g4a_never_compares_rows_it_cannot_attribute_to_a_grain() {
    let (mut input, capture, render) = setup();
    with_grain(&mut input, &[Some(1), Some(1), None]);
    let data = line_data(&input, &capture, &render);
    assert_eq!(data.outcome, GateOutcome::NotEvaluable, "{data:#?}");
    assert!(
        data.not_evaluable
            .as_ref()
            .is_some_and(|n| n.message.contains("could not be attributed to one grain")),
        "{data:#?}"
    );
}

#[test]
fn g4a_counts_a_null_on_a_line_with_a_grain_as_a_gap_it_must_draw() {
    let (mut input, capture, _) = setup();
    with_grain(&mut input, &[Some(1)]);
    input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .expect("fixture")
        .rows[0][0] = Value::Null;
    let mut render = faithful(&input);
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::Pass
    );

    // The line drawn through the null, as if the row were not there.
    render.dashboards[0].snapshot["charts"][1]["layers"][0]["items"]
        .as_array_mut()
        .expect("items")
        .remove(0);
    let data = line_data(&input, &capture, &render);
    assert_eq!(data.outcome, GateOutcome::Fail, "{data:#?}");
    assert_eq!(data.missing.len(), 1);
    assert!(data.missing[0].contains(&Value::Null), "{data:#?}");
}

#[test]
fn g4a_expects_no_layer_for_a_maps_card_for_all_of_its_layers() {
    let (mut input, capture, render) = setup();
    let chart = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Monthly Sales")
        .and_then(|s| s.chart.as_mut())
        .expect("chart");
    chart.map = Some(serde_json::from_value(json!({ "kind": "symbol" })).expect("map"));

    // The card for all of the layers draws nothing of its own, in Tableau's scene or the map.
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Monthly Sales")
        .expect("sheet");
    let mut card = sheet.plan.as_ref().unwrap().layers[0].clone();
    card.index = 1;
    sheet.plan.as_mut().unwrap().layers.push(card);
    for cell in &mut sheet.plan.as_mut().unwrap().table.grid.cells {
        cell.layers = vec![0, 1];
    }
    sheet.chart.as_mut().expect("chart").layers[0].plan_layer = 1;
    let drawn = |input: &AppInput| {
        worksheet(&g4a(input, Some(&capture), &render), "Monthly Sales")
            .disagreements
            .iter()
            .filter_map(|d| d.tableau.clone())
            .filter(|t| t.starts_with("cards drawn"))
            .collect::<Vec<_>>()
    };
    assert_eq!(drawn(&input), Vec::<String>::new());
    let chart = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Monthly Sales")
        .and_then(|s| s.chart.as_mut())
        .expect("chart");
    chart.map = None;
    assert_eq!(drawn(&input), ["cards drawn: 0, 1"]);
}

#[test]
fn g4a_does_not_compare_a_layer_whose_column_was_not_captured() {
    let (mut input, capture, render) = setup();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .expect("fixture");
    let column = fixture.columns[2].clone();
    fixture.missing_columns.push(column);
    let report = g4a(&input, Some(&capture), &render);
    let lines = worksheet(&report, "Monthly Sales");
    assert_eq!(lines.outcome, GateOutcome::NotEvaluable, "{lines:#?}");
    let layer = &lines.data[0];
    assert_eq!(layer.outcome, GateOutcome::NotEvaluable);
    let why = layer.not_evaluable.as_ref().expect("reason");
    assert!(why.message.contains("segment"), "{}", why.message);
}

/// A field Tableau leaves null on every row of a marks layer and no hover confirms (the fixture's
/// `unjudged`, by G1's layer-null rule) is left out of the layer's points when the app draws it
/// filled: the layer is not judged with G1's cause, not failed. A field padded on only some of
/// the layer's rows stays compared, and a wrong judged value still fails.
#[test]
fn g4a_leaves_layer_padding_no_hover_shows_out_of_the_points() {
    let (mut input, capture, _) = setup();
    let render = faithful(&input);
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .expect("fixture");
    let column = fixture.columns[2].clone();
    for row in &mut fixture.rows {
        row[2] = Value::Null;
    }
    let every_row: Vec<usize> = (0..fixture.rows.len()).collect();
    let padded = input.clone();
    assert_eq!(
        line_data(&padded, &capture, &render).outcome,
        GateOutcome::Fail
    );
    let unjudged = |rows: &[usize]| {
        Some(rfm_ir::app::UnjudgedCells {
            cause: "no hover on that layer shows what Tableau draws there".to_owned(),
            cells: BTreeMap::from([(column.clone(), rows.to_vec())]),
        })
    };
    fn fixture_of(input: &mut AppInput) -> &mut Fixture {
        input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "monthly-sales")
            .expect("fixture")
    }

    // Listed on all but one of the layer's rows, the field stays compared: the last row's null
    // is a judged cell the app draws filled.
    fixture_of(&mut input).unjudged = unjudged(&every_row[1..]);
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::Fail
    );

    fixture_of(&mut input).unjudged = unjudged(&every_row);
    let data = line_data(&input, &capture, &render);
    assert_eq!(data.outcome, GateOutcome::NotEvaluable, "{data:#?}");
    let why = data.not_evaluable.as_ref().expect("reason");
    assert_eq!(why.reason, AppNotEvaluableReason::LayerNullUnconfirmed);
    assert!(
        why.message.contains("but segment, which are layer padding"),
        "{}",
        why.message
    );

    // Drawn as Tableau lists it (the null copied), the layer passes.
    assert_eq!(
        line_data(&input, &capture, &faithful(&input)).outcome,
        GateOutcome::Pass
    );

    // A judged value drawn wrong still fails.
    input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .expect("fixture")
        .rows[1][1] = json!(-1);
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::Fail
    );
}

/// A Measure Values cell that is layer padding no hover shows leaves the derived Measure Values
/// out of the layer's points too, not only the query's own field.
#[test]
fn g4a_leaves_padded_measure_values_out_of_the_points() {
    let (mut input, capture, render) = setup();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "segment-summary")
        .expect("fixture");
    let column = fixture.columns[2].clone();
    for row in &mut fixture.rows {
        row[2] = Value::Null;
    }
    let every_row: Vec<usize> = (0..fixture.rows.len()).collect();
    let summary = |input: &AppInput| {
        worksheet(&g4a(input, Some(&capture), &render), "Segment Summary").data[0].clone()
    };
    assert_eq!(summary(&input).outcome, GateOutcome::Fail);
    input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "segment-summary")
        .expect("fixture")
        .unjudged = Some(rfm_ir::app::UnjudgedCells {
        cause: "no hover on that layer shows what Tableau draws there".to_owned(),
        cells: BTreeMap::from([(column, every_row)]),
    });
    let data = summary(&input);
    assert_eq!(data.outcome, GateOutcome::NotEvaluable, "{data:#?}");
    assert_eq!(
        data.not_evaluable.as_ref().map(|n| n.reason),
        Some(AppNotEvaluableReason::LayerNullUnconfirmed)
    );
}

#[test]
fn g4b_leaves_a_legend_from_uncaptured_data_unchecked() {
    let (input, capture, render) = line_chart_not_captured();
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::NotEvaluable, "{report:#?}");
    let dashboard = &report.dashboards[0];
    assert_eq!(dashboard.counts.unchecked, 1);
    assert_eq!(dashboard.counts.passing, 5);
    let legend = &dashboard.zones[0];
    assert_eq!(legend.zone, "legend-12");
    assert!(legend.issues.is_empty());
    assert_eq!(legend.unchecked[0].check, G4bIssueKind::LegendEntries);
    assert_eq!(
        legend.unchecked[0].reason,
        AppNotEvaluableReason::DataNotCaptured
    );
}

#[test]
fn g4b_passes_an_empty_legend_for_a_worksheet_that_tableau_drew_empty() {
    let (input, capture, render) = line_chart_empty();
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
}

#[test]
fn canonical_values_ignore_float_noise_and_date_zones() {
    assert_eq!(canonical(&json!(0.1 + 0.2)), canonical(&json!(0.3)));
    assert_eq!(
        canonical(&json!("2024-01-01T00:00:00.000Z")),
        canonical(&json!("2024-01-01T00:00:00"))
    );
    assert_eq!(
        canonical(&json!("2024-01-01")),
        canonical(&json!("2024-01-01T00:00:00"))
    );
    assert_ne!(canonical(&json!("Central")), canonical(&json!("East")));
}

/// Adds an outer discrete field on the bar chart's rows, with a value per fixture row.
fn outer_row_level(input: &mut AppInput, key: &str, title: &str, values: &[&str]) {
    let query = input
        .queries
        .iter_mut()
        .find(|q| q.name == "sales-by-region")
        .expect("query");
    let mut field = query.fields[0].clone();
    field.key = key.to_owned();
    field.instance = format!("inst:Sales by Region/federated.golden/none:{title}:nk")
        .parse()
        .expect("id");
    field.tableau_id = format!("[federated.golden].[none:{title}:nk]");
    field.column = format!("[{title}]");
    field.title = title.to_owned();
    let instance = field.instance.clone();
    query.fields.push(field);
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "sales-by-region")
        .expect("fixture");
    fixture.columns.push(format!("[{title}]"));
    for (row, value) in fixture.rows.iter_mut().zip(values) {
        row.push(json!(value));
    }
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet");
    let mut outer = sheet.plan.as_ref().unwrap().table.rows.headers[0].clone();
    outer.field.instance = instance;
    sheet
        .plan
        .as_mut()
        .unwrap()
        .table
        .rows
        .headers
        .insert(0, outer);
}

/// The golden app with two outer header levels on the bar chart's rows (a half and a quarter of
/// the year per region), drawn as the library draws them: the regions as the band axis, the half
/// and the quarter as two bands, the half spanning its quarters.
fn nested_headers() -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = setup();
    outer_row_level(&mut input, "quarter", "Quarter", &["Q1", "Q2", "Q3", "Q4"]);
    outer_row_level(&mut input, "half", "Half", &["H1", "H1", "H2", "H2"]);
    let chart = &mut render.dashboards[0].snapshot["charts"][0];
    let rows = chart["grammar"]["rows"].as_array_mut().expect("rows");
    rows.insert(0, shelf("quarter", "discrete", "dimension"));
    rows.insert(0, shelf("half", "discrete", "dimension"));
    chart["grammar"]["headers"]["rows"] = json!([
        header_level("half", &["H1", "H2"], &[1, 3]),
        header_level("quarter", &["Q1", "Q2", "Q3", "Q4"], &[]),
    ]);
    let layers = chart["layers"].as_array_mut().expect("layers");
    for (field, count) in [("half", 2), ("quarter", 4)] {
        let items = vec![json!({ "datum": {}, "bounds": null }); count];
        for suffix in ["_box_marks", "_marks"] {
            layers.push(json!({
                "name": format!("rfm_header_rows_{field}{suffix}"),
                "markType": "text",
                "items": items,
            }));
        }
    }
    (input, capture, render)
}

fn header_issues(report: &G4bReport) -> Vec<String> {
    report
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter())
        .flat_map(|z| z.issues.iter())
        .filter(|i| i.kind == G4bIssueKind::Headers)
        .map(|i| i.message.clone())
        .collect()
}

#[test]
fn g4b_passes_nested_headers_drawn_as_tableau_draws_them() {
    let (input, capture, render) = nested_headers();
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
}

/// The nested headers with the band axis drawn as the facet's innermost level, one cell per
/// combination present: the regions as a third band, the panes binding y to nothing.
fn nested_band() -> (AppInput, OracleCapture, Render) {
    let (input, capture, mut render) = nested_headers();
    let chart = &mut render.dashboards[0].snapshot["charts"][0];
    chart["grammar"]["panes"][0]["y"] = Value::Null;
    chart["grammar"]["headers"]["rows"]
        .as_array_mut()
        .expect("levels")
        .push(header_level(
            "region",
            &["Central", "East", "South", "West"],
            &[],
        ));
    let items = vec![json!({ "datum": {}, "bounds": null }); 4];
    let layers = chart["layers"].as_array_mut().expect("layers");
    for suffix in ["_box_marks", "_marks"] {
        layers.push(json!({
            "name": format!("rfm_header_rows_region{suffix}"),
            "markType": "text",
            "items": items,
        }));
    }
    (input, capture, render)
}

#[test]
fn g4b_passes_a_band_drawn_as_the_innermost_header_level() {
    let (input, capture, render) = nested_band();
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Pass, "{report:#?}");
}

#[test]
fn g4b_compares_a_band_drawn_as_a_header_level_with_tableaus_cells() {
    let (input, capture, mut render) = nested_band();
    render.dashboards[0].snapshot["charts"][0]["grammar"]["headers"]["rows"][2] =
        header_level("region", &["Central", "East", "West", "South"], &[]);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let messages = header_issues(&report);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("header cells of Tableau's are not drawn")),
        "{messages:?}"
    );
}

#[test]
fn g4b_names_a_missing_header_level() {
    let (input, capture, mut render) = nested_headers();
    render.dashboards[0].snapshot["charts"][0]["grammar"]["headers"]["rows"]
        .as_array_mut()
        .expect("levels")
        .remove(0);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let messages = header_issues(&report);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("rows of chart sales-by-region: missing header level `half`"),
        "{}",
        messages[0]
    );
}

#[test]
fn g4b_names_swapped_header_levels() {
    let (input, capture, mut render) = nested_headers();
    let levels = &mut render.dashboards[0].snapshot["charts"][0]["grammar"]["headers"]["rows"];
    let swapped = json!([levels[1].clone(), levels[0].clone()]);
    *levels = swapped;
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let messages = header_issues(&report);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains(
            "header levels in another order: Tableau has [`half`, `quarter`] outer to inner, \
             the chart [`quarter`, `half`]"
        ),
        "{}",
        messages[0]
    );
}

#[test]
fn g4b_names_a_hidden_header_that_is_shown() {
    let (mut input, capture, render) = nested_headers();
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet");
    sheet.plan.as_mut().unwrap().table.rows.headers[0].visible = false;
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let messages = header_issues(&report);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages[0].contains("Tableau hides the header `half`, the chart declares it shown"),
        "{}",
        messages[0]
    );
    assert!(
        messages[1].contains("Tableau hides the header `half` but the band"),
        "{}",
        messages[1]
    );
}

#[test]
fn g4b_names_an_outer_member_spanning_the_wrong_cells() {
    let (input, capture, mut render) = nested_headers();
    render.dashboards[0].snapshot["charts"][0]["grammar"]["headers"]["rows"][0] =
        header_level("half", &["H1", "H2"], &[2, 3]);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let messages = header_issues(&report);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages[0].contains(r#"1 header cells of Tableau's are not drawn: ["H2", "Q3"]"#),
        "{}",
        messages[0]
    );
    assert!(
        messages[1].contains(r#"Tableau's rows do not have: ["H1", "Q3"]"#),
        "{}",
        messages[1]
    );
}

#[test]
fn g4b_names_members_that_do_not_tile_the_cells() {
    let (input, capture, mut render) = nested_headers();
    render.dashboards[0].snapshot["charts"][0]["grammar"]["headers"]["rows"][0]["members"][1]["start"] =
        json!(1);
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    let messages = header_issues(&report);
    assert!(
        messages
            .iter()
            .any(|m| m.contains(r#"member "H2" of `half` spans cells 1–3"#)),
        "{messages:?}"
    );
}

#[test]
fn g4b_leaves_header_cells_from_uncaptured_data_unchecked() {
    let (mut input, capture, render) = nested_headers();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "sales-by-region")
        .expect("fixture");
    fixture.missing = Some(rfm_ir::gates::NotEvaluable {
        reason: rfm_ir::gates::NotEvaluableReason::DataNotCaptured,
        message: "a story sheet returns no summary data".to_owned(),
    });
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::NotEvaluable, "{report:#?}");
    let zone = report.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone == "sales-by-region")
        .expect("zone");
    assert!(zone.issues.is_empty(), "{zone:#?}");
    assert_eq!(zone.unchecked[0].check, G4bIssueKind::Headers);
    assert!(
        zone.unchecked[0]
            .message
            .contains("the header fields agree with Tableau"),
        "{}",
        zone.unchecked[0].message
    );
}

#[test]
fn g4b_names_a_band_axis_bound_to_another_field() {
    let (input, capture, mut render) = setup();
    let pane = &mut render.dashboards[0].snapshot["charts"][0]["grammar"]["panes"][0];
    pane["y"] = binding("y", "segment", "discrete");
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let messages = header_issues(&report);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains(
            "rows of chart sales-by-region: missing header level `region`: Tableau shows it as \
             the innermost header, which the chart draws as its y band axis, but the panes bind \
             y to `segment` (discrete)"
        ),
        "{}",
        messages[0]
    );
}

#[test]
fn g4b_names_a_hidden_band_axis_that_is_shown() {
    let (mut input, capture, render) = setup();
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.name == "Sales by Region")
        .expect("sheet");
    sheet.plan.as_mut().unwrap().table.rows.headers[0].visible = false;
    let report = g4b(&input, Some(&capture), &tab_view(&input), &render);
    assert_eq!(report.outcome, GateOutcome::Fail);
    let messages = header_issues(&report);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0]
            .contains("Tableau hides the header `region`, the chart's y band axis draws labels"),
        "{}",
        messages[0]
    );
}

#[test]
fn header_members_compare_dates_drawn_as_instants() {
    assert_eq!(
        iso_from_millis(1_709_251_200_000.0).as_deref(),
        Some("2024-03-01T00:00:00")
    );
    assert_eq!(
        iso_from_millis(-86_400_000.0 + 1.0).as_deref(),
        Some("1969-12-31T00:00:00.001")
    );
}

/// The golden app with a styled two-run title on the region chart, drawn as written.
fn titled() -> (AppInput, OracleCapture, Render) {
    let (mut input, capture, mut render) = setup();
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "sales-by-region")
        .expect("sheet");
    sheet.chart.as_mut().expect("chart").title = Some(
        serde_json::from_value(json!([{ "align": "center", "runs": [
            { "text": "Sales ", "bold": true, "fontSize": 12 },
            { "text": "by region", "color": "#CC0000" },
        ] }]))
        .expect("title"),
    );
    let run = |text: &str, bold: bool, size: Value, color: Value| {
        json!({ "text": text, "bold": bold, "italic": false, "underline": false,
                "fontFamily": null, "fontSize": size, "color": color })
    };
    chart(&mut render, "sales-by-region")["title"] = json!({
        "text": "Sales by region",
        "runs": [run("Sales ", true, json!(12), Value::Null), run("by region", false, Value::Null, json!("#cc0000"))],
    });
    (input, capture, render)
}

fn chart<'a>(render: &'a mut Render, id: &str) -> &'a mut Value {
    render.dashboards[0].snapshot["charts"]
        .as_array_mut()
        .expect("charts")
        .iter_mut()
        .find(|c| c["id"] == id)
        .expect("chart")
}

fn title_issues(input: &AppInput, capture: &OracleCapture, render: &Render) -> Vec<String> {
    let report = g4b(input, Some(capture), &tab_view(input), render);
    report
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .flat_map(|z| &z.issues)
        .map(|i| {
            assert_eq!(i.kind, G4bIssueKind::Title, "{}", i.message);
            i.message.clone()
        })
        .collect()
}

#[test]
fn g4b_passes_a_styled_title_drawn_as_written() {
    let (input, capture, render) = titled();
    assert_eq!(
        title_issues(&input, &capture, &render),
        Vec::<String>::new()
    );
}

#[test]
fn g4b_checks_the_saved_text_of_a_filter_title_run() {
    let (mut input, capture, render) = titled();
    let chart = input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "sales-by-region")
        .and_then(|s| s.chart.as_mut())
        .expect("chart");
    let run = &mut chart.title.as_mut().expect("title")[0].runs[1];
    run.input = Some("region".to_owned());
    assert!(title_issues(&input, &capture, &render).is_empty());
    input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "sales-by-region")
        .and_then(|s| s.chart.as_mut())
        .and_then(|c| c.title.as_mut())
        .expect("title")[0]
        .runs[1]
        .text = "by segment".to_owned();
    assert_eq!(title_issues(&input, &capture, &render).len(), 1);
}

#[test]
fn g4b_compares_title_styles_per_character_with_the_base_where_unset() {
    // The base size and colour set explicitly, drawn as unset; one run planned as three.
    let (mut input, capture, mut render) = titled();
    let title = input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "sales-by-region")
        .and_then(|s| s.chart.as_mut())
        .and_then(|c| c.title.as_mut())
        .expect("title");
    *title = serde_json::from_value(json!([{ "runs": [
        { "text": "Sales ", "fontSize": 15, "color": "#333333", "fontFamily": "Tableau Book" },
        { "text": "by " },
        { "text": "region" },
    ] }]))
    .expect("title");
    chart(&mut render, "sales-by-region")["title"]["runs"] = json!([{
        "text": "Sales by region", "bold": false, "italic": false, "underline": false,
        "fontFamily": null, "fontSize": null, "color": null,
    }]);
    assert_eq!(
        title_issues(&input, &capture, &render),
        Vec::<String>::new()
    );
}

#[test]
fn g4b_names_a_title_that_is_missing_reworded_or_restyled() {
    let (input, capture, mut render) = titled();
    chart(&mut render, "sales-by-region")["title"] = Value::Null;
    let issues = title_issues(&input, &capture, &render);
    assert!(
        issues.len() == 1 && issues[0].contains("draws no title"),
        "{issues:?}"
    );

    let (input, capture, mut render) = titled();
    chart(&mut render, "sales-by-region")["title"]["text"] = json!("Sales by Region");
    let issues = title_issues(&input, &capture, &render);
    assert!(
        issues.len() == 1 && issues[0].contains("\"Sales by region\""),
        "{issues:?}"
    );

    let (input, capture, mut render) = titled();
    chart(&mut render, "sales-by-region")["title"]["runs"][0]["bold"] = json!(false);
    chart(&mut render, "sales-by-region")["title"]["runs"][1]["color"] = Value::Null;
    let issues = title_issues(&input, &capture, &render);
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert!(
        issues[0].contains("\"Sales \" of its title with bold false, not true"),
        "{issues:?}"
    );
    assert!(
        issues[1].contains("\"by region\" of its title with color #333333, not #cc0000"),
        "{issues:?}"
    );

    let (input, capture, mut render) = setup();
    chart(&mut render, "monthly-sales")["title"] = json!({ "text": "Monthly", "runs": [] });
    let issues = title_issues(&input, &capture, &render);
    assert!(
        issues.len() == 1 && issues[0].contains("the zone shows none"),
        "{issues:?}"
    );
}

#[test]
fn g4b_reads_a_field_reference_in_a_title_as_the_value_drawn_in_its_place() {
    let (mut input, capture, mut render) = titled();
    input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "sales-by-region")
        .and_then(|s| s.chart.as_mut())
        .expect("chart")
        .title = Some(
        serde_json::from_value(json!([{ "runs": [
            { "text": "Sales of " },
            { "text": "<[ds].[region]>", "field": "region" },
            { "text": " only" },
        ] }]))
        .expect("title"),
    );
    let drawn = |text: &str| {
        json!({ "text": text, "runs": [{
            "text": text, "bold": false, "italic": false, "underline": false,
            "fontFamily": null, "fontSize": null, "color": null,
        }] })
    };
    chart(&mut render, "sales-by-region")["title"] = drawn("Sales of Central only");
    assert_eq!(
        title_issues(&input, &capture, &render),
        Vec::<String>::new()
    );

    chart(&mut render, "sales-by-region")["title"] = drawn("Profit of Central only");
    let issues = title_issues(&input, &capture, &render);
    assert!(
        issues.len() == 1 && issues[0].contains("with a field's value in place of each reference"),
        "{issues:?}"
    );
}

#[test]
fn with_field_values_gives_adjacent_references_text_to_the_last() {
    let paragraphs: Vec<Paragraph> = serde_json::from_value(json!([
        { "runs": [{ "text": "<a>", "field": "a" }, { "text": "<b>", "field": "b" }, { "text": ": " }] },
        { "runs": [{ "text": "<c>", "field": "c" }] },
    ]))
    .expect("title");
    let texts = |paragraphs: Option<Vec<Paragraph>>| {
        paragraphs.map(|ps| {
            ps.iter()
                .flat_map(|p| p.runs.iter().map(|r| r.text.clone()))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        texts(with_field_values(&paragraphs, "East: \nWest")),
        Some(vec![
            String::new(),
            "East".to_owned(),
            ": ".to_owned(),
            "West".to_owned()
        ])
    );
    assert_eq!(texts(with_field_values(&paragraphs, "East - West")), None);
}

/// The issues G4b names for a parameter control drawn with `drawn` as its title, in the golden's
/// text zone, titled `title` or `untitled` by the author.
fn parameter_control_issues(title: Option<&str>, untitled: bool, drawn: &str) -> Vec<String> {
    let full: AppInput = serde_json::from_str(include_str!(
        "../../../../assemble/tests/golden/app-input.json"
    ))
    .expect("golden assembly input");
    let (mut input, capture, mut render) = setup();
    input.inputs = full.inputs;
    // The golden also declares a clock, so its parameter is found by kind, not by position.
    let key = input
        .inputs
        .iter()
        .find(|i| matches!(i.input, rfm_ir::plan::PlanInput::Parameter { .. }))
        .expect("the golden declares a parameter")
        .key
        .clone();
    let zone = input.dashboards[0]
        .zones
        .iter_mut()
        .find(|z| z.dom_id == "text-5")
        .expect("text zone");
    zone.content = ZoneRender::ParameterControl {
        input: key,
        mode: rfm_ir::app::ControlMode::Dropdown,
        aliases: Vec::new(),
        title: title.map(str::to_owned),
        untitled,
    };
    let id = zone.dom_id.clone();
    let components = render.dashboards[0].snapshot["components"]
        .as_array_mut()
        .expect("components");
    components.retain(|c| c["id"] != id.as_str());
    components.push(json!({
        "kind": "control", "id": id, "content": { "kind": "parameter", "title": drawn },
    }));
    g4b(&input, Some(&capture), &tab_view(&input), &render)
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .flat_map(|z| &z.issues)
        .filter(|i| i.kind == G4bIssueKind::Control)
        .map(|i| i.message.clone())
        .collect()
}

#[test]
fn g4b_expects_a_parameter_control_titled_as_its_zone() {
    let caption = {
        let full: AppInput = serde_json::from_str(include_str!(
            "../../../../assemble/tests/golden/app-input.json"
        ))
        .expect("golden assembly input");
        full.inputs
            .iter()
            .find_map(|i| match &i.input {
                rfm_ir::plan::PlanInput::Parameter { caption, .. } => Some(caption.clone()),
                _ => None,
            })
            .expect("the golden declares a parameter")
    };
    assert!(parameter_control_issues(None, false, &caption).is_empty());
    assert!(parameter_control_issues(Some("Pick one"), false, "Pick one").is_empty());
    assert!(parameter_control_issues(None, true, "").is_empty());
    let issues = parameter_control_issues(None, true, &caption);
    assert!(
        issues.len() == 1 && issues[0].contains("the zone's is Some(\"\")"),
        "{issues:?}"
    );
}

// ---- Tableau's rendered view ---------------------------------------------------------------------

const BLUE: [u8; 4] = [0x4e, 0x79, 0xa7, 255];
const ORANGE: [u8; 4] = [0xf2, 0x8e, 0x2b, 255];

fn styled(text: &str, color: &str) -> Value {
    json!({ "text": text, "fontFamily": "Tableau Book", "fontSizePx": 12.0, "fontWeight": 400,
            "italic": false, "underline": false, "color": color })
}

fn block(zone: &str, role: &str, text: &str) -> Value {
    json!({ "zone": zone, "role": role, "shown": true,
            "lines": [{ "align": "left", "runs": [styled(text, "#333333")] }] })
}

/// A PNG of `width` by `height` transparent pixels with `fills` painted in.
fn png(width: u32, height: u32, fills: &[(PixelRect, [u8; 4])]) -> Vec<u8> {
    let mut rgba = vec![0_u8; (width * height * 4) as usize];
    for (r, colour) in fills {
        for y in r.y as u32..(r.y + r.height) as u32 {
            for x in r.x as u32..(r.x + r.width) as u32 {
                let at = ((y * width + x) * 4) as usize;
                rgba[at..at + 4].copy_from_slice(colour);
            }
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&rgba).expect("png data");
    writer.finish().expect("png");
    bytes
}

/// The faithful render with what the probe reads of the rendered view: the text objects, the
/// legend, both charts' axes, plots and tooltips, and the text table's headers. Sales by Region
/// paints blue marks and shows no tooltip; Monthly Sales paints orange ones.
fn with_evidence(render: &mut Render) {
    let plot = |zone: &str, r: PixelRect| json!({ "zone": zone, "rect": r });
    let (bars, lines, table) = (
        rect(0.0, 0.0, 16.0, 16.0),
        rect(16.0, 0.0, 16.0, 16.0),
        rect(0.0, 0.0, 16.0, 8.0),
    );
    let tooltip = json!({ "lines": [{ "runs": [styled("Month: January", "#333333")] },
                                    { "runs": [styled("Sales: $193,950", "#333333")] }],
                          "actions": [] });
    let entries: Vec<Value> = [("Consumer", "#4e79a7"), ("Corporate", "#f28e2b"), ("Home Office", "#e15759")]
        .iter()
        .map(|(label, color)| json!({ "label": label, "color": color, "image": false, "selected": false }))
        .collect();
    let overview = &mut render.dashboards[0];
    overview.evidence = json!({
        "texts": [
            block("text-5", "text", "Orders overview"),
            block("monthly-sales", "worksheetTitle", "Monthly Sales"),
            block("legend-12", "legendTitle", "Segment"),
        ],
        "legends": [{ "zone": "legend-12", "kind": "color", "title": "Segment", "content": {
            "type": "categorical", "scrollable": false, "entries": entries.clone(),
        } }],
        "axes": [
            { "zone": "sales-by-region", "axes": [{ "position": "bottom", "ticks": ["$0", "$500K", "$1M"],
                                                    "rect": { "x": 20.0, "y": 450.0, "width": 300.0, "height": 20.0 } }],
              "headers": [{ "position": "left", "labels": ["Central", "East", "South", "West"] }] },
            { "zone": "monthly-sales", "axes": [{ "position": "left", "ticks": ["0", "100K", "200K"],
                                                  "rect": { "x": 0.0, "y": 20.0, "width": 40.0, "height": 500.0 } }],
              "titles": [{ "position": "left", "text": "Sales" }] },
        ],
        "tooltips": [{ "zone": "monthly-sales", "tooltips": [tooltip.clone()] }],
        "plots": [plot("sales-by-region", bars), plot("monthly-sales", lines)],
    });
    overview.marks = Some(png(32, 16, &[(bars, BLUE), (lines, ORANGE)]));
    let details = &mut render.dashboards[1];
    details.evidence = json!({
        "texts": [block("text-2", "text", "About these figures")],
        "axes": [{ "zone": "segment-summary",
                   "headers": [{ "position": "top", "labels": ["Sales", "Profit"] },
                               { "position": "left", "labels": ["Consumer", "Corporate", "Home Office"] }] }],
        "plots": [plot("segment-summary", table)],
    });
    details.marks = Some(png(16, 8, &[(table, BLUE)]));
    let tab = &mut render.dashboards[2];
    tab.evidence = json!({
        "texts": [
            block("monthly-sales", "worksheetTitle", "Monthly Sales"),
            block("legend-4", "legendTitle", "Segment"),
        ],
        "legends": [{ "zone": "legend-4", "kind": "color", "title": "Segment", "content": {
            "type": "categorical", "scrollable": false, "entries": entries,
        } }],
        "axes": [{ "zone": "monthly-sales", "axes": [{ "position": "left", "ticks": ["0", "100K", "200K"],
                                                       "rect": { "x": 0.0, "y": 20.0, "width": 40.0, "height": 600.0 } }],
                   "titles": [{ "position": "left", "text": "Sales" }] }],
        "tooltips": [{ "zone": "monthly-sales", "tooltips": [tooltip] }],
        "plots": [plot("monthly-sales", lines)],
    });
    tab.marks = Some(png(32, 16, &[(lines, ORANGE)]));
}

/// Tableau's evidence as the oracle would capture it from a view that draws exactly what the app's
/// probe reports: each probe entry under the Tableau zone id of its zone, the mark colours counted
/// from the app's mark screenshot, every chart hovered.
fn mirror(input: &AppInput, render: &Render) -> EvidenceCapture {
    let sheets: Vec<Value> = input
        .dashboards
        .iter()
        .map(|dashboard| {
            let rendered = render.dashboards.iter().find(|r| r.dom_id == dashboard.dom_id).expect("rendered");
            let tab = dashboard.page_spec().unwrap().kind == rfm_ir::layout::PageKind::Worksheet;
            let id_of = |dom: &str| {
                let id = dashboard.zones.iter().find(|z| z.dom_id == dom).and_then(|z| z.zone_id).expect("zone id");
                if tab { id + 10 } else { id }
            };
            let keyed = |section: &str| -> Vec<Value> {
                rendered.evidence[section]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|item| {
                        let mut item = item.clone();
                        item["zone"] = json!(id_of(item["zone"].as_str().expect("zone")));
                        item
                    })
                    .collect()
            };
            let image = fidelity_image(rendered);
            let mut colours = Vec::new();
            let mut tooltips = Vec::new();
            for plot in rendered.evidence["plots"].as_array().into_iter().flatten() {
                let dom = plot["zone"].as_str().expect("zone");
                let r: rfm_ir::oracle::Rect = serde_json::from_value(plot["rect"].clone()).expect("rect");
                colours.push(crate::gates::evidence::colour::histogram(&image, id_of(dom), &r));
                let samples: Vec<Value> = rendered.evidence["tooltips"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| t["zone"] == dom)
                    .flat_map(|t| t["tooltips"].as_array().cloned().unwrap_or_default())
                    .map(|t| json!({ "point": { "x": 1.0, "y": 1.0 }, "lines": t["lines"], "actions": t["actions"], "embeddedViz": false }))
                    .collect();
                // Three hovers, each on a mark; one that showed nothing landed on a mark.
                let hovers: Vec<Value> = (0..3)
                    .map(|i| {
                        let shown = i < samples.len();
                        json!({
                            "point": { "x": 1.0, "y": 1.0 },
                            "reason": "spread",
                            "outcome": if shown { "shown" } else { "noTooltip" },
                            "cursor": "pointer",
                            "sample": if shown { json!(i) } else { Value::Null },
                        })
                    })
                    .collect();
                tooltips.push(json!({
                    "zone": id_of(dom),
                    "hovered": 3,
                    "shown": samples.len(),
                    "samples": samples,
                    "hovers": hovers,
                }));
            }
            let captured = |value: Value| json!({ "status": "captured", "value": value });
            let zones: Vec<Value> = if tab {
                tab_zones(dashboard)
            } else {
                dashboard
                    .zones
                    .iter()
                    .filter_map(|z| z.zone_id)
                    .map(|id| json!({ "id": id, "kind": "viz", "rect": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 } }))
                    .collect()
            };
            json!({
                "name": dashboard.name,
                "sheetType": if tab { "worksheet" } else { "dashboard" },
                "zones": zones,
                "texts": captured(json!(keyed("texts"))),
                "legends": captured(json!(keyed("legends"))),
                "controls": captured(json!(keyed("controls"))),
                "axes": captured(json!(keyed("axes"))),
                "markColours": captured(json!(colours)),
                "tooltips": captured(json!(tooltips)),
            })
        })
        .collect();
    evidence_capture(sheets)
}

fn fidelity_image(rendered: &DashboardRender) -> crate::gates::evidence::similarity::Image {
    crate::gates::evidence::similarity::Image::decode_png(rendered.marks.as_deref().expect("marks"))
        .expect("png")
}

/// The fixture's worksheets whose app shows no tooltip are those whose workbook switches
/// tooltips off.
fn switch_off_bare_tooltips(input: &mut AppInput, render: &Render) {
    let shown: BTreeSet<&str> = render
        .dashboards
        .iter()
        .flat_map(|d| d.evidence["tooltips"].as_array().into_iter().flatten())
        .filter(|t| t["tooltips"].as_array().is_some_and(|a| !a.is_empty()))
        .filter_map(|t| t["zone"].as_str())
        .collect();
    let bare: Vec<NodeId> = input
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .filter(|z| !shown.contains(z.dom_id.as_str()))
        .filter_map(|z| match &z.content {
            ZoneRender::Sheet { sheet, .. } => Some(sheet.clone()),
            _ => None,
        })
        .collect();
    for sheet in &mut input.sheets {
        if bare.contains(&sheet.id) {
            sheet.plan.as_mut().unwrap().tooltip_mode = TooltipMode::None;
        }
    }
}

fn evidence_setup() -> (AppInput, OracleCapture, Render, EvidenceCapture) {
    let (mut input, capture, mut render) = setup();
    with_evidence(&mut render);
    switch_off_bare_tooltips(&mut input, &render);
    let tableau = mirror(&input, &render);
    (input, capture, render, tableau)
}

fn view(tableau: EvidenceCapture) -> TableauView {
    TableauView::from_capture(tableau, std::path::Path::new("orders.evidence.json"))
}

/// Tableau's evidence with one value changed, at a JSON pointer below the overview's evidence.
fn changed(tableau: &EvidenceCapture, pointer: &str, value: Value) -> EvidenceCapture {
    changed_in(tableau, 0, pointer, value)
}

/// Tableau's evidence with one value changed, at a JSON pointer below the evidence of its `sheet`th
/// sheet.
fn changed_in(
    tableau: &EvidenceCapture,
    sheet: usize,
    pointer: &str,
    value: Value,
) -> EvidenceCapture {
    let mut json = serde_json::to_value(tableau).expect("serialise");
    *json
        .pointer_mut(&format!("/scenarios/0/sheets/{sheet}{pointer}"))
        .unwrap_or_else(|| panic!("{pointer}")) = value;
    serde_json::from_value(json).expect("evidence capture")
}

/// Every G4c check that did not pass, as (kind, zone, first difference).
fn evidence_failures(g4c: &G4cReport) -> Vec<(EvidenceCheckKind, String, String)> {
    g4c.dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .flat_map(|z| z.checks.iter().map(move |c| (z, c)))
        .filter(|(_, c)| c.outcome == GateOutcome::Fail)
        .map(|(z, c)| {
            let d = c
                .differences
                .first()
                .map(|d| format!("{} {}: {} / {}", d.kind, d.at, d.expected, d.actual))
                .unwrap_or_default();
            (c.check, z.zone.clone(), d)
        })
        .collect()
}

fn g4c_zone<'a>(g4c: &'a G4cReport, dom_id: &str) -> &'a rfm_ir::gates::G4cZone {
    g4c.dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .find(|z| z.zone == dom_id)
        .unwrap_or_else(|| panic!("{dom_id}"))
}

#[test]
fn g4c_fails_when_tableau_disagrees_with_the_three_member_title() {
    let (input, _, mut render, _) = evidence_setup();
    render.dashboards[0].evidence["texts"][1] = block("monthly-sales", "worksheetTitle", "A, B, C");
    let tableau = mirror(&input, &render);
    assert!(evidence_failures(&g4c(&input, &render, &view(tableau.clone()))).is_empty());

    let disagreement = changed(
        &tableau,
        "/texts/value/1/lines/0/runs/0/text",
        json!("A & B & C"),
    );
    let failed = evidence_failures(&g4c(&input, &render, &view(disagreement)));
    assert_eq!(failed.len(), 1, "{failed:?}");
    let (check, zone, difference) = &failed[0];
    assert_eq!(*check, EvidenceCheckKind::Text);
    assert_eq!(zone, "monthly-sales");
    assert!(
        difference.contains("A & B & C") && difference.contains("A, B, C"),
        "{difference}"
    );
}

#[test]
fn evidence_of_a_view_that_draws_what_the_app_draws_passes() {
    let (input, _, render, tableau) = evidence_setup();
    let g4c = g4c(&input, &render, &view(tableau));
    assert_eq!(evidence_failures(&g4c), Vec::new());
    // Every zone passes but the KPI card's: a composite reports no chart grammar, so its axes and
    // tooltips are not compared, and the gate cannot pass.
    for zone in g4c.dashboards.iter().flat_map(|d| &d.zones) {
        let expected = if zone.zone == "totals" {
            GateOutcome::NotEvaluable
        } else {
            GateOutcome::Pass
        };
        assert_eq!(zone.outcome, expected, "{}", zone.zone);
    }
    assert_eq!(
        g4c_zone(&g4c, "totals").checks[0]
            .not_evaluable
            .as_ref()
            .map(|n| n.reason),
        Some(AppNotEvaluableReason::NotAChart)
    );
    assert_eq!(g4c.outcome, GateOutcome::NotEvaluable);
    assert_eq!(g4c.evidence.status, EvidenceStatus::Compared);
    let counts: Vec<_> = g4c
        .evidence
        .checks
        .iter()
        .map(|c| (c.check, c.pass, c.fail, c.not_evaluable))
        .collect();
    // Sales by Region and the text table show no tooltip on the marks hovered, nor does the app.
    // The worksheet tab is compared as a page of its own: its title, legend, axes and marks.
    assert_eq!(
        counts,
        [
            (EvidenceCheckKind::Text, 6, 0, 0),
            (EvidenceCheckKind::Legend, 2, 0, 0),
            (EvidenceCheckKind::Axes, 4, 0, 1),
            (EvidenceCheckKind::Tooltips, 4, 0, 1),
            (EvidenceCheckKind::MarkColours, 4, 0, 1),
            (EvidenceCheckKind::GuideColours, 4, 0, 1),
            (EvidenceCheckKind::MarkGeometry, 4, 0, 1),
        ]
    );
    assert_eq!(g4c.evidence.mark_colours, 4);
    // The tooltip gate lists every zone that draws a worksheet, passing or not: the dashboard's
    // four and the worksheet tab's one.
    let lines: Vec<_> = g4c
        .tooltips
        .iter()
        .map(|l| (l.zone.as_str(), l.status, l.reason))
        .collect();
    assert_eq!(lines.len(), 5, "{lines:#?}");
    assert!(lines.contains(&(
        "totals",
        TooltipStatus::NotEvaluated,
        Some(TooltipReason::NotDrawn)
    )));
    assert!(lines.contains(&("sales-by-region", TooltipStatus::SwitchedOff, None)));
    assert_eq!(
        lines
            .iter()
            .filter(|l| **l == ("monthly-sales", TooltipStatus::Agreeing, None))
            .count(),
        2,
        "on the dashboard and on its tab: {lines:#?}"
    );
    let totals = g4c.evidence.tooltips.as_ref().expect("tooltip totals");
    assert_eq!(totals.not_evaluated, 1);
}

/// Hovers that landed on marks and showed no tooltip prove that Tableau shows none, whatever
/// the workbook's switch; hovers that do not say where they landed prove nothing, even though
/// the app shows none either and the workbook switches them off.
#[test]
fn a_hover_that_showed_no_tooltip_is_judged_only_when_it_landed() {
    let (mut input, _, render, tableau) = evidence_setup();
    let line = |input: &AppInput, tableau: &EvidenceCapture| {
        let g4c = g4c(input, &render, &view(tableau.clone()));
        let line = g4c
            .tooltips
            .iter()
            .find(|l| l.zone == "sales-by-region")
            .expect("line")
            .clone();
        (
            line.status,
            line.reason,
            g4c_zone(&g4c, "sales-by-region").outcome,
        )
    };
    let mut silent = serde_json::to_value(&tableau).expect("serialise");
    for zone in silent
        .pointer_mut("/scenarios/0/sheets/0/tooltips/value")
        .and_then(Value::as_array_mut)
        .expect("tooltips")
        .iter_mut()
        .filter(|z| z["samples"] == json!([]))
    {
        zone.as_object_mut().expect("zone").remove("hovers");
    }
    let silent: EvidenceCapture = serde_json::from_value(silent).expect("evidence capture");
    for mode in [TooltipMode::None, TooltipMode::Responsive] {
        for sheet in &mut input.sheets {
            sheet.plan.as_mut().unwrap().tooltip_mode = mode;
        }
        assert_eq!(
            line(&input, &tableau),
            (TooltipStatus::SwitchedOff, None, GateOutcome::Pass),
            "{mode:?}"
        );
        assert_eq!(
            line(&input, &silent),
            (
                TooltipStatus::NotEvaluated,
                Some(TooltipReason::HoverMissed),
                GateOutcome::NotEvaluable
            ),
            "{mode:?}"
        );
    }
}

#[test]
fn tooltips_are_judged_absent_only_when_a_hover_landed_on_a_mark() {
    let (input, _, render, tableau) = evidence_setup();
    let tooltips =
        |tableau: &EvidenceCapture| -> Vec<(String, GateOutcome, Option<AppNotEvaluableReason>)> {
            let g4c = g4c(&input, &render, &view(tableau.clone()));
            g4c.dashboards
                .iter()
                .flat_map(|d| &d.zones)
                .flat_map(|z| z.checks.iter().map(move |c| (z, c)))
                .filter(|(_, c)| c.check == EvidenceCheckKind::Tooltips)
                .map(|(z, c)| {
                    (
                        z.zone.clone(),
                        c.outcome,
                        c.not_evaluable.as_ref().map(|n| n.reason),
                    )
                })
                .collect()
        };
    // Rewrites the hovers of every zone that showed no tooltip.
    let rewritten = |hovers: Option<Value>| -> EvidenceCapture {
        let mut json = serde_json::to_value(&tableau).expect("serialise");
        let zones = json
            .pointer_mut("/scenarios/0/sheets/0/tooltips/value")
            .and_then(Value::as_array_mut)
            .expect("tooltips");
        for zone in zones.iter_mut().filter(|z| z["samples"] == json!([])) {
            match &hovers {
                Some(hovers) => zone["hovers"] = hovers.clone(),
                None => drop(zone.as_object_mut().expect("zone").remove("hovers")),
            }
        }
        serde_json::from_value(json).expect("evidence capture")
    };
    // Sales by Region shows no tooltip on the marks hovered, nor does the app: judged absent on
    // both sides, the check passes and is not listed on the zone.
    assert!(
        !tooltips(&tableau)
            .iter()
            .any(|(zone, ..)| zone == "sales-by-region")
    );
    assert_eq!(
        g4c_zone(
            &g4c(&input, &render, &view(tableau.clone())),
            "sales-by-region"
        )
        .outcome,
        GateOutcome::Pass
    );
    let absent = ["sales-by-region".to_string()];
    let insufficient = |after: &[(String, GateOutcome, Option<AppNotEvaluableReason>)]| {
        for zone in &absent {
            let (_, outcome, reason) = after
                .iter()
                .find(|(z, ..)| z == zone)
                .unwrap_or_else(|| panic!("{zone}"));
            assert_eq!(*outcome, GateOutcome::NotEvaluable, "{zone}");
            assert_eq!(
                *reason,
                Some(AppNotEvaluableReason::EvidenceInsufficient),
                "{zone}"
            );
        }
    };
    // A capture made before hovers were recorded cannot tell tooltips off from hovers that
    // missed; nor can hovers that all missed.
    insufficient(&tooltips(&rewritten(None)));
    let missed = json!([{ "point": { "x": 1.0, "y": 1.0 }, "reason": "first", "outcome": "missed", "cursor": "default" }]);
    insufficient(&tooltips(&rewritten(Some(missed))));
}

fn quiet_hover_on_the_remapped_layer(template: TextTemplate) -> (TooltipLine, GateOutcome) {
    let (mut input, _, mut render, tableau) = evidence_setup();
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "monthly-sales")
        .unwrap();
    let mut layer = sheet.plan.as_ref().unwrap().layers[0].clone();
    layer.tooltip = Some(TooltipPlan {
        shown: true,
        template: Some(template),
    });
    sheet.plan.as_mut().unwrap().layers.push(layer);
    let chart = sheet.chart.as_mut().unwrap();
    chart.layers.insert(0, chart.layers[0].clone());
    chart.layers[0].plan_layer = 1;

    let tooltips = render.dashboards[0].evidence["tooltips"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["zone"] == "monthly-sales")
        .unwrap();
    tooltips["marks"] = json!([
        { "layer": 0, "values": ["Quiet"], "reach": true },
        { "layer": 1, "values": ["Other"], "tooltip": 0, "reach": true }
    ]);

    let id = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.dom_id == "monthly-sales")
        .and_then(|z| z.zone_id)
        .unwrap();
    let mut capture = serde_json::to_value(tableau).unwrap();
    let zones = capture["scenarios"][0]["sheets"][0]["tooltips"]["value"]
        .as_array_mut()
        .unwrap();
    *zones.iter_mut().find(|z| z["zone"] == id).unwrap() = json!({
        "zone": id, "hovered": 1, "shown": 0, "samples": [],
        "hovers": [{
            "point": { "x": 1.0, "y": 1.0 }, "reason": "first", "outcome": "noTooltip",
            "mark": {
                "tuple": 1, "pane": [0, 0], "layer": 1,
                "values": [{"field": "Category", "value": {"value": "Quiet", "formatted": "Quiet"}}]
            }
        }]
    });
    let report = g4c(
        &input,
        &render,
        &view(serde_json::from_value(capture).unwrap()),
    );
    let outcome = g4c_zone(&report, "monthly-sales")
        .checks
        .iter()
        .find(|c| c.check == EvidenceCheckKind::Tooltips)
        .map_or(GateOutcome::Pass, |c| c.outcome);
    let line = report
        .tooltips
        .into_iter()
        .find(|l| l.dashboard == "Overview" && l.zone == "monthly-sales")
        .unwrap();
    (line, outcome)
}

#[test]
fn quiet_hover_is_missed_when_its_plan_layer_has_text() {
    let (line, outcome) = quiet_hover_on_the_remapped_layer(TextTemplate {
        parts: vec![TemplatePart::Text {
            text: "Details".to_owned(),
            style: TextStyle::default(),
        }],
    });
    assert_eq!((line.compared, line.agreeing, line.differing), (0, 0, 0));
    assert_eq!(line.status, TooltipStatus::NotEvaluated);
    assert_eq!(line.reason, Some(TooltipReason::HoverMissed));
    assert_eq!(outcome, GateOutcome::NotEvaluable);
}

#[test]
fn quiet_hover_agrees_on_a_responsive_worksheets_empty_template() {
    let (line, outcome) = quiet_hover_on_the_remapped_layer(TextTemplate::default());
    assert_eq!(line.tableau_shows, TooltipMode::Responsive);
    assert_eq!((line.compared, line.agreeing, line.differing), (1, 1, 0));
    assert_eq!(line.status, TooltipStatus::Agreeing);
    assert_eq!(outcome, GateOutcome::Pass);
}

#[test]
fn unpaired_mark_window_check_is_only_made_where_a_hovered_row_is_outside() {
    let (mut input, _, mut render, tableau) = evidence_setup();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .unwrap();
    fixture.rows = ["January", "February", "March", "April", "May"]
        .map(|month| vec![json!(month)])
        .to_vec();
    chart(&mut render, "monthly-sales")["window"] =
        json!({"by": "rows", "first": 0, "shown": 2, "total": 5});
    let drawn = &mut render.dashboards[0].evidence["tooltips"][0];
    drawn["marks"] = json!([
        {"layer": 0, "values": ["January"], "tooltip": 0, "reach": true},
        {"layer": 0, "values": ["February"], "reach": true}
    ]);
    drawn["marksComplete"] = json!(true);
    let id = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.dom_id == "monthly-sales")
        .and_then(|z| z.zone_id)
        .unwrap();
    let mut capture = serde_json::to_value(tableau).unwrap();
    let zones = capture["scenarios"][0]["sheets"][0]["tooltips"]["value"]
        .as_array_mut()
        .unwrap();
    let zone = zones.iter_mut().find(|z| z["zone"] == id).unwrap();
    zone["samples"].as_array_mut().unwrap().push(json!({
        "point": {"x": 2.0, "y": 2.0}, "actions": [], "embeddedViz": false,
        "lines": [{"runs": [styled("Month: April", "#333333")]}]
    }));
    zone["shown"] = json!(2);
    zone["hovered"] = json!(2);
    zone["hovers"] = json!([("January", 0), ("April", 1)].map(|(month, sample)| json!({
        "point": {"x": 1.0, "y": 1.0}, "reason": "first", "outcome": "shown", "sample": sample,
        "mark": {
            "tuple": sample, "pane": [0, 0], "layer": 0,
            "values": [{"field": "Month", "value": {"value": month, "formatted": month}}]
        }
    })));
    let report = g4c(
        &input,
        &render,
        &view(serde_json::from_value(capture).unwrap()),
    );
    let mut checks = report
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter().map(move |z| (d, z)))
        .flat_map(|(d, z)| z.checks.iter().map(move |c| (d, z, c)))
        .filter(|(_, _, c)| serde_json::to_value(c.check).unwrap() == "markWindow");
    let (dashboard, zone, check) = checks.next().expect("a mark-window check");
    assert!(
        checks.next().is_none(),
        "other zones have no mark-window check"
    );
    assert_eq!(
        (dashboard.dashboard.as_str(), zone.zone.as_str()),
        ("Overview", "monthly-sales")
    );
    assert_eq!(check.outcome, GateOutcome::Fail);
    assert_eq!(check.differences.len(), 1);
    assert_eq!(
        serde_json::to_value(&check.differences[0]).unwrap(),
        json!({
            "kind": "markWindow",
            "at": "zone monthly-sales sample 2",
            "expected": "Month = April in view",
            "actual": "row 4 of 5 of the app's rows; the app shows 1–2 of 5 (by rows)",
            "direction": "missingFromApp"
        })
    );
}

#[test]
fn an_omission_the_app_states_is_listed_on_its_zone_and_moves_no_outcome() {
    let (input, _, mut render, tableau) = evidence_setup();
    let before = g4c(&input, &render, &view(tableau.clone()));
    render.dashboards[0].evidence["omissions"] =
        json!([{ "zone": "monthly-sales", "text": "Streets not shown" }]);
    let after = g4c(&input, &render, &view(tableau));
    assert_eq!(
        g4c_zone(&after, "monthly-sales").omissions,
        ["Streets not shown"]
    );
    assert!(g4c_zone(&after, "sales-by-region").omissions.is_empty());
    let outcomes = |g: &G4cReport| -> Vec<_> {
        g.dashboards
            .iter()
            .flat_map(|d| &d.zones)
            .map(|z| (z.zone.clone(), z.outcome, z.checks.clone()))
            .collect()
    };
    assert_eq!(outcomes(&after), outcomes(&before));
    assert_eq!(after.evidence, before.evidence);
}

#[test]
fn a_composite_built_on_the_grammar_is_checked_as_a_chart() {
    let (mut input, _, mut render) = setup();
    with_evidence(&mut render);
    // The KPI card becomes a single-value card: a composite drawn by the chart grammar, which
    // reports its plot and its tooltip to the probe as any chart does.
    render.sheets[0].grammar = true;
    let overview = &mut render.dashboards[0];
    overview.snapshot["charts"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": "totals", "status": "rendered", "grammar": {} }));
    let tooltip =
        json!({ "lines": [{ "runs": [styled("Sales: $2.3M", "#333333")] }], "actions": [] });
    overview.evidence["plots"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "zone": "totals", "rect": rect(0.0, 0.0, 16.0, 16.0) }));
    overview.evidence["tooltips"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "zone": "totals", "tooltips": [tooltip] }));
    switch_off_bare_tooltips(&mut input, &render);
    let tableau = mirror(&input, &render);
    let g4c_ = g4c(&input, &render, &view(tableau.clone()));
    let totals = g4c_zone(&g4c_, "totals");
    assert_eq!(totals.outcome, GateOutcome::Pass, "{totals:#?}");
    assert!(totals.mark_colours.is_some());
    assert_eq!(g4c_.outcome, GateOutcome::Pass);

    // Its tooltip is now compared: one the app does not show fails there.
    render.dashboards[0].evidence["tooltips"]
        .as_array_mut()
        .unwrap()
        .retain(|t| t["zone"] != "totals");
    let failures = evidence_failures(&g4c(&input, &render, &view(tableau.clone())));
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert_eq!(
        (failures[0].0, failures[0].1.as_str()),
        (EvidenceCheckKind::Tooltips, "totals")
    );

    // When the app's evidence says why it lists none, the tooltip line names it.
    render.dashboards[0].evidence["tooltips"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "zone": "totals", "tooltips": [], "empty": "noTemplate" }));
    let g4c_ = g4c(&input, &render, &view(tableau));
    let line = g4c_
        .tooltips
        .iter()
        .find(|l| l.zone == "totals")
        .expect("totals line");
    assert_eq!(
        (line.status, line.app_empty.as_slice()),
        (
            TooltipStatus::AppShowsNone,
            &[AppTooltipsEmpty::NoTemplate][..]
        ),
        "{line:#?}"
    );
    assert!(
        line.detail
            .as_deref()
            .is_some_and(|d| d.ends_with("(the app's evidence says why: noTemplate)")),
        "{line:#?}"
    );
}

#[test]
fn controls_are_paired_with_tableau_s_in_their_zone() {
    let (input, _, mut render) = setup();
    with_evidence(&mut render);
    let control = json!({ "zone": "legend-12", "kind": "filter", "title": "Segment",
                          "mode": "slider", "members": [], "membersComplete": true,
                          "readouts": ["10", "250"], "classes": [] });
    render.dashboards[0].evidence["controls"] = json!([control]);
    let tableau = mirror(&input, &render);
    let control_checks = |g4c: &G4cReport| -> Vec<(GateOutcome, String)> {
        g4c_zone(g4c, "legend-12")
            .checks
            .iter()
            .filter(|c| c.check == EvidenceCheckKind::Control)
            .map(|c| {
                let d = c.differences.first();
                (
                    c.outcome,
                    d.map(|d| format!("{} {}", d.kind, d.actual))
                        .unwrap_or_default(),
                )
            })
            .collect()
    };
    // A check that passes is counted, not kept on the zone.
    let passed = g4c(&input, &render, &view(tableau.clone()));
    assert_eq!(g4c_zone(&passed, "legend-12").outcome, GateOutcome::Pass);
    assert!(
        passed
            .evidence
            .checks
            .iter()
            .any(|c| c.check == EvidenceCheckKind::Control && c.pass == 1)
    );

    render.dashboards[0].evidence["controls"][0]["readouts"] = json!(["10", "300"]);
    assert_eq!(
        control_checks(&g4c(&input, &render, &view(tableau.clone()))),
        [(GateOutcome::Fail, "controlReadouts 10 | 300".to_owned())]
    );

    render.dashboards[0].evidence["controls"] = json!([]);
    assert_eq!(
        control_checks(&g4c(&input, &render, &view(tableau))),
        [(
            GateOutcome::Fail,
            "visibility (the app draws no control)".to_owned()
        )]
    );
}

#[test]
fn each_difference_from_the_rendered_view_fails_where_it_is() {
    let (input, _, render, tableau) = evidence_setup();
    let cases = [
        (
            "/texts/value/0/lines/0/runs/0/color",
            json!("#666666"),
            EvidenceCheckKind::Text,
            "text-5",
        ),
        (
            "/legends/value/0/content/entries/2/color",
            json!("#76b7b2"),
            EvidenceCheckKind::Legend,
            "legend-12",
        ),
        (
            "/axes/value/1/axes/0/ticks/2",
            json!("200,000"),
            EvidenceCheckKind::Axes,
            "monthly-sales",
        ),
        (
            "/tooltips/value/1/samples/0/lines/1/runs/0/fontWeight",
            json!(700),
            EvidenceCheckKind::Tooltips,
            "monthly-sales",
        ),
    ];
    for (pointer, value, kind, at) in cases {
        let g4c = g4c(&input, &render, &view(changed(&tableau, pointer, value)));
        let failures = evidence_failures(&g4c);
        assert_eq!(failures.len(), 1, "{pointer}: {failures:#?}");
        assert_eq!(
            (failures[0].0, failures[0].1.as_str()),
            (kind, at),
            "{pointer}"
        );
        assert_eq!(g4c.outcome, GateOutcome::Fail, "{pointer}");
    }
}

#[test]
fn a_worksheet_tab_is_compared_with_the_published_worksheets_evidence_under_its_own_ids() {
    let (input, _, render, tableau) = evidence_setup();
    let changed = changed_in(
        &tableau,
        2,
        "/legends/value/0/content/entries/2/color",
        json!("#76b7b2"),
    );
    let g4c = g4c(&input, &render, &view(changed));
    let tab = g4c
        .dashboards
        .iter()
        .find(|d| d.dashboard == "Monthly Sales")
        .expect("the tab");
    let failing: Vec<_> = tab
        .zones
        .iter()
        .filter(|z| z.outcome == GateOutcome::Fail)
        .map(|z| z.zone.as_str())
        .collect();
    assert_eq!(failing, ["legend-4"]);
    assert_eq!(evidence_failures(&g4c).len(), 1);
}

#[test]
fn a_worksheet_shown_as_a_tab_is_not_listed_as_uncompared() {
    let (input, _, render, tableau) = evidence_setup();
    let mut json = serde_json::to_value(&tableau).expect("serialise");
    let sheets = json
        .pointer_mut("/scenarios/0/sheets")
        .and_then(Value::as_array_mut)
        .expect("sheets");
    sheets.push(json!({ "name": "Sales by Region", "sheetType": "worksheet", "zones": [] }));
    let tableau: EvidenceCapture = serde_json::from_value(json).expect("evidence capture");
    let g4c = g4c(&input, &render, &view(tableau));
    assert_eq!(g4c.evidence.uncompared, ["Sales by Region"]);
}

/// The overview's app mark screenshot replaced by one with `fills` (the bars' plot is
/// `(0, 0, 16, 16)`, the line chart's `(16, 0, 16, 16)`).
fn app_marks(render: &mut Render, fills: &[(PixelRect, [u8; 4])]) {
    render.dashboards[0].marks = Some(png(32, 16, fills));
}

/// The colour checks that did not pass, by kind and zone, with each difference's kind.
fn colour_outcomes(
    g4c: &G4cReport,
    zone: &str,
) -> Vec<(EvidenceCheckKind, GateOutcome, Vec<String>)> {
    g4c_zone(g4c, zone)
        .checks
        .iter()
        .filter(|c| {
            matches!(
                c.check,
                EvidenceCheckKind::MarkColours
                    | EvidenceCheckKind::GuideColours
                    | EvidenceCheckKind::MarkGeometry
            )
        })
        .map(|c| {
            (
                c.check,
                c.outcome,
                c.differences.iter().map(|d| d.kind.clone()).collect(),
            )
        })
        .collect()
}

#[test]
fn a_changed_palette_colour_fails_the_mark_colours_where_it_is() {
    let (input, _, mut render, tableau) = evidence_setup();
    let (bars, lines) = (rect(0.0, 0.0, 16.0, 16.0), rect(16.0, 0.0, 16.0, 16.0));
    app_marks(
        &mut render,
        &[(bars, [0xe1, 0x57, 0x59, 255]), (lines, ORANGE)],
    );
    let g4c = g4c(&input, &render, &view(tableau));
    assert_eq!(g4c.outcome, GateOutcome::Fail);
    let failures = evidence_failures(&g4c);
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert_eq!(
        (failures[0].0, failures[0].1.as_str()),
        (EvidenceCheckKind::MarkColours, "sales-by-region")
    );
    // No colour in common, so no shape to compare: the geometry is not evaluable, never a pass.
    assert_eq!(
        colour_outcomes(&g4c, "sales-by-region"),
        [
            (
                EvidenceCheckKind::MarkColours,
                GateOutcome::Fail,
                vec!["markColour".to_owned(), "markColour".to_owned()]
            ),
            (
                EvidenceCheckKind::MarkGeometry,
                GateOutcome::NotEvaluable,
                Vec::new()
            ),
        ]
    );
    let colours = g4c_zone(&g4c, "sales-by-region")
        .mark_colours
        .as_ref()
        .expect("mark colours");
    assert!(colours.tableau.is_some() && colours.app.is_some());
}

#[test]
fn colours_captured_at_another_device_pixel_ratio_are_not_compared() {
    let (input, _, mut render, mut tableau) = evidence_setup();
    let (bars, lines) = (rect(0.0, 0.0, 16.0, 16.0), rect(16.0, 0.0, 16.0, 16.0));
    app_marks(
        &mut render,
        &[(bars, [0xe1, 0x57, 0x59, 255]), (lines, ORANGE)],
    );
    tableau.device_scale_factor = Some(2.0);
    let g4c = g4c(&input, &render, &view(tableau));
    let not_evaluable = |kind| (kind, GateOutcome::NotEvaluable, Vec::<String>::new());
    assert_eq!(
        colour_outcomes(&g4c, "sales-by-region"),
        [
            not_evaluable(EvidenceCheckKind::MarkColours),
            not_evaluable(EvidenceCheckKind::GuideColours),
            not_evaluable(EvidenceCheckKind::MarkGeometry),
        ]
    );
    assert!(evidence_failures(&g4c).is_empty());
}

/// Tableau's evidence with the overview's custom shapes set to `shapes`.
fn with_custom_shapes(
    mut tableau: EvidenceCapture,
    shapes: Evidence<Vec<ZoneShapes>>,
) -> EvidenceCapture {
    tableau.scenarios[0].sheets[0].custom_shapes = Some(shapes);
    tableau
}

fn icon(key: &str) -> CustomShape {
    CustomShape {
        key: key.to_owned(),
        width: 39,
        height: 39,
    }
}

/// The checks of `zone` made for custom shapes, or set aside for them, as (kind, reason).
fn shape_outcomes(
    g4c: &G4cReport,
    zone: &str,
) -> Vec<(EvidenceCheckKind, Option<AppNotEvaluableReason>)> {
    g4c_zone(g4c, zone)
        .checks
        .iter()
        .filter(|c| {
            matches!(
                c.check,
                EvidenceCheckKind::CustomShapes
                    | EvidenceCheckKind::MarkColours
                    | EvidenceCheckKind::GuideColours
                    | EvidenceCheckKind::MarkGeometry
            )
        })
        .map(|c| (c.check, c.not_evaluable.as_ref().map(|n| n.reason)))
        .collect()
}

#[test]
fn custom_shapes_tableau_draws_are_named_and_set_the_marks_pixels_aside() {
    let (input, _, mut render, tableau) = evidence_setup();
    let (bars, lines) = (rect(0.0, 0.0, 16.0, 16.0), rect(16.0, 0.0, 16.0, 16.0));
    app_marks(
        &mut render,
        &[(bars, [0xe1, 0x57, 0x59, 255]), (lines, ORANGE)],
    );
    let zone = g4c_zone(
        &g4c(&input, &render, &view(tableau.clone())),
        "sales-by-region",
    )
    .zone_id
    .expect("zone id");
    let shapes = vec![ZoneShapes {
        zone,
        shapes: vec![
            icon("sha256:0123456789abcdef"),
            icon("sha256:fedcba9876543210"),
        ],
    }];
    let g4c = g4c(
        &input,
        &render,
        &view(with_custom_shapes(tableau, Evidence::Captured(shapes))),
    );
    // The bars' changed colour no longer fails: Tableau's marks there are images. The geometry
    // keeps its own reason (no colour in common), and the guides still pass.
    assert_eq!(evidence_failures(&g4c), Vec::new());
    assert_eq!(
        shape_outcomes(&g4c, "sales-by-region"),
        [
            (
                EvidenceCheckKind::CustomShapes,
                Some(AppNotEvaluableReason::CustomShapesNotDrawn)
            ),
            (
                EvidenceCheckKind::MarkColours,
                Some(AppNotEvaluableReason::CustomShapesNotDrawn)
            ),
            (
                EvidenceCheckKind::MarkGeometry,
                Some(AppNotEvaluableReason::EvidenceInsufficient)
            ),
        ]
    );
    let message = g4c_zone(&g4c, "sales-by-region")
        .checks
        .iter()
        .find(|c| c.check == EvidenceCheckKind::CustomShapes)
        .and_then(|c| c.not_evaluable.as_ref())
        .map(|n| n.message.as_str());
    assert_eq!(
        message,
        Some(
            "Tableau draws the zone's marks with 2 custom shape images \
             (sha256:0123456789abcdef 39×39 px, sha256:fedcba9876543210 39×39 px), which the app \
             does not draw"
        )
    );
    // A zone the capture does not list draws none: nothing is said about custom shapes there.
    let other = g4c
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .filter(|z| z.zone != "sales-by-region")
        .flat_map(|z| &z.checks)
        .filter(|c| c.check == EvidenceCheckKind::CustomShapes)
        .count();
    assert_eq!(other, 0);
}

#[test]
fn custom_shapes_that_failed_to_capture_are_not_evaluable_on_every_chart_zone() {
    let (input, _, mut render, tableau) = evidence_setup();
    let (bars, lines) = (rect(0.0, 0.0, 16.0, 16.0), rect(16.0, 0.0, 16.0, 16.0));
    app_marks(
        &mut render,
        &[(bars, [0xe1, 0x57, 0x59, 255]), (lines, ORANGE)],
    );
    let failed = Evidence::Failed(Failure::new(
        FailureReason::InvalidResult,
        "the application model was not found",
    ));
    let g4c = g4c(&input, &render, &view(with_custom_shapes(tableau, failed)));
    // Whether the marks are images is unknown, so the colours are compared as before.
    assert_eq!(
        shape_outcomes(&g4c, "sales-by-region"),
        [
            (
                EvidenceCheckKind::CustomShapes,
                Some(AppNotEvaluableReason::EvidenceMissing)
            ),
            (EvidenceCheckKind::MarkColours, None),
            (
                EvidenceCheckKind::MarkGeometry,
                Some(AppNotEvaluableReason::EvidenceInsufficient)
            ),
        ]
    );
    let counts = g4c
        .evidence
        .checks
        .iter()
        .find(|c| c.check == EvidenceCheckKind::CustomShapes)
        .map(|c| (c.pass, c.fail, c.not_evaluable));
    // Every chart zone of the overview, and none of the worksheet tab, whose capture is its own.
    let zones: Vec<_> = g4c
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter().map(move |z| (d.dashboard.as_str(), z)))
        .filter(|(_, z)| {
            z.checks
                .iter()
                .any(|c| c.check == EvidenceCheckKind::CustomShapes)
        })
        .map(|(d, z)| (d, z.zone.as_str()))
        .collect();
    assert_eq!(
        zones,
        [
            ("Overview", "sales-by-region"),
            ("Overview", "monthly-sales")
        ]
    );
    assert_eq!(counts, Some((0, 0, 2)));
}

/// Tableau's display order of the overview's `zone`: the given region rows, no column header.
fn with_region_order(
    mut tableau: EvidenceCapture,
    zone: i64,
    field: &str,
    texts: &[&str],
) -> EvidenceCapture {
    let side = |levels: Vec<OrderLevel>, texts: &[&str]| OrderSide {
        levels,
        members: texts
            .iter()
            .map(|t| OrderMember {
                level: 0,
                parent: None,
                text: Some((*t).to_owned()),
                drawn: None,
                offset: 0.0,
                size: 20.0,
            })
            .collect(),
        extent: 20.0 * texts.len() as f64,
    };
    let rows = vec![OrderLevel {
        field: field.to_owned(),
        caption: "Region".to_owned(),
        hidden: false,
        location: HeaderLocation::Left,
    }];
    tableau.scenarios[0].sheets[0].order = Some(Evidence::Captured(vec![ZoneOrder {
        zone,
        order: Evidence::Captured(HeaderOrder {
            rows: side(rows, texts),
            columns: side(Vec::new(), &[]),
        }),
    }]));
    tableau
}

#[test]
fn header_order_is_compared_where_tableau_reads_it() {
    let (input, _, mut render, tableau) = evidence_setup();
    let region = input
        .queries
        .iter()
        .flat_map(|q| &q.fields)
        .find(|f| f.key == "region")
        .expect("region")
        .tableau_id
        .clone();
    let before = g4c(&input, &render, &view(tableau.clone()));
    assert!(
        before
            .evidence
            .checks
            .iter()
            .all(|c| c.check != EvidenceCheckKind::MemberOrder),
        "a capture without the section makes no order check"
    );
    let zone = g4c_zone(&before, "sales-by-region")
        .zone_id
        .expect("zone id");
    let chart = render.dashboards[0].snapshot["charts"]
        .as_array_mut()
        .expect("charts")
        .iter_mut()
        .find(|c| c["zone"] == "sales-by-region")
        .expect("chart");
    let members: Vec<Value> = ["Central", "East", "South", "West"]
        .iter()
        .map(|m| json!({ "level": 0, "parent": null, "label": m }))
        .collect();
    chart["grammar"]["order"] = json!({
        "rows": { "levels": [{ "field": "region", "visible": true }], "members": members, "complete": true },
        "columns": { "levels": [], "members": [], "complete": true },
    });
    let order_checks = |report: &G4cReport| -> Vec<(GateOutcome, Vec<String>)> {
        g4c_zone(report, "sales-by-region")
            .checks
            .iter()
            .filter(|c| c.check == EvidenceCheckKind::MemberOrder)
            .map(|c| {
                (
                    c.outcome,
                    c.differences.iter().map(|d| d.at.clone()).collect(),
                )
            })
            .collect()
    };

    let same = ["Central", "East", "South", "West"];
    let passed = g4c(
        &input,
        &render,
        &view(with_region_order(tableau.clone(), zone, &region, &same)),
    );
    assert_eq!(order_checks(&passed), []);
    let tally = passed
        .evidence
        .checks
        .iter()
        .find(|c| c.check == EvidenceCheckKind::MemberOrder)
        .map(|c| c.pass);
    assert_eq!(tally, Some(1));

    let by_sales = ["West", "East", "Central", "South"];
    let failed = g4c(
        &input,
        &render,
        &view(with_region_order(tableau, zone, &region, &by_sales)),
    );
    assert_eq!(
        order_checks(&failed),
        [(
            GateOutcome::Fail,
            vec!["rows level 1, member 1 of 4".to_owned()]
        )]
    );
}

#[test]
fn a_changed_guide_colour_and_a_thinner_bar_fail_their_own_checks() {
    let (input, _, mut render) = setup();
    with_evidence(&mut render);
    let lines = rect(16.0, 0.0, 16.0, 16.0);
    let gridline = |colour: u8| (rect(0.0, 14.0, 16.0, 2.0), [colour, colour, colour, 255]);
    let bar = rect(0.0, 0.0, 16.0, 12.0);
    app_marks(&mut render, &[(bar, BLUE), gridline(0xe6), (lines, ORANGE)]);
    let tableau = mirror(&input, &render);

    // The gridline two shades darker (ΔE about 15) fails the guides, not the marks.
    app_marks(&mut render, &[(bar, BLUE), gridline(0xbd), (lines, ORANGE)]);
    let g4c_ = g4c(&input, &render, &view(tableau.clone()));
    assert_eq!(
        colour_outcomes(&g4c_, "sales-by-region"),
        [(
            EvidenceCheckKind::GuideColours,
            GateOutcome::Fail,
            vec!["guideColour".to_owned(); 2]
        )]
    );

    // A bar a third as thick fails the geometry, not the colours.
    app_marks(
        &mut render,
        &[
            (rect(0.0, 0.0, 16.0, 4.0), BLUE),
            gridline(0xe6),
            (lines, ORANGE),
        ],
    );
    let g4c_ = g4c(&input, &render, &view(tableau));
    assert_eq!(
        colour_outcomes(&g4c_, "sales-by-region"),
        [(
            EvidenceCheckKind::MarkGeometry,
            GateOutcome::Fail,
            vec!["markThickness".to_owned()]
        )]
    );
}

#[test]
fn a_bolder_stroke_in_panes_of_text_is_named_its_weight() {
    let (mut input, _, mut render) = setup();
    with_evidence(&mut render);
    let sheet = input
        .sheets
        .iter_mut()
        .find(|s| s.dom_id == "sales-by-region")
        .expect("sheet");
    for layer in &mut sheet.plan.as_mut().unwrap().layers {
        layer.mark = rfm_ir::visual::MarkType::Text;
    }
    // Two strokes, so the thinner side still has the pixels a shape is measured on.
    let strokes = |height: f64| {
        [
            (rect(0.0, 3.0, 16.0, height), BLUE),
            (rect(0.0, 10.0, 16.0, height), BLUE),
        ]
    };
    app_marks(&mut render, &strokes(2.0));
    let tableau = mirror(&input, &render);
    app_marks(&mut render, &strokes(4.0));
    let g4c_ = g4c(&input, &render, &view(tableau));
    assert_eq!(
        colour_outcomes(&g4c_, "sales-by-region"),
        [(
            EvidenceCheckKind::MarkGeometry,
            GateOutcome::Fail,
            vec!["textWeight".to_owned()]
        )]
    );
}

#[test]
fn pane_colours_tableau_did_not_count_whole_are_not_evaluable() {
    let (input, _, mut render, tableau) = evidence_setup();
    let mut json = serde_json::to_value(&tableau).expect("serialise");
    json.pointer_mut("/scenarios/0/sheets/0/markColours/value/0")
        .and_then(Value::as_object_mut)
        .expect("bars' mark colours")
        .insert(
            "coverage".to_owned(),
            json!({ "status": "partial", "reasons": ["the panes scroll"] }),
        );
    let partial: EvidenceCapture = serde_json::from_value(json).expect("evidence capture");
    // Even a wrong palette: the count it would be judged on is not whole.
    app_marks(
        &mut render,
        &[
            (rect(0.0, 0.0, 16.0, 16.0), [0xe1, 0x57, 0x59, 255]),
            (rect(16.0, 0.0, 16.0, 16.0), ORANGE),
        ],
    );
    let g4c = g4c(&input, &render, &view(partial));
    assert_eq!(evidence_failures(&g4c), Vec::new());
    let zone = g4c_zone(&g4c, "sales-by-region");
    assert_eq!(zone.outcome, GateOutcome::NotEvaluable);
    for kind in [
        EvidenceCheckKind::MarkColours,
        EvidenceCheckKind::GuideColours,
        EvidenceCheckKind::MarkGeometry,
    ] {
        let check = zone.checks.iter().find(|c| c.check == kind).expect("check");
        let why = check.not_evaluable.as_ref().expect("not evaluable");
        assert_eq!(
            why.reason,
            AppNotEvaluableReason::EvidenceInsufficient,
            "{kind:?}"
        );
        assert!(why.message.contains("the panes scroll"), "{kind:?}");
    }
}

/// The app's axes for one zone replaced, in its probe's evidence.
fn app_axes(render: &mut Render, zone: &str, axes: Value) {
    let entry = render.dashboards[0].evidence["axes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|a| a["zone"] == zone)
        .unwrap();
    entry["axes"] = axes;
}

#[test]
fn an_axis_drawn_once_by_tableau_and_once_per_pane_by_the_app_fails() {
    let (input, _, mut render, tableau) = evidence_setup();
    let axes: Vec<Value> = [20.0, 190.0, 360.0]
        .iter()
        .map(|y| {
            json!({ "position": "left", "ticks": ["0", "100K", "200K"],
                         "rect": { "x": 0.0, "y": y, "width": 40.0, "height": 160.0 } })
        })
        .collect();
    app_axes(&mut render, "monthly-sales", json!(axes));
    let g4c = g4c(&input, &render, &view(tableau));
    let failures = evidence_failures(&g4c);
    assert_eq!(
        failures,
        [(
            EvidenceCheckKind::Axes,
            "monthly-sales".to_owned(),
            "axisCount left axes: 1: [0 | 100K | 200K] / 3: [0 | 100K | 200K] [0 | 100K | 200K] \
             [0 | 100K | 200K]"
                .to_owned()
        )]
    );
}

#[test]
fn an_axis_with_other_ticks_over_the_same_range_fails() {
    let (input, _, mut render, tableau) = evidence_setup();
    let app = json!({ "position": "left", "ticks": ["0", "50K", "100K", "150K", "200K"],
                      "rect": { "x": 0.0, "y": 20.0, "width": 40.0, "height": 500.0 } });
    app_axes(&mut render, "monthly-sales", json!([app]));
    let failures = evidence_failures(&g4c(&input, &render, &view(tableau)));
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert_eq!(
        failures[0].2,
        "axisTicks left axis 1 of 1: 0 | 100K | 200K / 0 | 50K | 100K | 150K | 200K"
    );
}

#[test]
fn what_one_side_shows_and_the_other_does_not_is_a_difference() {
    let (input, _, mut render, tableau) = evidence_setup();
    // Tableau shows no axis on Monthly Sales; the app draws one.
    let bare = changed(
        &changed(&tableau, "/axes/value/1/axes", json!([])),
        "/axes/value/1/titles",
        json!([]),
    );
    let failures = evidence_failures(&g4c(&input, &render, &view(bare)));
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert_eq!(failures[0].1, "monthly-sales");
    assert!(
        failures[0].2.contains("(Tableau shows none)"),
        "{failures:#?}"
    );

    // Tableau shows the text object; the app's probe finds none in its zone.
    render.dashboards[0].evidence["texts"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let failures = evidence_failures(&g4c(&input, &render, &view(tableau)));
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert_eq!(
        (failures[0].0, failures[0].1.as_str()),
        (EvidenceCheckKind::Text, "text-5")
    );
    assert!(
        failures[0].2.contains("(the app draws none)"),
        "{failures:#?}"
    );
}

#[test]
fn evidence_not_captured_is_not_evaluable_and_never_a_pass() {
    let (input, _, mut render, tableau) = evidence_setup();
    let mut json = serde_json::to_value(&tableau).unwrap();
    json["scenarios"][0]["sheets"][0]
        .as_object_mut()
        .unwrap()
        .remove("tooltips");
    let g4c_ = g4c(
        &input,
        &render,
        &view(serde_json::from_value(json).unwrap()),
    );
    for name in ["sales-by-region", "monthly-sales"] {
        let zone = g4c_zone(&g4c_, name);
        assert_eq!(zone.outcome, GateOutcome::NotEvaluable, "{name}");
        assert_eq!(
            zone.checks
                .first()
                .and_then(|c| c.not_evaluable.as_ref())
                .map(|n| n.reason),
            Some(AppNotEvaluableReason::EvidenceMissing)
        );
    }
    assert_eq!(
        g4c_zone(&g4c_, "segment-summary").outcome,
        GateOutcome::Pass
    );
    assert_eq!(g4c_.outcome, GateOutcome::NotEvaluable);

    // The app's probe could not read its own view: nothing in it is compared.
    render.dashboards[1].evidence = Value::Null;
    let g4c_ = g4c(&input, &render, &view(tableau));
    assert_eq!(
        g4c_.dashboards[1].not_evaluable.as_ref().map(|n| n.reason),
        Some(AppNotEvaluableReason::NoRender)
    );
    assert_ne!(g4c_.outcome, GateOutcome::Pass);
}

#[test]
fn a_run_without_an_evidence_capture_says_so() {
    let (input, _, render, _) = evidence_setup();
    let g4c_ = g4c(&input, &render, &TableauView::absent());
    assert_eq!(g4c_.outcome, GateOutcome::NotEvaluable);
    assert_eq!(g4c_.evidence.status, EvidenceStatus::Absent);
    assert!(g4c_.evidence.checks.is_empty());
    assert!(g4c_.evidence.message.unwrap().contains("was not compared"));
    let unreadable = TableauView::load(std::path::Path::new("no such evidence.json"));
    assert_eq!(
        g4c(&input, &render, &unreadable).evidence.status,
        EvidenceStatus::Failed
    );
}

#[test]
fn a_loaded_capture_is_counted_again_from_its_stored_marks_screenshot() {
    let (input, _, render, tableau) = evidence_setup();
    let dir = tempfile::tempdir().expect("temp dir");
    let (bars, lines) = (rect(0.0, 0.0, 16.0, 16.0), rect(16.0, 0.0, 16.0, 16.0));
    // The histograms in the document are the app's colours; the stored screenshot paints the
    // bars red. The gate compares what the screenshot shows, as counted today.
    let shot = dir.path().join("overview.marks.png");
    std::fs::write(
        &shot,
        png(32, 16, &[(bars, [0xe1, 0x57, 0x59, 255]), (lines, ORANGE)]),
    )
    .expect("write");
    let mut json = serde_json::to_value(&tableau).expect("serialise");
    json["scenarios"][0]["sheets"][0]["marksScreenshot"] = json!({ "status": "captured", "value": {
        "file": "overview.marks.png", "width": 32, "height": 16, "sha256": "" } });
    let path = dir.path().join("orders.evidence.json");
    std::fs::write(&path, serde_json::to_vec(&json).expect("json")).expect("write");
    let failures = evidence_failures(&g4c(&input, &render, &TableauView::load(&path)));
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert_eq!(
        (failures[0].0, failures[0].1.as_str()),
        (EvidenceCheckKind::MarkColours, "sales-by-region")
    );

    // A screenshot that cannot be read leaves the dashboard's pane colours not evaluable, and
    // the rest compared.
    std::fs::write(&shot, b"not a png").expect("write");
    let g4c_ = g4c(&input, &render, &TableauView::load(&path));
    assert_eq!(evidence_failures(&g4c_), Vec::new());
    let check = g4c_zone(&g4c_, "monthly-sales")
        .checks
        .iter()
        .find(|c| c.check == EvidenceCheckKind::MarkColours)
        .expect("mark colours not evaluable");
    assert!(
        check
            .not_evaluable
            .as_ref()
            .is_some_and(|n| n.message.contains("could not be counted again")),
        "{check:#?}"
    );
    assert_eq!(g4c_zone(&g4c_, "text-5").outcome, GateOutcome::Pass);
}

/// Tableau's zone rectangles and screenshot share the dashboard's origin, and the app's share
/// the dashboard element's: the similarity pairs them as they are, without an offset.
#[test]
fn the_similarity_compares_each_zone_at_its_own_rectangle() {
    let (input, _, mut render, tableau) = evidence_setup();
    let dir = tempfile::tempdir().expect("temp dir");
    // Tableau's screenshot: the bars' zone blue on white. The app's: the same at the same place.
    let (width, height) = (1000_u32, 700_u32);
    let blue = (rect(0.0, 224.0, 340.0, 476.0), BLUE);
    let page = (rect(0.0, 0.0, 1000.0, 700.0), [255, 255, 255, 255]);
    std::fs::write(
        dir.path().join("overview.png"),
        png(width, height, &[page, blue]),
    )
    .expect("write");
    render.dashboards[0].screenshot = Some(png(width, height, &[page, blue]));
    let mut json = serde_json::to_value(&tableau).expect("serialise");
    let sheet = &mut json["scenarios"][0]["sheets"][0];
    sheet["screenshot"] = json!({ "status": "captured", "value": {
        "file": "overview.png", "width": width, "height": height, "sha256": "" } });
    for zone in sheet["zones"].as_array_mut().expect("zones") {
        let dom = input.dashboards[0]
            .zones
            .iter()
            .find(|z| z.zone_id == zone["id"].as_i64())
            .map(|z| z.dom_id.clone())
            .expect("zone");
        let r = &render.dashboards[0].zones[&dom].rect;
        zone["rect"] = json!({ "x": r.x, "y": r.y, "width": r.width, "height": r.height });
    }
    let path = dir.path().join("orders.evidence.json");
    std::fs::write(&path, serde_json::to_vec(&json).expect("json")).expect("write");
    let g4c_ = g4c(&input, &render, &TableauView::load(&path));
    let similarity = g4c_.dashboards[0].similarity.as_ref().expect("similarity");
    let bars = similarity
        .zones
        .iter()
        .find(|z| z.zone == "sales-by-region")
        .expect("bars scored");
    assert!(bars.score.is_some_and(|s| s > 0.99), "{bars:#?}");
    assert_eq!(
        similarity.picture.as_deref(),
        Some("screenshots/overview.compare.png")
    );
    super::write_comparisons(&input, &render, &TableauView::load(&path), dir.path())
        .expect("pictures");
    assert!(
        dir.path()
            .join("screenshots/overview.compare.png")
            .is_file()
    );
}

/// The golden's line chart with a two-line tooltip, `Sales: <sales>` and `Segment: <segment>`,
/// on a plan whose card binds no segment (the probe's grammar is untouched), drawn with the
/// first line only.
fn tooltip_without_segment() -> (AppInput, OracleCapture, Render, usize) {
    use rfm_ir::visual::{TemplatePart, TextStyle, TextTemplate, TooltipPlan};
    let (mut input, capture, mut render) = setup();
    let sheet = input
        .sheets
        .iter()
        .position(|s| s.name == "Monthly Sales")
        .unwrap();
    let card = &mut input.sheets[sheet].plan.as_mut().unwrap().layers[0];
    let segment = card.channels.remove(0).field;
    let sales = input.sheets[sheet].plan.as_ref().unwrap().table.rows.slots[0].axes[0]
        .field
        .clone();
    let text = |t: &str| TemplatePart::Text {
        text: t.to_owned(),
        style: TextStyle::default(),
    };
    let field = |f: &FieldUse| TemplatePart::Field {
        field: f.clone(),
        style: TextStyle::default(),
    };
    input.sheets[sheet].plan.as_mut().unwrap().layers[0].tooltip = Some(TooltipPlan {
        shown: true,
        template: Some(TextTemplate {
            parts: vec![
                text("Sales: "),
                field(&sales),
                text("\nSegment: "),
                field(&segment),
            ],
        }),
    });
    let layer = &mut render.dashboards[0].snapshot["charts"][1]["grammar"]["layers"][0];
    layer["tooltip"] = json!(["Sales: ", { "field": "sales" }]);
    layer["tooltipStyles"] = Value::Null;
    (input, capture, render, sheet)
}

fn tooltip_text(report: &G4aReport) -> Vec<&G4aDisagreement> {
    worksheet(report, "Monthly Sales")
        .disagreements
        .iter()
        .filter(|d| d.kind == G4aDisagreementKind::TooltipText)
        .collect()
}

#[test]
fn g4a_compares_a_card_of_one_with_every_line_of_its_tooltip() {
    let (input, capture, render, _) = tooltip_without_segment();
    let report = g4a(&input, Some(&capture), &render);
    let text = tooltip_text(&report);
    assert_eq!(text.len(), 1, "{report:#?}");
    assert!(
        text[0]
            .tableau
            .as_deref()
            .is_some_and(|t| t.contains("Segment")),
        "{text:#?}"
    );
}

/// Makes the app draw `sheet` as a map (the gate reads only that it is one).
fn as_map(sheet: &mut SheetModule) {
    sheet.chart.as_mut().unwrap().map =
        Some(serde_json::from_value(json!({ "kind": "symbol" })).unwrap());
}

/// The golden's sheet with a second card that binds the segment its first card leaves out.
fn with_segment_card(input: &mut AppInput, sheet: usize) {
    let segment = setup().0.sheets[sheet].plan.as_ref().unwrap().layers[0].channels[0].clone();
    let mut other = input.sheets[sheet].plan.as_ref().unwrap().layers[0].clone();
    other.index = 1;
    other.channels = vec![segment];
    input.sheets[sheet]
        .plan
        .as_mut()
        .unwrap()
        .layers
        .push(other);
}

#[test]
fn g4a_compares_a_layer_of_a_map_with_the_lines_of_its_own_fields() {
    let (mut input, capture, render, sheet) = tooltip_without_segment();
    with_segment_card(&mut input, sheet);
    as_map(&mut input.sheets[sheet]);
    let report = g4a(&input, Some(&capture), &render);
    assert!(tooltip_text(&report).is_empty(), "{report:#?}");
}

#[test]
fn g4a_compares_a_card_of_a_dual_axis_with_every_line_of_its_tooltip() {
    // Cards of one worksheet that is no map share its rows: Tableau shows every line on each,
    // the fields of the others bound on another card only (a synchronised line and circle).
    let (mut input, capture, render, sheet) = tooltip_without_segment();
    with_segment_card(&mut input, sheet);
    let report = g4a(&input, Some(&capture), &render);
    let text = tooltip_text(&report);
    assert_eq!(text.len(), 1, "{report:#?}");
    assert!(
        text[0]
            .tableau
            .as_deref()
            .is_some_and(|t| t.contains("Segment")),
        "{text:#?}"
    );
}

#[test]
fn a_layer_of_a_map_keeps_the_lines_of_text_and_parameters_and_of_its_fields() {
    use rfm_ir::visual::{TemplatePart, TextStyle, TextTemplate};
    let (input, ..) = tooltip_without_segment();
    let mut sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap()
        .clone();
    as_map(&mut sheet);
    let template = sheet.plan.as_ref().unwrap().layers[0]
        .tooltip
        .clone()
        .unwrap()
        .template
        .unwrap();
    let card = sheet.plan.as_ref().unwrap().layers[0].clone();
    let use_card = |sheet: &SheetModule, template: &TextTemplate| {
        let sheet = PlannedSheet {
            module: sheet,
            plan: sheet.plan.as_ref().unwrap(),
        };
        card_tooltip(&sheet, &card, template)
    };
    // One card: the text as written.
    assert_eq!(use_card(&sheet, &template), template);
    let mut other = card.clone();
    other.index = 1;
    sheet.plan.as_mut().unwrap().layers.push(other);
    let TemplatePart::Field { field: sales, .. } = &template.parts[1] else {
        panic!("{template:#?}");
    };
    let parameter = FieldUse {
        field: NodeId::parse("fld:Parameters/Parameter 1").unwrap(),
        ..sales.clone()
    };
    let text = |t: &str| TemplatePart::Text {
        text: t.to_owned(),
        style: TextStyle::default(),
    };
    let mut parts = template.parts.clone();
    parts.extend([
        text("\nAs of "),
        TemplatePart::Field {
            field: parameter,
            style: TextStyle::default(),
        },
        text("\nTotals"),
    ]);
    let shared = TextTemplate { parts };
    let shown = use_card(&sheet, &shared);
    let mut want = template.parts[..2].to_vec();
    want.extend(shared.parts[4..].iter().cloned());
    assert_eq!(shown.parts, want);
    // The same cards drawn as no map: every line.
    sheet.chart.as_mut().unwrap().map = None;
    assert_eq!(use_card(&sheet, &shared), shared);
}

/// A grammar of two layers on latitude and longitude, each pane mark binding `fields[j]`.
fn two_layers(fields: [&[&str]; 2]) -> Value {
    let marks: Vec<Value> = fields
        .iter()
        .enumerate()
        .map(|(j, fs)| {
            let mut encodings = vec![
                json!({ "channel": "x", "field": "lon", "kind": "continuous" }),
                json!({ "channel": "y", "field": "lat", "kind": "continuous" }),
            ];
            encodings.extend(
                fs.iter()
                    .map(|f| json!({ "channel": "detail", "field": f, "kind": "discrete" })),
            );
            json!({ "layer": j, "encodings": encodings })
        })
        .collect();
    json!({
        "rows": [{ "field": "lat", "kind": "continuous" }],
        "columns": [{ "field": "lon", "kind": "continuous" }],
        "layers": [{}, {}],
        "panes": [{ "marks": marks }],
    })
}

fn rows(values: &[Value]) -> Vec<BTreeMap<String, Value>> {
    values
        .iter()
        .map(|v| {
            v.as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .collect()
}

/// The rows each layer is expected to draw, by index.
fn expected_by_layer(grammar: &Value, rows: &[BTreeMap<String, Value>]) -> [Vec<usize>; 2] {
    let union = LayerUnion::of(grammar, rows);
    [0, 1].map(|j| {
        (0..rows.len())
            .filter(|i| union.as_ref().is_none_or(|u| u.claims(j, &rows[*i])))
            .collect()
    })
}

#[test]
fn g4a_splits_rows_that_are_the_union_of_two_layers_by_their_own_fields() {
    // A state layer (state, its sales) over a city layer (state, city): Tableau's rows are the
    // state rows, with no city, and the city rows, with no state sales.
    let grammar = two_layers([&["state", "stateSales"], &["state", "city"]]);
    let data = rows(&[
        json!({ "lat": 1, "lon": 1, "state": "A", "stateSales": 10, "city": null }),
        json!({ "lat": 1, "lon": 1, "state": "A", "stateSales": null, "city": "a1" }),
        json!({ "lat": 1, "lon": 1, "state": "A", "stateSales": null, "city": "a2" }),
        json!({ "lat": 1, "lon": 1, "state": "B", "stateSales": null, "city": null }),
    ]);
    let union = LayerUnion::of(&grammar, &data).expect("a union");
    assert_eq!(union.own, [vec!["stateSales"], vec!["city"]]);
    assert_eq!(expected_by_layer(&grammar, &data), [vec![0], vec![1, 2]]);
    // The row with neither layer's own field is no layer's: not evaluable, with the evidence.
    assert_eq!(union.unclaimed(&data), 1);
    assert_eq!(
        union.evidence(&[1, 2]),
        "layer 1 (stateSales): 2 rows hold another layer's own fields and none of its; \
         layer 2 (city): 1 rows hold another layer's own fields and none of its"
    );
}

#[test]
fn g4a_splits_rows_by_layer_only_on_a_map() {
    // Two cards that each draw one measure of the same members, this year's and last year's:
    // a row holds one card's measure alone, as a union's would. On a worksheet that is no map
    // they are one grain, and a row whose measure is null draws no point of that card.
    let grammar = two_layers([&["current"], &["previous"]]);
    let data = rows(&[
        json!({ "lat": 1, "lon": 1, "current": 1, "previous": null }),
        json!({ "lat": 1, "lon": 1, "current": null, "previous": 2 }),
    ]);
    let mut sheet = setup()
        .0
        .sheets
        .into_iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    assert!(LayerUnion::of_map(&sheet, None, &grammar, &data).is_none());
    as_map(&mut sheet);
    assert!(LayerUnion::of_map(&sheet, None, &grammar, &data).is_some());
    assert!(LayerUnion::of_map(&sheet, Some("grain"), &grammar, &data).is_none());
}

#[test]
fn g4a_expects_a_null_member_on_its_layer_when_the_rows_are_one_grain() {
    // A dual axis of one grain: layer 0 coloured by a segment with a genuine null member, layer 1
    // sized by sales on every row. No row lacks sales, so the rows are no union.
    let grammar = two_layers([&["segment"], &["sales"]]);
    let data = rows(&[
        json!({ "lat": 1, "lon": 1, "segment": "S", "sales": 1 }),
        json!({ "lat": 2, "lon": 2, "segment": null, "sales": 2 }),
    ]);
    assert!(LayerUnion::of(&grammar, &data).is_none());
    assert_eq!(expected_by_layer(&grammar, &data), [vec![0, 1], vec![0, 1]]);
}

#[test]
fn g4a_expects_every_row_on_both_layers_of_two_measures_sharing_them() {
    let grammar = two_layers([&["profit"], &["sales"]]);
    let data = rows(&[
        json!({ "lat": 1, "lon": 1, "profit": 1, "sales": 1 }),
        json!({ "lat": 2, "lon": 2, "profit": -1, "sales": 3 }),
    ]);
    assert!(LayerUnion::of(&grammar, &data).is_none());
    assert_eq!(expected_by_layer(&grammar, &data), [vec![0, 1], vec![0, 1]]);
    // Two layers drawing the same fields have none of their own.
    let shared = two_layers([&["sales"], &["sales"]]);
    assert!(LayerUnion::of(&shared, &data).is_none());
}

#[test]
fn g4a_expects_every_row_on_every_card_of_a_table_whose_rows_hold_several_cards_fields() {
    // A table of three cards over one grain: the third card's flag is null on some rows, which
    // hold the other cards' measures; one row lacks the first two measures. A row holding two
    // cards' own fields is no union's.
    let grammar = json!({
        "rows": [{ "field": "customer", "kind": "discrete" }],
        "columns": [],
        "layers": [{}, {}, {}],
        "panes": [{ "marks": [
            { "layer": 0, "encodings": [{ "channel": "text", "field": "sales" }] },
            { "layer": 1, "encodings": [{ "channel": "text", "field": "profit" }] },
            { "layer": 2, "encodings": [{ "channel": "text", "field": "flag" }] },
        ] }],
    });
    let data = rows(&[
        json!({ "customer": "a", "sales": 1, "profit": 1, "flag": null }),
        json!({ "customer": "b", "sales": 2, "profit": 2, "flag": "x" }),
        json!({ "customer": "c", "sales": null, "profit": null, "flag": "x" }),
        json!({ "customer": "d", "sales": 3, "profit": null, "flag": null }),
    ]);
    assert!(LayerUnion::of(&grammar, &data).is_none());
}

fn rounding_cell_references(input: &mut AppInput, render: &mut Render, values: [f64; 4]) {
    let region = input
        .queries
        .iter()
        .find(|q| q.name == "sales-by-region")
        .unwrap()
        .fields
        .clone();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "sales-by-region")
        .unwrap();
    let at = |key: &str| {
        let column = &region.iter().find(|f| f.key == key).unwrap().column;
        fixture.columns.iter().position(|c| c == column).unwrap()
    };
    let (r, s) = (at("region"), at("sales"));
    assert_eq!(fixture.rows.len(), 4);
    let mut items = Vec::new();
    for (row, value) in fixture.rows.iter_mut().zip(values) {
        row[s] = json!(value);
        items.push(json!({
            "datum": { "region": row[r], "__rfm_ref_line_0_0": value }, "bounds": null
        }));
    }
    let sheet = chart(render, "sales-by-region");
    sheet["grammar"]["references"][0]["scope"] = json!("cell");
    *rounding_reference_marks(render) = items;
}

fn rounding_reference_marks(render: &mut Render) -> &mut Vec<Value> {
    chart(render, "sales-by-region")["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["name"] == "rfm_ref_line_0_1_marks")
        .unwrap()["items"]
        .as_array_mut()
        .unwrap()
}

fn rounding_reference(input: &AppInput, capture: &OracleCapture, render: &Render) -> GateOutcome {
    worksheet(&g4a(input, Some(capture), render), "Sales by Region").references[0].outcome
}

#[test]
fn rounding_keeps_a_reference_line_drawn_again() {
    let (mut input, capture, mut render) = setup();
    rounding_cell_references(&mut input, &mut render, [ROUNDING_BELOW, 2.5, 3.5, 4.5]);
    assert_eq!(
        rounding_reference(&input, &capture, &render),
        GateOutcome::Pass
    );
    rounding_reference_marks(&mut render)[0]["datum"]["__rfm_ref_line_0_0"] = json!(ROUNDING_ABOVE);
    assert_eq!(
        rounding_reference(&input, &capture, &render),
        GateOutcome::Pass
    );
    let again = rounding_reference_marks(&mut render)[1].clone();
    rounding_reference_marks(&mut render).extend([again.clone(), again]);
    assert_eq!(
        rounding_reference(&input, &capture, &render),
        GateOutcome::Fail
    );
}

#[test]
fn rounding_keeps_reference_keys_exact() {
    let (mut input, capture, mut render) = setup();
    rounding_cell_references(&mut input, &mut render, [1.5, 2.5, 3.5, 4.5]);
    let region = input
        .queries
        .iter()
        .find(|q| q.name == "sales-by-region")
        .unwrap()
        .fields
        .iter()
        .find(|f| f.key == "region")
        .unwrap()
        .column
        .clone();
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "sales-by-region")
        .unwrap();
    let r = fixture.columns.iter().position(|c| *c == region).unwrap();
    fixture.rows[0][r] = json!(ROUNDING_BELOW);
    rounding_reference_marks(&mut render)[0]["datum"]["region"] = json!(ROUNDING_BELOW);
    assert_eq!(
        rounding_reference(&input, &capture, &render),
        GateOutcome::Pass
    );
    rounding_reference_marks(&mut render)[0]["datum"]["region"] = json!(ROUNDING_ABOVE);
    assert_eq!(
        rounding_reference(&input, &capture, &render),
        GateOutcome::Fail
    );
}

#[test]
fn rounding_takes_a_fraction_on_either_side() {
    for (want, got) in [
        (1_000_000_001.0, 1_000_000_001.6),
        (1_000_000_001.6, 1_000_000_001.0),
    ] {
        let (input, capture, render) = rounding_sales(want, got);
        assert_eq!(
            line_data(&input, &capture, &render).outcome,
            GateOutcome::Pass,
            "{want} / {got}"
        );
    }
}

#[test]
fn rounding_keeps_a_numeric_dimension_by_ten_digits() {
    let (mut input, capture, mut render) = rounding_sales(ROUNDING_BELOW, ROUNDING_ABOVE);
    rounding_line_rows(&mut input)[0][1] = json!(0.3);
    rounding_line_marks(&mut render)[0]["datum"]["orderDateMonth"] = json!(0.1 + 0.2);
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::Pass
    );
}

fn rounding_second_measure(
    input: &mut AppInput,
    render: &mut Render,
    want: &Value,
    got: &Value,
    rest: f64,
) {
    let query = input
        .queries
        .iter_mut()
        .find(|q| q.name == "monthly-sales")
        .unwrap();
    let mut second = query
        .fields
        .iter()
        .find(|f| f.key == "sales")
        .unwrap()
        .clone();
    second.key = "second".to_owned();
    second.column = "[Second]".to_owned();
    query.fields.push(second);
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .unwrap();
    fixture.columns.push("[Second]".to_owned());
    for (i, row) in fixture.rows.iter_mut().enumerate() {
        row.push(if i == 0 { want.clone() } else { json!(rest) });
    }
    chart(render, "monthly-sales")["grammar"]["panes"][0]["marks"][0]["encodings"]
        .as_array_mut()
        .unwrap()
        .push(binding("size", "second", "continuous"));
    for layer in chart(render, "monthly-sales")["layers"]
        .as_array_mut()
        .unwrap()
    {
        for item in layer["items"].as_array_mut().unwrap() {
            item["datum"]["second"] = json!(rest);
        }
    }
    rounding_line_marks(render)[0]["datum"]["second"] = got.clone();
}

#[test]
fn rounding_keeps_a_blank_measure_apart_from_zero() {
    for (want, got, outcome) in [
        (Value::Null, Value::Null, GateOutcome::Pass),
        (Value::Null, json!(0), GateOutcome::Fail),
        (json!(0), Value::Null, GateOutcome::Fail),
    ] {
        let (mut input, capture, mut render) = setup();
        rounding_second_measure(&mut input, &mut render, &want, &got, 0.5);
        let data = line_data(&input, &capture, &render);
        assert_eq!(data.outcome, outcome, "{want} / {got}: {data:#?}");
    }
}

#[test]
fn rounding_leaves_padding_not_evaluable() {
    let (mut input, capture, _) = setup();
    rounding_line_rows(&mut input)[0][0] = json!(ROUNDING_BELOW);
    let mut render = faithful(&input);
    let fixture = input
        .fixtures
        .iter_mut()
        .find(|f| f.query == "monthly-sales")
        .unwrap();
    for row in &mut fixture.rows {
        row[2] = Value::Null;
    }
    fixture.unjudged = Some(rfm_ir::app::UnjudgedCells {
        cause: "no hover on that layer shows what Tableau draws there".to_owned(),
        cells: BTreeMap::from([(
            fixture.columns[2].clone(),
            (0..fixture.rows.len()).collect(),
        )]),
    });
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::NotEvaluable
    );
    rounding_line_marks(&mut render)[0]["datum"]["sales"] = json!(ROUNDING_ABOVE);
    let data = line_data(&input, &capture, &render);
    assert_eq!(data.outcome, GateOutcome::NotEvaluable, "{data:#?}");
    rounding_line_marks(&mut render)[0]["datum"]["sales"] = json!(ROUNDING_ABOVE + 1.0);
    assert_eq!(
        line_data(&input, &capture, &render).outcome,
        GateOutcome::Fail
    );
}

#[test]
fn rounding_keeps_a_second_measure_exact() {
    for (want, got, rest) in [
        (json!(1.5), json!(1.500_001), 1.5),
        (Value::Null, json!(0), 1.5),
        (json!(1_000_000_001), json!(1_000_000_002), 1.0),
    ] {
        let (mut input, capture, mut render) = rounding_sales(ROUNDING_BELOW, ROUNDING_ABOVE);
        rounding_second_measure(&mut input, &mut render, &want, &got, rest);
        let data = line_data(&input, &capture, &render);
        assert_eq!(data.outcome, GateOutcome::Fail, "{want} / {got}");
        assert_eq!(
            (data.missing.len(), data.extra.len()),
            (1, 1),
            "{want} / {got}"
        );
    }
}

#[test]
fn rounding_keeps_reference_keys_and_repeated_lines() {
    let (below, above) = (ROUNDING_BELOW, ROUNDING_ABOVE);
    for (rows, drawn, outcome) in [
        (
            vec![(json!("Central"), below)],
            vec![(json!("Central"), above)],
            GateOutcome::Pass,
        ),
        (
            vec![(json!(below), 5.5)],
            vec![(json!(above), 5.5)],
            GateOutcome::Fail,
        ),
        (
            vec![(json!("Central"), below)],
            vec![
                (json!("Central"), above),
                (json!("Central"), 9.5),
                (json!("Central"), 9.5),
            ],
            GateOutcome::Fail,
        ),
    ] {
        let (mut input, capture, mut render) = setup();
        let query = input
            .queries
            .iter()
            .find(|q| q.name == "sales-by-region")
            .unwrap();
        let fixture = input
            .fixtures
            .iter_mut()
            .find(|f| f.query == "sales-by-region")
            .unwrap();
        let [region, sales] = ["region", "sales"].map(|key| {
            let column = &query.fields.iter().find(|f| f.key == key).unwrap().column;
            fixture.columns.iter().position(|c| c == column).unwrap()
        });
        let first = fixture.rows[0].clone();
        fixture.rows = vec![first; rows.len()];
        for (row, (key, value)) in fixture.rows.iter_mut().zip(&rows) {
            (row[region], row[sales]) = (key.clone(), json!(value));
        }
        chart(&mut render, "sales-by-region")["grammar"]["references"][0]["scope"] = json!("cell");
        let marks = rounding_reference_marks(&mut render);
        *marks = vec![marks[0].clone(); drawn.len()];
        for (i, ((key, value), item)) in drawn.iter().zip(marks).enumerate() {
            item["datum"]["region"] = key.clone();
            item["datum"]["__rfm_ref_line_0_0"] = json!(value);
            item["bounds"]["y"] = json!(100 * i);
        }
        let report = g4a(&input, Some(&capture), &render);
        let data = &worksheet(&report, "Sales by Region").references[0];
        assert_eq!(data.outcome, outcome, "{data:#?}");
    }
}
