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
use std::io::Cursor;

use rfm_ir::NodeId;
use rfm_ir::plan::{ColumnDefinition, ColumnRef, DataPlan, QueryPlan, SemiJoin, WorksheetPlan};
use rfm_ir::semantic::SemanticModel;
use rfm_plan::{Deviation, Experiments, GroupingLimits, NameMap, PlanOptions, plan_with};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/model_variants.twb");

/// The fixture's worksheets as planned with rule R2 switched off: what each blocks or plans on
/// its own, with the relationship rules tested apart (on by default since R2 was gated).
const WITHOUT_RELATIONSHIPS: Experiments = Experiments {
    relationships: false,
    maps: false,
    sort_measures: true,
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

    // A measure of a related table, and a calculation over two tables, are not R2. The view
    // reads Products and Staff only; with either as the root, the fact table between them would
    // be a one side, and its keys are not unique.
    for (name, reason) in [
        (
            "Related Measure",
            "[Zone] of `Sales` is not unique (3 distinct values on 10 rows",
        ),
        (
            "Related Measure",
            "[Product] of `Sales` is not unique (4 distinct values on 10 rows",
        ),
        ("Mixed Calc", "reads several tables"),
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

    // Switched off, every worksheet blocks.
    let default = plan_xml(TREE, &PlanOptions::default());
    assert!(default.worksheets.iter().all(|w| w.query.is_none()));

    let mut text = sql(&plan);
    for name in ["Snowflake", "Star Filtered"] {
        let _ = writeln!(text, "-- {name}\n{}", dax(&plan, name));
    }
    insta::assert_json_snapshot!("model_relationship_tree_plan", plan);
    insta::assert_snapshot!("model_relationship_tree_sql_dax", text);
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
