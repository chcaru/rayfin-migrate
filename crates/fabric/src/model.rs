//! Semantic models: deploying a TMDL definition, reframing it so that it can be queried, and
//! building a Direct Lake model over the Delta tables of a staging run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rfm_model::{ColumnSpec, DataType, DefinitionFile, DirectLakeSource, ModelSpec, TableSpec};
use serde::Serialize;

use crate::dax::{DaxError, DaxQuery, DaxTransport, DaxType, DaxValue, ExecuteQueriesTransport};
use crate::error::Error;
use crate::fabric::{DefinitionPart, FabricClient, ItemDefinition};
use crate::g0::StagingResult;
use crate::onelake::OneLakeClient;
use crate::powerbi::{PowerBiClient, RefreshOutcome};
use crate::redact::Redactor;
use crate::stage::DEFAULT_LAKEHOUSE;

/// The default prefix of the semantic models this tool creates. Any `rfm_<scope>_model_`
/// prefix is accepted (see [`check_name`]).
pub const MODEL_PREFIX: &str = "rfm_spike_model_";
/// The Fabric item type of a semantic model.
pub const SEMANTIC_MODEL: &str = "SemanticModel";
/// The culture of models built from staging runs.
pub const DEFAULT_CULTURE: &str = "en-US";

/// Why a model could not be deployed or checked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ModelError {
    /// An option is not acceptable.
    #[error("invalid option: {0}")]
    InvalidOption(String),
    /// The model description is invalid or the TMDL cannot be written.
    #[error(transparent)]
    Definition(#[from] rfm_model::Error),
    /// A definition file cannot be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The file or directory.
        path: PathBuf,
        /// The cause.
        source: std::io::Error,
    },
    /// The staging result is missing or unusable.
    #[error("staging result: {0}")]
    Staging(String),
    /// A Fabric or Power BI call failed.
    #[error("{step}: {source}")]
    Fabric {
        /// What was being done.
        step: String,
        /// The cause.
        source: Error,
    },
}

impl ModelError {
    /// The error with every id the redactor knows replaced in its text.
    #[must_use]
    pub fn redacted(self, redactor: &Redactor) -> Self {
        match self {
            Self::Fabric { step, source } => Self::Fabric {
                step,
                source: redactor.error(source),
            },
            Self::Staging(message) => Self::Staging(redactor.text(&message)),
            other => other,
        }
    }
}

fn step(step: &str) -> impl FnOnce(Error) -> ModelError {
    let step = step.to_owned();
    move |source| ModelError::Fabric { step, source }
}

/// A `TMDL` item definition from written definition files.
#[must_use]
pub fn definition(files: &[DefinitionFile]) -> ItemDefinition {
    ItemDefinition::new(
        Some("TMDL".to_owned()),
        files
            .iter()
            .map(|f| DefinitionPart::inline(f.path.clone(), f.content.as_bytes()))
            .collect(),
    )
}

/// A definition read from a TMDL folder, and the files that were left out.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DefinitionDir {
    /// The definition: `definition.pbism`, `diagramLayout.json` when present, and every file
    /// under `definition/`, in path order.
    pub definition: ItemDefinition,
    /// Files of the folder that are not definition parts (for example `.platform`, which
    /// would rename the item), as relative paths.
    pub ignored: Vec<String>,
}

/// Reads a TMDL folder as written by [`rfm_model::write_tmdl_dir`] or exported by Fabric.
///
/// # Errors
///
/// [`ModelError::Read`] when the folder cannot be read; [`ModelError::InvalidOption`] when it
/// has no `definition.pbism`.
pub fn read_definition_dir(dir: &Path) -> Result<DefinitionDir, ModelError> {
    let mut files = Vec::new();
    collect_files(dir, "", &mut files)?;
    files.sort();
    if !files.iter().any(|f| f == "definition.pbism") {
        return Err(ModelError::InvalidOption(format!(
            "{} has no definition.pbism",
            dir.display()
        )));
    }
    let mut parts = Vec::new();
    let mut ignored = Vec::new();
    for file in files {
        let wanted = file == "definition.pbism"
            || file == "diagramLayout.json"
            || file.starts_with("definition/");
        if !wanted {
            ignored.push(file);
            continue;
        }
        let path = dir.join(&file);
        let content = std::fs::read(&path).map_err(|source| ModelError::Read { path, source })?;
        parts.push(DefinitionPart::inline(file, &content));
    }
    Ok(DefinitionDir {
        definition: ItemDefinition::new(Some("TMDL".to_owned()), parts),
        ignored,
    })
}

fn collect_files(root: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), ModelError> {
    let dir = root.join(prefix);
    let read = |source| ModelError::Read {
        path: dir.clone(),
        source,
    };
    for entry in std::fs::read_dir(&dir).map_err(read)? {
        let entry = entry.map_err(read)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if entry.file_type().map_err(read)?.is_dir() {
            collect_files(root, &relative, out)?;
        } else {
            out.push(relative);
        }
    }
    Ok(())
}

/// What [`deploy`] did. Holds the item id (needed to query the model) but no workspace id.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DeployReport {
    /// The display name.
    pub name: String,
    /// The semantic model's item id.
    pub item_id: String,
    /// Whether this run created the item (otherwise its definition was replaced).
    pub created: bool,
    /// The number of definition parts sent.
    pub parts: usize,
    /// The refresh that made the model queryable, when one was run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh: Option<RefreshOutcome>,
    /// Milliseconds per step, measured by the client: `deploy` (find, then create or update,
    /// including the long-running operation), `refresh`.
    pub timings: BTreeMap<String, u64>,
}

/// Creates the semantic model with this name, or replaces the definition of the existing one,
/// then (with `refresh`) reframes it so that its tables can be queried. A Direct Lake model
/// cannot be queried before its first refresh, and sees new Delta versions only after one.
///
/// # Errors
///
/// [`ModelError::InvalidOption`] when the name lacks [`MODEL_PREFIX`];
/// [`ModelError::Fabric`] when a call fails, including a failed refresh.
pub fn deploy(
    fabric: &FabricClient,
    powerbi: &PowerBiClient,
    workspace_id: &str,
    name: &str,
    definition: &ItemDefinition,
    refresh: bool,
) -> Result<DeployReport, ModelError> {
    check_name(name)?;
    let mut timings = BTreeMap::new();
    let started = Instant::now();
    let (item, created) = fabric
        .ensure_item(
            workspace_id,
            SEMANTIC_MODEL,
            name,
            Some("rayfin-migrate model spike"),
            definition,
        )
        .map_err(step("create or update the semantic model"))?;
    timings.insert("deploy".to_owned(), millis(started));
    let refresh = if refresh {
        let started = Instant::now();
        let outcome = powerbi
            .refresh(workspace_id, &item.id)
            .map_err(step("refresh the semantic model"))?;
        timings.insert("refresh".to_owned(), millis(started));
        Some(outcome)
    } else {
        None
    };
    Ok(DeployReport {
        name: name.to_owned(),
        item_id: item.id,
        created,
        parts: definition.parts.len(),
        refresh,
        timings,
    })
}

/// Checks that a model name is `rfm_<scope>_model_` followed by at least one character, with a
/// scope of lowercase ASCII letters and digits (for example [`MODEL_PREFIX`]).
///
/// # Errors
///
/// [`ModelError::InvalidOption`] otherwise.
pub fn check_name(name: &str) -> Result<(), ModelError> {
    let valid = crate::stage::scope_prefix(name).is_some_and(|prefix| {
        name[prefix.len()..]
            .strip_prefix("model_")
            .is_some_and(|rest| !rest.is_empty())
    });
    if !valid {
        return Err(ModelError::InvalidOption(format!(
            "the model name `{name}` does not start with `rfm_<scope>_model_` (for example \
             `{MODEL_PREFIX}`)"
        )));
    }
    Ok(())
}

/// The model type of a Delta (Spark SQL) type, or why it has none.
///
/// | Delta | model |
/// |---|---|
/// | `boolean` | boolean |
/// | `byte`, `tinyint`, `short`, `smallint`, `int`, `integer`, `long`, `bigint` | int64 |
/// | `float`, `real`, `double` | double |
/// | `decimal(p,s)` with p ≤ 18 and s ≤ 4 | decimal (fixed decimal) |
/// | other `decimal(p,s)` | double (the model has no wider exact type) |
/// | `string`, `varchar(n)`, `char(n)` | string |
/// | `date`, `timestamp`, `timestamp_ntz` | dateTime |
/// | `binary` and anything else | none: the column is left out and reported |
///
/// # Errors
///
/// The reason, when the type has no model type.
pub fn model_type(delta_type: &str) -> Result<DataType, String> {
    let t = delta_type.trim().to_ascii_lowercase();
    let base = t.split('(').next().unwrap_or_default().trim();
    Ok(match base {
        "boolean" => DataType::Boolean,
        "byte" | "tinyint" | "short" | "smallint" | "int" | "integer" | "long" | "bigint" => {
            DataType::Int64
        }
        "float" | "real" | "double" => DataType::Double,
        "decimal" | "numeric" | "dec" => {
            let args = t
                .split_once('(')
                .and_then(|(_, rest)| rest.strip_suffix(')'))
                .unwrap_or("10,0");
            let mut parts = args.split(',').map(|p| p.trim().parse::<u32>());
            match (parts.next(), parts.next()) {
                (Some(Ok(p)), Some(Ok(s))) if p <= 18 && s <= 4 => DataType::Decimal,
                (Some(Ok(_)), Some(Ok(_)) | None) => DataType::Double,
                _ => return Err(format!("cannot read the decimal type `{delta_type}`")),
            }
        }
        "string" | "varchar" | "char" => DataType::String,
        "date" | "timestamp" | "timestamp_ntz" => DataType::DateTime,
        _ => return Err(format!("the Delta type `{delta_type}` has no model type")),
    })
}

/// A table or column of a staging result left out of the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Skipped {
    /// The Delta table, or the extract table when it has no Delta table.
    pub table: String,
    /// The column, when only a column is left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// Why.
    pub reason: String,
}

/// The model over a staging run's Delta tables: one table per staged table and one column per
/// copied column, named as in the lakehouse, typed by [`model_type`]. Tables that failed to
/// stage and columns without a model type are left out and listed.
#[must_use]
pub fn spec_from_staging(
    result: &StagingResult,
    name: &str,
    culture: &str,
    source: DirectLakeSource,
) -> (ModelSpec, Vec<Skipped>) {
    let mut tables = Vec::new();
    let mut skipped = Vec::new();
    for table in &result.tables {
        let label = table
            .delta_table
            .clone()
            .unwrap_or_else(|| format!("{}.{}", table.schema, table.table));
        let Some(delta_table) = table
            .delta_table
            .clone()
            .filter(|_| table.status == "succeeded")
        else {
            skipped.push(Skipped {
                table: label,
                column: None,
                reason: format!("the table was not staged (status {})", table.status),
            });
            continue;
        };
        let mut columns = Vec::new();
        for column in &table.columns {
            let (Some(delta_name), Some(delta_type)) = (&column.delta_name, &column.delta_type)
            else {
                skipped.push(Skipped {
                    table: label.clone(),
                    column: Some(column.name.clone()),
                    reason: format!("the column was not copied (mapping {})", column.mapping),
                });
                continue;
            };
            match model_type(delta_type) {
                Ok(data_type) => columns.push(ColumnSpec {
                    name: delta_name.clone(),
                    source_column: delta_name.clone(),
                    data_type,
                    format_string: None,
                    is_hidden: false,
                    sort_by_column: None,
                    display_folder: None,
                    data_category: None,
                }),
                Err(reason) => skipped.push(Skipped {
                    table: label.clone(),
                    column: Some(delta_name.clone()),
                    reason,
                }),
            }
        }
        tables.push(TableSpec {
            name: delta_table.clone(),
            entity_name: delta_table,
            schema_name: None,
            columns,
        });
    }
    let spec = ModelSpec {
        name: name.to_owned(),
        culture: culture.to_owned(),
        collation: None,
        source,
        tables,
        relationships: Vec::new(),
    };
    (spec, skipped)
}

/// What to build from a staging run.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FromStagingOptions {
    /// The workspace. Never reported.
    pub workspace_id: String,
    /// The lakehouse that holds the staging run. Not created when absent.
    pub lakehouse_name: String,
    /// The staging id.
    pub staging_id: String,
    /// The semantic model's display name; must start with [`MODEL_PREFIX`].
    pub model_name: String,
    /// Where the TMDL is written. Must be empty, absent, or a TMDL folder written before.
    pub out_dir: PathBuf,
    /// The model culture.
    pub culture: String,
}

impl FromStagingOptions {
    /// Options with the default lakehouse and culture.
    #[must_use]
    pub fn new(
        workspace_id: impl Into<String>,
        staging_id: impl Into<String>,
        model_name: impl Into<String>,
        out_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            workspace_id: workspace_id.into(),
            lakehouse_name: DEFAULT_LAKEHOUSE.to_owned(),
            staging_id: staging_id.into(),
            model_name: model_name.into(),
            out_dir: out_dir.into(),
            culture: DEFAULT_CULTURE.to_owned(),
        }
    }
}

/// The row count check of one table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TableCheck {
    /// The model table.
    pub table: String,
    /// Columns in the model.
    pub columns: usize,
    /// Rows of the extract, as recorded by the staging run.
    pub staged_rows: u64,
    /// `COUNTROWS` of the model table, when the query succeeded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_rows: Option<u64>,
    /// Whether the counts are equal.
    pub matches: bool,
    /// Milliseconds the query took, measured by the client.
    pub query_ms: u64,
    /// Why the query failed, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The report of [`from_staging`]. Holds no workspace, lakehouse or item ids.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct FromStagingReport {
    /// The staging id.
    pub staging_id: String,
    /// The lakehouse display name.
    pub lakehouse: String,
    /// The semantic model's display name.
    pub model: String,
    /// Whether this run created the model (otherwise its definition was replaced).
    pub created: bool,
    /// The definition files written and deployed, as relative paths.
    pub files: Vec<String>,
    /// Tables and columns left out of the model.
    pub skipped: Vec<Skipped>,
    /// The refresh that made the model queryable.
    pub refresh: RefreshOutcome,
    /// One row count check per model table.
    pub tables: Vec<TableCheck>,
    /// Milliseconds per step, measured by the client: `readStaging`, `write`, `deploy`,
    /// `refresh`, `queries`, `total`.
    pub timings: BTreeMap<String, u64>,
    /// Whether every table's row count matches and nothing was left out.
    pub passed: bool,
}

/// Builds a Direct Lake model over a staging run's Delta tables: reads the run's result
/// document from the lakehouse, writes the TMDL to `out_dir`, deploys and refreshes the model,
/// and compares `COUNTROWS` of every table with the staged row count. `progress` receives one
/// line per step.
///
/// # Errors
///
/// [`ModelError`] when the lakehouse or the staging result is missing, the TMDL cannot be
/// written, or the deployment or refresh fails. Ids are redacted from the error. A failed row
/// count query is reported in its [`TableCheck`] instead.
pub fn from_staging(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    powerbi: &PowerBiClient,
    options: &FromStagingOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<FromStagingReport, ModelError> {
    let mut redactor = Redactor::new();
    redactor.add(&options.workspace_id, "<workspace-id>");
    let mut item_id = None;
    let result = run_from_staging(
        fabric,
        onelake,
        powerbi,
        options,
        &mut redactor,
        &mut item_id,
        progress,
    );
    if let Some(id) = item_id {
        redactor.add(&id, "<model-id>");
    }
    result.map_err(|e| e.redacted(&redactor))
}

fn run_from_staging(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    powerbi: &PowerBiClient,
    options: &FromStagingOptions,
    redactor: &mut Redactor,
    item_id: &mut Option<String>,
    progress: &mut dyn FnMut(&str),
) -> Result<FromStagingReport, ModelError> {
    check_name(&options.model_name)?;
    let ws = options.workspace_id.as_str();
    let started = Instant::now();
    let mut timings = BTreeMap::new();

    progress(&format!("lakehouse {}", options.lakehouse_name));
    let lakehouse = fabric
        .find_item(ws, "Lakehouse", &options.lakehouse_name)
        .map_err(step("find the lakehouse"))?
        .ok_or_else(|| {
            ModelError::InvalidOption(format!(
                "there is no lakehouse named `{}`",
                options.lakehouse_name
            ))
        })?;
    redactor.add(&lakehouse.id, "<lakehouse-id>");

    let path = format!("Files/rfm/staging/{}/g0.json", options.staging_id);
    progress(&format!("read {path}"));
    let one = Instant::now();
    let bytes = onelake
        .read(&lakehouse.id, &path)
        .map_err(step("read the staging result"))?
        .ok_or_else(|| ModelError::Staging(format!("there is no {path}")))?;
    let staging: StagingResult = serde_json::from_slice(&bytes)
        .map_err(|e| ModelError::Staging(format!("{path} is not a staging result: {e}")))?;
    timings.insert("readStaging".to_owned(), millis(one));
    if staging.staging_id != options.staging_id {
        return Err(ModelError::Staging(format!(
            "{path} is for staging id `{}`",
            staging.staging_id
        )));
    }

    let source = DirectLakeSource {
        workspace_id: options.workspace_id.clone(),
        lakehouse_id: lakehouse.id.clone(),
    };
    let (spec, skipped) =
        spec_from_staging(&staging, &options.model_name, &options.culture, source);
    progress(&format!(
        "write {} tables to {}",
        spec.tables.len(),
        options.out_dir.display()
    ));
    let one = Instant::now();
    let files = rfm_model::write_tmdl_dir(&spec, &options.out_dir)?;
    timings.insert("write".to_owned(), millis(one));

    progress(&format!("deploy {}", options.model_name));
    let deployed = deploy(
        fabric,
        powerbi,
        ws,
        &options.model_name,
        &definition(&files),
        true,
    )?;
    *item_id = Some(deployed.item_id.clone());
    redactor.add(&deployed.item_id, "<model-id>");
    timings.extend(deployed.timings.clone());
    let refresh = deployed
        .refresh
        .clone()
        .ok_or_else(|| ModelError::Staging("the deployment ran no refresh".to_owned()))?;

    let transport = ExecuteQueriesTransport::new(powerbi.clone(), ws, &deployed.item_id);
    let one = Instant::now();
    let mut checks = Vec::new();
    for table in &spec.tables {
        let staged_rows = staging
            .tables
            .iter()
            .find(|t| t.delta_table.as_deref() == Some(table.entity_name.as_str()))
            .and_then(|t| t.extract_stats.as_ref())
            .map(|s| s.row_count);
        progress(&format!("count {}", table.name));
        checks.push(count_check(
            &transport,
            &table.name,
            table.columns.len(),
            staged_rows,
            redactor,
        ));
    }
    timings.insert("queries".to_owned(), millis(one));
    timings.insert("total".to_owned(), millis(started));
    let passed = !checks.is_empty() && checks.iter().all(|c| c.matches) && skipped.is_empty();
    Ok(FromStagingReport {
        staging_id: options.staging_id.clone(),
        lakehouse: options.lakehouse_name.clone(),
        model: options.model_name.clone(),
        created: deployed.created,
        files: files.into_iter().map(|f| f.path).collect(),
        skipped,
        refresh,
        tables: checks,
        timings,
        passed,
    })
}

/// The DAX query that counts the rows of a model table.
#[must_use]
pub fn count_query(table: &str) -> DaxQuery {
    DaxQuery::new(format!(
        "EVALUATE ROW(\"rows\", COUNTROWS({}))",
        crate::dax::table_ref(table)
    ))
    .expect("[rows]", DaxType::Int64)
}

fn count_check(
    transport: &dyn DaxTransport,
    table: &str,
    columns: usize,
    staged_rows: Option<u64>,
    redactor: &Redactor,
) -> TableCheck {
    let started = Instant::now();
    let counted = transport.execute(&count_query(table));
    let query_ms = millis(started);
    let (model_rows, error) = match counted {
        Ok(result) => match result.rows.first().and_then(|r| r.first()) {
            // COUNTROWS of an empty table is blank.
            Some(DaxValue::Blank) => (Some(0), None),
            Some(DaxValue::Int64(n)) => (u64::try_from(*n).ok(), None),
            other => (None, Some(format!("unexpected COUNTROWS result {other:?}"))),
        },
        Err(error) => (None, Some(DaxError::redacted(error, redactor).to_string())),
    };
    let error = error.or_else(|| {
        staged_rows
            .is_none()
            .then(|| "the staging result records no row count".to_owned())
    });
    TableCheck {
        table: table.to_owned(),
        columns,
        staged_rows: staged_rows.unwrap_or_default(),
        model_rows,
        matches: error.is_none() && model_rows.is_some() && model_rows == staged_rows,
        query_ms,
        error,
    }
}

fn millis(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::http::HttpClient;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    const WS: &str = "0123abcd-0000-4000-8000-00000000aaaa";
    const LH: &str = "0123abcd-0000-4000-8000-00000000cccc";
    const MODEL: &str = "0123abcd-0000-4000-8000-00000000dddd";

    struct Clients {
        fabric: FabricClient,
        onelake: OneLakeClient,
        powerbi: PowerBiClient,
    }

    fn clients(server: &FakeServer) -> Clients {
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));
        Clients {
            fabric: FabricClient::with_base_url(http.clone(), server.base()),
            onelake: OneLakeClient::with_base_url(http.clone(), &server.url("/onelake"), WS),
            powerbi: PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg")),
        }
    }

    fn staging_json() -> String {
        serde_json::json!({
            "schemaVersion": 1,
            "stagingId": "demo",
            "status": "succeeded",
            "tables": [
                {
                    "extract": "Data/x.hyper", "schema": "Extract", "table": "Extract",
                    "status": "succeeded", "deltaTable": "demo_extract",
                    "columns": [
                        {"name": "Id", "hyperType": "BIGINT", "mapping": "exact",
                         "deltaName": "id", "deltaType": "long"},
                        {"name": "When", "hyperType": "TIMESTAMP", "mapping": "exact",
                         "deltaName": "when", "deltaType": "timestamp"}
                    ],
                    "extractStats": {"rowCount": 3, "rowChecksum": "0", "columns": []}
                },
                {
                    "extract": "Data/x.hyper", "schema": "Extract", "table": "Empty",
                    "status": "succeeded", "deltaTable": "demo_empty",
                    "columns": [
                        {"name": "Flag", "hyperType": "BOOL", "mapping": "exact",
                         "deltaName": "flag", "deltaType": "boolean"}
                    ],
                    "extractStats": {"rowCount": 0, "rowChecksum": "0", "columns": []}
                }
            ]
        })
        .to_string()
    }

    fn lakehouses() -> Reply {
        Reply::status(200).json(&format!(
            r#"{{"value":[{{"id":"{LH}","displayName":"rfm_spike_lakehouse","type":"Lakehouse"}}]}}"#
        ))
    }

    fn model_item() -> String {
        format!(r#"{{"id":"{MODEL}","displayName":"rfm_spike_model_demo","type":"SemanticModel"}}"#)
    }

    fn count(n: &str) -> Reply {
        Reply::status(200).json(&format!(
            r#"{{"results":[{{"tables":[{{"rows":[{{"[rows]":{n}}}]}}]}}]}}"#
        ))
    }

    fn refreshed() -> [Reply; 2] {
        [
            Reply::status(202).header("Location", "{base}/v1.0/myorg/refreshes/r-1"),
            Reply::status(200).json(r#"{"status":"Completed"}"#),
        ]
    }

    #[test]
    fn maps_delta_types() {
        assert_eq!(model_type("long"), Ok(DataType::Int64));
        assert_eq!(model_type("int"), Ok(DataType::Int64));
        assert_eq!(model_type("double"), Ok(DataType::Double));
        assert_eq!(model_type("decimal(18,4)"), Ok(DataType::Decimal));
        assert_eq!(model_type("decimal(38, 10)"), Ok(DataType::Double));
        assert_eq!(model_type("date"), Ok(DataType::DateTime));
        assert_eq!(model_type("timestamp_ntz"), Ok(DataType::DateTime));
        assert_eq!(model_type("boolean"), Ok(DataType::Boolean));
        assert_eq!(model_type("string"), Ok(DataType::String));
        assert!(model_type("binary").is_err());
        assert!(model_type("array<int>").is_err());
    }

    #[test]
    fn names_must_carry_the_prefix() {
        let server = FakeServer::start(Vec::new());
        let c = clients(&server);
        let definition = ItemDefinition::new(Some("TMDL".to_owned()), Vec::new());
        for name in [
            "my_model",
            MODEL_PREFIX,
            "rfm_slice_model_",
            "rfm_Slice_model_x",
            "rfm__model_x",
            "rfm_slice_x",
        ] {
            let error = deploy(&c.fabric, &c.powerbi, WS, name, &definition, false).unwrap_err();
            assert!(matches!(error, ModelError::InvalidOption(_)), "{error:?}");
        }
        for name in [
            "rfm_spike_model_lod",
            "rfm_slice_model_lod_1",
            "rfm_x2_model_a",
        ] {
            assert!(check_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn deploy_creates_then_refreshes() {
        let [accepted, completed] = refreshed();
        let server = FakeServer::start(vec![
            Reply::status(200).json(r#"{"value":[]}"#),
            Reply::status(202)
                .header("Location", "{base}/v1/operations/op-1")
                .header("x-ms-operation-id", "op-1"),
            Reply::status(200).json(r#"{"status":"Succeeded"}"#),
            Reply::status(200).json(&model_item()),
            accepted,
            completed,
        ]);
        let c = clients(&server);
        let files = vec![DefinitionFile {
            path: "definition.pbism".to_owned(),
            content: "{}".to_owned(),
        }];
        let report = deploy(
            &c.fabric,
            &c.powerbi,
            WS,
            "rfm_spike_model_demo",
            &definition(&files),
            true,
        )
        .unwrap();
        assert!(report.created);
        assert_eq!(report.item_id, MODEL);
        assert_eq!(report.parts, 1);
        assert_eq!(report.refresh.unwrap().status, "Completed");
        assert!(report.timings.contains_key("deploy") && report.timings.contains_key("refresh"));
        let requests = server.requests();
        assert_eq!(
            requests[0].target,
            format!("/v1/workspaces/{WS}/items?type=SemanticModel")
        );
        assert_eq!(requests[1].method, "POST");
        let body = requests[1].body_json();
        assert_eq!(body["type"], "SemanticModel");
        assert_eq!(body["displayName"], "rfm_spike_model_demo");
        assert_eq!(body["definition"]["format"], "TMDL");
        assert_eq!(body["definition"]["parts"][0]["path"], "definition.pbism");
        assert_eq!(
            requests[4].target,
            format!("/v1.0/myorg/groups/{WS}/datasets/{MODEL}/refreshes")
        );
    }

    #[test]
    fn deploy_updates_an_existing_model_in_place() {
        let server = FakeServer::start(vec![
            Reply::status(200).json(&format!(r#"{{"value":[{}]}}"#, model_item())),
            Reply::status(200),
        ]);
        let c = clients(&server);
        let report = deploy(
            &c.fabric,
            &c.powerbi,
            WS,
            "rfm_spike_model_demo",
            &definition(&[]),
            false,
        )
        .unwrap();
        assert!(!report.created);
        assert!(report.refresh.is_none());
        let requests = server.requests();
        assert_eq!(requests.len(), 2, "no create");
        assert_eq!(
            requests[1].target,
            format!("/v1/workspaces/{WS}/items/{MODEL}/updateDefinition")
        );
    }

    #[test]
    fn from_staging_writes_deploys_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("demo");
        let [accepted, completed] = refreshed();
        let server = FakeServer::start(vec![
            lakehouses(),
            Reply::status(200).bytes(staging_json().as_bytes()),
            Reply::status(200).json(&format!(r#"{{"value":[{}]}}"#, model_item())),
            Reply::status(200),
            accepted,
            completed,
            count("3"),
            count("null"),
        ]);
        let c = clients(&server);
        let options = FromStagingOptions::new(WS, "demo", "rfm_spike_model_demo", &out);
        let mut lines = Vec::new();
        let report = from_staging(&c.fabric, &c.onelake, &c.powerbi, &options, &mut |l| {
            lines.push(l.to_owned());
        })
        .unwrap();
        assert!(report.passed, "{report:?}");
        assert!(!report.created);
        assert_eq!(report.tables.len(), 2);
        assert_eq!(report.tables[0].model_rows, Some(3));
        assert_eq!(report.tables[1].model_rows, Some(0));
        assert!(out.join("definition").join("tables").is_dir());
        assert!(
            report
                .files
                .iter()
                .any(|f| f == "definition/expressions.tmdl")
        );
        let expressions =
            std::fs::read_to_string(out.join("definition").join("expressions.tmdl")).unwrap();
        assert!(expressions.contains(LH), "the TMDL addresses the lakehouse");
        let requests = server.requests();
        assert_eq!(
            requests[1].target,
            format!("/onelake/{WS}/{LH}/Files/rfm/staging/demo/g0.json")
        );
        let query = requests[6].body_json();
        assert_eq!(
            query["queries"][0]["query"],
            "EVALUATE ROW(\"rows\", COUNTROWS('demo_extract'))"
        );
        let json = serde_json::to_string(&report).unwrap();
        for id in [WS, LH, MODEL] {
            assert!(!json.contains(id), "the report holds no ids: {json}");
        }
    }

    #[test]
    fn from_staging_reports_mismatches_and_redacts_query_errors() {
        let dir = tempfile::tempdir().unwrap();
        let [accepted, completed] = refreshed();
        let server = FakeServer::start(vec![
            lakehouses(),
            Reply::status(200).bytes(staging_json().as_bytes()),
            Reply::status(200).json(&format!(r#"{{"value":[{}]}}"#, model_item())),
            Reply::status(200),
            accepted,
            completed,
            count("4"),
            Reply::status(403).json(r#"{"error":{"code":"PowerBINotAuthorizedException"}}"#),
        ]);
        let c = clients(&server);
        let options =
            FromStagingOptions::new(WS, "demo", "rfm_spike_model_demo", dir.path().join("m"));
        let report =
            from_staging(&c.fabric, &c.onelake, &c.powerbi, &options, &mut |_| {}).unwrap();
        assert!(!report.passed);
        assert!(!report.tables[0].matches);
        assert_eq!(report.tables[0].model_rows, Some(4));
        let error = report.tables[1].error.as_deref().unwrap();
        assert!(error.contains("HTTP 403"), "{error}");
        assert!(
            error.contains("/groups/<workspace-id>/datasets/<model-id>/executeQueries"),
            "{error}"
        );
    }

    #[test]
    fn from_staging_errors_are_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let server = FakeServer::start(vec![
            lakehouses(),
            Reply::status(403).json(r#"{"error":{"code":"Forbidden","message":"no access"}}"#),
        ]);
        let c = clients(&server);
        let options =
            FromStagingOptions::new(WS, "demo", "rfm_spike_model_demo", dir.path().join("m"));
        let error = from_staging(&c.fabric, &c.onelake, &c.powerbi, &options, &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("<workspace-id>/<lakehouse-id>/Files"),
            "{error}"
        );
        assert!(!error.contains(WS) && !error.contains(LH), "{error}");
    }

    #[test]
    fn spec_from_staging_lists_what_it_leaves_out() {
        let mut staging: StagingResult = serde_json::from_str(&staging_json()).unwrap();
        staging.tables[1].status = "failed".to_owned();
        let mut column = staging.tables[0].columns[0].clone();
        column.delta_type = Some("binary".to_owned());
        column.delta_name = Some("blob".to_owned());
        staging.tables[0].columns.push(column);
        let source = DirectLakeSource {
            workspace_id: WS.to_owned(),
            lakehouse_id: LH.to_owned(),
        };
        let (spec, skipped) = spec_from_staging(&staging, "rfm_spike_model_x", "en-US", source);
        assert_eq!(spec.tables.len(), 1);
        assert_eq!(spec.tables[0].columns.len(), 2);
        assert_eq!(spec.tables[0].columns[1].data_type, DataType::DateTime);
        assert_eq!(skipped.len(), 2);
        assert_eq!(skipped[0].column.as_deref(), Some("blob"));
        assert_eq!(skipped[1].table, "demo_empty");
        spec.validate().unwrap();
    }

    #[test]
    fn reads_a_definition_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("definition").join("tables")).unwrap();
        std::fs::write(root.join("definition.pbism"), "{}").unwrap();
        std::fs::write(root.join(".platform"), "{}").unwrap();
        std::fs::write(root.join("definition").join("model.tmdl"), "model Model").unwrap();
        std::fs::write(
            root.join("definition").join("tables").join("a.tmdl"),
            "table a",
        )
        .unwrap();
        let read = read_definition_dir(root).unwrap();
        let paths: Vec<&str> = read
            .definition
            .parts
            .iter()
            .map(|p| p.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "definition.pbism",
                "definition/model.tmdl",
                "definition/tables/a.tmdl"
            ]
        );
        assert_eq!(read.ignored, [".platform"]);
        assert_eq!(read.definition.format.as_deref(), Some("TMDL"));

        let empty = tempfile::tempdir().unwrap();
        assert!(matches!(
            read_definition_dir(empty.path()),
            Err(ModelError::InvalidOption(_))
        ));
    }
}
