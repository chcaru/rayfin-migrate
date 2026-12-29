use super::*;
use serde_json::{Value, json};

fn project(name: &str) -> Production {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    open(&path, Entry::Project).unwrap()
}

fn sheet<'a>(app: &'a AppInput, name: &str) -> &'a SheetModule {
    app.sheets
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no drawn sheet: {name}"))
}

fn query<'a>(app: &'a AppInput, name: &str) -> &'a str {
    app.query(&sheet(app, name).query)
        .unwrap()
        .dax
        .as_deref()
        .unwrap()
}

fn zone<'a>(record: &'a Value, visual: &str) -> &'a Value {
    record["pages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["zones"].as_array().unwrap())
        .find(|z| z["visual"] == visual)
        .unwrap_or_else(|| panic!("no zone: {visual}"))
}

fn with_card_element_format(code: Value) -> Production {
    use rfm_testkit::powerbi::{base_card_model, card, put_visual};

    let tree = base_card_model();
    let mut visual = card();
    visual["visual"]["objects"]["general"] = json!([{"properties": {"formatString": code}}]);
    put_visual(&tree, "first", "card-folder", &visual);
    open(tree.root(), Entry::Project).unwrap()
}

#[test]
fn card_element_format_is_named_not_applied() {
    use rfm_testkit::powerbi::literal;

    let output = with_card_element_format(literal("'#,0'"));
    let drawn = sheet(&output.app_input, "card");
    assert!(
        drawn
            .omissions
            .iter()
            .any(|o| o.detail.starts_with("numberFormat:"))
    );
    assert!(
        output.app_input.query(&drawn.query).unwrap().fields[0]
            .tableau_format
            .is_none()
    );
}

#[test]
fn general_format_over_a_scaled_measure_refuses_the_visual() {
    let output = project("p4a_formats");
    let record = serde_json::to_value(output.record).unwrap();
    assert_eq!(
        zone(&record, "element-card")["content"]["reason"],
        "formatNotApplied"
    );
}

#[test]
fn chart_labels_with_a_scaled_format_are_named_not_applied() {
    let output = project("p4a_formats");
    let drawn = sheet(&output.app_input, "element-chart");
    assert!(
        drawn
            .omissions
            .iter()
            .any(|o| o.detail.starts_with("numberFormat:"))
    );
    let value = output
        .app_input
        .query(&drawn.query)
        .unwrap()
        .fields
        .iter()
        .find(|f| f.key == "value0")
        .unwrap();
    assert_eq!(value.tableau_format.as_deref(), Some("0.0%;-0.0%;0.0%"));
}

#[test]
fn unreadable_chart_label_code_is_named_without_refusing_the_chart() {
    use rfm_testkit::powerbi::{base_card_model, card, column, literal, put_visual};

    let tree = base_card_model();
    let mut chart = card();
    chart["name"] = json!("chart");
    chart["visual"]["visualType"] = json!("clusteredColumnChart");
    let query = &mut chart["visual"]["query"]["queryState"];
    let y = query["Values"].take();
    *query = json!({
        "Y": y,
        "Category": {"projections": [{"field": column("Quantity"), "queryRef": "quantity"}]}
    });
    chart["visual"]["objects"]["labels"] =
        json!([{"properties": {"valueCustomFormatString": literal("'0\"%'" )}}]);
    put_visual(&tree, "first", "card-folder", &chart);
    let output = open(tree.root(), Entry::Project).unwrap();
    let drawn = sheet(&output.app_input, "chart");
    assert!(
        drawn
            .omissions
            .iter()
            .any(|o| o.detail.starts_with("numberFormat:"))
    );
}

#[test]
fn scaled_and_unreadable_general_formats_refuse_the_visual() {
    use rfm_testkit::powerbi::literal;

    for code in [
        literal("'0.00%'"),
        literal("'0‰'"),
        literal("'#,0,'"),
        literal("'0\"%'"),
        json!(42),
    ] {
        let label = code.to_string();
        let output = with_card_element_format(code);
        assert!(output.app_input.sheets.is_empty(), "{label}");
        let record = serde_json::to_value(output.record).unwrap();
        assert_eq!(
            zone(&record, "card")["content"]["reason"],
            "formatNotApplied"
        );
    }
}

#[test]
fn measure_writes_precision_separately_from_its_format() {
    use rfm_testkit::powerbi::{MODEL_SALES, base_card_model};

    for (declared, expected) in [("", "whole"), ("\t\tdataType: double\n", "double")] {
        let tree = base_card_model();
        let model = format!(
            "table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\tmeasure Total = SUM(Sales[Quantity])\n{declared}\t\tformatString: #,0.00\n"
        );
        tree.bytes(MODEL_SALES, model.as_bytes());
        let output = open(tree.root(), Entry::Project).unwrap();
        let drawn = sheet(&output.app_input, "card");
        let json =
            serde_json::to_value(&output.app_input.query(&drawn.query).unwrap().fields[0]).unwrap();
        assert_eq!(
            (
                json["tableauFormat"].as_str(),
                json["tableauFormatPrecision"].as_str()
            ),
            (Some("#,0.00"), Some(expected))
        );
    }
}

#[test]
fn a_ready_measure_with_dynamic_format_is_not_drawn() {
    use rfm_testkit::powerbi::{MODEL_SALES, base_card_model};

    let tree = base_card_model();
    let before = open(tree.root(), Entry::Project).unwrap();
    assert_eq!(before.app_input.sheets.len(), 1);
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\tmeasure Total = SUM(Sales[Quantity])\n\t\tformatStringDefinition = \"0.0%\"\n",
    );
    let inventory = crate::open_inventory(tree.root(), Entry::Project).unwrap();
    let measure = &inventory.model.as_ref().unwrap().tables[0].measures[0];
    assert!(measure.status.read && measure.has_dynamic_format);
    let visual = &inventory.pages[0].visuals[0];
    let query = visual.query.as_ref().unwrap();
    assert!(query.binding.as_ref().unwrap().ready);
    let output = open(tree.root(), Entry::Project).unwrap();
    assert!(output.app_input.sheets.is_empty());
    assert_eq!(
        serde_json::to_value(&output.record.pages[0].zones[0].content).unwrap(),
        json!({"kind": "placeholder", "reason": "formatNotApplied", "detail": "'Sales'[Total]"})
    );
}

#[test]
fn each_fixture_page_has_one_descriptor_and_no_passing_outcome() {
    for name in [
        "p4a_page",
        "p4a_refusals",
        "p4a_pages",
        "p4a_formats",
        "p4a_axes",
    ] {
        let output = project(name);
        assert_eq!(output.app_input.dashboards.len(), output.record.pages.len());
        for (page, recorded) in output.app_input.dashboards.iter().zip(&output.record.pages) {
            assert!(page.plan.is_none());
            assert_eq!(page.page_spec().unwrap().kind, PageKind::Dashboard);
            assert_eq!(recorded.outcome, Outcome::ProducedNotCompared);
        }
        assert!(
            output
                .app_input
                .sheets
                .iter()
                .all(|s| s.plan.is_none() && s.chart.is_some())
        );
        assert!(
            output
                .app_input
                .queries
                .iter()
                .all(|q| q.module.is_none() && q.dax.is_some())
        );
    }

    let output = project("p4a_pages");
    let record = serde_json::to_value(output.record).unwrap();
    assert_eq!(record["openingPage"], "shelf");
    assert_eq!(record["openingFallback"], true);
    assert_eq!(record["pages"][1]["zones"], json!([]));
    assert_eq!(
        record["pages"][0]["hiddenVisuals"],
        json!(["concealed-card", "concealed-bundle"])
    );
    let left = &zone(&record, "west-tile")["rect"];
    let right = &zone(&record, "east-tile")["rect"];
    assert_eq!(
        left["x"].as_i64().unwrap() + left["width"].as_i64().unwrap(),
        right["x"]
    );
    assert_eq!(record["pages"][0]["zones"].as_array().unwrap().len(), 5);
    assert_eq!(zone(&record, "bundle")["content"]["reason"], "visualGroup");
}

#[test]
fn pin_stamp_count() {
    let app = project("p4a_page").app_input;
    assert!(query(&app, "stamp-count").contains("COUNTA('Stilton''s Porcelain'[Stamp Code])"));
}

#[test]
fn pin_stamp_distinct_count() {
    let app = project("p4a_page").app_input;
    assert!(
        query(&app, "stamp-distinct-count")
            .contains("DISTINCTCOUNT('Stilton''s Porcelain'[Stamp Code])")
    );
}

#[test]
fn an_unread_visual_has_a_diagnostic_for_its_missing_rectangle() {
    let app = project("p4a_pages").app_input;
    assert!(app.diagnostics.iter().any(|d| {
        d.code == VISUAL_RECTANGLE_MISSING
            && d.location
                .as_ref()
                .and_then(|at| at.document.as_ref())
                .is_some_and(|doc| doc.as_str().ends_with("/future-jar/visual.json"))
    }));
}

#[test]
fn a_card_keeps_one_row_and_grouped_shapes_use_the_saved_sort() {
    let app = project("p4a_page").app_input;
    assert_eq!(
        query(&app, "named-card"),
        concat!(
            "DEFINE\n",
            "VAR __rfm0ZFilter0 = FILTER(ALL('Stilton''s Porcelain'[Shape Band]), ('Stilton''s Porcelain'[Shape Band] IN { \"Chalk\", \"Dusk\", \"Flax\" }))\n",
            "EVALUATE\nCALCULATETABLE(ROW(\"value0\", 'Stilton''s Porcelain'[Satin Parcels]), __rfm0ZFilter0)\n"
        )
    );
    assert!(query(&app, "blank-card").contains("CALCULATETABLE(ROW("));
    assert!(query(&app, "maximum-card-drill-setting").contains("MAX('Stilton''s Porcelain'["));
    assert!(query(&app, "sum-columns").contains("SUM('Stilton''s Porcelain'["));
    assert!(query(&app, "minimum-columns").contains("MIN('Stilton''s Porcelain'[Score]]Units])"));
    let bar = query(&app, "average-bars");
    assert!(bar.contains("AVERAGE('Stilton''s Porcelain'["));
    assert!(bar.ends_with("ORDER BY [value0] DESC, [group0] ASC\n"));
    let line = query(&app, "line-series-sort-column");
    assert!(line.ends_with("ORDER BY [sort0] ASC, [group0] ASC, [group1] ASC\n"));
    let sheet = app
        .sheets
        .iter()
        .find(|sheet| sheet.name == "line-series-sort-column")
        .unwrap();
    assert_eq!(
        sheet.omissions.last().unwrap().detail,
        "legend: series labels not produced"
    );
}

#[test]
fn filters_use_one_strict_condition_per_column_in_scope_order() {
    let output = project("p4a_page");
    let record = serde_json::to_value(output.record).unwrap();
    let conditions = zone(&record, "same-column-scopes")["content"]["filters"]
        .as_array()
        .unwrap();
    assert_eq!(conditions.len(), 1);
    let scopes: Vec<_> = conditions[0]["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["from"].as_str().unwrap())
        .collect();
    assert_eq!(
        scopes,
        [
            "report",
            "page",
            "visual",
            "slicer:hidden-band-selector",
            "slicer:visible-band-selector"
        ]
    );
    let q = query(&output.app_input, "same-column-scopes");
    assert_eq!(q.matches("FILTER(ALL(").count(), 1);
    assert!(q.contains("NOT(") && q.contains(" && ") && q.contains(" || "));
    assert!(q.contains("[Shape Band] == \"Chalk\""));
    for (name, literal) in [
        ("integer-condition", "== 7"),
        ("decimal-condition", "== 2.75"),
        ("boolean-condition", "== TRUE()"),
        ("date-condition", "== dt\"2042-06-15T00:00:00\""),
        ("null-membership", "BLANK()"),
    ] {
        assert!(query(&output.app_input, name).contains(literal), "{name}");
    }
    assert_eq!(
        zone(&record, "reverse-peer-card")["content"]["kind"],
        "drawn"
    );
    assert_eq!(
        zone(&record, "conditional-background")["content"]["omissions"],
        json!(["filterPane", "conditionalFormatting", "displayUnits"])
    );
    assert_eq!(
        zone(&record, "analytics-reference-line")["content"]["omissions"],
        json!(["filterPane", "analyticsLine"])
    );
}

#[test]
fn refused_constructs_become_named_placeholders_not_partial_queries() {
    let output = project("p4a_refusals");
    let record = serde_json::to_value(output.record).unwrap();
    for (visual, reason) in [
        ("unmapped-gauge", "typeNotMapped"),
        ("invalid-card-member", "visualRefused"),
        ("unbound-column-card", "queryBlocked"),
        ("fieldless-card", "noQuery"),
        ("inactive-projection", "drillState"),
        ("multiple-projections-with-flag", "drillState"),
        ("hierarchy-category", "hierarchyLevel"),
        ("calculation-group-category", "calculationGroup"),
        ("field-parameter-category", "visualRefused"),
        ("native-visual-calculation", "visualRefused"),
        ("report-local-measure", "reportMeasure"),
        ("small-multiples", "smallMultiples"),
        ("secondary-axis", "secondaryAxis"),
        ("show-items-with-no-data", "itemsWithNoData"),
        ("median-aggregation", "aggregation"),
        ("text-measure-card", "valueType"),
        ("nonnumeric-minimum-card", "valueType"),
        ("keep-unique-rows", "keepUniqueRows"),
        ("column-series", "series"),
        ("two-card-values", "severalValues"),
        ("groups-across-tables-without-value", "noValue"),
        ("sort-unprojected-field", "orderField"),
        ("filter-on-measure", "filterOnMeasure"),
        ("filter-top-n", "filterForm"),
        ("filter-cross-column-predicate", "filterForm"),
        ("equal-zero", "filterLiteral"),
        ("equal-empty-text", "filterLiteral"),
        ("equal-false", "filterLiteral"),
        ("equal-zero-date", "filterLiteral"),
        ("copper-selector-card", "slicerSelection"),
        ("disabled-interaction-card", "slicerSelection"),
        ("tooltips-role", "member"),
        ("zoom-member", "member"),
    ] {
        assert_eq!(
            zone(&record, visual)["content"]["reason"],
            reason,
            "{visual}"
        );
        assert!(
            !output
                .app_input
                .sheets
                .iter()
                .any(|sheet| sheet.name == visual),
            "{visual}"
        );
    }
}

fn render_bar(kind: &str, edit: impl FnOnce(&mut Value)) -> Production {
    render_bar_with_filter(kind, None, edit)
}

fn render_bar_with_filter(
    kind: &str,
    filter: Option<&Value>,
    edit: impl FnOnce(&mut Value),
) -> Production {
    use rfm_testkit::powerbi::{MODEL_SALES, base_card_model, card, column, put_visual};

    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\t\tsortByColumn: Unique\n\tcolumn Batch\n\t\tdataType: string\n\tcolumn Unique\n\t\tdataType: int64\n\t\tkeepUniqueRows\n\tcolumn Choice\n\t\tdataType: string\n\t\textendedProperty ParameterMetadata = {\"version\":3,\"kind\":2}\n\tmeasure Total = SUM(Sales[Quantity])\n\tmeasure Peak = MAX(Sales[Quantity])\n",
    );
    tree.bytes(
        "Example.SemanticModel/definition/tables/Cycle.tmdl",
        b"table Cycle\n\tcalculationGroup\n\t\tcalculationItem Plain = SELECTEDMEASURE()\n\tcolumn Name\n\t\tdataType: string\n",
    );
    let mut visual = card();
    visual["name"] = json!("bar");
    if let Some(filter) = filter {
        visual["filterConfig"] = json!({"filters": [filter]});
    }
    let body = &mut visual["visual"];
    body["visualType"] = json!(kind);
    let wells = &mut body["query"]["queryState"];
    let value = wells["Values"].take();
    *wells = json!({
        "Category": {"projections": [{"field": column("Quantity"), "queryRef": "quantity"}]},
        "Y": value
    });
    edit(body);
    put_visual(&tree, "first", "card-folder", &visual);
    open(tree.root(), Entry::Project).unwrap()
}

fn bar_record(output: &Production) -> Value {
    zone(&serde_json::to_value(&output.record).unwrap(), "bar").clone()
}

fn render_tile_candidate(
    kind: &str,
    filter: Option<&Value>,
    edit: impl FnOnce(&mut Value, &str, &str),
) -> Production {
    use rfm_testkit::powerbi::{MODEL_SALES, base_card_model, card, column, put_visual};

    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\t\tsortByColumn: Rank\n\tcolumn Rank\n\t\tdataType: int64\n\tcolumn Batch\n\t\tdataType: string\n\tcolumn Collected\n\t\tdataType: dateTime\n\tcolumn Choice\n\t\tdataType: string\n\t\textendedProperty ParameterMetadata = {\"version\":3,\"kind\":2}\n\thierarchy Calendar\n\t\tlevel Collection\n\t\t\tcolumn: Collected\n\tmeasure Total = SUM(Sales[Quantity])\n\tmeasure Peak = MAX(Sales[Quantity])\n",
    );
    let mut visual = card();
    visual["name"] = json!("tiles");
    if let Some(filter) = filter {
        visual["filterConfig"] = json!({"filters": [filter]});
    }
    let body = &mut visual["visual"];
    body["visualType"] = json!(kind);
    let (group, value) = if kind == "clusteredBarChart" {
        ("Category", "Y")
    } else {
        ("Group", "Values")
    };
    let wells = &mut body["query"]["queryState"];
    let mut original_value = wells["Values"].take();
    original_value["projections"][0]
        .as_object_mut()
        .unwrap()
        .remove("active");
    *wells = json!({});
    wells[group] = json!({"projections": [{"field": column("Quantity"), "queryRef": "quantity"}]});
    wells[value] = original_value;
    edit(body, group, value);
    put_visual(&tree, "first", "card-folder", &visual);
    open(tree.root(), Entry::Project).unwrap()
}

#[test]
fn a_treemap_uses_its_twin_bars_query_and_names_the_tile_omission() {
    use rfm_testkit::powerbi::{column, saved_filter};

    let mut filter = saved_filter();
    filter["field"] = column("Batch");
    let predicate = &mut filter["filter"]["Where"][0]["Condition"]["In"];
    predicate["Expressions"][0]["Column"]["Property"] = json!("Batch");
    predicate["Values"] = json!([[{"Literal":{"Value":"'One'"}}]]);
    for aggregate in [false, true] {
        let prepare = |body: &mut Value, group: &str, value: &str| {
            let wells = &mut body["query"]["queryState"];
            wells[group]["projections"][0]["format"] = json!("0.0");
            let projection = &mut wells[value]["projections"][0];
            projection["format"] = json!("#,##0.00");
            if aggregate {
                projection["field"] =
                    json!({"Aggregation": {"Expression": column("Quantity"), "Function": 0}});
            }
        };
        let filter = aggregate.then_some(&filter);
        let bar = render_tile_candidate("clusteredBarChart", filter, prepare);
        let tiles = render_tile_candidate("treemap", filter, prepare);
        assert_eq!(
            serde_json::to_value(&tiles.app_input.queries).unwrap(),
            serde_json::to_value(&bar.app_input.queries).unwrap(),
            "query, columns or formats differ from the twin bar"
        );
        let bar_binding = bar.bindings.iter().next().unwrap();
        let tile_binding = tiles.bindings.iter().next().unwrap();
        assert_eq!(
            serde_json::to_value(&tile_binding.columns).unwrap(),
            serde_json::to_value(&bar_binding.columns).unwrap()
        );
        let sheet = sheet(&tiles.app_input, "tiles");
        let chart = sheet.chart.as_ref().unwrap();
        assert!(chart.rows.is_empty() && chart.columns.is_empty());
        let [layer] = chart.layers.as_slice() else {
            panic!("expected one tile layer, got {:?}", chart.layers);
        };
        let group = json!({"field": "group0", "continuous": false});
        let value = json!({"field": "value0", "continuous": true});
        assert_eq!(
            serde_json::to_value(layer).unwrap(),
            json!({"planLayer": 0, "mark": "tile", "size": value, "label": [group],
                "labelColor": "#ffffff", "tooltip": [group, value], "border": "#ffffff"})
        );
        let record = serde_json::to_value(&tiles.record).unwrap();
        let content = &zone(&record, "tiles")["content"];
        assert_eq!(content["chart"], "treemap");
        assert_eq!(content["omissions"], json!(["filterPane", "tileLayout"]));
        assert!(
            sheet.omissions.iter().any(|omission| {
                omission.detail
                    == "tileLayout: tiles placed by size; no tile for a value of zero or below"
            }),
            "wrong tileLayout text: {:?}",
            sheet.omissions
        );
    }
}

#[test]
fn a_treemap_keeps_a_saved_sort_and_names_a_label_format() {
    let prepare = |body: &mut Value, _: &str, value: &str| {
        let field = body["query"]["queryState"][value]["projections"][0]["field"].clone();
        body["query"]["sortDefinition"] =
            json!({"sort": [{"field": field, "direction": "Descending"}]});
        body["objects"] = json!({"labels": [{"properties": {"valueCustomFormatString": "0.0"}}]});
    };
    let bar = render_tile_candidate("clusteredBarChart", None, prepare);
    let tiles = render_tile_candidate("treemap", None, prepare);
    assert_eq!(
        serde_json::to_value(&tiles.app_input.queries).unwrap(),
        serde_json::to_value(&bar.app_input.queries).unwrap()
    );
    let record = serde_json::to_value(&tiles.record).unwrap();
    let content = &zone(&record, "tiles")["content"];
    assert_eq!(content["order"][0]["source"], "saved");
    assert_eq!(content["order"][0]["direction"], "descending");
    assert_eq!(
        content["omissions"],
        json!(["filterPane", "tileLayout", "numberFormat"])
    );
}

#[test]
fn a_treemap_outside_the_closed_rule_is_refused_at_its_member() {
    use rfm_testkit::powerbi::column;

    let mut failures = Vec::new();
    for (case, reason, detail) in [
        ("funnel", "typeNotMapped", Some("funnel")),
        ("donutChart", "typeNotMapped", Some("donutChart")),
        ("Details", "member", Some("query.queryState.Details")),
        ("Tooltips", "member", Some("query.queryState.Tooltips")),
        ("second group with a flag", "drillState", Some("Group")),
        (
            "second group without flags",
            "member",
            Some("query.queryState"),
        ),
        ("second group not shown", "drillState", Some("Group")),
        (
            "both fields in the group",
            "member",
            Some("query.queryState"),
        ),
        ("no group", "member", Some("query.queryState.Group")),
        ("two values", "severalValues", Some("2")),
        ("no value", "noValue", None),
        ("hierarchy", "hierarchyLevel", Some("Group")),
        ("field parameter", "fieldParameter", Some("'Sales'[Choice]")),
        (
            "hidden group",
            "member",
            Some("query.queryState.Group.projections.hidden"),
        ),
        (
            "hidden value",
            "member",
            Some("query.queryState.Values.projections.hidden"),
        ),
        ("plain value column", "noValue", None),
        ("swapped fields", "member", Some("query.queryState")),
        ("unknown object", "member", Some("objects.invented")),
        ("unknown format member", "member", Some("objects.general")),
    ] {
        let kind = if matches!(case, "funnel" | "donutChart") {
            case
        } else {
            "treemap"
        };
        let output = render_tile_candidate(kind, None, |body, group, value| {
            let wells = &mut body["query"]["queryState"];
            let second = json!({"field": column("Batch"), "queryRef": "batch"});
            match case {
                "Details" | "Tooltips" => wells[case] = json!({"projections": [second]}),
                "second group with a flag" | "second group without flags" => {
                    let groups = wells[group]["projections"].as_array_mut().unwrap();
                    if case == "second group with a flag" {
                        groups[0]["active"] = json!(true);
                    }
                    groups.push(second);
                }
                "second group not shown" => {
                    let mut second = second;
                    second["active"] = json!(false);
                    let groups = wells[group]["projections"].as_array_mut().unwrap();
                    groups[0]["active"] = json!(true);
                    groups.push(second);
                }
                "both fields in the group" => {
                    let saved_value = wells.as_object_mut().unwrap().remove(value).unwrap();
                    let groups = wells[group]["projections"].as_array_mut().unwrap();
                    groups.push(saved_value["projections"][0].clone());
                }
                "no group" | "no value" => {
                    wells.as_object_mut().unwrap().remove(
                        if case == "no group" { group } else { value },
                    );
                }
                "two values" => wells[value]["projections"].as_array_mut().unwrap().push(json!({
                    "field": {"Measure": {"Expression": {"SourceRef": {"Entity": "Sales"}}, "Property": "Peak"}},
                    "queryRef": "peak"
                })),
                "hierarchy" => {
                    wells[group]["projections"][0]["field"] = json!({"HierarchyLevel":{
                        "Expression":{"Hierarchy":{"Expression":{"SourceRef":{"Entity":"Sales"}},"Hierarchy":"Calendar"}},
                        "Level":"Collection"
                    }});
                }
                "field parameter" => wells[group]["projections"][0]["field"] = column("Choice"),
                "hidden group" => wells[group]["projections"][0]["hidden"] = json!(true),
                "hidden value" => wells[value]["projections"][0]["hidden"] = json!(true),
                "plain value column" => wells[value]["projections"][0]["field"] = column("Batch"),
                "swapped fields" => {
                    let saved_group = wells[group].take();
                    wells[group] = wells[value].take();
                    wells[value] = saved_group;
                }
                "unknown object" => body["objects"] = json!({"invented": []}),
                "unknown format member" => {
                    body["objects"] =
                        json!({"general": [{"properties": {"formatString": "0.0", "invented": true}}]});
                }
                _ => {}
            }
        });
        let record = serde_json::to_value(&output.record).unwrap();
        let actual = &zone(&record, "tiles")["content"];
        let expected = json!({"kind": "placeholder", "reason": reason, "detail": detail});
        if *actual != expected || !output.app_input.queries.is_empty() {
            failures.push(format!("{case}: expected {expected}, got {actual}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn assert_bar_matches_twin(stacked: &Production, clustered: &Production) {
    let mut record = bar_record(stacked);
    assert_eq!(record["content"]["kind"], "drawn");
    assert_eq!(
        record["content"]
            .as_object_mut()
            .unwrap()
            .remove("substitutedFrom"),
        Some(json!("barChart"))
    );
    assert_eq!(record, bar_record(clustered));
    assert_eq!(stacked.app_input.dashboards, clustered.app_input.dashboards);
    assert_eq!(
        serde_json::to_value(&stacked.app_input.sheets).unwrap(),
        serde_json::to_value(&clustered.app_input.sheets).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&stacked.app_input.queries).unwrap(),
        serde_json::to_value(&clustered.app_input.queries).unwrap()
    );
}

#[test]
fn single_value_stacked_bar_uses_clustered_output() {
    let stacked = render_bar("barChart", |_| {});
    let clustered = render_bar("clusteredBarChart", |_| {});
    assert_bar_matches_twin(&stacked, &clustered);
    let binding = stacked.bindings.iter().next().unwrap();
    assert_eq!(binding.visual.as_str(), "bar");
    assert_eq!(binding.visual_type.as_str(), "barChart");
    assert_eq!(stacked.bindings.iter().count(), 1);
}

#[test]
fn stacked_bar_boundary_reports_true_reasons() {
    use rfm_testkit::powerbi::column;

    for (case, reason, detail) in [
        ("Series", "series", "'Sales'[Batch]"),
        ("several", "severalValues", "2"),
        ("SmallMultiples", "smallMultiples", "SmallMultiples"),
        ("Rows", "member", "query.queryState.Rows"),
        ("inactive", "drillState", "Category"),
        ("unbound", "queryBlocked", "PBI0401"),
        ("Tooltips", "member", "query.queryState.Tooltips"),
        ("100%", "typeNotMapped", "hundredPercentStackedBarChart"),
    ] {
        let kind = if case == "100%" {
            "hundredPercentStackedBarChart"
        } else {
            "barChart"
        };
        let output = render_bar(kind, |body| {
            let wells = &mut body["query"]["queryState"];
            match case {
                "several" => {
                    let values = wells["Y"]["projections"].as_array_mut().unwrap();
                    let mut peak = values[0].clone();
                    values[0].as_object_mut().unwrap().remove("active");
                    peak.as_object_mut().unwrap().remove("active");
                    peak["field"]["Measure"]["Property"] = json!("Peak");
                    peak["queryRef"] = json!("peak");
                    values.push(peak);
                }
                "inactive" => wells["Category"]["projections"][0]["active"] = json!(false),
                "unbound" => wells["Category"]["projections"][0]["field"] = column("Absent"),
                "100%" => {}
                role => {
                    wells[role] = json!({
                        "projections": [{"field": column("Batch"), "queryRef": "batch"}]
                    });
                }
            }
        });
        assert_eq!(
            bar_record(&output)["content"],
            json!({"kind": "placeholder", "reason": reason, "detail": detail}),
            "{case}"
        );
        assert!(output.app_input.sheets.is_empty(), "{case}");
        assert!(output.app_input.queries.is_empty(), "{case}");
    }
}

fn close_level(body: &mut Value) {
    use rfm_testkit::powerbi::column;

    let levels = &mut body["query"]["queryState"]["Category"]["projections"];
    levels[0]["active"] = json!(true);
    levels.as_array_mut().unwrap().push(json!({
        "field": column("Batch"), "queryRef": "batch", "displayName": "Closed", "active": false,
        "format": "0.0%"
    }));
}

#[test]
fn a_bar_with_a_closed_level_is_the_bar_of_its_first_level() {
    use rfm_testkit::powerbi::{column, saved_filter};

    fn by_value(body: &mut Value) {
        let field = body["query"]["queryState"]["Y"]["projections"][0]["field"].clone();
        body["query"]["sortDefinition"] =
            json!({"sort": [{"field": field, "direction": "Descending"}]});
    }

    let mut filter = saved_filter();
    filter["field"] = column("Batch");
    let predicate = &mut filter["filter"]["Where"][0]["Condition"]["In"];
    predicate["Expressions"][0]["Column"]["Property"] = json!("Batch");
    predicate["Values"] = json!([[{"Literal":{"Value":"'One'"}}]]);
    for (kind, filtered_aggregate) in [
        ("barChart", false),
        ("clusteredBarChart", false),
        ("barChart", true),
    ] {
        let prepare = |body: &mut Value| {
            if filtered_aggregate {
                body["query"]["queryState"]["Y"]["projections"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("active");
                body["query"]["queryState"]["Y"]["projections"][0]["field"] = json!({
                    "Aggregation": {"Expression": column("Quantity"), "Function": 0}
                });
            }
            by_value(body);
        };
        let filter = filtered_aggregate.then_some(&filter);
        let closed = render_bar_with_filter(kind, filter, |body| {
            close_level(body);
            prepare(body);
        });
        let single = render_bar_with_filter(kind, filter, |body| {
            body["drillFilterOtherVisuals"] = json!(true);
            prepare(body);
        });
        let record = bar_record(&closed);
        assert_eq!(
            record["content"]["omissions"],
            json!(["filterPane", "drillInteraction"]),
            "{kind}, filtered aggregate={filtered_aggregate}: {record}"
        );
        assert_eq!(record, bar_record(&single), "{kind}");
        assert_eq!(closed.app_input.dashboards, single.app_input.dashboards);
        assert_eq!(
            serde_json::to_value(&closed.app_input.sheets).unwrap(),
            serde_json::to_value(&single.app_input.sheets).unwrap(),
            "{kind}"
        );
        assert_eq!(
            serde_json::to_value(&closed.app_input.queries).unwrap(),
            serde_json::to_value(&single.app_input.queries).unwrap(),
            "{kind}"
        );
        let binding = closed.bindings.iter().next().unwrap();
        let fields: Vec<_> = binding.columns.iter().map(|c| c.field.as_str()).collect();
        if filtered_aggregate {
            assert_eq!(fields, ["Quantity", "Quantity", "Unique"]);
            let query = serde_json::to_value(&closed.app_input.queries[0]).unwrap();
            assert!(
                query["dax"]
                    .to_string()
                    .contains("FILTER(ALL('Sales'[Batch])")
            );
        } else {
            assert_eq!(fields, ["Quantity", "Total", "Unique"], "{kind}");
        }
    }
}

#[test]
fn a_bar_outside_the_closed_level_rule_is_still_refused() {
    use rfm_testkit::powerbi::column;

    fn measure(name: &str) -> Value {
        json!({"Measure": {"Expression": {"SourceRef": {"Entity": "Sales"}}, "Property": name}})
    }

    let drill = ("drillState", Some("Category"));
    let mut failures = Vec::new();
    for (case, (reason, detail)) in [
        ("second level shown", drill),
        ("both levels shown", drill),
        ("neither level shown", drill),
        ("first flag missing", drill),
        ("second flag missing", drill),
        ("third level", drill),
        ("hidden level", drill),
        (
            "first level hidden",
            (
                "member",
                Some("query.queryState.Category.projections.hidden"),
            ),
        ),
        (
            "value hidden",
            ("member", Some("query.queryState.Y.projections.hidden")),
        ),
        ("repeated level", drill),
        ("same resolved column", drill),
        ("aggregated level", drill),
        ("measure level", drill),
        ("first level aggregated", drill),
        ("first level a measure", drill),
        ("levels in Series", ("drillState", Some("Series"))),
        ("tooltip for the value", drill),
        ("saved expansion", ("visualRefused", Some("PBI0103"))),
        ("tooltip", drill),
        ("empty series", drill),
        ("small multiples", drill),
        ("column chart", drill),
        ("line chart", drill),
        ("value not shown", drill),
        ("two values", drill),
        ("plain column value", ("noValue", None)),
        (
            "sort by the level not shown",
            ("orderField", Some("'Sales'[Batch]")),
        ),
        (
            "then sort by the level not shown",
            ("orderField", Some("'Sales'[Batch]")),
        ),
        (
            "first level keeps unique rows",
            ("keepUniqueRows", Some("'Sales'[Unique]")),
        ),
        ("unbound level not shown", ("queryBlocked", Some("PBI0401"))),
        (
            "calculation group not shown",
            ("calculationGroup", Some("'Cycle'")),
        ),
        (
            "field parameter not shown",
            ("fieldParameter", Some("'Sales'[Choice]")),
        ),
        ("items with no data", ("itemsWithNoData", Some("Category"))),
    ] {
        let kind = match case {
            "column chart" => "clusteredColumnChart",
            "line chart" => "lineChart",
            _ => "barChart",
        };
        let output = render_bar(kind, |body| {
            close_level(body);
            let query = &mut body["query"];
            let wells = &mut query["queryState"];
            let levels = &mut wells["Category"]["projections"];
            match case {
                "second level shown" => {
                    levels[0]["active"] = json!(false);
                    levels[1]["active"] = json!(true);
                    levels[1].as_object_mut().unwrap().remove("format");
                }
                "both levels shown" => levels[1]["active"] = json!(true),
                "neither level shown" => levels[0]["active"] = json!(false),
                "first level keeps unique rows" => levels[0]["field"] = column("Unique"),
                "first flag missing" => {
                    levels[0].as_object_mut().unwrap().remove("active");
                }
                "second flag missing" => {
                    levels[1].as_object_mut().unwrap().remove("active");
                }
                "third level" => {
                    let third = levels[1].clone();
                    levels.as_array_mut().unwrap().push(third);
                }
                "hidden level" => levels[1]["hidden"] = json!(true),
                "first level hidden" => levels[0]["hidden"] = json!(true),
                "value hidden" => wells["Y"]["projections"][0]["hidden"] = json!(true),
                "repeated level" => levels[1]["field"] = column("Quantity"),
                "same resolved column" => levels[1]["field"] = column("quantity"),
                "aggregated level" => {
                    levels[1]["field"] = json!({
                        "Aggregation": {"Expression": column("Batch"), "Function": 2}
                    });
                }
                "measure level" => levels[1]["field"] = measure("Peak"),
                "first level aggregated" => {
                    levels[0]["field"] = json!({
                        "Aggregation": {"Expression": column("Quantity"), "Function": 0}
                    });
                }
                "first level a measure" => levels[0]["field"] = measure("Peak"),
                "levels in Series" => {
                    let wells = wells.as_object_mut().unwrap();
                    let levels = wells.remove("Category").unwrap();
                    wells.insert("Series".into(), levels);
                }
                "tooltip for the value" => {
                    let wells = wells.as_object_mut().unwrap();
                    let value = wells.remove("Y").unwrap();
                    wells.insert("Tooltips".into(), value);
                }
                "saved expansion" => body["expansionStates"] = json!([]),
                "calculation group not shown" => {
                    levels[1]["field"] = json!({
                        "Column": {"Expression": {"SourceRef": {"Entity": "Cycle"}}, "Property": "Name"}
                    });
                }
                "field parameter not shown" => levels[1]["field"] = column("Choice"),
                "tooltip" => {
                    wells["Tooltips"] = json!({
                        "projections": [{"field": column("Batch"), "queryRef": "tip"}]
                    });
                }
                "empty series" => wells["Series"] = json!({"projections": []}),
                "small multiples" => {
                    wells["SmallMultiples"] = json!({
                        "projections": [{"field": column("Batch"), "queryRef": "multiple"}]
                    });
                }
                "value not shown" => wells["Y"]["projections"][0]["active"] = json!(false),
                "two values" => wells["Y"]["projections"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"field": measure("Peak"), "queryRef": "peak"})),
                "plain column value" => wells["Y"]["projections"][0]["field"] = column("Quantity"),
                "sort by the level not shown" => {
                    query["sortDefinition"] = json!({
                        "sort": [{"field": column("Batch"), "direction": "Ascending"}]
                    });
                }
                "then sort by the level not shown" => {
                    query["sortDefinition"] = json!({"sort": [
                        {"field": measure("Total"), "direction": "Descending"},
                        {"field": column("Batch"), "direction": "Ascending"}
                    ]});
                }
                "unbound level not shown" => levels[1]["field"] = column("Absent"),
                "items with no data" => wells["Category"]["showAll"] = json!(true),
                _ => {}
            }
        });
        let actual = &bar_record(&output)["content"];
        let expected = json!({"kind": "placeholder", "reason": reason, "detail": detail});
        if *actual != expected || !output.app_input.queries.is_empty() {
            failures.push(format!("{case}: expected {expected}, got {actual}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn assert_stacked_bar_omission(omission: &str, objects: &Value) {
    let stacked = render_bar("barChart", |body| body["objects"] = objects.clone());
    let clustered = render_bar("clusteredBarChart", |body| {
        body["objects"] = objects.clone()
    });
    assert_eq!(
        bar_record(&stacked)["content"]["omissions"],
        json!(["filterPane", omission]),
        "missing stacked-bar omission {omission}"
    );
    assert_bar_matches_twin(&stacked, &clustered);
}

#[test]
fn stacked_bar_facts_keep_conditional_formatting() {
    let fixture = project("stacked_bar");
    let record = serde_json::to_value(fixture.record).unwrap();
    let content = &zone(&record, "measure-colour")["content"];
    assert!(
        content["omissions"]
            .as_array()
            .is_some_and(|omissions| omissions.contains(&json!("conditionalFormatting"))),
        "missing stacked-bar omission conditionalFormatting; content: {content}"
    );
    let colour = json!({"expr":{"Measure":{
        "Expression":{"SourceRef":{"Entity":"Sales"}}, "Property":"Total"
    }}});
    assert_stacked_bar_omission(
        "conditionalFormatting",
        &json!({"dataPoint":[{"properties":{"fill":{"solid":{"color":colour}}}}]}),
    );
}

#[test]
fn stacked_bar_facts_keep_reference_line() {
    use rfm_testkit::powerbi::literal;

    assert_stacked_bar_omission(
        "analyticsLine",
        &json!({"xAxisReferenceLine":[{"properties":{"value":literal("2L")}}]}),
    );
}

#[test]
fn stacked_bar_facts_keep_log_axis() {
    use rfm_testkit::powerbi::literal;

    assert_stacked_bar_omission(
        "logarithmicAxis",
        &json!({"valueAxis":[{"properties":{"logAxisScale":literal("true")}}]}),
    );
}

#[test]
fn stacked_bar_facts_refuse_error_bars() {
    let fixture = project("stacked_bar");
    let record = serde_json::to_value(fixture.record).unwrap();
    let refusal = json!({"kind": "placeholder", "reason": "member", "detail": "objects.error"});
    assert_eq!(zone(&record, "measured-error")["content"], refusal);
    assert!(
        fixture
            .app_input
            .sheets
            .iter()
            .all(|sheet| sheet.name != "measured-error")
    );

    for kind in ["clusteredBarChart", "barChart"] {
        let output = render_bar(kind, |body| {
            body["objects"] =
                json!({"error":[{"properties":{"errorRange":{"kind":"ErrorRange"}}}]});
        });
        assert_eq!(bar_record(&output)["content"], refusal, "{kind}");
        assert!(output.app_input.sheets.is_empty(), "{kind}");
        assert!(output.app_input.queries.is_empty(), "{kind}");
    }
}
