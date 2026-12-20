//! Deploying the app with the `rayfin` CLI, and checking the deployed connector path.
//!
//! The deploy runs `rayfin up` from the scratch fleet's install, in the app's directory, with a
//! Fabric token from the run's token provider in `RAYFIN_TOKEN`, and the model's workspace and
//! item id in the two variables `rayfin.yml` reads: they never reach a file. The CLI writes back
//! into the project (`rayfin.yml`, `rayfin/.env`, `rayfin/.deployments.json`,
//! `packages/frontend/.env.local`, see `docs/spikes/app-build-deploy.md` §6); every file it adds
//! is removed and every file it changes is restored, after the deployment record has been read.
//!
//! The connector check sends each query's DAX through the deployed path (the app backend's
//! `connector-invoke` route, as the deployed app does) and compares the rows with those the
//! validation endpoint returned. That path needs an app session token from the brokered
//! exchange, which needs a delegated Entra token for `Item.Execute.All`; only the `rayfin` CLI's
//! cached sign-in can mint one without a person. Without it the check is not evaluable.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rfm_fabric::fabric::FABRIC_API;
use rfm_fabric::http::{Method, Request};
use rfm_fabric::{Audience, FabricClient, HttpClient};
use rfm_validate::gates::g4::{LiveTable, QueryRunner};
use rfm_validate::gates::toolchain::NodeToolchain;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Error, util};

/// What `rayfin up` needs.
pub struct DeployOptions<'a> {
    /// The app's directory, inside an installed fleet.
    pub app: &'a Path,
    /// The fleet's root (where `node_modules` is).
    pub fleet: &'a Path,
    /// Node.
    pub toolchain: &'a NodeToolchain,
    /// The workspace to deploy into.
    pub workspace: &'a str,
    /// The app's item name.
    pub item: &'a str,
    /// A Fabric API token.
    pub token: String,
    /// The model's variables for `rayfin.yml`: name and value.
    pub model_env: Vec<(String, String)>,
}

/// What a deploy left behind, in memory only.
pub struct Deployed {
    /// Seconds `rayfin up` took.
    pub seconds: f64,
    /// The deployed site's address, if the CLI recorded one. Never written to a file.
    pub url: Option<String>,
    /// The deployment record the connector check needs, or why it could not be read.
    pub record: Result<Record, String>,
    /// The app's files the CLI added or changed, all restored, in path order.
    pub restored: Vec<String>,
}

/// The parts of the deployment record the connector check needs. Never written to a file.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    /// The app backend's API address.
    pub api_url: String,
    /// The app's publishable key.
    pub publishable_key: String,
    /// The app backend's item id.
    pub item_id: String,
}

impl std::fmt::Debug for Record {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Record { .. }")
    }
}

/// Snapshot of every file of the app outside dependencies and tool caches, build outputs included:
/// the CLI rebuilds `dist/` with the deployment's identifiers, and that build must not outlive
/// the deploy.
fn snapshot(app: &Path) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let keep = |path: &str, dir: bool| {
        !dir || {
            let name = path.rsplit('/').next().unwrap_or(path);
            !matches!(name, "node_modules" | ".temp" | ".vite")
        }
    };
    util::files(app, &keep)?
        .into_iter()
        .map(|file| Ok((file.clone(), util::read(&util::join(app, &file))?)))
        .collect()
}

/// Puts the app's files back as they were: removes what was added, restores what changed.
fn restore(app: &Path, before: &BTreeMap<String, Vec<u8>>) -> Result<Vec<String>, Error> {
    let mut touched = Vec::new();
    for (file, bytes) in snapshot(app)? {
        match before.get(&file) {
            None => {
                util::remove_file(&util::join(app, &file))?;
                touched.push(file);
            }
            Some(old) if *old != bytes => {
                util::write(&util::join(app, &file), old)?;
                touched.push(file);
            }
            Some(_) => {}
        }
    }
    for (file, bytes) in before {
        let path = util::join(app, file);
        if !path.exists() {
            util::write(&path, bytes)?;
            touched.push(file.clone());
        }
    }
    Ok(touched)
}

/// The restored files for the record: one entry per build output directory, others by name.
fn summarise(touched: Vec<String>) -> Vec<String> {
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    for file in touched {
        let parts: Vec<&str> = file.split('/').collect();
        let key = parts
            .iter()
            .position(|p| matches!(*p, "dist" | "dist-fixture"))
            .filter(|&i| i + 1 < parts.len())
            .map_or(file.clone(), |i| format!("{}/", parts[..=i].join("/")));
        *out.entry(key).or_default() += 1;
    }
    out.into_iter()
        .map(|(key, n)| {
            if key.ends_with('/') {
                format!("{key} ({n} files)")
            } else {
                key
            }
        })
        .collect()
}

/// The `rayfin` CLI's entry script in the fleet's install.
fn rayfin_cli(fleet: &Path) -> Result<PathBuf, Error> {
    let package = fleet.join("node_modules/@microsoft/rayfin-cli");
    let manifest: Value = util::read_json(&package.join("package.json"))?;
    let bin = manifest
        .get("bin")
        .and_then(|b| b.get("rayfin").or(Some(b)))
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Step("the rayfin CLI's package.json names no `rayfin` bin".into()))?;
    Ok(util::join(&package, bin))
}

/// Runs `rayfin up` and restores the app's files.
pub fn deploy(options: &DeployOptions<'_>) -> Result<Deployed, Error> {
    let cli = rayfin_cli(options.fleet)?;
    let before = snapshot(options.app)?;
    let mut command = options.toolchain.script(&cli);
    command
        .args([
            "up",
            "--workspace-id",
            options.workspace,
            "--item-name",
            options.item,
            "--yes",
        ])
        .current_dir(options.app)
        .env("RAYFIN_TOKEN", &options.token)
        .env("RAYFIN_TELEMETRY_OPTOUT", "1")
        .env("NO_COLOR", "1")
        .env("CI", "1");
    for (name, value) in &options.model_env {
        command.env(name, value);
    }
    let started = Instant::now();
    let result = util::run(&mut command, "rayfin up");
    let seconds = util::seconds(started);
    let record = read_record(options.app);
    let url = read_url(options.app);
    let restored = summarise(restore(options.app, &before)?);
    result?;
    Ok(Deployed {
        seconds,
        url,
        record: record.map_err(|e| e.to_string()),
        restored,
    })
}

/// The deployment the CLI wrote to `rayfin/.deployments.json`: the entry of `deployments` (a map
/// keyed by sanitized workspace name) that `active` names, else the only entry.
fn active_deployment(app: &Path) -> Result<Value, Error> {
    let registry: Value = util::read_json(&app.join("rayfin/.deployments.json"))?;
    let deployments = registry
        .get("deployments")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::Step("the deployment registry has no deployments".into()))?;
    let active = registry.get("active").and_then(Value::as_str);
    active
        .and_then(|key| deployments.get(key))
        .or_else(|| {
            (deployments.len() == 1)
                .then(|| deployments.values().next())
                .flatten()
        })
        .cloned()
        .ok_or_else(|| Error::Step("the deployment registry names no active deployment".into()))
}

/// A field of a deployment entry under its on-disk name (`fabricApiUrl`) or its record name
/// (`apiUrl`); empty values count as absent.
fn field<'a>(entry: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| entry.get(*name).and_then(Value::as_str))
        .filter(|value| !value.is_empty())
}

fn read_record(app: &Path) -> Result<Record, Error> {
    let entry = active_deployment(app)?;
    let need = |names: &[&str]| {
        field(&entry, names).map(str::to_owned).ok_or_else(|| {
            Error::Step(format!(
                "the active deployment has no `{}`",
                names.first().copied().unwrap_or_default()
            ))
        })
    };
    Ok(Record {
        api_url: need(&["fabricApiUrl", "apiUrl"])?,
        publishable_key: need(&["publishableKey"])?,
        item_id: need(&["fabricItemId", "itemId"])?,
    })
}

fn read_url(app: &Path) -> Option<String> {
    let entry = active_deployment(app).ok()?;
    field(&entry, &["hostingUrl"]).map(str::to_owned)
}

/// The connector check's script, run with Node from the scratch fleet so that it resolves the
/// `rayfin` CLI's sign-in and the connector's Arrow decoder from the fleet's install. It reads
/// its inputs from the environment and a queries file and prints one JSON document; no token
/// leaves the process.
const CONNECTOR_CHECK: &str = r#"import { readFileSync } from 'node:fs';
import { getRayfinAuth } from '@microsoft/rayfin-cli/_internal/auth';
import { fabricSemanticModel } from '@microsoft/rayfin-connector-fabric-semanticmodel';
import { wholeAnswers } from '@rayfin-migrate/kit/answer';

const SCOPE = 'https://analysis.windows.net/powerbi/api/Item.Execute.All';
const REFUSAL = 'EVALUATE ROW("x", ERROR("rfm: refusal probe"))';
const EMPTY = 'EVALUATE FILTER(ROW("rfm_empty", 1, "rfm_label", "x"), FALSE())';
const env = process.env;
const api = env.RFM_API_URL.replace(/\/+$/, '');
const out = { status: 'ok', queries: [] };
const print = () => process.stdout.write(`${JSON.stringify(out)}\n`);
const value = (v) => (v instanceof Date ? v.toISOString() : typeof v === 'bigint' ? Number(v) : v);
// The app's own decoding (the connector's runtime as the generated app composes it), and the
// connector package's decoding alone, reported beside it.
const pack = fabricSemanticModel();
const app = wholeAnswers({ model: pack }).model;
const decode = (runtime, payload) =>
  runtime.operations.executeQuery.invoke({ host: { type: 'standalone' }, input: {} }, async () => payload);
const outcome = (result) =>
  result.status === 'error'
    ? { error: `${result.error.category}: ${result.error.message}`, ...(result.error.code ? { code: String(result.error.code) } : {}) }
    : { rows: result.table.rows.length, columns: result.table.columns.map((c) => c.name) };

let entra;
try {
  const auth = await getRayfinAuth();
  entra = (await auth.acquireToken([SCOPE], { silentOnly: true })).token;
} catch (error) {
  out.status = 'no-token';
  out.message = `no cached rayfin sign-in could mint a token for ${SCOPE} without a person (${error instanceof Error ? error.name : 'error'})`;
  print();
  process.exit(0);
}
const common = { 'X-Publishable-Key': env.RFM_PUBLISHABLE_KEY, 'x-ms-workload-resource-moniker': env.RFM_ITEM_ID };
const started = Date.now();
const exchange = await fetch(`${api}/api/auth/v1/brokered/token`, {
  method: 'POST',
  headers: { ...common, authorization: `Bearer ${entra}` },
  redirect: 'error',
});
out.exchangeMs = Date.now() - started;
if (!exchange.ok) {
  await exchange.body?.cancel();
  out.status = 'exchange-failed';
  out.message = `the brokered token exchange answered ${exchange.status}`;
  print();
  process.exit(0);
}
const session = (await exchange.json()).accessToken;
for (const { name, dax } of JSON.parse(readFileSync(env.RFM_QUERIES, 'utf8'))) {
  const begun = Date.now();
  try {
    const response = await fetch(`${api}/connector-invoke/${encodeURIComponent(env.RFM_CONNECTOR)}`, {
      method: 'POST',
      headers: {
        ...common,
        authorization: `Bearer ${session}`,
        accept: 'application/vnd.apache.arrow.stream, application/json',
        'content-type': 'application/json',
      },
      body: JSON.stringify({ operation: 'executeQuery', input: { query: dax } }),
    });
    const type = response.headers.get('content-type') ?? '';
    if (!response.ok) {
      out.queries.push({ name, error: `HTTP ${response.status}: ${(await response.text()).slice(0, 300)}` });
      continue;
    }
    const result = await decode(app, type.includes('json') ? await response.json() : await response.arrayBuffer());
    if (result.status === 'error') {
      out.queries.push({ name, ...outcome(result) });
      continue;
    }
    out.queries.push({
      name,
      ms: Date.now() - begun,
      columns: result.table.columns.map((c) => c.name),
      rows: result.table.rows.map((row) => row.map(value)),
    });
  } catch (error) {
    out.queries.push({ name, error: error instanceof Error ? error.message : String(error) });
  }
}
// A query that refuses with `ERROR(…)` must reach the app as an error, never as an empty result;
// a query that returns no rows must reach it as a table with its columns and zero rows.
const probe = async (query) => {
  try {
    const response = await fetch(`${api}/connector-invoke/${encodeURIComponent(env.RFM_CONNECTOR)}`, {
      method: 'POST',
      headers: {
        ...common,
        authorization: `Bearer ${session}`,
        accept: 'application/vnd.apache.arrow.stream, application/json',
        'content-type': 'application/json',
      },
      body: JSON.stringify({ operation: 'executeQuery', input: { query } }),
    });
    if (!response.ok) {
      return { status: response.status, error: `HTTP ${response.status}: ${(await response.text()).slice(0, 300)}` };
    }
    const json = (response.headers.get('content-type') ?? '').includes('json');
    const body = json ? await response.json() : await response.arrayBuffer();
    return {
      status: response.status,
      app: outcome(await decode(app, json ? structuredClone(body) : body.slice(0))),
      pack: outcome(await decode(pack, body)),
    };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
};
out.refusal = await probe(REFUSAL);
out.empty = await probe(EMPTY);
print();
"#;

/// One query's rows through the deployed path.
#[derive(Debug, Deserialize)]
pub struct ConnectorQuery {
    /// The query module's name.
    pub name: String,
    /// Milliseconds the call took.
    #[serde(default)]
    pub ms: Option<u64>,
    /// Column names.
    #[serde(default)]
    pub columns: Vec<String>,
    /// Rows.
    #[serde(default)]
    pub rows: Vec<Vec<Value>>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The failure's code; `refused` for a query that refused with DAX's `ERROR(…)`.
    #[serde(default)]
    pub code: Option<String>,
}

/// What one decoding of the refusal probe's answer reported.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProbeOutcome {
    /// The error, when it reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The error's code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The rows, when it reported success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// The column names, when it reported success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<String>>,
}

/// The columns the empty probe's query returns, as the names end.
const EMPTY_COLUMNS: [&str; 2] = ["rfm_empty", "rfm_label"];

/// Why the deployed path failed the empty probe (a query that returns no rows must reach the
/// app as a table with its columns and zero rows); `None` when it did.
pub fn empty_failure(probe: Option<&RefusalProbe>) -> Option<String> {
    let Some(probe) = probe else {
        return Some("the empty-result probe did not run".into());
    };
    if let Some(error) = &probe.error {
        return Some(format!("the empty-result probe could not be sent: {error}"));
    }
    match &probe.app {
        Some(ProbeOutcome {
            rows: Some(0),
            columns: Some(columns),
            ..
        }) if columns.len() == EMPTY_COLUMNS.len()
            && columns
                .iter()
                .zip(EMPTY_COLUMNS)
                .all(|(name, want)| name.trim_end_matches(']').ends_with(want)) =>
        {
            None
        }
        Some(ProbeOutcome {
            rows: Some(rows),
            columns,
            ..
        }) => Some(format!(
            "a query that returns no rows reached the app as {rows} rows with the columns {:?}, \
             not as zero rows with the columns {EMPTY_COLUMNS:?}",
            columns.as_deref().unwrap_or_default()
        )),
        Some(ProbeOutcome {
            error: Some(error), ..
        }) => Some(format!(
            "a query that returns no rows reached the app as an error: {error}"
        )),
        _ => Some("the empty-result probe's answer was not decoded".into()),
    }
}

/// A probe sent through the deployed connector (the refusal probe: a query that raises
/// `ERROR(…)`; the empty-result probe: a query that returns no rows), its answer decoded as the
/// generated app decodes it and by the connector package alone.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RefusalProbe {
    /// The HTTP status of the call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Why the call itself failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What the app's decoding reported: it must be an error with the code `refused`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<ProbeOutcome>,
    /// What the connector package's decoder alone reported, beside the app's own decoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<ProbeOutcome>,
}

impl RefusalProbe {
    /// Why the app's decoding did not report the probe as a refusal; `None` when it did.
    pub fn failure(&self) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(format!("the refusal probe could not be sent: {error}"));
        }
        match &self.app {
            Some(app) if app.code.as_deref() == Some(QUERY_REFUSED) => None,
            Some(ProbeOutcome {
                rows: Some(rows), ..
            }) => Some(format!(
                "a query that raises ERROR reached the app as success with {rows} rows"
            )),
            Some(ProbeOutcome {
                error: Some(error), ..
            }) => Some(format!(
                "a query that raises ERROR reached the app as an error other than a refusal: {error}"
            )),
            _ => Some("the refusal probe's answer was not decoded".into()),
        }
    }

    /// Whether the connector package's decoder alone reported the refusal probe as success.
    pub fn pack_defect(&self) -> Option<bool> {
        self.pack.as_ref().map(|p| p.error.is_none())
    }
}

/// Why the deployed path failed the refusal probe; `None` when the app saw the refusal.
pub fn refusal_failure(probe: Option<&RefusalProbe>) -> Option<String> {
    match probe {
        None => Some("the refusal probe did not run".into()),
        Some(probe) => probe.failure(),
    }
}

/// The code the kit's `wholeAnswers` gives a query that refused with `ERROR(…)`.
pub const QUERY_REFUSED: &str = "refused";

/// What the connector check's script printed.
#[derive(Debug, Deserialize)]
pub struct ConnectorRun {
    /// `ok`, `no-token` or `exchange-failed`.
    pub status: String,
    /// Why not `ok`.
    #[serde(default)]
    pub message: Option<String>,
    /// Milliseconds the token exchange took.
    #[serde(default, rename = "exchangeMs")]
    pub exchange_ms: Option<u64>,
    /// Per query.
    #[serde(default)]
    pub queries: Vec<ConnectorQuery>,
    /// The refusal probe, when the session was established.
    #[serde(default)]
    pub refusal: Option<RefusalProbe>,
    /// The empty-result probe (a query that returns no rows), when the session was established.
    #[serde(default)]
    pub empty: Option<RefusalProbe>,
}

/// Runs each query through the deployed connector path. `queries` is a JSON file of
/// `[{ "name", "dax" }]`; `scratch` is where the script is written (inside the fleet).
pub fn invoke(
    fleet: &Path,
    toolchain: &NodeToolchain,
    record: &Record,
    connector: &str,
    queries: &Path,
) -> Result<ConnectorRun, Error> {
    let script = fleet.join(".rfm/connector-check.mjs");
    util::write(&script, CONNECTOR_CHECK)?;
    let mut command = toolchain.script(&script);
    command
        .current_dir(fleet)
        .env_remove("RAYFIN_TOKEN")
        .env("RAYFIN_TELEMETRY_OPTOUT", "1")
        .env("RFM_API_URL", &record.api_url)
        .env("RFM_PUBLISHABLE_KEY", &record.publishable_key)
        .env("RFM_ITEM_ID", &record.item_id)
        .env("RFM_CONNECTOR", connector)
        .env("RFM_QUERIES", queries);
    let output = util::run(&mut command, "the connector check");
    util::remove_file(&script)?;
    let output = output?;
    serde_json::from_slice(&output.stdout).map_err(|source| Error::Json {
        path: "the connector check's output".into(),
        source,
    })
}

/// Compares the rows of one query from two paths: the same columns in the same order and the
/// same rows in any order; numbers equal within a relative 1e-9, timestamps compared without a
/// trailing `Z` or zero milliseconds. Returns why they differ.
pub fn compare(
    expected_columns: &[String],
    expected: &[Vec<Value>],
    columns: &[String],
    rows: &[Vec<Value>],
) -> Option<String> {
    if expected_columns != columns {
        return Some(format!(
            "columns differ: expected {expected_columns:?}, got {columns:?}"
        ));
    }
    if expected.len() != rows.len() {
        return Some(format!("{} rows, expected {}", rows.len(), expected.len()));
    }
    let key = |row: &Vec<Value>| row.iter().map(normal).collect::<Vec<_>>().join("\u{1f}");
    let mut left: Vec<(String, &Vec<Value>)> = expected.iter().map(|r| (key(r), r)).collect();
    let mut right: Vec<(String, &Vec<Value>)> = rows.iter().map(|r| (key(r), r)).collect();
    left.sort_by(|a, b| a.0.cmp(&b.0));
    right.sort_by(|a, b| a.0.cmp(&b.0));
    for ((_, a), (_, b)) in left.iter().zip(&right) {
        if a.len() != b.len() || a.iter().zip(b.iter()).any(|(x, y)| !same(x, y)) {
            return Some(format!(
                "row {} differs from expected {}",
                Value::Array((*b).clone()),
                Value::Array((*a).clone())
            ));
        }
    }
    None
}

fn normal(value: &Value) -> String {
    match value {
        Value::Number(n) => n
            .as_f64()
            .map_or_else(|| n.to_string(), |f| format!("{:.9e}", f)),
        Value::String(s) => timestamp(s),
        other => other.to_string(),
    }
}

fn timestamp(text: &str) -> String {
    let trimmed = text.strip_suffix('Z').unwrap_or(text);
    trimmed.strip_suffix(".000").unwrap_or(trimmed).to_owned()
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
            _ => x == y,
        },
        (Value::String(x), Value::String(y)) => timestamp(x) == timestamp(y),
        _ => a == b,
    }
}

/// Reads the deployment record of the app backend `item` in `workspace` from the Fabric API, for
/// runs that did not deploy (the CLI's own record is restored away after each deploy).
///
/// # Errors
///
/// When the item does not exist or the service does not answer as expected.
pub fn lookup_record(
    http: &HttpClient,
    workspace: &str,
    item: &str,
    item_type: &str,
) -> Result<Record, Error> {
    let fabric = FabricClient::new(http.clone());
    let fail = |what: &str, e: &dyn std::fmt::Display| {
        Error::Step(format!("cannot read the app backend's {what}: {e}"))
    };
    let found = fabric
        .find_item(workspace, item_type, item)
        .map_err(|e| fail("item", &e))?
        .ok_or_else(|| Error::Step(format!("no {item_type} named {item} in the workspace")))?;
    let base = format!(
        "{FABRIC_API}/v1/workspaces/{workspace}/appBackends/{}/__private",
        found.id
    );
    let properties: Value = http
        .send(&Request::new(
            Method::Get,
            format!("{base}/extended-properties"),
            Audience::Fabric,
        ))
        .map_err(|e| fail("properties", &e))?
        .json("the app backend's properties")
        .map_err(|e| fail("properties", &e))?;
    let api_url = properties
        .get("extendedProperties")
        .unwrap_or(&properties)
        .get("BaaSEndpoint")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Step("the app backend has no API address".into()))?
        .trim_end_matches('/')
        .to_owned();
    let key = http
        .send(
            &Request::new(
                Method::Get,
                format!("{base}/publishable-key"),
                Audience::Fabric,
            )
            .header("x-ms-workload-resource-moniker", &found.id),
        )
        .map_err(|e| fail("publishable key", &e))?;
    let text = String::from_utf8_lossy(&key.body).trim().to_owned();
    let publishable_key = match serde_json::from_str::<Value>(&text) {
        Ok(Value::String(s)) => s,
        Ok(value) => value
            .get("publishableKey")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Step("the app backend returned no publishable key".into()))?,
        Err(_) => text,
    };
    Ok(Record {
        api_url,
        publishable_key,
        item_id: found.id,
    })
}

/// Builds the app's production bundle (what `rayfin up` builds and the site serves, without the
/// deployment's compiled-in defaults, which the runtime configuration overrides) into `out`.
///
/// # Errors
///
/// When the build fails.
pub fn build_bundle(
    fleet: &Path,
    app: &Path,
    toolchain: &NodeToolchain,
    out: &Path,
) -> Result<(), Error> {
    let vite = fleet.join("node_modules/vite/bin/vite.js");
    let mut command = toolchain.script(&vite);
    command
        .args(["build", "--emptyOutDir", "--logLevel", "warn", "--outDir"])
        .arg(out)
        .current_dir(app.join(rfm_validate::gates::g6::FRONTEND))
        .env("NO_COLOR", "1");
    util::run(&mut command, "the production build").map(|_| ())
}

/// The connector bridge: a Node process in the fleet's install that holds the app session (from
/// the `rayfin` CLI's cached sign-in and the brokered exchange, as the connector check does) and
/// answers one JSON line per request line. Tokens stay in its memory and the harness's; the
/// session goes to the browser only as the app itself keeps it.
const CONNECTOR_BRIDGE: &str = r#"import { createInterface } from 'node:readline';
import { performance } from 'node:perf_hooks';
import { getRayfinAuth } from '@microsoft/rayfin-cli/_internal/auth';
import { resolveFabricPortalUrl } from '@microsoft/rayfin-tools-common/_internal/index';
import { fabricSemanticModel } from '@microsoft/rayfin-connector-fabric-semanticmodel';
import { wholeAnswers } from '@rayfin-migrate/kit/answer';

const SCOPE = 'https://analysis.windows.net/powerbi/api/Item.Execute.All';
const env = process.env;
const api = env.RFM_API_URL.replace(/\/+$/, '');
const common = { 'X-Publishable-Key': env.RFM_PUBLISHABLE_KEY, 'x-ms-workload-resource-moniker': env.RFM_ITEM_ID };
// Answers are decoded as the generated app decodes them (`rayfin-client.ts` of the shell).
const model = wholeAnswers({ model: fabricSemanticModel() }).model;
const value = (v) => (v instanceof Date ? v.toISOString() : typeof v === 'bigint' ? Number(v) : v);
const claims = (jwt) => {
  try {
    return JSON.parse(Buffer.from(jwt.split('.')[1], 'base64url').toString('utf8'));
  } catch {
    return {};
  }
};
const message = (error) => (error instanceof Error ? error.message : String(error));
let auth;
let session = null;
let tenantId = null;

async function exchange() {
  const t0 = performance.now();
  let entra;
  try {
    auth ??= await getRayfinAuth();
    entra = (await auth.acquireToken([SCOPE], { silentOnly: true })).token;
  } catch (error) {
    throw new Error(`no cached rayfin sign-in could mint a token for ${SCOPE} without a person (${error instanceof Error ? error.name : 'error'})`);
  }
  const entraMs = performance.now() - t0;
  const t1 = performance.now();
  const response = await fetch(`${api}/api/auth/v1/brokered/token`, {
    method: 'POST',
    headers: { ...common, authorization: `Bearer ${entra}` },
    redirect: 'error',
  });
  if (!response.ok) {
    await response.body?.cancel();
    throw new Error(`the brokered token exchange answered ${response.status}`);
  }
  const body = await response.json();
  const exchangeMs = performance.now() - t1;
  const user = claims(entra);
  tenantId = user.tid ?? null;
  session = {
    user: { id: claims(body.accessToken).sub ?? 'unknown', email: user.upn ?? user.preferred_username ?? user.email ?? '' },
    accessToken: body.accessToken,
    refreshToken: body.refreshToken ?? null,
    expiresAt: new Date(Date.now() + (Number(body.expiresIn) || 3600) * 1000).toISOString(),
  };
  return { entraMs, exchangeMs };
}

let pending = null;
async function ready() {
  if (session) return;
  pending ??= exchange().finally(() => {
    pending = null;
  });
  await pending;
}

async function query(dax) {
  await ready();
  for (let attempt = 0; ; attempt += 1) {
    const t0 = performance.now();
    const response = await fetch(`${api}/connector-invoke/${encodeURIComponent(env.RFM_CONNECTOR)}`, {
      method: 'POST',
      headers: {
        ...common,
        authorization: `Bearer ${session.accessToken}`,
        accept: 'application/vnd.apache.arrow.stream, application/json',
        'content-type': 'application/json',
      },
      body: JSON.stringify({ operation: 'executeQuery', input: { query: dax } }),
    });
    if (response.status === 401 && attempt === 0) {
      await response.body?.cancel();
      session = null;
      await ready();
      continue;
    }
    const ttfbMs = performance.now() - t0;
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (!response.ok) {
      return { ok: false, status: response.status, error: `HTTP ${response.status}: ${new TextDecoder().decode(bytes).slice(0, 300)}` };
    }
    const type = response.headers.get('content-type') ?? '';
    const payload = type.includes('json') ? JSON.parse(new TextDecoder().decode(bytes)) : bytes;
    const result = await model.operations.executeQuery.invoke({ host: { type: 'standalone' }, input: {} }, async () => payload);
    const ms = performance.now() - t0;
    if (result.status === 'error') return { ok: false, status: response.status, error: `${result.error.category}: ${result.error.message}` };
    return {
      ok: true,
      ms,
      ttfbMs,
      bytes: bytes.length,
      columns: result.table.columns.map((c) => c.name),
      rows: result.table.rows.map((row) => row.map(value)),
    };
  }
}

async function time(url, init) {
  const t0 = performance.now();
  const response = await fetch(url, { redirect: 'manual', ...init });
  await response.arrayBuffer();
  return { ok: true, status: response.status, ms: performance.now() - t0 };
}

async function answer(request) {
  switch (request.op) {
    case 'session': {
      const timed = await exchange();
      return { ok: true, ...timed, session: JSON.stringify(session) };
    }
    case 'config':
      await ready();
      return {
        ok: true,
        config: {
          apiUrl: api,
          publishableKey: env.RFM_PUBLISHABLE_KEY,
          workspaceId: env.RFM_WORKSPACE_ID,
          itemId: env.RFM_ITEM_ID,
          portalUrl: resolveFabricPortalUrl({ backendUrl: api }).replace(/\/+$/, ''),
          ...(tenantId ? { tenantId } : {}),
        },
      };
    case 'query':
      return query(request.dax);
    case 'get':
      return time(request.url, { headers: { accept: 'text/html' } });
    case 'preflight':
      return time(`${api}/connector-invoke/${encodeURIComponent(env.RFM_CONNECTOR)}`, {
        method: 'OPTIONS',
        headers: {
          origin: request.origin,
          'access-control-request-method': 'POST',
          'access-control-request-headers': 'authorization,content-type,x-ms-workload-resource-moniker,x-publishable-key',
        },
      });
    default:
      return { ok: false, error: `unknown operation ${request.op}` };
  }
}

for await (const line of createInterface({ input: process.stdin })) {
  let request;
  try {
    request = JSON.parse(line);
  } catch (error) {
    process.stdout.write(`${JSON.stringify({ ok: false, error: message(error) })}\n`);
    continue;
  }
  answer(request)
    .catch((error) => ({ ok: false, error: message(error) }))
    .then((reply) => process.stdout.write(`${JSON.stringify({ ...reply, id: request.id })}\n`));
}
"#;

/// The longest the harness waits for one answer from the bridge.
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(120);

/// A running connector bridge. Answers requests concurrently, as the app's own client would send
/// them, matching each answer to its request by id; stopped (and its script removed) on drop.
pub struct Bridge {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    waiting: Arc<Mutex<Waiting>>,
    next: AtomicU64,
    reader: Option<JoinHandle<()>>,
    script: PathBuf,
    scrub: Vec<String>,
}

/// The requests waiting for an answer; `closed` once the bridge's output has ended.
#[derive(Default)]
struct Waiting {
    senders: HashMap<u64, mpsc::Sender<Value>>,
    closed: bool,
}

fn read_answers(stdout: ChildStdout, waiting: &Mutex<Waiting>) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Ok(answer) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = answer["id"].as_u64() else {
            continue;
        };
        let sender = waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .senders
            .remove(&id);
        if let Some(sender) = sender {
            let _ = sender.send(answer);
        }
    }
    let mut waiting = waiting.lock().unwrap_or_else(PoisonError::into_inner);
    waiting.closed = true;
    waiting.senders.clear();
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bridge { .. }")
    }
}

/// An app session from the bridge, with what it cost.
pub struct BridgeSession {
    /// The value the app keeps in its `authSession` local-storage entry. Never written to a file.
    pub session: String,
    /// Milliseconds to get the Entra token from the cached sign-in.
    pub entra_ms: f64,
    /// Milliseconds of the brokered exchange.
    pub exchange_ms: f64,
}

impl std::fmt::Debug for BridgeSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeSession")
            .field("entra_ms", &self.entra_ms)
            .field("exchange_ms", &self.exchange_ms)
            .finish_non_exhaustive()
    }
}

impl Bridge {
    /// Starts the bridge with Node from the fleet's install.
    ///
    /// # Errors
    ///
    /// When the script cannot be written or Node cannot start.
    pub fn start(
        fleet: &Path,
        toolchain: &NodeToolchain,
        record: &Record,
        workspace: &str,
        connector: &str,
    ) -> Result<Self, Error> {
        let script = fleet.join(".rfm/connector-bridge.mjs");
        util::write(&script, CONNECTOR_BRIDGE)?;
        let mut command = toolchain.script(&script);
        command
            .current_dir(fleet)
            .env_remove("RAYFIN_TOKEN")
            .env("RAYFIN_TELEMETRY_OPTOUT", "1")
            .env("NO_COLOR", "1")
            .env("RFM_API_URL", &record.api_url)
            .env("RFM_PUBLISHABLE_KEY", &record.publishable_key)
            .env("RFM_ITEM_ID", &record.item_id)
            .env("RFM_WORKSPACE_ID", workspace)
            .env("RFM_CONNECTOR", connector)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(source) => {
                let _ = std::fs::remove_file(&script);
                return Err(Error::Step(format!(
                    "cannot start the connector bridge: {source}"
                )));
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&script);
            return Err(Error::Step("the connector bridge has no pipes".into()));
        };
        let waiting = Arc::new(Mutex::new(Waiting::default()));
        let reader = std::thread::Builder::new()
            .name("connector-bridge".into())
            .spawn({
                let waiting = Arc::clone(&waiting);
                move || read_answers(stdout, &waiting)
            });
        let reader = match reader {
            Ok(reader) => reader,
            Err(source) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&script);
                return Err(Error::Step(format!(
                    "cannot read the connector bridge: {source}"
                )));
            }
        };
        Ok(Self {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            waiting,
            next: AtomicU64::new(0),
            reader: Some(reader),
            script,
            scrub: vec![
                record.api_url.clone(),
                record.item_id.clone(),
                record.publishable_key.clone(),
                workspace.to_owned(),
            ],
        })
    }

    /// Sends one request and waits for its answer; an answer with `ok: false` is an error. Many
    /// requests may be in flight at once.
    fn call(&self, request: &Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            if waiting.closed {
                return Err("the connector bridge stopped".into());
            }
            waiting.senders.insert(id, sender);
        }
        let mut request = request.clone();
        request["id"] = json!(id);
        let mut line = request.to_string();
        line.push('\n');
        let written = {
            let mut stdin = self.stdin.lock().unwrap_or_else(PoisonError::into_inner);
            stdin
                .write_all(line.as_bytes())
                .and_then(|()| stdin.flush())
        };
        if let Err(e) = written {
            self.forget(id);
            return Err(format!("the connector bridge stopped: {e}"));
        }
        let answer = match receiver.recv_timeout(BRIDGE_TIMEOUT) {
            Ok(answer) => answer,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.forget(id);
                return Err(format!(
                    "the connector bridge did not answer within {} s",
                    BRIDGE_TIMEOUT.as_secs()
                ));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("the connector bridge stopped".into());
            }
        };
        if answer["ok"].as_bool() == Some(true) {
            Ok(answer)
        } else {
            Err(self.clean(answer["error"].as_str().unwrap_or("failed")))
        }
    }

    fn forget(&self, id: u64) {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .senders
            .remove(&id);
    }

    fn clean(&self, text: &str) -> String {
        self.scrub
            .iter()
            .filter(|s| !s.is_empty())
            .fold(text.to_owned(), |t, s| t.replace(s.as_str(), "<redacted>"))
    }

    /// A new app session from the cached sign-in.
    ///
    /// # Errors
    ///
    /// When no cached sign-in can mint the token, or the exchange fails.
    pub fn session(&self) -> Result<BridgeSession, String> {
        let answer = self.call(&json!({ "op": "session" }))?;
        Ok(BridgeSession {
            session: answer["session"].as_str().unwrap_or_default().to_owned(),
            entra_ms: answer["entraMs"].as_f64().unwrap_or_default(),
            exchange_ms: answer["exchangeMs"].as_f64().unwrap_or_default(),
        })
    }

    /// The runtime configuration the deployed site serves at `/rayfin.config.json`.
    ///
    /// # Errors
    ///
    /// When the bridge cannot make a session (it reads the tenant from the sign-in).
    pub fn runtime_config(&self) -> Result<Vec<u8>, String> {
        let answer = self.call(&json!({ "op": "config" }))?;
        serde_json::to_vec(&answer["config"]).map_err(|e| e.to_string())
    }

    /// Milliseconds of a GET of `url` without credentials, and the status.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub fn get(&self, url: &str) -> Result<(u16, f64), String> {
        let answer = self.call(&json!({ "op": "get", "url": url }))?;
        Ok(timed(&answer))
    }

    /// Milliseconds of the cross-origin preflight a page on `origin` sends before a connector
    /// call, and the status.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub fn preflight(&self, origin: &str) -> Result<(u16, f64), String> {
        let answer = self.call(&json!({ "op": "preflight", "origin": origin }))?;
        Ok(timed(&answer))
    }
}

fn timed(answer: &Value) -> (u16, f64) {
    (
        answer["status"]
            .as_u64()
            .and_then(|s| u16::try_from(s).ok())
            .unwrap_or_default(),
        answer["ms"].as_f64().unwrap_or_default(),
    )
}

impl QueryRunner for Bridge {
    fn run(&self, dax: &str) -> Result<LiveTable, String> {
        let answer = self.call(&json!({ "op": "query", "dax": dax }))?;
        let columns = answer["columns"]
            .as_array()
            .map(|c| {
                c.iter()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let rows = serde_json::from_value(answer["rows"].clone()).map_err(|e| e.to_string())?;
        Ok(LiveTable { columns, rows })
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let child = self.child.get_mut().unwrap_or_else(PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        let _ = std::fs::remove_file(&self.script);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn probe(answer: Value) -> RefusalProbe {
        serde_json::from_value(answer).unwrap()
    }

    #[test]
    fn an_empty_result_must_reach_the_app_as_zero_rows_with_its_columns() {
        let table = probe(json!({
            "status": 200,
            "app": { "rows": 0, "columns": ["[rfm_empty]", "[rfm_label]"] },
        }));
        assert_eq!(empty_failure(Some(&table)), None);
        // What the validation endpoint was seen to return for an empty result: no columns.
        let bare = probe(json!({ "status": 200, "app": { "rows": 0, "columns": [] } }));
        assert!(
            empty_failure(Some(&bare))
                .unwrap()
                .contains("not as zero rows")
        );
        let rejected = probe(json!({ "app": { "error": "query: malformed answer" } }));
        assert!(
            empty_failure(Some(&rejected))
                .unwrap()
                .contains("as an error")
        );
        assert_eq!(
            empty_failure(None).as_deref(),
            Some("the empty-result probe did not run")
        );
    }

    #[test]
    fn a_refusal_reported_as_rows_fails_the_probe() {
        // The connector package's decoder alone reporting success with no rows.
        let silent = probe(json!({ "status": 200, "app": { "rows": 0 }, "pack": { "rows": 0 } }));
        assert_eq!(
            refusal_failure(Some(&silent)).as_deref(),
            Some("a query that raises ERROR reached the app as success with 0 rows")
        );
        let refused = probe(json!({
            "status": 200,
            "app": { "error": "query: rfm: refusal probe", "code": "refused" },
            "pack": { "rows": 0 },
        }));
        assert_eq!(refusal_failure(Some(&refused)), None);
        assert_eq!(refused.pack_defect(), Some(true));
        let other = probe(json!({ "app": { "error": "api: HTTP 500", "code": "500" } }));
        assert!(
            refusal_failure(Some(&other))
                .unwrap()
                .contains("other than a refusal")
        );
        assert_eq!(
            refusal_failure(None).as_deref(),
            Some("the refusal probe did not run")
        );
    }

    #[test]
    fn restore_removes_added_files_and_restores_changed_ones() {
        let app = tempfile::tempdir().unwrap();
        util::write(&app.path().join("rayfin/rayfin.yml"), "a\n").unwrap();
        util::write(&app.path().join("packages/frontend/dist/x.js"), "1").unwrap();
        let before = snapshot(app.path()).unwrap();
        util::write(&app.path().join("rayfin/rayfin.yml"), "b\n").unwrap();
        util::write(&app.path().join("rayfin/.env"), "SECRET=1\n").unwrap();
        util::write(&app.path().join("packages/frontend/.env.local"), "X=1\n").unwrap();
        util::write(&app.path().join("packages/frontend/dist/x.js"), "2").unwrap();
        util::write(&app.path().join("packages/frontend/dist/y.js"), "3").unwrap();
        let touched = summarise(restore(app.path(), &before).unwrap());
        assert_eq!(
            touched,
            [
                "packages/frontend/.env.local",
                "packages/frontend/dist/ (2 files)",
                "rayfin/.env",
                "rayfin/rayfin.yml"
            ]
        );
        assert_eq!(
            std::fs::read_to_string(app.path().join("packages/frontend/dist/x.js")).unwrap(),
            "1"
        );
        assert!(!app.path().join("packages/frontend/dist/y.js").exists());
        assert_eq!(
            std::fs::read_to_string(app.path().join("rayfin/rayfin.yml")).unwrap(),
            "a\n"
        );
        assert!(!app.path().join("rayfin/.env").exists());
    }

    #[test]
    fn the_record_is_read_from_the_active_deployment() {
        let app = tempfile::tempdir().unwrap();
        util::write(
            &app.path().join("rayfin/.deployments.json"),
            json!({
                "active": "b",
                "deployments": {
                    "a": { "fabricApiUrl": "https://a/", "fabricItemId": "1", "publishableKey": "k1" },
                    "b": { "fabricApiUrl": "https://b/", "fabricItemId": "2", "publishableKey": "k2", "hostingUrl": "https://site-b/" }
                }
            })
            .to_string(),
        )
        .unwrap();
        let record = read_record(app.path()).unwrap();
        assert_eq!(record.item_id, "2");
        assert_eq!(read_url(app.path()).as_deref(), Some("https://site-b/"));
        assert_eq!(format!("{record:?}"), "Record { .. }");

        util::write(
            &app.path().join("rayfin/.deployments.json"),
            json!({ "deployments": { "a": { "fabricApiUrl": "", "fabricItemId": "1" } } })
                .to_string(),
        )
        .unwrap();
        let error = read_record(app.path()).unwrap_err().to_string();
        assert!(error.contains("fabricApiUrl"), "{error}");
    }

    #[test]
    fn rows_compare_in_any_order_with_tolerance_and_timestamp_forms() {
        let columns = vec!["[A]".to_owned(), "[B]".to_owned()];
        let expected = vec![
            vec![json!("2019-01-01T00:00:00"), json!(1.0)],
            vec![json!("x"), json!(0.1 + 0.2)],
        ];
        let rows = vec![
            vec![json!("x"), json!(0.3)],
            vec![json!("2019-01-01T00:00:00.000Z"), json!(1)],
        ];
        assert_eq!(compare(&columns, &expected, &columns, &rows), None);
        let wrong = vec![vec![json!("x"), json!(0.4)], rows[1].clone()];
        assert!(compare(&columns, &expected, &columns, &wrong).is_some());
        let swapped = vec!["[B]".to_owned(), "[A]".to_owned()];
        assert!(
            compare(&columns, &expected, &swapped, &rows)
                .unwrap()
                .starts_with("columns differ")
        );
    }
}
