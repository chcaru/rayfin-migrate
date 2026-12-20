//! Embeds the commit the binary is built from as `RFM_BUILD_COMMIT`: the repository's `HEAD`,
//! with `-dirty` when the binary's sources (`crates/`, the workspace's `Cargo.toml` and
//! `Cargo.lock`) differ from it, or `unknown` outside a git checkout. A binary copied out of its
//! checkout reports what it was built from, not what the checkout holds when it runs.

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let root = manifest.join("../..");
    let mut watched = vec![
        root.join("crates"),
        root.join("Cargo.toml"),
        root.join("Cargo.lock"),
    ];
    // `HEAD` moves on a checkout, its branch's ref on a commit; in a worktree both resolve to
    // the shared repository's files.
    let mut refs = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    if let Some(branch) = git(&root, &["symbolic-ref", "-q", "HEAD"]) {
        refs.push(branch);
    }
    for name in refs {
        if let Some(path) = git(&root, &["rev-parse", "--git-path", &name]) {
            let path = PathBuf::from(path);
            watched.push(if path.is_absolute() {
                path
            } else {
                root.join(path)
            });
        }
    }
    // A path that does not exist would run this script on every build.
    for path in watched.iter().filter(|p| p.exists()) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let commit = match git(&root, &["rev-parse", "HEAD"]) {
        Some(head) if !head.is_empty() => {
            let status = git(
                &root,
                &[
                    "status",
                    "--porcelain",
                    "--",
                    "crates",
                    "Cargo.toml",
                    "Cargo.lock",
                ],
            );
            if status.is_none_or(|s| !s.is_empty()) {
                format!("{head}-dirty")
            } else {
                head
            }
        }
        _ => "unknown".to_owned(),
    };
    println!("cargo:rustc-env=RFM_BUILD_COMMIT={commit}");
}
