//! What a run of the data path planned on, kept on this machine: the staged copy's staging result
//! and its statistics, as the run read them from the lakehouse ([`artifact::STAGED_COPY`]).
//!
//! A later plan on this machine (`run --fixture-only --statistics`) reads it to plan on the staged
//! copy's names, types and counts, with the rules that need statistics switched on, exactly as
//! the data path plans, without reaching Fabric. It refuses a copy this build would not plan on
//! ([`StagedCopy::tables_for`]): one of other extracts or another staging program, or statistics
//! of another staging run or not computed by this build's statistics program (or by an earlier
//! one that computes the same on a copy with no bound table, `freshness::SAME_ON_STAGED`).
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
    /// statistics, or they are of another staging run, or this build's statistics program has
    /// not run on it.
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
        if !freshness::computed_by(statistics, staging, &program) {
            let last = statistics
                .runs
                .iter()
                .rev()
                .find(|r| r.status == "succeeded")
                .map_or_else(|| "no program".to_owned(), |r| short(&r.program));
            return Err(format!(
                "its statistics were computed by statistics program {last}, not by this build's \
                 ({}): a statistic this build's rules read may be missing or counted otherwise; \
                 run the data path on Fabric with this build to compute them",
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

/// This build's statistics program, as its key: what a staged copy's statistics must have been
/// computed by for [`StagedCopy::tables_for`] to accept them.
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

    /// Undoes, in this build's `stats.py`, exactly the lines source binding added (`version` and
    /// `counted`, both read from a bound table only) and finds the earlier program's key: so the
    /// two programs compute the same statistics of a copy with no bound table.
    #[test]
    fn the_statistics_program_before_binding_differs_only_on_bound_tables() {
        use rfm_fabric::notebook::{STATS_INLINE_PY, STATS_PY};

        let undo = [
            (
                "    staging result's order. A bound table (a bind result's) is counted at the Delta version the\n    bind program read (\"version\") and only in the columns it counted (\"counted\"), those the\n    workbook reads.\"\"\"\n",
                "    staging result's order.\"\"\"\n",
            ),
            ("        counted = table.get(\"counted\")\n", ""),
            (
                "                if c.get(\"deltaType\") == kind and c.get(\"deltaName\")\n                and (counted is None or c[\"deltaName\"] in counted)]\n",
                "                if c.get(\"deltaType\") == kind and c.get(\"deltaName\")]\n",
            ),
            (
                "        entry = {\"deltaTable\": table[\"deltaTable\"], \"columns\": named(table, \"string\"),\n                 \"timestamps\": named(table, \"timestamp\")}\n        if table.get(\"version\") is not None:\n            entry[\"version\"] = table[\"version\"]\n        tables.append(entry)\n",
                "        tables.append({\"deltaTable\": table[\"deltaTable\"], \"columns\": named(table, \"string\"),\n                       \"timestamps\": named(table, \"timestamp\")})\n",
            ),
            (
                "    reader = spark.read.format(\"delta\")\n    if table.get(\"version\") is not None:\n        reader = reader.option(\"versionAsOf\", table[\"version\"])\n    df = reader.load(onelake(config, \"Tables/\" + table[\"deltaTable\"]))\n",
                "    df = spark.read.format(\"delta\").load(onelake(config, \"Tables/\" + table[\"deltaTable\"]))\n",
            ),
        ];
        let mut before = STATS_PY.to_owned();
        for (now, then) in undo {
            assert_eq!(before.matches(now).count(), 1, "{now}");
            before = before.replace(now, then);
        }
        assert_eq!(
            freshness::statistics_key_of(&[&before, STATS_INLINE_PY]),
            freshness::SAME_ON_STAGED[0]
        );
    }

    #[test]
    fn an_earlier_program_that_is_the_same_on_staged_tables_is_accepted_only_without_bound_ones() {
        let earlier = freshness::SAME_ON_STAGED[0];
        assert!(copy(earlier, "r1").tables_with_key("k1").is_ok());
        let mut bound = copy(earlier, "r1");
        bound.staging.tables[0].version = Some(3);
        assert!(
            bound
                .tables_with_key("k1")
                .unwrap_err()
                .contains("not by this build's")
        );
        let mut counted = copy(earlier, "r1");
        counted.staging.tables[0].counted = Some(vec!["name".to_owned()]);
        assert!(counted.tables_with_key("k1").is_err());
    }
}
