//! The statistics of a staged copy: what the planner's rules need to know about the data that
//! staging does not record, computed by a separate read-only program (`notebook/stats.py`) and
//! kept beside the staging result as `Files/rfm/staging/<staging id>/stats.json`.
//!
//! Statistics are separate from staging so that a tool that needs a new statistic does not change
//! the staging key, and so does not force a restage of every staged copy: the program is rerun
//! alone (one aggregate pass over the staged tables, no copy) and adds to the document. The
//! document belongs to one staging run; after a restage it is for another run and is replaced.
//! Each run, a failed one included, writes what it computed over the document's values, so they
//! are read as one program's only when that program made the last run and it succeeded
//! ([`Statistics::ran`]).
//!
//! The program runs in the staging session when the copy is staged (`notebook/stats_inline.py`)
//! and otherwise in a notebook of its own ([`compute`]). On both paths it selects the tables to
//! count from the staging result itself, and its key covers both scripts
//! ([`notebook::STATISTICS_PROGRAM`]): what a document holds has one source.
//!
//! | Statistic | Of | Rule that reads it |
//! |---|---|---|
//! | `rowCount` | each staged table | (recorded; staging's G0 also counts it) |
//! | `distinctCount` | each text column | `caseVariants` (compared with the next) |
//! | `caseFoldedDistinctCount` | each text column | `caseVariants` |
//! | `trailingSpaceCount` | each text column | R2.6 (`multipleTables`: a relationship key) |
//! | `nonAsciiCount` | each text column | `collation:accentInsensitive` |
//! | `offGridCount` | each time-stamp column | `timeOffGrid` |
//! | `offScaleCounts` | each double column | `function:STR(real)` |
//! | `distinct`, `nullKeys`, `unmatched` | each end of each relationship the run asked for ([`StatisticsOptions::relationships`]) | R2.11 (`multipleTables`: a key of several parts or of a calculation) |
//!
//! The relationships are counted by the separate notebook only: the staging session does not
//! know them, so a copy of a workbook with relationships runs the separate notebook once after
//! it is staged. Each relationship's entry records the program that counted it
//! ([`RelationshipStatistics::program`]), and a program drops the entries of another when it
//! writes the document: counts of keys are read as current only when this build's program
//! counted them.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::fabric::FabricClient;
use crate::g0::{NotebookError, StagingResult};
use crate::livy::SparkSession;
use crate::notebook::{self, RelationshipKeys, StatisticsPlan};
use crate::onelake::OneLakeClient;
use crate::stage::{
    JobReport, Redactor, StageError, StageOptions, check_names, job_report, retire_notebook,
    run_id, seconds, validate_staging_id,
};

/// The schema version of [`Statistics`].
pub const STATISTICS_VERSION: u32 = 1;

/// The name of the statistic the `caseVariants` rule needs, as runs list it.
pub const CASE_FOLDED_DISTINCT_COUNT: &str = "caseFoldedDistinctCount";

/// The lakehouse path of a staging id's statistics document.
#[must_use]
pub fn statistics_path(staging_id: &str) -> String {
    statistics_path_of(staging_id, false)
}

/// The lakehouse path of the statistics document of a copy: beside its result document, under
/// [`crate::g0::copy_dir`] (a bound copy's under the bindings, a staged copy's under staging).
#[must_use]
pub fn statistics_path_of(id: &str, bound: bool) -> String {
    format!("{}/stats.json", crate::g0::copy_dir(id, bound))
}

/// The statistics document of a staged copy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Statistics {
    /// The document version.
    pub schema_version: u32,
    /// The staging id.
    pub staging_id: String,
    /// The staging run whose tables were counted (the staging result's `runId`).
    #[serde(default)]
    pub staging_run_id: Option<String>,
    /// The staging result's `inputKey`.
    #[serde(default)]
    pub staging_input_key: Option<String>,
    /// The program runs that wrote to the document, oldest first (the last 20).
    #[serde(default)]
    pub runs: Vec<StatisticsRun>,
    /// Per staged table, sorted by name.
    #[serde(default)]
    pub tables: Vec<TableStatistics>,
    /// Per relationship counted, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relationships: Vec<RelationshipStatistics>,
}

/// The statistics of the keys of one relationship ([`RelationshipKeys`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RelationshipStatistics {
    /// The relationship's id ([`RelationshipKeys::id`]).
    pub id: String,
    /// Of its first end.
    pub first: KeyStatistics,
    /// Of its second end.
    pub second: KeyStatistics,
    /// Seconds the last count of it took.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// The key of the statistics program that counted it ([`StatisticsRun::program`]); absent
    /// in a document of a program that did not record it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

/// The statistics of one end of a relationship: its key is equal to a key of the other end when
/// every part is equal, and never when a part is NULL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct KeyStatistics {
    /// Distinct keys with no NULL part.
    pub distinct: u64,
    /// Rows whose key has a NULL part.
    pub null_keys: u64,
    /// Rows whose key has no NULL part and equals no key of the other end.
    pub unmatched: u64,
}

impl KeyStatistics {
    /// The statistics `distinct`, `null_keys` and `unmatched`.
    #[must_use]
    pub fn new(distinct: u64, null_keys: u64, unmatched: u64) -> Self {
        Self {
            distinct,
            null_keys,
            unmatched,
        }
    }
}

/// One run of the statistics program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StatisticsRun {
    /// The run id.
    #[serde(default)]
    pub run_id: Option<String>,
    /// The program's key (a hash of its text).
    pub program: String,
    /// The statistics it computed, by name.
    #[serde(default)]
    pub statistics: Vec<String>,
    /// `succeeded` or `failed`.
    pub status: String,
    /// Seconds the program took.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// Why it failed, when it did.
    #[serde(default)]
    pub error: Option<NotebookError>,
}

/// The statistics of one staged table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TableStatistics {
    /// The staged Delta table.
    pub delta_table: String,
    /// Its rows.
    #[serde(default)]
    pub row_count: Option<u64>,
    /// Seconds the last count of it took.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// Per counted column, sorted by name.
    #[serde(default)]
    pub columns: Vec<ColumnStatistics>,
}

/// The statistics of one staged column. A statistic a program did not compute is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ColumnStatistics {
    /// The Delta column name.
    pub name: String,
    /// Distinct non-NULL values, compared exactly.
    #[serde(default)]
    pub distinct_count: Option<u64>,
    /// Distinct non-NULL values after lower-casing.
    #[serde(default)]
    pub case_folded_distinct_count: Option<u64>,
    /// Distinct non-NULL values that end in white space.
    #[serde(default)]
    pub trailing_space_count: Option<u64>,
    /// Distinct non-NULL values holding a character other than printable ASCII, tab, line feed
    /// and carriage return (`collation:accentInsensitive`).
    #[serde(default)]
    pub non_ascii_count: Option<u64>,
    /// For a time-stamp column, non-NULL values whose microseconds since the epoch are not a
    /// multiple of 10,000 (`timeOffGrid`).
    #[serde(default)]
    pub off_grid_count: Option<u64>,
    /// For a double column, per number of decimal places k from 0 to 4, the non-NULL values
    /// that are not a decimal of at most k places with at most 15 − k digits before the
    /// point (NaN and infinities never are): `STR` of a real (`function:STR(real)`).
    #[serde(default)]
    pub off_scale_counts: Option<Vec<u64>>,
}

impl Statistics {
    /// Whether the document is for the staging run that wrote `staging`.
    #[must_use]
    pub fn is_for(&self, staging: &StagingResult) -> bool {
        self.staging_id == staging.staging_id
            && self.staging_run_id == staging.run_id
            && self.staging_input_key == staging.input_key
    }

    /// Whether the document's values are this program's: the program with this key made the
    /// document's last run, and it succeeded. Each run, a failed one included, writes what it
    /// computed over the values already there, so after a later run of another program, or a
    /// failed one, some values may not be this program's.
    #[must_use]
    pub fn ran(&self, program: &str) -> bool {
        self.runs
            .last()
            .is_some_and(|r| r.program == program && r.status == "succeeded")
    }

    /// The statistics of a relationship's keys, by its id.
    #[must_use]
    pub fn relationship(&self, id: &str) -> Option<&RelationshipStatistics> {
        self.relationships.iter().find(|r| r.id == id)
    }

    /// The statistics of a column.
    #[must_use]
    pub fn column(&self, delta_table: &str, delta_name: &str) -> Option<&ColumnStatistics> {
        self.tables
            .iter()
            .find(|t| t.delta_table == delta_table)?
            .columns
            .iter()
            .find(|c| c.name == delta_name)
    }
}

/// What the statistics step reads and where it writes.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StatisticsOptions {
    /// The workspace. Never reported.
    pub workspace_id: String,
    /// The lakehouse that holds the staged copy. Not created when absent.
    pub lakehouse_name: String,
    /// The prefix of the notebook name; `rfm_<scope>_`.
    pub item_prefix: String,
    /// The program's key, recorded with the run.
    pub program: String,
    /// How long to wait for the notebook job.
    pub job_timeout: Duration,
    /// Leave the notebook in the workspace when its job failed (see
    /// [`StageOptions::keep_failed_notebook`]).
    pub keep_failed_notebook: bool,
    /// Run the program in this Spark session (see [`StageOptions::spark_session`]).
    pub spark_session: Option<Arc<SparkSession>>,
    /// The relationships whose keys to count, besides the tables.
    pub relationships: Vec<RelationshipKeys>,
}

impl StatisticsOptions {
    /// Options for a lakehouse; the item prefix is the lakehouse name's.
    ///
    /// # Errors
    ///
    /// [`StageError::InvalidOption`] when the lakehouse name has no `rfm_<scope>_` prefix.
    pub fn new(
        workspace_id: impl Into<String>,
        lakehouse_name: &str,
        program: impl Into<String>,
    ) -> Result<Self, StageError> {
        let stage = StageOptions::for_lakehouse(workspace_id, lakehouse_name)?;
        Ok(Self {
            workspace_id: stage.workspace_id,
            lakehouse_name: stage.lakehouse_name,
            item_prefix: stage.item_prefix,
            program: program.into(),
            job_timeout: Duration::from_secs(30 * 60),
            keep_failed_notebook: false,
            spark_session: None,
            relationships: Vec::new(),
        })
    }
}

/// The report of a statistics run. Holds no workspace, item or tenant identifiers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StatisticsReport {
    /// The staging id.
    pub staging_id: String,
    /// The run id.
    pub run_id: String,
    /// The notebook display name.
    pub notebook: String,
    /// Whether this run created the notebook (otherwise its definition was replaced).
    pub notebook_created: bool,
    /// Whether the notebook was deleted when its job ended.
    pub notebook_deleted: bool,
    /// Why the notebook was left in the workspace, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notebook_left: Option<String>,
    /// The notebook's source as it ran, ids replaced by placeholders (see
    /// [`crate::stage::StageReport::notebook_source`]).
    #[serde(skip)]
    pub notebook_source: Option<String>,
    /// The notebook job.
    pub job: JobReport,
    /// Seconds per phase, measured by the client: `notebook`, `wait`, `capacityWait`,
    /// `readBack`, `total`; and `program` as the notebook measured it.
    pub timings: BTreeMap<String, f64>,
    /// Whether the job succeeded, the document records this run as succeeded, and it still reads
    /// as this program's ([`Statistics::ran`]).
    pub passed: bool,
    /// Run-level problems.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// The document as this run left it.
    #[serde(skip)]
    pub statistics: Option<Statistics>,
}

/// Runs the statistics program on the staged copy `staging` describes, with a generated
/// notebook (`<prefix>stats_<staging id>`), and reads back the document. The program reads the
/// staging result in the lakehouse and selects the tables itself (as it does in the staging
/// session); the run fails when that result is of another staging run than `staging`, and when
/// another run wrote the document after this one, so that it no longer reads as this
/// program's. It reads the staged tables and writes only [`statistics_path`].
///
/// A failed run still yields a report (`passed` false); errors are for what prevents the run
/// from starting.
///
/// # Errors
///
/// [`StageError`] when an option is invalid, the lakehouse does not exist, or the notebook
/// cannot be created or submitted.
pub fn compute(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    staging: &StagingResult,
    options: &StatisticsOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<StatisticsReport, StageError> {
    let started = Instant::now();
    let mut timings = BTreeMap::new();
    let staging_id = validate_staging_id(&staging.staging_id)?;
    // `bindstats_`, not `stats_bound_`: that is the statistics notebook of a staging id
    // `bound_<id>`.
    let notebook_name = if staging.bound {
        format!("{}bindstats_{staging_id}", options.item_prefix)
    } else {
        format!("{}stats_{staging_id}", options.item_prefix)
    };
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
    let plan = StatisticsPlan {
        staging_id: staging_id.clone(),
        staging_result_path: crate::g0::result_path(&staging_id, staging.bound),
        run_id: run_id(),
        program: options.program.clone(),
        workspace_id: options.workspace_id.clone(),
        lakehouse_id: lakehouse.id.clone(),
        result_path: statistics_path_of(&staging_id, staging.bound),
        relationships: options.relationships.clone(),
    };
    let mut problems = Vec::new();
    let mut redactor = Redactor::default();
    redactor.add(ws, "<workspace-id>");
    redactor.add(&lakehouse.id, "<lakehouse-id>");
    let (item, notebook_created, mut job) = if let Some(session) = &options.spark_session {
        let source =
            notebook::statistics_ipynb(&plan).map_err(fabric_step("generate the notebook"))?;
        progress("run the statistics program in the Spark session");
        let one = Instant::now();
        let ran = session.run_notebook(
            &source,
            "the statistics program",
            options.job_timeout,
            progress,
        );
        timings.insert("wait".to_owned(), seconds(one.elapsed()));
        problems.extend(ran.problem.map(|p| redactor.text(&p)));
        (None, false, ran.job)
    } else {
        let definition =
            notebook::statistics_definition(&plan).map_err(fabric_step("generate the notebook"))?;
        progress(&format!("notebook {notebook_name}"));
        let one = Instant::now();
        let (item, notebook_created) = fabric
            .ensure_item(
                ws,
                "Notebook",
                &notebook_name,
                Some("rayfin-migrate statistics of a staged copy"),
                &definition,
            )
            .map_err(fabric_step("create or update the notebook"))?;
        timings.insert("notebook".to_owned(), seconds(one.elapsed()));

        progress("run the statistics notebook");
        let one = Instant::now();
        let run = fabric
            .run_notebook_to_end(
                ws,
                &item.id,
                options.job_timeout,
                "the statistics notebook job",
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
                problems.push(format!("the statistics job ended as {status}: {reason}"));
                JobReport {
                    status,
                    failure: Some(reason),
                    ..JobReport::default()
                }
            }
            Err(error) => {
                problems.push(format!("waiting for the statistics job failed: {error}"));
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
    let mut statistics = None;
    match onelake.read(&lakehouse.id, &plan.result_path) {
        Ok(Some(bytes)) => match serde_json::from_slice::<Statistics>(&bytes) {
            Ok(document) => {
                match document
                    .runs
                    .iter()
                    .find(|r| r.run_id.as_deref() == Some(plan.run_id.as_str()))
                {
                    None => problems.push(format!(
                        "{} does not list this run; the notebook wrote nothing",
                        plan.result_path
                    )),
                    Some(r) => {
                        if let Some(s) = r.seconds {
                            timings.insert("program".to_owned(), s);
                        }
                        // The program counted the staging result it read in the lakehouse; it
                        // must be the one the caller holds.
                        if r.status == "succeeded" && !document.is_for(staging) {
                            problems.push(format!(
                                "the statistics are of staging run {}, not of {}",
                                document.staging_run_id.as_deref().unwrap_or("?"),
                                staging.run_id.as_deref().unwrap_or("?")
                            ));
                        }
                        if r.status != "succeeded" {
                            problems.push(format!(
                                "the statistics notebook {}: {}",
                                r.status,
                                r.error
                                    .as_ref()
                                    .map_or("no reason given", |e| e.message.as_str())
                            ));
                        }
                        // Another run can write the document between this run's write and this
                        // read, laying its values over this run's (see `Statistics::ran`).
                        if r.status == "succeeded"
                            && document.is_for(staging)
                            && !document.ran(&plan.program)
                            && let Some(last) = document.runs.last()
                        {
                            let by = if last.program == plan.program {
                                format!("a {} run of this statistics program", last.status)
                            } else {
                                let program: String = last.program.chars().take(12).collect();
                                if last.status == "succeeded" {
                                    format!("statistics program {program}")
                                } else {
                                    format!("a {} run of statistics program {program}", last.status)
                                }
                            };
                            problems.push(format!(
                                "{by} wrote {} after this run: its statistics no longer read as \
                                 this program's",
                                plan.result_path
                            ));
                        }
                    }
                }
                statistics = Some(document);
            }
            Err(error) => problems.push(format!(
                "{} is not a statistics document: {error}",
                plan.result_path
            )),
        },
        Ok(None) => problems.push(format!("the notebook wrote no {}", plan.result_path)),
        Err(error) => problems.push(format!("cannot read {}: {error}", plan.result_path)),
    }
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
    let notebook_source = notebook::statistics_ipynb(&StatisticsPlan {
        workspace_id: "<workspace-id>".to_owned(),
        lakehouse_id: "<lakehouse-id>".to_owned(),
        ..plan.clone()
    })
    .ok();
    Ok(StatisticsReport {
        staging_id,
        run_id: plan.run_id,
        notebook: notebook_name,
        notebook_created,
        notebook_deleted,
        notebook_left: notebook_left.map(|l| redactor.text(&l)),
        notebook_source,
        passed,
        job,
        timings,
        problems,
        statistics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One program computes the statistics on both paths, and the reader knows each of them:
    /// the separate notebook and the staging notebook's inline cells run `stats.py` verbatim
    /// (`notebook::tests` checks the inline cells; the inline cell only calls its `main`),
    /// its `STATISTICS` list is the set the Rust document reads (`rowCount` per table, the rest
    /// per column), and the program writes a key for each. A statistic added to one place only
    /// fails here, before a live run finds it "not known" on one path.
    #[test]
    fn both_paths_compute_the_statistics_the_reader_reads() {
        use std::collections::BTreeSet;
        let program = notebook::STATS_PY;
        let module = include_str!("statistics.rs");
        let listed: BTreeSet<String> = program
            .lines()
            .find_map(|l| l.strip_prefix("STATISTICS = ["))
            .and_then(|l| l.strip_suffix(']'))
            .unwrap()
            .split(',')
            .map(|s| s.trim().trim_matches('"').to_owned())
            .collect();
        let column = serde_json::to_value(ColumnStatistics {
            name: String::new(),
            distinct_count: Some(1),
            case_folded_distinct_count: Some(1),
            trailing_space_count: Some(1),
            non_ascii_count: Some(1),
            off_grid_count: Some(1),
            off_scale_counts: Some(vec![1]),
        })
        .unwrap();
        let mut read: BTreeSet<String> = column
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| *k != "name")
            .cloned()
            .collect();
        read.insert("rowCount".to_owned());
        assert_eq!(listed, read);
        let ends: BTreeSet<String> = program
            .lines()
            .find_map(|l| l.strip_prefix("RELATIONSHIP_STATISTICS = ["))
            .and_then(|l| l.strip_suffix(']'))
            .unwrap()
            .split(',')
            .map(|s| s.trim().trim_matches('"').to_owned())
            .collect();
        let end = serde_json::to_value(KeyStatistics::new(1, 1, 1)).unwrap();
        let end: BTreeSet<String> = end.as_object().unwrap().keys().cloned().collect();
        assert_eq!(ends, end);
        assert!(module.contains("| `distinct`, `nullKeys`, `unmatched` |"));
        for statistic in &ends {
            assert!(
                program.contains(&format!("\"{statistic}\":")),
                "stats.py writes no `{statistic}`"
            );
        }
        for statistic in &listed {
            assert!(
                program.contains(&format!("\"{statistic}\":")),
                "stats.py writes no `{statistic}`"
            );
            assert!(
                module.contains(&format!("| `{statistic}` |")),
                "the module's table does not list `{statistic}`"
            );
            assert!(
                !notebook::STATS_INLINE_PY.contains(statistic.as_str()),
                "the inline cell computes `{statistic}` itself"
            );
        }
    }

    fn staging(run: &str) -> StagingResult {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "stagingId": "s1", "runId": run, "inputKey": "k",
            "status": "succeeded", "environment": {}, "timings": {}, "extracts": [],
            "tables": [{
                "extract": "e", "schema": "Extract", "table": "T", "status": "succeeded",
                "deltaTable": "s1_t", "timings": {}, "candidateKeys": [],
                "columns": [
                    {"name": "A", "hyperType": "TEXT", "mapping": "exact", "deltaName": "a",
                     "deltaType": "string", "nullable": true},
                    {"name": "N", "hyperType": "BIG INT", "mapping": "exact", "deltaName": "n",
                     "deltaType": "bigint", "nullable": true}
                ]
            }],
            "notes": [], "removedTables": []
        }))
        .unwrap()
    }

    fn document(run: &str, runs: serde_json::Value) -> Statistics {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "stagingId": "s1", "stagingRunId": run, "stagingInputKey": "k",
            "runs": runs,
            "tables": [{"deltaTable": "s1_t", "rowCount": 3, "columns": [
                {"name": "a", "distinctCount": 3, "caseFoldedDistinctCount": 2}
            ]}]
        }))
        .unwrap()
    }

    #[test]
    fn a_document_reads_the_relationships_by_id_and_a_document_without_them() {
        let document: Statistics = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "stagingId": "s1", "stagingRunId": "r1", "stagingInputKey": "k",
            "runs": [], "tables": [],
            "relationships": [{"id": "r", "seconds": 1.5,
                "first": {"distinct": 40, "nullKeys": 2, "unmatched": 3},
                "second": {"distinct": 50, "nullKeys": 0, "unmatched": 13}}]
        }))
        .unwrap();
        let relationship = document.relationship("r").unwrap();
        assert_eq!(relationship.first, KeyStatistics::new(40, 2, 3));
        assert_eq!(relationship.second, KeyStatistics::new(50, 0, 13));
        assert!(document.relationship("other").is_none());
        assert!(document_without_relationships().relationships.is_empty());
    }

    fn document_without_relationships() -> Statistics {
        document("r1", serde_json::json!([]))
    }

    #[test]
    fn a_document_belongs_to_one_staging_run_and_to_the_program_of_its_last_run() {
        let runs = serde_json::json!([
            {"program": "p1", "status": "succeeded"},
            {"program": "p2", "status": "succeeded"},
            {"program": "p2", "status": "failed"}
        ]);
        let doc = document("r1", runs);
        assert!(doc.is_for(&staging("r1")));
        assert!(!doc.is_for(&staging("r2")));
        assert!(!doc.ran("p1"), "a later run wrote over its values");
        assert!(!doc.ran("p2"), "its last run failed");
        assert!(!doc.ran("p3"));
        let later = serde_json::json!([
            {"program": "p2", "status": "failed"},
            {"program": "p1", "status": "succeeded"}
        ]);
        assert!(document("r1", later).ran("p1"));
        let column = doc.column("s1_t", "a").unwrap();
        assert_eq!(
            (column.distinct_count, column.case_folded_distinct_count),
            (Some(3), Some(2))
        );
        assert!(doc.column("s1_t", "n").is_none());
    }
}
