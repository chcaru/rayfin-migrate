//! Errors of the template package file layer.

use std::path::PathBuf;

use rfm_bounded::archive::ArchiveError;

use crate::working::String;

/// Why a template package could not be read.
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
    #[error("cannot read the template package: {0}")]
    Io(#[from] std::io::Error),
    /// The file is an Access database, which this reader does not open.
    #[error(
        "{file_name:?} is an Access database ({format}), not a template package: open it in \
         Access and save it as a template (.accdt), then give that file"
    )]
    Database {
        /// The file name.
        file_name: String,
        /// The database format named in the file's header.
        format: &'static str,
    },
    /// The file is neither a zip archive nor an Access database.
    #[error("{file_name:?} is not an Access template package (a zip archive)")]
    UnrecognizedFormat {
        /// The file name.
        file_name: String,
    },
    /// The file is a zip archive that holds no `template/template.xml`.
    #[error(
        "{file_name:?} is a zip archive but not an Access template package: it has no \
         template/template.xml"
    )]
    NotATemplate {
        /// The file name.
        file_name: String,
    },
    /// The file looks like a zip archive but cannot be read as one.
    #[error("invalid template package: {0}")]
    Zip(#[from] zip::result::ZipError),
    /// The package exceeds [`Limits::max_package_bytes`](crate::Limits::max_package_bytes).
    #[error("the archive exceeds the package file limit of {limit} bytes")]
    PackageTooLarge {
        /// The configured package size limit in bytes.
        limit: u64,
    },
    /// The archive holds more entries than [`Limits::max_entries`](crate::Limits::max_entries).
    #[error("the archive has {count} entries, more than the limit of {limit}")]
    TooManyEntries {
        /// Number of entries in the archive.
        count: usize,
        /// The limit.
        limit: usize,
    },
    /// An archive entry name cannot be used as a safe relative document path.
    #[error("the archive contains an unsafe entry name")]
    UnsafeEntryName,
    /// More than one record in the central directory uses the same entry name.
    #[error("the archive contains duplicate entry names")]
    DuplicateEntryName,
    /// The archive's local headers or entry layout do not agree with the central directory.
    #[error("the archive's entry headers or layout do not agree with its directory")]
    InconsistentEntryHeaders,
    /// The local entry ranges overlap each other or extend into the central directory.
    #[error("the archive contains overlapping local entry ranges")]
    OverlappingEntryRanges,
    /// The local layout leaves a gap large enough for a fixed local header.
    #[error("the archive contains a gap large enough for an unlisted local header")]
    LocalEntryGap,
    /// A record named as a directory declares a non-zero uncompressed size.
    #[error("an archive directory record declares content")]
    DirectoryWithContent,
    /// The inventory exceeded the package-wide budget for uncompressed bytes.
    #[error("the template package exceeds the total uncompressed byte budget")]
    TotalContentLimit,
    /// The package exceeded its retention or work budget. No inventory was returned.
    #[error("ACC0002: the template package {0}")]
    Budget(crate::Spent),
}

impl From<ArchiveError> for Error {
    fn from(error: ArchiveError) -> Self {
        match error {
            ArchiveError::Io(error) => Self::Io(error),
            ArchiveError::Zip(error) => Self::Zip(error),
            ArchiveError::PackageTooLarge { limit } => Self::PackageTooLarge { limit },
            ArchiveError::TooManyEntries { count, limit } => Self::TooManyEntries { count, limit },
            ArchiveError::DuplicateEntryName => Self::DuplicateEntryName,
            ArchiveError::InconsistentEntryHeaders => Self::InconsistentEntryHeaders,
            ArchiveError::OverlappingEntryRanges => Self::OverlappingEntryRanges,
            ArchiveError::LocalEntryGap => Self::LocalEntryGap,
            ArchiveError::Budget(spent) => spent.into(),
        }
    }
}

impl From<crate::Spent> for Error {
    fn from(spent: crate::Spent) -> Self {
        Self::Budget(spent)
    }
}
