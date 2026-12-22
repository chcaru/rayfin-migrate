//! Saved condition decoding, binding and refusal scope.

#![allow(
    clippy::disallowed_types,
    clippy::unwrap_used,
    reason = "assertions and construction over synthetic fixtures"
)]

#[path = "support/b4.rs"]
mod b4;

use rfm_powerbi::{Entry, Limits, open_inventory, open_inventory_with};
use rfm_testkit::powerbi::{PAGES, page, put_page, put_visual};
use serde_json::{Value, json};

fn inspect(name: &str) -> Value {
    let (_, build) = b4::CASES.iter().find(|(id, _)| *id == name).unwrap();
    serde_json::to_value(open_inventory(build().root(), Entry::Project).unwrap()).unwrap()
}

fn named<'a>(rows: &'a Value, name: &str) -> &'a Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap()
}

fn query_code(visual: &Value) -> &str {
    let binding = &visual["query"]["binding"];
    if binding["ready"].as_bool().unwrap() {
        "ready"
    } else {
        binding["refusedBy"].as_str().unwrap()
    }
}

#[test]
fn nested_conditions_keep_literals_and_bind_operands_at_each_scope() {
    let inventory = inspect("b4_predicates");
    let report = &inventory["report"]["filters"][0]["predicate"];
    let page = named(&inventory["pages"], "bounds");
    let visual = named(&page["visuals"], "text-and-exclude");
    let include = &report["left"]["expression"];
    assert_eq!(report["kind"], "and");
    assert_eq!(report["right"]["kind"], "or");
    assert_eq!(include["field"]["binding"]["name"], "TagCode");
    assert_eq!(include["values"][0]["value"], "Loom's");
    assert_eq!(include["values"][4]["value"], "-1.25");
    assert_eq!(
        include["values"][5]["value"],
        "2024-02-29T04:05:06.007-07:30"
    );
    let cases = [
        (&report["right"]["left"], "comparison", "WeightRank"),
        (&report["right"]["right"], "comparison", "GaugeCount"),
        (&page["filters"][0]["predicate"], "between", "MarkedAt"),
        (&page["filters"][1]["predicate"], "comparison", "TagLayers"),
        (&visual["filters"][0]["predicate"], "contains", "TagCode"),
        (&visual["filters"][1]["predicate"], "startsWith", "TagCode"),
        (
            &visual["filters"][3]["predicate"]["expression"],
            "in",
            "TagCode",
        ),
    ];
    for (condition, kind, name) in cases {
        assert_eq!(condition["kind"], kind);
        assert_eq!(condition["field"]["binding"]["name"], name);
    }
    assert_eq!(
        page["filters"][1]["predicate"]["field"]["binding"]["level"],
        "TagBand"
    );
    for page in inventory["pages"].as_array().unwrap() {
        for visual in page["visuals"].as_array().unwrap() {
            assert_eq!(query_code(visual), "ready", "{}", visual["name"]);
        }
    }
}

#[test]
fn refused_conditions_block_only_the_filter_scope_with_the_right_code() {
    let inventory = inspect("b4_predicate_refusals");
    let isolated = named(&inventory["pages"], "isolated");
    let cases = [
        (
            "PBI0103",
            &[
                "date-span",
                "date-add",
                "now",
                "scoped",
                "filtered",
                "any-value",
                "default-value",
                "exists",
                "arithmetic",
                "standalone-subquery",
                "nested-table",
                "two-expressions",
                "literal-left",
                "field-right",
                "two-clauses",
                "target",
                "bad-exclude",
                "bad-top-type",
                "Include",
                "Passthrough",
                "Range",
                "RelativeDate",
                "RelativeTime",
                "Tuple",
                "VisualTopN",
            ][..],
        ),
        (
            "PBI0201",
            &[
                "missing-operand",
                "comparison-kind",
                "tuple-length",
                "unparseable-time",
            ][..],
        ),
        ("PBI0101", &["unknown-condition", "unknown-member"][..]),
    ];
    let mut differences = Vec::new();
    for (code, names) in cases {
        for name in names {
            let visual = named(&isolated["visuals"], name);
            let observed = query_code(visual);
            if observed != code || visual["filters"][0]["refusedBy"] != code {
                differences.push(format!("{name}: expected {code}, got {observed}"));
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert_eq!(query_code(named(&isolated["visuals"], "control")), "ready");
    let page = named(&inventory["pages"], "refused-page");
    for name in ["blocked-one", "blocked-two"] {
        assert_eq!(query_code(named(&page["visuals"], name)), "PBI0101");
    }
    let report_refusal = inspect("b4_report_refusal");
    for page in report_refusal["pages"].as_array().unwrap() {
        assert_eq!(query_code(named(&page["visuals"], "card")), "PBI0201");
    }
}

#[test]
fn top_n_binds_all_three_operands_and_confines_the_extra_source() {
    let inventory = inspect("b4_top_n");
    let visuals = &inventory["pages"][0]["visuals"];
    let cases = [
        ("ascending", "ready"),
        ("second-source", "ready"),
        ("extra-selected", "PBI0103"),
        ("extra-outer", "PBI0103"),
        ("zero-top", "PBI0201"),
        ("bad-direction", "PBI0201"),
        ("wrong-category", "PBI0103"),
        ("missing-order-measure", "PBI0401"),
    ];
    let mut differences = Vec::new();
    for (name, code) in cases {
        let observed = query_code(named(visuals, name));
        if observed != code {
            differences.push(format!("{name}: expected {code}, got {observed}"));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    for (name, direction, order_entity) in [
        ("ascending", "ascending", "KiteBins"),
        ("second-source", "descending", "KiteScores"),
    ] {
        let ranked = &named(visuals, name)["filters"][0]["predicate"];
        assert_eq!(ranked["kind"], "topN");
        assert_eq!(ranked["direction"], direction);
        for field in ["field", "selected"] {
            assert_eq!(ranked[field]["binding"]["name"], "GaugeCount");
        }
        assert_eq!(ranked["orderBy"]["binding"]["entity"], order_entity);
    }
    let missing = &named(visuals, "missing-order-measure")["filters"][0]["predicate"];
    assert_eq!(missing["orderBy"]["name"], "RankNotDefined");
    assert!(missing["orderBy"]["binding"].is_null());
    assert_eq!(missing["selected"]["binding"]["name"], "GaugeCount");
}

#[test]
fn unread_and_unbound_slicer_selections_block_same_page_and_filter_sync() {
    let inventory = inspect("b4_slicer_selections");
    let cases = [
        ("decoded", "ready"),
        ("empty", "ready"),
        ("annotated", "PBI0103"),
        ("selector", "PBI0103"),
        ("unbound", "PBI0401"),
        ("sync-yes", "PBI0401"),
        ("sync-default", "PBI0401"),
        ("sync-no", "ready"),
        ("advanced", "PBI0103"),
        ("advanced-destination", "PBI0103"),
    ];
    let mut differences = Vec::new();
    for (page, code) in cases {
        let visuals = &named(&inventory["pages"], page)["visuals"];
        let observed = query_code(named(visuals, "card"));
        if observed != code {
            differences.push(format!("{page}: expected {code}, got {observed}"));
        }
        if page != "advanced" {
            let slicer = named(visuals, "slicer");
            let observed = query_code(slicer);
            if observed != code {
                differences.push(format!("{page}/slicer: expected {code}, got {observed}"));
            }
            assert_eq!(slicer["read"], true, "{page}");
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    let selection =
        |page| &named(&named(&inventory["pages"], page)["visuals"], "slicer")["selection"];
    assert_eq!(
        selection("decoded")["predicate"]["field"]["binding"]["name"],
        "TagCode"
    );
    assert!(selection("empty").is_null());
    for page in ["annotated", "selector"] {
        assert_eq!(selection(page)["refusedBy"], "PBI0103");
        assert!(selection(page)["predicate"].is_null());
    }
    assert!(selection("unbound")["refusedBy"].is_null());
    assert_eq!(
        selection("unbound")["predicate"]["field"]["name"],
        "UndefinedGauge"
    );
    assert!(selection("advanced").is_null());
}

#[test]
fn refused_slicers_block_their_page_and_filter_sync_destinations() {
    let inventory = inspect("b4_unread_slicers");
    for (page, expected) in [
        ("1-missing-sync-name", "PBI0201"),
        ("2-bad-objects", "PBI0201"),
        ("3-sync-default", "PBI0201"),
        ("4-sync-disabled", "ready"),
    ] {
        let visuals = &named(&inventory["pages"], page)["visuals"];
        assert_eq!(query_code(named(visuals, "table")), expected, "{page}");
        if matches!(page, "1-missing-sync-name" | "2-bad-objects") {
            assert_eq!(named(visuals, "slicer")["refusedBy"], expected, "{page}");
        }
    }
}

#[test]
fn slicer_type_and_sync_reach_survive_refused_visual_fields() {
    let tree = b4::project();
    let mut variants = ["position", "name", "drill", "advanced"]
        .map(|group| (group, b4::slicer("slicer", None, Some((group, None)))));
    variants[0].1["position"] = json!([]);
    variants[1].1.as_object_mut().unwrap().remove("name");
    variants[2].1["visual"]["drillFilterOtherVisuals"] = json!("invalid");
    variants[3].1["visual"]["visualType"] = json!("advancedSlicerVisual");
    variants[3].1["visual"]["objects"] = advanced_selection_objects();
    variants[3].1["position"] = json!([]);
    for (group, doc) in &variants {
        let receiver = format!("{group}-receiver");
        put_page(&tree, group, &page(group, group));
        put_visual(&tree, group, "slicer", doc);
        put_visual(&tree, group, "table", &b4::table("table", "GaugeCount"));
        put_page(&tree, &receiver, &page(&receiver, &receiver));
        put_visual(
            &tree,
            &receiver,
            "slicer",
            &b4::slicer("slicer", None, Some((group, None))),
        );
        put_visual(&tree, &receiver, "table", &b4::table("table", "GaugeCount"));
    }
    let inventory =
        serde_json::to_value(open_inventory(tree.root(), Entry::Project).unwrap()).unwrap();
    for (group, _) in variants {
        for page in [group.to_owned(), format!("{group}-receiver")] {
            let visuals = &named(&inventory["pages"], &page)["visuals"];
            assert_eq!(query_code(named(visuals, "table")), "PBI0201", "{page}");
        }
    }
}

#[test]
fn an_unread_visual_of_unknown_type_blocks_only_its_page() {
    let inventory = inspect("b4_unread_slicers");
    let visuals = &named(&inventory["pages"], "5-unknown-type")["visuals"];
    assert_eq!(query_code(named(visuals, "table")), "PBI0301");

    for (limited, expected) in [(false, "PBI0301"), (true, "PBI0003")] {
        let tree = b4::project();
        let origin = "origin";
        let receiver = "receiver";
        for name in [origin, receiver] {
            put_page(&tree, name, &page(name, name));
            put_visual(&tree, name, "table", &b4::table("table", "GaugeCount"));
        }
        put_visual(
            &tree,
            receiver,
            "slicer",
            &b4::slicer("slicer", None, Some(("G", None))),
        );
        if limited {
            let mut large = b4::slicer("unread", None, Some(("G", None)));
            large["visual"]["objects"] = json!({"title":"a".repeat(8192)});
            put_visual(&tree, origin, "unread", &large);
        } else {
            tree.bytes(
                &format!("{PAGES}/{origin}/visuals/unread/visual.json"),
                br#"{"visual":{"visualType":"slicer","syncGroup":{"groupName":"G"}"#,
            );
        }
        let limits = Limits {
            max_part_bytes: 4096,
            ..Limits::default()
        };
        let inventory = open_inventory_with(tree.root(), Entry::Project, limits).unwrap();
        let inventory = serde_json::to_value(inventory).unwrap();
        for (page, code) in [(origin, expected), (receiver, "ready")] {
            let visuals = &named(&inventory["pages"], page)["visuals"];
            assert_eq!(query_code(named(visuals, "table")), code, "{page}");
        }
    }
}

#[test]
fn an_unread_selection_preserves_a_missing_projection_blocker() {
    let (_, build) = b4::CASES
        .iter()
        .find(|(name, _)| *name == "b4_slicer_selections")
        .unwrap();
    let tree = build();
    put_visual(
        &tree,
        "annotated",
        "unbound-table",
        &b4::table("unbound-table", "UndefinedGauge"),
    );
    let inventory =
        serde_json::to_value(open_inventory(tree.root(), Entry::Project).unwrap()).unwrap();
    let visuals = &named(&inventory["pages"], "annotated")["visuals"];
    assert_eq!(query_code(named(visuals, "card")), "PBI0103");
    assert_eq!(query_code(named(visuals, "unbound-table")), "PBI0401");
    let inventory = inspect("b4_unread_slicers");
    let visuals = &named(&inventory["pages"], "1-missing-sync-name")["visuals"];
    assert_eq!(query_code(named(visuals, "unbound-table")), "PBI0401");
}

#[test]
fn a_slicer_with_read_objects_does_not_block_on_another_refusal() {
    let tree = b4::project();
    for name in ["origin", "receiver"] {
        put_page(&tree, name, &page(name, name));
        put_visual(&tree, name, "table", &b4::table("table", "GaugeCount"));
    }
    let mut origin = b4::slicer("slicer", None, Some(("G", None)));
    origin["visual"]["expansionStates"] = json!([]);
    origin["visual"]["objects"] = json!({"general":[{"properties":{}}]});
    put_visual(&tree, "origin", "slicer", &origin);
    put_visual(
        &tree,
        "receiver",
        "slicer",
        &b4::slicer("slicer", None, Some(("G", None))),
    );
    let inventory =
        serde_json::to_value(open_inventory(tree.root(), Entry::Project).unwrap()).unwrap();
    let visuals = &named(&inventory["pages"], "origin")["visuals"];
    let slicer = named(visuals, "slicer");
    assert_eq!(slicer["refusedBy"], "PBI0103");
    assert!(slicer["selection"].is_null());
    for name in ["origin", "receiver"] {
        let visuals = &named(&inventory["pages"], name)["visuals"];
        assert_eq!(query_code(named(visuals, "table")), "ready", "{name}");
    }
}

fn assert_advanced_slicer_queries(objects: Option<Value>, expected: &str) {
    let tree = b4::project();
    for name in ["origin", "receiver"] {
        put_page(&tree, name, &page(name, name));
        put_visual(&tree, name, "table", &b4::table("table", "GaugeCount"));
    }
    let mut origin = b4::slicer("slicer", None, Some(("G", None)));
    origin["visual"]["visualType"] = json!("advancedSlicerVisual");
    if let Some(objects) = objects {
        origin["visual"]["objects"] = objects;
    }
    put_visual(&tree, "origin", "slicer", &origin);
    put_visual(
        &tree,
        "receiver",
        "slicer",
        &b4::slicer("slicer", None, Some(("G", None))),
    );
    let inventory =
        serde_json::to_value(open_inventory(tree.root(), Entry::Project).unwrap()).unwrap();
    let origin = &named(&inventory["pages"], "origin")["visuals"];
    let slicer = named(origin, "slicer");
    assert_eq!(slicer["refusedBy"], "PBI0103");
    assert!(slicer["selection"].is_null());
    for name in ["origin", "receiver"] {
        let visuals = &named(&inventory["pages"], name)["visuals"];
        assert_eq!(query_code(named(visuals, "table")), expected, "{name}");
    }
}

#[test]
fn an_advanced_slicer_without_a_saved_selection_does_not_block() {
    assert_advanced_slicer_queries(None, "ready");
    assert_advanced_slicer_queries(Some(json!({"general":[{"properties":{}}]})), "ready");
}

fn advanced_selection_objects() -> Value {
    let field = json!({"Column":{"Expression":{"SourceRef":{"Source":"k"}},"Property":"TagCode"}});
    let filter = json!({
        "Version":2,
        "From":[{"Name":"k","Entity":"Kites","Type":0}],
        "Where":[{"Condition":{"In":{"Expressions":[field],"Values":[[{"Literal":{"Value":"'heliotrope'"}}]]}}}]
    });
    json!({"general":[{"properties":{"filter":{"filter":filter}}}]})
}

#[test]
fn an_advanced_slicer_with_a_saved_selection_blocks() {
    assert_advanced_slicer_queries(Some(advanced_selection_objects()), "PBI0103");
}

#[test]
fn an_advanced_slicer_with_unreadable_objects_blocks() {
    assert_advanced_slicer_queries(Some(json!([])), "PBI0103");
    assert_advanced_slicer_queries(Some(json!({"general":[{"properties":[]}]})), "PBI0103");
}

#[test]
fn a_missing_sync_group_name_points_to_its_owner() {
    let inventory = inspect("b4_unread_slicers");
    let finding = inventory["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| {
            finding["code"] == "PBI0201"
                && finding["location"]["document"]
                    == format!("{PAGES}/1-missing-sync-name/visuals/slicer/visual.json")
        })
        .unwrap();
    assert_eq!(finding["location"]["path"], "/visual/syncGroup");
}

#[test]
fn a_refused_slicer_body_keeps_its_read_container_and_sync_header_units() {
    let (_, build) = b4::CASES
        .iter()
        .find(|(name, _)| *name == "b4_unread_slicers")
        .unwrap();
    let units =
        |root: &std::path::Path| open_inventory(root, Entry::Project).unwrap().coverage.json;
    let full = units(build().root());
    for (page, expected) in [
        ("1-missing-sync-name", (24, 11, 13)),
        ("2-bad-objects", (26, 13, 13)),
    ] {
        let tree = build();
        tree.bytes(&format!("{PAGES}/{page}/visuals/slicer/visual.json"), b"{");
        let without = units(tree.root());
        assert_eq!(
            (
                full.total - without.total,
                full.consumed - without.consumed,
                full.unhandled - without.unhandled
            ),
            expected,
            "{page}"
        );
    }
}

#[test]
fn an_unbound_projection_points_to_its_role_and_index() {
    let tree = b4::project();
    put_page(&tree, "binding", &page("binding", "Binding"));
    let mut table = b4::table("table", "GaugeCount");
    let state = table["visual"]["query"]["queryState"]
        .as_object_mut()
        .unwrap();
    let mut role = state.remove("Values").unwrap();
    let projections = role["projections"].as_array_mut().unwrap();
    let mut missing = projections[0].clone();
    missing["queryRef"] = json!("missing");
    missing["field"]["Column"]["Property"] = json!("UndefinedGauge");
    projections.push(missing);
    state.insert("Role~/detail".to_owned(), role);
    put_visual(&tree, "binding", "table", &table);

    let inventory =
        serde_json::to_value(open_inventory(tree.root(), Entry::Project).unwrap()).unwrap();
    let finding = inventory["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["code"] == "PBI0401")
        .unwrap();
    assert_eq!(
        finding["location"]["path"],
        "/visual/query/queryState/Role~0~1detail/projections/1/field"
    );
}

#[test]
fn advanced_and_top_n_conditions_report_a_missing_slot_column_once() {
    let tree = b4::project();
    put_page(&tree, "scope", &page("scope", "Filter scope"));
    let missing = "UndefinedGauge";
    let advanced = json!({"Version":2,"From":[{"Name":"bin","Entity":"KiteBins","Type":0}],
        "Where":[{"Condition":{"Comparison":{"ComparisonKind":0,
            "Left":{"Column":{"Expression":{"SourceRef":{"Source":"bin"}},"Property":missing}},
            "Right":{"Literal":{"Value":"2L"}}}}}]});
    let mut top = b4::ranking(
        1,
        2,
        true,
        "bin",
        "bin",
        json!({"Measure":{"Expression":{"SourceRef":{"Source":"score"}},"Property":"WeightRank"}}),
    );
    top["From"][1]["Expression"]["Subquery"]["Query"]["Select"][0]["Column"]["Property"] =
        json!(missing);
    top["Where"][0]["Condition"]["In"]["Expressions"][0]["Column"]["Property"] = json!(missing);
    for (name, kind, filter) in [("advanced", "Advanced", advanced), ("top", "TopN", top)] {
        let mut visual = b4::table(name, "GaugeCount");
        visual["filterConfig"] = json!({"filters":[{
            "name":name,"type":kind,"filter":filter,
            "field":{"Column":{"Expression":{"SourceRef":{"Entity":"KiteBins"}},"Property":missing}}
        }]});
        put_visual(&tree, "scope", name, &visual);
    }
    let inventory =
        serde_json::to_value(open_inventory(tree.root(), Entry::Project).unwrap()).unwrap();
    let visuals = &named(&inventory["pages"], "scope")["visuals"];
    for name in ["advanced", "top"] {
        let visual = named(visuals, name);
        assert_eq!(query_code(visual), "PBI0401", "{name}");
        assert!(!visual["filters"][0]["predicate"].is_null(), "{name}");
        let doc = &visual["position"]["document"];
        let paths: Vec<_> = inventory["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| {
                finding["code"] == "PBI0401" && finding["location"]["document"] == *doc
            })
            .map(|finding| finding["location"]["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, ["/filterConfig/filters/field"], "{name}");
    }
    assert_eq!(inventory["diagnosticCounts"]["PBI0401"], 2);
}

#[test]
fn refused_top_n_still_counts_the_linked_subquery() {
    let tree = b4::project();
    put_page(&tree, "rank", &page("rank", "Rank"));
    let inspect_direction = |direction, code| {
        let rank = b4::ranking(
            direction,
            2,
            true,
            "bin",
            "bin",
            json!({"Measure":{"Expression":{"SourceRef":{"Source":"score"}},"Property":"WeightRank"}}),
        );
        let mut visual = b4::table("table", "GaugeCount");
        visual["filterConfig"] = json!({"filters":[{"name":"rank","type":"TopN","filter":rank}]});
        put_visual(&tree, "rank", "table", &visual);
        let inventory = open_inventory(tree.root(), Entry::Project).unwrap();
        let value = serde_json::to_value(inventory).unwrap();
        assert_eq!(query_code(&value["pages"][0]["visuals"][0]), code);
        value
    };
    let valid = inspect_direction(2, "ready");
    let refused = inspect_direction(3, "PBI0201");
    let tally = |value: &Value, metric: &str| value["coverage"]["json"][metric].as_u64().unwrap();
    assert_eq!(tally(&refused, "total"), tally(&valid, "total"));
    assert_eq!(tally(&refused, "unhandled"), tally(&valid, "unhandled") + 1);
}

#[test]
fn a_selector_paired_with_a_filter_is_unhandled_at_the_selector() {
    let tree = b4::project();
    put_page(&tree, "scope", &page("scope", "Selector scope"));
    let mut entry = json!({"properties":{"filter":{"filter":{
        "From":[{"Name":"bin","Entity":"KiteBins","Type":0}],
        "Where":[{"Condition":{"In":{
            "Expressions":[{"Column":{"Expression":{"SourceRef":{"Source":"bin"}},"Property":"TagCode"}}],
            "Values":[[{"Literal":{"Value":"'plain'"}}]]
        }}}]
    }}}});
    let inspect_entry = |entry| {
        put_visual(
            &tree,
            "scope",
            "slicer",
            &b4::slicer("slicer", Some(entry), None),
        );
        let inventory = open_inventory(tree.root(), Entry::Project).unwrap();
        serde_json::to_value(inventory).unwrap()
    };
    let valid = inspect_entry(entry.clone());
    entry["selector"] = json!({});
    let refused = inspect_entry(entry);
    let visual = &refused["pages"][0]["visuals"][0];
    assert_eq!(visual["selection"]["refusedBy"], "PBI0103");
    let finding = refused["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "PBI0103")
        .unwrap();
    assert_eq!(
        finding["location"]["path"],
        "/visual/objects/general/selector"
    );
    let tally = |value: &Value, metric: &str| value["coverage"]["json"][metric].as_u64().unwrap();
    assert_eq!(tally(&refused, "ignored"), tally(&valid, "ignored"));
    assert_eq!(tally(&refused, "unhandled"), tally(&valid, "unhandled") + 1);
}
