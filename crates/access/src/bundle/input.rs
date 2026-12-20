use std::fs::{self, File, Metadata};
use std::io::{self, BufRead as _, BufReader, Read as _, Take};
use std::path::{Path, PathBuf};

use rfm_bounded::budget::Budget;
use sha2::{Digest as _, Sha256};

use super::{BundleFile, Error, Sha256Digest};

const BUFFER_BYTES: usize = 8 * 1024;

pub(super) fn join(dir: &Path, name: &str, budget: &Budget) -> Result<PathBuf, Error> {
    budget.charge(2 * (dir.as_os_str().len() + name.len() + 1) as u64)?;
    Ok(dir.join(name))
}

pub(super) fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;

        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

pub(super) fn read_error(file: BundleFile, error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::NotFound if file == BundleFile::Oracle => Error::MissingOracle,
        io::ErrorKind::NotFound => Error::MissingFile(file),
        kind => Error::ReadFile { file, kind },
    }
}

fn check_metadata(metadata: &Metadata, file: BundleFile, max_bytes: u64) -> Result<(), Error> {
    if !metadata.is_file() || is_link(metadata) {
        return Err(Error::UnexpectedEntry);
    }
    if metadata.len() > max_bytes {
        return Err(Error::ByteLimit(file));
    }
    Ok(())
}

pub(super) struct CheckedFile {
    pub(super) handle: File,
    pub(super) bytes: u64,
}

pub(super) fn open(
    dir: &Path,
    name: &str,
    file: BundleFile,
    max_bytes: u64,
    budget: &Budget,
) -> Result<CheckedFile, Error> {
    let path = join(dir, name, budget)?;
    budget.step(3)?;
    let before = fs::symlink_metadata(&path).map_err(|error| read_error(file, error))?;
    check_metadata(&before, file, max_bytes)?;
    let handle = File::open(&path).map_err(|error| read_error(file, error))?;
    let opened = handle.metadata().map_err(|error| read_error(file, error))?;
    check_metadata(&opened, file, max_bytes)?;
    if opened.len() != before.len() {
        return Err(Error::UnexpectedEntry);
    }
    Ok(CheckedFile {
        handle,
        bytes: opened.len(),
    })
}

pub(super) fn read_file(
    dir: &Path,
    name: &str,
    file: BundleFile,
    max_bytes: u64,
    budget: &Budget,
) -> Result<Vec<u8>, Error> {
    let CheckedFile { mut handle, bytes } = open(dir, name, file, max_bytes, budget)?;
    budget.charge(bytes)?;
    budget.work(bytes as usize)?;
    let mut content = vec![0; bytes as usize];
    handle
        .read_exact(&mut content)
        .map_err(|error| read_error(file, error))?;
    require_eof(&mut handle, file, bytes, max_bytes, budget)?;
    Ok(content)
}

fn require_eof(
    handle: &mut File,
    file: BundleFile,
    bytes: u64,
    max_bytes: u64,
    budget: &Budget,
) -> Result<(), Error> {
    budget.step(1)?;
    if handle
        .read(&mut [0])
        .map_err(|error| read_error(file, error))?
        != 0
    {
        return Err(if bytes == max_bytes {
            Error::ByteLimit(file)
        } else {
            Error::UnexpectedEntry
        });
    }
    Ok(())
}

pub(super) struct Lines<'a> {
    file: BundleFile,
    bytes: u64,
    left: u64,
    max_bytes: u64,
    budget: &'a Budget,
    reader: BufReader<Take<File>>,
    line: Vec<u8>,
    line_limit: usize,
    digest: Sha256,
    prefix: [u8; 3],
    prefix_len: usize,
}

impl<'a> Lines<'a> {
    pub(super) fn new(
        opened: CheckedFile,
        file: BundleFile,
        max_bytes: u64,
        line_limit: usize,
        budget: &'a Budget,
    ) -> Result<Self, Error> {
        let CheckedFile { handle, bytes } = opened;
        let buffer_bytes = (bytes as usize).min(BUFFER_BYTES);
        let line_bytes = (bytes as usize).min(line_limit);
        budget.charge((buffer_bytes + line_bytes) as u64)?;
        budget.work(2 * bytes as usize)?;
        Ok(Self {
            file,
            bytes,
            left: bytes,
            max_bytes,
            budget,
            reader: BufReader::with_capacity(buffer_bytes, handle.take(bytes)),
            line: Vec::with_capacity(line_bytes),
            line_limit,
            digest: Sha256::new(),
            prefix: [0; 3],
            prefix_len: 0,
        })
    }

    pub(super) fn line(&mut self, number: u64) -> Result<Option<&[u8]>, Error> {
        self.line.clear();
        while self.has_remaining() {
            if self.scan(Some(number))? {
                break;
            }
        }
        self.check_prefix()?;
        Ok((!self.line.is_empty()).then_some(&self.line))
    }

    pub(super) fn has_remaining(&self) -> bool {
        self.left != 0
    }

    pub(super) fn verify(mut self, expected: Sha256Digest) -> Result<(), Error> {
        while self.has_remaining() {
            self.scan(None)?;
        }
        self.check_prefix()?;
        require_eof(
            &mut self.reader.into_inner().into_inner(),
            self.file,
            self.bytes,
            self.max_bytes,
            self.budget,
        )?;
        if Sha256Digest::from_bytes(self.digest.finalize().into()) != expected {
            return Err(Error::DigestMismatch(self.file));
        }
        Ok(())
    }

    fn check_prefix(&self) -> Result<(), Error> {
        if super::rows::starts_with_mark(&self.prefix[..self.prefix_len]) {
            return Err(Error::ByteOrderMark(self.file));
        }
        Ok(())
    }

    fn scan(&mut self, line: Option<u64>) -> Result<bool, Error> {
        if self.reader.buffer().is_empty() {
            self.budget.step(1)?;
        }
        let buffered = self
            .reader
            .fill_buf()
            .map_err(|error| read_error(self.file, error))?;
        if buffered.is_empty() {
            return Err(read_error(self.file, io::ErrorKind::UnexpectedEof.into()));
        }
        let mut used = buffered;
        let mut newline = false;
        if let Some(number) = line {
            if let Some(end) = buffered.iter().position(|&byte| byte == b'\n') {
                used = &buffered[..=end];
                newline = true;
            }
            if self.line.len() + used.len() > self.line_limit {
                return Err(match self.file {
                    BundleFile::TableHashes(table) => Error::RowHash {
                        table,
                        line: number,
                    },
                    file => Error::RowLimit(file),
                });
            }
            self.line.extend_from_slice(used);
        }
        let n = (self.prefix.len() - self.prefix_len).min(used.len());
        self.prefix[self.prefix_len..self.prefix_len + n].copy_from_slice(&used[..n]);
        self.prefix_len += n;
        self.digest.update(used);
        let consumed = used.len();
        self.reader.consume(consumed);
        self.left -= consumed as u64;
        Ok(newline)
    }
}
