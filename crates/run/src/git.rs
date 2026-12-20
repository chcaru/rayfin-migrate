//! Git plumbing for landing apps in a fleet checkout: trees written from files, trees edited
//! without a working tree, commits and references, and three-way merges of trees
//! (`git merge-tree --write-tree`). Requires git [`MIN_GIT`] or later.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::Error;

/// The oldest git the fleet operations work with: `merge-tree --write-tree --merge-base` came in
/// git 2.40.
pub const MIN_GIT: (u32, u32) = (2, 40);

/// The id of git's empty tree.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// The mode of a regular file in a tree.
pub const FILE_MODE: &str = "100644";

/// A repository (a checkout's root).
#[derive(Debug, Clone)]
pub struct Git {
    root: PathBuf,
}

/// One entry of a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    /// The mode, such as `100644` or `040000`.
    pub mode: String,
    /// `blob` or `tree`.
    pub kind: String,
    /// The object id.
    pub oid: String,
    /// The name, or the path from the tree's root for recursive listings.
    pub name: String,
}

impl Git {
    /// The repository at `root`.
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    /// The repository's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0");
        command
    }

    /// Runs git with `args`, `stdin` and extra environment; returns its output whatever its
    /// status.
    pub fn output(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
        env: &[(&str, &str)],
    ) -> Result<Output, Error> {
        let mut command = self.command(args);
        for (name, value) in env {
            command.env(name, value);
        }
        command
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let what = format!("git {}", args.join(" "));
        let mut child = command
            .spawn()
            .map_err(|e| Error::Step(format!("cannot run {what}: {e}")))?;
        if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
            pipe.write_all(bytes)
                .map_err(|e| Error::Step(format!("cannot write to {what}: {e}")))?;
        }
        child
            .wait_with_output()
            .map_err(|e| Error::Step(format!("cannot run {what}: {e}")))
    }

    /// Runs git and returns its standard output, trimmed; fails on a non-zero status.
    pub fn run(&self, args: &[&str]) -> Result<String, Error> {
        self.run_with(args, None, &[])
    }

    /// Runs git with standard input and environment; fails on a non-zero status.
    pub fn run_with(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
        env: &[(&str, &str)],
    ) -> Result<String, Error> {
        let output = self.output(args, stdin, env)?;
        if !output.status.success() {
            return Err(failed(args, &output));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// Whether git succeeds with `args` (for queries whose failure means "no").
    pub fn succeeds(&self, args: &[&str]) -> Result<bool, Error> {
        Ok(self.output(args, None, &[])?.status.success())
    }

    /// Fails unless the installed git is [`MIN_GIT`] or later.
    pub fn check_version(&self) -> Result<(), Error> {
        let text = self.run(&["--version"])?;
        let version = parse_version(&text)
            .ok_or_else(|| Error::Usage(format!("cannot read the git version from `{text}`")))?;
        if version < MIN_GIT {
            return Err(Error::Usage(format!(
                "git {}.{} is too old for landing in a fleet: it needs git {}.{} or later \
                 (for `git merge-tree --write-tree --merge-base`)",
                version.0, version.1, MIN_GIT.0, MIN_GIT.1
            )));
        }
        Ok(())
    }

    /// The object a revision names, when it exists.
    pub fn resolve(&self, rev: &str) -> Result<Option<String>, Error> {
        let output = self.output(
            &["rev-parse", "--verify", "--quiet", "--end-of-options", rev],
            None,
            &[],
        )?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    /// The tree at `path` in the commit `rev`, when there is one.
    pub fn tree_at(&self, rev: &str, path: &str) -> Result<Option<String>, Error> {
        // `<rev>:<path>^{tree}` would read `^{tree}` as part of the path.
        let Some(id) = self.resolve(&format!("{rev}:{path}"))? else {
            return Ok(None);
        };
        Ok((self.run(&["cat-file", "-t", &id])? == "tree").then_some(id))
    }

    /// Whether the repository holds the tree `id`.
    pub fn has_tree(&self, id: &str) -> Result<bool, Error> {
        self.succeeds(&["cat-file", "-e", &format!("{id}^{{tree}}")])
    }

    /// The bytes of the file at `path` in `rev`, when there is one.
    pub fn show(&self, rev: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let spec = format!("{rev}:{path}");
        if self.resolve(&spec)?.is_none() {
            return Ok(None);
        }
        self.blob(&spec).map(Some)
    }

    /// The bytes of a blob.
    pub fn blob(&self, spec: &str) -> Result<Vec<u8>, Error> {
        let args = ["cat-file", "blob", spec];
        let output = self.output(&args, None, &[])?;
        if !output.status.success() {
            return Err(failed(&args, &output));
        }
        Ok(output.stdout)
    }

    /// Writes a blob and returns its id.
    pub fn write_blob(&self, bytes: &[u8]) -> Result<String, Error> {
        self.run_with(
            &["hash-object", "-w", "--no-filters", "--stdin"],
            Some(bytes),
            &[],
        )
    }

    /// The bytes of many blobs, by id, read by one git.
    pub fn blobs(&self, ids: &[String]) -> Result<Vec<Vec<u8>>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
        let args = ["cat-file", "--batch"];
        let output = self.output(&args, Some(input.as_bytes()), &[])?;
        if !output.status.success() {
            return Err(failed(&args, &output));
        }
        let short = || Error::Step("git cat-file --batch returned less than asked".to_owned());
        let mut rest = output.stdout.as_slice();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let end = rest.iter().position(|&b| b == b'\n').ok_or_else(short)?;
            let header = String::from_utf8_lossy(&rest[..end]).into_owned();
            let mut fields = header.split(' ');
            let (Some(_), Some("blob"), Some(size)) = (fields.next(), fields.next(), fields.next())
            else {
                return Err(Error::Step(format!("{id} is not a blob: {header}")));
            };
            let size: usize = size
                .parse()
                .map_err(|_| Error::Step(format!("git cat-file --batch: {header}")))?;
            let start = end + 1;
            let bytes = rest.get(start..start + size).ok_or_else(short)?;
            out.push(bytes.to_vec());
            rest = rest.get(start + size + 1..).unwrap_or_default();
        }
        Ok(out)
    }

    /// Writes many blobs with one git and returns their ids, in order.
    pub fn write_blobs(&self, contents: &[Vec<u8>]) -> Result<Vec<String>, Error> {
        if contents.is_empty() {
            return Ok(Vec::new());
        }
        let dir = TempDir::new(self)?;
        let mut paths = String::new();
        for (n, bytes) in contents.iter().enumerate() {
            let path = dir.path.join(n.to_string());
            crate::util::write(&path, bytes)?;
            paths.push_str(&path.to_string_lossy());
            paths.push('\n');
        }
        let ids = self.run_with(
            &["hash-object", "-w", "--no-filters", "--stdin-paths"],
            Some(paths.as_bytes()),
            &[],
        )?;
        let ids: Vec<String> = ids.lines().map(str::to_owned).collect();
        if ids.len() != contents.len() {
            return Err(Error::Step(
                "git hash-object returned fewer ids than blobs".to_owned(),
            ));
        }
        Ok(ids)
    }

    /// The entries of a tree (`recursive`: every file, with its path).
    pub fn ls_tree(&self, tree: &str, recursive: bool) -> Result<Vec<TreeEntry>, Error> {
        let mut args = vec!["ls-tree", "-z", "--full-tree"];
        if recursive {
            args.push("-r");
        }
        args.push(tree);
        let output = self.output(&args, None, &[])?;
        if !output.status.success() {
            return Err(failed(&args, &output));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.split('\0').filter_map(parse_entry).collect())
    }

    /// Writes a tree of `entries` (names, not paths) and returns its id.
    pub fn mktree(&self, entries: &[TreeEntry]) -> Result<String, Error> {
        let mut input = String::new();
        for entry in entries {
            input.push_str(&format!(
                "{} {} {}\t{}\0",
                entry.mode, entry.kind, entry.oid, entry.name
            ));
        }
        self.run_with(&["mktree", "-z"], Some(input.as_bytes()), &[])
    }

    /// `tree` without its top-level entry `name`.
    pub fn without(&self, tree: &str, name: &str) -> Result<String, Error> {
        let entries: Vec<_> = self
            .ls_tree(tree, false)?
            .into_iter()
            .filter(|e| e.name != name)
            .collect();
        self.mktree(&entries)
    }

    /// `tree` with its top-level entry `name` taken from `from` (or removed, when `from` has
    /// none).
    pub fn graft(&self, tree: &str, from: &str, name: &str) -> Result<String, Error> {
        let mut entries: Vec<_> = self
            .ls_tree(tree, false)?
            .into_iter()
            .filter(|e| e.name != name)
            .collect();
        entries.extend(
            self.ls_tree(from, false)?
                .into_iter()
                .filter(|e| e.name == name),
        );
        self.mktree(&entries)
    }

    /// Writes the files of `dir` that `files` lists (relative paths) as a tree, every file with
    /// mode `100644` and text files with LF line endings, and returns its id. The id depends on
    /// the files' paths and contents only.
    pub fn tree_from_files(&self, dir: &Path, files: &[String]) -> Result<String, Error> {
        let mut index = Vec::new();
        let mut plain = Vec::new();
        for file in files {
            let path = crate::util::join(dir, file);
            let bytes = crate::util::read(&path)?;
            let length = bytes.len();
            let normalized = normalize(bytes);
            if normalized.len() == length {
                plain.push((file.clone(), path));
            } else {
                index.push((file.clone(), self.write_blob(&normalized)?));
            }
        }
        // The files that need no normalization, hashed by one git.
        let mut paths = String::new();
        for (_, path) in &plain {
            paths.push_str(&path.to_string_lossy());
            paths.push('\n');
        }
        if !plain.is_empty() {
            let ids = self.run_with(
                &["hash-object", "-w", "--no-filters", "--stdin-paths"],
                Some(paths.as_bytes()),
                &[],
            )?;
            let ids: Vec<&str> = ids.lines().collect();
            if ids.len() != plain.len() {
                return Err(Error::Step(
                    "git hash-object returned fewer ids than files".to_owned(),
                ));
            }
            for ((file, _), id) in plain.into_iter().zip(ids) {
                index.push((file, id.to_owned()));
            }
        }
        index.sort();
        self.tree_from_blobs(&index)
    }

    /// Writes a tree of `(path, blob id)` pairs, every file with mode `100644`.
    pub fn tree_from_blobs(&self, blobs: &[(String, String)]) -> Result<String, Error> {
        let index = TempIndex::new(self)?;
        let mut info = String::new();
        for (path, oid) in blobs {
            info.push_str(&format!("{FILE_MODE} {oid}\t{path}\0"));
        }
        index.run(
            &["update-index", "-z", "--add", "--index-info"],
            Some(info.as_bytes()),
        )?;
        index.run(&["write-tree"], None)
    }

    /// `tree` with the files at `edits` replaced (`Some(blob)`) or removed (`None`); paths are
    /// from the tree's root.
    pub fn edit_tree(
        &self,
        tree: &str,
        edits: &[(String, Option<String>)],
    ) -> Result<String, Error> {
        if edits.is_empty() {
            return Ok(tree.to_owned());
        }
        let index = TempIndex::new(self)?;
        index.run(&["read-tree", tree], None)?;
        let mut info = String::new();
        for (path, blob) in edits {
            match blob {
                Some(oid) => info.push_str(&format!("{FILE_MODE} {oid}\t{path}\0")),
                // Mode 0 removes the path.
                None => info.push_str(&format!("0 {}\t{path}\0", "0".repeat(40))),
            }
        }
        index.run(
            &["update-index", "-z", "--add", "--index-info"],
            Some(info.as_bytes()),
        )?;
        index.run(&["write-tree"], None)
    }

    /// Wraps a tree in a commit with no parent and fixed identity and dates, so that the same
    /// tree gives the same commit: for `merge-tree`, which takes commits on git 2.40.
    pub fn wrap(&self, tree: &str, label: &str) -> Result<String, Error> {
        self.run_with(&["commit-tree", tree, "-m", label], None, &FIXED_IDENTITY)
    }

    /// Commits `tree` with `parents` and `message`, with the repository's identity.
    pub fn commit_tree(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
    ) -> Result<String, Error> {
        let mut args = vec!["commit-tree", tree];
        for parent in parents {
            args.push("-p");
            args.push(parent);
        }
        args.push("-F");
        args.push("-");
        self.run_with(&args, Some(message.as_bytes()), &[])
    }

    /// Points `reference` at `new`, when it still points at `old` (`None`: when it does not
    /// exist).
    pub fn update_ref(&self, reference: &str, new: &str, old: Option<&str>) -> Result<(), Error> {
        let zero = "0".repeat(40);
        let old = old.unwrap_or(&zero);
        self.run(&["update-ref", reference, new, old]).map(|_| ())
    }

    /// Deletes `reference` if it exists.
    pub fn delete_ref(&self, reference: &str) -> Result<(), Error> {
        if self.resolve(reference)?.is_some() {
            self.run(&["update-ref", "-d", reference])?;
        }
        Ok(())
    }

    /// The names of the repository's remotes.
    pub fn remotes(&self) -> Result<Vec<String>, Error> {
        Ok(self.run(&["remote"])?.lines().map(str::to_owned).collect())
    }
}

/// An identity and dates that make commits of the same tree the same commit.
const FIXED_IDENTITY: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "rayfin-migrate"),
    ("GIT_AUTHOR_EMAIL", "rayfin-migrate@localhost"),
    ("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z"),
    ("GIT_COMMITTER_NAME", "rayfin-migrate"),
    ("GIT_COMMITTER_EMAIL", "rayfin-migrate@localhost"),
    ("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z"),
];

/// An index file of its own, so that trees are built without touching the checkout's index.
struct TempIndex<'a> {
    git: &'a Git,
    path: PathBuf,
}

impl<'a> TempIndex<'a> {
    fn new(git: &'a Git) -> Result<Self, Error> {
        let dir = git.run(&["rev-parse", "--absolute-git-dir"])?;
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = PathBuf::from(dir).join(format!("rfm-index-{}-{n}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Ok(Self { git, path })
    }

    fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, Error> {
        let path = self.path.to_string_lossy().into_owned();
        self.git
            .run_with(args, stdin, &[("GIT_INDEX_FILE", path.as_str())])
    }
}

impl Drop for TempIndex<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A directory inside the git directory, removed when dropped.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(git: &Git) -> Result<Self, Error> {
        let dir = git.run(&["rev-parse", "--absolute-git-dir"])?;
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = PathBuf::from(dir).join(format!("rfm-blobs-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Ok(Self { path })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn failed(args: &[&str], output: &Output) -> Error {
    Error::Step(format!(
        "git {} failed ({}):\n{}",
        args.join(" "),
        output.status,
        crate::util::tail(output, 30)
    ))
}

/// `(major, minor)` from `git version 2.45.1.windows.1`.
fn parse_version(text: &str) -> Option<(u32, u32)> {
    let version = text
        .split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

fn parse_entry(record: &str) -> Option<TreeEntry> {
    let (meta, name) = record.split_once('\t')?;
    let mut meta = meta.split(' ');
    Some(TreeEntry {
        mode: meta.next()?.to_owned(),
        kind: meta.next()?.to_owned(),
        oid: meta.next()?.to_owned(),
        name: name.to_owned(),
    })
}

/// Whether bytes are text, as git decides: no NUL in the first 8000 bytes.
pub fn is_text(bytes: &[u8]) -> bool {
    !bytes.iter().take(8000).any(|b| *b == 0)
}

/// Text with CRLF line endings turned into LF, as the fleet's `.gitattributes` stores it; other
/// bytes as they are.
pub fn normalize(bytes: Vec<u8>) -> Vec<u8> {
    if !is_text(&bytes) || !bytes.windows(2).any(|w| w == b"\r\n") {
        return bytes;
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter().peekable();
    while let Some(&b) = iter.next() {
        if b == b'\r' && iter.peek() == Some(&&b'\n') {
            continue;
        }
        out.push(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions_and_refuses_old_ones() {
        assert_eq!(parse_version("git version 2.56.1.vfs.0.1"), Some((2, 56)));
        assert_eq!(parse_version("git version 2.39.0.windows.1"), Some((2, 39)));
        assert!(parse_version("git version 2.39.0").unwrap() < MIN_GIT);
        assert!((2, 40) >= MIN_GIT);
    }

    #[test]
    fn normalizes_crlf_in_text_only() {
        assert_eq!(normalize(b"a\r\nb\n".to_vec()), b"a\nb\n");
        assert_eq!(normalize(b"\0a\r\n".to_vec()), b"\0a\r\n");
    }

    #[test]
    fn writes_and_reads_many_blobs_with_one_git_each() {
        let dir = tempfile::tempdir().unwrap();
        let git = Git::new(dir.path());
        git.run(&["init", "--quiet"]).unwrap();
        let contents = vec![
            b"a\n".to_vec(),
            Vec::new(),
            b"x\ny".to_vec(),
            b"a\n".to_vec(),
        ];
        let ids = git.write_blobs(&contents).unwrap();
        assert_eq!(ids[0], git.write_blob(b"a\n").unwrap());
        assert_eq!(ids[0], ids[3]);
        assert_eq!(git.blobs(&ids).unwrap(), contents);
        assert!(git.blobs(&[ids[0].clone(), "0".repeat(40)]).is_err());
    }
}
