//! The TypeScript packages a run uses (`kit` and `assembler`) must be built from the source in the
//! working tree. Each package's build writes `dist.source.json` (`scripts/source-stamp.mjs`): the
//! content hash of the files the build was made from. [`verify`] computes the same hash from the
//! working tree and refuses a build whose stamp is missing or differs, naming the files that
//! changed and the command to run. The run does not rebuild by itself: a build writes into the
//! repository, needs development dependencies and can race another run using the same packages.
//!
//! The inputs, named relative to the repository root (the parent of the packages directory):
//! every file under the package's `src/`, `scripts/` and `fonts/` (the kit's bundled typefaces);
//! its `package.json` and `tsconfig.build.json`; the root `tsconfig.base.json`,
//! `package-lock.json` and `scripts/source-stamp.mjs`; and for every file under the build's
//! `dist/template/`, its original under `examples/skeleton-app/`. An input that does not exist is
//! left out. The hash is the SHA-256 of the lines `<name>\0<SHA-256 of the file, hex>\n` in byte
//! order of the names. The stamp script implements the same rule; change both together.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::{Error, util};

/// The stamp's file name, beside the package's `dist/`.
pub const STAMP: &str = "dist.source.json";

/// The packages a run needs, with the file that must exist in each build.
pub const PACKAGES: [(&str, &str); 2] = [("kit", "index.js"), ("assembler", "cli.js")];

/// The source hashes of the verified builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    /// The kit's.
    pub kit: String,
    /// The assembler's.
    pub assembler: String,
}

#[derive(Deserialize)]
struct Stamp {
    hash: String,
    #[serde(default)]
    files: BTreeMap<String, String>,
}

/// The source hash of the package at `packages/<name>` and its inputs' hashes by name.
///
/// # Errors
///
/// When an input cannot be read.
pub fn source(packages: &Path, name: &str) -> Result<(String, BTreeMap<String, String>), Error> {
    let root = root(packages);
    let package = packages.join(name);
    let prefix = util::relative(&root, &package);
    let mut inputs: Vec<(String, PathBuf)> = Vec::new();
    for dir in ["src", "scripts", "fonts"] {
        for file in util::files(&package.join(dir), &|_, _| true)? {
            inputs.push((
                format!("{prefix}/{dir}/{file}"),
                package.join(dir).join(&file),
            ));
        }
    }
    for file in ["package.json", "tsconfig.build.json"] {
        inputs.push((format!("{prefix}/{file}"), package.join(file)));
    }
    for file in [
        "tsconfig.base.json",
        "package-lock.json",
        "scripts/source-stamp.mjs",
    ] {
        inputs.push((file.to_owned(), root.join(file)));
    }
    let skeleton = root.join("examples/skeleton-app");
    for file in util::files(&package.join("dist/template"), &|_, _| true)? {
        inputs.push((
            format!("examples/skeleton-app/{file}"),
            skeleton.join(&file),
        ));
    }
    let mut files = BTreeMap::new();
    for (name, path) in inputs {
        if path.is_file() {
            files.insert(name, hex(&Sha256::digest(util::read(&path)?)));
        }
    }
    let mut hash = Sha256::new();
    for (name, sha) in &files {
        hash.update(format!("{name}\0{sha}\n"));
    }
    Ok((hex(&hash.finalize()), files))
}

/// Checks that both packages are built and that each build's stamp equals the working tree's
/// source hash.
///
/// # Errors
///
/// [`Error::Usage`] when a build is missing, has no stamp, or was made from other source, with
/// what to run; other errors when a file cannot be read.
pub fn verify(packages: &Path) -> Result<Built, Error> {
    let mut hashes = Vec::new();
    for (name, entry) in PACKAGES {
        let package = packages.join(name);
        let build = package.join("dist").join(entry);
        let rebuild = format!(
            "run `npm run build -w @rayfin-migrate/{name}` at the repository root (`npm ci` first \
             if its dependencies changed)"
        );
        if !build.is_file() {
            return Err(Error::Usage(format!(
                "{} is missing: {rebuild}",
                build.display()
            )));
        }
        let stamp_path = package.join(STAMP);
        let Ok(stamp) = util::read_json::<Stamp>(&stamp_path) else {
            return Err(Error::Usage(format!(
                "{} has no readable source stamp ({}), so it cannot be shown to match its \
                 source: {rebuild}",
                package.join("dist").display(),
                stamp_path.display()
            )));
        };
        let (hash, files) = source(packages, name)?;
        if hash != stamp.hash {
            let mut changed: Vec<&str> = files
                .iter()
                .filter(|(file, sha)| stamp.files.get(*file) != Some(*sha))
                .map(|(file, _)| file.as_str())
                .chain(
                    stamp
                        .files
                        .keys()
                        .filter(|file| !files.contains_key(*file))
                        .map(String::as_str),
                )
                .collect();
            changed.sort_unstable();
            let more = changed.len().saturating_sub(5);
            changed.truncate(5);
            return Err(Error::Usage(format!(
                "{} was built from other source than the working tree (changed since the build: \
                 {}{}): {rebuild}",
                package.join("dist").display(),
                changed.join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            )));
        }
        hashes.push(hash);
    }
    let assembler = hashes.pop().unwrap_or_default();
    let kit = hashes.pop().unwrap_or_default();
    Ok(Built { kit, assembler })
}

/// The repository root: the packages directory's parent.
fn root(packages: &Path) -> PathBuf {
    packages
        .parent()
        .map_or_else(|| packages.to_path_buf(), Path::to_path_buf)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Test support: a repository root holding built packages with matching stamps.
#[cfg(test)]
pub(crate) mod fixture {
    use std::path::Path;

    use crate::util;

    /// Writes a minimal kit and assembler build under `root/packages`, with their sources and
    /// stamps as the build would write them.
    ///
    /// # Panics
    ///
    /// When a file cannot be written.
    pub fn write(root: &Path) {
        for (name, entry) in super::PACKAGES {
            let package = root.join("packages").join(name);
            util::write(&package.join("dist").join(entry), "export {};\n").unwrap();
            util::write(&package.join("src/index.ts"), "export {};\n").unwrap();
            util::write(
                &package.join("package.json"),
                format!("{{\"name\":\"@rayfin-migrate/{name}\",\"version\":\"0.0.0\"}}\n"),
            )
            .unwrap();
        }
        util::write(
            &root.join("packages/assembler/dist/template/index.html"),
            "<!doctype html>\n",
        )
        .unwrap();
        util::write(
            &root.join("examples/skeleton-app/index.html"),
            "<!doctype html>\n",
        )
        .unwrap();
        util::write(&root.join("package-lock.json"), "{}\n").unwrap();
        stamp(root);
    }

    /// Writes each package's stamp from its current source, as its build would.
    ///
    /// # Panics
    ///
    /// When a file cannot be read or written.
    pub fn stamp(root: &Path) {
        let packages = root.join("packages");
        for (name, _) in super::PACKAGES {
            let (hash, files) = super::source(&packages, name).unwrap();
            util::write_json(
                &packages.join(name).join(super::STAMP),
                &serde_json::json!({ "version": 1, "package": name, "hash": hash, "files": files }),
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(result: Result<Built, Error>) -> String {
        match result {
            Err(Error::Usage(message)) => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_build_matching_its_source_is_accepted_and_any_input_change_refuses_it() {
        let root = tempfile::tempdir().unwrap();
        fixture::write(root.path());
        let packages = root.path().join("packages");
        let built = verify(&packages).unwrap();
        assert_ne!(built.kit, built.assembler);

        // A source edit without a rebuild: refused, naming the file and the command.
        util::write(&packages.join("kit/src/index.ts"), "export const a = 1;\n").unwrap();
        let message = usage(verify(&packages));
        assert!(message.contains("packages/kit/src/index.ts"), "{message}");
        assert!(
            message.contains("npm run build -w @rayfin-migrate/kit"),
            "{message}"
        );
        fixture::stamp(root.path());
        let rebuilt = verify(&packages).unwrap();
        assert_ne!(rebuilt.kit, built.kit);
        assert_eq!(rebuilt.assembler, built.assembler);

        // A new source file, a bundled font, a template original and the lock file each count.
        util::write(&packages.join("assembler/src/new.ts"), "export {};\n").unwrap();
        assert!(usage(verify(&packages)).contains("packages/assembler/src/new.ts"));
        fixture::stamp(root.path());
        util::write(&packages.join("kit/fonts/faces.json"), "[]\n").unwrap();
        assert!(usage(verify(&packages)).contains("packages/kit/fonts/faces.json"));
        fixture::stamp(root.path());
        util::write(
            &root.path().join("examples/skeleton-app/index.html"),
            "<!doctype html><title>x</title>\n",
        )
        .unwrap();
        assert!(usage(verify(&packages)).contains("examples/skeleton-app/index.html"));
        fixture::stamp(root.path());
        util::write(&root.path().join("package-lock.json"), "{\"a\":1}\n").unwrap();
        assert!(usage(verify(&packages)).contains("package-lock.json"));
        fixture::stamp(root.path());

        // A deleted source file is named too.
        std::fs::remove_file(packages.join("assembler/src/new.ts")).unwrap();
        assert!(usage(verify(&packages)).contains("packages/assembler/src/new.ts"));
    }

    #[test]
    fn a_build_without_a_stamp_or_output_is_refused() {
        let root = tempfile::tempdir().unwrap();
        fixture::write(root.path());
        let packages = root.path().join("packages");
        std::fs::remove_file(packages.join("assembler").join(STAMP)).unwrap();
        assert!(usage(verify(&packages)).contains("no readable source stamp"));
        fixture::stamp(root.path());
        std::fs::remove_file(packages.join("kit/dist/index.js")).unwrap();
        assert!(usage(verify(&packages)).contains("is missing"));
    }

    /// The stamp script and [`source`] implement one rule: a stamp the script writes verifies.
    #[test]
    fn the_stamp_script_and_the_verifier_compute_the_same_hash() {
        let Ok(node) = rfm_validate::gates::toolchain::NodeToolchain::find() else {
            eprintln!("skipped: no supported Node on PATH");
            return;
        };
        let root = tempfile::tempdir().unwrap();
        fixture::write(root.path());
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/source-stamp.mjs");
        util::write(
            &root.path().join("scripts/source-stamp.mjs"),
            util::read(&script).unwrap(),
        )
        .unwrap();
        util::write(
            &root.path().join("packages/kit/src/nested/deep.ts"),
            "export const deep = 1;\n",
        )
        .unwrap();
        util::write(&root.path().join("tsconfig.base.json"), "{}\n").unwrap();
        for (name, _) in PACKAGES {
            std::fs::remove_file(root.path().join("packages").join(name).join(STAMP)).unwrap();
            let output = node
                .script(&root.path().join("scripts/source-stamp.mjs"))
                .current_dir(root.path().join("packages").join(name))
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        let built = verify(&root.path().join("packages")).unwrap();
        let stamp: Stamp =
            util::read_json(&root.path().join("packages/assembler").join(STAMP)).unwrap();
        assert_eq!(stamp.hash, built.assembler);
        assert!(stamp.files.contains_key("examples/skeleton-app/index.html"));
        assert!(stamp.files.contains_key("scripts/source-stamp.mjs"));
    }
}
