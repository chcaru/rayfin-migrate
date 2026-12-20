#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stderr,
    reason = "a live test reports progress and may panic"
)]
//! Dates the semantic model cannot hold, live (`docs/spikes/functions.md`, "Dates the engine
//! refuses"). Reads the staged table of the conformance workbook `Dates` (eight rows: the
//! sentinels `0001-01-01`, `1753-01-01`, the day before the model's first day, its first day,
//! `1900-01-01`, a leap day, a null and `9999-12-31`, each as a date and as a date-time), which
//! `fabric stage` writes as `pe_sentinel_extract`:
//!
//! ```text
//! rayfin-migrate fabric stage Dates.twbx --lakehouse rfm_slice_lakehouse --staging-id pe_sentinel
//! cargo test -p rfm-pipeline --test sentinel_dates -- --ignored --nocapture
//! ```
//!
//! 1. **Raw**: a model over the dates as staged, unclamped. Records whether the refresh and
//!    each probe query succeed, and the error text where they do not; asserts nothing about
//!    them (this is the finding).
//! 2. **Planned**: the planner's derive statement (dates the model cannot hold written as null
//!    and counted) and the planner's queries. Asserts the refresh and every query succeed, the
//!    count is three per column, and the rows are kept.
//!
//! Writes `pe_sentinel_raw` and `pe_sentinel_model` and the models `rfm_slice_model_pe_sentinel_raw`
//! and `rfm_slice_model_pe_sentinel`; output goes to `~/.rayfin-migrate/out/pe/sentinel/`.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rfm_fabric::dax::{DaxQuery, DaxTransport, DaxValue, ExecuteQueriesTransport};
use rfm_fabric::notebook::DeriveTableSpec;
use rfm_fabric::stage::{self, DeriveOptions};
use rfm_fabric::{
    AzureCliTokenProvider, EnvTokenProvider, FabricClient, HttpClient, OneLakeClient,
    PowerBiClient, TokenProvider,
};
use rfm_model::{ColumnSpec, DataType, DirectLakeSource, ModelSpec, TableSpec};
use rfm_plan::{Clock, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};
use rfm_testkit::conformance::{Format, siblings};
use serde_json::{Value, json};

const LAKEHOUSE: &str = "rfm_slice_lakehouse";
const STAGED: &str = "pe_sentinel_extract";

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

struct Live {
    ws: String,
    lakehouse_id: String,
    fabric: FabricClient,
    onelake: OneLakeClient,
    powerbi: PowerBiClient,
}

impl Live {
    fn derive(&self, model_id: &str, tables: Vec<DeriveTableSpec>) -> stage::DeriveReport {
        let options = DeriveOptions::new(&self.ws, LAKEHOUSE, model_id, tables).expect("options");
        for attempt in 1..=5 {
            match stage::derive(&self.fabric, &self.onelake, &options, &mut |l| {
                eprintln!("  {l}");
            }) {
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

    /// Deploys the model and refreshes it: the item id and the refresh's last error, if it
    /// never succeeded.
    fn deploy(&self, spec: &ModelSpec) -> (String, Option<String>) {
        let files = rfm_model::write_tmdl(spec).expect("TMDL");
        let definition = rfm_fabric::model::definition(&files);
        eprintln!("deploy {}", spec.name);
        let deployed = rfm_fabric::model::deploy(
            &self.fabric,
            &self.powerbi,
            &self.ws,
            &spec.name,
            &definition,
            false,
        )
        .expect("deploy the model");
        let mut last = None;
        for attempt in 1..=6 {
            match self.powerbi.refresh(&self.ws, &deployed.item_id) {
                Ok(_) => return (deployed.item_id, None),
                Err(e) => {
                    eprintln!("refresh attempt {attempt}: {e}; retrying in 30 s");
                    last = Some(e.to_string());
                    std::thread::sleep(Duration::from_secs(30));
                }
            }
        }
        (deployed.item_id, last)
    }

    fn query(&self, item_id: &str, text: &str) -> Value {
        let transport = ExecuteQueriesTransport::new(self.powerbi.clone(), &self.ws, item_id);
        match transport.execute(&DaxQuery::new(text.to_owned())) {
            Ok(result) => {
                let names: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
                let rows: Vec<Value> = result
                    .rows
                    .iter()
                    .map(|row| {
                        Value::Object(
                            names
                                .iter()
                                .zip(row)
                                .map(|(n, v)| ((*n).to_owned(), cell(v)))
                                .collect(),
                        )
                    })
                    .collect();
                json!({ "ok": rows })
            }
            Err(e) => json!({ "error": e.to_string() }),
        }
    }
}

fn cell(value: &DaxValue) -> Value {
    serde_json::to_value(value).expect("a DAX value serializes")
}

/// The probes of phase 1, over a table `S` with columns `Id`, `D` (from a Spark date) and `T`
/// (from a Spark timestamp).
const PROBES: &[(&str, &str)] = &[
    ("every row", "EVALUATE 'S' ORDER BY 'S'[Id]"),
    ("count", "EVALUATE ROW(\"n\", COUNTROWS('S'))"),
    ("sum of a number", "EVALUATE ROW(\"s\", SUM('S'[Id]))"),
    (
        "the rows held, by Id",
        "EVALUATE CALCULATETABLE('S', 'S'[Id] >= 4) ORDER BY 'S'[Id]",
    ),
    (
        "the rows held, by date",
        "EVALUATE FILTER('S', 'S'[D] >= DATE(1900, 1, 1)) ORDER BY 'S'[Id]",
    ),
    ("first day", "EVALUATE FILTER('S', 'S'[Id] = 4)"),
    ("the day before", "EVALUATE FILTER('S', 'S'[Id] = 3)"),
    ("min of a date", "EVALUATE ROW(\"m\", MIN('S'[D]))"),
    (
        "min of a date, filtered",
        "EVALUATE ROW(\"m\", CALCULATE(MIN('S'[D]), 'S'[Id] >= 4))",
    ),
    (
        "year per row",
        "EVALUATE SELECTCOLUMNS('S', \"Id\", 'S'[Id], \"y\", YEAR('S'[D])) ORDER BY [Id]",
    ),
    (
        "date-time against date",
        "EVALUATE SELECTCOLUMNS('S', \"Id\", 'S'[Id], \"ge\", 'S'[T] >= 'S'[D]) ORDER BY [Id]",
    ),
    (
        "date as text",
        "EVALUATE SELECTCOLUMNS('S', \"Id\", 'S'[Id], \"d\", FORMAT('S'[D], \"yyyy-MM-dd\")) \
         ORDER BY [Id]",
    ),
    (
        "group by date, counted",
        "EVALUATE SUMMARIZECOLUMNS('S'[D], \"n\", COUNTROWS('S'))",
    ),
];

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

#[test]
#[ignore = "needs a Fabric workspace, a token and the staged Dates workbook; writes pe_sentinel items"]
fn a_date_the_model_cannot_hold_is_null_and_counted() {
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
        .join("sentinel");
    std::fs::create_dir_all(&out).expect("the output directory");
    let lakehouse = fabric
        .find_item(&ws, "Lakehouse", LAKEHOUSE)
        .expect("find the lakehouse")
        .expect("the lakehouse exists");
    let live = Live {
        ws: ws.clone(),
        lakehouse_id: lakehouse.id.clone(),
        fabric,
        onelake,
        powerbi,
    };
    let source = || DirectLakeSource {
        workspace_id: ws.clone(),
        lakehouse_id: live.lakehouse_id.clone(),
    };
    let prefix = DeriveOptions::new(&ws, LAKEHOUSE, "pe_sentinel", Vec::new())
        .expect("options")
        .item_prefix;
    let mut findings = serde_json::Map::new();

    // 1. Raw.
    let raw = live.derive(
        "pe_sentinel_raw",
        vec![DeriveTableSpec::new(
            "S".to_owned(),
            STAGED.to_owned(),
            "pe_sentinel_raw".to_owned(),
            format!("SELECT CAST(`id` AS BIGINT) AS `id`, `d`, `t` FROM `{STAGED}`"),
        )],
    );
    assert!(
        raw.passed,
        "the raw table was not written: {:?}",
        raw.problems
    );
    let spec = ModelSpec {
        name: format!("{prefix}model_pe_sentinel_raw"),
        culture: rfm_fabric::model::DEFAULT_CULTURE.to_owned(),
        collation: None,
        source: source(),
        tables: vec![TableSpec {
            name: "S".to_owned(),
            entity_name: "pe_sentinel_raw".to_owned(),
            schema_name: None,
            columns: vec![
                column("Id", "id", DataType::Int64),
                column("D", "d", DataType::DateTime),
                column("T", "t", DataType::DateTime),
            ],
        }],
        relationships: Vec::new(),
    };
    let (raw_id, refresh) = live.deploy(&spec);
    let started = Instant::now();
    let _ = live.query(&raw_id, "EVALUATE ROW(\"x\", 1)");
    eprintln!("a trivial query took {:?}", started.elapsed());
    let mut probes = serde_json::Map::new();
    for (name, text) in PROBES {
        let result = live.query(&raw_id, text);
        eprintln!("raw {name}: {result}");
        probes.insert(
            (*name).to_owned(),
            json!({ "query": text, "result": result }),
        );
    }
    findings.insert(
        "raw".to_owned(),
        json!({ "refreshError": refresh, "probes": probes }),
    );

    // 2. Planned.
    let xml = siblings::workbook_xml(&siblings::DATES, &Format::default());
    let raw_workbook =
        read(Cursor::new(xml.as_bytes()), "Dates.twb", &Limits::default()).expect("reads");
    let workbook = extract(&raw_workbook).expect("extracts").workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let mut planned = plan(
        &resolution.model,
        &names,
        &PlanOptions {
            clock: Clock::parse_rfc3339("2026-01-15T12:00:00Z"),
            ..PlanOptions::default()
        },
    )
    .plan;
    for design in &mut planned.designs {
        for table in &mut design.tables {
            STAGED.clone_into(&mut table.source_table);
            "pe_sentinel_model".clone_into(&mut table.delta_table);
        }
    }
    let tables: Vec<_> = planned
        .designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).expect("derive SQL"))
        .collect();
    assert_eq!(tables.len(), 1, "one model table");
    let table = &tables[0];
    std::fs::write(out.join("derive.sql"), &table.sql).expect("write");
    let report = live.derive(
        "pe_sentinel",
        vec![
            DeriveTableSpec::new(
                table.table.clone(),
                table.source_table.clone(),
                table.delta_table.clone(),
                table.sql.clone(),
            )
            .counting_unheld(table.unheld_sql.clone()),
        ],
    );
    std::fs::write(
        out.join("derive.json"),
        serde_json::to_vec_pretty(&report).expect("json"),
    )
    .expect("write the report");
    assert!(
        report.passed,
        "the model table was not written: {:?}",
        report.problems
    );
    let unheld = &report.tables[0].unheld_dates;
    let spec = rfm_pipeline::spec_from_plan(
        &planned,
        &format!("{prefix}model_pe_sentinel"),
        rfm_fabric::model::DEFAULT_CULTURE,
        source(),
    )
    .expect("the model spec");
    let (item_id, refresh) = live.deploy(&spec);
    let mut queries = serde_json::Map::new();
    for worksheet in &planned.worksheets {
        let query = worksheet.query.as_ref().expect("every worksheet plans");
        let text = rfm_plan::dax::query(query).expect("DAX");
        let result = live.query(&item_id, &text);
        eprintln!("planned {}: {result}", worksheet.name);
        queries.insert(worksheet.name.clone(), result);
    }
    findings.insert(
        "planned".to_owned(),
        json!({ "refreshError": refresh, "unheldDates": unheld, "queries": queries }),
    );
    std::fs::write(
        out.join("findings.json"),
        serde_json::to_vec_pretty(&Value::Object(findings)).expect("json"),
    )
    .expect("write the findings");

    assert_eq!(refresh, None, "the planned model refreshes");
    assert_eq!(
        unheld,
        &BTreeMap::from([("d".to_owned(), 3), ("t".to_owned(), 3)]),
        "three dates of each column are outside the model's range"
    );
    for (name, result) in &queries {
        let rows = result["ok"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: {result}"));
        assert!(!rows.is_empty(), "{name}: no rows");
    }
    let values = queries["Sentinel values"]["ok"].as_array().expect("rows");
    assert_eq!(values.len(), 8, "every row is kept");
}
