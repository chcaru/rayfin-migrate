//! `cargo xtask census run --from <folder>`: the list built from a folder of workbooks, read
//! where they are, with no network.
//!
//! Every file ending in `.twb` or `.twbx` (in any case) in the folder and its subfolders is an
//! entry, in the order of its path. Its id is its file name made safe (lower-case ASCII letters
//! and digits, every other run of characters one `-`, a name Windows reserves for a device
//! suffixed) and unique (`-2`, `-3`, … in that order). The list records the file and content
//! digests without source metadata.

use std::collections::BTreeSet;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context as _, bail};
use sha2::{Digest as _, Sha256};

use super::{Entry, EntryStatus, List};

/// The list of the workbooks in `folder`.
pub(super) fn list(folder: &Path) -> anyhow::Result<List> {
    if !folder.is_dir() {
        bail!("--from {}: not a folder", folder.display());
    }
    let folder = std::path::absolute(folder)
        .with_context(|| format!("cannot resolve {}", folder.display()))?;
    let mut files = Vec::new();
    walk(&folder, "", &mut files)?;
    files.sort();
    if files.is_empty() {
        bail!(
            "--from {}: no workbook (a file ending in .twb or .twbx, in the folder or its \
             subfolders)",
            folder.display()
        );
    }
    let mut ids = BTreeSet::new();
    let mut entries = Vec::with_capacity(files.len());
    for file in files {
        let path = folder.join(&file);
        let bytes =
            std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let stem = Path::new(&file)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut entry = Entry {
            id: unique_id(&stem, &mut ids),
            repo: String::new(),
            author: String::new(),
            source: "folder".to_owned(),
            first_published: String::new(),
            last_published: String::new(),
            size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            status: EntryStatus::Fetched,
            file: None,
            file_sha256: None,
            content_sha256: None,
            note: None,
        };
        let name = Path::new(&file)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        record_digests(&mut entry, &bytes, &name);
        entry.file = Some(file);
        entries.push(entry);
    }
    Ok(List {
        method: format!(
            "built by `census run --from` from a local folder of {} workbook files (.twb and \
             .twbx, subfolders included), read in place, with no network; ids from file names",
            entries.len()
        ),
        folder: Some(folder),
        entries,
    })
}

/// Records a workbook file's digests in its entry: the file's SHA-256, and its content digest,
/// or why it could not be read.
pub(super) fn record_digests(entry: &mut Entry, bytes: &[u8], name: &str) {
    entry.file_sha256 = Some(hex(&Sha256::digest(bytes)));
    let limits = rfm_tableau::Limits::default();
    // A reader that panics on a workbook it has not seen is a finding of the census run, not a
    // reason to stop.
    let digest =
        std::panic::catch_unwind(|| rfm_tableau::content_sha256(Cursor::new(bytes), name, &limits));
    match digest {
        Ok(Ok(digest)) => entry.content_sha256 = Some(digest),
        Ok(Err(error)) => entry.note = Some(format!("not read: {error}")),
        Err(_) => entry.note = Some("not read: the reader panicked".to_owned()),
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Adds the workbook files under `dir` (whose path relative to the folder is `prefix`) to
/// `files`, as `/`-separated relative paths.
fn walk(dir: &Path, prefix: &str, files: &mut Vec<String>) -> anyhow::Result<()> {
    let read = std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))?;
    for item in read {
        let item = item.with_context(|| format!("cannot read {}", dir.display()))?;
        let name = item.file_name().to_string_lossy().into_owned();
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let kind = item
            .file_type()
            .with_context(|| format!("cannot read {}", item.path().display()))?;
        if kind.is_dir() {
            walk(&item.path(), &relative, files)?;
        } else if is_workbook(&name) && item.path().is_file() {
            files.push(relative);
        }
    }
    Ok(())
}

fn is_workbook(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".twb") || lower.ends_with(".twbx")
}

/// Names Windows reserves for devices, which cannot be a directory under `runs/`.
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A file stem made a safe, unique id.
fn unique_id(stem: &str, ids: &mut BTreeSet<String>) -> String {
    let mut base = String::new();
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() {
            base.push(c.to_ascii_lowercase());
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    base.truncate(60);
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        "workbook".clone_into(&mut base);
    }
    if RESERVED.contains(&base.as_str()) {
        base.push_str("-workbook");
    }
    let mut id = base.clone();
    let mut n = 2;
    while !ids.insert(id.clone()) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{list, unique_id};
    use crate::census::EntryStatus;

    #[test]
    fn ids_are_file_names_made_safe_and_unique() {
        let mut ids = BTreeSet::new();
        assert_eq!(unique_id("Sales Dash (v2)", &mut ids), "sales-dash-v2");
        assert_eq!(unique_id("sales_dash_v2", &mut ids), "sales-dash-v2-2");
        assert_eq!(unique_id("Übersicht", &mut ids), "bersicht");
        assert_eq!(unique_id("売上", &mut ids), "workbook");
        assert_eq!(unique_id("CON", &mut ids), "con-workbook");
    }

    #[test]
    fn a_folder_is_listed_with_digests_and_without_listing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let conformance = rfm_testkit::workspace_root()
            .join("corpus")
            .join("conformance")
            .join("Conformance.twb");
        std::fs::create_dir(dir.path().join("Team A")).unwrap();
        std::fs::copy(&conformance, dir.path().join("Team A").join("Report.TWB")).unwrap();
        std::fs::copy(&conformance, dir.path().join("report.twb")).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "not a workbook").unwrap();
        let listed = list(dir.path()).unwrap();
        let files: Vec<(&str, &str)> = listed
            .entries
            .iter()
            .map(|e| (e.id.as_str(), e.file.as_deref().unwrap_or_default()))
            .collect();
        assert_eq!(
            files,
            [("report", "Team A/Report.TWB"), ("report-2", "report.twb")]
        );
        let first = &listed.entries[0];
        assert_eq!(first.status, EntryStatus::Fetched);
        assert!(first.content_sha256.is_some(), "{:?}", first.note);
        assert_eq!(first.content_sha256, listed.entries[1].content_sha256);
        assert!(first.author.is_empty() && first.first_published.is_empty());
        let text = serde_json::to_string(&listed).unwrap();
        let read: crate::census::List = serde_json::from_str(&text).unwrap();
        assert_eq!(read.entries.len(), 2);
    }

    #[test]
    fn an_empty_folder_is_refused_by_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("readme.md"), "").unwrap();
        let error = list(dir.path()).unwrap_err().to_string();
        assert!(error.contains("no workbook"), "{error}");
        let error = list(&dir.path().join("missing")).unwrap_err().to_string();
        assert!(error.contains("not a folder"), "{error}");
    }
}
