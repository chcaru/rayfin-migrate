//! `cargo xtask census ...`: an offline census of workbooks you supply.
//!
//! - `run --from <folder>` builds a list from the `.twb` and `.twbx` files in a folder,
//!   reading them where they are. Or supply `list.json` and `workbooks/` in the census directory.
//! - `run` runs every stage that needs no service (read, extract, resolve, plan, the visual
//!   plan, the layout, assembly without gates) on each workbook, each stage in its own process
//!   with a time limit, so that a crash or a hang is a counted outcome;
//! - `report` tallies the outcomes and what the workbooks hold.
//!
//! And `changed` compares two censuses: which worksheets a change alters, and whether a capture
//! of Tableau's view can judge each one; `closure` says what keeps each workbook from wholly
//! migrated and in what order removing causes would finish most.
//!
//! Keep the list and the reports outside the repository. The default census directory is
//! `.rayfin-migrate/census` in the home directory.

mod changed;
mod closure;
mod local;
mod opening;
mod report;
mod run;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub use changed::{ChangedArgs, changed};
pub use closure::{ClosureArgs, closure};
pub use report::{ReportArgs, report};
pub use run::{RunArgs, run};

/// The census directory: `dir` when given, else `.rayfin-migrate/census` in the home directory.
fn census_dir(dir: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Some(dir) = dir {
        return Ok(dir.to_path_buf());
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .context("no home directory: pass --dir")?;
    Ok(PathBuf::from(home).join(".rayfin-migrate").join("census"))
}

/// The selected workbooks (`list.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    /// How the list was made. For a supplied list this is read but not reported.
    #[serde(default)]
    method: String,
    /// The folder the workbooks are read from in place, when the list was built from one
    /// (`census run --from`); otherwise they are under `workbooks/` in the census directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<PathBuf>,
    entries: Vec<Entry>,
}

impl List {
    /// The path of an entry's `file`.
    fn workbook(&self, dir: &Path, file: &str) -> PathBuf {
        let root = self.folder.clone().unwrap_or_else(|| dir.join("workbooks"));
        file.split('/').fold(root, |path, part| path.join(part))
    }

    /// Refuses a list that names no workbook to run, so that a census of nothing is an error
    /// rather than an empty report.
    fn require_workbooks(&self, path: &Path) -> anyhow::Result<()> {
        if self
            .entries
            .iter()
            .any(|e| e.status == EntryStatus::Fetched)
        {
            return Ok(());
        }
        bail!(
            "{} names no workbook to run ({} entries, none available): supply a `list.json` \
             with files under `workbooks/`, or use `cargo xtask census run --from <folder>`",
            path.display(),
            self.entries.len()
        )
    }
}

/// One workbook in the list. A supplied list may include optional source metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    /// The directory under `runs/`.
    id: String,
    /// The workbook name used by `census changed` to match saved captures by view URL.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    repo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    author: String,
    /// `folder` for a list built from a folder, or optional metadata in a supplied list.
    #[serde(default)]
    source: String,
    /// The first and last publication dates (UTC), if supplied.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    first_published: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    last_published: String,
    /// The file's size in bytes, if known.
    #[serde(default)]
    size: u64,
    status: EntryStatus,
    /// The path under `workbooks/` or in the folder (`/`-separated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    /// SHA-256 of the workbook file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file_sha256: Option<String>,
    /// `rfm_tableau::content_sha256` of the workbook, without archive metadata; absent when
    /// the file cannot be read (the census run counts that).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_sha256: Option<String>,
    /// Why the workbook was not available or could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum EntryStatus {
    /// Listed, but not yet supplied.
    Selected,
    /// Available to run. The status is still written as `fetched` in `list.json`.
    Fetched,
    /// The workbook was not found when the list was prepared.
    NotFound,
    /// The file is neither a packaged nor a plain workbook.
    Invalid,
}

fn read_json<T: DeserializeOwned>(path: &Path) -> anyhow::Result<T> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("cannot parse {}", path.display()))
}

/// Writes pretty JSON through a temporary sibling and a rename.
fn write_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let mut text = serde_json::to_string_pretty(value).context("cannot serialize")?;
    text.push('\n');
    write_atomically(path, text.as_bytes())
}

fn write_atomically(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    std::fs::write(&partial, bytes).with_context(|| format!("cannot write {}", path.display()))?;
    std::fs::rename(&partial, path).with_context(|| format!("cannot replace {}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::List;

    #[test]
    fn a_list_naming_no_workbook_to_run_is_refused() {
        let list: List = serde_json::from_str(
            r#"{"method": "", "entries": [{"id": "a", "status": "selected"}]}"#,
        )
        .unwrap();
        let error = list
            .require_workbooks(Path::new("list.json"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("names no workbook to run"), "{error}");
        let empty = List::default();
        assert!(empty.require_workbooks(Path::new("list.json")).is_err());
    }
}
