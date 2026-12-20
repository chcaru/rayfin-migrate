//! Samples of a source other than Tableau workbooks: public files listed in
//! `corpus/<source>/manifest.toml`, fetched by URL into `corpus/<source>/files/` (gitignored) by
//! `cargo xtask corpus fetch --source <source>`, with their digests pinned in
//! `corpus/<source>/manifest.lock.toml`.
//!
//! This is a second manifest and lock beside the Tableau corpus's ([`crate::corpus`]), not a
//! generalisation of it: that manifest's entries are workbooks with a default view, and its
//! lock's digest is a workbook's. Their formats, files and commands stay as they are.
//!
//! Tests that need a sample call [`sample`] or [`all`]. A sample that has not been fetched skips
//! with the same `SKIPPED corpus test` line as a missing corpus workbook, and fails instead
//! when [`REQUIRE_ENV`](crate::corpus::REQUIRE_ENV) is set.
//!
//! A source with no manifest has no samples: that is valid, and so is an empty manifest.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{Cursor, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use zip::ZipArchive;

use crate::corpus::{self, REQUIRE_ENV};

/// Names under `corpus/` that are not a source's directory.
const RESERVED: &[&str] = &["captures", "conformance", "maps", "workbooks"];

const FOLDER_DOMAIN: &[u8] = b"rfm corpus sample folder digest v1\0";
const ACCDT_DOMAIN: &[u8] = b"rfm corpus sample accdt digest v1\0";
const MAX_ENTRIES: usize = 100_000;
/// Bytes read in total for one digest; content is streamed, so this bounds time, not memory.
const MAX_CONTENT_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// A part whose save time is set aside is held in memory.
const MAX_PART_BYTES: u64 = 1024 * 1024 * 1024;

/// What a sample is, which decides how it is stored and what its lock pins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// One file, stored as it is fetched. The lock pins the SHA-256 of its bytes.
    #[default]
    File,
    /// A folder of files, fetched as a zip archive and unpacked. The lock pins every file's
    /// path and content ([`folder_digest`]).
    Folder,
    /// An Access template package (`.accdt`): a zip archive of text parts, stored as it is
    /// fetched. The lock pins its parts' names and content with the time of saving set aside
    /// ([`accdt_digest`]), so that the same database saved twice has one digest.
    Accdt,
}

impl Kind {
    /// The kind as the manifest and the lock write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Accdt => "accdt",
        }
    }
}

/// A source's manifest of samples, `corpus/<source>/manifest.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The samples, in manifest order.
    #[serde(rename = "sample", default)]
    pub samples: Vec<Sample>,
}

/// One sample of a manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    /// Short identifier, `[a-z0-9][a-z0-9-]*`; everywhere else the sample is referred to by it.
    pub id: String,
    /// Title of the sample.
    pub title: String,
    /// Its author or publisher, for attribution.
    pub publisher: String,
    /// The public page where it is published.
    pub source_page: String,
    /// The URL it is fetched from.
    pub download_url: String,
    /// Its licence, or the terms under which it is fetched and used: a licence's name, or a
    /// plain statement of what its page says. Never empty.
    pub licence: String,
    /// The page of the licence or the terms, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence_url: Option<String>,
    /// What the sample is.
    #[serde(default)]
    pub kind: Kind,
    /// For a folder sample, keep only the contents of this directory inside the archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subfolder: Option<String>,
    /// The extension the fetched file is stored under (lowercase letters and digits, no dot),
    /// for a sample that is one file: readers recognise a file by it. A folder has none, and an
    /// Access template package is stored as `.accdt` unless this says otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
}

impl Sample {
    /// The name the sample is stored under in the source's `files/`: `<id>` for a folder,
    /// `<id>.<extension>` for a file with an extension, else `<id>`.
    #[must_use]
    pub fn stored_name(&self) -> String {
        let extension = match (self.kind, &self.extension) {
            (Kind::Folder, _) => None,
            (_, Some(extension)) => Some(extension.as_str()),
            (Kind::Accdt, None) => Some("accdt"),
            (Kind::File, None) => None,
        };
        match extension {
            Some(extension) => format!("{}.{extension}", self.id),
            None => self.id.clone(),
        }
    }
}

impl Manifest {
    /// Parses and validates a manifest. Empty text is a manifest with no samples.
    ///
    /// # Errors
    ///
    /// Returns an error if the text is not valid TOML of the expected shape, an id is malformed
    /// or repeated, a URL is not `https`, a required text is empty, a folder has an extension,
    /// or `subfolder` is not a relative archive directory on a folder sample.
    pub fn parse(text: &str) -> Result<Self, SamplesError> {
        let manifest: Self = toml::from_str(text).map_err(|e| SamplesError::Toml(e.to_string()))?;
        let mut seen = BTreeSet::new();
        for sample in &manifest.samples {
            let id = &sample.id;
            validate_id(id)?;
            if !seen.insert(id.as_str()) {
                return Err(invalid(format!("sample id `{id}` appears more than once")));
            }
            for (field, text) in [
                ("title", &sample.title),
                ("publisher", &sample.publisher),
                ("licence", &sample.licence),
            ] {
                if text.trim().is_empty() {
                    return Err(invalid(format!("`{field}` of `{id}` must not be empty")));
                }
            }
            let urls = [
                ("source_page", Some(&sample.source_page)),
                ("download_url", Some(&sample.download_url)),
                ("licence_url", sample.licence_url.as_ref()),
            ];
            for (field, url) in urls {
                if url.is_some_and(|url| !url.starts_with("https://")) {
                    return Err(invalid(format!("`{field}` of `{id}` must be an https URL")));
                }
            }
            if let Some(extension) = &sample.extension {
                let plain = !extension.is_empty()
                    && extension
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
                if !plain {
                    return Err(invalid(format!(
                        "`extension` of `{id}` must be lowercase letters and digits"
                    )));
                }
                if sample.kind == Kind::Folder {
                    return Err(invalid(format!("`{id}` is a folder and has no extension")));
                }
            }
            validate_subfolder(sample.kind, sample.subfolder.as_deref(), id)?;
        }
        Ok(manifest)
    }

    /// Reads and validates a manifest file. A missing file is a manifest with no samples.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be read or is invalid.
    pub fn load(path: &Path) -> Result<Self, SamplesError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(SamplesError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    /// The sample with the given id.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Sample> {
        self.samples.iter().find(|sample| sample.id == id)
    }
}

/// What a lock records of one fetched sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// The kind the digest was made under.
    pub kind: Kind,
    /// The digest of that kind, as lowercase hexadecimal SHA-256.
    pub sha256: String,
    /// The size of what was fetched: the file's bytes, or the sum of a folder's files.
    pub bytes: u64,
}

/// A source's lock, `corpus/<source>/manifest.lock.toml`: the digest of each sample as last
/// fetched ([`pin`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    /// Entries, sorted by id.
    #[serde(rename = "sample", default)]
    pub samples: Vec<LockEntry>,
}

/// The pinned digest of one sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockEntry {
    /// Sample id, as in the manifest.
    pub id: String,
    /// The kind the digest was made under. A sample whose manifest entry changes kind no longer
    /// matches its lock.
    pub kind: Kind,
    /// Lowercase hexadecimal digest of that kind ([`pin`]).
    pub sha256: String,
    /// The size in bytes of what was fetched when it was pinned. Information only: it is not
    /// compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// The directory selected from the archive before computing a folder digest, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subfolder: Option<String>,
}

impl Lock {
    /// Parses and validates a lock.
    ///
    /// # Errors
    ///
    /// Returns an error if the text is not valid TOML of the expected shape, or an id or digest
    /// is malformed or repeated, or a subfolder is not a relative archive path on a folder.
    pub fn parse(text: &str) -> Result<Self, SamplesError> {
        let mut lock: Self = toml::from_str(text).map_err(|e| SamplesError::Toml(e.to_string()))?;
        let mut seen = BTreeSet::new();
        for entry in &lock.samples {
            validate_id(&entry.id)?;
            if !seen.insert(entry.id.as_str()) {
                return Err(invalid(format!(
                    "lock entry `{}` appears more than once",
                    entry.id
                )));
            }
            validate_subfolder(entry.kind, entry.subfolder.as_deref(), &entry.id)?;
            let hex = entry.sha256.len() == 64
                && entry
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !hex {
                return Err(invalid(format!(
                    "sha256 of `{}` must be 64 lowercase hexadecimal digits",
                    entry.id
                )));
            }
        }
        lock.samples.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(lock)
    }

    /// Reads a lock file. A missing file is an empty lock.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be read or is invalid.
    pub fn load(path: &Path) -> Result<Self, SamplesError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(SamplesError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    /// The entry of a sample.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&LockEntry> {
        self.samples.iter().find(|entry| entry.id == id)
    }

    /// Whether the lock pins this kind, archive selection and digest for the sample.
    /// The size is not compared.
    #[must_use]
    pub fn matches(&self, id: &str, pin: &Pin, subfolder: Option<&str>) -> bool {
        self.get(id).is_some_and(|entry| {
            entry.kind == pin.kind
                && entry.sha256 == pin.sha256
                && entry.subfolder.as_deref() == subfolder
        })
    }

    /// Pins a sample, replacing any previous entry.
    pub fn set(&mut self, id: &str, pin: &Pin, subfolder: Option<&str>) {
        let entry = LockEntry {
            id: id.to_owned(),
            kind: pin.kind,
            sha256: pin.sha256.clone(),
            bytes: Some(pin.bytes),
            subfolder: subfolder.map(str::to_owned),
        };
        match self
            .samples
            .binary_search_by(|entry| entry.id.as_str().cmp(id))
        {
            Ok(i) => self.samples[i] = entry,
            Err(i) => self.samples.insert(i, entry),
        }
    }

    /// The lock file text: deterministic, sorted by id, with a header comment.
    #[must_use]
    pub fn to_toml(&self, source: &str) -> String {
        let mut text = format!(
            "# Generated by `cargo xtask corpus fetch --source {source}`; do not edit by hand.\n\
             # Digest of each sample as last fetched (see corpus/README.md); `bytes` is its size at\n\
             # pinning time, for information, not compared.\n\
             # A mismatch means the published sample changed; review it, then accept it with\n\
             # `cargo xtask corpus fetch --source {source} --id <id> --force`.\n"
        );
        let mut entries: Vec<_> = self.samples.iter().collect();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        for entry in entries {
            // Ids, kinds and digests are validated to plain ASCII, so they need no TOML escaping.
            let _ = write!(
                text,
                "\n[[sample]]\nid = \"{}\"\nkind = \"{}\"\nsha256 = \"{}\"\n",
                entry.id,
                entry.kind.as_str(),
                entry.sha256
            );
            if let Some(bytes) = entry.bytes {
                let _ = writeln!(text, "bytes = {bytes}");
            }
            if let Some(subfolder) = &entry.subfolder {
                let _ = writeln!(
                    text,
                    "subfolder = {}",
                    toml::Value::String(subfolder.clone())
                );
            }
        }
        text
    }
}

fn validate_subfolder(kind: Kind, subfolder: Option<&str>, id: &str) -> Result<(), SamplesError> {
    if subfolder.is_some_and(|path| kind != Kind::Folder || !valid_archive_path(path)) {
        return Err(invalid(format!(
            "`subfolder` of `{id}` must be a relative archive directory on a folder sample"
        )));
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<(), SamplesError> {
    let mut bytes = id.bytes();
    let valid = bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(invalid(format!(
            "sample id `{id}` must match [a-z0-9][a-z0-9-]*"
        )))
    }
}

fn invalid(message: String) -> SamplesError {
    SamplesError::Invalid(message)
}

/// A manifest or lock of samples that cannot be read, or a sample that cannot be digested.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SamplesError {
    /// A file or folder could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The file is not valid TOML of the expected shape.
    #[error("invalid TOML: {0}")]
    Toml(String),
    /// The content violates a rule of the format.
    #[error("{0}")]
    Invalid(String),
    /// A sample cannot be digested.
    #[error("cannot digest the sample: {0}")]
    Digest(String),
}

/// Where one source's samples are: its manifest, its lock and its fetched files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    source: String,
    dir: PathBuf,
}

impl Store {
    /// The store of a source in this workspace: `corpus/<source>/`.
    ///
    /// # Errors
    ///
    /// Returns an error if `source` is not a source's short name (`[a-z][a-z0-9-]*`), or names
    /// a directory of `corpus/` that is not a source's.
    pub fn of(source: &str) -> Result<Self, SamplesError> {
        Self::at(source, &corpus::corpus_dir().join(source))
    }

    /// A store of `source` in another directory, for tests of the store itself.
    ///
    /// # Errors
    ///
    /// As [`Store::of`].
    pub fn at(source: &str, dir: &Path) -> Result<Self, SamplesError> {
        let mut bytes = source.bytes();
        let named = bytes.next().is_some_and(|b| b.is_ascii_lowercase())
            && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !named || RESERVED.contains(&source) {
            return Err(invalid(format!(
                "`{source}` is not a source's name: lowercase letters, digits and hyphens, and \
                 not one of {}",
                RESERVED.join(", ")
            )));
        }
        Ok(Self {
            source: source.to_owned(),
            dir: dir.to_path_buf(),
        })
    }

    /// The source's short name.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// `corpus/<source>/manifest.toml`.
    #[must_use]
    pub fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.toml")
    }

    /// `corpus/<source>/manifest.lock.toml`.
    #[must_use]
    pub fn lock_path(&self) -> PathBuf {
        self.dir.join("manifest.lock.toml")
    }

    /// `corpus/<source>/files/`, where fetched samples live; Git ignores it.
    #[must_use]
    pub fn files_dir(&self) -> PathBuf {
        self.dir.join("files")
    }

    /// Where a sample is stored, whether or not it is present: a file, or a folder for
    /// [`Kind::Folder`].
    #[must_use]
    pub fn sample_path(&self, sample: &Sample) -> PathBuf {
        self.files_dir().join(sample.stored_name())
    }

    /// The source's manifest; one with no samples when the source has no manifest file.
    ///
    /// # Errors
    ///
    /// As [`Manifest::load`].
    pub fn manifest(&self) -> Result<Manifest, SamplesError> {
        Manifest::load(&self.manifest_path())
    }

    /// The source's lock; an empty one when the source has no lock file.
    ///
    /// # Errors
    ///
    /// As [`Lock::load`].
    pub fn lock(&self) -> Result<Lock, SamplesError> {
        Lock::load(&self.lock_path())
    }

    /// Whether the sample is present: its file is a file, or its folder a folder.
    #[must_use]
    pub fn is_present(&self, sample: &Sample) -> bool {
        let path = self.sample_path(sample);
        match sample.kind {
            Kind::Folder => path.is_dir(),
            Kind::File | Kind::Accdt => path.is_file(),
        }
    }
}

/// The path of a fetched sample of a source (a file, or a folder for a sample that is one), or
/// `None`, with a `SKIPPED corpus test` line on stderr, if it has not been fetched.
///
/// ```no_run
/// let Some(path) = rfm_testkit::samples::sample("access", "orders") else {
///     return; // skipped: the sample is not fetched
/// };
/// # let _ = path;
/// ```
///
/// # Panics
///
/// Panics if `source` is not a source's name, its manifest is invalid or does not list `id`, or
/// the sample is missing and [`REQUIRE_ENV`] is set.
#[must_use]
pub fn sample(source: &str, id: &str) -> Option<PathBuf> {
    sample_in(&store(source), id, corpus::is_required())
}

/// The id and path of every sample of a source that is present, in manifest order. If any are
/// missing, the test goes on without them and one skip line on stderr names them all. A source
/// with no samples gives an empty list and no line.
///
/// # Panics
///
/// Panics if `source` is not a source's name, its manifest is invalid, or a sample is missing
/// and [`REQUIRE_ENV`] is set.
#[must_use]
pub fn all(source: &str) -> Vec<(String, PathBuf)> {
    all_in(&store(source), corpus::is_required())
}

fn store(source: &str) -> Store {
    Store::of(source).unwrap_or_else(|e| panic!("{e}"))
}

fn manifest_of(store: &Store) -> Manifest {
    store.manifest().unwrap_or_else(|e| {
        panic!(
            "manifest of samples {}: {e}",
            store.manifest_path().display()
        )
    })
}

/// [`sample`] in a given store, a missing sample being a failure when `required`.
fn sample_in(store: &Store, id: &str, required: bool) -> Option<PathBuf> {
    let manifest = manifest_of(store);
    let sample = manifest.get(id).unwrap_or_else(|| {
        panic!(
            "`{id}` is not a sample id in {}",
            store.manifest_path().display()
        )
    });
    let found = lookup(store, sample, required).unwrap_or_else(|message| panic!("{message}"));
    if found.is_none() {
        let missing = std::slice::from_ref(&sample.id);
        corpus::skip(&not_fetched(store, missing, 1), REQUIRE_ENV);
    }
    found
}

/// [`all`] in a given store, a missing sample being a failure when `required`.
fn all_in(store: &Store, required: bool) -> Vec<(String, PathBuf)> {
    let manifest = manifest_of(store);
    let (present, missing) = present_and_missing(store, &manifest, required)
        .unwrap_or_else(|message| panic!("{message}"));
    if !missing.is_empty() {
        let what = not_fetched(store, &missing, manifest.samples.len());
        corpus::skip(&what, REQUIRE_ENV);
    }
    present
}
/// The sample's path when it is present; `None` when it is missing and may be skipped; the
/// failure's message when it is missing and `required`.
fn lookup(store: &Store, sample: &Sample, required: bool) -> Result<Option<PathBuf>, String> {
    if store.is_present(sample) {
        return Ok(Some(store.sample_path(sample)));
    }
    if required {
        return Err(format!(
            "sample `{}` of source `{}` is missing at {} and {REQUIRE_ENV} is set; run `cargo \
             xtask corpus fetch --source {}`",
            sample.id,
            store.source(),
            store.sample_path(sample).display(),
            store.source()
        ));
    }
    Ok(None)
}

type Found = (Vec<(String, PathBuf)>, Vec<String>);

/// The samples that are present, with their paths, and the ids of those that are not.
fn present_and_missing(
    store: &Store,
    manifest: &Manifest,
    required: bool,
) -> Result<Found, String> {
    let mut present = Vec::new();
    let mut missing = Vec::new();
    for sample in &manifest.samples {
        match lookup(store, sample, required)? {
            Some(path) => present.push((sample.id.clone(), path)),
            None => missing.push(sample.id.clone()),
        }
    }
    Ok((present, missing))
}

/// What a skip line says of the samples that are not fetched.
fn not_fetched(store: &Store, missing: &[String], total: usize) -> String {
    let source = store.source();
    let fetch = format!("run `cargo xtask corpus fetch --source {source}`");
    match missing {
        [id] if total == 1 => format!("sample `{id}` of source `{source}` not fetched; {fetch}"),
        _ => format!(
            "{} of {total} samples of source `{source}` not fetched ({}); {fetch}",
            missing.len(),
            missing.join(", ")
        ),
    }
}

/// What the lock pins for a fetched sample of `kind` at `path`: for a file the SHA-256 of its
/// bytes, for a folder its [`folder_digest`], for an Access template package its
/// [`accdt_digest`].
///
/// # Errors
///
/// Returns an error if the file or folder cannot be read, holds something that is neither a
/// file nor a folder, or exceeds the bounds on entries and content.
pub fn pin(kind: Kind, path: &Path) -> Result<Pin, SamplesError> {
    let (sha256, bytes) = match kind {
        Kind::Folder => folder_digest(path)?,
        Kind::File | Kind::Accdt => {
            let content = std::fs::read(path).map_err(|source| SamplesError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            let sha256 = match kind {
                Kind::Accdt => accdt_digest(&content)?,
                _ => hex(&Sha256::digest(&content)),
            };
            (sha256, content.len() as u64)
        }
    };
    Ok(Pin {
        kind,
        sha256,
        bytes,
    })
}

/// The digest of a folder of files, and the sum of their sizes.
///
/// It is the lowercase hexadecimal SHA-256 of a domain separator followed by, for each file in
/// the folder and below, in order of its path's bytes, the path's length (8 bytes,
/// little-endian), the path (from the folder, with `/`) and the SHA-256 of the file's bytes.
/// Folders count only through the files they hold; an empty one changes nothing.
///
/// # Errors
///
/// Returns an error if the folder cannot be read, holds a link or anything else that is neither
/// a file nor a folder, has a name that is not Unicode, or exceeds the bounds.
pub fn folder_digest(dir: &Path) -> Result<(String, u64), SamplesError> {
    let mut files = Vec::new();
    collect_files(dir, "", &mut files)?;
    files.sort();
    let mut hasher = Sha256::new();
    hasher.update(FOLDER_DOMAIN);
    let mut budget = MAX_CONTENT_BYTES;
    for (relative, path) in &files {
        let file = std::fs::File::open(path).map_err(|source| SamplesError::Io {
            path: path.clone(),
            source,
        })?;
        let digest = stream_digest(file, &mut budget)?;
        hasher.update((relative.len() as u64).to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update(digest);
    }
    Ok((hex(&hasher.finalize()), MAX_CONTENT_BYTES - budget))
}

/// Every file under `dir`, as `(path from the top with "/", path)`.
fn collect_files(
    dir: &Path,
    prefix: &str,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), SamplesError> {
    let io = |source| SamplesError::Io {
        path: dir.to_path_buf(),
        source,
    };
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| {
            SamplesError::Digest(format!("a name in {} is not Unicode", dir.display()))
        })?;
        let relative = format!("{prefix}{name}");
        // The type of the entry itself: a link is refused, never followed.
        let kind = entry.file_type().map_err(io)?;
        if kind.is_file() {
            files.push((relative, entry.path()));
        } else if kind.is_dir() {
            collect_files(&entry.path(), &format!("{relative}/"), files)?;
        } else {
            return Err(SamplesError::Digest(format!(
                "`{relative}` is neither a file nor a folder"
            )));
        }
        if files.len() > MAX_ENTRIES {
            return Err(SamplesError::Digest(format!(
                "more than {MAX_ENTRIES} files"
            )));
        }
    }
    Ok(())
}

/// The digest of an Access template package (`.accdt`), a zip archive of text parts.
///
/// It is the lowercase hexadecimal SHA-256 of a domain separator followed by, for each archive
/// entry in order of its path's bytes, the path's length (8 bytes, little-endian), the path and
/// the SHA-256 of the entry's uncompressed bytes. Nothing of the archive's metadata counts.
///
/// One thing is set aside, and only one. Saving a database as a package writes the time of
/// saving, to the second, as the attribute `generated` of the `dataroot` element, in the parts
/// that hold a table's rows (`template/database/objects/sampleData/table<name>.xml`) and in the
/// navigation pane's part (`template/database/navpane.xml`). In those parts, the value of
/// `generated` on the first `dataroot` start tag is left out of the hash when it has exactly the
/// form `YYYY-MM-DDTHH:MM:SS`; the attribute and its quotes stay, so a part with no value there
/// digests as one with a time. Any other byte of any part changes the digest: another value
/// there, the attribute on another element or in another part, a part added or removed.
///
/// # Errors
///
/// Returns an error if the bytes are not a readable zip archive, an entry is corrupt or
/// encrypted, or the archive exceeds the bounds on entries and content.
pub fn accdt_digest(bytes: &[u8]) -> Result<String, SamplesError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(archive_error)?;
    if archive.len() > MAX_ENTRIES {
        return Err(SamplesError::Digest(format!(
            "{} entries, more than {MAX_ENTRIES}",
            archive.len()
        )));
    }
    let mut paths = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(archive_error)?;
        paths.push((entry.name_raw().to_vec(), index));
    }
    // Sorting by (path, index) keeps the result deterministic even with duplicate paths.
    paths.sort();

    let mut hasher = Sha256::new();
    hasher.update(ACCDT_DOMAIN);
    let mut budget = MAX_CONTENT_BYTES;
    for (path, index) in &paths {
        let entry = archive.by_index(*index).map_err(archive_error)?;
        let digest = if carries_save_time(path) {
            let part = read_capped(entry, &mut budget)?;
            match save_time(&part) {
                Some(value) => {
                    let mut inner = Sha256::new();
                    inner.update(&part[..value.start]);
                    inner.update(&part[value.end..]);
                    <[u8; 32]>::from(inner.finalize())
                }
                None => <[u8; 32]>::from(Sha256::digest(&part)),
            }
        } else {
            stream_digest(entry, &mut budget)?
        };
        hasher.update((path.len() as u64).to_le_bytes());
        hasher.update(path);
        hasher.update(digest);
    }
    Ok(hex(&hasher.finalize()))
}

/// Unpacks a folder sample, fetched as a zip archive, into `dir`, which must not exist.
///
/// Nothing is written outside `dir`: an entry whose path is absolute, names a drive, holds a
/// `..` or an empty component or a character that separates more than folders (`:` or NUL), or
/// is a link, makes the whole archive an error. The bytes written are bounded, whatever sizes
/// the archive declares.
///
/// # Errors
///
/// Returns an error if the bytes are not a readable zip archive, an entry is unsafe, corrupt or
/// encrypted, the bounds are exceeded, or a file cannot be written. What was written before the
/// error is left in `dir` for the caller to remove.
pub fn unpack_folder(bytes: &[u8], dir: &Path) -> Result<(), SamplesError> {
    unpack_folder_with_subfolder(bytes, dir, None)
}

/// Unpacks a folder sample, optionally taking only the contents of one archive directory.
///
/// The subfolder is a nonempty relative path using `/` between components. Its contents become
/// the root of `dir`, which must not exist. Unselected entries are not opened or extracted.
///
/// # Errors
///
/// As [`unpack_folder`] for the selected entries, or if the subfolder is invalid or missing.
pub fn unpack_folder_with_subfolder(
    bytes: &[u8],
    dir: &Path,
    subfolder: Option<&str>,
) -> Result<(), SamplesError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(archive_error)?;
    if archive.len() > MAX_ENTRIES {
        return Err(SamplesError::Digest(format!(
            "{} entries, more than {MAX_ENTRIES}",
            archive.len()
        )));
    }
    let indexes = if let Some(subfolder) = subfolder {
        if !valid_archive_path(subfolder) {
            return Err(invalid(
                "subfolder must be a relative archive directory".to_owned(),
            ));
        }
        subfolder_indexes(&archive, subfolder)?
    } else {
        (0..archive.len()).collect()
    };
    let io = |path: &Path, source| SamplesError::Io {
        path: path.to_path_buf(),
        source,
    };
    std::fs::create_dir(dir).map_err(|e| io(dir, e))?;
    let mut budget = MAX_CONTENT_BYTES;
    for index in indexes {
        let mut entry = archive.by_index(index).map_err(archive_error)?;
        let name = entry.name().map_err(archive_error)?.into_owned();
        let unsafe_entry = || SamplesError::Digest(format!("unsafe entry {name:?}"));
        if entry.is_symlink() {
            return Err(unsafe_entry());
        }
        let normalized = name.replace('\\', "/");
        let path_in_archive = normalized.strip_suffix('/').unwrap_or(&normalized);
        if !valid_archive_path(path_in_archive) {
            return Err(unsafe_entry());
        }
        let path = if let Some(subfolder) = subfolder {
            let path =
                relative_to_subfolder(path_in_archive, subfolder).ok_or_else(unsafe_entry)?;
            if path.is_empty() {
                if entry.is_dir() {
                    continue;
                }
                return Err(SamplesError::Digest(
                    "selected archive subfolder is not a directory".to_owned(),
                ));
            }
            path
        } else {
            path_in_archive
        };
        let target = path
            .split('/')
            .fold(dir.to_path_buf(), |path, part| path.join(part));
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| io(&target, e))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
        }
        // A second entry of the same path is refused rather than written over the first.
        let mut file = std::fs::File::create_new(&target).map_err(|e| io(&target, e))?;
        let mut capped = (&mut entry).take(budget.saturating_add(1));
        let written = std::io::copy(&mut capped, &mut file).map_err(|e| io(&target, e))?;
        if written > budget {
            return Err(SamplesError::Digest(format!(
                "more than {MAX_CONTENT_BYTES} bytes of content"
            )));
        }
        budget -= written;
    }
    Ok(())
}

fn valid_archive_path(path: &str) -> bool {
    path.split('/').all(|part| {
        !part.is_empty() && !matches!(part, "." | "..") && !part.contains([':', '\0', '\\'])
    })
}

fn relative_to_subfolder<'a>(path: &'a str, subfolder: &str) -> Option<&'a str> {
    match path.strip_prefix(subfolder)? {
        "" => Some(""),
        suffix => suffix.strip_prefix('/'),
    }
}

fn subfolder_indexes(
    archive: &ZipArchive<Cursor<&[u8]>>,
    subfolder: &str,
) -> Result<Vec<usize>, SamplesError> {
    let selected =
        |name: &str| relative_to_subfolder(&name.replace('\\', "/"), subfolder).is_some();
    let mut indexes = Vec::new();
    // Select from the central directory before opening any entry.
    for (index, (name, raw)) in archive
        .file_names()
        .zip(archive.file_names_raw())
        .enumerate()
    {
        match name {
            Ok(name) if selected(&name) => indexes.push(index),
            Err(error) if selected(&String::from_utf8_lossy(raw)) => {
                return Err(archive_error(error));
            }
            _ => {}
        }
    }
    if indexes.is_empty() {
        return Err(SamplesError::Digest(
            "selected archive subfolder is missing".to_owned(),
        ));
    }
    Ok(indexes)
}

/// Whether a part of a package is one that carries the time of saving.
fn carries_save_time(path: &[u8]) -> bool {
    const NAVIGATION: &[u8] = b"template/database/navpane.xml";
    const ROWS: &[u8] = b"template/database/objects/sampleData/table";
    path == NAVIGATION
        || path
            .strip_prefix(ROWS)
            .is_some_and(|rest| rest.len() > 4 && rest.ends_with(b".xml") && !rest.contains(&b'/'))
}

/// The byte range of the value of `generated` on the first `dataroot` start tag of a part, when
/// the value is a time of saving (`YYYY-MM-DDTHH:MM:SS`). The text of a comment, of a CDATA
/// section and of a processing instruction is not a tag, whatever it looks like, and a part with
/// a document type declaration before the tag has no such value.
///
/// A package's parts are UTF-8, or UTF-16 with a byte-order mark (the navigation pane's part
/// is); the markup looked for is ASCII in both.
fn save_time(part: &[u8]) -> Option<Range<usize>> {
    let wide = |text: &[u8], low: usize| {
        // One byte per code unit: its ASCII, or a byte no markup has for a unit outside ASCII.
        let narrow: Vec<u8> = text
            .chunks_exact(2)
            .map(|unit| match (unit[low], unit[1 - low]) {
                (ascii, 0) if ascii.is_ascii() => ascii,
                _ => 0xFF,
            })
            .collect();
        save_time_in(&narrow).map(|value| 2 + 2 * value.start..2 + 2 * value.end)
    };
    match part {
        [0xFF, 0xFE, text @ ..] => wide(text, 0),
        [0xFE, 0xFF, text @ ..] => wide(text, 1),
        _ => save_time_in(part),
    }
}

/// [`save_time`] for text whose markup is one byte per character.
fn save_time_in(part: &[u8]) -> Option<Range<usize>> {
    const TAG: &[u8] = b"<dataroot";
    // A comment, a CDATA section and a processing instruction hold text, not markup: what
    // looks like the tag inside one is passed over, and one that never ends holds the rest.
    const TEXT: [(&[u8], &[u8]); 3] = [(b"<!--", b"-->"), (b"<![CDATA[", b"]]>"), (b"<?", b"?>")];
    // A document type declaration can define text of its own, an entity's value, that holds the
    // tag, and can change what a tag after it means. A part that has one before the tag is not
    // read further: nothing is set aside, and the part is hashed whole.
    const DOCTYPE: &[u8] = b"<!DOCTYPE";
    // The first start tag of that name: the name must end where the match ends.
    let mut from = 0;
    let mut at = loop {
        let open = from + part.get(from..)?.iter().position(|b| *b == b'<')?;
        let rest = part.get(open..)?;
        if rest.starts_with(DOCTYPE) {
            return None;
        }
        if let Some((start, end)) = TEXT.iter().find(|(start, _)| rest.starts_with(start)) {
            let body = open + start.len();
            from = body + find(part.get(body..)?, end)? + end.len();
            continue;
        }
        let after = open + TAG.len();
        let ends_the_name = |b: &u8| b.is_ascii_whitespace() || matches!(b, b'>' | b'/');
        if rest.starts_with(TAG) && part.get(after).is_some_and(ends_the_name) {
            break after;
        }
        from = open + 1;
    };
    // Its attributes, up to the end of the tag.
    loop {
        at = skip_whitespace(part, at);
        if matches!(part.get(at)?, b'>' | b'/') {
            return None;
        }
        let name_start = at;
        while !matches!(part.get(at)?, b'=' | b'>' | b'/') && !part.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        let name = part.get(name_start..at)?;
        at = skip_whitespace(part, at);
        if *part.get(at)? != b'=' {
            // A name with no value is not XML; the part is hashed as it is.
            return None;
        }
        at = skip_whitespace(part, at + 1);
        let quote = *part.get(at)?;
        if !matches!(quote, b'"' | b'\'') {
            return None;
        }
        let start = at + 1;
        let end = start + part.get(start..)?.iter().position(|b| *b == quote)?;
        if name == b"generated" {
            return is_save_time(part.get(start..end)?).then_some(start..end);
        }
        at = end + 1;
    }
}

/// Whether `value` is `YYYY-MM-DDTHH:MM:SS`.
fn is_save_time(value: &[u8]) -> bool {
    const SHAPE: &[u8] = b"dddd-dd-ddTdd:dd:dd";
    value.len() == SHAPE.len()
        && value.iter().zip(SHAPE).all(|(byte, shape)| match shape {
            b'd' => byte.is_ascii_digit(),
            literal => byte == literal,
        })
}

fn skip_whitespace(bytes: &[u8], from: usize) -> usize {
    from + bytes
        .get(from..)
        .unwrap_or_default()
        .iter()
        .take_while(|b| b.is_ascii_whitespace())
        .count()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Reads a part whole, charging its bytes to `budget`.
fn read_capped(entry: impl Read, budget: &mut u64) -> Result<Vec<u8>, SamplesError> {
    let limit = MAX_PART_BYTES.min(*budget);
    let mut bytes = Vec::new();
    entry
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| SamplesError::Digest(e.to_string()))?;
    let read = bytes.len() as u64;
    if read > limit {
        return Err(SamplesError::Digest(format!(
            "a part exceeds {limit} bytes"
        )));
    }
    *budget -= read;
    Ok(bytes)
}

/// The SHA-256 of a reader's bytes, streamed, charging them to `budget`. A declared size is
/// untrusted, so the bound is enforced on the bytes actually read.
fn stream_digest(reader: impl Read, budget: &mut u64) -> Result<[u8; 32], SamplesError> {
    let mut capped = reader.take(budget.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let n = capped
            .read(&mut buffer)
            .map_err(|e| SamplesError::Digest(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    let read = budget.saturating_add(1) - capped.limit();
    if read > *budget {
        return Err(SamplesError::Digest(format!(
            "more than {MAX_CONTENT_BYTES} bytes of content"
        )));
    }
    *budget -= read;
    Ok(hasher.finalize().into())
}

fn archive_error(error: zip::result::ZipError) -> SamplesError {
    SamplesError::Digest(error.to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TwbxBuilder;

    const ENTRY: &str = r#"
[[sample]]
id = "orders-1"
title = "Orders"
publisher = "someone"
source_page = "https://example.com/samples"
download_url = "https://example.com/samples/orders.bin"
licence = "The page states none; fetched by address and never committed."
"#;

    const NAVIGATION: &str = "template/database/navpane.xml";
    const ROWS: &str = "template/database/objects/sampleData/tableOrders.xml";

    fn a_store(manifest: &str) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at("ledger", dir.path()).unwrap();
        std::fs::write(store.manifest_path(), manifest).unwrap();
        (dir, store)
    }

    fn sha256(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    /// A row part as a package holds it: an inline schema that declares the attribute, then the
    /// element that carries it.
    fn rows(saved: &str, row: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\n<root xmlns:xsd=\"x\"><xsd:schema><xsd:element \
             name=\"dataroot\"><xsd:attribute name=\"generated\" type=\"xsd:dateTime\"/>\
             </xsd:element></xsd:schema>\n<dataroot xmlns:xsi=\"y\" generated=\"{saved}\">\
             <Orders><ID>{row}</ID></Orders></dataroot></root>"
        )
    }

    fn utf16(text: &str, big_endian: bool) -> Vec<u8> {
        let mut bytes = if big_endian {
            vec![0xFE, 0xFF]
        } else {
            vec![0xFF, 0xFE]
        };
        for unit in text.encode_utf16() {
            let pair = if big_endian {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            };
            bytes.extend_from_slice(&pair);
        }
        bytes
    }

    fn package(saved: &str, row: &str) -> TwbxBuilder {
        let navigation = format!("<dataroot xmlns:xsi=\"y\" generated=\"{saved}\"><G/></dataroot>");
        TwbxBuilder::new()
            .file("[Content_Types].xml", "<Types/>")
            .file(ROWS, rows(saved, row))
            .file(NAVIGATION, utf16(&navigation, false))
            .file(
                "template/database/relationships.xml",
                "<dataroot><r/></dataroot>",
            )
            .file("template/database/objects/tableOrders.xsd", "<xsd:schema/>")
    }

    fn digest(package: &TwbxBuilder) -> String {
        accdt_digest(&package.build()).unwrap()
    }

    const SAVED: &str = "2026-01-02T03:04:05";
    const SAVED_LATER: &str = "2027-11-12T13:14:15";

    #[test]
    fn a_manifest_lists_samples_with_their_terms() {
        let full = format!(
            "{ENTRY}licence_url = \"https://example.com/terms\"\nkind = \"folder\"\n\
             subfolder = \"release/samples\"\n\
             {}extension = \"accdt\"\nkind = \"accdt\"\n",
            ENTRY.replace("orders-1", "stock")
        );
        let manifest = Manifest::parse(&full).unwrap();
        let ids: Vec<&str> = manifest.samples.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["orders-1", "stock"]);
        let orders = manifest.get("orders-1").unwrap();
        assert_eq!(orders.publisher, "someone");
        assert_eq!(
            orders.licence_url.as_deref(),
            Some("https://example.com/terms")
        );
        assert_eq!(orders.kind, Kind::Folder);
        assert_eq!(orders.subfolder.as_deref(), Some("release/samples"));
        assert_eq!(manifest.get("stock").unwrap().kind, Kind::Accdt);
        assert_eq!(manifest.get("absent"), None);
        // A sample is one file unless it says otherwise, and a licence need not have a page.
        let plain = Manifest::parse(ENTRY).unwrap();
        assert_eq!(plain.samples[0].kind, Kind::File);
        assert_eq!(plain.samples[0].licence_url, None);
    }

    #[test]
    fn a_manifest_with_no_sample_and_a_missing_manifest_are_valid() {
        for text in ["", "\n", "# nothing yet\n"] {
            assert_eq!(Manifest::parse(text).unwrap(), Manifest::default());
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at("ledger", dir.path()).unwrap();
        assert_eq!(store.manifest().unwrap(), Manifest::default());
        assert_eq!(store.lock().unwrap(), Lock::default());
        assert!(all_in(&store, true).is_empty());
        assert!(all_in(&store, false).is_empty());
    }

    #[test]
    fn no_source_of_this_repository_lists_a_sample_it_cannot_parse() {
        // Whatever each source's manifest holds, absent included, it reads.
        for source in ["access", "power-bi"] {
            let store = Store::of(source).unwrap();
            assert!(
                store
                    .manifest_path()
                    .ends_with(format!("corpus/{source}/manifest.toml"))
            );
            let manifest = store.manifest().unwrap();
            let lock = store.lock().unwrap();
            for entry in &lock.samples {
                assert!(manifest.get(&entry.id).is_some(), "{source}: {}", entry.id);
            }
        }
    }

    #[test]
    fn a_manifest_rejects_what_breaks_its_rules() {
        let with = |from: &str, to: &str| ENTRY.replace(from, to);
        let bad = [
            format!("{ENTRY}{ENTRY}"),
            with("orders-1", "Orders_1"),
            with("orders-1", "-orders"),
            with("orders-1", ""),
            with(
                "https://example.com/samples\"",
                "http://example.com/samples\"",
            ),
            with(
                "https://example.com/samples/orders.bin",
                "ftp://example.com/orders.bin",
            ),
            format!("{ENTRY}licence_url = \"example.com/terms\"\n"),
            with("title = \"Orders\"", "title = \" \""),
            with("publisher = \"someone\"", "publisher = \"\""),
            with(
                "licence = \"The page states none; fetched by address and never committed.\"",
                "licence = \"\"",
            ),
            with("licence = ", "license = "),
            format!("{ENTRY}kind = \"archive\"\n"),
            format!("{ENTRY}extension = \"Bin\"\n"),
            format!("{ENTRY}extension = \".bin\"\n"),
            format!("{ENTRY}extension = \"\"\n"),
            format!("{ENTRY}kind = \"folder\"\nextension = \"zip\"\n"),
            format!("{ENTRY}subfolder = \"release/samples\"\n"),
            format!("{ENTRY}default_view = \"Sheet\"\n"),
            "[[workbook]]\nid = \"a\"\n".to_owned(),
        ];
        for text in bad {
            assert!(Manifest::parse(&text).is_err(), "{text}");
        }
        for subfolder in [
            "",
            "/samples",
            "./samples",
            "r/../samples",
            "r//samples",
            "r/samples/",
        ] {
            let text = format!("{ENTRY}kind = \"folder\"\nsubfolder = '{subfolder}'\n");
            assert!(Manifest::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_sample_is_stored_under_its_id_with_its_extension() {
        let sample = |kind: &str, extension: &str| {
            let text = format!("{ENTRY}{kind}{extension}");
            Manifest::parse(&text).unwrap().samples.remove(0)
        };
        assert_eq!(sample("", "").stored_name(), "orders-1");
        assert_eq!(
            sample("", "extension = \"mdb\"\n").stored_name(),
            "orders-1.mdb"
        );
        assert_eq!(sample("kind = \"folder\"\n", "").stored_name(), "orders-1");
        assert_eq!(
            sample("kind = \"accdt\"\n", "").stored_name(),
            "orders-1.accdt"
        );
        let renamed = sample("kind = \"accdt\"\n", "extension = \"zip\"\n");
        assert_eq!(renamed.stored_name(), "orders-1.zip");

        let (_dir, store) = a_store(ENTRY);
        let stored = store.sample_path(&sample("", "extension = \"mdb\"\n"));
        assert!(
            stored.ends_with("files/orders-1.mdb"),
            "{}",
            stored.display()
        );
        assert!(store.lock_path().ends_with("manifest.lock.toml"));
    }

    #[test]
    fn only_a_sources_name_names_a_store() {
        for source in ["access", "power-bi", "a", "x9-y"] {
            assert_eq!(Store::of(source).unwrap().source(), source);
        }
        for source in [
            "",
            "Access",
            "9lives",
            "-a",
            "a_b",
            "a/b",
            "../access",
            "a.b",
            "a b",
            ".",
            "workbooks",
            "captures",
            "conformance",
            "maps",
        ] {
            assert!(Store::of(source).is_err(), "{source:?}");
        }
    }

    #[test]
    fn a_lock_round_trips_sorted_and_deterministic() {
        let pin = |kind, sha256: &str, bytes| Pin {
            kind,
            sha256: sha256.to_owned(),
            bytes,
        };
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let mut lock = Lock::default();
        lock.set("zeta", &pin(Kind::File, &a, 1), None);
        lock.set("alpha", &pin(Kind::Accdt, &a, 37_041), None);
        lock.set("zeta", &pin(Kind::Folder, &b, 2), None);
        let text = lock.to_toml("ledger");
        assert!(text.starts_with("# Generated by `cargo xtask corpus fetch --source ledger`;"));
        assert!(text.ends_with(&format!(
            "\n[[sample]]\nid = \"alpha\"\nkind = \"accdt\"\nsha256 = \"{a}\"\nbytes = 37041\n\
             \n[[sample]]\nid = \"zeta\"\nkind = \"folder\"\nsha256 = \"{b}\"\nbytes = 2\n"
        )));
        let parsed = Lock::parse(&text).unwrap();
        assert_eq!(parsed, lock);
        assert_eq!(parsed.to_toml("ledger"), text);

        // The lock matches a digest of the same kind, whatever the size recorded with it.
        assert!(parsed.matches("zeta", &pin(Kind::Folder, &b, 999), None));
        assert!(!parsed.matches("zeta", &pin(Kind::File, &b, 2), None));
        assert!(!parsed.matches("zeta", &pin(Kind::Folder, &a, 2), None));
        assert!(!parsed.matches("absent", &pin(Kind::Folder, &b, 2), None));
    }

    #[test]
    fn the_lock_round_trips_an_archive_selection_and_compares_it() {
        let pin = Pin {
            kind: Kind::Folder,
            sha256: "a".repeat(64),
            bytes: 2,
        };
        let selected = Some(r#"release/Example "quoted""#);
        let mut lock = Lock::default();
        lock.set("example", &pin, selected);
        let text = lock.to_toml("ledger");
        let parsed = Lock::parse(&text).unwrap();
        assert_eq!(parsed.to_toml("ledger"), text);
        assert!(parsed.matches("example", &pin, selected));
        assert!(!parsed.matches("example", &pin, Some("release/other")));
        assert!(!parsed.matches("example", &pin, None));
        assert!(Lock::parse(&text.replace("kind = \"folder\"", "kind = \"file\"")).is_err());
    }

    #[test]
    fn a_lock_rejects_malformed_entries() {
        let entry = |id: &str, sha256: &str| {
            format!("[[sample]]\nid = \"{id}\"\nkind = \"file\"\nsha256 = \"{sha256}\"\n")
        };
        let good = "a".repeat(64);
        assert!(Lock::parse(&entry("a", &good)).is_ok());
        assert!(Lock::parse(&entry("a", &"A".repeat(64))).is_err());
        assert!(Lock::parse(&entry("a", "abc")).is_err());
        assert!(Lock::parse(&entry("A", &good)).is_err());
        assert!(Lock::parse(&format!("{0}{0}", entry("a", &good))).is_err());
        assert!(Lock::parse(&entry("a", &good).replace("kind = \"file\"\n", "")).is_err());
        assert!(Lock::parse(&format!("{}content_sha256 = \"x\"\n", entry("a", &good))).is_err());
    }

    #[test]
    fn a_file_is_pinned_by_the_sha256_of_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orders.bin");
        std::fs::write(&path, b"abc").unwrap();
        let pinned = pin(Kind::File, &path).unwrap();
        assert_eq!(
            pinned.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!((pinned.kind, pinned.bytes), (Kind::File, 3));
        assert!(pin(Kind::File, &dir.path().join("absent")).is_err());
        assert!(
            pin(Kind::File, dir.path()).is_err(),
            "a folder is not a file"
        );
    }

    #[test]
    fn a_folder_is_pinned_by_each_files_path_and_content_in_path_order() {
        let write = |root: &Path, files: &[(&str, &str)]| {
            for (path, content) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, content).unwrap();
            }
        };
        let digest = |files: &[(&str, &str)]| {
            let dir = tempfile::tempdir().unwrap();
            write(dir.path(), files);
            folder_digest(dir.path()).unwrap()
        };
        let files = [("d/b.txt", "22"), ("a.txt", "1"), ("d/e/c.txt", "333")];
        let (sha256, bytes) = digest(&files);
        assert_eq!(bytes, 6);

        // The construction, written out: paths in byte order, each with its length before it.
        let mut expected = Sha256::new();
        expected.update(b"rfm corpus sample folder digest v1\0");
        for (path, content) in [("a.txt", "1"), ("d/b.txt", "22"), ("d/e/c.txt", "333")] {
            expected.update((path.len() as u64).to_le_bytes());
            expected.update(path);
            expected.update(sha256_of(content));
        }
        assert_eq!(sha256, hex(&expected.finalize()));

        // The order the files were written in does not matter; an empty folder does not count.
        let reversed = [("d/e/c.txt", "333"), ("a.txt", "1"), ("d/b.txt", "22")];
        assert_eq!(digest(&reversed).0, sha256);
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &files);
        std::fs::create_dir_all(dir.path().join("empty/inside")).unwrap();
        assert_eq!(folder_digest(dir.path()).unwrap().0, sha256);
        assert_eq!(pin(Kind::Folder, dir.path()).unwrap().sha256, sha256);

        // Anything else does: a byte of content, a name, a file moved, added or removed, and
        // the place where a folder's name ends.
        for changed in [
            &[("d/b.txt", "23"), ("a.txt", "1"), ("d/e/c.txt", "333")][..],
            &[("d/B.txt", "22"), ("a.txt", "1"), ("d/e/c.txt", "333")],
            &[("b.txt", "22"), ("a.txt", "1"), ("d/e/c.txt", "333")],
            &[
                ("d/b.txt", "22"),
                ("a.txt", "1"),
                ("d/e/c.txt", "333"),
                ("z", ""),
            ],
            &[("d/b.txt", "22"), ("a.txt", "1")],
            &[("d/b.txt", "22"), ("a.txt", "1"), ("de/c.txt", "333")],
        ] {
            assert_ne!(digest(changed).0, sha256, "{changed:?}");
        }
        assert!(folder_digest(&dir.path().join("absent")).is_err());
        assert_eq!(digest(&[]).1, 0);
    }

    fn sha256_of(content: &str) -> [u8; 32] {
        sha256(content.as_bytes())
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_folder_is_refused_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "1").unwrap();
        std::os::unix::fs::symlink("/etc", dir.path().join("link")).unwrap();
        assert!(folder_digest(dir.path()).is_err());
    }

    #[test]
    fn a_package_saved_again_has_the_same_digest() {
        let first = digest(&package(SAVED, "1"));
        assert_eq!(digest(&package(SAVED_LATER, "1")), first);
        // The navigation pane's part in the other byte order, and the parts in another order
        // in the archive, as a second save may write them.
        let navigation =
            format!("<dataroot xmlns:xsi=\"y\" generated=\"{SAVED_LATER}\"><G/></dataroot>");
        let reordered = TwbxBuilder::new()
            .file("template/database/objects/tableOrders.xsd", "<xsd:schema/>")
            .file(
                "template/database/relationships.xml",
                "<dataroot><r/></dataroot>",
            )
            .file(NAVIGATION, utf16(&navigation, false))
            .file(ROWS, rows(SAVED_LATER, "1"))
            .file("[Content_Types].xml", "<Types/>");
        assert_eq!(digest(&reordered), first);
    }

    #[test]
    fn the_digest_of_a_package_is_its_parts_names_and_content() {
        // Written out for a package with one part that carries a save time and one that does
        // not: the time's value is left out, the quotes around it stay.
        let carrying = "<dataroot generated=\"2026-01-02T03:04:05\"/>";
        let package = TwbxBuilder::new()
            .file("template/database/navpane.xml", carrying)
            .file("a.txt", "plain")
            .directory("template/");
        let mut expected = Sha256::new();
        expected.update(b"rfm corpus sample accdt digest v1\0");
        for (path, content) in [
            ("a.txt", "plain"),
            ("template/", ""),
            (
                "template/database/navpane.xml",
                "<dataroot generated=\"\"/>",
            ),
        ] {
            expected.update((path.len() as u64).to_le_bytes());
            expected.update(path);
            expected.update(sha256_of(content));
        }
        assert_eq!(digest(&package), hex(&expected.finalize()));
        assert_eq!(
            pin(Kind::Accdt, package.write_temp("a.accdt").path())
                .unwrap()
                .sha256,
            digest(&package)
        );
    }

    #[test]
    fn nothing_but_the_save_time_is_set_aside() {
        let first = digest(&package(SAVED, "1"));
        let with = |path: &str, content: Vec<u8>| {
            let mut changed = TwbxBuilder::new();
            let mut replaced = false;
            for (name, bytes) in parts(&package(SAVED, "1")) {
                if name == path {
                    changed = changed.file(name, content.clone());
                    replaced = true;
                } else {
                    changed = changed.file(name, bytes);
                }
            }
            if !replaced {
                changed = changed.file(path, content.clone());
            }
            digest(&changed)
        };
        let row_part = |text: String| with(ROWS, text.into_bytes());

        // A row's content, and any byte of a part that carries no save time.
        assert_ne!(digest(&package(SAVED, "2")), first);
        assert_ne!(with("[Content_Types].xml", b"<Types />".to_vec()), first);
        // A part added, and a save time in a part that is not one of those that carry it.
        assert_ne!(with("template/extra.xml", b"<x/>".to_vec()), first);
        let elsewhere = format!("<dataroot generated=\"{SAVED_LATER}\"><r/></dataroot>");
        assert_ne!(
            with(
                "template/database/relationships.xml",
                elsewhere.into_bytes()
            ),
            first
        );
        let nested = "template/database/objects/sampleData/more/tableOrders.xml";
        assert_ne!(
            with(nested, rows(SAVED, "1").into_bytes()),
            with(nested, rows(SAVED_LATER, "1").into_bytes())
        );

        // In a part that carries it: a value that is not a time of saving, the attribute under
        // another name or on another element, and a second `dataroot` after the first.
        for value in [
            "2026-01-02",
            "2026-01-02T03:04:05Z",
            "2026-01-02 03:04:05",
            "yesterday",
        ] {
            assert_ne!(row_part(rows(value, "1")), first, "{value:?}");
        }
        // The time's value is left out of the hash and nothing is put in its place, so a part
        // that has no value there digests as one that has a time.
        assert_eq!(row_part(rows("", "1")), first);
        assert_ne!(
            row_part(rows(SAVED, "1").replace(" generated=", " saved=")),
            first
        );
        let other = |saved: &str| {
            rows(SAVED, "1").replace("<Orders>", &format!("<Orders generated=\"{saved}\">"))
        };
        assert_ne!(row_part(other(SAVED)), row_part(other(SAVED_LATER)));
        let twice = |saved: &str| format!("{}<dataroot generated=\"{saved}\"/>", rows(SAVED, "1"));
        assert_ne!(row_part(twice(SAVED)), row_part(twice(SAVED_LATER)));
        // The declaration in the inline schema is not the attribute.
        let declared = |saved: &str| {
            rows(SAVED, "1").replace("type=\"xsd:dateTime\"", &format!("default=\"{saved}\""))
        };
        assert_ne!(row_part(declared(SAVED)), row_part(declared(SAVED_LATER)));
        // Nor is a tag written as text before the element, in a comment, a CDATA section or a
        // processing instruction: a time there counts, and the element's own is still left out.
        for (open, close) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?note ", "?>")] {
            let as_text = |written: &str, saved: &str| {
                let text = format!("</xsd:schema>{open}<dataroot generated=\"{written}\">{close}");
                let part = rows(saved, "1").replace("</xsd:schema>", &text);
                assert!(part.contains(&text), "{open}");
                row_part(part)
            };
            assert_ne!(as_text(SAVED, SAVED), first, "{open}");
            assert_eq!(as_text(SAVED, SAVED), as_text(SAVED, SAVED_LATER), "{open}");
            assert_ne!(as_text(SAVED, SAVED), as_text(SAVED_LATER, SAVED), "{open}");
        }
        // The same before the root element, where a comment or an instruction may stand, and
        // in the navigation pane's part, which is UTF-16.
        let before_the_root = |written: &str, saved: &str| {
            let text =
                format!("<?xml version=\"1.0\"?><!-- <dataroot generated=\"{written}\"> -->");
            row_part(rows(saved, "1").replace("<?xml version=\"1.0\"?>", &text))
        };
        assert_eq!(
            before_the_root(SAVED, SAVED),
            before_the_root(SAVED, SAVED_LATER)
        );
        assert_ne!(
            before_the_root(SAVED, SAVED),
            before_the_root(SAVED_LATER, SAVED)
        );
        // A document type declaration before the element: nothing is set aside, so the time in
        // an entity's value counts, and so does the element's own.
        let declaring = |in_entity: &str, saved: &str| {
            let doctype = format!(
                "<?xml version=\"1.0\"?>\n<!DOCTYPE root [<!ENTITY e \"<dataroot \
                 generated='{in_entity}'>\">]>"
            );
            let part = rows(saved, "1").replace("<?xml version=\"1.0\"?>", &doctype);
            assert!(part.contains(&doctype));
            row_part(part)
        };
        assert_ne!(
            declaring(SAVED, SAVED),
            declaring(SAVED_LATER, SAVED),
            "the entity's value"
        );
        assert_ne!(
            declaring(SAVED, SAVED),
            declaring(SAVED, SAVED_LATER),
            "the element after a document type declaration"
        );
        let pane = |written: &str, saved: &str| {
            let text = format!(
                "<?note <dataroot generated=\"{written}\">?><dataroot xmlns:xsi=\"y\" \
                 generated=\"{saved}\"><G/></dataroot>"
            );
            with(NAVIGATION, utf16(&text, false))
        };
        assert_eq!(pane(SAVED, SAVED), pane(SAVED, SAVED_LATER));
        assert_ne!(pane(SAVED, SAVED), pane(SAVED_LATER, SAVED));
    }

    /// The file entries of a built package, in archive order.
    fn parts(package: &TwbxBuilder) -> Vec<(String, Vec<u8>)> {
        let mut archive = ZipArchive::new(Cursor::new(package.build())).unwrap();
        (0..archive.len())
            .map(|index| {
                let mut entry = archive.by_index(index).unwrap();
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).unwrap();
                (entry.name().unwrap().into_owned(), bytes)
            })
            .collect()
    }

    #[test]
    fn the_save_time_is_found_however_the_tag_is_written() {
        let found = |part: &[u8]| save_time(part).map(|range| part[range].to_vec());
        let time = Some(SAVED.as_bytes().to_vec());
        for tag in [
            format!("<dataroot generated=\"{SAVED}\">"),
            format!("<dataroot generated='{SAVED}'>"),
            format!("<dataroot\n  xmlns:xsi = \"y\"\n  generated = \"{SAVED}\" >"),
            format!("<dataroot a='>' generated=\"{SAVED}\"/>"),
            format!(
                "<?xml version=\"1.0\"?><root><datarootx generated=\"no\"/><dataroot generated=\"{SAVED}\">"
            ),
            // A tag written as text, with another time, before the element.
            format!(
                "<!-- <dataroot generated=\"{SAVED_LATER}\"> --><dataroot generated=\"{SAVED}\">"
            ),
            format!(
                "<root><![CDATA[<dataroot generated=\"{SAVED_LATER}\">]]><dataroot generated=\"{SAVED}\">"
            ),
            format!(
                "<?note <dataroot generated=\"{SAVED_LATER}\">?><dataroot generated=\"{SAVED}\">"
            ),
            format!(
                "<!----><!-- > --><![CDATA[]]]]><![CDATA[>]]><?p?><dataroot generated=\"{SAVED}\">"
            ),
            // The words of a document type declaration, as text.
            format!("<!-- <!DOCTYPE r> --><?p <!DOCTYPE r>?><dataroot generated=\"{SAVED}\">"),
        ] {
            assert_eq!(found(tag.as_bytes()), time, "{tag}");
            for big_endian in [false, true] {
                let wide = utf16(&tag, big_endian);
                let range = save_time(&wide).unwrap_or_else(|| panic!("{tag}"));
                assert_eq!(wide[range.clone()], utf16(SAVED, big_endian)[2..], "{tag}");
                assert_eq!(range.len(), 2 * SAVED.len());
            }
        }
        // Text outside ASCII before and inside the tag, in both encodings.
        let accented = format!("<r t=\"é\u{1F600}\"/><dataroot n=\"é\" generated=\"{SAVED}\">");
        assert_eq!(found(accented.as_bytes()), time);
        let wide = utf16(&accented, false);
        assert_eq!(wide[save_time(&wide).unwrap()], utf16(SAVED, false)[2..]);

        for none in [
            "",
            "<root/>",
            "<dataroot>",
            "<dataroot/>",
            "<dataroot generated>",
            "<dataroot generated=2026-01-02T03:04:05>",
            "<dataroot generated=\"2026-01-02T03:04:0\">",
            "<dataroot generated=\"2026-01-02T03:04:055\">",
            "<dataroot generated=\"2026-01-02t03:04:05\">",
            "<dataroots generated=\"2026-01-02T03:04:05\">",
            "<xsd:attribute name=\"generated\" default=\"2026-01-02T03:04:05\"/>",
            // Only as text, ended or not.
            "<!-- <dataroot generated=\"2026-01-02T03:04:05\"> -->",
            "<r><![CDATA[<dataroot generated=\"2026-01-02T03:04:05\">]]></r>",
            "<?note <dataroot generated=\"2026-01-02T03:04:05\">?>",
            "<!-- <dataroot generated=\"2026-01-02T03:04:05\">",
            "<r><![CDATA[<dataroot generated=\"2026-01-02T03:04:05\">",
            "<?note <dataroot generated=\"2026-01-02T03:04:05\">",
            // After a document type declaration, with or without the tag in an entity's value.
            "<!DOCTYPE r><dataroot generated=\"2026-01-02T03:04:05\">",
            "<?xml version=\"1.0\"?>\n<!DOCTYPE r [<!ENTITY e \"<dataroot \
             generated='2027-11-12T13:14:15'>\">]><r><dataroot generated=\"2026-01-02T03:04:05\">",
            "<!DOCTYPE r [<!ENTITY e 'x'>]>",
        ] {
            assert_eq!(found(none.as_bytes()), None, "{none}");
            assert_eq!(save_time(&utf16(none, false)), None, "{none}");
        }
    }

    #[test]
    fn a_part_cut_anywhere_is_read_without_a_panic() {
        let whole = format!(
            "<?xml version='1.0'?><!-- c --><root><![CDATA[x]]><dataroot xmlns:xsi = 'y' \
             generated = \"{SAVED}\" ><a/></dataroot>"
        );
        for bytes in [
            whole.clone().into_bytes(),
            utf16(&whole, false),
            utf16(&whole, true),
        ] {
            for length in 0..=bytes.len() {
                let _ = save_time(&bytes[..length]);
            }
        }
        for odd in [
            &[0xFF][..],
            &[0xFF, 0xFE],
            &[0xFE, 0xFF, 0x00],
            &[0xFF, 0xFE, b'<'],
            b"<dataroot\0",
        ] {
            assert_eq!(save_time(odd), None);
        }
        assert!(accdt_digest(b"not an archive").is_err());
        assert!(accdt_digest(b"").is_err());
        assert!(accdt_digest(&package(SAVED, "1").build()[..60]).is_err());
    }

    #[test]
    fn only_the_two_kinds_of_part_carry_a_save_time() {
        for path in [
            NAVIGATION,
            ROWS,
            "template/database/objects/sampleData/tableA.xml",
        ] {
            assert!(carries_save_time(path.as_bytes()), "{path}");
        }
        for path in [
            "template/database/Navpane.xml",
            "navpane.xml",
            "template/database/navpane.xml.bak",
            "template/database/relationships.xml",
            "template/database/objects/sampleData/table.xml",
            "template/database/objects/sampleData/tableOrders.xsd",
            "template/database/objects/sampleData/more/tableOrders.xml",
            "template/database/objects/tableOrders.xml",
            "x/template/database/objects/sampleData/tableOrders.xml",
        ] {
            assert!(!carries_save_time(path.as_bytes()), "{path}");
        }
    }

    #[test]
    fn a_folder_is_unpacked_inside_its_directory_and_nowhere_else() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sample");
        let archive = TwbxBuilder::new()
            .directory("Sales.Report/")
            .file("Sales.Report/definition.pbir", "{}")
            .file("Sales.Report\\pages\\one.json", "one")
            .directory("empty/")
            .build();
        unpack_folder(&archive, &target).unwrap();
        assert_eq!(
            std::fs::read(target.join("Sales.Report/pages/one.json")).unwrap(),
            b"one"
        );
        assert!(target.join("empty").is_dir());
        let (_, bytes) = folder_digest(&target).unwrap();
        assert_eq!(bytes, 5);
        // It does not write into a folder that is already there.
        assert!(unpack_folder(&archive, &target).is_err());

        for name in [
            "../outside.txt",
            "a/../../outside.txt",
            "a\\..\\..\\outside.txt",
            "/outside.txt",
            "\\outside.txt",
            "C:/outside.txt",
            "c:outside.txt",
            "a//b.txt",
            "./a.txt",
            "a/./b.txt",
            "a.txt:stream",
        ] {
            let target = dir.path().join("refused").join(name.len().to_string());
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            let _ = std::fs::remove_dir_all(&target);
            let archive = TwbxBuilder::new()
                .file("ok.txt", "ok")
                .file(name, "x")
                .build();
            assert!(unpack_folder(&archive, &target).is_err(), "{name:?}");
            assert!(!dir.path().join("outside.txt").exists(), "{name:?}");
            assert!(
                !dir.path().join("refused").join("outside.txt").exists(),
                "{name:?}"
            );
        }
        assert!(unpack_folder(b"not an archive", &dir.path().join("none")).is_err());
    }

    /// An archive that holds a file and, after it, an entry that is a link to `target`.
    fn an_archive_with_a_link(file: &str, name: &str, target: &str) -> Vec<u8> {
        TwbxBuilder::new()
            .file(file, "ok")
            .link(name, target)
            .build()
    }

    #[test]
    fn a_link_in_an_archive_is_refused_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, "untouched").unwrap();
        let absolute = outside.to_str().unwrap().to_owned();
        for (name, target) in [
            ("link", "../outside.txt"),
            ("link", absolute.as_str()),
            ("link", "ok.txt"),
            ("sub/link", "../ok.txt"),
            ("link.txt", "."),
        ] {
            let archive = an_archive_with_a_link("ok.txt", name, target);
            // The entry is a link as the reader sees it: this is a test of the refusal.
            let mut read = ZipArchive::new(Cursor::new(&archive)).unwrap();
            assert!(read.by_index(1).unwrap().is_symlink(), "{name} -> {target}");

            let folder = dir.path().join("sample");
            let error = unpack_folder(&archive, &folder).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("cannot digest the sample: unsafe entry {name:?}"),
                "{name} -> {target}"
            );
            // Nothing was made for the entry, neither a link nor a file that holds its target,
            // and nothing outside the folder was touched. The file before it is all there is.
            assert!(
                std::fs::symlink_metadata(folder.join(name)).is_err(),
                "{name} -> {target}"
            );
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "untouched");
            std::fs::remove_file(folder.join("ok.txt")).unwrap();
            std::fs::remove_dir(&folder).unwrap_or_else(|e| panic!("{name} -> {target}: {e}"));
        }
        // A package is never unpacked, so a link in one is content like any other: its digest
        // changes with the link's target and nothing is followed.
        let package =
            |target: &str| accdt_digest(&an_archive_with_a_link("ok.txt", "link", target)).unwrap();
        assert_ne!(package("../outside.txt"), package("ok.txt"));
        // What is digested for the link is its target's path, as the archive holds it. The
        // target here is a file that exists and holds other text: had the link been followed,
        // that text would have been digested and this digest would not be the one below.
        let mut expected = Sha256::new();
        expected.update(ACCDT_DOMAIN);
        for (path, content) in [("link", absolute.as_str()), ("ok.txt", "ok")] {
            expected.update((path.len() as u64).to_le_bytes());
            expected.update(path);
            expected.update(sha256_of(content));
        }
        assert_eq!(package(&absolute), hex(&expected.finalize()));
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "untouched");
    }

    #[test]
    fn a_subfolder_ignores_outside_links_but_refuses_links_it_would_keep() {
        let dir = tempfile::tempdir().unwrap();
        let subfolder = Some("release/samples");
        let file = "release/samples/ok.txt";
        let archive = an_archive_with_a_link(file, "release/extras/link", "document.txt");
        let kept = dir.path().join("kept");
        unpack_folder_with_subfolder(&archive, &kept, subfolder).unwrap();
        assert_eq!(std::fs::read(kept.join("ok.txt")).unwrap(), b"ok");
        assert_eq!(std::fs::read_dir(kept).unwrap().count(), 1);

        let archive = an_archive_with_a_link(file, "release/samples/link", "ok.txt");
        let error = unpack_folder_with_subfolder(&archive, &dir.path().join("refused"), subfolder)
            .unwrap_err();
        assert!(error.to_string().contains("unsafe entry"));
    }

    #[test]
    fn subfolder_indexes_keep_archive_order_instead_of_name_order() {
        let bytes = TwbxBuilder::new()
            .file("release/other/z.txt", "outside")
            .file("release/samples/z.txt", "last name")
            .file("release/samples-extra/a.txt", "outside")
            .directory("release/samples/")
            .file("release/samples/a.txt", "first name")
            .build();
        let mut archive = ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
        let names: Vec<_> = subfolder_indexes(&archive, "release/samples")
            .unwrap()
            .into_iter()
            .map(|index| archive.by_index_raw(index).unwrap().name_raw().to_vec())
            .collect();
        assert_eq!(
            names,
            [
                b"release/samples/z.txt".as_slice(),
                b"release/samples/",
                b"release/samples/a.txt",
            ]
        );
    }

    #[test]
    fn a_subfolder_must_name_a_directory_with_safe_entries() {
        let dir = tempfile::tempdir().unwrap();
        for (index, (file, reason)) in [
            ("release/samples-other/ok.txt", "subfolder is missing"),
            ("release/samples", "subfolder is not a directory"),
            ("release/samples/invalid:name.txt", "unsafe entry"),
        ]
        .into_iter()
        .enumerate()
        {
            let archive = TwbxBuilder::new().file(file, "ok").build();
            let error = unpack_folder_with_subfolder(
                &archive,
                &dir.path().join(index.to_string()),
                Some("release/samples"),
            )
            .unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn a_missing_sample_is_skipped_or_fails_when_samples_are_required() {
        let two = format!(
            "{ENTRY}extension = \"bin\"\n{}kind = \"folder\"\n",
            ENTRY.replace("orders-1", "stock")
        );
        let (_dir, store) = a_store(&two);
        let manifest = store.manifest().unwrap();
        let orders = manifest.get("orders-1").unwrap();

        assert_eq!(lookup(&store, orders, false), Ok(None));
        let message = lookup(&store, orders, true).unwrap_err();
        assert!(
            message.starts_with("sample `orders-1` of source `ledger` is missing at ")
                && message.ends_with(
                    " and RFM_REQUIRE_CORPUS is set; run `cargo xtask corpus fetch --source ledger`"
                ),
            "{message}"
        );
        let missing = present_and_missing(&store, &manifest, false).unwrap();
        assert_eq!(
            missing,
            (Vec::new(), vec!["orders-1".to_owned(), "stock".to_owned()])
        );
        assert!(present_and_missing(&store, &manifest, true).is_err());

        // Present: a file for a file, a folder for a folder, and not the other way round.
        std::fs::create_dir_all(store.files_dir().join("orders-1.bin")).unwrap();
        std::fs::write(store.files_dir().join("stock"), b"a file").unwrap();
        assert_eq!(lookup(&store, orders, false), Ok(None));
        std::fs::remove_dir(store.files_dir().join("orders-1.bin")).unwrap();
        std::fs::remove_file(store.files_dir().join("stock")).unwrap();
        std::fs::write(store.files_dir().join("orders-1.bin"), b"x").unwrap();
        std::fs::create_dir(store.files_dir().join("stock")).unwrap();
        let (present, missing) = present_and_missing(&store, &manifest, true).unwrap();
        assert_eq!(missing, Vec::<String>::new());
        assert_eq!(
            present,
            [
                (
                    "orders-1".to_owned(),
                    store.files_dir().join("orders-1.bin")
                ),
                ("stock".to_owned(), store.files_dir().join("stock")),
            ]
        );
        assert_eq!(
            sample_in(&store, "stock", true),
            Some(store.files_dir().join("stock"))
        );
        assert_eq!(all_in(&store, true), present);
    }

    #[test]
    fn a_skip_says_which_samples_and_how_to_fetch_them() {
        let (_dir, store) = a_store(ENTRY);
        let ids = |ids: &[&str]| ids.iter().map(|&id| id.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            not_fetched(&store, &ids(&["orders-1"]), 1),
            "sample `orders-1` of source `ledger` not fetched; run `cargo xtask corpus fetch \
             --source ledger`"
        );
        assert_eq!(
            not_fetched(&store, &ids(&["orders-1"]), 3),
            "1 of 3 samples of source `ledger` not fetched (orders-1); run `cargo xtask corpus \
             fetch --source ledger`"
        );
        assert_eq!(
            not_fetched(&store, &ids(&["a", "b"]), 2),
            "2 of 2 samples of source `ledger` not fetched (a, b); run `cargo xtask corpus fetch \
             --source ledger`"
        );
    }

    #[test]
    #[should_panic(expected = "`absent` is not a sample id in ")]
    fn a_sample_the_manifest_does_not_list_is_a_mistake_in_the_test() {
        let (_dir, store) = a_store(ENTRY);
        let _ = sample_in(&store, "absent", false);
    }

    #[test]
    #[should_panic(expected = "is not a source's name")]
    fn a_name_that_is_no_sources_is_a_mistake_in_the_test() {
        let _ = sample("workbooks", "lod");
    }

    /// Run only by [`a_missing_sample_writes_the_corpus_skip_line`], in a child process.
    #[test]
    #[ignore = "a helper run by a_missing_sample_writes_the_corpus_skip_line"]
    fn skip_two_missing_samples_in_a_passing_test() {
        let two = format!("{ENTRY}{}", ENTRY.replace("orders-1", "stock"));
        let (_dir, store) = a_store(&two);
        assert_eq!(sample_in(&store, "stock", false), None);
        assert!(all_in(&store, false).is_empty());
    }

    #[test]
    fn a_missing_sample_writes_the_corpus_skip_line() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "samples::tests::skip_two_missing_samples_in_a_passing_test",
                "--ignored",
                "--test-threads=1",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        // The same line as a missing corpus workbook writes, counted with them.
        for expected in [
            "SKIPPED corpus test (skip 1 in this test binary): sample `stock` of source `ledger` \
             not fetched; run `cargo xtask corpus fetch --source ledger`. Set \
             RFM_REQUIRE_CORPUS=1 to fail instead.\n",
            "SKIPPED corpus test (skip 2 in this test binary): 2 of 2 samples of source `ledger` \
             not fetched (orders-1, stock); run `cargo xtask corpus fetch --source ledger`. Set \
             RFM_REQUIRE_CORPUS=1 to fail instead.\n",
        ] {
            assert!(stderr.contains(expected), "{stderr}");
        }
    }
}
