//! Errors of the workbook file layer.

use std::path::PathBuf;

/// Why a workbook file could not be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file could not be opened.
    #[error("cannot open {}: {source}", path.display())]
    Open {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// Reading failed after the file was opened.
    #[error("cannot read the workbook: {0}")]
    Io(#[from] std::io::Error),
    /// The file is neither a zip archive nor an XML document.
    #[error(
        "{file_name:?} is neither a packaged workbook (zip archive) nor a workbook XML document"
    )]
    UnrecognizedFormat {
        /// The file name.
        file_name: String,
    },
    /// The file looks like a zip archive but cannot be read as one.
    #[error("invalid packaged workbook: {0}")]
    Zip(#[from] zip::result::ZipError),
    /// The archive holds more entries than [`Limits::max_entries`](crate::Limits::max_entries).
    #[error("the archive has {count} entries, more than the limit of {limit}")]
    TooManyEntries {
        /// Number of entries in the archive.
        count: usize,
        /// The limit.
        limit: usize,
    },
    /// An archive entry name is absolute or climbs out of the archive root.
    #[error("the archive contains an unsafe entry name {name:?}")]
    UnsafeEntryName {
        /// The name as stored in the archive.
        name: String,
    },
    /// The archive holds no `.twb` entry.
    #[error("the archive contains no .twb workbook")]
    NoWorkbook,
    /// The archive holds more than one `.twb` entry.
    #[error("the archive contains more than one .twb workbook: {}", names.join(", "))]
    MultipleWorkbooks {
        /// Names of the `.twb` entries, in archive order.
        names: Vec<String>,
    },
    /// A document is larger than [`Limits::max_twb_bytes`](crate::Limits::max_twb_bytes), or an
    /// archive holds more than [`Limits::max_content_bytes`](crate::Limits::max_content_bytes) of
    /// content.
    #[error("{name:?} is larger than the limit of {limit} bytes")]
    TooLarge {
        /// The file or entry name.
        name: String,
        /// The limit, in bytes.
        limit: u64,
    },
    /// The archive holds no file entry with the requested asset name.
    #[error("the archive contains no asset named {name:?}")]
    AssetNotFound {
        /// The requested name.
        name: String,
    },
    /// The `.twb` entry of an archive is not an XML document.
    #[error("archive entry {entry:?} is not an XML document")]
    NotXml {
        /// The entry name.
        entry: String,
    },
    /// The workbook document uses an encoding other than UTF-8.
    #[error("{document:?} is encoded as {encoding}; only UTF-8 is supported")]
    UnsupportedEncoding {
        /// The file or entry name.
        document: String,
        /// The detected encoding.
        encoding: &'static str,
    },
    /// The workbook document is not valid UTF-8.
    #[error("{document:?} is not valid UTF-8 (first invalid byte at offset {valid_up_to})")]
    InvalidUtf8 {
        /// The file or entry name.
        document: String,
        /// Offset of the first invalid byte, after any byte-order mark.
        valid_up_to: usize,
    },
}
