//! Landing an app in a fleet checkout (architecture, section 10).
//!
//! 1. The tool's untouched output for the app becomes a commit on `generated/<slug>`, a branch
//!    only the tool writes; the commit's tree holds exactly the app's generated files (the
//!    scorecard left out) and its id, the *baseline*, is recorded in the catalog entry.
//! 2. `migrate/<slug>` is cut from the current `main`.
//! 3. When the component library copy the app was built with differs from the fleet's, it is
//!    updated in a commit of its own, before the app's; when other apps use the library this
//!    needs the operator's consent ([`LandOptions::update_library`]). A fleet on the registry
//!    ([`crate::library`]) has no copy: the app pins the version it was built with, and a version
//!    older than the one the app on `main` pins is refused.
//! 4. The app: on its first generation, the output as is. On a regeneration, the output merged
//!    three ways with the app on `main`, from the baseline in the catalog entry on `main` (see
//!    [`crate::regen`]); conflicts are left in the files, listed in
//!    `migration/conflicts.json` and reported.
//! 5. The catalog entry, with the new baseline.
//!
//! The baseline is read from the catalog on `main`, not from branch ancestry, so regeneration
//! works the same after a squash merge, a merge commit, repairs made on the pull request branch
//! before it merged, or the branch's deletion.

use std::path::Path;

use rfm_ir::catalog::{
    CatalogEntry, GateRef, LibraryIdentity, LifecycleState, MergeMethod, MergeRecord, StoredEntry,
    parse_entry,
};
use rfm_ir::gates::{CheckScope, LibraryChange, MergeConflict, Regeneration};
use serde_json::{Value, json};

use crate::fleet;
use crate::git::{EMPTY_TREE, Git};
use crate::library::{self, Library};
use crate::regen::{self, TOOL_DIR};
use crate::{Error, accepted, util};

/// The trailer that marks a commit as the tool's on a `migrate/` branch.
pub const TRAILER: &str = "Rayfin-Migrate-Landing";

/// The file that lists a regeneration's unresolved conflicts, inside the app.
pub const CONFLICTS_FILE: &str = "migration/conflicts.json";

/// Choices of the operator for a landing.
#[derive(Debug, Clone, Default)]
pub struct LandOptions {
    /// Update the fleet's copy of the component library even when other apps use it.
    pub update_library: bool,
    /// The revision whose `apps/<slug>` was the tool's untouched output, for an app whose
    /// catalog entry records no baseline (landed by fleet v0).
    pub baseline: Option<String>,
}

/// What to land.
pub struct Request<'a> {
    /// The app's slug.
    pub slug: &'a str,
    /// The generated app's directory.
    pub app: &'a Path,
    /// This repository's built TypeScript packages, for the kit.
    pub packages: &'a Path,
    /// The tool commit the kit was built from.
    pub kit_commit: &'a str,
    /// The catalog entry; landing sets its baseline, merge and (when hand edits were merged or
    /// conflicts remain) its state.
    pub entry: CatalogEntry,
    /// Scrubs local paths and identifiers from text written to the fleet.
    pub clean: &'a dyn Fn(&str) -> String,
    /// The operator's choices.
    pub options: &'a LandOptions,
}

/// What a landing did.
#[derive(Debug, Clone)]
pub struct Landed {
    /// The branch.
    pub branch: String,
    /// Whether the branch changed (anything but the scorecard): a commit is to be made.
    pub changed: bool,
    /// Whether there is nothing to land: `main` already holds this output.
    pub nothing: bool,
    /// The branch's commit kept when nothing changed.
    pub kept: Option<String>,
    /// How the output was combined with `main`.
    pub regeneration: Regeneration,
    /// The library copy.
    pub library: LibraryChange,
    /// The apps the fleet's checks are to cover.
    pub scope: CheckScope,
    /// The catalog entry as landed.
    pub entry: CatalogEntry,
    /// The app's entry on the `main` the app was landed on: the gates it evaluated are required
    /// of this run ([`crate::catalog::conclude`]).
    pub previous: Option<CatalogEntry>,
    /// Notes for the operator.
    pub notes: Vec<String>,
}

/// The branch of the tool's untouched output for an app.
pub fn generated_branch(slug: &str) -> String {
    format!("generated/{slug}")
}

/// The pull request branch of an app.
pub fn migrate_branch(slug: &str) -> String {
    format!("migrate/{slug}")
}

/// Lands the app on `migrate/<slug>` in the checkout at `root`, leaving the branch checked out
/// with everything staged but the scorecard, for the caller to commit. `install` installs an npm
/// project of the fleet (the root workspace, or an app, `apps/<slug>`) and updates its lockfile.
pub fn land(
    root: &Path,
    request: Request<'_>,
    install: &mut dyn FnMut(&Path) -> Result<(), Error>,
) -> Result<Landed, Error> {
    let git = Git::new(root);
    git.check_version()?;
    let slug = request.slug;
    if !git.run(&["status", "--porcelain"])?.is_empty() {
        return Err(Error::Usage(format!(
            "the fleet checkout {} has uncommitted changes: commit or discard them first \
             (after an interrupted landing, `git reset --hard` and `git clean -d --force` \
             on its migrate/ branch)",
            root.display()
        )));
    }
    let main = git
        .resolve("refs/heads/main")?
        .ok_or_else(|| Error::Usage("the fleet checkout has no `main` branch".to_owned()))?;
    let branch = migrate_branch(slug);
    let old_tip = git.resolve(&format!("refs/heads/{branch}"))?;
    if old_tip.is_some() {
        refuse_foreign_commits(&git, &branch, &format!("{TRAILER}: {slug}"))?;
    }
    let app_path = format!("apps/{slug}");
    let catalog_path = format!("catalog/{slug}.yaml");
    let mut notes = Vec::new();

    // The new output, recorded on generated/<slug>.
    let files = util::files(request.app, &fleet::is_app_tree)?;
    if files.iter().any(|f| f == accepted::FILE) {
        return Err(Error::Step(format!(
            "the generated app contains {}: accepted deviations are written by people on main, \
             never by the tool",
            accepted::FILE
        )));
    }
    // The library: the app's kit dependency is the build it was gated with, as the fleet takes it
    // (a copy, or a pinned version of the published package).
    let library_mode = Library::at(&git, &main)?;
    let version = library::tool_version(request.packages)?;
    if fleet::apps_in_root_workspace(&git, &main)? {
        return Err(Error::Usage(
            "the fleet's root workspace holds the apps (apps/*/packages/*), one lockfile for \
             every app, which every landing would change: run `rayfin-migrate fleet upgrade` \
             and merge its pull request first (each app gets a lockfile of its own)"
                .to_owned(),
        ));
    }
    let pin = |tree: &str| library::pin_app(&git, tree, &library_mode, &version);
    let generated = pin(&git.tree_from_files(request.app, &without_lockfile(&files))?)?;

    // What is on main.
    let stored = match git.show(&main, &catalog_path)? {
        Some(bytes) => Some(
            parse_entry(&String::from_utf8_lossy(&bytes))
                .map_err(|e| Error::Usage(format!("{catalog_path} on main cannot be read: {e}")))?,
        ),
        None => None,
    };
    if let Some(old) = stored.as_ref().map(StoredEntry::entry)
        && old.state == LifecycleState::Retired
    {
        return Err(Error::Usage(format!(
            "{catalog_path} on main says the app is retired: it is not migrated again"
        )));
    }
    let on_main = git.tree_at(&main, &app_path)?;
    if let (Library::Registry(_), Some(tree)) = (&library_mode, &on_main) {
        refuse_downgrade(&git, tree, &version, &app_path)?;
    }
    let (method, base) = baseline(
        &git,
        slug,
        stored.as_ref(),
        on_main.as_deref(),
        request.options,
    )?;
    // The pin is the tool's on every side, so that it never conflicts with itself.
    let on_main_pinned = on_main.as_deref().map(pin).transpose()?;
    let base_pinned = base.as_deref().map(pin).transpose()?;
    let (tree, conflicts) = match (&on_main_pinned, method) {
        (Some(edited), MergeMethod::ThreeWay | MergeMethod::TwoWay) => {
            if method == MergeMethod::TwoWay {
                notes.push(format!(
                    "{catalog_path} on main records no baseline (an app landed by fleet v0): \
                     merged two ways, from an empty base. Lines that differ between main and the \
                     new output are conflicts; pass --baseline <commit> naming the commit whose \
                     {app_path} was the tool's untouched output for a three-way merge."
                ));
            }
            let merged = regen::merge(&git, base_pinned.as_deref(), edited, &generated)?;
            (merged.tree, merged.conflicts)
        }
        _ => {
            if method == MergeMethod::First && request.options.baseline.is_some() {
                notes.push(format!(
                    "--baseline is not used: {app_path} is not on main, so this is a first \
                     generation and the tool's output lands as is"
                ));
            }
            (generated.clone(), Vec::new())
        }
    };
    // The accepted deviations are main's, always: whatever the merge made of the rest.
    let tree = git.graft(
        &tree,
        on_main.as_deref().unwrap_or(EMPTY_TREE),
        accepted::FILE,
    )?;
    // The app's lockfile is npm's: neither the tool's output nor a hand edit.
    let own = |t: &str| -> Result<String, Error> {
        let t = git.without(&git.without(t, TOOL_DIR)?, accepted::FILE)?;
        git.without(&t, library::APP_LOCKFILE)
    };
    let (own_tree, own_generated) = (own(&tree)?, own(&generated)?);
    let hand_edits = own_tree != own_generated;
    let changed_by_hand = if hand_edits {
        changed_files(&git, &own_generated, &own_tree)?
    } else {
        Vec::new()
    };
    let previous = match method {
        MergeMethod::ThreeWay => base.clone(),
        _ => None,
    };
    let tree = if conflicts.is_empty() {
        tree
    } else {
        let blob = git.write_blob(&conflicts_file(
            &generated,
            previous.as_deref(),
            &conflicts,
        )?)?;
        git.edit_tree(&tree, &[(CONFLICTS_FILE.to_owned(), Some(blob))])?
    };

    // The catalog entry.
    let mut entry = request.entry;
    if let Library::Registry(config) = &library_mode {
        entry.generation.library = Some(LibraryIdentity {
            package: config.package.clone(),
            version: version.clone(),
            commit: request.kit_commit.to_owned(),
        });
    }
    entry.generation.baseline = Some(generated.clone());
    entry.generation.merge = Some(MergeRecord {
        method,
        previous_baseline: previous.clone(),
    });
    // The tool's output is the baseline again: the app on main is what the last landing made of
    // it, so its record stands (and an unchanged migration lands nothing).
    if previous.as_deref() == Some(generated.as_str())
        && let Some(old) = stored.as_ref().map(StoredEntry::entry)
        && old.generation.merge.is_some()
    {
        entry.generation.merge.clone_from(&old.generation.merge);
    }
    if entry.state == LifecycleState::Validated && (hand_edits || !conflicts.is_empty()) {
        entry.state = LifecycleState::Generated;
    }
    // A pass that did not evaluate a gate an earlier run of this app evaluated is not a pass.
    entry.settle(stored.as_ref().map(StoredEntry::entry));
    if !entry.not_evaluated.is_empty() {
        notes.push(format!(
            "this run did not evaluate {}: the entry says `verdict: notFullyEvaluated`, not \
             `pass` (a gate every entry needs, or one an earlier run of this app evaluated)",
            entry
                .not_evaluated
                .iter()
                .map(GateRef::label)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(old) = stored.as_ref().map(StoredEntry::entry)
        && old.state > LifecycleState::Validated
    {
        // Set by people (review, deployment, ownership): not the tool's to take back.
        notes.push(format!(
            "{catalog_path} on main says `{}`, set outside the tool: kept",
            serde_json::to_value(old.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default()
        ));
        entry.state = old.state;
    }
    let catalog = (request.clean)(&entry.to_yaml().map_err(|e| Error::Step(e.to_string()))?);

    // The library copy. A fleet on the registry has none: each app pins its own version.
    let library = match &library_mode {
        Library::Copy => library_change(&git, &main, slug, request.packages, request.kit_commit)?,
        Library::Registry(_) => LibraryChange {
            changed: false,
            from: None,
            to: request.kit_commit.to_owned(),
            affected: Vec::new(),
        },
    };
    if library.changed && !library.affected.is_empty() && !request.options.update_library {
        return Err(Error::Usage(format!(
            "the fleet's component library (packages/kit, built from {}) differs from the one \
             this app was built and gated with ({}), and other apps use it: {}. Landing would \
             change the library under them without re-gating them. Pass --update-library to \
             update it in a commit of its own (the pull request lists the apps it affects), or \
             migrate this app with the rayfin-migrate commit the fleet's library was built from.",
            library.from.as_deref().unwrap_or("an unrecorded commit"),
            library.to,
            library.affected.join(", ")
        )));
    }

    // The branch.
    record_generated(&git, slug, &generated, &entry)?;
    git.run(&["checkout", "--quiet", "-B", &branch, &main])?;
    if library.changed {
        let manifest_before = git.show(&main, "packages/kit/package.json")?;
        fleet::write_kit(root, request.packages, request.kit_commit)?;
        install(root)?;
        git.run(&["add", "--all", "--", "packages/kit"])?;
        if root.join("package-lock.json").is_file() {
            git.run(&["add", "--", "package-lock.json"])?;
        }
        // Each app's lockfile records the copy's manifest and dependencies: when they change,
        // every app is installed again. A change to the build alone leaves the lockfiles as they
        // are.
        let manifest_after = util::read(&root.join("packages/kit/package.json"))?;
        if !same_manifest(manifest_before.as_deref(), &manifest_after) {
            for other in &library.affected {
                let dir = format!("apps/{other}");
                install(&root.join(&dir))?;
                let lock = format!("{dir}/{}", library::APP_LOCKFILE);
                if root.join(&lock).is_file() {
                    git.run(&["add", "--", &lock])?;
                }
            }
        }
        let message = library_message(&library, slug);
        git.run_with(
            &["commit", "--quiet", "--no-verify", "-F", "-"],
            Some(message.as_bytes()),
            &[],
        )?;
    }
    if on_main.is_some() {
        git.run(&["rm", "-r", "--quiet", "--ignore-unmatch", "--", &app_path])?;
    }
    let prefix = format!("--prefix={app_path}/");
    git.run(&["read-tree", &prefix, "-u", &tree])?;
    util::write(&util::join(root, &catalog_path), &catalog)?;
    // The app is an npm project of its own: its install writes its lockfile, which no other
    // landing touches.
    let app_dir = root.join(&app_path);
    install(&app_dir)?;
    if let Library::Registry(config) = &library_mode
        && app_dir.join("node_modules").is_dir()
    {
        let what = format!("{}@{version}", config.package);
        let installed = library::installed(root, slug).ok_or_else(|| {
            Error::Step(format!(
                "{what} is not installed after the install: is it published, and can this \
                 machine read it (a token with read:packages for its registry)?"
            ))
        })?;
        library::verify_installed(&git, &installed, request.packages, &what)?;
    }
    git.run(&["add", "--all"])?;

    let exclude = format!(":(exclude,glob){app_path}/migration/scorecard.*");
    let differs = |rev: &str| -> Result<bool, Error> {
        Ok(!git.succeeds(&["diff", "--cached", "--quiet", rev, "--", ".", &exclude])?)
    };
    let nothing = !differs(&main)?;
    let (changed, kept) = if nothing {
        match &old_tip {
            Some(tip) => git.run(&["reset", "--quiet", "--hard", tip])?,
            None => {
                git.run(&["reset", "--quiet", "--hard"])?;
                git.run(&["checkout", "--quiet", "main"])?;
                git.run(&["branch", "--quiet", "-D", &branch])?;
                String::new()
            }
        };
        notes.push(format!(
            "main already holds this output for {app_path}: nothing to land"
        ));
        (false, old_tip.clone())
    } else {
        match &old_tip {
            Some(tip) if !differs(tip)? => {
                git.run(&["reset", "--quiet", "--hard", tip])?;
                (false, Some(tip.clone()))
            }
            _ => (true, None),
        }
    };
    let scope = if nothing {
        CheckScope::App {
            app: slug.to_owned(),
        }
    } else {
        scope(&git, &main, slug, library.changed)?
    };
    Ok(Landed {
        branch,
        changed,
        nothing,
        kept,
        regeneration: Regeneration {
            method,
            baseline: generated,
            previous_baseline: previous,
            hand_edits,
            changed_by_hand,
            conflicts,
        },
        library,
        scope,
        entry,
        previous: stored.map(StoredEntry::into_entry),
        notes,
    })
}

/// The files that differ between two trees of an app, relative to the app, but the tool's own
/// `migration/`.
pub(crate) fn changed_files(git: &Git, from: &str, to: &str) -> Result<Vec<String>, Error> {
    let out = git.run(&[
        "diff-tree",
        "-r",
        "--no-renames",
        "--name-only",
        "-z",
        from,
        to,
    ])?;
    let prefix = format!("{TOOL_DIR}/");
    let mut files: Vec<String> = out
        .split('\0')
        .filter(|p| !p.is_empty() && !p.starts_with(&prefix))
        .map(str::to_owned)
        .collect();
    files.sort();
    Ok(files)
}

/// Refuses to re-cut `branch` (`migrate/<slug>`, `upgrade/fleet`) when it holds commits that are
/// not the tool's, which carry `trailer` (repairs not yet merged): they would be lost.
pub(crate) fn refuse_foreign_commits(git: &Git, branch: &str, trailer: &str) -> Result<(), Error> {
    let log = git.run(&[
        "log",
        "--format=%h %s%x1f%B%x1e",
        &format!("main..{branch}"),
    ])?;
    let foreign: Vec<&str> = log
        .split('\u{1e}')
        .filter_map(|record| {
            let (subject, body) = record.trim().split_once('\u{1f}')?;
            let ours = body.lines().any(|l| l.trim() == trailer)
                // Landings of fleet v0 carry no trailer.
                || body.contains("\nGenerated by rayfin-migrate ");
            (!ours).then_some(subject)
        })
        .collect();
    if foreign.is_empty() {
        return Ok(());
    }
    Err(Error::Usage(format!(
        "{branch} has commits that rayfin-migrate did not make, which a new landing would \
         discard: {}. Merge the pull request first (what it merged is kept: the next run merges \
         with main), or delete or rename the branch.",
        foreign.join("; ")
    )))
}

/// Commits the new output on `generated/<slug>` (no commit when it is unchanged).
fn record_generated(git: &Git, slug: &str, tree: &str, entry: &CatalogEntry) -> Result<(), Error> {
    let reference = format!("refs/heads/{}", generated_branch(slug));
    let tip = git.resolve(&reference)?;
    if let Some(tip) = &tip
        && git.resolve(&format!("{tip}^{{tree}}"))?.as_deref() == Some(tree)
    {
        return Ok(());
    }
    let message = format!(
        "Generated apps/{slug} with rayfin-migrate {} at {}\n\nThe tool's untouched output for the \
         app: the baseline of its next regeneration. Written by the tool only.\n\n{TRAILER}: {slug}\n",
        entry.generation.tool.version, entry.generation.tool.commit
    );
    let parents: Vec<&str> = tip.iter().map(String::as_str).collect();
    let commit = git.commit_tree(tree, &parents, &message)?;
    git.update_ref(&reference, &commit, tip.as_deref())
}

/// How to combine the output with `main`, and from which base.
fn baseline(
    git: &Git,
    slug: &str,
    stored: Option<&StoredEntry>,
    on_main: Option<&str>,
    options: &LandOptions,
) -> Result<(MergeMethod, Option<String>), Error> {
    let Some(_) = on_main else {
        if stored.is_some() {
            return Err(Error::Usage(format!(
                "apps/{slug} was deleted on main, but catalog/{slug}.yaml remains: if the app was \
                 retired, set its catalog entry's state to `retired` and do not migrate it; to \
                 land it again as a first generation, delete catalog/{slug}.yaml on main first"
            )));
        }
        return Ok((MergeMethod::First, None));
    };
    if let Some(rev) = &options.baseline {
        let tree = match git.tree_at(rev, &format!("apps/{slug}"))? {
            Some(tree) => tree,
            None if git.has_tree(rev)? => rev.clone(),
            None => {
                return Err(Error::Usage(format!(
                    "--baseline {rev} names neither a commit with apps/{slug} nor a tree"
                )));
            }
        };
        return Ok((MergeMethod::ThreeWay, Some(tree)));
    }
    match stored.and_then(StoredEntry::baseline) {
        Some(tree) => {
            if !git.has_tree(tree)? {
                let remote = git
                    .remotes()?
                    .into_iter()
                    .find(|r| r == "origin")
                    .unwrap_or_else(|| "<remote>".to_owned());
                let branch = generated_branch(slug);
                return Err(Error::Usage(format!(
                    "the baseline of apps/{slug} (tree {tree}, recorded in catalog/{slug}.yaml on \
                     main) is not in this checkout, so hand edits cannot be told from the tool's \
                     output. Fetch the tool's branch first: \
                     `git fetch {remote} {branch}:{branch}`"
                )));
            }
            Ok((MergeMethod::ThreeWay, Some(tree.to_owned())))
        }
        None => Ok((MergeMethod::TwoWay, None)),
    }
}

/// The text of `migration/conflicts.json`.
fn conflicts_file(
    baseline: &str,
    previous: Option<&str>,
    conflicts: &[MergeConflict],
) -> Result<Vec<u8>, Error> {
    let value = json!({
        "about": "Files where hand edits and the tool's new output conflict. Resolve each file \
                  (remove the conflict markers, keeping what is right), then delete this file. \
                  The fleet's checks fail while it exists.",
        "baseline": baseline,
        "previousBaseline": previous,
        "conflicts": conflicts,
    });
    let mut text = serde_json::to_string_pretty(&value).map_err(|source| Error::Json {
        path: CONFLICTS_FILE.to_owned(),
        source,
    })?;
    text.push('\n');
    Ok(text.into_bytes())
}

/// Refuses to land, on a fleet on the registry, an app built with an older library than the
/// version the app on `main` pins: that would take back what a later landing gave it.
fn refuse_downgrade(git: &Git, on_main: &str, version: &str, app_path: &str) -> Result<(), Error> {
    for (_, spec) in library::pins_of_app(git, on_main)? {
        let pinned = library::version_of(&spec);
        if library::compare(version, pinned) == Some(std::cmp::Ordering::Less) {
            return Err(Error::Usage(format!(
                "{app_path} on main pins version {pinned} of the component library, and this \
                 tool's is {version}: landing would downgrade it. Migrate it with a tool whose \
                 library is {pinned} or later."
            )));
        }
    }
    Ok(())
}

/// Compares the tool's kit copy with the fleet's on `main`; `affected` lists the apps on `main`
/// but `slug` (every app for an empty slug).
pub(crate) fn library_change(
    git: &Git,
    main: &str,
    slug: &str,
    packages: &Path,
    commit: &str,
) -> Result<LibraryChange, Error> {
    let staging = Path::new(&git.run(&["rev-parse", "--absolute-git-dir"])?).join("rfm-kit");
    util::remove_dir(&staging)?;
    fleet::write_kit(&staging, packages, commit)?;
    let kit = staging.join("packages/kit");
    let files = util::files(&kit, &|_, _| true)?;
    let tool = git.tree_from_files(&kit, &files)?;
    util::remove_dir(&staging)?;
    let fleet_kit = git.tree_at(main, "packages/kit")?;
    let changed = match &fleet_kit {
        Some(tree) => git.without(tree, "SOURCE.json")? != git.without(&tool, "SOURCE.json")?,
        None => true,
    };
    let from = git
        .show(main, "packages/kit/SOURCE.json")?
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| v.get("commit").and_then(Value::as_str).map(str::to_owned));
    let affected = match git.tree_at(main, "apps")? {
        Some(apps) => git
            .ls_tree(&apps, false)?
            .into_iter()
            .filter(|e| e.kind == "tree" && e.name != slug)
            .map(|e| e.name)
            .collect(),
        None => Vec::new(),
    };
    Ok(LibraryChange {
        changed,
        from,
        to: commit.to_owned(),
        affected: if changed { affected } else { Vec::new() },
    })
}

fn library_message(library: &LibraryChange, slug: &str) -> String {
    let affected = if library.affected.is_empty() {
        "No other app uses it.".to_owned()
    } else {
        format!(
            "Other apps that use it, not re-gated by this landing: {}.",
            library.affected.join(", ")
        )
    };
    format!(
        "Update the component library to rayfin-migrate {}\n\nThe copy under packages/kit, built \
         from {} before, is the one {slug} was built and gated with. {affected}\n\n{TRAILER}: {slug}\n",
        library.to,
        library.from.as_deref().unwrap_or("an unrecorded commit"),
    )
}

/// The apps the fleet's checks cover: the landed app, unless something shared changed.
fn scope(git: &Git, main: &str, slug: &str, library: bool) -> Result<CheckScope, Error> {
    if library {
        return Ok(CheckScope::All {
            reason: "the component library changed".to_owned(),
        });
    }
    let names = git.run(&["diff", "--cached", "--name-only", main])?;
    let own = format!("apps/{slug}/");
    let mut shared = Vec::new();
    for path in names.lines() {
        if path.starts_with(&own) || path.starts_with("catalog/") {
            continue;
        }
        shared.push(path.to_owned());
    }
    Ok(if shared.is_empty() {
        CheckScope::App {
            app: slug.to_owned(),
        }
    } else {
        CheckScope::All {
            reason: format!("shared files changed: {}", shared.join(", ")),
        }
    })
}

/// Whether the library copy's manifest on main and the one just written say the same thing: by
/// parsed content, so that line endings and layout (a checkout with CRLF, a file reformatted by
/// hand) do not reinstall every app; by text without carriage returns when either does not parse.
fn same_manifest(before: Option<&[u8]>, after: &[u8]) -> bool {
    let Some(before) = before else {
        return false;
    };
    match (
        serde_json::from_slice::<Value>(before),
        serde_json::from_slice::<Value>(after),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => crate::git::normalize(before.to_vec()) == crate::git::normalize(after.to_vec()),
    }
}

/// The files of an output but its lockfile: an app's lockfile is written by the fleet's install.
fn without_lockfile(files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|f| f.as_str() != library::APP_LOCKFILE)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "{\n  \"name\": \"@rayfin-migrate/kit\",\n  \"version\": \"0.4.0\",\n  \"dependencies\": {\n    \"vega\": \"^6.1.2\"\n  }\n}\n";

    #[test]
    fn a_manifest_with_other_line_endings_is_the_same_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.json");
        std::fs::write(&path, MANIFEST.replace('\n', "\r\n")).unwrap();
        let written = util::read(&path).unwrap();
        assert!(same_manifest(Some(MANIFEST.as_bytes()), &written));
        assert!(same_manifest(Some(&written), MANIFEST.as_bytes()));
        let compact =
            br#"{"name":"@rayfin-migrate/kit","version":"0.4.0","dependencies":{"vega":"^6.1.2"}}"#;
        assert!(same_manifest(Some(MANIFEST.as_bytes()), compact));
    }

    #[test]
    fn a_dependency_change_or_a_new_manifest_is_a_change() {
        let changed = MANIFEST.replace("^6.1.2", "^6.2.0").replace('\n', "\r\n");
        assert!(!same_manifest(
            Some(MANIFEST.as_bytes()),
            changed.as_bytes()
        ));
        assert!(!same_manifest(None, MANIFEST.as_bytes()));
        assert!(same_manifest(Some(b"not json\r\n"), b"not json\n"));
        assert!(!same_manifest(Some(b"not json\n"), b"not json either\n"));
    }
}
