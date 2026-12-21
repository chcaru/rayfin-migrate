//! The end-to-end staging run: upload the extracts of a packaged workbook to a lakehouse, run the
//! generated notebook, read its result back and compute the G0 verdict.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::capacity::CapacityWait;
use crate::encoding::parse_utc_micros;
use crate::error::Error;
use crate::fabric::{FabricClient, JobInstance};
use crate::g0::{self, Outcome, StagingResult, Verdict};
use crate::livy::SparkSession;
use crate::notebook::{
    self, CandidateKey, DerivePlan, DeriveTableSpec, ExtractUpload, HyperApi, InlineStatistics,
    SeedTable, StagingPlan, slug,
};
use crate::onelake::OneLakeClient;

/// The prefix every item this tool creates carries by default. Any prefix of the form
/// `rfm_<scope>_` is accepted (see [`check_item_prefix`]), so that separate efforts keep their
/// items apart.
pub const DEFAULT_ITEM_PREFIX: &str = "rfm_spike_";
/// The default lakehouse name.
pub const DEFAULT_LAKEHOUSE: &str = "rfm_spike_lakehouse";
/// The lakehouse `run` and `migrate data` use when none is named (and so a manifest entry that
/// names none).
pub const RUN_LAKEHOUSE: &str = "rfm_slice_lakehouse";
/// The longest staging id accepted.
pub const MAX_STAGING_ID: usize = 40;

/// What to stage and where.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StageOptions {
    /// The workspace to work in. Never reported.
    pub workspace_id: String,
    /// The lakehouse display name; created when absent.
    pub lakehouse_name: String,
    /// Every item name must start with this prefix.
    pub item_prefix: String,
    /// The staging id; derived from the workbook file name when absent.
    pub staging_id: Option<String>,
    /// Column sets to check for uniqueness.
    pub candidate_keys: Vec<CandidateKey>,
    /// How long to wait for the notebook job.
    pub job_timeout: Duration,
    /// Keep the intermediate parquet files in the lakehouse.
    pub keep_intermediate: bool,
    /// A content hash of the staging inputs (see [`stage_inputs`]), echoed by the notebook in
    /// the result document so that a later run can tell whether the staged copy is current.
    pub input_key: Option<String>,
    /// Leave the notebook in the workspace when its job failed, for debugging. Otherwise the
    /// notebook is deleted when its job ends, whatever the outcome.
    pub keep_failed_notebook: bool,
    /// Compute the statistics of the staged copy in the staging session, with the statistics
    /// program of this key ([`InlineStatistics`]). Not part of the staging key: a statistics
    /// failure there never fails the staging job, and the caller falls back to
    /// [`crate::statistics::compute`].
    pub statistics_program: Option<String>,
    /// Run the program as a statement of this Spark session instead of a notebook job of its
    /// own: no notebook item is created ([`crate::livy`]).
    pub spark_session: Option<Arc<SparkSession>>,
}

impl StageOptions {
    /// Defaults for a workspace and a lakehouse: the item prefix is the lakehouse name's
    /// `rfm_<scope>_` prefix, so that the notebook is named in the same scope.
    ///
    /// # Errors
    ///
    /// [`StageError::InvalidOption`] when the lakehouse name has no such prefix.
    pub fn for_lakehouse(
        workspace_id: impl Into<String>,
        lakehouse_name: &str,
    ) -> Result<Self, StageError> {
        let prefix = scope_prefix(lakehouse_name).ok_or_else(|| {
            StageError::InvalidOption(format!(
                "the lakehouse name `{lakehouse_name}` does not start with `rfm_<scope>_`"
            ))
        })?;
        let mut options = Self::new(workspace_id);
        lakehouse_name.clone_into(&mut options.lakehouse_name);
        options.item_prefix = prefix;
        Ok(options)
    }

    /// Defaults for a workspace: the default lakehouse and prefix, a 60-minute job timeout.
    #[must_use]
    pub fn new(workspace_id: impl Into<String>) -> Self {
        Self {
            workspace_id: workspace_id.into(),
            lakehouse_name: DEFAULT_LAKEHOUSE.to_owned(),
            item_prefix: DEFAULT_ITEM_PREFIX.to_owned(),
            staging_id: None,
            candidate_keys: Vec::new(),
            job_timeout: Duration::from_secs(60 * 60),
            keep_intermediate: false,
            input_key: None,
            keep_failed_notebook: false,
            statistics_program: None,
            spark_session: None,
        }
    }
}

/// Why a staging run could not produce a report.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StageError {
    /// The workbook cannot be read.
    #[error("cannot read the workbook {}: {source}", path.display())]
    Workbook {
        /// The workbook path.
        path: PathBuf,
        /// The cause.
        source: rfm_tableau::Error,
    },
    /// The workbook packages no extract this tool can stage.
    #[error("{file_name} has no Hyper extract to stage: {detail}")]
    NoExtract {
        /// The workbook file name.
        file_name: String,
        /// What it holds instead.
        detail: String,
    },
    /// An option is not acceptable.
    #[error("invalid option: {0}")]
    InvalidOption(String),
    /// A Fabric or OneLake call failed before the notebook could run.
    #[error("{step}: {source}")]
    Fabric {
        /// What was being done.
        step: String,
        /// The cause.
        source: Error,
    },
}

/// The report of a staging run. Holds no workspace, item or tenant identifiers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StageReport {
    /// The workbook file name.
    pub workbook: String,
    /// The staging id.
    pub staging_id: String,
    /// The lakehouse display name.
    pub lakehouse: String,
    /// Whether this run created the lakehouse.
    pub lakehouse_created: bool,
    /// The notebook display name.
    pub notebook: String,
    /// Whether this run created the notebook (otherwise its definition was replaced).
    pub notebook_created: bool,
    /// Whether the notebook was deleted when its job ended.
    pub notebook_deleted: bool,
    /// Why the notebook was left in the workspace, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notebook_left: Option<String>,
    /// The notebook's source as it ran, with the workspace and lakehouse ids replaced by
    /// placeholders: kept locally, since the item is deleted.
    #[serde(skip)]
    pub notebook_source: Option<String>,
    /// The id of the statistics run the staging session was asked to make after staging (see
    /// [`StageOptions::statistics_program`]); whether it succeeded is in the statistics document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statistics_run: Option<String>,
    /// The G0 outcome, including run-level problems.
    pub outcome: Outcome,
    /// The uploaded extracts.
    pub extracts: Vec<UploadReport>,
    /// The notebook job.
    pub job: JobReport,
    /// Seconds per phase, measured by the client: `upload`, `notebook` (create or update the
    /// definition), `wait` (first submission to the final job state, including any wait for
    /// capacity), `capacityWait` (when the capacity refused the job), `readBack` (the result
    /// document and each table's Delta log through OneLake), `listing` (one listing of the
    /// Lakehouse tables API), `total`;
    /// and derived from service times: `queue` (submission to the job start, includes clock
    /// skew), `sessionStart` (job start to the program cell start: Spark session and the cells
    /// before), `program` (the program cell), `jobEnd` (program end to job end).
    pub timings: BTreeMap<String, f64>,
    /// Seconds per phase inside the notebook, summed over tables.
    pub notebook_timings: BTreeMap<String, f64>,
    /// Versions and how the Hyper API was made available, as the notebook reported.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub environment: serde_json::Value,
    /// The G0 verdict, when the result document could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    /// The tables the Lakehouse tables API lists for this staging id, asked once after the
    /// Delta logs were read: a table missing here but present in OneLake is named in the
    /// verdict's `notYetListed`.
    pub lakehouse_tables: Vec<String>,
    /// Tables of an earlier run for this staging id that were removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_tables: Vec<String>,
    /// Remarks from the notebook, and from the client when the tables API failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Run-level problems found by the client.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// One uploaded extract.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct UploadReport {
    /// The asset path inside the workbook.
    pub asset: String,
    /// The lakehouse-relative path.
    pub path: String,
    /// Bytes uploaded.
    pub bytes: u64,
    /// Seconds.
    pub seconds: f64,
}

/// The notebook job's final state.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct JobReport {
    /// The final status, or `unknown` when the wait failed.
    pub status: String,
    /// The failure reason or the wait error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// When the service started the job (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time_utc: Option<String>,
    /// When the job ended (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time_utc: Option<String>,
    /// What waiting for capacity cost, when the capacity refused the job before it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<CapacityWait>,
    /// Whether the program ran as a statement of the run's Spark session rather than as a
    /// notebook job of its own (the job's service times are then absent).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_session: bool,
}

/// Stages every Hyper extract of a packaged workbook and checks G0. `progress` receives one
/// human-readable line per step.
///
/// A failed notebook run still yields a report (with outcome `incomplete` or `fail`); errors are
/// for what prevents the run from starting.
///
/// # Errors
///
/// [`StageError`] when the workbook cannot be read or has no extract, an option is invalid, or
/// preparing the lakehouse, the upload or the notebook fails.
pub fn stage(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    workbook: &Path,
    options: &StageOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<StageReport, StageError> {
    let started = Instant::now();
    let mut timings = BTreeMap::new();
    let raw = rfm_tableau::open(workbook).map_err(|source| StageError::Workbook {
        path: workbook.to_path_buf(),
        source,
    })?;
    let file_name = raw.source.file_name.clone();
    let assets = hyper_assets(&raw)?;
    let staging_id = match &options.staging_id {
        Some(id) => validate_staging_id(id)?,
        None => default_staging_id(workbook),
    };
    let notebook_name = format!("{}stage_{staging_id}", options.item_prefix);
    check_names(
        &options.item_prefix,
        &[&options.lakehouse_name, &notebook_name],
    )?;
    let ws = options.workspace_id.as_str();
    let fabric_step = |step: &str| {
        let step = step.to_owned();
        move |source| StageError::Fabric { step, source }
    };

    progress(&format!("lakehouse {}", options.lakehouse_name));
    let (lakehouse, lakehouse_created) = fabric
        .ensure_lakehouse(
            ws,
            &options.lakehouse_name,
            Some("rayfin-migrate staging spike"),
        )
        .map_err(fabric_step("prepare the lakehouse"))?;

    let staging_dir = format!("Files/rfm/staging/{staging_id}");
    let slugs = extract_slugs(&assets);
    let mut uploads = Vec::new();
    let mut extracts = Vec::new();
    let upload_started = Instant::now();
    for (asset, extract_slug) in assets.iter().zip(&slugs) {
        let path = format!("{staging_dir}/extracts/{extract_slug}.hyper");
        progress(&format!("upload {asset} ({} bytes)", size_of(&raw, asset)));
        let one = Instant::now();
        let bytes = upload_asset(onelake, &lakehouse.id, workbook, asset, &path)?;
        uploads.push(UploadReport {
            asset: asset.clone(),
            path: path.clone(),
            bytes,
            seconds: seconds(one.elapsed()),
        });
        extracts.push(ExtractUpload::new(
            asset.clone(),
            path,
            extract_slug.clone(),
        ));
    }
    timings.insert("upload".to_owned(), seconds(upload_started.elapsed()));

    let run_id = run_id();
    let plan = StagingPlan {
        staging_id: staging_id.clone(),
        run_id: run_id.clone(),
        workspace_id: options.workspace_id.clone(),
        lakehouse_id: lakehouse.id.clone(),
        result_path: format!("{staging_dir}/g0.json"),
        staging_dir,
        hyper_api: HyperApi::default(),
        extracts,
        candidate_keys: options.candidate_keys.clone(),
        keep_intermediate: options.keep_intermediate,
        input_key: options.input_key.clone(),
        statistics: options.statistics_program.as_ref().map(|program| {
            InlineStatistics::new(
                format!("{run_id}-statistics"),
                program.clone(),
                crate::statistics::statistics_path(&staging_id),
            )
        }),
    };
    let statistics_run = plan.statistics.as_ref().map(|s| s.run_id.clone());
    let mut problems = Vec::new();
    let mut redactor = Redactor::default();
    redactor.add(ws, "<workspace-id>");
    redactor.add(&lakehouse.id, "<lakehouse-id>");
    let mut submitted_utc = None;
    let (notebook_item, notebook_created, mut job) = if let Some(session) = &options.spark_session {
        let source =
            notebook::notebook_ipynb(&plan).map_err(fabric_step("generate the notebook"))?;
        progress("run the staging program in the Spark session");
        let one = Instant::now();
        let ran = session.run_notebook(
            &source,
            "the staging program",
            options.job_timeout,
            progress,
        );
        timings.insert("wait".to_owned(), seconds(one.elapsed()));
        problems.extend(ran.problem.map(|p| redactor.text(&p)));
        (None, false, ran.job)
    } else {
        let definition =
            notebook::notebook_definition(&plan).map_err(fabric_step("generate the notebook"))?;
        progress(&format!("notebook {notebook_name}"));
        let one = Instant::now();
        let (notebook_item, notebook_created) = fabric
            .ensure_item(
                ws,
                "Notebook",
                &notebook_name,
                Some("rayfin-migrate staging spike"),
                &definition,
            )
            .map_err(fabric_step("create or update the notebook"))?;
        timings.insert("notebook".to_owned(), seconds(one.elapsed()));

        progress("run the notebook");
        let one = Instant::now();
        let run = fabric
            .run_notebook_to_end(
                ws,
                &notebook_item.id,
                options.job_timeout,
                "the staging notebook job",
                &mut |line| progress(line),
            )
            .map_err(|error| {
                let _ = retire_notebook(
                    fabric,
                    ws,
                    &notebook_item.id,
                    true,
                    options.keep_failed_notebook,
                    progress,
                );
                StageError::Fabric {
                    step: "submit the notebook job".to_owned(),
                    source: error,
                }
            })?;
        submitted_utc = utc_micros(run.submitted);
        let capacity = run.capacity;
        let mut job = match run.outcome {
            Ok(instance) => job_report(&instance, None),
            Err(Error::JobFailed {
                job_instance_id,
                status,
                failure,
            }) => {
                // The final instance carries the times; fetch it again for them.
                let instance = fabric
                    .get_job_instance(ws, &notebook_item.id, &job_instance_id)
                    .ok();
                let reason =
                    failure.map_or_else(|| "no reason given".to_owned(), |f| f.to_string());
                problems.push(format!("the notebook job ended as {status}: {reason}"));
                let mut report = instance.map_or_else(JobReport::default, |i| job_report(&i, None));
                report.status = status;
                report.failure = Some(reason);
                report
            }
            Err(error) => {
                problems.push(format!("waiting for the notebook job failed: {error}"));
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
        redactor.add(&notebook_item.id, "<notebook-id>");
        (Some(notebook_item), notebook_created, job)
    };
    job.failure = job.failure.map(|f| redactor.text(&f));
    progress(&format!("job {}", job.status));

    let one = Instant::now();
    let result = read_result(onelake, &lakehouse.id, &plan, &redactor, &mut problems);
    let written: Vec<&str> = result
        .iter()
        .flat_map(|r| r.tables.iter())
        .filter_map(|t| t.delta_table.as_deref())
        .collect();
    let logged = match logged_tables(onelake, &lakehouse.id, &written) {
        Ok(tables) => Some(tables),
        Err(error) => {
            problems.push(format!(
                "reading the Delta logs through OneLake failed: {error}"
            ));
            None
        }
    };
    timings.insert("readBack".to_owned(), seconds(one.elapsed()));
    // The tables API is a second witness, asked once: its catalog can follow OneLake by
    // minutes, so a table it does not list yet is named and holds nothing back.
    let one = Instant::now();
    let mut notes_of_run = Vec::new();
    let listed = match fabric.list_lakehouse_tables(ws, &lakehouse.id) {
        Ok(tables) => Some(tables.into_iter().map(|t| t.name).collect::<Vec<_>>()),
        Err(error) => {
            notes_of_run.push(format!(
                "the Lakehouse tables API failed ({error}); the tables are confirmed by their \
                 Delta logs alone"
            ));
            None
        }
    };
    timings.insert("listing".to_owned(), seconds(one.elapsed()));

    let expected: Vec<String> = assets.clone();
    let verdict = match (&result, &logged) {
        (Some(r), Some(logged)) => Some(g0::evaluate(
            r,
            &expected,
            Some(g0::Presence::logged(logged).with_listing(listed.as_deref())),
        )),
        (Some(r), None) => Some(g0::evaluate(r, &expected, None)),
        (None, _) => None,
    };
    if let Some(v) = verdict.as_ref().filter(|v| !v.not_yet_listed.is_empty()) {
        progress(&format!(
            "staged; not yet listed by the tables API: {} (OneLake holds their Delta logs)",
            v.not_yet_listed.join(", ")
        ));
    }
    let prefix = format!("{staging_id}_");
    let lakehouse_tables: Vec<String> = listed
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name.starts_with(&prefix))
        .collect();

    derive_service_timings(&mut timings, submitted_utc, &job, result.as_ref());
    let outcome = match &verdict {
        Some(v) if problems.is_empty() => v.outcome,
        Some(v) => v.outcome.max(Outcome::Incomplete),
        None => Outcome::Incomplete,
    };
    let (notebook_deleted, notebook_left) = notebook_item
        .as_ref()
        .map_or(Ok((false, None)), |item| {
            retire_notebook(
                fabric,
                ws,
                &item.id,
                outcome != Outcome::Pass,
                options.keep_failed_notebook,
                progress,
            )
        })
        .map_err(fabric_step("delete the notebook"))?;
    timings.insert("total".to_owned(), seconds(started.elapsed()));
    let notebook_source = notebook::notebook_ipynb(&StagingPlan {
        workspace_id: "<workspace-id>".to_owned(),
        lakehouse_id: "<lakehouse-id>".to_owned(),
        ..plan
    })
    .ok();
    Ok(StageReport {
        workbook: file_name,
        staging_id,
        lakehouse: options.lakehouse_name.clone(),
        lakehouse_created,
        notebook: notebook_name,
        notebook_created,
        notebook_deleted,
        notebook_left: notebook_left.map(|l| redactor.text(&l)),
        notebook_source,
        statistics_run,
        outcome,
        extracts: uploads,
        job,
        timings,
        notebook_timings: result
            .as_ref()
            .map(|r| r.timings.clone())
            .unwrap_or_default(),
        environment: result
            .as_ref()
            .map_or(serde_json::Value::Null, |r| r.environment.clone()),
        verdict,
        lakehouse_tables,
        removed_tables: result
            .as_ref()
            .map(|r| r.removed_tables.clone())
            .unwrap_or_default(),
        notes: result
            .map(|r| r.notes)
            .unwrap_or_default()
            .into_iter()
            .chain(notes_of_run.iter().map(|n| redactor.text(n)))
            .collect(),
        problems: problems.iter().map(|p| redactor.text(p)).collect(),
    })
}

/// Feeds `feed` everything that determines the tables [`stage`] writes for a staging id, each
/// part preceded by its length: the notebook program, the Hyper API version, the options that
/// reach the notebook, and the name and the bytes of every extract. Hashing the parts gives the
/// input key to pass in [`StageOptions::input_key`]; equal keys mean an equal staged copy. The
/// rest of the workbook (worksheets, calculations) does not reach staging and is not fed.
///
/// Returns the extract assets, for [`g0::evaluate`].
///
/// # Errors
///
/// [`StageError`] when the workbook cannot be read or has no extract.
pub fn stage_inputs(
    workbook: &Path,
    options: &StageOptions,
    feed: &mut dyn FnMut(&[u8]),
) -> Result<Vec<String>, StageError> {
    let raw = rfm_tableau::open(workbook).map_err(|source| StageError::Workbook {
        path: workbook.to_path_buf(),
        source,
    })?;
    let assets = hyper_assets(&raw)?;
    fn part(feed: &mut dyn FnMut(&[u8]), bytes: &[u8]) {
        feed(&u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
        feed(bytes);
    }
    part(feed, notebook::STAGE_PY.as_bytes());
    part(feed, notebook::HYPER_API_PACKAGE.as_bytes());
    part(feed, notebook::HYPER_API_VERSION.as_bytes());
    part(feed, &[u8::from(options.keep_intermediate)]);
    for key in &options.candidate_keys {
        part(feed, key.table.as_bytes());
        for column in &key.columns {
            part(feed, column.as_bytes());
        }
        part(feed, &[]);
    }
    for asset in &assets {
        part(feed, asset.as_bytes());
        let file = File::open(workbook).map_err(|source| StageError::Workbook {
            path: workbook.to_path_buf(),
            source: rfm_tableau::Error::Open {
                path: workbook.to_path_buf(),
                source,
            },
        })?;
        let read = rfm_tableau::with_asset_reader(
            BufReader::new(file),
            asset,
            &rfm_tableau::Limits::default(),
            |reader, size| -> std::io::Result<()> {
                feed(&size.to_le_bytes());
                let mut buffer = vec![0_u8; 1 << 16];
                loop {
                    let n = reader.read(&mut buffer)?;
                    if n == 0 {
                        return Ok(());
                    }
                    feed(buffer.get(..n).unwrap_or_default());
                }
            },
        )
        .map_err(|source| StageError::Workbook {
            path: workbook.to_path_buf(),
            source,
        })?;
        read.map_err(|source| StageError::Workbook {
            path: workbook.to_path_buf(),
            source: rfm_tableau::Error::Open {
                path: workbook.to_path_buf(),
                source,
            },
        })?;
    }
    Ok(assets)
}

/// The `rfm_<scope>_` prefix of an item name, where the scope is lowercase ASCII letters and
/// digits; `None` when the name has no such prefix or nothing follows it.
#[must_use]
pub fn scope_prefix(name: &str) -> Option<String> {
    let rest = name.strip_prefix("rfm_")?;
    let (scope, tail) = rest.split_once('_')?;
    let valid = !scope.is_empty()
        && !tail.is_empty()
        && scope
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    valid.then(|| format!("rfm_{scope}_"))
}

/// Checks an item prefix: `rfm_<scope>_` with a scope of lowercase ASCII letters and digits.
///
/// # Errors
///
/// [`StageError::InvalidOption`] otherwise.
pub fn check_item_prefix(prefix: &str) -> Result<(), StageError> {
    let shaped = prefix
        .strip_suffix('_')
        .and_then(|p| scope_prefix(&format!("{p}_x")))
        .is_some_and(|p| p == prefix);
    if shaped {
        Ok(())
    } else {
        Err(StageError::InvalidOption(format!(
            "the item prefix `{prefix}` is not `rfm_<scope>_` with a scope of lowercase letters \
             and digits"
        )))
    }
}

pub(crate) fn check_names(prefix: &str, names: &[&str]) -> Result<(), StageError> {
    check_item_prefix(prefix)?;
    for name in names {
        if name.len() <= prefix.len() || !name.starts_with(prefix) {
            return Err(StageError::InvalidOption(format!(
                "item name `{name}` does not start with `{prefix}`"
            )));
        }
    }
    Ok(())
}

/// What the derive step writes and where.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DeriveOptions {
    /// The workspace. Never reported.
    pub workspace_id: String,
    /// The lakehouse that holds the staging run. Not created when absent.
    pub lakehouse_name: String,
    /// The prefix of the notebook name; `rfm_<scope>_`.
    pub item_prefix: String,
    /// The staging id whose tables are read.
    pub staging_id: String,
    /// The model id: names the notebook (`<prefix>derive_<model id>`) and the result document
    /// ([`derive_result_path`]). Several model ids may read one staging id. Defaults to the
    /// staging id.
    pub model_id: String,
    /// The model tables to write.
    pub tables: Vec<DeriveTableSpec>,
    /// How long to wait for the notebook job.
    pub job_timeout: Duration,
    /// A content hash of the derive inputs, echoed by the notebook in the result document.
    pub input_key: Option<String>,
    /// Seed tables, each with its file's bytes: uploaded to the seed's path before the notebook
    /// runs and registered as views ([`crate::notebook::SeedTable`]).
    pub seeds: Vec<(SeedTable, Vec<u8>)>,
    /// The Delta version each source table is read at, where one is fixed (a bound table's;
    /// [`DerivePlan::versions`]).
    pub versions: BTreeMap<String, u64>,
    /// The path under `Tables/` of each source table not at `Tables/<its name>`, by the name
    /// the derive SQL reads it as ([`DerivePlan::sources`]).
    pub sources: BTreeMap<String, String>,
    /// The schema the model tables are written in, in a lakehouse with schemas
    /// ([`DerivePlan::table_schema`]).
    pub table_schema: Option<String>,
    /// Leave the notebook in the workspace when its job failed (see
    /// [`StageOptions::keep_failed_notebook`]).
    pub keep_failed_notebook: bool,
    /// Run the program in this Spark session (see [`StageOptions::spark_session`]).
    pub spark_session: Option<Arc<SparkSession>>,
}

impl DeriveOptions {
    /// Options for a staging run's lakehouse; the item prefix is the lakehouse name's.
    ///
    /// # Errors
    ///
    /// [`StageError::InvalidOption`] when the lakehouse name has no `rfm_<scope>_` prefix.
    pub fn new(
        workspace_id: impl Into<String>,
        lakehouse_name: &str,
        staging_id: impl Into<String>,
        tables: Vec<DeriveTableSpec>,
    ) -> Result<Self, StageError> {
        let stage = StageOptions::for_lakehouse(workspace_id, lakehouse_name)?;
        let staging_id = staging_id.into();
        Ok(Self {
            workspace_id: stage.workspace_id,
            lakehouse_name: stage.lakehouse_name,
            item_prefix: stage.item_prefix,
            model_id: staging_id.clone(),
            staging_id,
            tables,
            job_timeout: Duration::from_secs(30 * 60),
            input_key: None,
            seeds: Vec::new(),
            versions: BTreeMap::new(),
            sources: BTreeMap::new(),
            table_schema: None,
            keep_failed_notebook: false,
            spark_session: None,
        })
    }
}

/// The report of a derive run. Holds no workspace, item or tenant identifiers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DeriveReport {
    /// The staging id.
    pub staging_id: String,
    /// The model id.
    pub model_id: String,
    /// The run id written into the result document ([`derive_result_path`]).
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
    /// [`StageReport::notebook_source`]).
    #[serde(skip)]
    pub notebook_source: Option<String>,
    /// The notebook job.
    pub job: JobReport,
    /// One entry per model table, as the notebook reported it.
    pub tables: Vec<DerivedTable>,
    /// The seed tables, as the notebook read them back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seeds: Vec<SeedRead>,
    /// The Spark version and the V-Order settings in effect, as the notebook reported them.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub environment: serde_json::Value,
    /// Seconds per phase, measured by the client: `notebook`, `wait` (first submission to the
    /// final job state), `capacityWait` (when the capacity refused the job), `readBack`,
    /// `total`; and `program` as the notebook measured it.
    pub timings: BTreeMap<String, f64>,
    /// Whether the job succeeded, every table was written, and each has its source's row count.
    pub passed: bool,
    /// Run-level problems.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// One model table written by the derive step.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DerivedTable {
    /// The model table.
    pub table: String,
    /// The Delta table written.
    pub delta_table: String,
    /// The staged table read.
    pub source_table: String,
    /// Rows of the staged table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_rows: Option<u64>,
    /// Rows of the staged table the statement keeps, when it filters rows (row filters, semi
    /// joins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_rows: Option<u64>,
    /// Per date or date-time column (by Delta name), the values the model cannot hold that the
    /// statement wrote as null; only columns with any.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unheld_dates: BTreeMap<String, u64>,
    /// Per geocoded column (by Delta name), the distinct members of the rows written and how
    /// the gazetteer placed them; only tables that geocode places.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub geocoded: BTreeMap<String, GeocodeCounts>,
    /// Rows of the written table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// `succeeded` or `failed`.
    pub status: String,
    /// Seconds the statement and the write took.
    #[serde(default)]
    pub seconds: f64,
    /// Why the table failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<crate::g0::NotebookError>,
}

impl DerivedTable {
    /// The rows the written table should have: those the statement keeps, or else every row of
    /// its source.
    #[must_use]
    pub fn expected_rows(&self) -> Option<u64> {
        self.kept_rows.or(self.source_rows)
    }
}

/// How the gazetteer placed the members of one geocoded column: distinct members (a place and
/// its parent; null is not a member), and of them those it resolved to one place, to several,
/// or to none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct GeocodeCounts {
    /// Distinct members.
    #[serde(default)]
    pub members: u64,
    /// Members placed at one place.
    #[serde(default)]
    pub resolved: u64,
    /// Members the gazetteer holds more than once (a name shared by places that no parent or
    /// default country tells apart), written as null.
    #[serde(default)]
    pub ambiguous: u64,
    /// Members the gazetteer does not hold, written as null.
    #[serde(default)]
    pub unknown: u64,
    /// Of the members placed at one place, those a GeoNames city places (CC BY 4.0: a map
    /// drawn from the column shows the credit). `None` when not counted (a record written before
    /// the count), which is not `Some(0)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geonames: Option<u64>,
}

/// A seed table as the derive program read it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SeedRead {
    /// The view name.
    pub table: String,
    /// The lakehouse-relative path of the file.
    pub path: String,
    /// The rows the file was written with.
    pub expected_rows: u64,
    /// The rows read, when the file could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// Why it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What is wrong with the seeds a derive program read, against those its plan gave it: a seed
/// not read back, or read with another number of rows. The program fails such a run itself; this
/// check also holds for a result document whose program did not check (one of an earlier
/// version).
#[must_use]
pub fn seed_problems(planned: &[SeedTable], read: &[SeedRead]) -> Vec<String> {
    let mut problems = Vec::new();
    for seed in planned {
        match read.iter().find(|r| r.table == seed.table) {
            None => problems.push(format!(
                "the seed table {} was not read back: the derive SQL found no rows in it",
                seed.table
            )),
            Some(r) if r.rows != Some(seed.rows) => problems.push(format!(
                "the seed table {} has {} rows; its file {} was written with {}",
                seed.table,
                r.rows.map_or_else(|| "no".to_owned(), |n| n.to_string()),
                seed.path,
                seed.rows
            )),
            Some(_) => {}
        }
    }
    problems
}

/// The result document of a derive run, as the notebook writes it at [`derive_result_path`].
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DeriveResult {
    /// The staging id the run read.
    #[serde(default)]
    pub staging_id: Option<String>,
    /// The model id the run wrote (absent in documents of earlier versions).
    #[serde(default)]
    pub model_id: Option<String>,
    /// The run id from the plan.
    #[serde(default)]
    pub run_id: Option<String>,
    /// The caller's input key, echoed from the plan.
    #[serde(default)]
    pub input_key: Option<String>,
    /// `succeeded` or `failed`.
    pub status: String,
    /// Seconds the program took.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// One entry per model table.
    #[serde(default)]
    pub tables: Vec<DerivedTable>,
    /// The seed tables, as the program read them back.
    #[serde(default)]
    pub seeds: Vec<SeedRead>,
    /// The Spark version and the V-Order settings.
    #[serde(default)]
    pub environment: serde_json::Value,
    /// Why the run failed, when it did.
    #[serde(default)]
    pub error: Option<crate::g0::NotebookError>,
}

impl DeriveResult {
    /// Whether the run succeeded and wrote every table with its source's row count.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.status == "succeeded"
            && !self.tables.is_empty()
            && self
                .tables
                .iter()
                .all(|t| t.status == "succeeded" && t.rows.is_some() && t.rows == t.expected_rows())
    }
}

/// The lakehouse directory of a model id's documents, `Files/rfm/models/<model id>`.
#[must_use]
pub fn model_dir(model_id: &str) -> String {
    format!("Files/rfm/models/{model_id}")
}

/// The lakehouse path of a model id's derive result document.
#[must_use]
pub fn derive_result_path(model_id: &str) -> String {
    format!("{}/derive.json", model_dir(model_id))
}

/// Checks a model id: the same shape as a staging id.
///
/// # Errors
///
/// [`StageError::InvalidOption`] otherwise.
pub fn validate_model_id(id: &str) -> Result<String, StageError> {
    validate_staging_id(id).map_err(|_| {
        StageError::InvalidOption(format!(
            "model id `{id}` must be lowercase letters, digits and single underscores, start \
             with a letter and have at most {MAX_STAGING_ID} characters"
        ))
    })
}

/// Runs the derive step: writes the model tables of a model id from a staging run with
/// generated Spark SQL, with a generated notebook (`<prefix>derive_<model id>`), and checks that
/// every table was written with its source's row count. Re-running replaces the tables in place.
///
/// A failed run still yields a report (`passed` false, with the notebook's error); errors are
/// for what prevents the run from starting.
///
/// # Errors
///
/// [`StageError`] when an option is invalid, the lakehouse does not exist, or the notebook
/// cannot be created or submitted.
pub fn derive(
    fabric: &FabricClient,
    onelake: &OneLakeClient,
    options: &DeriveOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<DeriveReport, StageError> {
    let started = Instant::now();
    let mut timings = BTreeMap::new();
    let staging_id = validate_staging_id(&options.staging_id)?;
    let model_id = validate_model_id(&options.model_id)?;
    let notebook_name = format!("{}derive_{model_id}", options.item_prefix);
    check_names(
        &options.item_prefix,
        &[&options.lakehouse_name, &notebook_name],
    )?;
    if options.tables.is_empty() {
        return Err(StageError::InvalidOption(
            "the derive step has no table to write".to_owned(),
        ));
    }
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
    let plan = DerivePlan {
        staging_id: staging_id.clone(),
        model_id: model_id.clone(),
        run_id: run_id(),
        workspace_id: options.workspace_id.clone(),
        lakehouse_id: lakehouse.id.clone(),
        result_path: derive_result_path(&model_id),
        tables: options.tables.clone(),
        input_key: options.input_key.clone(),
        seeds: options.seeds.iter().map(|(seed, _)| seed.clone()).collect(),
        versions: options.versions.clone(),
        sources: options.sources.clone(),
        table_schema: options.table_schema.clone(),
    };
    if !options.seeds.is_empty() {
        let one = Instant::now();
        for (seed, bytes) in &options.seeds {
            // A seed's file is named after its content: one already there of the same length
            // is the same file, staged by an earlier run of any workbook.
            let directory = seed.path.rsplit_once('/').map_or("", |(d, _)| d);
            let present = onelake
                .list(&lakehouse.id, directory, false)
                .map_err(fabric_step("list the seed tables"))?
                .unwrap_or_default()
                .iter()
                .any(|e| {
                    !e.is_directory
                        && e.name.ends_with(&format!("/{}", seed.path))
                        && e.content_length == bytes.len() as u64
                });
            if present {
                progress(&format!("seed {}: present, not uploaded", seed.path));
            } else {
                progress(&format!("seed {}: upload {} bytes", seed.path, bytes.len()));
                onelake
                    .upload_bytes(&lakehouse.id, &seed.path, bytes)
                    .map_err(fabric_step("upload a seed table"))?;
            }
        }
        timings.insert("seeds".to_owned(), seconds(one.elapsed()));
    }
    let mut problems = Vec::new();
    let mut redactor = Redactor::default();
    redactor.add(ws, "<workspace-id>");
    redactor.add(&lakehouse.id, "<lakehouse-id>");
    let (notebook_item, notebook_created, mut job) = if let Some(session) = &options.spark_session {
        let source = notebook::derive_ipynb(&plan).map_err(fabric_step("generate the notebook"))?;
        progress("run the derive program in the Spark session");
        let one = Instant::now();
        let ran =
            session.run_notebook(&source, "the derive program", options.job_timeout, progress);
        timings.insert("wait".to_owned(), seconds(one.elapsed()));
        problems.extend(ran.problem.map(|p| redactor.text(&p)));
        (None, false, ran.job)
    } else {
        let definition =
            notebook::derive_definition(&plan).map_err(fabric_step("generate the notebook"))?;
        progress(&format!("notebook {notebook_name}"));
        let one = Instant::now();
        let (notebook_item, notebook_created) = fabric
            .ensure_item(
                ws,
                "Notebook",
                &notebook_name,
                Some("rayfin-migrate derive step"),
                &definition,
            )
            .map_err(fabric_step("create or update the notebook"))?;
        timings.insert("notebook".to_owned(), seconds(one.elapsed()));

        progress("run the derive notebook");
        let one = Instant::now();
        let run = fabric
            .run_notebook_to_end(
                ws,
                &notebook_item.id,
                options.job_timeout,
                "the derive notebook job",
                &mut |line| progress(line),
            )
            .map_err(|error| {
                let _ = retire_notebook(
                    fabric,
                    ws,
                    &notebook_item.id,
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
                problems.push(format!("the derive job ended as {status}: {reason}"));
                JobReport {
                    status,
                    failure: Some(reason),
                    ..JobReport::default()
                }
            }
            Err(error) => {
                problems.push(format!("waiting for the derive job failed: {error}"));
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
        redactor.add(&notebook_item.id, "<notebook-id>");
        (Some(notebook_item), notebook_created, job)
    };
    job.failure = job.failure.map(|f| redactor.text(&f));
    progress(&format!("job {}", job.status));

    let one = Instant::now();
    let mut tables = Vec::new();
    let mut seeds = Vec::new();
    let mut environment = serde_json::Value::Null;
    match onelake.read(&lakehouse.id, &plan.result_path) {
        Ok(Some(bytes)) => {
            match serde_json::from_slice::<serde_json::Value>(&bytes).and_then(|mut value| {
                redactor.value(&mut value);
                serde_json::from_value::<DeriveResult>(value)
            }) {
                Ok(result) if result.run_id.as_deref() == Some(plan.run_id.as_str()) => {
                    if result.status != "succeeded" {
                        let reason = result.error.as_ref().map_or_else(
                            || "see the failed tables".to_owned(),
                            |e| e.message.clone(),
                        );
                        problems.push(format!("the derive notebook {}: {reason}", result.status));
                    }
                    if let Some(s) = result.seconds {
                        timings.insert("program".to_owned(), s);
                    }
                    problems.extend(seed_problems(&plan.seeds, &result.seeds));
                    tables = result.tables;
                    seeds = result.seeds;
                    environment = result.environment;
                }
                Ok(_) => problems.push(format!(
                    "{} was left by an earlier run; this run wrote none",
                    plan.result_path
                )),
                Err(error) => problems.push(format!(
                    "{} is not a derive result: {error}",
                    plan.result_path
                )),
            }
        }
        Ok(None) => problems.push(format!("the notebook wrote no {}", plan.result_path)),
        Err(error) => problems.push(format!("cannot read {}: {error}", plan.result_path)),
    }
    timings.insert("readBack".to_owned(), seconds(one.elapsed()));
    for spec in &options.tables {
        match tables.iter().find(|t| t.delta_table == spec.delta_table) {
            None => problems.push(format!("the table {} was not reported", spec.delta_table)),
            Some(t) if t.status != "succeeded" => problems.push(format!(
                "the table {} failed: {}",
                t.delta_table,
                t.error
                    .as_ref()
                    .map_or("no reason given", |e| e.message.as_str())
            )),
            Some(t) if t.rows.is_none() || t.rows != t.expected_rows() => problems.push(format!(
                "the table {} has {} rows, its source {}{}",
                t.delta_table,
                t.rows.map_or_else(|| "no".to_owned(), |n| n.to_string()),
                t.source_rows
                    .map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
                t.kept_rows.map_or_else(String::new, |n| format!(
                    " of which the statement keeps {n}"
                ))
            )),
            Some(_) => {}
        }
    }
    let passed = problems.is_empty() && job.status == "Completed";
    let (notebook_deleted, notebook_left) = notebook_item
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
    let notebook_source = notebook::derive_ipynb(&DerivePlan {
        workspace_id: "<workspace-id>".to_owned(),
        lakehouse_id: "<lakehouse-id>".to_owned(),
        ..plan.clone()
    })
    .ok();
    Ok(DeriveReport {
        staging_id,
        model_id,
        run_id: plan.run_id,
        notebook: notebook_name,
        notebook_created,
        notebook_deleted,
        notebook_left: notebook_left.map(|l| redactor.text(&l)),
        notebook_source,
        passed,
        job,
        tables,
        seeds,
        environment,
        timings,
        problems,
    })
}

/// Deletes a job's notebook for good once its job has ended, unless the job `failed` and failed
/// notebooks are kept: a notebook is a workspace item, a workspace holds at most 1,000, and a
/// notebook deleted the service's default way is only deleted softly and keeps its slot for the
/// tenant's retention period (see `docs/architecture.md`, "The workspace's 1,000 items"). Its
/// source is kept locally by the caller. Returns whether it was deleted and, when it was not,
/// why. A failed delete is not a failed job: it is reported, and `fabric clean` removes what is
/// left.
///
/// # Errors
///
/// [`Error::RoleRequired`] when the identity is not a workspace Admin, which deleting for good
/// needs: the notebook is left in the workspace rather than deleted softly, and the run fails
/// loudly instead of filling the workspace unseen.
pub(crate) fn retire_notebook(
    fabric: &FabricClient,
    workspace_id: &str,
    item_id: &str,
    failed: bool,
    keep_failed: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<(bool, Option<String>), Error> {
    if failed && keep_failed {
        progress("keep the notebook: its job failed and failed notebooks are kept");
        return Ok((
            false,
            Some("its job failed and failed notebooks are kept".to_owned()),
        ));
    }
    match fabric.delete_item_permanently(workspace_id, item_id) {
        Ok(_) => {
            progress("delete the notebook for good");
            Ok((true, None))
        }
        Err(error @ Error::RoleRequired { .. }) => {
            progress(&format!("the notebook is left in the workspace: {error}"));
            Err(error)
        }
        Err(error) => {
            progress("the notebook could not be deleted");
            Ok((false, Some(format!("deleting it failed: {error}"))))
        }
    }
}

/// Replaces workspace and item ids in text that came from the service or the notebook (error
/// messages carry URLs), so the report holds no identifiers.
#[derive(Debug, Default)]
pub(crate) struct Redactor {
    pairs: Vec<(String, &'static str)>,
}

impl Redactor {
    pub(crate) fn add(&mut self, id: &str, placeholder: &'static str) {
        // Service ids are GUIDs; a short id (only seen in tests) would match ordinary words.
        if id.len() >= 8 {
            self.pairs.push((id.to_owned(), placeholder));
        }
    }

    pub(crate) fn text(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (id, placeholder) in &self.pairs {
            if out.contains(id.as_str()) {
                out = out.replace(id.as_str(), placeholder);
            }
        }
        out
    }

    fn value(&self, value: &mut serde_json::Value) {
        match value {
            serde_json::Value::String(s) => *s = self.text(s),
            serde_json::Value::Array(items) => items.iter_mut().for_each(|v| self.value(v)),
            serde_json::Value::Object(map) => map.values_mut().for_each(|v| self.value(v)),
            _ => {}
        }
    }
}

/// The `.hyper` assets of the workbook, sorted by name.
fn hyper_assets(raw: &rfm_tableau::RawWorkbook) -> Result<Vec<String>, StageError> {
    let is = |asset: &rfm_tableau::Asset, ext: &str| {
        asset
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    };
    let hyper: Vec<String> = raw
        .assets
        .iter()
        .filter(|a| is(a, "hyper"))
        .map(|a| a.name.clone())
        .collect();
    if !hyper.is_empty() {
        return Ok(hyper);
    }
    let tde = raw.assets.iter().filter(|a| is(a, "tde")).count();
    let detail = if !raw.source.packaged {
        "it is not a packaged workbook (.twbx), so its data lives in the connected sources"
            .to_owned()
    } else if tde > 0 {
        format!(
            "it packages {tde} legacy .tde extract(s), which the Hyper API cannot read; \
             re-save the workbook with Tableau 10.5 or later"
        )
    } else {
        format!(
            "it packages {} other file(s) and no extract, so its data lives in the connected \
             sources or in packaged files that are not staged yet",
            raw.assets.len()
        )
    };
    Err(StageError::NoExtract {
        file_name: raw.source.file_name.clone(),
        detail,
    })
}

fn size_of(raw: &rfm_tableau::RawWorkbook, name: &str) -> u64 {
    raw.assets
        .iter()
        .find(|a| a.name == name)
        .map_or(0, |a| a.size)
}

fn upload_asset(
    onelake: &OneLakeClient,
    lakehouse_id: &str,
    workbook: &Path,
    asset: &str,
    path: &str,
) -> Result<u64, StageError> {
    let workbook_error = |source| StageError::Workbook {
        path: workbook.to_path_buf(),
        source,
    };
    let file = File::open(workbook).map_err(|source| {
        workbook_error(rfm_tableau::Error::Open {
            path: workbook.to_path_buf(),
            source,
        })
    })?;
    let uploaded = rfm_tableau::with_asset_reader(
        BufReader::new(file),
        asset,
        &rfm_tableau::Limits::default(),
        |reader, _| onelake.upload(lakehouse_id, path, reader),
    )
    .map_err(workbook_error)?;
    uploaded.map_err(|source| StageError::Fabric {
        step: format!("upload {asset}"),
        source,
    })
}

/// The staging id derived from a workbook path: the slug of the file stem, starting with a
/// letter and at most [`MAX_STAGING_ID`] characters.
#[must_use]
pub fn default_staging_id(workbook: &Path) -> String {
    let stem = workbook
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut id = slug(&stem);
    if !id.starts_with(|c: char| c.is_ascii_lowercase()) {
        id = format!("w_{id}");
    }
    id.truncate(MAX_STAGING_ID);
    id.trim_end_matches('_').to_owned()
}

/// Checks a staging id: lowercase ASCII letters, digits and single underscores, starting with a
/// letter, at most [`MAX_STAGING_ID`] characters. Table names start with it.
///
/// # Errors
///
/// [`StageError::InvalidOption`] when it does not have that shape.
pub fn validate_staging_id(id: &str) -> Result<String, StageError> {
    let valid = id.len() <= MAX_STAGING_ID
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && slug(id) == id;
    if valid {
        Ok(id.to_owned())
    } else {
        Err(StageError::InvalidOption(format!(
            "staging id `{id}` must be lowercase letters, digits and single underscores, start \
             with a letter and have at most {MAX_STAGING_ID} characters"
        )))
    }
}

/// A unique short name per extract, from the asset's file stem.
fn extract_slugs(assets: &[String]) -> Vec<String> {
    let mut used = std::collections::BTreeSet::new();
    assets
        .iter()
        .map(|asset| {
            let file = asset.rsplit('/').next().unwrap_or(asset);
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            let mut base = slug(stem);
            if base.is_empty() {
                base = "extract".to_owned();
            }
            let mut candidate = base.clone();
            let mut n = 2;
            while !used.insert(candidate.clone()) {
                candidate = format!("{base}_{n}");
                n += 1;
            }
            candidate
        })
        .collect()
}

fn read_result(
    onelake: &OneLakeClient,
    lakehouse_id: &str,
    plan: &StagingPlan,
    redactor: &Redactor,
    problems: &mut Vec<String>,
) -> Option<StagingResult> {
    let bytes = match onelake.read(lakehouse_id, &plan.result_path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            problems.push(format!("the notebook wrote no {}", plan.result_path));
            return None;
        }
        Err(error) => {
            problems.push(format!("cannot read {}: {error}", plan.result_path));
            return None;
        }
    };
    let result: StagingResult =
        match serde_json::from_slice::<serde_json::Value>(&bytes).and_then(|mut value| {
            redactor.value(&mut value);
            serde_json::from_value(value)
        }) {
            Ok(result) => result,
            Err(error) => {
                problems.push(format!(
                    "{} is not a result document: {error}",
                    plan.result_path
                ));
                return None;
            }
        };
    if result.run_id.as_deref() != Some(plan.run_id.as_str()) {
        problems.push(format!(
            "{} was left by an earlier run; this run wrote none",
            plan.result_path
        ));
        return None;
    }
    Some(result)
}

/// The tables of `names` whose Delta log OneLake holds: `Tables/<name>/_delta_log` with at
/// least one commit file, a name being a path under `Tables/` (`<table>`, or `<schema>/<table>`
/// in a lakehouse with schemas). That is the table a Direct Lake model reads, by its path, and
/// what shows that a program's write is there; the Lakehouse tables API is a catalog that
/// follows OneLake by seconds and at times by minutes, so it is never the witness of a write.
///
/// # Errors
///
/// Any [`Error`] of OneLake other than not found.
pub fn logged_tables(
    onelake: &OneLakeClient,
    lakehouse_id: &str,
    names: &[&str],
) -> Result<Vec<String>, Error> {
    let mut logged = Vec::new();
    for name in names {
        let entries = onelake.list(lakehouse_id, &format!("Tables/{name}/_delta_log"), false)?;
        let committed = entries.is_some_and(|entries| {
            entries
                .iter()
                .any(|e| !e.is_directory && e.name.ends_with(".json"))
        });
        if committed {
            logged.push((*name).to_owned());
        }
    }
    Ok(logged)
}

pub(crate) fn job_report(instance: &JobInstance, failure: Option<String>) -> JobReport {
    JobReport {
        status: instance.status.clone(),
        failure,
        start_time_utc: instance.start_time_utc.clone(),
        end_time_utc: instance.end_time_utc.clone(),
        capacity: None,
        in_session: false,
    }
}

fn derive_service_timings(
    timings: &mut BTreeMap<String, f64>,
    submitted_utc: Option<i64>,
    job: &JobReport,
    result: Option<&StagingResult>,
) {
    let parse = |t: Option<&String>| t.and_then(|t| parse_utc_micros(t));
    let job_start = parse(job.start_time_utc.as_ref());
    let job_end = parse(job.end_time_utc.as_ref());
    let program_start = parse(result.and_then(|r| r.started_utc.as_ref()));
    let program_end = parse(result.and_then(|r| r.finished_utc.as_ref()));
    let mut span = |name: &str, from: Option<i64>, to: Option<i64>| {
        if let (Some(from), Some(to)) = (from, to) {
            #[allow(clippy::cast_precision_loss, reason = "micros to seconds for display")]
            let secs = (to - from) as f64 / 1e6;
            timings.insert(name.to_owned(), (secs * 1000.0).round() / 1000.0);
        }
    };
    span("queue", submitted_utc, job_start);
    span("sessionStart", job_start, program_start);
    span("program", program_start, program_end);
    span("jobEnd", program_end, job_end);
}

pub(crate) fn seconds(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1000.0).round() / 1000.0
}

fn utc_micros(time: SystemTime) -> Option<i64> {
    let since = time.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_micros()).ok()
}

pub(crate) fn run_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:x}-{:x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rfm_testkit::TwbxBuilder;

    use super::*;
    use crate::http::HttpClient;
    use crate::testing::{FakeClock, FakeServer, FakeWorkspace, Recorded, Reply, StaticTokens};

    #[test]
    fn identifiers_are_redacted_from_service_and_notebook_text() {
        let ws = "0f0e0d0c-1111-2222-3333-444455556666";
        let mut redactor = Redactor::default();
        redactor.add(ws, "<workspace-id>");
        redactor.add("w", "<never>");
        let mut value = serde_json::json!({"error": {"message": format!("abfss://{ws}@onelake/x")}, "n": [ws, 1]});
        redactor.value(&mut value);
        assert_eq!(
            value["error"]["message"],
            "abfss://<workspace-id>@onelake/x"
        );
        assert_eq!(value["n"][0], "<workspace-id>");
        assert_eq!(redactor.text("the workspace"), "the workspace");
    }

    #[test]
    fn staging_ids_are_derived_and_validated() {
        assert_eq!(
            default_staging_id(Path::new("a/Sample - Superstore.twbx")),
            "sample_superstore"
        );
        assert_eq!(
            default_staging_id(Path::new("2024 sales.twbx")),
            "w_2024_sales"
        );
        assert_eq!(
            default_staging_id(Path::new(&"x".repeat(60))).len(),
            MAX_STAGING_ID
        );
        assert!(validate_staging_id("lod_2").is_ok());
        for bad in ["Lod", "2lod", "lod__x", "lod-x", "", &"a".repeat(41)] {
            assert!(validate_staging_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn item_prefixes_are_scoped() {
        assert_eq!(
            scope_prefix("rfm_slice_lakehouse").as_deref(),
            Some("rfm_slice_")
        );
        assert_eq!(
            scope_prefix("rfm_spike_lakehouse").as_deref(),
            Some("rfm_spike_")
        );
        for bad in [
            "rfm_slice_",
            "rfm__x",
            "rfm_Slice_x",
            "slice_lakehouse",
            "rfm_slice",
        ] {
            assert_eq!(scope_prefix(bad), None, "{bad}");
        }
        assert!(check_item_prefix("rfm_slice_").is_ok());
        for bad in ["rfm_", "rfm_slice", "rfm_a_b_", "x_slice_", ""] {
            assert!(check_item_prefix(bad).is_err(), "{bad}");
        }
        let options = StageOptions::for_lakehouse("w", "rfm_slice_lakehouse").unwrap();
        assert_eq!(options.item_prefix, "rfm_slice_");
        assert!(StageOptions::for_lakehouse("w", "lakehouse").is_err());
        assert!(check_names("rfm_slice_", &["rfm_slice_lakehouse", "rfm_spike_x"]).is_err());
    }

    #[test]
    fn extract_slugs_are_unique() {
        let assets = [
            "Data/Extracts/Orders.hyper".to_owned(),
            "Data/Other/orders.hyper".to_owned(),
            "Data/---.hyper".to_owned(),
        ];
        assert_eq!(extract_slugs(&assets), ["orders", "orders_2", "extract"]);
    }

    #[test]
    fn stage_inputs_cover_the_extracts_and_the_options_only() {
        let dir = tempfile::tempdir().unwrap();
        let inputs = |name: &str, builder: TwbxBuilder, options: &StageOptions| {
            let path = dir.path().join(name);
            std::fs::write(&path, builder.build()).unwrap();
            let mut bytes = Vec::new();
            let assets = stage_inputs(&path, options, &mut |b| bytes.extend_from_slice(b)).unwrap();
            (assets, bytes)
        };
        let options = StageOptions::new("w");
        let book = || TwbxBuilder::minimal().file("Data/a.hyper", "extract one");
        let (assets, base) = inputs("a.twbx", book(), &options);
        assert_eq!(assets, ["Data/a.hyper"]);
        let (_, other_sheet) = inputs("b.twbx", book().file("Notes.txt", "x"), &options);
        assert_eq!(
            base, other_sheet,
            "files that are not extracts do not reach staging"
        );
        let changed = TwbxBuilder::minimal().file("Data/a.hyper", "extract two");
        assert_ne!(base, inputs("c.twbx", changed, &options).1);
        let mut keyed = options.clone();
        keyed.candidate_keys = vec![CandidateKey::parse("Extract.Extract:id").unwrap()];
        assert_ne!(base, inputs("d.twbx", book(), &keyed).1);
    }

    #[test]
    fn derive_documents_are_complete_only_with_every_row() {
        let doc = |rows: u64| -> DeriveResult {
            serde_json::from_value(serde_json::json!({
                "stagingId": "s", "modelId": "m", "runId": "r", "inputKey": "k",
                "status": "succeeded",
                "tables": [{"table": "T", "deltaTable": "s_t_model", "sourceTable": "s_t",
                            "sourceRows": 3, "rows": rows, "status": "succeeded"}]
            }))
            .unwrap()
        };
        assert!(doc(3).is_complete());
        assert!(!doc(2).is_complete());
        assert_eq!(derive_result_path("m"), "Files/rfm/models/m/derive.json");
        assert!(validate_model_id("m__x").is_err());
    }

    #[test]
    fn a_seed_not_read_back_with_its_rows_is_a_problem_by_name() {
        let planned = vec![SeedTable::new(
            "rfm_gazetteer".to_owned(),
            "Files/rfm/seeds/rfm_gazetteer-0.tsv".to_owned(),
            "level STRING".to_owned(),
            5,
        )];
        let read = |rows: Option<u64>| -> Vec<SeedRead> {
            serde_json::from_value(serde_json::json!([{
                "table": "rfm_gazetteer", "path": "Files/rfm/seeds/rfm_gazetteer-0.tsv",
                "expectedRows": 5, "rows": rows
            }]))
            .unwrap()
        };
        assert!(seed_problems(&planned, &read(Some(5))).is_empty());
        let short = seed_problems(&planned, &read(Some(0)));
        assert_eq!(
            short,
            ["the seed table rfm_gazetteer has 0 rows; its file \
              Files/rfm/seeds/rfm_gazetteer-0.tsv was written with 5"]
        );
        assert_eq!(seed_problems(&planned, &read(None)).len(), 1);
        // A document that does not list the seed (its program did not register it).
        let missing = seed_problems(&planned, &[]);
        assert!(
            missing[0].contains("rfm_gazetteer was not read back"),
            "{missing:?}"
        );
        let doc: DeriveResult = serde_json::from_value(serde_json::json!({
            "status": "succeeded",
            "tables": [{"table": "T", "deltaTable": "d", "sourceTable": "s", "rows": 1,
                        "status": "succeeded",
                        "geocoded": {"lat": {"members": 3, "resolved": 1, "ambiguous": 1,
                                             "unknown": 1},
                                     "lon": {"members": 3, "resolved": 1, "ambiguous": 1,
                                             "unknown": 1, "geonames": 0}}}]
        }))
        .unwrap();
        assert_eq!(
            doc.tables[0].geocoded["lat"],
            GeocodeCounts {
                members: 3,
                resolved: 1,
                ambiguous: 1,
                unknown: 1,
                geonames: None
            },
            "a record from before the GeoNames count leaves it unknown, not 0"
        );
        assert_eq!(doc.tables[0].geocoded["lon"].geonames, Some(0));
    }

    #[test]
    fn a_workbook_without_an_extract_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live.twbx");
        std::fs::write(
            &path,
            TwbxBuilder::minimal().file("Data/a.tde", "x").build(),
        )
        .unwrap();
        let raw = rfm_tableau::open(&path).unwrap();
        let error = hyper_assets(&raw).unwrap_err();
        assert!(error.to_string().contains("legacy .tde"), "{error}");
        let path = dir.path().join("plain.twbx");
        std::fs::write(&path, TwbxBuilder::minimal().build()).unwrap();
        let error = hyper_assets(&rfm_tableau::open(&path).unwrap()).unwrap_err();
        assert!(matches!(error, StageError::NoExtract { .. }));
    }

    fn result_doc(run_id: &str) -> String {
        serde_json::json!({
            "schemaVersion": 1,
            "stagingId": "book",
            "runId": run_id,
            "status": "succeeded",
            "startedUtc": "2024-01-01T00:00:40Z",
            "finishedUtc": "2024-01-01T00:00:50Z",
            "timings": {"total": 10.0},
            "extracts": [
                {"asset": "Data/A.hyper", "path": "p", "tables": ["Extract.Extract"]},
                {"asset": "Data/B.hyper", "path": "p", "tables": ["Extract.Extract"]}
            ],
            "tables": [table("Data/A.hyper", "book_a_extract"), table("Data/B.hyper", "book_b_extract")]
        })
        .to_string()
    }

    fn table(extract: &str, delta: &str) -> serde_json::Value {
        let stats = serde_json::json!({
            "rowCount": 2, "rowChecksum": "0000000000000001",
            "columns": [{"name": "x", "nullCount": 0, "distinctCount": 2, "checksum": "02"}]
        });
        serde_json::json!({
            "extract": extract, "schema": "Extract", "table": "Extract", "status": "succeeded",
            "deltaTable": delta,
            "columns": [{"name": "X", "hyperType": "BIG_INT", "mapping": "exact", "deltaName": "x", "deltaType": "bigint"}],
            "extractStats": stats, "deltaStats": stats
        })
    }

    /// Stages a workbook of two extracts against a fake service whose result document is of
    /// another run, so that the outcome is incomplete: a failed job for the notebook's fate.
    fn stage_with_a_stale_result(
        keep_failed_notebook: bool,
    ) -> (StageReport, Vec<Recorded>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Book.twbx");
        let workbook = TwbxBuilder::minimal()
            .file("Data/B.hyper", vec![2_u8; 5])
            .file("Data/A.hyper", vec![1_u8; 3])
            .build();
        std::fs::write(&path, workbook).unwrap();

        // The last read returns a result document of another run: it must be rejected.
        let lakehouse =
            r#"{"value":[{"id":"lh","displayName":"rfm_spike_lakehouse","type":"Lakehouse"}]}"#;
        let notebook =
            r#"{"value":[{"id":"nb","displayName":"rfm_spike_stage_book","type":"Notebook"}]}"#;
        let mut replies = vec![Reply::status(200).json(lakehouse)];
        for _ in 0..2 {
            replies.extend([Reply::status(201), Reply::status(202), Reply::status(200)]);
        }
        replies.extend([
            Reply::status(200).json(notebook),
            Reply::status(200),
            Reply::status(202).header("Location", "{base}/v1/workspaces/w/items/nb/jobs/instances/j"),
            Reply::status(200).json(
                r#"{"id":"j","status":"Completed","startTimeUtc":"2024-01-01T00:00:10Z","endTimeUtc":"2024-01-01T00:01:00Z"}"#,
            ),
            Reply::status(200).bytes(result_doc("stale").as_bytes()),
            Reply::status(200).json(r#"{"data":[{"name":"book_a_extract"},{"name":"book_b_extract"},{"name":"other"}]}"#),
            Reply::status(200),
        ]);
        let server = FakeServer::start(replies);
        let clock = Arc::new(FakeClock::new());
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(clock);
        let fabric = FabricClient::with_base_url(http.clone(), server.base());
        let onelake = OneLakeClient::with_base_url(http, server.base(), "w");
        let mut lines = Vec::new();
        let mut options = StageOptions::new("w");
        options.keep_failed_notebook = keep_failed_notebook;
        let report = stage(&fabric, &onelake, &path, &options, &mut |l| {
            lines.push(l.to_owned());
        })
        .unwrap();
        (report, server.requests(), lines)
    }

    #[test]
    fn stages_every_extract_and_checks_the_result_of_this_run() {
        let (report, requests, lines) = stage_with_a_stale_result(false);

        // The stale result document is rejected, so the outcome is incomplete.
        assert_eq!(report.outcome, Outcome::Incomplete);
        assert!(report.verdict.is_none());
        assert!(
            report.problems[0].contains("earlier run"),
            "{:?}",
            report.problems
        );
        assert_eq!(report.staging_id, "book");
        assert_eq!(report.notebook, "rfm_spike_stage_book");
        assert!(!report.lakehouse_created && !report.notebook_created);
        assert_eq!(report.job.status, "Completed");
        assert_eq!(
            report.lakehouse_tables,
            ["book_a_extract", "book_b_extract"]
        );
        let uploads: Vec<_> = report
            .extracts
            .iter()
            .map(|u| (u.asset.as_str(), u.bytes))
            .collect();
        assert_eq!(uploads, [("Data/A.hyper", 3), ("Data/B.hyper", 5)]);
        assert!(report.timings.contains_key("upload") && report.timings.contains_key("total"));
        assert!(!lines.is_empty());
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains("\"lh\"") && !json.contains("\"nb\""),
            "{json}"
        );

        let targets: Vec<&str> = requests.iter().map(|r| r.target.as_str()).collect();
        assert_eq!(
            targets[1],
            "/w/lh/Files/rfm/staging/book/extracts/a.hyper?resource=file"
        );
        assert_eq!(
            targets[2],
            "/w/lh/Files/rfm/staging/book/extracts/a.hyper?action=append&position=0"
        );
        assert_eq!(
            targets[3],
            "/w/lh/Files/rfm/staging/book/extracts/a.hyper?action=flush&position=3"
        );
        assert_eq!(
            targets[4],
            "/w/lh/Files/rfm/staging/book/extracts/b.hyper?resource=file"
        );
        assert_eq!(targets[8], "/v1/workspaces/w/items/nb/updateDefinition");
        assert_eq!(
            targets[9],
            "/v1/workspaces/w/items/nb/jobs/instances?jobType=RunNotebook"
        );
        assert_eq!(targets[11], "/w/lh/Files/rfm/staging/book/g0.json");

        // The definition carries the plan with both extracts and this run's id.
        let part = &requests[8].body_json()["definition"]["parts"][0]["payload"];
        let ipynb = crate::encoding::base64_decode(part.as_str().unwrap()).unwrap();
        let text = String::from_utf8(ipynb).unwrap();
        assert!(text.contains("b64decode"));

        // The job ended, so its notebook is deleted, last, and its source is kept locally
        // without the service's ids.
        let last = requests.last().unwrap();
        assert_eq!(
            (last.method.as_str(), last.target.as_str()),
            ("DELETE", "/v1/workspaces/w/items/nb?hardDelete=true")
        );
        assert!(report.notebook_deleted && report.notebook_left.is_none());
        let source = report.notebook_source.as_deref().unwrap();
        let config = source
            .split("b64decode(\\\"")
            .nth(1)
            .unwrap()
            .split('\\')
            .next()
            .unwrap();
        let config = String::from_utf8(crate::encoding::base64_decode(config).unwrap()).unwrap();
        assert!(
            config.contains("<lakehouse-id>") && !config.contains("\"lh\""),
            "{config}"
        );
    }

    /// The replies of a job on an existing notebook in the existing lakehouse: find the
    /// lakehouse, find and update the notebook, run it to its end, read `result` (none: not
    /// found), and the delete.
    fn job_replies(notebook: &str, result: Option<&str>) -> Vec<Reply> {
        let lakehouse =
            r#"{"value":[{"id":"lh","displayName":"rfm_spike_lakehouse","type":"Lakehouse"}]}"#;
        let listed =
            format!(r#"{{"value":[{{"id":"nb","displayName":"{notebook}","type":"Notebook"}}]}}"#);
        vec![
            Reply::status(200).json(lakehouse),
            Reply::status(200).json(&listed),
            Reply::status(200),
            Reply::status(202).header(
                "Location",
                "{base}/v1/workspaces/w/items/nb/jobs/instances/j",
            ),
            Reply::status(200).json(r#"{"id":"j","status":"Completed"}"#),
            result.map_or_else(
                || Reply::status(404),
                |r| Reply::status(200).bytes(r.as_bytes()),
            ),
            Reply::status(200),
        ]
    }

    fn clients(server: &FakeServer) -> (FabricClient, OneLakeClient) {
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));
        (
            FabricClient::with_base_url(http.clone(), server.base()),
            OneLakeClient::with_base_url(http, server.base(), "w"),
        )
    }

    fn deleted_last(requests: &[Recorded]) -> bool {
        requests.last().is_some_and(|r| {
            r.method == "DELETE" && r.target == "/v1/workspaces/w/items/nb?hardDelete=true"
        })
    }

    #[test]
    fn a_program_in_the_spark_session_creates_no_notebook() {
        let lakehouse =
            r#"{"value":[{"id":"lh","displayName":"rfm_spike_lakehouse","type":"Lakehouse"}]}"#;
        let server = FakeServer::start(vec![
            Reply::status(202).json(r#"{"id":"s"}"#),
            Reply::status(200).json(r#"{"id":"s","state":"idle"}"#),
            Reply::status(200).json(lakehouse),
            Reply::status(201).json(r#"{"id":0,"state":"available","output":{"status":"ok"}}"#),
            Reply::status(404),
            Reply::status(200),
        ]);
        let (fabric, onelake) = clients(&server);
        let session = SparkSession::open(
            &fabric,
            "w",
            "lh",
            "rfm_spike_session_book",
            crate::livy::SessionPolicy::default(),
            &mut |_| {},
        )
        .unwrap();
        let spec = DeriveTableSpec::new(
            "T".to_owned(),
            "book_a_extract".to_owned(),
            "book_m_t".to_owned(),
            "SELECT 1".to_owned(),
        );
        let mut options =
            DeriveOptions::new("w", "rfm_spike_lakehouse", "book", vec![spec]).unwrap();
        options.spark_session = Some(Arc::new(session));
        let report = derive(&fabric, &onelake, &options, &mut |_| {}).unwrap();
        assert_eq!(report.job.status, "Completed");
        assert!(report.job.in_session);
        assert!(!report.notebook_created && !report.notebook_deleted);
        assert!(report.notebook_left.is_none() && report.notebook_source.is_some());
        // The notebook wrote no document: the step fails as it would after a notebook job.
        assert!(!report.passed);
        drop(options);
        let requests = server.requests();
        assert!(
            requests
                .iter()
                .all(|r| r.method == "GET" || !r.target.contains("/items"))
        );
        assert!(requests[3].target.ends_with("/sessions/s/statements"));
        assert_eq!(requests.last().unwrap().method, "DELETE");
    }

    #[test]
    fn the_derive_and_statistics_jobs_leave_no_notebook_behind() {
        // Derive: the result document is another run's, so the job counts as failed; its
        // notebook is deleted all the same.
        let server = FakeServer::start(job_replies(
            "rfm_spike_derive_book",
            Some(r#"{"runId":"other","status":"succeeded","tables":[]}"#),
        ));
        let (fabric, onelake) = clients(&server);
        let spec = DeriveTableSpec::new(
            "T".to_owned(),
            "book_a_extract".to_owned(),
            "book_m_t".to_owned(),
            "SELECT 1".to_owned(),
        );
        let options = DeriveOptions::new("w", "rfm_spike_lakehouse", "book", vec![spec]).unwrap();
        let report = derive(&fabric, &onelake, &options, &mut |_| {}).unwrap();
        assert!(!report.passed);
        assert!(report.notebook_deleted && report.notebook_left.is_none());
        assert!(report.notebook_source.is_some());
        assert!(deleted_last(&server.requests()));

        // Statistics: the notebook wrote no document.
        let server = FakeServer::start(job_replies("rfm_spike_stats_book", None));
        let (fabric, onelake) = clients(&server);
        let staging: StagingResult = serde_json::from_str(&result_doc("r")).unwrap();
        let options =
            crate::statistics::StatisticsOptions::new("w", "rfm_spike_lakehouse", "p").unwrap();
        let report =
            crate::statistics::compute(&fabric, &onelake, &staging, &options, &mut |_| {}).unwrap();
        assert!(!report.passed);
        assert!(report.notebook_deleted && report.notebook_left.is_none());
        assert!(deleted_last(&server.requests()));
    }

    /// The run id of the statistics plan in a request that sends the notebook's definition.
    fn statistics_run_id(request: &Recorded) -> Option<String> {
        let body = request.body_json();
        let payload = body["definition"]["parts"][0]["payload"].as_str()?;
        let ipynb: serde_json::Value =
            serde_json::from_slice(&crate::encoding::base64_decode(payload)?).ok()?;
        let config: String = ipynb["cells"][0]["source"]
            .as_array()?
            .iter()
            .filter_map(|line| line.as_str())
            .collect();
        let encoded = config.split("b64decode(\"").nth(1)?.split('"').next()?;
        let plan: serde_json::Value =
            serde_json::from_slice(&crate::encoding::base64_decode(encoded)?).ok()?;
        plan["runId"].as_str().map(str::to_owned)
    }

    /// A statistics run of program `p` whose document, read back, lists this run (succeeded)
    /// and a run of program `0123456789abcdef`, after this run's when `other_last`.
    fn statistics_beside(other_last: bool) -> crate::statistics::StatisticsReport {
        let mut replies = job_replies("rfm_spike_stats_book", None).into_iter();
        let mut run_id = None;
        let server = FakeServer::handle(move |request| {
            run_id = run_id.take().or_else(|| statistics_run_id(request));
            let reply = replies.next().unwrap_or_else(|| Reply::status(599));
            if !request.target.ends_with("/stats.json") {
                return reply;
            }
            let this = serde_json::json!(
                {"runId": run_id.as_deref(), "program": "p", "status": "succeeded"}
            );
            let other = serde_json::json!(
                {"runId": "other", "program": "0123456789abcdef", "status": "succeeded"}
            );
            let runs = if other_last {
                [this, other]
            } else {
                [other, this]
            };
            let document = serde_json::json!({
                "schemaVersion": 1, "stagingId": "book", "stagingRunId": "r",
                "runs": runs, "tables": []
            });
            Reply::status(200).json(&document.to_string())
        });
        let (fabric, onelake) = clients(&server);
        let staging: StagingResult = serde_json::from_str(&result_doc("r")).unwrap();
        let options =
            crate::statistics::StatisticsOptions::new("w", "rfm_spike_lakehouse", "p").unwrap();
        crate::statistics::compute(&fabric, &onelake, &staging, &options, &mut |_| {}).unwrap()
    }

    #[test]
    fn a_statistics_run_another_program_wrote_over_before_its_read_back_fails_naming_it() {
        let report = statistics_beside(true);
        assert!(
            !report.passed,
            "a document another program wrote last is taken as this run's: {:?}",
            report.problems
        );
        assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
        assert!(
            report.problems[0].starts_with(
                "statistics program 0123456789ab wrote Files/rfm/staging/book/stats.json after \
                 this run"
            ),
            "{}",
            report.problems[0]
        );
        // The other program's run before this one: this run wrote last, and it passes.
        let report = statistics_beside(false);
        assert!(report.passed, "{:?}", report.problems);
    }

    #[test]
    fn a_jobs_notebook_is_deleted_for_good_since_a_deleted_one_keeps_its_slot() {
        // Room for the lakehouse, its SQL endpoint and one notebook. A plain delete would leave
        // each notebook recoverable, still counted, and the second job's create would fail.
        let state = Arc::new(std::sync::Mutex::new(FakeWorkspace::new(3)));
        state.lock().unwrap().live = [("lh", "Lakehouse"), ("sql", "SQLEndpoint")]
            .map(|(id, t)| {
                (
                    id.to_owned(),
                    t.to_owned(),
                    "rfm_spike_lakehouse".to_owned(),
                )
            })
            .to_vec();
        let server = FakeWorkspace::serve(&state);
        let (fabric, _) = clients(&server);
        let definition = crate::fabric::ItemDefinition::new(
            Some("ipynb".to_owned()),
            vec![crate::fabric::DefinitionPart::inline(
                notebook::NOTEBOOK_PART,
                b"{}",
            )],
        );
        for job in 0..5 {
            let item = fabric
                .create_item(
                    "w",
                    "Notebook",
                    &format!("rfm_spike_stage_b{job}"),
                    None,
                    Some(&definition),
                )
                .unwrap_or_else(|e| panic!("job {job}: {e}"));
            let retired = retire_notebook(&fabric, "w", &item.id, false, false, &mut |_| {});
            assert_eq!(retired.unwrap(), (true, None));
        }
        let state = state.lock().unwrap();
        assert!(state.recoverable.is_empty(), "{:?}", state.recoverable);
        assert_eq!(state.live.len(), 2);
    }

    #[test]
    fn a_job_whose_notebook_cannot_be_deleted_for_good_fails_and_deletes_nothing_softly() {
        let mut replies = job_replies("rfm_spike_derive_book", None);
        *replies.last_mut().unwrap() = Reply::status(403).json(
            r#"{"errorCode":"InsufficientWorkspaceRole","message":"The caller does not have sufficient permissions"}"#,
        );
        let server = FakeServer::start(replies);
        let (fabric, onelake) = clients(&server);
        let spec = DeriveTableSpec::new(
            "T".to_owned(),
            "book_a_extract".to_owned(),
            "book_m_t".to_owned(),
            "SELECT 1".to_owned(),
        );
        let options = DeriveOptions::new("w", "rfm_spike_lakehouse", "book", vec![spec]).unwrap();
        let error = derive(&fabric, &onelake, &options, &mut |_| {}).unwrap_err();
        assert!(error.to_string().contains("role Admin"), "{error}");
        let deletes: Vec<String> = server
            .requests()
            .into_iter()
            .filter(|r| r.method == "DELETE")
            .map(|r| r.target)
            .collect();
        assert_eq!(deletes, ["/v1/workspaces/w/items/nb?hardDelete=true"]);
    }

    #[test]
    fn a_failed_jobs_notebook_is_kept_only_when_asked() {
        let (report, requests, _) = stage_with_a_stale_result(true);
        assert_eq!(report.outcome, Outcome::Incomplete);
        assert!(!report.notebook_deleted);
        assert!(
            report
                .notebook_left
                .unwrap()
                .contains("failed notebooks are kept")
        );
        assert!(requests.iter().all(|r| r.method != "DELETE"));
    }

    #[test]
    fn a_result_of_this_run_is_evaluated() {
        let plan_run = "r";
        let doc: StagingResult = serde_json::from_str(&result_doc(plan_run)).unwrap();
        let listed = vec!["book_a_extract".to_owned(), "book_b_extract".to_owned()];
        let verdict = g0::evaluate(
            &doc,
            &["Data/A.hyper".to_owned(), "Data/B.hyper".to_owned()],
            Some(g0::Presence::logged(&listed).with_listing(Some(&listed))),
        );
        assert_eq!(verdict.outcome, Outcome::Pass, "{verdict:?}");
        let mut timings = BTreeMap::new();
        let job = JobReport {
            status: "Completed".to_owned(),
            failure: None,
            start_time_utc: Some("2024-01-01T00:00:10Z".to_owned()),
            end_time_utc: Some("2024-01-01T00:01:00Z".to_owned()),
            capacity: None,
            in_session: false,
        };
        derive_service_timings(&mut timings, Some(1_704_067_205_000_000), &job, Some(&doc));
        assert_eq!(timings["queue"], 5.0);
        assert_eq!(timings["sessionStart"], 30.0);
        assert_eq!(timings["program"], 10.0);
        assert_eq!(timings["jobEnd"], 10.0);
    }

    #[test]
    fn a_table_whose_delta_log_is_there_passes_while_a_paged_listing_lacks_it() {
        // The tables API lists in pages of 100 and the client follows every page; the newest
        // table may be on none of them for a while after its commit.
        let page = |names: &[&str], next: Option<&str>| {
            let data: Vec<_> = names
                .iter()
                .map(|n| serde_json::json!({"type": "Managed", "name": n, "format": "delta"}))
                .collect();
            let mut body = serde_json::json!({ "data": data });
            if let Some(token) = next {
                body["continuationToken"] = token.into();
                body["continuationUri"] = format!(
                    "{{base}}/v1/workspaces/w/lakehouses/lh/tables?continuationToken={token}"
                )
                .into();
            }
            Reply::status(200).json(&body.to_string())
        };
        let log = |entries: &str| Reply::status(200).json(&format!(r#"{{"paths":[{entries}]}}"#));
        let server = FakeServer::start(vec![
            // The Delta logs: A has a commit, B has one, C has none (the folder is not there).
            log(
                r#"{"name":"lh/Tables/book_a_extract/_delta_log/00000000000000000000.json","contentLength":"900","isDirectory":"false"}"#,
            ),
            log(
                r#"{"name":"lh/Tables/book_b_extract/_delta_log/_commits","isDirectory":"true"},
                   {"name":"lh/Tables/book_b_extract/_delta_log/00000000000000000000.json","contentLength":"800","isDirectory":"false"}"#,
            ),
            Reply::status(404).header("x-ms-error-code", "PathNotFound"),
            // The listing: two pages, neither naming book_b_extract.
            page(&["other_1", "book_a_extract"], Some("p2")),
            page(&["other_2"], None),
        ]);
        let (fabric, onelake) = clients(&server);
        let logged = logged_tables(
            &onelake,
            "lh",
            &["book_a_extract", "book_b_extract", "book_c_extract"],
        )
        .unwrap();
        assert_eq!(logged, ["book_a_extract", "book_b_extract"]);
        let listed: Vec<String> = fabric
            .list_lakehouse_tables("w", "lh")
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(listed, ["other_1", "book_a_extract", "other_2"]);
        let requests = server.requests();
        assert_eq!(
            requests[0].target,
            "/w?resource=filesystem&recursive=false&directory=lh%2FTables%2Fbook_a_extract%2F_delta_log"
        );
        assert_eq!(
            requests[4].target,
            "/v1/workspaces/w/lakehouses/lh/tables?continuationToken=p2"
        );

        let doc: StagingResult = serde_json::from_str(&result_doc("r")).unwrap();
        let expected = ["Data/A.hyper".to_owned(), "Data/B.hyper".to_owned()];
        let presence = g0::Presence::logged(&logged).with_listing(Some(&listed));
        let verdict = g0::evaluate(&doc, &expected, Some(presence));
        assert_eq!(verdict.outcome, Outcome::Pass, "{verdict:?}");
        assert_eq!(verdict.not_yet_listed, ["book_b_extract"]);

        // Taking the listing as the witness, as the client did before, refuses the same
        // evidence.
        let verdict = g0::evaluate(&doc, &expected, Some(g0::Presence::logged(&listed)));
        assert_eq!(verdict.outcome, Outcome::Incomplete);
    }
}
