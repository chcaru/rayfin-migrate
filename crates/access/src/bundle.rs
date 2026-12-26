//! A cleaned Access template and its versioned engine oracle.
//!
//! The bundle format is documented in `crates/access/export/README.md`. Reading a bundle
//! requires neither Access nor its engine, and never opens the original database.

#![allow(
    clippy::disallowed_types,
    reason = "the template inventory has its own budget; bundle::Limits bounds bundle files"
)]

mod attachment;
mod compare;
pub mod data;
mod double;
mod finding;
mod input;
mod json;
mod manifest;
mod oracle;
mod rows;
mod v1;

#[cfg(test)]
#[path = "../tests/support/bundle.rs"]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, Cursor};
use std::path::Path;

use rfm_bounded::budget::{Budget as ReadBudget, Spent};
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::inventory::InventoryRead;

pub use double::InexactInDouble;
pub use finding::{
    CleaningKind, Finding, FindingDetail, ObjectId, ObjectKind, QueryNotRunReason, ReadFailure,
    ReadFailureObject, StartupProperty,
};
pub use oracle::{
    AttachmentFailure, AttachmentPart, Column, ComplexField, ComplexKind, Connection, Engine,
    FORMAT, Field, FileIdentity, Index, IndexField, Link, LinkKind, Oracle, Parameter, Query,
    QueryId, QueryKind, QueryResult, Relationship, RelationshipField, Sha256Digest, Table, TableId,
    TableRows, VERSION, ValueType,
};
pub use rows::{Cell, Row};

const ORACLE: &str = "oracle/oracle.json";
const PACKAGE: &str = "package.accdt";
const FORMS_SOURCES: &str = "forms-sources.json";
// Each attachment index costs at least 80 manifest bytes (path, hash and JSON
// syntax). The JSON element limit separately caps manifest decoding.
const MAX_FILES: u64 =
    4 + 2 * v1::MAX_TABLES as u64 + v1::MAX_QUERIES as u64 + v1::MAX_ORACLE_BYTES / 80;
const INDEX_RECORD_BYTES: u64 = 512;
const DIRECTORY_NAME_BYTES: u64 = 1_024;
const MAX_LAYOUT_COMPONENT_BYTES: usize = FORMS_SOURCES.len();

fn bundle_budget(dir: &Path) -> ReadBudget {
    let path_bytes = 2 * (dir.as_os_str().len() as u64 + 64);
    let column_storage =
        json::MAX_ELEMENTS * (size_of::<rows::ColumnType>() + size_of::<Cell>()) as u64;
    ReadBudget::new(
        json::MAX_MEMORY + manifest::MAX_MEMORY
            // Charge even released scratch space: an input buffer, a line buffer,
            // and up to three decoded bytes per encoded byte.
            + 5 * v1::MAX_BUNDLE_BYTES
            + column_storage
            + (MAX_FILES + 4) * (INDEX_RECORD_BYTES + DIRECTORY_NAME_BYTES + path_bytes + 64),
        json::MAX_STEPS + 3 * v1::MAX_BUNDLE_BYTES + (MAX_FILES + 4) * 64,
    )
}

/// A bundle with its package, rows and indexed parts checked against its oracle.
/// Inspection retains diagnostics for damaged attachment parts instead of rejecting the bundle.
#[derive(Debug)]
pub struct Bundle {
    /// Validated inventory and file index from the engine.
    pub oracle: Oracle,
    /// Inventory read independently from the cleaned template.
    pub package: InventoryRead,
    attachments: BTreeMap<(TableId, usize), attachment::Parents>,
    attachment_errors: BTreeMap<(TableId, usize), Error>,
}

impl Bundle {
    /// An indexed attachment part is missing or damaged; see the inventory diagnostics.
    #[must_use]
    pub fn has_damaged_attachments(&self) -> bool {
        !self.attachment_errors.is_empty()
    }
}

/// An inspected bundle, with its engine and package inventories compared.
#[derive(Debug)]
pub struct Inspection {
    /// Verified bundle with engine SQL and comparison diagnostics in its inventory.
    pub bundle: Bundle,
    /// An unexplained inventory difference or damaged attachment part was reported.
    pub differs: bool,
    /// Exported local table values that would change if written through a double.
    pub not_exact_in_double: InexactInDouble,
}

/// The indexed object that produced a row.
pub enum RowSource<'a> {
    /// A table's rows are visited in hash order, including duplicates.
    Table {
        /// The table and its row schema.
        table: &'a Table,
        /// Hash of the canonical row.
        hash: Sha256Digest,
    },
    /// A query's rows are visited in the engine's order.
    Query(&'a Query),
}

/// Resource limits for opening a bundle from an untrusted source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum bytes in the oracle manifest.
    pub max_oracle_bytes: u64,
    /// Maximum combined bytes of the indexed payload files, within the bundle limit.
    pub max_payload_bytes: u64,
    /// Limits applied to the archive and its parts.
    pub package: crate::Limits,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_oracle_bytes: v1::MAX_ORACLE_BYTES,
            max_payload_bytes: v1::MAX_BUNDLE_BYTES,
            package: crate::Limits::default(),
        }
    }
}

/// A bundle file identified without disclosing a name from the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleFile {
    /// The published oracle manifest.
    Oracle,
    /// The cleaned template package.
    Package,
    /// A table's rows.
    TableRows(TableId),
    /// A table's row hashes.
    TableHashes(TableId),
    /// An attachment part for a table and a one-based field ordinal.
    Attachments(TableId, usize),
    /// A query's result rows.
    QueryRows(QueryId),
}

impl fmt::Display for BundleFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Oracle => formatter.write_str("oracle manifest"),
            Self::Package => formatter.write_str("template package"),
            Self::TableRows(id) => write!(formatter, "rows for {id}"),
            Self::TableHashes(id) => write!(formatter, "row hashes for {id}"),
            Self::Attachments(id, ordinal) => {
                write!(formatter, "attachments for {id} field {ordinal}")
            }
            Self::QueryRows(id) => write!(formatter, "results for {id}"),
        }
    }
}

/// Why a bundle was refused, without untrusted paths, names or values.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// No final oracle manifest exists.
    #[error("the bundle has no oracle manifest")]
    MissingOracle,
    /// The manifest was cut off or did not publish completion.
    #[error("the oracle manifest is incomplete")]
    IncompleteOracle,
    /// The manifest claims an unrecognized format.
    #[error("the oracle format is not supported")]
    UnknownFormat,
    /// The format is known, but its version is not.
    #[error("the oracle version is not supported")]
    UnknownVersion,
    /// A manifest member is not recognized in this version or finding.
    #[error("the oracle manifest has an unknown member")]
    UnknownMember,
    /// The manifest is not a valid oracle of its stated version.
    #[error("the oracle manifest is invalid")]
    InvalidOracle,
    /// The manifest's bytes or sorted names are not in canonical order.
    #[error("the oracle manifest is not in canonical form")]
    NonCanonicalOracle,
    /// An oracle reference to an object or field does not resolve.
    #[error("the oracle has an unresolved object or field reference")]
    InvalidReference,
    /// The manifest exceeds a format limit on a count or string.
    #[error("the oracle manifest exceeds the format limit for {0}")]
    OracleLimit(&'static str),
    /// An ordinal or file reference is not valid for this bundle.
    #[error("the oracle has an invalid file index")]
    InvalidIndex,
    /// The bundle contains an unlisted entry, a special file, or the wrong entry type.
    #[error("the bundle contains an unexpected file or directory")]
    UnexpectedEntry,
    /// The directory tree could not be enumerated.
    #[error("the bundle directory could not be read")]
    ReadDirectory,
    /// A file the manifest indexes is missing.
    #[error("the bundle is missing {0}")]
    MissingFile(BundleFile),
    /// An indexed file could not be read.
    #[error("could not read {file}: {kind}")]
    ReadFile {
        /// Identity of the file within the bundle.
        file: BundleFile,
        /// The I/O error kind, with no machine-specific path.
        kind: io::ErrorKind,
    },
    /// The byte order mark is forbidden in a bundle's text files.
    #[error("{0} begins with a byte order mark")]
    ByteOrderMark(BundleFile),
    /// A file does not match the digest the oracle states.
    #[error("the SHA-256 digest does not match for {0}")]
    DigestMismatch(BundleFile),
    /// The package does not match the length the oracle states.
    #[error("the template package's byte count does not match the oracle")]
    PackageLength,
    /// The verified package could not be read as an Access template.
    #[error("the bundle's package is not a readable Access template")]
    InvalidPackage,
    /// A manifest or payload exceeds the configured byte limits.
    #[error("the bundle exceeds the byte limit while reading {0}")]
    ByteLimit(BundleFile),
    /// The shared verification budget was exhausted.
    #[error("the bundle verification budget: {0}")]
    Budget(#[from] Spent),
    /// A row or cell exceeds its size limit, or a file exceeds the per-file row count.
    #[error("the bundle exceeds the row or cell limit for {0}")]
    RowLimit(BundleFile),
    /// The row could not be decoded using the file's stated columns.
    #[error("invalid canonical row in {file}, line {line}")]
    InvalidRow {
        /// File whose row is invalid.
        file: BundleFile,
        /// One-based line number.
        line: u64,
    },
    /// A cell is not in the canonical form for its column.
    #[error("invalid canonical cell in {file}, line {line}, column {column}")]
    InvalidCell {
        /// File whose cell is invalid.
        file: BundleFile,
        /// One-based line number.
        line: u64,
        /// One-based column within the row.
        column: usize,
    },
    /// The table's row hashes differ from the hashes of the decoded rows.
    #[error("row hash does not match or is out of order for {table}, line {line}")]
    RowHash {
        /// Table whose hash is invalid.
        table: TableId,
        /// One-based line number.
        line: u64,
    },
    /// The oracle, rows file and/or hashes file disagree on the row count.
    #[error("row count does not match for {file}, line {line}")]
    RowCount {
        /// File whose length is wrong.
        file: BundleFile,
        /// First one-based line that is missing or extra.
        line: u64,
    },
    /// An attachment part and the oracle disagree on a count.
    #[error("{file}: {count} count does not match the oracle")]
    AttachmentCount {
        /// Identity of the attachment part.
        file: BundleFile,
        /// Count that disagrees.
        count: &'static str,
    },
}

/// Opens a bundle and verifies its contents with default [`Limits`].
///
/// # Errors
///
/// Returns [`Error`] if the bundle is incomplete, unknown, unreadable, or inconsistent.
pub fn open(dir: impl AsRef<Path>) -> Result<Bundle, Error> {
    open_with(dir, &Limits::default())
}

/// Verifies a bundle and compares both inventories, without retaining rows.
///
/// # Errors
///
/// As for [`open`], or if comparison exceeds its remaining inventory budget. Unexplained
/// inventory differences are reported in [`Inspection::differs`] and the diagnostics.
pub fn inspect(dir: impl AsRef<Path>) -> Result<Inspection, Error> {
    let mut inspected = inspect_for_data(dir)?;
    inspected.differs |= inspected.bundle.has_damaged_attachments();
    Ok(inspected)
}

fn inspect_for_data(dir: impl AsRef<Path>) -> Result<Inspection, Error> {
    let limits = Limits::default();
    let mut not_exact_in_double = InexactInDouble::default();
    let mut bundle = visit_rows(dir, &limits, |source, cells| {
        if let RowSource::Table { table, .. } = source {
            not_exact_in_double.observe(table, cells);
        }
    })?;
    let differs = compare::compare(&mut bundle, limits.package)?;
    Ok(Inspection {
        bundle,
        differs,
        not_exact_in_double,
    })
}

/// Opens a bundle and verifies its contents with the given limits.
///
/// # Errors
///
/// As for [`open`]; also refuses an input that exceeds the supplied limits.
pub fn open_with(dir: impl AsRef<Path>, limits: &Limits) -> Result<Bundle, Error> {
    let mut bundle = visit_rows(dir, limits, |_, _| {})?;
    if let Some((_, error)) = bundle.attachment_errors.pop_first() {
        return Err(error);
    }
    Ok(bundle)
}

/// Opens and verifies a bundle, visiting its rows without retaining them.
///
/// The visitor's rows are provisional until this returns `Ok`: a later row or
/// file digest can still refuse the bundle. Missing or damaged attachment parts
/// are recorded separately on the returned bundle.
///
/// # Errors
///
/// As for [`open_with`].
pub(crate) fn visit_rows(
    dir: impl AsRef<Path>,
    limits: &Limits,
    mut visit: impl FnMut(RowSource<'_>, &[Cell]),
) -> Result<Bundle, Error> {
    visit_payload(dir, limits, false, |source, row, _| visit(source, row))
}

fn visit_payload(
    dir: impl AsRef<Path>,
    limits: &Limits,
    retain: bool,
    mut visit: impl FnMut(RowSource<'_>, &[Cell], &ReadBudget),
) -> Result<Bundle, Error> {
    let dir = dir.as_ref();
    let read_budget = bundle_budget(dir);
    let mut visit = |source: RowSource<'_>, row: &[Cell]| visit(source, row, &read_budget);
    check_directory(dir, Error::MissingOracle, &read_budget)?;
    check_directory(
        &input::join(dir, "oracle", &read_budget)?,
        Error::MissingOracle,
        &read_budget,
    )?;
    let manifest = input::read_file(
        dir,
        ORACLE,
        BundleFile::Oracle,
        limits.max_oracle_bytes.min(v1::MAX_ORACLE_BYTES),
        &read_budget,
    )?;
    let payload_limit = limits
        .max_payload_bytes
        .min(v1::MAX_BUNDLE_BYTES - manifest.len() as u64);
    let oracle = read_oracle(&manifest, &read_budget)?;
    drop(manifest);
    let index = file_index(&oracle, &read_budget)?;
    let mut files_left = index.files.len() + 2;
    check_layout(dir, "", &index, &mut files_left, &read_budget)?;

    let mut payload = Payload {
        shared: &read_budget,
        bytes: payload_limit,
    };
    let package_bytes = payload.package(dir, oracle.package.sha256)?;
    if package_bytes.len() as u64 != oracle.package.bytes {
        return Err(Error::PackageLength);
    }
    let package = crate::read_inventory(Cursor::new(package_bytes), PACKAGE, &limits.package)
        .map_err(|_| Error::InvalidPackage)?;

    let mut attachments = BTreeMap::new();
    let mut attachment_errors = BTreeMap::new();
    for table in &oracle.tables {
        if let Some(rows) = &table.rows {
            read_table(dir, table, rows, &mut payload, &mut visit)?;
        }
        let mut totals = attachment::Totals::default();
        for (i, field) in table.fields.iter().enumerate() {
            if let Some(complex) = &field.complex
                && complex.attachment.is_some()
            {
                match attachment::read(dir, table, i, complex, &mut payload, &mut totals, retain) {
                    Ok(parents) if retain => {
                        attachments.insert((table.id, i), parents);
                    }
                    Ok(_) => {}
                    Err(error @ Error::Budget(_)) => return Err(error),
                    Err(error) => {
                        attachment_errors.insert((table.id, i), error);
                    }
                }
            }
        }
    }
    for query in &oracle.queries {
        if let Some(result) = &query.result {
            read_query(dir, query, result, &mut payload, &mut visit)?;
        }
    }
    Ok(Bundle {
        oracle,
        package,
        attachments,
        attachment_errors,
    })
}

#[derive(Deserialize)]
struct Header<'a> {
    #[serde(borrow)]
    format: Option<&'a RawValue>,
    #[serde(borrow)]
    version: Option<&'a RawValue>,
    #[serde(borrow)]
    complete: Option<&'a RawValue>,
}

fn read_oracle(bytes: &[u8], budget: &ReadBudget) -> Result<Oracle, Error> {
    if rows::starts_with_mark(bytes) {
        return Err(Error::ByteOrderMark(BundleFile::Oracle));
    }
    json::preflight(bytes, budget)?;
    let header: Header<'_> = serde_json::from_slice(bytes).map_err(|error| {
        if error.is_eof() {
            Error::IncompleteOracle
        } else {
            Error::InvalidOracle
        }
    })?;
    if !header.complete.is_some_and(|raw| raw.get() == "true") {
        return Err(Error::IncompleteOracle);
    }
    let format = header
        .format
        .and_then(|raw| serde_json::from_str::<String>(raw.get()).ok());
    if format.as_deref() != Some(FORMAT) {
        return Err(Error::UnknownFormat);
    }
    let version = header
        .version
        .and_then(|raw| serde_json::from_str::<u32>(raw.get()).ok());
    if !matches!(version, Some(1 | VERSION)) {
        return Err(Error::UnknownVersion);
    }
    let oracle: Oracle = serde_json::from_slice(bytes).map_err(|error| {
        let detail = error.to_string();
        if detail.starts_with("unknown field")
            || detail.starts_with("finding has unexpected members")
        {
            Error::UnknownMember
        } else {
            Error::InvalidOracle
        }
    })?;
    v1::check(&oracle)?;
    for table in &oracle.tables {
        for field in &table.fields {
            let Some(complex) = &field.complex else {
                if field.type_code == 101 {
                    return Err(Error::InvalidOracle);
                }
                continue;
            };
            let attachment = complex.kind == ComplexKind::Attachment && oracle.version == VERSION;
            if complex.parent_rows.is_some() != complex.entries.is_some()
                || (complex.entries.is_none() && table.rows.is_some() && !attachment)
                || (complex.attachment.is_some() && !attachment)
                || (complex.kind == ComplexKind::Attachment) != (field.type_code == 101)
                || (complex.attachment_failure.is_some() && !attachment)
                || (attachment
                    && complex.attachment.is_some() == complex.attachment_failure.is_some())
                || (complex.attachment.is_some()
                    && (complex.entries.is_none() || table.rows.is_none()))
            {
                return Err(Error::InvalidOracle);
            }
        }
    }
    manifest::check(&oracle, bytes, budget)?;
    Ok(oracle)
}

#[derive(Debug)]
struct FileIndex {
    files: BTreeSet<String>,
    directories: BTreeSet<&'static str>,
}

fn file_index(oracle: &Oracle, budget: &ReadBudget) -> Result<FileIndex, Error> {
    let records = 5
        + 2 * oracle.tables.len() as u64
        + oracle.queries.len() as u64
        + oracle
            .tables
            .iter()
            .map(|t| {
                t.fields
                    .iter()
                    .filter(|f| f.complex.as_ref().is_some_and(|c| c.attachment.is_some()))
                    .count() as u64
            })
            .sum::<u64>();
    budget.charge(records * INDEX_RECORD_BYTES)?;
    budget.step(records * 32)?;
    let mut files = BTreeSet::from([ORACLE.to_owned(), PACKAGE.to_owned()]);
    let mut directories = BTreeSet::from(["oracle"]);
    for (index, table) in oracle.tables.iter().enumerate() {
        if table.id.ordinal() as usize != index + 1 {
            return Err(Error::InvalidIndex);
        }
        if let Some(rows) = &table.rows {
            if rows.file != format!("tables/{}.rows", table.id) {
                return Err(Error::InvalidIndex);
            }
            files.insert(format!("oracle/{}", rows.file));
            files.insert(table_hashes(table.id));
            directories.insert("oracle/tables");
        }
        for (i, field) in table.fields.iter().enumerate() {
            if let Some(part) = field.complex.as_ref().and_then(|c| c.attachment.as_ref()) {
                if part.file != format!("tables/{}-a{}.jsonl", table.id, i + 1) {
                    return Err(Error::InvalidIndex);
                }
                files.insert(format!("oracle/{}", part.file));
                directories.insert("oracle/tables");
            }
        }
    }
    for (index, query) in oracle.queries.iter().enumerate() {
        if query.id.ordinal() as usize != index + 1 {
            return Err(Error::InvalidIndex);
        }
        if let Some(result) = &query.result {
            if result.file != format!("queries/{}.rows", query.id) {
                return Err(Error::InvalidIndex);
            }
            files.insert(format!("oracle/{}", result.file));
            directories.insert("oracle/queries");
        }
    }
    Ok(FileIndex { files, directories })
}

fn table_hashes(id: TableId) -> String {
    format!("oracle/tables/{id}.hashes")
}

fn check_layout(
    dir: &Path,
    prefix: &str,
    index: &FileIndex,
    files_left: &mut usize,
    budget: &ReadBudget,
) -> Result<(), Error> {
    budget.step(1)?;
    let mut items = fs::read_dir(dir).map_err(|_| Error::ReadDirectory)?;
    loop {
        budget.step(1)?;
        let Some(item) = items.next() else { break };
        let item = item.map_err(|_| Error::ReadDirectory)?;
        budget.charge(DIRECTORY_NAME_BYTES)?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| Error::UnexpectedEntry)?;
        if name.len() > MAX_LAYOUT_COMPONENT_BYTES {
            return Err(Error::UnexpectedEntry);
        }
        budget.charge(2 * (prefix.len() + name.len() + 1) as u64)?;
        let relative = format!("{prefix}{name}");
        budget.step(1)?;
        let metadata = item.metadata().map_err(|_| Error::ReadDirectory)?;
        if input::is_link(&metadata) {
            return Err(Error::UnexpectedEntry);
        }
        if index.directories.contains(relative.as_str()) && metadata.is_dir() {
            let path = input::join(dir, &name, budget)?;
            check_layout(&path, &format!("{relative}/"), index, files_left, budget)?;
        } else {
            *files_left = files_left.checked_sub(1).ok_or(Error::UnexpectedEntry)?;
            if !(metadata.is_file()
                && (matches!(relative.as_str(), "export.log" | FORMS_SOURCES)
                    || index.files.contains(&relative)))
            {
                return Err(Error::UnexpectedEntry);
            }
        }
    }
    Ok(())
}

fn check_directory(path: &Path, missing: Error, budget: &ReadBudget) -> Result<(), Error> {
    budget.step(1)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !input::is_link(&metadata) => Ok(()),
        Ok(_) => Err(Error::UnexpectedEntry),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(missing),
        Err(_) => Err(Error::ReadDirectory),
    }
}

struct Payload<'a> {
    shared: &'a ReadBudget,
    bytes: u64,
}

impl<'a> Payload<'a> {
    fn package(&mut self, dir: &Path, expected: Sha256Digest) -> Result<Vec<u8>, Error> {
        let bytes = input::read_file(dir, PACKAGE, BundleFile::Package, self.bytes, self.shared)?;
        self.shared.work(bytes.len())?;
        if Sha256Digest::of(&bytes) != expected {
            return Err(Error::DigestMismatch(BundleFile::Package));
        }
        self.bytes -= bytes.len() as u64;
        Ok(bytes)
    }

    fn lines(
        &mut self,
        dir: &Path,
        name: &str,
        file: BundleFile,
        line_limit: usize,
    ) -> Result<input::Lines<'a>, Error> {
        let opened = input::open(dir, name, file, self.bytes, self.shared)?;
        let limit = self.bytes;
        self.bytes -= opened.bytes;
        input::Lines::new(opened, file, limit, line_limit, self.shared)
    }
}

fn read_table(
    dir: &Path,
    table: &Table,
    index: &TableRows,
    payload: &mut Payload<'_>,
    visit: &mut impl FnMut(RowSource<'_>, &[Cell]),
) -> Result<(), Error> {
    let file = BundleFile::TableRows(table.id);
    let mut decoder = Decoder::new(
        table.fields.len(),
        table
            .fields
            .iter()
            .filter(|field| field.in_row)
            .map(|field| column_type(field.type_code, field.value_type, field.scale)),
        payload.shared,
    )?;
    check_count(file, index.count)?;
    let mut rows = payload.lines(
        dir,
        &format!("oracle/{}", index.file),
        file,
        v1::MAX_ROW_BYTES,
    )?;
    let hash_file = BundleFile::TableHashes(table.id);
    let mut hashes = match payload.lines(dir, &table_hashes(table.id), hash_file, 65) {
        Ok(hashes) => hashes,
        Err(error) => {
            rows.verify(index.sha256)?;
            return Err(error);
        }
    };
    let result = (|| {
        let mut previous = None;
        for line in 1..=index.count {
            let raw_row = rows.line(line)?.ok_or(Error::RowCount { file, line })?;
            let raw_hash = hashes.line(line)?.ok_or(Error::RowCount {
                file: hash_file,
                line,
            })?;
            decoder.decode(raw_row, file, line)?;
            let hash = rows::hash_row(&decoder.row);
            let expected = raw_hash.strip_suffix(b"\n").and_then(Sha256Digest::parse);
            if expected != Some(hash) || previous.is_some_and(|last| last > hash) {
                return Err(Error::RowHash {
                    table: table.id,
                    line,
                });
            }
            previous = Some(hash);
            visit(RowSource::Table { table, hash }, &decoder.row);
            decoder.row.clear();
        }
        require_end(rows.has_remaining(), file, index.count)?;
        require_end(hashes.has_remaining(), hash_file, index.count)
    })();
    // Report a changed file before interpreting it as a malformed row.
    rows.verify(index.sha256)?;
    hashes.verify(index.hashes_sha256)?;
    result
}

fn read_query(
    dir: &Path,
    query: &Query,
    index: &QueryResult,
    payload: &mut Payload<'_>,
    visit: &mut impl FnMut(RowSource<'_>, &[Cell]),
) -> Result<(), Error> {
    let file = BundleFile::QueryRows(query.id);
    let mut decoder = Decoder::new(
        index.columns.len(),
        index
            .columns
            .iter()
            .map(|column| column_type(column.type_code, Some(column.value_type), column.scale)),
        payload.shared,
    )?;
    check_count(file, index.count)?;
    let mut rows = payload.lines(
        dir,
        &format!("oracle/{}", index.file),
        file,
        v1::MAX_ROW_BYTES,
    )?;
    let result = (|| {
        for line in 1..=index.count {
            let raw = rows.line(line)?.ok_or(Error::RowCount { file, line })?;
            decoder.decode(raw, file, line)?;
            visit(RowSource::Query(query), &decoder.row);
            decoder.row.clear();
        }
        require_end(rows.has_remaining(), file, index.count)
    })();
    rows.verify(index.sha256)?;
    result
}

fn check_count(file: BundleFile, count: u64) -> Result<(), Error> {
    if count > v1::MAX_ROWS {
        return Err(Error::RowLimit(file));
    }
    Ok(())
}

fn column_type(
    code: i32,
    value_type: Option<ValueType>,
    scale: Option<u32>,
) -> Result<rows::ColumnType, Error> {
    value_type
        .filter(|&value_type| ValueType::from_code(code) == Some(value_type))
        .and_then(|kind| rows::ColumnType::new(kind, scale))
        .ok_or(Error::InvalidOracle)
}

struct Decoder<'a> {
    columns: Vec<rows::ColumnType>,
    row: Row,
    budget: &'a ReadBudget,
}

impl<'a> Decoder<'a> {
    fn new(
        capacity: usize,
        columns: impl Iterator<Item = Result<rows::ColumnType, Error>>,
        budget: &'a ReadBudget,
    ) -> Result<Self, Error> {
        budget.charge((capacity * (size_of::<rows::ColumnType>() + size_of::<Cell>())) as u64)?;
        let mut types = Vec::with_capacity(capacity);
        for column in columns {
            types.push(column?);
        }
        Ok(Self {
            columns: types,
            row: Vec::with_capacity(capacity),
            budget,
        })
    }

    fn decode(&mut self, raw: &[u8], file: BundleFile, line: u64) -> Result<(), Error> {
        self.budget.charge(3 * raw.len() as u64)?;
        self.budget.work(12 * raw.len())?;
        rows::parse_row(raw, &self.columns, &mut self.row).map_err(|error| match error {
            rows::RowError::Limit => Error::RowLimit(file),
            rows::RowError::Structure => Error::InvalidRow { file, line },
            rows::RowError::Cell(column) => Error::InvalidCell { file, line, column },
        })
    }
}

fn require_end(extra: bool, file: BundleFile, count: u64) -> Result<(), Error> {
    if extra {
        return Err(Error::RowCount {
            file,
            line: count.saturating_add(1),
        });
    }
    Ok(())
}
