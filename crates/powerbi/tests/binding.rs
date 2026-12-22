//! Synthetic model field binding and query readiness cases.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::unwrap_used,
    reason = "fixture construction and assertions do not read untrusted input"
)]

use rfm_powerbi::inventory::{FieldScope, Inventory, Predicate, Visual};
use rfm_powerbi::{Entry, codes, open_inventory};
use rfm_testkit::powerbi::{
    MODEL_SALES, REPORT, base_card, base_card_model, card, column, external_model, model_graph,
    page, put_page, put_visual, saved_filter, schema,
};
use serde_json::json;

fn field() -> serde_json::Value {
    json!({"HierarchyLevel":{
        "Expression":{"Hierarchy":{"Expression":{"SourceRef":{"Entity":"date.dim"}},
            "Hierarchy":"calendar's view"}},
        "Level":"year"
    }})
}

fn binding(visual: &Visual) -> &rfm_powerbi::inventory::QueryBinding {
    visual.query.as_ref().unwrap().binding.as_ref().unwrap()
}

#[test]
fn resolves_measure_aggregate_level_sort_and_saved_filter_by_declared_identity() {
    let tree = model_graph();
    let mut doc = card();
    doc["visual"]["query"]["queryState"]["Values"]["projections"] = json!([
        {"field": {"Measure":{"Expression":{"SourceRef":{"Entity":"sales"}},"Property":"total"}},
         "queryRef":"not a name", "displayName":"Another caption"},
        {"field": {"Aggregation":{"Expression":column("date key"), "Function":0}},
         "queryRef":"aggregate"},
        {"field":field(), "queryRef":"drill"}
    ]);
    doc["visual"]["query"]["sortDefinition"] =
        json!({"sort":[{"field":column("QUANTITY"), "direction":"Ascending"}]});
    let mut filter = saved_filter();
    filter["field"]["Column"]["Property"] = json!("Quantity");
    filter["filter"]["Where"][0]["Condition"]["In"]["Expressions"][0]["Column"]["Property"] =
        json!("Quantity");
    doc["filterConfig"] = json!({"filters":[filter]});
    put_visual(&tree, "first", "card-folder", &doc);

    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let visual = &out.pages[0].visuals[0];
    assert!(visual.status.read && binding(visual).ready);
    let q = visual.query.as_ref().unwrap();
    let fields = &q.roles[0].projections;
    let measure = fields[0].field.binding.as_ref().unwrap();
    assert_eq!(
        (
            measure.scope,
            measure.entity.as_str(),
            measure.name.as_str()
        ),
        (FieldScope::Model, "Sales", "Total")
    );
    assert_eq!(fields[1].field.aggregate, Some(0));
    assert_eq!(
        fields[1].field.binding.as_ref().unwrap().name.as_str(),
        "Date Key"
    );
    let drill = fields[2].field.binding.as_ref().unwrap();
    assert_eq!(
        (
            drill.entity.as_str(),
            drill.name.as_str(),
            drill.level.as_deref()
        ),
        ("Date.Dim", "Calendar's View", Some("Year"))
    );
    assert_eq!(
        q.sort[0].field.binding.as_ref().unwrap().name.as_str(),
        "Quantity"
    );
    let Some(Predicate::In { field, values }) = &visual.filters[0].predicate else {
        panic!("wanted a saved inclusion");
    };
    assert_eq!(field.binding.as_ref().unwrap().name.as_str(), "Quantity");
    assert_eq!(values.len(), 4);
}

#[test]
fn refuses_missing_fields_and_inherited_filters_without_discarding_descriptors() {
    let tree = base_card_model();
    let mut broken = card();
    broken["name"] = json!("broken");
    broken["visual"]["query"]["queryState"]["Values"]["projections"][0]["field"] = column("Total");
    put_visual(&tree, "first", "broken", &broken);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let broken = &out.pages[0].visuals[0];
    assert_eq!(broken.name.as_deref(), Some("broken"));
    assert_eq!(binding(broken).refused_by, Some(codes::DANGLING_REFERENCE));
    assert!(!binding(broken).ready && broken.status.read);
    assert!(binding(&out.pages[0].visuals[1]).ready);
    let missing = out.diagnostics.iter().next().unwrap();
    let pos = missing.location.as_ref().unwrap();
    assert_eq!(
        pos.path,
        "/visual/query/queryState/Values/projections/0/field"
    );
    assert_ne!(pos.span.start, 0);

    let mut doc = page("home", "Page 1");
    doc["filterConfig"] = json!({"filters":[saved_filter()]});
    put_page(&tree, "first", &doc);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(out.pages[0].filters[0].predicate.is_some());
    assert!(
        out.pages[0]
            .visuals
            .iter()
            .all(|visual| !binding(visual).ready)
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == codes::DANGLING_REFERENCE
                && d.location.as_ref().unwrap().path == "/filterConfig/filters/field")
    );

    doc["filterConfig"] = json!({"filters":false});
    put_page(&tree, "first", &doc);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(out.pages[0].filters.is_empty());
    assert_eq!(
        binding(&out.pages[0].visuals[1]).refused_by,
        Some(codes::INVALID_VALUE)
    );
}

#[test]
fn reports_missing_model_prerequisites_without_inventing_dangling_symbols() {
    for (tree, code) in [
        (base_card(), codes::PART_UNAVAILABLE),
        (external_model(), codes::EXTERNAL_MODEL),
        (
            {
                let tree = base_card_model();
                tree.bytes(MODEL_SALES, b"table 'Sales\n");
                tree
            },
            codes::MALFORMED_TMDL,
        ),
    ] {
        let out = open_inventory(tree.root(), Entry::Project).unwrap();
        assert!(out.report_status.read);
        let visual = &out.pages[0].visuals[0];
        assert!(visual.status.read && !binding(visual).ready);
        assert_eq!(binding(visual).refused_by, Some(code));
        assert!(
            !out.diagnostics
                .iter()
                .any(|d| d.code == codes::DANGLING_REFERENCE)
        );
    }
    let tree = base_card();
    let mut doc = card();
    doc["visual"]["query"]["queryState"] = json!({});
    put_visual(&tree, "first", "card-folder", &doc);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert_eq!(
        binding(&out.pages[0].visuals[0]).refused_by,
        Some(codes::PART_UNAVAILABLE)
    );
}

#[test]
fn missing_measure_inherits_the_report_extension_refusal() {
    let tree = base_card_model();
    let mut doc = card();
    let projections = doc["visual"]["query"]["queryState"]["Values"]["projections"]
        .as_array_mut()
        .unwrap();
    let model_measure = projections[0].clone();
    projections[0]["field"]["Measure"]["Property"] = json!("Local Total");
    projections[0]["queryRef"] = json!("Local Total");
    projections.push(model_measure);
    put_visual(&tree, "first", "card-folder", &doc);

    let absent = open_inventory(tree.root(), Entry::Project).unwrap();
    assert_eq!(
        binding(&absent.pages[0].visuals[0]).refused_by,
        Some(codes::DANGLING_REFERENCE)
    );

    tree.bytes("Example.Report/definition/reportExtensions.json", b"{");
    let refused = open_inventory(tree.root(), Entry::Project).unwrap();
    let visual = &refused.pages[0].visuals[0];
    assert!(visual.status.read && !binding(visual).ready);
    assert_eq!(
        binding(visual).refused_by,
        Some(codes::MALFORMED_JSON),
        "a missing measure must inherit the report extension refusal"
    );
    assert_eq!(
        visual.query.as_ref().unwrap().roles[0].projections[1]
            .field
            .binding
            .as_ref()
            .unwrap()
            .scope,
        FieldScope::Model
    );
    let diagnostics: Vec<_> = refused.diagnostics.iter().map(|d| &d.code).collect();
    assert_eq!(diagnostics, [&codes::MALFORMED_JSON]);
}

fn with_refused_extension(decoded: &str, named: &str) -> Inventory {
    let tree = base_card_model();
    tree.bytes(MODEL_SALES, b"table Sales\n\tmeasure M = 1\n");
    tree.json(
        "Example.Report/definition/reportExtensions.json",
        &json!({"$schema":schema("reportExtension", "1.0.0"), "name":"Local",
            "entities":[{"name":"Sales", "measures":[{"name":decoded, "dataType":"Double",
                "expression":"2", "dataCategory":"Uncategorized"}]}]}),
    );
    let mut doc = card();
    let projection = &mut doc["visual"]["query"]["queryState"]["Values"]["projections"][0];
    projection["field"]["Measure"]["Property"] = json!(named);
    put_visual(&tree, "first", "card-folder", &doc);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert_eq!(out.extensions.len(), 1);
    assert_eq!(out.extensions[0].name.as_str(), decoded);
    out
}

#[test]
fn a_measure_declared_by_a_refused_extension_inherits_its_refusal() {
    let out = with_refused_extension("m", "M");
    let visual = &out.pages[0].visuals[0];
    assert!(
        !binding(visual).ready,
        "a field naming a measure in a refused extension must not bind ready"
    );
    assert_eq!(
        binding(visual).refused_by,
        Some(codes::UNSUPPORTED_CONSTRUCT)
    );
    assert!(
        visual.query.as_ref().unwrap().roles[0].projections[0]
            .field
            .binding
            .is_none()
    );
    let diagnostics: Vec<_> = out.diagnostics.iter().map(|d| &d.code).collect();
    assert_eq!(diagnostics, [&codes::UNSUPPORTED_CONSTRUCT]);
}

#[test]
fn refused_extension_with_decoded_measures_binds_none_of_them() {
    let out = with_refused_extension("Local M", "Local M");
    let visual = &out.pages[0].visuals[0];
    assert_eq!(
        binding(visual).refused_by,
        Some(codes::UNSUPPORTED_CONSTRUCT)
    );
    assert!(
        visual.query.as_ref().unwrap().roles[0].projections[0]
            .field
            .binding
            .is_none()
    );
    let diagnostics: Vec<_> = out.diagnostics.iter().map(|d| &d.code).collect();
    assert_eq!(diagnostics, [&codes::UNSUPPORTED_CONSTRUCT]);
}

#[test]
fn a_field_naming_a_hierarchy_without_levels_inherits_its_refusal() {
    let tree = base_card_model();
    tree.bytes(MODEL_SALES, b"table Sales\n\thierarchy Years\n");
    let mut doc = card();
    let projection = &mut doc["visual"]["query"]["queryState"]["Values"]["projections"][0];
    projection["field"] = json!({"Hierarchy":{
        "Expression":{"SourceRef":{"Entity":"Sales"}}, "Hierarchy":"Years"
    }});
    put_visual(&tree, "first", "card-folder", &doc);

    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let visual = &out.pages[0].visuals[0];
    assert_eq!(
        binding(visual).refused_by,
        Some(codes::INVALID_VALUE),
        "the hierarchy was declared but is malformed"
    );
    let model = out.model.unwrap();
    let hierarchy = &model.tables[0].hierarchies[0];
    assert!(!hierarchy.status.read);
    assert_eq!(hierarchy.status.refused_by, Some(codes::INVALID_VALUE));
    let diagnostics: Vec<_> = out.diagnostics.iter().map(|d| &d.code).collect();
    assert_eq!(diagnostics, [&codes::INVALID_VALUE]);
}

#[test]
fn distinguishes_report_measures_and_refuses_an_unqualified_scope_collision() {
    let tree = base_card_model();
    let path = "Example.Report/definition/reportExtensions.json";
    let mut ext = json!({"$schema":schema("reportExtension", "1.0.0"), "name":"Local",
        "entities":[{"name":"Sales", "measures":[{"name":"Total", "dataType":"Double",
            "expression":"1"}]}]});
    tree.json(path, &ext);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let visual = &out.pages[0].visuals[0];
    assert_eq!(binding(visual).refused_by, Some(codes::DANGLING_REFERENCE));
    assert_eq!(out.counts.model_measures, 1);
    assert_eq!(out.counts.measures, 1);

    ext["entities"][0]["name"] = json!("Extension");
    tree.json(path, &ext);
    let mut doc = card();
    doc["visual"]["query"]["queryState"]["Values"]["projections"][0]["field"]["Measure"]["Expression"]
        ["SourceRef"]["Entity"] = json!("extension");
    put_visual(&tree, "first", "card-folder", &doc);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let visual = &out.pages[0].visuals[0];
    assert!(binding(visual).ready);
    let resolved = visual.query.as_ref().unwrap().roles[0].projections[0]
        .field
        .binding
        .as_ref()
        .unwrap();
    assert_eq!(
        (resolved.scope, resolved.entity.as_str()),
        (FieldScope::Report, "Extension")
    );

    tree.json(
        REPORT,
        &json!({"$schema":schema("report", "3.3.0"), "themeCollection":{},
        "filterConfig":{"filters":[saved_filter()]}}),
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert_eq!(
        binding(&out.pages[0].visuals[0]).refused_by,
        Some(codes::DANGLING_REFERENCE)
    );
}
