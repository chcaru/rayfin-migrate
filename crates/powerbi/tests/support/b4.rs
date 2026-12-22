use rfm_testkit::powerbi::{
    FixtureBuilder, MODEL_DATABASE, MODEL_DEFINITION, MODEL_WRAPPER, PAGES, REPORT, Tree, page,
    put_page, put_visual, schema, visual,
};
use serde_json::{Value, json};

pub const CASES: &[(&str, FixtureBuilder)] = &[
    ("b4_predicates", predicates),
    ("b4_predicate_refusals", predicate_refusals),
    ("b4_report_refusal", report_refusal),
    ("b4_top_n", rankings),
    ("b4_slicer_selections", selections),
    ("b4_unread_slicers", unread_slicers),
];

pub(super) fn project() -> Tree {
    let tree = Tree::project();
    tree.json(
        MODEL_WRAPPER,
        &json!({
            "$schema":"https://developer.microsoft.com/json-schemas/fabric/item/semanticModel/definitionProperties/1.0.0/schema.json",
            "version":"4.0"
        }),
    );
    tree.bytes(
        MODEL_DATABASE,
        b"database Kites\n\tcompatibilityLevel: 1600\n",
    );
    tree.bytes(
        MODEL_DEFINITION,
        b"model Kites\nref table KiteBins\nref table KiteScores\n",
    );
    tree.bytes(
        "Example.SemanticModel/definition/tables/KiteBins.tmdl",
        b"table KiteBins\n\tcolumn GaugeCount\n\t\tdataType: Int64\n\tcolumn TagCode\n\t\tdataType: String\n\tcolumn MarkedAt\n\t\tdataType: DateTime\n\thierarchy TagLayers\n\t\tlevel TagBand\n\t\t\tcolumn: TagCode\n",
    );
    tree.bytes(
        "Example.SemanticModel/definition/tables/KiteScores.tmdl",
        b"table KiteScores\n\tcolumn GaugeCount\n\t\tdataType: Int64\n\tmeasure WeightRank = 1\n",
    );
    tree
}

fn expression(kind: &str, alias: &str, property: &str) -> Value {
    json!({kind:{"Expression":{"SourceRef":{"Source":alias}},"Property":property}})
}

fn col(property: &str) -> Value {
    expression("Column", "bin", property)
}

fn agg() -> Value {
    json!({"Aggregation":{"Expression":col("GaugeCount"),"Function":0}})
}

fn literal(spelling: &str) -> Value {
    json!({"Literal":{"Value":spelling}})
}

fn compare(kind: u64, left: Value, right: Value) -> Value {
    json!({"Comparison":{"ComparisonKind":kind,"Left":left,"Right":right}})
}

fn membership(field: Value, spelling: &str) -> Value {
    json!({"In":{"Expressions":[field],"Values":[[literal(spelling)]]}})
}

fn source(alias: &str, entity: &str) -> Value {
    json!({"Name":alias,"Entity":entity,"Type":0})
}

fn saved(condition: Value) -> Value {
    json!({"Version":2,"From":[source("bin","KiteBins")],"Where":[{"Condition":condition}]})
}

fn slot(name: &str, kind: &str, definition: Value) -> Value {
    json!({"name":name,"type":kind,"filter":definition})
}

fn query() -> Value {
    json!({"queryState":{"Values":{"projections":[
        {"field":{"Column":{"Expression":{"SourceRef":{"Entity":"KiteBins"}},"Property":"GaugeCount"}},
            "queryRef":"gauge"}
    ]}}})
}

fn card(name: &str) -> Value {
    visual(name, json!({"visualType":"card","query":query()}))
}

pub(super) fn table(name: &str, column: &str) -> Value {
    let mut query = query();
    query["queryState"]["Values"]["projections"][0]["field"]["Column"]["Property"] = json!(column);
    visual(name, json!({"visualType":"tableEx","query":query}))
}

fn filtered(tree: &Tree, page: &str, name: &str, filter: Value) {
    let mut doc = card(name);
    doc["filterConfig"] = json!({"filters":[filter]});
    put_visual(tree, page, name, &doc);
}

fn report_filters(tree: &Tree, filters: Value) {
    tree.json(
        REPORT,
        &json!({"$schema":schema("report","3.3.0"),"themeCollection":{},
            "filterConfig":{"filters":filters}}),
    );
}

fn predicates() -> Tree {
    let tree = project();
    let literals = [
        "'Loom''s'",
        "7L",
        "true",
        "null",
        "-1.25D",
        "datetime'2024-02-29T04:05:06.007-07:30'",
    ];
    let values = literals.map(|value| [literal(value)]);
    let mut nested = saved(json!({"And":{
        "Left":{"Not":{"Expression":{"In":{"Expressions":[col("TagCode")],"Values":values}}}},
        "Right":{"Or":{
            "Left":compare(0, expression("Measure", "score", "WeightRank"), literal("null")),
            "Right":compare(1, agg(), literal("4L"))
        }}
    }}));
    nested["From"]
        .as_array_mut()
        .unwrap()
        .push(source("score", "KiteScores"));
    report_filters(&tree, json!([slot("nested", "Advanced", nested)]));

    let hierarchy = json!({"HierarchyLevel":{
        "Expression":{"Hierarchy":{"Expression":{"SourceRef":{"Source":"bin"}},"Hierarchy":"TagLayers"}},
        "Level":"TagBand"
    }});
    let mut scoped = page("bounds", "Bounds");
    scoped["filterConfig"] = json!({"filters":[
        slot("range-predicate", "Categorical", saved(json!({"Between":{
            "Expression":col("MarkedAt"),"LowerBound":literal("datetime'2024-02-29T00:00:00Z'"),
            "UpperBound":literal("datetime'2024-03-01T00:00:00Z'")
        }}))),
        slot("level-cutoff", "Advanced", saved(compare(2, hierarchy, literal("'W'")))),
        slot("gauge-cutoff", "Advanced", saved(compare(3, col("GaugeCount"), literal("50L"))))
    ]});
    put_page(&tree, "bounds", &scoped);

    let mut visual = card("text-and-exclude");
    visual["filterConfig"] = json!({"filters":[
        slot("contain", "Categorical", saved(json!({"Contains":{"Left":col("TagCode"),"Right":literal("'É'")}}))),
        slot("prefix", "Advanced", saved(json!({"StartsWith":{"Left":col("TagCode"),"Right":literal("'W'")}}))),
        slot("maximum", "Advanced", saved(compare(4, col("GaugeCount"), literal("100L")))),
        slot("not-a-tag", "Exclude", saved(json!({"Not":{"Expression":membership(col("TagCode"), "'off'")}})))
    ]});
    put_visual(&tree, "bounds", "text-and-exclude", &visual);
    put_visual(&tree, "bounds", "sibling", &card("sibling"));
    put_page(&tree, "clear", &page("clear", "No page filters"));
    put_visual(&tree, "clear", "control", &card("control"));
    tree
}

fn predicate_refusals() -> Tree {
    let tree = project();
    put_page(&tree, "isolated", &page("isolated", "Isolated"));
    put_visual(&tree, "isolated", "control", &card("control"));
    let rejected = [
        (
            "date-span",
            compare(
                1,
                col("MarkedAt"),
                json!({"DateSpan":{"Expression":{"Now":{}},"TimeUnit":3}}),
            ),
        ),
        (
            "date-add",
            compare(
                1,
                col("MarkedAt"),
                json!({"DateAdd":{"Expression":{"Now":{}},"Amount":1,"TimeUnit":3}}),
            ),
        ),
        ("now", compare(1, col("MarkedAt"), json!({"Now":{}}))),
        (
            "scoped",
            compare(
                1,
                json!({"ScopedEval":{"Expression":agg(),"Scope":[col("TagCode")]}}),
                literal("1L"),
            ),
        ),
        (
            "filtered",
            compare(
                1,
                json!({"FilteredEval":{"Expression":agg(),"Filters":[]}}),
                literal("1L"),
            ),
        ),
        (
            "any-value",
            compare(0, col("TagCode"), json!({"AnyValue":{}})),
        ),
        (
            "default-value",
            compare(0, col("TagCode"), json!({"DefaultValue":{}})),
        ),
        ("exists", json!({"Exists":{"Expression":col("TagCode")}})),
        (
            "arithmetic",
            compare(
                1,
                json!({"Arithmetic":{"Left":agg(),"Right":literal("1L"),"Operator":0}}),
                literal("1L"),
            ),
        ),
        (
            "standalone-subquery",
            json!({"Subquery":{"Query":{"From":[source("bin","KiteBins")],"Select":[col("TagCode")]}}}),
        ),
        (
            "nested-table",
            json!({"Not":{"Expression":{"In":{"Expressions":[col("TagCode")],"Table":{"SourceRef":{"Source":"bin"}}}}}}),
        ),
        (
            "two-expressions",
            json!({"In":{"Expressions":[col("TagCode"),col("GaugeCount")],"Values":[[literal("'x'"),literal("1L")]]}}),
        ),
        ("literal-left", compare(1, literal("4L"), col("GaugeCount"))),
        ("field-right", compare(0, col("TagCode"), col("GaugeCount"))),
        (
            "missing-operand",
            json!({"Comparison":{"ComparisonKind":0,"Left":col("TagCode")}}),
        ),
        (
            "comparison-kind",
            compare(5, col("GaugeCount"), literal("1L")),
        ),
        (
            "tuple-length",
            json!({"In":{"Expressions":[col("GaugeCount")],"Values":[[literal("1L"),literal("2L")]]}}),
        ),
        (
            "unparseable-time",
            compare(
                0,
                col("MarkedAt"),
                literal("datetime'2023-02-29T00:00:00Z'"),
            ),
        ),
        (
            "unknown-condition",
            json!({"FuturePredicate":{"Left":col("TagCode")}}),
        ),
        (
            "unknown-member",
            json!({"Comparison":{"ComparisonKind":0,"Left":col("TagCode"),"Right":literal("'x'"),"FutureMember":true}}),
        ),
    ];
    for (name, condition) in rejected {
        filtered(
            &tree,
            "isolated",
            name,
            slot(name, "Advanced", saved(condition)),
        );
    }

    let include = || membership(col("TagCode"), "'x'");
    let mut two = saved(include());
    two["Where"]
        .as_array_mut()
        .unwrap()
        .push(json!({"Condition":include()}));
    filtered(
        &tree,
        "isolated",
        "two-clauses",
        slot("two-clauses", "Categorical", two),
    );
    let mut target = saved(include());
    target["Where"][0]["Target"] = json!([col("TagCode")]);
    filtered(
        &tree,
        "isolated",
        "target",
        slot("target", "Categorical", target),
    );
    for (name, kind) in [("bad-exclude", "Exclude"), ("bad-top-type", "TopN")] {
        filtered(&tree, "isolated", name, slot(name, kind, saved(include())));
    }
    for kind in [
        "Include",
        "Passthrough",
        "Range",
        "RelativeDate",
        "RelativeTime",
        "Tuple",
        "VisualTopN",
    ] {
        filtered(&tree, "isolated", kind, slot(kind, kind, saved(include())));
    }
    let mut scoped = page("refused-page", "Refused page");
    scoped["filterConfig"] = json!({"filters":[slot("unknown-page-condition", "Advanced",
        saved(json!({"FuturePageCondition":{}})))]});
    put_page(&tree, "refused-page", &scoped);
    for name in ["blocked-one", "blocked-two"] {
        put_visual(&tree, "refused-page", name, &card(name));
    }
    tree
}

fn report_refusal() -> Tree {
    let tree = project();
    report_filters(
        &tree,
        json!([slot(
            "wrong-tuple",
            "Categorical",
            saved(json!({"In":{"Expressions":[col("TagCode")],"Values":[[]]}}))
        )]),
    );
    for name in ["first", "second"] {
        put_page(&tree, name, &page(name, name));
        put_visual(&tree, name, "card", &card("card"));
    }
    tree
}

pub(super) fn ranking(
    direction: u64,
    count: u64,
    extra: bool,
    selected: &str,
    outer: &str,
    order: Value,
) -> Value {
    let mut from = vec![source("bin", "KiteBins")];
    if extra {
        from.push(source("score", "KiteScores"));
    }
    let mut select = expression("Column", selected, "GaugeCount");
    select["Name"] = json!("ranked-gauge");
    let mut outer_sources = vec![source("bin", "KiteBins")];
    if outer == "score" {
        outer_sources.push(source("score", "KiteScores"));
    }
    outer_sources.push(
        json!({"Name":"ranked","Type":2,"Expression":{"Subquery":{"Query":{
            "Version":2,
            "From":from,
            "Select":[select],
            "OrderBy":[{"Direction":direction,"Expression":order}],
            "Top":count
        }}}}),
    );
    json!({"Version":2,"From":outer_sources,"Where":[{"Condition":{"In":{
        "Expressions":[expression("Column", outer, "GaugeCount")],
        "Table":{"SourceRef":{"Source":"ranked"}}
    }}}]})
}

fn rankings() -> Tree {
    let tree = project();
    put_page(&tree, "ranks", &page("ranks", "Ranks"));
    let score = || expression("Measure", "score", "WeightRank");
    let variants = [
        ("ascending", ranking(1, 2, false, "bin", "bin", agg())),
        ("second-source", ranking(2, 4, true, "bin", "bin", score())),
        (
            "extra-selected",
            ranking(2, 4, true, "score", "bin", score()),
        ),
        ("extra-outer", ranking(2, 4, true, "bin", "score", score())),
        ("zero-top", ranking(2, 0, true, "bin", "bin", score())),
        ("bad-direction", ranking(3, 5, true, "bin", "bin", score())),
        (
            "missing-order-measure",
            ranking(
                2,
                8,
                true,
                "bin",
                "bin",
                expression("Measure", "score", "RankNotDefined"),
            ),
        ),
    ];
    for (name, top) in variants {
        filtered(&tree, "ranks", name, slot(name, "TopN", top));
    }
    filtered(
        &tree,
        "ranks",
        "wrong-category",
        slot(
            "wrong-category",
            "Advanced",
            ranking(2, 8, true, "bin", "bin", score()),
        ),
    );
    tree
}

pub(super) fn slicer(
    name: &str,
    selection: Option<Value>,
    sync: Option<(&str, Option<bool>)>,
) -> Value {
    let mut body = json!({"visualType":"slicer","query":query()});
    if let Some(entry) = selection {
        body["objects"] = json!({"general":[entry]});
    }
    if let Some((group, changes)) = sync {
        body["syncGroup"] = json!({"groupName":group});
        if let Some(changes) = changes {
            body["syncGroup"]["filterChanges"] = json!(changes);
        }
    }
    visual(name, body)
}

fn general(definition: Value) -> Value {
    json!({"properties":{"filter":{"filter":definition}}})
}

fn selections() -> Tree {
    let tree = project();
    let mut plain = saved(membership(col("TagCode"), "'heliotrope'"));
    plain.as_object_mut().unwrap().remove("Version");
    let mut annotations = plain.clone();
    annotations["Where"][0]["Annotations"] = json!({"syntheticNote":true});
    let mut selected = general(plain.clone());
    selected["selector"] = json!({});
    let unresolved = general(saved(compare(0, col("UndefinedGauge"), literal("2L"))));
    let variants = [
        (
            "decoded",
            slicer("slicer", Some(general(plain.clone())), None),
        ),
        (
            "empty",
            slicer("slicer", Some(json!({"properties":{}})), None),
        ),
        (
            "annotated",
            slicer("slicer", Some(general(annotations)), None),
        ),
        ("selector", slicer("slicer", Some(selected), None)),
        (
            "unbound",
            slicer(
                "slicer",
                Some(unresolved),
                Some(("unbound-group", Some(false))),
            ),
        ),
        (
            "sync-yes",
            slicer("slicer", None, Some(("unbound-group", Some(true)))),
        ),
        (
            "sync-default",
            slicer("slicer", None, Some(("unbound-group", None))),
        ),
        (
            "sync-no",
            slicer("slicer", None, Some(("unbound-group", Some(false)))),
        ),
        (
            "advanced-destination",
            slicer("slicer", None, Some(("advanced-group", None))),
        ),
    ];
    for (name, visual) in variants {
        let mut doc = page(name, name);
        if name == "annotated" {
            doc["visualInteractions"] =
                json!([{"source":"slicer","target":"card","type":"NoFilter"}]);
        }
        put_page(&tree, name, &doc);
        put_visual(&tree, name, "slicer", &visual);
        put_visual(&tree, name, "card", &card("card"));
    }

    let mut advanced = slicer(
        "slicer",
        Some(general(plain)),
        Some(("advanced-group", None)),
    );
    advanced["visual"]["visualType"] = json!("advancedSlicerVisual");
    put_page(&tree, "advanced", &page("advanced", "Newer slicer"));
    put_visual(&tree, "advanced", "slicer", &advanced);
    put_visual(&tree, "advanced", "card", &card("card"));
    tree
}

fn unread_slicers() -> Tree {
    let tree = project();
    let mut unnamed_group = slicer("slicer", None, None);
    unnamed_group["visual"]["syncGroup"] = json!({});
    let mut bad_objects = slicer("slicer", None, Some(("G", None)));
    bad_objects["visual"]["objects"] = json!([]);

    for (name, doc) in [
        ("1-missing-sync-name", unnamed_group),
        ("2-bad-objects", bad_objects),
        ("3-sync-default", slicer("slicer", None, Some(("G", None)))),
        (
            "4-sync-disabled",
            slicer("slicer", None, Some(("G", Some(false)))),
        ),
    ] {
        put_page(&tree, name, &page(name, name));
        put_visual(&tree, name, "slicer", &doc);
        put_visual(&tree, name, "table", &table("table", "GaugeCount"));
    }

    put_visual(
        &tree,
        "1-missing-sync-name",
        "unbound-table",
        &table("unbound-table", "UndefinedGauge"),
    );
    let unknown = "5-unknown-type";
    put_page(&tree, unknown, &page(unknown, unknown));
    tree.bytes(
        &format!("{PAGES}/{unknown}/visuals/unread/visual.json"),
        b"{\"visual\":",
    );
    put_visual(&tree, unknown, "table", &table("table", "GaugeCount"));
    tree
}
