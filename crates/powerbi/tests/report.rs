//! Synthetic PBIR report, coverage and determinism cases.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::unwrap_used,
    reason = "fixture construction and assertions do not read untrusted input"
)]

use std::{fmt::Write as _, fs, path::Path, process::Command};

use rfm_ir::coverage::Counts;
use rfm_powerbi::{
    Bound, Entry, Limits, List, Text, codes,
    inventory::{ActionKind, Content, FieldKind, Ignore, Inventory, Predicate, Scalar},
    open_inventory, open_inventory_with,
};
use rfm_testkit::powerbi::{
    BOOKMARKS, INVENTED_CONNECTION, MODEL_SALES, PAGES, REPORT, STATIC, Tree, WRAPPER,
    base_card as seed, card, column, external_model, field_bindings, filter_scopes, group,
    grouped_layout, leaf_refusals, literal, literal_visuals, navigation_bookmarks, ordered_pages,
    page, put_ordered_pages, put_page, put_visual, report_extensions, saved_filter, schema,
    selector_sync, visual, wrapper,
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

fn inspect(tree: &Tree) -> Inventory {
    open_inventory(tree.root(), Entry::Project).unwrap()
}

fn strings(items: &List<Text>) -> Vec<&str> {
    items.iter().map(Text::as_str).collect()
}

#[test]
fn stacked_bar_keeps_authored_roles_and_names_the_whole_unhandled_object() {
    let tree = rfm_testkit::powerbi::base_card_model();
    put_visual(
        &tree,
        "first",
        "stacked-bar",
        &visual(
            "stacked-bar",
            json!({
                "visualType": "barChart",
                "query": {"queryState": {
                    "FutureRole": {"projections": [{"field": column("Quantity"), "queryRef": "quantity"}]}
                }},
                "objects": {"style/~": [
                    {"properties": {"color": literal("'red'")}},
                    {"properties": {"color": literal("'blue'")}}
                ]}
            }),
        ),
    );
    let out = inspect(&tree);
    let v = out.pages[0]
        .visuals
        .iter()
        .find(|v| v.visual_type.as_deref() == Some("barChart"))
        .unwrap();
    assert!(v.status.read);
    let query = v.query.as_ref().unwrap();
    assert_eq!(query.roles[0].name.as_str(), "FutureRole");
    assert!(query.binding.as_ref().unwrap().ready);
    let diagnostic = out.diagnostics.iter().collect::<Vec<_>>();
    assert_eq!(diagnostic.len(), 1);
    assert_eq!(diagnostic[0].code, codes::UNHANDLED_ELEMENT);
    assert_eq!(
        diagnostic[0].location.as_ref().unwrap().path,
        "/visual/objects/style~1~0"
    );
}

#[test]
fn stacked_bar_keeps_inactive_hierarchy_when_saved_expansion_is_refused() {
    let tree = rfm_testkit::powerbi::base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\
          \tmeasure Total = SUM(Sales[Quantity])\n\
          \thierarchy Lines\n\t\tlevel Units\n\t\t\tcolumn: Quantity\n",
    );
    let level = json!({"HierarchyLevel": {
        "Expression": {"Hierarchy": {
            "Expression": {"SourceRef": {"Entity": "Sales"}},
            "Hierarchy": "Lines"
        }},
        "Level": "Units"
    }});
    let mut bar = visual(
        "expanded-bar",
        json!({
            "visualType": "barChart",
            "query": {"queryState": {
                "Category": {"projections": [{"field": level, "queryRef": "units", "active": false}]},
                "Y": card()["visual"]["query"]["queryState"]["Values"]
            }}
        }),
    );
    let expected: Value =
        serde_json::from_str(include_str!("expected/report/stacked_bar_expansion.json")).unwrap();
    for expanded in [false, true] {
        if expanded {
            bar["visual"]["expansionStates"] = json!([]);
        }
        put_visual(&tree, "first", "expanded-bar", &bar);
        let out = inspect(&tree);
        let bar = out.pages[0]
            .visuals
            .iter()
            .find(|v| v.name.as_deref() == Some("expanded-bar"))
            .unwrap();
        let query = bar.query.as_ref().unwrap();
        let diagnostic: Vec<_> = out
            .diagnostics
            .iter()
            .map(|d| (&d.code, &d.location.as_ref().unwrap().path))
            .collect();
        let actual = json!({
            "read": bar.status.read,
            "refusedBy": bar.status.refused_by,
            "binding": query.binding,
            "category": query.roles[0],
            "diagnostics": diagnostic,
        });
        let status = if expanded { "expanded" } else { "collapsed" };
        assert_eq!(
            actual,
            json!({
                "read": expected[status]["read"],
                "refusedBy": expected[status]["refusedBy"],
                "binding": expected["binding"],
                "category": expected["category"],
                "diagnostics": expected[status]["diagnostics"],
            }),
            "{status}",
        );
    }
}

fn counts_add_up(counts: Counts) {
    assert_eq!(
        counts.total,
        counts.consumed + counts.ignored + counts.unhandled
    );
    assert!(counts.generic <= counts.consumed);
}

fn has_json_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(members) => members.values().any(has_json_null),
        Value::Array(values) => values.iter().any(has_json_null),
        _ => false,
    }
}

#[test]
fn base_card_retains_a_field_descriptor_when_the_model_is_incomplete() {
    let tree = seed();
    let out = inspect(&tree);
    let page = &out.pages[0];
    let visual = &page.visuals[0];
    let projection = &visual.query.as_ref().unwrap().roles[0].projections[0];
    assert!(out.report_status.read && page.status.read && visual.status.read);
    assert_eq!(page.id.as_ref().unwrap().as_str(), "pbi-page:home");
    assert_eq!(visual.id.as_ref().unwrap().as_str(), "pbi-visual:home/card");
    assert_eq!(projection.field.kind, FieldKind::Measure);
    assert_eq!(projection.field.name.as_str(), "Total");
    assert_eq!(projection.query_ref.as_str(), "total-ref");
    assert!(!out.model.as_ref().unwrap().status.read);
    assert_eq!(out.diagnostics.len(), 3);
    assert_eq!(out.diagnostics.as_slice()[0].code, codes::PART_UNAVAILABLE);
    assert_eq!(out.coverage.unscanned, 3);
    assert!(!out.coverage.complete);
    assert_eq!(out.counts.not_read, 1);
    counts_add_up(out.coverage.parts);
    counts_add_up(out.coverage.json);
    assert!(!has_json_null(&serde_json::to_value(&out).unwrap()));
    insta::assert_json_snapshot!(json!({
        "diagnosticCounts": out.diagnostic_counts,
        "focus": out.opening_page,
        "field": projection.field,
        "page": page.display_name,
        "rectangle": visual.rectangle
    }), @r#"
    {
      "diagnosticCounts": {
        "PBI0001": 3
      },
      "field": {
        "entity": "Sales",
        "kind": "measure",
        "name": "Total"
      },
      "focus": "home",
      "page": "Page 1",
      "rectangle": {
        "height": 180.0,
        "width": 220.0,
        "x": 1.5,
        "y": 4.25,
        "z": 20.0
      }
    }
    "#);
}

#[test]
fn page_order_and_landing_are_separate() {
    let tree = ordered_pages();
    let out = inspect(&tree);
    let names = |out: &Inventory| {
        out.pages
            .iter()
            .map(|p| p.name.as_ref().unwrap().as_str().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&out), ["summary", "home", "hidden", "details"]);
    assert_eq!(out.opening_page.unwrap().as_str(), "home");
    assert!(!out.pages[2].listed);
    tree.remove(&format!("{PAGES}/pages.json"));
    assert_eq!(
        names(&inspect(&tree)),
        ["hidden", "summary", "details", "home"]
    );
}

#[test]
fn decoded_query_options_preserve_explicit_flags_and_projection_metadata() {
    let tree = seed();
    for (default_sort, drill_disabled, show_all) in [
        (Some(true), Some(false), None),
        (Some(false), None, Some(true)),
        (None, Some(true), Some(false)),
    ] {
        let mut doc = card();
        let query = &mut doc["visual"]["query"];
        query["sortDefinition"] = json!({});
        if let Some(value) = default_sort {
            query["sortDefinition"]["isDefaultSort"] = json!(value);
        }
        if let Some(value) = drill_disabled {
            query["isDrillDisabled"] = json!(value);
        }
        let role = &mut query["queryState"]["Values"];
        if let Some(value) = show_all {
            role["showAll"] = json!(value);
        }
        let projection = &mut role["projections"][0];
        projection["nativeQueryRef"] = json!("Source label");
        projection["format"] = json!("0.00");
        put_visual(&tree, "first", "card-folder", &doc);

        let out = inspect(&tree);
        let query = out.pages[0].visuals[0].query.as_ref().unwrap();
        assert_eq!(query.default_sort, default_sort);
        assert_eq!(query.drill_disabled, drill_disabled);
        assert_eq!(query.roles[0].show_all, show_all);
        let projection = &query.roles[0].projections[0];
        assert_eq!(projection.native_query_ref.as_deref(), Some("Source label"));
        assert_eq!(projection.format.as_deref(), Some("0.00"));
    }
}

#[test]
fn decoded_report_registrations_preserve_visual_names_and_package_disabled_flags() {
    let tree = seed();
    tree.json(
        REPORT,
        &json!({
            "$schema": schema("report", "3.3.0"),
            "themeCollection": {},
            "publicCustomVisuals": ["PublicExample"],
            "organizationCustomVisuals": [{"name": "OrganizationExample"}],
            "resourcePackages": [
                {"name": "PackagedExample", "type": "CustomVisual", "items": []},
                {"name": "Enabled", "type": "RegisteredResources", "disabled": false,
                 "items": [{"name": "Enabled item", "type": "Image", "path": "enabled.png"}]},
                {"name": "Disabled", "type": "RegisteredResources", "disabled": true,
                 "items": [{"name": "Disabled item", "type": "Image", "path": "disabled.png"}]},
                {"name": "Unspecified", "type": "RegisteredResources",
                 "items": [{"name": "Unspecified item", "type": "Image", "path": "unspecified.png"}]}
            ]
        }),
    );
    let out = inspect(&tree);
    assert!(out.report_status.read);
    assert_eq!(
        strings(&out.report.custom_visuals),
        ["PublicExample", "OrganizationExample", "PackagedExample"]
    );
    assert_eq!(out.report.resources[0].disabled, Some(false));
    assert_eq!(out.report.resources[1].disabled, Some(true));
    assert_eq!(out.report.resources[2].disabled, None);
}

#[test]
fn decoded_visibility_distinguishes_explicit_visible_hidden_and_absent() {
    for visibility in [None, Some("AlwaysVisible"), Some("HiddenInViewMode")] {
        let tree = seed();
        let mut doc = page("home", "Page 1");
        if let Some(value) = visibility {
            doc["visibility"] = json!(value);
        }
        put_page(&tree, "first", &doc);
        assert_eq!(inspect(&tree).pages[0].visibility.as_deref(), visibility);
    }
}

#[test]
fn decoded_bookmark_state_keeps_its_version_and_non_active_sections() {
    let tree = navigation_bookmarks();
    tree.json(
        &format!("{BOOKMARKS}/page.bookmark.json"),
        &json!({
            "$schema": schema("bookmark", "2.1.0"),
            "name": "bookmark",
            "displayName": "Saved page",
            "explorationState": {
                "version": "1.3",
                "activeSection": "home",
                "sections": {"home": {"visualContainers": {}}, "tooltip": {"visualContainers": {}}}
            }
        }),
    );
    let out = inspect(&tree);
    let bookmark = &out.bookmarks[0];
    assert!(bookmark.status.read);
    assert_eq!(bookmark.state_version.as_deref(), Some("1.3"));
    assert_eq!(strings(&bookmark.sections), ["home", "tooltip"]);
}

#[test]
fn published_predecessors_keep_the_same_objects_and_diagnostics() {
    let tree = navigation_bookmarks();
    put_ordered_pages(&tree, false);
    let baseline = inspect(&tree);
    let counts = serde_json::to_value(baseline.counts).unwrap();
    let diagnostics = serde_json::to_value(baseline.diagnostic_counts).unwrap();
    let fixtures: [(&str, &str, &[&str]); 5] = [
        (REPORT, "report", &["3.0.0"]),
        (&format!("{PAGES}/pages.json"), "pagesMetadata", &["1.0.0"]),
        (
            &format!("{PAGES}/first/page.json"),
            "page",
            &["1.4.0", "2.0.0"],
        ),
        (
            &format!("{PAGES}/first/visuals/card-folder/visual.json"),
            "visualContainer",
            &[
                "2.1.0", "2.2.0", "2.3.0", "2.4.0", "2.8.0", "2.9.0", "2.10.0", "2.11.0", "2.12.0",
            ],
        ),
        (
            &format!("{BOOKMARKS}/page.bookmark.json"),
            "bookmark",
            &["1.4.0"],
        ),
    ];
    for (part, family, versions) in fixtures {
        let original = fs::read(tree.root().join(part)).unwrap();
        let mut document: Value = serde_json::from_slice(&original).unwrap();
        if family == "pagesMetadata" {
            document.as_object_mut().unwrap().remove("landingPageName");
        }
        for version in versions {
            document["$schema"] = json!(schema(family, version));
            tree.json(part, &document);
            let out = inspect(&tree);
            assert_eq!(
                serde_json::to_value(out.counts).unwrap(),
                counts,
                "{family} {version}"
            );
            assert_eq!(
                serde_json::to_value(out.diagnostic_counts).unwrap(),
                diagnostics,
                "{family} {version}"
            );
        }
        tree.bytes(part, &original);
    }
}

#[test]
fn unlisted_revisions_are_refused_at_the_schema_member() {
    let tree = seed();
    let path = format!("{PAGES}/first/visuals/card-folder/visual.json");
    for label in [
        schema("visualContainer", "2.13.1"),
        schema("visualContainer", "2.14.1"),
        schema("visualContainer", "2.99.0"),
        schema("visualContainer", "2.15.0"),
        schema("visualContainer", "2.14.0").replacen("https://", "http://", 1),
    ] {
        let mut visual = card();
        visual["$schema"] = json!(label);
        put_visual(&tree, "first", "card-folder", &visual);
        let out = inspect(&tree);
        assert_eq!(
            out.pages[0].visuals[0].status.refused_by,
            Some(codes::UNSUPPORTED_VERSION)
        );
        let entry = out
            .diagnostics
            .iter()
            .find(|d| d.code == codes::UNSUPPORTED_VERSION)
            .unwrap()
            .location
            .as_ref()
            .unwrap();
        assert_eq!(
            entry.document.as_ref().map(rfm_ir::DocumentPath::as_str),
            Some(path.as_str())
        );
        assert_eq!(entry.path, "/$schema");
        assert_eq!(out.counts.unpublished_revision_files, 0);
        assert!(
            !out.diagnostics
                .iter()
                .any(|d| d.code == codes::UNPUBLISHED_REVISION)
        );
    }
    tree.json(
        REPORT,
        &json!({"$schema": schema("report", "3.4.0"), "themeCollection": {}}),
    );
    let refused = open_inventory(tree.root(), Entry::Project).unwrap_err();
    assert_eq!(refused.code(), codes::UNSUPPORTED_VERSION);
    assert_eq!(refused.location.unwrap().path, "/$schema");
}

#[test]
fn visual_schema_member_must_exist_and_be_text() {
    let tree = seed();
    for label in [None, Some(json!(2140))] {
        let mut visual = card();
        if let Some(label) = label {
            visual["$schema"] = label;
        } else {
            visual.as_object_mut().unwrap().remove("$schema");
        }
        put_visual(&tree, "first", "card-folder", &visual);
        let out = inspect(&tree);
        assert_eq!(
            out.pages[0].visuals[0].status.refused_by,
            Some(codes::INVALID_VALUE)
        );
        assert_eq!(out.counts.unpublished_revision_files, 0);
        assert!(out.diagnostics.iter().any(|d| {
            d.code == codes::INVALID_VALUE
                && d.location
                    .as_ref()
                    .is_some_and(|location| location.path == "/$schema")
        }));
    }
}

#[test]
fn unpublished_visual_revision_keeps_the_213_dispositions_and_counts_its_warnings() {
    let tree = seed();
    let containers = [
        ("card-folder", card()),
        ("group", group("one-group", None)),
        (
            "gauge",
            visual("sample-gauge", json!({"visualType": "gauge"})),
        ),
    ];
    for (folder, doc) in &containers {
        put_visual(&tree, "first", folder, doc);
    }
    let label = schema("visualContainer", "2.14.0");
    let bad = format!("{PAGES}/first/visuals/bad/visual.json");
    tree.bytes(&bad, format!(r#"{{"$schema":"{label}","#).as_bytes());
    let published = inspect(&tree);
    for (folder, mut doc) in containers {
        doc["$schema"] = json!(&label);
        put_visual(&tree, "first", folder, &doc);
    }
    let read = inspect(&tree);
    assert_eq!(read.counts.visuals, 1);
    assert_eq!(read.counts.groups, 1);
    assert_eq!(read.counts.unpublished_revision_files, 3);
    assert_eq!(read.coverage.json, published.coverage.json);
    assert_eq!(read.coverage.parts, published.coverage.parts);
    let warnings: Vec<_> = read
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::UNPUBLISHED_REVISION)
        .collect();
    assert_eq!(warnings.len(), 3);
    for folder in ["card-folder", "group", "gauge"] {
        let path = format!("{PAGES}/first/visuals/{folder}/visual.json");
        let warning = warnings
            .iter()
            .find(|d| {
                d.location
                    .as_ref()
                    .unwrap()
                    .document
                    .as_ref()
                    .unwrap()
                    .as_str()
                    == path
            })
            .unwrap();
        assert_eq!(warning.severity, rfm_ir::Severity::Warning);
        assert_eq!(warning.location.as_ref().unwrap().path, "/$schema");
    }
    let refused = read.pages[0]
        .visuals
        .iter()
        .find(|v| v.name.as_deref() == Some("sample-gauge"))
        .unwrap();
    assert_eq!(
        refused.status.refused_by,
        Some(codes::UNSUPPORTED_CONSTRUCT)
    );
    assert!(read.diagnostics.iter().any(|d| {
        d.code == codes::MALFORMED_JSON
            && d.location
                .as_ref()
                .unwrap()
                .document
                .as_ref()
                .unwrap()
                .as_str()
                == bad
    }));

    let clipped = open_inventory_with(
        tree.root(),
        Entry::Project,
        Limits {
            max_diagnostic_details: 0,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(
        !clipped
            .diagnostics
            .iter()
            .any(|d| d.code == codes::UNPUBLISHED_REVISION)
    );
    assert_eq!(clipped.counts.unpublished_revision_files, 3);
    assert_eq!(
        serde_json::to_value(clipped.diagnostic_counts).unwrap()["PBI0008"],
        3
    );
}

#[test]
fn an_older_page_does_not_admit_an_unmapped_semantic_query_sort() {
    let tree = seed();
    let mut old_page = page("home", "Page 1");
    old_page["$schema"] = json!(schema("page", "1.4.0"));
    old_page["filterConfig"] = json!({"filters":[
        {"name":"subquery", "field":{"Subquery":{"Query":{
            "From":[{"Name":"s","Entity":"Sales","Type":0}],
            "Select":[column("Region")],
            "OrderBy":[{"Expression":column("Region"),"Direction":3}]
        }}}}
    ]});
    put_page(&tree, "first", &old_page);
    let out = inspect(&tree);
    assert_eq!(
        out.pages[0].filters[0].refused_by,
        Some(codes::UNSUPPORTED_CONSTRUCT)
    );
    assert!(out.pages[0].filters[0].field.is_none());
    assert_eq!(
        out.pages[0].status.refused_by,
        Some(codes::UNSUPPORTED_CONSTRUCT)
    );
    assert!(out.pages[0].visuals[0].status.read);
}

#[test]
fn explicit_aggregation_hierarchy_roles_and_sort_are_not_inferred() {
    let tree = field_bindings();
    let out = inspect(&tree);
    assert_eq!(out.counts.visuals, 5);
    let matrix = out.pages[0]
        .visuals
        .iter()
        .find(|v| v.visual_type.as_ref().unwrap().as_str() == "pivotTable")
        .unwrap();
    let query = matrix.query.as_ref().unwrap();
    assert_eq!(
        query
            .roles
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["Columns", "Rows", "Values"]
    );
    assert_eq!(
        query.roles[1].projections[0]
            .field
            .level
            .as_ref()
            .unwrap()
            .as_str(),
        "Country"
    );
    assert_eq!(query.roles[2].projections[0].field.aggregate, Some(0));
    assert_eq!(query.roles[2].projections[1].field.aggregate, None);
    assert_eq!(query.sort[0].direction.as_str(), "Descending");
}

#[test]
fn an_unread_visual_formatting_property_does_not_hide_a_card_query() {
    let tree = seed();
    let mut doc = card();
    doc["visual"]["objects"] = json!({"title":[{"properties":{"text":literal("'A title'")}}]});
    put_visual(&tree, "first", "card-folder", &doc);
    let before = inspect(&tree).coverage.json;
    doc["visual"]["objects"] = json!({
        "title":[{"properties":{"text":literal("'A title'"), "fontSize":{"expr":column("Amount")}}}],
        "inventedFormat":{"nested":[1,2]}
    });
    put_visual(&tree, "first", "card-folder", &doc);
    let out = inspect(&tree);
    let visual = &out.pages[0].visuals[0];
    assert!(visual.status.read);
    assert!(visual.query.is_some());
    assert_eq!(visual.formatting.len(), 1);
    assert_eq!(visual.formatting[0].property, "text");
    assert_eq!(out.counts.visuals, 1);
    for (code, path) in [
        (codes::UNHANDLED_ELEMENT, "/visual/objects/inventedFormat"),
        (codes::UNSUPPORTED_CONSTRUCT, "/visual/objects"),
    ] {
        assert!(
            out.diagnostics
                .iter()
                .any(|d| { d.code == code && d.location.as_ref().unwrap().path == path })
        );
    }
    assert_eq!(out.coverage.json.unhandled, before.unhandled + 11);
    assert_eq!(out.coverage.json.consumed, before.consumed);
    counts_add_up(out.coverage.json);
}

#[test]
fn unsupported_report_formatting_keeps_recognized_siblings_and_filters() {
    let tree = seed();
    let mut doc = json!({
        "$schema": schema("report", "3.3.0"),
        "themeCollection": {},
        "filterConfig": {"filters": [saved_filter()]},
        "objects": {"section": [{"properties": {"verticalAlignment": literal("'middle'")}}]}
    });
    tree.json(REPORT, &doc);
    let before = inspect(&tree).coverage.json;
    let unsupported = json!([{"properties": {"expanded": literal("true")}}]);
    doc["objects"]["outspacePane"] = unsupported.clone();
    tree.json(REPORT, &doc);
    let out = inspect(&tree);
    assert!(out.report_status.read);
    assert!(out.report.filters[0].predicate.is_some());
    assert_eq!(out.report.formatting.len(), 1);
    assert_eq!(out.report.formatting[0].property, "verticalAlignment");
    assert_eq!(out.coverage.json.unhandled, before.unhandled + 7);
    assert_eq!(out.coverage.json.consumed, before.consumed);
    counts_add_up(out.coverage.json);
    let location = out
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNSUPPORTED_CONSTRUCT)
        .unwrap()
        .location
        .as_ref()
        .unwrap();
    assert_eq!(location.path, "/objects");
    let bytes = fs::read(tree.root().join(REPORT)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(
            &bytes[location.span.start as usize..location.span.end as usize]
        )
        .unwrap(),
        unsupported
    );
}

#[test]
fn unsupported_page_formatting_keeps_the_page_and_recognized_siblings() {
    let tree = seed();
    let mut doc = page("home", "Page 1");
    doc["filterConfig"] = json!({"filters": [saved_filter()]});
    doc["objects"] = json!({"background": [{"properties": {"transparency": literal("50L")}}]});
    put_page(&tree, "first", &doc);
    let before = inspect(&tree).coverage.json;

    let unsupported = json!([{"properties": {"backgroundColor": literal("'#112233'")}}]);
    doc["objects"]["outspacePane"] = unsupported.clone();
    put_page(&tree, "first", &doc);
    let out = inspect(&tree);
    let page = &out.pages[0];
    assert!(page.status.read);
    assert_eq!(out.counts.pages, 1);
    assert!(page.filters[0].predicate.is_some());
    assert!(page.visuals[0].status.read);
    assert_eq!(page.formatting.len(), 1);
    assert_eq!(page.formatting[0].property, "transparency");
    assert_eq!(out.coverage.json.unhandled, before.unhandled + 7);
    assert_eq!(out.coverage.json.consumed, before.consumed);
    counts_add_up(out.coverage.json);

    let location = out
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNSUPPORTED_CONSTRUCT)
        .unwrap()
        .location
        .as_ref()
        .unwrap();
    assert_eq!(location.path, "/objects");
    let bytes = fs::read(tree.root().join(format!("{PAGES}/first/page.json"))).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(
            &bytes[location.span.start as usize..location.span.end as usize]
        )
        .unwrap(),
        unsupported
    );
}

#[test]
fn unsupported_page_behavior_and_binding_parameters_still_refuse_the_page() {
    let tree = seed();
    for (key, value, path) in [
        (
            "objects",
            json!({"pageInformation": [{"properties": {"pageInformationName": literal("'Alternate'")}}]}),
            "/objects/pageInformation",
        ),
        (
            "objects",
            json!({"pageRefresh": [{"properties": {"show": literal("true")}}]}),
            "/objects/pageRefresh",
        ),
        (
            "objects",
            json!({"personalizeVisual": [{"properties": {"show": literal("true")}}]}),
            "/objects/personalizeVisual",
        ),
        (
            "pageBinding",
            json!({"name": "binding", "type": "Tooltip",
                "parameters": [{"name": "region", "qnaSingleSelectRequired": true}]}),
            "/pageBinding/parameters",
        ),
    ] {
        let mut doc = page("home", "Page 1");
        doc[key] = value;
        put_page(&tree, "first", &doc);
        let out = inspect(&tree);
        assert_eq!(
            out.pages[0].status.refused_by,
            Some(codes::UNSUPPORTED_CONSTRUCT),
            "{path}"
        );
        assert!(out.diagnostics.iter().any(|d| {
            d.code == codes::UNSUPPORTED_CONSTRUCT && d.location.as_ref().unwrap().path == path
        }));
    }
}

#[test]
fn an_unread_container_action_leaves_the_query_and_other_formatting() {
    let tree = seed();
    let mut doc = card();
    doc["visual"]["visualContainerObjects"] = json!({
        "title":[{"properties":{"text":literal("'A title'")}}],
        "divider":[{"properties":{"show":literal("true")}}],
        "visualLink":[{"properties":{"type":{"expr":column("Amount")}}}]
    });
    put_visual(&tree, "first", "card-folder", &doc);
    let out = inspect(&tree);
    let visual = &out.pages[0].visuals[0];
    assert!(visual.status.read);
    assert!(visual.query.is_some());
    assert!(visual.action.is_none());
    assert_eq!(visual.formatting.len(), 1);
    assert_eq!(visual.formatting[0].property, "text");
    assert!(out.diagnostics.iter().any(|d| {
        d.code == codes::UNSUPPORTED_CONSTRUCT
            && d.location.as_ref().unwrap().path == "/visual/visualContainerObjects/visualLink/type"
    }));
}

#[test]
fn unknown_layout_and_presentation_members_do_not_refuse_the_owner() {
    let tree = seed();
    tree.json(
        REPORT,
        &json!({"$schema":schema("report", "3.3.0"), "themeCollection":{},
            "futureReport":{"nested":[true]}, "settings":{"futurePresentation":false}}),
    );
    let mut doc = card();
    doc["position"]["futureLayout"] = json!(true);
    doc["visual"]["futureAppearance"] = json!(false);
    put_visual(&tree, "first", "card-folder", &doc);
    let out = inspect(&tree);
    let visual = &out.pages[0].visuals[0];
    assert!(out.report_status.read && visual.status.read);
    assert!(visual.rectangle.is_some() && visual.query.is_some());
    let visual_part = format!("{PAGES}/first/visuals/card-folder/visual.json");
    let mut locations = Vec::new();
    for d in out
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::UNHANDLED_ELEMENT)
    {
        let pos = d.location.as_ref().unwrap();
        locations.push((pos.document.as_ref().unwrap().as_str(), pos.path.as_str()));
    }
    locations.sort_unstable();
    assert_eq!(
        locations,
        [
            (visual_part.as_str(), "/position"),
            (visual_part.as_str(), "/visual"),
            (REPORT, ""),
            (REPORT, "/settings"),
        ]
    );
    assert_eq!(out.coverage.json.unhandled, 6);
    counts_add_up(out.coverage.json);
}

#[test]
fn an_unknown_member_of_a_model_binding_still_refuses_the_binding() {
    let tree = seed();
    tree.json(
        WRAPPER,
        &wrapper(json!({"byPath":{"path":"../Example.SemanticModel", "futureBinding":true}})),
    );
    let out = inspect(&tree);
    let part = out
        .excluded_parts
        .iter()
        .find(|p| p.position.document.as_ref().unwrap().as_str() == WRAPPER)
        .unwrap();
    assert_eq!(part.refused_by, Some(codes::UNHANDLED_ELEMENT));
    let location = out
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNHANDLED_ELEMENT)
        .unwrap()
        .location
        .as_ref()
        .unwrap();
    assert_eq!(location.path, "/datasetReference/byPath");
    assert!(out.report_status.read);
}

#[test]
fn an_unread_query_is_not_published_as_partial_and_keeps_the_visual_layout() {
    let tree = seed();
    let mut doc = card();
    doc["visual"]["objects"] = json!({"title":[{"properties":{"text":literal("'A title'")}}]});
    for (member, value, reason) in [
        (
            "fieldParameters",
            json!([{"index":0, "parameterExpr":column("Region")}]),
            codes::UNSUPPORTED_CONSTRUCT,
        ),
        ("futureBinding", json!(true), codes::UNHANDLED_ELEMENT),
    ] {
        let mut variant = doc.clone();
        variant["visual"]["query"]["queryState"]["Values"][member] = value;
        put_visual(&tree, "first", "card-folder", &variant);
        let out = inspect(&tree);
        let visual = &out.pages[0].visuals[0];
        assert_eq!(visual.status.refused_by.as_ref(), Some(&reason));
        assert!(visual.query.is_none(), "{member}");
        assert!(visual.rectangle.is_some());
        assert_eq!(visual.formatting.len(), 1);
        assert!(out.diagnostics.iter().any(|d| {
            d.code == reason && d.location.as_ref().unwrap().path == "/visual/query/queryState"
        }));
        if member == "futureBinding" {
            assert_eq!(out.coverage.json.unhandled, 1);
        }
        counts_add_up(out.coverage.json);
    }
}

#[test]
fn filter_scopes_slots_typed_literals_and_unsupported_conditions_are_distinct() {
    let tree = filter_scopes();
    let report = inspect(&tree);
    assert!(report.report.filters[0].predicate.is_none());
    assert!(report.report.filters[0].refused_by.is_none());
    let Some(Predicate::In { values, .. }) = &report.pages[0].filters[0].predicate else {
        panic!("wanted a saved inclusion");
    };
    assert!(matches!(&values[0], Scalar::Text(t) if t.as_str() == "North's"));
    assert_eq!(
        values[1..],
        [Scalar::Integer(3), Scalar::Boolean(false), Scalar::Null]
    );
    assert_eq!(
        report.pages[0].visuals[0].filters[0].refused_by,
        Some(codes::UNSUPPORTED_CONSTRUCT)
    );
    let visual = &report.pages[0].visuals[0];
    assert!(!visual.status.read);
    assert_eq!(visual.status.refused_by, Some(codes::UNSUPPORTED_CONSTRUCT));
    assert_eq!(report.counts.not_read, 3);
    assert!(visual.query.is_some() && visual.rectangle.is_some());
    assert!(visual.filters[0].predicate.is_none());
    let finding = report
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNSUPPORTED_CONSTRUCT)
        .unwrap();
    assert_eq!(
        finding.location.as_ref().unwrap().path,
        "/filterConfig/filters/filter/Where/Condition/Not/Expression/Column"
    );
    assert_eq!(report.coverage.json.unhandled, 5);
    counts_add_up(report.coverage.json);
    assert_eq!(
        report.coverage.ignored_by_rule.editor_or_pane_presentation,
        1
    );

    let mut variant = card();
    let mut filter = saved_filter();
    filter["filter"]["Where"][0]["Target"] = json!([column("Channel")]);
    variant["filterConfig"] = json!({"filters":[filter]});
    put_visual(&tree, "first", "card-folder", &variant);
    let variant = inspect(&tree);
    let filter = &variant.pages[0].visuals[0].filters[0];
    assert!(filter.predicate.is_none());
    assert_eq!(filter.refused_by, Some(codes::UNSUPPORTED_CONSTRUCT));
}

#[test]
fn a_refused_filter_does_not_hide_other_filters_or_visual_layout() {
    let tree = seed();
    let mut doc = card();
    let mut unread = saved_filter();
    unread["name"] = json!("unread");
    unread["futurePredicate"] = json!(true);
    doc["filterConfig"] = json!({"filters":[false, unread, saved_filter()]});
    put_visual(&tree, "first", "card-folder", &doc);
    let out = inspect(&tree);
    let visual = &out.pages[0].visuals[0];
    assert_eq!(visual.status.refused_by, Some(codes::INVALID_VALUE));
    assert!(visual.query.is_some());
    assert!(visual.rectangle.is_some());
    assert_eq!(visual.filters.len(), 2);
    assert_eq!(visual.filters[0].refused_by, Some(codes::UNHANDLED_ELEMENT));
    assert!(visual.filters[0].predicate.is_none());
    assert!(visual.filters[1].predicate.is_some());
    counts_add_up(out.coverage.json);
}

#[test]
fn grouped_layout_and_reference_refusals_preserve_other_containers() {
    let tree = grouped_layout();
    let out = inspect(&tree);
    let vs = &out.pages[0].visuals;
    assert_eq!(
        vs.iter()
            .map(|v| v.name.as_ref().unwrap().as_str())
            .collect::<Vec<_>>(),
        ["outer", "inner", "card", "text"]
    );
    assert_eq!(vs[2].rectangle.as_ref().unwrap().tab_order, Some(9.0));
    assert_eq!(vs[2].hidden, Some(true));
    assert_eq!(vs[2].rectangle.as_ref().unwrap().x, 1.5);
    assert_eq!(out.counts.groups, 2);

    put_visual(&tree, "first", "outer", &group("outer", Some("inner")));
    put_visual(&tree, "first", "duplicate", &card());
    put_visual(
        &tree,
        "first",
        "independent",
        &visual("independent", json!({"visualType":"card"})),
    );
    let mut v = card();
    v["name"] = json!("text");
    v["position"]["tabOrder"] = json!(1);
    v["isHidden"] = json!(true);
    v["parentGroupName"] = json!("missing");
    put_visual(&tree, "first", "other", &v);
    let out = inspect(&tree);
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == codes::CYCLIC_GROUP)
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == codes::DUPLICATE_IDENTITY)
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == codes::DANGLING_REFERENCE)
    );
    assert_eq!(out.pages[0].visuals.len(), 6);
    assert_eq!(out.counts.visuals, 1);
}

#[test]
fn literal_visuals_and_local_theme_reference_the_registered_payloads_only() {
    let tree = literal_visuals();
    let bitmap = fs::read(tree.root().join(STATIC).join("pixel.png")).unwrap();
    let out = inspect(&tree);
    let mut expected_digest = String::new();
    for byte in Sha256::digest(&bitmap) {
        write!(expected_digest, "{byte:02x}").unwrap();
    }
    assert_eq!(
        serde_json::to_value(out.report.resources[0].payload.as_ref().unwrap()).unwrap(),
        json!({
            "sha256": expected_digest,
            "bytes": bitmap.len(),
            "mediaType": "image/png"
        })
    );
    assert_eq!(
        strings(out.report.themes[1].palette.as_ref().unwrap()),
        ["#12AB34", "#ABCDEF"]
    );
    assert_eq!(
        out.report.themes[1].display_name.as_ref().unwrap().as_str(),
        "Palette"
    );
    assert!(out.report.themes[0].palette.is_none());
    let visual = &out.pages[0].visuals;
    assert!(matches!(&visual[1].content, Some(Content::Text(t))
        if t.len() == 2 && strings(&t[0]) == ["Example", " text"]
            && strings(&t[1]) == ["Second paragraph"]));
    assert!(matches!(&visual[2].content, Some(Content::Image(r)) if r.item.as_str() == "Raster"));
    assert!(matches!(&visual[3].content, Some(Content::Shape(t)) if t.as_str() == "rectangle"));
    assert!(visual[1..].iter().all(|v| v.query.is_none()));
    assert_eq!(visual[2].formatting[0].property, "text");
    assert_eq!(out.coverage.ignored_by_rule.unused_payload, 1);

    let mut report: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    report["resourcePackages"][0]["items"][0]["path"] = json!("../pixel.png");
    tree.json(REPORT, &report);
    tree.json(
        &format!("{STATIC}/Palette.json"),
        &json!({"name": "Name only"}),
    );
    let refused = inspect(&tree);
    assert_eq!(
        refused.pages[0].visuals[2].status.refused_by,
        Some(codes::UNSAFE_PATH)
    );
    assert!(refused.report_status.read);
    assert_eq!(
        refused.report.resources[0].status.refused_by,
        Some(codes::UNSAFE_PATH)
    );
    assert!(refused.pages[0].visuals[0].status.read);
    assert_eq!(
        refused.report.themes[1]
            .display_name
            .as_ref()
            .unwrap()
            .as_str(),
        "Name only"
    );
    assert!(refused.report.themes[1].palette.is_none());
}

#[test]
fn overbound_resource_paths_refuse_only_the_item_and_its_reference() {
    for (stem, bound, limits) in [
        (
            "d/".repeat(16) + "asset",
            Bound::PathDepth,
            Limits::default(),
        ),
        (
            "a".repeat(125),
            Bound::PathBytes,
            Limits {
                max_path_bytes: 120,
                ..Limits::default()
            },
        ),
    ] {
        for (index, file, extension) in [(0, "pixel.png", "png"), (1, "Palette.json", "json")] {
            let tree = literal_visuals();
            let relative = format!("{stem}.{extension}");
            let payload = fs::read(tree.root().join(STATIC).join(file)).unwrap();
            tree.bytes(&format!("{STATIC}/{relative}"), &payload);
            let mut doc: Value =
                serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
            doc["resourcePackages"][0]["items"][index]["path"] = json!(relative);
            tree.json(REPORT, &doc);

            let opened = open_inventory_with(tree.root(), Entry::Project, limits);
            assert!(
                opened.is_ok(),
                "an overbound resource must not end the report read: {bound:?}"
            );
            let out = opened.unwrap();
            assert!(out.report_status.read);
            assert!(out.report.resources[1 - index].status.read);
            assert_eq!(
                out.report.resources[index].status.refused_by,
                Some(codes::READ_LIMIT)
            );
            let visual = &out.pages[0].visuals[2];
            let theme = &out.report.themes[1];
            let (refused, independent) = if index == 0 {
                (&visual.status, &theme.status)
            } else {
                (&theme.status, &visual.status)
            };
            assert_eq!(refused.refused_by, Some(codes::READ_LIMIT));
            assert!(independent.read);
            assert!(out.limit_refusals.iter().any(|entry| {
                entry.limit.bound == bound
                    && entry
                        .position
                        .as_ref()
                        .is_some_and(|position| position.path == "/resourcePackages/items")
            }));
        }
    }
}

#[test]
fn a_theme_reference_uses_the_registered_json_path_even_for_an_image_item() {
    let tree = literal_visuals();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    doc["resourcePackages"][0]["items"][1]["type"] = json!("Image");
    doc["resourcePackages"][0]["items"][1]["path"] = json!("theme-data.JSON");
    tree.json(REPORT, &doc);
    let path = format!("{STATIC}/theme-data.JSON");
    tree.json(
        &path,
        &json!({"name": "Local palette", "dataColors": ["#123456"]}),
    );
    let out = inspect(&tree);
    assert!(out.report_status.read);
    assert!(out.report.themes[1].status.read);
    assert_eq!(
        strings(out.report.themes[1].palette.as_ref().unwrap()),
        ["#123456"]
    );
    assert_eq!(out.report.resources[1].kind.as_deref(), Some("Image"));
    assert!(out.report.resources[1].payload.is_none());
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == codes::DANGLING_REFERENCE)
    );

    fs::remove_file(tree.root().join(&path)).unwrap();
    let out = inspect(&tree);
    assert!(out.report_status.read);
    let unresolved = &out.report.themes[1];
    assert_eq!(unresolved.name.as_str(), "Palette.json");
    assert!(unresolved.palette.is_none());
    assert!(!unresolved.status.read);
    assert_eq!(unresolved.status.refused_by, Some(codes::PART_UNAVAILABLE));
    assert_eq!(
        unresolved.status.refused_by,
        out.report.resources[1].status.refused_by
    );
    let location = out
        .diagnostics
        .iter()
        .find(|d| d.code == codes::PART_UNAVAILABLE)
        .unwrap()
        .location
        .as_ref()
        .unwrap();
    assert_eq!(location.document.as_ref().unwrap().as_str(), path);
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == codes::DANGLING_REFERENCE)
    );
    assert_eq!(out.counts.not_read, 3);
}

#[test]
fn theme_and_image_references_inherit_refused_registration_codes() {
    let tree = literal_visuals();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    for item in doc["resourcePackages"][0]["items"].as_array_mut().unwrap() {
        item["path"] = json!(false);
    }
    tree.json(REPORT, &doc);

    let out = inspect(&tree);
    let image = &out.pages[0].visuals[2];
    let theme = &out.report.themes[1];
    assert!(out.report_status.read);
    assert!(!image.status.read && !theme.status.read);
    for refusal in [
        &out.report.resources[0].status,
        &out.report.resources[1].status,
        &image.status,
        &theme.status,
    ] {
        assert_eq!(refusal.refused_by, Some(codes::INVALID_VALUE));
    }
    assert_eq!(out.counts.not_read, 5);
    let findings: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::INVALID_VALUE)
        .collect();
    assert_eq!(findings.len(), 2);
    assert!(
        findings
            .iter()
            .all(|d| { d.location.as_ref().unwrap().path == "/resourcePackages/items/path" })
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == codes::DANGLING_REFERENCE)
    );
    counts_add_up(out.coverage.parts);
}

#[test]
fn an_unreferenced_json_image_is_an_unused_payload() {
    let tree = literal_visuals();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    doc["resourcePackages"][0]["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"Unused JSON","type":"Image","path":"unused.JSON"}));
    tree.json(REPORT, &doc);
    let path = format!("{STATIC}/unused.JSON");
    tree.json(&path, &json!({"name":"Unused","dataColors":["#123456"]}));

    let out = inspect(&tree);
    assert!(out.report.resources[2].status.read);
    assert!(out.report.resources[2].payload.is_none());
    let unused = out
        .excluded_parts
        .iter()
        .find(|p| {
            p.position
                .document
                .as_ref()
                .is_some_and(|document| document.as_str() == path)
        })
        .unwrap();
    assert!(matches!(unused.ignored_by, Some(Ignore::UnusedPayload)));
    assert!(unused.refused_by.is_none());
}

#[test]
fn a_png_image_refuses_its_theme_reference_without_losing_the_image() {
    let tree = literal_visuals();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    doc["themeCollection"]["customTheme"]["name"] = json!("Raster");
    tree.json(REPORT, &doc);

    let out = inspect(&tree);
    let theme = &out.report.themes[1];
    assert!(out.report_status.read);
    assert!(out.report.resources[0].status.read && out.report.resources[0].payload.is_some());
    assert!(out.pages[0].visuals[2].status.read);
    assert!(!theme.status.read && theme.palette.is_none());
    assert_eq!(theme.status.refused_by, Some(codes::DANGLING_REFERENCE));
    assert!(out.diagnostics.iter().any(|d| {
        d.code == codes::DANGLING_REFERENCE
            && d.location.as_ref().unwrap().path == "/themeCollection/customTheme/name"
    }));
}

#[test]
fn a_shared_json_image_refused_by_a_visual_is_not_read_as_a_theme() {
    let tree = literal_visuals();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    doc["resourcePackages"][0]["items"][0]["path"] = json!("Palette.json");
    doc["themeCollection"]["customTheme"]["name"] = json!("Raster");
    tree.json(REPORT, &doc);

    let out = inspect(&tree);
    let theme = &out.report.themes[1];
    assert!(out.report_status.read);
    assert!(!theme.status.read && theme.palette.is_none());
    for status in [
        &out.report.resources[0].status,
        &out.pages[0].visuals[2].status,
        &theme.status,
    ] {
        assert_eq!(status.refused_by, Some(codes::UNSUPPORTED_CONSTRUCT));
    }
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == codes::DANGLING_REFERENCE)
    );
}

#[test]
fn a_reused_theme_path_refuses_only_the_second_reference() {
    for distinct_items in [false, true] {
        let tree = literal_visuals();
        let mut doc: Value =
            serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
        doc["themeCollection"]["baseTheme"] = doc["themeCollection"]["customTheme"].clone();
        if distinct_items {
            doc["resourcePackages"][0]["items"]
                .as_array_mut()
                .unwrap()
                .push(
                    json!({"name":"Alternate palette","type":"CustomTheme","path":"Palette.json"}),
                );
            doc["themeCollection"]["customTheme"]["name"] = json!("Alternate palette");
        }
        tree.json(REPORT, &doc);
        let out = inspect(&tree);
        assert!(out.report_status.read);
        assert!(out.report.resources.iter().all(|r| r.status.read));
        assert_eq!(out.report.themes.len(), 2);
        let (first, second) = (&out.report.themes[0], &out.report.themes[1]);
        assert!(first.status.read && first.palette.is_some());
        assert!(!second.status.read && second.palette.is_none());
        assert_eq!(second.status.refused_by, Some(codes::DUPLICATE_IDENTITY));
        assert_eq!(out.counts.not_read, 2);
        assert!(out.diagnostics.iter().any(|d| {
            d.code == codes::DUPLICATE_IDENTITY
                && d.location.as_ref().unwrap().path == "/themeCollection/customTheme/name"
        }));
    }
}

#[test]
fn an_unlisted_shape_name_keeps_the_visual_read_without_retaining_the_value() {
    let tree = seed();
    put_visual(
        &tree,
        "first",
        "card-folder",
        &visual(
            "shape",
            json!({
                "visualType":"shape",
                "objects":{"shape":[{"properties":{"tileShape":literal("'unlisted'")}}]}
            }),
        ),
    );
    let out = inspect(&tree);
    let shape = &out.pages[0].visuals[0];
    assert!(shape.status.read);
    assert_eq!(
        serde_json::to_value(&shape.content).unwrap(),
        json!({"kind":"undecided", "value":"shape.tileShape"})
    );
    assert!(
        out.diagnostics
            .iter()
            .all(|d| { d.location.as_ref().unwrap().document != shape.status.position.document })
    );
    assert_eq!(out.counts.undecided, 1);
}

#[test]
fn an_unregistered_image_url_is_refused_at_the_property() {
    let tree = seed();
    put_visual(
        &tree,
        "first",
        "image",
        &visual(
            "picture",
            json!({"visualType":"image", "objects":{"general":[{"properties":{
                "imageUrl":literal("'https://example.invalid/path'")
            }}]}}),
        ),
    );
    let out = inspect(&tree);
    let image = out.pages[0].visuals.last().unwrap();
    assert!(image.status.read);
    assert!(image.content.is_none());
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNSUPPORTED_CONSTRUCT)
        .unwrap();
    assert_eq!(
        diagnostic.location.as_ref().unwrap().path,
        "/visual/objects/general/imageUrl"
    );
}

#[test]
fn a_button_keeps_its_icon_shape_as_formatting_not_as_a_shape_visual() {
    let tree = seed();
    let mut button = visual(
        "button",
        json!({"visualType":"actionButton", "objects":{
            "icon":[{"properties":{"shapeType":literal("'arrow'")}}],
            "section":[{"properties":{"verticalAlignment":literal("'middle'")}}]
        }}),
    );
    put_visual(&tree, "first", "button", &button);
    let out = inspect(&tree);
    let icon = &out.pages[0].visuals[0];
    assert!(icon.status.read);
    assert!(icon.content.is_none());
    assert_eq!(icon.formatting[0].object, "section");
    assert_eq!(icon.formatting[1].object, "icon");
    assert_eq!(icon.formatting[1].property, "shapeType");
    assert!(matches!(&icon.formatting[1].value, Scalar::Text(t) if t.as_str() == "arrow"));

    button["visual"]["objects"]["icon"][0]["properties"] = json!({"tileShape":literal("'arrow'")});
    put_visual(&tree, "first", "button", &button);
    let out = inspect(&tree);
    let icon = &out.pages[0].visuals[0];
    assert!(icon.status.read);
    assert!(out.diagnostics.iter().any(|d| {
        d.code == codes::UNHANDLED_ELEMENT
            && d.location.as_ref().unwrap().path == "/visual/objects/icon"
    }));
    assert!(icon.formatting.iter().all(|f| f.object != "icon"));
}

#[test]
fn a_theme_keeps_schema_valid_colors_and_diagnoses_invalid_entries() {
    let tree = seed();
    let path = format!("{STATIC}/Palette.json");
    tree.json(
        REPORT,
        &json!({"$schema": schema("report", "3.3.0"),
        "themeCollection":{"customTheme":{"name":"Palette.json","type":"RegisteredResources",
            "reportVersionAtImport":{"visual":"2.8.0","page":"2.1.0","report":"3.3.0"}}},
        "resourcePackages":[{"name":"RegisteredResources","type":"RegisteredResources","items":[
            {"name":"Palette.json","type":"CustomTheme","path":"Palette.json"}
        ]}]}),
    );
    let theme = br##"{"name":"Palette","dataColors":["#aBc","#1234",42,"#123456","#0123ABCD"]}"##;
    tree.bytes(&path, theme);
    let out = inspect(&tree);
    let kept = &out.report.themes[0];
    assert_eq!(kept.display_name.as_deref(), Some("Palette"));
    assert_eq!(
        strings(kept.palette.as_ref().unwrap()),
        ["#aBc", "#123456", "#0123ABCD"]
    );
    assert!(
        out.excluded_parts
            .iter()
            .all(|part| { part.position.document.as_ref().unwrap().as_str() != path })
    );
    let refused: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::INVALID_VALUE)
        .map(|d| {
            let location = d.location.as_ref().unwrap();
            assert_eq!(location.document.as_ref().unwrap().as_str(), path);
            assert_eq!(location.path, "/dataColors");
            &theme[location.span.start as usize..location.span.end as usize]
        })
        .collect();
    assert_eq!(refused, [b"\"#1234\"".as_slice(), b"42".as_slice()]);
    assert_eq!(out.coverage.json.unhandled, 2);

    tree.json(&path, &json!({"name":"Palette", "dataColors": "#aBc"}));
    let out = inspect(&tree);
    assert_eq!(
        out.report.themes[0].display_name.as_deref(),
        Some("Palette")
    );
    assert!(out.report.themes[0].palette.is_none());
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == codes::INVALID_VALUE)
    );
    counts_add_up(out.coverage.json);
}

#[test]
fn selector_sync_requires_an_explicit_group_and_keeps_saved_selection() {
    let tree = selector_sync();
    let out = inspect(&tree);
    let first = &out.pages[0].visuals[1];
    let second = &out.pages[1].visuals[1];
    assert_eq!(
        first.sync.as_ref().unwrap().name,
        second.sync.as_ref().unwrap().name
    );
    assert_eq!(second.sync.as_ref().unwrap().field_changes, Some(false));
    assert!(second.filters[0].predicate.is_some());
    assert_eq!(out.pages[0].interactions[0].kind.as_str(), "NoFilter");
    assert!(out.pages[0].interactions[0].resolved);
    assert!(out.pages[1].interactions.is_empty());
}

#[test]
fn navigation_bookmarks_and_explicit_page_bindings_resolve_locally() {
    let tree = navigation_bookmarks();
    let out = inspect(&tree);
    assert_eq!(out.bookmark_order[0].children[0].name.as_str(), "bookmark");
    assert!(out.bookmarks[0].status.read);
    assert_eq!(out.bookmarks[0].options.suppress_data, Some(true));
    assert_eq!(
        out.pages[0].binding.as_ref().unwrap().parameters[0]
            .field
            .as_ref()
            .unwrap()
            .name
            .as_str(),
        "Region"
    );
    let actions: Vec<_> = out.pages[1]
        .visuals
        .iter()
        .filter_map(|v| v.action.as_ref())
        .collect();
    assert_eq!(
        actions.iter().map(|a| a.kind).collect::<Vec<_>>(),
        [ActionKind::Bookmark, ActionKind::Page, ActionKind::Url]
    );
    assert_eq!(actions[1].target.as_ref().unwrap().as_str(), "tooltip");
    assert!(actions.iter().all(|a| a.enabled == Some(false)));
    assert_eq!(out.diagnostics.len(), 3);
}

#[test]
fn a_visual_link_type_must_be_a_direct_quoted_literal() {
    let tree = seed();
    for (name, value) in [
        ("direct", literal("'Back'")),
        ("bare", literal("Back")),
        ("color", json!({"solid":{"color":literal("'Back'")}})),
    ] {
        put_visual(
            &tree,
            "first",
            name,
            &visual(
                name,
                json!({"visualType":"actionButton", "visualContainerObjects":{
                    "visualLink":[{"properties":{"type":value}}]
                }}),
            ),
        );
    }
    let out = inspect(&tree);
    let find = |name| {
        out.pages[0]
            .visuals
            .iter()
            .find(|v| v.name.as_deref() == Some(name))
            .unwrap()
    };
    assert_eq!(
        find("direct").action.as_ref().map(|a| a.kind),
        Some(ActionKind::Back)
    );
    for name in ["bare", "color"] {
        assert!(find(name).action.is_none());
        assert!(find(name).status.read);
    }
    assert_eq!(
        out.diagnostics
            .iter()
            .filter(|d| d.location.as_ref().unwrap().path
                == "/visual/visualContainerObjects/visualLink/type")
            .count(),
        2
    );
}

#[test]
fn a_visual_tooltip_does_not_require_a_type() {
    let tree = seed();
    put_visual(
        &tree,
        "first",
        "tooltip-without-type",
        &visual(
            "tooltip-without-type",
            json!({"visualType":"card", "visualContainerObjects":{"visualTooltip":[
                {"properties":{"show":literal("false"), "section":literal("'details'")}}
            ]}}),
        ),
    );
    let out = inspect(&tree);
    let visual = out.pages[0]
        .visuals
        .iter()
        .find(|v| v.name.as_deref() == Some("tooltip-without-type"))
        .unwrap();
    assert!(visual.status.read);
    assert!(visual.action.is_none());
    let findings: Vec<_> = out
        .diagnostics
        .iter()
        .filter_map(|d| {
            let loc = d.location.as_ref()?;
            (loc.document == visual.status.position.document)
                .then_some((&d.code, loc.path.as_str()))
        })
        .collect();
    assert_eq!(findings.len(), 2, "{findings:?}");
    for path in [
        "/visual/visualContainerObjects/visualTooltip/properties/show",
        "/visual/visualContainerObjects/visualTooltip/properties/section",
    ] {
        assert!(
            findings.contains(&(&codes::UNSUPPORTED_CONSTRUCT, path)),
            "{findings:?}"
        );
    }
}

#[test]
fn a_canvas_tooltip_resolves_a_page_and_unrecognized_tooltip_types_do_not() {
    let tree = seed();
    let mut target = page("details", "Details");
    target["type"] = json!("Tooltip");
    put_page(&tree, "second", &target);
    for (name, kind) in [("current", "'Canvas'"), ("unrecognized", "'ReportPage'")] {
        put_visual(
            &tree,
            "first",
            name,
            &visual(
                name,
                json!({"visualType":"card", "visualContainerObjects":{"visualTooltip":[
                    {"properties":{"type":literal(kind), "show":literal("true"),
                        "section":literal("'details'")}}
                ]}}),
            ),
        );
    }
    let out = inspect(&tree);
    let source = out
        .pages
        .iter()
        .find(|p| p.name.as_deref() == Some("home"))
        .unwrap();
    let find = |name| {
        source
            .visuals
            .iter()
            .find(|v| v.name.as_deref() == Some(name))
            .unwrap()
    };
    let current = find("current");
    assert!(current.status.read);
    let action = current.action.as_ref().unwrap();
    assert_eq!(action.kind, ActionKind::Tooltip);
    assert_eq!(action.target.as_deref(), Some("details"));
    assert!(find("unrecognized").action.is_none());
    assert!(find("unrecognized").status.read);
    assert!(out.diagnostics.iter().any(|d| {
        d.code == codes::UNHANDLED_ELEMENT
            && d.location.as_ref().unwrap().path
                == "/visual/visualContainerObjects/visualTooltip/type"
    }));
}

#[test]
fn an_unrecognized_paragraph_member_does_not_become_known_formatting() {
    let tree = seed();
    put_visual(
        &tree,
        "first",
        "text",
        &visual(
            "text",
            json!({"visualType":"textbox","objects":{"general":[{"properties":{
                "paragraphs":[{"textRuns":[{"value":"Example"}],"listType":"example"}]
            }}]}}),
        ),
    );
    let out = inspect(&tree);
    let text = out.pages[0]
        .visuals
        .iter()
        .find(|v| v.name.as_deref() == Some("text"))
        .unwrap();
    assert!(text.status.read);
    assert!(matches!(&text.content, Some(Content::Text(t)) if strings(&t[0]) == ["Example"]));
    assert!(out.diagnostics.iter().any(|d| {
        d.code == codes::UNHANDLED_ELEMENT
            && d.location.as_ref().unwrap().path == "/visual/objects/general/paragraphs"
    }));
}

#[test]
fn a_known_unmapped_visual_is_not_reported_as_an_unknown_visual() {
    let tree = seed();
    put_visual(
        &tree,
        "first",
        "other",
        &visual("other", json!({"visualType":"card"})),
    );
    let before = inspect(&tree).coverage.json;
    for (kind, code) in [
        ("azureMap", codes::UNSUPPORTED_CONSTRUCT),
        ("inventedType", codes::UNKNOWN_VISUAL),
    ] {
        put_visual(
            &tree,
            "first",
            "other",
            &visual("other", json!({"visualType":kind})),
        );
        let out = inspect(&tree);
        let other = out.pages[0].visuals.last().unwrap();
        assert_eq!(other.status.refused_by.as_ref(), Some(&code));
        assert_eq!(other.name.as_deref(), Some("other"));
        assert!(other.rectangle.is_some());
        assert!(other.query.is_none());
        assert!(out.pages[0].visuals[0].status.read);
        assert_eq!(out.coverage.json.total, before.total);
        assert_eq!(out.coverage.json.unhandled, before.unhandled + 2);
        assert_eq!(out.coverage.json.consumed, before.consumed - 2);
        counts_add_up(out.coverage.json);
    }
}

#[test]
fn an_unmapped_filter_category_blocks_a_saved_condition_not_an_empty_slot() {
    let tree = seed();
    let mut doc = card();
    let mut filter = saved_filter();
    filter["type"] = json!("TopN");
    let mut slot = filter.clone();
    slot.as_object_mut().unwrap().remove("filter");
    doc["filterConfig"] = json!({"filters":[slot]});
    put_visual(&tree, "first", "card-folder", &doc);
    let out = inspect(&tree);
    let visual = &out.pages[0].visuals[0];
    assert!(visual.status.read);
    assert!(visual.filters[0].field.is_some());
    assert!(visual.filters[0].refused_by.is_none());

    doc["filterConfig"]["filters"][0] = filter;
    put_visual(&tree, "first", "card-folder", &doc);
    let out = inspect(&tree);
    let visual = &out.pages[0].visuals[0];
    assert!(!visual.status.read);
    assert!(visual.filters[0].predicate.is_none());
    assert_eq!(
        visual.filters[0].refused_by,
        Some(codes::UNSUPPORTED_CONSTRUCT)
    );
    assert!(out.diagnostics.iter().any(|d| {
        d.code == codes::UNSUPPORTED_CONSTRUCT
            && d.location.as_ref().unwrap().path == "/filterConfig/filters/type"
    }));
}

#[test]
fn host_settings_and_refused_resources_do_not_refuse_the_report() {
    let tree = literal_visuals();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    doc["settings"] = json!({
        "exportDataMode":"None", "useEnhancedTooltips":true, "defaultDrillFilterOtherVisuals":true
    });
    let items = doc["resourcePackages"][0]["items"].as_array_mut().unwrap();
    items.insert(
        0,
        json!({"name":"Example map","type":"ShapeMap","path":"map.json"}),
    );
    items.insert(
        1,
        json!({"name":"Future asset","type":"FutureResource","path":"other.txt"}),
    );
    items.insert(
        2,
        json!({"name":"Broken raster","type":"Image","path":false}),
    );
    items.insert(3, json!(false));
    tree.json(REPORT, &doc);
    let path = format!("{STATIC}/Palette.json");
    tree.json(
        &path,
        &json!({"name":"Palette","dataColors":["#123456"],"accent":"#654321"}),
    );
    let out = inspect(&tree);
    assert!(out.report_status.read);
    assert_eq!(out.report_status.refused_by, None);
    assert_eq!(out.report.default_drill_filter_other_visuals, Some(true));
    assert_eq!(out.counts.not_read, 5);
    assert_eq!(out.report.resources.len(), 6);
    for (item, code) in out.report.resources[..4].iter().zip([
        codes::UNSUPPORTED_CONSTRUCT,
        codes::UNHANDLED_ELEMENT,
        codes::INVALID_VALUE,
        codes::INVALID_VALUE,
    ]) {
        assert!(!item.status.read);
        assert_eq!(item.status.refused_by, Some(code));
        assert_eq!(item.status.position.path, "/resourcePackages/items");
        assert!(item.payload.is_none());
    }
    assert_eq!(
        out.report.resources[2].name.as_deref(),
        Some("Broken raster")
    );
    assert!(out.report.resources[2].path.is_none());
    assert!(out.report.resources[4].status.read && out.report.resources[4].payload.is_some());
    assert!(out.report.resources[5].status.read);
    let theme_document = |loc: &rfm_ir::SourceLocation| {
        loc.document
            .as_ref()
            .is_some_and(|doc| doc.as_str() == path)
    };
    assert!(
        !out.excluded_parts
            .iter()
            .any(|part| theme_document(&part.position))
    );
    let finding = out
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::UNSUPPORTED_CONSTRUCT)
        .filter_map(|d| d.location.as_ref())
        .find(|loc| theme_document(loc))
        .unwrap();
    let bytes = fs::read(tree.root().join(path)).unwrap();
    assert_eq!(
        &bytes[finding.span.start as usize..finding.span.end as usize],
        b"\"#654321\""
    );
    assert_eq!(
        strings(out.report.themes[1].palette.as_ref().unwrap()),
        ["#123456"]
    );
    for path in [
        "/settings/exportDataMode",
        "/settings/useEnhancedTooltips",
        "/resourcePackages/items/type",
        "",
    ] {
        assert!(out.diagnostics.iter().any(|d| {
            d.code == codes::UNSUPPORTED_CONSTRUCT && d.location.as_ref().unwrap().path == path
        }));
    }
    counts_add_up(out.coverage.json);
}

#[test]
fn report_settings_retain_explicit_values_and_diagnose_unknown_members() {
    let tree = seed();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    let settings = json!({
        "defaultDisplayUnitsToNone": true,
        "defaultFilterActionIsDataFilter": false,
        "useDefaultAggregateDisplayName": true,
        "isPersistentUserStateDisabled": false,
        "locale": "en-US",
        "fieldParameterReportSettings": {"skipHierarchyLevelPersistence": false}
    });
    let slow = json!({
        "isCrossHighlightingDisabled": false,
        "isSlicerSelectionsButtonEnabled": true,
        "isFilterSelectionsButtonEnabled": false,
        "isFieldWellButtonEnabled": true,
        "isApplyAllButtonEnabled": false
    });
    let before = inspect(&tree).coverage.json;
    doc["settings"] = settings.clone();
    doc["slowDataSourceSettings"] = slow.clone();
    doc["settings"]["futureSetting"] = json!(true);
    doc["settings"]["fieldParameterReportSettings"]["futureParameterSetting"] = json!(false);
    doc["slowDataSourceSettings"]["futureSlowSetting"] = json!(true);
    tree.json(REPORT, &doc);
    let out = inspect(&tree);
    assert!(out.report_status.read);
    assert_eq!(out.counts.not_read, 1);
    let read = serde_json::to_value(&out.report).unwrap();
    for (key, value) in settings.as_object().unwrap() {
        assert_eq!(&read[key], value);
    }
    assert_eq!(read["slowDataSourceSettings"], slow);
    for path in [
        "/settings",
        "/settings/fieldParameterReportSettings",
        "/slowDataSourceSettings",
    ] {
        assert!(out.diagnostics.iter().any(|d| {
            d.code == codes::UNHANDLED_ELEMENT && d.location.as_ref().unwrap().path == path
        }));
    }
    assert_eq!(out.coverage.json.unhandled, before.unhandled + 3);
    counts_add_up(out.coverage.json);
}

#[test]
fn invalid_report_settings_refuse_only_their_own_values() {
    let tree = literal_visuals();
    let mut doc: Value =
        serde_json::from_slice(&fs::read(tree.root().join(REPORT)).unwrap()).unwrap();
    doc["filterConfig"] = json!({"filters": [saved_filter()]});
    doc["settings"] = json!({
        "locale": "en-US",
        "defaultDisplayUnitsToNone": true,
        "defaultFilterActionIsDataFilter": false,
        "fieldParameterReportSettings": {"skipHierarchyLevelPersistence": true}
    });
    doc["slowDataSourceSettings"] = json!({
        "isCrossHighlightingDisabled": false,
        "isSlicerSelectionsButtonEnabled": true
    });
    let exercise = |doc: &Value, paths: &[&str]| {
        tree.json(REPORT, doc);
        let out = inspect(&tree);
        assert!(out.report_status.read);
        assert!(out.report.filters[0].predicate.is_some());
        assert!(out.report.resources[0].payload.is_some());
        assert!(out.report.themes[1].palette.is_some());
        assert_eq!(out.counts.not_read, 1);
        let findings: Vec<_> = out
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::INVALID_VALUE)
            .map(|d| d.location.as_ref().unwrap().path.as_str())
            .collect();
        assert_eq!(findings.len(), paths.len());
        assert!(paths.iter().all(|path| findings.contains(path)));
        counts_add_up(out.coverage.json);
        out
    };
    let valid = doc.clone();
    let before = exercise(&doc, &[]).coverage.json;
    let paths = [
        "/settings/locale",
        "/settings/defaultDisplayUnitsToNone",
        "/settings/fieldParameterReportSettings/skipHierarchyLevelPersistence",
        "/slowDataSourceSettings/isCrossHighlightingDisabled",
    ];
    for (path, value) in paths
        .iter()
        .zip([json!(5), json!("true"), json!(1), json!("false")])
    {
        *doc.pointer_mut(path).unwrap() = value;
    }
    let out = exercise(&doc, &paths);
    assert_eq!(out.coverage.json.unhandled, before.unhandled + 4);
    assert_eq!(out.coverage.json.consumed, before.consumed - 4);
    assert_eq!(out.report.default_filter_action_is_data_filter, Some(false));
    assert!(out.report.locale.is_none() && out.report.default_display_units_to_none.is_none());
    assert_eq!(
        out.report
            .field_parameter_report_settings
            .unwrap()
            .skip_hierarchy_level_persistence,
        None
    );
    let slow = out.report.slow_data_source_settings.unwrap();
    assert_eq!(slow.is_slicer_selections_button_enabled, Some(true));
    assert_eq!(slow.is_cross_highlighting_disabled, None);

    doc = valid;
    doc["settings"]["fieldParameterReportSettings"] = json!(false);
    doc["slowDataSourceSettings"] = json!(42);
    let out = exercise(
        &doc,
        &[
            "/settings/fieldParameterReportSettings",
            "/slowDataSourceSettings",
        ],
    );
    assert_eq!(out.report.locale.as_deref(), Some("en-US"));
    assert!(out.report.field_parameter_report_settings.is_none());
    assert!(out.report.slow_data_source_settings.is_none());
    doc["settings"] = json!([]);
    assert!(
        exercise(&doc, &["/settings", "/slowDataSourceSettings"])
            .report
            .locale
            .is_none()
    );
}

#[test]
fn a_bookmark_action_resolves_even_when_the_bookmark_itself_is_refused() {
    let tree = seed();
    tree.json(
        &format!("{BOOKMARKS}/page.bookmark.json"),
        &json!({"$schema":schema("bookmark","2.1.0"), "name":"bookmark", "displayName":"Saved page",
            "explorationState":{"version":"1.3", "activeSection":"missing-page","sections":{}}}),
    );
    for (name, target) in [
        ("existing-target", "'bookmark'"),
        ("missing-target", "'absent'"),
    ] {
        put_visual(
            &tree,
            "first",
            name,
            &visual(
                name,
                json!({"visualType":"actionButton",
                "visualContainerObjects":{"visualLink":[{"properties":{
                    "type":literal("'Bookmark'"), "bookmark":literal(target)
                }}]}}),
            ),
        );
    }
    let out = inspect(&tree);
    assert_eq!(
        out.bookmarks[0].status.refused_by,
        Some(codes::DANGLING_REFERENCE)
    );
    let find = |name| {
        out.pages[0]
            .visuals
            .iter()
            .find(|v| v.name.as_deref() == Some(name))
            .unwrap()
    };
    assert!(find("existing-target").status.read);
    assert_eq!(
        find("missing-target").status.refused_by,
        Some(codes::DANGLING_REFERENCE)
    );
    assert_eq!(
        out.diagnostics
            .iter()
            .filter(|d| d.code == codes::DANGLING_REFERENCE)
            .count(),
        2
    );
}

#[test]
fn extension_expression_is_opaque_and_editor_parts_are_not_parsed() {
    let tree = report_extensions();
    let before = inspect(&tree);
    tree.bytes(
        &format!("{PAGES}/first/visuals/card-folder/mobile.json"),
        b"not JSON",
    );
    tree.bytes("Example.Report/.pbi/cache.abf", b"not read");
    let out = inspect(&tree);
    assert_eq!(out.extensions[0].expression.as_str(), "1 +\n2");
    assert_eq!(out.extensions[0].extension.as_str(), "Local");
    assert_eq!(out.coverage.json.generic, 1);
    assert_eq!(out.coverage.ignored_by_rule.mobile_layout, 1);
    assert_eq!(out.coverage.ignored_by_rule.editor_state, 1);
    assert_eq!(out.source.content_key, before.source.content_key);
}

#[test]
fn leaf_refusals_are_partial_and_keep_discovered_objects_and_counts() {
    let tree = leaf_refusals();
    let out = inspect(&tree);
    assert_eq!(out.pages[0].visuals.len(), 7);
    let vs = &out.pages[0].visuals;
    let unknown = vs
        .iter()
        .find(|v| {
            v.visual_type
                .as_ref()
                .is_some_and(|t| t.as_str() == "inventedType")
        })
        .unwrap();
    assert_eq!(unknown.status.refused_by, Some(codes::UNKNOWN_VISUAL));
    assert!(unknown.rectangle.is_some());
    let future_key = vs
        .iter()
        .find(|v| v.name.as_deref() == Some("future-key"))
        .unwrap();
    assert!(future_key.status.read);
    assert_eq!(out.counts.visuals, 2);
    assert_eq!(out.counts.not_read, 6);
    assert_eq!(out.coverage.unscanned, 6);
    for code in [
        codes::PART_UNAVAILABLE,
        codes::MALFORMED_JSON,
        codes::UNSUPPORTED_VERSION,
        codes::UNHANDLED_ELEMENT,
        codes::INVALID_VALUE,
    ] {
        assert!(out.diagnostics.iter().any(|d| d.code == code));
    }
    counts_add_up(out.coverage.parts);
    counts_add_up(out.coverage.json);
}

#[test]
fn a_negative_dimension_keeps_the_visual_type_and_refuses_only_that_value() {
    let tree = seed();
    let before = inspect(&tree).coverage.json;
    for (key, pointer) in [("width", "/position/width"), ("height", "/position/height")] {
        let mut doc = card();
        doc["position"][key] = json!(-1);
        put_visual(&tree, "first", "card-folder", &doc);
        let out = inspect(&tree);
        let visual = &out.pages[0].visuals[0];
        assert!(!visual.status.read);
        assert_eq!(visual.status.refused_by, Some(codes::INVALID_VALUE));
        assert_eq!(visual.name.as_deref(), Some("card"));
        assert_eq!(visual.visual_type.as_deref(), Some("card"));
        assert!(visual.rectangle.is_none());
        assert!(visual.query.is_some());
        let finding = out
            .diagnostics
            .iter()
            .find(|d| d.code == codes::INVALID_VALUE)
            .unwrap();
        assert_eq!(finding.location.as_ref().unwrap().path, pointer);
        assert_eq!(out.coverage.json.total, before.total);
        assert_eq!(out.coverage.json.unhandled, before.unhandled + 1);
        assert_eq!(out.coverage.json.consumed, before.consumed - 1);
        counts_add_up(out.coverage.json);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn skips_unselected_bad_names_and_reports_each_at_its_own_entry() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    let tree = seed();
    let before = inspect(&tree);
    tree.bytes(&format!("{PAGES}/notes:draft.txt"), b"not a part");
    let visual_folder = format!("{PAGES}/first/visuals/card-folder");
    fs::write(
        tree.root()
            .join(&visual_folder)
            .join(OsStr::from_bytes(b"\xff.txt")),
        b"not a part",
    )
    .unwrap();
    let out = inspect(&tree);
    assert_eq!(
        serde_json::to_value(&out.pages).unwrap(),
        serde_json::to_value(&before.pages).unwrap()
    );
    assert_eq!(out.source.content_key, before.source.content_key);
    assert_eq!(out.coverage.unscanned, before.coverage.unscanned + 2);
    let rejected: Vec<_> = out
        .excluded_parts
        .iter()
        .filter(|part| part.refused_by == Some(codes::UNSAFE_PATH))
        .map(|part| part.position.document.as_ref().unwrap().as_str())
        .collect();
    let notes = format!("{PAGES}/?notes%3Adraft.txt");
    let invalid = format!("{visual_folder}/?%FF.txt");
    assert_eq!(rejected, [notes.as_str(), invalid.as_str()]);
    assert_eq!(
        out.diagnostics
            .iter()
            .filter(|d| d.code == codes::UNSAFE_PATH)
            .count(),
        2
    );
}

#[cfg(unix)]
#[test]
fn a_bad_name_selected_as_a_page_refuses_its_listing() {
    let tree = seed();
    put_page(&tree, "second:page", &page("second", "Page 2"));
    let error = open_inventory(tree.root(), Entry::Project).unwrap_err();
    assert_eq!(error.code(), codes::UNSAFE_PATH);
    assert_eq!(
        error.location.unwrap().document.unwrap().as_str(),
        format!("{PAGES}/?second%3Apage")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn unselected_case_collisions_exclude_both_entries_without_refusing_the_report() {
    let tree = seed();
    let key = inspect(&tree).source.content_key;
    let paths = [
        "README.md".to_owned(),
        "readme.md".to_owned(),
        format!("{STATIC}/Σ.dat"),
        format!("{STATIC}/ς.dat"),
    ];
    for path in &paths {
        tree.bytes(path, b"not a part");
    }
    let out = inspect(&tree);
    assert!(out.report_status.read);
    assert_eq!(out.source.content_key, key);
    assert_eq!(out.counts.visuals, 1);
    let mut rejected: Vec<_> = out
        .excluded_parts
        .iter()
        .filter(|part| part.refused_by == Some(codes::UNSAFE_PATH))
        .map(|part| part.position.document.as_ref().unwrap().as_str())
        .collect();
    rejected.sort_unstable();
    let mut wanted = paths.each_ref().map(String::as_str);
    wanted.sort_unstable();
    assert_eq!(rejected, wanted);
}

#[cfg(target_os = "linux")]
#[test]
fn a_case_collision_between_page_folders_refuses_the_selected_listing() {
    let tree = seed();
    put_page(&tree, "First", &page("second", "Page 2"));
    let error = open_inventory(tree.root(), Entry::Project).unwrap_err();
    assert_eq!(error.code(), codes::UNSAFE_PATH);
    assert_eq!(
        error.location.unwrap().document.unwrap().as_str(),
        format!("{PAGES}/First")
    );
}

#[test]
fn per_part_limit_and_capped_details_cannot_hide_the_primary_refusal() {
    let tree = seed();
    let mut doc = card();
    let role = &mut doc["visual"]["query"]["queryState"]["Values"];
    role["inventedA"] = json!(true);
    role["inventedB"] = json!(false);
    put_visual(&tree, "first", "card-folder", &doc);
    tree.bytes(
        &format!("{PAGES}/first/visuals/oversize/visual.json"),
        &vec![b' '; 1025],
    );
    let out = open_inventory_with(
        tree.root(),
        Entry::Project,
        Limits {
            max_part_bytes: 1024,
            max_diagnostic_details: 0,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(out.limit_refusals[0].limit.bound, Bound::PartBytes);
    assert_eq!(out.limit_refusals[0].limit.max, 1024);
    assert_eq!(out.coverage.suppressed_diagnostics, 1);
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == codes::UNHANDLED_ELEMENT)
    );
    assert!(out.diagnostics.iter().any(|d| d.code == codes::READ_LIMIT));
    assert_eq!(out.counts.not_read, 3);
}

#[test]
fn numbers_outside_the_supported_range_are_refused_only_when_read() {
    let tree = seed();
    let path = format!("{PAGES}/first/visuals/card-folder/visual.json");
    let mut ignored = card();
    ignored["annotations"] = json!({"count":"number-marker"});
    let mut used = card();
    used["position"]["x"] = json!("number-marker");
    for token in ["1e400", "18446744073709551616", "-9223372036854775809"] {
        let write = |part| {
            let bytes = serde_json::to_string(part)
                .unwrap()
                .replace("\"number-marker\"", token);
            tree.bytes(&path, bytes.as_bytes());
            bytes
        };
        write(&ignored);
        assert!(inspect(&tree).pages[0].visuals[0].status.read, "{token}");
        let bytes = write(&used);
        let out = inspect(&tree);
        assert_eq!(
            out.pages[0].visuals[0].status.refused_by,
            Some(codes::INVALID_VALUE),
            "{token}"
        );
        let span = out
            .diagnostics
            .iter()
            .find(|d| d.code == codes::INVALID_VALUE)
            .unwrap()
            .location
            .as_ref()
            .unwrap()
            .span;
        assert_eq!(&bytes[span.start as usize..span.end as usize], token);
    }
}

#[test]
fn external_model_retains_the_report_without_the_reference_text() {
    let tree = external_model();
    let out = inspect(&tree);
    assert_eq!(out.counts.visuals, 1);
    assert_eq!(out.counts.external, 1);
    assert_eq!(out.diagnostics.as_slice()[0].code, codes::EXTERNAL_MODEL);
    assert!(
        !serde_json::to_string(&out)
            .unwrap()
            .contains(INVENTED_CONNECTION)
    );
}

#[test]
fn relocated_reordered_trees_produce_identical_inventory_bytes_in_separate_processes() {
    let first = ordered_pages();
    let second = seed();
    put_ordered_pages(&second, true);
    let run = |tree: &Tree| {
        let subprocess = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "write_inventory_for_determinism"])
            .env("RFM_PBI_TEST_PROJECT", tree.root())
            .output()
            .unwrap();
        assert!(
            subprocess.status.success(),
            "subprocess could not write its inventory"
        );
        fs::read(tree.root().join("inventory-output.json")).unwrap()
    };
    assert_eq!(run(&first), run(&second));
}

#[test]
fn write_inventory_for_determinism() {
    if let Some(root) = std::env::var_os("RFM_PBI_TEST_PROJECT") {
        let root = Path::new(&root);
        let inventory = open_inventory(root, Entry::Project).unwrap();
        fs::write(
            root.join("inventory-output.json"),
            serde_json::to_vec(&inventory).unwrap(),
        )
        .unwrap();
    }
}
