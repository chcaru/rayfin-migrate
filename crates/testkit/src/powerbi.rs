//! Synthetic PBIR projects for offline tests.

use std::{fs, path::Path};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The project shortcut in a synthetic tree.
pub const ENTRY: &str = "Example.pbip";
/// The report wrapper in a synthetic tree.
pub const WRAPPER: &str = "Example.Report/definition.pbir";
/// The report definition version part in a synthetic tree.
pub const VERSION: &str = "Example.Report/definition/version.json";
/// The report definition in a synthetic tree.
pub const REPORT: &str = "Example.Report/definition/report.json";
/// The page directory in a synthetic tree.
pub const PAGES: &str = "Example.Report/definition/pages";
/// The bookmark directory in a synthetic tree.
pub const BOOKMARKS: &str = "Example.Report/definition/bookmarks";
/// The registered resource directory in a synthetic tree.
pub const STATIC: &str = "Example.Report/StaticResources/RegisteredResources";
/// The model wrapper in a synthetic tree.
pub const MODEL_WRAPPER: &str = "Example.SemanticModel/definition.pbism";
/// The database definition in a synthetic tree.
pub const MODEL_DATABASE: &str = "Example.SemanticModel/definition/database.tmdl";
/// The model definition in a synthetic tree.
pub const MODEL_DEFINITION: &str = "Example.SemanticModel/definition/model.tmdl";
/// The sales table definition in a synthetic tree.
pub const MODEL_SALES: &str = "Example.SemanticModel/definition/tables/Sales.tmdl";
/// The model graph fixture's relationship definitions.
pub const MODEL_RELATIONSHIPS: &str = "Example.SemanticModel/definition/relationships.tmdl";
/// The second table in the model graph fixture.
pub const MODEL_DATES: &str = "Example.SemanticModel/definition/tables/Z Dates.tmdl";
/// Invented connection text with a line break and Unicode for the redaction tests.
pub const INVENTED_MULTILINE_CONNECTION: &str = "invented\nα🔸";
/// Invented connection text for the inventory redaction test.
pub const INVENTED_CONNECTION: &str = "invented-value";
/// Invented absolute pointers for confinement tests.
pub const ABSOLUTE_MODEL_PATHS: [&str; 2] = ["/Example.SemanticModel", "C:/Example.SemanticModel"];

/// Invented values used to check what the command omits from its summary.
pub mod cli_sentinels {
    /// The page folder.
    pub const PAGE_FOLDER: &str = "summary-page-folder";
    /// The internal page name.
    pub const PAGE_NAME: &str = "SummaryPageName";
    /// The page label.
    pub const PAGE_LABEL: &str = "Summary Page Label";
    /// The annotation name.
    pub const ANNOTATION_NAME: &str = "SummaryAnnotationName";
    /// The annotation value.
    pub const ANNOTATION_VALUE: &str = "SummaryAnnotationValue";
    /// The refused visual folder.
    pub const REFUSED_FOLDER: &str = "refused-visual-folder";
    /// The refused visual name.
    pub const REFUSED_NAME: &str = "RefusedVisualName";
    /// The refused visual type.
    pub const REFUSED_KIND: &str = "RefusedVisualKind";
    /// The shape visual name.
    pub const VISUAL_NAME: &str = "SummaryVisualName";
    /// The shape visual folder.
    pub const VISUAL_FOLDER: &str = "summary-visual-folder";
    /// The title text.
    pub const LITERAL: &str = "SummaryLiteralText";
    /// The shape option.
    pub const OPTION: &str = "SummaryShapeOption";
    /// The local measure expression.
    pub const EXPRESSION: &str = "2 + 3 /* SummaryDaxExpression */";
    /// The unknown report property.
    pub const UNKNOWN_PROPERTY: &str = "summaryUnknownProperty";
    /// The unknown report property's value.
    pub const UNKNOWN_VALUE: &str = "SummaryUnknownValue";
}

/// The published schema URI of a PBIR part.
#[must_use]
pub fn schema(family: &str, version: &str) -> String {
    format!(
        "https://developer.microsoft.com/json-schemas/fabric/item/report/definition/{family}/{version}/schema.json"
    )
}

/// A synthetic report wrapper with the given model binding.
#[must_use]
pub fn wrapper(binding: Value) -> Value {
    json!({
        "$schema": "https://developer.microsoft.com/json-schemas/fabric/item/report/definitionProperties/2.0.0/schema.json",
        "version": "4.0",
        "datasetReference": binding,
    })
}

/// A synthetic project shortcut selecting the fixture report.
#[must_use]
pub fn shortcut() -> Value {
    json!({
        "$schema": "https://developer.microsoft.com/json-schemas/fabric/pbip/pbipProperties/1.0.0/schema.json",
        "version": "1.0",
        "artifacts": [{"report": {"path": "Example.Report"}}],
    })
}

/// A synthetic project tree, removed when dropped.
pub struct Tree(TempDir);

impl Tree {
    /// Creates the common scaffolding for a fixture, without any pages.
    ///
    /// # Panics
    ///
    /// Panics if the fixture cannot be written.
    #[must_use]
    pub fn project() -> Self {
        let scratch = crate::workspace_root()
            .join("target")
            .join("powerbi-fixtures");
        fs::create_dir_all(&scratch).unwrap();
        let tree = Self(
            tempfile::Builder::new()
                .prefix(".pbi-fixture-")
                .tempdir_in(scratch)
                .unwrap(),
        );
        tree.json(ENTRY, &shortcut());
        tree.json(
            WRAPPER,
            &wrapper(json!({"byPath": {"path": "../Example.SemanticModel"}})),
        );
        tree.json(
            VERSION,
            &json!({"$schema": schema("versionMetadata", "1.0.0"), "version": "2.0.0"}),
        );
        tree.json(
            REPORT,
            &json!({"$schema": schema("report", "3.3.0"), "themeCollection": {}}),
        );
        fs::create_dir(tree.root().join("Example.SemanticModel")).unwrap();
        tree
    }

    /// The project root.
    #[must_use]
    pub fn root(&self) -> &Path {
        self.0.path()
    }

    /// Writes a fixture part at a project-relative path.
    ///
    /// # Panics
    ///
    /// Panics if the folder or part cannot be written.
    pub fn bytes(&self, relative: &str, bytes: &[u8]) {
        let path = self.root().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Writes a JSON part at a project-relative path.
    ///
    /// # Panics
    ///
    /// Panics if serialization or writing fails.
    pub fn json(&self, relative: &str, json: &Value) {
        self.bytes(relative, &serde_json::to_vec(json).unwrap());
    }

    /// Removes a fixture part.
    ///
    /// # Panics
    ///
    /// Panics if the part cannot be removed.
    pub fn remove(&self, relative: &str) {
        fs::remove_file(self.root().join(relative)).unwrap();
    }
}

/// A synthetic desktop page with the given identity and label.
#[must_use]
pub fn page(name: &str, label: &str) -> Value {
    json!({"$schema": schema("page", "2.1.0"), "name": name, "displayName": label,
            "displayOption": "FitToPage", "height": 720, "width": 1280})
}

/// A fixed desktop visual position for fixtures.
#[must_use]
pub fn position() -> Value {
    json!({"x": 1.5, "y": 4.25, "height": 180, "width": 220, "z": 20})
}

/// A synthetic desktop visual with the given identity and body.
#[must_use]
pub fn visual(name: &str, body: Value) -> Value {
    json!({"$schema": schema("visualContainer", "2.13.0"),
            "name": name, "position": position(), "visual": body})
}

/// Writes the page definition under the given fixture page folder.
///
/// # Panics
///
/// Panics if the part cannot be written.
pub fn put_page(tree: &Tree, folder: &str, page: &Value) {
    tree.json(&format!("{PAGES}/{folder}/page.json"), page);
}

/// Writes the visual definition in the given fixture page and visual folders.
///
/// # Panics
///
/// Panics if the part cannot be written.
pub fn put_visual(tree: &Tree, page: &str, folder: &str, visual: &Value) {
    tree.json(
        &format!("{PAGES}/{page}/visuals/{folder}/visual.json"),
        visual,
    );
}

/// A formatting property containing a PBIR literal expression.
#[must_use]
pub fn literal(value: &str) -> Value {
    json!({"expr":{"Literal":{"Value":value}}})
}

/// A reference to a column in the fixture model.
#[must_use]
pub fn column(name: &str) -> Value {
    json!({"Column": {"Expression": {"SourceRef": {"Entity": "Sales"}}, "Property": name}})
}

fn measure(name: &str) -> Value {
    json!({"Measure": {"Expression": {"SourceRef": {"Entity": "Sales"}}, "Property": name}})
}

fn projection(field: Value, alias: &str) -> Value {
    json!({"field": field, "queryRef": alias, "active": true})
}

/// A card bound to a measure.
#[must_use]
pub fn card() -> Value {
    visual(
        "card",
        json!({"visualType": "card", "query":{"queryState":{
            "Values": {"projections": [projection(measure("Total"), "total-ref")]}
        }}}),
    )
}

/// A saved categorical filter with several literal types.
#[must_use]
pub fn saved_filter() -> Value {
    json!({"name": "in-region", "type": "Categorical", "field": column("Region"),
        "filter":{"Version": 2, "From":[{"Name":"s", "Entity":"Sales", "Type":0}], "Where":[
            {"Condition":{"In":{
                "Expressions":[{"Column":{"Expression":{"SourceRef":{"Source":"s"}}, "Property":"Region"}}],
                "Values":[[{"Literal":{"Value":"'North''s'"}}],[{"Literal":{"Value":"3L"}}],
                    [{"Literal":{"Value":"false"}}],[{"Literal":{"Value":"null"}}]]
            }}}
        ]}
    })
}

/// A group with an optional parent.
#[must_use]
pub fn group(name: &str, parent: Option<&str>) -> Value {
    let mut group = json!({"$schema": schema("visualContainer", "2.13.0"), "name": name,
        "position":position(), "visualGroup":{"displayName":name, "groupMode":"ScaleMode"}});
    if let Some(parent) = parent {
        group["parentGroupName"] = json!(parent);
    }
    group
}

/// Adds ordered and unlisted pages, optionally reversing folder creation order.
///
/// # Panics
///
/// Panics if the page definitions or index cannot be written.
pub fn put_ordered_pages(tree: &Tree, reverse: bool) {
    let mut defs = [
        ("second", page("summary", "A summary")),
        ("third", page("details", "Middle detail")),
        ("hidden", page("hidden", "A hidden")),
    ];
    defs[2].1["visibility"] = json!("HiddenInViewMode");
    if reverse {
        defs.reverse();
    }
    for (folder, doc) in defs {
        put_page(tree, folder, &doc);
    }
    tree.json(
        &format!("{PAGES}/pages.json"),
        &json!({"$schema": schema("pagesMetadata", "1.1.0"),
            "pageOrder":["summary","home"], "activePageName": "summary", "landingPageName": "home"}),
    );
}

/// Builds a complete synthetic report project.
pub type FixtureBuilder = fn() -> Tree;

/// Model fixtures, separate from the report reference fixtures.
pub const MODEL_FIXTURES: &[(&str, FixtureBuilder)] = &[
    ("base_card_model", base_card_model),
    ("model_measures", model_measures),
    ("bad_tmdl", bad_tmdl),
    ("model_graph", model_graph),
    ("model_context", model_context),
    ("model_calculated", model_calculated),
];

/// A card backed by one table, column and model measure.
///
/// # Panics
///
/// Panics if a fixture part cannot be written.
#[must_use]
pub fn base_card_model() -> Tree {
    let tree = base_card();
    tree.json(
        MODEL_WRAPPER,
        &json!({
            "$schema": "https://developer.microsoft.com/json-schemas/fabric/item/semanticModel/definitionProperties/1.0.0/schema.json",
            "version": "4.0"
        }),
    );
    tree.bytes(
        MODEL_DATABASE,
        b"database 'Example Sales'\n\tcompatibilityLevel: 1600\n",
    );
    tree.bytes(
        MODEL_DEFINITION,
        b"MoDeL Model\n\tculture: en-US\n\tdefaultMode: ImPoRt\n",
    );
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: INT64\n\t\tsummarizeBy: None\n\tmeasure Total = SUM(Sales[Quantity])\n",
    );
    tree
}

/// Ordered table references and two model measures, one fenced and quoted.
///
/// # Panics
///
/// Panics if a fixture part cannot be written.
#[must_use]
pub fn model_measures() -> Tree {
    let tree = base_card_model();
    tree.bytes(
        MODEL_DEFINITION,
        b"model Model\nref table 'Calendar''s Dates'\nREF TABLE sales\n",
    );
    tree.bytes(
        "Example.SemanticModel/definition/tables/Z Dates.tmdl",
        b"table 'Calendar''s Dates'\n",
    );
    tree.bytes(
        "Example.SemanticModel/definition/tables/A Regions.tmdl",
        b"table Regions\n",
    );
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tmeasure Total = SUM(Sales[Quantity])\n\tmeasure 'A''s Total' = ```\n\t\t\tVAR N = 1 + 2  \n\t\tRETURN N\n\n\t\t```\n\t\tformatString: \" 0\"\" units \"\n\t\tisHidden\n\t\tdataType: Decimal\n\tcolumn Quantity\n\t\tdataType: int64\n\t\tdataCategory: Quantity\n\t\tsortByColumn: 'Sort''s Rank'\n\t\tisHidden: false\n\t\tformatString: #,##0\n\tcolumn 'Sort''s Rank'\n\t\tdataType: int64\n\t\tisHidden\n",
    );
    tree
}

/// A malformed table beside an independent, readable table.
///
/// # Panics
///
/// Panics if a fixture part cannot be written.
#[must_use]
pub fn bad_tmdl() -> Tree {
    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\tmeasure Total = ```\n\t\t1\n",
    );
    tree.bytes(
        "Example.SemanticModel/definition/tables/Independent.tmdl",
        b"table Independent\n",
    );
    tree
}

/// Two tables, a hierarchy, and a relationship with qualified column names.
///
/// # Panics
///
/// Panics if a fixture part cannot be written.
#[must_use]
pub fn model_graph() -> Tree {
    let tree = base_card_model();
    tree.bytes(
        MODEL_DEFINITION,
        b"model Model\nref table 'Date.Dim'\nref table Sales\n",
    );
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn 'Date Key'\n\t\tisHidden\n\tcolumn Quantity\n\t\tsortByColumn: 'Date Key'\n\tmeasure Total = SUM(Sales[Quantity])\n",
    );
    tree.bytes(
        MODEL_DATES,
        b"table 'Date.Dim'\n\tcolumn Key\n\t\tdataType: int64\n\tcolumn Year\n\t\tdataType: int64\n\thierarchy 'Calendar''s View'\n\t\tlevel Year\n\t\t\tcolumn: Year\n\t\tlevel Day\n\t\t\tcolumn: 'date.dim'.key\n",
    );
    tree.bytes(
        MODEL_RELATIONSHIPS,
        b"relationship SalesDate\n\tfromColumn: Sales.'Date Key'\n\ttoColumn: 'Date.Dim'.Key\n\tfromCardinality: many\n\ttoCardinality: one\n\tisActive: false\n\tcrossFilteringBehavior: BOTHdirections\n",
    );
    tree
}

/// Model context headers and inert source, policy, and authoring bodies.
///
/// # Panics
///
/// Panics if a fixture part cannot be written.
#[must_use]
pub fn model_context() -> Tree {
    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\tmeasure Total = SUM(Sales[Quantity])\n\tpartition LocalRows = m\n\t\tmode: Default\n\t\tsource = \"ExamplePartitionBody\"\n",
    );
    for (part, body) in [
        (
            "roles/Reader.tmdl",
            "role Reader\n\tmodelPermission: read\n\tmember 'ExampleRoleMember'\n\ttablePermission Sales = \"ExampleRolePredicate\"\n\ttablePermission Other\n\t\tcolumnPermission Internal = none\n",
        ),
        (
            "cultures/en-US.tmdl",
            "cultureInfo en-US\n\tlinguisticMetadata = ```\n\t\t{\"example\":\"ExampleCultureBody\"}\n\t\t```\n",
        ),
        (
            "perspectives/Overview.tmdl",
            "perspective Overview\n\tperspectiveTable ExamplePerspectiveTable\n\t\tperspectiveColumn Quantity\n",
        ),
        (
            "expressions.tmdl",
            "expression Query = \"ExampleExpressionBody\"\n",
        ),
        (
            "dataSources.tmdl",
            "dataSource Local = provider\n\tconnectionString: \"ExampleDataSourceBody\"\n",
        ),
    ] {
        tree.bytes(
            &format!("Example.SemanticModel/definition/{part}"),
            body.as_bytes(),
        );
    }
    tree
}

/// A hierarchy and relationship that use calculated columns.
///
/// # Panics
///
/// Panics if a fixture part cannot be written.
#[must_use]
pub fn model_calculated() -> Tree {
    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity = 1\n\t\tdataType: int64\n\t\tsummarizeBy: None\n\tcolumn 'Date Key' = ```\n\t\tYEAR ( TODAY () )\n\t\t```\n\t\tdataType: int64\n\tmeasure Total = SUM(Sales[Quantity])\n\thierarchy Lines\n\t\tisHidden\n\t\tlevel Quantity\n\t\t\tcolumn: Quantity\n",
    );
    tree.bytes(
        MODEL_DATES,
        b"table 'Date.Dim'\n\tcolumn Key\n\t\tdataType: int64\n",
    );
    tree.bytes(
        MODEL_RELATIONSHIPS,
        b"relationship SalesDate\n\tfromColumn: Sales.'Date Key'\n\ttoColumn: 'Date.Dim'.Key\n",
    );
    tree
}

macro_rules! named_fixtures {
    ($($(#[$doc:meta])* fn $name:ident() $body:block)+) => {
        $(
            $(#[$doc])*
            #[doc = "\n# Panics\n\nPanics if the fixture cannot be written."]
            #[must_use]
            pub fn $name() -> Tree $body
        )+

        /// Complete reference fixtures, keyed by their stable builder function names.
        pub const FIXTURES: &[(&str, FixtureBuilder)] = &[$((stringify!($name), $name)),+];
    };
}

named_fixtures! {
    /// A single report page with a measure card.
    fn base_card() {
        let tree = Tree::project();
        put_page(&tree, "first", &page("home", "Page 1"));
        put_visual(&tree, "first", "card-folder", &card());
        tree
    }

    /// The report has an external model that the reader must not open.
    fn external_model() {
        let tree = base_card();
        tree.json(
            WRAPPER,
            &wrapper(json!({"byConnection":{"connectionString":INVENTED_CONNECTION}})),
        );
        tree
    }

    /// Explicit hierarchy, aggregation, sort and roles for a matrix and other data visuals.
    fn field_bindings() {
        let tree = base_card();
        let aggregation = json!({"Aggregation": {"Expression": column("Amount"), "Function": 0}});
        let level = json!({"HierarchyLevel":{"Expression":{"Hierarchy":{
            "Expression":{"SourceRef":{"Entity":"Sales"}}, "Hierarchy":"Regions"
        }}, "Level":"Country"}});
        put_visual(
            &tree,
            "first",
            "card-folder",
            &visual(
                "matrix",
                json!({"visualType":"pivotTable", "query":{
                    "sortDefinition":{"sort":[{"field":measure("Total"), "direction":"Descending"}]},
                    "queryState":{
                        "Rows":{"projections":[projection(level, "country")]},
                        "Columns":{"projections":[projection(column("Channel"), "channel")]},
                        "Values":{"projections":[projection(aggregation, "amount"), projection(measure("Total"), "total")]}
                    }
                }}),
            ),
        );
        for (i, kind) in [
            "clusteredColumnChart",
            "clusteredBarChart",
            "lineChart",
            "tableEx",
        ]
        .into_iter()
        .enumerate()
        {
            put_visual(
                &tree,
                "first",
                &format!("chart-{i}"),
                &visual(
                    kind,
                    json!({"visualType":kind,
                        "query":{"queryState":{"Values":{"projections":[projection(measure("Total"), "total")]}}}
                    }),
                ),
            );
        }
        tree
    }

    /// Report, page and visual filter scopes, with one unsupported condition.
    fn filter_scopes() {
        let tree = base_card();
        tree.json(REPORT, &json!({"$schema": schema("report", "3.3.0"), "themeCollection": {},
            "filterConfig":{"filters":[{"name":"slot", "field":column("Region"), "restatement": "label"}]}}));
        let mut p = page("home", "Page 1");
        p["filterConfig"] = json!({"filters":[saved_filter()]});
        put_page(&tree, "first", &p);
        let mut visual = card();
        let mut filter = saved_filter();
        filter["filter"]["Where"][0]["Condition"] = json!({"Not":{"Expression":column("Region")}});
        visual["filterConfig"] = json!({"filters":[filter]});
        put_visual(&tree, "first", "card-folder", &visual);
        tree
    }

    /// Nested visual groups with distinct tab order and hidden children.
    fn grouped_layout() {
        let tree = base_card();
        put_visual(&tree, "first", "outer", &group("outer", None));
        put_visual(&tree, "first", "inner", &group("inner", Some("outer")));
        let mut v = card();
        v["parentGroupName"] = json!("inner");
        v["position"]["tabOrder"] = json!(9);
        v["isHidden"] = json!(true);
        put_visual(&tree, "first", "card-folder", &v);
        v["name"] = json!("text");
        v["position"]["tabOrder"] = json!(1);
        put_visual(&tree, "first", "other", &v);
        tree
    }

    /// Individual visual refusals that leave a supported sibling readable.
    fn leaf_refusals() {
        let tree = base_card();
        let folder = format!("{PAGES}/first/visuals");
        tree.bytes(&format!("{folder}/bad/visual.json"), b"{");
        tree.bytes(&format!("{folder}/missing/mobile.json"), b"not JSON");
        let mut future = card();
        future["$schema"] = json!(schema("visualContainer", "2.13.1"));
        put_visual(&tree, "first", "future", &future);
        put_visual(
            &tree,
            "first",
            "unknown",
            &visual("unknown", json!({"visualType":"inventedType"})),
        );
        let mut unknown = card();
        unknown["name"] = json!("future-key");
        unknown["invented"] = json!({"payload":[1,2]});
        put_visual(&tree, "first", "unknown-key", &unknown);
        let mut invalid = card();
        invalid["name"] = json!("invalid");
        invalid["position"]["width"] = json!(-1);
        put_visual(&tree, "first", "invalid", &invalid);
        tree
    }

    /// A registered raster and theme, an unused payload, and literal visual content.
    fn literal_visuals() {
        let tree = base_card();
        tree.bytes(&format!("{STATIC}/pixel.png"), &png());
        tree.bytes(&format!("{STATIC}/unused.txt"), b"not a supported payload");
        tree.json(
            &format!("{STATIC}/Palette.json"),
            &json!({"name": "Palette", "dataColors":["#12AB34", "#ABCDEF"]}),
        );
        let theme = |name, kind| {
            json!({"name":name, "type":kind,
            "reportVersionAtImport":{"visual":"2.8.0", "page":"2.1.0", "report":"3.3.0"}})
        };
        tree.json(REPORT, &json!({"$schema": schema("report", "3.3.0"),
            "themeCollection":{"baseTheme":theme("Base","SharedResources"), "customTheme":theme("Palette.json","RegisteredResources")},
            "resourcePackages":[{"name":"RegisteredResources","type":"RegisteredResources","items":[
                {"name":"Raster","type":"Image","path":"pixel.png"},
                {"name":"Palette.json","type":"CustomTheme","path":"Palette.json"}
            ]}]}));

        put_visual(
            &tree,
            "first",
            "artwork",
            &visual(
                "picture",
                json!({"visualType":"image",
                    "objects":{"general":[{"properties":{"imageUrl":{"expr":{"ResourcePackageItem":{
                        "PackageName":"RegisteredResources", "PackageType":1, "ItemName":"Raster"
                    }}}}}]},
                    "visualContainerObjects":{"title":[{"properties":{"text":literal("'A title'")}}]}
                }),
            ),
        );
        put_visual(
            &tree,
            "first",
            "text",
            &visual(
                "greeting",
                json!({"visualType":"textbox",
                    "objects":{"general":[{"properties":{"paragraphs":[
                        {"textRuns":[{"value":"Example"}, {"value":" text"}]},
                        {"textRuns":[{"value":"Second paragraph"}]}
                    ]}}]}
                }),
            ),
        );
        put_visual(
            &tree,
            "first",
            "shape",
            &visual(
                "shape",
                json!({"visualType":"shape",
                    "objects":{"shape":[{"properties":{"tileShape":literal("'rectangle'")}}]}
                }),
            ),
        );
        tree
    }

    /// A bookmark group, an explicit tooltip binding and three action targets.
    fn navigation_bookmarks() {
        let tree = base_card();
        let mut tooltip = page("tooltip", "Example tooltip");
        tooltip["type"] = json!("Tooltip");
        tooltip["visibility"] = json!("HiddenInViewMode");
        tooltip["pageBinding"] = json!({"name":"binding", "type":"Tooltip",
            "parameters":[{"name":"region", "fieldExpr":column("Region")}]});
        put_page(&tree, "tooltip", &tooltip);
        tree.json(&format!("{BOOKMARKS}/page.bookmark.json"), &json!({
            "$schema":schema("bookmark","2.1.0"), "name":"bookmark", "displayName":"Saved page",
            "options":{"suppressData":true,"targetVisualNames":["card"]},
            "explorationState":{"version":"1.3", "activeSection":"home","sections":{"home":{"visualContainers":{}}}}
        }));
        tree.json(
            &format!("{BOOKMARKS}/bookmarks.json"),
            &json!({"$schema":schema("bookmarksMetadata","1.0.0"),
            "items":[{"name":"group", "displayName":"Saved pages", "children":[{"name":"bookmark"}]}]}),
        );
        for (name, kind, key, target) in [
            ("open-bookmark", "Bookmark", "bookmark", "'bookmark'"),
            ("open-page", "PageNavigation", "navigationSection", "'tooltip'"),
            ("open-url", "WebUrl", "webUrl", "'https://example.invalid/path'"),
        ] {
            let mut properties = json!({"show":literal("false"), "type":literal(&format!("'{kind}'"))});
            properties[key] = literal(target);
            put_visual(
                &tree,
                "first",
                name,
                &visual(
                    name,
                    json!({"visualType":"actionButton",
                    "visualContainerObjects":{"visualLink":[{"properties":properties}]}}),
                ),
            );
        }
        tree
    }

    /// A report with saved page order, a landing page and unlisted pages.
    fn ordered_pages() {
        let tree = base_card();
        put_ordered_pages(&tree, false);
        tree
    }

    /// A local report measure with an expression over two lines.
    fn report_extensions() {
        let tree = base_card();
        tree.json(
            "Example.Report/definition/reportExtensions.json",
            &json!({"$schema": schema("reportExtension","1.0.0"), "name":"Local",
                "entities":[{"name":"Sales", "measures":[{"name":"Total", "dataType":"Integer", "expression":"1 +\n2",
                "formatString":"0", "hidden":true}]}]}),
        );
        tree
    }

    /// Two pages with explicitly synchronized slicers and one saved interaction.
    fn selector_sync() {
        let tree = base_card();
        let mut p = page("another", "Another page");
        p["visualInteractions"] = json!([{"source":"selector", "target":"card", "type":"NoFilter"}]);
        put_page(&tree, "another", &p);
        put_visual(&tree, "another", "card-folder", &card());
        let mut selector = visual(
            "selector",
            json!({"visualType":"slicer",
                "objects":{"data":[{"properties":{"mode":literal("'Dropdown'")}}]},
                "query":{"queryState":{"Values":{"projections":[projection(column("Region"), "region")]}}},
                "syncGroup":{"groupName":"a","fieldChanges":false,"filterChanges":true}}),
        );
        selector["filterConfig"] = json!({"filters":[saved_filter()]});
        put_visual(&tree, "first", "selector", &selector);
        put_visual(&tree, "another", "selector", &selector);
        tree
    }

    /// A report page with an annotation that the summary omits.
    fn cli_page() {
        use cli_sentinels::{ANNOTATION_NAME, ANNOTATION_VALUE, PAGE_FOLDER, PAGE_LABEL, PAGE_NAME};

        let tree = Tree::project();
        let mut doc = page(PAGE_NAME, PAGE_LABEL);
        doc["annotations"] = json!([{"name": ANNOTATION_NAME, "value": ANNOTATION_VALUE}]);
        put_page(&tree, PAGE_FOLDER, &doc);
        tree
    }

    /// A report page with a refused visual of an unknown type.
    fn cli_refused_visual() {
        use cli_sentinels::{PAGE_FOLDER, REFUSED_FOLDER, REFUSED_KIND, REFUSED_NAME};

        let tree = cli_page();
        put_visual(
            &tree,
            PAGE_FOLDER,
            REFUSED_FOLDER,
            &visual(REFUSED_NAME, json!({"visualType": REFUSED_KIND})),
        );
        tree
    }

    /// A report with several kinds of source text that the summary omits.
    fn summary_redaction() {
        use cli_sentinels::{
            EXPRESSION, LITERAL, OPTION, PAGE_FOLDER, UNKNOWN_PROPERTY, UNKNOWN_VALUE, VISUAL_FOLDER,
            VISUAL_NAME,
        };

        let tree = cli_page();
        tree.json(
            WRAPPER,
            &wrapper(json!({"byConnection": {"connectionString": ""}})),
        );
        put_visual(
            &tree,
            PAGE_FOLDER,
            VISUAL_FOLDER,
            &visual(
                VISUAL_NAME,
                json!({
                    "visualType": "shape",
                    "objects": {"shape": [{"properties": {"tileShape": literal(&format!("'{OPTION}'"))}}]},
                    "visualContainerObjects": {"title": [{"properties": {"text": literal(&format!("'{LITERAL}'"))}}]}
                }),
            ),
        );
        tree.json(
            "Example.Report/definition/reportExtensions.json",
            &json!({
                "$schema": schema("reportExtension", "1.0.0"),
                "name": "SummaryExtension",
                "entities": [{"name": "SummaryEntity", "measures": [{
                    "name": "SummaryMeasure", "dataType": "Integer", "expression": EXPRESSION
                }]}]
            }),
        );
        let mut doc = json!({"$schema": schema("report", "3.3.0"), "themeCollection": {}});
        doc[UNKNOWN_PROPERTY] = json!(UNKNOWN_VALUE);
        tree.json(REPORT, &doc);
        tree
    }

    /// A registration with an invalid path and a custom theme that names no registered item.
    fn refused_resources() {
        let tree = base_card();
        tree.json(REPORT, &json!({"$schema": schema("report", "3.3.0"),
            "themeCollection":{"customTheme":{"name":"Absent.json", "type":"RegisteredResources",
                "reportVersionAtImport":{"visual":"2.8.0", "page":"2.1.0", "report":"3.3.0"}}},
            "resourcePackages":[{"name":"RegisteredResources", "type":"RegisteredResources",
                "items":[{"name":"Raster", "type":"Image", "path":false}]}]}));
        tree
    }
}

fn png() -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], bytes: &[u8]) {
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(bytes);
        let mut crc = 0xffff_ffffu32;
        for &byte in kind.iter().chain(bytes) {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let bit = crc & 1;
                crc = (crc >> 1) ^ (0xedb8_8320 * bit);
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    chunk(
        &mut out,
        b"IDAT",
        &[
            0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, 0, 0, 0, 0, 0, 0, 5, 0, 1,
        ],
    );
    chunk(&mut out, b"IEND", &[]);
    out
}
