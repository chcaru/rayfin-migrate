//! `cargo xtask corpus list|fetch --source <id>`: the samples of a source other than Tableau
//! workbooks, listed in `corpus/<id>/manifest.toml`, fetched into `corpus/<id>/files/` and
//! pinned in `corpus/<id>/manifest.lock.toml` (`rfm_testkit::samples`).
//!
//! Without `--source`, and with `--source tableau`, the commands are the Tableau corpus's
//! (`corpus.rs`), which this does not touch. A source with no manifest, or with an empty one,
//! has no samples: listing it and fetching it succeed and say so. `fetch --other-sources`
//! fetches the samples of every source but the Tableau corpus's, which is what CI runs: a
//! source's first sample then needs no change to the workflow.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail, ensure};
use rfm_testkit::samples::{self, Kind, Lock, Sample, Store};

use crate::corpus::{download, relative, write_atomically};

/// The source whose corpus is `corpus/manifest.toml`, with commands of its own.
pub const TABLEAU: &str = "tableau";

/// The store of a declared source's samples.
fn store(source: &str) -> anyhow::Result<Store> {
    let declared: Vec<&str> = rfm_ir::source::sources()
        .iter()
        .map(|source| source.id.as_str())
        .collect();
    ensure!(
        declared.contains(&source),
        "no source `{source}`: the sources are {} (`rayfin-migrate sources`)",
        declared.join(", ")
    );
    Ok(Store::of(source)?)
}

/// Prints each sample of the source's manifest with its status: `ok` (present and matches the
/// lock), `missing`, `unlocked` (present, not in the lock), `changed` (present, differs from
/// the lock) or `invalid` (present, cannot be digested).
pub fn list(source: &str) -> anyhow::Result<()> {
    print!("{}", listing(&store(source)?)?);
    Ok(())
}

fn listing(store: &Store) -> anyhow::Result<String> {
    let manifest = store
        .manifest()
        .with_context(|| invalid(&store.manifest_path()))?;
    let lock = store.lock().with_context(|| invalid(&store.lock_path()))?;
    if manifest.samples.is_empty() {
        return Ok(format!(
            "no samples of `{}`: {} lists none\n",
            store.source(),
            relative(&store.manifest_path())
        ));
    }
    let width = manifest
        .samples
        .iter()
        .map(|sample| sample.id.len())
        .max()
        .unwrap_or(0)
        .max(2);
    let mut text = format!(
        "{:width$}  {:8}  {:6}  title (publisher)\n",
        "id", "status", "kind"
    );
    for sample in &manifest.samples {
        let status = if store.is_present(sample) {
            match samples::pin(sample.kind, &store.sample_path(sample)) {
                Err(_) => "invalid",
                Ok(pin) if lock.matches(&sample.id, &pin, sample.subfolder.as_deref()) => "ok",
                Ok(_) if lock.get(&sample.id).is_some() => "changed",
                Ok(_) => "unlocked",
            }
        } else {
            "missing"
        };
        text.push_str(&format!(
            "{:width$}  {status:8}  {:6}  {} ({})\n",
            sample.id,
            sample.kind.as_str(),
            sample.title,
            sample.publisher
        ));
    }
    Ok(text)
}

/// Downloads the selected samples of a source and reconciles them with its lock, as the
/// Tableau corpus's `fetch` does:
/// - present and matching the lock: skipped (unless `force`);
/// - not in the lock: digested, kept and locked;
/// - downloaded and different from the lock: an error that leaves the local sample and the
///   lock untouched, unless `force`, which accepts the new version.
pub fn fetch(source: &str, only: Option<&str>, force: bool) -> anyhow::Result<()> {
    let agent = crate::corpus::agent();
    fetch_with(&store(source)?, only, force, &mut |url| {
        download(&agent, url)
    })
}

/// Fetches the samples of every source other than the Tableau corpus's, one source after
/// another, as [`fetch`] does for one. A source with no manifest, or with an empty one, has
/// nothing to fetch: it says so, and that is no failure. Every source is tried, and the command
/// fails if the samples of any failed.
pub fn fetch_others(force: bool) -> anyhow::Result<()> {
    let agent = crate::corpus::agent();
    let mut stores = Vec::new();
    for source in rfm_ir::source::sources() {
        if source.id != TABLEAU {
            stores.push(store(&source.id)?);
        }
    }
    fetch_each(&stores, force, &mut |url| download(&agent, url))
}

fn fetch_each(stores: &[Store], force: bool, download: &mut Download<'_>) -> anyhow::Result<()> {
    let mut failed = Vec::new();
    for store in stores {
        if let Err(error) = fetch_with(store, None, force, download) {
            eprintln!("error: the samples of `{}`: {error:#}", store.source());
            failed.push(store.source());
        }
    }
    ensure!(
        failed.is_empty(),
        "the samples of {} source(s) failed: {}",
        failed.len(),
        failed.join(", ")
    );
    Ok(())
}

/// What a fetch says of a source whose manifest is absent or lists no sample.
fn nothing_to_fetch(store: &Store) -> String {
    format!(
        "nothing to fetch: {} lists no sample of `{}`",
        relative(&store.manifest_path()),
        store.source()
    )
}

type Download<'a> = dyn FnMut(&str) -> anyhow::Result<Vec<u8>> + 'a;

fn fetch_with(
    store: &Store,
    only: Option<&str>,
    force: bool,
    download: &mut Download<'_>,
) -> anyhow::Result<()> {
    let manifest = store
        .manifest()
        .with_context(|| invalid(&store.manifest_path()))?;
    let mut lock = store.lock().with_context(|| invalid(&store.lock_path()))?;
    let selected: Vec<&Sample> = match only {
        Some(id) => vec![manifest.get(id).with_context(|| {
            format!("no sample `{id}` in {}", relative(&store.manifest_path()))
        })?],
        None => manifest.samples.iter().collect(),
    };
    if selected.is_empty() {
        eprintln!("{}", nothing_to_fetch(store));
        return Ok(());
    }

    let dir = store.files_dir();
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let original_lock = lock.clone();
    let mut failed = Vec::new();
    for sample in selected {
        if let Err(error) = fetch_one(store, sample, &mut lock, force, download) {
            eprintln!("error: {}: {error:#}", sample.id);
            failed.push(sample.id.as_str());
        }
    }
    if lock != original_lock {
        write_atomically(&store.lock_path(), lock.to_toml(store.source()).as_bytes())?;
        eprintln!("updated {}", relative(&store.lock_path()));
    }
    ensure!(
        failed.is_empty(),
        "{} sample(s) failed: {}",
        failed.len(),
        failed.join(", ")
    );
    Ok(())
}

fn fetch_one(
    store: &Store,
    sample: &Sample,
    lock: &mut Lock,
    force: bool,
    download: &mut Download<'_>,
) -> anyhow::Result<()> {
    let id = sample.id.as_str();
    let kind = sample.kind.as_str();
    let path = store.sample_path(sample);
    let subfolder = sample.subfolder.as_deref();
    if !force
        && lock
            .get(id)
            .is_some_and(|entry| entry.subfolder.as_deref() != subfolder)
    {
        bail!(
            "the archive subfolder differs from the lock; review it, then accept the change \
             with `cargo xtask corpus fetch --source {} --id {id} --force`",
            store.source()
        );
    }

    if store.is_present(sample) && !force && (subfolder.is_none() || lock.get(id).is_some()) {
        match samples::pin(sample.kind, &path) {
            Ok(pin) if lock.matches(id, &pin, subfolder) => {
                eprintln!("{id}: up to date");
                return Ok(());
            }
            Ok(pin) if lock.get(id).is_none() => {
                lock.set(id, &pin, subfolder);
                eprintln!("{id}: present; locked {kind} sha256 {}", pin.sha256);
                return Ok(());
            }
            Ok(_) => eprintln!("{id}: local sample differs from the lock; downloading"),
            Err(error) => eprintln!("{id}: local sample is invalid ({error}); downloading"),
        }
    }

    eprintln!("{id}: downloading {}", sample.download_url);
    let bytes = download(&sample.download_url)?;
    // What will be stored is put beside its place first and digested there, so that a download
    // that is refused never replaces the sample it was to replace.
    let staged = staged_path(&path);
    remove(&staged)?;
    let staging = match sample.kind {
        Kind::Folder => samples::unpack_folder_with_subfolder(&bytes, &staged, subfolder)
            .map_err(anyhow::Error::from),
        Kind::File | Kind::Accdt => {
            fs::write(&staged, &bytes).with_context(|| format!("cannot write {}", staged.display()))
        }
    };
    let pin = staging.and_then(|()| Ok(samples::pin(sample.kind, &staged)?));
    let pin = match pin {
        Ok(pin) => pin,
        Err(error) => {
            remove(&staged)?;
            return Err(error.context("the download is not a valid sample"));
        }
    };

    let size = bytes.len();
    let sha256 = &pin.sha256;
    match lock
        .get(id)
        .map(|entry| (entry.kind.as_str(), entry.sha256.clone()))
    {
        Some(_) if lock.matches(id, &pin, subfolder) => {
            replace(&staged, &path)?;
            eprintln!("{id}: fetched {size} bytes; matches the lock");
        }
        None => {
            replace(&staged, &path)?;
            lock.set(id, &pin, subfolder);
            eprintln!("{id}: fetched {size} bytes; locked {kind} sha256 {sha256}");
        }
        Some((was_kind, was)) if force => {
            replace(&staged, &path)?;
            lock.set(id, &pin, subfolder);
            eprintln!(
                "warning: {id}: the published sample changed; lock updated from {was_kind} \
                 sha256 {was} to {kind} sha256 {sha256} (--force)"
            );
        }
        Some((was_kind, was)) => {
            remove(&staged)?;
            bail!(
                "the published sample changed: the lock has {was_kind} sha256 {was} but the \
                 download has {kind} sha256 {sha256}. Tests on it may now behave differently. \
                 Review the new version, then accept it with `cargo xtask corpus fetch --source \
                 {} --id {id} --force`",
                store.source()
            )
        }
    }
    Ok(())
}

/// Where a sample is put while it is digested: beside its place, with `.part` added.
fn staged_path(path: &Path) -> PathBuf {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".part");
    PathBuf::from(staged)
}

/// Removes a staged or stored sample, a file or a folder; nothing when there is none. A link is
/// removed as a link: `remove_dir_all` does not follow one.
fn remove(path: &Path) -> anyhow::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    removed.with_context(|| format!("cannot remove {}", path.display()))
}

/// Moves a staged sample into its place, replacing the one there.
fn replace(staged: &Path, path: &Path) -> anyhow::Result<()> {
    remove(path)?;
    fs::rename(staged, path).with_context(|| format!("cannot replace {}", path.display()))
}

fn invalid(path: &Path) -> String {
    format!("invalid {}", relative(path))
}

#[cfg(test)]
mod tests {
    use rfm_testkit::TwbxBuilder;

    use super::*;

    const ENTRY: &str = r#"
[[sample]]
id = "orders"
title = "Orders"
publisher = "someone"
source_page = "https://example.com/samples"
download_url = "https://example.com/samples/orders.bin"
licence = "The page states none; fetched by address and never committed."
extension = "bin"
"#;

    /// A store in a temporary directory with the given manifest text; `None` writes no file.
    fn a_store(manifest: Option<&str>) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at("ledger", dir.path()).unwrap();
        if let Some(text) = manifest {
            fs::write(store.manifest_path(), text).unwrap();
        }
        (dir, store)
    }

    fn fetch_bytes(store: &Store, force: bool, bytes: &[u8]) -> (anyhow::Result<()>, usize) {
        let mut calls = 0;
        let result = fetch_with(store, None, force, &mut |_url| {
            calls += 1;
            Ok(bytes.to_vec())
        });
        (result, calls)
    }

    fn lock_text(store: &Store) -> Option<String> {
        fs::read_to_string(store.lock_path()).ok()
    }

    #[test]
    fn a_source_with_no_manifest_or_an_empty_one_has_nothing_to_list_or_fetch() {
        for manifest in [None, Some(""), Some("# no samples yet\n")] {
            let (_dir, store) = a_store(manifest);
            assert_eq!(
                listing(&store).unwrap(),
                format!(
                    "no samples of `ledger`: {} lists none\n",
                    relative(&store.manifest_path())
                )
            );
            let (result, calls) = fetch_bytes(&store, false, b"never asked for");
            result.unwrap();
            assert_eq!(calls, 0);
            // Nothing is created for a source with nothing to fetch.
            assert_eq!(lock_text(&store), None);
            assert!(!store.files_dir().exists());
        }
    }

    #[test]
    fn a_file_is_fetched_locked_and_then_left_alone() {
        let (_dir, store) = a_store(Some(ENTRY));
        assert!(
            listing(&store)
                .unwrap()
                .contains("orders  missing   file    Orders (someone)")
        );

        let (result, calls) = fetch_bytes(&store, false, b"first");
        result.unwrap();
        assert_eq!(calls, 1);
        let stored = store.files_dir().join("orders.bin");
        assert_eq!(fs::read(&stored).unwrap(), b"first");
        let locked = lock_text(&store).unwrap();
        // The lock digest of a file is the SHA-256 of its bytes.
        let sha256 = "a7937b64b8caa58f03721bb6bacf5c78cb235febe0e70b1b84cd99541461a08e";
        assert!(locked.ends_with(&format!(
            "\n[[sample]]\nid = \"orders\"\nkind = \"file\"\nsha256 = \"{sha256}\"\nbytes = 5\n"
        )));
        assert!(locked.contains("cargo xtask corpus fetch --source ledger --id <id> --force"));
        assert!(listing(&store).unwrap().contains("orders  ok   "));

        // Present and matching: nothing is downloaded and nothing is written.
        let (result, calls) = fetch_bytes(&store, false, b"not asked for");
        result.unwrap();
        assert_eq!(calls, 0);
        assert_eq!(lock_text(&store).unwrap(), locked);
        assert!(!store.files_dir().join("orders.bin.part").exists());
    }

    #[test]
    fn a_changed_download_is_refused_until_it_is_forced() {
        let (_dir, store) = a_store(Some(ENTRY));
        fetch_bytes(&store, false, b"first").0.unwrap();
        let locked = lock_text(&store).unwrap();
        let stored = store.files_dir().join("orders.bin");

        // The local file is lost, and the publisher has changed the sample meanwhile.
        fs::remove_file(&stored).unwrap();
        let (result, calls) = fetch_bytes(&store, false, b"second");
        let error = format!("{:#}", result.unwrap_err());
        assert_eq!(calls, 1);
        assert_eq!(error, "1 sample(s) failed: orders");
        assert_eq!(lock_text(&store).unwrap(), locked);
        assert!(!stored.exists(), "a refused download is not stored");
        assert!(!store.files_dir().join("orders.bin.part").exists());

        // A local file that differs from the lock is downloaded again, and kept when refused.
        fs::write(&stored, b"edited by hand").unwrap();
        assert!(listing(&store).unwrap().contains("orders  changed "));
        let (result, _) = fetch_bytes(&store, false, b"second");
        assert!(result.is_err());
        assert_eq!(fs::read(&stored).unwrap(), b"edited by hand");
        assert_eq!(lock_text(&store).unwrap(), locked);

        let (result, calls) = fetch_bytes(&store, true, b"second");
        result.unwrap();
        assert_eq!(calls, 1);
        assert_eq!(fs::read(&stored).unwrap(), b"second");
        assert_ne!(lock_text(&store).unwrap(), locked);
        assert!(listing(&store).unwrap().contains("orders  ok   "));
    }

    #[test]
    fn a_local_sample_that_differs_from_the_lock_is_downloaded_again() {
        let (_dir, store) = a_store(Some(ENTRY));
        fetch_bytes(&store, false, b"first").0.unwrap();
        let locked = lock_text(&store).unwrap();
        let stored = store.files_dir().join("orders.bin");

        // Edited by hand, and the publisher still has what the lock pins: it is replaced by
        // one download, and the lock is not written again.
        fs::write(&stored, b"edited by hand").unwrap();
        assert!(listing(&store).unwrap().contains("orders  changed "));
        let (result, calls) = fetch_bytes(&store, false, b"first");
        result.unwrap();
        assert_eq!(calls, 1);
        assert_eq!(fs::read(&stored).unwrap(), b"first");
        assert_eq!(lock_text(&store).unwrap(), locked);
        assert!(listing(&store).unwrap().contains("orders  ok   "));
        assert!(!store.files_dir().join("orders.bin.part").exists());
    }

    #[test]
    fn a_local_sample_that_cannot_be_digested_is_invalid_and_downloaded_again() {
        let manifest = ENTRY.replace("extension = \"bin\"", "kind = \"accdt\"");
        let package = |row: &str| {
            TwbxBuilder::new()
                .file(
                    "template/database/objects/sampleData/tableOrders.xml",
                    format!("<root><dataroot><t>{row}</t></dataroot></root>"),
                )
                .build()
        };

        // Present, not a package, and never locked: it is not locked as it is. One download
        // replaces it and is locked.
        let (_dir, store) = a_store(Some(&manifest));
        let stored = store.files_dir().join("orders.accdt");
        fs::create_dir_all(store.files_dir()).unwrap();
        fs::write(&stored, b"not a package").unwrap();
        assert!(
            listing(&store)
                .unwrap()
                .contains("orders  invalid   accdt   Orders (someone)")
        );
        let (result, calls) = fetch_bytes(&store, false, &package("a"));
        result.unwrap();
        assert_eq!(calls, 1);
        assert_eq!(fs::read(&stored).unwrap(), package("a"));
        let locked = lock_text(&store).unwrap();
        assert!(locked.contains("kind = \"accdt\"\n"));
        assert!(listing(&store).unwrap().contains("orders  ok   "));

        // Locked, then damaged: invalid again, and one download that matches the lock puts
        // it back without writing the lock.
        fs::write(&stored, b"damaged").unwrap();
        assert!(listing(&store).unwrap().contains("orders  invalid "));
        let (result, calls) = fetch_bytes(&store, false, &package("a"));
        result.unwrap();
        assert_eq!(calls, 1);
        assert_eq!(fs::read(&stored).unwrap(), package("a"));
        assert_eq!(lock_text(&store).unwrap(), locked);

        // Damaged, and the publisher's package has changed: the download is refused, and
        // the damaged file and the lock stay as they are.
        fs::write(&stored, b"damaged").unwrap();
        let (result, calls) = fetch_bytes(&store, false, &package("b"));
        assert_eq!(calls, 1);
        assert_eq!(
            format!("{:#}", result.unwrap_err()),
            "1 sample(s) failed: orders"
        );
        assert_eq!(fs::read(&stored).unwrap(), b"damaged");
        assert_eq!(lock_text(&store).unwrap(), locked);
        assert!(listing(&store).unwrap().contains("orders  invalid "));
        assert!(!store.files_dir().join("orders.accdt.part").exists());

        // A download that is no package either is refused the same way.
        let (result, calls) = fetch_bytes(&store, false, b"not a package either");
        assert_eq!(calls, 1);
        assert!(result.is_err());
        assert_eq!(fs::read(&stored).unwrap(), b"damaged");
        assert_eq!(lock_text(&store).unwrap(), locked);
    }

    #[test]
    fn a_present_file_that_is_not_locked_is_locked_without_a_download() {
        let (_dir, store) = a_store(Some(ENTRY));
        fs::create_dir_all(store.files_dir()).unwrap();
        fs::write(store.files_dir().join("orders.bin"), b"first").unwrap();
        assert!(listing(&store).unwrap().contains("orders  unlocked"));
        let (result, calls) = fetch_bytes(&store, false, b"not asked for");
        result.unwrap();
        assert_eq!(calls, 0);
        assert!(listing(&store).unwrap().contains("orders  ok   "));
    }

    #[test]
    fn a_folder_is_unpacked_and_pinned_by_its_files() {
        let manifest = ENTRY.replace("extension = \"bin\"", "kind = \"folder\"");
        let (_dir, store) = a_store(Some(&manifest));
        let archive = |text: &str| {
            TwbxBuilder::new()
                .directory("Sales.Report/")
                .file("Sales.Report/definition.pbir", "{}")
                .file("Sales.Report/pages/one.json", text)
                .build()
        };
        fetch_bytes(&store, false, &archive("one")).0.unwrap();
        let folder = store.files_dir().join("orders");
        assert_eq!(
            fs::read(folder.join("Sales.Report/pages/one.json")).unwrap(),
            b"one"
        );
        let locked = lock_text(&store).unwrap();
        assert!(locked.contains("kind = \"folder\"\n"));
        assert!(locked.ends_with("bytes = 5\n"), "{locked}");
        assert!(
            listing(&store)
                .unwrap()
                .contains("orders  ok        folder")
        );

        // The same files in an archive made again match; a changed file does not.
        fs::remove_dir_all(&folder).unwrap();
        fetch_bytes(&store, false, &archive("one")).0.unwrap();
        assert_eq!(lock_text(&store).unwrap(), locked);
        fs::remove_dir_all(&folder).unwrap();
        assert!(fetch_bytes(&store, false, &archive("two")).0.is_err());
        assert!(!folder.exists());
        assert!(!store.files_dir().join("orders.part").exists());

        // An archive that would write outside its folder is refused, and nothing is left.
        let escaping = TwbxBuilder::new().file("../outside.txt", "x").build();
        assert!(fetch_bytes(&store, true, &escaping).0.is_err());
        assert!(!store.files_dir().join("outside.txt").exists());
        assert!(!store.files_dir().join("orders.part").exists());
    }

    #[test]
    fn a_subfolder_pins_only_the_files_it_keeps() {
        let manifest = ENTRY.replace(
            "extension = \"bin\"",
            "kind = \"folder\"\nsubfolder = \"release/samples\"",
        );
        let (_dir, store) = a_store(Some(&manifest));
        let archive = |outside: &str| {
            TwbxBuilder::new()
                .directory("release/samples/")
                .file("release\\samples\\nested\\report.json", "{}")
                .file("release/samples-extra/report.json", outside)
                .file("release/invalid:name.txt", outside)
                .build()
        };

        let folder = store.files_dir().join("orders");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("unlocked.txt"), "not from the archive").unwrap();
        fetch_bytes(&store, false, &archive("old")).0.unwrap();
        assert_eq!(fs::read(folder.join("nested/report.json")).unwrap(), b"{}");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        let locked = lock_text(&store).unwrap();
        assert!(locked.ends_with("bytes = 2\nsubfolder = \"release/samples\"\n"));

        fs::remove_dir_all(&folder).unwrap();
        fetch_bytes(&store, false, &archive("new and longer"))
            .0
            .unwrap();
        assert_eq!(lock_text(&store).unwrap(), locked);
    }

    #[test]
    fn changing_the_archive_selection_cannot_reuse_a_cached_digest() {
        let manifest = |subfolder| {
            ENTRY.replace(
                "extension = \"bin\"",
                &format!("kind = \"folder\"\nsubfolder = \"{subfolder}\""),
            )
        };
        let (_dir, store) = a_store(Some(&manifest("first")));
        let archive = TwbxBuilder::new()
            .file("first/example.json", "{}")
            .file("second/example.json", "{}")
            .build();
        fetch_bytes(&store, false, &archive).0.unwrap();
        let before = store.lock().unwrap();

        fs::write(store.manifest_path(), manifest("second")).unwrap();
        assert!(listing(&store).unwrap().contains("orders  changed "));
        let (refused, calls) = fetch_bytes(&store, false, &archive);
        assert!(refused.is_err());
        assert_eq!(calls, 0);
        assert_eq!(store.lock().unwrap(), before);
        let (accepted, calls) = fetch_bytes(&store, true, &archive);
        accepted.unwrap();
        assert_eq!(calls, 1);
        let after = store.lock().unwrap();
        assert_eq!(
            after.get("orders").unwrap().subfolder.as_deref(),
            Some("second")
        );
        assert_eq!(
            before.get("orders").unwrap().sha256,
            after.get("orders").unwrap().sha256
        );
        assert!(listing(&store).unwrap().contains("orders  ok "));
        assert_eq!(fetch_bytes(&store, false, &[]).1, 0);
    }

    #[test]
    fn a_template_package_saved_again_matches_its_lock() {
        let manifest = ENTRY.replace("extension = \"bin\"", "kind = \"accdt\"");
        let (_dir, store) = a_store(Some(&manifest));
        let package = |saved: &str, row: &str| {
            let rows =
                format!("<root><dataroot generated=\"{saved}\"><t>{row}</t></dataroot></root>");
            TwbxBuilder::new()
                .file("template/database/objects/sampleData/tableOrders.xml", rows)
                .file("template/database/objects/tableOrders.xsd", "<xsd:schema/>")
                .build()
        };
        fetch_bytes(&store, false, &package("2026-01-02T03:04:05", "a"))
            .0
            .unwrap();
        let stored = store.files_dir().join("orders.accdt");
        assert!(stored.is_file());
        let locked = lock_text(&store).unwrap();
        assert!(locked.contains("kind = \"accdt\"\n"));

        fs::remove_file(&stored).unwrap();
        fetch_bytes(&store, false, &package("2027-11-12T13:14:15", "a"))
            .0
            .unwrap();
        // Only the size recorded for information may differ: it is the same digest.
        let digest = |text: &str| {
            text.lines()
                .find(|l| l.starts_with("sha256"))
                .map(str::to_owned)
        };
        assert_eq!(digest(&lock_text(&store).unwrap()), digest(&locked));

        fs::remove_file(&stored).unwrap();
        assert!(
            fetch_bytes(&store, false, &package("2026-01-02T03:04:05", "b"))
                .0
                .is_err()
        );
        // Not an archive at all.
        assert!(fetch_bytes(&store, true, b"not a package").0.is_err());
        assert!(!stored.exists());
    }

    #[test]
    fn one_sample_is_selected_by_id_and_an_unknown_id_is_an_error() {
        let two = format!("{ENTRY}{}", ENTRY.replace("orders", "stock"));
        let (_dir, store) = a_store(Some(&two));
        let mut urls = Vec::new();
        fetch_with(&store, Some("stock"), false, &mut |url| {
            urls.push(url.to_owned());
            Ok(b"x".to_vec())
        })
        .unwrap();
        assert_eq!(urls, ["https://example.com/samples/stock.bin"]);
        assert!(store.files_dir().join("stock.bin").is_file());
        assert!(!store.files_dir().join("orders.bin").exists());

        let error = fetch_with(&store, Some("absent"), false, &mut |_| Ok(Vec::new()));
        assert!(format!("{:#}", error.unwrap_err()).starts_with("no sample `absent` in "));
    }

    #[test]
    fn a_failed_download_fails_the_command_and_locks_nothing() {
        let (_dir, store) = a_store(Some(ENTRY));
        let result = fetch_with(&store, None, false, &mut |url| bail!("GET {url} failed"));
        assert_eq!(
            format!("{:#}", result.unwrap_err()),
            "1 sample(s) failed: orders"
        );
        assert_eq!(lock_text(&store), None);
    }

    /// A store of a made-up source in a directory of its own under `dir`, with the given
    /// manifest text; `None` writes no file.
    fn a_store_of(dir: &Path, source: &str, manifest: Option<&str>) -> Store {
        let store = Store::at(source, &dir.join(source)).unwrap();
        if let Some(text) = manifest {
            fs::create_dir_all(dir.join(source)).unwrap();
            fs::write(store.manifest_path(), text).unwrap();
        }
        store
    }

    #[test]
    fn every_source_is_fetched_and_one_with_no_sample_says_so_and_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let entry = |id: &str| ENTRY.replace("orders", id);
        let stores = [
            a_store_of(dir.path(), "ledger", None),
            a_store_of(dir.path(), "journal", Some("# no samples yet\n")),
            a_store_of(dir.path(), "sheets", Some(&entry("books"))),
            a_store_of(dir.path(), "panels", Some(&entry("pages"))),
        ];
        let mut urls = Vec::new();
        fetch_each(&stores, false, &mut |url| {
            urls.push(url.to_owned());
            Ok(b"a sample".to_vec())
        })
        .unwrap();
        // Only the sources that list a sample are asked for one, in the order of the list.
        assert_eq!(
            urls,
            [
                "https://example.com/samples/books.bin",
                "https://example.com/samples/pages.bin"
            ]
        );
        assert!(stores[2].files_dir().join("books.bin").is_file());
        assert!(stores[3].files_dir().join("pages.bin").is_file());
        // The two with no sample say so, and nothing is made for them: no lock, no folder, and
        // for the one with no manifest not even its directory.
        for store in &stores[..2] {
            let said = nothing_to_fetch(store);
            let source = store.source();
            assert!(said.starts_with("nothing to fetch: "), "{said}");
            assert!(
                said.ends_with(&format!("/manifest.toml lists no sample of `{source}`")),
                "{said}"
            );
            assert_eq!(lock_text(store), None, "{source}");
            assert!(!store.files_dir().exists(), "{source}");
        }
        assert!(!dir.path().join("ledger").exists());
        // No store at all is nothing to fetch too.
        fetch_each(&[], false, &mut |_| bail!("never asked")).unwrap();
    }

    #[test]
    fn a_source_whose_samples_fail_does_not_stop_the_others_and_fails_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let entry = |id: &str| ENTRY.replace("orders", id);
        let stores = [
            a_store_of(dir.path(), "sheets", Some(&entry("books"))),
            a_store_of(dir.path(), "ledger", None),
            a_store_of(dir.path(), "panels", Some(&entry("pages"))),
        ];
        let result = fetch_each(&stores, false, &mut |url| {
            if url.ends_with("books.bin") {
                bail!("GET {url} failed")
            }
            Ok(b"a sample".to_vec())
        });
        assert_eq!(
            format!("{:#}", result.unwrap_err()),
            "the samples of 1 source(s) failed: sheets"
        );
        assert!(!stores[0].files_dir().join("books.bin").exists());
        assert!(stores[2].files_dir().join("pages.bin").is_file());
        assert!(lock_text(&stores[2]).is_some());
    }

    #[test]
    fn only_a_declared_source_has_a_store() {
        for source in rfm_ir::source::sources() {
            assert!(store(&source.id).is_ok(), "{}", source.id);
        }
        // A name that is no source's, whatever the list holds: longer than any declared id.
        let longest = rfm_ir::source::sources()
            .iter()
            .map(|source| source.id.len());
        let undeclared = "x".repeat(longest.max().unwrap_or(0) + 1);
        let error = format!("{:#}", store(&undeclared).unwrap_err());
        assert!(
            error.starts_with(&format!(
                "no source `{undeclared}`: the sources are tableau"
            )),
            "{error}"
        );
        assert!(store("").is_err());
        assert!(store("../tableau").is_err());
    }
}
