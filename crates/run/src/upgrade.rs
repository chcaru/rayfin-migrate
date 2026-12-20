//! Upgrading a fleet's shared files to the template of the current tool (architecture, section
//! 10): `rayfin-migrate fleet upgrade <checkout>`.
//!
//! A fleet's shared files (root manifest, workflow, compiler and lint settings, scripts, AGENTS.md
//! and README, the catalog's schema: [`fleet::template_files`]) are created by the tool and then
//! belong to the fleet: its team may change them. A newer tool's template is brought in the way a
//! new output of an app is: merged three ways, file by file.
//!
//! - **Base**: the template the fleet's files were last brought to. The fleet records its tree in
//!   [`fleet::TEMPLATE_RECORD`] and keeps it reachable on [`fleet::TEMPLATE_BRANCH`]. A fleet
//!   created before the record (fleet v0) has its first commit instead, which the tool made and
//!   nobody edited: its tree, without apps, catalog entries, the library copy and the lockfile, is
//!   the template it was created from. `--base <rev>` overrides both.
//! - **One side**: the fleet's files on `main`. **The other**: the current template.
//! - Lines nobody changed take the new template; a team's change the template did not touch is
//!   kept; where both changed the same lines the file holds conflict markers and is listed in
//!   [`fleet::SHARED_CONFLICTS_FILE`], which fails the fleet's checks until resolved. The root
//!   manifest is merged by key when its lines conflict, so that an added dependency next to a
//!   changed version is not a conflict.
//! - The catalog is migrated in the same commit: entries of an earlier format are rewritten in the
//!   current one, saying what the earlier format did not record.
//! - The library copy, when it differs, is updated in a commit of its own before the template's:
//!   running the upgrade is the consent `--update-library` gives a landing, and the pull request
//!   lists every app it affects.
//!
//! The upgrade is a branch, [`BRANCH`], cut from `main`, for a pull request. Run again with
//! nothing new, it changes nothing: before the merge it keeps the branch's commits; after it, it
//! finds nothing to do.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use rfm_ir::catalog::{StoredEntry, parse_entry};
use rfm_ir::gates::{ConflictKind, LibraryChange, MergeConflict, ToolIdentity};
use rfm_validate::gates::toolchain::NodeToolchain;
use serde::Serialize;
use serde_json::json;

use crate::fleet::{self, TemplateRecord};
use crate::git::Git;
use crate::library::{self, Library};
use crate::{Error, land, regen, util};

/// The trailer that marks a commit as the tool's on [`BRANCH`] and [`fleet::TEMPLATE_BRANCH`].
pub const TRAILER: &str = "Rayfin-Migrate-Upgrade";

/// The pull request branch of an upgrade.
pub const BRANCH: &str = "upgrade/fleet";

/// How the first commit of a fleet created by fleet v0 (before the template record) begins.
const V0_MESSAGE: &str = "Fleet v0\n\nThe npm workspace for apps migrated by rayfin-migrate";

/// The operator's choices.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The revision (commit or tree) whose shared files were the tool's untouched template, for a
    /// fleet whose record is missing or wrong.
    pub base: Option<String>,
    /// Leave the component library copy as it is.
    pub keep_library: bool,
}

/// What to upgrade to.
pub struct Request<'a> {
    /// This repository's built TypeScript packages, for the library copy.
    pub packages: &'a Path,
    /// The tool.
    pub tool: ToolIdentity,
    /// The operator's choices.
    pub options: &'a Options,
}

/// What an upgrade did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Upgrade {
    /// The branch.
    pub branch: String,
    /// What became of the branch.
    pub outcome: Outcome,
    /// `main`, the branch's start.
    pub main: String,
    /// The branch's tip, when there is something to merge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip: Option<String>,
    /// The commits this run made, in order.
    pub commits: Vec<String>,
    /// The template's base and target.
    pub template: TemplateChange,
    /// Every shared file of the base or the new template, and what the merge did to it.
    pub files: Vec<FileChange>,
    /// The shared files left with conflicts.
    pub conflicts: Vec<MergeConflict>,
    /// The catalog entries upgraded to the current format.
    pub catalog: Vec<CatalogUpgrade>,
    /// The library copy.
    pub library: LibraryChange,
    /// The fleet's apps.
    pub apps: Vec<String>,
    /// Notes for the operator.
    pub notes: Vec<String>,
    /// Seconds per step.
    pub seconds: BTreeMap<String, f64>,
    /// The fleet's checks over every app, when run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
}

/// What became of [`BRANCH`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// `main` already holds the current template, catalog and library: no branch.
    UpToDate,
    /// The branch was created.
    Created,
    /// The branch already held this upgrade: its commits are kept.
    Kept,
    /// The branch was cut again from `main` with a different upgrade.
    Updated,
}

/// Where the merge's base came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BaseSource {
    /// The fleet's template record.
    Record,
    /// `--base`.
    Option,
    /// The fleet's first commit, made by fleet v0 before the record existed.
    FirstCommit,
}

/// The template's base and target.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateChange {
    /// The base's tree.
    pub base: String,
    /// Where it came from.
    pub base_from: BaseSource,
    /// The commit it was read from, for `--base` and the first commit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    /// The current template's tree, recorded as the next base.
    pub to: String,
}

/// A shared file and what the merge did to it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    /// The file, from the fleet's root.
    pub path: String,
    /// What happened.
    pub change: Change,
}

/// What the merge did to a shared file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Change {
    /// The fleet already has the new template's version.
    Unchanged,
    /// Nobody changed it since the base: the new template's version.
    Updated,
    /// New in the template.
    Added,
    /// No longer in the template, and nobody changed it: removed.
    Removed,
    /// Changed by the fleet's team, not by the template: kept.
    Kept,
    /// Changed by both, in different places: merged.
    Merged,
    /// Changed by both in the same place: conflict markers, listed.
    Conflict,
}

/// A catalog entry upgraded to the current format.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogUpgrade {
    /// The file, from the fleet's root.
    pub file: String,
    /// The format it was in.
    pub from_version: u32,
    /// What that format did not record.
    pub missing: Vec<String>,
}

/// One of the fleet's checks after an upgrade.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// The check: `conflicts`, `typecheck`, `lint`, `test` or `build`.
    pub name: String,
    /// Whether it passed.
    pub passed: bool,
    /// Seconds it took.
    pub seconds: f64,
    /// The end of its output, when it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// Brings the shared files of the fleet checkout at `root` to the current template on [`BRANCH`],
/// leaving the branch checked out when there is anything to merge (else `main`). `install` updates
/// the workspace and its lockfile.
///
/// # Errors
///
/// When the checkout is not clean, has no `main`, the branch holds commits the tool did not make,
/// or the base cannot be found.
pub fn upgrade(
    root: &Path,
    request: &Request<'_>,
    install: &mut dyn FnMut(&Path) -> Result<(), Error>,
) -> Result<Upgrade, Error> {
    let git = Git::new(root);
    git.check_version()?;
    if !git.run(&["status", "--porcelain"])?.is_empty() {
        return Err(Error::Usage(format!(
            "the fleet checkout {} has uncommitted changes: commit or discard them first",
            root.display()
        )));
    }
    let main = git
        .resolve("refs/heads/main")?
        .ok_or_else(|| Error::Usage("the fleet checkout has no `main` branch".to_owned()))?;
    let old_tip = git.resolve(&format!("refs/heads/{BRANCH}"))?;
    // A person's commit on the branch (a resolved conflict) is never discarded. After a squash
    // merge it is not reachable from `main`, so the refusal waits until it is known whether there
    // is anything to write: when `main` already holds the template, there is not.
    let mut foreign = match old_tip {
        Some(_) => land::refuse_foreign_commits(&git, BRANCH, &format!("{TRAILER}: fleet")).err(),
        None => None,
    };
    let mut seconds = BTreeMap::new();
    let mut notes = Vec::new();

    // The merge of the shared files.
    let started = Instant::now();
    let new = fleet::template_tree(&git)?;
    let (base, base_from, base_commit) = base(&git, &main, request.options)?;
    let base_files = files_of(&git, &base)?;
    let new_files = files_of(&git, &new)?;
    let union: BTreeSet<&String> = base_files.keys().chain(new_files.keys()).collect();
    let main_tree = tree_of(&git, &main)?;
    let main_files: BTreeMap<String, String> = files_of(&git, &main_tree)?
        .into_iter()
        .filter(|(path, _)| union.contains(path))
        .collect();
    let ours = git.tree_from_blobs(&pairs(&main_files))?;
    let mut merged = regen::merge_trees(&git, &base, &ours, &new)?;
    let mut structural = BTreeSet::new();
    if let Some(at) = merged
        .conflicts
        .iter()
        .position(|c| c.path == "package.json" && c.kind == ConflictKind::Content)
        && let Some(bytes) = merge_manifest(&git, &base_files, &main_files, &new_files)?
    {
        let blob = git.write_blob(&bytes)?;
        merged.tree = git.edit_tree(&merged.tree, &[("package.json".to_owned(), Some(blob))])?;
        merged.conflicts.remove(at);
        structural.insert("package.json".to_owned());
    }
    let result = files_of(&git, &merged.tree)?;
    let conflicted: BTreeSet<&str> = merged.conflicts.iter().map(|c| c.path.as_str()).collect();
    let mut files = Vec::new();
    let mut edits = Vec::new();
    for path in &union {
        let (b, o, t) = (
            base_files.get(*path),
            main_files.get(*path),
            new_files.get(*path),
        );
        let change = if conflicted.contains(path.as_str()) {
            Change::Conflict
        } else if o == t {
            Change::Unchanged
        } else if o == b {
            match (b, t) {
                (None, _) => Change::Added,
                (_, None) => Change::Removed,
                _ => Change::Updated,
            }
        } else if t == b {
            Change::Kept
        } else if structural.contains(path.as_str()) || result.get(*path) != o {
            Change::Merged
        } else {
            Change::Kept
        };
        files.push(FileChange {
            path: (*path).clone(),
            change,
        });
        if result.get(*path) != o {
            edits.push(((*path).clone(), result.get(*path).cloned()));
        }
    }
    seconds.insert("merge".to_owned(), util::seconds(started));

    // The library copy. A fleet on the registry has none: an app moves to a new version when it
    // is migrated again, with its gates, never here.
    let apps = apps_on(&git, &main)?;
    let mut library = match Library::at(&git, &main)? {
        Library::Copy => {
            land::library_change(&git, &main, "", request.packages, &request.tool.commit)?
        }
        Library::Registry(config) => {
            let version = library::tool_version(request.packages)?;
            let behind: Vec<String> = library::pins(&git, &main)?
                .into_iter()
                .filter(|(_, spec)| {
                    library::compare(library::version_of(spec), &version)
                        == Some(std::cmp::Ordering::Less)
                })
                .map(|(slug, spec)| format!("{slug} ({})", library::version_of(&spec)))
                .collect();
            if !behind.is_empty() {
                notes.push(format!(
                    "the fleet reads {} from its registry and this tool's library is {version}; \
                     apps on an older version: {}. Each moves when it is migrated again, with \
                     its gates (`fleet affected --library` names the ones a change touches).",
                    config.package,
                    behind.join(", ")
                ));
            }
            LibraryChange {
                changed: false,
                from: None,
                to: request.tool.commit.clone(),
                affected: Vec::new(),
            }
        }
    };
    if library.changed && request.options.keep_library {
        notes.push(format!(
            "the component library copy (built from {}) differs from this tool's ({}): kept, as \
             --keep-library asks",
            library.from.as_deref().unwrap_or("an unrecorded commit"),
            library.to
        ));
        library.changed = false;
        library.affected.clear();
    }
    if (base_from != BaseSource::Record || base != new || library.changed)
        && let Some(error) = foreign.take()
    {
        return Err(error);
    }

    // The branch.
    git.run(&["checkout", "--quiet", "-B", BRANCH, &main])?;
    let mut commits = Vec::new();
    if library.changed {
        let started = Instant::now();
        fleet::write_kit(root, request.packages, &request.tool.commit)?;
        install(root)?;
        git.run(&["add", "--all", "--", "packages/kit"])?;
        if root.join("package-lock.json").is_file() {
            git.run(&["add", "--", "package-lock.json"])?;
        }
        commits.push(commit(&git, &library_message(&library))?);
        seconds.insert("library".to_owned(), util::seconds(started));
    }

    // The template, the catalog, the record.
    let started = Instant::now();
    let head = tree_of(&git, "HEAD")?;
    let catalog = migrate_catalog(&git, &head, &mut edits, &mut notes)?;
    let record = match git.show("HEAD", fleet::TEMPLATE_RECORD)? {
        Some(bytes) => serde_json::from_slice::<TemplateRecord>(&bytes).ok(),
        None => None,
    };
    if record.as_ref().is_none_or(|r| r.baseline != new) {
        let text = TemplateRecord::new(&new, request.tool.clone()).to_text()?;
        edits.push((
            fleet::TEMPLATE_RECORD.to_owned(),
            Some(git.write_blob(text.as_bytes())?),
        ));
    }
    if !merged.conflicts.is_empty() {
        let bytes = conflicts_file(&base, &new, &merged.conflicts)?;
        edits.push((
            fleet::SHARED_CONFLICTS_FILE.to_owned(),
            Some(git.write_blob(&bytes)?),
        ));
    }
    let next = git.edit_tree(&head, &edits)?;
    if next != head {
        git.run(&["read-tree", "-u", "-m", "HEAD", &next])?;
    }
    seconds.insert("write".to_owned(), util::seconds(started));
    let started = Instant::now();
    let manifest = util::read(&root.join("package.json"))?;
    if serde_json::from_slice::<serde_json::Value>(&manifest).is_ok() {
        install(root)?;
        install_apps(&git, &main, &apps, &manifest, install)?;
    } else {
        notes.push(
            "package.json holds conflict markers: the workspace was not installed and the \
             lockfile not updated. Resolve it, then run `npm install` and commit the lockfile."
                .to_owned(),
        );
    }
    seconds.insert("install".to_owned(), util::seconds(started));
    git.run(&["add", "--all"])?;
    if !git.succeeds(&["diff", "--cached", "--quiet", "HEAD"])? {
        let message = template_message(
            &request.tool,
            &files,
            &merged.conflicts,
            &catalog,
            base_from,
        );
        commits.push(commit(&git, &message)?);
    }
    fleet::record_template(&git, &new, &request.tool)?;

    // What became of the branch.
    let tip_tree = tree_of(&git, "HEAD")?;
    let outcome = if tip_tree == main_tree {
        git.run(&["checkout", "--quiet", "main"])?;
        match &old_tip {
            Some(tip) => git.run(&["branch", "--quiet", "--force", BRANCH, tip])?,
            None => git.run(&["branch", "--quiet", "-D", BRANCH])?,
        };
        commits.clear();
        if foreign.take().is_some() {
            notes.push(format!(
                "{BRANCH} holds commits rayfin-migrate did not make, and main already holds the \
                 template: the branch was left as it is (delete it once its pull request is \
                 merged)"
            ));
        }
        Outcome::UpToDate
    } else if let Some(error) = foreign.take() {
        git.run(&["checkout", "--quiet", "main"])?;
        if let Some(tip) = &old_tip {
            git.run(&["branch", "--quiet", "--force", BRANCH, tip])?;
        }
        return Err(error);
    } else {
        match &old_tip {
            Some(tip) if tree_of(&git, tip)? == tip_tree => {
                git.run(&["reset", "--quiet", "--hard", tip])?;
                commits.clear();
                Outcome::Kept
            }
            Some(_) => Outcome::Updated,
            None => Outcome::Created,
        }
    };
    let tip = (outcome != Outcome::UpToDate)
        .then(|| git.run(&["rev-parse", "HEAD"]))
        .transpose()?;
    Ok(Upgrade {
        branch: BRANCH.to_owned(),
        outcome,
        main,
        tip,
        commits,
        template: TemplateChange {
            base,
            base_from,
            base_commit,
            to: new,
        },
        files,
        conflicts: merged.conflicts,
        catalog,
        library,
        apps,
        notes,
        seconds,
        checks: Vec::new(),
    })
}

/// The fleet's checks over every app, as CI runs them on a change to shared files: unresolved
/// conflicts, then typecheck, lint, test and build. The workspace must be installed.
pub fn checks(root: &Path, toolchain: &NodeToolchain) -> Vec<Check> {
    let mut out = Vec::new();
    let started = Instant::now();
    let check = match regen::unresolved(root, &[]) {
        Ok(found) if found.is_empty() => (true, None),
        Ok(found) => (false, Some(found.join("\n"))),
        Err(error) => (false, Some(error.to_string())),
    };
    out.push(Check {
        name: "conflicts".to_owned(),
        passed: check.0,
        seconds: util::seconds(started),
        output: check.1,
    });
    for script in ["typecheck", "lint", "test", "build"] {
        let started = Instant::now();
        let result = fleet::npm(
            root,
            toolchain,
            &["run", script],
            &format!("npm run {script}"),
        );
        out.push(Check {
            name: script.to_owned(),
            passed: result.is_ok(),
            seconds: util::seconds(started),
            output: result.err().map(|e| e.to_string()),
        });
    }
    out
}

/// The merge's base: the record's, `--base`'s, or the fleet's first commit's.
fn base(
    git: &Git,
    main: &str,
    options: &Options,
) -> Result<(String, BaseSource, Option<String>), Error> {
    if let Some(rev) = &options.base {
        let tree = git
            .resolve(&format!("{rev}^{{tree}}"))?
            .ok_or_else(|| Error::Usage(format!("--base {rev} names no commit or tree here")))?;
        let commit = git.resolve(&format!("{rev}^{{commit}}"))?;
        return Ok((shared(git, &tree)?, BaseSource::Option, commit));
    }
    if let Some(bytes) = git.show(main, fleet::TEMPLATE_RECORD)? {
        let record: TemplateRecord = serde_json::from_slice(&bytes).map_err(|e| {
            Error::Usage(format!(
                "{} on main cannot be read ({e}): pass --base <rev> naming the commit whose shared \
                 files were the tool's untouched template",
                fleet::TEMPLATE_RECORD
            ))
        })?;
        if !git.has_tree(&record.baseline)? {
            let branch = fleet::TEMPLATE_BRANCH;
            return Err(Error::Usage(format!(
                "the template this fleet was last brought to (tree {}, recorded in {} on main) is \
                 not in this checkout, so the team's changes to shared files cannot be told from \
                 the tool's. Fetch the tool's branch first: `git fetch origin {branch}:{branch}`",
                record.baseline,
                fleet::TEMPLATE_RECORD
            )));
        }
        return Ok((record.baseline, BaseSource::Record, None));
    }
    let roots = git.run(&["rev-list", "--max-parents=0", main])?;
    let mut found = Vec::new();
    for root in roots.lines().filter(|l| !l.is_empty()) {
        let message = git.run(&["log", "-1", "--format=%B", root])?;
        if message.starts_with(V0_MESSAGE) {
            found.push(root.to_owned());
        }
    }
    match found.as_slice() {
        [root] => {
            let tree = tree_of(git, root)?;
            Ok((
                shared(git, &tree)?,
                BaseSource::FirstCommit,
                Some(root.clone()),
            ))
        }
        _ => Err(Error::Usage(format!(
            "the fleet has no template record ({}) and its history has {} first commit(s) made by \
             fleet v0, so the template it was created from is not known: pass --base <rev> naming \
             the commit whose shared files were the tool's untouched template",
            fleet::TEMPLATE_RECORD,
            found.len()
        ))),
    }
}

/// The shared files of a fleet's tree: without apps, catalog entries, packages, the lockfile and
/// the tool's records.
fn shared(git: &Git, tree: &str) -> Result<String, Error> {
    let files: BTreeMap<String, String> = files_of(git, tree)?
        .into_iter()
        .filter(|(path, _)| is_shared(path))
        .collect();
    git.tree_from_blobs(&pairs(&files))
}

fn is_shared(path: &str) -> bool {
    let entry = path
        .strip_prefix("catalog/")
        .is_some_and(|name| !name.contains('/') && name.ends_with(".yaml"));
    !(path.starts_with("apps/")
        || path.starts_with("packages/")
        || path.starts_with("node_modules/")
        || path.starts_with(".rayfin-migrate/")
        || path == "package-lock.json"
        || entry)
}

/// The files of a tree, by path, to their blob ids.
fn files_of(git: &Git, tree: &str) -> Result<BTreeMap<String, String>, Error> {
    Ok(git
        .ls_tree(tree, true)?
        .into_iter()
        .filter(|e| e.kind == "blob")
        .map(|e| (e.name, e.oid))
        .collect())
}

fn pairs(files: &BTreeMap<String, String>) -> Vec<(String, String)> {
    files.iter().map(|(p, o)| (p.clone(), o.clone())).collect()
}

fn tree_of(git: &Git, rev: &str) -> Result<String, Error> {
    git.resolve(&format!("{rev}^{{tree}}"))?
        .ok_or_else(|| Error::Step(format!("{rev} has no tree")))
}

/// The apps on `main`.
fn apps_on(git: &Git, main: &str) -> Result<Vec<String>, Error> {
    Ok(match git.tree_at(main, "apps")? {
        Some(apps) => git
            .ls_tree(&apps, false)?
            .into_iter()
            .filter(|e| e.kind == "tree")
            .map(|e| e.name)
            .collect(),
        None => Vec::new(),
    })
}

/// Rewrites the catalog entries of `tree` that are of an earlier format, adding the edits.
fn migrate_catalog(
    git: &Git,
    tree: &str,
    edits: &mut Vec<(String, Option<String>)>,
    notes: &mut Vec<String>,
) -> Result<Vec<CatalogUpgrade>, Error> {
    let mut out = Vec::new();
    let Some(catalog) = git.tree_at(tree, "catalog")? else {
        return Ok(out);
    };
    let items: Vec<_> = git
        .ls_tree(&catalog, false)?
        .into_iter()
        .filter(|item| item.kind == "blob" && item.name.ends_with(".yaml"))
        .collect();
    // One git reads every entry and one writes the upgraded ones: the cost of a process per
    // entry would grow with the fleet.
    let ids: Vec<String> = items.iter().map(|item| item.oid.clone()).collect();
    let mut written = Vec::new();
    for (item, bytes) in items.iter().zip(git.blobs(&ids)?) {
        let file = format!("catalog/{}", item.name);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        match parse_entry(&text) {
            Ok(StoredEntry::Current(_)) => {}
            Ok(StoredEntry::Older(entry)) => {
                let upgraded = entry.upgraded.clone().unwrap_or(rfm_ir::catalog::Upgraded {
                    from_version: 0,
                    missing: Vec::new(),
                });
                let yaml = entry.to_yaml().map_err(|e| Error::Step(e.to_string()))?;
                written.push(yaml.into_bytes());
                out.push(CatalogUpgrade {
                    file,
                    from_version: upgraded.from_version,
                    missing: upgraded.missing,
                });
            }
            Err(error) => notes.push(format!("{file} cannot be read, left as it is: {error}")),
        }
    }
    for (upgrade, blob) in out.iter().zip(git.write_blobs(&written)?) {
        edits.push((upgrade.file.clone(), Some(blob)));
    }
    Ok(out)
}

/// The root manifest merged by key (see [`merge_json`]), when its text merge conflicts: `None`
/// when the same key was changed both ways.
fn merge_manifest(
    git: &Git,
    base: &BTreeMap<String, String>,
    ours: &BTreeMap<String, String>,
    theirs: &BTreeMap<String, String>,
) -> Result<Option<Vec<u8>>, Error> {
    let read = |files: &BTreeMap<String, String>| -> Result<Option<(Vec<u8>, Json)>, Error> {
        let Some(oid) = files.get("package.json") else {
            return Ok(None);
        };
        let bytes = git.blob(oid)?;
        Ok(serde_json::from_slice::<Json>(&bytes)
            .ok()
            .map(|j| (bytes, j)))
    };
    let (Some((ours_bytes, o)), Some((theirs_bytes, t))) = (read(ours)?, read(theirs)?) else {
        return Ok(None);
    };
    let b = read(base)?.map(|(_, j)| j);
    let Ok(Some(merged)) = merge_json(b.as_ref(), Some(&o), Some(&t)) else {
        return Ok(None);
    };
    if same(Some(&merged), Some(&o)) {
        return Ok(Some(ours_bytes));
    }
    if same(Some(&merged), Some(&t)) {
        return Ok(Some(theirs_bytes));
    }
    let mut text = serde_json::to_string_pretty(&merged).map_err(|source| Error::Json {
        path: "package.json".to_owned(),
        source,
    })?;
    text.push('\n');
    Ok(Some(text.into_bytes()))
}

/// JSON that keeps the order of object keys, so that a merged manifest reads like its sides.
#[derive(Debug, Clone)]
enum Json {
    Object(Vec<(String, Json)>),
    Array(Vec<Json>),
    Scalar(serde_json::Value),
}

impl Json {
    fn value(&self) -> serde_json::Value {
        match self {
            Self::Object(entries) => serde_json::Value::Object(
                entries
                    .iter()
                    .map(|(k, v)| (k.clone(), v.value()))
                    .collect(),
            ),
            Self::Array(items) => serde_json::Value::Array(items.iter().map(Self::value).collect()),
            Self::Scalar(value) => value.clone(),
        }
    }

    fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl Serialize for Json {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{SerializeMap as _, SerializeSeq as _};
        match self {
            Self::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
            Self::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Scalar(value) => value.serialize(serializer),
        }
    }
}

impl<'de> serde::Deserialize<'de> for Json {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Json;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Json, E> {
                Ok(Json::Scalar(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Json, E> {
                Ok(Json::Scalar(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Json, E> {
                Ok(Json::Scalar(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Json, E> {
                Ok(Json::Scalar(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> Result<Json, E> {
                Ok(Json::Scalar(v.into()))
            }
            fn visit_string<E>(self, v: String) -> Result<Json, E> {
                Ok(Json::Scalar(v.into()))
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Scalar(serde_json::Value::Null))
            }
            fn visit_none<E>(self) -> Result<Json, E> {
                Ok(Json::Scalar(serde_json::Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::Array(items))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut entries: Vec<(String, Json)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Json>()? {
                    entries.retain(|(k, _)| *k != key);
                    entries.push((key, value));
                }
                Ok(Json::Object(entries))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

fn same(a: Option<&Json>, b: Option<&Json>) -> bool {
    a.map(Json::value) == b.map(Json::value)
}

/// Merges JSON three ways by object key, recursively; arrays and other values are taken whole
/// from the side that changed them. `Err` when both changed the same value differently. Keys keep
/// `ours`' order; keys only `theirs` has follow, in its order.
fn merge_json(
    base: Option<&Json>,
    ours: Option<&Json>,
    theirs: Option<&Json>,
) -> Result<Option<Json>, ()> {
    if same(ours, theirs) || same(base, theirs) {
        return Ok(ours.cloned());
    }
    if same(base, ours) {
        return Ok(theirs.cloned());
    }
    let (Some(Json::Object(o)), Some(Json::Object(t))) = (ours, theirs) else {
        return Err(());
    };
    let b = match base {
        None => None,
        Some(Json::Object(_)) => base,
        Some(_) => return Err(()),
    };
    let mut keys: Vec<&String> = o.iter().map(|(k, _)| k).collect();
    keys.extend(
        t.iter()
            .map(|(k, _)| k)
            .filter(|k| !o.iter().any(|(ok, _)| ok == *k)),
    );
    let mut entries = Vec::new();
    for key in keys {
        let value = merge_json(
            b.and_then(|b| b.get(key)),
            ours.and_then(|o| o.get(key)),
            theirs.and_then(|t| t.get(key)),
        )?;
        if let Some(value) = value {
            entries.push((key.clone(), value));
        }
    }
    Ok(Some(Json::Object(entries)))
}

/// The text of [`fleet::SHARED_CONFLICTS_FILE`].
fn conflicts_file(base: &str, new: &str, conflicts: &[MergeConflict]) -> Result<Vec<u8>, Error> {
    let value = json!({
        "about": "Shared files where the fleet's own changes and the new fleet template conflict. \
                  Resolve each file (remove the conflict markers, keeping what is right), then \
                  delete this file. The fleet's checks fail while it exists.",
        "base": base,
        "template": new,
        "conflicts": conflicts,
    });
    let mut text = serde_json::to_string_pretty(&value).map_err(|source| Error::Json {
        path: fleet::SHARED_CONFLICTS_FILE.to_owned(),
        source,
    })?;
    text.push('\n');
    Ok(text.into_bytes())
}

fn commit(git: &Git, message: &str) -> Result<String, Error> {
    git.run_with(
        &["commit", "--quiet", "--no-verify", "-F", "-"],
        Some(message.as_bytes()),
        &[],
    )?;
    git.run(&["rev-parse", "HEAD"])
}

/// Makes each app an npm project of its own once the root's workspace no longer holds the apps
/// (the template of one lockfile per app): the app's kit dependency and `.npmrc` are the tool's,
/// and an app is installed (its lockfile written) when either changed, when it has no lockfile,
/// or when the library copy's manifest changed. Each app's install is its own, once.
fn install_apps(
    git: &Git,
    main: &str,
    apps: &[String],
    manifest: &[u8],
    install: &mut dyn FnMut(&Path) -> Result<(), Error>,
) -> Result<(), Error> {
    if fleet::workspaces_hold_apps(&String::from_utf8_lossy(manifest)) {
        return Ok(());
    }
    let root = git.root();
    let mode = Library::at(git, main)?;
    let kit = "packages/kit/package.json";
    let kit_changed =
        git.show(main, kit)?.as_deref() != std::fs::read(root.join(kit)).ok().as_deref();
    for slug in apps {
        let dir = root.join("apps").join(slug);
        if !dir.join("package.json").is_file() {
            continue;
        }
        // On the registry, an app moves to a new version only when it is migrated again.
        let changed = match &mode {
            Library::Copy => library::pin_app_dir(&dir, &mode, "")?,
            Library::Registry(_) => library::write_app_npmrc(&dir, &mode)?,
        };
        if changed || kit_changed || !dir.join(library::APP_LOCKFILE).is_file() {
            install(&dir)?;
        }
    }
    Ok(())
}
fn library_message(library: &LibraryChange) -> String {
    let affected = if library.affected.is_empty() {
        "No app uses it yet.".to_owned()
    } else {
        format!(
            "Apps that use it: {}. The fleet's checks (typecheck, lint, test, build) cover all of \
             them on this branch; their render gates (G4b, G4a) were not re-run: migrate an app \
             again to re-gate it with this library.",
            library.affected.join(", ")
        )
    };
    format!(
        "Update the component library to rayfin-migrate {}\n\nThe copy under packages/kit, built \
         from {} before. {affected}\n\n{TRAILER}: fleet\n",
        library.to,
        library.from.as_deref().unwrap_or("an unrecorded commit"),
    )
}

fn template_message(
    tool: &ToolIdentity,
    files: &[FileChange],
    conflicts: &[MergeConflict],
    catalog: &[CatalogUpgrade],
    base_from: BaseSource,
) -> String {
    let count = |change: Change| files.iter().filter(|f| f.change == change).count();
    let base = match base_from {
        BaseSource::Record => "the template recorded in .rayfin-migrate/template.json",
        BaseSource::Option => "the template named by --base",
        BaseSource::FirstCommit => "the template of the fleet's first commit (fleet v0)",
    };
    let mut body = format!(
        "Merged three ways from {base}: {} updated, {} added, {} removed, {} kept as the fleet \
         changed them, {} merged, {} in conflict.",
        count(Change::Updated),
        count(Change::Added),
        count(Change::Removed),
        count(Change::Kept),
        count(Change::Merged),
        conflicts.len()
    );
    if !conflicts.is_empty() {
        body.push_str(&format!(
            " Conflicts are marked in the files and listed in {}; the fleet's checks fail until \
             they are resolved.",
            fleet::SHARED_CONFLICTS_FILE
        ));
    }
    if !catalog.is_empty() {
        body.push_str(&format!(
            "\n\nCatalog: {} entries upgraded to format {}.",
            catalog.len(),
            rfm_ir::catalog::CATALOG_VERSION
        ));
    }
    format!(
        "Upgrade the fleet template to rayfin-migrate {} at {}\n\n{body}\n\n{TRAILER}: fleet\n",
        tool.version, tool.commit
    )
}

/// The pull request's text for an upgrade.
pub fn pull_request(upgrade: &Upgrade, tool: &ToolIdentity) -> String {
    let mut out = format!(
        "# Upgrade the fleet to rayfin-migrate {}\n\nThe fleet's shared files brought to what \
         rayfin-migrate {} (`{}`) creates, merged three ways with this fleet's own changes to \
         them.\n\n",
        tool.version, tool.version, tool.commit
    );
    let base = match upgrade.template.base_from {
        BaseSource::Record => format!(
            "the template recorded in `{}` (tree `{}`)",
            fleet::TEMPLATE_RECORD,
            upgrade.template.base
        ),
        BaseSource::Option => format!(
            "the shared files of `{}` (tree `{}`), named with `--base`",
            upgrade.template.base_commit.as_deref().unwrap_or("--base"),
            upgrade.template.base
        ),
        BaseSource::FirstCommit => format!(
            "the fleet's first commit `{}`, made by fleet v0 before fleets recorded their \
             template: its shared files (tree `{}`) are the template the fleet was created from",
            upgrade.template.base_commit.as_deref().unwrap_or_default(),
            upgrade.template.base
        ),
    };
    out.push_str(&format!(
        "**Base of the merge:** {base}. The new template is tree `{}`, recorded in `{}` and kept \
         on the branch `{}` for the next upgrade.\n\n",
        upgrade.template.to,
        fleet::TEMPLATE_RECORD,
        fleet::TEMPLATE_BRANCH
    ));
    out.push_str("## Shared files\n\n| File | Change |\n|---|---|\n");
    for file in upgrade
        .files
        .iter()
        .filter(|f| f.change != Change::Unchanged)
    {
        let change = match file.change {
            Change::Unchanged => "unchanged",
            Change::Updated => "updated to the new template",
            Change::Added => "added by the new template",
            Change::Removed => "removed: no longer in the template",
            Change::Kept => "kept: changed by this fleet, not by the template",
            Change::Merged => "merged: changed by this fleet and by the template",
            Change::Conflict => "**conflict**",
        };
        out.push_str(&format!("| `{}` | {change} |\n", file.path));
    }
    let unchanged = upgrade
        .files
        .iter()
        .filter(|f| f.change == Change::Unchanged)
        .count();
    out.push_str(&format!(
        "\n{unchanged} other shared files are already as the new template has them.\n\n"
    ));
    if !upgrade.conflicts.is_empty() {
        out.push_str(&format!(
            "## Conflicts to resolve\n\nThis fleet and the new template changed the same lines \
             of these files. Each holds conflict markers; resolve it, then delete `{}`. The \
             fleet's checks and CI fail until then.\n\n",
            fleet::SHARED_CONFLICTS_FILE
        ));
        for conflict in &upgrade.conflicts {
            out.push_str(&format!(
                "- `{}` ({})\n",
                conflict.path,
                conflict.kind.as_str()
            ));
        }
        out.push('\n');
    }
    out.push_str("## Component library\n\n");
    if upgrade.library.changed {
        out.push_str(&format!(
            "`packages/kit` is updated from {} to `{}` in a commit of its own. ",
            upgrade
                .library
                .from
                .as_deref()
                .map_or("an unrecorded commit".to_owned(), |f| format!("`{f}`")),
            upgrade.library.to
        ));
        if upgrade.library.affected.is_empty() {
            out.push_str("No app uses it yet.\n\n");
        } else {
            out.push_str(&format!(
                "It affects every app: {}. The fleet's checks on this branch (typecheck, lint, \
                 test, build) cover all of them, and CI runs them over every app since shared \
                 files changed. Their render gates (G4b and G4a against Tableau) were **not** \
                 re-run: migrate an app again with this tool to re-gate it.\n\n",
                upgrade
                    .library
                    .affected
                    .iter()
                    .map(|a| format!("`{a}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    } else {
        out.push_str("Unchanged.\n\n");
    }
    out.push_str("## Catalog\n\n");
    if upgrade.catalog.is_empty() && upgrade.apps.is_empty() {
        out.push_str("No app has landed on `main` yet: there is no entry to upgrade.\n\n");
    } else if upgrade.catalog.is_empty() {
        out.push_str("Every entry is already in the current format.\n\n");
    } else {
        out.push_str(&format!(
            "Entries upgraded to format {}. What the earlier format did not record is listed in \
             each entry's `upgraded.missing` and is filled in when the workbook is migrated \
             again.\n\n| Entry | From format | Not recorded by it |\n|---|---|---|\n",
            rfm_ir::catalog::CATALOG_VERSION
        ));
        for entry in &upgrade.catalog {
            out.push_str(&format!(
                "| `{}` | {} | {} |\n",
                entry.file,
                entry.from_version,
                entry
                    .missing
                    .iter()
                    .map(|m| format!("`{m}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        out.push('\n');
    }
    if !upgrade.checks.is_empty() {
        out.push_str("## Fleet checks, every app\n\n| Check | Result |\n|---|---|\n");
        for check in &upgrade.checks {
            out.push_str(&format!(
                "| {} | {} |\n",
                check.name,
                if check.passed { "pass" } else { "**fail**" }
            ));
        }
        out.push('\n');
    }
    if !upgrade.notes.is_empty() {
        out.push_str("## Notes\n\n");
        for note in &upgrade.notes {
            out.push_str(&format!("- {note}\n"));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> Json {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_manifest_merges_by_key_and_keeps_the_order_of_main() {
        let base = json(r#"{"name":"f","scripts":{"a":"1"},"devDependencies":{"x":"1"}}"#);
        let ours =
            json(r#"{"name":"f","scripts":{"a":"1"},"devDependencies":{"x":"1","y":"2"},"z":1}"#);
        let theirs =
            json(r#"{"name":"f","scripts":{"a":"2","b":"3"},"devDependencies":{"x":"3"}}"#);
        let merged = merge_json(Some(&base), Some(&ours), Some(&theirs))
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_string(&merged).unwrap(),
            r#"{"name":"f","scripts":{"a":"2","b":"3"},"devDependencies":{"x":"3","y":"2"},"z":1}"#
        );
        let clash = json(r#"{"name":"f","scripts":{"a":"9"},"devDependencies":{"x":"1"}}"#);
        assert!(merge_json(Some(&base), Some(&clash), Some(&theirs)).is_err());
    }

    #[test]
    fn shared_files_leave_out_apps_entries_and_the_library() {
        for path in [
            "apps/a/x.ts",
            "packages/kit/dist/index.js",
            "package-lock.json",
            "catalog/a.yaml",
            ".rayfin-migrate/template.json",
        ] {
            assert!(!is_shared(path), "{path}");
        }
        for path in [
            "package.json",
            "catalog/README.md",
            ".github/workflows/ci.yml",
        ] {
            assert!(is_shared(path), "{path}");
        }
    }
}
