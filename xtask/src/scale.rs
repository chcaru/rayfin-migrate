//! `cargo xtask scale ...`: the scale fixture, for benchmarking the query forms and the model's
//! physical design on tables of 1M to 300M rows ([record](../../docs/spikes/scale.md)).
//!
//! - `generate` runs `xtask/scale/generate.py` as a notebook: it writes the fact table
//!   `rfm_scale_<size>` (controlled cardinalities, nulls and skew; no sample content) and the
//!   product dimension `rfm_scale_product`, then records a staging result under the staging id
//!   `scale_<size>` (and `scale_<size>_rel` for the relationship), as if the workbook
//!   `xtask/scale/scale.twb` had been staged onto those tables.
//! - `run` runs `migrate data` on that staging id (`prestaged`: the planner, the real derive step
//!   and the real model), then times every generated query and the hand-written queries in
//!   `xtask/scale/queries` cold and warm, with the request floor measured in the same sitting.
//!   Its first run on a size computes the fixture's statistics (one read-only Spark job; they
//!   are then current for that staging id until it is generated again).
//! - `levers` writes copies of the fact table (`--size`) with one physical lever changed, builds
//!   a model over each, and times the same queries (`xtask/scale/levers`) on each.
//! - `collation` probes the model's text collation on a small table of case variants.
//! - `case-variants` reads the shared staged copies' statistics (`cargo xtask corpus stats`) and
//!   says which worksheets planned without a Lakehouse the `caseVariants` rule (or
//!   `statistics:missing`) blocks on the staged copy.
//!
//! The capacity is shared: everything runs one request at a time. A trivial query (the floor) is
//! timed before the run and every few queries; when it is far above the quiet floor, or any
//! request is refused with a 429, the run pauses (15 minutes by default), discards what it timed
//! since the last quiet floor and times it again, and stops after three pauses, keeping what it
//! measured.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use rfm_fabric::dax::{DaxError, DaxQuery, ExecuteQueriesTransport};
use rfm_fabric::powerbi::RefreshType;
use rfm_fabric::{FabricClient, HttpClient, OneLakeClient, PollPolicy, PowerBiClient, RetryPolicy};
use rfm_pipeline::{Clients, MigrateOptions};
use serde::Serialize;
use serde_json::{Value, json};

mod burst;
mod case_variants;
mod collation;
pub use burst::{BurstArgs, burst};
pub use case_variants::{CaseVariantsArgs, case_variants};
pub use collation::{CollationArgs, collation};

const PROGRAM: &str = include_str!("../scale/generate.py");
const WORKBOOK: &str = "xtask/scale/scale.twb";
const VIEW_URL: &str = "https://example.invalid/views/scale/Board";
const PRODUCT_TABLE: &str = "rfm_scale_product";
const NOTEBOOK: &str = "rfm_slice_scale_generate";

/// The arguments every subcommand shares.
#[derive(Debug, clap::Args)]
pub struct Common {
    /// The workspace id; default from RFM_FABRIC_WORKSPACE_ID or the dev environment file.
    #[arg(long)]
    workspace: Option<String>,
    /// The lakehouse the tables are written to.
    #[arg(long, default_value = "rfm_slice_lakehouse")]
    lakehouse: String,
    /// Where to write the results. Default: `target/rfm-scale`.
    #[arg(long)]
    out: Option<PathBuf>,
}

/// What `scale generate` is asked to do.
#[derive(Debug, clap::Args)]
pub struct GenerateArgs {
    #[command(flatten)]
    common: Common,
    /// The fact table sizes: `1m`, `10m`, `100m`, `300m`; repeat for several.
    #[arg(long = "size", required = true)]
    sizes: Vec<String>,
    /// How long to wait for the notebook job, in minutes.
    #[arg(long, default_value_t = 180)]
    timeout_minutes: u64,
    /// Only record the staging results, for tables already written.
    #[arg(long)]
    record_only: bool,
}

/// What `scale run` is asked to do.
#[derive(Debug, clap::Args)]
pub struct RunArgs {
    #[command(flatten)]
    common: Common,
    /// The fact table size.
    #[arg(long)]
    size: String,
    /// The model id prefix: the model id is `<prefix>_<size>` (`<prefix>_<size>r` for the
    /// relationship).
    #[arg(long, default_value = "pm_scale")]
    model_prefix: String,
    /// Time only these worksheets (generated) or queries (hand-written, by file stem); repeat.
    #[arg(long = "only")]
    only: Vec<String>,
    /// Do not time queries whose name starts with this; repeat. A query named by `--keep` is
    /// timed all the same.
    #[arg(long = "skip-prefix")]
    skip_prefix: Vec<String>,
    /// Time this query even when a `--skip-prefix` matches it; repeat.
    #[arg(long = "keep")]
    keep: Vec<String>,
    /// Warm runs per query.
    #[arg(long, default_value_t = 9)]
    warm_runs: usize,
    /// Skip the cold run (the clear-values refresh before each query).
    #[arg(long)]
    no_cold: bool,
    /// Skip `migrate data`: time the queries of an earlier run in the output directory.
    #[arg(long)]
    no_migrate: bool,
    /// The time limit of one DAX query, in seconds.
    #[arg(long, default_value_t = 120)]
    query_limit: u64,
    /// How long to wait for the derive notebook job, in minutes.
    #[arg(long, default_value_t = 180)]
    derive_minutes: u64,
    /// Run the relationship (R1) model instead of the one-table model.
    #[arg(long)]
    relationship: bool,
    /// Also time one request of the first N statements of the plan's first request, against
    /// the same statements sent one per request, 3 in flight (`executeDaxQueries`).
    #[arg(long)]
    request_statements: Option<usize>,
    #[command(flatten)]
    courtesy: Courtesy,
}

/// One timed query.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timed {
    pub name: String,
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cold_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_ms: Option<u64>,
    pub warm_ms: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub median_warm_ms: Option<u64>,
    pub floor_ms: u64,
    /// Times it was timed in a block a busy floor (or a 429) closed: those timings were
    /// dropped as contaminated, and these are from a later, quiet block.
    #[serde(skip_serializing_if = "is_zero")]
    pub contaminated: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &usize) -> bool {
    *n == 0
}

pub fn rows_of(size: &str) -> anyhow::Result<u64> {
    let digits = size
        .strip_suffix('m')
        .with_context(|| format!("a size is a number of millions such as `10m`, not `{size}`"))?;
    let millions: u64 = digits
        .parse()
        .with_context(|| format!("a size is a number of millions such as `10m`, not `{size}`"))?;
    if millions == 0 || millions > 1000 {
        bail!("a size is between 1m and 1000m");
    }
    Ok(millions * 1_000_000)
}

fn fact_table(size: &str) -> String {
    format!("rfm_scale_{size}")
}

fn out_dir(common: &Common) -> PathBuf {
    common.out.clone().unwrap_or_else(|| {
        rfm_testkit::workspace_root()
            .join("target")
            .join("rfm-scale")
    })
}

struct Session {
    workspace_id: String,
    lakehouse_id: String,
    clients: Clients,
    /// The client every timed query goes through. It never retries: the shared client sleeps
    /// through a throttled (429) answer for its `Retry-After` and tries again, which would put
    /// the capacity's throttling into a measurement as a long "query" and hide it from the
    /// harness, which must stop when the capacity is busy.
    timing: PowerBiClient,
}

fn session(common: &Common) -> anyhow::Result<Session> {
    let workspace_id = rfm_fabric::environment::workspace_id(common.workspace.as_deref())?;
    let http = HttpClient::new(
        rfm_fabric::environment::token_provider().context("cannot use the Azure CLI for tokens")?,
    );
    let timing = PowerBiClient::new(http.clone().with_retry(RetryPolicy {
        max_retries: 0,
        ..RetryPolicy::default()
    }));
    let clients = Clients {
        fabric: FabricClient::new(http.clone()),
        onelake: OneLakeClient::new(http.clone(), &workspace_id),
        powerbi: PowerBiClient::new(http),
    };
    let lakehouse_id = clients
        .fabric
        .find_item(&workspace_id, "Lakehouse", &common.lakehouse)?
        .with_context(|| format!("there is no lakehouse `{}`", common.lakehouse))?
        .id;
    Ok(Session {
        workspace_id,
        lakehouse_id,
        clients,
        timing,
    })
}

/// Runs the generator notebook with this configuration and returns its result document.
fn run_program(
    s: &Session,
    mut config: Value,
    label: &str,
    timeout: Duration,
) -> anyhow::Result<Value> {
    let run_id = format!(
        "{label}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default()
    );
    let result_path = format!("Files/rfm/scale/{run_id}.json");
    config["workspaceId"] = json!(s.workspace_id);
    config["lakehouseId"] = json!(s.lakehouse_id);
    config["resultPath"] = json!(result_path);
    config["runId"] = json!(run_id);
    let definition = rfm_fabric::notebook::program_definition(
        "rayfin-migrate scale fixture",
        serde_json::to_string_pretty(&config)?.as_bytes(),
        PROGRAM,
    )?;
    let (item, _) = s.clients.fabric.ensure_item(
        &s.workspace_id,
        "Notebook",
        NOTEBOOK,
        Some("rayfin-migrate scale fixture generator"),
        &definition,
    )?;
    let started = Instant::now();
    eprintln!("scale: run the generator ({label})");
    let run = s.clients.fabric.run_notebook_to_end(
        &s.workspace_id,
        &item.id,
        timeout,
        "the scale generator job",
        &mut |line| eprintln!("scale: {line}"),
    )?;
    let job = match run.outcome {
        Ok(_) => "succeeded".to_owned(),
        Err(error) => format!("{error}"),
    };
    eprintln!(
        "scale: generator job {job} in {:.0} s",
        started.elapsed().as_secs_f64()
    );
    let bytes = s
        .clients
        .onelake
        .read(&s.lakehouse_id, &result_path)?
        .with_context(|| format!("the generator wrote no {result_path} (job: {job})"))?;
    let mut result: Value = serde_json::from_slice(&bytes)?;
    result["clientSeconds"] = json!(started.elapsed().as_secs_f64());
    if result["status"] != "succeeded" {
        bail!(
            "the generator failed: {}",
            serde_json::to_string_pretty(&result)?
        );
    }
    Ok(result)
}

/// `scale generate`.
pub fn generate(args: &GenerateArgs) -> anyhow::Result<()> {
    let s = session(&args.common)?;
    let out = out_dir(&args.common);
    std::fs::create_dir_all(&out)?;
    let mut tables = vec![json!({"table": PRODUCT_TABLE, "kind": "product"})];
    for size in &args.sizes {
        let rows = rows_of(size)?;
        tables.push(json!({
            "table": fact_table(size),
            "kind": "fact",
            "rows": rows,
            "partitions": (rows / 2_000_000).clamp(1, 200),
        }));
    }
    if !args.record_only {
        let result = run_program(
            &s,
            json!({ "tables": tables }),
            "generate",
            Duration::from_secs(args.timeout_minutes * 60),
        )?;
        let path = out.join(format!("generate-{}.json", args.sizes.join("-")));
        std::fs::write(&path, serde_json::to_vec_pretty(&result)?)?;
        eprintln!("scale: wrote {}", path.display());
    }
    for size in &args.sizes {
        let rows = rows_of(size)?;
        for (staging_id, result) in [
            (format!("scale_{size}"), staging_result(size, rows, false)),
            (
                format!("scale_{size}_rel"),
                staging_result(size, rows, true),
            ),
        ] {
            let mut result = result;
            result["stagingId"] = json!(staging_id);
            // The derive step and the deployment marker are keyed on the staging run.
            result["runId"] = json!(format!("{staging_id}-synthetic"));
            let path = format!("Files/rfm/staging/{staging_id}/g0.json");
            s.clients.onelake.upload_bytes(
                &s.lakehouse_id,
                &path,
                &serde_json::to_vec_pretty(&result)?,
            )?;
            eprintln!("scale: recorded {path}");
        }
    }
    Ok(())
}

/// A staging result for the scale workbook over the generated tables: the one-table data source
/// (`scale.hyper`) or the two related tables (`rel.hyper`).
fn staging_result(size: &str, rows: u64, relationship: bool) -> Value {
    let column = |name: &str, hyper: &str, delta: &str, delta_type: &str| {
        json!({"name": name, "hyperType": hyper, "nullable": true, "mapping": "exact",
               "deltaName": delta, "deltaType": delta_type})
    };
    let table = |asset: &str, table: &str, delta: &str, rows: u64, columns: Vec<Value>| {
        json!({"extract": asset, "schema": "Extract", "table": table, "status": "succeeded",
               "deltaTable": delta, "columns": columns,
               "deltaStats": {"rowCount": rows, "rowChecksum": "synthetic", "columns": []}})
    };
    let fact = fact_table(size);
    let tables = if relationship {
        vec![
            table(
                "Data/Extracts/rel.hyper",
                "Sales_0A1B",
                &fact,
                rows,
                vec![
                    column("Product Key", "BIGINT", "product_key", "long"),
                    column("Amount", "DOUBLE PRECISION", "amount", "double"),
                ],
            ),
            table(
                "Data/Extracts/rel.hyper",
                "Products_2C3D",
                PRODUCT_TABLE,
                10_000,
                vec![
                    column("Product Key", "BIGINT", "product_key", "long"),
                    column("Department", "TEXT", "department", "string"),
                    column("Brand", "TEXT", "brand", "string"),
                ],
            ),
        ]
    } else {
        vec![table(
            "Data/Extracts/scale.hyper",
            "Extract",
            &fact,
            rows,
            vec![
                column("Area", "TEXT", "region", "string"),
                column("Channel", "TEXT", "channel", "string"),
                column("Client", "TEXT", "product", "string"),
                column("Customer", "TEXT", "customer", "string"),
                column("Line", "TEXT", "category", "string"),
                column("Amount", "DOUBLE PRECISION", "amount", "double"),
                column("Units", "BIGINT", "quantity", "long"),
                column("Rating", "DOUBLE PRECISION", "discount", "double"),
                column("Sold On", "DATE", "sold_on", "date"),
                column("Sold At", "TIMESTAMP", "sold_at", "timestamp"),
                column("Date Key", "BIGINT", "date_key", "integer"),
                column("Customer Key", "BIGINT", "customer_key", "long"),
                column("Returned", "BOOLEAN", "returned", "boolean"),
            ],
        )]
    };
    json!({"schemaVersion": 1, "stagingId": "", "status": "succeeded",
           "environment": {"synthetic": "cargo xtask scale generate"}, "tables": tables})
}

/// A capture with no data: the scale workbook was never published, so G1 is not evaluable and
/// the run only builds the model and times the queries.
fn synthetic_capture() -> Value {
    json!({
        "schemaVersion": 1,
        "source": {"viewUrl": VIEW_URL, "workbook": "scale", "initialSheet": "Board",
                   "publishedSheets": [], "viewport": {"width": 1000, "height": 800}},
        "provenance": {"capturedAt": "1970-01-01T00:00:00Z",
                       "browser": {"name": "none", "version": "none", "userAgent": "none"},
                       "harnessVersion": "none", "embeddingApi": "none"},
        "timings": {"firstInteractiveMs": 0, "loadAttempts": 0, "totalMs": 0},
        "parameters": [],
        "scenarios": [{"id": "default", "steps": [],
                       "state": {"activeSheet": "Board", "parameters": [], "selections": [],
                                 "filters": []},
                       "sheets": [], "timings": {"totalMs": 0}}],
    })
}

/// `scale run`.
pub fn run(args: &RunArgs) -> anyhow::Result<()> {
    let rows = rows_of(&args.size)?;
    let s = session(&args.common)?;
    let suffix = if args.relationship { "r" } else { "" };
    let model_id = format!("{}_{}{suffix}", args.model_prefix, args.size);
    let staging_id = if args.relationship {
        format!("scale_{}_rel", args.size)
    } else {
        format!("scale_{}", args.size)
    };
    let out = out_dir(&args.common).join(&model_id);
    std::fs::create_dir_all(&out)?;
    let capture = out.join("capture.json");
    std::fs::write(&capture, serde_json::to_vec_pretty(&synthetic_capture())?)?;
    let workbook = rfm_testkit::workspace_root().join(WORKBOOK);
    let mut options = MigrateOptions::new(
        workbook,
        VIEW_URL.to_owned(),
        staging_id,
        out.join("migrate"),
        s.workspace_id.clone(),
        args.common.lakehouse.clone(),
    )?;
    options.set_model_id(&model_id)?;
    options.capture = Some(capture);
    options.prestaged = true;
    options.allow_staging = false;
    options.warm_runs = 0;
    options.query_limit = Duration::from_secs(args.query_limit);
    options.derive_timeout = Some(Duration::from_secs(args.derive_minutes * 60));
    options.experiments.relationships = args.relationship;
    if args.relationship {
        options.worksheets = vec!["SC Across Relationship".to_owned()];
    }
    let model_name = options.model_name.clone();
    let mut report = json!({"size": args.size, "rows": rows, "modelId": model_id});
    if !args.no_migrate {
        // The queries timed are read back from this directory: one a worksheet no longer plans
        // must not stay in it from an earlier run.
        let scenarios = out.join("migrate").join("scenarios");
        if scenarios.exists() {
            std::fs::remove_dir_all(&scenarios)?;
        }
        let started = Instant::now();
        let migrated = rfm_pipeline::migrate_data(&s.clients, &options, &mut |line| {
            eprintln!("{model_id}: {line}");
        })
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        report["migrateSeconds"] = json!(started.elapsed().as_secs_f64());
        report["steps"] = serde_json::to_value(&migrated.scorecard.steps)?;
    }
    let dataset = s
        .clients
        .fabric
        .find_item(&s.workspace_id, "SemanticModel", &model_name)?
        .with_context(|| format!("there is no semantic model `{model_name}`"))?
        .id;
    let mut queries = generated_queries(&out.join("migrate"))?;
    queries.extend(domain_queries(&out.join("migrate"))?);
    queries.extend(fused_queries(&out.join("migrate"))?);
    if !args.relationship {
        queries.extend(hand_queries(
            &rfm_testkit::workspace_root().join("xtask/scale/queries"),
            &BTreeMap::new(),
        )?);
    }
    if !args.only.is_empty() {
        queries.retain(|(name, _, _)| args.only.iter().any(|o| o == name));
    }
    queries.retain(|(name, _, _)| {
        args.keep.iter().any(|k| k == name)
            || !args
                .skip_prefix
                .iter()
                .any(|p| name.starts_with(p.as_str()))
    });
    let timer = Timer {
        powerbi: &s.clients.powerbi,
        transport: ExecuteQueriesTransport::new(s.timing.clone(), &s.workspace_id, &dataset),
        workspace_id: &s.workspace_id,
        dataset: &dataset,
        limit: Duration::from_secs(args.query_limit),
        warm_runs: args.warm_runs,
        cold: !args.no_cold,
        courtesy: args.courtesy.clone(),
        progress: Some(out.join("timings.partial.json")),
        paced: std::cell::Cell::new(None),
    };
    let timed = timer.time_all(&queries)?;
    report["pauses"] = serde_json::to_value(&timed.pauses)?;
    report["queries"] = serde_json::to_value(&timed.queries)?;
    report["floor"] = serde_json::to_value(&timed.floors)?;
    report["discarded"] = serde_json::to_value(&timed.discarded)?;
    report["stoppedBecause"] = json!(timed.stopped);
    if let (Some(n), None) = (args.request_statements, &timed.stopped) {
        let texts = request_texts(&out.join("migrate"), n)?;
        report["request"] = timer.time_request(&texts, &s.timing)?;
        eprintln!("scale: request {}", report["request"]);
    }
    let path = out.join("timings.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
    print!("{}", table(&timed.queries));
    println!("wrote {}", path.display());
    if let Some(reason) = timed.stopped {
        bail!("stopped: {reason}");
    }
    Ok(())
}

/// The generated queries of a run: `(worksheet slug, source, DAX)`.
fn generated_queries(dir: &Path) -> anyhow::Result<Vec<(String, &'static str, String)>> {
    let mut found = Vec::new();
    collect_dax(dir, &mut found)?;
    found.sort();
    Ok(found
        .into_iter()
        .map(|(name, text)| (name, "planner", text))
        .collect())
}

/// The domain queries of the filter controls planned in a run (`scenarios/*/plan.json`), as the
/// planner emits them: `(domain_<form>_<worksheet>, "domain", DAX)`. The run writes them only
/// when it compares domains with a capture, which the synthetic capture has none of.
fn domain_queries(dir: &Path) -> anyhow::Result<Vec<(String, &'static str, String)>> {
    let mut found = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir.join("scenarios")) else {
        return Ok(Vec::new());
    };
    for entry in entries {
        let path = entry?.path().join("plan.json");
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let plan: rfm_ir::plan::DataPlan = serde_json::from_slice(&bytes)
            .with_context(|| format!("reading {}", path.display()))?;
        for sheet in &plan.worksheets {
            for control in &sheet.controls {
                let Some(query) = &control.query else {
                    continue;
                };
                let form = serde_json::to_value(query.form)?
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let sheet_slug: String = sheet
                    .name
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() {
                            c.to_ascii_lowercase()
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let text = rfm_plan::dax::query(&query.plan)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", sheet.name))?;
                found.insert(format!("domain_{form}_{sheet_slug}"), text);
            }
        }
    }
    Ok(found
        .into_iter()
        .map(|(name, text)| (name, "domain", text))
        .collect())
}

/// The texts of the first `n` statements of the first request planned in a run (the first
/// scenario's `plan.json`), as the emitter writes each: a worksheet's own query, or a fused one.
fn request_texts(dir: &Path, n: usize) -> anyhow::Result<Vec<(String, String)>> {
    let mut plans: Vec<PathBuf> = std::fs::read_dir(dir.join("scenarios"))?
        .filter_map(|e| e.ok().map(|e| e.path().join("plan.json")))
        .filter(|p| p.exists())
        .collect();
    plans.sort();
    let path = plans.first().context("no scenario plan in the run")?;
    let plan: rfm_ir::plan::DataPlan = serde_json::from_slice(&std::fs::read(path)?)
        .with_context(|| format!("reading {}", path.display()))?;
    let request = plan
        .requests
        .iter()
        .flat_map(|d| &d.requests)
        .next()
        .context("the plan has no request")?;
    let mut texts = Vec::new();
    for issuer in &request.issuers {
        let (name, query) = match issuer {
            rfm_ir::plan::RequestIssuer::Worksheet { worksheet, .. } => {
                let Some(sheet) = plan.worksheets.iter().find(|w| &w.worksheet == worksheet) else {
                    continue;
                };
                let Some(query) = &sheet.query else {
                    continue;
                };
                (sheet.name.clone(), query)
            }
            rfm_ir::plan::RequestIssuer::Fused { fused, .. } => {
                let Some(f) = plan.fused.iter().find(|f| &f.name == fused) else {
                    continue;
                };
                (f.name.clone(), &f.query)
            }
            // No app sends a total until its gate exists.
            rfm_ir::plan::RequestIssuer::Total { .. } => continue,
        };
        let text = rfm_plan::dax::query(query).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        texts.push((name, text));
        if texts.len() == n {
            break;
        }
    }
    Ok(texts)
}

/// The fused queries planned in a run (the first scenario's `plan.json`), as the emitter writes
/// each: `(fused_<n>, "fused", DAX)`. A run writes no file per fused query.
fn fused_queries(dir: &Path) -> anyhow::Result<Vec<(String, &'static str, String)>> {
    let Ok(entries) = std::fs::read_dir(dir.join("scenarios")) else {
        return Ok(Vec::new());
    };
    let mut plans: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path().join("plan.json")))
        .filter(|p| p.exists())
        .collect();
    plans.sort();
    let Some(path) = plans.first() else {
        return Ok(Vec::new());
    };
    let plan: rfm_ir::plan::DataPlan = serde_json::from_slice(&std::fs::read(path)?)
        .with_context(|| format!("reading {}", path.display()))?;
    plan.fused
        .iter()
        .map(|f| {
            let text =
                rfm_plan::dax::query(&f.query).map_err(|e| anyhow::anyhow!("{}: {e}", f.name))?;
            Ok((f.name.replace('-', "_"), "fused", text))
        })
        .collect()
}

fn collect_dax(dir: &Path, found: &mut Vec<(String, String)>) -> anyhow::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            collect_dax(&path, found)?;
        } else if path.extension().is_some_and(|e| e == "dax")
            && path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|p| p == "queries")
        {
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            found.push((name, std::fs::read_to_string(&path)?));
        }
    }
    Ok(())
}

/// Hand-written queries, `{name}` placeholders replaced by `vars`.
pub fn hand_queries(
    dir: &Path,
    vars: &BTreeMap<String, String>,
) -> anyhow::Result<Vec<(String, &'static str, String)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "dax") {
            let mut text = std::fs::read_to_string(&path)?;
            for (key, value) in vars {
                text = text.replace(&format!("{{{key}}}"), value);
            }
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            found.push((name, "hand", text));
        }
    }
    found.sort();
    Ok(found)
}

pub struct Timer<'a> {
    pub powerbi: &'a PowerBiClient,
    pub transport: ExecuteQueriesTransport,
    pub workspace_id: &'a str,
    pub dataset: &'a str,
    pub limit: Duration,
    pub warm_runs: usize,
    pub cold: bool,
    pub courtesy: Courtesy,
    /// Where the results so far are written after each query, so a stopped run keeps them.
    pub progress: Option<PathBuf>,
    /// When the next paced execution may start.
    pub paced: std::cell::Cell<Option<Instant>>,
}

/// How a run gives way to the other users of the shared capacity.
#[derive(Debug, Clone, clap::Args)]
pub struct Courtesy {
    /// The floor measured when the capacity was quiet, in milliseconds. A floor more than
    /// `--busy-margin-ms` above it, or any 429, pauses the run.
    #[arg(long, default_value_t = 850)]
    pub quiet_floor_ms: u64,
    /// How far above the quiet floor the floor may rise before the run pauses.
    #[arg(long, default_value_t = 2000)]
    pub busy_margin_ms: u64,
    /// How long a pause lasts, in minutes.
    #[arg(long, default_value_t = 15)]
    pub pause_minutes: u64,
    /// The pauses after which the run stops and reports what it has.
    #[arg(long, default_value_t = 3)]
    pub max_pauses: usize,
    /// The run's share of a shared capacity: at most this many query executions (cold and warm
    /// alike) start in any ten minutes; floor probes do not count. Default: unpaced.
    #[arg(long)]
    pub pace_per_ten_minutes: Option<u32>,
    /// Queries timed between two floor probes (a block). A block a busy floor closes is
    /// contaminated: dropped, counted per query, and timed again after the pause.
    #[arg(long, default_value_t = 8)]
    pub block: usize,
}

impl Courtesy {
    /// The least time between the starts of two paced executions.
    fn spacing(&self) -> Option<Duration> {
        self.pace_per_ten_minutes
            .filter(|p| *p > 0)
            .map(|p| Duration::from_secs(600) / p)
    }
}

pub struct TimedAll {
    pub queries: Vec<Timed>,
    pub floors: Vec<Floor>,
    pub pauses: Vec<Pause>,
    pub stopped: Option<String>,
    /// Queries timed between a quiet floor and a busy one: they may include the capacity's
    /// delay, so they were dropped and timed again after the pause.
    pub discarded: Vec<Timed>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Floor {
    pub after: usize,
    pub runs_ms: Vec<u64>,
    pub median_ms: u64,
}

/// A pause of the run because the capacity was busy.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pause {
    /// The index of the query the run paused before (it is timed again after the pause).
    pub before: usize,
    pub reason: String,
    pub minutes: u64,
}

const FLOOR: &str = "EVALUATE ROW(\"x\", 1)";
/// A warm run slower than this ends a query's warm runs after the third.
const SLOW_MS: u64 = 15_000;

/// Why the capacity looks busy, or None.
enum Busy {
    Quiet,
    Busy(String),
}

impl Timer<'_> {
    /// Waits for the run's turn under its pace, and books `scans` executions' worth of it.
    fn wait_turn(&self, scans: u32) {
        let Some(spacing) = self.courtesy.spacing() else {
            return;
        };
        if let Some(next) = self.paced.get() {
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
        }
        self.paced
            .set(Some(Instant::now() + spacing * scans.max(1)));
    }

    /// One timed query, paced. Any error, a 429 included, is returned: the run pauses on a 429
    /// rather than waiting it out inside a measurement.
    fn scan(&self, text: &str) -> Result<(u64, usize), DaxError> {
        self.wait_turn(1);
        self.once(text)
    }

    /// One timed query, not paced (the floor probe).
    fn once(&self, text: &str) -> Result<(u64, usize), DaxError> {
        let started = Instant::now();
        let result = self
            .transport
            .execute_within(&DaxQuery::new(text), self.limit)?;
        // A wait for the process's request quota is not the query's time.
        let elapsed = started
            .elapsed()
            .saturating_sub(Duration::from_millis(result.request.quota_wait_ms));
        let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        Ok((ms, result.rows.len()))
    }

    fn floor(&self, after: usize, runs: usize) -> Result<Floor, DaxError> {
        let mut runs_ms = Vec::new();
        for _ in 0..runs {
            runs_ms.push(self.once(FLOOR)?.0);
        }
        Ok(Floor {
            after,
            median_ms: median(&runs_ms),
            runs_ms,
        })
    }

    /// Measures the floor and says whether the capacity is busy.
    fn check(&self, all: &mut TimedAll, after: usize, runs: usize) -> Busy {
        match self.floor(after, runs) {
            Ok(floor) => {
                eprintln!("scale: floor {} ms", floor.median_ms);
                let median = floor.median_ms;
                all.floors.push(floor);
                let limit = self.courtesy.quiet_floor_ms + self.courtesy.busy_margin_ms;
                if median > limit {
                    Busy::Busy(format!(
                        "the floor is {median} ms, over {limit} ms: the capacity is busy"
                    ))
                } else {
                    Busy::Quiet
                }
            }
            Err(error) if is_429(&error) => Busy::Busy(format!("the floor query: {error}")),
            Err(error) => Busy::Busy(format!("the floor query failed: {error}")),
        }
    }

    /// Pauses for the configured time, or says the run must stop because it has paused enough.
    fn pause(&self, all: &mut TimedAll, before: usize, reason: String) -> bool {
        if all.pauses.len() >= self.courtesy.max_pauses {
            all.stopped = Some(format!(
                "{reason}; stopped after {} pauses",
                all.pauses.len()
            ));
            return false;
        }
        eprintln!(
            "scale: {reason}; pausing {} minutes",
            self.courtesy.pause_minutes
        );
        all.pauses.push(Pause {
            before,
            reason,
            minutes: self.courtesy.pause_minutes,
        });
        self.save(all);
        std::thread::sleep(Duration::from_secs(self.courtesy.pause_minutes * 60));
        true
    }

    /// Waits until the capacity is quiet, pausing as often as allowed.
    fn until_quiet(&self, all: &mut TimedAll, before: usize, runs: usize) -> bool {
        loop {
            match self.check(all, before, runs) {
                Busy::Quiet => return true,
                Busy::Busy(reason) => {
                    if !self.pause(all, before, reason) {
                        return false;
                    }
                }
            }
        }
    }

    fn save(&self, all: &TimedAll) {
        if let Some(path) = &self.progress {
            let doc = json!({"queries": all.queries, "floor": all.floors, "pauses": all.pauses,
                             "stoppedBecause": all.stopped, "discarded": all.discarded});
            if let Ok(bytes) = serde_json::to_vec_pretty(&doc) {
                let _ = std::fs::write(path, bytes);
            }
        }
    }

    /// Clears the model's data from memory and reframes it, so the next query pages in (and
    /// transcodes) every column it touches.
    fn clear(&self) -> anyhow::Result<u64> {
        // The service suggests polling a refresh every 30 s or so; one that takes a second would
        // cost half a minute per query.
        let powerbi = self.powerbi.clone().with_poll_policy(PollPolicy {
            interval: Duration::from_millis(1500),
            max_interval: Duration::from_millis(1500),
            timeout: Duration::from_secs(600),
        });
        let started = Instant::now();
        powerbi.refresh_of(self.workspace_id, self.dataset, RefreshType::ClearValues)?;
        powerbi.refresh_of(self.workspace_id, self.dataset, RefreshType::Full)?;
        Ok(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX))
    }

    /// One query, cold then warm.
    fn time_one(&self, name: &str, source: &'static str, text: &str, floor_ms: u64) -> Timed {
        let mut timed = Timed {
            name: name.to_owned(),
            source,
            rows: None,
            cold_ms: None,
            clear_ms: None,
            warm_ms: Vec::new(),
            median_warm_ms: None,
            floor_ms,
            contaminated: 0,
            error: None,
        };
        let outcome = (|| -> Result<(), DaxError> {
            if self.cold {
                timed.clear_ms =
                    Some(self.clear().map_err(|e| {
                        DaxError::Unexpected(format!("the clear-values refresh: {e}"))
                    })?);
                let (ms, rows) = self.scan(text)?;
                timed.cold_ms = Some(ms);
                timed.rows = Some(rows);
            }
            for run in 0..self.warm_runs {
                let (ms, rows) = self.scan(text)?;
                timed.warm_ms.push(ms);
                timed.rows = Some(rows);
                // A query this slow is over budget whatever its median; three runs say so
                // without holding the shared capacity for minutes.
                if run >= 2 && ms > SLOW_MS {
                    break;
                }
            }
            Ok(())
        })();
        if let Err(error) = outcome {
            timed.error = Some(error.to_string().chars().take(600).collect());
        }
        if !timed.warm_ms.is_empty() {
            timed.median_warm_ms = Some(median(&timed.warm_ms));
        }
        timed
    }

    pub fn time_all(&self, queries: &[(String, &'static str, String)]) -> anyhow::Result<TimedAll> {
        let mut all = TimedAll {
            queries: Vec::new(),
            floors: Vec::new(),
            pauses: Vec::new(),
            stopped: None,
            discarded: Vec::new(),
        };
        if !self.until_quiet(&mut all, 0, 9) {
            self.save(&all);
            return Ok(all);
        }
        // The queries before `quiet_at` were timed between two quiet floors. A busy floor means
        // the capacity was delaying requests at some point since the last quiet one, so the
        // queries after it are timed again once it is quiet.
        let block = self.courtesy.block.max(1);
        let mut quiet_at = 0;
        let mut checked_at = 0;
        let mut index = 0;
        loop {
            let last = index == queries.len();
            if index > checked_at && (last || index % block == 0) {
                checked_at = index;
                match self.check(&mut all, index, if last { 9 } else { 5 }) {
                    Busy::Quiet => quiet_at = index,
                    Busy::Busy(reason) => {
                        if !self.pause(&mut all, index, reason)
                            || !self.until_quiet(&mut all, index, 5)
                        {
                            all.discarded.extend(all.queries.drain(quiet_at..));
                            contaminated(&mut all);
                            self.save(&all);
                            return Ok(all);
                        }
                        eprintln!(
                            "scale: timing again the {} queries since the last quiet floor",
                            index - quiet_at
                        );
                        all.discarded.extend(all.queries.drain(quiet_at..));
                        index = quiet_at;
                        checked_at = index;
                        continue;
                    }
                }
            }
            if last {
                break;
            }
            let (name, source, text) = &queries[index];
            let floor_ms = all.floors.last().map_or(0, |f| f.median_ms);
            let timed = self.time_one(name, source, text, floor_ms);
            if timed
                .error
                .as_deref()
                .is_some_and(|e| e.contains("HTTP 429"))
            {
                // The query is timed again after the pause; what it measured so far is dropped.
                // The service's message, not the request's address, says which limit it was.
                let error = timed.error.as_deref().unwrap_or_default();
                let message = error.split_once("HTTP 429").map_or(error, |(_, m)| m);
                let reason = format!(
                    "429 on {name}: HTTP 429{}",
                    message.chars().take(300).collect::<String>()
                );
                // A 429 says the capacity (or the quota) refused at some point in the block:
                // the block's earlier queries are contaminated as by a busy floor.
                all.discarded.push(timed);
                if !self.pause(&mut all, index, reason) || !self.until_quiet(&mut all, index, 5) {
                    all.discarded.extend(all.queries.drain(quiet_at..));
                    contaminated(&mut all);
                    self.save(&all);
                    return Ok(all);
                }
                all.discarded.extend(all.queries.drain(quiet_at..));
                index = quiet_at;
                checked_at = index;
                continue;
            }
            eprintln!(
                "scale: {name}: cold {} warm {} (floor {floor_ms}) rows {}{}",
                timed
                    .cold_ms
                    .map_or_else(|| "-".to_owned(), |m| m.to_string()),
                timed
                    .median_warm_ms
                    .map_or_else(|| "-".to_owned(), |m| m.to_string()),
                timed.rows.map_or_else(|| "-".to_owned(), |r| r.to_string()),
                timed
                    .error
                    .as_deref()
                    .map(|e| format!(" error {}", e.chars().take(160).collect::<String>()))
                    .unwrap_or_default()
            );
            all.queries.push(timed);
            self.save(&all);
            index += 1;
        }
        contaminated(&mut all);
        self.save(&all);
        Ok(all)
    }

    /// One request of `texts`' statements against the same statements sent one per request, 3
    /// in flight, through `executeDaxQueries`: cold (each after its own clear) and then warm,
    /// alternating, between two floor probes. Paced as one execution per statement.
    pub fn time_request(
        &self,
        texts: &[(String, String)],
        timing: &PowerBiClient,
    ) -> anyhow::Result<Value> {
        const IN_FLIGHT: usize = 3;
        let names: Vec<&str> = texts.iter().map(|(n, _)| n.as_str()).collect();
        let bodies: Vec<&str> = texts.iter().map(|(_, t)| t.as_str()).collect();
        let combined = rfm_plan::requests::combine(&bodies)
            .map_err(|e| anyhow::anyhow!("the statements do not combine: {e}"))?;
        let statements: Vec<DaxQuery> = bodies.iter().map(|t| DaxQuery::new(*t)).collect();
        let transport = rfm_fabric::dax_requests::ExecuteDaxQueriesTransport::new(
            timing.clone(),
            self.workspace_id,
            self.dataset,
        )
        .with_time_limit(self.limit);
        let scans = u32::try_from(texts.len()).unwrap_or(u32::MAX);
        let limit = self.courtesy.quiet_floor_ms + self.courtesy.busy_margin_ms;
        let before = self.floor(0, 5)?;
        let (mut request_ms, mut separate_ms) = (Vec::new(), Vec::new());
        let mut quota_waited = Vec::new();
        let mut errors = Vec::new();
        for run in 0..=self.warm_runs {
            let cold = run == 0 && self.cold;
            if run == 0 && !self.cold {
                continue;
            }
            if cold {
                self.clear()?;
            }
            self.wait_turn(scans);
            let started = Instant::now();
            let (outcomes, record) =
                transport.execute_statements(&combined.text, &statements, &combined.first_lines)?;
            request_ms.push(
                u64::try_from(started.elapsed().as_millis())
                    .unwrap_or(u64::MAX)
                    .saturating_sub(record.quota_wait_ms),
            );
            for (name, outcome) in names.iter().zip(outcomes) {
                if let Err(e) = outcome.into_result() {
                    errors.push(format!("request, {name}: {e}"));
                }
            }
            if cold {
                self.clear()?;
            }
            self.wait_turn(scans);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let started = Instant::now();
            let results: Vec<Result<u64, String>> = std::thread::scope(|scope| {
                let workers: Vec<_> = (0..IN_FLIGHT.min(statements.len()))
                    .map(|_| {
                        scope.spawn(|| {
                            let mut out = Vec::new();
                            while let Some(q) = statements
                                .get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
                            {
                                out.push(
                                    rfm_fabric::dax::DaxTransport::execute(&transport, q)
                                        .map(|r| r.request.quota_wait_ms)
                                        .map_err(|e| e.to_string()),
                                );
                            }
                            out
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .flat_map(|w| w.join().unwrap_or_default())
                    .collect()
            });
            separate_ms.push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            if results.iter().any(|r| r.as_ref().is_ok_and(|w| *w > 0)) {
                quota_waited.push(run);
            }
            errors.extend(
                results
                    .into_iter()
                    .filter_map(Result::err)
                    .map(|e| format!("separate: {}", e.chars().take(300).collect::<String>())),
            );
        }
        let after = self.floor(1, 5)?;
        let warm =
            |v: &[u64]| -> Vec<u64> { v.iter().skip(usize::from(self.cold)).copied().collect() };
        let (request_warm, separate_warm) = (warm(&request_ms), warm(&separate_ms));
        Ok(json!({
            "statements": names,
            "inFlight": IN_FLIGHT,
            "requestColdMs": if self.cold { request_ms.first().copied() } else { None },
            "requestWarmMs": request_warm,
            "medianRequestWarmMs": median(&request_warm),
            "separateColdMs": if self.cold { separate_ms.first().copied() } else { None },
            "separateWarmMs": separate_warm,
            "medianSeparateWarmMs": median(&separate_warm),
            "separateQuotaWaitedRuns": quota_waited,
            "floorBeforeMs": before.median_ms,
            "floorAfterMs": after.median_ms,
            "contaminated": before.median_ms > limit || after.median_ms > limit,
            "errors": errors,
        }))
    }
}

/// Counts, per query kept, the timings of it that were dropped as contaminated.
fn contaminated(all: &mut TimedAll) {
    for q in &mut all.queries {
        q.contaminated = all.discarded.iter().filter(|d| d.name == q.name).count();
    }
}

fn is_429(error: &DaxError) -> bool {
    error.to_string().contains("HTTP 429")
}

/// What `scale levers` is asked to do.
#[derive(Debug, clap::Args)]
pub struct LeverArgs {
    #[command(flatten)]
    common: Common,
    /// The size of the table the copies are made from.
    #[arg(long, default_value = "100m")]
    size: String,
    /// Only these levers (by name); repeat. Default: every lever.
    #[arg(long = "lever")]
    levers: Vec<String>,
    /// Only these queries (file stems of `xtask/scale/levers`); repeat.
    #[arg(long = "only")]
    only: Vec<String>,
    /// Do not write the copies: they were written by an earlier run.
    #[arg(long)]
    no_write: bool,
    /// Keep each lever's model after timing it (default: deleted).
    #[arg(long)]
    keep: bool,
    /// Warm runs per query.
    #[arg(long, default_value_t = 9)]
    warm_runs: usize,
    /// The time limit of one DAX query, in seconds.
    #[arg(long, default_value_t = 120)]
    query_limit: u64,
    /// How long to wait for the notebook job that writes the copies, in minutes.
    #[arg(long, default_value_t = 180)]
    timeout_minutes: u64,
    #[command(flatten)]
    courtesy: Courtesy,
}

/// One physical lever: a copy of the table with one thing changed (or the table itself), and
/// the model built over it.
struct Lever {
    name: &'static str,
    /// The copy's generator job, or `None` for the table as the generator wrote it.
    variant: Option<Value>,
    /// Columns the copy does not have.
    dropped: &'static [&'static str],
    /// The model's collation, when not the service's default.
    collation: Option<&'static str>,
}

fn lever_list(size: &str) -> Vec<Lever> {
    let source = fact_table(size);
    let files = rows_of(size).map_or(50, |rows| (rows / 2_000_000).clamp(1, 200));
    let job = |lever: &str, extra: Value| {
        let mut job = json!({"source": source, "table": format!("{source}_{lever}"),
                             "lever": lever, "files": files});
        if let (Some(job), Some(extra)) = (job.as_object_mut(), extra.as_object()) {
            job.extend(extra.clone());
        }
        job
    };
    vec![
        Lever {
            name: "base",
            variant: None,
            dropped: &[],
            collation: None,
        },
        Lever {
            name: "novorder",
            variant: Some(job("novorder", json!({"vorder": false}))),
            dropped: &[],
            collation: None,
        },
        Lever {
            name: "sorted",
            variant: Some(job("sorted", json!({"sortBy": ["sold_on", "region"]}))),
            dropped: &[],
            collation: None,
        },
        Lever {
            name: "byyear",
            variant: Some(job("byyear", json!({"partitionBy": ["sold_year"]}))),
            dropped: &[],
            collation: None,
        },
        Lever {
            name: "narrow",
            variant: Some(job("narrow", json!({"drop": ["note", "order_id"]}))),
            dropped: &["note", "order_id"],
            collation: None,
        },
        Lever {
            name: "smallgroups",
            variant: Some(job("smallgroups", json!({"blockSize": 8 * 1024 * 1024}))),
            dropped: &[],
            collation: None,
        },
        Lever {
            name: "cs",
            variant: None,
            dropped: &[],
            collation: Some("Latin1_General_CS_AS"),
        },
    ]
}

/// The fact table's columns, as the generator writes them: `(name, Delta type)`.
const FACT_COLUMNS: &[(&str, &str)] = &[
    ("order_id", "long"),
    ("region", "string"),
    ("category", "string"),
    ("product", "string"),
    ("product_key", "long"),
    ("customer", "string"),
    ("customer_key", "long"),
    ("sold_on", "date"),
    ("sold_at", "timestamp"),
    ("date_key", "int"),
    ("sold_year", "int"),
    ("sold_month", "date"),
    ("channel", "string"),
    ("note", "string"),
    ("quantity", "long"),
    ("amount", "double"),
    ("discount", "double"),
    ("returned", "boolean"),
];

const PRODUCT_COLUMNS: &[(&str, &str)] = &[
    ("product_key", "long"),
    ("product", "string"),
    ("brand", "string"),
    ("department", "string"),
];

/// The model of a lever: the fact table `F` under its Delta column names, and the product
/// dimension `PI`, related on the integer key. (A second copy related on the text key would
/// need a second Delta table: two model tables may not read one.)
fn lever_spec(
    name: &str,
    entity: &str,
    dropped: &[&str],
    workspace_id: &str,
    lakehouse_id: &str,
) -> anyhow::Result<rfm_model::ModelSpec> {
    use rfm_model::{
        Cardinality, ColumnSpec, DirectLakeSource, ModelSpec, RelationshipSpec, TableSpec,
    };
    let columns = |list: &[(&str, &str)], dropped: &[&str]| -> anyhow::Result<Vec<ColumnSpec>> {
        list.iter()
            .filter(|(c, _)| !dropped.contains(c))
            .map(|(c, t)| {
                Ok(ColumnSpec {
                    name: (*c).to_owned(),
                    source_column: (*c).to_owned(),
                    data_type: rfm_fabric::model::model_type(t).map_err(anyhow::Error::msg)?,
                    format_string: None,
                    is_hidden: false,
                    sort_by_column: None,
                    display_folder: None,
                    data_category: None,
                })
            })
            .collect()
    };
    let table = |name: &str, entity: &str, columns: Vec<ColumnSpec>| TableSpec {
        name: name.to_owned(),
        entity_name: entity.to_owned(),
        schema_name: None,
        columns,
    };
    let relationship = |to: &str, column: &str| RelationshipSpec {
        from_table: "F".to_owned(),
        from_column: column.to_owned(),
        to_table: to.to_owned(),
        to_column: column.to_owned(),
        cardinality: Cardinality::ManyToOne,
    };
    Ok(ModelSpec {
        name: name.to_owned(),
        culture: rfm_fabric::model::DEFAULT_CULTURE.to_owned(),
        collation: None,
        source: DirectLakeSource {
            workspace_id: workspace_id.to_owned(),
            lakehouse_id: lakehouse_id.to_owned(),
        },
        tables: vec![
            table("F", entity, columns(FACT_COLUMNS, dropped)?),
            table("PI", PRODUCT_TABLE, columns(PRODUCT_COLUMNS, &[])?),
        ],
        relationships: vec![relationship("PI", "product_key")],
    })
}

/// `scale levers`.
pub fn levers(args: &LeverArgs) -> anyhow::Result<()> {
    let s = session(&args.common)?;
    let out = out_dir(&args.common).join(format!("levers_{}", args.size));
    std::fs::create_dir_all(&out)?;
    let chosen: Vec<Lever> = lever_list(&args.size)
        .into_iter()
        .filter(|l| args.levers.is_empty() || args.levers.iter().any(|n| n == l.name))
        .collect();
    let mut report = json!({"size": args.size, "levers": {}});
    let variants: Vec<Value> = chosen.iter().filter_map(|l| l.variant.clone()).collect();
    if !args.no_write && !variants.is_empty() {
        let result = run_program(
            &s,
            json!({ "variants": variants }),
            "levers",
            Duration::from_secs(args.timeout_minutes * 60),
        )?;
        std::fs::write(out.join("write.json"), serde_json::to_vec_pretty(&result)?)?;
        report["write"] = result;
    }
    let mut queries = hand_queries(
        &rfm_testkit::workspace_root().join("xtask/scale/levers"),
        &BTreeMap::new(),
    )?;
    if !args.only.is_empty() {
        queries.retain(|(name, _, _)| args.only.iter().any(|o| o == name));
    }
    let mut stopped = None;
    for lever in &chosen {
        let entity = lever.variant.as_ref().map_or_else(
            || fact_table(&args.size),
            |v| v["table"].as_str().unwrap_or_default().to_owned(),
        );
        let model_name = format!("rfm_slice_model_scale_lever_{}", lever.name);
        let mut spec = lever_spec(
            &model_name,
            &entity,
            lever.dropped,
            &s.workspace_id,
            &s.lakehouse_id,
        )?;
        spec.collation = lever.collation.map(str::to_owned);
        let files = rfm_model::write_tmdl(&spec)?;
        eprintln!("scale: deploy {model_name} over {entity}");
        let deployed = rfm_fabric::model::deploy(
            &s.clients.fabric,
            &s.clients.powerbi,
            &s.workspace_id,
            &model_name,
            &rfm_fabric::model::definition(&files),
            true,
        );
        let deployed = match deployed {
            Ok(deployed) => deployed,
            Err(error) => {
                eprintln!("scale: {model_name}: {error}");
                report["levers"][lever.name] = json!({"table": entity, "error": error.to_string()});
                continue;
            }
        };
        let lever_queries: Vec<_> = queries
            .iter()
            .filter(|(_, _, text)| {
                !lever
                    .dropped
                    .iter()
                    .any(|c| text.contains(&format!("[{c}]")))
            })
            .cloned()
            .collect();
        let timer = Timer {
            powerbi: &s.clients.powerbi,
            transport: ExecuteQueriesTransport::new(
                s.timing.clone(),
                &s.workspace_id,
                &deployed.item_id,
            ),
            workspace_id: &s.workspace_id,
            dataset: &deployed.item_id,
            limit: Duration::from_secs(args.query_limit),
            warm_runs: args.warm_runs,
            cold: true,
            courtesy: args.courtesy.clone(),
            progress: Some(out.join(format!("{}.partial.json", lever.name))),
            paced: std::cell::Cell::new(None),
        };
        let timed = timer.time_all(&lever_queries)?;
        println!("lever {} ({entity})", lever.name);
        print!("{}", table(&timed.queries));
        report["levers"][lever.name] = json!({
            "table": entity,
            "deploy": deployed.timings,
            "queries": timed.queries,
            "floor": timed.floors,
            "pauses": timed.pauses,
            "stoppedBecause": timed.stopped,
            "discarded": timed.discarded,
        });
        std::fs::write(
            out.join("timings.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        if !args.keep {
            s.clients
                .fabric
                .delete_item(&s.workspace_id, &deployed.item_id)?;
        }
        if timed.stopped.is_some() {
            stopped = timed.stopped;
            break;
        }
    }
    std::fs::write(
        out.join("timings.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!("wrote {}", out.join("timings.json").display());
    if let Some(reason) = stopped {
        bail!("stopped: {reason}");
    }
    Ok(())
}

pub fn median(values: &[u64]) -> u64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    match sorted.len() {
        0 => 0,
        n if n % 2 == 1 => sorted[n / 2],
        n => (sorted[n / 2 - 1] + sorted[n / 2]) / 2,
    }
}

pub fn table(queries: &[Timed]) -> String {
    use std::fmt::Write as _;
    let mut text = format!(
        "{:<44} {:>8} {:>8} {:>8} {:>8} {:>6}  {}\n",
        "query", "cold", "warm", "floor", "rows", "contam", "error"
    );
    let cell = |v: Option<u64>| v.map_or_else(|| "-".to_owned(), |m| m.to_string());
    for q in queries {
        let _ = writeln!(
            text,
            "{:<44} {:>8} {:>8} {:>8} {:>8} {:>6}  {}",
            q.name,
            cell(q.cold_ms),
            cell(q.median_warm_ms),
            q.floor_ms,
            q.rows.map_or_else(|| "-".to_owned(), |r| r.to_string()),
            q.contaminated,
            q.error
                .as_deref()
                .map(|e| e.chars().take(80).collect::<String>())
                .unwrap_or_default()
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_synthetic_capture_and_staging_results_are_documents_the_pipeline_reads() {
        let capture: rfm_ir::oracle::OracleCapture =
            serde_json::from_value(synthetic_capture()).unwrap();
        assert_eq!(capture.source.view_url, VIEW_URL);
        for relationship in [false, true] {
            let mut result = staging_result("1m", 1_000_000, relationship);
            result["stagingId"] = json!("scale_1m");
            let result: rfm_fabric::g0::StagingResult = serde_json::from_value(result).unwrap();
            assert!(result.tables.iter().all(|t| t.status == "succeeded"));
        }
    }

    #[test]
    fn a_pace_spaces_executions_and_contaminated_timings_are_counted_per_query() {
        let mut courtesy = Courtesy {
            quiet_floor_ms: 850,
            busy_margin_ms: 650,
            pause_minutes: 15,
            max_pauses: 12,
            pace_per_ten_minutes: Some(25),
            block: 3,
        };
        assert_eq!(courtesy.spacing(), Some(Duration::from_secs(24)));
        courtesy.pace_per_ten_minutes = None;
        assert_eq!(courtesy.spacing(), None);
        let timed = |name: &str| Timed {
            name: name.to_owned(),
            source: "hand",
            rows: None,
            cold_ms: None,
            clear_ms: None,
            warm_ms: Vec::new(),
            median_warm_ms: None,
            floor_ms: 0,
            contaminated: 0,
            error: None,
        };
        let mut all = TimedAll {
            queries: vec![timed("a"), timed("b")],
            floors: Vec::new(),
            pauses: Vec::new(),
            stopped: None,
            discarded: vec![timed("a"), timed("a"), timed("c")],
        };
        contaminated(&mut all);
        let counts: Vec<usize> = all.queries.iter().map(|q| q.contaminated).collect();
        assert_eq!(counts, [2, 0]);
    }

    #[test]
    fn sizes_are_millions() {
        assert_eq!(rows_of("100m").unwrap(), 100_000_000);
        assert!(rows_of("100").is_err());
        assert!(rows_of("0m").is_err());
    }

    #[test]
    fn every_lever_model_is_a_valid_model() {
        for lever in lever_list("10m") {
            let mut spec = lever_spec("m", "rfm_scale_10m", lever.dropped, "w", "l").unwrap();
            spec.collation = lever.collation.map(str::to_owned);
            spec.validate()
                .unwrap_or_else(|e| panic!("lever {}: {e}", lever.name));
        }
    }
}
