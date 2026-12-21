//! The generated notebooks: staging, the derive step and the statistics program.
//!
//! Each notebook's source is two cells: a configuration cell generated here (the plan as base64
//! JSON, so no quoting can break it) and a fixed program embedded verbatim. See `stage.py` for
//! the copy, the naming rule, the type mapping and the checksum; `derive.py` for the derived
//! columns; and `stats.py` for the statistics of a staged copy (read-only, versioned by its own
//! hash, written beside the staging result so that computing them never changes the staging
//! key). The staging notebook can also compute the statistics itself, after the copy is staged
//! ([`StagingPlan::statistics`]): the same two programs and `stats_inline.py`, which saves a
//! second notebook and its Spark session without changing either program or the staging key.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::encoding::base64_encode;
use crate::error::Error;
use crate::fabric::{DefinitionPart, ItemDefinition};

/// The notebook program.
pub const STAGE_PY: &str = include_str!("stage.py");

/// The derive-step program.
pub const DERIVE_PY: &str = include_str!("derive.py");

/// The cell that registers a derive plan's seed tables; prepended to [`DERIVE_PY`] only when the
/// plan has seeds.
pub const SEEDS_PY: &str = include_str!("seeds.py");

/// The statistics program (see [`crate::statistics`]).
pub const STATS_PY: &str = include_str!("stats.py");

/// The last cell of a staging notebook that computes the statistics too: it runs [`STATS_PY`] on
/// the tables just staged and never fails the job.
pub const STATS_INLINE_PY: &str = include_str!("stats_inline.py");

/// Every script that decides what a statistics document holds, on either path: the program
/// (which selects the tables and computes the statistics) and the staging notebook's cell that
/// runs it. A statistics program key is a hash of these, in this order.
pub const STATISTICS_PROGRAM: [&str; 2] = [STATS_PY, STATS_INLINE_PY];

/// The program that describes the tables a source binding names (see [`crate::bind`]); it runs
/// after [`STAGE_PY`], whose statistics it computes.
pub const BIND_PY: &str = include_str!("bind.py");

/// Every script that decides what a bind result holds: staging's program (its statistics) and
/// the bind program. A bind key covers both, in this order.
pub const BIND_PROGRAM: [&str; 2] = [STAGE_PY, BIND_PY];

/// The Python package that reads Hyper files, and the version the notebook installs.
pub const HYPER_API_PACKAGE: &str = "tableauhyperapi";
/// The pinned `tableauhyperapi` version.
pub const HYPER_API_VERSION: &str = "0.0.27579";

/// The definition part path the Notebook item expects for the `ipynb` format.
pub const NOTEBOOK_PART: &str = "notebook-content.ipynb";

/// What the notebook stages: the configuration it receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StagingPlan {
    /// The staging id; table names start with it and re-runs with it replace the tables.
    pub staging_id: String,
    /// Identifies this run; the notebook echoes it in the result document so that a result
    /// left by an earlier run is never mistaken for this one.
    pub run_id: String,
    /// The workspace id (only ever placed in the notebook inside the workspace).
    pub workspace_id: String,
    /// The lakehouse id.
    pub lakehouse_id: String,
    /// The lakehouse-relative directory for this staging id, `Files/rfm/staging/<id>`.
    pub staging_dir: String,
    /// The lakehouse-relative path of the result document.
    pub result_path: String,
    /// The package to install when it is not already available.
    pub hyper_api: HyperApi,
    /// The uploaded extracts.
    pub extracts: Vec<ExtractUpload>,
    /// Column sets to check for uniqueness.
    pub candidate_keys: Vec<CandidateKey>,
    /// Keep the intermediate parquet files.
    pub keep_intermediate: bool,
    /// A content hash of everything that determines the staged tables, chosen by the caller;
    /// echoed in the result document so that a later run can tell whether the staged copy is
    /// current without any local state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_key: Option<String>,
    /// Compute the statistics of the staged copy in the same session, after staging succeeds.
    /// Not part of `CONFIG` (the staging plan the program reads is the same with or without it),
    /// and not of the staging key: the cells it adds are their own.
    #[serde(skip)]
    pub statistics: Option<InlineStatistics>,
}

/// The statistics a staging notebook computes after staging: what the statistics plan needs
/// that the staging plan does not say. The tables are the ones staging wrote, selected by the
/// statistics program as on the separate path.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InlineStatistics {
    /// The statistics run's own id; echoed in the document's list of runs.
    pub run_id: String,
    /// The statistics program's key, recorded with the run.
    pub program: String,
    /// The lakehouse-relative path of the statistics document.
    pub result_path: String,
}

impl InlineStatistics {
    /// The statistics run `run_id` of program `program`, written to `result_path`.
    #[must_use]
    pub fn new(run_id: String, program: String, result_path: String) -> Self {
        Self {
            run_id,
            program,
            result_path,
        }
    }
}

/// What the derive notebook writes: the configuration it receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DerivePlan {
    /// The staging id whose tables are read.
    pub staging_id: String,
    /// The model id: which model tables are written (several model ids may read one staging id).
    pub model_id: String,
    /// Identifies this run; echoed in the result document.
    pub run_id: String,
    /// The workspace id (only ever placed in the notebook inside the workspace).
    pub workspace_id: String,
    /// The lakehouse id.
    pub lakehouse_id: String,
    /// The lakehouse-relative path of the result document.
    pub result_path: String,
    /// The model tables to write, in order.
    pub tables: Vec<DeriveTableSpec>,
    /// A content hash of everything that determines the model tables, chosen by the caller;
    /// echoed in the result document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_key: Option<String>,
    /// Tables the derive SQL reads that are not staged from the workbook (the gazetteer of a
    /// map's generated coordinates), uploaded beside the run and registered before the derive
    /// program runs ([`SEEDS_PY`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seeds: Vec<SeedTable>,
    /// The Delta version each source table is read at, by its name, where one is fixed: a bound
    /// table, at the version its bind result recorded ([`BindTable::version`]). A source not
    /// named is read at its latest snapshot (a staged copy, which only staging writes).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub versions: BTreeMap<String, u64>,
    /// The path under `Tables/` of each source table not at `Tables/<its name>` (a bound table
    /// in a lakehouse with schemas, `<schema>/<table>`), by the name the derive SQL reads it as.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, String>,
    /// The schema the model tables are written in (`Tables/<schema>/<deltaTable>`), in a
    /// lakehouse with schemas; absent otherwise (`Tables/<deltaTable>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_schema: Option<String>,
}

/// A seed table of the derive step: a tab-separated file in the lakehouse, read as a view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SeedTable {
    /// The view name the derive SQL reads.
    pub table: String,
    /// The lakehouse-relative path of the file (UTF-8, tab-separated, a header row, no quoting).
    pub path: String,
    /// The Spark DDL schema of the file (`level STRING, latitude DOUBLE, ...`).
    pub schema: String,
    /// The data rows the file was written with: the derive program fails, naming the seed, when
    /// it reads any other number (a missing, truncated or misparsed file reads fewer).
    pub rows: u64,
    /// Columns every row has a value in: the derive program fails, naming the seed, when a read
    /// row has none (what a row the parser could not read becomes).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
}

impl SeedTable {
    /// A seed table of `rows` data rows.
    #[must_use]
    pub fn new(table: String, path: String, schema: String, rows: u64) -> Self {
        Self {
            table,
            path,
            schema,
            rows,
            required: Vec::new(),
        }
    }

    /// The seed, whose every row has a value in each of `columns`.
    #[must_use]
    pub fn requiring(mut self, columns: Vec<String>) -> Self {
        self.required = columns;
        self
    }
}

/// The configuration of the statistics program, the same on both paths (the separate notebook's
/// `CONFIG`, the staging notebook's `STATS_CONFIG`). What is counted is not in it: the program
/// selects the tables from the staging result ([`STATS_PY`]'s `config_from_staging`), so that
/// the selection has one source and the program key covers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StatisticsPlan {
    /// The staging id whose tables are read.
    pub staging_id: String,
    /// The lakehouse-relative path of the staging result whose tables are counted; the
    /// separate notebook reads it (the staging notebook has it in hand).
    pub staging_result_path: String,
    /// Identifies this run; echoed in the document's list of runs.
    pub run_id: String,
    /// A hash of the program, chosen by the caller; recorded with the run.
    pub program: String,
    /// The workspace id (only ever placed in the notebook inside the workspace).
    pub workspace_id: String,
    /// The lakehouse id.
    pub lakehouse_id: String,
    /// The lakehouse-relative path of the statistics document.
    pub result_path: String,
    /// The relationships whose keys to count, each end over a table the program counts. Empty
    /// in the staging notebook's plan.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relationships: Vec<RelationshipKeys>,
}

/// A relationship whose keys the statistics program counts
/// ([`crate::statistics::RelationshipStatistics`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RelationshipKeys {
    /// Names the relationship in the statistics document: a hash of both ends, chosen by the
    /// caller, so that a change to either end's table or expressions is another relationship.
    pub id: String,
    /// The first end.
    pub first: KeyExpressions,
    /// The second end. Part `i` of one end is compared with part `i` of the other.
    pub second: KeyExpressions,
}

impl RelationshipKeys {
    /// The relationship `id` between the ends `first` and `second`.
    #[must_use]
    pub fn new(id: String, first: KeyExpressions, second: KeyExpressions) -> Self {
        Self { id, first, second }
    }
}

/// One end of a relationship whose keys the statistics program counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct KeyExpressions {
    /// The staged (or bound) Delta table, as the staging result names it.
    pub delta_table: String,
    /// One Spark SQL expression per part of the key, over the table's columns, as the derive
    /// step computes the part. Never empty.
    pub parts: Vec<String>,
}

impl KeyExpressions {
    /// The key `parts` of the table `delta_table`.
    #[must_use]
    pub fn new(delta_table: String, parts: Vec<String>) -> Self {
        Self { delta_table, parts }
    }
}

/// The Notebook item definition of the statistics program.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn statistics_definition(plan: &StatisticsPlan) -> Result<ItemDefinition, Error> {
    let ipynb = statistics_ipynb(plan)?;
    Ok(ItemDefinition::new(
        Some("ipynb".to_owned()),
        vec![DefinitionPart::inline(NOTEBOOK_PART, ipynb.as_bytes())],
    ))
}

/// The statistics notebook source in Jupyter `ipynb` form.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn statistics_ipynb(plan: &StatisticsPlan) -> Result<String, Error> {
    let config = serde_json::to_vec(plan).map_err(|e| {
        Error::InvalidArgument(format!("cannot serialize the statistics plan: {e}"))
    })?;
    ipynb(
        &format!("the statistics of staging id {}", plan.staging_id),
        &config,
        STATS_PY,
    )
}

/// What the bind program describes: the configuration it receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct BindPlan {
    /// The binding id; the result's `stagingId`.
    pub binding_id: String,
    /// Identifies this run; echoed in the result.
    pub run_id: String,
    /// The caller's key of the binding and the tables' versions; echoed in the result.
    pub input_key: String,
    /// The workspace id (only ever placed in the notebook inside the workspace).
    pub workspace_id: String,
    /// The lakehouse id.
    pub lakehouse_id: String,
    /// The lakehouse-relative path of the result document.
    pub result_path: String,
    /// The tables, in the binding's order.
    pub tables: Vec<BindTable>,
}

/// One table the bind program describes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct BindTable {
    /// The asset the planner lists it under (`bound:<data source name>`).
    pub extract: String,
    /// The schema of the relation it stands for.
    pub schema: String,
    /// The table of the relation it stands for.
    pub table: String,
    /// The name the run reads the table as: the bind result's `deltaTable`, the statistics
    /// document's, and the derive program's view. The table is `Tables/<deltaTable>` unless
    /// [`BindTable::path`] says otherwise.
    pub delta_table: String,
    /// The table's path under `Tables/` when it is not `delta_table` (`<schema>/<table>` in a
    /// lakehouse with schemas).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The Delta version to read (`versionAsOf`): the latest commit when the run listed the
    /// table's log ([`crate::bind::table_versions`]). The bind result records it, and the
    /// statistics and derive programs read the table at it, so that one run reads one version
    /// however the table is written meanwhile. Absent: the latest snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// The Delta columns whose row, NULL and distinct counts are computed: those the workbook
    /// reads. Every column is described (its name and type) either way. Absent: every column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<String>>,
}

impl BindTable {
    /// The table `delta_table` standing for the relation `schema`.`table` of the asset
    /// `extract`, read at its latest snapshot, every column counted.
    #[must_use]
    pub fn new(extract: String, schema: String, table: String, delta_table: String) -> Self {
        Self {
            extract,
            schema,
            table,
            delta_table,
            path: None,
            version: None,
            columns: None,
        }
    }

    /// The table at `path` under `Tables/`.
    #[must_use]
    pub fn at_path(mut self, path: String) -> Self {
        self.path = Some(path);
        self
    }

    /// The table read at Delta version `version`.
    #[must_use]
    pub fn at_version(mut self, version: u64) -> Self {
        self.version = Some(version);
        self
    }

    /// The table with only `columns` counted.
    #[must_use]
    pub fn counting(mut self, columns: Vec<String>) -> Self {
        self.columns = Some(columns);
        self
    }
}

/// The bind notebook source in Jupyter `ipynb` form: the configuration (with `RFM_NO_MAIN`, so
/// that staging's program does not run), [`STAGE_PY`], then [`BIND_PY`].
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn bind_ipynb(plan: &BindPlan) -> Result<String, Error> {
    let config = serde_json::to_vec(plan)
        .map_err(|e| Error::InvalidArgument(format!("cannot serialize the bind plan: {e}")))?;
    let first = format!(
        "{}RFM_NO_MAIN = True\n",
        config_cell(&format!("binding id {}", plan.binding_id), &config)
    );
    notebook(&[&first, STAGE_PY, BIND_PY])
}

/// The Notebook item definition of the bind program.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn bind_definition(plan: &BindPlan) -> Result<ItemDefinition, Error> {
    let ipynb = bind_ipynb(plan)?;
    Ok(ItemDefinition::new(
        Some("ipynb".to_owned()),
        vec![DefinitionPart::inline(NOTEBOOK_PART, ipynb.as_bytes())],
    ))
}

/// One model table the derive step writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DeriveTableSpec {
    /// The model table, for the report.
    pub table: String,
    /// The staged Delta table the statement reads, registered as a view under this name.
    pub source_table: String,
    /// The Delta table written (replaced when it exists).
    pub delta_table: String,
    /// The Spark SQL `SELECT` statement.
    pub sql: String,
    /// Other staged Delta tables the statement reads, each registered as a view under its name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    /// When the statement keeps only some rows, a statement counting them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept_sql: Option<String>,
    /// Counts rows after the many-to-one lookups, before any row filters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lookup_rows_sql: Option<String>,
    /// When the statement writes dates the model cannot hold as null, a statement counting
    /// them per column: one row, a count per date or date-time column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unheld_sql: Option<String>,
    /// When the statement geocodes places, a statement counting per geocoded column the members
    /// the gazetteer resolves, finds ambiguous or does not know, and those a GeoNames city
    /// places: one row, columns named `<Delta column>:<count>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geocode_sql: Option<String>,
}

impl DeriveTableSpec {
    /// A table to derive.
    #[must_use]
    pub fn new(table: String, source_table: String, delta_table: String, sql: String) -> Self {
        Self {
            table,
            source_table,
            delta_table,
            sql,
            reads: Vec::new(),
            kept_sql: None,
            lookup_rows_sql: None,
            unheld_sql: None,
            geocode_sql: None,
        }
    }

    /// The table, whose geocoded columns `geocode_sql` counts.
    #[must_use]
    pub fn counting_geocoded(mut self, geocode_sql: Option<String>) -> Self {
        self.geocode_sql = geocode_sql;
        self
    }

    /// The table, whose statement writes as null the dates `unheld_sql` counts.
    #[must_use]
    pub fn counting_unheld(mut self, unheld_sql: Option<String>) -> Self {
        self.unheld_sql = unheld_sql;
        self
    }

    /// The table, reading `reads` besides its source table.
    #[must_use]
    pub fn reading(mut self, reads: Vec<String>) -> Self {
        self.reads = reads;
        self
    }

    /// The table, whose statement keeps the rows `kept_sql` counts.
    #[must_use]
    pub fn keeping(mut self, kept_sql: Option<String>) -> Self {
        self.kept_sql = kept_sql;
        self
    }

    /// The table, whose pre-filter lookup must preserve its source row count.
    #[must_use]
    pub fn checking_lookup_rows(mut self, lookup_rows_sql: Option<String>) -> Self {
        self.lookup_rows_sql = lookup_rows_sql;
        self
    }
}

/// The package and version of the Hyper API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct HyperApi {
    /// The package name.
    pub package: String,
    /// The exact version.
    pub version: String,
}

impl Default for HyperApi {
    fn default() -> Self {
        Self {
            package: HYPER_API_PACKAGE.to_owned(),
            version: HYPER_API_VERSION.to_owned(),
        }
    }
}

/// One uploaded extract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ExtractUpload {
    /// The asset path inside the workbook archive.
    pub asset: String,
    /// The lakehouse-relative path of the uploaded file.
    pub path: String,
    /// The extract's short name, used in table names when a workbook has several extracts.
    pub slug: String,
}

impl ExtractUpload {
    /// An upload description.
    #[must_use]
    pub fn new(asset: String, path: String, slug: String) -> Self {
        Self { asset, path, slug }
    }
}

/// A set of columns expected to identify rows of a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CandidateKey {
    /// The table, as `<schema>.<table>` or `<table>` (original Hyper names).
    pub table: String,
    /// The original column names.
    pub columns: Vec<String>,
}

impl CandidateKey {
    /// Parses `<table>:<column>[,<column>...]`, where the table may be `<schema>.<table>`.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when the text does not have that shape.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let invalid = || {
            Error::InvalidArgument(format!(
                "candidate key `{text}` is not `<table>:<column>[,<column>...]`"
            ))
        };
        let (table, columns) = text.rsplit_once(':').ok_or_else(invalid)?;
        let columns: Vec<String> = columns.split(',').map(|c| c.trim().to_owned()).collect();
        if table.trim().is_empty() || columns.iter().any(String::is_empty) {
            return Err(invalid());
        }
        Ok(Self {
            table: table.trim().to_owned(),
            columns,
        })
    }
}

/// Folds a name the way the notebook does for table names: NFKD is approximated by dropping
/// non-ASCII characters, ASCII letters are lowercased, and runs of anything else become `_`.
#[must_use]
pub fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut gap = false;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('_');
            }
            gap = false;
            out.push(c.to_ascii_lowercase());
        } else if c.is_ascii() || !c.is_alphanumeric() {
            gap = true;
        }
    }
    out
}

/// The notebook source in Jupyter `ipynb` form, as the Notebook item accepts it.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn notebook_ipynb(plan: &StagingPlan) -> Result<String, Error> {
    let config = serde_json::to_vec(plan)
        .map_err(|e| Error::InvalidArgument(format!("cannot serialize the staging plan: {e}")))?;
    let label = format!("staging id {}", plan.staging_id);
    let Some(statistics) = &plan.statistics else {
        return ipynb(&label, &config, STAGE_PY);
    };
    let stats = serde_json::to_vec(&StatisticsPlan {
        staging_id: plan.staging_id.clone(),
        staging_result_path: plan.result_path.clone(),
        run_id: statistics.run_id.clone(),
        program: statistics.program.clone(),
        workspace_id: plan.workspace_id.clone(),
        lakehouse_id: plan.lakehouse_id.clone(),
        result_path: statistics.result_path.clone(),
        relationships: Vec::new(),
    })
    .map_err(|e| Error::InvalidArgument(format!("cannot serialize the statistics plan: {e}")))?;
    let first = format!("{}RFM_NO_MAIN = True\n", config_cell(&label, &config));
    let run = format!(
        "RFM_STAGE_RESULT = main(CONFIG)\n\
         STATS_CONFIG = json.loads(base64.b64decode(\"{}\").decode(\"utf-8\"))\n",
        base64_encode(&stats)
    );
    notebook(&[&first, STAGE_PY, &run, STATS_PY, STATS_INLINE_PY])
}

/// The derive notebook source in Jupyter `ipynb` form.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn derive_ipynb(plan: &DerivePlan) -> Result<String, Error> {
    let config = serde_json::to_vec(plan)
        .map_err(|e| Error::InvalidArgument(format!("cannot serialize the derive plan: {e}")))?;
    let program = if plan.seeds.is_empty() {
        DERIVE_PY.to_owned()
    } else {
        format!("{SEEDS_PY}\n\n{DERIVE_PY}")
    };
    ipynb(
        &format!(
            "model id {} (staging id {})",
            plan.model_id, plan.staging_id
        ),
        &config,
        &program,
    )
}

/// The Notebook item definition of the derive step.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn derive_definition(plan: &DerivePlan) -> Result<ItemDefinition, Error> {
    let ipynb = derive_ipynb(plan)?;
    Ok(ItemDefinition::new(
        Some("ipynb".to_owned()),
        vec![DefinitionPart::inline(NOTEBOOK_PART, ipynb.as_bytes())],
    ))
}

/// The Notebook item definition of any program in the generated form: a first cell that
/// defines `CONFIG` from `config` (JSON bytes), then `program`. Used by tools outside the
/// migration path (the scale fixture's generator) that run their own notebook.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the notebook cannot be serialized.
pub fn program_definition(
    label: &str,
    config: &[u8],
    program: &str,
) -> Result<ItemDefinition, Error> {
    let ipynb = ipynb(label, config, program)?;
    Ok(ItemDefinition::new(
        Some("ipynb".to_owned()),
        vec![DefinitionPart::inline(NOTEBOOK_PART, ipynb.as_bytes())],
    ))
}

fn ipynb(label: &str, config: &[u8], program: &str) -> Result<String, Error> {
    notebook(&[&config_cell(label, config), program])
}

fn config_cell(label: &str, config: &[u8]) -> String {
    format!(
        "# Generated by rayfin-migrate for {label}.\n\
         import base64, json\n\
         CONFIG = json.loads(base64.b64decode(\"{config}\").decode(\"utf-8\"))\n",
        config = base64_encode(config),
    )
}

fn notebook(cells: &[&str]) -> Result<String, Error> {
    let notebook = serde_json::json!({
        "nbformat": 4,
        "nbformat_minor": 5,
        "metadata": {
            "language_info": { "name": "python" },
            "kernel_info": { "name": "synapse_pyspark" },
            "kernelspec": { "name": "synapse_pyspark", "display_name": "Synapse PySpark" },
            "dependencies": {}
        },
        "cells": cells.iter().map(|c| code_cell(c)).collect::<Vec<_>>()
    });
    serde_json::to_string_pretty(&notebook)
        .map_err(|e| Error::InvalidArgument(format!("cannot serialize the notebook: {e}")))
}

fn code_cell(source: &str) -> serde_json::Value {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    serde_json::json!({
        "cell_type": "code",
        "execution_count": null,
        "metadata": {},
        "outputs": [],
        "source": lines
    })
}

/// The Notebook item definition for the plan.
///
/// # Errors
///
/// [`Error::InvalidArgument`] if the plan cannot be serialized.
pub fn notebook_definition(plan: &StagingPlan) -> Result<ItemDefinition, Error> {
    let ipynb = notebook_ipynb(plan)?;
    Ok(ItemDefinition::new(
        Some("ipynb".to_owned()),
        vec![DefinitionPart::inline(NOTEBOOK_PART, ipynb.as_bytes())],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::base64_decode;

    fn plan() -> StagingPlan {
        StagingPlan {
            staging_id: "lod".to_owned(),
            run_id: "r1".to_owned(),
            workspace_id: "ws".to_owned(),
            lakehouse_id: "lh".to_owned(),
            staging_dir: "Files/rfm/staging/lod".to_owned(),
            result_path: "Files/rfm/staging/lod/g0.json".to_owned(),
            hyper_api: HyperApi::default(),
            extracts: vec![ExtractUpload::new(
                "Data/Extracts/a \"b\".hyper".to_owned(),
                "Files/rfm/staging/lod/extracts/a_b.hyper".to_owned(),
                "a_b".to_owned(),
            )],
            candidate_keys: vec![CandidateKey::parse("Extract.Extract:Row ID").unwrap()],
            keep_intermediate: false,
            input_key: Some("k1".to_owned()),
            statistics: None,
        }
    }

    fn cells(ipynb: &str) -> Vec<String> {
        let notebook: serde_json::Value = serde_json::from_str(ipynb).unwrap();
        notebook["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cell| {
                cell["source"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap())
                    .collect()
            })
            .collect()
    }

    fn decoded(cell: &str, name: &str) -> serde_json::Value {
        let encoded = cell
            .split(&format!("{name} = json.loads(base64.b64decode(\""))
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        serde_json::from_slice(&base64_decode(encoded).unwrap()).unwrap()
    }

    #[test]
    fn a_staging_notebook_computes_the_statistics_in_cells_of_their_own() {
        let without = notebook_ipynb(&plan()).unwrap();
        let mut with = plan();
        with.statistics = Some(InlineStatistics::new(
            "s1".into(),
            "p1".into(),
            "Files/rfm/staging/lod/stats.json".into(),
        ));
        let with = notebook_ipynb(&with).unwrap();
        let (before, after) = (cells(&without), cells(&with));
        assert_eq!(before.len(), 2);
        assert_eq!(after.len(), 5);
        // The staging plan and the programs are the same; the staging program never runs by
        // itself, and runs before the statistics are defined.
        assert_eq!(decoded(&before[0], "CONFIG"), decoded(&after[0], "CONFIG"));
        assert!(after[0].starts_with(before[0].as_str()));
        assert!(after[0].ends_with("RFM_NO_MAIN = True\n"));
        assert_eq!(after[1], STAGE_PY);
        assert!(after[2].starts_with("RFM_STAGE_RESULT = main(CONFIG)\n"));
        assert_eq!(
            decoded(&after[2], "STATS_CONFIG"),
            // The separate notebook's CONFIG, field for field.
            serde_json::to_value(StatisticsPlan {
                staging_id: "lod".to_owned(),
                staging_result_path: "Files/rfm/staging/lod/g0.json".to_owned(),
                run_id: "s1".to_owned(),
                program: "p1".to_owned(),
                workspace_id: "ws".to_owned(),
                lakehouse_id: "lh".to_owned(),
                result_path: "Files/rfm/staging/lod/stats.json".to_owned(),
                relationships: Vec::new(),
            })
            .unwrap()
        );
        assert_eq!(after[3], STATS_PY);
        assert_eq!(after[4], STATS_INLINE_PY);
        for program in [STAGE_PY, STATS_PY] {
            assert!(program.contains("if not globals().get(\"RFM_NO_MAIN\"):"));
        }
        // One selection of what is counted, in the program both paths run; the inline cell
        // and the separate entry point each hand it a staging result.
        assert!(STATS_PY.contains("main(config_from_staging(CONFIG, read_staging(CONFIG)))"));
        assert!(STATS_INLINE_PY.contains("main(config_from_staging(plan, result))"));
        for selection in ["deltaType", "\"succeeded\"", "stagingRunId", "tables"] {
            assert!(!STATS_INLINE_PY.contains(selection), "{selection}");
        }
        assert!(!STATS_INLINE_PY.contains('\r'));
    }

    #[test]
    fn the_definition_is_an_ipynb_part_with_the_plan_and_the_program() {
        let definition = notebook_definition(&plan()).unwrap();
        assert_eq!(definition.format.as_deref(), Some("ipynb"));
        assert_eq!(definition.parts.len(), 1);
        assert_eq!(definition.parts[0].path, NOTEBOOK_PART);
        let ipynb = base64_decode(&definition.parts[0].payload).unwrap();
        let notebook: serde_json::Value = serde_json::from_slice(&ipynb).unwrap();
        assert_eq!(notebook["nbformat"], 4);
        assert_eq!(
            notebook["metadata"]["kernel_info"]["name"],
            "synapse_pyspark"
        );
        let cells = notebook["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 2);

        let source = |i: usize| -> String {
            cells[i]["source"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l.as_str().unwrap())
                .collect()
        };
        assert_eq!(source(1), STAGE_PY);
        let config = source(0);
        let encoded = config
            .split("b64decode(\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        let decoded: serde_json::Value =
            serde_json::from_slice(&base64_decode(encoded).unwrap()).unwrap();
        assert_eq!(decoded["stagingId"], "lod");
        assert_eq!(decoded["resultPath"], "Files/rfm/staging/lod/g0.json");
        assert_eq!(decoded["hyperApi"]["version"], HYPER_API_VERSION);
        assert_eq!(
            decoded["extracts"][0]["asset"],
            "Data/Extracts/a \"b\".hyper"
        );
        assert_eq!(decoded["candidateKeys"][0]["table"], "Extract.Extract");
        assert_eq!(decoded["candidateKeys"][0]["columns"][0], "Row ID");
        assert_eq!(decoded["inputKey"], "k1");
        assert!(STAGE_PY.contains("\"inputKey\": config.get(\"inputKey\")"));
    }

    #[test]
    fn the_program_calls_main_with_the_config_cell() {
        assert!(STAGE_PY.contains("main(CONFIG)"));
        assert!(STAGE_PY.contains("def write_result"));
        assert!(!STAGE_PY.contains('\r'));
    }

    #[test]
    fn staging_overwrites_only_a_table_it_wrote_and_marks_each_one_it_writes() {
        // The rule: nothing there, a table this staging id's previous result names, or a table
        // whose rfm.stagingId is this staging id. Anything else is refused.
        assert!(STAGE_PY.contains(
            "    if owner is None:\n        return True\n    \
             return name in previous_tables or owner == staging_id\n"
        ));
        let body = STAGE_PY
            .split("def stage_table(")
            .nth(1)
            .and_then(|rest| rest.split("\ndef ").next())
            .unwrap();
        let at = |text: &str| {
            body.find(text)
                .unwrap_or_else(|| panic!("stage_table lacks {text}"))
        };
        // Decided before anything is exported or written, and a refused name is not recorded as
        // the run's table, so no later run reads it from the result document as its own.
        let guard =
            at("if not may_overwrite(delta_name, config[\"stagingId\"], previous_tables, owner):");
        assert!(at("owner = table_owner(spark_session, path)") < guard);
        assert!(guard < at("record[\"refusedTable\"] = delta_name"));
        assert!(at("raise RuntimeError(") < at("record[\"deltaTable\"] = delta_name"));
        assert!(at("record[\"deltaTable\"] = delta_name") < at("COPY (SELECT"));
        // Every table written carries the staging id that wrote it.
        let write = at(".save(path)");
        let mark = at("SET TBLPROPERTIES (%s = %s)");
        assert!(guard < write && write < mark);
        assert!(body[mark..].starts_with(
            "SET TBLPROPERTIES (%s = %s)\" % (\n                path, sql_text(OWNER_PROPERTY), \
             sql_text(config[\"stagingId\"])))"
        ));
        assert!(STAGE_PY.contains("OWNER_PROPERTY = \"rfm.stagingId\""));
        // The names a previous run owns are the deltaTable entries of its result only.
        assert!(STAGE_PY.contains(
            "return [t[\"deltaTable\"] for t in previous.get(\"tables\", []) if t.get(\"deltaTable\")]"
        ));
    }

    #[test]
    fn the_derive_definition_carries_the_sql_and_the_program() {
        let plan = DerivePlan {
            staging_id: "lod".to_owned(),
            model_id: "lod_a".to_owned(),
            run_id: "r1".to_owned(),
            workspace_id: "ws".to_owned(),
            lakehouse_id: "lh".to_owned(),
            result_path: "Files/rfm/models/lod_a/derive.json".to_owned(),
            tables: vec![DeriveTableSpec::new(
                "Orders".to_owned(),
                "lod_extract".to_owned(),
                "lod_a__lod_extract_model".to_owned(),
                "SELECT\n    CAST(`a` AS BIGINT) AS `a`\nFROM `lod_extract`".to_owned(),
            )],
            input_key: Some("k2".to_owned()),
            seeds: Vec::new(),
            versions: BTreeMap::new(),
            sources: BTreeMap::new(),
            table_schema: None,
        };
        let definition = derive_definition(&plan).unwrap();
        let ipynb = base64_decode(&definition.parts[0].payload).unwrap();
        let notebook: serde_json::Value = serde_json::from_slice(&ipynb).unwrap();
        let program: String = notebook["cells"][1]["source"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        assert_eq!(program, DERIVE_PY);
        let config: String = notebook["cells"][0]["source"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        let encoded = config.split("b64decode(\"").nth(1).unwrap();
        let encoded = encoded.split('"').next().unwrap();
        let decoded: serde_json::Value =
            serde_json::from_slice(&base64_decode(encoded).unwrap()).unwrap();
        assert_eq!(
            decoded["tables"][0]["deltaTable"],
            "lod_a__lod_extract_model"
        );
        assert_eq!(decoded["modelId"], "lod_a");
        assert_eq!(decoded["inputKey"], "k2");
        assert!(config.contains("model id lod_a (staging id lod)"));
        assert!(DERIVE_PY.contains("\"inputKey\": config.get(\"inputKey\")"));
        assert!(DERIVE_PY.contains("\"modelId\": config[\"modelId\"]"));
        assert!(
            decoded["tables"][0]["sql"]
                .as_str()
                .unwrap()
                .contains("CAST(")
        );
        assert!(DERIVE_PY.contains("main(CONFIG)"));
        assert!(DERIVE_PY.contains("parquet.vorder.default"));
        assert!(!DERIVE_PY.contains('\r'));
        assert!(!config.contains("seeds"));
        assert!(!config.contains("versions"));
        assert!(!config.contains("sources"));
        assert!(!config.contains("tableSchema"));
    }

    #[test]
    fn a_plan_in_a_lakehouse_with_schemas_names_the_source_paths_and_the_model_schema() {
        let plan = DerivePlan {
            staging_id: "b".to_owned(),
            model_id: "b".to_owned(),
            run_id: "r1".to_owned(),
            workspace_id: "ws".to_owned(),
            lakehouse_id: "lh".to_owned(),
            result_path: "Files/rfm/models/b/derive.json".to_owned(),
            tables: Vec::new(),
            input_key: None,
            seeds: Vec::new(),
            versions: BTreeMap::new(),
            sources: BTreeMap::from([("sales__orders".to_owned(), "sales/orders".to_owned())]),
            table_schema: Some("dbo".to_owned()),
        };
        let config = serde_json::to_value(&plan).unwrap();
        assert_eq!(config["sources"]["sales__orders"], "sales/orders");
        assert_eq!(config["tableSchema"], "dbo");
        // The program registers each source under its name, read from its path, and writes the
        // model tables under the schema.
        assert!(DERIVE_PY.contains("paths = config.get(\"sources\", {})"));
        assert!(DERIVE_PY.contains("\"/Tables/\" + paths.get(source, source)"));
        assert!(DERIVE_PY.contains("frame.createOrReplaceTempView(source)"));
        assert!(DERIVE_PY.contains("schema = config.get(\"tableSchema\")"));
        assert!(DERIVE_PY.contains(
            "\"/Tables/\" + (schema + \"/\" if schema else \"\") + table[\"deltaTable\"]"
        ));
        let bound = BindTable::new(
            "bound:ds".to_owned(),
            "Extract".to_owned(),
            "Orders".to_owned(),
            "sales__orders".to_owned(),
        );
        assert!(serde_json::to_value(&bound).unwrap().get("path").is_none());
        let bound = serde_json::to_value(bound.at_path("sales/orders".to_owned())).unwrap();
        assert_eq!(bound["path"], "sales/orders");
        assert!(BIND_PY.contains("\"Tables/\" + entry.get(\"path\", entry[\"deltaTable\"])"));
        assert!(STATS_PY.contains("\"Tables/\" + table.get(\"path\", table[\"deltaTable\"])"));
    }

    #[test]
    fn a_plan_with_seeds_registers_them_before_the_derive_program() {
        let mut plan = DerivePlan {
            staging_id: "mp".to_owned(),
            model_id: "mp".to_owned(),
            run_id: "r1".to_owned(),
            workspace_id: "ws".to_owned(),
            lakehouse_id: "lh".to_owned(),
            result_path: "Files/rfm/models/mp/derive.json".to_owned(),
            tables: Vec::new(),
            input_key: None,
            seeds: vec![
                SeedTable::new(
                    "rfm_gazetteer".to_owned(),
                    "Files/rfm/seeds/rfm_gazetteer.tsv".to_owned(),
                    "level STRING, latitude DOUBLE".to_owned(),
                    2,
                )
                .requiring(vec!["level".to_owned()]),
            ],
            versions: BTreeMap::new(),
            sources: BTreeMap::new(),
            table_schema: None,
        };
        let program = |plan: &DerivePlan| -> String {
            let definition = derive_definition(plan).unwrap();
            let ipynb = base64_decode(&definition.parts[0].payload).unwrap();
            let notebook: serde_json::Value = serde_json::from_slice(&ipynb).unwrap();
            notebook["cells"][1]["source"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l.as_str().unwrap())
                .collect()
        };
        let seeded = program(&plan);
        assert!(seeded.starts_with(SEEDS_PY));
        assert!(seeded.ends_with(DERIVE_PY));
        assert!(!SEEDS_PY.contains('\r'));
        let config = serde_json::to_value(&plan).unwrap();
        assert_eq!(config["seeds"][0]["rows"], 2);
        assert_eq!(config["seeds"][0]["required"][0], "level");
        plan.seeds.clear();
        assert_eq!(program(&plan), DERIVE_PY);
    }

    #[test]
    fn a_seed_is_read_strictly_counted_and_never_taken_from_a_staged_table() {
        // A row the parser cannot read is an error, not a row of nulls; the rows read are
        // counted against those written; a seed is registered by the derive program, which
        // writes the result document when it fails, not at load time, when nothing would.
        assert!(SEEDS_PY.contains(".option(\"mode\", \"FAILFAST\")"));
        assert!(SEEDS_PY.contains("if row[0] != seed[\"rows\"]:"));
        assert!(SEEDS_PY.contains("for column, n in zip(required, row[1:]):"));
        assert!(SEEDS_PY.contains("raise SeedError(\"the seed table %s has %d rows; its file"));
        assert!(!SEEDS_PY.contains("register_seeds(CONFIG)"));
        assert!(DERIVE_PY.contains("register(config, spark_session, result[\"seeds\"])"));
        assert!(DERIVE_PY.contains("raise RuntimeError(\"the plan has seed tables but"));
        assert!(DERIVE_PY.contains("if source not in sources and source not in seed_tables:"));
        assert!(DERIVE_PY.contains("record[\"geocoded\"]"));
    }

    #[test]
    fn slugs_match_the_notebook_rule_for_ascii() {
        assert_eq!(
            slug("federated_15hhizi09uc3tw1go9meh1"),
            "federated_15hhizi09uc3tw1go9meh1"
        );
        assert_eq!(slug("Sample - Superstore"), "sample_superstore");
        assert_eq!(slug("  #Tableau Temp_ "), "tableau_temp");
        assert_eq!(
            slug("cb_objects+ (crunchbase_project)"),
            "cb_objects_crunchbase_project"
        );
        assert_eq!(slug("Été"), "t");
        assert_eq!(slug("--"), "");
    }

    #[test]
    fn candidate_keys_are_parsed() {
        let key = CandidateKey::parse("Extract.Orders:Order ID, Product ID").unwrap();
        assert_eq!(key.table, "Extract.Orders");
        assert_eq!(key.columns, ["Order ID", "Product ID"]);
        assert!(CandidateKey::parse("no-columns").is_err());
        assert!(CandidateKey::parse("t:a,,b").is_err());
        assert!(CandidateKey::parse(":a").is_err());
    }
}
