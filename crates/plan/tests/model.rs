#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/model_variants.twb`) that varies the data model
//! a worksheet reads: a data source of two related logical tables (a fact table and a
//! dimension table), worksheets that read one of them, both, or both through a calculation; a
//! data source whose staged tables are the inputs of a join; and sets (a list of members kept or
//! excluded, null among them, an empty set, every member, a condition set, a member that cannot
//! be quoted), read in calculations, in a `CASE`, as a value compared with another field and on
//! a shelf, one of them changed by a set action.
//!
//! The plans, the derive SQL and each DAX query are snapshot-tested; the assertions name the
//! rule each worksheet exercises, and each deliberate violation is checked to change exactly
//! what its rule governs.

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::process::{Command, Stdio};

use rfm_ir::NodeId;
use rfm_ir::plan::{ColumnDefinition, ColumnRef, DataPlan, QueryPlan, SemiJoin, WorksheetPlan};
use rfm_ir::semantic::SemanticModel;
use rfm_plan::names::KeyCounts;
use rfm_plan::{
    Deviation, Experiments, GroupingLimits, NameMap, PlanOptions, plan as plan_workbook, plan_with,
    relationship_key_values,
};
use rfm_tableau::{Limits, extract, read};
use serde_json::{Value, json};

#[path = "model/join_grain.rs"]
mod join_grain;
#[path = "model/logical_root.rs"]
mod logical_root;

const FIXTURE: &str = include_str!("fixtures/model_variants.twb");

/// The fixture's worksheets as planned with rule R2 switched off: what each blocks or plans on
/// its own, with the relationship rules tested apart (on by default since R2 was gated).
const WITHOUT_RELATIONSHIPS: Experiments = Experiments {
    relationships: false,
    maps: false,
    sort_measures: true,
    conditions: false,
    partial_bound: false,
};

fn plan_xml(xml: &str, options: &PlanOptions) -> DataPlan {
    plan_experiment(xml, options, &WITHOUT_RELATIONSHIPS)
}

fn plan_experiment(xml: &str, options: &PlanOptions, experiments: &Experiments) -> DataPlan {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Model.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan_with(&resolution.model, &names, options, experiments).plan
}

fn default_plan() -> DataPlan {
    plan_xml(FIXTURE, &PlanOptions::default())
}

fn deviated(deviation: Deviation) -> DataPlan {
    plan_xml(
        FIXTURE,
        &PlanOptions {
            deviation: Some(deviation),
            ..PlanOptions::default()
        },
    )
}

fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn query<'p>(plan: &'p DataPlan, name: &str) -> &'p QueryPlan {
    let w = sheet(plan, name);
    w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
}

fn dax(plan: &DataPlan, name: &str) -> String {
    rfm_plan::dax::query(query(plan, name)).unwrap()
}

fn sql(plan: &DataPlan) -> String {
    let mut out = String::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            let _ = writeln!(out, "-- {}\n{}", table.delta_table, table.sql);
        }
    }
    out
}

fn blocked(plan: &DataPlan) -> Vec<(String, Vec<String>)> {
    plan.worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            (
                w.name.clone(),
                w.blockers.iter().map(|b| b.construct.clone()).collect(),
            )
        })
        .collect()
}

/// The derived columns of the fact table whose definitions differ between two plans.
fn changed_columns(a: &DataPlan, b: &DataPlan) -> Vec<String> {
    let columns = |p: &DataPlan| {
        p.designs
            .iter()
            .flat_map(|d| d.tables.iter())
            .flat_map(|t| t.columns.iter())
            .map(|c| (c.name.clone(), c.definition.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let (x, y) = (columns(a), columns(b));
    assert_eq!(x.len(), y.len());
    // A column whose definition changes may change its name too (a constant is named by its
    // value): a name in one plan only is a change.
    x.keys()
        .chain(y.keys())
        .filter(|name| x.get(*name) != y.get(*name))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[test]
fn every_variant_plans_but_those_that_must_block() {
    let plan = default_plan();
    let expected: Vec<(String, Vec<String>)> = [
        ("Across Tables", "multipleTables"),
        ("Across Tables In Calc", "multipleTables"),
        ("Computed Set", "set"),
        ("In Other Value", "inSet"),
        ("Joined Tables", "multipleTables"),
        ("Quoted Member", "set"),
        ("Set On Shelf", "setMembership"),
    ]
    .iter()
    .map(|(w, c)| ((*w).to_owned(), vec![(*c).to_owned()]))
    .collect();
    let mut actual = blocked(&plan);
    actual.sort();
    assert_eq!(actual, expected);
    assert_eq!(plan.worksheets.len(), 13);
}

#[test]
fn a_worksheet_of_one_logical_table_reads_that_table_alone() {
    // Rule 1: Tableau queries only the logical tables that hold a field the worksheet uses, so
    // a worksheet of one table is neither restricted nor duplicated by the tables related to
    // it, and its rows are that table's rows.
    let plan = default_plan();
    assert_eq!(query(&plan, "Fact Only").table, "Sales");
    assert_eq!(query(&plan, "Dimension Only").table, "Staff");
    assert!(dax(&plan, "Fact Only").contains("\"@rows\", COUNTROWS('Sales')"));
    assert!(dax(&plan, "Dimension Only").contains("\"@rows\", COUNTROWS('Staff')"));
    let store: Vec<_> = plan
        .designs
        .iter()
        .filter(|d| d.datasource == "federated.store")
        .collect();
    assert_eq!(store.len(), 1);
    let tables: Vec<&str> = store[0].tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tables, ["Sales", "Staff"]);
    assert!(store[0].tables.iter().all(|t| t.semi_joins.is_empty()));
    assert!(store[0].relationships.is_empty());
    let sql = sql(&plan);
    assert!(!sql.contains(" IN (SELECT "), "{sql}");
}

#[test]
fn reading_two_logical_tables_or_the_inputs_of_a_join_blocks() {
    let plan = default_plan();
    for (name, message) in [
        (
            "Across Tables",
            "reads 2 related logical tables (Sales, Staff)",
        ),
        (
            "Across Tables In Calc",
            "reads 2 related logical tables (Sales, Staff)",
        ),
        ("Joined Tables", "not separate logical tables"),
    ] {
        let w = sheet(&plan, name);
        assert!(
            w.blockers.iter().any(|b| b.message.contains(message)),
            "{name}: {:?}",
            w.blockers
        );
    }
}

#[test]
fn reading_a_relationship_as_an_inner_join_restricts_only_the_related_table() {
    // The deliberate violation of rule 1: each model table keeps only the rows with a match in
    // the tables related to it. Only the designs change; the queries are the same text.
    let plan = default_plan();
    let joined = deviated(Deviation::RelationshipAsInnerJoin);
    assert_eq!(plan.worksheets, joined.worksheets);
    let table = |p: &DataPlan, name: &str| {
        p.designs
            .iter()
            .flat_map(|d| d.tables.iter())
            .find(|t| t.name == name)
            .unwrap()
            .clone()
    };
    let sales = table(&joined, "Sales");
    let staff = table(&joined, "Staff");
    assert_eq!(sales.semi_joins.len(), 1, "{:?}", sales.semi_joins);
    assert_eq!(staff.semi_joins.len(), 1, "{:?}", staff.semi_joins);
    assert_eq!(
        sales.semi_joins[0],
        SemiJoin {
            column: "zone".to_owned(),
            table: staff.source_table.clone(),
            key: staff.semi_joins[0].column.clone(),
        }
    );
    assert_eq!(staff.semi_joins[0].table, sales.source_table);
    assert_eq!(staff.semi_joins[0].key, "zone");
    let sql = sql(&joined);
    assert!(
        sql.contains(&format!(
            "WHERE `zone` IN (SELECT m.`{}` FROM `{}` AS m)",
            staff.semi_joins[0].column, staff.source_table
        )),
        "{sql}"
    );
    assert_eq!(table(&plan, "Sales").columns, sales.columns);
    // The derive step registers the related table and checks the rows the statement keeps.
    let design = joined
        .designs
        .iter()
        .find(|d| d.tables.iter().any(|t| t.name == "Sales"))
        .unwrap();
    let derived = rfm_plan::sql::derive_sql(design).unwrap();
    let derived = derived.iter().find(|t| t.table == "Sales").unwrap();
    assert_eq!(derived.reads, vec![staff.source_table.clone()]);
    let kept = derived.kept_sql.as_deref().unwrap();
    assert!(kept.starts_with("SELECT COUNT(*) AS `rows`"), "{kept}");
    assert!(kept.ends_with(&derived.sql[derived.sql.find("\nWHERE").unwrap()..]));
    for unfiltered in rfm_plan::sql::derive_sql(&plan.designs[0]).unwrap() {
        assert!(unfiltered.reads.is_empty() && unfiltered.kept_sql.is_none());
    }
}

#[test]
fn set_membership_is_a_physical_column_of_the_saved_members() {
    // Rule 2: a set the data alone determines (a member list kept or excluded, all members,
    // none) is a boolean column of the derive step; null is In only when the list keeps it.
    let plan = default_plan();
    let sql = sql(&plan);
    for expected in [
        "CASE WHEN (`kind` IS NULL) THEN FALSE ELSE (NOT (`kind` IN ('Alpha'))) END AS BOOLEAN) AS `kind_in_set`",
        "CASE WHEN (`product` IS NULL) THEN FALSE ELSE (`product` IN ('Ink\\'s', 'Pen')) END AS BOOLEAN) AS `product_flag`",
        "CAST((FALSE = TRUE) AS BOOLEAN) AS `zone_flag`",
        "CAST(TRUE AS BOOLEAN) AS `true_constant`",
    ] {
        assert!(sql.contains(expected), "{expected}\n{sql}");
    }
    let sales = plan
        .designs
        .iter()
        .flat_map(|d| d.tables.iter())
        .find(|t| t.name == "Sales")
        .unwrap();
    // The set's field is read only through its membership: no query reads the staged column
    // `kind`, so the model holds it only as a finishing column, for a blocked worksheet.
    assert!(sales.columns.iter().all(|c| c.finishing
        || c.definition
            != ColumnDefinition::Copy {
                column: "kind".to_owned()
            }));
}

#[test]
fn the_sets_a_query_reads_and_the_set_actions_that_change_them_are_recorded() {
    let plan = default_plan();
    let kind = &query(&plan, "Kind Sets").sets;
    assert_eq!(kind.len(), 1);
    assert_eq!(kind[0].set.as_str(), "fld:federated.store/Kind Set");
    let actions: Vec<&str> = kind[0].actions.iter().map(NodeId::as_str).collect();
    assert_eq!(actions, ["action:Action1_SET"]);
    let product: Vec<&str> = query(&plan, "Product Set")
        .sets
        .iter()
        .map(|s| s.set.as_str())
        .collect();
    assert_eq!(
        product,
        [
            "fld:federated.store/All Kinds",
            "fld:federated.store/Product Set",
            "fld:federated.store/Zone Set"
        ]
    );
    assert!(
        query(&plan, "Product Set")
            .sets
            .iter()
            .all(|s| s.actions.is_empty())
    );
    assert!(query(&plan, "Fact Only").sets.is_empty());
}

#[test]
fn inverting_set_membership_changes_only_the_set_columns() {
    let plan = default_plan();
    let inverted = deviated(Deviation::SetMembershipInverted);
    assert_eq!(
        changed_columns(&plan, &inverted),
        [
            "All Flag",
            "Kind In Set",
            "Kind Label",
            "Product Flag",
            "True (constant)",
            "Zone Flag"
        ]
    );
    // The queries are the same but for the constant's column, named by its value and no longer
    // a constant when inverted (`NOT TRUE`): it takes its field's name.
    assert_eq!(
        format!("{:?}", plan.worksheets),
        format!("{:?}", inverted.worksheets).replace("All Flag", "True (constant)")
    );
}

#[test]
fn a_dimension_of_the_related_table_is_read_across_a_model_relationship() {
    // Rule R1 (an experiment, not proven against Tableau): measures of the many side by a
    // dimension of the one side read two model tables joined by a many-to-one relationship
    // on integer keys numbered from the one side's staged values; nothing is joined, and the
    // rows that decide existence are the many side's.
    let experiment = Experiments {
        relationships: true,
        ..Experiments::default()
    };
    let plan = plan_experiment(FIXTURE, &PlanOptions::default(), &experiment);
    let q = query(&plan, "Across Tables");
    assert_eq!(q.table, "Sales");
    assert_eq!(
        q.group_by,
        [ColumnRef {
            table: "Staff".to_owned(),
            column: "Manager".to_owned()
        }]
    );
    let text = dax(&plan, "Across Tables");
    assert!(text.contains("'Staff'[Manager]"), "{text}");
    assert!(text.contains("\"@rows\", COUNTROWS('Sales')"), "{text}");

    let store = plan
        .designs
        .iter()
        .find(|d| d.datasource == "federated.store")
        .unwrap();
    let table = |name: &str| store.tables.iter().find(|t| t.name == name).unwrap();
    let (sales, staff) = (table("Sales"), table("Staff"));
    let key = |t: &rfm_ir::plan::ModelTable| {
        t.columns
            .iter()
            .find(|c| matches!(c.definition, ColumnDefinition::Key { .. }))
            .unwrap()
            .clone()
    };
    let (many, one) = (key(sales), key(staff));
    assert_eq!(store.relationships.len(), 1);
    assert_eq!(store.relationships[0].from.table, "Sales");
    assert_eq!(store.relationships[0].from.column, many.name);
    assert_eq!(store.relationships[0].to.table, "Staff");
    assert_eq!(store.relationships[0].to.column, one.name);
    // Both ends number the one side's staged key values.
    let (
        ColumnDefinition::Key { column, table, key },
        ColumnDefinition::Key {
            table: t2, key: k2, ..
        },
    ) = (&many.definition, &one.definition)
    else {
        unreachable!()
    };
    assert_eq!(column, "zone");
    assert_eq!((table, key), (t2, k2));
    assert_eq!(table, &staff.source_table);
    // The derive step reads the one side's staged table for the many side's key.
    let derived = rfm_plan::sql::derive_sql(store).unwrap();
    let sales_sql = derived.iter().find(|t| t.table == "Sales").unwrap();
    assert_eq!(sales_sql.reads, vec![staff.source_table.clone()]);
    assert!(
        sales_sql.sql.contains("dense_rank() OVER (ORDER BY"),
        "{}",
        sales_sql.sql
    );

    // A calculation over both tables is not R2; the worksheet stays blocked, with the reason.
    let w = sheet(&plan, "Across Tables In Calc");
    assert!(w.query.is_none());
    assert!(
        w.blockers
            .iter()
            .any(|b| b.construct == "multipleTables" && b.message.contains("reads several tables")),
        "{:?}",
        w.blockers
    );

    // Switched off, the worksheet blocks; on, nothing else changes.
    let default = default_plan();
    assert!(sheet(&default, "Across Tables").query.is_none());
    for w in &plan.worksheets {
        if w.name != "Across Tables" && w.name != "Across Tables In Calc" {
            assert_eq!(
                Some(w),
                default.worksheets.iter().find(|d| d.name == w.name)
            );
        }
    }

    insta::assert_json_snapshot!(
        "model_relationship_plan",
        (store, sheet(&plan, "Across Tables"))
    );
    let mut text = String::new();
    for t in &derived {
        let _ = writeln!(text, "-- {}\n{}", t.delta_table, t.sql);
    }
    let _ = writeln!(text, "-- Across Tables\n{}", dax(&plan, "Across Tables"));
    insta::assert_snapshot!("model_relationship_sql_dax", text);
}

#[test]
fn a_table_calculation_ordered_by_a_related_tables_text_blocks_by_name() {
    // `INDEX()` addressing a text dimension of the related table orders by a rank of that text
    // under its declared collation. The rank is derived on the staged root, which does not hold
    // the related table's column, so the derive step would fail: the worksheet blocks with the
    // reason instead.
    let (head, tail) = FIXTURE
        .split_once("<worksheet name='Across Tables'>")
        .expect("the worksheet");
    let (sheet_xml, rest) = tail.split_once("</worksheet>").expect("its end");
    let sheet_xml = sheet_xml
        .replace(
            "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />",
            "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />\n            <column caption='Index' datatype='integer' name='[Calc_Index]' role='measure' type='quantitative'>\n              <calculation class='tableau' formula='INDEX()' />\n            </column>\n            <column-instance column='[Calc_Index]' derivation='User' name='[usr:Calc_Index:qk]' pivot='key' type='quantitative'>\n              <table-calc ordering-type='Field'>\n                <order field='[federated.store].[none:Manager:nk]' />\n              </table-calc>\n            </column-instance>",
        )
        .replace(
            "<mark class='Bar' />",
            "<mark class='Bar' />\n            <encodings>\n              <text column='[federated.store].[usr:Calc_Index:qk]' />\n            </encodings>",
        );
    let xml = format!("{head}<worksheet name='Across Tables'>{sheet_xml}</worksheet>{rest}")
        .replace("\r\n", "\n")
        .replace(
            "<remote-name>Manager</remote-name>\n              <local-name>[Manager]</local-name>",
            "<remote-name>Manager</remote-name>\n              <local-name>[Manager]</local-name>\n              <collation flag='0' name='LROOT' />",
        );
    let experiment = Experiments {
        relationships: true,
        ..Experiments::default()
    };
    let plan = plan_experiment(&xml, &PlanOptions::default(), &experiment);
    let w = sheet(&plan, "Across Tables");
    assert!(w.query.is_none());
    assert!(
        w.blockers.iter().any(|b| b.construct == "multipleTables"
            && b.message.contains("ranks the text of a related table")),
        "{:?}",
        w.blockers
    );
}

#[test]
fn plans_sql_and_queries_are_stable() {
    let plan = default_plan();
    insta::assert_json_snapshot!("model_plan", plan);
    insta::assert_snapshot!("model_sql", sql(&plan));
    let mut queries = String::new();
    for w in &plan.worksheets {
        let _ = writeln!(queries, "-- {}", w.name);
        match &w.query {
            Some(q) => queries.push_str(&rfm_plan::dax::query(q).unwrap()),
            None => {
                for b in &w.blockers {
                    let _ = writeln!(queries, "-- blocked: {} {}", b.code.as_str(), b.construct);
                }
            }
        }
        queries.push('\n');
    }
    insta::assert_snapshot!("model_dax", queries);
}

const TREE: &str = include_str!("fixtures/relationship_tree.twb");

/// The relationship tree fixture's model, and its names with the staged copy's statistics as
/// staging records them: every one side's key is unique, and the fact table's keys are not.
fn tree_names() -> (SemanticModel, NameMap) {
    tree_names_of(TREE)
}

fn tree_names_of(xml: &str) -> (SemanticModel, NameMap) {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Tree.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    let binding = names.sources.get_mut("federated.tree").unwrap();
    for (relation, rows) in [("Sales_0A1B", 10), ("Staff_2C3D", 3), ("Regions_4E5F", 2)] {
        let table = binding.tables.iter_mut().find(|t| t.relation == relation);
        table.unwrap().row_count = Some(rows);
    }
    binding
        .tables
        .iter_mut()
        .find(|t| t.relation == "Products_6A7B")
        .unwrap()
        .row_count = Some(4);
    for (field, distinct) in [
        ("[Zone]", 3),
        ("[Product]", 4),
        ("[Zone (Staff)]", 3),
        ("[Region]", 2),
        ("[Region (Regions)]", 2),
        ("[Product (Products)]", 4),
    ] {
        binding.fields.get_mut(field).unwrap().distinct_count = Some(distinct);
    }
    (resolution.model, names)
}

#[test]
fn a_relationship_tree_is_read_across_model_relationships() {
    // Rule R2: a worksheet whose measures read the root of a relationship tree reads dimensions
    // and filters of any table of the tree, two hops away included (a snowflake), across one
    // many-to-one relationship per edge on the path; a table on the path that holds no field
    // the worksheet reads still carries the keys.
    let experiment = Experiments {
        relationships: true,
        ..Experiments::default()
    };
    let (model, names) = tree_names();
    let plan = plan_with(&model, &names, &PlanOptions::default(), &experiment).plan;

    let snow = query(&plan, "Snowflake");
    assert_eq!(snow.table, "Sales");
    assert_eq!(
        snow.group_by,
        [ColumnRef {
            table: "Regions".to_owned(),
            column: "Region Name".to_owned()
        }]
    );
    let star = query(&plan, "Star Filtered");
    assert_eq!(star.table, "Sales");
    assert_eq!(star.group_by[0].table, "Products");
    let text = dax(&plan, "Star Filtered");
    assert!(text.contains("'Staff'[Manager]"), "{text}");
    assert!(text.contains("\"@rows\", COUNTROWS('Sales')"), "{text}");
    // A group-by column of a related table lists every member of that table: the existence
    // rule must drop those with no fact rows, whatever the measures return.
    assert!(text.contains("NOT ISBLANK([@rows])"), "{text}");

    // One relationship per edge, oriented away from the root: Sales → Staff → Regions and
    // Sales → Products, each from the nearer table's key to the further table's.
    let tree = plan
        .designs
        .iter()
        .find(|d| d.datasource == "federated.tree")
        .unwrap();
    let mut edges: Vec<(&str, &str)> = tree
        .relationships
        .iter()
        .map(|r| (r.from.table.as_str(), r.to.table.as_str()))
        .collect();
    edges.sort_unstable();
    assert_eq!(
        edges,
        [
            ("Sales", "Products"),
            ("Sales", "Staff"),
            ("Staff", "Regions")
        ]
    );
    // Staff, in the middle of the snowflake, has its own key and a key to Regions.
    let staff = tree.tables.iter().find(|t| t.name == "Staff").unwrap();
    let keys = staff
        .columns
        .iter()
        .filter(|c| matches!(c.definition, ColumnDefinition::Key { .. }))
        .count();
    assert_eq!(keys, 2);

    // The measures of two related tables do not plan. The view reads Products and Staff only;
    // with either as the root, Sales between them would be a one side, and its keys are not
    // unique.
    for (name, reason) in [
        (
            "Related Measure",
            "[Zone] of `Sales` is not unique (3 distinct values on 10 rows",
        ),
        (
            "Related Measure",
            "[Product] of `Sales` is not unique (4 distinct values on 10 rows",
        ),
    ] {
        let w = sheet(&plan, name);
        assert!(w.query.is_none(), "{name}");
        assert!(
            w.blockers
                .iter()
                .any(|b| b.construct == "multipleTables" && b.message.contains(reason)),
            "{name}: {:?}",
            w.blockers
        );
    }

    let mixed = query(&plan, "Mixed Calc");
    assert_eq!(mixed.table, "Sales");
    assert_eq!(mixed.group_by[0].table, "Products");
    let sales_design = tree.tables.iter().find(|t| t.name == "Sales").unwrap();
    let [lookup] = sales_design.lookups.as_slice() else {
        panic!("expected exactly one Sales lookup");
    };
    assert_eq!(lookup.table, staff.source_table);
    assert_eq!(lookup.columns, ["manager"]);
    assert_eq!(lookup.keys[0].key, "zone");
    assert_eq!(
        rfm_plan::sql::row_sql(&lookup.keys[0].column).unwrap(),
        "`zone`"
    );
    let sales = sql_table(&plan, "Sales");
    assert!(sales.sql.contains("LEFT JOIN"), "{}", sales.sql);
    assert!(sales.sql.contains("CASE WHEN"), "{}", sales.sql);
    assert!(sales.sql.contains("`manager`"), "{}", sales.sql);
    assert!(sales.reads.contains(&"staff_2c3d".to_owned()));

    // Switched off, every worksheet blocks.
    let default = plan_xml(TREE, &PlanOptions::default());
    assert!(default.worksheets.iter().all(|w| w.query.is_none()));

    let mut text = sql(&plan);
    for name in ["Snowflake", "Star Filtered", "Mixed Calc"] {
        let _ = writeln!(text, "-- {name}\n{}", dax(&plan, name));
    }
    insta::assert_json_snapshot!("model_relationship_tree_plan", plan);
    insta::assert_snapshot!("model_relationship_tree_sql_dax", text);
}

const LOOKUP: &str = include_str!("fixtures/relationship_lookup.twb");
const COST_FORMULA: &str = "IF [Units] &gt; 0 THEN [Units] * [Unit Cost] ELSE 0 END";
const PRODUCT_END: &str = "<second-end-point object-id='Supply_2C3D' />";
const LABEL_INSTANCE: &str = "<column-instance column='[Label]' derivation='None' name='[none:Label:nk]' pivot='key' type='nominal' />";

fn lookup_model(xml: &str) -> (SemanticModel, NameMap) {
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Lookup.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    (
        rfm_resolve::resolve(&workbook).model,
        NameMap::synthetic(&workbook),
    )
}

fn lookup_live(names: &NameMap, many: KeyCounts, one: KeyCounts, one_rows: u64) -> NameMap {
    let mut names = names.clone();
    let binding = names.sources.get_mut("federated.lookup").unwrap();
    binding.statistics_command = Some("rayfin-migrate migrate statistics".to_owned());
    for table in &mut binding.tables {
        table.row_count = Some(if table.relation == "Sales_0A1B" {
            2
        } else {
            one_rows
        });
    }
    for (field, counts) in [("[Product ID]", many), ("[Product ID (Catalogue)]", one)] {
        let column = binding.fields.get_mut(field).unwrap();
        column.distinct_count = Some(counts.distinct);
        column.null_count = Some(counts.null_keys);
    }
    let label = binding.fields.get_mut("[Label]").unwrap();
    label.distinct_count = Some(one_rows);
    label.case_folded_distinct_count = Some(one_rows);
    label.null_count = Some(0);
    label.nullable = false;
    binding.relationships[0].first.counts = Some(many);
    binding.relationships[0].second.counts = Some(one);
    names
}

fn counts(distinct: u64, null_keys: u64, unmatched: u64) -> KeyCounts {
    KeyCounts {
        distinct,
        null_keys,
        unmatched,
    }
}

fn text_key_fields(xml: &str, fields: &[&str]) -> String {
    fields.iter().fold(xml.to_owned(), |xml, field| {
        let xml = xml.replace(
            &format!("datatype='integer' name='{field}' role='dimension' type='ordinal'"),
            &format!("datatype='string' name='{field}' role='dimension' type='nominal'"),
        );
        let local = format!("<local-name>{field}</local-name>");
        let (head, rest) = xml.split_once(&local).unwrap();
        let (metadata, tail) = rest.split_once("</metadata-record>").unwrap();
        let metadata = metadata.replace(
            "<local-type>integer</local-type>",
            "<local-type>string</local-type>",
        );
        format!("{head}{local}{metadata}</metadata-record>{tail}")
    })
}

fn case_split_keys(
    names: &mut NameMap,
    datasource: &str,
    index: usize,
    fields: [(&str, Option<&str>); 2],
) {
    let binding = names.sources.get_mut(datasource).unwrap();
    for (field, collation) in fields {
        let column = binding.fields.get_mut(field).unwrap();
        column.collation = collation.map(str::to_owned);
        column.distinct_count = Some(1);
        column.case_folded_distinct_count = Some(1);
    }
    // The two ends contain "east" and "East": each has one distinct, unmatched key.
    names.set_key_counts(datasource, index, counts(1, 0, 1), counts(1, 0, 1));
}

fn refuses_key_collation(plan: &DataPlan, worksheet: &str, field: &str, detail: &str) {
    let message = refused_member(plan, worksheet, "keyCollation");
    assert!(
        message.contains(field) && message.contains(detail),
        "{message}"
    );
    assert!(
        message.contains("derive step") && message.contains("exactly"),
        "{message}"
    );
}

fn relationship_collation_fixture() -> (SemanticModel, NameMap) {
    let (model, mut names) = lookup_model(FIXTURE);
    // Keep the worksheet's grouping field counted independently of the relationship keys.
    let label = names
        .sources
        .get_mut("federated.store")
        .unwrap()
        .fields
        .get_mut("[Manager]")
        .unwrap();
    label.distinct_count = Some(1);
    label.case_folded_distinct_count = Some(1);
    (model, names)
}

#[test]
fn key_collation_is_checked_on_both_ends_of_a_relationship() {
    let (model, names) = relationship_collation_fixture();
    let plan = |many, one, live| {
        let mut names = names.clone();
        case_split_keys(
            &mut names,
            "federated.store",
            0,
            [("[Zone]", many), ("[Zone (Staff)]", one)],
        );
        if live {
            names = names.on_staged_copy("rayfin-migrate migrate statistics");
        }
        plan_workbook(&model, &names, &PlanOptions::default()).plan
    };
    let view = "Across Tables";
    let exact = plan(Some("binary"), Some("binary"), false);
    assert_eq!(query(&exact, view).group_by[0].table, "Staff");
    for live in [false, true] {
        for (collation, reason) in [
            (None, "declares no collation"),
            (Some("unknown"), "cannot be interpreted"),
            (Some("LEN_VPOSIX_S2"), "uses a collation variant"),
            (Some("LTH"), "uses an unsupported language"),
        ] {
            refuses_key_collation(
                &plan(collation, Some("binary"), live),
                view,
                "[Zone]",
                reason,
            );
            refuses_key_collation(
                &plan(Some("binary"), collation, live),
                view,
                "[Zone (Staff)]",
                reason,
            );
        }
    }

    for collation in ["LEN_RUS_S2", "LEN_RUS_S1_EO"] {
        let many = plan(Some(collation), Some("binary"), false);
        refuses_key_collation(&many, view, "[Zone]", collation);
        let one = plan(Some("binary"), Some(collation), false);
        refuses_key_collation(&one, view, "[Zone (Staff)]", collation);
    }
}

fn plan_key_language(collations: [&str; 2], many: &[&str], one: &[&str], live: bool) -> DataPlan {
    let non_ascii_counts = live
        .then(|| [many, one].map(|keys| keys.iter().filter(|key| !key.is_ascii()).count() as u64));
    plan_key_language_counted(collations, many, one, non_ascii_counts, live)
}

fn plan_key_language_counted(
    collations: [&str; 2],
    many: &[&str],
    one: &[&str],
    non_ascii_counts: Option<[u64; 2]>,
    live: bool,
) -> DataPlan {
    let (model, mut names) = relationship_collation_fixture();
    let source = "federated.store";
    let binding = names.sources.get_mut(source).unwrap();
    for (end, ((field, values), collation)) in [("[Zone]", many), ("[Zone (Staff)]", one)]
        .into_iter()
        .zip(collations)
        .enumerate()
    {
        let column = binding.fields.get_mut(field).unwrap();
        column.collation = Some(collation.to_owned());
        if let Some(counts) = non_ascii_counts {
            column.distinct_count = Some(values.len() as u64);
            column.case_folded_distinct_count = Some(
                values
                    .iter()
                    .map(|key| key.to_lowercase())
                    .collect::<std::collections::BTreeSet<_>>()
                    .len() as u64,
            );
            column.non_ascii_count = Some(counts[end]);
            column.trailing_space_count = Some(0);
            column.null_count = Some(0);
            binding
                .tables
                .iter_mut()
                .find(|table| table.relation == column.relation)
                .unwrap()
                .row_count = Some(values.len() as u64);
        }
    }
    if non_ascii_counts.is_some() {
        let end = |own: &[&str], other: &[&str]| {
            counts(
                own.len() as u64,
                0,
                own.iter().filter(|key| !other.contains(key)).count() as u64,
            )
        };
        names.set_key_counts(source, 0, end(many, one), end(one, many));
    }
    if live {
        names = names.on_staged_copy("rayfin-migrate migrate statistics");
    }
    plan_workbook(&model, &names, &PlanOptions::default()).plan
}

fn assert_key_collation_count_states(
    collations: [&str; 2],
    failing: [&[&str]; 2],
    reason: &str,
    missing_count: &str,
) {
    let view = "Across Tables";
    let plan = |live, counts, [many, one]: [&[&str]; 2]| {
        plan_key_language_counted(collations, many, one, counts, live)
    };
    query(&plan(false, None, [&["A"], &["A"]]), view);
    let missing = plan(true, None, [&["A"], &["A"]]);
    refuses_key_collation(&missing, view, "[Zone]", missing_count);
    assert!(
        refused_member(&missing, view, "keyCollation")
            .contains("the staged copy's statistics do not count it")
    );
    let non_ascii_counts =
        failing.map(|keys| keys.iter().filter(|key| !key.is_ascii()).count() as u64);
    for live in [false, true] {
        query(&plan(live, Some([0; 2]), [&["A"], &["A"]]), view);
        refuses_key_collation(
            &plan(live, Some(non_ascii_counts), failing),
            view,
            "[Zone]",
            reason,
        );
    }
}

#[test]
fn key_collation_counts_for_case_folding() {
    assert_key_collation_count_states(
        ["LEN_RUS_S2"; 2],
        [&["a"], &["A"]],
        "can match values that differ only in case",
        "unmatched keys",
    );
}

#[test]
fn key_collation_counts_for_accent_folding() {
    assert_key_collation_count_states(
        ["LEN_RUS_S1_EO"; 2],
        [&["é"], &["e"]],
        "can match values that differ only in accents",
        "unmatched keys",
    );
}

#[test]
fn key_collation_counts_for_encoded_forms() {
    assert_key_collation_count_states(
        ["LEN_RUS"; 2],
        [&["A", "Ａ"], &["A"]],
        "may treat differently encoded forms of the same text as equal",
        "non-ASCII values",
    );
}

#[test]
fn key_collation_counts_on_the_staged_copy_need_both_ends_of_a_mixed_pair() {
    let (model, mut names) = relationship_collation_fixture();
    let binding = names.sources.get_mut("federated.store").unwrap();
    let icu = binding.fields.get_mut("[Zone]").unwrap();
    icu.collation = Some("LEN_RUS".to_owned());
    icu.non_ascii_count = Some(0);
    let binary = binding.fields.get_mut("[Zone (Staff)]").unwrap();
    binary.collation = Some("binary".to_owned());
    assert_eq!(binary.non_ascii_count, None);
    let view = "Across Tables";
    let plan = |names: &NameMap| plan_workbook(&model, names, &PlanOptions::default()).plan;
    let staged = names
        .clone()
        .on_staged_copy("rayfin-migrate migrate statistics");
    let live = plan(&staged);
    refuses_key_collation(
        &live,
        view,
        "[Zone (Staff)]",
        "non-ASCII values at both ends",
    );
    assert!(
        refused_member(&live, view, "keyCollation")
            .contains("the staged copy's statistics do not count it")
    );
    query(&plan(&names), view);
    names
        .sources
        .get_mut("federated.store")
        .unwrap()
        .fields
        .get_mut("[Zone]")
        .unwrap()
        .non_ascii_count = Some(1);
    refuses_key_collation(
        &plan(&names),
        view,
        "[Zone (Staff)]",
        "a mixed ICU/binary key requires ASCII-only counts at both ends",
    );
}

fn refuses_key_language(collation: &str, many: &[&str], one: &[&str], live: bool) {
    let plan = plan_key_language([collation; 2], many, one, live);
    let message = refused_member(&plan, "Across Tables", "keyCollation");
    assert!(
        message.contains(collation) && message.contains("uses an unsupported language"),
        "{message}"
    );
}

#[test]
fn relationship_key_language_hungarian_contractions_are_refused() {
    refuses_key_language("LHU_S2", &["ccs", "cscs"], &["ccs"], true);
}

#[test]
fn relationship_key_language_case_level_does_not_allow_a_tailoring() {
    refuses_key_language("LHU_S2_EO", &["ccs", "cscs"], &["ccs"], true);
}

#[test]
fn relationship_key_language_lithuanian_primary_mergers_are_refused() {
    refuses_key_language("LLT_S1", &["ti", "ty"], &["ti"], true);
}

#[test]
fn relationship_key_language_greenlandic_is_refused() {
    // Greenlandic's tailoring equates `q` and `K'` at primary strength (ICU 78.3).
    refuses_key_language("LKL_S1", &["q", "K'"], &["K'"], true);
}

#[test]
fn relationship_key_language_thai_tertiary_is_refused() {
    for live in [true, false] {
        refuses_key_language("LTH_S3", &["A-1", "A1"], &["A1"], live);
    }
}

#[test]
fn relationship_key_language_thai_default_is_refused() {
    for live in [false, true] {
        refuses_key_language("LTH", &["A-1", "A1"], &["A1"], live);
    }
}

#[test]
fn relationship_key_language_controls_plan() {
    for (collation, live) in [("LEN_RUS_S2", true), ("LROOT", true), ("binary", false)] {
        let plan = plan_key_language([collation; 2], &["ccs", "cscs"], &["ccs"], live);
        query(&plan, "Across Tables");
    }
}

#[test]
fn mixed_key_collation_requires_ascii_on_the_binary_end() {
    assert_key_collation_count_states(
        ["LEN_RUS_S2", "binary"],
        [&["A"], &["A", "Ａ"]],
        "a mixed ICU/binary key requires ASCII-only counts at both ends",
        "non-ASCII values at both ends",
    );
}

#[test]
fn mixed_key_collation_binary_only_control_plans_without_counts() {
    let plan = plan_key_language(["binary"; 2], &["A"], &["A", "Ａ"], false);
    query(&plan, "Across Tables");
}

#[test]
fn relationship_key_language_requires_ascii_in_japanese() {
    let plan = plan_key_language(["LJA_S3"; 2], &["A", "Ａ"], &["A"], true);
    refuses_key_collation(
        &plan,
        "Across Tables",
        "[Zone]",
        "may treat differently encoded forms of the same text as equal",
    );
    let ascii = plan_key_language(["LJA_S3"; 2], &["A", "B"], &["A"], true);
    query(&ascii, "Across Tables");
}

#[test]
fn relationship_key_language_requires_ascii_in_korean() {
    let plan = plan_key_language(["LKO_RKR"; 2], &["A"], &["A", "Ａ"], true);
    refuses_key_collation(
        &plan,
        "Across Tables",
        "[Zone (Staff)]",
        "may treat differently encoded forms of the same text as equal",
    );
    let ascii = plan_key_language(["LKO_RKR"; 2], &["A"], &["A", "B"], true);
    query(&ascii, "Across Tables");
}

#[test]
fn relationship_key_language_requires_ascii_on_the_paired_binary_end() {
    let plan = plan_key_language(["LJA_S3", "binary"], &["A"], &["A", "Ａ"], true);
    let message = refused_member(&plan, "Across Tables", "keyCollation");
    assert!(
        message.contains("[Zone (Staff)]")
            && message.contains("a mixed ICU/binary key requires ASCII-only counts at both ends"),
        "{message}"
    );
}

#[test]
fn relationship_key_collation_variant_refuses_even_with_exact_counts() {
    let cases = |collation| plan_key_language([collation; 2], &["ccs", "cscs"], &["ccs"], true);
    query(&cases("LEN_RUS_S2"), "Across Tables");
    refuses_key_collation(
        &cases("LEN_VPOSIX_S2"),
        "Across Tables",
        "LEN_VPOSIX_S2",
        "a collation variant whose comparison has not been checked",
    );
}

#[test]
fn relationship_keys_refuse_controls_counted_by_the_statistics_notebook() {
    let one = ["AB"];
    let ascii = ["AB", "CD"];
    let start_of_heading = ["AB", "A\u{1}B"];
    let delete = ["AB", "A\u{7f}B"];
    let whitespace = ["A\tB", "A\nB", "A\rB"];
    let columns: [&[&str]; 5] = [&one, &ascii, &start_of_heading, &delete, &whitespace];
    let [
        one_count,
        ascii_count,
        start_count,
        delete_count,
        whitespace_count,
    ]: [u64; 5] = serde_json::from_value(run_model_python(
        r#"
import ast
import json
import re
import sys

payload = json.load(sys.stdin)
value, = (
    stmt.value for stmt in ast.parse(payload["notebook"]).body
    if isinstance(stmt, ast.Assign)
    and any(isinstance(target, ast.Name) and target.id == "NON_ASCII" for target in stmt.targets)
)
pattern = re.compile(ast.literal_eval(value))
print(json.dumps([
    len({key for key in keys if pattern.search(key)})
    for keys in payload["columns"]
]))
"#,
        json!({
            "notebook": include_str!("../../fabric/src/notebook/stats.py"),
            "columns": columns,
        }),
    ))
    .unwrap();
    let plan = |many, count| {
        plan_key_language_counted(["LEN_RUS"; 2], many, &one, Some([count, one_count]), true)
    };
    query(&plan(&ascii, ascii_count), "Across Tables");
    for (many, count) in [(&start_of_heading, start_count), (&delete, delete_count)] {
        refuses_key_collation(
            &plan(many, count),
            "Across Tables",
            "[Zone]",
            "may treat differently encoded forms of the same text as equal",
        );
    }
    assert_eq!(
        [
            one_count,
            ascii_count,
            start_count,
            delete_count,
            whitespace_count
        ],
        [0, 0, 1, 1, 0],
    );
}

#[test]
fn offline_icu_relationship_keys_check_each_present_ascii_count() {
    let (model, names) = lookup_model(FIXTURE);
    let fields = ["[Zone]", "[Zone (Staff)]"];
    let plan = |collation: &str, non_ascii: [Option<u64>; 2]| {
        let mut names = names.clone();
        let binding = names.sources.get_mut("federated.store").unwrap();
        for (field, count) in fields.into_iter().zip(non_ascii) {
            let column = binding.fields.get_mut(field).unwrap();
            column.collation = Some(collation.to_owned());
            column.non_ascii_count = count;
        }
        plan_workbook(&model, &names, &PlanOptions::default()).plan
    };
    let view = "Across Tables";
    query(&plan("LEN_RUS", [Some(0), Some(0)]), view);
    query(&plan("binary", [None, Some(1)]), view);
    for (index, field) in fields.into_iter().enumerate() {
        let mut non_ascii = [Some(0), Some(0)];
        non_ascii[1 - index] = None;
        query(&plan("LEN_RUS", non_ascii), view);
        non_ascii[index] = Some(1);
        refuses_key_collation(
            &plan("LEN_RUS", non_ascii),
            view,
            field,
            "may treat differently encoded forms of the same text as equal",
        );
    }
}

#[test]
fn key_collation_is_checked_on_a_part_of_a_composite_relationship() {
    let (model, mut names) = composite_names_of(COMPOSITE);
    for table in &mut names.sources.get_mut("federated.composite").unwrap().tables {
        table.row_count = Some(1);
    }
    case_split_keys(
        &mut names,
        "federated.composite",
        0,
        [
            ("[Zone]", Some("binary")),
            ("[Zone (Targets)]", Some("LEN_RUS_S2")),
        ],
    );
    let plan = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    refuses_key_collation(&plan, "By Label", "[Zone (Targets)]", "LEN_RUS_S2");
}

#[test]
fn key_collation_is_checked_on_a_lookup_relationship() {
    let fields = ["[Product ID]", "[Product ID (Catalogue)]"];
    let (model, mut names) = lookup_model(&text_key_fields(LOOKUP, &fields));
    case_split_keys(
        &mut names,
        "federated.lookup",
        0,
        [(fields[0], Some("LEN_RUS_S2")), (fields[1], Some("binary"))],
    );
    let plan = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    refuses_key_collation(&plan, "A Lookup", fields[0], "LEN_RUS_S2");
}

fn assert_text_key_proof_cases(
    model: &SemanticModel,
    mut names: NameMap,
    datasource: &str,
    index: usize,
    fields: [&str; 2],
    view: &str,
) {
    use rfm_ir::plan::ScalarType;

    #[derive(Clone, Copy, Debug)]
    enum Case {
        Exact,
        BothUnmatched,
        Variants,
        NonAscii,
        TrailingSpaces,
        UncountedEnd,
        UncountedColumn,
        Offline,
        OfflineAbsent,
        OfflineUnmatched,
        OfflinePartial,
        Unparsed,
        Undeclared,
    }

    let binding = names.sources.get_mut(datasource).unwrap();
    binding.statistics_command = Some("rayfin-migrate migrate statistics".to_owned());
    for column in binding.fields.values_mut() {
        if column.value_type == Some(ScalarType::String) {
            column.distinct_count = column.distinct_count.or(Some(3));
            column.case_folded_distinct_count = column.distinct_count;
            column.non_ascii_count = Some(0);
            column.trailing_space_count = Some(0);
        }
    }
    for case in [
        Case::Exact,
        Case::Offline,
        Case::OfflineAbsent,
        Case::BothUnmatched,
        Case::Variants,
        Case::NonAscii,
        Case::TrailingSpaces,
        Case::UncountedEnd,
        Case::UncountedColumn,
        Case::OfflineUnmatched,
        Case::OfflinePartial,
        Case::Unparsed,
        Case::Undeclared,
    ] {
        let mut names = names.clone();
        let binding = names.sources.get_mut(datasource).unwrap();
        for field in fields {
            let collation = if matches!(case, Case::Unparsed | Case::Undeclared) {
                "binary"
            } else {
                "LEN_RUS_S2"
            };
            binding.fields.get_mut(field).unwrap().collation = Some(collation.to_owned());
        }
        let edge = &mut binding.relationships[index];
        let column = binding.fields.get_mut(fields[1]).unwrap();
        match case {
            Case::Exact => {}
            Case::BothUnmatched => {
                edge.first.counts.as_mut().unwrap().unmatched = 1;
                edge.second.counts.as_mut().unwrap().unmatched = 1;
            }
            Case::Variants => {
                column.case_folded_distinct_count = column.distinct_count.map(|n| n - 1);
            }
            Case::NonAscii => column.non_ascii_count = Some(1),
            Case::TrailingSpaces => column.trailing_space_count = Some(1),
            Case::UncountedEnd => {
                if edge.first.counts.unwrap().unmatched == 0 {
                    edge.second.counts = None;
                } else {
                    edge.first.counts = None;
                }
            }
            Case::UncountedColumn => column.case_folded_distinct_count = None,
            Case::Offline => binding.statistics_command = None,
            Case::OfflineAbsent => {
                binding.statistics_command = None;
                edge.first.counts = None;
                edge.second.counts = None;
            }
            Case::OfflineUnmatched => {
                binding.statistics_command = None;
                edge.first.counts.as_mut().unwrap().unmatched = 1;
                edge.second.counts.as_mut().unwrap().unmatched = 1;
            }
            Case::OfflinePartial => {
                binding.statistics_command = None;
                edge.first.counts = None;
                column.non_ascii_count = Some(1);
            }
            Case::Unparsed => column.collation = Some("unknown".to_owned()),
            Case::Undeclared => column.collation = None,
        }
        let plan = plan_workbook(model, &names, &PlanOptions::default()).plan;
        if matches!(case, Case::Exact | Case::Offline | Case::OfflineAbsent) {
            let w = sheet(&plan, view);
            assert!(
                w.query.is_some(),
                "{view}: {case:?} key did not plan: {:?}",
                w.blockers
            );
        } else {
            let message = refused_member(&plan, view, "keyCollation");
            let reason = match case {
                Case::Unparsed => "cannot be interpreted",
                Case::Undeclared => "declares no collation",
                Case::UncountedEnd => "unmatched keys",
                Case::UncountedColumn => "case-folded distinct values",
                _ => "differ only in case",
            };
            assert!(message.contains(reason), "{case:?}: {message}");
            if matches!(case, Case::UncountedEnd | Case::UncountedColumn) {
                assert!(
                    message.contains("the staged copy's statistics do not count it"),
                    "{case:?}: {message}"
                );
            }
        }
    }
}

#[test]
fn text_key_proof_for_a_relationship() {
    let (model, mut names) = lookup_model(FIXTURE);
    let source = "federated.store";
    let fields = ["[Zone]", "[Zone (Staff)]"];
    let binding = names.sources.get_mut(source).unwrap();
    for table in &mut binding.tables {
        table.row_count = Some(if table.relation == "Sales_0A1B" { 2 } else { 3 });
    }
    for (field, distinct) in fields.into_iter().zip([2, 3]) {
        let column = binding.fields.get_mut(field).unwrap();
        column.distinct_count = Some(distinct);
        column.null_count = Some(0);
    }
    names.set_key_counts(source, 0, counts(2, 0, 0), counts(3, 0, 1));
    assert_text_key_proof_cases(&model, names, source, 0, fields, "Across Tables");
}

#[test]
fn text_key_proof_for_a_composite_relationship_with_a_date_part() {
    let (model, mut names) = composite_names_of(COMPOSITE);
    let source = "federated.composite";
    names.set_key_counts(source, 0, counts(7, 0, 1), counts(6, 0, 0));
    assert_text_key_proof_cases(
        &model,
        names,
        source,
        0,
        ["[Zone]", "[Zone (Targets)]"],
        "By Label",
    );
}

#[test]
fn text_key_proof_for_a_lookup() {
    let fields = ["[Product ID]", "[Product ID (Catalogue)]"];
    let (model, names) = lookup_model(&text_key_fields(LOOKUP, &fields));
    let names = lookup_live(&names, counts(2, 0, 0), counts(2, 0, 0), 2);
    assert_text_key_proof_cases(&model, names, "federated.lookup", 0, fields, "A Lookup");
}

fn plan_lookup(xml: &str, many: KeyCounts, one: KeyCounts, one_rows: u64) -> DataPlan {
    let (model, names) = lookup_model(xml);
    let names = lookup_live(&names, many, one, one_rows);
    plan_workbook(&model, &names, &PlanOptions::default()).plan
}

fn refused_member<'a>(plan: &'a DataPlan, sheet_name: &str, member: &str) -> &'a str {
    let w = sheet(plan, sheet_name);
    assert!(w.query.is_none(), "{sheet_name} planned");
    let construct = format!("multipleTables:{member}");
    &w.blockers
        .iter()
        .find(|b| b.construct == construct)
        .unwrap_or_else(|| panic!("{sheet_name}: wanted {construct}, found {:?}", w.blockers))
        .message
}

fn sql_table(plan: &DataPlan, table: &str) -> rfm_plan::sql::DeriveTable {
    plan.designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .find(|d| d.table == table)
        .unwrap_or_else(|| panic!("no derive for {table}"))
}

fn run_derive(table: &rfm_plan::sql::DeriveTable, rows: &str, query: &str) -> Value {
    run_derive_with_versions(table, rows, query, json!({}))
}

fn run_derive_with_versions(
    table: &rfm_plan::sql::DeriveTable,
    rows: &str,
    query: &str,
    versions: Value,
) -> Value {
    let input = json!({
        "notebook": include_str!("../../fabric/src/notebook/derive.py"),
        "data": rows,
        "versions": versions,
        "table": {
            "table": table.table,
            "deltaTable": table.delta_table,
            "sourceTable": table.source_table,
            "sql": table.sql,
            "reads": table.reads,
            "keptSql": table.kept_sql,
            "lookupRowsSql": table.lookup_rows_sql,
        },
        "query": query,
    });
    run_model_python(include_str!("fixtures/derive_sqlite.py"), input)
}

fn run_model_python(script: &str, input: Value) -> Value {
    let python = std::env::var_os("RFM_PYTHON").unwrap_or_else(|| {
        let default = if cfg!(windows) { "python" } else { "python3" };
        default.into()
    });
    let mut child = Command::new(python)
        .env("PYTHONIOENCODING", "utf-8")
        .args(["-I", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Python is required for model tests; RFM_PYTHON names the Python executable");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

const LOOKUP_ROWS: &str = "
CREATE TABLE sales_0a1b (product_id INTEGER, units INTEGER);
INSERT INTO sales_0a1b VALUES (1, 2), (2, 0);
CREATE TABLE supply_2c3d (product_id INTEGER, unit_cost REAL, label TEXT);
INSERT INTO supply_2c3d VALUES (1, 10, 'A');";

fn lookup_derive(deviation: Option<Deviation>) -> rfm_plan::sql::DeriveTable {
    let (model, names) = lookup_model(LOOKUP);
    let options = PlanOptions {
        deviation,
        ..PlanOptions::default()
    };
    let plan = plan_workbook(&model, &names, &options).plan;
    query(&plan, "A Lookup");
    sql_table(&plan, "Sales")
}

#[test]
fn lookup_null_on_unmatched_row() {
    let avg = "SELECT AVG(sum_units) FROM sales_0a1b_model";
    let table = lookup_derive(None);
    let matched = run_derive(&table, LOOKUP_ROWS, avg);
    assert_eq!(matched["table"]["rows"], 2, "{matched}");
    assert_eq!(matched["reads"], json!(["sales_0a1b", "supply_2c3d"]));
    assert_eq!(matched["value"], 20.0);
    let deviation = Deviation::from_name("lookup-on-unmatched").expect("unmatched deviation");
    let deviated = run_derive(&lookup_derive(Some(deviation)), LOOKUP_ROWS, avg);
    assert_eq!(deviated["table"]["rows"], 2, "{deviated}");
    assert_eq!(deviated["value"], 10.0);
}

#[test]
fn lookup_changed_row_count_is_refused() {
    let mut table = lookup_derive(None);
    // Drop the duplicated row at the later filter. The match count must be checked before
    // this filter, even though its kept-row count now agrees with the unjoined table.
    table.sql.push_str("\nWHERE `product_id` <> 1");
    table.kept_sql = Some("SELECT COUNT(*) FROM sales_0a1b WHERE product_id <> 1".to_owned());
    let rows = format!("{LOOKUP_ROWS}\nINSERT INTO supply_2c3d VALUES (1, 11, 'B');");
    let result = run_derive(&table, &rows, "SELECT COUNT(*) FROM sales_0a1b_model");
    assert_eq!(result["table"]["status"], "failed", "{result}");
    assert!(
        result["table"]["error"]["message"]
            .as_str()
            .is_some_and(|s| s.contains("lookupChangedRowCount")
                && s.contains("2")
                && s.contains("3")),
        "{result}"
    );
}

#[test]
fn lookup_ignores_key_changes_the_value_not_the_row_count() {
    let rows = "
CREATE TABLE sales_0a1b (zone TEXT, product TEXT, amount REAL);
INSERT INTO sales_0a1b VALUES ('East', 'one', 5), ('West', 'one', 10), ('unknown', 'one', 20);
CREATE TABLE staff_2c3d (zone TEXT, region TEXT, manager TEXT);
INSERT INTO staff_2c3d VALUES ('East', 'E', 'Ada'), ('West', 'W', 'Monica');
CREATE TABLE products_6a7b (product TEXT, category TEXT);
INSERT INTO products_6a7b VALUES ('one', 'A');";
    let (model, names) = tree_names();
    let run = |deviation| {
        let options = PlanOptions {
            deviation,
            ..PlanOptions::default()
        };
        let plan = plan_workbook(&model, &names, &options).plan;
        query(&plan, "Mixed Calc");
        run_derive(
            &sql_table(&plan, "Sales"),
            rows,
            "SELECT SUM(amount_per_manager_letter) FROM sales_0a1b_model",
        )
    };
    let normal = run(None);
    let deviation = Deviation::from_name("lookup-ignores-key").expect("wrong-key deviation");
    let deviated = run(Some(deviation));
    for result in [&normal, &deviated] {
        assert_eq!(result["table"]["rows"], 3, "{result}");
    }
    assert_eq!(normal["value"], 75.0);
    assert_eq!(deviated["value"], 60.0);
}

#[test]
fn lookup_derived_column_reads_one_side() {
    let plan = plan_lookup(LOOKUP, counts(2, 0, 1), counts(1, 0, 0), 1);
    assert_eq!(query(&plan, "A Lookup").table, "Sales");
    assert_eq!(query(&plan, "Z Native").group_by[0].table, "Products");
    let sales = sql_table(&plan, "Sales");
    assert!(sales.sql.contains("LEFT JOIN"), "{}", sales.sql);
    assert!(sales.reads.contains(&"supply_2c3d".to_owned()));
    assert!(sql_table(&plan, "Products").source_table == "supply_2c3d");
    let mut text = sql(&plan);
    let _ = writeln!(text, "-- A Lookup\n{}", dax(&plan, "A Lookup"));
    insta::assert_json_snapshot!("model_relationship_lookup_plan", plan);
    insta::assert_snapshot!("model_relationship_lookup_sql_dax", text);
}

#[test]
fn lookup_never_copies_a_one_side_measure() {
    let xml = LOOKUP
        .replace(COST_FORMULA, "SUM([Units]) + SUM([Unit Cost])")
        .replacen(
            "<column-instance column='[Calc_Cost]' derivation='Avg'",
            &format!("{LABEL_INSTANCE}\n<column-instance column='[Calc_Cost]' derivation='User'"),
            1,
        )
        .replace("[avg:Calc_Cost:qk]", "[usr:Calc_Cost:qk]")
        .replacen(
            "<rows />",
            "<rows>[federated.lookup].[none:Label:nk]</rows>",
            1,
        );
    let plan = plan_lookup(&xml, counts(1, 0, 0), counts(1, 0, 0), 1);
    let refused = sheet(&plan, "A Lookup");
    assert!(refused.query.is_none(), "a related measure planned");
    assert!(
        refused
            .blockers
            .iter()
            .any(|b| b.construct == "multipleTables"
                && b.message.contains("reads a table related to")),
        "{:?}",
        refused.blockers
    );
    assert_eq!(query(&plan, "Z Native").table, "Sales");
    let sales = plan
        .designs
        .iter()
        .flat_map(|d| d.tables.iter())
        .find(|t| t.name == "Sales")
        .unwrap();
    assert!(sales.lookups.is_empty(), "{:?}", sales.lookups);
    assert!(
        sales.columns.iter().all(|c| match &c.definition {
            ColumnDefinition::Copy { column } => column != "unit_cost",
            ColumnDefinition::Derived { .. } => false,
            _ => true,
        }),
        "{:?}",
        sales.columns
    );
}

fn with_fixed_lookup(scope: &str) -> String {
    let fixed = format!(
        "<column caption='Fixed cost' datatype='real' name='[FixedCost]' role='measure' \
         type='quantitative'><calculation class='tableau' \
         formula='{{{scope}AVG([Calc_Cost])}}' /></column>"
    );
    LOOKUP
        .replacen(
            "      <extract",
            &format!("      {fixed}\n      <extract"),
            1,
        )
        .replace(
            "column='[Calc_Cost]' derivation='Avg'",
            "column='[FixedCost]' derivation='Avg'",
        )
        .replace("[avg:Calc_Cost:qk]", "[avg:FixedCost:qk]")
}

#[test]
fn lookup_inside_fixed() {
    let rows = LOOKUP_ROWS.replace("(2, 0)", "(2, 2)");
    let formula = COST_FORMULA.replace("THEN", "AND [Unit Cost] &gt; 0 THEN");
    for scope in ["", "FIXED [Units] : "] {
        let xml = with_fixed_lookup(scope).replace(COST_FORMULA, &formula);
        let plan = plan_lookup(&xml, counts(2, 0, 1), counts(1, 0, 0), 1);
        assert_eq!(query(&plan, "A Lookup").table, "Sales");
        let result = run_derive(
            &sql_table(&plan, "Sales"),
            &rows,
            "SELECT SUM(fixed_cost) FROM sales_0a1b_model",
        );
        assert_eq!(result["table"]["rows"], 2, "{result}");
        assert_eq!(result["value"], 40.0, "{scope}: {result}");
    }
}

#[test]
fn nested_fixed_lookup_uses_only_proven_grain() {
    let outer = "<column datatype='real' name='[OuterLookup]' role='measure' type='quantitative'>\
                 <calculation class='tableau' \
                 formula='{FIXED [Units] : SUM([FixedCost] + 1)}' /></column>";
    let xml = with_fixed_lookup("FIXED [Units] : ")
        .replacen(
            "      <extract",
            &format!("      {outer}\n      <extract"),
            1,
        )
        .replace(
            "column='[FixedCost]' derivation='Avg'",
            "column='[OuterLookup]' derivation='Avg'",
        )
        .replace("[avg:FixedCost:qk]", "[avg:OuterLookup:qk]");
    let ranked = "__rfm_nested_1_rank";
    let local = xml.replace(
        COST_FORMULA,
        &COST_FORMULA.replace("[Unit Cost]", "[Units]"),
    );
    let local = plan_lookup(&local, counts(2, 0, 1), counts(1, 0, 0), 1);
    assert_eq!(query(&local, "A Lookup").table, "Sales");
    assert!(sql_table(&local, "Sales").sql.contains(ranked));

    let min = xml.replace("SUM([FixedCost] + 1)", "MIN([FixedCost])");
    let min = plan_lookup(&min, counts(2, 0, 1), counts(1, 0, 0), 1);
    assert_eq!(query(&min, "A Lookup").table, "Sales");
    let sql = sql_table(&min, "Sales").sql;
    assert!(sql.contains("min(`__rfm_nested_1`) OVER"), "{sql}");
    assert!(sql.contains("__rfm_lookup_1_value_unit_cost"), "{sql}");
    assert!(!sql.contains(ranked), "{sql}");

    let (model, names) = lookup_model(&xml);
    let names = lookup_live(&names, counts(2, 0, 1), counts(1, 0, 0), 1);
    for deviation in [None, Some(Deviation::NestedFixedPerRow)] {
        let options = PlanOptions {
            deviation,
            ..PlanOptions::default()
        };
        let plan = plan_workbook(&model, &names, &options).plan;
        let w = sheet(&plan, "A Lookup");
        assert!(w.query.is_none(), "lookup window planned");
        assert!(
            matches!(w.blockers.as_slice(), [b] if b.construct == "fixedGrainAggregate"
            && b.message.ends_with(
                "whose FIXED values read a value looked up through a relationship (rule L6w)"
            )),
            "{:?}",
            w.blockers
        );
        assert!(!sql_table(&plan, "Sales").sql.contains(ranked));
    }
}

#[test]
fn lookup_inside_fixed_refuses_one_side_dimension() {
    let xml = with_fixed_lookup("FIXED [Label] : ");
    let plan = plan_lookup(&xml, counts(1, 0, 0), counts(1, 0, 0), 1);
    refused_member(&plan, "A Lookup", "unmatchedDimension");
}

#[test]
fn lookup_of_one_side_fixed() {
    // The latest date is on an unmatched Products row.
    let rows = "
CREATE TABLE sales_0a1b (product_id TEXT, units INTEGER);
INSERT INTO sales_0a1b VALUES ('2025-01-01', 2), ('2025-02-01', 0);
CREATE TABLE supply_2c3d (product_id TEXT, unit_cost REAL, label TEXT);
INSERT INTO supply_2c3d VALUES ('2025-01-01', 10, 'A'), ('2025-03-01', 10, 'A');";
    for scope in ["", "FIXED [Label] : "] {
        let multiplier = format!(
            "(IF {{{scope}MAX([Product ID (Catalogue)])}} = #2025-03-01# THEN 10 ELSE 1 END)"
        );
        let formula = COST_FORMULA.replace("[Unit Cost]", &multiplier);
        let xml = lookup_date_keys().replace(COST_FORMULA, &formula);
        let plan = plan_lookup(&xml, counts(2, 0, 1), counts(2, 0, 1), 2);
        assert_eq!(query(&plan, "A Lookup").table, "Sales");
        let products = sql_table(&plan, "Products");
        assert!(
            !products.sql.contains("max(`product_id`) OVER"),
            "{}",
            products.sql
        );
        let sales = sql_table(&plan, "Sales");
        assert_eq!(sales.reads, ["supply_2c3d"]);
        let result = run_derive(&sales, rows, "SELECT AVG(sum_units) FROM sales_0a1b_model");
        assert_eq!(result["table"]["rows"], 2, "{result}");
        assert_eq!(result["value"], 20.0, "{scope}: {result}");
    }
}

#[test]
fn lookup_of_one_side_fixed_with_direct_dimension() {
    let fixed = "<column caption='Maximum Cost' datatype='real' name='[MaxCost]' role='dimension' type='ordinal'>\
                 <calculation class='tableau' formula='{MAX([Unit Cost])}' /></column>";
    let xml = LOOKUP
        .replace(COST_FORMULA, "[Units] * [MaxCost]")
        .replacen("      <extract", &format!("      {fixed}\n      <extract"), 1)
        .replacen(
            "<column-instance column='[Calc_Cost]'",
            "<column-instance column='[MaxCost]' derivation='None' name='[none:MaxCost:ok]' pivot='key' type='ordinal' />\
             <column-instance column='[Calc_Cost]'",
            1,
        )
        .replacen("<rows />", "<rows>[federated.lookup].[none:MaxCost:ok]</rows>", 1);
    let rows = "
CREATE TABLE sales_0a1b (product_id INTEGER, units INTEGER);
INSERT INTO sales_0a1b VALUES (1, 2), (2, 4);
CREATE TABLE supply_2c3d (product_id INTEGER, unit_cost REAL, label TEXT);
INSERT INTO supply_2c3d VALUES (1, 10, 'A'), (2, 20, 'B'), (3, 50, 'C');";
    let (model, names) = lookup_model(&xml);
    let plan = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    assert_eq!(
        query(&plan, "A Lookup").group_by,
        [ColumnRef {
            table: "Products".to_owned(),
            column: "Maximum Cost".to_owned(),
        }]
    );
    let products = sql_table(&plan, "Products");
    let result = run_derive(
        &products,
        rows,
        "SELECT COUNT(*) FROM supply_2c3d_model WHERE maximum_cost = 50",
    );
    assert_eq!(result["value"], 3, "{result}");
    let sales = sql_table(&plan, "Sales");
    let result = run_derive(&sales, rows, "SELECT AVG(sum_units) FROM sales_0a1b_model");
    assert_eq!(result["value"], 150.0, "{result}");

    let live = plan_lookup(&xml, counts(2, 0, 0), counts(3, 0, 1), 3);
    let reason = refused_member(&live, "A Lookup", "unmatchedMembers");
    assert!(reason.contains("1 unmatched one-side rows"), "{reason}");
}

fn lookup_date_keys() -> String {
    LOOKUP
        .replace("datatype='integer' name='[Product ID", "datatype='date' name='[Product ID")
        .replacen("<local-type>integer</local-type>", "<local-type>date</local-type>", 1)
        .replace(
            "<parent-name>[Supply_2C3D]</parent-name>\n              <local-type>integer</local-type>",
            "<parent-name>[Supply_2C3D]</parent-name>\n              <local-type>date</local-type>",
        )
}

#[test]
fn lookup_of_one_side_fixed_reads_dates_before_holding() {
    let early = "{MIN([Product ID (Catalogue)])}";
    let column = format!(
        "<column caption='Lookup Date' datatype='date' name='[LookupDate]' role='dimension' type='ordinal'>\
         <calculation class='tableau' formula='IF [Units] &gt; 0 THEN {early} END' /></column>"
    );
    let xml = lookup_date_keys()
        .replace(
            COST_FORMULA,
            &format!("IF {early} = #1899-12-29# THEN [Units] ELSE 0 END"),
        )
        .replacen("      <extract", &format!("      {column}\n      <extract"), 1)
        .replacen(
            "<column-instance column='[Calc_Cost]'",
            "<column-instance column='[LookupDate]' derivation='None' name='[none:LookupDate:ok]' pivot='key' type='ordinal' />\
             <column-instance column='[Calc_Cost]'",
            1,
        )
        .replacen("<rows />", "<rows>[federated.lookup].[none:LookupDate:ok]</rows>", 1);
    let plan = plan_lookup(&xml, counts(2, 0, 0), counts(2, 0, 0), 2);
    assert_eq!(query(&plan, "A Lookup").table, "Sales");
    let rows = "
CREATE TABLE sales_0a1b (product_id TEXT, units INTEGER);
INSERT INTO sales_0a1b VALUES ('1899-12-29', 2), ('1900-01-02', 3);
CREATE TABLE supply_2c3d (product_id TEXT, unit_cost REAL, label TEXT);
INSERT INTO supply_2c3d VALUES ('1899-12-29', 10, 'A'), ('1900-01-02', 10, 'A');";
    let result = run_derive(
        &sql_table(&plan, "Sales"),
        rows,
        "SELECT SUM(sum_units) FROM sales_0a1b_model WHERE lookup_date IS NULL",
    );
    assert_eq!(result["table"]["rows"], 2, "{result}");
    assert_eq!(result["value"], 5.0, "{result}");
}

#[test]
fn lookup_of_one_side_fixed_refuses_related_source_filter() {
    let filter = "<filter class='categorical' column='[Label]'>\
                  <groupfilter function='member' level='[Label]' member='&quot;A&quot;' /></filter>";
    let xml = LOOKUP
        .replace("[Units] * [Unit Cost]", "[Units] * {MAX([Unit Cost])}")
        .replace(
            "    </datasource>",
            &format!("      {filter}\n    </datasource>"),
        );
    let plan = plan_lookup(&xml, counts(1, 0, 0), counts(1, 0, 0), 1);
    let w = sheet(&plan, "A Lookup");
    assert!(w.query.is_none());
    assert!(
        w.blockers.iter().any(|b| b.construct == "multipleTables"
            && b.message
                .contains("a data source filter reads a related table")),
        "{:?}",
        w.blockers
    );
}

#[test]
fn lookup_of_mixed_lod_refused() {
    let formula = COST_FORMULA.replace(
        "[Unit Cost]",
        "([Unit Cost] + {MAX([Units] * [Unit Cost])})",
    );
    let plan = plan_lookup(
        &LOOKUP.replace(COST_FORMULA, &formula),
        counts(1, 0, 0),
        counts(1, 0, 0),
        1,
    );
    refused_member(&plan, "A Lookup", "lookupOfMixedLod");
}

#[test]
fn lookup_mixed_lod_cannot_hide_a_valid_orientation_refusal() {
    let xml = lookup_as_dimension(
        &LOOKUP
            .replace(COST_FORMULA, "[Units] + {AVG([Units] * [Unit Cost])}")
            .replace("Supply_2C3D", "AProducts_2C3D")
            .replace(
                "<expression op='='>
              <expression op='[Product ID]' />
              <expression op='[Product ID (Catalogue)]' />
            </expression>",
                "<expression op='AND'>
              <expression op='='>
                <expression op='[Product ID]' />
                <expression op='[Product ID (Catalogue)]' />
              </expression>
              <expression op='='>
                <expression op='FLOAT([Units])' />
                <expression op='[Unit Cost]' />
              </expression>
            </expression>",
            ),
    );
    let plan = plan_lookup(&xml, counts(2, 0, 1), counts(1, 0, 0), 1);
    let reason = refused_member(&plan, "A Lookup", "unmatchedDimension");
    assert!(
        reason.contains("rule R2.11 relates a computed key only on the many side's end"),
        "{reason}"
    );
}

#[test]
fn lookup_refuses_many_to_many() {
    let plan = plan_lookup(LOOKUP, counts(1, 0, 0), counts(1, 0, 0), 2);
    refused_member(&plan, "A Lookup", "manyToMany");
}

fn lookup_as_dimension(xml: &str) -> String {
    let dimension = "<column-instance column='[Calc_Cost]' derivation='None' name='[none:Calc_Cost:ok]' pivot='key' type='ordinal' />";
    xml.replacen(
        "<column-instance column='[Calc_Cost]' derivation='Avg' name='[avg:Calc_Cost:qk]' pivot='key' type='quantitative' />",
        &format!("{dimension}\n<column-instance column='[Units]' derivation='Sum' name='[sum:Units:qk]' pivot='key' type='quantitative' />"),
        1,
    )
    .replacen(
        "<rows />\n        <cols>[federated.lookup].[avg:Calc_Cost:qk]</cols>",
        "<rows>[federated.lookup].[none:Calc_Cost:ok]</rows>\n        <cols>[federated.lookup].[sum:Units:qk]</cols>",
        1,
    )
}

#[test]
fn lookup_refuses_dimension_with_unmatched() {
    let xml = lookup_as_dimension(LOOKUP);
    for many in [counts(2, 0, 1), counts(1, 1, 0)] {
        let plan = plan_lookup(&xml, many, counts(1, 0, 0), 1);
        refused_member(&plan, "A Lookup", "unmatchedDimension");
    }
    let plan = plan_lookup(&xml, counts(1, 0, 0), counts(1, 0, 0), 1);
    assert_eq!(query(&plan, "A Lookup").group_by[0].table, "Sales");
}

#[test]
fn lookup_refuses_null_test() {
    for formula in [
        "IF ISNULL([Unit Cost]) THEN 0 ELSE [Units] * [Unit Cost] END",
        "[Units] * IFNULL([Unit Cost], 0)",
        "[Units] * ZN([Unit Cost])",
    ] {
        let xml = LOOKUP.replace(COST_FORMULA, formula);
        // Both many rows have the same unmatched key, so reversing the
        // orientation cannot turn their table into a unique one side.
        let plan = plan_lookup(&xml, counts(1, 0, 2), counts(1, 0, 1), 1);
        refused_member(&plan, "A Lookup", "nullTest");
        let plan = plan_lookup(&xml, counts(1, 0, 0), counts(1, 0, 0), 1);
        assert_eq!(query(&plan, "A Lookup").table, "Sales");
    }
}

#[test]
fn lookup_refuses_group_by_one_side_with_unmatched_members() {
    let xml = LOOKUP
        .replacen(
            "<column-instance column='[Calc_Cost]'",
            &format!("{LABEL_INSTANCE}\n<column-instance column='[Calc_Cost]'"),
            1,
        )
        .replacen(
            "<rows />",
            "<rows>[federated.lookup].[none:Label:nk]</rows>",
            1,
        );
    let plan = plan_lookup(&xml, counts(1, 0, 0), counts(2, 0, 1), 2);
    refused_member(&plan, "A Lookup", "unmatchedMembers");
    assert_eq!(query(&plan, "Z Native").group_by[0].table, "Products");
    let plan = plan_lookup(&xml, counts(2, 0, 0), counts(2, 0, 0), 2);
    assert_eq!(query(&plan, "A Lookup").group_by[0].table, "Products");
}

#[test]
fn lookup_refuses_other_aggregates() {
    let xml = LOOKUP
        .replace("derivation='Avg'", "derivation='Median'")
        .replace("avg:Calc_Cost", "med:Calc_Cost");
    let plan = plan_lookup(&xml, counts(2, 0, 1), counts(1, 0, 0), 1);
    refused_member(&plan, "A Lookup", "lookupAggregate");
}

#[test]
fn lookup_offline_passes_statistic_conditions() {
    let (model, names) = lookup_model(LOOKUP);
    let plan = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    assert_eq!(query(&plan, "A Lookup").table, "Sales");
    let mut live = lookup_live(&names, counts(2, 0, 1), counts(1, 0, 0), 1);
    let mut counted = live.clone();
    counted
        .sources
        .get_mut("federated.lookup")
        .unwrap()
        .fields
        .get_mut("[Product ID (Catalogue)]")
        .unwrap()
        .distinct_count = None;
    let plan = plan_workbook(&model, &counted, &PlanOptions::default()).plan;
    assert_eq!(query(&plan, "A Lookup").table, "Sales");
    for first in [true, false] {
        let relationship = &mut live
            .sources
            .get_mut("federated.lookup")
            .unwrap()
            .relationships[0];
        relationship.first.counts = (!first).then(|| counts(2, 0, 1));
        relationship.second.counts = first.then(|| counts(1, 0, 0));
        let plan = plan_workbook(&model, &live, &PlanOptions::default()).plan;
        refused_member(&plan, "A Lookup", "keyNotCounted");
        query(&plan, "Z Native");
    }
}

#[test]
fn free_name_reserved_for_a_later_worksheet() {
    let plan = plan_lookup(LOOKUP, counts(2, 0, 1), counts(1, 0, 0), 1);
    assert!(sheet(&plan, "A Lookup").worksheet < sheet(&plan, "Z Native").worksheet);
    let lookup = dax(&plan, "A Lookup");
    assert!(lookup.contains("'Sales'[SUM(Units) (2)]"), "{lookup}");
    let later = dax(&plan, "Z Native");
    assert!(later.contains("MEASURE 'Sales'[SUM(Units)]"), "{later}");
}

#[test]
fn newly_planned_earlier_worksheet_names_shared_derived_column() {
    let columns = "
      <column caption='Early total' datatype='real' name='[Early]' role='measure' type='quantitative'>
        <calculation class='tableau' formula='SUM([Units] * [Units]) + AVG([Calc_Cost])' />
      </column>
      <column caption='Late total' datatype='real' name='[Late]' role='measure' type='quantitative'>
        <calculation class='tableau' formula='SUM([Units] * [Units])' />
      </column>";
    let xml = LOOKUP
        .replace("      <extract", &format!("{columns}\n      <extract"))
        .replace(
            "column='[Calc_Cost]' derivation='Avg'",
            "column='[Early]' derivation='User'",
        )
        .replace("[avg:Calc_Cost:qk]", "[usr:Early:qk]")
        .replace(
            "column='[Units]' derivation='Sum'",
            "column='[Late]' derivation='User'",
        )
        .replace("[sum:Units:qk]", "[usr:Late:qk]")
        .replace(
            "<rows>[federated.lookup].[none:Label:nk]</rows>",
            "<rows />",
        );
    let (model, names) = lookup_model(&xml);
    let options = PlanOptions::default();
    let later_only = plan_with(&model, &names, &options, &WITHOUT_RELATIONSHIPS).plan;
    assert!(sheet(&later_only, "A Lookup").query.is_none());
    fn sales(plan: &DataPlan) -> &rfm_ir::plan::ModelTable {
        plan.designs
            .iter()
            .flat_map(|d| d.tables.iter())
            .find(|t| t.name == "Sales")
            .unwrap()
    }
    let prior = sales(&later_only)
        .columns
        .iter()
        .find(|c| {
            c.name.starts_with("Late total")
                && matches!(c.definition, ColumnDefinition::Derived { .. })
        })
        .expect("the later worksheet names the shared derived column when it is alone");
    assert!(dax(&later_only, "Z Native").contains(&format!("'Sales'[{}]", prior.name)));

    let both = plan_workbook(&model, &names, &options).plan;
    let matching: Vec<_> = sales(&both)
        .columns
        .iter()
        .filter(|c| c.definition == prior.definition)
        .collect();
    let [same] = matching.as_slice() else {
        panic!("one shared derived column, got {matching:?}");
    };
    assert!(same.name.starts_with("Early total"), "{same:?}");
    assert_eq!(prior.value_type, same.value_type);
    for ws in ["A Lookup", "Z Native"] {
        assert!(dax(&both, ws).contains(&format!("'Sales'[{}]", same.name)));
    }
}

#[test]
fn relationship_marked_unique_confirmed_plans() {
    let marked = LOOKUP.replace(
        PRODUCT_END,
        "<second-end-point object-id='Supply_2C3D' unique-key='true' />",
    );
    let many = counts(2, 0, 1);
    let one = counts(1, 0, 0);
    let (model, names) = lookup_model(&marked);
    let offline = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    let marked = plan_lookup(&marked, many, one, 1);
    let unmarked = plan_lookup(LOOKUP, many, one, 1);
    for name in ["A Lookup", "Z Native"] {
        assert_eq!(dax(&marked, name), dax(&unmarked, name));
        assert_eq!(dax(&offline, name), dax(&unmarked, name));
    }
    assert_eq!(sql(&marked), sql(&unmarked));
}

#[test]
fn relationship_marked_unique_with_duplicates_refused() {
    let xml = LOOKUP.replace(
        PRODUCT_END,
        "<second-end-point object-id='Supply_2C3D' unique-key='true' />",
    );
    for null_keys in [0, 1] {
        let plan = plan_lookup(&xml, counts(1, 0, 0), counts(1, null_keys, 0), 2);
        for name in ["A Lookup", "Z Native"] {
            let reason = refused_member(&plan, name, "relationshipSettings");
            for measured in ["1 distinct", "2 rows", &format!("{null_keys} nullKeys")] {
                assert!(reason.contains(measured), "{reason}");
            }
        }
    }
    let (model, names) = lookup_model(&xml);
    let mut live = lookup_live(&names, counts(2, 0, 1), counts(1, 0, 0), 1);
    live.sources
        .get_mut("federated.lookup")
        .unwrap()
        .relationships[0]
        .second
        .counts = None;
    let plan = plan_workbook(&model, &live, &PlanOptions::default()).plan;
    for name in ["A Lookup", "Z Native"] {
        refused_member(&plan, name, "keyNotCounted");
    }
}

#[test]
fn relationship_settings_refused() {
    let xml = LOOKUP.replace(
        PRODUCT_END,
        "<second-end-point object-id='Supply_2C3D' made-up='1' />",
    );
    let plan = plan_experiment(&xml, &PlanOptions::default(), &Experiments::default());
    for name in ["A Lookup", "Z Native"] {
        assert!(refused_member(&plan, name, "relationshipSettings").contains("made-up"));
    }
}

#[test]
fn lookup_refuses_two_many_steps_but_keeps_snowflake() {
    // From Regions, both Staff and Sales have repeated keys. The calculation reads the
    // endpoints, unlike the legacy Snowflake, whose measure reads only Sales.
    let xml = TREE.replace("LEN([Manager])", "LEN([Region Name])");
    let (model, mut names) = tree_names_of(&xml);
    let binding = names.sources.get_mut("federated.tree").unwrap();
    for relationship in &mut binding.relationships {
        for end in [&mut relationship.first, &mut relationship.second] {
            let distinct = match end.describe().as_str() {
                "[Zone]" | "[Zone (Staff)]" => 3,
                "[Region]" | "[Region (Regions)]" => 2,
                _ => 4,
            };
            end.counts = Some(counts(distinct, 0, 0));
        }
    }
    let plan = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    refused_member(&plan, "Mixed Calc", "fanOutChain");
    let base = plan_experiment(TREE, &PlanOptions::default(), &Experiments::default());
    assert_eq!(dax(&plan, "Snowflake"), dax(&base, "Snowflake"));
}

#[test]
fn a_grouping_by_a_related_tables_column_is_bounded_by_its_staged_count() {
    // `Snowflake` groups by Region Name, two relationships from the root: its members are the
    // ones staging counted in Regions, and the warning the plan across relationships makes is
    // the worksheet's.
    let experiment = Experiments {
        relationships: true,
        ..Experiments::default()
    };
    let (model, mut names) = tree_names();
    let binding = names.sources.get_mut("federated.tree").unwrap();
    let region = binding.fields.get_mut("[Region Name]").unwrap();
    region.distinct_count = Some(2);
    region.nullable = false;
    let options = PlanOptions {
        grouping: GroupingLimits { warn: 1, refuse: 3 },
        ..PlanOptions::default()
    };
    let plan = plan_with(&model, &names, &options, &experiment).plan;
    let snow = plan
        .worksheets
        .iter()
        .find(|w| w.name == "Snowflake")
        .unwrap();
    assert!(snow.query.is_some(), "{:?}", snow.blockers);
    assert_eq!(snow.query.as_ref().unwrap().group_by[0].table, "Regions");
    let warnings: Vec<&str> = snow.warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("the view groups by Region Name: up to 2 groups"),
        "{warnings:?}"
    );
    assert_eq!(snow.warnings[0].construct, "groupingMembers");
}

#[test]
fn reading_a_relationship_tree_as_inner_joins_drops_the_unmatched_rows_of_each_many_side() {
    // The deviation that gives G1 teeth on R2.2: an inner join keeps only the many side's rows
    // that match a row of the one side, at each edge of the tree. The queries do not change.
    let (model, names) = tree_names();
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;
    let options = PlanOptions {
        deviation: Some(Deviation::RelationshipAsInnerJoin),
        ..PlanOptions::default()
    };
    let joined = plan_with(&model, &names, &options, &Experiments::default()).plan;
    assert_eq!(plan.worksheets, joined.worksheets);
    let tree = |p: &DataPlan| {
        p.designs
            .iter()
            .find(|d| d.datasource == "federated.tree")
            .unwrap()
            .clone()
    };
    let (plain, inner) = (tree(&plan), tree(&joined));
    assert!(plain.tables.iter().all(|t| t.semi_joins.is_empty()));
    let joins = |name: &str| -> Vec<(String, String)> {
        let table = inner.tables.iter().find(|t| t.name == name).unwrap();
        table
            .semi_joins
            .iter()
            .map(|j| (j.column.clone(), j.key.clone()))
            .collect()
    };
    assert_eq!(
        joins("Sales"),
        [
            ("product".to_owned(), "product".to_owned()),
            ("zone".to_owned(), "zone".to_owned())
        ]
    );
    assert_eq!(joins("Staff"), [("region".to_owned(), "region".to_owned())]);
    assert!(joins("Products").is_empty() && joins("Regions").is_empty());
}

/// The composite fixture's worksheet planned with `names` and `options`: Ok, or the reason
/// its `multipleTables` blocker gives.
fn composite_planned(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
) -> Result<DataPlan, String> {
    let plan = plan_with(model, names, options, &Experiments::default()).plan;
    let w = sheet(&plan, "By Label");
    if w.query.is_some() {
        return Ok(plan);
    }
    Err(w
        .blockers
        .iter()
        .find(|b| b.construct == "multipleTables")
        .map_or_else(|| format!("{:?}", w.blockers), |b| b.message.clone()))
}

fn composite_live(names: &NameMap) -> NameMap {
    let mut live = names.clone();
    let binding = live.sources.get_mut("federated.composite").unwrap();
    binding.statistics_command = Some("rayfin-migrate migrate statistics".to_owned());
    live
}

fn computed_keys(plan: &DataPlan, table: &str) -> Vec<(Vec<String>, String)> {
    let design = plan
        .designs
        .iter()
        .find(|d| d.datasource == "federated.composite")
        .unwrap();
    let table = design.tables.iter().find(|t| t.name == table).unwrap();
    table
        .columns
        .iter()
        .filter_map(|c| match &c.definition {
            ColumnDefinition::ComputedKey { parts, table, keys } => {
                assert_eq!(parts.len(), keys.len());
                Some((keys.clone(), table.clone()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn key_collation_is_checked_on_the_many_part_of_a_composite_relationship() {
    let (model, mut names) = composite_names_of(COMPOSITE);
    case_split_keys(
        &mut names,
        "federated.composite",
        0,
        [
            ("[Zone]", Some("LEN_RUS_S2")),
            ("[Zone (Targets)]", Some("binary")),
        ],
    );
    let plan = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    let message = refused_member(&plan, "By Label", "keyCollation");
    assert!(
        message.contains("[Zone]") && message.contains("LEN_RUS_S2"),
        "{message}"
    );
}

#[test]
fn a_relationship_on_several_equalities_relates_on_a_computed_key() {
    // Rule R2.11: a relationship whose condition is an AND of equalities, here a zone and the
    // year of the sale's day against a target's year, is one model relationship on a key column
    // each side computes: the rank of the one side's combination of parts, which the many side
    // looks up with its own parts, computed by the calculation where the condition has one.
    let (model, names) = composite_names_of(COMPOSITE);
    let plan = composite_planned(&model, &names, &PlanOptions::default()).unwrap();
    let by_label = query(&plan, "By Label");
    assert_eq!(by_label.table, "Sales");
    assert_eq!(by_label.group_by[0].table, "Targets");
    let keys = vec!["zone".to_owned(), "year".to_owned()];
    assert_eq!(
        computed_keys(&plan, "Sales"),
        [(keys.clone(), "targets_3c4d".to_owned())]
    );
    assert_eq!(
        computed_keys(&plan, "Targets"),
        [(keys, "targets_3c4d".to_owned())]
    );
    let design = plan
        .designs
        .iter()
        .find(|d| d.datasource == "federated.composite")
        .unwrap();
    assert_eq!(design.relationships.len(), 1);
    assert_eq!(design.relationships[0].from.table, "Sales");
    assert_eq!(design.relationships[0].to.table, "Targets");

    let mut text = sql(&plan);
    assert!(text.contains("dense_rank() OVER"), "{text}");
    let _ = writeln!(text, "-- By Label\n{}", dax(&plan, "By Label"));
    insta::assert_json_snapshot!("model_relationship_composite_plan", plan);
    insta::assert_snapshot!("model_relationship_composite_sql_dax", text);

    // A single equality whose many side is a calculation, against a one side unique alone,
    // plans live as well.
    let single = COMPOSITE.replace("\r\n", "\n").replace(
        "            <expression op='AND'>
              <expression op='='>
                <expression op='[Zone]' />
                <expression op='[Zone (Targets)]' />
              </expression>
              <expression op='='>
                <expression op='DATE(DATETRUNC(&apos;year&apos;, [Day]))' />
                <expression op='[Year]' />
              </expression>
            </expression>",
        "            <expression op='='>
              <expression op='DATE(DATETRUNC(&apos;year&apos;, [Day]))' />
              <expression op='[Year]' />
            </expression>",
    );
    let (model, mut names) = composite_names_of(&single);
    let binding = names.sources.get_mut("federated.composite").unwrap();
    binding.fields.get_mut("[Year]").unwrap().distinct_count = Some(6);
    let plan = composite_planned(&model, &composite_live(&names), &PlanOptions::default());
    let plan = plan.unwrap();
    assert_eq!(
        computed_keys(&plan, "Sales"),
        [(vec!["year".to_owned()], "targets_3c4d".to_owned())]
    );
}

/// Rows for the composite fixture's two tables. Seven targets, listed out of order: six, one
/// per zone and year, and one with no zone. Nine sales: eight on days inside those years, one
/// in a zone and one in a year that no target has, and one with no day. Each amount is a
/// distinct power of two.
const COMPOSITE_ROWS: &str = "
CREATE TABLE sales_1a2b (zone TEXT, day TEXT, amount REAL);
INSERT INTO sales_1a2b VALUES ('East', '2023-02-10', 1), ('East', '2023-11-30', 2),
  ('East', '2024-06-01', 4), ('North', '2024-01-01', 8), ('West', '2023-12-31', 16),
  ('West', '2024-03-15', 32), ('South', '2023-05-05', 64), ('North', '2022-08-08', 128),
  ('East', NULL, 256);
CREATE TABLE targets_3c4d (zone TEXT, year TEXT, label TEXT);
INSERT INTO targets_3c4d VALUES ('West', '2024-01-01', 'W24'), ('East', '2023-01-01', 'E23'),
  ('North', '2024-01-01', 'N24'), (NULL, '2023-01-01', 'X23'), ('East', '2024-01-01', 'E24'),
  ('West', '2023-01-01', 'W23'), ('North', '2023-01-01', 'N23');";

#[test]
fn a_computed_key_relates_each_sale_to_the_target_of_its_zone_and_year() {
    let (model, names) = composite_names_of(COMPOSITE);
    let plan = composite_planned(&model, &names, &PlanOptions::default()).unwrap();
    // Each model table derived on its own from `COMPOSITE_ROWS`: (value, key) per row, by value.
    let pairs = |table: &str, model_table: &str, value: &str, rows: u64| {
        let result = run_derive(
            &sql_table(&plan, table),
            COMPOSITE_ROWS,
            &format!(
                "SELECT json_group_array(json_array({value}, targets_key)) FROM \
                 (SELECT {value}, targets_key FROM {model_table} ORDER BY {value})"
            ),
        );
        assert_eq!(result["table"]["rows"], rows, "{result}");
        serde_json::from_str::<Value>(result["value"].as_str().unwrap()).unwrap()
    };

    // A target's key is the dense rank of its (zone, year) among the targets' distinct pairs
    // with no null part, by zone, then year, whatever order the rows are in: (East, 2023) 1,
    // (East, 2024) 2, (North, 2023) 3, (North, 2024) 4, (West, 2023) 5, (West, 2024) 6.
    // X23 has no zone: its pair is not ranked, and its own lookup matches no pair, since a null
    // zone equals nothing: null. Were its pair ranked, (null, 2023) would sort first (nulls come
    // first in an ascending order, in Spark as in SQLite) and take 1, and each key above would
    // be one more.
    let targets = pairs("Targets", "targets_3c4d_model", "label", 7);
    assert_eq!(
        targets,
        json!([
            ["E23", 1],
            ["E24", 2],
            ["N23", 3],
            ["N24", 4],
            ["W23", 5],
            ["W24", 6],
            ["X23", null]
        ])
    );

    // A sale looks up its zone and the first day of its day's year (the condition's
    // DATE(DATETRUNC('year', [Day]))) among the same pairs:
    //   1 (East, 2023-02-10) and 2 (East, 2023-11-30): (East, 2023-01-01) = 1;
    //   4 (East, 2024-06-01): (East, 2024-01-01) = 2;
    //   8 (North, 2024-01-01): (North, 2024-01-01) = 4;
    //   16 (West, 2023-12-31): (West, 2023-01-01) = 5;
    //   32 (West, 2024-03-15): (West, 2024-01-01) = 6;
    //   64 (South: no target in that zone) and 128 (North, 2022: no target that year): null;
    //   256 (East, no day): the first day of a null day's year is null, which equals no year:
    //   null.
    let sales = pairs("Sales", "sales_1a2b_model", "amount", 9);
    assert_eq!(
        sales,
        json!([
            [1.0, 1],
            [2.0, 1],
            [4.0, 2],
            [8.0, 4],
            [16.0, 5],
            [32.0, 6],
            [64.0, null],
            [128.0, null],
            [256.0, null]
        ])
    );
    // No totals by label: the planner emits no SQL that joins the two tables. The model
    // relates their key columns when the DAX runs, which this test cannot do, so totals summed
    // here would only repeat the keys above.
}

#[test]
fn the_sqlite_stand_in_refuses_a_string_cast_it_does_not_rewrite() {
    // The planner writes only ` AS STRING)`. SQLite would read `as string` as a cast to a
    // number, '2023-01-01' as 2023, with no error, so the stand-in refuses the statement.
    let (model, names) = composite_names_of(COMPOSITE);
    let plan = composite_planned(&model, &names, &PlanOptions::default()).unwrap();
    let mut table = sql_table(&plan, "Targets");
    table.sql = "SELECT CAST(`year` as string) AS `year` FROM `targets_3c4d`".to_owned();
    let result = run_derive(&table, COMPOSITE_ROWS, "SELECT 0");
    let message = result["table"]["error"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(message.contains("AS STRING not written as"), "{result}");
}

#[test]
fn a_computed_key_is_refused_where_its_values_or_uniqueness_are_not_counted() {
    let (model, names) = composite_names_of(COMPOSITE);
    let options = PlanOptions::default();
    let refused = |model: &SemanticModel, names: &NameMap, options: &PlanOptions| {
        composite_planned(model, names, options)
            .map(|_| ())
            .unwrap_err()
    };

    // Three zones and two years cannot make one combination for each of seven rows.
    let mut more = names.clone();
    let binding = more.sources.get_mut("federated.composite").unwrap();
    let targets = binding
        .tables
        .iter_mut()
        .find(|t| t.relation == "Targets_3C4D");
    targets.unwrap().row_count = Some(7);
    let reason = refused(&model, &more, &options);
    assert!(
        reason.contains("is not unique (at most 6 distinct values on 7 rows)"),
        "{reason}"
    );

    // Live, uniqueness of a combination is not counted: refused unless one part is unique.
    let live = composite_live(&names);
    let reason = refused(&model, &live, &options);
    assert!(
        reason.contains("[Zone (Targets)], [Year] of `Targets` is unique is not known"),
        "{reason}"
    );
    let mut unique = live.clone();
    let binding = unique.sources.get_mut("federated.composite").unwrap();
    binding.fields.get_mut("[Label]").unwrap().distinct_count = Some(6);
    binding.fields.get_mut("[Year]").unwrap().distinct_count = Some(6);
    assert!(composite_planned(&model, &unique, &options).is_ok());

    // A null in a part of the one side's key (R2.5).
    let mut null = names.clone();
    let binding = null.sources.get_mut("federated.composite").unwrap();
    binding.fields.get_mut("[Year]").unwrap().null_count = Some(1);
    let reason = refused(&model, &null, &options);
    assert!(
        reason.contains("[Year] of `Targets` holds 1 nulls"),
        "{reason}"
    );

    // The calculations a condition may hold, and where.
    let computed_one = "<expression op='DATE([Year])' />";
    for (from, to, why) in [
        (
            "<expression op='[Zone]' />",
            "<expression op='UPPER([Zone])' />",
            "the text key UPPER([Zone]) is computed by a calculation",
        ),
        (
            "<expression op='[Year]' />",
            computed_one,
            "the key [Zone (Targets)], DATE([Year]) of `Targets` is computed by a calculation: \
             rule R2.11 relates a computed key only on the many side's end, and the worksheet \
             reaches `Targets` as the one side",
        ),
        (
            "DATE(DATETRUNC(&apos;year&apos;, [Day]))",
            "YEAR([Day])",
            "the key YEAR([Day]) and [Year] have different types",
        ),
    ] {
        let xml = COMPOSITE.replace(from, to);
        assert_ne!(xml, COMPOSITE);
        let (model, names) = composite_names_of(&xml);
        let reason = refused(&model, &names, &options);
        assert!(reason.contains(why), "{reason}");
        if to == computed_one {
            assert!(!reason.contains("statistics do not count"), "{reason}");
        }
    }

    // The inner join's semi join relates on one column.
    let inner = PlanOptions {
        deviation: Some(Deviation::RelationshipAsInnerJoin),
        ..PlanOptions::default()
    };
    let reason = refused(&model, &names, &inner);
    assert!(reason.contains("is not one field at each end"), "{reason}");
}

/// `names` with the relationship statistics of the composite fixture's relationship: the one
/// side's combinations `distinct`, and every many-side key matched.
fn with_key_counts(names: &NameMap, distinct: u64) -> NameMap {
    let mut names = names.clone();
    let relationship = &names.sources["federated.composite"].relationships[0];
    let counts = |relation: &str| KeyCounts {
        distinct: if relation == "Targets_3C4D" {
            distinct
        } else {
            6
        },
        null_keys: 0,
        unmatched: 0,
    };
    let (first, second) = (
        counts(&relationship.first.relation),
        counts(&relationship.second.relation),
    );
    names.set_key_counts("federated.composite", 0, first, second);
    names
}

#[test]
fn a_computed_keys_uniqueness_is_read_from_the_relationship_statistics() {
    // P2: the statistics count the one side's combinations themselves, so a key no part of
    // which is unique alone plans live when its combinations are, and is refused, with the
    // numbers, when they are not.
    let (model, names) = composite_names_of(COMPOSITE);
    let options = PlanOptions::default();
    let live = composite_live(&names);
    assert!(composite_planned(&model, &with_key_counts(&live, 6), &options).is_ok());
    let reason = composite_planned(&model, &with_key_counts(&live, 5), &options)
        .map(|_| ())
        .unwrap_err();
    assert!(
        reason.contains(
            "[Zone (Targets)], [Year] of `Targets` is not unique (5 distinct combinations on 6 \
             rows with no null part)"
        ),
        "{reason}"
    );
    // Offline as well: the count decides where the parts' own counts could not.
    let reason = composite_planned(&model, &with_key_counts(&names, 5), &options)
        .map(|_| ())
        .unwrap_err();
    assert!(reason.contains("5 distinct combinations"), "{reason}");

    // What the statistics program counts: each end's parts as the derive step computes them.
    let ends = relationship_key_values(&model, &names);
    assert_eq!(ends.len(), 1, "{ends:?}");
    let (one, many) = if ends[0].first.delta_table == "targets_3c4d" {
        (&ends[0].first, &ends[0].second)
    } else {
        (&ends[0].second, &ends[0].first)
    };
    assert_eq!(
        (ends[0].datasource.as_str(), ends[0].index),
        ("federated.composite", 0)
    );
    assert_eq!(one.parts, ["`zone`", "`year`"]);
    assert_eq!(many.parts.len(), 2);
    assert!(many.parts[1].contains("`day`"), "{many:?}");
    // A relationship whose ends' types differ is related by no rule, and not counted.
    let xml = COMPOSITE.replace("DATE(DATETRUNC(&apos;year&apos;, [Day]))", "YEAR([Day])");
    let (model, names) = composite_names_of(&xml);
    assert!(relationship_key_values(&model, &names).is_empty());
}

#[test]
fn comparing_a_computed_keys_first_field_uncomputed_changes_only_the_many_sides_key() {
    // The deviation that gives G1 teeth on R2.11: the many side compares the day itself with
    // the target's year, so only sales on the first day of a year relate.
    let (model, names) = composite_names_of(COMPOSITE);
    let plan = composite_planned(&model, &names, &PlanOptions::default()).unwrap();
    let options = PlanOptions {
        deviation: Some(Deviation::ComputedKeyRawField),
        ..PlanOptions::default()
    };
    let raw = composite_planned(&model, &names, &options).unwrap();
    assert_eq!(plan.worksheets, raw.worksheets);
    let parts = |p: &DataPlan, table: &str| {
        let design = p
            .designs
            .iter()
            .find(|d| d.datasource == "federated.composite")
            .unwrap();
        let table = design.tables.iter().find(|t| t.name == table).unwrap();
        table
            .columns
            .iter()
            .find_map(|c| match &c.definition {
                ColumnDefinition::ComputedKey { parts, .. } => Some(parts.clone()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(parts(&plan, "Targets"), parts(&raw, "Targets"));
    let (plain, uncomputed) = (parts(&plan, "Sales"), parts(&raw, "Sales"));
    assert_eq!(plain[0], uncomputed[0]);
    assert_ne!(plain[1], uncomputed[1]);
    assert!(
        matches!(uncomputed[1].node, rfm_ir::plan::ExprNode::Source { .. }),
        "{:?}",
        uncomputed[1]
    );
}

#[test]
fn a_blocked_worksheets_hand_off_names_every_equality_of_a_composite_relationship() {
    // A text part computed by a calculation is refused (R2.11), so the worksheet is handed off:
    // the finishing agent is given every equality, the calculation as written, and the staged
    // columns each part reads as hidden columns of the model.
    let xml = COMPOSITE.replace(
        "<expression op='[Zone]' />",
        "<expression op='UPPER([Zone])' />",
    );
    let (model, names) = composite_names_of(&xml);
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;
    let w = sheet(&plan, "By Label");
    assert!(w.query.is_none());
    let finishing = w.finishing.as_ref().unwrap();
    assert!(finishing.complete);
    let [join] = finishing.joins.as_slice() else {
        panic!("{:?}", finishing.joins);
    };
    assert!(!join.in_model);
    let [further] = join.further.as_slice() else {
        panic!("{join:?}");
    };
    let ends = [&join.first, &join.second, &further.first, &further.second];
    let captions: Vec<_> = ends.iter().map(|k| k.caption.as_str()).collect();
    assert_eq!(
        captions,
        [
            "UPPER([Zone])",
            "Zone (Targets)",
            "DATE(DATETRUNC('year', [Day]))",
            "Year"
        ]
    );
    for formula in [&join.first, &further.first] {
        assert!(
            formula.field.is_none() && formula.column.is_none(),
            "{formula:?}"
        );
    }
    for key in [&join.second, &further.second] {
        assert_eq!(key.column.as_ref().unwrap().table, "Targets", "{key:?}");
    }
    let design = plan
        .designs
        .iter()
        .find(|d| d.datasource == "federated.composite")
        .unwrap();
    assert!(design.relationships.is_empty());
    let mut hidden: Vec<_> = design
        .tables
        .iter()
        .flat_map(|t| {
            t.columns
                .iter()
                .filter(|c| c.finishing)
                .map(|c| format!("{}.{}", t.name, c.name))
        })
        .collect();
    hidden.sort();
    assert!(
        ["Sales.Day", "Sales.Zone", "Targets.Year", "Targets.Zone"]
            .iter()
            .all(|c| hidden.iter().any(|h| h.starts_with(c))),
        "{hidden:?}"
    );
}

/// The composite relationship fixture's worksheet, planned without rule R2 so that it is blocked
/// whatever its relationship's keys, on names that `edit` changes: with its hand-off, and as
/// planned without finishing columns.
fn composite_hand_off(
    edit: impl FnOnce(&mut rfm_plan::names::SourceBinding),
) -> (WorksheetPlan, WorksheetPlan) {
    let (model, mut names) = composite_names_of(COMPOSITE);
    edit(names.sources.get_mut("federated.composite").unwrap());
    let planned = |finishing| {
        let options = PlanOptions {
            finishing,
            ..PlanOptions::default()
        };
        let plan = plan_with(&model, &names, &options, &WITHOUT_RELATIONSHIPS).plan;
        sheet(&plan, "By Label").clone()
    };
    (
        planned(rfm_plan::FinishingColumns::Blocked),
        planned(rfm_plan::FinishingColumns::None),
    )
}

/// The worksheet is blocked as without finishing columns, its hand-off states no join, and
/// after the planner's blockers comes one more, `construct`, naming the relationship's tables.
fn assert_no_join_and_refused_last(
    with: &WorksheetPlan,
    without: &WorksheetPlan,
    construct: &str,
) -> String {
    assert!(with.query.is_none() && without.query.is_none());
    let finishing = with.finishing.as_ref().unwrap();
    assert!(finishing.joins.is_empty(), "{:?}", finishing.joins);
    let (last, planner) = with.blockers.split_last().unwrap();
    assert_eq!(planner, without.blockers.as_slice());
    assert_eq!(last.construct, construct, "{:?}", with.blockers);
    assert!(
        last.message.contains("`Sales` and `Targets`"),
        "{}",
        last.message
    );
    last.message.clone()
}

#[test]
fn a_hand_off_states_no_join_for_a_relationship_whose_ends_have_different_part_counts() {
    // As read: two parts at each end, one join of two equalities, nothing added.
    let (with, without) = composite_hand_off(|_| {});
    let [join] = with.finishing.as_ref().unwrap().joins.as_slice() else {
        panic!("{:?}", with.finishing);
    };
    assert_eq!(join.further.len(), 1);
    assert_eq!(with.blockers, without.blockers);
    // One end a part short: no join pairs the first parts alone.
    let (with, without) = composite_hand_off(|b| {
        b.relationships[0].second.parts.pop();
    });
    let message = assert_no_join_and_refused_last(&with, &without, "multipleTables:keyPartCounts");
    assert!(message.contains("have 2 and 1 key parts"), "{message}");
}

#[test]
fn a_hand_off_states_no_join_for_a_relationship_without_key_parts() {
    let (with, without) = composite_hand_off(|b| {
        let r = &mut b.relationships[0];
        r.first.parts.clear();
        r.second.parts.clear();
    });
    let message = assert_no_join_and_refused_last(&with, &without, "multipleTables:keyPartCounts");
    assert!(message.contains("has no key parts"), "{message}");
}

#[test]
fn a_hand_off_states_no_join_for_a_relationship_with_a_key_field_the_model_lacks() {
    // Targets' end keys on a staged field under a name no field of the model has.
    let (with, without) = composite_hand_off(|b| {
        let column = b.fields.remove("[Zone (Targets)]").unwrap();
        b.fields.insert("[Zone (Gone)]".to_owned(), column);
        let rfm_plan::names::KeyPart::Field { field, .. } = &mut b.relationships[0].second.parts[0]
        else {
            panic!("Targets' first key part is not a field");
        };
        *field = "[Zone (Gone)]".to_owned();
    });
    let message =
        assert_no_join_and_refused_last(&with, &without, "multipleTables:keyFieldUnknown");
    assert!(message.contains("`[Zone (Gone)]`"), "{message}");
}

/// A worksheet of the relationship tree with `rows` on rows and the count of `table`'s rows
/// (Tableau's `[__tableau_internal_object_id__].[<object id>]` field) on columns.
fn counting_worksheet(name: &str, rows: &str, table: &str) -> String {
    format!(
        "    <worksheet name='{name}'>
      <table>
        <view>
          <datasources>
            <datasource caption='Tree' name='federated.tree' />
          </datasources>
          <datasource-dependencies datasource='federated.tree'>
            <column datatype='string' name='[{rows}]' role='dimension' type='nominal' />
            <column caption='{table}' datatype='table' name='[__tableau_internal_object_id__].[{table}]' role='measure' type='quantitative' />
            <column-instance column='[{rows}]' derivation='None' name='[none:{rows}:nk]' pivot='key' type='nominal' />
            <column-instance column='[__tableau_internal_object_id__].[{table}]' derivation='Count' name='[__tableau_internal_object_id__].[cnt:{table}:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>[federated.tree].[none:{rows}:nk]</rows>
        <cols>[federated.tree].[__tableau_internal_object_id__].[cnt:{table}:qk]</cols>
      </table>
    </worksheet>
"
    )
}

#[test]
fn a_count_of_a_tables_rows_is_planned_on_that_table() {
    // Rule R2.10: Tableau's count of a logical table's rows counts that table's rows, whatever
    // tables the worksheet's dimensions are in. Planned on the table of its dimensions, a count
    // of Sales by region name would count the two rows of Regions, and a count of Staff by
    // category the four rows of Products. Counted on the root, it is R2; counted on any other
    // table, it is refused (with Staff as the root, Sales would be a one side).
    let mut columns = String::new();
    for table in ["Sales_0A1B", "Staff_2C3D", "Products_6A7B"] {
        let caption = table.split('_').next().unwrap();
        let _ = writeln!(
            columns,
            "      <column caption='{caption}' datatype='table' \
             name='[__tableau_internal_object_id__].[{table}]' role='measure' type='quantitative' />"
        );
    }
    let xml = TREE
        .replace("\r\n", "\n")
        .replace(
            "      <extract count='-1'",
            &format!("{columns}      <extract count='-1'"),
        )
        .replace(
            "  </worksheets>",
            &format!(
                "{}{}{}  </worksheets>",
                counting_worksheet("Sales By Region", "Region Name", "Sales_0A1B"),
                counting_worksheet("Staff By Category", "Category", "Staff_2C3D"),
                counting_worksheet("Products Alone", "Category", "Products_6A7B"),
            ),
        )
        .replace(
            "        </zone>\n      </zones>",
            "          <zone h='1' id='6' name='Sales By Region' w='1' x='0' y='0' />\n          \
             <zone h='1' id='7' name='Staff By Category' w='1' x='0' y='0' />\n          \
             <zone h='1' id='8' name='Products Alone' w='1' x='0' y='0' />\n        \
             </zone>\n      </zones>",
        );
    let (model, names) = tree_names_of(&xml);
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;

    let sales = query(&plan, "Sales By Region");
    assert_eq!(sales.table, "Sales");
    assert_eq!(sales.group_by[0].table, "Regions");
    let text = dax(&plan, "Sales By Region");
    assert!(text.contains("'Sales'"), "{text}");

    let staff = sheet(&plan, "Staff By Category");
    assert!(staff.query.is_none());
    assert!(
        staff
            .blockers
            .iter()
            .any(|b| b.construct == "multipleTables"
                && b.message.contains("[Zone] of `Sales` is not unique")),
        "{:?}",
        staff.blockers
    );

    // A count of the table its dimensions are in reads that table alone, as before.
    assert_eq!(query(&plan, "Products Alone").table, "Products");

    // Without R2, a count of another table's rows blocks: it is never counted on the table of
    // the dimensions.
    let off = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &WITHOUT_RELATIONSHIPS,
    )
    .plan;
    for name in ["Sales By Region", "Staff By Category"] {
        let w = sheet(&off, name);
        assert!(w.query.is_none(), "{name}");
        assert!(
            w.blockers.iter().any(|b| b.construct == "multipleTables"),
            "{name}"
        );
    }
}

#[test]
fn a_derived_column_moved_to_a_related_table_planned_before_keeps_the_name_decided_for_it() {
    // A worksheet planned across relationships names a derived column of a related table while
    // planning on the root, then moves it to that table's design. When an earlier worksheet
    // planned on that table alone, its design was named for that worksheet, and the moved
    // definition was never decided there: the moved column keeps the name decided for it.
    let worksheet = |name: &str, deps: &str, rows: &str, cols: &str| {
        format!(
            "    <worksheet name='{name}'>\n      <table>\n        <view>\n          \
             <datasources>\n            <datasource caption='Tree' name='federated.tree' />\n          \
             </datasources>\n          <datasource-dependencies datasource='federated.tree'>\n\
             {deps}          </datasource-dependencies>\n          <aggregation value='true' />\n        \
             </view>\n        <style />\n        <panes>\n          <pane>\n            <view>\n              \
             <breakdown value='auto' />\n            </view>\n            <mark class='Bar' />\n          \
             </pane>\n        </panes>\n        <rows>[federated.tree].[{rows}]</rows>\n        \
             <cols>[federated.tree].[{cols}]</cols>\n      </table>\n    </worksheet>\n"
        )
    };
    let initial = "<column caption='Manager Initial' datatype='string' name='[Calc_Initial]' \
                   role='dimension' type='nominal'>\n              <calculation class='tableau' \
                   formula='LEFT([Manager], 1)' />\n            </column>\n";
    let alone = worksheet(
        "Staff Alone",
        "            <column datatype='string' name='[Manager]' role='dimension' type='nominal' />\n            \
         <column datatype='string' name='[Region]' role='dimension' type='nominal' />\n            \
         <column-instance column='[Manager]' derivation='None' name='[none:Manager:nk]' pivot='key' type='nominal' />\n            \
         <column-instance column='[Region]' derivation='CountD' name='[ctd:Region:qk]' pivot='key' type='quantitative' />\n",
        "none:Manager:nk",
        "ctd:Region:qk",
    );
    let across = worksheet(
        "Staff Initial Across",
        &format!(
            "            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />\n            \
             {initial}            \
             <column-instance column='[Calc_Initial]' derivation='None' name='[none:Calc_Initial:nk]' pivot='key' type='nominal' />\n            \
             <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />\n"
        ),
        "none:Calc_Initial:nk",
        "sum:Amount:qk",
    );
    let xml = TREE
        .replace("\r\n", "\n")
        .replace(
            "      <extract count='-1'",
            &format!("      {initial}      <extract count='-1'"),
        )
        .replace(
            "  </worksheets>",
            &format!("{alone}{across}  </worksheets>"),
        )
        .replace(
            "        </zone>\n      </zones>",
            "          <zone h='1' id='6' name='Staff Alone' w='1' x='0' y='0' />\n          \
             <zone h='1' id='7' name='Staff Initial Across' w='1' x='0' y='0' />\n        \
             </zone>\n      </zones>",
        );
    let (model, names) = tree_names_of(&xml);
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;

    assert_eq!(query(&plan, "Staff Alone").table, "Staff");
    let across = query(&plan, "Staff Initial Across");
    assert_eq!(across.table, "Sales");
    assert_eq!(
        across.group_by,
        [ColumnRef {
            table: "Staff".to_owned(),
            column: "Manager Initial".to_owned()
        }]
    );
    let tree = plan
        .designs
        .iter()
        .find(|d| d.datasource == "federated.tree")
        .unwrap();
    let staff = tree.tables.iter().find(|t| t.name == "Staff").unwrap();
    let initials: Vec<&str> = staff
        .columns
        .iter()
        .filter(|c| matches!(c.definition, ColumnDefinition::Derived { .. }))
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(initials, ["Manager Initial"]);
}

#[test]
fn a_percent_of_total_of_a_count_of_a_tables_rows_is_planned_on_that_table() {
    // Rule R2.10 holds for the total a quick table calculation divides by: it counts the same
    // rows with the addressing removed. Rule M3's block on a COUNT of a value that reads no field
    // took the total's count of the constant 1 for one (one census workbook's worksheet, a
    // percent of total of the count of its table's rows, passes G1 when planned).
    let columns = "      <column caption='Sales' datatype='table' \
                   name='[__tableau_internal_object_id__].[Sales_0A1B]' role='measure' \
                   type='quantitative' />\n";
    let share = counting_worksheet("Sales Share By Zone", "Zone", "Sales_0A1B")
        .replace(
            "derivation='Count' name='[__tableau_internal_object_id__].[cnt:Sales_0A1B:qk]' \
             pivot='key' type='quantitative' />",
            "derivation='Count' name='[pcto:cnt:Sales_0A1B:qk:2]' pivot='key' \
             type='quantitative'><table-calc ordering-type='Columns' type='PctTotal' />\
             </column-instance>",
        )
        .replace(
            "[federated.tree].[__tableau_internal_object_id__].[cnt:Sales_0A1B:qk]",
            "[federated.tree].[pcto:cnt:Sales_0A1B:qk:2]",
        );
    assert!(
        share.contains("pcto:cnt:Sales_0A1B:qk:2]' pivot"),
        "{share}"
    );
    let xml = TREE
        .replace("\r\n", "\n")
        .replace(
            "      <extract count='-1'",
            &format!("{columns}      <extract count='-1'"),
        )
        .replace("  </worksheets>", &format!("{share}  </worksheets>"))
        .replace(
            "        </zone>\n      </zones>",
            "          <zone h='1' id='6' name='Sales Share By Zone' w='1' x='0' y='0' />\n        \
             </zone>\n      </zones>",
        );
    let (model, names) = tree_names_of(&xml);
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;
    let w = sheet(&plan, "Sales Share By Zone");
    assert!(w.query.is_some(), "{:?}", w.blockers);
    assert_eq!(query(&plan, "Sales Share By Zone").table, "Sales");
    let text = dax(&plan, "Sales Share By Zone");
    assert!(
        text.contains("DIVIDE(") && text.contains("REMOVEFILTERS("),
        "{text}"
    );
}

#[test]
fn a_sort_measure_in_several_logical_tables_is_not_asked_for() {
    // Rule S1: in a data source of several logical tables, Tableau's summary data lists only the
    // measures shown, not the one the view is sorted by. The plan leaves it out of the columns G1
    // compares and does not block; with the rule off, the guard still blocks it.
    let tree = TREE.replace("\r\n", "\n");
    let (head, tail) = tree.split_once("<worksheet name='Snowflake'>").unwrap();
    let tail = tail
        .replacen(
            "</datasource-dependencies>",
            "  <column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:qk]' pivot='key' type='quantitative' />\n          </datasource-dependencies>",
            1,
        )
        .replacen(
            "<aggregation value='true' />",
            "<shelf-sorts>\n            <shelf-sort-v2 dimension-to-sort='[federated.tree].[none:Region Name:nk]' direction='DESC' is-on-innermost-dimension='true' measure-to-sort-by='[federated.tree].[avg:Amount:qk]' shelf='rows' />\n          </shelf-sorts>\n          <aggregation value='true' />",
            1,
        );
    let sorted = format!("{head}<worksheet name='Snowflake'>{tail}");
    let (model, names) = tree_names_of(&sorted);
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;
    let snowflake = sheet(&plan, "Snowflake");
    assert!(snowflake.blockers.is_empty(), "{:?}", snowflake.blockers);
    let (plain_model, plain_names) = tree_names();
    let plain = plan_with(
        &plain_model,
        &plain_names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;
    // The header's order needs the average per member, which the query returns as a value of
    // its own that G1 does not compare (an order value, with no oracle field); the columns
    // Tableau lists are the plain worksheet's.
    let listed = |plan: &DataPlan| -> Vec<String> {
        query(plan, "Snowflake")
            .result
            .iter()
            .filter(|c| !c.oracle_field.is_empty())
            .map(|c| c.name.clone())
            .collect()
    };
    assert_eq!(listed(&plan), listed(&plain));
    let order = &query(&plan, "Snowflake").order_values;
    assert_eq!(order.len(), 1);
    assert!(order[0].using.as_str().ends_with("/avg:Amount:qk"));
    assert!(dax(&plan, "Snowflake").contains("\"AVG(Amount) (order)\", [@m2]"));
    assert!(query(&plain, "Snowflake").order_values.is_empty());

    let off = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments {
            sort_measures: false,
            ..Experiments::default()
        },
    )
    .plan;
    // The tables the worksheet reads are named beside the blocker, as for any blocked worksheet.
    assert_eq!(
        sheet(&off, "Snowflake")
            .blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect::<Vec<_>>(),
        ["multipleTables", "lostField:sortMeasure"]
    );
}

/// A worksheet of the relationship tree showing `derivation` of the calculation `formula` (a
/// calculation of its own, named after the worksheet) and the sum of `Amount`, with `rows` (a
/// dimension) on rows when given.
fn constant_worksheet(name: &str, formula: &str, derivation: &str, rows: Option<&str>) -> String {
    let prefix = derivation.to_lowercase().replace("countd", "ctd");
    let calc = format!("Calc_{}", name.replace(' ', "_"));
    let (dimension, instance, shelf) = rows.map_or_else(Default::default, |rows| {
        (
            format!("<column datatype='string' name='[{rows}]' role='dimension' type='nominal' />"),
            format!(
                "<column-instance column='[{rows}]' derivation='None' name='[none:{rows}:nk]' \
                 pivot='key' type='nominal' />"
            ),
            format!("[federated.tree].[none:{rows}:nk]"),
        )
    });
    format!(
        "    <worksheet name='{name}'>
      <table>
        <view>
          <datasources>
            <datasource caption='Tree' name='federated.tree' />
          </datasources>
          <datasource-dependencies datasource='federated.tree'>
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            {dimension}
            <column caption='Target' datatype='integer' name='[{calc}]' role='measure' type='quantitative'>
              <calculation class='tableau' formula='{formula}' />
            </column>
            {instance}
            <column-instance column='[{calc}]' derivation='{derivation}' name='[{prefix}:{calc}:qk]' pivot='key' type='quantitative' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Automatic' />
            <encodings>
              <text column='[federated.tree].[{prefix}:{calc}:qk]' />
              <text column='[federated.tree].[sum:Amount:qk]' />
            </encodings>
          </pane>
        </panes>
        <rows>{shelf}</rows>
        <cols />
      </table>
    </worksheet>
"
    )
}

#[test]
fn an_aggregate_of_a_value_that_reads_no_field_is_taken_once_per_mark_in_several_logical_tables() {
    // Rule M3: in a data source of several logical tables, a calculation that reads no field
    // belongs to no table, and Tableau takes its aggregate once per mark: SUM(40) shows 40.
    // Planned on the table the other fields read, the query summed a derived literal column
    // over that table's rows (400 on the ten rows of Sales); it now folds to the literal, as
    // rule M1 folds MIN, MAX, ATTR, AVG and MEDIAN. A parameter's value reads no field either,
    // and its SUM folds to the value, a slot of the query module (a public workbook shows
    // SUM(parameter + 1) once per mark). COUNTD and a FIXED value's SUM block by name.
    let mut sheets = String::new();
    let mut zones = String::new();
    for (id, (name, formula, derivation, rows)) in (6..).zip([
        ("Sum Of A Literal", "40", "Sum", None),
        (
            "Sum Of A Literal By Region",
            "40",
            "Sum",
            Some("Region Name"),
        ),
        ("Count Distinct Of A Literal", "40", "CountD", None),
        ("Sum Of A Fixed Literal", "{FIXED : SUM(40)}", "Sum", None),
        (
            "Sum Of A Parameter",
            "[Parameters].[Parameter 1]",
            "Sum",
            None,
        ),
        ("Min Of A Literal", "40", "Min", None),
    ]) {
        sheets.push_str(&constant_worksheet(name, formula, derivation, rows));
        let _ = writeln!(
            zones,
            "          <zone h='1' id='{id}' name='{name}' w='1' x='0' y='0' />"
        );
    }
    let xml = TREE
        .replace("\r\n", "\n")
        .replace(
            "    </datasource>\n  </datasources>",
            "    </datasource>
    <datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>
      <column caption='Goal' datatype='integer' name='[Parameter 1]' param-domain-type='list' role='measure' type='quantitative' value='40'>
        <calculation class='tableau' formula='40' />
        <members>
          <member value='40' />
          <member value='50' />
        </members>
      </column>
    </datasource>
  </datasources>",
        )
        .replace("  </worksheets>", &format!("{sheets}  </worksheets>"))
        .replace(
            "        </zone>\n      </zones>",
            &format!("{zones}        </zone>\n      </zones>"),
        );
    let (model, names) = tree_names_of(&xml);
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;

    for name in ["Count Distinct Of A Literal", "Sum Of A Fixed Literal"] {
        let w = sheet(&plan, name);
        assert!(
            w.query.is_none(),
            "{name}: {}",
            if w.query.is_some() {
                dax(&plan, name)
            } else {
                String::new()
            }
        );
        assert!(
            w.blockers
                .iter()
                .any(|b| b.construct == "constantAggregate"),
            "{name}: {:?}",
            w.blockers
        );
    }
    for name in [
        "Sum Of A Literal",
        "Sum Of A Literal By Region",
        "Sum Of A Parameter",
        "Min Of A Literal",
    ] {
        assert_eq!(query(&plan, name).table, "Sales", "{name}");
        let text = dax(&plan, name);
        assert!(
            text.contains("40") && !text.contains("'Sales'[Target"),
            "{name}: {text}"
        );
    }

    let module = sheet(&plan, "Sum Of A Parameter").module.as_ref().unwrap();
    let rfm_ir::plan::QueryVariant::Served { template, .. } = &module.variants[0] else {
        panic!("{module:?}");
    };
    assert!(
        format!("{template:?}").contains("Parameter 1"),
        "the parameter is a slot: {template:?}"
    );

    // The deliberate violation sums the literal over the rows again, for the value gate.
    let options = PlanOptions {
        deviation: Some(Deviation::ConstantSumOverRows),
        ..PlanOptions::default()
    };
    let violated = plan_with(&model, &names, &options, &Experiments::default()).plan;
    let text = dax(&violated, "Sum Of A Literal");
    assert!(text.contains("SUM('Sales'[40 (constant)]"), "{text}");
}

#[test]
fn an_aggregate_of_a_value_read_only_through_fixed_values_is_taken_once_per_combination() {
    // A public workbook sums a ratio of two FIXED values, `{FIXED [d] : SUM(x)} / {FIXED :
    // SUM(x)}`, on a view of `[d]`: Tableau shows the ratio; a query that summed the
    // ratio's derived column over every row of the mark showed a much larger result. Such a value is at the
    // grain of its FIXED values, not of the rows: Tableau aggregates it once per combination of
    // the FIXED dimensions in the mark (rule L9). Where the view groups by every dimension the
    // mark holds one combination and the value is its column's one value (`MIN`); otherwise
    // the query iterates the distinct combinations of the dimensions it does not group by.
    let lod = include_str!("fixtures/lod_variants.twb").replace(
        "formula='{FIXED [Area] : SUM([Amount])}'",
        "formula='{FIXED [Area] : SUM([Amount])} / {FIXED : SUM([Amount])}'",
    );
    let lod = lod.replace(
        "formula='{FIXED [Client] : SUM([Amount])}'",
        "formula='[Amount] / {FIXED [Client] : SUM([Amount])}'",
    );
    let plan = plan_xml(&lod, &PlanOptions::default());
    let measure = |plan: &DataPlan, name: &str| {
        let text = dax(plan, name);
        let line = text.lines().nth(2).unwrap_or_default().trim().to_owned();
        assert!(
            !sheet(plan, name)
                .blockers
                .iter()
                .any(|b| b.construct == "fixedGrainAggregate"),
            "{name}"
        );
        line
    };
    for name in ["Equal Grain", "Coarser Grain"] {
        assert_eq!(measure(&plan, name), "MIN('Shop'[Fixed Area])", "{name}");
    }
    let iterated = "SUMX(SUMMARIZE('Shop', 'Shop'[Area], 'Shop'[Fixed Area]), 'Shop'[Fixed Area])";
    for name in ["Fixed Without Filter", "Fixed Filter On Fixed Dimension"] {
        assert_eq!(measure(&plan, name), iterated, "{name}");
    }
    // A value that also reads a field outside every FIXED value is row-level, as before.
    assert!(measure(&plan, "Finer Grain").starts_with("AVERAGE("));

    // The deliberate violation sums the derived column over every row of the mark.
    let options = PlanOptions {
        deviation: Some(Deviation::FixedGrainOverRows),
        ..PlanOptions::default()
    };
    let violated = plan_xml(&lod, &options);
    for name in ["Equal Grain", "Fixed Without Filter"] {
        assert_eq!(
            measure(&violated, name),
            "SUM('Shop'[Fixed Area])",
            "{name}"
        );
    }
    // The second takes the value once per mark where the view does not group by Area.
    let options = PlanOptions {
        deviation: Some(Deviation::FixedGrainOncePerMark),
        ..PlanOptions::default()
    };
    let violated = plan_xml(&lod, &options);
    assert_eq!(
        measure(&violated, "Fixed Without Filter"),
        "MIN('Shop'[Fixed Area])"
    );

    // MEDIAN of such a value has no proven form over the combinations; it still blocks.
    let median = lod
        .replace(
            "derivation='Sum' name='[sum:Calc_FixRegion:qk]'",
            "derivation='Median' name='[med:Calc_FixRegion:qk]'",
        )
        .replace("[sum:Calc_FixRegion:qk]", "[med:Calc_FixRegion:qk]");
    let plan = plan_xml(&median, &PlanOptions::default());
    let w = sheet(&plan, "Fixed Without Filter");
    assert!(
        w.query.is_none()
            && w.blockers
                .iter()
                .any(|b| b.construct == "fixedGrainAggregate" && b.message.starts_with("MEDIAN ")),
        "{:?}",
        w.blockers
    );

    // AVG weighs each combination of the FIXED dimensions by its rows: the same answer when the
    // view groups by every dimension (Area, alone or with Channel: one combination per mark),
    // so those keep the row-level text (rule L8); a view of Channel only takes the average over
    // the combinations (rule L9).
    let avg = lod
        .replace(
            "derivation='Sum' name='[sum:Calc_FixRegion:qk]'",
            "derivation='Avg' name='[avg:Calc_FixRegion:qk]'",
        )
        .replace("[sum:Calc_FixRegion:qk]", "[avg:Calc_FixRegion:qk]");
    let plan = plan_xml(&avg, &PlanOptions::default());
    let row_level = "AVERAGE('Shop'[Fixed Area])";
    let over_combinations =
        "AVERAGEX(SUMMARIZE('Shop', 'Shop'[Area], 'Shop'[Fixed Area]), 'Shop'[Fixed Area])";
    assert_eq!(measure(&plan, "Equal Grain"), row_level);
    assert_eq!(query(&plan, "Equal Grain").measures.len(), 1);
    assert_eq!(measure(&plan, "Coarser Grain"), row_level);
    assert_eq!(measure(&plan, "Fixed Without Filter"), over_combinations);

    // A view that holds every FIXED dimension to one member in every state a viewer can set
    // also has one combination per mark (rule L8): a member filter of one value with no
    // control, or one whose every control is a single-value list without "(All)". A control
    // of several values, or one offering "(All)", does not hold it, and the average is taken
    // over the combinations.
    let held = "Fixed Filter On Fixed Dimension";
    assert_eq!(measure(&plan, held), row_level);
    let card = |attributes: &str| {
        avg.replace(
            &format!("<window class='worksheet' hidden='true' name='{held}' />"),
            &format!(
                "<window class='worksheet' name='{held}'><cards><edge name='right'><strip \
                 size='160'><card {attributes} param='[federated.shop].[none:Area:nk]' \
                 type='filter' /></strip></edge></cards></window>"
            ),
        )
    };
    for (attributes, holds) in [
        ("mode='radiolist' show-all='false'", true),
        ("mode='radiolist'", false),
        ("mode='checkdropdown' show-all='false'", false),
        ("show-all='false'", false),
    ] {
        let xml = card(attributes);
        assert_ne!(xml, avg);
        let plan = plan_xml(&xml, &PlanOptions::default());
        let expected = if holds { row_level } else { over_combinations };
        assert_eq!(measure(&plan, held), expected, "{attributes}");
    }
}
#[test]
fn a_comparison_of_a_query_sum_with_a_staged_sum_blocks_by_name() {
    // A public workbook marks a state whose `SUM` equals `{FIXED : MAX({FIXED [state] :
    // SUM})}`: Tableau shows them equal; the query's sum (DAX) and the staged one (Spark) add
    // the same reals in another order and differ in the last bits on Fabric, so `=` was false.
    // A comparison of sums that do not round (MAX here) still plans.
    let compare = |formula: &str| {
        include_str!("fixtures/lod_variants.twb")
            .replace("formula='{FIXED [Area] : SUM([Amount])}'", formula)
            .replace(
                "derivation='Sum' name='[sum:Calc_FixRegion:qk]'",
                "derivation='User' name='[usr:Calc_FixRegion:qk]'",
            )
            .replace("[sum:Calc_FixRegion:qk]", "[usr:Calc_FixRegion:qk]")
    };
    let blocked = compare(
        "formula='IF SUM([Amount]) = MIN({FIXED [Area] : SUM([Amount])}) THEN 1 ELSE 0 END'",
    );
    let plan = plan_xml(&blocked, &PlanOptions::default());
    let w = sheet(&plan, "Equal Grain");
    assert!(
        w.query.is_none()
            && w.blockers
                .iter()
                .any(|b| b.construct == "crossEngineComparison" && b.message.contains("(=)")),
        "{:?}",
        w.blockers
    );
    let exact = compare(
        "formula='IF MAX([Amount]) = MIN({FIXED [Area] : MAX([Amount])}) THEN 1 ELSE 0 END'",
    );
    let plan = plan_xml(&exact, &PlanOptions::default());
    let w = sheet(&plan, "Equal Grain");
    assert!(w.query.is_some(), "{:?}", w.blockers);

    // Only a value that flows into the compared number counts. A staged sum that decides which
    // rows a query sum adds (a row condition, as in a public workbook's forecast worksheets),
    // or which branch of the query's own IF is taken, is compared with a constant in one
    // engine, and the worksheet plans; a staged sum inside the compared operand still blocks,
    // even with the query sum on the same side.
    for (formula, blocked) in [
        (
            "formula='IF SUM(IF {FIXED [Area] : SUM([Amount])} &gt; 10 THEN [Amount] END) &gt; 0 \
             THEN 1 ELSE 0 END'",
            false,
        ),
        (
            "formula='IF (IF MIN({FIXED [Area] : SUM([Amount])}) &gt; 10 THEN SUM([Amount]) END) \
             &gt; 0 THEN 1 ELSE 0 END'",
            false,
        ),
        (
            "formula='IF SUM([Amount]) - MIN({FIXED [Area] : SUM([Amount])}) &gt; 0 THEN 1 ELSE \
             0 END'",
            true,
        ),
        (
            "formula='IF SUM(IF {FIXED [Area] : SUM([Amount])} &gt; 10 THEN [Amount] END) &gt; \
             MIN({FIXED [Area] : SUM([Amount])}) THEN 1 ELSE 0 END'",
            true,
        ),
    ] {
        let plan = plan_xml(&compare(formula), &PlanOptions::default());
        let w = sheet(&plan, "Equal Grain");
        let refused = w
            .blockers
            .iter()
            .any(|b| b.construct == "crossEngineComparison" && b.message.contains("(>)"));
        assert_eq!(refused, blocked, "{formula}: {:?}", w.blockers);
        assert_eq!(w.query.is_some(), !blocked, "{formula}: {:?}", w.blockers);
    }
}

#[test]
fn a_time_of_day_blocks_by_name() {
    // A Hyper TIME column (remote type 134): Tableau reads it as a date-time on 30 December
    // 1899, staging stores it as its text. A public workbook showed the text where Tableau
    // shows the date-time; no plan reads it until staging stores the date-time.
    let lod = include_str!("fixtures/lod_variants.twb");
    let xml = lod
        .replace(
            "<local-type>date</local-type>",
            "<local-type>datetime</local-type>\n              <remote-type>134</remote-type>",
        )
        .replace(
            "datatype='date' name='[Sold On]'",
            "datatype='datetime' name='[Sold On]'",
        );
    assert_ne!(xml, lod);
    let plan = plan_xml(&xml, &PlanOptions::default());
    let w = sheet(&plan, "Fixed Date Dimension");
    assert!(
        w.query.is_none() && w.blockers.iter().any(|b| b.construct == "columnType:time"),
        "{:?}",
        w.blockers
    );
    assert!(sheet(&plan, "Equal Grain").query.is_some());
}

#[test]
fn a_parameter_read_across_a_relationship_is_an_input_of_the_query_module() {
    // A worksheet planned across model relationships keeps the record of what its parameters
    // change, as one planned on one table does: the query module reads the parameter as an
    // input, and the saved request renders with the parameter's saved value. Without it, the
    // module had a slot for an input it did not list, and rendering the request refused the
    // whole workbook.
    let xml = TREE
        .replace("\r\n", "\n")
        .replace(
            "    </datasource>\n  </datasources>",
            "    </datasource>
    <datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>
      <column caption='Factor' datatype='real' name='[Parameter 1]' param-domain-type='any' role='measure' type='quantitative' value='1.5'>
        <calculation class='tableau' formula='1.5' />
      </column>
    </datasource>
  </datasources>",
        )
        .replace(
            "  </worksheets>",
            "    <worksheet name='Scaled Snowflake'>
      <table>
        <view>
          <datasources>
            <datasource caption='Tree' name='federated.tree' />
            <datasource name='Parameters' />
          </datasources>
          <datasource-dependencies datasource='Parameters'>
            <column caption='Factor' datatype='real' name='[Parameter 1]' param-domain-type='any' role='measure' type='quantitative' value='1.5'>
              <calculation class='tableau' formula='1.5' />
            </column>
          </datasource-dependencies>
          <datasource-dependencies datasource='federated.tree'>
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column datatype='string' name='[Region Name]' role='dimension' type='nominal' />
            <column caption='Scaled Amount' datatype='real' name='[Calc_Scaled]' role='measure' type='quantitative'>
              <calculation class='tableau' formula='SUM([Amount]) * [Parameters].[Parameter 1]' />
            </column>
            <column-instance column='[Region Name]' derivation='None' name='[none:Region Name:nk]' pivot='key' type='nominal' />
            <column-instance column='[Calc_Scaled]' derivation='User' name='[usr:Calc_Scaled:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>[federated.tree].[none:Region Name:nk]</rows>
        <cols>[federated.tree].[usr:Calc_Scaled:qk]</cols>
      </table>
    </worksheet>
  </worksheets>",
        )
        .replace(
            "        </zone>\n      </zones>",
            "          <zone h='1' id='6' name='Scaled Snowflake' w='1' x='0' y='0' />\n        \
             </zone>\n      </zones>",
        );
    let (model, names) = tree_names_of(&xml);
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;

    let w = sheet(&plan, "Scaled Snowflake");
    let q = w.query.as_ref().expect("planned across the relationship");
    assert_eq!(
        (q.table.as_str(), q.group_by[0].table.as_str()),
        ("Sales", "Regions")
    );
    let read: Vec<&str> = w.parameters.iter().map(|p| p.parameter.as_str()).collect();
    assert_eq!(read, ["fld:Parameters/Parameter 1"]);
    let module = w.module.as_ref().expect("a query module");
    assert!(
        module
            .inputs
            .iter()
            .any(|i| i.input == "fld:Parameters/Parameter 1"),
        "{:?}",
        module.inputs
    );
    let mut rendered = 0;
    for request in plan.requests.iter().flat_map(|d| &d.requests) {
        let text = rfm_plan::requests::saved_request(&model, &plan, request)
            .unwrap_or_else(|e| panic!("{}: {e}", request.name));
        rendered += usize::from(text.is_some_and(|t| t.request.text.contains("1.5")));
    }
    assert_eq!(rendered, 1);
}

#[test]
fn text_relationship_keys_require_case_counts_only_live() {
    let check =
        |model: &SemanticModel, names: NameMap, source: &str, view: &str, keys: [&str; 2]| {
            let plan = |names: &NameMap| plan_workbook(model, names, &PlanOptions::default()).plan;
            let live = |names: NameMap| names.on_staged_copy("rayfin-migrate migrate statistics");
            query(&plan(&live(names.clone())), view);
            for key in keys {
                let mut missing = names.clone();
                missing
                    .sources
                    .get_mut(source)
                    .unwrap()
                    .fields
                    .get_mut(key)
                    .unwrap()
                    .case_folded_distinct_count = None;
                query(&plan(&missing), view);
                let planned = plan(&live(missing));
                let w = sheet(&planned, view);
                assert!(w.query.is_none(), "planned with no case count for {key}");
                assert!(
                    w.blockers.iter().any(|b| {
                        b.message.contains(&format!(
                    "whether the text key {key} holds values that differ only in case is not known"
                ))
                    }),
                    "{:?}",
                    w.blockers
                );
            }
        };

    let (model, mut names) = tree_names();
    for field in names
        .sources
        .get_mut("federated.tree")
        .unwrap()
        .fields
        .values_mut()
    {
        field.trailing_space_count = Some(0);
        field.distinct_count = field.distinct_count.or(Some(1));
        field.case_folded_distinct_count = field.distinct_count;
    }
    check(
        &model,
        names,
        "federated.tree",
        "Snowflake",
        ["[Region]", "[Region (Regions)]"],
    );

    let (model, mut names) = composite_names_of(COMPOSITE);
    names.set_key_counts("federated.composite", 0, counts(6, 0, 0), counts(6, 0, 0));
    check(
        &model,
        names,
        "federated.composite",
        "By Label",
        ["[Zone]", "[Zone (Targets)]"],
    );
}

#[test]
fn null_keys_on_the_one_side_and_keys_with_trailing_spaces_are_not_related() {
    // R2.5: the model would relate a one side's null key (a real member) to the many side's
    // null and unmatched keys, which Tableau keeps under Null; a null on the many side is only
    // unmatched (R2.2). R2.6: a text key with values that end in white space is refused, and a
    // live run whose statistics do not count them does not assume there are none.
    let experiment = Experiments {
        relationships: true,
        ..Experiments::default()
    };
    let (model, names) = tree_names();
    let planned = |names: &NameMap, name: &str| {
        let plan = plan_with(&model, names, &PlanOptions::default(), &experiment).plan;
        let w = sheet(&plan, name);
        match &w.query {
            Some(_) => Ok(()),
            None => Err(w
                .blockers
                .iter()
                .map(|b| b.message.clone())
                .collect::<Vec<_>>()
                .join(" | ")),
        }
    };
    let with = |field: &str, f: &dyn Fn(&mut rfm_plan::names::BoundColumn)| {
        let mut names = names.clone();
        let binding = names.sources.get_mut("federated.tree").unwrap();
        f(binding.fields.get_mut(field).unwrap());
        names
    };
    assert_eq!(planned(&names, "Snowflake"), Ok(()));
    assert_eq!(planned(&names, "Star Filtered"), Ok(()));

    let one_null = with("[Region (Regions)]", &|c| c.null_count = Some(1));
    let reason = planned(&one_null, "Snowflake").unwrap_err();
    assert!(
        reason.contains("holds 1 nulls") && reason.contains("(R2.5)"),
        "{reason}"
    );
    assert_eq!(planned(&one_null, "Star Filtered"), Ok(()));
    let many_null = with("[Zone]", &|c| c.null_count = Some(5));
    assert_eq!(planned(&many_null, "Snowflake"), Ok(()));

    let spaces = with("[Product]", &|c| c.trailing_space_count = Some(2));
    let reason = planned(&spaces, "Star Filtered").unwrap_err();
    assert!(
        reason.contains("[Product] holds 2 values that end in white space"),
        "{reason}"
    );
    assert_eq!(planned(&spaces, "Snowflake"), Ok(()));

    let mut live = names.clone();
    let binding = live.sources.get_mut("federated.tree").unwrap();
    binding.statistics_command = Some("rayfin-migrate migrate statistics".to_owned());
    for field in binding.fields.values_mut() {
        field.trailing_space_count = Some(0);
        field.distinct_count = field.distinct_count.or(Some(1));
        field.case_folded_distinct_count = field.distinct_count;
    }
    assert_eq!(planned(&live, "Snowflake"), Ok(()));
    live.sources
        .get_mut("federated.tree")
        .unwrap()
        .fields
        .get_mut("[Region]")
        .unwrap()
        .trailing_space_count = None;
    let reason = planned(&live, "Snowflake").unwrap_err();
    assert!(
        reason.contains("[Region] holds values that end in white space is not known"),
        "{reason}"
    );
}

/// Two data sources, each from its own extract, whose logical tables have one caption: the
/// model's table names are one namespace, so the first data source keeps the caption and the
/// second's table takes its data source's caption, or a number when that adds nothing. Both
/// worksheets plan, each reading its own table, and no two model tables share a name or a
/// Delta table.
#[test]
fn logical_tables_of_two_data_sources_with_one_caption_get_two_model_tables() {
    const NAMES: &str = include_str!("fixtures/model_table_names.twb");
    let check = |xml: &str, source: &str, second: &str| {
        let plan = plan_xml(xml, &PlanOptions::default());
        let tables: Vec<(&str, &str, &str)> = plan
            .designs
            .iter()
            .flat_map(|d| {
                d.tables.iter().map(|t| {
                    (
                        d.datasource.as_str(),
                        t.name.as_str(),
                        t.delta_table.as_str(),
                    )
                })
            })
            .collect();
        assert_eq!(
            tables.iter().map(|(d, n, _)| (*d, *n)).collect::<Vec<_>>(),
            [("federated.spend", "Sheet1"), (source, second)],
            "{tables:?}"
        );
        assert_ne!(tables[0].2, tables[1].2, "{tables:?}");
        assert_eq!(query(&plan, "Spend By Category").table, "Sheet1");
        assert_eq!(query(&plan, "Value By Fund").table, second);
        let dax = dax(&plan, "Value By Fund");
        assert!(dax.contains(&format!("'{second}'[")), "{dax}");
        assert!(!dax.contains("'Sheet1'["), "{dax}");
    };
    let invest = "federated.invest";
    check(NAMES, invest, "Sheet1 (Investing)");
    // Names compare case-insensitively, as the engine compares them.
    check(
        &NAMES.replace(
            "caption='Sheet1' id='Sheet1_2C3D'",
            "caption='SHEET1' id='Sheet1_2C3D'",
        ),
        invest,
        "SHEET1 (Investing)",
    );
    // A data source without a caption is shown by its name, unless Tableau generated it.
    let named = NAMES
        .replace("caption='Investing' ", "")
        .replace("federated.invest", "Funds Data");
    check(&named, "Funds Data", "Sheet1 (Funds Data)");
    check(
        &NAMES.replace("caption='Investing' ", ""),
        invest,
        "Sheet1 (2)",
    );
    // A caption that adds nothing gives a number.
    check(
        &NAMES.replace("caption='Investing'", "caption='sheet1'"),
        invest,
        "Sheet1 (2)",
    );
}

/// Two data sources over one extract: both copy one staged table, but each model table is
/// derived with its own columns, so each is written to a Delta table of its own (the model
/// cannot have two tables on one Delta table, and one derive would overwrite the other). The
/// first keeps `<staged>_model`; the second's name is decided from the workbook, so it is the
/// same when the first data source's worksheet is not planned.
#[test]
fn two_data_sources_over_one_extract_get_two_model_delta_tables() {
    const NAMES: &str = include_str!("fixtures/model_table_names.twb");
    let shared = NAMES.replace("invest.hyper", "spend.hyper");
    let plan = plan_xml(&shared, &PlanOptions::default());
    let tables: Vec<(&str, &str, &str)> = plan
        .designs
        .iter()
        .flat_map(|d| {
            d.tables.iter().map(|t| {
                (
                    t.name.as_str(),
                    t.source_table.as_str(),
                    t.delta_table.as_str(),
                )
            })
        })
        .collect();
    assert_eq!(
        tables,
        [
            ("Sheet1", "sheet1", "sheet1_model"),
            (
                "Sheet1 (Investing)",
                "sheet1",
                "sheet1_sheet1_investing_model"
            ),
        ]
    );
    let derived = sql(&plan);
    assert!(derived.contains("-- sheet1_model\n"), "{derived}");
    assert!(
        derived.contains("-- sheet1_sheet1_investing_model\n"),
        "{derived}"
    );
    assert!(dax(&plan, "Value By Fund").contains("'Sheet1 (Investing)'["));

    let start = shared.find("<worksheet name='Spend By Category'>").unwrap();
    let end = shared[start..].find("</worksheet>").unwrap() + start + "</worksheet>".len();
    let alone = format!("{}{}", &shared[..start], &shared[end..])
        .replace("<window class='worksheet' name='Spend By Category' />", "");
    let plan = plan_xml(&alone, &PlanOptions::default());
    let tables: Vec<(&str, &str)> = plan
        .designs
        .iter()
        .flat_map(|d| {
            d.tables
                .iter()
                .map(|t| (t.name.as_str(), t.delta_table.as_str()))
        })
        .collect();
    assert_eq!(
        tables,
        [("Sheet1 (Investing)", "sheet1_sheet1_investing_model")]
    );
}

const COMPOSITE: &str = include_str!("fixtures/relationship_composite.twb");

/// The composite relationship fixture's model, and its names with statistics: Targets holds
/// one row per zone and year (6 rows of 3 zones and 2 years), no key is null, and no part of
/// its key is unique alone.
fn composite_names_of(xml: &str) -> (SemanticModel, NameMap) {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Composite.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    let binding = names.sources.get_mut("federated.composite").unwrap();
    for (relation, rows) in [("Sales_1A2B", 12), ("Targets_3C4D", 6)] {
        let table = binding.tables.iter_mut().find(|t| t.relation == relation);
        table.unwrap().row_count = Some(rows);
    }
    for (field, distinct) in [
        ("[Zone]", 3),
        ("[Day]", 8),
        ("[Amount]", 12),
        ("[Zone (Targets)]", 3),
        ("[Year]", 2),
        ("[Label]", 6),
    ] {
        let column = binding.fields.get_mut(field).unwrap();
        column.distinct_count = Some(distinct);
        column.case_folded_distinct_count = Some(distinct);
        column.null_count = Some(0);
        column.trailing_space_count = Some(0);
    }
    (resolution.model, names)
}

fn assert_dropped_relationship_blocker(
    model: &SemanticModel,
    names: &NameMap,
    construct: &str,
    message: &str,
) {
    let plan = plan_workbook(model, names, &PlanOptions::default()).plan;
    let w = sheet(&plan, "By Label");
    assert!(w.query.is_none(), "the worksheet planned: {:?}", w.query);
    assert!(
        names.sources["federated.composite"]
            .relationships
            .is_empty()
    );
    let [blocker] = w.blockers.as_slice() else {
        panic!("expected one blocker: {:?}", w.blockers);
    };
    assert_eq!(blocker.construct, construct);
    assert!(blocker.message.contains(message), "{}", blocker.message);
}

#[test]
fn dropped_relationship_non_equality_blocks_a_cross_table_worksheet() {
    let xml = COMPOSITE.replacen("<expression op='AND'>", "<expression op='OR'>", 1);
    let (model, names) = composite_names_of(&xml);
    assert_dropped_relationship_blocker(
        &model,
        &names,
        "multipleTables",
        "no relationship of equalities connects",
    );
}

#[test]
fn dropped_relationship_unbound_end_blocks_a_cross_table_worksheet() {
    let xml = COMPOSITE.replacen(
        "<second-end-point object-id='Targets_3C4D' />",
        "<second-end-point object-id='Missing' />",
        1,
    );
    let (model, names) = composite_names_of(&xml);
    assert_dropped_relationship_blocker(
        &model,
        &names,
        "multipleTables",
        "no relationship of equalities connects",
    );

    // A missing staged table also leaves every worksheet field of that table unbound.
    let raw = read(Cursor::new(COMPOSITE), "Composite.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let staged = [serde_json::from_value(json!({
        "asset": "Data/Extracts/composite.hyper",
        "schema": "Extract",
        "table": "Sales_1A2B",
        "deltaTable": "sales",
        "columns": [
            {"name": "Zone", "deltaName": "zone", "deltaType": "string", "nullable": false},
            {"name": "Day", "deltaName": "day", "deltaType": "date", "nullable": false},
            {"name": "Amount", "deltaName": "amount", "deltaType": "double", "nullable": false}
        ]
    }))
    .unwrap()];
    let names = NameMap::from_staged(&workbook, &staged);
    assert_dropped_relationship_blocker(
        &model,
        &names,
        "unstagedColumn",
        "[Label] has no staged column",
    );
}

#[test]
fn dropped_relationship_unbound_key_blocks_a_cross_table_worksheet() {
    let xml = COMPOSITE.replacen(
        "<expression op='[Year]' />",
        "<expression op='[Missing]' />",
        1,
    );
    let (model, names) = composite_names_of(&xml);
    assert_dropped_relationship_blocker(
        &model,
        &names,
        "multipleTables",
        "no relationship of equalities connects",
    );
}

#[test]
fn a_worksheet_of_constants_reads_the_root_even_when_the_relationship_is_not_bound() {
    // Rule M2 plans a worksheet of constants against the root logical table. The root is the
    // table that is the second end point of no relationship, whatever the relationship's
    // condition: a condition the planner cannot bind (an `OR`) still says which table is nearer
    // the root. Here the root, Targets, is not the first table by name.
    let constants = |xml: &str| {
        xml.replace("\r\n", "\n")
            .replace(
                "      <column datatype='string' name='[Label]' role='dimension' type='nominal' />\n",
                "      <column datatype='string' name='[Label]' role='dimension' type='nominal' />\n      \
                 <column caption='One' datatype='integer' name='[Calc_One]' role='measure' type='quantitative'>\n        \
                 <calculation class='tableau' formula='MIN(1)' />\n      </column>\n",
            )
            .replace(
                "  </worksheets>",
                "    <worksheet name='Constants'>\n      <table>\n        <view>\n          \
                 <datasources>\n            <datasource caption='Composite' name='federated.composite' />\n          \
                 </datasources>\n          <datasource-dependencies datasource='federated.composite'>\n            \
                 <column caption='One' datatype='integer' name='[Calc_One]' role='measure' type='quantitative'>\n              \
                 <calculation class='tableau' formula='MIN(1)' />\n            </column>\n            \
                 <column-instance column='[Calc_One]' derivation='User' name='[usr:Calc_One:qk]' pivot='key' type='quantitative' />\n          \
                 </datasource-dependencies>\n          <aggregation value='true' />\n        </view>\n        \
                 <style />\n        <panes>\n          <pane>\n            <view>\n              \
                 <breakdown value='auto' />\n            </view>\n            <mark class='Text' />\n          \
                 </pane>\n        </panes>\n        <rows />\n        <cols>[federated.composite].[usr:Calc_One:qk]</cols>\n      \
                 </table>\n    </worksheet>\n  </worksheets>",
            )
            .replace(
                "  </windows>",
                "    <window class='worksheet' name='Constants' />\n  </windows>",
            )
    };
    let table = |xml: &str| {
        let (model, names) = composite_names_of(xml);
        let plan = plan_with(
            &model,
            &names,
            &PlanOptions::default(),
            &Experiments::default(),
        )
        .plan;
        query(&plan, "Constants").table.clone()
    };
    assert_eq!(table(&constants(COMPOSITE)), "Sales");
    let unbound = constants(COMPOSITE)
        .replacen("<expression op='AND'>", "<expression op='OR'>", 1)
        .replace(
            "<first-end-point object-id='Sales_1A2B' />\n            \
             <second-end-point object-id='Targets_3C4D' />",
            "<first-end-point object-id='Targets_3C4D' />\n            \
             <second-end-point object-id='Sales_1A2B' />",
        );
    assert_ne!(
        unbound,
        constants(COMPOSITE).replacen("<expression op='AND'>", "<expression op='OR'>", 1)
    );
    let (_, names) = composite_names_of(&unbound);
    let binding = &names.sources["federated.composite"];
    assert!(binding.relationships.is_empty());
    assert_eq!(binding.root.as_deref(), Some("Targets_3C4D"));
    assert_eq!(table(&unbound), "Targets");
}

#[test]
fn a_sort_by_a_sum_the_query_does_not_return_keeps_its_note_across_levels_of_detail() {
    // Rule S1: in a data source of several logical tables the query returns no measure the view is
    // only sorted by. The two arms group by Product, and one of them by Zone too.
    let tree = TREE.replace("\r\n", "\n");
    let (head, tail) = tree.split_once("<worksheet name='Snowflake'>").unwrap();
    let (snowflake, after) = tail.split_once("</worksheet>").unwrap();
    let arm = |id: u8, axis: &str, marks: &str| {
        format!(
            "<pane id='{id}' x-axis-name='[federated.tree].[{axis}:Amount:qk]'>\
               <view><breakdown value='auto' /></view><mark class='Bar' />{marks}</pane>"
        )
    };
    let arms = arm(
        1,
        "avg",
        "<encodings><color column='[federated.tree].[none:Zone:nk]' /></encodings>",
    ) + &arm(2, "max", "");
    let snowflake = snowflake
        .replace("Region Name", "Product")
        .replace(
            "</datasource-dependencies>",
            "<column datatype='string' name='[Zone]' role='dimension' type='nominal' />\
             <column-instance column='[Zone]' derivation='None' name='[none:Zone:nk]' pivot='key' type='nominal' />\
             <column-instance column='[Amount]' derivation='Avg' name='[avg:Amount:qk]' pivot='key' type='quantitative' />\
             <column-instance column='[Amount]' derivation='Max' name='[max:Amount:qk]' pivot='key' type='quantitative' />\
             </datasource-dependencies>\
             <computed-sort column='[federated.tree].[none:Product:nk]' direction='DESC' using='[federated.tree].[sum:Amount:qk]' />",
        )
        .replace("</panes>", &format!("{arms}</panes>"))
        .replace(
            "<cols>[federated.tree].[sum:Amount:qk]</cols>",
            "<cols>([federated.tree].[avg:Amount:qk] + [federated.tree].[max:Amount:qk])</cols>",
        );
    let (model, names) = tree_names_of(&format!(
        "{head}<worksheet name='Snowflake'>{snowflake}</worksheet>{after}"
    ));
    let plan = plan_with(
        &model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;
    let q = query(&plan, "Snowflake");
    assert_eq!(q.grains.len(), 2);
    let using = "sum:Amount:qk";
    assert!(q.result.iter().all(|r| !r.oracle_field.contains(using)));
    let notes = &sheet(&plan, "Snowflake").order_values_left_out;
    let [note] = notes.as_slice() else {
        panic!("{notes:?}");
    };
    assert_eq!(note.reason.construct, "orderValue:paneGrains");
    assert!(note.using.as_str().ends_with(using));
}
