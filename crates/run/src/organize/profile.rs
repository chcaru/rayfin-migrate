//! One workbook profiled offline: read, planned on synthetic staged names, built into the app the
//! tool would generate, fingerprinted, and its data identified. No Fabric, no Tableau, no
//! capture. `fleet organize` runs it in a child process per workbook, so that a workbook that
//! crashes or hangs the profiler is a row of the report and not the end of it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::app::AppInput;
use rfm_ir::catalog::{CatalogEntry, PatternKind, Support};
use rfm_ir::gates::ToolIdentity;
use rfm_ir::plan::DataPlan;
use rfm_ir::semantic::SemanticModel;
use rfm_ir::workbook::Workbook;
use rfm_ir::workbook::datasource::{Connection, DataSource, Relation};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::fingerprint::{self, Prints, enum_name};
use crate::{Error, catalog, util};

/// Version of the profile format; a profile of another version is made again.
pub const PROFILE_VERSION: u32 = 1;

/// What profiling one workbook found, or why it found nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// [`PROFILE_VERSION`].
    pub version: u32,
    /// The key of its inputs: the tool, the file's bytes and the clock. A profile with the key
    /// of this run is not made again.
    pub key: String,
    /// The workbook's id in the inventory.
    pub id: String,
    /// The workbook file, relative to the portfolio's directory.
    pub file: String,
    /// The profiler's wall time, in seconds.
    pub seconds: f64,
    /// Why there is no entry: the profiler's error, a crash or the time limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The catalog entry (`profiled`), with its support and fingerprints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<CatalogEntry>,
    /// The identity of each data source the app's worksheets read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<DataIdentity>,
}

/// What says that two data sources are the same data. Digests only: no server, database, table
/// or file name is kept.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataIdentity {
    /// The data source, by its caption or name in the workbook.
    pub source: String,
    /// Its connection class (`federated`, `sqlproxy`, `excel-direct`, …).
    pub class: String,
    /// Its columns (not calculations).
    pub columns: usize,
    /// The digest of its sorted `name:type` columns: the data source fingerprint's schema.
    pub schema: String,
    /// The digest of where it reads from: each non-extract connection's class, server, port,
    /// database (a file's base name), schema and warehouse, lowercased, and the tables and
    /// custom SQL it reads. Absent when it reads nothing but an extract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    /// The digest of the published data source it connects to (server and name), for a
    /// `sqlproxy` connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    /// The SHA-256 of its packaged extract's bytes, when the workbook packages one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract: Option<String>,
    /// The extract's size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract_bytes: Option<u64>,
}

/// Profiles a workbook in this process. `as_of` is the clock the plan is made under (an RFC 3339
/// instant and a time zone in brackets, [`rfm_plan::Clock::parse`]):
/// without one, a worksheet that reads `TODAY()` blocks, as in a run.
///
/// # Errors
///
/// [`Error::Usage`] for an `as_of` that is not an instant and a zone; [`Error::Step`] when the workbook
/// cannot be read.
pub fn profile(
    workbook: &Path,
    as_of: Option<&str>,
    tool: ToolIdentity,
) -> Result<(CatalogEntry, Vec<DataIdentity>), Error> {
    let clock = as_of
        .map(|text| {
            rfm_plan::Clock::parse(text).ok_or_else(|| {
                Error::Usage(format!(
                    "--as-of `{text}` is not an RFC 3339 instant with a time zone in brackets"
                ))
            })
        })
        .transpose()?;
    let prepared = rfm_assemble::stages::prepare(workbook, None)
        .map_err(|error| Error::Step(format!("cannot read the workbook: {error}")))?;
    let names = rfm_plan::NameMap::synthetic(&prepared.workbook);
    let options = rfm_plan::PlanOptions {
        clock,
        ..Default::default()
    };
    let planning = rfm_plan::plan_with(
        &prepared.model,
        &names,
        &options,
        &rfm_plan::Experiments::default(),
    );
    let queries = rfm_assemble::data::DataQueries::from_plan(&planning.plan);
    let input = rfm_assemble::build(&prepared.inputs(None).with_data(&queries));
    let prints = fingerprint::app(&prepared, &input);
    let content = prepared
        .workbook
        .source
        .content_sha256
        .clone()
        .ok_or_else(|| Error::Step("the workbook's content digest is not known".into()))?;
    let mut entry = catalog::profiled(
        &input.app.package,
        &input.app.title,
        &util::file_name(workbook),
        &content,
        tool,
        &prints,
    );
    entry.support = Some(support(&planning.plan, &input));
    let data = identities(
        workbook,
        &prepared.workbook,
        &prepared.model,
        &input,
        &prints,
    );
    Ok((entry, data))
}

/// How much of the app the tool handles today, read from the plan and the built app: a worksheet
/// is ready when it is planned, has a query and is drawn without a drawing blocker. Its blockers
/// are counted once per worksheet by `<lane> <construct>`, as the portfolio counts them;
/// placeholders by the drawing construct, and `query` for a worksheet without one.
fn support(plan: &DataPlan, input: &AppInput) -> Support {
    let mut out = Support {
        worksheets: input.sheets.len(),
        planned: 0,
        with_query: 0,
        drawn: 0,
        dashboards: input.dashboards.len(),
        layers: BTreeMap::new(),
        placeholders: BTreeMap::new(),
        ready: None,
        blockers: BTreeMap::new(),
    };
    let mut ready = 0;
    for sheet in &input.sheets {
        let planned = plan.worksheets.iter().find(|w| w.worksheet == sheet.id);
        let is_planned = planned.is_some_and(|w| w.query.is_some());
        let has_query = input
            .queries
            .iter()
            .any(|q| q.sheet == sheet.id && q.dax.is_some());
        let drawn = sheet.chart.is_some() && sheet.blockers.is_empty();
        let mut keys: BTreeSet<String> = BTreeSet::new();
        for blocker in planned.into_iter().flat_map(|w| &w.blockers) {
            keys.insert(format!("data {}", blocker.construct));
        }
        let drawing: BTreeSet<&str> = sheet
            .blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect();
        for construct in &drawing {
            keys.insert(format!("drawing {construct}"));
            *out.placeholders.entry((*construct).to_owned()).or_default() += 1;
        }
        if !has_query {
            *out.placeholders.entry("query".to_owned()).or_default() += 1;
        }
        for key in keys {
            *out.blockers.entry(key).or_default() += 1;
        }
        out.planned += usize::from(is_planned);
        out.with_query += usize::from(has_query);
        out.drawn += usize::from(drawn);
        ready += usize::from(is_planned && has_query && drawn);
    }
    out.ready = Some(ready);
    out
}

/// The identity of each data source the app's worksheets read, as the data source fingerprint
/// selects them.
fn identities(
    path: &Path,
    workbook: &Workbook,
    model: &SemanticModel,
    input: &AppInput,
    prints: &Prints,
) -> Vec<DataIdentity> {
    let used: BTreeSet<&str> = input
        .queries
        .iter()
        .flat_map(|q| &q.fields)
        .filter_map(|f| model.instance(&f.instance))
        .map(|i| i.datasource.as_str())
        .collect();
    let texts: BTreeMap<&str, &str> = prints
        .patterns
        .iter()
        .filter(|p| p.kind == PatternKind::DataSource)
        .map(|p| (p.item.as_str(), p.text.as_str()))
        .collect();
    workbook
        .datasources
        .iter()
        .filter(|d| !d.is_parameters && used.contains(d.name.as_str()))
        .map(|d| {
            let source = d.caption.clone().unwrap_or_else(|| d.name.clone());
            let features = texts
                .get(source.as_str())
                .map(|t| crate::index::features(t))
                .unwrap_or_default();
            let (connection, published) = d.connection.as_ref().map_or((None, None), reads);
            let extract = extract(path, workbook, d);
            DataIdentity {
                class: d
                    .connection
                    .as_ref()
                    .map_or_else(|| "none".to_owned(), |c| enum_name(&c.class)),
                columns: features
                    .get("columns")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or_default(),
                schema: features
                    .get("schema")
                    .map(|s| (*s).to_owned())
                    .unwrap_or_default(),
                connection: connection.map(|parts| short(&parts)),
                published: published.map(|p| short(&p)),
                extract: extract.as_ref().map(|(digest, _)| digest.clone()),
                extract_bytes: extract.map(|(_, size)| size),
                source,
            }
        })
        .collect()
}

/// What a connection reads, as canonical text (non-extract connections, then tables and custom
/// SQL), and the published data source it connects to; `None` for what it does not have.
fn reads(connection: &Connection) -> (Option<String>, Option<String>) {
    let mut parts: BTreeSet<String> = BTreeSet::new();
    let mut published = None;
    let mut add = |c: &Connection| {
        let class = enum_name(&c.class);
        let lower = |v: &Option<String>| v.as_deref().unwrap_or("").to_lowercase();
        match class.as_str() {
            "hyper" => {}
            "sqlproxy" => {
                published = Some(format!("{}|{}", lower(&c.server), lower(&c.dbname)));
            }
            _ if c.server.is_some() || c.dbname.is_some() || c.filename.is_some() => {
                parts.insert(format!(
                    "{class}|{}|{}|{}|{}|{}|{}",
                    lower(&c.server),
                    lower(&c.port),
                    base_name(&lower(&c.dbname)),
                    lower(&c.schema),
                    lower(&c.warehouse),
                    base_name(&lower(&c.filename)),
                ));
            }
            _ => {}
        }
    };
    add(connection);
    for named in &connection.named_connections {
        add(&named.connection);
    }
    if parts.is_empty() {
        return (None, published);
    }
    let mut tables = BTreeSet::new();
    let mut walk = vec![&connection.relations];
    for named in &connection.named_connections {
        walk.push(&named.connection.relations);
    }
    for relations in walk {
        for relation in relations {
            collect_tables(relation, &mut tables);
        }
    }
    parts.extend(tables);
    (
        Some(parts.into_iter().collect::<Vec<_>>().join("\n")),
        published,
    )
}

fn collect_tables(relation: &Relation, out: &mut BTreeSet<String>) {
    if let Some(table) = &relation.table {
        out.insert(format!("table|{}", table.to_lowercase()));
    }
    if let Some(sql) = &relation.sql {
        let sql: Vec<&str> = sql.split_whitespace().collect();
        out.insert(format!("sql|{}", short(&sql.join(" ").to_lowercase())));
    }
    for child in &relation.children {
        collect_tables(child, out);
    }
}

/// The last component of a path written on any system.
fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The packaged extract a data source reads, by the digest of its bytes and its size: the
/// extract's own connection, or a `hyper` connection, names a file the archive holds.
fn extract(path: &Path, workbook: &Workbook, source: &DataSource) -> Option<(String, u64)> {
    let mut names: Vec<&str> = Vec::new();
    if let Some(dbname) = source
        .extract
        .as_ref()
        .filter(|e| e.enabled != Some(false))
        .and_then(|e| e.connection.as_ref())
        .and_then(|c| c.dbname.as_deref())
    {
        names.push(dbname);
    }
    if let Some(connection) = &source.connection {
        let all = std::iter::once(connection)
            .chain(connection.named_connections.iter().map(|n| &n.connection));
        for c in all {
            if enum_name(&c.class) == "hyper"
                && let Some(dbname) = c.dbname.as_deref()
            {
                names.push(dbname);
            }
        }
    }
    let asset = names.iter().find_map(|name| {
        let normalized = name.replace('\\', "/");
        let base = base_name(&normalized).to_lowercase();
        workbook
            .assets
            .iter()
            .find(|a| a.name == normalized)
            .or_else(|| {
                workbook
                    .assets
                    .iter()
                    .find(|a| base_name(&a.name).to_lowercase() == base)
            })
    })?;
    let file = std::fs::File::open(path).ok()?;
    rfm_tableau::with_asset_reader(
        std::io::BufReader::new(file),
        &asset.name,
        &rfm_tableau::Limits::default(),
        |reader, size| {
            let mut hasher = Sha256::new();
            let mut buffer = vec![0_u8; 1 << 16];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break Some((hex(&hasher.finalize()), size)),
                    Ok(n) => hasher.update(&buffer[..n]),
                    Err(_) => break None,
                }
            }
        },
    )
    .ok()
    .flatten()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn short(text: &str) -> String {
    util::sha256(text.as_bytes()).chars().take(16).collect()
}
