use std::io::{Read, Seek};

use zip::ZipArchive;

use crate::working::{String, Vec};

/// Why an archive entry could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EntryError {
    /// The entry exceeds its individual size limit.
    #[error("The part exceeds the uncompressed size limit and was not read.")]
    TooLarge,
    /// The archive exceeds the total number of uncompressed bytes it may read.
    #[error("The archive exceeds the total uncompressed byte limit.")]
    TotalLimit,
    /// The entry could not be decompressed or was not found.
    #[error("The part could not be decompressed.")]
    Unreadable,
    /// The entry is not valid UTF-8.
    #[error("The part is not valid UTF-8.")]
    Utf8,
    /// The entry is not valid UTF-16 little-endian text.
    #[error("The part is not valid UTF-16 little-endian text.")]
    Utf16,
}

pub(super) fn read_text<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    index: usize,
    size: u64,
    limit: u64,
    remaining: &mut u64,
) -> Result<String, EntryError> {
    decode(read_bytes(archive, index, size, limit, remaining)?)
}

pub(super) fn read_bytes<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    index: usize,
    size: u64,
    limit: u64,
    remaining: &mut u64,
) -> Result<Vec<u8>, EntryError> {
    if size > limit {
        return Err(EntryError::TooLarge);
    }
    let entry = archive
        .by_index(index)
        .map_err(|_| EntryError::Unreadable)?;
    read_limited(entry, limit, remaining)
}

fn read_limited(reader: impl Read, limit: u64, remaining: &mut u64) -> Result<Vec<u8>, EntryError> {
    let mut bytes = Vec::new();
    let result = reader
        .take(limit.min(*remaining).saturating_add(1))
        .read_to_end(&mut bytes);
    // Count the bytes already produced even when the part exceeded its limit or failed to read.
    let Some(left) = remaining.checked_sub(bytes.len() as u64) else {
        *remaining = 0;
        return Err(EntryError::TotalLimit);
    };
    *remaining = left;
    if bytes.len() as u64 > limit {
        return Err(EntryError::TooLarge);
    }
    result.map_err(|_| EntryError::Unreadable)?;
    Ok(bytes)
}

fn decode(mut bytes: Vec<u8>) -> Result<String, EntryError> {
    if let Some(text) = bytes.strip_prefix(b"\xff\xfe") {
        return decode_utf16(text);
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    } else if bytes.get(1) == Some(&0) {
        return decode_utf16(&bytes);
    }
    String::from_utf8(bytes).map_err(|_| EntryError::Utf8)
}

fn decode_utf16(bytes: &[u8]) -> Result<String, EntryError> {
    let (units, trailing) = bytes.as_chunks::<2>();
    if !trailing.is_empty() {
        return Err(EntryError::Utf16);
    }
    char::decode_utf16(units.iter().copied().map(u16::from_le_bytes))
        .collect::<Result<_, _>>()
        .map_err(|_| EntryError::Utf16)
}

#[cfg(test)]
mod tests {
    use super::EntryError as PartError;
    use super::*;

    #[test]
    fn detects_each_encoding_without_rewriting_line_breaks() {
        let cases: [(&[u8], &str); 4] = [
            (b"\xff\xfeA\x00\r\x00\n\x00", "A\r\n"),
            (b"\xef\xbb\xbfA\x00", "A\0"),
            (b"<\x00A\x00>\x00\n\x00", "<A>\n"),
            ("Ü\r\n".as_bytes(), "Ü\r\n"),
        ];
        for (bytes, expected) in cases {
            assert_eq!(decode(bytes.to_vec()).unwrap(), expected);
        }
    }

    #[test]
    fn refuses_invalid_utf8_odd_utf16_and_unpaired_surrogates() {
        assert_eq!(decode(Vec::from([0xed, 0xa0, 0x80])), Err(PartError::Utf8));
        assert_eq!(decode(Vec::from([0xff, 0xfe, b'A'])), Err(PartError::Utf16));
        assert_eq!(
            decode(Vec::from([0xff, 0xfe, 0, 0xd8])),
            Err(PartError::Utf16)
        );
        assert_eq!(decode(Vec::from([b'<', 0, 0, 0xdc])), Err(PartError::Utf16));
    }

    #[test]
    fn limits_the_number_of_bytes_taken_from_a_reader() {
        let mut reader = &b"1234567890"[..];
        let mut budget = 11;
        assert_eq!(
            read_limited(&mut reader, 4, &mut budget),
            Err(PartError::TooLarge)
        );
        assert_eq!(reader, b"67890");
        assert_eq!(read_limited(reader, 5, &mut budget).unwrap(), b"67890");
        assert_eq!(budget, 1);
        assert_eq!(
            read_limited(&b"xy"[..], 4, &mut budget),
            Err(PartError::TotalLimit)
        );
    }
}
