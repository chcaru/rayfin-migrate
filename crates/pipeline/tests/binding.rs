//! Source binding, offline: the level-of-detail sample planned from a binding of its data source
//! to Delta tables gives the same derive SQL and DAX as planned from a copy of its extract, when
//! the bound tables hold what the copy holds; and G0b refuses a binding that leaves a column out,
//! names a column the table does not have, or binds a column of another type. Asserts outcomes
//! only: nothing derived from a corpus workbook is written to any committed file. The same
//! checks on a synthetic workbook run without the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};

use rfm_fabric::TableLayout;
use rfm_fabric::bind::TableVersion;
use rfm_fabric::g0::StagingResult;
use rfm_pipeline::binding::{Binding, G0bOutcome, resolve};
use rfm_pipeline::offline::staged_tables;
use rfm_plan::names::{bound_asset, connection_columns};
use rfm_plan::{NameMap, PlanOptions, plan};

/// Stack size for resolving: formulas nest deeply in some workbooks.
const STACK_BYTES: usize = 16 << 20;

struct Case {
    loaded: rfm_pipeline::Loaded,
    binding: Binding,
    result: StagingResult,
}

/// The sample's binding to tables that hold what its synthetic copy holds: each column its live
/// connection reads is the Delta column the copy gives the same field, and the bind result
/// describes each Delta column under its own name, as the bind program does.
fn lod_case() -> Option<Case> {
    let Some(path) = rfm_testkit::corpus::workbook("lod") else {
        assert!(
            !rfm_testkit::corpus::is_required(),
            "the corpus is required but absent: run `cargo xtask corpus fetch`"
        );
        eprintln!("corpus absent; skipped");
        return None;
    };
    let loaded = rfm_pipeline::load(&path).unwrap();
    let copy = NameMap::synthetic(&loaded.workbook);
    let mut sources = Vec::new();
    let mut tables = Vec::new();
    for datasource in loaded
        .workbook
        .datasources
        .iter()
        .filter(|d| !d.is_parameters)
    {
        let Some(copied) = copy.sources.get(&datasource.name) else {
            continue;
        };
        let [table] = copied.tables.as_slice() else {
            panic!("the sample's data source copies one table");
        };
        let records = connection_columns(datasource);
        let (schema, name) = (records[0].schema.clone(), records[0].table.clone());
        assert!(
            records
                .iter()
                .all(|r| r.schema == schema && r.table == name)
        );
        let mut map = BTreeMap::new();
        let mut columns = Vec::new();
        let mut described = BTreeSet::new();
        for record in &records {
            let field = &copied.fields[&record.local];
            if field.delta_name != record.remote {
                map.insert(record.remote.clone(), field.delta_name.clone());
            }
            if described.insert(field.delta_name.clone()) {
                columns.push(serde_json::json!({
                    "name": field.delta_name, "hyperType": field.delta_type,
                    "nullable": field.nullable, "mapping": "bound",
                    "deltaName": field.delta_name, "deltaType": field.delta_type,
                }));
            }
        }
        let source = if schema == "Extract" {
            format!("[{name}]")
        } else {
            format!("[{schema}].[{name}]")
        };
        sources.push(serde_json::json!({
            "dataSource": datasource.name,
            "tables": [{"source": source, "deltaTable": table.delta_table, "columns": map}],
        }));
        tables.push(serde_json::json!({
            "extract": bound_asset(&datasource.name), "schema": schema, "table": name,
            "status": "succeeded", "deltaTable": table.delta_table, "columns": columns,
            "deltaStats": {"rowCount": 10, "rowChecksum": "0", "columns": []},
        }));
    }
    let binding: Binding = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "bindingId": "lod_bind", "dataSources": sources,
    }))
    .unwrap();
    binding.validate().unwrap();
    binding.check(&loaded.workbook).unwrap();
    let result: StagingResult = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "stagingId": "lod_bind", "bound": true, "runId": "r",
        "status": "succeeded", "tables": tables,
    }))
    .unwrap();
    Some(Case {
        loaded,
        binding,
        result,
    })
}

/// What a plan gives the model and the app: each design's tables and their derive SQL, and
/// each planned worksheet's DAX.
fn outputs(plan: &rfm_ir::plan::DataPlan) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut sql = BTreeMap::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            sql.insert(table.table.clone(), table.sql.clone());
        }
    }
    let dax = plan
        .worksheets
        .iter()
        .filter(|w| w.blockers.is_empty())
        .filter_map(|w| {
            Some((
                w.name.clone(),
                rfm_plan::dax::query(w.query.as_ref()?).unwrap(),
            ))
        })
        .collect();
    (sql, dax)
}

fn run_bound_plan_is_the_copys() {
    let Some(case) = lod_case() else { return };
    let model = &case.loaded.resolution.model;
    let copy = NameMap::synthetic(&case.loaded.workbook);
    let (resolved, verdict) = resolve(&case.loaded.workbook, &case.binding, &case.result, &[]);
    assert_eq!(verdict.outcome, G0bOutcome::Pass, "{verdict:#?}");
    let bound = NameMap::from_tables(
        &case.loaded.workbook,
        &staged_tables(&resolved),
        &case.binding.data_source_names(),
    );
    for (name, source) in &bound.sources {
        assert!(source.problems.is_empty(), "{name}: {:?}", source.problems);
        assert_eq!(
            source.fields.len(),
            copy.sources[name].fields.len(),
            "every field the copy binds is bound"
        );
    }
    let options = PlanOptions::default();
    let from_copy = plan(model, &copy, &options).plan;
    let from_binding = plan(model, &bound, &options).plan;
    let (copy_sql, copy_dax) = outputs(&from_copy);
    let (bound_sql, bound_dax) = outputs(&from_binding);
    assert_eq!(
        copy_dax.len(),
        3,
        "the copy plans the sample's three worksheets"
    );
    assert_eq!(bound_dax, copy_dax, "the DAX differs");
    assert_eq!(bound_sql, copy_sql, "the derive SQL differs");
}

fn run_g0b_refuses_what_it_cannot_bind() {
    let Some(case) = lod_case() else { return };
    let workbook = &case.loaded.workbook;
    let fail = |binding: &Binding, result: &StagingResult, expect: &str| {
        let (_, verdict) = resolve(workbook, binding, result, &[]);
        assert_eq!(verdict.outcome, G0bOutcome::Fail, "{expect}");
        let problems: Vec<&String> = verdict.tables.iter().flat_map(|t| &t.problems).collect();
        assert!(
            problems.iter().any(|p| p.contains(expect)),
            "expected `{expect}` in {problems:?}"
        );
    };
    fn columns(result: &mut StagingResult) -> &mut Vec<rfm_fabric::g0::ColumnInfo> {
        &mut result.tables[0].columns
    }

    // A column the connection reads that the table does not have.
    let mut missing = case.result.clone();
    let gone = columns(&mut missing).remove(0);
    fail(
        &case.binding,
        &missing,
        &format!("has no column `{}`", gone.name),
    );

    // A map entry naming a column the table does not have.
    let mut wrong = case.binding.clone();
    let remote = connection_columns(
        workbook
            .datasources
            .iter()
            .find(|d| d.name == wrong.data_sources[0].data_source)
            .unwrap(),
    )[0]
    .remote
    .clone();
    wrong.data_sources[0].tables[0]
        .columns
        .insert(remote, "no_such_column".to_owned());
    fail(&wrong, &case.result, "has no column `no_such_column`");

    // A column of another type than Tableau's.
    let mut retyped = case.result.clone();
    let text = columns(&mut retyped)
        .iter_mut()
        .find(|c| c.delta_type.as_deref() == Some("string"))
        .unwrap();
    text.delta_type = Some("long".to_owned());
    fail(&case.binding, &retyped, "is string in Tableau");

    // A map entry for a column the connection does not read.
    let mut extra = case.binding.clone();
    extra.data_sources[0].tables[0]
        .columns
        .insert("not read".to_owned(), "x".to_owned());
    fail(&extra, &case.result, "which the connection does not read");

    // Two source columns bound to one Delta column.
    let mut twice = case.binding.clone();
    let records = connection_columns(
        workbook
            .datasources
            .iter()
            .find(|d| d.name == twice.data_sources[0].data_source)
            .unwrap(),
    );
    let (a, b) = records
        .iter()
        .enumerate()
        .find_map(|(i, a)| {
            let b = records[i + 1..]
                .iter()
                .find(|b| b.local_type == a.local_type)?;
            Some((a, b))
        })
        .expect("two columns of one type");
    let target = case.binding.data_sources[0].tables[0]
        .columns
        .get(&a.remote)
        .cloned()
        .unwrap_or_else(|| a.remote.clone());
    twice.data_sources[0].tables[0]
        .columns
        .insert(b.remote.clone(), target);
    fail(&twice, &case.result, "are both bound to");
}

fn on_big_stack(f: fn()) {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_bound_source_plans_as_its_copy_does() {
    on_big_stack(run_bound_plan_is_the_copys);
}

#[test]
fn g0b_refuses_a_binding_it_cannot_complete() {
    on_big_stack(run_g0b_refuses_what_it_cannot_bind);
}

// Synthetic: no corpus needed.

/// A synthetic workbook: `federated.orders` reads `[Orders$]` live with four metadata records,
/// `federated.returns` reads `[Returns$]`, `federated.bare` has a live connection without
/// metadata records, and the parameters. Every name and value is invented.
const SYNTHETIC: &str = "<?xml version='1.0' encoding='utf-8' ?>
<workbook version='18.1' xmlns:user='http://www.tableausoftware.com/xml/user'>
  <datasources>
    <datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>
      <column caption='Top' datatype='integer' name='[Parameter 1]' param-domain-type='any' role='measure' type='quantitative' value='5'>
        <calculation class='tableau' formula='5' />
      </column>
    </datasource>
    <datasource caption='Orders' inline='true' name='federated.orders' version='18.1'>
      <connection class='federated'>
        <relation connection='excel.one' name='Orders' table='[Orders$]' type='table' />
        <metadata-records>
          <metadata-record class='column'>
            <remote-name>Region</remote-name><local-name>[Region]</local-name>
            <parent-name>[Orders]</parent-name><local-type>string</local-type>
          </metadata-record>
          <metadata-record class='column'>
            <remote-name>Category</remote-name><local-name>[Category]</local-name>
            <parent-name>[Orders]</parent-name><local-type>string</local-type>
          </metadata-record>
          <metadata-record class='column'>
            <remote-name>Sales</remote-name><local-name>[Sales]</local-name>
            <parent-name>[Orders]</parent-name><local-type>real</local-type>
          </metadata-record>
          <metadata-record class='column'>
            <remote-name>Order ID</remote-name><local-name>[Order ID]</local-name>
            <parent-name>[Orders]</parent-name><local-type>integer</local-type>
          </metadata-record>
        </metadata-records>
      </connection>
      <column datatype='string' name='[Region]' role='dimension' type='nominal' />
      <column datatype='string' name='[Category]' role='dimension' type='nominal' />
      <column aggregation='Sum' datatype='real' name='[Sales]' role='measure' type='quantitative' />
      <column datatype='integer' name='[Order ID]' role='dimension' type='ordinal' />
    </datasource>
    <datasource caption='Returns' inline='true' name='federated.returns' version='18.1'>
      <connection class='federated'>
        <relation connection='excel.two' name='Returns' table='[Returns$]' type='table' />
        <metadata-records>
          <metadata-record class='column'>
            <remote-name>Returned</remote-name><local-name>[Returned]</local-name>
            <parent-name>[Returns]</parent-name><local-type>string</local-type>
          </metadata-record>
        </metadata-records>
      </connection>
      <column datatype='string' name='[Returned]' role='dimension' type='nominal' />
    </datasource>
    <datasource caption='Bare' inline='true' name='federated.bare' version='18.1'>
      <connection class='federated'>
        <relation connection='excel.three' name='Bare' table='[Bare$]' type='table' />
      </connection>
      <column datatype='string' name='[Thing]' role='dimension' type='nominal' />
    </datasource>
  </datasources>
</workbook>
";

fn synthetic() -> rfm_ir::workbook::Workbook {
    let raw = rfm_tableau::read(
        std::io::Cursor::new(SYNTHETIC.as_bytes()),
        "Binding.twb",
        &rfm_tableau::Limits::default(),
    )
    .unwrap();
    rfm_tableau::extract(&raw).unwrap().workbook
}

fn binding_of(sources: serde_json::Value) -> Binding {
    let binding: Binding = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "bindingId": "orders_bind", "dataSources": sources,
    }))
    .unwrap();
    binding.validate().unwrap();
    binding
}

/// `federated.orders` bound to `orders`, its `Order ID` to `order_id`.
fn orders_binding() -> Binding {
    binding_of(serde_json::json!([{
        "dataSource": "federated.orders",
        "tables": [{"source": "[Orders$]", "deltaTable": "orders",
                    "columns": {"Order ID": "order_id"}}],
    }]))
}

fn delta_column(name: &str, delta_type: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name, "hyperType": delta_type, "nullable": true, "mapping": "bound",
        "deltaName": name, "deltaType": delta_type,
    })
}

/// The bind result of `orders` at Delta version 7: each column the connection reads, and one
/// it does not.
fn orders_result() -> StagingResult {
    serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "stagingId": "orders_bind", "bound": true, "runId": "r",
        "status": "succeeded",
        "tables": [{
            "extract": bound_asset("federated.orders"), "schema": "Extract", "table": "Orders$",
            "status": "succeeded", "deltaTable": "orders", "version": 7,
            "columns": [
                delta_column("Region", "string"), delta_column("Category", "string"),
                delta_column("Sales", "double"), delta_column("order_id", "long"),
                delta_column("loaded_at", "timestamp"),
            ],
            "deltaStats": {"rowCount": 10, "columns": []},
        }],
    }))
    .unwrap()
}

fn listed(version: u64) -> Vec<TableVersion> {
    vec![TableVersion::new("orders", version, None)]
}

fn problems(verdict: &rfm_pipeline::binding::G0bVerdict) -> Vec<String> {
    verdict
        .problems
        .iter()
        .chain(verdict.tables.iter().flat_map(|t| &t.problems))
        .cloned()
        .collect()
}

#[track_caller]
fn refused(binding: &Binding, result: &StagingResult, versions: &[TableVersion], expect: &str) {
    let (_, verdict) = resolve(&synthetic(), binding, result, versions);
    assert_eq!(verdict.outcome, G0bOutcome::Fail, "{expect}");
    let problems = problems(&verdict);
    assert!(
        problems.iter().any(|p| p.contains(expect)),
        "expected `{expect}` in {problems:?}"
    );
}

#[test]
fn a_synthetic_binding_resolves_to_the_source_names_and_binds_the_data_source() {
    let workbook = synthetic();
    let binding = orders_binding();
    binding.check(&workbook).unwrap();
    let (resolved, verdict) = resolve(&workbook, &binding, &orders_result(), &listed(7));
    assert_eq!(verdict.outcome, G0bOutcome::Pass, "{verdict:#?}");
    let table = &verdict.tables[0];
    assert_eq!(
        (
            table.columns_read,
            table.columns_bound,
            table.columns_unread
        ),
        (4, 4, 1)
    );
    assert_eq!(table.rows, Some(10));
    let names: Vec<&str> = resolved.tables[0]
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Region", "Category", "Sales", "Order ID"]);
    assert_eq!(resolved.tables[0].version, Some(7));

    // The bound branch of the name map: the data source binds to the bound table, each field
    // to its Delta column, matched on the bound asset exactly.
    let names = NameMap::from_tables(
        &workbook,
        &staged_tables(&resolved),
        &binding.data_source_names(),
    );
    let source = &names.sources["federated.orders"];
    assert!(source.problems.is_empty(), "{:?}", source.problems);
    assert_eq!(source.tables[0].delta_table, "orders");
    assert_eq!(source.fields["[Order ID]"].delta_name, "order_id");
    assert_eq!(source.fields["[Region]"].delta_name, "Region");
    // Not bound, the same data source reads no Hyper file.
    let unbound = NameMap::from_tables(&workbook, &staged_tables(&resolved), &BTreeSet::new());
    assert!(unbound.sources["federated.orders"].fields.is_empty());
}

#[test]
fn g0b_refuses_each_synthetic_binding_it_cannot_complete() {
    let binding = orders_binding();
    let result = orders_result();

    let mut none = result.clone();
    none.tables.clear();
    refused(
        &binding,
        &none,
        &listed(7),
        "the bind result does not describe orders",
    );

    let mut unreadable: StagingResult = result.clone();
    unreadable.tables[0].status = "failed".to_owned();
    refused(
        &binding,
        &unreadable,
        &listed(7),
        "the table could not be read",
    );

    let mut failed = result.clone();
    failed.status = "failed".to_owned();
    refused(&binding, &failed, &listed(7), "the bind result is failed");

    let mut extra = binding.clone();
    extra.data_sources[0].tables[0]
        .columns
        .insert("Not Read".to_owned(), "x".to_owned());
    refused(
        &extra,
        &result,
        &listed(7),
        "which the connection does not read",
    );

    let mut missing = result.clone();
    missing.tables[0].columns.retain(|c| c.name != "Region");
    refused(&binding, &missing, &listed(7), "has no column `Region`");

    let mut unsupported = result.clone();
    let region = &mut unsupported.tables[0].columns[0];
    region.hyper_type = "binary".to_owned();
    region.delta_name = None;
    region.delta_type = None;
    refused(&binding, &unsupported, &listed(7), "the model cannot read");

    let mut retyped = result.clone();
    retyped.tables[0].columns[2].delta_type = Some("long".to_owned());
    refused(&binding, &retyped, &listed(7), "Sales] is real in Tableau");

    let mut twice = binding.clone();
    twice.data_sources[0].tables[0]
        .columns
        .insert("Category".to_owned(), "Region".to_owned());
    refused(&twice, &result, &listed(7), "are both bound to `Region`");

    // The result read another version than the one the run listed.
    refused(
        &binding,
        &result,
        &listed(8),
        "not at the listed Delta version 8",
    );
    let mut unversioned = result.clone();
    unversioned.tables[0].version = None;
    refused(&binding, &unversioned, &listed(7), "at no recorded version");
}

#[test]
fn a_binding_is_checked_against_what_the_workbook_s_connections_read() {
    let workbook = synthetic();
    let check = |sources: serde_json::Value, expect: &[&str]| {
        let error = binding_of(sources)
            .check(&workbook)
            .unwrap_err()
            .to_string();
        for e in expect {
            assert!(error.contains(e), "expected `{e}` in {error}");
        }
    };
    check(
        serde_json::json!([{"dataSource": "federated.none",
            "tables": [{"source": "[Orders$]", "deltaTable": "orders"}]}]),
        &["the workbook has no data source `federated.none`"],
    );
    check(
        serde_json::json!([{"dataSource": "Parameters",
            "tables": [{"source": "[Orders$]", "deltaTable": "orders"}]}]),
        &["the parameters are not a data source to bind"],
    );
    check(
        serde_json::json!([{"dataSource": "federated.bare",
            "tables": [{"source": "[Bare$]", "deltaTable": "bare"}]}]),
        &["has no live connection with metadata records"],
    );
    check(
        serde_json::json!([{"dataSource": "federated.orders",
            "tables": [{"source": "[Returns$]", "deltaTable": "returns"}]}]),
        &[
            "data source `federated.orders` reads no table `[Returns$]`",
            "reads [Extract].[Orders$], which the binding does not bind",
        ],
    );
}

#[test]
fn the_bind_program_reads_each_table_at_its_listed_version_and_counts_the_columns_read() {
    let workbook = synthetic();
    let binding = binding_of(serde_json::json!([
        {"dataSource": "federated.orders",
         "tables": [{"source": "[Orders$]", "deltaTable": "orders",
                     "columns": {"Order ID": "order_id"}}]},
        {"dataSource": "federated.returns",
         "tables": [{"source": "[Returns$]", "deltaTable": "returns"}]},
    ]));
    let versions = vec![
        TableVersion::new("orders", 7, None),
        TableVersion::new("returns", 2, None),
    ];
    let located = binding.locate(&TableLayout::Flat).unwrap();
    let tables = binding.bind_tables(&workbook, &located, &versions);
    let plan = serde_json::to_value(&tables).unwrap();
    assert_eq!(
        plan,
        serde_json::json!([
            {"extract": "bound:federated.orders", "schema": "Extract", "table": "Orders$",
             "deltaTable": "orders", "version": 7,
             "columns": ["Region", "Category", "Sales", "order_id"]},
            {"extract": "bound:federated.returns", "schema": "Extract", "table": "Returns$",
             "deltaTable": "returns", "version": 2, "columns": ["Returned"]},
        ])
    );
    // The key covers the versions and the columns counted.
    let key = binding.input_key(&tables, &versions);
    assert_eq!(key, binding.input_key(&tables, &versions));
    let later = vec![
        TableVersion::new("orders", 8, None),
        TableVersion::new("returns", 2, None),
    ];
    assert_ne!(
        key,
        binding.input_key(&binding.bind_tables(&workbook, &located, &later), &later)
    );
    let fewer: Vec<_> = tables
        .iter()
        .cloned()
        .map(|t| t.counting(vec!["Region".to_owned()]))
        .collect();
    assert_ne!(key, binding.input_key(&fewer, &versions));
}

#[test]
fn no_model_table_is_named_like_a_bound_table() {
    let binding = orders_binding();
    let flat = TableLayout::Flat;
    let located = binding.locate(&flat).unwrap();
    assert!(
        Binding::refuse_overwrite(&located, &flat, ["orders_bind__orders_model", "other"]).is_ok()
    );
    let error = Binding::refuse_overwrite(&located, &flat, ["x", "ORDERS"])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(
            "model table `ORDERS` would be written over `orders`, a table the binding reads"
        ),
        "{error}"
    );
}

fn schemas(default_schema: &str) -> TableLayout {
    TableLayout::Schemas {
        default_schema: default_schema.to_owned(),
    }
}

/// A binding of the synthetic workbook's two sources, the second at `returns`.
fn binding_with_returns_at(returns: &str) -> Binding {
    binding_of(serde_json::json!([
        {"dataSource": "federated.orders",
         "tables": [{"source": "[Orders$]", "deltaTable": "orders"}]},
        {"dataSource": "federated.returns",
         "tables": [{"source": "[Returns$]", "deltaTable": returns}]},
    ]))
}

#[test]
fn a_bound_table_is_located_by_the_lakehouse_s_schemas() {
    let binding = binding_with_returns_at("sales.returns");
    // Without schemas, a schema cannot be named.
    let error = binding.locate(&TableLayout::Flat).unwrap_err().to_string();
    assert!(
        error.contains("`sales.returns` names a schema, and the lakehouse has no schemas"),
        "{error}"
    );
    // With schemas, an unqualified name is in the default schema, and a qualified one is read
    // under a plain name.
    let located = binding.locate(&schemas("dbo")).unwrap();
    let found: Vec<_> = located
        .iter()
        .map(|l| (l.delta_table.as_str(), l.name.as_str(), l.path.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            ("orders", "orders", "dbo/orders"),
            ("sales.returns", "sales__returns", "sales/returns"),
        ]
    );
    // `orders` and `dbo.orders` are one table where `dbo` is the default schema.
    let error = binding_with_returns_at("DBO.Orders")
        .locate(&schemas("dbo"))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("deltaTables `orders` and `DBO.Orders` are the same table"),
        "{error}"
    );
    assert!(
        binding_with_returns_at("DBO.Orders")
            .locate(&schemas("other"))
            .is_ok()
    );
}

#[test]
fn the_bind_program_reads_a_table_in_a_schema_at_its_path() {
    let workbook = synthetic();
    let binding = binding_with_returns_at("sales.returns");
    let versions = vec![
        TableVersion::new("orders", 7, None),
        TableVersion::new("sales__returns", 2, None),
    ];
    let located = binding.locate(&schemas("dbo")).unwrap();
    let tables = binding.bind_tables(&workbook, &located, &versions);
    assert_eq!(
        serde_json::to_value(&tables).unwrap(),
        serde_json::json!([
            {"extract": "bound:federated.orders", "schema": "Extract", "table": "Orders$",
             "deltaTable": "orders", "path": "dbo/orders", "version": 7,
             "columns": ["Region", "Category", "Sales", "Order ID"]},
            {"extract": "bound:federated.returns", "schema": "Extract", "table": "Returns$",
             "deltaTable": "sales__returns", "path": "sales/returns", "version": 2,
             "columns": ["Returned"]},
        ])
    );
    // A model table is written in the default schema: over a bound table there, not over one
    // of the same name in another schema.
    let error = Binding::refuse_overwrite(&located, &schemas("dbo"), ["Orders"])
        .unwrap_err()
        .to_string();
    assert!(error.contains("would be written over `orders`"), "{error}");
    assert!(Binding::refuse_overwrite(&located, &schemas("dbo"), ["returns"]).is_ok());
}
