//! The component library in a fleet: a copy, or a pinned version of a published package
//! ([`rfm_run::library`]). Each test builds a fleet repository in a temporary directory, without
//! npm (the install is a no-op) and without a registry.

#![allow(clippy::unwrap_used, reason = "test helpers")]

use std::path::{Path, PathBuf};
use std::process::Command;

use rfm_ir::catalog::{
    CATALOG_VERSION, CatalogEntry, CatalogSource, Fingerprints, Generation, LifecycleState,
    StoredEntry, Verdict, parse_entry,
};
use rfm_ir::gates::ToolIdentity;
use rfm_run::land::{self, LandOptions, Landed, Request};
use rfm_run::library::{self, Convert, Library, Registry};
use rfm_run::{Error, fleet, util};
use tempfile::TempDir;

const SLUG: &str = "orders";
const PACKAGE: &str = "@owner/rayfin-migrate-kit";
const REGISTRY: &str = "https://npm.pkg.github.com";
const FRONTEND: &str = "apps/orders/packages/frontend/package.json";

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A fleet in copy mode, and the tool's built packages at a version of the library.
struct Fleet {
    root: TempDir,
    packages: TempDir,
    outputs: TempDir,
    generation: usize,
}

impl Fleet {
    fn new() -> Self {
        let fleet = Self {
            root: tempfile::tempdir().unwrap(),
            packages: tempfile::tempdir().unwrap(),
            outputs: tempfile::tempdir().unwrap(),
            generation: 0,
        };
        fleet.tool("0.0.0");
        let r = fleet.root();
        git(r, &["init", "--quiet", "--initial-branch=main"]);
        for (key, value) in [
            ("user.name", "Maintainer"),
            ("user.email", "maintainer@example.invalid"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
        ] {
            git(r, &["config", key, value]);
        }
        util::write(&r.join(".gitattributes"), "* text=auto eol=lf\n").unwrap();
        util::write(&r.join(".npmrc"), "omit-lockfile-registry-resolved=true\n").unwrap();
        util::write(&r.join("package.json"), "{\"name\":\"fleet\"}\n").unwrap();
        fleet::write_kit(r, fleet.packages.path(), "tool-1").unwrap();
        git(r, &["add", "--all"]);
        git(r, &["commit", "--quiet", "--no-verify", "-m", "Fleet v0"]);
        fleet
    }

    fn root(&self) -> &Path {
        self.root.path()
    }

    /// The tool's library at `version`.
    fn tool(&self, version: &str) {
        let p = self.packages.path();
        util::write(&p.join("kit/dist/index.js"), "export const kit = 1;\n").unwrap();
        util::write(
            &p.join("kit/package.json"),
            format!(r#"{{"name":"@rayfin-migrate/kit","version":"{version}"}}"#),
        )
        .unwrap();
    }

    /// A tool output whose frontend depends on the library as the skeleton does.
    fn output(&mut self, sheet: &str) -> PathBuf {
        self.generation += 1;
        let dir = self.outputs.path().join(format!("gen-{}", self.generation));
        let manifest = "{\n  \"name\": \"@orders/frontend\",\n  \"dependencies\": {\n    \"@rayfin-migrate/kit\": \"0.0.0\",\n    \"react\": \"19.0.0\"\n  }\n}\n";
        util::write(&dir.join("packages/frontend/package.json"), manifest).unwrap();
        util::write(&dir.join("packages/frontend/src/Sheet.tsx"), sheet).unwrap();
        dir
    }

    fn try_land(&self, app: &Path) -> Result<Landed, Error> {
        let clean = |text: &str| text.to_owned();
        land::land(
            self.root(),
            Request {
                slug: SLUG,
                app,
                packages: self.packages.path(),
                kit_commit: "tool-1",
                entry: entry(),
                clean: &clean,
                options: &LandOptions::default(),
            },
            &mut |_| Ok(()),
        )
    }

    /// Lands, commits as `run` does, and merges the pull request.
    fn land_and_merge(&self, app: &Path) -> Landed {
        let landed = self.try_land(app).unwrap();
        let r = self.root();
        git(r, &["add", "--all"]);
        let message = format!("Migrate {SLUG}\n\n{}: {SLUG}\n", land::TRAILER);
        git(
            r,
            &[
                "commit",
                "--quiet",
                "--no-verify",
                "--allow-empty",
                "-m",
                &message,
            ],
        );
        self.merge(&format!("migrate/{SLUG}"));
        landed
    }

    fn merge(&self, branch: &str) {
        let r = self.root();
        git(r, &["checkout", "--quiet", "main"]);
        git(r, &["merge", "--quiet", "--no-ff", "-m", "Merge", branch]);
    }

    fn convert(&self, to: Library) -> library::Conversion {
        library::convert(
            self.root(),
            &Convert {
                to,
                packages: self.packages.path(),
                commit: "tool-1",
                verify: false,
            },
            &mut |_| Ok(()),
        )
        .unwrap()
    }

    fn file(&self, rev: &str, path: &str) -> Option<String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.root())
            .args(["show", &format!("{rev}:{path}")])
            .output()
            .unwrap();
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn pin(&self, rev: &str) -> Option<String> {
        library::dependency(&self.file(rev, FRONTEND)?)
    }
}

fn registry() -> Library {
    Library::Registry(Registry::new(PACKAGE, REGISTRY).unwrap())
}

fn entry() -> CatalogEntry {
    CatalogEntry {
        version: CATALOG_VERSION,
        upgraded: None,
        slug: SLUG.to_owned(),
        title: "Orders".to_owned(),
        state: LifecycleState::Generated,
        verdict: Verdict::NotPassing,
        source: CatalogSource {
            workbook: "orders.twbx".to_owned(),
            content_sha256: Some("ab".repeat(32)),
            file_sha256: None,
            view: None,
        },
        generation: Generation {
            tool: ToolIdentity {
                version: "0.0.0".to_owned(),
                commit: "tool-1".to_owned(),
            },
            library: None,
            baseline: None,
            merge: None,
        },
        data: None,
        gates: Vec::new(),
        not_evaluated: Vec::new(),
        support: None,
        fingerprints: Fingerprints {
            scheme: 1,
            vocabulary: 1,
            worksheets: Vec::new(),
            calcs: Vec::new(),
            patterns: Vec::new(),
        },
    }
}

fn catalog(fleet: &Fleet, rev: &str) -> CatalogEntry {
    let text = fleet.file(rev, &format!("catalog/{SLUG}.yaml")).unwrap();
    match parse_entry(&text).unwrap() {
        StoredEntry::Current(entry) => *entry,
        StoredEntry::Older(_) => panic!("an entry of an earlier format"),
    }
}

#[test]
fn converting_to_the_registry_and_back_restores_the_fleet() {
    let mut fleet = Fleet::new();
    let app = fleet.output("export const Sheet = 1;\n");
    fleet.land_and_merge(&app);
    let before = git(fleet.root(), &["rev-parse", "main^{tree}"]);

    let conversion = fleet.convert(registry());
    assert_eq!((conversion.from, conversion.to), ("copy", "registry"));
    assert_eq!(conversion.version, "0.0.0");
    let branch = library::BRANCH;
    assert_eq!(fleet.file(branch, "packages/kit/package.json"), None);
    assert!(fleet.file(branch, library::CONFIG).is_some());
    assert_eq!(
        fleet.file(branch, ".npmrc").as_deref(),
        Some("omit-lockfile-registry-resolved=true\n@owner:registry=https://npm.pkg.github.com/\n")
    );
    let spec = format!("npm:{PACKAGE}@0.0.0");
    assert_eq!(fleet.pin(branch).as_deref(), Some(spec.as_str()));
    // Only the value of the dependency changed: the code still imports the alias.
    assert_eq!(
        fleet.file(branch, FRONTEND).unwrap(),
        fleet.file("main", FRONTEND).unwrap().replace(
            &format!("\"{}\"", library::COPY_SPEC),
            &format!("\"{spec}\"")
        )
    );
    // npm reads the .npmrc of the project it installs: each app's names the registry too.
    assert_eq!(
        fleet
            .file(branch, &format!("apps/{SLUG}/.npmrc"))
            .as_deref(),
        Some(
            format!(
                "{}install-links=true\n@owner:registry=https://npm.pkg.github.com/\n",
                fleet::NPMRC
            )
            .as_str()
        )
    );

    fleet.merge(branch);
    assert_eq!(
        fleet.convert(registry()).branch,
        None,
        "already in registry mode"
    );
    let back = fleet.convert(Library::Copy);
    assert_eq!((back.from, back.to), ("registry", "copy"));
    let after = git(fleet.root(), &["rev-parse", &format!("{branch}^{{tree}}")]);
    assert_eq!(after, before);
}

#[test]
fn a_conversion_that_fails_leaves_the_checkout_on_main() {
    let mut fleet = Fleet::new();
    let app = fleet.output("export const Sheet = 1;\n");
    fleet.land_and_merge(&app);
    // A lockfile as npm writes it in copy mode: the workspace copy, and its link.
    let r = fleet.root().to_path_buf();
    let lock = r#"{
  "name": "fleet",
  "lockfileVersion": 3,
  "packages": {
    "": { "name": "fleet" },
    "node_modules/@rayfin-migrate/kit": { "resolved": "packages/kit", "link": true },
    "node_modules/react": { "version": "19.0.0" },
    "packages/kit": { "name": "@rayfin-migrate/kit", "version": "0.0.0" }
  }
}
"#;
    util::write(&r.join("package-lock.json"), lock).unwrap();
    git(&r, &["add", "package-lock.json"]);
    git(&r, &["commit", "--quiet", "--no-verify", "-m", "Lockfile"]);
    let main = git(&r, &["rev-parse", "main"]);

    let mut seen = None;
    let failed = library::convert(
        &r,
        &Convert {
            to: registry(),
            packages: fleet.packages.path(),
            commit: "tool-1",
            verify: false,
        },
        &mut |root| {
            seen = Some(util::read_text(&root.join("package-lock.json")).unwrap());
            Err(Error::Step("not published".to_owned()))
        },
    );
    assert!(failed.is_err());
    // npm would keep the link to the removed copy: the install sees no entry for the library.
    let seen = seen.unwrap();
    assert!(
        !seen.contains("@rayfin-migrate/kit") && !seen.contains("packages/kit"),
        "{seen}"
    );
    assert!(seen.contains("node_modules/react"));
    // Nothing half done: on main, clean, no branch.
    assert_eq!(git(&r, &["rev-parse", "--abbrev-ref", "HEAD"]), "main");
    assert_eq!(git(&r, &["rev-parse", "HEAD"]), main);
    assert_eq!(git(&r, &["status", "--porcelain"]), "");
    assert_eq!(
        git(&r, &["branch", "--list", library::BRANCH]),
        "",
        "the branch is gone"
    );
    assert_eq!(util::read_text(&r.join("package-lock.json")).unwrap(), lock);
}

#[test]
fn a_landing_in_registry_mode_pins_the_tools_version_and_keeps_hand_edits() {
    let mut fleet = Fleet::new();
    let app = fleet.output("export const Sheet = 1;\n");
    fleet.land_and_merge(&app);
    fleet.convert(registry());
    fleet.merge(library::BRANCH);

    // A hand edit to the manifest the pin is in, on main.
    let r = fleet.root().to_path_buf();
    let manifest = fleet.file("main", FRONTEND).unwrap();
    let edited = manifest.replace(
        "\"react\": \"19.0.0\"",
        "\"react\": \"19.0.0\",\n    \"date-fns\": \"4.1.0\"",
    );
    util::write(&r.join(FRONTEND), &edited).unwrap();
    git(
        &r,
        &["commit", "--quiet", "--no-verify", "-am", "Hand edit"],
    );

    // The tool moves to library 0.1.0 and migrates the app again.
    fleet.tool("0.1.0");
    let app = fleet.output("export const Sheet = 2;\n");
    let landed = fleet.try_land(&app).unwrap();
    assert!(
        landed.regeneration.conflicts.is_empty(),
        "{:?}",
        landed.regeneration
    );
    assert!(!landed.library.changed, "no copy to change");
    let branch = format!("migrate/{SLUG}");
    let staged = |path: &str| util::read_text(&r.join(path)).unwrap();
    let manifest = staged(FRONTEND);
    assert_eq!(
        library::dependency(&manifest).as_deref(),
        Some(format!("npm:{PACKAGE}@0.1.0").as_str())
    );
    assert!(manifest.contains("date-fns"), "the hand edit is kept");
    assert!(!r.join("packages/kit").exists(), "no copy is written");
    git(&r, &["add", "--all"]);
    let message = format!("Migrate {SLUG}\n\n{}: {SLUG}\n", land::TRAILER);
    git(&r, &["commit", "--quiet", "--no-verify", "-m", &message]);
    let library = catalog(&fleet, &branch).generation.library.unwrap();
    assert_eq!(
        (library.package.as_str(), library.version.as_str()),
        (PACKAGE, "0.1.0")
    );
    // The baseline is the tool's output with the tool's pin: the pin is never a hand edit.
    let baseline = catalog(&fleet, &branch).generation.baseline.unwrap();
    let generated = git(&r, &["rev-parse", &format!("generated/{SLUG}^{{tree}}")]);
    assert_eq!(baseline, generated);
    let pinned = fleet.file(
        &format!("generated/{SLUG}"),
        "packages/frontend/package.json",
    );
    assert_eq!(
        pinned.as_deref().and_then(library::dependency).as_deref(),
        Some(format!("npm:{PACKAGE}@0.1.0").as_str())
    );

    // Back to the older tool: landing would downgrade the app on main.
    fleet.merge(&branch);
    fleet.tool("0.0.0");
    let app = fleet.output("export const Sheet = 3;\n");
    let refused = fleet.try_land(&app).unwrap_err().to_string();
    assert!(refused.contains("downgrade"), "{refused}");
}

#[test]
fn converting_back_to_a_copy_needs_every_app_on_the_tools_version() {
    let mut fleet = Fleet::new();
    let app = fleet.output("export const Sheet = 1;\n");
    fleet.land_and_merge(&app);
    fleet.convert(registry());
    fleet.merge(library::BRANCH);
    fleet.tool("0.1.0");
    let refused = library::convert(
        fleet.root(),
        &Convert {
            to: Library::Copy,
            packages: fleet.packages.path(),
            commit: "tool-1",
            verify: false,
        },
        &mut |_| Ok(()),
    )
    .unwrap_err()
    .to_string();
    assert!(
        refused.contains("0.0.0") && refused.contains("0.1.0"),
        "{refused}"
    );
}
