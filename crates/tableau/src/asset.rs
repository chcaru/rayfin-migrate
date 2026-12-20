//! Streaming access to the bytes of a packaged asset, such as a `.hyper` extract.

use std::io::{self, Read, Seek, SeekFrom};

use zip::ZipArchive;

use crate::{Error, Limits, is_zip_magic, normalize_entry_name, read_up_to};

/// Streams the content of the packaged asset `name` (as listed in [`crate::RawWorkbook::assets`])
/// to `consume`, without extracting anything to disk or holding the asset in memory.
///
/// `consume` receives a reader over the uncompressed bytes and the size declared by the archive.
/// The reader fails with [`io::ErrorKind::InvalidData`] once more than
/// [`Limits::max_content_bytes`] have been read, because the declared size is untrusted.
/// Whatever `consume` returns is passed through, so it can carry its own error type.
///
/// # Errors
///
/// [`Error::Io`] when reading fails before `consume` is called, [`Error::UnrecognizedFormat`]
/// when `reader` is not a zip archive, [`Error::Zip`] for a corrupt archive,
/// [`Error::TooManyEntries`] when the archive exceeds [`Limits::max_entries`],
/// [`Error::UnsafeEntryName`] for an unsafe entry name, [`Error::AssetNotFound`] when no file
/// entry has that name, and [`Error::TooLarge`] when the declared size exceeds
/// [`Limits::max_content_bytes`].
pub fn with_asset_reader<R, T>(
    mut reader: R,
    name: &str,
    limits: &Limits,
    consume: impl FnOnce(&mut dyn Read, u64) -> T,
) -> Result<T, Error>
where
    R: Read + Seek,
{
    let mut head = [0_u8; 64];
    let head_len = read_up_to(&mut reader, &mut head)?;
    if !is_zip_magic(&head[..head_len]) {
        return Err(Error::UnrecognizedFormat {
            file_name: name.to_owned(),
        });
    }
    reader.seek(SeekFrom::Start(0))?;

    let mut archive = ZipArchive::new(reader)?;
    if archive.len() > limits.max_entries {
        return Err(Error::TooManyEntries {
            count: archive.len(),
            limit: limits.max_entries,
        });
    }
    let mut found = None;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        if !entry.is_dir() && normalize_entry_name(&entry.name()?)? == name {
            found = Some((index, entry.size()));
            break;
        }
    }
    let Some((index, declared)) = found else {
        return Err(Error::AssetNotFound {
            name: name.to_owned(),
        });
    };
    if declared > limits.max_content_bytes {
        return Err(Error::TooLarge {
            name: name.to_owned(),
            limit: limits.max_content_bytes,
        });
    }
    let entry = archive.by_index(index)?;
    let mut capped = CappedReader {
        inner: entry,
        remaining: limits.max_content_bytes,
    };
    Ok(consume(&mut capped, declared))
}

/// Fails instead of returning more than `remaining` bytes.
struct CappedReader<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for CappedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let n64 = n as u64;
        if n64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the asset is larger than the content size limit",
            ));
        }
        self.remaining -= n64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_capped_reader_fails_past_the_limit() {
        let mut capped = CappedReader {
            inner: &[1_u8; 10][..],
            remaining: 4,
        };
        let mut buf = [0_u8; 3];
        assert_eq!(capped.read(&mut buf).unwrap(), 3);
        let error = capped.read(&mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
