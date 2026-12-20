//! The component library in a fleet: a copy, or a pinned version of a published package
//! (architecture, section 11).
//!
//! - **Copy** (no [`CONFIG`]): `packages/kit` holds the library's build ([`fleet::write_kit`]),
//!   and every app depends on it as `"@rayfin-migrate/kit": "file:../../../../packages/kit"`
//!   ([`COPY_SPEC`]), installed into the app (each app is an npm project with its own lockfile).
//!   One library for the whole fleet: changing it changes every app.
//! - **Registry** ([`CONFIG`] says `registry`): no copy. Every app pins a published version through
//!   an npm alias, `"@rayfin-migrate/kit": "npm:<package>@<version>"`, so the generated code
//!   imports `@rayfin-migrate/kit` in both modes (the same text) and each app is on its own
//!   version. The fleet's `.npmrc` and each app's map the package's scope to its registry;
//!   credentials are the reader's (a person's `~/.npmrc`, CI's token), never the fleet's.
//!
//! In both modes an app's kit dependency line and its `.npmrc` are the tool's: landing sets them
//! to the library the app was built and gated with, on the tool's output and, before the
//! three-way merge, on the base and on `main` ([`pin_app`]), so they never conflict with
//! themselves and a person's other changes to the manifest merge as usual. [`convert`] moves a
//! fleet from one mode to the other, on a branch for a pull request; converting back gives the
//! tree it started from.

use std::cmp::Ordering;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git::Git;
use crate::{Error, fleet, util};

/// The fleet's library configuration, from its root. Absent in copy mode.
pub const CONFIG: &str = ".rayfin-migrate/library.json";

/// The name generated code imports the library by, in both modes.
pub const KIT: &str = "@rayfin-migrate/kit";

/// The version of [`CONFIG`]'s format.
pub const CONFIG_VERSION: u32 = 1;

/// An app's kit dependency in copy mode, from `apps/<slug>/packages/<package>/`: the fleet's copy.
/// Each app is an npm project of its own with its own lockfile (architecture, section 10), and
/// `install-links` ([`Library::app_npmrc`]) installs the copy into the app's `node_modules` beside
/// the app's React, where a link would resolve a second React from the copy's directory.
pub const COPY_SPEC: &str = "file:../../../../packages/kit";

/// An app's `.npmrc`, from the app's root: the tool's, like the pin, written on every side of a
/// landing's merge.
pub const APP_NPMRC: &str = ".npmrc";

/// An app's lockfile, from the app's root: npm writes it when landing installs the app. Not part
/// of the tool's output (the baseline), and never a hand edit.
pub const APP_LOCKFILE: &str = "package-lock.json";

/// The branch of a conversion.
pub const BRANCH: &str = "upgrade/library";

/// The trailer of a conversion's commit.
pub const TRAILER: &str = "Rayfin-Migrate-Upgrade: library";

/// The fleet's [`CONFIG`] in registry mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Registry {
    /// [`CONFIG_VERSION`].
    pub version: u32,
    /// Always `registry`: a fleet in copy mode has no file.
    pub mode: String,
    /// The published package, scoped: `@<owner>/<name>`.
    pub package: String,
    /// The registry the package's scope is read from.
    pub registry: String,
}

impl Registry {
    /// A registry configuration.
    ///
    /// # Errors
    ///
    /// [`Error::Usage`] when the package is not scoped or the registry is not an address.
    pub fn new(package: &str, registry: &str) -> Result<Self, Error> {
        let config = Self {
            version: CONFIG_VERSION,
            mode: "registry".to_owned(),
            package: package.to_owned(),
            registry: registry.trim_end_matches('/').to_owned(),
        };
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), Error> {
        let scoped = self
            .package
            .strip_prefix('@')
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(scope, name)| !scope.is_empty() && !name.is_empty());
        if self.version != CONFIG_VERSION || self.mode != "registry" {
            return Err(Error::Usage(format!(
                "{CONFIG} must say version {CONFIG_VERSION} and mode `registry`"
            )));
        }
        if !scoped {
            return Err(Error::Usage(format!(
                "the library package `{}` must be scoped, `@<owner>/<name>`: a registry such as \
                 GitHub Packages serves a scope from one place",
                self.package
            )));
        }
        if !(self.registry.starts_with("https://") || self.registry.starts_with("http://")) {
            return Err(Error::Usage(format!(
                "the registry `{}` is not an address",
                self.registry
            )));
        }
        Ok(())
    }

    /// The package's scope, `@<owner>`.
    pub fn scope(&self) -> &str {
        self.package.split('/').next().unwrap_or_default()
    }

    /// The `.npmrc` line that reads the scope from the registry.
    pub fn npmrc_line(&self) -> String {
        format!("{}:registry={}/", self.scope(), self.registry)
    }

    /// The file's text.
    ///
    /// # Errors
    ///
    /// Never in practice: the configuration is plain data.
    pub fn to_text(&self) -> Result<String, Error> {
        let mut text = serde_json::to_string_pretty(self).map_err(|source| Error::Json {
            path: CONFIG.to_owned(),
            source,
        })?;
        text.push('\n');
        Ok(text)
    }
}

/// Where a fleet's apps get the library from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Library {
    /// `packages/kit`.
    Copy,
    /// A published package, pinned per app.
    Registry(Registry),
}

impl Library {
    /// The fleet's library at `rev`.
    ///
    /// # Errors
    ///
    /// When [`CONFIG`] cannot be read.
    pub fn at(git: &Git, rev: &str) -> Result<Self, Error> {
        match git.show(rev, CONFIG)? {
            None => Ok(Self::Copy),
            Some(bytes) => Self::parse(&bytes),
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let config: Registry = serde_json::from_slice(bytes)
            .map_err(|e| Error::Usage(format!("{CONFIG} cannot be read: {e}")))?;
        config.check()?;
        Ok(Self::Registry(config))
    }

    /// The dependency spec of an app built with `version` of the library: in copy mode the copy
    /// itself, whatever its version ([`COPY_SPEC`]).
    pub fn pin(&self, version: &str) -> String {
        match self {
            Self::Copy => COPY_SPEC.to_owned(),
            Self::Registry(config) => format!("npm:{}@{version}", config.package),
        }
    }

    /// The `.npmrc` of every app ([`APP_NPMRC`]): the fleet's settings, the copy installed as a
    /// package rather than linked, and in registry mode the line that reads the package's scope
    /// from its registry (npm reads the `.npmrc` of the project it installs, not the fleet's).
    pub fn app_npmrc(&self) -> String {
        let mut text = format!("{}install-links=true\n", fleet::NPMRC);
        if let Self::Registry(config) = self {
            text.push_str(&config.npmrc_line());
            text.push('\n');
        }
        text
    }

    /// `copy` or `registry`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Registry(_) => "registry",
        }
    }
}

/// The version of the library in this tool's built packages.
///
/// # Errors
///
/// When `kit/package.json` cannot be read or has no version.
pub fn tool_version(packages: &Path) -> Result<String, Error> {
    let manifest: serde_json::Value = util::read_json(&packages.join("kit/package.json"))?;
    manifest
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Step("packages/kit/package.json has no version".to_owned()))
}

/// The version a dependency spec names: `1.2.0` for `1.2.0` and `npm:@o/kit@1.2.0` (the spec
/// itself for the copy, [`COPY_SPEC`], which names no version).
pub fn version_of(spec: &str) -> &str {
    match spec.strip_prefix("npm:") {
        Some(rest) => rest.rsplit_once('@').map_or(rest, |(_, v)| v),
        None => spec,
    }
}

/// Orders two versions `major.minor.patch[-pre]`; `None` when either is not one.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    fn parse(v: &str) -> Option<([u64; 3], Option<&str>)> {
        let (core, pre) = match v.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (v, None),
        };
        let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
        let out = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some((out, pre))
    }
    let (a, a_pre) = parse(a)?;
    let (b, b_pre) = parse(b)?;
    Some(a.cmp(&b).then(match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(x), Some(y)) => x.cmp(y),
    }))
}

/// The value of the kit dependency in a manifest's text, when it has one.
pub fn dependency(text: &str) -> Option<String> {
    let (start, end) = dependency_span(text)?;
    Some(text[start..end].to_owned())
}

/// The manifest's text with the kit dependency set to `spec`; `None` when it has none. Only the
/// value changes: the rest of the text, its order and layout, are kept.
pub fn set_dependency(text: &str, spec: &str) -> Option<String> {
    let (start, end) = dependency_span(text)?;
    Some(format!("{}{spec}{}", &text[..start], &text[end..]))
}

fn dependency_span(text: &str) -> Option<(usize, usize)> {
    let key = format!("\"{KIT}\"");
    let mut from = 0;
    while let Some(at) = text[from..].find(&key) {
        let after = from + at + key.len();
        let rest = &text[after..];
        let trimmed = rest.trim_start();
        if let Some(value) = trimmed.strip_prefix(':') {
            let value = value.trim_start();
            if let Some(quoted) = value.strip_prefix('"') {
                let start = text.len() - quoted.len();
                let end = start + quoted.find('"')?;
                return Some((start, end));
            }
        }
        from = after;
    }
    None
}

/// An app's tree (its files at the root) fitted to the fleet's library: every workspace
/// manifest's kit dependency (`packages/<name>/package.json`) set to `library`'s pin of
/// `version`, and the app's `.npmrc` ([`Library::app_npmrc`]) written.
///
/// # Errors
///
/// Git errors.
pub fn pin_app(git: &Git, tree: &str, library: &Library, version: &str) -> Result<String, Error> {
    let spec = library.pin(version);
    let manifests: Vec<_> = git
        .ls_tree(tree, true)?
        .into_iter()
        .filter(|e| {
            e.kind == "blob"
                && e.name.starts_with("packages/")
                && e.name.ends_with("/package.json")
                && e.name.matches('/').count() == 2
        })
        .collect();
    let ids: Vec<String> = manifests.iter().map(|e| e.oid.clone()).collect();
    let mut edits = Vec::new();
    for (entry, bytes) in manifests.iter().zip(git.blobs(&ids)?) {
        let text = String::from_utf8_lossy(&bytes);
        if let Some(pinned) = set_dependency(&text, &spec)
            && pinned != text
        {
            edits.push((entry.name.clone(), Some(git.write_blob(pinned.as_bytes())?)));
        }
    }
    edits.push((
        APP_NPMRC.to_owned(),
        Some(git.write_blob(library.app_npmrc().as_bytes())?),
    ));
    git.edit_tree(tree, &edits)
}

/// [`pin_app`] on an app's directory in a working tree. Returns whether a file changed.
///
/// # Errors
///
/// When a file cannot be read or written.
pub fn pin_app_dir(dir: &Path, library: &Library, version: &str) -> Result<bool, Error> {
    let spec = library.pin(version);
    let packages = dir.join("packages");
    let manifests = util::files(&packages, &|path, is_dir| {
        if is_dir {
            !path.contains('/') && path != "node_modules"
        } else {
            path.ends_with("/package.json") && path.matches('/').count() == 1
        }
    })?;
    let mut changed = false;
    for manifest in manifests {
        let path = packages.join(&manifest);
        let text = util::read_text(&path)?;
        if let Some(pinned) = set_dependency(&text, &spec)
            && pinned != text
        {
            util::write(&path, pinned)?;
            changed = true;
        }
    }
    Ok(write_app_npmrc(dir, library)? || changed)
}

/// Writes an app's `.npmrc` ([`Library::app_npmrc`]) in its directory. Returns whether it changed.
///
/// # Errors
///
/// When the file cannot be written.
pub fn write_app_npmrc(dir: &Path, library: &Library) -> Result<bool, Error> {
    let npmrc = dir.join(APP_NPMRC);
    let text = library.app_npmrc();
    if std::fs::read_to_string(&npmrc).ok().as_deref() == Some(text.as_str()) {
        return Ok(false);
    }
    util::write(&npmrc, text)?;
    Ok(true)
}

/// The kit dependency of every workspace manifest of an app's tree, by manifest path (the
/// frontend's first).
///
/// # Errors
///
/// Git errors.
pub fn pins_of_app(git: &Git, tree: &str) -> Result<Vec<(String, String)>, Error> {
    let manifests: Vec<_> = git
        .ls_tree(tree, true)?
        .into_iter()
        .filter(|e| {
            e.kind == "blob"
                && e.name.starts_with("packages/")
                && e.name.ends_with("/package.json")
                && e.name.matches('/').count() == 2
        })
        .collect();
    let ids: Vec<String> = manifests.iter().map(|e| e.oid.clone()).collect();
    let mut out: Vec<(String, String)> = manifests
        .iter()
        .zip(git.blobs(&ids)?)
        .filter_map(|(entry, bytes)| {
            dependency(&String::from_utf8_lossy(&bytes)).map(|spec| (entry.name.clone(), spec))
        })
        .collect();
    out.sort_by_key(|(path, _)| path != "packages/frontend/package.json");
    Ok(out)
}

/// The kit dependency of every app at `rev`, by slug: the frontend's, or the first workspace's
/// that has one.
///
/// # Errors
///
/// Git errors.
pub fn pins(git: &Git, rev: &str) -> Result<Vec<(String, String)>, Error> {
    let Some(apps) = git.tree_at(rev, "apps")? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for app in git.ls_tree(&apps, false)? {
        if app.kind != "tree" {
            continue;
        }
        if let Some((_, spec)) = pins_of_app(git, &app.oid)?.into_iter().next() {
            out.push((app.name, spec));
        }
    }
    Ok(out)
}

/// Where npm installed the library an app resolves: the frontend's own `node_modules` first, then
/// the app's (an app is a project of its own in a fleet), then the root's (a run's scratch fleet,
/// one workspace).
pub fn installed(root: &Path, slug: &str) -> Option<std::path::PathBuf> {
    let app = root.join("apps").join(slug);
    [
        app.join("packages/frontend/node_modules"),
        app.join("node_modules"),
        root.join("node_modules"),
    ]
    .into_iter()
    .map(|dir| dir.join(KIT))
    .find(|dir| dir.join("package.json").is_file())
}

/// Fails unless the library installed at `installed` is the build in `packages`: its `dist` the
/// same files with the same bytes. An app is gated with this tool's build; a published version
/// with other contents under the same number would land an app with a library it was not gated
/// with.
///
/// # Errors
///
/// [`Error::Step`] naming the first difference.
pub fn verify_installed(
    git: &Git,
    installed: &Path,
    packages: &Path,
    what: &str,
) -> Result<(), Error> {
    let tree = |dir: &Path| -> Result<String, Error> {
        let files = util::files(dir, &|_, _| true)?;
        git.tree_from_files(dir, &files)
    };
    if tree(&packages.join("kit/dist"))? == tree(&installed.join("dist"))? {
        return Ok(());
    }
    Err(Error::Step(format!(
        "{what} installed from the registry is not the library this tool built and gated the app \
         with: their dist differs. Publish this tool's build under a new version, or run the tool \
         at the commit the published version was built from."
    )))
}

/// What to convert a fleet to.
pub struct Convert<'a> {
    /// The mode to convert to.
    pub to: Library,
    /// This tool's built packages: the copy written when converting to copy mode.
    pub packages: &'a Path,
    /// The tool commit the packages were built from.
    pub commit: &'a str,
    /// Check that what the registry serves is the build the apps were gated with (off only in
    /// tests, where there is no registry).
    pub verify: bool,
}

/// What a conversion did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversion {
    /// The branch, when there is something to merge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// `main`.
    pub main: String,
    /// The commit made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The mode on `main`.
    pub from: &'static str,
    /// The mode converted to.
    pub to: &'static str,
    /// The library version every app is pinned to.
    pub version: String,
    /// Every app's dependency spec after the conversion, by slug.
    pub apps: Vec<(String, String)>,
    /// Notes for the operator.
    pub notes: Vec<String>,
}

/// Converts the fleet at `root` to `request.to` on [`BRANCH`], cut from `main`, in one commit
/// (left checked out); `install` updates the workspace and its lockfile.
///
/// - To registry: the copy's version becomes every app's pin, the copy is removed, [`CONFIG`] and
///   the `.npmrc` scope line are written. The version must be published, with the copy's
///   contents.
/// - To copy: every app must pin one version, this tool's: its build becomes the copy, every pin
///   the plain version, and [`CONFIG`] and the scope line go.
///
/// # Errors
///
/// [`Error::Usage`] when the checkout is not clean, already in the mode, or its apps are on
/// several versions or another than the tool's (to copy); [`Error::Step`] when the registry's
/// build differs from the copy.
pub fn convert(
    root: &Path,
    request: &Convert<'_>,
    install: &mut dyn FnMut(&Path) -> Result<(), Error>,
) -> Result<Conversion, Error> {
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
    if git.resolve(&format!("refs/heads/{BRANCH}"))?.is_some() {
        crate::land::refuse_foreign_commits(&git, BRANCH, TRAILER)?;
    }
    let from = Library::at(&git, &main)?;
    let pins = pins(&git, &main)?;
    if from == request.to {
        return Ok(Conversion {
            branch: None,
            main,
            commit: None,
            from: from.name(),
            to: request.to.name(),
            version: pins
                .first()
                .map(|(_, spec)| version_of(spec).to_owned())
                .unwrap_or_default(),
            apps: pins,
            notes: vec![format!("the fleet is already in {} mode", from.name())],
        });
    }
    let mut versions: Vec<&str> = pins.iter().map(|(_, spec)| version_of(spec)).collect();
    versions.sort_unstable();
    versions.dedup();
    let mut notes = Vec::new();
    let version = match (&from, &request.to) {
        (Library::Copy, Library::Registry(_)) => {
            let bytes = git
                .show(&main, "packages/kit/package.json")?
                .ok_or_else(|| {
                    Error::Usage(
                        "the fleet has neither a library copy nor a configuration".to_owned(),
                    )
                })?;
            let manifest: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|source| Error::Json {
                    path: "packages/kit/package.json".to_owned(),
                    source,
                })?;
            manifest
                .get("version")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| Error::Step("packages/kit/package.json has no version".to_owned()))?
        }
        _ => {
            let tool = tool_version(request.packages)?;
            if versions.len() > 1 {
                return Err(Error::Usage(format!(
                    "the apps pin {} versions of the library ({}): a copy is one version for \
                     every app. Regenerate the apps on other versions than {tool} first.",
                    versions.len(),
                    versions.join(", ")
                )));
            }
            if let Some(v) = versions.first()
                && *v != tool
            {
                return Err(Error::Usage(format!(
                    "the apps pin version {v} of the library and this tool's is {tool}: the copy \
                     must be what they were gated with. Run the tool whose library is {v}, or \
                     regenerate the apps first."
                )));
            }
            tool
        }
    };
    git.run(&["checkout", "--quiet", "-B", BRANCH, &main])?;
    let converted = convert_on_branch(root, &git, request, &from, &pins, &version, &main, install);
    let commit = match converted {
        Ok(commit) => commit,
        Err(error) => {
            // The checkout was clean on `main`: put it back there, so a failed conversion (the
            // package not published, or not this build) leaves nothing half done. It had no
            // untracked files either (the status above), so the clean removes only ours.
            git.run(&["reset", "--quiet", "--hard"])?;
            git.run(&["clean", "--quiet", "-d", "--force"])?;
            git.run(&["checkout", "--quiet", "main"])?;
            git.run(&["branch", "--quiet", "--delete", "--force", BRANCH])?;
            return Err(error);
        }
    };
    if versions.len() > 1 {
        notes.push(format!("the apps were on {}", versions.join(", ")));
    }
    let apps = self::pins(&git, "HEAD")?;
    Ok(Conversion {
        branch: Some(BRANCH.to_owned()),
        main,
        commit: Some(commit),
        from: from.name(),
        to: request.to.name(),
        version,
        apps,
        notes,
    })
}

/// [`convert`]'s work on [`BRANCH`]: the files, the install, the check and the commit.
#[allow(
    clippy::too_many_arguments,
    reason = "the steps of one conversion, split for its rollback"
)]
fn convert_on_branch(
    root: &Path,
    git: &Git,
    request: &Convert<'_>,
    from: &Library,
    pins: &[(String, String)],
    version: &str,
    main: &str,
    install: &mut dyn FnMut(&Path) -> Result<(), Error>,
) -> Result<String, Error> {
    let npmrc_path = root.join(".npmrc");
    let npmrc = std::fs::read_to_string(&npmrc_path).unwrap_or_default();
    match (from, &request.to) {
        (Library::Copy, Library::Registry(config)) => {
            git.run(&["rm", "-r", "--quiet", "--", "packages/kit"])?;
            util::remove_dir(&root.join("packages/kit"))?;
            util::write(&root.join(CONFIG), config.to_text()?)?;
            let line = config.npmrc_line();
            if !npmrc.lines().any(|l| l.trim() == line) {
                let mut text = npmrc.clone();
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&line);
                text.push('\n');
                util::write(&npmrc_path, text)?;
            }
        }
        (Library::Registry(config), Library::Copy) => {
            fleet::write_kit(root, request.packages, request.commit)?;
            util::remove_file(&root.join(CONFIG))?;
            let line = config.npmrc_line();
            let text: String = npmrc
                .lines()
                .filter(|l| l.trim() != line)
                .map(|l| format!("{l}\n"))
                .collect();
            if text.is_empty() {
                util::remove_file(&npmrc_path)?;
            } else {
                util::write(&npmrc_path, text)?;
            }
        }
        _ => {
            return Err(Error::Usage(
                "a fleet converts between copy and one registry; to move a fleet to another \
                 registry or package, convert it to copy and back"
                    .to_owned(),
            ));
        }
    }
    for (slug, _) in pins {
        pin_app_dir(&root.join("apps").join(slug), &request.to, version)?;
    }
    forget_locked_kit(root)?;
    install(root)?;
    for (slug, _) in pins {
        let app = root.join("apps").join(slug);
        forget_locked_kit(&app)?;
        install(&app)?;
    }
    if request.verify
        && let Library::Registry(config) = &request.to
    {
        let what = format!("{}@{version}", config.package);
        for (slug, _) in pins {
            let installed = installed(root, slug).ok_or_else(|| {
                Error::Step(format!(
                    "{what} is not installed in apps/{slug} after the install: is it published, \
                     and can this machine read it (a token that can read {} in its user .npmrc)?",
                    config.registry
                ))
            })?;
            verify_copy(git, main, &installed, &what)?;
        }
    }
    git.run(&["add", "--all"])?;
    let message = format!(
        "Library: {} mode, version {version}\n\n{}\n\n{TRAILER}\n",
        request.to.name(),
        match &request.to {
            Library::Registry(config) => format!(
                "The copy under packages/kit is replaced by the published package {}, read from \
                 {}: every app pins version {version} through the alias {KIT}, so their code is \
                 unchanged. Readers need a token that can read the package (see AGENTS.md).",
                config.package, config.registry
            ),
            Library::Copy => format!(
                "The published package is replaced by a copy of version {version} under \
                 packages/kit, built from rayfin-migrate {}.",
                request.commit
            ),
        }
    );
    git.run_with(
        &["commit", "--quiet", "--no-verify", "-F", "-"],
        Some(message.as_bytes()),
        &[],
    )?;
    git.run(&["rev-parse", "HEAD"])
}

/// Drops the library's entries from the lockfile in `root` (the fleet's, or an app's) before an
/// install that changes mode: npm keeps what it has locked for a name (the copy, or the alias's
/// registry entry) even when every manifest now asks for the other, and the install would leave
/// the library where it was (the removed copy).
fn forget_locked_kit(root: &Path) -> Result<(), Error> {
    let path = root.join("package-lock.json");
    if !path.is_file() {
        return Ok(());
    }
    let mut lock: serde_json::Value =
        serde_json::from_str(&util::read_text(&path)?).map_err(|source| Error::Json {
            path: "package-lock.json".to_owned(),
            source,
        })?;
    let Some(packages) = lock
        .get_mut("packages")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return Ok(());
    };
    let installed = format!("node_modules/{KIT}");
    let nested = format!("/{installed}");
    let before = packages.len();
    packages.retain(|key, _| key != "packages/kit" && *key != installed && !key.ends_with(&nested));
    if packages.len() == before {
        return Ok(());
    }
    util::write_json(&path, &lock)
}

/// Fails unless the installed library's `dist` is the copy's on `main`.
fn verify_copy(git: &Git, main: &str, installed: &Path, what: &str) -> Result<(), Error> {
    let Some(copy) = git.tree_at(main, "packages/kit/dist")? else {
        return Ok(());
    };
    let theirs = installed.join("dist");
    let files = util::files(&theirs, &|_, _| true)?;
    let tree = git.tree_from_files(&theirs, &files)?;
    if tree == copy {
        return Ok(());
    }
    Err(Error::Step(format!(
        "{what} installed from the registry is not the copy the apps were gated with: its dist \
         differs from packages/kit/dist on main. Publish the copy's build under that version, or \
         regenerate the apps with the published one."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_changes_only_its_value() {
        let text = "{\n  \"dependencies\": {\n    \"@rayfin-migrate/kit\": \"0.0.0\",\n    \"react\": \"19.3.1\"\n  }\n}\n";
        let pinned = set_dependency(text, "npm:@o/kit@1.2.0").unwrap_or_default();
        assert_eq!(pinned, text.replace("\"0.0.0\"", "\"npm:@o/kit@1.2.0\""));
        assert_eq!(dependency(&pinned).as_deref(), Some("npm:@o/kit@1.2.0"));
        assert_eq!(set_dependency("{\"react\":\"1\"}", "1"), None);
        assert_eq!(version_of("npm:@o/kit@1.2.0"), "1.2.0");
        assert_eq!(version_of("0.0.0"), "0.0.0");
    }

    #[test]
    fn versions_order_by_number_and_a_prerelease_comes_first() {
        assert_eq!(compare("1.10.0", "1.9.3"), Some(Ordering::Greater));
        assert_eq!(compare("1.0.0-rc.1", "1.0.0"), Some(Ordering::Less));
        assert_eq!(compare("1.0", "1.0.0"), None);
    }

    #[test]
    fn a_registry_needs_a_scoped_package_and_an_address() {
        assert!(Registry::new("kit", "https://npm.pkg.github.com").is_err());
        assert!(Registry::new("@o/kit", "npm.pkg.github.com").is_err());
        let config = Registry::new("@o/kit", "https://npm.pkg.github.com/").ok();
        assert_eq!(
            config.as_ref().map(Registry::npmrc_line).as_deref(),
            Some("@o:registry=https://npm.pkg.github.com/")
        );
        assert_eq!(
            config.map(Library::Registry).map(|l| l.pin("1.0.0")),
            Some("npm:@o/kit@1.0.0".to_owned())
        );
    }
}
