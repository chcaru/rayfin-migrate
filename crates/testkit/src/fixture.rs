//! Synthetic workbook fixtures.

use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

/// `version` attribute written by [`workbook_xml`] when none is given.
pub const SYNTHETIC_VERSION: &str = "18.1";

/// `source-build` attribute written by [`workbook_xml`] when none is given.
pub const SYNTHETIC_SOURCE_BUILD: &str = "0.0.0 (synthetic)";

/// A minimal, synthetic workbook document with the given root attributes.
#[must_use]
pub fn workbook_xml(version: &str, source_build: &str) -> String {
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>\n\
         <workbook source-build='{source_build}' version='{version}' \
         xmlns:user='http://www.tableausoftware.com/xml/user'>\n\
         \x20 <datasources />\n\
         \x20 <worksheets />\n\
         </workbook>\n"
    )
}

#[derive(Debug, Clone)]
enum Entry {
    File { name: String, data: Vec<u8> },
    Directory { name: String },
}

/// Builds a packaged workbook (a zip archive) entry by entry, byte-for-byte reproducibly.
///
/// Entries are written in the order they are added, deflated, with a fixed timestamp. Names are
/// written exactly as given, so tests can build malformed archives too.
///
/// ```
/// use rfm_testkit::{SYNTHETIC_SOURCE_BUILD, SYNTHETIC_VERSION, TwbxBuilder, workbook_xml};
///
/// let fixture = TwbxBuilder::new()
///     .file("Book.twb", workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD))
///     .file("Data/Extracts/book.hyper", vec![0_u8; 16])
///     .write_temp("book.twbx");
/// assert!(fixture.path().is_file());
/// ```
#[derive(Debug, Clone, Default)]
pub struct TwbxBuilder {
    entries: Vec<Entry>,
}

impl TwbxBuilder {
    /// An empty archive.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An archive holding a single synthetic workbook named `Book.twb`.
    #[must_use]
    pub fn minimal() -> Self {
        Self::new().file(
            "Book.twb",
            workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD),
        )
    }

    /// Adds a file entry.
    #[must_use]
    pub fn file(mut self, name: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        self.entries.push(Entry::File {
            name: name.into(),
            data: data.into(),
        });
        self
    }

    /// Replaces the contents of a file entry without moving it.
    ///
    /// # Panics
    ///
    /// Panics if there is no file entry with this name.
    #[must_use]
    pub fn replace_file(mut self, name: &str, data: impl Into<Vec<u8>>) -> Self {
        let index = self.file_index(name);
        self.entries[index] = Entry::File {
            name: name.to_owned(),
            data: data.into(),
        };
        self
    }

    /// Removes a file entry, retaining the relative order of the other entries.
    ///
    /// # Panics
    ///
    /// Panics if there is no file entry with this name.
    #[must_use]
    pub fn remove_file(mut self, name: &str) -> Self {
        let index = self.file_index(name);
        self.entries.remove(index);
        self
    }

    fn file_index(&self, name: &str) -> usize {
        self.entries
            .iter()
            .position(|entry| matches!(entry, Entry::File { name: path, .. } if path == name))
            .unwrap_or_else(|| panic!("no zip file entry {name:?}"))
    }

    /// Adds a directory entry.
    #[must_use]
    pub fn directory(mut self, name: impl Into<String>) -> Self {
        self.entries.push(Entry::Directory { name: name.into() });
        self
    }

    /// The archive bytes.
    ///
    /// # Panics
    ///
    /// Panics if the zip writer fails, which only happens for names it cannot encode.
    #[must_use]
    pub fn build(&self) -> Vec<u8> {
        // The writer records the system it runs on in every entry unless it is told one, so the
        // same fixture had other bytes, and another digest, on Windows than elsewhere.
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::DEFAULT)
            .system(zip::System::Dos);
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for entry in &self.entries {
            match entry {
                Entry::File { name, data } => {
                    zip.start_file(name.as_str(), options)
                        .unwrap_or_else(|e| panic!("cannot add zip entry {name:?}: {e}"));
                    zip.write_all(data).expect("writing to memory cannot fail");
                }
                Entry::Directory { name } => {
                    zip.add_directory(name.as_str(), options)
                        .unwrap_or_else(|e| panic!("cannot add zip directory {name:?}: {e}"));
                }
            }
        }
        zip.finish()
            .expect("finishing an in-memory zip cannot fail")
            .into_inner()
    }

    /// Writes the archive to a new temporary directory as `file_name`.
    #[must_use]
    pub fn write_temp(&self, file_name: &str) -> Fixture {
        Fixture::new(file_name, &self.build())
    }
}

/// A file in its own temporary directory, deleted when dropped.
#[derive(Debug)]
pub struct Fixture {
    dir: TempDir,
    path: PathBuf,
}

impl Fixture {
    /// Writes `contents` to `file_name` in a new temporary directory.
    ///
    /// # Panics
    ///
    /// Panics if the directory or file cannot be created.
    #[must_use]
    pub fn new(file_name: &str, contents: &[u8]) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rfm-fixture-")
            .tempdir()
            .expect("cannot create a temporary directory");
        let path = dir.path().join(file_name);
        std::fs::write(&path, contents)
            .unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
        Self { dir, path }
    }

    /// The path of the file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The temporary directory holding the file.
    #[must_use]
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_reproducible_archives() {
        let builder = TwbxBuilder::minimal()
            .directory("Data/")
            .file("Data/a.csv", "x\n1\n");
        let bytes = builder.build();
        assert!(bytes.starts_with(b"PK\x03\x04"));
        assert_eq!(bytes, builder.build());
    }

    #[test]
    fn records_the_same_system_on_every_platform() {
        let bytes = TwbxBuilder::new().file("a", "x").build();
        // A central header is its signature, then "version made by", whose second byte is
        // the system the archive says it was written on.
        let header = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        assert_eq!(bytes[header + 5], 0, "MS-DOS, wherever the test runs");
    }

    #[test]
    fn replaces_and_removes_files_without_reordering_the_rest() {
        let edited = TwbxBuilder::new()
            .file("first", "old")
            .file("second", "keep")
            .file("third", "remove")
            .replace_file("first", "new")
            .remove_file("third")
            .build();
        let expected = TwbxBuilder::new()
            .file("first", "new")
            .file("second", "keep")
            .build();
        assert_eq!(edited, expected);
    }

    #[test]
    fn fixture_is_removed_on_drop() {
        let fixture = Fixture::new("x.twb", b"<workbook/>");
        let dir = fixture.dir().to_path_buf();
        assert_eq!(std::fs::read(fixture.path()).unwrap(), b"<workbook/>");
        drop(fixture);
        assert!(!dir.exists());
    }
}
