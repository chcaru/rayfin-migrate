//! Synthetic TMDL coverage, catalog and recovery cases.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::unwrap_used,
    reason = "fixture construction and assertions do not read untrusted input"
)]

use std::fs;

use rfm_ir::coverage::Counts;
use rfm_powerbi::inventory::{Inventory, ModelContextKind};
use rfm_powerbi::{
    Bound, Entry, Limit, Limits, ModelBinding, codes, open_inventory, open_inventory_with,
};
use rfm_testkit::powerbi::{
    MODEL_DATABASE, MODEL_DATES, MODEL_DEFINITION, MODEL_RELATIONSHIPS, MODEL_SALES, MODEL_WRAPPER,
    WRAPPER, bad_tmdl, base_card_model, model_calculated, model_context, model_graph,
    model_measures, wrapper,
};
use serde_json::json;

fn counts(out: &Inventory, consumed: u64, generic: u64, ignored: u64, unhandled: u64) {
    let tmdl = out.coverage.tmdl;
    assert_eq!(
        (
            tmdl.total,
            tmdl.consumed,
            tmdl.generic,
            tmdl.ignored,
            tmdl.unhandled
        ),
        (
            consumed + ignored + unhandled,
            consumed,
            generic,
            ignored,
            unhandled
        )
    );
}

#[test]
fn base_card_reads_the_bound_model_from_both_report_entries() {
    let tree = base_card_model();
    fs::rename(
        tree.root().join("Example.SemanticModel"),
        tree.root().join("Selected.SemanticModel"),
    )
    .unwrap();
    tree.json(
        WRAPPER,
        &wrapper(json!({"byPath":{"path":"../Selected.SemanticModel"}})),
    );
    tree.bytes(MODEL_DATABASE, b"unrelated and not TMDL");
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let direct = open_inventory(tree.root(), Entry::Report(WRAPPER)).unwrap();
    assert!(
        matches!(&out.source.model, ModelBinding::Local { path, present: true }
        if path.as_str() == "Selected.SemanticModel")
    );
    assert_eq!(out.source.content_key, direct.source.content_key);
    assert!(out.report_status.read);
    assert_eq!((out.counts.pages, out.counts.visuals), (1, 1));
    assert_eq!(
        (
            out.counts.model_tables,
            out.counts.model_columns,
            out.counts.model_measures,
            out.counts.measures
        ),
        (1, 1, 1, 0)
    );
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert!(out.coverage.complete);
    counts(&out, 11, 1, 0, 0);
    let model = out.model.unwrap();
    assert!(model.status.read);
    let database = model.database.unwrap();
    assert_eq!(database.name.as_deref(), Some("Example Sales"));
    assert_eq!(database.compatibility_level, Some(1600));
    let definition = model.definition.unwrap();
    assert_eq!(definition.name.as_deref(), Some("Model"));
    assert_eq!(definition.culture.as_deref(), Some("en-US"));
    assert_eq!(definition.default_mode.as_deref(), Some("import"));
    let sales = &model.tables[0];
    assert_eq!(sales.name.as_deref(), Some("Sales"));
    let column = &sales.columns[0];
    assert_eq!(column.name.as_str(), "Quantity");
    assert_eq!(column.data_type.as_deref(), Some("int64"));
    assert_eq!(column.summarize_by.as_deref(), Some("none"));
    let measure = &sales.measures[0];
    assert_eq!(measure.expression.as_deref(), Some("SUM(Sales[Quantity])"));
    assert!(measure.data_type.is_none());
}

#[test]
fn overbound_model_paths_refuse_only_the_model() {
    for (dir, bound, limits) in [
        (
            "d/".repeat(13) + "Example.SemanticModel",
            Bound::PathDepth,
            Limits::default(),
        ),
        (
            "a".repeat(76) + "/M.SemanticModel",
            Bound::PathBytes,
            Limits {
                max_path_bytes: 108,
                ..Limits::default()
            },
        ),
    ] {
        let tree = base_card_model();
        let target = tree.root().join(&dir);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::rename(tree.root().join("Example.SemanticModel"), target).unwrap();
        tree.json(
            WRAPPER,
            &wrapper(json!({"byPath":{"path":format!("../{dir}")}})),
        );

        let out = open_inventory_with(tree.root(), Entry::Project, limits).unwrap_or_else(|e| {
            panic!("an overbound model must not end the report read: {bound:?}: {e}")
        });
        assert!(out.report_status.read);
        assert_eq!((out.counts.pages, out.counts.visuals), (1, 1));
        assert!(matches!(
            &out.source.model, ModelBinding::Local { path, present: true }
                if path.as_str() == dir.as_str()
        ));
        let model = out.model.unwrap();
        assert!(!model.status.read);
        assert_eq!(model.status.refused_by, Some(codes::READ_LIMIT));
        assert!(model.tables.is_empty());
        assert_eq!(
            out.pages[0].visuals[0]
                .query
                .as_ref()
                .unwrap()
                .binding
                .as_ref()
                .unwrap()
                .refused_by,
            Some(codes::READ_LIMIT)
        );
        assert!(out.limit_refusals.iter().any(|entry| {
            entry.limit.bound == bound
                && entry.position.as_ref().is_some_and(|position| {
                    position
                        .document
                        .as_ref()
                        .is_some_and(|doc| doc.as_str() == dir.as_str())
                })
        }));
    }
}

#[test]
fn hierarchy_visibility_preserves_true_false_and_absent() {
    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcolumn Quantity\n\tmeasure Total = 1\n\
          \thierarchy Hidden\n\t\tisHidden\n\t\tlevel Quantity\n\t\t\tcolumn: Quantity\n\
          \thierarchy Shown\n\t\tisHidden: false\n\t\tlevel Quantity\n\t\t\tcolumn: Quantity\n\
          \thierarchy Unspecified\n\t\tlevel Quantity\n\t\t\tcolumn: Quantity\n",
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let model = out.model.as_ref().unwrap();
    let flags: Vec<_> = model.tables[0]
        .hierarchies
        .iter()
        .map(|hierarchy| serde_json::to_value(hierarchy).unwrap()["hidden"].as_bool())
        .collect();
    assert_eq!(
        flags,
        [Some(true), Some(false), None],
        "hierarchy visibility is a decoded flag"
    );
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
}

#[test]
fn calculated_columns_keep_opaque_dax_and_bind_in_model_topology() {
    let tree = model_calculated();
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let model = out.model.as_ref().unwrap();
    let sales = model
        .tables
        .iter()
        .find(|table| table.name.as_deref() == Some("Sales"))
        .unwrap();
    let date = model
        .tables
        .iter()
        .find(|table| table.name.as_deref() == Some("Date.Dim"))
        .unwrap();
    let expressions: Vec<_> = sales
        .columns
        .iter()
        .map(|column| {
            (
                column.name.as_str(),
                serde_json::to_value(column).unwrap()["expression"].clone(),
            )
        })
        .collect();
    assert_eq!(
        expressions,
        [
            ("Date Key", json!("YEAR ( TODAY () )")),
            ("Quantity", json!("1"))
        ],
        "calculated columns retain DAX in inline and fenced forms"
    );
    assert!(
        serde_json::to_value(&date.columns[0])
            .unwrap()
            .get("expression")
            .is_none()
    );
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert!(model.status.read);
    let c = &out.counts;
    assert_eq!(
        [
            c.model_tables,
            c.model_columns,
            c.model_measures,
            c.model_hierarchies,
            c.model_levels,
            c.model_relationships,
            c.not_read
        ],
        [2, 3, 1, 1, 1, 1, 0]
    );
    assert!(
        out.pages[0].visuals[0]
            .query
            .as_ref()
            .unwrap()
            .binding
            .as_ref()
            .unwrap()
            .ready
    );
    counts(&out, 25, 3, 0, 0);
}

#[test]
fn desktop_culture_declarations_read_the_header_and_ignore_the_body() {
    const CULTURE: &str = "Example.SemanticModel/definition/cultures/en-US.tmdl";
    let tree = base_card_model();
    tree.bytes(
        CULTURE,
        b"cultureInfo en-US\n\t/// Translation description\n\ttranslations\n\t\ttable Sales\n\t\t\tcolumn Quantity\n\t\t\t\ttranslatedCaption: Units\n",
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let model = out.model.as_ref().unwrap();
    assert_eq!(
        model
            .context
            .iter()
            .filter(|item| item.status.read && item.kind == ModelContextKind::Culture)
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["en-US"],
        "read the Desktop cultureInfo declaration"
    );
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.coverage.ignored_by_rule.authoring_metadata, 1);
    assert_eq!(out.coverage.ignored_by_rule.model_remains_in_place, 4);

    tree.bytes(CULTURE, b"culture en-US\n");
    let old = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(old.model.as_ref().unwrap().context.is_empty());
    assert_eq!(
        old.diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect::<Vec<_>>(),
        [codes::UNHANDLED_ELEMENT.as_str()]
    );
}

#[test]
fn model_measures_keep_opaque_fenced_text_and_declared_catalog_order() {
    let tree = model_measures();
    let reversed = model_measures();
    let paths = [
        MODEL_SALES,
        "Example.SemanticModel/definition/tables/Z Dates.tmdl",
        "Example.SemanticModel/definition/tables/A Regions.tmdl",
    ];
    for path in paths {
        reversed.remove(path);
    }
    for path in paths.into_iter().rev() {
        reversed.bytes(path, &fs::read(tree.root().join(path)).unwrap());
    }
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let other = open_inventory(reversed.root(), Entry::Project).unwrap();
    assert_eq!(
        serde_json::to_vec(&out).unwrap(),
        serde_json::to_vec(&other).unwrap()
    );
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let model = out.model.unwrap();
    assert_eq!(
        model
            .tables
            .iter()
            .map(|t| t.name.as_deref())
            .collect::<Vec<_>>(),
        [Some("Calendar's Dates"), Some("Sales"), Some("Regions")]
    );
    let definition = model.definition.unwrap();
    assert!(definition.culture.is_none());
    assert!(definition.default_mode.is_none());
    assert_eq!(definition.table_order[1].name.as_str(), "sales");
    let sales = &model.tables[1];
    assert_eq!(
        sales
            .measures
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>(),
        ["A's Total", "Total"]
    );
    let measure = &sales.measures[0];
    assert_eq!(
        measure.expression.as_deref(),
        Some("\tVAR N = 1 + 2  \nRETURN N\n")
    );
    assert_eq!(measure.data_type.as_deref(), Some("decimal"));
    assert_eq!(measure.hidden, Some(true));
    assert_eq!(measure.format_string.as_deref(), Some(" 0\" units "));
    let quantity = &sales.columns[0];
    assert_eq!(quantity.data_category.as_deref(), Some("Quantity"));
    assert_eq!(quantity.hidden, Some(false));
    assert_eq!(quantity.format_string.as_deref(), Some("#,##0"));
    assert_eq!(quantity.sort_by_column.as_deref(), Some("Sort's Rank"));
    assert_eq!(sales.columns[1].hidden, Some(true));
}

#[test]
fn bad_tmdl_refuses_the_entire_table_at_the_fault_and_keeps_its_sibling() {
    let tree = bad_tmdl();
    for (text, line, column) in [
        (None, 4, 2),
        (
            Some(b"table Sales\n\tcolumn Quantity\n\t\t\tdataType: int64\n".as_slice()),
            3,
            4,
        ),
        (Some(b"table 'Sales\n".as_slice()), 1, 1),
        (Some(b"table Sales\n\t\xff".as_slice()), 2, 2),
    ] {
        if let Some(text) = text {
            tree.bytes(MODEL_SALES, text);
        }
        let out = open_inventory(tree.root(), Entry::Project).unwrap();
        assert!(out.report_status.read);
        assert_eq!(out.coverage.unscanned, 1);
        assert!(!out.coverage.complete);
        counts(&out, 6, 0, 0, 0);
        let diagnostic = out
            .diagnostics
            .iter()
            .find(|d| d.code == codes::MALFORMED_TMDL)
            .unwrap();
        let loc = diagnostic.location.as_ref().unwrap();
        assert_eq!(loc.document.as_ref().unwrap().as_str(), MODEL_SALES);
        assert_eq!((loc.line, loc.column), (line, column));
        let model = out.model.unwrap();
        assert!(model.status.read);
        let bad = model.tables.iter().find(|t| !t.status.read).unwrap();
        assert_eq!(bad.status.refused_by, Some(codes::MALFORMED_TMDL));
        assert!(bad.name.is_none() && bad.columns.is_empty() && bad.measures.is_empty());
        assert!(
            model
                .tables
                .iter()
                .any(|t| t.status.read && t.name.as_deref() == Some("Independent"))
        );
    }
}

#[test]
fn unresolved_table_order_distinguishes_unread_identities_from_missing_tables() {
    const SAME_NAME_FILE: &str = "Example.SemanticModel/definition/tables/Target.tmdl";
    let tree = base_card_model();
    tree.bytes(
        MODEL_DEFINITION,
        b"model Model\nref table Sales\nref table Target\n",
    );
    tree.bytes(SAME_NAME_FILE, b"table 'Unclosed\n");
    tree.bytes(MODEL_DATES, b"table 'Unclosed\n");
    for incomplete in [true, false] {
        if !incomplete {
            tree.bytes(SAME_NAME_FILE, b"table Different\n");
            tree.bytes(MODEL_DATES, b"table Calendar\n");
        }
        let out = open_inventory(tree.root(), Entry::Project).unwrap();
        let diagnostic = out
            .diagnostics
            .iter()
            .find(|diagnostic| {
                let position = diagnostic.location.as_ref().unwrap();
                position.path == "/model/ref/table" && position.line == 3
            })
            .unwrap();
        if incomplete {
            assert_ne!(
                diagnostic.code,
                codes::DANGLING_REFERENCE,
                "an unread table may still declare the referenced identity"
            );
            assert_eq!(diagnostic.code, codes::MODEL_DEPENDENCY);
            assert!(diagnostic.message.contains(SAME_NAME_FILE));
            assert!(diagnostic.message.contains(MODEL_DATES));
        } else {
            assert_eq!(diagnostic.code, codes::DANGLING_REFERENCE);
        }
        let model = out.model.as_ref().unwrap();
        let definition = model.definition.as_ref().unwrap();
        assert!(out.report_status.read);
        assert!(definition.table_order[0].status.read);
        for status in [
            &definition.table_order[1].status,
            &definition.status,
            &model.status,
        ] {
            assert_eq!(status.refused_by.as_ref(), Some(&diagnostic.code));
        }
        assert!(out.excluded_parts.iter().any(|part| {
            part.position.document.as_ref().unwrap().as_str() == MODEL_DEFINITION
                && part.refused_by.as_ref() == Some(&diagnostic.code)
        }));
        let query = out.pages[0].visuals[0].query.as_ref().unwrap();
        assert!(!query.binding.as_ref().unwrap().ready);
    }
}

#[test]
fn counts_unknown_declarations_and_metadata_without_retaining_their_values() {
    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\t/// Owner note\n\t/// Next line\n\tcolumn Quantity\n\t\tdataType: int64\n\t\tdisplayFolder: Draft folder\n\t\tlineageTag: ExampleTag\n\t\tunfamiliarProperty: UnknownValue\n\tunfamiliarDeclaration UnknownName\n\t\tflag: true\n\tcalculationGroup Years\n\t\tlevel Group\n\t\t\tcolumn: Quantity\n\tmeasure Total = 1\n",
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    counts(&out, 10, 1, 3, 6);
    assert_eq!(out.coverage.ignored_by_rule.authoring_metadata, 3);
    assert!(out.coverage.complete);
    let mut positions = out
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::UNHANDLED_ELEMENT)
        .map(|d| {
            let p = d.location.as_ref().unwrap();
            (p.line, p.path.as_str())
        })
        .collect::<Vec<_>>();
    positions.sort_unstable();
    assert_eq!(positions, [(8, "/table/column"), (9, "/table")]);
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == codes::UNSUPPORTED_CONSTRUCT)
    );
    let json = serde_json::to_string(&out).unwrap();
    for omitted in [
        "Owner note",
        "Draft folder",
        "ExampleTag",
        "UnknownValue",
        "UnknownName",
        "Years",
    ] {
        assert!(!json.contains(omitted), "{omitted}");
    }
    assert_eq!(
        (
            out.counts.model_tables,
            out.counts.model_columns,
            out.counts.model_measures
        ),
        (1, 1, 1)
    );
}

#[test]
fn unmapped_nameless_declarations_count_their_subtrees_without_refusing_the_table() {
    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tcalculationGroup\n\t\tprecedence: 1\n\tunfamiliarDeclaration = 7\n\t\tordinal: 1\n\tcolumn Quantity\n\t\tdataType: int64\n\t\tsummarizeBy: none\n\tmeasure Total = 1\n",
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    counts(&out, 11, 1, 0, 5);
    assert!(out.coverage.complete);
    let mut findings = out
        .diagnostics
        .iter()
        .map(|d| {
            let pos = d.location.as_ref().unwrap();
            (pos.line, pos.path.as_str(), d.code.clone())
        })
        .collect::<Vec<_>>();
    findings.sort_unstable();
    assert_eq!(
        findings,
        [
            (2, "/table", codes::UNSUPPORTED_CONSTRUCT),
            (4, "/table", codes::UNHANDLED_ELEMENT),
        ]
    );
    assert!(out.model.as_ref().unwrap().tables[0].status.read);
    assert_eq!(out.counts.model_measures, 1);
}

fn check_nameless_field(source: &[u8]) {
    let tree = base_card_model();
    tree.bytes(MODEL_SALES, source);
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let codes: Vec<_> = out.diagnostics.iter().map(|d| &d.code).collect();
    assert_eq!(
        codes,
        [&codes::INVALID_VALUE],
        "a declaration without a name is malformed"
    );
    let table = &out.model.as_ref().unwrap().tables[0];
    assert!(table.status.read);
    assert!(table.columns.is_empty());
    assert_eq!(table.measures.len(), 1);
}

#[test]
fn a_nameless_column_is_invalid() {
    check_nameless_field(b"table Sales\n\tcolumn\n\t\tdataType: int64\n\tmeasure Total = 1\n");
}

#[test]
fn a_nameless_measure_is_invalid() {
    check_nameless_field(b"table Sales\n\tmeasure = 0\n\tmeasure Total = 1\n");
}

#[test]
fn a_nameless_table_is_invalid() {
    let tree = base_card_model();
    tree.bytes(MODEL_SALES, b"table\n");
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let table = &out.model.as_ref().unwrap().tables[0];
    assert_eq!(table.status.refused_by, Some(codes::INVALID_VALUE));
    assert!(!out.diagnostics.is_empty());
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.code == codes::INVALID_VALUE),
        "the nameless table must not be reported as unsupported"
    );
}

#[test]
fn nameless_references_are_invalid() {
    for reference in ["ref column", "ref measure", "ref table"] {
        let tree = base_card_model();
        tree.bytes(
            MODEL_SALES,
            format!("table Sales\n\t{reference}\n").as_bytes(),
        );
        let out = open_inventory(tree.root(), Entry::Project).unwrap();
        let table = &out.model.as_ref().unwrap().tables[0];
        assert_eq!(
            table.status.refused_by,
            Some(codes::INVALID_VALUE),
            "{reference} needs an object name"
        );
    }
}

#[test]
fn named_field_references_remain_unsupported() {
    let tree = base_card_model();
    tree.bytes(
        MODEL_SALES,
        b"table Sales\n\tref column Quantity\n\tref measure Other\n\tmeasure Total = 1\n",
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let codes: Vec<_> = out.diagnostics.iter().map(|d| &d.code).collect();
    assert_eq!(codes, [&codes::UNSUPPORTED_CONSTRUCT; 2]);
    assert!(out.model.as_ref().unwrap().tables[0].status.read);
}

#[test]
fn a_space_indented_expression_cannot_establish_its_own_indent_width() {
    let tree = base_card_model();
    tree.bytes(
        "Example.SemanticModel/definition/expressions.tmdl",
        b"expression X =\n    let n = 1 in n\n    lineageTag: synthetic\n",
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let finding = out
        .diagnostics
        .iter()
        .find(|d| d.code == codes::MALFORMED_TMDL)
        .expect("an expression body must not silently swallow its properties");
    let at = finding.location.as_ref().unwrap();
    assert_eq!((at.line, at.column), (2, 5));
}

#[test]
fn deferred_model_files_are_unscanned_and_editor_files_are_ignored() {
    let tree = base_card_model();
    for relative in [
        "definition/hierarchies.tmdl",
        "definition/functions.tmdl",
        ".pbi/cache.abf",
        ".platform",
        "diagramLayout.json",
        "DAXQueries/Example.dax",
        "TMDLScripts/Example.tmdl",
    ] {
        tree.bytes(&format!("Example.SemanticModel/{relative}"), b"\xff");
    }
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    counts(&out, 11, 1, 0, 0);
    assert_eq!(out.coverage.ignored_by_rule.editor_state, 5);
    assert_eq!(out.coverage.unscanned, 2);
    assert_eq!(
        out.excluded_parts
            .iter()
            .filter(|p| p.refused_by == Some(codes::UNSUPPORTED_CONSTRUCT))
            .count(),
        2
    );
    assert!(out.model.as_ref().unwrap().status.read);
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == codes::MODEL_UNSCANNED || d.code == codes::MALFORMED_TMDL)
    );
    let Counts {
        total,
        consumed,
        ignored,
        unhandled,
        ..
    } = out.coverage.parts;
    assert_eq!(total, consumed + ignored + unhandled);
    tree.bytes(
        "Example.SemanticModel/definition/functions.tmdl",
        b"function Unselected = 1",
    );
    let repeated = open_inventory(tree.root(), Entry::Project).unwrap();
    assert_eq!(out.source.content_key, repeated.source.content_key);
}

#[test]
fn model_graph_keeps_authored_hierarchy_order_and_only_explicit_relationship_values() {
    let tree = model_graph();
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(
        (
            out.counts.model_hierarchies,
            out.counts.model_levels,
            out.counts.model_relationships
        ),
        (1, 2, 1)
    );
    let model = out.model.unwrap();
    let dates = &model.tables[0];
    assert_eq!(dates.name.as_deref(), Some("Date.Dim"));
    let hierarchy = &dates.hierarchies[0];
    assert_eq!(hierarchy.name.as_str(), "Calendar's View");
    assert_eq!(hierarchy.levels[0].name.as_str(), "Year");
    assert_eq!(hierarchy.levels[1].name.as_str(), "Day");
    assert_eq!(
        hierarchy.levels[1].column.as_ref().unwrap().column.as_str(),
        "key"
    );
    let relation = &model.relationships[0];
    assert_eq!(
        relation.from_column.as_ref().unwrap().column.as_str(),
        "Date Key"
    );
    assert_eq!(
        relation.to_column.as_ref().unwrap().table.as_deref(),
        Some("Date.Dim")
    );
    assert_eq!(relation.active, Some(false));
    assert_eq!(relation.from_cardinality.as_deref(), Some("many"));
    assert_eq!(relation.to_cardinality.as_deref(), Some("one"));
    assert_eq!(
        relation.cross_filtering_behavior.as_deref(),
        Some("bothDirections")
    );
    assert_eq!(model.tables[1].columns[0].hidden, Some(true));
    assert_eq!(
        model.tables[1].columns[1].sort_by_column.as_deref(),
        Some("Date Key")
    );
}

#[test]
fn a_dangling_endpoint_and_level_are_located_without_refusing_independent_entries() {
    let tree = model_graph();
    tree.bytes(MODEL_DATES, b"table 'Date.Dim'\n\tcolumn Year\n\thierarchy Calendar\n\t\tlevel Year\n\t\t\tcolumn: Year\n\t\tlevel Day\n\t\t\tcolumn: Missing\n");
    tree.bytes(MODEL_RELATIONSHIPS, b"relationship SalesDate\n\tfromColumn: Sales.'Date Key'\n\ttoColumn: 'Date.Dim'.Key\nrelationship Independent\n\tfromColumn: Sales.'Date Key'\n\ttoColumn: 'Date.Dim'.Year\n");
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let model = out.model.unwrap();
    let levels = &model.tables[0].hierarchies[0].levels;
    assert!(levels[0].status.read);
    assert_eq!(levels[1].status.refused_by, Some(codes::DANGLING_REFERENCE));
    let relations = &model.relationships;
    assert!(relations[0].status.read);
    assert_eq!(
        (
            relations[0].active,
            relations[0].from_cardinality.as_deref()
        ),
        (None, None)
    );
    assert_eq!(
        relations[1].status.refused_by,
        Some(codes::DANGLING_REFERENCE)
    );
    let mut failures = out
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::DANGLING_REFERENCE)
        .map(|d| {
            let pos = d.location.as_ref().unwrap();
            (pos.path.as_str(), pos.line)
        })
        .collect::<Vec<_>>();
    failures.sort_unstable();
    assert_eq!(
        failures,
        [
            ("/relationship/toColumn", 3),
            ("/table/hierarchy/level/column", 7)
        ]
    );
}

#[test]
fn model_context_keeps_headers_and_modes_but_not_source_or_policy_bodies() {
    let tree = model_context();
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.counts.model_context, 5);
    assert_eq!(out.counts.model_partitions, 1);
    assert_eq!(out.coverage.ignored_by_rule.model_remains_in_place, 13);
    assert_eq!(out.coverage.tmdl.ignored, 13);
    assert_eq!(out.coverage.tmdl.unhandled, 0);
    assert!(out.coverage.complete);
    let json = serde_json::to_string(&out).unwrap();
    for body in [
        "ExamplePartitionBody",
        "ExampleRoleMember",
        "ExampleRolePredicate",
        "Internal",
        "ExampleCultureBody",
        "ExamplePerspectiveTable",
        "ExampleExpressionBody",
        "ExampleDataSourceBody",
    ] {
        assert!(!json.contains(body));
    }
    let model = out.model.unwrap();
    assert_eq!(
        model.tables[0].partitions[0].mode.as_deref(),
        Some("default")
    );
    assert_eq!(
        model
            .context
            .iter()
            .map(|entry| entry.kind)
            .collect::<Vec<_>>(),
        [
            ModelContextKind::Role,
            ModelContextKind::Culture,
            ModelContextKind::Perspective,
            ModelContextKind::Expression,
            ModelContextKind::DataSource
        ]
    );
    assert_eq!(model.context[0].name.as_str(), "Reader");
    assert_eq!(model.context[0].role_filters, Some(1));
}

#[test]
fn tmdl_capable_payload_versions_do_not_unpin_the_wrapper_schema() {
    const SCHEMA: &str = "https://developer.microsoft.com/json-schemas/fabric/item/semanticModel/definitionProperties/1.0.0/schema.json";
    let tree = base_card_model();
    for version in ["4.99", "5.0"] {
        tree.json(
            MODEL_WRAPPER,
            &json!({"$schema": SCHEMA, "version": version}),
        );
        let out = open_inventory(tree.root(), Entry::Project).unwrap();
        assert!(out.model.unwrap().status.read);
        assert_eq!(out.counts.model_tables, 1);
    }

    tree.json(
        MODEL_WRAPPER,
        &json!({"$schema": SCHEMA.replace("1.0.0", "1.99.0"), "version": "5.0"}),
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert_eq!(
        out.model.unwrap().status.refused_by,
        Some(codes::UNSUPPORTED_VERSION),
    );
    let finding = out.diagnostics.iter().next().unwrap();
    assert_eq!(finding.location.as_ref().unwrap().path, "/$schema");
    assert_eq!(out.counts.model_tables, 0);
}

#[test]
fn refusing_a_model_root_does_not_refuse_the_report_or_scan_its_tables() {
    let tree = base_card_model();
    tree.bytes(MODEL_DATABASE, b"database\n\tcompatibilityLevel: 1199\n");
    for (remove, code) in [
        (false, codes::UNSUPPORTED_VERSION),
        (true, codes::PART_UNAVAILABLE),
    ] {
        if remove {
            tree.remove(MODEL_DATABASE);
        }
        let out = open_inventory(tree.root(), Entry::Project).unwrap();
        assert!(out.report_status.read);
        let model = out.model.unwrap();
        assert_eq!(model.status.refused_by, Some(code.clone()));
        assert_eq!(model.database.unwrap().status.refused_by, Some(code));
        assert!(model.tables.is_empty());
        assert_eq!(out.counts.model_tables, 0);
    }
}

#[test]
fn refused_model_root_lists_child_parts_without_extra_findings() {
    let tree = model_context();
    tree.bytes(MODEL_DATABASE, b"database\n\tcompatibilityLevel: 1199\n");
    tree.bytes(MODEL_RELATIONSHIPS, b"relationship 'Unfinished\n");
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(out.report_status.read);
    let model = out.model.unwrap();
    assert_eq!(model.status.refused_by, Some(codes::UNSUPPORTED_VERSION));
    assert!(model.tables.is_empty() && model.relationships.is_empty() && model.context.is_empty());
    for path in [
        MODEL_SALES,
        MODEL_RELATIONSHIPS,
        "Example.SemanticModel/definition/roles/Reader.tmdl",
        "Example.SemanticModel/definition/cultures/en-US.tmdl",
        "Example.SemanticModel/definition/perspectives/Overview.tmdl",
        "Example.SemanticModel/definition/expressions.tmdl",
        "Example.SemanticModel/definition/dataSources.tmdl",
    ] {
        let part = out
            .excluded_parts
            .iter()
            .find(|part| {
                part.position
                    .document
                    .as_ref()
                    .is_some_and(|doc| doc.as_str() == path)
            })
            .unwrap_or_else(|| panic!("{path} was not listed as excluded"));
        assert_eq!(
            part.refused_by,
            Some(codes::UNSUPPORTED_VERSION),
            "{path} must inherit the model's refusal"
        );
    }
    let codes: Vec<_> = out.diagnostics.iter().map(|d| &d.code).collect();
    assert_eq!(codes, [&codes::UNSUPPORTED_VERSION]);
}

#[test]
fn a_local_model_names_each_missing_required_file() {
    const REQUIRED: [&str; 3] = [MODEL_WRAPPER, MODEL_DATABASE, MODEL_DEFINITION];
    for missing in [
        &REQUIRED[..],
        &REQUIRED[..1],
        &REQUIRED[1..2],
        &REQUIRED[2..],
    ] {
        let tree = base_card_model();
        if missing == REQUIRED {
            fs::remove_dir_all(tree.root().join("Example.SemanticModel/definition")).unwrap();
            tree.remove(MODEL_WRAPPER);
        } else {
            tree.remove(missing[0]);
        }
        let out = open_inventory(tree.root(), Entry::Project).unwrap();
        assert!(out.report_status.read);
        assert_eq!(
            out.model.unwrap().status.refused_by,
            Some(codes::PART_UNAVAILABLE)
        );
        let mut documents = out
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::PART_UNAVAILABLE)
            .map(|d| {
                d.location
                    .as_ref()
                    .unwrap()
                    .document
                    .as_ref()
                    .unwrap()
                    .as_str()
            })
            .collect::<Vec<_>>();
        documents.sort_unstable();
        assert_eq!(documents, missing);
        let deferred_table = missing.len() == 1 && missing[0] != MODEL_WRAPPER;
        assert_eq!(
            out.coverage.unscanned,
            missing.len() as u64 + u64::from(deferred_table)
        );
        assert!(
            !out.diagnostics
                .iter()
                .any(|d| d.code == codes::MODEL_UNSCANNED)
        );
    }
}

#[test]
fn a_model_header_gates_the_definition_and_counts_only_known_qna_keys_as_ignored() {
    const SCHEMA: &str = "https://developer.microsoft.com/json-schemas/fabric/item/semanticModel/definitionProperties/1.0.0/schema.json";
    let tree = base_card_model();
    tree.json(
        MODEL_WRAPPER,
        &json!({"$schema": SCHEMA, "version": "4.0", "settings": {
            "qnaEnabled": true, "qnaLsdlSharingPermissions": 0, "unfamiliarSetting": "Example"
        }}),
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert_eq!(out.coverage.ignored_by_rule.editor_or_pane_presentation, 2);
    assert!(out.model.unwrap().status.read);
    let finding = out.diagnostics.iter().next().unwrap();
    assert_eq!(finding.code, codes::UNHANDLED_ELEMENT);
    assert_eq!(finding.location.as_ref().unwrap().path, "/settings");
    assert_eq!(out.diagnostics.len(), 1);

    tree.json(MODEL_WRAPPER, &json!({"$schema": SCHEMA, "version": "9.0"}));
    tree.bytes(MODEL_DATABASE, b"\xff");
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    assert!(out.report_status.read);
    counts(&out, 0, 0, 0, 0);
    let model = out.model.unwrap();
    assert_eq!(model.status.refused_by, Some(codes::UNSUPPORTED_VERSION));
    assert!(model.database.is_none() && model.definition.is_none() && model.tables.is_empty());
    let finding = out.diagnostics.iter().next().unwrap();
    assert_eq!(finding.location.as_ref().unwrap().path, "/version");
    assert_eq!(out.diagnostics.len(), 1);
}

#[test]
fn model_syntax_limits_refuse_the_unfinished_part() {
    let tree = base_card_model();
    let exact = Limits {
        max_tmdl_depth: 3,
        max_tmdl_tokens: 6,
        max_tmdl_lines: 5,
        max_tmdl_expression_bytes: 20,
        ..Limits::default()
    };
    let out = open_inventory_with(tree.root(), Entry::Project, exact).unwrap();
    assert_eq!(out.counts.model_tables, 1);
    for (limits, bound, max) in [
        (
            Limits {
                max_tmdl_depth: 2,
                ..exact
            },
            Bound::TmdlDepth,
            2,
        ),
        (
            Limits {
                max_tmdl_tokens: 5,
                ..exact
            },
            Bound::TmdlTokens,
            5,
        ),
        (
            Limits {
                max_tmdl_lines: 4,
                ..exact
            },
            Bound::TmdlLines,
            4,
        ),
        (
            Limits {
                max_tmdl_expression_bytes: 19,
                ..exact
            },
            Bound::TmdlExpressionBytes,
            19,
        ),
    ] {
        let out = open_inventory_with(tree.root(), Entry::Project, limits).unwrap();
        assert!(out.report_status.read);
        assert_eq!(out.coverage.unscanned, 1);
        let refusal = &out.limit_refusals[0];
        assert_eq!(refusal.limit, Limit { bound, max });
        assert_eq!(
            refusal
                .position
                .as_ref()
                .unwrap()
                .document
                .as_ref()
                .unwrap()
                .as_str(),
            MODEL_SALES
        );
        assert_eq!(
            out.model.unwrap().tables[0].status.refused_by,
            Some(codes::READ_LIMIT)
        );
    }
}

#[test]
fn the_shared_part_byte_bound_applies_to_tmdl() {
    let tree = base_card_model();
    let limits = Limits {
        max_part_bytes: 4096,
        ..Limits::default()
    };
    let mut table = b"table Sales\n".to_vec();
    table.resize(limits.max_part_bytes as usize, b' ');
    tree.bytes(MODEL_SALES, &table);
    let out = open_inventory_with(tree.root(), Entry::Project, limits).unwrap();
    assert_eq!(out.counts.model_tables, 1);
    assert!(out.limit_refusals.is_empty());

    table.push(b' ');
    tree.bytes(MODEL_SALES, &table);
    let out = open_inventory_with(tree.root(), Entry::Project, limits).unwrap();
    assert!(out.report_status.read);
    assert_eq!(
        out.limit_refusals[0].limit,
        Limit {
            bound: Bound::PartBytes,
            max: limits.max_part_bytes,
        }
    );
    assert_eq!(
        out.model.unwrap().tables[0].status.refused_by,
        Some(codes::READ_LIMIT)
    );
}

#[test]
fn ambiguous_table_names_do_not_win_a_table_order_reference() {
    let tree = base_card_model();
    tree.bytes(MODEL_DEFINITION, b"model Model\nref table Sales\n");
    tree.bytes(
        "Example.SemanticModel/definition/tables/Other.tmdl",
        b"table sales\n",
    );
    let out = open_inventory(tree.root(), Entry::Project).unwrap();
    let model = out.model.unwrap();
    assert_eq!(out.counts.model_tables, 0);
    assert_eq!(model.tables.len(), 2);
    assert!(
        model
            .tables
            .iter()
            .all(|t| t.status.refused_by == Some(codes::DUPLICATE_IDENTITY))
    );
    assert_eq!(
        model.definition.unwrap().table_order[0].status.refused_by,
        Some(codes::DANGLING_REFERENCE)
    );
}
