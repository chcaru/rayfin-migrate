//! Source bindings: a workbook's data source read from Delta tables already in the lakehouse,
//! in place of a copy of its extract (`docs/spikes/data-model.md`, "Source binding").
//!
//! A binding file names, per data source, the Delta table that stands for each table its live
//! connection reads, and optionally the Delta column that stands for a source column when the
//! names differ. Nothing is guessed: a source column whose name has no Delta column of exactly
//! that name and no entry in the file is not bound, and the run fails at G0b.
//!
//! ```json
//! {
//!   "schemaVersion": 1,
//!   "bindingId": "sales_bind",
//!   "dataSources": [{
//!     "dataSource": "federated.0abc",
//!     "tables": [{ "source": "[Orders$]", "deltaTable": "orders",
//!                  "columns": { "Order ID": "order_id" } }]
//!   }]
//! }
//! ```
//!
//! A Delta table is `table` or `schema.table`. In a lakehouse with schemas, `table` is in the
//! lakehouse's default schema and `schema.table` in its schema; in a lakehouse without schemas,
//! a name with a schema is refused ([`Binding::locate`]). The run reads each table under a name
//! of one part ([`BoundSourceTable::name`]), and writes its model tables in the default schema.
//!
//! The bind program describes the tables as they are (`rfm_fabric::bind`); [`resolve`] then
//! matches the connection's metadata records to the Delta columns, checks each type against
//! Tableau's (G0b), and gives the planner a staging result whose columns carry the source names,
//! as a copy's carry the extract's.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_fabric::TableLayout;
use rfm_fabric::g0::{ColumnInfo, StagingResult};
use rfm_fabric::notebook::BindTable;
use rfm_ir::workbook::Workbook;
use rfm_plan::names::{SourceColumn, bound_asset, connection_columns, relation_table};
use serde::{Deserialize, Serialize};

use crate::error::PipelineError;
use crate::freshness;

/// The schema version of a binding file.
pub const BINDING_VERSION: u32 = 1;

/// A binding file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Binding {
    /// [`BINDING_VERSION`].
    pub schema_version: u32,
    /// The id of the binding: the name of its documents in the lakehouse, and of the model
    /// tables' prefix. A staging id's form.
    pub binding_id: String,
    /// The data sources bound.
    pub data_sources: Vec<BoundSource>,
}

/// One data source of a [`Binding`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct BoundSource {
    /// The data source's `name` in the workbook (`federated.…`).
    pub data_source: String,
    /// A Delta table for each table its live connection reads.
    pub tables: Vec<BoundSourceTable>,
}

/// One table of a [`BoundSource`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct BoundSourceTable {
    /// The table as the connection's relation names it (its `table` attribute: `[Orders$]`,
    /// `[dbo].[Orders]`).
    pub source: String,
    /// The Delta table in the lakehouse that stands for it: `table`, or `schema.table` in a
    /// lakehouse with schemas (each part letters, digits and `_`).
    pub delta_table: String,
    /// Source column (`remote-name`) → Delta column, for the columns whose names differ.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<String, String>,
}

impl Binding {
    /// Reads and checks a binding file (its form only; [`Binding::check`] checks it against a
    /// workbook).
    ///
    /// # Errors
    ///
    /// [`PipelineError::Io`] or [`PipelineError::Json`] when the file cannot be read, and
    /// [`PipelineError::InvalidOption`] when it is not a valid binding.
    pub fn read(path: &Path) -> Result<Self, PipelineError> {
        let bytes = std::fs::read(path).map_err(|source| PipelineError::Io {
            operation: "cannot read the binding",
            path: path.to_path_buf(),
            source,
        })?;
        let binding: Self =
            serde_json::from_slice(&bytes).map_err(|source| PipelineError::Json {
                path: path.to_path_buf(),
                what: "a binding file",
                source,
            })?;
        binding.validate()?;
        Ok(binding)
    }

    /// Checks the binding's form: its version and id, each Delta table's name, each source's
    /// form, and that nothing is named twice.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] naming the first problem.
    pub fn validate(&self) -> Result<(), PipelineError> {
        let invalid = |m: String| Err(PipelineError::InvalidOption(format!("binding: {m}")));
        if self.schema_version != BINDING_VERSION {
            return invalid(format!(
                "schemaVersion is {}; this tool reads {BINDING_VERSION}",
                self.schema_version
            ));
        }
        if rfm_fabric::stage::validate_staging_id(&self.binding_id).is_err() {
            return invalid(format!(
                "bindingId `{}` is not an id (lower-case letters, digits and `_`)",
                self.binding_id
            ));
        }
        if self.data_sources.is_empty() {
            return invalid("it binds no data source".to_owned());
        }
        let mut sources = BTreeSet::new();
        let mut delta_tables: BTreeMap<String, &str> = BTreeMap::new();
        for source in &self.data_sources {
            if !sources.insert(source.data_source.as_str()) {
                return invalid(format!(
                    "data source `{}` is bound twice",
                    source.data_source
                ));
            }
            if source.tables.is_empty() {
                return invalid(format!("data source `{}` has no table", source.data_source));
            }
            let mut tables = BTreeSet::new();
            for table in &source.tables {
                let Some(pair) = relation_table(&table.source) else {
                    return invalid(format!(
                        "source `{}` is not a table name (`[table]` or `[schema].[table]`)",
                        table.source
                    ));
                };
                if !tables.insert(pair) {
                    return invalid(format!("source `{}` is bound twice", table.source));
                }
                if delta_parts(&table.delta_table).is_none() {
                    return invalid(format!(
                        "deltaTable `{}` is not a lakehouse table name (`table` or \
                         `schema.table`, each part letters, digits and `_`, not starting with a \
                         digit)",
                        table.delta_table
                    ));
                }
                let name = table.name().to_ascii_lowercase();
                if let Some(first) = delta_tables.insert(name, table.delta_table.as_str()) {
                    return invalid(if first.eq_ignore_ascii_case(&table.delta_table) {
                        format!("deltaTable `{}` stands for two sources", table.delta_table)
                    } else {
                        format!(
                            "deltaTables `{first}` and `{}` would both be read as `{}`",
                            table.delta_table,
                            table.name()
                        )
                    });
                }
                for (remote, delta) in &table.columns {
                    if delta.trim().is_empty() || remote.trim().is_empty() {
                        return invalid(format!(
                            "source `{}` maps an empty column name",
                            table.source
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// Checks the binding before a run binds with it: its form ([`Binding::validate`]; a
    /// library caller builds one without [`Binding::read`], and its Delta table names reach the
    /// lakehouse paths the programs read and the model tables' names), and that `staging_id`
    /// is its id.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] naming the problem.
    pub(crate) fn check_for_run(&self, staging_id: &str) -> Result<(), PipelineError> {
        self.validate()?;
        if self.binding_id != staging_id {
            return Err(PipelineError::InvalidOption(format!(
                "the staging id `{staging_id}` is not the binding id `{}`",
                self.binding_id
            )));
        }
        Ok(())
    }

    /// Checks the binding against the workbook: each data source exists, is not the parameters
    /// source, and has a live connection whose metadata records read each bound source; and
    /// each table the connection reads is bound.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] naming every problem.
    pub fn check(&self, workbook: &Workbook) -> Result<(), PipelineError> {
        let mut problems = Vec::new();
        for source in &self.data_sources {
            let Some(datasource) = workbook
                .datasources
                .iter()
                .find(|d| d.name == source.data_source)
            else {
                problems.push(format!(
                    "the workbook has no data source `{}`",
                    source.data_source
                ));
                continue;
            };
            if datasource.is_parameters {
                problems.push("the parameters are not a data source to bind".to_owned());
                continue;
            }
            let columns = connection_columns(datasource);
            if columns.is_empty() {
                problems.push(format!(
                    "data source `{}` has no live connection with metadata records naming its \
                     columns",
                    source.data_source
                ));
                continue;
            }
            let read: BTreeSet<(String, String)> = columns
                .iter()
                .map(|c| (c.schema.clone(), c.table.clone()))
                .collect();
            let mut bound = BTreeSet::new();
            for table in &source.tables {
                let Some(pair) = relation_table(&table.source) else {
                    continue;
                };
                if !read.contains(&pair) {
                    problems.push(format!(
                        "data source `{}` reads no table `{}`",
                        source.data_source, table.source
                    ));
                }
                bound.insert(pair);
            }
            for (schema, table) in read.difference(&bound) {
                problems.push(format!(
                    "data source `{}` reads [{schema}].[{table}], which the binding does not bind",
                    source.data_source
                ));
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(PipelineError::InvalidOption(format!(
                "binding `{}`: {}",
                self.binding_id,
                problems.join("; ")
            )))
        }
    }

    /// The names of the data sources bound.
    #[must_use]
    pub fn data_source_names(&self) -> BTreeSet<String> {
        self.data_sources
            .iter()
            .map(|s| s.data_source.clone())
            .collect()
    }

    /// The tables the bind program describes, in file order: each under the name the run reads
    /// it as, at its path in the lakehouse (`located`, [`Binding::locate`]), read at its listed
    /// Delta version (`versions`, by that name), its counts computed for the Delta columns the
    /// workbook's connection reads from it (each source column's mapped name, else its own).
    #[must_use]
    pub fn bind_tables(
        &self,
        workbook: &Workbook,
        located: &[Located],
        versions: &[rfm_fabric::bind::TableVersion],
    ) -> Vec<BindTable> {
        self.data_sources
            .iter()
            .flat_map(|source| {
                let records: Vec<SourceColumn> = workbook
                    .datasources
                    .iter()
                    .find(|d| d.name == source.data_source)
                    .map(connection_columns)
                    .unwrap_or_default();
                source.tables.iter().filter_map(move |table| {
                    let (schema, name) = relation_table(&table.source)?;
                    let mut columns: Vec<String> = Vec::new();
                    for record in records
                        .iter()
                        .filter(|r| r.schema == schema && r.table == name)
                    {
                        let delta = table.columns.get(&record.remote).unwrap_or(&record.remote);
                        if !columns.contains(delta) {
                            columns.push(delta.clone());
                        }
                    }
                    let read_as = table.name();
                    let mut bound = BindTable::new(
                        bound_asset(&source.data_source),
                        schema,
                        name,
                        read_as.clone(),
                    )
                    .counting(columns);
                    if let Some(l) = located
                        .iter()
                        .find(|l| l.delta_table == table.delta_table && l.path != read_as)
                    {
                        bound = bound.at_path(l.path.clone());
                    }
                    if let Some(v) = versions.iter().find(|v| v.delta_table == read_as) {
                        bound = bound.at_version(v.version);
                    }
                    Some(bound)
                })
            })
            .collect()
    }

    /// Refuses model tables at the path of a table the binding reads (`located`; model tables
    /// are written at `layout`'s [`TableLayout::table_path`] of their name, and lakehouse names
    /// are case-insensitive): writing one would overwrite a table that is not ours.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] naming the first such model table.
    pub fn refuse_overwrite<'a>(
        located: &[Located],
        layout: &TableLayout,
        model_tables: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), PipelineError> {
        for table in model_tables {
            let path = layout
                .table_path(None, table)
                .unwrap_or_else(|| table.to_owned());
            if let Some(read) = located.iter().find(|l| l.path.eq_ignore_ascii_case(&path)) {
                return Err(PipelineError::InvalidOption(format!(
                    "model table `{table}` would be written over `{}`, a table the binding reads",
                    read.delta_table
                )));
            }
        }
        Ok(())
    }

    /// The Delta tables bound, as the binding names them, in file order.
    #[must_use]
    pub fn delta_tables(&self) -> Vec<String> {
        self.data_sources
            .iter()
            .flat_map(|s| s.tables.iter().map(|t| t.delta_table.clone()))
            .collect()
    }

    /// The binding in a canonical form (data sources and tables sorted), for keys.
    #[must_use]
    pub fn canonical(&self) -> String {
        let mut sorted = self.clone();
        sorted
            .data_sources
            .sort_by(|a, b| a.data_source.cmp(&b.data_source));
        for source in &mut sorted.data_sources {
            source.tables.sort_by(|a, b| a.source.cmp(&b.source));
        }
        serde_json::to_string(&sorted).unwrap_or_default()
    }

    /// The input key of a bind run: the bind program, the binding, the tables as the program
    /// is given them (the version each is read at and the columns counted;
    /// [`Binding::bind_tables`]), and each bound table's latest commit. A table written since
    /// (a new version, or one dropped and created again) has another key, and is described
    /// again; so is one the workbook reads another column of.
    #[must_use]
    pub fn input_key(
        &self,
        tables: &[BindTable],
        versions: &[rfm_fabric::bind::TableVersion],
    ) -> String {
        let canonical = self.canonical();
        let tables = serde_json::to_string(tables).unwrap_or_default();
        let versions: Vec<String> = versions
            .iter()
            .map(|v| {
                format!(
                    "{}\n{}\n{}",
                    v.delta_table,
                    v.version,
                    v.last_modified.as_deref().unwrap_or_default()
                )
            })
            .collect();
        let mut parts: Vec<&[u8]> = rfm_fabric::notebook::BIND_PROGRAM
            .iter()
            .map(|s| s.as_bytes())
            .collect();
        parts.push(canonical.as_bytes());
        parts.push(tables.as_bytes());
        parts.extend(versions.iter().map(String::as_bytes));
        freshness::digest(&parts)
    }
}

/// Refuses a staging id whose documents are already the other kind of copy (`other_exists`:
/// whether the other kind's result document, `other`, is in the lakehouse): a staged copy for a
/// bound run (`bound`), a binding for a staged one. One id is one copy, so that a statistics
/// document, a derive run's owner or a model's tables are never taken from the other kind.
///
/// # Errors
///
/// [`PipelineError::InvalidOption`] when the id is the other kind.
pub(crate) fn copy_kind(
    staging_id: &str,
    bound: bool,
    other: &str,
    other_exists: bool,
) -> Result<(), PipelineError> {
    if !other_exists {
        return Ok(());
    }
    let (this, that) = if bound {
        ("a binding", "a staged copy of the extracts")
    } else {
        ("a staged copy", "a binding")
    };
    Err(PipelineError::InvalidOption(format!(
        "staging id `{staging_id}` is already {that} ({other}); {this} needs an id of its own"
    )))
}

fn is_delta_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The schema (when named) and table of a binding's `deltaTable`: `table` or `schema.table`,
/// each part a lakehouse name. `None` for any other form.
fn delta_parts(name: &str) -> Option<(Option<&str>, &str)> {
    let (schema, table) = match name.split_once('.') {
        Some((schema, table)) => (Some(schema), table),
        None => (None, name),
    };
    (schema.is_none_or(is_delta_name) && is_delta_name(table)).then_some((schema, table))
}

impl BoundSourceTable {
    /// The name the run reads the table as (the bind and statistics documents' Delta table, the
    /// derive program's view, the base of its model table's name): `deltaTable` when it has no
    /// schema, `<schema>__<table>` when it has one.
    #[must_use]
    pub fn name(&self) -> String {
        match delta_parts(&self.delta_table) {
            Some((Some(schema), table)) => format!("{schema}__{table}"),
            _ => self.delta_table.clone(),
        }
    }
}

/// A bound table in a lakehouse: the name a run reads it as ([`BoundSourceTable::name`]) and
/// its path under `Tables/`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Located {
    /// The table as the binding names it.
    pub delta_table: String,
    /// The name the run reads it as.
    pub name: String,
    /// Its path under `Tables/`: `<table>`, or `<schema>/<table>` in a lakehouse with schemas.
    pub path: String,
}

impl Binding {
    /// Where each bound table is in a lakehouse of `layout`, in file order.
    ///
    /// # Errors
    ///
    /// [`PipelineError::InvalidOption`] when a table names a schema and the lakehouse has
    /// none, or two tables are one table of the lakehouse (`orders` and `dbo.orders` where
    /// `dbo` is the default schema).
    pub fn locate(&self, layout: &TableLayout) -> Result<Vec<Located>, PipelineError> {
        let mut located: Vec<Located> = Vec::new();
        for table in self.data_sources.iter().flat_map(|s| &s.tables) {
            let (schema, name) = delta_parts(&table.delta_table).ok_or_else(|| {
                PipelineError::InvalidOption(format!(
                    "binding: deltaTable `{}` is not a lakehouse table name",
                    table.delta_table
                ))
            })?;
            let path = layout.table_path(schema, name).ok_or_else(|| {
                PipelineError::InvalidOption(format!(
                    "binding: deltaTable `{}` names a schema, and the lakehouse has no schemas",
                    table.delta_table
                ))
            })?;
            if let Some(other) = located.iter().find(|l| l.path.eq_ignore_ascii_case(&path)) {
                return Err(PipelineError::InvalidOption(format!(
                    "binding: deltaTables `{}` and `{}` are the same table of the lakehouse \
                     (Tables/{path})",
                    other.delta_table, table.delta_table
                )));
            }
            located.push(Located {
                delta_table: table.delta_table.clone(),
                name: table.name(),
                path,
            });
        }
        Ok(located)
    }
}

/// The outcome of G0b: whether each column a bound data source's connection reads has a Delta
/// column of a type Tableau's agrees with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum G0bOutcome {
    /// Every column is bound.
    Pass,
    /// Some column is not.
    Fail,
}

/// G0b's verdict on a binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct G0bVerdict {
    /// The binding id.
    pub binding_id: String,
    /// The outcome.
    pub outcome: G0bOutcome,
    /// Per bound table.
    pub tables: Vec<G0bTable>,
    /// Problems not of one table.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// G0b on one bound table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct G0bTable {
    /// The source, as the binding names it.
    pub source: String,
    /// The Delta table.
    pub delta_table: String,
    /// The columns the connection reads from it.
    pub columns_read: usize,
    /// Those bound to a Delta column of an agreeing type.
    pub columns_bound: usize,
    /// The Delta table's columns no record reads (not in the model).
    pub columns_unread: usize,
    /// The table's rows, as the bind program counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// Why a column is not bound.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// Whether a Delta column of `delta_type` can stand for a source column Tableau types
/// `local_type`. The model types a column from its Delta type and the planner reasons from
/// Tableau's, so the two must name the same kind of value: an integer column for a `real` field
/// would sum to an integer where Tableau's sum is real.
#[must_use]
pub fn types_agree(local_type: &str, delta_type: &str) -> bool {
    let delta = delta_type.trim().to_ascii_lowercase();
    match local_type {
        "string" => delta == "string",
        "integer" => matches!(delta.as_str(), "byte" | "short" | "int" | "long"),
        "real" => matches!(delta.as_str(), "float" | "double") || delta.starts_with("decimal("),
        "date" => delta == "date",
        "datetime" => delta == "timestamp",
        "boolean" => delta == "boolean",
        _ => false,
    }
}

/// Matches the bind result to the workbook's connections: for each bound table, each column a
/// metadata record of its data source's live connection reads is the Delta column the binding
/// maps it to, else the Delta column of exactly its name, and its type must agree with
/// Tableau's ([`types_agree`]). Returns the result with each table's columns renamed to the
/// source names (the Delta columns no record reads left out, as a copy leaves out what staging
/// does not copy), and G0b's verdict. A table the result describes at another Delta version
/// than `versions` lists for it (the run's listing) fails G0b: the statistics and the model
/// tables are read at the recorded version, which must be the one the run decided on.
#[must_use]
pub fn resolve(
    workbook: &Workbook,
    binding: &Binding,
    result: &StagingResult,
    versions: &[rfm_fabric::bind::TableVersion],
) -> (StagingResult, G0bVerdict) {
    let mut resolved = result.clone();
    let mut tables = Vec::new();
    let mut problems = Vec::new();
    for source in &binding.data_sources {
        let asset = bound_asset(&source.data_source);
        let records: Vec<SourceColumn> = workbook
            .datasources
            .iter()
            .find(|d| d.name == source.data_source)
            .map(connection_columns)
            .unwrap_or_default();
        for table in &source.tables {
            let Some((schema, name)) = relation_table(&table.source) else {
                continue;
            };
            let Some(described) = resolved
                .tables
                .iter_mut()
                .find(|t| t.extract == asset && t.schema == schema && t.table == name)
            else {
                problems.push(format!(
                    "the bind result does not describe {}",
                    table.delta_table
                ));
                continue;
            };
            if let Some(listed) = versions.iter().find(|v| v.delta_table == table.name())
                && described.version != Some(listed.version)
            {
                problems.push(format!(
                    "the bind result read {} at {}, not at the listed Delta version {}",
                    table.delta_table,
                    described.version.map_or_else(
                        || "no recorded version".to_owned(),
                        |v| format!("version {v}")
                    ),
                    listed.version
                ));
            }
            let reads: Vec<&SourceColumn> = records
                .iter()
                .filter(|r| r.schema == schema && r.table == name)
                .collect();
            let (columns, verdict) = match_columns(table, &reads, described);
            described.columns = columns;
            tables.push(verdict);
        }
    }
    if result.status != "succeeded" {
        problems.push(format!("the bind result is {}", result.status));
    }
    let outcome = if problems.is_empty() && tables.iter().all(|t| t.problems.is_empty()) {
        G0bOutcome::Pass
    } else {
        G0bOutcome::Fail
    };
    let verdict = G0bVerdict {
        binding_id: binding.binding_id.clone(),
        outcome,
        tables,
        problems,
    };
    (resolved, verdict)
}

fn match_columns(
    table: &BoundSourceTable,
    reads: &[&SourceColumn],
    described: &rfm_fabric::g0::TableResult,
) -> (Vec<ColumnInfo>, G0bTable) {
    let mut problems = Vec::new();
    if described.status != "succeeded" {
        problems.push(format!(
            "the table could not be read: {}",
            described
                .error
                .as_ref()
                .map_or("no reason given", |e| e.message.as_str())
        ));
    }
    let remotes: BTreeSet<&str> = reads.iter().map(|r| r.remote.as_str()).collect();
    for remote in table.columns.keys() {
        if !remotes.contains(remote.as_str()) {
            problems.push(format!(
                "the binding maps `{remote}`, which the connection does not read from {}",
                table.source
            ));
        }
    }
    let mut columns = Vec::new();
    let mut taken: BTreeMap<&str, &str> = BTreeMap::new();
    for record in reads {
        let wanted = table
            .columns
            .get(&record.remote)
            .map_or(record.remote.as_str(), String::as_str);
        let Some(column) = described.columns.iter().find(|c| c.name == wanted) else {
            problems.push(format!(
                "{} (`{}`) has no column `{wanted}` in {}",
                record.local, record.remote, table.delta_table
            ));
            continue;
        };
        let (Some(delta_name), Some(delta_type)) = (&column.delta_name, &column.delta_type) else {
            problems.push(format!(
                "{} reads `{wanted}`, whose type {} the model cannot read{}",
                record.local,
                column.hyper_type,
                column
                    .note
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default()
            ));
            continue;
        };
        if !types_agree(&record.local_type, delta_type) {
            problems.push(format!(
                "{} is {} in Tableau, and `{delta_name}` is {delta_type}",
                record.local, record.local_type
            ));
            continue;
        }
        if let Some(other) = taken.insert(delta_name.as_str(), record.remote.as_str()) {
            problems.push(format!(
                "`{other}` and `{}` are both bound to `{delta_name}`",
                record.remote
            ));
            continue;
        }
        let mut renamed: ColumnInfo = column.clone();
        renamed.name.clone_from(&record.remote);
        columns.push(renamed);
    }
    let unread = described
        .columns
        .iter()
        .filter(|c| {
            c.delta_name
                .as_deref()
                .is_none_or(|d| !taken.contains_key(d))
        })
        .count();
    let verdict = G0bTable {
        source: table.source.clone(),
        delta_table: table.delta_table.clone(),
        columns_read: reads.len(),
        columns_bound: columns.len(),
        columns_unread: unread,
        rows: described.delta_stats.as_ref().map(|s| s.row_count),
        problems,
    };
    (columns, verdict)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(value: serde_json::Value) -> Result<Binding, PipelineError> {
        let binding: Binding =
            serde_json::from_value(value).map_err(|source| PipelineError::Json {
                path: "binding.json".into(),
                what: "a binding file",
                source,
            })?;
        binding.validate()?;
        Ok(binding)
    }

    fn one(source: &str, delta: &str) -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1, "bindingId": "b1",
            "dataSources": [{"dataSource": "ds", "tables": [
                {"source": source, "deltaTable": delta, "columns": {"Sales": "sales"}}
            ]}],
        })
    }

    fn refused(value: serde_json::Value, expect: &str) {
        match binding(value) {
            Err(error) => assert!(error.to_string().contains(expect), "{error}"),
            Ok(b) => panic!("accepted {b:?}; expected `{expect}`"),
        }
    }

    #[test]
    fn a_binding_names_each_table_and_column_once_in_a_form_the_tool_reads() {
        let ok = binding(one("[Orders$]", "orders")).unwrap();
        assert_eq!(ok.delta_tables(), ["orders"]);
        assert!(binding(one("[dbo].[Orders]", "orders")).is_ok());

        refused(one("Orders", "orders"), "is not a table name");
        refused(one("[Orders]", "1orders"), "is not a lakehouse table name");
        assert!(binding(one("[Orders]", "dbo.orders")).is_ok());
        for bad in ["a.b.c", ".orders", "dbo.", "dbo.1x", "dbo/orders"] {
            refused(one("[Orders]", bad), "is not a lakehouse table name");
        }
        let mut v = one("[Orders]", "a.b__c");
        let mut other = v["dataSources"][0]["tables"][0].clone();
        other["source"] = "[Returns]".into();
        other["deltaTable"] = "a__b.c".into();
        v["dataSources"][0]["tables"]
            .as_array_mut()
            .unwrap()
            .push(other);
        refused(
            v,
            "deltaTables `a.b__c` and `a__b.c` would both be read as `a__b__c`",
        );
        let mut v = one("[Orders]", "orders");
        v["schemaVersion"] = 2.into();
        refused(v, "schemaVersion is 2");
        let mut v = one("[Orders]", "orders");
        v["bindingId"] = "B 1".into();
        refused(v, "is not an id");
        let mut v = one("[Orders]", "orders");
        v["dataSources"] = serde_json::json!([]);
        refused(v, "binds no data source");
        let mut v = one("[Orders]", "orders");
        let source = v["dataSources"][0].clone();
        v["dataSources"] = serde_json::json!([source.clone(), source]);
        refused(v, "is bound twice");
        let mut v = one("[Orders]", "orders");
        let table = v["dataSources"][0]["tables"][0].clone();
        let mut other = table.clone();
        other["source"] = "[Returns]".into();
        v["dataSources"][0]["tables"] = serde_json::json!([table, other]);
        refused(v, "stands for two sources");
        let mut v = one("[Orders]", "orders");
        v["dataSources"][0]["tables"][0]["columns"] = serde_json::json!({"": "sales"});
        refused(v, "maps an empty column name");
        let mut v = one("[Orders]", "orders");
        v["extra"] = true.into();
        assert!(binding(v).is_err(), "an unknown field is refused");
    }

    #[test]
    fn the_key_changes_with_the_binding_and_each_tables_version() {
        let b = binding(one("[Orders]", "orders")).unwrap();
        let version = |v: u64| rfm_fabric::bind::TableVersion::new("orders", v, None);
        let key = b.input_key(&[], &[version(3)]);
        assert_eq!(key, b.input_key(&[], &[version(3)]));
        assert_ne!(key, b.input_key(&[], &[version(4)]));
        let other = binding(one("[Orders]", "orders_v2")).unwrap();
        assert_ne!(key, other.input_key(&[], &[version(3)]));
    }

    #[test]
    fn a_run_checks_the_form_of_a_binding_built_without_reading_a_file() {
        let mut b = binding(one("[Orders]", "orders")).unwrap();
        assert!(b.check_for_run("b1").is_ok());
        assert!(
            b.check_for_run("b2")
                .unwrap_err()
                .to_string()
                .contains("is not the binding id")
        );
        b.data_sources[0].tables[0].delta_table = "x/../../y".to_owned();
        let error = b.check_for_run("b1").unwrap_err().to_string();
        assert!(error.contains("is not a lakehouse table name"), "{error}");
    }

    #[test]
    fn a_staging_id_is_one_kind_of_copy() {
        assert!(copy_kind("s1", true, "Files/rfm/staging/s1/g0.json", false).is_ok());
        let error = copy_kind("s1", true, "Files/rfm/staging/s1/g0.json", true)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("is already a staged copy of the extracts")
                && error.contains("a binding needs an id of its own"),
            "{error}"
        );
        let error = copy_kind("s1", false, "Files/rfm/bindings/s1/bind.json", true)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("is already a binding")
                && error.contains("a staged copy needs an id of its own"),
            "{error}"
        );
    }

    #[test]
    fn types_agree_only_on_the_same_kind_of_value() {
        for (tableau, delta) in [
            ("string", "string"),
            ("integer", "long"),
            ("integer", "int"),
            ("real", "double"),
            ("real", "decimal(18,2)"),
            ("date", "date"),
            ("datetime", "timestamp"),
            ("boolean", "boolean"),
        ] {
            assert!(types_agree(tableau, delta), "{tableau} and {delta}");
        }
        for (tableau, delta) in [
            ("real", "long"),
            ("integer", "double"),
            ("date", "timestamp"),
            ("datetime", "date"),
            ("datetime", "timestamp_ntz"),
            ("string", "binary"),
            ("spatial", "binary"),
        ] {
            assert!(!types_agree(tableau, delta), "{tableau} and {delta}");
        }
    }
}
