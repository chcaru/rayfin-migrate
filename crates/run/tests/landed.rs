//! The gates on the app as it lands ([`rfm_run::landed`]), run for real: a fleet created by the
//! tool, the example app landed and merged, then regenerated twice over hand edits on `main`, one
//! that keeps G6 green and one that breaks it, with an accepted deviation for the broken check.
//! The same gates on the tool's untouched output are the reference the scorecard compares with.
//! Not part of the default test run: it installs npm packages and builds the app three times.
//!
//! ```text
//! cargo test -p rfm-run --test landed -- --ignored --nocapture
//! ```
//!
//! needs Node 24 on `PATH` and the kit and the assembler built (`npm run build` at the
//! repository root); G4b and G4a also need a browser, and without one they are not evaluated,
//! which the test allows.

#![allow(clippy::unwrap_used, reason = "test harness")]

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use rfm_ir::app::AppInput;
use rfm_ir::catalog::{
    CATALOG_VERSION, CatalogEntry, CatalogSource, Fingerprints, Generation, LifecycleState,
    MergeMethod, Verdict,
};
use rfm_ir::gates::{GateCard, GateId, GateOutcome, ToolIdentity};
use rfm_ir::oracle::OracleCapture;
use rfm_run::fleet::{self, Checkout};
use rfm_run::land::{self, LandOptions, Landed, Request};
use rfm_run::{accepted, landed, util};
use rfm_validate::gates::toolchain::NodeToolchain;

const SLUG: &str = "golden-orders";
const SHEET: &str = "packages/frontend/src/sheets/SalesByRegion.tsx";

fn repo(path: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

/// The example app as the tool wrote it, with a line added to its README for each later
/// generation: a change of the tool's that touches no file a person edits.
fn output(dir: &Path, generation: usize) {
    let root = repo("examples/generated-app");
    for file in util::files(&root, &fleet::is_app_tree).unwrap() {
        let mut text = util::read_text(&util::join(&root, &file))
            .unwrap()
            .replace("\r\n", "\n");
        if file == "README.md" && generation > 1 {
            text = format!("{}\n\nGeneration {generation}.\n", text.trim_end());
        }
        util::write(&util::join(dir, &file), text).unwrap();
    }
}

fn entry() -> CatalogEntry {
    CatalogEntry {
        version: CATALOG_VERSION,
        upgraded: None,
        slug: SLUG.to_owned(),
        title: SLUG.to_owned(),
        state: LifecycleState::Validated,
        verdict: Verdict::Pass,
        source: CatalogSource {
            workbook: format!("{SLUG}.twbx"),
            content_sha256: Some("00".repeat(32)),
            file_sha256: None,
            view: None,
        },
        generation: Generation {
            tool: ToolIdentity {
                version: "0.0.0".to_owned(),
                commit: "landed".to_owned(),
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

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

struct Fleet<'a> {
    checkout: Checkout,
    packages: &'a Path,
    toolchain: &'a NodeToolchain,
    outputs: &'a Path,
    input: AppInput,
    capture: OracleCapture,
}

impl Fleet<'_> {
    fn root(&self) -> &Path {
        self.checkout.root()
    }

    /// Lands generation `n` of the tool's output; the landing is left staged on the branch.
    fn land(&self, n: usize) -> Landed {
        let out = self.outputs.join(format!("gen-{n}"));
        output(&out, n);
        let clean = |text: &str| text.to_owned();
        self.checkout
            .land(
                Request {
                    slug: SLUG,
                    app: &out,
                    packages: self.packages,
                    kit_commit: "landed",
                    entry: entry(),
                    clean: &clean,
                    options: &LandOptions::default(),
                },
                self.toolchain,
            )
            .unwrap()
    }

    fn commit_landing(&self) {
        let message = self.root().join(".git").join("RFM_TEST_MESSAGE");
        util::write(
            &message,
            format!("Migrate {SLUG}\n\n{}: {SLUG}\n", land::TRAILER),
        )
        .unwrap();
        self.checkout
            .commit_landing(SLUG, "{}\n", "", &message)
            .unwrap();
    }

    /// Runs the gates on the landed app, as `run`'s `landed-gates` step does.
    fn gates(&self, landed: &Landed) -> landed::Run {
        let deviations = accepted::read(self.root(), SLUG);
        landed::run(&landed::Request {
            root: self.root(),
            slug: SLUG,
            input: &self.input,
            capture: Some(&self.capture),
            geography: None,
            view: &rfm_validate::gates::g4::TableauView::absent(),
            toolchain: self.toolchain,
            assembler: self.packages.join("assembler/dist/cli.js"),
            regeneration: &landed.regeneration,
            accepted: Some(&deviations),
            modules: None,
        })
        .unwrap()
    }

    /// A commit on `main` by a person: `edit` rewrites the sheet, `extra` adds files.
    fn edit_on_main(&self, edit: impl Fn(&str) -> String, extra: &[(&str, &str)]) {
        let root = self.root();
        git(root, &["checkout", "--quiet", "main"]);
        let path = root.join("apps").join(SLUG).join(SHEET);
        let text = util::read_text(&path).unwrap();
        util::write(&path, edit(&text)).unwrap();
        for (file, text) in extra {
            util::write(&root.join(file), *text).unwrap();
        }
        git(root, &["add", "--all"]);
        git(
            root,
            &["commit", "--quiet", "--no-verify", "-m", "Hand edit"],
        );
    }
}

fn card(run: &landed::Run, gate: GateId) -> GateCard {
    run.gates
        .gates
        .iter()
        .find(|c| c.gate == gate)
        .cloned()
        .unwrap()
}

#[test]
#[ignore = "installs npm packages and builds the app three times: minutes; run with --ignored"]
fn the_gates_judge_the_merged_app_and_the_landed_g6_cannot_be_accepted() {
    let toolchain = NodeToolchain::find().unwrap();
    let packages = repo("packages");
    assert!(
        packages.join("kit/dist").is_dir() && packages.join("assembler/dist/cli.js").is_file(),
        "build the kit and the assembler first: npm run build"
    );
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("fleet");
    std::fs::create_dir_all(&root).unwrap();
    let started = Instant::now();
    let (checkout, _) =
        Checkout::open_or_create(&root, &packages, "landed", &toolchain, &mut |_| {}).unwrap();
    for (key, value) in [
        ("user.name", "Maintainer"),
        ("user.email", "maintainer@example.invalid"),
    ] {
        git(&root, &["config", key, value]);
    }
    let golden = repo("crates/assemble/tests/golden");
    let fleet = Fleet {
        checkout,
        packages: &packages,
        toolchain: &toolchain,
        outputs: &dir.path().join("out"),
        input: serde_json::from_str(&util::read_text(&golden.join("app-input.json")).unwrap())
            .unwrap(),
        capture: serde_json::from_str(&util::read_text(&golden.join("capture.json")).unwrap())
            .unwrap(),
    };

    // The first migration, merged.
    let first = fleet.land(1);
    assert_eq!(first.regeneration.method, MergeMethod::First);
    assert!(landed::not_needed(Some(&first.regeneration), false).is_some());
    // The reference: the same gates on the tool's untouched output, as the run's own gates judge
    // it. Whatever they find there (the golden fixtures do not pass every G4 check), a hand edit
    // that changes nothing they measure must find the same.
    let output = fleet.gates(&first).gates.gates;
    let on_output = |gate: GateId| output.iter().find(|c| c.gate == gate).unwrap().clone();
    assert_eq!(on_output(GateId::G6).outcome, Some(GateOutcome::Pass));
    fleet.commit_landing();
    git(&root, &["checkout", "--quiet", "main"]);
    git(
        &root,
        &[
            "merge",
            "--quiet",
            "--no-ff",
            "-m",
            "Merge",
            "migrate/golden-orders",
        ],
    );
    eprintln!(
        "fleet created, first landing merged: {:.1} s",
        util::seconds(started)
    );

    // A hand edit that keeps G6 green: a comment in a sheet.
    fleet.edit_on_main(
        |text| format!("// Reviewed with the sales team.\n{text}"),
        &[],
    );
    let started = Instant::now();
    let second = fleet.land(2);
    assert!(second.regeneration.hand_edits && second.regeneration.conflicts.is_empty());
    assert_eq!(second.regeneration.changed_by_hand, [SHEET]);
    let sheet = util::read_text(&root.join("apps").join(SLUG).join(SHEET)).unwrap();
    assert!(sheet.starts_with("// Reviewed with the sales team.\n"));
    let readme = util::read_text(&root.join("apps").join(SLUG).join("README.md")).unwrap();
    assert!(readme.ends_with("Generation 2.\n"));
    assert_eq!(
        landed::not_needed(Some(&second.regeneration), !second.changed),
        None
    );
    let green = fleet.gates(&second);
    eprintln!(
        "green edit: {:.1} s, {:?}",
        util::seconds(started),
        green.gates.gates
    );
    let g6 = card(&green, GateId::G6);
    assert_eq!(g6.outcome, Some(GateOutcome::Pass), "{:?}", green.gates);
    assert_eq!(g6.reason, None, "the gates left files in the app");
    assert!(
        green
            .gates
            .failed_checks
            .iter()
            .all(|c| c.gate != GateId::G6)
    );
    for gate in [GateId::G4b, GateId::G4a] {
        let landed = card(&green, gate);
        let output = on_output(gate);
        assert_eq!(
            (landed.outcome, landed.passing),
            (output.outcome, output.passing),
            "{gate:?}"
        );
    }
    // Nothing is listed as changed by hand: the comment changes no gate's outcome.
    assert!(landed::differ(&green.gates.gates, &output).is_empty());
    assert_eq!(green.reports.len(), 3);
    // The gates leave nothing behind for the landing's commit but the landing itself.
    assert!(
        !git(&root, &["status", "--porcelain", "--untracked-files=all"])
            .lines()
            .any(|l| l.contains("node_modules") || l.contains("/dist")),
    );
    fleet.commit_landing();

    // A hand edit that breaks the type check, committed on main with an entry that tries to
    // accept the failure: the landed G6 is a fleet check, which nothing can accept.
    let deviations = "version: 1\naccepted:\n  - gate: g6\n    subject: app\n    check: typecheck\n    \
        reason: A test of a check that cannot be accepted.\n    acceptedBy: A. Person\n";
    let deviation_file = accepted::path(SLUG);
    fleet.edit_on_main(
        |text| format!("{text}\nexport const broken: number = \"not a number\";\n"),
        &[(deviation_file.as_str(), deviations)],
    );
    let started = Instant::now();
    let third = fleet.land(3);
    assert!(third.regeneration.hand_edits && third.regeneration.conflicts.is_empty());
    // The deviation file is the person's, kept from main, and not a hand edit of the app.
    assert_eq!(third.regeneration.changed_by_hand, [SHEET]);
    assert_eq!(
        util::read_text(&root.join(&deviation_file)).unwrap(),
        deviations
    );
    let broken = fleet.gates(&third);
    eprintln!(
        "broken edit: {:.1} s, {:?}",
        util::seconds(started),
        broken.gates
    );
    let g6 = card(&broken, GateId::G6);
    assert_eq!(g6.outcome, Some(GateOutcome::Fail));
    assert_eq!(g6.accepted, None);
    let typecheck = broken
        .gates
        .failed_checks
        .iter()
        .find(|c| c.gate == GateId::G6 && c.check == "typecheck")
        .unwrap();
    assert_eq!(typecheck.subject, "app");
    assert!(typecheck.accepted.is_none(), "{typecheck:?}");
    let differ = landed::differ(&broken.gates.gates, &output);
    assert!(differ.iter().any(|d| d.starts_with("G6")), "{differ:?}");
    let report = &broken
        .reports
        .iter()
        .find(|(path, _)| *path == landed::G6_REPORT)
        .unwrap()
        .1;
    assert_eq!(report["outcome"], "fail");
}
