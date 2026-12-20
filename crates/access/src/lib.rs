//! Reader for Microsoft Access databases, by way of the template package Access writes.
//!
//! Access can save any database as a template (`.accdt`): a zip archive of text parts that hold
//! each table's schema and rows, the relationships, and every query, form, report, macro and
//! module. This crate reads that package and never opens a database file, so it needs neither
//! Access nor its database engine and runs on every platform. The design is in
//! `docs/sources/access.md`.
//!
//! [`open`] reads the central directory and local headers, and streams the whole file once for
//! its digest. It lists the parts without decompressing their content.
//! [`open_inventory`] also reads the database inventory and reports what could not be read.
//! A part whose name fits no known kind is listed as [`PartKind::Unrecognised`], never dropped.
//!
//! Archives are never extracted to disk. File entry names must be valid [`DocumentPath`]s and
//! cannot contain NUL. Directory entries follow the same rule without their trailing `/`, cannot
//! declare content, and are not listed as parts. Two records with the same decoded name are
//! refused, as are inconsistent headers. The package size, directory and per-part and total
//! uncompressed bytes read are bounded ([`Limits`]).
//!
//! The full inventory is as sensitive as the database and is for its owner. Structured
//! connections are omitted, but retained free text can hold credentials or other sensitive
//! material. Share only counts and diagnostic codes.

#![deny(clippy::disallowed_types, clippy::disallowed_methods)]

mod archive_end;
mod budget;
mod decode;
mod design;
mod diagnose;
mod error;
mod extract;
mod model;
mod names;
mod number;
mod objects;
mod part;
mod statement;
mod tables;
mod text;
mod values;
mod working;
mod xml;
mod xml_guard;

pub mod codes;
pub mod coverage;
pub mod inventory;
pub mod kind;

use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use rfm_ir::DocumentPath;
use serde::Serializer;
use sha2::{Digest, Sha256};
use zip::ZipArchive;
use zip::read::{ArchiveOffset, Config};

use budget::Budget;
pub use budget::{BudgetUsed, Kept, KeptList, KeptMap, Spent};
pub use diagnose::DiagnosticKey;
pub use error::Error;
pub use extract::{open_inventory, open_inventory_with, read_inventory};
pub use model::{Package, SourceInfo};
pub use part::{Part, PartKind};
use working::{String, Vec};

/// The part every template package has.
const TEMPLATE_PART: &str = "template/template.xml";

// Largest measured template file: 19,016,218 bytes. The default is 21.2 times that.
const DEFAULT_PACKAGE_BYTES: u64 = 384 * 1024 * 1024;
// Bound on what the locked ZIP library keeps per directory byte, from its retained types with
// the allocator's block counted for every allocation (32 bytes on the NT heap and glibc): the
// worst record the limits admit keeps 15.88 bytes per byte, a margin of 0.8 percent. A debug
// heap, with larger blocks, can exceed it. Ordinary archives peaked below 3.81 bytes per
// directory byte in release measurements.
const DIRECTORY_RETENTION_MULTIPLE: u64 = 16;
// Largest measured directory: 43,062 bytes. Use at most half the byte budget,
// rounding the cap down in units of 256 KiB.
const DEFAULT_DIRECTORY_BYTES: u64 = {
    let unit = 256 * 1024;
    DEFAULT_KEPT_BYTES / 2 / DIRECTORY_RETENTION_MULTIPLE / unit * unit
};
// Largest measured XML part: 6,665,439 bytes × about 5 for ordinary parts;
// about 10 for rows, which can grow with the table.
const MAX_PART_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ROWS_BYTES: u64 = 64 * 1024 * 1024;
// Largest measured uncompressed package: 165,817,815 bytes × more than 12.
const MAX_CONTENT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
// The commissioning sample used 4,018,332 charged bytes. Round twenty times
// that use up to the next 16 MiB.
const DEFAULT_KEPT_BYTES: u64 = 80 * 1024 * 1024;
// At least a hundred times the measured sample's 5,853,123 steps, rounded up to a million.
const DEFAULT_STEPS: u64 = 586_000_000;

impl Package {
    /// The number of parts of a kind.
    #[must_use]
    pub fn count(&self, kind: PartKind) -> usize {
        self.parts.iter().filter(|part| part.kind == kind).count()
    }
}

/// Resource limits applied while reading untrusted files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest number of entries accepted in an archive, below the ZIP64 sentinel (65,535).
    pub max_entries: usize,
    /// Largest on-disk package size in bytes, checked before the digest. Defaults to 384 MiB.
    pub max_package_bytes: u64,
    /// Largest central directory size in bytes, checked before ZIP decoding. Defaults to 2.5 MiB.
    pub max_directory_bytes: u64,
    /// Largest uncompressed size of a part read for the inventory, capped at 64 MiB for
    /// table rows and 32 MiB for other parts.
    pub max_part_bytes: u64,
    /// Largest total uncompressed size read for the inventory, capped at 2 GiB.
    pub max_content_bytes: u64,
    /// Maximum retained bytes charged to the package, including ZIP metadata and working state.
    /// Defaults to 80 MiB, at least twenty times the measured sample's charge.
    pub max_kept_bytes: u64,
    /// Maximum steps charged while reading the package.
    /// Defaults to 586 million, at least a hundred times the measured sample's steps.
    pub max_steps: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
            max_package_bytes: DEFAULT_PACKAGE_BYTES,
            max_directory_bytes: DEFAULT_DIRECTORY_BYTES,
            max_part_bytes: MAX_ROWS_BYTES,
            max_content_bytes: MAX_CONTENT_BYTES,
            max_kept_bytes: DEFAULT_KEPT_BYTES,
            max_steps: DEFAULT_STEPS,
        }
    }
}

impl Limits {
    fn budget(self) -> Budget {
        Budget::new(self.max_kept_bytes, self.max_steps)
    }

    fn part_bytes(self, kind: PartKind) -> u64 {
        self.max_part_bytes.min(if kind == PartKind::TableRows {
            MAX_ROWS_BYTES
        } else {
            MAX_PART_BYTES
        })
    }

    fn content_bytes(self) -> u64 {
        self.max_content_bytes.min(MAX_CONTENT_BYTES)
    }
}

/// Reads a template package with default [`Limits`].
///
/// # Errors
///
/// See [`Error`]: the file cannot be read, is an Access database or some other file that is not
/// a zip archive, is a zip archive without `template/template.xml`, an entry name is unsafe or
/// duplicated, the local headers or entry layout are inconsistent, a directory record
/// declares content, the archive exceeds a file or directory limit, or the package budget is
/// exhausted.
pub fn open(path: impl AsRef<Path>) -> Result<Package, Error> {
    open_with(path, &Limits::default())
}

/// Reads a template package with the given limits.
///
/// # Errors
///
/// As for [`open`].
pub fn open_with(path: impl AsRef<Path>, limits: &Limits) -> Result<Package, Error> {
    let (reader, file_name) = open_source(path.as_ref())?;
    read(reader, &file_name, limits)
}

fn open_source(path: &Path) -> Result<(io::BufReader<std::fs::File>, String), Error> {
    let file = std::fs::File::open(path).map_err(|source| Error::Open {
        path: path.to_path_buf(),
        source,
    })?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok((io::BufReader::new(file), file_name))
}

/// Reads a template package from any seekable source. `file_name` is recorded in
/// [`SourceInfo`].
///
/// # Errors
///
/// As for [`open`].
pub fn read<R: Read + Seek>(reader: R, file_name: &str, limits: &Limits) -> Result<Package, Error> {
    let (_, package, _) = open_archive(reader, file_name, limits, &limits.budget())?;
    Ok(package)
}

fn open_archive<R: Read + Seek>(
    mut reader: R,
    file_name: &str,
    limits: &Limits,
    budget: &Budget,
) -> Result<(ZipArchive<R>, Package, Vec<usize>), Error> {
    let mut head = [0_u8; 32];
    let head_len = read_up_to(&mut reader, &mut head)?;
    let head = head.get(..head_len).ok_or_else(invalid_read_count)?;
    if let Some(format) = database_format(head) {
        return Err(Error::Database {
            file_name: file_name.to_owned(),
            format,
        });
    }
    if !is_zip_magic(head) {
        // Rejected from the first bytes, so a large unrelated file is never read whole.
        return Err(Error::UnrecognizedFormat {
            file_name: file_name.to_owned(),
        });
    }

    let bytes = reader.seek(SeekFrom::End(0))?;
    if bytes > limits.max_package_bytes {
        return Err(Error::PackageTooLarge {
            limit: limits.max_package_bytes,
        });
    }
    let directory = archive_end::Directory::read(
        &mut reader,
        bytes,
        limits.max_entries,
        limits.max_directory_bytes,
    )?;
    budget.charge(directory.byte_len() * DIRECTORY_RETENTION_MULTIPLE)?;
    directory.walk(&mut reader, |read, records| -> Result<(), Error> {
        budget.step(records)?;
        budget.work(read)?;
        Ok(())
    })?;

    reader.seek(SeekFrom::Start(0))?;
    let (sha256, bytes) = digest_stream(budget, &mut reader)?;
    reader.seek(SeekFrom::Start(0))?;

    let config = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    let mut archive = ZipArchive::with_config(config, reader)?;
    if archive.has_duplicate_names() {
        return Err(Error::DuplicateEntryName);
    }
    if archive.len() != directory.count {
        return Err(Error::InconsistentEntryHeaders);
    }
    for name in budget.visits(archive.file_names_raw()) {
        budget.work(name?.len())?;
    }
    validate_local_layout(&mut archive, directory.offset, budget)?;
    // ZIP checks each local header, sorts the byte ranges and inspects the remaining small gaps.
    budget.step(4 * archive.len() as u64)?;
    budget.sorting((0..archive.len()).map(|_| 0))?;
    budget.step(bytes.div_ceil(64))?;
    archive
        .validate_header_consistency()
        .map_err(|_| Error::InconsistentEntryHeaders)?;
    let mut records = Vec::new();
    for index in 0..archive.len() {
        budget.step(1)?;
        // The raw view gives metadata without decompressing anything.
        let entry = archive.by_index_raw(index)?;
        budget.work(entry.name_raw().len())?;
        budget.record::<(Kept, u64, usize)>()?;
        records.push((budget.keep(&entry.name()?)?, entry.size(), index));
    }
    // ZIP's duplicate check compares bytes. Check decoded names before discarding directories.
    budget.sorting(records.iter().map(|(name, _, _)| name.len()))?;
    records.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for pair in records.windows(2) {
        budget.step(1)?;
        budget.work(pair[0].0.len().min(pair[1].0.len()))?;
        if pair[0].0 == pair[1].0 {
            return Err(Error::DuplicateEntryName);
        }
    }
    let mut parts = KeptList::default();
    let mut indices = Vec::new();
    let mut has_template = false;
    for (name, size, index) in records {
        budget.step(1)?;
        budget.work(name.len())?;
        if let Some(directory) = name.strip_suffix('/') {
            document_path(budget, directory)?.ok_or(Error::UnsafeEntryName)?;
            if size != 0 {
                return Err(Error::DirectoryWithContent);
            }
            continue;
        }
        let part = Part::new(
            document_path(budget, &name)?.ok_or(Error::UnsafeEntryName)?,
            size,
        );
        has_template |= part.name.as_str() == TEMPLATE_PART;
        budget.push(&mut parts, part)?;
        budget.record::<usize>()?;
        indices.push(index);
    }
    if !has_template {
        return Err(Error::NotATemplate {
            file_name: file_name.to_owned(),
        });
    }
    Ok((
        archive,
        Package {
            source: SourceInfo {
                file_name: budget.keep(file_name)?,
                sha256: budget.keep(&sha256)?,
                bytes,
            },
            parts,
        },
        indices,
    ))
}

fn validate_local_layout<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    directory_offset: u64,
    budget: &Budget,
) -> Result<(), Error> {
    const LOCAL_HEADER_BYTES: u64 = 30;
    const BUFFER_REFILL_BYTES: u64 = 8_192;
    // The preflight bounds this temporary list to one fixed-width pair per ZIP32 entry.
    let mut ranges = Vec::with_capacity(archive.len());
    for index in budget.visits(0..archive.len()) {
        let entry = archive
            .by_index_raw(index?)
            .map_err(|_| Error::InconsistentEntryHeaders)?;
        let start = entry.header_start();
        let data = entry.data_start().ok_or(Error::InconsistentEntryHeaders)?;
        let work = data
            .checked_sub(start)
            .and_then(|length| length.checked_add(BUFFER_REFILL_BYTES))
            .ok_or(Error::InconsistentEntryHeaders)?;
        budget.step(work.div_ceil(64))?;
        let end = data
            .checked_add(entry.compressed_size())
            .ok_or(Error::InconsistentEntryHeaders)?;
        if end > directory_offset {
            return Err(Error::OverlappingEntryRanges);
        }
        ranges.push((start, end));
    }
    budget.sorting(ranges.iter().map(|_| 0))?;
    ranges.sort_unstable();
    let mut previous_end = 0;
    let boundaries = ranges
        .into_iter()
        .chain([(directory_offset, directory_offset)]);
    for range in budget.visits(boundaries) {
        let (start, end) = range?;
        let gap = start
            .checked_sub(previous_end)
            .ok_or(Error::OverlappingEntryRanges)?;
        if gap >= LOCAL_HEADER_BYTES {
            return Err(Error::LocalEntryGap);
        }
        previous_end = end;
    }
    Ok(())
}

/// Zip archives start with a local file header, or with the end-of-central-directory record
/// when empty.
fn is_zip_magic(head: &[u8]) -> bool {
    head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06")
}

/// The format an Access database file names in its header, if `head` starts one.
fn database_format(head: &[u8]) -> Option<&'static str> {
    let name = head.strip_prefix(b"\x00\x01\x00\x00")?;
    if name.starts_with(b"Standard ACE DB") {
        Some(".accdb")
    } else if name.starts_with(b"Standard Jet DB") {
        Some(".mdb")
    } else {
        None
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "validated archive and relationship paths"
)]
fn document_path(budget: &Budget, name: &str) -> Result<Option<DocumentPath>, Spent> {
    budget.work(name.len())?;
    if name.contains('\0') {
        return Ok(None);
    }
    budget.charge_text(name.len())?;
    Ok(DocumentPath::new(name).ok())
}

fn serialize_document_path<S: Serializer>(
    path: &DocumentPath,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_newtype_struct(budget::TEXT_TAG, path.as_str())
}

fn read_up_to<R: Read>(reader: &mut R, mut buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while !buf.is_empty() {
        match reader.read(buf) {
            Ok(0) => break,
            Ok(n) => {
                buf = buf.get_mut(n..).ok_or_else(invalid_read_count)?;
                filled += n;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// The lowercase hexadecimal SHA-256 of everything `reader` yields, and how many bytes that was.
fn digest_stream<R: Read>(budget: &Budget, reader: &mut R) -> Result<(String, u64), Error> {
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let count = read_up_to(reader, &mut buf)?;
        if count == 0 {
            break;
        }
        budget.step(1)?;
        budget.work(count)?;
        hasher.update(buf.get(..count).ok_or_else(invalid_read_count)?);
        bytes += count as u64;
        if count < buf.len() {
            break;
        }
    }
    Ok((hex(&hasher.finalize()), bytes))
}

fn invalid_read_count() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid reader byte count")
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0x0F)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_header_is_named_by_its_format() {
        let mut accdb = b"\x00\x01\x00\x00Standard ACE DB\x00".to_vec();
        accdb.resize(64, 0);
        assert_eq!(database_format(&accdb), Some(".accdb"));
        assert_eq!(
            database_format(b"\x00\x01\x00\x00Standard Jet DB\x00"),
            Some(".mdb")
        );
        assert_eq!(database_format(b"PK\x03\x04"), None);
        assert_eq!(database_format(b"\x00\x01\x00\x00Standard"), None);
        assert_eq!(database_format(b""), None);
    }

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0x00, 0xAB, 0xFF]), "00abff");
    }
}
