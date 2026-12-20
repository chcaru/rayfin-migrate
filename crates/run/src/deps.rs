//! A shared install: one `npm install` for every run whose app needs the same dependencies.
//!
//! A run builds its app in a scratch fleet of its own (see [`crate::fleet`]), and installing that
//! fleet's workspace took 126 to 240 s per workbook of a batch while planning and generating took
//! 2 to 9 s. With a store directory, the run installs a *store* instead, keyed on what an install
//! depends on (the fleet's root manifest and `.npmrc`, the kit's manifest and build, each app
//! package's dependencies under a neutral name, Node's version), and makes the scratch fleet's
//! `node_modules` a link to the store's: a junction on Windows, a symbolic link elsewhere. Every
//! later run with the same dependencies links to the same install.
//!
//! Module resolution goes through the link to real paths in the store, so the app's own
//! packages need no entry in it: Node, Vite and TypeScript find a dependency by walking up from
//! the importing file. The tools' caches are written next to each app (`apps/<slug>/node_modules`,
//! `packages/frontend/node_modules`), not into the store; Vite's bundled configuration files go to
//! `.vite-temp` in the store under unique names, which is safe between concurrent runs. A file
//! lock serialises the install of one store between runs started at once; once installed, a store
//! is only read.

use std::fs::File;
use std::path::{Path, PathBuf};

use rfm_validate::gates::toolchain::NodeToolchain;
use serde_json::{Map, Value};

use crate::util::{self, Hasher};
use crate::{Error, fleet};

/// The version of the store layout: a change makes every store new.
const STORE_VERSION: &str = "1";

/// Written last into a store's `node_modules`: a store without it is not installed.
const READY: &str = "node_modules/.rfm-store-ready";

/// The name an app package has in a store.
const STORE_APP: &str = "apps/deps/packages";

/// The fields of an app package's manifest an install depends on.
const INSTALL_FIELDS: [&str; 6] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
    "overrides",
    "engines",
];

/// Makes a link at `link` to the directory `target` (an absolute path).
const LINK_SCRIPT: &str = "import { symlinkSync } from 'node:fs';\n\
const [target, link] = process.argv.slice(2);\n\
symlinkSync(target, link, 'junction');\n";

/// What [`link`] did.
#[derive(Debug, Clone)]
pub struct Linked {
    /// Whether it installed the store (false: the store was installed by an earlier run).
    pub installed: bool,
    /// The store's directory.
    pub store: PathBuf,
}

/// Links the scratch fleet at `fleet_root` to the store in `stores` for its dependencies,
/// installing the store first when no run has.
///
/// # Errors
///
/// When the store cannot be written, locked or installed, or the link cannot be made.
pub fn link(stores: &Path, fleet_root: &Path, toolchain: &NodeToolchain) -> Result<Linked, Error> {
    let (key, files) = store_files(fleet_root, toolchain)?;
    let name = &key[..16];
    let store = stores.join(name);
    std::fs::create_dir_all(stores).map_err(Error::io("create", stores))?;
    let lock_path = stores.join(format!("{name}.lock"));
    let lock = File::create(&lock_path).map_err(Error::io("create", &lock_path))?;
    lock.lock().map_err(Error::io("lock", &lock_path))?;
    let installed = if std::fs::read_to_string(store.join(READY)).is_ok_and(|k| k == key) {
        false
    } else {
        util::remove_dir(&store)?;
        for (path, bytes) in &files {
            util::write(&util::join(&store, path), bytes)?;
        }
        util::copy_dir(
            &fleet_root.join("packages/kit/dist"),
            &store.join("packages/kit/dist"),
        )?;
        fleet::npm(
            &store,
            toolchain,
            &["install", "--no-audit", "--no-fund", "--prefer-offline"],
            "npm install (shared)",
        )?;
        fleet::check_lockfile(&store)?;
        util::write(&store.join(READY), &key)?;
        true
    };
    drop(lock);
    let script = stores.join("link.mjs");
    if util::read_text(&script).ok().as_deref() != Some(LINK_SCRIPT) {
        util::write(&script, LINK_SCRIPT)?;
    }
    let link = fleet_root.join("node_modules");
    unlink(fleet_root)?;
    util::remove_dir(&link)?;
    let target =
        std::path::absolute(store.join("node_modules")).map_err(Error::io("resolve", &store))?;
    let mut command = toolchain.script(&script);
    command.arg(&target).arg(&link);
    util::run(&mut command, "linking node_modules to the shared install")?;
    Ok(Linked { installed, store })
}

/// Removes the scratch fleet's `node_modules` when it is a link to a store (and only the link),
/// so that an install of the fleet's own never writes into a store.
///
/// # Errors
///
/// When the link cannot be removed.
pub fn unlink(fleet_root: &Path) -> Result<(), Error> {
    let link = fleet_root.join("node_modules");
    let is_link = std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink());
    if is_link {
        // A junction or a directory symbolic link is removed as a directory on Windows and as a
        // file elsewhere; neither removes what it points to.
        std::fs::remove_dir(&link)
            .or_else(|_| std::fs::remove_file(&link))
            .map_err(Error::io("remove", &link))?;
    }
    Ok(())
}

/// The key of the dependencies installed for the scratch fleet at `fleet_root`, by whichever
/// install made them (a store, or the fleet's own): the store's key ([`store_files`]: the
/// manifests an install reads, the kit's build and Node's version) and npm's record of the
/// packages it installed (`node_modules/.package-lock.json`), so that two installs from the same
/// manifests that resolved other versions differ. `None` when npm's record is not there.
///
/// # Errors
///
/// When a manifest or the kit's build cannot be read.
pub fn installed_key(
    fleet_root: &Path,
    toolchain: &NodeToolchain,
) -> Result<Option<String>, Error> {
    let (store, _) = store_files(fleet_root, toolchain)?;
    let Ok(installed) = std::fs::read(fleet_root.join("node_modules/.package-lock.json")) else {
        return Ok(None);
    };
    let mut key = Hasher::new();
    key.add("store", &store).add("installed", &installed);
    Ok(Some(key.hex()))
}

/// A store's files: each path relative to the store and its bytes.
type StoreFiles = Vec<(String, Vec<u8>)>;

/// The store's files and its key: the fleet's root manifest and `.npmrc`, the kit's manifest,
/// and each app package's manifest reduced to what an install reads, under a neutral name. The
/// key also covers the kit's build and Node's version.
fn store_files(
    fleet_root: &Path,
    toolchain: &NodeToolchain,
) -> Result<(String, StoreFiles), Error> {
    let mut files = Vec::new();
    for path in ["package.json", ".npmrc", "packages/kit/package.json"] {
        files.push((path.to_owned(), util::read(&fleet_root.join(path))?));
    }
    let apps = fleet_root.join("apps");
    let mut packages = Vec::new();
    if apps.is_dir() {
        // apps/<slug>/packages/<package>/package.json, nothing deeper.
        let keep = |path: &str, dir: bool| {
            let depth = path.matches('/').count();
            let name = path.rsplit('/').next().unwrap_or(path);
            if dir {
                return !name.starts_with('.')
                    && name != "node_modules"
                    && match depth {
                        0 | 2 => true,
                        1 => name == "packages",
                        _ => false,
                    };
            }
            depth == 3 && name == "package.json"
        };
        for file in util::files(&apps, &keep)? {
            let manifest: Value = util::read_json(&apps.join(&file))?;
            let package = file.split('/').nth(2).unwrap_or("app").to_owned();
            packages.push((package, manifest));
        }
    }
    packages.sort_by(|a, b| a.0.cmp(&b.0));
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for (package, manifest) in packages {
        let n = seen.entry(package.clone()).or_default();
        let dir = if *n == 0 {
            package.clone()
        } else {
            format!("{package}-{n}")
        };
        *n += 1;
        let mut reduced = Map::new();
        reduced.insert("name".into(), Value::from(format!("@rfm-deps/{dir}")));
        reduced.insert("private".into(), Value::Bool(true));
        reduced.insert("version".into(), Value::from("0.0.0"));
        for field in INSTALL_FIELDS {
            if let Some(value) = manifest.get(field) {
                reduced.insert(field.into(), value.clone());
            }
        }
        let mut bytes =
            serde_json::to_vec_pretty(&Value::Object(reduced)).map_err(|source| Error::Json {
                path: format!("{STORE_APP}/{dir}/package.json"),
                source,
            })?;
        bytes.push(b'\n');
        files.push((format!("{STORE_APP}/{dir}/package.json"), bytes));
    }
    let kit = fleet_root.join("packages/kit/dist");
    let mut key = Hasher::new();
    key.add("store", STORE_VERSION)
        .add("node", &toolchain.version);
    for (path, bytes) in &files {
        key.add(path, bytes);
    }
    key.add_files(&kit, &util::files(&kit, &|_, _| true)?)?;
    Ok((key.hex(), files))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fleet(root: &Path, app: &str, react: &str) {
        util::write(&root.join("package.json"), "{\"name\":\"fleet\"}\n").unwrap();
        util::write(&root.join(".npmrc"), fleet::NPMRC).unwrap();
        util::write(
            &root.join("packages/kit/package.json"),
            "{\"name\":\"kit\"}\n",
        )
        .unwrap();
        util::write(&root.join("packages/kit/dist/index.js"), "export {};\n").unwrap();
        let manifest = serde_json::json!({
            "name": format!("@{app}/frontend"),
            "scripts": { "build": format!("vite build # {app}") },
            "dependencies": { "react": react },
        });
        util::write_json(
            &root.join(format!("apps/{app}/packages/frontend/package.json")),
            &manifest,
        )
        .unwrap();
        util::write(
            &root.join(format!("apps/{app}/packages/frontend/src/main.tsx")),
            format!("// {app}\n"),
        )
        .unwrap();
    }

    fn toolchain() -> NodeToolchain {
        NodeToolchain {
            node: PathBuf::from("node"),
            npm_cli: PathBuf::from("npm-cli.js"),
            version: "24.0.0".to_owned(),
        }
    }

    #[test]
    fn apps_with_the_same_dependencies_share_a_store_and_any_other_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("c"),
        );
        fleet(&a, "sales", "19.3.1");
        fleet(&b, "hr", "19.3.1");
        fleet(&c, "kpi", "19.3.0");
        let (key_a, files_a) = store_files(&a, &toolchain()).unwrap();
        let (key_b, files_b) = store_files(&b, &toolchain()).unwrap();
        let (key_c, _) = store_files(&c, &toolchain()).unwrap();
        assert_eq!(
            key_a, key_b,
            "the app's name, scripts and source are not in the key"
        );
        assert_eq!(files_a, files_b);
        assert_ne!(key_a, key_c, "a different version is a different install");
        let app = files_a
            .iter()
            .find(|(path, _)| path.starts_with(STORE_APP))
            .unwrap();
        let text = String::from_utf8(app.1.clone()).unwrap();
        assert!(text.contains("@rfm-deps/frontend") && !text.contains("sales"));

        util::write(
            &a.join("packages/kit/dist/index.js"),
            "export const x = 1;\n",
        )
        .unwrap();
        let (changed, _) = store_files(&a, &toolchain()).unwrap();
        assert_ne!(changed, key_b, "the kit's build is in the key");
    }

    #[test]
    fn unlinking_removes_only_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("fleet");
        util::write(&real.join("node_modules/x/package.json"), "{}").unwrap();
        unlink(&real).unwrap();
        assert!(
            real.join("node_modules/x/package.json").is_file(),
            "a fleet's own install is not a link and stays"
        );
    }
}
