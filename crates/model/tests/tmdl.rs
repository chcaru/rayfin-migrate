//! Snapshot and validation tests of the TMDL writer on synthetic specs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_model::{
    Cardinality, ColumnSpec, DataType, DirectLakeSource, Error, ModelSpec, RelationshipSpec,
    SpecIssue, TableSpec, quote_name, quote_text, table_file_name, write_tmdl, write_tmdl_dir,
};

fn column(name: &str, source: &str, data_type: DataType) -> ColumnSpec {
    ColumnSpec {
        name: name.to_owned(),
        source_column: source.to_owned(),
        data_type,
        format_string: None,
        is_hidden: false,
        sort_by_column: None,
        display_folder: None,
        data_category: None,
    }
}

/// A synthetic two-table model that exercises every data type, quoting, a hidden column,
/// sort-by, a display folder, a data category and a relationship.
fn synthetic() -> ModelSpec {
    let mut month_name = column("Month Name", "month_name", DataType::String);
    month_name.sort_by_column = Some("month_no".to_owned());
    let mut month_no = column("month_no", "month_no", DataType::Int64);
    month_no.is_hidden = true;
    let mut amount = column("Amount [EUR]", "amount_eur", DataType::Decimal);
    amount.format_string = Some("\"€\" #,0.00".to_owned());
    amount.display_folder = Some("Money\\Totals".to_owned());
    let mut city = column("Ville d'été", "ville_ete", DataType::String);
    city.data_category = Some("City".to_owned());
    let mut ordered = column("Ordered At", "ordered_at", DataType::DateTime);
    ordered.format_string = Some("yyyy-mm-dd hh:nn:ss".to_owned());
    ModelSpec {
        name: "rfm_synthetic_model".to_owned(),
        culture: "en-US".to_owned(),
        collation: None,
        source: DirectLakeSource {
            workspace_id: "00000000-0000-4000-8000-000000000001".to_owned(),
            lakehouse_id: "00000000-0000-4000-8000-000000000002".to_owned(),
        },
        tables: vec![
            TableSpec {
                name: "Order Lines".to_owned(),
                entity_name: "order_lines".to_owned(),
                schema_name: None,
                columns: vec![
                    column("line_id", "line_id", DataType::Int64),
                    column("product_id", "product_id", DataType::Int64),
                    amount,
                    column("ratio", "ratio", DataType::Double),
                    column("is_returned", "is_returned", DataType::Boolean),
                    ordered,
                    month_name,
                    month_no,
                    city,
                ],
            },
            TableSpec {
                name: "Product's \"Catalog\"".to_owned(),
                entity_name: "products".to_owned(),
                schema_name: Some("dbo".to_owned()),
                columns: vec![
                    column("product_id", "product_id", DataType::Int64),
                    column("Name.Full = x:y", "name_full", DataType::String),
                ],
            },
        ],
        relationships: vec![RelationshipSpec {
            from_table: "Order Lines".to_owned(),
            from_column: "product_id".to_owned(),
            to_table: "Product's \"Catalog\"".to_owned(),
            to_column: "PRODUCT_ID".to_owned(),
            cardinality: Cardinality::ManyToOne,
        }],
    }
}

fn render(spec: &ModelSpec) -> String {
    write_tmdl(spec)
        .unwrap()
        .iter()
        .map(|f| format!("=== {} ===\n{}", f.path, f.content))
        .collect()
}

#[test]
fn synthetic_model_snapshot() {
    let out = render(&synthetic());
    assert!(!out.contains('\r'));
    insta::assert_snapshot!("synthetic_model", out);
}

#[test]
fn output_is_deterministic() {
    assert_eq!(render(&synthetic()), render(&synthetic()));
}

#[test]
fn cardinalities_snapshot() {
    let mut spec = synthetic();
    spec.tables.push(TableSpec {
        name: "Notes".to_owned(),
        entity_name: "notes".to_owned(),
        schema_name: None,
        columns: vec![column("line_id", "line_id", DataType::Int64)],
    });
    spec.tables.push(TableSpec {
        name: "Tags".to_owned(),
        entity_name: "tags".to_owned(),
        schema_name: None,
        columns: vec![column("product_id", "product_id", DataType::Int64)],
    });
    spec.relationships.push(RelationshipSpec {
        from_table: "Notes".to_owned(),
        from_column: "line_id".to_owned(),
        to_table: "Order Lines".to_owned(),
        to_column: "line_id".to_owned(),
        cardinality: Cardinality::OneToOne,
    });
    spec.relationships.push(RelationshipSpec {
        from_table: "Tags".to_owned(),
        from_column: "product_id".to_owned(),
        to_table: "Product's \"Catalog\"".to_owned(),
        to_column: "product_id".to_owned(),
        cardinality: Cardinality::ManyToMany,
    });
    let files = write_tmdl(&spec).unwrap();
    let relationships = files
        .iter()
        .find(|f| f.path == "definition/relationships.tmdl")
        .unwrap();
    insta::assert_snapshot!("cardinalities", relationships.content);
}

#[test]
fn quoting_rules() {
    assert_eq!(quote_name("Sales"), "Sales");
    assert_eq!(quote_name("_x1"), "_x1");
    assert_eq!(quote_name("1x"), "'1x'");
    assert_eq!(quote_name("Order Lines"), "'Order Lines'");
    assert_eq!(quote_name("it's"), "'it''s'");
    assert_eq!(quote_name("a.b"), "'a.b'");
    assert_eq!(quote_name("[x]"), "'[x]'");
    assert_eq!(quote_name("été"), "'été'");
    assert_eq!(quote_text("say \"hi\""), "\"say \"\"hi\"\"\"");
    assert_eq!(table_file_name("Order Lines"), "Order Lines.tmdl");
    let odd = table_file_name("Product's \"Catalog\"");
    assert!(odd.starts_with("Product_s _Catalog_-") && odd.ends_with(".tmdl"));
    assert_ne!(table_file_name("a/b"), table_file_name("a\\b"));
}

#[test]
fn spec_round_trips_through_json() {
    let spec = synthetic();
    let json = serde_json::to_string(&spec).unwrap();
    assert!(json.contains("\"sourceColumn\""));
    assert!(json.contains("\"dateTime\""));
    let back: ModelSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(back, spec);
}

#[test]
fn measures_cannot_be_expressed() {
    let mut json = serde_json::to_value(synthetic()).unwrap();
    json["tables"][0]["measures"] = serde_json::json!([{"name": "m", "expression": "1"}]);
    assert!(serde_json::from_value::<ModelSpec>(json).is_err());
}

fn issues(spec: &ModelSpec) -> Vec<SpecIssue> {
    match write_tmdl(spec) {
        Err(Error::Invalid(e)) => e.issues,
        other => panic!("expected a validation error, got {other:?}"),
    }
}

#[test]
fn rejects_duplicate_names() {
    let mut spec = synthetic();
    spec.tables[1].name = "ORDER LINES".to_owned();
    spec.tables[0].columns[1].name = "LINE_ID".to_owned();
    let found = issues(&spec);
    assert!(found.contains(&SpecIssue::DuplicateTable {
        name: "ORDER LINES".to_owned()
    }));
    assert!(found.contains(&SpecIssue::DuplicateColumn {
        table: "Order Lines".to_owned(),
        name: "LINE_ID".to_owned()
    }));
}

#[test]
fn rejects_relationship_to_missing_column() {
    let mut spec = synthetic();
    spec.relationships[0].to_column = "nope".to_owned();
    assert_eq!(
        issues(&spec),
        vec![SpecIssue::MissingRelationshipColumn {
            index: 0,
            table: "Product's \"Catalog\"".to_owned(),
            column: "nope".to_owned()
        }]
    );
    spec.relationships[0].to_table = "Missing".to_owned();
    assert_eq!(
        issues(&spec),
        vec![SpecIssue::MissingRelationshipTable {
            index: 0,
            table: "Missing".to_owned()
        }]
    );
}

#[test]
fn rejects_unsupported_type() {
    let mut spec = synthetic();
    spec.tables[0].columns[3].data_type = DataType::Binary;
    assert_eq!(
        issues(&spec),
        vec![SpecIssue::UnsupportedDataType {
            table: "Order Lines".to_owned(),
            column: "ratio".to_owned(),
            data_type: DataType::Binary
        }]
    );
}

#[test]
fn rejects_bad_sort_by_text_and_relationships() {
    let mut spec = synthetic();
    spec.tables[0].columns[6].sort_by_column = Some("Month Name".to_owned());
    spec.tables[1].columns[1].display_folder = Some("a\nb".to_owned());
    spec.tables[0].columns[0].data_type = DataType::String;
    spec.relationships.push(RelationshipSpec {
        from_table: "Order Lines".to_owned(),
        from_column: "line_id".to_owned(),
        to_table: "Order Lines".to_owned(),
        to_column: "product_id".to_owned(),
        cardinality: Cardinality::ManyToOne,
    });
    spec.relationships.push(spec.relationships[0].clone());
    spec.source.lakehouse_id = "x\"y".to_owned();
    let found = issues(&spec);
    let kinds: Vec<String> = found
        .iter()
        .map(|i| {
            format!("{i:?}")
                .split([' ', '{'])
                .next()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "InvalidSourceId",
            "InvalidSortBy",
            "InvalidText",
            "SelfRelationship",
            "DuplicateRelationship",
        ]
    );
    // Every issue renders as a sentence.
    assert!(found.iter().all(|i| !i.to_string().is_empty()));
}

#[test]
fn rejects_type_mismatch_in_relationship() {
    let mut spec = synthetic();
    spec.tables[1].columns[0].data_type = DataType::String;
    assert_eq!(
        issues(&spec),
        vec![SpecIssue::RelationshipTypeMismatch {
            index: 0,
            from: DataType::Int64,
            to: DataType::String
        }]
    );
}

#[test]
fn writes_and_rewrites_a_directory() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("model");
    let mut spec = synthetic();
    write_tmdl_dir(&spec, &out).unwrap();
    assert!(out.join("definition/tables/Order Lines.tmdl").is_file());
    std::fs::write(out.join("keep.txt"), "x").unwrap();

    spec.tables[0].name = "Lines".to_owned();
    spec.relationships[0].from_table = "Lines".to_owned();
    write_tmdl_dir(&spec, &out).unwrap();
    assert!(!out.join("definition/tables/Order Lines.tmdl").exists());
    assert!(out.join("definition/tables/Lines.tmdl").is_file());
    assert!(out.join("keep.txt").is_file());

    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("notes.md"), "x").unwrap();
    assert!(matches!(
        write_tmdl_dir(&spec, &other),
        Err(Error::UnexpectedOutputDirectory { .. })
    ));
    assert!(other.join("notes.md").is_file());
}
