//! `rayfin-migrate assemble`: from a workbook and its capture to a generated app that builds and
//! renders what Tableau showed.
//!
//! The stages run in order: extract, resolve, layout and visual planning and the builder
//! ([`rfm_assemble`]) produce the assembly input; the assembler (`packages/assembler`, run with
//! Node) writes the app; then gates G6, G4b and G4a check it, and with a data plan the app's
//! query modules are run in every conformance state ([`rfm_validate::gates::modules`]); with a
//! capture the app's formats are checked against Tableau's summary data (gate G2,
//! [`rfm_validate::gates::g2`]) and, with a data plan too, the app is driven into each captured
//! scenario (gate G3, [`rfm_validate::gates::g3`]; in live mode as well with `--live-model`). The
//! result is a JSON scorecard on stdout. The command fails unless every visible sheet and zone is
//! emitted without a placeholder and every gate passes.
//!
//! The app is written into a scratch *fleet root*, `--out`, laid out as in the app spike
//! (`docs/spikes/app-build-deploy.md`): one npm workspace with the kit under `packages/kit` and
//! each app under `apps/<package>`, installed once. The kit is a copy of this repository's build
//! (its `package.json` without development dependencies, `dist/` and the `src/` its maps point to), so every generated file
//! refers to it by package name only and no absolute path is written anywhere. Several apps can
//! share one fleet root: each app's assembly input and gate reports go to `runs/<package>/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context as _, bail};
use rfm_ir::app::{AppInput, Construct};
use rfm_ir::gates::{
    EvidenceStatus, G4aReport, G4bReport, G6Report, GateOutcome, LibraryLayer, SheetLayer,
};
use rfm_ir::oracle::OracleCapture;
use rfm_validate::gates::toolchain::NodeToolchain;
use rfm_validate::gates::{g3, g4, g6};
use serde::Serialize;

/// Environment variable naming the directory of this repository's TypeScript packages (the kit
/// and the assembler, both built). Defaults to the `packages` directory of the source tree the
/// command was built from.
pub const PACKAGES_ENV: &str = "RFM_PACKAGES_DIR";

/// Arguments of `assemble`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Path of the workbook (.twb or .twbx; the format is detected from the content).
    pub workbook: PathBuf,
    /// An oracle capture of the published workbook (`oracle capture --out`): its data become the
    /// app's fixtures, and the gates compare the rendered app with it.
    #[arg(long, value_name = "CAPTURE")]
    pub capture: Option<PathBuf>,
    /// Tableau's rendered view of the workbook (`oracle evidence --out`): gate G4c compares the
    /// app's text styles, legends, controls, axes and tooltips with it. Defaults to
    /// `<id>.evidence.json` beside the capture `<id>.json`, when there is one.
    #[arg(long, value_name = "EVIDENCE")]
    pub evidence: Option<PathBuf>,
    /// The workbook's data plan (`plan.json`, as `migrate data` writes it): the query modules take
    /// its DAX and result column names, and a sheet whose panes are at different grains draws
    /// each layer from its grain's rows. Without it the query modules are placeholders.
    #[arg(long, value_name = "PLAN")]
    pub data_plan: Option<PathBuf>,
    /// The workbook's conformance states (conformance.json, as migrate data writes it): the
    /// app's own query modules are run in each and compared with the plan's. Defaults to the
    /// conformance.json next to --data-plan, when there is one.
    #[arg(long, value_name = "FILE", requires = "data_plan")]
    pub conformance: Option<PathBuf>,
    /// The fleet root to write the assembly input, the app and the gate reports to; created if
    /// missing and reused across runs.
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,
    /// Stop after generating the app: do not install, build or run the gates. The exit code then
    /// says only whether everything was emitted without a placeholder.
    #[arg(long)]
    pub no_gates: bool,
    /// Run the gates on the app already in the fleet root, as it is (for example after editing it),
    /// instead of writing it afresh.
    #[arg(long, conflicts_with = "no_gates")]
    pub keep_app: bool,
    /// Also run gate G3 in live mode: the app's queries, in each captured scenario, on this
    /// deployed semantic model (a name or an id), the rows it draws judged with G1. Gate G3 runs
    /// in fixture mode whenever there are a data plan and a capture.
    #[arg(long, value_name = "MODEL", requires_all = ["data_plan", "capture"], conflicts_with = "no_gates")]
    pub live_model: Option<String>,
    /// The workspace of --live-model; default from RFM_FABRIC_WORKSPACE_ID or the dev
    /// environment file.
    #[arg(long, requires = "live_model")]
    pub workspace: Option<String>,
    /// Draw map worksheets with the library's experimental map component (outlines bundled with
    /// the app, the basemap drawn from them) instead of a placeholder (`docs/spikes/maps.md`). Not proven against
    /// Tableau.
    #[arg(long)]
    pub experimental_maps: bool,
}

/// What `assemble` prints.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Scorecard {
    workbook: String,
    app: String,
    /// The app's directory, relative to the fleet root.
    app_dir: String,
    passed: bool,
    layers: BTreeMap<&'static str, usize>,
    placeholders: BTreeMap<Construct, usize>,
    gates: Gates,
    dashboards: Vec<DashboardCard>,
    worksheets: Vec<WorksheetCard>,
    diagnostics: BTreeMap<String, usize>,
    /// Wall-clock seconds per stage.
    timings: BTreeMap<String, f64>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Gates {
    #[serde(skip_serializing_if = "Option::is_none")]
    g6: Option<GateOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    g4b: Option<GateOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    g4a: Option<GateOutcome>,
    /// Conformance in the app gates: the app's query modules answer as the plan's in every state.
    #[serde(skip_serializing_if = "Option::is_none")]
    modules: Option<GateOutcome>,
    /// Gate G2: the app's formats write Tableau's summary data as Tableau did.
    #[serde(skip_serializing_if = "Option::is_none")]
    g2: Option<GateOutcome>,
    /// Gate G3 in fixture mode: the app driven into each captured scenario through its own state.
    #[serde(skip_serializing_if = "Option::is_none")]
    g3: Option<GateOutcome>,
    /// Gate G3 in live mode (`--live-model`).
    #[serde(skip_serializing_if = "Option::is_none")]
    g3_live: Option<GateOutcome>,
    /// Rendered fidelity: a failure fails the scorecard; not evaluable (no evidence capture, said
    /// by `evidence`) does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    g4c: Option<GateOutcome>,
    /// Whether G4c compared the app with Tableau's rendered view.
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<EvidenceStatus>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DashboardCard {
    dashboard: String,
    component: String,
    /// A worksheet's page of its own, named as the worksheet, rather than a dashboard's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    tab: bool,
    zones: usize,
    placeholders: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    g4b: Option<GateOutcome>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorksheetCard {
    worksheet: String,
    component: String,
    layer: LibraryLayer,
    #[serde(skip_serializing_if = "Option::is_none")]
    composite: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    blockers: Vec<Construct>,
    /// What the drawn sheet leaves out ([`rfm_ir::app::SheetModule::omissions`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    omissions: Vec<Construct>,
    #[serde(skip_serializing_if = "Option::is_none")]
    g4a: Option<GateOutcome>,
}

/// Runs the command.
pub fn run(args: &Args) -> anyhow::Result<()> {
    let mut timings = BTreeMap::new();
    let started = Instant::now();
    let capture = args
        .capture
        .as_ref()
        .map(|path| -> anyhow::Result<OracleCapture> {
            let bytes = std::fs::read(path)
                .with_context(|| format!("cannot read capture {}", path.display()))?;
            serde_json::from_slice(&bytes)
                .with_context(|| format!("cannot parse capture {}", path.display()))
        })
        .transpose()?;
    let data_plan = args
        .data_plan
        .as_ref()
        .map(|path| -> anyhow::Result<rfm_ir::plan::DataPlan> {
            let bytes = std::fs::read(path)
                .with_context(|| format!("cannot read data plan {}", path.display()))?;
            serde_json::from_slice(&bytes)
                .with_context(|| format!("cannot parse data plan {}", path.display()))
        })
        .transpose()?;
    let mut data = data_plan
        .as_ref()
        .map(rfm_assemble::data::DataQueries::from_plan);
    let prepared = rfm_assemble::stages::prepare(&args.workbook, capture.as_ref())?;
    if let (Some(data), Some(capture)) = (data.as_mut(), capture.as_ref()) {
        let states = rfm_pipeline::scenario::input_states(
            &prepared.model,
            data.inputs(),
            data.actions(),
            capture,
            |w| data.planned(w),
        );
        data.set_states(states);
    }
    let evidence = args
        .evidence
        .clone()
        .or_else(|| args.capture.as_deref().and_then(g4::TableauView::beside));
    let view = evidence
        .as_deref()
        .map_or_else(g4::TableauView::absent, g4::TableauView::load);
    let inputs = prepared
        .inputs(capture.as_ref())
        .with_evidence(view.evidence())
        .with_maps(args.experimental_maps);
    let input = rfm_assemble::build(&data.as_ref().map_or(inputs, |d| inputs.with_data(d)));
    timings.insert("plan".to_owned(), seconds(started));

    let toolchain = NodeToolchain::find()?;
    let packages = packages_dir()?;
    let fleet = Fleet::create(&args.out, &packages)?;
    let run_dir = args.out.join("runs").join(&input.app.package);
    let input_path = run_dir.join("app-input.json");
    write_json(&input_path, &input)?;

    let started = Instant::now();
    let app_dir = fleet.app_dir(&input.app.package);
    if !(args.keep_app && app_dir.is_dir()) {
        fleet.assemble(&toolchain, &input_path, &app_dir)?;
    }
    timings.insert("generate".to_owned(), seconds(started));
    let layers = read_layers(&app_dir)?;

    let mut gates = Gates::default();
    let mut g4b_report: Option<G4bReport> = None;
    let mut g4a_report: Option<G4aReport> = None;
    if !args.no_gates {
        let started = Instant::now();
        fleet.install(&toolchain)?;
        timings.insert("install".to_owned(), seconds(started));

        let env = model_placeholders(&input);
        let g6_run = g6::run(&g6::G6Options {
            app: app_dir.clone(),
            toolchain: toolchain.clone(),
            assembler: packages.join("assembler/dist/cli.js"),
            env: env.clone(),
        });
        for (step, elapsed) in &g6_run.timings {
            let name = serde_json::to_value(step)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            timings.insert(format!("g6.{name}"), elapsed.as_secs_f64());
        }
        write_json(&run_dir.join("reports/g6.json"), &g6_run.report)?;
        gates.g6 = Some(g6_run.report.outcome);

        let fixture_built = fixture_built(&g6_run.report);
        let started = Instant::now();
        let render = g4::render(&g4::RenderOptions {
            input: &input,
            app: app_dir.clone(),
            built: fixture_built,
            evidence: true,
            screenshot: true,
        });
        timings.insert("render".to_owned(), seconds(started));
        let g4b = g4::g4b(&input, capture.as_ref(), &view, &render);
        let g4a = g4::g4a_with_geography(
            &input,
            capture.as_ref(),
            &render,
            &BTreeMap::new(),
            &BTreeMap::new(),
            Some((&prepared.model, &packages)),
        );
        if g4a
            .worksheets
            .iter()
            .any(|w| !w.painted_outlines.is_empty())
        {
            rfm_run::util::write_json(
                &run_dir.join(rfm_run::repair::OUTLINE_MODEL),
                &prepared.model,
            )?;
        }
        let g4c = g4::g4c(&input, &render, &view);
        g4::write_screenshots(&render, &run_dir).context("cannot write the screenshots")?;
        g4::write_comparisons(&input, &render, &view, &run_dir)
            .context("cannot write the reviewer's pictures")?;
        write_json(&run_dir.join("reports/g4b.json"), &g4b)?;
        write_json(&run_dir.join("reports/g4a.json"), &g4a)?;
        write_json(&run_dir.join("reports/g4c.json"), &g4c)?;
        gates.g4b = Some(g4b.outcome);
        gates.g4a = Some(g4a.outcome);
        gates.g4c = Some(g4c.outcome);
        gates.evidence = Some(g4c.evidence.status);
        g4b_report = Some(g4b);
        g4a_report = Some(g4a);

        if let Some(cases) = conformance_cases(args) {
            let started = Instant::now();
            let modules =
                rfm_validate::gates::modules::run(&rfm_validate::gates::modules::ModulesOptions {
                    toolchain: toolchain.clone(),
                    assembler: packages.join("assembler/dist/cli.js"),
                    input: input_path.clone(),
                    app: app_dir.clone(),
                    cases,
                });
            timings.insert("modules".to_owned(), seconds(started));
            write_json(&run_dir.join("reports/modules.json"), &modules)?;
            gates.modules = Some(modules.outcome);
        }

        if let Some(capture) = &args.capture {
            let started = Instant::now();
            let g2 = rfm_validate::gates::g2::run(&rfm_validate::gates::g2::G2Options {
                toolchain: toolchain.clone(),
                assembler: packages.join("assembler/dist/cli.js"),
                input: input_path.clone(),
                app: app_dir.clone(),
                capture: capture.clone(),
                evidence: evidence.clone(),
            });
            timings.insert("g2".to_owned(), seconds(started));
            write_json(&run_dir.join("reports/g2.json"), &g2)?;
            gates.g2 = Some(g2.outcome);
        }

        if let (Some(plan), Some(data), Some(capture)) =
            (data_plan.as_ref(), data.as_ref(), capture.as_ref())
        {
            let cases =
                rfm_assemble::module::g3_cases(&input, data.states(), Some(capture), &layers)?;
            let started = Instant::now();
            let report = g3::run(&g3::G3Options {
                input: &input,
                app: app_dir.clone(),
                built: fixture_built,
                cases: &cases,
                live: None,
                values: None,
            });
            timings.insert("g3".to_owned(), seconds(started));
            write_json(&run_dir.join("reports/g3.fixture.json"), &report)?;
            gates.g3 = Some(report.outcome);
            if let Some(model) = &args.live_model {
                let recorder = Arc::new(crate::g3::Recorder::connect(
                    args.workspace.as_deref(),
                    model,
                )?);
                if let Some(ms) = recorder.floor() {
                    eprintln!("live: a trivial query took {ms} ms");
                }
                let judge = crate::g3::values_judge(plan, data.states(), capture, &recorder);
                let started = Instant::now();
                let runner: Arc<dyn g4::QueryRunner> = recorder.clone();
                let report = g3::run(&g3::G3Options {
                    input: &input,
                    app: app_dir.clone(),
                    built: fixture_built,
                    cases: &cases,
                    live: Some(runner),
                    values: Some(&judge),
                });
                timings.insert("g3.live".to_owned(), seconds(started));
                write_json(&run_dir.join("reports/g3.live.json"), &report)?;
                gates.g3_live = Some(report.outcome);
            }
        }
    }

    let scorecard = scorecard(
        &input,
        &args.workbook,
        &layers,
        gates,
        g4b_report.as_ref(),
        g4a_report.as_ref(),
        timings,
        args.no_gates,
    )?;
    crate::print_json(&scorecard)?;
    if !scorecard.passed {
        bail!(
            "the app is not complete: see the scorecard and the reports under {}",
            run_dir.join("reports").display()
        );
    }
    Ok(())
}

/// The conformance states to check the app's modules in: --conformance, or the file next to
/// the data plan.
fn conformance_cases(args: &Args) -> Option<PathBuf> {
    args.conformance.clone().or_else(|| {
        let beside = args.data_plan.as_ref()?.with_file_name("conformance.json");
        beside.is_file().then_some(beside)
    })
}

fn fixture_built(report: &G6Report) -> bool {
    report
        .steps
        .iter()
        .any(|s| s.step == rfm_ir::gates::G6StepKind::FixtureBuild && s.exit_code == Some(0))
}

fn seconds(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 10.0).round() / 10.0
}

fn write_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let mut json = serde_json::to_string_pretty(value).context("cannot serialize")?;
    json.push('\n');
    std::fs::write(path, json).with_context(|| format!("cannot write {}", path.display()))
}

/// Placeholder ids for the model `rayfin.yml` names: the app builds without Fabric access.
fn model_placeholders(input: &AppInput) -> Vec<(String, String)> {
    const NIL: &str = "00000000-0000-0000-0000-000000000000";
    let prefix = &input.app.env_prefix;
    vec![
        (format!("{prefix}_MODEL_WORKSPACE_ID"), NIL.to_owned()),
        (format!("{prefix}_MODEL_ID"), NIL.to_owned()),
    ]
}

pub(crate) fn packages_dir() -> anyhow::Result<PathBuf> {
    let dir = std::env::var_os(PACKAGES_ENV).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages"),
        PathBuf::from,
    );
    for built in ["kit/dist/index.js", "assembler/dist/cli.js"] {
        if !dir.join(built).is_file() {
            bail!(
                "{} is missing: build the TypeScript packages first (`npm ci` and `npm run build` at the repository root), or set {PACKAGES_ENV}",
                dir.join(built).display()
            );
        }
    }
    // A build made from other source than the working tree's would be used silently otherwise.
    rfm_run::packages::verify(&dir)?;
    Ok(dir)
}

/// The sheets' library layers by worksheet name, as the assembler recorded them in the app's
/// source map.
fn read_layers(app: &Path) -> anyhow::Result<BTreeMap<String, SheetLayer>> {
    let (_, sheets) = g6::read_source_map(app).map_err(anyhow::Error::msg)?;
    Ok(sheets.into_iter().map(|s| (s.sheet.clone(), s)).collect())
}
#[allow(clippy::too_many_arguments)] // One call site; the arguments are the stages' results.
fn scorecard(
    input: &AppInput,
    workbook: &Path,
    layers: &BTreeMap<String, SheetLayer>,
    gates: Gates,
    g4b: Option<&G4bReport>,
    g4a: Option<&G4aReport>,
    timings: BTreeMap<String, f64>,
    no_gates: bool,
) -> Result<Scorecard, rfm_ir::app::PageShapeError> {
    let mut placeholders = BTreeMap::new();
    let mut layer_counts = BTreeMap::from([("composite", 0), ("grammar", 0), ("placeholder", 0)]);
    let worksheets: Vec<WorksheetCard> = input
        .sheets
        .iter()
        .map(|sheet| {
            let (component, layer, composite) = layers.get(&sheet.name).map_or_else(
                || (sheet.component.clone(), LibraryLayer::Placeholder, None),
                |s| (s.component.clone(), s.layer, s.composite.clone()),
            );
            *layer_counts.entry(layer_name(layer)).or_default() += 1;
            let mut blockers: Vec<Construct> = sheet.blockers.iter().map(|b| b.construct).collect();
            blockers.sort();
            blockers.dedup();
            if layer == LibraryLayer::Placeholder {
                for construct in &blockers {
                    *placeholders.entry(*construct).or_default() += 1;
                }
            }
            let mut omissions: Vec<Construct> =
                sheet.omissions.iter().map(|o| o.construct).collect();
            omissions.sort();
            omissions.dedup();
            for construct in &omissions {
                *placeholders.entry(*construct).or_default() += 1;
            }
            WorksheetCard {
                worksheet: sheet.name.clone(),
                component,
                layer,
                composite,
                blockers,
                omissions,
                g4a: g4a.and_then(|r| {
                    r.worksheets
                        .iter()
                        .find(|w| w.worksheet == sheet.name)
                        .map(|w| w.outcome)
                }),
            }
        })
        .collect();
    let dashboards = input
        .dashboards
        .iter()
        .map(|dashboard| {
            let mut zone_placeholders = Vec::new();
            for zone in &dashboard.zones {
                if let Some((construct, label)) = zone.content.unfinished() {
                    *placeholders.entry(construct).or_default() += 1;
                    zone_placeholders.push(label);
                }
            }
            for omission in &dashboard.omissions {
                *placeholders.entry(omission.construct).or_default() += 1;
            }
            Ok(DashboardCard {
                dashboard: dashboard.name.clone(),
                component: dashboard.component.clone(),
                tab: dashboard.page_spec()?.kind == rfm_ir::layout::PageKind::Worksheet,
                zones: dashboard.zones.len(),
                placeholders: zone_placeholders,
                g4b: g4b.and_then(|r| {
                    r.dashboards
                        .iter()
                        .find(|d| d.dashboard == dashboard.name)
                        .map(|d| d.outcome)
                }),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut diagnostics = BTreeMap::new();
    for diagnostic in input.diagnostics.iter() {
        *diagnostics
            .entry(diagnostic.code.as_str().to_owned())
            .or_default() += 1;
    }
    let emitted = placeholders.is_empty() && !input.sheets.is_empty();
    let gates_pass = [gates.g6, gates.g4b, gates.g4a]
        .iter()
        .all(|g| *g == Some(GateOutcome::Pass))
        && gates.modules.is_none_or(|g| g == GateOutcome::Pass)
        && [gates.g2, gates.g3, gates.g3_live, gates.g4c]
            .iter()
            .all(|g| *g != Some(GateOutcome::Fail));
    Ok(Scorecard {
        workbook: workbook
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        app: input.app.package.clone(),
        app_dir: format!("apps/{}", input.app.package),
        passed: emitted && (no_gates || gates_pass),
        layers: layer_counts,
        placeholders,
        gates,
        dashboards,
        worksheets,
        diagnostics,
        timings,
    })
}

fn layer_name(layer: LibraryLayer) -> &'static str {
    match layer {
        LibraryLayer::Composite => "composite",
        LibraryLayer::Grammar => "grammar",
        LibraryLayer::Placeholder => "placeholder",
    }
}

/// The scratch fleet root: one npm workspace holding the kit and the generated apps.
struct Fleet {
    root: PathBuf,
}

const FLEET_NPMRC: &str =
    "save-exact=true\nengine-strict=true\nomit-lockfile-registry-resolved=true\n";
const INSTALL_STAMP: &str = "node_modules/.rfm-install-stamp";

impl Fleet {
    /// Writes the fleet's workspace manifest and a fresh copy of the kit.
    fn create(root: &Path, packages: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(root.join("apps"))
            .with_context(|| format!("cannot create {}", root.display()))?;
        let manifest = serde_json::json!({
            "name": "rayfin-migrate-fleet",
            "private": true,
            "type": "module",
            "workspaces": ["packages/*", "apps/*/packages/*"],
            "engines": { "node": rfm_validate::gates::toolchain::SUPPORTED_NODE },
        });
        write_json(&root.join("package.json"), &manifest)?;
        std::fs::write(root.join(".npmrc"), FLEET_NPMRC).context("cannot write .npmrc")?;

        let kit = root.join("packages/kit");
        remove_dir(&kit)?;
        rfm_run::fleet::copy_kit(packages, &kit)?;
        let source = packages.join("kit/package.json");
        let mut kit_manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&source)
                .with_context(|| format!("cannot read {}", source.display()))?,
        )
        .with_context(|| format!("cannot parse {}", source.display()))?;
        if let Some(object) = kit_manifest.as_object_mut() {
            object.remove("devDependencies");
            object.remove("scripts");
        }
        write_json(&kit.join("package.json"), &kit_manifest)?;
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    fn app_dir(&self, package: &str) -> PathBuf {
        self.root.join("apps").join(package)
    }

    /// Writes the app afresh with the assembler.
    fn assemble(&self, toolchain: &NodeToolchain, input: &Path, app: &Path) -> anyhow::Result<()> {
        remove_dir(app)?;
        let assembler = packages_dir()?.join("assembler/dist/cli.js");
        let mut command = toolchain.script(&assembler);
        command.arg(input).arg("--out").arg(app);
        let output = command
            .output()
            .with_context(|| format!("cannot run {}", assembler.display()))?;
        if !output.status.success() {
            bail!(
                "the assembler failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }

    /// Installs the workspace, unless the manifests are unchanged since the last install.
    fn install(&self, toolchain: &NodeToolchain) -> anyhow::Result<()> {
        let stamp = self.manifests()?;
        let stamp_path = self.root.join(INSTALL_STAMP);
        if std::fs::read_to_string(&stamp_path).is_ok_and(|old| old == stamp) {
            return Ok(());
        }
        // A failed install must leave no stamp (see `rfm_run::fleet::install`).
        match std::fs::remove_file(&stamp_path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error).context("cannot remove the install stamp");
            }
            _ => {}
        }
        let mut command =
            toolchain.npm(&["install", "--no-audit", "--no-fund", "--prefer-offline"]);
        command
            .current_dir(&self.root)
            .env("NO_COLOR", "1")
            .env("RAYFIN_TELEMETRY_OPTOUT", "1")
            .stdin(std::process::Stdio::null());
        let output = command.output().context("cannot run npm install")?;
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stderr);
            let tail: Vec<&str> = text.lines().rev().take(20).collect();
            bail!(
                "npm install failed in the fleet root:\n{}",
                tail.into_iter().rev().collect::<Vec<_>>().join("\n")
            );
        }
        std::fs::write(&stamp_path, stamp).context("cannot write the install stamp")
    }

    /// Every workspace manifest's content, in path order: the install depends on nothing else.
    fn manifests(&self) -> anyhow::Result<String> {
        let mut paths = vec![
            self.root.join("package.json"),
            self.root.join("packages/kit/package.json"),
        ];
        for app in sorted_dirs(&self.root.join("apps"))? {
            for package in sorted_dirs(&app.join("packages"))? {
                paths.push(package.join("package.json"));
            }
        }
        let mut out = String::new();
        for path in paths {
            if let Ok(text) = std::fs::read_to_string(&path) {
                out.push_str(
                    &path
                        .strip_prefix(&self.root)
                        .unwrap_or(&path)
                        .to_string_lossy(),
                );
                out.push('\n');
                out.push_str(&text);
            }
        }
        Ok(out)
    }
}

fn sorted_dirs(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries {
            let path = entry
                .with_context(|| format!("cannot list {}", dir.display()))?
                .path();
            if path.is_dir() {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn remove_dir(dir: &Path) -> anyhow::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("cannot remove {}", dir.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_visibility_counts_every_condition_without_a_placeholder() {
        let mut v: serde_json::Value =
            serde_json::from_str(include_str!("../../assemble/tests/golden/app-input.json"))
                .unwrap();
        v["sheets"].as_array_mut().unwrap().truncate(1);
        v["sheets"][0]["blockers"] = serde_json::json!([]);
        v["sheets"][0]["omissions"] = serde_json::json!([]);
        v["dashboards"].as_array_mut().unwrap().truncate(1);
        v["dashboards"][0]["zones"] = serde_json::json!([]);
        v["dashboards"][0]["omissions"] = serde_json::json!([
            {"construct": "zoneVisibility", "detail": "Opening state"},
            {"construct": "zoneVisibility", "detail": "Another condition"}
        ]);
        let input = serde_json::from_value(v).unwrap();
        let card = scorecard(
            &input,
            Path::new("fixture.twbx"),
            &BTreeMap::new(),
            Gates::default(),
            None,
            None,
            BTreeMap::new(),
            true,
        )
        .unwrap();
        let card = serde_json::to_value(card).unwrap();
        assert_eq!(
            card["placeholders"],
            serde_json::json!({"zoneVisibility": 2})
        );
        assert_eq!(card["passed"], false);
    }

    #[test]
    fn the_fleet_holds_a_kit_without_development_dependencies_and_no_absolute_path() {
        let packages = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(packages.path().join("kit/dist")).unwrap();
        std::fs::write(packages.path().join("kit/dist/index.js"), "export {};\n").unwrap();
        std::fs::write(
            packages.path().join("kit/package.json"),
            r#"{"name":"@rayfin-migrate/kit","version":"0.0.0","scripts":{"build":"tsc"},"dependencies":{"vega":"6.4.0"},"devDependencies":{"vitest":"5.1.2"}}"#,
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let fleet = Fleet::create(root.path(), packages.path()).unwrap();
        let kit: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.path().join("packages/kit/package.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(kit["dependencies"]["vega"], "6.4.0");
        assert!(kit.get("devDependencies").is_none() && kit.get("scripts").is_none());
        assert!(root.path().join("packages/kit/dist/index.js").is_file());
        let manifest = std::fs::read_to_string(root.path().join("package.json")).unwrap();
        assert!(manifest.contains("apps/*/packages/*"));
        let root_text = root.path().to_string_lossy().replace('\\', "/");
        for file in ["package.json", "packages/kit/package.json", ".npmrc"] {
            let text = std::fs::read_to_string(root.path().join(file)).unwrap();
            assert!(!text.replace('\\', "/").contains(&root_text), "{file}");
        }
        // The install stamp changes when an app's manifest changes.
        let before = fleet.manifests().unwrap();
        std::fs::create_dir_all(root.path().join("apps/demo/packages/frontend")).unwrap();
        std::fs::write(
            root.path().join("apps/demo/packages/frontend/package.json"),
            "{}",
        )
        .unwrap();
        assert_ne!(before, fleet.manifests().unwrap());
    }
}
