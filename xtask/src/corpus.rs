//! `cargo xtask corpus ...`: fetch the public sample workbooks and pin their content digests.
//!
//! The lock pins `rfm_testkit::corpus::lock_digest`, not the SHA-256 of the downloaded file:
//! the download service stamps the download time into the archive it serves, and the server
//! writes its own build number into the workbook as a comment, so the file bytes differ on every
//! download and after every upgrade of the server while the content does not.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};
use rfm_testkit::corpus::{self, Entry, Lock, LockDigest, Manifest};

const USER_AGENT: &str = concat!(
    "rayfin-migrate-xtask/",
    env!("CARGO_PKG_VERSION"),
    " (corpus fetch; +https://github.com/chcaru/rayfin-migrate)"
);
const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";

/// Prints each manifest workbook with its status: `ok` (present and matches the lock),
/// `missing`, `unlocked` (present, not in the lock), `changed` (present, differs from the lock)
/// or `invalid` (present, not a valid packaged workbook).
pub fn list() -> anyhow::Result<()> {
    let manifest = load_manifest()?;
    let lock = load_lock()?;
    let width = manifest
        .workbooks
        .iter()
        .map(|entry| entry.id.len())
        .max()
        .unwrap_or(0)
        .max(2);
    println!("{:width$}  {:8}  title (author)", "id", "status");
    for entry in &manifest.workbooks {
        let path = corpus::workbook_path(&entry.id);
        let status = if path.is_file() {
            match checked_digest(&read(&path)?, &entry.id) {
                Err(_) => "invalid",
                Ok(digest) => match lock.content_sha256(&entry.id) {
                    Some(locked) if locked == digest.sha256 => "ok",
                    Some(_) => "changed",
                    None => "unlocked",
                },
            }
        } else {
            "missing"
        };
        println!(
            "{:width$}  {status:8}  {} ({})",
            entry.id, entry.title, entry.author
        );
    }
    Ok(())
}

/// Downloads the selected workbooks and reconciles them with the lock:
/// - present and matching the lock: skipped (unless `force`);
/// - not in the lock: verified, kept and locked;
/// - downloaded and different from the lock: an error that leaves the local file and the lock
///   untouched, unless `force`, which accepts the new version.
pub fn fetch(only: Option<&str>, force: bool) -> anyhow::Result<()> {
    let manifest = load_manifest()?;
    let mut lock = load_lock()?;
    let entries: Vec<&Entry> = match only {
        Some(id) => vec![
            manifest
                .get(id)
                .with_context(|| format!("no workbook `{id}` in the corpus manifest"))?,
        ],
        None => manifest.workbooks.iter().collect(),
    };

    let dir = corpus::workbooks_dir();
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let agent = agent();

    let original_lock = lock.clone();
    let mut failed = Vec::new();
    for entry in entries {
        if let Err(error) = fetch_one(&agent, entry, &mut lock, force) {
            eprintln!("error: {}: {error:#}", entry.id);
            failed.push(entry.id.as_str());
        }
    }

    if lock != original_lock {
        write_atomically(&corpus::lock_path(), lock.to_toml().as_bytes())?;
        eprintln!("updated {}", relative(&corpus::lock_path()));
    }
    ensure!(
        failed.is_empty(),
        "{} workbook(s) failed: {}",
        failed.len(),
        failed.join(", ")
    );
    Ok(())
}

fn fetch_one(
    agent: &ureq::Agent,
    entry: &Entry,
    lock: &mut Lock,
    force: bool,
) -> anyhow::Result<()> {
    let id = entry.id.as_str();
    let path = corpus::workbook_path(id);
    let locked = lock.content_sha256(id).map(str::to_owned);

    if path.is_file() && !force {
        match (checked_digest(&read(&path)?, id), &locked) {
            (Ok(digest), Some(expected)) if digest.sha256 == *expected => {
                eprintln!("{id}: up to date");
                return Ok(());
            }
            (Ok(digest), None) => {
                lock.set(id, &digest);
                eprintln!("{id}: present; locked digest {}", digest.sha256);
                return Ok(());
            }
            (Ok(_), Some(_)) => eprintln!("{id}: local file differs from the lock; downloading"),
            (Err(error), _) => eprintln!("{id}: local file is invalid ({error:#}); downloading"),
        }
    }

    eprintln!("{id}: downloading {}", entry.download_url);
    let bytes = download(agent, &entry.download_url)?;
    let digest = checked_digest(&bytes, id).context("the download is not a valid workbook")?;

    match locked {
        Some(expected) if expected == digest.sha256 => {
            write_atomically(&path, &bytes)?;
            eprintln!("{id}: fetched {} bytes; matches the lock", bytes.len());
        }
        None => {
            write_atomically(&path, &bytes)?;
            lock.set(id, &digest);
            eprintln!(
                "{id}: fetched {} bytes; locked digest {}",
                bytes.len(),
                digest.sha256
            );
        }
        Some(expected) if force => {
            write_atomically(&path, &bytes)?;
            lock.set(id, &digest);
            eprintln!(
                "warning: {id}: the upstream workbook changed; lock updated from {expected} to \
                 {} (--force)",
                digest.sha256
            );
        }
        Some(expected) => bail!(
            "the upstream workbook changed: the lock has digest {expected} but the download \
             has {}. Corpus tests may now behave differently. Review the new version, then \
             accept it with `cargo xtask corpus fetch --id {id} --force`",
            digest.sha256
        ),
    }
    Ok(())
}

/// The agent every corpus download is made with.
pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into()
}

pub(crate) fn download(agent: &ureq::Agent, url: &str) -> anyhow::Result<Vec<u8>> {
    let mut response = agent
        .get(url)
        .call()
        .with_context(|| format!("GET {url} failed"))?;
    response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD_BYTES)
        .read_to_vec()
        .with_context(|| format!("cannot read the response body of {url}"))
}

/// Checks that `bytes` is a zip archive holding exactly one readable `.twb` and returns its
/// lock digest.
fn checked_digest(bytes: &[u8], id: &str) -> anyhow::Result<LockDigest> {
    ensure!(
        bytes.starts_with(ZIP_MAGIC),
        "expected a zip archive, got {} bytes starting with {:?}",
        bytes.len(),
        String::from_utf8_lossy(bytes.get(..16).unwrap_or(bytes))
    );
    let name = format!("{id}.twbx");
    let limits = rfm_tableau::Limits::default();
    rfm_tableau::read(Cursor::new(bytes), &name, &limits)?;
    Ok(corpus::lock_digest(bytes)?)
}

fn load_manifest() -> anyhow::Result<Manifest> {
    let path = corpus::manifest_path();
    Manifest::load(&path).with_context(|| format!("invalid {}", relative(&path)))
}

fn load_lock() -> anyhow::Result<Lock> {
    let path = corpus::lock_path();
    Lock::load(&path).with_context(|| format!("invalid {}", relative(&path)))
}

fn read(path: &Path) -> anyhow::Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("cannot read {}", path.display()))
}

/// Writes through a temporary sibling and a rename, so an interrupted run never leaves a
/// truncated file that a later run would take for a complete one.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    fs::write(&partial, bytes).with_context(|| format!("cannot write {}", path.display()))?;
    fs::rename(&partial, path).with_context(|| format!("cannot replace {}", path.display()))
}

pub(crate) fn relative(path: &Path) -> String {
    path.strip_prefix(rfm_testkit::workspace_root())
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}
