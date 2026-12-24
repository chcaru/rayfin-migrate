//! Write and verify a SQL database project for the tables of an Access export.

mod calculated;
mod child_sql;
pub mod datasheet;
mod literals;
pub(super) mod plan;
mod proof;
mod query;
mod query_proof;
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
    Table, TableId, ValueType, inspect_for_data, visit_payload,
};

use child_sql::{Child, ParentKeys};
pub(super) use literals::{ValueError, encode_literal};
use plan::TablePlan;
use proof::{Difference, Proof};
pub use query_proof::query_hashes;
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
    /// Proof occurrence accounting overflowed.
    #[error("row proof occurrence count overflowed")]
    OccurrenceOverflow,
    /// The query hash request did not identify only recorded results.
    #[error("the query hash request needs recorded results for all requested IDs")]
    MissingQueryResult,
    /// The fixture datasheet could not be written.
    #[error("{0}: {1}")]
    Datasheet(DiagnosticCode, &'static str),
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    queries: Vec<query::QueryReport>,
}

impl Report {
    /// True if the query proof failed and the project staged for the table proof
    /// was published without re-proving it.
    pub fn query_proof_failed(&self) -> bool {
        self.counts.by_code.contains_key(&codes::SQL_QUERY_PROOF)
    }

    /// The fixed, counts-only diagnostic cause when the query proof failed.
    pub fn query_proof_failure(&self) -> Option<&'static str> {
        self.queries
            .iter()
            .flat_map(|query| &query.reasons)
            .find(|reason| {
                reason.code == codes::SQL_QUERY_PROOF && reason.cause != "withheldAfterQueryProof"
            })
            .map(|reason| reason.cause)
    }

    /// Fields refused because the bundle records counts, not files.
    pub fn count_only_attachment_fields(&self) -> impl Iterator<Item = (TableId, &str)> {
        self.tables.iter().flat_map(|table| {
            table.reasons.iter().filter_map(|reason| {
                matches!(
                    reason.attachment_refusal,
                    Some(child_sql::AttachmentRefusal::CountOnlyBundle)
                )
                .then_some(reason.field.as_deref())
                .flatten()
                .map(|field| (table.id, field))
            })
        })
    }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    attachment_rows_proved: Option<u64>,
    #[serde(skip_serializing_if = "is_zero")]
    required_attachments: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    query_counts: Option<BTreeMap<&'static str, u64>>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<ChildReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    left_behind: Option<LeftBehind>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildReport {
    name: String,
    field: String,
    id: String,
    rows_proved: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Reason {
    code: DiagnosticCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attachment_failure: Option<super::AttachmentFailure>,
    #[serde(skip_serializing_if = "legacy_attachment_reason")]
    attachment_refusal: Option<child_sql::AttachmentRefusal>,
}

// Keep version 1 reports byte-identical; the CLI explains count-only refusals on stderr.
fn legacy_attachment_reason(refusal: &Option<child_sql::AttachmentRefusal>) -> bool {
    matches!(
        refusal,
        None | Some(child_sql::AttachmentRefusal::CountOnlyBundle)
    )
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    required_attachments: Vec<String>,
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
            required_attachments: fields(|f| f.type_code == 101 && f.required),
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
        counts.required_attachments += self.required_attachments.len() as u64;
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
/// table proof is not published. A failed query proof withholds all query views and publishes
/// the tables, child tables and load script staged for the table proof without re-proving them.
pub fn write_project(bundle: impl AsRef<Path>, out: impl AsRef<Path>) -> Result<Report, Error> {
    write_project_with(bundle.as_ref(), out.as_ref(), |_, _| {})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadBoundary {
    Spool,
    Proof,
    Queries,
}

fn write_project_with(
    bundle: &Path,
    out: &Path,
    before_read: impl FnMut(ReadBoundary, &Path),
) -> Result<Report, Error> {
    write_project_and_page(bundle, out, before_read, None)
}

fn write_project_and_page(
    bundle: &Path,
    out: &Path,
    mut before_read: impl FnMut(ReadBoundary, &Path),
    page: Option<datasheet::Request<'_>>,
) -> Result<Report, Error> {
    check_out(out)?;
    let inspected = inspect_for_data(bundle)?;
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
    let mut keys_result = Ok(());
    let mut keys = BTreeMap::<TableId, ParentKeys>::new();
    before_read(ReadBoundary::Spool, stage.path());
    let mut visited = visit_payload(bundle, &Limits::default(), true, |source, row, budget| {
        if result.is_ok()
            && keys_result.is_ok()
            && let RowSource::Table { table, .. } = source
            && let Some(plan) = plans.get_mut(&table.id)
        {
            if plan
                .reasons
                .iter()
                .all(|(code, _)| *code == codes::SQL_COMPLEX_FIELD)
                && table.fields.iter().any(|f| f.type_code == 101)
            {
                keys_result = keys.entry(table.id).or_default().record(plan, row, budget);
            }
            if let Some(literals) = plan.literals(row) {
                result = spool.insert(plan, &literals);
            }
        }
    })?;
    if visited.oracle != *oracle {
        return Err(Error::ChangedBundle);
    }
    result?;
    keys_result?;
    spool.close()?;
    let children = child_sql::prepare(oracle, &mut visited, &mut plans, &keys);
    drop((visited, keys));
    let project = stage.path().join("project");
    let budget = super::bundle_budget(bundle);
    let (views, mut queries) = query::admit_at(&inspected.bundle, &plans, &budget, stage.path());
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
        emit(&project, stage.path(), &plans, &children, &mut counts)?;
        before_read(ReadBoundary::Proof, &project);
        let proof = proof::prove(bundle, &project.join(SCRIPT), oracle, &plans, &children)?;
        if proof.differences.is_empty() && undescribed_tables.is_empty() {
            if !views.is_empty() {
                let checked =
                    query_proof::emit(&project, &views, &plans, &children).and_then(|()| {
                        before_read(ReadBoundary::Queries, &project);
                        query_proof::prove(
                            bundle, &project, oracle, &views, &plans, &children, &budget,
                        )
                    });
                if matches!(&checked, Ok(failed) if failed.is_empty()) {
                    for entry in &mut queries {
                        if let Some(view) = entry.id.and_then(|id| views.get(&id)) {
                            entry.state = if entry.rows == 0 {
                                "schemaOnly"
                            } else {
                                "offlineMatched"
                            };
                            entry.live = Some("pending");
                            for path in [
                                format!("Views/{}.sql", view.query.id),
                                format!("Check/{}.sql", view.query.id),
                            ] {
                                counts.bytes += fs::metadata(project.join(path))?.len();
                            }
                            counts.files += 2;
                        }
                    }
                    counts.files += 1;
                    counts.bytes += fs::metadata(project.join("Views/schema.sql"))?.len()
                        + fs::metadata(project.join("database.sqlproj"))?.len()
                        - sql::PROJECT.len() as u64;
                } else {
                    for entry in &mut queries {
                        if let Some(id) = entry.id.filter(|id| views.contains_key(id)) {
                            let cause = match &checked {
                                Ok(failed) if failed.contains(&id) => "queryProof",
                                Ok(_) => "withheldAfterQueryProof",
                                Err(error) => query_proof::failure_cause(error),
                            };
                            entry.withhold(query::Issue::new(codes::SQL_QUERY_PROOF, cause));
                        }
                    }
                    query_proof::withhold(&project)?;
                }
            }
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
    if !published {
        for entry in queries
            .iter_mut()
            .filter(|q| q.source.is_some() || !q.columns.is_empty())
        {
            entry.withhold(query::Issue::new(
                codes::SQL_QUERY_SOURCE,
                "tablesNotPublished",
            ));
        }
    }
    if !queries.is_empty() {
        let mut totals = BTreeMap::<_, u64>::new();
        for entry in &queries {
            *totals.entry(entry.state).or_default() += 1;
            *totals.entry("rowsProved").or_default() += entry.rows;
            *totals.entry("livePending").or_default() += u64::from(entry.live.is_some());
            for reason in &entry.reasons {
                *counts.by_code.entry(reason.code.clone()).or_default() += 1;
                *totals.entry(reason.cause).or_default() += 1;
            }
        }
        for finding in &oracle.findings {
            if let FindingDetail::SystemObjectsSkipped { count } = finding.detail {
                let total = totals.entry("systemObjectsSkipped").or_default();
                *total = total.saturating_add(count);
            }
        }
        counts.query_counts = Some(totals);
    }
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
                    attachment_failure: field
                        .and_then(|i| table.fields[i].complex.as_ref())
                        .and_then(|complex| complex.attachment_failure),
                    attachment_refusal: (*code == codes::SQL_COMPLEX_FIELD)
                        .then(|| {
                            field
                                .and_then(|i| plan.attachment_refusals.get(&i))
                                .cloned()
                        })
                        .flatten(),
                })
                .collect();
            let proof_fields = proof
                .differences
                .iter()
                .filter(|diff| diff.table == table.id)
                .map(|diff| diff.field.as_deref())
                .collect::<BTreeSet<_>>();
            for field in proof_fields {
                reasons.push(Reason {
                    code: codes::SQL_ROW_PROOF,
                    field: field.map(str::to_owned),
                    attachment_failure: None,
                    attachment_refusal: None,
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
            let mut ordered_children: Vec<_> = children
                .values()
                .filter(|child| child.table == table.id)
                .collect();
            ordered_children.sort_by_key(|child| child.ordinal);
            let attachments = ordered_children
                .into_iter()
                .map(|child| ChildReport {
                    name: child.name.clone(),
                    field: child.field.clone(),
                    id: child.id.clone(),
                    rows_proved: proof
                        .child_rows
                        .get(child.name.as_str())
                        .copied()
                        .unwrap_or_default(),
                })
                .collect::<Vec<_>>();
            if !attachments.is_empty() {
                *counts.attachment_rows_proved.get_or_insert(0) += attachments
                    .iter()
                    .map(|report| report.rows_proved)
                    .sum::<u64>();
            }
            TableReport {
                name: table.name.clone(),
                id: table.id,
                hidden: table.hidden,
                carried,
                reasons,
                rows,
                rows_proved,
                attachments,
                left_behind,
            }
        })
        .collect();
    if let Some(page) = page {
        if !proof.differences.is_empty() {
            return Err(Error::Datasheet(
                codes::SQL_ROW_PROOF,
                "the written rows differ from the export",
            ));
        }
        if counts.by_code.contains_key(&codes::SQL_QUERY_PROOF) {
            return Err(Error::Datasheet(
                codes::SQL_QUERY_PROOF,
                "the export's query proof failed",
            ));
        }
        page.emit(
            bundle,
            &inspected.bundle,
            &plans,
            published.then_some(&proof),
        )?;
    }
    Ok(Report {
        published,
        counts,
        tables,
        undescribed_tables,
        differences: proof.differences,
        queries,
        relationships: oracle.relationships.clone(),
        links: oracle.links.iter().map(|link| link.name.clone()).collect(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test setup must succeed")]
mod boundary_tests {
    use super::super::{Oracle, inspect};
    use super::*;
    use rfm_testkit::Fixture;
    use rfm_testkit::access::bundle;

    #[test]
    fn narrow_table_with_100000_rows_is_carried() {
        use super::super::{Cell, Sha256Digest, rows::hash_row};
        use std::fmt::Write as _;

        let source = bundle("synthetic6");
        let root = source.dir().join("oracle");
        let mut oracle = super::super::open(source.dir()).unwrap().oracle;
        let count = 100_000;
        let mut bag: Vec<_> = (1..=count)
            .map(|n| {
                let id = n.to_string();
                let hash = hash_row(&[
                    Cell::Text(id.encode_utf16().collect()),
                    Cell::Null,
                    Cell::Null,
                ]);
                (hash, id)
            })
            .collect();
        bag.sort_unstable();
        let (mut rows, mut hashes) = (String::new(), String::new());
        for (hash, id) in bag {
            writeln!(rows, "{id}\t\\N\t\\N").unwrap();
            writeln!(hashes, "{hash}").unwrap();
        }
        let index = oracle.tables[0].rows.as_mut().unwrap();
        index.count = count;
        index.sha256 = Sha256Digest::of(rows.as_bytes());
        index.hashes_sha256 = Sha256Digest::of(hashes.as_bytes());
        fs::write(root.join(&index.file), rows).unwrap();
        fs::write(root.join(&index.file).with_extension("hashes"), hashes).unwrap();
        fs::write(
            root.join("oracle.json"),
            serde_json::to_string_pretty(&oracle).unwrap() + "\n",
        )
        .unwrap();

        let out = Fixture::new("sentinel", b"");
        let report = write_project(source.dir(), out.dir().join("project")).unwrap();
        assert!(report.published);
        assert_eq!(report.counts.rows_proved, count);
    }

    #[test]
    fn attachment_proof_detects_an_occurrence_dropped_during_planning() {
        let fixture = bundle("attachments");
        let output = Fixture::new("sentinel", b"");
        let project = output.dir().join("project");
        assert!(write_project(fixture.dir(), &project).unwrap().published);
        let oracle = super::super::open(fixture.dir()).unwrap().oracle;
        let mut plans = plan::plan(&oracle);
        let mut keys = BTreeMap::<TableId, ParentKeys>::new();
        let mut read = visit_payload(
            fixture.dir(),
            &Limits::default(),
            true,
            |source, row, budget| {
                if let RowSource::Table { table, .. } = source {
                    keys.entry(table.id)
                        .or_default()
                        .record(&plans[&table.id], row, budget)
                        .unwrap();
                }
            },
        )
        .unwrap();
        let mut children = child_sql::prepare(&oracle, &mut read, &mut plans, &keys);
        let child = children.get_mut("Documents__Files__attachments").unwrap();
        child.rows.pop().unwrap();

        let script = project.join(SCRIPT);
        let text = fs::read_to_string(&script).unwrap();
        let mut lines = text.lines().collect::<Vec<_>>();
        let dropped = lines
            .iter()
            .rposition(|line| {
                line.starts_with("    INSERT INTO [dbo].[Documents__Files__attachments]")
            })
            .unwrap();
        lines.remove(dropped);
        fs::write(&script, lines.join("\n") + "\n").unwrap();

        let checked = proof::prove(fixture.dir(), &script, &oracle, &plans, &children).unwrap();
        assert_eq!(
            checked.differences.len(),
            1,
            "an omitted occurrence must fail the proof"
        );
        assert_eq!(checked.differences[0].field.as_deref(), Some("Files"));
        assert_eq!(
            serde_json::to_value(&checked.differences[0]).unwrap()["missing"],
            1
        );
    }

    #[test]
    fn required_attachment_rules_are_named_and_counted() {
        let source = bundle("attachments");
        let mut oracle = super::super::open(source.dir()).unwrap().oracle;
        oracle.tables[0].fields[2].required = true;
        let leftovers = LeftBehind::from_table(&oracle.tables[0]);
        let mut counts = Counts::default();
        leftovers.count_into(&mut counts);
        assert_eq!(
            serde_json::to_value(leftovers).unwrap()["requiredAttachments"],
            serde_json::json!(["Files"])
        );
        assert_eq!(
            serde_json::to_value(counts).unwrap()["requiredAttachments"],
            1
        );
    }

    fn changed_bundle_is_not_published(boundary: ReadBoundary) {
        let source = bundle("synthetic1");
        let workspace = Fixture::new("sentinel", b"");
        let out = workspace.dir().join("project");
        let report = write_project_with(source.dir(), &out, |current, _| {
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

    #[test]
    fn query_proof_checks_staged_projection_and_withholds_all_views() {
        use std::fs::FileTimes;
        use std::time::{Duration, SystemTime};

        let bundle = bundle("synthetic3");
        let output = Fixture::new("sentinel", b"");
        let good = output.dir().join("good");
        assert!(write_project(bundle.dir(), &good).unwrap().published);
        assert_eq!(
            fs::read_to_string(good.join("Views").join("q0001.sql")).unwrap(),
            "CREATE VIEW [rfm_query].[It's mine] AS\nSELECT s.[Order ID] AS [Order ID], s.[Unit Price] AS [Unit Price] FROM [dbo].[Order Details] AS s;\n"
        );
        let marker = SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800);
        for (mutation, cause) in [
            ("projection", "queryProof"),
            ("build", "queryProofUnreadable"),
            ("unexpected view", "queryProofUnreadable"),
            ("missing view", "queryProofUnreadable"),
        ] {
            let out = output.dir().join(mutation);
            let report = write_project_with(bundle.dir(), &out, |boundary, project| {
                if boundary != ReadBoundary::Queries {
                    return;
                }
                File::options()
                    .write(true)
                    .open(project.join(SCRIPT))
                    .unwrap()
                    .set_times(FileTimes::new().set_modified(marker))
                    .unwrap();
                let path = project.join("Views").join("q0001.sql");
                match mutation {
                    "projection" => {
                        let sql = fs::read_to_string(&path)
                            .unwrap()
                            .replace("s.[Order ID]", "s.[RowCount]");
                        fs::write(&path, sql).unwrap();
                    }
                    "build" => {
                        let model = project.join("database.sqlproj");
                        let text = fs::read_to_string(&model)
                            .unwrap()
                            .replace("Views\\q0001.sql", "Views\\q9000.sql");
                        fs::write(model, text).unwrap();
                    }
                    "missing view" => fs::remove_file(path).unwrap(),
                    _ => {
                        fs::copy(path, project.join("Views").join("q9000.sql")).unwrap();
                    }
                }
            })
            .unwrap();
            assert!(report.published && report.query_proof_failed());
            assert_eq!(report.query_proof_failure(), Some(cause), "{mutation}");
            assert!(!out.join("Views").exists() && out.join("Tables").join("t0001.sql").is_file());
            assert_eq!(report.counts.rows_proved, 2);
            assert_eq!(
                fs::metadata(out.join(SCRIPT)).unwrap().modified().unwrap(),
                marker
            );
        }
    }

    #[test]
    fn query_proof_rejects_swapped_equal_star_columns_and_wrong_empty_source() {
        let bundle = bundle("query-star");
        let output = Fixture::new("sentinel", b"");
        for (case, i, id, original, wrong) in [
            (
                "both",
                0,
                "q0001",
                "s.[Zulu] AS [Zulu], s.[Alpha] AS [Alpha]",
                "s.[Alpha] AS [Alpha], s.[Zulu] AS [Zulu]",
            ),
            (
                "source",
                0,
                "q0001",
                "s.[Zulu] AS [Zulu], s.[Alpha] AS [Alpha]",
                "s.[Alpha] AS [Zulu], s.[Zulu] AS [Alpha]",
            ),
            (
                "label",
                0,
                "q0001",
                "s.[Zulu] AS [Zulu], s.[Alpha] AS [Alpha]",
                "s.[Zulu] AS [Alpha], s.[Alpha] AS [Zulu]",
            ),
            (
                "empty",
                2,
                "q0003",
                "FROM [dbo].[VacantRows]",
                "FROM [dbo].[StarRows]",
            ),
        ] {
            let out = output.dir().join(case);
            let report = write_project_with(bundle.dir(), &out, |boundary, project| {
                if boundary == ReadBoundary::Queries {
                    let path = project.join("Views").join(format!("{id}.sql"));
                    let sql = fs::read_to_string(&path).unwrap();
                    assert!(sql.contains(original));
                    fs::write(path, sql.replace(original, wrong)).unwrap();
                }
            })
            .unwrap();
            assert!(
                report.published && report.query_proof_failed(),
                "{case}: {id}"
            );
            assert_eq!(report.queries[i].reasons[0].code, codes::SQL_QUERY_PROOF);
            assert_eq!(report.queries[i].reasons[0].cause, "queryProof");
            assert_eq!(
                report.queries[1].reasons[0].cause,
                "withheldAfterQueryProof"
            );
            assert!(!out.join("Views").exists());
        }
    }

    #[test]
    fn query_proof_bundle_change_keeps_proved_table_project() {
        let bundle = bundle("synthetic3");
        let output = Fixture::new("sentinel", b"");
        let out = output.dir().join("changed");
        let baseline = output.dir().join("tables-only");
        let manifest = bundle.dir().join("oracle/oracle.json");
        let save = |oracle: &Oracle| {
            fs::write(
                &manifest,
                serde_json::to_string_pretty(oracle).unwrap() + "\n",
            )
            .unwrap();
        };
        let mut oracle = super::super::open(bundle.dir()).unwrap().oracle;
        let report = write_project_with(bundle.dir(), &out, |boundary, _| {
            if boundary == ReadBoundary::Queries {
                oracle.database.bytes += 1;
                save(&oracle);
                assert!(!inspect(bundle.dir()).unwrap().differs);
            }
        })
        .unwrap();
        assert!(report.published && report.query_proof_failed());
        assert_eq!(report.query_proof_failure(), Some("bundleChanged"));
        assert!(
            report
                .queries
                .iter()
                .all(|q| q.state == "refused" && q.live.is_none())
        );
        for query in &mut oracle.queries {
            query.result = None;
        }
        fs::remove_dir_all(bundle.dir().join("oracle/queries")).unwrap();
        save(&oracle);
        assert!(write_project(bundle.dir(), &baseline).unwrap().published);
        let contents = |root: &Path| {
            let mut files = BTreeMap::new();
            for entry in fs::read_dir(root).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    for entry in fs::read_dir(path).unwrap() {
                        let file = entry.unwrap().path();
                        files.insert(
                            file.strip_prefix(root).unwrap().to_owned(),
                            fs::read(&file).unwrap(),
                        );
                    }
                } else {
                    files.insert(
                        path.strip_prefix(root).unwrap().to_owned(),
                        fs::read(&path).unwrap(),
                    );
                }
            }
            files
        };
        assert_eq!(contents(&out), contents(&baseline));
    }

    #[test]
    fn table_proof_failure_withholds_even_admitted_queries() {
        let bundle = bundle("synthetic3");
        let output = Fixture::new("sentinel", b"");
        let out = output.dir().join("project");
        let report = write_project_with(bundle.dir(), &out, |boundary, project| {
            assert!(boundary != ReadBoundary::Queries);
            if boundary == ReadBoundary::Proof {
                let script = project.join(SCRIPT);
                let text = fs::read_to_string(&script).unwrap();
                assert!(text.contains("1.5000"));
                fs::write(script, text.replacen("1.5000", "7.5000", 1)).unwrap();
            }
        })
        .unwrap();
        assert!(!report.published && !out.exists());
        assert!(!report.differences.is_empty());
        assert_eq!(report.queries.len(), 2);
        for q in &report.queries {
            assert_eq!(q.state, "refused");
            assert_eq!(q.reasons[0].code, codes::SQL_QUERY_SOURCE);
            assert_eq!(q.reasons[0].cause, "tablesNotPublished");
        }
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
    let inspected = super::inspect(bundle)?;
    if inspected.differs {
        return Err(Error::DifferentInventory);
    }
    let oracle = &inspected.bundle.oracle;
    let mut plans = plan::plan(oracle);
    let mut keys = BTreeMap::<TableId, ParentKeys>::new();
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
    let mut keys_result = Ok(());
    let mut read = visit_payload(bundle, &Limits::default(), true, |source, row, budget| {
        if let RowSource::Table { table, .. } = source
            && keys_result.is_ok()
            && table.fields.iter().any(|field| field.type_code == 101)
            && let Some(plan) = plans.get(&table.id)
        {
            keys_result = keys.entry(table.id).or_default().record(plan, row, budget);
        }
    })?;
    keys_result?;
    let children = child_sql::prepare(oracle, &mut read, &mut plans, &keys);
    drop((read, keys));
    proof::prove(bundle, &project.join(SCRIPT), oracle, &plans, &children)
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
    children: &BTreeMap<String, Child>,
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
    for child in children.values() {
        let filename = format!("{}.sql", child.id);
        let mut definition = File::create_new(tables.join(&filename))?;
        child.definition(&mut definition, &plans[&child.table].table.name)?;
        let mut view = File::create_new(check.join(&filename))?;
        child.view(&mut view)?;
        counts.files += 2;
        counts.bytes += definition.metadata()?.len() + view.metadata()?.len();
        child.load(&mut script)?;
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
