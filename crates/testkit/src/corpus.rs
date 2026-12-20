//! The test corpus: public sample workbooks listed in `corpus/manifest.toml`, fetched by URL into
//! `corpus/workbooks/<id>.twbx` (gitignored) by `cargo xtask corpus fetch`, with their hashes
//! pinned in `corpus/manifest.lock.toml`.
//!
//! Tests that need a corpus workbook call [`workbook`] or [`all`]. When a file is missing they
//! skip, unless the environment variable [`REQUIRE_ENV`] is set (CI sets `RFM_REQUIRE_CORPUS=1`),
//! in which case they panic so corpus tests can never silently skip. A skip is never silent
//! either: each one writes a `SKIPPED corpus test` line to the process's stderr past the test
//! harness's capture, so it shows even when the test passes (see [`skipped`]).
//!
//! Oracle captures of the corpus views are cached the same way: `cargo xtask corpus capture`
//! writes `corpus/captures/<id>.json` (gitignored), and tests that compare against Tableau call
//! [`capture`]. A missing capture skips the same way, unless [`REQUIRE_CAPTURES_ENV`] is set. A
//! capture that is present must be the one pinned in `corpus/captures.lock.toml` (by SHA-256,
//! [`check_pin`]): another one fails the test, unless [`CAPTURE_OVERRIDE_ENV`] is set, which goes
//! on with it and says on stderr that its comparisons are not the project's.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rfm_ir::pins::{CAPTURE_LOCK_FILE, CaptureLock, PinKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::workspace_root;

mod digest;

pub use digest::{LockDigest, lock_digest};

/// Environment variable that turns a missing corpus workbook from a skip into a test failure.
/// Any value other than empty, `0` or `false` counts as set.
pub const REQUIRE_ENV: &str = "RFM_REQUIRE_CORPUS";

/// Environment variable that turns a missing oracle capture from a skip into a test failure.
/// Any value other than empty, `0` or `false` counts as set.
pub const REQUIRE_CAPTURES_ENV: &str = "RFM_REQUIRE_CAPTURES";

/// Environment variable naming a directory searched for `<id>.json` captures before
/// `corpus/captures/`.
pub const CAPTURE_DIR_ENV: &str = "RFM_CAPTURE_DIR";

/// Environment variable that lets a test go on with a capture that is not the pinned one (a
/// capture of one's own), writing a `CAPTURE NOT PINNED` line to stderr for each. Any value
/// other than empty, `0` or `false` counts as set.
pub const CAPTURE_OVERRIDE_ENV: &str = "RFM_CAPTURE_OVERRIDE";

/// The corpus manifest, `corpus/manifest.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The workbooks, in manifest order.
    #[serde(rename = "workbook", default)]
    pub workbooks: Vec<Entry>,
}

/// One workbook of the corpus manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Short identifier, `[a-z0-9][a-z0-9-]*`; the file is `corpus/workbooks/<id>.twbx`.
    pub id: String,
    /// Title of the workbook.
    pub title: String,
    /// Profile name of the author, for attribution.
    pub author: String,
    /// Public page where the workbook is published.
    pub source_page: String,
    /// URL from which the packaged workbook is downloaded.
    pub download_url: String,
    /// Path of the default view, after `/views/<workbook>/`.
    pub default_view: String,
}

impl Manifest {
    /// Parses and validates a manifest.
    ///
    /// # Errors
    ///
    /// Returns an error if the text is not valid TOML of the expected shape, if an id is
    /// malformed or repeated, or if a URL is not `https`.
    pub fn parse(text: &str) -> Result<Self, CorpusError> {
        let manifest: Self = toml::from_str(text).map_err(|e| CorpusError::Toml(e.to_string()))?;
        let mut seen = BTreeSet::new();
        for entry in &manifest.workbooks {
            validate_id(&entry.id)?;
            if !seen.insert(entry.id.as_str()) {
                return Err(CorpusError::Invalid(format!(
                    "workbook id `{}` appears more than once",
                    entry.id
                )));
            }
            for (field, url) in [
                ("source_page", &entry.source_page),
                ("download_url", &entry.download_url),
            ] {
                if !url.starts_with("https://") {
                    return Err(CorpusError::Invalid(format!(
                        "`{field}` of `{}` must be an https URL",
                        entry.id
                    )));
                }
            }
        }
        Ok(manifest)
    }

    /// Reads and validates a manifest file.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or is invalid (see [`Manifest::parse`]).
    pub fn load(path: &Path) -> Result<Self, CorpusError> {
        let text = std::fs::read_to_string(path).map_err(|source| CorpusError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text)
    }

    /// The entry with the given id.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.workbooks.iter().find(|entry| entry.id == id)
    }
}

/// The corpus lock, `corpus/manifest.lock.toml`: the lock digest of each workbook as last
/// fetched ([`lock_digest`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    /// Entries, sorted by id.
    #[serde(rename = "workbook", default)]
    pub workbooks: Vec<LockEntry>,
}

/// The pinned hash of one corpus workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockEntry {
    /// Workbook id, as in the manifest.
    pub id: String,
    /// Lowercase hexadecimal lock digest of the workbook, as computed by [`lock_digest`]. It
    /// covers entry paths and contents but not archive metadata, because the download service
    /// stamps the download time into every archive, and not the server's build comment, which
    /// changes with every upgrade of the server.
    pub content_sha256: String,
    /// The version in the workbook's build comment when it was pinned. Information only: it is
    /// not part of the digest and is never compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

impl Lock {
    /// Parses and validates a lock.
    ///
    /// # Errors
    ///
    /// Returns an error if the text is not valid TOML of the expected shape, or an id or hash is
    /// malformed or repeated.
    pub fn parse(text: &str) -> Result<Self, CorpusError> {
        let mut lock: Self = toml::from_str(text).map_err(|e| CorpusError::Toml(e.to_string()))?;
        let mut seen = BTreeSet::new();
        for entry in &lock.workbooks {
            validate_id(&entry.id)?;
            if !seen.insert(entry.id.as_str()) {
                return Err(CorpusError::Invalid(format!(
                    "lock entry `{}` appears more than once",
                    entry.id
                )));
            }
            if entry.content_sha256.len() != 64
                || !entry
                    .content_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(CorpusError::Invalid(format!(
                    "content_sha256 of `{}` must be 64 lowercase hexadecimal digits",
                    entry.id
                )));
            }
            if let Some(build) = &entry.build
                && (build.is_empty() || !build.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
            {
                return Err(CorpusError::Invalid(format!(
                    "build of `{}` must be digits and dots",
                    entry.id
                )));
            }
        }
        lock.workbooks.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(lock)
    }

    /// Reads a lock file. A missing file is an empty lock.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be read or is invalid.
    pub fn load(path: &Path) -> Result<Self, CorpusError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(CorpusError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    /// The pinned content digest of a workbook.
    #[must_use]
    pub fn content_sha256(&self, id: &str) -> Option<&str> {
        self.workbooks
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.content_sha256.as_str())
    }

    /// Pins the lock digest of a workbook, with its build comment's version, replacing any
    /// previous values.
    pub fn set(&mut self, id: &str, digest: &LockDigest) {
        let entry = LockEntry {
            id: id.to_owned(),
            content_sha256: digest.sha256.clone(),
            build: digest.build.clone(),
        };
        match self
            .workbooks
            .binary_search_by(|entry| entry.id.as_str().cmp(id))
        {
            Ok(i) => self.workbooks[i] = entry,
            Err(i) => self.workbooks.insert(i, entry),
        }
    }

    /// The lock file text: deterministic, sorted by id, with a header comment.
    #[must_use]
    pub fn to_toml(&self) -> String {
        let mut text = String::from(
            "# Generated by `cargo xtask corpus fetch`; do not edit by hand.\n\
             # Lock digest of each corpus workbook as last fetched (see corpus/README.md); `build`\n\
             # is the server's build comment at pinning time, for information, not compared.\n\
             # A mismatch means the upstream workbook changed; review it, then accept it with\n\
             # `cargo xtask corpus fetch --id <id> --force`.\n",
        );
        let mut entries: Vec<_> = self.workbooks.iter().collect();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        for entry in entries {
            // Ids, hashes and builds are validated to plain ASCII, so they need no TOML escaping.
            let _ = write!(
                text,
                "\n[[workbook]]\nid = \"{}\"\ncontent_sha256 = \"{}\"\n",
                entry.id, entry.content_sha256
            );
            if let Some(build) = &entry.build {
                let _ = writeln!(text, "build = \"{build}\"");
            }
        }
        text
    }
}

fn validate_id(id: &str) -> Result<(), CorpusError> {
    let mut bytes = id.bytes();
    let valid = bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(CorpusError::Invalid(format!(
            "workbook id `{id}` must match [a-z0-9][a-z0-9-]*"
        )))
    }
}

/// A corpus manifest or lock that cannot be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CorpusError {
    /// The file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The file.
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
    /// A packaged workbook cannot be digested.
    #[error("cannot digest the archive: {0}")]
    Archive(String),
}

/// `corpus/` in the workspace.
#[must_use]
pub fn corpus_dir() -> PathBuf {
    workspace_root().join("corpus")
}

/// `corpus/manifest.toml`.
#[must_use]
pub fn manifest_path() -> PathBuf {
    corpus_dir().join("manifest.toml")
}

/// `corpus/manifest.lock.toml`.
#[must_use]
pub fn lock_path() -> PathBuf {
    corpus_dir().join("manifest.lock.toml")
}

/// `corpus/workbooks/`, where fetched workbooks live.
#[must_use]
pub fn workbooks_dir() -> PathBuf {
    corpus_dir().join("workbooks")
}

/// Where the workbook with the given id is stored, whether or not it is present.
#[must_use]
pub fn workbook_path(id: &str) -> PathBuf {
    workbooks_dir().join(format!("{id}.twbx"))
}

/// `corpus/captures/`, where `cargo xtask corpus capture` writes oracle captures.
#[must_use]
pub fn captures_dir() -> PathBuf {
    corpus_dir().join("captures")
}

/// Where `cargo xtask corpus capture` writes the capture of the workbook with the given id.
#[must_use]
pub fn capture_path(id: &str) -> PathBuf {
    captures_dir().join(format!("{id}.json"))
}

/// Whether [`REQUIRE_ENV`] is set, so missing corpus files must fail tests.
#[must_use]
pub fn is_required() -> bool {
    env_flag(REQUIRE_ENV)
}

/// Whether [`REQUIRE_CAPTURES_ENV`] is set, so missing captures must fail tests.
#[must_use]
pub fn captures_required() -> bool {
    env_flag(REQUIRE_CAPTURES_ENV)
}

/// Whether [`CAPTURE_OVERRIDE_ENV`] is set: a sample's capture that is not the pinned one is
/// read anyway, and said so.
#[must_use]
pub fn capture_overridden() -> bool {
    env_flag(CAPTURE_OVERRIDE_ENV)
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| !matches!(value.trim(), "" | "0" | "false"))
}

/// The path of the cached oracle capture of a corpus workbook, or `None` (with a note on
/// stderr) if there is none. Looks in the directory named by [`CAPTURE_DIR_ENV`] first, then in
/// `corpus/captures/`. A capture found must be the one pinned in `corpus/captures.lock.toml`.
///
/// ```no_run
/// let Some(path) = rfm_testkit::corpus::capture("lod") else {
///     return; // skipped: no capture
/// };
/// # let _ = path;
/// ```
///
/// # Panics
///
/// Panics if `id` is not in the manifest, if no capture exists and [`REQUIRE_CAPTURES_ENV`] is
/// set, or if the capture found is not the pinned one ([`check_pin`]) and
/// [`CAPTURE_OVERRIDE_ENV`] is not set.
#[must_use]
pub fn capture(id: &str) -> Option<PathBuf> {
    assert!(
        manifest().get(id).is_some(),
        "`{id}` is not a workbook id in {}",
        manifest_path().display()
    );
    let custom = std::env::var_os(CAPTURE_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from);
    let dirs: Vec<PathBuf> = custom.into_iter().chain([captures_dir()]).collect();
    capture_in(
        id,
        &dirs,
        &capture_lock(),
        captures_required(),
        env_flag(CAPTURE_OVERRIDE_ENV),
    )
}

/// [`capture`] over given directories, lock and settings.
fn capture_in(
    id: &str,
    dirs: &[PathBuf],
    lock: &CaptureLock,
    required: bool,
    overridden: bool,
) -> Option<PathBuf> {
    let file = PinKind::Capture.file_name(id);
    let Some(path) = dirs
        .iter()
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
    else {
        let pinned = lock
            .get(id, PinKind::Capture)
            .map_or_else(String::new, |pin| {
                format!(
                    " (the pinned one: SHA-256 {}, taken {})",
                    pin.sha256, pin.captured_at
                )
            });
        assert!(
            !required,
            "no oracle capture of `{id}`{pinned} (looked in ${CAPTURE_DIR_ENV} and {}) and \
             {REQUIRE_CAPTURES_ENV} is set; run `cargo xtask corpus capture --id {id}`",
            captures_dir().display()
        );
        skip(
            &format!(
                "no oracle capture of `{id}`{pinned}; run `cargo xtask corpus capture --id {id}`"
            ),
            REQUIRE_CAPTURES_ENV,
        );
        return None;
    };
    match check_pin(lock, id, PinKind::Capture, &path) {
        Ok(()) => Some(path),
        Err(problem) if overridden => {
            not_pinned(&problem);
            Some(path)
        }
        Err(problem) => panic!(
            "{problem}. Place the pinned file there, or set {CAPTURE_OVERRIDE_ENV}=1 to compare \
             with this one anyway (a comparison that is not the project's)"
        ),
    }
}

/// Checks a sample's oracle file against its pin in `lock`.
///
/// # Errors
///
/// A sentence naming the file, its SHA-256 and the pinned one, when the lock pins no file of this
/// kind for the sample, when the file cannot be read, or when its SHA-256 is not the pinned one.
pub fn check_pin(lock: &CaptureLock, id: &str, kind: PinKind, path: &Path) -> Result<(), String> {
    let sha = file_sha256(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    match lock.get(id, kind) {
        None => Err(format!(
            "the {} of `{id}` at {} (SHA-256 {sha}) is not pinned in corpus/{CAPTURE_LOCK_FILE}",
            kind.as_str(),
            path.display()
        )),
        Some(pin) if pin.sha256 == sha => Ok(()),
        Some(pin) => Err(format!(
            "the {} of `{id}` at {} has SHA-256 {sha}, not the pinned {} (taken {}, {}) of \
             corpus/{CAPTURE_LOCK_FILE}",
            kind.as_str(),
            path.display(),
            pin.sha256,
            pin.captured_at,
            pin.browser
        )),
    }
}

/// SHA-256 of a file's bytes, lowercase hexadecimal.
///
/// # Errors
///
/// When the file cannot be read.
pub fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    let mut hex = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// `corpus/captures.lock.toml`, the pins of the samples' oracle files.
#[must_use]
pub fn capture_lock_path() -> PathBuf {
    corpus_dir().join(CAPTURE_LOCK_FILE)
}

/// Parses and validates a capture lock.
///
/// # Errors
///
/// When the text is not valid TOML of the expected shape, or breaks a rule of the format
/// ([`CaptureLock::validate`]).
pub fn parse_capture_lock(text: &str) -> Result<CaptureLock, CorpusError> {
    let mut lock: CaptureLock =
        toml::from_str(text).map_err(|e| CorpusError::Toml(e.to_string()))?;
    lock.validate()
        .map_err(|e| CorpusError::Invalid(e.to_string()))?;
    Ok(lock)
}

/// Reads a capture lock. A missing file is an empty lock.
///
/// # Errors
///
/// When the file exists but cannot be read or is invalid.
pub fn load_capture_lock(path: &Path) -> Result<CaptureLock, CorpusError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_capture_lock(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CaptureLock::default()),
        Err(source) => Err(CorpusError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The capture lock of this workspace.
///
/// # Panics
///
/// Panics if the lock is invalid.
#[must_use]
pub fn capture_lock() -> CaptureLock {
    let path = capture_lock_path();
    load_capture_lock(&path).unwrap_or_else(|e| panic!("capture lock {}: {e}", path.display()))
}

/// The corpus manifest of this workspace.
///
/// # Panics
///
/// Panics if the manifest is missing or invalid.
#[must_use]
pub fn manifest() -> Manifest {
    let path = manifest_path();
    Manifest::load(&path).unwrap_or_else(|e| panic!("corpus manifest {}: {e}", path.display()))
}

/// The path of a corpus workbook, or `None` (with a note on stderr) if it has not been fetched.
///
/// ```no_run
/// let Some(path) = rfm_testkit::corpus::workbook("lod") else {
///     return; // skipped: corpus not fetched
/// };
/// # let _ = path;
/// ```
///
/// # Panics
///
/// Panics if `id` is not in the manifest, or if the file is missing and [`REQUIRE_ENV`] is set.
#[must_use]
pub fn workbook(id: &str) -> Option<PathBuf> {
    assert!(
        manifest().get(id).is_some(),
        "`{id}` is not a workbook id in {}",
        manifest_path().display()
    );
    present_or_skip(id)
}

/// The id and path of every manifest workbook that is present, in manifest order. If any are
/// missing, the test goes on without them and one skip line on stderr names them all.
///
/// # Panics
///
/// Panics if any workbook is missing and [`REQUIRE_ENV`] is set.
#[must_use]
pub fn all() -> Vec<(String, PathBuf)> {
    let workbooks = manifest().workbooks;
    let total = workbooks.len();
    let mut present = Vec::new();
    let mut missing = Vec::new();
    for entry in workbooks {
        let path = workbook_path(&entry.id);
        if path.is_file() {
            present.push((entry.id, path));
        } else {
            assert!(
                !is_required(),
                "corpus workbook `{}` is missing at {} and {REQUIRE_ENV} is set; \
                 run `cargo xtask corpus fetch`",
                entry.id,
                path.display()
            );
            missing.push(entry.id);
        }
    }
    if !missing.is_empty() {
        skip(
            &format!(
                "{} of {total} corpus workbooks not fetched ({}); run `cargo xtask corpus fetch`",
                missing.len(),
                missing.join(", ")
            ),
            REQUIRE_ENV,
        );
    }
    present
}

fn present_or_skip(id: &str) -> Option<PathBuf> {
    let path = workbook_path(id);
    if path.is_file() {
        return Some(path);
    }
    assert!(
        !is_required(),
        "corpus workbook `{id}` is missing at {} and {REQUIRE_ENV} is set; \
         run `cargo xtask corpus fetch`",
        path.display()
    );
    skip(
        &format!("corpus workbook `{id}` not fetched; run `cargo xtask corpus fetch`"),
        REQUIRE_ENV,
    );
    None
}

/// The count behind [`skipped`].
static SKIPS: AtomicUsize = AtomicUsize::new(0);

/// How many corpus skips this process has written so far: calls of [`workbook`] or [`capture`]
/// that found nothing, and calls of [`all`] that found any workbook missing. Each skip line
/// carries the count up to and including itself.
#[must_use]
pub fn skipped() -> usize {
    SKIPS.load(Ordering::Relaxed)
}

/// The count of [`not_pinned`] lines.
static OVERRIDES: AtomicUsize = AtomicUsize::new(0);

/// Writes the line of a capture used under [`CAPTURE_OVERRIDE_ENV`] though it is not the pinned
/// one, past the harness's capture like a skip.
fn not_pinned(problem: &str) {
    let n = OVERRIDES.fetch_add(1, Ordering::Relaxed) + 1;
    let line = format!(
        "CAPTURE NOT PINNED (override {n} in this test binary): {problem}; {CAPTURE_OVERRIDE_ENV} \
         is set, so the test goes on with it, and its comparisons are not the project's.\n"
    );
    let _ignored = std::io::stderr().lock().write_all(line.as_bytes());
}

/// Counts a skip and writes its line, naming the variable that would have made it a failure.
pub(crate) fn skip(what: &str, require: &str) {
    let n = SKIPS.fetch_add(1, Ordering::Relaxed) + 1;
    let line = skip_line(n, what, require);
    // Straight to the process's stderr: libtest captures `eprintln!` of a passing test and
    // shows it only on failure, and a skip must show however the test ends.
    let _ignored = std::io::stderr().lock().write_all(line.as_bytes());
}

fn skip_line(n: usize, what: &str, require: &str) -> String {
    format!(
        "SKIPPED corpus test (skip {n} in this test binary): {what}. Set {require}=1 to fail \
         instead.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = r#"
[[workbook]]
id = "a-1"
title = "T"
author = "someone"
source_page = "https://example.com/views/A/Sheet"
download_url = "https://example.com/workbooks/A.twb"
default_view = "Sheet"
"#;

    /// Run only by [`a_skip_line_shows_past_the_harness_capture`], in a child process.
    #[test]
    #[ignore = "a helper run by a_skip_line_shows_past_the_harness_capture"]
    fn skip_in_a_passing_test() {
        skip("a skip for the capture test", REQUIRE_ENV);
        skip("a second one", REQUIRE_ENV);
    }

    #[test]
    fn a_skip_line_shows_past_the_harness_capture() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "corpus::tests::skip_in_a_passing_test",
                "--ignored",
                "--test-threads=1",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains(&skip_line(1, "a skip for the capture test", REQUIRE_ENV)),
            "{stderr}"
        );
        assert!(
            stderr.contains(&skip_line(2, "a second one", REQUIRE_ENV)),
            "{stderr}"
        );
    }

    #[test]
    fn repository_manifest_is_valid() {
        let manifest = manifest();
        assert!(!manifest.workbooks.is_empty());
        Lock::load(&lock_path()).unwrap();
    }

    fn pinned(id: &str, bytes: &[u8]) -> rfm_ir::pins::CapturePin {
        let mut sha = String::new();
        for byte in Sha256::digest(bytes) {
            write!(sha, "{byte:02x}").unwrap();
        }
        rfm_ir::pins::CapturePin {
            id: id.to_owned(),
            kind: PinKind::Capture,
            file: PinKind::Capture.file_name(id),
            sha256: sha,
            captured_at: "2026-01-15T12:00:00Z".to_owned(),
            browser: "Edge 1.0".to_owned(),
            reason: "a test".to_owned(),
        }
    }

    #[test]
    fn repository_capture_lock_is_canonical_and_pins_every_sample() {
        let lock = capture_lock();
        let manifest = manifest();
        for entry in &manifest.workbooks {
            for kind in PinKind::ALL {
                assert!(lock.get(&entry.id, kind).is_some(), "{} {kind:?}", entry.id);
            }
        }
        assert_eq!(
            lock.pins.len(),
            manifest.workbooks.len() * PinKind::ALL.len()
        );
        let text = std::fs::read_to_string(capture_lock_path()).unwrap();
        assert_eq!(
            text,
            lock.to_toml(),
            "the lock is not in the form `to_toml` writes"
        );
        assert_eq!(parse_capture_lock(&text).unwrap(), lock);
    }

    #[test]
    fn a_pinned_capture_is_returned() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.json"), b"{}").unwrap();
        let lock = CaptureLock {
            pins: vec![pinned("a", b"{}")],
        };
        let found = capture_in("a", &[dir.path().to_path_buf()], &lock, true, false);
        assert_eq!(found, Some(dir.path().join("a.json")));
    }

    #[test]
    #[should_panic(expected = "not the pinned")]
    fn a_capture_that_is_not_the_pinned_one_fails() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.json"), b"{\"other\": 1}").unwrap();
        let lock = CaptureLock {
            pins: vec![pinned("a", b"{}")],
        };
        let _ = capture_in("a", &[dir.path().to_path_buf()], &lock, false, false);
    }

    #[test]
    fn the_override_goes_on_with_a_capture_that_is_not_pinned() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.json"), b"{\"other\": 1}").unwrap();
        let lock = CaptureLock {
            pins: vec![pinned("a", b"{}")],
        };
        let found = capture_in("a", &[dir.path().to_path_buf()], &lock, false, true);
        assert_eq!(found, Some(dir.path().join("a.json")));
        let problem = check_pin(&lock, "a", PinKind::Capture, &dir.path().join("a.json"));
        assert!(problem.unwrap_err().contains(&lock.pins[0].sha256));
        assert!(
            check_pin(
                &CaptureLock::default(),
                "a",
                PinKind::Capture,
                &dir.path().join("a.json")
            )
            .unwrap_err()
            .contains("is not pinned")
        );
    }

    #[test]
    fn a_missing_capture_skips_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let lock = CaptureLock {
            pins: vec![pinned("a", b"{}")],
        };
        let before = skipped();
        assert_eq!(
            capture_in("a", &[dir.path().to_path_buf()], &lock, false, false),
            None
        );
        assert!(skipped() > before);
    }

    #[test]
    #[should_panic(expected = "the pinned one: SHA-256")]
    fn a_missing_capture_fails_when_captures_are_required() {
        let dir = tempfile::tempdir().unwrap();
        let lock = CaptureLock {
            pins: vec![pinned("a", b"{}")],
        };
        let _ = capture_in("a", &[dir.path().to_path_buf()], &lock, true, false);
    }

    #[test]
    fn manifest_rejects_duplicates_bad_ids_and_insecure_urls() {
        assert_eq!(Manifest::parse(ENTRY).unwrap().workbooks.len(), 1);
        assert!(Manifest::parse(&format!("{ENTRY}{ENTRY}")).is_err());
        assert!(Manifest::parse(&ENTRY.replace("a-1", "A_1")).is_err());
        assert!(
            Manifest::parse(&ENTRY.replace("https://example.com/w", "http://example.com/w"))
                .is_err()
        );
        assert!(Manifest::parse(&format!("{ENTRY}extra = 1\n")).is_err());
    }

    #[test]
    fn lock_round_trips_sorted_and_deterministic() {
        let hash_a = "a".repeat(64);
        let hash_b = "b".repeat(64);
        let pin = |sha256: &str, build: Option<&str>| LockDigest {
            sha256: sha256.to_owned(),
            build: build.map(str::to_owned),
        };
        let mut lock = Lock::default();
        lock.set("zeta", &pin(&hash_a, None));
        lock.set("alpha", &pin(&hash_a, Some("20263.26.1208.2317")));
        lock.set("zeta", &pin(&hash_b, None));
        let text = lock.to_toml();
        let parsed = Lock::parse(&text).unwrap();
        assert_eq!(parsed, lock);
        assert_eq!(parsed.content_sha256("zeta"), Some(hash_b.as_str()));
        let ids: Vec<_> = parsed.workbooks.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["alpha", "zeta"]);
        assert_eq!(parsed.to_toml(), text);
    }

    #[test]
    fn lock_rejects_malformed_hashes() {
        let entry = |hash: &str| format!("[[workbook]]\nid = \"a\"\ncontent_sha256 = \"{hash}\"\n");
        assert!(Lock::parse(&entry(&"a".repeat(64))).is_ok());
        assert!(Lock::parse(&entry(&"A".repeat(64))).is_err());
        assert!(Lock::parse(&entry("abc")).is_err());
        let with_build = |build: &str| format!("{}build = \"{build}\"\n", entry(&"a".repeat(64)));
        assert!(Lock::parse(&with_build("20263.26.1208.2317")).is_ok());
        assert!(Lock::parse(&with_build("20263-1")).is_err());
        assert!(Lock::parse(&with_build("")).is_err());
    }
}
