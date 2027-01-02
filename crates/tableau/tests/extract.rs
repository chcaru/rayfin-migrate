//! Extraction of synthetic workbooks: the kitchen-sink fixture (every node type, fully consumed)
//! and small hand-written documents for malformed, edge and unresolved inputs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeSet;
use std::io::Cursor;

use rfm_ir::workbook::Workbook;
use rfm_tableau::extract::codes;
use rfm_tableau::{
    ExtractError, ExtractOptions, Extraction, Limits, RawWorkbook, extract, extract_with, read,
};
use rfm_testkit::{SYNTHETIC_SOURCE_BUILD, SYNTHETIC_VERSION, TwbxBuilder, workbook_xml};
use serde_json::{Value, json};

/// A synthetic workbook covering every node type the IR models. Hand-authored; every name and
/// value is invented.
const KITCHEN_SINK: &str = include_str!("fixtures/kitchen_sink.twb");

fn kitchen_sink() -> String {
    KITCHEN_SINK.replace("\r\n", "\n")
}

fn raw(xml: &str) -> RawWorkbook {
    read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap()
}

fn run(xml: &str) -> Extraction {
    extract(&raw(xml)).unwrap()
}

/// The kitchen sink with `old` replaced by `new` (which must be present).
fn mutated(old: &str, new: &str) -> Extraction {
    let xml = kitchen_sink();
    assert!(xml.contains(old), "fixture does not contain {old:?}");
    run(&xml.replacen(old, new, 1))
}

fn codes_of(extraction: &Extraction) -> Vec<&str> {
    extraction
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

fn assert_code(extraction: &Extraction, code: &str) {
    let found = codes_of(extraction);
    assert!(found.contains(&code), "expected {code}, got {found:?}");
}

fn workbook_json(extraction: &Extraction) -> Value {
    serde_json::to_value(&extraction.workbook).unwrap()
}

#[test]
fn relationship_settings_kept_verbatim() {
    let xml = kitchen_sink()
        .replacen("<relationship>", "<relationship other-setting='1'>", 1)
        .replacen(
            "<second-end-point object-id='People_2' />",
            "<second-end-point unique-key='true' object-id='People_2' made-up='1' />",
            1,
        )
        .replacen("</relationship>", "<extra-setting /></relationship>", 1);
    let workbook = workbook_json(&run(&xml));
    let relationship = at(&workbook, "/datasources/1/objectGraph/relationships/0");
    assert_eq!(
        relationship["settings"],
        json!([
            {"element": "relationship", "attribute": "other-setting", "value": "1"},
            {"element": "second-end-point", "attribute": "unique-key", "value": "true"},
            {"element": "second-end-point", "attribute": "made-up", "value": "1"},
            {"element": "extra-setting"}
        ])
    );
}

/// The value at a JSON pointer, with a useful message when it is missing.
fn at<'a>(value: &'a Value, pointer: &str) -> &'a Value {
    value
        .pointer(pointer)
        .unwrap_or_else(|| panic!("no value at {pointer}"))
}

/// Every `id` of an IR node (an object that has both `id` and `location`).
fn node_ids(value: &Value, ids: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let (Some(Value::String(id)), true) = (map.get("id"), map.contains_key("location")) {
                ids.push(id.clone());
            }
            map.values().for_each(|child| node_ids(child, ids));
        }
        Value::Array(items) => items.iter().for_each(|child| node_ids(child, ids)),
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------
// Kitchen sink
// ---------------------------------------------------------------------------------------------

#[test]
fn kitchen_sink_is_fully_consumed_without_diagnostics() {
    let extraction = run(&kitchen_sink());
    assert_eq!(codes_of(&extraction), Vec::<&str>::new());
    let coverage = &extraction.coverage;
    assert_eq!(coverage.elements.unhandled, 0);
    assert_eq!(coverage.attributes.unhandled, 0);
    assert!(coverage.unhandled_elements.is_empty());
    assert!(coverage.unhandled_attributes.is_empty());
    assert_eq!(
        coverage.elements.total,
        coverage.elements.consumed + coverage.elements.ignored
    );
}

#[test]
fn kitchen_sink_snapshot() {
    let extraction = run(&kitchen_sink());
    insta::assert_json_snapshot!("kitchen_sink_workbook", extraction.workbook);
    insta::assert_json_snapshot!("kitchen_sink_coverage", extraction.coverage);
}

#[test]
fn extraction_is_deterministic() {
    let xml = kitchen_sink();
    let first = run(&xml);
    let second = run(&xml);
    assert_eq!(first, second);
    assert_eq!(
        serde_json::to_string(&first.workbook).unwrap(),
        serde_json::to_string(&second.workbook).unwrap()
    );
}

#[test]
fn workbook_round_trips_through_json() {
    let extraction = run(&kitchen_sink());
    let value = workbook_json(&extraction);
    let back: Workbook = serde_json::from_value(value).unwrap();
    assert_eq!(back, extraction.workbook);
}

#[test]
fn node_ids_are_unique() {
    let value = workbook_json(&run(&kitchen_sink()));
    let mut ids = Vec::new();
    node_ids(&value, &mut ids);
    let unique: BTreeSet<&String> = ids.iter().collect();
    assert!(ids.len() > 50);
    assert_eq!(unique.len(), ids.len(), "duplicate node ids");
}

#[test]
fn workbook_header_and_source_identity() {
    let value = workbook_json(&run(&kitchen_sink()));
    assert_eq!(at(&value, "/version"), "18.1");
    assert_eq!(at(&value, "/sourceBuild"), SYNTHETIC_SOURCE_BUILD);
    assert_eq!(at(&value, "/locale"), "en_US");
    assert_eq!(at(&value, "/source/fileName"), "Book.twb");
    assert_eq!(at(&value, "/source/packaged"), false);
    // A plain .twb's content digest is its file digest.
    assert_eq!(
        at(&value, "/source/contentSha256"),
        at(&value, "/source/sha256")
    );
}

#[test]
fn style_palettes_and_preferences() {
    let value = workbook_json(&run(&kitchen_sink()));
    let palette = at(&value, "/style/colorPalettes/0");
    assert_eq!(palette["name"], "Sink Palette");
    assert_eq!(palette["colors"], json!(["#112233", "#445566"]));
    assert_eq!(at(&value, "/style/rules/0/element"), "worksheet");
    assert_eq!(at(&value, "/style/rules/0/formats/0/attr"), "font-family");
    assert_eq!(
        at(&value, "/style/preferences/0/key"),
        "ui.encoding.shelf.height"
    );
}

#[test]
fn datasource_connections_and_relations() {
    let value = workbook_json(&run(&kitchen_sink()));
    assert_eq!(at(&value, "/datasources/0/isParameters"), true);
    let datasource = at(&value, "/datasources/1");
    assert_eq!(datasource["name"], "federated.sink");
    assert_eq!(datasource["isParameters"], false);
    assert_eq!(datasource["aliasesEnabled"], true, "yes/no booleans");
    let connection = &datasource["connection"];
    assert_eq!(connection["class"], "federated");
    let named = &connection["namedConnections"][0];
    assert_eq!(named["name"], "sqlserver.one");
    assert_eq!(named["connection"]["server"], "db.example");
    assert_eq!(named["connection"]["dbname"], "Shop");
    assert!(
        !serde_json::to_string(named).unwrap().contains("username"),
        "credentials are never kept"
    );

    let join = &connection["relations"][0];
    assert_eq!(join["type"], "join");
    assert_eq!(join["join"], "left");
    assert_eq!(join["clauses"][0]["expression"]["op"], "=");
    assert_eq!(join["children"][0]["table"], "[dbo].[Orders]");
    let union = &join["children"][1];
    assert_eq!(union["type"], "union");
    assert_eq!(union["children"][1]["type"], "text");
    assert_eq!(union["children"][1]["sql"], "SELECT 1 AS x");

    let graph = &datasource["objectGraph"];
    assert_eq!(graph["objects"][1]["objectId"], "People_2");
    assert_eq!(graph["relationships"][0]["first"], "Orders_1");
    assert_eq!(graph["relationships"][0]["second"], "People_2");
}

#[test]
fn datasource_extract_and_filters() {
    let value = workbook_json(&run(&kitchen_sink()));
    let datasource = at(&value, "/datasources/1");
    let extract = &datasource["extract"];
    assert_eq!(extract["enabled"], true);
    assert_eq!(extract["connection"]["class"], "hyper");
    assert_eq!(extract["filters"][0]["class"], "quantitative");
    assert_eq!(extract["filters"][0]["min"], "0");
    assert_eq!(datasource["filters"][0]["class"], "categorical");
    // Data-source filter fields resolve against the owning data source.
    assert_eq!(datasource["filters"][0]["field"]["name"], "[Region]");
}

#[test]
fn datasource_columns_calculations_groups_bins_sets() {
    let value = workbook_json(&run(&kitchen_sink()));
    let datasource = at(&value, "/datasources/1");
    let columns = datasource["columns"].as_array().unwrap();
    let column = |name: &str| {
        columns
            .iter()
            .find(|column| column["name"] == name)
            .unwrap_or_else(|| panic!("no column {name}"))
    };
    let region = column("[Region]");
    assert_eq!(region["datatype"], "string");
    assert_eq!(region["role"], "dimension");
    assert_eq!(region["semanticRole"], "[State].[Name]");
    assert_eq!(region["aliases"][0]["value"], "East");
    assert_eq!(column("[Sales]")["aggregation"], "sum");
    assert_eq!(column("[Secret]")["hidden"], true);

    let calculation = &column("[Calculation_1]")["calculation"];
    assert_eq!(calculation["class"], "tableau");
    assert_eq!(
        calculation["formula"], "SUM([Sales]) / [Parameters].[Parameter 1]",
        "formulas are kept exactly as written"
    );
    let group = &column("[Region (group)]")["calculation"];
    assert_eq!(group["class"], "categoricalBin");
    assert_eq!(group["bins"][0]["members"], json!(["\"E\"", "\"W\""]));
    let bin = &column("[Sales (bin)]")["calculation"];
    assert_eq!(bin["class"], "bin");
    assert_eq!(bin["size"], "100");

    let groups = datasource["groups"].as_array().unwrap();
    assert_eq!(groups[0]["name"], "[Top Regions]");
    assert_eq!(groups[0]["kind"], "set");
    assert_eq!(groups[0]["filter"]["function"], "end");
    assert_eq!(groups[0]["filter"]["count"], "3");
    assert_eq!(groups[1]["kind"], "actionFilter");

    assert_eq!(datasource["drillPaths"][0]["name"], "Geo");
    assert_eq!(
        datasource["drillPaths"][0]["fields"],
        json!(["[Region]", "[Secret]"])
    );
    assert_eq!(datasource["folders"][0]["name"], "Measures");
    assert_eq!(datasource["folders"][0]["items"][0]["name"], "[Sales]");
}

#[test]
fn custom_date_bins_keep_their_truncation() {
    let bin = "<column datatype='date' name='[Order Date]' role='dimension' type='ordinal' />\n      \
        <column datatype='date' name='[Order Date (Weeks)]' role='dimension' type='ordinal' \
        user:agg-type='Week-Trunc' user:base-field='Order Date' user:ui-builder='date-bin-builder'>\n        \
        <calculation class='tableau' formula='DATE(DATETRUNC(&apos;week&apos;, [Order Date]))' />\n      \
        </column>\n      \
        <column datatype='date' name='[Not A Bin]' role='dimension' type='ordinal' user:agg-type='Week-Trunc' />";
    let extraction = mutated(
        "<column datatype='date' name='[Order Date]' role='dimension' type='ordinal' />",
        bin,
    );
    let value = workbook_json(&extraction);
    let columns = at(&value, "/datasources/1/columns").as_array().unwrap();
    let column = |name: &str| columns.iter().find(|c| c["name"] == name).unwrap();
    assert_eq!(column("[Order Date (Weeks)]")["dateBin"], "weekTrunc");
    assert_eq!(
        column("[Order Date (Weeks)]")["user"]["agg-type"],
        "Week-Trunc"
    );
    assert!(
        column("[Not A Bin]").get("dateBin").is_none(),
        "only the date-bin builder's columns are bins"
    );
    assert!(column("[Order Date]").get("dateBin").is_none());
}

#[test]
fn parameters_with_domains() {
    let value = workbook_json(&run(&kitchen_sink()));
    let parameters = at(&value, "/parameters").as_array().unwrap();
    assert_eq!(parameters.len(), 3);
    assert_eq!(parameters[0]["domainType"], "range");
    assert_eq!(
        parameters[0]["range"],
        json!({"min": "5", "max": "50", "granularity": "5"})
    );
    assert_eq!(parameters[1]["domainType"], "list");
    assert_eq!(parameters[1]["members"][1]["alias"], "Units sold");
    assert_eq!(parameters[2]["domainType"], "all");
    assert_eq!(parameters[2]["defaultFormat"], "p0%");
}

#[test]
fn worksheet_dependencies_and_column_instances() {
    let value = workbook_json(&run(&kitchen_sink()));
    let worksheet = at(&value, "/worksheets/0");
    assert_eq!(worksheet["name"], "Sales Map");
    assert_eq!(worksheet["uuid"], "{00000000-0000-0000-0000-000000000001}");
    let instances = worksheet["dependencies"][1]["columnInstances"]
        .as_array()
        .unwrap();
    let derivations: Vec<&Value> = instances.iter().map(|i| &i["derivation"]).collect();
    assert_eq!(
        derivations,
        [
            &json!("none"),
            &json!("sum"),
            &json!("monthTrunc"),
            &json!("user"),
            &json!("sum"),
            &json!("sum")
        ]
    );
    let percent = &instances[4]["tableCalcs"][0];
    assert_eq!(percent["calcType"], "pctTotal");
    assert_eq!(percent["orderingType"], "field");
    assert_eq!(percent["orderingField"]["name"], "[tmn:Order Date:ok]");
    assert_eq!(percent["addressing"][0]["name"], "[tmn:Order Date:ok]");
    let running = &instances[5]["tableCalcs"][0];
    assert_eq!(running["calcType"], "cumTotal");
    assert_eq!(running["orderingType"], "rows");
}

#[test]
fn shelves_parse_into_trees() {
    let value = workbook_json(&run(&kitchen_sink()));
    let rows = at(&value, "/worksheets/0/rows");
    assert_eq!(
        rows["text"],
        "([federated.sink].[none:Region:nk] / [federated.sink].[tmn:Order Date:ok])"
    );
    assert_eq!(rows["expr"]["kind"], "nest");
    assert_eq!(
        rows["expr"]["operands"][1]["field"]["name"],
        "[tmn:Order Date:ok]"
    );
    assert_eq!(at(&value, "/worksheets/0/cols/expr/kind"), "concat");
    assert_eq!(at(&value, "/worksheets/1/rows/expr/kind"), "field");
}

#[test]
fn panes_marks_encodings_and_analytics() {
    let value = workbook_json(&run(&kitchen_sink()));
    let panes = at(&value, "/worksheets/0/panes").as_array().unwrap();
    assert_eq!(panes[0]["mark"], "bar");
    let channels: Vec<&Value> = panes[0]["encodings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|encoding| &encoding["channel"])
        .collect();
    assert_eq!(
        channels,
        [
            &json!("color"),
            &json!("size"),
            &json!("text"),
            &json!("tooltip"),
            &json!("lod")
        ]
    );
    assert_eq!(
        panes[0]["encodings"][0]["field"]["name"],
        "[none:Region:nk]"
    );
    assert_eq!(
        panes[0]["tooltip"]["references"][0]["target"]["field"]["name"],
        "[sum:Sales:qk]"
    );

    assert_eq!(panes[1]["mark"], "line");
    assert_eq!(panes[1]["yAxis"]["name"], "[sum:Sales:qk]");
    let lines = panes[1]["referenceLines"].as_array().unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["formula"], "average");
    assert_eq!(lines[1]["value"], "500");
    assert!(panes[1]["trendLine"].is_object());
    assert!(panes[1]["dropLines"].is_array() || panes[1]["dropLines"].is_object());
    assert_eq!(
        panes[1]["label"]["references"][0]["target"]["kind"],
        "field"
    );
}

#[test]
fn worksheet_filters_sorts_and_annotations() {
    let value = workbook_json(&run(&kitchen_sink()));
    let filters = at(&value, "/worksheets/0/filters").as_array().unwrap();
    assert_eq!(filters[0]["class"], "categorical");
    assert_eq!(filters[0]["context"], true);
    assert_eq!(filters[0]["shownAsControl"], true);
    assert_eq!(filters[0]["fromAction"], false);
    assert_eq!(filters[1]["class"], "quantitative");
    assert_eq!(
        (filters[1]["min"].clone(), filters[1]["max"].clone()),
        (json!("10"), json!("1000"))
    );
    assert_eq!(filters[2]["class"], "relativeDate");
    assert_eq!(
        filters[2]["relativeDate"],
        json!({"periodType": "month", "firstPeriod": -2, "lastPeriod": 0, "includeFuture": true})
    );
    assert_eq!(filters[2]["includeNull"], false);
    let action_filter = at(&value, "/worksheets/1/filters/0");
    assert_eq!(action_filter["fromAction"], true);

    let sorts: Vec<&Value> = at(&value, "/worksheets/0/sorts")
        .as_array()
        .unwrap()
        .iter()
        .map(|sort| &sort["kind"]["kind"])
        .collect();
    assert_eq!(
        sorts,
        [&json!("computed"), &json!("manual"), &json!("shelf")]
    );
    assert_eq!(
        at(&value, "/worksheets/0/sorts/1/kind/members"),
        &json!(["\"B\"", "\"A\""])
    );

    let annotation = at(&value, "/worksheets/0/annotations/0");
    assert_eq!(annotation["class"], "mark");
    assert_eq!(at(&value, "/worksheets/0/forecast/model-type"), "auto");
    assert_eq!(at(&value, "/worksheets/0/title/runs/0/bold"), true);
    assert_eq!(
        at(
            &value,
            "/worksheets/0/title/references/0/target/field/datasource"
        ),
        "Parameters"
    );
}

/// The kitchen sink's first worksheet with its manual sort replaced by `sort`: the
/// extraction's diagnostics and the sort it reads in that place.
fn second_sort(sort: &str) -> (Vec<String>, Value) {
    let xml = kitchen_sink();
    let start = xml.find("<manual-sort").expect("the fixture's manual sort");
    let end = start + xml[start..].find("</manual-sort>").unwrap() + "</manual-sort>".len();
    let extraction = run(&format!("{}{sort}{}", &xml[..start], &xml[end..]));
    let codes = codes_of(&extraction)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let value = workbook_json(&extraction);
    (codes, at(&value, "/worksheets/0/sorts/1/kind").clone())
}

// Workbooks of version 10.5 and earlier write the sorts that later ones write as
// `manual-sort`, `alphabetic-sort` and `natural-sort` as `<sort class='…'>`. Read as no
// sort, the header was drawn in an order the workbook does not ask for.

#[test]
fn a_manual_sort_in_the_older_form_is_read_as_one() {
    let members = "<dictionary><bucket>&quot;B&quot;</bucket><bucket>%all%</bucket></dictionary>";
    let column = "column='[federated.sink].[tmn:Order Date:ok]' direction='ASC'";
    let (codes, older) = second_sort(&format!("<sort class='manual' {column}>{members}</sort>"));
    assert!(codes.is_empty(), "{codes:?}");
    assert_eq!(older["kind"], "manual");
    assert_eq!(older["members"], json!(["\"B\"", "%all%"]));
    let (_, newer) = second_sort(&format!("<manual-sort {column}>{members}</manual-sort>"));
    assert_eq!(older, newer);
}

#[test]
fn an_alphabetic_sort_in_the_older_form_is_read_as_one() {
    let column = "column='[federated.sink].[none:Region:nk]' direction='DESC'";
    let (codes, older) = second_sort(&format!("<sort class='alphabetic' {column} />"));
    assert!(codes.is_empty(), "{codes:?}");
    assert_eq!(older["kind"], "alphabetic");
    assert_eq!(older["direction"], "descending");
    let (_, newer) = second_sort(&format!("<alphabetic-sort {column} />"));
    assert_eq!(older, newer);
}

#[test]
fn a_sort_in_data_source_order_is_read_in_either_form() {
    let column = "column='[federated.sink].[none:Region:nk]' direction='DESC'";
    let (codes, newer) = second_sort(&format!("<natural-sort {column} />"));
    assert!(codes.is_empty(), "{codes:?}");
    assert_eq!(newer["kind"], "natural");
    assert_eq!(newer["field"]["name"], "[none:Region:nk]");
    assert_eq!(newer["direction"], "descending");
    let (codes, older) = second_sort(&format!("<sort class='natural' {column} />"));
    assert!(codes.is_empty(), "{codes:?}");
    assert_eq!(older, newer);
}

#[test]
fn a_sort_of_an_unknown_class_is_reported() {
    let (found, _) =
        second_sort("<sort class='wobbly' column='[federated.sink].[none:Region:nk]' />");
    assert!(
        found.iter().any(|c| c == codes::UNHANDLED_ELEMENT.as_str()),
        "{found:?}"
    );
}

#[test]
fn dashboards_zones_and_device_layouts() {
    let value = workbook_json(&run(&kitchen_sink()));
    let dashboard = at(&value, "/dashboards/0");
    assert_eq!(dashboard["sizing"]["mode"], "fixed");
    assert_eq!(dashboard["sizing"]["maxWidth"], 1000);
    let zones = dashboard["zones"].as_array().unwrap();
    assert_eq!(zones[0]["zoneType"], "layoutBasic");
    assert_eq!(zones[0]["floating"], false);
    let flow = &zones[0]["children"][0];
    assert_eq!(flow["direction"], "vertical");
    assert_eq!(flow["children"][0]["zoneType"], "text");
    assert_eq!(flow["children"][1]["worksheet"], "Sales Map");
    assert_eq!(flow["children"][1]["floating"], false);
    let floating: Vec<(&Value, &Value)> = zones[1..]
        .iter()
        .map(|zone| (&zone["zoneType"], &zone["floating"]))
        .collect();
    assert_eq!(
        floating,
        [
            (&json!("filter"), &json!(true)),
            (&json!("paramCtrl"), &json!(true)),
            (&json!("bitmap"), &json!(true)),
            (&json!("dashboardObject"), &json!(true)),
            (&json!("color"), &json!(true)),
        ]
    );
    assert_eq!(zones[1]["field"]["name"], "[none:Region:nk]");
    assert_eq!(zones[2]["field"]["datasource"], "Parameters");
    assert_eq!(zones[3]["param"], "Image/logo.png");
    assert_eq!(zones[4]["button"]["target"], "Detail");
    assert_eq!(zones[5]["hidden"], true);
    let layout = &dashboard["deviceLayouts"][0];
    assert_eq!(layout["name"], "Phone");
    assert_eq!(layout["autoGenerated"], true);
    assert_eq!(layout["zones"][0]["children"][0]["worksheet"], "Sales Map");
}

#[test]
fn a_color_legend_of_several_fields_names_the_first() {
    let extraction = mutated(
        "type-v2='color' name='Sales Map' param='[federated.sink].[none:Region:nk]'",
        "type-v2='color' name='Sales Map' param='[federated.sink].[none:Region:nk]&#10;[federated.sink].[tmn:Order Date:ok]'",
    );
    let value = workbook_json(&extraction);
    let zone = at(&value, "/dashboards/0/zones/5");
    assert_eq!(zone["zoneType"], "color");
    assert_eq!(zone["field"]["name"], "[none:Region:nk]");
    assert!(zone.get("param").is_none());
    assert!(!codes_of(&extraction).contains(&"TWB0302"));
}

#[test]
fn stories_and_story_points() {
    let value = workbook_json(&run(&kitchen_sink()));
    assert_eq!(at(&value, "/dashboards").as_array().unwrap().len(), 1);
    let story = at(&value, "/stories/0");
    assert_eq!(story["name"], "Story");
    let points = story["points"].as_array().unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0]["caption"], "First point");
    assert_eq!(points[0]["sheet"], "Overview");
    assert_eq!(points[1]["capturedDeltas"]["tag"], "capturedDeltas");
}

#[test]
fn actions_of_every_kind() {
    let value = workbook_json(&run(&kitchen_sink()));
    let actions = at(&value, "/actions").as_array().unwrap();
    let kinds: Vec<&Value> = actions
        .iter()
        .map(|action| &action["kind"]["kind"])
        .collect();
    assert_eq!(
        kinds,
        [
            &json!("filter"),
            &json!("highlight"),
            &json!("url"),
            &json!("parameter"),
            &json!("set"),
            &json!("navigation")
        ]
    );
    let filter = &actions[0];
    assert_eq!(filter["activation"], "select");
    assert_eq!(filter["autoClear"], true);
    assert_eq!(filter["source"]["worksheet"], "Sales Map");
    assert_eq!(filter["kind"]["target"], "Detail");
    assert_eq!(actions[1]["activation"], "hover");
    let url = &actions[2];
    assert_eq!(url["activation"], "menu");
    assert_eq!(url["source"]["datasource"], "federated.sink");
    assert_eq!(
        url["kind"]["link"]["expression"],
        "https://example.com/q=<Region>"
    );
    assert_eq!(url["kind"]["link"]["urlEscape"], true);
    let parameter = &actions[3];
    assert_eq!(parameter["source"]["excludeSheets"], json!(["Detail"]));
    assert_eq!(
        parameter["kind"]["targetParameter"]["name"],
        "[Parameter 2]"
    );
    assert_eq!(parameter["kind"]["sourceField"]["name"], "[none:Region:nk]");
    assert_eq!(actions[4]["kind"]["targetSet"]["name"], "[Top Regions]");
    assert_eq!(actions[4]["kind"]["behavior"], "assign");
    assert_eq!(actions[5]["kind"]["target"], "Detail");
}

#[test]
fn windows_and_cards() {
    let value = workbook_json(&run(&kitchen_sink()));
    let windows = at(&value, "/windows").as_array().unwrap();
    assert_eq!(windows.len(), 4);
    assert_eq!(windows[1]["hidden"], true);
    assert_eq!(windows[2]["maximized"], true);
    assert_eq!(windows[3]["tabColor"], "#17927d");
    let color = windows[0]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["cardType"] == "color")
        .unwrap();
    // A legend card's param can hold several newline-separated fields.
    assert_eq!(color["fields"].as_array().unwrap().len(), 2);
}

// ---------------------------------------------------------------------------------------------
// Diagnostics on mutated inputs
// ---------------------------------------------------------------------------------------------

#[test]
fn unknown_mark_class_is_kept_and_reported() {
    let extraction = mutated("<mark class='Bar' />", "<mark class='Hexbin' />");
    assert_code(&extraction, codes::UNKNOWN_VALUE.as_str());
    let value = workbook_json(&extraction);
    assert_eq!(
        at(&value, "/worksheets/0/panes/0/mark"),
        &json!({"unknown": "Hexbin"})
    );
}

#[test]
fn unhandled_element_is_counted_and_reported() {
    let extraction = mutated(
        "<rows>[federated",
        "<frobnicate><x /></frobnicate><rows>[federated",
    );
    assert_code(&extraction, codes::UNHANDLED_ELEMENT.as_str());
    let coverage = &extraction.coverage;
    assert_eq!(coverage.elements.unhandled, 2);
    let paths: Vec<&str> = coverage
        .unhandled_elements
        .iter()
        .map(|path| path.path.as_str())
        .collect();
    assert!(
        paths.contains(&"workbook/worksheets/worksheet/table/frobnicate"),
        "{paths:?}"
    );
}

#[test]
fn unhandled_attribute_is_counted_and_reported() {
    let extraction = mutated(
        "<mark class='Automatic' />",
        "<mark class='Automatic' wobble='1' />",
    );
    assert_code(&extraction, codes::UNHANDLED_ATTRIBUTE.as_str());
    assert_eq!(extraction.coverage.attributes.unhandled, 1);
    let attribute = &extraction.coverage.unhandled_attributes[0];
    assert_eq!(attribute.attribute, "wobble");
}

#[test]
fn a_box_plot_is_read_beside_the_formula_it_is_written_with() {
    let cases = [
        (
            "boxplot-mark-exclusion='false' boxplot-whisker-type='standard'",
            json!({"markExclusion": "false", "whiskerType": "standard"}),
        ),
        (
            "boxplot-mark-exclusion='true'",
            json!({"markExclusion": "true"}),
        ),
        (
            "boxplot-whisker-type='wobbly'",
            json!({"whiskerType": "wobbly"}),
        ),
        ("boxplot-whisker-type=''", json!({"whiskerType": ""})),
        (
            "boxplot-mark-exclusion='false'",
            json!({"markExclusion": "false"}),
        ),
    ];
    for (attributes, expected) in cases {
        let extraction = mutated(
            "<reference-line axis-column=",
            &format!("<reference-line {attributes} axis-column="),
        );
        assert!(codes_of(&extraction).is_empty(), "{attributes}");
        let value = workbook_json(&extraction);
        let lines = at(&value, "/worksheets/0/panes/1/referenceLines");
        assert_eq!(lines[0]["boxPlot"], expected, "{attributes}");
        assert_eq!(lines[0]["formula"], "average", "{attributes}");
        assert!(lines[1].get("boxPlot").is_none(), "{attributes}");
    }
}

#[test]
fn duplicate_sheet_names_are_reported() {
    let extraction = mutated("<worksheet name='Detail'>", "<worksheet name='Sales Map'>");
    assert_code(&extraction, codes::DUPLICATE_ID.as_str());
}

#[test]
fn unresolved_references_are_reported() {
    let cases = [
        (
            "<rows>[federated.sink].[none:Region:nk]</rows>",
            "<rows>[federated.sink].[none:Nowhere:nk]</rows>",
            codes::UNRESOLVED_FIELD,
        ),
        (
            "<zone h='28000' id='5' name='Detail'",
            "<zone h='28000' id='5' name='Ghost'",
            codes::UNRESOLVED_SHEET,
        ),
        (
            "<param name='target' value='Detail' />\n      </command>\n    </action>\n    <action caption='Highlight'",
            "<param name='target' value='Ghost' />\n      </command>\n    </action>\n    <action caption='Highlight'",
            codes::UNRESOLVED_SHEET,
        ),
        (
            "mode='slider' param='[Parameters].[Parameter 1]'",
            "mode='slider' param='[Parameters].[Parameter 9]'",
            codes::UNRESOLVED_PARAMETER,
        ),
        (
            "<source datasource='federated.sink' type='datasource' />",
            "<source datasource='nowhere' type='datasource' />",
            codes::UNRESOLVED_DATASOURCE,
        ),
        (
            "value='[federated.sink].[Top Regions]'",
            "value='[federated.sink].[No Such Set]'",
            codes::UNRESOLVED_GROUP,
        ),
        (
            "0000-0000-0000-0000000000a2}&quot;' button-type",
            "0000-0000-0000-0000000000f9}&quot;' button-type",
            codes::UNRESOLVED_WINDOW,
        ),
    ];
    for (old, new, code) in cases {
        let extraction = mutated(old, new);
        assert_code(&extraction, code.as_str());
    }
}

#[test]
fn shelf_syntax_errors_keep_the_text() {
    let extraction = mutated(
        "<rows>[federated.sink].[none:Region:nk]</rows>",
        "<rows>([federated.sink].[none:Region:nk] /</rows>",
    );
    assert_code(&extraction, codes::SHELF_SYNTAX.as_str());
    let value = workbook_json(&extraction);
    let rows = at(&value, "/worksheets/1/rows");
    assert_eq!(rows["text"], "([federated.sink].[none:Region:nk] /");
    assert!(rows.get("expr").is_none());
}

#[test]
fn images_resolve_against_packaged_assets() {
    let xml = kitchen_sink();
    let packaged = TwbxBuilder::new()
        .file("Book.twb", xml.clone())
        .file("Image/logo.png", vec![0_u8; 32])
        .build();
    let raw = read(Cursor::new(packaged), "Book.twbx", &Limits::default()).unwrap();
    let extraction = extract(&raw).unwrap();
    assert_eq!(codes_of(&extraction), Vec::<&str>::new());
    let value = workbook_json(&extraction);
    assert_eq!(at(&value, "/source/packaged"), true);
    let assets = at(&value, "/assets").as_array().unwrap();
    assert!(
        assets
            .iter()
            .any(|asset| asset["name"] == "Image/logo.png" && asset["size"] == 32),
        "{assets:?}"
    );

    let missing = TwbxBuilder::new().file("Book.twb", xml).build();
    let raw = read(Cursor::new(missing), "Book.twbx", &Limits::default()).unwrap();
    assert_code(&extract(&raw).unwrap(), codes::UNRESOLVED_ASSET.as_str());
}

// ---------------------------------------------------------------------------------------------
// Malformed and edge inputs
// ---------------------------------------------------------------------------------------------

#[test]
fn minimal_workbook_extracts() {
    let extraction = run(&workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD));
    assert_eq!(codes_of(&extraction), Vec::<&str>::new());
    let workbook = &extraction.workbook;
    assert_eq!(workbook.version.as_deref(), Some(SYNTHETIC_VERSION));
    assert!(workbook.worksheets.is_empty());
    assert!(workbook.dashboards.is_empty());
    assert_eq!(extraction.coverage.elements.unhandled, 0);
}

#[test]
fn bare_workbook_extracts() {
    let extraction = run("<workbook/>");
    assert!(extraction.workbook.version.is_none());
    assert!(extraction.workbook.datasources.is_empty());
}

#[test]
fn malformed_xml_is_an_error() {
    let error = extract(&raw("<workbook><worksheets></workbook>")).unwrap_err();
    assert!(
        matches!(error, ExtractError::MalformedXml { .. }),
        "{error:?}"
    );
    assert_eq!(error.code(), codes::MALFORMED_XML);
}

#[test]
fn document_type_declarations_are_rejected() {
    let xml = "<!DOCTYPE workbook [<!ENTITY a 'aaaa'>]><workbook version='&a;'/>";
    let error = extract(&raw(xml)).unwrap_err();
    assert_eq!(error.code(), codes::MALFORMED_XML);
}

#[test]
fn other_root_is_an_error() {
    let error = extract(&raw("<datasource name='x'/>")).unwrap_err();
    assert_eq!(
        error,
        ExtractError::NotAWorkbook {
            root: "datasource".to_owned()
        }
    );
    assert_eq!(error.code(), codes::NOT_A_WORKBOOK);
}

#[test]
fn node_limit_is_an_error() {
    let options = ExtractOptions {
        max_nodes: 50,
        ..ExtractOptions::default()
    };
    let error = extract_with(&raw(&kitchen_sink()), &options).unwrap_err();
    assert_eq!(error, ExtractError::TooManyNodes { limit: 50 });
    assert_eq!(error.code(), codes::LIMIT_EXCEEDED);
}

#[test]
fn deep_nesting_is_cut_off_and_reported() {
    let depth = 200;
    let mut zones = String::new();
    for id in 0..depth {
        zones.push_str(&format!("<zone id='{id}' type-v2='layout-basic'>"));
    }
    zones.push_str(&"</zone>".repeat(depth));
    let xml = format!(
        "<workbook version='18.1'><dashboards><dashboard name='D'><zones>{zones}</zones>\
         </dashboard></dashboards></workbook>"
    );
    let extraction = run(&xml);
    assert_code(&extraction, codes::TOO_DEEP.as_str());
    assert_eq!(extraction.workbook.dashboards.len(), 1);
}

#[test]
fn every_code_is_documented_once() {
    let mut seen = BTreeSet::new();
    for info in codes::CODES {
        assert!(
            info.code.as_str().starts_with("TWB"),
            "{}",
            info.code.as_str()
        );
        assert!(
            seen.insert(info.code.as_str()),
            "{} twice",
            info.code.as_str()
        );
    }
    for code in [
        codes::MALFORMED_XML,
        codes::TOO_DEEP,
        codes::UNHANDLED_ELEMENT,
        codes::UNRESOLVED_WINDOW,
    ] {
        assert!(seen.contains(code.as_str()));
    }
}
