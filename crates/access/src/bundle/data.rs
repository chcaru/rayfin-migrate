//! Write and verify a SQL database project for the tables of an Access export.

mod calculated;
mod literals;
pub(super) mod plan;
mod proof;
mod read;
pub(super) mod sql;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write as _};
use std::path::Path;

use rfm_ir::{DiagnosticCode, Severity};
use serde::Serialize;

use crate::codes;

use super::{
    Field, FindingDetail, Index, Limits, ObjectKind, ReadFailureObject, Relationship, RowSource,
    Table, TableId, ValueType, inspect, visit_rows,
};

pub(super) use literals::{ValueError, encode_literal};
use plan::TablePlan;
use proof::{Difference, Proof};
pub(super) use read::decode_literal;

const SCRIPT: &str = "Script.PostDeployment.sql";

/// Why an Access export could not be written or proved.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Bundle verification failed.
    #[error(transparent)]
    Bundle(#[from] super::Error),
    /// The package and engine inventories disagree.
    #[error("ACC0806: the Access inventories disagree")]
    DifferentInventory,
    /// The bundle changed while the project was being written or checked.
    #[error("the bundle changed during the operation")]
    ChangedBundle,
    /// A target already exists and is not an ordinary, empty directory.
    #[error("the project output must not exist or must be an empty directory")]
    OutputExists,
    /// The written script contains an unrecognized statement or literal.
    #[error("ACC0710: the written script could not be read at line {line}")]
    Script {
        /// One-based script line.
        line: u64,
    },
    /// A project file or directory could not be opened, read, written or published.
    #[error("project file operation failed: {0}")]
    Io(io::ErrorKind),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Report of an attempted project write. The full report is as sensitive as the database.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Whether a verified project was published.
    pub published: bool,
    /// Counts and codes without names or values.
    pub counts: Counts,
    tables: Vec<TableReport>,
    undescribed_tables: Vec<UndescribedTable>,
    relationships: Vec<Relationship>,
    links: Vec<String>,
    differences: Vec<Difference>,
}

/// Counts safe to print without object names, values, or keys.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    published: bool,
    carried: usize,
    refused: usize,
    undescribed_tables: usize,
    rows: u64,
    rows_proved: u64,
    by_code: BTreeMap<DiagnosticCode, usize>,
    indexes: usize,
    relationship_indexes: usize,
    defaults: usize,
    validation_rules: usize,
    text_disallowing_empty: usize,
    automatic_guids: usize,
    relationships: usize,
    links: usize,
    files: usize,
    bytes: u64,
}

#[derive(Debug, Serialize)]
struct UndescribedTable {
    name: String,
    code: DiagnosticCode,
    severity: Severity,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TableReport {
    name: String,
    id: TableId,
    #[serde(skip_serializing_if = "Option::is_none")]
    hidden: Option<bool>,
    carried: bool,
    reasons: Vec<Reason>,
    rows: u64,
    rows_proved: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    left_behind: Option<LeftBehind>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Reason {
    code: DiagnosticCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LeftBehind {
    indexes: Vec<Index>,
    defaults: Vec<String>,
    field_validation_rules: Vec<String>,
    table_validation_rule: bool,
    text_disallowing_empty: Vec<String>,
    automatic_guids: Vec<String>,
}

impl LeftBehind {
    fn from_table(table: &Table) -> Self {
        let fields = |predicate: fn(&Field) -> bool| {
            table
                .fields
                .iter()
                .filter(|f| predicate(f))
                .map(|f| f.name.clone())
                .collect()
        };
        Self {
            indexes: table
                .indexes
                .iter()
                .filter(|i| !i.primary)
                .cloned()
                .collect(),
            defaults: fields(|f| f.default_value.is_some()),
            field_validation_rules: fields(|f| f.validation_rule.is_some()),
            table_validation_rule: table.validation_rule.is_some(),
            text_disallowing_empty: fields(|f| {
                matches!(f.value_type, Some(ValueType::Text | ValueType::LongText))
                    && !f.allow_zero_length
                    && f.expression.is_none()
            }),
            automatic_guids: fields(|f| f.value_type == Some(ValueType::Guid) && f.auto_number),
        }
    }

    fn count_into(&self, counts: &mut Counts) {
        counts.indexes += self.indexes.len();
        counts.relationship_indexes += self.indexes.iter().filter(|i| i.foreign).count();
        counts.defaults += self.defaults.len();
        counts.validation_rules +=
            self.field_validation_rules.len() + usize::from(self.table_validation_rule);
        counts.text_disallowing_empty += self.text_disallowing_empty.len();
        counts.automatic_guids += self.automatic_guids.len();
    }
}

/// Writes an offline SQL database project and proves the rows in its load script before making
/// it visible.
///
/// # Errors
///
/// Returns [`Error`] for an invalid or disagreeing bundle, an invalid output location,
/// or a failed file operation. Unwritable or undescribed tables and row proof differences are
/// reported in the result. A project with no carried table, an undescribed table, or a failed
/// proof is not published.
pub fn write_project(bundle: impl AsRef<Path>, out: impl AsRef<Path>) -> Result<Report, Error> {
    write_project_with(bundle.as_ref(), out.as_ref(), |_| {})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadBoundary {
    Spool,
    Proof,
}

fn write_project_with(
    bundle: &Path,
    out: &Path,
    mut before_read: impl FnMut(ReadBoundary),
) -> Result<Report, Error> {
    check_out(out)?;
    let inspected = inspect(bundle)?;
    if inspected.differs {
        return Err(Error::DifferentInventory);
    }
    let oracle = &inspected.bundle.oracle;
    let undescribed_tables: Vec<_> = oracle
        .findings
        .iter()
        .filter_map(|finding| match &finding.detail {
            FindingDetail::ReadFailed {
                object:
                    ReadFailureObject::Description {
                        name,
                        object_kind: ObjectKind::Table,
                    },
                ..
            } => Some(name),
            _ => None,
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|name| UndescribedTable {
            name: name.clone(),
            code: codes::ENGINE_READ_FAILED,
            severity: Severity::Warning,
        })
        .collect();
    let mut plans = plan::plan(oracle);
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".access-data-")
        .tempdir_in(parent)?;
    let mut spool = Spool {
        root: stage.path(),
        current: None,
    };
    let mut result = Ok(());
    before_read(ReadBoundary::Spool);
    let visited = visit_rows(bundle, &Limits::default(), |source, row| {
        if result.is_ok()
            && let RowSource::Table { table, .. } = source
            && let Some(plan) = plans.get_mut(&table.id)
            && let Some(literals) = plan.literals(row)
        {
            result = spool.insert(plan, &literals);
        }
    })?;
    if visited.oracle != *oracle {
        return Err(Error::ChangedBundle);
    }
    result?;
    spool.close()?;
    let project = stage.path().join("project");
    let mut counts = Counts {
        undescribed_tables: undescribed_tables.len(),
        relationships: oracle.relationships.len(),
        links: oracle.links.len(),
        ..Counts::default()
    };
    if !undescribed_tables.is_empty() {
        counts
            .by_code
            .insert(codes::ENGINE_READ_FAILED, undescribed_tables.len());
    }
    let (published, proof) = if plans.values().any(|plan| plan.reasons.is_empty()) {
        emit(&project, stage.path(), &plans, &mut counts)?;
        before_read(ReadBoundary::Proof);
        let proof = proof::prove(bundle, &project.join(SCRIPT), oracle, &plans)?;
        if proof.differences.is_empty() && undescribed_tables.is_empty() {
            publish(&project, out)?;
            (true, proof)
        } else {
            counts.files = 0;
            counts.bytes = 0;
            (false, proof)
        }
    } else {
        (false, Proof::default())
    };
    counts.published = published;
    let tables = plans
        .values()
        .map(|plan| {
            let table = plan.table;
            let mut reasons: Vec<_> = plan
                .reasons
                .iter()
                .map(|(code, field)| Reason {
                    code: code.clone(),
                    field: field.map(|i| table.fields[i].name.clone()),
                })
                .collect();
            if proof.differences.iter().any(|diff| diff.table == table.id) {
                reasons.push(Reason {
                    code: codes::SQL_ROW_PROOF,
                    field: None,
                });
            }
            let carried = reasons.is_empty();
            let rows = table.rows.as_ref().map_or(0, |r| r.count);
            let rows_proved = proof
                .rows_proved
                .get(&table.id)
                .copied()
                .unwrap_or_default();
            let left_behind = carried.then(|| LeftBehind::from_table(table));
            if let Some(left_behind) = &left_behind {
                left_behind.count_into(&mut counts);
            }
            for reason in &reasons {
                *counts.by_code.entry(reason.code.clone()).or_default() += 1;
            }
            counts.carried += usize::from(carried);
            counts.refused += usize::from(!carried);
            counts.rows += rows;
            counts.rows_proved += rows_proved;
            TableReport {
                name: table.name.clone(),
                id: table.id,
                hidden: table.hidden,
                carried,
                reasons,
                rows,
                rows_proved,
                left_behind,
            }
        })
        .collect();
    Ok(Report {
        published,
        counts,
        tables,
        undescribed_tables,
        differences: proof.differences,
        relationships: oracle.relationships.clone(),
        links: oracle.links.iter().map(|link| link.name.clone()).collect(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test setup must succeed")]
mod boundary_tests {
    use super::super::Oracle;
    use super::*;
    use rfm_testkit::Fixture;
    use rfm_testkit::access::bundle;

    fn changed_bundle_is_not_published(boundary: ReadBoundary) {
        let source = bundle("synthetic1");
        let workspace = Fixture::new("sentinel", b"");
        let out = workspace.dir().join("project");
        let report = write_project_with(source.dir(), &out, |current| {
            if current == boundary {
                let path = source.dir().join("oracle").join("oracle.json");
                let mut oracle: Oracle = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                oracle.database.bytes += 1;
                fs::write(&path, serde_json::to_string_pretty(&oracle).unwrap() + "\n").unwrap();
                assert!(!inspect(source.dir()).unwrap().differs);
            }
        });
        assert!(
            matches!(report, Err(Error::ChangedBundle)),
            "changed bundle must be refused"
        );
        assert!(!out.exists());
        assert_eq!(fs::read_dir(workspace.dir()).unwrap().count(), 1);
    }

    #[test]
    fn data_refuses_bundle_changed_before_spooling() {
        changed_bundle_is_not_published(ReadBoundary::Spool);
    }

    #[test]
    fn data_refuses_bundle_changed_before_proving() {
        changed_bundle_is_not_published(ReadBoundary::Proof);
    }
}

/// Proves an existing SQL project's written rows against a bundle's exported table hashes.
/// The presence of a table file identifies the tables included in the project. This reads
/// the load script; it does not execute SQL or judge the DDL and hash views.
///
/// # Errors
///
/// Returns [`Error`] if the bundle cannot be verified or the script cannot be parsed.
/// Well-formed rows that differ are reported in [`Proof::differences`].
#[cfg(test)]
pub(super) fn verify_project(
    bundle: impl AsRef<Path>,
    project: impl AsRef<Path>,
) -> Result<Proof, Error> {
    let (bundle, project) = (bundle.as_ref(), project.as_ref());
    let inspected = inspect(bundle)?;
    if inspected.differs {
        return Err(Error::DifferentInventory);
    }
    let oracle = &inspected.bundle.oracle;
    let mut plans = plan::plan(oracle);
    for (id, plan) in &mut plans {
        match fs::symlink_metadata(project.join("Tables").join(format!("{id}.sql"))) {
            Ok(metadata) if metadata.is_file() && plan.reasons.is_empty() => {}
            Ok(_) => return Err(Error::Script { line: 0 }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                plan.reasons.insert((codes::SQL_NO_ROWS, None));
            }
            Err(error) => return Err(error.into()),
        }
    }
    proof::prove(bundle, &project.join(SCRIPT), oracle, &plans)
}

struct Spool<'a> {
    root: &'a Path,
    current: Option<(TableId, BufWriter<File>, String)>,
}

impl Spool<'_> {
    fn close(&mut self) -> io::Result<()> {
        if let Some((_, mut file, _)) = self.current.take() {
            file.flush()?;
        }
        Ok(())
    }

    fn insert(&mut self, plan: &TablePlan<'_>, literals: &[String]) -> io::Result<()> {
        let id = plan.table.id;
        if self
            .current
            .as_ref()
            .is_none_or(|(current, _, _)| *current != id)
        {
            self.close()?;
            let file = File::create_new(self.root.join(id.to_string()))?;
            self.current = Some((id, BufWriter::new(file), sql::insert_prefix(plan)));
        }
        if let Some((_, file, prefix)) = &mut self.current {
            file.write_all(prefix.as_bytes())?;
            for (i, literal) in literals.iter().enumerate() {
                if i > 0 {
                    file.write_all(b", ")?;
                }
                file.write_all(literal.as_bytes())?;
            }
            file.write_all(b");\n")?;
        }
        Ok(())
    }
}

fn emit(
    project: &Path,
    spool: &Path,
    plans: &BTreeMap<TableId, TablePlan<'_>>,
    counts: &mut Counts,
) -> io::Result<()> {
    let tables = project.join("Tables");
    let check = project.join("Check");
    fs::create_dir(project)?;
    fs::create_dir(&tables)?;
    fs::create_dir(&check)?;
    fs::write(project.join("database.sqlproj"), sql::PROJECT)?;
    const SCHEMA: &str = "CREATE SCHEMA [rfm_check];\n";
    fs::write(check.join("schema.sql"), SCHEMA)?;
    counts.files = 3;
    counts.bytes = (sql::PROJECT.len() + SCHEMA.len()) as u64;
    let mut script = BufWriter::new(File::create_new(project.join(SCRIPT))?);
    writeln!(
        script,
        "SET NOCOUNT ON;\nSET XACT_ABORT ON;\nBEGIN TRANSACTION;"
    )?;
    for plan in plans.values().filter(|p| p.reasons.is_empty()) {
        let id = plan.table.id;
        let name = format!("{id}.sql");
        let mut definition = File::create_new(tables.join(&name))?;
        sql::definition(&mut definition, plan)?;
        let mut view = File::create_new(check.join(&name))?;
        sql::view(&mut view, plan)?;
        counts.files += 2;
        counts.bytes += definition.metadata()?.len() + view.metadata()?.len();
        if plan.table.rows.as_ref().is_some_and(|r| r.count > 0) {
            let table = sql::identifier(&plan.table.name);
            writeln!(script, "IF NOT EXISTS (SELECT 1 FROM [dbo].{table})\nBEGIN")?;
            let identity = plan.kinds.contains(&Some(SqlType::Identity));
            if identity {
                writeln!(script, "    SET IDENTITY_INSERT [dbo].{table} ON;")?;
            }
            io::copy(&mut File::open(spool.join(id.to_string()))?, &mut script)?;
            if identity {
                writeln!(script, "    SET IDENTITY_INSERT [dbo].{table} OFF;")?;
            }
            writeln!(script, "END;")?;
        }
    }
    writeln!(script, "COMMIT TRANSACTION;")?;
    script.flush()?;
    counts.bytes += script.get_ref().metadata()?.len();
    Ok(())
}

fn check_out(out: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(out) {
        Ok(metadata) if metadata.is_dir() && !super::input::is_link(&metadata) => {
            if fs::read_dir(out)?.next().is_some() {
                return Err(Error::OutputExists);
            }
            Ok(true)
        }
        Ok(_) => Err(Error::OutputExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn publish(project: &Path, out: &Path) -> Result<(), Error> {
    let exists = check_out(out)?;
    #[cfg(windows)]
    if exists {
        // Windows cannot rename over an empty directory. Removal fails if a file arrived.
        fs::remove_dir(out)?;
        if let Err(error) = fs::rename(project, out) {
            let _ = fs::create_dir(out);
            return Err(error.into());
        }
        return Ok(());
    }
    #[cfg(not(windows))]
    let _ = exists;
    fs::rename(project, out)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SqlType {
    Bit,
    TinyInt,
    SmallInt,
    Int,
    Identity,
    BigInt,
    Real,
    Float,
    Decimal { precision: u32, scale: u32 },
    Date,
    ShortText(u32),
    LongText,
    Guid,
    Ole,
}

impl SqlType {
    pub(super) fn for_field(field: &Field) -> Option<Self> {
        let value_type = field.value_type?;
        if field.auto_number && !matches!(value_type, ValueType::LongInteger | ValueType::Guid) {
            return None;
        }
        Some(match value_type {
            ValueType::YesNo => Self::Bit,
            ValueType::Byte => Self::TinyInt,
            ValueType::Integer => Self::SmallInt,
            ValueType::LongInteger if field.auto_number => Self::Identity,
            ValueType::LongInteger => Self::Int,
            ValueType::LargeNumber => Self::BigInt,
            ValueType::Single => Self::Real,
            ValueType::Double => Self::Float,
            ValueType::Currency => Self::Decimal {
                precision: 19,
                scale: 4,
            },
            ValueType::Decimal => {
                let (precision, scale) = (field.precision?, field.scale?);
                if !(1..=28).contains(&precision) || scale > precision {
                    return None;
                }
                Self::Decimal { precision, scale }
            }
            ValueType::DateTime => Self::Date,
            ValueType::Text if (1..=4000).contains(&field.size) => Self::ShortText(field.size),
            ValueType::LongText => Self::LongText,
            ValueType::Guid => Self::Guid,
            ValueType::OleObject => Self::Ole,
            ValueType::Text | ValueType::Binary | ValueType::VarBinary => return None,
        })
    }

    fn key_bytes(self) -> Option<u32> {
        Some(match self {
            Self::Bit | Self::TinyInt => 1,
            Self::SmallInt => 2,
            Self::Int | Self::Identity | Self::Real => 4,
            Self::BigInt | Self::Float => 8,
            Self::Decimal {
                precision: 1..=9, ..
            } => 5,
            Self::Decimal {
                precision: 10..=19, ..
            } => 9,
            Self::Decimal { .. } => 13,
            Self::Date => 7,
            Self::ShortText(n) => 2 * n,
            Self::Guid => 16,
            Self::LongText | Self::Ole => return None,
        })
    }
}

impl fmt::Display for SqlType {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Bit => "bit",
            Self::TinyInt => "tinyint",
            Self::SmallInt => "smallint",
            Self::Int => "int",
            Self::Identity => "int IDENTITY(1,1)",
            Self::BigInt => "bigint",
            Self::Real => "real",
            Self::Float => "float",
            Self::Decimal { precision, scale } => {
                return write!(out, "decimal({precision},{scale})");
            }
            Self::Date => "datetime2(3)",
            Self::ShortText(n) => return write!(out, "nvarchar({n})"),
            Self::LongText => "nvarchar(max)",
            Self::Guid => "uniqueidentifier",
            Self::Ole => "varbinary(max)",
        })
    }
}
