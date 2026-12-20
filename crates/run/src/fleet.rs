//! Fleets: the npm workspace an app is built in, and the fleet repository it lands in.
//!
//! Both have the layout of fleet v0 (`crates/run/fleet/`, see its README and AGENTS.md): the kit
//! under `packages/kit` and each app under `apps/<slug>`. In a fleet repository the root workspace
//! is `packages/*` and each app is an npm project of its own, with its own lockfile
//! (`apps/<slug>/package-lock.json`): landings of different apps touch different files and never
//! conflict. The run builds and gates the app in a *scratch* fleet under its output directory, one
//! workspace (`packages/*`, `apps/*/packages/*`, [`Scratch`]); landing copies the app's source into
//! a *checkout* of the fleet repository and commits it there on a branch, with the checkout's own
//! git identity.
//!
//! The kit reaches a fleet as a copy of what its package ships (`dist/`, the `src/` its maps point
//! to, and `package.json` without development dependencies or scripts) with `SOURCE.json`
//! recording the commit it was built from, until it is published to a registry.

use std::path::{Path, PathBuf};
use std::process::Command;

use rfm_ir::gates::ToolIdentity;
use rfm_validate::gates::toolchain::{NodeToolchain, SUPPORTED_NODE};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::git::Git;
use crate::{Error, land, util};

/// `.npmrc` of a fleet: exact versions, the engine enforced, no registry URL in the lockfile.
pub const NPMRC: &str =
    "save-exact=true\nengine-strict=true\nomit-lockfile-registry-resolved=true\n";

const INSTALL_STAMP: &str = "node_modules/.rfm-install-stamp";

/// The static files of fleet v0, by their path in the fleet.
const TEMPLATE: &[(&str, &str)] = &[
    (".gitattributes", include_str!("../fleet/gitattributes")),
    (".gitignore", include_str!("../fleet/gitignore")),
    (
        ".github/workflows/ci.yml",
        include_str!("../fleet/github/workflows/ci.yml"),
    ),
    (".node-version", "24\n"),
    (".npmrc", NPMRC),
    ("AGENTS.md", include_str!("../fleet/AGENTS.md")),
    ("README.md", include_str!("../fleet/README.md")),
    (
        "catalog/README.md",
        include_str!("../fleet/catalog/README.md"),
    ),
    (
        "eslint.config.js",
        include_str!("../fleet/eslint.config.js"),
    ),
    (
        "scripts/affected.mjs",
        include_str!("../fleet/scripts/affected.mjs"),
    ),
    (
        "scripts/conflicts.mjs",
        include_str!("../fleet/scripts/conflicts.mjs"),
    ),
    (
        "scripts/each.mjs",
        include_str!("../fleet/scripts/each.mjs"),
    ),
    ("tsconfig.json", include_str!("../fleet/tsconfig.json")),
];

/// The fleet's root manifest. The development dependencies are those of the fleet's own scripts,
/// pinned to the versions the generated apps use. The workspace is the shared packages only: each
/// app is installed from its own lockfile (`npm run ci:apps`, `scripts/each.mjs`).
fn manifest() -> serde_json::Value {
    json!({
        "name": "rayfin-migrate-fleet",
        "private": true,
        "type": "module",
        "workspaces": ["packages/*"],
        "engines": { "node": SUPPORTED_NODE },
        "scripts": {
            "ci:apps": "node scripts/each.mjs ci",
            "typecheck": "tsc -p tsconfig.json && node scripts/each.mjs typecheck",
            "lint": "eslint scripts eslint.config.js && node scripts/each.mjs lint",
            "test": "node scripts/each.mjs test",
            "build": "node scripts/each.mjs build"
        },
        "devDependencies": {
            "@eslint/js": "10.0.1",
            "@types/node": "24.10.1",
            "eslint": "10.16.0",
            "globals": "17.15.0",
            "typescript": "6.0.3"
        }
    })
}

/// Writes the fleet template's root files into `root` ([`template_files`]).
pub fn write_template(root: &Path) -> Result<(), Error> {
    for (path, bytes) in template_files()? {
        util::write(&util::join(root, &path), bytes)?;
    }
    Ok(())
}

/// The record of the template a fleet's shared files were last brought to, from the fleet's root.
pub const TEMPLATE_RECORD: &str = ".rayfin-migrate/template.json";

/// The branch, written by the tool only, whose commits hold the template's trees: the record's
/// baseline must stay reachable for the next upgrade to merge from it.
pub const TEMPLATE_BRANCH: &str = "generated/_fleet";

/// The file that lists a template upgrade's unresolved conflicts in shared files.
pub const SHARED_CONFLICTS_FILE: &str = ".rayfin-migrate/conflicts.json";

/// The fleet's shared files as this tool creates them, by path: the static files, the root
/// manifest and the catalog entry's JSON Schema. Not the lockfile (npm writes it), the library
/// copy (see [`write_kit`]), apps or catalog entries.
pub fn template_files() -> Result<Vec<(String, Vec<u8>)>, Error> {
    let json = |path: &str, value: &serde_json::Value| -> Result<Vec<u8>, Error> {
        let mut text = serde_json::to_string_pretty(value).map_err(|source| Error::Json {
            path: path.to_owned(),
            source,
        })?;
        text.push('\n');
        Ok(text.into_bytes())
    };
    let mut files: Vec<(String, Vec<u8>)> = TEMPLATE
        .iter()
        .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()))
        .collect();
    files.push((
        "package.json".to_owned(),
        json("package.json", &manifest())?,
    ));
    files.push((
        "catalog/schema.json".to_owned(),
        json(
            "catalog/schema.json",
            &rfm_ir::json_schema::<rfm_ir::catalog::CatalogEntry>(),
        )?,
    ));
    files.sort();
    Ok(files)
}

/// The tree of [`template_files`] in the repository of `git`: what a fleet's shared files are when
/// nobody changed them. Its id depends on the files only.
pub fn template_tree(git: &Git) -> Result<String, Error> {
    let mut blobs = Vec::new();
    for (path, bytes) in template_files()? {
        blobs.push((path, git.write_blob(&crate::git::normalize(bytes))?));
    }
    git.tree_from_blobs(&blobs)
}

/// What [`TEMPLATE_RECORD`] holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateRecord {
    /// What the file is, for a person who finds it.
    pub about: String,
    /// The record's format.
    pub version: u32,
    /// The tree of the template's files as the tool wrote them (kept on [`TEMPLATE_BRANCH`]): the
    /// base of the next upgrade's merge.
    pub baseline: String,
    /// The tool that wrote them.
    pub tool: ToolIdentity,
}

impl TemplateRecord {
    /// The record of `baseline`, written by `tool`.
    pub fn new(baseline: &str, tool: ToolIdentity) -> Self {
        Self {
            about: "The fleet template this fleet's shared files were last brought to by \
                    rayfin-migrate (`fleet upgrade`): the base of the next upgrade's three-way \
                    merge. Written by the tool; its tree is kept on the branch generated/_fleet."
                .to_owned(),
            version: 1,
            baseline: baseline.to_owned(),
            tool,
        }
    }

    /// The record's text.
    pub fn to_text(&self) -> Result<String, Error> {
        let mut text = serde_json::to_string_pretty(self).map_err(|source| Error::Json {
            path: TEMPLATE_RECORD.to_owned(),
            source,
        })?;
        text.push('\n');
        Ok(text)
    }
}

/// Commits `tree`, the template's files, on [`TEMPLATE_BRANCH`] (no commit when its tip already
/// holds it).
pub fn record_template(git: &Git, tree: &str, tool: &ToolIdentity) -> Result<(), Error> {
    let reference = format!("refs/heads/{TEMPLATE_BRANCH}");
    let tip = git.resolve(&reference)?;
    if let Some(tip) = &tip
        && git.resolve(&format!("{tip}^{{tree}}"))?.as_deref() == Some(tree)
    {
        return Ok(());
    }
    let message = format!(
        "Fleet template of rayfin-migrate {} at {}\n\nThe fleet's shared files as the tool creates \
         them: the base of the next `fleet upgrade`. Written by the tool only.\n\n{}: fleet\n",
        tool.version,
        tool.commit,
        crate::upgrade::TRAILER
    );
    let parents: Vec<&str> = tip.iter().map(String::as_str).collect();
    let commit = git.commit_tree(tree, &parents, &message)?;
    git.update_ref(&reference, &commit, tip.as_deref())
}

/// Writes a fresh copy of the kit's build into `root/packages/kit`.
pub fn write_kit(root: &Path, packages: &Path, commit: &str) -> Result<(), Error> {
    let kit = root.join("packages/kit");
    util::remove_dir(&kit)?;
    copy_kit(packages, &kit)?;
    let mut manifest: serde_json::Value = util::read_json(&packages.join("kit/package.json"))?;
    if let Some(object) = manifest.as_object_mut() {
        object.remove("devDependencies");
        object.remove("scripts");
    }
    let source = json!({
        "package": manifest.get("name").cloned().unwrap_or_default(),
        "version": manifest.get("version").cloned().unwrap_or_default(),
        "builtFrom": "rayfin-migrate, packages/kit",
        "commit": commit,
    });
    util::write_json(&kit.join("package.json"), &manifest)?;
    util::write_json(&kit.join("SOURCE.json"), &source)
}

/// Copies what the kit's package ships (its `files`): the build, and the sources its source maps
/// and declaration maps point to, without tests or what only tests read. A team debugging an app
/// steps into the library's TypeScript, and a test run resolves every map instead of warning about
/// each one.
pub fn copy_kit(packages: &Path, kit: &Path) -> Result<(), Error> {
    util::copy_dir(&packages.join("kit/dist"), &kit.join("dist"))?;
    let sources = util::files(&packages.join("kit/src"), &kit_source)?;
    util::copy_files(&packages.join("kit/src"), &kit.join("src"), &sources)
}

/// Whether a file of the kit's `src/` (relative path) ships with its build: not a test, nor what
/// only tests read.
pub(crate) fn kit_source(name: &str, dir: bool) -> bool {
    if dir {
        !name.ends_with("__snapshots__")
            && !name.ends_with("__tests__")
            && !name.ends_with("__fixtures__")
    } else {
        !(name.ends_with(".test.ts") || name.ends_with(".test.tsx"))
    }
}

/// Installs the npm project at `root` (a fleet's root workspace, or an app of a fleet,
/// `apps/<slug>`), unless its manifests are unchanged since the last install. Returns whether it
/// installed.
pub fn install(root: &Path, toolchain: &NodeToolchain) -> Result<bool, Error> {
    if installed(root)? {
        return Ok(false);
    }
    let stamp_path = root.join(INSTALL_STAMP);
    // A failed install must leave no stamp: if the manifests went back to what it records, a
    // half-done install would be taken for a finished one.
    util::remove_file(&stamp_path)?;
    // An app's copy of the library is installed as a package: npm does not copy it again when
    // only its build changed, so the stale copy goes first (the stamp holds the copy's source).
    if is_app_project(root) {
        util::remove_dir(&root.join("node_modules").join(crate::library::KIT))?;
    }
    npm(
        root,
        toolchain,
        &["install", "--no-audit", "--no-fund", "--prefer-offline"],
        "npm install",
    )?;
    check_lockfile(root)?;
    mark_installed(root)?;
    Ok(true)
}

/// Whether the npm project at `root` (the fleet's root workspace, or an app that is a project of
/// its own) is installed as its manifests and lockfile now say: an install (or `npm ci`)
/// finished since they last changed.
///
/// # Errors
///
/// When a manifest cannot be read.
pub fn installed(root: &Path) -> Result<bool, Error> {
    let stamp = manifests(root)?;
    Ok(root.join("node_modules").is_dir()
        && std::fs::read_to_string(root.join(INSTALL_STAMP)).is_ok_and(|old| old == stamp))
}

/// Installs the fleet's root workspace and the app `slug`, an npm project of its own (with
/// its own lockfile), unless the root's workspace holds the apps (a scratch fleet, or a fleet
/// not yet upgraded).
///
/// # Errors
///
/// When an install fails.
pub fn install_with_app(root: &Path, slug: &str, toolchain: &NodeToolchain) -> Result<(), Error> {
    install(root, toolchain)?;
    let app = root.join("apps").join(slug);
    if !workspaces_hold_apps(&util::read_text(&root.join("package.json")).unwrap_or_default())
        && app.join("package.json").is_file()
    {
        install(&app, toolchain)?;
    }
    Ok(())
}

/// Whether a root manifest's workspaces include the apps' packages.
pub(crate) fn workspaces_hold_apps(manifest: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(manifest)
        .ok()
        .and_then(|m| m.get("workspaces").and_then(|w| w.as_array()).cloned())
        .is_some_and(|w| {
            w.iter()
                .any(|p| p.as_str().is_some_and(|p| p.starts_with("apps/")))
        })
}

/// Records that the workspace is installed as its manifests and lockfile now say (after an install
/// made outside [install], such as `npm ci`).
pub fn mark_installed(root: &Path) -> Result<(), Error> {
    util::write(&root.join(INSTALL_STAMP), manifests(root)?)
}

/// [`mark_installed`] for the apps that are npm projects of their own and installed: `apps`, or
/// every app when it is empty.
///
/// # Errors
///
/// When a manifest cannot be read or the stamp written.
pub fn mark_apps_installed(root: &Path, apps: &[String]) -> Result<(), Error> {
    for dir in app_dirs(root, apps) {
        if is_app_project(&dir) && dir.join("node_modules").is_dir() {
            mark_installed(&dir)?;
        }
    }
    Ok(())
}

/// Whether `apps` (every app when it is empty) are npm projects of their own, each [`installed`]
/// as its manifests, its lockfile and the fleet's library copy now say: `npm run ci:apps` would
/// install the same trees again. False for a fleet whose root workspace holds the apps, and when
/// there is no app.
///
/// # Errors
///
/// When a manifest cannot be read.
pub fn apps_installed(root: &Path, apps: &[String]) -> Result<bool, Error> {
    if workspaces_hold_apps(&util::read_text(&root.join("package.json")).unwrap_or_default()) {
        return Ok(false);
    }
    let dirs: Vec<PathBuf> = app_dirs(root, apps)
        .into_iter()
        .filter(|dir| dir.join("package.json").is_file())
        .collect();
    if dirs.is_empty() {
        return Ok(false);
    }
    for dir in &dirs {
        if !is_app_project(dir) || !installed(dir)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The directories of `apps` under the fleet, or of every app when it is empty.
fn app_dirs(root: &Path, apps: &[String]) -> Vec<PathBuf> {
    if apps.is_empty() {
        let mut dirs: Vec<PathBuf> = match std::fs::read_dir(root.join("apps")) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect(),
            Err(_) => Vec::new(),
        };
        dirs.sort();
        dirs
    } else {
        apps.iter()
            .map(|slug| root.join("apps").join(slug))
            .collect()
    }
}

/// `git status --porcelain` in the checkout.
pub fn git_status(root: &Path) -> Result<String, Error> {
    Git::new(root).run(&["status", "--porcelain"])
}

/// Restores `path` in the checkout's working tree to its index: undoes changes to tracked files
/// and removes untracked ones that are not ignored.
pub fn restore(root: &Path, path: &str) -> Result<(), Error> {
    let git = Git::new(root);
    git.run(&["checkout", "--quiet", "--", path])?;
    git.run(&["clean", "--quiet", "-d", "--force", "--", path])
        .map(|_| ())
}

/// Runs npm in `root` with telemetry off and colors off.
pub fn npm(root: &Path, toolchain: &NodeToolchain, args: &[&str], what: &str) -> Result<(), Error> {
    let mut command = toolchain.npm(args);
    command
        .current_dir(root)
        .env("NO_COLOR", "1")
        .env("RAYFIN_TELEMETRY_OPTOUT", "1");
    util::run(&mut command, what).map(|_| ())
}

/// Fails when the lockfile records where a package was downloaded from (a `resolved` URL;
/// workspace links resolve to relative paths, which are fine).
pub fn check_lockfile(root: &Path) -> Result<(), Error> {
    let path = root.join("package-lock.json");
    if path.is_file() && records_registry_urls(&util::read_text(&path)?) {
        return Err(Error::Step(
            "package-lock.json records registry URLs (\"resolved\"); the fleet's .npmrc must set \
             omit-lockfile-registry-resolved"
                .to_owned(),
        ));
    }
    Ok(())
}

fn records_registry_urls(lockfile: &str) -> bool {
    lockfile.lines().any(|line| {
        line.trim_start()
            .strip_prefix("\"resolved\":")
            .is_some_and(|value| value.contains("://"))
    })
}

/// Whether `root` is an app of a fleet (`.../apps/<slug>`), an npm project of its own.
fn is_app_project(root: &Path) -> bool {
    root.parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "apps")
        && root.join("package.json").is_file()
}

/// Every workspace manifest and the lockfile, in path order: what an install depends on. For an
/// app of a fleet, also the manifest and source record of the fleet's library copy it installs.
/// The apps' manifests count for a root only when its workspace holds them (a scratch fleet).
fn manifests(root: &Path) -> Result<String, Error> {
    let apps = workspaces_hold_apps(
        &std::fs::read_to_string(root.join("package.json")).unwrap_or_default(),
    );
    let keep = |path: &str, dir: bool| {
        let depth = path.matches('/').count();
        if dir {
            let name = path.rsplit('/').next().unwrap_or(path);
            return !name.starts_with('.')
                && !matches!(name, "node_modules" | "src" | "dist")
                && depth < 4;
        }
        path == "package.json"
            || path == "package-lock.json"
            || (path.ends_with("/package.json")
                && (path.starts_with("packages/") || (apps && path.starts_with("apps/")))
                && depth <= 4)
    };
    let mut out = String::new();
    for file in util::files(root, &keep)? {
        out.push_str(&file);
        out.push('\n');
        out.push_str(&util::read_text(&root.join(&file))?);
    }
    if is_app_project(root) {
        let kit = root.join("../../packages/kit");
        for file in ["package.json", "SOURCE.json"] {
            if let Ok(text) = std::fs::read_to_string(kit.join(file)) {
                out.push_str("../../packages/kit/");
                out.push_str(file);
                out.push('\n');
                out.push_str(&text);
            }
        }
    }
    Ok(out)
}

/// Whether the root workspace of the fleet at `rev` holds the apps (`apps/*/packages/*`): a fleet
/// whose template predates one lockfile per app, which `fleet upgrade` brings forward.
///
/// # Errors
///
/// Git errors.
pub fn apps_in_root_workspace(git: &Git, rev: &str) -> Result<bool, Error> {
    let Some(bytes) = git.show(rev, "package.json")? else {
        return Ok(false);
    };
    Ok(workspaces_hold_apps(&String::from_utf8_lossy(&bytes)))
}

/// The scratch fleet of a run, where the app is generated, built, gated and deployed from.
pub struct Scratch {
    root: PathBuf,
}

impl Scratch {
    /// Writes fleet v0's files and a fresh copy of the kit into `root`, with one workspace over the
    /// kit and the apps: the app is built with the kit's build as it is, linked.
    pub fn create(root: &Path, packages: &Path, commit: &str) -> Result<Self, Error> {
        write_template(root)?;
        let mut manifest = manifest();
        manifest["workspaces"] = json!(["packages/*", "apps/*/packages/*"]);
        util::write_json(&root.join("package.json"), &manifest)?;
        write_kit(root, packages, commit)?;
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    /// The fleet's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory of an app.
    pub fn app_dir(&self, slug: &str) -> PathBuf {
        self.root.join("apps").join(slug)
    }

    /// Writes the app afresh with the assembler.
    pub fn assemble(
        &self,
        toolchain: &NodeToolchain,
        assembler: &Path,
        input: &Path,
        app: &Path,
    ) -> Result<(), Error> {
        util::remove_dir(app)?;
        let mut command = toolchain.script(assembler);
        command.arg(input).arg("--out").arg(app);
        util::run(&mut command, "the assembler").map(|_| ())
    }
}

/// Whether a file of an app (relative path) is its source, as committed: no dependency, build
/// output, deployment state or local environment file.
pub fn is_app_source(path: &str, dir: bool) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    if dir {
        return !matches!(
            name,
            "node_modules" | "dist" | "dist-fixture" | "dist-ssr" | "coverage" | ".vite" | ".temp"
        ) && name != ".agents";
    }
    if name.starts_with(".env") && name != ".env.example" {
        return false;
    }
    !(name.ends_with(".local")
        || name.ends_with(".tsbuildinfo")
        || name.ends_with(".log")
        || name.ends_with(".tmp")
        || matches!(
            name,
            ".deployments.json" | ".project.json" | ".lockfile.json" | "rayfin.config.json"
        )
        || path == "AGENTS.md")
}

/// The app's committed files that the scorecard does not cover: the scorecard is written last.
pub fn is_app_tree(path: &str, dir: bool) -> bool {
    is_app_source(path, dir) && !path.starts_with("migration/scorecard.")
}

/// A checkout of the fleet repository.
pub struct Checkout {
    root: PathBuf,
}

impl Checkout {
    /// Opens the checkout at `root`, creating fleet v0 there (one commit on `main`) when the
    /// directory is absent or empty. Returns the checkout and whether it was created.
    pub fn open_or_create(
        root: &Path,
        packages: &Path,
        commit: &str,
        toolchain: &NodeToolchain,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(Self, bool), Error> {
        let checkout = Self {
            root: root.to_path_buf(),
        };
        if root.join(".git").exists() {
            return Ok((checkout, false));
        }
        let empty = std::fs::read_dir(root).map_or(true, |mut e| e.next().is_none());
        if !empty {
            return Err(Error::Usage(format!(
                "the fleet directory {} is neither a git checkout nor empty",
                root.display()
            )));
        }
        progress("fleet: creating fleet v0");
        write_template(root)?;
        write_kit(root, packages, commit)?;
        install(root, toolchain)?;
        checkout.git(&["init", "--quiet", "--initial-branch=main"])?;
        let git = Git::new(root);
        let tool = ToolIdentity {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            commit: commit.to_owned(),
        };
        let tree = template_tree(&git)?;
        util::write(
            &root.join(TEMPLATE_RECORD),
            TemplateRecord::new(&tree, tool.clone()).to_text()?,
        )?;
        checkout.git(&["add", "--all"])?;
        let message = root.join(".git").join("RFM_COMMIT_MESSAGE");
        util::write(
            &message,
            "Fleet v0\n\nThe npm workspace for apps migrated by rayfin-migrate: root manifest and \
             lockfile, Node version, compiler and lint settings, CI, AGENTS.md and README, and the \
             kit's build under packages/kit.\n",
        )?;
        checkout.commit(&message)?;
        record_template(&git, &tree, &tool)?;
        Ok((checkout, true))
    }

    /// The checkout's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Runs git in the checkout and returns its standard output, trimmed.
    pub fn git(&self, args: &[&str]) -> Result<String, Error> {
        let mut command = Command::new("git");
        command.arg("-C").arg(&self.root).args(args);
        command.env("GIT_TERMINAL_PROMPT", "0");
        let output = util::run(&mut command, &format!("git {}", args.join(" ")))?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn commit(&self, message: &Path) -> Result<(), Error> {
        let message = message.to_string_lossy().into_owned();
        self.git(&["commit", "--quiet", "--no-verify", "--file", &message])
            .map(|_| ())
    }

    /// Lands the app on `migrate/<slug>` (see [`crate::land`]), installing the app (its own
    /// lockfile) with `toolchain`. The scorecard is written by
    /// [`Checkout::commit_landing`].
    pub fn land(
        &self,
        request: land::Request<'_>,
        toolchain: &NodeToolchain,
    ) -> Result<land::Landed, Error> {
        land::land(&self.root, request, &mut |root| {
            install(root, toolchain).map(|_| ())
        })
    }

    /// Writes the scorecard into the app and commits everything staged on the branch: the app's
    /// commit, after the library's when the landing updated it. Returns the commit.
    pub fn commit_landing(
        &self,
        slug: &str,
        scorecard_json: &str,
        scorecard_html: &str,
        message: &Path,
    ) -> Result<String, Error> {
        let dir = self.root.join("apps").join(slug).join("migration");
        util::write(&dir.join("scorecard.json"), scorecard_json)?;
        util::write(&dir.join("scorecard.html"), scorecard_html)?;
        self.git(&["add", "--all"])?;
        self.commit(message)?;
        self.git(&["rev-parse", "HEAD"])
    }
    /// Overwrites an app's catalog entry in the checkout (staged by the next commit).
    pub fn write_entry(&self, slug: &str, yaml: &str) -> Result<(), Error> {
        util::write(
            &self.root.join("catalog").join(format!("{slug}.yaml")),
            yaml,
        )
    }
    /// Undoes uncommitted changes to tracked files and removes untracked ones (not ignored ones).
    pub fn discard(&self) -> Result<(), Error> {
        self.git(&["checkout", "--quiet", "--", "."])?;
        self.git(&["clean", "--quiet", "-d", "--force"]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registry_urls_count_as_resolved() {
        assert!(!records_registry_urls(
            "{\n  \"resolved\": \"packages/kit\",\n}"
        ));
        assert!(records_registry_urls(
            "{\n  \"resolved\": \"https://example.com/a.tgz\",\n}"
        ));
    }

    #[test]
    fn app_source_leaves_out_builds_dependencies_and_deployment_state() {
        for (path, dir) in [
            ("packages/frontend/node_modules", true),
            ("packages/frontend/dist", true),
            ("packages/frontend/dist-fixture", true),
            ("packages/frontend/.env.local", false),
            ("rayfin/.env", false),
            ("rayfin/.deployments.json", false),
            ("AGENTS.md", false),
            (".agents", true),
        ] {
            assert!(!is_app_source(path, dir), "{path}");
        }
        for path in [
            "rayfin/.env.example",
            "rayfin/rayfin.yml",
            "packages/frontend/src/App.tsx",
            "migration/source-map.json",
            "packages/frontend/README.md",
        ] {
            assert!(is_app_source(path, false), "{path}");
        }
        assert!(is_app_source("migration/scorecard.json", false));
        assert!(!is_app_tree("migration/scorecard.json", false));
    }

    #[test]
    fn an_app_counts_as_installed_while_its_manifests_lock_and_library_copy_are_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let write = |path: &str, text: &str| util::write(&root.join(path), text).unwrap();
        write("package.json", r#"{"workspaces":["packages/*"]}"#);
        write("packages/kit/package.json", r#"{"name":"kit"}"#);
        write("packages/kit/SOURCE.json", r#"{"commit":"a"}"#);
        for app in ["a", "b"] {
            write(&format!("apps/{app}/package.json"), r#"{"name":"x"}"#);
            write(&format!("apps/{app}/package-lock.json"), "{}");
        }
        let a = vec!["a".to_owned()];
        assert!(!apps_installed(root, &a).unwrap(), "never installed");
        std::fs::create_dir_all(root.join("apps/a/node_modules")).unwrap();
        mark_apps_installed(root, &a).unwrap();
        assert!(apps_installed(root, &a).unwrap());
        assert!(!apps_installed(root, &[]).unwrap(), "b is not installed");

        write("apps/a/package-lock.json", "{ }");
        assert!(!apps_installed(root, &a).unwrap(), "its lockfile changed");
        mark_apps_installed(root, &a).unwrap();
        write("packages/kit/SOURCE.json", r#"{"commit":"b"}"#);
        assert!(
            !apps_installed(root, &a).unwrap(),
            "the library copy changed"
        );
        mark_apps_installed(root, &a).unwrap();
        assert!(apps_installed(root, &a).unwrap());

        // A root workspace that holds the apps installs them itself.
        write(
            "package.json",
            r#"{"workspaces":["packages/*","apps/*/packages/*"]}"#,
        );
        assert!(!apps_installed(root, &a).unwrap());
    }

    #[test]
    fn the_template_holds_no_registry_url_and_no_dotfile_in_this_repository() {
        let root = tempfile::tempdir().unwrap();
        write_template(root.path()).unwrap();
        for file in util::files(root.path(), &|_, _| true).unwrap() {
            let text = std::fs::read_to_string(root.path().join(&file)).unwrap();
            assert!(
                !text.contains("registry=") && !text.contains("registry."),
                "{file}"
            );
            assert!(!text.contains('\r'), "{file}");
        }
        let manifest: serde_json::Value =
            util::read_json(&root.path().join("package.json")).unwrap();
        assert_eq!(manifest["workspaces"], json!(["packages/*"]));
        assert!(root.path().join(".github/workflows/ci.yml").is_file());
        assert!(root.path().join(".npmrc").is_file());
    }

    #[test]
    fn the_kit_copy_records_its_source_without_development_dependencies() {
        let packages = tempfile::tempdir().unwrap();
        util::write(&packages.path().join("kit/dist/index.js"), "export {};\n").unwrap();
        util::write(
            &packages.path().join("kit/src/grammar/a.tsx"),
            "export {};\n",
        )
        .unwrap();
        util::write(&packages.path().join("kit/src/grammar/a.test.tsx"), "").unwrap();
        util::write(
            &packages
                .path()
                .join("kit/src/grammar/__snapshots__/a.test.tsx.snap"),
            "",
        )
        .unwrap();
        util::write(
            &packages
                .path()
                .join("kit/src/dax/__fixtures__/conformance.json"),
            "{}",
        )
        .unwrap();
        util::write(
            &packages.path().join("kit/package.json"),
            r#"{"name":"@rayfin-migrate/kit","version":"0.0.0","scripts":{"build":"tsc"},"dependencies":{"vega":"6.4.0"},"devDependencies":{"vitest":"5.1.2"}}"#,
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        write_kit(root.path(), packages.path(), "abc123").unwrap();
        let kit: serde_json::Value =
            util::read_json(&root.path().join("packages/kit/package.json")).unwrap();
        assert!(kit.get("devDependencies").is_none() && kit.get("scripts").is_none());
        let source: serde_json::Value =
            util::read_json(&root.path().join("packages/kit/SOURCE.json")).unwrap();
        assert_eq!(source["commit"], "abc123");
        assert_eq!(source["package"], "@rayfin-migrate/kit");
        let shipped = util::files(&root.path().join("packages/kit"), &|_, _| true).unwrap();
        assert_eq!(
            shipped,
            [
                "SOURCE.json",
                "dist/index.js",
                "package.json",
                "src/grammar/a.tsx"
            ]
        );
    }
}
