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

mod design;
mod diagnose;
mod error;
mod extract;
mod macro_steps;
mod model;
mod names;
mod number;
mod objects;
mod part;
mod query_design;
mod resources;
mod statement;
mod tables;
mod text;
mod values;
mod vba;
mod working;
mod xml;

pub mod bundle;
pub mod codes;
pub mod coverage;
pub mod forms;
pub mod inventory;
pub mod kind;

use std::io::{self, Read, Seek};
use std::path::Path;

use rfm_ir::DocumentPath;
use serde::Serializer;

pub use diagnose::DiagnosticKey;
pub use error::Error;
pub use extract::{open_inventory, open_inventory_with, read_inventory};
pub use model::{Package, SourceInfo};
pub use part::{Part, PartKind};
use rfm_bounded::archive::{
    self as bounded_archive, Archive, ArchiveLimits, DIRECTORY_RETENTION_MULTIPLE,
};
use rfm_bounded::budget::Budget;
pub use rfm_bounded::budget::{BudgetUsed, Kept, KeptList, KeptMap, Spent};
use working::{String, Vec};

/// The part every template package has.
const TEMPLATE_PART: &str = "template/template.xml";

// Largest measured template file: 19,016,218 bytes. The default is 21.2 times that.
const DEFAULT_PACKAGE_BYTES: u64 = 384 * 1024 * 1024;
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
// The measured sample used 4,018,332 charged bytes. Round twenty times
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
    /// Maximum retained bytes charged to the package, including ZIP metadata, working state,
    /// and any subsequent forms projection.
    /// Defaults to 80 MiB, at least twenty times the measured sample's charge.
    pub max_kept_bytes: u64,
    /// Maximum steps charged while reading the package and projecting forms.
    /// Defaults to 586 million, at least a hundred times the steps of the measured sample's
    /// inventory read; a forms build charges the same counter and was not measured.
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

    fn archive(self) -> ArchiveLimits {
        ArchiveLimits {
            max_entries: self.max_entries,
            max_package_bytes: self.max_package_bytes,
            max_directory_bytes: self.max_directory_bytes,
            max_content_bytes: self.content_bytes(),
        }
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
) -> Result<(Archive<R>, Package, Vec<usize>), Error> {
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

    let archive = bounded_archive::open(reader, &limits.archive(), budget)?;
    let mut parts = KeptList::default();
    let mut indices = Vec::new();
    let mut has_template = false;
    for (at, entry) in archive.entries().iter().enumerate() {
        budget.step(1)?;
        let name = entry.name();
        let size = entry.size();
        budget.work(name.len())?;
        if let Some(directory) = name.strip_suffix('/') {
            document_path(budget, directory)?.ok_or(Error::UnsafeEntryName)?;
            if size != 0 {
                return Err(Error::DirectoryWithContent);
            }
            continue;
        }
        let part = Part::new(
            document_path(budget, name)?.ok_or(Error::UnsafeEntryName)?,
            size,
        );
        has_template |= part.name.as_str() == TEMPLATE_PART;
        budget.push(&mut parts, part)?;
        budget.record::<usize>()?;
        indices.push(at);
    }
    if !has_template {
        return Err(Error::NotATemplate {
            file_name: file_name.to_owned(),
        });
    }
    let package = Package {
        source: SourceInfo {
            file_name: budget.keep(file_name)?,
            sha256: budget.keep(archive.sha256())?,
            bytes: archive.bytes(),
        },
        parts,
    };
    Ok((archive, package, indices))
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
    serializer.serialize_newtype_struct(rfm_bounded::budget::TEXT_TAG, path.as_str())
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

fn invalid_read_count() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid reader byte count")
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
}
