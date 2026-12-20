//! Reader for Tableau workbooks.
//!
//! Two layers. The file layer: [`open`] accepts a workbook (`.twb`, plain XML) or a
//! packaged workbook (`.twbx`, a zip archive holding exactly one `.twb` plus assets such as
//! extracts and images) and returns the workbook XML, the list of packaged assets and facts
//! about the source file. The format is detected from the content, not the file extension.
//!
//! Archives are never extracted to disk. Entries are inspected in memory, the workbook entry is
//! read under a size cap ([`Limits`]), and entry names that could escape a directory are
//! rejected. Malformed input produces an [`Error`], never a panic.
//!
//! [`content_sha256`] identifies a workbook by its content, independently of archive metadata
//! such as entry timestamps.
//!
//! The extraction layer: [`extract`] turns the workbook XML into the typed source IR
//! ([`rfm_ir::workbook::Workbook`]) with diagnostics and a coverage report; see the
//! [`extract`](mod@extract) module.

mod asset;
mod error;
pub mod extract;

use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

pub use asset::with_asset_reader;
pub use error::Error;
pub use extract::{ExtractError, ExtractOptions, Extraction, extract, extract_with};

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// A workbook as read from its file, before any parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawWorkbook {
    /// The workbook XML document, without a byte-order mark.
    pub xml: String,
    /// Packaged assets other than the workbook itself, sorted by name. Empty for a plain `.twb`.
    pub assets: Vec<Asset>,
    /// Facts about the source file.
    pub source: SourceInfo,
}

/// A file packaged alongside the workbook in a `.twbx`. Directory entries are not assets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    /// Path inside the archive, with `/` separators.
    pub name: String,
    /// Uncompressed size in bytes, as declared by the archive.
    pub size: u64,
}

impl Asset {
    /// The file extension of the asset name, if any (without the dot, case preserved).
    #[must_use]
    pub fn extension(&self) -> Option<&str> {
        let file_name = self.name.rsplit('/').next().unwrap_or(&self.name);
        match file_name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => Some(extension),
            _ => None,
        }
    }
}

/// Facts about the file a workbook was read from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    /// File name, without any directory.
    pub file_name: String,
    /// Lowercase hexadecimal SHA-256 of the whole file as read (the archive, for a `.twbx`).
    pub sha256: String,
    /// Size in bytes of the workbook XML document as stored, including any byte-order mark.
    pub twb_bytes: u64,
    /// Whether the file is a packaged workbook (zip archive).
    pub packaged: bool,
}

/// Resource limits applied while reading untrusted files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest workbook XML document accepted, in bytes.
    pub max_twb_bytes: u64,
    /// Largest number of entries accepted in an archive.
    pub max_entries: usize,
    /// Largest total uncompressed size hashed by [`content_sha256`], in bytes.
    pub max_content_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_twb_bytes: 512 * 1024 * 1024,
            max_entries: 100_000,
            max_content_bytes: 8 * 1024 * 1024 * 1024,
        }
    }
}

/// Reads a `.twb` or `.twbx` file with default [`Limits`].
///
/// # Errors
///
/// See [`Error`]: the file cannot be read, is neither a zip archive nor an XML document, the
/// archive does not hold exactly one `.twb`, an entry name is unsafe, a limit is exceeded, or the
/// workbook XML is not UTF-8.
pub fn open(path: impl AsRef<Path>) -> Result<RawWorkbook, Error> {
    open_with(path, &Limits::default())
}

/// Reads a `.twb` or `.twbx` file with the given limits.
///
/// # Errors
///
/// As for [`open`].
pub fn open_with(path: impl AsRef<Path>, limits: &Limits) -> Result<RawWorkbook, Error> {
    let path = path.as_ref();
    let file = std::fs::File::open(path).map_err(|source| Error::Open {
        path: path.to_path_buf(),
        source,
    })?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    read(io::BufReader::new(file), &file_name, limits)
}

/// Reads a workbook from any seekable source. `file_name` is recorded in [`SourceInfo`].
///
/// # Errors
///
/// As for [`open`].
pub fn read<R: Read + Seek>(
    mut reader: R,
    file_name: &str,
    limits: &Limits,
) -> Result<RawWorkbook, Error> {
    let mut head = [0_u8; 64];
    let head_len = read_up_to(&mut reader, &mut head)?;
    let head = &head[..head_len];
    reader.seek(SeekFrom::Start(0))?;

    if is_zip_magic(head) {
        read_package(reader, file_name, limits)
    } else if looks_like_xml(head) || is_blank(head) {
        read_plain(reader, file_name, limits)
    } else {
        // Rejected from the first bytes, so a large unrelated file is never read whole.
        Err(Error::UnrecognizedFormat {
            file_name: file_name.to_owned(),
        })
    }
}

/// Domain separator of the content digest; bump the version if the construction ever changes.
const CONTENT_DIGEST_DOMAIN: &[u8] = b"rfm-tableau content digest v1\0";

/// Computes a digest of the content of a workbook file that ignores archive metadata.
///
/// [`SourceInfo::sha256`] hashes the file as it is, so two archives with identical entries but
/// different entry timestamps, compression levels or entry order hash differently. (Some
/// publishing services stamp the download time into every archive they serve.) This digest is
/// stable across such differences and changes whenever an entry name or entry content changes.
///
/// For a packaged workbook it is the lowercase hexadecimal SHA-256 of a domain separator followed
/// by, for each file entry sorted by normalized name, the name, a NUL byte and the SHA-256 of the
/// uncompressed entry content. Directory entries are ignored. For a plain workbook it is the
/// SHA-256 of the file, the same as [`SourceInfo::sha256`].
///
/// Entry contents are streamed through the hash and never held in memory whole.
///
/// # Errors
///
/// As for [`read`], except that the archive is not required to hold exactly one `.twb`. Also
/// fails with [`Error::TooLarge`] when the archive holds more than
/// [`Limits::max_content_bytes`] of uncompressed content, and with [`Error::Zip`] when an entry
/// is corrupt.
pub fn content_sha256<R: Read + Seek>(
    mut reader: R,
    file_name: &str,
    limits: &Limits,
) -> Result<String, Error> {
    let mut head = [0_u8; 64];
    let head_len = read_up_to(&mut reader, &mut head)?;
    let is_zip = is_zip_magic(&head[..head_len]);
    reader.seek(SeekFrom::Start(0))?;
    if !is_zip {
        return Ok(hex(&digest_stream(&mut reader)?));
    }

    let mut archive = ZipArchive::new(reader)?;
    if archive.len() > limits.max_entries {
        return Err(Error::TooManyEntries {
            count: archive.len(),
            limit: limits.max_entries,
        });
    }
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        if !entry.is_dir() {
            entries.push((normalize_entry_name(&entry.name()?)?, index));
        }
    }
    // Sorting by (name, index) keeps the result deterministic even with duplicate names.
    entries.sort();

    let mut hasher = Sha256::new();
    hasher.update(CONTENT_DIGEST_DOMAIN);
    let mut budget = limits.max_content_bytes;
    for (name, index) in entries {
        let entry = archive.by_index(index)?;
        // The declared size is untrusted, so the budget is enforced on the bytes actually read.
        let mut capped = entry.take(budget.saturating_add(1));
        let digest = digest_stream(&mut capped)?;
        let read = budget.saturating_add(1) - capped.limit();
        if read > budget {
            return Err(Error::TooLarge {
                name: file_name.to_owned(),
                limit: limits.max_content_bytes,
            });
        }
        budget -= read;
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(digest);
    }
    Ok(hex(&hasher.finalize()))
}

fn read_plain<R: Read>(reader: R, file_name: &str, limits: &Limits) -> Result<RawWorkbook, Error> {
    let bytes = read_capped(reader, limits.max_twb_bytes, file_name)?;
    if !looks_like_xml(&bytes) {
        return Err(Error::UnrecognizedFormat {
            file_name: file_name.to_owned(),
        });
    }
    let sha256 = hex(&Sha256::digest(&bytes));
    let twb_bytes = bytes.len() as u64;
    Ok(RawWorkbook {
        xml: decode_xml(bytes, file_name)?,
        assets: Vec::new(),
        source: SourceInfo {
            file_name: file_name.to_owned(),
            sha256,
            twb_bytes,
            packaged: false,
        },
    })
}

fn read_package<R: Read + Seek>(
    mut reader: R,
    file_name: &str,
    limits: &Limits,
) -> Result<RawWorkbook, Error> {
    let sha256 = sha256_of_stream(&mut reader)?;
    reader.seek(SeekFrom::Start(0))?;

    let mut archive = ZipArchive::new(reader)?;
    if archive.len() > limits.max_entries {
        return Err(Error::TooManyEntries {
            count: archive.len(),
            limit: limits.max_entries,
        });
    }

    let mut workbooks = Vec::new();
    let mut assets = Vec::new();
    for index in 0..archive.len() {
        // The raw view gives metadata without decompressing anything.
        let entry = archive.by_index_raw(index)?;
        let name = normalize_entry_name(&entry.name()?)?;
        if entry.is_dir() {
            // Directory entries carry no content; their files are listed separately.
            continue;
        }
        if is_workbook_name(&name) {
            workbooks.push((index, name));
        } else {
            assets.push(Asset {
                name,
                size: entry.size(),
            });
        }
    }

    let (index, name) = match workbooks.len() {
        0 => return Err(Error::NoWorkbook),
        1 => workbooks.swap_remove(0),
        _ => {
            return Err(Error::MultipleWorkbooks {
                names: workbooks.into_iter().map(|(_, name)| name).collect(),
            });
        }
    };

    let entry = archive.by_index(index)?;
    if entry.size() > limits.max_twb_bytes {
        return Err(Error::TooLarge {
            name,
            limit: limits.max_twb_bytes,
        });
    }
    // The declared size is untrusted, so the read is capped independently of it.
    let bytes = read_capped(entry, limits.max_twb_bytes, &name)?;
    if !looks_like_xml(&bytes) {
        return Err(Error::NotXml { entry: name });
    }
    let twb_bytes = bytes.len() as u64;
    let xml = decode_xml(bytes, &name)?;

    assets.sort();
    Ok(RawWorkbook {
        xml,
        assets,
        source: SourceInfo {
            file_name: file_name.to_owned(),
            sha256,
            twb_bytes,
            packaged: true,
        },
    })
}

/// Zip archives start with a local file header, or with the end-of-central-directory record
/// when empty.
fn is_zip_magic(head: &[u8]) -> bool {
    head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06")
}

/// Whether `head` holds nothing but an optional UTF-8 byte-order mark and whitespace, so the
/// format cannot be decided from it yet.
fn is_blank(head: &[u8]) -> bool {
    let body = head.strip_prefix(UTF8_BOM).unwrap_or(head);
    body.iter().all(u8::is_ascii_whitespace)
}

fn is_workbook_name(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("twb"))
}

/// Normalizes separators to `/` and rejects names that are absolute or climb out of the archive
/// root. Nothing is ever extracted, but such names only occur in malicious or corrupt archives,
/// and accepting them would hand the hazard to whoever consumes the asset list.
fn normalize_entry_name(name: &str) -> Result<String, Error> {
    let normalized = name.replace('\\', "/");
    let bytes = normalized.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let unsafe_name = normalized.is_empty()
        || normalized.contains('\0')
        || normalized.starts_with('/')
        || has_drive
        || normalized.split('/').any(|component| component == "..");
    if unsafe_name {
        Err(Error::UnsafeEntryName {
            name: name.to_owned(),
        })
    } else {
        Ok(normalized)
    }
}

/// Whether the document starts, after an optional byte-order mark and whitespace, with `<`.
/// UTF-16 documents (which start with a UTF-16 byte-order mark) also count, so that they get a
/// precise encoding error instead of a generic one.
fn looks_like_xml(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        return true;
    }
    let body = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    body.iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|&b| b == b'<')
}

fn decode_xml(mut bytes: Vec<u8>, document: &str) -> Result<String, Error> {
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        return Err(Error::UnsupportedEncoding {
            document: document.to_owned(),
            encoding: "UTF-16",
        });
    }
    if bytes.starts_with(UTF8_BOM) {
        bytes.drain(..UTF8_BOM.len());
    }
    String::from_utf8(bytes).map_err(|e| Error::InvalidUtf8 {
        document: document.to_owned(),
        valid_up_to: e.utf8_error().valid_up_to(),
    })
}

fn read_capped<R: Read>(reader: R, limit: u64, name: &str) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::TooLarge {
            name: name.to_owned(),
            limit,
        });
    }
    Ok(bytes)
}

fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn sha256_of_stream<R: Read>(reader: &mut R) -> io::Result<String> {
    Ok(hex(&digest_stream(reader)?))
}

fn digest_stream<R: Read>(reader: &mut R) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hasher.finalize().into())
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
    fn entry_names_are_normalized_or_rejected() {
        assert_eq!(normalize_entry_name("Data\\a.csv").unwrap(), "Data/a.csv");
        assert_eq!(normalize_entry_name("a/./b..c").unwrap(), "a/./b..c");
        for bad in [
            "",
            "../evil.twb",
            "a/../../evil",
            "a\\..\\evil",
            "/etc/passwd",
            "\\server\\share",
            "C:/Windows/evil.dll",
            "c:evil",
            "nul\0byte",
        ] {
            assert!(
                matches!(
                    normalize_entry_name(bad),
                    Err(Error::UnsafeEntryName { .. })
                ),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn workbook_names_match_the_extension_case_insensitively() {
        assert!(is_workbook_name("Book.twb"));
        assert!(is_workbook_name("dir/Book.TWB"));
        assert!(!is_workbook_name("Book.twbx"));
        assert!(!is_workbook_name("Book.twb.bak"));
    }

    #[test]
    fn asset_extension() {
        let asset = |name: &str| Asset {
            name: name.to_owned(),
            size: 0,
        };
        assert_eq!(asset("Data/x.Hyper").extension(), Some("Hyper"));
        assert_eq!(asset("Image/a.b.png").extension(), Some("png"));
        assert_eq!(asset("Data/README").extension(), None);
        assert_eq!(asset("Data/.hidden").extension(), None);
        assert_eq!(asset("Data.d/file").extension(), None);
    }

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0x00, 0xAB, 0x0F, 0xF0]), "00ab0ff0");
    }
}
