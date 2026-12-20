//! Upgrading a fleet's template (architecture, section 10): `rayfin-migrate fleet upgrade` brings
//! a fleet's shared files, catalog and library copy to what the current tool creates, merged three
//! ways with the fleet team's own changes.
//!
//! Every test builds a fleet of fleet v0 (no template record) in a temporary repository: an older
//! template, a library copy built from an older tool, one app and its catalog entry in format 1.
//! The install is a no-op; no npm, no network.

#![allow(clippy::unwrap_used, reason = "test helpers")]

use std::path::Path;
use std::process::Command;

use rfm_ir::catalog::{CATALOG_VERSION, StoredEntry, parse_entry};
use rfm_ir::gates::{ConflictKind, ToolIdentity};
use rfm_run::fleet::{self, TemplateRecord};
use rfm_run::upgrade::{self, BaseSource, Change, Options, Outcome, Request, Upgrade};
use rfm_run::{Error, regen, util};
use tempfile::TempDir;

fn git_output(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap()
}

/// Runs git in `root`; panics on failure.
fn git(root: &Path, args: &[&str]) -> String {
    let output = git_output(root, args);
    assert!(
        output.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const CI: &str = ".github/workflows/ci.yml";
const TSCONFIG: &str = "tsconfig.json";
const ESLINT: &str = "eslint.config.js";

/// The line of the workflow the current template changed since the older one.
const NEW_CI_LINE: &str = "      - run: npm ci --no-audit --no-fund\n";
const OLD_CI_LINE: &str = "      - run: npm ci\n";

const V1_ENTRY: &str = "# written by fleet v0\nversion: 1\nslug: \"orders\"\ntitle: \"Orders\"\n\
source:\n  workbook: \"orders.twbx\"\n  sha256: \"0101010101010101010101010101010101010101010101010101010101010101\"\n\
tool:\n  version: \"0.0.0\"\n  commit: \"tool-0\"\n\
gates:\n  \"G0\": pass\n  \"G6\": pass\n  \"G4b (fixture)\": pass\n\
fingerprints:\n  scheme: 1\n  worksheets: []\n  calcs: []\n";

/// The template of an older tool: the current one with a changed workflow line, an older
/// compiler target and TypeScript, a script the current one no longer has, and without the files
/// the current one added since.
const DEVIATIONS: &str = "version: 1\naccepted:\n  - gate: g4a\n    mode: fixture\n    subject: Sheet\n    check: markType\n    reason: redrawn on purpose\n    acceptedBy: A. Person\n";

fn old_template() -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = fleet::template_files()
        .unwrap()
        .into_iter()
        .map(|(path, bytes)| (path, String::from_utf8(bytes).unwrap()))
        .filter(|(path, _)| {
            !matches!(
                path.as_str(),
                "scripts/conflicts.mjs" | "scripts/affected.mjs" | "catalog/schema.json"
            )
        })
        .collect();
    for (path, text) in &mut files {
        let (from, to) = match path.as_str() {
            CI => (NEW_CI_LINE, OLD_CI_LINE),
            TSCONFIG => ("\"target\": \"es2023\"", "\"target\": \"es2022\""),
            "package.json" => ("\"typescript\": \"6.0.3\"", "\"typescript\": \"5.9.0\""),
            _ => continue,
        };
        assert!(text.contains(from), "{path} holds {from:?}");
        *text = text.replacen(from, to, 1);
    }
    files.push(("scripts/old.mjs".to_owned(), "// retired\n".to_owned()));
    files
}

struct Fleet {
    root: TempDir,
    packages: TempDir,
}

impl Fleet {
    /// A fleet made by fleet v0: one commit, the older template, the library built from
    /// `tool-0`, the app `orders` and its catalog entry in format 1.
    fn v0() -> Self {
        let root = tempfile::tempdir().unwrap();
        let packages = tempfile::tempdir().unwrap();
        util::write(
            &packages.path().join("kit/dist/index.js"),
            "export const kit = 1;\n",
        )
        .unwrap();
        util::write(
            &packages.path().join("kit/package.json"),
            r#"{"name":"@rayfin-migrate/kit","version":"0.0.0"}"#,
        )
        .unwrap();
        let r = root.path();
        git(r, &["init", "--quiet", "--initial-branch=main"]);
        for (key, value) in [
            ("user.name", "Maintainer"),
            ("user.email", "maintainer@example.invalid"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
        ] {
            git(r, &["config", key, value]);
        }
        for (path, text) in old_template() {
            util::write(&util::join(r, &path), text).unwrap();
        }
        util::write(&r.join("package-lock.json"), "{}\n").unwrap();
        // The library as an older tool built it.
        let old = tempfile::tempdir().unwrap();
        util::write(
            &old.path().join("kit/dist/index.js"),
            "export const kit = 0;\n",
        )
        .unwrap();
        util::write(
            &old.path().join("kit/package.json"),
            r#"{"name":"@rayfin-migrate/kit","version":"0.0.0"}"#,
        )
        .unwrap();
        fleet::write_kit(r, old.path(), "tool-0").unwrap();
        util::write(&r.join("apps/orders/src/a.ts"), "export const a = 1;\n").unwrap();
        util::write(&r.join("catalog/orders.yaml"), V1_ENTRY).unwrap();
        git(r, &["add", "--all"]);
        git(
            r,
            &[
                "commit",
                "--quiet",
                "--no-verify",
                "-m",
                "Fleet v0\n\nThe npm workspace for apps migrated by rayfin-migrate: root manifest \
                 and lockfile.",
            ],
        );
        Self { root, packages }
    }

    fn root(&self) -> &Path {
        self.root.path()
    }

    fn try_upgrade(&self, options: &Options) -> Result<Upgrade, Error> {
        upgrade::upgrade(
            self.root(),
            &Request {
                packages: self.packages.path(),
                tool: ToolIdentity {
                    version: "0.0.1".to_owned(),
                    commit: "tool-1".to_owned(),
                },
                options,
            },
            &mut |_| Ok(()),
        )
    }

    fn upgrade(&self) -> Upgrade {
        self.try_upgrade(&Options::default()).unwrap()
    }

    /// A commit on `main` by the fleet's team.
    fn edit_on_main(&self, edits: &[(&str, &str)]) {
        let r = self.root();
        git(r, &["checkout", "--quiet", "main"]);
        for (path, text) in edits {
            util::write(&util::join(r, path), text).unwrap();
        }
        git(r, &["add", "--all"]);
        git(r, &["commit", "--quiet", "--no-verify", "-m", "Team edit"]);
    }

    /// Squash-merges the upgrade's pull request and deletes its branch.
    fn squash_merge(&self) {
        let r = self.root();
        git(r, &["checkout", "--quiet", "main"]);
        git(r, &["merge", "--quiet", "--squash", upgrade::BRANCH]);
        git(r, &["commit", "--quiet", "--no-verify", "-m", "Squashed"]);
        git(r, &["branch", "--quiet", "-D", upgrade::BRANCH]);
    }

    fn file(&self, rev: &str, path: &str) -> Option<String> {
        let output = git_output(self.root(), &["show", &format!("{rev}:{path}")]);
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn on_branch(&self, path: &str) -> Option<String> {
        self.file(upgrade::BRANCH, path)
    }

    fn template(path: &str) -> String {
        fleet::template_files()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p == path)
            .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
            .unwrap()
    }

    fn change(upgrade: &Upgrade, path: &str) -> Change {
        upgrade
            .files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.change)
            .unwrap()
    }
}

#[test]
fn a_fleet_of_v0_is_brought_to_the_current_template_from_its_first_commit() {
    let fleet = Fleet::v0();
    let first = git(fleet.root(), &["rev-parse", "main"]);
    let done = fleet.upgrade();
    assert_eq!(done.outcome, Outcome::Created);
    assert_eq!(done.template.base_from, BaseSource::FirstCommit);
    assert_eq!(done.template.base_commit.as_deref(), Some(first.as_str()));

    // Every shared file is the current template's.
    for (path, bytes) in fleet::template_files().unwrap() {
        assert_eq!(
            fleet.on_branch(&path).as_deref(),
            Some(String::from_utf8(bytes).unwrap().as_str()),
            "{path}"
        );
    }
    assert_eq!(fleet.on_branch("scripts/old.mjs"), None);
    assert_eq!(Fleet::change(&done, CI), Change::Updated);
    assert_eq!(Fleet::change(&done, "scripts/conflicts.mjs"), Change::Added);
    assert_eq!(Fleet::change(&done, "scripts/old.mjs"), Change::Removed);
    assert_eq!(Fleet::change(&done, "AGENTS.md"), Change::Unchanged);
    assert!(done.conflicts.is_empty());

    // The library first, in a commit of its own that names the apps it affects; then the rest.
    assert_eq!(done.commits.len(), 2);
    let library = git(
        fleet.root(),
        &["log", "-1", "--format=%B", &done.commits[0]],
    );
    assert!(
        library.starts_with("Update the component library"),
        "{library}"
    );
    assert!(library.contains("orders"), "{library}");
    assert!(done.library.changed);
    assert_eq!(done.library.from.as_deref(), Some("tool-0"));
    assert_eq!(done.library.affected, ["orders"]);
    let kit = fleet.on_branch("packages/kit/SOURCE.json").unwrap();
    assert!(kit.contains("tool-1"), "{kit}");

    // The record and the tool's branch hold the new template's tree: the next upgrade's base.
    let record: TemplateRecord =
        serde_json::from_str(&fleet.on_branch(fleet::TEMPLATE_RECORD).unwrap()).unwrap();
    assert_eq!(record.baseline, done.template.to);
    assert_eq!(
        git(
            fleet.root(),
            &["rev-parse", &format!("{}^{{tree}}", fleet::TEMPLATE_BRANCH)]
        ),
        done.template.to
    );

    // The catalog entry is rewritten in the current format and says what format 1 did not record.
    assert_eq!(done.catalog.len(), 1);
    assert_eq!(done.catalog[0].from_version, 1);
    let text = fleet.on_branch("catalog/orders.yaml").unwrap();
    let StoredEntry::Current(entry) = parse_entry(&text).unwrap() else {
        panic!("not in the current format:\n{text}");
    };
    assert_eq!(entry.version, CATALOG_VERSION);
    let upgraded = entry.upgraded.unwrap();
    assert_eq!(upgraded.from_version, 1);
    for field in ["generation.baseline", "source.contentSha256"] {
        assert!(
            upgraded.missing.iter().any(|m| m == field),
            "{field}: {:?}",
            upgraded.missing
        );
    }
    assert_eq!(entry.generation.baseline, None);

    // The app is not touched.
    assert_eq!(
        fleet.on_branch("apps/orders/src/a.ts").as_deref(),
        Some("export const a = 1;\n")
    );
    assert!(regen::unresolved(fleet.root(), &[]).unwrap().is_empty());
}

#[test]
fn a_second_upgrade_changes_nothing_before_or_after_the_merge() {
    let fleet = Fleet::v0();
    let first = fleet.upgrade();
    let tip = first.tip.clone().unwrap();

    // Before the pull request is merged: the branch is kept as it is.
    let again = fleet.upgrade();
    assert_eq!(again.outcome, Outcome::Kept);
    assert_eq!(again.tip.as_deref(), Some(tip.as_str()));
    assert!(again.commits.is_empty());
    let template_tip = git(fleet.root(), &["rev-parse", fleet::TEMPLATE_BRANCH]);

    // After: nothing to do, from the record now on main.
    fleet.squash_merge();
    let main = git(fleet.root(), &["rev-parse", "main"]);
    let after = fleet.upgrade();
    assert_eq!(after.outcome, Outcome::UpToDate);
    assert_eq!(after.template.base_from, BaseSource::Record);
    assert!(after.commits.is_empty() && after.catalog.is_empty() && !after.library.changed);
    assert_eq!(git(fleet.root(), &["rev-parse", "main"]), main);
    assert_eq!(git(fleet.root(), &["branch", "--show-current"]), "main");
    assert_eq!(
        git(fleet.root(), &["branch", "--list", upgrade::BRANCH]),
        ""
    );
    assert_eq!(
        git(fleet.root(), &["rev-parse", fleet::TEMPLATE_BRANCH]),
        template_tip
    );
    assert!(git(fleet.root(), &["status", "--porcelain"]).is_empty());
}

#[test]
fn the_teams_changes_to_shared_files_are_kept_or_merged() {
    let fleet = Fleet::v0();
    let ci = fleet.file("main", CI).unwrap();
    let eslint = fleet.file("main", ESLINT).unwrap();
    let manifest = fleet.file("main", "package.json").unwrap();
    let ci_edit = ci.replace("runs-on: ubuntu-latest", "runs-on: self-hosted");
    let eslint_edit = format!("{eslint}// The team's rule.\n");
    let manifest_edit = manifest.replace(
        "\"globals\": \"17.15.0\",\n",
        "\"globals\": \"17.15.0\",\n    \"prettier\": \"3.0.0\",\n",
    );
    assert_ne!(manifest_edit, manifest);
    let deviations_path = rfm_run::accepted::path("orders");
    fleet.edit_on_main(&[
        (CI, &ci_edit),
        (ESLINT, &eslint_edit),
        ("package.json", &manifest_edit),
        ("docs/team.md", "The team's own file.\n"),
        ("apps/orders/src/a.ts", "export const a = 2;\n"),
        (&deviations_path, DEVIATIONS),
    ]);
    let done = fleet.upgrade();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    // A person's accepted deviations are not the template's: byte for byte as on main.
    assert_eq!(
        fleet.on_branch(&deviations_path).as_deref(),
        Some(DEVIATIONS)
    );

    // Changed by the team and by the template in different places: both.
    assert_eq!(Fleet::change(&done, CI), Change::Merged);
    let ci = fleet.on_branch(CI).unwrap();
    assert!(
        ci.contains("runs-on: self-hosted") && ci.contains(NEW_CI_LINE),
        "{ci}"
    );
    // Changed by the team only: kept.
    assert_eq!(Fleet::change(&done, ESLINT), Change::Kept);
    assert_eq!(fleet.on_branch(ESLINT).unwrap(), eslint_edit);
    // The manifest's lines conflict (an added dependency next to a changed version); by key they
    // do not.
    assert_eq!(Fleet::change(&done, "package.json"), Change::Merged);
    let merged: serde_json::Value =
        serde_json::from_str(&fleet.on_branch("package.json").unwrap()).unwrap();
    assert_eq!(merged["devDependencies"]["prettier"], "3.0.0");
    assert_eq!(merged["devDependencies"]["typescript"], "6.0.3");
    // Not the template's: not touched.
    assert_eq!(
        fleet.on_branch("docs/team.md").as_deref(),
        Some("The team's own file.\n")
    );
    assert_eq!(
        fleet.on_branch("apps/orders/src/a.ts").as_deref(),
        Some("export const a = 2;\n")
    );
    // Not changed by the team: the template's.
    assert_eq!(
        fleet.on_branch(TSCONFIG).unwrap(),
        Fleet::template(TSCONFIG)
    );
}

#[test]
fn the_same_lines_changed_by_the_team_and_the_template_conflict() {
    let fleet = Fleet::v0();
    let ci = fleet.file("main", CI).unwrap();
    fleet.edit_on_main(&[(
        CI,
        &ci.replace(OLD_CI_LINE, "      - run: npm ci --ignore-scripts\n"),
    )]);
    let done = fleet.upgrade();
    assert_eq!(done.outcome, Outcome::Created);
    assert_eq!(Fleet::change(&done, CI), Change::Conflict);
    assert_eq!(done.conflicts.len(), 1);
    assert_eq!(done.conflicts[0].path, CI);
    assert_eq!(done.conflicts[0].kind, ConflictKind::Content);
    let text = fleet.on_branch(CI).unwrap();
    assert!(regen::has_markers(text.as_bytes()), "{text}");
    assert!(text.contains("--ignore-scripts") && text.contains(NEW_CI_LINE));
    let listed = fleet.on_branch(fleet::SHARED_CONFLICTS_FILE).unwrap();
    assert!(listed.contains(CI), "{listed}");
    // The fleet's checks fail on both until resolved.
    let found = regen::unresolved(fleet.root(), &[]).unwrap();
    assert_eq!(found, [CI, fleet::SHARED_CONFLICTS_FILE]);
    // Everything else is upgraded.
    assert_eq!(
        fleet.on_branch(TSCONFIG).unwrap(),
        Fleet::template(TSCONFIG)
    );
    let pull_request = upgrade::pull_request(
        &done,
        &ToolIdentity {
            version: "0.0.1".to_owned(),
            commit: "tool-1".to_owned(),
        },
    );
    assert!(
        pull_request.contains("## Conflicts to resolve"),
        "{pull_request}"
    );
}

#[test]
fn commits_on_the_branch_that_are_not_the_tools_are_not_discarded() {
    let fleet = Fleet::v0();
    fleet.upgrade();
    let r = fleet.root();
    util::write(&r.join("docs/fix.md"), "A fix on the branch.\n").unwrap();
    git(r, &["add", "--all"]);
    git(r, &["commit", "--quiet", "--no-verify", "-m", "Fix"]);
    git(r, &["checkout", "--quiet", "main"]);
    let error = fleet.try_upgrade(&Options::default()).unwrap_err();
    assert!(
        error.to_string().contains("Merge the pull request first"),
        "{error}"
    );
    let tip = git(r, &["rev-parse", upgrade::BRANCH]);
    // Squash-merged with the branch left in place: the person's commit is not reachable from
    // main, but main holds the template, so there is nothing to write and nothing to refuse.
    git(r, &["merge", "--quiet", "--squash", upgrade::BRANCH]);
    git(r, &["commit", "--quiet", "--no-verify", "-m", "Squashed"]);
    let done = fleet.upgrade();
    assert_eq!(done.outcome, Outcome::UpToDate);
    assert!(
        done.notes.iter().any(|n| n.contains("left as it is")),
        "{:?}",
        done.notes
    );
    assert_eq!(git(r, &["rev-parse", upgrade::BRANCH]), tip);
}

#[test]
fn a_fleet_without_a_record_or_a_first_commit_of_v0_needs_a_base() {
    let fleet = Fleet::v0();
    let first = git(fleet.root(), &["rev-parse", "main"]);
    git(
        fleet.root(),
        &[
            "commit",
            "--quiet",
            "--amend",
            "--no-verify",
            "-m",
            "Initial",
        ],
    );
    let error = fleet.try_upgrade(&Options::default()).unwrap_err();
    assert!(error.to_string().contains("--base"), "{error}");
    let done = fleet
        .try_upgrade(&Options {
            base: Some(first),
            ..Options::default()
        })
        .unwrap();
    assert_eq!(done.template.base_from, BaseSource::Option);
    assert_eq!(Fleet::change(&done, CI), Change::Updated);
}

#[test]
fn a_recorded_template_that_is_not_fetched_names_the_fetch_needed() {
    let fleet = Fleet::v0();
    let done = fleet.upgrade();
    fleet.squash_merge();
    // A fleet brought to an older template than this tool's (here: the v0 template's tree, which
    // nothing on main reaches), whose tool branch the clone below does not fetch.
    let record = fleet.file("main", fleet::TEMPLATE_RECORD).unwrap();
    fleet.edit_on_main(&[(
        fleet::TEMPLATE_RECORD,
        &record.replace(&done.template.to, &done.template.base),
    )]);
    let clone = tempfile::tempdir().unwrap();
    let target = clone.path().join("fleet");
    let output = Command::new("git")
        .args([
            "clone",
            "--quiet",
            "--no-local",
            "--single-branch",
            "--branch",
            "main",
        ])
        .arg(fleet.root())
        .arg(&target)
        .output()
        .unwrap();
    assert!(output.status.success());
    for (key, value) in [
        ("user.name", "Maintainer"),
        ("user.email", "maintainer@example.invalid"),
    ] {
        git(&target, &["config", key, value]);
    }
    let error = upgrade::upgrade(
        &target,
        &Request {
            packages: fleet.packages.path(),
            tool: ToolIdentity {
                version: "0.0.1".to_owned(),
                commit: "tool-1".to_owned(),
            },
            options: &Options::default(),
        },
        &mut |_| Ok(()),
    )
    .unwrap_err();
    let fetch = format!(
        "git fetch origin {}:{}",
        fleet::TEMPLATE_BRANCH,
        fleet::TEMPLATE_BRANCH
    );
    assert!(error.to_string().contains(&fetch), "{error}");
}

#[test]
fn a_fleet_two_templates_behind_is_merged_from_its_record_in_one_step() {
    // The record names template A, the fleet's; a template B came out and was never taken; the
    // current one is C. The merge's base is A and its other side C: B is not needed, its changes
    // arrive with C's, and the team's change since A is kept.
    let fleet = Fleet::v0();
    let r = fleet.root();
    let g = rfm_run::git::Git::new(r);
    let blobs: Vec<(String, String)> = old_template()
        .into_iter()
        .map(|(path, text)| (path, g.write_blob(text.as_bytes()).unwrap()))
        .collect();
    let template_a = g.tree_from_blobs(&blobs).unwrap();
    let commit = git(
        r,
        &[
            "commit-tree",
            &template_a,
            "-m",
            &format!("Template A\n\n{}: fleet", upgrade::TRAILER),
        ],
    );
    git(
        r,
        &[
            "update-ref",
            &format!("refs/heads/{}", fleet::TEMPLATE_BRANCH),
            &commit,
        ],
    );
    let record = TemplateRecord::new(
        &template_a,
        ToolIdentity {
            version: "0.0.0".to_owned(),
            commit: "tool-0".to_owned(),
        },
    );
    let eslint = fleet.file("main", ESLINT).unwrap();
    let eslint_edit = format!("{eslint}// The team's rule.\n");
    fleet.edit_on_main(&[
        (
            fleet::TEMPLATE_RECORD,
            &format!("{}\n", serde_json::to_string_pretty(&record).unwrap()),
        ),
        (ESLINT, &eslint_edit),
    ]);
    let done = fleet.upgrade();
    assert_eq!(done.template.base_from, BaseSource::Record);
    assert_eq!(done.template.base, template_a);
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    for (path, bytes) in fleet::template_files().unwrap() {
        let want = if path == ESLINT {
            eslint_edit.clone()
        } else {
            String::from_utf8(bytes).unwrap()
        };
        assert_eq!(
            fleet.on_branch(&path).as_deref(),
            Some(want.as_str()),
            "{path}"
        );
    }
    assert_eq!(fleet.on_branch("scripts/old.mjs"), None);
}
