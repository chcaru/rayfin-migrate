//! `rayfin-migrate fabric`: commands that act on a Microsoft Fabric workspace.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use rfm_fabric::arrow::read_streams;
use rfm_fabric::dax::{DaxQuery, DaxResult, DaxTransport as _, DaxType, ExecuteQueriesTransport};
use rfm_fabric::dax_requests::ExecuteDaxQueriesTransport;
use rfm_fabric::g0::Outcome;
use rfm_fabric::model::{self, DeployReport, FromStagingOptions};
use rfm_fabric::notebook::CandidateKey;
use rfm_fabric::stage::{self, StageOptions};
use rfm_fabric::{FabricClient, HttpClient, OneLakeClient, PowerBiClient, Redactor, TokenProvider};
use serde::Serialize;

/// Arguments of `fabric`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Copy the Hyper extracts of a packaged workbook into Delta tables in a lakehouse, with a
    /// generated notebook, and check that the tables equal the extracts (gate G0).
    ///
    /// Prints a JSON report; exits with 1 unless G0 passes. Tokens come from the environment
    /// (RFM_FABRIC_TOKEN, RFM_ONELAKE_TOKEN) when RFM_FABRIC_TOKEN is set, otherwise from the
    /// signed-in Azure CLI.
    Stage(StageArgs),
    /// Deploy Direct Lake semantic models from TMDL.
    Model(ModelArgs),
    /// Run a DAX query against a semantic model and print the typed result as JSON.
    ///
    /// Each column has a type, declared with --type or inferred from its values (see the
    /// documentation of `rfm_fabric::dax`). Blank is null; infinite and NaN doubles are the
    /// strings "Infinity", "-Infinity" and "NaN"; decimals and date-times are strings. Exits
    /// with 1 on a query error, a result beyond the endpoint's limits, or a value that does not
    /// fit its declared type.
    Dax(DaxArgs),
    /// List the tool's items in the workspace: every item whose name the tool's naming scheme
    /// produces (lakehouses, job notebooks, models, apps' backends and connectors), with what
    /// each belongs to, its age where the service gives one, a Spark session in progress, and
    /// whether a given manifest or run directory still names it; and the workspace's total
    /// against its limit of 1,000 items, counting recoverable items (deleted softly, which hold
    /// their slot until their retention ends), listed by type and, the tool's, with their expiry.
    Items(crate::fabric_items::ItemsArgs),
    /// Delete the tool's items under a prefix: only names the tool's naming scheme produces,
    /// never a lakehouse, an item a given manifest or run names, or an item with a Spark
    /// session in progress. A live item is deleted for good (`hardDelete`, which needs the
    /// workspace Admin role; a model, never deleted softly, with write permission), and the
    /// tool's recoverable items are purged whatever their age or the manifests say. Prints each
    /// item's decision; exits with 1 if a deletion fails.
    Clean(crate::fabric_items::CleanArgs),
}

#[derive(Debug, clap::Args)]
struct ModelArgs {
    #[command(subcommand)]
    command: ModelCommand,
}

#[derive(Debug, clap::Subcommand)]
enum ModelCommand {
    /// Create or update a semantic model from a TMDL folder (definition.pbism and
    /// definition/), then refresh it so that it can be queried. Prints the item id and timings.
    Deploy(DeployArgs),
    /// Build a Direct Lake model over the Delta tables of a staging run: write its TMDL, deploy
    /// and refresh it, and compare COUNTROWS of every table with the staged row count.
    ///
    /// Prints a JSON report; exits with 1 on any mismatch.
    FromStaging(FromStagingArgs),
}

#[derive(Debug, clap::Args)]
struct DeployArgs {
    /// The TMDL folder.
    dir: PathBuf,
    /// The semantic model name: `rfm_<scope>_model_<name>`, for example `rfm_spike_model_lod`.
    #[arg(long)]
    name: String,
    /// Skip the refresh. A new Direct Lake model cannot be queried before one.
    #[arg(long)]
    no_refresh: bool,
    /// The workspace id. Defaults to RFM_FABRIC_WORKSPACE_ID, then to `workspaceId` in
    /// ~/.rayfin-migrate/dev-environment.json.
    #[arg(long)]
    workspace: Option<String>,
}

#[derive(Debug, clap::Args)]
struct FromStagingArgs {
    /// The staging id given to `fabric stage`.
    #[arg(long)]
    staging_id: String,
    /// The lakehouse that holds the staging run.
    #[arg(long, default_value = stage::DEFAULT_LAKEHOUSE)]
    lakehouse: String,
    /// The semantic model name: `rfm_<scope>_model_<name>`, for example `rfm_spike_model_lod`.
    #[arg(long)]
    name: String,
    /// Where to write the TMDL. Defaults to target/rfm-models/<staging-id> under the current
    /// directory. The model holds the staged column names; keep it out of version control.
    #[arg(long)]
    out: Option<PathBuf>,
    /// The workspace id. Defaults to RFM_FABRIC_WORKSPACE_ID, then to `workspaceId` in
    /// ~/.rayfin-migrate/dev-environment.json.
    #[arg(long)]
    workspace: Option<String>,
}

#[derive(Debug, clap::Args)]
#[command(group(clap::ArgGroup::new("text").required(true).args(["query", "query_file"])))]
struct DaxArgs {
    /// The semantic model: its name or its item id.
    model: String,
    /// The query text.
    #[arg(long)]
    query: Option<String>,
    /// A file holding the query text.
    #[arg(long)]
    query_file: Option<PathBuf>,
    /// The expected type of a result column, as `<column>=<type>` with the column name as the
    /// service returns it (`[n]` or `table[column]`); the types are int64, double, decimal,
    /// dateTime, boolean, string and variant. Repeatable.
    #[arg(long = "type", value_name = "COLUMN=TYPE", value_parser = parse_column_type)]
    types: Vec<(String, DaxType)>,
    /// Run the query this many more times after the first and report each time and their
    /// median (`repeatMs`, `medianRepeatMs`), to measure a query without the first request's
    /// sign-in and cold cache.
    #[arg(long, default_value_t = 0)]
    repeat: u32,
    /// Send the text to `executeDaxQueries` and print every Arrow stream of the answer (one per
    /// `EVALUATE` statement, or an error rowset), instead of one typed result. `--type` does
    /// not apply.
    #[arg(long)]
    arrow: bool,
    /// The workspace id. Defaults to RFM_FABRIC_WORKSPACE_ID, then to `workspaceId` in
    /// ~/.rayfin-migrate/dev-environment.json.
    #[arg(long)]
    workspace: Option<String>,
}

fn parse_column_type(text: &str) -> Result<(String, DaxType), String> {
    let (column, data_type) = text
        .rsplit_once('=')
        .ok_or_else(|| format!("`{text}` is not <column>=<type>"))?;
    if column.is_empty() {
        return Err(format!("`{text}` names no column"));
    }
    Ok((column.to_owned(), data_type.parse()?))
}

#[derive(Debug, clap::Args)]
struct StageArgs {
    /// The packaged workbook (.twbx).
    workbook: PathBuf,
    /// The lakehouse to stage into; created when absent. Its name must start with `rfm_<scope>_`
    /// (lowercase letters and digits), and the notebook is named in the same scope.
    #[arg(long, default_value = stage::DEFAULT_LAKEHOUSE)]
    lakehouse: String,
    /// The staging id: table names start with it, and a re-run replaces its tables. Defaults to
    /// the workbook file name folded to lowercase letters, digits and underscores.
    #[arg(long)]
    staging_id: Option<String>,
    /// The workspace id. Defaults to RFM_FABRIC_WORKSPACE_ID, then to `workspaceId` in
    /// ~/.rayfin-migrate/dev-environment.json.
    #[arg(long)]
    workspace: Option<String>,
    /// A candidate relationship key to check for uniqueness, as `<table>:<column>[,<column>]`
    /// with original extract names (`<schema>.<table>` or `<table>`). Repeatable.
    #[arg(long = "key")]
    keys: Vec<String>,
    /// Minutes to wait for the notebook job.
    #[arg(long, default_value_t = 60)]
    timeout_minutes: u64,
    /// Keep the intermediate parquet files in the lakehouse.
    #[arg(long)]
    keep_intermediate: bool,
}

/// Runs a `fabric` command, printing its JSON report.
///
/// # Errors
///
/// When the command fails, or G0 does not pass (after the report is printed).
pub fn run(args: &Args) -> anyhow::Result<()> {
    match &args.command {
        Command::Stage(args) => run_stage(args),
        Command::Model(ModelArgs {
            command: ModelCommand::Deploy(args),
        }) => run_deploy(args),
        Command::Model(ModelArgs {
            command: ModelCommand::FromStaging(args),
        }) => run_from_staging(args),
        Command::Dax(args) => run_dax(args),
        Command::Items(args) => crate::fabric_items::run_items(args),
        Command::Clean(args) => crate::fabric_items::run_clean(args),
    }
}

/// Tokens from the environment when RFM_FABRIC_TOKEN is set, otherwise from the Azure CLI.
pub(crate) fn token_provider() -> anyhow::Result<Arc<dyn TokenProvider>> {
    rfm_fabric::environment::token_provider().context("cannot use the Azure CLI for tokens")
}

pub(crate) fn workspace_redactor(workspace_id: &str) -> Redactor {
    let mut redactor = Redactor::new();
    redactor.add(workspace_id, "<workspace-id>");
    redactor
}

/// A semantic model to query by name or id, in the workspace `workspace` (else the default
/// one), with a redactor for its ids.
pub(crate) fn model_transport(
    workspace: Option<&str>,
    model: &str,
) -> anyhow::Result<(ExecuteQueriesTransport, Redactor)> {
    let workspace_id = resolve_workspace(workspace)?;
    let mut redactor = workspace_redactor(&workspace_id);
    let http = HttpClient::new(token_provider()?);
    let model_id = if is_guid(model) {
        model.to_owned()
    } else {
        FabricClient::new(http.clone())
            .find_item(&workspace_id, model::SEMANTIC_MODEL, model)
            .map_err(|e| redactor.error(e))?
            .with_context(|| format!("there is no semantic model named `{model}`"))?
            .id
    };
    redactor.add(&model_id, "<model-id>");
    let transport =
        ExecuteQueriesTransport::new(PowerBiClient::new(http), &workspace_id, &model_id);
    Ok((transport, redactor))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeployOutput {
    #[serde(flatten)]
    report: DeployReport,
    /// Files of the folder that were not sent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ignored: Vec<String>,
}

fn run_deploy(args: &DeployArgs) -> anyhow::Result<()> {
    model::check_name(&args.name)?;
    let read = model::read_definition_dir(&args.dir)?;
    let workspace_id = resolve_workspace(args.workspace.as_deref())?;
    let redactor = workspace_redactor(&workspace_id);
    let http = HttpClient::new(token_provider()?);
    let fabric = FabricClient::new(http.clone());
    let powerbi = PowerBiClient::new(http);
    eprintln!("deploy {}", args.name);
    let report = model::deploy(
        &fabric,
        &powerbi,
        &workspace_id,
        &args.name,
        &read.definition,
        !args.no_refresh,
    )
    .map_err(|e| e.redacted(&redactor))?;
    crate::print_json(&DeployOutput {
        report,
        ignored: read.ignored,
    })
}

fn run_from_staging(args: &FromStagingArgs) -> anyhow::Result<()> {
    model::check_name(&args.name)?;
    let out = args.out.clone().unwrap_or_else(|| {
        PathBuf::from("target")
            .join("rfm-models")
            .join(&args.staging_id)
    });
    let workspace_id = resolve_workspace(args.workspace.as_deref())?;
    let http = HttpClient::new(token_provider()?);
    let fabric = FabricClient::new(http.clone());
    let onelake = OneLakeClient::new(http.clone(), &workspace_id);
    let powerbi = PowerBiClient::new(http);
    let mut options = FromStagingOptions::new(
        workspace_id,
        args.staging_id.clone(),
        args.name.clone(),
        out,
    );
    options.lakehouse_name.clone_from(&args.lakehouse);
    let report = model::from_staging(&fabric, &onelake, &powerbi, &options, &mut |line| {
        eprintln!("{line}");
    })?;
    crate::print_json(&report)?;
    if !report.passed {
        let failed: Vec<&str> = report
            .tables
            .iter()
            .filter(|t| !t.matches)
            .map(|t| t.table.as_str())
            .collect();
        bail!(
            "the model does not match the staging run: {} of {} tables differ, {} columns or tables left out",
            failed.len(),
            report.tables.len(),
            report.skipped.len()
        );
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DaxOutput {
    /// Milliseconds the query took, measured by the client.
    elapsed_ms: u64,
    /// Milliseconds each repeat took (`--repeat`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repeat_ms: Vec<u64>,
    /// The median of `repeat_ms`.
    #[serde(skip_serializing_if = "Option::is_none")]
    median_repeat_ms: Option<u64>,
    #[serde(flatten)]
    result: DaxResult,
}

fn run_dax(args: &DaxArgs) -> anyhow::Result<()> {
    let text = match (&args.query, &args.query_file) {
        (Some(text), _) => text.clone(),
        (None, Some(path)) => std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?,
        (None, None) => bail!("pass --query or --query-file"),
    };
    let mut query = DaxQuery::new(text);
    for (column, data_type) in &args.types {
        query = query.expect(column.clone(), *data_type);
    }
    let workspace_id = resolve_workspace(args.workspace.as_deref())?;
    let mut redactor = workspace_redactor(&workspace_id);
    let http = HttpClient::new(token_provider()?);
    let model_id = if is_guid(&args.model) {
        args.model.clone()
    } else {
        FabricClient::new(http.clone())
            .find_item(&workspace_id, model::SEMANTIC_MODEL, &args.model)
            .map_err(|e| redactor.error(e))?
            .with_context(|| format!("there is no semantic model named `{}`", args.model))?
            .id
    };
    redactor.add(&model_id, "<model-id>");
    if args.arrow {
        return run_arrow(args, &query.text, &workspace_id, &model_id, &redactor, http);
    }
    let transport =
        ExecuteQueriesTransport::new(PowerBiClient::new(http), &workspace_id, &model_id);
    let started = Instant::now();
    let result = transport
        .execute(&query)
        .map_err(|e| e.redacted(&redactor))?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut repeat_ms = Vec::new();
    for _ in 0..args.repeat {
        let started = Instant::now();
        transport
            .execute(&query)
            .map_err(|e| e.redacted(&redactor))?;
        repeat_ms.push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
    }
    let median_repeat_ms = {
        let mut sorted = repeat_ms.clone();
        sorted.sort_unstable();
        sorted.get(sorted.len() / 2).copied()
    };
    crate::print_json(&DaxOutput {
        elapsed_ms,
        repeat_ms,
        median_repeat_ms,
        result,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArrowOutput {
    /// Milliseconds the request took, measured by the client.
    elapsed_ms: u64,
    /// Milliseconds each repeat took (`--repeat`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repeat_ms: Vec<u64>,
    /// The median of `repeat_ms`.
    #[serde(skip_serializing_if = "Option::is_none")]
    median_repeat_ms: Option<u64>,
    /// The bytes of the answer.
    bytes: usize,
    /// Every stream of the answer, in order.
    streams: Vec<StreamOutput>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamOutput {
    columns: Vec<String>,
    types: Vec<DaxType>,
    row_count: usize,
    /// The stream ended with its end-of-stream marker.
    complete: bool,
    /// The first rows (at most 5).
    rows: Vec<Vec<rfm_fabric::dax::DaxValue>>,
}

fn run_arrow(
    args: &DaxArgs,
    text: &str,
    workspace_id: &str,
    model_id: &str,
    redactor: &Redactor,
    http: HttpClient,
) -> anyhow::Result<()> {
    let transport =
        ExecuteDaxQueriesTransport::new(PowerBiClient::new(http), workspace_id, model_id);
    let started = Instant::now();
    let body = transport.body(text).map_err(|e| e.redacted(redactor))?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut repeat_ms = Vec::new();
    for _ in 0..args.repeat {
        let started = Instant::now();
        transport.body(text).map_err(|e| e.redacted(redactor))?;
        repeat_ms.push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
    }
    let median_repeat_ms = {
        let mut sorted = repeat_ms.clone();
        sorted.sort_unstable();
        sorted.get(sorted.len() / 2).copied()
    };
    let streams = read_streams(&body)
        .context("cannot read the Arrow answer")?
        .into_iter()
        .map(|t| StreamOutput {
            columns: t.fields.iter().map(|f| f.name.clone()).collect(),
            types: t.fields.iter().map(|f| f.data_type).collect(),
            row_count: t.rows.len(),
            complete: t.complete,
            rows: t.rows.into_iter().take(5).collect(),
        })
        .collect();
    crate::print_json(&ArrowOutput {
        elapsed_ms,
        repeat_ms,
        median_repeat_ms,
        bytes: body.len(),
        streams,
    })
}

fn is_guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn run_stage(args: &StageArgs) -> anyhow::Result<()> {
    let workspace_id = resolve_workspace(args.workspace.as_deref())?;
    let mut options = StageOptions::for_lakehouse(workspace_id.clone(), &args.lakehouse)?;
    options.staging_id.clone_from(&args.staging_id);
    options.job_timeout = Duration::from_secs(args.timeout_minutes.saturating_mul(60));
    options.keep_intermediate = args.keep_intermediate;
    options.candidate_keys = args
        .keys
        .iter()
        .map(|key| CandidateKey::parse(key))
        .collect::<Result<_, _>>()?;

    let http = HttpClient::new(token_provider()?);
    let fabric = FabricClient::new(http.clone());
    let onelake = OneLakeClient::new(http, &workspace_id);
    let report = stage::stage(&fabric, &onelake, &args.workbook, &options, &mut |line| {
        eprintln!("{line}");
    })?;
    crate::print_json(&report)?;
    if report.outcome != Outcome::Pass {
        bail!("G0 did not pass: the outcome is {:?}", report.outcome);
    }
    Ok(())
}

pub(crate) fn resolve_workspace(flag: Option<&str>) -> anyhow::Result<String> {
    Ok(rfm_fabric::environment::workspace_id(flag)?)
}
