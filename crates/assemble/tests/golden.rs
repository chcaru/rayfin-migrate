//! The golden example: the assembly input of a synthetic workbook and capture, which
//! `examples/generated-app` is generated from. `RFM_UPDATE_GOLDEN=1` rewrites it; the assembler's
//! own tests check that the committed app is what the assembler writes from it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use rfm_assemble::data::{DataQueries, SheetData};
use rfm_ir::app::{
    AppAction, AppActionSource, AppHighlightTarget, AppInput, Blocker, ButtonFace, Construct,
    DashboardModule, ToggleState, ZoneRender,
};
use rfm_ir::gates::{LibraryLayer, SheetLayer};
use rfm_ir::oracle::{
    Failure, FailureReason, HighlightCapture, HighlightPane, NativeValue, OracleCapture,
    ScenarioCapture,
};
use rfm_ir::visual::{LabelStyle, TextStyle};
use rfm_testkit::TwbxBuilder;
use rfm_validate::gates::g3::{G3Case, G3HighlightExpect};
use serde_json::{Value, json};

fn golden(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(file)
}

fn read(file: &str) -> Vec<u8> {
    std::fs::read(golden(file)).unwrap_or_else(|e| panic!("cannot read {file}: {e}"))
}

fn prepare() -> (rfm_assemble::stages::Prepared, OracleCapture) {
    let fixture = TwbxBuilder::new()
        .file("golden-orders.twb", read("golden-orders.twb"))
        .file("Image/logo.svg", read("logo.svg"))
        .write_temp("golden-orders.twbx");
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    let prepared = rfm_assemble::stages::prepare(fixture.path(), Some(&capture)).unwrap();
    (prepared, capture)
}

#[test]
fn a_chart_of_one_blank_custom_shape_paints_no_mark_and_names_no_image() {
    use rfm_ir::visual::{MarkType, ShapePlan};
    use rfm_ir::workbook::ShapeFact;

    let drawn = |name: &str, fact: Option<Option<bool>>, mark: MarkType, bound: bool| {
        let (mut prepared, capture) = prepare();
        let plan = prepared
            .visual
            .worksheets
            .iter_mut()
            .find(|w| w.name == "Sales by Region")
            .unwrap();
        let field = bound.then(|| {
            plan.table
                .rows
                .headers
                .iter()
                .chain(&plan.table.columns.headers)
                .next()
                .unwrap()
                .field
                .clone()
        });
        plan.layers[0].mark = mark;
        plan.layers[0].shape = Some(ShapePlan {
            default: Some(name.to_owned()),
            field,
            assignments: Vec::new(),
        });
        prepared
            .workbook
            .shape_facts
            .extend(fact.map(|blank| ShapeFact {
                name: name.to_owned(),
                blank,
            }));
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .unwrap();
        let layer = &sheet.chart.as_ref().unwrap().layers[0];
        let named = input
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "ASM0110" && d.message.contains(name));
        (layer.blank_shape, named)
    };
    let blank = Some(Some(true));
    assert_eq!(
        drawn("Custom/nothing.png", blank, MarkType::Shape, false),
        (true, false)
    );
    assert_eq!(
        drawn(":custom/nothing.png", blank, MarkType::Shape, false),
        (true, false)
    );
    assert_eq!(
        drawn("Custom/pin.png", None, MarkType::Shape, false),
        (false, true)
    );
    assert_eq!(
        drawn("Custom/pin.png", Some(None), MarkType::Shape, false),
        (false, true)
    );
    assert_eq!(
        drawn("Custom/pin.png", Some(Some(false)), MarkType::Shape, false),
        (false, true)
    );
    assert_eq!(
        drawn("Custom/nothing.png", blank, MarkType::Circle, false),
        (false, true)
    );
    assert_eq!(
        drawn("Custom/nothing.png", blank, MarkType::Shape, true),
        (false, true)
    );
}

/// Each marks card is read by its own image and that image's fact, and keeps its authored opacity
/// and its other notes.
#[test]
fn a_blank_custom_shape_beside_a_drawn_one_changes_only_its_own_card() {
    use rfm_ir::visual::{ColorPlan, MarkType, ShapePlan, SizePlan};
    use rfm_ir::workbook::ShapeFact;

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales Mix")
        .unwrap();
    for (card, image) in [(1, "Pins/nothing.png"), (2, "Custom/nothing.png")] {
        plan.layers[card].mark = MarkType::Shape;
        plan.layers[card].shape = Some(ShapePlan {
            default: Some(image.to_owned()),
            field: None,
            assignments: Vec::new(),
        });
        plan.layers[card].size = Some(SizePlan {
            default: Some("2".to_owned()),
            field: None,
            scale: None,
        });
        plan.layers[card].color = Some(ColorPlan {
            default: None,
            field: None,
            scheme: None,
            opacity: Some("153".to_owned()),
            combination: None,
        });
        prepared.workbook.shape_facts.push(ShapeFact {
            name: image.to_owned(),
            blank: Some(image == "Custom/nothing.png"),
        });
    }
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input.sheets.iter().find(|s| s.name == "Sales Mix").unwrap();
    let cards: Vec<_> = sheet
        .chart
        .as_ref()
        .unwrap()
        .layers
        .iter()
        .map(|l| (l.plan_layer, l.blank_shape, l.opacity))
        .collect();
    assert_eq!(cards, [(1, false, Some(0.6)), (2, true, Some(0.6))]);
    let notes: Vec<_> = input
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "ASM0110")
        .filter_map(|d| {
            d.message
                .strip_suffix(" is not carried: the library's applies")
        })
        .filter(|m| m.contains("hape") || m.contains("mark size `2`"))
        .collect();
    assert_eq!(
        notes,
        [
            "the mark size `2` of layer 1",
            "the mark size `2` of layer 2",
            "the shape `Pins/nothing.png` of layer 1",
        ]
    );
}

/// The planner's options: the clock read at the capture's time in UTC, as `run` plans with
/// `--time-zone UTC` (a sheet of the golden workbook reads `TODAY()`).
fn options() -> rfm_plan::PlanOptions {
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    rfm_plan::PlanOptions {
        clock: rfm_plan::Clock::at(&capture.provenance.captured_at, rfm_plan::Zone::UTC),
        ..rfm_plan::PlanOptions::default()
    }
}

/// The data path's queries for the golden workbook, planned on synthetic staged tables under
/// [`options`], with the state of their inputs in each scenario of the capture.
fn data(prepared: &rfm_assemble::stages::Prepared) -> DataQueries {
    let names = rfm_plan::NameMap::synthetic(&prepared.workbook);
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    let planning = rfm_plan::plan(&prepared.model, &names, &options());
    let mut data = DataQueries::from_plan(&planning.plan);
    let states = rfm_pipeline::scenario::input_states(
        &prepared.model,
        data.inputs(),
        data.actions(),
        &capture,
        |w| data.planned(w),
    );
    data.set_states(states);
    data
}

/// The assembly input, serialized as the command line writes it.
fn assemble() -> String {
    let (prepared, capture) = prepare();
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let mut json = serde_json::to_string_pretty(&input).unwrap();
    json.push('\n');
    json
}

fn codes(input: &rfm_ir::app::AppInput) -> Vec<String> {
    input
        .diagnostics
        .iter()
        .map(|d| d.code.as_str().to_owned())
        .filter(|c| c.starts_with("ASM04"))
        .collect()
}

fn visibility_graph(bindings: &[(u8, u16, &str)]) -> String {
    let mut nodes = String::new();
    let mut edges = String::new();
    for (i, (dashboard, zone, field)) in bindings.iter().enumerate() {
        nodes += &format!(
            "<dashboard-zone-visibility-node dashboard-identifier='{{00000000-0000-0000-0000-{dashboard:012}}}' \
             visibility-input-guid='in{i}' zone-id='{zone}'/>\
             <single-value-field-node fieldname='{field}' value-output-guid='out{i}'/>"
        );
        edges += &format!("<edge from='out{i}' to='in{i}'/>");
    }
    format!("<datagraph><graph><nodes>{nodes}</nodes><edges>{edges}</edges></graph></datagraph>")
}

fn visibility_fixture(zones: &str, bindings: &[(u8, u16, &str)]) -> AppInput {
    visibility_fixture_with(zones, bindings, std::convert::identity)
}

fn visibility_fixture_with(
    zones: &str,
    bindings: &[(u8, u16, &str)],
    edit: impl FnOnce(String) -> String,
) -> AppInput {
    let dashboards: String = [1, 2]
        .into_iter()
        .map(|id| {
            format!(
                "<dashboard name='D{id}'><size maxheight='400' maxwidth='600' \
                 minheight='400' minwidth='600'/><zones>{zones}</zones>\
                 <simple-id uuid='{{00000000-0000-0000-0000-00000000000{id}}}'/></dashboard>"
            )
        })
        .collect();
    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replace("name='Totals'", "name='Totals / 100%'")
        .replace(
            "<window class='worksheet' name='Monthly Sales'>",
            "<window class='worksheet' hidden='true' name='Monthly Sales'>",
        )
        .replace(
            "<aliases enabled='yes' />",
            "<aliases enabled='yes' /><column datatype='boolean' name='[Show]' caption='Choice' \
             param-domain-type='any' role='dimension' type='nominal' value='true'>\
             <calculation class='tableau' formula='true'/></column>\
             <column datatype='integer' name='[Tab]' caption='Tab' param-domain-type='list' \
             role='measure' type='quantitative' value='1'><calculation class='tableau' formula='1'/>\
             <members><member value='1'/><member value='2'/><member value='3'/></members></column>\
             <column datatype='integer' name='[Odd]' caption='Odd' param-domain-type='list' \
             role='measure' type='quantitative' value='9'><calculation class='tableau' formula='9'/>\
             <members><member value='1'/><member value='2'/></members></column>",
        )
        .replace(
            "<column caption='Region'",
            "<column datatype='boolean' name='[Show]' caption='Choice'><calculation class='tableau' \
             formula='[Parameters].[Show]'/></column>\
             <column datatype='boolean' name='[Hide]'><calculation class='tableau' \
             formula='[Parameters].[Show] = false'/></column>\
             <column datatype='boolean' name='[Through]'><calculation class='tableau' \
             formula='[Show]'/></column>\
             <column datatype='boolean' name='[Region Gate]'><calculation class='tableau' \
             formula='[Parameters].[Parameter 1] = &quot;Region&quot;'/></column>\
             <column datatype='boolean' name='[Shown]'><calculation class='tableau' \
             formula='([Parameters].[Show])'/></column>\
             <column datatype='boolean' name='[Not Shown]'><calculation class='tableau' \
             formula='true &lt;&gt; [Parameters].[Show]'/></column>\
             <column datatype='boolean' name='[Tab 1]'><calculation class='tableau' \
             formula='[Parameters].[Tab] = 1'/></column>\
             <column datatype='boolean' name='[Tab 2]'><calculation class='tableau' \
             formula='2 = [Parameters].[Tab]'/></column>\
             <column datatype='boolean' name='[Tab 3]'><calculation class='tableau' \
             formula='[Parameters].[Tab] = 3'/></column>\
             <column datatype='boolean' name='[Odd 1]'><calculation class='tableau' \
             formula='[Parameters].[Odd] = 1'/></column>\
             <column datatype='boolean' name='[Odd 2]'><calculation class='tableau' \
             formula='[Parameters].[Odd] = 2'/></column>\
             <column datatype='boolean' name='[Segment Gate]'><calculation class='tableau' \
             formula='[Parameters].[Parameter 1] = &quot;Segment&quot;'/></column>\
             <column datatype='boolean' name='[Lower Gate]'><calculation class='tableau' \
             formula='[Parameters].[Parameter 1] = &quot;segment&quot;'/></column>\
             <column datatype='boolean' name='[Not Lower Gate]'><calculation class='tableau' \
             formula='[Parameters].[Parameter 1] &lt;&gt; &quot;segment&quot;'/></column>\
             <column datatype='boolean' name='[True]'><calculation class='tableau' formula='true'/></column>\
             <column datatype='boolean' name='[False]'><calculation class='tableau' formula='false'/></column>\
             <column datatype='boolean' name='[Missing Parameter]'><calculation class='tableau' \
             formula='[Parameters].[Gone]'/></column><column caption='Region'",
        );
    let (before, dashboards_and_rest) = twb.split_once("<dashboards>").unwrap();
    let (_, after) = dashboards_and_rest.split_once("</dashboards>").unwrap();
    let graph = visibility_graph(bindings);
    let twb = edit(format!(
        "{before}<dashboards>{dashboards}</dashboards>{graph}{after}"
    ));
    let fixture = TwbxBuilder::new()
        .file("visibility.twb", twb.as_bytes())
        .write_temp("visibility.twbx");
    let prepared = rfm_assemble::stages::prepare(fixture.path(), None).unwrap();
    rfm_assemble::build(&prepared.inputs(None))
}

const VISIBILITY_ZONES: &str = "
    <zone id='101' type-v2='layout-flow' param='vert' hidden-by-user='true' x='0' y='0' w='90000' h='90000'>
      <zone id='102' name='Totals / 100%' x='0' y='0' w='20000' h='20000'/>
    </zone>
    <zone id='103' type-v2='layout-flow' param='vert' x='0' y='0' w='90000' h='90000'>
      <zone id='104' name='Sales by Region' hidden-by-user='true' x='0' y='0' w='20000' h='20000'/>
      <zone id='105' name='Monthly Sales' x='20000' y='0' w='20000' h='20000'/>
    </zone>
    <zone id='106' type-v2='layout-flow' param='vert' x='0' y='0' w='90000' h='90000'/>";

fn visibility_warnings(input: &AppInput) -> Vec<&str> {
    input
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "ASM0206")
        .map(|d| d.message.as_str())
        .collect()
}

const CHOICE: &str = "[Parameters].[Show]";
const CALC_CHOICE: &str = "[federated.golden].[Show]";
const PREFIX: &str =
    "Tableau shows or hides zones of `D1` by `Choice`, which the app does not follow";
const HIDE: &str = "[federated.golden].[Hide]";

/// Two sheets at one place, and the control of the parameter that chooses between them. No other
/// page shows the second: the workbook hides that worksheet's own tab.
const TURNS: &str = "
    <zone id='101' name='Totals / 100%' x='0' y='0' w='40000' h='40000'/>
    <zone id='102' name='Sales by Region' hidden-by-user='true' x='0' y='0' w='40000' h='40000'/>
    <zone id='103' type-v2='paramctrl' param='[Parameters].[Show]' x='50000' y='0' w='20000' h='10000'/>";

/// Each zone of `D1` that follows a parameter: its number, the values that show it, and whether it
/// is shown when the page opens.
fn followed(input: &AppInput) -> Vec<Value> {
    followed_in(input, "D1")
}

fn followed_in(input: &AppInput, dashboard: &str) -> Vec<Value> {
    let dashboard = input
        .dashboards
        .iter()
        .find(|d| d.name == dashboard)
        .unwrap();
    let json = serde_json::to_value(dashboard).unwrap();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let (planned, states) = (list(&json["plan"]["zones"]), list(&json["toggles"]));
    let turn = |zone: &Value| {
        let state = states.iter().find(|s| s["name"] == zone["shownBy"])?;
        let planned = planned.iter().find(|z| z["id"] == zone["zone"])?;
        let values = state["follows"]["values"].as_array()?;
        Some(json!([planned["zoneId"], values, state["initiallyShown"]]))
    };
    list(&json["zones"]).iter().filter_map(turn).collect()
}

fn has_sheet(input: &AppInput, name: &str) -> bool {
    input.sheets.iter().any(|s| s.name == name)
}

#[test]
fn zones_that_take_turns_in_one_place_follow_the_parameter() {
    let input = visibility_fixture(TURNS, &[(1, 101, CHOICE), (1, 102, HIDE)]);
    assert_eq!(visibility_warnings(&input), [""; 0]);
    let value = |value: bool| json!([{"kind": "boolean", "value": value}]);
    assert_eq!(
        followed(&input),
        [
            json!([101, value(true), true]),
            json!([102, value(false), false]),
        ]
    );
    assert!(has_sheet(&input, "Sales by Region"));
}

#[test]
fn zones_that_do_not_take_turns_in_one_place_stay_as_they_open() {
    let turns = vec![(1, 101, CHOICE), (1, 102, HIDE)];
    for (why, zones, bindings) in [
        (
            "the control of the parameter is hidden, and nothing else on the page sets it",
            TURNS.replace(
                "type-v2='paramctrl'",
                "type-v2='paramctrl' hidden-by-user='true'",
            ),
            turns.clone(),
        ),
        (
            "the zones stand at two rectangles and one is tiled",
            TURNS.replace(
                "hidden-by-user='true' x='0'",
                "hidden-by-user='true' x='1000'",
            ),
            turns.clone(),
        ),
        (
            "the file saved the zones otherwise than the parameter's value",
            TURNS.replace(
                "name='Totals / 100%'",
                "name='Totals / 100%' hidden-by-user='true'",
            ),
            turns,
        ),
        (
            "one value shows no zone at the tiled place",
            TURNS.to_owned(),
            vec![(1, 101, CHOICE)],
        ),
        (
            "a zone's test is no comparison of the parameter with a constant",
            TURNS.to_owned(),
            vec![(1, 101, "[federated.golden].[Through]"), (1, 102, HIDE)],
        ),
        (
            "the app draws the parameter's only control as a placeholder",
            TURNS.replace("type-v2='paramctrl'", "type-v2='paramctrl' mode='compact'"),
            vec![(1, 101, CHOICE), (1, 102, HIDE)],
        ),
    ] {
        let input = visibility_fixture(&zones, &bindings);
        // The app holds the parameter in every row, so what refuses it is the row's own reason.
        assert!(!input.inputs.is_empty(), "{why}");
        assert_eq!(followed(&input), [Value::Null; 0], "{why}");
        assert!(!visibility_warnings(&input).is_empty(), "{why}");
        assert!(!has_sheet(&input, "Sales by Region"), "{why}");
    }
}

/// A worksheet's zone at `place`, open or closed.
fn sheet_zone(id: u16, name: &str, open: bool, place: &str) -> String {
    let hidden = if open { "" } else { "hidden-by-user='true'" };
    format!("<zone id='{id}' name='{name}' {hidden} {place}/>")
}

fn control(id: u16, parameter: &str, hidden: &str) -> String {
    format!(
        "<zone id='{id}' type-v2='paramctrl' param='[Parameters].[{parameter}]' {hidden} \
         x='50000' y='0' w='20000' h='10000'/>"
    )
}

/// Each followed zone of `D1` with the values that show it: `101 true`.
fn shows(input: &AppInput) -> Vec<String> {
    let text = |value: &Value| match &value["value"] {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let row = |zone: &Value| {
        let values: Vec<String> = zone[1].as_array().unwrap().iter().map(text).collect();
        format!("{} {}", zone[0], values.join("+"))
    };
    followed(input).iter().map(row).collect()
}

const HERE: &str = "x='0' y='0' w='40000' h='40000'";
const THERE: &str = "x='0' y='50000' w='40000' h='40000'";

#[test]
fn a_panel_that_floats_on_the_page_opens_where_nothing_stands() {
    let panel = sheet_zone(102, "Sales by Region", false, HERE);
    let zones = format!("{ROOT}{panel}{}", control(120, "Show", ""));
    let input = visibility_fixture(&zones, &[(1, 102, HIDE)]);
    assert_eq!(shows(&input), ["102 false"]);
    assert_eq!(visibility_warnings(&input), [""; 0]);
    assert!(has_sheet(&input, "Sales by Region"));
}

#[test]
fn a_zone_in_a_floating_container_does_not_open_where_nothing_stands() {
    let sheet = sheet_zone(102, "Sales by Region", false, HERE);
    let panel = format!("<zone id='101' type-v2='layout-flow' param='vert' {HERE}>{sheet}</zone>");
    let zones = format!("{ROOT}{panel}{}", control(120, "Show", ""));
    let input = visibility_fixture(&zones, &[(1, 102, HIDE)]);
    assert!(shows(&input).is_empty());
    assert_eq!(visibility_warnings(&input).len(), 1);
    assert!(!has_sheet(&input, "Sales by Region"));
}

/// A floating container with `inside`, and the control of `Show`.
fn floating(inside: &str) -> String {
    let flow = format!("<zone id='110' type-v2='layout-flow' param='horz' {HERE}>{inside}</zone>");
    format!("{ROOT}{flow}{}", control(120, "Show", ""))
}

fn show_list(twb: String, extra: &str) -> String {
    let saved = "role='dimension' type='nominal' value='true'";
    let calc = "<calculation class='tableau' formula='true'/>";
    twb.replace(
        &format!("param-domain-type='any' {saved}>{calc}</column>"),
        &format!("param-domain-type='list' {saved}>{calc}<members><member value='true'/>{extra}</members></column>"),
    )
}

#[test]
fn the_closed_one_of_two_worksheets_in_a_container_opens_in_the_others_box() {
    let margin = "><zone-style><format attr='margin' value='8'/></zone-style></zone>";
    let open = sheet_zone(101, "Totals / 100%", true, HERE);
    let closed = sheet_zone(102, "Sales by Region", false, THERE).replace("/>", margin);
    for (inside, extra) in [
        (format!("{open}{closed}"), None),
        (format!("{closed}{open}"), Some("<member value='false'/>")),
    ] {
        let bindings = [(1, 101, CHOICE), (1, 102, HIDE)];
        let input = visibility_fixture_with(&floating(&inside), &bindings, |twb| match extra {
            Some(member) => show_list(twb, member),
            None => twb,
        });
        let mut states = shows(&input);
        states.sort();
        assert_eq!(states, ["101 true", "102 false"], "written list: {extra:?}");
        assert_eq!(visibility_warnings(&input), [""; 0]);
        assert!(has_sheet(&input, "Sales by Region"));
        let page = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
        let page = serde_json::to_value(page).unwrap();
        let find = |zones: &Value, id: i64| {
            let mut zones = zones.as_array().unwrap().iter();
            zones.find(|z| z["zoneId"] == id).unwrap().clone()
        };
        let here = json!({"x": 0, "y": 0, "width": 240, "height": 160});
        let there = json!({"x": 0, "y": 200, "width": 240, "height": 160});
        let (drawn, planned) = (&page["zones"], &page["plan"]["zones"]);
        assert_eq!(find(drawn, 101)["rect"], here);
        assert_eq!(find(drawn, 102)["rect"], here);
        assert_eq!(find(drawn, 101)["frame"]["margin"]["left"], 0);
        assert_eq!(find(drawn, 102)["frame"]["margin"]["left"], 8);
        assert_eq!(find(planned, 101)["outer"], here);
        assert_eq!(find(planned, 102)["outer"], there);
    }
}

#[test]
fn a_pair_deeper_in_a_floating_container_opens_inside_its_padding() {
    let inside = "x='1000' y='1500' w='38000' h='37000'";
    let style = |attr: &str| format!("<zone-style><format attr='{attr}' value='6'/></zone-style>");
    let open = sheet_zone(101, "Totals / 100%", true, inside)
        .replace("/>", &format!(">{}</zone>", style("margin")));
    let closed =
        sheet_zone(102, "Sales by Region", false, THERE).replace("/>", " is-fixed='false'/>");
    let pair = format!(
        "<zone id='111' type-v2='layout-flow' param='vert' {HERE}>{open}{closed}{}</zone>",
        style("padding")
    );
    let input = visibility_fixture(&floating(&pair), &[(1, 101, CHOICE), (1, 102, HIDE)]);
    assert_eq!(shows(&input), ["101 true", "102 false"]);
    let page = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
    let drawn = page.zones.iter().find(|z| z.zone_id == Some(102)).unwrap();
    let rect = serde_json::to_value(drawn.rect).unwrap();
    assert_eq!(rect, json!({"x": 6, "y": 6, "width": 228, "height": 148}));
}

#[test]
fn the_others_box_is_taken_whole_in_a_padded_container_inside_a_floating_one() {
    let open = "x='1000' y='1500' w='38000' h='37000'";
    let open = sheet_zone(101, "Totals / 100%", true, open);
    let closed = "x='0' y='50000' w='30000' h='20000'";
    let closed = sheet_zone(102, "Sales by Region", false, closed);
    let padding = "<zone-style><format attr='padding' value='6'/></zone-style>";
    for flow in ["horz", "vert"] {
        let inner = format!(
            "<zone id='111' type-v2='layout-flow' param='{flow}' {HERE}>\
             {open}{closed}{padding}</zone>"
        );
        let bindings = [(1, 101, CHOICE), (1, 102, HIDE)];
        let input = visibility_fixture(&floating(&inner), &bindings);
        let page = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
        let sheets = page.zones.iter().filter(|z| z.shown_by.is_some());
        let boxes: Vec<_> = sheets.map(|z| (z.zone_id, json!(z.rect))).collect();
        let place = json!({"x": 6, "y": 6, "width": 228, "height": 148});
        let both = [(Some(101), place.clone()), (Some(102), place)];
        assert_eq!(boxes, both, "{flow}");
    }
}

#[test]
fn a_closed_worksheet_is_left_out_where_its_box_is_not_known() {
    let turns = vec![(1, 101, CHOICE), (1, 102, HIDE)];
    let open = sheet_zone(101, "Totals / 100%", true, HERE);
    let closed = sheet_zone(102, "Sales by Region", false, THERE);
    let pair = floating(&format!("{open}{closed}"));
    for (why, zones, bindings) in [
        (
            "only one of the two has a condition",
            pair.clone(),
            vec![(1, 102, HIDE)],
        ),
        (
            "a third zone, though empty, is in the container",
            floating(&format!(
                "{open}{closed}<zone id='103' type-v2='empty' {THERE}/>"
            )),
            turns.clone(),
        ),
        (
            "the parameter has a list of values",
            pair.replace("[Show]", "[Parameter 1]"),
            vec![
                (1, 101, "[federated.golden].[Region Gate]"),
                (1, 102, "[federated.golden].[Segment Gate]"),
            ],
        ),
        (
            "the container is tiled",
            pair.replace(ROOT, &ROOT.replace("/>", ">")) + "</zone>",
            turns.clone(),
        ),
        (
            "the container lays nothing out",
            pair.replace("layout-flow' param='horz'", "layout-basic'"),
            turns.clone(),
        ),
        (
            "the open worksheet does not fill the container",
            pair.replace(&open, &open.replace("w='40000'", "w='30000'")),
            turns.clone(),
        ),
        (
            "the closed worksheet fills the container, and the open one does not",
            floating(&format!(
                "{}{}",
                sheet_zone(101, "Totals / 100%", true, THERE),
                sheet_zone(102, "Sales by Region", false, HERE)
            )),
            turns.clone(),
        ),
        (
            "the closed worksheet has a size of its own",
            pair.replace("hidden", "fixed-size='50' is-fixed='true' hidden"),
            turns.clone(),
        ),
        (
            "the closed zone is a text",
            floating(&format!(
                "{open}<zone id='102' type-v2='text' hidden-by-user='true' {THERE}>\
                 <formatted-text><run>Totals</run></formatted-text></zone>"
            )),
            turns.clone(),
        ),
        (
            "the open zone is a text",
            floating(&format!(
                "<zone id='101' type-v2='text' {HERE}><formatted-text><run>Totals</run>\
                 </formatted-text></zone>{closed}"
            )),
            turns,
        ),
    ] {
        let input = visibility_fixture(&zones, &bindings);
        assert!(shows(&input).is_empty(), "{why}");
        assert!(!visibility_warnings(&input).is_empty(), "{why}");
        assert!(!has_sheet(&input, "Sales by Region"), "{why}");
    }
}

#[test]
fn a_pair_on_a_page_of_no_fixed_size_stays_as_it_opens() {
    // The open one's own width takes the whole container, so it fills it here too.
    let open = sheet_zone(101, "Totals / 100%", true, HERE)
        .replace("/>", " fixed-size='2000' is-fixed='true'/>");
    let closed = sheet_zone(102, "Sales by Region", false, THERE);
    let pair = floating(&format!("{open}{closed}"));
    let bindings = [(1, 101, CHOICE), (1, 102, HIDE)];
    let size = "<size maxheight='400' maxwidth='600' minheight='400' minwidth='600'/>";
    let input = visibility_fixture_with(&pair, &bindings, |twb| {
        assert!(twb.contains(size));
        twb.replace(size, "<size sizing-mode='automatic'/>")
    });
    assert!(shows(&input).is_empty());
    assert!(!visibility_warnings(&input).is_empty());
}

#[test]
fn two_floating_zones_do_not_open_in_one_place_at_one_value() {
    let first = sheet_zone(102, "Sales by Region", false, HERE);
    let second = sheet_zone(103, "Monthly Sales", false, HERE);
    let zones = format!("{ROOT}{first}{second}{}", control(120, "Show", ""));
    let input = visibility_fixture(&zones, &[(1, 102, HIDE), (1, 103, HIDE)]);
    assert!(shows(&input).is_empty());
    let warnings = visibility_warnings(&input);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("102") && warnings[0].contains("103"));
    assert!(!has_sheet(&input, "Sales by Region"));
}

const OVER_CONTROL: &str = "x='50000' y='0' w='20000' h='10000'";

#[test]
fn a_panel_over_its_own_control_stays_as_saved() {
    let panel = sheet_zone(102, "Sales by Region", false, OVER_CONTROL);
    let zones = format!("{ROOT}{}{panel}", control(120, "Show", ""));
    let input = visibility_fixture(&zones, &[(1, 102, HIDE)]);
    assert!(shows(&input).is_empty());
    let warnings = visibility_warnings(&input);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("zone 102"));
    assert!(!has_sheet(&input, "Sales by Region"));
}

#[test]
fn a_panel_drawn_after_its_control_is_held_back_only_when_it_lies_over_it() {
    let below = control(120, "Show", "").replace(" y='0'", " y='50000'");
    for (why, place, expected) in [
        (
            "over a corner of it",
            "x='60000' y='55000' w='20000' h='10000'",
            &[][..],
        ),
        (
            "above it in its columns",
            "x='50000' y='0' w='20000' h='40000'",
            &["102 false"],
        ),
        (
            "beside it in its rows",
            "x='0' y='50000' w='40000' h='10000'",
            &["102 false"],
        ),
        ("in none of its columns or rows", HERE, &["102 false"]),
        (
            "ends where it begins, on the left",
            "x='30000' y='50000' w='20000' h='10000'",
            &["102 false"],
        ),
        (
            "begins where it ends, on the right",
            "x='70000' y='50000' w='20000' h='10000'",
            &["102 false"],
        ),
        (
            "ends where it begins, above",
            "x='50000' y='40000' w='20000' h='10000'",
            &["102 false"],
        ),
        (
            "begins where it ends, below",
            "x='50000' y='60000' w='20000' h='10000'",
            &["102 false"],
        ),
    ] {
        let panel = sheet_zone(102, "Sales by Region", false, place);
        let input = visibility_fixture(&format!("{ROOT}{below}{panel}"), &[(1, 102, HIDE)]);
        assert_eq!(shows(&input), expected, "{why}");
    }
}

#[test]
fn each_value_that_opens_a_panel_needs_a_control_in_reach() {
    const TAB_2: &str = "[federated.golden].[Tab 2]";
    const TAB_3: &str = "[federated.golden].[Tab 3]";
    const LOWER: &str = "x='50000' y='50000' w='20000' h='10000'";
    let lower = |parameter: &str, hidden: &str| {
        control(121, parameter, hidden).replace(OVER_CONTROL, LOWER)
    };
    let sheet = |id: u16, place: &str| sheet_zone(id, "Sales by Region", false, place);
    let boxed = |zone: &str| {
        format!(
            "<zone id='101' type-v2='layout-flow' param='vert' hidden-by-user='true' {THERE}>\
             {}</zone>",
            zone.replace(OVER_CONTROL, "x='0' y='50000' w='20000' h='10000'")
        )
    };
    let tab = control(120, "Tab", "");
    let show = control(120, "Show", "");
    for (why, zones, bindings, expected) in [
        (
            "each of two panels leaves one of two controls clear",
            tab.clone() + &lower("Tab", "") + &sheet(102, OVER_CONTROL) + &sheet(103, LOWER),
            vec![(1, 102, TAB_2), (1, 103, TAB_3)],
            &["102 2", "103 3"][..],
        ),
        (
            "one of two panels lies over the only control",
            tab.clone() + &sheet(102, HERE) + &sheet(103, OVER_CONTROL),
            vec![(1, 102, TAB_2), (1, 103, TAB_3)],
            &[],
        ),
        (
            "the other control stands in a panel that is closed at that value",
            tab + &boxed(&control(121, "Tab", "")) + &sheet(103, OVER_CONTROL),
            vec![(1, 101, TAB_2), (1, 103, TAB_3)],
            &[],
        ),
        (
            "the other control stands in a panel of another parameter",
            show.clone()
                + &lower("Tab", "")
                + &boxed(&control(122, "Show", ""))
                + &sheet(102, OVER_CONTROL),
            vec![(1, 101, TAB_2), (1, 102, HIDE)],
            &["122 2"],
        ),
        (
            "a button opens the other control",
            show.clone()
                + &lower("Show", "hidden-by-user='true'")
                + &show_hide_button(301, "", 80000, 121)
                + &sheet(102, OVER_CONTROL),
            vec![(1, 102, HIDE)],
            &["102 false"],
        ),
        (
            "the panel lies over the button that opens the other control",
            show.clone()
                + &lower("Show", "hidden-by-user='true'")
                + &show_hide_button(301, "", 0, 121)
                + &sheet(102, OVER_CONTROL),
            vec![(1, 102, HIDE)],
            &[],
        ),
        (
            "the button that opens the other control goes at that value",
            show.clone()
                + &lower("Show", "hidden-by-user='true'")
                + &show_hide_button(301, "", 80000, 121)
                + &sheet(102, OVER_CONTROL),
            vec![(1, 301, CHOICE), (1, 102, HIDE)],
            &[],
        ),
        (
            "a button opens the only control, under the panel",
            control(120, "Show", "hidden-by-user='true'")
                + &show_hide_button(301, "", 80000, 120)
                + &sheet(102, OVER_CONTROL),
            vec![(1, 102, HIDE)],
            &[],
        ),
        (
            "text that is always open lies over the only control",
            show.clone() + &text_at(130, OVER_CONTROL, false) + &sheet(102, HERE),
            vec![(1, 102, HIDE)],
            &["102 false"],
        ),
        (
            "a button opens text over the only control",
            show.clone()
                + &text_at(130, OVER_CONTROL, true)
                + &show_hide_button(301, "", 80000, 130)
                + &sheet(102, HERE),
            vec![(1, 102, HIDE)],
            &["102 false"],
        ),
        (
            "the panel lies over a button that opens something else",
            lower("Show", "")
                + &text_at(130, THERE, true)
                + &show_hide_button(301, "", 0, 130)
                + &sheet(102, OVER_CONTROL),
            vec![(1, 102, HIDE)],
            &["102 false"],
        ),
        (
            "the only control stands in the closed panel",
            boxed(&control(121, "Show", "")),
            vec![(1, 101, HIDE)],
            &[],
        ),
        (
            "two controls take turns beside another parameter's panel",
            show + &lower("Show", "hidden-by-user='true'")
                + &control(122, "Tab", "")
                    .replace(OVER_CONTROL, "x='75000' y='0' w='20000' h='10000'")
                + &sheet(103, HERE),
            vec![(1, 120, CHOICE), (1, 121, HIDE), (1, 103, TAB_2)],
            &["120 true", "121 false", "103 2"],
        ),
    ] {
        let input = visibility_fixture(&format!("{ROOT}{zones}"), &bindings);
        assert_eq!(shows(&input), expected, "{why}");
    }
}

#[test]
fn a_panel_held_back_on_one_page_is_followed_on_another() {
    let blocked = sheet_zone(102, "Sales by Region", false, OVER_CONTROL);
    let clear = sheet_zone(103, "Monthly Sales", false, HERE);
    let zones = format!("{ROOT}{}{blocked}{clear}", control(120, "Show", ""));
    let input = visibility_fixture(&zones, &[(1, 102, HIDE), (2, 103, HIDE)]);
    assert!(shows(&input).is_empty());
    let value = json!([{"kind": "boolean", "value": false}]);
    assert_eq!(followed_in(&input, "D2"), [json!([103, value, false])]);
}

#[test]
fn a_panel_held_back_leaves_another_parameters_panel_alone() {
    let blocked = sheet_zone(102, "Sales by Region", false, OVER_CONTROL);
    let clear = sheet_zone(103, "Monthly Sales", false, THERE);
    let zones = format!(
        "{ROOT}{}{}{blocked}{clear}",
        control(120, "Show", ""),
        control(121, "Tab", "")
    );
    let input = visibility_fixture(
        &zones,
        &[(1, 102, HIDE), (1, 103, "[federated.golden].[Tab 2]")],
    );
    assert_eq!(shows(&input), ["103 2"]);
    let warnings = visibility_warnings(&input);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("zone 102"));
    assert!(!has_sheet(&input, "Sales by Region"));
    assert!(has_sheet(&input, "Monthly Sales"));
}

#[test]
fn a_control_for_another_parameter_does_not_make_a_panel_safe_to_open() {
    let blocked = sheet_zone(102, "Sales by Region", false, OVER_CONTROL);
    let unrelated = control(121, "Tab", "").replace(" y='0'", " y='50000'");
    let zones = format!("{ROOT}{}{unrelated}{blocked}", control(120, "Show", ""));
    let input = visibility_fixture(&zones, &[(1, 102, HIDE)]);
    assert!(shows(&input).is_empty());
    assert!(!has_sheet(&input, "Sales by Region"));
}

#[test]
fn a_panel_over_the_only_control_holds_back_the_tiled_pair_too() {
    let panel = sheet_zone(104, "Monthly Sales", false, OVER_CONTROL);
    let input = visibility_fixture(
        &format!("{TURNS}{panel}"),
        &[(1, 101, CHOICE), (1, 102, HIDE), (1, 104, HIDE)],
    );
    assert!(shows(&input).is_empty());
    assert_eq!(visibility_warnings(&input).len(), 2);
    assert!(!has_sheet(&input, "Sales by Region"));
}

#[test]
fn a_lone_floating_panel_follows_the_parameter_with_a_tiled_pair() {
    let panel = sheet_zone(
        104,
        "Monthly Sales",
        true,
        "x='50000' y='20000' w='40000' h='40000'",
    );
    let input = visibility_fixture(
        &format!("{TURNS}{panel}"),
        &[(1, 101, CHOICE), (1, 102, HIDE), (1, 104, CHOICE)],
    );
    assert_eq!(shows(&input), ["101 true", "102 false", "104 true"]);
    assert!(visibility_warnings(&input).is_empty());
}

#[test]
fn a_list_of_more_than_a_hundred_values_is_not_followed() {
    let panel = sheet_zone(102, "Sales by Region", false, HERE);
    let zones = format!("{ROOT}{panel}{}", control(120, "Tab", ""));
    for (count, expected) in [(100, &["102 2"][..]), (101, &[][..])] {
        let input =
            visibility_fixture_with(&zones, &[(1, 102, "[federated.golden].[Tab 2]")], |twb| {
                let members: String = (1..=count)
                    .map(|n| format!("<member value='{n}'/>"))
                    .collect();
                twb.replacen(
                    "<member value='1'/><member value='2'/><member value='3'/>",
                    &members,
                    1,
                )
            });
        assert_eq!(shows(&input), expected, "{count} values");
        assert_eq!(
            visibility_warnings(&input).len(),
            usize::from(count > 100),
            "{count} values"
        );
    }
}

#[test]
fn zones_that_take_turns_over_more_than_a_hundred_values_are_not_followed() {
    let pair = sheet_zone(101, "Totals / 100%", true, HERE)
        + &sheet_zone(102, "Sales by Region", false, HERE);
    let zones = format!("{ROOT}{pair}{}", control(120, "Tab", ""));
    let bindings = [
        (1, 101, "[federated.golden].[Tab 3]"),
        (1, 102, "[federated.golden].[Tab 2]"),
    ];
    for (count, expected) in [(100, 2), (101, 0)] {
        let input = visibility_fixture_with(&zones, &bindings, |twb| {
            let members: String = (1..=count)
                .map(|n| format!("<member value='{n}'/>"))
                .collect();
            twb.replacen(
                "<member value='1'/><member value='2'/><member value='3'/>",
                &members,
                1,
            )
            .replacen(
                "'[Parameters].[Tab] = 3'",
                "'[Parameters].[Tab] &lt;&gt; 2'",
                1,
            )
        });
        assert_eq!(shows(&input).len(), expected, "{count} values");
    }
}

fn workbook_with_click_panels(zones: &str, bindings: &[(u8, u16, &str)], actions: &str) -> String {
    let graph = visibility_graph(bindings);
    String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen(
            "<aliases enabled='yes' />",
            "<aliases enabled='yes' /><column datatype='boolean' name='[Show]' caption='Choice' \
             param-domain-type='any' role='dimension' type='nominal' value='true'>\
             <calculation class='tableau' formula='true'/></column>",
            1,
        )
        .replacen(
            "<column caption='Region'",
            "<column datatype='boolean' name='[Segment Gate]'><calculation class='tableau' \
             formula='[Parameters].[Parameter 1] = &quot;Segment&quot;'/></column>\
             <column datatype='boolean' name='[Hide]'><calculation class='tableau' \
             formula='[Parameters].[Show] = false'/></column><column caption='Region'",
            1,
        )
        .replacen("</zones>", &format!("{zones}</zones>"), 1)
        .replace("</dashboards>", &format!("</dashboards>{graph}"))
        .replacen("</actions>", actions, 1)
}

fn text_at(id: u16, place: &str, hidden: bool) -> String {
    let hidden = if hidden { "hidden-by-user='true'" } else { "" };
    format!(
        "<zone id='{id}' type-v2='text' {hidden} {place}><formatted-text><run>Panel text</run></formatted-text></zone>"
    )
}

#[test]
fn a_panel_opened_by_a_click_needs_a_mark_in_reach_that_sets_it() {
    let cover = "x='0' y='32000' w='34000' h='68000'";
    let close_at = "x='1000' y='33000' w='10000' h='10000'";
    let gate = "[federated.golden].[Segment Gate]";
    let mut differences = Vec::new();
    for (behavior, place, obstruction, answer, expected) in [
        ("inside the panel", "inside", false, "planned", true),
        ("refused close action", "inside", false, "median", false),
        (
            "close chart is a placeholder",
            "inside",
            false,
            "placeholder",
            false,
        ),
        (
            "close chart has no query",
            "inside",
            false,
            "unplanned",
            false,
        ),
        (
            "close chart has no query at that value",
            "inside",
            false,
            "unserved",
            false,
        ),
        ("without a data path", "inside", false, "no data", true),
        ("text over the close mark", "inside", true, "planned", false),
        (
            "close mark in front of the panel",
            "after",
            false,
            "planned",
            true,
        ),
        (
            "close mark behind the panel",
            "before",
            false,
            "planned",
            false,
        ),
        (
            "panel leaves the opener clear",
            "none",
            false,
            "planned",
            true,
        ),
    ] {
        let chart = sheet_zone(102, "Segment Summary", false, close_at);
        let mut bindings = vec![(21, 101, gate)];
        let zones = if place == "inside" {
            let notice = if obstruction {
                text_at(103, close_at, true)
            } else {
                String::new()
            };
            format!(
                "<zone id='101' type-v2='layout-flow' param='vert' hidden-by-user='true' {cover}>\
                     <zone-style><format attr='background-color' value='#f4f6f8'/></zone-style>{chart}{notice}</zone>"
            )
        } else if place == "none" {
            text_at(101, "x='0' y='0' w='40000' h='20000'", true)
        } else {
            bindings.push((21, 102, gate));
            let panel = text_at(101, cover, true);
            if place == "before" {
                format!("{chart}{panel}")
            } else {
                format!("{panel}{chart}")
            }
        };
        let close = PICK_REGION
            .replace("caption='Pick'", "caption='Close'")
            .replace("Action2_Pick", "Action3_Close")
            .replace("Sales by Region", "Segment Summary")
            .replace("none:Region", "none:Segment");
        let close = if answer == "median" {
            let refused = close
                .replace("caption='Close'", "caption='Refused close'")
                .replace("Action3_Close", "Action4_Refused")
                .replace("[Parameter 1]'", "[Parameter 2]'")
                .replace("type='attr'", "type='median'");
            close.replace("</actions>", &refused)
        } else {
            close
        };
        let actions = if place == "none" {
            PICK_REGION.to_owned()
        } else {
            PICK_REGION.replace("</actions>", &close)
        };
        let mut twb = workbook_with_click_panels(&zones, &bindings, &actions);
        if answer == "unserved" {
            twb = twb.replace(
                "formula='[Order Date] &lt;= TODAY()'",
                "formula='IF [Parameters].[Parameter 1] = &quot;Region&quot; \
                 THEN [Order Date] &lt;= TODAY() ELSE RAWSQL_BOOL(&quot;1=1&quot;) END'",
            );
        }
        let (mut prepared, capture) = prepare_twb(twb);
        let mut planned = data(&prepared);
        if answer == "placeholder" {
            leave_as_placeholder(&mut prepared, &mut planned, "Segment Summary");
        } else if answer == "unplanned" {
            let close = prepared
                .model
                .worksheets
                .iter()
                .find(|w| w.name == "Segment Summary")
                .unwrap();
            planned.insert_unplanned(close.id.clone(), vec!["blocked for the test".to_owned()]);
        }
        let args = prepared.inputs(Some(&capture));
        let app = if answer == "no data" {
            rfm_assemble::build(&args)
        } else {
            rfm_assemble::build(&args.with_data(&planned))
        };
        assert!(app.actions.iter().any(|a| matches!(a, AppAction::Parameter { parameter, sources, .. }
            if parameter == "breakdown" && sources.iter().any(|s| s.sheet.as_str() == "ws:Sales by Region"))), "{behavior}: opener is not wired");
        let states = followed_in(&app, "Overview");
        let actual = states.iter().any(|s| s[0] == 101);
        if actual != expected {
            differences.push((behavior, expected, actual));
        }
    }
    assert!(differences.is_empty(), "{differences:?}");
}

#[test]
fn a_panel_held_back_changes_no_other_answer() {
    const TWIN: &str = "Panel Action Source";
    let build = |first_place: Option<&str>| {
        let mut zones = control(120, "Show", "");
        let mut bindings = vec![(21, 103, "[federated.golden].[Segment Gate]")];
        if let Some(place) = first_place {
            zones += &sheet_zone(102, TWIN, false, place);
            bindings.push((21, 102, HIDE));
        }
        zones += &text_at(103, "x='73000' y='0' w='24000' h='10000'", true);
        let twb = workbook_with_click_panels(&zones, &bindings, PICK_REGION);
        let (_, sheet) = twb
            .split_once("<worksheet name='Sales by Region'>")
            .unwrap();
        let (body, _) = sheet.split_once("</worksheet>").unwrap();
        let twb = twb
            .replacen(
                "</worksheets>",
                &format!("<worksheet name='{TWIN}'>{body}</worksheet></worksheets>"),
                1,
            )
            .replacen(
                "</windows>",
                &format!("<window class='worksheet' hidden='true' name='{TWIN}'/></windows>"),
                1,
            );
        let (mut prepared, capture) = prepare_twb(twb);
        let twin = prepared
            .model
            .worksheets
            .iter()
            .find(|w| w.name == TWIN)
            .unwrap()
            .id
            .clone();
        let action = prepared
            .model
            .actions
            .iter_mut()
            .find(|a| a.caption.as_deref() == Some("Pick"))
            .unwrap();
        action.sources.push(twin);
        action.sources.sort();
        let planned = data(&prepared);
        rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&planned))
    };
    let open = build(Some("x='76000' y='14000' w='15000' h='10000'"));
    let held = build(Some(OVER_CONTROL));
    let absent = build(None);
    let action = |input: &AppInput| {
        let pick = input
            .actions
            .iter()
            .find(|a| matches!(a, AppAction::Parameter { caption, .. } if caption == "Pick"))
            .unwrap();
        serde_json::to_value(pick).unwrap()
    };
    let zone = |input: &AppInput| {
        let page = input
            .dashboards
            .iter()
            .find(|page| page.name == "Overview")
            .unwrap();
        serde_json::to_value(page.zones.iter().find(|z| z.zone_id == Some(103)).unwrap()).unwrap()
    };
    assert_eq!(action(&open)["sources"].as_array().unwrap().len(), 2);
    assert!(!has_sheet(&held, TWIN));
    assert_eq!(
        followed_in(&held, "Overview"),
        [json!([103, [{"kind":"string","value":"Segment"}], false])]
    );
    assert_eq!(
        followed_in(&held, "Overview"),
        followed_in(&absent, "Overview")
    );
    assert_eq!(zone(&held), zone(&absent));
    assert_eq!(action(&held), action(&absent));
}

#[test]
fn turns_are_read_from_each_comparison_the_app_can_test() {
    let calc = |name: &str| format!("[federated.golden].[{name}]");
    let two = |place: &str| {
        sheet_zone(101, "Totals / 100%", true, place)
            + &sheet_zone(102, "Sales by Region", false, place)
    };
    let button = "<zone id='121' type-v2='dashboard-object' x='75000' y='0' w='20000' h='10000'>
      <button action='' active-visual-state-index='1' button-type='text'>
        <toggle-action>tabdoc:toggle-button-click-action zone-id=&quot;121&quot; zone-ids=[120]</toggle-action>
        <button-visual-state><caption>Hide</caption></button-visual-state>
        <button-visual-state><caption>Show</caption></button-visual-state>
      </button>
    </zone>";
    for (why, zones, bindings, expected) in [
        (
            "parentheses, and a constant on the left that must not be equal",
            two(HERE) + &control(120, "Show", ""),
            vec![(101, calc("Shown")), (102, calc("Not Shown"))],
            vec!["101 true", "102 false"],
        ),
        (
            "three whole numbers, three zones",
            two(HERE) + &sheet_zone(103, "Monthly Sales", false, HERE) + &control(120, "Tab", ""),
            vec![
                (101, calc("Tab 1")),
                (102, calc("Tab 2")),
                (103, calc("Tab 3")),
            ],
            vec!["101 1", "102 2", "103 3"],
        ),
        (
            "texts",
            two(HERE) + &control(120, "Parameter 1", ""),
            vec![(101, calc("Region Gate")), (102, calc("Segment Gate"))],
            vec!["101 Region", "102 Segment"],
        ),
        (
            "two places, one zone in each at every value",
            two(HERE)
                + &sheet_zone(103, "Monthly Sales", false, THERE)
                + &sheet_zone(104, "Segment Summary", true, THERE)
                + &control(120, "Show", ""),
            vec![
                (101, CHOICE.to_owned()),
                (102, calc("Hide")),
                (103, calc("Hide")),
                (104, CHOICE.to_owned()),
            ],
            vec!["101 true", "102 false", "103 false", "104 true"],
        ),
        (
            "one place, zones with their own margins",
            two(HERE).replacen(
                "/>",
                "><zone-style><format attr='margin' value='8'/></zone-style></zone>",
                1,
            ) + &control(120, "Show", ""),
            vec![(101, CHOICE.to_owned()), (102, calc("Hide"))],
            vec!["101 true", "102 false"],
        ),
        (
            "a button brings in the control",
            two(HERE) + &control(120, "Show", "hidden-by-user='true'") + button,
            vec![(101, CHOICE.to_owned()), (102, calc("Hide"))],
            vec!["101 true", "102 false"],
        ),
    ] {
        let bindings: Vec<_> = bindings.iter().map(|(z, f)| (1, *z, f.as_str())).collect();
        let input = visibility_fixture(&zones, &bindings);
        assert_eq!(shows(&input), expected, "{why}");
        assert_eq!(visibility_warnings(&input), [""; 0], "{why}");
        assert!(has_sheet(&input, "Sales by Region"), "{why}");
    }
}

#[test]
fn a_parameter_the_app_cannot_follow_whole_changes_no_zone() {
    let calc = |name: &str| format!("[federated.golden].[{name}]");
    let two = sheet_zone(101, "Totals / 100%", true, HERE)
        + &sheet_zone(102, "Sales by Region", false, HERE);
    let boxed = |id: u16, zone: &str| {
        format!("<zone id='{id}' type-v2='layout-flow' param='vert' {HERE}>{zone}</zone>")
    };
    let choice = || vec![(101, CHOICE.to_owned()), (102, calc("Hide"))];
    let texts = |a: &str, b: &str| vec![(101, calc(a)), (102, calc(b))];
    for (why, key, zones, bindings) in [
        (
            "two zones show at one value",
            "choice",
            two.clone() + &sheet_zone(103, "Monthly Sales", true, HERE) + &control(120, "Show", ""),
            [choice(), vec![(103, CHOICE.to_owned())]].concat(),
        ),
        (
            "the zones stand in two containers of one rectangle",
            "choice",
            boxed(110, &sheet_zone(101, "Totals / 100%", true, HERE))
                + &boxed(111, &sheet_zone(102, "Sales by Region", false, HERE))
                + &control(120, "Show", ""),
            choice(),
        ),
        (
            "another zone reads the parameter through a second calculation",
            "choice",
            two.clone()
                + &sheet_zone(103, "Monthly Sales", true, THERE)
                + &control(120, "Show", ""),
            [choice(), vec![(103, calc("Through"))]].concat(),
        ),
        (
            "another driver decides about the container around them",
            "choice",
            boxed(110, &two) + &control(120, "Show", ""),
            [choice(), vec![(110, calc("Region Gate"))]].concat(),
        ),
        (
            "a text of the tests differs from a value only in case",
            "breakdown",
            two.clone() + &control(120, "Parameter 1", ""),
            texts("Not Lower Gate", "Lower Gate"),
        ),
        (
            "the saved value is none of the parameter's values",
            "odd",
            two.replacen("' ", "' hidden-by-user='true' ", 1) + &control(120, "Odd", ""),
            texts("Odd 1", "Odd 2"),
        ),
        (
            "the page's only control sets another parameter",
            "breakdown",
            two.clone()
                + &sheet_zone(103, "Sales by Breakdown", true, THERE)
                + &control(120, "Show", "")
                + "<zone id='122' type-v2='text' x='75000' y='0' w='20000' h='10000'><formatted-text>\
                   <run>&lt;[Parameters].[Parameter 1]&gt;</run></formatted-text></zone>",
            texts("Region Gate", "Segment Gate"),
        ),
    ] {
        let bindings: Vec<_> = bindings.iter().map(|(z, f)| (1, *z, f.as_str())).collect();
        let input = visibility_fixture(&zones, &bindings);
        assert!(input.inputs.iter().any(|p| p.key == key), "{why}");
        assert!(shows(&input).is_empty(), "{why}: {:?}", shows(&input));
        assert!(!visibility_warnings(&input).is_empty(), "{why}");
        assert!(!has_sheet(&input, "Sales by Region"), "{why}");
    }
}

#[test]
fn a_page_that_follows_one_parameter_still_names_the_zones_of_another() {
    let calc = |name: &str| format!("[federated.golden].[{name}]");
    let zones = sheet_zone(101, "Totals / 100%", true, HERE)
        + &sheet_zone(102, "Sales by Region", false, HERE)
        + &sheet_zone(103, "Monthly Sales", true, THERE)
        + &control(120, "Show", "")
        + &control(121, "Parameter 1", "");
    let gate = calc("Not Lower Gate");
    let input = visibility_fixture(&zones, &[(1, 101, CHOICE), (1, 102, HIDE), (1, 103, &gate)]);
    assert_eq!(shows(&input), ["101 true", "102 false"]);
    let warnings = visibility_warnings(&input);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("zone 103") && !warnings[0].contains("zone 101"));
}

#[test]
fn a_chart_that_opens_closed_shares_its_colours_with_its_legend() {
    let legend = |hidden: &str, place: &str| {
        format!(
            "<zone id='104' name='Monthly Sales' param='[federated.golden].[none:Segment:nk]' \
             type-v2='color' {hidden} {place}/>"
        )
    };
    let chart = sheet_zone(
        103,
        "Monthly Sales",
        false,
        "x='0' y='0' w='40000' h='20000'",
    );
    let panel = |inside: &str| {
        format!(
            "<zone id='102' type-v2='layout-flow' param='vert' hidden-by-user='true' {HERE}>\
             {chart}{inside}</zone>"
        )
    };
    let closed = legend(
        "hidden-by-user='true'",
        "x='0' y='20000' w='40000' h='20000'",
    );
    for (why, inside, outside) in [
        (
            "the legend stays open beside it",
            String::new(),
            legend("", THERE),
        ),
        ("the legend is closed with it", closed, String::new()),
    ] {
        let zones = sheet_zone(101, "Totals / 100%", true, HERE)
            + &panel(&inside)
            + &outside
            + &control(120, "Show", "");
        let input = visibility_fixture(&zones, &[(1, 101, CHOICE), (1, 102, HIDE)]);
        let sheet = input.sheets.iter().find(|s| s.name == "Monthly Sales");
        let sheet = sheet.unwrap_or_else(|| panic!("{why}"));
        let scale = input.scales.iter().find(|s| s.sheet == sheet.id).unwrap();
        assert_ne!(scale.file, sheet.file, "{why}");
        let page = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
        assert!(
            page.zones.iter().any(|z| matches!(&z.content,
                ZoneRender::Legend { scale: shown, .. } if *shown == scale.name)),
            "{why}"
        );
    }
}

#[test]
fn a_followed_zone_that_draws_nothing_adds_no_state() {
    let empty = format!("<zone id='102' type-v2='empty' hidden-by-user='true' {HERE}/>");
    let zones = sheet_zone(101, "Totals / 100%", true, HERE) + &empty + &control(120, "Show", "");
    let input = visibility_fixture(&zones, &[(1, 101, CHOICE), (1, 102, HIDE)]);
    assert_eq!(visibility_warnings(&input), [""; 0]);
    assert_eq!(shows(&input), ["101 true"]);
    let page = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
    assert_eq!(page.toggles.len(), 1, "{:?}", page.toggles);
}

const PICK_REGION: &str = "<edit-parameter-action caption='Pick' name='[Action2_Pick]'>\
    <activation type='on-select'/>\
    <source dashboard='Overview' type='sheet' worksheet='Sales by Region'/>\
    <params><param name='source-field' value='[federated.golden].[none:Region:nk]'/>\
    <param name='target-parameter' value='[Parameters].[Parameter 1]'/></params>\
    <agg-type type='attr'/></edit-parameter-action></actions>";

fn turns_by_click_workbook(action: &str) -> String {
    let gate = |value: &str| {
        format!(
            "<column datatype='boolean' name='[{value} Gate]'><calculation class='tableau' \
             formula='[Parameters].[Parameter 1] = &quot;{value}&quot;'/></column>"
        )
    };
    let text = |id: u16, hidden: &str| {
        format!(
            "<zone id='{id}' type-v2='text' {hidden} x='0' y='0' w='40000' h='40000'>\
             <formatted-text><run>{id}</run></formatted-text></zone>"
        )
    };
    let graph = visibility_graph(&[
        (21, 101, "[federated.golden].[Region Gate]"),
        (21, 102, "[federated.golden].[Segment Gate]"),
    ]);
    String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replace(
            "<column caption='Region'",
            &format!(
                "{}{}<column caption='Region'",
                gate("Region"),
                gate("Segment")
            ),
        )
        .replacen(
            "</zones>",
            &format!(
                "{}{}</zones>",
                text(101, ""),
                text(102, "hidden-by-user='true'")
            ),
            1,
        )
        .replace("</dashboards>", &format!("</dashboards>{graph}"))
        .replacen("</actions>", action, 1)
}

#[test]
fn a_click_sets_turns_only_when_the_app_answers_it() {
    let workbook = turns_by_click_workbook(PICK_REGION);
    let parameter = "name='[Parameter 1]'";
    let another = |activation: &str, parameter: u8, aggregation: &str| {
        format!(
            "<edit-parameter-action caption='Pick again' name='[Action3_Pick]'>\
             <activation type='{activation}'/>\
             <source dashboard='Overview' type='sheet' worksheet='Sales by Region'/>\
             <params><param name='source-field' value='[federated.golden].[none:Region:nk]'/>\
             <param name='target-parameter' value='[Parameters].[Parameter {parameter}]'/></params>\
             <agg-type type='{aggregation}'/></edit-parameter-action></actions>"
        )
    };
    let disagree = another("on-select", 1, "max");
    let refused = another("on-select", 2, "median");
    let hover = another("on-hover", 2, "median");
    let elsewhere = refused
        .replace("'Sales by Region'", "'Monthly Sales'")
        .replace("[none:Region:nk]", "[none:Segment:nk]");
    for (why, from, to, drawn, count) in [
        ("as it stands", "", "", true, 2),
        ("a placeholder has no marks", "", "", false, 0),
        (
            "pointing sets nothing",
            "<activation type='on-select'/>",
            "<activation type='on-hover'/>",
            true,
            0,
        ),
        (
            "no mark carries the field",
            "[none:Region:nk]'/><param",
            "[none:Profit:nk]'/><param",
            true,
            0,
        ),
        (
            "another parameter is set",
            "[Parameters].[Parameter 1]'/></params>",
            "[Parameters].[Parameter 2]'/></params>",
            true,
            0,
        ),
        (
            "the parameter opens on a field's value, which is not known before the page asks",
            parameter,
            "name='[Parameter 1]' default-value-field='[federated.golden].[Region]'",
            true,
            0,
        ),
        (
            "an unknown aggregation is refused",
            "<agg-type type='attr'/>",
            "<agg-type type='median'/>",
            true,
            0,
        ),
        (
            "two setters of the same parameter disagree",
            "</actions>",
            &disagree,
            true,
            0,
        ),
        (
            "a refused setter of another parameter stops the click",
            "</actions>",
            &refused,
            true,
            0,
        ),
        (
            "a refused action of another chart does not stop the click",
            "</actions>",
            &elsewhere,
            true,
            2,
        ),
        (
            "an action left out on hover does not stop the click",
            "</actions>",
            &hover,
            true,
            2,
        ),
    ] {
        assert!(workbook.contains(from), "{why}");
        let twb = if from.is_empty() {
            workbook.clone()
        } else {
            workbook.replace(from, to)
        };
        let (mut prepared, capture) = prepare_twb(twb);
        let mut data = data(&prepared);
        if !drawn {
            leave_as_placeholder(&mut prepared, &mut data, "Sales by Region");
        }
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        assert!(input.inputs.iter().any(|p| p.key == "breakdown"), "{why}");
        assert_eq!(followed_in(&input, "Overview").len(), count, "{why}");
        assert_eq!(visibility_warnings(&input).is_empty(), count > 0, "{why}");
    }
}

/// The workbook with a parameter `Side`, a list of two texts, and a test for each of them.
fn with_side(workbook: &str) -> String {
    let side = "<column caption='Side' datatype='string' name='[Parameter 3]' \
         param-domain-type='list' role='measure' type='nominal' value='&quot;Left&quot;'>\
         <calculation class='tableau' formula='&quot;Left&quot;'/><members>\
         <member value='&quot;Left&quot;'/><member value='&quot;Right&quot;'/></members></column>";
    let test = |value: &str| {
        format!(
            "<column datatype='boolean' name='[{value} Side]'><calculation class='tableau' \
             formula='[Parameters].[Parameter 3] = &quot;{value}&quot;'/></column>"
        )
    };
    let tests = test("Left") + &test("Right");
    // The parameters are the workbook's first data source.
    workbook
        .replacen("</datasource>", &format!("{side}</datasource>"), 1)
        .replacen(
            "<column caption='Region'",
            &format!("{tests}<column caption='Region'"),
            1,
        )
}

#[test]
fn a_parameter_that_only_zones_read_is_an_input_where_a_page_follows_it() {
    let zones = text_at(201, HERE, false) + &text_at(202, HERE, true);
    let bindings = [
        (21, 201, "[federated.golden].[Left Side]"),
        (21, 202, "[federated.golden].[Right Side]"),
    ];
    let pick = PICK_REGION.replace("[Parameter 1]'", "[Parameter 3]'");
    let workbook = with_side(&workbook_with_click_panels(&zones, &bindings, &pick));
    let (prepared, capture) = prepare_twb(workbook);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let value = |value: &str| json!([{"kind": "string", "value": value}]);
    assert_eq!(
        followed_in(&input, "Overview"),
        [
            json!([201, value("Left"), true]),
            json!([202, value("Right"), false]),
        ]
    );
    let keys: Vec<_> = input.inputs.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys.iter().filter(|key| **key == "side").count(), 1);
    assert_eq!(keys.last(), Some(&"side"));
    assert_eq!(visibility_warnings(&input), [""; 0]);
    assert!(input.actions.iter().any(|action| {
        matches!(action, AppAction::Parameter { parameter, sources, .. }
            if parameter == "side" && sources.iter().any(|s| s.sheet.as_str() == "ws:Sales by Region"))
    }));
    assert!(actions_left_out(&input, "ws:Sales by Region", "Pick").is_empty());
}

const SIDE_TURNS: [(u8, u16, &str); 2] = [
    (21, 201, "[federated.golden].[Left Side]"),
    (21, 202, "[federated.golden].[Right Side]"),
];

fn side_zones(place: &str) -> String {
    text_at(201, place, false) + &text_at(202, place, true)
}

fn side_pick() -> String {
    PICK_REGION.replace("[Parameter 1]'", "[Parameter 3]'")
}

/// Builds on a thread of its own: a fault that keeps the rounds of `build` from ending must fail
/// the test, not hang the run.
fn build_parameter_fixture(workbook: String) -> AppInput {
    let (done, built) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (prepared, capture) = prepare_twb(workbook);
        let data = data(&prepared);
        let app = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        done.send(app).unwrap();
    });
    let limit = std::time::Duration::from_secs(60);
    built
        .recv_timeout(limit)
        .expect("the rounds of `build` end")
}

#[test]
fn a_parameter_that_only_zones_read_and_no_page_follows_leaves_no_trace() {
    let other_turns = [
        (21, 203, "[federated.golden].[Region Gate]"),
        (21, 204, "[federated.golden].[Segment Gate]"),
    ];
    let refused = side_pick()
        .replace("caption='Pick'", "caption='Refused'")
        .replace("Action2_Pick", "Action3_Refused")
        .replace("type='attr'", "type='median'");
    let build = |row, linked| {
        let visible = side_zones(HERE);
        let empty = format!(
            "<zone id='201' type-v2='empty' {HERE}/>\
             <zone id='202' type-v2='empty' hidden-by-user='true' {HERE}/>"
        );
        let mut zones = if row == "empty" { empty } else { visible };
        let mut bindings = if linked { SIDE_TURNS.to_vec() } else { vec![] };
        let action = match row {
            "refused" => {
                zones += &(text_at(203, THERE, false) + &text_at(204, THERE, true));
                bindings.extend(other_turns);
                PICK_REGION.replace("</actions>", &refused)
            }
            "no setter" => "</actions>".to_owned(),
            _ => side_pick(),
        };
        let mut workbook = with_side(&workbook_with_click_panels(&zones, &bindings, &action));
        if row == "refused" {
            workbook = workbook.replacen(
                "<column caption='Region'",
                "<column datatype='boolean' name='[Region Gate]'><calculation class='tableau' \
                 formula='[Parameters].[Parameter 1] = &quot;Region&quot;'/></column>\
                 <column caption='Region'",
                1,
            );
        }
        if row == "no list" {
            workbook = workbook.replace(
                "name='[Parameter 3]' param-domain-type='list'",
                "name='[Parameter 3]' param-domain-type='any'",
            );
        }
        build_parameter_fixture(workbook)
    };
    let without_visibility_warnings = |mut app: AppInput| {
        let mut diagnostics = rfm_ir::Diagnostics::new();
        diagnostics.extend(
            app.diagnostics
                .into_vec()
                .into_iter()
                .filter(|d| d.code.as_str() != "ASM0206"),
        );
        app.diagnostics = diagnostics;
        for dashboard in &mut app.dashboards {
            dashboard
                .omissions
                .retain(|note| note.construct != Construct::ZoneVisibility);
        }
        serde_json::to_value(app).unwrap()
    };
    for row in ["no setter", "refused", "no list", "empty"] {
        let app = build(row, true);
        let notes = visibility_warnings(&app);
        if row == "empty" {
            assert!(notes.is_empty(), "{row}: {notes:?}");
        } else {
            assert_eq!(notes.len(), 2, "{row}: {notes:?}");
            for zone in [201, 202] {
                assert!(
                    notes
                        .iter()
                        .any(|note| note.contains(&format!("zone {zone}")))
                );
            }
        }
        if row == "refused" {
            let followed = followed_in(&app, "Overview");
            assert_eq!(
                followed.iter().map(|state| &state[0]).collect::<Vec<_>>(),
                [&json!(203), &json!(204)],
                "{row}"
            );
            assert!(app.actions.iter().any(|action| {
                matches!(action, AppAction::Parameter { parameter, .. } if parameter == "breakdown")
            }));
        }
        let actual = without_visibility_warnings(app);
        let expected = without_visibility_warnings(build(row, false));
        let differences: Vec<_> = actual
            .as_object()
            .unwrap()
            .keys()
            .chain(expected.as_object().unwrap().keys())
            .filter(|key| actual[*key] != expected[*key])
            .collect();
        assert!(differences.is_empty(), "{row}: {differences:?}");
    }
}

#[test]
fn a_parameter_that_only_zones_read_takes_the_later_key() {
    let early = "<column caption='Breakdown' datatype='boolean' name='[Early]' \
                 param-domain-type='any' role='dimension' type='nominal' value='true'>\
                 <calculation class='tableau' formula='true'/></column>";
    for planned in [true, false] {
        let mut zones = text_at(199, THERE, false) + &side_zones(HERE);
        if !planned {
            zones += &control(205, "Parameter 1", "");
        }
        let bindings = [
            (21, 199, "[Parameters].[Early]"),
            SIDE_TURNS[0],
            SIDE_TURNS[1],
        ];
        let workbook = with_side(&workbook_with_click_panels(&zones, &bindings, &side_pick()))
            .replace("caption='Side'", "caption='Breakdown'")
            .replacen("</datasource>", &format!("{early}</datasource>"), 1);
        let (prepared, capture) = prepare_twb(workbook);
        let args = prepared.inputs(Some(&capture));
        let app = if planned {
            rfm_assemble::build(&args.with_data(&data(&prepared)))
        } else {
            rfm_assemble::build(&args)
        };
        let keys: Vec<_> = app
            .inputs
            .iter()
            .map(|p| p.key.as_str())
            .filter(|key| key.starts_with("breakdown"))
            .collect();
        assert_eq!(keys, ["breakdown", "breakdown3"], "planned: {planned}");
        assert_eq!(followed_in(&app, "Overview").len(), 2, "planned: {planned}");
    }
}

#[test]
fn a_tooltip_shows_a_zone_parameter_from_the_input_or_its_saved_value() {
    use rfm_ir::app::MarkTextPart;

    for follows in [true, false] {
        let pick = if follows {
            side_pick()
        } else {
            "</actions>".to_owned()
        };
        let workbook = with_side(&workbook_with_click_panels(
            &side_zones(HERE),
            &SIDE_TURNS,
            &pick,
        ));
        let (before, tooltip) = workbook.split_once("<customized-tooltip>").unwrap();
        let tooltip = tooltip.replacen(
            "<formatted-text>",
            "<formatted-text><run>&lt;[Parameters].[Parameter 3]&gt;</run>",
            1,
        );
        let workbook = format!("{before}<customized-tooltip>{tooltip}");
        let app = build_parameter_fixture(workbook);
        let sheet = app
            .sheets
            .iter()
            .find(|s| s.name == "Monthly Sales")
            .unwrap();
        let tooltip = sheet.chart.as_ref().unwrap().layers[0]
            .tooltip_text
            .as_ref()
            .unwrap();
        let live = tooltip.iter().any(|part| {
            matches!(
                part, MarkTextPart::Parameter { input, .. } if input == "side"
            )
        });
        let saved = tooltip.iter().any(|part| {
            matches!(
                part, MarkTextPart::Text { text, .. } if text.contains("Left")
            )
        });
        assert_eq!((live, saved), (follows, !follows), "{tooltip:?}");
        assert!(tooltip.iter().all(|part| !matches!(
            part, MarkTextPart::Parameter { input, .. } if !app.inputs.iter().any(|p| p.key == *input)
        )));
    }
}

#[test]
fn parameters_that_only_zones_read_are_left_out_one_after_the_other() {
    // No click sets `Side`. One opens the panel of `Choice`, and nothing closes that.
    let zones = side_zones("x='0' y='12000' w='34000' h='88000'")
        + &text_at(203, "x='34000' y='12000' w='50000' h='88000'", true);
    let bindings = [SIDE_TURNS[0], SIDE_TURNS[1], (21, 203, HIDE)];
    let pick = PICK_REGION
        .replace("[Parameter 1]'", "[Show]'")
        .replace("Sales by Region", "Monthly Sales")
        .replace("none:Region", "none:Segment");
    let app = build_parameter_fixture(with_side(&workbook_with_click_panels(
        &zones, &bindings, &pick,
    )));
    assert!(followed_in(&app, "Overview").is_empty());
    let left = |key| !app.inputs.iter().any(|p| p.key == key);
    assert!(left("side") && left("choice"));
    assert_eq!(visibility_warnings(&app).len(), 3);
}

#[test]
fn a_panel_held_back_takes_its_unread_parameter_with_it() {
    let cover = "x='0' y='32000' w='34000' h='68000'";
    let close_at = "x='1000' y='33000' w='10000' h='10000'";
    let open = side_pick();
    let close = open
        .replace("caption='Pick'", "caption='Close'")
        .replace("Action2_Pick", "Action3_Close")
        .replace("Sales by Region", "Segment Summary")
        .replace("none:Region", "none:Segment");
    let actions = open.replace("</actions>", &close);
    let build = |obstructed| {
        let chart = sheet_zone(102, "Segment Summary", false, close_at);
        let obstruction = if obstructed {
            text_at(103, close_at, true)
        } else {
            String::new()
        };
        let zones = format!(
            "<zone id='101' type-v2='layout-flow' param='vert' hidden-by-user='true' {cover}>\
                 <zone-style><format attr='background-color' value='#f4f6f8'/></zone-style>\
                 {chart}{obstruction}</zone>"
        );
        build_parameter_fixture(with_side(&workbook_with_click_panels(
            &zones,
            &[(21, 101, "[federated.golden].[Right Side]")],
            &actions,
        )))
    };
    let open = build(false);
    assert!(
        !followed_in(&open, "Overview").is_empty(),
        "unobstructed control"
    );
    let held = build(true);
    assert!(!held.inputs.iter().any(|p| p.key == "side"));
    assert!(followed_in(&held, "Overview").is_empty());
    assert_eq!(visibility_warnings(&held).len(), 1);
    for (sheet, action) in [
        ("ws:Sales by Region", "Pick"),
        ("ws:Segment Summary", "Close"),
    ] {
        let omissions = actions_left_out(&held, sheet, action);
        assert_eq!(omissions.len(), 1, "{omissions:?}");
        assert!(omissions[0].contains("(parameterUnread)"), "{omissions:?}");
    }
}

#[test]
fn a_panel_with_a_way_out_is_not_held_back_with_a_parameter_that_is_left_out() {
    let test = SIDE_TURNS[1].2;
    // `Side` is an input also without its zones. Nothing closes what `Choice` opens.
    let zones = control(205, "Parameter 3", "hidden-by-user='true'")
        + &text_at(206, "x='0' y='12000' w='34000' h='88000'", true)
        + &sheet_zone(
            207,
            "Segment Summary",
            false,
            "x='1000' y='60000' w='10000' h='10000'",
        )
        + &text_at(208, "x='34000' y='12000' w='50000' h='88000'", true);
    let bindings = [(21, 206, test), (21, 207, test), (21, 208, HIDE)];
    let click = |name: &str, sheet: &str, parameter: &str, aggregation: &str| {
        let field = if sheet == "Sales by Region" {
            "none:Region"
        } else {
            "none:Segment"
        };
        side_pick()
            .replace("</actions>", "")
            .replace("caption='Pick'", &format!("caption='{name}'"))
            .replace("Action2_Pick", &format!("Action2_{name}"))
            .replace("Sales by Region", sheet)
            .replace("none:Region", field)
            .replace("[Parameter 3]'", &format!("[{parameter}]'"))
            .replace("'attr'", &format!("'{aggregation}'"))
    };
    let actions = [
        click("Open", "Sales by Region", "Parameter 3", "attr"),
        click("Close", "Segment Summary", "Parameter 3", "attr"),
        click("Choose", "Monthly Sales", "Show", "attr"),
        // The app refuses it, and with it the mark's other action, as long as it has the input.
        click("Refused", "Segment Summary", "Show", "median"),
        "</actions>".to_owned(),
    ];
    let app = build_parameter_fixture(with_side(&workbook_with_click_panels(
        &zones,
        &bindings,
        &actions.concat(),
    )));
    let followed = followed_in(&app, "Overview");
    let zones: Vec<_> = followed.iter().map(|state| &state[0]).collect();
    assert_eq!(zones, [&json!(206), &json!(207)]);
    assert!(!app.inputs.iter().any(|p| p.key == "choice"));
}

/// As above, but the other parameter goes in the first round, while a panel is open that only its
/// refused action keeps from closing: the panel is asked after the parameter is gone, not before.
#[test]
fn a_parameter_is_left_out_before_the_panel_its_refused_action_stops_is_held_back() {
    let test = SIDE_TURNS[1].2;
    let zones = text_at(206, "x='0' y='12000' w='34000' h='88000'", true)
        + &sheet_zone(
            207,
            "Segment Summary",
            false,
            "x='1000' y='60000' w='10000' h='10000'",
        )
        + &text_at(208, "x='34000' y='12000' w='50000' h='88000'", true);
    let bindings = [(21, 206, test), (21, 207, test), (21, 208, HIDE)];
    let open = side_pick().replace("</actions>", "");
    let close = open
        .replace("caption='Pick'", "caption='Close'")
        .replace("Action2_Pick", "Action3_Close")
        .replace("Sales by Region", "Segment Summary")
        .replace("none:Region", "none:Segment");
    let refused = close
        .replace("caption='Close'", "caption='Refused'")
        .replace("Action3_Close", "Action4_Refused")
        .replace("[Parameter 3]'", "[Show]'")
        .replace("'attr'", "'median'");
    let app = build_parameter_fixture(with_side(&workbook_with_click_panels(
        &zones,
        &bindings,
        &(open + &close + &refused + "</actions>"),
    )));
    let followed = followed_in(&app, "Overview");
    let zones: Vec<_> = followed.iter().map(|state| &state[0]).collect();
    assert_eq!(zones, [&json!(206), &json!(207)]);
    assert!(!app.inputs.iter().any(|p| p.key == "choice"));
}

#[test]
fn one_page_is_enough_for_a_parameter_that_only_zones_read() {
    let zones = side_zones(HERE);
    let bindings = [
        SIDE_TURNS[0],
        SIDE_TURNS[1],
        (22, 201, SIDE_TURNS[0].2),
        (22, 202, SIDE_TURNS[1].2),
    ];
    let workbook = with_side(&workbook_with_click_panels(&zones, &bindings, &side_pick()));
    let (before, details) = workbook.split_once("<dashboard name='Details'>").unwrap();
    let details = details.replacen("</zones>", &format!("{zones}</zones>"), 1);
    let app = build_parameter_fixture(format!("{before}<dashboard name='Details'>{details}"));
    assert_eq!(followed_in(&app, "Overview").len(), 2);
    assert!(followed_in(&app, "Details").is_empty());
    assert_eq!(app.inputs.iter().filter(|p| p.key == "side").count(), 1);
    let warnings = visibility_warnings(&app);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings.iter().all(|warning| warning.contains("Details")),
        "{warnings:?}"
    );
}

/// `Choice` can never be followed: its zone is saved open and its saved value closes it. Its action
/// still counts against the chart while it is tried, though the finished app refuses nothing.
#[test]
fn a_refused_action_on_a_parameter_that_no_page_can_follow_keeps_the_other_out_too() {
    let zones = side_zones(HERE) + &text_at(203, "x='73000' y='0' w='24000' h='10000'", false);
    let bindings = [SIDE_TURNS[0], SIDE_TURNS[1], (21, 203, HIDE)];
    let refused = PICK_REGION
        .replace("caption='Pick'", "caption='Pick Show'")
        .replace("Action2_Pick", "Action3_Pick_Show")
        .replace("[Parameter 1]'", "[Show]'")
        .replace("type='attr'", "type='median'");
    let other = PICK_REGION
        .replace("caption='Pick'", "caption='Other'")
        .replace("Action2_Pick", "Action4_Other")
        .replace("Sales by Region", "Monthly Sales")
        .replace("none:Region", "none:Segment")
        .replace("[Parameter 1]'", "[Show]'");
    for (last, followed) in [(refused.as_str(), 0), ("</actions>", 2)] {
        let actions = side_pick()
            .replace("</actions>", &other)
            .replace("</actions>", last);
        let app = build_parameter_fixture(with_side(&workbook_with_click_panels(
            &zones, &bindings, &actions,
        )));
        assert_eq!(followed_in(&app, "Overview").len(), followed);
        assert!(!app.inputs.iter().any(|p| p.key == "choice"));
        let refusals = |action: &&AppAction| matches!(action, AppAction::Refused { .. });
        assert_eq!(app.actions.iter().filter(refusals).count(), 0);
    }
}
#[test]
fn parameters_that_only_zones_read_are_inputs_in_the_order_of_their_pages() {
    let choice = text_at(203, HERE, false) + &text_at(204, HERE, true);
    let bindings = [
        (21, 203, CHOICE),
        (21, 204, HIDE),
        (22, 201, SIDE_TURNS[0].2),
        (22, 202, SIDE_TURNS[1].2),
    ];
    let first = PICK_REGION
        .replace("[Parameter 1]'", "[Show]'")
        .replace("</actions>", "");
    let second = side_pick()
        .replace("Action2_Pick", "Action3_Pick")
        .replace("'Overview'", "'Details'")
        .replace("Sales by Region", "Segment Summary")
        .replace("none:Region", "none:Segment");
    let workbook = with_side(&workbook_with_click_panels(
        &choice,
        &bindings,
        &(first + &second),
    ));
    let (before, details) = workbook.split_once("<dashboard name='Details'>").unwrap();
    let details = details.replacen("</zones>", &format!("{}</zones>", side_zones(HERE)), 1);
    let app = build_parameter_fixture(format!("{before}<dashboard name='Details'>{details}"));
    assert_eq!(followed_in(&app, "Overview").len(), 2);
    assert_eq!(followed_in(&app, "Details").len(), 2);
    let keys: Vec<_> = app.inputs.iter().map(|p| p.key.as_str()).collect();
    assert!(keys.ends_with(&["choice", "side"]), "{keys:?}");
}

#[test]
fn a_parameter_that_drives_a_zone_itself_is_an_input_too() {
    let zone = text_at(201, "x='73000' y='0' w='24000' h='10000'", false);
    let pick = PICK_REGION.replace("[Parameter 1]'", "[Show]'");
    let workbook = workbook_with_click_panels(&zone, &[(21, 201, CHOICE)], &pick);
    let (prepared, capture) = prepare_twb(workbook);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let shown = json!([{"kind": "boolean", "value": true}]);
    assert_eq!(followed_in(&input, "Overview"), [json!([201, shown, true])]);
    assert_eq!(input.inputs.last().map(|p| p.key.as_str()), Some("choice"));
    assert_eq!(visibility_warnings(&input), [""; 0]);
}

#[test]
fn of_two_parameters_that_only_zones_read_each_is_an_input_only_where_it_is_followed() {
    let zones = side_zones(HERE) + &text_at(203, "x='73000' y='0' w='24000' h='10000'", false);
    let bindings = [SIDE_TURNS[0], SIDE_TURNS[1], (21, 203, CHOICE)];
    let show = PICK_REGION
        .replace("caption='Pick'", "caption='Pick Show'")
        .replace("Action2_Pick", "Action3_Pick_Show")
        .replace("[Parameter 1]'", "[Show]'");
    let both = side_pick().replace("</actions>", &show);
    for (row, actions, inputs, zone_ids) in [
        (
            "both are set",
            both.as_str(),
            vec!["side", "choice"],
            vec![201, 202, 203],
        ),
        (
            "the first is set",
            &side_pick(),
            vec!["side"],
            vec![201, 202],
        ),
        ("the second is set", &show, vec!["choice"], vec![203]),
        ("neither is set", "</actions>", vec![], vec![]),
    ] {
        let app = build_parameter_fixture(with_side(&workbook_with_click_panels(
            &zones, &bindings, actions,
        )));
        let keys = app.inputs.iter().map(|p| p.key.as_str());
        let keys: Vec<_> = keys
            .filter(|key| ["side", "choice"].contains(key))
            .collect();
        assert_eq!(keys, inputs, "{row}");
        let followed: Vec<_> = followed_in(&app, "Overview")
            .iter()
            .map(|state| state[0].as_u64().unwrap())
            .collect();
        assert_eq!(followed, zone_ids, "{row}");
        assert_eq!(visibility_warnings(&app).len(), 3 - zone_ids.len(), "{row}");
    }
}

/// An action that the app cannot answer counts against its chart while its parameter is tried as an
/// input, so a click there sets neither parameter. Without zones that parameter is never an input:
/// its action is only left out, and the other parameter is followed.
#[test]
fn a_refused_action_on_a_parameter_that_only_zones_read_keeps_the_other_of_its_chart_out() {
    let zones = side_zones(HERE) + &text_at(203, "x='73000' y='0' w='24000' h='10000'", false);
    let bindings = [SIDE_TURNS[0], SIDE_TURNS[1], (21, 203, CHOICE)];
    let show = PICK_REGION
        .replace("caption='Pick'", "caption='Pick Show'")
        .replace("Action2_Pick", "Action3_Pick_Show")
        .replace("[Parameter 1]'", "[Show]'")
        .replace("type='attr'", "type='median'");
    let actions = side_pick().replace("</actions>", &show);
    for (bindings, followed, warnings) in [(&bindings[..], 0, 3), (&bindings[..2], 2, 0)] {
        let app = build_parameter_fixture(with_side(&workbook_with_click_panels(
            &zones, bindings, &actions,
        )));
        assert_eq!(followed_in(&app, "Overview").len(), followed);
        assert_eq!(visibility_warnings(&app).len(), warnings);
        let left_out = |action| actions_left_out(&app, "ws:Sales by Region", action);
        assert!(left_out("Pick Show")[0].contains("(parameterUnread)"));
        assert_eq!(left_out("Pick").is_empty(), followed > 0);
    }
}

/// The workbook with the golden filter action on the segment, which no mark of its chart carries.
fn filter_on_the_segment(workbook: &str) -> String {
    workbook
        .replace(
            "<command command='tsc:tsl-filter'>",
            "<link caption='' expression='tsl:Totals?%5Bfederated.golden%5D.%5BSegment%5D\
             ~s0=&lt;[federated.golden].[none:Segment:nk]~na&gt;'/><command command='tsc:tsl-filter'>",
        )
        .replace("<param name='special-fields' value='all' />", "")
}

fn check_filter_beside_parameter(pick: bool, missing: bool) {
    let mut workbook = turns_by_click_workbook(if pick { PICK_REGION } else { "</actions>" });
    if missing {
        workbook = filter_on_the_segment(&workbook);
    }
    let (prepared, capture) = prepare_twb(workbook);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let expected_omission = pick && missing;
    let wired = input.actions.iter().any(|action| {
        matches!(action, AppAction::Filter { caption, sources, .. }
            if caption == "Filter Totals by Region" && sources.iter().any(|s| s.sheet == sheet.id))
    });
    assert_eq!(wired, !expected_omission);
    assert_eq!(
        sheet.omissions.iter().any(|o| {
            o.detail.contains("Filter Totals by Region")
                && o.detail.contains("selectionFieldAbsent")
        }),
        expected_omission
    );
    if pick {
        assert!(input.actions.iter().any(|action| {
            matches!(action, AppAction::Parameter { parameter, sources, .. }
                if parameter == "breakdown" && sources.iter().any(|s| s.sheet == sheet.id))
        }));
        assert_eq!(followed_in(&input, "Overview").len(), 2);
        assert!(visibility_warnings(&input).is_empty());
    }
}

#[test]
fn a_filter_no_mark_can_read_stays_beside_a_refused_parameter_action() {
    let median = PICK_REGION.replace("'attr'", "'median'");
    let differently = PICK_REGION.replace(
        "</actions>",
        &PICK_REGION
            .replace("Action2", "Action3")
            .replace("'attr'", "'max'"),
    );
    for actions in [median, differently] {
        let workbook = filter_on_the_segment(&turns_by_click_workbook(&actions));
        let (prepared, capture) = prepare_twb(workbook);
        let data = data(&prepared);
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        assert!(
            input
                .actions
                .iter()
                .any(|action| matches!(action, AppAction::Filter { .. })),
            "{:?}",
            input.actions
        );
        let refused = |action: &AppAction| matches!(action, AppAction::Refused { .. });
        assert!(input.actions.iter().any(refused), "{:?}", input.actions);
    }
}

#[test]
fn a_filter_is_left_out_only_on_the_chart_whose_marks_cannot_answer_it() {
    // Without a worksheet, every chart of the dashboard is a source; only one sets the parameter.
    let one = "<source dashboard='Overview' type='sheet' worksheet='Sales by Region' />";
    let workbook = turns_by_click_workbook(PICK_REGION);
    assert!(workbook.contains(one));
    let all = workbook.replace(one, "<source dashboard='Overview' type='sheet' />");
    let (prepared, capture) = prepare_twb(filter_on_the_segment(&all));
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let sources = input.actions.iter().find_map(|action| match action {
        AppAction::Filter { sources, .. } => Some(sources),
        _ => None,
    });
    let sources: Vec<&str> = sources.unwrap().iter().map(|s| s.sheet.as_str()).collect();
    // `Totals` carries no segment either, and its click sets nothing.
    assert_eq!(sources, ["ws:Monthly Sales", "ws:Totals"]);
    let left_out = actions_left_out(&input, "ws:Sales by Region", "Filter Totals by Region");
    let [left_out] = left_out.as_slice() else {
        panic!("{left_out:?}")
    };
    assert!(
        left_out.contains("is left out on this worksheet (selectionFieldAbsent)"),
        "{left_out}"
    );
}

#[test]
fn a_filter_no_mark_can_read_is_left_out_beside_a_parameter_action() {
    check_filter_beside_parameter(true, true);
}

#[test]
fn a_filter_no_mark_can_read_stays_without_a_parameter_action() {
    check_filter_beside_parameter(false, true);
}

#[test]
fn a_filter_the_marks_can_read_stays_beside_a_parameter_action() {
    check_filter_beside_parameter(true, false);
}

#[test]
fn new_charts_and_states_come_in_the_order_of_their_zones() {
    let zones = sheet_zone(101, "Totals / 100%", true, HERE)
        + &sheet_zone(102, "Sales by Region", false, HERE)
        + &sheet_zone(103, "Monthly Sales", false, HERE)
        + &control(120, "Tab", "");
    let calc = |n: u8| format!("[federated.golden].[Tab {n}]");
    let (one, two, three) = (calc(1), calc(2), calc(3));
    let input = visibility_fixture(&zones, &[(1, 101, &one), (1, 102, &two), (1, 103, &three)]);
    let at = |name: &str| input.sheets.iter().position(|s| s.name == name).unwrap();
    assert!(at("Totals / 100%") < at("Sales by Region"));
    assert!(at("Sales by Region") < at("Monthly Sales"));
    let page = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
    let values: Vec<_> = page
        .toggles
        .iter()
        .map(|t| t.follows.as_ref().unwrap().values[0].clone())
        .collect();
    assert_eq!(
        json!(values),
        json!([{"kind": "integer", "value": 1}, {"kind": "integer", "value": 2}, {"kind": "integer", "value": 3}])
    );
}

fn contained_turns(extra: &[(u8, u16, &str)]) -> AppInput {
    let container = |id: u8, hidden: &str, zones: &str| {
        format!(
            "<zone id='{id}' type-v2='layout-flow' param='vert' {hidden} x='0' y='0' w='40000' h='40000'>\
             {zones}</zone>"
        )
    };
    let open = "<zone id='104' name='Totals / 100%' x='0' y='0' w='40000' h='20000'/>\
        <zone id='105' name='Sales by Region' hidden-by-user='true' x='0' y='20000' w='40000' h='20000'/>";
    let closed = "<zone id='106' name='Segment Summary' hidden-by-user='true' x='0' y='0' w='40000' h='40000'/>";
    let zones = container(101, "", open)
        + &container(102, "hidden-by-user='true'", closed)
        + TURNS.lines().last().unwrap();
    let bindings = [&[(1, 101, CHOICE), (1, 102, HIDE)][..], extra].concat();
    visibility_fixture(&zones, &bindings)
}

#[test]
fn a_zone_hidden_inside_one_that_follows_a_parameter_stays_hidden() {
    let input = contained_turns(&[]);
    assert_eq!(visibility_warnings(&input), [""; 0]);
    assert!(has_sheet(&input, "Segment Summary"));
    assert!(!has_sheet(&input, "Sales by Region"));
}

#[test]
fn a_second_driver_on_the_path_prevents_turns() {
    let input = contained_turns(&[(1, 104, "[federated.golden].[Region Gate]")]);
    assert!(input.inputs.iter().any(|p| p.key == "choice"));
    assert!(
        followed(&input).is_empty(),
        "another driver below a followed zone"
    );
    assert!(!visibility_warnings(&input).is_empty());
}

#[test]
fn a_show_hide_button_on_the_path_prevents_turns() {
    let button = "<zone id='104' type-v2='dashboard-object' x='55000' y='10000' w='20000' h='10000'>
      <button action='' active-visual-state-index='0' button-type='text'>
        <toggle-action>tabdoc:toggle-button-click-action zone-id=&quot;104&quot; zone-ids=[101]</toggle-action>
        <button-visual-state><caption>Hide</caption></button-visual-state>
        <button-visual-state><caption>Show</caption></button-visual-state>
      </button>
    </zone>";
    let input = visibility_fixture(
        &format!("{TURNS}{button}"),
        &[(1, 101, CHOICE), (1, 102, HIDE)],
    );
    assert!(input.inputs.iter().any(|p| p.key == "choice"));
    assert!(
        followed(&input).is_empty(),
        "a button toggles a followed zone"
    );
    assert!(!visibility_warnings(&input).is_empty());
}

#[test]
fn a_show_hide_button_targeting_a_child_of_a_parameter_driven_zone_prevents_turns() {
    let zones = |button: &str| {
        format!(
            "<zone id='101' type-v2='layout-flow' param='vert' x='0' y='0' w='40000' h='40000'>\
             <zone id='104' name='Totals / 100%' x='0' y='0' w='40000' h='40000'/></zone>\
             <zone id='102' name='Sales by Region' hidden-by-user='true' x='0' y='0' w='40000' h='40000'/>\
             {}{button}",
            TURNS.lines().last().unwrap()
        )
    };
    let button = "<zone id='105' type-v2='dashboard-object' x='55000' y='10000' w='20000' h='10000'>
      <button action='' active-visual-state-index='0' button-type='text'>
        <toggle-action>tabdoc:toggle-button-click-action zone-id=&quot;105&quot; zone-ids=[104]</toggle-action>
        <button-visual-state><caption>Hide</caption></button-visual-state>
        <button-visual-state><caption>Show</caption></button-visual-state>
      </button>
    </zone>";
    let bindings = [(1, 101, CHOICE), (1, 102, HIDE)];
    let input = visibility_fixture(&zones(""), &bindings);
    assert!(has_sheet(&input, "Sales by Region"));
    let input = visibility_fixture(&zones(button), &bindings);
    assert!(!has_sheet(&input, "Sales by Region"));
    assert!(!visibility_warnings(&input).is_empty());
}

/// A show/hide button for `target`.
fn show_hide_button(id: u16, hidden: &str, y: u32, target: u16) -> String {
    format!(
        "<zone id='{id}' type-v2='dashboard-object' {hidden} x='55000' y='{y}' w='20000' h='10000'>
           <button action='' active-visual-state-index='0' button-type='text'>
             <toggle-action>tabdoc:toggle-button-click-action zone-id=&quot;{id}&quot; zone-ids=[{target}]</toggle-action>
             <button-visual-state><caption>Hide</caption></button-visual-state>
             <button-visual-state><caption>Show</caption></button-visual-state>
           </button>
         </zone>"
    )
}

/// The page's tiled root, with nothing in it: the first zone of a page never floats.
const ROOT: &str = "<zone id='100' type-v2='layout-basic' x='0' y='0' w='100000' h='100000'/>";

/// The state of a page's one show/hide button, and the numbers of the zones that it shows.
fn one_button<'a>(
    input: &'a AppInput,
    page: &str,
) -> (&'a DashboardModule, &'a ToggleState, Vec<i64>) {
    let page = input.dashboards.iter().find(|d| d.name == page).unwrap();
    let [state] = page.toggles.as_slice() else {
        panic!("one state: {:?}", page.toggles)
    };
    let shown = |z: &&rfm_ir::app::ZoneModule| z.shown_by.as_ref() == Some(&state.name);
    let zones = page.zones.iter().filter(shown).filter_map(|z| z.zone_id);
    (page, state, zones.collect())
}

#[test]
fn a_button_opens_a_chart_that_no_other_place_shows() {
    let chart = sheet_zone(101, "Sales by Region", false, HERE);
    let button = show_hide_button(301, "", 20000, 101);
    let input = visibility_fixture(&format!("{ROOT}{chart}{button}"), &[]);
    assert!(has_sheet(&input, "Sales by Region"));
    let (page, state, shown) = one_button(&input, "D1");
    assert!(state.button.is_some() && state.follows.is_none() && !state.initially_shown);
    assert_eq!(shown, [101]);
    let zone = |id| page.zones.iter().find(|z| z.zone_id == Some(id)).unwrap();
    let ZoneRender::Sheet { sheet, .. } = &zone(101).content else {
        panic!("{:?}", zone(101).content)
    };
    assert_eq!(sheet.as_str(), "ws:Sales by Region");
    let ZoneRender::ShowHideButton {
        toggle,
        when_shown,
        when_hidden,
    } = &zone(301).content
    else {
        panic!("{:?}", zone(301).content)
    };
    let caption = |face: &ButtonFace| face.caption.as_ref().unwrap().text.clone();
    assert_eq!(*toggle, state.name);
    assert_eq!(
        [caption(when_hidden), caption(when_shown)],
        ["Hide", "Show"]
    );
}

#[test]
fn a_button_over_a_container_brings_its_chart_and_its_text() {
    let chart = sheet_zone(
        101,
        "Sales by Region",
        false,
        "x='0' y='0' w='40000' h='20000'",
    );
    let panel = format!(
        "<zone id='102' type-v2='layout-flow' param='vert' hidden-by-user='true' {HERE}>{chart}\
         <zone id='103' type-v2='text' hidden-by-user='true' x='0' y='20000' w='40000' h='20000'>\
         <formatted-text><run>Notes</run></formatted-text></zone>\
         <zone-style><format attr='background-color' value='#f4f6f8'/></zone-style></zone>"
    );
    let button = show_hide_button(301, "", 20000, 102);
    let input = visibility_fixture(&format!("{ROOT}{panel}{button}"), &[]);
    for page in ["D1", "D2"] {
        assert_eq!(one_button(&input, page).2, [102, 101, 103], "{page}");
    }
    assert!(has_sheet(&input, "Sales by Region"));
}

#[test]
fn a_button_opens_a_panel_whose_chart_is_refused() {
    let zones = sheet_zone(101, "Segment Shapes", false, HERE)
        + &show_hide_button(301, "", 20000, 101)
        + "</zones>";
    let own_tab = "<window class='worksheet' name='Segment Shapes'>";
    let workbook = String::from_utf8(read("golden-orders.twb")).unwrap();
    assert!(workbook.contains(own_tab));
    let workbook = workbook
        .replace(own_tab, &own_tab.replace(" name", " hidden='true' name"))
        .replacen("</zones>", &zones, 1);
    for refused in [false, true] {
        let (mut prepared, capture) = prepare_twb(workbook.clone());
        let mut data = data(&prepared);
        if refused {
            leave_segment_shapes_as_placeholder(&mut prepared, &mut data);
        }
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        assert_eq!(one_button(&input, "Overview").2, [101], "{refused}");
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Segment Shapes")
            .unwrap();
        assert_eq!(!sheet.blockers.is_empty(), refused, "{:?}", sheet.blockers);
        let query = input.queries.iter().find(|q| q.sheet == sheet.id).unwrap();
        assert_eq!(query.dax.is_none(), refused);
    }
}

/// The chart stands open and only the button opens its legend. The chart's module is made before
/// the page's buttons are read, and the legend needs its colours in a module of their own.
#[test]
fn a_legend_behind_a_button_shares_the_colours_of_an_open_chart() {
    use rfm_ir::visual::{ColorScheme, MemberAssignment};

    let open = "<zone h='30000' id='12' name='Monthly Sales' param='[federated.golden].[none:Segment:nk]' type-v2='color' w='16000' x='84000' y='12000' />";
    let own_tab = "<window class='worksheet' name='Monthly Sales'>";
    let workbook = String::from_utf8(read("golden-orders.twb")).unwrap();
    assert!(workbook.contains(open) && workbook.contains(own_tab));
    let closed = "<zone id='101' name='Monthly Sales' param='[federated.golden].[none:Segment:nk]' \
                  type-v2='color' hidden-by-user='true'";
    let button = show_hide_button(301, "", 20000, 101);
    let workbook = workbook
        .replace(open, "")
        .replace(own_tab, &own_tab.replace(" name", " hidden='true' name"))
        .replacen("</zones>", &format!("{closed} {HERE}/>{button}</zones>"), 1);
    for assigned in [true, false] {
        let (mut prepared, capture) = prepare_twb(workbook.clone());
        if assigned {
            let mut plans = prepared.visual.worksheets.iter_mut();
            let plan = plans.find(|w| w.name == "Monthly Sales").unwrap();
            plan.layers[0].color.as_mut().unwrap().scheme = Some(ColorScheme::Categorical {
                palette: None,
                assignments: vec![MemberAssignment {
                    member: "\"Consumer\"".to_owned(),
                    value: "#123456".to_owned(),
                }],
            });
        }
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let (page, _, shown) = one_button(&input, "Overview");
        assert_eq!(shown, [101], "{assigned}");
        let legend = page.zones.iter().find(|z| z.zone_id == Some(101)).unwrap();
        let ZoneRender::Legend { scale, .. } = &legend.content else {
            panic!("{assigned}: {:?}", legend.content)
        };
        let scale = input.scales.iter().find(|s| s.name == *scale).unwrap();
        let sheet = input.sheets.iter().find(|s| s.id == scale.sheet).unwrap();
        assert_eq!(sheet.name, "Monthly Sales");
        assert_ne!(scale.file, sheet.file, "{assigned}");
    }
}

#[test]
fn a_chart_behind_two_buttons_on_two_pages_has_one_module() {
    let chart = sheet_zone(101, "Sales by Region", false, HERE);
    let button = show_hide_button(301, "", 20000, 101);
    let input = visibility_fixture(&format!("{ROOT}{chart}{button}"), &[]);
    let modules = input.sheets.iter().filter(|s| s.name == "Sales by Region");
    assert_eq!(modules.count(), 1);
    let (_, first, on_first) = one_button(&input, "D1");
    let (_, second, on_second) = one_button(&input, "D2");
    assert_eq!((on_first, on_second), (vec![101], vec![101]));
    assert_ne!(first.button, second.button);
}

#[test]
fn a_button_over_a_tiled_chart_stays_a_placeholder() {
    // Without the root, the chart is the page's first zone and so its tiled root.
    let chart = sheet_zone(101, "Sales by Region", false, HERE);
    let button = show_hide_button(301, "", 20000, 101);
    let input = visibility_fixture(&format!("{chart}{button}"), &[]);
    assert!(!has_sheet(&input, "Sales by Region"));
    assert!(input.dashboards.iter().all(|d| d.toggles.is_empty()));
    let said = |d: &&rfm_ir::Diagnostic| {
        d.code.as_str() == "ASM0201" && d.message.contains("it shows and hides a tiled zone")
    };
    assert_eq!(input.diagnostics.iter().filter(said).count(), 2);
}

#[test]
fn a_button_the_app_does_not_draw_brings_no_chart() {
    let chart = sheet_zone(101, "Sales by Region", false, HERE);
    let button = show_hide_button(301, "", 20000, 101);
    let open = "<zone id='102' type-v2='text' x='0' y='60000' w='40000' h='20000'>\
                <formatted-text><run>Open</run></formatted-text></zone>";
    let third = "<button-visual-state><caption>More</caption></button-visual-state></button>";
    for (why, zones) in [
        (
            "a second button opens the chart as well",
            format!("{button}{}", show_hide_button(302, "", 40000, 101)),
        ),
        (
            "the button is hidden",
            show_hide_button(301, "hidden-by-user='true'", 20000, 101),
        ),
        (
            "the zones it toggles open in two states",
            format!("{open}{}", button.replace("[101]", "[101,102]")),
        ),
        (
            "the button has three faces",
            button.replace("</button>", third),
        ),
    ] {
        let input = visibility_fixture(&format!("{ROOT}{chart}{zones}"), &[]);
        assert!(!has_sheet(&input, "Sales by Region"), "{why}");
        for page in ["D1", "D2"] {
            let page = input.dashboards.iter().find(|d| d.name == page).unwrap();
            assert!(page.toggles.is_empty(), "{why}");
        }
    }
}

#[test]
fn show_hide_buttons_that_take_turns_keep_the_states_that_show_them() {
    let text = |id: u16, y: u32| {
        format!(
            "<zone id='{id}' type-v2='text' x='0' y='{y}' w='20000' h='10000'>\
             <formatted-text><run>T</run></formatted-text></zone>"
        )
    };
    let zones = show_hide_button(301, "", 20000, 201)
        + &show_hide_button(302, "hidden-by-user='true'", 20000, 202)
        + &text(201, 20000)
        + &text(202, 40000)
        + TURNS.lines().last().unwrap();
    let input = visibility_fixture(&zones, &[(1, 301, CHOICE), (1, 302, HIDE)]);
    let page = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
    let used: std::collections::BTreeSet<_> = page
        .zones
        .iter()
        .filter_map(|z| z.shown_by.clone())
        .collect();
    let declared: std::collections::BTreeSet<_> = page
        .toggles
        .iter()
        .filter(|t| t.button.is_none() || used.contains(&t.name))
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(declared, used);
    assert!(!used.is_empty());
}

#[test]
fn a_parameter_action_sets_turns_only_on_its_sources_page() {
    let workbook = String::from_utf8(read("golden-orders.twb")).unwrap();
    let workbook = workbook.replace(
        "<column caption='Region'",
        "<column datatype='boolean' name='[Region Gate]'><calculation class='tableau' \
         formula='[Parameters].[Parameter 1] = &quot;Region&quot;'/></column>\
         <column datatype='boolean' name='[Segment Gate]'><calculation class='tableau' \
         formula='[Parameters].[Parameter 1] = &quot;Segment&quot;'/></column>\
         <column caption='Region'",
    );
    let workbook = workbook.replacen(
        "</zones>",
        "<zone id='101' type-v2='text' x='0' y='0' w='40000' h='40000'>\
         <formatted-text><run>Region</run></formatted-text></zone>\
         <zone id='102' type-v2='text' hidden-by-user='true' x='0' y='0' w='40000' h='40000'>\
         <formatted-text><run>Segment</run></formatted-text></zone></zones>",
        1,
    );
    let graph = visibility_graph(&[
        (21, 101, "[federated.golden].[Region Gate]"),
        (21, 102, "[federated.golden].[Segment Gate]"),
    ]);
    let workbook = workbook.replace("</dashboards>", &format!("</dashboards>{graph}"));
    for (page, source, field, count) in [
        ("Overview", "Sales by Region", "Region", 2),
        ("Details", "Segment Summary", "Segment", 0),
    ] {
        let action = format!(
            "<edit-parameter-action caption='Pick Breakdown' name='[Action2_Pick]'>\
             <activation type='on-select'/><source dashboard='{page}' type='sheet' worksheet='{source}'/>\
             <params><param name='source-field' value='[federated.golden].[none:{field}:nk]'/>\
             <param name='target-parameter' value='[Parameters].[Parameter 1]'/></params>\
             <agg-type type='attr'/></edit-parameter-action></actions>"
        );
        let (prepared, capture) = prepare_twb(workbook.replacen("</actions>", &action, 1));
        let data = data(&prepared);
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        assert!(input.inputs.iter().any(|p| p.key == "breakdown"));
        let source_id = format!("ws:{source}");
        assert!(
            input.actions.iter().any(|a| matches!(a,
                rfm_ir::app::AppAction::Parameter { sources, .. }
                    if sources.iter().any(|s| s.sheet.as_str() == source_id)
            )),
            "{page}: the app wires the action"
        );
        assert_eq!(followed_in(&input, "Overview").len(), count, "{page}");
    }
}

#[test]
fn zone_visibility_orders_hidden_zones_first_then_zone_numbers_not_labels() {
    let input = visibility_fixture(
        "<zone id='10' type-v2='text' x='0' y='0' w='20000' h='20000'>\
         <formatted-text><run>Ten</run></formatted-text></zone>\
         <zone id='2' type-v2='text' x='20000' y='0' w='20000' h='20000'>\
         <formatted-text><run>Two</run></formatted-text></zone>\
         <zone id='30' type-v2='text' hidden-by-user='true' x='40000' y='0' w='20000' h='20000'>\
         <formatted-text><run>Thirty</run></formatted-text></zone>",
        &[(1, 10, CHOICE), (1, 2, CHOICE), (1, 30, CHOICE)],
    );
    let msg = format!(
        "{PREFIX}; zone 30 is never shown there; zone 2 is always shown and may cover what Tableau would show in its place; \
         zone 10 is always shown and may cover what Tableau would show in its place"
    );
    assert_eq!(visibility_warnings(&input), [msg.as_str()]);
}

#[test]
fn zone_visibility_hidden_stays_hidden_without_a_control_and_decodes_sheet_name() {
    let input = visibility_fixture(VISIBILITY_ZONES, &[(1, 101, CHOICE)]);
    let msg = format!("{PREFIX}; zone 101 (`Totals / 100%`) is never shown there");
    assert_eq!(visibility_warnings(&input), [msg.as_str()]);
    let dashboard = input.dashboards.iter().find(|d| d.name == "D1").unwrap();
    let mut warnings = input.diagnostics.iter();
    let warning = warnings.find(|d| d.code.as_str() == "ASM0206").unwrap();
    assert_eq!(warning.severity, rfm_ir::Severity::Warning);
    assert_eq!(warning.support, Some(rfm_ir::SupportLevel::Unsupported));
    assert_eq!(warning.node.as_ref(), Some(&dashboard.id));
    let dashboard = serde_json::to_value(dashboard).unwrap();
    assert_eq!(
        dashboard["omissions"],
        json!([{"construct": "zoneVisibility", "detail": msg}])
    );
    assert!(input.inputs.is_empty());
}

#[test]
fn zone_visibility_shown_stays_shown_but_its_hidden_sheet_does_not() {
    let input = visibility_fixture(VISIBILITY_ZONES, &[(1, 103, CHOICE)]);
    let msg = format!(
        "{PREFIX}; zone 103 (`Monthly Sales`) is always shown and may cover what Tableau would show in its place"
    );
    assert_eq!(visibility_warnings(&input), [msg.as_str()]);
}

#[test]
fn zone_visibility_groups_by_field_and_dashboard_including_nested_zones() {
    let input = visibility_fixture(
        VISIBILITY_ZONES,
        &[
            (1, 101, CHOICE),
            (1, 102, CHOICE),
            (1, 103, CHOICE),
            (1, 104, CALC_CHOICE),
            (1, 105, CHOICE),
            (2, 101, CHOICE),
        ],
    );
    let messages = visibility_warnings(&input);
    assert_eq!(messages.len(), 3, "{messages:?}");
    let mixed = messages
        .iter()
        .find(|m| m.contains("zone 101") && m.contains("`D1`"))
        .unwrap();
    for part in [
        "zone 101 (`Totals / 100%`) is never shown there",
        "zone 102 (`Totals / 100%`) is never shown there",
        "zone 103 (`Monthly Sales`) is always shown",
        "zone 105 (`Monthly Sales`) is always shown",
    ] {
        assert!(mixed.contains(part), "{mixed}");
    }
    assert!(messages.contains(
        &format!("{PREFIX}; zone 104 (`Sales by Region`) is never shown there").as_str()
    ));
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`D2`") && m.contains("zone 101"))
    );
    // Each condition is an omission of its own on its dashboard, with the warning's words.
    let omissions = |name: &str| -> Vec<&str> {
        let dashboard = input.dashboards.iter().find(|d| d.name == name).unwrap();
        let details = dashboard.omissions.iter().map(|o| o.detail.as_str());
        details.collect()
    };
    let (first, second) = (omissions("D1"), omissions("D2"));
    assert_eq!((first.len(), second.len()), (2, 1));
    let (mut omitted, mut warned) = ([first, second].concat(), messages.clone());
    omitted.sort_unstable();
    warned.sort_unstable();
    assert_eq!(omitted, warned);
}

#[test]
fn zone_visibility_names_a_calculation_that_reads_the_parameter_through_another() {
    let input = visibility_fixture(
        VISIBILITY_ZONES,
        &[(1, 101, "[federated.golden].[Through]")],
    );
    assert_eq!(
        visibility_warnings(&input),
        [
            "Tableau shows or hides zones of `D1` by `Through`, which the app does not follow; \
          zone 101 (`Totals / 100%`) is never shown there"
        ]
    );
}

#[test]
fn zone_visibility_names_a_zone_that_draws_only_a_frame() {
    let input = visibility_fixture(
        "<zone id='1' type-v2='layout-flow' param='vert' x='0' y='0' w='20000' h='20000'>\
         <zone-style><format attr='background-color' value='#ff0000'/></zone-style></zone>",
        &[(1, 1, CHOICE)],
    );
    let msg = format!(
        "{PREFIX}; zone 1 is always shown and may cover what Tableau would show in its place"
    );
    assert_eq!(visibility_warnings(&input), [msg.as_str()]);
}

#[test]
fn zone_visibility_silences_constants_unknown_drivers_missing_and_empty_zones() {
    for (zone, field) in [
        (103, "[federated.golden].[True]"),
        (103, "[federated.golden].[False]"),
        (103, "[other].[Show]"),
        (103, "[Parameters].[Gone]"),
        (103, "[federated.golden].[Missing Parameter]"),
        (103, "[Parameters].[none:Show:nk]"),
        (106, CHOICE),
        (999, CHOICE),
    ] {
        let input = visibility_fixture(VISIBILITY_ZONES, &[(1, 101, CHOICE), (1, zone, field)]);
        let msg = format!("{PREFIX}; zone 101 (`Totals / 100%`) is never shown there");
        assert_eq!(
            visibility_warnings(&input),
            [msg.as_str()],
            "{zone}, {field}"
        );
    }
}

fn measure_values_sheet(
    formats: &str,
    mark: &str,
    sales_aggregation: &str,
    profit_type: &str,
    outer_names: bool,
    total: bool,
) -> rfm_ir::app::SheetModule {
    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replace(
            " default-format='c&quot;$&quot;#,##0;-&quot;$&quot;#,##0'",
            "",
        )
        .replace(
            "caption='Sales' datatype='real'",
            "caption='Sales' datatype='integer'",
        )
        .replace(
            "caption='Profit' datatype='real'",
            &format!("caption='Profit' datatype='{profit_type}'"),
        );
    let start = twb.find("<worksheet name='Segment Summary'>").unwrap();
    let end = start + twb[start..].find("</worksheet>").unwrap();
    let mut worksheet = twb[start..end]
        .replace(
            "<style />",
            &format!("<style><style-rule element='cell'>{formats}</style-rule></style>"),
        )
        .replace(
            "<mark class='Automatic' />",
            &format!("<mark class='{mark}' />"),
        );
    if sales_aggregation == "Avg" {
        worksheet = worksheet
            .replace(
                "derivation='Sum' name='[sum:Sales:qk]'",
                "derivation='Avg' name='[sum:Sales:qk]'",
            )
            .replace("[sum:Sales:qk]", "[avg:Sales:qk]");
    }
    if outer_names {
        worksheet = worksheet
            .replace(
                "<rows>[federated.golden].[none:Segment:nk]</rows>",
                "<rows>([federated.golden].[:Measure Names] / [federated.golden].[none:Segment:nk])</rows>",
            )
            .replace("<cols>[federated.golden].[:Measure Names]</cols>", "<cols />");
    }
    let (mut prepared, capture) =
        prepare_twb(format!("{}{worksheet}{}", &twb[..start], &twb[end..]));
    let ws = prepared
        .model
        .worksheets
        .iter_mut()
        .find(|ws| ws.name == "Segment Summary")
        .unwrap();
    ws.grand_totals.rows = total;
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let sheet = input
        .sheets
        .into_iter()
        .find(|s| s.name == "Segment Summary")
        .unwrap();
    assert!(sheet.blockers.is_empty(), "{:?}", sheet.blockers);
    sheet
}

const SHARED_VALUE_FORMAT: &str =
    "<format attr='text-format' field='[federated.golden].[Multiple Values]' value='n0.00'/>";

const SHARED_AUTOMATIC_FORMAT: &str =
    "<format attr='text-format' field='[federated.golden].[Multiple Values]' value='N'/>";

fn measure_value_formats(sheet: &rfm_ir::app::SheetModule) -> Vec<Option<&str>> {
    sheet
        .chart
        .as_ref()
        .unwrap()
        .measure_values
        .as_ref()
        .unwrap()
        .members
        .iter()
        .map(|m| m.tableau_format.as_deref())
        .collect()
}

#[test]
fn measure_values_detail_inherits_the_saved_cell_format() {
    let sheet = measure_values_sheet(
        SHARED_VALUE_FORMAT,
        "Automatic",
        "Sum",
        "real",
        false,
        false,
    );
    assert_eq!(measure_value_formats(&sheet), [Some("n0.00"); 2]);
}

#[test]
fn measure_values_detail_keeps_a_members_authored_override() {
    let cell = format!(
        "{SHARED_VALUE_FORMAT}<format attr='text-format' field='[federated.golden].[sum:Profit:qk]' value='n0.000'/>"
    );
    let sheet = measure_values_sheet(&cell, "Automatic", "Sum", "real", false, false);
    assert_eq!(
        measure_value_formats(&sheet),
        [Some("n0.00"), Some("n0.000")]
    );
}

#[test]
fn measure_values_detail_uses_grouped_integers_for_an_all_whole_fold() {
    for formats in ["", SHARED_AUTOMATIC_FORMAT] {
        let sheet = measure_values_sheet(formats, "Automatic", "Sum", "integer", false, false);
        assert_eq!(measure_value_formats(&sheet), [Some("n#,##0;-#,##0"); 2]);
    }
}

#[test]
fn measure_values_detail_leaves_unlabelled_whole_folds_automatic() {
    let sheet = measure_values_sheet("", "Square", "Sum", "integer", false, false);
    let chart = sheet.chart.as_ref().unwrap();
    assert!(chart.layers.iter().all(|layer| layer.labels_hidden));
    assert_eq!(measure_value_formats(&sheet), [None; 2]);
}

#[test]
fn measure_values_detail_keeps_mixed_or_average_folds_automatic() {
    for (agg, ty, formats) in [
        ("Sum", "real", ""),
        ("Avg", "integer", ""),
        ("Sum", "real", SHARED_AUTOMATIC_FORMAT),
    ] {
        let sheet = measure_values_sheet(formats, "Automatic", agg, ty, false, false);
        assert_eq!(
            measure_value_formats(&sheet),
            [None; 2],
            "{agg}/{ty}/{formats}"
        );
    }
}

#[test]
fn measure_values_detail_leaves_sheets_that_draw_totals_alone() {
    for formats in [SHARED_VALUE_FORMAT, ""] {
        let sheet = measure_values_sheet(formats, "Automatic", "Sum", "integer", false, true);
        assert_eq!(sheet.totals.len(), 1);
        assert_eq!(measure_value_formats(&sheet), [None; 2]);
    }
}

#[test]
fn measure_values_detail_with_outer_row_names_preserves_the_automatic_fallback() {
    let fixed = measure_values_sheet(SHARED_VALUE_FORMAT, "Automatic", "Sum", "real", true, false);
    let automatic = measure_values_sheet("", "Automatic", "Sum", "real", true, false);
    for sheet in [&fixed, &automatic] {
        let chart = sheet.chart.as_ref().unwrap();
        let mv = chart.measure_values.as_ref().unwrap();
        assert!(sheet.scrolls_rows);
        assert!(matches!(
            &chart.rows[0],
            rfm_ir::app::ShelfItem::Discrete { field, .. } if field == &mv.names
        ));
    }
    assert_eq!(measure_value_formats(&fixed), [Some("n0.00"); 2]);
    assert_eq!(measure_value_formats(&automatic), [None; 2]);
}

#[test]
fn golden_input_is_current() {
    let json = assemble();
    assert_eq!(json, assemble(), "the builder is not deterministic");
    let path = golden("app-input.json");
    if std::env::var_os("RFM_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &json).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == json,
        "{} is stale: rerun with RFM_UPDATE_GOLDEN=1, then regenerate examples/generated-app \
         (`npm run golden -w @rayfin-migrate/assembler`)",
        path.display()
    );
}

#[test]
fn a_year_part_control_carries_the_instance_id_for_formatting() {
    let mut xml = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replace(
            "derivation='Month-Trunc' name='[tmn:Order Date:qk]' pivot='key' type='quantitative'",
            "derivation='Year' name='[yr:Order Date:ok]' pivot='key' type='ordinal'",
        )
        .replace("[tmn:Order Date:qk]", "[yr:Order Date:ok]");
    let sheet = xml.find("<worksheet name='Monthly Sales'>").unwrap();
    let filter = sheet + xml[sheet..].find("<aggregation value='true' />").unwrap();
    xml.insert_str(
        filter,
        "<filter class='categorical' column='[federated.golden].[yr:Order Date:ok]'>\
         <groupfilter function='member' level='[yr:Order Date:ok]' member='2024' />\
         </filter>",
    );
    xml = xml.replace(
        "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />",
        "<zone h='58000' id='13' mode='slider' name='Monthly Sales' param='[federated.golden].[yr:Order Date:ok]' type-v2='filter' w='16000' x='84000' y='42000' />",
    );
    let fixture = TwbxBuilder::new()
        .file("year.twb", xml.into_bytes())
        .write_temp("year.twbx");
    let prepared = rfm_assemble::stages::prepare(fixture.path(), None).unwrap();
    let input = rfm_assemble::build(&prepared.inputs(None));
    let control = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone_id == Some(13))
        .unwrap();
    let render = serde_json::to_value(&control.content).unwrap();
    assert_eq!(render["kind"], "filterControl");
    assert_eq!(render["tableauId"], "[federated.golden].[yr:Order Date:ok]");
}

#[test]
fn invalid_scrolling_table_row_height_warns_and_is_not_serialized() {
    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen(
            "<style-rule element='refline'>",
            "<style-rule element='cell'>\
             <format attr='height' field='[federated.golden].[none:Region:nk]' value='20.5'/>\
             </style-rule><style-rule element='refline'>",
            1,
        );
    let (prepared, capture) = prepare_twb(twb);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    assert!(sheet.scrolls_rows);
    assert!(
        serde_json::to_value(sheet)
            .unwrap()
            .get("rowHeight")
            .is_none()
    );
    let diagnostic = input
        .diagnostics
        .iter()
        .find(|d| d.code.as_str() == "ASM0118")
        .expect("invalid row height diagnostic");
    assert_eq!(diagnostic.node.as_ref(), Some(&sheet.id));
    assert_eq!(diagnostic.support, Some(rfm_ir::SupportLevel::Approximate));
    assert!(diagnostic.message.contains("Sales by Region") && diagnostic.message.contains("20.5"));
}

#[test]
fn a_dashboard_fitting_a_sheet_in_the_older_zone_form_does_not_scroll_its_rows() {
    let scrolls = |zoom: &str| {
        let twb = String::from_utf8(read("golden-orders.twb")).unwrap().replacen(
            "<window class='dashboard' name='Overview'>",
            &format!(
                "<window class='dashboard' name='Overview'><zones><zone id='9' name='Sales by Region'><viewpoint>{zoom}</viewpoint></zone></zones>"
            ),
            1,
        );
        let (prepared, capture) = prepare_twb(twb);
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        input
            .sheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .unwrap()
            .scrolls_rows
    };
    assert!(!scrolls("<zoom type='entire-view' />"));
    assert!(!scrolls("<zoom type='fit-height' />"));
    assert!(scrolls("<zoom type='fit-width' />"));
    assert!(scrolls(""));
}

#[test]
fn a_field_named_selected_keeps_one_key_in_the_query_scale_and_layer() {
    use rfm_ir::app::{ColorSpec, MarkTextPart};
    use rfm_ir::visual::{Channel, ColorScheme, MemberAssignment};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Segment Shapes")
        .unwrap();
    let layer = &mut plan.layers[0];
    let selected = layer
        .channels
        .iter()
        .find(|binding| binding.channel == Channel::Shape)
        .unwrap()
        .field
        .clone();
    let region = prepared
        .model
        .fields
        .iter_mut()
        .find(|field| field.id == selected.field)
        .unwrap();
    region.caption = Some("Selected".to_owned());
    layer
        .channels
        .iter_mut()
        .find(|binding| binding.channel == Channel::Color)
        .unwrap()
        .field = selected.clone();
    let color = layer.color.as_mut().unwrap();
    color.field = Some(selected.clone());
    color.scheme = Some(ColorScheme::Categorical {
        palette: None,
        assignments: vec![MemberAssignment {
            member: "\"East\"".to_owned(),
            value: "#123456".to_owned(),
        }],
    });
    let id = plan.id.clone();

    let app = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = app.sheets.iter().find(|s| s.id == id).unwrap();
    let query = app.queries.iter().find(|q| q.sheet == sheet.id).unwrap();
    let field = query
        .fields
        .iter()
        .find(|f| f.instance == selected.instance)
        .unwrap();
    assert_eq!(field.key, "selectedField");
    let segment = query.fields.iter().find(|f| f.title == "Segment").unwrap();
    assert_eq!(segment.key, "segment");

    let layer = &sheet.chart.as_ref().unwrap().layers[0];
    let Some(ColorSpec::Categorical { scale }) = &layer.color else {
        panic!("expected a categorical scale, found {:?}", layer.color);
    };
    let scale = app.scales.iter().find(|s| s.name == *scale).unwrap();
    assert_eq!(scale.field, field.key);
    assert_eq!(scale.name, "selectedFieldColors");
    assert_eq!(layer.shape.as_ref().unwrap().field, field.key);
    let tooltip_fields: Vec<_> = layer
        .tooltip_text
        .iter()
        .flatten()
        .filter_map(|part| match part {
            MarkTextPart::Field { field, .. } => Some(field.field.as_str()),
            _ => None,
        })
        .collect();
    assert!(tooltip_fields.contains(&field.key.as_str()));
    assert!(tooltip_fields.contains(&segment.key.as_str()));
    assert!(!tooltip_fields.contains(&"selected"));
}

#[test]
fn a_month_year_field_and_control_carry_the_instance_id_for_formatting() {
    let mut xml = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replace(
            "derivation='Month-Trunc' name='[tmn:Order Date:qk]' pivot='key' type='quantitative'",
            "derivation='MY' name='[my:Order Date:ok]' pivot='key' type='ordinal'",
        )
        .replace("[tmn:Order Date:qk]", "[my:Order Date:ok]")
        .replacen(
            "caption='Order Date' datatype='date'",
            "caption='Order Date' datatype='date' default-format='*mmmm yyyy'",
            1,
        );
    let sheet = xml.find("<worksheet name='Monthly Sales'>").unwrap();
    let style = sheet + xml[sheet..].find("<style />").unwrap();
    xml.replace_range(
        style..style + "<style />".len(),
        "<style><style-rule element='label'>\
         <format attr='text-format' field='[federated.golden].[my:Order Date:ok]' value='*mmm yyyy'/>\
         </style-rule></style>",
    );
    let filter = sheet + xml[sheet..].find("<aggregation value='true' />").unwrap();
    xml.insert_str(
        filter,
        "<filter class='categorical' column='[federated.golden].[my:Order Date:ok]'>\
         <groupfilter function='member' level='[my:Order Date:ok]' member='218407' />\
         </filter>",
    );
    xml = xml.replace(
        "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />",
        "<zone h='58000' id='13' mode='checklist' name='Monthly Sales' param='[federated.golden].[my:Order Date:ok]' type-v2='filter' w='16000' x='84000' y='42000' />",
    );
    let fixture = TwbxBuilder::new()
        .file("month-year.twb", xml.into_bytes())
        .write_temp("month-year.twbx");
    let prepared = rfm_assemble::stages::prepare(fixture.path(), None).unwrap();
    let input = rfm_assemble::build(&prepared.inputs(None));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    let plan = sheet.plan.as_ref().unwrap();
    let header = &plan.table.columns.headers[0];
    assert_eq!(header.format.as_deref(), Some("*mmm yyyy"));
    assert!(plan.table.columns.slots.is_empty());
    let month = input
        .queries
        .iter()
        .find(|q| q.sheet == sheet.id)
        .unwrap()
        .fields
        .iter()
        .find(|f| f.instance == header.field.instance)
        .unwrap();
    assert_eq!(month.title, "Month / Year of Order Date");
    assert_eq!(month.tableau_format.as_deref(), Some("*mmm yyyy"));
    assert_eq!(month.column_format.as_deref(), Some("*mmmm yyyy"));
    let query_field = serde_json::to_value(month).unwrap();
    assert_eq!(
        query_field["tableauId"],
        "[federated.golden].[my:Order Date:ok]"
    );
    assert_eq!(query_field["type"], "number");
    let control = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone_id == Some(13))
        .unwrap();
    let render = serde_json::to_value(&control.content).unwrap();
    assert_eq!(render["kind"], "filterControl");
    assert_eq!(render["tableauId"], query_field["tableauId"]);
    assert_eq!(render["shown"]["members"], serde_json::json!(["218407"]));
}

#[test]
fn golden_input_has_no_placeholder_sheet_and_a_visible_placeholder_zone() {
    let input: serde_json::Value = serde_json::from_str(&assemble()).unwrap();
    let sheets = input["sheets"].as_array().unwrap();
    assert_eq!(sheets.len(), 9);
    let zones = input["dashboards"][0]["zones"].as_array().unwrap();
    let placeholders: Vec<_> = zones
        .iter()
        .filter(|z| z["content"]["kind"] == "placeholder")
        .map(|z| z["content"]["construct"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(placeholders, ["dashboardObject"]);
}

#[test]
fn a_worksheet_published_as_a_tab_is_a_page_in_tab_order_with_its_legend() {
    let input: rfm_ir::app::AppInput = serde_json::from_str(&assemble()).unwrap();
    let pages: Vec<_> = input
        .dashboards
        .iter()
        .map(|page| (page.name.as_str(), page.file.as_str()))
        .collect();
    assert_eq!(
        pages,
        [
            ("Overview", "dashboards/Overview"),
            ("Details", "dashboards/Details"),
            ("Monthly Sales", "tabs/MonthlySalesTab"),
            ("Sales Mix", "tabs/SalesMixTab"),
            ("Profit Grid", "tabs/ProfitGridTab"),
            ("Segment Shapes", "tabs/SegmentShapesTab"),
            ("Packing Card", "tabs/PackingCardTab"),
        ]
    );
    let tab = &input.dashboards[2];
    assert_eq!(
        (tab.component.as_str(), tab.dom_id.as_str()),
        ("MonthlySalesTab", "monthly-sales-tab")
    );
    let page = tab.page_spec().unwrap();
    assert_eq!(page.kind, rfm_ir::layout::PageKind::Worksheet);
    assert_eq!((page.size.width, page.size.height), (1000, 673));
    let drawn: Vec<_> = tab
        .zones
        .iter()
        .map(|zone| serde_json::to_value(&zone.content).unwrap()["kind"].clone())
        .collect();
    assert_eq!(drawn, ["sheet", "legend"]);
    // The dashboard that hides the sheet's title draws it untitled; the tab shows it.
    let untitled = |page: &rfm_ir::app::DashboardModule| {
        page.zones.iter().find_map(|zone| match &zone.content {
            rfm_ir::app::ZoneRender::Sheet {
                sheet, untitled, ..
            } if sheet.as_str() == "ws:Monthly Sales" => Some(*untitled),
            _ => None,
        })
    };
    assert_eq!(untitled(&input.dashboards[0]), Some(true));
    assert_eq!(untitled(tab), Some(false));
    assert!(
        !input
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "ASM0001"),
        "a drawn tab is not reported as unshown"
    );
}

/// The golden workbook with its bars turned upright (one discrete column field over an axis),
/// published as a tab with no fit chosen, and shown on the first dashboard as `zoom` sizes it.
fn upright_bars(zoom: &str) -> rfm_ir::app::AppInput {
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let twb = twb
        .replace(
            "<rows>[federated.golden].[none:Region:nk]</rows>",
            "<rows>[federated.golden].[sum:Sales:qk]</rows>",
        )
        .replacen(
            "<cols>[federated.golden].[sum:Sales:qk]</cols>",
            "<cols>[federated.golden].[none:Region:nk]</cols>",
            1,
        )
        .replace(
            "<window class='worksheet' hidden='true' name='Sales by Region'>",
            "<window class='worksheet' name='Sales by Region'>",
        )
        .replace(
            "<window class='dashboard' name='Overview'>",
            &format!("<window class='dashboard' name='Overview'><viewpoints><viewpoint name='Sales by Region'>{zoom}</viewpoint></viewpoints>"),
        );
    assert!(
        twb.contains("<cols>[federated.golden].[none:Region:nk]</cols>"),
        "the fixture's shelves moved"
    );
    let fixture = TwbxBuilder::new()
        .file("golden-orders.twb", twb.into_bytes())
        .file("Image/logo.svg", read("logo.svg"))
        .write_temp("golden-orders.twbx");
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    let prepared = rfm_assemble::stages::prepare(fixture.path(), Some(&capture)).unwrap();
    let data = data(&prepared);
    rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data))
}

#[test]
fn a_default_label_writes_a_field_in_the_worksheet_cell_format_where_not_its_own() {
    use rfm_ir::app::MarkTextPart;

    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    // Sales on the bars' axis and on their shown label, its cells formatted otherwise than the axis.
    let start = twb.find("<worksheet name='Sales by Region'>").unwrap();
    let end = start + twb[start..].find("</worksheet>").unwrap();
    let sheet = twb[start..end]
        .replacen(
            "<style>",
            "<style><style-rule element='cell'><format attr='text-format' field='[federated.golden].[sum:Sales:qk]' value='c&quot;$&quot;#,##0,K' /></style-rule>",
            1,
        )
        .replacen(
            "<mark class='Bar' />",
            "<mark class='Bar' /><encodings><text column='[federated.golden].[sum:Sales:qk]' /></encodings><style><style-rule element='mark'><format attr='mark-labels-show' value='true' /></style-rule></style>",
            1,
        );
    let twb = format!("{}{sheet}{}", &twb[..start], &twb[end..]);
    let fixture = TwbxBuilder::new()
        .file("golden-orders.twb", twb.into_bytes())
        .file("Image/logo.svg", read("logo.svg"))
        .write_temp("golden-orders.twbx");
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    let prepared = rfm_assemble::stages::prepare(fixture.path(), Some(&capture)).unwrap();
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let chart = sheet.chart.as_ref().expect("the sheet is drawn");
    let parts: Vec<_> = chart.layers[0]
        .label_text
        .as_ref()
        .expect("the label writes a format of its own")
        .iter()
        .map(|part| match part {
            MarkTextPart::Field { field, format, .. } => (field.field.clone(), format.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    let key = chart.layers[0].label[0].field.clone();
    assert_eq!(parts, [(key, Some("c\"$\"#,##0,K".to_owned()))]);
    // A field on the marks card alone is written in its cell format as its own.
    let input: rfm_ir::app::AppInput = serde_json::from_str(&assemble()).unwrap();
    let sheet = input.sheets.iter().find(|s| s.name == "Totals").unwrap();
    assert_eq!(sheet.chart.as_ref().unwrap().layers[0].label_text, None);
}

#[test]
fn columns_of_one_discrete_field_take_standard_widths_where_the_page_chooses_no_fit() {
    let standard = |input: &rfm_ir::app::AppInput, page: &str| {
        let page = input.dashboards.iter().find(|d| d.name == page).unwrap();
        page.zones.iter().find_map(|zone| match &zone.content {
            rfm_ir::app::ZoneRender::Sheet {
                sheet, standard, ..
            } if sheet.as_str() == "ws:Sales by Region" => Some(*standard),
            _ => None,
        })
    };
    let fitted = upright_bars("<zoom type='entire-view' />");
    assert_eq!(standard(&fitted, "Sales by Region"), Some(true));
    assert_eq!(standard(&fitted, "Overview"), Some(false));
    let unfitted = upright_bars("");
    assert_eq!(standard(&unfitted, "Overview"), Some(true));
    // Bars on rows (the golden workbook as it is) fill their zone wherever they are.
    let input: rfm_ir::app::AppInput = serde_json::from_str(&assemble()).unwrap();
    assert_eq!(standard(&input, "Overview"), Some(false));
}

#[test]
fn a_tab_is_planned_at_the_window_it_is_compared_in() {
    let fixture = TwbxBuilder::new()
        .file("golden-orders.twb", read("golden-orders.twb"))
        .file("Image/logo.svg", read("logo.svg"))
        .write_temp("golden-orders.twbx");
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    let window = rfm_ir::layout::PixelSize {
        width: 1000,
        height: 2400,
    };
    // As large as the size of a tab that nothing sizes, and still a size that was given.
    let given = rfm_ir::layout::PixelSize {
        width: 1000,
        height: 800,
    };
    let tabs = [
        ("Monthly Sales".to_owned(), window),
        ("Sales Mix".to_owned(), given),
    ]
    .into();
    let prepared =
        rfm_assemble::stages::prepare_with_tabs(fixture.path(), Some(&capture), &tabs).unwrap();
    let sizes: Vec<_> = prepared
        .layout
        .dashboards
        .iter()
        .filter(|page| page.page == rfm_ir::layout::PageKind::Worksheet)
        .map(|page| (page.name.as_str(), page.size.width, page.size.height))
        .collect();
    // The other tabs keep the capture's viewport less Tableau's toolbar when available.
    assert_eq!(
        sizes,
        [
            ("Monthly Sales", 1000, 2400),
            ("Sales Mix", 1000, 800),
            ("Profit Grid", 1000, 673),
            ("Segment Shapes", 1000, 673),
            ("Packing Card", 1000, 800),
        ]
    );
}

#[test]
fn a_tab_draws_its_size_shape_and_automatic_ramp_legends() {
    use rfm_ir::app::{LegendChannel, ZoneRender};

    let input: rfm_ir::app::AppInput = serde_json::from_str(&assemble()).unwrap();
    let tab = input
        .dashboards
        .iter()
        .find(|page| page.name == "Segment Shapes")
        .unwrap();
    let legends: Vec<_> = tab
        .zones
        .iter()
        .filter_map(|zone| match &zone.content {
            ZoneRender::Legend { channel, scale, .. } => Some((*channel, scale.clone())),
            ZoneRender::FieldLegend {
                channel,
                sheet,
                field,
                ..
            } => {
                assert_eq!(sheet.as_str(), "ws:Segment Shapes");
                Some((*channel, field.clone()))
            }
            ZoneRender::Placeholder { construct, .. } => panic!("{construct:?} is not drawn"),
            _ => None,
        })
        .collect();
    let [
        (LegendChannel::Color, scale),
        (LegendChannel::Size, size),
        (LegendChannel::Shape, shape),
    ] = legends.as_slice()
    else {
        panic!("{legends:?}")
    };
    let ramp = input
        .scales
        .iter()
        .find(|s| &s.name == scale)
        .and_then(|s| s.ramp.as_ref())
        .unwrap();
    assert!(
        ramp.colors.is_empty(),
        "the automatic ramp is the library's default: {ramp:?}"
    );
    let query = input
        .queries
        .iter()
        .find(|q| q.sheet.as_str() == "ws:Segment Shapes")
        .unwrap();
    let column = |key: &str| {
        query
            .fields
            .iter()
            .find(|f| f.key == key)
            .map(|f| f.title.as_str())
    };
    assert_eq!(column(size), Some("Profit"));
    assert_eq!(column(shape), Some("Region"));
}

#[test]
fn golden_queries_carry_planned_dax_and_result_columns() {
    let input: rfm_ir::app::AppInput = serde_json::from_str(&assemble()).unwrap();
    assert_eq!(input.queries.len(), 9);
    for query in &input.queries {
        let dax = query
            .dax
            .as_deref()
            .unwrap_or_else(|| panic!("{} has no DAX", query.name));
        for field in &query.fields {
            assert!(
                dax.contains(&format!("\"{}\"", &field.column[1..field.column.len() - 1])),
                "{}: the DAX does not name the result column {}",
                query.name,
                field.column
            );
        }
    }
    assert!(codes(&input).is_empty(), "{:?}", codes(&input));
}

#[test]
fn golden_shows_a_parameter_that_switches_the_group_by_column() {
    let input: serde_json::Value = serde_json::from_str(&assemble()).unwrap();
    let parameters = input["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["input"]["kind"] == "parameter")
        .count();
    // The breakdown, and the date the details' text shows.
    assert_eq!(parameters, 2);
    let query = input["queries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["name"] == "sales-by-breakdown")
        .unwrap();
    let variants = query["module"]["variants"].as_array().unwrap();
    assert_eq!(variants.len(), 2);
    assert!(variants.iter().all(|v| v["status"] == "served"));
    assert_eq!(query["module"]["inputs"][0]["effect"], "shape");
}

#[test]
fn a_sheet_without_a_query_or_a_result_column_keeps_the_placeholder_and_says_so() {
    let (prepared, capture) = prepare();
    let planned = data(&prepared);
    let sheets: Vec<_> = prepared
        .visual
        .worksheets
        .iter()
        .map(|w| w.id.clone())
        .filter(|id| {
            !matches!(
                id.as_str(),
                "ws:Sales Mix" | "ws:Profit Grid" | "ws:Packing Card"
            )
        })
        .collect();

    let mut data = planned.clone();
    data.insert_unplanned(sheets[0].clone(), vec!["blocked for the test".to_owned()]);
    let Some(SheetData::Planned(mut query)) = planned.get(&sheets[1]).cloned() else {
        panic!("the second sheet is not planned");
    };
    let first = query.columns.keys().next().unwrap().clone();
    query.columns.remove(&first);
    data.insert_planned(sheets[1].clone(), query);

    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let by_sheet = |id: &rfm_ir::NodeId| input.queries.iter().find(|q| &q.sheet == id).unwrap();
    assert!(by_sheet(&sheets[0]).dax.is_none());
    assert!(by_sheet(&sheets[1]).dax.is_none());
    assert!(by_sheet(&sheets[2]).dax.is_some());
    // The fused group holding both sheets is not fused in the app, and each request leaves the
    // two sheets out and sends the third on its own.
    assert_eq!(
        codes(&input),
        ["ASM0401", "ASM0402", "ASM0404", "ASM0404", "ASM0404"]
    );
    assert!(input.fused.is_empty());
    let sent: Vec<&rfm_ir::app::AppRequestIssuer> =
        input.requests.iter().flat_map(|r| &r.issuers).collect();
    for sheet in &sheets[..2] {
        let name = &by_sheet(sheet).name;
        assert!(
            !sent.iter().any(
                |i| matches!(i, rfm_ir::app::AppRequestIssuer::Query { query } if query == name)
            ),
            "{name} is in a request"
        );
    }

    let plain = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    assert!(plain.queries.iter().all(|q| q.dax.is_none()));
    // With no data plan, no worksheet the filter action filters is planned: it is left out.
    assert_eq!(codes(&plain), ["ASM0406"]);
}

/// The capture with the line chart's captured data replaced.
fn with_line_chart_data(data: serde_json::Value) -> OracleCapture {
    let mut capture: serde_json::Value = serde_json::from_slice(&read("capture.json")).unwrap();
    for worksheet in capture["scenarios"][0]["sheets"][0]["worksheets"]
        .as_array_mut()
        .unwrap()
    {
        if worksheet["name"] == "Monthly Sales" {
            worksheet["data"] = data.clone();
        }
    }
    serde_json::from_value(capture).unwrap()
}

fn line_chart_fixture(capture: &OracleCapture) -> (rfm_ir::app::Fixture, Vec<String>) {
    let (prepared, _) = prepare();
    let input = rfm_assemble::build(&prepared.inputs(Some(capture)));
    let fixture = input.fixture("monthly-sales").unwrap().clone();
    let codes = input
        .diagnostics
        .iter()
        .map(|d| d.code.as_str().to_owned())
        .filter(|c| c.starts_with("ASM03"))
        .collect();
    (fixture, codes)
}

#[test]
fn rows_tableau_did_not_return_are_unknown_not_empty() {
    let story = serde_json::json!({
        "status": "failed",
        "reason": "storyContained",
        "message": "a story point returns no summary data",
    });
    let (fixture, codes) = line_chart_fixture(&with_line_chart_data(story));
    assert!(fixture.rows.is_empty());
    let missing = fixture.missing.expect("the rows are marked as unknown");
    assert_eq!(
        missing.reason,
        rfm_ir::gates::NotEvaluableReason::DataNotCaptured
    );
    assert_eq!(codes, ["ASM0301"]);
}

#[test]
fn rows_tableau_returned_empty_are_known() {
    let capture: serde_json::Value = serde_json::from_slice(&read("capture.json")).unwrap();
    let mut empty = capture["scenarios"][0]["sheets"][0]["worksheets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "Monthly Sales")
        .unwrap()["data"]
        .clone();
    empty["rows"] = serde_json::json!([]);
    empty["rowCount"] = serde_json::json!(0);
    let (fixture, codes) = line_chart_fixture(&with_line_chart_data(empty));
    assert!(fixture.rows.is_empty());
    assert!(fixture.missing.is_none(), "{:?}", fixture.missing);
    assert!(fixture.missing_columns.is_empty());
    assert!(codes.is_empty(), "{codes:?}");
}

#[test]
fn a_second_color_field_blocks_the_sheet_and_says_so() {
    use rfm_ir::app::Construct;
    use rfm_ir::visual::{Channel, ChannelBinding};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    let mut second = plan.table.columns.slots[0].axes[0].field.clone();
    second.continuous = false;
    plan.layers[0].channels.push(ChannelBinding {
        channel: Channel::Color,
        field: second,
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    assert!(sheet.chart.is_none(), "the sheet is a placeholder");
    assert!(
        sheet
            .blockers
            .iter()
            .any(|b| b.construct == Construct::ColorCombination),
        "{:?}",
        sheet.blockers
    );
    let combination = input
        .diagnostics
        .iter()
        .find(|d| d.code.as_str() == "ASM0109")
        .expect("a diagnostic names the combination");
    assert!(
        combination.message.contains("Segment"),
        "{}",
        combination.message
    );
}

/// "Sales by Region" with its axis removed, its mark `mark`, with `sized` sized by Sales and, with
/// `extra`, a level of detail beyond its headers; `headers` keeps the Region header. The blockers
/// it gets.
fn without_axes(
    mark: rfm_ir::visual::MarkType,
    sized: bool,
    extra: bool,
    headers: bool,
) -> Vec<rfm_ir::app::Blocker> {
    use rfm_ir::visual::{Channel, ChannelBinding};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales by Region")
        .unwrap();
    let sales = plan.table.columns.slots[0].axes[0].field.clone();
    plan.reference_lines.clear();
    for shelf in [&mut plan.table.rows, &mut plan.table.columns] {
        for slot in &mut shelf.slots {
            slot.axes.clear();
        }
        if !headers {
            shelf.headers.clear();
        }
    }
    let layer = &mut plan.layers[0];
    layer.mark = mark;
    if sized {
        layer.channels.push(ChannelBinding {
            channel: Channel::Size,
            field: sales.clone(),
        });
    }
    if extra {
        layer.detail.push(sales.instance);
    }
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    sheet.blockers.clone()
}

#[test]
fn marks_placed_by_a_layout_the_library_lacks_are_refused_by_name() {
    use rfm_ir::app::Construct;
    use rfm_ir::visual::MarkType;

    let layout = |mark, extra, headers| -> Vec<String> {
        without_axes(mark, true, extra, headers)
            .into_iter()
            .filter(|b| b.construct == Construct::Layout)
            .map(|b| b.detail)
            .collect()
    };
    assert_eq!(
        layout(MarkType::Square, true, false),
        ["no layout for this chart: a treemap, marks sized by `Sales`"]
    );
    assert_eq!(
        layout(MarkType::Circle, true, true),
        ["no layout for this chart: packed bubbles, marks sized by `Sales`"]
    );
    assert_eq!(
        layout(MarkType::Text, true, false),
        ["no layout for this chart: a word cloud, marks sized by `Sales`"]
    );
    // One mark to a pane (a heat map), and a square in a cell of headers (a calendar), are drawn.
    assert!(layout(MarkType::Square, false, true).is_empty());
    assert!(layout(MarkType::Circle, false, true).is_empty());
    assert!(layout(MarkType::Square, true, true).is_empty());
}

#[test]
fn gantt_bars_that_no_continuous_field_places_are_a_named_placeholder() {
    use rfm_ir::visual::MarkType;

    for (sized, headers) in [(false, false), (false, true), (true, false), (true, true)] {
        let blockers: Vec<(Construct, String)> =
            without_axes(MarkType::Gantt, sized, false, headers)
                .into_iter()
                .map(|b| (b.construct, b.detail))
                .collect();
        let reason = "no continuous field places the Gantt bars".to_owned();
        assert_eq!(blockers, [(Construct::Shelves, reason)]);
    }
}

/// An axis on either shelf places Gantt bars. Without one, the Gantt layers that a pane draws
/// refuse the sheet, with one reason for all of them, and its chart and colour scale go.
#[test]
fn an_axis_on_either_shelf_places_the_gantt_bars_of_every_layer_drawn() {
    use rfm_ir::visual::Channel;
    use rfm_ir::visual::MarkType::{self, Bar, Gantt};

    // "Segment Shapes" with its axis moved to rows or removed and a layer for each of `marks`, of
    // which its panes draw the first `drawn`: its blockers, and whether it has a chart and a scale.
    let sheet = |axis: bool, marks: &[MarkType], drawn: u32| {
        let (mut prepared, capture) = prepare();
        let mut worksheets = prepared.visual.worksheets.iter_mut();
        let plan = worksheets.find(|w| w.name == "Segment Shapes").unwrap();
        let slots = std::mem::take(&mut plan.table.columns.slots);
        plan.table.rows.slots = if axis { slots } else { Vec::new() };
        for cell in &mut plan.table.grid.cells {
            cell.row_slot = cell.column_slot.take().filter(|_| axis);
            cell.layers = (0..drawn).collect();
        }
        let mut layer = plan.layers[0].clone();
        layer.channels.retain(|c| c.channel != Channel::Shape);
        let layers = (0u32..).zip(marks).map(|(index, &mark)| {
            let mut layer = layer.clone();
            (layer.index, layer.mark) = (index, mark);
            layer
        });
        plan.layers = layers.collect();
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let mut sheets = input.sheets.iter();
        let sheet = sheets.find(|s| s.name == "Segment Shapes").unwrap();
        let constructs: Vec<_> = sheet.blockers.iter().map(|b| b.construct).collect();
        let scale = input.scales.iter().any(|s| s.field == "profit");
        (constructs, sheet.chart.is_some(), scale)
    };
    assert_eq!(sheet(true, &[Gantt], 1), (vec![], true, true));
    assert_eq!(sheet(false, &[Bar, Gantt], 1), (vec![], true, true));
    let refused = (vec![Construct::Shelves], false, false);
    assert_eq!(sheet(false, &[Bar, Gantt, Gantt], 3), refused);
}

/// The plan of "Sales by Region" with its mark a Gantt bar and then changed by `edit`: whether the
/// sheet keeps a chart, and what blocks it.
fn gantt_sheet(edit: impl FnOnce(&mut rfm_ir::visual::WorksheetPlan)) -> (bool, Vec<Construct>) {
    let (mut prepared, capture) = prepare();
    let mut worksheets = prepared.visual.worksheets.iter_mut();
    let plan = worksheets.find(|w| w.name == "Sales by Region").unwrap();
    plan.reference_lines.clear();
    plan.layers[0].mark = rfm_ir::visual::MarkType::Gantt;
    edit(plan);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let mut sheets = input.sheets.iter();
    let sheet = sheets.find(|s| s.name == "Sales by Region").unwrap();
    let constructs = sheet.blockers.iter().map(|b| b.construct).collect();
    (sheet.chart.is_some(), constructs)
}

#[test]
fn a_continuous_field_on_either_shelf_places_gantt_bars() {
    let drawn = (true, Vec::new());
    assert_eq!(gantt_sheet(|_| ()), drawn, "on the columns");
    let on_rows = gantt_sheet(|p| std::mem::swap(&mut p.table.rows, &mut p.table.columns));
    assert_eq!(on_rows, drawn, "on the rows");
    let dual = gantt_sheet(|p| {
        let axes = &mut p.table.columns.slots[0].axes;
        axes.push(axes[0].clone());
    });
    assert_eq!(dual, drawn, "two in one slot");
}

/// No chart is kept for the legends: its query would still be sent, for bars that are not there.
#[test]
fn a_used_gantt_layer_that_nothing_places_leaves_no_chart() {
    use rfm_ir::SupportLevel;
    use rfm_ir::visual::{Channel, ChannelBinding, MarkType, WorksheetPlan};

    fn second_layer(plan: &mut WorksheetPlan, used: bool) {
        let mut second = plan.layers[0].clone();
        second.index = 1;
        plan.layers[0].mark = MarkType::Bar;
        plan.layers.push(second);
        if used {
            plan.table.grid.cells[0].layers.push(1);
        }
    }
    type Change = fn(&mut WorksheetPlan);
    let cases: [(&str, Change, bool, &[Construct]); 5] = [
        ("alone", |_| (), false, &[Construct::Shelves]),
        (
            "coloured",
            |p| {
                let field = p.table.rows.headers[0].field.clone();
                let channel = Channel::Color;
                p.layers[0].channels.push(ChannelBinding { channel, field });
            },
            false,
            &[Construct::Shelves],
        ),
        (
            "over a bar",
            |p| second_layer(p, true),
            false,
            &[Construct::Shelves],
        ),
        ("in no pane", |p| second_layer(p, false), true, &[]),
        (
            "refused already",
            |p| p.support = SupportLevel::Unsupported,
            false,
            &[Construct::Sheet, Construct::Shelves],
        ),
    ];
    for (case, edit, chart, blocked) in cases {
        let sheet = gantt_sheet(|plan| {
            plan.table.columns.slots[0].axes.clear();
            edit(plan);
        });
        assert_eq!(sheet, (chart, blocked.to_vec()), "{case}");
    }
}

#[test]
fn a_sheet_refused_for_its_layout_keeps_the_scales_its_legends_show() {
    use rfm_ir::app::{Construct, ZoneRender};
    use rfm_ir::layout::{TitlePlan, ZoneContent};
    use rfm_ir::visual::{Channel, MarkType};

    let (mut prepared, capture) = prepare();
    let zone = prepared
        .layout
        .dashboards
        .iter_mut()
        .flat_map(|page| &mut page.zones)
        .find(|z| {
            matches!(&z.content, Some(ZoneContent::Worksheet { worksheet })
                if worksheet.as_str() == "ws:Segment Shapes")
        })
        .unwrap();
    zone.title = Some(TitlePlan {
        shown: true,
        text: None,
        estimated_height: 20,
    });
    let title = |input: &rfm_ir::app::AppInput| {
        let sheet = input.sheets.iter().find(|s| s.name == "Segment Shapes");
        sheet.unwrap().chart.as_ref().unwrap().title.clone()
    };
    let drawn = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    assert!(title(&drawn).is_some());

    let mut worksheets = prepared.workbook.worksheets.iter_mut();
    let bars = worksheets.find(|w| w.name == "Sales by Region").unwrap();
    let mut rules = bars.style.iter();
    let mut hidden = rules.find(|r| r.element == "refline").unwrap().clone();
    hidden.formats.truncate(1);
    hidden.formats[0].attr = "line-visibility".to_owned();
    hidden.formats[0].value = Some("off".to_owned());
    let mut line = workbook_lines(bars)[0].clone();
    line.id = rfm_ir::NodeId::parse("refline:Segment Shapes/1/1").unwrap();
    line.formula = None;
    let mut worksheets = prepared.workbook.worksheets.iter_mut();
    let sheet = worksheets.find(|w| w.name == "Segment Shapes").unwrap();
    sheet.panes[0].reference_lines.push(line);
    // Neither its stroke nor its label is shown.
    sheet.style.push(hidden);
    prepared.visual = rfm_visual::plan(&prepared.workbook, &prepared.model, Some(&capture));

    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Segment Shapes")
        .unwrap();
    for shelf in [&mut plan.table.rows, &mut plan.table.columns] {
        for slot in &mut shelf.slots {
            slot.axes.clear();
        }
    }
    let layer = &mut plan.layers[0];
    layer.mark = MarkType::Circle;
    layer
        .channels
        .retain(|binding| binding.channel != Channel::Shape);
    let size = layer
        .channels
        .iter()
        .find(|binding| binding.channel == Channel::Size)
        .unwrap()
        .field
        .instance
        .clone();
    layer.detail.push(size);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));

    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Segment Shapes")
        .unwrap();
    let constructs: Vec<_> = sheet.blockers.iter().map(|b| b.construct).collect();
    assert_eq!(constructs, [Construct::Layout]);
    assert!(sheet.chart.is_some(), "the chart stays for the legends");
    assert!(lines_left_out(sheet).is_empty(), "the chart is not drawn");
    assert_eq!(title(&input), None, "a placeholder shows no title");
    let tab = input
        .dashboards
        .iter()
        .find(|page| page.name == "Segment Shapes")
        .unwrap();
    let shown: Vec<_> = tab
        .zones
        .iter()
        .filter_map(|zone| match &zone.content {
            ZoneRender::Legend { scale, .. } => {
                assert!(input.scales.iter().any(|s| &s.name == scale));
                Some("color")
            }
            ZoneRender::FieldLegend { field, .. } if field == "profit" => Some("size"),
            _ => None,
        })
        .collect();
    assert_eq!(shown, ["color", "size"]);
}

/// The golden inputs with "Monthly Sales" showing a grand total row, as the visual plan and the
/// semantic IR record one.
fn with_grand_total_row() -> (
    rfm_assemble::stages::Prepared,
    OracleCapture,
    rfm_ir::NodeId,
) {
    use rfm_ir::visual::{Feature, FeatureSupport};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.features.push(FeatureSupport {
        feature: Feature::Totals,
        support: rfm_ir::SupportLevel::Approximate,
        codes: Vec::new(),
    });
    let id = plan.id.clone();
    prepared
        .model
        .worksheets
        .iter_mut()
        .find(|w| w.id == id)
        .unwrap()
        .grand_totals
        .rows = true;
    (prepared, capture, id)
}

#[test]
fn a_drawn_sheet_with_totals_lists_them_as_an_omission() {
    use rfm_ir::app::Construct;

    let (prepared, capture, id) = with_grand_total_row();
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input.sheets.iter().find(|s| s.id == id).unwrap();
    assert!(sheet.chart.is_some(), "the sheet is drawn");
    let omissions: Vec<_> = sheet
        .omissions
        .iter()
        .map(|o| (o.construct, o.detail.as_str()))
        .collect();
    assert_eq!(
        omissions,
        [(Construct::Totals, "a grand total row is not drawn")]
    );
    assert!(
        input
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "ASM0115" && d.node.as_ref() == Some(&id)),
        "a diagnostic says the total is left out"
    );
    assert!(
        input
            .sheets
            .iter()
            .filter(|s| s.id != id)
            .flat_map(|s| &s.omissions)
            .all(|o| o.construct == Construct::Actions),
        "with no data plan, only the filter action is left out on its source"
    );
}

/// The data plan issues a total's statement in a request; a table of headers draws the total, so
/// the app's request sends it beside the request's other statements, as the sheet's total query.
#[test]
fn a_generated_request_holds_the_statement_of_a_drawn_total() {
    use rfm_ir::app::AppRequestIssuer;
    use rfm_ir::plan::{RequestIssuer, TotalKind};

    let (mut prepared, capture) = prepare();
    let sheet = prepared
        .model
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Segment Summary")
        .unwrap();
    sheet.grand_totals.rows = true;
    let id = sheet.id.clone();
    let names = rfm_plan::NameMap::synthetic(&prepared.workbook);
    let planning = rfm_plan::plan(&prepared.model, &names, &options());
    let planned: Vec<_> = planning
        .plan
        .requests
        .iter()
        .flat_map(|d| &d.requests)
        .collect();
    assert!(
        planned.iter().any(|r| r
            .issuers
            .iter()
            .any(|i| matches!(i, RequestIssuer::Total { worksheet, .. } if worksheet == &id))),
        "the plan issues the total in a request: {planned:#?}"
    );

    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let sheet = input.sheets.iter().find(|s| s.id == id).unwrap();
    assert!(sheet.chart.is_some(), "the sheet is drawn");
    let [total] = sheet.totals.as_slice() else {
        panic!("the sheet draws one total: {:#?}", sheet.totals);
    };
    assert_eq!(total.kind, TotalKind::Rows);
    assert_eq!(total.label, "Grand Total");
    let query = input
        .queries
        .iter()
        .find(|q| q.name == sheet.query)
        .unwrap();
    assert_eq!(total.across.len(), 1);
    assert!(query.fields.iter().any(|f| f.key == total.across[0]));
    assert!(
        total.query.fields.iter().all(|f| f.key != total.across[0]),
        "the total's rows have no value of the field it totals across"
    );
    assert_eq!(total.query.fields.len(), query.fields.len() - 1);
    assert!(total.query.dax.as_deref().is_some_and(|d| !d.is_empty()));
    assert!(
        sheet.omissions.is_empty(),
        "a drawn total is no omission: {:?}",
        sheet.omissions
    );

    assert!(!input.requests.is_empty());
    let mut sent_total = false;
    for request in &input.requests {
        let plan = planned
            .iter()
            .find(|r| r.name == request.name)
            .unwrap_or_else(|| panic!("{} is not a request of the plan", request.name));
        assert_eq!(
            request.issuers.len(),
            plan.issuers.len(),
            "{}",
            request.name
        );
        let mut queries: Vec<_> = request
            .issuers
            .iter()
            .filter_map(|i| match i {
                AppRequestIssuer::Query { query } => Some(query),
                AppRequestIssuer::Fused { .. } => None,
            })
            .collect();
        sent_total |= queries.iter().any(|q| **q == total.query.name);
        let sent = queries.len();
        queries.sort();
        queries.dedup();
        assert_eq!(queries.len(), sent, "a query is sent twice");
    }
    assert!(sent_total, "a request sends the total");
}

#[test]
fn a_drawn_sheet_an_action_does_not_filter_lists_the_action_as_an_omission() {
    use rfm_ir::app::Construct;
    use rfm_ir::plan::{UnservedAction, UnservedActionReason};

    let (prepared, capture) = prepare();
    let mut data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let drawn: Vec<_> = input
        .sheets
        .iter()
        .filter(|s| s.chart.is_some())
        .map(|s| s.id.clone())
        .collect();
    assert!(drawn.len() >= 2, "the golden workbook draws two sheets");
    let (source, target) = (drawn[0].clone(), drawn[1].clone());
    data.set_unserved_actions(vec![UnservedAction {
        action: rfm_ir::NodeId::root(rfm_ir::NodeKind::new("action"), "Golden Action"),
        caption: "Golden Action".to_owned(),
        sources: vec![source],
        targets: vec![target.clone()],
        reason: UnservedActionReason::DatePart,
        detail: "the source shows the month of Order Date".to_owned(),
    }]);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let sheet = input.sheets.iter().find(|s| s.id == target).unwrap();
    let omissions: Vec<_> = sheet
        .omissions
        .iter()
        .map(|o| (o.construct, o.detail.as_str()))
        .collect();
    assert_eq!(
        omissions,
        [(
            Construct::Actions,
            "a selection through the filter action `Golden Action` is not followed \
             (unservedAction:datePart): the source shows the month of Order Date"
        )]
    );
    assert!(
        input
            .sheets
            .iter()
            .filter(|s| s.id != target)
            .all(|s| s.omissions.is_empty())
    );
}

#[test]
fn a_placeholder_sheet_with_totals_counts_once_as_a_placeholder() {
    use rfm_ir::visual::{Channel, ChannelBinding};

    let (mut prepared, capture, id) = with_grand_total_row();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.id == id)
        .unwrap();
    let mut second = plan.table.columns.slots[0].axes[0].field.clone();
    second.continuous = false;
    plan.layers[0].channels.push(ChannelBinding {
        channel: Channel::Color,
        field: second,
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input.sheets.iter().find(|s| s.id == id).unwrap();
    assert!(sheet.chart.is_none(), "the sheet is a placeholder");
    assert!(sheet.omissions.is_empty(), "{:?}", sheet.omissions);
}

#[test]
fn several_color_fields_color_each_combination_as_the_workbook_assigns_it() {
    use rfm_ir::app::{ColorSpec, ZoneRender};
    use rfm_ir::visual::{Channel, ChannelBinding, ColorCombination, CombinationAssignment};
    use rfm_ir::workbook::style::ColorPalette;

    let (mut prepared, capture) = prepare();
    prepared.workbook.style.color_palettes = vec![ColorPalette {
        name: Some("Mine".to_owned()),
        palette_type: Some("regular".to_owned()),
        custom: Some(true),
        colors: vec!["#111111".to_owned(), "#222222".to_owned()],
    }];
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    let mut month = plan.table.columns.slots[0].axes[0].field.clone();
    month.continuous = false;
    let layer = &mut plan.layers[0];
    layer.channels.push(ChannelBinding {
        channel: Channel::Color,
        field: month.clone(),
    });
    let color = layer.color.as_mut().unwrap();
    let segment = color.field.clone().unwrap();
    color.combination = Some(ColorCombination {
        fields: vec![segment, month],
        palette: Some("Mine".to_owned()),
        assignments: vec![CombinationAssignment {
            members: vec!["\"Consumer\"".to_owned(), "#2024-01-01#".to_owned()],
            value: "#E15759".to_owned(),
        }],
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    let chart = sheet.chart.as_ref().expect("the sheet is drawn");
    let Some(ColorSpec::Categorical { scale }) = &chart.layers[0].color else {
        panic!("{:?}", chart.layers[0].color);
    };
    let scale = input.scales.iter().find(|s| &s.name == scale).unwrap();
    assert_eq!(scale.combination, ["segment", "orderDateMonth"]);
    let legend = input
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .find_map(|z| match &z.content {
            ZoneRender::Legend { scale, .. } => Some(scale),
            _ => None,
        });
    assert_eq!(
        legend,
        Some(&scale.name),
        "the legend of the combination's first field shows it"
    );
    assert_eq!(
        scale.assign.get("Consumer\n2024-01-01T00:00:00.000Z"),
        Some(&"#e15759".to_owned())
    );
    assert_eq!(scale.palette, ["#111111", "#222222"]);
    let codes: Vec<&str> = input.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"ASM0112"),
        "the palette order is an assumption: {codes:?}"
    );
    assert!(!codes.contains(&"ASM0109"), "{codes:?}");

    prepared.workbook.style.theme = Some(rfm_ir::workbook::style::StyleTheme {
        name: Some("clean".to_owned()),
        value: None,
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let title = input
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .find_map(|z| match &z.content {
            ZoneRender::Legend { title, .. } => title.clone(),
            _ => None,
        })
        .expect("the clean theme titles the legend");
    assert_eq!(
        title[0].runs[0].text, "Segment, Month of Order Date",
        "titled with each field's title, as the library titles it"
    );
}

/// The golden input with the bar chart colored by its measure on `scheme`, and the workbook's
/// palettes `palettes`: the sheet's color, its scale and the color codes raised.
fn with_measure_color(
    scheme: Option<rfm_ir::visual::ColorScheme>,
    palettes: Vec<rfm_ir::workbook::style::ColorPalette>,
) -> (
    Option<rfm_ir::app::ColorSpec>,
    Option<rfm_ir::app::ScaleModule>,
    Vec<String>,
) {
    let input = with_measure_color_layers(vec![scheme], palettes);
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let color = sheet.chart.as_ref().expect("the sheet is drawn").layers[0]
        .color
        .clone();
    let scale = input.scales.iter().find(|s| s.sheet == sheet.id).cloned();
    let codes = input
        .diagnostics
        .iter()
        .filter(|d| d.node.as_ref() == Some(&sheet.id))
        .map(|d| d.code.as_str().to_owned())
        .filter(|c| ["ASM0103", "ASM0109", "ASM0112"].contains(&c.as_str()))
        .collect();
    (color, scale, codes)
}

fn with_measure_color_layers(
    schemes: Vec<Option<rfm_ir::visual::ColorScheme>>,
    palettes: Vec<rfm_ir::workbook::style::ColorPalette>,
) -> AppInput {
    use rfm_ir::visual::{Channel, ChannelBinding, ColorPlan};

    let (mut prepared, capture) = prepare();
    prepared.workbook.style.color_palettes = palettes;
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales by Region")
        .unwrap();
    let measure = [&plan.table.rows, &plan.table.columns]
        .into_iter()
        .flat_map(|shelf| &shelf.slots)
        .flat_map(|slot| &slot.axes)
        .map(|axis| axis.field.clone())
        .find(|field| field.continuous)
        .unwrap();
    let mut layer = plan.layers[0].clone();
    layer.channels.push(ChannelBinding {
        channel: Channel::Color,
        field: measure.clone(),
    });
    for cell in &mut plan.table.grid.cells {
        if cell.layers.contains(&layer.index) {
            cell.layers
                .extend((1..schemes.len()).map(|i| layer.index + u32::try_from(i).unwrap()));
        }
    }
    plan.layers = schemes
        .into_iter()
        .enumerate()
        .map(|(i, scheme)| {
            let mut layer = layer.clone();
            layer.index += u32::try_from(i).unwrap();
            layer.color = Some(ColorPlan {
                default: None,
                field: Some(measure.clone()),
                scheme,
                opacity: None,
                combination: None,
            });
            layer
        })
        .collect();
    rfm_assemble::build(&prepared.inputs(Some(&capture)))
}

fn custom_ramp(colors: &[&str]) -> rfm_ir::visual::ColorScheme {
    rfm_ir::visual::ColorScheme::Ramp {
        palette: None,
        colors: colors.iter().map(|c| (*c).to_owned()).collect(),
        diverging: Some(true),
        steps: None,
        reversed: false,
        min: None,
        max: None,
        center: None,
        full_range: false,
        include_totals: false,
    }
}

#[test]
fn a_custom_ramp_is_drawn_as_the_workbook_defines_it() {
    use rfm_ir::app::{ColorSpec, Ramp};
    use rfm_ir::visual::ColorScheme;

    let ColorScheme::Ramp {
        palette, colors, ..
    } = custom_ramp(&["#FF0000", "#FFFFFF", "#0000FF"])
    else {
        unreachable!()
    };
    let scheme = ColorScheme::Ramp {
        palette,
        colors,
        diverging: Some(true),
        steps: None,
        reversed: true,
        min: Some("-10".to_owned()),
        max: None,
        center: Some("5".to_owned()),
        full_range: true,
        include_totals: true,
    };
    let (color, scale, codes) = with_measure_color(Some(scheme), Vec::new());
    assert!(matches!(color, Some(ColorSpec::Ramp { .. })), "{color:?}");
    assert_eq!(
        scale.unwrap().ramp,
        Some(Ramp {
            diverging: true,
            colors: vec!["#0000ff".into(), "#ffffff".into(), "#ff0000".into()],
            min: Some(-10.0),
            max: None,
            center: Some(5.0),
            full_range: true,
            steps: None,
        })
    );
    assert!(codes.is_empty(), "{codes:?}");
}

#[test]
fn a_stepped_ramp_states_the_assumed_color_of_each_step() {
    use rfm_ir::visual::ColorScheme;

    let ColorScheme::Ramp { colors, .. } = custom_ramp(&["#000000", "#ffffff"]) else {
        unreachable!()
    };
    let stepped = ColorScheme::Ramp {
        palette: None,
        colors,
        diverging: Some(false),
        steps: Some(4),
        reversed: false,
        min: None,
        max: None,
        center: None,
        full_range: false,
        include_totals: false,
    };
    let (_, scale, codes) = with_measure_color(Some(stepped), Vec::new());
    assert_eq!(scale.unwrap().ramp.unwrap().steps, Some(4));
    assert_eq!(codes, ["ASM0112"]);
}

#[test]
fn a_ramp_the_library_cannot_draw_as_written_takes_the_default_and_says_why() {
    use rfm_ir::app::ColorSpec;
    use rfm_ir::visual::ColorScheme;

    let unknown = ColorScheme::Ramp {
        palette: Some("tableau-own-ramp".to_owned()),
        colors: Vec::new(),
        diverging: None,
        steps: None,
        reversed: false,
        min: None,
        max: None,
        center: None,
        full_range: false,
        include_totals: false,
    };
    for scheme in [
        None,
        Some(unknown),
        Some(custom_ramp(&["#ff0000", "#0000ff"])),
        Some(custom_ramp(&["#ff0000", "red", "#0000ff"])),
    ] {
        let (color, scale, codes) = with_measure_color(scheme.clone(), Vec::new());
        assert!(
            matches!(
                color,
                Some(ColorSpec::Field {
                    continuous: true,
                    ..
                })
            ),
            "{scheme:?}: {color:?}"
        );
        assert!(scale.is_none(), "{scheme:?}");
        assert_eq!(codes, ["ASM0103"], "{scheme:?}");
    }
}

#[test]
fn a_palette_the_workbook_defines_is_resolved_by_name() {
    use rfm_ir::app::ColorSpec;
    use rfm_ir::visual::ColorScheme;
    use rfm_ir::workbook::style::ColorPalette;

    let palette = |name: &str, kind: &str, colors: &[&str]| ColorPalette {
        name: Some(name.to_owned()),
        palette_type: Some(kind.to_owned()),
        custom: Some(true),
        colors: colors.iter().map(|c| (*c).to_owned()).collect(),
    };
    let named = ColorScheme::Ramp {
        palette: Some("Mine".to_owned()),
        colors: Vec::new(),
        diverging: None,
        steps: None,
        reversed: false,
        min: None,
        max: None,
        center: None,
        full_range: false,
        include_totals: false,
    };
    let palettes = vec![
        palette("Mine", "regular", &["#111111", "#222222"]),
        palette("Mine", "ordered-sequential", &["#EEEEEE", "#333333"]),
    ];
    let (color, scale, codes) = with_measure_color(Some(named), palettes);
    assert!(matches!(color, Some(ColorSpec::Ramp { .. })), "{color:?}");
    let ramp = scale.unwrap().ramp.unwrap();
    assert!(!ramp.diverging);
    assert_eq!(ramp.colors, ["#eeeeee", "#333333"]);
    assert!(codes.is_empty(), "{codes:?}");
}

const MEASURED_RAMPS: [(&str, bool, &str); 4] = [
    (
        "blue_10_0",
        false,
        "#b9ddf1 #a6d0ea #94c2e1 #83b3d7 #75a6cc #6798c1 #598ab6 #4c7dab #42709e #376491 #2a5783",
    ),
    (
        "orange_blue_diverging_10_0",
        true,
        concat!(
            "#9e3d22 #ad4523 #bc4d23 #cb5522 #d95e21 #e76820 #ee7725 #f58a30 #fa9e3f #fdb053 #ffc171 ",
            "#d9d5c9 #9dcbe4 #8fc3e0 #80b6d9 #73a8d0 #669bc7 #5c91bf #5385b2 #487aa9 #3b6ea0 #306495 #2b5c8a",
        ),
    ),
    (
        "red_black_10_0",
        true,
        concat!(
            "#ae123a #bf193b #cf253d #dc3340 #e74445 #ef574c #f46a57 #f77b66 #fb8d75 #fc9d89 #feac9d ",
            "#d9d9d9 #c6c8c7 #b9bcbb #aaafaf #9ca3a5 #8e979a #818b90 #748087 #68747d #5e6974 #545e69 #49525e",
        ),
    ),
    (
        "tableau-blue",
        false,
        "#b4d4da #92cdde #77c3e0 #6bb3d7 #559ec9 #3a87b7 #287bb4 #1c6ead #1c5f9d #1f5288 #26456e",
    ),
];

fn named_ramp(name: &str) -> rfm_ir::visual::ColorScheme {
    use rfm_ir::visual::ColorScheme;

    let mut scheme = custom_ramp(&[]);
    let ColorScheme::Ramp {
        palette, diverging, ..
    } = &mut scheme
    else {
        unreachable!()
    };
    *palette = Some(name.to_owned());
    *diverging = None;
    scheme
}

#[test]
fn measured_palette_rows_are_pinned() {
    for (name, diverging, colors) in MEASURED_RAMPS {
        let (_, scale, codes) = with_measure_color(Some(named_ramp(name)), vec![]);
        let ramp = scale
            .and_then(|scale| scale.ramp)
            .unwrap_or_else(|| panic!("{name} has no concrete ramp: {codes:?}"));
        assert_eq!(ramp.diverging, diverging, "{name}");
        assert_eq!(
            ramp.colors,
            colors.split_whitespace().collect::<Vec<_>>(),
            "{name}"
        );
        assert!(codes.is_empty(), "{name}: {codes:?}");
    }
}

#[test]
fn measured_palette_uses_inline_ramp_settings() {
    use rfm_ir::app::Ramp;
    use rfm_ir::visual::ColorScheme;

    let (name, _, colors) = MEASURED_RAMPS[1];
    let scheme = |palette, colors, diverging| ColorScheme::Ramp {
        palette,
        colors,
        diverging,
        steps: Some(6),
        reversed: true,
        min: Some("-10".to_owned()),
        max: Some("12".to_owned()),
        center: Some("3".to_owned()),
        full_range: true,
        include_totals: true,
    };
    let (_, measured, codes) =
        with_measure_color(Some(scheme(Some(name.to_owned()), vec![], None)), vec![]);
    let (_, inline, _) = with_measure_color(
        Some(scheme(
            Some(name.to_owned()),
            colors.split_whitespace().map(str::to_owned).collect(),
            Some(true),
        )),
        vec![],
    );
    let ramp = measured.unwrap().ramp.unwrap();
    assert_eq!(Some(&ramp), inline.unwrap().ramp.as_ref());
    assert_eq!(
        ramp,
        Ramp {
            diverging: true,
            colors: colors.split_whitespace().rev().map(str::to_owned).collect(),
            min: Some(-10.0),
            max: Some(12.0),
            center: Some(3.0),
            full_range: true,
            steps: Some(6),
        }
    );
    assert_eq!(codes, ["ASM0112"]);
    let (_, authored, _) = with_measure_color(
        Some(scheme(
            Some(name.to_owned()),
            vec!["#abcdef".into(), "#dddddd".into(), "#123456".into()],
            Some(true),
        )),
        vec![],
    );
    assert_eq!(
        authored.unwrap().ramp.unwrap().colors,
        ["#123456", "#dddddd", "#abcdef"]
    );
}

#[test]
fn measured_palette_one_way_uses_inline_reversal_and_steps() {
    use rfm_ir::visual::ColorScheme;

    let (name, _, colors) = MEASURED_RAMPS[0];
    let scheme = |palette, colors, diverging| ColorScheme::Ramp {
        palette,
        colors,
        diverging,
        steps: Some(5),
        reversed: true,
        min: None,
        max: None,
        center: None,
        full_range: false,
        include_totals: false,
    };
    let (_, measured, _) =
        with_measure_color(Some(scheme(Some(name.to_owned()), vec![], None)), vec![]);
    let (_, inline, _) = with_measure_color(
        Some(scheme(
            None,
            colors.split_whitespace().map(str::to_owned).collect(),
            Some(false),
        )),
        vec![],
    );
    let ramp = measured.unwrap().ramp.unwrap();
    assert_eq!(Some(&ramp), inline.unwrap().ramp.as_ref());
    assert_eq!(ramp.steps, Some(5));
    assert_eq!(
        ramp.colors,
        colors.split_whitespace().rev().collect::<Vec<_>>()
    );
}

fn assert_measured_step_note(name: &str, expected: &str) {
    use rfm_ir::visual::ColorScheme;

    let mut scheme = named_ramp(name);
    let ColorScheme::Ramp { steps, .. } = &mut scheme else {
        unreachable!()
    };
    *steps = Some(6);
    let input = with_measure_color_layers(vec![Some(scheme)], vec![]);
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let notes: Vec<_> = input
        .diagnostics
        .iter()
        .filter(|d| d.node.as_ref() == Some(&sheet.id) && d.code.as_str() == "ASM0112")
        .collect();
    let [note] = notes.as_slice() else {
        panic!("expected one step note: {notes:?}");
    };
    assert_eq!(
        note.message
            .split_once(" on layer 0 ")
            .map(|(_, text)| text),
        Some(expected),
        "{}",
        note.message
    );
}

#[test]
fn measured_palette_two_sided_step_note() {
    assert_measured_step_note(
        "orange_blue_diverging_10_0",
        "sample the two halves of the ramp separately",
    );
}

#[test]
fn measured_palette_one_way_step_note() {
    assert_measured_step_note(
        "tableau-blue",
        "sample the ramp at equal intervals from its start to its end",
    );
}

#[test]
fn measured_palette_does_not_shadow_any_workbook_palette() {
    use rfm_ir::app::Ramp;
    use rfm_ir::workbook::style::ColorPalette;

    for (kind, written, expected) in [
        (
            "ordered-sequential",
            vec!["#abcdef", "#123456"],
            Some(false),
        ),
        (
            "ordered-diverging",
            vec!["#abcdef", "#dddddd", "#123456"],
            Some(true),
        ),
        ("regular", vec!["#abcdef", "#123456"], None),
        ("ordered-sequential", vec![], None),
        ("ordered-sequential", vec!["#abcdef", "invalid"], None),
    ] {
        // Compare with a synthetic name that cannot exist in the measured table.
        let run = |name: &str| {
            let palette = ColorPalette {
                name: Some(name.to_owned()),
                palette_type: Some(kind.to_owned()),
                custom: Some(true),
                colors: written.iter().map(|c| (*c).to_owned()).collect(),
            };
            let (_, scale, codes) = with_measure_color(Some(named_ramp(name)), vec![palette]);
            (scale.and_then(|s| s.ramp), codes)
        };
        let actual = run("tableau-blue");
        assert_eq!(
            actual.0,
            expected.map(|diverging| Ramp {
                diverging,
                colors: written.iter().map(|&color| color.to_owned()).collect(),
                ..Ramp::default()
            }),
            "{kind}"
        );
        assert_eq!(actual, run("Synthetic workbook palette"), "{kind}");
    }
}

fn palette_falls_back(name: &str) -> bool {
    use rfm_ir::app::ColorSpec;

    let (color, scale, codes) = with_measure_color(Some(named_ramp(name)), vec![]);
    codes == ["ASM0103"]
        && matches!(
            color,
            Some(ColorSpec::Field {
                continuous: true,
                ..
            })
        )
        && scale.is_none()
}

#[test]
fn measured_palette_name_matching_is_exact() {
    let wrong: Vec<_> = [
        " tableau-blue",
        "tableau-blue ",
        "tableau-blu",
        "x-tableau-blue",
        "tableau-blue-longer",
        "TABLEAU-blue",
    ]
    .into_iter()
    .filter(|name| !palette_falls_back(name))
    .collect();
    assert!(wrong.is_empty(), "expected fallback for {wrong:?}");
}

#[test]
fn measured_palette_leaves_the_unknown_name_fallback_intact() {
    assert!(palette_falls_back("unmeasured-palette"));
}

fn assert_first_declared_scale(schemes: [rfm_ir::visual::ColorScheme; 2], colors: &[&str]) {
    use rfm_ir::app::ColorSpec;

    let input = with_measure_color_layers(schemes.into_iter().map(Some).collect(), vec![]);
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let [a, b] = sheet.chart.as_ref().unwrap().layers.as_slice() else {
        panic!("expected two layers");
    };
    let scales: Vec<_> = input
        .scales
        .iter()
        .filter(|s| s.sheet == sheet.id)
        .collect();
    let [scale] = scales.as_slice() else {
        panic!("expected one scale");
    };
    assert_eq!(scale.ramp.as_ref().unwrap().colors, colors);
    for layer in [a, b] {
        assert!(
            matches!(&layer.color, Some(ColorSpec::Ramp { scale: name }) if name == &scale.name)
        );
    }
}

#[test]
fn measured_palette_keeps_the_first_declared_scale_for_two_layers() {
    let colors = ["#ff0000", "#ffffff", "#0000ff"];
    assert_first_declared_scale([custom_ramp(&colors), named_ramp("tableau-blue")], &colors);
}

#[test]
fn measured_palette_first_keeps_its_scale_for_the_authored_layer() {
    let (name, _, colors) = MEASURED_RAMPS[3];
    assert_first_declared_scale(
        [
            named_ramp(name),
            custom_ramp(&["#ff0000", "#ffffff", "#0000ff"]),
        ],
        &colors.split_whitespace().collect::<Vec<_>>(),
    );
}

#[test]
fn measured_palette_mark_and_legend_name_the_same_scale() {
    use rfm_ir::app::{ColorSpec, LegendChannel};

    let (mut prepared, capture) = prepare();
    let name = "Segment Shapes";
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == name)
        .unwrap();
    plan.layers[0].color.as_mut().unwrap().scheme = Some(named_ramp("tableau-blue"));
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input.sheets.iter().find(|s| s.name == name).unwrap();
    let Some(ColorSpec::Ramp { scale }) = &sheet.chart.as_ref().unwrap().layers[0].color else {
        panic!("mark has no ramp");
    };
    let tab = input.dashboards.iter().find(|p| p.name == name).unwrap();
    let legends: Vec<_> = tab
        .zones
        .iter()
        .filter_map(|z| match &z.content {
            ZoneRender::Legend {
                channel: LegendChannel::Color,
                scale,
                ..
            } => Some(scale),
            _ => None,
        })
        .collect();
    assert_eq!(legends, [scale]);
    let color_scale = input.scales.iter().find(|s| &s.name == scale).unwrap();
    assert_eq!(
        color_scale.ramp.as_ref().unwrap().colors,
        MEASURED_RAMPS[3].2.split_whitespace().collect::<Vec<_>>()
    );
}

/// The golden input with the bar chart's reference lines changed by `change`: its sheet and the
/// codes raised.
fn with_references(
    change: impl FnOnce(&mut Vec<rfm_ir::visual::ReferenceLinePlan>),
) -> (rfm_ir::app::SheetModule, Vec<String>) {
    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales by Region")
        .unwrap();
    change(&mut plan.reference_lines);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap()
        .clone();
    let codes = input
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("reference"))
        .map(|d| d.code.as_str().to_owned())
        .collect();
    (sheet, codes)
}

#[test]
fn reference_lines_and_bands_are_drawn_with_their_format() {
    use rfm_ir::app::{LinePattern, ReferenceFunction, ReferenceSpec, ReferenceValueSpec};

    let (sheet, codes) = with_references(|_| {});
    let references = &sheet.chart.as_ref().expect("the sheet is drawn").references;
    let [
        ReferenceSpec::Line { value, line, .. },
        ReferenceSpec::Band {
            from,
            to,
            fill,
            edges,
            ..
        },
    ] = &references[..]
    else {
        panic!("{references:?}");
    };
    assert!(matches!(
        value,
        ReferenceValueSpec::Aggregate { function: ReferenceFunction::Average, field } if field == "sales"
    ));
    assert_eq!(line.pattern, Some(LinePattern::Dotted));
    assert_eq!(line.width, Some(2.0));
    assert!(matches!(
        (from, to),
        (
            ReferenceValueSpec::Aggregate {
                function: ReferenceFunction::Minimum,
                ..
            },
            ReferenceValueSpec::Aggregate {
                function: ReferenceFunction::Maximum,
                ..
            }
        )
    ));
    assert_eq!(fill.as_deref(), Some("#e6e6e6"));
    assert_eq!(
        edges.as_ref().and_then(|e| e.pattern),
        Some(LinePattern::Dashed)
    );
    // The line's dashes are Tableau's at 1 px, not scaled to its 2 px; neither has a tooltip.
    assert_eq!(codes, ["ASM0111"]);
}

#[test]
fn a_reference_at_a_median_is_drawn() {
    use rfm_ir::app::{ReferenceFunction, ReferenceSpec, ReferenceValueSpec};
    use rfm_ir::visual::{ReferenceAggregate, ReferenceValue};

    let (sheet, _) = with_references(|lines| {
        let ReferenceValue::Aggregate { field, .. } = &lines[0].value else {
            panic!("{:?}", lines[0].value);
        };
        lines[0].value = ReferenceValue::Aggregate {
            function: ReferenceAggregate::Median,
            field: field.clone(),
        };
    });
    let references = &sheet.chart.as_ref().expect("the sheet is drawn").references;
    assert!(
        matches!(
            &references[0],
            ReferenceSpec::Line {
                value: ReferenceValueSpec::Aggregate { function: ReferenceFunction::Median, field },
                ..
            } if field == "sales"
        ),
        "{references:?}"
    );
}

#[test]
fn a_reference_at_a_parameter_follows_its_app_input() {
    use rfm_ir::app::{Construct, ReferenceSpec, ReferenceValueSpec};
    use rfm_ir::visual::{ReferenceAggregate, ReferenceValue};

    let at = |parameter: &'static str, aggregate: bool| {
        move |lines: &mut Vec<rfm_ir::visual::ReferenceLinePlan>| {
            let ReferenceValue::Aggregate { field, .. } = &lines[0].value else {
                panic!("{:?}", lines[0].value);
            };
            let mut field = field.clone();
            field.field = rfm_ir::NodeId::parse(parameter).unwrap();
            lines[0].value = if aggregate {
                ReferenceValue::Aggregate {
                    function: ReferenceAggregate::Min,
                    field,
                }
            } else {
                ReferenceValue::Parameter { field }
            };
        }
    };
    // Tableau writes a line at a parameter as an aggregate of it, which is its value.
    for aggregate in [true, false] {
        let (sheet, _) = with_references(at("fld:Parameters/Parameter 2", aggregate));
        let references = &sheet.chart.as_ref().expect("the sheet is drawn").references;
        assert!(
            matches!(
                &references[0],
                ReferenceSpec::Line { value: ReferenceValueSpec::Parameter { input }, .. } if input == "asOf"
            ),
            "{references:?}"
        );
    }
    // A string parameter is no value on an axis.
    let (sheet, _) = with_references(at("fld:Parameters/Parameter 1", true));
    assert!(sheet.chart.is_none());
    assert!(
        sheet
            .blockers
            .iter()
            .any(|b| b.construct == Construct::ReferenceLine
                && b.detail.contains("no number or date")),
        "{:?}",
        sheet.blockers
    );
}

#[test]
fn a_parameter_a_reference_line_is_drawn_at_is_an_input_whether_or_not_a_page_follows_it() {
    use rfm_ir::app::{ReferenceSpec, ReferenceValueSpec};
    use rfm_ir::visual::ReferenceValue;

    let tab = "<column caption='Tab' datatype='integer' name='[Tab]' param-domain-type='list' \
         role='measure' type='quantitative' value='1'><calculation class='tableau' formula='1'/>\
         <members><member value='1'/><member value='2'/></members></column></datasource>";
    let test = |value: u8| {
        format!(
            "<column datatype='boolean' name='[Tab {value}]'><calculation class='tableau' \
             formula='[Parameters].[Tab] = {value}'/></column>"
        )
    };
    let tests = test(1) + &test(2) + "<column caption='Region'";
    let zones = text_at(201, HERE, false) + &text_at(202, HERE, true);
    let drivers = [
        (21, 201, "[federated.golden].[Tab 1]"),
        (21, 202, "[federated.golden].[Tab 2]"),
    ];
    let build = |drivers: &[(u8, u16, &str)], actions: &str| {
        let workbook = workbook_with_click_panels(&zones, drivers, actions)
            .replacen("</datasource>", tab, 1)
            .replacen("<column caption='Region'", &tests, 1);
        let (mut prepared, capture) = prepare_twb(workbook);
        // Only the drawing reads the parameter here, as for a chart whose query is refused: a
        // planned query has a column of its own for the parameter of a reference line.
        let mut sheets = prepared.visual.worksheets.iter_mut();
        let sheet = sheets.find(|w| w.name == "Sales by Region").unwrap();
        let ReferenceValue::Aggregate { field, .. } = &mut sheet.reference_lines[0].value else {
            panic!("the line is at no aggregate");
        };
        field.field = rfm_ir::NodeId::parse("fld:Parameters/Tab").unwrap();
        let data = data(&prepared);
        rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data))
    };
    let inputs = |app: &AppInput| serde_json::to_value(&app.inputs).unwrap();
    let click = PICK_REGION
        .replace("[Parameter 1]'", "[Tab]'")
        .replace("'attr'", "'count'");
    for (actions, followed) in [("</actions>", 0), (click.as_str(), 2)] {
        let app = build(&drivers, actions);
        assert_eq!(followed_in(&app, "Overview").len(), followed);
        assert_eq!(visibility_warnings(&app).is_empty(), followed > 0);
        let sheet = app.sheets.iter().find(|s| s.name == "Sales by Region");
        let chart = sheet.and_then(|s| s.chart.as_ref());
        let references = &chart.expect("the sheet is drawn").references;
        assert!(
            matches!(
                &references[0],
                ReferenceSpec::Line { value: ReferenceValueSpec::Parameter { input }, .. } if input == "tab"
            ),
            "{references:?}"
        );
        assert_eq!(inputs(&app), inputs(&build(&[], actions)));
    }
}

/// The golden input, planned with its queries, after `change` to the lines of the sheet `name`. The
/// first of them is a copy of the bar chart's average line, on the sheet's own column axis. Returns
/// the sheet and the codes that speak of a reference.
fn with_planned_references(
    name: &str,
    change: impl FnOnce(&mut Vec<rfm_ir::visual::ReferenceLinePlan>),
) -> (rfm_ir::app::SheetModule, Vec<String>) {
    let (mut prepared, capture) = prepare();
    let sheets = &mut prepared.visual.worksheets;
    let bars = sheets.iter().find(|w| w.name == "Sales by Region");
    let mut line = bars.unwrap().reference_lines[0].clone();
    let plan = sheets.iter_mut().find(|w| w.name == name).unwrap();
    line.axis = Some(plan.table.columns.slots[0].axes[0].field.clone());
    if !plan.reference_lines.is_empty() {
        plan.reference_lines.remove(0);
    }
    plan.reference_lines.insert(0, line);
    change(&mut plan.reference_lines);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let sheet = input.sheets.iter().find(|s| s.name == name).unwrap();
    let codes = input
        .diagnostics
        .iter()
        .filter(|d| d.node.as_ref() == Some(&sheet.id))
        .filter(|d| d.message.contains("reference line") || d.message.contains("reference band"))
        .map(|d| d.code.as_str().to_owned())
        .collect();
    let left_out = |d: &&rfm_ir::Diagnostic| d.code.as_str() == "ASM0119";
    for note in input.diagnostics.iter().filter(left_out) {
        assert_eq!(note.severity, rfm_ir::Severity::Warning);
        assert_eq!(note.support, Some(rfm_ir::SupportLevel::Unsupported));
        let names = |o: &Blocker| note.message.ends_with(&o.detail);
        assert!(sheet.omissions.iter().any(names), "{}", note.message);
    }
    (sheet.clone(), codes)
}

/// Puts a line at the constant, or at the total of the field it is at.
fn place(line: &mut rfm_ir::visual::ReferenceLinePlan, constant: Option<&str>) {
    use rfm_ir::visual::{ReferenceAggregate, ReferenceValue};

    line.value = match (&line.value, constant) {
        (_, Some(value)) => ReferenceValue::Constant {
            value: value.to_owned(),
        },
        (ReferenceValue::Aggregate { field, .. }, None) => ReferenceValue::Aggregate {
            function: ReferenceAggregate::Total,
            field: field.clone(),
        },
        (other, None) => panic!("{other:?}"),
    };
}

/// The details of the reference lines a sheet is drawn without.
fn lines_left_out(sheet: &rfm_ir::app::SheetModule) -> Vec<&str> {
    let omissions = sheet.omissions.iter();
    omissions
        .filter(|o| o.construct == Construct::ReferenceLine)
        .map(|o| o.detail.as_str())
        .collect()
}

#[test]
fn a_chart_with_a_query_is_drawn_without_a_line_at_a_total_or_a_date_and_says_so() {
    let cases = [
        ("Sales by Region", None, "at a total", 1),
        ("Monthly Sales", Some("#2024-01-01#"), "2024-01-01#", 0),
        // As Tableau writes a date in a workbook.
        ("Monthly Sales", Some("#2024-01-01 00:00:00#"), "00#", 0),
    ];
    for (name, constant, at, drawn) in cases {
        let (sheet, codes) = with_planned_references(name, |l| place(&mut l[0], constant));
        assert!(sheet.blockers.is_empty(), "{name}: {:?}", sheet.blockers);
        // The other lines and bands stay; nothing stands in the place of this one.
        let chart = sheet.chart.as_ref().expect("the sheet is drawn");
        assert!(!chart.layers.is_empty(), "{name}: no marks");
        let references = &chart.references;
        assert_eq!(references.len(), drawn, "{name}: {references:?}");
        if drawn == 1 {
            assert!(matches!(
                references[..],
                [rfm_ir::app::ReferenceSpec::Band { .. }]
            ));
        }
        let left_out = lines_left_out(&sheet);
        assert!(
            matches!(left_out[..], [line] if line.contains(at)),
            "{name}: {left_out:?}"
        );
        // Not the note on its dashes: it has none.
        assert_eq!(codes, ["ASM0119"], "{name}");
    }
    // The line that is drawn keeps its note.
    let (sheet, codes) = with_planned_references("Sales by Region", |l| {
        l.extend([l[0].clone(), l[0].clone()]);
        place(&mut l[3], None);
        place(&mut l[4], None);
    });
    assert!(
        sheet.chart.is_some(),
        "two such lines: {:?}",
        sheet.blockers
    );
    assert_eq!(lines_left_out(&sheet).len(), 2);
    assert_eq!(codes, ["ASM0111", "ASM0119", "ASM0119"]);
}

/// The golden input after `change` to the bar chart's worksheet in the workbook, planned again, with
/// its queries if `query`. Returns the sheet and the codes that speak of a reference.
fn with_changed_worksheet(
    query: bool,
    change: impl FnOnce(&mut rfm_ir::workbook::Worksheet),
) -> (rfm_ir::app::SheetModule, Vec<String>) {
    change_worksheet(prepare(), query, change)
}

fn change_worksheet(
    (mut prepared, capture): (rfm_assemble::stages::Prepared, OracleCapture),
    query: bool,
    change: impl FnOnce(&mut rfm_ir::workbook::Worksheet),
) -> (rfm_ir::app::SheetModule, Vec<String>) {
    let mut worksheets = prepared.workbook.worksheets.iter_mut();
    change(worksheets.find(|w| w.name == "Sales by Region").unwrap());
    prepared.visual = rfm_visual::plan(&prepared.workbook, &prepared.model, Some(&capture));
    let data = data(&prepared);
    let inputs = prepared.inputs(Some(&capture));
    let input = rfm_assemble::build(&if query {
        inputs.with_data(&data)
    } else {
        inputs
    });
    let mut sheets = input.sheets.iter();
    let sheet = sheets.find(|s| s.name == "Sales by Region").unwrap();
    assert_eq!(input.query(&sheet.query).unwrap().dax.is_some(), query);
    let codes = input
        .diagnostics
        .iter()
        .filter(|d| d.node.as_ref() == Some(&sheet.id))
        .filter(|d| d.message.contains("reference line") || d.message.contains("reference band"))
        .map(|d| d.code.as_str().to_owned())
        .collect();
    (sheet.clone(), codes)
}

/// The bar chart's lines in the workbook: an average, then the two edges of a band.
fn workbook_lines(
    worksheet: &mut rfm_ir::workbook::Worksheet,
) -> &mut Vec<rfm_ir::workbook::worksheet::ReferenceLine> {
    let mut panes = worksheet.panes.iter_mut().map(|p| &mut p.reference_lines);
    panes.find(|lines| !lines.is_empty()).unwrap()
}

#[test]
fn a_line_the_plan_leaves_out_is_said_with_or_without_a_query() {
    use rfm_ir::app::ReferenceSpec;
    use rfm_ir::workbook::worksheet::ReferenceLine;
    use rfm_ir::workbook::{FieldRef, ReferenceLineFormula};

    type Change = fn(&mut ReferenceLine);
    // Each reason for which the plan leaves a line out.
    let reasons: [(&str, Change); 6] = [
        ("stdev", |l| {
            l.formula = Some(ReferenceLineFormula::Unknown("stdev".to_owned()));
        }),
        ("no formula", |l| l.formula = None),
        ("constant", |l| {
            l.formula = Some(ReferenceLineFormula::Constant);
        }),
        ("constant", |l| {
            l.formula = Some(ReferenceLineFormula::Constant);
            l.value_field = Some(FieldRef::new(Some("Parameters"), "[Absent]"));
        }),
        ("average", |l| {
            l.value_field = None;
            l.axis = None;
        }),
        ("average", |l| {
            l.value_field = Some(FieldRef::new(None, "[Absent]"));
        }),
    ];
    for (formula, change) in reasons {
        for query in [false, true] {
            let (sheet, codes) =
                with_changed_worksheet(query, |w| change(&mut workbook_lines(w)[0]));
            assert!(sheet.blockers.is_empty(), "{formula}: {:?}", sheet.blockers);
            // The marks and the band stay; nothing stands in the place of the line.
            let chart = sheet.chart.as_ref().expect("the sheet is drawn");
            assert!(!chart.layers.is_empty(), "{formula}: no marks");
            assert!(
                matches!(chart.references[..], [ReferenceSpec::Band { .. }]),
                "{formula}: {:?}",
                chart.references
            );
            let line = format!("reference line 1 of pane 1 ({formula}), which is not planned");
            assert_eq!(lines_left_out(&sheet), [line], "query: {query}");
            assert_eq!(codes, ["ASM0119"], "{formula}");
        }
    }
}

#[test]
fn a_line_the_plan_leaves_out_makes_a_placeholder_only_when_it_is_not_shown() {
    use rfm_ir::workbook::ReferenceLineFormula;

    // The element whose stroke is off, the label, a shading, and whether the sheet is drawn.
    let cases = [
        (None, Some("none"), true, true),
        (Some("refband"), Some("value"), false, true),
        (Some("refband"), None, false, true),
        (Some("refband"), Some("custom"), false, true),
        (Some("refband"), Some("none"), false, false),
        (Some("refband"), Some("none"), true, false),
        (Some("refline"), Some("none"), false, false),
    ];
    for case in cases {
        let (off, label, shading, drawn) = case;
        for query in [false, true] {
            let (sheet, codes) = with_changed_worksheet(query, |w| {
                let line = &mut workbook_lines(w)[0];
                line.formula = Some(ReferenceLineFormula::Unknown("stdev".to_owned()));
                line.label_type = label.map(str::to_owned);
                let id = line.line_id.clone();
                let stroke = off.map(|element| (element, "line-visibility", "off"));
                let fill = shading.then_some(("refband", "fill-color", "#f5f5f5"));
                for (element, attr, value) in stroke.into_iter().chain(fill) {
                    let mut rules = w.style.iter_mut();
                    let rule = rules.find(|r| r.element == element).unwrap();
                    let mut format = rule.formats[0].clone();
                    format.attr = attr.to_owned();
                    format.format_id.clone_from(&id);
                    format.value = Some(value.to_owned());
                    rule.formats.push(format);
                }
            });
            assert_eq!(sheet.chart.is_some(), drawn, "{case:?}");
            assert_eq!(lines_left_out(&sheet).len(), usize::from(drawn), "{case:?}");
            let code = if drawn { "ASM0119" } else { "ASM0102" };
            assert_eq!(codes, [code], "{case:?}");
            let reasons: Vec<&str> = sheet.blockers.iter().map(|b| b.detail.as_str()).collect();
            let line = "reference line 1 of pane 1 (stdev), which is not planned";
            assert_eq!(reasons, if drawn { vec![] } else { vec![line] }, "{case:?}");
        }
    }
}

#[test]
fn every_line_the_plan_leaves_out_counts_beside_the_lines_it_keeps() {
    use rfm_ir::app::ReferenceSpec;
    use rfm_ir::workbook::ReferenceLineFormula;

    let unknown = |formula: &str| Some(ReferenceLineFormula::Unknown(formula.to_owned()));
    let lost = [
        "reference line 2 of pane 1 (quantiles), which is not planned",
        "reference line 3 of pane 1 (percentile), which is not planned",
    ];
    // Both edges of the band: the average stays, with its note.
    let (sheet, codes) = with_changed_worksheet(false, |w| {
        let lines = workbook_lines(w);
        lines[1].formula = unknown("quantiles");
        lines[2].formula = unknown("percentile");
    });
    let references = &sheet.chart.as_ref().expect("the sheet is drawn").references;
    assert!(matches!(references[..], [ReferenceSpec::Line { .. }]));
    assert_eq!(lines_left_out(&sheet), lost);
    assert_eq!(codes, ["ASM0111", "ASM0119", "ASM0119"]);

    // Beside a line at a total, which alone needs a query.
    for query in [false, true] {
        let (sheet, _) = with_changed_worksheet(query, |w| {
            let lines = workbook_lines(w);
            lines[0].formula = Some(ReferenceLineFormula::Total);
            lines[1].formula = unknown("quantiles");
            lines[2].formula = unknown("percentile");
        });
        assert_eq!(sheet.chart.is_some(), query);
        let left_out = lines_left_out(&sheet);
        assert_eq!(left_out.len(), if query { 3 } else { 0 }, "{left_out:?}");
        assert!(!query || left_out[1..] == lost, "{left_out:?}");
        assert_eq!(sheet.blockers.len(), usize::from(!query));
        assert!(sheet.blockers.iter().all(|b| !lost.contains(&&*b.detail)));
    }

    // One edge: its partner blocks the sheet as before, and the lost edge is not named.
    let (sheet, codes) = with_changed_worksheet(true, |w| {
        workbook_lines(w)[2].formula = unknown("percentile");
    });
    assert!(sheet.chart.is_none() && lines_left_out(&sheet).is_empty());
    assert_eq!(sheet.blockers.len(), 1, "{:?}", sheet.blockers);
    assert!(!codes.iter().any(|code| code == "ASM0119"), "{codes:?}");

    // In a second pane, each is named by its place there.
    let (sheet, _) = with_changed_worksheet(false, |w| {
        let mut pane = w.panes[0].clone();
        pane.reference_lines.remove(0);
        pane.reference_lines[0].formula = unknown("quantiles");
        pane.reference_lines[1].formula = unknown("percentile");
        w.panes[0].reference_lines.truncate(1);
        w.panes.push(pane);
    });
    let places = [
        "reference line 1 of pane 2 (quantiles), which is not planned",
        "reference line 2 of pane 2 (percentile), which is not planned",
    ];
    assert_eq!(lines_left_out(&sheet), places, "{:?}", sheet.blockers);
}

/// Writes a `line-visibility` for `element` in the worksheet's style: for the line `id`, or for all.
fn set_stroke(
    worksheet: &mut rfm_ir::workbook::Worksheet,
    element: &str,
    id: Option<&str>,
    value: &str,
) {
    let mut rules = worksheet.style.iter_mut();
    let rule = rules.find(|r| r.element == element).unwrap();
    let mut format = rule.formats[0].clone();
    format.attr = "line-visibility".to_owned();
    format.format_id = id.map(str::to_owned);
    format.value = Some(value.to_owned());
    rule.formats.push(format);
}

#[test]
fn the_stroke_of_a_line_left_out_is_read_where_tableau_keys_it() {
    use rfm_ir::workbook::ReferenceLineFormula;

    let own = Some("refline0");
    // The line, the stroke of its band's rule, that of the line's rule with the id the rule names,
    // and whether the sheet is drawn. No label is shown.
    let cases = [
        ("stdev", Some("on"), Some((own, "off")), true),
        ("stdev", Some("off"), Some((own, "on")), false),
        ("stdev", None, Some((None, "off")), false),
        // A line with a known formula has no distribution's band: what its rule says is stale.
        ("constant", Some("on"), Some((own, "off")), false),
        ("constant", Some("off"), Some((own, "on")), true),
        ("constant", Some("off"), None, true),
    ];
    for case in cases {
        let (formula, band, line, drawn) = case;
        let (sheet, _) = with_changed_worksheet(false, |w| {
            workbook_lines(w)[0].formula = Some(match formula {
                "constant" => ReferenceLineFormula::Constant,
                other => ReferenceLineFormula::Unknown(other.to_owned()),
            });
            if let Some(value) = band {
                set_stroke(w, "refband", own, value);
            }
            if let Some((id, value)) = line {
                set_stroke(w, "refline", id, value);
            }
        });
        assert_eq!(sheet.chart.is_some(), drawn, "{case:?}");
        assert_eq!(lines_left_out(&sheet).len(), usize::from(drawn), "{case:?}");
    }

    // The edges of a band are read by the band, whatever their formula.
    let (sheet, _) = with_changed_worksheet(false, |w| {
        set_stroke(w, "refband", Some("refline1"), "on");
        set_stroke(w, "refline", Some("refline1"), "off");
        for edge in &mut workbook_lines(w)[1..] {
            edge.formula = Some(ReferenceLineFormula::Constant);
        }
    });
    assert_eq!(lines_left_out(&sheet).len(), 2, "{:?}", sheet.blockers);
}

#[test]
fn each_line_left_out_that_is_not_shown_stands_in_the_way_and_is_named() {
    use rfm_ir::workbook::ReferenceLineFormula;

    let unknown = |formula: &str| Some(ReferenceLineFormula::Unknown(formula.to_owned()));
    let [first, second] = [
        "reference line 1 of pane 1 (stdev), which is not planned",
        "reference line 2 of pane 1 (quantiles), which is not planned",
    ];
    let edge = "reference band 0, whose other edge is not planned";
    // The lines that are not shown, whether the last edge is planned, and what is in the way.
    let cases: [(&[&str], bool, &[&str]); 3] = [
        (&["refline1"], false, &[second]),
        (&["refline0", "refline1"], false, &[first, second]),
        (&["refline0"], true, &[edge, first]),
    ];
    for (hidden, planned, expected) in cases {
        let (sheet, codes) = with_changed_worksheet(true, |w| {
            for id in hidden {
                set_stroke(w, "refband", Some(id), "off");
            }
            let lines = workbook_lines(w);
            lines[0].formula = unknown("stdev");
            lines[1].formula = unknown("quantiles");
            if !planned {
                lines[2].formula = unknown("percentile");
            }
        });
        assert!(sheet.chart.is_none() && lines_left_out(&sheet).is_empty());
        let blockers = sheet.blockers.iter();
        let reasons: Vec<_> = blockers.map(|b| (b.construct, b.detail.as_str())).collect();
        let expected: Vec<_> = expected
            .iter()
            .map(|detail| (Construct::ReferenceLine, *detail))
            .collect();
        assert_eq!(reasons, expected);
        assert_eq!(codes, ["ASM0102"]);
    }
}

#[test]
fn a_box_plot_is_left_out_by_name_whatever_the_style_of_a_line_says() {
    use rfm_ir::app::ReferenceSpec;
    use rfm_ir::workbook::ReferenceLineFormula;

    type Change = fn(&mut rfm_ir::workbook::Worksheet);
    // As Tableau writes one: the average of the bar chart, whose label is off.
    let average = "formula='average' id='refline0'";
    let boxed = format!("boxplot-mark-exclusion='false' boxplot-whisker-type='minmax' {average}");
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    assert_eq!(twb.matches(average).count(), 1);
    let twb = twb.replace(average, &boxed);
    let [named, second, third] = [
        "box plot (reference line 1 of pane 1), which is not planned",
        "reference line 2 of pane 1 (quantiles), which is not planned",
        "reference line 3 of pane 1 (percentile), which is not planned",
    ];
    // A change, what the sheet is drawn without, and the bands it keeps.
    let cases: [(Change, &[&str], usize); 5] = [
        (|_| (), &[named], 1),
        (|w| workbook_lines(w)[0].formula = None, &[named], 1),
        (
            |w| set_stroke(w, "refline", Some("refline0"), "off"),
            &[named],
            1,
        ),
        (
            |w| {
                let unknown = |formula: &str| ReferenceLineFormula::Unknown(formula.to_owned());
                workbook_lines(w)[1].formula = Some(unknown("quantiles"));
                workbook_lines(w)[2].formula = Some(unknown("percentile"));
            },
            &[named, second, third],
            0,
        ),
        // Last in a second pane: named by its place there.
        (
            |w| {
                let mut pane = w.panes[0].clone();
                pane.reference_lines.rotate_left(1);
                workbook_lines(w).clear();
                w.panes.push(pane);
            },
            &["box plot (reference line 3 of pane 2), which is not planned"],
            1,
        ),
    ];
    for (change, left_out, bands) in cases {
        for query in [false, true] {
            let (sheet, codes) = change_worksheet(prepare_twb(twb.clone()), query, change);
            assert!(sheet.blockers.is_empty(), "{:?}", sheet.blockers);
            assert_eq!(lines_left_out(&sheet), left_out, "query: {query}");
            assert_eq!(codes, vec!["ASM0119"; left_out.len()]);
            let references = &sheet.chart.as_ref().expect("the sheet is drawn").references;
            let mut kept = references.iter();
            assert!(kept.all(|r| matches!(r, ReferenceSpec::Band { .. })));
            assert_eq!(references.len(), bands);
        }
    }

    // As an edge of a band it leaves half a band, which blocks the sheet.
    let (sheet, _) = change_worksheet(prepare_twb(twb.clone()), false, |w| {
        let lines = workbook_lines(w);
        lines[2].box_plot = lines[0].box_plot.take();
    });
    assert!(sheet.chart.is_none() && lines_left_out(&sheet).is_empty());

    // Without an axis it is not missing.
    let (sheet, codes) = change_worksheet(prepare_twb(twb), true, |w| {
        w.cols.text.clear();
        w.cols.expr = None;
        workbook_lines(w).truncate(1);
    });
    assert!(sheet.chart.is_some(), "{:?}", sheet.blockers);
    assert!(lines_left_out(&sheet).is_empty() && codes.is_empty());
}

#[test]
fn a_sheet_without_an_axis_lacks_no_line() {
    use rfm_ir::workbook::ReferenceLineFormula;

    // The workbook keeps a line whose axis is gone, as on a value card: Tableau draws none.
    for hidden in [false, true] {
        let (sheet, codes) = with_changed_worksheet(true, |w| {
            if hidden {
                set_stroke(w, "refband", Some("refline0"), "off");
            }
            w.cols.text.clear();
            w.cols.expr = None;
            let lines = workbook_lines(w);
            lines.truncate(1);
            lines[0].formula = Some(ReferenceLineFormula::Unknown("stdev".to_owned()));
        });
        assert!(sheet.chart.is_some(), "{:?}", sheet.blockers);
        assert!(lines_left_out(&sheet).is_empty(), "{:?}", sheet.omissions);
        assert!(codes.is_empty(), "{codes:?}");
    }

    // An axis on the rows is one.
    let (sheet, _) = with_changed_worksheet(true, |w| {
        std::mem::swap(&mut w.rows, &mut w.cols);
        let lines = workbook_lines(w);
        lines.truncate(1);
        lines[0].formula = Some(ReferenceLineFormula::Unknown("stdev".to_owned()));
    });
    assert_eq!(lines_left_out(&sheet).len(), 1, "{:?}", sheet.blockers);
}

#[test]
fn a_sheet_stays_a_placeholder_when_more_than_a_line_at_a_total_or_a_date_is_in_the_way() {
    type Change = fn(&mut Vec<rfm_ir::visual::ReferenceLinePlan>);
    let cases: [(&str, &str, Change); 12] = [
        ("Sales by Region", "a line with a visible fill", |l| {
            place(&mut l[0], None);
            l[0].style.fill_above = Some("#ff0000".to_owned());
        }),
        ("Sales by Region", "a visible fill below the line", |l| {
            place(&mut l[0], None);
            l[0].style.fill_below = Some("#ff0000".to_owned());
        }),
        ("Monthly Sales", "an average no query returns", |_| ()),
        ("Monthly Sales", "a field that is no parameter", |l| {
            let field = l[0].axis.clone().unwrap();
            l[0].value = rfm_ir::visual::ReferenceValue::Parameter { field };
        }),
        ("Sales by Region", "a line only the scale shows", |l| {
            place(&mut l[0], None);
            l[0].style.line_visible = Some(false);
            l[0].label = Some("none".to_owned());
        }),
        ("Sales by Region", "a line that is a band's edge", |l| {
            place(&mut l[0], None);
            l[1].band_with = Some(l[0].id.clone());
        }),
        ("Sales by Region", "a band", |l| place(&mut l[1], None)),
        ("Sales by Region", "another obstacle", |l| {
            place(&mut l[0], None);
            l.pop();
        }),
        ("Sales by Region", "no axis", |l| {
            place(&mut l[0], None);
            l[0].axis = None;
        }),
        ("Sales by Region", "a date on a number axis", |l| {
            place(&mut l[0], Some("#2024-01-01#"));
        }),
        ("Monthly Sales", "a date that is no day", |l| {
            place(&mut l[0], Some("#2024-13-01#"));
        }),
        ("Monthly Sales", "a date-time with invalid text", |l| {
            place(&mut l[0], Some("#2024-01-01 00:00:00.bad#"));
        }),
    ];
    for (name, case, change) in cases {
        let (sheet, codes) = with_planned_references(name, change);
        assert!(sheet.chart.is_none(), "{case}: the sheet is a placeholder");
        assert!(lines_left_out(&sheet).is_empty(), "{case}");
        let has = |code: &str| codes.iter().any(|c| c == code);
        // The notes on the form of the line stay with the placeholder, as before.
        assert!(has("ASM0102") && has("ASM0111"), "{case}: {codes:?}");
        assert!(!has("ASM0119"), "{case}: {codes:?}");
    }
}

#[test]
fn a_line_at_a_total_does_not_hide_an_obstacle_that_is_no_reference() {
    use rfm_ir::visual::{Channel, ChannelBinding};

    let (mut prepared, capture) = prepare();
    let sheets = &mut prepared.visual.worksheets;
    let bars = sheets.iter_mut().find(|w| w.name == "Sales by Region");
    let plan = bars.unwrap();
    place(&mut plan.reference_lines[0], None);
    // A second color field, which the chart cannot draw.
    for mut field in [
        plan.table.columns.slots[0].axes[0].field.clone(),
        plan.table.rows.headers[0].field.clone(),
    ] {
        field.continuous = false;
        plan.layers[0].channels.push(ChannelBinding {
            channel: Channel::Color,
            field,
        });
    }
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let mut sheets = input.sheets.iter();
    let sheet = sheets.find(|s| s.name == "Sales by Region").unwrap();
    let constructs: Vec<Construct> = sheet.blockers.iter().map(|b| b.construct).collect();
    assert_eq!(
        constructs,
        [Construct::ReferenceLine, Construct::ColorCombination]
    );
    assert!(sheet.chart.is_none(), "the sheet is a placeholder");
    assert!(lines_left_out(sheet).is_empty());
}

#[test]
fn a_reference_the_chart_cannot_compute_blocks_the_sheet_and_says_why() {
    use rfm_ir::app::Construct;
    use rfm_ir::visual::{ReferenceAggregate, ReferenceValue};

    let aggregate = |function| {
        move |lines: &mut Vec<rfm_ir::visual::ReferenceLinePlan>| {
            let ReferenceValue::Aggregate { field, .. } = &lines[0].value else {
                panic!("{:?}", lines[0].value);
            };
            lines[0].value = ReferenceValue::Aggregate {
                function,
                field: field.clone(),
            };
        }
    };
    type Change = Box<dyn FnOnce(&mut Vec<rfm_ir::visual::ReferenceLinePlan>)>;
    let cases: [(&str, Change); 4] = [
        ("total", Box::new(aggregate(ReferenceAggregate::Total))),
        (
            "not a number",
            Box::new(|lines: &mut Vec<rfm_ir::visual::ReferenceLinePlan>| {
                lines[0].value = ReferenceValue::Constant {
                    value: "#2024-01-01#".to_owned(),
                };
            }),
        ),
        (
            "parameter",
            Box::new(|lines: &mut Vec<rfm_ir::visual::ReferenceLinePlan>| {
                let field = lines[0].axis.clone().unwrap();
                lines[0].value = ReferenceValue::Parameter { field };
            }),
        ),
        (
            "other edge",
            Box::new(|lines: &mut Vec<rfm_ir::visual::ReferenceLinePlan>| {
                lines.pop();
            }),
        ),
    ];
    for (reason, change) in cases {
        let (sheet, _) = with_references(change);
        assert!(
            sheet.chart.is_none(),
            "{reason}: the sheet is a placeholder"
        );
        let blocker = sheet
            .blockers
            .iter()
            .find(|b| b.construct == Construct::ReferenceLine)
            .unwrap_or_else(|| panic!("{reason}: {:?}", sheet.blockers));
        assert!(
            blocker.detail.contains(reason),
            "{reason}: {}",
            blocker.detail
        );
    }
}

#[test]
fn a_polygon_draws_as_a_polygon_mark() {
    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales by Region")
        .unwrap();
    plan.layers[0].mark = rfm_ir::visual::MarkType::Polygon;
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let chart = sheet.chart.as_ref().expect("the sheet is drawn");
    assert_eq!(chart.layers[0].mark, "polygon");
    assert!(sheet.blockers.is_empty(), "{:?}", sheet.blockers);
}

#[test]
fn a_reference_on_a_field_without_an_axis_blocks_the_sheet() {
    use rfm_ir::app::Construct;

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales by Region")
        .unwrap();
    plan.reference_lines[0].axis = Some(plan.table.rows.headers[0].field.clone());
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    assert!(sheet.chart.is_none());
    assert!(
        sheet
            .blockers
            .iter()
            .any(|b| b.construct == Construct::ReferenceLine && b.detail.contains("no axis")),
        "{:?}",
        sheet.blockers
    );
}

#[test]
fn a_reference_format_the_library_does_not_draw_is_a_stated_deviation() {
    let (sheet, codes) = with_references(|lines| {
        lines[0].style = rfm_ir::visual::ReferenceStyle {
            fill_above: Some("#ff000080".to_owned()),
            ..rfm_ir::visual::ReferenceStyle::default()
        };
        lines[0].label = Some("value".to_owned());
        lines[0].tooltip_type = None;
    });
    let references = &sheet.chart.as_ref().expect("still drawn").references;
    assert_eq!(references.len(), 2);
    let mut codes = codes;
    codes.sort();
    // Unset color, width and pattern; the fill above; the label; and the tooltip.
    assert_eq!(codes, ["ASM0110", "ASM0111", "ASM0111", "ASM0111"]);
}
#[test]
fn a_continuous_size_is_drawn_with_a_stated_deviation() {
    use rfm_ir::visual::{Channel, ChannelBinding};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales by Region")
        .unwrap();
    let measure = [&plan.table.rows, &plan.table.columns]
        .into_iter()
        .flat_map(|shelf| &shelf.slots)
        .flat_map(|slot| &slot.axes)
        .map(|axis| axis.field.clone())
        .find(|field| field.continuous)
        .unwrap();
    plan.layers[0].channels.push(ChannelBinding {
        channel: Channel::Size,
        field: measure,
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let chart = sheet
        .chart
        .as_ref()
        .expect("the sheet is drawn, not a placeholder");
    assert!(chart.layers[0].size.is_some());
    let range = input
        .diagnostics
        .iter()
        .find(|d| d.code.as_str() == "ASM0113")
        .expect("the library's size range is a stated deviation");
    assert!(range.message.contains("size slider"), "{}", range.message);
}

/// The line chart on a dual axis of Sales (bars) and Profit (line), one template on every pane;
/// the line's marks card also holds Sales on Tooltip, and both axes' panes are coloured by
/// Measure Names when `by_names`. The tooltip text of layers 1 (bars) and 2 (line), and whether
/// the assembler said it left a line out.
fn dual_axis_tooltips(by_names: bool) -> (String, String, bool) {
    use rfm_ir::app::MarkTextPart;

    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let start = twb.find("<worksheet name='Monthly Sales'>").unwrap();
    let end = start + twb[start..].find("</worksheet>").unwrap();
    let sales = "[federated.golden].[sum:Sales:qk]";
    let profit = "[federated.golden].[sum:Profit:qk]";
    let tooltip = format!(
        "<customized-tooltip><formatted-text>\
         <run>Month: </run><run>&lt;[federated.golden].[tmn:Order Date:qk]&gt;</run><run>Æ&#10;</run>\
         <run>Sales: </run><run>&lt;{sales}&gt;</run><run>Æ&#10;</run>\
         <run>Profit: </run><run>&lt;{profit}&gt;</run>\
         </formatted-text></customized-tooltip>"
    );
    let names = if by_names {
        "<color column='[federated.golden].[:Measure Names]' />"
    } else {
        ""
    };
    let panes = format!(
        "<panes>\
         <pane><mark class='Automatic' />{tooltip}</pane>\
         <pane id='1' y-axis-name='{sales}'><mark class='Bar' />\
         <encodings>{names}</encodings>{tooltip}</pane>\
         <pane id='2' y-axis-name='{profit}'><mark class='Line' />\
         <encodings>{names}<tooltip column='{sales}' /></encodings>{tooltip}</pane>\
         </panes>"
    );
    let original = &twb[start..end];
    let panes_start = original.find("<panes>").unwrap();
    let panes_end = original.find("</panes>").unwrap() + "</panes>".len();
    let worksheet = format!(
        "{}{panes}{}",
        &original[..panes_start],
        &original[panes_end..]
    )
    .replace(
        "<style />",
        &format!(
            "<style><style-rule element='axis'><encoding attr='space' class='0' field='{profit}' \
             field-type='quantitative' fold='true' scope='rows' type='space' /></style-rule></style>"
        ),
    )
    .replace(
        &format!("<rows>{sales}</rows>"),
        &format!("<rows>({sales} + {profit})</rows>"),
    )
    .replace(
        "<column-instance column='[Sales]'",
        "<column aggregation='Sum' caption='Profit' datatype='real' name='[Profit]' role='measure' type='quantitative' />\
         <column-instance column='[Profit]' derivation='Sum' name='[sum:Profit:qk]' pivot='key' type='quantitative' />\
         <column-instance column='[Sales]'",
    );
    let (prepared, capture) = prepare_twb(format!("{}{worksheet}{}", &twb[..start], &twb[end..]));
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    let chart = sheet.chart.as_ref().expect("drawn");
    let lines = |plan_layer: u32| -> String {
        let layer = chart
            .layers
            .iter()
            .find(|l| l.plan_layer == plan_layer)
            .unwrap_or_else(|| panic!("layer {plan_layer} is drawn"));
        layer
            .tooltip_text
            .as_ref()
            .expect("a tooltip text")
            .iter()
            .map(|p| match p {
                MarkTextPart::Text { text, .. } => text.clone(),
                MarkTextPart::Field { field, .. } => format!("<{}>", field.field),
                other => format!("{other:?}"),
            })
            .collect()
    };
    let said = input.diagnostics.iter().any(|d| {
        d.node.as_ref() == Some(&sheet.id)
            && d.message
                .contains("the measure of the other axis of its dual axis")
    });
    (lines(1), lines(2), said)
}

#[test]
fn a_tooltip_on_a_dual_axis_by_measure_names_leaves_out_the_line_of_the_other_axis_measure() {
    let all = "Month: <orderDateMonth>\nSales: <sales>\nProfit: <profit>";
    let (bars, line, said) = dual_axis_tooltips(true);
    assert_eq!(
        bars, "Month: <orderDateMonth>\nSales: <sales>",
        "the bars' tooltip leaves out the line's measure"
    );
    assert_eq!(line, all, "Sales is on the line's marks card");
    assert!(said);

    let (bars, line, said) = dual_axis_tooltips(false);
    assert_eq!(bars, all, "without Measure Names every line is kept");
    assert_eq!(line, all);
    assert!(!said);
}

#[test]
fn a_tooltip_text_is_drawn_as_written_when_the_app_has_every_value_it_shows() {
    use rfm_ir::app::{FieldUseSpec, MarkTextPart, MarkTextStyle};
    use rfm_ir::visual::{
        Channel, ChannelBinding, TemplatePart, TextStyle, TextTemplate, TooltipPlan,
    };

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    let sales = plan.table.rows.slots[0].axes[0].field.clone();
    let mut parameter = sales.clone();
    parameter.instance = rfm_ir::NodeId::parse("inst:Monthly Sales/Parameters/Target").unwrap();
    let text = |text: &str| TemplatePart::Text {
        text: text.to_owned(),
        style: TextStyle::default(),
    };
    let template = |parts: Vec<TemplatePart>| {
        Some(TooltipPlan {
            shown: true,
            template: Some(TextTemplate { parts }),
        })
    };
    plan.layers[0].tooltip = template(vec![
        text("Sales: "),
        TemplatePart::Field {
            field: sales.clone(),
            style: TextStyle {
                bold: Some(true),
                ..TextStyle::default()
            },
        },
        text("\n"),
        text("of `${all}`"),
    ]);
    let build = |prepared: &rfm_assemble::stages::Prepared| {
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Monthly Sales")
            .unwrap();
        let layer = sheet.chart.as_ref().expect("drawn").layers[0].clone();
        let notes: Vec<String> = input
            .diagnostics
            .iter()
            .filter(|d| d.node.as_ref() == Some(&sheet.id))
            .filter(|d| ["ASM0104", "ASM0205"].contains(&d.code.as_str()))
            .map(|d| format!("{}: {}", d.code.as_str(), d.message))
            .collect();
        (layer, notes)
    };
    let (layer, notes) = build(&prepared);
    assert_eq!(
        layer.tooltip_text,
        Some(vec![
            MarkTextPart::text("Sales: "),
            MarkTextPart::Field {
                field: FieldUseSpec {
                    field: "sales".to_owned(),
                    continuous: true
                },
                format: None,
                style: Some(MarkTextStyle {
                    bold: Some(true),
                    ..MarkTextStyle::default()
                }),
            },
            MarkTextPart::text("\nof `${all}`"),
        ])
    );
    // The styles are kept; what the template leaves unset takes the library's base style, counted.
    let about_the_text: Vec<&String> = notes
        .iter()
        .filter(|n| n.contains("tooltip text") || n.contains("text styles"))
        .collect();
    assert_eq!(
        about_the_text,
        [
            "ASM0205: the tooltip text of layer 0 takes the library's default for tooltip text for its font size (13 px), its color (#333333), its font (Tableau Book): the workbook leaves it unset and Tableau's style for a run its tooltip template leaves unset is not established"
        ]
    );

    // A value the app has none for: with no field on Tooltip the rest of the text (the library's
    // text would be no tooltip), with a field on Tooltip the library's text; and why. The field is
    // one the view holds (on Rows here), which the sheet's query does not carry.
    let sheet_id = prepared
        .visual
        .worksheets
        .iter()
        .find(|w| w.name == "Monthly Sales")
        .unwrap()
        .id
        .clone();
    let semantics = prepared
        .model
        .worksheets
        .iter_mut()
        .find(|w| w.id == sheet_id)
        .unwrap();
    let mut held = semantics.usages[0].clone();
    held.place = rfm_ir::semantic::Place::Rows;
    held.field.instance = Some(parameter.instance.clone());
    semantics.usages.push(held);
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].tooltip = template(vec![
        text("Target: "),
        TemplatePart::Field {
            field: parameter,
            style: TextStyle::default(),
        },
    ]);
    let (layer, notes) = build(&prepared);
    assert_eq!(
        layer.tooltip_text,
        Some(vec![MarkTextPart::text("Target: ")])
    );
    assert!(
        notes.iter().any(|n| n
            .contains("which the app has no value for: the app's tooltip is the rest of the text")),
        "{notes:?}"
    );
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].channels.push(ChannelBinding {
        channel: Channel::Tooltip,
        field: sales.clone(),
    });
    let (layer, notes) = build(&prepared);
    assert_eq!(layer.tooltip_text, None);
    assert!(
        notes.iter().any(|n| n.contains(
            "which the app has no value for: the app's tooltip lists the fields on Tooltip"
        )),
        "{notes:?}"
    );
    prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap()
        .layers[0]
        .channels
        .pop();

    // A field the view does not hold (named only in the tooltip's text): Tableau leaves out its
    // whole line, the line's text included; the last line goes with the break before it.
    let mut outside = sales.clone();
    outside.instance = rfm_ir::NodeId::parse("inst:Monthly Sales/Sample/Outside").unwrap();
    let field = |field: &rfm_ir::visual::FieldUse| TemplatePart::Field {
        field: field.clone(),
        style: TextStyle::default(),
    };
    let sales_part = MarkTextPart::Field {
        field: FieldUseSpec {
            field: "sales".to_owned(),
            continuous: true,
        },
        format: None,
        style: None,
    };
    for (parts, expected) in [
        (
            vec![
                text("Sales: "),
                field(&sales),
                text("\nNote: "),
                field(&outside),
                text(" here\nEnd"),
            ],
            vec![
                MarkTextPart::text("Sales: "),
                sales_part.clone(),
                MarkTextPart::text("\nEnd"),
            ],
        ),
        (
            vec![
                text("Sales: "),
                field(&sales),
                text("\nNote: "),
                field(&outside),
            ],
            vec![MarkTextPart::text("Sales: "), sales_part.clone()],
        ),
    ] {
        prepared
            .visual
            .worksheets
            .iter_mut()
            .find(|w| w.name == "Monthly Sales")
            .unwrap()
            .layers[0]
            .tooltip = template(parts);
        let (layer, notes) = build(&prepared);
        assert_eq!(layer.tooltip_text, Some(expected));
        assert!(
            notes
                .iter()
                .any(|n| n.contains("leaves out the line of") && n.contains("as Tableau does")),
            "{notes:?}"
        );
        assert!(
            !notes
                .iter()
                .any(|n| n.contains("which the app has no value for")),
            "{notes:?}"
        );
    }

    // Tableau's default tooltip: a grey label and a bold value per field of the pane, the
    // dimensions first, each group in the order of Tableau's field references.
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].tooltip = None;
    let (layer, notes) = build(&prepared);
    let label = |text: &str| MarkTextPart::Text {
        text: text.to_owned(),
        style: Some(MarkTextStyle {
            color: Some("#757575".to_owned()),
            ..MarkTextStyle::default()
        }),
    };
    let value = |field: &str, continuous: bool| MarkTextPart::Field {
        field: FieldUseSpec {
            field: field.to_owned(),
            continuous,
        },
        format: None,
        style: Some(MarkTextStyle {
            bold: Some(true),
            ..MarkTextStyle::default()
        }),
    };
    assert_eq!(
        layer.tooltip_text,
        Some(vec![
            label("Segment:\t"),
            value("segment", false),
            label("\nMonth of Order Date:\t"),
            value("orderDateMonth", true),
            label("\nSales:\t"),
            value("sales", true),
        ])
    );
    assert!(
        !notes
            .iter()
            .any(|n| n.contains("Tableau's default tooltip")),
        "{notes:?}"
    );
    let default = layer.tooltip_text.expect("the default tooltip");

    // `<All Fields>` in an edited tooltip is the default tooltip where it stands.
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].tooltip = template(vec![
        text("Detail\n"),
        TemplatePart::Placeholder {
            name: "All Fields".to_owned(),
            style: TextStyle::default(),
        },
    ]);
    let (layer, _) = build(&prepared);
    let mut expected = vec![MarkTextPart::text("Detail\n")];
    expected.extend(default);
    assert_eq!(layer.tooltip_text, Some(expected));

    // A worksheet shown in a tooltip is markup the app does not draw, its filter included; the
    // text around it stays.
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].tooltip = template(vec![
        text("Breakdown\n<Sheet name=\"Inner\" maxwidth=\"300\" maxheight=\"300\" filter=\""),
        TemplatePart::Placeholder {
            name: "All Fields".to_owned(),
            style: TextStyle::default(),
        },
        text("\">\nEnd"),
    ]);
    let (layer, notes) = build(&prepared);
    assert_eq!(
        layer.tooltip_text,
        Some(vec![MarkTextPart::text("Breakdown\n\nEnd")])
    );
    assert!(
        notes.iter().any(|n| n.contains("worksheet `Inner`")),
        "{notes:?}"
    );
}

#[test]
fn a_percent_quick_calculation_takes_no_column_format_for_g2() {
    let (mut prepared, capture) = prepare();
    let sales = prepared
        .visual
        .worksheets
        .iter()
        .find(|w| w.name == "Monthly Sales")
        .unwrap()
        .table
        .rows
        .slots[0]
        .axes[0]
        .field
        .instance
        .clone();
    let column_format = |prepared: &rfm_assemble::stages::Prepared| {
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        input
            .queries
            .iter()
            .flat_map(|q| &q.fields)
            .find(|f| f.instance == sales)
            .expect("the query reads the field")
            .column_format
            .clone()
    };
    assert!(column_format(&prepared).is_some());
    for quick in ["pctTotal", "pctDiff", "pctValue", "pctile"] {
        let instance = prepared
            .model
            .instances
            .iter_mut()
            .find(|i| i.id == sales)
            .unwrap();
        instance.table_calcs =
            vec![serde_json::from_value(serde_json::json!({"quick": quick})).unwrap()];
        // Tableau writes its cells as a percent, not in the column's currency.
        assert_eq!(column_format(&prepared), None, "{quick}");
    }
}

#[test]
fn a_real_field_with_table_calculation_addressing_stays_real() {
    let (mut prepared, capture) = prepare();
    let sales = prepared
        .visual
        .worksheets
        .iter()
        .find(|w| w.name == "Monthly Sales")
        .unwrap()
        .table
        .rows
        .slots[0]
        .axes[0]
        .field
        .instance
        .clone();
    let real = |prepared: &rfm_assemble::stages::Prepared| {
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        input
            .queries
            .iter()
            .flat_map(|q| &q.fields)
            .find(|f| f.instance == sales)
            .expect("the query reads the field")
            .real
    };
    assert!(real(&prepared));
    let set = |prepared: &mut rfm_assemble::stages::Prepared, setting: serde_json::Value| {
        let instance = prepared
            .model
            .instances
            .iter_mut()
            .find(|i| i.id == sales)
            .unwrap();
        instance.table_calcs = vec![serde_json::from_value(setting).unwrap()];
    };
    // The addressing of a table-calculation field leaves the field's own type to decide, so
    // a whole value takes the decimals Tableau gives a real.
    set(&mut prepared, serde_json::json!({"ordering": "rows"}));
    assert!(real(&prepared));
    // A quick table calculation is left undecided.
    set(&mut prepared, serde_json::json!({"quick": "cumTotal"}));
    assert!(!real(&prepared));
}

#[test]
fn a_percent_of_total_along_the_table_is_labelled_as_tableau_labels_it() {
    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].tooltip = None;
    let sales = plan.table.rows.slots[0].axes[0].field.instance.clone();
    let label = |prepared: &rfm_assemble::stages::Prepared| {
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Monthly Sales")
            .unwrap();
        let text = sheet.chart.as_ref().expect("drawn").layers[0]
            .tooltip_text
            .clone()
            .expect("the default tooltip");
        serde_json::to_string(&text).unwrap()
    };
    for (ordering, expected) in [
        ("rows", "% of Total Sales along Table (Across):\\t"),
        ("columns", "% of Total Sales along Table (Down):\\t"),
        // Other directions keep the measure's label: their wording is not established.
        ("pane", "\\nSales:\\t"),
    ] {
        let instance = prepared
            .model
            .instances
            .iter_mut()
            .find(|i| i.id == sales)
            .unwrap();
        instance.table_calcs = vec![
            serde_json::from_value(serde_json::json!({"quick": "pctTotal", "ordering": ordering}))
                .unwrap(),
        ];
        let text = label(&prepared);
        assert!(text.contains(expected), "{ordering}: {text}");
    }
}

#[test]
fn a_table_calculation_along_other_than_its_own_addressing_says_along_what() {
    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].tooltip = None;
    let field = plan.table.rows.slots[0].axes[0].field.clone();
    let declared = prepared.model.field(&field.field).unwrap().clone();
    let region = prepared
        .model
        .fields
        .iter()
        .find(|f| f.name == "[Region]")
        .unwrap()
        .id
        .clone();
    let column = prepared
        .workbook
        .datasources
        .iter_mut()
        .find(|ds| ds.name == declared.datasource)
        .unwrap()
        .columns
        .iter_mut()
        .find(|c| c.name == declared.name)
        .unwrap();
    // The field declares its addressing as Tableau writes it for a new table calculation.
    column.calculation = Some(
        serde_json::from_value(serde_json::json!({"class": "tableau", "tableCalc": "rows"}))
            .unwrap(),
    );
    let label = |prepared: &rfm_assemble::stages::Prepared| {
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Monthly Sales")
            .unwrap();
        let text = sheet.chart.as_ref().expect("drawn").layers[0]
            .tooltip_text
            .clone()
            .expect("the default tooltip");
        serde_json::to_string(&text).unwrap()
    };
    for (setting, expected) in [
        (serde_json::json!({"ordering": "rows"}), "\\nSales:\\t"),
        (
            serde_json::json!({"ordering": "columns"}),
            "Sales along Table (Down):\\t",
        ),
        (
            serde_json::json!({"ordering": {"unknown": "ColumnInPane"}}),
            "Sales along Pane (Down):\\t",
        ),
        (
            serde_json::json!({"ordering": "field", "orderingField": {
                "reference": {"datasource": declared.datasource, "name": "[Region]"},
                "field": region,
            }}),
            "Sales along Region:\\t",
        ),
        // Other addressings keep the field's label: their wording is not established.
        (serde_json::json!({"ordering": "pane"}), "\\nSales:\\t"),
    ] {
        let instance = prepared
            .model
            .instances
            .iter_mut()
            .find(|i| i.id == field.instance)
            .unwrap();
        instance.table_calcs = vec![serde_json::from_value(setting.clone()).unwrap()];
        let text = label(&prepared);
        assert!(text.contains(expected), "{setting}: {text}");
    }
}

#[test]
fn a_measure_aliased_as_a_member_of_measure_names_is_labelled_by_its_alias() {
    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    plan.layers[0].tooltip = None;
    let field = plan.table.rows.slots[0].axes[0].field.clone();
    let instance = prepared.model.instance(&field.instance).unwrap().clone();
    let datasource = prepared
        .workbook
        .datasources
        .iter_mut()
        .find(|ds| ds.name == instance.datasource)
        .unwrap();
    // The worksheet has no Measure Names; Tableau's tooltip still names the measure by it.
    let mut measure_names = datasource.columns[0].clone();
    measure_names.name = "[:Measure Names]".to_owned();
    measure_names.aliases = vec![
        serde_json::from_value(serde_json::json!({
            "key": format!("\"[{}].{}\"", instance.datasource, instance.name),
            "value": "Revenue",
        }))
        .unwrap(),
    ];
    datasource.columns.push(measure_names);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    let text = serde_json::to_string(&sheet.chart.as_ref().expect("drawn").layers[0].tooltip_text)
        .unwrap();
    assert!(text.contains("\\nRevenue:\\t"), "{text}");
}

/// The monthly line with its colour field standing in for Measure Names over Sales, on Path, and
/// also on Colour when `coloured`.
fn measure_names_on_path(coloured: bool) -> rfm_ir::app::SheetModule {
    use rfm_ir::visual::{Channel, ChannelBinding, MarkType, MeasureFold};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    let sales = plan.table.rows.slots[0].axes[0].field.clone();
    let layer = &mut plan.layers[0];
    layer.mark = MarkType::Line;
    let names = layer
        .channels
        .iter()
        .find(|b| b.channel == Channel::Color)
        .expect("a colour field")
        .field
        .clone();
    if !coloured {
        layer.channels.retain(|b| b.channel != Channel::Color);
        layer.color = None;
    }
    layer.channels.push(ChannelBinding {
        channel: Channel::Path,
        field: names.clone(),
    });
    plan.table.measure_fold = Some(MeasureFold {
        measures: vec![sales],
        names: Some(names),
        values: None,
        formats: Vec::new(),
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    input
        .sheets
        .into_iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap()
}

#[test]
fn measure_names_on_a_lines_path_is_drawn_unless_it_also_colours_the_line() {
    use rfm_ir::app::Construct;

    let on_path = |sheet: &rfm_ir::app::SheetModule| {
        sheet
            .blockers
            .iter()
            .any(|b| b.construct == Construct::MeasureValues && b.detail == "Measure Names on path")
    };
    let sheet = measure_names_on_path(false);
    assert!(!on_path(&sheet), "{:?}", sheet.blockers);
    let layer = &sheet.chart.as_ref().expect("the sheet is drawn").layers[0];
    assert!(layer.path.is_some(), "{layer:?}");

    let sheet = measure_names_on_path(true);
    assert!(
        sheet.chart.is_none() && on_path(&sheet),
        "{:?}",
        sheet.blockers
    );
}

/// Measure Names sizes the marks and Measure Values sits on Detail: both are drawn, Measure Values
/// as a measure that splits no mark.
#[test]
fn measure_names_on_size_and_measure_values_on_detail_are_drawn() {
    use rfm_ir::app::Construct;
    use rfm_ir::visual::{Channel, ChannelBinding, MeasureFold};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    let sales = plan.table.rows.slots[0].axes[0].field.clone();
    let mut values = sales.clone();
    values.instance = values
        .instance
        .child(rfm_ir::NodeKind::new("inst"), "Multiple Values");
    let layer = &mut plan.layers[0];
    let names = layer
        .channels
        .iter()
        .find(|b| b.channel == Channel::Color)
        .expect("a colour field")
        .field
        .clone();
    for (channel, field) in [(Channel::Size, &names), (Channel::Detail, &values)] {
        layer.channels.push(ChannelBinding {
            channel,
            field: field.clone(),
        });
    }
    plan.table.measure_fold = Some(MeasureFold {
        measures: vec![sales],
        names: Some(names),
        values: Some(values),
        formats: Vec::new(),
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .into_iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap();
    assert!(
        !sheet
            .blockers
            .iter()
            .any(|b| b.construct == Construct::MeasureValues),
        "{:?}",
        sheet.blockers
    );
    let layer = &sheet.chart.as_ref().expect("the sheet is drawn").layers[0];
    assert!(layer.size.is_some(), "{layer:?}");
    assert!(!layer.detail.is_empty(), "{layer:?}");
}

#[test]
fn a_label_text_is_carried_only_where_it_differs_from_the_label_fields_one_per_line() {
    use rfm_ir::app::{FieldUseSpec, MarkTextPart};
    use rfm_ir::visual::{
        Channel, ChannelBinding, LabelPlan, TemplatePart, TextStyle, TextTemplate,
    };

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    let sales = plan.table.rows.slots[0].axes[0].field.clone();
    let segment = plan.layers[0]
        .color
        .as_ref()
        .unwrap()
        .field
        .clone()
        .unwrap();
    plan.layers[0].channels.push(ChannelBinding {
        channel: Channel::Label,
        field: sales.clone(),
    });
    let field = |field: &rfm_ir::visual::FieldUse| TemplatePart::Field {
        field: field.clone(),
        style: TextStyle::default(),
    };
    let space = TemplatePart::Text {
        text: " ".to_owned(),
        style: TextStyle::default(),
    };
    let label_text = |prepared: &mut rfm_assemble::stages::Prepared, parts: Vec<TemplatePart>| {
        let plan = prepared
            .visual
            .worksheets
            .iter_mut()
            .find(|w| w.name == "Monthly Sales")
            .unwrap();
        plan.layers[0].label = LabelPlan {
            shown: true,
            template: Some(TextTemplate { parts }),
            color: None,
            style: None,
            marks: None,
            side: None,
        };
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Monthly Sales")
            .unwrap();
        sheet.chart.as_ref().expect("drawn").layers[0]
            .label_text
            .clone()
    };
    assert_eq!(
        label_text(&mut prepared, vec![field(&sales)]),
        None,
        "the default, not restated"
    );
    assert_eq!(
        label_text(&mut prepared, vec![field(&segment), space, field(&sales)]),
        Some(vec![
            MarkTextPart::field(FieldUseSpec {
                field: "segment".to_owned(),
                continuous: false
            }),
            MarkTextPart::text(" "),
            MarkTextPart::field(FieldUseSpec {
                field: "sales".to_owned(),
                continuous: true
            }),
        ]),
        "fields on one line are not the default"
    );
}

fn mark_label_input(mode: &str, bound: bool) -> AppInput {
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let (head, monthly) = twb.split_once("<worksheet name='Monthly Sales'>").unwrap();
    let (monthly, tail) = monthly.split_once("</worksheet>").unwrap();
    let label = if bound {
        "<text column='[federated.golden].[sum:Sales:qk]' />"
    } else {
        ""
    };
    let monthly = monthly.replacen(
        "<mark class='Line' />\n            <encodings>",
        &format!(
            "<mark class='Line' />\
                <style><style-rule element='mark'>\
                    <format attr='mark-labels-show' value='true'/>\
                    <format attr='mark-labels-mode' value='{mode}'/>\
                </style-rule><style-rule element='datalabel'>\
                    <format attr='color-mode' value='user'/>\
                    <format attr='color' value='#445566'/>\
                </style-rule></style>\
                <customized-label><formatted-text><run>Readout</run></formatted-text></customized-label>\
                <encodings>{label}"
        ),
        1,
    );
    let twb = format!("{head}<worksheet name='Monthly Sales'>{monthly}</worksheet>{tail}");
    let fixture = TwbxBuilder::new()
        .file("golden-orders.twb", twb.as_bytes())
        .file("Image/logo.svg", read("logo.svg"))
        .write_temp("golden-orders.twbx");
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    let prepared = rfm_assemble::stages::prepare(fixture.path(), Some(&capture)).unwrap();
    let data = data(&prepared);
    rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data))
}

fn monthly_chart(input: &AppInput) -> &rfm_ir::app::ChartSpec {
    input
        .sheets
        .iter()
        .find(|s| s.name == "Monthly Sales")
        .unwrap()
        .chart
        .as_ref()
        .expect("the chart is drawn")
}

#[test]
fn a_selection_only_label_keeps_its_field_bound_while_hiding_its_text() {
    let all = mark_label_input("all", true);
    let selection = mark_label_input("selection", true);
    let mut expected = monthly_chart(&all).clone();
    assert_eq!(
        serde_json::to_value(&expected.layers[0].label).unwrap(),
        json!([{"field": "sales", "continuous": true}])
    );
    assert!(expected.layers[0].label_text.is_some());
    assert_eq!(expected.layers[0].label_color.as_deref(), Some("#445566"));
    expected.layers[0].label_text = None;
    expected.layers[0].label_color = None;
    expected.layers[0].labels_hidden = true;
    assert_eq!(monthly_chart(&selection), &expected);
    let layer = serde_json::to_value(&monthly_chart(&selection).layers[0]).unwrap();
    assert_eq!(layer["labelsHidden"], true);
    assert!(layer.get("labelText").is_none());
    let plan = selection.sheets.iter().find(|s| s.name == "Monthly Sales");
    let plan = serde_json::to_value(&plan.unwrap().plan).unwrap();
    let labels = plan["features"].as_array().unwrap().iter();
    let labels: Vec<_> = labels.filter(|f| f["feature"] == "labels").collect();
    assert_eq!(
        labels,
        [&json!({"feature": "labels", "support": "approximate", "codes": ["VIS0703"]})]
    );
    assert_eq!(selection.queries, all.queries);
    assert_eq!(selection.fixtures, all.fixtures);
    assert_eq!(selection.actions, all.actions);
    assert_eq!(selection.selections, all.selections);
    assert_eq!(selection.scales, all.scales);
}

#[test]
fn a_selection_only_label_with_only_typed_text_emits_no_overlay() {
    let all = mark_label_input("all", false);
    let selection = mark_label_input("selection", false);
    let mut expected = monthly_chart(&all).clone();
    assert_eq!(
        expected.layers[0].label_text,
        Some(vec![rfm_ir::app::MarkTextPart::text("Readout")])
    );
    expected.layers[0].label_text = None;
    expected.layers[0].label_color = None;
    assert_eq!(monthly_chart(&selection), &expected);
    let layer = serde_json::to_value(&monthly_chart(&selection).layers[0]).unwrap();
    assert!(layer.get("labelText").is_none());
    assert!(layer.get("label").is_none());
}

#[test]
fn a_hidden_label_stays_hidden_beside_a_shown_label_in_assembly() {
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let (head, monthly) = twb.split_once("<worksheet name='Monthly Sales'>").unwrap();
    let (monthly, tail) = monthly.split_once("</worksheet>").unwrap();
    let sales = "[federated.golden].[sum:Sales:qk]";
    let profit = "[federated.golden].[sum:Profit:qk]";
    let pane = |id, field, mark, mode| {
        format!(
            "<pane id='{id}' y-axis-name='{field}'><mark class='{mark}' />\
                <style><style-rule element='mark'>\
                    <format attr='mark-labels-show' value='true'/>\
                    <format attr='mark-labels-mode' value='{mode}'/>\
                </style-rule></style>\
                <encodings><text column='{field}' /></encodings></pane>"
        )
    };
    let (before_panes, panes) = monthly.split_once("<panes>").unwrap();
    let (_, after_panes) = panes.split_once("</panes>").unwrap();
    let panes = pane(1, sales, "Bar", "selection") + &pane(2, profit, "Line", "all");
    let monthly = format!("{before_panes}<panes>{panes}</panes>{after_panes}")
        .replace(
            "<style />",
            &format!(
                "<style><style-rule element='axis'><encoding attr='space' class='0' field='{profit}' \
                 field-type='quantitative' fold='true' scope='rows' type='space' /></style-rule></style>"
            ),
        )
        .replace(
            &format!("<rows>{sales}</rows>"),
            &format!("<rows>({sales} + {profit})</rows>"),
        )
        .replace(
            "<column-instance column='[Sales]'",
            "<column aggregation='Sum' caption='Profit' datatype='real' name='[Profit]' role='measure' type='quantitative' />\
             <column-instance column='[Profit]' derivation='Sum' name='[sum:Profit:qk]' pivot='key' type='quantitative' />\
             <column-instance column='[Sales]'",
        );
    let (prepared, capture) = prepare_twb(format!(
        "{head}<worksheet name='Monthly Sales'>{monthly}</worksheet>{tail}"
    ));
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let [hidden, shown] = monthly_chart(&input).layers.as_slice() else {
        panic!("both label cards should assemble")
    };
    assert_eq!(hidden.label[0].field, "sales");
    assert!(hidden.labels_hidden);
    assert_eq!(shown.label[0].field, "profit");
    assert!(!shown.labels_hidden);
}

fn app_label(
    base: Option<LabelStyle>,
    runs: Vec<(&str, TextStyle)>,
) -> (serde_json::Value, rfm_ir::Diagnostics) {
    use rfm_ir::visual::{LabelPlan, TemplatePart, TextTemplate};

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Totals")
        .unwrap();
    plan.layers[0].label = LabelPlan {
        shown: true,
        template: Some(TextTemplate {
            parts: runs
                .into_iter()
                .map(|(text, style)| TemplatePart::Text {
                    text: text.to_owned(),
                    style,
                })
                .collect(),
        }),
        color: Some("#445566".to_owned()),
        style: base,
        marks: None,
        side: None,
    };
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input.sheets.iter().find(|s| s.name == "Totals").unwrap();
    (
        serde_json::to_value(&sheet.chart.as_ref().expect("drawn").layers[0]).unwrap(),
        input.diagnostics,
    )
}

#[test]
fn base_label_font_is_carried_without_adding_run_styles() {
    let (layer, _) = app_label(
        Some(LabelStyle {
            font_size: Some("12.5".to_owned()),
            font_family: Some("Verdana".to_owned()),
            ..LabelStyle::default()
        }),
        vec![("Crates packed", TextStyle::default())],
    );
    assert_eq!(layer["labelFontSize"], 12.5);
    assert_eq!(layer["labelFontFamily"], "Verdana");
    assert!(layer.get("labelBold").is_none());
    assert_eq!(
        layer["labelText"],
        serde_json::json!([{ "kind": "text", "text": "Crates packed" }])
    );
}

#[test]
fn a_normal_label_run_resets_only_a_bold_base() {
    let runs = || {
        vec![
            (
                "Crates",
                TextStyle {
                    bold: Some(false),
                    ..TextStyle::default()
                },
            ),
            (" packed", TextStyle::default()),
        ]
    };
    let base = |weight: &str| LabelStyle {
        font_weight: Some(weight.to_owned()),
        ..LabelStyle::default()
    };
    let (bold, _) = app_label(Some(base("600")), runs());
    assert_eq!(bold["labelBold"], true);
    assert_eq!(
        bold["labelText"],
        serde_json::json!([
            { "kind": "text", "text": "Crates", "style": { "bold": false } },
            { "kind": "text", "text": " packed" }
        ])
    );
    let (normal, _) = app_label(Some(base("599")), runs());
    assert!(normal.get("labelBold").is_none());
    let plain = serde_json::json!([{ "kind": "text", "text": "Crates packed" }]);
    assert_eq!(normal["labelText"], plain);
    let (unset, _) = app_label(None, runs());
    assert!(unset.get("labelBold").is_none());
    assert_eq!(unset["labelText"], plain);
}

#[test]
fn a_label_run_keeps_its_own_size_and_colour_over_the_base() {
    let (layer, _) = app_label(
        Some(LabelStyle {
            font_size: Some("11".to_owned()),
            ..LabelStyle::default()
        }),
        vec![
            (
                "Packed",
                TextStyle {
                    font_size: Some(" 21.5 ".to_owned()),
                    color: Some("#226644".to_owned()),
                    ..TextStyle::default()
                },
            ),
            (" crates", TextStyle::default()),
        ],
    );
    assert_eq!(layer["labelFontSize"], 11.0);
    assert_eq!(layer["labelColor"], "#445566");
    assert_eq!(
        layer["labelText"],
        serde_json::json!([
            { "kind": "text", "text": "Packed", "style": { "fontSize": 21.5, "color": "#226644" } },
            { "kind": "text", "text": " crates" }
        ])
    );
}

#[test]
fn unreadable_label_font_values_are_omitted_and_reported() {
    let (layer, diagnostics) = app_label(
        Some(LabelStyle {
            font_size: Some("wide".to_owned()),
            font_weight: Some("heavy".to_owned()),
            ..LabelStyle::default()
        }),
        vec![(
            "Crates packed",
            TextStyle {
                font_size: Some("large".to_owned()),
                ..TextStyle::default()
            },
        )],
    );
    assert!(layer.get("labelFontSize").is_none());
    assert!(layer.get("labelBold").is_none());
    assert!(layer["labelText"][0].get("style").is_none());
    for setting in [
        "the font size `wide`",
        "the font weight `heavy`",
        "the font size `large`",
    ] {
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains(&format!("is drawn without {setting}"))),
            "{setting}"
        );
    }
}

#[test]
fn a_uniform_label_without_a_base_font_keeps_the_single_style() {
    let style = TextStyle {
        bold: Some(true),
        color: Some("#226644".to_owned()),
        ..TextStyle::default()
    };
    let (layer, _) = app_label(None, vec![("Crates", style.clone()), (" packed", style)]);
    assert_eq!(layer["labelColor"], "#226644");
    assert_eq!(
        layer["labelText"],
        serde_json::json!([{ "kind": "text", "text": "Crates packed" }])
    );
}

#[test]
fn a_chart_title_keeps_the_workbook_styles_and_says_what_it_leaves_out() {
    use rfm_ir::app::{Paragraph, Run, TextAlign};
    use rfm_ir::layout::ZoneContent;
    use rfm_ir::workbook::FormattedText;
    use rfm_ir::workbook::text::TextRun;

    let (mut prepared, capture) = prepare();
    let zone = prepared.layout.dashboards[0]
        .zones
        .iter_mut()
        .find(|z| {
            matches!(&z.content, Some(ZoneContent::Worksheet { worksheet })
                if worksheet.as_str() == "ws:Sales by Region")
        })
        .unwrap();
    let title = zone.title.as_mut().unwrap();
    title.shown = true;
    title.text = Some(FormattedText {
        runs: vec![
            TextRun {
                text: "Sales ".to_owned(),
                bold: Some(true),
                font_size: Some("12".to_owned()),
                font_alignment: Some("1".to_owned()),
                ..TextRun::default()
            },
            TextRun {
                text: "by <Sheet Name>\nÆ ".to_owned(),
                font_color: Some("#CC0000".to_owned()),
                hyperlink: Some("https://example.invalid/".to_owned()),
                ..TextRun::default()
            },
        ],
        references: Vec::new(),
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let run = |text: &str| Run {
        text: text.to_owned(),
        ..Run::default()
    };
    assert_eq!(
        sheet.chart.as_ref().unwrap().title,
        Some(vec![
            Paragraph {
                align: Some(TextAlign::Center),
                runs: vec![
                    Run {
                        bold: true,
                        font_size: Some(12.0),
                        ..run("Sales ")
                    },
                    Run {
                        color: Some("#cc0000".to_owned()),
                        ..run("by Sales by Region")
                    },
                ],
            },
            Paragraph {
                align: None,
                runs: vec![Run {
                    color: Some("#cc0000".to_owned()),
                    ..run("Æ ")
                }],
            },
        ])
    );
    let notes: Vec<&str> = input
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("title") && d.message.contains("zone 9 "))
        .map(|d| d.message.as_str())
        .collect();
    // What the runs leave unset (a size, a color, a font) takes Tableau's established default for a
    // worksheet title in its default theme, so only the link is reported.
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("the link `https://example.invalid/` of its title"),
        "{notes:?}"
    );
}

#[test]
fn a_legend_title_takes_its_formatted_text_and_the_style_theme() {
    use rfm_ir::app::{Paragraph, Run, TextAlign, ZoneRender};
    use rfm_ir::workbook::FormattedText;
    use rfm_ir::workbook::style::{Format, StyleRule, StyleTheme};
    use rfm_ir::workbook::text::TextRun;

    let legend_title = |input: &rfm_ir::app::AppInput| {
        input
            .dashboards
            .iter()
            .flat_map(|d| &d.zones)
            .find_map(|z| match &z.content {
                ZoneRender::Legend { title, .. } => Some(title.clone()),
                _ => None,
            })
            .expect("a legend zone")
    };
    let (mut prepared, capture) = prepare();
    assert_eq!(
        legend_title(&rfm_assemble::build(&prepared.inputs(Some(&capture)))),
        None,
        "the default theme's unformatted title is the library's"
    );

    prepared.workbook.style.theme = Some(StyleTheme {
        name: Some("clean".to_owned()),
        value: None,
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let title = legend_title(&input).expect("the clean theme's legend title");
    assert_eq!(title.len(), 1);
    assert_eq!(title[0].align, None);
    let run = &title[0].runs[0];
    assert_eq!(
        (
            run.bold,
            run.font_family.as_deref(),
            run.color.as_deref(),
            run.font_size
        ),
        (true, Some("Arial"), Some("#555555"), None)
    );

    let worksheet = prepared
        .workbook
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Monthly Sales")
        .unwrap();
    worksheet.style.push(StyleRule {
        element: "legend-title-text".to_owned(),
        formats: vec![Format {
            attr: "color".to_owned(),
            value: Some("Customer segment".to_owned()),
            field: Some("[federated.golden].[none:Segment:nk]".to_owned()),
            scope: None,
            class: None,
            data_class: None,
            format_id: None,
            text: Some(FormattedText {
                runs: vec![TextRun {
                    text: "Customer segment".to_owned(),
                    font_alignment: Some("1".to_owned()),
                    font_size: Some("8".to_owned()),
                    ..TextRun::default()
                }],
                references: Vec::new(),
            }),
        }],
        encodings: Vec::new(),
    });
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    assert_eq!(
        legend_title(&input),
        Some(vec![Paragraph {
            align: Some(TextAlign::Center),
            runs: vec![Run {
                text: "Customer segment".to_owned(),
                bold: true,
                font_family: Some("Arial".to_owned()),
                font_size: Some(8.0),
                color: Some("#555555".to_owned()),
                ..Run::default()
            }],
        }])
    );
}

#[test]
fn grid_lines_follow_the_theme_hidden_axes_under_a_named_one_every_axis_under_clean() {
    use rfm_ir::visual::LineFormat;
    use rfm_ir::workbook::style::StyleTheme;

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.table.rows.slots.len() + w.table.columns.slots.len() > 0)
        .expect("a worksheet with an axis");
    let sheet = plan.id.clone();
    for slot in plan
        .table
        .rows
        .slots
        .iter_mut()
        .chain(&mut plan.table.columns.slots)
    {
        for axis in &mut slot.axes {
            axis.visible = false;
            axis.lines.grid = None;
        }
    }
    let grids = |prepared: &rfm_assemble::stages::Prepared| -> Vec<Option<LineFormat>> {
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let module = input.sheets.iter().find(|s| s.id == sheet).unwrap();
        let axes = &module.chart.as_ref().expect("a chart").axes;
        assert!(!axes.is_empty() && axes.iter().all(|a| a.hidden));
        axes.iter().map(|a| a.lines.grid.clone()).collect()
    };
    assert!(
        grids(&prepared).iter().all(Option::is_none),
        "the library's grid"
    );

    prepared.workbook.style.theme = Some(StyleTheme {
        name: Some("custom".to_owned()),
        value: None,
    });
    assert!(
        grids(&prepared)
            .iter()
            .all(|g| g == &Some(LineFormat::Hidden))
    );

    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.id == sheet)
        .unwrap();
    for slot in plan
        .table
        .rows
        .slots
        .iter_mut()
        .chain(&mut plan.table.columns.slots)
    {
        for axis in &mut slot.axes {
            axis.visible = true;
        }
    }
    let visible_grids = |prepared: &rfm_assemble::stages::Prepared| -> Vec<Option<LineFormat>> {
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let module = input.sheets.iter().find(|s| s.id == sheet).unwrap();
        let axes = &module.chart.as_ref().expect("a chart").axes;
        axes.iter().map(|a| a.lines.grid.clone()).collect()
    };
    assert!(
        visible_grids(&prepared).iter().all(Option::is_none),
        "a visible axis keeps the library's grid under a theme other than `clean`"
    );
    prepared.workbook.style.theme = Some(StyleTheme {
        name: Some("clean".to_owned()),
        value: None,
    });
    let clean = visible_grids(&prepared);
    assert!(!clean.is_empty() && clean.iter().all(|g| g == &Some(LineFormat::Hidden)));
}

#[test]
fn a_color_legend_on_a_worksheet_that_colors_by_no_field_draws_nothing() {
    use rfm_ir::app::ZoneRender;

    let legend = |color: &str| {
        let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
        let segment = "<color column='[federated.golden].[none:Segment:nk]' />";
        assert!(twb.contains(segment));
        let (prepared, capture) = prepare_twb(twb.replacen(segment, color, 1));
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        input
            .dashboards
            .iter()
            .flat_map(|d| &d.zones)
            .find(|z| z.zone_id == Some(12))
            .map(|z| z.content.clone())
    };
    // Tableau leaves the legend's zone empty once its worksheet colours its marks by no field.
    assert_eq!(legend(""), None);
    // A worksheet coloured by another field keeps the legend a placeholder: what Tableau draws
    // there is not established.
    assert!(matches!(
        legend("<color column='[federated.golden].[none:Region:nk]' />"),
        Some(ZoneRender::Placeholder { .. })
    ));
}

fn prepare_with_controls() -> (rfm_assemble::stages::Prepared, OracleCapture) {
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let web = "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />";
    let controls = "\
<zone h='14500' id='13' mode='dropdown' name='Monthly Sales' param='[federated.golden].[none:Segment:nk]' type-v2='filter' w='16000' x='84000' y='42000' />\
<zone h='14500' id='14' mode='checklist' name='Monthly Sales' param='[federated.golden].[tmn:Order Date:qk]' type-v2='filter' w='16000' x='84000' y='56500' />\
<zone custom-title='true' h='14500' id='15' mode='compact' param='[Parameters].[Parameter 1]' type-v2='paramctrl' w='16000' x='84000' y='71000'>\
<formatted-text><run>Break down</run><run>Æ&#10;</run><run>by</run></formatted-text></zone>\
<zone custom-title='true' h='14500' id='16' mode='compact' param='[Parameters].[Parameter 1]' type-v2='paramctrl' w='16000' x='84000' y='85500'>\
<formatted-text><run>Breakdown</run></formatted-text></zone>";
    let style = "<style-rule element='quick-filter'>\
<format attr='title' field='[federated.golden].[none:Segment:nk]' value='Pick a segment' />\
</style-rule>";
    let line_chart =
        "<style />\n        <panes>\n          <pane>\n            <mark class='Line' />";
    assert!(twb.contains(web) && twb.contains(line_chart));
    let twb = twb.replace(web, controls).replacen(
        line_chart,
        &line_chart.replace("<style />", &format!("<style>{style}</style>")),
        1,
    );
    assert!(twb.contains("Pick a segment"));
    prepare_twb(twb)
}

/// The golden workbook and capture, with the workbook's text changed.
fn prepare_twb(twb: String) -> (rfm_assemble::stages::Prepared, OracleCapture) {
    let fixture = TwbxBuilder::new()
        .file("golden-orders.twb", twb.into_bytes())
        .file("Image/logo.svg", read("logo.svg"))
        .write_temp("golden-changed.twbx");
    let capture: OracleCapture = serde_json::from_slice(&read("capture.json")).unwrap();
    let prepared = rfm_assemble::stages::prepare(fixture.path(), Some(&capture)).unwrap();
    (prepared, capture)
}

#[test]
fn a_title_leaves_out_a_field_that_an_action_filters_in_another_input() {
    // The worksheet saved a filter that keeps every region, and none for the action.
    let edits = [
        (
            "<table>",
            "<layout-options><title><formatted-text>\
             <run>For &lt;[federated.golden].[none:Region:nk]&gt; here</run>\
             </formatted-text></title></layout-options><table>",
        ),
        (
            "</datasource-dependencies>",
            "<column datatype='string' name='[Region]' role='dimension' type='nominal' />\
             <column-instance column='[Region]' derivation='None' name='[none:Region:nk]' \
             pivot='key' type='nominal' /></datasource-dependencies>",
        ),
        (
            "<aggregation value='true' />",
            "<filter class='categorical' column='[federated.golden].[none:Region:nk]'>\
             <groupfilter function='level-members' level='[none:Region:nk]' /></filter>\
             <aggregation value='true' />",
        ),
    ];
    // The filter can also stand on a field an action made, with the region as its level: left over
    // from an action it does not name, or the live action's own, which the title then follows.
    let own = " user:ui-action-filter='[Action1_Region]'";
    for (target, made_by, saved_field, want) in [
        ("Totals", None, "Region", "For  here"),
        ("Totals", Some(""), "Region", "For  here"),
        ("Totals", Some(own), "Region", "For All here"),
        ("Monthly Sales", None, "Region", "For All here"),
        ("Monthly Sales", Some(""), "Region", "For All here"),
        ("Totals", None, "Segment", "For All here"),
    ] {
        let twb = String::from_utf8(read("golden-orders.twb"))
            .unwrap()
            .replace("name='Totals' show-title='false'", "name='Totals'")
            .replace(
                "name='target' value='Totals'",
                &format!("name='target' value='{target}'"),
            );
        let twb = twb.replacen(
            "<extract count='-1'",
            "<group name='[Action (Region)]' user:auto-column='sheet_link'>\
             <groupfilter function='crossjoin'>\
             <groupfilter function='level-members' level='[Region]' />\
             </groupfilter></group><extract count='-1'",
            1,
        );
        let at = twb.find("<worksheet name='Totals'>").unwrap();
        let mut sheet = twb[at..].to_owned();
        for (old, new) in edits {
            sheet = sheet.replacen(old, &new.replace("Region", saved_field), 1);
        }
        if let Some(names) = made_by {
            sheet = sheet
                .replacen(
                    "<filter class='categorical' column='[federated.golden].[none:Region:nk]'>",
                    "<filter class='categorical' column='[federated.golden].[Action (Region)]'>",
                    1,
                )
                .replacen(
                    "level='[none:Region:nk]' /></filter>",
                    &format!("level='[none:Region:nk]'{names} /></filter>"),
                    1,
                );
        }
        let (prepared, capture) = prepare_twb(format!("{}{sheet}", &twb[..at]));
        let data = data(&prepared);
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        let title = input
            .sheets
            .iter()
            .find(|s| s.name == "Totals")
            .and_then(|s| s.chart.as_ref()?.title.as_ref())
            .unwrap();
        let drawn: String = title[0].runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(drawn, want, "{target}, {made_by:?}, {saved_field}");
        assert_eq!(
            title[0].runs.iter().any(|r| r.input.is_some()),
            made_by == Some(own)
        );
        assert_eq!(
            input
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "ASM0202"),
            want == "For  here"
        );
    }
}

#[test]
fn a_filter_title_shows_its_input_or_only_a_proved_saved_all() {
    use rfm_ir::layout::ZoneContent;
    use rfm_ir::plan::{
        FilterPredicate, FilterShape, FilterSource, Literal, PlanInput, ScalarType, ValueSpan,
    };
    use rfm_ir::workbook::text::{TextReference, TextReferenceTarget, TextRun};
    use rfm_ir::workbook::{FieldRef, FormattedText, GroupFilterFunction};

    let aliases_off = std::cell::Cell::new(false);
    let chart = |selection: &str,
                 make_inputs: &dyn Fn(&rfm_ir::workbook::Worksheet) -> Vec<PlanInput>,
                 field: &str| {
        let twb = String::from_utf8(read("golden-orders.twb"))
            .unwrap()
            .replace(
                "<alias key='&quot;Corporate&quot;' value='Business' />",
                "<alias key='&quot;Corporate&quot;' value='Business' />\
                 <alias key='&quot;Home Office&quot;' value='Home' />\
                 <alias key='2021' value='Last year' />\
                 <alias key='%null%' value='No segment' />",
            );
        let twb = twb.replacen(
            "<extract count='-1'",
            "<group name='[Action (MONTH(Order Date))]' user:auto-column='sheet_link'>\
             <groupfilter function='crossjoin'>\
             <groupfilter function='level-members' level='[mn:Order Date:ok]' />\
             </groupfilter></group><extract count='-1'",
            1,
        );
        // A column of the same name in another data source has aliases of its own.
        let twb = twb.replacen(
            "<datasources>",
            "<datasources><datasource caption='Other' name='federated.other' version='18.1'>\
             <column datatype='string' name='[Segment]' role='dimension' type='nominal'><aliases>\
             <alias key='&quot;Consumer&quot;' value='Elsewhere' /></aliases></column></datasource>",
            1,
        );
        let golden = "name='federated.golden' version='18.1'>";
        let twb = if aliases_off.get() {
            twb.replacen(golden, &format!("{golden}<aliases enabled='no' />"), 1)
        } else {
            twb
        };
        let at = twb.find("<worksheet name='Sales by Region'>").unwrap();
        let end = at + twb[at..].find("<aggregation value='true' />").unwrap();
        let segment = "\
            <column name='[Segment]' datatype='string' role='dimension' type='nominal' />\
            <column-instance column='[Segment]' derivation='None' name='[none:Segment:nk]' pivot='key' type='nominal' />\
            <column name='[Order Date]' datatype='date' role='dimension' type='ordinal' />\
            <column-instance column='[Order Date]' derivation='Month' name='[mn:Order Date:ok]' pivot='key' type='ordinal' />\
            <column-instance column='[Order Date]' derivation='Quarter' name='[qr:Order Date:ok]' pivot='key' type='ordinal' />\
            <column-instance column='[Order Date]' derivation='Weekday' name='[wd:Order Date:ok]' pivot='key' type='ordinal' />\
            <column-instance column='[Order Date]' derivation='Day' name='[dy:Order Date:ok]' pivot='key' type='ordinal' />\
            <column-instance column='[Order Date]' derivation='Week' name='[wk:Order Date:ok]' pivot='key' type='ordinal' />\
            <column-instance column='[Order Date]' derivation='MY' name='[my:Order Date:ok]' pivot='key' type='ordinal' />\
            <column-instance column='[Order Date]' derivation='Year' name='[yr:Order Date:ok]' pivot='key' type='ordinal' />";
        let head = format!(
            "{}{}",
            &twb[..at],
            twb[at..end].replace(
                "</datasource-dependencies>",
                &format!("{segment}</datasource-dependencies>")
            )
        );
        let twb = format!("{head}{selection}{}", &twb[end..]);
        let (mut prepared, capture) = prepare_twb(twb);
        let sheet = prepared
            .workbook
            .worksheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .unwrap();
        let mut data = data(&prepared);
        data.set_inputs(make_inputs(sheet));
        let title = prepared.layout.dashboards[0].zones.iter_mut().find_map(|zone| {
            matches!(&zone.content, Some(ZoneContent::Worksheet { worksheet }) if *worksheet == sheet.id)
                .then_some(zone.title.as_mut())
                .flatten()
        }).unwrap();
        let reference = format!("<[federated.golden].{field}>");
        title.shown = true;
        title.text = Some(FormattedText {
            runs: vec![TextRun {
                text: format!("For {reference} here"),
                ..TextRun::default()
            }],
            references: vec![TextReference {
                target: TextReferenceTarget::Field {
                    field: FieldRef::new(Some("federated.golden"), field),
                },
                start: 4,
                end: 4 + reference.len(),
                first_run: 0,
                last_run: 0,
            }],
        });
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        let chart = input
            .sheets
            .iter()
            .find(|s| s.id == sheet.id)
            .unwrap()
            .chart
            .as_ref()
            .unwrap();
        let runs = chart.title.as_ref().unwrap()[0].runs.clone();
        let omitted = input.diagnostics.iter().any(|d| {
            d.code.as_str() == "ASM0202"
                && d.message.contains(
                    "title of worksheet `Sales by Region` shows values the app does not have: \
                     a field is left out, anything else is drawn as written",
                )
        });
        (runs, omitted)
    };
    let control =
        |sheet: &rfm_ir::workbook::Worksheet, shape, value_type, default| PlanInput::Filter {
            id: "control:segment".to_owned(),
            caption: "Segment choice".to_owned(),
            shape,
            value_types: vec![value_type],
            source: FilterSource::Control {
                group: None,
                filters: vec![sheet.filters[0].id.clone()],
                worksheets: vec![sheet.id.clone()],
            },
            default,
        };
    let member = |value: &str| Literal::String {
        value: value.to_owned(),
    };
    let members = |xs: &[&str]| FilterPredicate::In {
        values: xs.iter().map(|x| member(x)).collect(),
        ranges: Vec::new(),
    };
    let field = "[none:Segment:nk]";
    let filter = |selection: &str| {
        format!(
            "<filter class='categorical' column='[federated.golden].{field}'>{selection}</filter>"
        )
    };
    let all = filter("<groupfilter function='level-members' level='[none:Segment:nk]' />");
    for (predicate, kind, want) in [
        (members(&["Consumer"]), ScalarType::String, "Consumer"),
        (members(&["Corporate"]), ScalarType::String, "Business"),
        (
            FilterPredicate::In {
                values: vec![Literal::Integer { value: 2020 }],
                ranges: Vec::new(),
            },
            ScalarType::Integer,
            "2020",
        ),
        (
            FilterPredicate::In {
                values: vec![Literal::Integer { value: 2021 }],
                ranges: Vec::new(),
            },
            ScalarType::Integer,
            "Last year",
        ),
        (
            FilterPredicate::In {
                values: vec![Literal::Null],
                ranges: Vec::new(),
            },
            ScalarType::String,
            "No segment",
        ),
        (FilterPredicate::All, ScalarType::String, "All"),
        (FilterPredicate::Empty, ScalarType::String, "None"),
        (members(&["A", "B"]), ScalarType::String, "A & B"),
        (members(&["A", "B", "C"]), ScalarType::String, "A, B, C"),
        (
            members(&["A", "B", "C", "D"]),
            ScalarType::String,
            "A, B, C and 1 more",
        ),
        (
            members(&["A", "B", "C", "D", "E"]),
            ScalarType::String,
            "A, B, C and 2 more",
        ),
    ] {
        let (runs, omitted) = chart(
            &all,
            &|s| vec![control(s, FilterShape::Members, kind, predicate.clone())],
            field,
        );
        assert!(!omitted, "{want}");
        let run = runs
            .iter()
            .find(|r| r.input.as_deref() == Some("segmentChoice"))
            .unwrap();
        assert_eq!(run.text, want);
        for (value, label) in [("Corporate", "Business"), ("Home Office", "Home")] {
            assert!(
                run.aliases
                    .iter()
                    .any(|a| a.value == member(value) && a.label == label)
            );
        }
    }
    // Aliases the workbook switches off are not used.
    aliases_off.set(true);
    for (value, want) in [(member("Corporate"), "Corporate"), (Literal::Null, "Null")] {
        let default = FilterPredicate::In {
            values: vec![value],
            ranges: Vec::new(),
        };
        let (runs, _) = chart(
            &all,
            &|s| {
                vec![control(
                    s,
                    FilterShape::Members,
                    ScalarType::String,
                    default.clone(),
                )]
            },
            field,
        );
        let run = runs.iter().find(|r| r.input.is_some()).unwrap();
        assert_eq!(run.text, want);
        assert!(run.aliases.is_empty());
    }
    aliases_off.set(false);
    // A state that is not a plain list of members has no known text.
    for default in [
        FilterPredicate::NotIn {
            values: vec![member("Consumer")],
            ranges: Vec::new(),
        },
        FilterPredicate::In {
            values: vec![Literal::Integer { value: 2020 }],
            ranges: vec![ValueSpan {
                min: Literal::Integer { value: 2022 },
                max: Literal::Integer { value: 2024 },
            }],
        },
    ] {
        let (runs, omitted) = chart(
            &all,
            &|s| {
                vec![control(
                    s,
                    FilterShape::Members,
                    ScalarType::Integer,
                    default.clone(),
                )]
            },
            field,
        );
        assert!(omitted, "{default:?}");
        assert!(runs.iter().all(|r| r.input.is_none()));
    }
    // A filter on another field, set by a control or by an action, is not this title's.
    let region = filter(
        "<groupfilter function='member' level='[none:Region:nk]' member='&quot;East&quot;' />",
    )
    .replace(
        "column='[federated.golden].[none:Segment:nk]'",
        "column='[federated.golden].[none:Region:nk]'",
    );
    let both = format!("{all}{region}");
    for action in [false, true] {
        let on_region = |s: &rfm_ir::workbook::Worksheet| {
            let held = s
                .filters
                .iter()
                .find(|f| f.field.name == "[none:Region:nk]");
            let filter = held.unwrap().id.clone();
            let (id, source) = if action {
                let source = FilterSource::Action {
                    actions: vec![],
                    worksheet: s.id.clone(),
                };
                (format!("action:{filter}"), source)
            } else {
                let source = FilterSource::Control {
                    group: None,
                    filters: vec![filter],
                    worksheets: vec![s.id.clone()],
                };
                ("control:region".to_owned(), source)
            };
            vec![PlanInput::Filter {
                id,
                caption: "Region choice".to_owned(),
                shape: FilterShape::Members,
                value_types: vec![ScalarType::String],
                source,
                default: members(&["East"]),
            }]
        };
        let (runs, omitted) = chart(&both, &on_region, field);
        assert!(!omitted);
        assert!(runs.iter().all(|r| r.input.is_none()));
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            "For All here"
        );
        // A field the query holds shows its value, not the state of its filter.
        let (runs, omitted) = chart(&both, &on_region, "[none:Region:nk]");
        assert!(!omitted);
        assert!(runs.iter().any(|r| r.field.is_some()));
        assert!(runs.iter().all(|r| r.input.is_none()));
    }
    let (runs, omitted) = chart(&all, &|_| vec![], field);
    assert!(!omitted);
    assert!(runs.iter().all(|r| r.input.is_none()));
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "For All here"
    );
    let selected = filter(
        "<groupfilter function='member' level='[none:Segment:nk]' member='&quot;Consumer&quot;' />",
    );
    let emptied = format!("{all}{}", filter(
        "<groupfilter function='union'><groupfilter function='empty-level' level='[none:Segment:nk]' /></groupfilter>",
    ).replace("column='[federated.golden].[none:Segment:nk]'", "column='[federated.golden].[none:Region:nk]'"));
    // A second filter on the field that keeps one member: the state is not `All`.
    let narrowed = format!(
        "{all}{}",
        selected.replace(
            "column='[federated.golden].[none:Segment:nk]'",
            "column='[federated.golden].[Segment]'",
        )
    );
    // The field of the same name in another data source is another field.
    let elsewhere = all.replace("[federated.golden]", "[federated.other]");
    for (selection, inputs) in [
        (&selected[..], Vec::new()),
        (&narrowed, Vec::new()),
        (&elsewhere, Vec::new()),
        (&emptied, Vec::new()),
        ("", Vec::new()),
        (&all, vec![(FilterShape::Members, ScalarType::Date)]),
        (&all, vec![(FilterShape::Range, ScalarType::Integer)]),
        (&all, vec![(FilterShape::Members, ScalarType::String); 2]),
    ] {
        let (runs, omitted) = chart(
            selection,
            &|s| {
                inputs
                    .iter()
                    .map(|&(shape, kind)| control(s, shape, kind, FilterPredicate::All))
                    .collect()
            },
            field,
        );
        assert!(omitted, "{selection}, {inputs:?}");
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            "For  here"
        );
    }
    let action_filter = all.replace(
        "column='[federated.golden].[none:Segment:nk]'",
        "column='[federated.golden].[Segment]'",
    );
    // An action's filter stands on a column of its own; the title names the level it selects.
    let action_column = all
        .replace(
            "column='[federated.golden].[none:Segment:nk]'",
            "column='[federated.golden].[Action (Segment)]'",
        )
        .replace("level='[none:Segment:nk]'", "level='[Segment]'");
    for (selection, field) in [(&action_filter, field), (&action_column, "[Segment]")] {
        let (runs, omitted) = chart(
            selection,
            &|s| {
                vec![PlanInput::Filter {
                    id: format!("action:{}", s.filters[0].id),
                    caption: "Segment selection".to_owned(),
                    source: FilterSource::Action {
                        actions: vec![],
                        worksheet: s.id.clone(),
                    },
                    shape: FilterShape::Members,
                    value_types: vec![ScalarType::String],
                    default: members(&["Corporate"]),
                }]
            },
            field,
        );
        assert!(!omitted, "{selection}");
        assert!(
            runs.iter()
                .any(|r| r.text == "Business" && r.input.as_deref() == Some("segmentSelection"))
        );
    }
    let (runs, omitted) = chart("", &|_| vec![], "[none:Region:nk]");
    assert!(!omitted);
    assert!(runs.iter().any(|r| r.field.is_some() && r.input.is_none()));

    let context = selected.replace(
        "<filter class='categorical'",
        "<filter class='categorical' context='true'",
    );
    let (runs, omitted) = chart(
        &context,
        &|s| {
            assert!(s.filters[0].context);
            vec![control(
                s,
                FilterShape::Members,
                ScalarType::String,
                members(&["Consumer"]),
            )]
        },
        field,
    );
    assert!(!omitted);
    assert!(
        runs.iter()
            .any(|r| r.input.is_some() && r.text == "Consumer")
    );
    let wildcard = filter(
        "<groupfilter expression='CONTAINS(LOWER([Segment]),&quot;c&quot;)' function='filter' \
         user:ui-marker='filter-by' user:ui-pattern_text='c' user:ui-pattern_type='contains'>\
         <groupfilter function='level-members' level='[none:Segment:nk]' /></groupfilter>",
    );
    let (runs, omitted) = chart(
        &wildcard,
        &|s| {
            assert_eq!(
                s.filters[0].selection.as_ref().map(|s| &s.function),
                Some(&GroupFilterFunction::Filter)
            );
            vec![]
        },
        field,
    );
    assert!(omitted);
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "For  here"
    );

    let date_members = |values: &[i64]| {
        FilterPredicate::members(
            values
                .iter()
                .map(|&value| Literal::Integer { value })
                .collect(),
        )
    };
    for (part, value) in [
        ("mn", 5),
        ("qr", 2),
        ("wd", 2),
        ("dy", 7),
        ("wk", 12),
        ("my", 202405),
        ("yr", 2024),
    ] {
        let field = format!("[{part}:Order Date:ok]");
        let filter = |selection: &str| {
            format!(
                "<filter class='categorical' column='[federated.golden].{field}'>{selection}</filter>"
            )
        };
        let selected = filter(&format!(
            "<groupfilter function='member' level='{field}' member='{value}' />"
        ));
        let all = filter(&format!(
            "<groupfilter function='level-members' level='{field}' />"
        ));
        let mut cases = vec![
            (&selected, date_members(&[value]), value.to_string()),
            (&all, FilterPredicate::All, "All".to_owned()),
        ];
        if part == "mn" {
            cases.push((&selected, date_members(&[5, 6]), "5 & 6".to_owned()));
        }
        for (selection, state, want) in cases {
            let (runs, omitted) = chart(
                selection,
                &|s| {
                    vec![control(
                        s,
                        FilterShape::Members,
                        ScalarType::Integer,
                        state.clone(),
                    )]
                },
                &field,
            );
            assert_eq!(omitted, part != "yr", "{field}: {state:?}");
            if part == "yr" {
                assert!(runs.iter().any(|r| r.input.is_some() && r.text == want));
            } else {
                assert!(runs.iter().all(|r| r.input.is_none()));
                assert_eq!(
                    runs.iter().map(|r| r.text.as_str()).collect::<String>(),
                    "For  here"
                );
            }
        }
        let (runs, omitted) = chart(&all, &|_| vec![], &field);
        assert!(!omitted);
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            "For All here"
        );
        let (runs, omitted) = chart(&selected, &|_| vec![], &field);
        assert!(omitted);
        assert!(runs.iter().all(|r| r.input.is_none()));
    }
    let action = "<filter class='categorical' column='[federated.golden].[Action (MONTH(Order Date))]'>\
                  <groupfilter function='level-members' level='[mn:Order Date:ok]' \
                   user:ui-action-filter='[Action8_PAIR]' user:ui-enumeration='all' \
                   user:ui-marker='enumerate' /></filter>";
    for default in [date_members(&[5]), FilterPredicate::All] {
        let (runs, omitted) = chart(
            action,
            &|s| {
                vec![PlanInput::Filter {
                    id: format!("action:{}", s.filters[0].id),
                    caption: "Month selection".to_owned(),
                    source: FilterSource::Action {
                        actions: vec![],
                        worksheet: s.id.clone(),
                    },
                    shape: FilterShape::Members,
                    value_types: vec![ScalarType::Integer],
                    default: default.clone(),
                }]
            },
            "[mn:Order Date:ok]",
        );
        assert!(
            omitted,
            "the action's month must not be written: {default:?}"
        );
        assert!(runs.iter().all(|r| r.input.is_none()));
    }
}

#[test]
fn a_lost_text_mark_label_leaves_the_marks_without_placeholder_text() {
    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen(
            "<mark class='Bar' />",
            "<mark class='Text' />\
         <customized-label><formatted-text>\
         <run>&lt;[federated.golden].[none:Lost:nk]&gt;</run>\
         </formatted-text></customized-label>",
            1,
        );
    let (prepared, capture) = prepare_twb(twb);
    assert!(prepared.visual.diagnostics.iter().any(|diagnostic| {
        diagnostic.code.as_str() == "VIS0701"
            && diagnostic.message.contains("none:Lost:nk")
            && diagnostic.message.ends_with(
                "does not resolve and is left out, in a label or tooltip with its whole line",
            )
    }));
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert!(
        !input
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "ASM0104")
    );
    let sheet = input
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Sales by Region")
        .unwrap();
    let chart = sheet.chart.as_ref().expect("the sheet must still draw");
    assert_eq!(chart.layers.len(), 1, "the text marks must stay");
    let layer = &chart.layers[0];
    assert!(layer.label.is_empty());
    assert!(
        layer.label_text.as_ref().is_some_and(Vec::is_empty),
        "a lost field is not a default label: {:?}",
        layer.label_text
    );
}

#[test]
fn a_text_mark_with_nothing_on_text_still_draws_abc() {
    use rfm_ir::app::MarkTextPart;

    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen("<mark class='Bar' />", "<mark class='Text' />", 1);
    let (prepared, capture) = prepare_twb(twb);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let chart = input
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Sales by Region")
        .and_then(|sheet| sheet.chart.as_ref())
        .expect("the sheet must still draw");
    assert_eq!(
        chart.layers[0].label_text,
        Some(vec![MarkTextPart::text("Abc")])
    );
}

#[test]
fn a_tooltip_drops_the_whole_line_of_a_lost_field() {
    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen(
            "<mark class='Bar' />",
            "<mark class='Bar' />\
         <customized-tooltip><formatted-text>\
         <run>Before&#10;Not available: &lt;[federated.golden].[none:Lost:nk]&gt;&#10;After</run>\
         </formatted-text></customized-tooltip>",
            1,
        );
    let (prepared, capture) = prepare_twb(twb);
    let app = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let layer = &app
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap()
        .chart
        .as_ref()
        .unwrap()
        .layers[0];
    let parts = serde_json::to_value(&layer.tooltip_text).unwrap();
    assert_eq!(
        parts
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<String>(),
        "Before\nAfter"
    );
}

#[test]
fn label_and_tooltip_lines_with_a_lost_field_go_whole() {
    const LOST: &str = "&lt;[federated.golden].[none:Lost:nk]&gt;";
    const SALES: &str = "&lt;[federated.golden].[sum:Sales:qk]&gt;";
    for kind in ["label", "tooltip"] {
        let after = "<run fontname='Georgia' fontsize='13' bold='true'>B</run>";
        let lost = format!("<run fontname='Verdana' fontsize='18'>Now {SALES} of {LOST}</run>");
        let first = format!("{lost}<run>&#10;A&#10;</run>{after}");
        let middle = format!("<run>A&#10;</run>{lost}<run>&#10;</run>{after}");
        let last = format!("<run>A&#10;</run>{after}<run>&#10;</run>{lost}");
        let lost_twice = format!("{lost}<run>&#10;</run>{lost}");
        for (body, expected) in [
            (&first, "A\nB"),
            (&middle, "A\nB"),
            (&last, "A\nB"),
            (&lost, ""),
            (&lost_twice, ""),
        ] {
            let encoding = if kind == "label" { "text" } else { "tooltip" };
            let xml = format!(
                "<mark class='Text' />\
                 <encodings><{encoding} column='[federated.golden].[sum:Sales:qk]' /></encodings>\
                 <customized-{kind}><formatted-text>{body}</formatted-text></customized-{kind}>"
            );
            let twb = String::from_utf8(read("golden-orders.twb"))
                .unwrap()
                .replacen("<mark class='Bar' />", &xml, 1);
            let (prepared, capture) = prepare_twb(twb);
            let data = data(&prepared);
            let app = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
            let chart = app
                .sheets
                .iter()
                .find(|s| s.name == "Sales by Region")
                .and_then(|s| s.chart.as_ref())
                .expect("the marks must stay");
            assert_eq!(chart.layers.len(), 1);
            let layer = &chart.layers[0];
            let parts = if kind == "label" {
                assert_eq!(layer.label.len(), 1, "the shelf field must stay");
                &layer.label_text
            } else {
                &layer.tooltip_text
            };
            let parts = parts
                .as_ref()
                .expect("an empty template must not fall back");
            let drawn: String = parts
                .iter()
                .map(|p| match p {
                    rfm_ir::app::MarkTextPart::Text { text, .. } => text.as_str(),
                    _ => panic!("{kind} retained a field from its lost line: {p:?}"),
                })
                .collect();
            assert_eq!(drawn, expected, "{kind}: {body}");
            if kind == "tooltip" && !expected.is_empty() {
                assert!(parts.iter().any(|p| matches!(
                    p,
                    rfm_ir::app::MarkTextPart::Text { text, style, .. }
                        if text == "B"
                            && style.as_ref().and_then(|s| s.font_family.as_deref()) == Some("Georgia")
                )));
            }
        }
    }

    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen(
            "<mark class='Bar' />",
            &format!(
                "<mark class='Text' /><customized-label><formatted-text>\
                 <run fontname='Verdana' fontsize='18'>Now {SALES} of {LOST}</run>\
                 <run>&#10;</run><run fontname='Georgia' fontsize='13' bold='true'>Kept {SALES}</run>\
                 </formatted-text></customized-label>"
            ),
            1,
        );
    let (prepared, capture) = prepare_twb(twb);
    let app = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let layer = &app
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .and_then(|s| s.chart.as_ref())
        .unwrap()
        .layers[0];
    assert_eq!(layer.label_font_size, Some(13.0));
    assert_eq!(layer.label_font_family.as_deref(), Some("Georgia"));
    assert_eq!(layer.label_bold, Some(true));
    assert!(matches!(
        layer.label_text.as_deref(),
        Some([rfm_ir::app::MarkTextPart::Text { text, .. }, _]) if text == "Kept "
    ));
}

fn aliased_fields(source: &str, dependency: &str) -> AppInput {
    let columns = |name: &str| {
        format!(
            "<column name='[Answer]' datatype='string' role='dimension' type='nominal'>\
                <calculation class='tableau' formula='&quot;A&quot;'/>\
                <aliases><alias key='&quot;A&quot;' value='{name}'/></aliases>\
            </column>"
        )
    };
    let sheet = |name: &str, label: &str| {
        let local = columns(label);
        format!(
            "<worksheet name='{name}'><table><view>\
                <datasources><datasource name='ds'/><datasource name='Parameters'/></datasources>\
                {dependency}<datasource-dependencies datasource='ds'>\
                    <column name='[Before]' datatype='string' role='dimension' type='nominal'>\
                        <aliases><alias key='&quot;A&quot;' value='Not this column'/></aliases></column>{local}\
                    <column-instance column='[Answer]' derivation='None' name='[none:Answer:nk]' pivot='key' type='nominal'/>\
                    <column-instance column='[Answer]' derivation='Count' name='[cnt:Answer:qk]' pivot='key' type='quantitative'/>\
                </datasource-dependencies>\
            </view><panes><pane><mark class='Text'/><encodings>\
                <text column='[ds].[none:Answer:nk]'/>\
                <text column='[Parameters].[Choice]'/>\
                <text column='[ds].[cnt:Answer:qk]'/>\
                <tooltip column='[Parameters].[Choice]'/>\
            </encodings></pane></panes><rows/><cols/></table></worksheet>"
        )
    };
    let xml = format!(
        "<workbook version='18.1'><datasources>\
            <datasource name='ds'>{source}</datasource>\
            <datasource name='other'>{decoy}</datasource>\
            <datasource name='Parameters' inline='true' hasconnection='false'>\
                <column name='[Decoy]' caption='Choice' datatype='integer' value='2022' param-domain-type='list' role='measure' type='ordinal'>\
                    <members><member value='2022' alias='Not this parameter'/></members>\
                </column>\
                <column name='[Choice]' caption='Choice' datatype='integer' value='2022' alias='Saved value' param-domain-type='list' role='measure' type='ordinal'>\
                    <members><member value='2022' alias='2022'/><member value='5' alias='First'/>\
                        <member value='5' alias='Second'/><member value='6' alias='Sixth'/>\
                        <member value='6' alias='Sixth'/><member value='7'/><member value='8' alias='Eighth'/>\
                        <member value='9'/><member value='10'/><member value='11' alias='Eleventh'/></members>\
                    <aliases><alias key='2022.0' value='2022'/><alias key='6' value='Sixth'/>\
                        <alias key='9.0' value='Ninth'/><alias key='10' value='Tenth'/><alias key='11' value='Not eleventh'/></aliases>\
                </column>\
            </datasource>\
        </datasources><worksheets>{left}{right}</worksheets>\
        <dashboards><dashboard name='Board'><zones><zone id='1' type-v2='layout-basic' w='100000' h='100000'>\
            <zone id='2' name='Left' w='50000' h='100000'/><zone id='3' name='Right' x='50000' w='50000' h='100000'/>\
        </zone></zones></dashboard></dashboards></workbook>",
        decoy = columns("Other source"),
        left = sheet("Left", "Left label"),
        right = sheet("Right", "Right label"),
    );
    let fixture = TwbxBuilder::new()
        .file("alias.twb", xml.into_bytes())
        .write_temp("alias.twbx");
    let prepared = rfm_assemble::stages::prepare(fixture.path(), None).unwrap();
    rfm_assemble::build(&prepared.inputs(None))
}

fn alias_labels(input: &AppInput, sheet: &str, field: &str) -> Vec<(String, String)> {
    let sheet = input.sheets.iter().find(|s| s.name == sheet).unwrap();
    let query = input.queries.iter().find(|q| q.sheet == sheet.id).unwrap();
    let field = query
        .fields
        .iter()
        .find(|f| f.tableau_id == field)
        .unwrap_or_else(|| panic!("{field} is not a query field: {:?}", query.fields));
    field
        .aliases
        .iter()
        .map(|a| (a.member.clone(), a.label.clone()))
        .collect()
}

#[test]
fn aliases_on_a_column_defined_by_a_worksheet_stay_on_that_worksheet() {
    let decoy = "<datasource-dependencies datasource='other'>\
        <column name='[Answer]' datatype='string' role='dimension' type='nominal'>\
            <aliases><alias key='&quot;A&quot;' value='Dependency decoy'/></aliases>\
        </column></datasource-dependencies>";
    let input = aliased_fields("", decoy);
    for (sheet, label) in [("Left", "Left label"), ("Right", "Right label")] {
        assert_eq!(
            alias_labels(&input, sheet, "[ds].[none:Answer:nk]"),
            [("A".to_owned(), label.to_owned())],
            "{sheet}'s own drawn field must carry its alias"
        );
    }
}

#[test]
fn aliases_of_a_placed_parameter_follow_its_values_not_its_caption() {
    let input = aliased_fields("", "");
    let labels: BTreeMap<_, _> = alias_labels(&input, "Left", "[Parameters].[Choice]")
        .into_iter()
        .collect();
    assert_eq!(labels.get("2022").map(String::as_str), Some("2022"));
    assert_eq!(labels.get("6").map(String::as_str), Some("Sixth"));
    assert!(
        !labels.contains_key("7"),
        "the unlabelled value keeps its format"
    );
}

#[test]
fn aliases_read_a_placed_parameter_label_saved_only_on_the_member() {
    let labels = alias_labels(&aliased_fields("", ""), "Left", "[Parameters].[Choice]");
    assert_eq!(
        labels
            .iter()
            .find(|(key, _)| key == "8")
            .map(|(_, label)| label.as_str()),
        Some("Eighth"),
        "the member is the only place that names this label"
    );
}

#[test]
fn aliases_read_a_placed_parameter_label_saved_only_among_the_aliases() {
    let labels = alias_labels(&aliased_fields("", ""), "Left", "[Parameters].[Choice]");
    assert_eq!(
        labels
            .iter()
            .find(|(key, _)| key == "10")
            .map(|(_, label)| label.as_str()),
        Some("Tenth"),
        "the alias entry is the only place that names this label"
    );
}

#[test]
fn aliases_match_the_same_number_in_different_literal_spellings() {
    let labels = alias_labels(&aliased_fields("", ""), "Left", "[Parameters].[Choice]");
    assert_eq!(
        labels
            .into_iter()
            .filter(|(key, _)| key == "9" || key == "9.0")
            .collect::<Vec<_>>(),
        [("9".to_owned(), "Ninth".to_owned())],
        "the label for 9.0 must be keyed by the member 9"
    );
}

#[test]
fn aliases_switched_off_at_the_source_stay_off_for_a_worksheet_column() {
    let input = aliased_fields("<aliases enabled='no'/>", "");
    for sheet in ["Left", "Right"] {
        assert!(
            alias_labels(&input, sheet, "[ds].[none:Answer:nk]").is_empty(),
            "the source's switch also governs {sheet}'s own column"
        );
    }
}

#[test]
fn aliases_switched_off_at_the_source_stay_off_for_its_own_column() {
    let input = aliased_fields(
        "<aliases enabled='no'/>\
        <column name='[Answer]' datatype='string' role='dimension' type='nominal'>\
            <aliases><alias key='&quot;A&quot;' value='Source label'/></aliases>\
        </column>",
        "",
    );
    assert_eq!(alias_labels(&input, "Left", "[ds].[none:Answer:nk]"), []);
}

#[test]
fn aliases_do_not_label_a_count_of_the_column() {
    let input = aliased_fields("", "");
    assert_eq!(alias_labels(&input, "Left", "[ds].[cnt:Answer:qk]"), []);
}

#[test]
fn aliases_conflicting_for_one_parameter_value_do_not_choose_a_label() {
    let input = aliased_fields("", "");
    let labels = alias_labels(&input, "Left", "[Parameters].[Choice]");
    for value in ["5", "11"] {
        assert!(
            !labels.iter().any(|(v, _)| v == value),
            "{value}: {labels:?}"
        );
    }
}

#[test]
fn aliases_on_a_source_column_stay_as_before_even_with_a_worksheet_copy() {
    let input = aliased_fields(
        "<column name='[Answer]' datatype='string' role='dimension' type='nominal'>\
            <aliases><alias key='&quot;A&quot;' value='Source label'/></aliases>\
        </column>",
        "",
    );
    assert_eq!(
        alias_labels(&input, "Left", "[ds].[none:Answer:nk]"),
        [("A".to_owned(), "Source label".to_owned())]
    );
}

#[test]
fn aliases_missing_on_a_source_column_are_not_taken_from_a_worksheet_copy() {
    let input = aliased_fields(
        "<column name='[Answer]' datatype='string' role='dimension' type='nominal'/>",
        "",
    );
    assert_eq!(alias_labels(&input, "Left", "[ds].[none:Answer:nk]"), []);
}

#[test]
fn a_control_takes_the_authors_title_else_tableaus_default() {
    use rfm_ir::app::ZoneRender;

    let (prepared, capture) = prepare_with_controls();
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let content = |id: i64| {
        input.dashboards[0]
            .zones
            .iter()
            .find(|z| z.zone_id == Some(id))
            .map(|z| z.content.clone())
            .unwrap_or_else(|| panic!("zone {id} is not drawn"))
    };
    let filter_title = |id: i64| match content(id) {
        ZoneRender::FilterControl { title, .. } => title,
        other => panic!("zone {id}: {other:?}"),
    };
    let parameter_title = |id: i64| match content(id) {
        ZoneRender::ParameterControl { title, .. } => title,
        other => panic!("zone {id}: {other:?}"),
    };
    assert_eq!(
        filter_title(13),
        "Pick a segment",
        "the quick-filter rule's title"
    );
    assert_eq!(
        filter_title(14),
        "Month of Order Date",
        "the date part it filters by"
    );
    assert_eq!(
        parameter_title(15).as_deref(),
        Some("Break down by"),
        "the zone's own title, its lines joined"
    );
    assert_eq!(
        parameter_title(16),
        None,
        "a custom title that is the caption is the default"
    );
}

fn averaged_filter_title(title_format: Option<&str>) -> String {
    use rfm_ir::app::ZoneRender;

    let field = "[federated.golden].[avg:Sales:qk]";
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let web = "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />";
    let control = format!(
        "<zone h='58000' id='13' mode='slider' name='Sales Mix' param='{field}' type-v2='filter' w='16000' x='84000' y='42000' />"
    );
    assert!(twb.contains(web));
    let twb = twb.replace(web, &control);
    let twb = if let Some(title) = title_format {
        let worksheet = "<worksheet name='Sales Mix'>";
        let (before, rest) = twb.split_once(worksheet).unwrap();
        let (sheet, after) = rest.split_once("</worksheet>").unwrap();
        let style = format!(
            "<style><style-rule element='quick-filter'><format attr='title' field='{field}' value='{title}' /></style-rule>"
        );
        let sheet = sheet.replacen("<style>", &style, 1);
        format!("{before}{worksheet}{sheet}</worksheet>{after}")
    } else {
        twb
    };
    let (prepared, capture) = prepare_twb(twb);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let zone = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone_id == Some(13))
        .unwrap();
    let ZoneRender::FilterControl { title, .. } = &zone.content else {
        panic!("expected a filter control, got {:?}", zone.content);
    };
    title.clone()
}

#[test]
fn an_averaged_filters_default_title_carries_avg() {
    assert_eq!(averaged_filter_title(None), "Avg. Sales");
}

#[test]
fn a_quick_filter_title_format_wins_over_the_prefix() {
    assert_eq!(averaged_filter_title(Some("Choose sales")), "Choose sales");
}

fn member_list_controls() -> String {
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let web = "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />";
    let controls = "\
<zone h='14500' id='13' mode='checklist' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter' values='database' w='16000' x='84000' y='42000' />\
<zone h='14500' id='14' mode='dropdown' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter' values='database' w='16000' x='84000' y='56500' />\
<zone h='14500' id='15' mode='slider' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter' values='database' w='16000' x='84000' y='71000' />";
    let start = twb.find("<worksheet name='Sales by Region'>").unwrap();
    let at = start + twb[start..].find("<aggregation value='true' />").unwrap();
    let filter = "<filter class='categorical' column='[federated.golden].[none:Region:nk]'>\
<groupfilter function='member' level='[none:Region:nk]' member='&quot;East&quot;' \
user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate' />\
</filter><slices><column>[federated.golden].[none:Region:nk]</column></slices>";
    assert!(twb.contains(web));
    format!("{}{filter}{}", &twb[..at], &twb[at..]).replace(web, controls)
}

#[test]
fn a_member_list_control_lists_its_domain_through_the_planned_query() {
    let (prepared, capture) = prepare_twb(member_list_controls().replace(
        "name='[Region]' role='dimension' type='nominal' />",
        "name='[Region]' role='dimension' type='nominal'>\
            <aliases><alias key='&quot;East&quot;' value='Eastern'/></aliases></column>",
    ));
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let domain_of = |id: i64| match input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone_id == Some(id))
        .map(|z| &z.content)
    {
        Some(ZoneRender::FilterControl { input, domain, .. }) => {
            assert!(input.is_some(), "zone {id} is wired");
            domain.clone()
        }
        other => panic!("zone {id}: {other:?}"),
    };
    let list = domain_of(13).expect("the member list names its domain query");
    assert_eq!(
        domain_of(14).as_deref(),
        Some(list.as_str()),
        "a drop-down of the same filter reads the same query"
    );
    assert_eq!(
        domain_of(15).as_deref(),
        Some(list.as_str()),
        "a slider over all values in the database reads it too"
    );
    let unfinished = |input: &rfm_ir::app::AppInput, id: i64| {
        input.dashboards[0]
            .zones
            .iter()
            .find(|z| z.zone_id == Some(id))
            .and_then(|z| z.content.unfinished())
            .map(|(construct, _)| construct)
    };
    assert_eq!(
        [13, 14, 15].map(|id| unfinished(&input, id)),
        [None, None, None],
        "a wired member control with its domain is finished"
    );
    assert_eq!(input.domains.len(), 1);
    let domain = &input.domains[0];
    assert_eq!(domain.query.name, list);
    assert_eq!(
        domain.domain,
        Some(rfm_ir::semantic::ControlDomain::Database)
    );
    assert_eq!(domain.form, rfm_ir::plan::DomainForm::Database);
    assert_eq!(domain.query.fields.len(), 1);
    assert_eq!(domain.query.fields[0].key, "member");
    assert_eq!(
        domain.query.fields[0].tableau_id,
        "[federated.golden].[none:Region:nk]"
    );
    assert!(
        domain.query.fields[0].aliases.is_empty(),
        "domain labels are unchanged"
    );
    assert!(
        input.queries.iter().flat_map(|q| &q.fields).any(|field| {
            field.tableau_id == domain.query.fields[0].tableau_id
                && field.aliases.iter().any(|alias| alias.label == "Eastern")
        }),
        "the same source column has an alias in the sheet"
    );
    let dax = domain.query.dax.as_deref().unwrap();
    assert!(dax.contains(&domain.query.fields[0].column), "{dax}");
    assert!(
        !dax.contains("East"),
        "a database domain ignores the filter: {dax}"
    );
    let fixture = input.fixture(&list).expect("a fixture of the domain query");
    assert!(
        fixture.missing.is_some() && fixture.rows.is_empty(),
        "the capture holds no domains: the fixture says so, {fixture:?}"
    );
    let asm0405 = |input: &rfm_ir::app::AppInput| -> Vec<String> {
        input
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "ASM0405")
            .map(|d| d.message.clone())
            .collect()
    };
    assert_eq!(asm0405(&input), Vec::<String>::new());

    // The same controls when the data path planned no domain query: they list what their
    // states name, and the assembler says so once per filter.
    let names = rfm_plan::NameMap::synthetic(&prepared.workbook);
    let planning = rfm_plan::plan(&prepared.model, &names, &options());
    let (worksheet, filter) = planning
        .plan
        .worksheets
        .iter()
        .find_map(|w| {
            w.controls
                .first()
                .map(|c| (w.worksheet.clone(), c.filter.clone()))
        })
        .unwrap();
    let mut unplanned = data.clone();
    unplanned.insert_domain(worksheet, filter, Err(vec!["blocked".to_owned()]));
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&unplanned));
    let domain_of = |id: i64| match input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone_id == Some(id))
        .map(|z| &z.content)
    {
        Some(ZoneRender::FilterControl { domain, .. }) => domain.clone(),
        other => panic!("zone {id}: {other:?}"),
    };
    assert_eq!((domain_of(13), domain_of(14)), (None, None));
    assert!(input.domains.is_empty());
    assert_eq!(asm0405(&input).len(), 1);
    assert_eq!(
        [13, 14, 15].map(|id| unfinished(&input, id)),
        [Some(rfm_ir::app::Construct::FilterControlDomain); 3],
        "each zone of a control that cannot list counts as unfinished"
    );

    // A worksheet whose data plan holds no control of the filter (as when it does not plan, the
    // input wired through another worksheet of its group): said once, with its cause.
    let mut planning = planning;
    for worksheet in &mut planning.plan.worksheets {
        worksheet.controls.clear();
    }
    let mut none = DataQueries::from_plan(&planning.plan);
    none.set_states(data.states().to_vec());
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&none));
    let messages = asm0405(&input);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("lists no control of this filter"),
        "{messages:?}"
    );
    assert_eq!(
        [13, 14, 15].map(|id| unfinished(&input, id)),
        [Some(rfm_ir::app::Construct::FilterControlDomain); 3]
    );
}

#[test]
fn a_measure_names_control_has_static_items_and_only_widens_the_chart_members_when_wired() {
    use rfm_ir::app::ZoneRender;
    use rfm_ir::semantic::{DomainRefusal, MeasureDomain, UnlistedDomain};

    let ticked = |measure| {
        format!(
            "<groupfilter function='member' level='[:Measure Names]' member='&quot;[federated.golden].[sum:{measure}:qk]&quot;' />"
        )
    };
    let (sales, profit) = (ticked("Sales"), ticked("Profit"));
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap()
        .replace("\r\n", "\n")
        .replacen(&format!("{sales}\n              {profit}"), &format!("{profit}\n              {sales}"), 1)
        .replace("<column aggregation='Sum' ", "<column ")
        .replace("<local-type>real</local-type>", "<local-type>real</local-type><aggregation>Sum</aggregation>")
        .replace("<extract count=", "<column caption='Booked Units' datatype='integer' name='[Qty]' \
            role='measure' type='quantitative' default-format='n#,##0' />\
            <column datatype='table' name='[__tableau_internal_object_id__].[Orders_0A1B2C3D]' \
            role='measure' type='quantitative' hidden='true' /><extract count=")
        .replace("</metadata-records>", "<metadata-record class='column'><remote-name>Qty</remote-name>\
            <local-name>[Qty]</local-name><parent-name>[Extract]</parent-name><local-type>integer</local-type>\
            <aggregation>Sum</aggregation></metadata-record></metadata-records>")
        .replace("</extract>", "</extract><object-graph><objects><object caption='Orders' id='Orders_0A1B2C3D'>\
            <properties context=''><relation connection='db.golden' name='Orders' table='[dbo].[Orders]' type='table' />\
            </properties></object></objects></object-graph>")
        .replace("<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />",
            "<zone h='58000' id='13' mode='checklist' name='Segment Summary' param='[federated.golden].[:Measure Names]' \
             type-v2='filter' w='16000' x='84000' y='42000' />");
    let (mut prepared, capture) = prepare_twb(twb);
    let sheet = prepared
        .model
        .worksheets
        .iter()
        .find(|sheet| sheet.name == "Segment Summary")
        .unwrap();
    let domain = prepared
        .model
        .measure_domains
        .iter_mut()
        .find(|entry| entry.worksheet == sheet.id)
        .unwrap();
    let filter = domain.filter.clone();
    let zone = |input: &rfm_ir::app::AppInput| {
        input.dashboards[0]
            .zones
            .iter()
            .find(|z| z.zone_id == Some(13))
            .unwrap()
            .content
            .clone()
    };
    let members = |input: &rfm_ir::app::AppInput| {
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Segment Summary")
            .unwrap();
        sheet
            .chart
            .as_ref()
            .unwrap_or_else(|| panic!("{:?}", sheet.blockers))
            .measure_values
            .as_ref()
            .unwrap()
            .members
            .clone()
    };
    let wired = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data(&prepared)));
    let ZoneRender::FilterControl {
        input: Some(id),
        measures: Some(items),
        domain: None,
        ..
    } = zone(&wired)
    else {
        panic!(
            "no static Measure Names control: {:?}, {:?}",
            zone(&wired),
            wired.diagnostics
        );
    };
    assert!(zone(&wired).unfinished().is_none());
    assert!(!wired.domains.iter().any(|d| d.input == id));
    assert_eq!(
        items.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
        ["Booked Units", "Profit", "Sales"]
    );
    let widened = members(&wired);
    assert_eq!(widened[0].key, items[0].id);
    assert_eq!(widened[0].title, "Booked Units");
    assert_eq!(widened[0].tableau_format.as_deref(), Some("n#,##0"));

    let domain = prepared
        .model
        .measure_domains
        .iter_mut()
        .find(|entry| entry.filter == filter)
        .unwrap();
    domain.domain = MeasureDomain::Unlisted(UnlistedDomain {
        refusal: DomainRefusal::TextSource,
        subject: "[Qty]".to_owned(),
    });
    let refused = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data(&prepared)));
    assert!(matches!(
        zone(&refused),
        ZoneRender::FilterControl {
            input: None,
            domain: None,
            measures: None,
            ..
        }
    ));
    assert!(
        refused
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "ASM0408" && d.message.contains("domainMember:textSource")),
        "{:?}",
        refused.diagnostics
    );
    assert_eq!(
        serde_json::to_vec(&members(&refused)).unwrap(),
        serde_json::to_vec(&widened[1..]).unwrap(),
        "the saved members' specs are byte-identical with and without the wiring"
    );
}

#[test]
fn a_control_whose_workbook_names_no_domain_lists_the_database() {
    use rfm_ir::app::{Construct, ZoneRender};

    // `values` is written on every zone when given.
    let board = |groupfilter: &str, values: Option<&str>| {
        let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
        let web = "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />";
        let values = values.map(|v| format!(" values='{v}'")).unwrap_or_default();
        let controls = format!(
            "\
<zone h='14500' id='13' mode='checklist' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter'{values} w='16000' x='84000' y='42000' />\
<zone h='14500' id='14' mode='dropdown' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter'{values} w='16000' x='84000' y='56500' />\
<zone h='14500' id='15' mode='slider' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter'{values} w='16000' x='84000' y='71000' />"
        );
        let start = twb.find("<worksheet name='Sales by Region'>").unwrap();
        let at = start + twb[start..].find("<aggregation value='true' />").unwrap();
        let filter = format!(
            "<filter class='categorical' column='[federated.golden].[none:Region:nk]'>{groupfilter}\
</filter><slices><column>[federated.golden].[none:Region:nk]</column></slices>"
        );
        assert!(twb.contains(web));
        let twb = format!("{}{filter}{}", &twb[..at], &twb[at..]).replace(web, &controls);
        let (prepared, capture) = prepare_twb(twb);
        let data = data(&prepared);
        rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data))
    };
    let domain_of = |input: &rfm_ir::app::AppInput, id: i64| {
        let zone = input.dashboards[0]
            .zones
            .iter()
            .find(|z| z.zone_id == Some(id))
            .unwrap();
        match &zone.content {
            ZoneRender::FilterControl { input, domain, .. } => {
                assert!(input.is_some(), "zone {id} is wired");
                (
                    domain.clone(),
                    zone.content.unfinished().map(|(construct, _)| construct),
                )
            }
            other => panic!("zone {id}: {other:?}"),
        }
    };
    let asm0405 = |input: &rfm_ir::app::AppInput| -> Vec<String> {
        input
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "ASM0405")
            .map(|d| d.message.clone())
            .collect()
    };

    // At "(All)" with no `ui-domain`, and no zone or card `values`: Tableau's default.
    let input = board(
        "<groupfilter function='level-members' level='[none:Region:nk]' \
         user:ui-enumeration='all' user:ui-marker='enumerate' />",
        None,
    );
    let (dropdown, finished) = domain_of(&input, 14);
    let name = dropdown.expect("the drop-down lists all values in the database");
    assert_eq!(finished, None);
    assert_eq!(input.domains.len(), 1);
    let domain = &input.domains[0];
    assert_eq!(domain.query.name, name);
    assert_eq!(
        domain.domain,
        Some(rfm_ir::semantic::ControlDomain::Database)
    );
    assert_eq!(domain.form, rfm_ir::plan::DomainForm::Database);
    // A list and a slider in that state list the same query: one domain, nothing unfinished.
    for id in [13, 15] {
        assert_eq!(
            domain_of(&input, id),
            (Some(name.clone()), None),
            "zone {id}"
        );
    }
    assert_eq!(asm0405(&input), Vec::<String>::new());

    // The filter's `ui-domain='relevant'` alone is not the controls' listing: each lists the
    // database, the slider too.
    let east = "<groupfilter function='member' level='[none:Region:nk]' member='&quot;East&quot;' \
         user:ui-domain='relevant' user:ui-enumeration='inclusive' user:ui-marker='enumerate' />";
    let input = board(east, None);
    let name = domain_of(&input, 14)
        .0
        .expect("the drop-down lists the database");
    assert_eq!(input.domains.len(), 1);
    assert_eq!(
        input.domains[0].domain,
        Some(rfm_ir::semantic::ControlDomain::Database)
    );
    for id in [13, 15] {
        assert_eq!(
            domain_of(&input, id),
            (Some(name.clone()), None),
            "zone {id}"
        );
    }
    assert_eq!(asm0405(&input), Vec::<String>::new());

    // A slider whose zone says it lists the relevant values is not given its query.
    let input = board(east, Some("relevant"));
    assert!(domain_of(&input, 13).0.is_some() && domain_of(&input, 14).0.is_some());
    assert_eq!(
        domain_of(&input, 15),
        (None, Some(Construct::FilterControlDomain))
    );
    let messages = asm0405(&input);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("only where it lists all values in the database"),
        "{messages:?}"
    );
}

/// A control that sets nothing says why (`ASM0408`), by a key the census reads: the filter's own
/// reason first, since planning its worksheet would not wire it; else its worksheet's, naming
/// the planner's blockers by code and construct; else that no planned query reads the input.
#[test]
fn an_unwired_control_says_why_by_its_filter_then_its_worksheet() {
    use rfm_ir::app::ZoneRender;

    let asm0408 = |input: &rfm_ir::app::AppInput| -> Vec<String> {
        input
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "ASM0408")
            .map(|d| d.message.clone())
            .collect()
    };
    let wired = |input: &rfm_ir::app::AppInput, id: i64| match input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone_id == Some(id))
        .map(|z| &z.content)
    {
        Some(ZoneRender::FilterControl { input, .. }) => input.is_some(),
        other => panic!("zone {id}: {other:?}"),
    };

    // Controls on fields the worksheet does not filter by.
    let (prepared, capture) = prepare_with_controls();
    let first = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&first));
    assert_eq!([13, 14].map(|id| wired(&input, id)), [false, false]);
    assert_eq!(
        asm0408(&input),
        [
            "the filter control `Pick a segment` of worksheet `Monthly Sales` is drawn but not \
             wired (noFilter): its field matches no filter of worksheet `Monthly Sales`",
            "the filter control `Month of Order Date` of worksheet `Monthly Sales` is drawn but \
             not wired (noFilter): its field matches no filter of worksheet `Monthly Sales`",
        ]
    );
    // Without a data plan no control is wired, and none is said to be.
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    assert_eq!(asm0408(&input), Vec::<String>::new());

    // A member list on a filter of its worksheet: wired, and nothing is said.
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let web = "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />";
    let control = "<zone h='14500' id='13' mode='checklist' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter' values='database' w='16000' x='84000' y='42000' />";
    let start = twb.find("<worksheet name='Sales by Region'>").unwrap();
    let at = start + twb[start..].find("<aggregation value='true' />").unwrap();
    let filter = "<filter class='categorical' column='[federated.golden].[none:Region:nk]'>\
<groupfilter function='member' level='[none:Region:nk]' member='&quot;East&quot;' \
user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate' />\
</filter><slices><column>[federated.golden].[none:Region:nk]</column></slices>";
    assert!(twb.contains(web));
    let twb = format!("{}{filter}{}", &twb[..at], &twb[at..]).replace(web, control);
    let (mut prepared, capture) = prepare_twb(twb);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert!(wired(&input, 13));
    assert_eq!(asm0408(&input), Vec::<String>::new());

    // The worksheet plans, but no planned query reads the input.
    let mut unread = data.clone();
    unread.set_inputs(Vec::new());
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&unread));
    assert!(!wired(&input, 13));
    let prefix =
        "the filter control `Region` of worksheet `Sales by Region` is drawn but not wired";
    assert_eq!(
        asm0408(&input),
        [format!(
            "{prefix} (inputUnread): worksheet `Sales by Region` plans, and no planned query \
             reads the filter's input"
        )]
    );

    // The worksheet does not plan: its blockers by code and construct, each once, sorted.
    let sheet = prepared
        .model
        .filters
        .iter()
        .find(|f| f.drivers.control)
        .and_then(|f| match &f.scope {
            rfm_ir::semantic::FilterScope::Worksheet { worksheet } => Some(worksheet.clone()),
            _ => None,
        })
        .unwrap();
    let mut unplanned = unread.clone();
    unplanned.insert_unplanned(
        sheet,
        [
            "PLN0310 memberFilterStage:ranges: a run of members on a field",
            "PLN0307 memberRangeFilter:order: the order is the field's",
            "PLN0310 memberFilterStage:ranges: another run",
        ]
        .map(str::to_owned)
        .to_vec(),
    );
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&unplanned));
    assert_eq!(
        asm0408(&input),
        [format!(
            "{prefix} (sheetUnplanned): worksheet `Sales by Region` does not plan (PLN0307 \
             memberRangeFilter:order; PLN0310 memberFilterStage:ranges)"
        )]
    );

    // A filter a parameter sets too is no input wherever its worksheet plans: that is said
    // first.
    let parameter = rfm_ir::NodeId::parse("parameter:[Parameters].[Parameter 1]").unwrap();
    for filter in prepared
        .model
        .filters
        .iter_mut()
        .filter(|f| f.drivers.control)
    {
        filter.drivers.parameters.push(parameter.clone());
    }
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&unplanned));
    assert_eq!(
        asm0408(&input),
        [format!(
            "{prefix} (parameterSets): a parameter sets the filter as well"
        )]
    );
}

#[test]
fn a_checkdropdown_range_of_members_has_its_domain_and_fixture() {
    use rfm_ir::app::{ControlMode, FilterShown, ZoneRender};

    // Declare model-compatible text collation so the planner can wire the range.
    let twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replace(
            "<remote-name>Region</remote-name>",
            "<remote-name>Region</remote-name><collation flag='0' name='LEN_RUS_S2' />",
        );
    let web = "<zone h='58000' id='13' type-v2='web' url='https://example.com/' w='16000' x='84000' y='42000' />";
    let control = "<zone h='58000' id='13' mode='checkdropdown' name='Sales by Region' param='[federated.golden].[none:Region:nk]' type-v2='filter' w='16000' x='84000' y='42000' />";
    let start = twb.find("<worksheet name='Sales by Region'>").unwrap();
    let at = start + twb[start..].find("<aggregation value='true' />").unwrap();
    let filter = "\
<filter class='categorical' column='[federated.golden].[none:Region:nk]'>\
<groupfilter function='range' level='[none:Region:nk]' from='&quot;East&quot;' to='&quot;West&quot;' />\
</filter><slices><column>[federated.golden].[none:Region:nk]</column></slices>";
    assert!(twb.contains(web));
    let twb = format!("{}{filter}{}", &twb[..at], &twb[at..]).replace(web, control);
    let (prepared, capture) = prepare_twb(twb);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let zone = input.dashboards[0]
        .zones
        .iter()
        .find(|z| z.zone_id == Some(13))
        .unwrap();
    let ZoneRender::FilterControl {
        input: Some(_),
        mode: ControlMode::Dropdown,
        multiple: true,
        shown: FilterShown::Range { .. },
        domain,
        ..
    } = &zone.content
    else {
        panic!(
            "expected a wired member-range drop-down: {:?}",
            zone.content
        );
    };
    let name = domain.as_deref().expect("the drop-down has a domain query");
    assert!(input.domains.iter().any(|d| d.query.name == name));
    assert!(input.fixture(name).is_some());
}

#[test]
fn weekday_headers_start_on_the_data_sources_first_day_of_the_week() {
    // The bar chart by region, by weekday instead.
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let start = twb.find("<worksheet name='Sales by Region'>").unwrap();
    let end = start + twb[start..].find("</worksheet>").unwrap();
    let worksheet = twb[start..end]
        .replace(
            "<column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal' />",
            "<column caption='Order Date' datatype='date' name='[Order Date]' role='dimension' type='ordinal' />\
             <column-instance column='[Order Date]' derivation='Weekday' name='[wd:Order Date:ok]' pivot='key' type='ordinal' />",
        )
        .replace("[none:Region:nk]", "[wd:Order Date:ok]");
    let by_weekday = format!("{}{worksheet}{}", &twb[..start], &twb[end..]);
    let order = |twb: String| {
        let (prepared, capture) = prepare_twb(twb);
        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let chart = input
            .sheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .and_then(|s| s.chart.clone())
            .expect("the sheet is drawn");
        chart.headers.into_iter().find_map(|h| h.order)
    };
    assert_eq!(
        order(by_weekday.clone()),
        None,
        "Sunday first, as the query returns them"
    );
    let monday = by_weekday.replacen(
        "<connection class='federated'>",
        "<date-options start-of-week='monday' />\n      <connection class='federated'>",
        1,
    );
    assert_eq!(
        order(monday),
        Some((2..=7).chain([1]).map(serde_json::Value::from).collect()),
        "Monday (2) first, Sunday (1) last"
    );
}

/// The golden workbook with a parameter action from the bar chart by region to the breakdown
/// parameter, clearing as `clear`.
fn with_parameter_action(clear: &str) -> rfm_ir::app::AppInput {
    with_parameter_action_as("<activation type='on-select' />", clear)
}

/// [`with_parameter_action`] with the action's activation element `activation`.
fn with_parameter_action_as(activation: &str, clear: &str) -> rfm_ir::app::AppInput {
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let end = "  </actions>";
    let action = format!(
        "    <edit-parameter-action caption='Pick Breakdown' name='[Action2_Pick]'>
      {activation}
      <source dashboard='Overview' type='sheet' worksheet='Sales by Region' />
      <params>
        <param name='source-field' value='[federated.golden].[none:Region:nk]' />
        <param name='target-parameter' value='[Parameters].[Parameter 1]' />
      </params>
      <agg-type type='attr' />
      {clear}
    </edit-parameter-action>
{end}"
    );
    assert!(twb.contains(end));
    let (prepared, capture) = prepare_twb(twb.replacen(end, &action, 1));
    let data = data(&prepared);
    rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data))
}

#[test]
fn workbook_self_filter_registers_the_chart_even_under_an_unrelated_caption() {
    let once = self_filter_registrations(SelfFilter::default());
    assert_eq!(once, ["ws:Sales by Region"]);
}

#[test]
fn workbook_self_filter_does_not_register_inapplicable_actions() {
    for (name, variant) in [
        (
            "the same boolean",
            SelfFilter {
                to: "true",
                ..SelfFilter::default()
            },
        ),
        (
            "the same number",
            SelfFilter {
                datatype: "real",
                from: "1",
                to: "1.0",
                ..SelfFilter::default()
            },
        ),
        (
            "the same text ignoring case",
            SelfFilter {
                datatype: "string",
                from: "&quot;a&quot;",
                to: "&quot;A&quot;",
                ..SelfFilter::default()
            },
        ),
        (
            "a nonconstant target",
            SelfFilter {
                to: "[Region] = &quot;East&quot;",
                ..SelfFilter::default()
            },
        ),
        (
            "keep filtered",
            SelfFilter {
                show_all: false,
                ..SelfFilter::default()
            },
        ),
        (
            "a different sheet",
            SelfFilter {
                target: "Totals",
                ..SelfFilter::default()
            },
        ),
        (
            "the dashboard",
            SelfFilter {
                target: "Overview",
                ..SelfFilter::default()
            },
        ),
        (
            "on hover",
            SelfFilter {
                hover: true,
                ..SelfFilter::default()
            },
        ),
        (
            "sent field not on the marks",
            SelfFilter {
                carried: false,
                ..SelfFilter::default()
            },
        ),
    ] {
        assert!(self_filter_registrations(variant).is_empty(), "{name}");
    }
}

#[test]
fn workbook_self_filter_recognises_unlike_numbers_and_text() {
    for (datatype, from, to) in [
        ("real", "0", "1"),
        ("string", "&quot;a&quot;", "&quot;b&quot;"),
    ] {
        let once = self_filter_registrations(SelfFilter {
            datatype,
            from,
            to,
            ..SelfFilter::default()
        });
        assert_eq!(once, ["ws:Sales by Region"], "{datatype}");
    }
}

#[test]
fn workbook_self_filter_needs_its_own_click_and_only_such_pairs() {
    let twb = self_filter_workbook(&SelfFilter::default());
    let clicked = "worksheet='Sales by Region' />\n           <link";
    let target = "value='Sales by Region' /></command>";
    for (name, from, to) in [
        (
            "a real pair beside it",
            "[Calc_Yes]~na&gt;'",
            "[Calc_Yes]~na&gt;&amp;%5Bfederated.golden%5D.%5BRegion%5D~s0=&lt;[federated.golden].[Region]~na&gt;'",
        ),
        (
            "another chart's click",
            clicked,
            "worksheet='Totals' />\n           <link",
        ),
        (
            "from the tooltip menu",
            "<activation auto-clear='true' type='on-select' />\n           <source",
            "<activation auto-clear='true' />\n           <source",
        ),
        (
            "no value on clearing",
            target,
            "value='Sales by Region' /><param name='on-empty' value='none' /></command>",
        ),
        (
            "a nonconstant source",
            "formula='TRUE' />",
            "formula='[Region] = &quot;East&quot;' />",
        ),
    ] {
        let changed = twb.replace(from, to);
        assert_ne!(changed, twb, "{name}");
        assert!(once_registrations(changed).is_empty(), "{name}");
    }
    let all_fields = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen("value='Totals' />", "value='Sales by Region' />", 1);
    assert!(once_registrations(all_fields).is_empty(), "all fields");
}

fn once_registrations(twb: String) -> Vec<String> {
    let (prepared, capture) = prepare_twb(twb);
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let chart = "ws:Sales by Region";
    assert!(input.selections.iter().any(|s| s.sheet.as_str() == chart));
    input
        .selections
        .iter()
        .filter(|s| s.once)
        .map(|s| s.sheet.as_str().to_owned())
        .collect()
}

struct SelfFilter<'a> {
    datatype: &'a str,
    from: &'a str,
    to: &'a str,
    target: &'a str,
    show_all: bool,
    hover: bool,
    carried: bool,
}

impl Default for SelfFilter<'_> {
    fn default() -> Self {
        Self {
            datatype: "boolean",
            from: "TRUE",
            to: "FALSE",
            target: "Sales by Region",
            show_all: true,
            hover: false,
            carried: true,
        }
    }
}

fn self_filter_workbook(case: &SelfFilter<'_>) -> String {
    let columns = [("Calc_Yes", case.from), ("Calc_No", case.to)]
        .map(|(name, formula)| {
            format!(
                "<column datatype='{}' name='[{name}]' role='dimension' type='nominal'>\
                <calculation class='tableau' formula='{formula}' /></column>",
                case.datatype
            )
        })
        .concat();
    let instances = ["Calc_Yes", "Calc_No"]
        .map(|name| format!("<column-instance column='[{name}]' derivation='None' name='[none:{name}:nk]' pivot='key' type='nominal' />"))
        .concat();
    let clearing = if case.show_all {
        " auto-clear='true'"
    } else {
        ""
    };
    let activation = if case.hover { "on-hover" } else { "on-select" };
    let target = case.target;
    let action = format!(
        "<action caption='By Region' name='[Action2_Self]'>
           <activation{clearing} type='{activation}' />
           <source dashboard='Overview' type='sheet' worksheet='Sales by Region' />
           <link caption='By Region' delimiter=',' escape='\\' expression='tsl:{}?%5Bfederated.golden%5D.%5BCalc_No%5D~s0=&lt;[federated.golden].[Calc_Yes]~na&gt;' include-null='true' multi-select='true' url-escape='true' />
           <command command='tsc:tsl-filter'><param name='target' value='{target}' /></command>
         </action></actions>",
        target.replace(' ', "%20"),
    );
    let mut twb = String::from_utf8(read("golden-orders.twb"))
        .unwrap()
        .replacen("<extract count=", &format!("{columns}<extract count="), 1)
        .replacen("</actions>", &action, 1);
    let start = twb.find("<worksheet name='Sales by Region'>").unwrap();
    let end = start + twb[start..].find("</worksheet>").unwrap();
    let mut sheet = twb[start..end].replacen(
        "</datasource-dependencies>",
        &format!("{columns}{instances}</datasource-dependencies>"),
        1,
    );
    if case.carried {
        sheet = sheet.replacen(
            "<mark class='Bar' />",
            "<mark class='Bar' /><encodings><lod column='[federated.golden].[none:Calc_Yes:nk]' /></encodings>",
            1,
        );
    }
    twb.replace_range(start..end, &sheet);
    twb
}

fn self_filter_registrations(case: SelfFilter<'_>) -> Vec<String> {
    use rfm_ir::semantic::{ActionClearing, ActionType, Place};
    use rfm_ir::workbook::Activation;

    let target = case.target;
    let (prepared, capture) = prepare_twb(self_filter_workbook(&case));
    let model = &prepared.model;
    let action = model
        .actions
        .iter()
        .find(|a| a.caption.as_deref() == Some("By Region"))
        .unwrap();
    assert_eq!(action.action_type, ActionType::Filter);
    assert_eq!(
        action.activation,
        Some(if case.hover {
            Activation::Hover
        } else {
            Activation::Select
        })
    );
    assert_eq!(
        action.clearing,
        Some(if case.show_all {
            ActionClearing::ShowAll
        } else {
            ActionClearing::KeepFiltered
        })
    );
    let [source] = action.sources.as_slice() else {
        panic!("unexpected sources: {:?}", action.sources)
    };
    assert_eq!(source.as_str(), "ws:Sales by Region");
    assert_eq!(action.dashboard_target, target == "Overview");
    if action.dashboard_target {
        assert!(action.targets.contains(source));
    } else {
        assert_eq!(
            action
                .targets
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            [format!("ws:{target}")]
        );
    }
    let [pair] = action.mappings.as_slice() else {
        panic!("unexpected mappings: {:?}", action.mappings)
    };
    let sent = pair.source.as_ref().and_then(|f| f.field.as_ref()).unwrap();
    let received = pair.target.field.as_ref().unwrap();
    for (id, name, formula) in [
        (sent, "[Calc_Yes]", case.from),
        (received, "[Calc_No]", case.to),
    ] {
        let field = model.field(id).unwrap();
        assert_eq!(field.name, name);
        assert_eq!(
            field.calc.as_ref().unwrap().formula,
            formula.replace("&quot;", "\"")
        );
    }
    assert_eq!(
        model.worksheet(source).unwrap().usages.iter().any(|u| {
            matches!(
                u.place,
                Place::Rows | Place::Columns | Place::Encoding { .. }
            ) && u.field.field.as_ref() == Some(sent)
        }),
        case.carried
    );

    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert!(
        input
            .sheets
            .iter()
            .any(|s| s.id == *source && s.chart.is_some())
    );
    assert!(input.selections.iter().any(|s| s.sheet == *source));
    input
        .selections
        .iter()
        .filter(|s| s.once)
        .map(|s| s.sheet.as_str().to_owned())
        .collect()
}

#[test]
fn a_selection_applies_the_sources_filter_and_parameter_actions_together() {
    use rfm_ir::app::{AppAction, AppParameterClearing, ParameterCombine};
    use rfm_ir::plan::Literal;

    let input =
        with_parameter_action("<clear-option type='assign-fixed-value' value='s:LROOT:Segment' />");
    let parameter = input
        .actions
        .iter()
        .find(|a| matches!(a, AppAction::Parameter { .. }))
        .unwrap_or_else(|| panic!("no parameter action: {:?}", input.actions));
    let AppAction::Parameter {
        sources,
        combine,
        clearing,
        export,
        ..
    } = parameter
    else {
        unreachable!()
    };
    assert_eq!(
        sources
            .iter()
            .map(|s| (s.sheet.as_str(), s.field.as_str()))
            .collect::<Vec<_>>(),
        [("ws:Sales by Region", "region")]
    );
    assert_eq!(*combine, ParameterCombine::Attr);
    assert_eq!(
        *clearing,
        AppParameterClearing::Assign {
            value: Literal::String {
                value: "Segment".to_owned()
            }
        }
    );
    let selection = input
        .selections
        .iter()
        .find(|s| s.sheet.as_str() == "ws:Sales by Region")
        .unwrap();
    assert_eq!(
        selection.actions,
        ["filterTotalsByRegion".to_owned(), export.clone()],
        "one handler applies both actions of the chart, as one change"
    );
}

#[test]
fn a_parameter_action_whose_clearing_the_app_does_not_answer_is_refused_by_name() {
    use rfm_ir::app::{AppAction, Construct};

    let input = with_parameter_action("<clear-option type='some-future-option' />");
    let refused: Vec<_> = input
        .actions
        .iter()
        .filter_map(|a| match a {
            AppAction::Refused {
                construct, sources, ..
            } => Some((construct.as_str(), sources.len())),
            _ => None,
        })
        .collect();
    assert_eq!(refused, [("actionClearing", 1)]);
    assert!(codes(&input).contains(&"ASM0406".to_owned()));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.id.as_str() == "ws:Sales by Region")
        .unwrap();
    assert!(
        sheet
            .omissions
            .iter()
            .any(|o| o.construct == Construct::Actions && o.detail.contains("Pick Breakdown")),
        "{:?}",
        sheet.omissions
    );
}
#[test]
fn an_action_the_app_does_not_wire_is_left_out_by_why_and_spares_the_others() {
    use rfm_ir::app::{AppAction, Construct};

    // The one omission naming `caption` on the bar chart, and that the chart's filter action is
    // still the only action its selection applies.
    let left_out = |input: &rfm_ir::app::AppInput, caption: &str| {
        assert!(
            input
                .actions
                .iter()
                .all(|a| matches!(a, AppAction::Filter { .. })),
            "{:?}",
            input.actions
        );
        let selection = input
            .selections
            .iter()
            .find(|s| s.sheet.as_str() == "ws:Sales by Region")
            .unwrap();
        assert_eq!(selection.actions, ["filterTotalsByRegion".to_owned()]);
        assert!(codes(input).contains(&"ASM0406".to_owned()));
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.id.as_str() == "ws:Sales by Region")
            .unwrap();
        let named: Vec<String> = sheet
            .omissions
            .iter()
            .filter(|o| o.construct == Construct::Actions && o.detail.contains(caption))
            .map(|o| o.detail.clone())
            .collect();
        assert_eq!(named.len(), 1, "{:?}", sheet.omissions);
        named[0].clone()
    };
    // A parameter action not on select is neither wired nor refused: refusing it as a selection
    // would stop the filter action the same click fires in Tableau. Tableau writes an action run
    // from the tooltip menu with no activation type, or with no `<activation>` element.
    let clear = "<clear-option type='assign-fixed-value' value='s:LROOT:Segment' />";
    for (activation, construct) in [
        ("<activation />", "activationMenu"),
        ("", "activationMenu"),
        ("<activation type='on-hover' />", "activationHover"),
        ("<activation type='on-menu' />", "activationMenu"),
        ("<activation type='on-squeeze' />", "activationUnknown"),
    ] {
        let detail = left_out(
            &with_parameter_action_as(activation, clear),
            "Pick Breakdown",
        );
        assert!(detail.contains(&format!("({construct})")), "{detail}");
    }
    // The highlight record refuses this action because it matches all fields.
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let end = "  </actions>";
    let highlight = format!(
        "    <action caption='Highlight Region' name='[Action3_Brush]'>
      <activation auto-clear='true' type='on-select' />
      <source dashboard='Overview' type='sheet' worksheet='Sales by Region' />
      <command command='tsc:brush'>
        <param name='special-fields' value='all' />
        <param name='target' value='Totals' />
      </command>
    </action>
{end}"
    );
    let (prepared, capture) = prepare_twb(twb.replacen(end, &highlight, 1));
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let detail = left_out(&input, "Highlight Region");
    assert!(detail.contains("(highlightAllFields)"), "{detail}");
    assert!(
        input
            .actions
            .iter()
            .all(|action| !matches!(action, rfm_ir::app::AppAction::Highlight { .. }))
    );
}

/// The details of the action omissions on `sheet` that name the action `caption`.
fn actions_left_out(input: &rfm_ir::app::AppInput, sheet: &str, caption: &str) -> Vec<String> {
    let named = format!("the action `{caption}` ");
    input
        .sheets
        .iter()
        .find(|s| s.id.as_str() == sheet)
        .unwrap()
        .omissions
        .iter()
        .filter(|o| o.construct == rfm_ir::app::Construct::Actions && o.detail.starts_with(&named))
        .map(|o| o.detail.clone())
        .collect()
}

#[test]
fn a_filter_action_the_plan_cannot_serve_is_left_out_on_its_drawn_source_by_name() {
    let (prepared, capture) = prepare();
    // Not in the plan's record: no worksheet it filters is planned with its filter.
    let mut absent = data(&prepared);
    absent.set_actions(Vec::new());
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&absent));
    assert!(input.actions.is_empty(), "{:?}", input.actions);
    assert_eq!(
        actions_left_out(&input, "ws:Sales by Region", "Filter Totals by Region"),
        [
            "the action `Filter Totals by Region` is left out (filterTargetUnplanned): no worksheet \
          it filters is planned with its filter"
        ]
    );
    assert!(codes(&input).contains(&"ASM0406".to_owned()));
    // In the record, but its drawn source is not a planned source of it.
    let mut unsourced = data(&prepared);
    let mut record = unsourced.actions().to_vec();
    assert_eq!(record.len(), 1);
    record[0].sources.clear();
    unsourced.set_actions(record);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&unsourced));
    assert!(input.actions.is_empty(), "{:?}", input.actions);
    assert_eq!(
        actions_left_out(&input, "ws:Sales by Region", "Filter Totals by Region"),
        [
            "the action `Filter Totals by Region` is left out (filterSourceUnplanned): its source \
          worksheet has no planned query"
        ]
    );
    assert!(codes(&input).contains(&"ASM0406".to_owned()));
}

fn with_unread_action_target(mut data: DataQueries) -> DataQueries {
    let mut record = data.actions().to_vec();
    let write = &mut record[0].writes[0];
    let mut inputs = data.inputs().to_vec();
    let mut unread = inputs
        .iter()
        .find(|input| input.id() == write.input)
        .unwrap()
        .clone();
    let rfm_ir::plan::PlanInput::Filter { id, .. } = &mut unread else {
        panic!("the action writes a filter");
    };
    *id = "action:unread".to_owned();
    write.input.clone_from(id);
    inputs.push(unread);
    data.set_inputs(inputs);
    data.set_actions(record);
    data
}

#[test]
fn a_filter_action_with_only_unread_targets_is_left_out_by_name() {
    let (prepared, capture) = prepare();
    let data = with_unread_action_target(data(&prepared));
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert!(input.actions.is_empty(), "{:?}", input.actions);
    assert_eq!(
        actions_left_out(&input, "ws:Sales by Region", "Filter Totals by Region"),
        [
            "the action `Filter Totals by Region` is left out (filterTargetNotDrawn): no worksheet \
             it filters is drawn from a planned query"
        ]
    );
    assert!(input.selections.is_empty(), "{:?}", input.selections);
    assert!(codes(&input).contains(&"ASM0406".to_owned()));
}

#[test]
fn a_filter_action_keeps_only_the_targets_a_query_reads() {
    let (prepared, capture) = prepare();
    let planned = data(&prepared);
    let read = planned.actions()[0].writes[0].clone();
    let mut data = with_unread_action_target(planned);
    let mut record = data.actions().to_vec();
    record[0].writes.push(read.clone());
    data.set_actions(record);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let [AppAction::Filter { targets, .. }] = input.actions.as_slice() else {
        panic!("expected the filter action, got {:?}", input.actions);
    };
    let key = &input
        .inputs
        .iter()
        .find(|i| i.input.id() == read.input)
        .unwrap()
        .key;
    assert_eq!(targets.iter().map(|t| &t.filter).collect::<Vec<_>>(), [key]);
    assert_eq!(input.selections.len(), 1);
    assert!(actions_left_out(&input, "ws:Sales by Region", "Filter Totals by Region").is_empty());
}

#[test]
fn a_filter_action_keeps_the_target_only_a_member_list_reads() {
    use rfm_assemble::data::{PlannedModule, PlannedVariant};
    use rfm_ir::plan::{
        ModuleInput, ModuleStatus, ParameterEffectKind, QueryTemplate, SlotForm, TemplateSegment,
    };

    let (prepared, capture) =
        prepare_twb(member_list_controls().replace("values='database'", "values='relevant'"));
    let mut data = with_unread_action_target(data(&prepared));
    let write = data.actions()[0].writes[0].input.clone();
    let worksheet = "ws:Sales by Region".parse().unwrap();
    let (filter, mut domain) = prepared
        .model
        .filters
        .iter()
        .find_map(|f| {
            Some((
                f.id.clone(),
                data.domain(&worksheet, &f.id)?.as_ref().ok()?.clone(),
            ))
        })
        .unwrap();
    domain.module = Some(PlannedModule {
        status: ModuleStatus::Complete,
        inputs: vec![ModuleInput {
            input: write.clone(),
            effect: ParameterEffectKind::Literal,
        }],
        variants: vec![PlannedVariant::Served {
            when: Vec::new(),
            template: QueryTemplate {
                segments: vec![
                    TemplateSegment::Text {
                        text: "EVALUATE CALCULATETABLE(VALUES('orders'[region]), ".to_owned(),
                    },
                    TemplateSegment::Slot {
                        input: write.clone(),
                        form: SlotForm::Members {
                            column: "'orders'[region]".to_owned(),
                        },
                    },
                    TemplateSegment::Text {
                        text: ")".to_owned(),
                    },
                ],
            },
            columns: BTreeMap::from([(domain.instance.clone(), domain.column.name.clone())]),
        }],
    });
    data.insert_domain(worksheet, filter, Ok(domain));

    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let reads_write = |q: &rfm_ir::app::QueryModule| {
        q.module
            .as_ref()
            .is_some_and(|module| module.inputs.iter().any(|i| i.input == write))
    };
    assert!(input.domains.iter().any(|d| reads_write(&d.query)));
    assert!(!input.queries.iter().any(reads_write));
    let [AppAction::Filter { targets, .. }] = input.actions.as_slice() else {
        panic!("expected the member-list action, got {:?}", input.actions);
    };
    let key = &input
        .inputs
        .iter()
        .find(|i| i.input.id() == write)
        .unwrap()
        .key;
    assert_eq!(targets.iter().map(|t| &t.filter).collect::<Vec<_>>(), [key]);
    assert_eq!(input.selections.len(), 1);
    assert!(actions_left_out(&input, "ws:Sales by Region", "Filter Totals by Region").is_empty());
}

#[test]
fn a_repeated_parameter_action_is_wired_through_its_twin_and_one_reading_nothing_is_left_out() {
    use rfm_ir::app::AppAction;

    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    // A parameter nothing in the workbook reads.
    let parameters = "    </datasource>\n    <datasource caption='Orders'";
    let unread = format!(
        "      <column caption='Unused' datatype='string' name='[Parameter 3]' \
         param-domain-type='any' role='measure' type='nominal' value='&quot;x&quot;'>
        <calculation class='tableau' formula='&quot;x&quot;' />
      </column>
{parameters}"
    );
    assert!(twb.contains(parameters));
    let end = "  </actions>";
    let action = |caption: &str, name: &str, parameter: &str| {
        format!(
            "    <edit-parameter-action caption='{caption}' name='[{name}]'>
      <activation type='on-select' />
      <source dashboard='Overview' type='sheet' worksheet='Sales by Region' />
      <params>
        <param name='source-field' value='[federated.golden].[none:Region:nk]' />
        <param name='target-parameter' value='[Parameters].[{parameter}]' />
      </params>
      <agg-type type='attr' />
      <clear-option type='assign-fixed-value' value='s:LROOT:Segment' />
    </edit-parameter-action>
"
        )
    };
    let actions = format!(
        "{}{}{}{end}",
        action("Pick Breakdown", "Action2_Pick", "Parameter 1"),
        action("Pick Breakdown Again", "Action3_Pick", "Parameter 1"),
        action("Pick Unused", "Action4_Pick", "Parameter 3"),
    );
    let (prepared, capture) = prepare_twb(
        twb.replacen(parameters, &unread, 1)
            .replacen(end, &actions, 1),
    );
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let wired: Vec<&str> = input
        .actions
        .iter()
        .filter_map(|a| match a {
            AppAction::Parameter { caption, .. } => Some(caption.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(wired, ["Pick Breakdown"]);
    assert!(actions_left_out(&input, "ws:Sales by Region", "Pick Breakdown").is_empty());
    // The duplicate is wired through the action kept for it, not left out.
    assert!(actions_left_out(&input, "ws:Sales by Region", "Pick Breakdown Again").is_empty());
    let stands_for: Vec<&str> = input
        .actions
        .iter()
        .filter_map(|a| match a {
            AppAction::Parameter { sources, .. } => Some(sources),
            _ => None,
        })
        .flatten()
        .filter(|s| s.sheet.as_str() == "ws:Sales by Region")
        .flat_map(|s| s.stands_for.iter().map(rfm_ir::NodeId::as_str))
        .collect();
    assert_eq!(stands_for, ["action:Action3_Pick"]);
    let notes: Vec<&str> = input
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("(parameterDuplicate)"))
        .map(|d| {
            assert_eq!(d.severity, rfm_ir::Severity::Info, "{d:?}");
            d.message.as_str()
        })
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with(
            "worksheet `Sales by Region`: the action `Pick Breakdown Again` is wired through the \
             action `Pick Breakdown` (parameterDuplicate): the two set "
        ),
        "{}",
        notes[0]
    );
    assert_eq!(
        actions_left_out(&input, "ws:Sales by Region", "Pick Unused"),
        [
            "the action `Pick Unused` is left out (parameterUnread): nothing the app draws reads \
          the parameter it sets"
        ]
    );
    assert!(codes(&input).contains(&"ASM0406".to_owned()));
}
fn prepare_highlight(
    target: &str,
    fields: &str,
) -> (rfm_assemble::stages::Prepared, OracleCapture) {
    let twb = String::from_utf8(read("golden-orders.twb")).unwrap();
    let end = "  </actions>";
    let highlight = format!(
        "    <action caption='Highlight Region' name='[Action3_Brush]'>
      <activation auto-clear='true' type='on-select' />
      <source dashboard='Overview' type='sheet' worksheet='Sales by Region' />
      <command command='tsc:brush'>
        {fields}
        <param name='target' value='{target}' />
      </command>
    </action>
{end}"
    );
    prepare_twb(twb.replacen(end, &highlight, 1))
}

fn golden_highlight(input: &rfm_ir::app::AppInput) -> serde_json::Value {
    let mut actions = input
        .actions
        .iter()
        .map(|action| serde_json::to_value(action).unwrap())
        .filter(|action| action["kind"] == "highlight");
    let action = actions.next().expect("a wired highlight action");
    assert!(actions.next().is_none());
    action
}

fn golden_highlight_omissions(input: &rfm_ir::app::AppInput) -> Vec<(&str, &str)> {
    input
        .sheets
        .iter()
        .flat_map(|sheet| {
            sheet
                .omissions
                .iter()
                .filter(|o| {
                    o.construct == rfm_ir::app::Construct::Actions
                        && o.detail.contains("Highlight Region")
                })
                .map(|o| (sheet.id.as_str(), o.detail.as_str()))
        })
        .collect()
}

fn leave_segment_shapes_as_placeholder(
    prepared: &mut rfm_assemble::stages::Prepared,
    data: &mut DataQueries,
) {
    leave_as_placeholder(prepared, data, "Segment Shapes");
}

fn leave_as_placeholder(
    prepared: &mut rfm_assemble::stages::Prepared,
    data: &mut DataQueries,
    name: &str,
) {
    let sheet = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|s| s.name == name)
        .unwrap();
    data.insert_unplanned(sheet.id.clone(), vec!["blocked for the test".to_owned()]);
    // Fixture-mode charts can still draw without a query; block the chart's lowering too.
    sheet.layers[0].mark = rfm_ir::visual::MarkType::Density;
}

#[test]
fn golden_wires_a_highlight_action_to_a_target_that_lacks_the_field() {
    use serde_json::json;

    let (prepared, capture) =
        prepare_highlight("Totals", "<param name='field-captions' value='Region' />");
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let action = golden_highlight(&input);
    assert_eq!(action["fields"], json!(["Region"]));
    assert_eq!(
        action["sources"],
        json!([{"sheet": "ws:Sales by Region", "panes": [{"pane": 0, "fields": ["region"]}]}])
    );
    assert_eq!(
        action["targets"],
        json!([{"sheet": "ws:Totals", "fields": [null]}])
    );
    let selection = input
        .selections
        .iter()
        .find(|s| s.sheet.as_str() == "ws:Sales by Region")
        .unwrap();
    assert_eq!(
        selection.actions,
        ["filterTotalsByRegion", action["export"].as_str().unwrap()]
    );
    assert!(golden_highlight_omissions(&input).is_empty());
}

#[test]
fn golden_wires_a_highlight_action_to_a_target_that_carries_the_field() {
    let (prepared, capture) = prepare_highlight(
        "Segment Shapes",
        "<param name='field-captions' value='Region' />",
    );
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let key = &input
        .queries
        .iter()
        .find(|q| q.sheet.as_str() == "ws:Segment Shapes")
        .unwrap()
        .fields
        .iter()
        .find(|f| f.column == "[Region]")
        .expect("Segment Shapes carries Region")
        .key;
    assert_eq!(
        golden_highlight(&input)["targets"],
        serde_json::json!([{"sheet": "ws:Segment Shapes", "fields": [key]}])
    );
}

#[test]
fn golden_wires_a_highlight_whose_source_is_its_own_target() {
    use serde_json::json;

    let (prepared, capture) = prepare_highlight(
        "Sales by Region",
        "<param name='field-captions' value='Region' />",
    );
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let action = golden_highlight(&input);
    let sheet = "ws:Sales by Region";
    let key = &input
        .queries
        .iter()
        .find(|q| q.sheet.as_str() == sheet)
        .unwrap()
        .fields
        .iter()
        .find(|f| f.column == "[Region]")
        .expect("Sales by Region carries Region")
        .key;
    assert_eq!(
        action["sources"],
        json!([{"sheet": sheet, "panes": [{"pane": 0, "fields": [key]}]}])
    );
    assert_eq!(
        action["targets"],
        json!([{"sheet": sheet, "fields": [key]}])
    );
    assert!(golden_highlight_omissions(&input).is_empty());
}

#[test]
fn golden_wires_a_highlight_between_two_sources() {
    let (mut prepared, capture) = prepare_highlight(
        "Segment Shapes",
        "<param name='field-captions' value='Region' />",
    );
    let brush = prepared
        .model
        .actions
        .iter_mut()
        .find(|a| a.caption.as_deref() == Some("Highlight Region"))
        .unwrap();
    brush.sources.push(brush.targets[0].clone());
    brush.targets.insert(0, brush.sources[0].clone());

    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let action = golden_highlight(&input);
    for role in ["sources", "targets"] {
        let sheets: Vec<_> = action[role]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["sheet"].as_str().unwrap())
            .collect();
        assert_eq!(
            sheets,
            ["ws:Sales by Region", "ws:Segment Shapes"],
            "{role}"
        );
    }
}

#[test]
fn golden_leaves_out_a_highlight_target_that_is_not_drawn() {
    let (mut prepared, capture) = prepare_highlight(
        "Segment Shapes",
        "<param name='field-captions' value='Region' />",
    );
    let mut data = data(&prepared);
    leave_segment_shapes_as_placeholder(&mut prepared, &mut data);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert_eq!(
        golden_highlight_omissions(&input),
        [(
            "ws:Sales by Region",
            "the action `Highlight Region` is left out (highlightTarget): no target of the action is drawn; `Segment Shapes`: the app does not draw it as a chart",
        )]
    );
}

#[test]
fn golden_accounts_for_a_highlight_whose_only_target_is_refused() {
    let (prepared, capture) = prepare_highlight(
        "Segment Shapes",
        "<param name='field-captions' value='Region' />",
    );
    let mut plan = highlight_plan_without_queries(&prepared, &[]);
    let record = &mut plan.highlights[0];
    let target = record.targets.pop().unwrap();
    assert!(record.targets.is_empty());
    record.refused.push(rfm_ir::plan::HighlightRefusal {
        construct: "highlightTarget".to_owned(),
        worksheet: Some(target.worksheet),
        reason: "its panes carry different fields of the action".to_owned(),
    });
    let data = DataQueries::from_plan(&plan);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert_eq!(
        golden_highlight_omissions(&input),
        [(
            "ws:Sales by Region",
            "the action `Highlight Region` is left out (highlightTarget): no target of the action is drawn; `Segment Shapes`: its panes carry different fields of the action",
        )]
    );
}

#[test]
fn golden_omits_a_wholly_refused_highlight_on_its_drawn_source_and_names_the_undrawn_one() {
    let (mut prepared, capture) =
        prepare_highlight("Totals", "<param name='special-fields' value='all' />");
    let undrawn = prepared
        .model
        .worksheets
        .iter()
        .find(|s| s.name == "Segment Shapes")
        .unwrap()
        .id
        .clone();
    let action = prepared
        .model
        .actions
        .iter_mut()
        .find(|a| a.caption.as_deref() == Some("Highlight Region"))
        .unwrap();
    action.sources.push(undrawn);
    let mut data = data(&prepared);
    leave_segment_shapes_as_placeholder(&mut prepared, &mut data);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert_eq!(
        golden_highlight_omissions(&input),
        [
            (
                "ws:Sales by Region",
                "the action `Highlight Region` is left out (highlightAllFields): the action matches all fields",
            ),
            (
                "ws:Segment Shapes",
                "the action `Highlight Region` is left out on this worksheet (sourceNotDrawn): its source worksheet `Segment Shapes` is drawn as a placeholder (channel, mark)",
            ),
        ]
    );
}

#[test]
fn golden_names_every_action_whose_only_source_is_a_placeholder() {
    let (mut prepared, capture) =
        prepare_highlight("Totals", "<param name='field-captions' value='Region' />");
    let mut data = data(&prepared);
    leave_as_placeholder(&mut prepared, &mut data, "Sales by Region");
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    assert!(input.actions.is_empty(), "{:?}", input.actions);
    assert!(input.selections.is_empty());
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.id.as_str() == "ws:Sales by Region")
        .unwrap();
    assert!(!sheet.blockers.is_empty());
    let omissions: Vec<&str> = sheet.omissions.iter().map(|o| o.detail.as_str()).collect();
    let mut captions: Vec<String> = prepared
        .model
        .actions
        .iter()
        .filter(|a| a.sources.iter().any(|s| s.as_str() == "ws:Sales by Region"))
        .map(|a| a.caption.clone().unwrap_or_else(|| a.name.clone()))
        .collect();
    captions.sort();
    assert_eq!(captions.len(), 2, "{captions:?}");
    let expected: Vec<String> = captions
        .iter()
        .map(|c| {
            format!(
                "the action `{c}` is left out (sourceNotDrawn): its source worksheet `Sales by \
                 Region` is drawn as a placeholder (mark)"
            )
        })
        .collect();
    assert_eq!(omissions, expected);
    let warned = input
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "ASM0406" && d.message.contains("(sourceNotDrawn)"))
        .count();
    assert_eq!(warned, 2);
}

fn prepare_two_source_highlight() -> (rfm_assemble::stages::Prepared, OracleCapture) {
    let (mut prepared, capture) = prepare_highlight(
        "Segment Shapes",
        "<param name='field-captions' value='Region' />",
    );
    let second = prepared
        .model
        .worksheets
        .iter()
        .find(|ws| ws.name == "Sales Mix")
        .unwrap()
        .id
        .clone();
    prepared
        .model
        .actions
        .iter_mut()
        .find(|a| a.caption.as_deref() == Some("Highlight Region"))
        .unwrap()
        .sources
        .push(second);
    (prepared, capture)
}

fn highlight_plan_without_queries(
    prepared: &rfm_assemble::stages::Prepared,
    unplanned: &[&str],
) -> rfm_ir::plan::DataPlan {
    let names = rfm_plan::NameMap::synthetic(&prepared.workbook);
    let mut plan = rfm_plan::plan(&prepared.model, &names, &options()).plan;
    for ws in &mut plan.worksheets {
        if unplanned.contains(&ws.worksheet.as_str()) {
            ws.query = None;
        }
    }
    // Keep the visual plans intact, but omit the missing queries from the highlight record.
    for action in &mut plan.highlights {
        action
            .sources
            .retain(|s| !unplanned.contains(&s.worksheet.as_str()));
        action
            .targets
            .retain(|t| !unplanned.contains(&t.worksheet.as_str()));
    }
    plan
}

fn data_without_highlight_queries(
    prepared: &rfm_assemble::stages::Prepared,
    unplanned: &[&str],
) -> DataQueries {
    DataQueries::from_plan(&highlight_plan_without_queries(prepared, unplanned))
}

#[test]
fn golden_accounts_for_both_drawn_sources_of_an_invalid_highlight_record() {
    let (prepared, capture) = prepare_two_source_highlight();
    let mut plan = highlight_plan_without_queries(&prepared, &["ws:Sales Mix"]);
    let record = &mut plan.highlights[0];
    assert_eq!(record.targets.len(), 1);
    assert!(!record.targets[0].grains.is_empty());
    record.targets.push(rfm_ir::plan::HighlightTarget {
        worksheet: rfm_ir::NodeId::parse("ws:Totals").unwrap(),
        grains: Vec::new(),
    });
    let data = DataQueries::from_plan(&plan);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    golden_drawn_sheet(&input, "ws:Sales by Region");
    golden_drawn_sheet(&input, "ws:Sales Mix");
    assert!(
        !input
            .actions
            .iter()
            .any(|a| matches!(a, rfm_ir::app::AppAction::Highlight { .. }))
    );
    assert!(input.diagnostics.iter().any(|d| {
        d.severity == rfm_ir::Severity::Error
            && d.code.as_str() == "ASM0406"
            && d.message
                == "invalid highlight record for `Highlight Region`: the plan carries a target without grains"
    }));
    let mut omissions = golden_highlight_omissions(&input);
    omissions.sort_unstable();
    let detail = "the action `Highlight Region` is left out (highlightAction): its plan record is invalid: the plan carries a target without grains";
    assert_eq!(
        omissions,
        [("ws:Sales Mix", detail), ("ws:Sales by Region", detail)]
    );
}

#[test]
fn golden_accounts_for_both_drawn_sources_of_a_wholly_refused_highlight() {
    let (prepared, capture) = prepare_two_source_highlight();
    let mut plan = highlight_plan_without_queries(&prepared, &["ws:Sales Mix"]);
    let record = &mut plan.highlights[0];
    assert_eq!(record.sources.len(), 1);
    record.refused.push(rfm_ir::plan::HighlightRefusal {
        construct: "highlightAllFields".to_owned(),
        worksheet: None,
        reason: "the action matches all fields".to_owned(),
    });
    let data = DataQueries::from_plan(&plan);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    golden_drawn_sheet(&input, "ws:Sales by Region");
    golden_drawn_sheet(&input, "ws:Sales Mix");
    assert!(
        !input
            .actions
            .iter()
            .any(|a| matches!(a, rfm_ir::app::AppAction::Highlight { .. }))
    );
    let mut omissions = golden_highlight_omissions(&input);
    omissions.sort_unstable();
    let detail = "the action `Highlight Region` is left out (highlightAllFields): the action matches all fields";
    assert_eq!(
        omissions,
        [("ws:Sales Mix", detail), ("ws:Sales by Region", detail)]
    );
}

fn golden_drawn_sheet<'a>(
    input: &'a rfm_ir::app::AppInput,
    id: &str,
) -> &'a rfm_ir::app::SheetModule {
    let sheet = input.sheets.iter().find(|s| s.id.as_str() == id).unwrap();
    assert!(sheet.chart.is_some() && sheet.blockers.is_empty(), "{id}");
    sheet
}

const UNPLANNED_GOLDEN_HIGHLIGHT: &str = "the action `Highlight Region` is left out \
    (highlightSourceUnplanned): its source worksheet has no planned query";

#[test]
fn golden_keeps_the_omission_on_the_unplanned_drawn_highlight_source() {
    let (prepared, capture) = prepare_two_source_highlight();
    let data = data_without_highlight_queries(&prepared, &["ws:Sales Mix"]);
    assert_eq!(data.highlights()[0].sources.len(), 1);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    golden_drawn_sheet(&input, "ws:Sales by Region");
    golden_drawn_sheet(&input, "ws:Sales Mix");
    let highlight = golden_highlight(&input);
    assert_eq!(highlight["sources"][0]["sheet"], "ws:Sales by Region");
    assert_eq!(highlight["sources"].as_array().unwrap().len(), 1);
    assert_eq!(
        golden_highlight_omissions(&input),
        [("ws:Sales Mix", UNPLANNED_GOLDEN_HIGHLIGHT)]
    );
}

#[test]
fn golden_keeps_both_drawn_source_omissions_when_the_highlight_record_is_empty() {
    let (prepared, capture) = prepare_two_source_highlight();
    let data = data_without_highlight_queries(
        &prepared,
        &["ws:Sales by Region", "ws:Sales Mix", "ws:Segment Shapes"],
    );
    let record = &data.highlights()[0];
    assert!(record.sources.is_empty() && record.targets.is_empty() && record.refused.is_empty());
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    golden_drawn_sheet(&input, "ws:Sales by Region");
    golden_drawn_sheet(&input, "ws:Sales Mix");
    assert!(
        !input
            .actions
            .iter()
            .any(|a| matches!(a, rfm_ir::app::AppAction::Highlight { .. }))
    );
    let mut omissions = golden_highlight_omissions(&input);
    omissions.sort_unstable();
    assert_eq!(
        omissions,
        [
            ("ws:Sales Mix", UNPLANNED_GOLDEN_HIGHLIGHT),
            ("ws:Sales by Region", UNPLANNED_GOLDEN_HIGHLIGHT),
        ]
    );
}

#[test]
fn golden_keeps_highlight_action_without_a_plan_record() {
    let (prepared, capture) = prepare_highlight(
        "Segment Shapes",
        "<param name='field-captions' value='Region' />",
    );
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    golden_drawn_sheet(&input, "ws:Sales by Region");
    assert!(
        !input
            .actions
            .iter()
            .any(|a| matches!(a, rfm_ir::app::AppAction::Highlight { .. }))
    );
    assert_eq!(
        golden_highlight_omissions(&input),
        [(
            "ws:Sales by Region",
            "the action `Highlight Region` is left out (highlightAction): the app does not highlight marks",
        )]
    );
}

#[test]
fn golden_accounts_for_every_drawn_highlight_source() {
    use rfm_ir::app::{AppAction, Construct};
    use rfm_ir::semantic::ActionType;

    let (mut prepared, capture) = prepare_two_source_highlight();
    let action = prepared
        .model
        .actions
        .iter_mut()
        .find(|a| a.action_type == ActionType::Highlight)
        .unwrap();
    let mut all_fields = action.clone();
    all_fields.id = rfm_ir::NodeId::parse("action:golden-all-fields").unwrap();
    all_fields.caption = Some("Highlight All".to_owned());
    all_fields.all_fields = true;
    let mut no_target = action.clone();
    no_target.id = rfm_ir::NodeId::parse("action:golden-no-target").unwrap();
    no_target.caption = Some("Highlight Undrawn".to_owned());
    action
        .targets
        .push(rfm_ir::NodeId::parse("ws:Profit Grid").unwrap());
    prepared.model.actions.extend([all_fields, no_target]);
    let mut data = data_without_highlight_queries(&prepared, &["ws:Sales Mix"]);
    leave_segment_shapes_as_placeholder(&mut prepared, &mut data);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));

    let mut checked = 0;
    let mut notes_on_wired = 0;
    for action in &prepared.model.actions {
        if action.action_type != ActionType::Highlight {
            continue;
        }
        let caption = action.caption.as_deref().unwrap_or(&action.name);
        let omitted = format!("the action `{caption}` is left out (");
        let target_note = format!("the action `{caption}` does not highlight `");
        for id in &action.sources {
            let sheet = golden_drawn_sheet(&input, id.as_str());
            let wired = input
                .actions
                .iter()
                .filter(|a| {
                    matches!(a, AppAction::Highlight { id: action_id, sources, .. }
                        if action_id == &action.id && sources.iter().any(|s| &s.sheet == id))
                })
                .count();
            let omissions = sheet
                .omissions
                .iter()
                .filter(|o| o.construct == Construct::Actions && o.detail.starts_with(&omitted))
                .count();
            assert_eq!(wired + omissions, 1, "{caption} on {id}");
            let target_notes = sheet
                .omissions
                .iter()
                .filter(|o| o.construct == Construct::Actions && o.detail.starts_with(&target_note))
                .count();
            if wired == 0 {
                assert_eq!(target_notes, 0, "{caption} on {id}");
            } else {
                notes_on_wired += target_notes;
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 6);
    assert_eq!(notes_on_wired, 1);
}

/// A captured scenario of the golden workbook whose steps and selections are `steps` and
/// `selections`.
fn selection_scenario(
    steps: serde_json::Value,
    selections: serde_json::Value,
) -> rfm_ir::oracle::ScenarioCapture {
    let capture: serde_json::Value = serde_json::from_slice(&read("capture.json")).unwrap();
    let mut scenario = capture["scenarios"][0].clone();
    scenario["id"] = "click".into();
    scenario["steps"] = steps;
    scenario["state"]["selections"] = selections;
    serde_json::from_value(scenario).unwrap()
}

/// Tableau's report of `regions` selected on the bar chart by region.
fn regions_selected(regions: &[&str]) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = regions
        .iter()
        .map(|r| serde_json::json!([{ "value": r, "formatted": r }, { "value": 1, "formatted": "1" }]))
        .collect();
    serde_json::json!([{
        "worksheet": "Sales by Region",
        "tables": [{
            "columns": [
                { "fieldName": "Region", "fieldId": "[federated.golden].[none:Region:nk]", "dataType": "string" },
                { "fieldName": "SUM(Sales)", "fieldId": "[federated.golden].[sum:Sales:qk]", "dataType": "float" }
            ],
            "rows": rows
        }]
    }])
}

#[test]
fn a_captured_selection_is_clicked_by_its_marks_dimensions_and_sets_the_actions_inputs() {
    let (prepared, capture) = prepare();
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let select = serde_json::json!([{
        "op": "selectMarks", "worksheet": "Sales by Region", "field": "Region",
        "values": ["East", "West"], "mode": "replace"
    }]);
    let clicks = rfm_assemble::module::clicks(
        &input,
        &selection_scenario(select, regions_selected(&["East", "West", "East"])),
    )
    .unwrap();
    assert_eq!(clicks.len(), 1);
    let click = &clicks[0];
    assert_eq!(click.chart, "sales-by-region");
    assert_eq!(
        serde_json::to_value(&click.marks).unwrap(),
        serde_json::json!([{ "region": "East" }, { "region": "West" }]),
        "a mark is its dimensions only, each once"
    );
    assert_eq!(
        click.types.get("region").map(String::as_str),
        Some("string")
    );
    assert_eq!(
        click.sets.iter().map(String::as_str).collect::<Vec<_>>(),
        ["action:actfilter:Totals/Action1_Region"]
    );

    let cleared = serde_json::json!([
        { "op": "selectMarks", "worksheet": "Sales by Region", "field": "Region",
          "values": ["East"], "mode": "replace" },
        { "op": "clearSelection", "worksheet": "Sales by Region" }
    ]);
    let none =
        rfm_assemble::module::clicks(&input, &selection_scenario(cleared, serde_json::json!([])))
            .unwrap();
    assert!(
        none.is_empty(),
        "a selection cleared last is left to the store: {none:?}"
    );

    // A chart without a planned query draws no marks on live data: nothing to click.
    let mut unplanned = input.clone();
    for query in &mut unplanned.queries {
        query.dax = None;
    }
    let select = serde_json::json!([{
        "op": "selectMarks", "worksheet": "Sales by Region", "field": "Region",
        "values": ["East"], "mode": "replace"
    }]);
    let reason = rfm_assemble::module::clicks(
        &unplanned,
        &selection_scenario(select, regions_selected(&["East"])),
    )
    .unwrap_err();
    assert!(reason.contains("no planned query"), "{reason}");
}

#[test]
fn a_selection_the_app_refuses_is_not_clicked_and_says_why() {
    let input = with_parameter_action("<clear-option type='some-future-option' />");
    let select = serde_json::json!([{
        "op": "selectMarks", "worksheet": "Sales by Region", "field": "Region",
        "values": ["East"], "mode": "replace"
    }]);
    let reason = rfm_assemble::module::clicks(
        &input,
        &selection_scenario(select.clone(), regions_selected(&["East"])),
    )
    .unwrap_err();
    assert!(
        reason.contains("refuses a selection") && reason.contains("Pick Breakdown"),
        "{reason}"
    );

    let (prepared, capture) = prepare();
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let reason =
        rfm_assemble::module::clicks(&input, &selection_scenario(select, serde_json::json!([])))
            .unwrap_err();
    assert!(reason.contains("reports no mark selected"), "{reason}");
}

#[test]
fn a_selection_a_parameter_action_took_is_clicked_by_the_steps_values() {
    use rfm_ir::app::AppAction;

    let mut input =
        with_parameter_action("<clear-option type='assign-fixed-value' value='s:LROOT:Segment' />");
    let select = |mode: &str| {
        serde_json::json!([{
            "op": "selectMarks", "worksheet": "Sales by Region", "field": "Region",
            "values": ["East", "East"], "mode": mode
        }])
    };
    let reason = rfm_assemble::module::clicks(
        &input,
        &selection_scenario(select("replace"), serde_json::json!([])),
    )
    .unwrap_err();
    assert!(
        reason.contains("reports no mark selected"),
        "a filter action's selection is never dropped: {reason}"
    );
    // Unless the capture records that a parameter action took it and no mark is held: then
    // nothing is clicked, and the store sets the parameters Tableau reports.
    let mut taken = selection_scenario(select("replace"), serde_json::json!([]));
    taken.step_effects = vec![rfm_ir::oracle::StepEffect {
        step: 0,
        selected_marks: 0,
        parameters_changed: vec!["Breakdown".into()],
        selection: None,
    }];
    assert!(
        rfm_assemble::module::clicks(&input, &taken)
            .unwrap()
            .is_empty()
    );

    let filters: Vec<String> = input
        .actions
        .iter()
        .filter(|a| matches!(a, AppAction::Filter { .. }))
        .map(|a| a.export().to_owned())
        .collect();
    for selection in &mut input.selections {
        selection.actions.retain(|a| !filters.contains(a));
    }
    let clicks = rfm_assemble::module::clicks(
        &input,
        &selection_scenario(select("replace"), serde_json::json!([])),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&clicks[0].marks).unwrap(),
        serde_json::json!([{ "region": "East" }])
    );
    assert_eq!(
        clicks[0]
            .sets
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["fld:Parameters/Parameter 1"]
    );
    let reason = rfm_assemble::module::clicks(
        &input,
        &selection_scenario(select("add"), serde_json::json!([])),
    )
    .unwrap_err();
    assert!(reason.contains("mode"), "{reason}");
}

#[test]
fn g3_says_why_when_no_scenario_has_a_known_state() {
    let (prepared, capture) = prepare();
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let states = vec![(
        "click".to_owned(),
        Err("step 0 (selectByClick): not modelled".to_owned()),
    )];
    let cases =
        rfm_assemble::module::g3_cases(&input, &states, Some(&capture), &BTreeMap::new()).unwrap();
    let report = rfm_validate::gates::g3::run(&rfm_validate::gates::g3::G3Options {
        input: &input,
        app: std::path::PathBuf::new(),
        built: false,
        cases: &cases,
        live: None,
        values: None,
    });
    assert_eq!(report.outcome, rfm_ir::gates::GateOutcome::NotEvaluable);
    assert!(
        report.scenarios.iter().all(|s| s.scenario == "click"
            && s.failure
                .as_deref()
                .is_some_and(|f| f.contains("not modelled"))),
        "{:?}",
        report.scenarios
    );
    assert!(!report.scenarios.is_empty());
}

#[test]
fn a_step_tableau_refused_or_that_matched_nothing_is_not_a_scenario_and_is_counted_apart() {
    let (prepared, mut capture) = prepare();
    let data = data(&prepared);
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
    let select = serde_json::json!([{
        "op": "selectMarks", "worksheet": "Sales by Region", "field": "Region",
        "values": [null], "mode": "replace"
    }]);
    for (id, reason) in [
        ("refused", rfm_ir::oracle::FailureReason::ApiError),
        ("unmatched", rfm_ir::oracle::FailureReason::NoMatch),
        ("timed-out", rfm_ir::oracle::FailureReason::Timeout),
    ] {
        let mut scenario = selection_scenario(select.clone(), serde_json::json!([]));
        scenario.id = id.to_owned();
        scenario.failure = Some(rfm_ir::oracle::Failure::new(reason, "said so").at_step(0));
        capture.scenarios.push(scenario);
    }
    let states: Vec<(String, Result<rfm_plan::template::State, String>)> =
        ["refused", "unmatched", "timed-out"]
            .iter()
            .map(|id| ((*id).to_owned(), Ok(Default::default())))
            .collect();
    let cases =
        rfm_assemble::module::g3_cases(&input, &states, Some(&capture), &BTreeMap::new()).unwrap();
    let report = rfm_validate::gates::g3::run(&rfm_validate::gates::g3::G3Options {
        input: &input,
        app: std::path::PathBuf::new(),
        built: false,
        cases: &cases,
        live: None,
        values: None,
    });
    let not: Vec<(&str, &str, u32)> = report
        .not_scenarios
        .iter()
        .map(|n| (n.scenario.as_str(), n.cause.as_str(), n.step))
        .collect();
    assert_eq!(
        not,
        [("refused", "apiError", 0), ("unmatched", "noMatch", 0)]
    );
    // Only a refused or unmatched step makes it not a scenario; any other failure is the
    // capture's, and the scenario is still judged where its state puts it (here: not evaluable,
    // as no mark is reported selected).
    let judged: Vec<&str> = report
        .scenarios
        .iter()
        .map(|s| s.scenario.as_str())
        .collect();
    assert!(
        !judged.is_empty() && judged.iter().all(|s| *s == "timed-out"),
        "{judged:?}"
    );
    assert!(
        report.at_saved_state.is_empty(),
        "{:?}",
        report.at_saved_state
    );
}

struct HighlightFixture {
    input: AppInput,
    layers: BTreeMap<String, SheetLayer>,
    capture: OracleCapture,
}

impl HighlightFixture {
    fn new() -> Self {
        let (prepared, capture) = prepare();
        let data = data(&prepared);
        let mut input = rfm_assemble::build(&prepared.inputs(Some(&capture)).with_data(&data));
        let base = input
            .sheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .unwrap()
            .clone();
        let (mut board, zone) = input.dashboards.iter().find_map(|board| {
            board.zones.iter().find(|z| matches!(&z.content, ZoneRender::Sheet { sheet, .. } if *sheet == base.id))
                .map(|z| (board.clone(), z.clone()))
        }).unwrap();
        board.name = "Board".into();
        board.zones.clear();
        input.sheets = ["First", "Last", "Target"]
            .into_iter()
            .map(|name| {
                let mut s = base.clone();
                s.id = rfm_ir::NodeId::root(rfm_ir::NodeKind::new("ws"), name);
                s.name = name.into();
                s.component = name.into();
                s.dom_id = name.to_lowercase();
                s.omissions.clear();
                let mut z = zone.clone();
                z.dom_id = format!("zone-{}", s.dom_id);
                z.content = ZoneRender::Sheet {
                    sheet: s.id.clone(),
                    untitled: false,
                    standard: false,
                };
                board.zones.push(z);
                s
            })
            .collect();
        input.dashboards = vec![board];
        input.selections.clear();
        input.actions = vec![AppAction::Highlight {
            id: rfm_ir::NodeId::root(rfm_ir::NodeKind::new("act"), "Brush"),
            caption: "Brush".into(),
            export: "brush".into(),
            fields: vec!["Region".into()],
            sources: input.sheets[..2]
                .iter()
                .map(|s| AppActionSource {
                    sheet: s.id.clone(),
                    panes: vec![],
                })
                .collect(),
            targets: vec![AppHighlightTarget {
                sheet: input.sheets[2].id.clone(),
                fields: vec![Some("region".into())],
            }],
        }];
        let layers = input
            .sheets
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    SheetLayer {
                        sheet: s.name.clone(),
                        component: s.component.clone(),
                        layer: LibraryLayer::Grammar,
                        composite: None,
                        grammar: false,
                    },
                )
            })
            .collect();
        Self {
            input,
            layers,
            capture,
        }
    }

    fn cases(
        &mut self,
        scenario: ScenarioCapture,
    ) -> Result<Vec<G3Case>, rfm_assemble::module::G3CaseError> {
        let states = [(
            scenario.id.clone(),
            Ok(rfm_assemble::module::saved_state(&self.input)),
        )];
        self.capture.scenarios = vec![scenario];
        rfm_assemble::module::g3_cases(&self.input, &states, Some(&self.capture), &self.layers)
    }

    fn case(&mut self, scenario: ScenarioCapture) -> G3Case {
        self.cases(scenario).unwrap().pop().unwrap()
    }
}

fn highlight_scenario(
    clicks: &[&str],
    captured: &[&str],
    highlights: Vec<HighlightCapture>,
) -> ScenarioCapture {
    let steps: Vec<Value> = clicks.iter().map(|name| json!({
        "op": "selectMarks", "worksheet": name, "field": "Region", "values": ["red"], "mode": "replace"
    })).collect();
    let selections: Vec<Value> = captured
        .iter()
        .map(|name| {
            let mut selection = regions_selected(&["red"])[0].clone();
            selection["worksheet"] = json!(name);
            selection
        })
        .collect();
    let mut scenario = selection_scenario(json!(steps), json!(selections));
    scenario.state.active_sheet = "Board".into();
    scenario.state.highlights = Some(highlights);
    scenario
}

fn target_highlight() -> HighlightCapture {
    serde_json::from_value(json!({
        "worksheet": "Target", "active": true, "tupleIdsSeen": 1, "tupleIdsDecoded": 1,
        "panes": [{"pane": 0, "table": {
            "columns": [{"fieldName": "Region", "fieldId": "[federated.golden].[none:Region:nk]", "dataType": "string"}],
            "rows": [["red"]]
        }}]
    })).unwrap()
}

fn expect_highlight<'a>(case: &'a G3Case, worksheet: &str) -> &'a G3HighlightExpect {
    &case
        .highlights
        .as_ref()
        .unwrap()
        .charts
        .iter()
        .find(|h| h.worksheet == worksheet)
        .unwrap()
        .expect
}

fn assert_highlight_not_evaluable(case: &G3Case, message: &str) {
    assert_eq!(
        expect_highlight(case, "Target"),
        &G3HighlightExpect::NotEvaluable(message.into())
    );
}

#[test]
fn g3_cases_expects_tableaus_tuples_on_a_highlight_target() {
    let mut entry = target_highlight();
    let mut pane = entry.panes[0].clone();
    pane.pane = 1;
    pane.table
        .rows
        .push(vec![NativeValue::String("blue".into())]);
    entry.panes.push(pane);
    let case =
        HighlightFixture::new().case(highlight_scenario(&["First"], &["First"], vec![entry]));
    let G3HighlightExpect::Tuples { panes, types, .. } = expect_highlight(&case, "Target") else {
        panic!("target should have tuples")
    };
    assert_eq!(panes.len(), 1);
    assert_eq!(panes[0].keys, ["region"]);
    assert_eq!(
        json!(panes[0].tuples),
        json!([{"region": "red"}, {"region": "blue"}])
    );
    assert_eq!(types.get("region").map(String::as_str), Some("string"));
    let names: Vec<_> = case
        .highlights
        .unwrap()
        .charts
        .into_iter()
        .map(|h| h.chart)
        .collect();
    assert_eq!(names, ["last", "target"]);
}

#[test]
fn g3_cases_keeps_a_native_boolean_pane_dimension_beside_the_action_field() {
    let mut fixture = HighlightFixture::new();
    let target_query = &fixture.input.sheets[2].query;
    let query = fixture
        .input
        .queries
        .iter_mut()
        .find(|q| &q.name == target_query)
        .unwrap();
    let mut flag = query
        .fields
        .iter()
        .find(|f| f.key == "region")
        .unwrap()
        .clone();
    flag.key = "flag".into();
    flag.instance = rfm_ir::NodeId::root(rfm_ir::NodeKind::new("inst"), "Flag");
    flag.tableau_id = "[federated.golden].[none:Flag:nk]".into();
    flag.column = "[Flag]".into();
    flag.title = "Flag".into();
    let mut entry = target_highlight();
    entry.panes[0].table.columns.push(rfm_ir::oracle::Column {
        field_name: flag.title.clone(),
        field_id: Some(flag.tableau_id.clone()),
        data_type: "bool".into(),
    });
    entry.panes[0].table.rows[0].push(NativeValue::Boolean(false));
    query.fields.push(flag);

    let case = fixture.case(highlight_scenario(&["First"], &["First"], vec![entry]));
    let G3HighlightExpect::Tuples { panes, types, .. } = expect_highlight(&case, "Target") else {
        panic!("target should have tuples")
    };
    assert_eq!(panes[0].keys, ["flag", "region"]);
    assert_eq!(
        json!(panes[0].tuples),
        json!([{"flag": "False", "region": "red"}])
    );
    assert_eq!(types.get("flag").map(String::as_str), Some("string"));
}

#[test]
fn g3_cases_uses_the_last_clicked_source_of_one_highlight_action() {
    let mut f = HighlightFixture::new();
    let case = f.case(highlight_scenario(
        &["First", "Last"],
        &["First"],
        vec![target_highlight()],
    ));
    assert_highlight_not_evaluable(&case, "the source's selection is not Tableau's");
    let reversed = f.case(highlight_scenario(
        &["Last", "First"],
        &["First"],
        vec![target_highlight()],
    ));
    assert!(matches!(
        expect_highlight(&reversed, "Target"),
        G3HighlightExpect::Tuples { .. }
    ));
}

#[test]
fn g3_cases_says_when_two_active_actions_reach_the_chart() {
    let mut f = HighlightFixture::new();
    let mut second = f.input.actions[0].clone();
    if let AppAction::Highlight { id, export, .. } = &mut second {
        *id = rfm_ir::NodeId::root(rfm_ir::NodeKind::new("act"), "Other");
        *export = "other".into();
    }
    f.input.actions.push(second);
    let case = f.case(highlight_scenario(
        &["First"],
        &["First"],
        vec![target_highlight()],
    ));
    assert_highlight_not_evaluable(&case, "two highlight actions reach the chart");
}

#[test]
fn g3_cases_says_when_the_chart_lacks_the_action_fields() {
    let mut f = HighlightFixture::new();
    if let AppAction::Highlight { targets, .. } = &mut f.input.actions[0] {
        targets[0].fields = vec![None];
    }
    let case = f.case(highlight_scenario(&["First"], &["First"], vec![]));
    assert_highlight_not_evaluable(&case, "the chart lacks the action's fields");
}

#[test]
fn g3_cases_cannot_tell_nothing_matched_from_an_absent_or_inactive_entry() {
    let mut f = HighlightFixture::new();
    let mut entry = target_highlight();
    entry.active = false;
    entry.panes.clear();
    entry.tuple_ids_decoded = 0;
    entry.tuple_ids_seen = 0;
    for entries in [vec![], vec![entry]] {
        let case = f.case(highlight_scenario(&["First"], &["First"], entries));
        assert_highlight_not_evaluable(&case, "nothing matched");
    }
}

#[test]
fn g3_cases_quotes_a_highlight_read_failure() {
    let mut f = HighlightFixture::new();
    let mut entry = target_highlight();
    entry.active = false;
    entry.panes.clear();
    entry.failure = Some(Failure::new(FailureReason::ApiError, "reading failed"));
    let case = f.case(highlight_scenario(&["First"], &["First"], vec![entry]));
    assert_highlight_not_evaluable(&case, r#""reading failed""#);
}

#[test]
fn g3_cases_says_when_a_highlight_column_has_no_field_id() {
    let mut entry = target_highlight();
    entry.panes[0].table.columns[0].field_id = None;
    let case =
        HighlightFixture::new().case(highlight_scenario(&["First"], &["First"], vec![entry]));
    assert_highlight_not_evaluable(&case, "a pane column has no field id");
}

#[test]
fn g3_cases_says_when_a_highlight_column_is_not_a_query_dimension() {
    let mut entry = target_highlight();
    entry.panes[0].table.columns[0].field_id = Some("[federated.golden].[sum:Sales:qk]".into());
    let case =
        HighlightFixture::new().case(highlight_scenario(&["First"], &["First"], vec![entry]));
    assert_highlight_not_evaluable(
        &case,
        "a pane column is not a dimension of the chart's query ([federated.golden].[sum:Sales:qk])",
    );
}

#[test]
fn g3_cases_says_when_a_highlight_value_is_not_finite() {
    let mut entry = target_highlight();
    entry.panes[0].table.rows[0][0] = NativeValue::NonFinite {
        non_finite: rfm_ir::oracle::NonFinite::NaN,
    };
    let case =
        HighlightFixture::new().case(highlight_scenario(&["First"], &["First"], vec![entry]));
    assert_highlight_not_evaluable(&case, "a value Tableau sends is not finite (Region)");
}

#[test]
fn g3_cases_does_not_judge_a_highlight_reproduced_from_step_marks() {
    let case = HighlightFixture::new().case(highlight_scenario(
        &["First"],
        &[],
        vec![target_highlight()],
    ));
    assert_eq!(
        case.clicks[0].marks,
        vec![BTreeMap::from([("region".into(), json!("red"))])]
    );
    assert_highlight_not_evaluable(&case, "the source's selection is not Tableau's");
}

#[test]
fn g3_cases_does_not_judge_own_selection_beside_another_sources_highlight() {
    let case = HighlightFixture::new().case(highlight_scenario(
        &["First", "Target"],
        &["First", "Target"],
        vec![target_highlight()],
    ));
    assert_highlight_not_evaluable(&case, "own selection beside another source's highlight");
}

#[test]
fn g3_cases_does_not_judge_maps_and_only_reports_an_active_entry() {
    let mut f = HighlightFixture::new();
    f.input.actions.clear();
    f.input.sheets[2].chart.as_mut().unwrap().map =
        Some(serde_json::from_value(json!({"kind": "filled"})).unwrap());
    let case = f.case(highlight_scenario(&[], &[], vec![target_highlight()]));
    assert_highlight_not_evaluable(
        &case,
        "the app draws `Target` as a map, which shows no highlight",
    );
    let silent = f.case(highlight_scenario(&[], &[], vec![]));
    assert!(
        silent
            .highlights
            .unwrap()
            .charts
            .iter()
            .all(|h| h.worksheet != "Target")
    );
}

#[test]
fn g3_cases_reads_the_layer_report_for_kpi_and_value_cards() {
    let mut f = HighlightFixture::new();
    f.input.actions.clear();
    let layer = f.layers.get_mut("Target").unwrap();
    layer.layer = LibraryLayer::Composite;
    layer.composite = Some("KpiCard".into());
    let case = f.case(highlight_scenario(&[], &[], vec![target_highlight()]));
    assert_highlight_not_evaluable(
        &case,
        "the app draws `Target` as a KpiCard, which shows no highlight",
    );
    let layer = f.layers.get_mut("Target").unwrap();
    layer.composite = Some("ValueCard".into());
    layer.grammar = true;
    let case = f.case(highlight_scenario(&[], &[], vec![]));
    assert_eq!(expect_highlight(&case, "Target"), &G3HighlightExpect::None);
}

#[test]
fn g3_cases_names_a_drawn_sheet_missing_from_the_layer_report() {
    let mut f = HighlightFixture::new();
    f.layers.remove("Target");
    let error = f.cases(highlight_scenario(&[], &[], vec![])).unwrap_err();
    assert!(error.to_string().contains("drawn worksheet `Target`"));
}

fn omit_action(f: &mut HighlightFixture, source: usize, detail: &str) {
    f.input.sheets[source].omissions.push(Blocker {
        construct: Construct::Actions,
        detail: detail.into(),
    });
}

#[test]
fn g3_cases_lists_left_out_actions_on_clicked_sources_in_order() {
    let mut f = HighlightFixture::new();
    f.input.actions.clear();
    omit_action(
        &mut f,
        1,
        "the action `A` is left out (highlightAllFields): detail",
    );
    omit_action(
        &mut f,
        0,
        "the action `Z` is left out (activationHover): detail",
    );
    let case = f.case(highlight_scenario(
        &["Last", "First"],
        &["Last", "First"],
        vec![target_highlight()],
    ));
    assert_highlight_not_evaluable(
        &case,
        "the app leaves out the action `Z` (activationHover) on `First`; the app leaves out the action `A` (highlightAllFields) on `Last`",
    );
}

#[test]
fn g3_cases_counts_unexplained_highlights_before_mapping_and_ignores_other_notes() {
    let mut f = HighlightFixture::new();
    f.input.actions.clear();
    omit_action(
        &mut f,
        1,
        "the action `Unclicked` is left out (activationHover): detail",
    );
    omit_action(
        &mut f,
        0,
        "the action `Other` does not highlight `Target` (highlightTarget): detail",
    );
    let mut entry = target_highlight();
    entry.panes[0].table.columns[0].field_id = None;
    let mut table = entry.panes[0].table.clone();
    table.rows.push(vec![NativeValue::String("blue".into())]);
    entry.panes.push(HighlightPane { pane: 1, table });
    let case = f.case(highlight_scenario(&["First"], &["First"], vec![entry]));
    assert_eq!(
        expect_highlight(&case, "Target"),
        &G3HighlightExpect::Unexplained { tuples: 2 }
    );
}

#[test]
fn g3_cases_has_no_highlights_without_a_reading_or_a_matching_dashboard() {
    let mut f = HighlightFixture::new();
    let mut scenario = highlight_scenario(&[], &[], vec![target_highlight()]);
    scenario.state.active_sheet = "Different board".into();
    assert!(f.case(scenario.clone()).highlights.is_none());
    scenario.state.active_sheet = "Board".into();
    scenario.state.highlights = None;
    assert!(f.case(scenario).highlights.is_none());
}

#[test]
fn a_ruler_keeps_its_width_and_other_axis_lines_say_theirs_is_not_carried() {
    use rfm_ir::visual::LineFormat;

    let (mut prepared, capture) = prepare();
    let plan = prepared
        .visual
        .worksheets
        .iter_mut()
        .find(|w| w.name == "Sales by Region")
        .unwrap();
    let wide = Some(LineFormat::Drawn {
        color: Some("#595959".to_owned()),
        pattern: None,
        width: Some(2),
    });
    let lines = &mut plan
        .table
        .rows
        .slots
        .iter_mut()
        .chain(&mut plan.table.columns.slots)
        .find_map(|slot| slot.axes.first_mut())
        .expect("an axis")
        .lines;
    lines.ruler = wide.clone();
    lines.grid = wide.clone();
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == "Sales by Region")
        .unwrap();
    let axes = &sheet.chart.as_ref().expect("the sheet is drawn").axes;
    let axis = axes
        .iter()
        .find(|a| a.lines.ruler.is_some())
        .expect("the ruled axis");
    assert_eq!(axis.lines.ruler, wide);
    assert_eq!(
        axis.lines.grid,
        Some(LineFormat::Drawn {
            color: Some("#595959".to_owned()),
            pattern: None,
            width: None,
        })
    );
    let widths: Vec<_> = input
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("the width 2 px"))
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        widths,
        ["the width 2 px of a line of the axis of `Sales` is not carried: 1 px"]
    );
}

#[test]
fn a_chart_axis_drops_a_saved_map_view_but_keeps_an_authored_number_range() {
    use rfm_ir::SupportLevel;
    use rfm_ir::app::AxisBound;
    use rfm_ir::visual::AxisRange;

    for (role, min, max, dropped, visible) in [
        (Some("Latitude"), " 900000 ", "1100000", true, false),
        (Some("Longitude"), "-1100000", "-900000", true, false),
        (Some("Latitude"), "900000", "1100000", true, true),
        (Some("Latitude"), " 900000 ", "300", true, false),
        (Some("Latitude"), "900000", "", false, false),
        (Some("Latitude"), "40", "inf", false, false),
        (Some("Latitude"), "40", "60", false, false),
        (Some("Longitude"), "-120", "-75", false, false),
        (None, "1000", "2000", false, false),
        (Some("Longitude"), "180", "1000", true, false),
        (Some("Latitude"), "-600", "300", true, false),
        (Some("Latitude"), "-360", "360", false, false),
    ] {
        let (mut prepared, capture) = prepare();
        let sheet = prepared
            .visual
            .worksheets
            .iter_mut()
            .find(|w| w.name == "Sales by Region")
            .unwrap();
        let axis = sheet
            .table
            .rows
            .slots
            .iter_mut()
            .chain(&mut sheet.table.columns.slots)
            .find_map(|slot| slot.axes.first_mut())
            .unwrap();
        axis.visible = visible;
        axis.title.authored = Some("Coordinate".into());
        axis.range = if max.is_empty() {
            AxisRange::FixedMin {
                min: min.to_owned(),
            }
        } else {
            AxisRange::Fixed {
                min: min.to_owned(),
                max: max.to_owned(),
            }
        };
        let field = prepared
            .model
            .fields
            .iter_mut()
            .find(|field| field.id == axis.field.field)
            .unwrap();
        field.geographic_role = role.map(|role| format!("[Geographical].[{role}]"));

        let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
        let sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .unwrap();
        let axis = sheet
            .chart
            .as_ref()
            .unwrap()
            .axes
            .iter()
            .find(|a| a.title.as_deref() == Some("Coordinate"))
            .unwrap();
        let findings: Vec<_> = input
            .diagnostics
            .iter()
            .filter(|d| d.message.contains("the map view saved on the axis"))
            .collect();
        let case = format!("{role:?} [{min}, {max}], visible={visible}");
        assert_eq!(axis.hidden, !visible, "{case}");
        if max == "inf" {
            assert!(axis.max.is_none() && findings.is_empty(), "{case}");
            continue;
        }
        if dropped {
            assert_eq!(
                (&axis.min, &axis.max, axis.exclude_zero),
                (&None, &None, false),
                "{case}"
            );
            assert_eq!(findings.len(), 1, "{case}");
            assert_eq!(findings[0].code.as_str(), "ASM0110", "{case}");
            assert_eq!(
                findings[0].support,
                Some(SupportLevel::Approximate),
                "{case}"
            );
        } else {
            assert_eq!(
                axis.min,
                Some(AxisBound::Number(min.parse().unwrap())),
                "{case}"
            );
            assert_eq!(axis.max, max.parse().ok().map(AxisBound::Number), "{case}");
            assert!(findings.is_empty(), "{case}");
        }
    }
}

#[test]
fn a_wholly_clipped_item_counts_as_drawn_but_a_removed_item_does_not() {
    use rfm_ir::gates::GateOutcome;
    use rfm_validate::gates::g4::{DashboardRender, Render, g4a};

    let (prepared, capture) = prepare();
    let input = rfm_assemble::build(&prepared.inputs(Some(&capture)));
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
                json!({
                    "datum": { "region": region, "sales": sales, "__rfm_row": i },
                    "bounds": { "x": if i == 0 { -40 } else { 0 }, "y": i * 20, "width": 20, "height": 10 },
                    "hidden": null,
                })
            })
            .collect();
    let x = json!({ "channel": "x", "field": "sales", "kind": "continuous" });
    let y = json!({ "channel": "y", "field": "region", "kind": "discrete" });
    let mut render = Render {
        sheets: vec![SheetLayer {
            sheet: "Sales by Region".into(),
            component: String::new(),
            layer: LibraryLayer::Grammar,
            composite: None,
            grammar: false,
        }],
        dashboards: vec![DashboardRender {
            dashboard: "Overview".into(),
            dom_id: "overview".into(),
            settled: true,
            snapshot: json!({
                "charts": [{
                    "id": "sales-by-region",
                    "status": "rendered",
                    "zone": "sales-by-region",
                    "layers": [{ "name": "rfm_layer_0_2_marks", "markType": "rect", "items": items }],
                    "grammar": {
                        "rows": [{ "field": "region", "kind": "discrete", "role": "dimension" }],
                        "columns": [{ "field": "sales", "kind": "continuous", "role": "measure" }],
                        "layers": [{ "mark": "bar", "stack": "on", "encodings": [] }],
                        "panes": [{
                            "row": 0, "column": 0, "x": x, "y": y,
                            "marks": [{ "layer": 0, "mark": "bar", "secondary": false, "encodings": [x, y] }],
                        }],
                    },
                }],
            }),
            ..DashboardRender::default()
        }],
        ..Render::default()
    };
    let data = |render: &Render| {
        g4a(&input, Some(&capture), render)
            .worksheets
            .into_iter()
            .find(|s| s.worksheet == "Sales by Region")
            .unwrap()
            .data
            .into_iter()
            .next()
            .unwrap()
    };
    let clipped = data(&render);
    assert_eq!(
        (clipped.outcome, clipped.expected, clipped.rendered),
        (GateOutcome::Pass, 4, 4)
    );
    render.dashboards[0].snapshot["charts"][0]["layers"][0]["items"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let removed = data(&render);
    assert_eq!(
        (removed.outcome, removed.expected, removed.rendered),
        (GateOutcome::Fail, 4, 3)
    );
    assert_eq!(
        removed.missing,
        vec![vec![json!("Central"), json!(501_240.25)]]
    );
}
