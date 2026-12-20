//! Describing the tables a source binding gives a workbook's data sources: Delta tables already
//! in the lakehouse that stand for the tables of a data source's own connection, in place of a
//! copy of its extract (`docs/spikes/data-model.md`, "Source binding").
//!
//! The bind program (`notebook/bind.py`) reads each table at the Delta version the run listed
//! ([`table_versions`]; the statistics and derive programs read the same version), its schema
//! and, for the columns the workbook reads, the row, NULL and distinct counts the planner uses,
//! and writes one document shaped like a staging result
//! ([`StagingResult`], with [`StagingResult::bound`] set) to `bind.json` under
//! [`crate::g0::bindings_dir`]. It never writes a table. Its documents are under their own
//! directory, so that no binding id can read or replace a staging id's documents.
//!
//! Whether a bound table changed is decided without Spark, from its Delta log
//! ([`table_versions`]): the latest commit's version and when it was written. A bind result
//! whose key covers the same versions is current.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::error::Error;
use crate::fabric::FabricClient;
use crate::g0::{StagingResult, result_path};
use crate::livy::SparkSession;
use crate::notebook::{self, BindPlan, BindTable};
use crate::onelake::OneLakeClient;
use crate::stage::{
    JobReport, Redactor, StageError, StageOptions, check_names, job_report, retire_notebook,
    run_id, seconds, validate_staging_id,
};

/// The version of one bound table, as its Delta log records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TableVersion {
    /// The Delta table.
    pub delta_table: String,
    /// The version of its latest commit (the highest `_delta_log/<version>.json`).
    pub version: u64,
    /// When that commit was written, as the lake reports it: a table dropped and created again
    /// restarts its versions, and this tells the two apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

impl TableVersion {
    /// A table's version, as [`table_versions`] reads it.
    #[must_use]
    pub fn new(
        delta_table: impl Into<String>,
        version: u64,
        last_modified: Option<String>,
    ) -> Self {
        Self {
            delta_table: delta_table.into(),
            version,
            last_modified,
        }
    }
}

/// Reads the latest commit of each table from its Delta log under `Tables/<table>/_delta_log/`.
///
/// # Errors
///
/// [`StageError::InvalidOption`] when a table has no Delta log (it is not a Delta table of the
/// lakehouse), [`StageError::Fabric`] when the lake cannot be listed.
pub fn table_versions(
    onelake: &OneLakeClient,
    lakehouse_id: &str,
    delta_tables: &[String],
) -> Result<Vec<TableVersion>, StageError> {
    let mut out = Vec::new();
    for table in delta_tables {
        let directory = format!("Tables/{table}/_delta_log");
        let entries = onelake
            .list(lakehouse_id, &directory, false)
            .map_err(|source| StageError::Fabric {
                step: format!("list the Delta log of {table}"),
                source,
            })?
            .unwrap_or_default();
        let latest = entries
            .iter()
            .filter(|e| !e.is_directory)
            .filter_map(|e| {
                let file = e.name.rsplit('/').next()?;
                let digits = file.strip_suffix(".json")?;
                (digits.len() == 20 && digits.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| digits.parse::<u64>().ok())
                    .flatten()
                    .map(|v| (v, e.last_modified.clone()))
            })
            .max_by_key(|(v, _)| *v);
        let Some((version, last_modified)) = latest else {
            return Err(StageError::InvalidOption(format!(
                "the lakehouse has no Delta table `{table}` (no commit under {directory})"
            )));
        };
        out.push(TableVersion {
            delta_table: table.clone(),
            version,
            last_modified,
        });
    }
    Ok(out)
}

/// How to run the bind program.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct BindOptions {
    /// The workspace.
    pub workspace_id: String,
    /// The lakehouse that holds the bound tables. Not created when absent.
    pub lakehouse_name: String,
    /// The prefix of the notebook name; `rfm_<scope>_`.
    pub item_prefix: String,
    /// The caller's key of the binding and the tables' versions, recorded in the result.
    pub input_key: String,
    /// How long to wait for the notebook job.
    pub job_timeout: Duration,
    /// Leave the notebook in the workspace when its job failed.
    pub keep_failed_notebook: bool,
    /// Run the program in this Spark session instead of a notebook job of its own.
    pub spark_session: Option<Arc<SparkSession>>,
}

impl BindOptions {
    /// Options for a lakehouse; the item prefix is the lakehouse name's.
    ///
    /// # Errors
    ///
    /// [`StageError::InvalidOption`] when the lakehouse name has no `rfm_<scope>_` prefix.
    pub fn new(
        workspace_id: impl Into<String>,
        lakehouse_name: &str,
        input_key: impl Into<String>,
    ) -> Result<Self, StageError> {
        let stage = StageOptions::for_lakehouse(workspace_id, lakehouse_name)?;
        Ok(Self {
            workspace_id: stage.workspace_id,
            lakehouse_name: stage.lakehouse_name,
            item_prefix: stage.item_prefix,
            input_key: input_key.into(),
            job_timeout: Duration::from_secs(30 * 60),
            keep_failed_notebook: false,
            spark_session: None,
        })
    }
}

/// The report of a bind run. Holds no workspace, item or tenant identifiers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct BindReport {
    /// The binding id.
    pub binding_id: String,
    /// The run id.
    pub run_id: String,
    /// The notebook display name.
    pub notebook: String,
    /// Whether this run created the notebook.
    pub notebook_created: bool,
    /// Whether the notebook was deleted when its job ended.
    pub notebook_deleted: bool,
    /// Why the notebook was left in the workspace, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notebook_left: Option<String>,
    /// The notebook's source as it ran, ids replaced by placeholders.
    #[serde(skip)]
    pub notebook_source: Option<String>,
    /// The notebook job.
    pub job: JobReport,
    /// Seconds per phase, measured by the client: `notebook`, `wait`, `capacityWait`,
    /// `readBack`, `total`.
    pub timings: BTreeMap<String, f64>,
    /// Whether the job succeeded and the result is this run's and succeeded.
    pub passed: bool,
    /// Run-level problems.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// The result as this run left it.
    #[serde(skip)]
    pub result: Option<StagingResult>,
}

/// Runs the bind program on `tables` with a generated notebook (`<prefix>bind_<binding id>`),
/// or in the Spark session, and reads back its result.
///
/// A failed run still yields a report (`passed` false); errors are for what prevents the run
/// from starting.
///
/// # Errors
///
/// [`StageError`] when an option is invalid, the lakehouse does not exist, or the notebook
/// cannot be created or submitted.
pub fn bind(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    binding_id: &str,
    tables: &[BindTable],
    options: &BindOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<BindReport, StageError> {
    let started = Instant::now();
    let mut timings = BTreeMap::new();
    let binding_id = validate_staging_id(binding_id)?;
    let notebook_name = format!("{}bind_{binding_id}", options.item_prefix);
    check_names(
        &options.item_prefix,
        &[&options.lakehouse_name, &notebook_name],
    )?;
    let ws = options.workspace_id.as_str();
    let fabric_step = |step: &str| {
        let step = step.to_owned();
        move |source| StageError::Fabric { step, source }
    };
    let lakehouse = fabric
        .find_item(ws, "Lakehouse", &options.lakehouse_name)
        .map_err(fabric_step("find the lakehouse"))?
        .ok_or_else(|| {
            StageError::InvalidOption(format!(
                "there is no lakehouse named `{}`",
                options.lakehouse_name
            ))
        })?;
    let plan = BindPlan {
        binding_id: binding_id.clone(),
        run_id: run_id(),
        input_key: options.input_key.clone(),
        workspace_id: options.workspace_id.clone(),
        lakehouse_id: lakehouse.id.clone(),
        result_path: result_path(&binding_id, true),
        tables: tables.to_vec(),
    };
    let mut problems = Vec::new();
    let mut redactor = Redactor::default();
    redactor.add(ws, "<workspace-id>");
    redactor.add(&lakehouse.id, "<lakehouse-id>");
    let (item, notebook_created, mut job) = if let Some(session) = &options.spark_session {
        let source = notebook::bind_ipynb(&plan).map_err(fabric_step("generate the notebook"))?;
        progress("run the bind program in the Spark session");
        let one = Instant::now();
        let ran = session.run_notebook(&source, "the bind program", options.job_timeout, progress);
        timings.insert("wait".to_owned(), seconds(one.elapsed()));
        problems.extend(ran.problem.map(|p| redactor.text(&p)));
        (None, false, ran.job)
    } else {
        let definition =
            notebook::bind_definition(&plan).map_err(fabric_step("generate the notebook"))?;
        progress(&format!("notebook {notebook_name}"));
        let one = Instant::now();
        let (item, notebook_created) = fabric
            .ensure_item(
                ws,
                "Notebook",
                &notebook_name,
                Some("rayfin-migrate description of bound tables"),
                &definition,
            )
            .map_err(fabric_step("create or update the notebook"))?;
        timings.insert("notebook".to_owned(), seconds(one.elapsed()));
        progress("run the bind notebook");
        let one = Instant::now();
        let run = fabric
            .run_notebook_to_end(
                ws,
                &item.id,
                options.job_timeout,
                "the bind notebook job",
                &mut |line| progress(line),
            )
            .map_err(|error| {
                let _ = retire_notebook(
                    fabric,
                    ws,
                    &item.id,
                    true,
                    options.keep_failed_notebook,
                    progress,
                );
                StageError::Fabric {
                    step: "submit the notebook job".to_owned(),
                    source: error,
                }
            })?;
        let capacity = run.capacity;
        let mut job = match run.outcome {
            Ok(instance) => job_report(&instance, None),
            Err(Error::JobFailed {
                status, failure, ..
            }) => {
                let reason =
                    failure.map_or_else(|| "no reason given".to_owned(), |f| f.to_string());
                problems.push(format!("the bind job ended as {status}: {reason}"));
                JobReport {
                    status,
                    failure: Some(reason),
                    ..JobReport::default()
                }
            }
            Err(error) => {
                problems.push(format!("waiting for the bind job failed: {error}"));
                JobReport {
                    status: "unknown".to_owned(),
                    failure: Some(error.to_string()),
                    ..JobReport::default()
                }
            }
        };
        timings.insert("wait".to_owned(), seconds(one.elapsed()));
        if !capacity.is_none() {
            timings.insert("capacityWait".to_owned(), capacity.seconds);
        }
        job.capacity = Some(capacity).filter(|c| !c.is_none());
        redactor.add(&item.id, "<notebook-id>");
        (Some(item), notebook_created, job)
    };
    job.failure = job.failure.map(|f| redactor.text(&f));
    progress(&format!("job {}", job.status));

    let one = Instant::now();
    let result = read_result(onelake, &lakehouse.id, &plan, &mut problems);
    timings.insert("readBack".to_owned(), seconds(one.elapsed()));
    let passed = problems.is_empty() && job.status == "Completed";
    let (notebook_deleted, notebook_left) = item
        .as_ref()
        .map_or(Ok((false, None)), |item| {
            retire_notebook(
                fabric,
                ws,
                &item.id,
                !passed,
                options.keep_failed_notebook,
                progress,
            )
        })
        .map_err(fabric_step("delete the notebook"))?;
    timings.insert("total".to_owned(), seconds(started.elapsed()));
    let problems: Vec<String> = problems.iter().map(|p| redactor.text(p)).collect();
    let notebook_source = notebook::bind_ipynb(&BindPlan {
        workspace_id: "<workspace-id>".to_owned(),
        lakehouse_id: "<lakehouse-id>".to_owned(),
        ..plan.clone()
    })
    .ok();
    Ok(BindReport {
        binding_id,
        run_id: plan.run_id,
        notebook: notebook_name,
        notebook_created,
        notebook_deleted,
        notebook_left: notebook_left.map(|l| redactor.text(&l)),
        notebook_source,
        job,
        timings,
        passed,
        problems,
        result,
    })
}

/// The result of this run, or `None` with the reason in `problems`.
fn read_result(
    onelake: &OneLakeClient,
    lakehouse_id: &str,
    plan: &BindPlan,
    problems: &mut Vec<String>,
) -> Option<StagingResult> {
    let path = &plan.result_path;
    let bytes = match onelake.read(lakehouse_id, path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            problems.push(format!("the notebook wrote no {path}"));
            return None;
        }
        Err(error) => {
            problems.push(format!("cannot read {path}: {error}"));
            return None;
        }
    };
    let result: StagingResult = match serde_json::from_slice(&bytes) {
        Ok(result) => result,
        Err(error) => {
            problems.push(format!("{path} is not a bind result: {error}"));
            return None;
        }
    };
    if result.run_id.as_deref() != Some(plan.run_id.as_str()) {
        problems.push(format!(
            "{path} is of run {}, not this one; the notebook wrote nothing",
            result.run_id.as_deref().unwrap_or("?")
        ));
        return None;
    }
    if !result.bound || result.staging_id != plan.binding_id {
        problems.push(format!(
            "{path} is not the bind result of {}",
            plan.binding_id
        ));
        return None;
    }
    if result.status != "succeeded" {
        problems.push(format!(
            "the bind program {}: {}",
            result.status,
            result
                .error
                .as_ref()
                .map_or("see the tables' errors", |e| e.message.as_str())
        ));
    }
    for table in result.tables.iter().filter(|t| t.status != "succeeded") {
        problems.push(format!(
            "the bound table {} could not be read: {}",
            table.delta_table.as_deref().unwrap_or("?"),
            table
                .error
                .as_ref()
                .map_or("no reason given", |e| e.message.as_str())
        ));
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpClient;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    fn listing(names: &[&str]) -> String {
        let paths: Vec<serde_json::Value> = names
            .iter()
            .map(|n| {
                serde_json::json!({
                    "name": format!("lh/Tables/t/_delta_log/{n}"),
                    "contentLength": "10",
                    "lastModified": format!("at {n}"),
                })
            })
            .collect();
        serde_json::json!({ "paths": paths }).to_string()
    }

    #[test]
    fn a_tables_version_is_its_latest_commit_and_a_missing_log_is_refused() {
        let server = FakeServer::start(vec![
            Reply::status(200).json(&listing(&[
                "00000000000000000000.json",
                "00000000000000000010.checkpoint.parquet",
                "00000000000000000011.json",
                "00000000000000000002.json",
                "00000000000000000011.crc",
                "_last_checkpoint",
            ])),
            Reply::status(404).header("x-ms-error-code", "PathNotFound"),
        ]);
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));
        let onelake = OneLakeClient::with_base_url(http, server.base(), "w");
        let versions = table_versions(&onelake, "lh", &["t".to_owned()]).unwrap();
        assert_eq!(versions[0].version, 11);
        assert_eq!(
            versions[0].last_modified.as_deref(),
            Some("at 00000000000000000011.json")
        );
        let missing = table_versions(&onelake, "lh", &["gone".to_owned()]).unwrap_err();
        assert!(
            missing.to_string().contains("no Delta table `gone`"),
            "{missing}"
        );
    }

    #[test]
    fn the_bind_notebook_runs_staging_s_statistics_and_never_staging_itself() {
        let plan = BindPlan {
            binding_id: "b1".to_owned(),
            run_id: "r".to_owned(),
            input_key: "k".to_owned(),
            workspace_id: "w".to_owned(),
            lakehouse_id: "l".to_owned(),
            result_path: result_path("b1", true),
            tables: vec![BindTable::new(
                "bound:ds".to_owned(),
                "Extract".to_owned(),
                "Orders$".to_owned(),
                "orders".to_owned(),
            )],
        };
        let ipynb = notebook::bind_ipynb(&plan).unwrap();
        let value: serde_json::Value = serde_json::from_str(&ipynb).unwrap();
        let cells: Vec<String> = value["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                c["source"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap())
                    .collect()
            })
            .collect();
        assert_eq!(cells.len(), 3);
        assert!(cells[0].ends_with("RFM_NO_MAIN = True\n"));
        assert_eq!(cells[1], notebook::STAGE_PY);
        assert_eq!(cells[2], notebook::BIND_PY);
        assert_eq!(plan.result_path, "Files/rfm/bindings/b1/bind.json");
        // The program writes no table: nothing in it saves, overwrites or removes one, runs SQL
        // (a `DROP` or an `INSERT`), or calls staging's program, whose cell is in the notebook.
        for forbidden in [
            ".save(",
            ".saveAsTable(",
            "mode(\"overwrite\")",
            "fs().rm(",
            ".write",
            ".sql(",
            "stage(",
            "stage_table(",
        ] {
            assert!(
                !notebook::BIND_PY.contains(forbidden),
                "bind.py has {forbidden}"
            );
        }
    }

    #[test]
    fn the_bind_plan_names_the_version_and_the_columns_read() {
        let plan = BindPlan {
            binding_id: "b1".to_owned(),
            run_id: "r".to_owned(),
            input_key: "k".to_owned(),
            workspace_id: "w".to_owned(),
            lakehouse_id: "l".to_owned(),
            result_path: result_path("b1", true),
            tables: vec![
                BindTable::new(
                    "bound:ds".to_owned(),
                    "Extract".to_owned(),
                    "Orders$".to_owned(),
                    "orders".to_owned(),
                )
                .at_version(41)
                .counting(vec!["order_id".to_owned()]),
            ],
        };
        let config = serde_json::to_value(&plan).unwrap();
        assert_eq!(config["tables"][0]["version"], 41);
        assert_eq!(config["tables"][0]["columns"][0], "order_id");
        // The program reads the table at that version and counts only those columns, without
        // the per-value checksums staging computes on a copy.
        assert!(notebook::BIND_PY.contains("option(\"versionAsOf\", version)"));
        assert!(notebook::BIND_PY.contains("entry.get(\"columns\")"));
        assert!(!notebook::BIND_PY.contains("delta_stats("));
        assert!(!notebook::BIND_PY.contains("checksums("));
        // The statistics program reads the version the bind result records.
        assert!(notebook::STATS_PY.contains("option(\"versionAsOf\", table[\"version\"])"));
    }
}
