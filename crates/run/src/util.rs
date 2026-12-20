//! Files, hashes and processes.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest as _, Sha256};

use crate::Error;

/// Reads a file.
pub fn read(path: &Path) -> Result<Vec<u8>, Error> {
    std::fs::read(path).map_err(Error::io("read", path))
}

/// Reads a text file.
pub fn read_text(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(Error::io("read", path))
}

/// Reads a JSON file.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, Error> {
    let bytes = read(path)?;
    serde_json::from_slice(&bytes).map_err(|source| Error::Json {
        path: path.display().to_string(),
        source,
    })
}

/// Writes a file, creating its directory; text is written with LF line endings as given.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<(), Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(Error::io("create", dir))?;
    }
    std::fs::write(path, bytes).map_err(Error::io("write", path))
}

/// Writes pretty JSON with a final newline.
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let mut json = serde_json::to_string_pretty(value).map_err(|source| Error::Json {
        path: path.display().to_string(),
        source,
    })?;
    json.push('\n');
    write(path, json)
}

/// Writes pretty JSON so that a reader finds the old file or the new one whole, never a part:
/// to `<name>.writing` beside it, flushed to disk, then renamed over it. A rename that Windows
/// refuses while another process has the file open is tried again for about a second.
pub fn write_json_whole(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    use std::io::Write as _;
    let mut json = serde_json::to_string_pretty(value).map_err(|source| Error::Json {
        path: path.display().to_string(),
        source,
    })?;
    json.push('\n');
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(Error::io("create", dir))?;
    }
    let writing = path.with_file_name(format!("{}.writing", file_name(path)));
    let mut file = std::fs::File::create(&writing).map_err(Error::io("write", &writing))?;
    file.write_all(json.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(Error::io("write", &writing))?;
    drop(file);
    let mut tries = 0;
    loop {
        match std::fs::rename(&writing, path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&writing);
                return Err(Error::io("rename", path)(e));
            }
        }
    }
}

/// Removes a directory and its content; absent is fine.
pub fn remove_dir(dir: &Path) -> Result<(), Error> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::io("remove", dir)(error)),
    }
}

/// Removes a file; absent is fine.
pub fn remove_file(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::io("remove", path)(error)),
    }
}

/// Every file under `dir` for which `keep` holds, as paths relative to `dir` with `/`
/// separators, sorted. `keep` sees the relative path of files and directories; a directory it
/// refuses is not entered.
pub fn files(dir: &Path, keep: &dyn Fn(&str, bool) -> bool) -> Result<Vec<String>, Error> {
    fn walk(
        root: &Path,
        dir: &Path,
        keep: &dyn Fn(&str, bool) -> bool,
        out: &mut Vec<String>,
    ) -> Result<(), Error> {
        let entries = std::fs::read_dir(dir).map_err(Error::io("list", dir))?;
        for entry in entries {
            let entry = entry.map_err(Error::io("list", dir))?;
            let path = entry.path();
            let relative = relative(root, &path);
            let is_dir = entry.file_type().map_err(Error::io("list", dir))?.is_dir();
            if !keep(&relative, is_dir) {
                continue;
            }
            if is_dir {
                walk(root, &path, keep, out)?;
            } else {
                out.push(relative);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    if dir.is_dir() {
        walk(dir, dir, keep, &mut out)?;
    }
    out.sort();
    Ok(out)
}

/// `path` relative to `root`, with `/` separators.
pub fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Copies the listed files (relative to `from`) to `to`.
pub fn copy_files(from: &Path, to: &Path, files: &[String]) -> Result<(), Error> {
    for file in files {
        let source = from.join(file);
        let target = to.join(file);
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(Error::io("create", dir))?;
        }
        std::fs::copy(&source, &target).map_err(Error::io("copy", &source))?;
    }
    Ok(())
}

/// Copies a directory tree.
pub fn copy_dir(from: &Path, to: &Path) -> Result<(), Error> {
    let all = files(from, &|_, _| true)?;
    copy_files(from, to, &all)
}

/// A SHA-256 over labelled parts.
#[derive(Default)]
pub struct Hasher(Sha256);

impl Hasher {
    /// A new hash.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a labelled part; the label and the length keep parts apart.
    pub fn add(&mut self, label: &str, bytes: impl AsRef<[u8]>) -> &mut Self {
        let bytes = bytes.as_ref();
        self.0.update(label.as_bytes());
        self.0.update([0]);
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
        self
    }

    /// Adds every listed file under `dir`, by relative path and content.
    pub fn add_files(&mut self, dir: &Path, files: &[String]) -> Result<&mut Self, Error> {
        for file in files {
            let bytes = read(&dir.join(file))?;
            self.add(file, bytes);
        }
        Ok(self)
    }

    /// The digest in lowercase hex.
    pub fn hex(&self) -> String {
        hex(&self.0.clone().finalize())
    }
}

/// SHA-256 of bytes, in lowercase hex.
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Runs a command to completion and fails with the tail of its output when it exits non-zero.
pub fn run(command: &mut Command, what: &str) -> Result<Output, Error> {
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| Error::Step(format!("cannot run {what}: {e}")))?;
    if !output.status.success() {
        return Err(Error::Step(format!(
            "{what} failed ({}):\n{}",
            output.status,
            tail(&output, 30)
        )));
    }
    Ok(output)
}

/// The last lines of a command's stderr and stdout.
pub fn tail(output: &Output, lines: usize) -> String {
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Seconds since `started`, to a tenth.
pub fn seconds(started: std::time::Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 10.0).round() / 10.0
}

/// The file name of a path, for display.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A path joined from `/`-separated parts.
pub fn join(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(root.to_path_buf(), |p, c| p.join(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_write_replaces_the_file_and_leaves_nothing_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.stamp.json");
        write(&path, "{\"old\": 1}").unwrap();
        // Left by a write cut short: neither read nor in the way.
        let writing = dir.path().join("a.stamp.json.writing");
        write(&writing, "{\"torn\"").unwrap();
        let reader = std::fs::File::open(&path).unwrap();
        write_json_whole(&path, &serde_json::json!({"new": 2})).unwrap();
        drop(reader);
        let read: serde_json::Value = read_json(&path).unwrap();
        assert_eq!(read, serde_json::json!({"new": 2}));
        assert!(!writing.exists());
    }
}
