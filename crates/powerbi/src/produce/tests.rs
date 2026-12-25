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
    use rfm_testkit::powerbi::{MODEL_SALES, base_card_model, card, column, put_visual};

    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\tcolumn Batch\n\t\tdataType: string\n\tmeasure Total = SUM(Sales[Quantity])\n\tmeasure Peak = MAX(Sales[Quantity])\n",
    );
    let mut visual = card();
    visual["name"] = json!("bar");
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
