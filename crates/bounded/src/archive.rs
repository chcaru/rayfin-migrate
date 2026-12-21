//! Preflight ZIP archives and read entries within a source's limits.

use std::io::{self, Read, Seek, SeekFrom};

use sha2::{Digest, Sha256};
use zip::ZipArchive;
use zip::read::{ArchiveOffset, Config};
use zip::result::ZipError;

use crate::budget::{Budget, Kept, Spent};
use crate::working::{String, Vec};

mod decode;
mod end;
pub use decode::EntryError;

/// The ZIP library is part of this crate's public surface through [`ArchiveError::Zip`].
pub use zip;

// Bound on what the locked ZIP library keeps per directory byte, from its retained types with
// the allocator's block counted for every allocation (32 bytes on the NT heap and glibc): the
// worst record the limits admit keeps 15.88 bytes per byte, a margin of 0.8 percent. A debug
// heap, with larger blocks, can exceed it. Ordinary archives peaked below 3.81 bytes per
// directory byte in release measurements.
/// Bytes charged for ZIP metadata per byte in the central directory.
pub const DIRECTORY_RETENTION_MULTIPLE: u64 = 16;

/// A source's limits for opening an archive and reading its contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
    /// Largest entry count accepted by the ZIP32 preflight.
    pub max_entries: usize,
    /// Largest on-disk archive size in bytes.
    pub max_package_bytes: u64,
    /// Largest central directory size in bytes.
    pub max_directory_bytes: u64,
    /// Largest total uncompressed size read from the archive.
    pub max_content_bytes: u64,
}

/// Why an archive could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    /// Reading or seeking in the archive failed.
    #[error("cannot read the archive: {0}")]
    Io(#[from] io::Error),
    /// The archive's ZIP layout or data is invalid.
    #[error("invalid archive: {0}")]
    Zip(#[from] ZipError),
    /// The on-disk archive exceeds the configured size limit.
    #[error("the archive exceeds the package file limit of {limit} bytes")]
    PackageTooLarge {
        /// The configured size limit in bytes.
        limit: u64,
    },
    /// The archive exceeds the configured entry count.
    #[error("the archive has {count} entries, more than the limit of {limit}")]
    TooManyEntries {
        /// The stated entry count.
        count: usize,
        /// The configured entry limit.
        limit: usize,
    },
    /// More than one record uses the same entry name.
    #[error("the archive contains duplicate entry names")]
    DuplicateEntryName,
    /// The local headers or layout disagree with the central directory.
    #[error("the archive's entry headers or layout do not agree with its directory")]
    InconsistentEntryHeaders,
    /// Local entries overlap each other or extend into the central directory.
    #[error("the archive contains overlapping local entry ranges")]
    OverlappingEntryRanges,
    /// The local layout leaves a gap large enough for a fixed local header.
    #[error("the archive contains a gap large enough for an unlisted local header")]
    LocalEntryGap,
    /// The archive exceeded its retention or work budget.
    #[error("the archive {0}")]
    Budget(#[from] Spent),
}

impl From<end::Error> for ArchiveError {
    fn from(error: end::Error) -> Self {
        match error {
            end::Error::Io(error) => Self::Io(error),
            end::Error::TooManyEntries { count, limit } => Self::TooManyEntries { count, limit },
            end::Error::Layout(message) => Self::Zip(ZipError::InvalidArchive(message.into())),
        }
    }
}

/// An archive entry; the archive's entries are sorted by decoded name.
pub struct Entry {
    name: Kept,
    size: u64,
    index: usize,
}

impl Entry {
    /// The decoded entry name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The stated uncompressed size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }
}

/// Decoded entry text that must be charged before it can be retained in output.
pub struct WorkingText(String);

impl WorkingText {
    /// Borrows the decoded UTF-8 text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Uncompressed entry bytes that must be charged before they can be retained in output.
pub struct WorkingBytes(Vec<u8>);

impl WorkingBytes {
    /// Borrows the uncompressed bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

/// A preflighted archive with a shared uncompressed content limit.
pub struct Archive<R> {
    zip: ZipArchive<R>,
    entries: Vec<Entry>,
    sha256: String,
    bytes: u64,
    remaining: u64,
}

impl<R: Read + Seek> Archive<R> {
    /// The checked entries, sorted by decoded name.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The lowercase SHA-256 of the archive bytes.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// The number of bytes read while computing the archive digest.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Reads and decodes the entry at position `at` in [`Self::entries`].
    ///
    /// # Errors
    ///
    /// Refuses unavailable entries, exceeded size limits and unreadable or invalid text.
    pub fn read_text(&mut self, at: usize, limit: u64) -> Result<WorkingText, EntryError> {
        let entry = self.entries.get(at).ok_or(EntryError::Unreadable)?;
        decode::read_text(
            &mut self.zip,
            entry.index,
            entry.size,
            limit,
            &mut self.remaining,
        )
        .map(WorkingText)
    }

    /// Reads the entry at position `at` in [`Self::entries`] without decoding it as text.
    ///
    /// # Errors
    ///
    /// Refuses unavailable entries, exceeded size limits and unreadable data.
    pub fn read_bytes(&mut self, at: usize, limit: u64) -> Result<WorkingBytes, EntryError> {
        let entry = self.entries.get(at).ok_or(EntryError::Unreadable)?;
        decode::read_bytes(
            &mut self.zip,
            entry.index,
            entry.size,
            limit,
            &mut self.remaining,
        )
        .map(WorkingBytes)
    }
}

/// Checks the ZIP layout, charges its cost and opens the archive.
///
/// # Errors
///
/// Refuses unreadable or inconsistent ZIP archives, exhausted budgets and exceeded limits.
pub fn open<R: Read + Seek>(
    mut reader: R,
    limits: &ArchiveLimits,
    budget: &Budget,
) -> Result<Archive<R>, ArchiveError> {
    let bytes = reader.seek(SeekFrom::End(0))?;
    if bytes > limits.max_package_bytes {
        return Err(ArchiveError::PackageTooLarge {
            limit: limits.max_package_bytes,
        });
    }
    let directory = end::Directory::read(
        &mut reader,
        bytes,
        limits.max_entries,
        limits.max_directory_bytes,
    )?;
    budget.charge(directory.byte_len() * DIRECTORY_RETENTION_MULTIPLE)?;
    directory.walk(&mut reader, |read, records| -> Result<(), ArchiveError> {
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
        return Err(ArchiveError::DuplicateEntryName);
    }
    if archive.len() != directory.count {
        return Err(ArchiveError::InconsistentEntryHeaders);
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
        .map_err(|_| ArchiveError::InconsistentEntryHeaders)?;
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        budget.step(1)?;
        // The raw view gives metadata without decompressing anything.
        let entry = archive.by_index_raw(index)?;
        budget.work(entry.name_raw().len())?;
        budget.record::<Entry>()?;
        entries.push(Entry {
            name: budget.keep(&entry.name()?)?,
            size: entry.size(),
            index,
        });
    }
    // ZIP's duplicate check compares bytes. Check decoded names before discarding directories.
    budget.sorting(entries.iter().map(|entry| entry.name.len()))?;
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    for pair in entries.windows(2) {
        budget.step(1)?;
        budget.work(pair[0].name.len().min(pair[1].name.len()))?;
        if pair[0].name == pair[1].name {
            return Err(ArchiveError::DuplicateEntryName);
        }
    }
    Ok(Archive {
        zip: archive,
        entries,
        sha256,
        bytes,
        remaining: limits.max_content_bytes,
    })
}

fn validate_local_layout<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    directory_offset: u64,
    budget: &Budget,
) -> Result<(), ArchiveError> {
    const LOCAL_HEADER_BYTES: u64 = 30;
    const BUFFER_REFILL_BYTES: u64 = 8_192;
    // The preflight bounds this temporary list to one fixed-width pair per ZIP32 entry.
    let mut ranges = Vec::with_capacity(archive.len());
    for index in budget.visits(0..archive.len()) {
        let entry = archive
            .by_index_raw(index?)
            .map_err(|_| ArchiveError::InconsistentEntryHeaders)?;
        let start = entry.header_start();
        let data = entry
            .data_start()
            .ok_or(ArchiveError::InconsistentEntryHeaders)?;
        let work = data
            .checked_sub(start)
            .and_then(|length| length.checked_add(BUFFER_REFILL_BYTES))
            .ok_or(ArchiveError::InconsistentEntryHeaders)?;
        budget.step(work.div_ceil(64))?;
        let end = data
            .checked_add(entry.compressed_size())
            .ok_or(ArchiveError::InconsistentEntryHeaders)?;
        if end > directory_offset {
            return Err(ArchiveError::OverlappingEntryRanges);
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
            .ok_or(ArchiveError::OverlappingEntryRanges)?;
        if gap >= LOCAL_HEADER_BYTES {
            return Err(ArchiveError::LocalEntryGap);
        }
        previous_end = end;
    }
    Ok(())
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
fn digest_stream<R: Read>(budget: &Budget, reader: &mut R) -> Result<(String, u64), ArchiveError> {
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
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0x00, 0xAB, 0xFF]), "00abff");
    }
}
