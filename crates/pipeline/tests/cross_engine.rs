#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stderr,
    reason = "a live test reports progress and may panic"
)]
//! The live half of the cross-engine check: every case of `crates/plan/tests/xengine` is
//! evaluated by Spark (a physical column of the model table, written by the derive notebook)
//! and by DAX (a measure over the same row), in Fabric, and the two are compared cell by cell
//! with gate G1's rules: blank equals blank only, numbers within the gate's default tolerance,
//! text and dates exactly. The values are compared with the record in
//! `crates/plan/tests/fixtures/cross_engine_expected.json`, which the offline tests check
//! against; `RFM_XENGINE_RECORD=1` rewrites the record instead.
//!
//! ```text
//! cargo test -p rfm-pipeline --test cross_engine -- --ignored --nocapture
//! ```
//!
//! Needs the signed-in Azure CLI (or the `RFM_*` token variables) and a workspace:
//! `RFM_FABRIC_WORKSPACE_ID`, or `workspaceId` in `~/.rayfin-migrate/dev-environment.json`.
//! Writes, in the lakehouse `migrate data` uses by default (`rfm_slice_lakehouse`, or
//! `RFM_XENGINE_LAKEHOUSE`): the table `pe_xengine_input` and the model table
//! `pe_xengine_input_model` (notebooks `rfm_slice_derive_pe_xengine_input` and
//! `rfm_slice_derive_pe_xengine`), and the semantic model `rfm_slice_model_pe_xengine`. Run
//! output goes to `~/.rayfin-migrate/out/pe/xengine/`.

#[path = "../../plan/tests/xengine/mod.rs"]
mod xengine;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rfm_fabric::dax::{DaxQuery, DaxTransport, DaxValue, ExecuteQueriesTransport};
use rfm_fabric::notebook::DeriveTableSpec;
use rfm_fabric::stage::{self, DeriveOptions};
use rfm_fabric::{
    AzureCliTokenProvider, EnvTokenProvider, FabricClient, HttpClient, OneLakeClient,
    PowerBiClient, TokenProvider,
};
use rfm_ir::gates::Tolerance;
use serde_json::Value;

const MODEL_ID: &str = "pe_xengine";

fn lakehouse_name() -> String {
    std::env::var("RFM_XENGINE_LAKEHOUSE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "rfm_slice_lakehouse".to_owned())
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .expect("a home directory")
}

fn workspace_id() -> String {
    if let Some(id) = std::env::var("RFM_FABRIC_WORKSPACE_ID")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        return id;
    }
    let path = home().join(".rayfin-migrate").join("dev-environment.json");
    let text =
        std::fs::read_to_string(&path).expect("RFM_FABRIC_WORKSPACE_ID or the dev environment");
    let json: Value = serde_json::from_str(&text).expect("the dev environment is JSON");
    json["workspaceId"]
        .as_str()
        .expect("the dev environment has a workspaceId")
        .to_owned()
}

fn record_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../plan/tests/fixtures/cross_engine_expected.json")
}

fn progress(line: &str) {
    eprintln!("  {line}");
}

fn derive(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    ws: &str,
    model_id: &str,
    tables: Vec<DeriveTableSpec>,
) -> stage::DeriveReport {
    let mut options = DeriveOptions::new(ws, &lakehouse_name(), MODEL_ID, tables).expect("options");
    model_id.clone_into(&mut options.model_id);
    // The capacity is shared: a refused or queued job is retried.
    for attempt in 1..=5 {
        match stage::derive(fabric, onelake, &options, &mut |l| progress(l)) {
            Ok(report) => return report,
            Err(e) if attempt < 5 => {
                eprintln!("derive {model_id} failed ({e}); retrying in 60 s");
                std::thread::sleep(Duration::from_secs(60));
            }
            Err(e) => panic!("derive {model_id}: {e}"),
        }
    }
    unreachable!("the loop returns or panics")
}

/// Same value under gate G1's rules.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => Tolerance::default().accepts(
            x.as_f64().unwrap_or(f64::NAN),
            y.as_f64().unwrap_or(f64::NAN),
        ),
        _ => a == b,
    }
}

fn json(value: &DaxValue) -> Value {
    match value {
        DaxValue::Decimal(text) => text
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| Value::String(text.clone()), Value::Number),
        other => serde_json::to_value(other).expect("a DAX value serializes"),
    }
}

#[test]
#[ignore = "needs a Fabric workspace and a token; writes pe_xengine items"]
fn spark_and_dax_agree() {
    let ws = workspace_id();
    let env = EnvTokenProvider::new();
    let tokens: Arc<dyn TokenProvider> = if env.is_configured() {
        Arc::new(env)
    } else {
        Arc::new(AzureCliTokenProvider::new().expect("the Azure CLI is needed for tokens"))
    };
    let http = HttpClient::new(tokens);
    let fabric = FabricClient::new(http.clone());
    let onelake = OneLakeClient::new(http.clone(), &ws);
    let powerbi = PowerBiClient::new(http);
    let out = home()
        .join(".rayfin-migrate")
        .join("out")
        .join("pe")
        .join("xengine");
    std::fs::create_dir_all(&out).expect("the output directory");

    let lakehouse = fabric
        .find_item(&ws, "Lakehouse", &lakehouse_name())
        .expect("find the lakehouse")
        .expect("the lakehouse exists");

    let planning = xengine::planning();
    let plan = &planning.plan;
    let options =
        DeriveOptions::new(&ws, &lakehouse_name(), MODEL_ID, Vec::new()).expect("options");
    let name = format!("{}model_{MODEL_ID}", options.item_prefix);
    let item_id = if std::env::var("RFM_XENGINE_QUERY_ONLY").is_ok_and(|v| v == "1") {
        // Iterating on the comparison: query the model a previous run deployed.
        fabric
            .find_item(&ws, "SemanticModel", &name)
            .expect("find the model")
            .expect("a previous run deployed the model")
            .id
    } else {
        build(
            &fabric,
            &onelake,
            &powerbi,
            &ws,
            &lakehouse.id,
            plan,
            &name,
            &out,
        )
    };
    query_and_compare(powerbi, &ws, &item_id, plan, &out);
}

/// Writes the input and model tables, deploys the model and refreshes it until it reads them.
#[allow(clippy::too_many_arguments, reason = "a test helper")]
fn build(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    powerbi: &PowerBiClient,
    ws: &str,
    lakehouse_id: &str,
    plan: &rfm_ir::plan::DataPlan,
    name: &str,
    out: &Path,
) -> String {
    // 1. The input rows. The derive notebook registers a source table; the statement reads
    //    none, so any existing table serves (it is only counted).
    let design_tables: Vec<_> = plan
        .designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).expect("derive SQL"))
        .collect();
    let existing = fabric
        .list_lakehouse_tables(ws, lakehouse_id)
        .expect("list the lakehouse tables");
    let any = existing
        .iter()
        .map(|t| t.name.clone())
        .find(|n| n == xengine::INPUT_TABLE)
        .or_else(|| existing.first().map(|t| t.name.clone()))
        .expect("the lakehouse has a table");
    // Each data source of a fiscal year start reads its own copy of the input rows.
    let mut inputs: Vec<String> = design_tables
        .iter()
        .map(|t| t.source_table.clone())
        .collect();
    inputs.sort();
    inputs.dedup();
    eprintln!("write {}", inputs.join(", "));
    let report = derive(
        fabric,
        onelake,
        ws,
        "pe_xengine_input",
        inputs
            .iter()
            .map(|input| {
                DeriveTableSpec::new(
                    input.clone(),
                    any.clone(),
                    input.clone(),
                    xengine::input_sql(),
                )
            })
            .collect(),
    );
    std::fs::write(
        out.join("derive-input.json"),
        serde_json::to_vec_pretty(&report).expect("json"),
    )
    .expect("write the report");
    assert!(
        report.tables.len() == inputs.len()
            && report
                .tables
                .iter()
                .all(|t| t.status == "succeeded" && t.rows == Some(xengine::ROWS.len() as u64)),
        "the input tables were not written: {:?}",
        report.problems
    );

    // 2. The model table: the Spark form of every case.
    eprintln!("derive the model table");
    let tables: Vec<DeriveTableSpec> = design_tables
        .iter()
        .map(|t| {
            std::fs::write(out.join(format!("{}.sql", t.delta_table)), &t.sql).expect("write");
            DeriveTableSpec::new(
                t.table.clone(),
                t.source_table.clone(),
                t.delta_table.clone(),
                t.sql.clone(),
            )
        })
        .collect();
    let report = derive(fabric, onelake, ws, MODEL_ID, tables);
    std::fs::write(
        out.join("derive.json"),
        serde_json::to_vec_pretty(&report).expect("json"),
    )
    .expect("write the report");
    assert!(
        report.passed,
        "the model table was not written: {:?} {:?}",
        report.problems,
        report.tables.iter().map(|t| &t.error).collect::<Vec<_>>()
    );

    // 3. The model.
    let spec = rfm_pipeline::spec_from_plan(
        plan,
        name,
        rfm_fabric::model::DEFAULT_CULTURE,
        rfm_model::DirectLakeSource {
            workspace_id: ws.to_owned(),
            lakehouse_id: lakehouse_id.to_owned(),
        },
    )
    .expect("the model spec");
    let files = rfm_model::write_tmdl(&spec).expect("TMDL");
    let definition = rfm_fabric::model::definition(&files);
    eprintln!("deploy {name}");
    let deployed = rfm_fabric::model::deploy(fabric, powerbi, ws, name, &definition, false)
        .expect("deploy the model");
    let mut refreshed = false;
    for attempt in 1..=20 {
        match powerbi.refresh(ws, &deployed.item_id) {
            Ok(_) => {
                refreshed = true;
                break;
            }
            Err(e) => {
                eprintln!("refresh attempt {attempt}: {e}; retrying in 30 s");
                std::thread::sleep(Duration::from_secs(30));
            }
        }
    }
    assert!(refreshed, "the model never became readable");
    deployed.item_id
}

/// Runs one query per case, compares the two forms and checks or writes the record.
fn query_and_compare(
    powerbi: PowerBiClient,
    ws: &str,
    item_id: &str,
    plan: &rfm_ir::plan::DataPlan,
    out: &Path,
) {
    // 4. One query per case; 5. compare.
    let transport = ExecuteQueriesTransport::new(powerbi, ws, item_id);
    let mut observed: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    let mut disagreements: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut failures: BTreeMap<String, String> = BTreeMap::new();
    let cases = xengine::all_cases();
    for case in &cases {
        let ws_plan = plan
            .worksheets
            .iter()
            .find(|w| w.name == case.key)
            .expect("a worksheet per case");
        let query = ws_plan.query.as_ref().expect("every case plans");
        let text = rfm_plan::dax::query(query).expect("DAX");
        let result = match transport.execute(&DaxQuery::new(text)) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{}: {e}", case.key);
                failures.insert(case.key.to_owned(), e.to_string());
                continue;
            }
        };
        let column = |name: &str| {
            result
                .columns
                .iter()
                .position(|c| c.name == format!("[{name}]"))
                .unwrap_or_else(|| panic!("{}: no column {name}", case.key))
        };
        let (id, dax) = (column(case.by), column(&xengine::dax_caption(case.key)));
        // Identical Spark forms share one column (`WEEK(d)` and `DATEPART('week', d)`), so the
        // Spark column is found by its suffix; a case that only reads a column has no Spark
        // form, and the column read is the one other column of the result.
        let spark = result
            .columns
            .iter()
            .position(|c| c.name.ends_with(" spark]"))
            .or_else(|| (0..result.columns.len()).find(|&i| i != id && i != dax))
            .unwrap_or_else(|| panic!("{}: no Spark column", case.key));
        let mut values = BTreeMap::new();
        for row in &result.rows {
            let key = json(&row[id]).to_string();
            let (s, d) = (json(&row[spark]), json(&row[dax]));
            if !same(&s, &d) {
                disagreements
                    .entry(case.key.to_owned())
                    .or_default()
                    .push(format!("Id {key}: spark {s}, dax {d}"));
            }
            values.insert(key, s);
        }
        assert_eq!(
            values.len(),
            case.rows(),
            "{}: one result row per input row or group",
            case.key
        );
        observed.insert(case.key.to_owned(), values);
    }
    let summary = serde_json::json!({
        "cases": cases.len(),
        "agree": cases.len() - disagreements.len() - failures.len(),
        "disagree": disagreements,
        "failed": failures,
    });
    std::fs::write(
        out.join("results.json"),
        serde_json::to_vec_pretty(&summary).expect("json"),
    )
    .expect("write the results");
    std::fs::write(
        out.join("observed.json"),
        serde_json::to_vec_pretty(&observed).expect("json"),
    )
    .expect("write the observed values");
    eprintln!("{summary:#}");

    // 6. The record.
    let path = record_path();
    if std::env::var("RFM_XENGINE_RECORD").is_ok_and(|v| v == "1") {
        let mut text = serde_json::to_string_pretty(&observed).expect("json");
        text.push('\n');
        std::fs::write(&path, text).expect("write the record");
        eprintln!("recorded {}", path.display());
    } else {
        let text = std::fs::read_to_string(&path).expect("the record exists");
        let record: BTreeMap<String, BTreeMap<String, Value>> =
            serde_json::from_str(&text).expect("the record is JSON");
        let mut changed = Vec::new();
        for (key, values) in &observed {
            let expected = record.get(key);
            for (id, value) in values {
                let want = expected.and_then(|e| e.get(id));
                if !want.is_some_and(|w| same(w, value)) {
                    changed.push(format!(
                        "{key} Id {id}: recorded {want:?}, observed {value}"
                    ));
                }
            }
        }
        assert!(
            changed.is_empty(),
            "values differ from the record:\n{}",
            changed.join("\n")
        );
    }
    assert!(failures.is_empty(), "queries failed: {failures:?}");
    assert!(
        disagreements.is_empty(),
        "Spark and DAX disagree: {disagreements:#?}"
    );
}
