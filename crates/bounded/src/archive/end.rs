//! Fixed-width ZIP32 preflight.

use std::io::{self, Read, Seek, SeekFrom};

const END_BYTES: usize = 22;
const END_SIGNATURE: [u8; 4] = *b"PK\x05\x06";
const RECORD_BYTES: usize = 46;
const RECORD_SIGNATURE: [u8; 4] = *b"PK\x01\x02";
// A qualified name of 1,024 four-byte scalars and 256 bytes of surrounding path.
const NAME_BYTES: u64 = 4_352;
// No extra fields or comments in the measured packages; keep the 64-byte minimum allowance.
const EXTRA_AND_COMMENT_BYTES: u64 = 64;
const MAX_CENTRAL_RECORD_BYTES: u64 = RECORD_BYTES as u64 + NAME_BYTES + EXTRA_AND_COMMENT_BYTES;

/// Why the fixed end record or the directory it describes was refused.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// Seeking or reading the archive bytes failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The stated entry count exceeds the supplied limit.
    #[error("the archive has {count} entries, more than the limit of {limit}")]
    TooManyEntries { count: usize, limit: usize },
    /// The directory does not have the supported bounded layout.
    #[error("{0}")]
    Layout(&'static str),
}

/// The checked bounds and the stated record count of a nonempty ZIP32 directory.
pub(crate) struct Directory {
    /// The entry count from the end record.
    pub(crate) count: usize,
    /// The first byte of the central directory.
    pub(crate) offset: u64,
    end: u64,
}

impl Directory {
    /// Read only the final ZIP32 end record.
    ///
    /// The default file limit needs neither ZIP64 sizes nor offsets. Refusing the count
    /// sentinel keeps the accepted record count below 65,535 even with a higher entry limit.
    ///
    /// # Errors
    ///
    /// Refuses unreadable or malformed end records, unsupported layouts and exceeded limits.
    pub(crate) fn read(
        reader: &mut (impl Read + Seek),
        bytes: u64,
        max_entries: usize,
        max_directory_bytes: u64,
    ) -> Result<Self, Error> {
        let end = bytes
            .checked_sub(END_BYTES as u64)
            .ok_or(Error::Layout("the archive has no final ZIP end record"))?;
        reader.seek(SeekFrom::Start(end))?;
        let mut record = [0; END_BYTES];
        reader.read_exact(&mut record)?;
        if !record.starts_with(&END_SIGNATURE) {
            return Err(Error::Layout("the archive has no final ZIP end record"));
        }
        if le16(&record, 20) != 0 {
            return Err(Error::Layout(
                "the ZIP end record declares an archive comment",
            ));
        }
        let total = le16(&record, 10);
        let size = le32(&record, 12);
        let offset = le32(&record, 16);
        if total == u16::MAX || size == u32::MAX || offset == u32::MAX {
            return Err(Error::Layout("ZIP64 template packages are not supported"));
        }
        if le16(&record, 4) != 0 || le16(&record, 6) != 0 || le16(&record, 8) != total {
            return Err(Error::Layout(
                "the ZIP end record does not describe one disk",
            ));
        }
        let count = usize::from(total);
        if count == 0 {
            return Err(Error::Layout("the ZIP end record declares no entries"));
        }
        if count > max_entries {
            return Err(Error::TooManyEntries {
                count,
                limit: max_entries,
            });
        }
        let size = u64::from(size);
        let offset = u64::from(offset);
        if offset.checked_add(size) != Some(end) {
            return Err(Error::Layout(
                "the central directory does not end at the ZIP end record",
            ));
        }
        if size > max_directory_bytes {
            return Err(Error::Layout(
                "the central directory exceeds its byte limit",
            ));
        }
        Ok(Self { count, offset, end })
    }

    /// The directory's checked length in bytes.
    pub(crate) fn byte_len(&self) -> u64 {
        self.end - self.offset
    }

    /// Check that the stated count and extents match the complete directory.
    ///
    /// Reads the directory sequentially with one seek, charging bytes and records to the caller.
    ///
    /// # Errors
    ///
    /// Refuses malformed or unreadable records, or a directory that is not covered exactly.
    /// Propagates the caller's cost refusal.
    pub(crate) fn walk<E: From<Error>>(
        &self,
        reader: &mut (impl Read + Seek),
        mut charge: impl FnMut(usize, u64) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut position = self.offset;
        let mut record = [0; RECORD_BYTES];
        let mut fields = [0; (NAME_BYTES + EXTRA_AND_COMMENT_BYTES) as usize];
        reader.seek(SeekFrom::Start(position)).map_err(Error::Io)?;
        for _ in 0..self.count {
            if self.end - position < RECORD_BYTES as u64 {
                return Err(Error::Layout("a central header extends beyond the directory").into());
            }
            reader.read_exact(&mut record).map_err(Error::Io)?;
            charge(RECORD_BYTES, 1)?;
            if !record.starts_with(&RECORD_SIGNATURE) {
                return Err(
                    Error::Layout("the central directory contains an invalid header").into(),
                );
            }
            let length = RECORD_BYTES as u64
                + u64::from(le16(&record, 28))
                + u64::from(le16(&record, 30))
                + u64::from(le16(&record, 32));
            if length > MAX_CENTRAL_RECORD_BYTES {
                return Err(Error::Layout("a central record exceeds its byte limit").into());
            }
            if length > self.end - position {
                return Err(Error::Layout("a central record extends beyond the directory").into());
            }
            let variable = length as usize - RECORD_BYTES;
            if variable != 0 {
                reader
                    .read_exact(&mut fields[..variable])
                    .map_err(Error::Io)?;
                charge(variable, 0)?;
            }
            position += length;
        }
        if position != self.end {
            return Err(Error::Layout("the central directory contains unlisted bytes").into());
        }
        Ok(())
    }
}

fn le16(bytes: &[u8], start: usize) -> u16 {
    u16::from_le_bytes([bytes[start], bytes[start + 1]])
}

fn le32(bytes: &[u8], start: usize) -> u32 {
    u32::from_le_bytes([
        bytes[start],
        bytes[start + 1],
        bytes[start + 2],
        bytes[start + 3],
    ])
}

// Access's default, so the moved test runs unchanged.
#[cfg(test)]
const DEFAULT_DIRECTORY_BYTES: u64 = 2_621_440;

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::working::Vec;

    fn end_record(count: u16, size: usize) -> [u8; END_BYTES] {
        let mut end = [0; END_BYTES];
        end[..4].copy_from_slice(&END_SIGNATURE);
        end[8..10].copy_from_slice(&count.to_le_bytes());
        end[10..12].copy_from_slice(&count.to_le_bytes());
        #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
        end[12..16].copy_from_slice(&u32::try_from(size).unwrap().to_le_bytes());
        end
    }

    fn record(name_len: u16) -> Vec<u8> {
        let mut bytes = vec![0; RECORD_BYTES + usize::from(name_len)];
        bytes[..4].copy_from_slice(&RECORD_SIGNATURE);
        bytes[28..30].copy_from_slice(&name_len.to_le_bytes());
        bytes
    }

    fn check(directory: &[u8], footer: &[u8]) -> Result<(), Error> {
        let mut input = Cursor::new([directory, footer].concat());
        let length = input.get_ref().len() as u64;
        Directory::read(&mut input, length, 1, DEFAULT_DIRECTORY_BYTES)?
            .walk(&mut input, |_, _| Ok(()))
    }

    #[test]
    fn a_central_record_has_its_own_byte_limit() {
        #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
        let boundary = u16::try_from(MAX_CENTRAL_RECORD_BYTES).unwrap();
        let name_at_limit = boundary - RECORD_BYTES as u16;
        let at_limit = record(name_at_limit);
        assert!(check(&at_limit, &end_record(1, at_limit.len())).is_ok());
        let over = record(name_at_limit + 1);
        assert!(matches!(
            check(&over, &end_record(1, over.len())),
            Err(Error::Layout("a central record exceeds its byte limit"))
        ));
    }
}
