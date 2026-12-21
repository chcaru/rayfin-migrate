//! What a run of the data path planned on, kept on this machine: the staged copy's staging result
//! and its statistics, as the run read them from the lakehouse ([`artifact::STAGED_COPY`]).
//!
//! A later plan on this machine (`run --fixture-only --statistics`) reads it to plan on the staged
//! copy's names, types and counts, with the rules that need statistics switched on, exactly as
//! the data path plans, without reaching Fabric. It refuses a copy this build would not plan on
//! ([`StagedCopy::tables_for`]): one of other extracts or another staging program, or statistics
//! of another staging run or not last written by a successful run of this build's statistics
//! program, counts of relationship keys included.
//!
//! [`artifact::STAGED_COPY`]: crate::artifact::STAGED_COPY

use std::path::{Path, PathBuf};

use rfm_fabric::g0::StagingResult;
use rfm_fabric::stage::{self, StageOptions};
use rfm_fabric::statistics::Statistics;
use rfm_plan::StagedTable;
use serde::{Deserialize, Serialize};

use crate::PipelineError;
use crate::freshness::{self, Hasher};
use crate::offline::{staged_tables, with_statistics};

/// The version of [`StagedCopy`].
pub const STAGED_COPY_VERSION: u32 = 1;

/// The file name of a [`StagedCopy`] in the data path's output directory.
pub const STAGED_COPY_FILE: &str = "staged-copy.json";

/// The staged copy a run planned on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StagedCopy {
    /// [`STAGED_COPY_VERSION`].
    pub schema_version: u32,
    /// The staging result of the copy (`Files/rfm/staging/<staging id>/g0.json`).
    pub staging: StagingResult,
    /// Its statistics document (`stats.json`), when the lakehouse held one for this staging run.
    #[serde(default)]
    pub statistics: Option<Statistics>,
}

impl StagedCopy {
    /// The copy of a staging result and its statistics.
    #[must_use]
    pub fn new(staging: StagingResult, statistics: Option<Statistics>) -> Self {
        Self {
            schema_version: STAGED_COPY_VERSION,
            staging,
            statistics,
        }
    }

    /// Reads a staged copy from `path`: the file itself, or the `staged-copy.json` of a run's
    /// data directory (`<path>/data/`) or of `<path>`.
    ///
    /// # Errors
    ///
    /// A sentence saying what is missing or unreadable.
    pub fn read(path: &Path) -> Result<(PathBuf, Self), String> {
        let candidates = [
            path.to_path_buf(),
            path.join("data").join(STAGED_COPY_FILE),
            path.join(STAGED_COPY_FILE),
        ];
        let file = candidates
            .into_iter()
            .find(|p| p.is_file())
            .ok_or_else(|| {
                format!(
                    "there is no {STAGED_COPY_FILE} at {} nor under its data directory (a run of \
                 the data path on Fabric writes one; runs before it was written left none)",
                    path.display()
                )
            })?;
        let text = std::fs::read_to_string(&file)
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        let copy: Self = serde_json::from_str(&text)
            .map_err(|e| format!("{} is not a staged copy: {e}", file.display()))?;
        if copy.schema_version != STAGED_COPY_VERSION {
            return Err(format!(
                "{} has version {}; this build reads version {STAGED_COPY_VERSION}",
                file.display(),
                copy.schema_version
            ));
        }
        Ok((file, copy))
    }

    /// The staged tables, with their statistics, that the data path of this build would plan
    /// `workbook` on, when this copy is one it would plan on.
    ///
    /// # Errors
    ///
    /// Why the copy is refused: its staging did not succeed; it is of other extracts or of
    /// another staging program than this build's (the staging key differs); it has no
    /// statistics, or they are of another staging run, or this build's statistics program did
    /// not make their last run or failed in it, or they hold counts of a relationship's keys
    /// that another program left.
    pub fn tables_for(&self, workbook: &Path) -> Result<Vec<StagedTable>, String> {
        let key = staging_key(workbook).map_err(|e| e.to_string())?;
        self.tables_with_key(&key)
    }

    fn tables_with_key(&self, key: &str) -> Result<Vec<StagedTable>, String> {
        let staging = &self.staging;
        if staging.status != "succeeded" {
            return Err(format!(
                "its staging run {} ended {}",
                staging.run_id.as_deref().unwrap_or("?"),
                staging.status
            ));
        }
        match staging.input_key.as_deref() {
            Some(recorded) if recorded == key => {}
            Some(recorded) => {
                return Err(format!(
                    "it is a copy of other extracts or of another staging program (its staging \
                     key is {}, this build's for this workbook is {}): run the data path on \
                     Fabric with this build to stage it again",
                    short(recorded),
                    short(key)
                ));
            }
            None => {
                return Err(
                    "its staging result records no staging key (an earlier version staged it)"
                        .to_owned(),
                );
            }
        }
        let statistics = self.statistics.as_ref().ok_or_else(|| {
            "the run left no statistics of this copy: run the data path on Fabric with this \
             build to compute them"
                .to_owned()
        })?;
        if !statistics.is_for(staging) {
            return Err(format!(
                "its statistics are of staging run {}, not of the copy's staging run {}",
                statistics.staging_run_id.as_deref().unwrap_or("?"),
                staging.run_id.as_deref().unwrap_or("?")
            ));
        }
        let program = freshness::statistics_key();
        if !statistics.ran(&program) {
            let this_builds = short(&program);
            let last = match statistics.runs.last() {
                None => format!(
                    "a statistics program that did not record itself, not by this build's \
                     ({this_builds})"
                ),
                Some(r) if r.program == program => {
                    format!(
                        "a {} run of this build's statistics program ({this_builds})",
                        r.status
                    )
                }
                Some(r) => {
                    let run = if r.status == "succeeded" {
                        String::new()
                    } else {
                        format!("a {} run of ", r.status)
                    };
                    format!(
                        "{run}statistics program {}, not by this build's ({this_builds})",
                        short(&r.program)
                    )
                }
            };
            return Err(format!(
                "its statistics were last written by {last}: a statistic this build's rules read \
                 may be missing or counted otherwise; run the data path on Fabric with this \
                 build to compute them"
            ));
        }
        if let Some(stale) = statistics
            .relationships
            .iter()
            .find(|r| r.program.as_deref() != Some(program.as_str()))
        {
            let counted_by = stale.program.as_deref().map_or_else(
                || "a statistics program that did not record itself".to_owned(),
                |p| format!("statistics program {}", short(p)),
            );
            return Err(format!(
                "its statistics hold the key counts of relationship {}, counted by {counted_by}, \
                 not by this build's ({}): run the data path on Fabric with this build to count \
                 them again",
                short(&stale.id),
                short(&program)
            ));
        }
        let mut tables = staged_tables(staging);
        with_statistics(&mut tables, statistics);
        Ok(tables)
    }
}

fn short(key: &str) -> String {
    key.chars().take(12).collect()
}

/// This build's statistics program, as its key: what must have made the last run on a staged
/// copy's statistics, and succeeded, for [`StagedCopy::tables_for`] to accept them.
#[must_use]
pub fn statistics_program() -> String {
    freshness::statistics_key()
}

/// The workbook's extracts that staging copies and the staging key of the copy this build makes
/// of them with `options`: a hash of the staging program, its options and every extract.
pub(crate) fn staging_inputs(
    workbook: &Path,
    options: &StageOptions,
) -> Result<(Vec<String>, String), PipelineError> {
    let mut hasher = Hasher::new();
    let assets = stage::stage_inputs(workbook, options, &mut |bytes| hasher.feed(bytes))?;
    Ok((assets, hasher.finish()))
}

/// The staging key of the copy this build stages of `workbook`: what a staged copy's staging
/// result records as its `inputKey` when it is current. The data path stages with the default
/// options, which this key is computed with.
///
/// # Errors
///
/// When the workbook or its extracts cannot be read.
pub fn staging_key(workbook: &Path) -> Result<String, PipelineError> {
    staging_inputs(workbook, &StageOptions::new(String::new())).map(|(_, key)| key)
}

#[cfg(test)]
mod tests {
    use rfm_fabric::statistics::Statistics;
    use serde_json::json;

    use super::StagedCopy;
    use crate::freshness;

    fn copy(statistics_program: &str, statistics_run: &str) -> StagedCopy {
        let staging = serde_json::from_value(json!({
            "schemaVersion": 1,
            "stagingId": "s",
            "runId": "r1",
            "inputKey": "k1",
            "status": "succeeded",
            "tables": [{
                "extract": "Data/e.hyper",
                "schema": "Extract",
                "table": "Extract",
                "status": "succeeded",
                "deltaTable": "s_extract",
                "columns": [{
                    "name": "Name",
                    "hyperType": "TEXT",
                    "nullable": true,
                    "deltaName": "name",
                    "deltaType": "string",
                    "mapping": "exact"
                }],
                "deltaStats": {
                    "rowCount": 4,
                    "rowChecksum": "0",
                    "columns": [{"name": "name", "nullCount": 0, "distinctCount": 3,
                                 "checksum": "0"}]
                }
            }]
        }))
        .unwrap();
        let statistics: Statistics = serde_json::from_value(json!({
            "schemaVersion": 1,
            "stagingId": "s",
            "stagingRunId": statistics_run,
            "stagingInputKey": "k1",
            "runs": [{"runId": "x", "program": statistics_program, "status": "succeeded"}],
            "tables": [{
                "deltaTable": "s_extract",
                "rowCount": 4,
                "columns": [{"name": "name", "distinctCount": 3, "caseFoldedDistinctCount": 2,
                             "nonAsciiCount": 0, "trailingSpaceCount": 0}]
            }]
        }))
        .unwrap();
        StagedCopy::new(staging, Some(statistics))
    }

    #[test]
    fn a_current_copy_gives_the_staged_names_and_this_programs_counts() {
        let program = freshness::statistics_key();
        let tables = copy(&program, "r1").tables_with_key("k1").unwrap();
        let column = &tables[0].columns[0];
        assert_eq!(tables[0].delta_table, "s_extract");
        assert_eq!(tables[0].row_count, Some(4));
        assert_eq!(column.delta_name, "name");
        assert_eq!(column.distinct_count, Some(3));
        assert_eq!(column.case_folded_distinct_count, Some(2));
        assert_eq!(column.non_ascii_count, Some(0));
    }

    #[test]
    fn a_copy_this_build_would_not_plan_on_is_refused_with_the_reason() {
        let program = freshness::statistics_key();
        let other = copy(&program, "r1").tables_with_key("k2").unwrap_err();
        assert!(
            other.contains("other extracts or of another staging program"),
            "{other}"
        );
        let older = copy("0123456789abcdef", "r1")
            .tables_with_key("k1")
            .unwrap_err();
        assert!(
            older.contains("statistics program 0123456789ab, not by this build's"),
            "{older}"
        );
        let earlier = copy(&program, "r0").tables_with_key("k1").unwrap_err();
        assert!(earlier.contains("of staging run r0, not of the copy's staging run r1"));
        let mut none = copy(&program, "r1");
        none.statistics = None;
        assert!(
            none.tables_with_key("k1")
                .unwrap_err()
                .contains("no statistics")
        );
        let mut failed = copy(&program, "r1");
        failed.staging.status = "failed".to_owned();
        assert!(
            failed
                .tables_with_key("k1")
                .unwrap_err()
                .contains("ended failed")
        );
    }

    const OLDER: &str = "0123456789abcdef";

    /// A current copy on which an older statistics program ran before this build's, holding the
    /// key counts of relationship `r` as `counted_by` recorded them (`None`: no program).
    fn holding(counted_by: Option<&str>) -> StagedCopy {
        let program = freshness::statistics_key();
        let mut staged = copy(&program, "r1");
        let statistics = staged.statistics.as_mut().unwrap();
        let older = json!({"runId": "w", "program": OLDER, "status": "succeeded"});
        statistics
            .runs
            .insert(0, serde_json::from_value(older).unwrap());
        let ends = json!({"distinct": 3, "nullKeys": 0, "unmatched": 0});
        let mut entry = json!({"id": "r", "first": ends, "second": ends});
        if let Some(counted_by) = counted_by {
            entry["program"] = json!(counted_by);
        }
        statistics.relationships = serde_json::from_value(json!([entry])).unwrap();
        staged
    }

    #[test]
    fn key_counts_another_statistics_program_left_make_the_statistics_step_run() {
        let program = freshness::statistics_key();
        let needed = ["r".to_owned()];
        let decide = |staged: &StagedCopy| {
            freshness::statistics(
                false,
                staged.statistics.as_ref(),
                &staged.staging,
                &program,
                &needed,
            )
        };
        for counted_by in [Some(OLDER), None] {
            let decision = decide(&holding(counted_by));
            let freshness::Decision::Run(reason) = &decision else {
                panic!("the key counts of another program are taken as current: {decision:?}");
            };
            assert!(
                reason.contains("relationship r were counted by another statistics program"),
                "{reason}"
            );
        }
        let current = decide(&holding(Some(program.as_str())));
        assert!(
            matches!(current, freshness::Decision::Skip(_)),
            "{current:?}"
        );
    }

    #[test]
    fn a_copy_holding_key_counts_of_another_statistics_program_is_refused_by_name() {
        let program = freshness::statistics_key();
        let this_builds = format!("not by this build's ({})", super::short(&program));
        let refused = holding(Some(OLDER)).tables_with_key("k1").unwrap_err();
        assert!(
            refused.contains(
                "its statistics hold the key counts of relationship r, counted by statistics \
                 program 0123456789ab,"
            ),
            "{refused}"
        );
        assert!(refused.contains(&this_builds), "{refused}");
        let refused = holding(None).tables_with_key("k1").unwrap_err();
        assert!(
            refused.contains(
                "its statistics hold the key counts of relationship r, counted by a statistics \
                 program that did not record itself,"
            ),
            "{refused}"
        );
        assert!(refused.contains(&this_builds), "{refused}");
        assert!(
            holding(Some(program.as_str()))
                .tables_with_key("k1")
                .is_ok()
        );
    }

    /// A current copy whose statistics list the runs `runs` (program, status), oldest first.
    fn with_runs(runs: &[(&str, &str)]) -> StagedCopy {
        let program = freshness::statistics_key();
        let mut staged = copy(&program, "r1");
        let runs: Vec<_> = runs
            .iter()
            .map(|(program, status)| json!({"program": program, "status": status}))
            .collect();
        staged.statistics.as_mut().unwrap().runs = serde_json::from_value(json!(runs)).unwrap();
        staged
    }

    #[test]
    fn a_later_run_of_another_statistics_program_makes_the_statistics_step_run() {
        let program = freshness::statistics_key();
        let this = program.as_str();
        let decide = |staged: &StagedCopy| {
            freshness::statistics(
                false,
                staged.statistics.as_ref(),
                &staged.staging,
                &program,
                &[],
            )
        };
        for later in [(OLDER, "succeeded"), (OLDER, "failed")] {
            let decision = decide(&with_runs(&[(this, "succeeded"), later]));
            let freshness::Decision::Run(reason) = &decision else {
                panic!(
                    "statistics another program wrote to last are taken as current: {decision:?}"
                );
            };
            assert!(
                reason.contains(
                    "statistics program 0123456789ab ran on this staged copy after this version's"
                ),
                "{reason}"
            );
        }
        let current = decide(&with_runs(&[(OLDER, "succeeded"), (this, "succeeded")]));
        assert!(
            matches!(current, freshness::Decision::Skip(_)),
            "{current:?}"
        );
    }

    #[test]
    fn a_copy_another_statistics_program_wrote_to_last_is_refused_by_name() {
        let program = freshness::statistics_key();
        let this = program.as_str();
        let this_builds = format!("not by this build's ({})", super::short(&program));
        let refused = with_runs(&[(this, "succeeded"), (OLDER, "succeeded")])
            .tables_with_key("k1")
            .unwrap_err();
        assert!(
            refused
                .contains("its statistics were last written by statistics program 0123456789ab,"),
            "{refused}"
        );
        assert!(refused.contains(&this_builds), "{refused}");
        let refused = with_runs(&[(this, "succeeded"), (OLDER, "failed")])
            .tables_with_key("k1")
            .unwrap_err();
        assert!(
            refused.contains(
                "its statistics were last written by a failed run of statistics program \
                 0123456789ab,"
            ),
            "{refused}"
        );
        assert!(refused.contains(&this_builds), "{refused}");
        assert!(
            with_runs(&[(OLDER, "succeeded"), (this, "succeeded")])
                .tables_with_key("k1")
                .is_ok()
        );
    }
}
