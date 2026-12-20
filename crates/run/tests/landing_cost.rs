//! The cost of landing one app into a fleet that already holds N apps (architecture, section 10:
//! landing cost must not grow with the fleet). Not part of the default test run: it installs npm
//! packages and builds apps, and takes minutes.
//!
//! ```text
//! cargo test -p rfm-run --test landing_cost -- --ignored --nocapture
//! ```
//!
//! needs Node 24 on `PATH` and the kit built (`npm run build` at the repository root).
//! `RFM_COST_FLEETS` sets the fleet sizes (default `1,10,50`); `RFM_COST_ALL=1` also times the
//! checks over every app, as fleet v0 ran them. The apps are synthetic copies of
//! `examples/generated-app` under different slugs.

#![allow(clippy::unwrap_used, reason = "measurement harness")]

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use rfm_ir::catalog::{
    CATALOG_VERSION, CatalogEntry, CatalogSource, Fingerprints, Generation, LifecycleState, Verdict,
};
use rfm_ir::gates::{CheckScope, ToolIdentity};
use rfm_run::fleet::{self, Checkout};
use rfm_run::land::{LandOptions, Request};
use rfm_run::library::{self, Library};
use rfm_run::util;
use rfm_validate::gates::toolchain::NodeToolchain;

/// The example app's files: text (with LF line endings), or bytes (its fonts).
fn example() -> Vec<(String, Result<String, Vec<u8>>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/generated-app");
    util::files(&root, &fleet::is_app_tree)
        .unwrap()
        .into_iter()
        .map(|file| {
            let bytes = util::read(&util::join(&root, &file)).unwrap();
            let content = String::from_utf8(bytes)
                .map(|text| text.replace("\r\n", "\n"))
                .map_err(std::string::FromUtf8Error::into_bytes);
            (file, content)
        })
        .collect()
}

/// Writes a copy of the example app under `slug` into `dir`.
fn synthetic(example: &[(String, Result<String, Vec<u8>>)], slug: &str, dir: &Path) {
    let upper = slug.replace('-', "_").to_uppercase();
    for (file, content) in example {
        let path = util::join(dir, file);
        match content {
            Ok(text) => {
                let text = text
                    .replace("golden-orders", slug)
                    .replace("GOLDEN_ORDERS", &upper);
                util::write(&path, text).unwrap();
            }
            Err(bytes) => util::write(&path, bytes).unwrap(),
        }
    }
}

fn entry(slug: &str) -> CatalogEntry {
    CatalogEntry {
        version: CATALOG_VERSION,
        upgraded: None,
        slug: slug.to_owned(),
        title: slug.to_owned(),
        state: LifecycleState::Validated,
        verdict: Verdict::Pass,
        source: CatalogSource {
            workbook: format!("{slug}.twbx"),
            content_sha256: Some("00".repeat(32)),
            file_sha256: None,
            view: None,
        },
        generation: Generation {
            tool: ToolIdentity {
                version: "0.0.0".to_owned(),
                commit: "cost".to_owned(),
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

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Runs npm in the fleet and returns the seconds it took.
fn npm(root: &Path, toolchain: &NodeToolchain, args: &[&str]) -> f64 {
    let started = Instant::now();
    fleet::npm(root, toolchain, args, &format!("npm {}", args.join(" "))).unwrap();
    util::seconds(started)
}

/// A fleet, `dir/fleet`, whose main holds `size` apps, each pinned to the fleet's library copy as
/// a landing pins it (not installed: a landing installs only its own app), with the shared
/// workspace installed and its lockfile committed.
fn fleet_with(
    example: &[(String, Result<String, Vec<u8>>)],
    packages: &Path,
    toolchain: &NodeToolchain,
    dir: &Path,
    size: usize,
) -> Checkout {
    let root = dir.join("fleet");
    std::fs::create_dir_all(&root).unwrap();
    let (checkout, _) =
        Checkout::open_or_create(&root, packages, "cost", toolchain, &mut |_| {}).unwrap();
    for (key, value) in [
        ("user.name", "Cost"),
        ("user.email", "cost@example.invalid"),
    ] {
        git(&root, &["config", key, value]);
    }
    for i in 0..size {
        let slug = format!("app-{i:02}");
        let app = root.join(format!("apps/{slug}"));
        synthetic(example, &slug, &app);
        library::pin_app_dir(&app, &Library::Copy, "").unwrap();
    }
    fleet::install(&root, toolchain).unwrap();
    git(&root, &["add", "--all"]);
    git(&root, &["commit", "--quiet", "--no-verify", "-m", "N apps"]);
    checkout
}

/// A fleet of `size` apps ([`fleet_with`]) and one more app (`new-app`) landed and committed on
/// its branch, which the checkout is left on. Only the landing is timed by callers: the fleet's
/// setup is not.
fn land_one_more(
    example: &[(String, Result<String, Vec<u8>>)],
    packages: &Path,
    toolchain: &NodeToolchain,
    dir: &Path,
    size: usize,
) -> (rfm_run::land::Landed, Checkout) {
    let checkout = fleet_with(example, packages, toolchain, dir, size);
    let landed = land_app(&checkout, example, packages, toolchain, dir, "new-app");
    (landed, checkout)
}

/// Lands a synthetic app `slug` from the fleet's main and commits it on `migrate/<slug>`.
fn land_app(
    checkout: &Checkout,
    example: &[(String, Result<String, Vec<u8>>)],
    packages: &Path,
    toolchain: &NodeToolchain,
    dir: &Path,
    slug: &str,
) -> rfm_run::land::Landed {
    let out = dir.join(format!("out-{slug}"));
    synthetic(example, slug, &out);
    let clean = |text: &str| text.to_owned();
    let landed = checkout
        .land(
            Request {
                slug,
                app: &out,
                packages,
                kit_commit: "cost",
                entry: entry(slug),
                clean: &clean,
                options: &LandOptions::default(),
            },
            toolchain,
        )
        .unwrap();
    let message = dir.join("message.txt");
    util::write(&message, format!("Migrate {slug}\n")).unwrap();
    checkout
        .commit_landing(slug, "{}\n", "<!doctype html>\n", &message)
        .unwrap();
    landed
}

/// What the fleet's CI checks for the checkout's branch against main: `scripts/affected.mjs`, as
/// the workflow runs it on a pull request (its base is main's tip).
fn affected_in_ci(root: &Path, toolchain: &NodeToolchain) -> String {
    let output = Command::new(&toolchain.node)
        .arg("scripts/affected.mjs")
        .arg("main")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Landing the second app, and the tenth, checks that app only: locally (the landing's scope)
/// and in CI (`affected.mjs` on the branch). The landing writes the app's own lockfile and
/// leaves the shared one as it is.
///
/// ```text
/// cargo test -p rfm-run --test landing_cost the_next_app_checks_only_itself -- --ignored
/// ```
#[test]
#[ignore = "installs npm packages: minutes; run with --ignored"]
fn the_next_app_checks_only_itself() {
    let toolchain = NodeToolchain::find().unwrap();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    assert!(
        packages.join("kit/dist").is_dir(),
        "build the kit first: npm run build"
    );
    let example = example();
    for size in [1, 9] {
        let dir = tempfile::tempdir().unwrap();
        let (landed, _checkout) = land_one_more(&example, &packages, &toolchain, dir.path(), size);
        let app = CheckScope::App {
            app: "new-app".to_owned(),
        };
        assert_eq!(landed.scope, app, "app {} of the fleet", size + 1);
        let root = dir.path().join("fleet");
        let lockfile = Command::new("git")
            .args(["diff", "--quiet", "main", "HEAD", "--", "package-lock.json"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(lockfile.success(), "the landing leaves the shared lockfile");
        assert!(root.join("apps/new-app/package-lock.json").is_file());
        assert_eq!(
            affected_in_ci(&root, &toolchain),
            "new-app",
            "app {}",
            size + 1
        );
    }
}

/// Five apps landed from the same main, as five pull requests opened together, merge one after
/// the other with no conflict (each app's lockfile is its own), and each merged app installs from
/// its lockfile and typechecks.
///
/// ```text
/// cargo test -p rfm-run --test landing_cost five_landings -- --ignored --nocapture
/// ```
#[test]
#[ignore = "installs npm packages: minutes; run with --ignored"]
fn five_landings_from_one_main_merge_without_conflicts() {
    let toolchain = NodeToolchain::find().unwrap();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    assert!(
        packages.join("kit/dist").is_dir(),
        "build the kit first: npm run build"
    );
    let example = example();
    let dir = tempfile::tempdir().unwrap();
    let checkout = fleet_with(&example, &packages, &toolchain, dir.path(), 1);
    let root = dir.path().join("fleet");
    let slugs = ["app-a", "app-b", "app-c", "app-d", "app-e"];
    let mut rows = Vec::new();
    for slug in slugs {
        git(&root, &["checkout", "--quiet", "main"]);
        let started = Instant::now();
        let landed = land_app(&checkout, &example, &packages, &toolchain, dir.path(), slug);
        let seconds = util::seconds(started);
        assert_eq!(
            landed.scope,
            CheckScope::App {
                app: slug.to_owned()
            }
        );
        assert_eq!(affected_in_ci(&root, &toolchain), slug);
        rows.push(format!("| {slug} | {seconds:.1} |"));
    }
    git(&root, &["checkout", "--quiet", "main"]);
    for slug in slugs {
        let branch = format!("migrate/{slug}");
        git(
            &root,
            &["merge", "--quiet", "--no-ff", "-m", "Merge", &branch],
        );
    }
    // Each app's installation from its landing still holds on the merged main: the fleet's checks
    // would not install it again.
    let names = slugs.map(str::to_owned);
    assert!(fleet::apps_installed(&root, &names).unwrap());
    let started = Instant::now();
    let installed = npm(
        &root,
        &toolchain,
        &[&["run", "ci:apps", "--"][..], &slugs].concat(),
    );
    let typecheck = npm(
        &root,
        &toolchain,
        &[&["run", "typecheck", "--"][..], &slugs].concat(),
    );
    eprintln!(
        "\n| Landed (each from the same main) | land, with the app's install (s) |\n|---|---|\n{}\n\n\
         merged with no conflict; npm ci in the five apps {installed:.1} s, typecheck {typecheck:.1} s \
         ({:.1} s)",
        rows.join("\n"),
        util::seconds(started)
    );
}

#[test]
#[ignore = "installs npm packages and builds apps: minutes; run with --ignored"]
fn landing_cost() {
    let toolchain = NodeToolchain::find().unwrap();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    assert!(
        packages.join("kit/dist").is_dir(),
        "build the kit first: npm run build"
    );
    let sizes: Vec<usize> = std::env::var("RFM_COST_FLEETS")
        .unwrap_or_else(|_| "1,10,50".to_owned())
        .split(',')
        .map(|n| n.trim().parse().unwrap())
        .collect();
    let all = std::env::var("RFM_COST_ALL").is_ok_and(|v| v == "1");
    let example = example();
    let mut rows = Vec::new();
    for size in sizes {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("fleet");
        let started = Instant::now();
        let (landed, _checkout) = land_one_more(&example, &packages, &toolchain, dir.path(), size);
        let land = util::seconds(started);
        assert_eq!(
            landed.scope,
            CheckScope::App {
                app: "new-app".to_owned()
            }
        );
        let started = Instant::now();
        assert!(
            rfm_run::regen::unresolved(&root, &["new-app".to_owned()])
                .unwrap()
                .is_empty()
        );
        let conflicts = util::seconds(started);
        // As the fleet's checks do: the landing installed the shared workspace and the app from
        // the same manifests and lockfiles, so neither is installed again (its time is in `land`).
        let only = ["--", "new-app"];
        let apps = ["new-app".to_owned()];
        assert!(fleet::installed(&root).unwrap(), "the shared workspace");
        assert!(fleet::apps_installed(&root, &apps).unwrap(), "the app");
        let install = 0.0;
        let typecheck = npm(
            &root,
            &toolchain,
            &[&["run", "typecheck"][..], &only].concat(),
        );
        let lint = npm(&root, &toolchain, &[&["run", "lint"][..], &only].concat());
        let test = npm(&root, &toolchain, &[&["test"][..], &only].concat());
        let build = npm(&root, &toolchain, &[&["run", "build"][..], &only].concat());
        let mut row = format!(
            "| {size} | {land:.1} | {conflicts:.2} | {install:.1} | {typecheck:.1} | {lint:.1} | {test:.1} | {build:.1} | {:.1} |",
            land + conflicts + install + typecheck + lint + test + build
        );
        if all {
            let typecheck = npm(&root, &toolchain, &["run", "typecheck"]);
            let lint = npm(&root, &toolchain, &["run", "lint"]);
            let test = npm(&root, &toolchain, &["test"]);
            let build = npm(&root, &toolchain, &["run", "build"]);
            row.push_str(&format!(
                " every app: {:.1} (typecheck {typecheck:.1}, lint {lint:.1}, test {test:.1}, build {build:.1}) |",
                typecheck + lint + test + build
            ));
        }
        eprintln!("{row}");
        rows.push(row);
    }
    eprintln!(
        "\n| Apps in the fleet | land (with its installs) | conflicts | install (skipped: the landing's) | typecheck | lint | test | build | total (s) |\n|---|---|---|---|---|---|---|---|---|"
    );
    for row in rows {
        eprintln!("{row}");
    }
}

/// A catalog entry in format 1, as fleet v0 wrote it.
fn v1_entry(slug: &str) -> String {
    format!(
        "version: 1\nslug: \"{slug}\"\ntitle: \"{slug}\"\nsource:\n  workbook: \"{slug}.twbx\"\n  \
         sha256: \"{}\"\ntool:\n  version: \"0.0.0\"\n  commit: \"cost-0\"\ngates:\n  \"G6\": pass\n\
         fingerprints:\n  scheme: 1\n  worksheets: []\n  calcs: []\n",
        "01".repeat(32)
    )
}

/// The cost of `fleet upgrade` on a fleet of N apps whose library copy, workflow and catalog
/// entries are older than the tool's: every part of an upgrade has work to do.
/// `RFM_COST_NO_CHECKS=1` leaves out the checks over every app.
///
/// ```text
/// cargo test -p rfm-run --test landing_cost upgrade_cost -- --ignored --nocapture
/// ```
#[test]
#[ignore = "installs npm packages and builds apps: minutes; run with --ignored"]
fn upgrade_cost() {
    let toolchain = NodeToolchain::find().unwrap();
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    assert!(
        packages.join("kit/dist").is_dir(),
        "build the kit first: npm run build"
    );
    let sizes: Vec<usize> = std::env::var("RFM_COST_FLEETS")
        .unwrap_or_else(|_| "1,10,50".to_owned())
        .split(',')
        .map(|n| n.trim().parse().unwrap())
        .collect();
    let example = example();
    let mut rows = Vec::new();
    for size in sizes {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("fleet");
        std::fs::create_dir_all(&root).unwrap();
        Checkout::open_or_create(&root, &packages, "cost", &toolchain, &mut |_| {}).unwrap();
        for (key, value) in [
            ("user.name", "Cost"),
            ("user.email", "cost@example.invalid"),
        ] {
            git(&root, &["config", key, value]);
        }
        for i in 0..size {
            let slug = format!("app-{i:02}");
            synthetic(&example, &slug, &root.join(format!("apps/{slug}")));
            util::write(&root.join(format!("catalog/{slug}.yaml")), v1_entry(&slug)).unwrap();
        }
        // An older tool's library copy and workflow.
        let index = root.join("packages/kit/dist/index.js");
        let mut kit = util::read_text(&index).unwrap();
        kit.push_str("// an older build\n");
        util::write(&index, kit).unwrap();
        let ci = root.join(".github/workflows/ci.yml");
        let workflow = util::read_text(&ci).unwrap();
        util::write(
            &ci,
            workflow.replacen("npm ci --no-audit --no-fund", "npm ci", 1),
        )
        .unwrap();
        fleet::install(&root, &toolchain).unwrap();
        git(&root, &["add", "--all"]);
        git(&root, &["commit", "--quiet", "--no-verify", "-m", "N apps"]);

        let options = rfm_run::upgrade::Options::default();
        let started = Instant::now();
        let upgraded = rfm_run::upgrade::upgrade(
            &root,
            &rfm_run::upgrade::Request {
                packages: &packages,
                tool: ToolIdentity {
                    version: "0.0.1".to_owned(),
                    commit: "cost-1".to_owned(),
                },
                options: &options,
            },
            &mut |root| fleet::install(root, &toolchain).map(|_| ()),
        )
        .unwrap();
        let upgrade = util::seconds(started);
        assert!(upgraded.library.changed);
        assert_eq!(upgraded.catalog.len(), size);
        let started = Instant::now();
        let checks = if std::env::var("RFM_COST_NO_CHECKS").is_ok_and(|v| v == "1") {
            Vec::new()
        } else {
            rfm_run::upgrade::checks(&root, &toolchain)
        };
        let checking = util::seconds(started);
        assert!(checks.iter().all(|c| c.passed), "{checks:?}");
        let step = |name: &str| upgraded.seconds.get(name).copied().unwrap_or(0.0);
        let row = format!(
            "| {size} | {:.1} | {:.1} | {:.1} | {:.1} | {upgrade:.1} | {checking:.1} | {:.1} |",
            step("merge"),
            step("library"),
            step("write"),
            step("install"),
            upgrade + checking
        );
        eprintln!("{row}");
        rows.push(row);
    }
    eprintln!(
        "\n| Apps in the fleet | merge | library (with install) | template, catalog | install | upgrade | checks, every app | total (s) |\n|---|---|---|---|---|---|---|---|"
    );
    for row in rows {
        eprintln!("{row}");
    }
}
