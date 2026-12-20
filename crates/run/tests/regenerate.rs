//! Regeneration in a fleet (architecture, section 10): a new migration of an app keeps the hand
//! edits made to it since the last one.
//!
//! Every test builds a fleet repository in a temporary directory and lands apps with
//! [`rfm_run::land::land`], as `rayfin-migrate run` does, without npm (the install is a no-op)
//! and without network. `change_exercise` is the end-to-end specification; the other tests take
//! one case each.

#![allow(clippy::unwrap_used, reason = "test helpers")]

use std::path::{Path, PathBuf};
use std::process::Command;

use rfm_ir::catalog::{
    CATALOG_VERSION, CatalogEntry, CatalogSource, Fingerprints, Generation, LifecycleState,
    MergeMethod, StoredEntry, Verdict, parse_entry,
};
use rfm_ir::gates::{CheckScope, ConflictKind, GateId, ToolIdentity};
use rfm_run::land::{self, LandOptions, Landed, Request};
use rfm_run::{Error, fleet, library, util};
use tempfile::TempDir;

/// Runs git in `root`; panics on failure.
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

/// A fleet repository with `main`, holding the kit built from [`Fleet::packages`].
struct Fleet {
    root: TempDir,
    packages: TempDir,
    outputs: TempDir,
    generation: usize,
}

const SLUG: &str = "orders";
const APP: &str = "apps/orders";

impl Fleet {
    fn new() -> Self {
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
        util::write(&r.join(".gitattributes"), "* text=auto eol=lf\n").unwrap();
        util::write(&r.join("package.json"), "{\"name\":\"fleet\"}\n").unwrap();
        fleet::write_kit(r, packages.path(), "tool-1").unwrap();
        git(r, &["add", "--all"]);
        git(r, &["commit", "--quiet", "--no-verify", "-m", "Fleet v0"]);
        Self {
            root,
            packages,
            outputs: tempfile::tempdir().unwrap(),
            generation: 0,
        }
    }

    fn root(&self) -> &Path {
        self.root.path()
    }

    /// Writes a tool output (an app directory) with these files.
    fn output(&mut self, files: &[(&str, &str)]) -> PathBuf {
        self.generation += 1;
        let dir = self.outputs.path().join(format!("gen-{}", self.generation));
        for (path, text) in files {
            util::write(&util::join(&dir, path), text).unwrap();
        }
        dir
    }

    fn try_land(&self, slug: &str, app: &Path, options: &LandOptions) -> Result<Landed, Error> {
        let clean = |text: &str| text.to_owned();
        land::land(
            self.root(),
            Request {
                slug,
                app,
                packages: self.packages.path(),
                kit_commit: "tool-1",
                entry: entry(slug),
                clean: &clean,
                options,
            },
            &mut |_| Ok(()),
        )
    }

    /// Lands `app` and commits the landing as `rayfin-migrate run` does.
    fn land(&self, app: &Path) -> Landed {
        let landed = self.try_land(SLUG, app, &LandOptions::default()).unwrap();
        if landed.changed {
            self.commit_landing(SLUG);
        }
        landed
    }

    fn commit_landing(&self, slug: &str) {
        let r = self.root();
        util::write(
            &r.join(format!("apps/{slug}/migration/scorecard.json")),
            "{}\n",
        )
        .unwrap();
        git(r, &["add", "--all"]);
        let message = format!("Migrate {slug}\n\n{}: {slug}\n", land::TRAILER);
        git(r, &["commit", "--quiet", "--no-verify", "-m", &message]);
    }

    /// Squash-merges the pull request branch into `main` and deletes the branch, as GitHub's
    /// "Squash and merge" with automatic branch deletion does.
    fn squash_merge(&self, slug: &str) {
        let r = self.root();
        let branch = format!("migrate/{slug}");
        git(r, &["checkout", "--quiet", "main"]);
        git(r, &["merge", "--quiet", "--squash", &branch]);
        git(r, &["commit", "--quiet", "--no-verify", "-m", "Squashed"]);
        git(r, &["branch", "--quiet", "-D", &branch]);
    }

    /// Merges the pull request branch with a merge commit and keeps the branch.
    fn merge_commit(&self, slug: &str) {
        let r = self.root();
        git(r, &["checkout", "--quiet", "main"]);
        git(
            r,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "-m",
                "Merge",
                &format!("migrate/{slug}"),
            ],
        );
    }

    /// A commit on `main`, as a maintainer pushing a hand edit: `None` deletes the file.
    fn edit_on_main(&self, edits: &[(&str, Option<&str>)]) {
        let r = self.root();
        git(r, &["checkout", "--quiet", "main"]);
        for (path, text) in edits {
            let file = util::join(r, path);
            match text {
                Some(text) => util::write(&file, text).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
        }
        git(r, &["add", "--all"]);
        git(r, &["commit", "--quiet", "--no-verify", "-m", "Hand edit"]);
    }

    /// A file as committed at `rev`.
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

    fn branch_file(&self, path: &str) -> Option<String> {
        self.file(&format!("migrate/{SLUG}"), path)
    }

    fn catalog(&self, rev: &str) -> CatalogEntry {
        let text = self.file(rev, &format!("catalog/{SLUG}.yaml")).unwrap();
        match parse_entry(&text).unwrap() {
            StoredEntry::Current(entry) => *entry,
            StoredEntry::Older(_) => panic!("an entry of an earlier format"),
        }
    }
}

fn entry(slug: &str) -> CatalogEntry {
    CatalogEntry {
        version: CATALOG_VERSION,
        upgraded: None,
        slug: slug.to_owned(),
        title: "Orders".to_owned(),
        state: LifecycleState::Validated,
        verdict: Verdict::Pass,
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
        gates: rfm_ir::catalog::REQUIRED_GATES
            .iter()
            .map(|g| rfm_ir::catalog::CatalogGate {
                gate: g.gate,
                mode: g.mode,
                outcome: rfm_ir::catalog::CatalogOutcome::Pass,
            })
            .collect(),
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

/// The generated example app's files (synthetic, committed in this repository).
fn example_app() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/generated-app");
    util::files(&root, &fleet::is_app_tree)
        .unwrap()
        .into_iter()
        .map(|file| {
            let bytes = util::read(&util::join(&root, &file)).unwrap();
            let text = String::from_utf8(bytes)
                .unwrap_or_default()
                .replace("\r\n", "\n");
            (file, text)
        })
        .filter(|(_, text)| !text.is_empty())
        .collect()
}

fn as_refs(files: &[(String, String)]) -> Vec<(&str, &str)> {
    files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect()
}

/// Replaces `from` (which must be there) with `to` in the file at `path`.
fn change(files: &mut [(String, String)], path: &str, from: &str, to: &str) {
    let file = files.iter_mut().find(|(p, _)| p == path).unwrap();
    assert!(file.1.contains(from), "{path} holds {from:?}");
    file.1 = file.1.replacen(from, to, 1);
}

const SHEET: &str = "packages/frontend/src/sheets/SalesByRegion.tsx";
const QUERY: &str = "packages/frontend/src/queries/sales-by-region.dax";

/// The specification of regeneration, end to end: land an app, merge it, edit it by hand on
/// `main`, change the tool's output, migrate again. The result holds both.
#[test]
fn change_exercise() {
    let mut fleet = Fleet::new();

    // 1. The first migration: the tool's output as is, on migrate/orders.
    let v1 = example_app();
    let out = fleet.output(&as_refs(&v1));
    let first = fleet.land(&out);
    assert_eq!(first.regeneration.method, MergeMethod::First);
    assert!(first.regeneration.conflicts.is_empty() && !first.regeneration.hand_edits);
    assert_eq!(first.entry.state, LifecycleState::Validated);
    let baseline_1 = first.regeneration.baseline.clone();
    // The untouched output is a commit on generated/orders, and its tree is the baseline.
    assert_eq!(
        git(fleet.root(), &["rev-parse", "generated/orders^{tree}"]),
        baseline_1
    );
    assert_eq!(
        fleet
            .catalog("migrate/orders")
            .generation
            .baseline
            .as_deref(),
        Some(baseline_1.as_str())
    );

    // 2. Review merges it (squash) and deletes the branch.
    fleet.squash_merge(SLUG);

    // 3. A maintainer edits a sheet component and a query on main.
    let sheet = fleet.file("main", &format!("{APP}/{SHEET}")).unwrap();
    let query = fleet.file("main", &format!("{APP}/{QUERY}")).unwrap();
    let layer = "<Layer mark=\"bar\" tooltipText={defaultTooltip(region, sales)} band={0.75} />";
    assert!(sheet.contains(layer), "{sheet}");
    assert!(query.contains("ORDER BY [Region]"));
    fleet.edit_on_main(&[
        (
            &format!("{APP}/{SHEET}"),
            Some(&sheet.replace(layer, "<Layer mark=\"bar\" />")),
        ),
        (
            &format!("{APP}/{QUERY}"),
            Some(&query.replace("ORDER BY [Region]", "ORDER BY [SUM(Sales)] DESC")),
        ),
    ]);

    // 4. The tool improves: other lines of the same two files change, the source map (the
    //    tool's own) changes and a new file is generated.
    let mut v2 = v1.clone();
    change(
        &mut v2,
        SHEET,
        "/** Worksheet 'Sales by Region'.",
        "/** Worksheet 'Sales by Region' (regenerated).",
    );
    change(
        &mut v2,
        QUERY,
        "SUM('Orders'[Sales])",
        "SUMX('Orders', 'Orders'[Sales])",
    );
    let map = v2
        .iter_mut()
        .find(|(p, _)| p == "migration/source-map.json")
        .unwrap();
    map.1 = "{\"regenerated\": true}\n".to_owned();
    v2.push((
        "packages/frontend/src/queries/README.md".to_owned(),
        "Queries.\n".to_owned(),
    ));
    let out = fleet.output(&as_refs(&v2));

    // 5. The second migration.
    let second = fleet.land(&out);
    let regen = &second.regeneration;
    assert_eq!(regen.method, MergeMethod::ThreeWay);
    assert_eq!(
        regen.previous_baseline.as_deref(),
        Some(baseline_1.as_str())
    );
    assert!(regen.hand_edits, "the hand edits are in the result");
    assert!(regen.conflicts.is_empty(), "{:?}", regen.conflicts);

    // The sheet holds the hand edit and the tool's change.
    let sheet = fleet.branch_file(&format!("{APP}/{SHEET}")).unwrap();
    assert!(
        sheet.contains("<Layer mark=\"bar\" />") && !sheet.contains(layer),
        "{sheet}"
    );
    assert!(sheet.contains("(regenerated)"), "{sheet}");
    // So does the query.
    let query = fleet.branch_file(&format!("{APP}/{QUERY}")).unwrap();
    assert!(query.contains("ORDER BY [SUM(Sales)] DESC"), "{query}");
    assert!(query.contains("SUMX('Orders', 'Orders'[Sales])"), "{query}");
    // The tool's directory and the new file are the tool's.
    assert_eq!(
        fleet
            .branch_file(&format!("{APP}/migration/source-map.json"))
            .unwrap(),
        "{\"regenerated\": true}\n"
    );
    assert!(
        fleet
            .branch_file(&format!("{APP}/packages/frontend/src/queries/README.md"))
            .is_some()
    );
    // Everything else is unchanged, but the library dependency: the fleet's copy.
    for (path, text) in &v1 {
        if [SHEET, QUERY, "migration/source-map.json"].contains(&path.as_str()) {
            continue;
        }
        let expected =
            library::set_dependency(text, library::COPY_SPEC).unwrap_or_else(|| text.clone());
        assert_eq!(
            fleet.branch_file(&format!("{APP}/{path}")).as_deref(),
            Some(expected.as_str()),
            "{path}"
        );
    }

    // The catalog entry records the new baseline (the tool's untouched output, without the hand
    // edits), and says the app is generated, not validated: what lands is not what was gated.
    let catalog = fleet.catalog("migrate/orders");
    assert_eq!(
        catalog.generation.baseline.as_deref(),
        Some(regen.baseline.as_str())
    );
    assert_ne!(regen.baseline, baseline_1);
    assert_eq!(catalog.state, LifecycleState::Generated);
    let merge = catalog.generation.merge.unwrap();
    assert_eq!(merge.method, MergeMethod::ThreeWay);
    // generated/orders has both generations, the second on the first.
    assert_eq!(
        git(fleet.root(), &["rev-parse", "generated/orders~1^{tree}"]),
        baseline_1
    );
    assert_eq!(
        git(fleet.root(), &["rev-parse", "generated/orders^{tree}"]),
        regen.baseline
    );
    // Only the app is checked.
    assert_eq!(
        second.scope,
        CheckScope::App {
            app: SLUG.to_owned()
        }
    );
}

/// A small app: three files and the tool's directory.
fn small(a: &str, b: &str) -> Vec<(String, String)> {
    vec![
        ("src/a.ts".to_owned(), a.to_owned()),
        ("src/b.ts".to_owned(), b.to_owned()),
        ("README.md".to_owned(), "An app.\n".to_owned()),
        ("migration/source-map.json".to_owned(), "{}\n".to_owned()),
    ]
}

const A: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
const B: &str = "alpha\nbeta\ngamma\n";

/// Lands `small(A, B)` and squash-merges it; returns the fleet.
fn merged() -> Fleet {
    let mut fleet = Fleet::new();
    let out = fleet.output(&as_refs(&small(A, B)));
    fleet.land(&out);
    fleet.squash_merge(SLUG);
    fleet
}

#[test]
fn no_hand_edits_take_the_new_output() {
    let mut fleet = merged();
    let new = small(&A.replace("two", "TWO"), B);
    let out = fleet.output(&as_refs(&new));
    let landed = fleet.land(&out);
    assert!(!landed.regeneration.hand_edits && landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/a.ts")).unwrap(),
        A.replace("two", "TWO")
    );
    assert_eq!(
        fleet.catalog("migrate/orders").state,
        LifecycleState::Validated
    );
}

#[test]
fn the_same_output_again_lands_nothing() {
    let mut fleet = merged();
    let out = fleet.output(&as_refs(&small(A, B)));
    let landed = fleet.try_land(SLUG, &out, &LandOptions::default()).unwrap();
    assert!(landed.nothing && !landed.changed);
    assert_eq!(git(fleet.root(), &["branch", "--show-current"]), "main");
    assert!(git(fleet.root(), &["branch", "--list", "migrate/orders"]).is_empty());
}

#[test]
fn hand_edits_the_tool_did_not_touch_are_kept() {
    let mut fleet = merged();
    fleet.edit_on_main(&[
        (
            &format!("{APP}/src/b.ts"),
            Some("alpha\nBETA (by hand)\ngamma\n"),
        ),
        (
            &format!("{APP}/src/a.ts"),
            Some(&A.replace("six", "SIX (by hand)")),
        ),
    ]);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.hand_edits && landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/a.ts")).unwrap(),
        A.replace("two", "TWO").replace("six", "SIX (by hand)")
    );
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/b.ts")).unwrap(),
        "alpha\nBETA (by hand)\ngamma\n"
    );
}

#[test]
fn a_hand_edit_and_a_tool_change_to_the_same_lines_conflict() {
    let mut fleet = merged();
    fleet.edit_on_main(&[(
        &format!("{APP}/src/a.ts"),
        Some(&A.replace("four", "FOUR (by hand)")),
    )]);
    let out = fleet.output(&as_refs(&small(&A.replace("four", "4 (tool)"), B)));
    let landed = fleet.land(&out);
    let conflicts = &landed.regeneration.conflicts;
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].path, "src/a.ts");
    assert_eq!(conflicts[0].kind, ConflictKind::Content);
    // The file holds both versions and the base between markers, for a person or an agent.
    let a = fleet.branch_file(&format!("{APP}/src/a.ts")).unwrap();
    assert!(
        a.contains("<<<<<<< rayfin-migrate/main\nFOUR (by hand)\n"),
        "{a}"
    );
    assert!(a.contains("||||||| rayfin-migrate/baseline\nfour\n"), "{a}");
    assert!(
        a.contains("=======\n4 (tool)\n>>>>>>> rayfin-migrate/generated\n"),
        "{a}"
    );
    // The conflicts are listed in the app, so that the fleet's checks fail until resolved.
    let list = fleet
        .branch_file(&format!("{APP}/{}", land::CONFLICTS_FILE))
        .unwrap();
    assert!(
        list.contains("\"src/a.ts\"") && list.contains("\"content\""),
        "{list}"
    );
    assert_eq!(
        rfm_run::regen::unresolved(fleet.root(), &[SLUG.to_owned()]).unwrap(),
        [
            format!("{APP}/migration/conflicts.json"),
            format!("{APP}/src/a.ts")
        ]
    );
    assert_eq!(
        fleet.catalog("migrate/orders").state,
        LifecycleState::Generated
    );
}

#[test]
fn a_file_the_tool_no_longer_generates_is_deleted_unless_edited_by_hand() {
    // b.ts is no longer generated and was not edited: deleted.
    let mut fleet = merged();
    let mut new = small(A, B);
    new.retain(|(p, _)| p != "src/b.ts");
    let out = fleet.output(&as_refs(&new));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert!(fleet.branch_file(&format!("{APP}/src/b.ts")).is_none());

    // When it was edited by hand: a conflict, the hand-edited file kept between markers.
    let mut fleet = merged();
    fleet.edit_on_main(&[(&format!("{APP}/src/b.ts"), Some("alpha\nedited\ngamma\n"))]);
    let out = fleet.output(&as_refs(&new));
    let landed = fleet.land(&out);
    let conflicts = &landed.regeneration.conflicts;
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].kind, ConflictKind::ModifyDelete);
    let b = fleet.branch_file(&format!("{APP}/src/b.ts")).unwrap();
    assert!(b.starts_with("<<<<<<< rayfin-migrate/main"), "{b}");
    assert!(b.contains("alpha\nedited\ngamma\n"), "{b}");
    assert!(
        b.contains("=======\n>>>>>>> rayfin-migrate/generated"),
        "{b}"
    );
}

#[test]
fn a_file_deleted_by_hand_that_the_tool_changed_conflicts() {
    let mut fleet = merged();
    fleet.edit_on_main(&[(&format!("{APP}/src/b.ts"), None)]);
    // Unchanged by the tool: stays deleted.
    let out = fleet.output(&as_refs(&small(&A.replace("one", "ONE"), B)));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert!(fleet.branch_file(&format!("{APP}/src/b.ts")).is_none());
    // Changed by the tool: a conflict.
    let out = fleet.output(&as_refs(&small(A, "alpha\nBETA\ngamma\n")));
    let landed = fleet.try_land(SLUG, &out, &LandOptions::default()).unwrap();
    assert_eq!(landed.regeneration.conflicts.len(), 1);
    assert_eq!(
        landed.regeneration.conflicts[0].kind,
        ConflictKind::DeleteModify
    );
}

#[test]
fn a_file_added_by_hand_is_kept() {
    let mut fleet = merged();
    fleet.edit_on_main(&[(
        &format!("{APP}/src/mine.ts"),
        Some("export const mine = 1;\n"),
    )]);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/mine.ts")).unwrap(),
        "export const mine = 1;\n"
    );
}

#[test]
fn the_accepted_deviations_are_kept_beside_hand_edits_and_are_not_one() {
    let mut fleet = merged();
    let deviations = "version: 1\naccepted:\n  - gate: g4a\n    mode: fixture\n    subject: Sheet\n    check: mark\n    reason: redrawn on purpose\n    acceptedBy: A. Person\n";
    let path = format!("{APP}/{}", rfm_run::accepted::FILE);
    fleet.edit_on_main(&[
        (&path, Some(deviations)),
        (
            &format!("{APP}/src/a.ts"),
            Some(&A.replace("six", "SIX (by hand)")),
        ),
    ]);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert!(landed.regeneration.hand_edits);
    assert_eq!(fleet.branch_file(&path).unwrap(), deviations);
    // The file changed by hand is the app's; the person's deviations are not an edit of it.
    assert_eq!(
        landed.regeneration.changed_by_hand,
        vec!["src/a.ts".to_owned()]
    );
}
#[test]
fn a_file_added_by_hand_that_the_tool_now_generates() {
    // The same content: no conflict.
    let mut fleet = merged();
    fleet.edit_on_main(&[(&format!("{APP}/src/c.ts"), Some("same\n"))]);
    let mut new = small(A, B);
    new.push(("src/c.ts".to_owned(), "same\n".to_owned()));
    let out = fleet.output(&as_refs(&new));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/c.ts")).unwrap(),
        "same\n"
    );

    // Different content: an add/add conflict, both versions between markers.
    let mut fleet = merged();
    fleet.edit_on_main(&[(&format!("{APP}/src/c.ts"), Some("mine\n"))]);
    let mut new = small(A, B);
    new.push(("src/c.ts".to_owned(), "theirs\n".to_owned()));
    let out = fleet.output(&as_refs(&new));
    let landed = fleet.land(&out);
    let conflicts = &landed.regeneration.conflicts;
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].kind, ConflictKind::AddAdd);
    let c = fleet.branch_file(&format!("{APP}/src/c.ts")).unwrap();
    assert!(
        c.contains("mine") && c.contains("theirs") && c.contains("<<<<<<< "),
        "{c}"
    );
}

#[test]
fn the_tool_directory_takes_the_new_output() {
    let mut fleet = merged();
    fleet.edit_on_main(&[(
        &format!("{APP}/migration/source-map.json"),
        Some("{\"mine\":1}\n"),
    )]);
    let mut new = small(A, B);
    new[3].1 = "{\"new\":1}\n".to_owned();
    let out = fleet.output(&as_refs(&new));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet
            .branch_file(&format!("{APP}/migration/source-map.json"))
            .unwrap(),
        "{\"new\":1}\n"
    );
}

#[test]
fn the_accepted_deviations_are_always_mains_and_never_the_tools() {
    let deviations = "version: 1\naccepted:\n  - gate: g5\n    subject: Board\n    check: idleLoad\n    reason: cold start\n    acceptedBy: A. Person\n";
    let path = format!("{APP}/{}", rfm_run::accepted::FILE);
    let mut fleet = merged();
    fleet.edit_on_main(&[(&path, Some(deviations))]);
    // A new output with a tool change: the person's file survives the merge, unconflicted, and
    // is not a hand edit of the app.
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert!(!landed.regeneration.hand_edits);
    assert_eq!(fleet.branch_file(&path).unwrap(), deviations);

    // An output that carries the file is refused: the tool never writes one.
    let mut fleet = merged();
    let mut new = small(A, B);
    new.push((rfm_run::accepted::FILE.to_owned(), deviations.to_owned()));
    let out = fleet.output(&as_refs(&new));
    let error = fleet
        .try_land(SLUG, &out, &LandOptions::default())
        .unwrap_err();
    assert!(error.to_string().contains("never by the tool"), "{error}");
}

#[test]
fn an_app_deleted_on_main_is_refused() {
    let mut fleet = merged();
    let r = fleet.root().to_path_buf();
    git(&r, &["rm", "-r", "--quiet", APP]);
    git(
        &r,
        &["commit", "--quiet", "--no-verify", "-m", "Remove the app"],
    );
    let out = fleet.output(&as_refs(&small(A, B)));
    let error = fleet
        .try_land(SLUG, &out, &LandOptions::default())
        .unwrap_err();
    assert!(error.to_string().contains("deleted on main"), "{error}");
    assert_eq!(git(&r, &["status", "--porcelain"]), "");
    // Removing the catalog entry too lands the app as a first generation.
    git(&r, &["rm", "--quiet", &format!("catalog/{SLUG}.yaml")]);
    git(
        &r,
        &["commit", "--quiet", "--no-verify", "-m", "Forget the app"],
    );
    let landed = fleet.land(&out);
    assert_eq!(landed.regeneration.method, MergeMethod::First);
}

#[test]
fn a_retired_app_is_refused() {
    let mut fleet = merged();
    let catalog = fleet.file("main", &format!("catalog/{SLUG}.yaml")).unwrap();
    assert!(catalog.contains("state: \"validated\""), "{catalog}");
    fleet.edit_on_main(&[(
        &format!("catalog/{SLUG}.yaml"),
        Some(&catalog.replace("state: \"validated\"", "state: \"retired\"")),
    )]);
    let out = fleet.output(&as_refs(&small(A, B)));
    let error = fleet
        .try_land(SLUG, &out, &LandOptions::default())
        .unwrap_err();
    assert!(error.to_string().contains("retired"), "{error}");
}

#[test]
fn a_state_set_by_people_is_kept() {
    let mut fleet = merged();
    let catalog = fleet.file("main", &format!("catalog/{SLUG}.yaml")).unwrap();
    fleet.edit_on_main(&[(
        &format!("catalog/{SLUG}.yaml"),
        Some(&catalog.replace("state: \"validated\"", "state: \"owned\"")),
    )]);
    let out = fleet.output(&as_refs(&small(&A.replace("one", "ONE"), B)));
    fleet.land(&out);
    assert_eq!(fleet.catalog("migrate/orders").state, LifecycleState::Owned);
}

/// The app's entry on `main` evaluated G5 and the connector path (a run with `--deploy`); a later
/// run that did not evaluate them does not land as a pass.
#[test]
fn a_pass_that_skips_a_gate_an_earlier_run_evaluated_is_not_fully_evaluated() {
    let mut fleet = merged();
    let catalog = fleet.file("main", &format!("catalog/{SLUG}.yaml")).unwrap();
    let mut deployed = entry(SLUG);
    for gate in [GateId::G5, GateId::Connector] {
        deployed.gates.push(rfm_ir::catalog::CatalogGate {
            gate,
            mode: None,
            outcome: rfm_ir::catalog::CatalogOutcome::Pass,
        });
    }
    let gates = deployed.to_yaml().unwrap();
    let gates = &gates[gates.find("gates:").unwrap()..gates.find("fingerprints:").unwrap()];
    let start = catalog.find("gates:").unwrap();
    let end = catalog.find("fingerprints:").unwrap();
    fleet.edit_on_main(&[(
        &format!("catalog/{SLUG}.yaml"),
        Some(&format!("{}{gates}{}", &catalog[..start], &catalog[end..])),
    )]);
    let out = fleet.output(&as_refs(&small(&A.replace("one", "ONE"), B)));
    let landed = fleet.land(&out);
    let entry = fleet.catalog("migrate/orders");
    assert_eq!(entry.verdict, Verdict::NotFullyEvaluated);
    assert_eq!(entry.state, LifecycleState::Generated);
    assert_eq!(
        entry
            .not_evaluated
            .iter()
            .map(rfm_ir::catalog::GateRef::label)
            .collect::<Vec<_>>(),
        ["G5", "Deployed connector"]
    );
    assert!(
        landed
            .notes
            .iter()
            .any(|n| n.contains("did not evaluate G5, Deployed connector")),
        "{:?}",
        landed.notes
    );
}

/// Writes the app on `main` with a catalog entry of fleet v0 (no baseline).
fn fleet_v0(fleet: &Fleet, app: &[(String, String)]) {
    let r = fleet.root().to_path_buf();
    for (path, text) in app {
        util::write(&util::join(&r, &format!("{APP}/{path}")), text).unwrap();
    }
    util::write(
        &r.join(format!("catalog/{SLUG}.yaml")),
        "# written by fleet v0\nversion: 1\nslug: \"orders\"\ntitle: \"Orders\"\ngates:\n  \"G4b (fixture)\": pass\n",
    )
    .unwrap();
    git(&r, &["add", "--all"]);
    git(
        &r,
        &[
            "commit",
            "--quiet",
            "--no-verify",
            "-m",
            "Migrate Orders (orders)\n\nGenerated by rayfin-migrate 0.0.0 at old.",
        ],
    );
}

#[test]
fn an_app_of_fleet_v0_merges_two_ways() {
    let mut fleet = Fleet::new();
    fleet_v0(&fleet, &small(A, B));
    fleet.edit_on_main(&[(&format!("{APP}/src/b.ts"), Some("alpha\nedited\ngamma\n"))]);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    // No baseline: every difference between main and the new output is a conflict; nothing is
    // silently overwritten or silently kept.
    assert_eq!(landed.regeneration.method, MergeMethod::TwoWay);
    let paths: Vec<&str> = landed
        .regeneration
        .conflicts
        .iter()
        .map(|c| c.path.as_str())
        .collect();
    assert_eq!(paths, ["src/a.ts", "src/b.ts"]);
    assert!(landed.notes.iter().any(|n| n.contains("--baseline")));
    // The entry is rewritten in the current format, with a baseline for the next migration.
    let catalog = fleet.catalog("migrate/orders");
    assert_eq!(
        catalog.generation.baseline.as_deref(),
        Some(landed.regeneration.baseline.as_str())
    );
}

#[test]
fn an_app_of_fleet_v0_merges_three_ways_from_a_named_baseline() {
    let mut fleet = Fleet::new();
    fleet_v0(&fleet, &small(A, B));
    let landing = git(fleet.root(), &["rev-parse", "main"]);
    fleet.edit_on_main(&[(&format!("{APP}/src/b.ts"), Some("alpha\nedited\ngamma\n"))]);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let options = LandOptions {
        baseline: Some(landing),
        ..LandOptions::default()
    };
    let landed = fleet.try_land(SLUG, &out, &options).unwrap();
    fleet.commit_landing(SLUG);
    assert_eq!(landed.regeneration.method, MergeMethod::ThreeWay);
    assert!(landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/b.ts")).unwrap(),
        "alpha\nedited\ngamma\n"
    );
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/a.ts")).unwrap(),
        A.replace("two", "TWO")
    );
}

#[test]
fn a_missing_baseline_names_the_fetch_needed() {
    let fleet = merged();
    // A fresh clone that fetched main only.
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
    git(&target, &["config", "user.name", "Clone"]);
    git(&target, &["config", "user.email", "clone@example.invalid"]);
    let mut outputs = Fleet::new();
    let out = outputs.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let clean = |text: &str| text.to_owned();
    let error = land::land(
        &target,
        Request {
            slug: SLUG,
            app: &out,
            packages: fleet.packages.path(),
            kit_commit: "tool-1",
            entry: entry(SLUG),
            clean: &clean,
            options: &LandOptions::default(),
        },
        &mut |_| Ok(()),
    )
    .unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("git fetch origin generated/orders:generated/orders"),
        "{message}"
    );
    // Nothing was written.
    assert_eq!(git(&target, &["status", "--porcelain"]), "");
    assert_eq!(git(&target, &["branch", "--show-current"]), "main");
    assert!(git(&target, &["branch", "--list", "generated/orders"]).is_empty());
}

#[test]
fn merged_with_a_merge_commit_and_the_branch_kept() {
    let mut fleet = Fleet::new();
    let out = fleet.output(&as_refs(&small(A, B)));
    fleet.land(&out);
    fleet.merge_commit(SLUG);
    fleet.edit_on_main(&[(&format!("{APP}/src/b.ts"), Some("alpha\nedited\ngamma\n"))]);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/b.ts")).unwrap(),
        "alpha\nedited\ngamma\n"
    );
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/a.ts")).unwrap(),
        A.replace("two", "TWO")
    );
    // The new branch is cut from main: one commit on it.
    let count = git(
        fleet.root(),
        &["rev-list", "--count", "main..migrate/orders"],
    );
    assert_eq!(count, "1");
}

#[test]
fn repairs_on_the_branch_before_a_squash_merge_are_hand_edits() {
    let mut fleet = Fleet::new();
    let out = fleet.output(&as_refs(&small(A, B)));
    fleet.land(&out);
    // A repair on the pull request branch, then squash and delete.
    let r = fleet.root().to_path_buf();
    util::write(
        &r.join(format!("{APP}/src/b.ts")),
        "alpha\nrepaired\ngamma\n",
    )
    .unwrap();
    git(&r, &["commit", "--quiet", "--no-verify", "-am", "Repair"]);
    fleet.squash_merge(SLUG);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    assert!(landed.regeneration.hand_edits && landed.regeneration.conflicts.is_empty());
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/b.ts")).unwrap(),
        "alpha\nrepaired\ngamma\n"
    );
}

#[test]
fn unmerged_repairs_on_the_branch_are_not_discarded() {
    let mut fleet = Fleet::new();
    let out = fleet.output(&as_refs(&small(A, B)));
    fleet.land(&out);
    let r = fleet.root().to_path_buf();
    util::write(
        &r.join(format!("{APP}/src/b.ts")),
        "alpha\nrepaired\ngamma\n",
    )
    .unwrap();
    git(&r, &["commit", "--quiet", "--no-verify", "-am", "Repair"]);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let error = fleet
        .try_land(SLUG, &out, &LandOptions::default())
        .unwrap_err();
    assert!(error.to_string().contains("Repair"), "{error}");
}

#[test]
fn landing_again_before_merging_replaces_the_tools_commit() {
    let mut fleet = Fleet::new();
    let out = fleet.output(&as_refs(&small(A, B)));
    fleet.land(&out);
    let out = fleet.output(&as_refs(&small(&A.replace("two", "TWO"), B)));
    let landed = fleet.land(&out);
    assert_eq!(landed.regeneration.method, MergeMethod::First);
    let count = git(
        fleet.root(),
        &["rev-list", "--count", "main..migrate/orders"],
    );
    assert_eq!(count, "1");
    assert_eq!(
        fleet.branch_file(&format!("{APP}/src/a.ts")).unwrap(),
        A.replace("two", "TWO")
    );
}

/// Another app lands and merges first, so that the fleet's library has a user.
fn with_other_app(fleet: &mut Fleet) {
    let out = fleet.output(&as_refs(&small(A, B)));
    let landed = fleet
        .try_land("other", &out, &LandOptions::default())
        .unwrap();
    assert!(landed.changed);
    fleet.commit_landing("other");
    fleet.squash_merge("other");
}

#[test]
fn a_library_change_under_other_apps_needs_consent() {
    let mut fleet = Fleet::new();
    with_other_app(&mut fleet);
    // The tool's library is now different from the fleet's.
    util::write(
        &fleet.packages.path().join("kit/dist/index.js"),
        "export const kit = 2;\n",
    )
    .unwrap();
    let out = fleet.output(&as_refs(&small(A, B)));
    let error = fleet
        .try_land(SLUG, &out, &LandOptions::default())
        .unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("--update-library") && message.contains("other"),
        "{message}"
    );
    assert_eq!(git(fleet.root(), &["status", "--porcelain"]), "");
    assert!(git(fleet.root(), &["branch", "--list", "generated/orders"]).is_empty());

    // With consent, the library is a commit of its own, before the app's.
    let options = LandOptions {
        update_library: true,
        ..LandOptions::default()
    };
    let landed = fleet.try_land(SLUG, &out, &options).unwrap();
    fleet.commit_landing(SLUG);
    assert!(landed.library.changed);
    assert_eq!(landed.library.affected, ["other"]);
    assert_eq!(landed.library.from.as_deref(), Some("tool-1"));
    assert!(matches!(landed.scope, CheckScope::All { .. }));
    let log = git(
        fleet.root(),
        &["log", "--format=%s", "main..migrate/orders"],
    );
    let subjects: Vec<&str> = log.lines().collect();
    assert_eq!(subjects.len(), 2, "{log}");
    let kit_only = git(
        fleet.root(),
        &[
            "diff",
            "--name-only",
            "migrate/orders~2",
            "migrate/orders~1",
        ],
    );
    assert!(
        kit_only.lines().all(|p| p.starts_with("packages/kit/")),
        "{kit_only}"
    );
}

#[test]
fn a_library_change_with_no_other_app_needs_no_consent() {
    let mut fleet = Fleet::new();
    util::write(
        &fleet.packages.path().join("kit/dist/index.js"),
        "export const kit = 2;\n",
    )
    .unwrap();
    let out = fleet.output(&as_refs(&small(A, B)));
    let landed = fleet.land(&out);
    assert!(landed.library.changed && landed.library.affected.is_empty());
    let count = git(
        fleet.root(),
        &["rev-list", "--count", "main..migrate/orders"],
    );
    assert_eq!(count, "2");
}

#[test]
fn the_checks_cover_the_landed_app_unless_shared_files_change() {
    let mut fleet = Fleet::new();
    with_other_app(&mut fleet);
    let out = fleet.output(&as_refs(&small(A, B)));
    let landed = fleet.land(&out);
    assert_eq!(
        landed.scope,
        CheckScope::App {
            app: SLUG.to_owned()
        }
    );
}

/// An install as npm's writes the lockfile of the project it installs: here, the manifests
/// under it, so that a lockfile shared by several apps would differ with every app landed.
fn stub_install(dir: &Path) -> Result<(), Error> {
    let manifests = util::files(dir, &|path, is_dir| {
        if is_dir {
            !path.ends_with("node_modules")
        } else {
            path.ends_with("package.json")
        }
    })?;
    util::write(&dir.join("package-lock.json"), manifests.join("\n") + "\n")
}

#[test]
fn apps_landed_from_the_same_main_merge_in_any_order_without_conflicts() {
    let mut fleet = Fleet::new();
    let r = fleet.root().to_path_buf();
    let main = git(&r, &["rev-parse", "main"]);
    let slugs = ["app-1", "app-2", "app-3", "app-4", "app-5"];
    // Every landing is cut from the same main, as pull requests opened together are.
    for slug in slugs {
        let mut files = small(A, B);
        files.push((
            "package.json".to_owned(),
            format!("{{\"name\":\"{slug}\",\"workspaces\":[\"packages/*\"]}}\n"),
        ));
        files.push((
            "packages/frontend/package.json".to_owned(),
            "{\"dependencies\":{\"@rayfin-migrate/kit\":\"0.0.0\"}}\n".to_owned(),
        ));
        let out = fleet.output(&as_refs(&files));
        let clean = |text: &str| text.to_owned();
        let landed = land::land(
            &r,
            Request {
                slug,
                app: &out,
                packages: fleet.packages.path(),
                kit_commit: "tool-1",
                entry: entry(slug),
                clean: &clean,
                options: &LandOptions::default(),
            },
            &mut stub_install,
        )
        .unwrap();
        assert_eq!(
            landed.scope,
            CheckScope::App {
                app: slug.to_owned()
            }
        );
        fleet.commit_landing(slug);
        git(&r, &["checkout", "--quiet", "main"]);
        assert_eq!(git(&r, &["rev-parse", "main"]), main);
        // The landing touched only the app and its catalog entry: the app's own lockfile is in the
        // app.
        let touched = git(
            &r,
            &["diff", "--name-only", "main", &format!("migrate/{slug}")],
        );
        assert!(
            touched
                .lines()
                .all(|p| p.starts_with(&format!("apps/{slug}/"))
                    || p == format!("catalog/{slug}.yaml")),
            "{touched}"
        );
        assert!(touched.contains(&format!("apps/{slug}/package-lock.json")));
    }
    for slug in slugs {
        git(
            &r,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "-m",
                "Merge",
                &format!("migrate/{slug}"),
            ],
        );
    }
    assert_eq!(git(&r, &["status", "--porcelain"]), "");

    // A lockfile npm wrote again by hand is not a hand edit, and the next migration keeps no
    // record of it in the baseline.
    util::write(&r.join("apps/app-1/package-lock.json"), "reinstalled\n").unwrap();
    git(
        &r,
        &["commit", "--quiet", "--no-verify", "-am", "npm install"],
    );
    let mut files = small(A, "alpha\nbeta\nGAMMA\n");
    files.push((
        "package.json".to_owned(),
        "{\"name\":\"app-1\",\"workspaces\":[\"packages/*\"]}\n".to_owned(),
    ));
    files.push((
        "packages/frontend/package.json".to_owned(),
        "{\"dependencies\":{\"@rayfin-migrate/kit\":\"0.0.0\"}}\n".to_owned(),
    ));
    let out = fleet.output(&as_refs(&files));
    let clean = |text: &str| text.to_owned();
    let landed = land::land(
        &r,
        Request {
            slug: "app-1",
            app: &out,
            packages: fleet.packages.path(),
            kit_commit: "tool-1",
            entry: entry("app-1"),
            clean: &clean,
            options: &LandOptions::default(),
        },
        &mut stub_install,
    )
    .unwrap();
    assert!(!landed.regeneration.hand_edits);
    assert!(landed.regeneration.conflicts.is_empty());
    let baseline = git(
        &r,
        &["ls-tree", "--name-only", &landed.regeneration.baseline],
    );
    assert!(
        !baseline.lines().any(|p| p == "package-lock.json"),
        "{baseline}"
    );
    // The landing installed the app again: its lockfile is npm's, not the hand-written one.
    fleet.commit_landing("app-1");
    assert_eq!(
        fleet
            .file("migrate/app-1", "apps/app-1/package-lock.json")
            .as_deref(),
        Some("package.json\npackages/frontend/package.json\n")
    );
}
