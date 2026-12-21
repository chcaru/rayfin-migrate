//! The staging result document the notebook writes, and the G0 parity verdict computed from it.
//!
//! The notebook computes statistics on both sides independently and never decides parity; the
//! verdict is computed here, so that the rule lives in one reviewed place.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The result document version this crate reads.
pub const RESULT_SCHEMA_VERSION: u32 = 1;

/// The lakehouse directory of a staging id's documents (`Files/rfm/staging/<id>`).
#[must_use]
pub fn staging_dir(staging_id: &str) -> String {
    format!("Files/rfm/staging/{staging_id}")
}

/// The lakehouse directory of a binding id's documents (`Files/rfm/bindings/<id>`): apart from
/// any staging id's, so that a bound copy and a staged copy never share a document.
#[must_use]
pub fn bindings_dir(binding_id: &str) -> String {
    format!("Files/rfm/bindings/{binding_id}")
}

/// The directory of the documents of a copy: [`bindings_dir`] when it is bound, else
/// [`staging_dir`].
#[must_use]
pub fn copy_dir(id: &str, bound: bool) -> String {
    if bound {
        bindings_dir(id)
    } else {
        staging_dir(id)
    }
}

/// The result document of a copy: `bind.json` under [`bindings_dir`] when it is bound, else
/// `g0.json` under [`staging_dir`].
#[must_use]
pub fn result_path(id: &str, bound: bool) -> String {
    let file = if bound { "bind.json" } else { "g0.json" };
    format!("{}/{file}", copy_dir(id, bound))
}

/// The document written by the notebook to `Files/rfm/staging/<id>/g0.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StagingResult {
    /// The document version.
    pub schema_version: u32,
    /// The staging id (for a bound copy, the binding id).
    pub staging_id: String,
    /// Whether the document describes tables a source binding names (written by the bind
    /// program, under [`bindings_dir`]) rather than a copy of extracts staging made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bound: bool,
    /// The run id from the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The caller's content hash of the staging inputs, echoed from the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_key: Option<String>,
    /// `succeeded` or `failed` (whether every step ran, not whether parity holds).
    pub status: String,
    /// When the program cell started (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_utc: Option<String>,
    /// When the program cell finished (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_utc: Option<String>,
    /// Versions and how the Hyper API was made available.
    #[serde(default)]
    pub environment: serde_json::Value,
    /// Seconds per phase: `install`, `download`, `export`, `upload`, `write`, `g0Extract`,
    /// `g0Delta`, `total`.
    #[serde(default)]
    pub timings: BTreeMap<String, f64>,
    /// The extracts the notebook opened.
    #[serde(default)]
    pub extracts: Vec<ExtractResult>,
    /// One entry per extract table.
    #[serde(default)]
    pub tables: Vec<TableResult>,
    /// Remarks, such as stale tables that could not be removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Tables of an earlier run for this staging id that no longer exist in the extract and
    /// were removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_tables: Vec<String>,
    /// Why the run failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<NotebookError>,
}

/// An extract the notebook opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ExtractResult {
    /// The asset path inside the workbook.
    pub asset: String,
    /// The lakehouse-relative path it was read from.
    pub path: String,
    /// Its size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// Its tables, as `<schema>.<table>`.
    #[serde(default)]
    pub tables: Vec<String>,
}

/// An error raised in the notebook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct NotebookError {
    /// `<ExceptionType>: <message>`.
    pub message: String,
    /// The end of the Python traceback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceback: Option<String>,
}

/// One extract table and its Delta copy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TableResult {
    /// The asset path of the extract.
    pub extract: String,
    /// The Hyper schema name.
    pub schema: String,
    /// The Hyper table name.
    pub table: String,
    /// `succeeded` or `failed`.
    pub status: String,
    /// The Delta table name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_table: Option<String>,
    /// The table's path under `Tables/` when it is not `delta_table`: a bound table in a
    /// lakehouse with schemas ([`crate::notebook::BindTable::path`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Every column of the extract table, copied or not.
    #[serde(default)]
    pub columns: Vec<ColumnInfo>,
    /// Seconds per phase for this table.
    #[serde(default)]
    pub timings: BTreeMap<String, f64>,
    /// Size of the intermediate parquet file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parquet_bytes: Option<u64>,
    /// Statistics computed on the extract through the Hyper API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract_stats: Option<SideStats>,
    /// Statistics computed on the Delta table through Spark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_stats: Option<SideStats>,
    /// Candidate key checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_keys: Vec<KeyCheck>,
    /// The Delta version read, for a bound table: every program of the run reads it at this
    /// version ([`crate::notebook::BindTable::version`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// The Delta columns counted, for a bound table: those the workbook reads
    /// ([`crate::notebook::BindTable::columns`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<Vec<String>>,
    /// Why the table failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<NotebookError>,
}

/// A column of an extract table and how it was mapped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ColumnInfo {
    /// The Hyper column name.
    pub name: String,
    /// The Hyper type, for example `NUMERIC(18, 4)`.
    pub hyper_type: String,
    /// Whether the column is nullable in the extract.
    #[serde(default)]
    pub nullable: bool,
    /// The Hyper collation, when the column has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collation: Option<String>,
    /// `exact`, `noted`, `converted` or `unsupported`.
    pub mapping: String,
    /// What the mapping changes, for anything but `exact`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The Delta column name, when copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_name: Option<String>,
    /// The Delta (Spark SQL) type, when copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_type: Option<String>,
}

/// G0 statistics of one side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SideStats {
    /// Rows.
    pub row_count: u64,
    /// Order-independent row checksum, 16 hex digits; empty where none was computed (a bound
    /// table's, which no gate compares with an extract).
    #[serde(default)]
    pub row_checksum: String,
    /// Per copied column, in table order.
    pub columns: Vec<ColumnStats>,
}

/// G0 statistics of one column on one side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ColumnStats {
    /// The Delta column name.
    pub name: String,
    /// NULLs.
    pub null_count: u64,
    /// Distinct non-NULL values (binary comparison for text).
    pub distinct_count: u64,
    /// Smallest value, for ordered types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    /// Largest value, for ordered types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    /// Order-independent checksum of the non-NULL values, 16 hex digits; empty where none was
    /// computed (a bound table's).
    #[serde(default)]
    pub checksum: String,
}

/// A candidate key check on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct KeyCheck {
    /// The original column names.
    pub columns: Vec<String>,
    /// Why the check could not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Groups of rows sharing a key value, in the extract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract_duplicate_groups: Option<u64>,
    /// Rows with a NULL in a key column, in the extract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract_null_rows: Option<u64>,
    /// Groups of rows sharing a key value, in the Delta table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_duplicate_groups: Option<u64>,
    /// Rows with a NULL in a key column, in the Delta table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_null_rows: Option<u64>,
}

/// The overall outcome of G0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// Every table was copied and every statistic matches.
    Pass,
    /// Something could not be checked: a table or column was not copied, statistics are
    /// missing, or the run did not finish.
    Incomplete,
    /// A statistic differs between the extract and the Delta table, or a candidate key is not
    /// unique.
    Fail,
}

/// A difference found by G0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Mismatch {
    /// The Delta column, for column checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// The check, for example `rowCount` or `checksum`.
    pub check: String,
    /// The extract's value.
    pub extract: String,
    /// The Delta table's value.
    pub delta: String,
}

/// The G0 verdict for one table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TableVerdict {
    /// The asset path of the extract.
    pub extract: String,
    /// The Hyper schema.
    pub schema: String,
    /// The Hyper table.
    pub table: String,
    /// The Delta table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_table: Option<String>,
    /// The table's outcome.
    pub outcome: Outcome,
    /// Rows in the extract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// Columns compared.
    pub columns_compared: usize,
    /// Checks compared.
    pub checks_compared: usize,
    /// Differences.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mismatches: Vec<Mismatch>,
    /// Why the table is incomplete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// Whether the Lakehouse tables API lists the Delta table, when it was asked: a second
    /// witness, which decides nothing (see [`Presence`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing: Option<Listing>,
    /// Every extract column: how it was mapped and whether its statistics agree.
    pub columns: Vec<ColumnParity>,
}

/// What the Lakehouse tables API said of a Delta table whose log OneLake holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Listing {
    /// The API lists it.
    Listed,
    /// Staged, not yet listed: the API does not list it yet. Its catalog follows OneLake by
    /// seconds, and at times by minutes, in both directions; a model reads the table by its
    /// path, so this holds nothing back.
    NotYetListed,
}

/// What shows that the Delta tables a run wrote are in the lakehouse.
///
/// The witness is OneLake: the table's Delta log under `Tables/<name>/_delta_log`, which is
/// what a Direct Lake model reads, while the staging program's statistics already describe its
/// rows and schema. The Lakehouse tables API is a second witness when it was asked: it can lag
/// OneLake by minutes, so a table it does not list yet is named, never held against the run.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Presence<'a> {
    /// The Delta tables whose log OneLake holds.
    pub logged: &'a [String],
    /// The table names the Lakehouse tables API lists, when it was asked and answered.
    pub listed: Option<&'a [String]>,
}

impl<'a> Presence<'a> {
    /// The tables whose Delta log OneLake holds, with no listing asked.
    #[must_use]
    pub fn logged(logged: &'a [String]) -> Self {
        Self {
            logged,
            listed: None,
        }
    }

    /// With the names the Lakehouse tables API lists, as a second witness.
    #[must_use]
    pub fn with_listing(mut self, listed: Option<&'a [String]>) -> Self {
        self.listed = listed;
        self
    }
}

/// The mapping and parity of one extract column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ColumnParity {
    /// The Hyper column name.
    pub name: String,
    /// The Hyper type.
    pub hyper_type: String,
    /// The Delta column name, when copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_name: Option<String>,
    /// The Delta type, when copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_type: Option<String>,
    /// `exact`, `noted`, `converted` or `unsupported`.
    pub mapping: String,
    /// What the mapping changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// NULLs in the extract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub null_count: Option<u64>,
    /// Distinct values in the extract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distinct_count: Option<u64>,
    /// `match`, `mismatch` or `notCompared`.
    pub parity: Parity,
}

/// Whether one column's statistics agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Parity {
    /// Every statistic agrees.
    Match,
    /// At least one statistic differs.
    Mismatch,
    /// The column was not copied, or statistics are missing.
    NotCompared,
}

/// The G0 verdict for a staging run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Verdict {
    /// The worst table outcome, or `incomplete` for run-level problems.
    pub outcome: Outcome,
    /// Per table.
    pub tables: Vec<TableVerdict>,
    /// Run-level problems.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// Staged, not yet listed: the Delta tables whose log OneLake holds and that the Lakehouse
    /// tables API did not list yet when it was asked. They do not change the outcome.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_yet_listed: Vec<String>,
}

/// Compares the two sides of every table.
///
/// `expected_extracts` are the asset paths that were uploaded; each must have been opened.
/// `presence`, when given, says which Delta tables are in the lakehouse: each must have its
/// Delta log in OneLake, and one the tables API does not list yet is named in
/// [`Verdict::not_yet_listed`] without changing the outcome.
#[must_use]
pub fn evaluate(
    result: &StagingResult,
    expected_extracts: &[String],
    presence: Option<Presence<'_>>,
) -> Verdict {
    let mut problems = Vec::new();
    if result.schema_version != RESULT_SCHEMA_VERSION {
        problems.push(format!(
            "result schema version {} is not the expected {RESULT_SCHEMA_VERSION}",
            result.schema_version
        ));
    }
    if result.status != "succeeded" {
        let reason = result
            .error
            .as_ref()
            .map_or_else(|| "see the failed tables".to_owned(), |e| e.message.clone());
        problems.push(format!("the notebook run {}: {reason}", result.status));
    }
    for asset in expected_extracts {
        if !result.extracts.iter().any(|e| &e.asset == asset) {
            problems.push(format!("the extract {asset} was not staged"));
        }
    }
    if result.tables.is_empty() {
        problems.push("no table was staged".to_owned());
    }
    let tables: Vec<TableVerdict> = result
        .tables
        .iter()
        .map(|table| evaluate_table(table, presence))
        .collect();
    let not_yet_listed = tables
        .iter()
        .filter(|t| t.listing == Some(Listing::NotYetListed))
        .filter_map(|t| t.delta_table.clone())
        .collect();
    let worst = tables
        .iter()
        .map(|t| t.outcome)
        .max()
        .unwrap_or(Outcome::Incomplete);
    let outcome = if problems.is_empty() {
        worst
    } else {
        worst.max(Outcome::Incomplete)
    };
    Verdict {
        outcome,
        tables,
        problems,
        not_yet_listed,
    }
}

fn evaluate_table(table: &TableResult, presence: Option<Presence<'_>>) -> TableVerdict {
    let mut verdict = TableVerdict {
        extract: table.extract.clone(),
        schema: table.schema.clone(),
        table: table.table.clone(),
        delta_table: table.delta_table.clone(),
        outcome: Outcome::Pass,
        rows: table.extract_stats.as_ref().map(|s| s.row_count),
        columns_compared: 0,
        checks_compared: 0,
        mismatches: Vec::new(),
        problems: Vec::new(),
        listing: None,
        columns: Vec::new(),
    };
    if table.status != "succeeded" {
        let reason = table
            .error
            .as_ref()
            .map_or("no reason given", |e| e.message.as_str());
        verdict.problems.push(format!("the copy failed: {reason}"));
    }
    for column in &table.columns {
        if column.mapping == "unsupported" {
            verdict.problems.push(format!(
                "column {} ({}) was not copied: {}",
                column.name,
                column.hyper_type,
                column.note.as_deref().unwrap_or("unsupported type")
            ));
        }
    }
    match (&table.delta_table, presence) {
        (Some(name), Some(presence)) if !presence.logged.iter().any(|l| l == name) => verdict
            .problems
            .push(format!("OneLake holds no Delta log for {name}")),
        (Some(name), Some(presence)) => {
            verdict.listing = presence.listed.map(|listed| {
                if listed.iter().any(|l| l == name) {
                    Listing::Listed
                } else {
                    Listing::NotYetListed
                }
            });
        }
        (None, _) => verdict
            .problems
            .push("no Delta table was written".to_owned()),
        (Some(_), None) => {}
    }
    match (&table.extract_stats, &table.delta_stats) {
        (Some(extract), Some(delta)) => compare(extract, delta, &mut verdict),
        _ => verdict
            .problems
            .push("statistics are missing for one side".to_owned()),
    }
    for key in &table.candidate_keys {
        check_key(key, &mut verdict);
    }
    verdict.columns = table
        .columns
        .iter()
        .map(|column| column_parity(column, table, &verdict.mismatches))
        .collect();
    verdict.outcome = if !verdict.mismatches.is_empty() {
        Outcome::Fail
    } else if !verdict.problems.is_empty() {
        Outcome::Incomplete
    } else {
        Outcome::Pass
    };
    verdict
}

fn compare(extract: &SideStats, delta: &SideStats, verdict: &mut TableVerdict) {
    let mut check = |column: Option<&str>, name: &str, a: String, b: String| {
        verdict.checks_compared += 1;
        if a != b {
            verdict.mismatches.push(Mismatch {
                column: column.map(str::to_owned),
                check: name.to_owned(),
                extract: a,
                delta: b,
            });
        }
    };
    check(
        None,
        "rowCount",
        extract.row_count.to_string(),
        delta.row_count.to_string(),
    );
    check(
        None,
        "rowChecksum",
        extract.row_checksum.clone(),
        delta.row_checksum.clone(),
    );
    check(
        None,
        "columnCount",
        extract.columns.len().to_string(),
        delta.columns.len().to_string(),
    );
    let show = |v: &Option<String>| v.clone().unwrap_or_else(|| "(none)".to_owned());
    for (a, b) in extract.columns.iter().zip(&delta.columns) {
        let column = Some(a.name.as_str());
        check(column, "name", a.name.clone(), b.name.clone());
        check(
            column,
            "nullCount",
            a.null_count.to_string(),
            b.null_count.to_string(),
        );
        check(
            column,
            "distinctCount",
            a.distinct_count.to_string(),
            b.distinct_count.to_string(),
        );
        check(column, "min", show(&a.min), show(&b.min));
        check(column, "max", show(&a.max), show(&b.max));
        check(column, "checksum", a.checksum.clone(), b.checksum.clone());
    }
    verdict.columns_compared = extract.columns.len().min(delta.columns.len());
}

fn column_parity(
    column: &ColumnInfo,
    table: &TableResult,
    mismatches: &[Mismatch],
) -> ColumnParity {
    let find = |stats: Option<&SideStats>| -> Option<ColumnStats> {
        let name = column.delta_name.as_deref()?;
        stats?.columns.iter().find(|c| c.name == name).cloned()
    };
    let extract = find(table.extract_stats.as_ref());
    let delta = find(table.delta_stats.as_ref());
    let parity = match (&column.delta_name, &extract, &delta) {
        (Some(name), Some(_), Some(_)) => {
            if mismatches
                .iter()
                .any(|m| m.column.as_deref() == Some(name.as_str()))
            {
                Parity::Mismatch
            } else {
                Parity::Match
            }
        }
        _ => Parity::NotCompared,
    };
    ColumnParity {
        name: column.name.clone(),
        hyper_type: column.hyper_type.clone(),
        delta_name: column.delta_name.clone(),
        delta_type: column.delta_type.clone(),
        mapping: column.mapping.clone(),
        note: column.note.clone(),
        null_count: extract.as_ref().map(|c| c.null_count),
        distinct_count: extract.as_ref().map(|c| c.distinct_count),
        parity,
    }
}

fn check_key(key: &KeyCheck, verdict: &mut TableVerdict) {
    let name = key.columns.join(", ");
    if let Some(error) = &key.error {
        verdict
            .problems
            .push(format!("candidate key ({name}) not checked: {error}"));
        return;
    }
    let (Some(e_dup), Some(e_null), Some(d_dup), Some(d_null)) = (
        key.extract_duplicate_groups,
        key.extract_null_rows,
        key.delta_duplicate_groups,
        key.delta_null_rows,
    ) else {
        verdict
            .problems
            .push(format!("candidate key ({name}) has no result"));
        return;
    };
    verdict.checks_compared += 1;
    let label = format!("candidateKey({name})");
    if e_dup != d_dup || e_null != d_null {
        verdict.mismatches.push(Mismatch {
            column: None,
            check: label.clone(),
            extract: format!("{e_dup} duplicate groups, {e_null} rows with NULL"),
            delta: format!("{d_dup} duplicate groups, {d_null} rows with NULL"),
        });
    }
    if e_dup > 0 || e_null > 0 {
        verdict.mismatches.push(Mismatch {
            column: None,
            check: format!("{label} unique"),
            extract: format!("{e_dup} duplicate groups, {e_null} rows with NULL"),
            delta: "expected 0 and 0".to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(rows: u64, checksum: &str) -> SideStats {
        SideStats {
            row_count: rows,
            row_checksum: "00000000000000aa".to_owned(),
            columns: vec![ColumnStats {
                name: "sales".to_owned(),
                null_count: 1,
                distinct_count: 5,
                min: Some("0.5".to_owned()),
                max: Some("10.0".to_owned()),
                checksum: checksum.to_owned(),
            }],
        }
    }

    fn table(extract: SideStats, delta: SideStats) -> TableResult {
        TableResult {
            extract: "Data/a.hyper".to_owned(),
            schema: "Extract".to_owned(),
            table: "Extract".to_owned(),
            status: "succeeded".to_owned(),
            delta_table: Some("lod_extract".to_owned()),
            path: None,
            columns: vec![ColumnInfo {
                name: "Sales".to_owned(),
                hyper_type: "DOUBLE".to_owned(),
                nullable: true,
                collation: None,
                mapping: "exact".to_owned(),
                note: None,
                delta_name: Some("sales".to_owned()),
                delta_type: Some("double".to_owned()),
            }],
            timings: BTreeMap::new(),
            parquet_bytes: None,
            extract_stats: Some(extract),
            delta_stats: Some(delta),
            candidate_keys: Vec::new(),
            version: None,
            counted: None,
            error: None,
        }
    }

    fn result(tables: Vec<TableResult>) -> StagingResult {
        StagingResult {
            schema_version: 1,
            staging_id: "lod".to_owned(),
            bound: false,
            run_id: None,
            input_key: None,
            status: "succeeded".to_owned(),
            started_utc: None,
            finished_utc: None,
            environment: serde_json::Value::Null,
            timings: BTreeMap::new(),
            extracts: vec![ExtractResult {
                asset: "Data/a.hyper".to_owned(),
                path: "Files/x".to_owned(),
                bytes: Some(1),
                tables: vec!["Extract.Extract".to_owned()],
            }],
            tables,
            notes: Vec::new(),
            removed_tables: Vec::new(),
            error: None,
        }
    }

    fn expected() -> Vec<String> {
        vec!["Data/a.hyper".to_owned()]
    }

    #[test]
    fn equal_sides_pass() {
        let doc = result(vec![table(stats(10, "01"), stats(10, "01"))]);
        let listed = vec!["lod_extract".to_owned()];
        let presence = Presence::logged(&listed).with_listing(Some(&listed));
        let verdict = evaluate(&doc, &expected(), Some(presence));
        assert_eq!(verdict.outcome, Outcome::Pass, "{verdict:?}");
        assert_eq!(verdict.tables[0].listing, Some(Listing::Listed));
        assert!(verdict.not_yet_listed.is_empty());
        assert_eq!(verdict.tables[0].columns_compared, 1);
        assert_eq!(verdict.tables[0].checks_compared, 9);
        assert_eq!(verdict.tables[0].rows, Some(10));
        let column = &verdict.tables[0].columns[0];
        assert_eq!(column.parity, Parity::Match);
        assert_eq!(
            (column.null_count, column.distinct_count),
            (Some(1), Some(5))
        );
    }

    #[test]
    fn a_differing_statistic_fails_and_names_the_column() {
        let mut delta = stats(10, "02");
        delta.columns[0].max = Some("10.000001".to_owned());
        let doc = result(vec![table(stats(10, "01"), delta)]);
        let verdict = evaluate(&doc, &expected(), None);
        assert_eq!(verdict.outcome, Outcome::Fail);
        let checks: Vec<_> = verdict.tables[0]
            .mismatches
            .iter()
            .map(|m| (m.column.as_deref(), m.check.as_str()))
            .collect();
        assert_eq!(
            checks,
            [(Some("sales"), "max"), (Some("sales"), "checksum")]
        );
        assert_eq!(verdict.tables[0].columns[0].parity, Parity::Mismatch);
    }

    #[test]
    fn unsupported_columns_missing_tables_and_failed_runs_are_incomplete() {
        let mut t = table(stats(1, "01"), stats(1, "01"));
        t.columns.push(ColumnInfo {
            name: "Shape".to_owned(),
            hyper_type: "SOMETHING".to_owned(),
            nullable: true,
            collation: None,
            mapping: "unsupported".to_owned(),
            note: Some("no mapping".to_owned()),
            delta_name: None,
            delta_type: None,
        });
        let verdict = evaluate(&result(vec![t]), &expected(), None);
        assert_eq!(verdict.outcome, Outcome::Incomplete);
        assert!(verdict.tables[0].problems[0].contains("Shape"));
        assert_eq!(verdict.tables[0].columns[1].parity, Parity::NotCompared);

        let doc = result(vec![table(stats(1, "01"), stats(1, "01"))]);
        let verdict = evaluate(&doc, &expected(), Some(Presence::logged(&[])));
        assert_eq!(verdict.outcome, Outcome::Incomplete);
        assert_eq!(
            verdict.tables[0].problems,
            ["OneLake holds no Delta log for lod_extract"]
        );

        let mut doc = result(vec![]);
        doc.status = "failed".to_owned();
        doc.error = Some(NotebookError {
            message: "RuntimeError: boom".to_owned(),
            traceback: None,
        });
        let verdict = evaluate(&doc, &["Data/b.hyper".to_owned()], None);
        assert_eq!(verdict.outcome, Outcome::Incomplete);
        assert_eq!(verdict.problems.len(), 3, "{:?}", verdict.problems);
        assert!(verdict.problems[0].contains("boom"));
    }

    #[test]
    fn a_table_whose_log_is_there_and_that_the_listing_lacks_passes_as_not_yet_listed() {
        // The tables API may list a new table some time after its Delta log is committed,
        // while OneLake holds it at once.
        let doc = result(vec![table(stats(10, "01"), stats(10, "01"))]);
        let logged = vec!["lod_extract".to_owned()];
        let listed = vec!["other_extract".to_owned()];
        let presence = Presence::logged(&logged).with_listing(Some(&listed));
        let verdict = evaluate(&doc, &expected(), Some(presence));
        assert_eq!(verdict.outcome, Outcome::Pass, "{verdict:?}");
        assert!(verdict.tables[0].problems.is_empty());
        assert_eq!(verdict.tables[0].listing, Some(Listing::NotYetListed));
        assert_eq!(verdict.not_yet_listed, ["lod_extract"]);
        let json = serde_json::to_value(&verdict).unwrap();
        assert_eq!(json["notYetListed"], serde_json::json!(["lod_extract"]));
        assert_eq!(json["tables"][0]["listing"], "notYetListed");

        // Without the listing, the log alone decides and nothing is said of the listing.
        let verdict = evaluate(&doc, &expected(), Some(Presence::logged(&logged)));
        assert_eq!(verdict.outcome, Outcome::Pass);
        assert_eq!(verdict.tables[0].listing, None);
        assert!(verdict.not_yet_listed.is_empty());

        // A table the listing names but whose log OneLake lacks (the catalog lags deletions
        // too) is incomplete.
        let presence = Presence::logged(&[]).with_listing(Some(&logged));
        let verdict = evaluate(&doc, &expected(), Some(presence));
        assert_eq!(verdict.outcome, Outcome::Incomplete);
    }

    #[test]
    fn a_mismatch_outweighs_a_run_level_problem() {
        let mut doc = result(vec![table(stats(1, "01"), stats(2, "01"))]);
        doc.status = "failed".to_owned();
        assert_eq!(evaluate(&doc, &expected(), None).outcome, Outcome::Fail);
    }

    #[test]
    fn candidate_keys_must_be_unique_and_agree() {
        let mut t = table(stats(1, "01"), stats(1, "01"));
        t.candidate_keys = vec![
            KeyCheck {
                columns: vec!["Row ID".to_owned()],
                error: None,
                extract_duplicate_groups: Some(0),
                extract_null_rows: Some(0),
                delta_duplicate_groups: Some(0),
                delta_null_rows: Some(0),
            },
            KeyCheck {
                columns: vec!["Order ID".to_owned()],
                error: None,
                extract_duplicate_groups: Some(3),
                extract_null_rows: Some(0),
                delta_duplicate_groups: Some(3),
                delta_null_rows: Some(0),
            },
        ];
        let verdict = evaluate(&result(vec![t]), &expected(), None);
        assert_eq!(verdict.outcome, Outcome::Fail);
        assert_eq!(verdict.tables[0].mismatches.len(), 1);
        assert_eq!(
            verdict.tables[0].mismatches[0].check,
            "candidateKey(Order ID) unique"
        );
    }

    #[test]
    fn the_result_document_round_trips_with_camel_case_fields() {
        let doc = result(vec![table(stats(1, "01"), stats(1, "01"))]);
        let json = serde_json::to_value(&doc).unwrap();
        assert_eq!(json["tables"][0]["deltaTable"], "lod_extract");
        assert_eq!(json["tables"][0]["extractStats"]["rowCount"], 1);
        assert!(json.get("error").is_none());
        let back: StagingResult = serde_json::from_value(json).unwrap();
        assert_eq!(back, doc);
    }
}
